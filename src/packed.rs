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

/// Clean-room 1-plane honeycomb ("Chidori") reconstruction from raw CCD grid `(w, h)` to
/// square-pixel `(w - 1, 2*h - 1)` [CODE SCcore.dll `doChidori_1plane` 0x10003d30 / 0x100030f0].
///
/// The SP500 CCD sensor has 2:1 X:Y photosite pitch (`131.55 px/mm` in X vs `65.77 px/mm` in Y);
/// `doChidori_1plane` doubles the vertical axis so pixels become square (`(w-1) x (2*h-1)`).
pub fn chidori_1plane(f: &Frame10) -> Frame10 {
    if f.w < 2 || f.h < 2 { return f.clone(); }
    let ow = f.w - 1;
    let oh = f.h * 2 - 1;
    let mut rgb = vec![0u16; ow * oh * 3];
    for r in 0..f.h {
        let even_y = r * 2;
        for x in 0..ow {
            let a = (r * f.w + x) * 3;
            let b = (r * f.w + x + 1) * 3;
            let o = (even_y * ow + x) * 3;
            for c in 0..3 {
                rgb[o + c] = ((f.rgb[a + c] as u32 + f.rgb[b + c] as u32) / 2).min(0x03ff) as u16;
            }
        }
        if r + 1 < f.h {
            let odd_y = r * 2 + 1;
            for x in 0..ow {
                let a = (r * f.w + x) * 3;
                let b = (r * f.w + x + 1) * 3;
                let c0 = ((r + 1) * f.w + x) * 3;
                let d0 = ((r + 1) * f.w + x + 1) * 3;
                let o = (odd_y * ow + x) * 3;
                for ch in 0..3 {
                    let s = f.rgb[a + ch] as u32 + f.rgb[b + ch] as u32
                          + f.rgb[c0 + ch] as u32 + f.rgb[d0 + ch] as u32;
                    rgb[o + ch] = ((s + 2) / 4).min(0x03ff) as u16;
                }
            }
        }
    }
    Frame10 { w: ow, h: oh, rgb, ir: None }
}

/// Unpack shot 0 of a real-hardware 4-plane 3x10-bit packed fine-scan Image block (`ceil(ccd_w/3) * ccd_h * 16`
/// bytes per shot) and reconstruct square pixels `(ccd_w - 1) x (2*ccd_h - 1)` [CODE ScanMain 0x435ab2 + SCcore.dll].
pub fn unpack_finescan_shot0(buf: &[u8], ccd_w: usize, ccd_h: usize, le: bool) -> Result<Frame10> {
    let pi = PackInfo { xsize: ccd_w, ysize: ccd_h, dummy: 0, planes: 4 };
    let raw = unpack(buf, &pi, le)?;
    Ok(chidori_1plane(&raw))
}
