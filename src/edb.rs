//! nn-system "EDB" messages (Fuji nn system v2.1) carried on lch 0.
//!
//! Wire: `u16 sid, u16 did, u16 ec, u16 len` big-endian, then `len` payload bytes,
//! total padded to a multiple of 4: `(len + 0xb) & !3`. [CODE] fw myDevWrite 0x29b40;
//! PC nnSystem_PC FUN_0040aaf0 byte-swaps the 8-byte header (FUN_0040a280) before LUKE_USBLchWrite.
//! Payload is *not* swapped by the gateway; ScanMain swaps per-EC (see `payload`). [CODE]
use crate::{Error, Result};

pub const HEADER_LEN: usize = 8;
/// Max EDB bytes the fw gateway reads per message. [CODE] argwUsbGway_receive 0x296e0 (0x1000).
pub const MAX_EDB: usize = 0x1000;

/// Response flag: reply ec = `(req & 0x3fff) | 0x4000`. [CODE] fw repedb.
pub const EC_RESPONSE: u16 = 0x4000;
/// Indication class: `(ec & 0xc000) == 0x8000`. [CODE] fw + PC FUN_0040a2b0.
pub const EC_IND_MASK: u16 = 0xc000;
pub const EC_IND: u16 = 0x8000;

pub fn response_ec(req: u16) -> u16 { (req & 0x3fff) | EC_RESPONSE }
pub fn is_indication(ec: u16) -> bool { ec & EC_IND_MASK == EC_IND }
pub fn is_response(ec: u16) -> bool { ec & EC_IND_MASK == EC_RESPONSE }

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Edb { pub sid: u16, pub did: u16, pub ec: u16, pub payload: Vec<u8> }

impl Edb {
    pub fn new(sid: u16, did: u16, ec: u16, payload: Vec<u8>) -> Self { Self { sid, did, ec, payload } }
    pub fn wire_len(&self) -> usize { (self.payload.len() + 0xb) & !3 }
    pub fn encode(&self) -> Result<Vec<u8>> {
        if self.payload.len() > MAX_EDB - HEADER_LEN { return Err(Error::TooLarge(self.payload.len())); }
        let mut v = Vec::with_capacity(self.wire_len());
        for x in [self.sid, self.did, self.ec, self.payload.len() as u16] { v.extend_from_slice(&x.to_be_bytes()); }
        v.extend_from_slice(&self.payload);
        v.resize(self.wire_len(), 0);
        Ok(v)
    }
    pub fn decode(b: &[u8]) -> Result<Self> {
        if b.len() < HEADER_LEN { return Err(Error::Short { need: HEADER_LEN, got: b.len() }); }
        let r = |i: usize| u16::from_be_bytes([b[i], b[i + 1]]);
        let len = r(6) as usize;
        if b.len() < HEADER_LEN + len { return Err(Error::Short { need: HEADER_LEN + len, got: b.len() }); }
        Ok(Self { sid: r(0), did: r(2), ec: r(4), payload: b[8..8 + len].to_vec() })
    }
}
