//! Background media preparation jobs for deferred window loading.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::thread;

use cairo::{Format, ImageSurface};

use crate::pipeline::Frame;

use crate::animated::AnimatedPlayer;
use crate::classify::{MediaKind, is_still_image, media_kind};
use crate::cover_art::load_cover_art;
use crate::pipeline::is_stream_url;
use crate::state::{MediaWindowPayload, MediaZoomPayload, ring_target_exists};
use crate::window::{MediaWindowMode, ring_for};

/// Pixels decoded on the worker and rebuilt into a Cairo surface on the UI
/// thread.
pub(crate) struct DecodedStill {
    width: i32,
    height: i32,
    stride: i32,
    data: Vec<u8>,
}

impl DecodedStill {
    fn from_path(path: &Path) -> Result<Self, String> {
        let surface = tinshell_ui::load_still(path).map_err(|error| error.to_string())?;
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

    pub(crate) fn into_surface(self) -> Result<ImageSurface, String> {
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

/// Restored window state carried by one restore load job.
#[derive(Debug, Clone)]
pub(crate) enum RestoreSpec {
    Viewer {
        zoom: MediaZoomPayload,
        animation_frame: Option<u64>,
    },
    Transport,
}

/// Prepared content returned by a load worker.
pub(crate) struct PreparedMedia {
    pub path: String,
    pub mode: MediaWindowMode,
    pub ring: Vec<String>,
    pub ring_path: Option<String>,
    pub ring_index: isize,
    pub still: Option<DecodedStill>,
    pub animation: Option<AnimatedPlayer>,
    pub img_w: u32,
    pub img_h: u32,
    pub art: Option<Frame>,
    pub restore: Option<RestoreSpec>,
}

fn transport_cover_art(target: &str) -> Option<Frame> {
    if media_kind(target) != MediaKind::Audio || is_stream_url(target) {
        return None;
    }
    load_cover_art(Path::new(target)).map(crate::cover_art::CoverArt::into_frame)
}

fn prepare_viewer(
    path: &str,
    gif_cap: u32,
) -> Result<(Option<DecodedStill>, Option<AnimatedPlayer>, u32, u32), String> {
    if media_kind(path) == MediaKind::AnimatedImage
        && let Ok(player) = AnimatedPlayer::open(Path::new(path), gif_cap)
    {
        let (width, height) = player.source_size();
        return Ok((None, Some(player), width, height));
    }
    let still = DecodedStill::from_path(Path::new(path))?;
    let width = still.width.max(0) as u32;
    let height = still.height.max(0) as u32;
    Ok((Some(still), None, width, height))
}

/// Prepare one file, stream or ring off the UI thread.
pub(crate) fn prepare(
    target: &str,
    ring_request: bool,
    gif_cap: u32,
    warm_backend: bool,
    _home: &Path,
) -> Result<PreparedMedia, String> {
    if ring_request {
        let load = ring_for(target).ok_or_else(|| format!("no still images at {target}"))?;
        let selected = load
            .ring
            .get(load.index)
            .cloned()
            .ok_or_else(|| format!("no still images at {target}"))?;
        let (still, animation, img_w, img_h) = prepare_viewer(&selected, gif_cap)?;
        return Ok(PreparedMedia {
            path: selected,
            mode: MediaWindowMode::Viewer,
            ring: load.ring,
            ring_path: Some(target.to_string()),
            ring_index: load.index as isize,
            still,
            animation,
            img_w,
            img_h,
            art: None,
            restore: None,
        });
    }
    if is_still_image(target) {
        let (still, animation, img_w, img_h) = prepare_viewer(target, gif_cap)?;
        return Ok(PreparedMedia {
            path: target.to_string(),
            mode: MediaWindowMode::Viewer,
            ring: Vec::new(),
            ring_path: None,
            ring_index: -1,
            still,
            animation,
            img_w,
            img_h,
            art: None,
            restore: None,
        });
    }
    if warm_backend {
        // Warm GStreamer's registry and element factories on the worker before
        // the UI thread creates the window's playback backend and pipeline.
        let _ = crate::gstreamer::default_backend();
    }
    Ok(PreparedMedia {
        path: target.to_string(),
        mode: MediaWindowMode::Transport,
        ring: Vec::new(),
        ring_path: None,
        ring_index: -1,
        still: None,
        animation: None,
        img_w: 0,
        img_h: 0,
        art: transport_cover_art(target),
        restore: None,
    })
}

/// Prepare one restored window off the UI thread. Viewer ring scans, still
/// decodes and GIF frames run on the worker; transport restore only warms the
/// playback backend so the UI thread never blocks the host loop on restore.
fn prepare_restore(
    payload: &MediaWindowPayload,
    gif_cap: u32,
    warm_backend: bool,
) -> Result<PreparedMedia, String> {
    if payload.mode == MediaWindowMode::Viewer {
        let mut ring = Vec::new();
        let mut ring_path = None;
        let mut ring_index = -1isize;
        let mut target = payload.path.clone();
        if let Some(saved_ring) = payload.ring_path.as_deref()
            && ring_target_exists(saved_ring)
            && let Some(load) = ring_for(saved_ring)
            && !load.ring.is_empty()
        {
            let index = payload.ring_index.clamp(0, load.ring.len() as i64 - 1) as usize;
            target = load.ring[index].clone();
            ring = load.ring;
            ring_path = Some(saved_ring.to_string());
            ring_index = index as isize;
        }
        let (still, animation, img_w, img_h) = prepare_viewer(&target, gif_cap)?;
        return Ok(PreparedMedia {
            path: target,
            mode: MediaWindowMode::Viewer,
            ring,
            ring_path,
            ring_index,
            still,
            animation,
            img_w,
            img_h,
            art: None,
            restore: Some(RestoreSpec::Viewer {
                zoom: payload.zoom.clone(),
                animation_frame: payload.animation_frame,
            }),
        });
    }
    if warm_backend {
        let _ = crate::gstreamer::default_backend();
    }
    Ok(PreparedMedia {
        path: payload.path.clone(),
        mode: payload.mode,
        ring: Vec::new(),
        ring_path: None,
        ring_index: -1,
        still: None,
        animation: None,
        img_w: 0,
        img_h: 0,
        art: transport_cover_art(&payload.path),
        restore: Some(RestoreSpec::Transport),
    })
}

/// One in-flight background media load for one window.
pub(crate) struct PendingMediaLoad {
    pub window_id: usize,
    cancel: Arc<AtomicBool>,
    receiver: Receiver<Result<PreparedMedia, String>>,
}

impl PendingMediaLoad {
    pub fn spawn(
        window_id: usize,
        target: String,
        ring_request: bool,
        gif_cap: u32,
        warm_backend: bool,
        home: PathBuf,
    ) -> Result<Self, String> {
        let (sender, receiver) = mpsc::channel();
        let cancel = Arc::new(AtomicBool::new(false));
        let worker_cancel = Arc::clone(&cancel);
        let worker_target = target.clone();
        thread::Builder::new()
            .name("tinshell-media-load".to_string())
            .spawn(move || {
                let result = prepare(&worker_target, ring_request, gif_cap, warm_backend, &home);
                if !worker_cancel.load(Ordering::Relaxed) {
                    let _ = sender.send(result);
                }
            })
            .map_err(|error| error.to_string())?;
        Ok(Self {
            window_id,
            cancel,
            receiver,
        })
    }

    /// Spawn the background preparation for one restored window.
    pub fn spawn_restore(
        window_id: usize,
        payload: MediaWindowPayload,
        gif_cap: u32,
        warm_backend: bool,
    ) -> Result<Self, String> {
        let (sender, receiver) = mpsc::channel();
        let cancel = Arc::new(AtomicBool::new(false));
        let worker_cancel = Arc::clone(&cancel);
        thread::Builder::new()
            .name("tinshell-media-restore".to_string())
            .spawn(move || {
                let result = prepare_restore(&payload, gif_cap, warm_backend);
                if !worker_cancel.load(Ordering::Relaxed) {
                    let _ = sender.send(result);
                }
            })
            .map_err(|error| error.to_string())?;
        Ok(Self {
            window_id,
            cancel,
            receiver,
        })
    }

    pub fn poll(&self) -> Option<Result<PreparedMedia, String>> {
        match self.receiver.try_recv() {
            Ok(result) => Some(result),
            Err(TryRecvError::Empty) => None,
            Err(TryRecvError::Disconnected) => Some(Err("media loader stopped".to_string())),
        }
    }
}

impl Drop for PendingMediaLoad {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
}
