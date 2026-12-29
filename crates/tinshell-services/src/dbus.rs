//! Minimal little-endian D-Bus wire codec and session-bus client.
//! The codec covers strings, paths, signatures, numbers, booleans, doubles,
//! arrays, dictionaries, structs and variants. The client uses `EXTERNAL`.

use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::net::Shutdown;
use std::os::unix::net::UnixStream;
use std::time::Duration;

/// Standard system bus socket path.
pub const SYSTEM_BUS_SOCKET: &str = "/run/dbus/system_bus_socket";

/// D-Bus wire failure.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum DbusError {
    #[error("d-bus io failed: {0}")]
    Io(String),
    #[error("d-bus protocol error: {0}")]
    Protocol(String),
    #[error("d-bus authentication failed: {0}")]
    Auth(String),
    #[error("d-bus call failed: {0}")]
    Remote(String),
    #[error("d-bus name {0} is not owned")]
    NameNotOwned(String),
}

/// One value in a D-Bus message body.
#[derive(Debug, Clone, PartialEq)]
pub enum DbusValue {
    Byte(u8),
    Bool(bool),
    Int16(i16),
    UInt16(u16),
    Int32(i32),
    UInt32(u32),
    Int64(i64),
    UInt64(u64),
    Double(f64),
    String(String),
    ObjectPath(String),
    Signature(String),
    Array(Vec<DbusValue>),
    Dict(Vec<(DbusValue, DbusValue)>),
    Struct(Vec<DbusValue>),
    Variant(String, Box<DbusValue>),
}

/// Parsed D-Bus type signature node.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Sig {
    Byte,
    Bool,
    Int16,
    UInt16,
    Int32,
    UInt32,
    Int64,
    UInt64,
    Double,
    String,
    ObjectPath,
    Signature,
    Variant,
    Array(Box<Sig>),
    DictEntry(Box<Sig>, Box<Sig>),
    Struct(Vec<Sig>),
}

impl Sig {
    pub fn alignment(&self) -> usize {
        match self {
            Sig::Byte | Sig::Variant => 1,
            Sig::Int16 | Sig::UInt16 => 2,
            Sig::Bool
            | Sig::Int32
            | Sig::UInt32
            | Sig::String
            | Sig::ObjectPath
            | Sig::Signature
            | Sig::Array(_) => 4,
            Sig::Int64 | Sig::UInt64 | Sig::Double | Sig::DictEntry(_, _) | Sig::Struct(_) => 8,
        }
    }
}

/// Maximum D-Bus signature container nesting depth.
const MAX_SIGNATURE_DEPTH: usize = 32;

/// Parse a D-Bus signature into its top-level argument types.
pub fn parse_signature(signature: &str) -> Result<Vec<Sig>, DbusError> {
    let bytes = signature.as_bytes();
    let mut index = 0usize;
    let mut out = Vec::new();
    while index < bytes.len() {
        out.push(parse_one(bytes, &mut index, 0)?);
    }
    Ok(out)
}

fn parse_one(bytes: &[u8], index: &mut usize, depth: usize) -> Result<Sig, DbusError> {
    if depth > MAX_SIGNATURE_DEPTH {
        return Err(DbusError::Protocol(
            "signature nesting exceeds limit".into(),
        ));
    }
    let Some(&byte) = bytes.get(*index) else {
        return Err(DbusError::Protocol("empty signature".into()));
    };
    *index += 1;
    match byte {
        b'y' => Ok(Sig::Byte),
        b'b' => Ok(Sig::Bool),
        b'n' => Ok(Sig::Int16),
        b'q' => Ok(Sig::UInt16),
        b'i' => Ok(Sig::Int32),
        b'u' => Ok(Sig::UInt32),
        b'x' => Ok(Sig::Int64),
        b't' => Ok(Sig::UInt64),
        b'd' => Ok(Sig::Double),
        b's' => Ok(Sig::String),
        b'o' => Ok(Sig::ObjectPath),
        b'g' => Ok(Sig::Signature),
        b'v' => Ok(Sig::Variant),
        b'a' => Ok(Sig::Array(Box::new(parse_one(bytes, index, depth + 1)?))),
        b'{' => parse_dict_entry(bytes, index, depth + 1),
        b'(' => parse_struct_signature(bytes, index, depth + 1),
        other => Err(DbusError::Protocol(format!(
            "unsupported signature byte '{}'",
            other as char
        ))),
    }
}

fn parse_dict_entry(bytes: &[u8], index: &mut usize, depth: usize) -> Result<Sig, DbusError> {
    let key = parse_one(bytes, index, depth)?;
    let value = parse_one(bytes, index, depth)?;
    if !is_basic_signature(&key) {
        return Err(DbusError::Protocol(
            "dict entry key must be a basic type".into(),
        ));
    }
    if bytes.get(*index) != Some(&b'}') {
        return Err(DbusError::Protocol("unterminated dict entry".into()));
    }
    *index += 1;
    Ok(Sig::DictEntry(Box::new(key), Box::new(value)))
}

fn is_basic_signature(signature: &Sig) -> bool {
    !matches!(
        signature,
        Sig::Array(_) | Sig::Variant | Sig::DictEntry(_, _) | Sig::Struct(_)
    )
}

fn parse_struct_signature(bytes: &[u8], index: &mut usize, depth: usize) -> Result<Sig, DbusError> {
    let mut fields = Vec::new();
    while bytes.get(*index) != Some(&b')') {
        fields.push(parse_one(bytes, index, depth)?);
    }
    *index += 1;
    if fields.is_empty() {
        return Err(DbusError::Protocol("empty struct signature".into()));
    }
    Ok(Sig::Struct(fields))
}

fn align_len(buffer: &mut Vec<u8>, alignment: usize) {
    let padding = (alignment - (buffer.len() % alignment)) % alignment;
    buffer.resize(buffer.len() + padding, 0);
}

fn marshal_fixed(value: &DbusValue, signature: &Sig, buffer: &mut Vec<u8>) -> bool {
    match (value, signature) {
        (DbusValue::Byte(v), Sig::Byte) => buffer.push(*v),
        (DbusValue::Bool(v), Sig::Bool) => {
            align_len(buffer, 4);
            buffer.extend_from_slice(&u32::from(*v).to_le_bytes());
        }
        (DbusValue::Int16(v), Sig::Int16) => {
            align_len(buffer, 2);
            buffer.extend_from_slice(&v.to_le_bytes());
        }
        (DbusValue::UInt16(v), Sig::UInt16) => {
            align_len(buffer, 2);
            buffer.extend_from_slice(&v.to_le_bytes());
        }
        (DbusValue::Int32(v), Sig::Int32) => {
            align_len(buffer, 4);
            buffer.extend_from_slice(&v.to_le_bytes());
        }
        (DbusValue::UInt32(v), Sig::UInt32) => {
            align_len(buffer, 4);
            buffer.extend_from_slice(&v.to_le_bytes());
        }
        (DbusValue::Int64(v), Sig::Int64) => {
            align_len(buffer, 8);
            buffer.extend_from_slice(&v.to_le_bytes());
        }
        (DbusValue::UInt64(v), Sig::UInt64) => {
            align_len(buffer, 8);
            buffer.extend_from_slice(&v.to_le_bytes());
        }
        (DbusValue::Double(v), Sig::Double) => {
            align_len(buffer, 8);
            buffer.extend_from_slice(&v.to_le_bytes());
        }
        _ => return false,
    }
    true
}

fn marshal_into(value: &DbusValue, signature: &Sig, buffer: &mut Vec<u8>) -> Result<(), DbusError> {
    if marshal_fixed(value, signature, buffer) {
        return Ok(());
    }
    match (value, signature) {
        (DbusValue::String(text), Sig::String) => {
            write_string_like(buffer, text.as_bytes(), 4);
        }
        (DbusValue::ObjectPath(text), Sig::ObjectPath) => {
            write_string_like(buffer, text.as_bytes(), 4);
        }
        (DbusValue::Signature(text), Sig::Signature) => {
            let bytes = text.as_bytes();
            buffer.push(bytes.len() as u8);
            buffer.extend_from_slice(bytes);
            buffer.push(0);
        }
        (DbusValue::Variant(inner_sig, inner), Sig::Variant) => {
            marshal_variant(inner_sig, inner, buffer)?;
        }
        (DbusValue::Array(items), Sig::Array(element)) => {
            marshal_array(items, element, buffer)?;
        }
        (DbusValue::Dict(entries), Sig::Array(inner)) => match inner.as_ref() {
            Sig::DictEntry(key_sig, value_sig) => {
                marshal_dict(entries, key_sig, value_sig, buffer)?;
            }
            _ => {
                return Err(DbusError::Protocol(format!(
                    "dict value does not match signature {signature:?}"
                )));
            }
        },
        (DbusValue::Struct(fields), Sig::Struct(sig_fields)) => {
            marshal_struct(fields, sig_fields, buffer)?;
        }
        _ => {
            return Err(DbusError::Protocol(format!(
                "value does not match signature {signature:?}"
            )));
        }
    }
    Ok(())
}

fn marshal_variant(
    inner_sig: &str,
    inner: &DbusValue,
    buffer: &mut Vec<u8>,
) -> Result<(), DbusError> {
    let parsed = parse_signature(inner_sig)?;
    if parsed.len() != 1 {
        return Err(DbusError::Protocol(format!(
            "variant signature must hold one complete type: {inner_sig}"
        )));
    }
    let bytes = inner_sig.as_bytes();
    buffer.push(bytes.len() as u8);
    buffer.extend_from_slice(bytes);
    buffer.push(0);
    marshal_into(inner, &parsed[0], buffer)
}

fn marshal_array(
    items: &[DbusValue],
    element: &Sig,
    buffer: &mut Vec<u8>,
) -> Result<(), DbusError> {
    align_len(buffer, 4);
    let len_pos = buffer.len();
    buffer.extend_from_slice(&0u32.to_le_bytes());
    align_len(buffer, element.alignment());
    let start = buffer.len();
    for item in items {
        marshal_into(item, element, buffer)?;
    }
    let byte_len = (buffer.len() - start) as u32;
    buffer[len_pos..len_pos + 4].copy_from_slice(&byte_len.to_le_bytes());
    Ok(())
}

fn marshal_dict(
    entries: &[(DbusValue, DbusValue)],
    key_sig: &Sig,
    value_sig: &Sig,
    buffer: &mut Vec<u8>,
) -> Result<(), DbusError> {
    align_len(buffer, 4);
    let len_pos = buffer.len();
    buffer.extend_from_slice(&0u32.to_le_bytes());
    align_len(buffer, 8);
    let start = buffer.len();
    for (key, value) in entries {
        align_len(buffer, 8);
        marshal_into(key, key_sig, buffer)?;
        marshal_into(value, value_sig, buffer)?;
    }
    let byte_len = (buffer.len() - start) as u32;
    buffer[len_pos..len_pos + 4].copy_from_slice(&byte_len.to_le_bytes());
    Ok(())
}

fn marshal_struct(
    fields: &[DbusValue],
    sig_fields: &[Sig],
    buffer: &mut Vec<u8>,
) -> Result<(), DbusError> {
    align_len(buffer, 8);
    if fields.len() != sig_fields.len() {
        return Err(DbusError::Protocol(format!(
            "struct has {} values for {} signature fields",
            fields.len(),
            sig_fields.len()
        )));
    }
    for (field, field_sig) in fields.iter().zip(sig_fields) {
        marshal_into(field, field_sig, buffer)?;
    }
    Ok(())
}

fn write_string_like(buffer: &mut Vec<u8>, bytes: &[u8], alignment: usize) {
    align_len(buffer, alignment);
    buffer.extend_from_slice(&(bytes.len() as u32).to_le_bytes());
    buffer.extend_from_slice(bytes);
    buffer.push(0);
}

struct Reader<'a> {
    bytes: &'a [u8],
    offset: usize,
}

impl<'a> Reader<'a> {
    fn align(&mut self, alignment: usize) -> Result<(), DbusError> {
        let padding = (alignment - (self.offset % alignment)) % alignment;
        self.offset = self
            .offset
            .checked_add(padding)
            .ok_or_else(|| DbusError::Protocol("offset overflow".into()))?;
        if self.offset > self.bytes.len() {
            return Err(DbusError::Protocol("message truncated".into()));
        }
        Ok(())
    }

    fn take(&mut self, size: usize) -> Result<&'a [u8], DbusError> {
        let end = self
            .offset
            .checked_add(size)
            .ok_or_else(|| DbusError::Protocol("message truncated".into()))?;
        if end > self.bytes.len() {
            return Err(DbusError::Protocol("message truncated".into()));
        }
        let slice = &self.bytes[self.offset..end];
        self.offset = end;
        Ok(slice)
    }

    fn read_u8(&mut self) -> Result<u8, DbusError> {
        let byte = *self
            .bytes
            .get(self.offset)
            .ok_or_else(|| DbusError::Protocol("message truncated".into()))?;
        self.offset += 1;
        Ok(byte)
    }

    fn read_u32_le(&mut self, truncated: &str) -> Result<u32, DbusError> {
        let raw = self
            .take(4)
            .map_err(|_| DbusError::Protocol(truncated.into()))?;
        let bytes: [u8; 4] = raw
            .try_into()
            .map_err(|_| DbusError::Protocol(truncated.into()))?;
        Ok(u32::from_le_bytes(bytes))
    }

    fn read_signature_text(&mut self, truncated: &str) -> Result<String, DbusError> {
        let len = self.read_u8()? as usize;
        let body_end = self
            .offset
            .checked_add(len)
            .ok_or_else(|| DbusError::Protocol(truncated.into()))?;
        let end = body_end
            .checked_add(1)
            .ok_or_else(|| DbusError::Protocol(truncated.into()))?;
        if end > self.bytes.len() {
            return Err(DbusError::Protocol(truncated.into()));
        }
        let body = self
            .bytes
            .get(self.offset..body_end)
            .ok_or_else(|| DbusError::Protocol(truncated.into()))?;
        if self.bytes.get(body_end) != Some(&0) {
            return Err(DbusError::Protocol(
                "signature missing nul terminator".into(),
            ));
        }
        let text = std::str::from_utf8(body)
            .map_err(|_| DbusError::Protocol("signature is not valid utf-8".into()))?;
        self.offset = end;
        Ok(text.to_string())
    }

    fn read_fixed<const N: usize>(&mut self, alignment: usize) -> Result<[u8; N], DbusError> {
        self.align(alignment)?;
        let raw = self.take(N)?;
        raw.try_into()
            .map_err(|_| DbusError::Protocol("message truncated".into()))
    }
}

fn wire_u32(bytes: &[u8], offset: usize) -> Result<u32, DbusError> {
    let end = offset
        .checked_add(4)
        .ok_or_else(|| DbusError::Protocol("message truncated".into()))?;
    let slice = bytes
        .get(offset..end)
        .ok_or_else(|| DbusError::Protocol("message truncated".into()))?;
    let raw: [u8; 4] = slice
        .try_into()
        .map_err(|_| DbusError::Protocol("message truncated".into()))?;
    Ok(u32::from_le_bytes(raw))
}

fn unmarshal_from(
    bytes: &[u8],
    offset: &mut usize,
    signature: &Sig,
) -> Result<DbusValue, DbusError> {
    let mut reader = Reader {
        bytes,
        offset: *offset,
    };
    let value = unmarshal_value(&mut reader, signature)?;
    *offset = reader.offset;
    Ok(value)
}

fn unmarshal_fixed(
    reader: &mut Reader<'_>,
    signature: &Sig,
) -> Result<Option<DbusValue>, DbusError> {
    let value = match signature {
        Sig::Byte => DbusValue::Byte(reader.read_u8()?),
        Sig::Bool => {
            let raw = reader.read_fixed::<4>(4)?;
            match u32::from_le_bytes(raw) {
                0 => DbusValue::Bool(false),
                1 => DbusValue::Bool(true),
                _ => return Err(DbusError::Protocol("invalid boolean value".into())),
            }
        }
        Sig::Int16 => {
            let raw = reader.read_fixed::<2>(2)?;
            DbusValue::Int16(i16::from_le_bytes(raw))
        }
        Sig::UInt16 => {
            let raw = reader.read_fixed::<2>(2)?;
            DbusValue::UInt16(u16::from_le_bytes(raw))
        }
        Sig::Int32 => {
            let raw = reader.read_fixed::<4>(4)?;
            DbusValue::Int32(i32::from_le_bytes(raw))
        }
        Sig::UInt32 => {
            let raw = reader.read_fixed::<4>(4)?;
            DbusValue::UInt32(u32::from_le_bytes(raw))
        }
        Sig::Int64 => {
            let raw = reader.read_fixed::<8>(8)?;
            DbusValue::Int64(i64::from_le_bytes(raw))
        }
        Sig::UInt64 => {
            let raw = reader.read_fixed::<8>(8)?;
            DbusValue::UInt64(u64::from_le_bytes(raw))
        }
        Sig::Double => {
            let raw = reader.read_fixed::<8>(8)?;
            DbusValue::Double(f64::from_le_bytes(raw))
        }
        _ => return Ok(None),
    };
    Ok(Some(value))
}

fn unmarshal_value(reader: &mut Reader<'_>, signature: &Sig) -> Result<DbusValue, DbusError> {
    if let Some(value) = unmarshal_fixed(reader, signature)? {
        return Ok(value);
    }
    match signature {
        Sig::String => Ok(DbusValue::String(read_string_like_reader(reader)?)),
        Sig::ObjectPath => Ok(DbusValue::ObjectPath(read_string_like_reader(reader)?)),
        Sig::Signature => Ok(DbusValue::Signature(
            reader.read_signature_text("signature truncated")?,
        )),
        Sig::Variant => unmarshal_variant(reader),
        Sig::Array(element) => unmarshal_array(reader, element),
        Sig::Struct(fields) => {
            reader.align(8)?;
            let mut values = Vec::new();
            for field in fields {
                values.push(unmarshal_value(reader, field)?);
            }
            Ok(DbusValue::Struct(values))
        }
        Sig::DictEntry(_, _) => Err(DbusError::Protocol("dict entry outside array".into())),
        _ => Err(DbusError::Protocol(
            "fixed scalar signature not decoded".into(),
        )),
    }
}

fn unmarshal_variant(reader: &mut Reader<'_>) -> Result<DbusValue, DbusError> {
    let inner_sig = reader.read_signature_text("variant signature truncated")?;
    let parsed = parse_signature(&inner_sig)?;
    if parsed.len() != 1 {
        return Err(DbusError::Protocol(
            "variant signature must hold one complete type".into(),
        ));
    }
    let inner = unmarshal_value(reader, &parsed[0])?;
    Ok(DbusValue::Variant(inner_sig, Box::new(inner)))
}

fn unmarshal_array(reader: &mut Reader<'_>, element: &Sig) -> Result<DbusValue, DbusError> {
    reader.align(4)?;
    let byte_len = reader.read_u32_le("array length truncated")? as usize;
    reader.align(element.alignment())?;
    let end = reader
        .offset
        .checked_add(byte_len)
        .ok_or_else(|| DbusError::Protocol("array overflow".into()))?;
    let bounds = reader
        .bytes
        .get(..end)
        .ok_or_else(|| DbusError::Protocol("array truncated".into()))?;
    let mut inner = Reader {
        bytes: bounds,
        offset: reader.offset,
    };
    let value = if let Sig::DictEntry(key_sig, value_sig) = element {
        let mut entries = Vec::new();
        while inner.offset < end {
            inner.align(8)?;
            if inner.offset >= end {
                return Err(DbusError::Protocol("dict entry truncated".into()));
            }
            let key = unmarshal_value(&mut inner, key_sig)?;
            let value = unmarshal_value(&mut inner, value_sig)?;
            entries.push((key, value));
        }
        DbusValue::Dict(entries)
    } else {
        let mut items = Vec::new();
        while inner.offset < end {
            items.push(unmarshal_value(&mut inner, element)?);
        }
        DbusValue::Array(items)
    };
    reader.offset = end;
    Ok(value)
}

fn read_string_like_reader(reader: &mut Reader<'_>) -> Result<String, DbusError> {
    reader
        .align(4)
        .map_err(|_| DbusError::Protocol("string truncated".into()))?;
    let len = reader.read_u32_le("string truncated")? as usize;
    let body_end = reader
        .offset
        .checked_add(len)
        .ok_or_else(|| DbusError::Protocol("string body truncated".into()))?;
    let end = body_end
        .checked_add(1)
        .ok_or_else(|| DbusError::Protocol("string body truncated".into()))?;
    if end > reader.bytes.len() {
        return Err(DbusError::Protocol("string body truncated".into()));
    }
    let body = reader
        .bytes
        .get(reader.offset..body_end)
        .ok_or_else(|| DbusError::Protocol("string body truncated".into()))?;
    if reader.bytes.get(body_end) != Some(&0) {
        return Err(DbusError::Protocol("string missing nul terminator".into()));
    }
    if body.contains(&0) {
        return Err(DbusError::Protocol("string contains nul".into()));
    }
    let text = std::str::from_utf8(body)
        .map_err(|_| DbusError::Protocol("string is not valid utf-8".into()))?;
    reader.offset = end;
    Ok(text.to_string())
}

/// Header field codes.
pub const HEADER_PATH: u8 = 1;
pub const HEADER_INTERFACE: u8 = 2;
pub const HEADER_MEMBER: u8 = 3;
pub const HEADER_ERROR_NAME: u8 = 4;
pub const HEADER_REPLY_SERIAL: u8 = 5;
pub const HEADER_DESTINATION: u8 = 6;
pub const HEADER_SENDER: u8 = 7;
pub const HEADER_SIGNATURE: u8 = 8;
pub const HEADER_UNIX_FDS: u8 = 9;

/// Message type codes.
pub const TYPE_METHOD_CALL: u8 = 1;
pub const TYPE_METHOD_RETURN: u8 = 2;
pub const TYPE_ERROR: u8 = 3;
pub const TYPE_SIGNAL: u8 = 4;

/// Decoded D-Bus message.
#[derive(Debug, Clone, PartialEq)]
pub struct Message {
    pub msg_type: u8,
    pub flags: u8,
    pub serial: u32,
    pub headers: BTreeMap<u8, DbusValue>,
    pub body_signature: String,
    pub body: Vec<u8>,
}

impl Message {
    pub fn new(msg_type: u8, serial: u32) -> Self {
        Self {
            msg_type,
            flags: 0,
            serial,
            headers: BTreeMap::new(),
            body_signature: String::new(),
            body: Vec::new(),
        }
    }

    pub fn set_header(mut self, code: u8, value: DbusValue) -> Self {
        self.headers.insert(code, value);
        self
    }

    pub fn with_body(mut self, signature: &str, values: &[DbusValue]) -> Result<Self, DbusError> {
        let sigs = parse_signature(signature)?;
        if sigs.len() != values.len() {
            return Err(DbusError::Protocol(format!(
                "body signature {signature} expects {} values, got {}",
                sigs.len(),
                values.len()
            )));
        }
        let mut body = Vec::new();
        for (value, sig) in values.iter().zip(&sigs) {
            marshal_into(value, sig, &mut body)?;
        }
        self.body_signature = signature.to_string();
        self.body = body;
        Ok(self)
    }

    pub fn method_call(
        serial: u32,
        destination: &str,
        path: &str,
        interface: &str,
        member: &str,
        signature: &str,
        values: &[DbusValue],
    ) -> Result<Self, DbusError> {
        let mut message = Self::new(TYPE_METHOD_CALL, serial)
            .set_header(HEADER_PATH, DbusValue::ObjectPath(path.to_string()))
            .set_header(HEADER_INTERFACE, DbusValue::String(interface.to_string()))
            .set_header(HEADER_MEMBER, DbusValue::String(member.to_string()));
        if !destination.is_empty() {
            message = message.set_header(
                HEADER_DESTINATION,
                DbusValue::String(destination.to_string()),
            );
        }
        message.with_body(signature, values)
    }

    pub fn method_return(
        serial: u32,
        reply_serial: u32,
        signature: &str,
        values: &[DbusValue],
    ) -> Result<Self, DbusError> {
        let message = Self::new(TYPE_METHOD_RETURN, serial)
            .set_header(HEADER_REPLY_SERIAL, DbusValue::UInt32(reply_serial));
        message.with_body(signature, values)
    }

    pub fn error_message(
        serial: u32,
        reply_serial: u32,
        error_name: &str,
        text: &str,
    ) -> Result<Self, DbusError> {
        Self::new(TYPE_ERROR, serial)
            .set_header(HEADER_ERROR_NAME, DbusValue::String(error_name.to_string()))
            .set_header(HEADER_REPLY_SERIAL, DbusValue::UInt32(reply_serial))
            .with_body("s", &[DbusValue::String(text.to_string())])
    }

    pub fn signal_message(
        serial: u32,
        path: &str,
        interface: &str,
        member: &str,
        signature: &str,
        values: &[DbusValue],
    ) -> Result<Self, DbusError> {
        Self::new(TYPE_SIGNAL, serial)
            .set_header(HEADER_PATH, DbusValue::ObjectPath(path.to_string()))
            .set_header(HEADER_INTERFACE, DbusValue::String(interface.to_string()))
            .set_header(HEADER_MEMBER, DbusValue::String(member.to_string()))
            .with_body(signature, values)
    }

    pub fn header_string(&self, code: u8) -> Option<&str> {
        match self.headers.get(&code) {
            Some(DbusValue::String(text)) => Some(text.as_str()),
            Some(DbusValue::ObjectPath(text)) => Some(text.as_str()),
            _ => None,
        }
    }

    pub fn header_u32(&self, code: u8) -> Option<u32> {
        match self.headers.get(&code) {
            Some(DbusValue::UInt32(value)) => Some(*value),
            _ => None,
        }
    }

    /// Decode the body as the supplied signature.
    pub fn body_values(&self) -> Result<Vec<DbusValue>, DbusError> {
        if self.body_signature.is_empty() {
            if !self.body.is_empty() {
                return Err(DbusError::Protocol("body without signature".into()));
            }
            return Ok(Vec::new());
        }
        let sigs = parse_signature(&self.body_signature)?;
        let mut offset = 0usize;
        let mut out = Vec::new();
        for sig in &sigs {
            out.push(unmarshal_from(&self.body, &mut offset, sig)?);
        }
        if offset != self.body.len() {
            return Err(DbusError::Protocol("body has trailing bytes".into()));
        }
        Ok(out)
    }

    /// Encode the message to wire bytes.
    pub fn encode(&self) -> Result<Vec<u8>, DbusError> {
        let mut buffer = Vec::with_capacity(64 + self.body.len());
        buffer.push(b'l');
        buffer.push(self.msg_type);
        buffer.push(self.flags);
        buffer.push(1);
        buffer.extend_from_slice(&(self.body.len() as u32).to_le_bytes());
        buffer.extend_from_slice(&self.serial.to_le_bytes());
        // Header fields array length at offset 12, elements begin at offset 16.
        let len_pos = buffer.len();
        buffer.extend_from_slice(&0u32.to_le_bytes());
        let data_start = buffer.len();
        let mut headers = self.headers.clone();
        if !self.body_signature.is_empty() {
            headers.insert(
                HEADER_SIGNATURE,
                DbusValue::Signature(self.body_signature.clone()),
            );
        }
        let mut ordered: Vec<(u8, DbusValue)> = headers.into_iter().collect();
        ordered.sort_by_key(|(code, _)| *code);
        for (code, value) in ordered {
            align_len(&mut buffer, 8);
            marshal_into(&DbusValue::Byte(code), &Sig::Byte, &mut buffer)?;
            let inner_sig = match &value {
                DbusValue::String(_) => "s".to_string(),
                DbusValue::ObjectPath(_) => "o".to_string(),
                DbusValue::Signature(_) => "g".to_string(),
                DbusValue::UInt32(_) => "u".to_string(),
                DbusValue::Byte(_) => "y".to_string(),
                _ => {
                    return Err(DbusError::Protocol("unsupported header field value".into()));
                }
            };
            marshal_into(
                &DbusValue::Variant(inner_sig, Box::new(value)),
                &Sig::Variant,
                &mut buffer,
            )?;
        }
        let fields_len = (buffer.len() - data_start) as u32;
        buffer[len_pos..len_pos + 4].copy_from_slice(&fields_len.to_le_bytes());
        align_len(&mut buffer, 8);
        buffer.extend_from_slice(&self.body);
        Ok(buffer)
    }

    /// Decode one complete wire message.
    pub fn decode(bytes: &[u8]) -> Result<Self, DbusError> {
        if bytes.len() < 16 {
            return Err(DbusError::Protocol("message shorter than header".into()));
        }
        if bytes[0] != b'l' {
            return Err(DbusError::Protocol(
                "only little-endian is supported".into(),
            ));
        }
        if bytes[3] != 1 {
            return Err(DbusError::Protocol("unsupported protocol version".into()));
        }
        let msg_type = bytes[1];
        if !(TYPE_METHOD_CALL..=TYPE_SIGNAL).contains(&msg_type) {
            return Err(DbusError::Protocol(format!(
                "invalid message type {msg_type}"
            )));
        }
        let flags = bytes[2];
        let body_len = wire_u32(bytes, 4)? as usize;
        let serial = wire_u32(bytes, 8)?;
        if serial == 0 {
            return Err(DbusError::Protocol("zero message serial".into()));
        }
        let fields_len = wire_u32(bytes, 12)? as usize;
        let fields_end = 16usize
            .checked_add(fields_len)
            .ok_or_else(|| DbusError::Protocol("header fields length overflow".into()))?;
        if bytes.len() < fields_end {
            return Err(DbusError::Protocol("header fields truncated".into()));
        }
        let header_end = align_up(fields_end, 8)?;
        let total = header_end
            .checked_add(body_len)
            .ok_or_else(|| DbusError::Protocol("message length overflow".into()))?;
        if total > MAX_MESSAGE_LEN {
            return Err(DbusError::Protocol(format!(
                "message length {total} exceeds limit"
            )));
        }
        if bytes.len() < total {
            return Err(DbusError::Protocol("message body truncated".into()));
        }
        if bytes.len() > total {
            return Err(DbusError::Protocol("trailing bytes after message".into()));
        }
        let fields = bytes
            .get(..fields_end)
            .ok_or_else(|| DbusError::Protocol("header fields truncated".into()))?;
        let mut offset = 16usize;
        let mut headers = BTreeMap::new();
        while offset < fields_end {
            let padding = (8 - (offset % 8)) % 8;
            offset = offset
                .checked_add(padding)
                .ok_or_else(|| DbusError::Protocol("header field offset overflow".into()))?;
            if offset >= fields_end {
                return Err(DbusError::Protocol("header field padding truncated".into()));
            }
            let code = match unmarshal_from(fields, &mut offset, &Sig::Byte)? {
                DbusValue::Byte(code) => code,
                other => {
                    return Err(DbusError::Protocol(format!(
                        "header field code is not a byte: {other:?}"
                    )));
                }
            };
            if code == 0 {
                return Err(DbusError::Protocol("invalid header field code 0".into()));
            }
            if headers.contains_key(&code) {
                return Err(DbusError::Protocol(format!(
                    "duplicate header field {code}"
                )));
            }
            let value = match unmarshal_from(fields, &mut offset, &Sig::Variant)? {
                DbusValue::Variant(_, inner) => *inner,
                other => {
                    return Err(DbusError::Protocol(format!(
                        "header field value is not a variant: {other:?}"
                    )));
                }
            };
            validate_header_field(code, &value)?;
            headers.insert(code, value);
        }
        let body_signature = match headers.get(&HEADER_SIGNATURE) {
            Some(DbusValue::Signature(sig)) => sig.clone(),
            _ => String::new(),
        };
        if body_signature.is_empty() && body_len != 0 {
            return Err(DbusError::Protocol("body without signature".into()));
        }
        let body = bytes
            .get(header_end..total)
            .ok_or_else(|| DbusError::Protocol("message body truncated".into()))?
            .to_vec();
        Ok(Self {
            msg_type,
            flags,
            serial,
            headers,
            body_signature,
            body,
        })
    }
}

fn validate_header_field(code: u8, value: &DbusValue) -> Result<(), DbusError> {
    let valid = match code {
        HEADER_PATH => matches!(value, DbusValue::ObjectPath(_)),
        HEADER_INTERFACE | HEADER_MEMBER | HEADER_ERROR_NAME | HEADER_DESTINATION
        | HEADER_SENDER => matches!(value, DbusValue::String(_)),
        HEADER_REPLY_SERIAL | HEADER_UNIX_FDS => matches!(value, DbusValue::UInt32(_)),
        HEADER_SIGNATURE => match value {
            DbusValue::Signature(signature) => {
                parse_signature(signature)?;
                true
            }
            _ => false,
        },
        _ => true,
    };
    if valid {
        Ok(())
    } else {
        Err(DbusError::Protocol(format!(
            "header field {code} has the wrong type"
        )))
    }
}

fn align_up(value: usize, alignment: usize) -> Result<usize, DbusError> {
    let padding = (alignment - (value % alignment)) % alignment;
    value
        .checked_add(padding)
        .ok_or_else(|| DbusError::Protocol("message alignment overflow".into()))
}

/// Bus name request result.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NameOwner {
    PrimaryOwner,
    InQueue,
    AlreadyOwner,
    Exists,
}

/// One incoming method call with decoded values.
#[derive(Debug, Clone, PartialEq)]
pub struct IncomingCall {
    pub serial: u32,
    pub sender: Option<String>,
    pub path: String,
    pub interface: String,
    pub member: String,
    pub signature: String,
    pub values: Vec<DbusValue>,
}

/// Session-bus address.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BusAddress {
    Path(String),
    Abstract(String),
    Runtime,
}

impl BusAddress {
    /// Parse the first usable address in `DBUS_SESSION_BUS_ADDRESS`.
    pub fn parse(address: &str) -> Result<Self, DbusError> {
        for entry in address.split(';') {
            let entry = entry.trim();
            let Some(rest) = entry.strip_prefix("unix:") else {
                continue;
            };
            for pair in rest.split(',') {
                if let Some(path) = pair.strip_prefix("path=") {
                    return Ok(Self::Path(percent_decode(path)));
                }
                if let Some(name) = pair.strip_prefix("abstract=") {
                    return Ok(Self::Abstract(percent_decode(name)));
                }
                if pair == "runtime=yes" {
                    return Ok(Self::Runtime);
                }
            }
        }
        Err(DbusError::Protocol(format!(
            "no supported unix bus address in '{address}'"
        )))
    }

    /// Connect a stream to the address.
    pub fn connect(&self) -> Result<UnixStream, DbusError> {
        match self {
            BusAddress::Path(path) => {
                UnixStream::connect(path).map_err(|error| DbusError::Io(format!("{path}: {error}")))
            }
            BusAddress::Runtime => {
                let runtime = std::env::var("XDG_RUNTIME_DIR")
                    .map_err(|_| DbusError::Io("XDG_RUNTIME_DIR is unset".into()))?;
                let path = format!("{runtime}/bus");
                UnixStream::connect(&path)
                    .map_err(|error| DbusError::Io(format!("{path}: {error}")))
            }
            BusAddress::Abstract(name) => {
                #[cfg(target_os = "linux")]
                {
                    use std::os::linux::net::SocketAddrExt;
                    let addr = std::os::unix::net::SocketAddr::from_abstract_name(name.as_bytes())
                        .map_err(|error| DbusError::Io(error.to_string()))?;
                    UnixStream::connect_addr(&addr)
                        .map_err(|error| DbusError::Io(error.to_string()))
                }
                #[cfg(not(target_os = "linux"))]
                {
                    let _ = name;
                    Err(DbusError::Io("abstract sockets are Linux-only".into()))
                }
            }
        }
    }
}

fn percent_decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0usize;
    while index < bytes.len() {
        if bytes[index] == b'%'
            && index + 2 < bytes.len()
            && let Ok(value) = u8::from_str_radix(&text[index + 1..index + 3], 16)
        {
            out.push(value);
            index += 3;
            continue;
        }
        out.push(bytes[index]);
        index += 1;
    }
    String::from_utf8_lossy(&out).to_string()
}

/// Largest wire message accepted, matching the D-Bus specification limit.
const MAX_MESSAGE_LEN: usize = 128 * 1024 * 1024;

/// Client connection to a session bus.
pub struct SessionBus {
    stream: UnixStream,
    next_serial: u32,
    unique_name: String,
    read_timeout: Duration,
    nonblocking: bool,
    read_buffer: Vec<u8>,
    read_chunk: Vec<u8>,
}

impl SessionBus {
    /// Connect to the bus at `DBUS_SESSION_BUS_ADDRESS`, authenticate and say
    /// `Hello`.
    pub fn connect_session() -> Result<Self, DbusError> {
        let address = std::env::var("DBUS_SESSION_BUS_ADDRESS")
            .map_err(|_| DbusError::Io("DBUS_SESSION_BUS_ADDRESS is unset".into()))?;
        Self::connect_address(&address)
    }

    /// Connect to the system bus at `DBUS_SYSTEM_BUS_ADDRESS` or the standard
    /// system socket.
    pub fn connect_system() -> Result<Self, DbusError> {
        let address = std::env::var("DBUS_SYSTEM_BUS_ADDRESS")
            .unwrap_or_else(|_| format!("unix:path={SYSTEM_BUS_SOCKET}"));
        Self::connect_address(&address)
    }

    /// Connect to one D-Bus address, authenticate and say `Hello`.
    pub fn connect_address(address: &str) -> Result<Self, DbusError> {
        let address = BusAddress::parse(address)?;
        let stream = address.connect()?;
        Self::from_stream(stream)
    }

    /// Authenticate one connected stream and say `Hello`.
    pub fn from_stream(stream: UnixStream) -> Result<Self, DbusError> {
        let mut bus = Self {
            stream,
            next_serial: 1,
            unique_name: String::new(),
            read_timeout: Duration::from_millis(500),
            nonblocking: false,
            read_buffer: Vec::new(),
            read_chunk: vec![0u8; 8192],
        };
        bus.authenticate()?;
        bus.hello()?;
        Ok(bus)
    }

    pub fn unique_name(&self) -> &str {
        &self.unique_name
    }

    /// Clone the underlying socket for a readiness source.
    pub fn try_clone_stream(&self) -> Result<UnixStream, DbusError> {
        self.stream
            .try_clone()
            .map_err(|error| DbusError::Io(error.to_string()))
    }

    pub fn set_read_timeout(&mut self, timeout: Duration) {
        // A zero socket timeout means blocking on Linux, so zero polls use
        // non-blocking reads instead. Poll hooks ask for zero every loop, so
        // skip socket mode syscalls once the requested mode is active.
        if timeout.is_zero() {
            if self.nonblocking && self.read_timeout.is_zero() {
                return;
            }
            let _ = self.stream.set_read_timeout(None);
            let _ = self.stream.set_nonblocking(true);
            self.nonblocking = true;
            self.read_timeout = Duration::ZERO;
        } else {
            if !self.nonblocking && self.read_timeout == timeout {
                return;
            }
            let _ = self.stream.set_nonblocking(false);
            let _ = self.stream.set_read_timeout(Some(timeout));
            self.nonblocking = false;
            self.read_timeout = timeout;
        }
    }

    fn authenticate(&mut self) -> Result<(), DbusError> {
        let uid = current_uid();
        let hex: String = uid
            .to_string()
            .bytes()
            .map(|byte| format!("{byte:02x}"))
            .collect();
        let request = format!("\0AUTH EXTERNAL {hex}\r\n");
        self.stream
            .write_all(request.as_bytes())
            .map_err(|error| DbusError::Io(error.to_string()))?;
        let line = self.read_auth_line()?;
        if !line.starts_with("OK ") {
            return Err(DbusError::Auth(line.trim().to_string()));
        }
        self.stream
            .write_all(b"BEGIN\r\n")
            .map_err(|error| DbusError::Io(error.to_string()))?;
        Ok(())
    }

    fn read_auth_line(&mut self) -> Result<String, DbusError> {
        let mut line = Vec::new();
        let mut byte = [0u8; 1];
        loop {
            self.stream
                .read_exact(&mut byte)
                .map_err(|error| DbusError::Io(error.to_string()))?;
            line.push(byte[0]);
            if line.ends_with(b"\r\n") {
                return Ok(String::from_utf8_lossy(&line).to_string());
            }
            if line.len() > 4096 {
                return Err(DbusError::Auth("auth line too long".into()));
            }
        }
    }

    fn hello(&mut self) -> Result<(), DbusError> {
        let serial = self.allocate_serial();
        let message = Message::method_call(
            serial,
            "org.freedesktop.DBus",
            "/org/freedesktop/DBus",
            "org.freedesktop.DBus",
            "Hello",
            "",
            &[],
        )?;
        self.write_message(&message)?;
        loop {
            let Some(reply) = self.read_message()? else {
                return Err(DbusError::Protocol("Hello timed out".into()));
            };
            if reply.msg_type == TYPE_METHOD_RETURN
                && reply.header_u32(HEADER_REPLY_SERIAL) == Some(serial)
            {
                let values = reply.body_values()?;
                match values.first() {
                    Some(DbusValue::String(name)) => {
                        self.unique_name = name.clone();
                        return Ok(());
                    }
                    _ => return Err(DbusError::Protocol("Hello reply lacks name".into())),
                }
            }
            if reply.msg_type == TYPE_ERROR && reply.header_u32(HEADER_REPLY_SERIAL) == Some(serial)
            {
                return Err(DbusError::Remote(error_text(&reply)));
            }
        }
    }

    pub fn allocate_serial(&mut self) -> u32 {
        let serial = self.next_serial.max(1);
        self.next_serial = self.next_serial.wrapping_add(1).max(1);
        serial
    }

    pub fn write_message(&mut self, message: &Message) -> Result<(), DbusError> {
        let bytes = message.encode()?;
        self.stream
            .write_all(&bytes)
            .map_err(|error| DbusError::Io(error.to_string()))?;
        self.stream
            .flush()
            .map_err(|error| DbusError::Io(error.to_string()))
    }

    fn buffered_message_len(&self) -> Result<usize, DbusError> {
        let fixed = self
            .read_buffer
            .get(..16)
            .ok_or_else(|| DbusError::Protocol("message shorter than header".into()))?;
        if fixed[0] != b'l' {
            return Err(DbusError::Protocol(
                "only little-endian is supported".into(),
            ));
        }
        if fixed[3] != 1 {
            return Err(DbusError::Protocol("unsupported protocol version".into()));
        }
        let msg_type = fixed[1];
        if !(TYPE_METHOD_CALL..=TYPE_SIGNAL).contains(&msg_type) {
            return Err(DbusError::Protocol(format!(
                "invalid message type {msg_type}"
            )));
        }
        let body_len = wire_u32(fixed, 4)? as usize;
        let serial = wire_u32(fixed, 8)?;
        if serial == 0 {
            return Err(DbusError::Protocol("zero message serial".into()));
        }
        let fields_len = wire_u32(fixed, 12)? as usize;
        let fields_end = 16usize
            .checked_add(fields_len)
            .ok_or_else(|| DbusError::Protocol("header fields length overflow".into()))?;
        let total = align_up(fields_end, 8)?
            .checked_add(body_len)
            .ok_or_else(|| DbusError::Protocol("message length overflow".into()))?;
        if total > MAX_MESSAGE_LEN {
            return Err(DbusError::Protocol(format!(
                "message length {total} exceeds limit"
            )));
        }
        Ok(total)
    }

    /// Read one complete message, returning `None` on a read timeout.
    /// Partial reads stay buffered across calls so non-blocking polling can
    /// resume a split message without losing bytes.
    pub fn read_message(&mut self) -> Result<Option<Message>, DbusError> {
        loop {
            if self.read_buffer.len() >= 16 {
                let total = self.buffered_message_len()?;
                if self.read_buffer.len() >= total {
                    let bytes: Vec<u8> = self.read_buffer.drain(..total).collect();
                    return Message::decode(&bytes).map(Some);
                }
            }
            let mut chunk = std::mem::take(&mut self.read_chunk);
            let read = self.stream.read(&mut chunk);
            self.read_chunk = chunk;
            match read {
                Ok(0) => {
                    return Err(DbusError::Io("d-bus connection closed".into()));
                }
                Ok(read) => {
                    self.read_buffer.extend_from_slice(&self.read_chunk[..read]);
                }
                Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(error)
                    if matches!(
                        error.kind(),
                        std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                    ) =>
                {
                    return Ok(None);
                }
                Err(error) => return Err(DbusError::Io(error.to_string())),
            }
        }
    }

    /// Request ownership of one bus name without replacing another owner.
    pub fn request_name(&mut self, name: &str) -> Result<NameOwner, DbusError> {
        let serial = self.allocate_serial();
        let message = Message::method_call(
            serial,
            "org.freedesktop.DBus",
            "/org/freedesktop/DBus",
            "org.freedesktop.DBus",
            "RequestName",
            "su",
            &[DbusValue::String(name.to_string()), DbusValue::UInt32(0)],
        )?;
        self.write_message(&message)?;
        loop {
            let Some(reply) = self.read_message()? else {
                return Err(DbusError::Protocol("RequestName timed out".into()));
            };
            if reply.header_u32(HEADER_REPLY_SERIAL) != Some(serial) {
                continue;
            }
            if reply.msg_type == TYPE_ERROR {
                return Err(DbusError::Remote(error_text(&reply)));
            }
            let values = reply.body_values()?;
            let code = match values.first() {
                Some(DbusValue::UInt32(code)) => *code,
                _ => {
                    return Err(DbusError::Protocol("RequestName reply lacks result".into()));
                }
            };
            return match code {
                1 => Ok(NameOwner::PrimaryOwner),
                2 => Ok(NameOwner::InQueue),
                3 => Ok(NameOwner::Exists),
                4 => Ok(NameOwner::AlreadyOwner),
                other => Err(DbusError::Protocol(format!(
                    "unknown RequestName result {other}"
                ))),
            };
        }
    }

    /// Send one method call and wait for its reply.
    pub fn call(&mut self, message: &Message) -> Result<Message, DbusError> {
        let serial = message.serial;
        self.write_message(message)?;
        loop {
            let Some(reply) = self.read_message()? else {
                return Err(DbusError::Protocol("call timed out".into()));
            };
            if reply.header_u32(HEADER_REPLY_SERIAL) == Some(serial) {
                if reply.msg_type == TYPE_ERROR {
                    return Err(DbusError::Remote(error_text(&reply)));
                }
                return Ok(reply);
            }
        }
    }

    /// Split the connection into a raw pair for transport loops.
    pub fn shutdown(&self) {
        let _ = self.stream.shutdown(Shutdown::Both);
    }
}

fn error_text(message: &Message) -> String {
    let name = message.header_string(HEADER_ERROR_NAME).unwrap_or("error");
    let detail = message
        .body_values()
        .ok()
        .and_then(|values| match values.first() {
            Some(DbusValue::String(text)) => Some(text.clone()),
            _ => None,
        })
        .unwrap_or_else(|| "no detail".into());
    format!("{name}: {detail}")
}

fn current_uid() -> u32 {
    if let Ok(status) = std::fs::read_to_string("/proc/self/status") {
        for line in status.lines() {
            if let Some(rest) = line.strip_prefix("Uid:")
                && let Some(value) = rest.split_whitespace().next()
                && let Ok(uid) = value.parse::<u32>()
            {
                return uid;
            }
        }
    }
    0
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::thread;

    fn test_bus(stream: UnixStream) -> SessionBus {
        SessionBus {
            stream,
            next_serial: 1,
            unique_name: String::new(),
            read_timeout: Duration::from_millis(500),
            nonblocking: false,
            read_buffer: Vec::new(),
            read_chunk: vec![0u8; 8192],
        }
    }

    fn test_call(serial: u32, member: &str, body: &str) -> Message {
        Message::method_call(
            serial,
            "org.example.Service",
            "/org/example/Object",
            "org.example.Interface",
            member,
            "s",
            &[DbusValue::String(body.to_string())],
        )
        .unwrap()
    }

    fn raw_frame(
        msg_type: u8,
        serial: u32,
        fields: &[(u8, &str, DbusValue)],
        body: &[u8],
    ) -> Vec<u8> {
        let mut bytes = vec![b'l', msg_type, 0, 1];
        bytes.extend_from_slice(&(body.len() as u32).to_le_bytes());
        bytes.extend_from_slice(&serial.to_le_bytes());
        let len_pos = bytes.len();
        bytes.extend_from_slice(&0u32.to_le_bytes());
        let data_start = bytes.len();
        for (code, signature, value) in fields {
            align_len(&mut bytes, 8);
            marshal_into(&DbusValue::Byte(*code), &Sig::Byte, &mut bytes).unwrap();
            marshal_variant(signature, value, &mut bytes).unwrap();
        }
        let fields_len = (bytes.len() - data_start) as u32;
        bytes[len_pos..len_pos + 4].copy_from_slice(&fields_len.to_le_bytes());
        align_len(&mut bytes, 8);
        bytes.extend_from_slice(body);
        bytes
    }

    fn body_message(signature: &str, body: Vec<u8>) -> Message {
        let mut message = Message::new(TYPE_METHOD_CALL, 1);
        message.body_signature = signature.to_string();
        message.body = body;
        message
    }

    #[test]
    fn repeated_poll_timeout_reuses_active_socket_mode() {
        let (left, _right) = std::os::unix::net::UnixStream::pair().unwrap();
        let mut bus = test_bus(left);
        bus.set_read_timeout(Duration::ZERO);
        assert!(bus.nonblocking);
        assert!(bus.read_timeout.is_zero());
        bus.set_read_timeout(Duration::ZERO);
        assert!(bus.nonblocking);
        bus.set_read_timeout(Duration::from_millis(5));
        assert!(!bus.nonblocking);
        assert_eq!(bus.read_timeout, Duration::from_millis(5));
        bus.set_read_timeout(Duration::from_millis(5));
        assert!(!bus.nonblocking);
    }

    #[test]
    fn zero_read_timeout_returns_would_block_without_blocking() {
        let (left, _right) = std::os::unix::net::UnixStream::pair().unwrap();
        let mut bus = test_bus(left);
        bus.set_read_timeout(Duration::ZERO);
        assert_eq!(bus.read_message().unwrap(), None);
        assert!(bus.read_buffer.is_empty());
    }

    #[test]
    fn nonblocking_read_reassembles_a_split_fixed_header() {
        let (left, mut right) = UnixStream::pair().unwrap();
        let mut bus = test_bus(left);
        bus.set_read_timeout(Duration::ZERO);
        let encoded = test_call(11, "SplitHeader", "split").encode().unwrap();
        right.write_all(&encoded[..7]).unwrap();
        assert_eq!(bus.read_message().unwrap(), None);
        assert_eq!(bus.read_buffer.len(), 7);
        right.write_all(&encoded[7..]).unwrap();
        let decoded = bus.read_message().unwrap().unwrap();
        assert_eq!(decoded.serial, 11);
        assert_eq!(decoded.header_string(HEADER_MEMBER), Some("SplitHeader"));
        assert!(bus.read_buffer.is_empty());
        assert_eq!(bus.read_message().unwrap(), None);
    }

    #[test]
    fn nonblocking_read_reassembles_a_split_body() {
        let (left, mut right) = UnixStream::pair().unwrap();
        let mut bus = test_bus(left);
        bus.set_read_timeout(Duration::ZERO);
        let encoded = test_call(12, "SplitBody", "split body payload")
            .encode()
            .unwrap();
        let fields_len = u32::from_le_bytes(encoded[12..16].try_into().unwrap()) as usize;
        let header_end = align_up(16 + fields_len, 8).unwrap();
        assert!(header_end + 2 < encoded.len());
        let cut = encoded.len() - 2;
        right.write_all(&encoded[..cut]).unwrap();
        assert_eq!(bus.read_message().unwrap(), None);
        assert_eq!(bus.read_buffer.len(), cut);
        right.write_all(&encoded[cut..]).unwrap();
        let decoded = bus.read_message().unwrap().unwrap();
        assert_eq!(decoded.serial, 12);
        assert_eq!(
            decoded.body_values().unwrap(),
            vec![DbusValue::String("split body payload".into())]
        );
        assert!(bus.read_buffer.is_empty());
    }

    #[test]
    fn nonblocking_read_accepts_one_byte_at_a_time() {
        let (left, mut right) = UnixStream::pair().unwrap();
        let mut bus = test_bus(left);
        bus.set_read_timeout(Duration::ZERO);
        let encoded = test_call(13, "ByteAtATime", "drip").encode().unwrap();
        let last = encoded.len() - 1;
        for (index, byte) in encoded.iter().enumerate() {
            right.write_all(&[*byte]).unwrap();
            let message = bus.read_message().unwrap();
            if index == last {
                let decoded = message.expect("final byte completes message");
                assert_eq!(decoded.serial, 13);
                assert_eq!(
                    decoded.body_values().unwrap(),
                    vec![DbusValue::String("drip".into())]
                );
            } else {
                assert!(message.is_none(), "byte {index} completed early");
            }
        }
        assert!(bus.read_buffer.is_empty());
    }

    #[test]
    fn nonblocking_read_returns_multiple_buffered_messages_in_order() {
        let (left, mut right) = UnixStream::pair().unwrap();
        let mut bus = test_bus(left);
        bus.set_read_timeout(Duration::ZERO);
        let first = test_call(21, "First", "one").encode().unwrap();
        let second = test_call(22, "Second", "two").encode().unwrap();
        let mut combined = first;
        combined.extend_from_slice(&second);
        right.write_all(&combined).unwrap();
        let one = bus.read_message().unwrap().unwrap();
        let two = bus.read_message().unwrap().unwrap();
        assert_eq!(one.serial, 21);
        assert_eq!(one.header_string(HEADER_MEMBER), Some("First"));
        assert_eq!(two.serial, 22);
        assert_eq!(two.header_string(HEADER_MEMBER), Some("Second"));
        assert!(bus.read_buffer.is_empty());
        assert_eq!(bus.read_message().unwrap(), None);
    }

    #[test]
    fn nonblocking_read_preserves_partial_bytes_across_repeated_would_blocks() {
        let (left, mut right) = UnixStream::pair().unwrap();
        let mut bus = test_bus(left);
        bus.set_read_timeout(Duration::ZERO);
        let encoded = test_call(31, "WouldBlock", "kept").encode().unwrap();
        assert_eq!(bus.read_message().unwrap(), None);
        right.write_all(&encoded[..5]).unwrap();
        assert_eq!(bus.read_message().unwrap(), None);
        assert_eq!(bus.read_message().unwrap(), None);
        assert_eq!(bus.read_buffer.len(), 5);
        right.write_all(&encoded[5..17]).unwrap();
        assert_eq!(bus.read_message().unwrap(), None);
        assert_eq!(bus.read_buffer.len(), 17);
        right.write_all(&encoded[17..]).unwrap();
        let decoded = bus.read_message().unwrap().unwrap();
        assert_eq!(decoded.serial, 31);
        assert_eq!(
            decoded.body_values().unwrap(),
            vec![DbusValue::String("kept".into())]
        );
    }

    #[test]
    fn timeout_read_retains_a_partial_message_between_calls() {
        let (left, mut right) = UnixStream::pair().unwrap();
        let mut bus = test_bus(left);
        bus.set_read_timeout(Duration::from_millis(20));
        let encoded = test_call(41, "TimeoutSplit", "retained").encode().unwrap();
        right.write_all(&encoded[..6]).unwrap();
        let started = std::time::Instant::now();
        assert_eq!(bus.read_message().unwrap(), None);
        assert!(started.elapsed() >= Duration::from_millis(5));
        assert_eq!(bus.read_buffer.len(), 6);
        right.write_all(&encoded[6..]).unwrap();
        let decoded = bus.read_message().unwrap().unwrap();
        assert_eq!(decoded.serial, 41);
        assert_eq!(
            decoded.body_values().unwrap(),
            vec![DbusValue::String("retained".into())]
        );
    }

    #[test]
    fn malformed_header_lengths_fail_before_waiting_for_more_bytes() {
        let (left, mut right) = UnixStream::pair().unwrap();
        let mut bus = test_bus(left);
        bus.set_read_timeout(Duration::ZERO);
        let mut fixed = [0u8; 16];
        fixed[0] = b'l';
        fixed[1] = TYPE_METHOD_CALL;
        fixed[3] = 1;
        fixed[4..8].copy_from_slice(&u32::MAX.to_le_bytes());
        fixed[8..12].copy_from_slice(&1u32.to_le_bytes());
        right.write_all(&fixed).unwrap();
        let error = bus.read_message().unwrap_err();
        assert!(matches!(error, DbusError::Protocol(_)));
    }

    #[test]
    fn non_little_endian_fixed_header_is_rejected() {
        let (left, mut right) = UnixStream::pair().unwrap();
        let mut bus = test_bus(left);
        bus.set_read_timeout(Duration::ZERO);
        let mut fixed = [0u8; 16];
        fixed[0] = b'B';
        fixed[1] = TYPE_METHOD_CALL;
        fixed[3] = 1;
        fixed[8..12].copy_from_slice(&1u32.to_le_bytes());
        right.write_all(&fixed).unwrap();
        let error = bus.read_message().unwrap_err();
        assert!(matches!(error, DbusError::Protocol(_)));
    }

    #[test]
    fn malformed_frame_corpus_rejects_prefix_length_and_header_errors() {
        let valid = test_call(7, "Corpus", "body").encode().unwrap();
        for cut in 0..valid.len() {
            assert!(
                Message::decode(&valid[..cut]).is_err(),
                "prefix {cut} accepted"
            );
        }
        let mut trailing = valid.clone();
        trailing.push(0);
        assert!(Message::decode(&trailing).is_err());

        let mut bad = valid.clone();
        bad[0] = b'B';
        assert!(Message::decode(&bad).is_err());
        bad = valid.clone();
        bad[3] = 2;
        assert!(Message::decode(&bad).is_err());
        bad = valid.clone();
        bad[1] = 0;
        assert!(Message::decode(&bad).is_err());
        bad = valid.clone();
        bad[1] = 5;
        assert!(Message::decode(&bad).is_err());
        bad = valid.clone();
        bad[8..12].copy_from_slice(&0u32.to_le_bytes());
        assert!(Message::decode(&bad).is_err());
        bad = valid.clone();
        bad[4..8].copy_from_slice(&u32::MAX.to_le_bytes());
        assert!(Message::decode(&bad).is_err());
        bad = valid.clone();
        bad[12..16].copy_from_slice(&u32::MAX.to_le_bytes());
        assert!(Message::decode(&bad).is_err());
        bad = valid.clone();
        let fields_len = u32::from_le_bytes(valid[12..16].try_into().unwrap());
        bad[12..16].copy_from_slice(&(fields_len + 1).to_le_bytes());
        assert!(Message::decode(&bad).is_err());

        let mut oversized = vec![0u8; 16];
        oversized[0] = b'l';
        oversized[1] = TYPE_METHOD_CALL;
        oversized[3] = 1;
        oversized[4..8].copy_from_slice(&((MAX_MESSAGE_LEN + 1) as u32).to_le_bytes());
        oversized[8..12].copy_from_slice(&1u32.to_le_bytes());
        assert!(Message::decode(&oversized).is_err());
    }

    #[test]
    fn malformed_header_fields_are_rejected() {
        let wrong_path_type = Message::new(TYPE_METHOD_CALL, 1)
            .set_header(HEADER_PATH, DbusValue::String("/path".into()))
            .encode()
            .unwrap();
        assert!(Message::decode(&wrong_path_type).is_err());

        let wrong_signature_type = Message::new(TYPE_METHOD_CALL, 1)
            .set_header(HEADER_SIGNATURE, DbusValue::String("s".into()))
            .encode()
            .unwrap();
        assert!(Message::decode(&wrong_signature_type).is_err());

        let bad_signature = raw_frame(
            TYPE_METHOD_CALL,
            1,
            &[(HEADER_SIGNATURE, "g", DbusValue::Signature("a".into()))],
            &[],
        );
        assert!(Message::decode(&bad_signature).is_err());

        let duplicate = raw_frame(
            TYPE_METHOD_CALL,
            1,
            &[
                (HEADER_PATH, "o", DbusValue::ObjectPath("/a".into())),
                (HEADER_PATH, "o", DbusValue::ObjectPath("/b".into())),
            ],
            &[],
        );
        assert!(Message::decode(&duplicate).is_err());

        let zero_code = raw_frame(
            TYPE_METHOD_CALL,
            1,
            &[(0, "s", DbusValue::String("x".into()))],
            &[],
        );
        assert!(Message::decode(&zero_code).is_err());

        let mut truncated_field = vec![b'l', TYPE_METHOD_CALL, 0, 1];
        truncated_field.extend_from_slice(&0u32.to_le_bytes());
        truncated_field.extend_from_slice(&1u32.to_le_bytes());
        truncated_field.extend_from_slice(&8u32.to_le_bytes());
        truncated_field.extend_from_slice(&[1, 0, 0, 0, 0, 0, 0, 0]);
        assert!(Message::decode(&truncated_field).is_err());

        let body_without_signature = raw_frame(TYPE_METHOD_CALL, 1, &[], &[1, 2, 3]);
        assert!(Message::decode(&body_without_signature).is_err());
    }

    #[test]
    fn parse_signature_rejects_malformed_and_deep_signatures() {
        for signature in [
            "a", "(", "(s", "{su", "a{", "()", "a()", "z", "a{s}", "a{vs}",
        ] {
            assert!(
                parse_signature(signature).is_err(),
                "signature {signature} accepted"
            );
        }
        let accepted = format!("{}s", "a".repeat(32));
        assert!(parse_signature(&accepted).is_ok());
        let too_deep = format!("{}s", "a".repeat(33));
        assert!(parse_signature(&too_deep).is_err());
    }

    #[test]
    fn body_values_rejects_invalid_values_and_array_boundaries() {
        assert!(
            body_message("b", 2u32.to_le_bytes().to_vec())
                .body_values()
                .is_err()
        );
        assert!(
            body_message("s", vec![2, 0, 0, 0, b'h', b'i'])
                .body_values()
                .is_err()
        );
        assert!(
            body_message("s", vec![1, 0, 0, 0, 0xff, 0])
                .body_values()
                .is_err()
        );
        assert!(
            body_message("s", vec![3, 0, 0, 0, b'a', 0, b'b', 0])
                .body_values()
                .is_err()
        );
        assert!(
            body_message("s", vec![10, 0, 0, 0, b'a', 0])
                .body_values()
                .is_err()
        );
        assert!(body_message("", vec![0, 0, 0, 0]).body_values().is_err());
        assert!(
            body_message("u", vec![1, 0, 0, 0, 0, 0, 0, 0])
                .body_values()
                .is_err()
        );
        assert!(
            body_message("au", vec![10, 0, 0, 0, 1, 0, 0, 0])
                .body_values()
                .is_err()
        );
        assert!(
            body_message("au", vec![0xff, 0xff, 0xff, 0xff])
                .body_values()
                .is_err()
        );
        assert!(
            body_message("as", vec![4, 0, 0, 0, 4, 0, 0, 0, 0, 0, 0, 0, 0, 0])
                .body_values()
                .is_err()
        );
        assert!(
            body_message("a{sv}", vec![4, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0])
                .body_values()
                .is_err()
        );
        assert!(body_message("v", vec![0]).body_values().is_err());
        assert!(body_message("v", vec![1, b'z', 0]).body_values().is_err());
        assert!(
            body_message("v", vec![1, b'b', 0, 0, 2, 0, 0, 0])
                .body_values()
                .is_err()
        );
    }

    #[test]
    fn buffered_message_len_rejects_malformed_fixed_headers() {
        let (left, _right) = UnixStream::pair().unwrap();
        let mut bus = test_bus(left);
        bus.read_buffer = vec![0; 15];
        assert!(bus.buffered_message_len().is_err());

        let mut fixed = [0u8; 16];
        fixed[0] = b'l';
        fixed[1] = TYPE_METHOD_CALL;
        fixed[3] = 1;
        fixed[8..12].copy_from_slice(&1u32.to_le_bytes());
        bus.read_buffer = fixed.to_vec();
        assert_eq!(bus.buffered_message_len().unwrap(), 16);

        for mutate in [
            |bytes: &mut [u8; 16]| bytes[0] = b'B',
            |bytes: &mut [u8; 16]| bytes[3] = 2,
            |bytes: &mut [u8; 16]| bytes[1] = 0,
            |bytes: &mut [u8; 16]| bytes[1] = 5,
            |bytes: &mut [u8; 16]| bytes[8..12].copy_from_slice(&0u32.to_le_bytes()),
            |bytes: &mut [u8; 16]| bytes[4..8].copy_from_slice(&u32::MAX.to_le_bytes()),
            |bytes: &mut [u8; 16]| bytes[12..16].copy_from_slice(&u32::MAX.to_le_bytes()),
        ] {
            let mut bad = fixed;
            mutate(&mut bad);
            bus.read_buffer = bad.to_vec();
            assert!(bus.buffered_message_len().is_err());
        }
        assert!(wire_u32(&[], 0).is_err());
        assert!(wire_u32(&[0, 0, 0], 0).is_err());
        assert!(wire_u32(&[0, 0, 0, 0], 1).is_err());
    }

    #[test]
    fn notify_signature_marshals_and_unmarshals() {
        let signature = "susssasa{sv}i";
        let values = vec![
            DbusValue::String("App".into()),
            DbusValue::UInt32(0),
            DbusValue::String("icon".into()),
            DbusValue::String("Summary".into()),
            DbusValue::String("Body".into()),
            DbusValue::Array(vec![
                DbusValue::String("open".into()),
                DbusValue::String("Open".into()),
            ]),
            DbusValue::Dict(vec![(
                DbusValue::String("urgency".into()),
                DbusValue::Variant("y".into(), Box::new(DbusValue::Byte(2))),
            )]),
            DbusValue::Int32(-1),
        ];
        let mut body = Vec::new();
        let sigs = parse_signature(signature).unwrap();
        for (value, sig) in values.iter().zip(&sigs) {
            marshal_into(value, sig, &mut body).unwrap();
        }
        let mut offset = 0;
        let decoded: Vec<DbusValue> = sigs
            .iter()
            .map(|sig| unmarshal_from(&body, &mut offset, sig).unwrap())
            .collect();
        assert_eq!(decoded, values);
    }

    #[test]
    fn message_round_trip_preserves_headers_and_body() {
        let message = Message::method_call(
            7,
            "org.freedesktop.Notifications",
            "/org/freedesktop/Notifications",
            "org.freedesktop.Notifications",
            "Notify",
            "ss",
            &[
                DbusValue::String("app".into()),
                DbusValue::String("hello".into()),
            ],
        )
        .unwrap();
        let bytes = message.encode().unwrap();
        assert_eq!(bytes[0], b'l');
        let decoded = Message::decode(&bytes).unwrap();
        assert_eq!(decoded.serial, 7);
        assert_eq!(decoded.msg_type, TYPE_METHOD_CALL);
        assert_eq!(
            decoded.header_string(HEADER_PATH),
            Some("/org/freedesktop/Notifications")
        );
        assert_eq!(decoded.header_string(HEADER_MEMBER), Some("Notify"));
        assert_eq!(
            decoded.body_values().unwrap(),
            vec![
                DbusValue::String("app".into()),
                DbusValue::String("hello".into())
            ]
        );
    }

    #[test]
    fn empty_arrays_keep_alignment_for_following_arguments() {
        let message = Message::method_call(
            1,
            "dest",
            "/path",
            "iface",
            "Member",
            "asa{sv}u",
            &[
                DbusValue::Array(vec![]),
                DbusValue::Dict(vec![]),
                DbusValue::UInt32(9),
            ],
        )
        .unwrap();
        let decoded = Message::decode(&message.encode().unwrap()).unwrap();
        let values = decoded.body_values().unwrap();
        assert_eq!(
            values,
            vec![
                DbusValue::Array(vec![]),
                DbusValue::Dict(vec![]),
                DbusValue::UInt32(9)
            ]
        );
    }

    #[test]
    fn bus_address_parses_path_abstract_and_runtime() {
        let runtime = "/run/user/";
        assert_eq!(
            BusAddress::parse(&format!("unix:path={runtime}1000/bus")).unwrap(),
            BusAddress::Path(format!("{runtime}1000/bus"))
        );
        assert_eq!(
            BusAddress::parse("unix:abstract=/tmp/dbus-abc%2Fdef").unwrap(),
            BusAddress::Abstract("/tmp/dbus-abc/def".into())
        );
        assert_eq!(
            BusAddress::parse("unix:runtime=yes,guid=abc").unwrap(),
            BusAddress::Runtime
        );
        assert!(BusAddress::parse("tcp:host=localhost").is_err());
    }

    #[test]
    fn session_bus_authenticates_and_requests_a_name_against_fake_peer() {
        let (client, mut server) = UnixStream::pair().unwrap();
        server
            .set_read_timeout(Some(Duration::from_secs(2)))
            .unwrap();
        let handle = thread::spawn(move || {
            let mut first = [0u8; 1];
            server.read_exact(&mut first).unwrap();
            assert_eq!(first[0], 0);
            let mut auth_line = Vec::new();
            let mut byte = [0u8; 1];
            loop {
                server.read_exact(&mut byte).unwrap();
                auth_line.push(byte[0]);
                if auth_line.ends_with(b"\r\n") {
                    break;
                }
            }
            let auth = String::from_utf8(auth_line).unwrap();
            assert!(auth.starts_with("AUTH EXTERNAL "));
            server.write_all(b"OK 0123456789abcdef\r\n").unwrap();
            let mut begin = [0u8; 7];
            server.read_exact(&mut begin).unwrap();
            assert_eq!(&begin, b"BEGIN\r\n");
            // Read Hello call.
            let hello = read_client_message(&mut server);
            assert_eq!(hello.header_string(HEADER_MEMBER), Some("Hello"));
            let reply =
                Message::method_return(1, 1, "s", &[DbusValue::String(":1.42".into())]).unwrap();
            server.write_all(&reply.encode().unwrap()).unwrap();
            let request = read_client_message(&mut server);
            assert_eq!(request.header_string(HEADER_MEMBER), Some("RequestName"));
            let reply = Message::method_return(2, 2, "u", &[DbusValue::UInt32(1)]).unwrap();
            server.write_all(&reply.encode().unwrap()).unwrap();
        });
        let mut bus = SessionBus::from_stream(client).unwrap();
        assert_eq!(bus.unique_name(), ":1.42");
        assert_eq!(
            bus.request_name("org.freedesktop.Notifications").unwrap(),
            NameOwner::PrimaryOwner
        );
        handle.join().unwrap();
    }

    fn read_client_message(stream: &mut UnixStream) -> Message {
        let mut fixed = [0u8; 16];
        stream.read_exact(&mut fixed).unwrap();
        let fields_len = u32::from_le_bytes(fixed[12..16].try_into().unwrap()) as usize;
        let body_len = u32::from_le_bytes(fixed[4..8].try_into().unwrap()) as usize;
        let header_end = align_up(16 + fields_len, 8).unwrap();
        let remaining = header_end + body_len - 16;
        let mut bytes = fixed.to_vec();
        let mut rest = vec![0u8; remaining];
        stream.read_exact(&mut rest).unwrap();
        bytes.extend_from_slice(&rest);
        Message::decode(&bytes).unwrap()
    }
}
