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

/// Oid used as sid for route messages: the nn router object 0x0002, which exists on every node.
/// [CODE] fw router sends its 0x9020/0x9021 as sid 0x0002 (fw 0xc21d4/0xc2724); [DATA] first
/// hardware run: scanner announce arrived as 0002 -> 3053. The device gateway ignores sid/did of
/// 0x1020/0x1021 (argwUsbGway_receive 0x296e0) [CODE].
pub const PC_ROUTER_OID: u16 = crate::nn::ROUTER;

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
    /// 0x8020 send errors received (also delivered as EDBs).
    pub send_errors: Vec<crate::nn::SendError>,
    /// How often the scanner asked for each oid we do not host.
    pub unanswered_resolves: std::collections::BTreeMap<u16, u32>,
    /// Result of the read-only loader query 0x1090 (for stage inference).
    pub loader_query: crate::nn::LoaderQuery,
    /// Scanner lch sequence number of the first scanner message seen (continues across host sessions) [DATA].
    pub scanner_seq: Option<u8>,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LoaderOutcome { Info(crate::nn::LoaderInfo), NoRoute, NoAnswer }

impl<T: Transport> EdbClient<T> {
    pub fn new(t: T) -> Self { Self::with(t, Policy { allow_hw: true, dry_run: false, allow_boot: true }, CaptureLog::memory()) }
    pub fn with(t: T, policy: Policy, log: CaptureLog) -> Self {
        Self { link: LchLink::new(t), inbox: VecDeque::new(), sid: ids::oid::PC_SCANMAIN, policy, log,
               remote_oids: vec![], local_oids: vec![ids::oid::PC_SCANMAIN], send_errors: vec![], unanswered_resolves: Default::default(), loader_query: Default::default(), scanner_seq: None }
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

    fn u16_list(p: &[u8]) -> Vec<u16> { crate::nn::u16_list(p) }

    /// Handle routing traffic; returns true if consumed.
    /// Resolve (0x1020/0x9020): answer 0x9021 {oid,0} (0002 -> 1053) for every oid we host; a
    /// request for 0xffff means "announce everything". Oids we do not host get no answer, exactly
    /// like the fw router with no other gateway (fw FUN_000c2418) [CODE]. 0x1021 is the PC RTC
    /// master the scanner's rtcsrv (-master=0x1021) looks for; we do not provide it [CODE].
    fn infra(&mut self, e: &Edb) -> Result<bool> {
        let base = if edb::is_indication(e.ec) { e.ec & 0x3fff } else { e.ec };
        match base {
            0x1020 => {
                let want = Self::u16_list(&e.payload);
                for o in want {
                    if o == 0xffff {
                        self.log.note("scanner asks for a full route announcement");
                        for l in self.local_oids.clone() { self.notify_route(l)?; }
                    } else if self.local_oids.contains(&o) {
                        self.log.note(format!("scanner asks route for {o:04x} ({}): answering 0x9021 {{{o:04x},0}}", crate::nn::name(o)));
                        self.notify_route(o)?;
                    } else {
                        let n = self.unanswered_resolves.entry(o).or_insert(0);
                        *n += 1;
                        if *n == 1 || *n % 10 == 0 {
                            let why = if o == crate::nn::pc::RTCSRV { "PC RTC master; the scanner's rtcsrv slave polls for it to sync its clock. Not provided by sp500-native (harmless)" }
                                      else if (0x1000..0x2000).contains(&o) { "a legacy PC-side object we do not implement" } else { "not a host object" };
                            self.log.note(format!("scanner asks route for {o:04x} ({}) x{n}: not answered - {why}", crate::nn::name(o)));
                        }
                    }
                }
                Ok(true)
            }
            0x1021 => {
                for o in Self::u16_list(&e.payload) { if !self.remote_oids.contains(&o) { self.remote_oids.push(o); } }
                if let Some(d) = crate::nn::describe_edb(e.sid, e.did, e.ec, &e.payload) { self.log.note(d); }
                self.log.note(format!("scanner stage now: {:?}; known scanner oids {:04x?}", crate::nn::stage(&self.remote_oids), self.remote_oids));
                Ok(true)
            }
            _ => {
                if e.ec == ec::NN_SEND_ERROR {
                    if let Some(se) = crate::nn::SendError::decode(e.sid, e.did, &e.payload) {
                        self.log.note(se.describe());
                        self.send_errors.push(se);
                    }
                }
                Ok(false)
            }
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
            if e.ec == ec::NN_SEND_ERROR {
                if let Some(se) = crate::nn::SendError::decode(e.sid, e.did, &e.payload) {
                    if se.ec == ec_ && se.unreachable == did { return Err(Error::Undeliverable { did, ec: ec_, reason: se.reason }); }
                }
            }
            self.inbox.push_back(e);
        }
    }
    /// Read-only loader query 0x1090 -> loader_load 0x3030; reply 0x5090 (100 bytes). [CODE]
    /// Stage evidence gathered so far (announced/answered objects + loader query result).
    pub fn evidence(&self) -> crate::nn::StageEvidence {
        crate::nn::StageEvidence { remote_oids: self.remote_oids.clone(), loader_query: self.loader_query }
    }
    /// Route resolve for several oids in one 0x9020 (0-terminated list). 0xffff = "announce all" [CODE fw 0xc2418].
    pub fn resolve_routes(&mut self, oids: &[u16]) -> Result<()> {
        self.raw_send(Edb::new(PC_ROUTER_OID, ids::oid::PC_USBGWAY, ec::NN_RESOLVE_ROUTE_IND, crate::nn::encode_list(oids)))
    }

    pub fn loader_info(&mut self, timeout_ms: u32) -> Result<crate::nn::LoaderInfo> {
        match self.loader_probe(timeout_ms)? {
            LoaderOutcome::Info(li) => Ok(li),
            LoaderOutcome::NoRoute => Err(Error::Undeliverable { did: ids::oid::LOADER_LOAD, ec: ec::LDR_1090, reason: 1 }),
            LoaderOutcome::NoAnswer => Err(Error::Timeout),
        }
    }
    /// Read-only loader query 0x1090 -> loader_load 0x3030, classified for stage detection.
    pub fn loader_probe(&mut self, timeout_ms: u32) -> Result<LoaderOutcome> {
        use crate::nn::LoaderQuery;
        let r = match self.request_timeout(ids::oid::LOADER_LOAD, ec::LDR_1090, vec![], timeout_ms) {
            Ok(r) => r,
            Err(Error::Undeliverable { .. }) => { self.loader_query = LoaderQuery::NoRoute; return Ok(LoaderOutcome::NoRoute); }
            Err(Error::Timeout) => { self.loader_query = LoaderQuery::NoAnswer; return Ok(LoaderOutcome::NoAnswer); }
            Err(e) => return Err(e),
        };
        self.log.note(format!("0x5090 loader info payload ({} bytes): {}", r.payload.len(), crate::capture::hex(&r.payload)));
        match crate::nn::LoaderInfo::decode(&r.payload) {
            Some(li) => { self.loader_query = LoaderQuery::Replied; Ok(LoaderOutcome::Info(li)) }
            None => Err(Error::Short { need: 4, got: r.payload.len() }),
        }
    }
    /// Start the application firmware: 0x1077 -> loader_boot 0x3031 (len 0), what ScanMain sends when
    /// the loader reports mode 0 and versions match [CODE ScanMain FUN_0043f9d0]. loader_boot then
    /// asks loader_load for startupTarget (0x1071 {1}), which replies, sleeps 700 ms, calls
    /// FUN_00025e78(0) and jumps to the application [CODE fw 0x2f194/0x32d8c]. The USB device is
    /// expected to drop and re-enumerate [ESTIMATE]. Gated by Policy::allow_boot.
    pub fn start_application(&mut self, timeout_ms: u32) -> Result<Option<Edb>> {
        match self.request_timeout(ids::oid::LOADER_BOOT, ec::LDR_1077, vec![], timeout_ms) {
            Ok(e) => Ok(Some(e)),
            Err(Error::Timeout) => Ok(None),
            Err(e) => Err(e),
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
