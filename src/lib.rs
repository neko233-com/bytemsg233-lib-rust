use std::fmt;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WireType {
    Varint = 0,
    Fixed64 = 1,
    Bytes = 2,
    Fixed32 = 5,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BlockKind {
    PackedVarint = 1,
    PackedZigzag = 2,
    DeltaVarint = 3,
    BoolBitset = 4,
    StringList = 5,
    ColumnList = 6,
}

pub trait Resettable {
    fn reset(&mut self);
}

#[derive(Debug, Default)]
pub struct Pool<T: Resettable + Default> {
    items: Vec<T>,
}

impl<T: Resettable + Default> Pool<T> {
    pub fn new() -> Self {
        Self { items: Vec::new() }
    }

    pub fn acquire(&mut self) -> T {
        self.items.pop().unwrap_or_default()
    }

    pub fn release(&mut self, mut value: T) {
        value.reset();
        self.items.push(value);
    }
}

#[derive(Debug, Default)]
pub struct Writer {
    data: Vec<u8>,
}

impl Writer {
    pub fn new() -> Self {
        Self { data: Vec::new() }
    }

    pub fn into_bytes(self) -> Vec<u8> {
        self.data
    }

    pub fn write_header(&mut self, tag: u32, wire_type: WireType) {
        self.write_varint(((tag << 3) | wire_type as u32) as u64);
    }

    pub fn write_varint(&mut self, mut value: u64) {
        while value >= 0x80 {
            self.data.push(((value as u8) & 0x7f) | 0x80);
            value >>= 7;
        }
        self.data.push(value as u8);
    }

    pub fn write_string(&mut self, value: &str) {
        self.write_varint(value.len() as u64);
        self.data.extend_from_slice(value.as_bytes());
    }

    pub fn write_bytes(&mut self, value: &[u8]) {
        self.write_varint(value.len() as u64);
        self.data.extend_from_slice(value);
    }

    pub fn write_fixed32(&mut self, value: u32) {
        self.data.extend_from_slice(&value.to_le_bytes());
    }

    pub fn write_fixed64(&mut self, value: u64) {
        self.data.extend_from_slice(&value.to_le_bytes());
    }

    pub fn write_packed_varints(&mut self, values: &[u64]) {
        self.write_varint(values.len() as u64);
        for value in values {
            self.write_varint(*value);
        }
    }

    pub fn write_delta_varints(&mut self, values: &[u64]) {
        self.write_varint(values.len() as u64);
        if values.is_empty() {
            return;
        }
        let mut previous = values[0];
        self.write_varint(previous);
        for value in &values[1..] {
            self.write_varint(zigzag_encode(*value as i64 - previous as i64));
            previous = *value;
        }
    }

    pub fn write_bool_bitset(&mut self, values: &[bool]) {
        self.write_varint(values.len() as u64);
        let mut current = 0u8;
        for (index, value) in values.iter().enumerate() {
            if *value {
                current |= 1 << (index & 7);
            }
            if index & 7 == 7 {
                self.data.push(current);
                current = 0;
            }
        }
        if values.len() & 7 != 0 {
            self.data.push(current);
        }
    }

    pub fn write_string_list(&mut self, values: &[String]) {
        self.write_varint(values.len() as u64);
        for value in values {
            self.write_string(value);
        }
    }
}

#[derive(Debug)]
pub struct Reader<'a> {
    data: &'a [u8],
    pos: usize,
}

impl<'a> Reader<'a> {
    pub fn new(data: &'a [u8]) -> Self {
        Self { data, pos: 0 }
    }

    pub fn read_varint(&mut self) -> Result<u64, &'static str> {
        let mut value = 0u64;
        for shift in (0..64).step_by(7) {
            if self.pos >= self.data.len() {
                return Err("unexpected eof");
            }
            let b = self.data[self.pos];
            self.pos += 1;
            value |= ((b & 0x7f) as u64) << shift;
            if b < 0x80 {
                return Ok(value);
            }
        }
        Err("varint overflow")
    }

    pub fn read_string(&mut self) -> Result<&'a str, &'static str> {
        let len = self.read_varint()? as usize;
        if self.data.len() - self.pos < len {
            return Err("unexpected eof");
        }
        let value = std::str::from_utf8(&self.data[self.pos..self.pos + len]).map_err(|_| "invalid utf8")?;
        self.pos += len;
        Ok(value)
    }

    pub fn read_bytes(&mut self) -> Result<&'a [u8], &'static str> {
        let len = self.read_varint()? as usize;
        if self.data.len() - self.pos < len {
            return Err("unexpected eof");
        }
        let value = &self.data[self.pos..self.pos + len];
        self.pos += len;
        Ok(value)
    }

    pub fn read_fixed32(&mut self) -> Result<u32, &'static str> {
        if self.data.len() - self.pos < 4 {
            return Err("unexpected eof");
        }
        let mut bytes = [0u8; 4];
        bytes.copy_from_slice(&self.data[self.pos..self.pos + 4]);
        self.pos += 4;
        Ok(u32::from_le_bytes(bytes))
    }

    pub fn read_fixed64(&mut self) -> Result<u64, &'static str> {
        if self.data.len() - self.pos < 8 {
            return Err("unexpected eof");
        }
        let mut bytes = [0u8; 8];
        bytes.copy_from_slice(&self.data[self.pos..self.pos + 8]);
        self.pos += 8;
        Ok(u64::from_le_bytes(bytes))
    }

    pub fn read_header(&mut self) -> Result<(u32, WireType), &'static str> {
        let raw = self.read_varint()?;
        let wire_type = match raw & 0x7 {
            0 => WireType::Varint,
            1 => WireType::Fixed64,
            2 => WireType::Bytes,
            5 => WireType::Fixed32,
            _ => return Err("unsupported wire type"),
        };
        Ok(((raw >> 3) as u32, wire_type))
    }

    pub fn skip_field(&mut self, wire_type: WireType) -> Result<(), &'static str> {
        match wire_type {
            WireType::Varint => {
                self.read_varint()?;
            }
            WireType::Fixed64 => {
                self.read_fixed64()?;
            }
            WireType::Bytes => {
                self.read_bytes()?;
            }
            WireType::Fixed32 => {
                self.read_fixed32()?;
            }
        }
        Ok(())
    }

    pub fn read_packed_varints(&mut self, out: &mut Vec<u64>) -> Result<(), &'static str> {
        let count = self.read_varint()? as usize;
        out.clear();
        out.reserve(count);
        for _ in 0..count {
            out.push(self.read_varint()?);
        }
        Ok(())
    }

    pub fn read_delta_varints(&mut self, out: &mut Vec<u64>) -> Result<(), &'static str> {
        let count = self.read_varint()? as usize;
        out.clear();
        out.reserve(count);
        if count == 0 {
            return Ok(());
        }
        let mut value = self.read_varint()?;
        out.push(value);
        for _ in 1..count {
            value = (value as i64 + zigzag_decode(self.read_varint()?)) as u64;
            out.push(value);
        }
        Ok(())
    }

    pub fn read_bool_bitset(&mut self, out: &mut Vec<bool>) -> Result<(), &'static str> {
        let count = self.read_varint()? as usize;
        out.clear();
        out.resize(count, false);
        for index in (0..count).step_by(8) {
            if self.pos >= self.data.len() {
                return Err("unexpected eof");
            }
            let current = self.data[self.pos];
            self.pos += 1;
            let limit = usize::min(8, count - index);
            for bit in 0..limit {
                out[index + bit] = current & (1 << bit) != 0;
            }
        }
        Ok(())
    }
}

pub fn zigzag_encode(value: i64) -> u64 {
    ((value << 1) ^ (value >> 63)) as u64
}

pub fn zigzag_decode(value: u64) -> i64 {
    ((value >> 1) as i64) ^ -((value & 1) as i64)
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ProtocolHello {
    pub version: u64,
    pub fingerprint: u64,
    pub min_compatible: u64,
}

pub fn append_protocol_hello(out: &mut Vec<u8>, hello: ProtocolHello) {
    let mut writer = Writer { data: Vec::new() };
    writer.write_header(1, WireType::Varint);
    writer.write_varint(hello.version);
    writer.write_header(2, WireType::Varint);
    writer.write_varint(hello.fingerprint);
    writer.write_header(3, WireType::Varint);
    writer.write_varint(hello.min_compatible);
    out.extend_from_slice(&writer.data);
}

pub fn read_protocol_hello(data: &[u8]) -> Result<ProtocolHello, &'static str> {
    let mut reader = Reader::new(data);
    let mut hello = ProtocolHello::default();
    while let Ok((tag, wire_type)) = reader.read_header() {
        match tag {
            1 => hello.version = reader.read_varint()?,
            2 => hello.fingerprint = reader.read_varint()?,
            3 => hello.min_compatible = reader.read_varint()?,
            _ => reader.skip_field(wire_type)?,
        }
    }
    Ok(hello)
}

pub fn check_protocol_hello(local: ProtocolHello, remote: ProtocolHello) -> Result<(), &'static str> {
    if local.fingerprint != 0 && remote.fingerprint != 0 && local.fingerprint != remote.fingerprint {
        return Err("protocol fingerprint mismatch");
    }
    if remote.version < local.min_compatible || local.version < remote.min_compatible {
        return Err("protocol version mismatch");
    }
    Ok(())
}

#[derive(Debug)]
pub struct EnumValueError {
    value: i32,
}

impl EnumValueError {
    pub fn new(value: i32) -> Self {
        Self { value }
    }
}

impl fmt::Display for EnumValueError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "unknown enum value: {}", self.value)
    }
}

impl std::error::Error for EnumValueError {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn skips_unknown_fields_before_known_fields() {
        let mut writer = Writer::new();
        writer.write_header(99, WireType::Varint);
        writer.write_varint(9001);
        writer.write_header(100, WireType::Bytes);
        writer.write_string("future");
        writer.write_header(101, WireType::Fixed32);
        writer.write_fixed32(0x12345678);
        writer.write_header(102, WireType::Fixed64);
        writer.write_fixed64(0x0102030405060708);
        writer.write_header(1, WireType::Varint);
        writer.write_varint(42);
        writer.write_header(2, WireType::Bytes);
        writer.write_string("stable");

        let data = writer.into_bytes();
        let mut reader = Reader::new(&data);
        let mut id = 0;
        let mut name = "";

        while let Ok((tag, wire_type)) = reader.read_header() {
            match tag {
                1 => id = reader.read_varint().unwrap(),
                2 => name = reader.read_string().unwrap(),
                _ => reader.skip_field(wire_type).unwrap(),
            }
        }

        assert_eq!(id, 42);
        assert_eq!(name, "stable");
    }

    #[test]
    fn protocol_hello_roundtrips() {
        let local = ProtocolHello { version: 7, fingerprint: 0xabc, min_compatible: 6 };
        let mut data = Vec::new();
        append_protocol_hello(&mut data, local);
        let remote = read_protocol_hello(&data).unwrap();
        assert_eq!(remote, local);
        check_protocol_hello(local, remote).unwrap();
    }
}
