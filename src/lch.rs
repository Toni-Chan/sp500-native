//! Logical-channel (lch) framing used by LukeUsbDp.exe (PC) and gCtlUsbTask (fw 0x23be4).
//!
//! Every message on pipe 2 (EP 0x03) / pipe 3 (EP 0x84) starts with an 8-byte header:
//! `[lch, type, seq, 0, len_be32]`. [CODE] LukeUsbDp FUN_00401bb0 (write), FUN_00401f90 (read).
use crate::{Error, Result};

pub const HEADER_LEN: usize = 8;
/// Max payload carried inline in a type-1 message (header+payload in one transfer). [CODE]
pub const MAX_INLINE: usize = 0x1000;
/// Reader buffer on pipe 3 (header + inline payload). [CODE] FUN_004029a0 reads 0x1008.
pub const MSG_IN_BUF: usize = 0x1008;
/// Max logical message length. [CODE] FUN_00401bb0 rejects > 0x2000000.
pub const MAX_MESSAGE: usize = 0x200_0000;
/// Large payloads are read from pipe 1 in chunks of this size. [CODE] FUN_00401f90.
pub const LARGE_CHUNK: usize = 0x10_0000;
/// Number of logical channels. [CODE] both sides.
pub const NUM_LCH: u8 = 4;

#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LchType {
    /// Inline data: payload follows header in the same transfer. [CODE]
    Inline = 1,
    /// Large-data announce: payload follows on the data pipe after an ack. [CODE]
    LargeAnnounce = 2,
    /// Ack: receiver accepted `len` bytes. [CODE]
    Ack = 3,
    /// Ack, receiver buffer smaller than message (truncated); PC maps to 0x21200014. [CODE]
    AckShort = 4,
    /// Internal "waiting" state in LukeUsbDp. [CODE] never seen on wire? [ESTIMATE]
    Waiting = 5,
    /// Present in LukeUsbDp switch; meaning UNKNOWN. [CODE]
    Type6 = 6,
}
impl LchType {
    pub fn from_u8(v: u8) -> Option<Self> {
        Some(match v { 1 => Self::Inline, 2 => Self::LargeAnnounce, 3 => Self::Ack, 4 => Self::AckShort,
                       5 => Self::Waiting, 6 => Self::Type6, _ => return None })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LchHeader { pub lch: u8, pub kind: LchType, pub seq: u8, pub len: u32 }

impl LchHeader {
    pub fn encode(&self) -> [u8; HEADER_LEN] {
        let l = self.len.to_be_bytes();
        [self.lch, self.kind as u8, self.seq, 0, l[0], l[1], l[2], l[3]]
    }
    pub fn decode(b: &[u8]) -> Result<Self> {
        if b.len() < HEADER_LEN { return Err(Error::Short { need: HEADER_LEN, got: b.len() }); }
        if b[0] >= NUM_LCH { return Err(Error::BadHeader("lch index >= 4")); }
        let kind = LchType::from_u8(b[1]).ok_or(Error::BadHeader("unknown lch type"))?;
        Ok(Self { lch: b[0], kind, seq: b[2], len: u32::from_be_bytes([b[4], b[5], b[6], b[7]]) })
    }
}

/// One USB transfer the sender must perform, in order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Wire {
    /// Bulk OUT on pipe 2 (EP 0x03).
    MsgOut(Vec<u8>),
    /// Wait for an ack header on pipe 3 (EP 0x84) with this lch/seq.
    AwaitAck { lch: u8, seq: u8 },
    /// Bulk OUT on pipe 0 (EP 0x01).
    DataOut(Vec<u8>),
}

/// Plan the transfers for writing `payload` on `lch` with sequence `seq`. [CODE] FUN_00401bb0.
pub fn plan_write(lch: u8, seq: u8, payload: &[u8]) -> Result<Vec<Wire>> {
    if lch >= NUM_LCH { return Err(Error::BadHeader("lch")); }
    if payload.len() > MAX_MESSAGE { return Err(Error::TooLarge(payload.len())); }
    let len = payload.len() as u32;
    if payload.len() <= MAX_INLINE {
        let mut m = LchHeader { lch, kind: LchType::Inline, seq, len }.encode().to_vec();
        m.extend_from_slice(payload);
        Ok(vec![Wire::MsgOut(m), Wire::AwaitAck { lch, seq }])
    } else {
        Ok(vec![
            Wire::MsgOut(LchHeader { lch, kind: LchType::LargeAnnounce, seq, len }.encode().to_vec()),
            Wire::AwaitAck { lch, seq },
            Wire::DataOut(payload.to_vec()),
        ])
    }
}

/// Build the ack the receiver sends for a received header. [CODE] FUN_00401f90 echoes length;
/// type 4 when the receiver buffer is smaller.
pub fn ack_for(h: &LchHeader, accepted: u32) -> [u8; HEADER_LEN] {
    let kind = if accepted < h.len { LchType::AckShort } else { LchType::Ack };
    LchHeader { lch: h.lch, kind, seq: h.seq, len: accepted }.encode()
}

/// Read timeout LukeUsbDp uses for a large IN transfer (ms). [CODE] FUN_00401f90:
/// `len / ((speed*0x4000)/480) + 0x1450` with speed = 480 (HS) or 12 (FS).
pub fn large_read_timeout_ms(len: u32, speed_mbps: u32) -> u32 {
    let div = (speed_mbps * 0x4000) / 480;
    len / div.max(1) + 0x1450
}

/// PC-side LukeUsbApi error codes. [CODE] LukeUsbDp/LukeUsbApi.
pub mod err {
    pub const BAD_LCH: u32 = 0x2120_0001;
    pub const ALREADY_OPEN: u32 = 0x2120_0003;
    pub const DISCONNECTED: u32 = 0x2120_0004;
    pub const NOT_OPEN: u32 = 0x2120_0005;
    pub const SHORT_READ: u32 = 0x2120_0009;
    pub const CANCEL: u32 = 0x2120_000c;
    pub const TIMEOUT: u32 = 0x2120_000d;
    pub const NAK_SHORT: u32 = 0x2120_0014;
    pub const PARAM: u32 = 0x2120_0016;
    /// Logged when the link is not High-Speed. [CODE] FUN_00401740.
    pub const NOT_HIGH_SPEED_LOG: u32 = 0x1c26;
}
