//! Scan operations and the "Quick scan" flow (see docs/SCAN_FLOW.md).
//!
//! Per-roll order (owner-confirmed, firmware-consistent):
//! 1. **Prescan the whole roll forward**, frame 1..N (FIRST_PRESCAN for frame 1, PRESCAN after).
//! 2. The film travels back. The operator adjusts frames **in reverse order** (N..1) and confirms
//!    each one; every confirmed frame is **queued** for fine scan.
//! 3. A scan worker fine-scans the queue in **reverse order, N..1, concurrently with the
//!    adjustment** (it waits if the next frame is not confirmed yet) and writes each output as it
//!    finishes. The FINESCAN request has no direction field [CODE]; the order is the host's.
//!
//! The legacy job-folder + output/print step is skipped: files go straight to the output folder.
//!
//! Labels: request ECs, lengths and the FINESCAN frame/mode fields are [CODE]; all other payload
//! values are zero-filled [ESTIMATE] unless a payload file captured from XP supplies them.
//! Image geometry fields (`geom`) are MOCK-DEFINED; on hardware the block is saved as .bin when
//! the geometry cannot be determined.
use crate::edb::Edb;
use crate::packed::{self, Frame10, PackInfo};
use crate::payload::{finescan, Builder};
use crate::session::EdbClient;
use crate::transport::Transport;
use crate::render::Adjust;
use crate::{dtm, ec, ids, Error, Result};
use std::sync::{Arc, Condvar, Mutex};
use std::collections::HashMap;
use std::path::PathBuf;

/// Offsets of image geometry inside the scan response / completion indication payloads.
/// **MOCK-DEFINED**: the real positions are UNKNOWN (0xb10e has u32x18 at +4 [CODE layout]; one of
/// them probably carries sizes [ESTIMATE]). Determine on hardware by comparing H4 captures with
/// block lengths.
pub mod geom {
    pub const XSIZE: usize = 0x0c;
    pub const YSIZE: usize = 0x10;
    pub const DUMMY: usize = 0x14;
    pub const PLANES: usize = 0x18;
    pub const TAG: usize = 0x1c;
    pub const FRAME: usize = 0x20;
}

/// MOCK-DEFINED image geometry inside the 280 opaque bytes of 0xb10e / 0xb115 (+0x4c..). The tag area
/// (tag / size) of those indications is [CODE], see `prescan.rs`; the geometry position is not.
pub mod pgeom {
    pub const XSIZE: usize = 0x4c;
    pub const YSIZE: usize = 0x50;
    pub const DUMMY: usize = 0x54;
    pub const PLANES: usize = 0x58;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FilmType { ColorNeg, ColorPos, BwNeg }
impl FilmType {
    pub const ALL: [FilmType; 3] = [FilmType::ColorNeg, FilmType::ColorPos, FilmType::BwNeg];
    pub fn label(self) -> &'static str { match self { Self::ColorNeg => "Colour negative", Self::ColorPos => "Colour positive (slide)", Self::BwNeg => "B&W negative" } }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Carrier { Strip135, Mount135, Aps240 }
impl Carrier {
    pub const ALL: [Carrier; 3] = [Carrier::Strip135, Carrier::Mount135, Carrier::Aps240];
    pub fn label(self) -> &'static str { match self { Self::Strip135 => "135 strip / roll (NC)", Self::Mount135 => "135 mounted slides (SC)", Self::Aps240 => "240 / APS (IX)" } }
}
/// Fine-scan modes = the 4 FINESCAN mode bits (0x400/0x800/0x1000/0x2000) [CODE];
/// their mapping to output sizes is [ESTIMATE].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Resolution { Mode0, Mode1, Mode2, Mode3 }
impl Resolution {
    pub const ALL: [Resolution; 4] = [Resolution::Mode0, Resolution::Mode1, Resolution::Mode2, Resolution::Mode3];
    pub fn bit(self) -> u32 { [0x400, 0x800, 0x1000, 0x2000][self as usize] }
    pub fn label(self) -> &'static str { ["Mode 0 (smallest?)", "Mode 1", "Mode 2", "Mode 3 (largest?)"][self as usize] }
}

/// Which prescan request to use. ScanMain has two prescan sequences: `HSearchPI` sends
/// FIRST_PRESCAN_EXECUTION 0x3112 ("fast prescan", FUN_004169c0) and `NSearchPI` sends
/// PRESCAN_EXECUTION 0x310c (FUN_0041d430) [CODE]. Which one a normal 135 roll uses is UNKNOWN.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PrescanKind {
    /// 0x3112 for frame 1 (gives the roll base density 0xb114), 0x310c afterwards. [ESTIMATE default]
    FirstThenNormal,
    /// 0x310c for every frame.
    AllNormal,
    /// 0x3112 for every frame.
    AllFast,
}
impl PrescanKind {
    pub fn fast_for(self, frame: u32) -> bool { match self { Self::FirstThenNormal => frame == 1, Self::AllNormal => false, Self::AllFast => true } }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Format { Jpeg, Tiff16, Png }
impl Format {
    pub const ALL: [Format; 3] = [Format::Jpeg, Format::Tiff16, Format::Png];
    pub fn ext(self) -> &'static str { match self { Self::Jpeg => "jpg", Self::Tiff16 => "tif", Self::Png => "png" } }
    pub fn label(self) -> &'static str { match self { Self::Jpeg => "JPEG (8-bit)", Self::Tiff16 => "TIFF 16-bit", Self::Png => "PNG 8-bit" } }
}

#[derive(Debug, Clone)]
pub struct QuickScanConfig {
    pub carrier: Carrier,
    pub film: FilmType,
    pub resolution: Resolution,
    pub format: Format,
    pub jpeg_quality: u8,
    pub also_raw: bool,
    pub prescan_kind: PrescanKind,
    pub out_dir: PathBuf,
    pub roll: String,
    pub frames: u32,
    pub eject_at_end: bool,
    /// Override geometry for blocks (e.g. determined on hardware): xsize, ysize, dummy, planes.
    pub geom_override: Option<PackInfo>,
    /// Payloads captured from the XP software: ec -> full payload (see `load_payload_file`).
    pub payloads: HashMap<u16, Vec<u8>>,
    /// After INITIALIZE OK: listen this long (read-only) for state / film / message indications.
    pub settle_ms: u32,
    /// Then wait up to this long for a film indication (0xb11e / 0xb11f) or a carrier status report.
    pub film_wait_ms: u32,
    /// Prescan even if neither a film indication nor a carrier report was seen (default false).
    pub prescan_force: bool,
    /// Between PWRON and INITIALIZE, power the film carrier up the way ScanMain does: CY_VERSION_TABLE
    /// 0x3493 then CY_AFC_FEED 0x3440 [CODE ScanMain CScnEvsSSStart states 2..4]. Default true (only ever
    /// sent after an explicit --allow-hw PWRON). Without it the carrier is never powered [CODE fw
    /// zCyMan_0_m0_1e12s1p: Cy_Cmn_CyPowerOn only on 0x3493].
    pub carrier_init: bool,
    /// 135 auto-carrier feed lengths for 0x3440 (ScanMain registry 135AfcFeedFull / 135AfcFeedHalf; clamped
    /// like ScanMain to 3600..4000 / 1900..2000). Default 3810 / 1940 = the values in the Frontier
    /// controller's registry [DATA].
    pub afc_feed: (u16, u16),
    /// How long to wait for the carrier's 0x7493 (carrier power + 1 s + version exchange).
    pub carrier_timeout_ms: u32,
}
impl Default for QuickScanConfig {
    fn default() -> Self {
        Self { carrier: Carrier::Strip135, film: FilmType::ColorNeg, resolution: Resolution::Mode1, format: Format::Jpeg,
               jpeg_quality: 92, also_raw: false, prescan_kind: PrescanKind::FirstThenNormal, out_dir: PathBuf::from("scans"), roll: "roll".into(), frames: 6,
               eject_at_end: false, geom_override: None, payloads: HashMap::new(), settle_ms: 8_000, film_wait_ms: 30_000, prescan_force: false,
               carrier_init: true, afc_feed: (3810, 1940), carrier_timeout_ms: 60_000 }
    }
}

/// Text file: one payload per line, `<ec hex> <payload hex bytes...>`, `#` comments. The payload
/// must include the leading src/dst oids, exactly as captured from XP (big-endian wire order).
pub fn load_payload_file(text: &str) -> std::result::Result<HashMap<u16, Vec<u8>>, String> {
    let mut m = HashMap::new();
    for (n, line) in text.lines().enumerate() {
        let line = line.split('#').next().unwrap().trim();
        if line.is_empty() { continue; }
        let mut it = line.split_whitespace();
        let ec_s = it.next().unwrap().trim_start_matches("0x");
        let ec_ = u16::from_str_radix(ec_s, 16).map_err(|e| format!("line {}: ec: {e}", n + 1))?;
        let hex: String = it.collect::<String>();
        if hex.len() % 2 != 0 { return Err(format!("line {}: odd hex length", n + 1)); }
        let b = (0..hex.len()).step_by(2).map(|i| u8::from_str_radix(&hex[i..i + 2], 16)).collect::<std::result::Result<Vec<_>, _>>()
            .map_err(|e| format!("line {}: {e}", n + 1))?;
        m.insert(ec_, b);
    }
    Ok(m)
}

#[derive(Debug, Clone)]
pub enum Event {
    Step(String),
    Warn(String),
    /// Forward prescan finished for this frame (arrives in order 1..N).
    Prescan { frame: u32, img: Frame10 },
    PrescanDone { frames: u32 },
    /// The worker needs this frame (next in reverse order) but it is not confirmed yet.
    Waiting { frame: u32 },
    FineStart { frame: u32 },
    Saved { frame: u32, path: PathBuf },
    FrameDone { frame: u32 },
    Done { saved: usize },
    Failed(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FrameState {
    /// Not prescanned yet.
    Pending,
    Prescanned,
    /// Operator is working on it (selected / changed) but has not pressed Enter.
    Adjusting,
    /// Confirmed; in the fine-scan queue.
    Queued,
    Scanning,
    Done,
    Failed,
}
impl FrameState {
    pub fn label(self) -> &'static str {
        match self { Self::Pending => "waiting for prescan", Self::Prescanned => "prescanned", Self::Adjusting => "adjusting", Self::Queued => "confirmed, queued",
                     Self::Scanning => "scanning", Self::Done => "done", Self::Failed => "failed" }
    }
}

#[derive(Debug, Clone)]
pub struct FrameSlot { pub state: FrameState, pub adjust: Adjust, pub outputs: Vec<PathBuf>, pub error: Option<String> }

/// Shared roll state between the operator side (GUI/CLI) and the fine-scan worker.
#[derive(Debug)]
pub struct Pipeline {
    /// Index = frame number - 1.
    pub frames: Vec<FrameSlot>,
    pub prescan_done: bool,
    pub cancel: bool,
    /// Frame the worker is currently blocked on (not confirmed yet).
    pub waiting_for: Option<u32>,
    pub scanning: Option<u32>,
    pub finished: bool,
}
pub type Shared = Arc<(Mutex<Pipeline>, Condvar)>;

pub fn new_pipeline(n: u32) -> Shared {
    let frames = (0..n).map(|_| FrameSlot { state: FrameState::Pending, adjust: Adjust::default(), outputs: vec![], error: None }).collect();
    Arc::new((Mutex::new(Pipeline { frames, prescan_done: false, cancel: false, waiting_for: None, scanning: None, finished: false }), Condvar::new()))
}

/// Operator confirms a frame (Enter): it joins the fine-scan queue. Only possible once the whole
/// roll is prescanned. Returns false if the frame cannot be confirmed (yet / any more).
pub fn confirm(sh: &Shared, frame: u32, adjust: Adjust) -> bool {
    let (m, cv) = &**sh;
    let mut g = m.lock().unwrap();
    if !g.prescan_done { return false; }
    let Some(slot) = g.frames.get_mut(frame as usize - 1) else { return false };
    if !matches!(slot.state, FrameState::Prescanned | FrameState::Adjusting) { return false; }
    slot.adjust = adjust;
    slot.state = FrameState::Queued;
    cv.notify_all();
    true
}
/// The operator is working on a frame (selected / sliders moved) but has not confirmed it.
pub fn mark_adjusting(sh: &Shared, frame: u32, adjust: Adjust) {
    let (m, _) = &**sh;
    let mut g = m.lock().unwrap();
    if let Some(slot) = g.frames.get_mut(frame as usize - 1) {
        if matches!(slot.state, FrameState::Prescanned | FrameState::Adjusting) { slot.state = FrameState::Adjusting; slot.adjust = adjust; }
    }
}
/// "Accept all as-is": confirm every frame not yet confirmed, highest frame number first.
pub fn confirm_all(sh: &Shared) -> u32 {
    let (m, cv) = &**sh;
    let mut g = m.lock().unwrap();
    if !g.prescan_done { return 0; }
    let mut n = 0;
    for slot in g.frames.iter_mut().rev() {
        if matches!(slot.state, FrameState::Prescanned | FrameState::Adjusting) { slot.state = FrameState::Queued; n += 1; }
    }
    cv.notify_all();
    n
}
pub fn request_cancel(sh: &Shared) { let (m, cv) = &**sh; m.lock().unwrap().cancel = true; cv.notify_all(); }

/// A fetched image block.
#[derive(Debug, Clone)]
pub struct Block { pub bytes: Vec<u8>, pub geom: Option<PackInfo>, pub tag: u32 }

fn rd32(p: &[u8], o: usize) -> u32 { p.get(o..o + 4).map(|s| u32::from_be_bytes([s[0], s[1], s[2], s[3]])).unwrap_or(0) }

fn plausible_geom(pi: PackInfo) -> bool { pi.xsize > pi.dummy && pi.xsize % 3 == 0 && pi.xsize < 20000 && pi.ysize > 0 && pi.ysize < 20000 && (pi.planes == 3 || pi.planes == 4) }

/// Geometry + tag at the MOCK-DEFINED `geom` offsets (fine-scan replies of the mock).
pub fn geom_from(p: &[u8]) -> Option<(PackInfo, u32)> {
    let pi = PackInfo { xsize: rd32(p, geom::XSIZE) as usize, ysize: rd32(p, geom::YSIZE) as usize, dummy: rd32(p, geom::DUMMY) as usize, planes: rd32(p, geom::PLANES) as usize };
    plausible_geom(pi).then_some((pi, rd32(p, geom::TAG)))
}
/// Geometry at the MOCK-DEFINED `pgeom` offsets of a prescan completion.
pub fn pgeom_from(p: &[u8]) -> Option<PackInfo> {
    let pi = PackInfo { xsize: rd32(p, pgeom::XSIZE) as usize, ysize: rd32(p, pgeom::YSIZE) as usize, dummy: rd32(p, pgeom::DUMMY) as usize, planes: rd32(p, pgeom::PLANES) as usize };
    plausible_geom(pi).then_some(pi)
}

/// What the scanner reported after INITIALIZE (read-only observation, see `Scanner::settle`).
#[derive(Debug, Clone, Default)]
pub struct Readiness {
    /// gmb root state of the last 0xb105 (+0x38), if any arrived.
    pub gmb_state: Option<u32>,
    /// The carrier block of the last 0xb105 was not all zero.
    pub carrier_reported: bool,
    /// Decoded carrier block of the last 0xb105 (or 0x7493).
    pub carrier: Option<crate::status::CarrierStatus>,
    /// The carrier reported a serial-link error (0xb129 0x14b4 or the error bits in its status block).
    pub carrier_link_error: bool,
    /// Film indication seen (0xb11e 135 / 0xb11f 240).
    pub film: Option<u16>,
    /// Decoded 0xb105 / 0xb129 / film lines, in order.
    pub notes: Vec<String>,
}
impl Readiness {
    /// Film indication, or a carrier that is identified, initialised and has no link error.
    /// (0.2.5 accepted any non-zero carrier block; the 0.2.5 hardware run showed a block that only
    /// carried the link-error bits, so that is no longer enough.)
    pub fn ready_for_prescan(&self) -> bool {
        !self.carrier_link_error && (self.film.is_some() || self.carrier.map_or(false, |c| c.ready()))
    }
    pub fn carrier_text(&self) -> String {
        match (&self.carrier, self.carrier_link_error) {
            (_, true) => format!("LINK ERROR (the scanner cannot talk to the film carrier: message 0x14b4{})",
                self.carrier.map(|c| format!("; {}", c.describe())).unwrap_or_default()),
            (Some(c), _) if c.ready() => format!("ready ({})", c.describe()),
            (Some(c), _) if !c.all_zero() => format!("reported but NOT ready ({})", c.describe()),
            _ => "has not reported (carrier block all zero / no 0xb105)".into(),
        }
    }
    pub fn summary(&self) -> String {
        format!("gmb state {}; carrier {}; film {}", self.gmb_state.map(|s| s.to_string()).unwrap_or_else(|| "not reported".into()),
            self.carrier_text(), self.film.map(|e| ec::name(e).to_string()).unwrap_or_else(|| "no film indication".into()))
    }
}

pub struct Scanner<T: Transport> { pub c: EdbClient<T>, pub film_seen: Option<u16> }

impl<T: Transport> Scanner<T> {
    pub fn new(c: EdbClient<T>) -> Self { Self { c, film_seen: None } }
    fn o() -> (u16, u16) { (ids::oid::PC_SCANMAIN, ids::oid::GMB_MAIN) }

    fn payload(&self, cfg: Option<&QuickScanConfig>, ec_: u16, len: usize) -> Vec<u8> {
        if let Some(p) = cfg.and_then(|c| c.payloads.get(&ec_)) { return p.clone(); }
        let (o, g) = Self::o();
        Builder::new(o, g).pad_to(len).finish()
    }

    fn req(&mut self, ec_: u16, payload: Vec<u8>, timeout_ms: u32) -> Result<Edb> {
        let r = self.c.request_timeout(ids::oid::GMB_MAIN, ec_, payload, timeout_ms)?;
        let st = rd32(&r.payload, 4);
        if st != 0 {
            let why = if r.ec == 0x7102 { "INITIALIZE FAILED (hardware 0.2.3: the scanner's UPLOAD 0x3128 was not answered in time)" } else { "meaning UNKNOWN; non-zero is treated as an error" };
            self.c.log.note(format!("{} returned result {st:#x}: {why}", ec::name(r.ec)));
        }
        Ok(r)
    }

    /// Link-up: announce our oid and ask for the scanner's main object. Routing only.
    pub fn link_up(&mut self) -> Result<bool> {
        self.c.notify_route(ids::oid::PC_SCANMAIN)?;
        self.c.resolve_route(ids::oid::GMB_MAIN)?;
        let _ = self.c.listen(1500)?;
        Ok(self.c.remote_oids.contains(&ids::oid::GMB_MAIN))
    }
    /// PWRON; returns the reply whatever its status (callers decode it). While waiting, scanner-initiated
    /// requests (0x3128 UPLOAD) are serviced by the session.
    pub fn power_on_raw(&mut self) -> Result<Edb> {
        let p = self.payload(None, ec::PWRON, 4);
        let r = self.req(ec::PWRON, p, 60_000)?;
        if r.payload.len() >= 12 { self.c.unit_id4 = Some([r.payload[8], r.payload[9], r.payload[10], r.payload[11]]); }
        Ok(r)
    }
    pub fn initialize_raw(&mut self, cfg: Option<&QuickScanConfig>) -> Result<Edb> { let p = self.payload(cfg, ec::INITIALIZE, 0x24); self.req(ec::INITIALIZE, p, 60_000) }
    /// PWRON; a non-zero status is an error (`Error::Device(status)`) [0 = OK: CODE; hardware 0.2.3: PWRON 0].
    pub fn power_on(&mut self) -> Result<Edb> { let r = self.power_on_raw()?; Self::ok_status(r) }
    /// INITIALIZE; status 1 = failed (hardware 0.2.3: the scanner's UPLOAD was not serviced) -> `Error::Device(1)`.
    pub fn initialize(&mut self, cfg: Option<&QuickScanConfig>) -> Result<Edb> { let r = self.initialize_raw(cfg)?; Self::ok_status(r) }
    fn ok_status(r: Edb) -> Result<Edb> { match rd32(&r.payload, 4) { 0 => Ok(r), st => Err(Error::Device(st)) } }

    /// Did the carrier report a serial-link error so far (0xb129 0x14b4 from CyMain, or the error bits in
    /// a 0xb105 carrier block)? Read from the session's state history; nothing is sent.
    pub fn carrier_link_error_seen(&self) -> bool {
        let mut rd = Readiness::default();
        for e in &self.c.state_history { Self::note_readiness(&mut rd, e); }
        rd.carrier_link_error
    }

    /// CY_VERSION_TABLE 0x3493 payload (0x54 bytes): oids {0x3101, 0x3401}, then the carrier firmware
    /// version table = 4 entries x {u16 carrier type, u16 sub type, char[16] version} [CODE fw
    /// zCyMan_0_m0Ee122s* memcpy(Cy_CmnVerStr, payload+4, 0x50); Cy_Cmn_CmpVerStr]. ScanMain puts one
    /// entry {1, 1, <version string from CYA25.CBF>} there [CODE ScanMain FUN_0043fa20]. **We send an
    /// all-zero table**: Cy_Cmn_CmpVerStr then finds no entry for the carrier and reports "same version",
    /// so the carrier firmware update path (0x3125 file request, flash write) is never entered [CODE].
    pub fn cy_version_table_payload() -> Vec<u8> {
        let mut p = vec![0u8; 0x54];
        p[0..2].copy_from_slice(&ids::oid::PC_SCANMAIN.to_be_bytes());
        p[2..4].copy_from_slice(&0x3401u16.to_be_bytes());
        p
    }
    /// CY_AFC_FEED 0x3440 payload (0xc bytes): oids {0x3101, 0x3401}, u16 full-frame feed, u16 half-frame
    /// feed, 4 zero bytes; values clamped exactly like ScanMain FUN_0043fbd0 [CODE].
    pub fn cy_afc_feed_payload(full: u16, half: u16) -> Vec<u8> {
        let full = full.clamp(0xe10, 4000);
        let half = half.clamp(0x76c, 2000);
        let mut p = vec![0u8; 0xc];
        p[0..2].copy_from_slice(&ids::oid::PC_SCANMAIN.to_be_bytes());
        p[2..4].copy_from_slice(&0x3401u16.to_be_bytes());
        p[4..6].copy_from_slice(&full.to_be_bytes());
        p[6..8].copy_from_slice(&half.to_be_bytes());
        p
    }

    /// The ScanMain step between PWRON OK and INITIALIZE that powers the film carrier [CODE ScanMain
    /// CScnEvsSSStart: PWRON reply -> 0x3493 -> its reply -> 0x3440 -> its reply -> ... -> INITIALIZE].
    /// In the firmware, CyMain powers the carrier only when 0x3493 arrives and the carrier is seated and
    /// latched (Cy_Cmn_GetCySet: DSR and lock lines) [CODE zCyMan_0_m0_1e12s1p]; it then switches carrier
    /// power on, waits 1 s, exchanges version packets with the carrier and replies 0x7493 with the
    /// carrier status. Refuses (sends nothing) if the carrier already reported a serial-link error.
    /// Returns the decoded carrier status from 0x7493 and whether 0x3440 was answered.
    pub fn carrier_power_on(&mut self, cfg: &QuickScanConfig) -> Result<(Option<crate::status::CarrierStatus>, Option<bool>)> {
        // 0.2.11: a 0x14b4 during PWRON no longer stops the carrier power-on. ScanMain sends 0x3493 on
        // PWRON OK without looking at 0x14b4 [CODE ScanMain FUN_0043f220 -> FUN_0043fa20]. The 0.2.9 and
        // 0.2.10 runs reported 0x14b4 ~4 s after PWRON, before the PWRON reply, and 0.2.6..0.2.10 then
        // skipped 0x3493 [DATA]. Whether 0x3493 clears that error is not known [ESTIMATE]; the reply and
        // S7c show the result.
        if self.carrier_link_error_seen() {
            self.c.log.note("carrier power-on: the scanner reported a carrier serial-link error (0x14b4) during PWRON; sending 0x3493 anyway, as ScanMain does (0.2.11 recovery attempt)");
        }
        let p = cfg.payloads.get(&ec::CY_VERSION_TABLE).cloned().unwrap_or_else(Self::cy_version_table_payload);
        self.c.log.note(format!("carrier power-on: {} (all-zero version table: no carrier firmware update can be triggered)", ec::name(ec::CY_VERSION_TABLE)));
        let r = self.c.request_timeout(ids::oid::GMB_MAIN, ec::CY_VERSION_TABLE, p, cfg.carrier_timeout_ms)?;
        let cs = r.payload.get(4..0x14).and_then(crate::status::CarrierStatus::decode);
        self.c.log.note(crate::status::cy_version_reply(&r.payload).unwrap_or_else(|| format!("0x7493 len {}", r.payload.len())));
        let fp = cfg.payloads.get(&ec::CY_AFC_FEED).cloned().unwrap_or_else(|| Self::cy_afc_feed_payload(cfg.afc_feed.0, cfg.afc_feed.1));
        let feed = match self.c.request_timeout(ids::oid::GMB_MAIN, ec::CY_AFC_FEED, fp, 10_000) {
            Ok(_) => Some(true),
            Err(Error::Timeout) => { self.c.log.note("no reply to CY_AFC_FEED 0x3440 within 10 s (not fatal; the reply format is UNKNOWN)"); Some(false) }
            Err(e) => return Err(e),
        };
        Ok((cs, feed))
    }

    /// Diagnostic watch (read-only): listen for `ms` and return one decoded line per state / carrier /
    /// message / film indication, with the time since the watch started. Nothing is sent; scanner
    /// requests (UPLOAD) keep being serviced by the session.
    pub fn watch(&mut self, ms: u32) -> Result<(Vec<String>, Readiness)> {
        let t0 = std::time::Instant::now();
        let deadline = t0 + std::time::Duration::from_millis(ms as u64);
        let mut rd = Readiness::default();
        for e in &self.c.state_history.clone() { Self::note_readiness(&mut rd, e); }
        let mut lines = vec![format!("+0.0 s start: {}", rd.summary())];
        loop {
            let left = deadline.saturating_duration_since(std::time::Instant::now()).as_millis() as u32;
            if left == 0 { break; }
            match self.c.recv_timeout(left.min(500)) {
                Ok(e) => {
                    let n = rd.notes.len();
                    Self::note_readiness(&mut rd, &e);
                    let txt = if rd.notes.len() > n { rd.notes.last().cloned().unwrap_or_default() }
                        else { crate::status::describe_ec(e.ec, &e.payload).unwrap_or_else(|| format!("{} {:04x}->{:04x} len {}", ec::name(e.ec), e.sid, e.did, e.payload.len())) };
                    let line = format!("+{:.1} s {}", t0.elapsed().as_secs_f32(), txt);
                    self.c.log.note(format!("WATCH {line}"));
                    lines.push(line);
                    self.c.inbox.push_back(e);
                }
                Err(Error::Timeout) => {}
                Err(e) => return Err(e),
            }
        }
        if rd.film.is_some() { self.film_seen = rd.film; }
        lines.push(format!("+{:.1} s end: {}", t0.elapsed().as_secs_f32(), rd.summary()));
        Ok((lines, rd))
    }

    /// Wait for a film indication (0xb11e 135 / 0xb11f 240). Returns the ec seen.
    pub fn wait_film(&mut self, ms: u32) -> Result<Option<u16>> {
        let is_film = |e: u16| e == ec::IND_FILM_135 || e == ec::IND_FILM_240;
        let deadline = std::time::Instant::now() + std::time::Duration::from_millis(ms as u64);
        loop {
            if self.film_seen.is_none() { self.film_seen = self.c.inbox.iter().map(|e| e.ec).find(|&e| is_film(e)); }
            if self.film_seen.is_some() { return Ok(self.film_seen); }
            let left = deadline.saturating_duration_since(std::time::Instant::now()).as_millis() as u32;
            if left == 0 { return Ok(None); }
            match self.c.recv_timeout(left.min(250)) { Ok(e) => self.c.inbox.push_back(e), Err(Error::Timeout) => {}, Err(e) => return Err(e) }
        }
    }

    /// Prescan one frame; returns the completion indication (0xb10e / 0xb115).
    pub fn prescan(&mut self, cfg: &QuickScanConfig, frame: u32, fast: bool) -> Result<Edb> {
        let (ec_, len, ind, cancel) = if fast { (ec::FIRST_PRESCAN_EXECUTION, 0xd4, ec::IND_FIRST_PRESCAN_COMPLETION, ec::FIRST_PRESCAN_CANCEL) } else { (ec::PRESCAN_EXECUTION, 0x40, ec::IND_PRESCAN_COMPLETION, ec::PRESCAN_CANCEL) };
        let mut p = self.payload(Some(cfg), ec_, len);
        if !cfg.payloads.contains_key(&ec_) && p.len() >= 8 { p[4..8].copy_from_slice(&frame.to_be_bytes()); } // PRESCAN +0x04 = cond[0] (frame/job id) [ESTIMATE]
        let r = self.req(ec_, p, 120_000)?;
        let st = rd32(&r.payload, 4);
        if st != 0 {
            // error-responder reply (status 1, a 0xb129 0x3201 message follows): the request was not accepted in this state
            self.c.log.note(format!("{} refused with status {st}: no prescan was started (nothing to cancel)", ec::name(ec_)));
            return Err(Error::Device(st));
        }
        match self.wait_ec(ind, 120_000) {
            Ok(e) => Ok(e),
            Err(e) => {
                // Safe abort: ask the firmware to cancel the running prescan [CODE ec; effect ESTIMATE].
                self.c.log.note(format!("no {} within 120 s ({e:?}): sending {} to stop the prescan", ec::name(ind), ec::name(cancel)));
                let cp = self.payload(None, cancel, 4);
                match self.c.request_timeout(ids::oid::GMB_MAIN, cancel, cp, 10_000) {
                    Ok(r) => self.c.log.note(format!("{} reply status {}", ec::name(cancel), rd32(&r.payload, 4))),
                    Err(e2) => self.c.log.note(format!("{} failed: {e2:?}", ec::name(cancel))),
                }
                Err(e)
            }
        }
    }

    /// Read-only: after INITIALIZE, collect state (0xb105), message (0xb129/0xb12a) and film (0xb11e/0xb11f)
    /// indications for `ms`. Scanner requests (UPLOAD) keep being serviced by the session meanwhile.
    pub fn settle(&mut self, ms: u32) -> Result<Readiness> {
        let mut rd = Readiness::default();
        let _ = self.c.listen(ms);
        let evs: Vec<Edb> = self.c.state_history.clone();
        for e in &evs { Self::note_readiness(&mut rd, e); }
        if rd.film.is_some() { self.film_seen = rd.film; }
        Ok(rd)
    }
    pub(crate) fn note_readiness(rd: &mut Readiness, e: &Edb) {
        match e.ec {
            ec::IND_STATE if e.payload.len() >= 0x44 => {
                rd.gmb_state = Some(rd32(&e.payload, 0x38));
                rd.carrier_reported = e.payload[4..0x20].iter().any(|&b| b != 0);
                rd.carrier = crate::status::CarrierStatus::decode(&e.payload[4..0x20]);
                if rd.carrier.map_or(false, |c| c.comm_error()) { rd.carrier_link_error = true; }
                if rd.carrier.map_or(false, |c| c.ready()) { rd.carrier_link_error = false; }
                rd.notes.push(crate::status::ind_state(&e.payload).unwrap_or_default());
            }
            ec::IND_FILM_135 | ec::IND_FILM_240 => { rd.film = Some(e.ec); rd.notes.push(format!("{} payload {}", ec::name(e.ec), crate::capture::hex(&e.payload))); }
            ec::IND_MSG_DISPLAY | ec::IND_MSG_CLEAR => {
                let m = crate::status::MsgDisplay::decode(&e.payload);
                if e.ec == ec::IND_MSG_DISPLAY && m.map_or(false, |m| m.msg == 0x14b4) { rd.carrier_link_error = true; }
                rd.notes.push(m.map(|m| format!("{} {}", ec::name(e.ec), m.describe())).unwrap_or_default());
            }
            0x7493 => {
                rd.carrier = e.payload.get(4..0x14).and_then(crate::status::CarrierStatus::decode);
                rd.notes.push(crate::status::cy_version_reply(&e.payload).unwrap_or_default());
            }
            _ => {}
        }
    }

    /// The conservative gate before the first prescan: settle, then wait for film / carrier, and refuse
    /// unless `cfg.prescan_force`. Nothing is sent.
    pub fn prescan_preflight(&mut self, cfg: &QuickScanConfig) -> Result<Readiness> {
        let rd = self.observe_readiness(cfg)?;
        if rd.carrier_link_error || (!rd.ready_for_prescan() && !cfg.prescan_force) {
            if rd.carrier_link_error {
                return Err(Error::Refused(format!("not prescanning: {}. The scanner reported that it cannot talk to the film carrier. \
                    Switch the scanner off, remove and re-seat the carrier until it latches, switch on and start again (README_HARDWARE_TEST S8)", rd.summary())));
            }
            return Err(Error::Refused(format!("not prescanning: {}. Check that the film carrier is attached and film is loaded (see README_HARDWARE_TEST S8); \
                override with --prescan-force only if the carrier is known to be ready", rd.summary())));
        }
        Ok(rd)
    }

    /// Settle for `cfg.settle_ms`, then wait up to `cfg.film_wait_ms` for film / carrier. Read-only.
    pub fn observe_readiness(&mut self, cfg: &QuickScanConfig) -> Result<Readiness> {
        let mut rd = self.settle(cfg.settle_ms)?;
        if !rd.ready_for_prescan() && cfg.film_wait_ms > 0 {
            let deadline = std::time::Instant::now() + std::time::Duration::from_millis(cfg.film_wait_ms as u64);
            while !rd.ready_for_prescan() {
                let left = deadline.saturating_duration_since(std::time::Instant::now()).as_millis() as u32;
                if left == 0 { break; }
                match self.c.recv_timeout(left.min(250)) { Ok(e) => { Self::note_readiness(&mut rd, &e); self.c.inbox.push_back(e); }, Err(Error::Timeout) => {}, Err(e) => return Err(e) }
            }
            if rd.film.is_some() { self.film_seen = rd.film; }
        }
        self.c.log.note(format!("after INITIALIZE: {}", rd.summary()));
        Ok(rd)
    }

    /// Fine scan one frame; returns the FINESCAN response (0x7110).
    pub fn finescan(&mut self, cfg: &QuickScanConfig, frame: u32) -> Result<Edb> {
        let mut p = self.payload(Some(cfg), ec::FINESCAN_EXECUTION, finescan::LEN);
        p.resize(p.len().max(finescan::LEN), 0);
        p[finescan::FRAME..finescan::FRAME + 4].copy_from_slice(&(frame as i32).to_be_bytes()); // [CODE]
        let f = u32::from_be_bytes(p[finescan::MODE_FLAGS..finescan::MODE_FLAGS + 4].try_into().unwrap()) & !0x3c00;
        p[finescan::MODE_FLAGS..finescan::MODE_FLAGS + 4].copy_from_slice(&(f | cfg.resolution.bit()).to_be_bytes()); // [CODE]
        self.req(ec::FINESCAN_EXECUTION, p, 300_000)
    }

    pub fn eject(&mut self) -> Result<Edb> { let p = self.payload(None, ec::FILMEJECT, 4); self.req(ec::FILMEJECT, p, 60_000) }

    fn wait_ec(&mut self, want: u16, ms: u32) -> Result<Edb> {
        if let Some(i) = self.c.inbox.iter().position(|e| e.ec == want) { return Ok(self.c.inbox.remove(i).unwrap()); }
        let deadline = std::time::Instant::now() + std::time::Duration::from_millis(ms as u64);
        loop {
            let left = deadline.saturating_duration_since(std::time::Instant::now()).as_millis() as u32;
            if left == 0 { return Err(Error::Timeout); }
            let e = self.c.recv_timeout(left)?;
            if e.ec == want { return Ok(e); }
            self.c.inbox.push_back(e);
        }
    }

    /// Pull one image block through DTM. Message shapes follow Ez2DtmApp [CODE]; the values
    /// (tag, block index, channel 2) and the order type4 -> data -> type6 -> type5 are [ESTIMATE].
    /// Data already pushed on lch 2/3 without a request is accepted too.
    pub fn pull_block(&mut self, tag: u32, timeout_ms: u32) -> Result<Vec<u8>> { self.pull_block_sized(tag, 0, timeout_ms) }

    /// `size` = block size in bytes: the firmware sends exactly that many bytes (and refuses a request
    /// larger than its CMM block) [CODE fw GDTM_DataReadReqFunc]. 0 = unknown (images: [ESTIMATE]).
    pub fn pull_block_sized(&mut self, tag: u32, size: u32, timeout_ms: u32) -> Result<Vec<u8>> {
        // Data that may already be waiting (unsolicited push).
        for ch in [ids::lch_index::DTM_DATA_LOW, ids::lch_index::DTM_DATA_HIGH] {
            if let Some(b) = self.c.link.take_pending(ch) { return Ok(b); }
        }
        let _ready = self.c.link.recv_timeout(ids::lch_index::DTM_CTRL, 2000).ok(); // type 1 "ready", optional
        let tx = self.c.next_dtm_tx();
        self.c.link.send(ids::lch_index::DTM_CTRL, &dtm::read_req(tx, tag, size, 1, 0, 1))?;
        let b = self.c.link.recv_timeout(ids::lch_index::DTM_DATA_LOW, timeout_ms)?;
        self.c.link.send(ids::lch_index::DTM_CTRL, &dtm::release_req(tx, tag, 1, 0))?;
        let _ = self.c.link.recv_timeout(ids::lch_index::DTM_CTRL, 2000); // type 5, optional
        Ok(b)
    }

    /// Read block `block` of `nblocks` of CMM block `tag` (`size` bytes each) and release it.
    pub fn pull_tagged(&mut self, tag: u32, size: u32, nblocks: u32, block: u32, timeout_ms: u32) -> Result<Vec<u8>> {
        let _ready = self.c.link.recv_timeout(ids::lch_index::DTM_CTRL, 500).ok(); // optional type 1
        let tx = self.c.next_dtm_tx();
        self.c.log.note(format!("DTM read: tx {tx} tag {tag:#010x} size {size} block {}/{nblocks}", block + 1));
        self.c.link.send(ids::lch_index::DTM_CTRL, &dtm::read_req(tx, tag, size, nblocks, block, 1))?;
        let b = self.c.link.recv_timeout(ids::lch_index::DTM_DATA_LOW, timeout_ms)?;
        self.c.link.send(ids::lch_index::DTM_CTRL, &dtm::release_req(tx, tag, nblocks, block))?;
        let _ = self.c.link.recv_timeout(ids::lch_index::DTM_CTRL, 2000); // type 5
        if b.len() as u32 != size { self.c.log.note(format!("DTM block: got {} bytes, requested {size}", b.len())); }
        Ok(b)
    }

    /// Fetch the image belonging to a completion indication / scan reply.
    /// 0xb10e / 0xb115: tag + size from the [CODE] tag area (see `prescan.rs`), all blocks.
    /// Other replies: the MOCK-DEFINED `geom` offsets (size from the geometry) [ESTIMATE].
    pub fn fetch(&mut self, info: &Edb, cfg: &QuickScanConfig, timeout_ms: u32) -> Result<Block> {
        if let Some(c) = crate::prescan::Completion::decode(info.ec, &info.payload) {
            self.c.log.note(format!("prescan completion: {}", c.describe()));
            let Some(a) = c.image_area() else { return Err(Error::Refused(format!("no image block announced: {}", c.describe()))); };
            let n = a.nblocks.max(1);
            let mut bytes = vec![];
            for i in 0..n { bytes.extend(self.pull_tagged(a.tag, a.size, n, i, timeout_ms)?); }
            let geom = cfg.geom_override.or(pgeom_from(&info.payload)).filter(|pi| bytes.len() >= pi.total_bytes());
            return Ok(Block { bytes, geom, tag: a.tag });
        }
        let g = geom_from(&info.payload);
        let tag = g.map(|x| x.1).unwrap_or(0);
        let size = g.map(|x| x.0.total_bytes() as u32).unwrap_or(0); // [ESTIMATE] block size = packed frame size
        let bytes = self.pull_block_sized(tag, size, timeout_ms)?;
        let geom = cfg.geom_override.or(g.map(|x| x.0)).filter(|pi| bytes.len() >= pi.total_bytes());
        Ok(Block { bytes, geom, tag })
    }
}

/// Output file stem: `<roll>_<YYYYMMDD>_F<NN>`; never overwrites (adds `_2`, `_3`...).
pub fn output_stem(dir: &std::path::Path, roll: &str, date: &str, frame: u32, ext: &str) -> PathBuf {
    let clean: String = roll.chars().map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '_' }).collect();
    let clean = if clean.is_empty() { "roll".to_string() } else { clean };
    let base = format!("{clean}_{date}_F{frame:02}");
    let mut n = 1;
    loop {
        let stem = if n == 1 { base.clone() } else { format!("{base}_{n}") };
        if !dir.join(format!("{stem}.{ext}")).exists() && !dir.join(format!("{stem}.json")).exists() && !dir.join(format!("{stem}_raw.tif")).exists() { return dir.join(stem); }
        n += 1;
    }
}

/// Phase 1: power on, initialize, then prescan the whole roll **forward** (frame 1..N).
/// Emits `Prescan` per frame. Marks `prescan_done` when finished.
pub fn prescan_roll<T: Transport>(s: &mut Scanner<T>, cfg: &QuickScanConfig, sh: &Shared, emit: &mut dyn FnMut(Event)) -> Result<()> {
    emit(Event::Step(format!("Quick scan: {} / {} / {} -> {}", cfg.carrier.label(), cfg.film.label(), cfg.format.label(), cfg.out_dir.display())));
    emit(Event::Step("Power on (PWRON)".into()));
    s.power_on()?;
    if cfg.carrier_init {
        emit(Event::Step("Powering the film carrier (0x3493 / 0x3440, as the Fujifilm software does)".into()));
        let (cs, _) = s.carrier_power_on(cfg)?;
        if let Some(c) = cs { emit(Event::Step(format!("Carrier: {}", c.describe()))); }
    }
    emit(Event::Step("Initialize (INITIALIZE)".into()));
    s.initialize(Some(cfg))?;
    emit(Event::Step(format!("Waiting for the scanner to report carrier / film (up to {} s)", (cfg.settle_ms + cfg.film_wait_ms) / 1000)));
    let rd = s.prescan_preflight(cfg)?;
    match rd.film { Some(e) => emit(Event::Step(format!("Film detected ({})", ec::name(e)))),
                    None if rd.carrier.map_or(false, |c| c.ready()) => emit(Event::Step(format!("Carrier {} (no film indication yet)", rd.carrier_text()))),
                    None => emit(Event::Warn("No film or carrier report; prescanning anyway because prescan_force is set".into())) }
    for frame in 1..=cfg.frames {
        if sh.0.lock().unwrap().cancel { emit(Event::Warn("Cancelled during prescan".into())); return Ok(()); }
        emit(Event::Step(format!("Prescan frame {frame}/{} (forward)", cfg.frames)));
        let ind = s.prescan(cfg, frame, cfg.prescan_kind.fast_for(frame))?;
        let pre = s.fetch(&ind, cfg, 60_000)?;
        match pre.geom.and_then(|pi| packed::unpack(&pre.bytes, &pi, true).ok()) {
            Some(img) => emit(Event::Prescan { frame, img }),
            None => emit(Event::Warn(format!("Frame {frame}: prescan geometry UNKNOWN ({} bytes); no thumbnail", pre.bytes.len()))),
        }
        let (m, _) = &**sh;
        m.lock().unwrap().frames[frame as usize - 1].state = FrameState::Prescanned;
    }
    let (m, cv) = &**sh;
    m.lock().unwrap().prescan_done = true;
    cv.notify_all();
    emit(Event::PrescanDone { frames: cfg.frames });
    Ok(())
}

/// The prescan part of [`prescan_roll`] for a scanner that `controller::ScannerController::prepare`
/// already powered on, carrier-initialised and initialised: readiness gate, then frames 1..N forward.
pub fn prescan_roll_after_init<T: Transport>(s: &mut Scanner<T>, cfg: &QuickScanConfig, sh: &Shared, emit: &mut dyn FnMut(Event)) -> Result<()> {
    emit(Event::Step(format!("Quick scan: {} / {} / {} -> {}", cfg.carrier.label(), cfg.film.label(), cfg.format.label(), cfg.out_dir.display())));
    emit(Event::Step(format!("Waiting for the scanner to report carrier / film (up to {} s)", (cfg.settle_ms + cfg.film_wait_ms) / 1000)));
    let rd = s.prescan_preflight(cfg)?;
    match rd.film { Some(e) => emit(Event::Step(format!("Film detected ({})", ec::name(e)))),
                    None if rd.carrier.map_or(false, |c| c.ready()) => emit(Event::Step(format!("Carrier {} (no film indication yet)", rd.carrier_text()))),
                    None => emit(Event::Warn("No film or carrier report; prescanning anyway because prescan_force is set".into())) }
    for frame in 1..=cfg.frames {
        if sh.0.lock().unwrap().cancel { emit(Event::Warn("Cancelled during prescan".into())); return Ok(()); }
        emit(Event::Step(format!("Prescan frame {frame}/{} (forward)", cfg.frames)));
        let ind = s.prescan(cfg, frame, cfg.prescan_kind.fast_for(frame))?;
        let pre = s.fetch(&ind, cfg, 60_000)?;
        match pre.geom.and_then(|pi| packed::unpack(&pre.bytes, &pi, true).ok()) {
            Some(img) => emit(Event::Prescan { frame, img }),
            None => emit(Event::Warn(format!("Frame {frame}: prescan geometry UNKNOWN ({} bytes); no thumbnail", pre.bytes.len()))),
        }
        let (m, _) = &**sh;
        m.lock().unwrap().frames[frame as usize - 1].state = FrameState::Prescanned;
    }
    let (m, cv) = &**sh;
    m.lock().unwrap().prescan_done = true;
    cv.notify_all();
    emit(Event::PrescanDone { frames: cfg.frames });
    Ok(())
}

/// Phases 2+3 (scanner side): fine-scan confirmed frames in **reverse order** N..1, waiting for
/// each frame to be confirmed, and write every output as soon as its scan finishes. Runs
/// concurrently with the operator adjusting later (lower-numbered) frames.
#[cfg(feature = "export")]
pub fn fine_worker<T: Transport>(s: &mut Scanner<T>, cfg: &QuickScanConfig, sh: &Shared, emit: &mut dyn FnMut(Event)) -> Result<usize> {
    use crate::export;
    std::fs::create_dir_all(&cfg.out_dir).map_err(|e| Error::Io(e.to_string()))?;
    let date = export::local_date();
    let (m, cv) = &**sh;
    let mut saved = 0;
    for frame in (1..=cfg.frames).rev() {
        // wait until this frame is confirmed
        let mut announced = false;
        let adjust = {
            let mut g = m.lock().unwrap();
            loop {
                if g.cancel { g.finished = true; emit(Event::Warn("Cancelled".into())); return Ok(saved); }
                if g.frames[frame as usize - 1].state == FrameState::Queued { break; }
                if !announced { g.waiting_for = Some(frame); announced = true; emit(Event::Waiting { frame }); }
                g = cv.wait_timeout(g, std::time::Duration::from_millis(200)).unwrap().0;
            }
            g.waiting_for = None;
            g.scanning = Some(frame);
            g.frames[frame as usize - 1].state = FrameState::Scanning;
            g.frames[frame as usize - 1].adjust
        };
        emit(Event::FineStart { frame });
        emit(Event::Step(format!("Fine scan frame {frame} ({}), reverse order", cfg.resolution.label())));
        let res = (|| -> Result<Vec<PathBuf>> {
            let r = s.finescan(cfg, frame)?;
            let blk = s.fetch(&r, cfg, 300_000)?;
            let stem = output_stem(&cfg.out_dir, &cfg.roll, &date, frame, cfg.format.ext());
            match blk.geom {
                Some(pi) => {
                    let f = packed::unpack(&blk.bytes, &pi, true)?;
                    export::write_frame(&f, cfg, &stem, &pi, frame, adjust).map_err(Error::Io)
                }
                None => {
                    let p = stem.with_extension("bin");
                    std::fs::write(&p, &blk.bytes).map_err(|e| Error::Io(e.to_string()))?;
                    emit(Event::Warn(format!("Frame {frame}: image geometry UNKNOWN; raw block ({} bytes) saved to {}", blk.bytes.len(), p.display())));
                    Ok(vec![p])
                }
            }
        })();
        let mut g = m.lock().unwrap();
        g.scanning = None;
        match res {
            Ok(paths) => {
                g.frames[frame as usize - 1].state = FrameState::Done;
                g.frames[frame as usize - 1].outputs = paths.clone();
                drop(g);
                for p in paths { emit(Event::Saved { frame, path: p }); }
                emit(Event::FrameDone { frame });
                saved += 1;
            }
            Err(e) => {
                g.frames[frame as usize - 1].state = FrameState::Failed;
                g.frames[frame as usize - 1].error = Some(format!("{e:?}"));
                g.finished = true;
                return Err(e);
            }
        }
    }
    m.lock().unwrap().finished = true;
    if cfg.eject_at_end { emit(Event::Step("Eject film (FILMEJECT)".into())); s.eject()?; }
    emit(Event::Done { saved });
    Ok(saved)
}

/// Non-interactive Quick scan (CLI): prescan forward, accept every frame as-is, fine-scan in
/// reverse order. The GUI drives `prescan_roll` / `confirm` / `fine_worker` itself.
#[cfg(feature = "export")]
pub fn quick_scan<T: Transport>(s: &mut Scanner<T>, cfg: &QuickScanConfig, emit: &mut dyn FnMut(Event)) -> Result<usize> {
    let sh = new_pipeline(cfg.frames);
    prescan_roll(s, cfg, &sh, emit)?;
    confirm_all(&sh);
    fine_worker(s, cfg, &sh, emit)
}
