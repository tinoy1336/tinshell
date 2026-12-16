//! Minimal D-Bus wire protocol and the FileChooser backend connection.

use std::collections::BTreeMap;
use std::io::{self, Read, Write};
use std::os::unix::net::UnixStream;
use std::time::{Duration, Instant};

use crate::request::{BackendError, PortalBackend};

pub const DBUS_TYPE_METHOD_CALL: u8 = 1;
pub const DBUS_TYPE_METHOD_RETURN: u8 = 2;
pub const DBUS_TYPE_ERROR: u8 = 3;

const F_PATH: u8 = 1;
const F_INTERFACE: u8 = 2;
const F_MEMBER: u8 = 3;
const F_ERROR_NAME: u8 = 4;
const F_REPLY_SERIAL: u8 = 5;
const F_DESTINATION: u8 = 6;
const F_SENDER: u8 = 7;
const F_SIGNATURE: u8 = 8;

/// D-Bus error names used by the backend.
pub const ERROR_UNKNOWN_METHOD: &str = "org.freedesktop.DBus.Error.UnknownMethod";
pub const ERROR_UNKNOWN_INTERFACE: &str = "org.freedesktop.DBus.Error.UnknownInterface";
pub const ERROR_UNKNOWN_OBJECT: &str = "org.freedesktop.DBus.Error.UnknownObject";
pub const ERROR_FAILED: &str = "org.freedesktop.DBus.Error.Failed";

/// One decoded D-Bus value.
#[derive(Debug, Clone, PartialEq)]
pub enum DbusValue {
    Byte(u8),
    Bool(bool),
    I32(i32),
    U32(u32),
    U64(u64),
    F64(f64),
    Str(String),
    Array(Vec<DbusValue>),
    Struct(Vec<DbusValue>),
    Variant(Box<DbusValue>),
}

impl DbusValue {
    pub fn as_str(&self) -> Option<&str> {
        match self {
            DbusValue::Str(value) => Some(value),
            DbusValue::Variant(inner) => inner.as_str(),
            _ => None,
        }
    }

    pub fn as_bool(&self) -> Option<bool> {
        match self {
            DbusValue::Bool(value) => Some(*value),
            DbusValue::Variant(inner) => inner.as_bool(),
            _ => None,
        }
    }

    pub fn as_u32(&self) -> Option<u32> {
        match self {
            DbusValue::U32(value) => Some(*value),
            DbusValue::Variant(inner) => inner.as_u32(),
            _ => None,
        }
    }

    pub fn as_array(&self) -> Option<&[DbusValue]> {
        match self {
            DbusValue::Array(items) => Some(items),
            DbusValue::Variant(inner) => inner.as_array(),
            _ => None,
        }
    }

    pub fn as_bytes(&self) -> Option<Vec<u8>> {
        let items = self.as_array()?;
        let mut bytes = Vec::with_capacity(items.len());
        for item in items {
            match item {
                DbusValue::Byte(value) => bytes.push(*value),
                _ => return None,
            }
        }
        Some(bytes)
    }

    /// Unwrap nested variants.
    pub fn deep_unpack(&self) -> &DbusValue {
        let mut value = self;
        while let DbusValue::Variant(inner) = value {
            value = inner;
        }
        value
    }
}

/// Read an `a{sv}` dictionary into a map with each variant unwrapped once.
pub fn dict_from_value(value: &DbusValue) -> Result<BTreeMap<String, DbusValue>, DbusError> {
    let mut map = BTreeMap::new();
    let Some(items) = value.as_array() else {
        return Err(DbusError::Codec("options is not a dictionary".to_string()));
    };
    for item in items {
        let DbusValue::Struct(pair) = item else {
            return Err(DbusError::Codec(
                "dictionary entry is not a struct".to_string(),
            ));
        };
        if pair.len() != 2 {
            return Err(DbusError::Codec("dictionary entry width".to_string()));
        }
        let Some(key) = pair[0].as_str() else {
            return Err(DbusError::Codec(
                "dictionary key is not a string".to_string(),
            ));
        };
        map.insert(key.to_string(), pair[1].deep_unpack().clone());
    }
    Ok(map)
}

/// Decoded D-Bus message.
#[derive(Debug, Clone, PartialEq)]
pub struct Message {
    pub msg_type: u8,
    pub serial: u32,
    pub fields: BTreeMap<u8, DbusValue>,
    pub body: Vec<u8>,
}

impl Message {
    pub fn field_str(&self, code: u8) -> Option<&str> {
        self.fields.get(&code).and_then(DbusValue::as_str)
    }

    pub fn field_u32(&self, code: u8) -> Option<u32> {
        self.fields.get(&code).and_then(DbusValue::as_u32)
    }

    pub fn signature(&self) -> &str {
        self.field_str(F_SIGNATURE).unwrap_or("")
    }

    pub fn path(&self) -> Option<&str> {
        self.field_str(F_PATH)
    }

    pub fn interface(&self) -> Option<&str> {
        self.field_str(F_INTERFACE)
    }

    pub fn member(&self) -> Option<&str> {
        self.field_str(F_MEMBER)
    }

    pub fn sender(&self) -> Option<&str> {
        self.field_str(F_SENDER)
    }

    pub fn destination(&self) -> Option<&str> {
        self.field_str(F_DESTINATION)
    }

    pub fn reply_serial(&self) -> Option<u32> {
        self.field_u32(F_REPLY_SERIAL)
    }

    pub fn error_name(&self) -> Option<&str> {
        self.field_str(F_ERROR_NAME)
    }

    /// Decode the body using the signature header.
    pub fn decode_body(&self) -> Result<Vec<DbusValue>, DbusError> {
        let signature = self.signature();
        if signature.is_empty() {
            return Ok(Vec::new());
        }
        let types = parse_signature(signature)?;
        let mut reader = Reader {
            data: &self.body,
            pos: 0,
        };
        let mut out = Vec::new();
        for ty in types {
            out.push(read_value(&mut reader, &ty)?);
        }
        Ok(out)
    }
}

/// D-Bus codec, connection or protocol error.
#[derive(Debug, thiserror::Error)]
pub enum DbusError {
    #[error("d-bus io: {0}")]
    Io(#[from] io::Error),
    #[error("d-bus codec: {0}")]
    Codec(String),
    #[error("d-bus protocol: {0}")]
    Protocol(String),
    #[error("d-bus rejected authentication: {0}")]
    Auth(String),
    #[error("d-bus name request failed: {0}")]
    Name(String),
    #[error(transparent)]
    Backend(#[from] BackendError),
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum SigType {
    Byte,
    Bool,
    I32,
    U32,
    U64,
    F64,
    Str,
    ObjectPath,
    Signature,
    Array(Box<SigType>),
    Struct(Vec<SigType>),
    Variant,
}

impl SigType {
    fn alignment(&self) -> usize {
        match self {
            SigType::Byte | SigType::Signature => 1,
            SigType::Bool | SigType::I32 | SigType::U32 | SigType::Str | SigType::ObjectPath => 4,
            SigType::U64 | SigType::F64 => 8,
            SigType::Array(_) => 4,
            SigType::Struct(_) => 8,
            SigType::Variant => 1,
        }
    }
}

fn parse_signature(signature: &str) -> Result<Vec<SigType>, DbusError> {
    let bytes = signature.as_bytes();
    let mut pos = 0;
    let mut types = Vec::new();
    while pos < bytes.len() {
        types.push(parse_type(bytes, &mut pos)?);
    }
    Ok(types)
}

fn parse_type(bytes: &[u8], pos: &mut usize) -> Result<SigType, DbusError> {
    if *pos >= bytes.len() {
        return Err(DbusError::Codec("empty signature".to_string()));
    }
    let ch = bytes[*pos];
    *pos += 1;
    Ok(match ch {
        b'y' => SigType::Byte,
        b'b' => SigType::Bool,
        b'i' => SigType::I32,
        b'u' => SigType::U32,
        b'x' | b't' => SigType::U64,
        b'd' => SigType::F64,
        b's' => SigType::Str,
        b'o' => SigType::ObjectPath,
        b'g' => SigType::Signature,
        b'v' => SigType::Variant,
        b'a' => SigType::Array(Box::new(parse_type(bytes, pos)?)),
        b'(' => {
            let mut fields = Vec::new();
            while *pos < bytes.len() && bytes[*pos] != b')' {
                fields.push(parse_type(bytes, pos)?);
            }
            if *pos >= bytes.len() {
                return Err(DbusError::Codec("unterminated struct".to_string()));
            }
            *pos += 1;
            SigType::Struct(fields)
        }
        b'{' => {
            let key = parse_type(bytes, pos)?;
            let value = parse_type(bytes, pos)?;
            if *pos >= bytes.len() || bytes[*pos] != b'}' {
                return Err(DbusError::Codec("unterminated dict entry".to_string()));
            }
            *pos += 1;
            SigType::Struct(vec![key, value])
        }
        other => {
            return Err(DbusError::Codec(format!(
                "unsupported signature byte {}",
                other as char
            )));
        }
    })
}

struct Reader<'a> {
    data: &'a [u8],
    pos: usize,
}

impl<'a> Reader<'a> {
    fn align(&mut self, align: usize) {
        if align > 1 {
            let rem = self.pos % align;
            if rem != 0 {
                self.pos += align - rem;
            }
        }
    }

    fn read_byte(&mut self) -> Result<u8, DbusError> {
        let byte = *self
            .data
            .get(self.pos)
            .ok_or_else(|| DbusError::Codec("truncated value".to_string()))?;
        self.pos += 1;
        Ok(byte)
    }

    fn read_u32(&mut self) -> Result<u32, DbusError> {
        self.align(4);
        let end = self.pos + 4;
        let slice = self
            .data
            .get(self.pos..end)
            .ok_or_else(|| DbusError::Codec("truncated u32".to_string()))?;
        self.pos = end;
        Ok(u32::from_le_bytes(slice.try_into().unwrap()))
    }

    fn read_u64(&mut self) -> Result<u64, DbusError> {
        self.align(8);
        let end = self.pos + 8;
        let slice = self
            .data
            .get(self.pos..end)
            .ok_or_else(|| DbusError::Codec("truncated u64".to_string()))?;
        self.pos = end;
        Ok(u64::from_le_bytes(slice.try_into().unwrap()))
    }

    fn read_string(&mut self) -> Result<String, DbusError> {
        let len = self.read_u32()? as usize;
        let end = self.pos + len;
        let slice = self
            .data
            .get(self.pos..end)
            .ok_or_else(|| DbusError::Codec("truncated string".to_string()))?;
        self.pos = end;
        let nul = self.read_byte()?;
        if nul != 0 {
            return Err(DbusError::Codec("string has no nul".to_string()));
        }
        String::from_utf8(slice.to_vec()).map_err(|error| DbusError::Codec(error.to_string()))
    }

    fn read_signature(&mut self) -> Result<String, DbusError> {
        let len = self.read_byte()? as usize;
        let end = self.pos + len;
        let slice = self
            .data
            .get(self.pos..end)
            .ok_or_else(|| DbusError::Codec("truncated signature".to_string()))?;
        self.pos = end;
        let nul = self.read_byte()?;
        if nul != 0 {
            return Err(DbusError::Codec("signature has no nul".to_string()));
        }
        String::from_utf8(slice.to_vec()).map_err(|error| DbusError::Codec(error.to_string()))
    }
}

fn read_value(reader: &mut Reader<'_>, ty: &SigType) -> Result<DbusValue, DbusError> {
    match ty {
        SigType::Byte => Ok(DbusValue::Byte(reader.read_byte()?)),
        SigType::Bool => Ok(DbusValue::Bool(reader.read_u32()? != 0)),
        SigType::I32 => Ok(DbusValue::I32(reader.read_u32()? as i32)),
        SigType::U32 => Ok(DbusValue::U32(reader.read_u32()?)),
        SigType::U64 => Ok(DbusValue::U64(reader.read_u64()?)),
        SigType::F64 => Ok(DbusValue::F64(f64::from_bits(reader.read_u64()?))),
        SigType::Str | SigType::ObjectPath => Ok(DbusValue::Str(reader.read_string()?)),
        SigType::Signature => Ok(DbusValue::Str(reader.read_signature()?)),
        SigType::Array(inner) => {
            let len = reader.read_u32()? as usize;
            reader.align(inner.alignment());
            let start = reader.pos;
            let end = start
                .checked_add(len)
                .ok_or_else(|| DbusError::Codec("array length overflow".to_string()))?;
            if end > reader.data.len() {
                return Err(DbusError::Codec("truncated array".to_string()));
            }
            let mut items = Vec::new();
            while reader.pos < end {
                items.push(read_value(reader, inner)?);
            }
            if reader.pos != end {
                return Err(DbusError::Codec("array overran its length".to_string()));
            }
            Ok(DbusValue::Array(items))
        }
        SigType::Struct(fields) => {
            reader.align(8);
            let mut values = Vec::with_capacity(fields.len());
            for field in fields {
                values.push(read_value(reader, field)?);
            }
            Ok(DbusValue::Struct(values))
        }
        SigType::Variant => {
            let signature = reader.read_signature()?;
            let types = parse_signature(&signature)?;
            if types.len() != 1 {
                return Err(DbusError::Codec("variant holds several types".to_string()));
            }
            let value = read_value(reader, &types[0])?;
            Ok(DbusValue::Variant(Box::new(value)))
        }
    }
}

struct Writer {
    buf: Vec<u8>,
    pos: usize,
}

impl Writer {
    fn new(base: usize) -> Self {
        Self {
            buf: vec![0; base],
            pos: base,
        }
    }

    fn align(&mut self, align: usize) {
        if align > 1 && !self.pos.is_multiple_of(align) {
            let pad = align - (self.pos % align);
            self.buf.resize(self.buf.len() + pad, 0);
            self.pos += pad;
        }
    }

    fn write_byte(&mut self, byte: u8) {
        self.buf.push(byte);
        self.pos += 1;
    }

    fn write_u32(&mut self, value: u32) {
        self.align(4);
        self.buf.extend_from_slice(&value.to_le_bytes());
        self.pos += 4;
    }

    fn write_u64(&mut self, value: u64) {
        self.align(8);
        self.buf.extend_from_slice(&value.to_le_bytes());
        self.pos += 8;
    }

    fn write_string(&mut self, value: &str) {
        self.align(4);
        self.write_u32(value.len() as u32);
        self.buf.extend_from_slice(value.as_bytes());
        self.buf.push(0);
        self.pos += value.len() + 1;
    }

    fn write_signature(&mut self, value: &str) {
        self.write_byte(value.len() as u8);
        self.buf.extend_from_slice(value.as_bytes());
        self.buf.push(0);
        self.pos += value.len() + 1;
    }

    fn write_value(&mut self, ty: &SigType, value: &DbusValue) -> Result<(), DbusError> {
        match (ty, value) {
            (SigType::Byte, DbusValue::Byte(byte)) => self.write_byte(*byte),
            (SigType::Bool, DbusValue::Bool(flag)) => self.write_u32(u32::from(*flag)),
            (SigType::I32, DbusValue::I32(number)) => self.write_u32(*number as u32),
            (SigType::U32, DbusValue::U32(number)) => self.write_u32(*number),
            (SigType::U64, DbusValue::U64(number)) => self.write_u64(*number),
            (SigType::F64, DbusValue::F64(number)) => self.write_u64(number.to_bits()),
            (SigType::Str | SigType::ObjectPath, DbusValue::Str(text)) => self.write_string(text),
            (SigType::Signature, DbusValue::Str(text)) => self.write_signature(text),
            (SigType::Array(inner), DbusValue::Array(items)) => {
                self.align(4);
                let len_pos = self.pos;
                self.write_u32(0);
                self.align(inner.alignment());
                let start = self.pos;
                for item in items {
                    self.write_value(inner, item)?;
                }
                let len = (self.pos - start) as u32;
                self.buf[len_pos..len_pos + 4].copy_from_slice(&len.to_le_bytes());
            }
            (SigType::Struct(fields), DbusValue::Struct(values)) => {
                self.align(8);
                if fields.len() != values.len() {
                    return Err(DbusError::Codec("struct field count".to_string()));
                }
                for (field, value) in fields.iter().zip(values) {
                    self.write_value(field, value)?;
                }
            }
            (SigType::Variant, DbusValue::Variant(inner)) => {
                let signature = signature_of(inner)?;
                self.write_signature(&signature);
                let types = parse_signature(&signature)?;
                self.write_value(&types[0], inner)?;
            }
            (SigType::Variant, inner) => {
                let signature = signature_of(inner)?;
                self.write_signature(&signature);
                let types = parse_signature(&signature)?;
                self.write_value(&types[0], inner)?;
            }
            _ => {
                return Err(DbusError::Codec(format!(
                    "value does not match signature {ty:?}"
                )));
            }
        }
        Ok(())
    }
}

fn signature_of(value: &DbusValue) -> Result<String, DbusError> {
    Ok(match value {
        DbusValue::Byte(_) => "y".to_string(),
        DbusValue::Bool(_) => "b".to_string(),
        DbusValue::I32(_) => "i".to_string(),
        DbusValue::U32(_) => "u".to_string(),
        DbusValue::U64(_) => "t".to_string(),
        DbusValue::F64(_) => "d".to_string(),
        DbusValue::Str(_) => "s".to_string(),
        DbusValue::Array(items) => {
            let inner = match items.first() {
                Some(first) => signature_of(first)?,
                None => "v".to_string(),
            };
            format!("a{inner}")
        }
        DbusValue::Struct(fields) => {
            let mut sig = String::from("(");
            for field in fields {
                sig.push_str(&signature_of(field)?);
            }
            sig.push(')');
            sig
        }
        DbusValue::Variant(_) => "v".to_string(),
    })
}

/// Encode a message body from a signature and matching values.
pub fn encode_body(signature: &str, values: &[DbusValue]) -> Result<Vec<u8>, DbusError> {
    let types = parse_signature(signature)?;
    if types.len() != values.len() {
        return Err(DbusError::Codec("body value count".to_string()));
    }
    let mut writer = Writer::new(0);
    for (ty, value) in types.iter().zip(values) {
        writer.write_value(ty, value)?;
    }
    Ok(writer.buf)
}

/// Encode a method call message.
pub fn encode_method_call(
    serial: u32,
    destination: Option<&str>,
    path: &str,
    interface: &str,
    member: &str,
    signature: &str,
    body: &[u8],
) -> Result<Vec<u8>, DbusError> {
    let mut fields = Vec::new();
    fields.push((F_PATH, "o", DbusValue::Str(path.to_string())));
    fields.push((F_INTERFACE, "s", DbusValue::Str(interface.to_string())));
    fields.push((F_MEMBER, "s", DbusValue::Str(member.to_string())));
    if let Some(destination) = destination {
        fields.push((F_DESTINATION, "s", DbusValue::Str(destination.to_string())));
    }
    if !signature.is_empty() {
        fields.push((F_SIGNATURE, "g", DbusValue::Str(signature.to_string())));
    }
    encode_message(DBUS_TYPE_METHOD_CALL, serial, &fields, body)
}

/// Encode a method return message.
pub fn encode_method_return(
    serial: u32,
    reply_serial: u32,
    destination: &str,
    signature: &str,
    body: &[u8],
) -> Result<Vec<u8>, DbusError> {
    let mut fields = vec![(F_REPLY_SERIAL, "u", DbusValue::U32(reply_serial))];
    if !destination.is_empty() {
        fields.push((F_DESTINATION, "s", DbusValue::Str(destination.to_string())));
    }
    if !signature.is_empty() {
        fields.push((F_SIGNATURE, "g", DbusValue::Str(signature.to_string())));
    }
    encode_message(DBUS_TYPE_METHOD_RETURN, serial, &fields, body)
}

/// Encode an error reply message.
pub fn encode_error(
    serial: u32,
    reply_serial: u32,
    destination: &str,
    error_name: &str,
    message: &str,
) -> Result<Vec<u8>, DbusError> {
    let mut fields = vec![
        (F_ERROR_NAME, "s", DbusValue::Str(error_name.to_string())),
        (F_REPLY_SERIAL, "u", DbusValue::U32(reply_serial)),
    ];
    if !destination.is_empty() {
        fields.push((F_DESTINATION, "s", DbusValue::Str(destination.to_string())));
    }
    fields.push((F_SIGNATURE, "g", DbusValue::Str("s".to_string())));
    let body = encode_body("s", &[DbusValue::Str(message.to_string())])?;
    encode_message(DBUS_TYPE_ERROR, serial, &fields, &body)
}

fn encode_message(
    msg_type: u8,
    serial: u32,
    fields: &[(u8, &str, DbusValue)],
    body: &[u8],
) -> Result<Vec<u8>, DbusError> {
    let mut field_writer = Writer::new(16);
    let mut sorted: Vec<&(u8, &str, DbusValue)> = fields.iter().collect();
    sorted.sort_by_key(|(code, _, _)| *code);
    for (code, sig, value) in sorted {
        field_writer.align(8);
        field_writer.write_byte(*code);
        field_writer.write_signature(sig);
        let types = parse_signature(sig)?;
        field_writer.write_value(&types[0], value)?;
    }
    let fields_len = (field_writer.pos - 16) as u32;
    let mut header = vec![b'l', msg_type, 0, 1];
    header.extend_from_slice(&(body.len() as u32).to_le_bytes());
    header.extend_from_slice(&serial.to_le_bytes());
    header.extend_from_slice(&fields_len.to_le_bytes());
    header.extend_from_slice(&field_writer.buf[16..]);
    while header.len() % 8 != 0 {
        header.push(0);
    }
    header.extend_from_slice(body);
    Ok(header)
}

fn parse_message(data: &[u8]) -> Result<Option<(Message, usize)>, DbusError> {
    if data.len() < 16 {
        return Ok(None);
    }
    if data[0] != b'l' {
        return Err(DbusError::Protocol(
            "only little-endian messages".to_string(),
        ));
    }
    let msg_type = data[1];
    let body_len = u32::from_le_bytes(data[4..8].try_into().unwrap()) as usize;
    let serial = u32::from_le_bytes(data[8..12].try_into().unwrap());
    let fields_len = u32::from_le_bytes(data[12..16].try_into().unwrap()) as usize;
    let body_start = 16 + fields_len;
    let aligned_body_start = body_start.div_ceil(8) * 8;
    let total = aligned_body_start + body_len;
    if data.len() < total {
        return Ok(None);
    }
    let mut reader = Reader {
        data: &data[..16 + fields_len],
        pos: 16,
    };
    let mut fields = BTreeMap::new();
    let end = 16 + fields_len;
    while reader.pos < end {
        reader.align(8);
        let code = reader.read_byte()?;
        let signature = reader.read_signature()?;
        let types = parse_signature(&signature)?;
        if types.len() != 1 {
            return Err(DbusError::Codec("header variant signature".to_string()));
        }
        let value = read_value(&mut reader, &types[0])?;
        fields.insert(code, value);
    }
    let body = data[aligned_body_start..total].to_vec();
    Ok(Some((
        Message {
            msg_type,
            serial,
            fields,
            body,
        },
        total,
    )))
}

fn parse_address(address: &str) -> Result<String, DbusError> {
    for entry in address.split(';') {
        let entry = entry.trim();
        if let Some(rest) = entry.strip_prefix("unix:") {
            for pair in rest.split(',') {
                if let Some(path) = pair.strip_prefix("path=") {
                    return Ok(percent_decode_path(path));
                }
            }
        }
    }
    Err(DbusError::Protocol(format!(
        "unsupported bus address: {address}"
    )))
}

fn percent_decode_path(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let Ok(byte) = u8::from_str_radix(&text[i + 1..i + 3], 16)
        {
            out.push(byte);
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn current_uid() -> String {
    if let Ok(text) = std::fs::read_to_string("/proc/self/status") {
        for line in text.lines() {
            if let Some(rest) = line.strip_prefix("Uid:")
                && let Some(uid) = rest.split_whitespace().next()
            {
                return uid.to_string();
            }
        }
    }
    "0".to_string()
}

fn hex_encode(text: &str) -> String {
    let mut out = String::new();
    for byte in text.as_bytes() {
        out.push_str(&format!("{byte:02x}"));
    }
    out
}

/// Authenticated connection to a message bus.
pub struct DbusConnection {
    stream: UnixStream,
    buf: Vec<u8>,
    next_serial: u32,
    pub unique_name: String,
}

impl DbusConnection {
    /// Connect, authenticate and send Hello.
    pub fn connect(address: &str) -> Result<Self, DbusError> {
        let path = parse_address(address)?;
        let stream = UnixStream::connect(path)?;
        let mut conn = Self {
            stream,
            buf: Vec::new(),
            next_serial: 1,
            unique_name: String::new(),
        };
        conn.authenticate()?;
        conn.buf.clear();
        let hello = encode_method_call(
            1,
            Some("org.freedesktop.DBus"),
            "/org/freedesktop/DBus",
            "org.freedesktop.DBus",
            "Hello",
            "",
            &[],
        )?;
        conn.stream.write_all(&hello)?;
        conn.next_serial = 2;
        let reply = conn.read_reply(1, Duration::from_secs(5))?;
        let body = reply.decode_body()?;
        conn.unique_name = match body.first() {
            Some(DbusValue::Str(name)) => name.clone(),
            _ => return Err(DbusError::Protocol("Hello reply has no name".to_string())),
        };
        Ok(conn)
    }

    fn authenticate(&mut self) -> Result<(), DbusError> {
        let uid = hex_encode(&current_uid());
        self.stream
            .write_all(format!("\0AUTH EXTERNAL {uid}\r\n").as_bytes())?;
        let line = self.read_auth_line()?;
        if !line.starts_with("OK ") {
            return Err(DbusError::Auth(line));
        }
        self.stream.write_all(b"BEGIN\r\n")?;
        Ok(())
    }

    fn read_auth_line(&mut self) -> Result<String, DbusError> {
        let mut line = Vec::new();
        let mut byte = [0u8; 1];
        for _ in 0..256 {
            let read = self.stream.read(&mut byte)?;
            if read == 0 {
                return Err(DbusError::Auth("bus closed during auth".to_string()));
            }
            line.push(byte[0]);
            if line.ends_with(b"\r\n") {
                line.truncate(line.len() - 2);
                return Ok(String::from_utf8_lossy(&line).into_owned());
            }
        }
        Err(DbusError::Auth("auth line too long".to_string()))
    }

    pub fn allocate_serial(&mut self) -> u32 {
        let serial = self.next_serial;
        self.next_serial = self.next_serial.wrapping_add(1).max(1);
        serial
    }

    pub fn send_raw(&mut self, bytes: &[u8]) -> Result<(), DbusError> {
        self.stream.write_all(bytes)?;
        self.stream.flush()?;
        Ok(())
    }

    /// Send a method call and return its serial.
    pub fn send_method_call(
        &mut self,
        destination: &str,
        path: &str,
        interface: &str,
        member: &str,
        signature: &str,
        body: &[u8],
    ) -> Result<u32, DbusError> {
        let serial = self.allocate_serial();
        let bytes = encode_method_call(
            serial,
            Some(destination),
            path,
            interface,
            member,
            signature,
            body,
        )?;
        self.send_raw(&bytes)?;
        Ok(serial)
    }

    pub fn send_method_return(
        &mut self,
        call: &Message,
        signature: &str,
        body: &[u8],
    ) -> Result<(), DbusError> {
        let serial = self.allocate_serial();
        let destination = call.sender().unwrap_or("");
        let bytes = encode_method_return(serial, call.serial, destination, signature, body)?;
        self.send_raw(&bytes)
    }

    pub fn send_error(
        &mut self,
        call: &Message,
        error_name: &str,
        message: &str,
    ) -> Result<(), DbusError> {
        let serial = self.allocate_serial();
        let destination = call.sender().unwrap_or("");
        let bytes = encode_error(serial, call.serial, destination, error_name, message)?;
        self.send_raw(&bytes)
    }

    /// Request a well-known bus name and return the broker reply code.
    pub fn request_name(&mut self, name: &str) -> Result<u32, DbusError> {
        let body = encode_body("su", &[DbusValue::Str(name.to_string()), DbusValue::U32(0)])?;
        let serial = self.send_method_call(
            "org.freedesktop.DBus",
            "/org/freedesktop/DBus",
            "org.freedesktop.DBus",
            "RequestName",
            "su",
            &body,
        )?;
        let reply = self.read_reply(serial, Duration::from_secs(5))?;
        let body = reply.decode_body()?;
        match body.first() {
            Some(DbusValue::U32(code)) => Ok(*code),
            _ => Err(DbusError::Name("RequestName reply has no code".to_string())),
        }
    }

    /// Read the next complete message, waiting up to `timeout`.
    pub fn read_message(
        &mut self,
        timeout: Option<Duration>,
    ) -> Result<Option<Message>, DbusError> {
        loop {
            if let Some((message, consumed)) = parse_message(&self.buf)? {
                self.buf.drain(..consumed);
                return Ok(Some(message));
            }
            self.stream.set_read_timeout(timeout)?;
            let mut chunk = [0u8; 4096];
            match self.stream.read(&mut chunk) {
                Ok(0) => return Err(DbusError::Io(io::Error::from(io::ErrorKind::UnexpectedEof))),
                Ok(read) => self.buf.extend_from_slice(&chunk[..read]),
                Err(error)
                    if matches!(
                        error.kind(),
                        io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
                    ) =>
                {
                    return Ok(None);
                }
                Err(error) => return Err(DbusError::Io(error)),
            }
        }
    }

    fn read_reply(&mut self, reply_to: u32, timeout: Duration) -> Result<Message, DbusError> {
        let deadline = Instant::now() + timeout;
        loop {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Err(DbusError::Protocol(
                    "timed out waiting for reply".to_string(),
                ));
            }
            let Some(message) = self.read_message(Some(remaining))? else {
                continue;
            };
            if message.msg_type == DBUS_TYPE_METHOD_RETURN
                && message.reply_serial() == Some(reply_to)
            {
                return Ok(message);
            }
            if message.msg_type == DBUS_TYPE_ERROR && message.reply_serial() == Some(reply_to) {
                let detail = message
                    .decode_body()
                    .ok()
                    .and_then(|body| body.first().and_then(DbusValue::as_str).map(str::to_string))
                    .unwrap_or_default();
                return Err(DbusError::Protocol(format!(
                    "{}: {detail}",
                    message.error_name().unwrap_or("error")
                )));
            }
        }
    }
}

/// Introspection XML for the FileChooser object.
pub const FILE_CHOOSER_XML: &str = r#"<node>
  <interface name="org.freedesktop.impl.portal.FileChooser">
    <method name="OpenFile">
      <arg type="o" name="handle" direction="in"/>
      <arg type="s" name="app_id" direction="in"/>
      <arg type="s" name="parent_window" direction="in"/>
      <arg type="s" name="title" direction="in"/>
      <arg type="a{sv}" name="options" direction="in"/>
      <arg type="u" name="response" direction="out"/>
      <arg type="a{sv}" name="results" direction="out"/>
    </method>
    <method name="SaveFile">
      <arg type="o" name="handle" direction="in"/>
      <arg type="s" name="app_id" direction="in"/>
      <arg type="s" name="parent_window" direction="in"/>
      <arg type="s" name="title" direction="in"/>
      <arg type="a{sv}" name="options" direction="in"/>
      <arg type="u" name="response" direction="out"/>
      <arg type="a{sv}" name="results" direction="out"/>
    </method>
    <method name="SaveFiles">
      <arg type="o" name="handle" direction="in"/>
      <arg type="s" name="app_id" direction="in"/>
      <arg type="s" name="parent_window" direction="in"/>
      <arg type="s" name="title" direction="in"/>
      <arg type="a{sv}" name="options" direction="in"/>
      <arg type="u" name="response" direction="out"/>
      <arg type="a{sv}" name="results" direction="out"/>
    </method>
  </interface>
  <interface name="org.freedesktop.impl.portal.Request">
    <method name="Close"/>
  </interface>
</node>
"#;

/// Encode a FileChooser reply body `(u response, a{sv} results)`.
pub fn encode_portal_results(code: u32, uris: Option<&[String]>) -> Result<Vec<u8>, DbusError> {
    let mut writer = Writer::new(0);
    writer.write_u32(code);
    writer.align(4);
    let len_pos = writer.pos;
    writer.write_u32(0);
    writer.align(8);
    let start = writer.pos;
    if let Some(list) = uris {
        let items: Vec<DbusValue> = list.iter().map(|uri| DbusValue::Str(uri.clone())).collect();
        // Write the variant payload with an explicit `as` signature so an
        // empty URI list still encodes the right type.
        writer.align(8);
        writer.write_string("uris");
        writer.write_signature("as");
        writer.write_value(
            &SigType::Array(Box::new(SigType::Str)),
            &DbusValue::Array(items),
        )?;
    }
    let len = (writer.pos - start) as u32;
    writer.buf[len_pos..len_pos + 4].copy_from_slice(&len.to_le_bytes());
    Ok(writer.buf)
}

/// Decoded FileChooser reply used by tests and clients.
pub fn decode_portal_reply(message: &Message) -> Result<(u32, Vec<String>), DbusError> {
    let body = message.decode_body()?;
    let Some(DbusValue::U32(code)) = body.first() else {
        return Err(DbusError::Codec("reply has no response code".to_string()));
    };
    let mut uris = Vec::new();
    if let Some(results) = body.get(1) {
        let map = dict_from_value(results)?;
        if let Some(value) = map.get("uris")
            && let Some(items) = value.as_array()
        {
            for item in items {
                if let Some(text) = item.as_str() {
                    uris.push(text.to_string());
                }
            }
        }
    }
    Ok((*code, uris))
}

/// Session-bus backend server.
pub struct PortalDbus {
    conn: DbusConnection,
    pub backend: PortalBackend,
    pub bus_name: String,
}

impl PortalDbus {
    /// Connect to the bus at `address` and claim `backend.names.portal_backend_bus`.
    pub fn connect(address: &str, backend: PortalBackend) -> Result<Self, DbusError> {
        let mut conn = DbusConnection::connect(address)?;
        let bus_name = backend.names().portal_backend_bus.clone();
        let code = conn.request_name(&bus_name)?;
        if !matches!(code, 1 | 4) {
            return Err(DbusError::Name(format!(
                "RequestName {bus_name} returned {code}"
            )));
        }
        Ok(Self {
            conn,
            backend,
            bus_name,
        })
    }

    /// Access the connection for clients in tests.
    pub fn connection_mut(&mut self) -> &mut DbusConnection {
        &mut self.conn
    }

    /// Send every queued request reply on the bus.
    pub fn flush(&mut self) -> Result<(), DbusError> {
        for reply in self.backend.take_replies() {
            let body = encode_portal_results(reply.code, reply.uris.as_deref())?;
            let serial = self.conn.allocate_serial();
            let bytes = encode_method_return(
                serial,
                reply.reply_serial,
                &reply.destination,
                "ua{sv}",
                &body,
            )?;
            self.conn.send_raw(&bytes)?;
        }
        Ok(())
    }

    /// Handle at most one incoming message. Returns false when none arrived.
    pub fn poll_once(&mut self, timeout: Option<Duration>) -> Result<bool, DbusError> {
        let Some(message) = self.conn.read_message(timeout)? else {
            self.flush()?;
            return Ok(false);
        };
        if message.msg_type != DBUS_TYPE_METHOD_CALL {
            self.flush()?;
            return Ok(true);
        }
        self.dispatch(&message)?;
        self.flush()?;
        Ok(true)
    }

    fn dispatch(&mut self, message: &Message) -> Result<(), DbusError> {
        let member = message.member().unwrap_or("");
        let interface = message.interface().unwrap_or("");
        let path = message.path().unwrap_or("");
        if interface == "org.freedesktop.DBus.Introspectable" && member == "Introspect" {
            let body = encode_body("s", &[DbusValue::Str(FILE_CHOOSER_XML.to_string())])?;
            self.conn.send_method_return(message, "s", &body)?;
            return Ok(());
        }
        if interface == "org.freedesktop.DBus.Peer" && member == "Ping" {
            self.conn.send_method_return(message, "", &[])?;
            return Ok(());
        }
        if member == "Close" {
            let _ = self.backend.close_handle(path);
            self.conn.send_method_return(message, "", &[])?;
            return Ok(());
        }
        if path == self.backend.names().portal_object_path
            && matches!(member, "OpenFile" | "SaveFile" | "SaveFiles")
        {
            let body = message.decode_body()?;
            if body.len() != 5 {
                self.conn
                    .send_error(message, ERROR_FAILED, "invalid argument count")?;
                return Ok(());
            }
            let handle = body[0].as_str().unwrap_or("").to_string();
            let app_id = body[1].as_str().unwrap_or("").to_string();
            let parent = body[2].as_str().unwrap_or("").to_string();
            let title = body[3].as_str().unwrap_or("").to_string();
            let options = dict_from_value(&body[4])?;
            let mode = match member {
                "OpenFile" => crate::chooser::ChooserMode::OpenFile,
                "SaveFile" => crate::chooser::ChooserMode::SaveFile,
                _ => crate::chooser::ChooserMode::SaveFiles,
            };
            let sender = message.sender().unwrap_or("").to_string();
            self.backend
                .start_request(
                    mode,
                    handle,
                    app_id,
                    parent,
                    title,
                    &options,
                    sender,
                    message.serial,
                )
                .map_err(DbusError::Backend)?;
            return Ok(());
        }
        self.conn.send_error(
            message,
            ERROR_UNKNOWN_METHOD,
            &format!("Unknown method {member}"),
        )?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::field_reassign_with_default)]
    use super::*;
    use crate::request::PortalBackend;
    use std::process::{Child, Command, Stdio};
    use std::sync::mpsc;
    use tinshell_paths::{MapEnv, Paths};
    use tinshell_services::ServiceNames;

    struct BusGuard {
        child: Child,
        dir: std::path::PathBuf,
        address: String,
        _keep_open: mpsc::Sender<()>,
    }

    impl BusGuard {
        fn start(name: &str) -> Self {
            let base = std::path::PathBuf::from("/tmp/kate-scratch");
            let _ = std::fs::create_dir_all(&base);
            let dir = base.join(format!("portal-bus-{}-{name}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            let sock = dir.join("bus.sock");
            let address = format!("unix:path={}", sock.display());
            let mut child = Command::new("dbus-daemon")
                .args([
                    "--session",
                    "--nofork",
                    "--print-address=1",
                    "--nopidfile",
                    &format!("--address={address}"),
                ])
                .stdout(Stdio::piped())
                .stderr(Stdio::null())
                .spawn()
                .expect("private dbus-daemon starts");
            let stdout = child.stdout.take().unwrap();
            let (sender, receiver) = mpsc::channel();
            let (keep_open, keep_rx) = mpsc::channel::<()>();
            std::thread::spawn(move || {
                use std::io::{BufRead, BufReader};
                let mut reader = BufReader::new(stdout);
                let mut line = String::new();
                let _ = reader.read_line(&mut line);
                let _ = sender.send(line.trim().to_string());
                let _ = keep_rx.recv();
            });
            let printed = receiver
                .recv_timeout(Duration::from_secs(5))
                .unwrap_or_default();
            let address = if printed.starts_with("unix:path=") {
                printed
            } else {
                let _ = child.kill();
                panic!("dbus-daemon printed no address");
            };
            Self {
                child,
                dir,
                address,
                _keep_open: keep_open,
            }
        }
    }

    impl Drop for BusGuard {
        fn drop(&mut self) {
            let _ = self.child.kill();
            let _ = self.child.wait();
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    fn backend_for(dir: &std::path::Path) -> PortalBackend {
        let home = dir.join("home");
        std::fs::create_dir_all(&home).unwrap();
        let paths = Paths::resolve(
            &MapEnv::new()
                .with("HOME", home.to_string_lossy())
                .with("XDG_CONFIG_HOME", dir.join("config").to_string_lossy())
                .with("XDG_STATE_HOME", dir.join("state").to_string_lossy())
                .with("XDG_DATA_HOME", dir.join("data").to_string_lossy())
                .with("XDG_CACHE_HOME", dir.join("cache").to_string_lossy())
                .with("XDG_RUNTIME_DIR", dir.join("runtime").to_string_lossy())
                .with("TINSHELL_DEV", "1")
                .with("TINSHELL_VAR_DIR", dir.join("var").to_string_lossy())
                .with("TINSHELL_RUN_DIR", dir.join("run").to_string_lossy())
                .with(
                    "TINSHELL_GREETER_DIR",
                    dir.join("greeter").to_string_lossy(),
                )
                .with("TINSHELL_SPLASH_DIR", dir.join("splash").to_string_lossy())
                .with(
                    "TINSHELL_CRASH_LOG",
                    dir.join("crash.log").to_string_lossy(),
                ),
        )
        .unwrap();
        PortalBackend::new(ServiceNames::development("portal"), paths)
    }

    fn open_file_body(handle: &str, folder: &str, title: &str) -> Vec<u8> {
        let folder_bytes = DbusValue::Array(
            folder
                .bytes()
                .chain(std::iter::once(0))
                .map(DbusValue::Byte)
                .collect(),
        );
        let options = DbusValue::Array(vec![DbusValue::Struct(vec![
            DbusValue::Str("current_folder".to_string()),
            DbusValue::Variant(Box::new(folder_bytes)),
        ])]);
        encode_body(
            "osssa{sv}",
            &[
                DbusValue::Str(handle.to_string()),
                DbusValue::Str("app".to_string()),
                DbusValue::Str(String::new()),
                DbusValue::Str(title.to_string()),
                options,
            ],
        )
        .unwrap()
    }

    fn collect_replies(
        conn: &mut DbusConnection,
        serials: &[u32],
        timeout: Duration,
    ) -> Vec<Message> {
        let deadline = Instant::now() + timeout;
        let mut out = Vec::new();
        while out.len() < serials.len() && Instant::now() < deadline {
            let remaining = deadline.saturating_duration_since(Instant::now());
            let slice = remaining.min(Duration::from_millis(50));
            if let Some(message) = conn.read_message(Some(slice)).unwrap()
                && let Some(reply) = message.reply_serial()
                && serials.contains(&reply)
            {
                out.push(message);
            }
        }
        out
    }

    #[test]
    fn private_bus_serves_open_close_accept_and_unknown_method() {
        let bus = BusGuard::start("flow");
        let dir = bus.dir.join("env");
        let backend = backend_for(&dir);
        let home = backend.paths().home.to_string_lossy().into_owned();
        std::fs::write(backend.paths().home.join("pick.txt"), b"x").unwrap();
        let bus_name = backend.names().portal_backend_bus.clone();
        let object_path = backend.names().portal_object_path.clone();
        let request_iface = backend.names().portal_request_interface.clone();
        let mut server = PortalDbus::connect(&bus.address, backend).unwrap();
        assert_eq!(server.bus_name, bus_name);
        let mut client = DbusConnection::connect(&bus.address).unwrap();
        assert!(client.unique_name.starts_with(':'));

        // OpenFile is deferred: the bus call produces no immediate reply. A
        // prior RequestName/Introspect check confirms the name is live.
        let introspect = client
            .send_method_call(
                &bus_name,
                &object_path,
                "org.freedesktop.DBus.Introspectable",
                "Introspect",
                "",
                &[],
            )
            .unwrap();
        let deadline = Instant::now() + Duration::from_secs(3);
        let mut replies = Vec::new();
        while replies.is_empty() && Instant::now() < deadline {
            let _ = server.poll_once(Some(Duration::from_millis(50))).unwrap();
            replies = collect_replies(&mut client, &[introspect], Duration::from_millis(60));
        }
        assert_eq!(replies.len(), 1);
        let xml = replies[0].decode_body().unwrap();
        let xml = xml.first().and_then(DbusValue::as_str).unwrap_or("");
        assert!(xml.contains("org.freedesktop.impl.portal.FileChooser"));
        assert!(xml.contains("org.freedesktop.impl.portal.Request"));

        let handle = "/org/freedesktop/portal/desktop/request/1_2/token_a";
        let body = open_file_body(handle, &home, "Pick a file");
        let open_serial = client
            .send_method_call(
                &bus_name,
                &object_path,
                "org.freedesktop.impl.portal.FileChooser",
                "OpenFile",
                "osssa{sv}",
                &body,
            )
            .unwrap();
        let deadline = Instant::now() + Duration::from_secs(3);
        while server.backend.active_handles().is_empty() && Instant::now() < deadline {
            let _ = server.poll_once(Some(Duration::from_millis(50))).unwrap();
        }
        assert_eq!(server.backend.active_handles(), vec![handle.to_string()]);
        assert!(
            collect_replies(&mut client, &[open_serial], Duration::from_millis(120)).is_empty()
        );

        // Close() answers the Close call and cancels the chooser with code 1.
        let close_serial = client
            .send_method_call(&bus_name, handle, &request_iface, "Close", "", &[])
            .unwrap();
        let mut closed = Vec::new();
        let deadline = Instant::now() + Duration::from_secs(3);
        while closed.len() < 2 && Instant::now() < deadline {
            let _ = server.poll_once(Some(Duration::from_millis(50))).unwrap();
            for message in collect_replies(
                &mut client,
                &[close_serial, open_serial],
                Duration::from_millis(60),
            ) {
                closed.push(message);
            }
        }
        assert_eq!(closed.len(), 2);
        assert!(server.backend.active_handles().is_empty());
        let portal_reply = closed
            .iter()
            .find(|message| message.reply_serial() == Some(open_serial))
            .unwrap();
        let (code, uris) = decode_portal_reply(portal_reply).unwrap();
        assert_eq!(code, 1);
        assert!(uris.is_empty());
        let close_reply = closed
            .iter()
            .find(|message| message.reply_serial() == Some(close_serial))
            .unwrap();
        assert_eq!(close_reply.msg_type, DBUS_TYPE_METHOD_RETURN);
        assert_eq!(close_reply.signature(), "");

        // A fresh request accepts the selected file and returns its URI.
        let handle2 = "/org/freedesktop/portal/desktop/request/1_2/token_b";
        let body = open_file_body(handle2, &home, "Pick");
        let open2 = client
            .send_method_call(
                &bus_name,
                &object_path,
                "org.freedesktop.impl.portal.FileChooser",
                "OpenFile",
                "osssa{sv}",
                &body,
            )
            .unwrap();
        let deadline = Instant::now() + Duration::from_secs(3);
        while server.backend.active_handles().is_empty() && Instant::now() < deadline {
            let _ = server.poll_once(Some(Duration::from_millis(50))).unwrap();
        }
        {
            let window = server.backend.window_mut(handle2).unwrap();
            let index = window
                .visible_entries()
                .iter()
                .position(|entry| entry.name == "pick.txt")
                .unwrap();
            window.select_row(index, false, false);
        }
        server.backend.accept(handle2);
        server.flush().unwrap();
        let mut accepted = Vec::new();
        let deadline = Instant::now() + Duration::from_secs(3);
        while accepted.is_empty() && Instant::now() < deadline {
            accepted.extend(collect_replies(
                &mut client,
                &[open2],
                Duration::from_millis(60),
            ));
        }
        assert_eq!(accepted.len(), 1);
        let (code, uris) = decode_portal_reply(&accepted[0]).unwrap();
        assert_eq!(code, 0);
        assert_eq!(uris.len(), 1);
        assert!(uris[0].ends_with("/pick.txt"));

        // Unknown method answers a D-Bus error.
        let bogus = client
            .send_method_call(
                &bus_name,
                &object_path,
                "org.freedesktop.impl.portal.FileChooser",
                "Bogus",
                "",
                &[],
            )
            .unwrap();
        let deadline = Instant::now() + Duration::from_secs(3);
        let mut errors = Vec::new();
        while errors.is_empty() && Instant::now() < deadline {
            let _ = server.poll_once(Some(Duration::from_millis(50))).unwrap();
            errors = collect_replies(&mut client, &[bogus], Duration::from_millis(60));
        }
        assert_eq!(errors.len(), 1);
        assert_eq!(errors[0].msg_type, DBUS_TYPE_ERROR);
        assert_eq!(errors[0].error_name(), Some(ERROR_UNKNOWN_METHOD));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn message_codec_round_trips_header_and_body() {
        let body = encode_portal_results(0, Some(&["file:///tmp/a".to_string()])).unwrap();
        let bytes = encode_method_return(7, 3, ":1.42", "ua{sv}", &body).unwrap();
        let (message, consumed) = parse_message(&bytes).unwrap().unwrap();
        assert_eq!(consumed, bytes.len());
        assert_eq!(message.msg_type, DBUS_TYPE_METHOD_RETURN);
        assert_eq!(message.serial, 7);
        assert_eq!(message.reply_serial(), Some(3));
        assert_eq!(message.signature(), "ua{sv}");
        let (code, uris) = decode_portal_reply(&message).unwrap();
        assert_eq!(code, 0);
        assert_eq!(uris, vec!["file:///tmp/a".to_string()]);
        let empty = encode_portal_results(1, None).unwrap();
        let bytes = encode_method_return(8, 4, ":1.42", "ua{sv}", &empty).unwrap();
        let (message, _) = parse_message(&bytes).unwrap().unwrap();
        assert_eq!(decode_portal_reply(&message).unwrap(), (1, Vec::new()));
    }

    #[test]
    fn method_call_arguments_decode_variants() {
        let options = DbusValue::Array(vec![
            DbusValue::Struct(vec![
                DbusValue::Str("directory".to_string()),
                DbusValue::Variant(Box::new(DbusValue::Bool(true))),
            ]),
            DbusValue::Struct(vec![
                DbusValue::Str("current_name".to_string()),
                DbusValue::Variant(Box::new(DbusValue::Str("notes.txt".to_string()))),
            ]),
        ]);
        let body = encode_body(
            "osssa{sv}",
            &[
                DbusValue::Str("/org/freedesktop/portal/desktop/request/s/a".into()),
                DbusValue::Str("app".into()),
                DbusValue::Str("".into()),
                DbusValue::Str("Pick".into()),
                options,
            ],
        )
        .unwrap();
        let bytes = encode_method_call(
            1,
            Some("org.freedesktop.impl.portal.desktop.tinshell-portal"),
            "/org/freedesktop/portal/desktop",
            "org.freedesktop.impl.portal.FileChooser",
            "OpenFile",
            "osssa{sv}",
            &body,
        )
        .unwrap();
        let (message, _) = parse_message(&bytes).unwrap().unwrap();
        let values = message.decode_body().unwrap();
        assert_eq!(values.len(), 5);
        let map = dict_from_value(&values[4]).unwrap();
        assert_eq!(
            map.get("directory").and_then(DbusValue::as_bool),
            Some(true)
        );
        assert_eq!(
            map.get("current_name").and_then(DbusValue::as_str),
            Some("notes.txt")
        );
    }
}
