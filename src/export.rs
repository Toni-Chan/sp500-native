//! File output: JPEG (with EXIF 2.32 APP1), PNG 8-bit, TIFF 16-bit (with EXIF IFD),
//! optional raw 16-bit TIFF (with EXIF IFD) + JSON sidecar.
//! Written straight to the roll's chosen goal folder; no temp job folder, no print job.
use crate::exif::{inject_jpeg_exif, ExifInfo};
use crate::packed::{Frame10, PackInfo};
use crate::render::{Adjust, FrontierParams, MonotoneMode, NegaInputProfile, Renderer, RollBaseDensity, SimplePositive};
use crate::scanflow::{FilmType, Format, QuickScanConfig};
use std::path::{Path, PathBuf};

pub fn local_date() -> String { chrono::Local::now().format("%Y%m%d").to_string() }
pub fn local_exif_datetime() -> String { chrono::Local::now().format("%Y:%m:%d %H:%M:%S").to_string() }

pub fn renderer_for(film: FilmType, adjust: Adjust) -> SimplePositive {
    renderer_for_with_frontier(film, adjust, FrontierParams::default())
}

pub fn renderer_for_with_frontier(film: FilmType, adjust: Adjust, frontier: FrontierParams) -> SimplePositive {
    renderer_for_with_base(film, adjust, frontier, None)
}

pub fn renderer_for_with_base(
    film: FilmType,
    adjust: Adjust,
    frontier: FrontierParams,
    roll_base: Option<RollBaseDensity>,
) -> SimplePositive {
    renderer_for_with_base_and_mag(film, adjust, frontier, roll_base, 100)
}

pub fn renderer_for_with_base_and_mag(
    film: FilmType,
    adjust: Adjust,
    frontier: FrontierParams,
    roll_base: Option<RollBaseDensity>,
    mag_rate_pct: u16,
) -> SimplePositive {
    renderer_for_with_base_mag_and_unit(film, adjust, frontier, roll_base, mag_rate_pct, None)
}

pub fn renderer_for_with_base_mag_and_unit(
    film: FilmType,
    adjust: Adjust,
    mut frontier: FrontierParams,
    roll_base: Option<RollBaseDensity>,
    mag_rate_pct: u16,
    unit_nega: Option<NegaInputProfile>,
) -> SimplePositive {
    let base = match film {
        FilmType::ColorPos => {
            if frontier.film_channel == crate::render::FilmChannel::Fuji {
                frontier.film_channel = crate::render::FilmChannel::Slide;
            }
            SimplePositive::for_positive()
        }
        FilmType::BwNeg => {
            if frontier.monotone == MonotoneMode::Off {
                frontier.monotone = MonotoneMode::Bw;
            }
            frontier.film_channel = crate::render::FilmChannel::Bw;
            SimplePositive::for_bw()
        }
        FilmType::ColorNeg => SimplePositive::for_negative(),
    };
    base.with_adjust(adjust)
        .with_frontier(frontier)
        .with_roll_base(roll_base)
        .with_border_inset(crate::render::border_inset_for_mag(mag_rate_pct))
        .with_nega_input(unit_nega)
}

pub fn to8(px16: &[u16]) -> Vec<u8> { px16.iter().map(|&v| (v >> 8) as u8).collect() }

pub fn write_image(path: &Path, w: usize, h: usize, px16: &[u16], fmt: Format, quality: u8, desc: &str) -> Result<(), String> {
    write_image_with_exif(path, w, h, px16, fmt, quality, desc, None)
}

pub fn write_image_with_exif(
    path: &Path,
    w: usize,
    h: usize,
    px16: &[u16],
    fmt: Format,
    quality: u8,
    desc: &str,
    exif: Option<&ExifInfo>,
) -> Result<(), String> {
    match fmt {
        Format::Tiff16 => {
            let f = std::fs::File::create(path).map_err(|e| e.to_string())?;
            let bw = std::io::BufWriter::new(f);
            if let Some(ex) = exif {
                crate::tiff::write_rgb16_with_exif(bw, w as u32, h as u32, px16, ex).map_err(|e| e.to_string())
            } else {
                crate::tiff::write_rgb16(bw, w as u32, h as u32, px16, desc).map_err(|e| e.to_string())
            }
        }
        Format::Png => image::save_buffer(path, &to8(px16), w as u32, h as u32, image::ColorType::Rgb8).map_err(|e| e.to_string()),
        Format::Jpeg => {
            let mut buf = Vec::with_capacity((w * h) / 2);
            {
                let mut enc = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut buf, quality.clamp(1, 100));
                enc.encode(&to8(px16), w as u32, h as u32, image::ExtendedColorType::Rgb8).map_err(|e| e.to_string())?;
            }
            if let Some(ex) = exif {
                let with_exif = inject_jpeg_exif(&buf, ex);
                std::fs::write(path, with_exif).map_err(|e| e.to_string())
            } else {
                std::fs::write(path, buf).map_err(|e| e.to_string())
            }
        }
    }
}

fn json_esc(s: &str) -> String {
    s.replace('\\', "\\\\").replace('"', "\\\"")
}

/// Display-resolution RGB8 render of a completed fine scan (downsampled cleanly to fit UI memory/IPC
/// while preserving the exact rendered output, IR dust removal, sharpening, and orientation).
#[derive(Debug, Clone)]
pub struct FinePreview {
    pub full_w: usize,
    pub full_h: usize,
    pub w: usize,
    pub h: usize,
    pub rgb8: Vec<u8>,
}

/// Fast area-box downsample of a rendered 16-bit RGB image to 8-bit RGB with long edge `<= max_dim`.
pub fn downsample_rgb16_to_rgb8(w: usize, h: usize, px16: &[u16], max_dim: usize) -> (usize, usize, Vec<u8>) {
    if w == 0 || h == 0 || px16.len() < w * h * 3 {
        return (0, 0, vec![]);
    }
    let long = w.max(h);
    if max_dim == 0 || long <= max_dim {
        return (w, h, to8(px16));
    }
    let scale = max_dim as f64 / long as f64;
    let dw = ((w as f64 * scale).round() as usize).max(1);
    let dh = ((h as f64 * scale).round() as usize).max(1);
    let mut out = vec![0u8; dw * dh * 3];
    let run_band = |band: &mut [u8], dy_start: usize| {
        let bh = band.len() / (dw * 3);
        for ly in 0..bh {
            let dy = dy_start + ly;
            let sy0 = (dy * h) / dh;
            let sy1 = (((dy + 1) * h) / dh).max(sy0 + 1).min(h);
            for dx in 0..dw {
                let sx0 = (dx * w) / dw;
                let sx1 = (((dx + 1) * w) / dw).max(sx0 + 1).min(w);
                let (mut sr, mut sg, mut sb, mut cnt) = (0u64, 0u64, 0u64, 0u64);
                for sy in sy0..sy1 {
                    let row = sy * w;
                    for sx in sx0..sx1 {
                        let i = (row + sx) * 3;
                        sr += px16[i] as u64;
                        sg += px16[i + 1] as u64;
                        sb += px16[i + 2] as u64;
                        cnt += 1;
                    }
                }
                let di = (ly * dw + dx) * 3;
                if cnt > 0 {
                    band[di] = ((sr / cnt) >> 8) as u8;
                    band[di + 1] = ((sg / cnt) >> 8) as u8;
                    band[di + 2] = ((sb / cnt) >> 8) as u8;
                }
            }
        }
    };
    let max_t = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(1).min(8);
    if max_t <= 1 || dw * dh < 200_000 {
        run_band(&mut out, 0);
    } else {
        let band_rows = dh.div_ceil(max_t);
        std::thread::scope(|s| {
            for (bi, band) in out.chunks_mut(band_rows * dw * 3).enumerate() {
                let dy_start = bi * band_rows;
                s.spawn(move || run_band(band, dy_start));
            }
        });
    }
    (dw, dh, out)
}

/// Write the rendered positive (with EXIF 2.32 metadata), the JSON sidecar (always), and the optional raw TIFF.
/// `frame` is the original frame number on the roll (1-based), whatever the scan order was.
/// Returns the paths written (image first).
pub fn write_frame(f: &Frame10, cfg: &QuickScanConfig, stem: &Path, pi: &PackInfo, frame: u32, adjust: Adjust) -> Result<Vec<PathBuf>, String> {
    write_frame_with_base(f, cfg, stem, pi, frame, adjust, None)
}

pub fn write_frame_with_base(
    f: &Frame10,
    cfg: &QuickScanConfig,
    stem: &Path,
    pi: &PackInfo,
    frame: u32,
    adjust: Adjust,
    roll_base: Option<RollBaseDensity>,
) -> Result<Vec<PathBuf>, String> {
    write_frame_with_base_and_preview(f, cfg, stem, pi, frame, adjust, roll_base, None).map(|(p, _)| p)
}

pub fn write_frame_with_base_and_preview(
    f: &Frame10,
    cfg: &QuickScanConfig,
    stem: &Path,
    pi: &PackInfo,
    frame: u32,
    adjust: Adjust,
    roll_base: Option<RollBaseDensity>,
    preview_max_dim: Option<usize>,
) -> Result<(Vec<PathBuf>, Option<FinePreview>), String> {
    write_frame_with_base_preview_and_dx(f, cfg, stem, pi, frame, adjust, roll_base, preview_max_dim, None, None)
}

#[allow(clippy::too_many_arguments)]
pub fn write_frame_with_base_preview_and_dx(
    f: &Frame10,
    cfg: &QuickScanConfig,
    stem: &Path,
    pi: &PackInfo,
    frame: u32,
    adjust: Adjust,
    roll_base: Option<RollBaseDensity>,
    preview_max_dim: Option<usize>,
    fns_label: Option<&str>,
    roll_dx: Option<&crate::dx::DxFilm135>,
) -> Result<(Vec<PathBuf>, Option<FinePreview>), String> {
    let r = renderer_for_with_base_mag_and_unit(cfg.film, adjust, cfg.frontier, roll_base, cfg.mag_rate_pct, cfg.unit_nega_input)
        .with_output_target(cfg.effective_output_target());
    let (out_w, out_h, px) = r.render_with_dims(f);
    let date = local_date();
    let dt = local_exif_datetime();
    let roll_folder = cfg.resolved_folder_name(&date);
    let film_stock_eff = if cfg.meta.film_stock.trim().is_empty() {
        roll_dx.map(|d| d.display_name()).unwrap_or_default()
    } else {
        cfg.meta.film_stock.clone()
    };
    let exif = ExifInfo::for_scan(
        out_w as u32,
        out_h as u32,
        &cfg.meta.camera,
        &cfg.meta.lens,
        &film_stock_eff,
        cfg.film.label(),
        &roll_folder,
        frame,
        &r.name(),
        dt.clone(),
    )
    .with_author(&cfg.meta.author, &cfg.meta.copyright);

    let mut out = vec![];
    let main = stem.with_extension(cfg.format.ext());
    let comment = format!("sp500-native frame {frame}; renderer {} [ESTIMATE]", r.name());
    let (preview, write_res) = std::thread::scope(|s| {
        let pv_handle = preview_max_dim.map(|md| {
            let px_ref = &px;
            s.spawn(move || {
                let (pw, ph, rgb8) = downsample_rgb16_to_rgb8(out_w, out_h, px_ref, md);
                FinePreview { full_w: out_w, full_h: out_h, w: pw, h: ph, rgb8 }
            })
        });
        let wr = write_image_with_exif(
            &main,
            out_w,
            out_h,
            &px,
            cfg.format,
            cfg.jpeg_quality,
            &comment,
            Some(&exif),
        );
        let pv = pv_handle.map(|h| h.join().unwrap());
        (pv, wr)
    });
    write_res?;
    out.push(main.clone());
    let (ku, ho, dd) = (adjust.key_units_rgb(), adjust.hub_offset_rgb(), adjust.density_rgb());
    let mut raw_name = String::from("null");
    if cfg.also_raw {
        let raw = PathBuf::from(format!("{}_raw.tif", stem.display()));
        let f16 = std::fs::File::create(&raw).map_err(|e| e.to_string())?;
        // Scale 10-bit sensor codes (0..=1023) to full 16-bit range (0..=65535) via bit replication
        // so standard 16-bit TIFF viewers & RAW editors display them at proper brightness instead of
        // 6 stops dark (1023/65535 = 1.56%); exact 10-bit code is losslessly recovered via `u16 >> 6`.
        let scaled: Vec<u16> = f.rgb.iter().map(|&v| { let c = v & 0x3ff; (c << 6) | (c >> 4) }).collect();
        let mut raw_exif = ExifInfo::for_scan(
            f.w as u32,
            f.h as u32,
            &cfg.meta.camera,
            &cfg.meta.lens,
            &film_stock_eff,
            cfg.film.label(),
            &roll_folder,
            frame,
            "raw-10bit-log-density",
            dt,
        )
        .with_author(&cfg.meta.author, &cfg.meta.copyright);
        raw_exif.description = format!(
            "sp500-native raw 10-bit log-density ((v<<6)|(v>>4)) | {}",
            raw_exif.description
        );
        crate::tiff::write_rgb16_with_exif(
            std::io::BufWriter::new(f16),
            f.w as u32,
            f.h as u32,
            &scaled,
            &raw_exif,
        ).map_err(|e| e.to_string())?;
        raw_name = format!("\"{}\"", raw.file_name().unwrap().to_string_lossy());
        out.push(raw);
    }
    if cfg.write_sidecar {
        let fp = r.frontier;
        let json = stem.with_extension("json");
        let fns_json = fns_label
            .filter(|s| !s.is_empty())
            .map(|s| format!("\"{}\"", json_esc(s)))
            .unwrap_or_else(|| "null".into());
        let dx_json = roll_dx
            .map(|d| {
                format!(
                    "{{\"code\": \"{}\", \"product_group\": {}, \"specified_film\": {}, \"brand\": {}, \"film_name\": {}, \"is_fuji\": {}}}",
                    json_esc(&d.code),
                    d.product_group,
                    d.specified_film,
                    d.brand.as_ref().map(|s| format!("\"{}\"", json_esc(s))).unwrap_or_else(|| "null".into()),
                    d.film_name.as_ref().map(|s| format!("\"{}\"", json_esc(s))).unwrap_or_else(|| "null".into()),
                    d.is_fuji,
                )
            })
            .unwrap_or_else(|| "null".into());
        let j = format!(concat!("{{\n  \"schema\": \"sp500-native/frame/v1\",\n  \"frame\": {},\n  \"edge_frame_number\": {},\n  \"dx\": {},\n  \"image\": \"{}\",\n  \"raw_tiff\": {},\n",
            "  \"width\": {},\n  \"height\": {},\n  \"pack\": {{\"xsize\": {}, \"ysize\": {}, \"dummy\": {}, \"planes\": {}}},\n",
            "  \"raw_sample_bits\": 10,\n  \"raw_stored_as\": \"uint16, 10-bit code scaled to 16-bit ((v << 6) | (v >> 4); exact 10-bit = u16 >> 6)\",\n  \"raw_encoding\": \"log/density-like; ~256 codes per 1.0 D in Normal mode [DATA]\",\n",
            "  \"raw_channel_order\": \"R,G,B from planes 3,2,1 [ESTIMATE naming]\",\n  \"ir_plane\": {},\n  \"honeycomb_interpolated\": {},\n",
            "  \"exif\": {{\"make\": \"{}\", \"model\": \"{}\", \"lens_make\": {}, \"lens_model\": {}, \"camera\": \"{}\", \"lens\": \"{}\", \"film_stock\": \"{}\", \"roll_id\": {}, \"order_id\": \"{}\", \"request_user\": \"{}\", \"roll_folder\": \"{}\", \"datetime\": \"{}\", \"scanner\": \"FUJI PHOTO FILM CO., LTD. SP-500\"}},\n",
            "  \"adjust\": {{\"c\": {}, \"m\": {}, \"y\": {}, \"d\": {}, \"range\": [-10, 10], \"key_units_rgb\": [{}, {}, {}], \"hub_offset_codes_rgb\": [{:.2}, {:.2}, {:.2}], \"density_D_rgb\": [{:.4}, {:.4}, {:.4}], \"sent_to_scanner\": false}},\n",
            "  \"frontier\": {{\"scene\": \"{}\", \"tone\": \"{}\", \"highlight\": {}, \"shadow\": {}, \"hypertone\": \"{}\", \"sharpness\": {}, \"grain_suppress\": {}, \"saturation\": {}, \"awb_high\": {}, \"skin_weight\": {}, \"green_shift\": {}, \"channel\": \"{}\", \"monotone\": \"{}\", \"rotate\": {}}},\n",
            "  \"renderer\": \"{}\",\n",
            "  \"output_definition\": \"{}\",\n  \"mag_rate_pct\": {},\n  \"effective_resolution\": \"{:?}\",\n",
            "  \"film\": \"{:?}\",\n  \"carrier\": \"{:?}\",\n  \"resolution\": \"{:?}\",\n  \"roll\": \"{}\"\n}}\n"),
            frame, fns_json, dx_json, main.file_name().unwrap().to_string_lossy(), raw_name, out_w, out_h, pi.xsize, pi.ysize, pi.dummy, pi.planes, f.ir.is_some(), pi.planes == 4,
            json_esc(&exif.make), json_esc(&exif.model),
            exif.lens_make.as_ref().map(|s| format!("\"{}\"", json_esc(s))).unwrap_or_else(|| "null".into()),
            exif.lens_model.as_ref().map(|s| format!("\"{}\"", json_esc(s))).unwrap_or_else(|| "null".into()),
            json_esc(cfg.meta.camera.trim()), json_esc(cfg.meta.lens.trim()), json_esc(film_stock_eff.trim()),
            cfg.meta.roll_id % crate::scanflow::order_id_modulus(cfg.meta.order_id_digits), crate::scanflow::format_order_id_digits(cfg.meta.roll_id, cfg.meta.order_id_digits), json_esc(cfg.meta.request_user.trim()), json_esc(&roll_folder), json_esc(&exif.datetime),
            adjust.c, adjust.m, adjust.y, adjust.d, ku[0], ku[1], ku[2], ho[0], ho[1], ho[2], dd[0], dd[1], dd[2],
            fp.scene.as_str(), fp.tone.as_str(), fp.highlight, fp.shadow, fp.hypertone.as_str(), fp.sharpness, fp.grain_suppress, fp.saturation, fp.awb_high, fp.skin_weight, fp.green_shift, fp.film_channel.as_str(), fp.monotone.as_str(), fp.orientation.degrees(),
            r.name().replace('"', "'"), cfg.output_def.code(), cfg.mag_rate_pct, cfg.effective_resolution(), cfg.film, cfg.carrier, cfg.resolution, cfg.roll.replace('"', "'"));
        std::fs::write(&json, j).map_err(|e| e.to_string())?;
        out.push(json);
    }
    Ok((out, preview))
}

#[cfg(test)]
mod bench_tests {
    use super::*;

    #[test]
    #[ignore]
    fn bench_mode2_export_3502x5198() {
        let (w, h) = (3502usize, 5198usize);
        let mut rgb = vec![0u16; w * h * 3];
        for y in 0..h {
            let fy = y as u32;
            for x in 0..w {
                let i = (y * w + x) * 3;
                let fx = x as u32;
                rgb[i] = (140 + ((fx * 420) / w as u32) + ((fy * 60) / h as u32)) as u16;
                rgb[i + 1] = (210 + ((fy * 380) / h as u32) + (((fx + fy) % 19) * 3)) as u16;
                rgb[i + 2] = (290 + ((fx * 350) / w as u32)) as u16;
            }
        }
        let frame = Frame10 { w, h, rgb, ir: None };
        let pi = PackInfo { xsize: w, ysize: h, dummy: 0, planes: 3 };
        let mut cfg = QuickScanConfig::default();
        cfg.output_def = crate::scanflow::OutputDefinition::Max12x18;
        cfg.write_sidecar = false;
        let dir = std::env::temp_dir().join(format!("sp500-bench-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let stem = dir.join("bench_F01");

        let t0 = std::time::Instant::now();
        let (paths, pv) = write_frame_with_base_and_preview(
            &frame, &cfg, &stem, &pi, 1, Adjust::default(), None, Some(1440),
        ).unwrap();
        let dt = t0.elapsed();
        let pv = pv.unwrap();
        println!(
            "BENCH 3502x5198 -> {}x{} (12x18, JPEG q={}, preview {}x{}): {:.2} ms ({} file(s))",
            pv.full_w, pv.full_h, cfg.jpeg_quality, pv.w, pv.h,
            dt.as_secs_f64() * 1000.0, paths.len()
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
