//! XPan (`65 × 24 mm`, 14-sprocket-hole / `66.50 mm` pitch) panoramic strip detection and
//! two-half overlapping image stitching using the standard physical `135F` carrier mask.
//!
//! Each XPan frame spans `65.0 mm` across a `66.50 mm` pitch (`1.50 mm` inter-frame rebate).
//! Because the metal-mask-free `135F` gate captures `33.79 mm` along the film strip (`1300` CCD lines
//! at `m = 0.585`), capturing two halves at `±14.50 mm` around the XPan center covers `62.79 mm`
//! with a `4.79 mm` central overlap (~46 prescan rows, ~368 Mode 0/1 rows, ~736 Mode 2 rows),
//! symmetrically trimmed to exact `65:24`.
//!
//! Sign convention (verified on Roll 0024 wire data, `src/payload.rs`):
//! - `+shift_001mm` advances film toward Frame `N+1` (higher strip position `pos_mm`).
//! - Half A sits at `pos_A = center - 14.50 mm` (smaller `pos_mm`).
//! - Half B sits at `pos_B = center + 14.50 mm` (larger `pos_mm`).
//! - A point at `y_A` in Half A appears at `y_B = y_A - dy_step` in Half B (`dy_step = h_A - ov_y > 0`),
//!   so Half A occupies `0..h_A` and Half B occupies `dy_step..dy_step + h_B` in stitched `Y`.

use crate::packed::Frame10;
use crate::payload::represcan::MAX_SHIFT_001MM;

/// Exposed XPan panoramic frame width along the film strip (mm).
pub const XPAN_FRAME_WIDTH_MM: f64 = 65.0;
/// Standard XPan frame pitch: 14 sprocket holes × 4.75 mm = 66.50 mm.
pub const XPAN_PITCH_MM: f64 = 66.50;
/// Standard XPan frame pitch in `0.01 mm` units (`14 × 475 = 6650`).
pub const XPAN_PITCH_001MM: i32 = 6650;
/// Half-offset from XPan center to each metal-mask-free `135F` capture (`±14.50 mm` -> `29.00 mm` step).
pub const XPAN_HALF_OFFSET_001MM: i32 = 1450;
/// Fixed-pitch `CY_AFC_FEED 0x3440` full-frame feed used during legacy fixed-pitch XPan survey (`36.00 mm`).
pub const XPAN_SURVEY_FEED_001MM: u16 = 3600;
/// Exact physical carrier pulse pitch (`38.10 mm / 346 pulses = 0.1101156 mm/pulse`, matching `CYA25` `pitch = 1101`).
pub const CARRIER_MM_PER_PULSE: f64 = 38.10 / 346.0;
/// Tolerance within which an existing `0x310c` prescan slot is reused directly as Half A or Half B without a `0x310f` call (`±1.20 mm`).
pub const XPAN_HALF_REUSE_TOL_001MM: i32 = 120;

/// Minimum combined Sobel gradient NCC score required to accept a measured overlap registration;
/// below this threshold [`stitch_xpan_pair`] falls back to nominal geometry with zero color bias correction.
const MIN_ZNCC_CONFIDENCE: f64 = 0.34;
/// Minimum vertical-gradient (`gy`) NCC required so horizontal-only sky/ocean horizons never lock onto bogus `ov_y` shifts.
const MIN_NCC_Y_CONFIDENCE: f64 = 0.24;
/// Maximum absolute per-channel additive bias correction (in 10-bit code units).
const MAX_BIAS_10BIT: f64 = 20.0;

/// One `0x310c` / `0x3112` prescan slot annotated with exact carrier metadata decoded from `0xb10e` / `0xb115`.
#[derive(Debug, Clone)]
pub struct PrescanSlotInfo {
    /// 1-based slot index emitted by the scanner.
    pub slot_index: u32,
    /// Raw `FrmPos` carrier pulse counter (`0xb10e +0x184` / `0xb115 +0x1b0`).
    pub frm_pos_pulses: Option<u16>,
    /// Continuous physical strip position in `0.01 mm` units relative to slot 1 (`0`).
    pub pos_001mm: i32,
    /// Carrier skipped-frame count (`Pas`, `0xb10e +0x168`; `1` on clean `66.50 mm` XPan steps).
    pub pass_count: u32,
    /// Carrier DX edge code (`0xb10e +0x164`; `0x0000` on fogged leader, `0x80xx` on film body).
    pub dx_code: u16,
    /// Carrier `DensInfo` (`0xb10e +0x16c`; `0` = normal, `2` = dense, `3` = overexposed/fogged leader).
    pub dens_info: u32,
    /// Carrier `KomaType_Cy` mapped (`0xb10e +0x170`).
    pub mode_170: u32,
    /// Decoded raw prescan image for this slot.
    pub image: Frame10,
}

/// Optional single `+30.00 mm` `0x310f` phase probe target used to resolve whether `CYA25`'s optical
/// lock stopped on Half A (`+15 mm` to center), Half B (`-15 mm` to center), or Center (`0 mm`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct XPanOpticalPhaseProbe {
    /// 1-based carrier slot index selected for the phase probe.
    pub probe_slot: u32,
    /// Shift in `0.01 mm` applied to `probe_slot` (nominally `+3000` = `+30.00 mm`).
    pub probe_shift_001mm: i32,
    /// Absolute strip position of the probe image in `0.01 mm` relative to slot 1.
    pub probe_pos_001mm: i32,
    /// Median optical lock period (mm, nominally `~66.50 mm`).
    pub lock_period_mm: f64,
    /// Consensus optical lock phase `pos_mm mod lock_period_mm`.
    pub lock_phi_mm: f64,
}

/// Carrier-slot mapping and prescan alignment metadata for a single XPan frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct XPanFrameGeom {
    /// 1-based carrier slot used for Half A (may equal `slot_b` when only one optical slot exists per XPan frame).
    pub slot_a: u32,
    /// Signed shift in `0.01 mm` units applied relative to `slot_a`'s real anchor position.
    pub shift_a_001mm: i32,
    /// 1-based carrier slot used for Half B.
    pub slot_b: u32,
    /// Signed shift in `0.01 mm` units applied relative to `slot_b`'s real anchor position.
    pub shift_b_001mm: i32,
    /// Total number of `0x310c` prescan slots acquired on the strip.
    pub survey_slots: u32,
    /// Nominal pitch between slots in `0.01 mm` units (used only as fallback when `xpan_slot_positions_001mm` is empty).
    pub survey_pitch_001mm: i32,
    /// Detected XPan frame center along the strip in `0.01 mm` units (relative to slot 1 = `0`).
    pub center_pos_001mm: i32,
    /// Prescan-measured lateral offset of Half B relative to Half A in prescan pixels.
    pub prescan_dx_px: i32,
    /// Prescan-measured vertical overlap between Half A and Half B in prescan pixels.
    pub prescan_overlap_y_px: i32,
    /// Prescan half dimensions `(w, h)` corresponding to `prescan_dx_px` / `prescan_overlap_y_px`.
    pub prescan_dims: (usize, usize),
    /// True if Half A reused `slots[slot_a - 1]` directly from `0x310c` without a `0x310f` call.
    pub reused_a: bool,
    /// True if Half B reused `slots[slot_b - 1]` directly from `0x310c` without a `0x310f` call.
    pub reused_b: bool,
    /// Actual strip distance (`pos_B - pos_A`) in `0.01 mm` of the prescan halves (nominally `3000`).
    pub prescan_step_001mm: i32,
}

/// One XPan frame discovered on a fixed-pitch `135F` survey strip.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DetectedXPanFrame {
    /// 1-based XPan frame number along the strip.
    pub index: u32,
    /// Center position along the strip in `0.01 mm` units (slot 1 center = `0`).
    pub center_pos_001mm: i32,
    /// Resolved two-half carrier slot & shift geometry.
    pub geom: XPanFrameGeom,
}

/// Output of [`stitch_xpan_pair`], including registration and photometric diagnostics.
#[derive(Debug, Clone)]
pub struct StitchResult {
    /// Stitched panoramic 10-bit RGB(+optional IR) frame.
    pub frame: Frame10,
    /// Lateral shift of Half B relative to Half A in pixels (`x_A = x_B + dx_px`).
    pub dx_px: f64,
    /// Vertical overlap in pixels (`dy_step = h_A - overlap_y_px`).
    pub overlap_y_px: f64,
    /// Peak normalized cross-correlation in `[-1.0, 1.0]`.
    pub zncc: f64,
    /// Per-channel additive bias subtracted from Half B to match Half A (`[-35.0, +35.0]`).
    pub bias_rgb: [f64; 3],
    /// True if registration confidence was below `MIN_ZNCC_CONFIDENCE` and nominal geometry was used.
    pub used_fallback: bool,
}

/// Compute exact continuous physical positions (`0.01 mm` relative to slot 1 = `0`) for all
/// prescan slots. Uses exact carrier `FrmPos` pulse counts (`0xb10e +0x184` / `0xb115 +0x1b0`)
/// whenever every slot carries them; otherwise falls back to uniform `fallback_pitch_001mm`.
pub fn compute_slot_positions_001mm(slots: &mut [PrescanSlotInfo], fallback_pitch_001mm: i32) {
    if slots.is_empty() {
        return;
    }
    let pitch = fallback_pitch_001mm.max(1);
    if slots.iter().all(|s| s.frm_pos_pulses.is_some()) {
        let p0 = slots[0].frm_pos_pulses.unwrap() as i64;
        for s in slots.iter_mut() {
            let p = s.frm_pos_pulses.unwrap() as i64;
            s.pos_001mm = ((p - p0) as f64 * CARRIER_MM_PER_PULSE * 100.0).round() as i32;
        }
    } else {
        for s in slots.iter_mut() {
            s.pos_001mm = s.slot_index.saturating_sub(1) as i32 * pitch;
        }
    }
}

/// Map a continuous strip position (`0.01 mm`, slot 1 = `0`) to the closest real carrier anchor
/// slot `1..=anchors_001mm.len()` and its signed residual shift (`0.01 mm`).
pub fn strip_pos_to_anchor_slot(target_001mm: i32, anchors_001mm: &[i32]) -> (u32, i32) {
    if anchors_001mm.is_empty() {
        return (1, target_001mm.clamp(-MAX_SHIFT_001MM, MAX_SHIFT_001MM));
    }
    let mut best_idx = 0usize;
    let mut best_dist = (target_001mm - anchors_001mm[0]).abs();
    for (i, &anc) in anchors_001mm.iter().enumerate().skip(1) {
        let d = (target_001mm - anc).abs();
        if d < best_dist {
            best_dist = d;
            best_idx = i;
        }
    }
    let shift = (target_001mm - anchors_001mm[best_idx]).clamp(-MAX_SHIFT_001MM, MAX_SHIFT_001MM);
    ((best_idx + 1) as u32, shift)
}

/// Resolve Half A (`center + user_shift - 15.00 mm`) and Half B (`center + user_shift + 15.00 mm`)
/// against real carrier anchor positions (`anchors_001mm`). Allows `slot_a == slot_b` with distinct
/// shifts when only one optical carrier slot exists per XPan frame (verified supported in `PPC25`).
pub fn xpan_half_targets_from_anchors(
    center_pos_001mm: i32,
    user_shift_001mm: i32,
    anchors_001mm: &[i32],
) -> ((u32, i32), (u32, i32)) {
    let center = center_pos_001mm.saturating_add(user_shift_001mm);
    let pos_a = center.saturating_sub(XPAN_HALF_OFFSET_001MM);
    let pos_b = center.saturating_add(XPAN_HALF_OFFSET_001MM);
    (
        strip_pos_to_anchor_slot(pos_a, anchors_001mm),
        strip_pos_to_anchor_slot(pos_b, anchors_001mm),
    )
}

/// Map a continuous strip position (`0.01 mm`, slot 1 center = `0`) to the nearest valid
/// 1-based survey slot in `1..=survey_slots` and its signed residual shift (`0.01 mm`).
pub fn strip_pos_to_slot_and_shift(
    pos_001mm: i32,
    survey_slots: u32,
    survey_pitch_001mm: i32,
) -> (u32, i32) {
    let max_slot = survey_slots.max(1);
    let pitch = survey_pitch_001mm.max(1);
    let raw = (pos_001mm as f64 / pitch as f64).round() as i64 + 1;
    let slot = raw.clamp(1, max_slot as i64) as u32;
    let nominal = (slot as i32 - 1) * pitch;
    let shift = (pos_001mm - nominal).clamp(-MAX_SHIFT_001MM, MAX_SHIFT_001MM);
    (slot, shift)
}

/// Resolve Half A (`center - 15.00 mm`) and Half B (`center + 15.00 mm`) carrier targets
/// `(slot, shift_001mm)`. Guarantees `slot_a < slot_b` whenever `survey_slots >= 2` so the
/// scanner always addresses two distinct physical slots for Half A and Half B.
pub fn xpan_half_targets(
    center_pos_001mm: i32,
    user_shift_001mm: i32,
    survey_slots: u32,
    survey_pitch_001mm: i32,
) -> ((u32, i32), (u32, i32)) {
    let max_slot = survey_slots.max(1);
    let pitch = survey_pitch_001mm.max(1);
    let center = center_pos_001mm.saturating_add(user_shift_001mm);
    let pos_a = center.saturating_sub(XPAN_HALF_OFFSET_001MM);
    let pos_b = center.saturating_add(XPAN_HALF_OFFSET_001MM);

    let (mut slot_a, _) = strip_pos_to_slot_and_shift(pos_a, max_slot, pitch);
    let (mut slot_b, _) = strip_pos_to_slot_and_shift(pos_b, max_slot, pitch);

    if max_slot >= 2 && slot_a >= slot_b {
        if slot_a >= max_slot {
            slot_a = max_slot - 1;
            slot_b = max_slot;
        } else {
            slot_b = slot_a + 1;
        }
    }

    let shift_a = (pos_a - (slot_a as i32 - 1) * pitch).clamp(-MAX_SHIFT_001MM, MAX_SHIFT_001MM);
    let shift_b = (pos_b - (slot_b as i32 - 1) * pitch).clamp(-MAX_SHIFT_001MM, MAX_SHIFT_001MM);
    ((slot_a, shift_a), (slot_b, shift_b))
}

/// Compute interior mean luminance and mean horizontal row standard deviation for a prescan frame.
fn slot_interior_stats(img: &Frame10) -> (f64, f64) {
    if img.w == 0 || img.h == 0 || img.rgb.len() < img.w * img.h * 3 {
        return (0.0, 0.0);
    }
    let x0 = (img.w * 20 / 100).min(img.w - 1);
    let x1 = (img.w * 80 / 100).max(x0 + 1).min(img.w);
    let y0 = (img.h * 12 / 100).min(img.h - 1);
    let y1 = (img.h * 88 / 100).max(y0 + 1).min(img.h);
    let nx = (x1 - x0) as f64;
    let ny = (y1 - y0) as f64;
    let mut sum_mean = 0.0f64;
    let mut sum_std = 0.0f64;
    for y in y0..y1 {
        let row = y * img.w;
        let mut rs = 0.0f64;
        let mut rss = 0.0f64;
        for x in x0..x1 {
            let i = (row + x) * 3;
            let v = luma_10bit(img.rgb[i], img.rgb[i + 1], img.rgb[i + 2]) as f64;
            rs += v;
            rss += v * v;
        }
        let rm = rs / nx;
        let var = (rss / nx - rm * rm).max(0.0);
        sum_mean += rm;
        sum_std += var.sqrt();
    }
    (sum_mean / ny, sum_std / ny)
}

/// Identify the leading fogged-leader prefix length (`0..slots.len()`). Never discards all slots.
fn leading_leader_prefix_len(slots: &[PrescanSlotInfo], is_pos: bool) -> usize {
    if slots.len() <= 1 {
        return 0;
    }
    let roll_has_dx = slots.iter().any(|s| (s.dx_code & 0x8000) != 0);
    let mut prefix = 0usize;
    for s in slots {
        let (mean, rstd) = slot_interior_stats(&s.image);
        let dx_leader = roll_has_dx && s.dx_code == 0 && s.dens_info >= 3;
        let img_leader = !is_pos && s.dens_info >= 3 && mean > 740.0 && rstd < 35.0;
        if dx_leader || img_leader {
            prefix += 1;
        } else {
            break;
        }
    }
    if prefix >= slots.len() {
        0
    } else {
        prefix
    }
}

/// Detect consecutive non-leader optical lock pairs spaced at the `66.50 mm` (14-hole) XPan pitch.
/// Returns `(lock_slot_indices, lock_periods_mm, lock_period_mm, lock_phi_mm)`.
fn find_optical_lock_lattice(
    slots: &[PrescanSlotInfo],
    start_idx: usize,
) -> Option<(Vec<usize>, f64, f64)> {
    let mut periods = Vec::new();
    let mut locked_set = vec![false; slots.len()];
    for i in (start_idx + 1)..slots.len() {
        let d_mm = (slots[i].pos_001mm - slots[i - 1].pos_001mm) as f64 / 100.0;
        let strict_hit = (63.5..=69.5).contains(&d_mm);
        let pas_hit = slots[i].pass_count == 1 && (62.0..=71.0).contains(&d_mm);
        if strict_hit || pas_hit {
            periods.push(d_mm);
            locked_set[i - 1] = true;
            locked_set[i] = true;
        }
    }
    if periods.is_empty() {
        return None;
    }
    periods.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let med = periods[periods.len() / 2].clamp(65.5, 67.5);

    let locked_indices: Vec<usize> = locked_set
        .iter()
        .enumerate()
        .filter_map(|(i, &ok)| ok.then_some(i))
        .collect();
    if locked_indices.is_empty() {
        return None;
    }

    // Circular mean phase `pos_mm mod med` across all locked slots.
    let tau = std::f64::consts::TAU;
    let mut sx = 0.0f64;
    let mut sy = 0.0f64;
    for &idx in &locked_indices {
        let ang = tau * (slots[idx].pos_001mm as f64 / 100.0) / med;
        sx += ang.cos();
        sy += ang.sin();
    }
    let phi = (sy.atan2(sx) * med / tau).rem_euclid(med);
    Some((locked_indices, med, phi))
}

/// Normalize angle/offset `d` into `[-period/2, +period/2)`.
#[inline]
fn wrap_half_period(d: f64, period: f64) -> f64 {
    let half = period * 0.5;
    (d + half).rem_euclid(period) - half
}

/// Inspect `0x310c` prescan slots for carrier optical lock onto the `66.50 mm` XPan pitch and, if
/// present, return a single `+30.00 mm` `0x310f` probe target to resolve whether the carrier locked
/// on Half A (`+15 mm`), Half B (`-15 mm`), or Center (`0 mm`).
pub fn find_xpan_optical_phase_probe(
    slots: &[PrescanSlotInfo],
    is_pos: bool,
    _y_px_per_mm: f64,
) -> Option<XPanOpticalPhaseProbe> {
    let start_idx = leading_leader_prefix_len(slots, is_pos);
    let (locked_indices, lock_period_mm, lock_phi_mm) = find_optical_lock_lattice(slots, start_idx)?;

    // Choose a middle locked slot with strong interior texture (avoiding strip ends and blanks).
    let mid_pos = (locked_indices.len() - 1) as f64 * 0.5;
    let mut best_idx = locked_indices[locked_indices.len() / 2];
    let mut best_score = -1.0f64;
    for (rank, &si) in locked_indices.iter().enumerate() {
        let (mean, rstd) = slot_interior_stats(&slots[si].image);
        let center_bias = 1.0 - ((rank as f64 - mid_pos) / (mid_pos + 1.0)).abs() * 0.35;
        let tex_bonus = if !is_pos && mean < 150.0 && rstd < 12.0 {
            0.05
        } else {
            (rstd / 40.0).clamp(0.15, 1.5)
        };
        let end_penalty = if si + 1 == slots.len() { 0.4 } else { 1.0 };
        let score = center_bias * tex_bonus * end_penalty;
        if score > best_score {
            best_score = score;
            best_idx = si;
        }
    }

    let slot = &slots[best_idx];
    // +32.50 mm places the trailing 1.5 mm rebate cleanly inside the metal-mask-free interior
    // (y ≈ 325..348 inside rows 26..356) for Half A (+12.5..+16.0 mm), Half B (-16.0..-12.5 mm),
    // and Center (0 mm) optical locks.
    let probe_shift_001mm = 3250;
    Some(XPanOpticalPhaseProbe {
        probe_slot: slot.slot_index,
        probe_shift_001mm,
        probe_pos_001mm: slot.pos_001mm + probe_shift_001mm,
        lock_period_mm,
        lock_phi_mm,
    })
}

/// Detect XPan frames (`65.0 mm` exposed frames on `66.50 mm` pitch) using exact carrier strip
/// positions (`PrescanSlotInfo::pos_001mm`), leader/blank rejection, carrier optical-lock lattice,
/// and an optional single `+30.00 mm` phase probe.
pub fn detect_xpan_frames_from_slots(
    slots: &[PrescanSlotInfo],
    phase_probe: Option<(&XPanOpticalPhaseProbe, &Frame10)>,
    is_pos: bool,
    y_px_per_mm: f64,
) -> Vec<DetectedXPanFrame> {
    if slots.is_empty() {
        return Vec::new();
    }
    let survey_slots = slots.len() as u32;
    let anchors: Vec<i32> = slots.iter().map(|s| s.pos_001mm).collect();
    let fallback_pitch = if anchors.len() >= 2 {
        let mut diffs: Vec<i32> = anchors.windows(2).map(|w| (w[1] - w[0]).max(1)).collect();
        diffs.sort_unstable();
        diffs[diffs.len() / 2]
    } else {
        XPAN_SURVEY_FEED_001MM as i32
    };
    let px_per_mm = if y_px_per_mm.is_finite() && y_px_per_mm > 0.5 {
        y_px_per_mm
    } else {
        9.602_137
    };

    let build_detected = |centers_001mm: Vec<i32>| -> Vec<DetectedXPanFrame> {
        centers_001mm
            .into_iter()
            .enumerate()
            .map(|(i, center_pos_001mm)| {
                let ((slot_a, shift_a_001mm), (slot_b, shift_b_001mm)) =
                    xpan_half_targets_from_anchors(center_pos_001mm, 0, &anchors);
                let mut reused_a = shift_a_001mm.abs() <= XPAN_HALF_REUSE_TOL_001MM;
                let mut reused_b = shift_b_001mm.abs() <= XPAN_HALF_REUSE_TOL_001MM;
                if slot_a == slot_b && reused_a && reused_b {
                    if shift_a_001mm.abs() <= shift_b_001mm.abs() {
                        reused_b = false;
                    } else {
                        reused_a = false;
                    }
                }
                let anc_a = anchors.get(slot_a.saturating_sub(1) as usize).copied().unwrap_or(0);
                let anc_b = anchors.get(slot_b.saturating_sub(1) as usize).copied().unwrap_or(0);
                let actual_a = if reused_a { anc_a } else { anc_a + shift_a_001mm };
                let actual_b = if reused_b { anc_b } else { anc_b + shift_b_001mm };
                let prescan_step_001mm = (actual_b - actual_a).max(1000);
                DetectedXPanFrame {
                    index: (i + 1) as u32,
                    center_pos_001mm,
                    geom: XPanFrameGeom {
                        slot_a,
                        shift_a_001mm,
                        slot_b,
                        shift_b_001mm,
                        survey_slots,
                        survey_pitch_001mm: fallback_pitch,
                        center_pos_001mm,
                        prescan_dx_px: 0,
                        prescan_overlap_y_px: 0,
                        prescan_dims: (0, 0),
                        reused_a,
                        reused_b,
                        prescan_step_001mm,
                    },
                }
            })
            .collect()
    };

    if slots.len() == 1 {
        return build_detected(vec![slots[0].pos_001mm]);
    }

    let start_idx = leading_leader_prefix_len(slots, is_pos);
    let active_slots = &slots[start_idx..];
    let first_non_leader_start_mm = active_slots[0].pos_001mm as f64 / 100.0
        - (active_slots[0].image.h as f64 * 0.5 / px_per_mm);

    // Project every non-leader slot (plus optional phase_probe) onto real 0.20 mm strip bins.
    const BIN_MM: f64 = 0.20;
    let mut min_mm = f64::INFINITY;
    let mut max_mm = f64::NEG_INFINITY;
    for s in active_slots {
        let half_mm = s.image.h as f64 * 0.5 / px_per_mm;
        let c_mm = s.pos_001mm as f64 / 100.0;
        min_mm = min_mm.min(c_mm - half_mm);
        max_mm = max_mm.max(c_mm + half_mm);
    }
    if let Some((probe, pimg)) = phase_probe {
        let half_mm = pimg.h as f64 * 0.5 / px_per_mm;
        let c_mm = probe.probe_pos_001mm as f64 / 100.0;
        min_mm = min_mm.min(c_mm - half_mm);
        max_mm = max_mm.max(c_mm + half_mm);
    }
    if !min_mm.is_finite() || !max_mm.is_finite() || max_mm <= min_mm {
        return build_detected(vec![slots[start_idx].pos_001mm]);
    }

    let n_bins = (((max_mm - min_mm) / BIN_MM).ceil() as usize).max(1);
    let mut bin_sum = vec![0.0f64; n_bins];
    let mut bin_std_sum = vec![0.0f64; n_bins];
    let mut bin_cnt = vec![0u32; n_bins];

    let project_image = |img: &Frame10,
                         slot_center_mm: f64,
                         bin_sum: &mut [f64],
                         bin_std_sum: &mut [f64],
                         bin_cnt: &mut [u32]| {
        if img.w == 0 || img.h == 0 || img.rgb.len() < img.w * img.h * 3 {
            return;
        }
        let x0 = (img.w * 22 / 100).min(img.w - 1);
        let x1 = (img.w * 78 / 100).max(x0 + 1).min(img.w);
        let (y0, y1) = if img.h == crate::payload::prescan::DEFAULT_HEIGHT {
            (20usize, 364usize)
        } else {
            let m = (img.h / 50).min(4);
            (m, img.h.saturating_sub(m).max(m + 1))
        };
        let row_n = (x1 - x0) as f64;
        let (slot_med, _) = slot_interior_stats(img);
        let mask_cut = slot_med + 170.0;
        let y_mid = (img.h as f64 - 1.0) * 0.5;
        for y in y0..y1 {
            let row = y * img.w;
            let mut sum = 0.0f64;
            let mut sq = 0.0f64;
            for x in x0..x1 {
                let i = (row + x) * 3;
                let v = luma_10bit(img.rgb[i], img.rgb[i + 1], img.rgb[i + 2]) as f64;
                sum += v;
                sq += v * v;
            }
            let rmean = sum / row_n;
            // Skip opaque metal carrier mask rows on negative film.
            if !is_pos && rmean > mask_cut && rmean > 680.0 {
                continue;
            }
            let rstd = (sq / row_n - rmean * rmean).max(0.0).sqrt();
            let pos_mm = slot_center_mm + (y as f64 - y_mid) / px_per_mm;
            let bi = ((pos_mm - min_mm) / BIN_MM).floor() as isize;
            if bi < 0 || bi >= n_bins as isize {
                continue;
            }
            bin_sum[bi as usize] += rmean;
            bin_std_sum[bi as usize] += rstd;
            bin_cnt[bi as usize] += 1;
        }
    };

    for s in active_slots {
        project_image(
            &s.image,
            s.pos_001mm as f64 / 100.0,
            &mut bin_sum,
            &mut bin_std_sum,
            &mut bin_cnt,
        );
    }
    if let Some((probe, pimg)) = phase_probe {
        project_image(
            pimg,
            probe.probe_pos_001mm as f64 / 100.0,
            &mut bin_sum,
            &mut bin_std_sum,
            &mut bin_cnt,
        );
    }

    let mut bin_valid = vec![false; n_bins];
    let mut bin_luma = vec![f64::NAN; n_bins];
    let mut bin_std = vec![0.0f64; n_bins];
    let mut valid_vals = Vec::new();
    for b in 0..n_bins {
        if bin_cnt[b] > 0 {
            let v = bin_sum[b] / bin_cnt[b] as f64;
            bin_valid[b] = true;
            bin_luma[b] = v;
            bin_std[b] = bin_std_sum[b] / bin_cnt[b] as f64;
            valid_vals.push(v);
        }
    }

    let nominal_tiling = || -> Vec<i32> {
        let strip_len_mm = max_mm - min_mm;
        let count = ((strip_len_mm + 2.0) / XPAN_PITCH_MM).round().max(1.0) as usize;
        let total_span = (count.saturating_sub(1)) as f64 * XPAN_PITCH_MM;
        let start_mm = (min_mm + max_mm) * 0.5 - total_span * 0.5;
        let lo_001 = anchors.first().copied().unwrap_or(0);
        let hi_001 = anchors.last().copied().unwrap_or(lo_001).max(lo_001);
        (0..count)
            .map(|i| {
                let c_mm = start_mm + i as f64 * XPAN_PITCH_MM;
                ((c_mm * 100.0).round() as i32).clamp(lo_001, hi_001)
            })
            .collect()
    };

    if valid_vals.len() < 40 {
        return build_detected(nominal_tiling());
    }

    valid_vals.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let pct = |q: f64| -> f64 {
        let idx = ((valid_vals.len() - 1) as f64 * q).round() as usize;
        valid_vals[idx.min(valid_vals.len() - 1)]
    };
    let p05 = pct(0.05);
    let p50 = pct(0.50);
    let p95 = pct(0.95);
    let spread = p95 - p05;

    let optical_lock = find_optical_lock_lattice(slots, start_idx);

    // If neither dynamic range nor carrier optical lock exists, fall back to nominal tiling.
    if spread < 25.0 && optical_lock.is_none() {
        return build_detected(nominal_tiling());
    }

    // Mild 3-bin smoothing strictly over observed valid bins (never bridging unscanned 30 mm gaps).
    let mut smooth = vec![f64::NAN; n_bins];
    for b in 0..n_bins {
        if !bin_valid[b] {
            continue;
        }
        let b0 = b.saturating_sub(1);
        let b1 = (b + 1).min(n_bins - 1);
        let mut s = 0.0;
        let mut c = 0.0;
        for j in b0..=b1 {
            if bin_valid[j] {
                s += bin_luma[j];
                c += 1.0;
            }
        }
        if c > 0.0 {
            smooth[b] = s / c;
        }
    }

    let base_ref = if is_pos { p95 } else { p05 };
    let exp_delta = (0.16 * spread).max(32.0);
    let is_exposed_bin = |b: usize| -> bool {
        if !bin_valid[b] {
            return false;
        }
        let v = smooth[b];
        let above_base = if is_pos { base_ref - v } else { v - base_ref };
        above_base >= exp_delta || bin_std[b] >= 18.0
    };

    // Border score computed strictly on valid observed bins and their valid neighbors (±1.2..±5.0 mm).
    let norm = (if is_pos { base_ref - p50 } else { p50 - base_ref }).max(12.0);
    let mut border_score = vec![0.0f64; n_bins];
    for b in 0..n_bins {
        if !bin_valid[b] {
            continue;
        }
        let v = smooth[b];
        let base_s = if is_pos {
            (v - p50).max(0.0) / norm
        } else {
            (p50 - v).max(0.0) / norm
        };
        let l0 = b.saturating_sub(25);
        let l1 = b.saturating_sub(6);
        let r0 = (b + 6).min(n_bins);
        let r1 = (b + 25).min(n_bins);
        let mut nb_sum = 0.0;
        let mut nb_cnt = 0.0;
        for j in l0..l1 {
            if bin_valid[j] {
                nb_sum += smooth[j];
                nb_cnt += 1.0;
            }
        }
        for j in r0..r1 {
            if bin_valid[j] {
                nb_sum += smooth[j];
                nb_cnt += 1.0;
            }
        }
        let local_s = if nb_cnt > 0.0 {
            let nb = nb_sum / nb_cnt;
            if is_pos {
                (v - nb).max(0.0) / norm
            } else {
                (nb - v).max(0.0) / norm
            }
        } else {
            0.0
        };
        border_score[b] = (0.35 * base_s + 0.65 * local_s).clamp(0.0, 2.0);
    }

    let mean_score = |c_mm: f64, half_w_mm: f64| -> Option<f64> {
        let a = ((c_mm - half_w_mm - min_mm) / BIN_MM).floor() as isize;
        let b = ((c_mm + half_w_mm - min_mm) / BIN_MM).ceil() as isize;
        if b < 0 || a >= n_bins as isize {
            return None;
        }
        let lo = a.max(0) as usize;
        let hi = b.min(n_bins as isize - 1) as usize;
        if hi < lo {
            return None;
        }
        let mut sum = 0.0;
        let mut cnt = 0usize;
        for j in lo..=hi {
            if bin_valid[j] {
                sum += border_score[j];
                cnt += 1;
            }
        }
        (cnt > 0).then_some(sum / cnt as f64)
    };

    let candidate_stats = |c_mm: f64, half_w_mm: f64| -> (f64, usize, f64, f64) {
        let a = ((c_mm - half_w_mm - min_mm) / BIN_MM).floor() as isize;
        let b = ((c_mm + half_w_mm - min_mm) / BIN_MM).ceil() as isize;
        if b < 0 || a >= n_bins as isize {
            return (0.0, 0, 0.0, 0.0);
        }
        let lo = a.max(0) as usize;
        let hi = b.min(n_bins as isize - 1) as usize;
        let mut exp_n = 0usize;
        let mut tot_n = 0usize;
        let mut above_vals = Vec::new();
        let mut std_sum = 0.0f64;
        for j in lo..=hi {
            if !bin_valid[j] {
                continue;
            }
            if is_exposed_bin(j) {
                exp_n += 1;
            }
            let ab = if is_pos {
                (base_ref - smooth[j]).max(0.0)
            } else {
                (smooth[j] - base_ref).max(0.0)
            };
            above_vals.push(ab);
            std_sum += bin_std[j];
            tot_n += 1;
        }
        if tot_n == 0 {
            return (0.0, 0, 0.0, 0.0);
        }
        above_vals.sort_by(|x, y| x.partial_cmp(y).unwrap_or(std::cmp::Ordering::Equal));
        let p75_idx = ((above_vals.len() - 1) as f64 * 0.75).round() as usize;
        let p75_above = above_vals[p75_idx.min(above_vals.len() - 1)];
        let mean_tex = std_sum / tot_n as f64;
        (exp_n as f64 / tot_n as f64, tot_n, p75_above, mean_tex)
    };

    let (best_period, best_phi, lock_delta_center): (f64, f64, Option<(Vec<usize>, f64)>) =
        if let Some((locked_indices, lock_period, lock_phi)) = optical_lock {
            let half_p = lock_period * 0.5;
            let mut resolved_delta: Option<f64> = None;

            // Primary phase resolution: inspect the single +30.00 mm probe image when provided.
            if let Some((probe, pimg)) = phase_probe {
                let probe_c_mm = probe.probe_pos_001mm as f64 / 100.0;
                let slot_mid_pos_mm = slots
                    .get(probe.probe_slot.saturating_sub(1) as usize)
                    .map(|s| s.pos_001mm as f64 / 100.0)
                    .unwrap_or(probe_c_mm - probe.probe_shift_001mm as f64 / 100.0);

                // Search strictly inside the clean metal-mask-free interior of the probe image
                // (rows 26..h-28 on raw 241×384 prescans) for a narrow 1.5 mm inter-frame rebate.
                let x0 = (pimg.w * 22 / 100).min(pimg.w.saturating_sub(1));
                let x1 = (pimg.w * 78 / 100).max(x0 + 1).min(pimg.w);
                let row_n = (x1 - x0).max(1) as f64;
                let y_mid = (pimg.h as f64 - 1.0) * 0.5;
                let (y_clean_lo, y_clean_hi) = if pimg.h == crate::payload::prescan::DEFAULT_HEIGHT {
                    (26usize, pimg.h.saturating_sub(28))
                } else {
                    let m = (pimg.h / 16).min(4);
                    (m, pimg.h.saturating_sub(m).max(m + 1))
                };
                let (probe_med, _) = slot_interior_stats(pimg);
                let probe_mask_cut = probe_med + 170.0;
                let mut pr_luma = Vec::with_capacity(pimg.h);
                let mut pr_std = Vec::with_capacity(pimg.h);
                for y in 0..pimg.h {
                    let row = y * pimg.w;
                    let mut rs = 0.0f64;
                    let mut rss = 0.0f64;
                    for x in x0..x1 {
                        let i = (row + x) * 3;
                        let v = luma_10bit(pimg.rgb[i], pimg.rgb[i + 1], pimg.rgb[i + 2]) as f64;
                        rs += v;
                        rss += v * v;
                    }
                    let rm = rs / row_n;
                    pr_luma.push(rm);
                    pr_std.push((rss / row_n - rm * rm).max(0.0).sqrt());
                }
                let is_masked_row = |yy: usize| !is_pos && pr_luma[yy] > probe_mask_cut && pr_luma[yy] > 680.0;
                let mut reb_scores = vec![0.0f64; pimg.h];
                let mut best_reb_score = 0.0f64;
                let mut best_reb_y = pimg.h / 2;
                let nb_lo = (2.0 * px_per_mm).round() as isize;
                let nb_hi = (5.0 * px_per_mm).round() as isize;
                for y in y_clean_lo..y_clean_hi {
                    if is_masked_row(y) {
                        continue;
                    }
                    let mut nb_s = 0.0f64;
                    let mut nb_c = 0.0f64;
                    for d in -nb_hi..=-nb_lo {
                        let yy = y as isize + d;
                        if yy >= y_clean_lo as isize && yy < y_clean_hi as isize {
                            let yu = yy as usize;
                            if !is_masked_row(yu) {
                                nb_s += pr_luma[yu];
                                nb_c += 1.0;
                            }
                        }
                    }
                    for d in nb_lo..=nb_hi {
                        let yy = y as isize + d;
                        if yy >= y_clean_lo as isize && yy < y_clean_hi as isize {
                            let yu = yy as usize;
                            if !is_masked_row(yu) {
                                nb_s += pr_luma[yu];
                                nb_c += 1.0;
                            }
                        }
                    }
                    if nb_c < 4.0 {
                        continue;
                    }
                    let nb_mean = nb_s / nb_c;
                    let contrast = if is_pos {
                        (pr_luma[y] - nb_mean).max(0.0) / norm
                    } else {
                        (nb_mean - pr_luma[y]).max(0.0) / norm
                    };
                    let base_ok = if is_pos {
                        pr_luma[y] > p50
                    } else {
                        pr_luma[y] < p50 || contrast > 0.75
                    };
                    if !base_ok {
                        continue;
                    }
                    // Rebate must be relatively uniform across its row (low texture).
                    let flat_factor = if pr_std[y] < 28.0 {
                        1.0
                    } else if pr_std[y] < 50.0 {
                        0.65
                    } else {
                        0.25
                    };
                    let sc = contrast * flat_factor;
                    reb_scores[y] = sc;
                    if sc > best_reb_score {
                        best_reb_score = sc;
                        best_reb_y = y;
                    }
                }
                if best_reb_score >= 0.40 {
                    // Centroid over the contiguous flat rebate band (within ±1.5 mm of peak) so we
                    // locate the rebate center rather than its leading edge (~0.75 mm bias).
                    let rad = (1.5 * px_per_mm).round() as usize;
                    let c_lo = best_reb_y.saturating_sub(rad).max(y_clean_lo);
                    let c_hi = (best_reb_y + rad + 1).min(y_clean_hi);
                    let thr = best_reb_score * 0.85;
                    let mut wy = 0.0f64;
                    let mut wsum = 0.0f64;
                    for y in c_lo..c_hi {
                        if reb_scores[y] >= thr {
                            wy += y as f64 * reb_scores[y];
                            wsum += reb_scores[y];
                        }
                    }
                    let peak_y = if wsum > 0.0 { wy / wsum } else { best_reb_y as f64 };
                    let best_reb_mm = probe_c_mm + (peak_y - y_mid) / px_per_mm;
                    let dc = wrap_half_period((best_reb_mm - half_p) - slot_mid_pos_mm, lock_period);
                    resolved_delta = Some(dc);
                } else if let Some(mid_slot) = slots.get(probe.probe_slot.saturating_sub(1) as usize) {
                    // No rebate inside clean probe interior: check overlap continuity via gradient NCC.
                    let ha = mid_slot.image.crop_135_prescan_active();
                    let hb = pimg.crop_135_prescan_active();
                    let step_mm = probe.probe_shift_001mm as f64 / 100.0;
                    let exp_ov = (ha.h as f64 - step_mm * px_per_mm)
                        .clamp(4.0, (ha.h.min(hb.h).saturating_sub(2)).max(4) as f64);
                    let sdy = (2.5 * px_per_mm).round().clamp(8.0, 32.0) as i32;
                    let st = stitch_xpan_pair(&ha, &hb, exp_ov, 0.0, 4, sdy);
                    if st.zncc >= MIN_ZNCC_CONFIDENCE {
                        // Continuous exposed panorama confirms Half A lock; refine against stacked
                        // rebates across ALL optically locked slots (never just k = 0 leader!).
                        let mut best_dc = 14.0;
                        let mut best_sc = -1.0f64;
                        let mut dc = 11.5f64;
                        while dc <= 17.01 {
                            let mut tot = 0.0f64;
                            let mut hits = 0.0f64;
                            for &si in &locked_indices {
                                let s_mm = slots[si].pos_001mm as f64 / 100.0;
                                if let Some(sl) = mean_score(s_mm + dc - half_p, 1.0) {
                                    tot += sl;
                                    hits += 1.0;
                                }
                                if let Some(sr) = mean_score(s_mm + dc + half_p, 1.0) {
                                    tot += sr;
                                    hits += 1.0;
                                }
                            }
                            let avg = if hits > 0.0 { tot / hits } else { 0.0 };
                            let sc = avg * (-0.5 * ((dc - 14.0) / 2.0).powi(2)).exp();
                            if sc > best_sc {
                                best_sc = sc;
                                best_dc = dc;
                            }
                            dc += 0.25;
                        }
                        resolved_delta = Some(if best_sc > 0.30 { best_dc } else { 14.0 });
                    }
                }
            }

            // Secondary phase resolution (no probe, or low-texture probe): check stacked edge rebates
            // and real-coordinate border_score comb restricted to {+14.0, -14.0, 0.0} ± 3.5 mm.
            let delta_center = resolved_delta.unwrap_or_else(|| {
                let mut best_dc = 14.0f64;
                let mut best_s = -1.0f64;
                for &base_dc in &[14.0f64, -14.0, 0.0] {
                    let mut off = -3.5f64;
                    while off <= 3.51 {
                        let dc = base_dc + off;
                        let cand_phi = (lock_phi + dc).rem_euclid(lock_period);
                        let mut tot = 0.0f64;
                        let mut hits = 0.0f64;
                        let mut k = ((min_mm - cand_phi) / lock_period).floor() as i32;
                        loop {
                            let c_mm = cand_phi + k as f64 * lock_period;
                            if c_mm - XPAN_FRAME_WIDTH_MM * 0.5 > max_mm {
                                break;
                            }
                            if c_mm + XPAN_FRAME_WIDTH_MM * 0.5 >= min_mm {
                                if let Some(sl) = mean_score(c_mm - half_p, 1.0) {
                                    tot += sl;
                                    hits += 1.0;
                                }
                                if let Some(sr) = mean_score(c_mm + half_p, 1.0) {
                                    tot += sr;
                                    hits += 1.0;
                                }
                            }
                            k += 1;
                        }
                        let avg = if hits > 0.0 { tot / hits } else { 0.0 };
                        let prior = (-0.5 * (off / 2.2).powi(2)).exp();
                        let s = avg * prior;
                        if s > best_s {
                            best_s = s;
                            best_dc = dc;
                        }
                        off += 0.25;
                    }
                }
                if best_s <= 0.05 { 14.0 } else { best_dc }
            });

            let phi = (lock_phi + delta_center).rem_euclid(lock_period);
            (lock_period, phi, Some((locked_indices, delta_center)))
        } else {
            // No optical lock pairs: periodic comb search across 65.8..=67.4 mm over observed bins.
            let mut best_total = -1.0f64;
            let mut b_period = XPAN_PITCH_MM;
            let mut b_phi = 0.0f64;
            let mut period = 65.8f64;
            while period <= 67.41 {
                let prior = (-0.5 * ((period - XPAN_PITCH_MM) / 0.6).powi(2)).exp();
                let half_p = period * 0.5;
                let mut phi = 0.0f64;
                while phi < period {
                    let mut k = ((min_mm - phi) / period).floor() as i32;
                    let mut total = 0.0f64;
                    loop {
                        let c_mm = phi + k as f64 * period;
                        if c_mm - XPAN_FRAME_WIDTH_MM * 0.5 > max_mm {
                            break;
                        }
                        if c_mm + XPAN_FRAME_WIDTH_MM * 0.5 >= min_mm {
                            let (ef, cnt, _, _) = candidate_stats(c_mm, 28.0);
                            if cnt >= 60 && ef >= 0.30 {
                                let sl = mean_score(c_mm - half_p, 1.0);
                                let sr = mean_score(c_mm + half_p, 1.0);
                                let reb = match (sl, sr) {
                                    (Some(l), Some(r)) => 0.5 * (l + r),
                                    (Some(l), None) => l,
                                    (None, Some(r)) => r,
                                    (None, None) => 0.0,
                                };
                                total += ef * (0.30 + reb);
                            }
                        }
                        k += 1;
                    }
                    let weighted = total * prior;
                    if weighted > best_total {
                        best_total = weighted;
                        b_period = period;
                        b_phi = phi;
                    }
                    phi += 0.4;
                }
                period += 0.1;
            }
            if best_total <= 0.0 {
                return build_detected(nominal_tiling());
            }
            (b_period, b_phi, None)
        };

    // Enumerate candidates along the winning lattice, rejecting leader & blank frames strictly,
    // and snapping each optically locked frame directly to its carrier `FrmPos`.
    let half_p = best_period * 0.5;
    // Allow centers up to ±(XPAN_HALF_OFFSET + 2.50 mm) = ±17.00 mm beyond the first/last carrier
    // anchor so frames optically locked at ±15.0..15.5 mm are never clamped.
    let outer_pad = XPAN_HALF_OFFSET_001MM + 250;
    let strip_lo_001 = anchors.first().copied().unwrap_or(0).saturating_sub(outer_pad);
    let strip_hi_001 = anchors.last().copied().unwrap_or(0).saturating_add(outer_pad);
    let mut centers = Vec::new();
    let mut k = ((min_mm - best_phi) / best_period).floor() as i32;
    loop {
        let comb_c = best_phi + k as f64 * best_period;
        if comb_c - XPAN_FRAME_WIDTH_MM * 0.5 > max_mm {
            break;
        }
        if comb_c + XPAN_FRAME_WIDTH_MM * 0.5 >= min_mm {
            // Leader rejection on negative film.
            if !is_pos && start_idx > 0 && comb_c < first_non_leader_start_mm - 5.0 {
                k += 1;
                continue;
            }
            let (ef, cnt, p75_above, mean_tex) = candidate_stats(comb_c, 29.0);
            let is_blank = ef < 0.30 || (p75_above < 45.0 && mean_tex < 16.0);
            if cnt >= 60 && !is_blank {
                let mut best_c = comb_c;
                let mut snapped = false;
                if let Some((ref locked_indices, dc)) = lock_delta_center {
                    let target_lock_mm = comb_c - dc;
                    let mut best_dist = 3.5f64;
                    for &si in locked_indices {
                        let s_mm = slots[si].pos_001mm as f64 / 100.0;
                        let dist = (s_mm - target_lock_mm).abs();
                        if dist < best_dist {
                            best_dist = dist;
                            best_c = s_mm + dc;
                            snapped = true;
                        }
                    }
                }
                if !snapped {
                    let mut best_s = -1.0f64;
                    let mut d = -2.0f64;
                    while d <= 2.01 {
                        let c = comb_c + d;
                        let sl = mean_score(c - half_p, 0.9);
                        let sr = mean_score(c + half_p, 0.9);
                        let reb = match (sl, sr) {
                            (Some(l), Some(r)) => 0.5 * (l + r),
                            (Some(l), None) => l,
                            (None, Some(r)) => r,
                            (None, None) => 0.0,
                        };
                        let prior = (-0.5 * (d / 1.4).powi(2)).exp();
                        let s = (0.08 + reb) * prior;
                        if s > best_s {
                            best_s = s;
                            best_c = c;
                        }
                        d += 0.2;
                    }
                }
                let c_001 = ((best_c * 100.0).round() as i32).clamp(strip_lo_001, strip_hi_001);
                if centers.last().map_or(true, |&prev: &i32| (c_001 - prev).abs() >= 3000) {
                    centers.push(c_001);
                }
            }
        }
        k += 1;
    }

    if centers.is_empty() {
        return build_detected(nominal_tiling());
    }
    build_detected(centers)
}

/// Detect XPan frame centers (`65.0 mm` exposed frames on `66.50 mm` pitch) from a sequence of
/// uniform-pitch `135F` survey prescans spaced by `survey_pitch_001mm` (`0.01 mm` units).
pub fn detect_xpan_frames_from_strip(
    slots: &[Frame10],
    survey_pitch_001mm: i32,
    is_pos: bool,
    y_px_per_mm: f64,
) -> Vec<DetectedXPanFrame> {
    let pitch = survey_pitch_001mm.max(1);
    let infos: Vec<PrescanSlotInfo> = slots
        .iter()
        .enumerate()
        .map(|(i, img)| PrescanSlotInfo {
            slot_index: (i + 1) as u32,
            frm_pos_pulses: None,
            pos_001mm: i as i32 * pitch,
            pass_count: 0,
            dx_code: 0,
            dens_info: 0,
            mode_170: 1,
            image: img.clone(),
        })
        .collect();
    let mut detected = detect_xpan_frames_from_slots(&infos, None, is_pos, y_px_per_mm);
    let survey_slots = slots.len() as u32;
    for d in &mut detected {
        let ((sa, sha), (sb, shb)) =
            xpan_half_targets(d.center_pos_001mm, 0, survey_slots, pitch);
        d.geom.slot_a = sa;
        d.geom.shift_a_001mm = sha;
        d.geom.slot_b = sb;
        d.geom.shift_b_001mm = shb;
        d.geom.survey_pitch_001mm = pitch;
        d.geom.reused_a = false;
        d.geom.reused_b = false;
        d.geom.prescan_step_001mm = 2 * XPAN_HALF_OFFSET_001MM;
    }
    detected
}

#[inline]
fn luma_10bit(r: u16, g: u16, b: u16) -> f32 {
    0.299 * (r & 0x3ff) as f32 + 0.587 * (g & 0x3ff) as f32 + 0.114 * (b & 0x3ff) as f32
}

fn frame_luma(f: &Frame10) -> Vec<f32> {
    let n = f.w * f.h;
    let mut out = Vec::with_capacity(n);
    for i in 0..n {
        let j = i * 3;
        out.push(luma_10bit(f.rgb[j], f.rgb[j + 1], f.rgb[j + 2]));
    }
    out
}

fn box_downsample(src: &[f32], w: usize, h: usize, factor: usize) -> (Vec<f32>, usize, usize) {
    if factor <= 1 {
        return (src.to_vec(), w, h);
    }
    let dw = (w / factor).max(1);
    let dh = (h / factor).max(1);
    let mut out = vec![0.0f32; dw * dh];
    let inv = 1.0 / (factor * factor) as f32;
    for y in 0..dh {
        let sy0 = y * factor;
        for x in 0..dw {
            let sx0 = x * factor;
            let mut sum = 0.0f32;
            for dy in 0..factor {
                let row = (sy0 + dy) * w + sx0;
                for dx in 0..factor {
                    sum += src[row + dx];
                }
            }
            out[y * dw + x] = sum * inv;
        }
    }
    (out, dw, dh)
}

/// Symmetrically center-crop a stitched XPan frame to exact `aspect_long_over_short` (e.g. `65.0 / 24.0`).
/// Leaves tiny frames (`< 16 px`) or invalid aspect ratios unchanged.
pub fn crop_xpan_to_aspect(f: &Frame10, aspect_long_over_short: f64) -> Frame10 {
    if f.w < 16 || f.h < 16 || !aspect_long_over_short.is_finite() || aspect_long_over_short <= 0.1 {
        return f.clone();
    }
    if f.h >= f.w {
        let target_h = (f.w as f64 * aspect_long_over_short).round() as usize;
        if target_h < f.h {
            let th = target_h.max(1);
            let y0 = (f.h - th) / 2;
            return f.crop(0, y0, f.w, th);
        } else if target_h > f.h {
            let target_w = ((f.h as f64 / aspect_long_over_short).round() as usize).max(1).min(f.w);
            let x0 = (f.w - target_w) / 2;
            return f.crop(x0, 0, target_w, f.h);
        }
    } else {
        let target_w = (f.h as f64 * aspect_long_over_short).round() as usize;
        if target_w < f.w {
            let tw = target_w.max(1);
            let x0 = (f.w - tw) / 2;
            return f.crop(x0, 0, tw, f.h);
        } else if target_w > f.w {
            let target_h = ((f.w as f64 / aspect_long_over_short).round() as usize).max(1).min(f.h);
            let y0 = (f.h - target_h) / 2;
            return f.crop(0, y0, f.w, target_h);
        }
    }
    f.clone()
}

/// Extract `target_h` rows centered at `center_y_px`, clamped cleanly to `0..=f.h - target_h`.
pub fn crop_xpan_centered_y(f: &Frame10, center_y_px: f64, target_h: usize) -> Frame10 {
    if f.w == 0 || f.h == 0 || target_h == 0 || target_h >= f.h {
        return f.clone();
    }
    let y0 = (center_y_px - target_h as f64 * 0.5)
        .round()
        .clamp(0.0, (f.h - target_h) as f64) as usize;
    f.crop(0, y0, f.w, target_h)
}

/// Compute 3×3 Sobel gradients `(gx, gy)` for a single-channel luminance buffer (zero on 1-px border).
fn sobel_gradients(luma: &[f32], w: usize, h: usize) -> (Vec<f32>, Vec<f32>) {
    let mut gx = vec![0.0f32; w * h];
    let mut gy = vec![0.0f32; w * h];
    if w < 3 || h < 3 {
        return (gx, gy);
    }
    for y in 1..(h - 1) {
        let rm = (y - 1) * w;
        let r0 = y * w;
        let rp = (y + 1) * w;
        for x in 1..(w - 1) {
            let tl = luma[rm + x - 1];
            let tc = luma[rm + x];
            let tr = luma[rm + x + 1];
            let ml = luma[r0 + x - 1];
            let mr = luma[r0 + x + 1];
            let bl = luma[rp + x - 1];
            let bc = luma[rp + x];
            let br = luma[rp + x + 1];
            gx[r0 + x] = (tr + 2.0 * mr + br) - (tl + 2.0 * ml + bl);
            gy[r0 + x] = (bl + 2.0 * bc + br) - (tl + 2.0 * tc + tr);
        }
    }
    (gx, gy)
}

/// Evaluate fixed-window 2D Sobel gradient `(gx, gy)` zero-mean NCC between the bottom overlap strip
/// of `a` (`wa × ha_s`) and top overlap strip of `b` (`wb × hb_s`) at shift `(dx, ov_y)`.
///
/// Every `(dx, ov_y)` candidate scores the EXACT same `(win_h, xb_end - xb_start)` template window,
/// preventing variable-height overlap bias and sky/ground 1D intensity dominance. Returns
/// `(combined, ncc_x, ncc_y)` where `combined = 0.55 * ncc_y + 0.45 * ncc_x`.
#[allow(clippy::too_many_arguments)]
fn fixed_window_grad_ncc(
    gxa: &[f32],
    gya: &[f32],
    wa: usize,
    ha_s: usize,
    gxb: &[f32],
    gyb: &[f32],
    wb: usize,
    hb_s: usize,
    dx: i32,
    ov_y: i32,
    win_h: usize,
    edge_margin: usize,
    xb_start: usize,
    xb_end: usize,
    step: usize,
) -> (f64, f64, f64) {
    if win_h < 2 || xb_end <= xb_start + 4 {
        return (-1.0, -1.0, -1.0);
    }
    let ya0_i = ha_s as i32 - edge_margin as i32 - win_h as i32;
    let yb0_i = ov_y - edge_margin as i32 - win_h as i32;
    if ya0_i < 0 || yb0_i < 0 {
        return (-1.0, -1.0, -1.0);
    }
    let ya0 = ya0_i as usize;
    let yb0 = yb0_i as usize;
    if ya0 + win_h > ha_s || yb0 + win_h > hb_s {
        return (-1.0, -1.0, -1.0);
    }
    let stride = step.max(1);
    let mut sxa = 0.0f64;
    let mut sxb = 0.0f64;
    let mut sxxa = 0.0f64;
    let mut sxxb = 0.0f64;
    let mut sxab = 0.0f64;
    let mut sya = 0.0f64;
    let mut syb = 0.0f64;
    let mut syya = 0.0f64;
    let mut syyb = 0.0f64;
    let mut syab = 0.0f64;
    let mut n = 0.0f64;

    let mut dy = 0usize;
    while dy < win_h {
        let ra = (ya0 + dy) * wa;
        let rb = (yb0 + dy) * wb;
        let mut xb = xb_start;
        while xb < xb_end {
            let xa_i = xb as i32 + dx;
            if xa_i < 0 || xa_i >= wa as i32 {
                xb += stride;
                continue;
            }
            let ia = ra + xa_i as usize;
            let ib = rb + xb;
            let xa_g = gxa[ia] as f64;
            let xb_g = gxb[ib] as f64;
            let ya_g = gya[ia] as f64;
            let yb_g = gyb[ib] as f64;
            sxa += xa_g;
            sxb += xb_g;
            sxxa += xa_g * xa_g;
            sxxb += xb_g * xb_g;
            sxab += xa_g * xb_g;
            sya += ya_g;
            syb += yb_g;
            syya += ya_g * ya_g;
            syyb += yb_g * yb_g;
            syab += ya_g * yb_g;
            n += 1.0;
            xb += stride;
        }
        dy += stride;
    }
    if n < 16.0 {
        return (-1.0, -1.0, -1.0);
    }
    let var_xa = (sxxa - sxa * sxa / n).max(0.0);
    let var_xb = (sxxb - sxb * sxb / n).max(0.0);
    let var_ya = (syya - sya * sya / n).max(0.0);
    let var_yb = (syyb - syb * syb / n).max(0.0);
    // Require meaningful vertical gradient energy so pure X-only sky/ocean bands never lock bogus ov_y.
    let min_var_sq = (1.0 * n) * (1.0 * n);
    if var_ya * var_yb < min_var_sq {
        let nx = if var_xa * var_xb >= min_var_sq {
            ((sxab - sxa * sxb / n) / (var_xa * var_xb).sqrt()).clamp(-1.0, 1.0)
        } else {
            -1.0
        };
        return (-1.0, nx, -1.0);
    }
    let ncc_y = ((syab - sya * syb / n) / (var_ya * var_yb).sqrt()).clamp(-1.0, 1.0);
    let combined = if var_xa * var_xb >= min_var_sq {
        let ncc_x = ((sxab - sxa * sxb / n) / (var_xa * var_xb).sqrt()).clamp(-1.0, 1.0);
        return (0.55 * ncc_y + 0.45 * ncc_x, ncc_x, ncc_y);
    } else {
        ncc_y
    };
    (combined, 0.0, ncc_y)
}

/// Extract bottom `strip_h` rows of `luma` (`w × h`).
fn bottom_strip(luma: &[f32], w: usize, h: usize, strip_h: usize) -> Vec<f32> {
    let sh = strip_h.min(h);
    luma[(h - sh) * w..h * w].to_vec()
}

/// Extract top `strip_h` rows of `luma` (`w × h`).
fn top_strip(luma: &[f32], w: usize, h: usize, strip_h: usize) -> Vec<f32> {
    let sh = strip_h.min(h);
    luma[..sh * w].to_vec()
}

/// Compute fixed horizontal column range `[xb_start, xb_end)` guaranteed in-bounds (with 1-px Sobel
/// border inset) for every shift `dx` in `[dx_lo, dx_hi]`.
fn fixed_xb_bounds(wa: usize, wb: usize, dx_lo: i32, dx_hi: i32) -> (usize, usize) {
    let pad_x = (wa.min(wb) / 25).min(8).max(1);
    let left_need = (-dx_lo).max(0) as usize;
    let right_need = dx_hi.max(0) as usize;
    let xb_start = (pad_x + left_need).min(wb.saturating_sub(1));
    let xb_end_b = wb.saturating_sub(pad_x);
    let xb_end_a = wa.saturating_sub(pad_x + right_need);
    let xb_end = xb_end_a.min(xb_end_b);
    (xb_start, xb_end)
}

#[inline]
fn quadratic_subpixel_2d(z: [[f64; 3]; 3]) -> (f64, f64) {
    // Fit z(x, y) = f + g_x*x + g_y*y + 0.5*h_xx*x^2 + h_xy*x*y + 0.5*h_yy*y^2 on [-1..=1]^2
    // indexed as z[dy+1][dx+1]. Removes cross-axis bias on diagonal textures.
    let gx = ((z[0][2] - z[0][0]) + (z[1][2] - z[1][0]) + (z[2][2] - z[2][0])) / 6.0;
    let gy = ((z[2][0] - z[0][0]) + (z[2][1] - z[0][1]) + (z[2][2] - z[0][2])) / 6.0;
    let hxx = ((z[0][0] - 2.0 * z[0][1] + z[0][2])
        + (z[1][0] - 2.0 * z[1][1] + z[1][2])
        + (z[2][0] - 2.0 * z[2][1] + z[2][2]))
        / 3.0;
    let hyy = ((z[0][0] - 2.0 * z[1][0] + z[2][0])
        + (z[0][1] - 2.0 * z[1][1] + z[2][1])
        + (z[0][2] - 2.0 * z[1][2] + z[2][2]))
        / 3.0;
    let hxy = (z[2][2] - z[2][0] - z[0][2] + z[0][0]) / 4.0;
    let det = hxx * hyy - hxy * hxy;
    if hxx < -1e-9 && hyy < -1e-9 && det > 1e-9 {
        let sx = -(hyy * gx - hxy * gy) / det;
        let sy = -(-hxy * gx + hxx * gy) / det;
        if sx.abs() <= 0.65 && sy.abs() <= 0.65 {
            return (sx.clamp(-0.5, 0.5), sy.clamp(-0.5, 0.5));
        }
    }
    let sx = if hxx < -1e-9 { (-gx / hxx).clamp(-0.5, 0.5) } else { 0.0 };
    let sy = if hyy < -1e-9 { (-gy / hyy).clamp(-0.5, 0.5) } else { 0.0 };
    (sx, sy)
}

#[inline]
fn sample_bilinear_u16(buf: &[u16], w: usize, h: usize, stride_ch: usize, ch: usize, fx: f64, fy: f64) -> f64 {
    let fx = fx.clamp(0.0, (w.saturating_sub(1)) as f64);
    let fy = fy.clamp(0.0, (h.saturating_sub(1)) as f64);
    let x0 = fx.floor() as usize;
    let y0 = fy.floor() as usize;
    let x1 = (x0 + 1).min(w - 1);
    let y1 = (y0 + 1).min(h - 1);
    let tx = fx - x0 as f64;
    let ty = fy - y0 as f64;
    let v00 = (buf[(y0 * w + x0) * stride_ch + ch] & 0x3ff) as f64;
    let v10 = (buf[(y0 * w + x1) * stride_ch + ch] & 0x3ff) as f64;
    let v01 = (buf[(y1 * w + x0) * stride_ch + ch] & 0x3ff) as f64;
    let v11 = (buf[(y1 * w + x1) * stride_ch + ch] & 0x3ff) as f64;
    let top = v00 + (v10 - v00) * tx;
    let bot = v01 + (v11 - v01) * tx;
    top + (bot - top) * ty
}

/// Stitch an overlapping XPan `135F` pair (`half_a` at lower strip position `pos_A`, `half_b`
/// at higher strip position `pos_B = pos_A + ~29.0 mm`) into a single continuous panorama.
///
/// Pipeline:
/// 1. Multi-scale fixed-window 2D Sobel gradient `(gx, gy)` NCC (coarse -> optional stride-2 ->
///    full-res `±4 px` search) + 1D parabolic sub-pixel peak refinement on both axes.
/// 2. Rejects low-confidence matches (`combined < 0.34` or `ncc_y < 0.24`) and edge-pinned peaks
///    on either axis, falling back to `(prior_dx_px, expected_overlap_y_px)` with zero bias.
/// 3. Computes trimmed-mean per-channel additive bias across the central interior of the overlap
///    (clamped to `±20.0` 10-bit codes) and subtracts it from Half B.
/// 4. Crops lateral overhang so the stitched panorama is cleanly rectangular, resamples Half B
///    bilinearly onto Half A's grid for exact sub-pixel alignment, and blends the overlap with a
///    narrow raised-cosine feather centered in the overlap (`hw = (ov_y * 0.08).clamp(4.0, 40.0)`).
pub fn stitch_xpan_pair(
    half_a: &Frame10,
    half_b: &Frame10,
    expected_overlap_y_px: f64,
    prior_dx_px: f64,
    search_dx_px: i32,
    search_dy_px: i32,
) -> StitchResult {
    let (wa, ha) = (half_a.w, half_a.h);
    let (wb, hb) = (half_b.w, half_b.h);
    let max_ov = (ha.min(hb).saturating_sub(2)) as f64;
    let fallback_ov = expected_overlap_y_px.clamp(4.0, max_ov.max(4.0));

    if wa < 16 || wb < 16 || ha < 16 || hb < 16 {
        return StitchResult {
            frame: half_a.clone(),
            dx_px: prior_dx_px,
            overlap_y_px: fallback_ov,
            zncc: 0.0,
            bias_rgb: [0.0; 3],
            used_fallback: true,
        };
    }

    let la = frame_luma(half_a);
    let lb = frame_luma(half_b);
    let ov_min_full = (fallback_ov.round() as i32 - search_dy_px.max(0)).max(4);
    let ov_max_full = (fallback_ov.round() as i32 + search_dy_px.max(0))
        .min(ha.min(hb) as i32 - 2)
        .max(ov_min_full);
    let max_strip_h = ((ov_max_full + 8).max(16) as usize).min(ha).min(hb);
    let strip_a = bottom_strip(&la, wa, ha, max_strip_h);
    let strip_b = top_strip(&lb, wb, hb, max_strip_h);

    let s = ((wa.min(wb) / 240).max(1))
        .min(((ov_min_full / 8).max(1)) as usize)
        .min(8);
    let mut best_dx_full = prior_dx_px.round() as i32;
    let mut best_ov_full = fallback_ov.round() as i32;
    let mut best_score = -1.0f64;
    let mut best_ncc_y = -1.0f64;

    if s > 1 {
        let (ca, cwa, cha) = box_downsample(&strip_a, wa, max_strip_h, s);
        let (cb, cwb, chb) = box_downsample(&strip_b, wb, max_strip_h, s);
        let (cgxa, cgya) = sobel_gradients(&ca, cwa, cha);
        let (cgxb, cgyb) = sobel_gradients(&cb, cwb, chb);
        let cdx0 = (prior_dx_px / s as f64).round() as i32;
        let cov0 = (fallback_ov / s as f64).round() as i32;
        let sdx = ((search_dx_px.max(0) as f64) / s as f64).ceil() as i32;
        let sdy = ((search_dy_px.max(0) as f64) / s as f64).ceil() as i32;
        let c_ov_min = (cov0 - sdy).max(4);
        let c_ov_max = (cov0 + sdy).min(cha.min(chb) as i32 - 2).max(c_ov_min);
        let c_edge = ((c_ov_min as usize) / 8).clamp(1, 4).min((c_ov_min as usize) / 4);
        let c_win_h = ((c_ov_min - 2 * c_edge as i32).max(2) as usize)
            .min((c_ov_min as usize).saturating_sub(c_edge).max(1));
        let max_dx = (cwa as i32 / 4).max(sdx + 1);
        let dx_min = (cdx0 - sdx).max(-max_dx);
        let dx_max = (cdx0 + sdx).min(max_dx);
        let (cxb0, cxb1) = fixed_xb_bounds(cwa, cwb, dx_min, dx_max);
        let mut cdx_best = cdx0;
        let mut cov_best = cov0.clamp(c_ov_min, c_ov_max);
        let mut cz_best = -1.0f64;
        for ov in c_ov_min..=c_ov_max {
            for dx in dx_min..=dx_max {
                let (sc, _, _) = fixed_window_grad_ncc(
                    &cgxa, &cgya, cwa, cha, &cgxb, &cgyb, cwb, chb, dx, ov, c_win_h, c_edge,
                    cxb0, cxb1, 1,
                );
                if sc > cz_best {
                    cz_best = sc;
                    cdx_best = dx;
                    cov_best = ov;
                }
            }
        }
        best_dx_full = cdx_best * s as i32;
        best_ov_full = cov_best * s as i32;

        // Intermediate stride-2 refinement when downsampling heavily (e.g. Mode 1/2).
        if s > 2 && ov_min_full >= 32 {
            let (ma, mwa, mha) = box_downsample(&strip_a, wa, max_strip_h, 2);
            let (mb, mwb, mhb) = box_downsample(&strip_b, wb, max_strip_h, 2);
            let (mgxa, mgya) = sobel_gradients(&ma, mwa, mha);
            let (mgxb, mgyb) = sobel_gradients(&mb, mwb, mhb);
            let rad = (s as i32) / 2 + 3;
            let mdx0 = best_dx_full / 2;
            let mov0 = best_ov_full / 2;
            let m_ov_min = (mov0 - rad).max(ov_min_full / 2).max(4);
            let m_ov_max = (mov0 + rad).min(mha.min(mhb) as i32 - 2).max(m_ov_min);
            let m_edge = ((m_ov_min as usize) / 8).clamp(1, 6).min((m_ov_min as usize) / 4);
            let m_win_h = ((m_ov_min - 2 * m_edge as i32).max(4) as usize)
                .min((m_ov_min as usize).saturating_sub(m_edge).max(1));
            let m_dx_lo = mdx0 - rad;
            let m_dx_hi = mdx0 + rad;
            let (mxb0, mxb1) = fixed_xb_bounds(mwa, mwb, m_dx_lo, m_dx_hi);
            let mut mdx_best = mdx0;
            let mut mov_best = mov0.clamp(m_ov_min, m_ov_max);
            let mut mz_best = -1.0f64;
            for ov in m_ov_min..=m_ov_max {
                for dx in m_dx_lo..=m_dx_hi {
                    let (sc, _, _) = fixed_window_grad_ncc(
                        &mgxa, &mgya, mwa, mha, &mgxb, &mgyb, mwb, mhb, dx, ov, m_win_h, m_edge,
                        mxb0, mxb1, 2,
                    );
                    if sc > mz_best {
                        mz_best = sc;
                        mdx_best = dx;
                        mov_best = ov;
                    }
                }
            }
            best_dx_full = mdx_best * 2;
            best_ov_full = mov_best * 2;
        }
    }

    // Full-resolution fixed-window Sobel gradient NCC refinement.
    let (gxa, gya) = sobel_gradients(&strip_a, wa, max_strip_h);
    let (gxb, gyb) = sobel_gradients(&strip_b, wb, max_strip_h);
    let (dx_lo, dx_hi, ov_lo, ov_hi) = if s > 1 {
        (
            best_dx_full - 4,
            best_dx_full + 4,
            (best_ov_full - 4).max(ov_min_full).max(4),
            (best_ov_full + 4).min(ov_max_full).min(max_strip_h as i32 - 2),
        )
    } else {
        let sdx = search_dx_px.max(0);
        let dx0 = prior_dx_px.round() as i32;
        (dx0 - sdx, dx0 + sdx, ov_min_full, ov_max_full)
    };
    let ov_hi = ov_hi.max(ov_lo);
    let edge_margin = ((ov_lo as usize) / 8).clamp(1, 12).min((ov_lo as usize) / 4);
    let win_h = ((ov_lo - 2 * edge_margin as i32).max(4) as usize)
        .min((ov_lo as usize).saturating_sub(edge_margin).max(1));
    let (xb0, xb1) = fixed_xb_bounds(wa, wb, dx_lo - 1, dx_hi + 1);
    let full_step = if wa.min(wb) >= 1200 { 2 } else { 1 };
    let mut final_dx_i = best_dx_full.clamp(dx_lo, dx_hi);
    let mut final_ov_i = best_ov_full.clamp(ov_lo, ov_hi);
    for ov in ov_lo..=ov_hi {
        for dx in dx_lo..=dx_hi {
            let (sc, _, ny) = fixed_window_grad_ncc(
                &gxa, &gya, wa, max_strip_h, &gxb, &gyb, wb, max_strip_h, dx, ov, win_h,
                edge_margin, xb0, xb1, full_step,
            );
            if sc > best_score {
                best_score = sc;
                best_ncc_y = ny;
                final_dx_i = dx;
                final_ov_i = ov;
            }
        }
    }

    let edge_pinned_x = search_dx_px >= 4
        && (final_dx_i - prior_dx_px.round() as i32).abs() >= search_dx_px
        && best_score < 0.65;
    let edge_pinned_y = search_dy_px >= 6
        && (final_ov_i - fallback_ov.round() as i32).abs() >= search_dy_px
        && best_score < 0.65;
    let (dx_px, overlap_y_px, used_fallback) =
        if best_score < MIN_ZNCC_CONFIDENCE
            || best_ncc_y < MIN_NCC_Y_CONFIDENCE
            || edge_pinned_x
            || edge_pinned_y
        {
            (prior_dx_px, fallback_ov, true)
        } else {
            let mut zgrid = [[0.0f64; 3]; 3];
            for (yi, dy) in (-1..=1i32).enumerate() {
                for (xi, dx) in (-1..=1i32).enumerate() {
                    zgrid[yi][xi] = fixed_window_grad_ncc(
                        &gxa, &gya, wa, max_strip_h, &gxb, &gyb, wb, max_strip_h,
                        final_dx_i + dx, final_ov_i + dy, win_h, edge_margin, xb0, xb1, 1,
                    )
                    .0;
                }
            }
            let (sub_x, sub_y) = quadratic_subpixel_2d(zgrid);
            let ov_ref = (final_ov_i as f64 + sub_y).clamp(4.0, max_ov.max(4.0));
            (final_dx_i as f64 + sub_x, ov_ref, false)
        };

    let dy_step = ha as f64 - overlap_y_px;

    // Rectangular X crop keeping only columns covered by both Half A and Half B.
    let x_lo = 0.0f64.max(dx_px).ceil() as isize;
    let x_hi = (wa as f64).min(wb as f64 + dx_px).floor() as isize;
    let (x_lo, out_w) = if x_hi > x_lo + 4 {
        (x_lo as usize, (x_hi - x_lo) as usize)
    } else {
        (0usize, wa.min(wb))
    };
    let out_h = (dy_step + hb as f64).round().max(ha as f64) as usize;

    // Photometric leveling: trimmed-mean per-channel additive bias across central interior of overlap.
    let mut bias_rgb = [0.0f64; 3];
    if !used_fallback && best_score >= 0.45 && overlap_y_px >= 4.0 && out_w >= 8 {
        let ov_y0 = dy_step.ceil().max(0.0) as usize;
        let ov_y1 = (ha as f64).floor().min(out_h as f64) as usize;
        let bias_margin = (overlap_y_px * 0.12).round().clamp(2.0, 24.0) as usize;
        let by0 = ov_y0 + bias_margin;
        let by1 = ov_y1.saturating_sub(bias_margin);
        let margin_x = (out_w * 20 / 100).min(out_w / 3);
        let sx0 = x_lo + margin_x;
        let sx1 = (x_lo + out_w).saturating_sub(margin_x);
        if by1 > by0 && sx1 > sx0 {
            let y_stride = ((by1 - by0) / 48).max(1);
            let x_stride = ((sx1 - sx0) / 64).max(1);
            let mut diffs: [Vec<f64>; 3] = [Vec::new(), Vec::new(), Vec::new()];
            let mut y = by0;
            while y < by1 {
                let fy_b = y as f64 - dy_step;
                if fy_b >= 0.0 && fy_b <= (hb - 1) as f64 {
                    let mut x = sx0;
                    while x < sx1 {
                        let fx_b = x as f64 - dx_px;
                        if fx_b >= 0.0 && fx_b <= (wb - 1) as f64 {
                            let ia = (y * wa + x) * 3;
                            for c in 0..3 {
                                let va = (half_a.rgb[ia + c] & 0x3ff) as f64;
                                let vb = sample_bilinear_u16(&half_b.rgb, wb, hb, 3, c, fx_b, fy_b);
                                diffs[c].push(vb - va);
                            }
                        }
                        x += x_stride;
                    }
                }
                y += y_stride;
            }
            for c in 0..3 {
                if diffs[c].len() >= 10 {
                    diffs[c].sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
                    let n = diffs[c].len();
                    let trim = n * 15 / 100;
                    let slice = &diffs[c][trim..(n - trim).max(trim + 1)];
                    let mean = slice.iter().sum::<f64>() / slice.len() as f64;
                    bias_rgb[c] = mean.clamp(-MAX_BIAS_10BIT, MAX_BIAS_10BIT);
                }
            }
        }
    }

    // Narrow raised-cosine feather centered in the overlap band (avoids wide ghosting).
    let y_mid = dy_step + overlap_y_px * 0.5;
    let feather_hw = (overlap_y_px * 0.08).clamp(4.0, 40.0);
    let blend_y0 = y_mid - feather_hw;
    let blend_y1 = y_mid + feather_hw;
    let blend_span = (blend_y1 - blend_y0).max(1.0);

    let has_ir = half_a.ir.is_some() && half_b.ir.is_some();
    let mut rgb = vec![0u16; out_w * out_h * 3];
    let mut ir = if has_ir { Some(vec![0u16; out_w * out_h]) } else { None };
    let ir_a = half_a.ir.as_deref();
    let ir_b = half_b.ir.as_deref();

    for y in 0..out_h {
        let fy = y as f64;
        let fy_b = fy - dy_step;
        let in_a = y < ha;
        let in_b = fy_b >= 0.0 && fy_b <= (hb - 1) as f64;
        let alpha_b = if !in_a {
            1.0
        } else if !in_b || fy <= blend_y0 {
            0.0
        } else if fy >= blend_y1 {
            1.0
        } else {
            let t = (fy - blend_y0) / blend_span;
            0.5 * (1.0 - (std::f64::consts::PI * t).cos())
        };
        let alpha_a = 1.0 - alpha_b;
        let dst_row = y * out_w;

        if alpha_b <= 0.0 {
            let src_y = y.min(ha - 1);
            let src_start = (src_y * wa + x_lo) * 3;
            let dst_start = dst_row * 3;
            rgb[dst_start..dst_start + out_w * 3]
                .copy_from_slice(&half_a.rgb[src_start..src_start + out_w * 3]);
            if let (Some(ia), Some(io)) = (ir_a, ir.as_mut()) {
                let s0 = src_y * wa + x_lo;
                io[dst_row..dst_row + out_w].copy_from_slice(&ia[s0..s0 + out_w]);
            }
        } else {
            for ox in 0..out_w {
                let xa = x_lo + ox;
                let fx_b = xa as f64 - dx_px;
                let dst_i = (dst_row + ox) * 3;
                if alpha_b >= 1.0 {
                    for c in 0..3 {
                        let vb = sample_bilinear_u16(&half_b.rgb, wb, hb, 3, c, fx_b, fy_b) - bias_rgb[c];
                        rgb[dst_i + c] = vb.round().clamp(0.0, 1023.0) as u16;
                    }
                    if let (Some(ib), Some(io)) = (ir_b, ir.as_mut()) {
                        let vb = sample_bilinear_u16(ib, wb, hb, 1, 0, fx_b, fy_b);
                        io[dst_row + ox] = vb.round().clamp(0.0, 1023.0) as u16;
                    }
                } else {
                    let ia_idx = (y * wa + xa) * 3;
                    for c in 0..3 {
                        let va = (half_a.rgb[ia_idx + c] & 0x3ff) as f64;
                        let vb = sample_bilinear_u16(&half_b.rgb, wb, hb, 3, c, fx_b, fy_b) - bias_rgb[c];
                        rgb[dst_i + c] = (va * alpha_a + vb * alpha_b).round().clamp(0.0, 1023.0) as u16;
                    }
                    if let (Some(ia), Some(ib), Some(io)) = (ir_a, ir_b, ir.as_mut()) {
                        let va = (ia[y * wa + xa] & 0x3ff) as f64;
                        let vb = sample_bilinear_u16(ib, wb, hb, 1, 0, fx_b, fy_b);
                        io[dst_row + ox] = (va * alpha_a + vb * alpha_b).round().clamp(0.0, 1023.0) as u16;
                    }
                }
            }
        }
    }

    StitchResult {
        frame: Frame10 { w: out_w, h: out_h, rgb, ir },
        dx_px,
        overlap_y_px,
        zncc: best_score.max(0.0),
        bias_rgb,
        used_fallback,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn textured_scene_px(x: f64, y: f64, ch: usize) -> f64 {
        let f1 = (x * 0.083 + y * 0.057 + ch as f64 * 1.1).sin();
        let f2 = (x * 0.19 - y * 0.13 + ch as f64 * 0.7).cos();
        let f3 = ((x * 0.031).sin() * (y * 0.043).cos()) * 1.4;
        let f4 = ((x - 110.0) * 0.025).sin() + ((y - 300.0) * 0.019).cos();
        (480.0 + 130.0 * f1 + 85.0 * f2 + 95.0 * f3 + 60.0 * f4).clamp(40.0, 960.0)
    }

    fn build_xpan_survey_strip(n_frames: usize, is_pos: bool, leader_mm: f64, dark: bool) -> (Vec<Frame10>, Vec<f64>) {
        let px_per_mm = 9.602_137;
        let pitch_mm = 36.0;
        let slot_h = 384usize;
        let slot_w = 241usize;
        let frame_centers: Vec<f64> = (0..n_frames)
            .map(|i| leader_mm + XPAN_FRAME_WIDTH_MM * 0.5 + i as f64 * XPAN_PITCH_MM)
            .collect();
        let strip_end_mm = leader_mm + n_frames as f64 * XPAN_PITCH_MM + 20.0;
        let n_slots = ((strip_end_mm / pitch_mm).ceil() as usize).max(2);

        let mut slots = Vec::with_capacity(n_slots);
        for k in 0..n_slots {
            let slot_c = k as f64 * pitch_mm;
            let mut rgb = Vec::with_capacity(slot_w * slot_h * 3);
            for y in 0..slot_h {
                let pos_mm = slot_c + (y as f64 - (slot_h as f64 - 1.0) * 0.5) / px_per_mm;
                let in_frame = frame_centers
                    .iter()
                    .find(|&&fc| (pos_mm - fc).abs() <= XPAN_FRAME_WIDTH_MM * 0.5);
                for x in 0..slot_w {
                    let v = if dark {
                        [120u16, 120, 120]
                    } else if let Some(&fc) = in_frame {
                        let lx = x as f64;
                        let ly = (pos_mm - (fc - XPAN_FRAME_WIDTH_MM * 0.5)) * 4.0;
                        let base = if is_pos { 320.0 } else { 520.0 };
                        let mod_v = (lx * 0.09 + ly * 0.07).sin() * 90.0 + (ly * 0.04).cos() * 70.0;
                        let c = (base + mod_v).clamp(180.0, 740.0) as u16;
                        [c, c.saturating_add(10), c.saturating_sub(8)]
                    } else if is_pos {
                        [900u16, 900, 900]
                    } else {
                        [115u16, 115, 115]
                    };
                    rgb.extend_from_slice(&v);
                }
            }
            slots.push(Frame10 { w: slot_w, h: slot_h, rgb, ir: None });
        }
        (slots, frame_centers)
    }

    #[test]
    fn slot_mapping_and_distinct_half_targets() {
        assert_eq!(strip_pos_to_slot_and_shift(0, 6, 3600), (1, 0));
        assert_eq!(strip_pos_to_slot_and_shift(3600, 6, 3600), (2, 0));
        assert_eq!(strip_pos_to_slot_and_shift(3500, 6, 3600), (2, -100));
        assert_eq!(strip_pos_to_slot_and_shift(-1500, 6, 3600), (1, -1500));
        assert_eq!(strip_pos_to_slot_and_shift(25_000, 6, 3600), (6, 7000));

        // Near start/end/middle, slot_a < slot_b is always preserved when survey_slots >= 2.
        for center in [-500, 0, 1500, 3600, 6650, 10_000, 18_000, 22_000] {
            let ((sa, sha), (sb, shb)) = xpan_half_targets(center, 0, 6, 3600);
            assert!(sa < sb, "center={center}: expected sa < sb, got ({sa}, {sb})");
            assert_eq!((sa as i32 - 1) * 3600 + sha, center - XPAN_HALF_OFFSET_001MM);
            assert_eq!((sb as i32 - 1) * 3600 + shb, center + XPAN_HALF_OFFSET_001MM);
        }
    }

    #[test]
    fn detect_xpan_frames_negative_slide_and_dark_fallback() {
        // 3-frame negative strip
        let (slots, truth) = build_xpan_survey_strip(3, false, 10.0, false);
        let det = detect_xpan_frames_from_strip(&slots, 3600, false, 9.602_137);
        assert_eq!(det.len(), 3, "expected 3 neg frames, got {:?}", det);
        for (d, &t_mm) in det.iter().zip(truth.iter()) {
            let err_mm = (d.center_pos_001mm as f64 / 100.0 - t_mm).abs();
            assert!(err_mm < 2.2, "frame {} err={err_mm:.2}mm", d.index);
            assert!(d.geom.slot_a < d.geom.slot_b);
        }

        // 12-frame negative strip
        let (slots12, truth12) = build_xpan_survey_strip(12, false, 8.0, false);
        let det12 = detect_xpan_frames_from_strip(&slots12, 3600, false, 9.602_137);
        assert_eq!(det12.len(), 12, "expected 12 neg frames, got {}", det12.len());
        for (d, &t_mm) in det12.iter().zip(truth12.iter()) {
            let err_mm = (d.center_pos_001mm as f64 / 100.0 - t_mm).abs();
            assert!(err_mm < 2.5, "12-frame neg frame {} err={err_mm:.2}mm", d.index);
        }

        // 3-frame positive/slide strip
        let (sslots, struth) = build_xpan_survey_strip(3, true, 10.0, false);
        let sdet = detect_xpan_frames_from_strip(&sslots, 3600, true, 9.602_137);
        assert_eq!(sdet.len(), 3, "expected 3 slide frames, got {:?}", sdet);
        for (d, &t_mm) in sdet.iter().zip(struth.iter()) {
            let err_mm = (d.center_pos_001mm as f64 / 100.0 - t_mm).abs();
            assert!(err_mm < 2.5, "slide frame {} err={err_mm:.2}mm", d.index);
        }

        // Uniform dark strip falls back to nominal tiling without crashing
        let (dslots, _) = build_xpan_survey_strip(2, false, 0.0, true);
        let ddet = detect_xpan_frames_from_strip(&dslots, 3600, false, 9.602_137);
        assert!(!ddet.is_empty());
        assert!(ddet.iter().all(|d| d.geom.slot_a < d.geom.slot_b));
    }

    #[test]
    fn stitch_xpan_pair_prescan_and_hires_subpixel_bias_and_ir() {
        let cases = [
            (218usize, 342usize, 2.3f64, 52.4f64, 54.0f64, 8, 12),
            (1000usize, 1400usize, 2.3f64, 52.4f64, 52.0f64, 16, 20),
        ];
        let bias = [10.0f64, -6.0, 4.0];

        for (w, h, true_dx, true_ov, expected_ov, sdx, sdy) in cases {
            let dy_step = h as f64 - true_ov;
            let mut rgb_a = Vec::with_capacity(w * h * 3);
            let mut ir_a = Vec::with_capacity(w * h);
            for y in 0..h {
                for x in 0..w {
                    for c in 0..3 {
                        rgb_a.push(textured_scene_px(x as f64, y as f64, c).round() as u16);
                    }
                    ir_a.push(180);
                }
            }
            let mut rgb_b = Vec::with_capacity(w * h * 3);
            let mut ir_b = Vec::with_capacity(w * h);
            for y in 0..h {
                for x in 0..w {
                    for c in 0..3 {
                        let v = textured_scene_px(x as f64 + true_dx, y as f64 + dy_step, c) + bias[c];
                        rgb_b.push(v.round().clamp(0.0, 1023.0) as u16);
                    }
                    ir_b.push(180);
                }
            }
            let ha = Frame10 { w, h, rgb: rgb_a, ir: Some(ir_a) };
            let hb = Frame10 { w, h, rgb: rgb_b, ir: Some(ir_b) };
            let res = stitch_xpan_pair(&ha, &hb, expected_ov, 0.0, sdx, sdy);

            assert!(!res.used_fallback, "{w}x{h}: unexpected fallback (zncc={})", res.zncc);
            assert!(res.zncc > 0.90, "{w}x{h}: zncc={} <= 0.90", res.zncc);
            assert!((res.dx_px - true_dx).abs() < 0.35, "{w}x{h}: dx={} vs {true_dx}", res.dx_px);
            assert!(
                (res.overlap_y_px - true_ov).abs() < 0.35,
                "{w}x{h}: ov={} vs {true_ov}",
                res.overlap_y_px
            );
            for c in 0..3 {
                assert!(
                    (res.bias_rgb[c] - bias[c]).abs() < 1.5,
                    "{w}x{h} ch{c}: bias={} vs {}",
                    res.bias_rgb[c],
                    bias[c]
                );
            }
            assert!(res.frame.ir.is_some());
            assert_eq!(res.frame.ir.as_ref().unwrap().len(), res.frame.w * res.frame.h);

            // Check seam continuity across the midpoint of the blend band.
            let y_seam = (dy_step + true_ov * 0.5).round() as usize;
            let mut sum_diff = 0.0f64;
            let mut n = 0.0f64;
            for x in 10..res.frame.w.saturating_sub(10) {
                let i0 = ((y_seam - 1) * res.frame.w + x) * 3;
                let i1 = (y_seam * res.frame.w + x) * 3;
                for c in 0..3 {
                    let actual_step = (res.frame.rgb[i1 + c] as f64 - res.frame.rgb[i0 + c] as f64).abs();
                    let expected_step = (textured_scene_px(x as f64 + true_dx.ceil(), y_seam as f64, c)
                        - textured_scene_px(x as f64 + true_dx.ceil(), (y_seam - 1) as f64, c))
                    .abs();
                    sum_diff += (actual_step - expected_step).abs();
                    n += 1.0;
                }
            }
            let mean_err = sum_diff / n;
            assert!(mean_err < 2.5, "{w}x{h}: seam continuity error {mean_err:.2} >= 2.5");
        }
    }

    fn render_xpan_view(
        pos_mm: f64,
        frame_centers_mm: &[f64],
        is_pos: bool,
        px_per_mm: f64,
        leader_end_mm: f64,
    ) -> Frame10 {
        let w = 241usize;
        let h = 384usize;
        let y_mid = (h as f64 - 1.0) * 0.5;
        let mut rgb = Vec::with_capacity(w * h * 3);
        for y in 0..h {
            let ym = pos_mm + (y as f64 - y_mid) / px_per_mm;
            let hit = frame_centers_mm
                .iter()
                .enumerate()
                .find(|(_, &fc)| (ym - fc).abs() <= XPAN_FRAME_WIDTH_MM * 0.5);
            for x in 0..w {
                let v = if !is_pos && ym < leader_end_mm {
                    [820u16, 825, 815] // fogged leader
                } else if let Some((fi, &fc)) = hit {
                    let ly = (ym - (fc - XPAN_FRAME_WIDTH_MM * 0.5)) * 4.0;
                    let lx = x as f64;
                    let base = if is_pos { 330.0 } else { 520.0 };
                    let ph = fi as f64 * 1.4;
                    let m = (lx * 0.08 + ly * 0.06 + ph).sin() * 95.0
                        + (lx * 0.14 - ly * 0.09 + ph).cos() * 65.0;
                    let c = (base + m).clamp(175.0, 760.0) as u16;
                    [c, c.saturating_add(12), c.saturating_sub(8)]
                } else if is_pos {
                    [910u16, 910, 910]
                } else {
                    [115u16, 115, 115]
                };
                rgb.extend_from_slice(&v);
            }
        }
        Frame10 { w, h, rgb, ir: None }
    }

    #[test]
    fn optical_lock_phase_probe_resolves_half_a_half_b_and_center() {
        let px_per_mm = 9.602_137;
        let frame_centers: Vec<f64> = (0..5)
            .map(|i| 40.0 + XPAN_FRAME_WIDTH_MM * 0.5 + i as f64 * XPAN_PITCH_MM)
            .collect();
        // (stop_offset_from_center_mm, expect_reused_a, expect_reused_b, max_err_mm)
        let cases = [
            (-15.0f64, true, false, 1.2),  // CYA25 locked on Half A (-15.0 mm)
            (-13.8f64, true, false, 0.6),  // Roll 0033 real optical Half A offset (-13.8 mm)
            (15.0f64, false, true, 1.2),   // CYA25 locked on Half B (+15.0 mm)
            (0.0f64, false, false, 1.2),   // CYA25 locked on Center (0.0 mm)
        ];
        for (stop_off, exp_ra, exp_rb, max_err) in cases {
            let mut slots: Vec<PrescanSlotInfo> = frame_centers
                .iter()
                .enumerate()
                .map(|(i, &fc)| {
                    let pos_mm = fc + stop_off;
                    let p0 = frame_centers[0] + stop_off;
                    let frm_pos = (2000.0 + (pos_mm - p0) / CARRIER_MM_PER_PULSE).round() as u16;
                    PrescanSlotInfo {
                        slot_index: (i + 1) as u32,
                        frm_pos_pulses: Some(frm_pos),
                        pos_001mm: 0,
                        pass_count: if i == 0 { 0 } else { 1 },
                        dx_code: 0x8020 + i as u16,
                        dens_info: 0,
                        mode_170: 1,
                        image: render_xpan_view(pos_mm, &frame_centers, false, px_per_mm, 0.0),
                    }
                })
                .collect();
            compute_slot_positions_001mm(&mut slots, 3810);
            let probe = find_xpan_optical_phase_probe(&slots, false, px_per_mm)
                .expect("expected optical phase probe");
            let probe_abs_mm = (frame_centers[0] + stop_off) + probe.probe_pos_001mm as f64 / 100.0;
            let probe_img = render_xpan_view(probe_abs_mm, &frame_centers, false, px_per_mm, 0.0);
            let det = detect_xpan_frames_from_slots(&slots, Some((&probe, &probe_img)), false, px_per_mm);
            assert_eq!(det.len(), 5, "stop_off={stop_off}: expected 5 frames, got {}", det.len());
            let origin_mm = frame_centers[0] + stop_off;
            for (d, &fc) in det.iter().zip(frame_centers.iter()) {
                let det_abs = origin_mm + d.center_pos_001mm as f64 / 100.0;
                let err = (det_abs - fc).abs();
                assert!(err < max_err, "stop_off={stop_off} frame {} err={err:.2}mm >= {max_err}", d.index);
                assert_eq!(d.geom.reused_a, exp_ra, "stop_off={stop_off} reused_a mismatch");
                assert_eq!(d.geom.reused_b, exp_rb, "stop_off={stop_off} reused_b mismatch");
            }
        }
    }

    #[test]
    fn roll_0033_exact_geometry_rejects_leader_and_blanks() {
        let px_per_mm = 9.602_137;
        // Real Roll 0033 pulse positions from sp500-debug-20261227-083424Z.log
        let pulses: &[(u16, u16, u32, u32)] = &[
            (1886, 0x0000, 0, 3), (2339, 0x0000, 0, 3), (2684, 0x0000, 0, 3), // 3 fogged leader slots
            (2990, 0x801a, 0, 0), (3338, 0x8020, 0, 0), (3584, 0x8024, 0, 0), // early blank/FixPls
            (3930, 0x802a, 0, 2), (4276, 0x8030, 0, 2), (4792, 0x8039, 0, 0),
            (5394, 0x8044, 1, 0), (5999, 0x804e, 1, 0), (6602, 0x8058, 1, 0), // 13 optical-locked XPan frames
            (7204, 0x8062, 1, 0), (7808, 0x806d, 1, 0), (8412, 0x8078, 1, 0),
            (9018, 0x8083, 1, 0), (9621, 0x808c, 1, 0), (10224, 0x8097, 1, 0),
            (10824, 0x80a1, 1, 0), (11430, 0x80ad, 1, 0), (12032, 0x80b6, 1, 0),
            (12640, 0x80c1, 1, 0),
            (13060, 0x80c8, 0, 0), (13316, 0x80cd, 0, 0), (13727, 0x80d4, 0, 0), // 3+ blank unexposed gap
            (14073, 0x80da, 0, 0), (14420, 0x80e0, 0, 0),
            (15058, 0x80ec, 1, 0), // 1 exposed XPan frame after blank gap
        ];
        let p0 = pulses[0].0 as i64;
        let pulse_to_mm = |p: u16| (p as i64 - p0) as f64 * CARRIER_MM_PER_PULSE;
        // Exposed XPan centers sit at locked Half A + 15.0 mm (F09..F22 = 14 frames, plus F28 = 1 frame).
        let exposed_lock_indices = [8usize, 9, 10, 11, 12, 13, 14, 15, 16, 17, 18, 19, 20, 21, 27];
        let frame_centers: Vec<f64> = exposed_lock_indices
            .iter()
            .map(|&i| pulse_to_mm(pulses[i].0) + 15.0)
            .collect();
        let leader_end_mm = pulse_to_mm(pulses[2].0) + 15.0;

        let mut slots: Vec<PrescanSlotInfo> = pulses
            .iter()
            .enumerate()
            .map(|(i, &(fp, dx, pas, dens))| {
                let pm = pulse_to_mm(fp);
                PrescanSlotInfo {
                    slot_index: (i + 1) as u32,
                    frm_pos_pulses: Some(fp),
                    pos_001mm: 0,
                    pass_count: pas,
                    dx_code: dx,
                    dens_info: dens,
                    mode_170: if i < 3 { 3 } else { 1 },
                    image: render_xpan_view(pm, &frame_centers, false, px_per_mm, leader_end_mm),
                }
            })
            .collect();
        compute_slot_positions_001mm(&mut slots, 3810);
        let probe = find_xpan_optical_phase_probe(&slots, false, px_per_mm)
            .expect("expected optical phase probe on Roll 0033");
        let probe_img = render_xpan_view(probe.probe_pos_001mm as f64 / 100.0, &frame_centers, false, px_per_mm, leader_end_mm);
        let det = detect_xpan_frames_from_slots(&slots, Some((&probe, &probe_img)), false, px_per_mm);
        assert_eq!(det.len(), frame_centers.len(), "expected {} exposed frames, got {}", frame_centers.len(), det.len());
        for (d, &fc) in det.iter().zip(frame_centers.iter()) {
            let err = (d.center_pos_001mm as f64 / 100.0 - fc).abs();
            assert!(err < 1.0, "Roll 0033 frame {} err={err:.2}mm", d.index);
        }
        assert!(det.iter().any(|d| d.geom.reused_a), "expected Half A reuse on optical-locked frames");
    }

    #[test]
    fn slide_optical_strip_rejects_blank_frame() {
        let px_per_mm = 9.602_137;
        let all_positions: Vec<f64> = (0..4).map(|i| 25.0 + i as f64 * XPAN_PITCH_MM).collect();
        // Frame #3 is blank (opaque black slide border = unexposed)
        let exposed_centers = vec![all_positions[0], all_positions[1], all_positions[3]];
        let mut slots: Vec<PrescanSlotInfo> = all_positions
            .iter()
            .enumerate()
            .map(|(i, &fc)| {
                let pos_mm = fc - 15.0; // Half A
                let frm_pos = (2000.0 + (pos_mm - (all_positions[0] - 15.0)) / CARRIER_MM_PER_PULSE).round() as u16;
                PrescanSlotInfo {
                    slot_index: (i + 1) as u32,
                    frm_pos_pulses: Some(frm_pos),
                    pos_001mm: 0,
                    pass_count: if i == 0 { 0 } else { 1 },
                    dx_code: 0x8030 + i as u16,
                    dens_info: 0,
                    mode_170: 1,
                    image: render_xpan_view(pos_mm, &exposed_centers, true, px_per_mm, 0.0),
                }
            })
            .collect();
        compute_slot_positions_001mm(&mut slots, 3810);
        let probe = find_xpan_optical_phase_probe(&slots, true, px_per_mm)
            .expect("expected slide phase probe");
        let origin_mm = all_positions[0] - 15.0;
        let probe_img = render_xpan_view(origin_mm + probe.probe_pos_001mm as f64 / 100.0, &exposed_centers, true, px_per_mm, 0.0);
        let det = detect_xpan_frames_from_slots(&slots, Some((&probe, &probe_img)), true, px_per_mm);
        assert_eq!(det.len(), 3, "expected 3 exposed slide frames (blank #3 rejected), got {}", det.len());
        for (d, &fc) in det.iter().zip(exposed_centers.iter()) {
            let err = ((origin_mm + d.center_pos_001mm as f64 / 100.0) - fc).abs();
            assert!(err < 1.2, "slide frame {} err={err:.2}mm", d.index);
        }
    }

    #[test]
    fn stitch_edge_pin_guard_falls_back_cleanly() {
        let (w, h) = (218usize, 326usize);
        // Uncorrelated noise-like patterns that could falsely peak at search_dx edge
        let mut rgb_a = Vec::with_capacity(w * h * 3);
        let mut rgb_b = Vec::with_capacity(w * h * 3);
        for y in 0..h {
            for x in 0..w {
                let va = (((x * 37 + y * 91) ^ (x * y)) % 500 + 200) as u16;
                let vb = (((x * 73 + y * 29) ^ ((x + 5) * (y + 11))) % 500 + 200) as u16;
                rgb_a.extend_from_slice(&[va, va, va]);
                rgb_b.extend_from_slice(&[vb, vb, vb]);
            }
        }
        let ha = Frame10 { w, h, rgb: rgb_a, ir: None };
        let hb = Frame10 { w, h, rgb: rgb_b, ir: None };
        let res = stitch_xpan_pair(&ha, &hb, 40.0, 0.0, 5, 16);
        assert!(res.used_fallback, "expected fallback on uncorrelated pair (zncc={:.3}, dx={:.2})", res.zncc, res.dx_px);
        assert_eq!(res.dx_px, 0.0);
        assert_eq!(res.overlap_y_px, 40.0);
        assert_eq!(res.bias_rgb, [0.0; 3]);
    }

    #[test]
    fn stitch_landscape_sky_ground_and_vignetting_locks_exact_subpixel() {
        let (w, h) = (1000usize, 1400usize);
        let true_dx = 3.4f64;
        let true_ov = 224.6f64;
        let expected_ov = 210.0f64;
        let dy_step = h as f64 - true_ov;
        // Dominant 560-code sky/ground horizon along X (2-px optically antialiased transition),
        // vertical vignetting ramp along Y, and moderate building/bush edges along Y.
        let scene = |x: f64, y: f64, ch: usize| -> f64 {
            let t = ((x - 479.0) / 2.0).clamp(0.0, 1.0);
            let s = t * t * (3.0 - 2.0 * t);
            let sky_ground = 760.0 + (200.0 - 760.0) * s;
            let vig = (y - 700.0) * 0.04;
            let detail = ((y * 0.055 + ch as f64 * 0.2).sin() * 45.0
                + ((y * 0.13).cos() * (x * 0.04).sin()) * 35.0)
                * if x >= 380.0 && x <= 780.0 { 1.0 } else { 0.35 };
            let smooth = |v: f64, e: f64| -> f64 {
                let t = ((v - (e - 1.0)) / 2.0).clamp(0.0, 1.0);
                t * t * (3.0 - 2.0 * t)
            };
            let box_mask = |x: f64, y: f64, x0: f64, x1: f64, y0: f64, y1: f64| -> f64 {
                smooth(x, x0) * (1.0 - smooth(x, x1)) * smooth(y, y0) * (1.0 - smooth(y, y1))
            };
            let bldg_edge = -90.0 * box_mask(x, y, 320.0, 620.0, 1180.0, 1240.0)
                + 80.0 * box_mask(x, y, 350.0, 560.0, 1240.0, 1310.0);
            (sky_ground + vig + detail + bldg_edge).clamp(30.0, 990.0)
        };
        let mut rgb_a = Vec::with_capacity(w * h * 3);
        let mut rgb_b = Vec::with_capacity(w * h * 3);
        for y in 0..h {
            for x in 0..w {
                for c in 0..3 {
                    rgb_a.push(scene(x as f64, y as f64, c).round() as u16);
                    rgb_b.push((scene(x as f64 + true_dx, y as f64 + dy_step, c) + 8.0).round().clamp(0.0, 1023.0) as u16);
                }
            }
        }
        let ha = Frame10 { w, h, rgb: rgb_a, ir: None };
        let hb = Frame10 { w, h, rgb: rgb_b, ir: None };
        let res = stitch_xpan_pair(&ha, &hb, expected_ov, 0.0, 24, 60);
        assert!(!res.used_fallback, "unexpected fallback (zncc={:.3})", res.zncc);
        assert!((res.dx_px - true_dx).abs() < 0.35, "dx={} vs {true_dx}", res.dx_px);
        assert!((res.overlap_y_px - true_ov).abs() < 0.35, "ov={} vs {true_ov}", res.overlap_y_px);
    }

    #[test]
    fn stitch_horizontal_only_sky_ocean_falls_back_cleanly() {
        let (w, h) = (400usize, 600usize);
        let mut rgb = Vec::with_capacity(w * h * 3);
        for _y in 0..h {
            for x in 0..w {
                // Pure X-only horizon with zero Y gradient
                let v = if x < 200 { 780u16 } else { 210u16 };
                rgb.extend_from_slice(&[v, v, v]);
            }
        }
        let ha = Frame10 { w, h, rgb: rgb.clone(), ir: None };
        let hb = Frame10 { w, h, rgb, ir: None };
        let res = stitch_xpan_pair(&ha, &hb, 120.0, 2.0, 12, 30);
        assert!(res.used_fallback, "pure X-only sky/ocean horizon must fall back (zncc={:.3})", res.zncc);
        assert_eq!(res.dx_px, 2.0);
        assert_eq!(res.overlap_y_px, 120.0);
    }

    #[test]
    fn crop_xpan_to_aspect_produces_exact_65_24_ratio() {
        let (w, h) = (1751usize, 4880usize);
        let f = Frame10 { w, h, rgb: vec![500u16; w * h * 3], ir: None };
        let c = crop_xpan_to_aspect(&f, 65.0 / 24.0);
        assert_eq!(c.w, 1751);
        assert_eq!(c.h, (1751.0f64 * 65.0 / 24.0).round() as usize);
        let ratio = c.h as f64 / c.w as f64;
        assert!((ratio - 65.0 / 24.0).abs() < 0.002, "ratio={ratio}");

        let cy = crop_xpan_centered_y(&f, 2000.0, 4742);
        assert_eq!((cy.w, cy.h), (1751, 4742));
    }
}

