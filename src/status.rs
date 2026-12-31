//! Decoders for the status/log replies seen on the 0.2.2 hardware run (after the application
//! firmware was started): 0x7103 POFFCHK, 0x7104 RUNNINGLOG, 0xb129 IND_MSG_DISPLAY, and the
//! 0x5090 loader info. Every response payload starts with `{u16 src, u16 dst}` [CODE].

fn u16_at(p: &[u8], o: usize) -> Option<u16> { p.get(o..o + 2).map(|s| u16::from_be_bytes([s[0], s[1]])) }
fn u32_at(p: &[u8], o: usize) -> Option<u32> { p.get(o..o + 4).map(|s| u32::from_be_bytes([s[0], s[1], s[2], s[3]])) }

/// Common response prefix: payload +0 src, +2 dst, +4 u32 status. [CODE] fw Gsgb_SendSpRes_*
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RespHead { pub src: u16, pub dst: u16, pub status: u32 }
impl RespHead {
    pub fn decode(p: &[u8]) -> Option<Self> { Some(Self { src: u16_at(p, 0)?, dst: u16_at(p, 2)?, status: u32_at(p, 4)? }) }
}

/// 0x7103 POFFCHK reply, 8 bytes. `status` = (arg != 0) of the sender [CODE fw 0x713b8].
/// The error responder Gsgb_SendErrorRes (called by Gsgb_RcvMesError for a request the current
/// state does not handle) passes 1 and then also sends 0xb129 {.., 0x3201}. Normal state-machine
/// actions pass 0 or an accumulated end-of-power-off status. [CODE]
pub fn poffchk(p: &[u8]) -> Option<String> {
    let h = RespHead::decode(p)?;
    let m = match h.status {
        0 => "status 0 = normal reply".to_string(),
        1 => "status 1 = the request was answered by the firmware's error responder (request not handled in the current scanner state; a 0xb129 message 0x3201 usually follows). Not a power-state value".to_string(),
        n => format!("status {n:#x} = accumulated status (meaning UNKNOWN)"),
    };
    Some(format!("POFFCHK reply {:04x}->{:04x}: {m}", h.src, h.dst))
}

/// 0x7104 RUNNINGLOG reply, 0xb0 = 176 bytes [CODE fw Gsgb_SendSpRes_RUNNINGLOG 0x71434]:
/// +0x00 src, +0x02 dst, +0x04 u32 status (as POFFCHK), +0x08 4 bytes (not written),
/// +0x0c 0x80 bytes carrier log (from CyMain log response, Gsgb_RcvCyRes_LOG),
/// +0x8c 0x24 bytes scan-engine run log (from sk0 RUNLOG response; first 4 bytes unused,
/// then 8 u32 at 0x90..0xb0). Offsets of the two blocks [ESTIMATE from stack layout].
pub fn runninglog(p: &[u8]) -> Option<String> {
    let h = RespHead::decode(p)?;
    let cy = p.get(0x0c..0x8c).unwrap_or(&[]);
    let sk = p.get(0x90..).unwrap_or(&[]);
    let cy_nz = cy.iter().filter(|&&b| b != 0).count();
    let sk_words: Vec<u32> = sk.chunks_exact(4).map(|c| u32::from_be_bytes([c[0], c[1], c[2], c[3]])).collect();
    Some(format!("RUNNINGLOG reply {:04x}->{:04x}: status {} ({}); carrier log 0x80 bytes: {}; scan-engine log: [{}]",
        h.src, h.dst, h.status, if h.status == 1 { "error-responder reply" } else if h.status == 0 { "normal" } else { "UNKNOWN" },
        if cy_nz == 0 { "all zero".to_string() } else { format!("{cy_nz} non-zero bytes") },
        sk_words.iter().map(|w| format!("{w}")).collect::<Vec<_>>().join(", ")))
}

/// Structured classification of SP500 `0xb129` (`IND_MSG_DISPLAY`) / `0xb12a` (`IND_MSG_CLEAR`) codes
/// derived from Fujifilm `ErrorScn.tbl` and firmware disassembly [CODE].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ErrorCategory {
    Info,
    CarrierSyncing,
    CarrierRemoved,
    CarrierCoverOrLock,
    FilmJam,
    MaskMismatch,
    Calibration,
    Memory,
    Protocol,
    Fatal,
}

impl ErrorCategory {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Info => "info",
            Self::CarrierSyncing => "carrier_syncing",
            Self::CarrierRemoved => "carrier_removed",
            Self::CarrierCoverOrLock => "carrier_lock",
            Self::FilmJam => "film_jam",
            Self::MaskMismatch => "mask_mismatch",
            Self::Calibration => "calibration",
            Self::Memory => "memory",
            Self::Protocol => "protocol",
            Self::Fatal => "fatal",
        }
    }
}

/// Decoded `ErrorScn.tbl` entry for a `0xb129` / `0xb12a` message ID.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ErrorInfo {
    pub code: u16,
    pub error_id: &'static str,
    pub category: ErrorCategory,
    pub title: &'static str,
    pub action: &'static str,
    /// True when recovery requires physically removing & reinstalling the film carrier tray.
    pub requires_carrier_reseat: bool,
}

const LED_ACTION: &str = "Do not scan or calibrate. Switch the scanner off, unplug it for a few minutes, and restart. If it returns, have the light source serviced.";

impl ErrorInfo {
    /// True when film is mechanically jammed/stuck or remains in the carrier feeding lane
    /// and requires removing the entire carrier tray to extract the film before continuing.
    pub fn is_film_stuck(&self) -> bool {
        self.requires_carrier_reseat && matches!(self.category, ErrorCategory::FilmJam)
    }
}

/// Look up an SP500 `0xb129` / `0xb12a` message code against the reverse-engineered `ErrorScn.tbl`
/// carrier, jam, mask, calibration, and memory tables [CODE].
pub fn lookup_error(id: u16) -> Option<ErrorInfo> {
    let mk = |error_id, category, title, action, requires_carrier_reseat| ErrorInfo {
        code: id,
        error_id,
        category,
        title,
        action,
        requires_carrier_reseat,
    };
    Some(match id {
        // Mask detection / half-frame overlap mask errors
        0x0fb8 => mk("W-SP-4424", ErrorCategory::MaskMismatch, "Half-frame mask is not installed in the carrier", "Remove the carrier, install the 135 Half-Frame mask, reinstall the carrier, and recalibrate.", true),
        0x0fb9 => mk("W-SP-4425", ErrorCategory::MaskMismatch, "Detecting of the film mask failed", "Remove and reinstall the carrier and mask firmly, then recalibrate.", true),
        0x0fba => mk("W-SP-4426", ErrorCategory::MaskMismatch, "Detecting of the film mask failed", "Remove and reinstall the carrier and mask firmly, then recalibrate.", true),
        0x0fbb => mk("X-SP-4427", ErrorCategory::Fatal, "Carrier status mismatch", "Restart the film scanner and reseat the carrier.", true),
        0x1451 => mk("W-SP-7069", ErrorCategory::MaskMismatch, "Unknown film mask type recognized", "Remove the carrier, reseat the mask, and reinstall the carrier.", true),
        0x1452 => mk("W-SP-7070", ErrorCategory::MaskMismatch, "Film mask is not installed", "Remove the carrier, install the film mask, and reinstall the carrier.", true),
        0x1ba6 => mk("W-SP-4882", ErrorCategory::MaskMismatch, "Wrong combination of film mask and diffusion box", "Check that the 135 diffusion box and 135 mask match.", true),

        // Carrier removal, seating, cover, lock & link errors
        0x1388 => mk("W-SP-7001", ErrorCategory::CarrierRemoved, "Carrier was removed", "Remove any film, swap mask if desired, and firmly reinstall the carrier until it latches.", true),
        0x1392 => mk("W-SP-7002", ErrorCategory::Calibration, "Carrier sensor not calibrated correctly", "Remove the carrier and clean the upper and lower feeding lane glass, then reinstall.", true),
        0x13b4 => mk("E-SP-7014", ErrorCategory::Fatal, "Carrier ROM/program check failed", "Remove and reinstall the carrier, or restart the scanner.", true),
        0x13ba => mk("W-SP-7016", ErrorCategory::FilmJam, "135 film inserted in wrong lane", "Remove the film and insert it into the 135 lane.", false),
        0x13c8 => mk("E-SP-7023", ErrorCategory::CarrierRemoved, "Carrier initialization failed", "Remove the carrier, verify no film is stuck, and reinstall the carrier firmly.", true),
        0x13cc => mk("W-SP-7024", ErrorCategory::CarrierCoverOrLock, "Upper feed section is unlocked", "Remove the carrier, lock the upper feed section firmly, and reinstall the carrier.", true),
        0x145b => mk("W-SP-7071", ErrorCategory::CarrierCoverOrLock, "Sliding stage not inserted / carrier cover open", "Push the MFC sliding stage fully into the gate (or close the carrier cover).", false),
        0x3106 => mk("W-SP-4316", ErrorCategory::MaskMismatch, "Film holder installed in MFC carrier", "Remove the film mask holder (or install the calibration plate) before white calibration.", false),
        0x14b4 => mk("E-SP-7074", ErrorCategory::CarrierRemoved, "Communication error between CTL CB and carrier", "Remove and firmly reinstall the film carrier; the app will auto-sync once seated.", true),
        0x1518 | 0x1519 => mk("E-SP-7088", ErrorCategory::CarrierRemoved, "Mask driving motor home position detection failed", "Remove and firmly reinstall the carrier.", true),
        0x15e0 | 0x15e1 => mk("W-SP-7180", ErrorCategory::Calibration, "Feeding lane sensor calibration failed", "Remove the carrier, clean the feeding lane glass, and reinstall.", true),
        0x15e7 => mk("W-SP-7188", ErrorCategory::CarrierRemoved, "Carrier is not installed correctly", "Remove and firmly reinstall the film carrier until it latches.", true),
        0x15ea..=0x15ec => mk("W-SP-7210", ErrorCategory::Fatal, "Feeding lane position sensor error", "Remove and reinstall the carrier; if persistent, restart scanner.", true),

        // Film jams, feed failures & film-remains errors
        0x13ee..=0x13ff | 0x1402 | 0x1411 | 0x1415 | 0x152c..=0x152f | 0x153a..=0x153b | 0x154f..=0x1568 => mk("W-SP-7040", ErrorCategory::FilmJam, "Film feeding failed (film jammed in carrier)", "Remove the entire film carrier tray, gently extract the jammed film strip, and firmly reinstall the empty carrier.", true),
        0x13ed | 0x1408 | 0x140b..=0x140c | 0x1526..=0x1529 | 0x15e2 | 0x15e4..=0x15e6 => mk("W-SP-7185", ErrorCategory::FilmJam, "Film remains in feeding lane", "Remove the entire film carrier tray, extract any remaining film strip, and firmly reinstall the empty carrier.", true),
        0x14d2 | 0x15f0 => mk("W-SP-7218", ErrorCategory::FilmJam, "Carrier lane shifted to middle position (film stuck)", "Remove the entire film carrier tray, extract the film strip, and firmly reinstall the empty carrier.", true),
        0x152a => mk("W-SP-7106", ErrorCategory::FilmJam, "Film inserted too early", "Remove the film and wait until the scanner is ready before inserting.", false),
        0x151a | 0x1536 => mk("W-SP-7118", ErrorCategory::FilmJam, "Film strip is too long", "Remove the film strip.", false),
        0x151c => mk("W-SP-7118", ErrorCategory::FilmJam, "Too many frames on film strip", "Remove the film strip.", false),
        0x1537 => mk("W-SP-7119", ErrorCategory::FilmJam, "Film strip is too short", "Remove the film strip (minimum 2 frames).", false),
        0x1409 | 0x1538 | 0x1539 => mk("W-SP-7120", ErrorCategory::FilmJam, "Inserting film into carrier failed", "Remove the film, check the leading edge, and reinsert cleanly.", false),
        0x1406..=0x1407 | 0x1540..=0x154a => mk("W-SP-7128", ErrorCategory::FilmJam, "Film perforation rupture detected", "Remove the entire film carrier tray, gently extract the damaged film strip, and firmly reinstall the empty carrier.", true),

        // Carrier data sync progress (non-button prompts cleared on completion)
        0x15ed => mk("I-SP-7213", ErrorCategory::CarrierSyncing, "Downloading calibration data to carrier", "Please wait (~40 s) while the carrier syncs.", false),
        0x15ee => mk("I-SP-7214", ErrorCategory::CarrierSyncing, "Uploading data from carrier", "Please wait while the carrier completes re-identification.", false),

        // LED light source faults
        0x0cf0 => mk("E-SP-4112", ErrorCategory::Fatal, "LED self-diagnosis failed", LED_ACTION, false),
        0x0cf2 => mk("E-SP-4114", ErrorCategory::Fatal, "Scanner light source is in an abnormal state", LED_ACTION, false),
        0x0fc3 => mk("W-SP-4435", ErrorCategory::Fatal, "Infrared LED is disconnected (all channels)", LED_ACTION, false),
        0x0fc4 => mk("W-SP-4436", ErrorCategory::Fatal, "Blue LED is disconnected (all channels)", LED_ACTION, false),
        0x0fc5 => mk("W-SP-4437", ErrorCategory::Fatal, "Green LED is disconnected (all channels)", LED_ACTION, false),
        0x0fc6 => mk("W-SP-4438", ErrorCategory::Fatal, "Red LED is disconnected (all channels)", LED_ACTION, false),
        0x0fcc => mk("E-SP-4444", ErrorCategory::Fatal, "Light source temperature is above the limit", "Switch the scanner off, let it cool, and check that its fans and vents are clear.", false),

        // Center memory / gmb protocol errors
        0x3201 => mk("I-SP-3201", ErrorCategory::Protocol, "Request not handled in current scanner state", "Wait for current operation to finish or re-sync carrier.", false),
        0x3202..=0x3204 => mk("I-SP-3202", ErrorCategory::Info, "Scanner power-off progress", "Powering down scanner.", false),
        0x3205 => mk("I-SP-4396", ErrorCategory::Memory, "Center memory space is insufficient", "Release pending image buffers or restart the roll.", false),
        0x3206 => mk("X-SP-4397", ErrorCategory::Fatal, "Center memory is abnormal", "Restart the film scanner.", false),
        0x3210 => mk("W-SP-3210", ErrorCategory::Protocol, "Carrier/file upload timed out", "Ensure the host stays connected while the carrier syncs.", false),
        _ => return None,
    })
}

/// 0xb129 IND_MSG_DISPLAY / 0xb12a IND_MSG_CLEAR, 8 bytes: +0 source task (0x3201 gmb, 0x3301 sk0,
/// 0x3401 carrier), +2 0x3101, +4 source task again (gmb variant) or a parameter, +6 message id.
/// [CODE] fw Gsgb_SevdSsInd_Error 0x6e858, Gsgb_Message_Disp_Sk/Cy.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MsgDisplay { pub src: u16, pub dst: u16, pub p4: u16, pub msg: u16 }
impl MsgDisplay {
    pub fn decode(p: &[u8]) -> Option<Self> { Some(Self { src: u16_at(p, 0)?, dst: u16_at(p, 2)?, p4: u16_at(p, 4)?, msg: u16_at(p, 6)? }) }
    pub fn info(&self) -> Option<ErrorInfo> { lookup_error(self.msg) }
    pub fn describe(&self) -> String {
        if let Some(info) = self.info() {
            return format!(
                "message display from {:04x} ({}): id {:04x} [{}] - {} ({})",
                self.src, crate::nn::name(self.src), self.msg, info.error_id, info.title, info.action
            );
        }
        format!("message display from {:04x} ({}): id {:04x} - meaning UNKNOWN", self.src, crate::nn::name(self.src), self.msg)
    }
}

/// Split a loader version string "<id><yyyy/mm/dd hh:mm:ss>" (PPC string on the 0.2.2 run:
/// "000000012006/01/20 10:57:02"). Returns (id, date) ; date empty if no date found. [DATA]
pub fn split_version(s: &str) -> (String, String) {
    let b = s.as_bytes();
    let is_date = |i: usize| b.len() >= i + 10 && b[i + 4] == b'/' && b[i + 7] == b'/'
        && b[i..i + 4].iter().all(|c| c.is_ascii_digit());
    for i in 0..b.len() {
        if is_date(i) { return (s[..i].trim().to_string(), s[i..].trim().to_string()); }
    }
    (s.trim().to_string(), String::new())
}

/// One-line decode of a status/log/loader reply, if `ec` is one of them.
pub fn describe_ec(ec: u16, p: &[u8]) -> Option<String> {
    match ec {
        0x7103 => poffchk(p),
        0x7101 => power_reply("PWRON", p),
        0x7102 => power_reply("INITIALIZE", p),
        0x7104 => runninglog(p),
        0x7106 => af_exec_reply(p),
        0x7107 => simple_status_reply("RTSCAN_EXECUTION", p),
        0x7109 => get_rtscan_reply(p),
        0x710a => simple_status_reply("RTSCAN_COMPLETION", p),
        0x710c => prescan_exec_reply(p),
        0x7110 => crate::prescan::FineScanReply::decode(p).map(|r| r.describe()).or_else(|| simple_status_reply("FINESCAN_EXECUTION", p)),
        0x7119 => simple_status_reply("FILMEJECT", p),
        0x711a => simple_status_reply("SCANNERCORRECT", p),
        0x711b => simple_status_reply("FRAME_EXECUTION", p),
        0x711d => frame_decision_reply(p),
        0x7130 => simple_status_reply("WRT_MODE", p),
        0xb129 | 0xb12a => MsgDisplay::decode(p).map(|m| m.describe()),
        0xb105 => ind_state(p),
        0x7493 => cy_version_reply(p),
        0x7440 => cy_afc_feed_reply(p),
        0x3128 => crate::upload::UploadReq::decode(p).map(|r| r.describe()),
        0x7128 => crate::upload::describe_reply(p),
        0x5090 => crate::nn::LoaderInfo::decode(p).map(|li| {
            let f = |v: &str| { let (a, b) = split_version(v); if b.is_empty() { format!("'{a}'") } else { format!("id '{a}', built '{b}'") } };
            format!("loader info: mode={} PPC={} DSP={} H8S={}", li.mode, f(&li.ppc), f(&li.dsp), f(&li.h8s))
        }),
        _ => None,
    }
}

/// Generic 8-byte status reply (`src, dst, u32 status`).
pub fn simple_status_reply(name: &str, p: &[u8]) -> Option<String> {
    let h = RespHead::decode(p)?;
    Some(format!("{name} reply {:04x}->{:04x}: status {} ({})", h.src, h.dst, h.status, if h.status == 0 { "OK" } else { "error" }))
}

/// 0x7106 AF_EXECUTION reply (0x0c = 12 bytes): +4 status, +8 focus value/word [CODE fw 0x6fb84].
pub fn af_exec_reply(p: &[u8]) -> Option<String> {
    let h = RespHead::decode(p)?;
    let w08 = u32_at(p, 8).unwrap_or(0);
    Some(format!("AF_EXECUTION reply {:04x}->{:04x}: status {} ({}), w08={w08:#x} ({w08})",
        h.src, h.dst, h.status, if h.status == 0 { "OK" } else { "error" }))
}

/// 0x7109 GET_RTSCAN reply (0x24 = 36 bytes): +4 status (0=buffer ready, 1=none yet), +8 tag, +0xc nblocks,
/// +0x10 alloc_size, +0x14 actual_size [DATA vmware.log #106, #109..#141].
pub fn get_rtscan_reply(p: &[u8]) -> Option<String> {
    let h = RespHead::decode(p)?;
    if h.status != 0 {
        return Some(format!("GET_RTSCAN reply {:04x}->{:04x}: status {} (no strip ready)", h.src, h.dst, h.status));
    }
    let tag = u32_at(p, 8).unwrap_or(0);
    let nblocks = u32_at(p, 12).unwrap_or(0);
    let alloc = u32_at(p, 16).unwrap_or(0);
    let actual = u32_at(p, 20).unwrap_or(0);
    Some(format!("GET_RTSCAN reply {:04x}->{:04x}: status 0, tag {tag:#010x}, blocks {nblocks}, alloc {alloc} ({alloc:#x}), actual {actual} ({actual:#x})", h.src, h.dst))
}

/// 0x711d FRAME_DECISION reply (0x14 = 20 bytes): +4 status, +8 a, +0xc b, +0x10 pos [DATA vmware.log #149].
pub fn frame_decision_reply(p: &[u8]) -> Option<String> {
    let h = RespHead::decode(p)?;
    let a = u32_at(p, 8).unwrap_or(0);
    let b = u32_at(p, 12).unwrap_or(0);
    let pos = u32_at(p, 16).unwrap_or(0);
    Some(format!("FRAME_DECISION reply {:04x}->{:04x}: status {} ({}), a={a}, b={b}, pos={pos:#x} ({pos})",
        h.src, h.dst, h.status, if h.status == 0 { "OK" } else { "error" }))
}

/// 0x710c PRESCAN_EXECUTION reply (0x14 = 20 bytes): +4 status, +8 strip_len, +0xc w2, +0x10 w3 [DATA vmware.log #182].
pub fn prescan_exec_reply(p: &[u8]) -> Option<String> {
    let h = RespHead::decode(p)?;
    let strip = u32_at(p, 8).unwrap_or(0);
    let w2 = u32_at(p, 12).unwrap_or(0);
    let w3 = u32_at(p, 16).unwrap_or(0);
    Some(format!("PRESCAN_EXECUTION reply {:04x}->{:04x}: status {} ({}), strip_len={strip:#x} ({strip}), w2={w2:#x}, w3={w3:#x}",
        h.src, h.dst, h.status, if h.status == 0 { "OK" } else { "error" }))
}

/// 0x7101 PWRON reply (0x4c = 76 bytes) / 0x7102 INITIALIZE reply (8 bytes): +0 src, +2 dst,
/// +4 u32 status [CODE fw Gsgb_SendSpRes_PWRON 0x71168 / Gsgb_SendSpRes_INITIALIZE 0x7132c].
/// The builder writes (arg != 0), and the state actions pass Gsgb_SpResStatus_Normal, the OR of the
/// end statuses of the carrier / scan-engine / Gs sub-requests. 0 = OK [CODE]; **1 on INITIALIZE =
/// failed** (hardware 0.2.3: the UPLOAD of the ID file was not serviced) [DATA].
/// PWRON only, from the builder's stack layout [CODE]: +8 four bytes copied from the firmware's own
/// copy of the unit ID file (the first 4 bytes of `Luke_U_idfile.bin`; = the unit serial, big-endian),
/// +0x0c u16 `ScanSS_Version` (0 on the 0.2.3 run), then seven 8-byte "%07d" strings at +0x14, +0x1c,
/// +0x24, +0x2c, +0x34, +0x3c, +0x44: sub-system version numbers, all "0000000" on the 0.2.3 run
/// (the sub-systems had not reported yet) [ESTIMATE meaning].
pub fn power_reply(name: &str, p: &[u8]) -> Option<String> {
    let h = RespHead::decode(p)?;
    let m = if h.status == 0 { "status 0 = OK".to_string() }
        else if name == "INITIALIZE" && h.status == 1 { "status 1 = INITIALIZE FAILED (on the 0.2.3 run: the scanner's file UPLOAD 0x3128 had not been answered)".to_string() }
        else { format!("status {:#x} = sub-request reported an error (meaning UNKNOWN)", h.status) };
    let mut s = format!("{name} reply {:04x}->{:04x}: {m}", h.src, h.dst);
    if name == "PWRON" && p.len() >= 0x4c {
        let txt = |o: usize| { let b = &p[o..o + 8]; let e = b.iter().position(|&c| c == 0).unwrap_or(8); String::from_utf8_lossy(&b[..e]).trim().to_string() };
        s += &format!("; unit id bytes (= start of the ID file) {}; ScanSS_Version {:#06x}", crate::capture::hex(&p[8..12]), u16_at(p, 0x0c).unwrap_or(0));
        let vs: Vec<String> = (0..7).map(|i| { let t = txt(0x14 + 8 * i); if t.is_empty() { "(empty)".into() } else { t } }).collect();
        s += &format!("; version numbers [{}]", vs.join(", "));
    }
    Some(s)
}

/// Carrier status block (CyMain 0x3401) [CODE fw Cy_Cmn_CY_EV_STS 0x50e90, Cy_Cmn_BseParSet 0x51988,
/// Cy_Cmn_StsSave 0x4f6ec; gmb copies it into 0xb105 +4 (Gsgb receive of 0xb430, memcpy 0x1c)].
/// Layout (big-endian u16 words): +0x00..+0x10 = the carrier's 16-byte "base parameter" block
/// (`DAT_0031a480`), then +0x10 Cy_Ver, +0x12 Cy_Ver2, +0x14..+0x1a three more version words
/// (`Cy_Cmn_CyVerSet`, from the carrier's 0x7401 answer).
/// - word +4 bits 12..15 = **carrier type**: 1 = 135 auto film carrier (the "AFC" branch of StsSave, feed
///   lengths 135AfcFeed*) [CODE]; 2 = manual carrier with masks ("MFC", Gsgb_Flg_MFC_State) [CODE];
///   0 = none / not identified [CODE: BseParSet clears it while the carrier is not initialised];
///   0xf = power-up placeholder (Cy_Cmn_InitInit writes 0xf040) [CODE]. gmb tests this nibble as
///   `(block+4 as u32) >> 28 == 1` before AFC-only actions (MODE_SET_INF, frame detect) [CODE].
/// - word +4 bits 6..7 = 01: carrier not initialised / link not up (set by BseParSet when CmnFgCyIni == 0
///   and when CmnFgComErr == 1) [CODE].
/// - word +8 bits 4..7 = 3: **serial communication error** between the scan controller and the carrier
///   (BseParSet with CmnFgComErr == 1; set by Cy_Cmn_SipRcvResErr) [CODE].
/// - Cy_Ver == 0: the carrier never answered its version (it is written only from a good 0x7401) [CODE].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct CarrierStatus { pub w: [u16; 8], pub ver: Option<(u16, u16)> }
impl CarrierStatus {
    /// `b` = the block (16 bytes of base parameters, optionally followed by the version words).
    pub fn decode(b: &[u8]) -> Option<Self> {
        if b.len() < 16 { return None; }
        let mut w = [0u16; 8];
        for (i, x) in w.iter_mut().enumerate() { *x = u16::from_be_bytes([b[2 * i], b[2 * i + 1]]); }
        let ver = if b.len() >= 0x14 { Some((u16::from_be_bytes([b[0x10], b[0x11]]), u16::from_be_bytes([b[0x12], b[0x13]]))) } else { None };
        Some(Self { w, ver })
    }
    pub fn all_zero(&self) -> bool { self.w.iter().all(|&x| x == 0) && self.ver.map_or(true, |v| v == (0, 0)) }
    pub fn kind(&self) -> u16 { self.w[2] >> 12 }
    pub fn is_afc(&self) -> bool { self.kind() == 1 }
    pub fn is_mfc(&self) -> bool { self.kind() == 2 }
    pub fn kind_name(&self) -> &'static str {
        match self.kind() { 1 => "135 auto film carrier (AFC)", 2 => "manual carrier with mask (MFC)", 0 => "none / not identified", 0xf => "power-up placeholder", _ => "UNKNOWN type" }
    }
    /// Raw 5-bit MFC-10AR optical mask ID (`w[5] >> 11`) [CODE PPC25 Cy_Cmn_StsView 0x0533A0 + live hardware].
    pub fn mfc_mask_raw(&self) -> u8 {
        if self.is_mfc() { (self.w[5] >> 11) as u8 } else { 0 }
    }
    /// Human-readable MFC-10AR mask/plate name from the 5-bit optical mask sensor.
    pub fn mfc_mask_name(&self) -> &'static str {
        match self.mfc_mask_raw() {
            0x00 => "none (holder removed)",
            0x02 => "135 Half (135H)",
            0x04 => "IX240 (APS)",
            0x08 => "135 Mount (Slides)",
            0x0c => "Calibration Plate",
            0x10 => "135 Full (135F)",
            0x18 => "110 Pocket",
            _ => "Unknown MFC mask",
        }
    }
    /// `NoticeMask2Gmb (0xb38a)` mask ID for the installed MFC-10AR mask [CODE ScanMain 0x45ece0].
    pub fn mfc_gmb_mask_id(&self) -> Option<u16> {
        match self.mfc_mask_raw() {
            0x02 => Some(0x0009),
            0x04 => Some(0x000e),
            0x08 => Some(0x000c),
            0x10 => Some(0x0008),
            0x18 => Some(0x0017),
            _ => None,
        }
    }
    /// Map an installed MFC-10AR film mask to the corresponding host [`ScanMask`] geometry.
    pub fn mfc_scan_mask(&self) -> Option<crate::payload::ScanMask> {
        match self.mfc_mask_raw() {
            0x10 | 0x08 => Some(crate::payload::ScanMask::Full135),
            0x02 => Some(crate::payload::ScanMask::Half135),
            _ => None,
        }
    }
    /// MFC-10AR sliding stage position (`w[5] & 0x0040`): true when pushed into the scan gate.
    pub fn mfc_stage_seated(&self) -> bool {
        self.is_mfc() && (self.w[5] & 0x0040) != 0
    }
    /// MFC mask press/clamp state (`(w[5] >> 4) & 3`): 0 = indeterminate, 1 = released, 2 = pressed.
    pub fn mfc_press_state(&self) -> u8 {
        if self.is_mfc() { ((self.w[5] >> 4) & 3) as u8 } else { 0 }
    }
    /// MFC-10AR white calibration precondition: holder removed (`0x00`) or calibration plate (`0x0C`).
    pub fn mfc_calib_ready(&self) -> bool {
        self.is_mfc() && self.ready() && matches!(self.mfc_mask_raw(), 0x00 | 0x0c)
    }
    /// MFC-10AR scanning precondition: carrier ready, sliding stage seated, and valid film mask installed.
    pub fn mfc_scan_ready(&self) -> bool {
        self.is_mfc() && self.ready() && self.mfc_stage_seated() && self.mfc_gmb_mask_id().is_some()
    }
    pub fn not_initialised(&self) -> bool { self.w[2] & 0x00c0 == 0x0040 }
    pub fn comm_error(&self) -> bool { (self.w[4] >> 4) & 0xf == 3 }
    pub fn version_known(&self) -> bool { self.ver.map_or(false, |v| v != (0, 0)) }
    /// The 0x7493 reply to the carrier power-on is built before the carrier finishes initialising:
    /// every carrier reply runs `Cy_Cmn_BseParSet(.., CmnFgCyIni)`, and while `CmnFgCyIni == 0` it
    /// clears the type nibble and sets the "not initialised" bits 6..7 = 01 [CODE fw 0x51988 lines for
    /// param_3 == 0]. `CmnFgCyIni` is set to 1 only when the carrier initialisation completes
    /// [CODE fw zCyMan_0_m0_7e4s0p 0x5f1c4], which on the 0.2.8 hardware run happened during
    /// INITIALIZE (b105 type 1 at +45.24 s) [DATA]. So a 0x7493 block that shows type 0 + "not
    /// initialised" but no serial-link error means "carrier powered and answered; identification
    /// follows during INITIALIZE", not "no carrier".
    pub fn answered_before_carrier_init(&self) -> bool {
        !self.all_zero() && !self.comm_error() && !self.ready() && self.kind() == 0 && self.not_initialised()
    }
    /// Carrier identified, link up, version read: what the Fujifilm start sequence ends with.
    pub fn ready(&self) -> bool { matches!(self.kind(), 1 | 2) && !self.comm_error() && !self.not_initialised() }
    /// Film status as ScanMain computes it from the carrier block (b105 +4) [CODE ScanMain
    /// FUN_0045e540]: 0 if (block+4 & 0xc000) == 0 ("no film"); else by carrier kind (block+4 & 0xf):
    /// kind 1 -> low nibble of byte block+6 (1 -> 1, 2 -> 2, else 0); kind 2 -> 3; kind 3 -> 4.
    /// Meaning of the non-zero values is not decoded [ESTIMATE: film present / loaded / fed].
    pub fn film_status(&self) -> u16 {
        if self.is_mfc() { return 0; }
        let w = self.w[2];
        if w & 0xc000 == 0 { return 0; }
        match w & 0xf {
            1 => match (self.w[3] >> 8) & 0xf { 1 => 1, 2 => 2, _ => 0 },
            2 => 3,
            3 => 4,
            _ => 0,
        }
    }
    /// The carrier block says film is present (film status != 0).
    pub fn film_present(&self) -> bool { self.film_status() != 0 }
    /// 135 auto carrier: the firmware's own "film loaded" flag, (block+6 & 0xf000) == 0x2000, stored in
    /// Gsgb_KenInf+2 by Gsgb_RcvCyInd_STS [CODE fw 0x70cd0]. Only meaningful for carrier kind 1.
    pub fn afc_film_loaded(&self) -> bool { self.kind() == 1 && self.w[3] & 0xf000 == 0x2000 }
    /// Film in the carrier, by either decode (ScanMain film status or the firmware film-loaded flag).
    pub fn film_in_carrier(&self) -> bool { self.film_present() || self.afc_film_loaded() }
    /// Conservative "film may be in the carrier", used to gate the calibration (SCANNERCORRECT):
    /// ScanMain's "no film" test is (block+4 & 0xc000) == 0 [CODE ScanMain FUN_0045e540], so any of those
    /// bits set counts as film in, whatever the carrier kind nibble says. 0.2.12 hardware block after the
    /// film was loaded: `d000 0100` (bits set, kind nibble 0) [DATA].
    pub fn film_maybe_in_carrier(&self) -> bool {
        if self.is_mfc() { return false; }
        self.w[2] & 0xc000 != 0 || self.afc_film_loaded()
    }
    /// Carrier block +8 high nibble (AFC film-position / film-state nibble). Observed progression in
    /// Fujifilm S2 USB trace (`docs/VMWARE_LOG_TRACE_DECODED.md`) [DATA]:
    /// 0 (empty) -> 1 (entry) -> 3 (inserted) -> 5 (loaded after 0x311b) -> 7 (decided after 0x311d)
    /// -> 6/7 (prescanning) -> 9 (AF/fine) -> b (ejecting) -> 0 (ejected).
    pub fn film_state_nibble(&self) -> u16 { self.w[4] >> 12 }
    /// Carrier block +7 low byte == 0x18 (transitioned 0x14 -> 0x18 on 0x311d FRAME_DECISION) [DATA vmware.log #148].
    pub fn frame_decided(&self) -> bool { self.kind() == 1 && (self.w[3] & 0xff) == 0x18 && self.film_state_nibble() == 7 }
    /// The firmware's prescan refusal test in root state 2 [CODE fw m0_3e9s0p 0x89130 (0x310c) and
    /// m0_3e10s0p 0x892a0 (0x3112); same test in Gsgb_RcvCyRes_DTC_FRM / NXT_PRS / RES_PRS]:
    /// refuse (reply status 1, root -> 1) if (DAT_0034d4e4 >> 28) == 1 and ((DAT_0034d4e8 >> 20) & 0xf) != 1.
    /// DAT_0034d4e4/e8 are u32 at carrier block +4 / +8 (copy of the last carrier status, Gsgb_RcvCyInd_STS).
    /// So: AFC carrier (type nibble 1) and block+9 high nibble != 1. Every block seen on the hardware runs has
    /// block+9 high nibble 1 (`x210`), so this test was false in the 0.2.13 run [DATA].
    pub fn fw_prescan_refusal_condition(&self) -> bool {
        let d4e4 = ((self.w[2] as u32) << 16) | self.w[3] as u32;
        let d4e8 = ((self.w[4] as u32) << 16) | self.w[5] as u32;
        (d4e4 >> 28) == 1 && ((d4e8 >> 20) & 0xf) != 1
    }
    /// Carrier block +9 high nibble: the nibble the firmware prescan-refusal test compares with 1
    /// ((DAT_0034d4e8 >> 20) & 0xf; word +8 bits 4..7) [CODE fw m0_3e9s0p]. 0.2.14 printed the low nibble of
    /// block+8 here by mistake (2 for `5210`, while the real block+9 high nibble is 1).
    pub fn refusal_nibble(&self) -> u16 { (self.w[4] >> 4) & 0xf }
    /// One-line diagnostic of the carrier block for the prescan: gmb root state is added by the caller.
    pub fn prescan_diag(&self) -> String {
        format!("carrier words [{}]; type nibble {}; block+6 high nibble {:x}; block+8 high nibble {:x}; block+9 high nibble {:x}; firmware prescan-refusal condition (AFC and block+9 high nibble != 1) {}",
            self.w.iter().map(|x| format!("{x:04x}")).collect::<Vec<_>>().join(" "), self.kind(),
            self.w[3] >> 12, self.film_state_nibble(), (self.w[4] >> 4) & 0xf,
            if self.fw_prescan_refusal_condition() { "TRUE" } else { "false" })
    }
    pub fn describe(&self) -> String {
        if self.all_zero() { return "all zero (carrier has not reported: CyMain sent no status yet)".into(); }
        let mut v = vec![format!("type {} = {}", self.kind(), self.kind_name())];
        if self.comm_error() { v.push("SERIAL LINK ERROR scan controller <-> carrier (CmnFgComErr)".into()); }
        if self.not_initialised() { v.push("carrier not initialised".into()); }
        if self.is_mfc() {
            v.push(format!(
                "mask {} (raw {:#04x}), stage {}",
                self.mfc_mask_name(),
                self.mfc_mask_raw(),
                if self.mfc_stage_seated() { "seated" } else { "pulled out" }
            ));
        }
        match self.ver { Some(vv) if vv != (0, 0) => v.push(format!("carrier version {:#06x}/{:#06x}", vv.0, vv.1)), Some(_) => v.push("carrier version not read (0)".into()), None => {} }
        v.push(format!("words [{}]", self.w.iter().map(|x| format!("{x:04x}")).collect::<Vec<_>>().join(" ")));
        v.join("; ")
    }
}

/// Message ids that the carrier (CyMain 0x3401) displays/clears through gmb (0xb433 -> 0xb129,
/// 0xb434 -> 0xb12a) [CODE fw Cy_Cmn_ErrMyMesDisplay 0x4ff54 / ErrorScn.tbl].
pub fn carrier_message(id: u16) -> Option<&'static str> {
    lookup_error(id).map(|e| e.title)
}

/// 0x7493 reply to CY_VERSION_TABLE (0x14 = 20 bytes): +0 src (0x3401), +2 0x3101, +4 the carrier base
/// parameter block with its first 4 bytes cleared [CODE fw zCyMan_0_m0_1e5s3p / e10s2p / e12s1p].
pub fn cy_version_reply(p: &[u8]) -> Option<String> {
    let src = u16_at(p, 0)?; let dst = u16_at(p, 2)?;
    let cs = CarrierStatus::decode(p.get(4..0x14)?)?;
    Some(format!("carrier power-on reply {src:04x}->{dst:04x}: {}", cs.describe()))
}

/// 0x7440 reply to CY_AFC_FEED 0x3440 (0x18 = 24 bytes on the 0.2.8 hardware run) [DATA]: +0 src
/// 0x3401, +2 dst 0x3101, +4 the carrier base parameter block as in 0x7493 (status word 0 = OK), +0x14
/// 4 trailing bytes (UNKNOWN, not decoded). Replies are built by the generic carrier response senders
/// `Cy_Cmn_TurnBackResSndScn` / `Cy_Cmn_ThrougtResSndScn`, which copy the base parameters through
/// `BseParSet` [CODE].
pub fn cy_afc_feed_reply(p: &[u8]) -> Option<String> {
    let h = RespHead::decode(p)?;
    let mut t = format!("carrier feed-length reply {:04x}->{:04x}: status {:#x}", h.src, h.dst, h.status);
    if p.len() >= 0x14 {
        if let Some(cs) = CarrierStatus::decode(&p[4..0x14]) { t += &format!("; carrier block {}", cs.describe()); }
        if p.len() > 0x14 { t += &format!("; trailing {} bytes (UNKNOWN)", p.len() - 0x14); }
    }
    Some(t)
}

/// 0xb105 IND_STATE (0x44 = 68 bytes) [CODE fw Gsgb_SendSpInd_STATE 0x714d8]: +0 src, +2 dst 0x3101,
/// +4 0x1c bytes = last carrier status block (see `CarrierStatus`), +0x20 0x18 bytes = last scan-engine
/// (sk0) SKSTS block, +0x38 u32 = gmb root state number (`Gsgb_GetGmbState` = zSGB_Main_0_stateno:
/// 0 before PWRON, 1 after PWRON; stays 1 after INITIALIZE OK on the 0.2.4/0.2.5 runs) [CODE + DATA],
/// +0x3c u32 = scanner-startup word (1 while the sk0 STARTUP 0x3303 runs, 2 when it finished OK with a
/// carrier present, else 0) [CODE Gsgb_ChangeEvent_SgbRootStm], +0x40 u32 mask word (Gsgb_RecvSkRes_MASK) [CODE].
pub fn ind_state(p: &[u8]) -> Option<String> {
    let h = RespHead::decode(p)?;
    if p.len() < 0x44 { return None; }
    let cy_s = CarrierStatus::decode(&p[4..0x20]).map(|c| c.describe()).unwrap_or_default();
    let w16 = |b: &[u8]| b.chunks_exact(2).map(|c| format!("{:04x}", u16::from_be_bytes([c[0], c[1]]))).collect::<Vec<_>>().join(" ");
    let st = u32_at(p, 0x38)?;
    let sn = match st { 0 => "0 = before PWRON", 1 => "1 = after PWRON (stays 1 after INITIALIZE OK on the 0.2.4/0.2.5 runs)", 2 => "2 [meaning UNKNOWN]", n => return Some(format!("state indication {:04x}->{:04x}: gmb state {n} (UNKNOWN); carrier block {cy_s}; sk0 block [{}]", h.src, h.dst, w16(&p[0x20..0x38]))) };
    Some(format!("state indication {:04x}->{:04x}: gmb state {sn}; carrier block {cy_s}; sk0 block [{}]; startup word {:#x}; mask word {:#x}",
        h.src, h.dst, w16(&p[0x20..0x38]), u32_at(p, 0x3c)?, u32_at(p, 0x40)?))
}

#[cfg(test)]
mod carrier_tests {
    use super::*;
    #[test]
    fn carrier_block_decodes() {
        // layout of the 0.2.5 hardware block (link error, type 0, not initialised) — generic, not unit-specific
        let mut b = [0u8; 0x1c];
        b[5] = 0x40; b[9] = 0x30; b[12] = 0xff; b[13] = 0xff; b[15] = 0x0e;
        let c = CarrierStatus::decode(&b).unwrap();
        assert!(c.comm_error() && c.not_initialised() && !c.ready() && c.kind() == 0 && !c.version_known());
        assert!(c.describe().contains("SERIAL LINK ERROR"));
        let mut g = [0u8; 0x1c];
        g[4] = 0x10; g[0x11] = 1;
        let c = CarrierStatus::decode(&g).unwrap();
        assert!(c.ready() && c.kind() == 1 && c.version_known());
        assert!(CarrierStatus::decode(&[0u8; 0x1c]).unwrap().all_zero());
        assert!(carrier_message(0x14b4).is_some());
    }
    #[test]
    fn fw_prescan_refusal_condition_on_hardware_blocks() {
        let mk = |w: [u16; 8]| { let mut b = vec![]; for x in w { b.extend_from_slice(&x.to_be_bytes()); } CarrierStatus::decode(&b).unwrap() };
        // 0.2.13 run: block after the film was inserted, and after 0x311b loaded it [DATA]
        let ins = mk([0, 0, 0x1201, 0x1014, 0x3210, 0, 0xffff, 0x000e]);
        let loaded = mk([0, 0, 0x1201, 0x1014, 0x5210, 0, 0xffff, 0x000e]);
        assert!(!ins.fw_prescan_refusal_condition());
        assert!(!loaded.fw_prescan_refusal_condition());
        assert_eq!(ins.film_state_nibble(), 3);
        assert_eq!(loaded.film_state_nibble(), 5);
        // 0.2.15: the DIAG line prints the real block+9 high nibble (1 for `x210`), not the low nibble of block+8
        assert_eq!(loaded.refusal_nibble(), 1);
        assert!(loaded.prescan_diag().contains("block+9 high nibble 1"), "{}", loaded.prescan_diag());
        // AFC with block+9 high nibble 0: the firmware refuses the prescan [CODE fw m0_3e9s0p]
        let refused = mk([0, 0, 0x1201, 0x1014, 0x5200, 0, 0xffff, 0x000e]);
        assert!(refused.fw_prescan_refusal_condition());
        assert_eq!(refused.refusal_nibble(), 0);
        // not an AFC (type nibble 2): the test does not apply
        let mfc = mk([0, 0, 0x2201, 0x1014, 0x5200, 0, 0xffff, 0x000e]);
        assert!(!mfc.fw_prescan_refusal_condition());
        assert!(loaded.prescan_diag().contains("block+8 high nibble 5"));
    }
    #[test]
    fn mfc_10ar_status_decoding() {
        let mk = |w: [u16; 8]| {
            let mut b = vec![];
            for x in w { b.extend_from_slice(&x.to_be_bytes()); }
            CarrierStatus::decode(&b).unwrap()
        };
        let uninit = mk([0, 0, 0x2241, 0, 0, 0x0050, 0xffff, 0x000e]);
        assert!(uninit.is_mfc() && !uninit.is_afc() && uninit.not_initialised() && !uninit.ready());
        assert_eq!(uninit.mfc_mask_raw(), 0x00);
        assert!(uninit.mfc_stage_seated());
        assert_eq!(uninit.mfc_press_state(), 1);
        assert!(!uninit.mfc_calib_ready());
        assert!(!uninit.mfc_scan_ready());

        let f135 = mk([0, 0, 0x2201, 0, 0, 0x8050, 0xffff, 0x000e]);
        assert!(f135.is_mfc() && f135.ready());
        assert_eq!(f135.mfc_mask_raw(), 0x10);
        assert_eq!(f135.mfc_gmb_mask_id(), Some(0x0008));
        assert_eq!(f135.mfc_scan_mask(), Some(crate::payload::ScanMask::Full135));
        assert!(f135.mfc_stage_seated());
        assert!(f135.mfc_scan_ready());
        assert!(!f135.mfc_calib_ready());
        assert!(!f135.film_maybe_in_carrier());
        assert_eq!(f135.film_status(), 0);
        assert!(f135.describe().contains("135 Full (135F)"));
        assert!(f135.describe().contains("stage seated"));

        let mount = mk([0, 0, 0x2201, 0, 0, 0x4050, 0xffff, 0x000e]);
        assert_eq!(mount.mfc_mask_raw(), 0x08);
        assert_eq!(mount.mfc_gmb_mask_id(), Some(0x000c));
        assert_eq!(mount.mfc_scan_mask(), Some(crate::payload::ScanMask::Full135));
        assert!(mount.mfc_scan_ready());

        let half = mk([0, 0, 0x2201, 0, 0, 0x1050, 0xffff, 0x000e]);
        assert_eq!(half.mfc_mask_raw(), 0x02);
        assert_eq!(half.mfc_gmb_mask_id(), Some(0x0009));
        assert_eq!(half.mfc_scan_mask(), Some(crate::payload::ScanMask::Half135));
        assert!(half.mfc_scan_ready());

        let cal_plate = mk([0, 0, 0x2201, 0, 0, 0x6040, 0xffff, 0x000e]);
        assert_eq!(cal_plate.mfc_mask_raw(), 0x0c);
        assert!(cal_plate.mfc_calib_ready());
        assert!(!cal_plate.mfc_scan_ready());

        let no_holder = mk([0, 0, 0x2201, 0, 0, 0x0050, 0xffff, 0x000e]);
        assert_eq!(no_holder.mfc_mask_raw(), 0x00);
        assert!(no_holder.mfc_calib_ready());
        assert!(!no_holder.mfc_scan_ready());

        let pulled_out = mk([0, 0, 0x2201, 0, 0, 0x8010, 0xffff, 0x000e]);
        assert!(!pulled_out.mfc_stage_seated());
        assert!(!pulled_out.mfc_scan_ready());
        assert!(pulled_out.describe().contains("stage pulled out"));
        assert!(lookup_error(0x3106).is_some());
    }
}

/// Scanner calibration ("white adjustment") request level, as ScanMain derives it from the sk0 status
/// block inside 0xb105 IND_STATE [CODE ScanMain FUN_0044b3d0]: with A = u16 at 0xb105 +0x2c and
/// C = u16 at +0x28: level 2 if A == 2 or C == 2; level 1 if A == 1 and C == 1; else 0.
/// When the level changes to 2, ScanMain reports message 0x310c and posts the calibration notice 0xf7f;
/// `CScnEvsCalibrate` then sends SCANNERCORRECT 0x311a (if the level is not 2) [CODE FUN_00442190].
/// The sk0 block is built by sk0 `sk0_f_main_send_imgsts_cmd` 0x9e18c as indication 0xb301, which gmb
/// copies into 0xb105 +0x20 [CODE Gsgb_RcvSkInd_SKSTS 0x70fc4]. +0x26 (warm-up / LED state 3 -> 2 -> 0
/// on the hardware runs) is not part of the level [DATA + CODE].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CalibrationStatus { pub a_2c: u16, pub w_2a: u16, pub c_28: u16, pub w_26: u16 }
impl CalibrationStatus {
    pub fn from_ind_state(p: &[u8]) -> Option<Self> {
        if p.len() < 0x44 { return None; }
        Some(Self { a_2c: u16_at(p, 0x2c)?, w_2a: u16_at(p, 0x2a)?, c_28: u16_at(p, 0x28)?, w_26: u16_at(p, 0x26)? })
    }
    pub fn level(&self) -> u16 {
        if self.a_2c == 2 || self.c_28 == 2 { 2 } else if self.a_2c == 1 && self.c_28 == 1 { 1 } else { 0 }
    }
    /// Level 2 = the scanner reports that a calibration is required (ScanMain message 0x310c).
    pub fn requested(&self) -> bool { self.level() == 2 }
    pub fn describe(&self) -> String {
        format!("scanner calibration level {} (+0x2c = {}, +0x28 = {}, +0x2a = {}, +0x26 = {}){}", self.level(), self.a_2c, self.c_28, self.w_2a, self.w_26,
            if self.requested() { ": CALIBRATION REQUESTED by the scanner" } else { "" })
    }
}

#[cfg(test)]
mod calibration_tests {
    use super::*;
    #[test]
    fn calibration_level_from_b105() {
        let mut p = vec![0u8; 0x44];
        // 0.2.12 hardware run at 100.6 s: sk0 block 3301 3201 0001 0000 0001 0000 0001 0001 ... [DATA]
        p[0x20..0x30].copy_from_slice(&[0x33, 0x01, 0x32, 0x01, 0, 1, 0, 0, 0, 1, 0, 0, 0, 1, 0, 1]);
        let c = CalibrationStatus::from_ind_state(&p).unwrap();
        assert_eq!((c.a_2c, c.c_28, c.level()), (1, 1, 1));
        assert!(!c.requested());
        p[0x28] = 0; p[0x29] = 2;
        assert!(CalibrationStatus::from_ind_state(&p).unwrap().requested());
        p[0x28] = 0; p[0x29] = 0; p[0x2c] = 0; p[0x2d] = 2;
        assert_eq!(CalibrationStatus::from_ind_state(&p).unwrap().level(), 2);
        assert!(CalibrationStatus::from_ind_state(&p[..0x30]).is_none());
    }
}
