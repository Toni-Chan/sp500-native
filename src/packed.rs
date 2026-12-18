//! Scanner image block format as consumed by the legacy host (SCcore.dll).
//!
//! [CODE] SCcore.dll `doChidori_1plane` (0x10001000), helper FUN_10002980 (argument checks),
//! FUN_10003d30 / FUN_100030f0 (unpack):
//! * input "packinfo" = {ptr, xsize, ysize, dummysize, ichn}; ichn must be 4; xsize % 3 == 0.
//! * Each 32-bit word holds **three 10-bit samples**: bits 0-9, 10-19 and 20-29 (top 2 bits
//!   ignored, `& 0x3fffffff`). A row of one plane is `ceil((xsize-dummy)/3)` words.
//! * The 4 planes are consecutive. Plane 0 is unpacked separately as the 4th output channel
//!   (IR). Planes 3, 2, 1 become output channels 0, 1, 2 (reverse order).
//! * Output is u16 per sample holding 10-bit values; the honeycomb ("chidori") step then
//!   interpolates to `(xsize-dummy-1) x (2*ysize-1)`.
//! [ESTIMATE] Output channel 0 = R (so plane 1 = B, plane 2 = G, plane 3 = R, plane 0 = IR).
//! [ESTIMATE] Words arrive little-endian as the PC reads them natively. UNKNOWN whether DTM
//! delivers the block exactly in this form (verify with H5).
use crate::{Error, Result};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PackInfo { pub xsize: usize, pub ysize: usize, pub dummy: usize, pub planes: usize }

impl PackInfo {
    pub fn width(&self) -> usize { self.xsize - self.dummy }
    pub fn words_per_row(&self) -> usize { self.width().div_ceil(3) }
    pub fn plane_bytes(&self) -> usize { self.words_per_row() * 4 * self.ysize }
    pub fn total_bytes(&self) -> usize { self.plane_bytes() * self.planes }
}

/// Decoded frame: 10-bit codes, RGB interleaved + optional IR plane, on the honeycomb row grid
/// (no chidori interpolation; that is a later, separate step).
#[derive(Debug, Clone)]
pub struct Frame10 { pub w: usize, pub h: usize, pub rgb: Vec<u16>, pub ir: Option<Vec<u16>> }

impl Frame10 {
    /// Active 35mm image window inside a raw SP500 135 full-gate prescan (`241 x 384`):
    /// excludes the opaque metal carrier mask (left 0..10, right 229..240, top 0..27, bottom 354..383)
    /// and top/bottom carrier notches measured across real SP500 hardware prescans [DATA].
    /// Result `218 x 326` (aspect `1 : 1.495`) matches the `1751 x 2599` / `3502 x 5198` (`1 : 1.484`) fine scan
    /// cleanly even with +/-3 px carrier alignment tolerance.
    pub const PRESCAN_135_ACTIVE_RECT: (usize, usize, usize, usize) = (11, 28, 218, 326);
    /// Active 35mm half-frame image window inside a raw SP500 135H prescan (`241 x 212`):
    /// matches `STD_SCAN_RANGE` 22.50×16.10 mm inside 25.00×22.00 mm (`213 x 154`, aspect `1.383`
    /// matching `1703 x 1223` / `3406 x 2446` fine scans `1.392`) [CODE PARAM-NC100AY-135-Half.ini].
    pub const PRESCAN_135H_ACTIVE_RECT: (usize, usize, usize, usize) = (14, 29, 213, 154);

    /// True if this frame has the raw uncropped SP500 135 full-gate prescan geometry (`241 x 384`).
    pub fn is_raw_135_full_prescan(&self) -> bool {
        self.w == crate::payload::prescan::DEFAULT_WIDTH
            && self.h == crate::payload::prescan::DEFAULT_HEIGHT
            && self.rgb.len() >= self.w * self.h * 3
    }

    /// True if this frame has the raw uncropped SP500 135 half-frame prescan geometry (`241 x 212`).
    pub fn is_raw_135_half_prescan(&self) -> bool {
        self.w == crate::payload::prescan::HALF_WIDTH
            && self.h == crate::payload::prescan::HALF_HEIGHT
            && self.rgb.len() >= self.w * self.h * 3
    }

    /// True if this frame is a raw uncropped SP500 135 prescan (either `241 x 384` full or `241 x 212` half).
    pub fn is_raw_135_prescan(&self) -> bool {
        self.is_raw_135_full_prescan() || self.is_raw_135_half_prescan()
    }

    /// Crop a sub-rectangle `(x0, y0, cw, ch)` cleanly from this frame (clamped to bounds).
    pub fn crop(&self, x0: usize, y0: usize, cw: usize, ch: usize) -> Frame10 {
        let x0 = x0.min(self.w);
        let y0 = y0.min(self.h);
        let cw = cw.min(self.w - x0);
        let ch = ch.min(self.h - y0);
        let mut rgb = Vec::with_capacity(cw * ch * 3);
        let mut ir = self.ir.as_ref().map(|_| Vec::with_capacity(cw * ch));
        for y in y0..(y0 + ch) {
            let row = y * self.w;
            let src_start = (row + x0) * 3;
            let src_end = src_start + cw * 3;
            rgb.extend_from_slice(&self.rgb[src_start..src_end]);
            if let (Some(src_ir), Some(dst_ir)) = (self.ir.as_ref(), ir.as_mut()) {
                dst_ir.extend_from_slice(&src_ir[(row + x0)..(row + x0 + cw)]);
            }
        }
        Frame10 { w: cw, h: ch, rgb, ir }
    }

    /// For a raw SP500 135 prescan (`241 x 384` full or `241 x 212` half), crop to the
    /// metal-carrier-free active window (`218 x 326` full or `213 x 154` half) so preview
    /// tone/AWB/levels and `FineKoryo` match the fine scan 1:1.
    /// Other frame sizes (e.g. mock `300 x 200` or already-cropped frames) are returned unchanged.
    pub fn crop_135_prescan_active(&self) -> Frame10 {
        if self.is_raw_135_full_prescan() {
            let (x0, y0, cw, ch) = Self::PRESCAN_135_ACTIVE_RECT;
            self.crop(x0, y0, cw, ch)
        } else if self.is_raw_135_half_prescan() {
            let (x0, y0, cw, ch) = Self::PRESCAN_135H_ACTIVE_RECT;
            self.crop(x0, y0, cw, ch)
        } else {
            self.clone()
        }
    }
}

pub fn unpack_plane(buf: &[u8], pi: &PackInfo, plane: usize, le: bool) -> Vec<u16> {
    let (w, wpr) = (pi.width(), pi.words_per_row());
    let base = plane * pi.plane_bytes();
    let mut out = Vec::with_capacity(w * pi.ysize);
    for y in 0..pi.ysize {
        for x in 0..w {
            let wi = base + (y * wpr + x / 3) * 4;
            let b = [buf[wi], buf[wi + 1], buf[wi + 2], buf[wi + 3]];
            let word = if le { u32::from_le_bytes(b) } else { u32::from_be_bytes(b) } & 0x3fff_ffff;
            out.push(((word >> (10 * (x % 3))) & 0x3ff) as u16);
        }
    }
    out
}

pub fn unpack(buf: &[u8], pi: &PackInfo, le: bool) -> Result<Frame10> {
    if pi.planes != 4 && pi.planes != 3 { return Err(Error::BadHeader("planes must be 3 or 4")); }
    if buf.len() < pi.total_bytes() { return Err(Error::Short { need: pi.total_bytes(), got: buf.len() }); }
    let first_rgb = pi.planes - 3; // 1 when an IR plane leads
    let p: Vec<Vec<u16>> = (0..pi.planes).map(|i| unpack_plane(buf, pi, i, le)).collect();
    let n = pi.width() * pi.ysize;
    let mut rgb = vec![0u16; n * 3];
    for i in 0..n {
        rgb[i * 3] = p[first_rgb + 2][i];
        rgb[i * 3 + 1] = p[first_rgb + 1][i];
        rgb[i * 3 + 2] = p[first_rgb][i];
    }
    Ok(Frame10 { w: pi.width(), h: pi.ysize, rgb, ir: if pi.planes == 4 { Some(p[0].clone()) } else { None } })
}

/// Inverse of `unpack` (used by the mock and tests).
pub fn pack(f: &Frame10, pi: &PackInfo, le: bool) -> Vec<u8> {
    let mut out = vec![0u8; pi.total_bytes()];
    let wpr = pi.words_per_row();
    let first_rgb = pi.planes - 3;
    for plane in 0..pi.planes {
        for y in 0..pi.ysize {
            for wx in 0..wpr {
                let mut word = 0u32;
                for k in 0..3 {
                    let x = wx * 3 + k;
                    if x >= pi.width() { continue; }
                    let i = y * pi.width() + x;
                    let v = if plane < first_rgb { f.ir.as_ref().map(|ir| ir[i]).unwrap_or(0) } else { f.rgb[i * 3 + (2 - (plane - first_rgb))] };
                    word |= ((v & 0x3ff) as u32) << (10 * k);
                }
                let o = plane * pi.plane_bytes() + (y * wpr + wx) * 4;
                out[o..o + 4].copy_from_slice(&if le { word.to_le_bytes() } else { word.to_be_bytes() });
            }
        }
    }
    out
}

/// Unpack a raw interleaved 16-bit little-endian RGB image holding 10-bit codes (`0..=1023`), as delivered
/// over DTM EP 0x82 by real SP500 hardware for 0xb10e prescans (`241 x 384 x 6 = 555,264` bytes, no file
/// header) [DATA vmware.log Cycles 11 & 12].
pub fn unpack_u16le_rgb(buf: &[u8], w: usize, h: usize) -> Result<Frame10> {
    let need = w.checked_mul(h).and_then(|n| n.checked_mul(6)).ok_or(Error::BadHeader("image dimensions overflow"))?;
    if buf.len() < need { return Err(Error::Short { need, got: buf.len() }); }
    let n = w * h * 3;
    let mut rgb = Vec::with_capacity(n);
    for c in buf[..need].chunks_exact(2) {
        let v = u16::from_le_bytes([c[0], c[1]]);
        rgb.push(v.min(0x03ff));
    }
    Ok(Frame10 { w, h, rgb, ir: None })
}

/// Inverse of [`unpack_u16le_rgb`] (used by tests and real-wire mock mode).
pub fn pack_u16le_rgb(f: &Frame10) -> Vec<u8> {
    let mut out = Vec::with_capacity(f.w * f.h * 6);
    for &v in &f.rgb {
        out.extend_from_slice(&(v & 0x03ff).to_le_bytes());
    }
    out
}

/// IR dust & scratch removal strength (matching Frontier's Retouch / `conv_ir_level` presets:
/// Off / Low / Normal / High). Automatically bypassed for silver B&W film (`FilmType::BwNeg`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum IrScratchStrength {
    Off,
    Low,
    #[default]
    Normal,
    High,
}

impl IrScratchStrength {
    pub fn label(self) -> &'static str {
        match self {
            Self::Off => "Off",
            Self::Low => "Low",
            Self::Normal => "Normal",
            Self::High => "High",
        }
    }

    pub fn from_str_opt(s: &str) -> Option<Self> {
        match s.to_ascii_lowercase().as_str() {
            "off" | "0" | "none" | "no" => Some(Self::Off),
            "low" | "1" | "weak" => Some(Self::Low),
            "normal" | "2" | "std" | "med" | "medium" | "on" | "yes" => Some(Self::Normal),
            "high" | "3" | "strong" => Some(Self::High),
            _ => None,
        }
    }

    /// `(ir_delta_threshold_10bit, dilate_radius_px)` calibrated against real SP500 Plane 0 IR captures
    /// where film base vignetting spans ~+/-15 codes globally (nearly 0 locally after 19x19 background
    /// subtraction) and dust/scratches spike +14..+215 codes above local IR background [DATA].
    pub fn params(self) -> Option<(i32, usize)> {
        match self {
            Self::Off => None,
            Self::Low => Some((20, 1)),
            Self::Normal => Some((13, 1)),
            Self::High => Some((8, 2)),
        }
    }
}

/// Statistics reported by [`remove_dust_ir`].
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct IrCleanStats {
    pub detected_pixels: usize,
    pub total_pixels: usize,
    pub fraction_pct: f64,
}

/// 4-tap cubic interpolation filter `(-1, +9, +9, -1) / 16` clamped to 10-bit `[0, 1023]`,
/// matching `SCcore.dll` (`0x100037f5..0x1000381f`, `0x1000405a..0x10004085`).
#[inline]
fn cubic4_10bit(p0: u16, p1: u16, p2: u16, p3: u16) -> u16 {
    let v = (9 * (p1 as i32 + p2 as i32) - (p0 as i32 + p3 as i32)) >> 4;
    v.clamp(0, 0x03ff) as u16
}

/// Clean-room 1-plane honeycomb ("Chidori") reconstruction from raw CCD grid `(w, h)` to
/// square-pixel `(w - 1, 2*h - 1)` [CODE SCcore.dll `doChidori_1plane` 0x10003d30 / 0x100030f0].
///
/// The SP500 CCD sensor uses a 45° staggered honeycomb grid where even raw columns sit at
/// `(X = 2k, Y = 2r)` and odd raw columns sit half a raw row higher at `(X = 2k+1, Y = 2r-1)`.
/// Output pixel `(x, y)` sits at `(x + 0.5, y - 0.5)`. The 1-pixel outer border uses a 2-tap
/// average; the interior uses the 4-tap cubic kernel `(-1, +9, +9, -1) / 16` along the ±45°
/// honeycomb diagonals, preserving and interpolating the aligned IR plane when present.
pub fn chidori_1plane(f: &Frame10) -> Frame10 {
    if f.w < 2 || f.h < 2 { return f.clone(); }
    let w = f.w;
    let h = f.h;
    let ow = w - 1;
    let oh = h * 2 - 1;
    let mut rgb = vec![0u16; ow * oh * 3];
    let mut ir_out = f.ir.as_ref().map(|_| vec![0u16; ow * oh]);
    let can_cubic = w >= 4 && h >= 3;

    for y in 0..oh {
        let row_border = y == 0 || y == oh - 1 || !can_cubic;
        let r_e = y >> 1;
        let r_o = (y + 1) >> 1;
        for x in 0..ow {
            let oi = y * ow + x;
            let o = oi * 3;
            if row_border || x == 0 || x == ow - 1 {
                let r0 = if (x & 1) == 0 { r_e } else { r_o };
                let r1 = if ((x + 1) & 1) == 0 { r_e } else { r_o };
                let p0 = r0 * w + x;
                let p1 = r1 * w + x + 1;
                for c in 0..3 {
                    rgb[o + c] = ((f.rgb[p0 * 3 + c] as u32 + f.rgb[p1 * 3 + c] as u32) >> 1).min(0x03ff) as u16;
                }
                if let (Some(ir_in), Some(ir_o)) = (f.ir.as_ref(), ir_out.as_mut()) {
                    ir_o[oi] = ((ir_in[p0] as u32 + ir_in[p1] as u32) >> 1).min(0x03ff) as u16;
                }
            } else {
                let (i0, i1, i2, i3) = if (y & 1) == 1 {
                    let r = y >> 1;
                    if (x & 1) == 1 {
                        ((r + 1) * w + (x - 1), (r + 1) * w + x, r * w + (x + 1), r * w + (x + 2))
                    } else {
                        (r * w + (x - 1), r * w + x, (r + 1) * w + (x + 1), (r + 1) * w + (x + 2))
                    }
                } else {
                    let r = (y >> 1) - 1;
                    if (x & 1) == 1 {
                        (r * w + (x - 1), (r + 1) * w + x, (r + 1) * w + (x + 1), (r + 2) * w + (x + 2))
                    } else {
                        ((r + 2) * w + (x - 1), (r + 1) * w + x, (r + 1) * w + (x + 1), r * w + (x + 2))
                    }
                };
                for c in 0..3 {
                    rgb[o + c] = cubic4_10bit(
                        f.rgb[i0 * 3 + c],
                        f.rgb[i1 * 3 + c],
                        f.rgb[i2 * 3 + c],
                        f.rgb[i3 * 3 + c],
                    );
                }
                if let (Some(ir_in), Some(ir_o)) = (f.ir.as_ref(), ir_out.as_mut()) {
                    ir_o[oi] = cubic4_10bit(ir_in[i0], ir_in[i1], ir_in[i2], ir_in[i3]);
                }
            }
        }
    }
    Frame10 { w: ow, h: oh, rgb, ir: ir_out }
}

/// Clean-room 2-shot honeycomb ("Chidori") reconstruction from 2 piezo-shifted CCD shots `(w, h)` to
/// square-pixel `(w - 1, 2 * h)` with zero spatial interpolation (every checkerboard site is directly
/// sampled by shot 0 or shot 1) [CODE SCcore.dll `doChidori_2plane_to_1plane` 0x100013f2 / 0x10002090].
pub fn chidori_2plane_to_1plane(s0: &Frame10, s1: &Frame10) -> Frame10 {
    let (w, h) = (s0.w.min(s1.w), s0.h.min(s1.h));
    if w < 2 || h < 1 { return chidori_1plane(s0); }
    let ow = w - 1;
    let oh = h * 2;
    // [CODE SCcore.dll 0x100013f2..0x10001425 RGB, 0x10001507..0x10001565 IR]:
    // `doChidori_2plane_to_1plane` passes (arg0 = Shot 1, arg1 = Shot 0) because Shot 1 is
    // piezo-shifted left by 1 output column; `shot_lut = [0, 1, 1, 0]` therefore selects [s1, s0].
    let shots = [s1, s0];
    let shot_lut: [usize; 4] = [0, 1, 1, 0];
    let dx_lut: [usize; 4] = [1, 0, 0, 1];
    let has_ir = s0.ir.is_some() && s1.ir.is_some();
    let mut rgb = vec![0u16; ow * oh * 3];
    let mut ir_out = if has_ir { Some(vec![0u16; ow * oh]) } else { None };
    for y in 0..oh {
        let sy = y >> 1;
        let y_odd = (y & 1) << 1;
        for x in 0..ow {
            let idx = y_odd | (x & 1);
            let src = shots[shot_lut[idx]];
            let sx = x + dx_lut[idx];
            let si = (sy * src.w + sx) * 3;
            let oi = (y * ow + x) * 3;
            rgb[oi] = src.rgb[si];
            rgb[oi + 1] = src.rgb[si + 1];
            rgb[oi + 2] = src.rgb[si + 2];
            if let (Some(ir_s), Some(ir_o)) = (src.ir.as_ref(), ir_out.as_mut()) {
                ir_o[y * ow + x] = ir_s[sy * src.w + sx];
            }
        }
    }
    Frame10 { w: ow, h: oh, rgb, ir: ir_out }
}

/// Clean-room 4-shot honeycomb ("Chidori") reconstruction from 4 piezo-shifted CCD shots `(w, h)` into
/// the two staggered half-pixel grids:
/// - **Plane A**: `(w - 1) x (2 * h)` from shots `{1, 3}`
/// - **Plane B**: `w x (2 * h - 1)` from shots `{0, 2}`
/// Both planes retain their pixel-locked IR channel so [`remove_dust_ir`] can run on each plane before
/// [`compose_2plane`] [CODE SCcore.dll `doChidori_4plane_to_2plane` 0x10001778 / 0x1000240c + ScanMain 0x45fe62..0x460800].
pub fn chidori_4plane_to_2plane(shots: &[&Frame10; 4]) -> (Frame10, Frame10) {
    let w = shots.iter().map(|s| s.w).min().unwrap_or(0);
    let h = shots.iter().map(|s| s.h).min().unwrap_or(0);
    if w < 2 || h < 2 {
        let a = chidori_1plane(shots[0]);
        return (a.clone(), a);
    }
    let has_ir = shots.iter().all(|s| s.ir.is_some());

    // [CODE SCcore.dll 0x10001778..0x100017de RGB, 0x10001917..0x100019af IR]:
    // `SCcore.dll` passes ptr = [Shot 1, Shot 0, Shot 3, Shot 2].
    // Plane A: (w - 1) x (2 * h) from ptr [0, 2, 2, 0] = shots [1, 3, 3, 1], dx=[1, 0, 0, 1], dy=[0, 0, 0, 0]
    let (wa, ha) = (w - 1, h * 2);
    let mut rgb_a = vec![0u16; wa * ha * 3];
    let mut ir_a = if has_ir { Some(vec![0u16; wa * ha]) } else { None };
    let shot_a: [usize; 4] = [1, 3, 3, 1];
    let dx_a: [usize; 4] = [1, 0, 0, 1];
    for y in 0..ha {
        let sy = y >> 1;
        let y_odd = (y & 1) << 1;
        for x in 0..wa {
            let idx = y_odd | (x & 1);
            let src = shots[shot_a[idx]];
            let sx = x + dx_a[idx];
            let si = (sy * src.w + sx) * 3;
            let oi = (y * wa + x) * 3;
            rgb_a[oi] = src.rgb[si];
            rgb_a[oi + 1] = src.rgb[si + 1];
            rgb_a[oi + 2] = src.rgb[si + 2];
            if let (Some(ir_s), Some(ir_o)) = (src.ir.as_ref(), ir_a.as_mut()) {
                ir_o[y * wa + x] = ir_s[sy * src.w + sx];
            }
        }
    }

    // Plane B: w x (2 * h - 1) from ptr [1, 3, 3, 1] = shots [0, 2, 2, 0], dx=[0, 0, 0, 0], dy=[0, 0, 0, 1]
    let (wb, hb) = (w, h * 2 - 1);
    let mut rgb_b = vec![0u16; wb * hb * 3];
    let mut ir_b = if has_ir { Some(vec![0u16; wb * hb]) } else { None };
    let shot_b: [usize; 4] = [0, 2, 2, 0];
    let dy_b: [usize; 4] = [0, 0, 0, 1];
    for y in 0..hb {
        let sy0 = y >> 1;
        let y_odd = (y & 1) << 1;
        for x in 0..wb {
            let idx = y_odd | (x & 1);
            let src = shots[shot_b[idx]];
            let sy = (sy0 + dy_b[idx]).min(src.h - 1);
            let si = (sy * src.w + x) * 3;
            let oi = (y * wb + x) * 3;
            rgb_b[oi] = src.rgb[si];
            rgb_b[oi + 1] = src.rgb[si + 1];
            rgb_b[oi + 2] = src.rgb[si + 2];
            if let (Some(ir_s), Some(ir_o)) = (src.ir.as_ref(), ir_b.as_mut()) {
                ir_o[y * wb + x] = ir_s[sy * src.w + x];
            }
        }
    }

    (
        Frame10 { w: wa, h: ha, rgb: rgb_a, ir: ir_a },
        Frame10 { w: wb, h: hb, rgb: rgb_b, ir: ir_b },
    )
}

/// Clean-room 2-plane super-resolution composition (`doCompose`) combining Plane A `(w - 1) x (2 * h)`
/// and Plane B `w x (2 * h - 1)` onto the `(2*w - 2) x (4*h - 2)` rectilinear Mode 2 output grid
/// [CODE SCcore.dll `doCompose` 0x10003e4c + border `0x10001ce8` + interior `0x10003f40`].
///
/// The 1-pixel outer border uses the 2-tap average `(A + B) >> 1`; the entire interior applies the
/// 4-tap cubic filter `(-1, +9, +9, -1) / 16` along the ±45° diagonals through Plane A
/// `(2*ax + 1, 2*ay)` and Plane B `(2*bx, 2*by + 1)`.
pub fn compose_2plane(plane_a: &Frame10, plane_b: &Frame10) -> Frame10 {
    let ow = plane_a.w * 2;
    let oh = plane_b.h * 2;
    if ow == 0 || oh == 0 || plane_b.w < plane_a.w + 1 || plane_a.h < plane_b.h + 1 {
        return plane_a.clone();
    }
    let wa = plane_a.w;
    let wb = plane_b.w;
    let can_cubic = wa >= 2 && plane_b.h >= 2;
    let mut rgb = vec![0u16; ow * oh * 3];
    for y in 0..oh {
        let row_border = y == 0 || y == oh - 1 || !can_cubic;
        let k = y >> 1;
        for x in 0..ow {
            let j = x >> 1;
            let io = (y * ow + x) * 3;
            if row_border || x == 0 || x == ow - 1 {
                let ay = k + (y & 1);
                let by = k;
                let ax = j;
                let bx = j + (x & 1);
                let ia = (ay * wa + ax) * 3;
                let ib = (by * wb + bx) * 3;
                for c in 0..3 {
                    rgb[io + c] = ((plane_a.rgb[ia + c] as u32 + plane_b.rgb[ib + c] as u32) >> 1) as u16;
                }
            } else {
                match (y & 1, x & 1) {
                    (1, 1) => {
                        let i0 = (k * wa + (j + 1)) * 3;
                        let i1 = (k * wb + (j + 1)) * 3;
                        let i2 = ((k + 1) * wa + j) * 3;
                        let i3 = ((k + 1) * wb + j) * 3;
                        for c in 0..3 {
                            rgb[io + c] = cubic4_10bit(
                                plane_a.rgb[i0 + c],
                                plane_b.rgb[i1 + c],
                                plane_a.rgb[i2 + c],
                                plane_b.rgb[i3 + c],
                            );
                        }
                    }
                    (1, 0) => {
                        let i0 = (k * wa + (j - 1)) * 3;
                        let i1 = (k * wb + j) * 3;
                        let i2 = ((k + 1) * wa + j) * 3;
                        let i3 = ((k + 1) * wb + (j + 1)) * 3;
                        for c in 0..3 {
                            rgb[io + c] = cubic4_10bit(
                                plane_a.rgb[i0 + c],
                                plane_b.rgb[i1 + c],
                                plane_a.rgb[i2 + c],
                                plane_b.rgb[i3 + c],
                            );
                        }
                    }
                    (0, 1) => {
                        let i0 = ((k - 1) * wb + j) * 3;
                        let i1 = (k * wa + j) * 3;
                        let i2 = (k * wb + (j + 1)) * 3;
                        let i3 = ((k + 1) * wa + (j + 1)) * 3;
                        for c in 0..3 {
                            rgb[io + c] = cubic4_10bit(
                                plane_b.rgb[i0 + c],
                                plane_a.rgb[i1 + c],
                                plane_b.rgb[i2 + c],
                                plane_a.rgb[i3 + c],
                            );
                        }
                    }
                    _ => {
                        let i0 = ((k - 1) * wb + (j + 1)) * 3;
                        let i1 = (k * wa + j) * 3;
                        let i2 = (k * wb + j) * 3;
                        let i3 = ((k + 1) * wa + (j - 1)) * 3;
                        for c in 0..3 {
                            rgb[io + c] = cubic4_10bit(
                                plane_b.rgb[i0 + c],
                                plane_a.rgb[i1 + c],
                                plane_b.rgb[i2 + c],
                                plane_a.rgb[i3 + c],
                            );
                        }
                    }
                }
            }
        }
    }
    Frame10 { w: ow, h: oh, rgb, ir: None }
}

/// Clean-room infrared dust & scratch removal (`SCcore!doScratch` equivalent).
///
/// Uses the pixel-locked SP500 Plane 0 IR channel (10-bit log density, where dust and scratches
/// appear as positive density spikes above the smooth film-base IR background) to detect defects
/// and smoothly inpaint only the affected RGB pixels via iterative neighbor diffusion.
pub fn remove_dust_ir(frame: &mut Frame10, strength: IrScratchStrength) -> IrCleanStats {
    let total = frame.w * frame.h;
    let (Some((thresh, dilate_r)), Some(ir)) = (strength.params(), frame.ir.as_ref()) else {
        return IrCleanStats { detected_pixels: 0, total_pixels: total, fraction_pct: 0.0 };
    };
    let (w, h) = (frame.w, frame.h);
    if w < 5 || h < 5 || ir.len() < total || frame.rgb.len() < total * 3 {
        return IrCleanStats { detected_pixels: 0, total_pixels: total, fraction_pct: 0.0 };
    }

    // 1. Separable box-mean local IR background (radius = 9 -> 19x19 window), O(1) per pixel.
    //    To prevent large dust blobs from pulling up the local background, run a 2-pass robust
    //    background: first compute box-mean, clip positive spikes above bg0 + thresh/2, then re-smooth.
    let box_mean = |src: &[u16], r: usize| -> Vec<u16> {
        let mut tmp = vec![0u32; total];
        for y in 0..h {
            let row = y * w;
            let mut sum = 0u32;
            let mut cnt = 0u32;
            for x in 0..=r.min(w - 1) {
                sum += src[row + x] as u32;
                cnt += 1;
            }
            for x in 0..w {
                tmp[row + x] = (sum + cnt / 2) / cnt;
                if x + r + 1 < w {
                    sum += src[row + x + r + 1] as u32;
                    cnt += 1;
                }
                if x >= r {
                    sum -= src[row + x - r] as u32;
                    cnt -= 1;
                }
            }
        }
        let mut out = vec![0u16; total];
        for x in 0..w {
            let mut sum = 0u32;
            let mut cnt = 0u32;
            for y in 0..=r.min(h - 1) {
                sum += tmp[y * w + x];
                cnt += 1;
            }
            for y in 0..h {
                out[y * w + x] = ((sum + cnt / 2) / cnt).min(1023) as u16;
                if y + r + 1 < h {
                    sum += tmp[(y + r + 1) * w + x];
                    cnt += 1;
                }
                if y >= r {
                    sum -= tmp[(y - r) * w + x];
                    cnt -= 1;
                }
            }
        }
        out
    };

    let bg0 = box_mean(ir, 9);
    let clipped: Vec<u16> = ir.iter().zip(&bg0).map(|(&v, &b)| {
        let cap = (b as i32 + thresh / 2).clamp(0, 1023) as u16;
        v.min(cap)
    }).collect();
    let bg = box_mean(&clipped, 9);

    // 2. Threshold positive IR density spikes (ignore outer 2-pixel border where carrier mask sits).
    let mut raw_mask = vec![0u8; total];
    let mut raw_hits = 0usize;
    for y in 2..(h - 2) {
        let row = y * w;
        for x in 2..(w - 2) {
            let p = row + x;
            let delta = ir[p] as i32 - bg[p] as i32;
            if delta > thresh {
                raw_mask[p] = 1;
                raw_hits += 1;
            }
        }
    }
    if raw_hits == 0 {
        return IrCleanStats { detected_pixels: 0, total_pixels: total, fraction_pct: 0.0 };
    }

    // Safety valve: if > 12% of the entire frame triggered (e.g. silver B&W film scanned as color neg),
    // abort dust removal so image detail is never destroyed.
    if raw_hits * 100 > total * 12 {
        return IrCleanStats { detected_pixels: 0, total_pixels: total, fraction_pct: 0.0 };
    }

    // 3. Dilate mask by `dilate_r` to cover soft optical dust halos.
    let mut mask = vec![0u8; total];
    let mut detected = 0usize;
    let dr = dilate_r as isize;
    for y in 0..h {
        for x in 0..w {
            if raw_mask[y * w + x] != 0 {
                let y0 = (y as isize - dr).max(0) as usize;
                let y1 = (y as isize + dr).min((h - 1) as isize) as usize;
                let x0 = (x as isize - dr).max(0) as usize;
                let x1 = (x as isize + dr).min((w - 1) as isize) as usize;
                for yy in y0..=y1 {
                    let rbase = yy * w;
                    for xx in x0..=x1 {
                        if mask[rbase + xx] == 0 {
                            mask[rbase + xx] = 1;
                            detected += 1;
                        }
                    }
                }
            }
        }
    }

    // 4. Iterative inward neighbor inpainting (clean boundary pixels fill masked interior in waves).
    //    State: 0 = clean/filled, 1 = still masked.
    let mut pending: Vec<usize> = Vec::with_capacity(detected);
    for (p, &m) in mask.iter().enumerate() {
        if m != 0 {
            pending.push(p);
        }
    }
    let mut next_pending: Vec<usize> = Vec::with_capacity(pending.len());
    let mut updates: Vec<(usize, [u16; 3])> = Vec::with_capacity(pending.len());
    // 8-connected offsets with cardinal weight 2, diagonal weight 1
    const OFFSETS: [(isize, isize, u32); 8] = [
        (-1, 0, 2), (1, 0, 2), (0, -1, 2), (0, 1, 2),
        (-1, -1, 1), (1, -1, 1), (-1, 1, 1), (1, 1, 1),
    ];

    for _pass in 0..24 {
        if pending.is_empty() {
            break;
        }
        next_pending.clear();
        updates.clear();
        for &p in &pending {
            let x = (p % w) as isize;
            let y = (p / w) as isize;
            let mut sum = [0u32; 3];
            let mut wsum = 0u32;
            for &(dx, dy, wt) in &OFFSETS {
                let nx = x + dx;
                let ny = y + dy;
                if nx >= 0 && nx < w as isize && ny >= 0 && ny < h as isize {
                    let np = ny as usize * w + nx as usize;
                    if mask[np] == 0 {
                        let rgb_i = np * 3;
                        sum[0] += frame.rgb[rgb_i] as u32 * wt;
                        sum[1] += frame.rgb[rgb_i + 1] as u32 * wt;
                        sum[2] += frame.rgb[rgb_i + 2] as u32 * wt;
                        wsum += wt;
                    }
                }
            }
            if wsum > 0 {
                let half = wsum / 2;
                updates.push((p, [
                    ((sum[0] + half) / wsum).min(1023) as u16,
                    ((sum[1] + half) / wsum).min(1023) as u16,
                    ((sum[2] + half) / wsum).min(1023) as u16,
                ]));
            } else {
                next_pending.push(p);
            }
        }
        if updates.is_empty() {
            break;
        }
        for &(p, rgb_val) in &updates {
            let i = p * 3;
            frame.rgb[i] = rgb_val[0];
            frame.rgb[i + 1] = rgb_val[1];
            frame.rgb[i + 2] = rgb_val[2];
            mask[p] = 0;
        }
        std::mem::swap(&mut pending, &mut next_pending);
    }

    IrCleanStats {
        detected_pixels: detected,
        total_pixels: total,
        fraction_pct: (detected as f64 / total as f64) * 100.0,
    }
}

/// Unpack a real-hardware 4-plane 3x10-bit packed fine-scan Image block for any scan mode
/// (`0` = 1-shot, `1` = 2-shot, `2` = 4-shot, `3` = 8-shot), run honeycomb reconstruction
/// (`chidori_1plane` / `chidori_2plane_to_1plane` / `chidori_4plane_to_2plane`), apply optional
/// IR dust & scratch removal **before** `compose_2plane` (matching `ScanMain` + `SCcore.dll`),
/// and return `(frame, ir_stats)`.
pub fn unpack_finescan(
    buf: &[u8],
    ccd_w: usize,
    ccd_h: usize,
    mode: u32,
    ir_strength: IrScratchStrength,
    le: bool,
) -> Result<(Frame10, IrCleanStats)> {
    let pi = PackInfo { xsize: ccd_w, ysize: ccd_h, dummy: 0, planes: 4 };
    let shot_bytes = pi.total_bytes();
    if shot_bytes == 0 || buf.len() < shot_bytes {
        return Err(Error::Short { need: shot_bytes, got: buf.len() });
    }
    let avail_shots = buf.len() / shot_bytes;

    if mode >= 2 && avail_shots >= 4 {
        let s0 = unpack(&buf[0..shot_bytes], &pi, le)?;
        let s1 = unpack(&buf[shot_bytes..2 * shot_bytes], &pi, le)?;
        let s2 = unpack(&buf[2 * shot_bytes..3 * shot_bytes], &pi, le)?;
        let s3 = unpack(&buf[3 * shot_bytes..4 * shot_bytes], &pi, le)?;
        let (mut pa, mut pb) = chidori_4plane_to_2plane(&[&s0, &s1, &s2, &s3]);
        // Exact ScanMain order (0x460757 + 0x4607fb): run IR scratch removal on Plane A & Plane B BEFORE doCompose!
        let st_a = remove_dust_ir(&mut pa, ir_strength);
        let st_b = remove_dust_ir(&mut pb, ir_strength);
        let tot = st_a.total_pixels + st_b.total_pixels;
        let det = st_a.detected_pixels + st_b.detected_pixels;
        let stats = IrCleanStats {
            detected_pixels: det,
            total_pixels: tot,
            fraction_pct: if tot > 0 { det as f64 / tot as f64 * 100.0 } else { 0.0 },
        };
        Ok((compose_2plane(&pa, &pb), stats))
    } else if mode == 1 && avail_shots >= 2 {
        let s0 = unpack(&buf[0..shot_bytes], &pi, le)?;
        let s1 = unpack(&buf[shot_bytes..2 * shot_bytes], &pi, le)?;
        let mut f = chidori_2plane_to_1plane(&s0, &s1);
        let stats = remove_dust_ir(&mut f, ir_strength);
        Ok((f, stats))
    } else {
        let s0 = unpack(&buf[0..shot_bytes], &pi, le)?;
        let mut f = chidori_1plane(&s0);
        let stats = remove_dust_ir(&mut f, ir_strength);
        Ok((f, stats))
    }
}

/// Unpack shot 0 of a real-hardware 4-plane 3x10-bit packed fine-scan Image block (`ceil(ccd_w/3) * ccd_h * 16`
/// bytes per shot) and reconstruct square pixels `(ccd_w - 1) x (2*ccd_h - 1)` [CODE ScanMain 0x435ab2 + SCcore.dll].
pub fn unpack_finescan_shot0(buf: &[u8], ccd_w: usize, ccd_h: usize, le: bool) -> Result<Frame10> {
    let (f, _) = unpack_finescan(buf, ccd_w, ccd_h, 0, IrScratchStrength::Off, le)?;
    Ok(f)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn flat_shot(w: usize, h: usize, rgb_val: [u16; 3], ir_val: u16) -> Frame10 {
        let mut rgb = Vec::with_capacity(w * h * 3);
        for _ in 0..(w * h) {
            rgb.extend_from_slice(&rgb_val);
        }
        Frame10 { w, h, rgb, ir: Some(vec![ir_val; w * h]) }
    }

    #[test]
    fn mode1_and_mode2_dimensions_match_scanmain_output_dims() {
        let (cw, ch) = (12, 8);
        let s0 = flat_shot(cw, ch, [200, 300, 400], 340);
        let s1 = flat_shot(cw, ch, [200, 300, 400], 340);
        let s2 = flat_shot(cw, ch, [200, 300, 400], 340);
        let s3 = flat_shot(cw, ch, [200, 300, 400], 340);

        let m0 = chidori_1plane(&s0);
        assert_eq!((m0.w, m0.h), (cw - 1, ch * 2 - 1));
        assert!(m0.ir.is_some());

        let m1 = chidori_2plane_to_1plane(&s0, &s1);
        assert_eq!((m1.w, m1.h), (cw - 1, ch * 2));
        assert!(m1.ir.is_some());

        let (pa, pb) = chidori_4plane_to_2plane(&[&s0, &s1, &s2, &s3]);
        assert_eq!((pa.w, pa.h), (cw - 1, ch * 2));
        assert_eq!((pb.w, pb.h), (cw, ch * 2 - 1));
        assert!(pa.ir.is_some() && pb.ir.is_some());

        let comp = compose_2plane(&pa, &pb);
        assert_eq!((comp.w, comp.h), (cw * 2 - 2, ch * 4 - 2));
        assert_eq!(&comp.rgb[0..3], &[200, 300, 400]);
    }

    #[test]
    fn mode0_honeycomb_cubic_reconstructs_linear_ramp_isotropically() {
        let (w, h) = (12, 10);
        let ramp = |x: i32, y: i32| -> u16 { (100 + 8 * x + 5 * y).clamp(0, 1023) as u16 };
        let mut rgb = vec![0u16; w * h * 3];
        let mut ir = vec![0u16; w * h];
        for r in 0..h {
            for c in 0..w {
                // Physical SP500 CCD honeycomb coords: even col -> (2k, 2r), odd col -> (2k+1, 2r-1)
                let px = c as i32;
                let py = 2 * r as i32 - (c as i32 & 1);
                let v = ramp(px, py);
                let i = (r * w + c) * 3;
                rgb[i] = v; rgb[i + 1] = v; rgb[i + 2] = v;
                ir[r * w + c] = v;
            }
        }
        let f = Frame10 { w, h, rgb, ir: Some(ir) };
        let out = chidori_1plane(&f);
        assert_eq!((out.w, out.h), (w - 1, h * 2 - 1));
        for y in 1..(out.h - 1) {
            for x in 1..(out.w - 1) {
                // Output (x, y) sits at (x + 0.5, y - 0.5)
                let expect = ((200 + 8 * (2 * x as i32 + 1) + 5 * (2 * y as i32 - 1)) / 2) as i32;
                let got = out.rgb[(y * out.w + x) * 3] as i32;
                assert!((got - expect).abs() <= 1, "m0 ({x},{y}) got={got} expect={expect}");
                let got_ir = out.ir.as_ref().unwrap()[y * out.w + x] as i32;
                assert_eq!(got_ir, got);
            }
        }
    }

    #[test]
    fn mode1_piezo_shot_order_is_monotonic_without_sawtooth() {
        let (w, h) = (12, 8);
        let ramp = |x: i32, y: i32| -> u16 { (100 + 8 * x + 5 * y).clamp(0, 1023) as u16 };
        let make = |dx: i32| {
            let mut rgb = vec![0u16; w * h * 3];
            let mut ir = vec![0u16; w * h];
            for sy in 0..h {
                for sx in 0..w {
                    // For Mode 1: s0 puts even col at (x, y_odd) and odd col at (x, y_even);
                    // s1 is piezo-shifted left by 1 col.
                    let px = sx as i32 + dx;
                    let py = 2 * sy as i32 + (1 - (sx as i32 & 1));
                    let v = ramp(px, py);
                    let i = (sy * w + sx) * 3;
                    rgb[i] = v; rgb[i + 1] = v; rgb[i + 2] = v;
                    ir[sy * w + sx] = v;
                }
            }
            Frame10 { w, h, rgb, ir: Some(ir) }
        };
        let s0 = make(0);
        let s1 = make(-1);
        let out = chidori_2plane_to_1plane(&s0, &s1);
        assert_eq!((out.w, out.h), (w - 1, h * 2));
        for y in 0..out.h {
            for x in 0..out.w {
                let expect = ramp(x as i32, y as i32);
                let got = out.rgb[(y * out.w + x) * 3];
                assert_eq!(got, expect, "m1 ({x},{y}) got={got} expect={expect}");
                assert_eq!(out.ir.as_ref().unwrap()[y * out.w + x], expect);
            }
        }
    }

    #[test]
    fn mode2_4shot_diamond_and_compose_reconstruct_linear_ramp() {
        let (w, h) = (10, 8);
        let ramp = |x: i32, y: i32| -> u16 { (120 + 6 * x + 4 * y).clamp(0, 1023) as u16 };
        let sample_shot = |shot_id: usize| {
            let mut rgb = vec![0u16; w * h * 3];
            let mut ir = vec![0u16; w * h];
            for sy in 0..h {
                for sx in 0..w {
                    let (px, py) = match shot_id {
                        0 => (2 * sx as i32, 4 * sy as i32 + 1 - 2 * (sx as i32 & 1)),
                        1 => (2 * sx as i32 - 1, 4 * sy as i32 + 2 - 2 * (sx as i32 & 1)),
                        2 => (2 * sx as i32, 4 * sy as i32 + 3 - 2 * (sx as i32 & 1)),
                        _ => (2 * sx as i32 + 1, 4 * sy as i32 + 2 - 2 * (sx as i32 & 1)),
                    };
                    let v = ramp(px, py);
                    let i = (sy * w + sx) * 3;
                    rgb[i] = v; rgb[i + 1] = v; rgb[i + 2] = v;
                    ir[sy * w + sx] = v;
                }
            }
            Frame10 { w, h, rgb, ir: Some(ir) }
        };
        let s0 = sample_shot(0);
        let s1 = sample_shot(1);
        let s2 = sample_shot(2);
        let s3 = sample_shot(3);
        let (pa, pb) = chidori_4plane_to_2plane(&[&s0, &s1, &s2, &s3]);
        // Plane A (ay, ax) sits at (2*ax+1, 2*ay); Plane B (by, bx) sits at (2*bx, 2*by+1)
        for ay in 0..pa.h {
            for ax in 0..pa.w {
                let expect = ramp(2 * ax as i32 + 1, 2 * ay as i32);
                let got = pa.rgb[(ay * pa.w + ax) * 3];
                assert_eq!(got, expect, "pa ({ax},{ay}) got={got} expect={expect}");
            }
        }
        for by in 0..pb.h {
            for bx in 0..pb.w {
                let expect = ramp(2 * bx as i32, 2 * by as i32 + 1);
                let got = pb.rgb[(by * pb.w + bx) * 3];
                assert_eq!(got, expect, "pb ({bx},{by}) got={got} expect={expect}");
            }
        }
        let comp = compose_2plane(&pa, &pb);
        assert_eq!((comp.w, comp.h), (w * 2 - 2, h * 4 - 2));
        for y in 1..(comp.h - 1) {
            for x in 1..(comp.w - 1) {
                // Output (x, y) sits at (x + 0.5, y + 0.5)
                let expect = ((240 + 6 * (2 * x as i32 + 1) + 4 * (2 * y as i32 + 1)) / 2) as i32;
                let got = comp.rgb[(y * comp.w + x) * 3] as i32;
                assert!((got - expect).abs() <= 1, "comp ({x},{y}) got={got} expect={expect}");
            }
        }
    }

    #[test]
    fn honeycomb_edge_case_small_sizes_do_not_panic() {
        for (w, h) in [(2, 2), (3, 2), (4, 3), (5, 3)] {
            let s0 = flat_shot(w, h, [123, 456, 789], 300);
            let s1 = flat_shot(w, h, [123, 456, 789], 300);
            let s2 = flat_shot(w, h, [123, 456, 789], 300);
            let s3 = flat_shot(w, h, [123, 456, 789], 300);
            let m0 = chidori_1plane(&s0);
            assert_eq!((m0.w, m0.h), (w - 1, h * 2 - 1));
            let m1 = chidori_2plane_to_1plane(&s0, &s1);
            assert_eq!((m1.w, m1.h), (w - 1, h * 2));
            let (pa, pb) = chidori_4plane_to_2plane(&[&s0, &s1, &s2, &s3]);
            let comp = compose_2plane(&pa, &pb);
            assert_eq!((comp.w, comp.h), (w * 2 - 2, h * 4 - 2));
        }
    }

    #[test]
    fn ir_dust_removal_cleans_spike_without_touching_clean_pixels() {
        let (w, h) = (40, 40);
        let mut f = flat_shot(w, h, [220, 310, 410], 340);
        // Inject a 2x2 dust speck at (20, 20): strong IR spike (+120) and corrupted RGB (+180)
        for dy in 0..2 {
            for dx in 0..2 {
                let p = (20 + dy) * w + (20 + dx);
                f.ir.as_mut().unwrap()[p] = 460;
                f.rgb[p * 3] = 400;
                f.rgb[p * 3 + 1] = 490;
                f.rgb[p * 3 + 2] = 590;
            }
        }
        let stats = remove_dust_ir(&mut f, IrScratchStrength::Normal);
        assert!(stats.detected_pixels >= 4 && stats.detected_pixels <= 25, "detected={}", stats.detected_pixels);
        // Dust pixels should be cleanly restored to surrounding [220, 310, 410]
        let p = 20 * w + 20;
        assert_eq!(&f.rgb[p * 3..p * 3 + 3], &[220, 310, 410]);
        // Untouched pixel far away remains identical
        let q = 5 * w + 5;
        assert_eq!(&f.rgb[q * 3..q * 3 + 3], &[220, 310, 410]);
    }

    #[test]
    fn prescan_135_active_crop_removes_carrier_mask_and_matches_35mm_aspect() {
        let mut f = flat_shot(241, 384, [240, 320, 410], 340);
        // Fill outer metal carrier mask with opaque 1023 density
        for y in 0..384 {
            for x in 0..241 {
                if x < 8 || x >= 232 || y < 24 || y >= 356 {
                    let i = (y * 241 + x) * 3;
                    f.rgb[i] = 1023; f.rgb[i + 1] = 1023; f.rgb[i + 2] = 1023;
                }
            }
        }
        let cropped = f.crop_135_prescan_active();
        assert_eq!((cropped.w, cropped.h), (218, 326));
        // Zero carrier-mask 1023 pixels remain anywhere inside the cropped active 35mm window
        assert!(cropped.rgb.iter().all(|&v| v < 1000));
    }
}
