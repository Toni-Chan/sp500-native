//! Fast 10-bit Frame10 rendering + 256-bin RGB/Luminance histogram generation
//! packed into a compact binary payload for zero-overhead Tauri IPC transfer.
//!
//! Binary layout (all integers little-endian):
//!   [0..4]     width: u32
//!   [4..8]     height: u32
//!   [8..12]    flags: u32 (bit 0 = has_ir, bit 1 = is_neutral, bit 2 = is_bw)
//!   [12..16]   clip_shadow: u32 (pixels with any RGB channel == 0)
//!   [16..20]   clip_highlight: u32 (pixels with any RGB channel == 255)
//!   [20..24]   reserved: u32 (0)
//!   [24..1048] hist_r[256]: u32
//!   [1048..2072] hist_g[256]: u32
//!   [2072..3096] hist_b[256]: u32
//!   [3096..4120] hist_luma[256]: u32
//!   [4120..]   rgba8 pixels (width * height * 4 bytes)

use serde::{Deserialize, Serialize};
use sp500_core::export;
use sp500_core::packed::Frame10;
use sp500_core::render::{Adjust, Renderer};
use sp500_core::scanflow::FilmType;

pub const HEADER_BYTES: usize = 24;
pub const HIST_BYTES: usize = 4 * 256 * 4;

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
pub struct AdjustDto {
    pub c: i8,
    pub m: i8,
    pub y: i8,
    pub d: i8,
}

impl From<Adjust> for AdjustDto {
    fn from(a: Adjust) -> Self {
        Self { c: a.c, m: a.m, y: a.y, d: a.d }
    }
}

impl From<AdjustDto> for Adjust {
    fn from(a: AdjustDto) -> Self {
        Adjust::new(a.c as i32, a.m as i32, a.y as i32, a.d as i32)
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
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

/// Render a 10-bit prescan frame to RGBA8 + 256-bin R/G/B/Luma histogram.
/// Matches `sp500_core::export::write_frame` pixel-for-pixel, including B&W monochrome.
pub fn render_binary(frame: &Frame10, film: FilmType, adjust: Adjust, neutral: bool) -> Vec<u8> {
    let eff = if neutral { Adjust::default() } else { adjust };
    let mut px16 = export::renderer_for(film, eff).render(frame);
    let is_bw = film == FilmType::BwNeg;
    if is_bw {
        for p in px16.chunks_exact_mut(3) {
            let y = ((p[0] as u32 * 3 + p[1] as u32 * 6 + p[2] as u32) / 10) as u16;
            p.fill(y);
        }
    }

    let n = frame.w * frame.h;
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

    let mut flags = 0u32;
    if frame.ir.is_some() {
        flags |= 1;
    }
    if neutral {
        flags |= 2;
    }
    if is_bw {
        flags |= 4;
    }

    out[0..4].copy_from_slice(&(frame.w as u32).to_le_bytes());
    out[4..8].copy_from_slice(&(frame.h as u32).to_le_bytes());
    out[8..12].copy_from_slice(&flags.to_le_bytes());
    out[12..16].copy_from_slice(&clip_shadow.to_le_bytes());
    out[16..20].copy_from_slice(&clip_highlight.to_le_bytes());
    out[20..24].copy_from_slice(&0u32.to_le_bytes());

    let mut off = HEADER_BYTES;
    for hist in [&hist_r, &hist_g, &hist_b, &hist_y] {
        for &bin in hist {
            out[off..off + 4].copy_from_slice(&bin.to_le_bytes());
            off += 4;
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
        let f = MockScanner::synthetic_negative(60, 40, 2);
        let buf = render_binary(&f, FilmType::ColorNeg, Adjust::new(2, -1, 1, 0), false);
        assert_eq!(buf.len(), HEADER_BYTES + HIST_BYTES + 60 * 40 * 4);
        assert_eq!(u32::from_le_bytes(buf[0..4].try_into().unwrap()), 60);
        assert_eq!(u32::from_le_bytes(buf[4..8].try_into().unwrap()), 40);
        assert_eq!(u32::from_le_bytes(buf[8..12].try_into().unwrap()) & 1, 1);

        let r_sum: u32 = (0..256)
            .map(|i| u32::from_le_bytes(buf[HEADER_BYTES + i * 4..HEADER_BYTES + (i + 1) * 4].try_into().unwrap()))
            .sum();
        assert_eq!(r_sum, 60 * 40);
    }

    #[test]
    fn bw_film_produces_equal_rgb_channels() {
        let f = MockScanner::synthetic_negative(30, 20, 1);
        let buf = render_binary(&f, FilmType::BwNeg, Adjust::default(), false);
        let px = &buf[HEADER_BYTES + HIST_BYTES..];
        for p in px.chunks_exact(4) {
            assert_eq!(p[0], p[1]);
            assert_eq!(p[1], p[2]);
            assert_eq!(p[3], 255);
        }
    }
}
