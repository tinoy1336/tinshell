//! Standard base64 encoding and decoding for prompt and payload tokens.

/// Standard base64 alphabet.
pub const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

/// Encode bytes with the standard alphabet and padding.
pub fn encode(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    let mut index = 0;
    while index < bytes.len() {
        let b0 = bytes[index];
        let b1 = bytes.get(index + 1).copied();
        let b2 = bytes.get(index + 2).copied();
        out.push(ALPHABET[(b0 >> 2) as usize] as char);
        out.push(ALPHABET[(((b0 & 0x03) << 4) | (b1.unwrap_or(0) >> 4)) as usize] as char);
        match b1 {
            Some(b1) => {
                out.push(ALPHABET[(((b1 & 0x0f) << 2) | (b2.unwrap_or(0) >> 6)) as usize] as char);
            }
            None => out.push('='),
        }
        match b2 {
            Some(b2) => out.push(ALPHABET[(b2 & 0x3f) as usize] as char),
            None => out.push('='),
        }
        index += 3;
    }
    out
}

/// Decode standard base64, accepting missing padding and ASCII whitespace.
pub fn decode(text: &str) -> Result<Vec<u8>, Base64Error> {
    let cleaned: Vec<u8> = text
        .bytes()
        .filter(|byte| !byte.is_ascii_whitespace())
        .collect();
    if cleaned.len() % 4 == 1 {
        return Err(Base64Error::InvalidLength);
    }
    let mut out = Vec::with_capacity(cleaned.len() / 4 * 3);
    let mut buffer: u32 = 0;
    let mut bits: u32 = 0;
    let mut padding = 0usize;
    for (index, byte) in cleaned.iter().copied().enumerate() {
        if byte == b'=' {
            padding += 1;
            if padding > 2 || index < cleaned.len().saturating_sub(2) {
                return Err(Base64Error::InvalidCharacter);
            }
            continue;
        }
        if padding > 0 {
            return Err(Base64Error::InvalidCharacter);
        }
        let value = match byte {
            b'A'..=b'Z' => byte - b'A',
            b'a'..=b'z' => byte - b'a' + 26,
            b'0'..=b'9' => byte - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => return Err(Base64Error::InvalidCharacter),
        };
        buffer = (buffer << 6) | u32::from(value);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push(((buffer >> bits) & 0xff) as u8);
        }
    }
    if bits >= 6 {
        return Err(Base64Error::InvalidLength);
    }
    Ok(out)
}

/// Decode base64 into text, replacing invalid UTF-8 sequences.
pub fn decode_text(text: &str) -> Result<String, Base64Error> {
    let bytes = decode(text)?;
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

/// Base64 decoding failure.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum Base64Error {
    #[error("invalid base64 length")]
    InvalidLength,
    #[error("invalid base64 character")]
    InvalidCharacter,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip_covers_all_padding_lengths() {
        for sample in ["", "f", "fo", "foo", "foob", "fooba", "foobar", "héllo"] {
            let encoded = encode(sample.as_bytes());
            assert_eq!(decode_text(&encoded).unwrap(), sample);
        }
    }

    #[test]
    fn known_vectors_match_standard_base64() {
        assert_eq!(encode(b"f"), "Zg==");
        assert_eq!(encode(b"fo"), "Zm8=");
        assert_eq!(encode(b"foo"), "Zm9v");
        assert_eq!(encode(b"foobar"), "Zm9vYmFy");
        assert_eq!(decode_text("Zm9vYmFy").unwrap(), "foobar");
        assert_eq!(decode_text("Zm9v YmFy\n").unwrap(), "foobar");
    }

    #[test]
    fn invalid_input_is_rejected() {
        assert_eq!(decode("A"), Err(Base64Error::InvalidLength));
        assert_eq!(decode("!!!"), Err(Base64Error::InvalidCharacter));
        assert_eq!(decode("Zg==="), Err(Base64Error::InvalidLength));
        assert_eq!(decode("Zg=!"), Err(Base64Error::InvalidCharacter));
    }
}
