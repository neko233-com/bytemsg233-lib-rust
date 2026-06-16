use std::fmt;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WireType {
    Varint = 0,
    Bytes = 2,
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
