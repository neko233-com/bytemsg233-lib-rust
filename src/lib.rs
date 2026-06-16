use std::fmt;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WireType {
    Varint = 0,
    Bytes = 2,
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
