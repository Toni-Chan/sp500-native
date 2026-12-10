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
