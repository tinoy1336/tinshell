//! Background still-image decode jobs for lazy annotate editor loading.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::thread;

use cairo::{Format, ImageSurface};

use crate::export::load_image;

/// Pixel buffer moved from the decode worker to the UI thread.
struct DecodedImage {
    width: i32,
    height: i32,
    stride: i32,
    data: Vec<u8>,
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
        })
    }

    fn into_surface(self) -> Result<ImageSurface, String> {
        ImageSurface::create_for_data(
            self.data,
            Format::ARgb32,
            self.width,
            self.height,
            self.stride,
        )
        .map_err(|error| error.to_string())
    }
}

/// One in-flight background image decode for an editor window.
pub struct PendingImageLoad {
    editor_id: u64,
    path: PathBuf,
    cancel: Arc<AtomicBool>,
    receiver: Receiver<Result<DecodedImage, String>>,
}

impl PendingImageLoad {
    pub fn spawn(editor_id: u64, path: PathBuf) -> Result<Self, String> {
        let (sender, receiver) = mpsc::channel();
        let cancel = Arc::new(AtomicBool::new(false));
        let worker_cancel = Arc::clone(&cancel);
        let worker_path = path.clone();
        thread::Builder::new()
            .name("tinshell-annotate-load".to_string())
            .spawn(move || {
                let result = load_image(&worker_path)
                    .map_err(|error| error.to_string())
                    .and_then(DecodedImage::from_surface);
                if !worker_cancel.load(Ordering::Relaxed) {
                    let _ = sender.send(result);
                }
            })
            .map_err(|error| error.to_string())?;
        Ok(Self {
            editor_id,
            path,
            cancel,
            receiver,
        })
    }

    pub fn editor_id(&self) -> u64 {
        self.editor_id
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Non-blocking poll: `None` while the worker runs, `Some` once finished.
    pub fn poll(&self) -> Option<Result<ImageSurface, String>> {
        match self.receiver.try_recv() {
            Ok(result) => Some(
                result
                    .and_then(DecodedImage::into_surface)
                    .map_err(|error| error.to_string()),
            ),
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
