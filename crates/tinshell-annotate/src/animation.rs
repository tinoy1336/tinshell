//! GIF animation decoding, frame compositing and encoding for annotate.

use std::fs;
use std::path::Path;
use std::sync::Arc;

use cairo::{Format, ImageSurface};
use tinshell_media::animated::{AnimationFrame, MIN_DELAY_MS, decode_gif};

use crate::export::render_composite;
use crate::tools::Stroke;

/// Maximum GIF frames kept in memory for one editor.
pub const MAX_ANIMATION_FRAMES: usize = 300;
/// Maximum GIF canvas edge in pixels.
pub const MAX_ANIMATION_EDGE: u32 = 4096;
/// Maximum total pixels across all GIF frames.
pub const MAX_ANIMATION_PIXELS: u64 = 64_000_000;

/// One decoded GIF animation bound to its editor image.
#[derive(Clone, Debug)]
pub struct Animation {
    pub width: u32,
    pub height: u32,
    pub frames: Arc<Vec<AnimationFrame>>,
    /// Netscape loop count as stored in the GIF: `None` absent, `Some(0)`
    /// infinite, `Some(n)` finite.
    pub loop_count: Option<u32>,
}

/// True when the bytes start with a GIF87a or GIF89a signature.
pub fn is_gif_bytes(bytes: &[u8]) -> bool {
    bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a")
}

fn validate_decoded(decoded: &tinshell_media::animated::DecodedAnimation) -> Result<(), String> {
    if decoded.width == 0 || decoded.height == 0 {
        return Err("gif has no canvas".to_string());
    }
    if decoded.width > MAX_ANIMATION_EDGE || decoded.height > MAX_ANIMATION_EDGE {
        return Err(format!(
            "gif is {}x{}, over the {MAX_ANIMATION_EDGE} px edge limit",
            decoded.width, decoded.height
        ));
    }
    if decoded.frames.len() > MAX_ANIMATION_FRAMES {
        return Err(format!(
            "gif has {} frames, over the {MAX_ANIMATION_FRAMES} frame limit",
            decoded.frames.len()
        ));
    }
    let pixels = u64::from(decoded.width) * u64::from(decoded.height) * decoded.frames.len() as u64;
    if pixels > MAX_ANIMATION_PIXELS {
        return Err(format!(
            "gif needs {pixels} pixels, over the {MAX_ANIMATION_PIXELS} pixel limit"
        ));
    }
    Ok(())
}

/// Convert one straight-RGBA frame to a premultiplied Cairo ARGB32 surface.
pub fn surface_from_straight_rgba(
    width: u32,
    height: u32,
    rgba: &[u8],
) -> Result<ImageSurface, String> {
    if width == 0 || height == 0 {
        return Err("empty animation frame".to_string());
    }
    if rgba.len() != (u64::from(width) * u64::from(height) * 4) as usize {
        return Err("animation frame pixel buffer is the wrong size".to_string());
    }
    let stride = Format::ARgb32
        .stride_for_width(width)
        .map_err(|error| error.to_string())?;
    let mut data = vec![0u8; stride as usize * height as usize];
    for y in 0..height as usize {
        for x in 0..width as usize {
            let src = (y * width as usize + x) * 4;
            let (r, g, b, a) = (rgba[src], rgba[src + 1], rgba[src + 2], rgba[src + 3]);
            let premultiply = |channel: u8| ((u32::from(channel) * u32::from(a) + 127) / 255) as u8;
            let dst = y * stride as usize + x * 4;
            if cfg!(target_endian = "little") {
                data[dst] = premultiply(b);
                data[dst + 1] = premultiply(g);
                data[dst + 2] = premultiply(r);
                data[dst + 3] = a;
            } else {
                data[dst] = a;
                data[dst + 1] = premultiply(r);
                data[dst + 2] = premultiply(g);
                data[dst + 3] = premultiply(b);
            }
        }
    }
    ImageSurface::create_for_data(data, Format::ARgb32, width as i32, height as i32, stride)
        .map_err(|error| error.to_string())
}

/// Extract one premultiplied ARGB32 surface as straight RGBA bytes.
pub fn straight_rgba_from_surface(surface: &ImageSurface) -> Result<(u32, u32, Vec<u8>), String> {
    surface.flush();
    let width = surface.width();
    let height = surface.height();
    if width <= 0 || height <= 0 {
        return Err("empty image surface".to_string());
    }
    let stride = surface.stride() as usize;
    let mut rgba = vec![0u8; width as usize * height as usize * 4];
    surface
        .with_data(|data| {
            let unpremultiply = |channel: u8, alpha: u8| -> u8 {
                if alpha == 0 {
                    return 0;
                }
                ((u32::from(channel) * 255 + u32::from(alpha) / 2) / u32::from(alpha)).min(255)
                    as u8
            };
            for y in 0..height as usize {
                for x in 0..width as usize {
                    let src = y * stride + x * 4;
                    let dst = (y * width as usize + x) * 4;
                    let (r, g, b, a) = if cfg!(target_endian = "little") {
                        (data[src + 2], data[src + 1], data[src], data[src + 3])
                    } else {
                        (data[src + 1], data[src + 2], data[src + 3], data[src])
                    };
                    rgba[dst] = unpremultiply(r, a);
                    rgba[dst + 1] = unpremultiply(g, a);
                    rgba[dst + 2] = unpremultiply(b, a);
                    rgba[dst + 3] = a;
                }
            }
        })
        .map_err(|error| error.to_string())?;
    Ok((width as u32, height as u32, rgba))
}

/// Decode GIF bytes into the first-frame surface and its animation.
pub fn decode_gif_document(bytes: &[u8]) -> Result<(ImageSurface, Animation), String> {
    let decoded = decode_gif(bytes).map_err(|error| format!("cannot decode gif: {error}"))?;
    validate_decoded(&decoded)?;
    let first = decoded
        .frames
        .first()
        .ok_or_else(|| "gif has no frames".to_string())?;
    let surface = surface_from_straight_rgba(decoded.width, decoded.height, &first.rgba)?;
    let animation = Animation {
        width: decoded.width,
        height: decoded.height,
        frames: Arc::new(decoded.frames),
        loop_count: decoded.loop_count,
    };
    Ok((surface, animation))
}

/// Read and decode one annotate document, returning its first frame surface
/// and the GIF animation when the file is a GIF.
pub fn decode_document_file(path: &Path) -> Result<(ImageSurface, Option<Animation>), String> {
    let bytes = fs::read(path).map_err(|error| format!("image io failed: {error}"))?;
    if is_gif_bytes(&bytes) {
        let (surface, animation) = decode_gif_document(&bytes)?;
        Ok((surface, Some(animation)))
    } else {
        let surface = tinshell_ui::decode_still(&bytes).map_err(|error| error.to_string())?;
        Ok((surface, None))
    }
}

fn composite_frame(
    width: u32,
    height: u32,
    rgba: &[u8],
    strokes: &[Stroke],
) -> Result<Vec<u8>, String> {
    let surface = surface_from_straight_rgba(width, height, rgba)?;
    let composite = render_composite(&surface, strokes).map_err(|error| error.to_string())?;
    let (_, _, out) = straight_rgba_from_surface(&composite)?;
    Ok(out)
}

/// Encode the document as a GIF: every animation frame when present, or one
/// frame from `surface`, with the shared strokes applied to each frame.
pub fn encode_gif(
    surface: &ImageSurface,
    animation: Option<&Animation>,
    strokes: &[Stroke],
) -> Result<Vec<u8>, String> {
    let mut frames: Vec<(image::RgbaImage, u64)> = Vec::new();
    match animation {
        Some(animation) if !animation.frames.is_empty() => {
            for frame in animation.frames.iter() {
                let rgba = composite_frame(frame.width, frame.height, &frame.rgba, strokes)?;
                let image = image::RgbaImage::from_raw(frame.width, frame.height, rgba)
                    .ok_or_else(|| "gif frame buffer is the wrong size".to_string())?;
                frames.push((image, frame.delay_ms.max(MIN_DELAY_MS)));
            }
        }
        _ => {
            let (width, height, rgba) = straight_rgba_from_surface(surface)?;
            let rgba = composite_frame(width, height, &rgba, strokes)?;
            let image = image::RgbaImage::from_raw(width, height, rgba)
                .ok_or_else(|| "gif frame buffer is the wrong size".to_string())?;
            frames.push((image, MIN_DELAY_MS));
        }
    }
    let mut bytes = Vec::new();
    {
        let mut encoder = image::codecs::gif::GifEncoder::new(&mut bytes);
        if let Some(animation) = animation {
            match animation.loop_count {
                Some(0) => {
                    encoder
                        .set_repeat(image::codecs::gif::Repeat::Infinite)
                        .map_err(|error| format!("gif encode failed: {error}"))?;
                }
                Some(count) => {
                    encoder
                        .set_repeat(image::codecs::gif::Repeat::Finite(
                            count.min(u16::MAX as u32) as u16,
                        ))
                        .map_err(|error| format!("gif encode failed: {error}"))?;
                }
                None => {}
            }
        }
        for (image, delay_ms) in frames {
            let delay =
                image::Delay::from_numer_denom_ms(delay_ms.min(u64::from(u32::MAX)) as u32, 1);
            let frame = image::Frame::from_parts(image, 0, 0, delay);
            encoder
                .encode_frame(frame)
                .map_err(|error| format!("gif encode failed: {error}"))?;
        }
    }
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::codecs::gif::Repeat;
    use image::{Delay, Frame, Rgba, RgbaImage};

    fn gif_fixture(loop_count: Option<u16>, frames: &[([u8; 4], u32)]) -> Vec<u8> {
        let mut bytes = Vec::new();
        {
            let mut encoder = image::codecs::gif::GifEncoder::new(&mut bytes);
            match loop_count {
                Some(0) => encoder.set_repeat(Repeat::Infinite).unwrap(),
                Some(count) => encoder.set_repeat(Repeat::Finite(count)).unwrap(),
                None => {}
            }
            for (colour, delay_ms) in frames {
                let image = RgbaImage::from_pixel(4, 4, Rgba(*colour));
                encoder
                    .encode_frame(Frame::from_parts(
                        image,
                        0,
                        0,
                        Delay::from_numer_denom_ms(*delay_ms, 1),
                    ))
                    .unwrap();
            }
        }
        bytes
    }

    fn sized_gif(width: u32, height: u32, frames: usize) -> Vec<u8> {
        let mut bytes = Vec::new();
        {
            let mut encoder = image::codecs::gif::GifEncoder::new(&mut bytes);
            for _ in 0..frames {
                let image = RgbaImage::from_pixel(width, height, Rgba([10, 20, 30, 255]));
                encoder
                    .encode_frame(Frame::from_parts(
                        image,
                        0,
                        0,
                        Delay::from_numer_denom_ms(50, 1),
                    ))
                    .unwrap();
            }
        }
        bytes
    }

    #[test]
    fn decode_gif_document_keeps_frames_delays_loop_and_first_frame() {
        let bytes = gif_fixture(Some(0), &[([255, 0, 0, 255], 100), ([0, 0, 255, 255], 200)]);
        assert!(is_gif_bytes(&bytes));
        let (surface, animation) = decode_gif_document(&bytes).unwrap();
        assert_eq!((surface.width(), surface.height()), (4, 4));
        assert_eq!(animation.width, 4);
        assert_eq!(animation.height, 4);
        assert_eq!(animation.frames.len(), 2);
        assert_eq!(animation.frames[0].delay_ms, 100);
        assert_eq!(animation.frames[1].delay_ms, 200);
        assert_eq!(animation.loop_count, Some(0));
        let (_, _, rgba) = straight_rgba_from_surface(&surface).unwrap();
        assert_eq!(&rgba[0..4], &[255, 0, 0, 255]);
    }

    #[test]
    fn encode_gif_applies_shared_strokes_to_every_frame_and_preserves_loop() {
        let bytes = gif_fixture(Some(0), &[([255, 0, 0, 255], 100), ([0, 0, 255, 255], 200)]);
        let (surface, animation) = decode_gif_document(&bytes).unwrap();
        let stroke = Stroke::Arrow {
            colour: "#0000ff".into(),
            width: 20.0,
            from: [0.0, 2.0],
            to: [4.0, 2.0],
        };
        let encoded = encode_gif(&surface, Some(&animation), &[stroke]).unwrap();
        assert!(is_gif_bytes(&encoded));
        let decoded = tinshell_media::animated::decode_gif(&encoded).unwrap();
        assert_eq!(decoded.frames.len(), 2);
        assert_eq!(decoded.loop_count, Some(0));
        assert_eq!(decoded.frames[0].delay_ms, 100);
        assert_eq!(decoded.frames[1].delay_ms, 200);
        for frame in &decoded.frames {
            let [r, g, b, a] = frame.pixel(2, 2);
            assert!(b > 180 && r < 80 && g < 80 && a == 255, "{r},{g},{b},{a}");
        }
    }

    #[test]
    fn encode_gif_handles_a_still_surface_and_clamps_zero_delays() {
        let bytes = gif_fixture(Some(0), &[([255, 0, 0, 255], 100)]);
        let (surface, _) = decode_gif_document(&bytes).unwrap();
        let single = encode_gif(&surface, None, &[]).unwrap();
        let decoded = tinshell_media::animated::decode_gif(&single).unwrap();
        assert_eq!(decoded.frames.len(), 1);
        assert_eq!(decoded.loop_count, None);
        assert_eq!((decoded.width, decoded.height), (4, 4));
        assert_eq!(decoded.frames[0].pixel(1, 1), [255, 0, 0, 255]);

        let zero = gif_fixture(Some(0), &[([255, 0, 0, 255], 0), ([0, 255, 0, 255], 0)]);
        let (surface, animation) = decode_gif_document(&zero).unwrap();
        let encoded = encode_gif(&surface, Some(&animation), &[]).unwrap();
        let decoded = tinshell_media::animated::decode_gif(&encoded).unwrap();
        assert_eq!(decoded.frames[0].delay_ms, MIN_DELAY_MS);
        assert_eq!(decoded.frames[1].delay_ms, MIN_DELAY_MS);
    }

    #[test]
    fn decode_gif_document_refuses_over_cap_animations() {
        let edge = sized_gif(MAX_ANIMATION_EDGE + 1, 1, 1);
        let error = decode_gif_document(&edge).unwrap_err();
        assert!(error.contains("edge limit"), "{error}");

        let frames = sized_gif(1, 1, MAX_ANIMATION_FRAMES + 1);
        let error = decode_gif_document(&frames).unwrap_err();
        assert!(error.contains("frame limit"), "{error}");
    }
}
