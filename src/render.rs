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
//! 3. Display gamma 1/2.2. 8-bit or 16-bit output.
use crate::packed::Frame10;

pub trait Renderer {
    /// Returns RGB interleaved, 16-bit full range.
    fn render(&self, f: &Frame10) -> Vec<u16>;
    fn name(&self) -> String;
}

#[derive(Debug, Clone, Copy)]
pub struct SimplePositive { pub invert: bool, pub lo_pct: f32, pub hi_pct: f32, pub gamma: f32 }

impl SimplePositive {
    pub fn for_negative() -> Self { Self { invert: false, lo_pct: 0.5, hi_pct: 99.5, gamma: 2.2 } }
    pub fn for_positive() -> Self { Self { invert: true, lo_pct: 0.5, hi_pct: 99.5, gamma: 2.2 } }
}

fn percentile(hist: &[u32; 1024], total: u64, pct: f32) -> usize {
    let target = (total as f64 * pct as f64 / 100.0) as u64;
    let mut acc = 0u64;
    for (i, &c) in hist.iter().enumerate() { acc += c as u64; if acc > target { return i; } }
    1023
}

impl Renderer for SimplePositive {
    fn name(&self) -> String { format!("simple-positive(invert={},levels={}..{}%,gamma={})", self.invert, self.lo_pct, self.hi_pct, self.gamma) }
    fn render(&self, f: &Frame10) -> Vec<u16> {
        let n = f.w * f.h;
        let mut out = vec![0u16; n * 3];
        for c in 0..3 {
            let mut hist = [0u32; 1024];
            for i in 0..n { hist[(f.rgb[i * 3 + c] & 0x3ff) as usize] += 1; }
            let lo = percentile(&hist, n as u64, self.lo_pct) as f32;
            let hi = (percentile(&hist, n as u64, self.hi_pct) as f32).max(lo + 1.0);
            let lut: Vec<u16> = (0..1024).map(|v| {
                let mut t = ((v as f32 - lo) / (hi - lo)).clamp(0.0, 1.0);
                if self.invert { t = 1.0 - t; }
                (t.powf(1.0 / self.gamma) * 65535.0).round() as u16
            }).collect();
            for i in 0..n { out[i * 3 + c] = lut[(f.rgb[i * 3 + c] & 0x3ff) as usize]; }
        }
        out
    }
}
