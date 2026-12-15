//! Replay of sp500-probe capture logs: parse the hex lines back into transfers, analyse them
//! offline (`sp500-probe decode <log>`), and feed the scanner's IN frames back through the host
//! code (`ReplayScanner`) for regression tests.
use crate::edb::Edb;
use crate::lch::{self, LchHeader, LchType};
use crate::transport::{Pipe, Transport};
use crate::{ec, nn, Error, Result};
use std::collections::{BTreeMap, VecDeque};

#[derive(Debug, Clone, PartialEq)]
pub struct Transfer { pub t: f64, pub out: bool, pub ep: u8, pub data: Vec<u8>, pub truncated: bool }

/// Parse `+SSSS.mmmmmm  IN|OUT  ep  len  status  hex...` lines (tabs or spaces). Other lines are ignored.
pub fn parse_capture(text: &str) -> Vec<Transfer> {
    let mut v = vec![];
    for line in text.lines() {
        let tok: Vec<&str> = line.split_whitespace().collect();
        if tok.len() < 5 || !tok[0].starts_with('+') { continue; }
        let out = match tok[1] { "OUT" => true, "IN" => false, _ => continue };
        let (Ok(t), Ok(ep), Ok(len)) = (tok[0][1..].parse::<f64>(), u8::from_str_radix(tok[2], 16), tok[3].parse::<usize>()) else { continue };
        let mut data = vec![];
        let mut truncated = false;
        for h in &tok[5..] {
            if h.len() == 2 { if let Ok(b) = u8::from_str_radix(h, 16) { data.push(b); continue; } }
            truncated = true; break;
        }
        if data.len() < len { truncated = true; }
        v.push(Transfer { t, out, ep, data, truncated });
    }
    v
}

/// Message frames the scanner sent (EP 0x84, not acks), in order.
pub fn scanner_frames(tr: &[Transfer]) -> Vec<Vec<u8>> {
    tr.iter().filter(|x| !x.out && x.ep == 0x84)
        .filter(|x| LchHeader::decode(&x.data).map(|h| h.kind == LchType::Inline || h.kind == LchType::LargeAnnounce).unwrap_or(false))
        .map(|x| x.data.clone()).collect()
}

/// Transport that plays back recorded scanner frames and acks every host message itself.
/// Reads return `Timeout` once the recording is exhausted.
pub struct ReplayScanner { frames: VecDeque<Vec<u8>>, acks: VecDeque<Vec<u8>>, pub written: Vec<Vec<u8>> }
impl ReplayScanner {
    pub fn new(frames: Vec<Vec<u8>>) -> Self { Self { frames: frames.into(), acks: VecDeque::new(), written: vec![] } }
    pub fn from_log(text: &str) -> Self { Self::new(scanner_frames(&parse_capture(text))) }
    pub fn remaining(&self) -> usize { self.frames.len() }
}
impl Transport for ReplayScanner {
    fn write(&mut self, pipe: Pipe, data: &[u8], _t: u32) -> Result<usize> {
        if pipe == Pipe::MsgOut {
            if let Ok(h) = LchHeader::decode(data) {
                if matches!(h.kind, LchType::Inline | LchType::LargeAnnounce) { self.acks.push_back(lch::ack_for(&h, h.len).to_vec()); }
            }
        }
        self.written.push(data.to_vec());
        Ok(data.len())
    }
    fn read(&mut self, pipe: Pipe, _max: usize, _t: u32) -> Result<Vec<u8>> {
        if pipe != Pipe::MsgIn { return Err(Error::Timeout); }
        if let Some(a) = self.acks.pop_front() { return Ok(a); }
        self.frames.pop_front().ok_or(Error::Timeout)
    }
}

/// Ordered replay: scanner frames are released only up to the host OUT transfer that preceded them
/// in the recording. Unlike `ReplayScanner` (which hands out every recorded scanner frame as soon as
/// the host reads), a passive listen at the start therefore sees nothing, as on hardware. Host acks
/// (OUT, 8 bytes, lch type 3) do not advance the script; scanner acks are generated for host messages.
pub struct OrderedReplay { script: Vec<(bool, Vec<u8>)>, pos: usize, released: usize, acks: VecDeque<Vec<u8>>, pub written: Vec<Vec<u8>> }
impl OrderedReplay {
    pub fn from_log(text: &str) -> Self {
        let mut script = vec![];
        for x in parse_capture(text) {
            if x.ep != 0x84 && x.ep != 0x03 { continue; }
            let Ok(h) = LchHeader::decode(&x.data) else { continue };
            // only the EDB channel (lch 0) is scripted; recorded DTM traffic (lch 1-3) is served by
            // `DtmServer` instead (it would otherwise shift the script by the intercepted host writes)
            if h.lch != 0 { continue; }
            let is_ack = !matches!(h.kind, LchType::Inline | LchType::LargeAnnounce);
            if x.out && x.ep == 0x03 { if !is_ack { script.push((true, x.data.clone())); } }
            else if !x.out && x.ep == 0x84 && !is_ack { script.push((false, x.data.clone())); }
        }
        // scanner frames recorded before the first host message are unsolicited: available at once
        let mut released = 0;
        while released < script.len() && !script[released].0 { released += 1; }
        Self { script, pos: 0, released, acks: VecDeque::new(), written: vec![] }
    }
}
impl Transport for OrderedReplay {
    fn write(&mut self, pipe: Pipe, data: &[u8], _t: u32) -> Result<usize> {
        if pipe == Pipe::MsgOut {
            if let Ok(h) = LchHeader::decode(data) {
                if matches!(h.kind, LchType::Inline | LchType::LargeAnnounce) {
                    self.acks.push_back(lch::ack_for(&h, h.len).to_vec());
                    // release the scanner frames that follow this host message in the recording
                    // `released` points at the next host entry not yet sent: pass it and every
                    // scanner frame recorded after it, up to the following host entry.
                    let mut k = self.released;
                    let sent_edb = Edb::decode(&data[8..]).ok();
                    let sent_ec = sent_edb.as_ref().map(|e| e.ec);
                    // 0.2.20: new host answers 0x1021 (PC rtcsrv) resolves/clock syncs. Historical captures
                    // did not send those frames, so ack them without advancing the recorded host script.
                    let unscripted_rtc = match sent_edb.as_ref() {
                        Some(e) if matches!(e.ec, 0x5120 | 0x5126) => {
                            host_ec(self.script.get(k).map(|x| x.1.as_slice()).unwrap_or(&[])) != Some(e.ec)
                        }
                        Some(e) if e.ec == ec::NN_NOTIFY_ROUTE_IND && nn::u16_list(&e.payload) == [nn::pc::RTCSRV] => {
                            let next_is_rtc_notify = self.script.get(k)
                                .filter(|x| x.0)
                                .and_then(|x| Edb::decode(x.1.get(8..)?).ok())
                                .map_or(false, |ne| ne.ec == ec::NN_NOTIFY_ROUTE_IND && nn::u16_list(&ne.payload) == [nn::pc::RTCSRV]);
                            !next_is_rtc_notify
                        }
                        _ => false,
                    };
                    if !unscripted_rtc {
                        // 0.2.12: S6 no longer sends POFFCHK 0x3103 (it powers off a powered scanner). A recording
                        // made by an older version has that request next: pass it and drop the scanner frames that
                        // answered it, up to the following host entry, so the rest stays aligned.
                        while k < self.script.len() && self.script[k].0 && host_ec(&self.script[k].1) == Some(crate::ec::POFFCHK) && sent_ec != Some(crate::ec::POFFCHK) {
                            k += 1;
                            while k < self.script.len() && !self.script[k].0 { self.pos = self.pos.max(k + 1); k += 1; }
                        }
                        if k < self.script.len() && self.script[k].0 { k += 1; }
                        while k < self.script.len() && !self.script[k].0 { k += 1; }
                        self.released = k;
                    }
                }
            }
        }
        self.written.push(data.to_vec());
        Ok(data.len())
    }
    fn read(&mut self, pipe: Pipe, _max: usize, _t: u32) -> Result<Vec<u8>> {
        if pipe != Pipe::MsgIn { return Err(Error::Timeout); }
        if let Some(a) = self.acks.pop_front() { return Ok(a); }
        while self.pos < self.released && self.script[self.pos].0 { self.pos += 1; } // skip host entries already passed
        if self.pos < self.released { let f = self.script[self.pos].1.clone(); self.pos += 1; return Ok(f); }
        Err(Error::Timeout)
    }
}

/// EC of the EDB in a recorded host frame (EDB channel, 8-byte LCH header), if any.
fn host_ec(d: &[u8]) -> Option<u16> { if d.len() > 8 && d[1] == 1 { Edb::decode(&d[8..]).ok().map(|e| e.ec) } else { None } }

/// Offline analysis of a capture log.
#[derive(Debug, Default, Clone)]
pub struct Analysis {
    pub lines: Vec<String>,
    pub scanner_oids: Vec<u16>,
    /// oid -> timestamps of scanner 0x9020 resolves for it
    pub resolves: BTreeMap<u16, Vec<f64>>,
    pub send_errors: Vec<(f64, nn::SendError)>,
    pub host_edbs: Vec<(f64, Edb)>,
    pub scanner_edbs: Vec<(f64, Edb)>,
    pub int_transfers: usize,
}
impl Analysis {
    pub fn stage(&self) -> nn::Stage { nn::stage(&self.scanner_oids) }
    pub fn summary(&self) -> Vec<String> {
        let mut s = vec![];
        s.push(format!("scanner EDBs: {}  host EDBs: {}  EP 0x85 transfers: {}", self.scanner_edbs.len(), self.host_edbs.len(), self.int_transfers));
        s.push(format!("scanner announced objects: {}", self.scanner_oids.iter().map(|o| format!("{o:04x}({})", nn::name(*o))).collect::<Vec<_>>().join(", ")));
        s.push(format!("firmware stage: {:?}{}", self.stage(), match self.stage() {
            nn::Stage::Loader => "  -> gmb_main 0x3201 is not running; scan requests cannot be delivered until the application is started (sp500-probe probe --start-app)",
            nn::Stage::Application => "  -> application running; scan requests go to 0x3201",
            nn::Stage::Unknown => "  -> no route announcement seen",
        }));
        for (o, ts) in &self.resolves {
            let gaps: Vec<f64> = ts.windows(2).map(|w| w[1] - w[0]).collect();
            let g = if gaps.is_empty() { String::new() } else { let mut g2 = gaps.clone(); g2.sort_by(|a, b| a.partial_cmp(b).unwrap()); format!(", median gap {:.2} s", g2[g2.len() / 2]) };
            s.push(format!("scanner asked route for {o:04x} ({}) {} time(s){g}", nn::name(*o), ts.len()));
        }
        for (t, e) in &self.send_errors { s.push(format!("+{t:.3} {}", e.describe())); }
        s
    }
}

pub fn analyse(text: &str) -> Analysis {
    let mut a = Analysis::default();
    for x in parse_capture(text) {
        if x.ep == 0x85 { a.int_transfers += 1; continue; }
        if x.ep != 0x84 && x.ep != 0x03 { continue; }
        let Ok(h) = LchHeader::decode(&x.data) else { continue };
        if h.lch != 0 || h.kind != LchType::Inline || x.data.len() <= lch::HEADER_LEN { continue; }
        let Ok(e) = Edb::decode(&x.data[lch::HEADER_LEN..]) else { continue };
        let who = if x.out { "HOST   " } else { "SCANNER" };
        let mut l = format!("+{:.3} {who} {:04x}->{:04x} {:04x} {} len={}", x.t, e.sid, e.did, e.ec, ec::name(e.ec), e.payload.len());
        if let Some(d) = nn::describe_edb(e.sid, e.did, e.ec, &e.payload) { l += &format!("  | {d}"); }
        if let Some(d) = crate::status::describe_ec(e.ec, &e.payload) { l += &format!("  | {d}"); }
        a.lines.push(l);
        if x.out { a.host_edbs.push((x.t, e)); continue; }
        let base = if e.ec & 0xc000 == 0x8000 { e.ec & 0x3fff } else { e.ec };
        match base {
            0x1021 => for o in nn::u16_list(&e.payload) { if !a.scanner_oids.contains(&o) { a.scanner_oids.push(o); } },
            0x1020 => for o in nn::u16_list(&e.payload) { a.resolves.entry(o).or_default().push(x.t); },
            _ => {}
        }
        if e.ec == ec::NN_SEND_ERROR { if let Some(se) = nn::SendError::decode(e.sid, e.did, &e.payload) { a.send_errors.push((x.t, se)); } }
        a.scanner_edbs.push((x.t, e));
    }
    a
}

/// Wraps another transport (typically `OrderedReplay`) and plays the *scanner's DTM side* for host
/// messages on lch 1: a type-4 read request for a known tag is answered with that blob on lch 2
/// (announce + data), a type-6 release with type 5. Host lch-1 messages are acked here and **not**
/// forwarded, so the recorded script position of the inner replay is untouched. Used to test the
/// UPLOAD servicing against the recorded 0.2.3 hardware log: the log has no DTM traffic (the 0.2.3
/// host never fetched the block), so the blob is supplied by the test. [TEST FIXTURE, not hardware data]
pub struct DtmServer<T: Transport> {
    pub inner: T,
    blobs: BTreeMap<u32, Vec<u8>>,
    msg_q: VecDeque<Vec<u8>>,
    data_q: VecDeque<Vec<u8>>,
    seq: [u8; 4],
    /// Control words of every host DTM message (type 4 / 6 ...), for assertions.
    pub dtm_seen: Vec<Vec<u32>>,
}
impl<T: Transport> DtmServer<T> {
    pub fn new(inner: T) -> Self { Self { inner, blobs: BTreeMap::new(), msg_q: VecDeque::new(), data_q: VecDeque::new(), seq: [0; 4], dtm_seen: vec![] } }
    pub fn with_blob(mut self, tag: u32, data: Vec<u8>) -> Self { self.blobs.insert(tag, data); self }
    fn queue(&mut self, lch_i: u8, payload: Vec<u8>) {
        let seq = self.seq[lch_i as usize]; self.seq[lch_i as usize] = seq.wrapping_add(1);
        if payload.len() <= lch::MAX_INLINE {
            let mut m = LchHeader { lch: lch_i, kind: LchType::Inline, seq, len: payload.len() as u32 }.encode().to_vec();
            m.extend_from_slice(&payload);
            self.msg_q.push_back(m);
        } else {
            self.msg_q.push_back(LchHeader { lch: lch_i, kind: LchType::LargeAnnounce, seq, len: payload.len() as u32 }.encode().to_vec());
            for c in payload.chunks(lch::LARGE_CHUNK) { self.data_q.push_back(c.to_vec()); }
        }
    }
}
impl<T: Transport> Transport for DtmServer<T> {
    fn write(&mut self, pipe: Pipe, data: &[u8], t: u32) -> Result<usize> {
        if pipe == Pipe::MsgOut {
            if let Ok(h) = LchHeader::decode(data) {
                if h.lch == 1 && h.kind == LchType::Inline {
                    self.msg_q.push_back(lch::ack_for(&h, h.len).to_vec());
                    let w = crate::dtm::decode(&data[lch::HEADER_LEN..]);
                    self.dtm_seen.push(w.clone());
                    match w.first().copied() {
                        Some(4) if w.len() >= 10 => { if let Some(b) = self.blobs.get(&w[4]).cloned() { self.queue(2, b); } }
                        Some(6) if w.len() >= 5 => self.queue(1, crate::dtm::encode(&[5, w[1], 0, 4, w[4]])),
                        _ => {}
                    }
                    return Ok(data.len());
                }
            }
        }
        self.inner.write(pipe, data, t)
    }
    fn read(&mut self, pipe: Pipe, max: usize, t: u32) -> Result<Vec<u8>> {
        match pipe {
            Pipe::MsgIn => { if let Some(m) = self.msg_q.pop_front() { return Ok(m); } self.inner.read(pipe, max, t) }
            Pipe::DataIn => {
                let mut b = self.data_q.pop_front().ok_or(Error::Timeout)?;
                if b.len() > max { let rest = b.split_off(max); self.data_q.push_front(rest); }
                Ok(b)
            }
            _ => self.inner.read(pipe, max, t),
        }
    }
}
