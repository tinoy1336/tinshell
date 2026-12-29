//! Wall-clock milliseconds and local timezone offset from the system TZif database.
//! `TZ` overrides the zone file; with no override the offset comes from
//! `/etc/localtime`, matching the system's civil time.

use std::collections::HashMap;
use std::env;
use std::fs;
use std::os::unix::fs::MetadataExt;
use std::sync::{Arc, Mutex, OnceLock};

/// Current wall-clock time in milliseconds since the Unix epoch.
pub fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_millis() as i64)
        .unwrap_or(0)
}

/// Read an i32 big-endian at `offset`.
fn read_be_i32(bytes: &[u8], offset: usize) -> Option<i32> {
    let slice = bytes.get(offset..offset + 4)?;
    Some(i32::from_be_bytes(slice.try_into().ok()?))
}

/// Read an i64 big-endian at `offset`.
fn read_be_i64(bytes: &[u8], offset: usize) -> Option<i64> {
    let slice = bytes.get(offset..offset + 8)?;
    Some(i64::from_be_bytes(slice.try_into().ok()?))
}

/// Read a u32 big-endian at `offset`.
fn read_be_u32(bytes: &[u8], offset: usize) -> Option<u32> {
    let slice = bytes.get(offset..offset + 4)?;
    Some(u32::from_be_bytes(slice.try_into().ok()?))
}

struct TzifBlock {
    transitions: Vec<i64>,
    indices: Vec<u8>,
    offsets: Vec<i32>,
    is_dst: Vec<u8>,
}

fn parse_tzif_block(bytes: &[u8], start: usize, wide: bool) -> Option<(TzifBlock, usize)> {
    let header = bytes.get(start..start + 44)?;
    if &header[0..4] != b"TZif" {
        return None;
    }
    let isutcnt = read_be_u32(header, 20)? as usize;
    let isstdcnt = read_be_u32(header, 24)? as usize;
    let leapcnt = read_be_u32(header, 28)? as usize;
    let timecnt = read_be_u32(header, 32)? as usize;
    let typecnt = read_be_u32(header, 36)? as usize;
    let charcnt = read_be_u32(header, 40)? as usize;

    let mut cursor = start + 44;
    let mut transitions = Vec::with_capacity(timecnt);
    for _ in 0..timecnt {
        let value = if wide {
            read_be_i64(bytes, cursor)?
        } else {
            i64::from(read_be_i32(bytes, cursor)?)
        };
        transitions.push(value);
        cursor += if wide { 8 } else { 4 };
    }
    let indices = bytes.get(cursor..cursor + timecnt)?.to_vec();
    cursor += timecnt;
    let mut offsets = Vec::with_capacity(typecnt);
    let mut is_dst = Vec::with_capacity(typecnt);
    for _ in 0..typecnt {
        offsets.push(read_be_i32(bytes, cursor)?);
        is_dst.push(*bytes.get(cursor + 4)?);
        cursor += 6;
    }
    cursor += charcnt;
    cursor += leapcnt * if wide { 12 } else { 8 };
    cursor += isstdcnt + isutcnt;
    Some((
        TzifBlock {
            transitions,
            indices,
            offsets,
            is_dst,
        },
        cursor,
    ))
}

fn parse_tzif(bytes: &[u8]) -> Option<TzifBlock> {
    if bytes.len() < 44 || &bytes[0..4] != b"TZif" {
        return None;
    }
    if matches!(bytes[4], b'2' | b'3') {
        let (_, after_v1) = parse_tzif_block(bytes, 0, false)?;
        Some(parse_tzif_block(bytes, after_v1, true)?.0)
    } else {
        Some(parse_tzif_block(bytes, 0, false)?.0)
    }
}

fn block_offset(block: &TzifBlock, epoch_secs: i64) -> Option<i32> {
    if block.offsets.is_empty() {
        return None;
    }
    let mut chosen = block.is_dst.iter().position(|flag| *flag == 0).unwrap_or(0);
    for (index, transition) in block.transitions.iter().enumerate() {
        if *transition <= epoch_secs {
            if let Some(kind) = block.indices.get(index) {
                chosen = usize::from(*kind);
            }
        } else {
            break;
        }
    }
    block.offsets.get(chosen).copied()
}

#[cfg(test)]
fn tzif_offset(bytes: &[u8], epoch_secs: i64) -> Option<i32> {
    block_offset(&parse_tzif(bytes)?, epoch_secs)
}

#[derive(Clone, PartialEq, Eq)]
struct TzFileStamp {
    modified_s: i64,
    modified_ns: i64,
    len: u64,
}

struct CachedTzif {
    stamp: TzFileStamp,
    block: Arc<TzifBlock>,
}

fn cached_tzif(path: &str) -> Option<Arc<TzifBlock>> {
    static CACHE: OnceLock<Mutex<HashMap<String, CachedTzif>>> = OnceLock::new();
    let meta = fs::metadata(path).ok()?;
    let stamp = TzFileStamp {
        modified_s: meta.mtime(),
        modified_ns: meta.mtime_nsec(),
        len: meta.len(),
    };
    let cache = CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    let mut guard = cache.lock().ok()?;
    if let Some(hit) = guard.get(path)
        && hit.stamp == stamp
    {
        return Some(Arc::clone(&hit.block));
    }
    let bytes = fs::read(path).ok()?;
    let block = Arc::new(parse_tzif(&bytes)?);
    guard.insert(
        path.to_string(),
        CachedTzif {
            stamp,
            block: Arc::clone(&block),
        },
    );
    Some(block)
}

/// Local timezone offset in seconds at `epoch_secs`. Falls back to UTC when
/// no zone file can be read.
pub fn local_offset_seconds(epoch_secs: i64) -> i32 {
    let path = match env::var("TZ") {
        Ok(value) if value.starts_with(':') => value[1..].to_string(),
        Ok(value) if value.starts_with('/') => value,
        Ok(value) if !value.is_empty() => {
            if value == "UTC" || value == "GMT" {
                return 0;
            }
            format!("/usr/share/zoneinfo/{value}")
        }
        _ => "/etc/localtime".to_string(),
    };
    cached_tzif(&path)
        .and_then(|block| block_offset(&block, epoch_secs))
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn synthetic_tzif_transition_selects_offset() {
        let mut bytes = Vec::new();
        bytes.extend_from_slice(b"TZif2");
        bytes.extend_from_slice(&[0u8; 15]);
        // counts: isutcnt, isstdcnt, leapcnt, timecnt, typecnt, charcnt
        for count in [0u32, 0, 0, 1, 2, 1] {
            bytes.extend_from_slice(&count.to_be_bytes());
        }
        bytes.extend_from_slice(&0_i32.to_be_bytes());
        bytes.push(1);
        bytes.extend_from_slice(&0_i32.to_be_bytes());
        bytes.push(0);
        bytes.push(0);
        bytes.extend_from_slice(&3600_i32.to_be_bytes());
        bytes.push(1);
        bytes.push(0);
        bytes.push(b'U');
        // Second 64-bit block header.
        bytes.extend_from_slice(b"TZif2");
        bytes.extend_from_slice(&[0u8; 15]);
        for count in [0u32, 0, 0, 2, 2, 1] {
            bytes.extend_from_slice(&count.to_be_bytes());
        }
        bytes.extend_from_slice(&0_i64.to_be_bytes());
        bytes.extend_from_slice(&100_i64.to_be_bytes());
        bytes.push(0);
        bytes.push(1);
        for (offset, dst) in [(0_i32, 0_u8), (3600_i32, 1_u8)] {
            bytes.extend_from_slice(&offset.to_be_bytes());
            bytes.push(dst);
            bytes.push(0);
        }
        bytes.push(b'U');
        assert_eq!(tzif_offset(&bytes, -5), Some(0));
        assert_eq!(tzif_offset(&bytes, 50), Some(0));
        assert_eq!(tzif_offset(&bytes, 150), Some(3600));
    }

    #[test]
    fn synthetic_v2_tzif_reads_transitions_and_types() {
        let mut bytes = Vec::new();
        bytes.extend_from_slice(b"TZif2");
        bytes.extend_from_slice(&[0u8; 15]);
        for count in [0u32, 0, 0, 1, 2, 0] {
            bytes.extend_from_slice(&count.to_be_bytes());
        }
        bytes.extend_from_slice(&0i32.to_be_bytes());
        bytes.push(1);
        bytes.extend_from_slice(&0i32.to_be_bytes());
        bytes.extend_from_slice(&[0, 0]);
        bytes.extend_from_slice(&3600i32.to_be_bytes());
        bytes.extend_from_slice(&[0, 0]);
        bytes.extend_from_slice(b"TZif2");
        bytes.extend_from_slice(&[0u8; 15]);
        for count in [0u32, 0, 0, 2, 2, 0] {
            bytes.extend_from_slice(&count.to_be_bytes());
        }
        bytes.extend_from_slice(&0i64.to_be_bytes());
        bytes.extend_from_slice(&1_000i64.to_be_bytes());
        bytes.push(0);
        bytes.push(1);
        bytes.extend_from_slice(&0i32.to_be_bytes());
        bytes.extend_from_slice(&[0, 0]);
        bytes.extend_from_slice(&3600i32.to_be_bytes());
        bytes.extend_from_slice(&[0, 0]);
        let (block, _) = parse_tzif_block(&bytes, 0, false).unwrap();
        let start = 44 + 4 + 1 + 2 * 6;
        let (wide, _) = parse_tzif_block(&bytes, start, true).unwrap();
        assert_eq!(block.transitions, vec![0]);
        assert_eq!(wide.transitions, vec![0, 1000]);
        assert_eq!(wide.offsets, vec![0, 3600]);
        assert_eq!(wide.indices, vec![0, 1]);
        assert_eq!(tzif_offset(b"not tzif", 0), None);
    }
}
