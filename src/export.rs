//! File output: JPEG (quality), PNG 8-bit, TIFF 16-bit, optional raw TIFF + JSON sidecar.
//! Written straight to the chosen folder; no temp job folder, no print job.
use crate::packed::{Frame10, PackInfo};
use crate::render::{Adjust, Renderer, SimplePositive};
use crate::scanflow::{FilmType, Format, QuickScanConfig};
use std::path::{Path, PathBuf};

pub fn local_date() -> String { chrono::Local::now().format("%Y%m%d").to_string() }

pub fn renderer_for(film: FilmType, adjust: Adjust) -> SimplePositive {
    match film { FilmType::ColorPos => SimplePositive::for_positive(), _ => SimplePositive::for_negative() }.with_adjust(adjust)
}

pub fn to8(px16: &[u16]) -> Vec<u8> { px16.iter().map(|&v| (v >> 8) as u8).collect() }

pub fn write_image(path: &Path, w: usize, h: usize, px16: &[u16], fmt: Format, quality: u8, desc: &str) -> Result<(), String> {
    match fmt {
        Format::Tiff16 => {
            let f = std::fs::File::create(path).map_err(|e| e.to_string())?;
            crate::tiff::write_rgb16(std::io::BufWriter::new(f), w as u32, h as u32, px16, desc).map_err(|e| e.to_string())
        }
        Format::Png => image::save_buffer(path, &to8(px16), w as u32, h as u32, image::ColorType::Rgb8).map_err(|e| e.to_string()),
        Format::Jpeg => {
            let f = std::fs::File::create(path).map_err(|e| e.to_string())?;
            let mut enc = image::codecs::jpeg::JpegEncoder::new_with_quality(std::io::BufWriter::new(f), quality.clamp(1, 100));
            enc.encode(&to8(px16), w as u32, h as u32, image::ExtendedColorType::Rgb8).map_err(|e| e.to_string())
        }
    }
}

/// Write the rendered positive, the JSON sidecar (always) and the optional raw TIFF.
/// `frame` is the original frame number on the roll (1-based), whatever the scan order was.
/// Returns the paths written (image first).
pub fn write_frame(f: &Frame10, cfg: &QuickScanConfig, stem: &Path, pi: &PackInfo, frame: u32, adjust: Adjust) -> Result<Vec<PathBuf>, String> {
    let r = renderer_for(cfg.film, adjust);
    let mut px = r.render(f);
    if cfg.film == FilmType::BwNeg { for p in px.chunks_exact_mut(3) { let y = ((p[0] as u32 * 3 + p[1] as u32 * 6 + p[2] as u32) / 10) as u16; p.fill(y); } }
    let mut out = vec![];
    let main = stem.with_extension(cfg.format.ext());
    write_image(&main, f.w, f.h, &px, cfg.format, cfg.jpeg_quality, &format!("sp500-native frame {frame}; renderer {} [ESTIMATE]", r.name()))?;
    out.push(main.clone());
    let (ku, ho, dd) = (adjust.key_units_rgb(), adjust.hub_offset_rgb(), adjust.density_rgb());
    let mut raw_name = String::from("null");
    if cfg.also_raw {
        let raw = PathBuf::from(format!("{}_raw.tif", stem.display()));
        let f16 = std::fs::File::create(&raw).map_err(|e| e.to_string())?;
        crate::tiff::write_rgb16(std::io::BufWriter::new(f16), f.w as u32, f.h as u32, &f.rgb, "sp500-native raw: unscaled 10-bit scanner codes, RGB (channel naming [ESTIMATE]), honeycomb rows not interpolated").map_err(|e| e.to_string())?;
        raw_name = format!("\"{}\"", raw.file_name().unwrap().to_string_lossy());
        out.push(raw);
    }
    let json = stem.with_extension("json");
    let j = format!(concat!("{{\n  \"schema\": \"sp500-native/frame/v1\",\n  \"frame\": {},\n  \"image\": \"{}\",\n  \"raw_tiff\": {},\n",
        "  \"width\": {},\n  \"height\": {},\n  \"pack\": {{\"xsize\": {}, \"ysize\": {}, \"dummy\": {}, \"planes\": {}}},\n",
        "  \"raw_sample_bits\": 10,\n  \"raw_stored_as\": \"uint16, value = code (0..1023), not rescaled\",\n  \"raw_encoding\": \"log/density-like; ~256 codes per 1.0 D in Normal mode [ESTIMATE]\",\n",
        "  \"raw_channel_order\": \"R,G,B from planes 3,2,1 [ESTIMATE naming]\",\n  \"ir_plane\": {},\n  \"honeycomb_interpolated\": false,\n",
        "  \"adjust\": {{\"c\": {}, \"m\": {}, \"y\": {}, \"d\": {}, \"range\": [-10, 10], \"key_units_rgb\": [{}, {}, {}], \"hub_offset_codes_rgb\": [{:.2}, {:.2}, {:.2}], \"density_D_rgb\": [{:.4}, {:.4}, {:.4}], \"sent_to_scanner\": false}},\n  \"renderer\": \"{}\",\n",
        "  \"film\": \"{:?}\",\n  \"carrier\": \"{:?}\",\n  \"resolution\": \"{:?}\",\n  \"roll\": \"{}\"\n}}\n"),
        frame, main.file_name().unwrap().to_string_lossy(), raw_name, f.w, f.h, pi.xsize, pi.ysize, pi.dummy, pi.planes, f.ir.is_some(),
        adjust.c, adjust.m, adjust.y, adjust.d, ku[0], ku[1], ku[2], ho[0], ho[1], ho[2], dd[0], dd[1], dd[2], r.name().replace('"', "'"), cfg.film, cfg.carrier, cfg.resolution, cfg.roll.replace('"', "'"));
    std::fs::write(&json, j).map_err(|e| e.to_string())?;
    out.push(json);
    Ok(out)
}
