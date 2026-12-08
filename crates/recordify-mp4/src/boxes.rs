//! Tiny ISO BMFF helpers.

pub struct Writer {
    buf: Vec<u8>,
}

impl Writer {
    pub fn new() -> Self {
        Self { buf: Vec::with_capacity(256 * 1024) }
    }

    pub fn into_bytes(self) -> Vec<u8> {
        self.buf
    }

    pub fn len(&self) -> usize {
        self.buf.len()
    }

    pub fn write_u8(&mut self, v: u8) {
        self.buf.push(v);
    }

    pub fn write_u16(&mut self, v: u16) {
        self.buf.extend_from_slice(&v.to_be_bytes());
    }

    pub fn write_u32(&mut self, v: u32) {
        self.buf.extend_from_slice(&v.to_be_bytes());
    }

    pub fn write_u64(&mut self, v: u64) {
        self.buf.extend_from_slice(&v.to_be_bytes());
    }

    pub fn write_i16(&mut self, v: i16) {
        self.buf.extend_from_slice(&v.to_be_bytes());
    }

    pub fn write_i32(&mut self, v: i32) {
        self.buf.extend_from_slice(&v.to_be_bytes());
    }

    pub fn write_bytes(&mut self, data: &[u8]) {
        self.buf.extend_from_slice(data);
    }

    pub fn write_fourcc(&mut self, cc: &[u8; 4]) {
        self.buf.extend_from_slice(cc);
    }

    /// Reserve a 32-bit size field and return its offset; call `finish_box` when done.
    pub fn start_box(&mut self, typ: &[u8; 4]) -> usize {
        let offset = self.buf.len();
        self.write_u32(0);
        self.write_fourcc(typ);
        offset
    }

    pub fn finish_box(&mut self, offset: usize) {
        let size = (self.buf.len() - offset) as u32;
        self.buf[offset..offset + 4].copy_from_slice(&size.to_be_bytes());
    }

    pub fn full_box(&mut self, typ: &[u8; 4], version: u8, flags: u32) -> usize {
        let offset = self.start_box(typ);
        self.write_u8(version);
        self.write_u8(((flags >> 16) & 0xff) as u8);
        self.write_u8(((flags >> 8) & 0xff) as u8);
        self.write_u8((flags & 0xff) as u8);
        offset
    }
}

pub fn identity_matrix() -> [i32; 9] {
    [0x00010000, 0, 0, 0, 0x00010000, 0, 0, 0, 0x40000000]
}
