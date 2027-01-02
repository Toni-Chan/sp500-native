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
    frontier: FrontierParams,
    roll_base: Option<RollBaseDensity>,
    mag_rate_pct: u16,
    unit_nega: Option<NegaInputProfile>,
) -> SimplePositive {
    renderer_for_with_base_mag_unit_and_tables(film, adjust, frontier, roll_base, mag_rate_pct, unit_nega, None)
}

#[allow(clippy::too_many_arguments)]
pub fn renderer_for_with_base_mag_unit_and_tables(
    film: FilmType,
    adjust: Adjust,
    mut frontier: FrontierParams,
    roll_base: Option<RollBaseDensity>,
    mag_rate_pct: u16,
    unit_nega: Option<NegaInputProfile>,
    frontier_tables: Option<std::sync::Arc<crate::frontier_tables::FrontierTables>>,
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
        .with_frontier_tables(frontier_tables)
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
    let max_t = crate::render::effective_max_threads(8);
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

/// Fast area-box downsample of a 10-bit `Frame10` to long edge `<= max_dim` (`ir` discarded).
/// Parallelized across horizontal bands matching [`downsample_rgb16_to_rgb8`].
pub fn downsample_frame10(f: &Frame10, max_dim: usize) -> Frame10 {
    let (w, h) = (f.w, f.h);
    if w == 0 || h == 0 || f.rgb.len() < w * h * 3 {
        return Frame10 { w: 0, h: 0, rgb: vec![], ir: None };
    }
    let long = w.max(h);
    if max_dim == 0 || long <= max_dim {
        return Frame10 { w, h, rgb: f.rgb.clone(), ir: None };
    }
    let scale = max_dim as f64 / long as f64;
    let dw = ((w as f64 * scale).round() as usize).max(1);
    let dh = ((h as f64 * scale).round() as usize).max(1);
    let mut out = vec![0u16; dw * dh * 3];
    let src = &f.rgb;
    let run_band = |band: &mut [u16], dy_start: usize| {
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
                        sr += (src[i] & 0x3ff) as u64;
                        sg += (src[i + 1] & 0x3ff) as u64;
                        sb += (src[i + 2] & 0x3ff) as u64;
                        cnt += 1;
                    }
                }
                let di = (ly * dw + dx) * 3;
                if cnt > 0 {
                    let half = cnt / 2;
                    band[di] = ((sr + half) / cnt).min(1023) as u16;
                    band[di + 1] = ((sg + half) / cnt).min(1023) as u16;
                    band[di + 2] = ((sb + half) / cnt).min(1023) as u16;
                }
            }
        }
    };
    let max_t = crate::render::effective_max_threads(8);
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
    Frame10 { w: dw, h: dh, rgb: out, ir: None }
}

const CACHED_FRAME10_MAGIC: &[u8; 8] = b"SP5C0001";
const CACHED_FRAME10_HEADER_BYTES: usize = 32;

/// Write a decoded, IR-cleaned, `PreFineLut`-reconciled 10-bit `Frame10` losslessly to disk
/// packed as 1 little-endian `u32` per RGB pixel (`4 bytes/px`), for deferred post-scan grading.
pub fn write_cached_frame10(path: &Path, f: &Frame10, pi: &PackInfo, had_ir: bool) -> Result<(), String> {
    use std::io::Write;
    let pixels = f.w.checked_mul(f.h).ok_or("Frame dimensions overflow")?;
    let need_samples = pixels.checked_mul(3).ok_or("Frame RGB buffer overflow")?;
    if f.rgb.len() < need_samples {
        return Err(format!("Frame RGB buffer too short: {} < {}", f.rgb.len(), need_samples));
    }
    let file = std::fs::File::create(path).map_err(|e| e.to_string())?;
    let mut bw = std::io::BufWriter::with_capacity(1 << 20, file);

    let mut hdr = [0u8; CACHED_FRAME10_HEADER_BYTES];
    hdr[0..8].copy_from_slice(CACHED_FRAME10_MAGIC);
    hdr[8..12].copy_from_slice(&(f.w as u32).to_le_bytes());
    hdr[12..16].copy_from_slice(&(f.h as u32).to_le_bytes());
    hdr[16..20].copy_from_slice(&(pi.xsize as u32).to_le_bytes());
    hdr[20..24].copy_from_slice(&(pi.ysize as u32).to_le_bytes());
    hdr[24..28].copy_from_slice(&(pi.dummy as u32).to_le_bytes());
    let meta = (pi.planes as u32 & 0xff) | if had_ir { 1u32 << 8 } else { 0 };
    hdr[28..32].copy_from_slice(&meta.to_le_bytes());
    bw.write_all(&hdr).map_err(|e| e.to_string())?;

    const CHUNK_PIXELS: usize = 262_144;
    let mut chunk = Vec::with_capacity(CHUNK_PIXELS * 4);
    for slice in f.rgb[..need_samples].chunks(CHUNK_PIXELS * 3) {
        chunk.clear();
        for p in slice.chunks_exact(3) {
            let packed = (p[0] as u32 & 0x3ff)
                | ((p[1] as u32 & 0x3ff) << 10)
                | ((p[2] as u32 & 0x3ff) << 20);
            chunk.extend_from_slice(&packed.to_le_bytes());
        }
        bw.write_all(&chunk).map_err(|e| e.to_string())?;
    }
    bw.flush().map_err(|e| e.to_string())
}

/// Read back a lossless 10-bit `Frame10` cache file written by [`write_cached_frame10`].
pub fn read_cached_frame10(path: &Path) -> Result<(Frame10, PackInfo, bool), String> {
    use std::io::Read;
    let file = std::fs::File::open(path).map_err(|e| e.to_string())?;
    let file_len = file.metadata().map_err(|e| e.to_string())?.len();
    let mut br = std::io::BufReader::with_capacity(1 << 20, file);

    let mut hdr = [0u8; CACHED_FRAME10_HEADER_BYTES];
    br.read_exact(&mut hdr).map_err(|e| format!("Cache header truncated: {e}"))?;
    if &hdr[0..8] != CACHED_FRAME10_MAGIC {
        return Err("Invalid SP500 cache file magic".into());
    }
    let w = u32::from_le_bytes([hdr[8], hdr[9], hdr[10], hdr[11]]) as usize;
    let h = u32::from_le_bytes([hdr[12], hdr[13], hdr[14], hdr[15]]) as usize;
    let xsize = u32::from_le_bytes([hdr[16], hdr[17], hdr[18], hdr[19]]) as usize;
    let ysize = u32::from_le_bytes([hdr[20], hdr[21], hdr[22], hdr[23]]) as usize;
    let dummy = u32::from_le_bytes([hdr[24], hdr[25], hdr[26], hdr[27]]) as usize;
    let meta = u32::from_le_bytes([hdr[28], hdr[29], hdr[30], hdr[31]]);
    let planes = (meta & 0xff) as usize;
    let had_ir = (meta & (1 << 8)) != 0;

    let pixels = w.checked_mul(h).ok_or("Cache frame dimensions overflow")?;
    let payload_bytes = pixels.checked_mul(4).ok_or("Cache payload size overflow")? as u64;
    if file_len != CACHED_FRAME10_HEADER_BYTES as u64 + payload_bytes {
        return Err(format!(
            "Cache file size mismatch: got {file_len}, expected {}",
            CACHED_FRAME10_HEADER_BYTES as u64 + payload_bytes
        ));
    }

    let mut rgb = vec![0u16; pixels * 3];
    const CHUNK_PIXELS: usize = 262_144;
    let mut raw = vec![0u8; CHUNK_PIXELS * 4];
    let mut out_idx = 0usize;
    let mut remaining = pixels;
    while remaining > 0 {
        let take = remaining.min(CHUNK_PIXELS);
        let buf = &mut raw[..take * 4];
        br.read_exact(buf).map_err(|e| format!("Cache payload truncated: {e}"))?;
        for b in buf.chunks_exact(4) {
            let word = u32::from_le_bytes([b[0], b[1], b[2], b[3]]);
            rgb[out_idx] = (word & 0x3ff) as u16;
            rgb[out_idx + 1] = ((word >> 10) & 0x3ff) as u16;
            rgb[out_idx + 2] = ((word >> 20) & 0x3ff) as u16;
            out_idx += 3;
        }
        remaining -= take;
    }

    let pi = PackInfo { xsize, ysize, dummy, planes };
    Ok((Frame10 { w, h, rgb, ir: None }, pi, had_ir))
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
    write_frame_inner(
        f,
        cfg,
        stem,
        pi,
        frame,
        adjust,
        roll_base,
        preview_max_dim,
        fns_label,
        roll_dx,
        f.ir.is_some(),
    )
}

/// Same as [`write_frame_with_base_preview_and_dx`], with an explicit `had_ir` flag for cached
/// `Frame10` exports where the IR plane was already applied and discarded before caching.
#[allow(clippy::too_many_arguments)]
pub fn write_frame_with_base_preview_dx_and_ir(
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
    had_ir: bool,
) -> Result<(Vec<PathBuf>, Option<FinePreview>), String> {
    write_frame_inner(
        f,
        cfg,
        stem,
        pi,
        frame,
        adjust,
        roll_base,
        preview_max_dim,
        fns_label,
        roll_dx,
        had_ir,
    )
}

#[allow(clippy::too_many_arguments)]
fn write_frame_inner(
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
    had_ir: bool,
) -> Result<(Vec<PathBuf>, Option<FinePreview>), String> {
    let r = renderer_for_with_base_mag_unit_and_tables(
        cfg.film,
        adjust,
        cfg.frontier,
        roll_base,
        cfg.mag_rate_pct,
        cfg.unit_nega_input,
        cfg.frontier_tables.clone(),
    )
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
            frame, fns_json, dx_json, main.file_name().unwrap().to_string_lossy(), raw_name, out_w, out_h, pi.xsize, pi.ysize, pi.dummy, pi.planes, had_ir, pi.planes == 4,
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

    #[test]
    fn cached_frame10_roundtrip_is_bit_exact() {
        let (w, h) = (37usize, 29usize);
        let mut rgb = Vec::with_capacity(w * h * 3);
        for y in 0..h {
            for x in 0..w {
                rgb.push(((x * 29 + y * 7) % 1024) as u16);
                rgb.push(((x * 13 + y * 31) % 1024) as u16);
                rgb.push(((x * 5 + y * 19 + 511) % 1024) as u16);
            }
        }
        let frame = Frame10 { w, h, rgb: rgb.clone(), ir: Some(vec![123; w * h]) };
        let pi = PackInfo { xsize: w, ysize: h, dummy: 0, planes: 4 };
        let path = std::env::temp_dir().join(format!("sp500-cache-rt-{}.sp500raw", std::process::id()));
        let _ = std::fs::remove_file(&path);

        write_cached_frame10(&path, &frame, &pi, true).expect("write cache");
        let (loaded, loaded_pi, had_ir) = read_cached_frame10(&path).expect("read cache");
        let _ = std::fs::remove_file(&path);

        assert_eq!(loaded.w, w);
        assert_eq!(loaded.h, h);
        assert_eq!(loaded.rgb, rgb);
        assert!(loaded.ir.is_none());
        assert_eq!(loaded_pi, pi);
        assert!(had_ir);
    }

    #[test]
    fn downsample_frame10_preserves_mean_and_scales_cleanly() {
        let (w, h) = (200usize, 100usize);
        let mut rgb = Vec::with_capacity(w * h * 3);
        for _ in 0..(w * h) {
            rgb.push(300);
            rgb.push(512);
            rgb.push(777);
        }
        let frame = Frame10 { w, h, rgb, ir: Some(vec![0; w * h]) };
        let ds = downsample_frame10(&frame, 80);
        assert_eq!((ds.w, ds.h), (80, 40));
        assert!(ds.ir.is_none());
        assert_eq!(&ds.rgb[0..3], &[300, 512, 777]);
        assert!(ds.rgb.chunks_exact(3).all(|p| p == [300, 512, 777]));

        let unchanged = downsample_frame10(&frame, 400);
        assert_eq!((unchanged.w, unchanged.h), (w, h));
    }
}
