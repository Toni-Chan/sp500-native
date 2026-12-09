//! Host-side lch link and EDB client on top of a `Transport`.
use crate::capture::CaptureLog;
use crate::edb::{self, Edb};
use crate::lch::{self, LchHeader, LchType, Wire};
use crate::safety::Policy;
use crate::transport::{Pipe, Transport};
use crate::{ec, ids, Error, Result};
use std::collections::VecDeque;
use std::time::{Duration, Instant};

/// Default per-transfer timeout. LukeUsbDp's pipe-3 reader uses INFINITE [CODE]; we bound it. [ESTIMATE]
pub const MSG_TIMEOUT_MS: u32 = 3000;

pub struct LchLink<T: Transport> {
    pub t: T,
    seq: [u8; 4],
    pending: [VecDeque<Vec<u8>>; 4],
    speed_mbps: u32,
    pub msg_timeout_ms: u32,
}

impl<T: Transport> LchLink<T> {
    pub fn new(t: T) -> Self { Self { t, seq: [0; 4], pending: Default::default(), speed_mbps: 480, msg_timeout_ms: MSG_TIMEOUT_MS } }

    pub fn send(&mut self, lch: u8, payload: &[u8]) -> Result<()> {
        let seq = self.seq[lch as usize];
        self.seq[lch as usize] = seq.wrapping_add(1);
        for w in lch::plan_write(lch, seq, payload)? {
            match w {
                Wire::MsgOut(b) => { self.t.write(Pipe::MsgOut, &b, self.msg_timeout_ms)?; }
                Wire::DataOut(b) => { self.t.write(Pipe::DataOut, &b, lch::large_read_timeout_ms(b.len() as u32, self.speed_mbps))?; }
                Wire::AwaitAck { lch, seq } => self.await_ack(lch, seq)?,
            }
        }
        Ok(())
    }

    fn await_ack(&mut self, lch: u8, seq: u8) -> Result<()> {
        let deadline = Instant::now() + Duration::from_millis(self.msg_timeout_ms as u64);
        loop {
            if Instant::now() > deadline { return Err(Error::Timeout); }
            let (h, body) = self.read_one(self.msg_timeout_ms)?;
            match h.kind {
                LchType::Ack | LchType::AckShort if h.lch == lch && h.seq == seq => {
                    return if h.kind == LchType::AckShort { Err(Error::Device(lch::err::NAK_SHORT)) } else { Ok(()) };
                }
                LchType::Ack | LchType::AckShort => continue, // stray ack: ignore (logged by transport)
                _ => { if let Some(b) = body { self.pending[h.lch as usize].push_back(b); } }
            }
        }
    }

    /// Read one header (+inline or large payload). Acks incoming data automatically.
    fn read_one(&mut self, timeout_ms: u32) -> Result<(LchHeader, Option<Vec<u8>>)> {
        let raw = self.t.read(Pipe::MsgIn, lch::MSG_IN_BUF, timeout_ms)?;
        let h = LchHeader::decode(&raw)?;
        match h.kind {
            LchType::Inline => {
                let body = raw[lch::HEADER_LEN..].to_vec();
                if body.len() < h.len as usize { return Err(Error::Short { need: h.len as usize, got: body.len() }); }
                self.t.write(Pipe::MsgOut, &lch::ack_for(&h, h.len), self.msg_timeout_ms)?;
                Ok((h, Some(body[..h.len as usize].to_vec())))
            }
            LchType::LargeAnnounce => {
                self.t.write(Pipe::MsgOut, &lch::ack_for(&h, h.len), self.msg_timeout_ms)?;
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

    /// Receive the next message on `lch`, waiting at most `timeout_ms`.
    pub fn recv_timeout(&mut self, lch: u8, timeout_ms: u32) -> Result<Vec<u8>> {
        let deadline = Instant::now() + Duration::from_millis(timeout_ms as u64);
        loop {
            if let Some(b) = self.pending[lch as usize].pop_front() { return Ok(b); }
            let left = deadline.saturating_duration_since(Instant::now()).as_millis() as u32;
            if left == 0 { return Err(Error::Timeout); }
            let (h, body) = self.read_one(left.min(500))
                .or_else(|e| if e == Error::Timeout { Ok((LchHeader { lch: 0xff, kind: LchType::Waiting, seq: 0, len: 0 }, None)) } else { Err(e) })?;
            if let Some(b) = body { self.pending[h.lch as usize].push_back(b); }
        }
    }
    pub fn recv(&mut self, lch: u8) -> Result<Vec<u8>> { self.recv_timeout(lch, self.msg_timeout_ms) }
    /// Messages already received on a channel without blocking.
    pub fn take_pending(&mut self, lch: u8) -> Option<Vec<u8>> { self.pending[lch as usize].pop_front() }
}

/// Oid the PC nn router uses as sid for route messages. [ESTIMATE]; the fw uses oid 2 for its
/// router (nnRoute_resolveRoute sedb(.., 2, 0x9010, ..) at fw 0xc2be8) and the device gateway does
/// not look at sid/did of 0x1020/0x1021 (argwUsbGway_receive 0x296e0) [CODE].
pub const PC_ROUTER_OID: u16 = 0x0002;

/// EDB client: sends requests as `PC_SCANMAIN` to `GMB_MAIN` on lch 0, answers routing messages,
/// enforces the safety policy, and collects indications in `inbox`.
pub struct EdbClient<T: Transport> {
    pub link: LchLink<T>,
    pub inbox: VecDeque<Edb>,
    pub sid: u16,
    pub policy: Policy,
    pub log: CaptureLog,
    /// Remote oids announced by the scanner (0x1021/0x9021 notify).
    pub remote_oids: Vec<u16>,
    /// Local oids we announce and answer resolves for.
    pub local_oids: Vec<u16>,
}

impl<T: Transport> EdbClient<T> {
    pub fn new(t: T) -> Self { Self::with(t, Policy { allow_hw: true, dry_run: false }, CaptureLog::memory()) }
    pub fn with(t: T, policy: Policy, log: CaptureLog) -> Self {
        Self { link: LchLink::new(t), inbox: VecDeque::new(), sid: ids::oid::PC_SCANMAIN, policy, log,
               remote_oids: vec![], local_oids: vec![ids::oid::PC_SCANMAIN] }
    }

    fn raw_send(&mut self, e: Edb) -> Result<()> {
        if self.policy.dry_run {
            self.log.note(format!("DRY-RUN would send EDB {:04x}->{:04x} ec={:04x} {} payload={}", e.sid, e.did, e.ec, ec::name(e.ec), crate::capture::hex(&e.payload)));
            return Ok(());
        }
        self.link.send(ids::lch_index::EDB, &e.encode()?)
    }

    pub fn send(&mut self, did: u16, ec_: u16, payload: Vec<u8>) -> Result<()> {
        self.policy.check(ec_).map_err(Error::Refused)?;
        let e = Edb::new(self.sid, did, ec_, payload);
        self.raw_send(e)
    }

    /// Route notify: "oid X is reachable through this link". Payload = BE u16 list, 0-terminated,
    /// exactly as nnSystem_PC sends it ({oid, 0}, 4 bytes, ec 0x9021) [CODE nnSystem_PC 0x4073xx +
    /// FUN_0040a2f0 u16 swap]; sid/did [ESTIMATE].
    pub fn notify_route(&mut self, oid: u16) -> Result<()> {
        let p = [oid.to_be_bytes(), 0u16.to_be_bytes()].concat();
        self.raw_send(Edb::new(PC_ROUTER_OID, ids::oid::PC_USBGWAY, ec::NN_NOTIFY_ROUTE_IND, p))
    }
    /// Route resolve: "who has oid X?". Same encoding with ec 0x9020 [CODE]; the device gateway maps
    /// it to nnRoute_resolveRoute [CODE fw 0x296e0]; a 0x9021/0x1021 notify back is [ESTIMATE].
    pub fn resolve_route(&mut self, oid: u16) -> Result<()> {
        let p = [oid.to_be_bytes(), 0u16.to_be_bytes()].concat();
        self.raw_send(Edb::new(PC_ROUTER_OID, ids::oid::PC_USBGWAY, ec::NN_RESOLVE_ROUTE_IND, p))
    }

    fn u16_list(p: &[u8]) -> Vec<u16> {
        p.chunks_exact(2).map(|c| u16::from_be_bytes([c[0], c[1]])).take_while(|&x| x != 0).collect()
    }

    /// Handle routing traffic; returns true if consumed.
    fn infra(&mut self, e: &Edb) -> Result<bool> {
        let base = if edb::is_indication(e.ec) { e.ec & 0x3fff } else { e.ec };
        match base {
            0x1020 => {
                let want = Self::u16_list(&e.payload);
                self.log.note(format!("scanner asks route for {want:04x?}"));
                for o in want { if self.local_oids.contains(&o) { self.notify_route(o)?; } }
                Ok(true)
            }
            0x1021 => {
                for o in Self::u16_list(&e.payload) { if !self.remote_oids.contains(&o) { self.remote_oids.push(o); } }
                self.log.note(format!("scanner announced oids {:04x?}", self.remote_oids));
                Ok(true)
            }
            _ => Ok(false),
        }
    }

    /// Next non-routing EDB, or Timeout.
    pub fn recv_timeout(&mut self, timeout_ms: u32) -> Result<Edb> {
        let deadline = Instant::now() + Duration::from_millis(timeout_ms as u64);
        loop {
            let left = deadline.saturating_duration_since(Instant::now()).as_millis() as u32;
            if left == 0 { return Err(Error::Timeout); }
            let e = Edb::decode(&self.link.recv_timeout(ids::lch_index::EDB, left)?)?;
            if !self.infra(&e)? { return Ok(e); }
        }
    }
    pub fn recv(&mut self) -> Result<Edb> { self.recv_timeout(self.link.msg_timeout_ms) }

    /// Listen passively, collecting everything into `inbox`; returns how many EDBs arrived.
    pub fn listen(&mut self, ms: u32) -> Result<usize> {
        let deadline = Instant::now() + Duration::from_millis(ms as u64);
        let mut n = 0;
        loop {
            let left = deadline.saturating_duration_since(Instant::now()).as_millis() as u32;
            if left == 0 { return Ok(n); }
            match self.recv_timeout(left) { Ok(e) => { n += 1; self.inbox.push_back(e); } Err(Error::Timeout) => return Ok(n), Err(e) => return Err(e) }
        }
    }

    /// Send a request and wait up to `timeout_ms` for `req|0x4000`; other EDBs go to `inbox`.
    pub fn request_timeout(&mut self, did: u16, ec_: u16, payload: Vec<u8>, timeout_ms: u32) -> Result<Edb> {
        self.send(did, ec_, payload)?;
        if self.policy.dry_run { return Err(Error::Refused("dry-run: nothing sent".into())); }
        let want = edb::response_ec(ec_);
        let deadline = Instant::now() + Duration::from_millis(timeout_ms as u64);
        loop {
            let left = deadline.saturating_duration_since(Instant::now()).as_millis() as u32;
            if left == 0 { return Err(Error::Timeout); }
            let e = self.recv_timeout(left)?;
            if e.ec == want { return Ok(e); }
            self.inbox.push_back(e);
        }
    }
    pub fn request(&mut self, did: u16, ec_: u16, payload: Vec<u8>) -> Result<Edb> {
        let t = self.link.msg_timeout_ms.max(5000);
        self.request_timeout(did, ec_, payload, t)
    }
}

impl Transport for Box<dyn Transport + Send> {
    fn write(&mut self, p: Pipe, d: &[u8], t: u32) -> Result<usize> { (**self).write(p, d, t) }
    fn read(&mut self, p: Pipe, m: usize, t: u32) -> Result<Vec<u8>> { (**self).read(p, m, t) }
}
