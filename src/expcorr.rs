//! Clean-room per-frame LED exposure (`FineKoryo`) and Pre-to-Fine exposure reconciliation (`PreFine`).
//!
//! [CODE] Reverse-analyzed from Fujifilm Frontier S2 `ExpCorrUtil.dll` (`_FineKoryoUtil@60`, `_PreFineUtil@152`)
//! and verified against unthrottled SP500 USB captures (`vmware_recovery.log` `0x3110` / `0x7110`) [DATA].
//!
//! How Frontier S2 bridges the 241x384 prescan and the full-resolution fine scan:
//! 1. **Per-frame LED exposure (`compute_fine_exposure`):**
//!    - Computes a 3 x 1024 histogram over the central 95% interior of the 10-bit log-density prescan
//!      (`RdScale = 256` codes per `1.0 D`, where higher code = higher optical density).
//!    - Finds the `0.08%` dark-tail cumulative percentile `p008[c]` (the thinnest / highest-transmittance
//!      point in the frame, i.e., film base + highlights).
//!    - Subtracts `0.12 D` safety headroom (`d_target = (p008 / 256.0 - 0.12).clamp(0.0, 4.0)`) and outputs
//!      `Lightexp[c] = round(d_target * 1000.0)` in `0.001 D` units (`0..=4000`), sent in `0x3110 +0x28/+0x2c/+0x30`
//!      (R, G, B order). Typical C-41 color negative values: `R ~ 340..420, G ~ 730..770, B ~ 1000..1140` [DATA].
//!    - Simultaneously records 3 cumulative histogram anchor percentiles per channel around `[5%, 20%, 55%]`
//!      (plus their 10-bit prescan codes) so the fine scan can later be mapped back onto the exact prescan
//!      density scale.
//! 2. **Pre-to-Fine reconciliation (`PreFineLut::fit`):**
//!    - Because the fine scan used optimized per-frame LED exposure (different from the fixed-exposure prescan),
//!      its 10-bit codes are shifted/scaled relative to the prescan preview.
//!    - Builds a 3 x 1024 histogram over the central 90% of the fine scan (or Area A Rectify image), locates the
//!      fine-scan codes at the prescan's 3 anchor percentiles per channel, solves a robust per-channel linear
//!      Q14 mapping `(grad_q14, offset_q14)`, and builds a 3 x 1024 LUT mapping fine-scan codes back onto the
//!      prescan's exact density baseline for 1:1 WYSIWYG parity between preview and final export.

use crate::packed::Frame10;

/// Scanner density scale for 10-bit log-density codes (`256` codes per `1.0 D`) [DATA + CODE].
pub const RD_SCALE_10BIT: f64 = 256.0;

/// Default headroom subtracted from minimum frame density before computing hardware LED exposure (`-0.12 D`)
/// [CODE ExpCorrUtil.dll 0x10003195].
pub const FINE_KORYO_HEADROOM_D: f64 = 0.12;

/// Dark-tail cumulative percentile used to locate minimum frame optical density (`0.08%`)
/// [CODE ExpCorrUtil.dll 0x10003179].
pub const FINE_KORYO_LOW_PCT: f64 = 0.08;

/// Maximum hardware LED exposure value accepted in `0x3110` (`4.000 D = 4000`) [CODE ExpCorrUtil.dll 0x10002c34].
pub const MAX_LIGHTEXP: u32 = 4000;

/// Per-frame hardware LED exposure values sent in `FINESCAN_EXECUTION 0x3110` (`+0x28/+0x2c/+0x30`, R/G/B,
/// units of `0.001 D`, range `0..=4000`) [DATA + CODE].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct FineExposure {
    pub r: u32,
    pub g: u32,
    pub b: u32,
}

impl FineExposure {
    pub const ZERO: Self = Self { r: 0, g: 0, b: 0 };

    pub fn as_array(self) -> [u32; 3] {
        [self.r, self.g, self.b]
    }

    pub fn is_zero(self) -> bool {
        self.r == 0 && self.g == 0 && self.b == 0
    }
}

/// Per-frame prescan exposure & histogram anchor signature computed by [`compute_fine_exposure`].
/// Mirrors the `PreFineInfo` / `PREFINE_IN` handoff between `ExpCorrUtil::_FineKoryoUtil` and `ScanMain`.
#[derive(Debug, Clone, PartialEq)]
pub struct PrescanSignature {
    /// Hardware LED exposure `[R, G, B]` in `0.001 D` (`0..=4000`) to pass in `0x3110`.
    pub lightexp: FineExposure,
    /// Per-channel interior mean in 10-bit codes (`Pave_0..2`).
    pub p_ave: [u16; 3],
    /// Per-channel `0.08%` dark-tail percentile in 10-bit codes.
    pub p_min: [u16; 3],
    /// Three anchor cumulative percentiles (`0.0..=100.0`) per channel (`Percent_c_k`).
    pub anchor_pct: [[f64; 3]; 3],
    /// Prescan 10-bit density codes at each anchor percentile (`PSignal_c_k`).
    pub p_signal: [[u16; 3]; 3],
}

/// Per-channel 10-bit -> 10-bit reconciliation LUT computed by [`PreFineLut::fit`].
/// Maps fine-scan sensor codes (captured with per-frame `LightexpR/G/B`) back onto the prescan's
/// exact density scale so preview adjustments match the final scan 1:1.
#[derive(Debug, Clone)]
pub struct PreFineLut {
    pub lut: [[u16; 1024]; 3],
    /// Slope in Q14 fixed-point (`16384` = `1.0`).
    pub grad_q14: [i32; 3],
    /// Intercept in Q14 fixed-point (`offset_codes << 14`).
    pub offset_q14: [i32; 3],
    /// Fine-scan 10-bit interior mean before reconciliation (`Fave_0..2`).
    pub f_ave: [u16; 3],
}

/// Build `3 x 1024` RGB histograms and means over a centered `crop_frac` interior rectangle (e.g. `0.95` or `0.90`).
fn interior_histograms(frame: &Frame10, crop_frac: f64) -> ([[u32; 1024]; 3], [u16; 3], u64) {
    let mut hist = [[0u32; 1024]; 3];
    let mut sum = [0u64; 3];
    let (w, h) = (frame.w, frame.h);
    if w == 0 || h == 0 || frame.rgb.len() < w * h * 3 {
        return (hist, [0; 3], 0);
    }
    let (x0, x1, y0, y1) = if w >= 10 && h >= 10 && crop_frac < 1.0 {
        let cw = ((w as f64) * crop_frac).round().clamp(1.0, w as f64) as usize;
        let ch = ((h as f64) * crop_frac).round().clamp(1.0, h as f64) as usize;
        let mx = (w - cw) / 2;
        let my = (h - ch) / 2;
        (mx, mx + cw, my, my + ch)
    } else {
        (0, w, 0, h)
    };
    let filter_carrier = w >= 100 && h >= 100;
    let mut raw_hist = [[0u32; 1024]; 3];
    let mut raw_sum = [0u64; 3];
    let mut raw_count = 0u64;
    let mut count = 0u64;
    for y in y0..y1 {
        let row = y * w;
        for x in x0..x1 {
            let p = (row + x) * 3;
            let r = (frame.rgb[p] & 0x3ff) as usize;
            let g = (frame.rgb[p + 1] & 0x3ff) as usize;
            let b = (frame.rgb[p + 2] & 0x3ff) as usize;
            raw_hist[0][r] += 1;
            raw_hist[1][g] += 1;
            raw_hist[2][b] += 1;
            raw_sum[0] += r as u64;
            raw_sum[1] += g as u64;
            raw_sum[2] += b as u64;
            raw_count += 1;
            if filter_carrier
                && ((r < 22 && g < 22 && b < 22)
                    || (r > 840 && g > 840 && b > 840)
                    || r > 960
                    || g > 960
                    || b > 960)
            {
                continue;
            }
            hist[0][r] += 1;
            hist[1][g] += 1;
            hist[2][b] += 1;
            sum[0] += r as u64;
            sum[1] += g as u64;
            sum[2] += b as u64;
            count += 1;
        }
    }
    if filter_carrier && (count as f64) < (raw_count as f64) * 0.15 {
        hist = raw_hist;
        sum = raw_sum;
        count = raw_count;
    }
    let mean = if count > 0 {
        [
            (sum[0] / count).min(1023) as u16,
            (sum[1] / count).min(1023) as u16,
            (sum[2] / count).min(1023) as u16,
        ]
    } else {
        [0; 3]
    };
    (hist, mean, count)
}

/// Find the 10-bit code (`0..=1023`) at cumulative percentage `pct` (`0.0..=100.0`).
fn hist_percentile(hist: &[u32; 1024], total: u64, pct: f64) -> u16 {
    if total == 0 {
        return 0;
    }
    let target = ((total as f64) * (pct.clamp(0.0, 100.0) / 100.0)).round() as u64;
    let target = target.clamp(1, total);
    let mut acc = 0u64;
    for (v, &c) in hist.iter().enumerate() {
        acc += c as u64;
        if acc >= target {
            return v as u16;
        }
    }
    1023
}

/// Pick the local histogram density peak within cumulative range `[lo_pct, hi_pct]` and return
/// `(exact_cumulative_pct, code)` [CODE ExpCorrUtil.dll 0x10002d55..0x10002f40].
fn peak_anchor_in_window(hist: &[u32; 1024], total: u64, lo_pct: f64, hi_pct: f64) -> (f64, u16) {
    if total == 0 {
        return (0.5 * (lo_pct + hi_pct), 0);
    }
    let lo_cnt = ((total as f64) * (lo_pct / 100.0)).round() as u64;
    let hi_cnt = ((total as f64) * (hi_pct / 100.0)).round() as u64;
    let mut cum = [0u64; 1024];
    let mut acc = 0u64;
    for i in 0..1024 {
        acc += hist[i] as u64;
        cum[i] = acc;
    }
    let mut best_code: Option<usize> = None;
    let mut best_density = 0.0f64;
    for v in 0..1024 {
        if cum[v] >= lo_cnt && cum[v] <= hi_cnt {
            // 5-bin smoothed histogram density around v (matching ExpCorrUtil 4-bin slope window)
            let a = v.saturating_sub(2);
            let b = (v + 2).min(1023);
            let local = (cum[b] - if a > 0 { cum[a - 1] } else { 0 }) as f64 / (b - a + 1) as f64;
            if local > best_density {
                best_density = local;
                best_code = Some(v);
            }
        }
    }
    let code = best_code.unwrap_or_else(|| hist_percentile(hist, total, 0.5 * (lo_pct + hi_pct)) as usize);
    let prev = if code > 0 { cum[code - 1] } else { 0 };
    let mid_cum = 0.5 * (prev as f64 + cum[code] as f64);
    let exact_pct = (mid_cum / total as f64 * 100.0).clamp(0.1, 99.9);
    (exact_pct, code as u16)
}

/// Compute per-frame SP500 hardware LED exposure (`LightexpR/G/B`) and 3-anchor histogram signature
/// from a 10-bit prescan frame (`241x384`) [CODE ExpCorrUtil::_FineKoryoUtil + DATA vmware_recovery.log].
pub fn compute_fine_exposure(prescan: &Frame10) -> PrescanSignature {
    let active = prescan.crop_135_prescan_active();
    let (hist, p_ave, total) = interior_histograms(&active, 0.95);
    if total == 0 {
        return PrescanSignature {
            lightexp: FineExposure::ZERO,
            p_ave: [0; 3],
            p_min: [0; 3],
            anchor_pct: [[15.0, 50.0, 85.0]; 3],
            p_signal: [[0; 3]; 3],
        };
    }

    let mut p_min = [0u16; 3];
    let mut exp = [0u32; 3];
    let mut anchor_pct = [[0.0f64; 3]; 3];
    let mut p_signal = [[0u16; 3]; 3];

    // 3 cumulative percentile windows matching ExpCorrUtil.dll (low shadow/base, midtone, highlight/dense)
    let windows = [(5.0, 20.0), (30.0, 60.0), (75.0, 95.0)];

    for c in 0..3 {
        let low = hist_percentile(&hist[c], total, FINE_KORYO_LOW_PCT);
        p_min[c] = low;
        let d_min = low as f64 / RD_SCALE_10BIT;
        let d_target = (d_min - FINE_KORYO_HEADROOM_D).clamp(0.0, 4.0);
        exp[c] = (d_target * 1000.0).round().clamp(0.0, MAX_LIGHTEXP as f64) as u32;

        for (k, &(lo, hi)) in windows.iter().enumerate() {
            let (pct, code) = peak_anchor_in_window(&hist[c], total, lo, hi);
            anchor_pct[c][k] = pct;
            p_signal[c][k] = code;
        }
    }

    PrescanSignature {
        lightexp: FineExposure { r: exp[0], g: exp[1], b: exp[2] },
        p_ave,
        p_min,
        anchor_pct,
        p_signal,
    }
}

impl PreFineLut {
    /// Identity 10-bit LUT (no shift, slope = 1.0).
    pub fn identity() -> Self {
        let mut row = [0u16; 1024];
        for i in 0..1024 {
            row[i] = i as u16;
        }
        Self {
            lut: [row; 3],
            grad_q14: [16_384; 3],
            offset_q14: [0; 3],
            f_ave: [0; 3],
        }
    }

    /// Fit a per-channel linear 10-bit reconciliation LUT mapping `fine` (or Area A Rectify) onto
    /// `sig` (computed from the prescan) [CODE ExpCorrUtil::_PreFineUtil@152 Mode 4].
    pub fn fit(fine: &Frame10, sig: &PrescanSignature) -> Self {
        Self::fit_with_crop(fine, sig, 0.90)
    }

    /// Like [`Self::fit`], allowing a narrower central `crop_frac` (e.g. `0.78` for wide/Bobach
    /// Menu `0241` magnifications <= 90%) so black frame borders do not skew the PreFine LUT.
    pub fn fit_with_crop(fine: &Frame10, sig: &PrescanSignature, crop_frac: f64) -> Self {
        let (hist, f_ave, total) = interior_histograms(fine, crop_frac.clamp(0.40, 1.0));
        if total == 0 {
            return Self::identity();
        }

        let mut lut = [[0u16; 1024]; 3];
        let mut grad_q14 = [16_384i32; 3];
        let mut offset_q14 = [0i32; 3];

        for c in 0..3 {
            // Locate fine-scan codes at the 3 prescan anchor percentiles
            let f0 = hist_percentile(&hist[c], total, sig.anchor_pct[c][0]) as f64;
            let f1 = hist_percentile(&hist[c], total, sig.anchor_pct[c][1]) as f64;
            let f2 = hist_percentile(&hist[c], total, sig.anchor_pct[c][2]) as f64;
            let p0 = sig.p_signal[c][0] as f64;
            let p1 = sig.p_signal[c][1] as f64;
            let p2 = sig.p_signal[c][2] as f64;

            // Mode 4 from ExpCorrUtil.dll (0x10001baf..0x10001c3e): average of (p1-p0)/(f1-f0) and (p2-p1)/(f2-f1)
            // when both spans are well-conditioned; otherwise fallback to outer span or unity slope + offset.
            let (slope, intercept) = if (f1 - f0) >= 8.0 && (f2 - f1) >= 8.0 {
                let s1 = ((p1 - p0) / (f1 - f0)).clamp(0.85, 1.18);
                let s2 = ((p2 - p1) / (f2 - f1)).clamp(0.85, 1.18);
                let s = 0.5 * (s1 + s2);
                let b1 = p1 - s1 * f1;
                let b2 = p1 - s2 * f1;
                (s, 0.5 * (b1 + b2))
            } else if (f2 - f0) >= 12.0 {
                let s = ((p2 - p0) / (f2 - f0)).clamp(0.85, 1.18);
                (s, p1 - s * f1)
            } else {
                // Nearly flat frame: pure offset alignment using interior means
                (1.0, sig.p_ave[c] as f64 - f_ave[c] as f64)
            };

            let g = (slope * 16_384.0).round() as i32;
            let o = (intercept * 16_384.0).round() as i32;
            grad_q14[c] = g;
            offset_q14[c] = o;

            for x in 0..1024usize {
                let y = ((g as i64 * x as i64 + o as i64) >> 14).clamp(0, 1023) as u16;
                lut[c][x] = y;
            }
        }

        Self { lut, grad_q14, offset_q14, f_ave }
    }

    /// Apply the reconciliation LUT in-place to a 10-bit RGB frame (leaving any IR plane untouched).
    pub fn apply(&self, frame: &mut Frame10) {
        for px in frame.rgb.chunks_exact_mut(3) {
            px[0] = self.lut[0][(px[0] & 0x3ff) as usize];
            px[1] = self.lut[1][(px[1] & 0x3ff) as usize];
            px[2] = self.lut[2][(px[2] & 0x3ff) as usize];
        }
    }

    /// Human-readable summary of the solved Q14 slopes and offsets.
    pub fn summary(&self) -> String {
        format!(
            "PreFine LUT grad=[{:.4}, {:.4}, {:.4}] offset=[{:+.1}, {:+.1}, {:+.1}]",
            self.grad_q14[0] as f64 / 16_384.0,
            self.grad_q14[1] as f64 / 16_384.0,
            self.grad_q14[2] as f64 / 16_384.0,
            self.offset_q14[0] as f64 / 16_384.0,
            self.offset_q14[1] as f64 / 16_384.0,
            self.offset_q14[2] as f64 / 16_384.0,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn synthetic_frame(w: usize, h: usize, base: [u16; 3], span: [u16; 3]) -> Frame10 {
        let mut rgb = Vec::with_capacity(w * h * 3);
        for y in 0..h {
            let t = y as f64 / (h.saturating_sub(1).max(1)) as f64;
            for _x in 0..w {
                for c in 0..3 {
                    let v = (base[c] as f64 + t * span[c] as f64).round().clamp(0.0, 1023.0) as u16;
                    rgb.push(v);
                }
            }
        }
        Frame10 { w, h, rgb, ir: None }
    }

    #[test]
    fn fine_koryo_matches_vmware_recovery_c41_range() {
        // Synthetic C-41 prescan matching real F06 orange-mask base densities (R~136, G~226, B~322)
        // inside the active 224x332 35mm window, surrounded by opaque metal carrier mask (1023)
        // [DATA vmware_recovery.log 0x3110 F06: Lightexp = 410, 763, 1138].
        let mut pre = Frame10 { w: 241, h: 384, rgb: vec![1023; 241 * 384 * 3], ir: None };
        let (x0, y0, cw, ch) = Frame10::PRESCAN_135_ACTIVE_RECT;
        for dy in 0..ch {
            let t = dy as f64 / (ch - 1) as f64;
            for dx in 0..cw {
                let p = ((y0 + dy) * 241 + (x0 + dx)) * 3;
                pre.rgb[p] = (136.0 + t * 300.0).round() as u16;
                pre.rgb[p + 1] = (226.0 + t * 300.0).round() as u16;
                pre.rgb[p + 2] = (322.0 + t * 300.0).round() as u16;
            }
        }
        let sig = compute_fine_exposure(&pre);
        // Active 224x332 window 95% interior starts ~8 rows in -> +7 codes above base
        assert!(sig.lightexp.r >= 400 && sig.lightexp.r <= 460, "got R={}", sig.lightexp.r);
        assert!(sig.lightexp.g >= 750 && sig.lightexp.g <= 810, "got G={}", sig.lightexp.g);
        assert!(sig.lightexp.b >= 1125 && sig.lightexp.b <= 1185, "got B={}", sig.lightexp.b);
        assert!(sig.lightexp.r < sig.lightexp.g && sig.lightexp.g < sig.lightexp.b);
    }

    #[test]
    fn fine_koryo_clamps_clear_frame_to_zero() {
        let pre = synthetic_frame(241, 384, [10, 15, 20], [5, 5, 5]);
        let sig = compute_fine_exposure(&pre);
        assert_eq!(sig.lightexp, FineExposure::ZERO);
    }

    #[test]
    fn prefine_lut_reconciles_shifted_and_scaled_fine_scan() {
        // Prescan baseline: base=[150, 240, 340], span=[320, 300, 280]
        let pre = synthetic_frame(241, 384, [150, 240, 340], [320, 300, 280]);
        let sig = compute_fine_exposure(&pre);

        // Simulated fine scan captured with stronger LEDs (shifted down by ~[-90, -140, -180] and 1.05x gain)
        let mut fine = synthetic_frame(200, 300, [60, 100, 160], [336, 315, 294]);
        let lut = PreFineLut::fit(&fine, &sig);
        lut.apply(&mut fine);

        // After PreFine reconciliation, fine scan's interior mean must match prescan within <= 3 codes
        let (_, fine_mean, _) = interior_histograms(&fine, 0.90);
        let (_, pre_mean, _) = interior_histograms(&pre, 0.90);
        for c in 0..3 {
            let diff = (fine_mean[c] as i32 - pre_mean[c] as i32).abs();
            assert!(diff <= 3, "ch {c}: fine_mean={} vs pre_mean={} (diff={diff})", fine_mean[c], pre_mean[c]);
        }
    }
}
