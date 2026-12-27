//! Length-prefixed JSON framing for command and applets sockets.
//!
//! Each frame is a 4-byte big-endian length followed by UTF-8 JSON. The length
//! is checked before allocation so a hostile peer cannot reserve more than the
//! frame limit.

use serde::Serialize;
use serde::de::DeserializeOwned;
use thiserror::Error;

/// Command-bus protocol version.
pub const PROTOCOL_VERSION: u16 = 1;

/// Largest command-bus frame, including the JSON body only.
pub const MAX_FRAME_BYTES: usize = 1024 * 1024;

/// Framing and codec errors.
#[derive(Debug, Error, PartialEq, Eq)]
pub enum FrameError {
    #[error("frame length {len} exceeds limit {max}")]
    TooLarge { len: usize, max: usize },
    #[error("zero-length frame")]
    EmptyFrame,
    #[error("stream closed")]
    Closed,
    #[error("truncated frame")]
    Truncated,
    #[error("invalid JSON frame: {0}")]
    InvalidJson(String),
    #[error("io error: {0}")]
    Io(String),
}

/// Write one framed JSON value.
pub fn write_frame<W: std::io::Write, T: Serialize>(
    writer: &mut W,
    value: &T,
    max_bytes: usize,
) -> Result<(), FrameError> {
    let mut frame = Vec::with_capacity(64);
    frame.extend_from_slice(&[0u8; 4]);
    serde_json::to_writer(&mut frame, value)
        .map_err(|error| FrameError::InvalidJson(error.to_string()))?;
    let body_len = frame.len() - 4;
    if body_len == 0 {
        return Err(FrameError::EmptyFrame);
    }
    if body_len > max_bytes {
        return Err(FrameError::TooLarge {
            len: body_len,
            max: max_bytes,
        });
    }
    let len = u32::try_from(body_len).map_err(|_| FrameError::TooLarge {
        len: body_len,
        max: max_bytes,
    })?;
    frame[..4].copy_from_slice(&len.to_be_bytes());
    writer
        .write_all(&frame)
        .map_err(|error| FrameError::Io(error.to_string()))?;
    writer
        .flush()
        .map_err(|error| FrameError::Io(error.to_string()))
}

/// Read one framed JSON value.
pub fn read_frame<R: std::io::Read, T: DeserializeOwned>(
    reader: &mut R,
    max_bytes: usize,
) -> Result<T, FrameError> {
    let mut header = [0u8; 4];
    read_exact_or_eof(reader, &mut header)?;
    let len = u32::from_be_bytes(header) as usize;
    if len == 0 {
        return Err(FrameError::EmptyFrame);
    }
    if len > max_bytes {
        return Err(FrameError::TooLarge {
            len,
            max: max_bytes,
        });
    }
    let mut body = vec![0u8; len];
    read_exact_or_eof(reader, &mut body)?;
    serde_json::from_slice(&body).map_err(|error| FrameError::InvalidJson(error.to_string()))
}

fn read_exact_or_eof<R: std::io::Read>(
    reader: &mut R,
    buffer: &mut [u8],
) -> Result<(), FrameError> {
    let mut filled = 0;
    while filled < buffer.len() {
        match reader.read(&mut buffer[filled..]) {
            Ok(0) if filled == 0 => return Err(FrameError::Closed),
            Ok(0) => return Err(FrameError::Truncated),
            Ok(n) => filled += n,
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(error) => return Err(FrameError::Io(error.to_string())),
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde::Deserialize;

    #[derive(Debug, PartialEq, Serialize, Deserialize)]
    struct Sample {
        id: u64,
        name: String,
    }

    #[test]
    fn round_trips_a_frame() {
        let value = Sample {
            id: 7,
            name: "dock".to_string(),
        };
        let mut buffer = Vec::new();
        write_frame(&mut buffer, &value, MAX_FRAME_BYTES).unwrap();
        assert_eq!(&buffer[..4], &[0, 0, 0, 22]);
        let mut reader = buffer.as_slice();
        let decoded: Sample = read_frame(&mut reader, MAX_FRAME_BYTES).unwrap();
        assert_eq!(decoded, value);
    }

    #[test]
    fn write_frame_emits_header_and_body_in_one_write() {
        struct CountingWriter {
            bytes: Vec<u8>,
            writes: usize,
        }
        impl std::io::Write for CountingWriter {
            fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
                self.writes += 1;
                self.bytes.extend_from_slice(buf);
                Ok(buf.len())
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }
        let mut writer = CountingWriter {
            bytes: Vec::new(),
            writes: 0,
        };
        write_frame(
            &mut writer,
            &Sample {
                id: 3,
                name: "ok".to_string(),
            },
            MAX_FRAME_BYTES,
        )
        .unwrap();
        assert_eq!(writer.writes, 1);
        let mut reader = writer.bytes.as_slice();
        let decoded: Sample = read_frame(&mut reader, MAX_FRAME_BYTES).unwrap();
        assert_eq!(decoded.name, "ok");
    }

    #[test]
    fn rejects_oversize_length_before_reading_body() {
        let mut bytes = Vec::new();
        bytes.extend_from_slice(&((MAX_FRAME_BYTES + 1) as u32).to_be_bytes());
        let mut reader = bytes.as_slice();
        assert_eq!(
            read_frame::<_, Sample>(&mut reader, MAX_FRAME_BYTES).unwrap_err(),
            FrameError::TooLarge {
                len: MAX_FRAME_BYTES + 1,
                max: MAX_FRAME_BYTES,
            }
        );
    }

    #[test]
    fn rejects_zero_length_and_truncated_frames() {
        let mut empty = [0u8; 4].as_slice();
        assert_eq!(
            read_frame::<_, Sample>(&mut empty, MAX_FRAME_BYTES).unwrap_err(),
            FrameError::EmptyFrame
        );
        let mut short = [0u8, 0, 0, 5, b'{'].as_slice();
        assert_eq!(
            read_frame::<_, Sample>(&mut short, MAX_FRAME_BYTES).unwrap_err(),
            FrameError::Truncated
        );
        let mut closed = [].as_slice();
        assert_eq!(
            read_frame::<_, Sample>(&mut closed, MAX_FRAME_BYTES).unwrap_err(),
            FrameError::Closed
        );
    }

    #[test]
    fn rejects_malformed_json() {
        let mut bytes = Vec::new();
        bytes.extend_from_slice(&5u32.to_be_bytes());
        bytes.extend_from_slice(b"{bad}");
        let mut reader = bytes.as_slice();
        assert!(matches!(
            read_frame::<_, Sample>(&mut reader, MAX_FRAME_BYTES).unwrap_err(),
            FrameError::InvalidJson(_)
        ));
    }

    #[test]
    fn write_rejects_oversize_body() {
        let value = Sample {
            id: 1,
            name: "x".repeat(100),
        };
        let mut buffer = Vec::new();
        assert_eq!(
            write_frame(&mut buffer, &value, 64).unwrap_err(),
            FrameError::TooLarge {
                len: serde_json::to_vec(&value).unwrap().len(),
                max: 64,
            }
        );
    }
}
