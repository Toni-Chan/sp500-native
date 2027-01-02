//! Optional runtime loader for official Fujifilm Frontier S2 lookup tables.
//!
//! No proprietary Fujifilm binary files are shipped in this repository. When a user supplies
//! extracted Frontier S2 data files on disk (via `FrontierTables::load_from_dir` or
//! `SP500_FRONTIER_DATA_DIR` / `SPEKTRAFILM_COLORDATA`), `SimplePositive` uses the exact
//! official tables for `FILM_END`, `UNDER_OVER`, `NegaAeParam` AE, `CONTRAST`,
//! `HYPER_TONE`, `STDTONE`, `COLOR3D`, and `FS3D_PD2Srgb`.
//! When absent, every stage falls back to the clean-room analytic formulas in `render.rs`
//! and `frontier_setup.rs`.
//!
//! Binary layouts verified from disassembly and extracted VM files [CODE]+[DATA]:
//! - `ColorData.dat` (0x13C880 bytes):
//!   - `STDTONE` Set A at `0x404`: 3 x 1024 `u16` LE (10-bit PD codes `0..=1023`).
//!   - `COLOR3D` Set A at `0xDC04`: 3 axis headers (stride `0x44`: `i32` count=32 + 32 `u16` nodes),
//!     followed at `+0xCC` by `32 x 32 x 32 x 3` `u16` LE (10-bit PD codes `0..=1023`).
//! - `FS3D_PD2Srgb.prf` (FFPF profile, >= 216020 bytes):
//!   - 3 axis headers at `0xBC` (stride `0x46`: `u32` count=33 + 33 `u16` nodes `0, 32, ..., 992, 1020`),
//!     followed at `0x18E` by `33 x 33 x 33 x 3` `u16` LE (8-bit sRGB `0..=255`).
//! - `NegaRefParam.dat` (>= 0x228A bytes; full 0x8498+ bytes):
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
//! - `NegaAeParam.dat` (34,872 bytes):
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


pub const NEGAAWB_SIZE: usize = 6944;
pub const NEGAAWB_POOL_SIZE: usize = 200;

/// Fuji's `NegaAwbParam.dat` 25-feature / 6-prototype `GRAY_BALANCE` auto-WB model [CODE]+[DATA].
/// Binary layout verified from `FdiaSetup.dll!FUN_1001fcb8` (6,944 bytes).
#[derive(Debug, Clone)]
pub struct NegaAwbModel {
    pub feat_idx: [usize; 25],
    pub feat_mean: [f64; 25],
    pub feat_scale: [f64; 25],
    pub hidden: [[f64; 25]; 5],
    pub centres: [[f64; 5]; 6],
    pub u_idx: [Vec<usize>; 6],
    pub u_w: [Vec<f64>; 6],
    pub v_idx: [Vec<usize>; 6],
    pub v_w: [Vec<f64>; 6],
}

impl NegaAwbModel {
    pub fn parse(bytes: &[u8]) -> Result<Self, String> {
        if bytes.len() != NEGAAWB_SIZE {
            return Err(format!(
                "NegaAwbParam.dat size mismatch: got {}, expected {}",
                bytes.len(),
                NEGAAWB_SIZE
            ));
        }
        let mut o = 0usize;
        let read_i32 = |o: &mut usize| -> i32 {
            let i = *o;
            *o += 4;
            i32::from_le_bytes([bytes[i], bytes[i + 1], bytes[i + 2], bytes[i + 3]])
        };
        let read_f64 = |o: &mut usize| -> f64 {
            let i = *o;
            *o += 8;
            f64::from_le_bytes([
                bytes[i], bytes[i + 1], bytes[i + 2], bytes[i + 3],
                bytes[i + 4], bytes[i + 5], bytes[i + 6], bytes[i + 7],
            ])
        };

        let (n1, n2, n3, n4) = (read_i32(&mut o), read_i32(&mut o), read_i32(&mut o), read_i32(&mut o));
        if (n1, n2, n3, n4) != (25, 5, 6, 6) {
            return Err(format!("unexpected NegaAwbParam counts ({n1},{n2},{n3},{n4})"));
        }
        let mut cnt = [(0usize, 0usize); 6];
        for k in 0..6 {
            let cu = read_i32(&mut o);
            let cv = read_i32(&mut o);
            if !(1..=35).contains(&cu) || !(1..=35).contains(&cv) {
                return Err(format!("bad NegaAwbParam regressor count ({cu},{cv})"));
            }
            cnt[k] = (cu as usize, cv as usize);
        }
        let mut raw_uidx = [[0usize; 35]; 6];
        for k in 0..6 {
            for j in 0..35 {
                let idx = read_i32(&mut o);
                if j < cnt[k].0 && !(0..NEGAAWB_POOL_SIZE as i32).contains(&idx) {
                    return Err(format!("NegaAwbParam u_idx out of range: {idx}"));
                }
                raw_uidx[k][j] = idx.clamp(0, (NEGAAWB_POOL_SIZE - 1) as i32) as usize;
            }
        }
        let mut raw_vidx = [[0usize; 35]; 6];
        for k in 0..6 {
            for j in 0..35 {
                let idx = read_i32(&mut o);
                if j < cnt[k].1 && !(0..NEGAAWB_POOL_SIZE as i32).contains(&idx) {
                    return Err(format!("NegaAwbParam v_idx out of range: {idx}"));
                }
                raw_vidx[k][j] = idx.clamp(0, (NEGAAWB_POOL_SIZE - 1) as i32) as usize;
            }
        }
        let mut feat_idx = [0usize; 25];
        let mut feat_mean = [0.0f64; 25];
        let mut feat_scale = [1.0f64; 25];
        for i in 0..25 {
            let idx = read_i32(&mut o);
            let _pad = read_i32(&mut o);
            if !(0..NEGAAWB_POOL_SIZE as i32).contains(&idx) {
                return Err(format!("NegaAwbParam feat_idx out of range: {idx}"));
            }
            feat_idx[i] = idx as usize;
            feat_mean[i] = read_f64(&mut o);
            feat_scale[i] = read_f64(&mut o);
        }
        let mut hidden = [[0.0f64; 25]; 5];
        for r in 0..5 {
            for c in 0..25 {
                hidden[r][c] = read_f64(&mut o);
            }
        }
        let mut centres = [[0.0f64; 5]; 6];
        for p in 0..6 {
            for h in 0..5 {
                centres[p][h] = read_f64(&mut o);
            }
        }
        let mut raw_uw = [[0.0f64; 35]; 6];
        for k in 0..6 {
            for j in 0..35 {
                raw_uw[k][j] = read_f64(&mut o);
            }
        }
        let mut raw_vw = [[0.0f64; 35]; 6];
        for k in 0..6 {
            for j in 0..35 {
                raw_vw[k][j] = read_f64(&mut o);
            }
        }
        debug_assert_eq!(o, NEGAAWB_SIZE);
        let u_idx = std::array::from_fn(|k| raw_uidx[k][..cnt[k].0].to_vec());
        let u_w = std::array::from_fn(|k| raw_uw[k][..cnt[k].0].to_vec());
        let v_idx = std::array::from_fn(|k| raw_vidx[k][..cnt[k].1].to_vec());
        let v_w = std::array::from_fn(|k| raw_vw[k][..cnt[k].1].to_vec());
        Ok(Self {
            feat_idx,
            feat_mean,
            feat_scale,
            hidden,
            centres,
            u_idx,
            u_w,
            v_idx,
            v_w,
        })
    }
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
    /// Trilinear interpolation on 10-bit PD coordinates matching `spektrafilm.model.frontier_vm._trilinear`.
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
    /// `NegaAwbParam.dat` 25-feature 6-prototype `GRAY_BALANCE` auto-WB model.
    pub nega_awb: Option<Box<NegaAwbModel>>,
}

impl FrontierTables {
    pub fn is_empty(&self) -> bool {
        self.stdtone.is_none()
            && self.color3d.is_none()
            && self.fs3d.is_none()
            && self.under_over.is_none()
            && self.contrast_k.is_none()
            && self.nega_ae.is_none()
            && self.hypertone_base.is_none()
            && self.nega_awb.is_none()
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

    pub fn load_negaawb_bytes(&mut self, bytes: &[u8]) -> Result<(), String> {
        let model = NegaAwbModel::parse(bytes)?;
        self.nega_awb = Some(Box::new(model));
        Ok(())
    }

    /// Load any available Frontier S2 data files from `dir` (supports both a flat directory
    /// and a StgLayer/Profile tree).
    pub fn load_from_dir(dir: &Path) -> Self {
        let mut tables = Self::default();
        let find_file = |rel_candidates: &[&str]| -> Option<PathBuf> {
            for rel in rel_candidates {
                let p = dir.join(rel);
                if p.is_file() {
                    return Some(p);
                }
            }
            None
        };
        if let Some(p) = find_file(&[
            "ColorData.dat",
            "Preference/Common/ColorData.dat",
            "Config/ImgSys/Profile/Preference/Common/ColorData.dat",
            "StgLayer/Config/ImgSys/Profile/Preference/Common/ColorData.dat",
        ]) {
            if let Ok(b) = fs::read(p) {
                let _ = tables.load_colordata_bytes(&b);
            }
        }
        if let Some(p) = find_file(&[
            "FS3D_PD2Srgb.prf",
            "Profiles/Output/FS3D_PD2Srgb.prf",
            "Config/ImgSys/Profile/Profiles/Output/FS3D_PD2Srgb.prf",
            "StgLayer/Config/ImgSys/Profile/Profiles/Output/FS3D_PD2Srgb.prf",
        ]) {
            if let Ok(b) = fs::read(p) {
                let _ = tables.load_fs3d_bytes(&b);
            }
        }
        if let Some(p) = find_file(&[
            "NegaRefParam.dat",
            "Setup/Scnrng/NegaRefParam.dat",
            "Config/ImgSys/Profile/Setup/Scnrng/NegaRefParam.dat",
            "StgLayer/Config/ImgSys/Profile/Setup/Scnrng/NegaRefParam.dat",
        ]) {
            if let Ok(b) = fs::read(p) {
                let _ = tables.load_negaref_bytes(&b);
            }
        }
        if let Some(p) = find_file(&[
            "NegaAeParam.dat",
            "Setup/Scnrng/NegaAeParam.dat",
            "Config/ImgSys/Profile/Setup/Scnrng/NegaAeParam.dat",
            "StgLayer/Config/ImgSys/Profile/Setup/Scnrng/NegaAeParam.dat",
        ]) {
            if let Ok(b) = fs::read(p) {
                let _ = tables.load_negaae_bytes(&b);
            }
        }
        if let Some(p) = find_file(&[
            "NegaAwbParam.dat",
            "Setup/Scnrng/NegaAwbParam.dat",
            "Config/ImgSys/Profile/Setup/Scnrng/NegaAwbParam.dat",
            "StgLayer/Config/ImgSys/Profile/Setup/Scnrng/NegaAwbParam.dat",
        ]) {
            if let Ok(b) = fs::read(p) {
                let _ = tables.load_negaawb_bytes(&b);
            }
        }
        tables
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
        if let Ok(p) = std::env::var("SP500_NEGAAWB_DAT")
            .or_else(|_| std::env::var("SPEKTRAFILM_NEGAAWBPARAM"))
        {
            if let Ok(b) = fs::read(p) {
                let _ = tables.load_negaawb_bytes(&b);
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
mod negaawb_tests {
    use super::*;

    #[test]
    fn negaawb_parse_rejects_short_buffer() {
        assert!(NegaAwbModel::parse(&[0u8; 64]).is_err());
        let bad_counts = vec![0u8; NEGAAWB_SIZE];
        assert!(NegaAwbModel::parse(&bad_counts).is_err());
    }
}
