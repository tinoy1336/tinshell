//! MIME type guesses shared by the file browser and portal chooser.

use std::fs;

/// Content type matching Gio's `standard::content-type` for a path.
pub fn guess_mime(path: &str) -> String {
    let name = basename(path);
    if let Ok(meta) = fs::metadata(path) {
        if meta.is_dir() {
            return "inode/directory".to_string();
        }
        if meta.len() == 0 {
            return "application/x-zerosize".to_string();
        }
        let mut head = [0u8; 4096];
        let read = fs::File::open(path)
            .and_then(|mut file| std::io::Read::read(&mut file, &mut head))
            .unwrap_or(0);
        if let Some(content_type) = gio_content_type(&name, Some(&head[..read])) {
            return content_type;
        }
    }
    gio_content_type(&name, None).unwrap_or_else(|| "application/octet-stream".to_string())
}

/// Ask the shared-mime database through Gio; sniffing uses the supplied head.
#[allow(unsafe_code)]
fn gio_content_type(name: &str, data: Option<&[u8]>) -> Option<String> {
    use std::ffi::{CStr, CString, c_char, c_int, c_void};
    #[link(name = "gio-2.0")]
    // SAFETY: matches the Gio g_content_type_guess C ABI.
    unsafe extern "C" {
        fn g_content_type_guess(
            filename: *const c_char,
            data: *const u8,
            data_size: usize,
            result_uncertain: *mut c_int,
        ) -> *mut c_char;
    }
    #[link(name = "glib-2.0")]
    // SAFETY: matches the GLib g_free C ABI.
    unsafe extern "C" {
        fn g_free(memory: *mut c_void);
    }
    let filename = CString::new(name).ok()?;
    let (pointer, length) =
        data.map_or((std::ptr::null(), 0), |bytes| (bytes.as_ptr(), bytes.len()));
    let mut uncertain = 0;
    // SAFETY: the filename CString and optional slice stay live across the call.
    let result =
        unsafe { g_content_type_guess(filename.as_ptr(), pointer, length, &mut uncertain) };
    if result.is_null() {
        return None;
    }
    // SAFETY: Gio returned a non-null NUL-terminated string until g_free.
    let content_type = unsafe { CStr::from_ptr(result) }
        .to_string_lossy()
        .into_owned();
    // SAFETY: result is the allocation returned by g_content_type_guess.
    unsafe {
        g_free(result.cast());
    }
    Some(content_type)
}

fn basename(path: &str) -> String {
    let trimmed = path.trim_end_matches('/');
    if trimmed.is_empty() {
        return "/".to_string();
    }
    match trimmed.rfind('/') {
        Some(index) => trimmed[index + 1..].to_string(),
        None => trimmed.to_string(),
    }
}
