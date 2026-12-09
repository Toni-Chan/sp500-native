//! Raw-data decoder stub.
//!
//! What is known:
//! * Host-side frames handled by ScanMain are 16-bit x 3 channels carrying 12-bit values. [CODE] (findings SCANMAIN_DENSITY.md)
//! * The GIA DSP log LUT (dsp25): `out = clamp(round(-1024*log10(n) + 4623.21), 0, 4095)`, 12-bit,
//!   i.e. density-like code (1024 codes per decade). [CODE] (findings FIRMWARE_CBF.md)
//! * Wire byte order of image blocks and whether the block is linear or log is UNKNOWN; the
//!   PPC is big-endian, so BE is assumed. [ESTIMATE] Verify on hardware (docs/ARCHITECTURE.md step H5).
use crate::{Error, Result};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ByteOrder { Big, Little }

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Layout { /// RGBRGB... [ESTIMATE] default
    Interleaved, /// RRR..GGG..BBB.. [ESTIMATE]
    Planar }

#[derive(Clone, Debug)]
pub struct RawFrame { pub w: usize, pub h: usize, /// interleaved RGB, 16-bit
    pub rgb: Vec<u16> }

pub const DSP_LOG_K: f64 = 1024.0;
pub const DSP_LOG_OFFSET: f64 = 4623.21;

/// Forward DSP log LUT (linear count n>=1 -> 12-bit log code). [CODE]
pub fn dsp_log(n: u32) -> u16 {
    if n == 0 { return 4095; }
    let v = (-DSP_LOG_K * (n as f64).log10() + DSP_LOG_OFFSET).round();
    v.clamp(0.0, 4095.0) as u16
}
/// Inverse of `dsp_log` (12-bit log code -> linear count, float). Exact up to rounding. [CODE-derived]
pub fn dsp_log_inv(code: u16) -> f64 { 10f64.powf((DSP_LOG_OFFSET - code as f64) / DSP_LOG_K) }

pub fn unpack(buf: &[u8], w: usize, h: usize, order: ByteOrder, layout: Layout, mask12: bool) -> Result<RawFrame> {
    let n = w * h * 3;
    if buf.len() < n * 2 { return Err(Error::Short { need: n * 2, got: buf.len() }); }
    let rd = |i: usize| { let b = [buf[2 * i], buf[2 * i + 1]]; match order { ByteOrder::Big => u16::from_be_bytes(b), ByteOrder::Little => u16::from_le_bytes(b) } };
    let mut rgb = vec![0u16; n];
    for p in 0..w * h { for c in 0..3 {
        let src = match layout { Layout::Interleaved => p * 3 + c, Layout::Planar => c * w * h + p };
        let v = rd(src);
        rgb[p * 3 + c] = if mask12 { v & 0x0fff } else { v };
    }}
    Ok(RawFrame { w, h, rgb })
}

/// Scale 12-bit codes to full 16-bit range (x16 + x>>8) for export, keeping linearity. [ESTIMATE] choice
pub fn to_u16_full(v12: u16) -> u16 { (v12 << 4) | (v12 >> 8) }

/// Dark/white (shading) correction per pixel: (raw - dark) / (white - dark) * target. [ESTIMATE] standard flat-field;
/// fw does its own dark (GIA 0x40B/0x40E) and bright (0x40C/0x40F) correction on-device.
pub fn flat_field(raw: &[u16], dark: &[u16], white: &[u16], target: f32) -> Vec<u16> {
    raw.iter().zip(dark).zip(white).map(|((&r, &d), &w)| {
        let den = (w as f32 - d as f32).max(1.0);
        ((r as f32 - d as f32).max(0.0) / den * target).clamp(0.0, 65535.0) as u16
    }).collect()
}
