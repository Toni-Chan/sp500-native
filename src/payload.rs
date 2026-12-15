//! EDB payload construction and host<->wire conversion.
//!
//! All application payloads begin with `u16 src_oid, u16 dst_oid` (big-endian), followed by
//! mostly u32 fields. [CODE] ScanMain FUN_0041d430 builds PRESCAN as {0x3101, 0x3201, u32...};
//! fw Gsgb_RcvSpReq_* read u32 at EDB+0x0c.. = payload+4..
//! Field widths per ec: `layouts.rs` (emulated from ScanMain swap dispatchers). [CODE]
use crate::layouts::{RECV_LAYOUTS, SEND_LAYOUTS};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Dir { ToScanner, FromScanner }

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
    pub const DEFAULT_MAGNI: u32 = 58; // 0x3a = (0.584 * 100)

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
    /// (`0` = off, `1` = on) [DATA vmware_recovery.log + CODE ScanMain 0x434be0].
    pub fn s2_135_with_exp(frame: u32, mode: u32, lightexp_rgb: [u32; 3], ice_mode: u32) -> Vec<u8> {
        let mode_bit: u32 = match mode { 0 => 0x0400, 1 => 0x0800, 2 => 0x1000, _ => 0x2000 };
        let mode_flags = mode_bit | 0x000f; // [CODE ScanMain 0x458f6b..0x459223]
        let (x0, y0, w, h) = (DEFAULT_CCD_X0, DEFAULT_CCD_Y0, DEFAULT_CCD_W, DEFAULT_CCD_H);
        let round_f64 = |v: f64| -> i32 { if v > 0.0 { (v + 0.5) as i32 } else { (v - 0.5) as i32 } };
        let cx = round_f64(1023.5 - x0 as f64); // [CODE ScanMain 0x45bc38]
        let cy_base = if mode == 0 { 1535.5 } else { 1536.0 }; // [CODE ScanMain 0x45bc4e / 0x45bc87]
        let cy = round_f64(cy_base - 2.0 * y0 as f64);
        let (out_w, out_h) = output_dims(mode, w, h);
        let ice = if ice_mode > 0 { 1u32 } else { 0u32 };
        let mut b = Builder::new(ids::oid::PC_SCANMAIN, ids::oid::GMB_MAIN);
        b.u32(1)             // +0x04 job_id
         .u32(frame)         // +0x08 frame (1..N)
         .u32(mode_flags)    // +0x0c 0x040f / 0x080f / 0x100f / 0x200f
         .i32(0)             // +0x10 shift/rotation (0)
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
         .u32(0)             // +0x3c per-frame AF flag (0 after 0x3106 AF)
         .u32(0)             // +0x40 offset table param (0)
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

    /// Verified 135 prescan geometry from Fujifilm S2 USB trace: 241 x 384 interleaved u16 LE RGB (10-bit values) [DATA].
    pub const DEFAULT_WIDTH: usize = 241;
    pub const DEFAULT_HEIGHT: usize = 384;
    pub const DEFAULT_BYTES: usize = DEFAULT_WIDTH * DEFAULT_HEIGHT * 6; // 555_264 = 0x87900

    /// Exact 64-byte PRESCAN_EXECUTION (0x310c) payload sent by Fujifilm S2 for a 135 strip [DATA vmware.log #152].
    pub fn s2_default_135() -> Vec<u8> {
        let mut b = Builder::new(ids::oid::PC_SCANMAIN, ids::oid::GMB_MAIN);
        for w in [
            0x0000_0207u32, // +0x04 job/cond[0]
            0x0000_0001,    // +0x08 cond[0x12]
            0x0000_0008,    // +0x0c cond[1]
            0x0000_0000,    // +0x10 cond[2]
            DEFAULT_WIDTH as u32,  // +0x14 width = 241 (0xf1)
            DEFAULT_HEIGHT as u32, // +0x18 height = 384 (0x180)
            0x0000_0094,    // +0x1c 148
            0x0000_001e,    // +0x20 30
            0x0000_06d8,    // +0x24 1752
            0x0000_0145,    // +0x28 325
            0x0000_000f,    // +0x2c mode_bits = 0x0f
            0x0000_023b,    // +0x30 571
            0x0000_001e,    // +0x34 30
            0x0000_038a,    // +0x38 906
            0x0000_0145,    // +0x3c 325
        ] {
            b.u32(w);
        }
        b.finish()
    }

    /// Read requested (width, height) from a 0x310c payload if non-zero and plausible.
    pub fn dims_from_payload(p: &[u8]) -> Option<(usize, usize)> {
        if p.len() < HEIGHT + 4 { return None; }
        let w = u32::from_be_bytes([p[WIDTH], p[WIDTH + 1], p[WIDTH + 2], p[WIDTH + 3]]) as usize;
        let h = u32::from_be_bytes([p[HEIGHT], p[HEIGHT + 1], p[HEIGHT + 2], p[HEIGHT + 3]]) as usize;
        if w > 0 && h > 0 && w <= 16_384 && h <= 16_384 { Some((w, h)) } else { None }
    }
}

/// Verified S2 helper payloads from `docs/VMWARE_LOG_TRACE_DECODED.md` [DATA].
pub mod s2 {
    use super::Builder;
    use crate::ids;

    /// WRT_MODE (0x3130, 16 bytes): sent with `mode = 0` before INITIALIZE (#65) and `mode = 1` before
    /// scanning (#99) [DATA vmware.log].
    pub fn wrt_mode(mode: u32) -> Vec<u8> {
        let mut b = Builder::new(ids::oid::PC_SCANMAIN, ids::oid::GMB_MAIN);
        b.u32(mode).u32(1).u16(1).u16(0);
        b.finish()
    }

    /// SK_B38A (0xb38a, 8 bytes): pass-through indication to sk0 (0x3301) sent right after INITIALIZE OK (#90) [DATA].
    pub fn sk_start_ind() -> Vec<u8> {
        let mut b = Builder::new(ids::oid::PC_SCANMAIN, 0x3301);
        b.u16(1).u16(0);
        b.finish()
    }

    /// SK_B389 (0xb389, 4 bytes): pass-through indication to sk0 (0x3301) sent when stopping/idling engine (#194) [DATA + CODE ScanMain 0x43e813].
    pub fn sk_stop_ind() -> Vec<u8> {
        Builder::new(ids::oid::PC_SCANMAIN, 0x3301).finish()
    }

    /// RTSCAN_EXECUTION (0x3107, 40 bytes): starts real-time 121 x 181 8-bit strip scanning during film intake (#103) [DATA].
    pub fn rtscan_execution() -> Vec<u8> {
        let mut b = Builder::new(ids::oid::PC_SCANMAIN, ids::oid::GMB_MAIN);
        for w in [0x110u32, 1, 4, 6, 121, 181, 58, 7, 0] {
            b.u32(w);
        }
        b.finish()
    }

    /// AF_EXECUTION (0x3106, 28 bytes): auto-focus request sent after prescan completion (#185) [DATA].
    pub fn af_execution(frame: u32) -> Vec<u8> {
        let mut b = Builder::new(ids::oid::PC_SCANMAIN, ids::oid::GMB_MAIN);
        for w in [0x3au32, 0x0f, 1, frame, 0, 0] {
            b.u32(w);
        }
        b.finish()
    }
}
