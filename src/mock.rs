//! In-memory mock of the scanner side of the link: lch framing, EDB, nn routing, a few ECs and
//! DTM image blocks. Framing, ec numbers and lengths follow the reverse-engineered protocol.
//! **Payload values and the image-geometry fields are MOCK-DEFINED** (see `scanflow::geom`):
//! they let the host code run end to end, and are not claims about the real firmware.
/// 0.2.10: set by the controller when it shows "INSERT FILM NOW"; mock scanners with
/// `film_insert_after_prompt` insert the film that long afterwards. Mock only, no hardware effect.
pub static MOCK_INSERT_PROMPT: std::sync::Mutex<Option<std::time::Instant>> = std::sync::Mutex::new(None);
/// Monotonic counter incremented when the desktop Mock UI clicks "Simulate Insert Film".
pub static MOCK_INSERT_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
/// Pending carrier mock event queued by the desktop Mock UI:
/// `0` = none, `1` = simulate carrier removed (`0xb129 0x1388`), `2` = simulate film jam (`0xb129 0x13ee`),
/// `3` = simulate carrier reinstalled (`0xb12a` + two `0x3128` carrier uploads + `0xb105` ready).
pub static MOCK_CARRIER_EVENT: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);

use crate::edb::{self, Edb};
use crate::lch::{self, LchHeader, LchType};
use crate::packed::{self, Frame10, PackInfo};
use crate::transport::{Pipe, Transport};
use crate::{dtm, ec, ids, scanflow::{geom, pgeom}, Error, Result};
use std::collections::{HashMap, VecDeque};

pub struct MockScanner {
    /// Send a FILM_135 indication after INITIALIZE (default true; false = carrier/film never reported).
    pub film_on_init: bool,
    /// MOCK of the 0.2.5 hardware run: CyMain's serial link to the carrier fails at PWRON, so the
    /// scanner sends 0xb12a x2, 0xb105 with the link-error carrier block and 0xb129 0x14b4 [DATA 0.2.5 order].
    pub carrier_link_error: bool,
    /// Realistic seated film jam: carrier stays linked and ready (`carrier_link_error == false`),
    /// `0xb105` reports film loaded inside, and motion commands fail with status 1 + `0xb129 0x13ee`.
    pub film_jammed: bool,
    /// Carrier status block reported in 0xb105 (+4, 0x1c bytes). Zero until the host sends 0x3493.
    pub carrier_block: Vec<u8>,
    /// INITIALIZE payloads received (for tests).
    pub init_payloads: Vec<Vec<u8>>,
    /// 0x3493 / 0x3440 requests received (for tests).
    pub carrier_requests: Vec<(u16, Vec<u8>)>,
    /// 0.2.10: the operator inserts film this long after INITIALIZE (mock of the insert slot): sends
    /// IND_FILM_135 and sets the carrier block's film bits (block+4 |= 0xc000, byte block+6 low nibble 1).
    pub film_insert_after: Option<std::time::Duration>,
    init_at: Option<std::time::Instant>,
    film_inserted: bool,
    film_ejected: bool,
    pub listen_manual_insert: bool,
    last_insert_seq: u64,
    /// 0.2.10: mock operator inserts the film this long after the app shows "INSERT FILM NOW"
    /// (signalled through [`MOCK_INSERT_PROMPT`]).
    pub film_insert_after_prompt: Option<std::time::Duration>,
    /// 0.2.13: model of the firmware root state machine [CODE]: after INITIALIZE the root is in state 1,
    /// where FRAME_EXECUTION 0x311b (-> carrier LOD_FLM 0x3407) moves it to state 2; prescans (0x3112 / 0x310c)
    /// are only handled in state 2 and are refused with status 1 + 0xb129 0x3201 in state 1 (0.2.5 and 0.2.12 runs).
    frame_loaded: bool,
    /// FRAME_EXECUTION requests received, and whether each came while in state 1.
    pub frame_executions: usize,
    /// 0.2.13: one prescan request walks the whole roll (default true). False = legacy one-frame-per-request mock.
    pub whole_roll_prescan: bool,
    /// Prescan request codes received, in order (for tests).
    pub prescan_requests: Vec<u16>,
    /// MOCK: after a fast prescan the root stays in state 4, where FINESCAN 0x3110 is not handled [ESTIMATE].
    pub fast_prescan_stays_in_root4: bool,
    root_fast: bool,
    /// 0.2.14 MOCK of the 0.2.13 hardware run: after FRAME_EXECUTION the prescan request is answered with
    /// status 1 and NO 0xb129 (explicit refusal, not "request not handled"). Default false.
    pub refuse_prescan_status1_no_b129: bool,
    /// When true, `gmb_main` models being stuck in `m0_3`/`m0_4` across restarts: `RUNNINGLOG`,
    /// `PWRON`, and `SCANNERCORRECT` return status `1` + `0xb129 0x3201` until `FILMEJECT 0x3119`.
    pub gmb_stuck_in_m0_4: bool,
    /// FRAME_DECISION 0x311d requests received.
    pub frame_decisions: usize,
    /// 0.2.16: WRT_MODE 0x3130 mode words received (0 before INITIALIZE, 1 before scan).
    pub wrt_modes: Vec<u32>,
    /// Full raw `WRT_MODE 0x3130` payloads received (16 bytes each, including `+0x08` `FrmDtc135`).
    pub wrt_mode_payloads: Vec<Vec<u8>>,
    /// 0.2.16: SK_B38A / NoticeMask2Gmb (0xb38a) indications received.
    pub sk_starts: usize,
    /// 1.1.0: Mask IDs received in `0xb38a NoticeMask2Gmb` (`1` = 135F, `2` = 135H).
    pub sk_mask_ids: Vec<u16>,
    /// 1.1.0: Current RTSCAN strip dimensions `(w, h)` parsed from `0x3107` (`121x181` or `121x97`).
    pub rtscan_dims: (usize, usize),
    /// 1.1.0: When false, `SCANNERCORRECT 0x311a` mode `3` (135H) emits `0xb129 0x0fb8` (`W-SP-4424`) and fails.
    pub half_mask_installed: bool,
    /// 1.1.0: Queued carrier-reinstall `0x3128 UPLOAD` files `(name, data)` emitted on carrier reseat.
    pending_carrier_uploads: VecDeque<(String, Vec<u8>)>,
    /// 1.1.0: Active carrier-reinstall upload awaiting `0x7128`.
    pending_carrier_upload_active: Option<(String, u32)>,
    /// 0.2.16: models firmware `Gsgb_FlgRealTimeScan` (set by 0x3107, cleared by 0x310a; refuses 0x310c if set).
    pub rtscan_active: bool,
    pub rtscan_starts: usize,
    pub rtscan_stops: usize,
    pub rtscan_pulls: usize,
    /// 0.2.16: raw payloads received for PRESCAN_EXECUTION / FIRST_PRESCAN_EXECUTION (for tests).
    pub prescan_payloads: Vec<Vec<u8>>,
    /// 0.2.16: DTM `op=4` flag values received (S2 uses 2).
    pub dtm_flags: Vec<u32>,
    /// 0.2.16: when true, 0xb10e carries no mock `pgeom` (280 zero bytes) and stages real-hardware 241x384
    /// interleaved u16 LE 10-bit RGB blocks (555,264 B) matching `docs/VMWARE_LOG_TRACE_DECODED.md` [DATA].
    pub real_wire_prescan: bool,
    /// 0.2.17: AF_EXECUTION 0x3106 frame numbers received (at payload `+0x10`).
    pub af_executions: Vec<u32>,
    /// Recorded film-mode words received in `RTSCAN_EXECUTION 0x3107 +0x08` (`1=CN, 2=CR, 3=BW`).
    pub rtscan_film_modes: Vec<u32>,
    /// Recorded film-mode words received in `AF_EXECUTION 0x3106 +0x0c` (`1=CN, 2=CR, 3=BW`).
    pub af_film_modes: Vec<u32>,
    /// 0.2.17: raw payloads received for FINESCAN_EXECUTION 0x3110 (for tests).
    pub finescan_payloads: Vec<Vec<u8>>,
    /// 0.2.17: SK_B389 0xb389 indications received.
    pub sk_stops: usize,
    /// 0.2.17: when true, 0x7110 returns real-hardware 76-byte layout with Area A (Rectify, `+0x10`) and
    /// Area B (Image, `+0x2c`, `nblocks = 1/2/4/8` shots of 4-plane 3x10-bit packed data) [CODE ScanMain 0x433880].
    pub real_wire_finescan: bool,
    /// 0.2.17: optional override `(ccd_w, ccd_h)` when `real_wire_finescan` is true (keeps unit tests fast).
    pub real_wire_finescan_ccd: Option<(usize, usize)>,
    /// Multi-block CMM blocks keyed by `(tag, block_1based)`.
    multi_blocks: HashMap<(u32, u32), Vec<u8>>,
    /// SCANNERCORRECT 0x311a requests received: mode word at +4.
    pub scanner_correct: Vec<u16>,
    /// sk0 calibration words reported in 0xb105: (+0x2c, +0x28).
    pub calib_words: (u16, u16),
    msg_in: VecDeque<Vec<u8>>,
    data_in: VecDeque<Vec<u8>>,
    seq: [u8; 4],
    expect_large: Option<LchHeader>,
    pub log: Vec<String>,
    /// Prescan geometry (xsize includes `dummy` columns).
    pub prescan: PackInfo,
    pub frames_on_strip: u32,
    pub routes_known: bool,
    pub powered: bool,
    pub blocks: HashMap<u32, Vec<u8>>,
    next_tag: u32,
    /// Simulated fine-scan duration (the real one is slow). Default 0.
    pub fine_delay_ms: u64,
    /// Frames prescanned / fine-scanned, in request order (for tests).
    pub prescan_order: Vec<u32>,
    pub fine_order: Vec<u32>,
    /// MOCK carrier model: prescan walks forward, then the film travels back. A fine scan of a
    /// frame *beyond* the carrier position counts as a violation (and is still served).
    pub carrier_pos: u32,
    pub order_violations: u32,
    /// Loader stage: only loader/system objects exist; gmb_main 0x3201 is not running. Requests to
    /// absent objects get 4 route resolves and then 0x8020 (as on the first hardware run). [DATA+CODE]
    pub loader_mode: bool,
    /// 0x9020 resolves the mock router has sent (for tests).
    pub resolves_sent: Vec<u16>,
    pub app_starts: u32,
    /// The scanner already announced its objects to an earlier host session and sends nothing
    /// unsolicited any more (0.2.1 hardware runs) [DATA]. It still answers route resolves and requests.
    pub silent: bool,
    scanner_seq: u8,
    /// Firmware-like INITIALIZE: the scanner first asks the host to fetch this file (0x3128 UPLOAD, as
    /// on the 0.2.3 hardware run) and answers 0x7102 only after the host's 0x7128 reply. `(name, data)`.
    pub upload: Option<(String, Vec<u8>)>,
    pending_init: Option<(u16, String, u32)>,
    /// 0x7128 replies received: (status, file name, tag) [MOCK bookkeeping for tests].
    pub upload_replies: Vec<(u32, String, u32)>,
    /// Test hook: never send the DTM data block of the upload (host must answer status 1).
    pub upload_withhold_data: bool,
    /// When true, `PWRON` returns status 1 + `0xb129 0x3201` if already initialized (set by `app_already_initialized()`).
    pub refuse_pwron_when_init: bool,
    /// Recorded `0xb440 CY_FILM_ADJUST` 4-byte key payloads `[k0, k1, k2, k3]`.
    pub film_adjust_keys: Vec<[u8; 4]>,
    /// Recorded `0x340b CY_FLM_PRS` press/release commands.
    pub mask_press_cmds: Vec<bool>,
    /// Simulated horizontal film strip offset (in RTSCAN strip lines) for live `GET_RTSCAN` preview.
    pub mock_film_offset: i32,
    /// Test/demo hook: when true, `FRAME_EXECUTION 0x311b` returns status 1 (first frame not auto-detected)
    /// while leaving the scanner in manual frame-search state so the host falls back to manual positioning.
    pub fail_auto_frame_search: bool,
    /// Test hook: when true, `FRAME_EXECUTION 0x311b` returns status 0 with `w2 = 0` (`CYA25 sm3 st 5`,
    /// Frame 1 not auto-locked) to verify interactive manual first-frame positioning is entered.
    pub fail_auto_frame_search_w2_zero: bool,
    /// Recorded `REPRESCAN_EXECUTION 0x310f` requests `(frame, shift_001mm)` (logical un-negated shift).
    pub represcan_requests: Vec<(u32, i32)>,
    /// Recorded signed shifts `(frame, shift_001mm)` received in `FINESCAN_EXECUTION 0x3110 +0x10`.
    pub finescan_shifts: Vec<(u32, i32)>,
    /// Test hook: drop the next `N` `RUNNINGLOG 0x3104` replies to simulate a stale-session timeout.
    pub drop_runninglog_replies: u32,
    /// Test hook: simulate a continuous XPan `65 × 24 mm` panoramic film strip across `0x310c`, `0x310f`, and `0x3110`.
    pub mock_xpan_strip: bool,
    /// Number of XPan frames rendered onto the synthetic panoramic strip (default `3`).
    pub mock_xpan_frames: u32,
    /// When true (default for XPan strips), `0x310c` models real `CYA25` optical border detection
    /// (one slot per XPan frame at Half A `leading_edge + 17.5 mm`, `66.50 mm` apart, with exact
    /// `0xb10e` `+0x184` `FrmPos`, `+0x168` `Pas=1`, `+0x164` `DX`).
    pub mock_xpan_optical: bool,
    /// When true, simulates a Fujifilm **MFC-10AR** manual film carrier (`kind == 2`).
    pub mfc_mode: bool,
    /// Simulated 5-bit optical mask ID on MFC-10AR (`0x10` = 135F, `0x02` = 135H, `0x08` = Mount, `0x0C` = cal plate, `0x00` = none).
    pub mfc_mask_raw: u8,
    /// Simulated MFC-10AR sliding stage position (`true` = seated in gate, `false` = pulled out).
    pub mfc_stage_seated: bool,
    /// MFC-10AR: set by `FRAME_DECISION 0x311d`, cleared by `RTSCAN_EXECUTION 0x3107` / `FILMEJECT 0x3119`.
    /// Matches PPC25 `Gsgb_FirstKomaID` (`0x1EDA82`): `PRESCAN_EXECUTION 0x310c` fails with status 1
    /// (no `0xb129`) if `0x311d` has not been called first.
    pub mfc_frame_decided: bool,
    /// Physical strip positions (mm) recorded per 1-based slot during `0x310c`, used by `0x310f`/`0x3110`.
    pub mock_slot_positions_mm: Vec<f64>,
    /// Current `135AfcFeedFull` (`0.01 mm`) updated whenever `CY_AFC_FEED 0x3440` arrives (default `3810`).
    pub mock_afc_feed_full: u16,
    /// Last non-zero `FlmKnd` word received in `WRT_MODE 0x3130 +0x06` (`1=CN, 2=CR, 3=BW`).
    pub last_wrt_film_mode: u16,
    xpan_half_counter: usize,
}

impl Default for MockScanner { fn default() -> Self { Self::new() } }
impl MockScanner {
    /// MOCK: number of frames on the film strip for the whole-roll prescan.
    pub fn with_frames_on_strip(mut self, n: u32) -> Self { self.frames_on_strip = n; self }

    /// Application stage: on link-up the router announces all hosted objects (as the fw router's
    /// full announce FUN_000c21d4 does) [CODE]. Use `new()` for a mock that announces nothing.
    pub fn app() -> Self { let mut m = Self::new(); let h = m.hosted(); m.announce(&h); m }
}

/// Fine-scan geometry per FINESCAN mode bit (mock values). [MOCK]
pub fn fine_geom(mode: u32) -> PackInfo {
    let (x, y) = match mode { 0 => (603, 400), 1 => (903, 600), 2 => (1503, 1000), _ => (2103, 1400) };
    PackInfo { xsize: x, ysize: y, dummy: 3, planes: 4 }
}

impl MockScanner {
    pub fn new() -> Self {
        Self { msg_in: VecDeque::new(), data_in: VecDeque::new(), seq: [0; 4], expect_large: None, log: vec![],
               prescan: PackInfo { xsize: 303, ysize: 200, dummy: 3, planes: 4 }, frames_on_strip: 3,
               routes_known: false, powered: false, blocks: HashMap::new(), next_tag: 0x100,
               fine_delay_ms: 0, prescan_order: vec![], fine_order: vec![], carrier_pos: 0, order_violations: 0,
               loader_mode: false, resolves_sent: vec![], app_starts: 0, silent: false, scanner_seq: 0,
               upload: None, pending_init: None, upload_replies: vec![], upload_withhold_data: false, refuse_pwron_when_init: false, film_adjust_keys: vec![], mask_press_cmds: vec![], mock_film_offset: 0, fail_auto_frame_search: false, fail_auto_frame_search_w2_zero: false, represcan_requests: vec![], finescan_shifts: vec![], drop_runninglog_replies: 0, mock_xpan_strip: false, mock_xpan_frames: 3, mock_xpan_optical: true, mfc_mode: false, mfc_mask_raw: 0x10, mfc_stage_seated: true, mfc_frame_decided: false, mock_slot_positions_mm: vec![], mock_afc_feed_full: 3810, last_wrt_film_mode: 1, xpan_half_counter: 0, film_on_init: true,
               carrier_link_error: false, film_jammed: false, carrier_block: vec![0; 0x1c], init_payloads: vec![], carrier_requests: vec![], film_insert_after: None, init_at: None, film_inserted: false, film_ejected: false, listen_manual_insert: false, last_insert_seq: MOCK_INSERT_SEQ.load(std::sync::atomic::Ordering::SeqCst), film_insert_after_prompt: None, frame_loaded: false, frame_executions: 0, whole_roll_prescan: true, prescan_requests: vec![], fast_prescan_stays_in_root4: true, root_fast: false, frame_decisions: 0, wrt_modes: vec![], wrt_mode_payloads: vec![], sk_starts: 0, sk_mask_ids: vec![], rtscan_dims: (121, 181), half_mask_installed: true, pending_carrier_uploads: VecDeque::new(), pending_carrier_upload_active: None, rtscan_active: false, rtscan_starts: 0, rtscan_stops: 0, rtscan_pulls: 0, prescan_payloads: vec![], dtm_flags: vec![], real_wire_prescan: false, af_executions: vec![], rtscan_film_modes: vec![], af_film_modes: vec![], finescan_payloads: vec![], sk_stops: 0, real_wire_finescan: false, real_wire_finescan_ccd: None, multi_blocks: HashMap::new(), scanner_correct: vec![], calib_words: (1, 1), refuse_prescan_status1_no_b129: false, gmb_stuck_in_m0_4: false }
    }

    /// Scanner as seen on the first hardware run: powered up in the loader, announcing
    /// `nn::SEEN_LOADER_ANNOUNCE` and polling for the PC RTC master 0x1021. [DATA]
    pub fn loader() -> Self {
        let mut m = Self::new();
        m.loader_mode = true;
        m.announce(&crate::nn::SEEN_LOADER_ANNOUNCE);
        m.router_resolve(crate::nn::pc::RTCSRV);
        m
    }

    /// Objects this mock hosts in its current stage.
    pub fn hosted(&self) -> Vec<u16> {
        if self.loader_mode { crate::nn::SEEN_LOADER_ANNOUNCE.to_vec() }
        else { let mut v = crate::nn::APP_OBJECTS.to_vec(); v.extend_from_slice(&crate::nn::SEEN_LOADER_ANNOUNCE); v }
    }
    fn announce(&mut self, oids: &[u16]) {
        self.send_edb(Edb::new(crate::nn::ROUTER, ids::oid::USB_GWAY, ec::NN_NOTIFY_ROUTE_IND, crate::nn::encode_list(oids)));
    }
    fn router_resolve(&mut self, oid: u16) {
        self.resolves_sent.push(oid);
        self.send_edb(Edb::new(crate::nn::ROUTER, ids::oid::USB_GWAY, ec::NN_RESOLVE_ROUTE_IND, crate::nn::encode_list(&[oid])));
    }

    /// Application stage with a simulated **MFC-10AR** manual film carrier (`kind == 2`,
    /// 135F mask `0x10`, stage seated, version `0x8080/0x1709`, 48-byte `CyM80801709Aj.dat` upload).
    pub fn mfc_10ar() -> Self {
        let mut m = Self::app().with_upload_demo();
        m.mfc_mode = true;
        m.mfc_mask_raw = 0x10;
        m.mfc_stage_seated = true;
        m.film_on_init = false;
        m.carrier_block = m.build_mfc_carrier_block(false);
        m
    }

    pub fn mfc_already_initialized() -> Self {
        let mut m = Self::mfc_10ar();
        m.powered = true;
        m.init_at = Some(std::time::Instant::now());
        m.refuse_pwron_when_init = true;
        m
    }

    pub fn build_mfc_carrier_block(&self, uninit: bool) -> Vec<u8> {
        let mut cb = vec![0u8; 0x1c];
        cb[4] = 0x22;
        cb[5] = if uninit { 0x41 } else { 0x01 };
        let w5 = ((self.mfc_mask_raw as u16) << 11)
            | (if self.mfc_stage_seated { 0x0040 } else { 0 })
            | 0x0010;
        cb[10..12].copy_from_slice(&w5.to_be_bytes());
        cb[12..16].copy_from_slice(&[0xff, 0xff, 0x00, 0x0e]);
        cb[0x10..0x14].copy_from_slice(&[0x80, 0x80, 0x17, 0x09]);
        cb
    }

    fn synthetic_mfc_aj_dat() -> Vec<u8> {
        let mut b = vec![0u8; 48];
        b[0..4].copy_from_slice(&48u32.to_be_bytes());
        b[4..6].copy_from_slice(&0x0020u16.to_be_bytes());
        b[6..8].copy_from_slice(&0x1600u16.to_be_bytes());
        b[8..10].copy_from_slice(b"Aj");
        b[0x20..0x24].copy_from_slice(&[0x80, 0x80, 0x17, 0x09]);
        b
    }

    /// Simulate an SP500 that is ALREADY powered on and initialized (gmb root state 1, carrier ready),
    /// as happens when the host app is accidentally closed and restarted without power-cycling the scanner.
    pub fn app_already_initialized() -> Self {
        let mut m = Self::app().with_upload_demo();
        m.powered = true;
        m.init_at = Some(std::time::Instant::now());
        m.refuse_pwron_when_init = true;
        m.film_on_init = false;
        m.carrier_block = vec![0; 0x1c];
        m.carrier_block[4] = 0x10; // type 1 = 135 AFC (w[2])
        m.carrier_block[0x10..0x14].copy_from_slice(&[0x00, 0x01, 0x00, 0x02]); // carrier ver 0x0001/0x0002
        m
    }

    /// Loader stage, but the object announcement was already sent to a previous host session; the
    /// scanner's lch sequence continues at 0x34 = 52 like the 0.2.1 probe log. Only a backlog of
    /// 0x9020 {1021} resolves is delivered. [DATA]
    pub fn loader_silent() -> Self {
        let mut m = Self::new();
        m.loader_mode = true;
        m.silent = true;
        m.scanner_seq = 0x34;
        for _ in 0..4 { m.router_resolve(crate::nn::pc::RTCSRV); }
        m
    }

    /// Behave like the 0.2.3 hardware: INITIALIZE makes the scanner upload a (synthetic, MOCK) 7112-byte
    /// `Luke_U_idfile.bin`, which the host must fetch and acknowledge.
    pub fn with_upload_demo(mut self) -> Self {
        // synthetic layout-correct file (made-up serial 3100001 = 00 2f 4d 61, see idfile::synthetic)
        self.upload = Some(("Luke_U_idfile.bin".into(), crate::idfile::synthetic()));
        self
    }
    /// True once any prescan request reached the mock.
    pub fn prescan_order_nonempty(&self) -> bool { !self.prescan_order.is_empty() }
    /// Number of staged CMM blocks not yet released by DTM op=6 (0 = no leaked CMM buffers).
    pub fn pending_blocks(&self) -> usize { self.blocks.len() + self.multi_blocks.len() }
    /// Reset mock film-insertion state after an eject so a test can simulate inserting a second strip.
    pub fn ready_for_next_roll(&mut self) {
        self.film_inserted = false;
        self.film_ejected = false;
        self.carrier_pos = 0;
    }
    /// Test hook: put a raw lch frame on the scanner->host message pipe.
    pub fn inject_msg(&mut self, frame: Vec<u8>) { self.msg_in.push_back(frame); }

    fn queue(&mut self, lch_i: u8, payload: Vec<u8>) {
        let seq = if lch_i == 0 { let q = self.scanner_seq; self.scanner_seq = q.wrapping_add(1); q } else { self.seq[lch_i as usize] };
        if payload.len() <= lch::MAX_INLINE {
            let mut m = LchHeader { lch: lch_i, kind: LchType::Inline, seq, len: payload.len() as u32 }.encode().to_vec();
            m.extend_from_slice(&payload);
            self.msg_in.push_back(m);
        } else {
            self.msg_in.push_back(LchHeader { lch: lch_i, kind: LchType::LargeAnnounce, seq, len: payload.len() as u32 }.encode().to_vec());
            for c in payload.chunks(lch::LARGE_CHUNK) { self.data_in.push_back(c.to_vec()); }
        }
    }

    /// Simulate a realistic seated film jam: carrier remains physically attached and linked
    /// (`carrier_link_error == false`, `c.ready() == true`) with film still loaded inside,
    /// matching real `CyMain` behavior when a film strip jams before the operator pulls the tray out.
    pub fn simulate_film_jam(&mut self, msg_code: u16) {
        self.film_jammed = true;
        self.film_inserted = true;
        self.frame_loaded = false;
        self.carrier_block = vec![
            0x00, 0x00, 0x00, 0x00, 0x12, 0x01, 0x20, 0x14,
            0x52, 0x10, 0x00, 0x00, 0xff, 0xff, 0x00, 0x0e,
            0x10, 0x60, 0x50, 0x06, 0x00, 0x52, 0x00, 0x00,
            0x00, 0x00, 0x00, 0x00,
        ];
        let mut st = vec![0x32, 0x01, 0x31, 0x01];
        st.extend_from_slice(&self.carrier_block);
        st.resize(0x44, 0);
        st[0x38..0x3c].copy_from_slice(&1u32.to_be_bytes());
        self.send_edb(Edb::new(ids::oid::GMB_MAIN, ids::oid::PC_SCANMAIN, ec::IND_STATE, st));
        let mut m = vec![0x34, 0x01, 0x31, 0x01, 0x34, 0x01];
        m.extend_from_slice(&msg_code.to_be_bytes());
        self.send_edb(Edb::new(ids::oid::GMB_MAIN, ids::oid::PC_SCANMAIN, ec::IND_MSG_DISPLAY, m));
    }

    /// Simulate physically removing the film carrier (emits `0xb105` uninitialized + `0xb129` `code`,
    /// e.g. `0x1388` carrier removed or `0x13ee` film jam) [DATA vmware_recovery.log].
    pub fn simulate_carrier_error(&mut self, msg_code: u16) {
        self.carrier_link_error = true;
        self.film_jammed = false;
        self.film_inserted = false;
        self.frame_loaded = false;
        // Carrier block matching vmware_recovery.log L2112 (kind=0, not_initialised, comm_error)
        self.carrier_block = vec![0; 0x1c];
        self.carrier_block[5] = 0x40;
        self.carrier_block[9] = 0x30;
        self.carrier_block[12] = 0xff;
        self.carrier_block[13] = 0xff;
        self.carrier_block[15] = 0x0e;
        let mut st = vec![0x32, 0x01, 0x31, 0x01];
        st.extend_from_slice(&self.carrier_block);
        st.resize(0x44, 0);
        st[0x38..0x3c].copy_from_slice(&1u32.to_be_bytes());
        self.send_edb(Edb::new(ids::oid::GMB_MAIN, ids::oid::PC_SCANMAIN, ec::IND_STATE, st));
        let mut m = vec![0x34, 0x01, 0x31, 0x01, 0x34, 0x01];
        m.extend_from_slice(&msg_code.to_be_bytes());
        self.send_edb(Edb::new(ids::oid::GMB_MAIN, ids::oid::PC_SCANMAIN, ec::IND_MSG_DISPLAY, m));
    }

    /// Simulate reinstalling the film carrier tray: emits `0xb12a` clear (`0x15ee`), initiates the
    /// two autonomous `0x3128 UPLOAD` carrier calibration/error files (`CyA10605006Aj.dat`, `CyA10605006Err.dat`),
    /// and once both `0x7128` replies arrive, emits `0xb105` ready (`kind=1`, `ver=0x1060/0x5006`)
    /// matching `vmware_recovery.log` L2147-L2305 [DATA].
    pub fn simulate_carrier_reinstall(&mut self) {
        self.film_jammed = false;
        self.film_inserted = false;
        // Clear any prior carrier-removed / jam / sync prompt
        for code in [0x15eeu16, 0x1388, 0x14b4, 0x13ee, 0x1526, 0x15e4, 0x15f0] {
            let mut m = vec![0x34, 0x01, 0x31, 0x01, 0x34, 0x00];
            m.extend_from_slice(&code.to_be_bytes());
            self.send_edb(Edb::new(ids::oid::GMB_MAIN, ids::oid::PC_SCANMAIN, ec::IND_MSG_CLEAR, m));
        }
        // Display 0x15ee (Uploading data from carrier) while 0x3128 uploads run
        let mut sync_m = vec![0x34, 0x01, 0x31, 0x01, 0x34, 0x00];
        sync_m.extend_from_slice(&0x15eeu16.to_be_bytes());
        self.send_edb(Edb::new(ids::oid::GMB_MAIN, ids::oid::PC_SCANMAIN, ec::IND_MSG_DISPLAY, sync_m));
        self.pending_carrier_uploads.clear();
        self.pending_carrier_uploads.push_back(("CyA10605006Aj.dat".into(), vec![0xA5; 388]));
        self.pending_carrier_uploads.push_back(("CyA10605006Err.dat".into(), vec![0x5A; 2272]));
        self.start_next_carrier_upload();
    }

    fn start_next_carrier_upload(&mut self) {
        if let Some((name, data)) = self.pending_carrier_uploads.pop_front() {
            let tag = self.next_tag;
            self.next_tag += 1;
            self.blocks.insert(tag, data.clone());
            let mut p = vec![0x32, 0x01, 0x31, 0x01];
            let mut n = name.as_bytes().to_vec();
            n.resize(32, 0);
            p.extend(n);
            for w in [tag, data.len() as u32, data.len() as u32, 1, 0, 0] {
                p.extend(w.to_be_bytes());
            }
            self.send_edb(Edb::new(ids::oid::GMB_MAIN, ids::oid::PC_SCANMAIN, ec::UPLOAD, p));
            self.pending_carrier_upload_active = Some((name, tag));
        } else {
            // Both carrier uploads complete -> clear 0x15ee and emit 0xb105 ready [DATA vmware_recovery.log L2305]
            let mut clr = vec![0x34, 0x01, 0x31, 0x01, 0x34, 0x00];
            clr.extend_from_slice(&0x15eeu16.to_be_bytes());
            self.send_edb(Edb::new(ids::oid::GMB_MAIN, ids::oid::PC_SCANMAIN, ec::IND_MSG_CLEAR, clr));
            self.carrier_link_error = false;
            self.carrier_block = vec![
                0x00, 0x00, 0x00, 0x00, 0x12, 0x01, 0x10, 0x04,
                0x02, 0x10, 0x00, 0x00, 0xff, 0xff, 0x00, 0x0e,
                0x10, 0x60, 0x50, 0x06, 0x00, 0x52, 0x00, 0x00,
                0x00, 0x00, 0x00, 0x00,
            ];
            let mut st = vec![0x32, 0x01, 0x31, 0x01];
            st.extend_from_slice(&self.carrier_block);
            st.resize(0x44, 0);
            st[0x38..0x3c].copy_from_slice(&1u32.to_be_bytes());
            st[0x3c..0x40].copy_from_slice(&0u32.to_be_bytes());
            st[0x40..0x44].copy_from_slice(&1u32.to_be_bytes());
            self.send_edb(Edb::new(ids::oid::GMB_MAIN, ids::oid::PC_SCANMAIN, ec::IND_STATE, st));
        }
    }

    fn mock_film_insert(&mut self) {
        if self.listen_manual_insert {
            match MOCK_CARRIER_EVENT.swap(0, std::sync::atomic::Ordering::SeqCst) {
                1 => { self.simulate_carrier_error(0x1388); return; }
                2 => { self.simulate_film_jam(0x13ee); return; }
                3 => { self.simulate_carrier_reinstall(); return; }
                _ => {}
            }
        }
        let cur_seq = MOCK_INSERT_SEQ.load(std::sync::atomic::Ordering::SeqCst);
        let manual_trigger = self.listen_manual_insert && cur_seq != self.last_insert_seq;
        if manual_trigger {
            self.last_insert_seq = cur_seq;
            self.film_inserted = false;
            self.film_ejected = false;
            self.carrier_pos = 0;
        } else if let Some(d) = self.film_insert_after_prompt {
            if self.init_at.is_none() { return; }
            match *MOCK_INSERT_PROMPT.lock().unwrap() { Some(t) if t.elapsed() >= d => {}, _ => return }
        } else {
            let (Some(d), Some(t0)) = (self.film_insert_after, self.init_at) else { return };
            if t0.elapsed() < d { return; }
        }
        if self.film_inserted || self.film_ejected { return; }
        self.film_inserted = true;
        if self.carrier_block.len() >= 7 { self.carrier_block[4] |= 0xc0; self.carrier_block[6] = (self.carrier_block[6] & 0xf0) | 1; }
        let cb = self.carrier_block.clone();
        let mut p = vec![0x32, 0x01, 0x31, 0x01, 0, 0, 0, 0]; p.extend(cb); p.resize(0x44, 0);
        self.send_edb(Edb::new(ids::oid::GMB_MAIN, 0, ec::IND_STATE, p));
        self.send_edb(Edb::new(ids::oid::GMB_MAIN, 0, ec::IND_FILM_135, vec![0x32, 0x01, 0x31, 0x01, 0, 0, 0, 0]));
    }
    pub fn send_edb(&mut self, mut e: Edb) {
        if e.ec == ec::IND_STATE && e.payload.len() >= 0x44 {
            e.payload[0x2c..0x2e].copy_from_slice(&self.calib_words.0.to_be_bytes());
            e.payload[0x28..0x2a].copy_from_slice(&self.calib_words.1.to_be_bytes());
        }
        self.log.push(format!("-> {} len={}", ec::name(e.ec), e.payload.len()));
        self.queue(ids::lch_index::EDB, e.encode().unwrap());
    }

    fn reply(&mut self, req: &Edb, ec_: u16, len: usize, fill: impl Fn(&mut Vec<u8>)) {
        let mut p = Vec::with_capacity(len);
        p.extend_from_slice(&ids::oid::GMB_MAIN.to_be_bytes());
        p.extend_from_slice(&req.sid.to_be_bytes());
        p.extend_from_slice(&0u32.to_be_bytes()); // result 0 = OK [ESTIMATE]
        p.resize(len.max(8), 0);
        fill(&mut p);
        self.send_edb(Edb::new(ids::oid::GMB_MAIN, req.sid, ec_, p));
    }

    /// Synthetic negative: a colourful scene converted to density codes with an orange mask,
    /// 10-bit at 256 codes/D (the transport scale derived in SPEKTRAFILM_FINDINGS §F2). [MOCK]
    pub fn with_fine_delay(mut self, ms: u64) -> Self { self.fine_delay_ms = ms; self }

    pub fn synthetic_negative(w: usize, h: usize, frame: u32) -> Frame10 {
        Self::synthetic_negative_shifted(w, h, frame, 0)
    }

    /// Synthetic negative with optional film-advance shift (`shift_001mm` in `0.01 mm` units).
    /// Shifting moves the frame along the film advance axis (`y` on the vertical sensor, which renders
    /// horizontally left/right under the default 90° CW orientation), revealing clear film base borders
    /// at the shifted edge so per-frame framing adjustments are immediately visible in Mock mode. [MOCK]
    pub fn synthetic_negative_shifted(w: usize, h: usize, frame: u32, shift_001mm: i32) -> Frame10 {
        let mut rgb = Vec::with_capacity(w * h * 3);
        let mut ir = Vec::with_capacity(w * h);
        let base = [0.30f32, 0.65, 0.95]; // R,G,B base+fog density (orange mask) [MOCK]
        let ph = frame as f32 * 0.7;
        // Map shift_001mm (100 = 1.00 mm on a 36 mm frame) to sensor-Y pixel offset.
        // Under 90° CW display rotation (`dx = h - 1 - sy`), subtracting dy shifts the visible scene right for +shift.
        let dy_px = ((shift_001mm as f32 / 3600.0) * h as f32).round() as i32;
        for y in 0..h { for x in 0..w {
            let sy = y as i32 + dy_px;
            if sy < 0 || sy >= h as i32 {
                // Unexposed inter-frame film-base border (clear orange mask)
                for c in 0..3 {
                    rgb.push((base[c] * 256.0).round().clamp(0.0, 1023.0) as u16);
                }
                ir.push(120);
                continue;
            }
            let (u, v) = (x as f32 / w as f32, sy as f32 / h as f32);
            // sky gradient, ground, a sun disc and a few coloured patches
            let mut s = if v < 0.55 { [0.35 + 0.3 * v, 0.55 + 0.2 * v, 0.95 - 0.3 * v] } else { [0.35 + 0.2 * u, 0.45 + 0.1 * (u * 9.0 + ph).sin().abs(), 0.18] };
            let (dx, dy) = (u - 0.7 + 0.05 * ph.sin(), v - 0.28);
            if dx * dx + dy * dy * 2.25 < 0.012 { s = [1.0, 0.92, 0.7]; }
            // frame-number marker: `frame` white squares along the top edge [MOCK]
            if v < 0.08 { let k = (u * 20.0) as u32; if k < frame * 2 && k % 2 == 0 { s = [1.0, 1.0, 1.0]; } }
            let bx = ((u * 6.0) as usize).min(5);
            if v > 0.82 && v < 0.95 { let pal = [[0.8, 0.1, 0.1], [0.1, 0.7, 0.1], [0.1, 0.2, 0.8], [0.9, 0.8, 0.1], [0.8, 0.3, 0.7], [0.5, 0.5, 0.5]]; s = pal[bx]; }
            for c in 0..3 {
                let d = base[c] + 0.65 * (s[c].max(0.005) * 100.0).log10(); // gamma 0.65 negative
                rgb.push((d * 256.0).round().clamp(0.0, 1023.0) as u16);
            }
            ir.push(if (x / 37 + (sy as usize) / 23) % 17 == 0 { 300 } else { 120 }); // IR: a few "dust" specks [MOCK]
        }}
        Frame10 { w, h, rgb, ir: Some(ir) }
    }

    /// Synthetic `w x h` 8-bit greyscale `GET_RTSCAN 0x3109` live film strip (`121 x 181` for 135F,
    /// `121 x 97` for 135H), padded to a 4-byte boundary. [MOCK]
    pub fn synthetic_rtscan_strip(offset: i32) -> Vec<u8> {
        Self::synthetic_rtscan_strip_sized(offset, 121, 181)
    }

    pub fn synthetic_rtscan_strip_sized(offset: i32, w: usize, h: usize) -> Vec<u8> {
        let actual = w * h;
        let alloc = (actual + 3) & !3;
        let mut buf = vec![0u8; alloc];
        let pitch: i32 = if h <= 110 { 80 } else { 156 };
        let gap_half: i32 = if h <= 110 { 5 } else { 8 };
        let active_span = (pitch - 2 * gap_half) as f32;
        for y in 0..h {
            let fy = y as i32 + offset;
            let phase = fy.rem_euclid(pitch);
            let in_gap = phase < gap_half || phase >= pitch - gap_half;
            let row = y * w;
            for x in 0..w {
                let v = if x < 8 || x >= w - 8 {
                    245u8
                } else if (x < 16 || x >= w - 16) && (fy.rem_euclid(24) < 10) {
                    235u8
                } else if in_gap {
                    38u8
                } else {
                    let u = x.saturating_sub(16) as f32 / (w.saturating_sub(32).max(1)) as f32;
                    let v_rel = (phase - gap_half) as f32 / active_span;
                    let sky = if v_rel < 0.45 { 185.0 } else { 110.0 + 35.0 * (u * 6.0).sin().abs() };
                    let dx = u - 0.50;
                    let dy = v_rel - 0.52;
                    let subj = if dx * dx + dy * dy < 0.04 { 78.0 } else { sky };
                    subj.clamp(45.0, 220.0) as u8
                };
                buf[row + x] = v;
            }
        }
        buf
    }

    /// Synthetic continuous XPan (`65 × 24 mm`, `66.50 mm` pitch) negative strip viewport centered
    /// at `strip_center_mm` (slot 1 center = `0`). Renders `n_frames` exposed panoramic frames after
    /// a `10.0 mm` leader with `1.5 mm` clear-base inter-frame rebates and multi-frequency texture
    /// suitable for sub-pixel ZNCC stitching. [MOCK]
    pub fn synthetic_xpan_view(
        w: usize,
        h: usize,
        strip_center_mm: f64,
        y_px_per_mm: f64,
        n_frames: u32,
        bias: [f64; 3],
    ) -> Frame10 {
        let mut rgb = Vec::with_capacity(w * h * 3);
        let mut ir = Vec::with_capacity(w * h);
        let leader_mm = 10.0f64;
        let frame_w_mm = crate::stitch::XPAN_FRAME_WIDTH_MM;
        let pitch_mm = crate::stitch::XPAN_PITCH_MM;
        let y_mid = (h as f64 - 1.0) * 0.5;
        let x_scale = 22.81 / w.max(1) as f64;
        for y in 0..h {
            let pos_mm = strip_center_mm + (y as f64 - y_mid) / y_px_per_mm.max(0.5);
            let mut hit_frame: Option<(u32, f64)> = None;
            for i in 0..n_frames {
                let fc = leader_mm + frame_w_mm * 0.5 + i as f64 * pitch_mm;
                if (pos_mm - fc).abs() <= frame_w_mm * 0.5 {
                    hit_frame = Some((i + 1, pos_mm - (fc - frame_w_mm * 0.5)));
                    break;
                }
            }
            for x in 0..w {
                let x_mm = x as f64 * x_scale;
                let base_vals = if let Some((fnum, ly_mm)) = hit_frame {
                    let ph = fnum as f64 * 1.37;
                    let f1 = (x_mm * 0.55 + ly_mm * 0.42 + ph).sin();
                    let f2 = (x_mm * 1.25 - ly_mm * 0.88 + ph * 0.5).cos();
                    let f3 = (x_mm * 0.23 + ph).sin() * (ly_mm * 0.31).cos();
                    let sky = 0.5 + 0.25 * (x_mm / 22.81 - 0.5);
                    let r = 460.0 + 135.0 * f1 + 80.0 * f2 + 90.0 * f3 + 65.0 * sky;
                    let g = 505.0 + 125.0 * f1 + 85.0 * f2 + 75.0 * (f3 + 0.2);
                    let b = 550.0 + 115.0 * f1 + 70.0 * f2 + 95.0 * (f3 - 0.15);
                    let stripe = if ly_mm < 4.5 && ((x_mm * 0.8) as u32) < fnum * 2 && (((x_mm * 0.8) as u32) % 2 == 0) {
                        130.0
                    } else {
                        0.0
                    };
                    [r + stripe, g + stripe, b + stripe]
                } else {
                    [115.0, 118.0, 112.0]
                };
                for c in 0..3 {
                    rgb.push((base_vals[c] + bias[c]).round().clamp(0.0, 1023.0) as u16);
                }
                ir.push(140);
            }
        }
        Frame10 { w, h, rgb, ir: Some(ir) }
    }

    fn stage_block(&mut self, pi: PackInfo, frame: u32) -> u32 {
        self.stage_block_shifted(pi, frame, 0)
    }

    fn stage_block_shifted(&mut self, pi: PackInfo, frame: u32, shift_001mm: i32) -> u32 {
        let f = Self::synthetic_negative_shifted(pi.width(), pi.ysize, frame, shift_001mm);
        let tag = self.next_tag; self.next_tag += 1;
        self.blocks.insert(tag, packed::pack(&f, &pi, true));
        // DTM type 1 "data ready" {1, id, 0, 4, ch} [CODE format: fw GDTM_DataWriteReqFunc]
        self.queue(ids::lch_index::DTM_CTRL, dtm::encode(&[1, tag, 0, 4, 2]));
        tag
    }

    /// Stage a real-wire prescan block: raw interleaved u16 LE 10-bit RGB (`w * h * 6` bytes, no file header,
    /// no pre-read DTM type-1 packet) matching `docs/VMWARE_LOG_TRACE_DECODED.md` Cycle 11 [DATA].
    fn stage_real_rgb16(&mut self, w: usize, h: usize, frame: u32) -> u32 {
        self.stage_real_rgb16_shifted(w, h, frame, 0)
    }

    fn stage_real_rgb16_shifted(&mut self, w: usize, h: usize, frame: u32, shift_001mm: i32) -> u32 {
        let f = Self::synthetic_negative_shifted(w, h, frame, shift_001mm);
        let tag = self.next_tag; self.next_tag += 1;
        self.blocks.insert(tag, packed::pack_u16le_rgb(&f));
        tag
    }

    fn put_geom(p: &mut [u8], pi: PackInfo, tag: u32, frame: u32) {
        for (off, v) in [(geom::XSIZE, pi.xsize as u32), (geom::YSIZE, pi.ysize as u32), (geom::DUMMY, pi.dummy as u32),
                         (geom::PLANES, pi.planes as u32), (geom::TAG, tag), (geom::FRAME, frame)] {
            p[off..off + 4].copy_from_slice(&v.to_be_bytes());
        }
    }

    /// Prescan completion: frame at +0x0c and tag area A at +0x10 {tag, nblocks, size} as the firmware
    /// builds it [CODE layout]; geometry at the MOCK-DEFINED `pgeom` offsets.
    fn put_prescan_area(p: &mut [u8], pi: PackInfo, tag: u32, size: u32, frame: u32) {
        for (off, v) in [(0x0c, frame), (0x10, tag), (0x14, 1), (0x18, size),
                         (pgeom::XSIZE, pi.xsize as u32), (pgeom::YSIZE, pi.ysize as u32), (pgeom::DUMMY, pi.dummy as u32), (pgeom::PLANES, pi.planes as u32)] {
            p[off..off + 4].copy_from_slice(&v.to_be_bytes());
        }
    }

    fn handle_edb(&mut self, e: Edb) {
        self.log.push(format!("<- {} len={}", ec::name(e.ec), e.payload.len()));
        let resp = edb::response_ec;
        let base = if edb::is_indication(e.ec) { e.ec & 0x3fff } else { e.ec };
        match base {
            0x1021 => { self.routes_known = true; return; }
            0x1020 => { // resolve: the fw router answers 0x9021 {oid,0} for each oid it hosts (fw 0xc2418) [CODE]
                for o in crate::nn::u16_list(&e.payload) {
                    if o == 0xffff { let h = self.hosted(); self.announce(&h); }
                    else if self.hosted().contains(&o) { self.announce(&[o]); }
                }
                return;
            }
            _ => {}
        }
        if self.loader_mode {
            // RTC slave keeps polling for the PC master [DATA: periodic 9020 {1021}]
            self.router_resolve(crate::nn::pc::RTCSRV);
        }
        if !self.hosted().contains(&e.did) {
            // unknown destination: 1 + RESOLVE_RETRIES resolves, then NN_SEND_ERROR {router, ec, 1} [CODE+DATA]
            for _ in 0..=crate::nn::RESOLVE_RETRIES { self.router_resolve(e.did); }
            let mut p = crate::nn::ROUTER.to_be_bytes().to_vec();
            p.extend_from_slice(&e.ec.to_be_bytes());
            p.extend_from_slice(&1u16.to_be_bytes());
            self.send_edb(Edb::new(e.did, e.sid, ec::NN_SEND_ERROR, p));
            return;
        }
        match (e.did, e.ec) {
            (ids::oid::LOADER_LOAD, ec::LDR_1090) => {
                let li = crate::nn::LoaderInfo { mode: if self.loader_mode { 0 } else { 1 }, ppc: "MOCK-PPC 0.0".into(), dsp: "MOCK-DSP 0.0".into(), h8s: "MOCK-H8S 0.0".into() };
                self.send_edb(Edb::new(ids::oid::LOADER_LOAD, e.sid, resp(e.ec), li.encode()));
                return;
            }
            (ids::oid::LOADER_BOOT, ec::LDR_1077) => {
                self.send_edb(Edb::new(ids::oid::LOADER_BOOT, e.sid, resp(e.ec), vec![]));
                if self.loader_mode { self.loader_mode = false; self.app_starts += 1; if !self.silent { let h = self.hosted(); self.announce(&h); } }
                return;
            }
            (d, _) if d != ids::oid::GMB_MAIN => { return; }
            _ => {}
        }
        match e.ec {
            ec::POFFCHK => self.reply(&e, resp(e.ec), 8, |_| {}),
            ec::RUNNINGLOG => {
                if self.drop_runninglog_replies > 0 {
                    self.drop_runninglog_replies -= 1;
                    return;
                }
                // Real firmware [CODE Gsgb_SendSpRes_RUNNINGLOG]: returns status 1 (error-responder)
                // in root state 0 (before INITIALIZE) and status 0 (normal) in root state >= 1.
                let st: u32 = if self.gmb_stuck_in_m0_4 || self.init_at.is_none() { 1 } else { 0 };
                self.reply(&e, resp(e.ec), 0xb0, |p| {
                    p[4..8].copy_from_slice(&st.to_be_bytes());
                    p[8..16].copy_from_slice(b"MOCKLOG\0");
                });
                if self.gmb_stuck_in_m0_4 {
                    self.send_edb(Edb::new(
                        ids::oid::GMB_MAIN,
                        e.sid,
                        ec::IND_MSG_DISPLAY,
                        [0x3201u16, 0x3101, 0x3201, 0x3201].iter().flat_map(|x| x.to_be_bytes()).collect(),
                    ));
                }
            }
            ec::PWRON if self.gmb_stuck_in_m0_4 || (self.refuse_pwron_when_init && self.init_at.is_some()) => {
                // Already initialized (state >= 1): firmware error-responder returns status 1 + 0xb129 0x3201.
                self.reply(&e, resp(e.ec), 0x4c, |p| {
                    p[4..8].copy_from_slice(&1u32.to_be_bytes());
                });
                self.send_edb(Edb::new(
                    ids::oid::GMB_MAIN,
                    e.sid,
                    ec::IND_MSG_DISPLAY,
                    [0x3201u16, 0x3101, 0x3201, 0x3201].iter().flat_map(|x| x.to_be_bytes()).collect(),
                ));
            }
            ec::PWRON => {
                self.powered = true;
                if self.carrier_link_error {
                    for m in [0x15eeu16, 0x15ed] { self.send_edb(Edb::new(ids::oid::GMB_MAIN, e.sid, ec::IND_MSG_CLEAR, [0x3401u16, 0x3101, 0x3401, m].iter().flat_map(|x| x.to_be_bytes()).collect())); }
                    // carrier block as recorded in 0.2.5: type 0, "not initialised" bits, link-error nibble 3
                    self.carrier_block = vec![0; 0x1c];
                    self.carrier_block[5] = 0x40; self.carrier_block[9] = 0x30; self.carrier_block[12] = 0xff; self.carrier_block[13] = 0xff; self.carrier_block[15] = 0x0e;
                    let cb = self.carrier_block.clone();
                    self.reply(&e, ec::IND_STATE, 0x44, |p| p[4..0x20].copy_from_slice(&cb));
                    self.send_edb(Edb::new(ids::oid::GMB_MAIN, e.sid, ec::IND_MSG_DISPLAY, [0x3401u16, 0x3101, 0x3401, 0x14b4].iter().flat_map(|x| x.to_be_bytes()).collect()));
                }
                let id4: [u8; 4] = self.upload.as_ref().map(|u| [u.1[0], u.1[1], u.1[2], u.1[3]]).unwrap_or([0; 4]);
                self.reply(&e, resp(e.ec), 0x4c, |p| {
                    p[8..12].copy_from_slice(&id4); // PWRON reply carries the first 4 bytes of the ID file [CODE]
                    for i in 0..7 { p[0x14 + 8 * i..0x14 + 8 * i + 7].copy_from_slice(b"0000000"); }
                });
                let cb = self.carrier_block.clone();
                self.reply(&e, ec::IND_STATE, 0x44, |p| p[4..0x20].copy_from_slice(&cb));
                if self.mfc_mode {
                    self.pending_carrier_uploads.push_back(("CyM80801709Aj.dat".into(), Self::synthetic_mfc_aj_dat()));
                    self.start_next_carrier_upload();
                }
            }
            ec::CY_VERSION_TABLE => {
                // fw zCyMan_0_m0_1e12s1p..e5s3p: power the carrier, version exchange, reply 0x7493 {3401, 3101, base params with +4..+8 zeroed} [CODE]
                self.carrier_requests.push((e.ec, e.payload.clone()));
                if self.carrier_link_error { return; } // MOCK: no answer while the link is down [ESTIMATE]
                let cb = if self.mfc_mode {
                    self.build_mfc_carrier_block(false)
                } else {
                    let mut cb = vec![0u8; 0x1c];
                    cb[4] = 0x10; // type 1 = 135 AFC, initialised
                    cb[0x10..0x14].copy_from_slice(&[0x00, 0x01, 0x00, 0x02]); // MOCK carrier version
                    cb
                };
                self.carrier_block = cb.clone();
                let mut p = vec![0x34, 0x01, 0x31, 0x01, 0, 0, 0, 0];
                p.extend_from_slice(&cb[4..0x10]);
                self.send_edb(Edb::new(0x3401, e.sid, 0x7493, p));
                self.reply(&e, ec::IND_STATE, 0x44, |q| q[4..0x20].copy_from_slice(&cb));
            }
            ec::CY_AFC_FEED => {
                self.carrier_requests.push((e.ec, e.payload.clone()));
                if self.mfc_mode {
                    let cb = self.carrier_block.clone();
                    self.reply(&e, resp(e.ec), 0x18, |p| {
                        p[4..8].copy_from_slice(&0x0000_0010u32.to_be_bytes());
                        if cb.len() >= 0x10 {
                            p[8..0x14].copy_from_slice(&cb[4..0x10]);
                        }
                    });
                    return;
                }
                if let Some(full) = e.payload.get(4..6).and_then(|s| s.try_into().ok()).map(u16::from_be_bytes) {
                    self.mock_afc_feed_full = full.clamp(3600, 4000);
                }
                self.reply(&e, resp(e.ec), 8, |_| {});
            }
            ec::INITIALIZE if self.upload.is_some() => {
                // hardware 0.2.3 order: IND_STATE, then the UPLOAD request; the reply waits for 0x7128 [DATA]
                self.init_payloads.push(e.payload.clone());
                let (name, mut data) = self.upload.clone().unwrap();
                // the uploaded file reports the SetDate that INITIALIZE just carried [DATA: hardware, zeros and real date]
                if data.len() == crate::idfile::LEN && e.payload.len() == 0x24 {
                    data[crate::idfile::off::SET_DATE..][..4].copy_from_slice(&e.payload[0x20..0x24]);
                }
                let tag = 0x0100_0001u32;
                self.blocks.insert(tag, data.clone());
                let cb = self.carrier_block.clone();
                self.reply(&e, ec::IND_STATE, 0x44, |p| { p[4..0x20].copy_from_slice(&cb); p[0x38..0x3c].copy_from_slice(&1u32.to_be_bytes()); });
                let mut p = vec![0x32, 0x01, 0x31, 0x01];
                let mut n = name.as_bytes().to_vec(); n.resize(32, 0); p.extend(n);
                for w in [tag, data.len() as u32, data.len() as u32, 1, 0, 0] { p.extend(w.to_be_bytes()); }
                self.send_edb(Edb::new(ids::oid::GMB_MAIN, e.sid, ec::UPLOAD, p));
                self.pending_init = Some((e.sid, name, tag));
            }
            0x7128 => { // host's answer to our UPLOAD: {src, dst, status, name[32], tag}
                let st = u32::from_be_bytes(e.payload.get(4..8).and_then(|s| s.try_into().ok()).unwrap_or([9; 4]));
                let nm = e.payload.get(8..40).map(|b| String::from_utf8_lossy(&b[..b.iter().position(|&c| c == 0).unwrap_or(32)]).to_string()).unwrap_or_default();
                let tag = u32::from_be_bytes(e.payload.get(0x28..0x2c).and_then(|s| s.try_into().ok()).unwrap_or([0; 4]));
                self.upload_replies.push((st, nm.clone(), tag));
                if let Some((sid, name, t)) = self.pending_init.take() {
                    let good = st == 0 && nm == name && tag == t && e.payload.len() == 0x2c;
                    let mut p = ids::oid::GMB_MAIN.to_be_bytes().to_vec();
                    p.extend_from_slice(&sid.to_be_bytes());
                    p.extend_from_slice(&(if good { 0u32 } else { 1u32 }).to_be_bytes());
                    self.send_edb(Edb::new(ids::oid::GMB_MAIN, sid, 0x7102, p));
                    self.init_at.get_or_insert_with(std::time::Instant::now);
                    if good && self.film_on_init { self.send_edb(Edb::new(ids::oid::GMB_MAIN, sid, ec::IND_FILM_135, vec![0x32, 0x01, 0x31, 0x01, 0, 0, 0, 0])); }
                } else if let Some((_name, _t)) = self.pending_carrier_upload_active.take() {
                    self.start_next_carrier_upload();
                }
            }
            ec::INITIALIZE => {
                self.init_at = Some(std::time::Instant::now());
                self.reply(&e, resp(e.ec), 8, |_| {});
                if self.film_on_init { self.reply(&e, ec::IND_FILM_135, 8, |_| {}); }
            }
            ec::WRT_MODE => {
                let mode = u32::from_be_bytes(e.payload.get(4..8).and_then(|s| s.try_into().ok()).unwrap_or([0; 4]));
                self.wrt_modes.push(mode);
                if e.payload.len() >= 8 {
                    let fm = u16::from_be_bytes([e.payload[6], e.payload[7]]);
                    if fm != 0 {
                        self.last_wrt_film_mode = fm;
                    }
                }
                self.wrt_mode_payloads.push(e.payload.clone());
                self.reply(&e, resp(e.ec), 8, |_| {});
            }
            ec::SK_START_IND => {
                self.sk_starts += 1;
                if let Some(id) = e.payload.get(4..6).and_then(|s| s.try_into().ok()).map(u16::from_be_bytes) {
                    self.sk_mask_ids.push(id);
                }
            }
            ec::CY_FILM_ADJUST => {
                if e.payload.len() >= 8 {
                    let k = [e.payload[4], e.payload[5], e.payload[6], e.payload[7]];
                    self.film_adjust_keys.push(k);
                    // Exact CYA25.cbf 0xe2ce / 0xe336 / 0x2b468..0x2b4de key mapping:
                    // k0 = MicroBack (-6, motor 0x44), k1 = MicroFwd (+6, motor 0x41),
                    // k2 = FrameBack (-48, motor 0x48), k3 = FrameFwd (+48, motor 0x42)
                    if k != [1, 1, 1, 1] {
                        if k[0] != 0 && k[1] == 0 && k[2] == 0 && k[3] == 0 { self.mock_film_offset -= 6; }
                        else if k[1] != 0 && k[0] == 0 && k[2] == 0 && k[3] == 0 { self.mock_film_offset += 6; }
                        else if k[2] != 0 && k[0] == 0 && k[1] == 0 && k[3] == 0 { self.mock_film_offset -= 48; }
                        else if k[3] != 0 && k[0] == 0 && k[1] == 0 && k[2] == 0 { self.mock_film_offset += 48; }
                    }
                }
            }
            ec::CY_FLM_PRS => {
                // ScanMain / SeqMaskPress.dll: 0 = Press, 1 = Release.
                let press = e.payload.get(4..6).map(|b| u16::from_be_bytes([b[0], b[1]]) == 0).unwrap_or(false);
                self.mask_press_cmds.push(press);
                let sub = if self.mfc_mode { 0x0010u16 } else { 0u16 };
                self.reply(&e, resp(e.ec), 8, |p| {
                    p[4..6].copy_from_slice(&0u16.to_be_bytes());
                    p[6..8].copy_from_slice(&sub.to_be_bytes());
                });
            }
            ec::RTSCAN_EXECUTION => {
                if self.rtscan_active {
                    // Matches PPC25 zSGB_Main_0_m0_2e4s0p: refuses 0x3107 when Gsgb_FlgRealTimeScan != 0.
                    self.reply(&e, resp(e.ec), 8, |p| p[4..8].copy_from_slice(&1u32.to_be_bytes()));
                    self.reply(&e, ec::IND_MSG_DISPLAY, 8, |p| {
                        p[4..6].copy_from_slice(&0x3201u16.to_be_bytes());
                        p[6..8].copy_from_slice(&0x3201u16.to_be_bytes());
                    });
                    return;
                }
                self.rtscan_active = true;
                self.rtscan_starts += 1;
                self.rtscan_pulls = 0;
                if self.mfc_mode {
                    // MFC-10AR: 0x3107 transitions gmb_main m0_2 -> m0_3, but leaves Gsgb_FirstKomaID == 100
                    // until FRAME_DECISION 0x311d allocates koma slot 1.
                    self.frame_loaded = true;
                    self.mfc_frame_decided = false;
                }
                if e.payload.len() >= 0x0c {
                    let fm = u32::from_be_bytes(e.payload[0x08..0x0c].try_into().unwrap());
                    self.rtscan_film_modes.push(fm);
                }
                if e.payload.len() >= 0x1c {
                    let w = u32::from_be_bytes(e.payload[0x14..0x18].try_into().unwrap()) as usize;
                    let h = u32::from_be_bytes(e.payload[0x18..0x1c].try_into().unwrap()) as usize;
                    if w > 0 && h > 0 && w <= 512 && h <= 512 {
                        self.rtscan_dims = (w, h);
                    }
                }
                self.reply(&e, resp(e.ec), 8, |_| {});
            }
            ec::GET_RTSCAN => {
                if self.rtscan_active && self.frame_loaded {
                    self.rtscan_pulls += 1;
                    let tag = self.next_tag; self.next_tag += 1;
                    let (rw, rh) = self.rtscan_dims;
                    let strip = Self::synthetic_rtscan_strip_sized(self.mock_film_offset, rw, rh);
                    let alloc = strip.len() as u32;
                    let actual = (rw * rh) as u32;
                    self.blocks.insert(tag, strip);
                    self.reply(&e, resp(e.ec), 0x24, |p| {
                        p[8..12].copy_from_slice(&tag.to_be_bytes());
                        p[12..16].copy_from_slice(&1u32.to_be_bytes());
                        p[16..20].copy_from_slice(&alloc.to_be_bytes());
                        p[20..24].copy_from_slice(&actual.to_be_bytes());
                    });
                } else {
                    self.reply(&e, resp(e.ec), 0x24, |p| p[4..8].copy_from_slice(&1u32.to_be_bytes()));
                }
            }
            ec::RTSCAN_COMPLETION => {
                self.rtscan_active = false;
                self.rtscan_stops += 1;
                self.reply(&e, resp(e.ec), 8, |_| {});
            }
            ec::FRAME_EXECUTION if self.film_jammed => {
                self.reply(&e, resp(e.ec), 0x1c, |p| p[4..8].copy_from_slice(&1u32.to_be_bytes()));
                self.reply(&e, ec::IND_MSG_DISPLAY, 8, |p| { p[0..2].copy_from_slice(&0x3401u16.to_be_bytes()); p[2..4].copy_from_slice(&0x3101u16.to_be_bytes()); p[4..6].copy_from_slice(&0x3401u16.to_be_bytes()); p[6..8].copy_from_slice(&0x13eeu16.to_be_bytes()); });
            }
            ec::FRAME_EXECUTION => {
                self.frame_executions += 1;
                // root state 2 (m0_3e0s0p) loads the film into frame-search state [CODE]
                self.frame_loaded = true;
                if self.fail_auto_frame_search {
                    self.mock_film_offset = -36; // visibly off-center so operator shifts it into center!
                }
                if self.carrier_block.len() >= 10 {
                    self.carrier_block[7] = 0x14;
                    self.carrier_block[8] = 0x52;
                    self.carrier_block[9] = 0x10;
                }
                let cb = self.carrier_block.clone();
                self.reply(&e, ec::IND_STATE, 0x44, |p| {
                    p[4..0x20].copy_from_slice(&cb);
                    p[0x38..0x3c].copy_from_slice(&2u32.to_be_bytes());
                });
                let fail = self.fail_auto_frame_search;
                let w2_zero = self.fail_auto_frame_search_w2_zero;
                self.reply(&e, resp(e.ec), 0x1c, |p| {
                    if fail {
                        p[4..8].copy_from_slice(&1u32.to_be_bytes());
                    } else if !w2_zero {
                        // w2 = 1: CYA25 auto-locked Frame 1 (sm3 st 10); w2 = 0: manual align (sm3 st 5)
                        p[12..16].copy_from_slice(&1u32.to_be_bytes());
                    }
                });
            }
            ec::PRESCAN_EXECUTION | ec::FIRST_PRESCAN_EXECUTION if self.film_jammed => {
                self.reply(&e, resp(e.ec), 0x14, |p| p[4..8].copy_from_slice(&1u32.to_be_bytes()));
                self.reply(&e, ec::IND_MSG_DISPLAY, 8, |p| { p[0..2].copy_from_slice(&0x3401u16.to_be_bytes()); p[2..4].copy_from_slice(&0x3101u16.to_be_bytes()); p[4..6].copy_from_slice(&0x3401u16.to_be_bytes()); p[6..8].copy_from_slice(&0x13eeu16.to_be_bytes()); });
            }
            ec::PRESCAN_EXECUTION | ec::FIRST_PRESCAN_EXECUTION if !self.frame_loaded || self.rtscan_active => {
                self.reply(&e, resp(e.ec), 0x14, |p| p[4..8].copy_from_slice(&1u32.to_be_bytes()));
                self.reply(&e, ec::IND_MSG_DISPLAY, 8, |p| { p[4..6].copy_from_slice(&0x3201u16.to_be_bytes()); p[6..8].copy_from_slice(&0x3201u16.to_be_bytes()); });
            }
            ec::PRESCAN_EXECUTION | ec::FIRST_PRESCAN_EXECUTION if self.refuse_prescan_status1_no_b129 || (self.mfc_mode && !self.mfc_frame_decided) => {
                self.prescan_requests.push(e.ec);
                self.prescan_payloads.push(e.payload.clone());
                self.reply(&e, resp(e.ec), 0x14, |p| p[4..8].copy_from_slice(&1u32.to_be_bytes()));
            }
            ec::PRESCAN_EXECUTION | ec::FIRST_PRESCAN_EXECUTION => {
                self.prescan_payloads.push(e.payload.clone());
                // 0.2.13: whole-roll prescan [CODE fw]: one 0x3112 (fast prescan, root 4) or 0x310c (normal prescan,
                // root 3) makes the firmware prescan frame after frame, advancing with carrier NXT_PRS, and send one
                // completion indication (0xb115 / 0xb10e) per frame; the reply (0x7112 / 0x710c, status 0) comes only
                // after the last frame, whose completion carries the film-end flag 1 (koma +0xe).
                // MOCK: the roll has `frames_on_strip` frames unless `whole_roll_prescan` is false (legacy per-request mock).
                let frame = u32::from_be_bytes(e.payload.get(4..8).and_then(|s| s.try_into().ok()).unwrap_or([0; 4]));
                let fast = e.ec == ec::FIRST_PRESCAN_EXECUTION;
                let ind = if fast { (ec::IND_FIRST_PRESCAN_COMPLETION, 0x1b4usize) } else { (ec::IND_PRESCAN_COMPLETION, 0x188usize) };
                let end_off = if fast { 0x1ac } else { 0x180 };
                if self.whole_roll_prescan {
                    self.prescan_requests.push(e.ec);
                    let pitch_mm = self.mock_afc_feed_full as f64 / 100.0;
                    self.mock_slot_positions_mm.clear();
                    let optical_xpan = self.mock_xpan_strip && self.mock_xpan_optical;
                    let n = if self.mfc_mode {
                        1
                    } else if optical_xpan {
                        self.mock_xpan_frames.max(1)
                    } else if self.mock_xpan_strip {
                        let strip_end_mm = 10.0 + self.mock_xpan_frames.max(1) as f64 * crate::stitch::XPAN_PITCH_MM + 12.0;
                        ((strip_end_mm / pitch_mm).ceil() as u32).max(2)
                    } else {
                        self.frames_on_strip.max(1)
                    };
                    let pi = self.prescan;
                    let real_wire = self.real_wire_prescan && !fast;
                    if fast { self.reply(&e, ec::IND_FIRST_BASEDENSITY, 0x2c, |_| {}); }
                    for f in 1..=n {
                        self.prescan_order.push(f);
                        self.carrier_pos = f;
                        let slot_pos_mm = if optical_xpan {
                            // Real CYA25 optical lock on XPan: stops at Half A (`leading_edge + 17.5 mm`, `66.50 mm` pitch).
                            10.0 + 17.5 + (f - 1) as f64 * crate::stitch::XPAN_PITCH_MM
                        } else {
                            (f - 1) as f64 * pitch_mm
                        };
                        self.mock_slot_positions_mm.push(slot_pos_mm);
                        if real_wire {
                            let (w, h) = crate::payload::prescan::dims_from_payload(&e.payload)
                                .unwrap_or((crate::payload::prescan::DEFAULT_WIDTH, crate::payload::prescan::DEFAULT_HEIGHT));
                            let tag = if self.mock_xpan_strip {
                                let y_px_per_mm = crate::payload::finescan::PRESCAN_Y_PX_PER_MM_AT_UNIT_MAG
                                    * crate::payload::finescan::DEFAULT_OPT_MAG;
                                let view = Self::synthetic_xpan_view(
                                    w, h, slot_pos_mm, y_px_per_mm, self.mock_xpan_frames.max(1), [0.0; 3],
                                );
                                let t = self.next_tag; self.next_tag += 1;
                                self.blocks.insert(t, packed::pack_u16le_rgb(&view));
                                t
                            } else {
                                self.stage_real_rgb16(w, h, f)
                            };
                            let size = self.blocks.get(&tag).map(|b| b.len() as u32).unwrap_or(0);
                            let frm_pos = (1800.0 + slot_pos_mm / crate::stitch::CARRIER_MM_PER_PULSE)
                                .round()
                                .clamp(0.0, u16::MAX as f64) as u16;
                            let pas_count: u32 = if optical_xpan && f > 1 { 1 } else { 0 };
                            let dx_code: u16 = if self.mock_xpan_strip {
                                0x8010u16.wrapping_add((f * 10) as u16)
                            } else if !self.mfc_mode && self.last_wrt_film_mode == 1 {
                                0x8015u16.wrapping_add(((f - 1) * 6) as u16)
                            } else {
                                0
                            };
                            if !self.mfc_mode && !self.mock_xpan_strip && self.last_wrt_film_mode == 1 && f == n.min(2) {
                                // Emit real mid-prescan IND_FILM_135 (DX 95-7 · Kodak UltraMax 400)
                                self.send_edb(Edb::new(
                                    ids::oid::GMB_MAIN,
                                    e.sid,
                                    ec::IND_FILM_135,
                                    vec![0x32, 0x01, 0x31, 0x01, 0x8e, 0x7d, 0x00, 0x02],
                                ));
                            }
                            self.reply(&e, ind.0, ind.1, |p| {
                                // Real hardware 0xb10e: tag area A populated, 280 bytes at +0x4c..+0x164 all zero [DATA]
                                p[0x0c..0x10].copy_from_slice(&f.to_be_bytes());
                                p[0x10..0x14].copy_from_slice(&tag.to_be_bytes());
                                p[0x14..0x18].copy_from_slice(&1u32.to_be_bytes());
                                p[0x18..0x1c].copy_from_slice(&size.to_be_bytes());
                                p[0x1c..0x20].copy_from_slice(&size.to_be_bytes());
                                if p.len() >= 0x186 {
                                    p[0x164..0x166].copy_from_slice(&dx_code.to_be_bytes());
                                    p[0x168..0x16c].copy_from_slice(&pas_count.to_be_bytes());
                                    p[0x16c..0x170].copy_from_slice(&0u32.to_be_bytes());
                                    p[0x184..0x186].copy_from_slice(&frm_pos.to_be_bytes());
                                }
                                if f == n { p[end_off..end_off + 4].copy_from_slice(&1u32.to_be_bytes()); }
                            });
                        } else {
                            let tag = self.stage_block(pi, f);
                            let size = self.blocks.get(&tag).map(|b| b.len() as u32).unwrap_or(0);
                            let dx_code: u16 = if !self.mfc_mode && !self.mock_xpan_strip && self.last_wrt_film_mode == 1 {
                                0x8015u16.wrapping_add(((f - 1) * 6) as u16)
                            } else {
                                0
                            };
                            if !self.mfc_mode && !self.mock_xpan_strip && self.last_wrt_film_mode == 1 && f == n.min(2) {
                                self.send_edb(Edb::new(
                                    ids::oid::GMB_MAIN,
                                    e.sid,
                                    ec::IND_FILM_135,
                                    vec![0x32, 0x01, 0x31, 0x01, 0x8e, 0x7d, 0x00, 0x02],
                                ));
                            }
                            self.reply(&e, ind.0, ind.1, |p| {
                                Self::put_prescan_area(p, pi, tag, size, f);
                                if p.len() >= 0x166 && dx_code != 0 {
                                    p[0x164..0x166].copy_from_slice(&dx_code.to_be_bytes());
                                }
                                if f == n { p[end_off..end_off + 4].copy_from_slice(&1u32.to_be_bytes()); }
                            });
                        }
                    }
                    if fast && self.fast_prescan_stays_in_root4 { self.root_fast = true; }
                    self.reply(&e, resp(e.ec), 0x14, |_| {});
                } else {
                    self.prescan_requests.push(e.ec);
                    self.prescan_order.push(frame);
                    self.carrier_pos = frame;
                    self.reply(&e, resp(e.ec), 0x14, |_| {});
                    if fast { self.reply(&e, ec::IND_FIRST_BASEDENSITY, 0x2c, |_| {}); }
                    let pi = self.prescan;
                    let tag = self.stage_block(pi, frame);
                    let size = self.blocks.get(&tag).map(|b| b.len() as u32).unwrap_or(0);
                    self.reply(&e, ind.0, ind.1, |p| Self::put_prescan_area(p, pi, tag, size, frame));
                }
            }
            ec::FINESCAN_EXECUTION if self.root_fast => {
                // m0_5 (root 4, fast prescan) does not map FINESCAN 0x3110 [CODE fw m0_5if]: refused
                self.reply(&e, resp(e.ec), 0x14, |p| p[4..8].copy_from_slice(&1u32.to_be_bytes()));
            }
            ec::FRAME_DECISION => {
                // m0_3 event 2 (FRAME_DECISION 0x311d) -> carrier DTC_FRM [DATA vmware.log #146-#149]:
                // advances carrier status 10 14 52 10 -> 10 18 72 10 before PRESCAN_EXECUTION 0x310c.
                // On MFC-10AR, CyMan 0x3408 returns koma_num=1 so Gsgb_FirstKomaID becomes 1.
                self.frame_decisions += 1;
                self.root_fast = false;
                if self.mfc_mode {
                    self.mfc_frame_decided = true;
                    self.carrier_block = self.build_mfc_carrier_block(false);
                } else if self.carrier_block.len() >= 10 {
                    self.carrier_block[7] = 0x18;
                    self.carrier_block[8] = 0x72;
                    self.carrier_block[9] = 0x10;
                }
                let cb = self.carrier_block.clone();
                self.reply(&e, ec::IND_STATE, 0x44, |p| {
                    p[4..0x20].copy_from_slice(&cb);
                    p[0x38..0x3c].copy_from_slice(&2u32.to_be_bytes());
                });
                self.reply(&e, resp(e.ec), 0x14, |p| {
                    p[8..12].copy_from_slice(&1u32.to_be_bytes());
                    p[12..16].copy_from_slice(&1u32.to_be_bytes());
                    p[16..20].copy_from_slice(&0x4du32.to_be_bytes());
                });
            }
            ec::AF_EXECUTION => {
                if e.payload.len() >= 0x10 {
                    let fm = u32::from_be_bytes(e.payload[0x0c..0x10].try_into().unwrap());
                    self.af_film_modes.push(fm);
                }
                let frame = u32::from_be_bytes(e.payload.get(0x10..0x14).and_then(|s| s.try_into().ok()).unwrap_or([0; 4]));
                self.af_executions.push(frame);
                self.reply(&e, resp(e.ec), 0x0c, |_| {});
            }
            ec::SK_STOP_IND => {
                self.sk_stops += 1;
            }
            ec::REPRESCAN_EXECUTION if self.film_jammed => {
                self.reply(&e, resp(e.ec), 0x16c, |p| p[4..8].copy_from_slice(&1u32.to_be_bytes()));
                self.reply(&e, ec::IND_MSG_DISPLAY, 8, |p| { p[0..2].copy_from_slice(&0x3401u16.to_be_bytes()); p[2..4].copy_from_slice(&0x3101u16.to_be_bytes()); p[4..6].copy_from_slice(&0x3401u16.to_be_bytes()); p[6..8].copy_from_slice(&0x13eeu16.to_be_bytes()); });
            }
            ec::REPRESCAN_EXECUTION => {
                let rd = |o: usize| u32::from_be_bytes(e.payload.get(o..o + 4).and_then(|s| s.try_into().ok()).unwrap_or([0; 4]));
                let job_id = rd(crate::payload::represcan::JOB_ID);
                let frame = rd(crate::payload::represcan::FRAME);
                let shift_001mm = crate::payload::represcan::shift_from_payload(&e.payload).unwrap_or(0);
                self.represcan_requests.push((frame, shift_001mm));
                if self.real_wire_prescan {
                    let (w, h) = crate::payload::represcan::dims_from_payload(&e.payload)
                        .unwrap_or((crate::payload::prescan::DEFAULT_WIDTH, crate::payload::prescan::DEFAULT_HEIGHT));
                    let tag = if self.mock_xpan_strip {
                        let y_px_per_mm = crate::payload::finescan::PRESCAN_Y_PX_PER_MM_AT_UNIT_MAG
                            * crate::payload::finescan::DEFAULT_OPT_MAG;
                        let pitch_mm = self.mock_afc_feed_full as f64 / 100.0;
                        let base_mm = self.mock_slot_positions_mm
                            .get(frame.saturating_sub(1) as usize)
                            .copied()
                            .unwrap_or_else(|| frame.saturating_sub(1) as f64 * pitch_mm);
                        let pos_mm = base_mm + shift_001mm as f64 / 100.0;
                        let bias = if self.xpan_half_counter % 2 == 1 { [6.0, -4.0, 3.0] } else { [0.0; 3] };
                        self.xpan_half_counter += 1;
                        let view = Self::synthetic_xpan_view(w, h, pos_mm, y_px_per_mm, self.mock_xpan_frames.max(1), bias);
                        let t = self.next_tag; self.next_tag += 1;
                        self.blocks.insert(t, packed::pack_u16le_rgb(&view));
                        t
                    } else {
                        self.stage_real_rgb16_shifted(w, h, frame, shift_001mm)
                    };
                    let size = self.blocks.get(&tag).map(|b| b.len() as u32).unwrap_or(0);
                    self.reply(&e, resp(e.ec), 0x16c, |p| {
                        p[0x08..0x0c].copy_from_slice(&job_id.to_be_bytes());
                        p[0x0c..0x10].copy_from_slice(&frame.to_be_bytes());
                        p[0x10..0x14].copy_from_slice(&tag.to_be_bytes());
                        p[0x14..0x18].copy_from_slice(&1u32.to_be_bytes());
                        p[0x18..0x1c].copy_from_slice(&size.to_be_bytes());
                        p[0x1c..0x20].copy_from_slice(&size.to_be_bytes());
                    });
                } else {
                    let pi = self.prescan;
                    let tag = self.stage_block_shifted(pi, frame, shift_001mm);
                    let size = self.blocks.get(&tag).map(|b| b.len() as u32).unwrap_or(0);
                    self.reply(&e, resp(e.ec), 0x16c, |p| {
                        p[0x08..0x0c].copy_from_slice(&job_id.to_be_bytes());
                        Self::put_prescan_area(p, pi, tag, size, frame);
                    });
                }
            }
            ec::FINESCAN_EXECUTION if self.film_jammed => {
                self.reply(&e, resp(e.ec), 0x4c, |p| p[4..8].copy_from_slice(&1u32.to_be_bytes()));
                self.reply(&e, ec::IND_MSG_DISPLAY, 8, |p| { p[0..2].copy_from_slice(&0x3401u16.to_be_bytes()); p[2..4].copy_from_slice(&0x3101u16.to_be_bytes()); p[4..6].copy_from_slice(&0x3401u16.to_be_bytes()); p[6..8].copy_from_slice(&0x13eeu16.to_be_bytes()); });
            }
            ec::FINESCAN_EXECUTION => {
                self.finescan_payloads.push(e.payload.clone());
                let rd = |o: usize| u32::from_be_bytes(e.payload.get(o..o + 4).and_then(|s| s.try_into().ok()).unwrap_or([0; 4]));
                let frame = rd(crate::payload::finescan::FRAME);
                let shift_001mm = crate::payload::finescan::shift_from_payload(&e.payload).unwrap_or(0);
                self.finescan_shifts.push((frame, shift_001mm));
                if !self.mfc_mode && frame > self.carrier_pos { self.order_violations += 1; self.log.push(format!("MOCK order violation: fine {frame} > carrier {}", self.carrier_pos)); }
                self.carrier_pos = frame;
                self.fine_order.push(frame);
                if self.fine_delay_ms > 0 { std::thread::sleep(std::time::Duration::from_millis(self.fine_delay_ms)); }
                let flags = rd(crate::payload::finescan::MODE_FLAGS);
                let mode = [0x400, 0x800, 0x1000, 0x2000].iter().position(|b| flags & b != 0).unwrap_or(1) as u32;
                if self.real_wire_finescan {
                    // Real-hardware 0x7110 (76 B): Area A (Rectify) at +0x10 and Area B (Image) at +0x2c [CODE ScanMain 0x433880]
                    let (cw, ch) = self.real_wire_finescan_ccd
                        .or_else(|| crate::payload::finescan::ccd_dims_from_payload(&e.payload))
                        .unwrap_or((crate::payload::finescan::DEFAULT_CCD_W as usize, crate::payload::finescan::DEFAULT_CCD_H as usize));
                    let shots = crate::payload::finescan::shots_for_mode(mode) as u32;
                    let pi = PackInfo { xsize: cw, ysize: ch, dummy: 0, planes: 4 };
                    let img_frame = if self.mock_xpan_strip {
                        let ccd_y_px_per_mm = 4.0 * crate::payload::finescan::PRESCAN_Y_PX_PER_MM_AT_UNIT_MAG
                            * crate::payload::finescan::DEFAULT_OPT_MAG;
                        let pitch_mm = self.mock_afc_feed_full as f64 / 100.0;
                        let base_mm = self.mock_slot_positions_mm
                            .get(frame.saturating_sub(1) as usize)
                            .copied()
                            .unwrap_or_else(|| frame.saturating_sub(1) as f64 * pitch_mm);
                        let pos_mm = base_mm + shift_001mm as f64 / 100.0;
                        let bias = if self.xpan_half_counter % 2 == 1 { [8.0, -5.0, 4.0] } else { [0.0; 3] };
                        self.xpan_half_counter += 1;
                        Self::synthetic_xpan_view(cw, ch, pos_mm, ccd_y_px_per_mm, self.mock_xpan_frames.max(1), bias)
                    } else {
                        Self::synthetic_negative_shifted(cw, ch, frame, shift_001mm)
                    };
                    let shot_bytes = packed::pack(&img_frame, &pi, true);
                    let per_block_sz = shot_bytes.len() as u32;
                    let rect_tag = self.next_tag; self.next_tag += 1;
                    let img_tag = self.next_tag; self.next_tag += 1;
                    let (rw, rh) = ((cw / 8).max(1), (ch / 4).max(1));
                    let rect_bytes = packed::pack_u16le_rgb(&Self::synthetic_negative_shifted(rw, rh, frame, shift_001mm));
                    let rect_sz = rect_bytes.len() as u32;
                    self.blocks.insert(rect_tag, rect_bytes);
                    for b in 1..=shots {
                        self.multi_blocks.insert((img_tag, b), shot_bytes.clone());
                    }
                    self.reply(&e, resp(e.ec), 0x4c, |p| {
                        p[0x0c..0x10].copy_from_slice(&frame.to_be_bytes());
                        // Area A (+0x10): Rectify
                        p[0x10..0x14].copy_from_slice(&rect_tag.to_be_bytes());
                        p[0x14..0x18].copy_from_slice(&1u32.to_be_bytes());
                        p[0x18..0x1c].copy_from_slice(&rect_sz.to_be_bytes());
                        p[0x1c..0x20].copy_from_slice(&rect_sz.to_be_bytes());
                        // Area B (+0x2c): Image
                        p[0x2c..0x30].copy_from_slice(&img_tag.to_be_bytes());
                        p[0x30..0x34].copy_from_slice(&shots.to_be_bytes());
                        p[0x34..0x38].copy_from_slice(&per_block_sz.to_be_bytes());
                        p[0x38..0x3c].copy_from_slice(&per_block_sz.to_be_bytes());
                    });
                } else {
                    let pi = fine_geom(mode);
                    let tag = self.stage_block_shifted(pi, frame, shift_001mm);
                    self.reply(&e, resp(e.ec), 0x4c, |p| Self::put_geom(p, pi, tag, frame));
                }
            }
            ec::FILMEJECT if self.film_jammed => {
                self.reply(&e, resp(e.ec), 8, |p| p[4..8].copy_from_slice(&1u32.to_be_bytes()));
                self.reply(&e, ec::IND_MSG_DISPLAY, 8, |p| { p[0..2].copy_from_slice(&0x3401u16.to_be_bytes()); p[2..4].copy_from_slice(&0x3101u16.to_be_bytes()); p[4..6].copy_from_slice(&0x3401u16.to_be_bytes()); p[6..8].copy_from_slice(&0x13eeu16.to_be_bytes()); });
            }
            ec::FILMEJECT => {
                self.frame_loaded = false; self.root_fast = false; self.mfc_frame_decided = false; self.gmb_stuck_in_m0_4 = false;
                if self.mfc_mode {
                    self.carrier_block = self.build_mfc_carrier_block(false);
                } else {
                    self.film_ejected = true; // MOCK: the film stays out; the insert prompt does not re-insert it
                    if self.carrier_block.len() >= 7 { self.carrier_block[4] &= !0xc0; self.carrier_block[6] &= 0xf0; }
                    if self.carrier_block.len() >= 9 { self.carrier_block[7] = 0x04; self.carrier_block[8] = 0x02; }
                }
                self.reply(&e, resp(e.ec), 8, |_| {});
                let cb = self.carrier_block.clone();
                self.reply(&e, ec::IND_STATE, 0x44, |p| {
                    p[4..0x20].copy_from_slice(&cb);
                    p[0x38..0x3c].copy_from_slice(&1u32.to_be_bytes());
                });
            }
            ec::SCANNERCORRECT => {
                let mode = u16::from_be_bytes(e.payload.get(4..6).and_then(|s| s.try_into().ok()).unwrap_or([0; 2]));
                self.scanner_correct.push(mode);
                if self.gmb_stuck_in_m0_4 {
                    self.send_edb(Edb::new(
                        ids::oid::GMB_MAIN,
                        e.sid,
                        ec::IND_MSG_DISPLAY,
                        [0x3201u16, 0x3101, 0x3201, 0x3201].iter().flat_map(|x| x.to_be_bytes()).collect(),
                    ));
                    self.reply(&e, resp(e.ec), 8, |p| p[4..8].copy_from_slice(&1u32.to_be_bytes()));
                } else if self.mfc_mode && (mode != 2 || !matches!(self.mfc_mask_raw, 0x00 | 0x0c)) {
                    let mut m = vec![0x32, 0x01, 0x31, 0x01, 0x32, 0x01];
                    m.extend_from_slice(&0x3106u16.to_be_bytes());
                    self.send_edb(Edb::new(ids::oid::GMB_MAIN, e.sid, ec::IND_MSG_DISPLAY, m));
                    self.reply(&e, resp(e.ec), 8, |p| p[4..8].copy_from_slice(&1u32.to_be_bytes()));
                } else if mode == 3 && !self.half_mask_installed {
                    // Simulate sk0/PPC25 detecting that the physical 135H overlap mask is NOT installed [CODE]
                    let mut m = vec![0x33, 0x01, 0x31, 0x01, 0x33, 0x01];
                    m.extend_from_slice(&0x0fb8u16.to_be_bytes());
                    self.send_edb(Edb::new(ids::oid::GMB_MAIN, e.sid, ec::IND_MSG_DISPLAY, m));
                    self.reply(&e, resp(e.ec), 8, |p| p[4..8].copy_from_slice(&1u32.to_be_bytes()));
                } else {
                    self.calib_words = (1, 1);
                    let cb = self.carrier_block.clone();
                    self.reply(&e, ec::IND_STATE, 0x44, |p| {
                        if cb.len() >= 0x1c { p[4..0x20].copy_from_slice(&cb[..0x1c]); }
                        p[0x38..0x3c].copy_from_slice(&1u32.to_be_bytes());
                        p[0x3c..0x40].copy_from_slice(&2u32.to_be_bytes());
                    });
                    self.reply(&e, resp(e.ec), 8, |_| {});
                }
            }
            other if other & 0xc000 == 0 => self.reply(&e, resp(other), 8, |_| {}),
            _ => {}
        }
    }

    fn on_dtm(&mut self, body: &[u8]) {
        let w = dtm::decode(body);
        self.log.push(format!("<- DTM {w:x?}"));
        match w.first().copied() {
            Some(4) if w.len() >= 8 => { // read request: tag at word 4, block(1-based) at word 7, flag at word 9
                if let Some(&fl) = w.get(9) { self.dtm_flags.push(fl); }
                if self.upload_withhold_data && w[4] == 0x0100_0001 { return; }
                let blk = w[7];
                if let Some(b) = self.multi_blocks.get(&(w[4], blk)).cloned() {
                    self.queue(ids::lch_index::DTM_DATA_LOW, b);
                } else if let Some(b) = self.blocks.get(&w[4]).cloned() {
                    self.queue(ids::lch_index::DTM_DATA_LOW, b);
                }
            }
            Some(6) if w.len() >= 7 => { // release: tag at word 4, block(1-based) at word 6
                let blk = w[6];
                if self.multi_blocks.remove(&(w[4], blk)).is_none() {
                    self.blocks.remove(&w[4]);
                }
                self.queue(ids::lch_index::DTM_CTRL, dtm::encode(&[5, w[1], 0, 4, w[4]]));
            }
            _ => {}
        }
    }

    fn on_message(&mut self, h: LchHeader, body: Vec<u8>) {
        match h.lch {
            0 => if let Ok(e) = Edb::decode(&body) { self.handle_edb(e); },
            1 => self.on_dtm(&body),
            _ => self.log.push(format!("<- lch{} {} bytes", h.lch, body.len())),
        }
    }
}

impl Transport for MockScanner {
    fn write(&mut self, pipe: Pipe, data: &[u8], _t: u32) -> Result<usize> {
        match pipe {
            Pipe::MsgOut => {
                let h = LchHeader::decode(data)?;
                match h.kind {
                    LchType::Inline => {
                        self.msg_in.push_back(lch::ack_for(&h, h.len).to_vec());
                        self.on_message(h, data[lch::HEADER_LEN..].to_vec());
                    }
                    LchType::LargeAnnounce => {
                        self.msg_in.push_back(lch::ack_for(&h, h.len).to_vec());
                        self.expect_large = Some(h);
                    }
                    LchType::Ack | LchType::AckShort => {}
                    _ => return Err(Error::BadHeader("mock: unexpected type")),
                }
            }
            Pipe::DataOut => {
                let h = self.expect_large.take().ok_or(Error::BadHeader("data without announce"))?;
                self.on_message(h, data.to_vec());
            }
            _ => return Err(Error::Io("write to IN pipe".into())),
        }
        Ok(data.len())
    }
    fn read(&mut self, pipe: Pipe, max: usize, t: u32) -> Result<Vec<u8>> {
        if pipe == Pipe::MsgIn { self.mock_film_insert(); }
        if pipe == Pipe::MsgIn && self.msg_in.is_empty() { std::thread::sleep(std::time::Duration::from_millis(t.min(5) as u64)); }
        let q = match pipe { Pipe::MsgIn => &mut self.msg_in, Pipe::DataIn => &mut self.data_in, _ => return Err(Error::Io("read from OUT pipe".into())) };
        let mut b = q.pop_front().ok_or(Error::Timeout)?;
        if b.len() > max { let rest = b.split_off(max); q.push_front(rest); }
        Ok(b)
    }
}
