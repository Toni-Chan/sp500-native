//! Host-side lch link and EDB client on top of a `Transport`.
use crate::capture::CaptureLog;
use crate::edb::{self, Edb};
use crate::lch::{self, LchHeader, LchType, Wire};
use crate::safety::Policy;
use crate::transport::{Pipe, Transport};
use crate::{dtm, ec, ids, Error, Result};
use std::collections::VecDeque;
use std::time::{Duration, Instant};

/// Default per-transfer timeout. LukeUsbDp's pipe-3 reader uses INFINITE [CODE]; we bound it. [ESTIMATE]
pub const MSG_TIMEOUT_MS: u32 = 5000;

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
            let left = deadline.saturating_duration_since(Instant::now()).as_millis() as u32;
            if left == 0 { return Err(Error::Timeout); }
            let Some((h, body)) = self.read_one_opt(left.min(500))? else { continue; };
            match h.kind {
                LchType::Ack | LchType::AckShort if h.lch == lch && h.seq == seq => {
                    return if h.kind == LchType::AckShort { Err(Error::Device(lch::err::NAK_SHORT)) } else { Ok(()) };
                }
                LchType::Ack | LchType::AckShort => continue, // stray ack: ignore (logged by transport)
                _ => { if let Some(b) = body { self.pending[h.lch as usize].push_back(b); } }
            }
        }
    }

    /// Read one header (+inline or large payload). Returns `Ok(None)` only on an idle `MsgIn` poll timeout;
    /// timeouts after a header has already arrived (ACK write or `DataIn` payload phase) fail immediately
    /// with pipe/byte context instead of being swallowed by `recv_timeout`. Acks incoming data automatically.
    fn read_one_opt(&mut self, timeout_ms: u32) -> Result<Option<(LchHeader, Option<Vec<u8>>)>> {
        let raw = match self.t.read(Pipe::MsgIn, lch::MSG_IN_BUF, timeout_ms) {
            Ok(b) => b,
            Err(Error::Timeout) => return Ok(None),
            Err(e) => return Err(e),
        };
        let h = LchHeader::decode(&raw)?;
        match h.kind {
            LchType::Inline => {
                let body = raw[lch::HEADER_LEN..].to_vec();
                if body.len() < h.len as usize { return Err(Error::Short { need: h.len as usize, got: body.len() }); }
                if let Err(e) = self.t.write(Pipe::MsgOut, &lch::ack_for(&h, h.len), self.msg_timeout_ms) {
                    return Err(match e {
                        Error::Timeout => Error::Io(format!(
                            "EP 0x03 ACK timeout for lch {} seq {} inline len {}",
                            h.lch, h.seq, h.len
                        )),
                        other => other,
                    });
                }
                Ok(Some((h, Some(body[..h.len as usize].to_vec()))))
            }
            LchType::LargeAnnounce => {
                if let Err(e) = self.t.write(Pipe::MsgOut, &lch::ack_for(&h, h.len), self.msg_timeout_ms) {
                    return Err(match e {
                        Error::Timeout => Error::Io(format!(
                            "EP 0x03 ACK timeout for lch {} seq {} large len {}",
                            h.lch, h.seq, h.len
                        )),
                        other => other,
                    });
                }
                let mut body = Vec::with_capacity(h.len as usize);
                let to = lch::large_read_timeout_ms(h.len, self.speed_mbps).max(15_000);
                // 0.2.18 / 0.3.8: USB 2.0 High-Speed Bulk-IN (`wMaxPacketSize = 512`) anomalies on EP 0x82:
                // 1. Transfers whose length is an exact multiple of 512 B (e.g. 12,147,200 B fine-scan shots)
                //    are terminated by a Zero-Length Packet (ZLP) that arrives as a 0-byte read at the start
                //    of the next LargeAnnounce.
                // 2. Occasionally the SP500 USB/DMA FIFO flushes a stray 2-byte short packet (e.g. `7b 00`,
                //    `72 00` observed in live hardware runs) right before a 555,264 B prescan frame. Prepending
                //    those 2 bytes shifted every RGB pixel by +1 channel `(B, R, G)` causing false colors!
                //    In USB 2.0 HS, a legitimate transfer with `h.len >= 512` NEVER starts with a short packet
                //    (`< 512` B), so discard at most one leading ZLP and at most one leading stray short packet
                //    when `body.is_empty()`.
                let mut skipped_zlp = false;
                let mut skipped_stray = false;
                while body.len() < h.len as usize {
                    let want = (h.len as usize - body.len()).min(lch::LARGE_CHUNK);
                    let chunk = match self.t.read(Pipe::DataIn, want, to) {
                        Ok(c) => c,
                        Err(Error::Timeout) => {
                            return Err(Error::Io(format!(
                                "EP 0x82 DataIn timeout on lch {} seq {} after {}/{} bytes (timeout {} ms)",
                                h.lch, h.seq, body.len(), h.len, to
                            )));
                        }
                        Err(e) => return Err(e),
                    };
                    if chunk.is_empty() {
                        if body.is_empty() && !skipped_zlp {
                            skipped_zlp = true;
                            continue;
                        }
                        return Err(Error::Short { need: h.len as usize, got: body.len() });
                    }
                    if body.is_empty() && h.len as usize >= crate::ids::HS_MAX_PACKET as usize
                        && chunk.len() < crate::ids::HS_MAX_PACKET as usize
                        && !skipped_stray
                    {
                        skipped_stray = true;
                        continue;
                    }
                    body.extend_from_slice(&chunk);
                }
                Ok(Some((h, Some(body))))
            }
            _ => Ok(Some((h, None))),
        }
    }

    /// Receive the next message on `lch`, waiting at most `timeout_ms`.
    pub fn recv_timeout(&mut self, lch: u8, timeout_ms: u32) -> Result<Vec<u8>> {
        let deadline = Instant::now() + Duration::from_millis(timeout_ms as u64);
        loop {
            if let Some(b) = self.pending[lch as usize].pop_front() { return Ok(b); }
            let left = deadline.saturating_duration_since(Instant::now()).as_millis() as u32;
            if left == 0 { return Err(Error::Timeout); }
            let Some((h, body)) = self.read_one_opt(left.min(500))? else { continue; };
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
    /// Directory for files the scanner uploads (0x3128). Default: the directory of the capture log.
    pub upload_dir: Option<std::path::PathBuf>,
    /// Files received through scanner-initiated UPLOADs: (scanner file name, bytes, saved path, reply status).
    pub uploads: Vec<UploadRecord>,
    /// Scanner-initiated requests we could not service (loudly logged, delivered to the inbox).
    pub unhandled_requests: Vec<(u16, u16, u16)>,
    /// State-relevant indications (0xb105, 0xb11e/0xb11f, 0xb129/0xb12a) in arrival order, kept even after
    /// `inbox` is drained, so the post-INITIALIZE readiness check sees everything. Capped at 64.
    pub state_history: Vec<Edb>,
    /// First 4 bytes of the PWRON reply +8 (= the unit serial): equals the first 4 bytes
    /// of the ID file [CODE fw Gsgb_SendSpRes_PWRON]; used as a cross-check of the upload.
    pub unit_id4: Option<[u8; 4]>,
    /// How long to wait for the DTM data block of a scanner UPLOAD (the firmware's own timer is 15 s).
    pub upload_timeout_ms: u32,
    /// Number of PC rtcsrv (`0x1021`) clock sync requests (`0x1120` / `0x1126`) answered [DATA vmware.log].
    pub rtc_replies: u32,
    dtm_txid: u32,
}

#[derive(Debug, Clone)]
pub struct UploadRecord { pub name: String, pub bytes: Vec<u8>, pub saved: Option<std::path::PathBuf>, pub status: u32, pub error: Option<String> }

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LoaderOutcome { Info(crate::nn::LoaderInfo), NoRoute, NoAnswer }

impl<T: Transport> EdbClient<T> {
    pub fn new(t: T) -> Self { Self::with(t, Policy { allow_hw: true, dry_run: false, allow_boot: true }, CaptureLog::memory()) }
    pub fn with(t: T, policy: Policy, log: CaptureLog) -> Self {
        Self { link: LchLink::new(t), inbox: VecDeque::new(), sid: ids::oid::PC_SCANMAIN, policy, log,
               remote_oids: vec![], local_oids: vec![ids::oid::PC_SCANMAIN, crate::nn::pc::RTCSRV], send_errors: vec![], unanswered_resolves: Default::default(), loader_query: Default::default(), scanner_seq: None,
               upload_dir: None, uploads: vec![], unhandled_requests: vec![], state_history: vec![], unit_id4: None, upload_timeout_ms: 12_000, rtc_replies: 0, dtm_txid: 1 }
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
    /// like the fw router with no other gateway (fw FUN_000c2418) [CODE]. Since 0.2.20 we host
    /// both `0x3101` (PC ScanMain) and `0x1021` (PC rtcsrv), because `CyMain (0x3401)` sends
    /// `0x1120 CLOCK_REQ` to `0x1021` 1-2 ms after `PWRON`; leaving `0x1021` unanswered causes
    /// `0x8020 NN_SEND_ERROR` after 4x1.01 s retries, which triggers `CyMain` `0x14b4` (`CmnFgComErr`)
    /// exactly 1.7 ms later [DATA].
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
                            let why = if o == 0x3800 { "0x3800 is a PC-side object id: the constant is the message source id built inside Ez2Pc2App.exe (a separate Fujifilm PC process), so it is probably that helper's object; the scanner asks for it during PWRON (4x, 1 s apart on the 0.2.3 run) and PWRON still returned status 0, so it is not required to power on. Not provided by sp500-native [CODE constant; role UNKNOWN]" } else if o == crate::nn::pc::RTCSRV { "PC RTC master; the scanner's rtcsrv slave polls for it to sync its clock. Not provided by sp500-native (harmless)" }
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
            if self.infra(&e)? { continue; }
            if self.service(&e)? { continue; }
            if matches!(e.ec, 0xb105 | 0xb11e | 0xb11f | 0xb129 | 0xb12a | 0x7493) {
                if self.state_history.len() >= 64 { self.state_history.remove(0); }
                self.state_history.push(e.clone());
            }
            return Ok(e);
        }
    }

    /// Next DTM transaction id (shared by every DTM user so ids never collide).
    pub fn next_dtm_tx(&mut self) -> u32 { let t = self.dtm_txid; self.dtm_txid = self.dtm_txid.wrapping_add(1); t }

    /// Read one block through DTM and release it: type 4 on lch 1 -> block on lch 2 -> type 6 -> type 5.
    /// Message layouts [CODE] Ez2DtmApp FUN_00401d40 + fw GDTM_DataReadReqFunc/EvtFunc; the sequence has
    /// **not** been verified on hardware. A missing/odd type-5 answer is logged, not fatal, once the data arrived.
    pub fn dtm_read_block(&mut self, tag: u32, size: u32, nblocks: u32, flag: u32, timeout_ms: u32) -> Result<Vec<u8>> {
        let tx = self.next_dtm_tx();
        self.log.note(format!("DTM read request: tx {tx} tag {tag:#010x} size {size:#x} blocks {nblocks} flag {flag} -> lch1; data expected on lch2"));
        self.link.send(ids::lch_index::DTM_CTRL, &dtm::read_req(tx, tag, size, nblocks, 0, flag))?;
        let data = self.link.recv_timeout(ids::lch_index::DTM_DATA_LOW, timeout_ms)?;
        self.log.note(format!("DTM data block received on lch2: {} bytes (requested {size})", data.len()));
        self.link.send(ids::lch_index::DTM_CTRL, &dtm::release_req(tx, tag, nblocks, 0))?;
        match self.link.recv_timeout(ids::lch_index::DTM_CTRL, 3000) {
            Ok(b) => {
                let w = dtm::decode(&b);
                let ok = w.first() == Some(&5) && w.get(1) == Some(&tx) && w.get(2) == Some(&0);
                self.log.note(format!("DTM release answer words {w:x?}: {}", if ok { "type 5, same tx, status 0 = OK" } else { "NOT the expected {5, tx, 0, ..}" }));
            }
            Err(Error::Timeout) => self.log.note("DTM: no type-5 answer after the release within 3 s (data was received)"),
            Err(e) => return Err(e),
        }
        Ok(data)
    }

    /// Scanner-initiated requests. Returns true if consumed.
    /// * 0x1120 / 0x1126 to 0x1021 (PC rtcsrv): reply with 0x5120 (12 B) / 0x5126 (20 B) current wall-clock
    ///   time, matching Fujifilm S2 (`vmware.log` #31/#46/#48/#51/#53/#58) [DATA].
    /// * 0x3128 UPLOAD: fetch the block through DTM, save it, answer 0x7128 (see `upload.rs`).
    /// * any other request from a scanner application object: log loudly, remember it, and leave it in
    ///   the inbox. No generic "not supported" reply is sent: no such reply exists for arbitrary ECs [CODE],
    ///   and an invented reply could confuse the firmware state machine.
    fn service(&mut self, e: &Edb) -> Result<bool> {
        if e.did == crate::nn::pc::RTCSRV && matches!(e.ec, ec::RTC_GET_TIME | ec::RTC_SYNC) {
            self.handle_rtc(e)?;
            return Ok(true);
        }
        if e.ec == ec::UPLOAD && e.sid == ids::oid::GMB_MAIN {
            self.handle_upload(e)?;
            return Ok(true);
        }
        if e.ec & 0xc000 == 0 && (0x3000..0x4000).contains(&e.sid) && e.did == self.sid {
            self.log.err(format!("!!! UNHANDLED scanner-initiated request {:04x}->{:04x} ec={:04x} {} len={} payload {}  (not answered; the scanner may be waiting for a reply)",
                e.sid, e.did, e.ec, ec::name(e.ec), e.payload.len(), crate::capture::hex(&e.payload)));
            self.unhandled_requests.push((e.sid, e.did, e.ec));
        }
        Ok(false)
    }

    fn handle_rtc(&mut self, e: &Edb) -> Result<()> {
        let resp_ec = edb::response_ec(e.ec);
        self.policy.check(resp_ec).map_err(Error::Refused)?;
        let ts = encode_rtc_now();
        let payload = if e.ec == ec::RTC_SYNC {
            // 0x5126 echoes the 8-byte request prefix followed by the 12-byte timestamp [DATA vmware.log #31/#46]
            let mut p = Vec::with_capacity(20);
            if e.payload.len() >= 8 {
                p.extend_from_slice(&e.payload[..8]);
            } else {
                p.extend_from_slice(&e.payload);
                p.resize(8, 0);
            }
            p.extend_from_slice(&ts);
            p
        } else {
            // 0x5120 carries the 12-byte timestamp directly [DATA vmware.log #48/#53/#58]
            ts.to_vec()
        };
        self.log.note(format!("RTC sync: answered {:04x}->1021 ec={:04x} {} with 1021->{:04x} ec={:04x} ({} bytes)",
            e.sid, e.ec, ec::name(e.ec), e.sid, resp_ec, payload.len()));
        self.raw_send(Edb::new(crate::nn::pc::RTCSRV, e.sid, resp_ec, payload))?;
        self.rtc_replies += 1;
        Ok(())
    }

    fn handle_upload(&mut self, e: &Edb) -> Result<()> {
        use crate::upload::{self, UploadReq};
        let Some(rq) = UploadReq::decode(&e.payload) else {
            self.log.err(format!("!!! UPLOAD request too short ({} bytes, need {}): {}", e.payload.len(), upload::REQ_LEN, crate::capture::hex(&e.payload)));
            self.unhandled_requests.push((e.sid, e.did, e.ec));
            return Ok(());
        };
        self.log.note(format!("*** {}", rq.describe()));
        if self.policy.dry_run {
            self.log.note("DRY-RUN: not fetching or answering the UPLOAD request");
            return Ok(());
        }
        let mut rec = UploadRecord { name: rq.filename.clone(), bytes: vec![], saved: None, status: 1, error: None };
        let timeout = self.upload_timeout_ms;
        // Fujifilm S2 uses flag = 2 on every DTM_READ_REQ (uploads, RTSCAN, prescans) [DATA vmware.log]
        match self.dtm_read_block(rq.tag, rq.size, rq.count.max(1), 2, timeout) {
            Ok(b) => {
                if b.len() != rq.size as usize { self.log.note(format!("WARNING: received {} bytes, announced {}", b.len(), rq.size)); }
                if b.is_empty() { rec.error = Some("empty block".into()); } else { rec.status = 0; rec.bytes = b; }
            }
            Err(err) => { rec.error = Some(format!("{err:?}")); self.log.err(format!("UPLOAD: DTM read failed: {err:?}")); }
        }
        if rec.status == 0 {
            let dir = self.upload_dir.clone().or_else(|| self.log.path().and_then(|p| p.parent().map(|d| d.to_path_buf())));
            match dir {
                Some(d) => match upload::save(&d, &rq.filename, &rec.bytes) {
                    Ok(p) => { self.log.note(format!("UPLOAD saved {} bytes to {} (unit-specific data: do not commit or share)", rec.bytes.len(), p.display())); rec.saved = Some(p); }
                    Err(err) => { self.log.err(format!("UPLOAD: could not save file: {err}")); rec.error = Some(format!("save failed: {err}")); rec.status = 1; }
                },
                None => self.log.note("UPLOAD: no log directory configured; file kept in memory only"),
            }
            for l in upload::file_summary(&rq.filename, &rec.bytes) { self.log.note(format!("UPLOAD file summary: {l}")); }
            if let (Some(id4), true, true) = (self.unit_id4, rec.bytes.len() >= 4, upload::is_idfile_name(&rq.filename)) {
                let same = rec.bytes[..4] == id4;
                self.log.note(format!("UPLOAD cross-check: file starts with {} and the PWRON reply carried {}: {}",
                    crate::capture::hex(&rec.bytes[..4]), crate::capture::hex(&id4), if same { "same bytes (consistent)" } else { "DIFFERENT" }));
            }
            self.log.note(format!("UPLOAD hex dump of {} ({} bytes):", rq.filename, rec.bytes.len()));
            for l in upload::hexdump(&rec.bytes) { self.log.note(format!("UPLOAD-HEX {l}")); }
        }
        let reply = rq.reply(rec.status);
        self.log.note(format!("answering: {}", upload::describe_reply(&reply).unwrap_or_default()));
        self.send(e.sid, edb::response_ec(ec::UPLOAD), reply)?;
        self.uploads.push(rec);
        Ok(())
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
        let benign_timeout = matches!(ec_, ec::LDR_1090 | ec::LDR_1077 | ec::RUNNINGLOG | ec::WRT_MODE | ec::CY_AFC_FEED);
        if let Err(e) = self.send(did, ec_, payload) {
            if e == Error::Timeout {
                let msg = format!(
                    "TIMEOUT sending {} ({ec_:#06x} -> {did:#04x}): no lch0 ACK within {} ms",
                    ec::name(ec_),
                    self.link.msg_timeout_ms
                );
                if benign_timeout { self.log.note(msg); } else { self.log.err(msg); }
            }
            return Err(e);
        }
        if self.policy.dry_run { return Err(Error::Refused("dry-run: nothing sent".into())); }
        let want = edb::response_ec(ec_);
        let deadline = Instant::now() + Duration::from_millis(timeout_ms as u64);
        loop {
            let left = deadline.saturating_duration_since(Instant::now()).as_millis() as u32;
            if left == 0 {
                let msg = format!(
                    "TIMEOUT waiting {timeout_ms} ms for reply {want:#06x} to {} ({ec_:#06x} -> {did:#04x}); inbox={} state_history={}",
                    ec::name(ec_),
                    self.inbox.len(),
                    self.state_history.len()
                );
                if benign_timeout { self.log.note(msg); } else { self.log.err(msg); }
                return Err(Error::Timeout);
            }
            let e = match self.recv_timeout(left) {
                Ok(e) => e,
                Err(Error::Timeout) => {
                    let msg = format!(
                        "TIMEOUT waiting {timeout_ms} ms for reply {want:#06x} to {} ({ec_:#06x} -> {did:#04x}); inbox={} state_history={}",
                        ec::name(ec_),
                        self.inbox.len(),
                        self.state_history.len()
                    );
                    if benign_timeout { self.log.note(msg); } else { self.log.err(msg); }
                    return Err(Error::Timeout);
                }
                Err(err) => return Err(err),
            };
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

/// Encode a Unix timestamp (seconds since 1970-01-01 00:00:00 UTC) into the 12-byte big-endian
/// SP500 `rtcsrv` (`0x1021`) wire timestamp format observed in `vmware.log` (`#31/#46/#48/#52/#53/#58`)
/// and `vmware_recovery.log` (`L2022`) [DATA]:
/// `[year_hi, year_lo, month(1..12), day(1..31), wday(0=Sun..6=Sat), 0, 0, 0, hour, min, sec, 0]`.
pub fn encode_rtc_timestamp_unix(secs: u64) -> [u8; 12] {
    let days = (secs / 86_400) as i64;
    let tod = (secs % 86_400) as u32;
    let hour = (tod / 3600) as u8;
    let min = ((tod % 3600) / 60) as u8;
    let sec = (tod % 60) as u8;
    let wday = (days + 4).rem_euclid(7) as u8; // 1970-01-01 was Thursday (4); 0=Sun..6=Sat
    // Civil date from days since 1970-01-01 (Howard Hinnant's algorithm)
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097) as u32;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = (doy - (153 * mp + 2) / 5 + 1) as u8;
    let month = if mp < 10 { mp + 3 } else { mp - 9 } as u8;
    let year = (y + if month <= 2 { 1 } else { 0 }) as u16;
    let yb = year.to_be_bytes();
    [yb[0], yb[1], month, day, wday, 0, 0, 0, hour, min, sec, 0]
}

/// Encode the current wall-clock time (UTC) in the 12-byte SP500 `rtcsrv` format.
pub fn encode_rtc_now() -> [u8; 12] {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    encode_rtc_timestamp_unix(secs)
}
