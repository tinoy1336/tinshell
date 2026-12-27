//! Animated image playback: a pure Rust GIF frame decoder and per-player
//! animation clock. `Gtk.MediaFile` is unusable here, so consumers decode
//! frames themselves and advance them on a timer.

use std::fs;
use std::io::Cursor;
use std::sync::atomic::{AtomicU64, Ordering};

use image::{AnimationDecoder, ImageDecoder};

static NEXT_PLAYER_ID: AtomicU64 = AtomicU64::new(1);

fn next_player_id() -> u64 {
    NEXT_PLAYER_ID.fetch_add(1, Ordering::Relaxed)
}

/// Longest edge an animation frame is scaled to for small inline surfaces.
pub const FRAME_PX: f64 = 96.0;
/// Frame delays below this value clamp up, because some encoders emit zero.
pub const MIN_DELAY_MS: u64 = 20;

/// Per-player animation clock state. Each player owns its own state so two
/// animated rows never share one timer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AnimatedPlayerState {
    delay_ms: u64,
    running: bool,
    frames: u64,
    max_px: u32,
}

impl AnimatedPlayerState {
    pub fn new(max_px: u32) -> Self {
        Self {
            delay_ms: MIN_DELAY_MS,
            running: false,
            frames: 0,
            max_px,
        }
    }

    pub fn start(&mut self) {
        self.running = true;
    }

    pub fn stop(&mut self) {
        self.running = false;
    }

    pub fn is_running(&self) -> bool {
        self.running
    }

    pub fn frames(&self) -> u64 {
        self.frames
    }

    pub fn max_px(&self) -> u32 {
        self.max_px
    }

    pub fn delay_ms(&self) -> u64 {
        self.delay_ms
    }

    /// Record one painted frame and schedule the next delay.
    pub fn advance(&mut self, delay_ms: u64) -> u64 {
        self.frames += 1;
        self.delay_ms = delay_ms.max(MIN_DELAY_MS);
        self.delay_ms
    }

    /// Scaled frame size preserving aspect ratio and never upscaling.
    pub fn scaled_size(&self, width: u32, height: u32) -> (u32, u32) {
        if width == 0 || height == 0 {
            return (0, 0);
        }
        let longest = width.max(height);
        if self.max_px == 0 || longest <= self.max_px {
            return (width, height);
        }
        let scale = f64::from(self.max_px) / f64::from(longest);
        (
            ((f64::from(width) * scale).round() as u32).max(1),
            ((f64::from(height) * scale).round() as u32).max(1),
        )
    }
}

/// One decoded animation frame in straight RGBA.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AnimationFrame {
    pub delay_ms: u64,
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

impl AnimationFrame {
    /// One pixel's RGBA, or transparent black outside the frame.
    pub fn pixel(&self, x: u32, y: u32) -> [u8; 4] {
        if x >= self.width || y >= self.height {
            return [0, 0, 0, 0];
        }
        let offset = ((y * self.width + x) * 4) as usize;
        [
            self.rgba[offset],
            self.rgba[offset + 1],
            self.rgba[offset + 2],
            self.rgba[offset + 3],
        ]
    }
}

/// Decoded animation frames with their logical canvas size.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DecodedAnimation {
    pub width: u32,
    pub height: u32,
    pub frames: Vec<AnimationFrame>,
    /// Netscape/ANIMEXTS loop count stored in a GIF, `None` when absent.
    pub loop_count: Option<u32>,
}

/// Decode a GIF or WebP animation into composed RGBA frames.
pub fn decode_animation(bytes: &[u8]) -> Result<DecodedAnimation, String> {
    if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        decode_gif(bytes)
    } else if bytes.len() >= 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        decode_webp(bytes)
    } else {
        Err("unsupported animation format".to_string())
    }
}

/// Decode a WebP animation into RGBA frames with millisecond delays.
pub fn decode_webp(bytes: &[u8]) -> Result<DecodedAnimation, String> {
    let decoder = image::codecs::webp::WebPDecoder::new(Cursor::new(bytes))
        .map_err(|error| error.to_string())?;
    let (width, height) = decoder.dimensions();
    if width == 0 || height == 0 {
        return Err("webp has no canvas".to_string());
    }
    let decoded = decoder
        .into_frames()
        .collect_frames()
        .map_err(|error| error.to_string())?;
    let mut frames = Vec::with_capacity(decoded.len());
    for frame in decoded {
        let (numer, denom) = frame.delay().numer_denom_ms();
        let delay_ms = if denom == 0 {
            0
        } else {
            (u64::from(numer) + u64::from(denom) / 2) / u64::from(denom)
        };
        let image = frame.into_buffer();
        let (frame_w, frame_h) = image.dimensions();
        frames.push(AnimationFrame {
            delay_ms,
            width: frame_w,
            height: frame_h,
            rgba: image.into_raw(),
        });
    }
    if frames.is_empty() {
        return Err("webp has no frames".to_string());
    }
    Ok(DecodedAnimation {
        width,
        height,
        frames,
        loop_count: None,
    })
}

/// Caps checked while parsing a GIF, before canvas allocation or frame decoding.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GifDecodeLimits {
    /// Maximum canvas or frame edge in pixels.
    pub max_edge: u32,
    /// Maximum number of decoded frames.
    pub max_frames: usize,
    /// Maximum total pixels across every decoded frame.
    pub max_pixels: u64,
}

impl GifDecodeLimits {
    pub const UNBOUNDED: Self = Self {
        max_edge: u32::MAX,
        max_frames: usize::MAX,
        max_pixels: u64::MAX,
    };
}

/// Decode GIF87a/GIF89a bytes into composed RGBA frames.
pub fn decode_gif(bytes: &[u8]) -> Result<DecodedAnimation, String> {
    decode_gif_with_limits(bytes, GifDecodeLimits::UNBOUNDED)
}

/// Decode GIF bytes while rejecting over-cap animations during header and
/// frame-descriptor parsing, before canvas allocation or LZW decoding.
pub fn decode_gif_with_limits(
    bytes: &[u8],
    limits: GifDecodeLimits,
) -> Result<DecodedAnimation, String> {
    if bytes.len() < 13 {
        return Err("gif too short".to_string());
    }
    let signature = &bytes[0..6];
    if signature != b"GIF87a" && signature != b"GIF89a" {
        return Err("not a gif".to_string());
    }
    let width = u16::from_le_bytes([bytes[6], bytes[7]]) as usize;
    let height = u16::from_le_bytes([bytes[8], bytes[9]]) as usize;
    if width == 0 || height == 0 {
        return Err("gif has no canvas".to_string());
    }
    if width as u32 > limits.max_edge || height as u32 > limits.max_edge {
        return Err(format!(
            "gif is {width}x{height}, over the {} px edge limit",
            limits.max_edge
        ));
    }
    let canvas_pixels = (width as u64).saturating_mul(height as u64);
    if canvas_pixels > limits.max_pixels {
        return Err(format!(
            "gif needs {canvas_pixels} pixels, over the {} pixel limit",
            limits.max_pixels
        ));
    }
    let packed = bytes[10];
    let mut pos = 13usize;
    let global_table = if packed & 0x80 != 0 {
        let entries = 1usize << ((packed & 0x07) + 1);
        let table = read_palette(bytes, &mut pos, entries)?;
        Some(table)
    } else {
        None
    };
    GifDecoder {
        bytes,
        limits,
        width,
        height,
        canvas_pixels,
        pos,
        global_table,
        canvas: vec![[0u8, 0, 0, 0]; width * height],
        frames: Vec::new(),
        delay_ms: 0,
        disposal: 0,
        transparent: None,
        loop_count: None,
    }
    .run()
}

enum Step {
    Continue,
    Stop,
}

struct GifDecoder<'a> {
    bytes: &'a [u8],
    limits: GifDecodeLimits,
    width: usize,
    height: usize,
    canvas_pixels: u64,
    pos: usize,
    global_table: Option<Vec<[u8; 4]>>,
    canvas: Vec<[u8; 4]>,
    frames: Vec<AnimationFrame>,
    delay_ms: u64,
    disposal: u8,
    transparent: Option<u8>,
    loop_count: Option<u32>,
}

impl GifDecoder<'_> {
    fn run(mut self) -> Result<DecodedAnimation, String> {
        while let Some(&block) = self.bytes.get(self.pos) {
            self.pos += 1;
            match block {
                0x3b => break,
                0x21 => {
                    if matches!(self.read_extension()?, Step::Stop) {
                        break;
                    }
                }
                0x2c => {
                    if matches!(self.read_frame()?, Step::Stop) {
                        break;
                    }
                }
                _ => return Err(format!("unexpected gif block 0x{block:02x}")),
            }
        }
        if self.frames.is_empty() {
            return Err("gif has no frames".to_string());
        }
        Ok(DecodedAnimation {
            width: self.width as u32,
            height: self.height as u32,
            frames: self.frames,
            loop_count: self.loop_count,
        })
    }

    fn read_extension(&mut self) -> Result<Step, String> {
        let Some(&label) = self.bytes.get(self.pos) else {
            return Ok(Step::Stop);
        };
        self.pos += 1;
        match label {
            0xf9 => {
                let Some(&size) = self.bytes.get(self.pos) else {
                    return Ok(Step::Stop);
                };
                self.pos += 1;
                if size < 4 || self.pos + size as usize > self.bytes.len() {
                    return Err("truncated gif graphic control block".to_string());
                }
                let control = self.bytes[self.pos];
                self.disposal = (control >> 2) & 0x07;
                let delay =
                    u16::from_le_bytes([self.bytes[self.pos + 1], self.bytes[self.pos + 2]]);
                self.delay_ms = u64::from(delay) * 10;
                self.transparent = (control & 0x01 != 0).then_some(self.bytes[self.pos + 3]);
                self.pos += size as usize;
                if self.bytes.get(self.pos) == Some(&0) {
                    self.pos += 1;
                }
                Ok(Step::Continue)
            }
            0xff => {
                let Some(&size) = self.bytes.get(self.pos) else {
                    return Ok(Step::Stop);
                };
                self.pos += 1;
                let id_len = size as usize;
                if self.pos + id_len > self.bytes.len() {
                    return Ok(Step::Stop);
                }
                let id = &self.bytes[self.pos..self.pos + id_len];
                let is_loop_extension = id == b"NETSCAPE2.0" || id == b"ANIMEXTS1.0";
                self.pos += id_len;
                if is_loop_extension {
                    while let Some(&sub_size) = self.bytes.get(self.pos) {
                        self.pos += 1;
                        if sub_size == 0 {
                            break;
                        }
                        let len = sub_size as usize;
                        if self.pos + len > self.bytes.len() {
                            break;
                        }
                        if len >= 3 && self.bytes[self.pos] == 1 {
                            self.loop_count = Some(u32::from(u16::from_le_bytes([
                                self.bytes[self.pos + 1],
                                self.bytes[self.pos + 2],
                            ])));
                        }
                        self.pos += len;
                    }
                } else {
                    skip_sub_blocks(self.bytes, &mut self.pos);
                }
                Ok(Step::Continue)
            }
            _ => {
                skip_sub_blocks(self.bytes, &mut self.pos);
                Ok(Step::Continue)
            }
        }
    }

    fn read_frame(&mut self) -> Result<Step, String> {
        if self.pos + 9 > self.bytes.len() {
            return Err("truncated gif image descriptor".to_string());
        }
        let left = u16::from_le_bytes([self.bytes[self.pos], self.bytes[self.pos + 1]]) as usize;
        let top = u16::from_le_bytes([self.bytes[self.pos + 2], self.bytes[self.pos + 3]]) as usize;
        let frame_w =
            u16::from_le_bytes([self.bytes[self.pos + 4], self.bytes[self.pos + 5]]) as usize;
        let frame_h =
            u16::from_le_bytes([self.bytes[self.pos + 6], self.bytes[self.pos + 7]]) as usize;
        let flags = self.bytes[self.pos + 8];
        self.pos += 9;
        if frame_w as u32 > self.limits.max_edge || frame_h as u32 > self.limits.max_edge {
            return Err(format!(
                "gif frame is {frame_w}x{frame_h}, over the {} px edge limit",
                self.limits.max_edge
            ));
        }
        let frame_count = self.frames.len() + 1;
        if frame_count > self.limits.max_frames {
            return Err(format!(
                "gif has {frame_count} frames, over the {} frame limit",
                self.limits.max_frames
            ));
        }
        let pixels = self.canvas_pixels.saturating_mul(frame_count as u64);
        if pixels > self.limits.max_pixels {
            return Err(format!(
                "gif needs {pixels} pixels, over the {} pixel limit",
                self.limits.max_pixels
            ));
        }
        let local_table = if flags & 0x80 != 0 {
            let entries = 1usize << ((flags & 0x07) + 1);
            Some(read_palette(self.bytes, &mut self.pos, entries)?)
        } else {
            None
        };
        let interlaced = flags & 0x40 != 0;
        let Some(&min_code_size) = self.bytes.get(self.pos) else {
            return Ok(Step::Stop);
        };
        self.pos += 1;
        if !(2..=8).contains(&min_code_size) {
            return Err("invalid gif lzw code size".to_string());
        }
        let mut lzw = Vec::new();
        read_sub_blocks_into(self.bytes, &mut self.pos, &mut lzw);
        let indices = lzw_decode(&lzw, min_code_size, frame_w * frame_h)?;
        let palette = local_table
            .as_ref()
            .or(self.global_table.as_ref())
            .ok_or_else(|| "gif has no colour table".to_string())?;
        let saved = (self.disposal == 3).then(|| self.canvas.clone());
        let rows: Vec<usize> = if interlaced {
            interlaced_rows(frame_h)
        } else {
            (0..frame_h).collect()
        };
        let mut source_row = 0usize;
        for y in rows {
            for x in 0..frame_w {
                let index = indices[source_row * frame_w + x];
                let cx = left + x;
                let cy = top + y;
                if cx >= self.width || cy >= self.height {
                    continue;
                }
                if Some(index) == self.transparent {
                    continue;
                }
                let colour = palette
                    .get(index as usize)
                    .copied()
                    .unwrap_or([0, 0, 0, 255]);
                self.canvas[cy * self.width + cx] = colour;
            }
            source_row += 1;
        }
        let mut rgba = Vec::with_capacity(self.width * self.height * 4);
        for pixel in &self.canvas {
            rgba.extend_from_slice(pixel);
        }
        self.frames.push(AnimationFrame {
            delay_ms: self.delay_ms,
            width: self.width as u32,
            height: self.height as u32,
            rgba,
        });
        match self.disposal {
            2 => {
                for y in top..(top + frame_h).min(self.height) {
                    for x in left..(left + frame_w).min(self.width) {
                        self.canvas[y * self.width + x] = [0, 0, 0, 0];
                    }
                }
            }
            3 => {
                if let Some(saved) = saved {
                    self.canvas = saved;
                }
            }
            _ => {}
        }
        self.delay_ms = 0;
        self.disposal = 0;
        self.transparent = None;
        Ok(Step::Continue)
    }
}

fn read_palette(bytes: &[u8], pos: &mut usize, entries: usize) -> Result<Vec<[u8; 4]>, String> {
    if pos.saturating_add(entries * 3) > bytes.len() {
        return Err("truncated gif colour table".to_string());
    }
    let mut table = Vec::with_capacity(entries);
    for _ in 0..entries {
        table.push([bytes[*pos], bytes[*pos + 1], bytes[*pos + 2], 255]);
        *pos += 3;
    }
    Ok(table)
}

fn skip_sub_blocks(bytes: &[u8], pos: &mut usize) {
    loop {
        let Some(&len) = bytes.get(*pos) else {
            return;
        };
        *pos += 1;
        if len == 0 {
            return;
        }
        *pos = (*pos + len as usize).min(bytes.len());
    }
}

fn read_sub_blocks_into(bytes: &[u8], pos: &mut usize, out: &mut Vec<u8>) {
    loop {
        let Some(&len) = bytes.get(*pos) else {
            return;
        };
        *pos += 1;
        if len == 0 {
            return;
        }
        let end = (*pos + len as usize).min(bytes.len());
        out.extend_from_slice(&bytes[*pos..end]);
        *pos = end;
    }
}

fn interlaced_rows(height: usize) -> Vec<usize> {
    let mut rows = Vec::with_capacity(height);
    for (start, step) in [(0usize, 8usize), (4, 8), (2, 4), (1, 2)] {
        let mut row = start;
        while row < height {
            rows.push(row);
            row += step;
        }
    }
    rows
}

fn lzw_decode(data: &[u8], min_code_size: u8, expected: usize) -> Result<Vec<u8>, String> {
    let clear = 1u16 << min_code_size;
    let end = clear + 1;
    let mut code_size = min_code_size + 1;
    let mut dictionary: Vec<Vec<u8>> = Vec::with_capacity(4096);
    let reset = |dictionary: &mut Vec<Vec<u8>>| {
        dictionary.clear();
        for value in 0..clear {
            dictionary.push(vec![value as u8]);
        }
        dictionary.push(Vec::new());
        dictionary.push(Vec::new());
    };
    reset(&mut dictionary);
    let mut next = end + 1;
    let mut previous: Option<Vec<u8>> = None;
    let mut out = Vec::with_capacity(expected);
    let mut bit_pos = 0usize;
    loop {
        let code = read_code(data, bit_pos, code_size);
        let Some(code) = code else {
            break;
        };
        bit_pos += code_size as usize;
        if code == clear {
            reset(&mut dictionary);
            code_size = min_code_size + 1;
            next = end + 1;
            previous = None;
            continue;
        }
        if code == end {
            break;
        }
        let entry: Vec<u8> =
            if (code as usize) < dictionary.len() && (code as usize) < next as usize {
                dictionary[code as usize].clone()
            } else if code == next
                && let Some(prev) = &previous
            {
                let mut value = prev.clone();
                value.push(prev[0]);
                value
            } else {
                return Err("invalid gif lzw code".to_string());
            };
        out.extend_from_slice(&entry);
        if let Some(prev) = previous
            && next < 4096
        {
            let mut added = prev;
            added.push(entry[0]);
            if dictionary.len() <= next as usize {
                dictionary.push(added);
            } else {
                dictionary[next as usize] = added;
            }
            next += 1;
            if next == (1u16 << code_size) && code_size < 12 {
                code_size += 1;
            }
        }
        previous = Some(entry);
        if out.len() >= expected.saturating_add(expected / 4).max(expected + 64) {
            break;
        }
    }
    if out.len() < expected {
        out.resize(expected, 0);
    }
    out.truncate(expected);
    Ok(out)
}

fn read_code(data: &[u8], bit_pos: usize, code_size: u8) -> Option<u16> {
    let mut value = 0u16;
    for bit in 0..code_size {
        let position = bit_pos + bit as usize;
        let byte = *data.get(position / 8)?;
        let set = (byte >> (position % 8)) & 1;
        value |= u16::from(set) << bit;
    }
    Some(value)
}

/// Stateful animated player over decoded frames. Each player owns its own
/// clock; `tick` advances when the accumulated time passes a frame delay.
#[derive(Debug, Clone)]
pub struct AnimatedPlayer {
    id: u64,
    state: AnimatedPlayerState,
    frames: Vec<AnimationFrame>,
    source_width: u32,
    source_height: u32,
    current: usize,
    elapsed_ms: u64,
    pending_delay_ms: u64,
}

impl AnimatedPlayer {
    /// Decode `path` as a GIF or WebP animation and cap frame size at `max_px`.
    pub fn open(path: &std::path::Path, max_px: u32) -> Result<Self, String> {
        let bytes = fs::read(path).map_err(|error| error.to_string())?;
        let decoded = decode_animation(&bytes)?;
        let source_width = decoded.width;
        let source_height = decoded.height;
        let state = AnimatedPlayerState::new(max_px);
        let frames = decoded
            .frames
            .into_iter()
            .map(|frame| {
                let (width, height) = state.scaled_size(frame.width, frame.height);
                if width == frame.width && height == frame.height {
                    frame
                } else {
                    AnimationFrame {
                        delay_ms: frame.delay_ms,
                        width,
                        height,
                        rgba: scale_rgba(&frame, width, height),
                    }
                }
            })
            .collect();
        Ok(Self {
            id: next_player_id(),
            state,
            frames,
            source_width,
            source_height,
            current: 0,
            elapsed_ms: 0,
            pending_delay_ms: MIN_DELAY_MS,
        })
    }

    /// Build from already-decoded frames (tests and inline surfaces).
    pub fn from_frames(frames: Vec<AnimationFrame>, max_px: u32) -> Result<Self, String> {
        if frames.is_empty() {
            return Err("animation has no frames".to_string());
        }
        let source_width = frames.iter().map(|frame| frame.width).max().unwrap_or(0);
        let source_height = frames.iter().map(|frame| frame.height).max().unwrap_or(0);
        let state = AnimatedPlayerState::new(max_px);
        Ok(Self {
            id: next_player_id(),
            state,
            frames,
            source_width,
            source_height,
            current: 0,
            elapsed_ms: 0,
            pending_delay_ms: MIN_DELAY_MS,
        })
    }

    /// Stable identity for per-player frame caches.
    pub fn identity(&self) -> u64 {
        self.id
    }

    /// Original canvas size before the frame-size cap.
    pub fn source_size(&self) -> (u32, u32) {
        (self.source_width, self.source_height)
    }

    /// Start the clock and paint the first frame immediately.
    pub fn start(&mut self) -> &AnimationFrame {
        self.state.start();
        self.current = 0;
        self.elapsed_ms = 0;
        let delay = self.frames[0].delay_ms;
        self.pending_delay_ms = self.state.advance(delay);
        &self.frames[0]
    }

    pub fn stop(&mut self) {
        self.state.stop();
    }

    pub fn is_running(&self) -> bool {
        self.state.is_running()
    }

    pub fn frames(&self) -> u64 {
        self.state.frames()
    }

    /// Delay until the next frame paints.
    pub fn delay_ms(&self) -> u64 {
        self.pending_delay_ms.max(MIN_DELAY_MS)
    }

    pub fn current(&self) -> &AnimationFrame {
        &self.frames[self.current]
    }

    pub fn current_index(&self) -> usize {
        self.current
    }

    /// Jump to a saved frame index, ignoring an index past the frame count.
    pub fn seek_index(&mut self, index: usize) -> bool {
        if index >= self.frames.len() {
            return false;
        }
        self.current = index;
        self.elapsed_ms = 0;
        self.pending_delay_ms = self.frames[index].delay_ms.max(MIN_DELAY_MS);
        true
    }

    /// Advance the clock by `elapsed_ms`. Returns the active frame when a new
    /// frame was painted during this step.
    pub fn tick(&mut self, elapsed_ms: u64) -> Option<&AnimationFrame> {
        if !self.state.is_running() {
            return None;
        }
        self.elapsed_ms = self.elapsed_ms.saturating_add(elapsed_ms);
        let mut painted = false;
        while self.elapsed_ms >= self.pending_delay_ms {
            self.elapsed_ms -= self.pending_delay_ms;
            self.current = (self.current + 1) % self.frames.len();
            let delay = self.frames[self.current].delay_ms;
            self.pending_delay_ms = self.state.advance(delay);
            painted = true;
        }
        if painted {
            Some(&self.frames[self.current])
        } else {
            None
        }
    }
}

fn scale_rgba(frame: &AnimationFrame, width: u32, height: u32) -> Vec<u8> {
    if frame.width == 0 || frame.height == 0 || width == 0 || height == 0 {
        return Vec::new();
    }
    let mut out = vec![0u8; (width * height * 4) as usize];
    let source_stride = frame.width as usize * 4;
    let dest_stride = width as usize * 4;
    let x_map: Vec<usize> = (0..width)
        .map(|x| ((u64::from(x) * u64::from(frame.width)) / u64::from(width)) as usize * 4)
        .collect();
    for y in 0..height {
        let sy = ((u64::from(y) * u64::from(frame.height)) / u64::from(height)) as usize;
        let source_row = &frame.rgba[sy * source_stride..(sy + 1) * source_stride];
        let dest_row = &mut out[y as usize * dest_stride..(y as usize + 1) * dest_stride];
        for (x, sx) in x_map.iter().enumerate() {
            dest_row[x * 4..x * 4 + 4].copy_from_slice(&source_row[*sx..*sx + 4]);
        }
    }
    out
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    fn fixture(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "tinshell-media-animated-{}-{name}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// Synthetic two-frame 2x1 animated WebP: red then blue, 100 ms and 200 ms.
    pub(crate) fn tiny_webp() -> Vec<u8> {
        vec![
            0x52, 0x49, 0x46, 0x46, 0x84, 0x00, 0x00, 0x00, 0x57, 0x45, 0x42, 0x50, 0x56, 0x50,
            0x38, 0x58, 0x0a, 0x00, 0x00, 0x00, 0x02, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00,
            0x00, 0x00, 0x41, 0x4e, 0x49, 0x4d, 0x06, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
            0x00, 0x00, 0x41, 0x4e, 0x4d, 0x46, 0x28, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
            0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x00, 0x00, 0x64, 0x00, 0x00, 0x02, 0x56, 0x50,
            0x38, 0x4c, 0x0f, 0x00, 0x00, 0x00, 0x2f, 0x01, 0x00, 0x00, 0x00, 0x07, 0x10, 0xfd,
            0x8f, 0xfe, 0x07, 0x22, 0xa2, 0xff, 0x01, 0x00, 0x41, 0x4e, 0x4d, 0x46, 0x28, 0x00,
            0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x00, 0x00,
            0xc8, 0x00, 0x00, 0x00, 0x56, 0x50, 0x38, 0x4c, 0x0f, 0x00, 0x00, 0x00, 0x2f, 0x01,
            0x00, 0x00, 0x00, 0x07, 0x10, 0xd1, 0xff, 0xfe, 0x07, 0x22, 0xa2, 0xff, 0x01, 0x00,
        ]
    }

    /// Encode one GIF with two solid 2x1 frames using clear-code LZW streams.
    pub(crate) fn two_frame_gif() -> Vec<u8> {
        let mut gif = Vec::new();
        gif.extend_from_slice(b"GIF89a");
        gif.extend_from_slice(&2u16.to_le_bytes());
        gif.extend_from_slice(&1u16.to_le_bytes());
        gif.push(0x80); // global table, 2 entries
        gif.push(0);
        gif.push(0);
        // palette: red, blue
        gif.extend_from_slice(&[255, 0, 0, 0, 0, 255]);
        // frame 1: delay 10 centiseconds, red pixels
        gif.extend_from_slice(&[0x21, 0xf9, 0x04, 0x00, 10, 0, 0, 0]);
        gif.extend_from_slice(&[0x2c, 0, 0, 0, 0, 2, 0, 1, 0, 0]);
        gif.push(2);
        let data1 = lzw_stream(&[0, 0], 2);
        gif.push(data1.len() as u8);
        gif.extend_from_slice(&data1);
        gif.push(0);
        // frame 2: delay 20 centiseconds, blue pixels
        gif.extend_from_slice(&[0x21, 0xf9, 0x04, 0x00, 20, 0, 0, 0]);
        gif.extend_from_slice(&[0x2c, 0, 0, 0, 0, 2, 0, 1, 0, 0]);
        gif.push(2);
        let data2 = lzw_stream(&[1, 1], 2);
        gif.push(data2.len() as u8);
        gif.extend_from_slice(&data2);
        gif.push(0);
        gif.push(0x3b);
        gif
    }

    fn lzw_stream(indices: &[u8], min_code_size: u8) -> Vec<u8> {
        let clear = 1u16 << min_code_size;
        let end = clear + 1;
        let code_size = min_code_size + 1;
        let mut bits = Vec::new();
        let emit = |code: u16, bits: &mut Vec<u8>| {
            for bit in 0..code_size {
                bits.push(((code >> bit) & 1) as u8);
            }
        };
        for index in indices {
            emit(clear, &mut bits);
            emit(u16::from(*index), &mut bits);
        }
        emit(clear, &mut bits);
        emit(end, &mut bits);
        let mut out = Vec::new();
        for chunk in bits.chunks(8) {
            let mut byte = 0u8;
            for (bit, value) in chunk.iter().enumerate() {
                byte |= value << bit;
            }
            out.push(byte);
        }
        out
    }

    #[test]
    fn clock_tracks_frames_and_minimum_delay() {
        let mut player = AnimatedPlayerState::new(FRAME_PX as u32);
        assert!(!player.is_running());
        player.start();
        assert!(player.is_running());
        assert_eq!(player.advance(0), MIN_DELAY_MS);
        assert_eq!(player.advance(80), 80);
        assert_eq!(player.frames(), 2);
        player.stop();
        assert!(!player.is_running());
    }

    #[test]
    fn scaled_size_fits_within_cap_without_upscaling() {
        let player = AnimatedPlayerState::new(96);
        assert_eq!(player.scaled_size(48, 32), (48, 32));
        assert_eq!(player.scaled_size(192, 96), (96, 48));
        assert_eq!(player.scaled_size(0, 96), (0, 0));
        assert_eq!(player.max_px(), 96);
    }

    fn with_loop_count(mut bytes: Vec<u8>, loops: u16) -> Vec<u8> {
        let mut extension = vec![0x21, 0xff, 0x0b];
        extension.extend_from_slice(b"NETSCAPE2.0");
        extension.extend_from_slice(&[0x03, 0x01]);
        extension.extend_from_slice(&loops.to_le_bytes());
        extension.push(0);
        bytes.splice(19..19, extension);
        bytes
    }

    #[test]
    fn gif_netscape_loop_count_is_decoded() {
        let plain = decode_gif(&two_frame_gif()).unwrap();
        assert_eq!(plain.loop_count, None);
        let looping = decode_gif(&with_loop_count(two_frame_gif(), 0)).unwrap();
        assert_eq!(looping.loop_count, Some(0));
        assert_eq!(looping.frames.len(), 2);
        let finite = decode_gif(&with_loop_count(two_frame_gif(), 3)).unwrap();
        assert_eq!(finite.loop_count, Some(3));
    }

    fn gif_limits() -> GifDecodeLimits {
        GifDecodeLimits {
            max_edge: 4096,
            max_frames: 300,
            max_pixels: 64_000_000,
        }
    }

    fn gif_header(width: u16, height: u16) -> Vec<u8> {
        let mut gif = Vec::new();
        gif.extend_from_slice(b"GIF89a");
        gif.extend_from_slice(&width.to_le_bytes());
        gif.extend_from_slice(&height.to_le_bytes());
        gif.extend_from_slice(&[0, 0, 0]);
        gif
    }

    fn append_truncated_frame_descriptor(gif: &mut Vec<u8>, width: u16, height: u16) {
        gif.push(0x2c);
        gif.extend_from_slice(&[0, 0, 0, 0]);
        gif.extend_from_slice(&width.to_le_bytes());
        gif.extend_from_slice(&height.to_le_bytes());
        gif.push(0);
    }

    #[test]
    fn gif_limits_reject_oversized_header_before_allocating_or_decoding() {
        let header = gif_header(5000, 1);
        let error = decode_gif_with_limits(&header, gif_limits()).unwrap_err();
        assert_eq!(error, "gif is 5000x1, over the 4096 px edge limit");
        assert_eq!(decode_gif(&header).unwrap_err(), "gif has no frames");

        let wide = gif_header(4, 4);
        let tight = GifDecodeLimits {
            max_pixels: 8,
            ..gif_limits()
        };
        let error = decode_gif_with_limits(&wide, tight).unwrap_err();
        assert_eq!(error, "gif needs 16 pixels, over the 8 pixel limit");
    }

    #[test]
    fn gif_limits_reject_frame_count_and_pixels_at_the_descriptor() {
        let mut over_frames = two_frame_gif();
        over_frames.pop();
        append_truncated_frame_descriptor(&mut over_frames, 2, 1);
        let limits = GifDecodeLimits {
            max_frames: 2,
            ..gif_limits()
        };
        let error = decode_gif_with_limits(&over_frames, limits).unwrap_err();
        assert_eq!(error, "gif has 3 frames, over the 2 frame limit");
        // Unbounded decode stops at the missing code-size byte and keeps the
        // two complete frames, proving the rejection happened before decode.
        assert_eq!(decode_gif(&over_frames).unwrap().frames.len(), 2);

        let mut over_pixels = two_frame_gif();
        over_pixels.pop();
        append_truncated_frame_descriptor(&mut over_pixels, 2, 1);
        let limits = GifDecodeLimits {
            max_pixels: 3,
            ..gif_limits()
        };
        let error = decode_gif_with_limits(&over_pixels, limits).unwrap_err();
        assert_eq!(error, "gif needs 4 pixels, over the 3 pixel limit");

        let mut over_frame_edge = two_frame_gif();
        over_frame_edge.pop();
        append_truncated_frame_descriptor(&mut over_frame_edge, 5000, 1);
        let error = decode_gif_with_limits(&over_frame_edge, gif_limits()).unwrap_err();
        assert_eq!(error, "gif frame is 5000x1, over the 4096 px edge limit");
    }

    #[test]
    fn gif_frames_decode_with_delays_pixels_and_transparency() {
        let decoded = decode_gif(&two_frame_gif()).unwrap();
        assert_eq!((decoded.width, decoded.height), (2, 1));
        assert_eq!(decoded.frames.len(), 2);
        assert_eq!(decoded.frames[0].delay_ms, 100);
        assert_eq!(decoded.frames[0].pixel(0, 0), [255, 0, 0, 255]);
        assert_eq!(decoded.frames[1].delay_ms, 200);
        assert_eq!(decoded.frames[1].pixel(1, 0), [0, 0, 255, 255]);
    }

    #[test]
    fn webp_animation_decodes_frames_and_delays() {
        let decoded = decode_animation(&tiny_webp()).unwrap();
        assert_eq!((decoded.width, decoded.height), (2, 1));
        assert_eq!(decoded.frames.len(), 2);
        assert_eq!(decoded.frames[0].delay_ms, 100);
        assert_eq!(decoded.frames[0].pixel(0, 0), [255, 0, 0, 255]);
        assert_eq!(decoded.frames[1].delay_ms, 200);
        let [red, green, blue, alpha] = decoded.frames[1].pixel(1, 0);
        assert!(red <= 4 && green <= 4 && blue >= 250 && alpha == 255);
    }

    #[test]
    fn player_advances_on_its_own_clock_and_counts_painted_frames() {
        let dir = fixture("player");
        let path = dir.join("loop.gif");
        fs::write(&path, two_frame_gif()).unwrap();
        let mut player = AnimatedPlayer::open(&path, 96).unwrap();
        assert_eq!(player.frames(), 0);
        player.start();
        assert_eq!(player.frames(), 1);
        assert_eq!(player.current_index(), 0);
        assert!(player.tick(50).is_none());
        assert_eq!(player.tick(60).unwrap().pixel(0, 0), [0, 0, 255, 255]);
        assert_eq!(player.frames(), 2);
        assert_eq!(player.current_index(), 1);
        player.stop();
        assert!(player.tick(1000).is_none());
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn scaled_animation_respects_the_cap() {
        let dir = fixture("scaled");
        let path = dir.join("loop.gif");
        fs::write(&path, two_frame_gif()).unwrap();
        let player = AnimatedPlayer::open(&path, 1).unwrap();
        assert_eq!(player.current().width, 1);
        assert_eq!(player.current().height, 1);
        assert_eq!(player.current().pixel(0, 0), [255, 0, 0, 255]);
        assert_eq!(player.source_size(), (2, 1));
        let _ = fs::remove_dir_all(dir);
    }
}
