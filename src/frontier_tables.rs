//! Optional runtime loader for official Fujifilm Frontier S2 lookup tables.
//!
//! No proprietary Fujifilm binary files are shipped in this repository. When a user supplies
//! extracted Frontier S2 data files on disk (via `FrontierTables::load_from_dir`,
//! `FrontierTables::import_from_dir`, or `SP500_FRONTIER_DATA_DIR`), `SimplePositive` uses
//! the exact official tables for `FILM_END`, `UNDER_OVER`, `NegaAeParam` AE, `CONTRAST`,
//! `HYPER_TONE`, `STDTONE`, `COLOR3D`, and `FS3D_PD2Srgb`.
//! When absent or disabled, every stage falls back cleanly to the clean-room analytic models
//! in `render.rs`.
//!
//! Binary layouts verified from disassembly and extracted VM files [CODE]+[DATA]:
//! - `ColorData.dat` (`0x13C880` bytes):
//!   - `STDTONE` Set A at `0x404`: 3 x 1024 `u16` LE (10-bit PD codes `0..=1023`).
//!   - `COLOR3D` Set A at `0xDC04`: 3 axis headers (stride `0x44`: `i32` count=32 + 32 `u16` nodes),
//!     followed at `+0xCC` by `32 x 32 x 32 x 3` `u16` LE (10-bit PD codes `0..=1023`).
//! - `FS3D_PD2Srgb.prf` (FFPF profile, `>= 216020` bytes):
//!   - 3 axis headers at `0xBC` (stride `0x46`: `u32` count=33 + 33 `u16` nodes `0, 32, ..., 992, 1020`),
//!     followed at `0x18E` by `33 x 33 x 33 x 3` `u16` LE (8-bit sRGB `0..=255`).
//! - `NegaRefParam.dat` (`>= 0x228A` bytes; full `0x8498+` bytes):
//!   - `FILM_END` slope bounds at `0x20..0x2C`: max `[1126, 1024, 1178]`, min `[870, 1024, 922]`.
//!   - `FILM_END` roll-length slope weight table at `0x4A`: 32 `i16` LE (`0..=100`).
//!   - `UNDER_OVER` base curve at `0x8A`: 4096 `i16` LE (`0..=4095`).
//!   - `CONTRAST` k-table at `0x208A`: 256 `i16` LE (`1000..=1333`).
//!   - `AE` 8x8x8 colour-bin weight table at `0x228A`: 1024 `i16` LE.
//!   - `FILM_END` regression trust ramp at `0x328A`: 300 `i16` LE (`0..=100`).
//!   - `FILM_END` conditional-bin weight table at `0x3992`: 256 `i16` LE.
//!   - `AE` spatial weight table at `0x3B92`: 100 `i16` LE.
//!   - `HYPER_TONE` auto targets at `0x7C90`: 4 `i16` LE (`sd_target=272, hl_target=760, sd_margin=0, hl_margin=30`).
//!   - `HYPER_TONE` auto base table at `0x7C98`: 1024 `i16` LE (`+1020 .. 0(@478) .. -1280`).
//! - `NegaAeParam.dat` (`34,872` bytes):
//!   - Two prototype/linear-regressor banks at `0x08` (Bank 0: 52 feat, 5 protos, 6 hidden) and
//!     `0x3F70` (Bank 1: 52 feat, 3 protos, 4 hidden; stride `0x3F68`).

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

pub const COLORDATA_SIZE: usize = 0x13C880;
pub const STDT_A_OFFSET: usize = 0x404;
pub const COLOR3D_A_OFFSET: usize = 0xDC04;
pub const COLOR3D_AXIS_STRIDE: usize = 0x44;
pub const COLOR3D_DATA_OFFSET: usize = 0xCC;

pub const FS3D_AXIS_OFFSET: usize = 0xBC;
pub const FS3D_AXIS_STRIDE: usize = 0x46;
pub const FS3D_DATA_OFFSET: usize = 0x18E;

pub const NEGAREF_SLOPE_BOUNDS_OFFSET: usize = 0x20;
pub const NEGAREF_ROLL_WEIGHT_OFFSET: usize = 0x4A;
pub const NEGAREF_UNDEROVER_OFFSET: usize = 0x8A;
pub const NEGAREF_CONTRAST_OFFSET: usize = 0x208A;
pub const NEGAREF_AE_BIN_WEIGHT_OFFSET: usize = 0x228A;
pub const NEGAREF_FILMEND_TRUST_OFFSET: usize = 0x328A;
pub const NEGAREF_FILMEND_BIN_WEIGHT_OFFSET: usize = 0x3992;
pub const NEGAREF_AE_SPATIAL_WEIGHT_OFFSET: usize = 0x3B92;
pub const NEGAREF_HYPERTONE_TARGETS_OFFSET: usize = 0x7C90;
pub const NEGAREF_HYPERTONE_BASE_OFFSET: usize = 0x7C98;
pub const NEGAREF_FULL_MIN_LEN: usize = NEGAREF_HYPERTONE_BASE_OFFSET + 1024 * 2;

pub const NEGAAE_BANK0_OFFSET: usize = 0x08;
pub const NEGAAE_BANK_STRIDE: usize = 0x3F68;
pub const NEGAAE_MIN_LEN: usize = NEGAAE_BANK0_OFFSET + 2 * NEGAAE_BANK_STRIDE;

pub const CANONICAL_COLORDATA: &str = "ColorData.dat";
pub const CANONICAL_FS3D: &str = "FS3D_PD2Srgb.prf";
pub const CANONICAL_NEGAREF: &str = "NegaRefParam.dat";
pub const CANONICAL_NEGAAE: &str = "NegaAeParam.dat";

const COLORDATA_CANDIDATES: &[&str] = &[
    "ColorData.dat",
    "Preference/Common/ColorData.dat",
    "Config/ImgSys/Profile/Preference/Common/ColorData.dat",
    "StgLayer/Config/ImgSys/Profile/Preference/Common/ColorData.dat",
    "Fujifilm/StgLayer/Config/ImgSys/Profile/Preference/Common/ColorData.dat",
];

const FS3D_CANDIDATES: &[&str] = &[
    "FS3D_PD2Srgb.prf",
    "FS3D_PD2Srgb.prf.dec",
    "Profiles/Output/FS3D_PD2Srgb.prf",
    "Config/ImgSys/Profile/Profiles/Output/FS3D_PD2Srgb.prf",
    "StgLayer/Config/ImgSys/Profile/Profiles/Output/FS3D_PD2Srgb.prf",
    "Fujifilm/StgLayer/Config/ImgSys/Profile/Profiles/Output/FS3D_PD2Srgb.prf",
];

const NEGAREF_CANDIDATES: &[&str] = &[
    "NegaRefParam.dat",
    "Setup/Scnrng/NegaRefParam.dat",
    "Config/ImgSys/Profile/Setup/Scnrng/NegaRefParam.dat",
    "StgLayer/Config/ImgSys/Profile/Setup/Scnrng/NegaRefParam.dat",
    "Fujifilm/StgLayer/Config/ImgSys/Profile/Setup/Scnrng/NegaRefParam.dat",
];

const NEGAAE_CANDIDATES: &[&str] = &[
    "NegaAeParam.dat",
    "Setup/Scnrng/NegaAeParam.dat",
    "Config/ImgSys/Profile/Setup/Scnrng/NegaAeParam.dat",
    "StgLayer/Config/ImgSys/Profile/Setup/Scnrng/NegaAeParam.dat",
    "Fujifilm/StgLayer/Config/ImgSys/Profile/Setup/Scnrng/NegaAeParam.dat",
];

/// Summary of which official Frontier S2 lookup files are currently loaded.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct FrontierTablesSummary {
    pub has_colordata: bool,
    pub has_fs3d: bool,
    pub has_negaref: bool,
    pub has_negaae: bool,
    pub loaded_count: usize,
}

/// One bank of Fuji's `NegaAeParam.dat` 52-feature prototype + linear regressor model [CODE]+[DATA].
#[derive(Debug, Clone)]
pub struct NegaAeBank {
    pub n_feat: usize,
    pub n_proto: usize,
    pub n_hidden: usize,
    pub feat_idx: [usize; 52],
    pub means: [f64; 52],
    pub scales: [f64; 52],
    /// Hidden projection weights `[52][n_hidden]`.
    pub w_hid: Vec<Vec<f64>>,
    /// Prototype centers in hidden space `[n_proto][n_hidden]`.
    pub centers: Vec<Vec<f64>>,
    /// Per-prototype linear output weights `[n_proto][52]`.
    pub w_out: Vec<[f64; 52]>,
    /// Per-prototype output biases `[n_proto]`.
    pub biases: Vec<f64>,
}

impl NegaAeBank {
    fn parse(bytes: &[u8], base: usize) -> Result<Self, String> {
        if bytes.len() < base + NEGAAE_BANK_STRIDE {
            return Err(format!("NegaAeParam.dat too short for bank at 0x{base:x}"));
        }
        let read_i32 = |off: usize| i32::from_le_bytes([bytes[off], bytes[off + 1], bytes[off + 2], bytes[off + 3]]);
        let read_f64 = |off: usize| {
            f64::from_le_bytes([
                bytes[off], bytes[off + 1], bytes[off + 2], bytes[off + 3],
                bytes[off + 4], bytes[off + 5], bytes[off + 6], bytes[off + 7],
            ])
        };

        let n_feat = read_i32(base).clamp(1, 52) as usize;
        let n_proto = read_i32(base + 4).clamp(1, 7) as usize;
        let n_hidden = read_i32(base + 8).clamp(1, 10) as usize;

        let mut feat_idx = [0usize; 52];
        for i in 0..52 {
            feat_idx[i] = read_i32(base + 12 + i * 4).clamp(0, 51) as usize;
        }
        let mut means = [0.0f64; 52];
        let mut scales = [1.0f64; 52];
        for i in 0..52 {
            means[i] = read_f64(base + 0x1A0 + i * 8);
            scales[i] = read_f64(base + 0x4C0 + i * 8);
        }
        let mut w_hid = vec![vec![0.0f64; n_hidden]; 52];
        for i in 0..52 {
            let off = base + 0x7E0 + i * 0x50;
            for h in 0..n_hidden {
                w_hid[i][h] = read_f64(off + h * 8);
            }
        }
        let mut centers = vec![vec![0.0f64; n_hidden]; n_proto];
        for p in 0..n_proto {
            let off = base + 0x2720 + p * 0x38;
            for h in 0..n_hidden {
                centers[p][h] = read_f64(off + h * 8);
            }
        }
        let mut w_out = vec![[0.0f64; 52]; n_proto];
        for i in 0..52 {
            let off = base + 0x2950 + i * 0x38;
            for p in 0..n_proto {
                w_out[p][i] = read_f64(off + p * 8);
            }
        }
        let mut biases = vec![0.0f64; n_proto];
        for p in 0..n_proto {
            biases[p] = read_f64(base + 0x3F30 + p * 8);
        }

        Ok(Self {
            n_feat,
            n_proto,
            n_hidden,
            feat_idx,
            means,
            scales,
            w_hid,
            centers,
            w_out,
            biases,
        })
    }
}

#[derive(Debug, Clone)]
pub struct Lut3D<const N: usize> {
    pub nodes: [f32; N],
    /// Flattened `[r][g][b][c]` with index `((r * N + g) * N + b) * 3 + c`.
    pub data: Vec<f32>,
}

impl<const N: usize> Lut3D<N> {
    /// Trilinear interpolation on 10-bit PD coordinates.
    #[inline]
    pub fn eval(&self, r: f32, g: f32, b: f32) -> [f32; 3] {
        let (i0, f0) = axis_index(&self.nodes, r);
        let (i1, f1) = axis_index(&self.nodes, g);
        let (i2, f2) = axis_index(&self.nodes, b);

        let w00 = (1.0 - f0) * (1.0 - f1);
        let w01 = (1.0 - f0) * f1;
        let w10 = f0 * (1.0 - f1);
        let w11 = f0 * f1;

        let idx = |a: usize, b: usize, c: usize| -> usize { ((a * N + b) * N + c) * 3 };
        let c000 = idx(i0, i1, i2);
        let c001 = idx(i0, i1, i2 + 1);
        let c010 = idx(i0, i1 + 1, i2);
        let c011 = idx(i0, i1 + 1, i2 + 1);
        let c100 = idx(i0 + 1, i1, i2);
        let c101 = idx(i0 + 1, i1, i2 + 1);
        let c110 = idx(i0 + 1, i1 + 1, i2);
        let c111 = idx(i0 + 1, i1 + 1, i2 + 1);

        let mut out = [0.0f32; 3];
        let d = &self.data;
        let m2 = 1.0 - f2;
        for ch in 0..3 {
            let v00 = d[c000 + ch] * m2 + d[c001 + ch] * f2;
            let v01 = d[c010 + ch] * m2 + d[c011 + ch] * f2;
            let v10 = d[c100 + ch] * m2 + d[c101 + ch] * f2;
            let v11 = d[c110 + ch] * m2 + d[c111 + ch] * f2;
            out[ch] = v00 * w00 + v01 * w01 + v10 * w10 + v11 * w11;
        }
        out
    }
}

#[inline]
fn axis_index<const N: usize>(nodes: &[f32; N], x: f32) -> (usize, f32) {
    let x = x.clamp(nodes[0], nodes[N - 1]);
    let mut lo = 0usize;
    let mut hi = N;
    while lo < hi {
        let mid = (lo + hi) / 2;
        if nodes[mid] <= x {
            lo = mid + 1;
        } else {
            hi = mid;
        }
    }
    let idx = lo.saturating_sub(1).min(N - 2);
    let span = (nodes[idx + 1] - nodes[idx]).max(1e-6);
    let f = ((x - nodes[idx]) / span).clamp(0.0, 1.0);
    (idx, f)
}

#[derive(Debug, Clone, Default)]
pub struct FrontierTables {
    /// Stage 21 `STDTONE` Set A (`ColorData.dat +0x404`): 3 x 1024 10-bit PD codes (`0..=1023`).
    pub stdtone: Option<Box<[[f32; 1024]; 3]>>,
    /// Stage 23 `COLOR3D` Set A (`ColorData.dat +0xDC04`): 32^3 LUT in 10-bit PD codes (`0..=1023`).
    pub color3d: Option<Lut3D<32>>,
    /// Stage 25 `FS3D_PD2Srgb.prf`: 33^3 LUT from 10-bit PD (`0..=1020`) to normalized sRGB `0..=1`.
    pub fs3d: Option<Lut3D<33>>,
    /// Stage 3 `UNDER_OVER` base curve (`NegaRefParam.dat +0x8A`): 4096 12-bit codes (`0..=4095`).
    pub under_over: Option<Box<[i16; 4096]>>,
    /// Stage 7 `CONTRAST` k-table (`NegaRefParam.dat +0x208A`): 256 values (`1000..=1333`).
    pub contrast_k: Option<[i16; 256]>,
    /// `FILM_END` slope bounds (`NegaRefParam.dat +0x20..+0x2C`): `(max[3], min[3])` in 1024-scaled units.
    pub film_end_slope_bounds: Option<([i16; 3], [i16; 3])>,
    /// `FILM_END` roll-length slope weight table (`NegaRefParam.dat +0x4A`): 32 values `0..=100`.
    pub roll_slope_weight: Option<[i16; 32]>,
    /// `AE` 8x8x8 colour-bin weight table (`NegaRefParam.dat +0x228A`): 1024 values.
    pub ae_bin_weight: Option<Box<[i16; 1024]>>,
    /// `FILM_END` regression trust ramp (`NegaRefParam.dat +0x328A`): 300 values `0..=100`.
    pub film_end_trust: Option<[i16; 300]>,
    /// `FILM_END` conditional-bin weight table (`NegaRefParam.dat +0x3992`): 256 values.
    pub film_end_bin_weight: Option<[i16; 256]>,
    /// `AE` spatial weight table (`NegaRefParam.dat +0x3B92`): 100 values.
    pub ae_spatial_weight: Option<[i16; 100]>,
    /// `HYPER_TONE` auto targets (`NegaRefParam.dat +0x7C90`): `[sd_target, hl_target, sd_margin, hl_margin]`.
    pub hypertone_targets: Option<[i16; 4]>,
    /// `HYPER_TONE` auto base LUT (`NegaRefParam.dat +0x7C98`): 1024 values (`+1020 .. 0(@478) .. -1280`).
    pub hypertone_base: Option<Box<[i16; 1024]>>,
    /// `NegaAeParam.dat` 52-feature 2-bank auto-exposure prototype model.
    pub nega_ae: Option<Box<[NegaAeBank; 2]>>,
}

fn find_candidate(dir: &Path, rel_candidates: &[&str]) -> Option<PathBuf> {
    for rel in rel_candidates {
        let p = dir.join(rel);
        if p.is_file() {
            return Some(p);
        }
    }
    None
}

impl FrontierTables {
    pub fn summary(&self) -> FrontierTablesSummary {
        let has_colordata = self.stdtone.is_some() && self.color3d.is_some();
        let has_fs3d = self.fs3d.is_some();
        let has_negaref = self.under_over.is_some() || self.contrast_k.is_some() || self.hypertone_base.is_some();
        let has_negaae = self.nega_ae.is_some();
        let loaded_count = usize::from(has_colordata)
            + usize::from(has_fs3d)
            + usize::from(has_negaref)
            + usize::from(has_negaae);
        FrontierTablesSummary {
            has_colordata,
            has_fs3d,
            has_negaref,
            has_negaae,
            loaded_count,
        }
    }

    pub fn is_empty(&self) -> bool {
        self.stdtone.is_none()
            && self.color3d.is_none()
            && self.fs3d.is_none()
            && self.under_over.is_none()
            && self.contrast_k.is_none()
            && self.nega_ae.is_none()
            && self.hypertone_base.is_none()
    }

    pub fn load_colordata_bytes(&mut self, bytes: &[u8]) -> Result<(), String> {
        if bytes.len() != COLORDATA_SIZE {
            return Err(format!(
                "ColorData.dat size mismatch: got {}, expected {}",
                bytes.len(),
                COLORDATA_SIZE
            ));
        }
        let mut st = Box::new([[0.0f32; 1024]; 3]);
        for ch in 0..3 {
            for i in 0..1024 {
                let off = STDT_A_OFFSET + (ch * 1024 + i) * 2;
                st[ch][i] = u16::from_le_bytes([bytes[off], bytes[off + 1]]) as f32;
            }
        }
        self.stdtone = Some(st);

        let mut nodes = [0.0f32; 32];
        for ax in 0..3 {
            let base = COLOR3D_A_OFFSET + ax * COLOR3D_AXIS_STRIDE;
            let n = i32::from_le_bytes([bytes[base], bytes[base + 1], bytes[base + 2], bytes[base + 3]]);
            if n != 32 {
                return Err(format!("COLOR3D axis {ax} count={n}, expected 32"));
            }
            for i in 0..32 {
                let off = base + 4 + i * 2;
                let v = u16::from_le_bytes([bytes[off], bytes[off + 1]]) as f32;
                if ax == 0 {
                    nodes[i] = v;
                } else if (nodes[i] - v).abs() > 1e-3 {
                    return Err(format!("COLOR3D axis {ax} nodes differ from axis 0"));
                }
            }
        }
        let count = 32 * 32 * 32 * 3;
        let mut data = Vec::with_capacity(count);
        let data_base = COLOR3D_A_OFFSET + COLOR3D_DATA_OFFSET;
        for i in 0..count {
            let off = data_base + i * 2;
            data.push(u16::from_le_bytes([bytes[off], bytes[off + 1]]) as f32);
        }
        self.color3d = Some(Lut3D { nodes, data });
        Ok(())
    }

    pub fn load_fs3d_bytes(&mut self, bytes: &[u8]) -> Result<(), String> {
        let count = 33 * 33 * 33 * 3;
        let min_len = FS3D_DATA_OFFSET + count * 2;
        if bytes.len() < min_len || &bytes[0..4] != b"FFPF" {
            return Err(format!("Invalid FS3D_PD2Srgb.prf (len={})", bytes.len()));
        }
        let mut nodes = [0.0f32; 33];
        for ax in 0..3 {
            let base = FS3D_AXIS_OFFSET + ax * FS3D_AXIS_STRIDE;
            let n = u32::from_le_bytes([bytes[base], bytes[base + 1], bytes[base + 2], bytes[base + 3]]);
            if n != 33 {
                return Err(format!("FS3D axis {ax} count={n}, expected 33"));
            }
            for i in 0..33 {
                let off = base + 4 + i * 2;
                let v = u16::from_le_bytes([bytes[off], bytes[off + 1]]) as f32;
                if ax == 0 {
                    nodes[i] = v;
                } else if (nodes[i] - v).abs() > 1e-3 {
                    return Err(format!("FS3D axis {ax} nodes differ from axis 0"));
                }
            }
        }
        let mut data = Vec::with_capacity(count);
        for i in 0..count {
            let off = FS3D_DATA_OFFSET + i * 2;
            let v = u16::from_le_bytes([bytes[off], bytes[off + 1]]) as f32;
            data.push((v / 255.0).clamp(0.0, 1.0));
        }
        self.fs3d = Some(Lut3D { nodes, data });
        Ok(())
    }

    pub fn load_negaref_bytes(&mut self, bytes: &[u8]) -> Result<(), String> {
        let min_len = NEGAREF_CONTRAST_OFFSET + 256 * 2;
        if bytes.len() < min_len {
            return Err(format!("NegaRefParam.dat too short: {}", bytes.len()));
        }
        let read_i16 = |off: usize| i16::from_le_bytes([bytes[off], bytes[off + 1]]);

        let smax = [
            read_i16(NEGAREF_SLOPE_BOUNDS_OFFSET),
            read_i16(NEGAREF_SLOPE_BOUNDS_OFFSET + 2),
            read_i16(NEGAREF_SLOPE_BOUNDS_OFFSET + 4),
        ];
        let smin = [
            read_i16(NEGAREF_SLOPE_BOUNDS_OFFSET + 6),
            read_i16(NEGAREF_SLOPE_BOUNDS_OFFSET + 8),
            read_i16(NEGAREF_SLOPE_BOUNDS_OFFSET + 10),
        ];
        self.film_end_slope_bounds = Some((smax, smin));

        let mut rw = [0i16; 32];
        for i in 0..32 {
            rw[i] = read_i16(NEGAREF_ROLL_WEIGHT_OFFSET + i * 2);
        }
        self.roll_slope_weight = Some(rw);

        let mut uo = Box::new([0i16; 4096]);
        for i in 0..4096 {
            uo[i] = read_i16(NEGAREF_UNDEROVER_OFFSET + i * 2);
        }
        let mut ck = [1000i16; 256];
        for i in 0..256 {
            ck[i] = read_i16(NEGAREF_CONTRAST_OFFSET + i * 2);
        }
        self.under_over = Some(uo);
        self.contrast_k = Some(ck);

        if bytes.len() >= NEGAREF_FULL_MIN_LEN {
            let mut bw = Box::new([0i16; 1024]);
            for i in 0..1024 {
                bw[i] = read_i16(NEGAREF_AE_BIN_WEIGHT_OFFSET + i * 2);
            }
            self.ae_bin_weight = Some(bw);

            let mut tr = [0i16; 300];
            for i in 0..300 {
                tr[i] = read_i16(NEGAREF_FILMEND_TRUST_OFFSET + i * 2);
            }
            self.film_end_trust = Some(tr);

            let mut fbw = [0i16; 256];
            for i in 0..256 {
                fbw[i] = read_i16(NEGAREF_FILMEND_BIN_WEIGHT_OFFSET + i * 2);
            }
            self.film_end_bin_weight = Some(fbw);

            let mut sw = [0i16; 100];
            for i in 0..100 {
                sw[i] = read_i16(NEGAREF_AE_SPATIAL_WEIGHT_OFFSET + i * 2);
            }
            self.ae_spatial_weight = Some(sw);

            let targets = [
                read_i16(NEGAREF_HYPERTONE_TARGETS_OFFSET),
                read_i16(NEGAREF_HYPERTONE_TARGETS_OFFSET + 2),
                read_i16(NEGAREF_HYPERTONE_TARGETS_OFFSET + 4),
                read_i16(NEGAREF_HYPERTONE_TARGETS_OFFSET + 6),
            ];
            self.hypertone_targets = Some(targets);

            let mut htb = Box::new([0i16; 1024]);
            for i in 0..1024 {
                htb[i] = read_i16(NEGAREF_HYPERTONE_BASE_OFFSET + i * 2);
            }
            self.hypertone_base = Some(htb);
        }
        Ok(())
    }

    pub fn load_negaae_bytes(&mut self, bytes: &[u8]) -> Result<(), String> {
        if bytes.len() < NEGAAE_MIN_LEN {
            return Err(format!("NegaAeParam.dat too short: {}", bytes.len()));
        }
        let bank0 = NegaAeBank::parse(bytes, NEGAAE_BANK0_OFFSET)?;
        let bank1 = NegaAeBank::parse(bytes, NEGAAE_BANK0_OFFSET + NEGAAE_BANK_STRIDE)?;
        self.nega_ae = Some(Box::new([bank0, bank1]));
        Ok(())
    }

    /// Load any available Frontier S2 data files from `dir` (supports a flat directory,
    /// `Profile/`, `StgLayer/`, or `Fujifilm/` tree).
    pub fn load_from_dir(dir: &Path) -> Self {
        let mut tables = Self::default();
        if let Some(p) = find_candidate(dir, COLORDATA_CANDIDATES) {
            if let Ok(b) = fs::read(p) {
                let _ = tables.load_colordata_bytes(&b);
            }
        }
        if let Some(p) = find_candidate(dir, FS3D_CANDIDATES) {
            if let Ok(b) = fs::read(p) {
                let _ = tables.load_fs3d_bytes(&b);
            }
        }
        if let Some(p) = find_candidate(dir, NEGAREF_CANDIDATES) {
            if let Ok(b) = fs::read(p) {
                let _ = tables.load_negaref_bytes(&b);
            }
        }
        if let Some(p) = find_candidate(dir, NEGAAE_CANDIDATES) {
            if let Ok(b) = fs::read(p) {
                let _ = tables.load_negaae_bytes(&b);
            }
        }
        tables
    }

    /// Scan `src_dir` for valid uncompressed Frontier S2 profile files, validate each one before
    /// copying into `dst_dir` under canonical flat filenames, and return `(tables, copied_count)`.
    pub fn import_from_dir(src_dir: &Path, dst_dir: &Path) -> Result<(Self, usize), String> {
        if !src_dir.is_dir() {
            return Err(format!("Selected path is not a folder: {}", src_dir.display()));
        }
        let mut tables = Self::default();
        let mut validated: Vec<(&'static str, Vec<u8>)> = Vec::new();
        let mut errors: Vec<String> = Vec::new();

        if let Some(p) = find_candidate(src_dir, COLORDATA_CANDIDATES) {
            match fs::read(&p) {
                Ok(b) => match tables.load_colordata_bytes(&b) {
                    Ok(()) => validated.push((CANONICAL_COLORDATA, b)),
                    Err(e) => errors.push(e),
                },
                Err(e) => errors.push(format!("{}: {e}", p.display())),
            }
        }
        if let Some(p) = find_candidate(src_dir, FS3D_CANDIDATES) {
            match fs::read(&p) {
                Ok(b) => match tables.load_fs3d_bytes(&b) {
                    Ok(()) => validated.push((CANONICAL_FS3D, b)),
                    Err(e) => errors.push(format!("{e} (use the uncompressed StgLayer/Config/ImgSys/Profile copy, not CnvServer)")),
                },
                Err(e) => errors.push(format!("{}: {e}", p.display())),
            }
        }
        if let Some(p) = find_candidate(src_dir, NEGAREF_CANDIDATES) {
            match fs::read(&p) {
                Ok(b) => match tables.load_negaref_bytes(&b) {
                    Ok(()) => validated.push((CANONICAL_NEGAREF, b)),
                    Err(e) => errors.push(e),
                },
                Err(e) => errors.push(format!("{}: {e}", p.display())),
            }
        }
        if let Some(p) = find_candidate(src_dir, NEGAAE_CANDIDATES) {
            match fs::read(&p) {
                Ok(b) => match tables.load_negaae_bytes(&b) {
                    Ok(()) => validated.push((CANONICAL_NEGAAE, b)),
                    Err(e) => errors.push(e),
                },
                Err(e) => errors.push(format!("{}: {e}", p.display())),
            }
        }

        if validated.is_empty() {
            let detail = if errors.is_empty() {
                "No Frontier S2 profile files (ColorData.dat, FS3D_PD2Srgb.prf, NegaRefParam.dat, NegaAeParam.dat) found.".to_string()
            } else {
                format!("No valid Frontier S2 profile files found: {}", errors.join("; "))
            };
            return Err(detail);
        }

        fs::create_dir_all(dst_dir).map_err(|e| format!("Failed to create {}: {e}", dst_dir.display()))?;
        for (name, bytes) in &validated {
            let target = dst_dir.join(name);
            fs::write(&target, bytes).map_err(|e| format!("Failed to write {}: {e}", target.display()))?;
        }
        Ok((tables, validated.len()))
    }

    /// Remove the 4 canonical Frontier S2 profile files from `dir` if present.
    pub fn clear_dir(dir: &Path) -> std::io::Result<()> {
        for name in [
            CANONICAL_COLORDATA,
            CANONICAL_FS3D,
            CANONICAL_NEGAREF,
            CANONICAL_NEGAAE,
        ] {
            let p = dir.join(name);
            if p.exists() {
                fs::remove_file(p)?;
            }
        }
        Ok(())
    }

    /// Load tables configured via environment variables:
    /// - `SP500_FRONTIER_DATA_DIR`: directory containing any of `ColorData.dat`, `FS3D_PD2Srgb.prf`,
    ///   `NegaRefParam.dat`, `NegaAeParam.dat`
    /// - `SPEKTRAFILM_COLORDATA`: direct path to `ColorData.dat`
    /// - `SP500_FS3D_PRF`: direct path to `FS3D_PD2Srgb.prf`
    /// - `SP500_NEGAREF_DAT`: direct path to `NegaRefParam.dat`
    /// - `SP500_NEGAAE_DAT`: direct path to `NegaAeParam.dat`
    pub fn from_env() -> Option<Arc<Self>> {
        let mut tables = if let Ok(dir) = std::env::var("SP500_FRONTIER_DATA_DIR") {
            Self::load_from_dir(Path::new(&dir))
        } else {
            Self::default()
        };
        if let Ok(p) = std::env::var("SPEKTRAFILM_COLORDATA") {
            if let Ok(b) = fs::read(p) {
                let _ = tables.load_colordata_bytes(&b);
            }
        }
        if let Ok(p) = std::env::var("SP500_FS3D_PRF") {
            if let Ok(b) = fs::read(p) {
                let _ = tables.load_fs3d_bytes(&b);
            }
        }
        if let Ok(p) = std::env::var("SP500_NEGAREF_DAT") {
            if let Ok(b) = fs::read(p) {
                let _ = tables.load_negaref_bytes(&b);
            }
        }
        if let Ok(p) = std::env::var("SP500_NEGAAE_DAT") {
            if let Ok(b) = fs::read(p) {
                let _ = tables.load_negaae_bytes(&b);
            }
        }
        if tables.is_empty() {
            None
        } else {
            Some(Arc::new(tables))
        }
    }

    /// Evaluate official Stage 21 `STDTONE` Set A (10-bit PD `0..=1023` -> normalized `0..=1`).
    #[inline]
    pub fn eval_stdtone_pd(&self, ch: usize, d10: f32) -> Option<f32> {
        let st = self.stdtone.as_ref()?;
        let t = &st[ch.min(2)];
        let d = d10.clamp(0.0, 1023.0);
        let i0 = d.floor() as usize;
        let i1 = (i0 + 1).min(1023);
        let frac = d - i0 as f32;
        let code = t[i0] + (t[i1] - t[i0]) * frac;
        Some((code / 1023.0).clamp(0.0, 1.0))
    }

    /// Evaluate official Stage 23 `COLOR3D` Set A (normalized `0..=1` -> normalized `0..=1`).
    #[inline]
    pub fn eval_color3d_pd(&self, r: f32, g: f32, b: f32) -> Option<[f32; 3]> {
        let lut = self.color3d.as_ref()?;
        let out = lut.eval(
            (r * 1023.0).clamp(0.0, 1023.0),
            (g * 1023.0).clamp(0.0, 1023.0),
            (b * 1023.0).clamp(0.0, 1023.0),
        );
        Some([
            (out[0] / 1023.0).clamp(0.0, 1.0),
            (out[1] / 1023.0).clamp(0.0, 1.0),
            (out[2] / 1023.0).clamp(0.0, 1.0),
        ])
    }

    /// Evaluate official Stage 25 `FS3D_PD2Srgb` (normalized `0..=1` -> normalized sRGB `0..=1`).
    #[inline]
    pub fn eval_fs3d_srgb(&self, r: f32, g: f32, b: f32) -> Option<[f32; 3]> {
        let lut = self.fs3d.as_ref()?;
        let out = lut.eval(
            (r * 1023.0).clamp(0.0, 1023.0),
            (g * 1023.0).clamp(0.0, 1023.0),
            (b * 1023.0).clamp(0.0, 1023.0),
        );
        Some([
            out[0].clamp(0.0, 1.0),
            out[1].clamp(0.0, 1.0),
            out[2].clamp(0.0, 1.0),
        ])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn synthetic_negaref_bytes() -> Vec<u8> {
        let mut buf = vec![0u8; NEGAREF_FULL_MIN_LEN];
        let max_s: [i16; 3] = [1126, 1024, 1178];
        let min_s: [i16; 3] = [870, 1024, 922];
        for c in 0..3 {
            buf[NEGAREF_SLOPE_BOUNDS_OFFSET + c * 2..NEGAREF_SLOPE_BOUNDS_OFFSET + c * 2 + 2]
                .copy_from_slice(&max_s[c].to_le_bytes());
            buf[NEGAREF_SLOPE_BOUNDS_OFFSET + 6 + c * 2..NEGAREF_SLOPE_BOUNDS_OFFSET + 6 + c * 2 + 2]
                .copy_from_slice(&min_s[c].to_le_bytes());
        }
        buf
    }

    #[test]
    fn rejects_invalid_fs3d_magic_and_empty_import() {
        let mut t = FrontierTables::default();
        assert!(t.load_fs3d_bytes(&vec![0u8; FS3D_DATA_OFFSET + 33 * 33 * 33 * 3 * 2]).is_err());

        let base = std::env::temp_dir().join(format!("sp500-ft-empty-{}", std::process::id()));
        let src = base.join("src");
        let dst = base.join("dst");
        let _ = fs::remove_dir_all(&base);
        fs::create_dir_all(&src).unwrap();
        assert!(FrontierTables::import_from_dir(&src, &dst).is_err());
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn import_summary_and_clear_roundtrip() {
        let base = std::env::temp_dir().join(format!("sp500-ft-rt-{}", std::process::id()));
        let src = base.join("Fujifilm/StgLayer/Config/ImgSys/Profile/Setup/Scnrng");
        let dst = base.join("installed");
        let _ = fs::remove_dir_all(&base);
        fs::create_dir_all(&src).unwrap();
        fs::write(src.join("NegaRefParam.dat"), synthetic_negaref_bytes()).unwrap();
        fs::write(src.join("NegaAeParam.dat"), vec![0u8; NEGAAE_MIN_LEN]).unwrap();

        let (tables, count) = FrontierTables::import_from_dir(&base, &dst).expect("import ok");
        assert_eq!(count, 2);
        let s = tables.summary();
        assert!(!s.has_colordata);
        assert!(!s.has_fs3d);
        assert!(s.has_negaref);
        assert!(s.has_negaae);
        assert_eq!(s.loaded_count, 2);
        assert!(dst.join(CANONICAL_NEGAREF).is_file());
        assert!(dst.join(CANONICAL_NEGAAE).is_file());

        FrontierTables::clear_dir(&dst).expect("clear ok");
        assert!(!dst.join(CANONICAL_NEGAREF).exists());
        assert!(!dst.join(CANONICAL_NEGAAE).exists());
        assert!(FrontierTables::load_from_dir(&dst).is_empty());
        let _ = fs::remove_dir_all(&base);
    }
}
