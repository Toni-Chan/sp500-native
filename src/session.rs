//! Host-side lch link and EDB client on top of a `Transport`.
use crate::edb::{self, Edb};
use crate::lch::{self, LchHeader, LchType, Wire};
use crate::transport::{Pipe, Transport};
use crate::{ids, Error, Result};
use std::collections::VecDeque;

/// Default timeouts. [CODE] LukeUsbDp reader uses INFINITE on pipe 3; we use finite values. [ESTIMATE]
pub const MSG_TIMEOUT_MS: u32 = 5000;

pub struct LchLink<T: Transport> {
    pub t: T,
    seq: [u8; 4],
    pending: [VecDeque<Vec<u8>>; 4],
    speed_mbps: u32,
}

impl<T: Transport> LchLink<T> {
    pub fn new(t: T) -> Self { Self { t, seq: [0; 4], pending: Default::default(), speed_mbps: 480 } }

    pub fn send(&mut self, lch: u8, payload: &[u8]) -> Result<()> {
        let seq = self.seq[lch as usize];
        self.seq[lch as usize] = seq.wrapping_add(1);
        for w in lch::plan_write(lch, seq, payload)? {
            match w {
                Wire::MsgOut(b) => { self.t.write(Pipe::MsgOut, &b, MSG_TIMEOUT_MS)?; }
                Wire::DataOut(b) => { self.t.write(Pipe::DataOut, &b, lch::large_read_timeout_ms(b.len() as u32, self.speed_mbps))?; }
                Wire::AwaitAck { lch, seq } => self.await_ack(lch, seq)?,
            }
        }
        Ok(())
    }

    fn await_ack(&mut self, lch: u8, seq: u8) -> Result<()> {
        loop {
            let (h, body) = self.read_one()?;
            match h.kind {
                LchType::Ack | LchType::AckShort if h.lch == lch && h.seq == seq => {
                    return if h.kind == LchType::AckShort { Err(Error::Device(lch::err::NAK_SHORT)) } else { Ok(()) };
                }
                LchType::Ack | LchType::AckShort => return Err(Error::BadHeader("ack for wrong lch/seq")),
                _ => { if let Some(b) = body { self.pending[h.lch as usize].push_back(b); } }
            }
        }
    }

    /// Read one header (+inline or large payload). Acks incoming data automatically.
    fn read_one(&mut self) -> Result<(LchHeader, Option<Vec<u8>>)> {
        let raw = self.t.read(Pipe::MsgIn, lch::MSG_IN_BUF, MSG_TIMEOUT_MS)?;
        let h = LchHeader::decode(&raw)?;
        match h.kind {
            LchType::Inline => {
                let body = raw[lch::HEADER_LEN..].to_vec();
                if body.len() != h.len as usize { return Err(Error::Short { need: h.len as usize, got: body.len() }); }
                self.t.write(Pipe::MsgOut, &lch::ack_for(&h, h.len), MSG_TIMEOUT_MS)?;
                Ok((h, Some(body)))
            }
            LchType::LargeAnnounce => {
                self.t.write(Pipe::MsgOut, &lch::ack_for(&h, h.len), MSG_TIMEOUT_MS)?;
                let mut body = Vec::with_capacity(h.len as usize);
                let to = lch::large_read_timeout_ms(h.len, self.speed_mbps);
                while body.len() < h.len as usize {
                    let want = (h.len as usize - body.len()).min(lch::LARGE_CHUNK);
                    let chunk = self.t.read(Pipe::DataIn, want, to)?;
                    if chunk.is_empty() { return Err(Error::Short { need: h.len as usize, got: body.len() }); }
                    body.extend_from_slice(&chunk);
                }
                Ok((h, Some(body)))
            }
            _ => Ok((h, None)),
        }
    }

    pub fn recv(&mut self, lch: u8) -> Result<Vec<u8>> {
        loop {
            if let Some(b) = self.pending[lch as usize].pop_front() { return Ok(b); }
            let (h, body) = self.read_one()?;
            if let Some(b) = body { self.pending[h.lch as usize].push_back(b); }
        }
    }
}

/// EDB client: sends requests as `PC_SCANMAIN` to `GMB_MAIN` on lch 0 and collects replies.
pub struct EdbClient<T: Transport> { pub link: LchLink<T>, pub inbox: VecDeque<Edb>, pub sid: u16 }

impl<T: Transport> EdbClient<T> {
    pub fn new(t: T) -> Self { Self { link: LchLink::new(t), inbox: VecDeque::new(), sid: ids::oid::PC_SCANMAIN } }

    pub fn send(&mut self, did: u16, ec: u16, payload: Vec<u8>) -> Result<()> {
        let e = Edb::new(self.sid, did, ec, payload);
        self.link.send(ids::lch_index::EDB, &e.encode()?)
    }
    pub fn recv(&mut self) -> Result<Edb> { Edb::decode(&self.link.recv(ids::lch_index::EDB)?) }

    /// Send a request and wait for `req|0x4000`, queueing indications in `inbox`.
    pub fn request(&mut self, did: u16, ec: u16, payload: Vec<u8>) -> Result<Edb> {
        self.send(did, ec, payload)?;
        let want = edb::response_ec(ec);
        for _ in 0..64 {
            let e = self.recv()?;
            if e.ec == want { return Ok(e); }
            self.inbox.push_back(e);
        }
        Err(Error::Timeout)
    }
}
