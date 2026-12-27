//! Shared album/cover art lookup and decoding for audio files.
//!
//! Media uses this for its transport cover art and Files preview can call the
//! same path to show artwork for audio entries without duplicating extraction.

use std::path::{Path, PathBuf};

use crate::pipeline::Frame;

/// Maximum audio file size scanned for embedded artwork.
const MAX_SCAN_BYTES: u64 = 64 * 1024 * 1024;
/// Maximum folder cover image size read from disk.
const MAX_FOLDER_IMAGE_BYTES: u64 = 32 * 1024 * 1024;
/// Folder image names considered cover art, highest priority first.
const FOLDER_COVER_STEMS: &[&str] = &["cover", "folder", "album", "albumart", "front"];
const IMAGE_EXTENSIONS: &[&str] = &["jpg", "jpeg", "png", "webp"];

/// Source of one decoded cover art image.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CoverArtSource {
    Embedded,
    Folder(PathBuf),
}

/// Decoded cover art in straight RGBA pixels.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CoverArt {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
    pub source: CoverArtSource,
}

impl CoverArt {
    /// Convert decoded straight RGBA into the media pipeline frame shape.
    pub fn into_frame(self) -> Frame {
        Frame {
            width: self.width,
            height: self.height,
            rgba: self.rgba,
        }
    }
}

fn decode_bytes(bytes: &[u8], source: CoverArtSource) -> Option<CoverArt> {
    let image = image::load_from_memory(bytes).ok()?.to_rgba8();
    let (width, height) = (image.width(), image.height());
    (width > 0 && height > 0).then(|| CoverArt {
        width,
        height,
        rgba: image.into_raw(),
        source,
    })
}

pub(crate) fn cover_art_from_bytes(bytes: &[u8]) -> Option<CoverArt> {
    decode_bytes(bytes, CoverArtSource::Embedded)
}

fn be_u32(bytes: &[u8]) -> usize {
    u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]) as usize
}

fn syncsafe_u32(bytes: &[u8]) -> usize {
    ((bytes[0] as usize & 0x7f) << 21)
        | ((bytes[1] as usize & 0x7f) << 14)
        | ((bytes[2] as usize & 0x7f) << 7)
        | (bytes[3] as usize & 0x7f)
}

/// Find the folder cover image for an audio file: `cover`, `folder`,
/// `album`, `albumart`, `front`, or an image named after the folder.
pub fn folder_cover_path(audio_path: &Path) -> Option<PathBuf> {
    let dir = if audio_path.is_dir() {
        audio_path
    } else {
        audio_path.parent()?
    };
    if dir.as_os_str().is_empty() {
        return None;
    }
    let folder_name = dir
        .file_name()
        .map(|name| name.to_string_lossy().to_lowercase());
    let mut best: Option<(usize, String, PathBuf)> = None;
    for entry in std::fs::read_dir(dir).ok()?.flatten() {
        let metadata = entry.metadata().ok()?;
        if !metadata.is_file() || metadata.len() > MAX_FOLDER_IMAGE_BYTES {
            continue;
        }
        let name = entry.file_name().to_string_lossy().to_lowercase();
        let Some((stem, ext)) = name.rsplit_once('.') else {
            continue;
        };
        if !IMAGE_EXTENSIONS.contains(&ext) {
            continue;
        }
        let rank = FOLDER_COVER_STEMS
            .iter()
            .position(|candidate| *candidate == stem)
            .or_else(|| {
                folder_name
                    .as_deref()
                    .filter(|folder| *folder == stem)
                    .map(|_| FOLDER_COVER_STEMS.len())
            });
        let Some(rank) = rank else {
            continue;
        };
        let candidate = (rank, name, entry.path());
        if best
            .as_ref()
            .is_none_or(|current| (candidate.0, &candidate.1) < (current.0, &current.1))
        {
            best = Some(candidate);
        }
    }
    best.map(|(_, _, path)| path)
}

fn find_id3_apic(data: &[u8]) -> Option<&[u8]> {
    if data.len() < 10 || &data[..3] != b"ID3" {
        return None;
    }
    let version = data[3];
    if !(2..=4).contains(&version) {
        return None;
    }
    let flags = data[5];
    let tag_size = syncsafe_u32(&data[6..10]);
    let end = (10 + tag_size).min(data.len());
    let mut pos = 10;
    if flags & 0x40 != 0 {
        let ext_size = if version == 4 {
            if pos + 4 > end {
                return None;
            }
            syncsafe_u32(&data[pos..pos + 4])
        } else {
            if pos + 4 > end {
                return None;
            }
            4 + be_u32(&data[pos..pos + 4])
        };
        pos = pos.saturating_add(ext_size);
    }
    let mut front = None;
    let mut first = None;
    while pos < end {
        let (id_len, header_len, frame_size) = if version == 2 {
            if pos + 6 > end {
                break;
            }
            let size = ((data[pos + 3] as usize) << 16)
                | ((data[pos + 4] as usize) << 8)
                | (data[pos + 5] as usize);
            (3usize, 6usize, size)
        } else {
            if pos + 10 > end {
                break;
            }
            let size = if version == 4 {
                syncsafe_u32(&data[pos + 4..pos + 8])
            } else {
                be_u32(&data[pos + 4..pos + 8])
            };
            (4usize, 10usize, size)
        };
        if frame_size == 0 || pos + header_len + frame_size > end {
            break;
        }
        let frame_id = &data[pos..pos + id_len];
        if frame_id == b"APIC" || frame_id == b"PIC" {
            let payload = &data[pos + header_len..pos + header_len + frame_size];
            if let Some((picture_type, image)) = parse_id3_picture(payload, frame_id == b"PIC") {
                if picture_type == 3 && front.is_none() {
                    front = Some(image);
                }
                if first.is_none() {
                    first = Some(image);
                }
            }
        }
        pos += header_len + frame_size;
    }
    front.or(first)
}

fn parse_id3_picture(payload: &[u8], v22: bool) -> Option<(u8, &[u8])> {
    if payload.is_empty() {
        return None;
    }
    let encoding = payload[0];
    let mut index = 1usize;
    if v22 {
        if payload.len() < 5 {
            return None;
        }
        index = 4;
    } else {
        let mime_end = payload[index..].iter().position(|byte| *byte == 0)? + index;
        index = mime_end + 1;
    }
    let picture_type = *payload.get(index)?;
    index += 1;
    if encoding == 0 || encoding == 3 {
        let end = payload[index..].iter().position(|byte| *byte == 0)? + index;
        index = end + 1;
    } else {
        while index + 1 < payload.len() && !(payload[index] == 0 && payload[index + 1] == 0) {
            index += 2;
        }
        index = (index + 2).min(payload.len());
    }
    let image = payload.get(index..)?;
    (!image.is_empty()).then_some((picture_type, image))
}

fn parse_flac_picture(payload: &[u8]) -> Option<(u32, &[u8])> {
    if payload.len() < 32 {
        return None;
    }
    let picture_type = be_u32(&payload[0..4]) as u32;
    let mut index = 4usize;
    let mime_len = be_u32(payload.get(index..index + 4)?);
    index += 4 + mime_len;
    let desc_len = be_u32(payload.get(index..index + 4)?);
    index += 4 + desc_len;
    index += 16; // width, height, depth, colours
    let data_len = be_u32(payload.get(index..index + 4)?);
    index += 4;
    let image = payload.get(index..index + data_len)?;
    (!image.is_empty()).then_some((picture_type, image))
}

fn find_flac_picture(data: &[u8]) -> Option<&[u8]> {
    if data.len() < 8 || &data[..4] != b"fLaC" {
        return None;
    }
    let mut pos = 4usize;
    let mut front = None;
    let mut first = None;
    loop {
        if pos + 4 > data.len() {
            break;
        }
        let header = data[pos];
        let last = header & 0x80 != 0;
        let block_type = header & 0x7f;
        let length = ((data[pos + 1] as usize) << 16)
            | ((data[pos + 2] as usize) << 8)
            | (data[pos + 3] as usize);
        let payload_start = pos + 4;
        let payload_end = (payload_start + length).min(data.len());
        if block_type == 6 {
            if let Some((picture_type, image)) =
                parse_flac_picture(&data[payload_start..payload_end])
            {
                if picture_type == 3 && front.is_none() {
                    front = Some(image);
                }
                if first.is_none() {
                    first = Some(image);
                }
            }
        }
        pos = payload_start + length;
        if last {
            break;
        }
    }
    front.or(first)
}

fn find_mp4_covr_images<'a>(
    data: &'a [u8],
    start: usize,
    end: usize,
    depth: usize,
    out: &mut Vec<&'a [u8]>,
) {
    if depth > 8 {
        return;
    }
    let mut pos = start;
    while pos + 8 <= end {
        let size32 = be_u32(&data[pos..pos + 4]) as u64;
        let box_type = &data[pos + 4..pos + 8];
        let (header, size) = if size32 == 1 {
            if pos + 16 > end {
                break;
            }
            let size = u64::from_be_bytes([
                data[pos + 8],
                data[pos + 9],
                data[pos + 10],
                data[pos + 11],
                data[pos + 12],
                data[pos + 13],
                data[pos + 14],
                data[pos + 15],
            ]);
            (16usize, size as usize)
        } else if size32 == 0 {
            (8usize, end - pos)
        } else {
            (8usize, size32 as usize)
        };
        if size < header || pos + size > end {
            break;
        }
        let payload_start = pos + header;
        let payload_end = pos + size;
        if box_type == b"covr" {
            let mut child = payload_start;
            while child + 8 <= payload_end {
                let child_size = be_u32(&data[child..child + 4]);
                if child_size < 8 || child + child_size > payload_end {
                    break;
                }
                if &data[child + 4..child + 8] == b"data" && child_size > 16 {
                    out.push(&data[child + 16..child + child_size]);
                }
                child += child_size;
            }
        } else if matches!(
            box_type,
            b"moov" | b"udta" | b"trak" | b"mdia" | b"minf" | b"stbl" | b"ilst"
        ) {
            find_mp4_covr_images(data, payload_start, payload_end, depth + 1, out);
        } else if box_type == b"meta" && payload_start + 4 <= payload_end {
            find_mp4_covr_images(data, payload_start + 4, payload_end, depth + 1, out);
        }
        pos += size;
    }
}

fn decode_embedded(data: &[u8]) -> Option<CoverArt> {
    let image = if data.starts_with(b"ID3") {
        find_id3_apic(data)
    } else if data.starts_with(b"fLaC") {
        find_flac_picture(data)
    } else if data.len() > 12 && &data[4..8] == b"ftyp" {
        let mut images = Vec::new();
        find_mp4_covr_images(data, 0, data.len(), 0, &mut images);
        let mut decoded = None;
        for bytes in images {
            if let Some(art) = decode_bytes(bytes, CoverArtSource::Embedded) {
                decoded = Some(art);
                break;
            }
        }
        return decoded;
    } else {
        None
    }?;
    decode_bytes(image, CoverArtSource::Embedded)
}

fn load_folder_cover(audio_path: &Path) -> Option<CoverArt> {
    let path = folder_cover_path(audio_path)?;
    let metadata = std::fs::metadata(&path).ok()?;
    if metadata.len() > MAX_FOLDER_IMAGE_BYTES {
        return None;
    }
    let bytes = std::fs::read(&path).ok()?;
    decode_bytes(&bytes, CoverArtSource::Folder(path))
}

/// Load cover art for an audio file: embedded artwork first, then a folder
/// cover image (`cover`, `folder`, `album`, `albumart`, `front`, or an image
/// named after the folder) when no embedded artwork decodes.
pub fn load_cover_art(audio_path: &Path) -> Option<CoverArt> {
    let metadata = std::fs::metadata(audio_path).ok()?;
    if metadata.is_file() && metadata.len() <= MAX_SCAN_BYTES {
        if let Ok(data) = std::fs::read(audio_path)
            && let Some(art) = decode_embedded(&data)
        {
            return Some(art);
        }
    }
    load_folder_cover(audio_path)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_png(width: u32, height: u32) -> Vec<u8> {
        let image =
            image::RgbaImage::from_fn(width, height, |_, _| image::Rgba([200, 30, 40, 255]));
        let mut bytes = Vec::new();
        image::DynamicImage::ImageRgba8(image)
            .write_to(
                &mut std::io::Cursor::new(&mut bytes),
                image::ImageFormat::Png,
            )
            .unwrap();
        bytes
    }

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "tinshell-media-cover-{}-{name}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn syncsafe(mut value: usize) -> [u8; 4] {
        let mut out = [0u8; 4];
        for index in (0..4).rev() {
            out[index] = (value & 0x7f) as u8;
            value >>= 7;
        }
        out
    }

    fn id3_fixture(png: &[u8]) -> Vec<u8> {
        let mut frame = Vec::new();
        frame.extend_from_slice(b"APIC");
        let size = syncsafe(png.len() + 13);
        frame.extend_from_slice(&size);
        frame.extend_from_slice(&[0, 0]);
        frame.push(0);
        frame.extend_from_slice(b"image/png\0");
        frame.push(3);
        frame.push(0);
        frame.extend_from_slice(png);
        let tag_size = syncsafe(frame.len());
        let mut data = Vec::new();
        data.extend_from_slice(b"ID3\x04\x00\x00");
        data.extend_from_slice(&tag_size);
        data.extend_from_slice(&frame);
        data.extend_from_slice(&[0xff, 0xfb, 0x90, 0x00]);
        data
    }

    #[test]
    fn embedded_id3_apic_decodes_to_rgba_cover_art() {
        let png = test_png(4, 3);
        let art = decode_embedded(&id3_fixture(&png)).unwrap();
        assert_eq!((art.width, art.height), (4, 3));
        assert_eq!(art.source, CoverArtSource::Embedded);
        assert_eq!(&art.rgba[..4], &[200, 30, 40, 255]);
        let frame = art.into_frame();
        assert_eq!((frame.width, frame.height), (4, 3));
    }

    #[test]
    fn embedded_flac_picture_block_decodes() {
        let png = test_png(2, 2);
        let mut block = Vec::new();
        block.extend_from_slice(&3u32.to_be_bytes());
        block.extend_from_slice(&9u32.to_be_bytes());
        block.extend_from_slice(b"image/png");
        block.extend_from_slice(&0u32.to_be_bytes());
        block.extend_from_slice(&2u32.to_be_bytes());
        block.extend_from_slice(&2u32.to_be_bytes());
        block.extend_from_slice(&24u32.to_be_bytes());
        block.extend_from_slice(&0u32.to_be_bytes());
        block.extend_from_slice(&(png.len() as u32).to_be_bytes());
        block.extend_from_slice(&png);
        let mut data = b"fLaC".to_vec();
        let len = block.len();
        data.push(0x80 | 6);
        data.push(((len >> 16) & 0xff) as u8);
        data.push(((len >> 8) & 0xff) as u8);
        data.push((len & 0xff) as u8);
        data.extend_from_slice(&block);
        let art = decode_embedded(&data).unwrap();
        assert_eq!((art.width, art.height), (2, 2));
    }

    fn mp4_box(name: &[u8; 4], payload: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(&((payload.len() + 8) as u32).to_be_bytes());
        out.extend_from_slice(name);
        out.extend_from_slice(payload);
        out
    }

    #[test]
    fn embedded_mp4_covr_atom_decodes() {
        let png = test_png(3, 2);
        let mut data_payload = vec![0u8; 8];
        data_payload.extend_from_slice(&png);
        let data_box = mp4_box(b"data", &data_payload);
        let covr = mp4_box(b"covr", &data_box);
        let ilst = mp4_box(b"ilst", &covr);
        let mut meta_payload = vec![0u8; 4];
        meta_payload.extend_from_slice(&ilst);
        let meta = mp4_box(b"meta", &meta_payload);
        let udta = mp4_box(b"udta", &meta);
        let moov = mp4_box(b"moov", &udta);
        let mut data = mp4_box(b"ftyp", b"M4A \0\0\0\0M4A ");
        data.extend_from_slice(&moov);
        let art = decode_embedded(&data).unwrap();
        assert_eq!((art.width, art.height), (3, 2));
    }

    #[test]
    fn folder_cover_art_found_when_no_embedded_art_exists() {
        let dir = scratch("folder");
        std::fs::write(dir.join("track.mp3"), b"not really audio").unwrap();
        std::fs::write(dir.join("cover.png"), test_png(5, 4)).unwrap();
        let path = dir.join("track.mp3");
        assert_eq!(folder_cover_path(&path), Some(dir.join("cover.png")));
        let art = load_cover_art(&path).unwrap();
        assert_eq!((art.width, art.height), (5, 4));
        assert_eq!(art.source, CoverArtSource::Folder(dir.join("cover.png")));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn embedded_art_wins_over_folder_cover_file() {
        let dir = scratch("priority");
        let embedded = id3_fixture(&test_png(4, 3));
        std::fs::write(dir.join("track.mp3"), embedded).unwrap();
        std::fs::write(dir.join("cover.png"), test_png(5, 4)).unwrap();
        let art = load_cover_art(&dir.join("track.mp3")).unwrap();
        assert_eq!((art.width, art.height), (4, 3));
        assert_eq!(art.source, CoverArtSource::Embedded);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn corrupt_embedded_art_falls_back_to_folder_cover() {
        let dir = scratch("fallback");
        let mut bad = id3_fixture(&test_png(4, 3));
        bad[20] = 0;
        bad.truncate(40);
        std::fs::write(dir.join("track.mp3"), bad).unwrap();
        std::fs::write(dir.join("folder.jpg"), {
            let image = image::RgbaImage::from_fn(2, 1, |_, _| image::Rgba([10, 20, 30, 255]));
            let mut bytes = Vec::new();
            image::DynamicImage::ImageRgba8(image)
                .write_to(
                    &mut std::io::Cursor::new(&mut bytes),
                    image::ImageFormat::Jpeg,
                )
                .unwrap();
            bytes
        })
        .unwrap();
        let art = load_cover_art(&dir.join("track.mp3")).unwrap();
        assert_eq!((art.width, art.height), (2, 1));
        assert!(matches!(art.source, CoverArtSource::Folder(_)));
        let _ = std::fs::remove_dir_all(dir);
    }
}
