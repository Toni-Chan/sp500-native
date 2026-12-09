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
pub struct SimplePositive { pub invert: bool, pub lo_pct: f32, pub hi_pct: f32, pub gamma: f32, pub adjust: Adjust }

impl SimplePositive {
    pub fn for_negative() -> Self { Self { invert: false, lo_pct: 0.5, hi_pct: 99.5, gamma: 2.2, adjust: Adjust::default() } }
    pub fn for_positive() -> Self { Self { invert: true, lo_pct: 0.5, hi_pct: 99.5, gamma: 2.2, adjust: Adjust::default() } }
    pub fn with_adjust(mut self, a: Adjust) -> Self { self.adjust = a; self }
}

fn percentile(hist: &[u32; 1024], total: u64, pct: f32) -> usize {
    let target = (total as f64 * pct as f64 / 100.0) as u64;
    let mut acc = 0u64;
    for (i, &c) in hist.iter().enumerate() { acc += c as u64; if acc > target { return i; } }
    1023
}

impl Renderer for SimplePositive {
    fn name(&self) -> String { format!("simple-positive(invert={},levels={}..{}%,gamma={},adjust={:?})", self.invert, self.lo_pct, self.hi_pct, self.gamma, self.adjust) }
    fn render(&self, f: &Frame10) -> Vec<u16> {
        let n = f.w * f.h;
        let mut out = vec![0u16; n * 3];
        for c in 0..3 {
            let mut hist = [0u32; 1024];
            for i in 0..n { hist[(f.rgb[i * 3 + c] & 0x3ff) as usize] += 1; }
            let lo = percentile(&hist, n as u64, self.lo_pct) as f32;
            let hi = (percentile(&hist, n as u64, self.hi_pct) as f32).max(lo + 1.0);
            // Levels come from the unadjusted histogram, so the correction is not cancelled by them.
            // Negatives: the 10-bit code is density-like (higher = denser negative = brighter print) and the
            // DCMY offset (negative for + keys) is added to the code. Slides: invert, so the offset is
            // applied with the opposite sign to keep +D = darker output [ESTIMATE for slides].
            let off = self.adjust.scanner_offset_rgb()[c] * if self.invert { -1.0 } else { 1.0 };
            let lut: Vec<u16> = (0..1024).map(|v| {
                let mut t = ((v as f32 + off - lo) / (hi - lo)).clamp(0.0, 1.0);
                if self.invert { t = 1.0 - t; }
                (t.powf(1.0 / self.gamma) * 65535.0).round() as u16
            }).collect();
            for i in 0..n { out[i * 3 + c] = lut[(f.rgb[i * 3 + c] & 0x3ff) as usize]; }
        }
        out
    }
}
