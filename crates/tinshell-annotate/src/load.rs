//! Background still-image decode jobs for lazy annotate editor loading.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::thread;

use cairo::{Format, ImageSurface};

use crate::animation::{Animation, decode_gif_animation, is_gif_bytes, premultiplied_argb32};

/// Pixel buffer and optional GIF animation moved from the decode worker to the
/// UI thread.
struct DecodedImage {
    width: i32,
    height: i32,
    stride: i32,
    data: Vec<u8>,
    animation: Option<Animation>,
}

impl DecodedImage {
    fn from_surface(surface: ImageSurface) -> Result<Self, String> {
        surface.flush();
        let width = surface.width();
        let height = surface.height();
        let stride = surface.stride();
        if width <= 0 || height <= 0 || stride <= 0 {
            return Err("empty image surface".to_string());
        }
        let len = stride as usize * height as usize;
        let mut data = Vec::with_capacity(len);
        surface
            .with_data(|bytes| data.extend_from_slice(&bytes[..len.min(bytes.len())]))
            .map_err(|error| error.to_string())?;
        if data.len() != len {
            return Err("short image pixel buffer".to_string());
        }
        Ok(Self {
            width,
            height,
            stride,
            data,
            animation: None,
        })
    }

    /// Decode document bytes into transferable pixel data. GIF first frames
    /// premultiply straight into the transfer buffer without an intermediate
    /// surface copy.
    fn from_bytes(bytes: &[u8]) -> Result<Self, String> {
        if is_gif_bytes(bytes) {
            let animation = decode_gif_animation(bytes)?;
            let first = animation
                .frames
                .first()
                .ok_or_else(|| "gif has no frames".to_string())?;
            let (stride, data) =
                premultiplied_argb32(animation.width, animation.height, &first.rgba)?;
            return Ok(Self {
                width: animation.width as i32,
                height: animation.height as i32,
                stride,
                data,
                animation: Some(animation),
            });
        }
        let surface = tinshell_ui::decode_still(bytes).map_err(|error| error.to_string())?;
        Self::from_surface(surface)
    }

    fn from_file(path: &Path) -> Result<Self, String> {
        let bytes = std::fs::read(path).map_err(|error| format!("image io failed: {error}"))?;
        Self::from_bytes(&bytes)
    }

    fn into_parts(self) -> Result<(ImageSurface, Option<Animation>), String> {
        let surface = ImageSurface::create_for_data(
            self.data,
            Format::ARgb32,
            self.width,
            self.height,
            self.stride,
        )
        .map_err(|error| error.to_string())?;
        Ok((surface, self.animation))
    }
}

/// Path, decoded surface and optional GIF animation delivered by a load job.
pub type LoadedDocument = (PathBuf, ImageSurface, Option<Animation>);

/// One in-flight background image decode for an editor window.
pub struct PendingImageLoad {
    editor_id: u64,
    cancel: Arc<AtomicBool>,
    receiver: Receiver<Result<(PathBuf, DecodedImage), String>>,
}

impl PendingImageLoad {
    fn spawn_job(
        editor_id: u64,
        work: impl FnOnce() -> Result<(PathBuf, DecodedImage), String> + Send + 'static,
    ) -> Result<Self, String> {
        let (sender, receiver) = mpsc::channel();
        let cancel = Arc::new(AtomicBool::new(false));
        let worker_cancel = Arc::clone(&cancel);
        thread::Builder::new()
            .name("tinshell-annotate-load".to_string())
            .spawn(move || {
                let result = work();
                if !worker_cancel.load(Ordering::Relaxed) {
                    let _ = sender.send(result);
                }
            })
            .map_err(|error| error.to_string())?;
        Ok(Self {
            editor_id,
            cancel,
            receiver,
        })
    }

    pub fn spawn_path(editor_id: u64, path: PathBuf) -> Result<Self, String> {
        Self::spawn_job(editor_id, move || {
            DecodedImage::from_file(&path).map(|decoded| (path.clone(), decoded))
        })
    }

    pub fn spawn_bytes(editor_id: u64, name: String, bytes: Vec<u8>) -> Result<Self, String> {
        Self::spawn_job(editor_id, move || {
            DecodedImage::from_bytes(&bytes).map(|decoded| (PathBuf::from(name.clone()), decoded))
        })
    }

    /// Decode the first decodable path in order, matching the synchronous drop
    /// path's error wording when every candidate fails.
    pub fn spawn_paths(editor_id: u64, paths: Vec<String>) -> Result<Self, String> {
        Self::spawn_job(editor_id, move || {
            let mut last_error = String::from("not an image");
            for raw in paths {
                let path = PathBuf::from(raw);
                if !path.is_file() {
                    last_error = format!("file not found: {}", path.display());
                    continue;
                }
                match DecodedImage::from_file(&path) {
                    Ok(decoded) => return Ok((path, decoded)),
                    Err(error) => last_error = format!("not an image: {error}"),
                }
            }
            Err(last_error)
        })
    }

    pub fn editor_id(&self) -> u64 {
        self.editor_id
    }

    /// Non-blocking poll: `None` while the worker runs, `Some` once finished.
    pub fn poll(&self) -> Option<Result<LoadedDocument, String>> {
        match self.receiver.try_recv() {
            Ok(result) => Some(result.and_then(|(path, decoded)| {
                decoded
                    .into_parts()
                    .map(|(surface, animation)| (path, surface, animation))
                    .map_err(|error| error.to_string())
            })),
            Err(TryRecvError::Empty) => None,
            Err(TryRecvError::Disconnected) => Some(Err("image loader stopped".to_string())),
        }
    }
}

impl Drop for PendingImageLoad {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
}
