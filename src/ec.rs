//! Event codes (ec). Names come from fw symbol names (Gsgb_RcvSpReq_*, Gsgb_SendSpRes_*, zSGB_* state
//! classifiers) and ScanMain log strings. Lengths are EDB payload lengths.
//! `req_len`/`resp_len`: [CODE] ScanMain FUN_0040a630 call sites / fw Gsgb_SendSpRes_* sedb lengths;
//! `None` = not determined.

#[derive(Debug, Clone, Copy)]
pub struct EcInfo { pub ec: u16, pub name: &'static str, pub req_len: Option<u16>, pub resp_len: Option<u16> }

macro_rules! ecs { ($($id:ident = $v:expr, $n:expr, $q:expr, $r:expr;)*) => {
    $(pub const $id: u16 = $v;)*
    pub static TABLE: &[EcInfo] = &[$(EcInfo { ec: $v, name: $n, req_len: $q, resp_len: $r },)*];
}}

ecs! {
    // ---- PC (0x3101) -> gmb_main (0x3201) requests. Response ec = req | 0x4000. ----
    PWRON = 0x3101, "PWRON", Some(4), Some(0x4c);
    INITIALIZE = 0x3102, "INITIALIZE", Some(0x24), Some(8);
    POFFCHK = 0x3103, "POFFCHK", Some(4), Some(8);
    RUNNINGLOG = 0x3104, "RUNNINGLOG", Some(4), Some(0xb0);
    AF_EXECUTION = 0x3106, "AF_EXECUTION", Some(0x1c), Some(0xc);
    RTSCAN_EXECUTION = 0x3107, "RTSCAN_EXECUTION", Some(0x28), Some(8);
    RTSCAN_DENSCHG = 0x3108, "RTSCAN_DENSCHG", Some(0xc), None;
    GET_RTSCAN = 0x3109, "GET_RTSCAN", Some(4), Some(0x24);
    RTSCAN_COMPLETION = 0x310a, "RTSCAN_COMPLETION", Some(4), Some(8);
    MAG_MOVE = 0x310b, "MAG_MOVE", Some(8), None;
    PRESCAN_EXECUTION = 0x310c, "PRESCAN_EXECUTION", Some(0x40), Some(0x14);
    PRESCAN_CANCEL = 0x310d, "PRESCAN_CANCEL", Some(4), None;
    REPRESCAN_EXECUTION = 0x310f, "REPRESCAN_EXECUTION", Some(0x38), Some(0x16c);
    FINESCAN_EXECUTION = 0x3110, "FINESCAN_EXECUTION", Some(100), Some(0x4c);
    FINESCAN_CANCEL = 0x3111, "FINESCAN_CANCEL", Some(0x10), Some(0x14);
    FIRST_PRESCAN_EXECUTION = 0x3112, "FIRST_PRESCAN_EXECUTION", Some(0xd4), Some(0x14);
    FIRST_PRESCAN_CANCEL = 0x3113, "FIRST_PRESCAN_CANCEL", Some(4), None;
    FIRST_REPRESCAN_EXECUTION = 0x3116, "FIRST_REPRESCAN_EXECUTION", Some(0x80), Some(0x1a4);
    FIRST_PRESCAN_COMPLETION = 0x3117, "FIRST_PRESCAN_COMPLETION", Some(0x10), Some(0x24);
    FIRST_FINESCAN_CANCEL = 0x3118, "FIRST_FINESCAN_CANCEL", Some(4), None;
    FILMEJECT = 0x3119, "FILMEJECT", Some(4), Some(8);
    SCANNERCORRECT = 0x311a, "SCANNERCORRECT", Some(8), Some(8);
    FRAME_EXECUTION = 0x311b, "FRAME_EXECUTION", Some(4), Some(0x1c);
    FRAME_CANCEL = 0x311c, "FRAME_CANCEL", Some(4), None;
    FRAME_DECISION = 0x311d, "FRAME_DECISION", Some(4), Some(0x14);
    FRAME_MAGNET = 0x3120, "FRAME_MAGNET(MAGNET_INFO)", Some(0xc), Some(0x120);
    MEMORY_REF = 0x3121, "MEMORY_REF", Some(4), Some(0x10);
    REQ_3122 = 0x3122, "UNNAMED_3122", Some(0x28), None;
    REQ_3126 = 0x3126, "UNNAMED_3126", Some(0x24), None;
    CHANGE_MODE = 0x312b, "CHANGE_MODE", Some(8), None;
    WRT_MODE = 0x3130, "WRT_MODE", Some(0x10), Some(8);
    REPRESCAN_CANCEL = 0x3134, "REPRESCAN_CANCEL", Some(0xc), Some(0x10);
    FIRST_REPRESCAN_CANCEL = 0x3135, "FIRST_REPRESCAN_CANCEL", Some(0xc), Some(0x10);
    // ---- PC -> carrier CyMain 0x3401, sent like ScanMain: nn did 0x3201 (gmb_main), payload oids
    //      {0x3101, 0x3401}; gmb_main passes requests whose payload dst is not itself through [CODE
    //      ScanMain FUN_0043fa20 / FUN_0043fbd0; fw Gsgb_ChangeEvent_SgbRootStm pass-through count]. ----
    CY_FLM_PRS = 0x340b, "CY_FLM_PRS(mask press/release)", Some(8), Some(8);
    CY_VERSION_TABLE = 0x3493, "CY_VERSION_TABLE(carrier power-on)", Some(0x54), Some(0x14);
    CY_AFC_FEED = 0x3440, "CY_AFC_FEED(135 feed lengths)", Some(0xc), Some(0x18);
    CY_FILM_ADJUST = 0xb440, "CY_FILM_ADJUST(carrier manual film shift)", Some(8), None;
    // ---- PC -> gmb_main / sk0 pass-through indications observed in Fujifilm S2 captures [DATA] ----
    SK_STOP_IND = 0xb389, "SK_B389(sk0 stop)", Some(4), None;
    SK_START_IND = 0xb38a, "SK_B38A(sk0 start)", Some(8), None;
    // ---- maintenance object (0x3102) ----
    MNT_312C = 0x312c, "MNT_312C", None, None;
    MNT_312E = 0x312e, "MNT_312E", None, None;
    MNT_312F = 0x312f, "MNT_312F", None, None;
    MNT_SINGLESCAN = 0x3131, "MNT_SINGLESCAN", None, None;
    MNT_PRESCAN = 0x3132, "MNT_PRESCAN", Some(0x44), None;
    MNT_FINESCAN = 0x3133, "MNT_FINESCAN", None, None;
    MNT_SN = 0x3137, "MNT_SN", None, None;
    // ---- scanner -> PC indications ----
    IND_STATE = 0xb105, "IND_STATE", Some(0x44), None;
    IND_PRESCAN_COMPLETION = 0xb10e, "IND_PRESCAN_COMPLETION", Some(0x188), None;
    IND_FIRST_BASEDENSITY = 0xb114, "IND_FIRST_BASEDENSITY", Some(0x2c), None;
    IND_FIRST_PRESCAN_COMPLETION = 0xb115, "IND_FIRST_PRESCAN_COMPLETION", Some(0x1b4), None;
    IND_FILM_135 = 0xb11e, "IND_FILM_135", Some(8), None;
    IND_FILM_240 = 0xb11f, "IND_FILM_240", Some(0x18), None;
    IND_MSG_DISPLAY = 0xb129, "IND_MSG_DISPLAY", Some(8), None;
    IND_MSG_CLEAR = 0xb12a, "IND_MSG_CLEAR", Some(8), None;
    IND_PWRON_EXTRA = 0xb2ff, "IND_PWRON_B2FF", None, None;
    // carrier -> gmb_main (firmware-internal; gmb turns them into 0xb105 / 0xb129 / 0xb12a) [CODE]
    CY_EV_STS = 0xb430, "CY_EV_STS(internal)", Some(0x20), None;
    CY_MSG_DISPLAY = 0xb433, "CY_MSG_DISPLAY(internal)", Some(0x20), None;
    CY_MSG_CLEAR = 0xb434, "CY_MSG_CLEAR(internal)", Some(0x24), None;
    CY_LED = 0xb438, "CY_LED(internal)", Some(8), None;
    // ---- scanner -> PC requests ----
    SREQ_3124 = 0x3124, "SREQ_3124", Some(4), None;
    SREQ_3125 = 0x3125, "SREQ_3125", Some(0x34), None;
    UPLOAD = 0x3128, "UPLOAD", Some(0x3c), None;
    // ---- nn system / gateway ----
    NN_START = 0x0001, "NN_START", None, None;
    NN_TERM = 0x0002, "NN_TERM", None, None;
    NN_RESOLVE_ROUTE = 0x1020, "NN_RESOLVE_ROUTE", None, None;
    NN_NOTIFY_ROUTE = 0x1021, "NN_NOTIFY_ROUTE", None, None;
    NN_1022 = 0x1022, "NN_1022", None, None;
    RTC_GET_TIME = 0x1120, "RTC_GET_TIME", Some(0), Some(0xc);
    RTC_SYNC = 0x1126, "RTC_SYNC", Some(8), Some(0x14);
    NN_RESOLVE_ROUTE_IND = 0x9020, "NN_RESOLVE_ROUTE(ind)", None, None;
    NN_NOTIFY_ROUTE_IND = 0x9021, "NN_NOTIFY_ROUTE(ind)", None, None;
    NN_FWD_EDB = 0x9022, "NN_FWD_EDB(local)", None, None;
    LOADER_1090 = 0x1090, "LOADER_1090", Some(0), None;
    LOADER_1077 = 0x1077, "LOADER_1077", Some(0), None;
    USBGW_ENTRY = 0x3061, "USBGW_ENTRY", Some(0xc), None;
    USBGW_STATE = 0xb062, "USBGW_STATE_IND", None, None;
    GW_OPEN = 0x8001, "GW_OPEN(internal)", None, None;
    GW_CLOSE = 0x8002, "GW_CLOSE(internal)", None, None;
    GW_FWD_9020 = 0x9020, "GW_FORWARD_ROUTE", None, None;
    GW_FWD_9021 = 0x9021, "GW_FORWARD_ROUTE2", None, None;
    GW_FWD_EDB = 0x9022, "GW_FORWARD_EDB_PTR", None, None;
    NN_SEND_ERROR = 0x8020, "NN_SEND_ERROR", None, None;
    TIMEOUT_EVT = 0x32fe, "TIMEOUT_EVT", None, None;
    // ---- loader ----
    LDR_DOWNLOAD = 0x3000, "LDR_DOWNLOAD(to 0x1033)", Some(0x82), None;
    LDR_TARGET_START = 0x1071, "LDR_TARGET_START(to 0x3030)", Some(0x90), None;
    LDR_1077 = 0x1077, "LDR_1077(to 0x3031)", Some(0), None;
    LDR_1090 = 0x1090, "LDR_1090(to 0x3030)", Some(0), None;
}

pub fn info(ec: u16) -> Option<&'static EcInfo> { TABLE.iter().find(|e| e.ec == ec) }
pub fn name(ec: u16) -> String {
    if let Some(i) = info(ec) { return i.name.to_string(); }
    if ec & 0xc000 == 0x4000 { if let Some(i) = info((ec & 0x3fff) | 0x0000) { return format!("{}_RES", i.name); } }
    format!("EC_{ec:04X}")
}

/// GIA (signal-processing DSP) command IDs built by sk0. [CODE] see findings FIRMWARE_CBF.md.
pub mod gia {
    pub const PRESCAN: u16 = 0x405;
    pub const FINESCAN: u16 = 0x406;
    pub const DARK_A: u16 = 0x40B;
    pub const BRIGHT_A: u16 = 0x40C;
    pub const DC_OFFSET_A: u16 = 0x40D;
    pub const DARK_B: u16 = 0x40E;
    pub const BRIGHT_B: u16 = 0x40F;
    pub const DC_OFFSET_B: u16 = 0x415;
    pub const AD_TIME: u16 = 0x41A;
    pub const HIGH_DENSITY: u16 = 0x421;
}

/// Firmware-internal ECs (gmb_main -> sk0_main 0x3301 / carrier 0x3401). Never on USB; documented for logs. [CODE]
pub mod internal {
    pub const SK_PWRON: u16 = 0x3301; pub const SK_INIT: u16 = 0x3302; pub const SK_STARTUP: u16 = 0x3303;
    pub const SK_MAGMOV: u16 = 0x3304; pub const SK_RTSCAN_START: u16 = 0x3306; pub const SK_RTSCAN_END: u16 = 0x3307;
    pub const SK_PRESCAN: u16 = 0x3308; pub const SK_FINSCAN: u16 = 0x3309; pub const SK_H_FINSCAN: u16 = 0x330a;
    pub const SK_H_REFSCAN: u16 = 0x330b; pub const SK_SINGLESCAN: u16 = 0x330c; pub const SK_AF: u16 = 0x330e;
    pub const SK_END: u16 = 0x330f; pub const SK_LED_STATE: u16 = 0xb38b; pub const SK_SCAN_CANCEL: u16 = 0xb385;
    pub const CY_PWRON: u16 = 0x3401; pub const CY_INI: u16 = 0x3402; pub const CY_END: u16 = 0x3403;
    pub const CY_WRT_MOD: u16 = 0x3405; pub const CY_LOD_FLM: u16 = 0x3407; pub const CY_DTC_FRM: u16 = 0x3408;
    pub const CY_NXT_PRS: u16 = 0x3409; pub const CY_RES_PRS: u16 = 0x340a; pub const CY_FLM_PRS: u16 = 0x340b;
    pub const CY_FLM_EJC: u16 = 0x340d; pub const CY_RED_MAG: u16 = 0x340e;
}
