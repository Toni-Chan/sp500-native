//! Hex capture log. Every USB transfer (and every protocol note) goes to a timestamped text file,
//! so a failed attempt on real hardware still yields analysable data.
//!
//! Format (one line per event, tab-separated):
//! `+SSSS.mmmmmm  DIR  EP  LEN  STATUS  HEX...` or `+SSSS.mmmmmm  NOTE  text`.
//! A decoded summary line (lch/EDB) follows message transfers when decodable.
use crate::transport::{Pipe, Transport};
use crate::{edb::Edb, ec, lch::LchHeader, Error, Result};
use std::fs::{File, OpenOptions};
use std::io::{BufWriter, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

/// Default maximum size (32 MiB) for the single persistent regular-mode warning/error log file.
pub const MAX_ERROR_LOG_BYTES: u64 = 32 * 1024 * 1024;

#[derive(Clone)]
pub struct CaptureLog {
    inner: Arc<Mutex<Inner>>,
}
struct Inner {
    w: Option<BufWriter<File>>,
    t0: Instant,
    path: Option<PathBuf>,
    error_log_path: Option<PathBuf>,
    mem: Vec<String>,
    echo: bool,
    verbose_usb: bool,
    file_errors_only: bool,
    max_file_bytes: Option<u64>,
    file_bytes: u64,
}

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

/// Trim an existing log file in-place to at most `keep_bytes` (newest tail, aligned to a newline),
/// returning the new file length on disk.
fn trim_log_file_tail(path: &Path, max_bytes: u64) -> std::io::Result<u64> {
    let meta = match std::fs::metadata(path) {
        Ok(m) => m,
        Err(_) => return Ok(0),
    };
    let len = meta.len();
    if len <= max_bytes {
        return Ok(len);
    }
    // Keep newest 75% (e.g. 24 MiB of a 32 MiB cap) so we don't trim on every single line.
    let keep = ((max_bytes * 3) / 4).max(4096).min(max_bytes);
    let mut f = File::open(path)?;
    let start = len.saturating_sub(keep);
    f.seek(SeekFrom::Start(start))?;
    let mut buf = Vec::with_capacity(keep as usize);
    f.read_to_end(&mut buf)?;
    drop(f);
    let slice = if let Some(pos) = buf.iter().position(|&b| b == b'\n') {
        &buf[pos + 1..]
    } else {
        &buf[..]
    };
    let mut out = File::create(path)?;
    out.write_all(slice)?;
    out.flush()?;
    Ok(slice.len() as u64)
}

fn open_append_bounded(path: &Path, max_bytes: u64) -> std::io::Result<(BufWriter<File>, u64)> {
    let size = trim_log_file_tail(path, max_bytes)?;
    let f = OpenOptions::new().create(true).append(true).open(path)?;
    Ok((BufWriter::new(f), size))
}

impl CaptureLog {
    /// In-memory only (tests, mock).
    pub fn memory() -> Self {
        Self {
            inner: Arc::new(Mutex::new(Inner {
                w: None,
                t0: Instant::now(),
                path: None,
                error_log_path: None,
                mem: vec![],
                echo: false,
                verbose_usb: true,
                file_errors_only: false,
                max_file_bytes: None,
                file_bytes: 0,
            })),
        }
    }
    /// Create `<dir>/sp500-<tag>-<UTC>Z.log` for full verbose capture (CLI & Debug Mode).
    pub fn create(dir: &Path, tag: &str) -> std::io::Result<Self> {
        std::fs::create_dir_all(dir)?;
        let path = dir.join(format!("sp500-{tag}-{}Z.log", utc_stamp()));
        let mut w = BufWriter::new(File::create(&path)?);
        let h1 = format!("# sp500-native capture log v1  created {}Z  crate {}\n", utc_stamp(), env!("CARGO_PKG_VERSION"));
        let h2 = "# columns: +seconds  DIR(OUT/IN/NOTE/WARN/ERR)  endpoint  length  status  hex\n";
        w.write_all(h1.as_bytes())?;
        w.write_all(h2.as_bytes())?;
        w.flush()?;
        Ok(Self {
            inner: Arc::new(Mutex::new(Inner {
                w: Some(w),
                t0: Instant::now(),
                path: Some(path),
                error_log_path: None,
                mem: vec![],
                echo: false,
                verbose_usb: true,
                file_errors_only: false,
                max_file_bytes: None,
                file_bytes: (h1.len() + h2.len()) as u64,
            })),
        })
    }
    /// Open a single persistent bounded warning/error log file (`<dir>/sp500-errors.log`, capped at `max_bytes`,
    /// e.g. `32 MiB`) for desktop regular mode:
    /// - Only `WARN` and `ERR` entries are persisted to disk (routine `NOTE` stays in RAM; USB packets off).
    /// - Automatically trims oldest lines when exceeding `max_bytes` so disk usage stays bounded forever.
    pub fn create_error_log(dir: &Path, max_bytes: u64) -> std::io::Result<Self> {
        std::fs::create_dir_all(dir)?;
        let path = dir.join("sp500-errors.log");
        let (w, file_bytes) = open_append_bounded(&path, max_bytes)?;
        Ok(Self {
            inner: Arc::new(Mutex::new(Inner {
                w: Some(w),
                t0: Instant::now(),
                path: Some(path.clone()),
                error_log_path: Some(path),
                mem: vec![],
                echo: false,
                verbose_usb: false,
                file_errors_only: true,
                max_file_bytes: Some(max_bytes),
                file_bytes,
            })),
        })
    }
    /// Toggle between regular mode (single 32 MiB `sp500-errors.log`, warnings & errors only)
    /// and Debug Mode (timestamped `sp500-debug-<UTC>Z.log`, full USB TX/RX + decoded EDB + notes).
    pub fn set_debug_capture(&self, enabled: bool, dir: &Path) {
        let mut g = self.inner.lock().unwrap();
        if enabled {
            let already_debug = !g.file_errors_only && g.verbose_usb;
            g.verbose_usb = true;
            g.file_errors_only = false;
            g.max_file_bytes = None;
            if !already_debug && std::fs::create_dir_all(dir).is_ok() {
                let dbg_path = dir.join(format!("sp500-debug-{}Z.log", utc_stamp()));
                if let Ok(f) = File::create(&dbg_path) {
                    let mut w = BufWriter::new(f);
                    let h1 = format!("# sp500-native debug capture v1  created {}Z  crate {}\n", utc_stamp(), env!("CARGO_PKG_VERSION"));
                    let h2 = "# columns: +seconds  DIR(OUT/IN/NOTE/WARN/ERR)  endpoint  length  status  hex\n";
                    let _ = w.write_all(h1.as_bytes());
                    let _ = w.write_all(h2.as_bytes());
                    let _ = w.flush();
                    g.w = Some(w);
                    g.path = Some(dbg_path);
                    g.file_bytes = (h1.len() + h2.len()) as u64;
                }
            }
        } else {
            g.verbose_usb = false;
            g.file_errors_only = true;
            g.max_file_bytes = Some(MAX_ERROR_LOG_BYTES);
            let err_path = g
                .error_log_path
                .clone()
                .unwrap_or_else(|| dir.join("sp500-errors.log"));
            g.error_log_path = Some(err_path.clone());
            if std::fs::create_dir_all(dir).is_ok() {
                if let Ok((w, sz)) = open_append_bounded(&err_path, MAX_ERROR_LOG_BYTES) {
                    g.w = Some(w);
                    g.path = Some(err_path);
                    g.file_bytes = sz;
                }
            }
        }
    }
    pub fn set_echo(&self, on: bool) { self.inner.lock().unwrap().echo = on; }
    /// Enable or disable per-packet USB transfer (`OUT`/`IN`/`DECODE`) logging.
    pub fn set_verbose_usb(&self, on: bool) { self.inner.lock().unwrap().verbose_usb = on; }
    pub fn verbose_usb(&self) -> bool { self.inner.lock().unwrap().verbose_usb }
    pub fn file_errors_only(&self) -> bool { self.inner.lock().unwrap().file_errors_only }
    pub fn path(&self) -> Option<PathBuf> { self.inner.lock().unwrap().path.clone() }
    pub fn lines(&self) -> Vec<String> { self.inner.lock().unwrap().mem.clone() }
    pub fn tail(&self, n: usize) -> Vec<String> { let g = self.inner.lock().unwrap(); g.mem[g.mem.len().saturating_sub(n)..].to_vec() }

    fn emit_inner(&self, is_warn_or_err: bool, line: String) {
        let mut g = self.inner.lock().unwrap();
        let t = g.t0.elapsed().as_secs_f64();
        let full = if g.file_errors_only && is_warn_or_err {
            format!("[{}Z]\t+{t:011.6}\t{line}", utc_stamp())
        } else {
            format!("+{t:011.6}\t{line}")
        };
        if g.echo { eprintln!("{full}"); }
        let write_disk = !g.file_errors_only || is_warn_or_err;
        if write_disk {
            let line_bytes = full.len() as u64 + 1;
            if let (Some(cap), Some(path)) = (g.max_file_bytes, g.path.clone()) {
                if g.file_bytes.saturating_add(line_bytes) > cap {
                    if let Some(w) = g.w.as_mut() { let _ = w.flush(); }
                    g.w = None;
                    let target = cap.saturating_sub(line_bytes).max(4096);
                    if let Ok((w, sz)) = open_append_bounded(&path, target) {
                        g.w = Some(w);
                        g.file_bytes = sz;
                    }
                }
            }
            if let Some(w) = g.w.as_mut() {
                if writeln!(w, "{full}").is_ok() {
                    let _ = w.flush();
                    g.file_bytes = g.file_bytes.saturating_add(line_bytes);
                }
            }
        }
        g.mem.push(full);
        if g.mem.len() > 20000 { g.mem.drain(..5000); }
    }
    pub fn note(&self, s: impl AsRef<str>) { self.emit_inner(false, format!("NOTE\t{}", s.as_ref())); }
    pub fn warn(&self, s: impl AsRef<str>) { self.emit_inner(true, format!("WARN\t{}", s.as_ref())); }
    pub fn err(&self, s: impl AsRef<str>) { self.emit_inner(true, format!("ERR\t{}", s.as_ref())); }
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
            self.emit_inner(false, format!("{dir}\t{ep:02x}\t{}\t{status}\t{} ...(+{} bytes not shown; set SP500_FULL_HEX=1)", data.len(), hex(&data[..1024]), data.len() - 1024));
        } else {
            self.emit_inner(false, format!("{dir}\t{ep:02x}\t{}\t{status}\t{}", data.len(), hex(data)));
        }
        if let Some(d) = describe(ep, data) { self.emit_inner(false, format!("DECODE\t{d}")); }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn error_log_persists_only_warnings_and_errors_and_respects_size_cap() {
        let dir = std::env::temp_dir().join(format!("sp500-errlog-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let cap = 8 * 1024u64; // 8 KiB cap for fast test (same trimming code as 32 MiB)
        let log = CaptureLog::create_error_log(&dir, cap).expect("create_error_log");
        assert!(log.file_errors_only());
        assert!(!log.verbose_usb());

        // Routine notes & USB transfers must NOT be written to disk
        log.note("routine startup note");
        log.transfer("OUT", 0x03, &[1, 2, 3, 4], "ok:4");
        let p = log.path().unwrap();
        assert_eq!(std::fs::metadata(&p).unwrap().len(), 0);

        // Warnings & errors MUST be written
        log.warn("carrier cover opened");
        log.err("film jammed in carrier");
        let txt = std::fs::read_to_string(&p).unwrap();
        assert!(txt.contains("WARN\tcarrier cover opened"));
        assert!(txt.contains("ERR\tfilm jammed in carrier"));
        assert!(!txt.contains("routine startup note"));

        // Flood past cap and verify file stays <= cap
        for i in 0..250 {
            log.err(format!("stress error line {i:04} with padding 0123456789abcdef0123456789abcdef"));
        }
        let final_len = std::fs::metadata(&p).unwrap().len();
        assert!(final_len <= cap, "error log exceeded cap: {final_len} > {cap}");
        assert!(final_len > 0);
        let tail_txt = std::fs::read_to_string(&p).unwrap();
        assert!(tail_txt.contains("stress error line 0249"), "newest entries must be preserved after trim");
        let _ = std::fs::remove_dir_all(&dir);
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
