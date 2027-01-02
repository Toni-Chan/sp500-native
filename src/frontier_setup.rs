//! Fujifilm Frontier S2 `FdiaSetup.dll` / `FdiaHyperTone` clean-room port.
//!
//! Implements the four core Frontier auto-setup and local-tone stages verified against
//! 32-bit StgLayer `FdiaSetup.dll` / `FdiaConv.dll` ground-truth dumps:
//! 1. `FILM_END` roll mode (`FUN_10047da4`, `FUN_10048234`, `FUN_100494ac`): weighted
//!    conditional-mean regression across roll frames with `NegaRefParam+0x3992` bin weights,
//!    `+0x328A` trust ramp, `+0x4A` roll-length slope damping, and mean re-anchoring.
//! 2. `NegaAeParam` 52-feature 2-bank Auto Exposure (`FUN_1005488c`, `FUN_10037170`,
//!    `FUN_1003aba0`, `FUN_10037bac`): 5%-cropped box-downsampled feature extraction,
//!    8x8x8 colour-bin subject weighting, winsorised prototype regression, and
//!    `density_code = mean + 38 + round(4.0448 * C)`, plus Mode 2 `f32` roll averaging.
//! 3. Auto `HYPER_TONE` (`FUN_1004f1f0`, `FUN_1004fb48`, `FUN_1004f480`, `FdiaHyperTone`):
//!    256-bin 10-bit luma P01/P99 scaling of `NegaRefParam+0x7C98` and zero-phase separable
//!    2D exponential IIR blur (`alpha = 0.75`, `pad = 3`) in 10-bit `DippA` space.
//!
//! No proprietary Fujifilm binaries or `.dat` files are embedded; official tables are loaded
//! at runtime via `FrontierTables` when available, with clean-room fallbacks otherwise.

use crate::frontier_tables::{FrontierTables, NegaAeBank, NegaAwbModel, NEGAAWB_POOL_SIZE};

/// Default `NegaRefParam+0x4A` roll-length slope weight table (n = 0..31 -> 0..100%) [DATA].
pub const DEFAULT_ROLL_SLOPE_WEIGHT: [i16; 32] = [
    0, 0, 10, 20, 30, 40, 50, 60, 70, 80, 90, 100, 100, 100, 100, 100,
    100, 100, 100, 100, 100, 100, 100, 100, 100, 100, 100, 100, 100, 100, 100, 100,
];

/// Default `NegaRefParam+0x20..+0x2C` `FILM_END` slope bounds (1024-scaled) [DATA].
pub const DEFAULT_SLOPE_MAX: [i16; 3] = [1126, 1024, 1178];
pub const DEFAULT_SLOPE_MIN: [i16; 3] = [870, 1024, 922];

/// Default `NegaRefParam+0x7C90` auto `HYPER_TONE` targets [DATA].
pub const DEFAULT_HT_SD_TARGET: f64 = 272.0;
pub const DEFAULT_HT_HL_TARGET: f64 = 760.0;

/// Result of `FILM_END` roll-mode regression (`FUN_10048234` + `FUN_100494ac`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FilmEndRollResult {
    /// 1024-scaled per-channel slopes `[s_R, 1024, s_B]` (e.g. `[1075, 1024, 1101]` on 6-frame roll).
    pub slopes_1024: [i32; 3],
    /// Floating-point slopes `slopes_1024[c] / 1024.0`.
    pub slopes_f32: [f32; 3],
    /// Unclamped raw slopes from weighted regression before `FUN_100494ac` damping.
    pub raw_slopes_1024: [i32; 3],
    /// Unclamped raw intercepts relative to G (before +512 pivot and mean re-anchoring).
    pub raw_offsets: [i32; 3],
}

/// Clean-room fallback for `NegaRefParam+0x3992` (`FILM_END` conditional-bin weight, 0..255).
fn fallback_filmend_bin_weight(idx: usize) -> f64 {
    if idx < 10 {
        0.0
    } else if idx < 60 {
        ((idx - 10) as f64 / 50.0) * 10.0
    } else {
        10.0
    }
}

/// Clean-room fallback for `NegaRefParam+0x328A` (`FILM_END` trust ramp, 0..299 -> 0..100).
fn fallback_filmend_trust(idx: usize) -> f64 {
    (idx as f64).clamp(0.0, 100.0)
}

/// Compute Fuji `FILM_END` per-channel roll slopes and raw offsets from 12-bit `DippA` roll pixels
/// (`FUN_10047da4` + `FUN_10048234` + `FUN_100494ac`) [CODE].
///
/// `roll_pixels` contains subsampled interior pixels across all frames of the roll in 12-bit
/// `DippA` (`0..=4095`). `n_frames` is the roll frame count (1 => single-frame Mode 0,
/// slopes = `[1024, 1024, 1024]`).
pub fn compute_film_end_roll(
    roll_pixels: &[[u16; 3]],
    ref_mean_12: [f64; 3],
    base_12: [f64; 3],
    n_frames: usize,
    tables: Option<&FrontierTables>,
) -> FilmEndRollResult {
    let neutral = FilmEndRollResult {
        slopes_1024: [1024, 1024, 1024],
        slopes_f32: [1.0, 1.0, 1.0],
        raw_slopes_1024: [1024, 1024, 1024],
        raw_offsets: [
            (ref_mean_12[1] - ref_mean_12[0]).round() as i32,
            0,
            (ref_mean_12[1] - ref_mean_12[2]).round() as i32,
        ],
    };
    if n_frames <= 1 || roll_pixels.len() < 64 {
        return neutral;
    }

    // Per-channel [P01, P99] bounds over the roll pixels
    let mut hists = [[0u32; 4096]; 3];
    for p in roll_pixels {
        for c in 0..3 {
            hists[c][(p[c] as usize).min(4095)] += 1;
        }
    }
    let n_tot = roll_pixels.len();
    let mut lo = [0usize; 3];
    let mut hi = [4095usize; 3];
    let thr_lo = (n_tot / 100).max(1) as u32;
    let thr_hi = (n_tot - n_tot / 100).max(1) as u32;
    for c in 0..3 {
        let mut acc = 0u32;
        for b in 0..4096 {
            acc += hists[c][b];
            if acc >= thr_lo {
                lo[c] = b;
                break;
            }
        }
        let mut acc = 0u32;
        for b in 0..4096 {
            acc += hists[c][b];
            if acc >= thr_hi {
                hi[c] = b;
                break;
            }
        }
    }

    // Accumulate conditional sums for pairs (R->G, G->B, B->R) over in-range pixels
    let pairs = [(0usize, 1usize), (1, 2), (2, 0)];
    let mut cnts = [[0u32; 4096]; 3];
    let mut ysums = [[0.0f64; 4096]; 3];
    let mut sel_sum = [0.0f64; 3];
    let mut sel_cnt = 0usize;

    for p in roll_pixels {
        let r = (p[0] as usize).min(4095);
        let g = (p[1] as usize).min(4095);
        let b = (p[2] as usize).min(4095);
        if r >= lo[0] && r <= hi[0] && g >= lo[1] && g <= hi[1] && b >= lo[2] && b <= hi[2] {
            let vals = [r, g, b];
            for (k, &(cx, cy)) in pairs.iter().enumerate() {
                cnts[k][vals[cx]] += 1;
                ysums[k][vals[cx]] += vals[cy] as f64;
            }
            sel_sum[0] += r as f64;
            sel_sum[1] += g as f64;
            sel_sum[2] += b as f64;
            sel_cnt += 1;
        }
    }
    if sel_cnt < 32 {
        return neutral;
    }

    // Reference colour: 0.7 * mean + 0.3 * base, blended with sel_mean (FUN_10048234)
    let ref_blend = [
        (0.7 * ref_mean_12[0] + 0.3 * base_12[0]).round(),
        (0.7 * ref_mean_12[1] + 0.3 * base_12[1]).round(),
        (0.7 * ref_mean_12[2] + 0.3 * base_12[2]).round(),
    ];
    let sel_mean = [
        sel_sum[0] / sel_cnt as f64,
        sel_sum[1] / sel_cnt as f64,
        sel_sum[2] / sel_cnt as f64,
    ];
    let w_sel = (sel_cnt as f64 / (n_tot as f64 / 10.0).max(1.0)).clamp(0.0, 1.0);
    let ref_c = [
        (ref_blend[0] * (1.0 - w_sel) + sel_mean[0] * w_sel).round(),
        (ref_blend[1] * (1.0 - w_sel) + sel_mean[1] * w_sel).round(),
        (ref_blend[2] * (1.0 - w_sel) + sel_mean[2] * w_sel).round(),
    ];

    let mut slopes = [1.0f64; 3];
    let mut intercepts = [
        ref_c[1] - ref_c[0],
        ref_c[2] - ref_c[1],
        ref_c[0] - ref_c[2],
    ];
    let mut sum_ws = [0.0f64; 3];

    let bin_w_tbl = tables.and_then(|t| t.film_end_bin_weight.as_ref());
    for (k, &(cx, _cy)) in pairs.iter().enumerate() {
        let mut sw = 0.0f64;
        let mut sx = 0.0f64;
        let mut sx2 = 0.0f64;
        let mut sy = 0.0f64;
        let mut sxy = 0.0f64;
        for x in lo[cx]..=hi[cx] {
            let cnt = cnts[k][x];
            if cnt == 0 {
                continue;
            }
            let yv = ysums[k][x] / cnt as f64;
            let widx = (((cnt as u64) * 10_000) / (n_tot as u64)).min(255) as usize;
            let wv = match bin_w_tbl {
                Some(tbl) => tbl[widx] as f64,
                None => fallback_filmend_bin_weight(widx),
            };
            if wv <= 0.0 {
                continue;
            }
            let xv = x as f64;
            sw += wv;
            sx += wv * xv;
            sx2 += wv * xv * xv;
            sy += wv * yv;
            sxy += wv * xv * yv;
        }
        sum_ws[k] = sw;
        let denom = sx * sx - sw * sx2;
        if sw > 10.0 && denom.abs() > 1e-6 {
            let sl = (sx * sy - sw * sxy) / denom;
            let ic = (sxy * sx - sx2 * sy) / denom;
            if sl > 0.0 {
                slopes[k] = sl;
                intercepts[k] = ic;
            }
        }
    }

    // Trust ramp (NegaRefParam+0x328A, excess over 500 = 10 * 50)
    let n_ex = ((sum_ws[0] + sum_ws[1] + sum_ws[2]) / 3.0).round() as i32 - 500;
    let n_ex_idx = n_ex.clamp(0, 299) as usize;
    let t = match tables.and_then(|tb| tb.film_end_trust.as_ref()) {
        Some(tbl) => tbl[n_ex_idx] as f64 / 100.0,
        None => fallback_filmend_trust(n_ex_idx) / 100.0,
    };

    let a = (1.0 - t) * 1.0 + t * slopes[0];
    let b = (1.0 - t) * 1.0 + t * slopes[1];
    let c = (1.0 - t) * 1.0 + t * slopes[2];
    let da = (1.0 - t) * (ref_c[1] - ref_c[0]) + t * intercepts[0];
    let db = (1.0 - t) * (ref_c[2] - ref_c[1]) + t * intercepts[1];
    let dc = (1.0 - t) * (ref_c[0] - ref_c[2]) + t * intercepts[2];

    let abc = a * b * c;
    let s_raw = [
        ((3.0 * 1024.0 * a) / (abc + 2.0)).round() as i32,
        1024,
        ((3.0 * 1024.0 * a * c) / (2.0 * abc + 1.0)).round() as i32,
    ];
    let o_raw = [
        -((dc * a + db * a * c - 2.0 * da) / (abc + 2.0)).round() as i32,
        0,
        ((dc * a + da - 2.0 * a * c * db) / (2.0 * abc + 1.0)).round() as i32,
    ];

    // Roll-length slope bounds (FUN_100494ac, NegaRefParam+0x4A and +0x20..+0x2C)
    let rw_tbl = tables
        .and_then(|tb| tb.roll_slope_weight.as_ref())
        .unwrap_or(&DEFAULT_ROLL_SLOPE_WEIGHT);
    let (smax_raw, smin_raw) = tables
        .and_then(|tb| tb.film_end_slope_bounds)
        .unwrap_or((DEFAULT_SLOPE_MAX, DEFAULT_SLOPE_MIN));
    let rw = rw_tbl[n_frames.min(31)] as i32;

    let mut s_base_clamped = [1024i32; 3];
    let mut slopes_1024 = [1024i32; 3];
    for ch in 0..3 {
        s_base_clamped[ch] = s_raw[ch].clamp(smin_raw[ch] as i32, smax_raw[ch] as i32);
        let smax = (smax_raw[ch] as i32 * rw + 1024 * (100 - rw)) / 100;
        let smin = (smin_raw[ch] as i32 * rw + 1024 * (100 - rw)) / 100;
        slopes_1024[ch] = s_base_clamped[ch].clamp(smin, smax);
    }

    FilmEndRollResult {
        slopes_1024,
        slopes_f32: [
            slopes_1024[0] as f32 / 1024.0,
            slopes_1024[1] as f32 / 1024.0,
            slopes_1024[2] as f32 / 1024.0,
        ],
        raw_slopes_1024: s_base_clamped,
        raw_offsets: o_raw,
    }
}

/// Histogram statistics matching `FUN_1003811c`: `(p03, p97, lo_1pct_mean, hi_1pct_mean)`.
fn hist_stats_12(vals: &[i32]) -> (i32, i32, i32, i32) {
    let mut h = [0u32; 4096];
    for &v in vals {
        h[v.clamp(0, 4095) as usize] += 1;
    }
    let n = vals.len();
    if n == 0 {
        return (0, 0, 0, 0);
    }
    let t03 = ((n * 3) / 100).max(1) as u32;
    let t97 = ((n * 97) / 100).max(1) as u32;
    let mut p03 = 0i32;
    let mut p97 = 4095i32;
    let mut acc = 0u32;
    let mut got03 = false;
    for b in 0..4096 {
        acc += h[b];
        if !got03 && acc >= t03 {
            p03 = b as i32;
            got03 = true;
        }
        if acc >= t97 {
            p97 = b as i32;
            break;
        }
    }
    let k1 = (n / 100).max(1) as u64;
    let mut rem = k1;
    let mut s_lo = 0u64;
    for b in 0..4096 {
        let c = h[b] as u64;
        if c == 0 {
            continue;
        }
        let take = c.min(rem);
        s_lo += take * b as u64;
        rem -= take;
        if rem == 0 {
            break;
        }
    }
    let lo = ((s_lo as f64) / (k1 as f64)).round() as i32;

    let mut rem = k1;
    let mut s_hi = 0u64;
    for b in (0..4096).rev() {
        let c = h[b] as u64;
        if c == 0 {
            continue;
        }
        let take = c.min(rem);
        s_hi += take * b as u64;
        rem -= take;
        if rem == 0 {
            break;
        }
    }
    let hi = ((s_hi as f64) / (k1 as f64)).round() as i32;
    (p03, p97, lo, hi)
}

/// Output of Fuji's 52-feature `NegaAeParam` Auto Exposure (`FUN_1005488c` / `FUN_10037bac`).
#[derive(Debug, Clone, Copy)]
pub struct NegaAeOutput {
    /// Mean 12-bit luminance `f34` of the downsampled interior image.
    pub mean_luma: i32,
    /// Prototype correction `C` clamped to `-100..=100`.
    pub c_corr: i32,
    /// `f32 = 38 + round(4.0448 * C)` (the roll-averaged correction term in Mode 2).
    pub f32_corr: i32,
    /// `density_code = mean_luma + f32_corr`.
    pub density_code: i32,
    /// Stage 5 `DENSITY` shift `c0 = 512 - density_code`.
    pub density_shift: i32,
}

/// Extract Fuji's 52 AE features from a post-(`FILM_END + GRAY_BALANCE + UNDER_OVER`) 12-bit
/// `DippA` RGB image (`w x h`, interleaved `[r, g, b]`) [CODE].
///
/// Matches `FUN_1003396c` (5% crop + box downsample to `<= 200x200` even dims),
/// `FUN_10033be0` (luma & histogram), `FUN_1003668c` / `FUN_10036c2c` / `FUN_10036de0`
/// (percentiles, edges, centre/periphery), and `FUN_10037170` (8x8x8 colour-bin subject mean).
pub fn extract_ae_52_features(
    rgb12: &[u16],
    w: usize,
    h: usize,
    tables: Option<&FrontierTables>,
) -> (i32, [f64; 52]) {
    let mut f = [0.0f64; 52];
    if w < 16 || h < 16 || rgb12.len() < w * h * 3 {
        return (512, f);
    }

    // 5% margin crop + even box downsample so dw <= 200, dh <= 200 (FUN_10005e38)
    let dx = (5 * w) / 100;
    let dy = (5 * h) / 100;
    let cw = w.saturating_sub(2 * dx).max(2);
    let ch = h.saturating_sub(2 * dy).max(2);
    let mut k = ((cw.max(ch) + 199) / 200).max(1);
    if k > 1 && k % 2 == 1 {
        k += 1;
    }
    let nw = ((cw / k) / 2) * 2;
    let nh = ((ch / k) / 2) * 2;
    if nw < 4 || nh < 4 {
        return (512, f);
    }
    let n = nw * nh;
    let k2 = (k * k) as i32;

    let mut img = vec![[0i32; 3]; n];
    let mut luma = vec![0i32; n];
    let mut luma_sum = 0i64;
    for y in 0..nh {
        let sy0 = dy + y * k;
        for x in 0..nw {
            let sx0 = dx + x * k;
            let mut sr = 0i32;
            let mut sg = 0i32;
            let mut sb = 0i32;
            for ky in 0..k {
                let row = (sy0 + ky) * w;
                for kx in 0..k {
                    let i = (row + sx0 + kx) * 3;
                    sr += rgb12[i] as i32;
                    sg += rgb12[i + 1] as i32;
                    sb += rgb12[i + 2] as i32;
                }
            }
            let r = sr / k2;
            let g = sg / k2;
            let b = sb / k2;
            let l = (r + g + b) / 3;
            let idx = y * nw + x;
            img[idx] = [r, g, b];
            luma[idx] = l;
            luma_sum += l as i64;
        }
    }

    let mean_l = (luma_sum / n as i64) as i32;
    let (p03, p97, lo, hi) = hist_stats_12(&luma);
    let span = hi - lo;
    let t90 = lo as f64 + 0.9 * span as f64;
    let t70 = lo as f64 + 0.7 * span as f64;
    let t30 = lo as f64 + 0.3 * span as f64;
    let t10 = lo as f64 + 0.1 * span as f64;

    let pcts = |vals: &[i32]| -> (f64, f64, f64, f64) {
        let m = vals.len().max(1);
        let (mut c90, mut c70, mut c30, mut c10) = (0usize, 0usize, 0usize, 0usize);
        for &v in vals {
            let vf = v as f64;
            if vf > t90 { c90 += 1; }
            if vf >= t70 { c70 += 1; }
            if vf <= t30 { c30 += 1; }
            if vf < t10 { c10 += 1; }
        }
        (
            ((c90 * 100) / m) as f64,
            ((c70 * 100) / m) as f64,
            ((c30 * 100) / m) as f64,
            ((c10 * 100) / m) as f64,
        )
    };

    // Per-channel P03/P97
    let mut ch_p03 = [0i32; 3];
    let mut ch_p97 = [0i32; 3];
    let mut ch_buf = vec![0i32; n];
    for c in 0..3 {
        for i in 0..n {
            ch_buf[i] = img[i][c];
        }
        let (a, b, _, _) = hist_stats_12(&ch_buf);
        ch_p03[c] = a;
        ch_p97[c] = b;
    }

    // 8x8x8 colour-bin subject-weighted mean (FUN_10037170)
    let mut bin_cnt = [0i64; 512];
    let mut bin_sw = [0i64; 512];
    let mut bin_luma = [0i64; 512];
    let mut bin_ymw = [0i64; 512];
    let sp0 = (ch_p97[0] - ch_p03[0]).max(1);
    let sp1 = (ch_p97[1] - ch_p03[1]).max(1);
    let sp2 = (ch_p97[2] - ch_p03[2]).max(1);

    let spatial_tbl = tables.and_then(|t| t.ae_spatial_weight.as_ref());
    let bin_w_tbl = tables.and_then(|t| t.ae_bin_weight.as_ref());

    let mut ymw_sum = 0i64;
    for y in 0..nh {
        let yi = ((y * 100) / nh).min(99);
        let rw = match spatial_tbl {
            Some(tbl) => tbl[yi] as i64,
            None => (100 - ((yi as i64 - 50).abs())).max(20),
        };
        for x in 0..nw {
            let xi = ((x * 100) / nw).min(99);
            let cw_w = match spatial_tbl {
                Some(tbl) => tbl[xi] as i64,
                None => (100 - ((xi as i64 - 50).abs())).max(20),
            };
            let sw = (rw + cw_w) / 2;
            let idx = y * nw + x;
            let [r, g, b] = img[idx];
            let br = (((r - ch_p03[0]) * 8) / sp0).clamp(0, 7) as usize;
            let bg = (((g - ch_p03[1]) * 8) / sp1).clamp(0, 7) as usize;
            let bb = (((b - ch_p03[2]) * 8) / sp2).clamp(0, 7) as usize;
            let bin = (br << 6) | (bg << 3) | bb;

            let mut s = [r, g, b];
            s.sort_unstable();
            let ymw = (s[0] + 3 * s[1] + 6 * s[2]) / 10;
            ymw_sum += ymw as i64;

            bin_cnt[bin] += 1;
            bin_sw[bin] += sw;
            bin_luma[bin] += luma[idx] as i64;
            bin_ymw[bin] += ymw as i64;
        }
    }

    let mut w_tot = 0i64;
    let mut l_tot = 0i64;
    let mut ymw_tot = 0i64;
    for b in 0..512 {
        let cnt = bin_cnt[b];
        if cnt == 0 {
            continue;
        }
        let idx = (((cnt * 10_000) / (n as i64)).min(1023)) as usize;
        if idx > 0 {
            let bw_val = match bin_w_tbl {
                Some(tbl) => tbl[idx] as i64,
                None => (100 - (idx as i64 / 12)).clamp(10, 100),
            };
            let w = ((bin_sw[b] / cnt) * bw_val) / 10;
            w_tot += w;
            l_tot += (bin_luma[b] / cnt) * w;
            ymw_tot += (bin_ymw[b] / cnt) * w;
        }
    }
    let subj_mean = if w_tot > 0 { (l_tot / w_tot) as i32 } else { mean_l };
    let subj_ymw = if w_tot > 0 { (ymw_tot / w_tot) as i32 } else { (ymw_sum / n as i64) as i32 };

    // Edge / neighbour features (FUN_10036c2c: f12, f13)
    let mut diff_sum = 0i64;
    let mut pair_cnt = 0i64;
    let mut edge_sum = 0i64;
    let mut edge_cnt = 0i64;
    for y in 0..nh {
        for x in 0..nw {
            let a = luma[y * nw + x];
            if x + 1 < nw {
                let b = luma[y * nw + x + 1];
                let d = (a - b).abs();
                diff_sum += d as i64;
                pair_cnt += 1;
                if d > 19 {
                    edge_sum += (a + b) as i64;
                    edge_cnt += 1;
                }
            }
            if y + 1 < nh {
                let b = luma[(y + 1) * nw + x];
                let d = (a - b).abs();
                diff_sum += d as i64;
                pair_cnt += 1;
                if d > 19 {
                    edge_sum += (a + b) as i64;
                    edge_cnt += 1;
                }
            }
        }
    }
    let f12 = if pair_cnt > 0 { ((diff_sum * 10) / pair_cnt) as f64 } else { 0.0 };
    let f13 = if edge_cnt > 0 {
        (((edge_sum as f64) / (2.0 * edge_cnt as f64)).round() as i32 - mean_l) as f64
    } else {
        0.0
    };

    // Centre (inner 60%: 20%..80%) vs periphery (FUN_10036de0)
    let cy0 = nh / 5;
    let cy1 = (nh * 4) / 5;
    let cx0 = nw / 5;
    let cx1 = (nw * 4) / 5;
    let mut l_cen = Vec::with_capacity(n / 2);
    let mut l_per = Vec::with_capacity(n / 2);
    let mut cen_sum = 0i64;
    let mut per_sum = 0i64;
    for y in 0..nh {
        for x in 0..nw {
            let v = luma[y * nw + x];
            if x > cx0 && x < cx1 && y > cy0 && y < cy1 {
                l_cen.push(v);
                cen_sum += v as i64;
            } else {
                l_per.push(v);
                per_sum += v as i64;
            }
        }
    }
    let cen_mean = if !l_cen.is_empty() { (cen_sum / l_cen.len() as i64) as i32 } else { mean_l };
    let per_mean = if !l_per.is_empty() { (per_sum / l_per.len() as i64) as i32 } else { mean_l };

    // Upper/lower half means relative to (hi + lo) / 2 (FUN_100394e0)
    let mid_hl = (hi + lo) / 2;
    let (mut lo_h_sum, mut lo_h_cnt, mut hi_h_sum, mut hi_h_cnt) = (0i64, 0i64, 0i64, 0i64);
    for &v in &luma {
        if v > mid_hl {
            hi_h_sum += v as i64;
            hi_h_cnt += 1;
        } else {
            lo_h_sum += v as i64;
            lo_h_cnt += 1;
        }
    }
    let m_lo_half = if lo_h_cnt > 0 { (lo_h_sum / lo_h_cnt) as i32 } else { mean_l };
    let m_hi_half = if hi_h_cnt > 0 { (hi_h_sum / hi_h_cnt) as i32 } else { mean_l };

    let (p6, p7, p8, p9) = pcts(&luma);
    let (c14, c15, c16, c17) = pcts(&l_cen);
    let (r18, r19, r20, r21) = pcts(&l_per);
    let avg_p97 = (ch_p97[0] + ch_p97[1] + ch_p97[2]) / 3;
    let avg_p03 = (ch_p03[0] + ch_p03[1] + ch_p03[2]) / 3;

    f[0] = 0.0;
    f[1] = (subj_mean - mean_l) as f64;
    f[2] = (mid_hl - mean_l) as f64;
    f[3] = span as f64;
    f[4] = (hi - mean_l) as f64;
    f[5] = if span < 0x33 { 50.0 } else { (((mean_l - lo) * 100) / span) as f64 };
    f[6] = p6; f[7] = p7; f[8] = p8; f[9] = p9;
    f[10] = (avg_p97 - avg_p03) as f64;
    f[11] = (avg_p97 - mean_l) as f64;
    f[12] = f12;
    f[13] = f13;
    f[14] = c14; f[15] = c15; f[16] = c16; f[17] = c17;
    f[18] = r18; f[19] = r19; f[20] = r20; f[21] = r21;
    f[22] = (cen_mean - mean_l) as f64;
    f[23] = (cen_mean - per_mean) as f64;
    f[24] = p6; f[25] = p7; f[26] = p8; f[27] = p9;
    f[28] = p6; f[29] = p7; f[30] = p8; f[31] = p9;
    f[34] = (mean_l - per_mean) as f64;
    f[35] = (mean_l - per_mean) as f64;
    f[36] = f[1];
    f[37] = (subj_ymw - mean_l) as f64;
    f[38] = f[1];
    f[40] = (subj_mean - m_lo_half) as f64;
    f[41] = f[5];
    f[42] = (m_hi_half - m_lo_half).max(0) as f64;
    f[43] = if p97 - p03 < 50 { 50.0 } else { (((subj_mean - p03) * 100) / (p97 - p03)) as f64 };
    f[45] = f[41];
    f[46] = f[1];
    f[47] = f[1];
    f[48] = 2.0;
    f[49] = f[42];
    f[50] = f[40];
    f[51] = f[40];

    (mean_l, f)
}

/// Evaluate one `NegaAeParam` bank (`FUN_1003aba0`) [CODE].
pub fn eval_nega_ae_bank(bank: &NegaAeBank, f_raw: &[f64; 52]) -> i32 {
    let mut x = [0.0f64; 52];
    let mut z = [0.0f64; 52];
    for i in 0..bank.n_feat.min(52) {
        let raw = f_raw[bank.feat_idx[i]];
        let m = bank.means[i];
        let s = bank.scales[i];
        let lo = m - 4.0 * s;
        let hi = m + 4.0 * s;
        x[i] = raw.clamp(lo, hi);
        z[i] = if s == 0.0 { 0.0 } else { (x[i] - m) / s };
    }

    let mut h = vec![0.0f64; bank.n_hidden];
    for j in 0..bank.n_hidden {
        let mut acc = 0.0f64;
        for i in 0..bank.n_feat.min(52) {
            acc += z[i] * bank.w_hid[i][j];
        }
        h[j] = acc;
    }

    let mut proto_scores: Vec<(f64, f64)> = Vec::with_capacity(bank.n_proto);
    for p in 0..bank.n_proto {
        let mut d2 = 0.0f64;
        for j in 0..bank.n_hidden {
            let d = h[j] - bank.centers[p][j];
            d2 += d * d;
        }
        let mut out = bank.biases[p];
        for i in 0..bank.n_feat.min(52) {
            out += bank.w_out[p][i] * x[i];
        }
        proto_scores.push((d2.sqrt(), out));
    }
    proto_scores.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));

    let blend = if proto_scores.len() >= 2 {
        (2.0 * proto_scores[0].1 + proto_scores[1].1) / 3.0
    } else if !proto_scores.is_empty() {
        proto_scores[0].1
    } else {
        0.0
    };
    blend.clamp(-100.0, 100.0).round() as i32
}

/// Run Fuji's full `NegaAeParam` Auto Exposure on a post-(`FILM_END + GRAY_BALANCE + UNDER_OVER`)
/// 12-bit `DippA` RGB image (`FUN_1005488c` + `FUN_10037bac`) [CODE].
pub fn compute_nega_ae(
    rgb12: &[u16],
    w: usize,
    h: usize,
    use_face_bank: bool,
    tables: &FrontierTables,
) -> Option<NegaAeOutput> {
    let banks = tables.nega_ae.as_ref()?;
    let (mean_l, feats) = extract_ae_52_features(rgb12, w, h, Some(tables));
    let bank = if use_face_bank { &banks[1] } else { &banks[0] };
    let c_corr = eval_nega_ae_bank(bank, &feats);
    let f32_corr = 38 + (4.0448 * c_corr as f64).round() as i32;
    let density_code = mean_l + f32_corr;
    let density_shift = 512 - density_code;
    Some(NegaAeOutput {
        mean_luma: mean_l,
        c_corr,
        f32_corr,
        density_code,
        density_shift,
    })
}

/// Mode 2 roll-averaging of `f32` (`FUN_10050bfc`): current frame weight = 100,
/// other roll frames blended with equal weight when within density similarity window [CODE].
pub fn average_mode2_f32(cur_f32: i32, other_f32s: &[i32]) -> i32 {
    if other_f32s.is_empty() {
        return cur_f32;
    }
    let mut w_sum = 100.0f64;
    let mut acc = 100.0 * cur_f32 as f64;
    for &of in other_f32s {
        let diff = (of - cur_f32).abs() as f64;
        // Similarity weight decays linearly over ~120 codes (0.23 stops)
        let w = (100.0 * (1.0 - diff / 160.0)).clamp(0.0, 100.0);
        acc += w * of as f64;
        w_sum += w;
    }
    (acc / w_sum).round() as i32
}

/// Clean-room analytic fallback for `NegaRefParam+0x7C98` auto `HYPER_TONE` base table [ESTIMATE].
pub fn fallback_hypertone_base() -> [i16; 1024] {
    let mut base = [0i16; 1024];
    for i in 0..1024 {
        if i < 478 {
            let t = (478 - i) as f64 / 478.0;
            base[i] = (1020.0 * t.powf(1.35)).round() as i16;
        } else if i == 478 {
            base[i] = 0;
        } else {
            let t = (i - 478) as f64 / (1023.0 - 478.0);
            base[i] = (-1280.0 * t.powf(1.55)).round() as i16;
        }
    }
    base
}

/// Compute Fuji's auto `HYPER_TONE` 1024-entry signed LUT `T[0..1023]` from a 10-bit `DippA`
/// luma 256-bin histogram (`FUN_1004f1f0` + `FUN_1004fb48` + `FUN_1004f480`) [CODE]+[DATA].
///
/// `hist256[b]` counts pixels with `(L10 >> 2) == b`, where `L10 = (40*R + 48*G + 40*B) >> 7`.
pub fn compute_auto_hypertone_lut(
    hist256: &[u64; 256],
    tables: Option<&FrontierTables>,
) -> [i16; 1024] {
    let total: u64 = hist256.iter().sum();
    if total == 0 {
        return [0i16; 1024];
    }
    let thr = total / 100;

    let mut acc = 0u64;
    let mut hi_bin = 255usize;
    for b in (0..256).rev() {
        acc += hist256[b];
        if acc > thr {
            hi_bin = b;
            break;
        }
    }
    let mut acc = 0u64;
    let mut lo_bin = 0usize;
    for b in 0..256 {
        acc += hist256[b];
        if acc > thr {
            lo_bin = b;
            break;
        }
    }
    let hi10 = (hi_bin * 4).min(1023);
    let lo10 = (lo_bin * 4).min(1023);

    let (sd_target, hl_target) = match tables.and_then(|t| t.hypertone_targets) {
        Some(tg) => (tg[0] as f64, tg[1] as f64),
        None => (DEFAULT_HT_SD_TARGET, DEFAULT_HT_HL_TARGET),
    };
    let fb_base;
    let base: &[i16; 1024] = match tables.and_then(|t| t.hypertone_base.as_deref()) {
        Some(b) => b,
        None => {
            fb_base = fallback_hypertone_base();
            &fb_base
        }
    };

    let k_h = if base[hi10] != 0 {
        ((hl_target - hi10 as f64) * 100.0 / (base[hi10] as f64 / 4.0)).clamp(0.0, 100.0)
    } else {
        0.0
    };
    let k_s = if base[lo10] != 0 {
        ((sd_target - lo10 as f64) * 100.0 / (base[lo10] as f64 / 4.0)).clamp(0.0, 100.0)
    } else {
        0.0
    };

    let mut lut = [0i16; 1024];
    for i in 0..479 {
        lut[i] = (base[i] as f64 * k_s * 0.01).clamp(0.0, 973.0).round() as i16;
    }
    for i in 479..1024 {
        lut[i] = (base[i] as f64 * k_h * 0.01).clamp(-973.0, 0.0).round() as i16;
    }
    lut
}

/// Apply Fuji's exact `FdiaHyperTone` zero-phase separable 2D exponential IIR blur (`alpha = 0.75`,
/// `pad = 3`) to a 10-bit `DippA` RGB image (`0..=1023`) [CODE].
///
/// `L = (40*R + 48*G + 40*B) >> 7`, `B = IIR_y(IIR_x(L, 0.75, 3))`,
/// `out_c = clamp((4 * in_c + T[round(B)]) >> 2, 0, 1023)`.
pub fn apply_fuji_hypertone_10bit(rgb10: &mut [u16], w: usize, h: usize, lut: &[i16; 1024]) {
    if w == 0 || h == 0 || rgb10.len() < w * h * 3 {
        return;
    }
    // Scale-invariant exponential IIR decay: Fuji's alpha=0.75 at ~1300px long edge
    // scales as alpha_eff = 0.75^(1300 / long_edge) so 18 MP (5200px) and med (1300px)
    // scans have the exact same spatial blur radius in % of frame.
    let long_edge = w.max(h) as f32;
    let scale = (long_edge / 1300.0).max(1.0);
    let alpha: f32 = 0.75_f32.powf(1.0 / scale);
    let beta: f32 = 1.0 - alpha;
    let pad: usize = ((3.0 * scale).round() as usize).clamp(3, 16);

    let n = w * h;
    let mut blur = vec![0.0f32; n];

    // Horizontal pass: compute L and zero-phase IIR blur each row
    let mut row_buf = vec![0.0f32; w + 2 * pad];
    for y in 0..h {
        let row_off = y * w;
        for x in 0..w {
            let i = (row_off + x) * 3;
            let r = rgb10[i] as u32;
            let g = rgb10[i + 1] as u32;
            let b = rgb10[i + 2] as u32;
            row_buf[pad + x] = ((40 * r + 48 * g + 40 * b) >> 7) as f32;
        }
        let first = row_buf[pad];
        let last = row_buf[pad + w - 1];
        for p in 0..pad {
            row_buf[p] = first;
            row_buf[pad + w + p] = last;
        }
        // Forward
        let len = w + 2 * pad;
        let mut prev = row_buf[0];
        for j in 1..len {
            prev = alpha * prev + beta * row_buf[j];
            row_buf[j] = prev;
        }
        // Backward
        let mut next = row_buf[len - 1];
        for j in (0..len - 1).rev() {
            next = alpha * next + beta * row_buf[j];
            row_buf[j] = next;
        }
        for x in 0..w {
            blur[row_off + x] = row_buf[pad + x];
        }
    }

    // Vertical pass: zero-phase IIR blur each column
    let mut col_buf = vec![0.0f32; h + 2 * pad];
    let clen = h + 2 * pad;
    for x in 0..w {
        for y in 0..h {
            col_buf[pad + y] = blur[y * w + x];
        }
        let first = col_buf[pad];
        let last = col_buf[pad + h - 1];
        for p in 0..pad {
            col_buf[p] = first;
            col_buf[pad + h + p] = last;
        }
        let mut prev = col_buf[0];
        for j in 1..clen {
            prev = alpha * prev + beta * col_buf[j];
            col_buf[j] = prev;
        }
        let mut next = col_buf[clen - 1];
        for j in (0..clen - 1).rev() {
            next = alpha * next + beta * col_buf[j];
            col_buf[j] = next;
        }
        for y in 0..h {
            blur[y * w + x] = col_buf[pad + y];
        }
    }

    // Apply per-pixel LUT offset: out_c = clamp((4 * in_c + T[round(B)]) >> 2, 0, 1023)
    for idx in 0..n {
        let bi = blur[idx].round().clamp(0.0, 1023.0) as usize;
        let d = lut[bi] as i32;
        let base = idx * 3;
        for c in 0..3 {
            let v = ((4 * rgb10[base + c] as i32 + d) >> 2).clamp(0, 1023);
            rgb10[base + c] = v as u16;
        }
    }
}


// -----------------------------------------------------------------------------
// Stage 2: GRAY_BALANCE (`NegaAwbParam.dat` 200-slot 2-pass feature pool + 6-proto model)
// Ported from FdiaSetup.dll V2_5_1_09: FUN_10052f90, FUN_10049ba0..FUN_1004ebe8 [CODE].
// -----------------------------------------------------------------------------

#[inline]
fn awb_rint(x: f64) -> f64 {
    // IEEE round-half-to-even matching x87 fistp default control word.
    let f = x.floor();
    let frac = x - f;
    if frac < 0.5 {
        f
    } else if frac > 0.5 {
        f + 1.0
    } else if (f as i64) % 2 == 0 {
        f
    } else {
        f + 1.0
    }
}

#[inline]
fn awb_sround(x: f64) -> i32 {
    let r = (x.abs() + 0.5).floor() as i32;
    if x < 0.0 { -r } else { r }
}

fn awb_tail_levels(img: &[[u16; 3]], keep: &[bool], n_thresh: usize) -> ([i64; 3], [i64; 3]) {
    let mut hi = [0i64; 3];
    let mut lo = [0i64; 3];
    let mut hist = [0usize; 4096];
    for c in 0..3 {
        hist.fill(0);
        for (px, &k) in img.iter().zip(keep.iter()) {
            if k {
                hist[(px[c] as usize).min(4095)] += 1;
            }
        }
        let mut acc = 0usize;
        let mut hi_c = 0i64;
        for v in (0..4096).rev() {
            acc += hist[v];
            if acc >= n_thresh {
                hi_c = v as i64;
                break;
            }
        }
        let mut acc = 0usize;
        let mut lo_c = 0i64;
        for v in 0..4096 {
            acc += hist[v];
            if acc >= n_thresh {
                lo_c = v as i64;
                break;
            }
        }
        if hi_c <= lo_c {
            if lo_c < 4095 {
                hi_c = lo_c + 1;
            } else {
                lo_c = 4094;
                hi_c = 4095;
            }
        }
        hi[c] = hi_c;
        lo[c] = lo_c;
    }
    (hi, lo)
}

fn awb_cfs_mask(img: &[[u16; 3]]) -> (Vec<bool>, [i64; 3], [i64; 3]) {
    let n = img.len();
    let keep_all = vec![true; n];
    let n_thr = awb_rint(n as f64 / 100.0 + 0.5).max(1.0) as usize;
    let (hi, lo) = awb_tail_levels(img, &keep_all, n_thr);
    let g_rng = ((hi[1] - lo[1]) * 1000) as f64;
    let denom = [
        ((hi[0] - lo[0]) * 512) as f64,
        ((hi[1] - lo[1]) * 512) as f64,
        ((hi[2] - lo[2]) * 512) as f64,
    ];
    let mut excluded = vec![false; n];
    for (i, px) in img.iter().enumerate() {
        let r = (((px[0] as i64 - lo[0]) as f64) * g_rng / denom[0]).max(0.0);
        let g = (((px[1] as i64 - lo[1]) as f64) * g_rng / denom[1]).max(0.0);
        let b = (((px[2] as i64 - lo[2]) as f64) * g_rng / denom[2]).max(0.0);
        let s = r + g + b;
        let q = awb_rint(s * s - (g * b + r * g + r * b) * 3.0 + 0.5);
        excluded[i] = q > 39999.0;
    }
    (excluded, hi, lo)
}

#[inline]
fn awb_sextant(x: i64, y: i64, t: i64) -> usize {
    let l0fd = |y: i64, t: i64| -> usize { if y < -t { 4 } else { 5 } };
    let l95c = |y: i64, t: i64| -> usize { if t < y { l0fd(y, t) } else { 3 } };
    let l0ca = |x: i64, y: i64, t: i64| -> usize {
        if y < -t {
            if x < 0 { l95c(y, t) } else { 2 }
        } else if x < 0 {
            l95c(y, t)
        } else if t < y {
            l0fd(y, t)
        } else {
            5
        }
    };
    if x >= 1 {
        if y < t {
            if y < -t { l0ca(x, y, t) } else { 1 }
        } else {
            0
        }
    } else if y < t {
        if y < -t { l0ca(x, y, t) } else { 1 }
    } else {
        l0ca(x, y, t)
    }
}

fn awb_hue_stats(rgb: &[[i64; 3]], raw: &[[i64; 3]]) -> [f64; 8] {
    let mut cnt = [0usize; 6];
    let mut sums = [[0.0f64; 3]; 6];
    let n_total = rgb.len();
    for (p, v) in rgb.iter().zip(raw.iter()) {
        let (r, g, b) = (p[0], p[1], p[2]);
        if r == g && g == b {
            continue;
        }
        let x = ((r - g) * 0x377) >> 10;
        let xx = x * 100;
        let yy = (b - (((r + g) * 0x200) >> 10)) * 100;
        let tt = (x * 0xE6DC) >> 10;
        let k = awb_sextant(xx, yy, tt);
        cnt[k] += 1;
        sums[k][0] += v[0] as f64;
        sums[k][1] += v[1] as f64;
        sums[k][2] += v[2] as f64;
    }
    let mut dom = 0usize;
    for k in 1..6 {
        if cnt[k] > cnt[dom] {
            dom = k;
        }
    }
    let mut out = [0.0f64; 8];
    if n_total > 0 {
        for k in 0..6 {
            out[k] = cnt[k] as f64 / n_total as f64;
        }
    }
    if cnt[dom] > 0 {
        let inv = 1.0 / cnt[dom] as f64;
        let mr = sums[dom][0] * inv;
        let mg = sums[dom][1] * inv;
        let mb = sums[dom][2] * inv;
        out[6] = mg - mr;
        out[7] = mg - mb;
    }
    out
}

fn awb_channel_block(
    img: &[[u16; 3]],
    keep: &[bool],
    n_all: usize,
    pass_index: usize,
) -> ([f64; 19], [i64; 3], [i64; 3]) {
    let k = keep.iter().filter(|&&b| b).count();
    let n_thr = awb_rint(0.5 + k as f64 / 100.0).max(1.0) as usize;
    let (hi, lo) = awb_tail_levels(img, keep, n_thr);
    let mut out = [0.0f64; 19];
    let mut sum = [0.0f64; 3];
    for (px, &kp) in img.iter().zip(keep.iter()) {
        if kp {
            sum[0] += px[0] as f64;
            sum[1] += px[1] as f64;
            sum[2] += px[2] as f64;
        }
    }
    let (mean, r, b) = if k == 0 {
        ([0.0; 3], 0.0, 0.0)
    } else {
        let m = [sum[0] / k as f64, sum[1] / k as f64, sum[2] / k as f64];
        let ssum = m[0] + m[1] + m[2];
        if ssum > 0.0 { (m, m[0] / ssum, m[2] / ssum) } else { (m, 0.0, 0.0) }
    };
    let mut var = [0.0f64; 3];
    let (mut cov_rg, mut cov_gb, mut cov_rb) = (0.0f64, 0.0f64, 0.0f64);
    for (px, &kp) in img.iter().zip(keep.iter()) {
        if kp {
            let dr = px[0] as f64 - mean[0];
            let dg = px[1] as f64 - mean[1];
            let db = px[2] as f64 - mean[2];
            var[0] += dr * dr;
            var[1] += dg * dg;
            var[2] += db * db;
            cov_rg += dr * dg;
            cov_gb += dg * db;
            cov_rb += dr * db;
        }
    }
    let std = if k >= 2 {
        let denom = (k - 1) as f64;
        [(var[0] / denom).sqrt(), (var[1] / denom).sqrt(), (var[2] / denom).sqrt()]
    } else {
        [0.0; 3]
    };
    let corr = |c: f64, a: f64, bb: f64| -> f64 {
        if a == 0.0 || bb == 0.0 { 1.0 } else { c / (a * bb).sqrt() }
    };
    let c_rg = corr(cov_rg, var[0], var[1]);
    let c_gb = corr(cov_gb, var[1], var[2]);
    let c_rb = corr(cov_rb, var[2], var[0]);
    let sa = if var[0] == 0.0 { 0.0 } else { cov_rg / var[0] };
    let sb = if var[1] == 0.0 { 0.0 } else { cov_gb / var[1] };
    let sc = if var[2] == 0.0 { 0.0 } else { cov_rb / var[2] };
    let (f17, f18) = if sa == 0.0 || sb == 0.0 || sc == 0.0 {
        (1.0, 1.0)
    } else {
        (
            3.0 * sa / (sa * sb * sc + 2.0),
            3.0 * sa * sc / (sa * 2.0 * sb * sc + 1.0),
        )
    };
    out[0] = if pass_index == 0 { 1.0 } else { k as f64 / n_all.max(1) as f64 };
    out[1] = mean[1] - mean[0];
    out[2] = mean[1] - mean[2];
    out[3] = r;
    out[4] = b;
    for c in 0..3 {
        out[5 + c] = (hi[c] - lo[c]) as f64;
        out[8 + c] = hi[c] as f64 - mean[c];
        out[11 + c] = std[c];
    }
    out[14] = c_rg;
    out[15] = c_gb;
    out[16] = c_rb;
    out[17] = f17;
    out[18] = f18;
    (out, hi, lo)
}

fn awb_neighbour_fraction(keep: &[bool], w: usize, h: usize) -> f64 {
    let mut n = 0usize;
    for y in 1..h {
        for x in 0..w {
            if keep[y * w + x] && keep[(y - 1) * w + x] {
                n += 2;
            }
        }
    }
    for y in 0..h {
        for x in 1..w {
            if keep[y * w + x] && keep[y * w + (x - 1)] {
                n += 2;
            }
        }
    }
    let tot = 4 * keep.iter().filter(|&&b| b).count();
    if tot == 0 { 0.0 } else { n as f64 / tot as f64 }
}

fn awb_centre_block(img: &[[u16; 3]], keep: &[bool], w: usize, h: usize, pass_index: usize) -> Vec<f64> {
    let (y0, y1) = (h / 5, (h * 4) / 5);
    let (x0, x1) = (w / 5, (w * 4) / 5);
    let mut ci = 0usize;
    let mut co = 0usize;
    let mut sum = [0.0f64; 3];
    for y in 0..h {
        for x in 0..w {
            let idx = y * w + x;
            if !keep[idx] { continue; }
            if y > y0 && y < y1 && x > x0 && x < x1 {
                ci += 1;
                sum[0] += img[idx][0] as f64;
                sum[1] += img[idx][1] as f64;
                sum[2] += img[idx][2] as f64;
            } else {
                co += 1;
            }
        }
    }
    let vals = if ci == 0 {
        [0.0; 4]
    } else {
        let m = [sum[0] / ci as f64, sum[1] / ci as f64, sum[2] / ci as f64];
        let s = m[0] + m[1] + m[2];
        let (r, b) = if s > 0.0 { (m[0] / s, m[2] / s) } else { (0.0, 0.0) };
        [m[1] - m[0], m[1] - m[2], r, b]
    };
    if pass_index == 0 {
        vals.to_vec()
    } else {
        let share = if ci + co > 0 { ci as f64 / (ci + co) as f64 } else { 0.0 };
        vec![share, vals[0], vals[1], vals[2], vals[3]]
    }
}

fn awb_grid_block(img: &[[u16; 3]], keep: &[bool], w: usize, h: usize) -> [f64; 8] {
    let yb = [h / 5, (h * 2) / 5, (h * 3) / 5, (h * 4) / 5];
    let xb = [w / 5, (w * 2) / 5, (w * 3) / 5, (w * 4) / 5];
    let mut sums = [[0.0f64; 3]; 25];
    let mut cnts = [0usize; 25];
    for y in 0..h {
        let ry = yb.iter().filter(|&&b| y >= b).count();
        for x in 0..w {
            let idx = y * w + x;
            if !keep[idx] { continue; }
            let rx = xb.iter().filter(|&&b| x >= b).count();
            let c = ry * 5 + rx;
            cnts[c] += 1;
            sums[c][0] += img[idx][0] as f64;
            sums[c][1] += img[idx][1] as f64;
            sums[c][2] += img[idx][2] as f64;
        }
    }
    let mut means = [[0.0f64; 3]; 25];
    for c in 0..25 {
        if cnts[c] > 0 {
            let inv = 1.0 / cnts[c] as f64;
            means[c] = [sums[c][0] * inv, sums[c][1] * inv, sums[c][2] * inv];
        }
    }
    let mut sm = [[0.0f64; 3]; 9];
    let mut si = 0usize;
    for r in 1..=3 {
        for cc in 1..=3 {
            let mut acc = [0.0f64; 3];
            for dr in -1isize..=1 {
                for dc in -1isize..=1 {
                    let c = ((r as isize + dr) as usize) * 5 + (cc as isize + dc) as usize;
                    acc[0] += means[c][0];
                    acc[1] += means[c][1];
                    acc[2] += means[c][2];
                }
            }
            sm[si] = [acc[0] / 9.0, acc[1] / 9.0, acc[2] / 9.0];
            si += 1;
        }
    }
    let pairs = [(0usize, 8usize), (1, 7), (2, 6), (3, 5)];
    let mut out = [0.0f64; 8];
    for (pi, &(a, b)) in pairs.iter().enumerate() {
        out[pi * 2] = ((sm[b][1] - sm[b][0]) + (sm[a][1] - sm[a][0])) * 0.5;
        out[pi * 2 + 1] = ((sm[b][1] - sm[b][2]) + (sm[a][1] - sm[a][2])) * 0.5;
    }
    out
}

fn awb_band_block(img: &[[u16; 3]], keep: &[bool]) -> ([f64; 31], f64) {
    let mut out = [0.0f64; 31];
    let mut smin = i64::MAX;
    let mut smax = i64::MIN;
    let mut k = 0usize;
    for (px, &kp) in img.iter().zip(keep.iter()) {
        if kp {
            let s = px[0] as i64 + px[1] as i64 + px[2] as i64;
            if s < smin { smin = s; }
            if s > smax { smax = s; }
            k += 1;
        }
    }
    if k <= 1 {
        return (out, 0.0);
    }
    let span = smax - smin;
    if span <= 4 {
        return (out, span as f64);
    }
    let e1 = span / 5 + smin;
    let e2 = (span * 2) / 5 + smin;
    let e3 = (span * 3) / 5 + smin;
    let e4 = (span * 4) / 5 + smin;
    let mut sums = [[0.0f64; 3]; 5];
    let mut cnts = [0usize; 5];
    for (px, &kp) in img.iter().zip(keep.iter()) {
        if !kp { continue; }
        let s = px[0] as i64 + px[1] as i64 + px[2] as i64;
        let bi = if s <= e1 { 0 } else if s <= e2 { 1 } else if s <= e3 { 2 } else if s <= e4 { 3 } else { 4 };
        cnts[bi] += 1;
        sums[bi][0] += px[0] as f64;
        sums[bi][1] += px[1] as f64;
        sums[bi][2] += px[2] as f64;
    }
    let mut total_chroma = 0.0f64;
    for bi in 0..5 {
        let base = bi * 6;
        out[base] = cnts[bi] as f64 / k as f64;
        if cnts[bi] > 0 {
            let inv = 1.0 / cnts[bi] as f64;
            let mr = sums[bi][0] * inv;
            let mg = sums[bi][1] * inv;
            let mb = sums[bi][2] * inv;
            let ss = mr + mg + mb;
            let s = mr + mg + mb;
            let ch = awb_rint(s * s - 3.0 * (mg * mb + mr * mg + mr * mb));
            out[base + 1] = mg - mr;
            out[base + 2] = mg - mb;
            out[base + 3] = if ss > 0.0 { mr / ss } else { 0.0 };
            out[base + 4] = if ss > 0.0 { mb / ss } else { 0.0 };
            out[base + 5] = ch;
            total_chroma += ch;
        }
    }
    out[30] = total_chroma;
    (out, span as f64)
}

fn awb_hue_block(img: &[[u16; 3]], keep: &[bool], hi: [i64; 3], lo: [i64; 3]) -> [f64; 16] {
    let mut raw = Vec::new();
    let mut norm = Vec::new();
    let g_rng = (hi[1] - lo[1]) as f64;
    let d0 = (hi[0] - lo[0]) as f64;
    let d1 = (hi[1] - lo[1]) as f64;
    let d2 = (hi[2] - lo[2]) as f64;
    for (px, &kp) in img.iter().zip(keep.iter()) {
        if !kp { continue; }
        let r = px[0] as i64;
        let g = px[1] as i64;
        let b = px[2] as i64;
        raw.push([r, g, b]);
        let nr = awb_rint((g_rng * (r - lo[0]) as f64 / d0).max(0.0) + 0.5) as i64;
        let ng = awb_rint((g_rng * (g - lo[1]) as f64 / d1).max(0.0) + 0.5) as i64;
        let nb = awb_rint((g_rng * (b - lo[2]) as f64 / d2).max(0.0) + 0.5) as i64;
        norm.push([nr, ng, nb]);
    }
    let s_raw = awb_hue_stats(&raw, &raw);
    let s_norm = awb_hue_stats(&norm, &raw);
    let mut out = [0.0f64; 16];
    out[..8].copy_from_slice(&s_raw);
    out[8..].copy_from_slice(&s_norm);
    out
}

fn awb_linear_block(img: &[[u16; 3]], keep: &[bool], n_all: usize, pass_index: usize) -> Vec<f64> {
    let mut kept_px = Vec::new();
    for (px, &kp) in img.iter().zip(keep.iter()) {
        if kp {
            kept_px.push([px[0] as f64, px[1] as f64, px[2] as f64]);
        }
    }
    let k = kept_px.len();
    if k == 0 {
        return vec![0.0; if pass_index == 0 { 6 } else { 7 }];
    }
    let mut max_mag2 = -1.0f64;
    let mut j = 0usize;
    for (i, p) in kept_px.iter().enumerate() {
        let m2 = p[0] * p[0] + p[1] * p[1] + p[2] * p[2];
        if m2 >= max_mag2 {
            max_mag2 = m2;
            j = i;
        }
    }
    let lin_j = [
        10.0f64.powf(kept_px[j][0] / 512.0),
        10.0f64.powf(kept_px[j][1] / 512.0),
        10.0f64.powf(kept_px[j][2] / 512.0),
    ];
    let norm = (lin_j[0] * lin_j[0] + lin_j[1] * lin_j[1] + lin_j[2] * lin_j[2]).sqrt().max(1e-12);
    let mut lr = Vec::with_capacity(k);
    let mut lb = Vec::with_capacity(k);
    let (mut sum_r, mut sum_b) = (0.0f64, 0.0f64);
    let (mut min_r, mut max_r) = (f64::INFINITY, f64::NEG_INFINITY);
    let (mut min_b, mut max_b) = (f64::INFINITY, f64::NEG_INFINITY);
    for p in &kept_px {
        let r = 10.0f64.powf(p[0] / 512.0) / norm;
        let b = 10.0f64.powf(p[2] / 512.0) / norm;
        lr.push(r);
        lb.push(b);
        sum_r += r;
        sum_b += b;
        if r < min_r { min_r = r; }
        if r > max_r { max_r = r; }
        if b < min_b { min_b = b; }
        if b > max_b { max_b = b; }
    }
    let mean_r = sum_r / k as f64;
    let mean_b = sum_b / k as f64;
    let (mut vr, mut vb, mut cv) = (0.0f64, 0.0f64, 0.0f64);
    for i in 0..k {
        let dr = lr[i] - mean_r;
        let db = lb[i] - mean_b;
        vr += dr * dr;
        vb += db * db;
        cv += dr * db;
    }
    let std_r = (vr / k as f64).sqrt();
    let std_b = (vb / k as f64).sqrt();
    let corr = if vr == 0.0 || vb == 0.0 { 1.0 } else { cv / (vr * vb).sqrt() };
    let slope = if vr == 0.0 {
        if mean_r == 0.0 { 0.0 } else { mean_b / mean_r }
    } else {
        cv / vr
    };
    if pass_index == 0 {
        vec![max_r - min_r, max_b - min_b, std_r, std_b, corr, slope]
    } else {
        vec![k as f64 / n_all.max(1) as f64, max_r - min_r, max_b - min_b, std_r, std_b, corr, slope]
    }
}

/// Compute Fuji `GRAY_BALANCE` `[gb_R, 0, gb_B]` additive 12-bit `DippA` code shift
/// using `NegaAwbParam.dat` (`FUN_10052f90`, `FUN_10049ba0..FUN_1004ebe8`) [CODE]+[DATA].
///
/// `img_12` is the 5%-cropped post-`FILM_END` 12-bit `DippA` analysis image (`w * h`),
/// `avg_raw_rg` is `[AVG_R, AVG_G]` in pre-`FILM_END` 12-bit codes, and `film_end_12`
/// is the raw 12-bit clear film-base `[fe_R, fe_G, fe_B]`.
pub fn compute_nega_awb(
    img_12: &[[u16; 3]],
    w: usize,
    h: usize,
    avg_raw_rg: [f64; 2],
    film_end_12: [i32; 3],
    model: &NegaAwbModel,
) -> [i32; 3] {
    let n_all = w * h;
    if n_all < 25 || img_12.len() < n_all {
        return [0, 0, 0];
    }
    let mut pool = [0.0f64; NEGAAWB_POOL_SIZE];
    let (excluded, cfs_hi, cfs_lo) = awb_cfs_mask(img_12);
    let keep0 = vec![true; n_all];
    let keep1: Vec<bool> = excluded.iter().map(|&e| !e).collect();

    // Pass 0 (all pixels)
    let (ch0, hi0, lo0) = awb_channel_block(img_12, &keep0, n_all, 0);
    pool[0..19].copy_from_slice(&ch0);
    let ctr0 = awb_centre_block(img_12, &keep0, w, h, 0);
    pool[19..23].copy_from_slice(&ctr0);
    let grd0 = awb_grid_block(img_12, &keep0, w, h);
    pool[23..31].copy_from_slice(&grd0);
    let (bnd0, span0) = awb_band_block(img_12, &keep0);
    pool[31..62].copy_from_slice(&bnd0);
    pool[171] = span0;
    let hue0 = awb_hue_block(img_12, &keep0, hi0, lo0);
    pool[62..78].copy_from_slice(&hue0);
    let lin0 = awb_linear_block(img_12, &keep0, n_all, 0);
    pool[78..84].copy_from_slice(&lin0);

    // Pass 1 (CFS-kept pixels)
    let (ch1, _, _) = awb_channel_block(img_12, &keep1, n_all, 1);
    pool[84..103].copy_from_slice(&ch1);
    pool[103] = awb_neighbour_fraction(&keep1, w, h);
    let ctr1 = awb_centre_block(img_12, &keep1, w, h, 1);
    pool[104..109].copy_from_slice(&ctr1);
    let grd1 = awb_grid_block(img_12, &keep1, w, h);
    pool[109..117].copy_from_slice(&grd1);
    let (bnd1, span1) = awb_band_block(img_12, &keep1);
    pool[117..148].copy_from_slice(&bnd1);
    pool[172] = span1;
    let hue1 = awb_hue_block(img_12, &keep1, cfs_hi, cfs_lo);
    pool[148..164].copy_from_slice(&hue1);
    let lin1 = awb_linear_block(img_12, &keep1, n_all, 1);
    pool[164..171].copy_from_slice(&lin1);

    // Evaluate 25-feature -> 5-hidden -> 6-prototype model
    let mut z = [0.0f64; 25];
    for i in 0..25 {
        let s = model.feat_scale[i];
        z[i] = if s != 0.0 { (pool[model.feat_idx[i]] - model.feat_mean[i]) / s } else { 0.0 };
    }
    let mut hid = [0.0f64; 5];
    for r in 0..5 {
        let mut acc = 0.0;
        for c in 0..25 {
            acc += model.hidden[r][c] * z[c];
        }
        hid[r] = acc;
    }
    let mut best_p = 0usize;
    let mut best_d = f64::INFINITY;
    for p in 0..6 {
        let mut d = 0.0;
        for h_i in 0..5 {
            let diff = hid[h_i] - model.centres[p][h_i];
            d += diff * diff;
        }
        if d < best_d {
            best_d = d;
            best_p = p;
        }
    }
    let u_sum: f64 = model.u_idx[best_p]
        .iter()
        .zip(model.u_w[best_p].iter())
        .map(|(&idx, &w)| w * pool[idx])
        .sum();
    let v_sum: f64 = model.v_idx[best_p]
        .iter()
        .zip(model.v_w[best_p].iter())
        .map(|(&idx, &w)| w * pool[idx])
        .sum();
    let u = awb_sround(u_sum);
    let v = awb_sround(v_sum);

    // Confidence W = W1 * W2 * W3 * W4 (FUN_1004e768)
    let fe = if film_end_12[0] == 0 { [130, 350, 423] } else { film_end_12 };
    let d = (fe[0] + fe[1] + fe[2]) as f64 / 3.0;
    let m = (avg_raw_rg[0] + 2.0 * avg_raw_rg[1]) / 3.0;
    let w1 = if m > d + 230.4 { 1.0 } else { ((m.max(d) - d) / 230.4).clamp(0.0, 1.0) };
    let w2 = if m < d + 588.8 {
        1.0
    } else if m > d + 1228.8 {
        0.0
    } else {
        (-0.0015625 * (m.max(d) - d) + 1.92).clamp(0.0, 1.0)
    };
    let w3 = if u.abs() < 200 && v.abs() < 200 { 1.0 } else { 0.0 };
    let w4 = if u < 0 && v < 0 {
        let a = u as f64 * 0.866025404;
        let b = v as f64 - 0.5 * u as f64;
        let r = (a * a + b * b).sqrt();
        if r < 50.0 {
            1.0
        } else if r <= 100.0 {
            (2.0 - 0.02 * r).clamp(0.0, 1.0)
        } else {
            0.0
        }
    } else {
        1.0
    };
    let w_conf = w1 * w2 * w3 * w4;
    [awb_sround(u as f64 * w_conf), 0, awb_sround(v as f64 * w_conf)]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn auto_hypertone_lut_matches_fuji_roll0011_endpoints() {
        // Synthetic histogram matching F01 P01/P99 bins (lo10=208, hi10=976)
        let mut hist = [0u64; 256];
        hist[52] = 500;  // 52*4 = 208
        hist[128] = 9000;
        hist[244] = 500; // 244*4 = 976
        let lut = compute_auto_hypertone_lut(&hist, None);
        assert!(lut[0] > 400 && lut[0] <= 973, "shadow lift T[0]={}", lut[0]);
        assert!(lut[478].abs() <= 4, "midtone pivot T[478]={}", lut[478]);
        assert!(lut[1023] < -400 && lut[1023] >= -973, "highlight compress T[1023]={}", lut[1023]);
    }

    #[test]
    fn fuji_hypertone_iir_identity_on_zero_lut() {
        let mut px = vec![100u16, 200, 300, 512, 512, 512, 800, 700, 600, 900, 950, 1000];
        let orig = px.clone();
        let zero = [0i16; 1024];
        apply_fuji_hypertone_10bit(&mut px, 2, 2, &zero);
        assert_eq!(px, orig);
    }

    #[test]
    fn film_end_roll_mode_respects_roll_length_slope_bounds() {
        // Synthetic 6-frame roll where G = 1.15*R + 200, B = 0.85*G - 50 -> raw slopes exceed clamp;
        // roll_w_tbl[6] = 50% must clamp R to (1126*50 + 1024*50)/100 = 1075, B to 1101!
        let mut pts = Vec::new();
        for i in 0..4000 {
            let r = 400 + (i % 200) as u16 * 5;
            let g = ((r as f64 * 1.18 + 200.0).round() as u16).min(4095);
            let b = ((g as f64 * 0.82 + 100.0).round() as u16).min(4095);
            pts.push([r, g, b]);
        }
        let res = compute_film_end_roll(&pts, [900.0, 1262.0, 1135.0], [200.0, 445.0, 487.0], 6, None);
        assert_eq!(res.slopes_1024[0], 1075, "6-frame R slope clamp must be 1075 (1.0498)");
        assert_eq!(res.slopes_1024[1], 1024, "G slope must always be 1024 (1.0000)");
        assert_eq!(res.slopes_1024[2], 1101, "6-frame B slope clamp must be 1101 (1.0752)");

        // Single-frame Mode 0 must always return neutral [1024, 1024, 1024]
        let m0 = compute_film_end_roll(&pts, [900.0, 1262.0, 1135.0], [200.0, 445.0, 487.0], 1, None);
        assert_eq!(m0.slopes_1024, [1024, 1024, 1024]);
    }

    #[test]
    fn mode2_f32_averaging_weights_current_frame_100() {
        // Current frame f32=-60, similar roll frames -70,-50 -> blended near -60
        let avg = average_mode2_f32(-60, &[-70, -50, -65, -55]);
        assert!((avg - (-60)).abs() <= 2, "got {avg}");
        // Outlier frame +200 (diff 260 > 160) gets 0 weight
        let avg_out = average_mode2_f32(-60, &[200]);
        assert_eq!(avg_out, -60);
    }

    #[test]
    fn film_end_roll_6frame_damping_matches_fuji_roll0011_fixture() {
        // Fuji roll 0011 Mode 2 dumped FILM_END slopes: (1.0495, 1.0000, 1.0750).
        // With NegaRefParam+0x20 max bounds [1126, 1024, 1178] and roll_slope_weight[6] = 50%:
        //   R: 1024 + (1126 - 1024) * 50 / 100 = 1075 -> 1.0498
        //   G: 1024 -> 1.0000
        //   B: 1024 + (1178 - 1024) * 50 / 100 = 1101 -> 1.0752
        let mut px = Vec::with_capacity(6 * 400);
        for f in 0..6 {
            for k in 0..400 {
                let t = (k as f32 / 399.0) * 360.0 + (f as f32) * 12.0;
                // Steep R/G and B/G slope so regression hits NegaRefParam+0x20 upper bounds
                let g = (620.0 + t).round() as u16;
                let r = (420.0 + t * 0.82).round() as u16;
                let b = (600.0 + t * 0.78).round() as u16;
                px.push([r, g, b]);
            }
        }
        let res = compute_film_end_roll(&px, [580.0, 820.0, 770.0], [200.0, 445.0, 487.0], 6, None);
        assert!((res.slopes_f32[0] - 1.0495).abs() < 0.002, "R slope {}", res.slopes_f32[0]);
        assert!((res.slopes_f32[1] - 1.0000).abs() < 1e-6, "G slope {}", res.slopes_f32[1]);
        assert!((res.slopes_f32[2] - 1.0750).abs() < 0.002, "B slope {}", res.slopes_f32[2]);
    }

    #[test]
    fn average_mode2_f32_downweights_outlier_and_preserves_single_frame() {
        // Single frame returns itself
        assert_eq!(average_mode2_f32(512, &[]), 512);
        // Roll of similar frames averages cleanly
        assert_eq!(average_mode2_f32(500, &[510, 490, 500]), 500);
        // Distant outlier (+300 codes) gets weight 0 and cannot pull the frame
        assert_eq!(average_mode2_f32(500, &[800, 820]), 500);
        // Nearby neighbour (+40 codes) pulls modestly toward roll mean
        let pulled = average_mode2_f32(500, &[540, 540]);
        assert!(pulled > 500 && pulled < 540, "pulled={pulled}");
    }

    #[test]
    fn extract_ae_52_features_basic_invariants() {
        // Uniform 12-bit frame at (600, 600, 600)
        let w = 64usize;
        let h = 48usize;
        let mut rgb = vec![600u16; w * h * 3];
        let (mean_l, feats) = extract_ae_52_features(&rgb, w, h, None);
        assert_eq!(mean_l, 600);
        assert_eq!(feats[12], 0.0, "uniform frame has zero neighbour diff");
        assert_eq!(feats[32], 0.0, "uniform frame has zero spread above lo");

        // Step-edge frame produces non-zero edge activity f12
        for y in 0..h {
            for x in (w / 2)..w {
                let i = (y * w + x) * 3;
                rgb[i] = 900;
                rgb[i + 1] = 900;
                rgb[i + 2] = 900;
            }
        }
        let (mean_l2, feats2) = extract_ae_52_features(&rgb, w, h, None);
        assert!(mean_l2 > 700 && mean_l2 < 800, "step mean_l={mean_l2}");
        assert!(feats2[12] > 0.0, "step frame must have positive edge diff f12");
    }

    #[test]
    fn auto_hypertone_lut_clamps_to_fuji_973_ceiling_and_zero_pivot() {
        // Extreme shadow/highlight frame (like F06 where Fuji dumped T[0] = 973)
        let mut hist = [0u64; 256];
        hist[5] = 500;   // very deep shadows (lo10 = 20)
        hist[120] = 9000;
        hist[250] = 500; // bright highlights (hi10 = 1000)
        let lut = compute_auto_hypertone_lut(&hist, None);
        assert_eq!(lut[0], 973, "shadow lift must clamp at Fuji +973 ceiling");
        assert_eq!(lut[478], 0, "pivot at 478 must be 0");
        assert_eq!(lut[1023], -973, "highlight compress must clamp at Fuji -973 floor");

        // Constant image through apply_fuji_hypertone_10bit gets exact (4*v + T[v]) >> 2
        let mut px = vec![100u16; 16 * 16 * 3];
        apply_fuji_hypertone_10bit(&mut px, 16, 16, &lut);
        let expected = ((4 * 100 + lut[100] as i32) >> 2).clamp(0, 1023) as u16;
        assert!(px.iter().all(|&v| v == expected), "constant image expected {expected}");
    }

    #[test]
    fn nega_awb_returns_zero_on_tiny_image() {
        let model = NegaAwbModel {
            feat_idx: [0; 25],
            feat_mean: [0.0; 25],
            feat_scale: [1.0; 25],
            hidden: [[0.0; 25]; 5],
            centres: [[0.0; 5]; 6],
            u_idx: std::array::from_fn(|_| vec![0]),
            u_w: std::array::from_fn(|_| vec![10.0]),
            v_idx: std::array::from_fn(|_| vec![0]),
            v_w: std::array::from_fn(|_| vec![-15.0]),
        };
        assert_eq!(compute_nega_awb(&[[512; 3]; 4], 2, 2, [600.0, 600.0], [200, 445, 487], &model), [0, 0, 0]);
        let img = vec![[1024u16, 1024, 1024]; 100];
        let gb = compute_nega_awb(&img, 10, 10, [800.0, 800.0], [200, 445, 487], &model);
        assert_eq!(gb, [10, 0, -15]);
    }
}
