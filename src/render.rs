//! Default "viewable positive" conversion for JPEG/PNG/TIFF output. Deliberately simple and
//! isolated: the trait lets a spektrafilm-style renderer replace it later.
//!
//! Default algorithm, all [ESTIMATE]:
//! 1. Input: 10-bit scanner codes. In the firmware's log domain, a higher code means more
//!    density (FIRMWARE_CBF.md, dsp25 LUT). For a colour **negative**, more density means a
//!    brighter scene, so the positive is a monotone *increasing* map of the code. Slides and
//!    B&W positives need an inversion. Because the code polarity on the wire is not confirmed,
//!    `invert` is an explicit option, with defaults per film type.
//! 2. Per-channel auto levels: black/white points at the 0.5 % / 99.5 % percentiles of the
//!    channel histogram. This also removes the orange mask, roughly.
//! 3. Operator C/M/Y/D corrections: additive density offset on the code (legacy DCMY step size), before gamma.
//! 4. Display gamma 1/2.2. 8-bit or 16-bit output.
use crate::packed::Frame10;

/// Per-frame operator corrections, the legacy C / M / Y / D keys. Each is an integer in -10..=10
/// (the legacy manual allows up to 20 colour and 50 density steps; the owner set the range to ±10).
/// Applied host-side only: no scanner request carries them (see docs/SCAN_FLOW.md "Adjustments").
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Adjust { pub c: i8, pub m: i8, pub y: i8, pub d: i8 }

/// Legacy "Key Step Width Setup", negative master channel: C/M/Y 8, Dc/Dm/Dy 15 key units per click.
/// [DATA] SP500 condition setup manual and Param/imgp/corrch-sys.dat (reversal: 4 / 8).
pub const STEP_WIDTH_CMY: i32 = 8;
pub const STEP_WIDTH_D: i32 = 15;
pub const ADJUST_MIN: i8 = -10;
pub const ADJUST_MAX: i8 = 10;
/// FdiaSetup DCMY: one key unit = 10000/K 12-bit hub codes, K = 4296 on the negative hub. [CODE]
pub const DCMY_K_NEG: f32 = 4296.0;
/// Hub scale, negative: 512 codes per 1.0 D. [CODE formula, ESTIMATE-strong scale]
pub const HUB_CODES_PER_D: f32 = 512.0;
/// 10-bit scanner domain, Normal mode: Rela = 256 codes per 1.0 D (Hi: 384). [CODE initialisers; ESTIMATE that the wire uses it]
pub const SCANNER_CODES_PER_D_NORMAL: f32 = 256.0;

impl Adjust {
    pub fn new(c: i32, m: i32, y: i32, d: i32) -> Self { Self { c: c.clamp(-10, 10) as i8, m: m.clamp(-10, 10) as i8, y: y.clamp(-10, 10) as i8, d: d.clamp(-10, 10) as i8 } }
    pub fn is_neutral(&self) -> bool { *self == Adjust::default() }
    /// Key units per channel (R, G, B) = 8·(C, M, Y) + 15·D. [DATA step widths; ESTIMATE C→R, M→G, Y→B]
    pub fn key_units_rgb(&self) -> [i32; 3] {
        let (c, m, y, d) = (self.c as i32, self.m as i32, self.y as i32, self.d as i32);
        [STEP_WIDTH_CMY * c + STEP_WIDTH_D * d, STEP_WIDTH_CMY * m + STEP_WIDTH_D * d, STEP_WIDTH_CMY * y + STEP_WIDTH_D * d]
    }
    /// Offset added to the 12-bit negative hub code of each channel: −key·10000/4296 (negated for
    /// negatives [CODE FdiaSetup FUN_100048f0]). Hub: higher code = denser negative = brighter print.
    pub fn hub_offset_rgb(&self) -> [f32; 3] {
        let k = self.key_units_rgb();
        [-(k[0] as f32) * 10000.0 / DCMY_K_NEG, -(k[1] as f32) * 10000.0 / DCMY_K_NEG, -(k[2] as f32) * 10000.0 / DCMY_K_NEG]
    }
    /// The same offset expressed in 10-bit scanner codes (Normal mode, ×256/512).
    pub fn scanner_offset_rgb(&self) -> [f32; 3] {
        let h = self.hub_offset_rgb(); let r = SCANNER_CODES_PER_D_NORMAL / HUB_CODES_PER_D;
        [h[0] * r, h[1] * r, h[2] * r]
    }
    /// Density change (D) of the hub code per channel; negative = darker print.
    pub fn density_rgb(&self) -> [f32; 3] { let h = self.hub_offset_rgb(); [h[0] / HUB_CODES_PER_D, h[1] / HUB_CODES_PER_D, h[2] / HUB_CODES_PER_D] }
    /// Change one key by `delta` clicks (clamped). 0 = C, 1 = M, 2 = Y, 3 = D.
    pub fn bump(&mut self, key: usize, delta: i32) {
        let f = |v: i8| (v as i32 + delta).clamp(ADJUST_MIN as i32, ADJUST_MAX as i32) as i8;
        match key { 0 => self.c = f(self.c), 1 => self.m = f(self.m), 2 => self.y = f(self.y), _ => self.d = f(self.d) }
    }
}

pub trait Renderer {
    /// Returns RGB interleaved, 16-bit full range.
    fn render(&self, f: &Frame10) -> Vec<u16>;
    fn name(&self) -> String;
}

#[derive(Debug, Clone, Copy)]
pub struct SimplePositive {
    pub invert: bool,
    pub lo_pct: f32,
    pub hi_pct: f32,
    pub gamma: f32,
    pub adjust: Adjust,
    /// Effective density span (decades) for negative density -> linear print light conversion.
    /// `0.0` disables the Hurter-Driffield print curve and uses `t^(1/gamma)` directly.
    pub density_span: f32,
    /// Photographic paper highlight-shoulder compression `k` (`L*(1+k)/(L+k)`).
    pub shoulder_k: f32,
    /// Inverse-chroma-weighted neutral midtone balance strength (`0.0..=1.0`, negatives only).
    pub wb_strength: f32,
    /// Apply generic SP500 Nega FFPF density matrix (`INPUT_MTX` + `INPUT_1DLUT_2`) [DATA SPEKTRAFILM_FINDINGS F17].
    pub nega_profile: bool,
    /// Mild density-space chroma separation before operator C/M/Y/D `Adjust` (`1.0` = neutral).
    pub color_boost: f32,
}

/// Generic SP500 Nega FFPF `INPUT_MTX` (3x3 dye-crosstalk matrix in density space) and
/// `INPUT_1DLUT_2` (per-channel dye-gamma equalization, identical across all SP500 units)
/// [DATA SPEKTRAFILM_FINDINGS F17/F21].
const GENERIC_NEGA_MTX: [[f32; 3]; 3] = [
    [ 1.08,  0.00,  0.02],
    [-0.04,  1.12, -0.03],
    [ 0.11, -0.08,  1.01],
];
const GENERIC_NEGA_GAIN: [f32; 3] = [1.1084, 1.0527, 0.8926];

impl SimplePositive {
    pub fn for_negative() -> Self {
        Self {
            invert: false,
            lo_pct: 0.3,
            hi_pct: 99.7,
            gamma: 2.2,
            adjust: Adjust::default(),
            density_span: 2.35,
            shoulder_k: 0.30,
            wb_strength: 0.75,
            nega_profile: true,
            color_boost: 1.12,
        }
    }
    pub fn for_positive() -> Self {
        Self {
            invert: true,
            lo_pct: 0.5,
            hi_pct: 99.5,
            gamma: 2.2,
            adjust: Adjust::default(),
            density_span: 0.0,
            shoulder_k: 0.0,
            wb_strength: 0.0,
            nega_profile: false,
            color_boost: 1.0,
        }
    }
    pub fn with_adjust(mut self, a: Adjust) -> Self { self.adjust = a; self }
}

fn srgb_oetf(l: f32) -> f32 {
    let l = l.clamp(0.0, 1.0);
    if l <= 0.003_130_8 { 12.92 * l } else { 1.055 * l.powf(1.0 / 2.4) - 0.055 }
}

fn percentile_hist(hist: &[u32], total: u64, pct: f32) -> usize {
    let target = (total as f64 * pct as f64 / 100.0) as u64;
    let mut acc = 0u64;
    for (i, &c) in hist.iter().enumerate() {
        acc += c as u64;
        if acc > target { return i; }
    }
    hist.len().saturating_sub(1)
}

impl Renderer for SimplePositive {
    fn name(&self) -> String {
        format!(
            "frontier-positive(invert={},levels={}..{}%,dspan={},k={},wb={},ffpf={},adjust={:?})",
            self.invert, self.lo_pct, self.hi_pct, self.density_span, self.shoulder_k, self.wb_strength, self.nega_profile, self.adjust
        )
    }
    fn render(&self, f: &Frame10) -> Vec<u16> {
        let n = f.w * f.h;
        if n == 0 { return vec![]; }

        // Stage 1: density-space FFPF Nega input profile (dye crosstalk + channel gain) + optional
        // mild density-space chroma separation, all computed before operator Adjust so C/M/Y keys
        // remain strictly per-channel independent.
        let mut d = vec![0.0f32; n * 3];
        if self.nega_profile || (self.color_boost - 1.0).abs() > 1e-4 {
            let cb = self.color_boost;
            for i in 0..n {
                let r0 = (f.rgb[i * 3] & 0x3ff) as f32;
                let g0 = (f.rgb[i * 3 + 1] & 0x3ff) as f32;
                let b0 = (f.rgb[i * 3 + 2] & 0x3ff) as f32;
                let (mut r, mut g, mut b) = if self.nega_profile {
                    let r1 = GENERIC_NEGA_MTX[0][0] * r0 + GENERIC_NEGA_MTX[0][1] * g0 + GENERIC_NEGA_MTX[0][2] * b0;
                    let g1 = GENERIC_NEGA_MTX[1][0] * r0 + GENERIC_NEGA_MTX[1][1] * g0 + GENERIC_NEGA_MTX[1][2] * b0;
                    let b1 = GENERIC_NEGA_MTX[2][0] * r0 + GENERIC_NEGA_MTX[2][1] * g0 + GENERIC_NEGA_MTX[2][2] * b0;
                    (r1 * GENERIC_NEGA_GAIN[0], g1 * GENERIC_NEGA_GAIN[1], b1 * GENERIC_NEGA_GAIN[2])
                } else {
                    (r0, g0, b0)
                };
                if (cb - 1.0).abs() > 1e-4 {
                    let avg = (r + g + b) * (1.0 / 3.0);
                    r = avg + (r - avg) * cb;
                    g = avg + (g - avg) * cb;
                    b = avg + (b - avg) * cb;
                }
                d[i * 3] = r;
                d[i * 3 + 1] = g;
                d[i * 3 + 2] = b;
            }
        } else {
            for i in 0..n * 3 { d[i] = (f.rgb[i] & 0x3ff) as f32; }
        }

        // Stage 2: interior black/white levels from unadjusted density histogram (skip 2% frame border on real frames).
        let (bx, by) = if f.w >= 100 && f.h >= 100 { (f.w / 50, f.h / 50) } else { (0, 0) };
        let step = if n > 500_000 { 2usize } else { 1usize };
        let mut lo = [0.0f32; 3];
        let mut hi = [1.0f32; 3];
        let mut hists = [[0u32; 2048]; 3];
        let mut cnt = 0u64;
        for y in (by..f.h - by).step_by(step) {
            let row = y * f.w;
            for x in (bx..f.w - bx).step_by(step) {
                let idx = (row + x) * 3;
                for c in 0..3 {
                    let bin = d[idx + c].round().clamp(0.0, 2047.0) as usize;
                    hists[c][bin] += 1;
                }
                cnt += 1;
            }
        }
        for c in 0..3 {
            lo[c] = percentile_hist(&hists[c], cnt, self.lo_pct) as f32;
            hi[c] = (percentile_hist(&hists[c], cnt, self.hi_pct) as f32).max(lo[c] + 1.0);
        }

        // Stage 3: inverse-chroma-weighted neutral midtone balance (removes residual shadow/midtone
        // color crossover without neutralizing genuinely colorful subjects).
        let mut mid_gamma = [1.0f32; 3];
        if self.wb_strength > 0.0 && !self.invert {
            let mut w_sum = [0.0f64; 3];
            let mut w_tot = 0.0f64;
            let wb_step = (step * 2).min(4);
            for y in (by..f.h - by).step_by(wb_step) {
                let row = y * f.w;
                for x in (bx..f.w - bx).step_by(wb_step) {
                    let idx = (row + x) * 3;
                    let tr = ((d[idx] - lo[0]) / (hi[0] - lo[0])) as f64;
                    let tg = ((d[idx + 1] - lo[1]) / (hi[1] - lo[1])) as f64;
                    let tb = ((d[idx + 2] - lo[2]) / (hi[2] - lo[2])) as f64;
                    let tm = (tr + tg + tb) / 3.0;
                    if !(0.08..=0.85).contains(&tm) { continue; }
                    let chroma = tr.max(tg).max(tb) - tr.min(tg).min(tb);
                    let w = 1.0 / (1.0 + 16.0 * chroma * chroma);
                    w_sum[0] += w * tr;
                    w_sum[1] += w * tg;
                    w_sum[2] += w * tb;
                    w_tot += w;
                }
            }
            if w_tot > 0.0 {
                let m = [w_sum[0] / w_tot, w_sum[1] / w_tot, w_sum[2] / w_tot];
                let m_avg = (m[0] + m[1] + m[2]) / 3.0;
                for c in 0..3 {
                    let target = m[c] + (m_avg - m[c]) * self.wb_strength as f64;
                    if m[c] > 0.05 && m[c] < 0.95 && target > 0.05 && target < 0.95 {
                        mid_gamma[c] = (target.ln() / m[c].ln()).clamp(0.75, 1.33) as f32;
                    }
                }
            }
        }

        // Stage 4: operator C/M/Y/D offset + Hurter-Driffield photographic paper tone curve -> 16-bit sRGB.
        // Precompute a 4096-entry LUT per channel over t in [0, 1] for speed on 4.5 MP+ frames.
        const LUT_N: usize = 4096;
        let denom = if self.density_span > 0.0 { 10.0_f32.powf(self.density_span) - 1.0 } else { 1.0 };
        let mut luts = [[0u16; LUT_N]; 3];
        for c in 0..3 {
            let mg = mid_gamma[c];
            for k in 0..LUT_N {
                let mut t = k as f32 / (LUT_N - 1) as f32;
                if self.invert { t = 1.0 - t; }
                if t > 0.0 && t < 1.0 && (mg - 1.0).abs() > 1e-4 {
                    t = t.powf(mg);
                }
                let y = if self.density_span > 0.0 {
                    let l_raw = (10.0_f32.powf(self.density_span * t) - 1.0) / denom;
                    let l_paper = if self.shoulder_k > 0.0 {
                        l_raw * (1.0 + self.shoulder_k) / (l_raw + self.shoulder_k)
                    } else {
                        l_raw
                    };
                    srgb_oetf(l_paper)
                } else {
                    t.powf(1.0 / self.gamma)
                };
                luts[c][k] = (y.clamp(0.0, 1.0) * 65535.0).round() as u16;
            }
        }

        let adj_off = self.adjust.scanner_offset_rgb();
        let mut off = [0.0f32; 3];
        let mut inv_span = [0.0f32; 3];
        for c in 0..3 {
            let gain = if self.nega_profile { GENERIC_NEGA_GAIN[c] } else { 1.0 };
            off[c] = adj_off[c] * gain * if self.invert { -1.0 } else { 1.0 };
            inv_span[c] = 1.0 / (hi[c] - lo[c]);
        }

        let mut out = vec![0u16; n * 3];
        let scale = (LUT_N - 1) as f32;
        for i in 0..n {
            let base = i * 3;
            for c in 0..3 {
                let t = ((d[base + c] + off[c] - lo[c]) * inv_span[c]).clamp(0.0, 1.0);
                let li = (t * scale).round() as usize;
                out[base + c] = luts[c][li];
            }
        }
        out
    }
}
