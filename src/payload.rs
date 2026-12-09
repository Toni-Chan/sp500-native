//! EDB payload construction and host<->wire conversion.
//!
//! All application payloads begin with `u16 src_oid, u16 dst_oid` (big-endian), followed by
//! mostly u32 fields. [CODE] ScanMain FUN_0041d430 builds PRESCAN as {0x3101, 0x3201, u32...};
//! fw Gsgb_RcvSpReq_* read u32 at EDB+0x0c.. = payload+4..
//! Field widths per ec: `layouts.rs` (emulated from ScanMain swap dispatchers). [CODE]
use crate::layouts::{RECV_LAYOUTS, SEND_LAYOUTS};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Dir { ToScanner, FromScanner }

pub fn layout(ec: u16, dir: Dir) -> Option<&'static [(u16, u8)]> {
    let t = match dir { Dir::ToScanner => SEND_LAYOUTS, Dir::FromScanner => RECV_LAYOUTS };
    t.iter().find(|(e, _)| *e == ec).map(|(_, l)| *l)
}

/// Swap every known field in place (LE<->BE; the operation is its own inverse).
/// Returns false if the ec has no known layout (payload untouched).
pub fn swap_in_place(ec: u16, dir: Dir, buf: &mut [u8]) -> bool {
    let Some(l) = layout(ec, dir) else { return false };
    for &(off, w) in l {
        let (o, w) = (off as usize, w as usize);
        if o + w <= buf.len() { buf[o..o + w].reverse(); }
    }
    true
}

/// Big-endian payload writer.
#[derive(Default, Debug, Clone)]
pub struct Builder { pub buf: Vec<u8> }
impl Builder {
    pub fn new(src: u16, dst: u16) -> Self { let mut b = Self::default(); b.u16(src).u16(dst); b }
    pub fn u16(&mut self, v: u16) -> &mut Self { self.buf.extend_from_slice(&v.to_be_bytes()); self }
    pub fn u32(&mut self, v: u32) -> &mut Self { self.buf.extend_from_slice(&v.to_be_bytes()); self }
    pub fn i32(&mut self, v: i32) -> &mut Self { self.u32(v as u32) }
    pub fn bytes(&mut self, b: &[u8]) -> &mut Self { self.buf.extend_from_slice(b); self }
    pub fn pad_to(&mut self, n: usize) -> &mut Self { if self.buf.len() < n { self.buf.resize(n, 0); } self }
    pub fn finish(&self) -> Vec<u8> { self.buf.clone() }
}

/// Big-endian reader.
pub struct Reader<'a> { pub b: &'a [u8] }
impl<'a> Reader<'a> {
    pub fn u16(&self, o: usize) -> Option<u16> { self.b.get(o..o + 2).map(|s| u16::from_be_bytes([s[0], s[1]])) }
    pub fn u32(&self, o: usize) -> Option<u32> { self.b.get(o..o + 4).map(|s| u32::from_be_bytes([s[0], s[1], s[2], s[3]])) }
    pub fn i32(&self, o: usize) -> Option<i32> { self.u32(o).map(|v| v as i32) }
}

/// FINESCAN_EXECUTION (0x3110, 100 bytes) field offsets in the payload. [CODE] fw
/// Gsgb_RcvSpReq_FINESCAN_EXECUTION 0x7001c + Gsgb_SetSpReq_FINESCAN_EXECUTION 0x70120.
/// Names are [ESTIMATE] unless stated.
pub mod finescan {
    /// Frame (koma) number; -1 -> slot 98, -2 -> slot 99. [CODE]
    pub const FRAME: usize = 0x08;
    /// Flag word; bits 0x400/0x800/0x1000/0x2000 select mode 0/1/2/3 (DAT_0031bf80). [CODE] meaning UNKNOWN (resolution/scan-mode? [ESTIMATE])
    pub const MODE_FLAGS: usize = 0x0c;
    /// u32 -> DAT_0031a3a8. [CODE]
    pub const F10: usize = 0x10;
    /// Four u32 -> DAT_0031bf6c..72 (rectangle? [ESTIMATE]). [CODE]
    pub const RECT_A: usize = 0x14;
    /// Value 1/2/3 -> DAT_0031a3aa 0/1/2. [CODE]
    pub const SEL_24: usize = 0x24;
    /// Four u32 -> DAT_0031bf9e/9c/9a/98 (second rectangle? [ESTIMATE]). [CODE]
    pub const RECT_B: usize = 0x28;
    pub const F3C: usize = 0x3c;
    pub const F40: usize = 0x40;
    /// u32 copied to frame table +0x1c (then sk0). [CODE]
    pub const F44: usize = 0x44;
    pub const F48: usize = 0x48;
    pub const F4C: usize = 0x4c;
    pub const F50: usize = 0x50;
    pub const F54: usize = 0x54;
    pub const F58: usize = 0x58;
    /// Sub-slot (0/1) in the per-frame table (2 x 0x298 per frame). [CODE]
    pub const SUBSLOT: usize = 0x60;
    pub const LEN: usize = 100;
}

/// PRESCAN_EXECUTION (0x310c, 0x40 bytes). [CODE] ScanMain FUN_0041d430 (builder) + fw 0x6fde0 (parser).
pub mod prescan {
    pub const SRC: usize = 0x00; // 0x3101
    pub const DST: usize = 0x02; // 0x3201
    /// ScanMain puVar1[0]; not read by fw parser. [CODE]
    pub const F04: usize = 0x04;
    /// ScanMain puVar1[0x12] -> fw DAT_0031bfa2 (same global AF_EXECUTION writes from its +0x0c). [CODE]
    pub const F08: usize = 0x08;
    /// ScanMain puVar1[1..4] -> fw DAT_0031bf54..5a. [CODE]
    pub const F0C_4X: usize = 0x0c;
    /// ScanMain puVar1[9..12] -> fw DAT_0031bf5c..62. [CODE]
    pub const F1C_4X: usize = 0x1c;
    /// `(g_499b18 << 5) | g_499b64` -> fw DAT_0031bf0a. [CODE] semantics UNKNOWN
    pub const PACKED_2C: usize = 0x2c;
    /// From a ScanCond object (+0x24..+0x30) -> fw DAT_0031bf64..6a. [CODE]
    pub const F30_4X: usize = 0x30;
    pub const LEN: usize = 0x40;
}
