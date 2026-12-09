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
