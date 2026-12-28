//! Binary RGBA8 + 256-bin R/G/B/Luma histogram frame rendering for Tauri IPC.
//!
//! Layout of the `Vec<u8>` returned by `render_frame_buffer` (little-endian):
//! - bytes   `0..4`: `width: u32` (after orientation rotation)
//! - bytes   `4..8`: `height: u32` (after orientation rotation)
//! - bytes  `8..12`: `flags: u32` (bit 0 = has_ir, bit 1 = is_neutral, bit 2 = is_bw, bit 3 = is_hires)
//! - bytes `12..16`: `clip_shadow: u32` (pixels with any channel == 0)
//! - bytes `16..20`: `clip_highlight: u32` (pixels with any channel == 255)
//! - bytes `20..24`: reserved (`0`)
//! - bytes `24..4120`: 4 × 256 `u32` histogram bins (R[256], G[256], B[256], Luma[256])
//! - bytes `4120..`: `width * height * 4` RGBA8 pixels
//!
//! At 241×384 prescan resolution this is ~374 KB — transferred zero-copy over
//! `tauri::ipc::Response` in <1 ms and rendered straight into an `ImageData` canvas.

use serde::{Deserialize, Serialize};
use sp500_core::curves::{Curve, Curves};
use sp500_core::export;
use sp500_core::packed::Frame10;
use sp500_core::render::{
    Adjust, ADJUST_MAX_F32, ADJUST_MIN_F32, ExposureCorrection, FilmChannel, FrontierParams, HypertoneLevel, MonotoneMode,
    Orientation, Renderer, RollBaseDensity, SceneMode, TonePreset,
};
use sp500_core::scanflow::{FilmType, RtScanFrame};

pub const HEADER_BYTES: usize = 24;
pub const HIST_BYTES: usize = 4 * 256 * 4;

#[derive(Debug, Clone, Copy, Serialize, Deserialize, Default, PartialEq)]
pub struct AdjustDto {
    pub c: f32,
    pub m: f32,
    pub y: f32,
    pub d: f32,
}

impl From<Adjust> for AdjustDto {
    fn from(a: Adjust) -> Self {
        Self { c: a.c, m: a.m, y: a.y, d: a.d }
    }
}

impl From<AdjustDto> for Adjust {
    fn from(a: AdjustDto) -> Self {
        Adjust::from_f32(a.c, a.m, a.y, a.d)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct FrontierParamsDto {
    pub scene: String,
    pub tone: String,
    pub highlight: i8,
    pub shadow: i8,
    pub hypertone: String,
    pub sharpness: i8,
    pub grain_suppress: u8,
    pub saturation: i8,
    pub over_under: String,
    pub awb_high: bool,
    pub skin_weight: bool,
    pub green_shift: bool,
    pub channel: String,
    pub monotone: String,
    pub rotate: u16,
    /// Master, red, green, blue: `[input, output]` points; empty = straight.
    pub curves: [Vec<(u8, u8)>; 4],
}

impl Default for FrontierParamsDto {
    fn default() -> Self {
        FrontierParams::default().into()
    }
}

impl From<FrontierParams> for FrontierParamsDto {
    fn from(fp: FrontierParams) -> Self {
        Self {
            scene: fp.scene.as_str().into(),
            tone: fp.tone.as_str().into(),
            highlight: fp.highlight,
            shadow: fp.shadow,
            hypertone: fp.hypertone.as_str().into(),
            sharpness: fp.sharpness,
            grain_suppress: fp.grain_suppress,
            saturation: fp.saturation,
            over_under: match fp.over_under {
                ExposureCorrection::Off => "off",
                ExposureCorrection::Low => "low",
                ExposureCorrection::Normal => "normal",
                ExposureCorrection::High => "high",
            }
            .into(),
            awb_high: fp.awb_high,
            skin_weight: fp.skin_weight,
            green_shift: fp.green_shift,
            channel: fp.film_channel.as_str().into(),
            monotone: fp.monotone.as_str(),
            rotate: fp.orientation.degrees(),
            curves: fp.curves.0.map(|c| c.points().to_vec()),
        }
    }
}

impl From<FrontierParamsDto> for FrontierParams {
    fn from(d: FrontierParamsDto) -> Self {
        FrontierParams {
            scene: SceneMode::parse(&d.scene).unwrap_or(SceneMode::Normal),
            tone: TonePreset::parse(&d.tone).unwrap_or(TonePreset::Standard),
            highlight: d.highlight.clamp(-10, 10),
            shadow: d.shadow.clamp(-10, 10),
            hypertone: HypertoneLevel::parse(&d.hypertone).unwrap_or(HypertoneLevel::Auto),
            sharpness: d.sharpness.clamp(-3, 3),
            grain_suppress: d.grain_suppress.min(3),
            saturation: d.saturation.clamp(-9, 9),
            over_under: ExposureCorrection::parse(&d.over_under).unwrap_or(ExposureCorrection::Normal),
            awb_high: d.awb_high,
            skin_weight: d.skin_weight,
            green_shift: d.green_shift,
            film_channel: FilmChannel::parse(&d.channel).unwrap_or(FilmChannel::Fuji),
            monotone: MonotoneMode::parse(&d.monotone).unwrap_or(MonotoneMode::Off),
            orientation: Orientation::from_degrees(d.rotate as i32).unwrap_or(Orientation::Rot90Cw),
            curves: Curves(d.curves.map(|c| Curve::new(&c))),
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct AdjustMetricsDto {
    pub key_units_rgb: [i32; 3],
    pub hub_offset_rgb: [f32; 3],
    pub density_rgb: [f32; 3],
    pub is_neutral: bool,
}

impl From<Adjust> for AdjustMetricsDto {
    fn from(a: Adjust) -> Self {
        Self {
            key_units_rgb: a.key_units_rgb(),
            hub_offset_rgb: a.hub_offset_rgb(),
            density_rgb: a.density_rgb(),
            is_neutral: a.is_neutral(),
        }
    }
}

/// Render a 10-bit prescan frame to RGBA8 + 256-bin R/G/B/Luma histogram using the exact same
/// `FrontierParams` + `Adjust` pipeline as `sp500_core::export::write_frame` (including rotation).
pub fn render_binary(frame: &Frame10, film: FilmType, adjust: Adjust, neutral: bool) -> Vec<u8> {
    render_binary_with_frontier(frame, film, adjust, FrontierParams::default(), neutral)
}

pub fn render_binary_with_frontier(
    frame: &Frame10,
    film: FilmType,
    adjust: Adjust,
    frontier: FrontierParams,
    neutral: bool,
) -> Vec<u8> {
    render_binary_with_base(frame, film, adjust, frontier, None, neutral)
}

/// Render a 10-bit prescan frame with optional roll-level `RollBaseDensity` auto-correction
/// (`CalculateBaseDensity`) so preview color & contrast match the final output 1:1.
pub fn render_binary_with_base(
    frame: &Frame10,
    film: FilmType,
    adjust: Adjust,
    frontier: FrontierParams,
    roll_base: Option<RollBaseDensity>,
    neutral: bool,
) -> Vec<u8> {
    render_binary_with_base_and_shift(frame, film, adjust, frontier, roll_base, neutral, 0)
}

/// Render a 10-bit prescan frame with optional roll-level `RollBaseDensity` and preview-only
/// film-advance shift (`shift_001mm` in `0.01 mm` units, applied in sensor space AFTER color/AE
/// grading and BEFORE orientation rotation so exposure/AWB never flicker and the shift matches
/// `FINESCAN_EXECUTION 0x3110 +0x10` without interrupting the scanner during preview).
pub fn render_binary_with_base_and_shift(
    frame: &Frame10,
    film: FilmType,
    adjust: Adjust,
    frontier: FrontierParams,
    roll_base: Option<RollBaseDensity>,
    neutral: bool,
    shift_001mm: i32,
) -> Vec<u8> {
    render_binary_with_options(
        frame,
        film,
        adjust,
        frontier,
        roll_base,
        neutral,
        shift_001mm,
        sp500_core::payload::ScanMask::Full135,
        100,
        (0, 0),
    )
}

/// Render a 10-bit prescan frame with full Menu `0241` magnification, centering offset,
/// `RollBaseDensity`, and preview-only film-advance shift (`shift_001mm` in `0.01 mm` units).
#[allow(clippy::too_many_arguments)]
pub fn render_binary_with_options(
    frame: &Frame10,
    film: FilmType,
    adjust: Adjust,
    frontier: FrontierParams,
    roll_base: Option<RollBaseDensity>,
    neutral: bool,
    shift_001mm: i32,
    mask: sp500_core::payload::ScanMask,
    mag_rate_pct: u16,
    center_offset_ccd: (i32, i32),
) -> Vec<u8> {
    let ccd_rect = sp500_core::payload::finescan::ccd_rect_for_mag(
        mask,
        mag_rate_pct,
        center_offset_ccd.0,
        center_offset_ccd.1,
    );
    render_binary_with_ccd_rect(
        frame,
        film,
        adjust,
        frontier,
        roll_base,
        neutral,
        shift_001mm,
        mask,
        mag_rate_pct,
        ccd_rect,
        sp500_core::payload::finescan::DEFAULT_OPT_MAG,
        sp500_core::render::SP500_NEGA_MTX,
    )
}

/// 256-bin R, G, B and luminance counts.
fn histogram(px16: &[u16]) -> [[u32; 256]; 4] {
    let mut h = [[0u32; 256]; 4];
    for p in px16.chunks_exact(3) {
        let [r, g, b] = [p[0] >> 8, p[1] >> 8, p[2] >> 8].map(u32::from);
        h[0][r as usize] += 1;
        h[1][g as usize] += 1;
        h[2][b as usize] += 1;
        h[3][((r * 77 + g * 150 + b * 29) >> 8) as usize] += 1;
    }
    h
}

/// Render a 10-bit prescan frame using the exact `0x3110` CCD ROI (`ccd_rect`) and scanner
/// optical magnification (`opt_mag`). For raw SP500 prescans (`241×384` / `241×212`), framing
/// shifts sample directly from the full raw prescan BEFORE cropping so real film margins appear
/// up to the physical prescan boundary, while AE/AWB/tone remain locked to the unshifted crop.
#[allow(clippy::too_many_arguments)]
pub fn render_binary_with_ccd_rect(
    frame: &Frame10,
    film: FilmType,
    adjust: Adjust,
    frontier: FrontierParams,
    roll_base: Option<RollBaseDensity>,
    neutral: bool,
    shift_001mm: i32,
    mask: sp500_core::payload::ScanMask,
    mag_rate_pct: u16,
    ccd_rect: (u32, u32, u32, u32),
    opt_mag: f64,
    nega_mtx: [[f32; 3]; 3],
) -> Vec<u8> {
    let is_raw = match mask {
        sp500_core::payload::ScanMask::Full135 => frame.is_raw_135_full_prescan(),
        sp500_core::payload::ScanMask::Half135 => frame.is_raw_135_half_prescan(),
        sp500_core::payload::ScanMask::XPan135 => false,
    };
    let (eff_adj, mut eff_fp) = if neutral {
        let mut base = frontier; // the look to compare with, from the caller
        if film == FilmType::ColorPos {
            base.film_channel = FilmChannel::Slide;
            base.skin_weight = false;
            base.green_shift = false;
            base.over_under = ExposureCorrection::Off;
        }
        (Adjust::default(), base)
    } else {
        (adjust, frontier)
    };
    let is_bw = film == FilmType::BwNeg || matches!(eff_fp.monotone, MonotoneMode::Bw);
    let eff_opt_mag = if opt_mag.is_finite() && (0.40..=0.80).contains(&opt_mag) {
        opt_mag
    } else {
        sp500_core::payload::finescan::DEFAULT_OPT_MAG
    };
    // The curve panel shows the tones going into the curves, so they are applied here, after counting those
    let curves = std::mem::take(&mut eff_fp.curves);
    let (out_w, out_h, mut px16) = if is_raw {
        let (px0, py0, pw, ph) =
            Frame10::prescan_rect_for_ccd_rect(mask, ccd_rect, frame.w, frame.h);
        let active = frame.crop(px0, py0, pw, ph);
        // Exact ScanMain.exe .rdata 0x4784e0 prescan Y pitch: m * 16.442016202236797 px/mm (9.6021 at 0.584).
        let px_per_mm =
            eff_opt_mag * sp500_core::payload::finescan::PRESCAN_Y_PX_PER_MM_AT_UNIT_MAG;
        let dy_px = (shift_001mm as f64 * 0.01 * px_per_mm).round() as i32;
        if dy_px == 0 {
            let r = export::renderer_for_with_base_and_mag(film, eff_adj, eff_fp, roll_base, mag_rate_pct).with_nega_mtx(nega_mtx);
            r.render_with_dims(&active)
        } else {
            let (shifted_raw, valid_rows) = frame.crop_with_y_shift_mask(px0, py0, pw, ph, dy_px);
            let mut unrot_fp = eff_fp;
            unrot_fp.orientation = Orientation::Rot0;
            let r = export::renderer_for_with_base_and_mag(film, eff_adj, unrot_fp, roll_base, mag_rate_pct).with_nega_mtx(nega_mtx);
            let (sw, sh, mut base_px) = r.render_with_dims_using_stats(&active, &shifted_raw);
            // Subtle dark film-gate matte (#14161a) only for rows genuinely outside the physical prescan.
            let matte = [0x1400u16, 0x1600u16, 0x1a00u16];
            let row_len = sw * 3;
            for (y, &is_valid) in valid_rows.iter().enumerate().take(sh) {
                if !is_valid {
                    for px in base_px[y * row_len..(y + 1) * row_len].chunks_exact_mut(3) {
                        px.copy_from_slice(&matte);
                    }
                }
            }
            sp500_core::render::rotate_rgb16(base_px, sw, sh, eff_fp.orientation)
        }
    } else if shift_001mm == 0 {
        let r = export::renderer_for_with_base_and_mag(film, eff_adj, eff_fp, roll_base, mag_rate_pct).with_nega_mtx(nega_mtx);
        r.render_with_dims(frame)
    } else {
        // Non-raw fallback (e.g. synthetic mock frames): render in unrotated space then shift rows.
        let mut unrot_fp = eff_fp;
        unrot_fp.orientation = Orientation::Rot0;
        let r = export::renderer_for_with_base_and_mag(film, eff_adj, unrot_fp, roll_base, mag_rate_pct).with_nega_mtx(nega_mtx);
        let (sw, sh, base_px) = r.render_with_dims(frame);
        let px_per_mm = if mask.is_xpan() {
            eff_opt_mag * sp500_core::payload::finescan::PRESCAN_Y_PX_PER_MM_AT_UNIT_MAG
        } else {
            sh as f64 / 36.0
        };
        let dy_px = (shift_001mm as f64 * 0.01 * px_per_mm).round() as i32;
        let shifted = if dy_px == 0 {
            base_px
        } else {
            let row_len = sw * 3;
            let mut buf = vec![0u16; base_px.len()];
            let matte = [0x1400u16, 0x1600u16, 0x1a00u16];
            for y in 0..sh {
                let sy = y as i32 + dy_px;
                let dst_row = &mut buf[y * row_len..(y + 1) * row_len];
                if sy >= 0 && (sy as usize) < sh {
                    let s = sy as usize;
                    dst_row.copy_from_slice(&base_px[s * row_len..(s + 1) * row_len]);
                } else {
                    for px in dst_row.chunks_exact_mut(3) {
                        px.copy_from_slice(&matte);
                    }
                }
            }
            buf
        };
        sp500_core::render::rotate_rgb16(shifted, sw, sh, eff_fp.orientation)
    };

    let hist_in = (!curves.is_identity()).then(|| {
        let hist = histogram(&px16);
        curves.apply(&mut px16);
        hist
    });
    let hist = histogram(&px16);

    let mut clip_shadow = 0u32;
    let mut clip_highlight = 0u32;
    let mut out = Vec::with_capacity(HEADER_BYTES + 2 * HIST_BYTES + out_w * out_h * 4);
    out.resize(HEADER_BYTES + HIST_BYTES, 0);
    for p in px16.chunks_exact(3) {
        let rgb = [(p[0] >> 8) as u8, (p[1] >> 8) as u8, (p[2] >> 8) as u8];
        clip_shadow += u32::from(rgb.contains(&0));
        clip_highlight += u32::from(rgb.contains(&255));
        out.extend_from_slice(&[rgb[0], rgb[1], rgb[2], 255]);
    }

    let flags: u32 = (u32::from(frame.ir.is_some()))
        | (u32::from(neutral) << 1)
        | (u32::from(is_bw) << 2)
        | (u32::from(hist_in.is_some()) << 4);

    out[0..4].copy_from_slice(&(out_w as u32).to_le_bytes());
    out[4..8].copy_from_slice(&(out_h as u32).to_le_bytes());
    out[8..12].copy_from_slice(&flags.to_le_bytes());
    out[12..16].copy_from_slice(&clip_shadow.to_le_bytes());
    out[16..20].copy_from_slice(&clip_highlight.to_le_bytes());
    out[20..24].copy_from_slice(&0u32.to_le_bytes());

    for (dst, bin) in out[HEADER_BYTES..].chunks_exact_mut(4).zip(hist.iter().flatten()) {
        dst.copy_from_slice(&bin.to_le_bytes());
    }
    // flag bit 4: the histogram before the curves follows the pixels
    out.extend(hist_in.iter().flatten().flatten().flat_map(|bin| bin.to_le_bytes()));

    out
}

/// Average color (0..255) of a small square around `u`, `v` (0..1) in a rendered preview buffer; averaged against grain.
pub fn spot_rgb(buf: &[u8], u: f32, v: f32) -> [f32; 3] {
    let dim = |o: usize| u32::from_le_bytes(buf[o..o + 4].try_into().unwrap()) as usize;
    let (w, h) = (dim(0), dim(4));
    let r = (w.max(h) / 300).max(1);
    let (cx, cy) = (((u * w as f32) as usize).min(w - 1), ((v * h as f32) as usize).min(h - 1));
    let (mut sum, mut n) = ([0.0f32; 3], 0.0f32);
    for y in cy.saturating_sub(r)..(cy + r + 1).min(h) {
        for x in cx.saturating_sub(r)..(cx + r + 1).min(w) {
            let i = HEADER_BYTES + HIST_BYTES + (y * w + x) * 4;
            for c in 0..3 { sum[c] += buf[i + c] as f32; }
            n += 1.0;
        }
    }
    sum.map(|s| s / n)
}

fn det3(m: [[f32; 3]; 3]) -> f32 {
    m[0][0] * (m[1][1] * m[2][2] - m[1][2] * m[2][1])
        - m[0][1] * (m[1][0] * m[2][2] - m[1][2] * m[2][0])
        + m[0][2] * (m[1][0] * m[2][1] - m[1][1] * m[2][0])
}

/// Find the C/M/Y that make a spot grey at its present brightness; D stays. `sample` renders the picture with
/// the given settings and measures the spot, so look, curves and film type are all accounted for.
/// The three keys influence each other, so this is Newton's method with Broyden updates (about 6 to 10 renders).
pub fn neutral_adjust(start: Adjust, mut sample: impl FnMut(Adjust) -> [f32; 3]) -> Result<Adjust, String> {
    let with = |k: [f32; 3]| Adjust::from_f32(k[0], k[1], k[2], start.d);
    let mut keys = [start.c, start.m, start.y];
    let mut now = sample(start);
    if now.iter().any(|&v| v > 250.0) { return Err("too_bright".into()); }
    if now.iter().any(|&v| v < 8.0) { return Err("too_dark".into()); }
    let grey = 0.299 * now[0] + 0.587 * now[1] + 0.114 * now[2];
    let off = |v: [f32; 3]| v.iter().map(|c| (c - grey).abs()).fold(0.0, f32::max);
    let first = off(now);
    let mut best = (first, keys);

    // effect of one click of each key on R, G and B
    let mut slope = [[0.0f32; 3]; 3];
    for k in 0..3 {
        let click = if keys[k] > 0.0 { -1.0 } else { 1.0 };
        let mut probe = keys;
        probe[k] += click;
        let v = sample(with(probe));
        for c in 0..3 { slope[c][k] = (v[c] - now[c]) / click; }
    }
    for _ in 0..8 {
        if best.0 < 0.4 { break; }
        let det = det3(slope);
        if det.abs() < 1e-3 { break; }
        let mut next = keys;
        for k in 0..3 {
            let mut m = slope;
            for c in 0..3 { m[c][k] = grey - now[c]; }
            next[k] = (keys[k] + (det3(m) / det).clamp(-4.0, 4.0)).clamp(ADJUST_MIN_F32, ADJUST_MAX_F32);
        }
        let step = [next[0] - keys[0], next[1] - keys[1], next[2] - keys[2]];
        let len2: f32 = step.iter().map(|s| s * s).sum();
        if len2 < 1e-4 { break; }
        let v = sample(with(next));
        for c in 0..3 {
            let expected: f32 = (0..3).map(|k| slope[c][k] * step[k]).sum();
            let miss = (v[c] - now[c] - expected) / len2;
            for k in 0..3 { slope[c][k] += miss * step[k]; }
        }
        (keys, now) = (next, v);
        if off(now) < best.0 { best = (off(now), keys); }
    }
    // no real improvement on a visible cast: say so instead of moving the sliders for nothing
    if first > 1.5 && best.0 > first * 0.7 { return Err("no_fix".into()); }
    Ok(with(best.1))
}

/// Pack an already-rendered display-resolution high-res RGB8 fine scan into the exact same binary
/// RGBA8 + 256-bin R/G/B/Luma histogram IPC payload as `render_binary_with_base`, setting flag bit 3
/// (`is_hires = 1 << 3`) so the frontend displays the crisp fine scan once that frame finishes.
pub fn pack_rgb8_binary(
    w: usize,
    h: usize,
    rgb8: &[u8],
    has_ir: bool,
    is_bw: bool,
    is_hires: bool,
) -> Vec<u8> {
    let n = w * h;
    let mut hist_r = [0u32; 256];
    let mut hist_g = [0u32; 256];
    let mut hist_b = [0u32; 256];
    let mut hist_y = [0u32; 256];
    let mut clip_shadow = 0u32;
    let mut clip_highlight = 0u32;

    let mut out = Vec::with_capacity(HEADER_BYTES + HIST_BYTES + n * 4);
    out.resize(HEADER_BYTES + HIST_BYTES, 0);

    for p in rgb8[..(n * 3).min(rgb8.len())].chunks_exact(3) {
        let (r, g, b) = (p[0], p[1], p[2]);
        let y = (((r as u32) * 77 + (g as u32) * 150 + (b as u32) * 29) >> 8) as u8;
        hist_r[r as usize] += 1;
        hist_g[g as usize] += 1;
        hist_b[b as usize] += 1;
        hist_y[y as usize] += 1;
        if r == 0 || g == 0 || b == 0 {
            clip_shadow += 1;
        }
        if r == 255 || g == 255 || b == 255 {
            clip_highlight += 1;
        }
        out.push(r);
        out.push(g);
        out.push(b);
        out.push(255);
    }

    let flags: u32 = u32::from(has_ir)
        | (u32::from(is_bw) << 2)
        | (u32::from(is_hires) << 3);

    out[0..4].copy_from_slice(&(w as u32).to_le_bytes());
    out[4..8].copy_from_slice(&(h as u32).to_le_bytes());
    out[8..12].copy_from_slice(&flags.to_le_bytes());
    out[12..16].copy_from_slice(&clip_shadow.to_le_bytes());
    out[16..20].copy_from_slice(&clip_highlight.to_le_bytes());
    out[20..24].copy_from_slice(&0u32.to_le_bytes());

    let mut cursor = HEADER_BYTES;
    for arr in [&hist_r, &hist_g, &hist_b, &hist_y] {
        for &bin in arr {
            out[cursor..cursor + 4].copy_from_slice(&bin.to_le_bytes());
            cursor += 4;
        }
    }

    out
}

/// Encode a live `121 x 181` (or `121 x 97` for 135H) `GET_RTSCAN 0x3109` greyscale film strip into a tiny
/// binary RGBA8 buffer (`[w: u32 LE][h: u32 LE][RGBA8 pixels]`) for live first-frame positioning.
/// Stretches contrast using the interior film region (excluding bright 255 carrier mask borders on all four edges)
/// and applies a mild 3x3 unsharp mask to sharpen the pre-AF RTSCAN optics.
pub fn render_rtscan_binary(frame: &RtScanFrame) -> Vec<u8> {
    let w = frame.w;
    let h = frame.h;
    let n = w * h;
    let mut out = Vec::with_capacity(8 + n * 4);
    out.extend_from_slice(&(w as u32).to_le_bytes());
    out.extend_from_slice(&(h as u32).to_le_bytes());
    if n == 0 {
        return out;
    }

    // Compute 3rd..97th percentile strictly inside the film window (excluding bright metal mask edges)
    let mut hist = [0u32; 256];
    let mut total = 0u32;
    let x0 = (w * 14 / 100).min(w / 3);
    let x1 = w.saturating_sub(x0).max(x0 + 1);
    let y0 = (h * 8 / 100).min(h / 3);
    let y1 = h.saturating_sub(y0).max(y0 + 1);
    for y in y0..y1 {
        let row = y * w;
        for x in x0..x1 {
            let v = frame.luma[row + x];
            hist[v as usize] += 1;
            total += 1;
        }
    }
    let pct = |p: f32| -> u8 {
        if total == 0 { return 0; }
        let target = (total as f32 * p) as u32;
        let mut acc = 0u32;
        for (i, &c) in hist.iter().enumerate() {
            acc += c;
            if acc >= target { return i as u8; }
        }
        255
    };
    let lo = pct(0.03) as f32;
    let hi = (pct(0.97) as f32).max(lo + 16.0);
    let inv = 1.0 / (hi - lo);

    // Step 1: interior-calibrated contrast stretch + gentle gamma lift
    let mut norm = vec![0.0f32; n];
    for i in 0..n {
        let t = ((frame.luma[i] as f32 - lo) * inv).clamp(0.0, 1.0);
        norm[i] = t.powf(0.92) * 255.0;
    }

    // Step 2: 3x3 unsharp mask (amount = 0.85) to restore crispness to pre-AF RTSCAN strips
    const AMOUNT: f32 = 0.85;
    for y in 0..h {
        let ym1 = y.saturating_sub(1);
        let yp1 = (y + 1).min(h - 1);
        for x in 0..w {
            let xm1 = x.saturating_sub(1);
            let xp1 = (x + 1).min(w - 1);
            let blur = (
                norm[ym1 * w + xm1] + norm[ym1 * w + x] + norm[ym1 * w + xp1] +
                norm[y   * w + xm1] + norm[y   * w + x] + norm[y   * w + xp1] +
                norm[yp1 * w + xm1] + norm[yp1 * w + x] + norm[yp1 * w + xp1]
            ) * (1.0 / 9.0);
            let c = norm[y * w + x];
            let sharp = (c + AMOUNT * (c - blur)).clamp(0.0, 255.0).round() as u8;
            out.push(sharp);
            out.push(sharp);
            out.push(sharp);
            out.push(255);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use sp500_core::mock::MockScanner;

    #[test]
    fn before_view_is_the_given_look_without_color_edits() {
        let frame = Frame10 { w: 40, h: 30, rgb: (0..3600).map(|i| 200 + (i * 7 % 500) as u16).collect(), ir: None };
        let look = FrontierParams { tone: TonePreset::Flat, ..Default::default() };
        let render = |adj, neutral| render_binary_with_frontier(&frame, FilmType::ColorNeg, adj, look, neutral)[HEADER_BYTES..].to_vec();
        let edited = Adjust { d: 3.0, ..Default::default() };
        assert_eq!(render(edited, true), render(Adjust::default(), false));
        assert_ne!(render(edited, true), render(edited, false));
    }

    #[test]
    fn curves_survive_the_window_and_preview_matches_the_saved_picture() {
        let dto: FrontierParamsDto = serde_json::from_str(r#"{"curves": [[[0,10],[128,170],[255,240]], [], [[0,0],[255,200]], []]}"#).unwrap();
        let fp: FrontierParams = dto.clone().into();
        assert_eq!(FrontierParamsDto::from(fp).curves, dto.curves);
        assert!(FrontierParamsDto::default().curves.iter().all(Vec::is_empty));

        let (w, h) = (40, 30);
        let frame = Frame10 { w, h, rgb: (0..w * h * 3).map(|i| 200 + (i * 7 % 500) as u16).collect(), ir: None };
        let render = |fp| render_binary_with_frontier(&frame, FilmType::ColorNeg, Adjust::default(), fp, false);
        let buf = render(fp);
        let (_, _, saved) = export::renderer_for_with_frontier(FilmType::ColorNeg, Adjust::default(), fp).render_with_dims(&frame);
        let px = &buf[HEADER_BYTES + HIST_BYTES..][..w * h * 4];
        assert!(px.chunks_exact(4).flat_map(|p| &p[..3]).copied().eq(saved.iter().map(|v| (v >> 8) as u8)));
        // the counts before the curves are those of the plain picture
        let plain = render(FrontierParams::default());
        assert_eq!((buf[8] & 16, plain[8] & 16), (16, 0));
        assert_eq!(buf[buf.len() - HIST_BYTES..], plain[HEADER_BYTES..][..HIST_BYTES]);
    }

    #[test]
    fn neutral_pick_greys_the_spot_and_keeps_density_and_brightness() {
        let curves: FrontierParamsDto = serde_json::from_str(r#"{"curves": [[], [[0,0],[128,150],[255,255]], [], []]}"#).unwrap();
        let looks = [
            FrontierParams::default(),
            FrontierParams { tone: TonePreset::Flat, ..Default::default() },
            FrontierParams { film_channel: FilmChannel::Kodak, saturation: 5, ..Default::default() },
            curves.into(),
        ];
        let mut frame = MockScanner::synthetic_negative(120, 90, 1);
        for px in frame.rgb.chunks_exact_mut(3) { px[0] += 25; px[2] = px[2].saturating_sub(25); }
        let start = Adjust::from_f32(1.0, 0.0, -1.0, 0.5);
        let mut checked = 0;
        for look in looks {
            for (u, v) in [(0.3, 0.3), (0.5, 0.5), (0.7, 0.6)] {
                let spot = |a| spot_rgb(&render_binary_with_frontier(&frame, FilmType::ColorNeg, a, look, false), u, v);
                let before = spot(start);
                if before.iter().any(|&c| !(20.0..=245.0).contains(&c)) { continue; }
                let picked = neutral_adjust(start, spot).unwrap();
                let after = spot(picked);
                let luma = |p: [f32; 3]| 0.299 * p[0] + 0.587 * p[1] + 0.114 * p[2];
                assert_eq!(picked.d, start.d);
                assert!(after.iter().all(|c| (c - luma(before)).abs() < 1.5), "{before:?} -> {after:?} with {picked:?}");
                checked += 1;
            }
        }
        assert!(checked >= 6, "only {checked} usable spots");
    }

    #[test]
    fn neutral_pick_refuses_spots_without_usable_color() {
        let fixed = |rgb: [f32; 3]| neutral_adjust(Adjust::default(), move |_| rgb);
        assert_eq!(fixed([254.0, 240.0, 230.0]), Err("too_bright".into()));
        assert_eq!(fixed([60.0, 40.0, 3.0]), Err("too_dark".into()));
        assert_eq!(fixed([120.0, 90.0, 60.0]), Err("no_fix".into())); // the sliders do nothing here
        assert_eq!(fixed([100.0, 100.0, 100.0]), Ok(Adjust::default()));
    }

    #[test]
    fn spot_uses_width_across_and_height_down() {
        // 4 x 2 picture, only the bottom right corner lit
        let mut buf = vec![0u8; HEADER_BYTES + HIST_BYTES + 4 * 2 * 4];
        buf[0] = 4;
        buf[4] = 2;
        let last = buf.len() - 4;
        buf[last] = 240;
        assert_eq!(spot_rgb(&buf, 0.0, 0.99)[0], 0.0);
        assert_eq!(spot_rgb(&buf, 1.0, 1.0)[0], 60.0); // one of the four pixels around the corner
    }

    #[test]
    fn binary_payload_has_expected_layout_and_histogram_counts() {
        let f = MockScanner::synthetic_negative(32, 20, 1);
        // Default orientation is 90° CW (horizontal landscape): 32x20 -> 20x32
        let buf = render_binary(&f, FilmType::ColorNeg, Adjust::new(2, -1, 1, 0), false);
        assert_eq!(buf.len(), HEADER_BYTES + HIST_BYTES + 20 * 32 * 4);
        assert_eq!(u32::from_le_bytes(buf[0..4].try_into().unwrap()), 20);
        assert_eq!(u32::from_le_bytes(buf[4..8].try_into().unwrap()), 32);
        let mut r_sum = 0u32;
        for i in 0..256 {
            let off = HEADER_BYTES + i * 4;
            r_sum += u32::from_le_bytes(buf[off..off + 4].try_into().unwrap());
        }
        assert_eq!(r_sum, 32 * 20);
    }

    #[test]
    fn bw_film_produces_equal_rgb_channels() {
        let f = MockScanner::synthetic_negative(16, 12, 2);
        let buf = render_binary(&f, FilmType::BwNeg, Adjust::default(), false);
        for px in buf[HEADER_BYTES + HIST_BYTES..].chunks_exact(4) {
            assert_eq!(px[0], px[1]);
            assert_eq!(px[1], px[2]);
            assert_eq!(px[3], 255);
        }
    }

    #[test]
    fn rotation_swaps_binary_header_dimensions() {
        let f = MockScanner::synthetic_negative(32, 20, 1);
        let mut fp = FrontierParams::default();
        fp.orientation = Orientation::Rot0;
        let buf = render_binary_with_frontier(&f, FilmType::ColorNeg, Adjust::default(), fp, false);
        assert_eq!(u32::from_le_bytes(buf[0..4].try_into().unwrap()), 32);
        assert_eq!(u32::from_le_bytes(buf[4..8].try_into().unwrap()), 20);
        assert_eq!(buf.len(), HEADER_BYTES + HIST_BYTES + 32 * 20 * 4);
    }

    #[test]
    fn prescan_241x384_is_cropped_to_active_35mm_frame_for_preview() {
        let f = MockScanner::synthetic_negative(241, 384, 1);
        // Full135 DEFAULT_CCD (148,118,1752,1300) -> prescan (11,30,219,325) rotated 90° CW -> 325x219
        let buf = render_binary(&f, FilmType::ColorNeg, Adjust::default(), false);
        assert_eq!(u32::from_le_bytes(buf[0..4].try_into().unwrap()), 325);
        assert_eq!(u32::from_le_bytes(buf[4..8].try_into().unwrap()), 219);
        assert_eq!(buf.len(), HEADER_BYTES + HIST_BYTES + 325 * 219 * 4);
    }

    #[test]
    fn prescan_241x212_135h_is_cropped_to_active_half_frame_for_preview() {
        let f = MockScanner::synthetic_negative(241, 212, 1);
        // Half135 HALF_CCD (172,462,1704,612) -> prescan (14,30,213,153) rotated 90° CW -> 153x213
        let buf = render_binary_with_options(
            &f,
            FilmType::ColorNeg,
            Adjust::default(),
            FrontierParams::default(),
            None,
            false,
            0,
            sp500_core::payload::ScanMask::Half135,
            100,
            (0, 0),
        );
        assert_eq!(u32::from_le_bytes(buf[0..4].try_into().unwrap()), 153);
        assert_eq!(u32::from_le_bytes(buf[4..8].try_into().unwrap()), 213);
        assert_eq!(buf.len(), HEADER_BYTES + HIST_BYTES + 153 * 213 * 4);
    }

    #[test]
    fn pack_rgb8_binary_sets_hires_flag_and_histogram() {
        let rgb8 = vec![128u8, 64, 200, 0, 10, 20, 255, 250, 240, 100, 100, 100];
        let buf = pack_rgb8_binary(2, 2, &rgb8, true, false, true);
        assert_eq!(buf.len(), HEADER_BYTES + HIST_BYTES + 16);
        assert_eq!(u32::from_le_bytes(buf[0..4].try_into().unwrap()), 2);
        assert_eq!(u32::from_le_bytes(buf[4..8].try_into().unwrap()), 2);
        let flags = u32::from_le_bytes(buf[8..12].try_into().unwrap());
        assert_eq!(flags & 1, 1, "has_ir bit");
        assert_eq!(flags & 8, 8, "is_hires bit");
        assert_eq!(u32::from_le_bytes(buf[12..16].try_into().unwrap()), 1, "clip_shadow");
        assert_eq!(u32::from_le_bytes(buf[16..20].try_into().unwrap()), 1, "clip_highlight");
    }

    #[test]
    fn preview_shift_reveals_real_margins_and_matte_only_past_prescan_edge() {
        let f = MockScanner::synthetic_negative(241, 384, 2);
        let base = render_binary_with_base_and_shift(
            &f, FilmType::ColorNeg, Adjust::default(), FrontierParams::default(), None, false, 0,
        );
        // +2.00mm (+19 px) stays fully inside 0..384 (30+325+19=374 <= 384), revealing real prescan pixels
        let shifted = render_binary_with_base_and_shift(
            &f, FilmType::ColorNeg, Adjust::default(), FrontierParams::default(), None, false, 200,
        );
        assert_eq!(&base[0..8], &shifted[0..8]);
        let px_off = HEADER_BYTES + HIST_BYTES;
        let w = 325usize;
        let dy = (200.0f64 * 0.01 * sp500_core::payload::finescan::DEFAULT_OPT_MAG
            * sp500_core::payload::finescan::PRESCAN_Y_PX_PER_MM_AT_UNIT_MAG)
            .round() as usize; // 19 px
        let left_px = &shifted[px_off + (100 * w + 2) * 4..px_off + (100 * w + 2) * 4 + 4];
        assert_ne!(left_px, &[0x14, 0x16, 0x1a, 255], "+2mm shift should show real prescan pixels, not matte");
        let base_mid = &base[px_off + (100 * w + 100) * 4..px_off + (100 * w + 100) * 4 + 4];
        let shft_mid = &shifted[px_off + (100 * w + 100 + dy) * 4..px_off + (100 * w + 100 + dy) * 4 + 4];
        assert_eq!(base_mid, shft_mid, "preview shift must not distort color/AE of shifted interior");

        // +4.00mm (+38 px) exceeds raw prescan height (30+325+38=393 > 384) -> matte on outer left edge
        let far = render_binary_with_base_and_shift(
            &f, FilmType::ColorNeg, Adjust::default(), FrontierParams::default(), None, false, 400,
        );
        let far_left = &far[px_off + (100 * w + 2) * 4..px_off + (100 * w + 2) * 4 + 4];
        assert_eq!(far_left, &[0x14, 0x16, 0x1a, 255]);
    }
}
