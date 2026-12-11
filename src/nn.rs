//! nn-system addressing: node/object ids, routing semantics, send errors and the loader-mode
//! check. Derived from the PPC firmware (nnRoute_*, edb_send, edb_notifySendError, the nn config
//! tables) and nnSystem_PC.exe (PC object table). See docs/PROTOCOL.md §3.2-3.4.
use crate::ids::oid;

/// Router object on every nn node: sid of 0x9020/0x9021 messages. [CODE] fw nnStdConfig {0x0001 sytimm,
/// 0x0002 router}; router sends sedb(self, gw, 0x9020/0x9021, ...) (fw 0xc2418 / 0xc2724).
pub const ROUTER: u16 = 0x0002;
/// System timer object (local on each node). [CODE] fw nnStdConfig.
pub const SYTIMM: u16 = 0x0001;

/// PC-node objects of the legacy nnSystem_PC.exe. [CODE] object table at 0x40c160..0x40c21c.
pub mod pc {
    pub const ADAM12: u16 = 0x1012;
    pub const EVE: u16 = 0x1013;
    pub const PINGSERV: u16 = 0x1014;
    pub const TRCSERV: u16 = 0x1020;
    /// PC RTC server: the scanner's rtcsrv is configured `-master=0x1021` and keeps resolving it. [CODE]
    pub const RTCSRV: u16 = 0x1021;
    pub const SCANSDLT: u16 = 0x1033;
    /// IPC gateway: ScanMain (0x3101) talks to the nn router through it. [CODE]
    pub const IPCGWAY: u16 = 0x1051;
    pub const USBGWAY: u16 = 0x1053;
}

/// Objects the scanner announces when its *application* firmware is running (fw nnApConfig of the
/// PPC25.cbf image). [CODE] fw table 0x166db0.
pub const APP_OBJECTS: [u16; 8] = [oid::GMB_MAIN, oid::GMB_IMCR, oid::SK0_MAIN, oid::SK0_GIA, oid::SK0_LOG, oid::SK0_BRG, oid::CY_MAIN, oid::RSC_CY];

/// Exact announcement seen on the first hardware run (sp500-probe 0.2.0): scanner 0x9021,
/// sid 0x0002 -> did 0x3053. [DATA] hardware log. gmb_main 0x3201 and the scan engine are absent.
pub const SEEN_LOADER_ANNOUNCE: [u16; 11] = [0x3020, 0x3021, 0x3305, 0x3032, 0x3012, 0x3013, 0x3014, 0x3031, 0x3030, 0x3040, 0x3c01];

pub fn name(o: u16) -> &'static str {
    match o {
        SYTIMM => "sytimm", ROUTER => "router",
        pc::ADAM12 => "PC adam12", pc::EVE => "PC eve", pc::PINGSERV => "PC pingserv", pc::TRCSERV => "PC trcserv",
        pc::RTCSRV => "PC rtcsrv (RTC master)", pc::SCANSDLT => "PC scansdlt (fw loader)", pc::IPCGWAY => "PC ipcgway", pc::USBGWAY => "PC usbgway",
        oid::PC_SCANMAIN => "PC ScanMain", oid::PC_SCANMAIN_MNT => "PC ScanMain maintenance",
        oid::GMB_MAIN => "gmb_main", oid::GMB_IMCR => "GMB_IMCR", oid::GMB_GTLM => "GMB_GTLM",
        oid::SK0_MAIN => "sk0_main", oid::SK0_GIA => "sk0_gia", oid::SK0_LOG => "sk0_log", oid::SK0_BRG => "sk0_brg",
        oid::RSC_SATU => "Rsc_Satu", oid::CY_MAIN => "CyMain", oid::RSC_CY => "Rsc_Cy",
        oid::LOADER_LOAD => "loader_load", oid::LOADER_BOOT => "loader_boot", oid::CXX_LOAD => "Cxx_load",
        oid::USB_GWAY => "UsbGway", oid::ADAM12 => "adam12", oid::EVE => "eve", oid::PINGSERV => "pingserv",
        oid::TRCSERV => "trcserv", oid::RTCSRV => "rtcsrv", oid::TESTTSK => "TestTsk",
        0x3800 => "Ez2Pc2App object? role UNKNOWN",
        _ => "?",
    }
}

/// 0-terminated BE u16 list (payload of 0x1020/0x1021/0x9020/0x9021). [CODE]
pub fn u16_list(p: &[u8]) -> Vec<u16> {
    p.chunks_exact(2).map(|c| u16::from_be_bytes([c[0], c[1]])).take_while(|&x| x != 0).collect()
}
pub fn encode_list(oids: &[u16]) -> Vec<u8> {
    let mut v = Vec::with_capacity(oids.len() * 2 + 2);
    for o in oids.iter().chain(std::iter::once(&0u16)) { v.extend_from_slice(&o.to_be_bytes()); }
    v
}

/// Router behaviour for an EDB to an unknown destination [CODE fw FUN_000c2724 / FUN_000c28c8]:
/// send 0x9020 {did,0} to every gateway, arm a 1000 ms timer with a retry count of 3, resend on
/// each expiry, and after the last expiry report 0x8020 {0x0002, ec, 1} to the sender.
pub const RESOLVE_RETRY_MS: u32 = 1000;
pub const RESOLVE_RETRIES: u32 = 3;

/// Decoded 0x8020 NN_SEND_ERROR. Header: sid = the undeliverable message's did, did = its sid.
/// Payload: u16 reporter oid, u16 original ec, u16 reason. [CODE] fw edb_notifySendError 0xc18bc.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SendError { pub unreachable: u16, pub sender: u16, pub reporter: u16, pub ec: u16, pub reason: u16 }
impl SendError {
    pub fn decode(sid: u16, did: u16, p: &[u8]) -> Option<Self> {
        if p.len() < 6 { return None; }
        let r = |i: usize| u16::from_be_bytes([p[i], p[i + 1]]);
        Some(Self { unreachable: sid, sender: did, reporter: r(0), ec: r(2), reason: r(4) })
    }
    pub fn reason_text(&self) -> &'static str {
        match self.reason { 1 => "no route: destination object is not on the scanner and nobody answered the route resolve (4 x 1 s)", _ => "UNKNOWN reason" }
    }
    pub fn describe(&self) -> String {
        format!("NN_SEND_ERROR: {} (ec {:#06x}) from {:#06x} to {:#06x} ({}) was not delivered; reported by {:#06x} ({}); reason {} = {}",
            crate::ec::name(self.ec), self.ec, self.sender, self.unreachable, name(self.unreachable), self.reporter, name(self.reporter), self.reason, self.reason_text())
    }
}

/// Which firmware stage the scanner is in, from its route announcement.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stage {
    /// gmb_main 0x3201 announced: application firmware running, scan requests can be sent.
    Application,
    /// loader objects (0x3030/0x3031) present, gmb_main absent: the scanner waits for the host to
    /// start the application (loader_boot is configured `-w0` = no auto-start). [CODE+DATA]
    Loader,
    /// Nothing announced yet.
    Unknown,
}
pub fn stage(remote: &[u16]) -> Stage {
    if remote.contains(&oid::GMB_MAIN) { Stage::Application }
    else if remote.contains(&oid::LOADER_BOOT) || remote.contains(&oid::LOADER_LOAD) { Stage::Loader }
    else { Stage::Unknown }
}

/// Combined evidence about the scanner's firmware stage. The scanner announces its objects only once,
/// on the first host connection after power-on/plug-in [DATA 0.2.1 runs: lch seq continued at 52, no
/// announcement], so later sessions must learn the stage actively (route resolves, 0x1090).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct StageEvidence {
    /// Objects the scanner said it has (0x9021 notify, spontaneous or as answer to our resolve).
    pub remote_oids: Vec<u16>,
    /// Result of the read-only loader query 0x1090 -> 0x3030.
    pub loader_query: LoaderQuery,
}
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum LoaderQuery { #[default] NotTried, Replied, NoRoute, NoAnswer }

impl StageEvidence {
    fn has(&self, o: u16) -> bool { self.remote_oids.contains(&o) }
    pub fn stage(&self) -> Stage {
        if self.has(oid::GMB_MAIN) { return Stage::Application; }
        if self.has(oid::LOADER_LOAD) || self.has(oid::LOADER_BOOT) || self.loader_query == LoaderQuery::Replied { return Stage::Loader; }
        Stage::Unknown
    }
    pub fn explain(&self) -> String {
        let objs = if self.remote_oids.is_empty() { "none".to_string() } else { self.remote_oids.iter().map(|o| format!("{o:04x}({})", name(*o))).collect::<Vec<_>>().join(", ") };
        let lq = match self.loader_query {
            LoaderQuery::NotTried => "not sent", LoaderQuery::Replied => "0x5090 reply: loader_load 0x3030 is running",
            LoaderQuery::NoRoute => "0x8020 no-route: loader_load 0x3030 is not running", LoaderQuery::NoAnswer => "no reply within the timeout",
        };
        let concl = match self.stage() {
            Stage::Application => "APPLICATION firmware running (gmb_main 0x3201 reachable)",
            Stage::Loader => "LOADER stage: loader running, gmb_main 0x3201 not running.\n  The legacy software starts the application with 0x1077 -> loader_boot 0x3031 (loader_boot is\n  configured '-w0' = wait for the host). Run `sp500-probe probe --start-app` to do the same.",
            Stage::Unknown => "UNKNOWN: the scanner neither announced objects nor answered the loader query",
        };
        format!("scanner objects learned: {objs}\nloader query 0x1090: {lq}\nstage: {concl}")
    }
}

/// Printed when no announcement was seen: [DATA] 0.2.1 hardware runs.
pub const ANNOUNCE_ONCE_NOTE: &str = "note: the scanner announces its objects only once, on the first host connection after it is powered on or plugged in; later sessions see nothing unsolicited (its lch sequence number keeps counting). Power-cycle the scanner for a clean slate.This version therefore asks actively (0x9020 {ffff} / {3030} / {3201}) and uses the read-only loader query 0x1090.";

/// Reply to LOADER 0x1090 (sent 0x3101 -> loader_load 0x3030, len 0) = 0x5090, 100 bytes:
/// u32 mode, char[32] PPC version (flash 0xFFC00000), char[32] DSP version (0xFFD70000),
/// char[32] H8S version (via Rsc_Satu 0x3305 ec 0x33e8). [CODE] fw FUN_00032d8c case 0x1090.
/// ScanMain: versions equal and mode == 0 -> send 0x1077 to loader_boot (start the application);
/// mode != 0 -> PWRON directly. [CODE] ScanMain FUN_0043f030. Meaning "0 = loader stage" [ESTIMATE].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LoaderInfo { pub mode: u32, pub ppc: String, pub dsp: String, pub h8s: String }
impl LoaderInfo {
    pub fn decode(p: &[u8]) -> Option<Self> {
        if p.len() < 4 { return None; }
        let s = |o: usize| p.get(o..(o + 32).min(p.len())).map(|b| { let e = b.iter().position(|&c| c == 0).unwrap_or(b.len()); String::from_utf8_lossy(&b[..e]).trim().to_string() }).unwrap_or_default();
        Some(Self { mode: u32::from_be_bytes([p[0], p[1], p[2], p[3]]), ppc: s(4), dsp: s(36), h8s: s(68) })
    }
    pub fn encode(&self) -> Vec<u8> {
        let mut v = self.mode.to_be_bytes().to_vec();
        for s in [&self.ppc, &self.dsp, &self.h8s] { let mut b = s.as_bytes().to_vec(); b.resize(32, 0); v.extend_from_slice(&b); }
        v
    }
}

/// Human description of a routing/infrastructure EDB for logs (None if not routing).
pub fn describe_edb(sid: u16, did: u16, ec_: u16, p: &[u8]) -> Option<String> {
    let base = if ec_ & 0xc000 == 0x8000 { ec_ & 0x3fff } else { ec_ };
    let names = |l: &[u16]| l.iter().map(|o| format!("{o:04x}({})", name(*o))).collect::<Vec<_>>().join(", ");
    match (ec_, base) {
        (0x8020, _) => SendError::decode(sid, did, p).map(|e| e.describe()),
        (_, 0x1021) => Some(format!("NOTIFY_ROUTE from {sid:04x}({}) to {did:04x}({}): reachable here: [{}]", name(sid), name(did), names(&u16_list(p)))),
        (_, 0x1020) => Some(format!("RESOLVE_ROUTE from {sid:04x}({}) to {did:04x}({}): who has [{}]?", name(sid), name(did), names(&u16_list(p)))),
        _ => None,
    }
}
