//! Atomic file writes shared by config and state stores.
//! Writes to a temporary file in the destination directory and renames over the
//! target, so readers see either old or new bytes.

use std::fs::{self, File, OpenOptions};
use std::hash::{BuildHasher, Hash, Hasher};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

#[cfg(unix)]
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

const DEFAULT_FILE_MODE: u32 = 0o644;
const TEMP_ATTEMPTS: usize = 16;

/// How an existing destination path is treated before replacement.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum ExistingTarget {
    /// Replace any existing entry, including a symlink (the rename replaces
    /// the link itself and never follows it).
    #[default]
    Replace,
    /// Refuse an existing symlink or non-regular file.
    RegularFileOnly,
}

/// Options for one atomic replacement.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct AtomicWriteOptions {
    /// Explicit mode to apply to the new file; `None` preserves the mode of an
    /// existing regular file and uses `0o644` for a new file.
    pub mode: Option<u32>,
    pub existing: ExistingTarget,
}

impl AtomicWriteOptions {
    pub fn with_mode(mut self, mode: u32) -> Self {
        self.mode = Some(mode);
        self
    }

    pub fn regular_file_only(mut self) -> Self {
        self.existing = ExistingTarget::RegularFileOnly;
        self
    }
}

/// Replace `path` with `bytes` atomically, creating parent directories.
pub fn write_atomic(path: &Path, bytes: &[u8]) -> io::Result<()> {
    write_atomic_with(path, AtomicWriteOptions::default(), |file| {
        file.write_all(bytes)
    })
}

/// Replace `path` with `bytes` atomically using an explicit file mode.
pub fn write_atomic_with_mode(path: &Path, bytes: &[u8], mode: u32) -> io::Result<()> {
    write_atomic_with(
        path,
        AtomicWriteOptions::default().with_mode(mode),
        |file| file.write_all(bytes),
    )
}

/// Replace `path` atomically, writing through a temporary file in the same
/// directory. The write closure fills the temporary file; the file is synced
/// and renamed into place only after the closure succeeds.
pub fn write_atomic_with<F>(path: &Path, options: AtomicWriteOptions, write: F) -> io::Result<()>
where
    F: FnOnce(&mut File) -> io::Result<()>,
{
    let parent = path.parent().filter(|p| !p.as_os_str().is_empty());
    if let Some(parent) = parent {
        fs::create_dir_all(parent)?;
    }
    let mode = intended_mode(path, options)?;
    let (temp, mut file) = create_temp(path, mode)?;
    let result = (|| -> io::Result<()> {
        write(&mut file)?;
        file.sync_all()?;
        drop(file);
        fs::rename(&temp, path)?;
        sync_parent_dir(parent);
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temp);
    }
    result
}

fn intended_mode(path: &Path, options: AtomicWriteOptions) -> io::Result<u32> {
    let existing = match fs::symlink_metadata(path) {
        Ok(meta) => Some(meta),
        Err(error) if error.kind() == io::ErrorKind::NotFound => None,
        Err(error) => return Err(error),
    };
    if options.existing == ExistingTarget::RegularFileOnly
        && existing
            .as_ref()
            .is_some_and(|meta| !meta.file_type().is_file())
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "refusing to replace a symlink or non-regular file",
        ));
    }
    if let Some(mode) = options.mode {
        return Ok(mode);
    }
    #[cfg(unix)]
    {
        Ok(existing
            .filter(|meta| meta.file_type().is_file())
            .map(|meta| meta.permissions().mode() & 0o7777)
            .unwrap_or(DEFAULT_FILE_MODE))
    }
    #[cfg(not(unix))]
    {
        Ok(DEFAULT_FILE_MODE)
    }
}

fn create_temp(path: &Path, mode: u32) -> io::Result<(PathBuf, File)> {
    for _ in 0..TEMP_ATTEMPTS {
        let temp = temp_path(path);
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            options.mode(mode);
            options.custom_flags(libc::O_NOFOLLOW);
        }
        match options.open(&temp) {
            Ok(file) => {
                #[cfg(unix)]
                if let Err(error) = file.set_permissions(fs::Permissions::from_mode(mode)) {
                    let _ = fs::remove_file(&temp);
                    return Err(error);
                }
                return Ok((temp, file));
            }
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error),
        }
    }
    Err(io::Error::new(
        io::ErrorKind::AlreadyExists,
        "could not create a unique temporary file",
    ))
}

fn temp_path(path: &Path) -> PathBuf {
    let name = path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| "file".to_string());
    let counter = TEMP_COUNTER.fetch_add(1, Ordering::SeqCst);
    let temp_name = format!(
        ".{name}.tmp-{}-{counter}-{}",
        std::process::id(),
        random_suffix()
    );
    match path.parent() {
        Some(parent) if !parent.as_os_str().is_empty() => parent.join(temp_name),
        _ => PathBuf::from(temp_name),
    }
}

fn random_suffix() -> String {
    let mut bytes = [0u8; 8];
    if let Ok(mut source) = File::open("/dev/urandom")
        && source.read_exact(&mut bytes).is_ok()
    {
        return bytes.iter().map(|byte| format!("{byte:02x}")).collect();
    }
    let mut hasher = std::collections::hash_map::RandomState::new().build_hasher();
    std::process::id().hash(&mut hasher);
    TEMP_COUNTER
        .fetch_add(1, Ordering::SeqCst)
        .hash(&mut hasher);
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_nanos())
        .unwrap_or(0)
        .hash(&mut hasher);
    format!("{:016x}", hasher.finish())
}

fn sync_parent_dir(parent: Option<&Path>) {
    // The rename is already visible; a failed directory sync only weakens
    // crash durability, so it cannot turn a completed replacement into an error.
    let dir = parent.unwrap_or_else(|| Path::new("."));
    if let Ok(file) = File::open(dir) {
        let _ = file.sync_all();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;
    use std::sync::atomic::AtomicU32;

    static COUNTER: AtomicU32 = AtomicU32::new(0);

    fn scratch_dir(name: &str) -> PathBuf {
        let n = COUNTER.fetch_add(1, Ordering::SeqCst);
        std::env::temp_dir().join(format!(
            "tinshell-fs-test-{}-{n}-{name}",
            std::process::id()
        ))
    }

    #[test]
    fn creates_parent_and_replaces_existing_file() {
        let dir = scratch_dir("replace");
        let path = dir.join("nested/config.json");
        write_atomic(&path, b"one\n").unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"one\n");
        write_atomic(&path, b"two\n").unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"two\n");
        let entries: Vec<_> = fs::read_dir(path.parent().unwrap())
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(entries, vec!["config.json".to_string()]);
        let _ = fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn preserves_existing_mode_and_applies_explicit_mode() {
        let dir = scratch_dir("mode");
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("state.json");
        write_atomic(&path, b"one").unwrap();
        assert_eq!(
            fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            DEFAULT_FILE_MODE
        );
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
        write_atomic(&path, b"two").unwrap();
        assert_eq!(
            fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o600
        );
        assert_eq!(fs::read(&path).unwrap(), b"two");
        write_atomic_with_mode(&path, b"three", 0o640).unwrap();
        assert_eq!(
            fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o640
        );
        assert_eq!(fs::read(&path).unwrap(), b"three");
        let _ = fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn regular_file_only_refuses_symlinks_without_touching_target() {
        let dir = scratch_dir("symlink");
        fs::create_dir_all(&dir).unwrap();
        let target = dir.join("outside.txt");
        fs::write(&target, b"keep").unwrap();
        let link = dir.join("link.txt");
        std::os::unix::fs::symlink(&target, &link).unwrap();
        let error = write_atomic_with(
            &link,
            AtomicWriteOptions::default().regular_file_only(),
            |file| file.write_all(b"new"),
        )
        .unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::InvalidInput);
        assert_eq!(fs::read(&target).unwrap(), b"keep");
        assert!(
            fs::symlink_metadata(&link)
                .unwrap()
                .file_type()
                .is_symlink()
        );

        let dangling = dir.join("dangling.txt");
        std::os::unix::fs::symlink(dir.join("missing.txt"), &dangling).unwrap();
        assert_eq!(
            write_atomic_with(
                &dangling,
                AtomicWriteOptions::default().regular_file_only(),
                |file| file.write_all(b"new"),
            )
            .unwrap_err()
            .kind(),
            io::ErrorKind::InvalidInput
        );
        assert!(!dir.join("missing.txt").exists());
        let _ = fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn default_replace_rewrites_symlink_entry_without_following_it() {
        let dir = scratch_dir("replace-link");
        fs::create_dir_all(&dir).unwrap();
        let target = dir.join("target.txt");
        fs::write(&target, b"keep").unwrap();
        let link = dir.join("link.txt");
        std::os::unix::fs::symlink(&target, &link).unwrap();
        write_atomic(&link, b"new").unwrap();
        assert_eq!(fs::read(&link).unwrap(), b"new");
        assert_eq!(fs::read(&target).unwrap(), b"keep");
        assert!(
            !fs::symlink_metadata(&link)
                .unwrap()
                .file_type()
                .is_symlink()
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn failed_writer_removes_temp_and_keeps_existing_file() {
        let dir = scratch_dir("writer-fail");
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("state.json");
        write_atomic(&path, b"old").unwrap();
        let error = write_atomic_with(&path, AtomicWriteOptions::default(), |file| {
            file.write_all(b"partial")?;
            Err(io::Error::other("stop"))
        })
        .unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::Other);
        assert_eq!(fs::read(&path).unwrap(), b"old");
        let entries: Vec<_> = fs::read_dir(&dir)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(entries, vec!["state.json".to_string()]);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn temp_names_are_unique_random_suffixes() {
        let path = Path::new("/tmp/dir/state.json");
        let first = temp_path(path);
        let second = temp_path(path);
        assert_ne!(first, second);
        let names: HashSet<_> = (0..64).map(|_| temp_path(path)).collect();
        assert_eq!(names.len(), 64);
        let name = first.file_name().unwrap().to_string_lossy();
        assert!(name.starts_with(".state.json.tmp-"));
        assert!(!name.contains(".tmp-0-"));
    }
}
