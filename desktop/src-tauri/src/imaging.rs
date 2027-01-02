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
use sp500_core::export;
use sp500_core::packed::Frame10;
use sp500_core::render::{
    Adjust, ExposureCorrection, FilmChannel, FrontierParams, HypertoneLevel, MonotoneMode,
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
    )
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
) -> Vec<u8> {
    render_binary_with_ccd_rect_and_unit(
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
        opt_mag,
        None,
    )
}

#[allow(clippy::too_many_arguments)]
pub fn render_binary_with_ccd_rect_and_unit(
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
    unit_nega: Option<sp500_core::render::NegaInputProfile>,
) -> Vec<u8> {
    render_binary_with_ccd_rect_unit_and_tables(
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
        opt_mag,
        unit_nega,
        None,
    )
}

#[allow(clippy::too_many_arguments)]
pub fn render_binary_with_ccd_rect_unit_and_tables(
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
    unit_nega: Option<sp500_core::render::NegaInputProfile>,
    frontier_tables: Option<std::sync::Arc<sp500_core::frontier_tables::FrontierTables>>,
) -> Vec<u8> {
    let is_raw = match mask {
        sp500_core::payload::ScanMask::Full135 => frame.is_raw_135_full_prescan(),
        sp500_core::payload::ScanMask::Half135 => frame.is_raw_135_half_prescan(),
        sp500_core::payload::ScanMask::XPan135 => false,
    };
    let (eff_adj, eff_fp) = if neutral {
        let mut base = FrontierParams::default();
        if film == FilmType::ColorPos {
            base.film_channel = FilmChannel::Slide;
            base.skin_weight = false;
            base.green_shift = false;
            base.over_under = ExposureCorrection::Off;
        }
        // Keep the frame's orientation even in Before/Neutral comparison so split-view lines up!
        base.orientation = frontier.orientation;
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
    let (out_w, out_h, px16) = if is_raw {
        let (px0, py0, pw, ph) =
            Frame10::prescan_rect_for_ccd_rect(mask, ccd_rect, frame.w, frame.h);
        let active = frame.crop(px0, py0, pw, ph);
        // Exact ScanMain.exe .rdata 0x4784e0 prescan Y pitch: m * 16.442016202236797 px/mm (9.6021 at 0.584).
        let px_per_mm =
            eff_opt_mag * sp500_core::payload::finescan::PRESCAN_Y_PX_PER_MM_AT_UNIT_MAG;
        let dy_px = (shift_001mm as f64 * 0.01 * px_per_mm).round() as i32;
        if dy_px == 0 {
            let r = export::renderer_for_with_base_mag_unit_and_tables(film, eff_adj, eff_fp, roll_base, mag_rate_pct, unit_nega, frontier_tables.clone());
            r.render_with_dims(&active)
        } else {
            let (shifted_raw, valid_rows) = frame.crop_with_y_shift_mask(px0, py0, pw, ph, dy_px);
            let mut unrot_fp = eff_fp;
            unrot_fp.orientation = Orientation::Rot0;
            let r = export::renderer_for_with_base_mag_unit_and_tables(film, eff_adj, unrot_fp, roll_base, mag_rate_pct, unit_nega, frontier_tables.clone());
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
        let r = export::renderer_for_with_base_mag_unit_and_tables(film, eff_adj, eff_fp, roll_base, mag_rate_pct, unit_nega, frontier_tables.clone());
        r.render_with_dims(frame)
    } else {
        // Non-raw fallback (e.g. synthetic mock frames): render in unrotated space then shift rows.
        let mut unrot_fp = eff_fp;
        unrot_fp.orientation = Orientation::Rot0;
        let r = export::renderer_for_with_base_mag_unit_and_tables(film, eff_adj, unrot_fp, roll_base, mag_rate_pct, unit_nega, frontier_tables);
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

    let n = out_w * out_h;
    let mut hist_r = [0u32; 256];
    let mut hist_g = [0u32; 256];
    let mut hist_b = [0u32; 256];
    let mut hist_y = [0u32; 256];
    let mut clip_shadow = 0u32;
    let mut clip_highlight = 0u32;

    let mut out = Vec::with_capacity(HEADER_BYTES + HIST_BYTES + n * 4);
    out.resize(HEADER_BYTES + HIST_BYTES, 0);

    for p in px16.chunks_exact(3) {
        let r = (p[0] >> 8) as u8;
        let g = (p[1] >> 8) as u8;
        let b = (p[2] >> 8) as u8;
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

    let flags: u32 = (u32::from(frame.ir.is_some()))
        | (u32::from(neutral) << 1)
        | (u32::from(is_bw) << 2);

    out[0..4].copy_from_slice(&(out_w as u32).to_le_bytes());
    out[4..8].copy_from_slice(&(out_h as u32).to_le_bytes());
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

/// Render an in-RAM sharp fine-scan 10-bit grading proxy (`Frame10`) live with arbitrary color/tone/
/// orientation edits, returning RGBA8 + 256-bin R/G/B/Luma histogram with flag bit 3 (`is_hires`) set.
#[allow(dead_code, clippy::too_many_arguments)]
pub fn render_fine_proxy_binary(
    proxy: &Frame10,
    film: FilmType,
    adjust: Adjust,
    frontier: FrontierParams,
    roll_base: Option<RollBaseDensity>,
    neutral: bool,
    mag_rate_pct: u16,
    had_ir: bool,
) -> Vec<u8> {
    render_fine_proxy_binary_with_unit(
        proxy,
        film,
        adjust,
        frontier,
        roll_base,
        neutral,
        mag_rate_pct,
        had_ir,
        None,
    )
}

#[allow(clippy::too_many_arguments)]
pub fn render_fine_proxy_binary_with_unit(
    proxy: &Frame10,
    film: FilmType,
    adjust: Adjust,
    frontier: FrontierParams,
    roll_base: Option<RollBaseDensity>,
    neutral: bool,
    mag_rate_pct: u16,
    had_ir: bool,
    unit_nega: Option<sp500_core::render::NegaInputProfile>,
) -> Vec<u8> {
    render_fine_proxy_binary_with_unit_and_tables(
        proxy,
        film,
        adjust,
        frontier,
        roll_base,
        neutral,
        mag_rate_pct,
        had_ir,
        unit_nega,
        None,
    )
}

#[allow(clippy::too_many_arguments)]
pub fn render_fine_proxy_binary_with_unit_and_tables(
    proxy: &Frame10,
    film: FilmType,
    adjust: Adjust,
    frontier: FrontierParams,
    roll_base: Option<RollBaseDensity>,
    neutral: bool,
    mag_rate_pct: u16,
    had_ir: bool,
    unit_nega: Option<sp500_core::render::NegaInputProfile>,
    frontier_tables: Option<std::sync::Arc<sp500_core::frontier_tables::FrontierTables>>,
) -> Vec<u8> {
    let (eff_adj, eff_fp) = if neutral {
        let mut base = FrontierParams::default();
        if film == FilmType::ColorPos {
            base.film_channel = FilmChannel::Slide;
            base.skin_weight = false;
            base.green_shift = false;
            base.over_under = ExposureCorrection::Off;
        }
        base.orientation = frontier.orientation;
        (Adjust::default(), base)
    } else {
        (adjust, frontier)
    };
    let is_bw = film == FilmType::BwNeg || matches!(eff_fp.monotone, MonotoneMode::Bw);
    let r = export::renderer_for_with_base_mag_unit_and_tables(
        film,
        eff_adj,
        eff_fp,
        roll_base,
        mag_rate_pct,
        unit_nega,
        frontier_tables,
    );
    let (out_w, out_h, px16) = r.render_with_dims(proxy);

    let n = out_w * out_h;
    let mut hist_r = [0u32; 256];
    let mut hist_g = [0u32; 256];
    let mut hist_b = [0u32; 256];
    let mut hist_y = [0u32; 256];
    let mut clip_shadow = 0u32;
    let mut clip_highlight = 0u32;

    let mut out = Vec::with_capacity(HEADER_BYTES + HIST_BYTES + n * 4);
    out.resize(HEADER_BYTES + HIST_BYTES, 0);

    for p in px16.chunks_exact(3) {
        let r = (p[0] >> 8) as u8;
        let g = (p[1] >> 8) as u8;
        let b = (p[2] >> 8) as u8;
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

    let flags: u32 = u32::from(had_ir)
        | (u32::from(neutral) << 1)
        | (u32::from(is_bw) << 2)
        | (1u32 << 3);

    out[0..4].copy_from_slice(&(out_w as u32).to_le_bytes());
    out[4..8].copy_from_slice(&(out_h as u32).to_le_bytes());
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
