//! EDB payload construction and host<->wire conversion.
//!
//! All application payloads begin with `u16 src_oid, u16 dst_oid` (big-endian), followed by
//! mostly u32 fields. [CODE] ScanMain FUN_0041d430 builds PRESCAN as {0x3101, 0x3201, u32...};
//! fw Gsgb_RcvSpReq_* read u32 at EDB+0x0c.. = payload+4..
//! Field widths per ec: `layouts.rs` (emulated from ScanMain swap dispatchers). [CODE]
use crate::layouts::{RECV_LAYOUTS, SEND_LAYOUTS};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Dir { ToScanner, FromScanner }

/// Physical 135 film-carrier scanning mask installed in the NC100AY/AR 135 AFC.
///
/// The 135 Half-Frame mask is a mechanical overlap mask (`SetOvLapMask`) with no separate
/// electrical sensor on the carrier itself; the host selects it via `WRT_MODE 0x3130`
/// (`+0x04 = 0x0003`), notifies `sk0` via `NoticeMask2Gmb 0xb38a` (`+0x04 = 0x0002`), and
/// runs `SCANNERCORRECT 0x311a` (`mode = 3`) so the CCD verifies the half-frame opening
/// (`0xb129 0x0fb8` if missing) [CODE ScanMain 0x4483f5, 0x44cc4f, 0x442b79, PARAM-NC100AY-135-Half.ini].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum ScanMask {
    /// Standard 135 Full Frame (24×36 mm; prescan 241×384, RTSCAN 121×181, fine CCD 1752×1300).
    #[default]
    Full135,
    /// 135 Half Frame overlap mask (24×18 mm; prescan 241×212, RTSCAN 121×97, fine CCD 1704×612).
    Half135,
    /// 135 XPan panoramic frame (24×65 mm, 14-sprocket-hole / 66.50 mm pitch) captured as two
    /// overlapping standard `135F` frames (`±15.00 mm`) and stitched into one panoramic image.
    /// Uses the physical `135F` carrier mask (`WRT_MODE +0x04 = 0x0000`, `NoticeMask2Gmb = 0x0001`).
    XPan135,
}

impl ScanMask {
    pub fn code(&self) -> &'static str {
        match self {
            Self::Full135 => "135f",
            Self::Half135 => "135h",
            Self::XPan135 => "135xpan",
        }
    }

    pub fn label(&self) -> &'static str {
        match self {
            Self::Full135 => "135 Full (24×36)",
            Self::Half135 => "135 Half (24×18)",
            Self::XPan135 => "135 XPan (24×65)",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "135f" | "full" | "full135" | "135-f" | "135_f" | "135full" => Some(Self::Full135),
            "135h" | "half" | "half135" | "135-h" | "135_h" | "135half" | "135-half" => Some(Self::Half135),
            "135xpan" | "xpan" | "xpan135" | "135-xpan" | "135_xpan" | "pano" | "135p" => Some(Self::XPan135),
            _ => None,
        }
    }

    /// True when capturing panoramic 24×65 mm XPan frames via two-half `135F` stitching.
    pub fn is_xpan(&self) -> bool {
        matches!(self, Self::XPan135)
    }

    /// Physical carrier mask installed in the NC100AY/AR 135 AFC (`XPan135` uses `Full135`).
    pub fn physical_mask(&self) -> Self {
        match self {
            Self::XPan135 => Self::Full135,
            other => *other,
        }
    }

    /// `WRT_MODE (0x3130)` `+0x04` u16 overlap-mask selector [CODE ScanMain 0x448414..0x44841f].
    pub fn wrt_mode_mask_word(&self) -> u16 {
        match self {
            Self::Full135 | Self::XPan135 => 0x0000,
            Self::Half135 => 0x0003,
        }
    }

    /// `WRT_MODE (0x3130)` `+0x04` u16 overlap-mask selector for a given carrier kind (`2` = MFC-10AR).
    pub fn wrt_mode_mask_word_for_carrier(&self, carrier_kind: u16) -> u16 {
        if carrier_kind == 2 { 0x0000 } else { self.wrt_mode_mask_word() }
    }

    /// `NoticeMask2Gmb (0xb38a)` `+0x04` u16 mask ID sent to `sk0` [CODE ScanMain 0x44cc4f + 0x45ece0].
    pub fn gmb_mask_id(&self) -> u16 {
        match self {
            Self::Full135 | Self::XPan135 => 0x0001,
            Self::Half135 => 0x0002,
        }
    }

    /// `NoticeMask2Gmb (0xb38a)` `+0x04` u16 mask ID for AFC (`1`) or MFC-10AR (`2`).
    pub fn gmb_mask_id_for_carrier(&self, carrier_kind: u16, mfc_mask_raw: Option<u8>) -> u16 {
        if carrier_kind == 2 {
            match mfc_mask_raw {
                Some(0x02) => 0x0009,
                Some(0x04) => 0x000e,
                Some(0x08) => 0x000c,
                Some(0x10) => 0x0008,
                Some(0x18) => 0x0017,
                _ => match self {
                    Self::Half135 => 0x0009,
                    Self::Full135 | Self::XPan135 => 0x0008,
                },
            }
        } else {
            self.gmb_mask_id()
        }
    }

    /// `SCANNERCORRECT (0x311a)` `+0x04` u16 calibration mode [CODE ScanMain 0x442b79..0x442b8b].
    pub fn calibrate_mode(&self) -> u16 {
        match self {
            Self::Full135 | Self::XPan135 => 0x0001,
            Self::Half135 => 0x0003,
        }
    }

    /// `SCANNERCORRECT (0x311a)` `+0x04` u16 calibration mode for AFC (`1`) or MFC-10AR (`2`).
    pub fn calibrate_mode_for_carrier(&self, carrier_kind: u16) -> u16 {
        if carrier_kind == 2 { 0x0002 } else { self.calibrate_mode() }
    }

    /// Prescan (`0x310c`) output `(width, height)` in pixels [CODE ScanMain 0x457d15 + PARAM-NC100AY-135-{F,Half}.ini].
    pub fn prescan_dims(&self) -> (usize, usize) {
        match self {
            Self::Full135 | Self::XPan135 => (prescan::DEFAULT_WIDTH, prescan::DEFAULT_HEIGHT),
            Self::Half135 => (prescan::HALF_WIDTH, prescan::HALF_HEIGHT),
        }
    }

    /// Prescan (`0x310c`) `(cond_x0, cond_y0)` origin inside `256 x 384` [CODE ScanMain 0x457d93..0x457dab].
    pub fn prescan_cond_origin(&self) -> (u32, u32) {
        match self {
            Self::Full135 | Self::XPan135 => (8, 0),
            Self::Half135 => (8, 86),
        }
    }

    /// Prescan (`0x310c`) primary `STD_SCAN_RANGE` rect `[x0, y0, w, h]` [CODE ScanMain 0x457e26..0x457edd].
    pub fn prescan_rect_a(&self) -> [u32; 4] {
        match self {
            Self::Full135 | Self::XPan135 => [148, 30, 1752, 325],
            Self::Half135 => [169, 116, 1711, 153],
        }
    }

    /// Real-time strip scan (`0x3107`) `(x0, y0, w, h)` [CODE ScanMain 0x457aa4..0x457b3e].
    pub fn rtscan_rect(&self) -> (u32, u32, usize, usize) {
        match self {
            Self::Full135 | Self::XPan135 => (4, 6, 121, 181),
            Self::Half135 => (4, 48, 121, 97),
        }
    }

    /// Fine-scan (`0x3110`) CCD ROI `(x0, y0, w, h)` centered on `1024 x 768` (`w` divisible by 24, `h` by 4)
    /// [CODE ScanMain 0x458fd4 + PARAM-NC100AY-135-{F,Half}.ini].
    pub fn finescan_ccd_rect(&self) -> (u32, u32, u32, u32) {
        self.finescan_ccd_rect_for(false)
    }

    /// Fine-scan (`0x3110`) CCD ROI `(x0, y0, w, h)` for either standard borderless
    /// (`STD_SCAN_RANGE`) or full mask opening (`MASK_OPENING_RANGE`, `full_gate = true`)
    /// [CODE ScanMain 0x458fd4 + PPC25 sk0_f_range_check 0x99E4C + PARAM-NC100AY-135-{F,Half}.ini].
    pub fn finescan_ccd_rect_for(&self, full_gate: bool) -> (u32, u32, u32, u32) {
        match (self, full_gate) {
            (Self::Full135, false) => (
                finescan::DEFAULT_CCD_X0,
                finescan::DEFAULT_CCD_Y0,
                finescan::DEFAULT_CCD_W,
                finescan::DEFAULT_CCD_H,
            ),
            (Self::Full135, true) => (
                finescan::FULL_GATE_CCD_X0,
                finescan::FULL_GATE_CCD_Y0,
                finescan::FULL_GATE_CCD_W,
                finescan::FULL_GATE_CCD_H,
            ),
            (Self::Half135, false) => (
                finescan::HALF_CCD_X0,
                finescan::HALF_CCD_Y0,
                finescan::HALF_CCD_W,
                finescan::HALF_CCD_H,
            ),
            (Self::Half135, true) => (
                finescan::HALF_FULL_GATE_CCD_X0,
                finescan::HALF_FULL_GATE_CCD_Y0,
                finescan::HALF_FULL_GATE_CCD_W,
                finescan::HALF_FULL_GATE_CCD_H,
            ),
            (Self::XPan135, false) => (
                finescan::XPAN_CCD_X0,
                finescan::XPAN_CCD_Y0,
                finescan::XPAN_CCD_W,
                finescan::XPAN_CCD_H,
            ),
            (Self::XPan135, true) => (
                finescan::FULL_GATE_CCD_X0,
                finescan::FULL_GATE_CCD_Y0,
                finescan::FULL_GATE_CCD_W,
                finescan::FULL_GATE_CCD_H,
            ),
        }
    }

    /// Reconstructed square-pixel fine-scan output `(w, h)` for mode `0..=3` [CODE ScanMain 0x45bb60].
    pub fn finescan_output_dims(&self, mode: u32) -> (u32, u32) {
        self.finescan_output_dims_for(mode, false)
    }

    /// Reconstructed square-pixel fine-scan output `(w, h)` for mode `0..=3` and `full_gate`
    /// (`MASK_OPENING_RANGE`) [CODE ScanMain 0x45bb60].
    pub fn finescan_output_dims_for(&self, mode: u32, full_gate: bool) -> (u32, u32) {
        let (_, _, w, h) = self.finescan_ccd_rect_for(full_gate);
        finescan::output_dims(mode, w, h)
    }
}

pub fn layout(ec: u16, dir: Dir) -> Option<&'static [(u16, u8)]> {
    let t = match dir { Dir::ToScanner => SEND_LAYOUTS, Dir::FromScanner => RECV_LAYOUTS };
    t.iter().find(|(e, _)| *e == ec).map(|(_, l)| *l)
}

/// Swap every known field in place (LE<->BE; the operation is its own inverse).
/// Returns false if the ec has no known layout (payload untouched).
pub fn swap_in_place(ec: u16, dir: Dir, buf: &mut [u8]) -> bool {
    let Some(l) = layout(ec, dir) else { return false };
    for &(off, w) in l {
        let (o, w) = (off as usize, w as usize);
        if o + w <= buf.len() { buf[o..o + w].reverse(); }
    }
    true
}

/// Big-endian payload writer.
#[derive(Default, Debug, Clone)]
pub struct Builder { pub buf: Vec<u8> }
impl Builder {
    pub fn new(src: u16, dst: u16) -> Self { let mut b = Self::default(); b.u16(src).u16(dst); b }
    pub fn u16(&mut self, v: u16) -> &mut Self { self.buf.extend_from_slice(&v.to_be_bytes()); self }
    pub fn u32(&mut self, v: u32) -> &mut Self { self.buf.extend_from_slice(&v.to_be_bytes()); self }
    pub fn i32(&mut self, v: i32) -> &mut Self { self.u32(v as u32) }
    pub fn bytes(&mut self, b: &[u8]) -> &mut Self { self.buf.extend_from_slice(b); self }
    pub fn pad_to(&mut self, n: usize) -> &mut Self { if self.buf.len() < n { self.buf.resize(n, 0); } self }
    pub fn finish(&self) -> Vec<u8> { self.buf.clone() }
}

/// Big-endian reader.
pub struct Reader<'a> { pub b: &'a [u8] }
impl<'a> Reader<'a> {
    pub fn u16(&self, o: usize) -> Option<u16> { self.b.get(o..o + 2).map(|s| u16::from_be_bytes([s[0], s[1]])) }
    pub fn u32(&self, o: usize) -> Option<u32> { self.b.get(o..o + 4).map(|s| u32::from_be_bytes([s[0], s[1], s[2], s[3]])) }
    pub fn i32(&self, o: usize) -> Option<i32> { self.u32(o).map(|v| v as i32) }
}

/// FINESCAN_EXECUTION (0x3110, 100 bytes) field offsets and 135 full-frame builder.
/// [CODE] ScanMain `CScnEvsPISend::RequestFineScan` (0x434be0), `0x458b70`, `0x45bb60`, `0x45bc10`
/// + fw `Gsgb_RcvSpReq_FINESCAN_EXECUTION` (0x7001c) / `Gsgb_SetSpReq_FINESCAN_EXECUTION` (0x70120).
pub mod finescan {
    use super::Builder;
    use crate::ids;

    /// Job / sequence id (`[esi+0x5c]`). [CODE ScanMain 0x434c46]
    pub const JOB_ID: usize = 0x04;
    /// Frame (koma) number (`1..=N`, reverse order); -1 -> slot 98, -2 -> slot 99. [CODE]
    pub const FRAME: usize = 0x08;
    /// Flag word: `(mode_bit | 0x0f)` where `0x400/0x800/0x1000/0x2000` select Mode 0/1/2/3 (1/2/4/8 shots). [CODE]
    pub const MODE_FLAGS: usize = 0x0c;
    /// Negated shift/rotation -> fw DAT_0031a3a8 (`0` for unshifted). [CODE ScanMain 0x434c57]
    pub const F10: usize = 0x10;
    /// CCD ROI rectangle `(x0, y0, w, h)` -> fw DAT_0031bf6c..72. [CODE ScanMain 0x458fd4..0x4590a1]
    pub const RECT_A: usize = 0x14;
    pub const CCD_X0: usize = 0x14;
    pub const CCD_Y0: usize = 0x18;
    pub const CCD_W: usize = 0x1c;
    pub const CCD_H: usize = 0x20;
    /// Scan kind selector `1/2/3` -> fw DAT_0031a3aa `0/1/2` (`1` = normal fine scan). [CODE]
    pub const SEL_24: usize = 0x24;
    /// Per-frame hardware LED exposure `[LightexpR, LightexpG, LightexpB, LightexpIR]` in `0.001 D` (`0..=4000`),
    /// computed from the prescan by `ExpCorrUtil::_FineKoryoUtil` -> fw DAT_0031bf9e..98
    /// [DATA vmware_recovery.log + CODE ScanMain 0x434c8b..0x434cb5].
    pub const RECT_B: usize = 0x28;
    pub const LIGHTEXP_R: usize = 0x28;
    pub const LIGHTEXP_G: usize = 0x2c;
    pub const LIGHTEXP_B: usize = 0x30;
    pub const LIGHTEXP_IR: usize = 0x34;
    /// Hardcoded `0` (`[edi+0x4c]`). [CODE ScanMain 0x45935d]
    pub const F38: usize = 0x38;
    /// Per-frame AF trigger flag (`0` after post-prescan `0x3106` AF, `1` to re-AF). [CODE ScanMain 0x434cd1]
    pub const F3C: usize = 0x3c;
    /// Lookup offset (`0`, same source as `0x3106 +0x18`). [CODE ScanMain 0x434d64]
    pub const F40: usize = 0x40;
    /// Digital ICE / scratch correction mode (`0` = off) -> frame table +0x1c (sk0). [CODE ScanMain 0x459388]
    pub const F44: usize = 0x44;
    /// Digital ICE secondary mode (`0` = off). [CODE ScanMain 0x4593ec]
    pub const F48: usize = 0x48;
    /// Horizontal center offset `round(1023.5 - ccd_x0)` -> sk0. [CODE ScanMain 0x45bc38]
    pub const F4C: usize = 0x4c;
    /// Vertical center offset (`round(1535.5 - 2*ccd_y0)` Mode 0; `round(1536.0 - 2*ccd_y0)` Mode 1..3) -> sk0. [CODE ScanMain 0x45bc4e]
    pub const F50: usize = 0x50;
    /// Reconstructed output width (`ccd_w - 1` Mode 0/1; `2*ccd_w - 2` Mode 2/3) -> sk0. [CODE ScanMain 0x45bb60]
    pub const F54: usize = 0x54;
    /// Reconstructed output height (`2*ccd_h - 1` Mode 0; `2*ccd_h` Mode 1; `4*ccd_h - 2` Mode 2; `4*ccd_h - 1` Mode 3) -> sk0. [CODE ScanMain 0x45bb60]
    pub const F58: usize = 0x58;
    /// Optical magnification x 100 (`58 = 0x3a` for default `m = 0.584`, matching `0x3106 +0x04`). [CODE ScanMain 0x45934e + 0x434da2]
    pub const MAGNI: usize = 0x5c;
    /// Sub-slot (`0/1`) in the per-frame table (`2 x 0x298` per frame). [CODE]
    pub const SUBSLOT: usize = 0x60;
    pub const LEN: usize = 100;

    /// Verified 135 full-frame CCD ROI matching `0x310c` (`x0=148, w=1752, y0=30*4, h=325*4`) and
    /// `ScanMain` optical magnification `m = 0.584` (CCD center `1024 x 768`; `1752` divisible by 3 & 8,
    /// `1300` divisible by 4) [CODE ScanMain 0x455520 + 0x458fd4 + DATA vmware.log #152].
    pub const DEFAULT_CCD_X0: u32 = 148;
    pub const DEFAULT_CCD_Y0: u32 = 118;
    pub const DEFAULT_CCD_W: u32 = 1752;
    pub const DEFAULT_CCD_H: u32 = 1300;
    /// Full mask opening (`MASK_OPENING_RANGE` 23.90×35.60 mm) 135 full-frame CCD ROI centered on
    /// `1024 x 768` (`112 + 1824 = 1936 <= 2048`, `84 + 1368 = 1452 <= 1536`, `1824 % 24 == 0`,
    /// `1368 % 4 == 0`) -> Mode 2 `3646 x 5470` for zero-upscale AA into `3600 x 5400`
    /// [CODE PPC25 sk0_f_range_check 0x99E4C + PARAM-NC100AY-135-F.ini].
    pub const FULL_GATE_CCD_X0: u32 = 112;
    pub const FULL_GATE_CCD_Y0: u32 = 84;
    pub const FULL_GATE_CCD_W: u32 = 1824;
    pub const FULL_GATE_CCD_H: u32 = 1368;
    /// Verified 135 half-frame CCD ROI from `PARAM-NC100AY-135-Half.ini` (`STD_SCAN_RANGE` 22.50×16.10 mm
    /// at `m = 0.584`, centered on `1024 x 768`, `1704` divisible by 24, `612 = 153*4` divisible by 4) [CODE].
    pub const HALF_CCD_X0: u32 = 172;
    pub const HALF_CCD_Y0: u32 = 462;
    pub const HALF_CCD_W: u32 = 1704;
    pub const HALF_CCD_H: u32 = 612;
    /// Full mask opening (`MASK_OPENING_RANGE` 23.40×16.80 mm) 135 half-frame CCD ROI centered on
    /// `1024 x 768` (`136 + 1776 = 1912 <= 2048`, `446 + 644 = 1090 <= 1536`, `1776 % 24 == 0`,
    /// `644 % 4 == 0`) -> Mode 2 `3550 x 2574`
    /// [CODE PPC25 sk0_f_range_check 0x99E4C + PARAM-NC100AY-135-Half.ini].
    pub const HALF_FULL_GATE_CCD_X0: u32 = 136;
    pub const HALF_FULL_GATE_CCD_Y0: u32 = 446;
    pub const HALF_FULL_GATE_CCD_W: u32 = 1776;
    pub const HALF_FULL_GATE_CCD_H: u32 = 644;
    /// Per-half CCD ROI for `ScanMask::XPan135` matching Fujifilm's metal-mask-free `STD_SCAN_RANGE`
    /// (`DEFAULT_CCD = (148, 118, 1752, 1300)`, `22.75 × 33.79 mm` at `opt_mag = 0.585`).
    /// With `±14.50 mm` half-offsets (`29.00 mm` step), yields `4.79 mm` central overlap inside a
    /// `62.79 mm` stitched span trimmed cleanly to exact `65:24`. Satisfies `x0+w <= 2048`,
    /// `y0+h <= 1536`, `w % 24 == 0`, `h % 4 == 0`, even `y0`.
    pub const XPAN_CCD_X0: u32 = 148;
    pub const XPAN_CCD_Y0: u32 = 118;
    pub const XPAN_CCD_W: u32 = 1752;
    pub const XPAN_CCD_H: u32 = 1300;
    pub const DEFAULT_MAGNI: u32 = 58; // 0x3a = (0.584 * 100)
    /// Default SP500 optical magnification `m = 0.584` (overridden per-scanner from UnitId `opt_mag`).
    pub const DEFAULT_OPT_MAG: f64 = 0.584;
    /// Exact `ScanMain.exe` `.rdata 0x4784d8`: CCD X pixels per mm at optical magnification `m = 1.0`.
    /// At `m = 0.584`, `76.824336 px/mm` (`0.768243 px` per `0.01 mm`).
    pub const CCD_X_PX_PER_MM_AT_UNIT_MAG: f64 = 131.548_521_363_788_18;
    /// Exact `ScanMain.exe` `.rdata 0x4784e0`: prescan Y pixels per mm at optical magnification `m = 1.0`.
    /// At `m = 0.584`, `9.602137 px/mm` (CCD Y = `4x` = `38.408550 lines/mm`, `0.384086 lines` per `0.01 mm`).
    pub const PRESCAN_Y_PX_PER_MM_AT_UNIT_MAG: f64 = 16.442_016_202_236_797;

    /// Number of pixel-shift shots per fine-scan mode (`0 -> 1, 1 -> 2, 2 -> 4, 3 -> 8`) [CODE ScanMain 0x410e10].
    pub fn shots_for_mode(mode: u32) -> usize {
        match mode { 0 => 1, 1 => 2, 2 => 4, _ => 8 }
    }

    /// Reconstructed square-pixel output `(w, h)` computed by `ScanMain 0x45bb60` [CODE].
    pub fn output_dims(mode: u32, ccd_w: u32, ccd_h: u32) -> (u32, u32) {
        match mode {
            0 => (ccd_w.saturating_sub(1), ccd_h * 2 - 1),
            1 => (ccd_w.saturating_sub(1), ccd_h * 2),
            2 => (ccd_w * 2 - 2, ccd_h * 4 - 2),
            _ => (ccd_w * 2 - 2, ccd_h * 4 - 1),
        }
    }

    /// Build the 100-byte `FINESCAN_EXECUTION` (0x3110) payload for a 135 full-frame scan matching
    /// `ScanMain` `0x434be0` / `0x458b70` / `0x45bb60` / `0x45bc10` [CODE], with zeroed LED exposure.
    pub fn s2_135(frame: u32, mode: u32) -> Vec<u8> {
        s2_135_with_exp(frame, mode, [0, 0, 0], 0)
    }

    /// Build the 100-byte `FINESCAN_EXECUTION` (0x3110) payload with per-frame `FineKoryo` hardware
    /// LED exposure `[LightexpR, LightexpG, LightexpB]` (`0..=4000` in `0.001 D`) and Digital ICE mode
    /// (`0` = off, `1` = on) for 135 full-frame [DATA vmware_recovery.log + CODE ScanMain 0x434be0].
    pub fn s2_135_with_exp(frame: u32, mode: u32, lightexp_rgb: [u32; 3], ice_mode: u32) -> Vec<u8> {
        s2_with_mask_and_exp(super::ScanMask::Full135, frame, mode, lightexp_rgb, ice_mode)
    }

    /// Build the 100-byte `FINESCAN_EXECUTION` (0x3110) payload for any supported [`ScanMask`]
    /// (`Full135` or `Half135`) with per-frame `FineKoryo` LED exposure and Digital ICE mode [CODE ScanMain].
    pub fn s2_with_mask_and_exp(
        mask: super::ScanMask,
        frame: u32,
        mode: u32,
        lightexp_rgb: [u32; 3],
        ice_mode: u32,
    ) -> Vec<u8> {
        s2_with_mask_exp_and_shift(mask, frame, mode, lightexp_rgb, ice_mode, 0)
    }

    /// Build the 100-byte `FINESCAN_EXECUTION` (0x3110) payload with per-frame `FineKoryo` LED
    /// exposure, Digital ICE mode, and signed per-frame film-advance shift offset in `0.01 mm`
    /// units (`+0x10` = `-shift_001mm`, matching `ScanMain 0x434c57: neg ecx` and `0x310f +0x30`) [CODE ScanMain].
    pub fn s2_with_mask_exp_and_shift(
        mask: super::ScanMask,
        frame: u32,
        mode: u32,
        lightexp_rgb: [u32; 3],
        ice_mode: u32,
        shift_001mm: i32,
    ) -> Vec<u8> {
        s2_with_mask_exp_shift_and_gate(mask, frame, mode, lightexp_rgb, ice_mode, shift_001mm, false)
    }

    /// Build the 100-byte `FINESCAN_EXECUTION` (0x3110) payload with optional full mask-opening
    /// capture (`full_gate = true` -> `MASK_OPENING_RANGE`, e.g. 135F `1824×1368` -> Mode 2 `3646×5470`).
    pub fn s2_with_mask_exp_shift_and_gate(
        mask: super::ScanMask,
        frame: u32,
        mode: u32,
        lightexp_rgb: [u32; 3],
        ice_mode: u32,
        shift_001mm: i32,
        full_gate: bool,
    ) -> Vec<u8> {
        s2_with_mask_exp_shift_gate_and_af(mask, frame, mode, lightexp_rgb, ice_mode, shift_001mm, full_gate, false)
    }

    /// Compute a custom `0x3110` CCD ROI `(x0, y0, w, h)` for Menu `0241` print magnification
    /// (`mag_rate_pct` in `50..=200`, e.g. `85` for Bobach/full-border framing) and optional mask
    /// centering offset `(offset_x_ccd, offset_y_ccd)` relative to `(1024, 768)`.
    /// Enforces `w % 24 == 0` (`240..=2016`), `h % 4 == 0` (`120..=1504`), even `y0`, and `16 px`
    /// CCD border margins inside `2048 × 1536`. At `85%` on `135F` returns `(16, 16, 2016, 1504)`.
    pub fn ccd_rect_for_mag(
        mask: super::ScanMask,
        mag_rate_pct: u16,
        offset_x_ccd: i32,
        offset_y_ccd: i32,
    ) -> (u32, u32, u32, u32) {
        let mag = if mag_rate_pct == 0 { 100 } else { mag_rate_pct.clamp(50, 200) };
        let (_, _, bw, bh) = mask.finescan_ccd_rect();
        let raw_w = (bw as f64 * 100.0 / mag as f64).round() as u32;
        let w = ((raw_w + 12) / 24 * 24).clamp(240, 2016);
        let raw_h = (bh as f64 * 100.0 / mag as f64).round() as u32;
        let h = ((raw_h + 2) / 4 * 4).clamp(120, 1504);
        let max_x0 = (2048i32 - 16 - w as i32).max(16);
        let max_y0 = (1536i32 - 16 - h as i32).max(16);
        let x0 = (1024i32 - (w as i32) / 2 + offset_x_ccd).clamp(16, max_x0) as u32;
        let y0 = ((768i32 - (h as i32) / 2 + offset_y_ccd).clamp(16, max_y0) as u32) & !1;
        let y0 = y0.max(16);
        (x0, y0, w, h)
    }

    /// Build the 100-byte `FINESCAN_EXECUTION` (0x3110) payload with optional full mask-opening
    /// capture and per-frame AF / post-clamp settle flag (`+0x3c = 1` when `per_frame_af` is true,
    /// matching `ScanMain.asm 0x434cdc` and `vmware.log`) [CODE ScanMain].
    #[allow(clippy::too_many_arguments)]
    pub fn s2_with_mask_exp_shift_gate_and_af(
        mask: super::ScanMask,
        frame: u32,
        mode: u32,
        lightexp_rgb: [u32; 3],
        ice_mode: u32,
        shift_001mm: i32,
        full_gate: bool,
        per_frame_af: bool,
    ) -> Vec<u8> {
        let ccd_rect = mask.finescan_ccd_rect_for(full_gate);
        s2_with_rect_exp_shift_af_focus(
            frame,
            mode,
            ccd_rect,
            lightexp_rgb,
            ice_mode,
            shift_001mm,
            per_frame_af,
            0,
        )
    }

    /// Build the 100-byte `FINESCAN_EXECUTION` (0x3110) payload with an explicit CCD ROI
    /// `(x0, y0, w, h)`, LED exposure, Digital ICE mode, signed film-advance shift (`+0x10`,
    /// negated), per-frame AF flag (`+0x3c`), and Menu `0441` focus offset in `0.01 mm` (`+0x40`).
    #[allow(clippy::too_many_arguments)]
    pub fn s2_with_rect_exp_shift_af_focus(
        frame: u32,
        mode: u32,
        ccd_rect: (u32, u32, u32, u32),
        lightexp_rgb: [u32; 3],
        ice_mode: u32,
        shift_001mm: i32,
        per_frame_af: bool,
        focus_offset_001mm: i32,
    ) -> Vec<u8> {
        let mode_bit: u32 = match mode { 0 => 0x0400, 1 => 0x0800, 2 => 0x1000, _ => 0x2000 };
        let mode_flags = mode_bit | 0x000f; // [CODE ScanMain 0x458f6b..0x459223]
        let (x0, y0, w, h) = ccd_rect;
        let round_f64 = |v: f64| -> i32 { if v > 0.0 { (v + 0.5) as i32 } else { (v - 0.5) as i32 } };
        let cx = round_f64(1023.5 - x0 as f64); // [CODE ScanMain 0x45bc38]
        let cy_base = if mode == 0 { 1535.5 } else { 1536.0 }; // [CODE ScanMain 0x45bc4e / 0x45bc87]
        let cy = round_f64(cy_base - 2.0 * y0 as f64);
        let (out_w, out_h) = output_dims(mode, w, h);
        let ice = if ice_mode > 0 { 1u32 } else { 0u32 };
        let af_flag = if per_frame_af { 1u32 } else { 0u32 };
        let mut b = Builder::new(ids::oid::PC_SCANMAIN, ids::oid::GMB_MAIN);
        let clamped_shift = shift_001mm.clamp(-super::represcan::MAX_SHIFT_001MM, super::represcan::MAX_SHIFT_001MM);
        b.u32(1)             // +0x04 job_id
         .u32(frame)         // +0x08 frame (1..N)
         .u32(mode_flags)    // +0x0c 0x040f / 0x080f / 0x100f / 0x200f
         .i32(clamped_shift) // +0x10 signed shift in 0.01 mm (un-negated; Roll 0024 verified +shift advances CYA25 toward Frame N+1 / raw y=383)
         .u32(x0)            // +0x14 ccd_x0
         .u32(y0)            // +0x18 ccd_y0
         .u32(w)             // +0x1c ccd_w
         .u32(h)             // +0x20 ccd_h
         .u32(1)             // +0x24 sel_24 (1 = normal)
         .u32(lightexp_rgb[0].min(crate::expcorr::MAX_LIGHTEXP)) // +0x28 LightexpR
         .u32(lightexp_rgb[1].min(crate::expcorr::MAX_LIGHTEXP)) // +0x2c LightexpG
         .u32(lightexp_rgb[2].min(crate::expcorr::MAX_LIGHTEXP)) // +0x30 LightexpB
         .u32(0)             // +0x34 LightexpIR (0)
         .u32(0)             // +0x38 hardcoded 0
         .u32(af_flag)       // +0x3c per-frame AF / post-clamp settle flag [CODE ScanMain 0x434cdc]
         .i32(focus_offset_001mm) // +0x40 Menu 0441 focus offset table param
         .u32(ice)           // +0x44 Digital ICE / scratch flag (0=off, 1=on)
         .u32(ice)           // +0x48 Digital ICE secondary flag (0=off, 1=on)
         .i32(cx)            // +0x4c round(1023.5 - x0)
         .i32(cy)            // +0x50 round(1535.5/1536.0 - 2*y0)
         .u32(out_w)         // +0x54 out_w
         .u32(out_h)         // +0x58 out_h
         .u32(DEFAULT_MAGNI) // +0x5c magni = 58 (0x3a)
         .u32(0);            // +0x60 subslot = 0
        let out = b.finish();
        debug_assert_eq!(out.len(), LEN);
        out
    }

    /// Read logical signed shift offset (`0.01 mm` units) from a 0x3110 payload (`+0x10`).
    pub fn shift_from_payload(p: &[u8]) -> Option<i32> {
        if p.len() < F10 + 4 { return None; }
        let wire = i32::from_be_bytes([p[F10], p[F10 + 1], p[F10 + 2], p[F10 + 3]]);
        Some(wire)
    }

    /// Read requested CCD `(w, h)` from a 0x3110 payload if non-zero and plausible.
    pub fn ccd_dims_from_payload(p: &[u8]) -> Option<(usize, usize)> {
        if p.len() < CCD_H + 4 { return None; }
        let w = u32::from_be_bytes([p[CCD_W], p[CCD_W + 1], p[CCD_W + 2], p[CCD_W + 3]]) as usize;
        let h = u32::from_be_bytes([p[CCD_H], p[CCD_H + 1], p[CCD_H + 2], p[CCD_H + 3]]) as usize;
        if w >= 16 && h >= 16 && w <= 4096 && h <= 4096 { Some((w, h)) } else { None }
    }

    /// Read fine-scan mode (`0..=3`) from a 0x3110 payload's mode flags at `+0x0c`.
    pub fn mode_from_payload(p: &[u8]) -> Option<u32> {
        if p.len() < MODE_FLAGS + 4 { return None; }
        let flags = u32::from_be_bytes([p[MODE_FLAGS], p[MODE_FLAGS + 1], p[MODE_FLAGS + 2], p[MODE_FLAGS + 3]]);
        match flags & 0x3c00 {
            0x0400 => Some(0),
            0x0800 => Some(1),
            0x1000 => Some(2),
            0x2000 => Some(3),
            _ => None,
        }
    }
}

/// PRESCAN_EXECUTION (0x310c, 0x40 bytes). [CODE] ScanMain FUN_0041d430 (builder) + fw 0x6fde0 (parser).
/// Default 135 values verified from Fujifilm S2 USB trace (`docs/VMWARE_LOG_TRACE_DECODED.md` Cycle 11 #152) [DATA].
pub mod prescan {
    use super::Builder;
    use crate::ids;

    pub const SRC: usize = 0x00; // 0x3101
    pub const DST: usize = 0x02; // 0x3201
    /// ScanMain puVar1[0]; job/sequence id (observed 0x0207) [DATA]; not read by fw parser [CODE].
    pub const F04: usize = 0x04;
    /// ScanMain puVar1[0x12] -> fw DAT_0031bfa2 (observed 1) [DATA + CODE].
    pub const F08: usize = 0x08;
    /// ScanMain puVar1[1..4] -> fw DAT_0031bf54..5a (observed: 8, 0, width=241=0xf1, height=384=0x180) [DATA + CODE].
    pub const F0C_4X: usize = 0x0c;
    /// Prescan output width in pixels (observed 241 = 0xf1) [DATA].
    pub const WIDTH: usize = 0x14;
    /// Prescan output height in lines (observed 384 = 0x180) [DATA].
    pub const HEIGHT: usize = 0x18;
    /// ScanMain puVar1[9..12] -> fw DAT_0031bf5c..62 (observed: 148, 30, 1752, 325) [DATA + CODE].
    pub const F1C_4X: usize = 0x1c;
    /// `(g_499b18 << 5) | g_499b64` -> fw DAT_0031bf0a (observed 0x0f) [DATA + CODE].
    pub const PACKED_2C: usize = 0x2c;
    /// From a ScanCond object (+0x24..+0x30) -> fw DAT_0031bf64..6a (observed: 571, 30, 906, 325) [DATA + CODE].
    pub const F30_4X: usize = 0x30;
    pub const LEN: usize = 0x40;

    /// Verified 135 full-frame prescan geometry from Fujifilm S2 USB trace: 241 x 384 interleaved u16 LE RGB [DATA].
    pub const DEFAULT_WIDTH: usize = 241;
    pub const DEFAULT_HEIGHT: usize = 384;
    pub const DEFAULT_BYTES: usize = DEFAULT_WIDTH * DEFAULT_HEIGHT * 6; // 555_264 = 0x87900
    /// Verified 135 half-frame prescan geometry from `ScanMain 0x457d15` + `PARAM-NC100AY-135-Half.ini`:
    /// 241 x 212 interleaved u16 LE RGB (306,552 bytes) [CODE].
    pub const HALF_WIDTH: usize = 241;
    pub const HALF_HEIGHT: usize = 212;
    pub const HALF_BYTES: usize = HALF_WIDTH * HALF_HEIGHT * 6; // 306_552 = 0x4ad78

    /// Exact 64-byte PRESCAN_EXECUTION (0x310c) payload sent by Fujifilm S2 for a 135 full-frame strip [DATA vmware.log #152].
    pub fn s2_default_135() -> Vec<u8> {
        s2_for_mask(super::ScanMask::Full135)
    }

    /// Exact 64-byte PRESCAN_EXECUTION (0x310c) payload for `Full135` (`241x384`) or `Half135` (`241x212`)
    /// with default film mode `1` (`ColorNeg`) [DATA vmware.log #152 + CODE ScanMain 0x41d430 / 0x457c90].
    pub fn s2_for_mask(mask: super::ScanMask) -> Vec<u8> {
        s2_for_mask_and_film(mask, 1)
    }

    /// Exact 64-byte PRESCAN_EXECUTION (0x310c) payload with explicit [`ScanMask`] and firmware film mode
    /// at `+0x08` (`1 = ColorNeg`, `2 = ColorPos/Reversal`, `3 = BwNeg`) — `PPC25` overwrites global
    /// `0x0031bfa2` from `+0x08` on every `0x310c`! [CODE PPC25 0x0006fde0].
    pub fn s2_for_mask_and_film(mask: super::ScanMask, film_mode: u16) -> Vec<u8> {
        let mode = if film_mode == 0 { 1u32 } else { film_mode as u32 };
        let (cx, cy) = mask.prescan_cond_origin();
        let (pw, ph) = mask.prescan_dims();
        let ra = mask.prescan_rect_a();
        let mut b = Builder::new(ids::oid::PC_SCANMAIN, ids::oid::GMB_MAIN);
        for w in [
            0x0000_0207u32, // +0x04 job/cond[0]
            mode,           // +0x08 cond[0x12] -> fw 0x0031bfa2 (1=CN, 2=CR/Slide, 3=BW)
            cx,             // +0x0c cond_x0 (8)
            cy,             // +0x10 cond_y0 (0 for 135F, 86 for 135H)
            pw as u32,      // +0x14 width = 241 (0xf1)
            ph as u32,      // +0x18 height = 384 (135F) or 212 (135H)
            ra[0],          // +0x1c rect_a.x0
            ra[1],          // +0x20 rect_a.y0
            ra[2],          // +0x24 rect_a.w
            ra[3],          // +0x28 rect_a.h
            0x0000_000f,    // +0x2c mode_bits = 0x0f
            0x0000_023b,    // +0x30 rect_b (135P panorama, always populated by ScanMain 0x41d505)
            0x0000_001e,    // +0x34 30
            0x0000_038a,    // +0x38 906
            0x0000_0145,    // +0x3c 325
        ] {
            b.u32(w);
        }
        b.finish()
    }

    /// Read firmware film mode (`1 = ColorNeg`, `2 = ColorPos`, `3 = BwNeg`) from a `0x310c` payload (`+0x08`).
    pub fn film_mode_from_payload(p: &[u8]) -> Option<u32> {
        if p.len() < F08 + 4 { return None; }
        Some(u32::from_be_bytes([p[F08], p[F08 + 1], p[F08 + 2], p[F08 + 3]]))
    }

    /// Read requested (width, height) from a 0x310c payload if non-zero and plausible.
    pub fn dims_from_payload(p: &[u8]) -> Option<(usize, usize)> {
        if p.len() < HEIGHT + 4 { return None; }
        let w = u32::from_be_bytes([p[WIDTH], p[WIDTH + 1], p[WIDTH + 2], p[WIDTH + 3]]) as usize;
        let h = u32::from_be_bytes([p[HEIGHT], p[HEIGHT + 1], p[HEIGHT + 2], p[HEIGHT + 3]]) as usize;
        if w > 0 && h > 0 && w <= 16_384 && h <= 16_384 { Some((w, h)) } else { None }
    }
}

/// REPRESCAN_EXECUTION (0x310f, 0x38 = 56 bytes): re-prescan a single frame at a shifted film-advance
/// position during preview adjustment (1-pic Loupe or 6-pic Light Table)
/// [CODE ScanMain `CScnEvsPINm::RequestRePreScan` 0x42ddc5..0x42de68 + `0x458210` / `0x45b9c0`].
///
/// The signed shift offset at `+0x30` is negated (`-shift_001mm`) in `0.01 mm` units (`100 = 1.00 mm`),
/// using the exact same sign and unit as `FINESCAN_EXECUTION 0x3110 +0x10`.
pub mod represcan {
    use super::{finescan, Builder, ScanMask};
    use crate::ids;

    pub const SRC: usize = 0x00;     // 0x3101
    pub const DST: usize = 0x02;     // 0x3201
    pub const JOB_ID: usize = 0x04;  // 1
    pub const FRAME: usize = 0x08;   // 1..=N koma number
    pub const COND_0: usize = 0x0c;  // 0x0000_0207
    pub const COND_X0: usize = 0x10; // 8
    pub const COND_Y0: usize = 0x14; // 0 (135F) / 86 (135H)
    pub const WIDTH: usize = 0x18;   // 241
    pub const HEIGHT: usize = 0x1c;  // 384 (135F) / 212 (135H)
    pub const RECT_X0: usize = 0x20; // 148 (135F) / 169 (135H)
    pub const RECT_Y0: usize = 0x24; // 30 (135F) / 116 (135H)
    pub const RECT_W: usize = 0x28;  // 1752 (135F) / 1711 (135H)
    pub const RECT_H: usize = 0x2c;  // 325 (135F) / 153 (135H)
    /// Negated signed film-advance shift offset in `0.01 mm` units (`-shift_001mm`) [CODE ScanMain 0x42de46 + 0x45b9c0].
    pub const SHIFT: usize = 0x30;
    /// Optical magnification x 100 (`58 = 0x3a` for `m = 0.584`) [CODE ScanMain 0x458a39].
    pub const MAGNI: usize = 0x34;
    pub const LEN: usize = 0x38;

    /// Fine-step (`0.10 mm`) in `0.01 mm` units.
    pub const FINE_STEP_001MM: i32 = 10;
    /// Micro-step (`X` / `C`) in `0.01 mm` units (`0.50 mm`).
    pub const MICRO_STEP_001MM: i32 = 50;
    /// 1 mm step in `0.01 mm` units (`1.00 mm`).
    pub const STEP_1MM_001MM: i32 = 100;
    /// Coarse-step (`Z` / `V`) in `0.01 mm` units (`2.00 mm`).
    pub const COARSE_STEP_001MM: i32 = 200;

    /// Maximum logical per-frame film-advance shift (`±300.00 mm = ±30_000` in `0.01 mm` units).
    /// Safely fits inside `PPC25`'s signed 16-bit `KrmOffSet` (`±327.67 mm`); `CYA25` clamps the
    /// resulting target pulse position to physical strip bounds (`0x0205b6` / `0x0205de`) [CODE].
    pub const MAX_SHIFT_001MM: i32 = 30_000;

    /// Safe wire-protocol clamp `±MAX_SHIFT_001MM` for per-frame film shift on both 135F and 135H
    /// (allowing shifts across omitted/missed frames — `CYA25` clamps safely to strip bounds).
    pub fn max_shift_for_mask(_mask: ScanMask) -> i32 {
        MAX_SHIFT_001MM
    }

    /// Build the 56-byte `REPRESCAN_EXECUTION` (0x310f) payload matching `ScanMain 0x42ddc5` [CODE].
    pub fn s2_for_mask(mask: ScanMask, frame: u32, shift_001mm: i32) -> Vec<u8> {
        let (cx, cy) = mask.prescan_cond_origin();
        let (pw, ph) = mask.prescan_dims();
        let ra = mask.prescan_rect_a();
        let max_s = max_shift_for_mask(mask);
        let clamped = shift_001mm.clamp(-max_s, max_s);
        let mut b = Builder::new(ids::oid::PC_SCANMAIN, ids::oid::GMB_MAIN);
        b.u32(1)                        // +0x04 job_id
         .u32(frame)                    // +0x08 frame (1..=N)
         .u32(0x0000_0207)              // +0x0c cond[0]
         .u32(cx)                       // +0x10 cond_x0
         .u32(cy)                       // +0x14 cond_y0
         .u32(pw as u32)                // +0x18 width
         .u32(ph as u32)                // +0x1c height
         .u32(ra[0])                    // +0x20 rect_a.x0
         .u32(ra[1])                    // +0x24 rect_a.y0
         .u32(ra[2])                    // +0x28 rect_a.w
         .u32(ra[3])                    // +0x2c rect_a.h
         .i32(clamped)                  // +0x30 signed shift in 0.01 mm (un-negated; matches 0x3110 +0x10, Roll 0024 verified)
         .u32(finescan::DEFAULT_MAGNI); // +0x34 magni = 58 [CODE ScanMain 0x458a39]
        let out = b.finish();
        debug_assert_eq!(out.len(), LEN);
        out
    }

    /// Read requested `(width, height)` from a `0x310f` payload if non-zero and plausible.
    pub fn dims_from_payload(p: &[u8]) -> Option<(usize, usize)> {
        if p.len() < HEIGHT + 4 { return None; }
        let w = u32::from_be_bytes([p[WIDTH], p[WIDTH + 1], p[WIDTH + 2], p[WIDTH + 3]]) as usize;
        let h = u32::from_be_bytes([p[HEIGHT], p[HEIGHT + 1], p[HEIGHT + 2], p[HEIGHT + 3]]) as usize;
        if w > 0 && h > 0 && w <= 16_384 && h <= 16_384 { Some((w, h)) } else { None }
    }

    /// Read logical signed shift offset (`0.01 mm` units) from a `0x310f` payload (`+0x30`).
    pub fn shift_from_payload(p: &[u8]) -> Option<i32> {
        if p.len() < SHIFT + 4 { return None; }
        let wire = i32::from_be_bytes([p[SHIFT], p[SHIFT + 1], p[SHIFT + 2], p[SHIFT + 3]]);
        Some(wire)
    }
}

/// Verified S2 helper payloads from `docs/VMWARE_LOG_TRACE_DECODED.md` [DATA].
pub mod s2 {
    use super::Builder;
    use crate::ids;

    /// WRT_MODE (0x3130, 16 bytes): six `u16` fields [CODE ScanMain 0x4483f5..0x4485a3]:
    /// `+0x04` overlap mask (`0x0000` = 135F, `0x0003` = 135H), `+0x06` film type (`0` pre-init, `1` CN, `2` CR, `3` B&W),
    /// `+0x08` FrmDtc135 (`0` = auto optical border detect, `1` = fixed-pitch `FixPls` feed), `+0x0a` = 1, `+0x0c` = 1, `+0x0e` = 0.
    pub fn wrt_mode(mode: u32) -> Vec<u8> {
        wrt_mode_for_mask_and_feed(super::ScanMask::Full135, mode as u16, false)
    }

    /// WRT_MODE (0x3130, 16 bytes) with explicit [`ScanMask`] (`+0x04`) and film-type word (`+0x06`)
    /// [CODE ScanMain 0x4483f5..0x4485a3]. Uses auto optical border detection (`+0x08 = 0`).
    pub fn wrt_mode_for_mask(mask: super::ScanMask, film_mode: u16) -> Vec<u8> {
        wrt_mode_for_mask_and_feed(mask, film_mode, false)
    }

    /// WRT_MODE (0x3130, 16 bytes) with explicit [`ScanMask`] (`+0x04`), film-type word (`+0x06`),
    /// and `FrmDtc135` frame-advance mode (`+0x08`: `0` = auto optical border detect, `1` = fixed-pitch
    /// feed using `CY_AFC_FEED 0x3440` -> `Cy_Z35ModeInf.FixPls`) [CODE ScanMain 0x4483f5..0x4485a3, CYA25 0x020ac2].
    pub fn wrt_mode_for_mask_and_feed(mask: super::ScanMask, film_mode: u16, fixed_feed: bool) -> Vec<u8> {
        wrt_mode_for_carrier(1, mask, film_mode, fixed_feed)
    }

    /// WRT_MODE (0x3130, 16 bytes) for AFC (`carrier_kind = 1`) or MFC-10AR (`carrier_kind = 2`).
    pub fn wrt_mode_for_carrier(carrier_kind: u16, mask: super::ScanMask, film_mode: u16, fixed_feed: bool) -> Vec<u8> {
        let mut b = Builder::new(ids::oid::PC_SCANMAIN, ids::oid::GMB_MAIN);
        b.u16(mask.wrt_mode_mask_word_for_carrier(carrier_kind))
         .u16(film_mode)
         .u16(if carrier_kind == 2 || !fixed_feed { 0 } else { 1 })
         .u16(1)
         .u16(1)
         .u16(0);
        b.finish()
    }

    /// NoticeMask2Gmb / SK_B38A (0xb38a, 8 bytes): notifies `sk0` (0x3301) of active mask (`0x0001` = 135F, `0x0002` = 135H)
    /// [DATA vmware.log #90 + CODE ScanMain 0x44cc4f / 0x45ece0].
    pub fn sk_start_ind() -> Vec<u8> {
        sk_notice_mask(super::ScanMask::Full135)
    }

    /// NoticeMask2Gmb (0xb38a, 8 bytes) for a specific [`ScanMask`] [CODE ScanMain 0x44cc4f + 0x45ece0].
    pub fn sk_notice_mask(mask: super::ScanMask) -> Vec<u8> {
        sk_notice_mask_id(mask.gmb_mask_id())
    }

    /// NoticeMask2Gmb (0xb38a, 8 bytes) with explicit wire mask ID (`0x0001`/`0x0002` AFC, `0x0008`/`0x0009`/`0x000c`/... MFC).
    pub fn sk_notice_mask_id(mask_id: u16) -> Vec<u8> {
        let mut b = Builder::new(ids::oid::PC_SCANMAIN, 0x3301);
        b.u16(mask_id).u16(0);
        b.finish()
    }

    /// SK_B389 (0xb389, 4 bytes): pass-through indication to sk0 (0x3301) sent when stopping/idling engine (#194) [DATA + CODE ScanMain 0x43e813].
    pub fn sk_stop_ind() -> Vec<u8> {
        Builder::new(ids::oid::PC_SCANMAIN, 0x3301).finish()
    }

    /// RTSCAN_EXECUTION (0x3107, 40 bytes): starts real-time 121 x 181 (135F) strip scanning during film intake (#103) [DATA].
    pub fn rtscan_execution() -> Vec<u8> {
        rtscan_execution_for_mask(super::ScanMask::Full135)
    }

    /// RTSCAN_EXECUTION (0x3107, 40 bytes) for `Full135` (`4, 6, 121, 181`) or `Half135` (`4, 48, 121, 97`)
    /// with default film mode `1` (`ColorNeg`) [CODE ScanMain 0x457aa4..0x457ba4].
    pub fn rtscan_execution_for_mask(mask: super::ScanMask) -> Vec<u8> {
        rtscan_execution_for_mask_and_film(mask, 1)
    }

    /// RTSCAN_EXECUTION (0x3107, 40 bytes) with explicit [`ScanMask`] and firmware film mode at `+0x08`
    /// (`1 = ColorNeg`, `2 = ColorPos/Reversal`, `3 = BwNeg`). `PPC25` writes `+0x08` into `0x0031bfa2`
    /// and selects the positive vs negative `GSGB_inUpdateLUT` table accordingly [CODE PPC25 0x0006fc44].
    pub fn rtscan_execution_for_mask_and_film(mask: super::ScanMask, film_mode: u16) -> Vec<u8> {
        let mode = if film_mode == 0 { 1u32 } else { film_mode as u32 };
        let (x0, y0, w, h) = mask.rtscan_rect();
        let mut b = Builder::new(ids::oid::PC_SCANMAIN, ids::oid::GMB_MAIN);
        for word in [0x110u32, mode, x0, y0, w as u32, h as u32, 58, 7, 0] {
            b.u32(word);
        }
        b.finish()
    }

    /// AF_EXECUTION (0x3106, 28 bytes): auto-focus request sent after prescan completion (#185) [DATA].
    pub fn af_execution(frame: u32) -> Vec<u8> {
        af_execution_with_film_and_offset(frame, 1, 0)
    }

    /// AF_EXECUTION (0x3106, 28 bytes) with Menu `0441` focus offset in `0.01 mm` at `+0x18`
    /// and default film mode `1` (`ColorNeg`).
    pub fn af_execution_with_offset(frame: u32, focus_offset_001mm: i32) -> Vec<u8> {
        af_execution_with_film_and_offset(frame, 1, focus_offset_001mm)
    }

    /// AF_EXECUTION (0x3106, 28 bytes) with explicit firmware film mode at `+0x0c` (`1 = ColorNeg`,
    /// `2 = ColorPos/Reversal`, `3 = BwNeg`) and Menu `0441` focus offset at `+0x18`.
    /// `PPC25` writes `+0x0c` into global `0x0031bfa2` right before subsequent `FINESCAN_EXECUTION`
    /// commands read it [CODE PPC25 0x0006fb84].
    pub fn af_execution_with_film_and_offset(frame: u32, film_mode: u16, focus_offset_001mm: i32) -> Vec<u8> {
        let mode = if film_mode == 0 { 1u32 } else { film_mode as u32 };
        let mut b = Builder::new(ids::oid::PC_SCANMAIN, ids::oid::GMB_MAIN);
        b.u32(0x3a)
         .u32(0x0f)
         .u32(mode)
         .u32(frame)
         .u32(0)
         .i32(focus_offset_001mm);
        b.finish()
    }
}

#[cfg(test)]
mod tests {
    use super::{finescan, ScanMask};

    #[test]
    fn full_gate_and_standard_ccd_rects_respect_ppc25_bounds_and_alignment() {
        for mask in [ScanMask::Full135, ScanMask::Half135, ScanMask::XPan135] {
            for full_gate in [false, true] {
                let (x0, y0, w, h) = mask.finescan_ccd_rect_for(full_gate);
                assert!(x0 + w <= 2048, "{mask:?} full_gate={full_gate}: x0+w={} > 2048", x0 + w);
                assert!(y0 + h <= 1536, "{mask:?} full_gate={full_gate}: y0+h={} > 1536", y0 + h);
                assert_eq!(w % 24, 0, "{mask:?} full_gate={full_gate}: w={w} not divisible by 24");
                assert_eq!(h % 4, 0, "{mask:?} full_gate={full_gate}: h={h} not divisible by 4");
            }
        }
        assert_eq!(ScanMask::Full135.finescan_output_dims_for(2, true), (3646, 5470));
        assert_eq!(ScanMask::Half135.finescan_output_dims_for(2, true), (3550, 2574));
        assert_eq!(ScanMask::XPan135.finescan_output_dims_for(2, true), (3646, 5470));
        assert_eq!(ScanMask::Full135.finescan_output_dims(2), (3502, 5198));
        assert_eq!(ScanMask::Half135.finescan_output_dims(2), (3406, 2446));
        assert_eq!(ScanMask::XPan135.finescan_output_dims(2), (3502, 5198));

        let p = finescan::s2_with_mask_exp_shift_and_gate(
            ScanMask::Full135,
            1,
            2,
            [1000, 1000, 1000],
            0,
            0,
            true,
        );
        assert_eq!(finescan::ccd_dims_from_payload(&p), Some((1824, 1368)));
        let r = super::Reader { b: &p };
        assert_eq!(r.u32(finescan::F54), Some(3646));
        assert_eq!(r.u32(finescan::F58), Some(5470));
        assert_eq!(r.u32(finescan::F3C), Some(0));

        let p_af = finescan::s2_with_mask_exp_shift_gate_and_af(
            ScanMask::Full135,
            29,
            2,
            [1000, 1000, 1000],
            0,
            0,
            false,
            true,
        );
        let r_af = super::Reader { b: &p_af };
        assert_eq!(r_af.u32(finescan::F3C), Some(1));
        assert_eq!(r_af.u32(finescan::FRAME), Some(29));
    }

    #[test]
    fn carrier_aware_mfc_payloads() {
        assert_eq!(ScanMask::Full135.gmb_mask_id_for_carrier(1, None), 0x0001);
        assert_eq!(ScanMask::Half135.gmb_mask_id_for_carrier(1, None), 0x0002);
        assert_eq!(ScanMask::Full135.gmb_mask_id_for_carrier(2, Some(0x10)), 0x0008);
        assert_eq!(ScanMask::Half135.gmb_mask_id_for_carrier(2, Some(0x02)), 0x0009);
        assert_eq!(ScanMask::Full135.gmb_mask_id_for_carrier(2, Some(0x08)), 0x000c);
        assert_eq!(ScanMask::Full135.gmb_mask_id_for_carrier(2, Some(0x04)), 0x000e);
        assert_eq!(ScanMask::Full135.gmb_mask_id_for_carrier(2, Some(0x18)), 0x0017);
        assert_eq!(ScanMask::Half135.gmb_mask_id_for_carrier(2, None), 0x0009);
        assert_eq!(ScanMask::Full135.gmb_mask_id_for_carrier(2, None), 0x0008);

        assert_eq!(ScanMask::Full135.calibrate_mode_for_carrier(1), 1);
        assert_eq!(ScanMask::Half135.calibrate_mode_for_carrier(1), 3);
        assert_eq!(ScanMask::Full135.calibrate_mode_for_carrier(2), 2);
        assert_eq!(ScanMask::Half135.calibrate_mode_for_carrier(2), 2);

        let wm = super::s2::wrt_mode_for_carrier(2, ScanMask::Half135, 1, true);
        let r = super::Reader { b: &wm };
        assert_eq!(r.u16(0x04), Some(0x0000));
        assert_eq!(r.u16(0x06), Some(1));
        assert_eq!(r.u16(0x08), Some(0));

        let sk = super::s2::sk_notice_mask_id(0x000c);
        assert_eq!(sk, vec![0x31, 0x01, 0x33, 0x01, 0x00, 0x0c, 0x00, 0x00]);
    }
}
