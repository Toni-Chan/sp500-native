//! Frontier-style 2:3 vertical Index Print / Contact Sheet generator (`1800 x 2700` px).
//!
//! Layout specification:
//! - Exact 2:3 vertical frame (`1800 x 2700` px @ 300 DPI for 6x9" / 450 DPI for 4x6").
//! - 6 horizontal pictures per row:
//!   - `135 Full Frame`: 6 columns x 7 rows = **42 frames** max per sheet.
//!   - `135 Half Frame`: 6 columns x 14 rows = **84 frames** max per sheet.
//! - Every frame is forced to horizontal landscape orientation: ignores per-frame user rotation
//!   when the frame's rotation is known (restoring the strip's natural horizontal orientation),
//!   and rotates any remaining vertical (`h > w`) image 90 degrees counterclockwise.
//! - Ships with a clean-room default Fujifilm Frontier-inspired header template (Fuji Green
//!   accent + geometric mark), plus `"dark"` and `"minimal"` styles and custom lab logo /
//!   custom 2:3 background template image overrides.

use crate::exif::{inject_jpeg_exif, ExifInfo};
use crate::payload::ScanMask;
use crate::render::Orientation;
use std::path::{Path, PathBuf};

/// Output contact sheet pixel dimensions (exact 2:3 vertical aspect ratio).
pub const SHEET_W: usize = 1800;
pub const SHEET_H: usize = 2700;
/// Columns per row on every contact sheet.
pub const SHEET_COLS: usize = 6;
/// Maximum rows / frames per sheet for 135 Full Frame (6 x 7 = 42).
pub const FULL_ROWS: usize = 7;
pub const FULL_MAX_FRAMES: usize = SHEET_COLS * FULL_ROWS;
/// Maximum rows / frames per sheet for 135 Half Frame (6 x 14 = 84).
pub const HALF_ROWS: usize = 14;
pub const HALF_MAX_FRAMES: usize = SHEET_COLS * HALF_ROWS;
/// Maximum rows / frames per sheet for 135 XPan panoramic (3 x 8 = 24).
pub const XPAN_COLS: usize = 3;
pub const XPAN_ROWS: usize = 8;
pub const XPAN_MAX_FRAMES: usize = XPAN_COLS * XPAN_ROWS;

/// Persistent lab/operator contact-sheet template configuration.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContactSheetConfig {
    /// Whether to generate a contact sheet when a roll finishes (default: true).
    pub enabled: bool,
    /// Built-in template preset: `"fuji"` (default white + Fuji Green badge), `"dark"`, or `"minimal"`.
    pub style: String,
    /// Header lab/brand title (empty -> `"FUJIFILM"` for `"fuji"` style, `"CONTACT SHEET"` otherwise).
    pub title: String,
    /// Header subtitle (default: `"FRONTIER SP500 • INDEX PRINT"`).
    pub subtitle: String,
    /// Hex accent color (default: `"#00915A"`, classic Fuji Green).
    pub accent_hex: String,
    /// Optional custom logo image path (PNG/JPEG) placed in the top-left header box.
    pub logo_path: Option<PathBuf>,
    /// Optional custom full-page 2:3 vertical template image (PNG/JPEG) used as the sheet background.
    pub background_path: Option<PathBuf>,
    /// Optional footer text (falls back to copyright / author when empty).
    pub footer: String,
    /// JPEG quality (`1..=100`, default `92`).
    pub jpeg_quality: u8,
}

impl Default for ContactSheetConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            style: "fuji".into(),
            title: String::new(),
            subtitle: "FRONTIER SP500 - INDEX PRINT".into(),
            accent_hex: "#00915A".into(),
            logo_path: None,
            background_path: None,
            footer: String::new(),
            jpeg_quality: 92,
        }
    }
}

/// Metadata printed into the contact sheet header/footer.
#[derive(Debug, Clone, Default)]
pub struct ContactSheetMeta {
    pub order_id: String,
    pub roll_name: String,
    pub request_user: String,
    pub date: String,
    pub camera: String,
    pub lens: String,
    pub film_stock: String,
    pub film_type: String,
    pub author: String,
    pub copyright: String,
}

/// One rendered RGB8 frame to place onto the contact sheet.
#[derive(Debug, Clone)]
pub struct ContactFrame {
    pub frame: u32,
    pub w: usize,
    pub h: usize,
    pub rgb8: Vec<u8>,
    /// Orientation currently baked into `rgb8` (if known), so the contact sheet can undo
    /// per-frame user rotation cleanly back to the strip's horizontal orientation.
    pub current_orientation: Option<Orientation>,
    /// Optional decoded edge Frame Number Barcode label (`Fns`, e.g. `"1"`, `"1A"`).
    pub fns_label: Option<String>,
}

/// Maximum frames that fit on a single 2:3 sheet for a given scanning mask.
pub fn max_frames_per_sheet(mask: ScanMask) -> usize {
    match mask {
        ScanMask::Full135 => FULL_MAX_FRAMES,
        ScanMask::Half135 => HALF_MAX_FRAMES,
        ScanMask::XPan135 => XPAN_MAX_FRAMES,
    }
}

/// Parse a `#RRGGBB` or `RRGGBB` hex string into `[r, g, b]` with Fuji Green fallback.
pub fn parse_hex_color(hex: &str) -> [u8; 3] {
    let s = hex.trim().trim_start_matches('#');
    if s.len() == 6 {
        if let (Ok(r), Ok(g), Ok(b)) = (
            u8::from_str_radix(&s[0..2], 16),
            u8::from_str_radix(&s[2..4], 16),
            u8::from_str_radix(&s[4..6], 16),
        ) {
            return [r, g, b];
        }
    }
    [0x00, 0x91, 0x5A] // Fuji Green
}

/// Rotate an RGB8 buffer by `0 / 90 / 180 / 270` degrees clockwise losslessly.
pub fn rotate_rgb8_cw(w: usize, h: usize, src: &[u8], deg_cw: u16) -> (usize, usize, Vec<u8>) {
    if w == 0 || h == 0 || src.len() < w * h * 3 {
        return (w, h, src.to_vec());
    }
    match deg_cw % 360 {
        0 => (w, h, src[..w * h * 3].to_vec()),
        90 => {
            let (dw, dh) = (h, w);
            let mut out = vec![0u8; dw * dh * 3];
            for y in 0..h {
                for x in 0..w {
                    let s = (y * w + x) * 3;
                    let dx = h - 1 - y;
                    let dy = x;
                    let d = (dy * dw + dx) * 3;
                    out[d..d + 3].copy_from_slice(&src[s..s + 3]);
                }
            }
            (dw, dh, out)
        }
        180 => {
            let mut out = vec![0u8; w * h * 3];
            for y in 0..h {
                for x in 0..w {
                    let s = (y * w + x) * 3;
                    let d = ((h - 1 - y) * w + (w - 1 - x)) * 3;
                    out[d..d + 3].copy_from_slice(&src[s..s + 3]);
                }
            }
            (w, h, out)
        }
        270 => {
            // 90 degrees counterclockwise: (x, y) -> (y, w - 1 - x)
            let (dw, dh) = (h, w);
            let mut out = vec![0u8; dw * dh * 3];
            for y in 0..h {
                for x in 0..w {
                    let s = (y * w + x) * 3;
                    let dx = y;
                    let dy = w - 1 - x;
                    let d = (dy * dw + dx) * 3;
                    out[d..d + 3].copy_from_slice(&src[s..s + 3]);
                }
            }
            (dw, dh, out)
        }
        _ => (w, h, src[..w * h * 3].to_vec()),
    }
}

/// Force a contact-sheet thumbnail into horizontal orientation:
/// 1. When `current_orientation` is known, ignores per-frame user rotation by restoring the natural
///    horizontal orientation (`Rot90Cw` for 135F, `Rot0` for 135H).
/// 2. If the image is still vertical (`h > w`) — or if `current_orientation` was unknown — rotates
///    90 degrees counterclockwise (`270° CW`) so every image on the sheet is strictly horizontal.
pub fn normalize_horizontal(frame: &ContactFrame, mask: ScanMask) -> (usize, usize, Vec<u8>) {
    let (mut w, mut h, mut buf) = if let Some(cur) = frame.current_orientation {
        let target = match mask {
            ScanMask::Full135 | ScanMask::XPan135 => Orientation::Rot90Cw,
            ScanMask::Half135 => Orientation::Rot0,
        };
        let delta_cw = (target.degrees() + 360 - cur.degrees()) % 360;
        rotate_rgb8_cw(frame.w, frame.h, &frame.rgb8, delta_cw)
    } else {
        (frame.w, frame.h, frame.rgb8.clone())
    };
    if h > w {
        // Rotate 90 degrees counterclockwise for any remaining vertical picture
        let (nw, nh, nb) = rotate_rgb8_cw(w, h, &buf, 270);
        w = nw;
        h = nh;
        buf = nb;
    }
    (w, h, buf)
}

/// High-quality area-box / bilinear RGB8 resizer (used for thumbnails and background templates).
fn resize_rgb8(sw: usize, sh: usize, src: &[u8], dw: usize, dh: usize) -> Vec<u8> {
    if sw == 0 || sh == 0 || dw == 0 || dh == 0 || src.len() < sw * sh * 3 {
        return vec![0u8; dw * dh * 3];
    }
    if sw == dw && sh == dh {
        return src[..sw * sh * 3].to_vec();
    }
    let mut out = vec![0u8; dw * dh * 3];
    if dw <= sw && dh <= sh {
        // Area-box downsampling (crisp, alias-free contact thumbnails)
        let sx_scale = sw as f64 / dw as f64;
        let sy_scale = sh as f64 / dh as f64;
        for dy in 0..dh {
            let y0 = (dy as f64 * sy_scale).floor() as usize;
            let y1 = (((dy + 1) as f64 * sy_scale).ceil() as usize).max(y0 + 1).min(sh);
            for dx in 0..dw {
                let x0 = (dx as f64 * sx_scale).floor() as usize;
                let x1 = (((dx + 1) as f64 * sx_scale).ceil() as usize).max(x0 + 1).min(sw);
                let mut acc = [0u64; 3];
                let mut cnt = 0u64;
                for sy in y0..y1 {
                    let row = sy * sw;
                    for sx in x0..x1 {
                        let i = (row + sx) * 3;
                        acc[0] += src[i] as u64;
                        acc[1] += src[i + 1] as u64;
                        acc[2] += src[i + 2] as u64;
                        cnt += 1;
                    }
                }
                let d = (dy * dw + dx) * 3;
                if cnt > 0 {
                    out[d] = ((acc[0] + cnt / 2) / cnt) as u8;
                    out[d + 1] = ((acc[1] + cnt / 2) / cnt) as u8;
                    out[d + 2] = ((acc[2] + cnt / 2) / cnt) as u8;
                }
            }
        }
    } else {
        // Bilinear upsampling (e.g. background templates or small prescan frames)
        for dy in 0..dh {
            let fy = ((dy as f64 + 0.5) * sh as f64 / dh as f64 - 0.5).clamp(0.0, (sh - 1) as f64);
            let y0 = fy.floor() as usize;
            let y1 = (y0 + 1).min(sh - 1);
            let wy = fy - y0 as f64;
            for dx in 0..dw {
                let fx = ((dx as f64 + 0.5) * sw as f64 / dw as f64 - 0.5).clamp(0.0, (sw - 1) as f64);
                let x0 = fx.floor() as usize;
                let x1 = (x0 + 1).min(sw - 1);
                let wx = fx - x0 as f64;
                let i00 = (y0 * sw + x0) * 3;
                let i10 = (y0 * sw + x1) * 3;
                let i01 = (y1 * sw + x0) * 3;
                let i11 = (y1 * sw + x1) * 3;
                let d = (dy * dw + dx) * 3;
                for c in 0..3 {
                    let top = src[i00 + c] as f64 * (1.0 - wx) + src[i10 + c] as f64 * wx;
                    let bot = src[i01 + c] as f64 * (1.0 - wx) + src[i11 + c] as f64 * wx;
                    out[d + c] = (top * (1.0 - wy) + bot * wy).round().clamp(0.0, 255.0) as u8;
                }
            }
        }
    }
    out
}

/// Simple RGB8 canvas with primitive drawing helpers.
struct Canvas {
    w: usize,
    h: usize,
    rgb: Vec<u8>,
}

impl Canvas {
    fn new(w: usize, h: usize, bg: [u8; 3]) -> Self {
        let mut rgb = vec![0u8; w * h * 3];
        for px in rgb.chunks_exact_mut(3) {
            px.copy_from_slice(&bg);
        }
        Self { w, h, rgb }
    }

    #[inline]
    fn blend_px(&mut self, x: usize, y: usize, col: [u8; 3], alpha: u8) {
        if x < self.w && y < self.h && alpha > 0 {
            let i = (y * self.w + x) * 3;
            if alpha == 255 {
                self.rgb[i..i + 3].copy_from_slice(&col);
            } else {
                let a = alpha as u32;
                let ia = 255 - a;
                for c in 0..3 {
                    self.rgb[i + c] = ((col[c] as u32 * a + self.rgb[i + c] as u32 * ia + 127) / 255) as u8;
                }
            }
        }
    }

    fn fill_rect(&mut self, x: usize, y: usize, w: usize, h: usize, col: [u8; 3]) {
        let x1 = (x + w).min(self.w);
        let y1 = (y + h).min(self.h);
        for py in y..y1 {
            let row = py * self.w;
            for px in x..x1 {
                let i = (row + px) * 3;
                self.rgb[i..i + 3].copy_from_slice(&col);
            }
        }
    }

    fn stroke_rect(&mut self, x: usize, y: usize, w: usize, h: usize, thickness: usize, col: [u8; 3]) {
        if w == 0 || h == 0 || thickness == 0 {
            return;
        }
        self.fill_rect(x, y, w, thickness, col);
        self.fill_rect(x, y + h.saturating_sub(thickness), w, thickness, col);
        self.fill_rect(x, y, thickness, h, col);
        self.fill_rect(x + w.saturating_sub(thickness), y, thickness, h, col);
    }

    fn blit_rgb8(&mut self, dst_x: usize, dst_y: usize, sw: usize, sh: usize, src: &[u8]) {
        if sw == 0 || sh == 0 || src.len() < sw * sh * 3 {
            return;
        }
        let copy_w = sw.min(self.w.saturating_sub(dst_x));
        let copy_h = sh.min(self.h.saturating_sub(dst_y));
        for y in 0..copy_h {
            let s0 = y * sw * 3;
            let d0 = ((dst_y + y) * self.w + dst_x) * 3;
            self.rgb[d0..d0 + copy_w * 3].copy_from_slice(&src[s0..s0 + copy_w * 3]);
        }
    }

    fn blit_rgba8_scaled_fit(&mut self, box_x: usize, box_y: usize, box_w: usize, box_h: usize, sw: usize, sh: usize, rgba: &[u8]) {
        if sw == 0 || sh == 0 || box_w == 0 || box_h == 0 || rgba.len() < sw * sh * 4 {
            return;
        }
        let scale = (box_w as f64 / sw as f64).min(box_h as f64 / sh as f64);
        let dw = ((sw as f64 * scale).round() as usize).max(1).min(box_w);
        let dh = ((sh as f64 * scale).round() as usize).max(1).min(box_h);
        let ox = box_x;
        let oy = box_y + (box_h.saturating_sub(dh)) / 2;
        for dy in 0..dh {
            let fy = ((dy as f64 + 0.5) * sh as f64 / dh as f64 - 0.5).clamp(0.0, (sh - 1) as f64);
            let y0 = fy.floor() as usize;
            let y1 = (y0 + 1).min(sh - 1);
            let wy = fy - y0 as f64;
            for dx in 0..dw {
                let fx = ((dx as f64 + 0.5) * sw as f64 / dw as f64 - 0.5).clamp(0.0, (sw - 1) as f64);
                let x0 = fx.floor() as usize;
                let x1 = (x0 + 1).min(sw - 1);
                let wx = fx - x0 as f64;
                let i00 = (y0 * sw + x0) * 4;
                let i10 = (y0 * sw + x1) * 4;
                let i01 = (y1 * sw + x0) * 4;
                let i11 = (y1 * sw + x1) * 4;
                let mut px = [0u8; 4];
                for c in 0..4 {
                    let top = rgba[i00 + c] as f64 * (1.0 - wx) + rgba[i10 + c] as f64 * wx;
                    let bot = rgba[i01 + c] as f64 * (1.0 - wx) + rgba[i11 + c] as f64 * wx;
                    px[c] = (top * (1.0 - wy) + bot * wy).round().clamp(0.0, 255.0) as u8;
                }
                self.blend_px(ox + dx, oy + dy, [px[0], px[1], px[2]], px[3]);
            }
        }
    }

    fn draw_text(&mut self, x: usize, y: usize, text: &str, scale: usize, bold: bool, col: [u8; 3]) {
        let s = scale.max(1);
        let step = 6 * s + if bold { 1 } else { 0 };
        let mut cx = x;
        for ch in text.chars() {
            let g = glyph_5x7(ch);
            for (row_idx, &bits) in g.iter().enumerate() {
                for col_idx in 0..5 {
                    if (bits & (1 << (4 - col_idx))) != 0 {
                        let px = cx + col_idx * s;
                        let py = y + row_idx * s;
                        self.fill_rect(px, py, s + if bold { 1 } else { 0 }, s, col);
                    }
                }
            }
            cx += step;
        }
    }

    fn measure_text(text: &str, scale: usize, bold: bool) -> usize {
        let n = text.chars().count();
        if n == 0 {
            return 0;
        }
        let s = scale.max(1);
        let step = 6 * s + if bold { 1 } else { 0 };
        n * step - s
    }

    fn draw_text_right(&mut self, right_x: usize, y: usize, text: &str, scale: usize, bold: bool, col: [u8; 3]) {
        let tw = Self::measure_text(text, scale, bold);
        let x = right_x.saturating_sub(tw);
        self.draw_text(x, y, text, scale, bold, col);
    }

    fn draw_text_centered(&mut self, center_x: usize, y: usize, text: &str, scale: usize, bold: bool, col: [u8; 3]) {
        let tw = Self::measure_text(text, scale, bold);
        let x = center_x.saturating_sub(tw / 2);
        self.draw_text(x, y, text, scale, bold, col);
    }
}

/// Clean-room 5x7 crisp bitmap font (ASCII printable characters).
fn glyph_5x7(ch: char) -> [u8; 7] {
    match ch.to_ascii_uppercase() {
        'A' => [0x0E, 0x11, 0x11, 0x1F, 0x11, 0x11, 0x11],
        'B' => [0x1E, 0x11, 0x11, 0x1E, 0x11, 0x11, 0x1E],
        'C' => [0x0E, 0x11, 0x10, 0x10, 0x10, 0x11, 0x0E],
        'D' => [0x1C, 0x12, 0x11, 0x11, 0x11, 0x12, 0x1C],
        'E' => [0x1F, 0x10, 0x10, 0x1E, 0x10, 0x10, 0x1F],
        'F' => [0x1F, 0x10, 0x10, 0x1E, 0x10, 0x10, 0x10],
        'G' => [0x0E, 0x11, 0x10, 0x17, 0x11, 0x11, 0x0F],
        'H' => [0x11, 0x11, 0x11, 0x1F, 0x11, 0x11, 0x11],
        'I' => [0x0E, 0x04, 0x04, 0x04, 0x04, 0x04, 0x0E],
        'J' => [0x07, 0x02, 0x02, 0x02, 0x12, 0x12, 0x0C],
        'K' => [0x11, 0x12, 0x14, 0x18, 0x14, 0x12, 0x11],
        'L' => [0x10, 0x10, 0x10, 0x10, 0x10, 0x10, 0x1F],
        'M' => [0x11, 0x1B, 0x15, 0x15, 0x11, 0x11, 0x11],
        'N' => [0x11, 0x19, 0x15, 0x13, 0x11, 0x11, 0x11],
        'O' => [0x0E, 0x11, 0x11, 0x11, 0x11, 0x11, 0x0E],
        'P' => [0x1E, 0x11, 0x11, 0x1E, 0x10, 0x10, 0x10],
        'Q' => [0x0E, 0x11, 0x11, 0x11, 0x15, 0x12, 0x0D],
        'R' => [0x1E, 0x11, 0x11, 0x1E, 0x14, 0x12, 0x11],
        'S' => [0x0F, 0x10, 0x10, 0x0E, 0x01, 0x01, 0x1E],
        'T' => [0x1F, 0x04, 0x04, 0x04, 0x04, 0x04, 0x04],
        'U' => [0x11, 0x11, 0x11, 0x11, 0x11, 0x11, 0x0E],
        'V' => [0x11, 0x11, 0x11, 0x11, 0x11, 0x0A, 0x04],
        'W' => [0x11, 0x11, 0x11, 0x15, 0x15, 0x1B, 0x11],
        'X' => [0x11, 0x11, 0x0A, 0x04, 0x0A, 0x11, 0x11],
        'Y' => [0x11, 0x11, 0x0A, 0x04, 0x04, 0x04, 0x04],
        'Z' => [0x1F, 0x01, 0x02, 0x04, 0x08, 0x10, 0x1F],
        '0' => [0x0E, 0x11, 0x13, 0x15, 0x19, 0x11, 0x0E],
        '1' => [0x04, 0x0C, 0x04, 0x04, 0x04, 0x04, 0x0E],
        '2' => [0x0E, 0x11, 0x01, 0x06, 0x08, 0x10, 0x1F],
        '3' => [0x1E, 0x01, 0x01, 0x0E, 0x01, 0x01, 0x1E],
        '4' => [0x02, 0x06, 0x0A, 0x12, 0x1F, 0x02, 0x02],
        '5' => [0x1F, 0x10, 0x1E, 0x01, 0x01, 0x11, 0x0E],
        '6' => [0x0E, 0x10, 0x1E, 0x11, 0x11, 0x11, 0x0E],
        '7' => [0x1F, 0x01, 0x02, 0x04, 0x08, 0x08, 0x08],
        '8' => [0x0E, 0x11, 0x11, 0x0E, 0x11, 0x11, 0x0E],
        '9' => [0x0E, 0x11, 0x11, 0x0F, 0x01, 0x02, 0x0C],
        '-' => [0x00, 0x00, 0x00, 0x1F, 0x00, 0x00, 0x00],
        '_' => [0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x1F],
        '.' => [0x00, 0x00, 0x00, 0x00, 0x00, 0x0C, 0x0C],
        ',' => [0x00, 0x00, 0x00, 0x00, 0x04, 0x04, 0x08],
        ':' => [0x00, 0x0C, 0x0C, 0x00, 0x0C, 0x0C, 0x00],
        '/' => [0x01, 0x02, 0x02, 0x04, 0x08, 0x08, 0x10],
        '#' => [0x0A, 0x1F, 0x0A, 0x0A, 0x1F, 0x0A, 0x00],
        '(' => [0x02, 0x04, 0x08, 0x08, 0x08, 0x04, 0x02],
        ')' => [0x08, 0x04, 0x02, 0x02, 0x02, 0x04, 0x08],
        '&' => [0x0C, 0x12, 0x14, 0x08, 0x15, 0x12, 0x0D],
        '+' => [0x00, 0x04, 0x04, 0x1F, 0x04, 0x04, 0x00],
        '|' => [0x04, 0x04, 0x04, 0x04, 0x04, 0x04, 0x04],
        '@' => [0x0E, 0x11, 0x17, 0x15, 0x17, 0x10, 0x0E],
        '©' => [0x0E, 0x11, 0x16, 0x18, 0x16, 0x11, 0x0E],
        '•' | '·' => [0x00, 0x00, 0x0C, 0x0C, 0x00, 0x00, 0x00],
        ' ' => [0x00; 7],
        _ => [0x00; 7],
    }
}

/// Clean-room Fujifilm Frontier-inspired geometric emblem (green badge + crisp film-gate mark).
fn draw_default_fuji_emblem(canvas: &mut Canvas, x: usize, y: usize, h: usize, accent: [u8; 3]) {
    let badge_w = h + 18;
    canvas.fill_rect(x, y, badge_w, h, accent);
    // Film-strip perforation notches along top & bottom inside badge
    let notch_w = (h / 9).max(5);
    let notch_h = (h / 10).max(5);
    let step = (badge_w / 4).max(12);
    for k in 0..4 {
        let nx = x + 8 + k * step;
        if nx + notch_w < x + badge_w - 4 {
            canvas.fill_rect(nx, y + 6, notch_w, notch_h, [255, 255, 255]);
            canvas.fill_rect(nx, y + h - 6 - notch_h, notch_w, notch_h, [255, 255, 255]);
        }
    }
    // Bold geometric "F" monogram centered inside the green badge
    let fs = (h / 14).max(3);
    let fw = Canvas::measure_text("F", fs, true);
    let fh = 7 * fs;
    canvas.draw_text(
        x + (badge_w.saturating_sub(fw)) / 2,
        y + (h.saturating_sub(fh)) / 2,
        "F",
        fs,
        true,
        [255, 255, 255],
    );
}

fn sanitize_ascii_line(s: &str, max_chars: usize) -> String {
    let cleaned: String = s
        .chars()
        .map(|c| if c.is_ascii() || c == '©' || c == '•' || c == '·' { c } else { ' ' })
        .collect();
    let trimmed = cleaned.split_whitespace().collect::<Vec<_>>().join(" ");
    if trimmed.chars().count() > max_chars {
        trimmed.chars().take(max_chars).collect()
    } else {
        trimmed
    }
}

/// Render a single `1800 x 2700` (2:3 vertical) contact sheet page into an RGB8 buffer.
pub fn render_contact_sheet_page(
    frames: &[ContactFrame],
    mask: ScanMask,
    cfg: &ContactSheetConfig,
    meta: &ContactSheetMeta,
    page_num: usize,
    total_pages: usize,
) -> (usize, usize, Vec<u8>) {
    let style = cfg.style.trim().to_ascii_lowercase();
    let dark = style == "dark";
    let minimal = style == "minimal";
    let accent = parse_hex_color(&cfg.accent_hex);

    let bg_col = if dark { [17, 19, 24] } else { [255, 255, 255] };
    let text_primary = if dark { [242, 245, 248] } else { [22, 26, 32] };
    let text_muted = if dark { [156, 166, 180] } else { [92, 100, 112] };
    let rule_col = if dark { [48, 54, 66] } else { [214, 218, 224] };
    let card_bg = if dark { [26, 29, 36] } else { [248, 249, 251] };
    let thumb_border = if dark { [62, 70, 84] } else { [200, 205, 212] };

    let mut canvas = Canvas::new(SHEET_W, SHEET_H, bg_col);

    // Optional custom 2:3 vertical full-page background template image
    let mut has_custom_bg = false;
    if let Some(bg_path) = cfg.background_path.as_ref().filter(|p| !p.as_os_str().is_empty()) {
        if let Ok(img) = image::open(bg_path) {
            let rgb = img.to_rgb8();
            let resized = resize_rgb8(
                rgb.width() as usize,
                rgb.height() as usize,
                rgb.as_raw(),
                SHEET_W,
                SHEET_H,
            );
            canvas.blit_rgb8(0, 0, SHEET_W, SHEET_H, &resized);
            has_custom_bg = true;
        }
    }

    let is_half = mask == ScanMask::Half135;
    let is_xpan = mask == ScanMask::XPan135;
    let cols = if is_xpan { XPAN_COLS } else { SHEET_COLS };
    let rows = if is_half {
        HALF_ROWS
    } else if is_xpan {
        XPAN_ROWS
    } else {
        FULL_ROWS
    };
    let header_h: usize = if is_half { 228 } else { 296 };
    let margin_x: usize = 48;

    // Top accent bar (skipped when lab provides full custom background template)
    if !has_custom_bg && !minimal {
        canvas.fill_rect(0, 0, SHEET_W, 14, accent);
    }

    // Header brand / custom logo (top-left)
    let logo_top = if is_half { 38 } else { 54 };
    let logo_h = if is_half { 96 } else { 114 };
    let mut drew_custom_logo = false;
    if let Some(logo_path) = cfg.logo_path.as_ref().filter(|p| !p.as_os_str().is_empty()) {
        if let Ok(img) = image::open(logo_path) {
            let rgba = img.to_rgba8();
            canvas.blit_rgba8_scaled_fit(
                margin_x,
                logo_top,
                440,
                logo_h,
                rgba.width() as usize,
                rgba.height() as usize,
                rgba.as_raw(),
            );
            drew_custom_logo = true;
        }
    }

    let default_title = if style == "fuji" || style.is_empty() {
        "FUJIFILM"
    } else {
        "INDEX PRINT"
    };
    let title_str = sanitize_ascii_line(
        if cfg.title.trim().is_empty() { default_title } else { cfg.title.trim() },
        28,
    );
    let subtitle_str = sanitize_ascii_line(cfg.subtitle.trim(), 44);

    if !drew_custom_logo {
        if !has_custom_bg && !minimal {
            draw_default_fuji_emblem(&mut canvas, margin_x, logo_top, logo_h, accent);
            let tx = margin_x + logo_h + 44;
            let title_scale = if is_half { 6 } else { 7 };
            canvas.draw_text(tx, logo_top + 8, &title_str, title_scale, true, text_primary);
            if !subtitle_str.is_empty() {
                let sub_y = logo_top + 8 + 7 * title_scale + 18;
                canvas.draw_text(tx, sub_y, &subtitle_str, 3, false, accent);
            }
        } else if !title_str.is_empty() || !subtitle_str.is_empty() {
            let title_scale = if is_half { 6 } else { 7 };
            if !title_str.is_empty() {
                canvas.draw_text(margin_x, logo_top + 8, &title_str, title_scale, true, text_primary);
            }
            if !subtitle_str.is_empty() {
                let sub_y = logo_top + 8 + 7 * title_scale + 18;
                canvas.draw_text(margin_x, sub_y, &subtitle_str, 3, false, text_muted);
            }
        }
    } else if !title_str.is_empty() || !subtitle_str.is_empty() {
        // When a custom logo is loaded, place optional title/subtitle cleanly beneath or beside it
        let sub_y = logo_top + logo_h + 14;
        let combined = if !cfg.title.trim().is_empty() && !subtitle_str.is_empty() {
            format!("{title_str} - {subtitle_str}")
        } else if !cfg.title.trim().is_empty() {
            title_str
        } else {
            subtitle_str
        };
        if !combined.is_empty() && sub_y + 24 < header_h {
            canvas.draw_text(margin_x, sub_y, &combined, 3, false, text_muted);
        }
    }

    // Header roll metadata block (top-right)
    let right_x = SHEET_W - margin_x;
    let order_line = {
        let mut parts = Vec::new();
        if !meta.order_id.trim().is_empty() {
            parts.push(format!("ORDER #{}", meta.order_id.trim()));
        } else if !meta.roll_name.trim().is_empty() {
            parts.push(meta.roll_name.trim().to_string());
        }
        if !meta.date.trim().is_empty() {
            parts.push(meta.date.trim().to_string());
        }
        sanitize_ascii_line(&parts.join("  |  "), 38)
    };
    let user_line = {
        let mut parts = Vec::new();
        if !meta.request_user.trim().is_empty() {
            parts.push(format!("CLIENT: {}", meta.request_user.trim()));
        }
        let mask_tag = match mask {
            ScanMask::Half135 => "135 HALF (24X18)",
            ScanMask::XPan135 => "135 XPAN (24X65)",
            ScanMask::Full135 => "135 FULL (24X36)",
        };
        parts.push(mask_tag.to_string());
        if !meta.film_type.trim().is_empty() {
            parts.push(meta.film_type.trim().to_string());
        }
        sanitize_ascii_line(&parts.join("  |  "), 46)
    };
    let gear_line = {
        let mut parts = Vec::new();
        if !meta.camera.trim().is_empty() {
            parts.push(meta.camera.trim().to_string());
        }
        if !meta.lens.trim().is_empty() {
            parts.push(meta.lens.trim().to_string());
        }
        if !meta.film_stock.trim().is_empty() {
            parts.push(meta.film_stock.trim().to_string());
        }
        if total_pages > 1 {
            parts.push(format!("SHEET {page_num}/{total_pages}"));
        } else {
            parts.push(format!("{} FRAMES", frames.len()));
        }
        sanitize_ascii_line(&parts.join("  |  "), 52)
    };

    let meta_y0 = if is_half { 44 } else { 64 };
    let meta_gap = if is_half { 42 } else { 48 };
    if !order_line.is_empty() {
        canvas.draw_text_right(right_x, meta_y0, &order_line, 4, true, text_primary);
    }
    if !user_line.is_empty() {
        canvas.draw_text_right(right_x, meta_y0 + meta_gap, &user_line, 3, false, text_muted);
    }
    if !gear_line.is_empty() {
        canvas.draw_text_right(right_x, meta_y0 + meta_gap * 2, &gear_line, 3, false, text_muted);
    }

    // Header divider line
    if !has_custom_bg {
        canvas.fill_rect(margin_x, header_h - 4, SHEET_W - margin_x * 2, 2, rule_col);
    }

    // Compute thumbnail grid (6x7 = 42 full, 6x14 = 84 half, 3x8 = 24 XPan panoramic)
    let grid_x = margin_x;
    let grid_w = SHEET_W - margin_x * 2;
    let gap_x: usize = if is_xpan { 24 } else { 16 };
    let cell_w = (grid_w - gap_x * (cols - 1)) / cols;

    let footer_h: usize = 68;
    let grid_top = header_h + if is_half { 20 } else { 36 };
    let grid_bottom = SHEET_H - footer_h - if is_half { 12 } else { 20 };
    let grid_h = grid_bottom.saturating_sub(grid_top);

    let (thumb_max_w, thumb_max_h, label_scale, label_gap, row_pitch) = if is_half {
        // 14 rows across ~2372 px -> row_pitch = 169 px; horizontal thumb up to 204x136 + crisp label
        let pitch = grid_h / rows;
        let lh = 14 + 8; // 2x bitmap font (14px) + padding
        let th = pitch.saturating_sub(lh + 12).min(136);
        let tw = ((th * 3) / 2).min(cell_w - 8);
        (tw, th, 2usize, 6usize, pitch)
    } else if is_xpan {
        // 8 rows x 3 columns -> wide panoramic 65:24 thumbs inside cards
        let pitch = grid_h / rows;
        let tw = cell_w.saturating_sub(16);
        let th = ((tw * 24) / 65).min(pitch.saturating_sub(56));
        (tw, th, 3usize, 14usize, pitch)
    } else {
        // 7 rows across ~2280 px -> row_pitch = 325 px; crisp horizontal 3:2 thumb (262x175) inside card
        let pitch = grid_h / rows;
        let tw = cell_w.saturating_sub(8); // 262 px
        let th = ((tw * 2) / 3).min(pitch.saturating_sub(56)); // 175 px
        (tw, th, 3usize, 14usize, pitch)
    };

    for (idx, cf) in frames.iter().take(cols * rows).enumerate() {
        let r = idx / cols;
        let c = idx % cols;
        let cx = grid_x + c * (cell_w + gap_x);
        let cy = grid_top + r * row_pitch;

        // Normalize every frame into horizontal orientation (ignoring rotation / rotating vertical 90° CCW)
        let (hw, hh, hbuf) = normalize_horizontal(cf, mask);
        if hw == 0 || hh == 0 {
            continue;
        }

        // Fit inside (thumb_max_w, thumb_max_h) preserving aspect ratio
        let scale = (thumb_max_w as f64 / hw as f64).min(thumb_max_h as f64 / hh as f64);
        let dw = ((hw as f64 * scale).round() as usize).max(1).min(thumb_max_w);
        let dh = ((hh as f64 * scale).round() as usize).max(1).min(thumb_max_h);
        let thumb = resize_rgb8(hw, hh, &hbuf, dw, dh);

        let block_h = thumb_max_h + label_gap + 7 * label_scale + if is_half { 4 } else { 14 };
        let by = cy + row_pitch.saturating_sub(block_h) / 2;

        // Subtle card background behind each full-frame slot (skipped on custom full-page bg)
        if !has_custom_bg && !is_half && !minimal {
            canvas.fill_rect(cx, by.saturating_sub(6), cell_w, block_h + 6, card_bg);
            canvas.stroke_rect(cx, by.saturating_sub(6), cell_w, block_h + 6, 1, rule_col);
        }

        let tx = cx + (cell_w.saturating_sub(dw)) / 2;
        let ty = by + (thumb_max_h.saturating_sub(dh)) / 2;
        canvas.blit_rgb8(tx, ty, dw, dh, &thumb);
        canvas.stroke_rect(tx, ty, dw, dh, 1, thumb_border);

        // Frame number label centered below each thumbnail (`01`, `01 (#1)`, ...)
        let lbl = match cf.fns_label.as_deref().filter(|s| !s.is_empty()) {
            Some(fns) => format!("{:02} (#{})", cf.frame, sanitize_ascii_line(fns, 6)),
            None => format!("{:02}", cf.frame),
        };
        let ly = by + thumb_max_h + label_gap;
        canvas.draw_text_centered(cx + cell_w / 2, ly, &lbl, label_scale, !is_half, text_primary);
    }

    // Footer divider & lab note
    let footer_y = SHEET_H - footer_h;
    if !has_custom_bg {
        canvas.fill_rect(margin_x, footer_y, SHEET_W - margin_x * 2, 2, rule_col);
    }
    let footer_left = if !cfg.footer.trim().is_empty() {
        cfg.footer.trim().to_string()
    } else if !meta.copyright.trim().is_empty() {
        meta.copyright.trim().to_string()
    } else if !meta.author.trim().is_empty() {
        format!("PHOTOGRAPHER: {}", meta.author.trim())
    } else {
        "FRONTIER SP500 NATIVE INDEX PRINT".to_string()
    };
    let fl = sanitize_ascii_line(&footer_left, 64);
    if !fl.is_empty() {
        canvas.draw_text(margin_x, footer_y + 22, &fl, 3, false, text_muted);
    }
    let fr = if total_pages > 1 {
        format!("PAGE {page_num} OF {total_pages}")
    } else {
        format!("{} FRAME(S)", frames.len())
    };
    canvas.draw_text_right(right_x, footer_y + 22, &fr, 3, false, text_muted);

    (SHEET_W, SHEET_H, canvas.rgb)
}

/// Write one or more 2:3 vertical contact sheet JPEG files into `out_dir` and return their paths.
///
/// - When `frames.len() <= max_frames_per_sheet(mask)` (42 for 135F, 84 for 135H), writes
///   `{file_prefix}_contact_sheet.jpg`.
/// - When more frames exist, writes `{file_prefix}_contact_sheet_01.jpg`, `_02.jpg`, etc.
pub fn write_contact_sheets(
    out_dir: &Path,
    file_prefix: &str,
    frames: &[ContactFrame],
    mask: ScanMask,
    cfg: &ContactSheetConfig,
    meta: &ContactSheetMeta,
    exif: Option<&ExifInfo>,
) -> Result<Vec<PathBuf>, String> {
    if !cfg.enabled || frames.is_empty() {
        return Ok(vec![]);
    }
    std::fs::create_dir_all(out_dir).map_err(|e| format!("create contact sheet dir: {e}"))?;

    let per_page = max_frames_per_sheet(mask);
    let total_pages = (frames.len() + per_page - 1) / per_page;
    let safe_prefix = if file_prefix.trim().is_empty() { "roll" } else { file_prefix.trim() };
    let quality = cfg.jpeg_quality.clamp(50, 100);
    let mut written = Vec::with_capacity(total_pages);

    for (idx, chunk) in frames.chunks(per_page).enumerate() {
        let page = idx + 1;
        let (w, h, rgb) = render_contact_sheet_page(chunk, mask, cfg, meta, page, total_pages);
        let filename = if total_pages == 1 {
            format!("{safe_prefix}_contact_sheet.jpg")
        } else {
            format!("{safe_prefix}_contact_sheet_{page:02}.jpg")
        };
        let path = out_dir.join(filename);
        let mut buf = Vec::with_capacity((w * h) / 3);
        {
            let mut enc = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut buf, quality);
            enc.encode(&rgb, w as u32, h as u32, image::ExtendedColorType::Rgb8)
                .map_err(|e| format!("encode contact sheet JPEG: {e}"))?;
        }
        if let Some(ex) = exif {
            let with_exif = inject_jpeg_exif(&buf, ex);
            std::fs::write(&path, with_exif).map_err(|e| format!("write contact sheet: {e}"))?;
        } else {
            std::fs::write(&path, buf).map_err(|e| format!("write contact sheet: {e}"))?;
        }
        written.push(path);
    }
    Ok(written)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_frame(frame: u32, w: usize, h: usize, cur: Option<Orientation>) -> ContactFrame {
        let mut rgb8 = vec![0u8; w * h * 3];
        for y in 0..h {
            for x in 0..w {
                let i = (y * w + x) * 3;
                rgb8[i] = ((x * 255) / w.max(1)) as u8;
                rgb8[i + 1] = ((y * 255) / h.max(1)) as u8;
                rgb8[i + 2] = ((frame * 37) % 256) as u8;
            }
        }
        ContactFrame { frame, w, h, rgb8, current_orientation: cur, fns_label: None }
    }

    #[test]
    fn capacities_match_42_full_84_half_and_24_xpan() {
        assert_eq!(max_frames_per_sheet(ScanMask::Full135), 42);
        assert_eq!(max_frames_per_sheet(ScanMask::Half135), 84);
        assert_eq!(max_frames_per_sheet(ScanMask::XPan135), 24);
        assert_eq!(SHEET_W * 3, SHEET_H * 2, "must be exact 2:3 vertical frame");
    }

    #[test]
    fn vertical_frames_rotate_horizontal_ignoring_user_rotation() {
        // 135F user rotated to vertical Rot0 (200x300) -> restored to horizontal 300x200
        let f_rot0 = sample_frame(1, 200, 300, Some(Orientation::Rot0));
        let (w1, h1, _) = normalize_horizontal(&f_rot0, ScanMask::Full135);
        assert_eq!((w1, h1), (300, 200));

        // 135H at default Rot90Cw (154x213 vertical) -> rotated 90° CCW to horizontal 213x154
        let f_half = sample_frame(2, 154, 213, Some(Orientation::Rot90Cw));
        let (w2, h2, _) = normalize_horizontal(&f_half, ScanMask::Half135);
        assert_eq!((w2, h2), (213, 154));

        // Unknown orientation vertical image (120x180) -> rotated 90° CCW to horizontal 180x120
        // Top-left (0,0) of vertical moves to bottom-left (0, w-1) = (0, 119) after 90° CCW.
        let mut f_unk = sample_frame(3, 120, 180, None);
        f_unk.rgb8[0] = 250; f_unk.rgb8[1] = 10; f_unk.rgb8[2] = 20;
        let (w3, h3, b3) = normalize_horizontal(&f_unk, ScanMask::Full135);
        assert_eq!((w3, h3), (180, 120));
        let bl = ((119 * 180) + 0) * 3;
        assert_eq!(&b3[bl..bl + 3], &[250, 10, 20]);
    }

    #[test]
    fn writes_42_full_and_84_half_on_single_2x3_sheet_and_paginates_overflow() {
        let dir = std::env::temp_dir().join("sp500_contact_sheet_test");
        let _ = std::fs::remove_dir_all(&dir);
        let cfg = ContactSheetConfig::default();
        let meta = ContactSheetMeta {
            order_id: "0042".into(),
            roll_name: "0042".into(),
            request_user: "Alice".into(),
            date: "20261217".into(),
            camera: "Contax G2".into(),
            lens: "Planar 45mm f/2".into(),
            film_stock: "Portra 400".into(),
            film_type: "C-41".into(),
            author: "Lab".into(),
            copyright: "Copyright 2026".into(),
        };

        // 42 full-frame pictures -> 1 sheet of 1800x2700
        let f42: Vec<_> = (1..=42).map(|n| sample_frame(n, 180, 120, Some(Orientation::Rot90Cw))).collect();
        let out42 = write_contact_sheets(&dir, "0042", &f42, ScanMask::Full135, &cfg, &meta, None).unwrap();
        assert_eq!(out42.len(), 1);
        assert!(out42[0].ends_with("0042_contact_sheet.jpg"));
        let decoded = image::open(&out42[0]).unwrap();
        assert_eq!((decoded.width(), decoded.height()), (SHEET_W as u32, SHEET_H as u32));

        // 43 full-frame pictures -> 2 sheets (42 + 1)
        let f43: Vec<_> = (1..=43).map(|n| sample_frame(n, 180, 120, Some(Orientation::Rot90Cw))).collect();
        let out43 = write_contact_sheets(&dir, "0043", &f43, ScanMask::Full135, &cfg, &meta, None).unwrap();
        assert_eq!(out43.len(), 2);

        // 84 half-frame pictures -> 1 sheet of 1800x2700
        let h84: Vec<_> = (1..=84).map(|n| sample_frame(n, 120, 160, Some(Orientation::Rot90Cw))).collect();
        let out84 = write_contact_sheets(&dir, "0084", &h84, ScanMask::Half135, &cfg, &meta, None).unwrap();
        assert_eq!(out84.len(), 1);

        // 24 XPan panoramic pictures -> 1 sheet; 25 -> 2 sheets
        let x24: Vec<_> = (1..=24).map(|n| sample_frame(n, 325, 120, Some(Orientation::Rot90Cw))).collect();
        let out24 = write_contact_sheets(&dir, "0024x", &x24, ScanMask::XPan135, &cfg, &meta, None).unwrap();
        assert_eq!(out24.len(), 1);
        let x25: Vec<_> = (1..=25).map(|n| sample_frame(n, 325, 120, Some(Orientation::Rot90Cw))).collect();
        let out25 = write_contact_sheets(&dir, "0025x", &x25, ScanMask::XPan135, &cfg, &meta, None).unwrap();
        assert_eq!(out25.len(), 2);

        // Disabled config writes nothing
        let mut off_cfg = cfg.clone();
        off_cfg.enabled = false;
        let none = write_contact_sheets(&dir, "0099", &f42, ScanMask::Full135, &off_cfg, &meta, None).unwrap();
        assert!(none.is_empty());

        let _ = std::fs::remove_dir_all(&dir);
    }
}
