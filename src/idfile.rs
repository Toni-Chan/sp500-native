//! Decoder for the scanner's unit ID file `Luke_U_idfile.bin` (7112 = 0x1bc8 bytes), which the scanner
//! UPLOADs (0x3128) during INITIALIZE. Layout: see docs/UNIT_IDFILE.md.
//!
//! Sources:
//! * ScanMain `CScnCnFileCtrlBoard` (FUN_00461f50 size check, FUN_00462350 byte-swap list,
//!   FUN_00462ab0..FUN_00463d70 per-table checks, FUN_00463f90 GetInitializeReqData). [CODE]
//! * The per-unit files ScanMain writes from it (`<serial>_LED_CUR.BIN`, `_GRAY_PIX.BIN`, ...), which
//!   match the ID file field for field on three other units. [DATA]
//! * Firmware `Gsgb_RecvSpReq_INITIAL` / `Gsgb_SendSkReq_INIT` (INITIALIZE payload). [CODE]
//!
//! The header part is **big-endian**. The two FFPF colour profiles inside are **little-endian**.
//! **The file holds unit-specific calibration. Never commit a real one; tests use synthetic files.**

use std::path::Path;

pub const LEN: usize = 0x1bc8;

/// Field offsets inside the file. [CODE ScanMain object offset - 0x11c; DATA cross-check with per-unit files]
pub mod off {
    pub const SERIAL: usize = 0x00;
    pub const SHIP_DATE: usize = 0x04;
    pub const RESERVED_08: usize = 0x08; // 12 bytes, 0xff on every file seen [DATA]
    pub const OPT_MAG: usize = 0x14;
    pub const OPT_MAG_DATE: usize = 0x18;
    pub const SET_DATE: usize = 0x1c;
    pub const START_DATE: usize = 0x20;
    pub const LED_CUR: usize = 0x24; // 7 x u16 + date (u16 year, u16 month<<8|day)
    pub const LED_CUR_DATE: usize = 0x32;
    pub const ERROR_LOG: usize = 0x38; // 100 x 8 bytes
    pub const ERROR_LOG_N: usize = 100;
    pub const GRAY_PIX_DATE: usize = 0x358;
    pub const GRAY_PIX: usize = 0x35c; // 0x1130 bytes = 1100 x (u16, u16)
    pub const GRAY_PIX_LEN: usize = 0x1130;
    pub const NEGA_DATE: usize = 0x148c;
    pub const NEGA_FFPF: usize = 0x1490;
    pub const POSI_DATE: usize = 0x1818;
    pub const POSI_FFPF: usize = 0x181c;
    pub const FFPF_LEN: usize = 0x388; // 904 bytes each
    pub const SCAN_OPE_TIME: usize = 0x1ba4; // 4 x u32
    pub const PAD_1BB4: usize = 0x1bb4;
    pub const OFD_VOLT: usize = 0x1bb8; // 2 x u16 + date
    pub const AD_TIMING: usize = 0x1bc0; // 2 x u16 + date
}

/// GrayPix lists: 3 lists of (u16, u16) records, 0xffffffff = empty slot. [DATA: slot boundaries 500/300/300]
pub const GRAY_PIX_LISTS: [usize; 3] = [500, 300, 300];

fn be16(b: &[u8], o: usize) -> u16 { u16::from_be_bytes([b[o], b[o + 1]]) }
fn be32(b: &[u8], o: usize) -> u32 { u32::from_be_bytes([b[o], b[o + 1], b[o + 2], b[o + 3]]) }
fn le32(b: &[u8], o: usize) -> Option<u32> { b.get(o..o + 4).map(|s| u32::from_le_bytes([s[0], s[1], s[2], s[3]])) }
fn le_f64(b: &[u8], o: usize) -> Option<f64> { b.get(o..o + 8).map(|s| f64::from_le_bytes(s.try_into().unwrap())) }

/// A date as stored: u16 year, u8 month, u8 day (big-endian). 0xffff.. = never set, 0 = cleared/unset.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Date { pub y: u16, pub m: u8, pub d: u8 }
impl std::fmt::Debug for Date {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result { f.write_str(&self.show()) }
}
impl Date {
    pub fn at(b: &[u8], o: usize) -> Self { Self { y: be16(b, o), m: b[o + 2], d: b[o + 3] } }
    pub fn is_set(&self) -> bool { self.y != 0xffff && self.y != 0 }
    pub fn show(&self) -> String {
        if self.y == 0xffff { "never set (ffff ff ff)".into() } else if self.y == 0 && self.m == 0 && self.d == 0 { "0000-00-00 (zero)".into() }
        else { format!("{:04}-{:02}-{:02}", self.y, self.m, self.d) }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct ErrorRecord { pub date: Date, pub hour: u8, pub min: u8, pub code: u16 }

#[derive(Debug, Clone, PartialEq)]
pub struct FfpfStage {
    /// Two header words before the name (1D LUT: 3, 2; matrix: 2, 4 on every file seen) [DATA; meaning ESTIMATE].
    pub kind: (u32, u32),
    pub name: String,
    /// Input / output colour-space ids (0x124 on every file seen) [DATA; meaning UNKNOWN].
    pub io: (u32, u32),
    /// Per row (= output channel): 4 polynomial coefficients for a 1D LUT, 10 terms for INPUT_MTX.
    pub rows: Vec<Vec<f64>>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Ffpf {
    pub version: u32,
    pub chunks: Vec<(String, u32, u32)>,
    pub meta: Vec<(String, String)>,
    pub stages: Vec<FfpfStage>,
    /// Words around the stage list inside DATA (first / last) [DATA; meaning UNKNOWN].
    pub data_head: u32,
    pub data_tail: u32,
}

impl Ffpf {
    /// Parse an FFPF blob (little-endian). Header: "FFPF", u32 version, u32 0, u32 nchunks, then
    /// nchunks x {char[4] tag, u32 offset, u32 size}. DATA holds the stages: u32 head, then per stage
    /// {u32 a, u32 b, u32 namelen, name, u32 in, u32 out, 36 reserved bytes, doubles}, then u32 tail.
    /// [DATA: identical structure in 10+ files; field meanings ESTIMATE]
    pub fn parse(d: &[u8]) -> Option<Self> {
        if d.get(..4)? != b"FFPF" { return None; }
        let version = le32(d, 4)?;
        let n = le32(d, 12)? as usize;
        if n > 64 { return None; }
        let mut chunks = vec![];
        for k in 0..n {
            let o = 16 + 12 * k;
            let tag = String::from_utf8_lossy(d.get(o..o + 4)?).to_string();
            chunks.push((tag, le32(d, o + 4)?, le32(d, o + 8)?));
        }
        let mut meta = vec![];
        let (mut stages, mut data_head, mut data_tail) = (vec![], 0, 0);
        for (tag, o, s) in &chunks {
            let (o, s) = (*o as usize, *s as usize);
            let body = d.get(o..o + s)?;
            if tag == "DATA" {
                data_head = le32(body, 0)?;
                let mut p = 4usize;
                while p + 12 <= body.len() {
                    let (a, b, nl) = (le32(body, p)?, le32(body, p + 4)?, le32(body, p + 8)? as usize);
                    if nl == 0 || nl > 64 || p + 12 + nl + 8 + 36 > body.len() { break; }
                    let name = String::from_utf8_lossy(&body[p + 12..p + 12 + nl]).trim_end_matches('\0').to_string();
                    let q = p + 12 + nl;
                    let io = (le32(body, q)?, le32(body, q + 4)?);
                    let data = q + 8 + 36;
                    let (nrow, ncol) = if name.contains("MTX") { (3, 10) } else { (3, 4) };
                    let mut rows = vec![];
                    for r in 0..nrow { rows.push((0..ncol).map(|c| le_f64(body, data + 8 * (r * ncol + c))).collect::<Option<Vec<_>>>()?); }
                    stages.push(FfpfStage { kind: (a, b), name, io, rows });
                    p = data + 8 * nrow * ncol;
                }
                data_tail = le32(body, p).unwrap_or(0);
            } else {
                meta.push((tag.clone(), String::from_utf8_lossy(body).split('\0').next().unwrap_or("").to_string()));
            }
        }
        Some(Self { version, chunks, meta, stages, data_head, data_tail })
    }
    pub fn meta(&self, tag: &str) -> &str { self.meta.iter().find(|(t, _)| t == tag).map(|(_, v)| v.as_str()).unwrap_or("") }
    pub fn stage(&self, name: &str) -> Option<&FfpfStage> { self.stages.iter().find(|s| s.name == name) }
}

#[derive(Debug, Clone, PartialEq)]
pub struct IdFile {
    pub serial: u32,
    pub ship_date: Date,
    pub reserved_08_all_ff: bool,
    pub opt_mag: u32,
    pub opt_mag_date: Date,
    pub set_date: Date,
    pub start_date: Date,
    /// LED drive values: [R, G, B, IR] [DATA order, matches findings unit_led_cur.csv] then three
    /// further values (UNKNOWN; ~8..17 on every unit seen).
    pub led_cur: [u16; 7],
    pub led_cur_date: Date,
    pub word_36: u16,
    pub error_log: Vec<ErrorRecord>,
    pub gray_pix_date: Date,
    /// The three GrayPix lists (non-empty records only).
    pub gray_pix: Vec<Vec<(u16, u16)>>,
    pub nega_date: Date,
    pub nega: Option<Ffpf>,
    pub posi_date: Date,
    pub posi: Option<Ffpf>,
    pub scan_ope_time: [u32; 4],
    pub pad_1bb4: u32,
    pub ofd_volt: [u16; 2],
    pub ofd_volt_date: Date,
    pub ad_timing: [u16; 2],
    pub ad_timing_date: Date,
}

/// The 0x7101 PWRON reply bytes +8..+12 carry the first 4 bytes of the file = the serial. [DATA 0.2.4]
pub fn serial_from_pwron_id4(id4: [u8; 4]) -> u32 { u32::from_be_bytes(id4) }

fn date_u16pair(b: &[u8], o: usize) -> Date { let w = be16(b, o + 2); Date { y: be16(b, o), m: (w >> 8) as u8, d: w as u8 } }

impl IdFile {
    pub fn decode(b: &[u8]) -> Result<Self, String> {
        if b.len() != LEN { return Err(format!("size {} bytes, expected {} (0x1bc8) - ScanMain rejects other sizes [CODE FUN_00461f50]", b.len(), LEN)); }
        use off::*;
        let mut led_cur = [0u16; 7];
        for (i, v) in led_cur.iter_mut().enumerate() { *v = be16(b, LED_CUR + 2 * i); }
        let error_log = (0..ERROR_LOG_N).map(|i| ERROR_LOG + 8 * i)
            .filter(|&o| b[o..o + 8].iter().any(|&x| x != 0xff) && b[o..o + 8].iter().any(|&x| x != 0))
            .map(|o| ErrorRecord { date: Date::at(b, o), hour: b[o + 4], min: b[o + 5], code: be16(b, o + 6) }).collect();
        let mut gray_pix = vec![];
        let mut slot = 0usize;
        for n in GRAY_PIX_LISTS {
            let mut l = vec![];
            for i in slot..slot + n {
                let o = GRAY_PIX + 4 * i;
                let r = (be16(b, o), be16(b, o + 2));
                if r != (0xffff, 0xffff) { l.push(r); }
            }
            gray_pix.push(l);
            slot += n;
        }
        Ok(Self {
            serial: be32(b, SERIAL), ship_date: Date::at(b, SHIP_DATE),
            reserved_08_all_ff: b[RESERVED_08..OPT_MAG].iter().all(|&x| x == 0xff),
            opt_mag: be32(b, OPT_MAG), opt_mag_date: Date::at(b, OPT_MAG_DATE),
            set_date: Date::at(b, SET_DATE), start_date: Date::at(b, START_DATE),
            led_cur, led_cur_date: date_u16pair(b, LED_CUR_DATE), word_36: be16(b, 0x36),
            error_log, gray_pix_date: date_u16pair(b, GRAY_PIX_DATE), gray_pix,
            nega_date: date_u16pair(b, NEGA_DATE), nega: Ffpf::parse(&b[NEGA_FFPF..NEGA_FFPF + FFPF_LEN]),
            posi_date: date_u16pair(b, POSI_DATE), posi: Ffpf::parse(&b[POSI_FFPF..POSI_FFPF + FFPF_LEN]),
            scan_ope_time: [be32(b, SCAN_OPE_TIME), be32(b, SCAN_OPE_TIME + 4), be32(b, SCAN_OPE_TIME + 8), be32(b, SCAN_OPE_TIME + 12)],
            pad_1bb4: be32(b, PAD_1BB4),
            ofd_volt: [be16(b, OFD_VOLT), be16(b, OFD_VOLT + 2)], ofd_volt_date: date_u16pair(b, OFD_VOLT + 4),
            ad_timing: [be16(b, AD_TIMING), be16(b, AD_TIMING + 2)], ad_timing_date: date_u16pair(b, AD_TIMING + 4),
        })
    }

    /// The 32 parameter bytes ScanMain would put after the oids of INITIALIZE when it has this unit's
    /// files: u32 A, u32 B (from the PC registry, UNKNOWN; 0 here), 4 x u32 scan operation time
    /// (ScanMain echoes its SCAN_OPE_TIME.BIN, which it wrote from this file), u32 flag 0 + the unit's
    /// SetDate. [CODE ScanMain FUN_00463f90 + fw Gsgb_RecvSpReq_INITIAL; A/B and the flag semantics ESTIMATE]
    pub fn initialize_params(&self) -> [u8; 32] {
        let mut p = [0u8; 32];
        for (i, v) in self.scan_ope_time.iter().enumerate() { p[8 + 4 * i..12 + 4 * i].copy_from_slice(&v.to_be_bytes()); }
        p[0x1c..0x1e].copy_from_slice(&self.set_date.y.to_be_bytes());
        p[0x1e] = self.set_date.m; p[0x1f] = self.set_date.d;
        p
    }

    /// Extract a validated per-unit C-41 negative input profile (`INPUT_MTX` linear 3x3 + `INPUT_1DLUT_2`
    /// linear channel gain) from this scanner's `Luke_U_idfile.bin`.
    pub fn nega_input_profile(&self) -> Option<crate::render::NegaInputProfile> {
        let nega = self.nega.as_ref()?;
        let mtx_stage = nega.stage("INPUT_MTX")?;
        let lut2_stage = nega.stage("INPUT_1DLUT_2")?;
        if mtx_stage.rows.len() != 3 || lut2_stage.rows.len() != 3 {
            return None;
        }
        let mut mtx = [[0.0f32; 3]; 3];
        let mut gain = [0.0f32; 3];
        for r in 0..3 {
            if mtx_stage.rows[r].len() < 3 || lut2_stage.rows[r].len() < 2 {
                return None;
            }
            for c in 0..3 {
                mtx[r][c] = mtx_stage.rows[r][c] as f32;
            }
            gain[r] = lut2_stage.rows[r][1] as f32;
        }
        let prof = crate::render::NegaInputProfile { mtx, gain };
        prof.is_valid().then_some(prof)
    }

    /// What differs in `now` compared with this saved file, ignoring the fields that change in normal use.
    pub fn calibration_changes(&self, now: &IdFile) -> Vec<String> {
        self.compare(now).into_iter().filter(|l| !l.starts_with("ScanOpeTime") && !l.starts_with("ErrorLog")).collect()
    }

    pub fn describe(&self) -> Vec<String> {
        let mut o = vec![];
        o.push(format!("[0x0000] serial (u32 BE)            : {} ({:#010x})  = PWRON reply bytes +8..+12", self.serial, self.serial));
        o.push(format!("[0x0004] ShipDate                    : {}", self.ship_date.show()));
        o.push(format!("[0x0008] reserved 12 bytes           : {}", if self.reserved_08_all_ff { "all 0xff" } else { "NOT all 0xff (unusual)" }));
        o.push(format!("[0x0014] OptMag (u32) + date         : {} ({}), date {}  -> <serial>_OPT_MAG.BIN", self.opt_mag, self.opt_mag as f64 / 1000.0, self.opt_mag_date.show()));
        o.push(format!("[0x001c] SetDate                     : {}", self.set_date.show()));
        o.push(format!("[0x0020] StartDate                   : {}   (both -> <serial>_SETUP_INFO.BIN with serial and ShipDate)", self.start_date.show()));
        o.push(format!("[0x0024] LedCur R,G,B,IR             : {:?}; extra [{}, {}, {}] (UNKNOWN); date {}  -> <serial>_LED_CUR.BIN",
            &self.led_cur[..4], self.led_cur[4], self.led_cur[5], self.led_cur[6], self.led_cur_date.show()));
        o.push(format!("[0x0036] u16 (pad)                   : {:#06x}", self.word_36));
        o.push(format!("[0x0038] ErrorLog 100 x 8 bytes      : {} entries  -> <serial>_ERROR_LOG.BIN", self.error_log.len()));
        let mut codes: Vec<(u16, usize)> = vec![];
        for e in &self.error_log { match codes.iter_mut().find(|c| c.0 == e.code) { Some(c) => c.1 += 1, None => codes.push((e.code, 1)) } }
        if !self.error_log.is_empty() {
            let first = &self.error_log[0]; let last = self.error_log.last().unwrap();
            o.push(format!("         codes {}; first {} {:02}:{:02}, last {} {:02}:{:02}",
                codes.iter().map(|(c, n)| format!("{c:#06x} x{n}")).collect::<Vec<_>>().join(", "), first.date.show(), first.hour, first.min, last.date.show(), last.hour, last.min));
        }
        o.push(format!("[0x0358] GrayPix date                : {}", self.gray_pix_date.show()));
        for (i, l) in self.gray_pix.iter().enumerate() {
            let (ma, mb) = l.iter().fold((0u16, 0u16), |m, r| (m.0.max(r.0), m.1.max(r.1)));
            o.push(format!("[GrayPix list {}] {} of {} slots used; first word max {}, second word max {}  -> <serial>_GRAY_PIX.BIN", i + 1, l.len(), GRAY_PIX_LISTS[i], ma, mb));
        }
        for (label, at, date, p) in [("Nega (Scnrng)", off::NEGA_FFPF, self.nega_date, &self.nega), ("Posi (Scnrrv)", off::POSI_FFPF, self.posi_date, &self.posi)] {
            o.push(format!("[{at:#06x}] {label} BunkoCalib date {}  -> <serial>_{}_BUNKO.BIN and the {} input profile", date.show(),
                if label.starts_with("Nega") { "NEGA" } else { "POSI" }, if label.starts_with("Nega") { "NegaInput_RD3.prf (also B&W)" } else { "RevInput_RD3.prf" }));
            match p {
                None => o.push("         FFPF: not parseable".into()),
                Some(f) => {
                    o.push(format!("         FFPF v{} chunks [{}]; HUBC={} DEVC={} MAKE={} MODL={} DDEP={} HDEP={} MATR={}", f.version,
                        f.chunks.iter().map(|c| c.0.as_str()).collect::<Vec<_>>().join(","), f.meta("HUBC"), f.meta("DEVC"), f.meta("MAKE"), f.meta("MODL"), f.meta("DDEP"), f.meta("HDEP"), f.meta("MATR")));
                    for s in &f.stages {
                        o.push(format!("         {} (kind {},{}; io {:#x}->{:#x}):", s.name, s.kind.0, s.kind.1, s.io.0, s.io.1));
                        for (ri, r) in s.rows.iter().enumerate() {
                            o.push(format!("           ch{ri}: {}", r.iter().map(|x| format!("{x:+.6}")).collect::<Vec<_>>().join(" ")));
                        }
                    }
                }
            }
        }
        o.push(format!("[0x1ba4] ScanOpeTime 4 x u32         : {:?}  -> <serial>_SCAN_OPE_TIME.BIN; echoed back in INITIALIZE", self.scan_ope_time));
        o.push(format!("[0x1bb4] u32 (pad)                   : {:#x}", self.pad_1bb4));
        o.push(format!("[0x1bb8] OfdVolt 2 x u16 + date      : {:?}, {}  -> <serial>_OFD_VOLT.BIN", self.ofd_volt, self.ofd_volt_date.show()));
        o.push(format!("[0x1bc0] AdTiming 2 x u16 + date     : {:?}, {}  -> <serial>_AD_TIMING.BIN", self.ad_timing, self.ad_timing_date.show()));
        o
    }

    /// Field-by-field differences (for comparing two uploads of the same unit).
    pub fn compare(&self, b: &IdFile) -> Vec<String> {
        let mut o = vec![];
        macro_rules! cmp { ($name:expr, $f:ident) => { if self.$f != b.$f { o.push(format!("{}: {:?} -> {:?}", $name, self.$f, b.$f)); } } }
        cmp!("serial", serial); cmp!("ShipDate", ship_date); cmp!("OptMag", opt_mag); cmp!("OptMag date", opt_mag_date);
        cmp!("SetDate", set_date); cmp!("StartDate", start_date); cmp!("LedCur", led_cur); cmp!("LedCur date", led_cur_date);
        cmp!("GrayPix date", gray_pix_date); cmp!("Nega date", nega_date); cmp!("Posi date", posi_date);
        cmp!("ScanOpeTime", scan_ope_time); cmp!("OfdVolt", ofd_volt); cmp!("AdTiming", ad_timing);
        if self.gray_pix != b.gray_pix { o.push("GrayPix lists differ".into()); }
        if self.nega != b.nega { o.push("Nega FFPF profile differs".into()); }
        if self.posi != b.posi { o.push("Posi FFPF profile differs".into()); }
        if self.error_log != b.error_log { o.push(format!("ErrorLog: {} -> {} entries", self.error_log.len(), b.error_log.len())); }
        o
    }
}

/// Saved ID file of one unit: `<dir>/<serial>.bin`. `Ok(None)` = none saved; `Err` = unreadable or another unit's.
pub fn load_unit_file(dir: &Path, serial: u32) -> Result<Option<IdFile>, String> {
    let path = dir.join(format!("{serial}.bin"));
    let bytes = match std::fs::read(&path) {
        Ok(b) => b,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(format!("{}: {e}", path.display())),
    };
    let f = IdFile::decode(&bytes).map_err(|e| format!("{}: {e}", path.display()))?;
    if f.serial != serial { return Err(format!("{} belongs to unit {}", path.display(), f.serial)); }
    Ok(Some(f))
}

/// The serial of the saved unit, if exactly one is saved.
pub fn only_saved_unit(dir: &Path) -> Option<u32> {
    let mut serials = std::fs::read_dir(dir).ok()?.flatten()
        .filter_map(|e| e.file_name().to_str()?.strip_suffix(".bin")?.parse::<u32>().ok());
    let first = serials.next()?;
    serials.next().is_none().then_some(first)
}

/// Save an ID file for `load_unit_file`. Refuses to replace a saved setup date with a blank one.
pub fn save_unit_file(dir: &Path, bytes: &[u8]) -> Result<IdFile, String> {
    let f = IdFile::decode(bytes)?;
    if let Ok(Some(old)) = load_unit_file(dir, f.serial) {
        if old.set_date.is_set() && !f.set_date.is_set() {
            return Err(format!("this file has no setup date, but the saved one for unit {} does ({})", f.serial, old.set_date.show()));
        }
    }
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    std::fs::write(dir.join(format!("{}.bin", f.serial)), bytes).map_err(|e| e.to_string())?;
    Ok(f)
}

/// Build a synthetic ID file with the real layout and made-up values (tests / mock only).
pub fn synthetic() -> Vec<u8> {
    let mut b = vec![0xffu8; LEN];
    let put16 = |b: &mut Vec<u8>, o: usize, v: u16| b[o..o + 2].copy_from_slice(&v.to_be_bytes());
    let put32 = |b: &mut Vec<u8>, o: usize, v: u32| b[o..o + 4].copy_from_slice(&v.to_be_bytes());
    let date = |b: &mut Vec<u8>, o: usize, y: u16, m: u8, d: u8| { b[o..o + 2].copy_from_slice(&y.to_be_bytes()); b[o + 2] = m; b[o + 3] = d; };
    put32(&mut b, 0, 3_100_001); date(&mut b, 4, 2001, 2, 3);
    put32(&mut b, 0x14, 580); date(&mut b, 0x18, 2001, 2, 3);
    date(&mut b, 0x1c, 2002, 4, 5);
    for (i, v) in [60u16, 120, 130, 110, 9, 12, 9].iter().enumerate() { put16(&mut b, 0x24 + 2 * i, *v); }
    date(&mut b, 0x32, 2001, 2, 3); put16(&mut b, 0x36, 0);
    for i in 0..3 { let o = 0x38 + 8 * i; date(&mut b, o, 2003, 1, 1 + i as u8); b[o + 4] = 10; b[o + 5] = 20; put16(&mut b, o + 6, 0xf019); }
    date(&mut b, 0x358, 2001, 2, 3);
    for (i, (x, y)) in [(1u16, 100u16), (2, 200), (3, 300)].iter().enumerate() { put16(&mut b, 0x35c + 4 * i, *x); put16(&mut b, 0x35e + 4 * i, *y); }
    put16(&mut b, 0x35c + 4 * 500, 7); put16(&mut b, 0x35e + 4 * 500, 70);
    for (o, posi) in [(0x148c, false), (0x1818, true)] {
        date(&mut b, o, 2001, 2, 3);
        let f = synthetic_ffpf(if posi { "Scnrrv" } else { "Scnrng" }, posi);
        b[o + 4..o + 4 + f.len()].copy_from_slice(&f);
    }
    for (i, v) in [1000u32, 800, 10, 50].iter().enumerate() { put32(&mut b, 0x1ba4 + 4 * i, *v); }
    put32(&mut b, 0x1bb4, 0);
    put16(&mut b, 0x1bb8, 100); put16(&mut b, 0x1bba, 160); date(&mut b, 0x1bbc, 2001, 2, 3);
    put16(&mut b, 0x1bc0, 0); put16(&mut b, 0x1bc2, 166); date(&mut b, 0x1bc4, 2000, 1, 1);
    b
}

/// A synthetic 904-byte FFPF profile with the observed structure (identity-ish made-up values).
pub fn synthetic_ffpf(devc: &str, posi: bool) -> Vec<u8> {
    let mut d = vec![0u8; off::FFPF_LEN];
    d[..4].copy_from_slice(b"FFPF");
    let w = |d: &mut Vec<u8>, o: usize, v: u32| d[o..o + 4].copy_from_slice(&v.to_le_bytes());
    w(&mut d, 4, 1); w(&mut d, 12, 8);
    let meta: [(&[u8; 4], &str); 7] = [(b"HUBC", "DippA"), (b"DEVC", devc), (b"MAKE", "MAKER"), (b"MODL", "MODEL"), (b"DDEP", "12"), (b"HDEP", "12"), (b"MATR", "None")];
    // DATA chunk at 112, size 652; metadata after it
    d[16..20].copy_from_slice(b"DATA"); w(&mut d, 20, 112); w(&mut d, 24, 652);
    let mut mo = 764usize;
    for (k, (t, v)) in meta.iter().enumerate() {
        let o = 28 + 12 * k;
        d[o..o + 4].copy_from_slice(*t); w(&mut d, o + 4, mo as u32); w(&mut d, o + 8, v.len() as u32 + 1);
        d[mo..mo + v.len()].copy_from_slice(v.as_bytes());
        mo += (v.len() + 1 + 3) & !3;
    }
    let mut p = 112usize;
    w(&mut d, p, 1); p += 4;
    let f = |d: &mut Vec<u8>, o: usize, x: f64| d[o..o + 8].copy_from_slice(&x.to_le_bytes());
    for (name, a, b, nl) in [("INPUT_1DLUT_1", 3u32, 2u32, 16usize), ("INPUT_MTX", 2, 4, 12), ("INPUT_1DLUT_2", 3, 2, 16)] {
        w(&mut d, p, a); w(&mut d, p + 4, b); w(&mut d, p + 8, nl as u32);
        d[p + 12..p + 12 + name.len()].copy_from_slice(name.as_bytes());
        let q = p + 12 + nl; w(&mut d, q, 0x124); w(&mut d, q + 4, 0x124);
        let data = q + 8 + 36;
        if name == "INPUT_MTX" {
            for r in 0..3 { for c in 0..3 { f(&mut d, data + 8 * (r * 10 + c), if r == c { 1.05 } else { -0.02 }); } if posi { f(&mut d, data + 8 * (r * 10 + 3), 5.0); } }
            p = data + 240;
        } else {
            for r in 0..3 { f(&mut d, data + 8 * (r * 4 + 1), if name.ends_with('2') { 1.0 + 0.05 * r as f64 } else { 1.0 }); }
            p = data + 96;
        }
    }
    w(&mut d, p, 2);
    d
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn synthetic_decodes() {
        let b = synthetic();
        let f = IdFile::decode(&b).unwrap();
        assert_eq!(f.serial, 3_100_001);
        assert_eq!(f.ship_date, Date { y: 2001, m: 2, d: 3 });
        assert!(f.reserved_08_all_ff);
        assert_eq!(f.opt_mag, 580);
        assert_eq!(f.start_date.show(), "never set (ffff ff ff)");
        assert_eq!(f.led_cur, [60, 120, 130, 110, 9, 12, 9]);
        assert_eq!(f.led_cur_date, Date { y: 2001, m: 2, d: 3 });
        assert_eq!(f.error_log.len(), 3);
        assert_eq!(f.error_log[1].code, 0xf019);
        assert_eq!(f.gray_pix[0].len(), 3);
        assert_eq!(f.gray_pix[1], vec![(7, 70)]);
        assert!(f.gray_pix[2].is_empty());
        let n = f.nega.as_ref().unwrap();
        assert_eq!(n.meta("DEVC"), "Scnrng");
        assert_eq!(n.stages.iter().map(|s| s.name.as_str()).collect::<Vec<_>>(), ["INPUT_1DLUT_1", "INPUT_MTX", "INPUT_1DLUT_2"]);
        assert_eq!(n.stage("INPUT_MTX").unwrap().rows[0][0], 1.05);
        assert_eq!(n.stage("INPUT_1DLUT_2").unwrap().rows[2][1], 1.1);
        assert_eq!((n.data_head, n.data_tail), (1, 2));
        assert_eq!(f.posi.as_ref().unwrap().stage("INPUT_MTX").unwrap().rows[1][3], 5.0);
        assert_eq!(f.scan_ope_time, [1000, 800, 10, 50]);
        assert_eq!(f.ofd_volt, [100, 160]);
        assert_eq!(f.ad_timing_date, Date { y: 2000, m: 1, d: 1 });
        let p = f.initialize_params();
        assert_eq!(&p[8..12], &1000u32.to_be_bytes());
        assert_eq!(&p[0x1c..0x20], &[0x07, 0xd2, 4, 5]);
        assert!(f.describe().iter().any(|l| l.contains("INPUT_MTX")));
        assert!(f.compare(&f).is_empty());
        let mut b2 = b.clone(); b2[0x1ba7] += 1;
        assert_eq!(f.compare(&IdFile::decode(&b2).unwrap()).len(), 1);
        assert!(IdFile::decode(&b[..100]).is_err());
    }
    #[test]
    fn saved_unit_files() {
        let dir = std::env::temp_dir().join(format!("sp500-units-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let b = synthetic();
        assert_eq!(load_unit_file(&dir, 3_100_001), Ok(None));
        let saved = save_unit_file(&dir, &b).unwrap();
        assert_eq!(load_unit_file(&dir, 3_100_001).unwrap().unwrap(), saved);
        // normal use is not a change; a blank setup date is, and it must not replace the saved date
        let mut used = b.clone(); used[0x1ba7] += 1; used[0x38 + 8 * 3..0x38 + 8 * 4].copy_from_slice(&[7, 0xd4, 1, 1, 1, 1, 0xf0, 0x27]);
        assert!(saved.calibration_changes(&IdFile::decode(&used).unwrap()).is_empty());
        let mut blank = b.clone(); blank[0x1c..0x20].fill(0);
        assert_eq!(saved.calibration_changes(&IdFile::decode(&blank).unwrap()), ["SetDate: 2002-04-05 -> 0000-00-00 (zero)"]);
        assert!(save_unit_file(&dir, &blank).is_err());
        assert_eq!(load_unit_file(&dir, 3_100_001).unwrap().unwrap(), saved);
        assert_eq!(only_saved_unit(&dir), Some(3_100_001));
        std::fs::write(dir.join("42.bin"), &b).unwrap();
        assert_eq!(only_saved_unit(&dir), None);
        assert!(load_unit_file(&dir, 42).is_err());
        std::fs::write(dir.join("3100001.bin"), &b[..99]).unwrap();
        assert!(load_unit_file(&dir, 3_100_001).is_err());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn nega_input_profile_extracts_valid_and_rejects_invalid() {
        let b = synthetic();
        let f = IdFile::decode(&b).unwrap();
        let p = f.nega_input_profile().expect("synthetic nega profile must be valid");
        assert!((p.mtx[0][0] - 1.05).abs() < 1e-5);
        assert!((p.mtx[0][1] + 0.02).abs() < 1e-5);
        assert!((p.mtx[1][1] - 1.05).abs() < 1e-5);
        assert!((p.gain[0] - 1.00).abs() < 1e-5);
        assert!((p.gain[1] - 1.05).abs() < 1e-5);
        assert!((p.gain[2] - 1.10).abs() < 1e-5);

        let mut bad = f.clone();
        bad.nega.as_mut().unwrap().stages.iter_mut()
            .find(|s| s.name == "INPUT_MTX").unwrap().rows[0][0] = f64::NAN;
        assert!(bad.nega_input_profile().is_none());

        let mut bad2 = f;
        bad2.nega.as_mut().unwrap().stages.iter_mut()
            .find(|s| s.name == "INPUT_1DLUT_2").unwrap().rows[1][1] = 3.5;
        assert!(bad2.nega_input_profile().is_none());
    }
}
