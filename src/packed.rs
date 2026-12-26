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

    /// Detect residual frame centering offset `(dx_ccd, dy_ccd)` inside a raw SP500 135 prescan
    /// using 1D column/row mean luminance profiles (defaults to negative-film thresholds).
    ///
    /// Clamped to `±12 px` prescan (`±96` CCD X / `±48` CCD Y). Returns `(0, 0)` on non-raw frames
    /// or when borders are ambiguous / uniform.
    pub fn detect_frame_center_offset(&self, mask: crate::payload::ScanMask) -> (i32, i32) {
        self.detect_frame_center_offset_for_film(mask, false)
    }

    /// Detect residual frame centering offset `(dx_ccd, dy_ccd)` inside a raw SP500 135 prescan
    /// with film-polarity-aware luminance thresholds:
    /// - Negative (`is_pos = false`): rejects opaque carrier mask (`> 900`) and deep rebate/sprocket gaps (`< 120`),
    ///   with a real-prescan fallback walking outward from the frame center to locate clear unexposed
    ///   inter-frame rebates (`~110..150`) and opaque metal carrier walls (`~560+`).
    /// - Positive/slide (`is_pos = true`): keeps bright slide highlights (`>= 20`) and rejects opaque black slide borders (`> 860`).
    ///
    /// Clamped to `±12 px` prescan on X (`±96` CCD X) and `±42 px` prescan on Y (`±168` CCD Y ≈ `±4.38 mm`).
    /// Returns `(0, 0)` on non-raw frames or when borders are ambiguous / uniform / very dark.
    pub fn detect_frame_center_offset_for_film(&self, mask: crate::payload::ScanMask, is_pos: bool) -> (i32, i32) {
        let is_raw = match mask {
            crate::payload::ScanMask::Full135 | crate::payload::ScanMask::XPan135 => self.is_raw_135_full_prescan(),
            crate::payload::ScanMask::Half135 => self.is_raw_135_half_prescan(),
        };
        if !is_raw {
            return (0, 0);
        }
        let (ax0, ay0, aw, ah) = match mask {
            crate::payload::ScanMask::Full135 | crate::payload::ScanMask::XPan135 => Self::PRESCAN_135_ACTIVE_RECT,
            crate::payload::ScanMask::Half135 => Self::PRESCAN_135H_ACTIVE_RECT,
        };
        let (w, h) = (self.w, self.h);
        let x_in0 = w / 10;
        let x_in1 = w.saturating_sub(x_in0);
        let y_in0 = h / 10;
        let y_in1 = h.saturating_sub(y_in0);
        if x_in1 <= x_in0 || y_in1 <= y_in0 {
            return (0, 0);
        }

        // 1D mean profiles across the interior band
        let mut col_mean = vec![0.0f64; w];
        let y_cnt = (y_in1 - y_in0) as f64;
        for x in 0..w {
            let mut sum = 0.0f64;
            for y in y_in0..y_in1 {
                let i = (y * w + x) * 3;
                sum += ((self.rgb[i] & 0x3ff) as f64
                    + (self.rgb[i + 1] & 0x3ff) as f64
                    + (self.rgb[i + 2] & 0x3ff) as f64)
                    / 3.0;
            }
            col_mean[x] = sum / y_cnt;
        }
        let mut row_mean = vec![0.0f64; h];
        let x_cnt = (x_in1 - x_in0) as f64;
        for y in 0..h {
            let row = y * w;
            let mut sum = 0.0f64;
            for x in x_in0..x_in1 {
                let i = (row + x) * 3;
                sum += ((self.rgb[i] & 0x3ff) as f64
                    + (self.rgb[i + 1] & 0x3ff) as f64
                    + (self.rgb[i + 2] & 0x3ff) as f64)
                    / 3.0;
            }
            row_mean[y] = sum / x_cnt;
        }

        let is_film = |v: f64| if is_pos { v >= 20.0 && v <= 860.0 } else { v >= 120.0 && v <= 900.0 };
        let find_span = |profile: &[f64]| -> Option<(usize, usize)> {
            let n = profile.len();
            if n < 12 {
                return None;
            }
            let mut lo = None;
            for i in 0..(n - 2) {
                if is_film(profile[i]) && is_film(profile[i + 1]) && is_film(profile[i + 2]) {
                    lo = Some(i);
                    break;
                }
            }
            let mut hi = None;
            for i in (2..n).rev() {
                if is_film(profile[i]) && is_film(profile[i - 1]) && is_film(profile[i - 2]) {
                    hi = Some(i);
                    break;
                }
            }
            let (l, r) = (lo?, hi?);
            if r <= l {
                return None;
            }
            // Reject uniform / borderless profiles (no carrier border found on either side)
            // or tiny spurious spans (< 40% of dimension).
            let span = r - l + 1;
            if span * 100 < n * 40 || (l == 0 && r == n - 1) {
                return None;
            }
            Some((l, r))
        };

        let nom_cx = match mask {
            crate::payload::ScanMask::Full135 | crate::payload::ScanMask::XPan135 => 120.0,
            crate::payload::ScanMask::Half135 => 120.0,
        };
        let nom_cy = match mask {
            crate::payload::ScanMask::Full135 | crate::payload::ScanMask::XPan135 => 192.0,
            crate::payload::ScanMask::Half135 => 106.0,
        };
        let _ = (ax0, ay0, aw, ah);

        let dx_ccd = if let Some((l, r)) = find_span(&col_mean) {
            let det_cx = (l + r) as f64 * 0.5;
            ((det_cx - nom_cx).round() as i32).clamp(-12, 12) * 8
        } else if !is_pos {
            // Real-prescan X fallback: detect opaque metal mask walls along outer edges
            // (+180 codes denser than the interior median luminance).
            let mut interior: Vec<f64> = col_mean[x_in0..x_in1].to_vec();
            interior.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
            let med = interior[interior.len() / 2];
            let mask_thresh = med + 180.0;
            let outer_masked = med >= 120.0
                && (col_mean[..4.min(w)].iter().any(|&v| v >= mask_thresh)
                    || col_mean[w.saturating_sub(4)..].iter().any(|&v| v >= mask_thresh));
            if outer_masked {
                let mid_x = w / 2;
                let mut l = 0usize;
                let mut run = 0usize;
                for x in (0..mid_x).rev() {
                    if col_mean[x] >= mask_thresh {
                        run += 1;
                        if run >= 2 {
                            l = x + run;
                            break;
                        }
                    } else {
                        run = 0;
                    }
                }
                let mut r = w - 1;
                run = 0;
                for x in mid_x..w {
                    if col_mean[x] >= mask_thresh {
                        run += 1;
                        if run >= 2 {
                            r = x - run;
                            break;
                        }
                    } else {
                        run = 0;
                    }
                }
                let span = r.saturating_sub(l) + 1;
                if r > l && span * 100 >= w * 60 && (l > 0 || r < w - 1) {
                    let det_cx = (l + r) as f64 * 0.5;
                    ((det_cx - nom_cx).round() as i32).clamp(-12, 12) * 8
                } else {
                    0
                }
            } else {
                0
            }
        } else {
            0
        };

        let dy_ccd = if let Some((l, r)) = find_span(&row_mean) {
            let det_cy = (l + r) as f64 * 0.5;
            ((det_cy - nom_cy).round() as i32).clamp(-42, 42) * 4
        } else {
            // Real-prescan Y fallback: inspect the unobstructed central strip (38%..62% of width)
            // to avoid carrier mask corner notches, and walk outward from the frame center so an
            // adjacent frame peeking into the gate after drift is ignored.
            let cx0 = w * 38 / 100;
            let cx1 = (w * 62 / 100).max(cx0 + 1).min(w);
            let cn = (cx1 - cx0) as f64;
            let mut cy_mean = vec![0.0f64; h];
            let mut cy_std = vec![0.0f64; h];
            for y in 0..h {
                let row = y * w;
                let mut sum = 0.0f64;
                let mut sum2 = 0.0f64;
                for x in cx0..cx1 {
                    let i = (row + x) * 3;
                    let v = ((self.rgb[i] & 0x3ff) as f64
                        + (self.rgb[i + 1] & 0x3ff) as f64
                        + (self.rgb[i + 2] & 0x3ff) as f64)
                        / 3.0;
                    sum += v;
                    sum2 += v * v;
                }
                let m = sum / cn;
                let var = (sum2 / cn - m * m).max(0.0);
                cy_mean[y] = m;
                cy_std[y] = var.sqrt();
            }
            let mut sorted = cy_mean.clone();
            sorted.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
            let p05 = sorted[(sorted.len().saturating_sub(1)) * 5 / 100];
            let p50 = sorted[sorted.len() / 2];
            if !is_pos && p50 < 120.0 {
                0
            } else {
            let has_rebate = !is_pos && (p50 - p05) >= 35.0;
            let rebate_hi = (p05 + 35.0).min((p05 + p50) * 0.52);
            let mask_hi = (p50 + 220.0).max(560.0);
            let is_border_row = |y: usize| -> bool {
                if is_pos {
                    cy_mean[y] >= 700.0 && cy_std[y] <= 45.0
                } else {
                    (has_rebate && cy_mean[y] <= rebate_hi && cy_std[y] <= 30.0)
                        || cy_mean[y] >= mask_hi
                }
            };
            let c0 = h / 3;
            let c1 = (h * 2 / 3).max(c0 + 1);
            let center_len = c1 - c0;
            let center_film = (c0..c1).filter(|&y| !is_border_row(y)).count();
            if center_film * 100 < center_len * 60 {
                0
            } else {
                let mid = h / 2;
                let mut top_edge = 0usize;
                let mut run = 0usize;
                for y in (0..mid).rev() {
                    if is_border_row(y) {
                        run += 1;
                        if run >= 3 {
                            top_edge = y + run;
                            break;
                        }
                    } else {
                        run = 0;
                    }
                }
                let mut bot_edge = h - 1;
                run = 0;
                for y in mid..h {
                    if is_border_row(y) {
                        run += 1;
                        if run >= 3 {
                            bot_edge = y - run;
                            break;
                        }
                    } else {
                        run = 0;
                    }
                }
                // Require a real step-edge density transition from rebate/mask into exposed film
                // so smooth dark skies or shadows do not hallucinate rebate borders.
                let has_top_step = top_edge > 2 && top_edge < h && {
                    let b0 = top_edge.saturating_sub(3);
                    let b_mean = cy_mean[b0..top_edge].iter().sum::<f64>() / (top_edge - b0).max(1) as f64;
                    let f1 = (top_edge + 3).min(h);
                    let f_mean = cy_mean[top_edge..f1].iter().sum::<f64>() / (f1 - top_edge).max(1) as f64;
                    (f_mean - b_mean).abs() >= 25.0
                };
                let has_bot_step = bot_edge < h - 3 && {
                    let b0 = bot_edge + 1;
                    let b1 = (b0 + 3).min(h);
                    let b_mean = cy_mean[b0..b1].iter().sum::<f64>() / (b1 - b0).max(1) as f64;
                    let f0 = bot_edge.saturating_sub(2);
                    let f_mean = cy_mean[f0..=bot_edge].iter().sum::<f64>() / (bot_edge - f0 + 1).max(1) as f64;
                    (f_mean - b_mean).abs() >= 25.0
                };
                let expected_h = match mask {
                    crate::payload::ScanMask::Full135 | crate::payload::ScanMask::XPan135 => 342.0f64,
                    crate::payload::ScanMask::Half135 => 166.0f64,
                };
                let det_cy = if has_top_step && has_bot_step {
                    let span = (bot_edge - top_edge + 1) as f64;
                    if span >= expected_h * 0.72 && span <= expected_h * 1.12 {
                        Some((top_edge + bot_edge) as f64 * 0.5)
                    } else {
                        None
                    }
                } else if has_top_step && top_edge > 4 && top_edge < h * 35 / 100 && bot_edge >= h - 3 {
                    let above_border = (0..top_edge).filter(|&y| is_border_row(y)).count();
                    if above_border >= 4 {
                        Some(top_edge as f64 + expected_h * 0.5)
                    } else {
                        None
                    }
                } else if has_bot_step && bot_edge < h - 5 && bot_edge > h * 65 / 100 && top_edge <= 2 {
                    let below_border = ((bot_edge + 1)..h).filter(|&y| is_border_row(y)).count();
                    if below_border >= 4 {
                        Some(bot_edge as f64 - expected_h * 0.5)
                    } else {
                        None
                    }
                } else {
                    None
                };
                if let Some(cy) = det_cy {
                    ((cy - nom_cy).round() as i32).clamp(-42, 42) * 4
                } else {
                    0
                }
            }
            }
        };
        (dx_ccd, dy_ccd)
    }

    /// Map a `0x3110` CCD ROI `(rx0, ry0, rw, rh)` into raw prescan pixel coordinates
    /// `(px0, py0, pw, ph)` using the carrier mask's prescan origin `(cond_x0, cond_y0)`.
    ///
    /// For `Full135` `DEFAULT_CCD (148, 118, 1752, 1300)` returns `(11, 30, 219, 325)` (matching
    /// `ScanMain` `prescan_rect_a = [148, 30, 1752, 325]`, exact CCD center `(120.0, 192.0)`).
    /// For `Half135` `HALF_CCD (172, 462, 1704, 612)` returns `(14, 30, 213, 153)`.
    pub fn prescan_rect_for_ccd_rect(
        mask: crate::payload::ScanMask,
        ccd_rect: (u32, u32, u32, u32),
        img_w: usize,
        img_h: usize,
    ) -> (usize, usize, usize, usize) {
        let (cond_x0, cond_y0) = mask.prescan_cond_origin();
        let (rx0, ry0, rw, rh) = ccd_rect;
        let max_x0 = img_w.saturating_sub(16) as f64;
        let max_y0 = img_h.saturating_sub(16) as f64;
        let px0 = ((rx0 as f64 / 8.0) - cond_x0 as f64).round().clamp(0.0, max_x0) as usize;
        let py0 = ((ry0 as f64 / 4.0) - cond_y0 as f64).round().clamp(0.0, max_y0) as usize;
        let pw = (rw as f64 / 8.0).round().clamp(16.0, (img_w - px0) as f64) as usize;
        let ph = (rh as f64 / 4.0).round().clamp(16.0, (img_h - py0) as f64) as usize;
        (px0, py0, pw, ph)
    }

    /// Crop a `cw × ch` window from this raw prescan at `(x0, y0 + dy_px)`, revealing real scanned
    /// film margins outside `[y0, y0 + ch)` up to `0..self.h`. Rows outside `0..self.h` replicate
    /// the nearest edge row (preventing spatial filter ringing) and return `false` in the validity
    /// mask so callers can paint a subtle gate matte only where no physical pixels exist.
    pub fn crop_with_y_shift_mask(
        &self,
        x0: usize,
        y0: usize,
        cw: usize,
        ch: usize,
        dy_px: i32,
    ) -> (Frame10, Vec<bool>) {
        let x0 = x0.min(self.w);
        let cw = cw.min(self.w - x0);
        let mut rgb = Vec::with_capacity(cw * ch * 3);
        let mut ir = self.ir.as_ref().map(|_| Vec::with_capacity(cw * ch));
        let mut valid = Vec::with_capacity(ch);
        let max_sy = self.h.saturating_sub(1) as i32;
        for y in 0..ch {
            let raw_sy = y0 as i32 + y as i32 + dy_px;
            let is_valid = raw_sy >= 0 && raw_sy <= max_sy;
            valid.push(is_valid);
            let sy = raw_sy.clamp(0, max_sy) as usize;
            let row = sy * self.w;
            let src_start = (row + x0) * 3;
            let src_end = src_start + cw * 3;
            rgb.extend_from_slice(&self.rgb[src_start..src_end]);
            if let (Some(src_ir), Some(dst_ir)) = (self.ir.as_ref(), ir.as_mut()) {
                dst_ir.extend_from_slice(&src_ir[(row + x0)..(row + x0 + cw)]);
            }
        }
        (Frame10 { w: cw, h: ch, rgb, ir }, valid)
    }

    /// Crop a raw SP500 135 prescan to match the exact `0x3110` CCD ROI for Menu `0241` print
    /// magnification and centering offset (eliminating any offset jump at `(0, 0)` vs non-zero).
    /// Leaves [`Self::crop_135_prescan_active`] itself unchanged for `RollBaseDensity`/`FineKoryo`.
    pub fn crop_135_prescan_for_mag(
        &self,
        mask: crate::payload::ScanMask,
        mag_rate_pct: u16,
        offset_x_ccd: i32,
        offset_y_ccd: i32,
    ) -> Frame10 {
        let is_raw = match mask {
            crate::payload::ScanMask::Full135 | crate::payload::ScanMask::XPan135 => self.is_raw_135_full_prescan(),
            crate::payload::ScanMask::Half135 => self.is_raw_135_half_prescan(),
        };
        if !is_raw {
            return self.clone();
        }
        let ccd_rect =
            crate::payload::finescan::ccd_rect_for_mag(mask, mag_rate_pct, offset_x_ccd, offset_y_ccd);
        let (px0, py0, pw, ph) = Self::prescan_rect_for_ccd_rect(mask, ccd_rect, self.w, self.h);
        self.crop(px0, py0, pw, ph)
    }

    /// Crop a raw `241 x 384` SP500 135F prescan into one XPan half matching `ccd_rect` along Y
    /// (preserving the full `342`-row overlap span) while clamping X to `11..229` when
    /// `ccd_rect.2 <= 1752` so the opaque metal carrier rails are excluded.
    pub fn crop_xpan_prescan_half(&self, ccd_rect: (u32, u32, u32, u32)) -> Frame10 {
        if !self.is_raw_135_full_prescan() {
            return self.clone();
        }
        let (mut px0, py0, mut pw, ph) =
            Self::prescan_rect_for_ccd_rect(crate::payload::ScanMask::XPan135, ccd_rect, self.w, self.h);
        if ccd_rect.2 <= 1752 {
            let mut px1 = px0 + pw;
            if px0 < 11 {
                px0 = 11;
            }
            if px1 > 229 {
                px1 = 229;
            }
            pw = px1.saturating_sub(px0).max(16);
        }
        self.crop(px0, py0, pw, ph)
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

/// Telemetry reported by sub-pixel inter-shot registration in [`unpack_finescan_with_stats`].
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct ShotAlignStats {
    /// Number of shots resampled back onto the nominal piezo lattice (0 = untouched pass-through).
    pub aligned_shots: usize,
    /// Maximum relative residual shift across shots in reconstructed output pixels (`hypot(dx, dy)`).
    pub max_shift_px: f32,
    /// Per-shot residual `(dx, dy)` in output pixels relative to the reference medoid shot (up to 4 shots).
    pub shot_shifts_px: [(f32, f32); 4],
}

/// Convert raw honeycomb CCD `(sx, sy)` to Cartesian diamond-lattice coordinates `(u, v)`.
#[inline]
fn raw_to_uv(sx: isize, sy: isize) -> (isize, isize) {
    ((sx >> 1) + sy, ((sx + 1) >> 1) - sy)
}

/// Convert Cartesian diamond-lattice coordinates `(u, v)` back to raw honeycomb CCD `(sx, sy)`.
/// Uses arithmetic right shift so negative coordinates round consistently.
#[inline]
fn uv_to_raw(u: isize, v: isize) -> (isize, isize) {
    (u + v, (u - v + 1) >> 1)
}

#[inline]
fn catmull_rom_weights(t: f64) -> [f64; 4] {
    let t2 = t * t;
    let t3 = t2 * t;
    [
        -0.5 * t + t2 - 0.5 * t3,
        1.0 - 2.5 * t2 + 1.5 * t3,
        0.5 * t + 2.0 * t2 - 1.5 * t3,
        -0.5 * t2 + 0.5 * t3,
    ]
}

#[inline]
fn catmull_rom_derivs(t: f64) -> [f64; 4] {
    let t2 = t * t;
    [
        -0.5 + 2.0 * t - 1.5 * t2,
        -5.0 * t + 4.5 * t2,
        0.5 + 4.0 * t - 4.5 * t2,
        -t + 1.5 * t2,
    ]
}

#[inline]
fn pixel_luma_10bit(f: &Frame10, sx: isize, sy: isize) -> f64 {
    let cx = sx.clamp(0, f.w as isize - 1) as usize;
    let cy = sy.clamp(0, f.h as isize - 1) as usize;
    let i = (cy * f.w + cx) * 3;
    0.25 * f.rgb[i] as f64 + 0.50 * f.rgb[i + 1] as f64 + 0.25 * f.rgb[i + 2] as f64
}

#[inline]
fn sample_uv_bilinear_luma(f: &Frame10, u: f64, v: f64) -> f64 {
    let iu = u.floor() as isize;
    let iv = v.floor() as isize;
    let tu = u - iu as f64;
    let tv = v - iv as f64;
    let (sx00, sy00) = uv_to_raw(iu, iv);
    let (sx10, sy10) = uv_to_raw(iu + 1, iv);
    let (sx01, sy01) = uv_to_raw(iu, iv + 1);
    let (sx11, sy11) = uv_to_raw(iu + 1, iv + 1);
    let l00 = pixel_luma_10bit(f, sx00, sy00);
    let l10 = pixel_luma_10bit(f, sx10, sy10);
    let l01 = pixel_luma_10bit(f, sx01, sy01);
    let l11 = pixel_luma_10bit(f, sx11, sy11);
    (l00 * (1.0 - tu) + l10 * tu) * (1.0 - tv) + (l01 * (1.0 - tu) + l11 * tu) * tv
}

#[inline]
fn sample_uv_catmull_rom_grad(f: &Frame10, u: f64, v: f64) -> (f64, f64, f64) {
    let iu = u.floor() as isize;
    let iv = v.floor() as isize;
    let tu = u - iu as f64;
    let tv = v - iv as f64;
    let wu = catmull_rom_weights(tu);
    let dwu = catmull_rom_derivs(tu);
    let wv = catmull_rom_weights(tv);
    let dwv = catmull_rom_derivs(tv);

    let mut val = 0.0f64;
    let mut gu = 0.0f64;
    let mut gv = 0.0f64;
    for b in 0..4usize {
        let vv = iv + b as isize - 1;
        let wvb = wv[b];
        let dwvb = dwv[b];
        let mut row_v = 0.0f64;
        let mut row_du = 0.0f64;
        for a in 0..4usize {
            let uu = iu + a as isize - 1;
            let (sx, sy) = uv_to_raw(uu, vv);
            let p = pixel_luma_10bit(f, sx, sy);
            row_v += p * wu[a];
            row_du += p * dwu[a];
        }
        val += row_v * wvb;
        gu += row_du * wvb;
        gv += row_v * dwvb;
    }
    (val, gu, gv)
}

fn solve_3x3(mut a: [[f64; 3]; 3], mut b: [f64; 3]) -> Option<[f64; 3]> {
    for col in 0..3 {
        let mut piv = col;
        let mut max_abs = a[col][col].abs();
        for row in (col + 1)..3 {
            let v = a[row][col].abs();
            if v > max_abs {
                max_abs = v;
                piv = row;
            }
        }
        if !max_abs.is_finite() || max_abs < 1e-12 {
            return None;
        }
        if piv != col {
            a.swap(col, piv);
            b.swap(col, piv);
        }
        let diag = a[col][col];
        for row in (col + 1)..3 {
            let factor = a[row][col] / diag;
            a[row][col] = 0.0;
            for k in (col + 1)..3 {
                a[row][k] -= factor * a[col][k];
            }
            b[row] -= factor * b[col];
        }
    }
    let mut x = [0.0f64; 3];
    for i in (0..3).rev() {
        let mut s = b[i];
        for j in (i + 1)..3 {
            s -= a[i][j] * x[j];
        }
        x[i] = s / a[i][i];
        if !x[i].is_finite() {
            return None;
        }
    }
    Some(x)
}

/// Estimate excess `(err_u, err_v)` drift of `mov_shot` relative to `ref_shot` in `(u, v)`
/// Cartesian diamond-lattice units, around nominal piezo offset `(nom_du, nom_dv)`.
/// Model: `mov(u, v) ≈ ref(u + nom_du + err_u, v + nom_dv + err_v) + bias`.
fn estimate_uv_shift(
    ref_shot: &Frame10,
    mov_shot: &Frame10,
    nom_du: f64,
    nom_dv: f64,
) -> Option<(f64, f64)> {
    let w = ref_shot.w.min(mov_shot.w);
    let h = ref_shot.h.min(mov_shot.h);
    if w < 32 || h < 32 {
        return None;
    }
    let m = 10usize;
    let inner_w = w - 2 * m;
    let inner_h = h - 2 * m;
    let stride = (((inner_w * inner_h) as f64) / 35_000.0).sqrt().ceil().max(1.0) as usize;

    let mut sites: Vec<(f64, f64, f64)> = Vec::new(); // (u, v, mov_luma)
    let mut sy = m;
    while sy < h - m {
        let mut sx = m;
        while sx < w - m {
            let l_mov = pixel_luma_10bit(mov_shot, sx as isize, sy as isize);
            if (30.0..=990.0).contains(&l_mov) {
                let (u, v) = raw_to_uv(sx as isize, sy as isize);
                let (xp, yp) = uv_to_raw(u + 1, v);
                let (xm, ym) = uv_to_raw(u - 1, v);
                let (xvp, yvp) = uv_to_raw(u, v + 1);
                let (xvm, yvm) = uv_to_raw(u, v - 1);
                let g = (pixel_luma_10bit(mov_shot, xp, yp) - pixel_luma_10bit(mov_shot, xm, ym)).abs()
                    + (pixel_luma_10bit(mov_shot, xvp, yvp) - pixel_luma_10bit(mov_shot, xvm, yvm)).abs();
                if g >= 12.0 {
                    sites.push((u as f64, v as f64, l_mov));
                }
            }
            sx += stride;
        }
        sy += stride;
    }
    if sites.len() < 64 {
        return None;
    }

    // Subsample uniformly for coarse grid search (<= 3,000 sites).
    let coarse_step = (sites.len() / 3_000).max(1);
    const COARSE: [f64; 7] = [-1.5, -1.0, -0.5, 0.0, 0.5, 1.0, 1.5];
    let mut best_score = f64::INFINITY;
    let mut best_du = nom_du;
    let mut best_dv = nom_dv;
    let mut best_b = 0.0f64;

    for &eu in &COARSE {
        let du = nom_du + eu;
        for &ev in &COARSE {
            let dv = nom_dv + ev;
            let mut sum_diff = 0.0f64;
            let mut n = 0usize;
            for &(u, v, ml) in sites.iter().step_by(coarse_step) {
                let rl = sample_uv_bilinear_luma(ref_shot, u + du, v + dv);
                sum_diff += ml - rl;
                n += 1;
            }
            let b = sum_diff / n.max(1) as f64;
            let mut err_sum = 0.0f64;
            for &(u, v, ml) in sites.iter().step_by(coarse_step) {
                let rl = sample_uv_bilinear_luma(ref_shot, u + du, v + dv);
                err_sum += (rl + b - ml).abs().min(32.0);
            }
            let score = err_sum / n.max(1) as f64 + 1e-3 * (eu * eu + ev * ev);
            if score < best_score {
                best_score = score;
                best_du = du;
                best_dv = dv;
                best_b = b;
            }
        }
    }

    // Fine Gauss-Newton / Lucas-Kanade refinement with Huber IRLS and Tikhonov damping.
    let mut du = best_du;
    let mut dv = best_dv;
    let mut b = best_b;
    for _iter in 0..8 {
        let mut h = [[0.0f64; 3]; 3];
        let mut g = [0.0f64; 3];
        for &(u, v, ml) in &sites {
            let (val, gu, gv) = sample_uv_catmull_rom_grad(ref_shot, u + du, v + dv);
            let r = val + b - ml;
            let ar = r.abs();
            let wt = if ar <= 16.0 { 1.0 } else { 16.0 / ar };
            let j = [gu, gv, 1.0];
            for r_i in 0..3 {
                let wj = wt * j[r_i];
                g[r_i] -= wj * r;
                for c_i in r_i..3 {
                    h[r_i][c_i] += wj * j[c_i];
                }
            }
        }
        h[1][0] = h[0][1];
        h[2][0] = h[0][2];
        h[2][1] = h[1][2];

        let lambda = (1e-4 * (h[0][0] + h[1][1])).max(1.0);
        // Check 2x2 spatial Hessian conditioning: on pure 1D edges (e.g. a single straight edge
        // across the whole frame), separable Catmull-Rom anisotropy can leak ~0.013 * lmax curvature
        // into the unobserved tangent direction. Strongly damp only the weak eigenvector when
        // lmin < 0.03 * lmax so the observed axis stays unbiased while the unobserved axis stays pinned.
        let (h00, h01, h11) = (h[0][0], h[0][1], h[1][1]);
        let tr = h00 + h11;
        let diff = h00 - h11;
        let disc = (diff * diff + 4.0 * h01 * h01).sqrt();
        let lmax = 0.5 * (tr + disc);
        let lmin = 0.5 * (tr - disc);
        h[0][0] += lambda;
        h[1][1] += lambda;
        g[0] -= lambda * (du - nom_du);
        g[1] -= lambda * (dv - nom_dv);
        if lmax > 1.0 && lmin < 0.03 * lmax {
            let (e1x, e1y) = if h01.abs() > 1e-12 {
                let vx = lmax - h11;
                let vy = h01;
                let n = vx.hypot(vy);
                (vx / n, vy / n)
            } else if h00 >= h11 {
                (1.0, 0.0)
            } else {
                (0.0, 1.0)
            };
            // Orthogonal weak eigenvector e2 = (-e1y, e1x)
            let (e2x, e2y) = (-e1y, e1x);
            let lam_weak = 0.5 * lmax;
            h[0][0] += lam_weak * e2x * e2x;
            h[0][1] += lam_weak * e2x * e2y;
            h[1][0] += lam_weak * e2y * e2x;
            h[1][1] += lam_weak * e2y * e2y;
            let proj = e2x * (du - nom_du) + e2y * (dv - nom_dv);
            g[0] -= lam_weak * proj * e2x;
            g[1] -= lam_weak * proj * e2y;
        }

        let Some(step) = solve_3x3(h, g) else {
            break;
        };
        let d_u = step[0].clamp(-0.75, 0.75);
        let d_v = step[1].clamp(-0.75, 0.75);
        du += d_u;
        dv += d_v;
        b += step[2];
        if d_u.abs().max(d_v.abs()) < 1e-4 {
            break;
        }
    }

    let err_u = du - nom_du;
    let err_v = dv - nom_dv;
    let ex = 2.0 * (err_u + err_v);
    let ey = 2.0 * (err_u - err_v);
    if !ex.is_finite() || !ey.is_finite() || ex.abs() > 6.0 || ey.abs() > 6.0 {
        return Some((0.0, 0.0));
    }
    if ex.hypot(ey) <= 0.15 {
        return Some((0.0, 0.0));
    }

    // Confidence gate: compare Huber-capped residual at fitted (du, dv) vs nominal (nom_du, nom_dv).
    let eval_mean_err = |tu: f64, tv: f64| -> f64 {
        let mut sum_diff = 0.0f64;
        for &(u, v, ml) in &sites {
            let (rl, _, _) = sample_uv_catmull_rom_grad(ref_shot, u + tu, v + tv);
            sum_diff += ml - rl;
        }
        let bias = sum_diff / sites.len() as f64;
        let mut err_sum = 0.0f64;
        for &(u, v, ml) in &sites {
            let (rl, _, _) = sample_uv_catmull_rom_grad(ref_shot, u + tu, v + tv);
            err_sum += (rl + bias - ml).abs().min(32.0);
        }
        err_sum / sites.len() as f64
    };
    let fit_err = eval_mean_err(du, dv);
    let nom_err = eval_mean_err(nom_du, nom_dv);
    if fit_err < nom_err * 0.97 {
        Some((err_u, err_v))
    } else {
        Some((0.0, 0.0))
    }
}

/// Resample an entire raw honeycomb shot `out(u, v) = shot(u + sample_du, v + sample_dv)`
/// using 4×4 Catmull-Rom bicubic interpolation on the Cartesian `(u, v)` lattice for RGB and IR.
/// Constant-shift weights and integer `(dsx, dsy)` offsets are precomputed once per parity.
fn resample_shot_uv(shot: &Frame10, sample_du: f64, sample_dv: f64) -> Frame10 {
    let (w, h) = (shot.w, shot.h);
    if w == 0 || h == 0 {
        return shot.clone();
    }
    let iu = sample_du.floor() as isize;
    let iv = sample_dv.floor() as isize;
    let tu = sample_du - iu as f64;
    let tv = sample_dv - iv as f64;
    let wu = catmull_rom_weights(tu);
    let wv = catmull_rom_weights(tv);

    let mut w16 = [0.0f32; 16];
    let mut dsx16 = [0isize; 16];
    let mut dsy_even = [0isize; 16];
    let mut dsy_odd = [0isize; 16];
    let mut idx_even = [0isize; 16];
    let mut idx_odd = [0isize; 16];
    let mut min_dsx = 0isize;
    let mut max_dsx = 0isize;
    let mut min_dsy = 0isize;
    let mut max_dsy = 0isize;
    let wi = w as isize;
    let hi = h as isize;

    for b in 0..4usize {
        let dv_o = iv + b as isize - 1;
        for a in 0..4usize {
            let du_o = iu + a as isize - 1;
            let k = b * 4 + a;
            w16[k] = (wu[a] * wv[b]) as f32;
            let dx = du_o + dv_o;
            let dy_e = (du_o - dv_o + 1) >> 1;
            let dy_o = (du_o - dv_o) >> 1;
            dsx16[k] = dx;
            dsy_even[k] = dy_e;
            dsy_odd[k] = dy_o;
            idx_even[k] = dy_e * wi + dx;
            idx_odd[k] = dy_o * wi + dx;
            min_dsx = min_dsx.min(dx);
            max_dsx = max_dsx.max(dx);
            min_dsy = min_dsy.min(dy_e).min(dy_o);
            max_dsy = max_dsy.max(dy_e).max(dy_o);
        }
    }

    let safe_x0 = (-min_dsx).max(0) as usize;
    let safe_x1 = (wi - max_dsx).max(0) as usize;
    let safe_y0 = (-min_dsy).max(0) as usize;
    let safe_y1 = (hi - max_dsy).max(0) as usize;
    let max_x = wi - 1;
    let max_y = hi - 1;

    let mut rgb = vec![0u16; w * h * 3];
    let mut ir_out = shot.ir.as_ref().map(|_| vec![0u16; w * h]);
    let src_rgb = &shot.rgb;
    let src_ir = shot.ir.as_deref();

    for sy in 0..h {
        let row_in = sy >= safe_y0 && sy < safe_y1;
        let row_base = sy * w;
        for sx in 0..w {
            let p = row_base + sx;
            let o = p * 3;
            let (mut r, mut g, mut b) = (0.0f32, 0.0f32, 0.0f32);
            let mut ir_acc = 0.0f32;
            let is_odd = (sx & 1) == 1;
            if row_in && sx >= safe_x0 && sx < safe_x1 {
                let idxs = if is_odd { &idx_odd } else { &idx_even };
                let pi = p as isize;
                for k in 0..16 {
                    let wt = w16[k];
                    let sp = (pi + idxs[k]) as usize;
                    let si = sp * 3;
                    r += src_rgb[si] as f32 * wt;
                    g += src_rgb[si + 1] as f32 * wt;
                    b += src_rgb[si + 2] as f32 * wt;
                    if let Some(ir_s) = src_ir {
                        ir_acc += ir_s[sp] as f32 * wt;
                    }
                }
            } else {
                let dsys = if is_odd { &dsy_odd } else { &dsy_even };
                let sxi = sx as isize;
                let syi = sy as isize;
                for k in 0..16 {
                    let wt = w16[k];
                    let nx = (sxi + dsx16[k]).clamp(0, max_x) as usize;
                    let ny = (syi + dsys[k]).clamp(0, max_y) as usize;
                    let sp = ny * w + nx;
                    let si = sp * 3;
                    r += src_rgb[si] as f32 * wt;
                    g += src_rgb[si + 1] as f32 * wt;
                    b += src_rgb[si + 2] as f32 * wt;
                    if let Some(ir_s) = src_ir {
                        ir_acc += ir_s[sp] as f32 * wt;
                    }
                }
            }
            rgb[o] = r.round().clamp(0.0, 1023.0) as u16;
            rgb[o + 1] = g.round().clamp(0.0, 1023.0) as u16;
            rgb[o + 2] = b.round().clamp(0.0, 1023.0) as u16;
            if let Some(ir_o) = ir_out.as_mut() {
                ir_o[p] = ir_acc.round().clamp(0.0, 1023.0) as u16;
            }
        }
    }
    Frame10 { w, h, rgb, ir: ir_out }
}

/// Measure and compensate residual inter-shot film/piezo drift across 4 Mode 2 shots before
/// `chidori_4plane_to_2plane`. Selects the geometric medoid shot as reference so a single
/// outlier shot never shifts the other three.
fn align_mode2_shots(shots: [Frame10; 4]) -> ([Frame10; 4], ShotAlignStats) {
    // Exact nominal offsets (du, dv) relative to s0 such that I_k(u, v) = I_0(u + nom_u, v + nom_v).
    const NOM: [(f64, f64); 4] = [
        (0.0, 0.0),   // s0: (0, 0)
        (0.0, -0.5),  // s1: (-1, +1)
        (0.5, -0.5),  // s2: (0, +2)
        (0.5, 0.0),   // s3: (+1, +1)
    ];
    let mut errs = [(0.0f64, 0.0f64); 4];
    for k in 1..4 {
        if let Some(e) = estimate_uv_shift(&shots[0], &shots[k], NOM[k].0, NOM[k].1) {
            errs[k] = e;
        }
    }
    let to_xy = |e: (f64, f64)| -> (f64, f64) { (2.0 * (e.0 + e.1), 2.0 * (e.0 - e.1)) };
    let xy: [(f64, f64); 4] = [to_xy(errs[0]), to_xy(errs[1]), to_xy(errs[2]), to_xy(errs[3])];

    // Pick geometric medoid (lowest index breaks ties).
    let mut ref_idx = 0usize;
    let mut best_sum = f64::INFINITY;
    for r in 0..4 {
        let mut s = 0.0f64;
        for j in 0..4 {
            s += (xy[j].0 - xy[r].0).hypot(xy[j].1 - xy[r].1);
        }
        if s < best_sum - 1e-9 {
            best_sum = s;
            ref_idx = r;
        }
    }

    let [s0, s1, s2, s3] = shots;
    let mut slots = [s0, s1, s2, s3];
    let mut stats = ShotAlignStats::default();
    for k in 0..4 {
        let rel_u = errs[k].0 - errs[ref_idx].0;
        let rel_v = errs[k].1 - errs[ref_idx].1;
        let (ex, ey) = to_xy((rel_u, rel_v));
        let mag = ex.hypot(ey);
        stats.shot_shifts_px[k] = (ex as f32, ey as f32);
        if mag as f32 > stats.max_shift_px {
            stats.max_shift_px = mag as f32;
        }
        if mag > 0.15 {
            slots[k] = resample_shot_uv(&slots[k], -rel_u, -rel_v);
            stats.aligned_shots += 1;
        }
    }
    (slots, stats)
}

/// Measure and compensate residual inter-shot film/piezo drift across 2 Mode 1 shots before
/// `chidori_2plane_to_1plane`. Reports `shot_shifts_px` and `max_shift_px` in Mode 1 output pixels.
fn align_mode1_shots(s0: Frame10, mut s1: Frame10) -> (Frame10, Frame10, ShotAlignStats) {
    // Nominal offset of s1 relative to s0 in (u, v): (-0.5, -0.5) => Mode 1 (-1, 0) px.
    let mut stats = ShotAlignStats::default();
    let Some((err_u, err_v)) = estimate_uv_shift(&s0, &s1, -0.5, -0.5) else {
        return (s0, s1, stats);
    };
    let ex_m2 = 2.0 * (err_u + err_v);
    let ey_m2 = 2.0 * (err_u - err_v);
    let mag_m2 = ex_m2.hypot(ey_m2);
    let ex_m1 = (ex_m2 * 0.5) as f32;
    let ey_m1 = (ey_m2 * 0.5) as f32;
    stats.shot_shifts_px[1] = (ex_m1, ey_m1);
    stats.max_shift_px = ex_m1.hypot(ey_m1);
    if mag_m2 > 0.15 {
        s1 = resample_shot_uv(&s1, -err_u, -err_v);
        stats.aligned_shots = 1;
    }
    (s0, s1, stats)
}

/// Unpack a real-hardware 4-plane 3x10-bit packed fine-scan Image block for any scan mode
/// (`0` = 1-shot, `1` = 2-shot, `2` = 4-shot, `3` = 8-shot), run sub-pixel inter-shot
/// alignment (`align_mode2_shots` / `align_mode1_shots`), honeycomb reconstruction
/// (`chidori_1plane` / `chidori_2plane_to_1plane` / `chidori_4plane_to_2plane`), apply optional
/// IR dust & scratch removal **before** `compose_2plane` (matching `ScanMain` + `SCcore.dll`),
/// and return `(frame, ir_stats, align_stats)`.
pub fn unpack_finescan_with_stats(
    buf: &[u8],
    ccd_w: usize,
    ccd_h: usize,
    mode: u32,
    ir_strength: IrScratchStrength,
    le: bool,
) -> Result<(Frame10, IrCleanStats, ShotAlignStats)> {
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
        let ([s0, s1, s2, s3], align_stats) = align_mode2_shots([s0, s1, s2, s3]);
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
        Ok((compose_2plane(&pa, &pb), stats, align_stats))
    } else if mode == 1 && avail_shots >= 2 {
        let s0 = unpack(&buf[0..shot_bytes], &pi, le)?;
        let s1 = unpack(&buf[shot_bytes..2 * shot_bytes], &pi, le)?;
        let (s0, s1, align_stats) = align_mode1_shots(s0, s1);
        let mut f = chidori_2plane_to_1plane(&s0, &s1);
        let stats = remove_dust_ir(&mut f, ir_strength);
        Ok((f, stats, align_stats))
    } else {
        let s0 = unpack(&buf[0..shot_bytes], &pi, le)?;
        let mut f = chidori_1plane(&s0);
        let stats = remove_dust_ir(&mut f, ir_strength);
        Ok((f, stats, ShotAlignStats::default()))
    }
}

/// Unpack a real-hardware 4-plane 3x10-bit packed fine-scan Image block for any scan mode
/// (`0` = 1-shot, `1` = 2-shot, `2` = 4-shot, `3` = 8-shot), run sub-pixel inter-shot alignment,
/// honeycomb reconstruction (`chidori_1plane` / `chidori_2plane_to_1plane` / `chidori_4plane_to_2plane`),
/// apply optional IR dust & scratch removal **before** `compose_2plane` (matching `ScanMain` + `SCcore.dll`),
/// and return `(frame, ir_stats)`.
pub fn unpack_finescan(
    buf: &[u8],
    ccd_w: usize,
    ccd_h: usize,
    mode: u32,
    ir_strength: IrScratchStrength,
    le: bool,
) -> Result<(Frame10, IrCleanStats)> {
    unpack_finescan_with_stats(buf, ccd_w, ccd_h, mode, ir_strength, le).map(|(f, ir, _)| (f, ir))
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

    fn synthetic_mode2_scene(px: f64, py: f64) -> u16 {
        let e1 = 0.5 * (1.0 + ((py - 90.0) / 3.0).tanh());
        let e2 = 0.5 * (1.0 + ((px - 60.0) / 3.0).tanh());
        let d = ((px - 64.0).hypot(py - 96.0) - 26.0) / 2.8;
        let disk = 0.5 * (1.0 - d.tanh());
        let v = 180.0 + 300.0 * e1 + 160.0 * e2 + 180.0 * disk;
        v.round().clamp(0.0, 1023.0) as u16
    }

    fn make_mode2_shot(w: usize, h: usize, shot_id: usize, dx: f64, dy: f64, f: impl Fn(f64, f64) -> u16) -> Frame10 {
        let mut rgb = vec![0u16; w * h * 3];
        let mut ir = vec![340u16; w * h];
        for sy in 0..h {
            for sx in 0..w {
                let odd = (sx & 1) as f64;
                let (px, py) = match shot_id {
                    0 => (2.0 * sx as f64 + dx, 4.0 * sy as f64 + 1.0 - 2.0 * odd + dy),
                    1 => (2.0 * sx as f64 - 1.0 + dx, 4.0 * sy as f64 + 2.0 - 2.0 * odd + dy),
                    2 => (2.0 * sx as f64 + dx, 4.0 * sy as f64 + 3.0 - 2.0 * odd + dy),
                    _ => (2.0 * sx as f64 + 1.0 + dx, 4.0 * sy as f64 + 2.0 - 2.0 * odd + dy),
                };
                let v = f(px, py);
                let i = (sy * w + sx) * 3;
                rgb[i] = v;
                rgb[i + 1] = v;
                rgb[i + 2] = v;
                ir[sy * w + sx] = 340;
            }
        }
        Frame10 { w, h, rgb, ir: Some(ir) }
    }

    fn pack_shots(shots: &[&Frame10], pi: &PackInfo) -> Vec<u8> {
        let mut buf = Vec::with_capacity(pi.total_bytes() * shots.len());
        for s in shots {
            buf.extend(pack(s, pi, true));
        }
        buf
    }

    fn max_vertical_edge_period4_zipper(f: &Frame10) -> i32 {
        let mut max_err = 0i32;
        for y in 16..(f.h - 16) {
            for x in 16..(f.w - 16) {
                let g = |xx: usize, yy: usize| -> i32 { f.rgb[(yy * f.w + xx) * 3 + 1] as i32 };
                let gy = (g(x, y + 2) - g(x, y - 2)).abs();
                let gx = (g(x + 2, y) - g(x - 2, y)).abs();
                if gy > 100 && gx < 15 {
                    let err = (2 * g(x, y) - (g(x - 2, y) + g(x + 2, y))).abs() / 2;
                    if err > max_err {
                        max_err = err;
                    }
                }
            }
        }
        max_err
    }

    #[test]
    fn mode2_shot_align_eliminates_f29_barber_pole_under_2px_film_drift() {
        let (w, h) = (64, 48);
        let pi = PackInfo { xsize: w, ysize: h, dummy: 0, planes: 4 };
        let s0 = make_mode2_shot(w, h, 0, 0.0, 0.0, synthetic_mode2_scene);
        let s1 = make_mode2_shot(w, h, 1, 0.0, 0.0, synthetic_mode2_scene);
        let s2 = make_mode2_shot(w, h, 2, 0.0, -2.0, synthetic_mode2_scene);
        let s3 = make_mode2_shot(w, h, 3, 0.0, -2.0, synthetic_mode2_scene);

        let (pa_raw, pb_raw) = chidori_4plane_to_2plane(&[&s0, &s1, &s2, &s3]);
        let unaligned = compose_2plane(&pa_raw, &pb_raw);
        let raw_zipper = max_vertical_edge_period4_zipper(&unaligned);
        assert!(raw_zipper > 80, "expected severe F29 zipper, got {raw_zipper}");

        let buf = pack_shots(&[&s0, &s1, &s2, &s3], &pi);
        let (fixed, ir_stats, align_stats) =
            unpack_finescan_with_stats(&buf, w, h, 2, IrScratchStrength::Normal, true).unwrap();
        let fixed_zipper = max_vertical_edge_period4_zipper(&fixed);

        assert_eq!(align_stats.aligned_shots, 2, "stats={align_stats:?}");
        assert!(
            (1.85..=2.15).contains(&align_stats.max_shift_px),
            "unexpected max_shift_px={}",
            align_stats.max_shift_px
        );
        assert!(
            fixed_zipper < 15 && fixed_zipper * 10 < raw_zipper,
            "zipper not eliminated: raw={raw_zipper} fixed={fixed_zipper}"
        );
        assert_eq!(ir_stats.detected_pixels, 0, "false IR detections on clean frame: {ir_stats:?}");
    }

    #[test]
    fn mode2_shot_align_is_noop_on_aligned_shots() {
        let (w, h) = (64, 48);
        let pi = PackInfo { xsize: w, ysize: h, dummy: 0, planes: 4 };
        let s0 = make_mode2_shot(w, h, 0, 0.0, 0.0, synthetic_mode2_scene);
        let s1 = make_mode2_shot(w, h, 1, 0.0, 0.0, synthetic_mode2_scene);
        let s2 = make_mode2_shot(w, h, 2, 0.0, 0.0, synthetic_mode2_scene);
        let s3 = make_mode2_shot(w, h, 3, 0.0, 0.0, synthetic_mode2_scene);

        let (pa, pb) = chidori_4plane_to_2plane(&[&s0, &s1, &s2, &s3]);
        let direct = compose_2plane(&pa, &pb);
        let buf = pack_shots(&[&s0, &s1, &s2, &s3], &pi);
        let (out, _ir, align_stats) =
            unpack_finescan_with_stats(&buf, w, h, 2, IrScratchStrength::Off, true).unwrap();

        assert_eq!(align_stats.aligned_shots, 0, "stats={align_stats:?}");
        assert!(align_stats.max_shift_px < 0.05, "max_shift_px={}", align_stats.max_shift_px);
        assert_eq!(out.rgb, direct.rgb, "aligned Mode 2 output must be bit-exact");
    }

    #[test]
    fn mode2_shot_align_medoid_handles_single_outlier_and_2d_drift_with_ir() {
        let (w, h) = (64, 48);
        let pi = PackInfo { xsize: w, ysize: h, dummy: 0, planes: 4 };
        let mut s0 = make_mode2_shot(w, h, 0, 1.2, -1.6, synthetic_mode2_scene);
        let mut s1 = make_mode2_shot(w, h, 1, 0.0, 0.0, synthetic_mode2_scene);
        let mut s2 = make_mode2_shot(w, h, 2, 0.0, 0.0, synthetic_mode2_scene);
        let mut s3 = make_mode2_shot(w, h, 3, 0.0, 0.0, synthetic_mode2_scene);

        // Inject a small dust speck at (32, 24) in all shots so IR cleaning still triggers cleanly
        for s in [&mut s0, &mut s1, &mut s2, &mut s3] {
            let p = 24 * w + 32;
            s.ir.as_mut().unwrap()[p] = 520;
            s.rgb[p * 3] = 850;
            s.rgb[p * 3 + 1] = 850;
            s.rgb[p * 3 + 2] = 850;
        }

        let buf = pack_shots(&[&s0, &s1, &s2, &s3], &pi);
        let (_out, ir_stats, align_stats) =
            unpack_finescan_with_stats(&buf, w, h, 2, IrScratchStrength::Normal, true).unwrap();

        assert_eq!(align_stats.aligned_shots, 1, "expected only outlier s0 aligned: {align_stats:?}");
        assert!(
            (align_stats.max_shift_px - 2.0).abs() <= 0.15,
            "expected ~2.0 px drift, got {}",
            align_stats.max_shift_px
        );
        assert!(
            ir_stats.detected_pixels >= 4 && ir_stats.fraction_pct < 1.0,
            "unexpected IR stats: {ir_stats:?}"
        );
    }

    #[test]
    fn mode2_shot_align_handles_pure_1d_edge_without_singular_blowup() {
        let (w, h) = (64, 48);
        let pi = PackInfo { xsize: w, ysize: h, dummy: 0, planes: 4 };
        let pure_1d = |_px: f64, py: f64| -> u16 {
            let v = 180.0 + 500.0 * 0.5 * (1.0 + ((py - 96.0) / 3.0).tanh());
            v.round().clamp(0.0, 1023.0) as u16
        };
        let s0 = make_mode2_shot(w, h, 0, 0.0, 0.0, pure_1d);
        let s1 = make_mode2_shot(w, h, 1, 0.0, 0.0, pure_1d);
        let s2 = make_mode2_shot(w, h, 2, 0.0, -1.8, pure_1d);
        let s3 = make_mode2_shot(w, h, 3, 0.0, -1.8, pure_1d);

        let buf = pack_shots(&[&s0, &s1, &s2, &s3], &pi);
        let (_out, _ir, align_stats) =
            unpack_finescan_with_stats(&buf, w, h, 2, IrScratchStrength::Off, true).unwrap();

        assert_eq!(align_stats.aligned_shots, 2, "stats={align_stats:?}");
        for k in [2usize, 3] {
            let (dx, dy) = align_stats.shot_shifts_px[k];
            assert!(dx.abs() < 0.08, "shot {k} unobserved dx drifted: {dx}");
            assert!((dy - (-1.8)).abs() < 0.15, "shot {k} dy wrong: {dy}");
        }
    }

    #[test]
    fn mode1_shot_align_corrects_2shot_drift_and_preserves_clean() {
        let (w, h) = (64, 48);
        let pi = PackInfo { xsize: w, ysize: h, dummy: 0, planes: 4 };
        let make_m1 = |dx_nom: f64, dx_drift: f64, dy_drift: f64| -> Frame10 {
            let mut rgb = vec![0u16; w * h * 3];
            let ir = vec![340u16; w * h];
            for sy in 0..h {
                for sx in 0..w {
                    let px = sx as f64 + dx_nom + dx_drift;
                    let py = 2.0 * sy as f64 + (1 - (sx as i32 & 1)) as f64 + dy_drift;
                    let v = synthetic_mode2_scene(px * 2.0, py * 2.0);
                    let i = (sy * w + sx) * 3;
                    rgb[i] = v;
                    rgb[i + 1] = v;
                    rgb[i + 2] = v;
                }
            }
            Frame10 { w, h, rgb, ir: Some(ir) }
        };

        let s0 = make_m1(0.0, 0.0, 0.0);
        let s1_clean = make_m1(-1.0, 0.0, 0.0);
        let direct = chidori_2plane_to_1plane(&s0, &s1_clean);
        let buf_clean = pack_shots(&[&s0, &s1_clean], &pi);
        let (out_clean, _ir, st_clean) =
            unpack_finescan_with_stats(&buf_clean, w, h, 1, IrScratchStrength::Off, true).unwrap();
        assert_eq!(st_clean.aligned_shots, 0, "clean stats={st_clean:?}");
        assert!(st_clean.max_shift_px < 0.05);
        assert_eq!(out_clean.rgb, direct.rgb);

        let s1_drift = make_m1(-1.0, 0.0, -1.5);
        let buf_drift = pack_shots(&[&s0, &s1_drift], &pi);
        let (_out_drift, _ir, st_drift) =
            unpack_finescan_with_stats(&buf_drift, w, h, 1, IrScratchStrength::Off, true).unwrap();
        assert_eq!(st_drift.aligned_shots, 1, "drift stats={st_drift:?}");
        assert!(st_drift.shot_shifts_px[1].0.abs() < 0.15, "dx={:?}", st_drift.shot_shifts_px[1]);
        assert!(
            (st_drift.shot_shifts_px[1].1 - (-1.5)).abs() < 0.15,
            "dy={:?}",
            st_drift.shot_shifts_px[1]
        );
    }

    #[test]
    fn detect_frame_center_offset_for_slide_keeps_bright_highlights() {
        let (w, h) = (241usize, 384usize);
        let mut rgb = vec![960u16; w * h * 3]; // opaque black slide mount/mask border
        // Bright slide window (60 raw density codes) shifted +4 px right relative to true CCD center (11, 30, 219, 325)
        let (ax0, ay0, aw, ah) = Frame10::prescan_rect_for_ccd_rect(
            crate::payload::ScanMask::Full135,
            crate::payload::ScanMask::Full135.finescan_ccd_rect(),
            w,
            h,
        );
        let x0 = ax0 + 4;
        let x1 = (ax0 + aw + 4).min(w);
        for y in ay0..ay0 + ah {
            for x in x0..x1 {
                let i = (y * w + x) * 3;
                rgb[i] = 60;
                rgb[i + 1] = 60;
                rgb[i + 2] = 60;
            }
        }
        let slide = Frame10 { w, h, rgb, ir: None };
        // Negative thresholds treat 60-code highlight as rebate gap -> (0, 0)
        assert_eq!(slide.detect_frame_center_offset_for_film(crate::payload::ScanMask::Full135, false), (0, 0));
        // Positive/slide thresholds recognize bright highlight as film -> +4 px = +32 CCD X
        let (dx, dy) = slide.detect_frame_center_offset_for_film(crate::payload::ScanMask::Full135, true);
        assert_eq!(dx, 32, "expected +4px (+32 CCD X) shift for bright slide frame, got dx={dx}");
        assert_eq!(dy, 0);
    }

    #[test]
    fn detect_frame_center_offset_real_prescan_rebate_and_mask() {
        let (w, h) = (241usize, 384usize);
        let make_real_neg = |top_end: usize, bot_start: usize, peek_prev: bool, dark: bool| -> Frame10 {
            // Default fill: exposed negative (~260..340, orange mask B>G>R)
            let mut rgb = vec![0u16; w * h * 3];
            for y in 0..h {
                for x in 0..w {
                    let i = (y * w + x) * 3;
                    let texture = (((x * 13 + y * 7) % 97) as i32) - 48;
                    let is_mask_x = x < 3 || x >= w - 3;
                    let is_rebate_top = y < top_end && !(peek_prev && y < 10);
                    let is_rebate_bot = y >= bot_start;
                    let (r, g, b) = if is_mask_x {
                        (650, 660, 675)
                    } else if is_rebate_top || is_rebate_bot {
                        (112, 128, 145)
                    } else if dark {
                        (115, 128, 142)
                    } else {
                        (
                            (245 + texture).clamp(160, 420) as u16,
                            (285 + texture).clamp(190, 460) as u16,
                            (320 + texture).clamp(220, 500) as u16,
                        )
                    };
                    rgb[i] = r;
                    rgb[i + 1] = g;
                    rgb[i + 2] = b;
                }
            }
            Frame10 { w, h, rgb, ir: None }
        };

        // 1. Centered real negative (top rebate 0..20, exposed 20..363, bottom rebate 363..384)
        // PRESCAN_135_ACTIVE_RECT=(11,28,218,326) -> nom_cx=119.5, nom_cy=190.5 (symmetric 0..241 -> cx=120.0 -> +0.5px -> +8 CCD X).
        let centered = make_real_neg(20, 363, false, false);
        let (dx0, dy0) = centered.detect_frame_center_offset_for_film(crate::payload::ScanMask::Full135, false);
        assert!(dx0.abs() <= 8, "centered real prescan dx should be ~0, got {dx0}");
        assert!(dy0.abs() <= 8, "centered real prescan dy should be ~0, got {dy0}");

        // 2. Shifted +24 px downward (+2.50 mm) with previous frame peeking into y = 0..10
        let shifted = make_real_neg(44, 384, true, false);
        let (_, dy_shift) = shifted.detect_frame_center_offset_for_film(crate::payload::ScanMask::Full135, false);
        // top_edge=44 -> expected det_cy = 44 + 171 = 215 -> dy = round(215 - 191.5) = +24 px -> +96 CCD Y
        assert!(
            (dy_shift - 96).abs() <= 8,
            "expected ~+96 CCD Y (+24 px) ignoring peeking prev frame, got dy_shift={dy_shift}"
        );

        // 3. Very dark / blank frame should return (0, 0) instead of hallucinating a shift
        let dark = make_real_neg(20, 363, false, true);
        let (_, dy_dark) = dark.detect_frame_center_offset_for_film(crate::payload::ScanMask::Full135, false);
        assert_eq!(dy_dark, 0, "dark/uniform negative must return dy=0, got {dy_dark}");
    }

    #[test]
    fn prescan_rect_for_ccd_rect_and_y_shift_mask_reveal_margins() {
        let full = crate::payload::ScanMask::Full135;
        let half = crate::payload::ScanMask::Half135;
        assert_eq!(
            Frame10::prescan_rect_for_ccd_rect(full, full.finescan_ccd_rect(), 241, 384),
            (11, 30, 219, 325)
        );
        assert_eq!(
            Frame10::prescan_rect_for_ccd_rect(half, half.finescan_ccd_rect(), 241, 212),
            (14, 30, 213, 153)
        );
        let (w, h) = (241usize, 384usize);
        let mut rgb = vec![0u16; w * h * 3];
        for y in 0..h {
            for x in 0..w {
                rgb[(y * w + x) * 3] = y as u16;
            }
        }
        let f = Frame10 { w, h, rgb, ir: None };
        let (win, valid) = f.crop_with_y_shift_mask(11, 30, 219, 325, 19);
        assert_eq!((win.w, win.h), (219, 325));
        assert!(valid.iter().all(|&v| v), "30+325+19=374 stays inside 0..384");
        assert_eq!(win.rgb[0], 49);
        let (_win_far, valid_far) = f.crop_with_y_shift_mask(11, 30, 219, 325, 38);
        assert!(valid_far[0]);
        assert!(!valid_far[324], "30+324+38=392 exceeds 383 and must be marked invalid");
    }

    #[test]
    fn detect_frame_center_offset_ignores_smooth_dark_shadow_gradient() {
        let (w, h) = (241usize, 384usize);
        let mut rgb = vec![0u16; w * h * 3];
        for y in 0..h {
            // Smooth gradient from dark 130 at top to bright 380 at bottom with zero step edge
            let v = (130 + y * 250 / h) as u16;
            for x in 0..w {
                let i = (y * w + x) * 3;
                rgb[i] = v;
                rgb[i + 1] = v;
                rgb[i + 2] = v;
            }
        }
        let f = Frame10 { w, h, rgb, ir: None };
        let (_, dy) = f.detect_frame_center_offset_for_film(crate::payload::ScanMask::Full135, false);
        assert_eq!(dy, 0, "smooth dark-to-bright shadow gradient must not hallucinate rebate shift");
    }
}
