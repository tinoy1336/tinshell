//! Pure Rust GIF frame decoder with bounded limits.

use super::*;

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

pub(crate) enum Step {
    Continue,
    Stop,
}

pub(crate) struct GifDecoder<'a> {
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

struct FrameDescriptor {
    left: usize,
    top: usize,
    width: usize,
    height: usize,
    local_table: Option<Vec<[u8; 4]>>,
    interlaced: bool,
}

fn paint_frame(
    canvas: &mut [[u8; 4]],
    canvas_width: usize,
    canvas_height: usize,
    descriptor: &FrameDescriptor,
    indices: &[u8],
    palette: &[[u8; 4]],
    transparent: Option<u8>,
) {
    let rows: Vec<usize> = if descriptor.interlaced {
        interlaced_rows(descriptor.height)
    } else {
        (0..descriptor.height).collect()
    };
    let mut source_row = 0usize;
    for y in rows {
        for x in 0..descriptor.width {
            let index = indices[source_row * descriptor.width + x];
            let cx = descriptor.left + x;
            let cy = descriptor.top + y;
            if cx >= canvas_width || cy >= canvas_height {
                continue;
            }
            if Some(index) == transparent {
                continue;
            }
            let colour = palette
                .get(index as usize)
                .copied()
                .unwrap_or([0, 0, 0, 255]);
            canvas[cy * canvas_width + cx] = colour;
        }
        source_row += 1;
    }
}

impl GifDecoder<'_> {
    fn read_frame_descriptor(&mut self) -> Result<FrameDescriptor, String> {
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
        Ok(FrameDescriptor {
            left,
            top,
            width: frame_w,
            height: frame_h,
            local_table,
            interlaced: flags & 0x40 != 0,
        })
    }

    fn push_frame(&mut self) {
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
    }

    fn dispose_frame(&mut self, descriptor: &FrameDescriptor, saved: Option<Vec<[u8; 4]>>) {
        match self.disposal {
            2 => {
                for y in descriptor.top..(descriptor.top + descriptor.height).min(self.height) {
                    for x in descriptor.left..(descriptor.left + descriptor.width).min(self.width) {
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
    }

    fn read_frame(&mut self) -> Result<Step, String> {
        let descriptor = self.read_frame_descriptor()?;
        let Some(&min_code_size) = self.bytes.get(self.pos) else {
            return Ok(Step::Stop);
        };
        self.pos += 1;
        if !(2..=8).contains(&min_code_size) {
            return Err("invalid gif lzw code size".to_string());
        }
        let mut lzw = Vec::new();
        read_sub_blocks_into(self.bytes, &mut self.pos, &mut lzw);
        let indices = lzw_decode(&lzw, min_code_size, descriptor.width * descriptor.height)?;
        let palette = descriptor
            .local_table
            .as_ref()
            .or(self.global_table.as_ref())
            .ok_or_else(|| "gif has no colour table".to_string())?;
        let saved = (self.disposal == 3).then(|| self.canvas.clone());
        paint_frame(
            &mut self.canvas,
            self.width,
            self.height,
            &descriptor,
            &indices,
            palette,
            self.transparent,
        );
        self.push_frame();
        self.dispose_frame(&descriptor, saved);
        self.delay_ms = 0;
        self.disposal = 0;
        self.transparent = None;
        Ok(Step::Continue)
    }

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
}

pub(crate) fn read_palette(
    bytes: &[u8],
    pos: &mut usize,
    entries: usize,
) -> Result<Vec<[u8; 4]>, String> {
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

pub(crate) fn skip_sub_blocks(bytes: &[u8], pos: &mut usize) {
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

pub(crate) fn read_sub_blocks_into(bytes: &[u8], pos: &mut usize, out: &mut Vec<u8>) {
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

pub(crate) fn interlaced_rows(height: usize) -> Vec<usize> {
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

pub(crate) fn lzw_decode(
    data: &[u8],
    min_code_size: u8,
    expected: usize,
) -> Result<Vec<u8>, String> {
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

pub(crate) fn read_code(data: &[u8], bit_pos: usize, code_size: u8) -> Option<u16> {
    let mut value = 0u16;
    for bit in 0..code_size {
        let position = bit_pos + bit as usize;
        let byte = *data.get(position / 8)?;
        let set = (byte >> (position % 8)) & 1;
        value |= u16::from(set) << bit;
    }
    Some(value)
}
