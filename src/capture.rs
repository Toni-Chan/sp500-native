//! Hex capture log. Every USB transfer (and every protocol note) goes to a timestamped text file,
//! so a failed attempt on real hardware still yields analysable data.
//!
//! Format (one line per event, tab-separated):
//! `+SSSS.mmmmmm  DIR  EP  LEN  STATUS  HEX...` or `+SSSS.mmmmmm  NOTE  text`.
//! A decoded summary line (lch/EDB) follows message transfers when decodable.
use crate::transport::{Pipe, Transport};
use crate::{edb::Edb, ec, lch::LchHeader, Error, Result};
use std::fs::File;
use std::io::{BufWriter, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

#[derive(Clone)]
pub struct CaptureLog {
    inner: Arc<Mutex<Inner>>,
}
struct Inner { w: Option<BufWriter<File>>, t0: Instant, path: Option<PathBuf>, mem: Vec<String>, echo: bool, verbose_usb: bool }

/// UTC timestamp `YYYYMMDD-HHMMSS` without external crates.
pub fn utc_stamp() -> String {
    let s = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    let (days, rem) = (s / 86400, s % 86400);
    let (h, m, sec) = (rem / 3600, (rem % 3600) / 60, rem % 60);
    // civil-from-days (Howard Hinnant)
    let z = days as i64 + 719468;
    let era = z.div_euclid(146097);
    let doe = z - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let mo = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if mo <= 2 { y + 1 } else { y };
    format!("{y:04}{mo:02}{d:02}-{h:02}{m:02}{sec:02}")
}

pub fn hex(b: &[u8]) -> String {
    let mut s = String::with_capacity(b.len() * 3);
    for (i, x) in b.iter().enumerate() { if i > 0 { s.push(' '); } s.push_str(&format!("{x:02x}")); }
    s
}

impl CaptureLog {
    /// In-memory only (tests, mock).
    pub fn memory() -> Self {
        Self { inner: Arc::new(Mutex::new(Inner { w: None, t0: Instant::now(), path: None, mem: vec![], echo: false, verbose_usb: true })) }
    }
    /// Create `<dir>/sp500-capture-<UTC>.log`.
    pub fn create(dir: &Path, tag: &str) -> std::io::Result<Self> {
        std::fs::create_dir_all(dir)?;
        let path = dir.join(format!("sp500-{tag}-{}Z.log", utc_stamp()));
        let mut w = BufWriter::new(File::create(&path)?);
        writeln!(w, "# sp500-native capture log v1  created {}Z  crate {}", utc_stamp(), env!("CARGO_PKG_VERSION"))?;
        writeln!(w, "# columns: +seconds  DIR(OUT/IN/NOTE/ERR)  endpoint  length  status  hex")?;
        w.flush()?;
        Ok(Self { inner: Arc::new(Mutex::new(Inner { w: Some(w), t0: Instant::now(), path: Some(path), mem: vec![], echo: false, verbose_usb: true })) })
    }
    pub fn set_echo(&self, on: bool) { self.inner.lock().unwrap().echo = on; }
    /// Enable or disable per-packet USB transfer (`OUT`/`IN`/`DECODE`) logging.
    /// When `false` (desktop regular mode), only high-level `NOTE` and `ERR` lines are recorded.
    pub fn set_verbose_usb(&self, on: bool) { self.inner.lock().unwrap().verbose_usb = on; }
    pub fn verbose_usb(&self) -> bool { self.inner.lock().unwrap().verbose_usb }
    pub fn path(&self) -> Option<PathBuf> { self.inner.lock().unwrap().path.clone() }
    pub fn lines(&self) -> Vec<String> { self.inner.lock().unwrap().mem.clone() }
    pub fn tail(&self, n: usize) -> Vec<String> { let g = self.inner.lock().unwrap(); g.mem[g.mem.len().saturating_sub(n)..].to_vec() }

    fn emit(&self, line: String) {
        let mut g = self.inner.lock().unwrap();
        let t = g.t0.elapsed().as_secs_f64();
        let full = format!("+{t:011.6}\t{line}");
        if g.echo { eprintln!("{full}"); }
        if let Some(w) = g.w.as_mut() { let _ = writeln!(w, "{full}"); let _ = w.flush(); }
        g.mem.push(full);
        if g.mem.len() > 20000 { g.mem.drain(..5000); }
    }
    pub fn note(&self, s: impl AsRef<str>) { self.emit(format!("NOTE\t{}", s.as_ref())); }
    pub fn err(&self, s: impl AsRef<str>) { self.emit(format!("ERR\t{}", s.as_ref())); }
    pub fn transfer(&self, dir: &str, ep: u8, data: &[u8], status: &str) {
        if !self.verbose_usb() {
            if status.starts_with("err:") {
                self.err(format!("{dir} ep{ep:02x} len={} {status}", data.len()));
            }
            return;
        }
        // Bulk image blocks can be tens of MB; log the first 1 KiB unless SP500_FULL_HEX is set.
        let full = std::env::var_os("SP500_FULL_HEX").is_some();
        if data.len() > 1024 && !full {
            self.emit(format!("{dir}\t{ep:02x}\t{}\t{status}\t{} ...(+{} bytes not shown; set SP500_FULL_HEX=1)", data.len(), hex(&data[..1024]), data.len() - 1024));
        } else {
            self.emit(format!("{dir}\t{ep:02x}\t{}\t{status}\t{}", data.len(), hex(data)));
        }
        if let Some(d) = describe(ep, data) { self.emit(format!("DECODE\t{d}")); }
    }
}

/// Best-effort human decode of a message-pipe transfer.
pub fn describe(ep: u8, data: &[u8]) -> Option<String> {
    if ep != 0x03 && ep != 0x84 { return None; }
    let h = LchHeader::decode(data).ok()?;
    let mut s = format!("lch{} {:?} seq={} len={}", h.lch, h.kind, h.seq, h.len);
    if h.lch == 0 && data.len() > 8 {
        if let Ok(e) = Edb::decode(&data[8..]) {
            s += &format!(" | EDB {:04x}->{:04x} ec={:04x} {} len={}", e.sid, e.did, e.ec, ec::name(e.ec), e.payload.len());
            if let Some(d) = crate::nn::describe_edb(e.sid, e.did, e.ec, &e.payload) { s += &format!(" | {d}"); }
            let d2 = crate::status::describe_ec(e.ec, &e.payload);
            if let Some(d) = d2 { s += &format!(" | {d}"); }
        }
    } else if h.lch == 1 && data.len() >= 12 {
        let w: Vec<u32> = data[8..].chunks_exact(4).take(6).map(|c| u32::from_be_bytes([c[0], c[1], c[2], c[3]])).collect();
        s += &format!(" | DTM words {w:x?}");
    }
    Some(s)
}

/// Transport wrapper that hex-logs every transfer.
pub struct Logged<T: Transport> { pub inner: T, pub log: CaptureLog }
impl<T: Transport> Logged<T> { pub fn new(inner: T, log: CaptureLog) -> Self { Self { inner, log } } }
impl<T: Transport> Transport for Logged<T> {
    fn write(&mut self, pipe: Pipe, data: &[u8], t: u32) -> Result<usize> {
        let r = self.inner.write(pipe, data, t);
        let st = match &r { Ok(n) => format!("ok:{n}"), Err(e) => format!("err:{e:?}") };
        self.log.transfer("OUT", pipe.endpoint(), data, &st);
        r
    }
    fn read(&mut self, pipe: Pipe, max: usize, t: u32) -> Result<Vec<u8>> {
        let r = self.inner.read(pipe, max, t);
        match &r {
            Ok(d) => self.log.transfer("IN", pipe.endpoint(), d, "ok"),
            Err(Error::Timeout) => {} // timeouts are frequent while polling; not logged per call
            Err(e) => self.log.err(format!("IN ep{:02x} {e:?}", pipe.endpoint())),
        }
        r
    }
}
