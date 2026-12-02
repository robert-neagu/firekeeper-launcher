//! Steam's binary VDF format, as used by `shortcuts.vdf`.
//!
//! A file is a list of entries ending with `0x08`. Each entry is a type
//! byte, a NUL-terminated name and a value: `0x00` a nested list (ending
//! with `0x08`), `0x01` a NUL-terminated string, `0x02` a little-endian
//! 32-bit integer, `0x03` a 32-bit float, `0x04` a pointer, `0x06` a
//! colour (both 32 bits), `0x07` an unsigned and `0x0A` a signed 64-bit
//! integer. Every one of these is kept as read, so a file Firekeeper
//! rewrites differs only where it changed something.

/// A value in a binary VDF file.
#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    /// A nested list of entries.
    Map(Vec<(String, Value)>),
    /// A string.
    Str(String),
    /// A 32-bit integer.
    Int(i32),
    /// A 32-bit float.
    Float(f32),
    /// A pointer (32 bits).
    Ptr(i32),
    /// A colour (32 bits).
    Color(i32),
    /// An unsigned 64-bit integer.
    U64(u64),
    /// A signed 64-bit integer.
    I64(i64),
}

impl Value {
    /// The entries, if this is a map.
    pub fn as_map(&self) -> Option<&Vec<(String, Value)>> {
        match self {
            Self::Map(entries) => Some(entries),
            _ => None,
        }
    }

    /// The string, if this is one.
    pub fn as_str(&self) -> Option<&str> {
        match self {
            Self::Str(s) => Some(s),
            _ => None,
        }
    }
}

/// Why a file could not be read.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("not a valid binary VDF file at byte {offset}: {reason}")]
pub struct VdfError {
    /// Where reading stopped.
    pub offset: usize,
    /// What was wrong.
    pub reason: &'static str,
}

const MAP: u8 = 0x00;
const STR: u8 = 0x01;
const INT: u8 = 0x02;
const FLOAT: u8 = 0x03;
const PTR: u8 = 0x04;
const COLOR: u8 = 0x06;
const U64: u8 = 0x07;
const END: u8 = 0x08;
const I64: u8 = 0x0A;

/// Reads a whole file. Nothing may follow its final `0x08`.
pub fn parse(bytes: &[u8]) -> Result<Vec<(String, Value)>, VdfError> {
    let mut reader = Reader { bytes, pos: 0 };
    let entries = reader.entries()?;
    if reader.pos != bytes.len() {
        return Err(reader.error("data after the end"));
    }
    Ok(entries)
}

/// Writes a whole file.
pub fn write(entries: &[(String, Value)]) -> Vec<u8> {
    let mut out = Vec::new();
    write_entries(&mut out, entries);
    out
}

fn write_entries(out: &mut Vec<u8>, entries: &[(String, Value)]) {
    for (name, value) in entries {
        let kind = match value {
            Value::Map(_) => MAP,
            Value::Str(_) => STR,
            Value::Int(_) => INT,
            Value::Float(_) => FLOAT,
            Value::Ptr(_) => PTR,
            Value::Color(_) => COLOR,
            Value::U64(_) => U64,
            Value::I64(_) => I64,
        };
        out.push(kind);
        write_cstr(out, name);
        match value {
            Value::Map(inner) => write_entries(out, inner),
            Value::Str(s) => write_cstr(out, s),
            Value::Int(n) | Value::Ptr(n) | Value::Color(n) => {
                out.extend_from_slice(&n.to_le_bytes());
            }
            Value::Float(f) => out.extend_from_slice(&f.to_le_bytes()),
            Value::U64(n) => out.extend_from_slice(&n.to_le_bytes()),
            Value::I64(n) => out.extend_from_slice(&n.to_le_bytes()),
        }
    }
    out.push(END);
}

fn write_cstr(out: &mut Vec<u8>, s: &str) {
    out.extend_from_slice(s.as_bytes());
    out.push(0);
}

struct Reader<'a> {
    bytes: &'a [u8],
    pos: usize,
}

impl Reader<'_> {
    fn error(&self, reason: &'static str) -> VdfError {
        VdfError {
            offset: self.pos,
            reason,
        }
    }

    fn byte(&mut self) -> Result<u8, VdfError> {
        let b = *self
            .bytes
            .get(self.pos)
            .ok_or_else(|| self.error("unexpected end of file"))?;
        self.pos += 1;
        Ok(b)
    }

    fn take<const N: usize>(&mut self) -> Result<[u8; N], VdfError> {
        let slice = self
            .bytes
            .get(self.pos..self.pos + N)
            .ok_or_else(|| self.error("unexpected end of file"))?;
        self.pos += N;
        let mut out = [0; N];
        out.copy_from_slice(slice);
        Ok(out)
    }

    fn cstr(&mut self) -> Result<String, VdfError> {
        let rest = &self.bytes[self.pos..];
        let len = rest
            .iter()
            .position(|&b| b == 0)
            .ok_or_else(|| self.error("unterminated string"))?;
        let s = std::str::from_utf8(&rest[..len]).map_err(|_| self.error("string is not UTF-8"))?;
        self.pos += len + 1;
        Ok(s.to_owned())
    }

    fn entries(&mut self) -> Result<Vec<(String, Value)>, VdfError> {
        let mut entries = Vec::new();
        loop {
            let kind = self.byte()?;
            if kind == END {
                return Ok(entries);
            }
            let name = self.cstr()?;
            let value = match kind {
                MAP => Value::Map(self.entries()?),
                STR => Value::Str(self.cstr()?),
                INT => Value::Int(i32::from_le_bytes(self.take()?)),
                FLOAT => Value::Float(f32::from_le_bytes(self.take()?)),
                PTR => Value::Ptr(i32::from_le_bytes(self.take()?)),
                COLOR => Value::Color(i32::from_le_bytes(self.take()?)),
                U64 => Value::U64(u64::from_le_bytes(self.take()?)),
                I64 => Value::I64(i64::from_le_bytes(self.take()?)),
                _ => return Err(self.error("unknown value type")),
            };
            entries.push((name, value));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_type_round_trips_byte_for_byte() {
        let entries = vec![(
            "root".to_owned(),
            Value::Map(vec![
                ("s".into(), Value::Str("héllo".into())),
                ("i".into(), Value::Int(-2)),
                ("f".into(), Value::Float(1.5)),
                ("p".into(), Value::Ptr(7)),
                ("c".into(), Value::Color(0x00ff_00ff)),
                ("u".into(), Value::U64(u64::MAX)),
                ("l".into(), Value::I64(i64::MIN)),
                ("empty".into(), Value::Map(Vec::new())),
            ]),
        )];
        let bytes = write(&entries);
        assert_eq!(parse(&bytes).unwrap(), entries);
        assert_eq!(write(&parse(&bytes).unwrap()), bytes);
    }

    #[test]
    fn broken_files_are_refused() {
        for bad in [
            &b""[..],
            b"\x00shortcuts",
            b"\x00shortcuts\x00\x08",
            b"\x09x\x00\x08",
            b"\x08\x08",
            b"\x01s\x00\xff\xfe\x00\x08",
        ] {
            assert!(parse(bad).is_err(), "{bad:?}");
        }
    }
}
