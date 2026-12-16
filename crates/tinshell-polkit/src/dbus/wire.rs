//! Minimal D-Bus type and message wire format.

use std::collections::BTreeMap;
use std::io::{self, Read, Write};

use thiserror::Error;

/// Largest accepted message, matching the D-Bus protocol ceiling.
pub const MAX_MESSAGE_BYTES: usize = 128 * 1024 * 1024;

pub const MSG_METHOD_CALL: u8 = 1;
pub const MSG_METHOD_RETURN: u8 = 2;
pub const MSG_ERROR: u8 = 3;
pub const MSG_SIGNAL: u8 = 4;

pub const HEADER_PATH: u8 = 1;
pub const HEADER_INTERFACE: u8 = 2;
pub const HEADER_MEMBER: u8 = 3;
pub const HEADER_ERROR_NAME: u8 = 4;
pub const HEADER_REPLY_SERIAL: u8 = 5;
pub const HEADER_DESTINATION: u8 = 6;
pub const HEADER_SENDER: u8 = 7;
pub const HEADER_SIGNATURE: u8 = 8;
pub const HEADER_UNIX_FDS: u8 = 9;

/// Wire codec errors.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum WireError {
    #[error("message is too short")]
    TooShort,
    #[error("unsupported byte order byte {0}")]
    ByteOrder(u8),
    #[error("unsupported protocol version {0}")]
    Version(u8),
    #[error("zero message serial")]
    ZeroSerial,
    #[error("message size {0} exceeds limit")]
    TooLarge(usize),
    #[error("unexpected end of message")]
    Truncated,
    #[error("invalid type signature {0:?}: {1}")]
    Signature(String, String),
    #[error("body signature mismatch: expected {expected} values, found {found}")]
    BodyLength { expected: usize, found: usize },
    #[error("value for {expected} has signature {found}")]
    TypeMismatch { expected: String, found: String },
    #[error("missing required header field {0}")]
    MissingHeader(u8),
    #[error("header field {0} has the wrong value type")]
    HeaderType(u8),
    #[error("invalid utf-8 in string")]
    Utf8,
    #[error("missing string terminator")]
    MissingTerminator,
    #[error("array length {len} overruns message")]
    ArrayOverrun { len: usize },
    #[error("trailing bytes in body section")]
    TrailingBytes,
    #[error("value exceeds available bytes")]
    ValueTruncated,
}

/// D-Bus complete type.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Type {
    Byte,
    Boolean,
    Int16,
    Uint16,
    Int32,
    Uint32,
    Int64,
    Uint64,
    Double,
    UnixFd,
    String,
    ObjectPath,
    Signature,
    Variant,
    Array(Box<Type>),
    Struct(Vec<Type>),
    DictEntry(Box<Type>, Box<Type>),
}

impl Type {
    pub fn align(&self) -> usize {
        match self {
            Type::Byte | Type::Signature | Type::Variant => 1,
            Type::Int16 | Type::Uint16 => 2,
            Type::Boolean
            | Type::Int32
            | Type::Uint32
            | Type::String
            | Type::ObjectPath
            | Type::UnixFd
            | Type::Array(_) => 4,
            Type::Int64 | Type::Uint64 | Type::Double | Type::Struct(_) | Type::DictEntry(_, _) => {
                8
            }
        }
    }

    pub fn signature(&self) -> String {
        match self {
            Type::Byte => "y".to_string(),
            Type::Boolean => "b".to_string(),
            Type::Int16 => "n".to_string(),
            Type::Uint16 => "q".to_string(),
            Type::Int32 => "i".to_string(),
            Type::Uint32 => "u".to_string(),
            Type::Int64 => "x".to_string(),
            Type::Uint64 => "t".to_string(),
            Type::Double => "d".to_string(),
            Type::UnixFd => "h".to_string(),
            Type::String => "s".to_string(),
            Type::ObjectPath => "o".to_string(),
            Type::Signature => "g".to_string(),
            Type::Variant => "v".to_string(),
            Type::Array(inner) => match inner.as_ref() {
                Type::DictEntry(key, value) => {
                    format!("a{{{}{}}}", key.signature(), value.signature())
                }
                other => format!("a{}", other.signature()),
            },
            Type::Struct(fields) => {
                let mut out = String::from("(");
                for field in fields {
                    out.push_str(&field.signature());
                }
                out.push(')');
                out
            }
            Type::DictEntry(key, value) => {
                format!("{{{}{}}}", key.signature(), value.signature())
            }
        }
    }

    fn is_basic(&self) -> bool {
        matches!(
            self,
            Type::Byte
                | Type::Boolean
                | Type::Int16
                | Type::Uint16
                | Type::Int32
                | Type::Uint32
                | Type::Int64
                | Type::Uint64
                | Type::Double
                | Type::UnixFd
                | Type::String
                | Type::ObjectPath
                | Type::Signature
        )
    }
}

/// D-Bus marshalled value.
#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    Byte(u8),
    Boolean(bool),
    Int16(i16),
    Uint16(u16),
    Int32(i32),
    Uint32(u32),
    Int64(i64),
    Uint64(u64),
    Double(f64),
    UnixFd(u32),
    String(String),
    ObjectPath(String),
    Signature(String),
    Variant(Box<Value>),
    Array {
        element_sig: String,
        items: Vec<Value>,
    },
    Dict {
        key_sig: String,
        value_sig: String,
        entries: Vec<(Value, Value)>,
    },
    Struct(Vec<Value>),
}

impl Value {
    /// D-Bus signature of this value.
    pub fn signature(&self) -> String {
        match self {
            Value::Byte(_) => "y".to_string(),
            Value::Boolean(_) => "b".to_string(),
            Value::Int16(_) => "n".to_string(),
            Value::Uint16(_) => "q".to_string(),
            Value::Int32(_) => "i".to_string(),
            Value::Uint32(_) => "u".to_string(),
            Value::Int64(_) => "x".to_string(),
            Value::Uint64(_) => "t".to_string(),
            Value::Double(_) => "d".to_string(),
            Value::UnixFd(_) => "h".to_string(),
            Value::String(_) => "s".to_string(),
            Value::ObjectPath(_) => "o".to_string(),
            Value::Signature(_) => "g".to_string(),
            Value::Variant(_) => "v".to_string(),
            Value::Array { element_sig, .. } => format!("a{element_sig}"),
            Value::Dict {
                key_sig, value_sig, ..
            } => format!("a{{{key_sig}{value_sig}}}"),
            Value::Struct(fields) => {
                let mut out = String::from("(");
                for field in fields {
                    out.push_str(&field.signature());
                }
                out.push(')');
                out
            }
        }
    }

    /// Unwrap nested variant layers.
    pub fn deep_unwrap(&self) -> &Value {
        let mut current = self;
        while let Value::Variant(inner) = current {
            current = inner;
        }
        current
    }
}

/// Parse a D-Bus signature into complete types.
pub fn parse_signature(signature: &str) -> Result<Vec<Type>, WireError> {
    let bytes = signature.as_bytes();
    let mut pos = 0;
    let mut types = Vec::new();
    while pos < bytes.len() {
        types.push(parse_one(signature, bytes, &mut pos, 0)?);
    }
    Ok(types)
}

fn parse_one(
    signature: &str,
    bytes: &[u8],
    pos: &mut usize,
    depth: usize,
) -> Result<Type, WireError> {
    if depth > 32 {
        return Err(WireError::Signature(
            signature.to_string(),
            "nesting too deep".to_string(),
        ));
    }
    let Some(byte) = bytes.get(*pos).copied() else {
        return Err(WireError::Signature(
            signature.to_string(),
            "unexpected end".to_string(),
        ));
    };
    *pos += 1;
    let ty = match byte {
        b'y' => Type::Byte,
        b'b' => Type::Boolean,
        b'n' => Type::Int16,
        b'q' => Type::Uint16,
        b'i' => Type::Int32,
        b'u' => Type::Uint32,
        b'x' => Type::Int64,
        b't' => Type::Uint64,
        b'd' => Type::Double,
        b'h' => Type::UnixFd,
        b's' => Type::String,
        b'o' => Type::ObjectPath,
        b'g' => Type::Signature,
        b'v' => Type::Variant,
        b'a' => {
            let Some(next) = bytes.get(*pos).copied() else {
                return Err(WireError::Signature(
                    signature.to_string(),
                    "array without element type".to_string(),
                ));
            };
            let element = if next == b'{' {
                *pos += 1;
                let key = parse_one(signature, bytes, pos, depth + 1)?;
                if !key.is_basic() {
                    return Err(WireError::Signature(
                        signature.to_string(),
                        "dict key must be a basic type".to_string(),
                    ));
                }
                let value = parse_one(signature, bytes, pos, depth + 1)?;
                if bytes.get(*pos) != Some(&b'}') {
                    return Err(WireError::Signature(
                        signature.to_string(),
                        "unterminated dict entry".to_string(),
                    ));
                }
                *pos += 1;
                Type::DictEntry(Box::new(key), Box::new(value))
            } else {
                parse_one(signature, bytes, pos, depth + 1)?
            };
            Type::Array(Box::new(element))
        }
        b'(' => {
            let mut fields = Vec::new();
            while bytes.get(*pos) != Some(&b')') {
                if *pos >= bytes.len() {
                    return Err(WireError::Signature(
                        signature.to_string(),
                        "unterminated struct".to_string(),
                    ));
                }
                fields.push(parse_one(signature, bytes, pos, depth + 1)?);
            }
            *pos += 1;
            if fields.is_empty() {
                return Err(WireError::Signature(
                    signature.to_string(),
                    "empty struct".to_string(),
                ));
            }
            Type::Struct(fields)
        }
        b'{' => {
            return Err(WireError::Signature(
                signature.to_string(),
                "dict entry outside array".to_string(),
            ));
        }
        other => {
            return Err(WireError::Signature(
                signature.to_string(),
                format!("unknown type code {:?}", other as char),
            ));
        }
    };
    Ok(ty)
}

struct Writer {
    buf: Vec<u8>,
    base: usize,
}

impl Writer {
    fn new(base: usize) -> Self {
        Self {
            buf: Vec::new(),
            base,
        }
    }

    fn pos(&self) -> usize {
        self.base + self.buf.len()
    }

    fn align(&mut self, alignment: usize) {
        let pad = (alignment - (self.pos() % alignment)) % alignment;
        self.buf.resize(self.buf.len() + pad, 0);
    }

    fn write_u8(&mut self, value: u8) {
        self.buf.push(value);
    }

    fn write_u32(&mut self, value: u32) {
        self.buf.extend_from_slice(&value.to_le_bytes());
    }

    fn write_u64(&mut self, value: u64) {
        self.buf.extend_from_slice(&value.to_le_bytes());
    }

    fn write_signature_text(&mut self, signature: &str, error_sig: &str) -> Result<(), WireError> {
        let len = u8::try_from(signature.len()).map_err(|_| {
            WireError::Signature(
                error_sig.to_string(),
                "signature exceeds 255 bytes".to_string(),
            )
        })?;
        self.write_u8(len);
        self.buf.extend_from_slice(signature.as_bytes());
        self.write_u8(0);
        Ok(())
    }
}

fn write_value(writer: &mut Writer, ty: &Type, value: &Value) -> Result<(), WireError> {
    writer.align(ty.align());
    match (ty, value) {
        (Type::Byte, Value::Byte(value)) => writer.write_u8(*value),
        (Type::Boolean, Value::Boolean(value)) => writer.write_u32(u32::from(*value)),
        (Type::Int16, Value::Int16(value)) => writer.buf.extend_from_slice(&value.to_le_bytes()),
        (Type::Uint16, Value::Uint16(value)) => writer.buf.extend_from_slice(&value.to_le_bytes()),
        (Type::Int32, Value::Int32(value)) => writer.buf.extend_from_slice(&value.to_le_bytes()),
        (Type::Uint32, Value::Uint32(value)) => writer.write_u32(*value),
        (Type::Int64, Value::Int64(value)) => writer.buf.extend_from_slice(&value.to_le_bytes()),
        (Type::Uint64, Value::Uint64(value)) => writer.write_u64(*value),
        (Type::Double, Value::Double(value)) => writer.buf.extend_from_slice(&value.to_le_bytes()),
        (Type::UnixFd, Value::UnixFd(value)) => writer.write_u32(*value),
        (Type::String, Value::String(value)) => write_string(writer, value),
        (Type::ObjectPath, Value::ObjectPath(value)) => write_string(writer, value),
        (Type::Signature, Value::Signature(value)) => writer.write_signature_text(value, value)?,
        (Type::Variant, Value::Variant(inner)) => {
            let inner_sig = inner.signature();
            writer.write_signature_text(&inner_sig, &inner_sig)?;
            let types = parse_signature(&inner_sig)?;
            if types.len() != 1 {
                return Err(WireError::TypeMismatch {
                    expected: "single type".to_string(),
                    found: inner_sig,
                });
            }
            write_value(writer, &types[0], inner)?;
        }
        (Type::Array(element), Value::Dict { .. })
            if matches!(element.as_ref(), Type::DictEntry(_, _)) =>
        {
            let (key_ty, value_ty) = match element.as_ref() {
                Type::DictEntry(key, value) => (key, value),
                _ => unreachable!(),
            };
            let Value::Dict {
                key_sig,
                value_sig,
                entries,
            } = value
            else {
                unreachable!()
            };
            if *key_sig != key_ty.signature() || *value_sig != value_ty.signature() {
                return Err(WireError::TypeMismatch {
                    expected: element.signature(),
                    found: value.signature(),
                });
            }
            let (length_pos, data_start) = write_array_header(writer, element);
            for (key, val) in entries {
                writer.align(8);
                write_value(writer, key_ty, key)?;
                write_value(writer, value_ty, val)?;
            }
            patch_array_length(writer, length_pos, data_start)?;
        }
        (Type::Array(element), Value::Array { items, .. }) => {
            if matches!(element.as_ref(), Type::DictEntry(_, _)) {
                return Err(WireError::TypeMismatch {
                    expected: ty.signature(),
                    found: value.signature(),
                });
            }
            let (length_pos, data_start) = write_array_header(writer, element);
            for item in items {
                write_value(writer, element, item)?;
            }
            patch_array_length(writer, length_pos, data_start)?;
        }
        (Type::Struct(fields), Value::Struct(items)) => {
            if fields.len() != items.len() {
                return Err(WireError::BodyLength {
                    expected: fields.len(),
                    found: items.len(),
                });
            }
            for (field_ty, item) in fields.iter().zip(items) {
                write_value(writer, field_ty, item)?;
            }
        }
        (Type::DictEntry(_, _), _) => {
            return Err(WireError::Signature(
                ty.signature(),
                "dict entry must be encoded inside an array".to_string(),
            ));
        }
        _ => {
            return Err(WireError::TypeMismatch {
                expected: ty.signature(),
                found: value.signature(),
            });
        }
    }
    Ok(())
}

fn write_string(writer: &mut Writer, value: &str) {
    writer.write_u32(value.len() as u32);
    writer.buf.extend_from_slice(value.as_bytes());
    writer.write_u8(0);
}

fn write_array_header(writer: &mut Writer, element: &Type) -> (usize, usize) {
    let length_pos = writer.buf.len();
    writer.write_u32(0);
    writer.align(element.align());
    let data_start = writer.buf.len();
    (length_pos, data_start)
}

fn patch_array_length(
    writer: &mut Writer,
    length_pos: usize,
    data_start: usize,
) -> Result<(), WireError> {
    let length = writer.buf.len().saturating_sub(data_start);
    let length = u32::try_from(length).map_err(|_| WireError::TooLarge(length))?;
    if length_pos + 4 > writer.buf.len() {
        return Err(WireError::ValueTruncated);
    }
    writer.buf[length_pos..length_pos + 4].copy_from_slice(&length.to_le_bytes());
    Ok(())
}

struct Reader<'a> {
    buf: &'a [u8],
    pos: usize,
}

impl<'a> Reader<'a> {
    fn new(buf: &'a [u8]) -> Self {
        Self { buf, pos: 0 }
    }

    fn remaining(&self) -> usize {
        self.buf.len().saturating_sub(self.pos)
    }

    fn align(&mut self, alignment: usize) -> Result<(), WireError> {
        let pad = (alignment - (self.pos % alignment)) % alignment;
        if pad > self.remaining() {
            return Err(WireError::Truncated);
        }
        self.pos += pad;
        Ok(())
    }

    fn read_u8(&mut self) -> Result<u8, WireError> {
        let value = *self.buf.get(self.pos).ok_or(WireError::Truncated)?;
        self.pos += 1;
        Ok(value)
    }

    fn read_u32(&mut self) -> Result<u32, WireError> {
        let bytes = self.take(4)?;
        Ok(u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
    }

    fn take(&mut self, count: usize) -> Result<&'a [u8], WireError> {
        if count > self.remaining() {
            return Err(WireError::Truncated);
        }
        let section = &self.buf[self.pos..self.pos + count];
        self.pos += count;
        Ok(section)
    }

    fn read_string(&mut self) -> Result<String, WireError> {
        let len = self.read_u32()? as usize;
        let bytes = self.take(len)?;
        let terminator = self.read_u8()?;
        if terminator != 0 {
            return Err(WireError::MissingTerminator);
        }
        String::from_utf8(bytes.to_vec()).map_err(|_| WireError::Utf8)
    }

    fn read_signature(&mut self) -> Result<String, WireError> {
        let len = self.read_u8()? as usize;
        let bytes = self.take(len)?;
        let terminator = self.read_u8()?;
        if terminator != 0 {
            return Err(WireError::MissingTerminator);
        }
        String::from_utf8(bytes.to_vec()).map_err(|_| WireError::Utf8)
    }
}

fn read_value(reader: &mut Reader<'_>, ty: &Type) -> Result<Value, WireError> {
    reader.align(ty.align())?;
    match ty {
        Type::Byte => Ok(Value::Byte(reader.read_u8()?)),
        Type::Boolean => Ok(Value::Boolean(reader.read_u32()? != 0)),
        Type::Int16 => {
            let bytes = reader.take(2)?;
            Ok(Value::Int16(i16::from_le_bytes([bytes[0], bytes[1]])))
        }
        Type::Uint16 => {
            let bytes = reader.take(2)?;
            Ok(Value::Uint16(u16::from_le_bytes([bytes[0], bytes[1]])))
        }
        Type::Int32 => {
            let bytes = reader.take(4)?;
            Ok(Value::Int32(i32::from_le_bytes([
                bytes[0], bytes[1], bytes[2], bytes[3],
            ])))
        }
        Type::Uint32 => Ok(Value::Uint32(reader.read_u32()?)),
        Type::Int64 => {
            let bytes = reader.take(8)?;
            let mut array = [0_u8; 8];
            array.copy_from_slice(bytes);
            Ok(Value::Int64(i64::from_le_bytes(array)))
        }
        Type::Uint64 => {
            let bytes = reader.take(8)?;
            let mut array = [0_u8; 8];
            array.copy_from_slice(bytes);
            Ok(Value::Uint64(u64::from_le_bytes(array)))
        }
        Type::Double => {
            let bytes = reader.take(8)?;
            let mut array = [0_u8; 8];
            array.copy_from_slice(bytes);
            Ok(Value::Double(f64::from_le_bytes(array)))
        }
        Type::UnixFd => Ok(Value::UnixFd(reader.read_u32()?)),
        Type::String => Ok(Value::String(reader.read_string()?)),
        Type::ObjectPath => Ok(Value::ObjectPath(reader.read_string()?)),
        Type::Signature => Ok(Value::Signature(reader.read_signature()?)),
        Type::Variant => {
            let signature = reader.read_signature()?;
            let types = parse_signature(&signature)?;
            if types.len() != 1 {
                return Err(WireError::Signature(
                    signature,
                    "variant holds more than one type".to_string(),
                ));
            }
            let value = read_value(reader, &types[0])?;
            Ok(Value::Variant(Box::new(value)))
        }
        Type::Array(element) => {
            let len = reader.read_u32()? as usize;
            reader.align(element.align())?;
            if len > reader.remaining() {
                return Err(WireError::ArrayOverrun { len });
            }
            let end = reader.pos + len;
            if let Type::DictEntry(key_ty, value_ty) = element.as_ref() {
                let mut entries = Vec::new();
                while reader.pos < end {
                    reader.align(8)?;
                    if reader.pos >= end {
                        break;
                    }
                    let key = read_value(reader, key_ty)?;
                    let value = read_value(reader, value_ty)?;
                    if reader.pos > end {
                        return Err(WireError::ArrayOverrun { len });
                    }
                    entries.push((key, value));
                }
                if reader.pos != end {
                    return Err(WireError::ArrayOverrun { len });
                }
                Ok(Value::Dict {
                    key_sig: key_ty.signature(),
                    value_sig: value_ty.signature(),
                    entries,
                })
            } else {
                let mut items = Vec::new();
                while reader.pos < end {
                    let item = read_value(reader, element)?;
                    if reader.pos > end {
                        return Err(WireError::ArrayOverrun { len });
                    }
                    items.push(item);
                }
                if reader.pos != end {
                    return Err(WireError::ArrayOverrun { len });
                }
                Ok(Value::Array {
                    element_sig: element.signature(),
                    items,
                })
            }
        }
        Type::Struct(fields) => {
            let mut items = Vec::with_capacity(fields.len());
            for field in fields {
                items.push(read_value(reader, field)?);
            }
            Ok(Value::Struct(items))
        }
        Type::DictEntry(_, _) => Err(WireError::Signature(
            ty.signature(),
            "dict entry outside array".to_string(),
        )),
    }
}

/// One D-Bus message.
#[derive(Debug, Clone, PartialEq)]
pub struct Message {
    pub msg_type: u8,
    pub flags: u8,
    pub serial: u32,
    pub headers: BTreeMap<u8, Value>,
    pub signature: String,
    pub body: Vec<Value>,
}

impl Message {
    pub fn new(msg_type: u8) -> Self {
        Self {
            msg_type,
            flags: 0,
            serial: 0,
            headers: BTreeMap::new(),
            signature: String::new(),
            body: Vec::new(),
        }
    }

    pub fn method_call(
        serial: u32,
        destination: &str,
        path: &str,
        interface: &str,
        member: &str,
        signature: &str,
        body: Vec<Value>,
    ) -> Self {
        let mut message = Self::new(MSG_METHOD_CALL);
        message.serial = serial;
        message
            .headers
            .insert(HEADER_PATH, Value::ObjectPath(path.to_string()));
        message
            .headers
            .insert(HEADER_INTERFACE, Value::String(interface.to_string()));
        message
            .headers
            .insert(HEADER_MEMBER, Value::String(member.to_string()));
        if !destination.is_empty() {
            message
                .headers
                .insert(HEADER_DESTINATION, Value::String(destination.to_string()));
        }
        message.signature = signature.to_string();
        message.body = body;
        message
    }

    pub fn method_return(
        serial: u32,
        destination: Option<&str>,
        reply_serial: u32,
        signature: &str,
        body: Vec<Value>,
    ) -> Self {
        let mut message = Self::new(MSG_METHOD_RETURN);
        message.serial = serial;
        message
            .headers
            .insert(HEADER_REPLY_SERIAL, Value::Uint32(reply_serial));
        if let Some(destination) = destination.filter(|value| !value.is_empty()) {
            message
                .headers
                .insert(HEADER_DESTINATION, Value::String(destination.to_string()));
        }
        message.signature = signature.to_string();
        message.body = body;
        message
    }

    pub fn error(
        serial: u32,
        destination: Option<&str>,
        reply_serial: u32,
        error_name: &str,
        error_message: &str,
    ) -> Self {
        let mut message = Self::new(MSG_ERROR);
        message.serial = serial;
        message
            .headers
            .insert(HEADER_ERROR_NAME, Value::String(error_name.to_string()));
        message
            .headers
            .insert(HEADER_REPLY_SERIAL, Value::Uint32(reply_serial));
        if let Some(destination) = destination.filter(|value| !value.is_empty()) {
            message
                .headers
                .insert(HEADER_DESTINATION, Value::String(destination.to_string()));
        }
        message.signature = "s".to_string();
        message.body = vec![Value::String(error_message.to_string())];
        message
    }

    pub fn string_header(&self, code: u8) -> Option<&str> {
        match self.headers.get(&code) {
            Some(Value::String(value)) => Some(value),
            _ => None,
        }
    }

    pub fn path_header(&self) -> Option<&str> {
        match self.headers.get(&HEADER_PATH) {
            Some(Value::ObjectPath(value)) => Some(value),
            _ => None,
        }
    }

    pub fn signature_header(&self) -> Option<&str> {
        (!self.signature.is_empty()).then_some(self.signature.as_str())
    }

    pub fn uint32_header(&self, code: u8) -> Option<u32> {
        match self.headers.get(&code) {
            Some(Value::Uint32(value)) => Some(*value),
            _ => None,
        }
    }

    pub fn error_name(&self) -> Option<&str> {
        self.string_header(HEADER_ERROR_NAME)
    }

    pub fn reply_serial(&self) -> Option<u32> {
        self.uint32_header(HEADER_REPLY_SERIAL)
    }

    pub fn member(&self) -> Option<&str> {
        self.string_header(HEADER_MEMBER)
    }

    pub fn interface(&self) -> Option<&str> {
        self.string_header(HEADER_INTERFACE)
    }

    pub fn sender(&self) -> Option<&str> {
        self.string_header(HEADER_SENDER)
    }

    /// First string body value, used for error messages and Hello replies.
    pub fn first_string(&self) -> Option<&str> {
        match self.body.first() {
            Some(Value::String(value)) => Some(value),
            _ => None,
        }
    }

    /// Encode the message into wire bytes.
    pub fn encode(&self) -> Result<Vec<u8>, WireError> {
        if self.serial == 0 {
            return Err(WireError::ZeroSerial);
        }
        validate_headers(self)?;
        let types = parse_signature(&self.signature)?;
        if types.len() != self.body.len() {
            return Err(WireError::BodyLength {
                expected: types.len(),
                found: self.body.len(),
            });
        }
        let mut body_writer = Writer::new(0);
        for (ty, value) in types.iter().zip(&self.body) {
            write_value(&mut body_writer, ty, value)?;
        }
        let body = body_writer.buf;

        let mut headers = self.headers.clone();
        headers.remove(&HEADER_SIGNATURE);
        if !self.signature.is_empty() {
            headers.insert(HEADER_SIGNATURE, Value::Signature(self.signature.clone()));
        }
        let mut fields_writer = Writer::new(16);
        for (code, value) in headers {
            fields_writer.align(8);
            fields_writer.write_u8(code);
            write_value(
                &mut fields_writer,
                &Type::Variant,
                &Value::Variant(Box::new(value)),
            )?;
        }
        let field_len = fields_writer.buf.len();
        let body_len = u32::try_from(body.len()).map_err(|_| WireError::TooLarge(body.len()))?;
        let field_len_u32 = u32::try_from(field_len).map_err(|_| WireError::TooLarge(field_len))?;
        let pad = (8 - ((16 + field_len) % 8)) % 8;
        let total = 16 + field_len + pad + body.len();
        if total > MAX_MESSAGE_BYTES {
            return Err(WireError::TooLarge(total));
        }
        let mut out = Vec::with_capacity(total);
        out.push(b'l');
        out.push(self.msg_type);
        out.push(self.flags);
        out.push(1);
        out.extend_from_slice(&body_len.to_le_bytes());
        out.extend_from_slice(&self.serial.to_le_bytes());
        out.extend_from_slice(&field_len_u32.to_le_bytes());
        out.extend_from_slice(&fields_writer.buf);
        out.resize(out.len() + pad, 0);
        out.extend_from_slice(&body);
        Ok(out)
    }
}

fn validate_headers(message: &Message) -> Result<(), WireError> {
    let require = |code: u8| -> Result<(), WireError> {
        if message.headers.contains_key(&code) {
            Ok(())
        } else {
            Err(WireError::MissingHeader(code))
        }
    };
    match message.msg_type {
        MSG_METHOD_CALL => {
            require(HEADER_PATH)?;
            require(HEADER_MEMBER)?;
        }
        MSG_METHOD_RETURN => {
            require(HEADER_REPLY_SERIAL)?;
        }
        MSG_ERROR => {
            require(HEADER_ERROR_NAME)?;
            require(HEADER_REPLY_SERIAL)?;
        }
        MSG_SIGNAL => {
            require(HEADER_PATH)?;
            require(HEADER_INTERFACE)?;
            require(HEADER_MEMBER)?;
        }
        _ => {}
    }
    for (code, value) in &message.headers {
        let valid = match *code {
            HEADER_PATH => matches!(value, Value::ObjectPath(_)),
            HEADER_INTERFACE | HEADER_MEMBER | HEADER_ERROR_NAME | HEADER_DESTINATION
            | HEADER_SENDER => matches!(value, Value::String(_)),
            HEADER_REPLY_SERIAL | HEADER_UNIX_FDS => matches!(value, Value::Uint32(_)),
            HEADER_SIGNATURE => matches!(value, Value::Signature(_)),
            _ => true,
        };
        if !valid {
            return Err(WireError::HeaderType(*code));
        }
    }
    Ok(())
}

struct Prefix {
    msg_type: u8,
    flags: u8,
    serial: u32,
    body_len: usize,
    field_len: usize,
    pad: usize,
}

fn parse_prefix(bytes: &[u8; 16]) -> Result<Prefix, WireError> {
    if bytes[0] != b'l' {
        return Err(WireError::ByteOrder(bytes[0]));
    }
    if bytes[3] != 1 {
        return Err(WireError::Version(bytes[3]));
    }
    let body_len = u32::from_le_bytes([bytes[4], bytes[5], bytes[6], bytes[7]]) as usize;
    let serial = u32::from_le_bytes([bytes[8], bytes[9], bytes[10], bytes[11]]);
    if serial == 0 {
        return Err(WireError::ZeroSerial);
    }
    let field_len = u32::from_le_bytes([bytes[12], bytes[13], bytes[14], bytes[15]]) as usize;
    let pad = (8 - ((16 + field_len) % 8)) % 8;
    let total = 16_usize
        .checked_add(field_len)
        .and_then(|value| value.checked_add(pad))
        .and_then(|value| value.checked_add(body_len))
        .ok_or(WireError::TooLarge(usize::MAX))?;
    if total > MAX_MESSAGE_BYTES {
        return Err(WireError::TooLarge(total));
    }
    Ok(Prefix {
        msg_type: bytes[1],
        flags: bytes[2],
        serial,
        body_len,
        field_len,
        pad,
    })
}

/// Decode one complete message from a byte slice.
pub fn decode_message(bytes: &[u8]) -> Result<(Message, usize), WireError> {
    if bytes.len() < 16 {
        return Err(WireError::TooShort);
    }
    let mut fixed = [0_u8; 16];
    fixed.copy_from_slice(&bytes[..16]);
    let prefix = parse_prefix(&fixed)?;
    let header_len = 16 + prefix.field_len + prefix.pad;
    let total = header_len + prefix.body_len;
    if total > bytes.len() {
        return Err(WireError::Truncated);
    }
    let fields = &bytes[16..16 + prefix.field_len];
    let body = &bytes[header_len..total];
    let mut headers = BTreeMap::new();
    let mut fields_reader = Reader::new(fields);
    while fields_reader.pos < fields.len() {
        fields_reader.align(8)?;
        if fields_reader.pos >= fields.len() {
            break;
        }
        let code = fields_reader.read_u8()?;
        let value = read_value(&mut fields_reader, &Type::Variant)?;
        let Value::Variant(inner) = value else {
            return Err(WireError::HeaderType(code));
        };
        headers.insert(code, *inner);
    }
    let signature = match headers.remove(&HEADER_SIGNATURE) {
        Some(Value::Signature(value)) => value,
        Some(_) => return Err(WireError::HeaderType(HEADER_SIGNATURE)),
        None => String::new(),
    };
    let types = parse_signature(&signature)?;
    let mut body_reader = Reader::new(body);
    let mut values = Vec::with_capacity(types.len());
    for ty in &types {
        values.push(read_value(&mut body_reader, ty)?);
    }
    if body_reader.pos != body.len() {
        return Err(WireError::TrailingBytes);
    }
    let message = Message {
        msg_type: prefix.msg_type,
        flags: prefix.flags,
        serial: prefix.serial,
        headers,
        signature,
        body: values,
    };
    Ok((message, total))
}

/// Read one message from a stream.
pub fn read_message_from<R: Read>(reader: &mut R) -> io::Result<Message> {
    let mut fixed = [0_u8; 16];
    reader.read_exact(&mut fixed)?;
    let prefix = parse_prefix(&fixed).map_err(invalid_data)?;
    let rest_len = prefix.field_len + prefix.pad + prefix.body_len;
    let mut rest = vec![0_u8; rest_len];
    reader.read_exact(&mut rest)?;
    let mut full = Vec::with_capacity(16 + rest_len);
    full.extend_from_slice(&fixed);
    full.extend_from_slice(&rest);
    let (message, _) = decode_message(&full).map_err(invalid_data)?;
    Ok(message)
}

/// Write one message to a stream.
pub fn write_message_to<W: Write>(writer: &mut W, message: &Message) -> io::Result<()> {
    let bytes = message.encode().map_err(invalid_data)?;
    writer.write_all(&bytes)?;
    writer.flush()
}

fn invalid_data(error: WireError) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, error.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn signature_parser_builds_polkit_shapes() {
        let types = parse_signature("(sa{sv})ss").unwrap();
        assert_eq!(types.len(), 3);
        assert_eq!(types[0].signature(), "(sa{sv})");
        assert_eq!(types[1].signature(), "s");
        assert_eq!(types[2].signature(), "s");

        let begin = parse_signature("sssa{ss}sa(sa{sv})").unwrap();
        assert_eq!(begin.len(), 6);
        assert_eq!(begin[3].signature(), "a{ss}");
        assert_eq!(begin[5].signature(), "a(sa{sv})");
        assert_eq!(begin[5].align(), 4);

        assert!(parse_signature("a{s}").is_err());
        assert!(parse_signature("a").is_err());
        assert!(parse_signature("()").is_err());
        assert!(parse_signature("{sv}").is_err());
    }

    #[test]
    fn register_authentication_agent_message_round_trips() {
        let subject = Value::Struct(vec![
            Value::String("unix-session".to_string()),
            Value::Dict {
                key_sig: "s".to_string(),
                value_sig: "v".to_string(),
                entries: vec![(
                    Value::String("session-id".to_string()),
                    Value::Variant(Box::new(Value::String("7".to_string()))),
                )],
            },
        ]);
        let message = Message::method_call(
            1,
            "org.freedesktop.PolicyKit1",
            "/org/freedesktop/PolicyKit1/Authority",
            "org.freedesktop.PolicyKit1.Authority",
            "RegisterAuthenticationAgent",
            "(sa{sv})ss",
            vec![
                subject,
                Value::String("en_CA.UTF-8".to_string()),
                Value::String("/org/freedesktop/PolicyKit1/AuthenticationAgent".to_string()),
            ],
        );
        let bytes = message.encode().unwrap();
        assert_eq!(&bytes[..4], &[b'l', MSG_METHOD_CALL, 0, 1]);
        assert_eq!(bytes.len() % 8, 0);
        let (decoded, consumed) = decode_message(&bytes).unwrap();
        assert_eq!(consumed, bytes.len());
        assert_eq!(decoded, message);
        assert_eq!(
            decoded.path_header(),
            Some("/org/freedesktop/PolicyKit1/Authority")
        );
        assert_eq!(decoded.member(), Some("RegisterAuthenticationAgent"));
        assert_eq!(decoded.signature_header(), Some("(sa{sv})ss"));
        assert_eq!(decoded.body, message.body);
    }

    #[test]
    fn begin_authentication_message_decodes_wrapped_uid_variant() {
        let identities = Value::Array {
            element_sig: "(sa{sv})".to_string(),
            items: vec![Value::Struct(vec![
                Value::String("unix-user".to_string()),
                Value::Dict {
                    key_sig: "s".to_string(),
                    value_sig: "v".to_string(),
                    entries: vec![(
                        Value::String("uid".to_string()),
                        Value::Variant(Box::new(Value::Variant(Box::new(Value::Uint32(1000))))),
                    )],
                },
            ])],
        };
        let message = Message::method_call(
            3,
            "",
            "/org/freedesktop/PolicyKit1/AuthenticationAgent",
            "org.freedesktop.PolicyKit1.AuthenticationAgent",
            "BeginAuthentication",
            "sssa{ss}sa(sa{sv})",
            vec![
                Value::String("org.example.action".to_string()),
                Value::String("Authentication required".to_string()),
                Value::String("".to_string()),
                Value::Dict {
                    key_sig: "s".to_string(),
                    value_sig: "s".to_string(),
                    entries: vec![],
                },
                Value::String("cookie-1".to_string()),
                identities,
            ],
        );
        let bytes = message.encode().unwrap();
        let (decoded, _) = decode_message(&bytes).unwrap();
        assert_eq!(decoded, message);
        let Value::Array { items, .. } = &decoded.body[5] else {
            panic!("identities array");
        };
        let Value::Struct(parts) = &items[0] else {
            panic!("identity struct");
        };
        assert_eq!(parts[0], Value::String("unix-user".to_string()));
        let Value::Dict { entries, .. } = &parts[1] else {
            panic!("identity details");
        };
        assert_eq!(entries[0].0, Value::String("uid".to_string()));
        assert_eq!(entries[0].1.deep_unwrap(), &Value::Uint32(1000));
    }

    #[test]
    fn method_return_and_error_messages_round_trip() {
        let reply = Message::method_return(2, Some(":1.7"), 1, "", vec![]);
        let encoded = reply.encode().unwrap();
        let (decoded, _) = decode_message(&encoded).unwrap();
        assert_eq!(decoded, reply);
        assert_eq!(decoded.reply_serial(), Some(1));
        assert_eq!(decoded.string_header(HEADER_DESTINATION), Some(":1.7"));

        let err = Message::error(
            4,
            Some(":1.7"),
            1,
            "org.freedesktop.PolicyKit1.Error.Cancelled",
            "authentication cancelled",
        );
        let encoded = err.encode().unwrap();
        let (decoded, _) = decode_message(&encoded).unwrap();
        assert_eq!(decoded, err);
        assert_eq!(
            decoded.error_name(),
            Some("org.freedesktop.PolicyKit1.Error.Cancelled")
        );
        assert_eq!(decoded.first_string(), Some("authentication cancelled"));
    }

    #[test]
    fn malformed_messages_are_rejected() {
        let good = Message::method_return(2, None, 1, "", vec![])
            .encode()
            .unwrap();
        let mut bad_endian = good.clone();
        bad_endian[0] = b'B';
        assert_eq!(decode_message(&bad_endian), Err(WireError::ByteOrder(b'B')));

        let mut bad_version = good.clone();
        bad_version[3] = 9;
        assert_eq!(decode_message(&bad_version), Err(WireError::Version(9)));

        let mut oversized = good.clone();
        oversized[4..8].copy_from_slice(&(MAX_MESSAGE_BYTES as u32 + 1).to_le_bytes());
        assert!(matches!(
            decode_message(&oversized),
            Err(WireError::TooLarge(_))
        ));

        assert_eq!(
            decode_message(&good[..good.len() - 1]),
            Err(WireError::Truncated)
        );

        let no_serial = bare_header(0);
        assert_eq!(decode_message(&no_serial), Err(WireError::ZeroSerial));

        let mismatch = Message {
            msg_type: MSG_METHOD_RETURN,
            flags: 0,
            serial: 1,
            headers: BTreeMap::from([(HEADER_REPLY_SERIAL, Value::Uint32(1))]),
            signature: "s".to_string(),
            body: vec![Value::Uint32(2)],
        };
        assert!(matches!(
            mismatch.encode(),
            Err(WireError::TypeMismatch { .. })
        ));

        let mut missing = Message::new(MSG_METHOD_RETURN);
        missing.serial = 1;
        assert_eq!(
            missing.encode(),
            Err(WireError::MissingHeader(HEADER_REPLY_SERIAL))
        );

        let mut trailing = Message::method_call(1, "", "/a", "a.b", "M", "", vec![]);
        trailing.body = vec![Value::Byte(1)];
        assert_eq!(
            trailing.encode(),
            Err(WireError::BodyLength {
                expected: 0,
                found: 1
            })
        );
    }

    fn bare_header(body_len: u32) -> Vec<u8> {
        let mut bytes = vec![0_u8; 16];
        bytes[0] = b'l';
        bytes[1] = MSG_METHOD_RETURN;
        bytes[3] = 1;
        bytes[4..8].copy_from_slice(&body_len.to_le_bytes());
        bytes[8..12].copy_from_slice(&0_u32.to_le_bytes());
        bytes[12..16].copy_from_slice(&0_u32.to_le_bytes());
        bytes
    }

    #[test]
    fn header_alignment_puts_body_on_eight_byte_boundary() {
        let message = Message::method_call(
            1,
            "org.freedesktop.DBus",
            "/org/freedesktop/DBus",
            "org.freedesktop.DBus",
            "Hello",
            "",
            vec![],
        );
        let bytes = message.encode().unwrap();
        assert_eq!(bytes.len() % 8, 0);
        let header_fields_len =
            u32::from_le_bytes([bytes[12], bytes[13], bytes[14], bytes[15]]) as usize;
        let pad = (8 - ((16 + header_fields_len) % 8)) % 8;
        assert_eq!(bytes.len(), 16 + header_fields_len + pad);
    }
}
