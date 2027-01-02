//! Fujifilm Frontier S2 `FdiaSetup.dll` / `FdiaHyperTone` clean-room port.
//!
//! Used by `render.rs` when opt-in official Frontier S2 tables (`FrontierTables`) are enabled:
//! 1. `FILM_END` roll mode (`FUN_10047da4`, `FUN_10048234`, `FUN_100494ac`): weighted
//!    conditional-mean regression across roll frames with `NegaRefParam+0x3992` bin weights,
//!    `+0x328A` trust ramp, `+0x4A` roll-length slope damping, and mean re-anchoring.
//! 2. `NegaAeParam` 52-feature 2-bank Auto Exposure (`FUN_1005488c`, `FUN_10037170`,
//!    `FUN_1003aba0`, `FUN_10037bac`): 5%-cropped box-downsampled feature extraction,
//!    8x8x8 colour-bin subject weighting, winsorised prototype regression, and
//!    `density_code = mean + 38 + round(4.0448 * C)`, plus Mode 2 `f32` roll averaging.
//! 3. Auto `HYPER_TONE` (`FUN_1004f1f0`, `FUN_1004fb48`, `FUN_1004f480`, `FdiaHyperTone`):
//!    256-bin 10-bit luma P01/P99 scaling of `NegaRefParam+0x7C98` and parallel zero-phase
//!    separable 2D exponential IIR blur (`alpha = 0.75`, `pad = 3`) in 10-bit `DippA` space.
//!
//! No proprietary Fujifilm binaries or `.dat` files are embedded; official tables are loaded
//! at runtime via `FrontierTables` when supplied by the user.

use crate::frontier_tables::{FrontierTables, NegaAeBank};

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

fn fallback_filmend_bin_weight(idx: usize) -> f64 {
    if idx < 10 {
        0.0
    } else if idx < 60 {
        ((idx - 10) as f64 / 50.0) * 10.0
    } else {
        10.0
    }
}

fn fallback_filmend_trust(idx: usize) -> f64 {
    (idx as f64).clamp(0.0, 100.0)
}

/// Compute Fuji `FILM_END` per-channel roll slopes and raw offsets from 12-bit `DippA` roll pixels
/// (`FUN_10047da4` + `FUN_10048234` + `FUN_100494ac`) [CODE].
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

    let rw_tbl = tables
        .and_then(|tb| tb.roll_slope_weight.as_ref())
        .unwrap_or(&DEFAULT_ROLL_SLOPE_WEIGHT);
    let (smax_raw, smin_raw) = tables
        .and_then(|tb| tb.film_end_slope_bounds)
        .unwrap_or((DEFAULT_SLOPE_MAX, DEFAULT_SLOPE_MIN));
    let rw = rw_tbl[n_frames.min(31)] as i32;

    let mut slopes_1024 = [1024i32; 3];
    for ch in 0..3 {
        let smax = (smax_raw[ch] as i32 * rw + 1024 * (100 - rw)) / 100;
        let smin = (smin_raw[ch] as i32 * rw + 1024 * (100 - rw)) / 100;
        slopes_1024[ch] = s_raw[ch].clamp(smin, smax);
    }

    FilmEndRollResult {
        slopes_1024,
        slopes_f32: [
            slopes_1024[0] as f32 / 1024.0,
            slopes_1024[1] as f32 / 1024.0,
            slopes_1024[2] as f32 / 1024.0,
        ],
        raw_slopes_1024: s_raw,
        raw_offsets: o_raw,
    }
}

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

    let mut bin_cnt = [0i64; 512];
    let mut bin_sw = [0i64; 512];
    let mut bin_luma = [0i64; 512];
    let mut bin_ymw = [0i64; 512];
    let mut px_bin = vec![0usize; n];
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
            px_bin[idx] = bin;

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
    let mut bin_weight = [0i64; 512];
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
            bin_weight[b] = w;
            w_tot += w;
            l_tot += (bin_luma[b] / cnt) * w;
            ymw_tot += (bin_ymw[b] / cnt) * w;
        }
    }
    let subj_mean = if w_tot > 0 { (l_tot / w_tot) as i32 } else { mean_l };
    let subj_ymw = if w_tot > 0 { (ymw_tot / w_tot) as i32 } else { (ymw_sum / n as i64) as i32 };
    let (mut fg_w90, mut fg_w70, mut fg_w30, mut fg_w10, mut fg_wtot) = (0.0f64, 0.0f64, 0.0f64, 0.0f64, 0.0f64);
    for i in 0..n {
        let b = px_bin[i];
        let bw = bin_weight[b];
        if bw > 0 && bin_cnt[b] > 0 {
            let w = (bw as f64) / (bin_cnt[b] as f64).sqrt();
            let v = luma[i] as f64;
            fg_wtot += w;
            if v > t90 { fg_w90 += w; }
            if v >= t70 { fg_w70 += w; }
            if v <= t30 { fg_w30 += w; }
            if v < t10 { fg_w10 += w; }
        }
    }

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
    let (fg6, fg7, fg8, fg9) = if fg_wtot > 0.0 {
        (
            fg_w90 * 100.0 / fg_wtot,
            fg_w70 * 100.0 / fg_wtot,
            fg_w30 * 100.0 / fg_wtot,
            fg_w10 * 100.0 / fg_wtot,
        )
    } else {
        (p6, p7, p8, p9)
    };
    f[24] = fg6; f[25] = fg7; f[26] = fg8; f[27] = fg9;
    f[28] = p6; f[29] = p7; f[30] = p8; f[31] = p9;
    f[34] = (mean_l - per_mean) as f64;
    f[35] = (mean_l - per_mean) as f64;
    f[36] = f[1];
    f[37] = (subj_ymw - mean_l) as f64;
    f[38] = f[1];
    f[40] = (subj_mean - m_lo_half) as f64;
    f[41] = if span < 0x33 { 50.0 } else { (((subj_mean - lo) * 100) / span) as f64 };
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

/// Mode 2 roll-averaging of `f32` (`FUN_10050bfc`).
pub fn average_mode2_f32(cur_f32: i32, other_f32s: &[i32]) -> i32 {
    if other_f32s.is_empty() {
        return cur_f32;
    }
    let mut w_sum = 100.0f64;
    let mut acc = 100.0 * cur_f32 as f64;
    for &of in other_f32s {
        let diff = (of - cur_f32).abs() as f64;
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

/// Parallel zero-phase separable 2D exponential IIR blur (`alpha = 0.75`, `pad = 3` at `<=1300 px`)
/// matching `FdiaHyperTone`, respecting `crate::render::effective_max_threads(8)`.
pub fn blur_fuji_hypertone_iir(luma: &mut [f32], w: usize, h: usize, alpha: f32, pad: usize) {
    if w == 0 || h == 0 || luma.len() < w * h {
        return;
    }
    let beta = 1.0 - alpha;
    let pad = pad.max(1);
    let max_t = crate::render::effective_max_threads(8);

    // Horizontal pass: independent row bands
    let h_threads = if max_t <= 1 || h < 64 { 1 } else { (h / 32).clamp(1, max_t) };
    let blur_h_band = |band: &mut [f32]| {
        let len = w + 2 * pad;
        let mut row_buf = vec![0.0f32; len];
        for row in band.chunks_exact_mut(w) {
            row_buf[pad..pad + w].copy_from_slice(row);
            let first = row_buf[pad];
            let last = row_buf[pad + w - 1];
            for p in 0..pad {
                row_buf[p] = first;
                row_buf[pad + w + p] = last;
            }
            let mut prev = row_buf[0];
            for j in 1..len {
                prev = alpha * prev + beta * row_buf[j];
                row_buf[j] = prev;
            }
            let mut next = row_buf[len - 1];
            for j in (0..len - 1).rev() {
                next = alpha * next + beta * row_buf[j];
                row_buf[j] = next;
            }
            row.copy_from_slice(&row_buf[pad..pad + w]);
        }
    };
    if h_threads <= 1 {
        blur_h_band(&mut luma[..w * h]);
    } else {
        let band_rows = h.div_ceil(h_threads);
        std::thread::scope(|s| {
            for band in luma[..w * h].chunks_mut(band_rows * w) {
                s.spawn(move || blur_h_band(band));
            }
        });
    }

    // Vertical pass: transpose into column-major buffer so each column is contiguous and parallel
    let mut cols = vec![0.0f32; w * h];
    for y in 0..h {
        let row_off = y * w;
        for x in 0..w {
            cols[x * h + y] = luma[row_off + x];
        }
    }
    let v_threads = if max_t <= 1 || w < 64 { 1 } else { (w / 32).clamp(1, max_t) };
    let blur_v_band = |band: &mut [f32]| {
        let len = h + 2 * pad;
        let mut col_buf = vec![0.0f32; len];
        for col in band.chunks_exact_mut(h) {
            col_buf[pad..pad + h].copy_from_slice(col);
            let first = col_buf[pad];
            let last = col_buf[pad + h - 1];
            for p in 0..pad {
                col_buf[p] = first;
                col_buf[pad + h + p] = last;
            }
            let mut prev = col_buf[0];
            for j in 1..len {
                prev = alpha * prev + beta * col_buf[j];
                col_buf[j] = prev;
            }
            let mut next = col_buf[len - 1];
            for j in (0..len - 1).rev() {
                next = alpha * next + beta * col_buf[j];
                col_buf[j] = next;
            }
            col.copy_from_slice(&col_buf[pad..pad + h]);
        }
    };
    if v_threads <= 1 {
        blur_v_band(&mut cols);
    } else {
        let band_cols = w.div_ceil(v_threads);
        std::thread::scope(|s| {
            for band in cols.chunks_mut(band_cols * h) {
                s.spawn(move || blur_v_band(band));
            }
        });
    }
    for y in 0..h {
        let row_off = y * w;
        for x in 0..w {
            luma[row_off + x] = cols[x * h + y];
        }
    }
}

/// Apply Fuji's exact `FdiaHyperTone` zero-phase separable 2D exponential IIR blur (`alpha = 0.75`,
/// `pad = 3`) to a 10-bit `DippA` RGB image (`0..=1023`) [CODE].
pub fn apply_fuji_hypertone_10bit(rgb10: &mut [u16], w: usize, h: usize, lut: &[i16; 1024]) {
    if w == 0 || h == 0 || rgb10.len() < w * h * 3 || lut.iter().all(|&v| v == 0) {
        return;
    }
    let long_edge = w.max(h) as f32;
    let scale = (long_edge / 1300.0).max(1.0);
    let alpha: f32 = 0.75_f32.powf(1.0 / scale);
    let pad: usize = ((3.0 * scale).round() as usize).clamp(3, 16);

    let n = w * h;
    let mut blur = vec![0.0f32; n];
    for idx in 0..n {
        let i = idx * 3;
        let r = rgb10[i] as u32;
        let g = rgb10[i + 1] as u32;
        let b = rgb10[i + 2] as u32;
        blur[idx] = ((40 * r + 48 * g + 40 * b) >> 7) as f32;
    }
    blur_fuji_hypertone_iir(&mut blur, w, h, alpha, pad);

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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn auto_hypertone_lut_matches_fuji_roll0011_endpoints() {
        let mut hist = [0u64; 256];
        hist[52] = 500;
        hist[128] = 9000;
        hist[244] = 500;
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
    fn parallel_iir_matches_serial_bit_exact() {
        let (w, h) = (180usize, 140usize);
        let mut src = vec![0.0f32; w * h];
        for y in 0..h {
            for x in 0..w {
                src[y * w + x] = ((x * 7 + y * 13) % 1024) as f32;
            }
        }
        let mut serial = src.clone();
        crate::render::with_max_render_threads(1, || {
            blur_fuji_hypertone_iir(&mut serial, w, h, 0.75, 3);
        });
        let mut parallel = src;
        crate::render::with_max_render_threads(4, || {
            blur_fuji_hypertone_iir(&mut parallel, w, h, 0.75, 3);
        });
        assert_eq!(serial, parallel);
    }

    #[test]
    fn film_end_roll_mode_respects_roll_length_slope_bounds() {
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
        assert!(res.raw_slopes_1024[0] > 1126, "raw R slope must stay unclamped: {}", res.raw_slopes_1024[0]);
        assert!(res.raw_slopes_1024[2] > 1178, "raw B slope must stay unclamped: {}", res.raw_slopes_1024[2]);
        let pred_r = 900.0 * (res.raw_slopes_1024[0] as f64 / 1024.0) + res.raw_offsets[0] as f64;
        assert!((pred_r - 1262.0).abs() < 8.0, "pred_r={pred_r}");
        let pred_b = 1135.0 * (res.raw_slopes_1024[2] as f64 / 1024.0) + res.raw_offsets[2] as f64;
        assert!((pred_b - 1262.0).abs() < 8.0, "pred_b={pred_b}");

        let m0 = compute_film_end_roll(&pts, [900.0, 1262.0, 1135.0], [200.0, 445.0, 487.0], 1, None);
        assert_eq!(m0.slopes_1024, [1024, 1024, 1024]);
    }

    #[test]
    fn film_end_roll_6frame_damping_matches_fuji_roll0011_fixture() {
        let mut px = Vec::with_capacity(6 * 400);
        for f in 0..6 {
            for k in 0..400 {
                let t = (k as f32 / 399.0) * 360.0 + (f as f32) * 12.0;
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
        assert_eq!(average_mode2_f32(512, &[]), 512);
        assert_eq!(average_mode2_f32(500, &[510, 490, 500]), 500);
        assert_eq!(average_mode2_f32(500, &[800, 820]), 500);
        let pulled = average_mode2_f32(500, &[540, 540]);
        assert!(pulled > 500 && pulled < 540, "pulled={pulled}");
    }

    #[test]
    fn extract_ae_52_features_basic_invariants() {
        let w = 64usize;
        let h = 48usize;
        let mut rgb = vec![600u16; w * h * 3];
        let (mean_l, feats) = extract_ae_52_features(&rgb, w, h, None);
        assert_eq!(mean_l, 600);
        assert_eq!(feats[12], 0.0, "uniform frame has zero neighbour diff");
        assert_eq!(feats[32], 0.0, "uniform frame has zero spread above lo");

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
        let mut hist = [0u64; 256];
        hist[5] = 500;
        hist[120] = 9000;
        hist[250] = 500;
        let lut = compute_auto_hypertone_lut(&hist, None);
        assert_eq!(lut[0], 973, "shadow lift must clamp at Fuji +973 ceiling");
        assert_eq!(lut[478], 0, "pivot at 478 must be 0");
        assert_eq!(lut[1023], -973, "highlight compress must clamp at Fuji -973 floor");

        let mut px = vec![100u16; 16 * 16 * 3];
        apply_fuji_hypertone_10bit(&mut px, 16, 16, &lut);
        let expected = ((4 * 100 + lut[100] as i32) >> 2).clamp(0, 1023) as u16;
        assert!(px.iter().all(|&v| v == expected), "constant image expected {expected}");
    }
}
