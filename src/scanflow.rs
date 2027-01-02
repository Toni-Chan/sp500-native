//! Scan operations and the "Quick scan" flow (see docs/SCAN_FLOW.md).
//!
//! Per-roll order (owner-confirmed, firmware-consistent):
//! 1. **Prescan the whole roll forward**, frame 1..N (FIRST_PRESCAN for frame 1, PRESCAN after).
//! 2. The film travels back. The operator adjusts frames **in reverse order** (N..1) and confirms
//!    each one; every confirmed frame is **queued** for fine scan.
//! 3. A scan worker fine-scans the queue in **reverse order, N..1, concurrently with the
//!    adjustment** (it waits if the next frame is not confirmed yet) and writes each output as it
//!    finishes. The FINESCAN request has no direction field [CODE]; the order is the host's.
//!
//! The legacy job-folder + output/print step is skipped: files go straight to the output folder.
//!
//! Labels: request ECs, lengths and the FINESCAN frame/mode fields are [CODE]; all other payload
//! values are zero-filled [ESTIMATE] unless a payload file captured from XP supplies them.
//! Image geometry fields (`geom`) are MOCK-DEFINED; on hardware the block is saved as .bin when
//! the geometry cannot be determined.
use crate::edb::Edb;
use crate::packed::{self, Frame10, PackInfo};
use crate::payload::{finescan, Builder};
use crate::session::EdbClient;
use crate::transport::Transport;
use crate::render::Adjust;
use crate::{dtm, ec, ids, Error, Result};
use std::sync::{Arc, Condvar, Mutex};
use std::collections::HashMap;
use std::path::PathBuf;

/// Offsets of image geometry inside the scan response / completion indication payloads.
/// **MOCK-DEFINED**: the real positions are UNKNOWN (0xb10e has u32x18 at +4 [CODE layout]; one of
/// them probably carries sizes [ESTIMATE]). Determine on hardware by comparing H4 captures with
/// block lengths.
pub mod geom {
    pub const XSIZE: usize = 0x0c;
    pub const YSIZE: usize = 0x10;
    pub const DUMMY: usize = 0x14;
    pub const PLANES: usize = 0x18;
    pub const TAG: usize = 0x1c;
    pub const FRAME: usize = 0x20;
}

/// MOCK-DEFINED image geometry inside the 280 opaque bytes of 0xb10e / 0xb115 (+0x4c..). The tag area
/// (tag / size) of those indications is [CODE], see `prescan.rs`; the geometry position is not.
pub mod pgeom {
    pub const XSIZE: usize = 0x4c;
    pub const YSIZE: usize = 0x50;
    pub const DUMMY: usize = 0x54;
    pub const PLANES: usize = 0x58;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FilmType { ColorNeg, ColorPos, BwNeg }
impl FilmType {
    pub const ALL: [FilmType; 3] = [FilmType::ColorNeg, FilmType::ColorPos, FilmType::BwNeg];
    pub fn label(self) -> &'static str { match self { Self::ColorNeg => "Colour negative", Self::ColorPos => "Colour positive (slide)", Self::BwNeg => "B&W negative" } }
    /// SP500 firmware film-kind word (`PPC25 0x0031bfa2` / `CYA25 Cy_Z35ModeInf.FlmKnd`):
    /// `1 = ColorNeg`, `2 = ColorPos (Reversal / Slide)`, `3 = BwNeg` [CODE].
    pub fn wire_mode(self) -> u16 {
        match self {
            Self::ColorNeg => 1,
            Self::ColorPos => 2,
            Self::BwNeg => 3,
        }
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Carrier { Strip135, Mount135, Aps240 }
impl Carrier {
    pub const ALL: [Carrier; 3] = [Carrier::Strip135, Carrier::Mount135, Carrier::Aps240];
    pub fn label(self) -> &'static str { match self { Self::Strip135 => "135 strip / roll (NC)", Self::Mount135 => "135 mounted slides (SC)", Self::Aps240 => "240 / APS (IX)" } }
}
/// Fine-scan modes = the 4 FINESCAN mode bits (0x400/0x800/0x1000/0x2000) [CODE];
/// their mapping to output sizes is [ESTIMATE].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Resolution { Mode0, Mode1, Mode2, Mode3 }
impl Resolution {
    pub const ALL: [Resolution; 4] = [Resolution::Mode0, Resolution::Mode1, Resolution::Mode2, Resolution::Mode3];
    pub fn bit(self) -> u32 { [0x400, 0x800, 0x1000, 0x2000][self as usize] }
    pub fn label(self) -> &'static str {
        [
            "Mode 0 (1-shot, ~1751x2599)",
            "Mode 1 (2-shot, ~1751x2600)",
            "Mode 2 (4-shot, ~3502x5198)",
            "Mode 3 (8-shot, ~3502x5199)",
        ][self as usize]
    }
}

/// Frontier S2 output definition presets (`FeoRegSize{1,4,16}.INI` and `Ac_FDiAConv output-3.ini`),
/// pairing SP500 piezo scan modes with clean-room 2-stage separable Hamming-sinc LPF + Catmull-Rom
/// bicubic resampling (`FdiaBase.dll!FdiaFilmResize` architecture).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum OutputDefinition {
    /// Raw 1:1 sensor output with no resize; uses the explicitly chosen `Resolution` (`Mode0`/`Mode1`/`Mode2`).
    #[default]
    Native,
    /// True Frontier 1-Base (`600×400`, `FeoRegSize1.INI`): auto-scans Mode 0 (1-shot) and AA downsamples.
    Base1,
    /// True Frontier 4-Base (`1840×1232`, `FeoRegSize4.INI`): auto-scans Mode 1 (2-shot) and AA downsamples.
    Base4,
    /// True Frontier 16-Base (`3360×2240`, `FeoRegSize16.INI`): auto-scans Mode 2 (4-shot) and AA downsamples.
    Base16,
    /// Frontier 10×15" print size (`4500×3000`, `Ac_FDiAConv output-3.ini` 4PW): auto-scans Mode 2 (4-shot) and AA downsamples.
    Print10x15,
    /// Maximum Frontier 12×18" output (`5400×3600`): auto-scans Mode 2 (4-shot); mild +3.9% resample on standard
    /// `3502×5198` or zero-upscale AA (`0.987×`) when `full_gate` (`3646×5470`) is enabled.
    Max12x18,
}

impl OutputDefinition {
    pub const ALL: [OutputDefinition; 6] = [
        Self::Base1,
        Self::Base4,
        Self::Base16,
        Self::Print10x15,
        Self::Max12x18,
        Self::Native,
    ];

    pub fn code(self) -> &'static str {
        match self {
            Self::Native => "native",
            Self::Base1 => "1base",
            Self::Base4 => "4base",
            Self::Base16 => "16base",
            Self::Print10x15 => "10x15",
            Self::Max12x18 => "12x18",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Native => "Native 1:1 (no resize)",
            Self::Base1 => "1-Base (600×400, Mode 0 AA)",
            Self::Base4 => "4-Base (1840×1232, Mode 1 AA)",
            Self::Base16 => "16-Base (3360×2240, Mode 2 AA)",
            Self::Print10x15 => "10×15\" (4500×3000, Mode 2 AA)",
            Self::Max12x18 => "Max 12×18\" (5400×3600, Mode 2)",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "native" | "1:1" | "raw" => Some(Self::Native),
            "1base" | "1-base" | "base1" => Some(Self::Base1),
            "4base" | "4-base" | "base4" | "low" => Some(Self::Base4),
            // Keep legacy "8base" / "med" alias mapping to Base16 for saved settings.json compatibility
            "8base" | "8-base" | "base8" | "med" | "medium" | "16base" | "16-base" | "base16" | "high" => {
                Some(Self::Base16)
            }
            "10x15" | "4pw" | "4500x3000" => Some(Self::Print10x15),
            "12x18" | "max" | "5400x3600" | "64base" | "64-base" => Some(Self::Max12x18),
            _ => None,
        }
    }

    /// Oversampled SP500 fine-scan mode paired with this definition (`None` = use explicit `cfg.resolution`).
    pub fn auto_resolution(self) -> Option<Resolution> {
        match self {
            Self::Base1 => Some(Resolution::Mode0),
            Self::Base4 => Some(Resolution::Mode1),
            Self::Base16 | Self::Print10x15 | Self::Max12x18 => Some(Resolution::Mode2),
            Self::Native => None,
        }
    }

    /// Target output sizing constraint before orientation rotation (`None` = native 1:1).
    /// Full-frame 135 uses exact `3:2` Frontier dimensions; half-frame preserves its natural mask aspect.
    pub fn target_dims(self, mask: crate::payload::ScanMask) -> Option<crate::render::OutputTarget> {
        use crate::payload::ScanMask;
        use crate::render::OutputTarget;
        let (short, long) = match self {
            Self::Native => return None,
            Self::Base1 => (400, 600),
            Self::Base4 => (1232, 1840),
            Self::Base16 => (2240, 3360),
            Self::Print10x15 => (3000, 4500),
            Self::Max12x18 => (3600, 5400),
        };
        match mask {
            ScanMask::Full135 => Some(OutputTarget::Exact { short, long }),
            ScanMask::Half135 => Some(OutputTarget::LongEdge(long)),
            ScanMask::XPan135 => {
                let xpan_long = ((short as f64 * 65.0 / 24.0).round() as usize).max(long);
                Some(OutputTarget::Exact { short, long: xpan_long })
            }
        }
    }

    /// Target long-edge output dimension in pixels before orientation rotation (`None` = native 1:1).
    pub fn target_long_edge(self, mask: crate::payload::ScanMask) -> Option<usize> {
        self.target_dims(mask).map(|t| match t {
            crate::render::OutputTarget::LongEdge(n) => n,
            crate::render::OutputTarget::Exact { long, .. } => long,
        })
    }
}

/// Which prescan request to use. ScanMain has two prescan sequences: `HSearchPI` sends
/// FIRST_PRESCAN_EXECUTION 0x3112 ("fast prescan", FUN_004169c0) and `NSearchPI` sends
/// PRESCAN_EXECUTION 0x310c (FUN_0041d430) [CODE]. Which one a normal 135 roll uses is UNKNOWN.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PrescanKind {
    /// 0x3112 for frame 1 (gives the roll base density 0xb114), 0x310c afterwards. [ESTIMATE default]
    FirstThenNormal,
    /// 0x310c for every frame.
    AllNormal,
    /// 0x3112 for every frame.
    AllFast,
}
impl PrescanKind {
    pub fn fast_for(self, frame: u32) -> bool { match self { Self::FirstThenNormal => frame == 1, Self::AllNormal => false, Self::AllFast => true } }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Format { Jpeg, Tiff16, Png }
impl Format {
    pub const ALL: [Format; 3] = [Format::Jpeg, Format::Tiff16, Format::Png];
    pub fn ext(self) -> &'static str { match self { Self::Jpeg => "jpg", Self::Tiff16 => "tif", Self::Png => "png" } }
    pub fn label(self) -> &'static str { match self { Self::Jpeg => "JPEG (8-bit)", Self::Tiff16 => "TIFF 16-bit", Self::Png => "PNG 8-bit" } }
}

/// Default lab-style roll folder naming template using collected roll fields.
pub const DEFAULT_FOLDER_TEMPLATE: &str = "{ID}_{RequestUser}_{FilmType}_{Date}";

/// Minimum, maximum, and default zero-padded Order ID digit width.
pub const MIN_ORDER_ID_DIGITS: u8 = 3;
pub const MAX_ORDER_ID_DIGITS: u8 = 6;
pub const DEFAULT_ORDER_ID_DIGITS: u8 = 4;

/// Clamp Order ID digit width into `3..=6`.
pub fn clamp_order_id_digits(digits: u8) -> u8 {
    digits.clamp(MIN_ORDER_ID_DIGITS, MAX_ORDER_ID_DIGITS)
}

/// Wrapping modulus `10^digits` for the configured Order ID width (`3..=6`).
pub fn order_id_modulus(digits: u8) -> u32 {
    10u32.pow(clamp_order_id_digits(digits) as u32)
}

/// Format a zero-padded Order ID using `digits` (`3..=6`).
pub fn format_order_id_digits(id: u32, digits: u8) -> String {
    let d = clamp_order_id_digits(digits) as usize;
    let m = order_id_modulus(digits);
    format!("{:0width$}", id % m, width = d)
}

/// Increment an Order ID using `digits` (`3..=6`), wrapping `(10^digits - 1) -> 0`.
pub fn next_order_id_wrapped_digits(id: u32, digits: u8) -> u32 {
    let m = order_id_modulus(digits);
    (id % m + 1) % m
}

/// Format a 4-digit zero-padded Order ID (`0000`..`9999`).
pub fn format_order_id(id: u32) -> String {
    format_order_id_digits(id, DEFAULT_ORDER_ID_DIGITS)
}

/// Increment a 4-digit Order ID (`0000`..`9999`), wrapping `9999 -> 0000`.
pub fn next_order_id_wrapped(id: u32) -> u32 {
    next_order_id_wrapped_digits(id, DEFAULT_ORDER_ID_DIGITS)
}

/// Per-roll photographic & folder metadata (configurable 3–6 digit order ID, requested user,
/// camera, lens, film stock, author, and customizable folder template). Embedded into EXIF + JSON sidecars.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RollMeta {
    /// Incrementing order / roll ID (`0`..`10^order_id_digits - 1`, wraps to `0`).
    pub roll_id: u32,
    /// Zero-padded Order ID digit count (`3..=6`, default `4`).
    pub order_id_digits: u8,
    /// Persistent requested user / customer name for this roll (kept across rolls unless changed).
    pub request_user: String,
    /// Camera body used to shoot this roll (e.g. `"Contax G2"`, `"Nikon FM2"`).
    pub camera: String,
    /// Lens used to shoot this roll (e.g. `"Carl Zeiss Planar 45mm f/2"`).
    pub lens: String,
    /// Optional film stock name (e.g. `"Kodak Portra 400"`, `"Fuji Pro 400H"`).
    pub film_stock: String,
    /// Optional photographer / author name written to EXIF `Artist` (`0x013B`).
    pub author: String,
    /// Optional copyright notice written to EXIF `Copyright` (`0x8298`).
    pub copyright: String,
    /// Optional customizable folder name template using `{ID}`, `{RequestUser}`, `{FilmType}`,
    /// `{FilmStock}`, `{Camera}`, `{Lens}`, `{Date}`, `{Mask}`, `{Author}`, `{Roll}`.
    pub folder_template: Option<String>,
    /// Optional explicit one-off roll folder override; takes precedence if non-empty.
    pub folder_override: Option<String>,
    /// When `true`, write frames into `out_dir/<roll_folder>/` instead of directly into `out_dir/`.
    pub use_roll_subfolder: bool,
}

impl Default for RollMeta {
    fn default() -> Self {
        Self {
            roll_id: 1,
            order_id_digits: DEFAULT_ORDER_ID_DIGITS,
            request_user: String::new(),
            camera: String::new(),
            lens: String::new(),
            film_stock: String::new(),
            author: String::new(),
            copyright: String::new(),
            folder_template: None,
            folder_override: None,
            use_roll_subfolder: false,
        }
    }
}

/// Sanitize a camera/lens/user/folder token into clean, cross-platform filesystem characters
/// (preserves Unicode letters/digits for international customer names while stripping unsafe chars).
pub fn sanitize_folder_token(s: &str) -> String {
    let mut out = String::new();
    let mut prev_sep = false;
    for c in s.trim().chars() {
        let keep = c.is_alphanumeric() || c == '-' || c == '.';
        if keep {
            out.push(c);
            prev_sep = false;
        } else if c == '/' || c == '\\' {
            // Drop lens aperture slash ("f/2" -> "f2") without inserting an ugly underscore
        } else if !prev_sep && !out.is_empty() {
            out.push('_');
            prev_sep = true;
        }
    }
    out.trim_matches(|c| c == '_' || c == '-' || c == '.').to_string()
}

/// Scan `base_dir` for existing subdirectories carrying an incrementing `R<NNN>` roll ID
/// (e.g. `R001_20261215_...` or `20261215_R002_...`) and return `max_id + 1` (minimum `1`).
pub fn next_roll_id(base_dir: &std::path::Path) -> u32 {
    let mut max_id = 0u32;
    let Ok(rd) = std::fs::read_dir(base_dir) else { return 1; };
    for entry in rd.flatten() {
        let Ok(ft) = entry.file_type() else { continue; };
        if !ft.is_dir() { continue; }
        let name = entry.file_name();
        let s = name.to_string_lossy();
        for tok in s.split(|c: char| !c.is_ascii_alphanumeric()) {
            let bytes = tok.as_bytes();
            if bytes.len() >= 2 && (bytes[0] == b'R' || bytes[0] == b'r') && bytes[1..].iter().all(|b| b.is_ascii_digit()) {
                if let Ok(n) = tok[1..].parse::<u32>() {
                    max_id = max_id.max(n);
                }
            }
        }
    }
    max_id.saturating_add(1).max(1)
}

impl RollMeta {
    /// Default folder name for this roll: `R{roll_id:03}_{YYYYMMDD}[_{camera}][_{lens}][_{film_stock}]`.
    pub fn default_folder_name(&self, date: &str, roll_name: &str) -> String {
        let id = self.roll_id.max(1);
        let mut parts = vec![format!("R{id:03}"), date.to_string()];
        let cam = sanitize_folder_token(&self.camera);
        let lns = sanitize_folder_token(&self.lens);
        let stk = sanitize_folder_token(&self.film_stock);
        let rn = sanitize_folder_token(roll_name);
        if !cam.is_empty() { parts.push(cam); }
        if !lns.is_empty() { parts.push(lns); }
        if !stk.is_empty() { parts.push(stk); }
        if parts.len() == 2 && !rn.is_empty() {
            parts.push(rn);
        } else if !rn.is_empty() && !rn.eq_ignore_ascii_case("roll") && !parts.iter().any(|p| p.eq_ignore_ascii_case(&rn)) {
            parts.push(rn);
        }
        parts.join("_")
    }

    /// Expand a customizable folder template such as `{ID}_{RequestUser}_{FilmType}_{Date}`
    /// using all collected roll fields, cleanly collapsing separators around any blank fields.
    pub fn expand_folder_template(
        &self,
        template: &str,
        date: &str,
        roll_name: &str,
        film: FilmType,
        mask: crate::payload::ScanMask,
    ) -> String {
        let id_str = format_order_id_digits(self.roll_id, self.order_id_digits);
        let film_short = match film {
            FilmType::ColorNeg => "C41",
            FilmType::ColorPos => "Slide",
            FilmType::BwNeg => "BW",
        };
        let mask_short = match mask {
            crate::payload::ScanMask::Full135 => "135F",
            crate::payload::ScanMask::Half135 => "135H",
            crate::payload::ScanMask::XPan135 => "135XPAN",
        };
        let req_user = sanitize_folder_token(&self.request_user);
        let cam = sanitize_folder_token(&self.camera);
        let lns = sanitize_folder_token(&self.lens);
        let stk = sanitize_folder_token(&self.film_stock);
        let auth = sanitize_folder_token(&self.author);
        let rn = sanitize_folder_token(roll_name);
        let dt = sanitize_folder_token(date);

        // Parse `{Token}` placeholders case-insensitively
        let mut raw = String::with_capacity(template.len() + 32);
        let chars: Vec<char> = template.chars().collect();
        let mut i = 0;
        while i < chars.len() {
            if chars[i] == '{' {
                if let Some(rel_end) = chars[i + 1..].iter().position(|&c| c == '}') {
                    let key: String = chars[i + 1..i + 1 + rel_end].iter().collect();
                    let val: Option<&str> = match key.trim().to_ascii_lowercase().as_str() {
                        "id" | "orderid" | "order_id" | "rollid" | "roll_id" => Some(&id_str),
                        "requestuser" | "request_user" | "user" | "customer" => Some(&req_user),
                        "filmtype" | "film_type" | "film" => Some(film_short),
                        "filmstock" | "film_stock" | "stock" => Some(&stk),
                        "camera" => Some(&cam),
                        "lens" => Some(&lns),
                        "date" => Some(&dt),
                        "mask" => Some(mask_short),
                        "author" | "artist" => Some(&auth),
                        "roll" | "prefix" => Some(&rn),
                        _ => None,
                    };
                    if let Some(v) = val {
                        raw.push_str(v);
                        i = i + 1 + rel_end + 1;
                        continue;
                    }
                }
            }
            raw.push(chars[i]);
            i += 1;
        }
        // Collapse duplicate separators (`--`, `__`, `_-`, `-_`) produced when an optional token is blank
        let mut collapsed = String::with_capacity(raw.len());
        let mut prev_sep_char: Option<char> = None;
        for c in raw.chars() {
            if c == '-' || c == '_' || c == ' ' {
                if prev_sep_char.is_none() && !collapsed.is_empty() {
                    let s = if c == ' ' { '_' } else { c };
                    collapsed.push(s);
                    prev_sep_char = Some(s);
                }
            } else {
                collapsed.push(c);
                prev_sep_char = None;
            }
        }
        let cleaned = sanitize_folder_token(&collapsed);
        if cleaned.is_empty() { id_str } else { cleaned }
    }

    /// Resolved folder name (using `folder_override` if non-empty, else `folder_template` if set,
    /// else `default_folder_name`).
    pub fn resolved_folder_name(&self, date: &str, roll_name: &str) -> String {
        self.resolved_folder_name_full(date, roll_name, FilmType::ColorNeg, crate::payload::ScanMask::Full135)
    }

    /// Full resolved folder name with film type & mask context for template expansion.
    pub fn resolved_folder_name_full(
        &self,
        date: &str,
        roll_name: &str,
        film: FilmType,
        mask: crate::payload::ScanMask,
    ) -> String {
        if let Some(ov) = &self.folder_override {
            let clean = if ov.contains('{') && ov.contains('}') {
                self.expand_folder_template(ov, date, roll_name, film, mask)
            } else {
                sanitize_folder_token(ov)
            };
            if !clean.is_empty() { return clean; }
        }
        if let Some(tpl) = &self.folder_template {
            if !tpl.trim().is_empty() {
                return self.expand_folder_template(tpl, date, roll_name, film, mask);
            }
        }
        self.default_folder_name(date, roll_name)
    }
}

#[cfg(test)]
mod roll_meta_tests {
    use super::*;

    #[test]
    fn default_folder_includes_roll_id_camera_and_lens_and_increments() {
        let m = RollMeta {
            roll_id: 1,
            order_id_digits: DEFAULT_ORDER_ID_DIGITS,
            request_user: String::new(),
            camera: "Contax G2".into(),
            lens: "Planar 45mm f/2".into(),
            film_stock: "Portra 400".into(),
            author: String::new(),
            copyright: String::new(),
            folder_template: None,
            folder_override: None,
            use_roll_subfolder: true,
        };
        assert_eq!(m.default_folder_name("20261215", "roll"), "R001_20261215_Contax_G2_Planar_45mm_f2_Portra_400");

        let dir = std::env::temp_dir().join(format!("sp500-rollid-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("R001_20261215_Contax_G2")).unwrap();
        std::fs::create_dir_all(dir.join("R003_20261215_Leica_M6")).unwrap();
        assert_eq!(next_roll_id(&dir), 4);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn output_definition_parse_mode_and_targets() {
        use crate::render::OutputTarget;
        assert_eq!(OutputDefinition::parse("1base"), Some(OutputDefinition::Base1));
        assert_eq!(OutputDefinition::parse("4base"), Some(OutputDefinition::Base4));
        assert_eq!(OutputDefinition::parse("4-base"), Some(OutputDefinition::Base4));
        // Legacy alias compatibility
        assert_eq!(OutputDefinition::parse("8base"), Some(OutputDefinition::Base16));
        assert_eq!(OutputDefinition::parse("med"), Some(OutputDefinition::Base16));
        assert_eq!(OutputDefinition::parse("16base"), Some(OutputDefinition::Base16));
        assert_eq!(OutputDefinition::parse("high"), Some(OutputDefinition::Base16));
        assert_eq!(OutputDefinition::parse("10x15"), Some(OutputDefinition::Print10x15));
        assert_eq!(OutputDefinition::parse("4pw"), Some(OutputDefinition::Print10x15));
        assert_eq!(OutputDefinition::parse("12x18"), Some(OutputDefinition::Max12x18));
        assert_eq!(OutputDefinition::parse("64base"), Some(OutputDefinition::Max12x18));
        assert_eq!(OutputDefinition::parse("native"), Some(OutputDefinition::Native));
        assert_eq!(OutputDefinition::parse("1:1"), Some(OutputDefinition::Native));
        assert_eq!(OutputDefinition::parse("bogus"), None);

        let full = crate::payload::ScanMask::Full135;
        let half = crate::payload::ScanMask::Half135;
        assert_eq!(OutputDefinition::Base1.target_dims(full), Some(OutputTarget::Exact { short: 400, long: 600 }));
        assert_eq!(OutputDefinition::Base1.target_dims(half), Some(OutputTarget::LongEdge(600)));
        assert_eq!(OutputDefinition::Base4.target_dims(full), Some(OutputTarget::Exact { short: 1232, long: 1840 }));
        assert_eq!(OutputDefinition::Base4.target_dims(half), Some(OutputTarget::LongEdge(1840)));
        assert_eq!(OutputDefinition::Base16.target_dims(full), Some(OutputTarget::Exact { short: 2240, long: 3360 }));
        assert_eq!(OutputDefinition::Base16.target_dims(half), Some(OutputTarget::LongEdge(3360)));
        assert_eq!(OutputDefinition::Print10x15.target_dims(full), Some(OutputTarget::Exact { short: 3000, long: 4500 }));
        assert_eq!(OutputDefinition::Max12x18.target_dims(full), Some(OutputTarget::Exact { short: 3600, long: 5400 }));
        assert_eq!(OutputDefinition::Native.target_dims(full), None);
        let xpan = crate::payload::ScanMask::XPan135;
        assert_eq!(OutputDefinition::Base1.target_dims(xpan), Some(OutputTarget::Exact { short: 400, long: 1083 }));
        assert_eq!(OutputDefinition::Base4.target_dims(xpan), Some(OutputTarget::Exact { short: 1232, long: 3337 }));
        assert_eq!(OutputDefinition::Base16.target_dims(xpan), Some(OutputTarget::Exact { short: 2240, long: 6067 }));
        assert_eq!(OutputDefinition::Native.target_dims(xpan), None);

        let mut cfg = QuickScanConfig::default();
        assert_eq!(cfg.output_def, OutputDefinition::Native);
        assert!(!cfg.auto_center_frame);
        cfg.resolution = Resolution::Mode0;
        assert_eq!(cfg.effective_resolution(), Resolution::Mode0);
        cfg.output_def = OutputDefinition::Base1;
        assert_eq!(cfg.effective_resolution(), Resolution::Mode0);
        cfg.output_def = OutputDefinition::Base4;
        assert_eq!(cfg.effective_resolution(), Resolution::Mode1);
        cfg.output_def = OutputDefinition::Base16;
        assert_eq!(cfg.effective_resolution(), Resolution::Mode2);
        cfg.output_def = OutputDefinition::Print10x15;
        assert_eq!(cfg.effective_resolution(), Resolution::Mode2);
        cfg.output_def = OutputDefinition::Max12x18;
        assert_eq!(cfg.effective_resolution(), Resolution::Mode2);
    }

    #[test]
    fn order_id_formats_4_digits_wraps_9999_to_0000_and_expands_folder_template() {
        assert_eq!(format_order_id(0), "0000");
        assert_eq!(format_order_id(7), "0007");
        assert_eq!(format_order_id(9999), "9999");
        assert_eq!(next_order_id_wrapped(9998), 9999);
        assert_eq!(next_order_id_wrapped(9999), 0);
        assert_eq!(next_order_id_wrapped(0), 1);

        let m = RollMeta {
            roll_id: 42,
            order_id_digits: DEFAULT_ORDER_ID_DIGITS,
            request_user: "Alice Chen".into(),
            camera: "Contax G2".into(),
            lens: "Planar 45mm f/2".into(),
            film_stock: "Portra 400".into(),
            author: "Lab01".into(),
            copyright: String::new(),
            folder_template: Some("{ID}_{RequestUser}_{FilmType}_{Date}".into()),
            folder_override: None,
            use_roll_subfolder: true,
        };
        assert_eq!(
            m.resolved_folder_name_full("20261217", "0042", FilmType::ColorNeg, crate::payload::ScanMask::Half135),
            "0042_Alice_Chen_C41_20261217"
        );
        // All collected tokens expanded cleanly
        assert_eq!(
            m.expand_folder_template(
                "{ID}_{RequestUser}_{Camera}_{Lens}_{FilmStock}_{Mask}_{Author}_{Date}",
                "20261217", "0042", FilmType::ColorPos, crate::payload::ScanMask::Half135
            ),
            "0042_Alice_Chen_Contax_G2_Planar_45mm_f2_Portra_400_135H_Lab01_20261217"
        );
        // Empty RequestUser collapses double separator cleanly (no "__")
        let mut m2 = m.clone();
        m2.request_user.clear();
        m2.roll_id = 0;
        assert_eq!(
            m2.resolved_folder_name_full("20261217", "0000", FilmType::BwNeg, crate::payload::ScanMask::Full135),
            "0000_BW_20261217"
        );
    }

    #[test]
    fn order_id_supports_3_to_6_digits_and_wraps_per_width() {
        assert_eq!(clamp_order_id_digits(0), 3);
        assert_eq!(clamp_order_id_digits(2), 3);
        assert_eq!(clamp_order_id_digits(5), 5);
        assert_eq!(clamp_order_id_digits(9), 6);

        assert_eq!(format_order_id_digits(999, 3), "999");
        assert_eq!(next_order_id_wrapped_digits(999, 3), 0);
        assert_eq!(format_order_id_digits(0, 3), "000");

        assert_eq!(format_order_id_digits(9999, 4), "9999");
        assert_eq!(next_order_id_wrapped_digits(9999, 4), 0);
        assert_eq!(format_order_id_digits(0, 4), "0000");

        assert_eq!(format_order_id_digits(99999, 5), "99999");
        assert_eq!(next_order_id_wrapped_digits(99999, 5), 0);
        assert_eq!(format_order_id_digits(42, 5), "00042");

        assert_eq!(format_order_id_digits(999999, 6), "999999");
        assert_eq!(next_order_id_wrapped_digits(999999, 6), 0);
        assert_eq!(format_order_id_digits(0, 6), "000000");

        let m = RollMeta {
            roll_id: 42,
            order_id_digits: 5,
            request_user: "Bob".into(),
            folder_template: Some("{ID}_{RequestUser}_{FilmType}_{Date}".into()),
            ..Default::default()
        };
        assert_eq!(
            m.resolved_folder_name_full("20261227", "00042", FilmType::ColorNeg, crate::payload::ScanMask::Full135),
            "00042_Bob_C41_20261227"
        );
    }

    #[test]
    fn regular_100_keeps_fixed_std_scan_range_and_uses_exact_scanmain_pitch() {
        let mut cfg = QuickScanConfig::default();
        assert!(!cfg.auto_center_frame);
        // Even if auto_center_frame is manually toggled on at 100%, CCD ROI stays fixed at STD_SCAN_RANGE
        // and any vertical auto-centering residual routes cleanly to motor shift_001mm.
        cfg.auto_center_frame = true;
        cfg.mag_rate_pct = 100;
        assert_eq!(cfg.effective_ccd_rect_for_frame((48, -64)), (148, 118, 1752, 1300));
        let (abs_100, res_100) = cfg.split_vertical_centering((0, 40));
        assert_eq!(abs_100, 0);
        assert_eq!(res_100, 104); // 40 / 0.3840855 = 104.14 -> 104 (1.04 mm)
        // ScanMain 0x45be20 subtracts Menu 0420 offset using exact 0.768243 / 0.384086 px per 0.01 mm.
        cfg.mask_offset_x_001mm = 100; // +1.00 mm -> -77 CCD X
        cfg.mask_offset_y_001mm = 100; // +1.00 mm -> -38 CCD Y
        assert_eq!(cfg.effective_ccd_rect_for_frame((0, 0)), (71, 80, 1752, 1300));
        // At 85% Bobach, CCD ROI is pinned at (16,16,2016,1504) and vertical offset routes to motor.
        cfg.mask_offset_x_001mm = 0;
        cfg.mask_offset_y_001mm = 0;
        cfg.mag_rate_pct = 85;
        assert_eq!(cfg.effective_ccd_rect_for_frame((0, 96)), (16, 16, 2016, 1504));
        let (abs_dy, res_shift) = cfg.split_vertical_centering((0, 96));
        assert_eq!(abs_dy, 0);
        assert_eq!(res_shift, 250); // 96 / 0.3840855 = 249.94 -> 250 (2.50 mm)
    }
}

/// Menu `0323` AF Function Setup (`NC100AR` carrier): controls when `AF_EXECUTION (0x3106)` runs
/// and whether `0x3110 +0x3c` requests per-frame autofocus.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum AfMode {
    /// Run `AF_EXECUTION (0x3106)` once after prescan (and `+0x3c=1` on first frame / after skips).
    #[default]
    EachFilm,
    /// Run autofocus on every fine-scanned frame (`+0x3c = 1` on every `0x3110`).
    EachFrame,
    /// Disable automatic autofocus commands (manual / carrier-setting only).
    Off,
}

impl AfMode {
    pub fn code(self) -> &'static str {
        match self {
            Self::EachFilm => "each-film",
            Self::EachFrame => "each-frame",
            Self::Off => "off",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::EachFilm => "Each Film",
            Self::EachFrame => "Each Frame",
            Self::Off => "Off",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "each-film" | "each_film" | "film" | "auto" | "on" => Some(Self::EachFilm),
            "each-frame" | "each_frame" | "frame" | "every" => Some(Self::EachFrame),
            "off" | "none" | "disable" | "disabled" => Some(Self::Off),
            _ => None,
        }
    }
}

#[derive(Debug, Clone)]
pub struct QuickScanConfig {
    pub carrier: Carrier,
    pub mask: crate::payload::ScanMask,
    /// Scanner optical magnification (from UnitId `opt_mag`, defaults to `0.584`).
    pub opt_mag: f64,
    pub film: FilmType,
    pub resolution: Resolution,
    pub output_def: OutputDefinition,
    pub format: Format,
    pub jpeg_quality: u8,
    pub also_raw: bool,
    pub prescan_kind: PrescanKind,
    pub out_dir: PathBuf,
    pub roll: String,
    pub frames: u32,
    pub eject_at_end: bool,
    /// Override geometry for blocks (e.g. determined on hardware): xsize, ysize, dummy, planes.
    pub geom_override: Option<PackInfo>,
    /// Payloads captured from the XP software: ec -> full payload (see `load_payload_file`).
    pub payloads: HashMap<u16, Vec<u8>>,
    /// Saved ID files (`idfile::load_unit_file`): INITIALIZE echoes this unit's counters and SetDate as ScanMain does.
    pub unit_dir: Option<PathBuf>,
    /// After INITIALIZE OK: listen this long (read-only) for state / film / message indications.
    pub settle_ms: u32,
    /// Then wait up to this long for a film indication (0xb11e / 0xb11f) or a carrier status report.
    pub film_wait_ms: u32,
    /// Prescan even if neither a film indication nor a carrier report was seen (default false).
    pub prescan_force: bool,
    /// Between PWRON and INITIALIZE, power the film carrier up the way ScanMain does: CY_VERSION_TABLE
    /// 0x3493 then CY_AFC_FEED 0x3440 [CODE ScanMain CScnEvsSSStart states 2..4]. Default true (only ever
    /// sent after an explicit --allow-hw PWRON). Without it the carrier is never powered [CODE fw
    /// zCyMan_0_m0_1e12s1p: Cy_Cmn_CyPowerOn only on 0x3493].
    pub carrier_init: bool,
    /// 135 auto-carrier feed lengths for 0x3440 (ScanMain registry 135AfcFeedFull / 135AfcFeedHalf; clamped
    /// like ScanMain to 3600..4000 / 1900..2000). Default 3810 / 1940 = the values in the Frontier
    /// controller's registry [DATA].
    pub afc_feed: (u16, u16),
    /// How long to wait for the carrier's 0x7493 (carrier power + 1 s + version exchange).
    pub carrier_timeout_ms: u32,
    /// 0.2.15 opt-in experiment (`--exp-intake 3112`): after FRAME_EXECUTION 0x311b, send the intake prescan the
    /// way ScanMain's PI search does it: 0xb138 (eject mode 0, no reply) and then FIRST_PRESCAN_EXECUTION
    /// 0x3112 with +4 = 1, instead of PRESCAN_EXECUTION 0x310c [CODE ScanMain FUN_00414860, FUN_004169c0].
    pub exp_intake_first_prescan: bool,
    /// 0.2.16: wrap film intake (`0x311b FRAME_EXECUTION` + `0x311d FRAME_DECISION`) with real-time strip
    /// scan (`0x3107 RTSCAN_EXECUTION` -> `0x3109 GET_RTSCAN` polling -> `0x310a RTSCAN_COMPLETION`),
    /// matching the working Fujifilm S2 USB trace (`docs/VMWARE_LOG_TRACE_DECODED.md` Cycles 9-10) [DATA].
    pub rtscan_intake: bool,
    /// 0.2.16: send S2 mode/engine setup messages: `0x3130 WRT_MODE` (mode 0 before INITIALIZE, mode 1 before
    /// scanning) and `0xb38a` (sk0 start indication after INITIALIZE) [DATA vmware.log Cycles 6-8].
    pub s2_mode_init: bool,
    /// 0.2.17: send `0x3106 AF_EXECUTION` on the last prescanned frame right before reverse-order `0x3110`
    /// fine scans (`docs/VMWARE_LOG_TRACE_DECODED.md` Cycle 11 #185) [DATA + CODE ScanMain 0x41e66a].
    pub af_before_finescan: bool,
    /// 1.4.0: Menu `0323` autofocus mode (`EachFilm`, `EachFrame`, or `Off`).
    pub af_mode: AfMode,
    /// 1.4.0: Menu `0441` focus offset in `0.01 mm` units (`0` = nominal carrier plane).
    pub focus_offset_001mm: i32,
    /// 1.4.0: Menu `0241` print magnification rate (`50..=200%`; `100` = standard, `85` = Bobach/wide border).
    pub mag_rate_pct: u16,
    /// 1.4.0: Automatically center CCD ROI on detected frame opening during prescan when using Menu `0241` framing.
    pub auto_center_frame: bool,
    /// 1.4.0: Menu `0420` manual horizontal mask center offset in `0.01 mm`.
    pub mask_offset_x_001mm: i32,
    /// 1.4.0: Menu `0420` manual vertical mask center offset in `0.01 mm`.
    pub mask_offset_y_001mm: i32,
    /// Carrier frame-advance mode (`WRT_MODE 0x3130 +0x08` `FrmDtc135`):
    /// `false` = auto optical border detect (`0`), `true` = fixed-pitch feed using `afc_feed` (`1`).
    pub fixed_feed_mode: bool,
    /// 1.4.0: Optional custom output resize target overriding `output_def.target_dims(mask)`.
    pub custom_target: Option<crate::render::OutputTarget>,
    /// 0.2.22: compute per-frame `FineKoryo` LED exposure (`LightexpR/G/B` in `0x3110 +0x28/+0x2c/+0x30`)
    /// from each frame's 241x384 prescan and apply `PreFineLut` 10-bit reconciliation after fine scan
    /// [CODE ExpCorrUtil.dll + DATA vmware_recovery.log]. Default true.
    pub auto_lightexp: bool,
    /// 0.2.22: clean-room IR dust & scratch removal strength (`SCcore!doScratch` equivalent) run on aligned
    /// RGB+IR planes before Mode 2 `doCompose`. Automatically skipped for `FilmType::BwNeg` (silver B&W is
    /// IR-opaque). Default `IrScratchStrength::Normal`.
    pub ir_scratch: packed::IrScratchStrength,
    /// 0.2.23: Phase B Frontier color, tone, scene light-weighting, Hyper-Tone, Hyper-Sharpness,
    /// monotone, and orientation controls (host-side only; identical on prescan & fine scan).
    pub frontier: crate::render::FrontierParams,
    /// 0.2.24: Roll EXIF metadata (camera, lens, film stock), incrementing roll ID, and roll folder naming.
    pub meta: RollMeta,
    /// 0.3.3: Pause after `FRAME_EXECUTION 0x311b` in live `RTSCAN` manual first-frame positioning mode
    /// (`0xb440 CY_FILM_ADJUST`) before locking with `FRAME_DECISION 0x311d`. When `false`, manual positioning
    /// still activates automatically if `FRAME_EXECUTION 0x311b` fails to auto-detect frame 1.
    pub manual_first_frame: bool,
    /// Write per-frame `.json` metadata sidecar next to each exported scan (enabled in CLI & Desktop Debug Mode).
    pub write_sidecar: bool,
    /// Optional scanner-specific 10-bit negative input calibration (`NegaInputProfile`) parsed
    /// from the connected unit's `IdFile` (`0x18..0x1b` / `0x1c..0x1f`). When `None`, falls back
    /// to the generic SP-500 negative input profile (`NegaInputProfile::GENERIC`).
    pub unit_nega_input: Option<crate::render::NegaInputProfile>,
    /// Optional opt-in runtime-loaded official Frontier S2 lookup tables.
    pub frontier_tables: Option<std::sync::Arc<crate::frontier_tables::FrontierTables>>,
    /// Deferred post-scan grading & export: during fine scan, write lossless 10-bit packed RGB frames
    /// (`frame_NNN.sp500raw`) into `cache_dir` and emit in-RAM `Frame10` grading proxies via
    /// `Event::FineCached`, deferring final JPEG/TIFF/PNG/JSON export until roll review completes.
    pub deferred_export: bool,
    /// Temporary cache directory for [`Self::deferred_export`] (falls back to `effective_out_dir` if `None`).
    pub cache_dir: Option<PathBuf>,
}
impl QuickScanConfig {
    /// Resolved roll subfolder name using `meta.folder_override` / `meta.folder_template` (with all
    /// collected fields: `{ID}`, `{RequestUser}`, `{FilmType}`, `{FilmStock}`, `{Camera}`, `{Lens}`,
    /// `{Date}`, `{Mask}`, `{Author}`, `{Roll}`) or `default_folder_name`.
    pub fn resolved_folder_name(&self, date: &str) -> String {
        self.meta.resolved_folder_name_full(date, &self.roll, self.film, self.mask)
    }

    /// Resolved fine-scan resolution accounting for Frontier oversampled output definitions.
    pub fn effective_resolution(&self) -> Resolution {
        self.output_def.auto_resolution().unwrap_or(self.resolution)
    }

    /// Resolved output sizing target before rotation (`custom_target` overrides `output_def`).
    pub fn effective_output_target(&self) -> Option<crate::render::OutputTarget> {
        self.custom_target.or_else(|| self.output_def.target_dims(self.mask))
    }

    /// Effective scanner optical magnification clamped to sane hardware bounds (`0.40..=0.80`).
    pub fn effective_opt_mag(&self) -> f64 {
        let m = self.opt_mag;
        if m.is_finite() && (0.40..=0.80).contains(&m) {
            m
        } else {
            crate::payload::finescan::DEFAULT_OPT_MAG
        }
    }

    /// Split total desired vertical centering (Menu `0420` manual Y offset + optional auto-detected
    /// prescan center offset) into `(absorbed_dy_ccd, residual_shift_001mm)`.
    ///
    /// At regular `100%` (`mag_rate_pct >= 99`), `auto_center_frame` is off by default so Frontier's
    /// fixed `STD_SCAN_RANGE` + Menu `0420` framing is preserved verbatim. At widened/Bobach
    /// magnification (`85%`), the CCD ROI is pinned at `(16, 16, 2016, 1504)`, so auto-centering
    /// routes cleanly to the carrier motor (`FINESCAN_EXECUTION 0x3110 +0x10`) with zero double-counting.
    ///
    /// Sign check: `det_cy > nom_cy` (frame sits lower in raw prescan Y) -> positive `total_dy_ccd`
    /// -> positive `residual_shift_001mm`, which shifts the frame up in both `imaging.rs` and `0x3110`.
    pub fn split_vertical_centering(&self, slot_center_offset: (i32, i32)) -> (i32, i32) {
        let opt_mag = self.effective_opt_mag();
        let ccd_y_per_001mm =
            4.0 * crate::payload::finescan::PRESCAN_Y_PX_PER_MM_AT_UNIT_MAG * opt_mag / 100.0;
        let auto_dy = if self.auto_center_frame { slot_center_offset.1 } else { 0 };
        // ScanMain 0x45be20 subtracts Menu 0420 offset from (total - span) * 0.5.
        let manual_dy = -(self.mask_offset_y_001mm as f64 * ccd_y_per_001mm).round() as i32;
        let total_dy_ccd = manual_dy + auto_dy;
        if total_dy_ccd == 0 {
            return (0, 0);
        }
        let mag = if self.mag_rate_pct == 0 { 100 } else { self.mag_rate_pct.clamp(50, 200) };
        let (_, y0_nom, _, _) = if mag != 100 {
            crate::payload::finescan::ccd_rect_for_mag(self.mask, mag, 0, 0)
        } else {
            self.mask.finescan_ccd_rect()
        };
        let (_, y0_act, _, _) = self.effective_ccd_rect_for_frame(slot_center_offset);
        let absorbed_dy_ccd = y0_act as i32 - y0_nom as i32;
        let residual_dy_ccd = total_dy_ccd - absorbed_dy_ccd;
        if residual_dy_ccd == 0 {
            return (absorbed_dy_ccd, 0);
        }
        let residual_shift_001mm = (residual_dy_ccd as f64 / ccd_y_per_001mm).round() as i32;
        (absorbed_dy_ccd, residual_shift_001mm.clamp(-450, 450))
    }

    /// Effective `0x3110` CCD ROI `(x0, y0, w, h)` for a frame, combining Menu `0241` magnification,
    /// Menu `0420` manual X/Y offset (`0.01 mm`, subtracted per `ScanMain 0x45be20`), and (only on
    /// widened gates `mag_rate_pct < 99`) optional auto-detected center offset.
    ///
    /// For regular `100%` scans (`mag_rate_pct >= 99`), auto-centering NEVER shifts the `0x3110`
    /// CCD ROI so Frontier's fixed `STD_SCAN_RANGE` framing is preserved without pulling white borders.
    pub fn effective_ccd_rect_for_frame(&self, slot_center_offset: (i32, i32)) -> (u32, u32, u32, u32) {
        let mag = if self.mag_rate_pct == 0 { 100 } else { self.mag_rate_pct.clamp(50, 200) };
        let use_auto_on_ccd = self.auto_center_frame && mag < 99;
        let auto_dx = if use_auto_on_ccd { slot_center_offset.0 } else { 0 };
        let auto_dy = if use_auto_on_ccd { slot_center_offset.1 } else { 0 };
        let opt_mag = self.effective_opt_mag();
        let ccd_x_per_001mm = crate::payload::finescan::CCD_X_PX_PER_MM_AT_UNIT_MAG * opt_mag / 100.0;
        let ccd_y_per_001mm =
            4.0 * crate::payload::finescan::PRESCAN_Y_PX_PER_MM_AT_UNIT_MAG * opt_mag / 100.0;
        // ScanMain 0x45be20 subtracts Menu 0420 manual offset from (total - span) * 0.5.
        let off_x_ccd = -(self.mask_offset_x_001mm as f64 * ccd_x_per_001mm).round() as i32 + auto_dx;
        let off_y_ccd = -(self.mask_offset_y_001mm as f64 * ccd_y_per_001mm).round() as i32 + auto_dy;
        if mag != 100 {
            return crate::payload::finescan::ccd_rect_for_mag(self.mask, mag, off_x_ccd, off_y_ccd);
        }
        let (x0, y0, w, h) = self.mask.finescan_ccd_rect();
        if off_x_ccd == 0 && off_y_ccd == 0 {
            return (x0, y0, w, h);
        }
        let max_x0 = (2048i32 - 16 - w as i32).max(16);
        let max_y0 = (1536i32 - 16 - h as i32).max(16);
        let nx0 = (x0 as i32 + off_x_ccd).clamp(16, max_x0) as u32;
        let ny0 = ((y0 as i32 + off_y_ccd).clamp(16, max_y0) as u32 & !1).max(16);
        (nx0, ny0, w, h)
    }

    /// Target output directory for this roll: `out_dir/<roll_folder>` when `meta.use_roll_subfolder`
    /// is enabled, otherwise `out_dir` directly.
    pub fn effective_out_dir(&self, date: &str) -> PathBuf {
        if self.meta.use_roll_subfolder {
            self.out_dir.join(self.resolved_folder_name(date))
        } else {
            self.out_dir.clone()
        }
    }
}
impl Default for QuickScanConfig {
    fn default() -> Self {
        Self { carrier: Carrier::Strip135, mask: crate::payload::ScanMask::Full135, opt_mag: crate::payload::finescan::DEFAULT_OPT_MAG, film: FilmType::ColorNeg, resolution: Resolution::Mode1, output_def: OutputDefinition::Native, format: Format::Jpeg,
               jpeg_quality: 92, also_raw: false, prescan_kind: PrescanKind::FirstThenNormal, out_dir: PathBuf::from("scans"), roll: "roll".into(), frames: 6,
               eject_at_end: false, geom_override: None, payloads: HashMap::new(), unit_dir: None, settle_ms: 8_000, film_wait_ms: 30_000, prescan_force: false,
               carrier_init: true, afc_feed: (3810, 1940), carrier_timeout_ms: 60_000,
               exp_intake_first_prescan: false, rtscan_intake: true, s2_mode_init: true, af_before_finescan: true,
               af_mode: AfMode::EachFilm, focus_offset_001mm: 0, mag_rate_pct: 100, auto_center_frame: false,
               mask_offset_x_001mm: 0, mask_offset_y_001mm: 0, fixed_feed_mode: false, custom_target: None,
               auto_lightexp: true, ir_scratch: packed::IrScratchStrength::Normal,
               frontier: crate::render::FrontierParams::default(),
               meta: RollMeta::default(),
               manual_first_frame: false,
               write_sidecar: true,
               unit_nega_input: None,
               frontier_tables: None,
               deferred_export: false,
               cache_dir: None }
    }
}

/// Text file: one payload per line, `<ec hex> <payload hex bytes...>`, `#` comments. The payload
/// must include the leading src/dst oids, exactly as captured from XP (big-endian wire order).
pub fn load_payload_file(text: &str) -> std::result::Result<HashMap<u16, Vec<u8>>, String> {
    let mut m = HashMap::new();
    for (n, line) in text.lines().enumerate() {
        let line = line.split('#').next().unwrap().trim();
        if line.is_empty() { continue; }
        let mut it = line.split_whitespace();
        let ec_s = it.next().unwrap().trim_start_matches("0x");
        let ec_ = u16::from_str_radix(ec_s, 16).map_err(|e| format!("line {}: ec: {e}", n + 1))?;
        let hex: String = it.collect::<String>();
        if hex.len() % 2 != 0 { return Err(format!("line {}: odd hex length", n + 1)); }
        let b = (0..hex.len()).step_by(2).map(|i| u8::from_str_radix(&hex[i..i + 2], 16)).collect::<std::result::Result<Vec<_>, _>>()
            .map_err(|e| format!("line {}: {e}", n + 1))?;
        m.insert(ec_, b);
    }
    Ok(m)
}

/// Exact SP500 135AFC carrier manual film-positioning actions (`0xb440 CY_FILM_ADJUST`)
/// [CODE LukeCtrl.dll 0x10001680..0x100018cb + ScanMain.exe 0x43d880 + CYA25.cbf 0xe2ce..0xe3ae & 0x2b468..0x2b4de].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FilmAdjustKey {
    /// Fine 25 ms pulse reverse jog (`MicroBackHold` -> sleep 25 ms -> `Release` -> `Stop`).
    FineBack,
    /// Fine 25 ms pulse forward jog (`MicroFwdHold` -> sleep 25 ms -> `Release` -> `Stop`).
    FineFwd,
    /// Key 0 (`[0x02, 0, 0, 0]` -> motor `0x44` / `ev 11` `cur_pos - micro_step`): minute reverse micro-shift.
    MicroBack,
    /// Key 1 (`[0, 0x02, 0, 0]` -> motor `0x41` / `ev 9` `cur_pos + micro_step`): minute forward micro-shift.
    MicroFwd,
    /// Key 2 (`[0, 0, 0x02, 0]` -> motor `0x48` / `ev 12` `cur_pos - frame_pitch`): frame-level reverse shift.
    FrameBack,
    /// Key 3 (`[0, 0, 0, 0x02]` -> motor `0x42` / `ev 10` `cur_pos + frame_pitch`): frame-level forward shift.
    FrameFwd,
    /// Continuous hold-to-jog Key 0 (`[0x01, 0, 0, 0]`, cleared by [`Self::Release`]).
    MicroBackHold,
    /// Continuous hold-to-jog Key 1 (`[0, 0x01, 0, 0]`, cleared by [`Self::Release`]).
    MicroFwdHold,
    /// Continuous hold-to-jog Key 2 (`[0, 0, 0x01, 0]`, cleared by [`Self::Release`]).
    FrameBackHold,
    /// Continuous hold-to-jog Key 3 (`[0, 0, 0, 0x01]`, cleared by [`Self::Release`]).
    FrameFwdHold,
    /// `LukeCtrl::clearCarrierKey` (`[0, 0, 0, 0]`): release active held key.
    Release,
    /// `LukeCtrl::filmStop` (`[1, 1, 1, 1]` -> motor `0x32`): immediate motor stop (also halts `LOD_FLM` `st 3 -> st 5`).
    Stop,
}

impl FilmAdjustKey {
    /// 4-byte key state payload placed at bytes `+4..+8` of the 8-byte `0xb440` EDB
    /// (`[0x31, 0x01, 0x34, 0x01, k0, k1, k2, k3]`).
    /// Value `0x02` executes one discrete step and auto-clears in `CYA25.cbf @0xe3a2`.
    /// Value `0x01` jogs continuously until `[0, 0, 0, 0]` (`Release`) is sent.
    pub fn key_bytes(self) -> [u8; 4] {
        match self {
            Self::FineBack | Self::MicroBackHold => [0x01, 0x00, 0x00, 0x00],
            Self::FineFwd | Self::MicroFwdHold => [0x00, 0x01, 0x00, 0x00],
            Self::MicroBack => [0x02, 0x00, 0x00, 0x00],
            Self::MicroFwd => [0x00, 0x02, 0x00, 0x00],
            Self::FrameBack => [0x00, 0x00, 0x02, 0x00],
            Self::FrameFwd => [0x00, 0x00, 0x00, 0x02],
            Self::FrameBackHold => [0x00, 0x00, 0x01, 0x00],
            Self::FrameFwdHold => [0x00, 0x00, 0x00, 0x01],
            Self::Release => [0x00, 0x00, 0x00, 0x00],
            Self::Stop => [0x01, 0x01, 0x01, 0x01],
        }
    }

    pub fn is_fine_pulse(self) -> bool {
        matches!(self, Self::FineBack | Self::FineFwd)
    }

    pub fn is_motion(self) -> bool {
        !matches!(self, Self::Release | Self::Stop)
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::FineBack => "Fine Back (pulse)",
            Self::FineFwd => "Fine Forward (pulse)",
            Self::MicroBack => "Micro Back",
            Self::MicroFwd => "Micro Forward",
            Self::FrameBack => "Frame Back",
            Self::FrameFwd => "Frame Forward",
            Self::MicroBackHold => "Micro Back (Hold)",
            Self::MicroFwdHold => "Micro Forward (Hold)",
            Self::FrameBackHold => "Frame Back (Hold)",
            Self::FrameFwdHold => "Frame Forward (Hold)",
            Self::Release => "Release",
            Self::Stop => "Stop",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "fine_fwd" | "fine-fwd" | "finefwd" => Some(Self::FineFwd),
            "fine_back" | "fine-back" | "fineback" => Some(Self::FineBack),
            "micro_fwd" | "micro-fwd" | "microfwd" | "right" | "fwd" => Some(Self::MicroFwd),
            "micro_back" | "micro-back" | "microback" | "left" | "back" => Some(Self::MicroBack),
            "frame_fwd" | "frame-fwd" | "framefwd" | "next" => Some(Self::FrameFwd),
            "frame_back" | "frame-back" | "frameback" | "prev" => Some(Self::FrameBack),
            "micro_fwd_hold" | "micro-fwd-hold" => Some(Self::MicroFwdHold),
            "micro_back_hold" | "micro-back-hold" => Some(Self::MicroBackHold),
            "frame_fwd_hold" | "frame-fwd-hold" => Some(Self::FrameFwdHold),
            "frame_back_hold" | "frame-back-hold" => Some(Self::FrameBackHold),
            "release" | "clear" => Some(Self::Release),
            "stop" => Some(Self::Stop),
            _ => None,
        }
    }
}

/// Decoded live strip frame from `GET_RTSCAN 0x3109` (`121 x 181 = 21,901 B` 8-bit greyscale
/// negative density strip, padded to `21,904 B` on DTM) [DATA vmware.log].
#[derive(Debug, Clone)]
pub struct RtScanFrame {
    pub w: usize,
    pub h: usize,
    pub luma: Vec<u8>,
}

impl RtScanFrame {
    pub const DEFAULT_W: usize = 121;
    pub const DEFAULT_H: usize = 181;
    pub const DEFAULT_PIXELS: usize = Self::DEFAULT_W * Self::DEFAULT_H;
    pub const HALF_W: usize = 121;
    pub const HALF_H: usize = 97;
    pub const HALF_PIXELS: usize = Self::HALF_W * Self::HALF_H;

    pub fn from_dtm_bytes(bytes: &[u8]) -> Option<Self> {
        if bytes.len() >= Self::DEFAULT_PIXELS {
            Some(Self {
                w: Self::DEFAULT_W,
                h: Self::DEFAULT_H,
                luma: bytes[..Self::DEFAULT_PIXELS].to_vec(),
            })
        } else if bytes.len() >= Self::HALF_PIXELS {
            Some(Self {
                w: Self::HALF_W,
                h: Self::HALF_H,
                luma: bytes[..Self::HALF_PIXELS].to_vec(),
            })
        } else {
            None
        }
    }

    pub fn from_dtm_bytes_for_mask(bytes: &[u8], mask: crate::payload::ScanMask) -> Option<Self> {
        let (_, _, w, h) = mask.rtscan_rect();
        let px = w * h;
        if bytes.len() >= px {
            Some(Self { w, h, luma: bytes[..px].to_vec() })
        } else {
            Self::from_dtm_bytes(bytes)
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FrameAlignAction {
    Shift(FilmAdjustKey),
    MaskPress(bool),
    Confirm,
    FinishRoll,
    Cancel,
}

#[derive(Debug, Default)]
pub struct FrameAlignChannel {
    pub active: bool,
    pub queue: std::collections::VecDeque<FrameAlignAction>,
    pub latest_frame: Option<RtScanFrame>,
}

pub type FrameAlignShared = Arc<(Mutex<FrameAlignChannel>, Condvar)>;

pub fn new_frame_align() -> FrameAlignShared {
    Arc::new((Mutex::new(FrameAlignChannel::default()), Condvar::new()))
}

pub fn align_send_key(al: &FrameAlignShared, key: FilmAdjustKey) {
    let (m, cv) = &**al;
    m.lock().unwrap().queue.push_back(FrameAlignAction::Shift(key));
    cv.notify_all();
}

pub fn align_mask_press(al: &FrameAlignShared, press: bool) {
    let (m, cv) = &**al;
    m.lock().unwrap().queue.push_back(FrameAlignAction::MaskPress(press));
    cv.notify_all();
}

pub fn align_confirm(al: &FrameAlignShared) {
    let (m, cv) = &**al;
    m.lock().unwrap().queue.push_back(FrameAlignAction::Confirm);
    cv.notify_all();
}

pub fn align_cancel(al: &FrameAlignShared) {
    let (m, cv) = &**al;
    m.lock().unwrap().queue.push_back(FrameAlignAction::Cancel);
    cv.notify_all();
}

pub fn align_finish_roll(al: &FrameAlignShared) {
    let (m, cv) = &**al;
    m.lock().unwrap().queue.push_back(FrameAlignAction::FinishRoll);
    cv.notify_all();
}

pub fn align_latest_rtscan(al: &FrameAlignShared) -> Option<RtScanFrame> {
    al.0.lock().unwrap().latest_frame.clone()
}

#[derive(Debug, Clone)]
pub enum Event {
    Step(String),
    Warn(String),
    /// Unsolicited carrier status update (`0xb105` / `0x7493`) while a worker is active.
    CarrierStatus(crate::status::CarrierStatus),
    /// Manual first-frame positioning is active (`0xb440` + live `RTSCAN`), either because
    /// `FRAME_EXECUTION 0x311b` could not auto-detect frame 1 (`auto_failed = true`) or the
    /// operator requested manual alignment.
    FrameAlignRequired { reason: String, auto_failed: bool },
    /// Live 8-bit greyscale strip frame pulled from `GET_RTSCAN 0x3109` during film alignment.
    RtScan { frame: RtScanFrame },
    /// Roll-level DX edge-barcode identification (`0xb11e IND_FILM_135`) decoded mid-prescan.
    DxDetected(crate::dx::DxFilm135),
    /// Forward prescan finished for this frame (arrives in order 1..N).
    Prescan { frame: u32, img: Frame10, fns_raw: Option<u16>, fns_label: Option<String> },
    /// Per-frame position re-prescan (`REPRESCAN_EXECUTION 0x310f`) finished with updated preview and
    /// accumulated signed shift offset (`0.01 mm` units).
    RePrescan { frame: u32, img: Frame10, shift_001mm: i32 },
    /// Non-fatal failure during per-frame `REPRESCAN_EXECUTION 0x310f` (previous preview & shift kept).
    RePrescanFailed { frame: u32, error: String },
    PrescanDone { frames: u32 },
    /// The worker needs this frame (next in reverse order) but it is not confirmed yet.
    Waiting { frame: u32 },
    FineStart { frame: u32 },
    /// Display-resolution RGB8 render of the completed fine scan (downsampled cleanly from the
    /// final full-res export) so the UI can replace the low-res prescan preview with the sharp scan.
    FinePreview { frame: u32, full_w: usize, full_h: usize, w: usize, h: usize, rgb8: Vec<u8> },
    /// Deferred-export mode: decoded, IR-cleaned, `PreFineLut`-reconciled 10-bit frame cached losslessly
    /// on disk (`cache_path`) with an in-RAM sharp grading `proxy` (`Frame10`) for live tone/color edits
    /// until final export runs.
    FineCached {
        frame: u32,
        full_w: usize,
        full_h: usize,
        proxy: Frame10,
        cache_path: PathBuf,
        pack_info: PackInfo,
        had_ir: bool,
        raw_cache_paths: Vec<(String, PathBuf)>,
    },
    Saved { frame: u32, path: PathBuf },
    FrameDone { frame: u32 },
    /// Frame skipped via PASS (`Space` / `F9`): no fine scan or export performed.
    FramePassed { frame: u32 },
    /// Autofocus (`AF_EXECUTION 0x3106` or per-frame AF) status indicator.
    AfStatus { active: bool, frame: u32 },
    Done { saved: usize },
    Failed(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FrameState {
    /// Not prescanned yet.
    Pending,
    Prescanned,
    /// Operator is working on it (selected / changed) but has not pressed Enter.
    Adjusting,
    /// Confirmed; in the fine-scan queue.
    Queued,
    Scanning,
    Done,
    /// Staged skip by operator (PASS); reversible via `unpass_frame` until the worker skips past it.
    Passed,
    /// Permanently skipped by the fine-scan worker (cannot be un-passed).
    Skipped,
    Failed,
}
impl FrameState {
    pub fn label(self) -> &'static str {
        match self { Self::Pending => "waiting for prescan", Self::Prescanned => "prescanned", Self::Adjusting => "adjusting", Self::Queued => "confirmed, queued",
                     Self::Scanning => "scanning", Self::Done => "done", Self::Passed => "passed (reversible)", Self::Skipped => "skipped", Self::Failed => "failed" }
    }
}

#[derive(Debug, Clone)]
pub struct FrameSlot {
    pub state: FrameState,
    pub adjust: Adjust,
    /// Optional per-frame Frontier color/tone/scene/Hyper-Tone/sharpness/rotation recipe.
    /// When `Some`, overrides `cfg.frontier` when exporting this frame in `fine_worker`.
    pub frontier: Option<crate::render::FrontierParams>,
    pub outputs: Vec<PathBuf>,
    pub error: Option<String>,
    /// Per-frame prescan exposure & histogram anchor signature (`FineKoryo` -> `0x3110` + `PreFineLut`).
    pub prescan_sig: Option<crate::expcorr::PrescanSignature>,
    /// Signed per-frame film-advance shift offset in `0.01 mm` units (`100` = `1.00 mm`), sent
    /// negated in both `REPRESCAN_EXECUTION 0x310f +0x30` and `FINESCAN_EXECUTION 0x3110 +0x10`.
    pub frame_shift: i32,
    /// Auto-detected CCD centering offset `(dx_ccd, dy_ccd)` computed from the prescan opening.
    pub center_offset_ccd: (i32, i32),
    /// XPan two-half carrier slot & prescan overlap geometry (`Some` only for `ScanMask::XPan135`).
    pub xpan_geom: Option<crate::stitch::XPanFrameGeom>,
    /// Raw per-frame edge Frame Number Barcode (`Fns`, `0xb10e`/`0xb115` `+0x164`).
    pub fns_raw: Option<u16>,
    /// Decoded per-frame edge Frame Number label (e.g. `"1"`, `"1A"`, `"36A"`).
    pub fns_label: Option<String>,
}

/// Shared roll state between the operator side (GUI/CLI) and the fine-scan worker.
#[derive(Debug)]
pub struct Pipeline {
    /// Index = frame number - 1.
    pub frames: Vec<FrameSlot>,
    pub prescan_done: bool,
    pub cancel: bool,
    /// Frame the worker is currently blocked on (not confirmed yet).
    pub waiting_for: Option<u32>,
    pub scanning: Option<u32>,
    pub finished: bool,
    /// Roll-level clear film-base density & channel slope ratios computed across all prescanned frames.
    pub roll_base: Option<crate::render::RollBaseDensity>,
    /// Queued per-frame re-prescan request `(frame, target_shift_001mm)` awaiting execution by `fine_worker`.
    pub pending_represcan: Option<(u32, i32)>,
    /// True while a single-step `REPRESCAN_EXECUTION 0x310f` is queued or executing on the scanner.
    pub represcan_in_flight: bool,
    /// Exact real carrier strip anchor positions (`0.01 mm` relative to slot 1 = `0`) from `0xb10e` `FrmPos`.
    pub xpan_slot_positions_001mm: Vec<i32>,
    /// Roll-level DX edge-barcode identity decoded from `0xb11e` (`IND_FILM_135`).
    pub roll_dx: Option<crate::dx::DxFilm135>,
}
pub type Shared = Arc<(Mutex<Pipeline>, Condvar)>;

pub fn new_pipeline(n: u32) -> Shared {
    let frames = (0..n).map(|_| FrameSlot { state: FrameState::Pending, adjust: Adjust::default(), frontier: None, outputs: vec![], error: None, prescan_sig: None, frame_shift: 0, center_offset_ccd: (0, 0), xpan_geom: None, fns_raw: None, fns_label: None }).collect();
    Arc::new((Mutex::new(Pipeline { frames, prescan_done: false, cancel: false, waiting_for: None, scanning: None, finished: false, roll_base: None, pending_represcan: None, represcan_in_flight: false, xpan_slot_positions_001mm: Vec::new(), roll_dx: None }), Condvar::new()))
}

/// Operator confirms a frame (Enter): it joins the fine-scan queue. Only possible once the whole
/// roll is prescanned. Returns false if the frame cannot be confirmed (yet / any more).
pub fn confirm(sh: &Shared, frame: u32, adjust: Adjust) -> bool {
    let (m, cv) = &**sh;
    let mut g = m.lock().unwrap();
    if !g.prescan_done { return false; }
    let Some(slot) = g.frames.get_mut(frame as usize - 1) else { return false };
    if !matches!(slot.state, FrameState::Prescanned | FrameState::Adjusting) { return false; }
    slot.adjust = adjust;
    slot.state = FrameState::Queued;
    cv.notify_all();
    true
}
/// Operator confirms a frame with both DCMY `Adjust` and per-frame `FrontierParams`.
pub fn confirm_with_frontier(sh: &Shared, frame: u32, adjust: Adjust, frontier: crate::render::FrontierParams) -> bool {
    let (m, cv) = &**sh;
    let mut g = m.lock().unwrap();
    if !g.prescan_done { return false; }
    let Some(slot) = g.frames.get_mut(frame as usize - 1) else { return false };
    if !matches!(slot.state, FrameState::Prescanned | FrameState::Adjusting) { return false; }
    slot.adjust = adjust;
    slot.frontier = Some(frontier);
    slot.state = FrameState::Queued;
    cv.notify_all();
    true
}
/// The operator is working on a frame (selected / sliders moved) but has not confirmed it.
pub fn mark_adjusting(sh: &Shared, frame: u32, adjust: Adjust) {
    let (m, _) = &**sh;
    let mut g = m.lock().unwrap();
    if let Some(slot) = g.frames.get_mut(frame as usize - 1) {
        if matches!(slot.state, FrameState::Prescanned | FrameState::Adjusting) { slot.state = FrameState::Adjusting; slot.adjust = adjust; }
    }
}
/// Update both DCMY `Adjust` and per-frame `FrontierParams` while adjusting.
pub fn mark_adjusting_with_frontier(sh: &Shared, frame: u32, adjust: Adjust, frontier: crate::render::FrontierParams) {
    let (m, _) = &**sh;
    let mut g = m.lock().unwrap();
    if let Some(slot) = g.frames.get_mut(frame as usize - 1) {
        if matches!(slot.state, FrameState::Prescanned | FrameState::Adjusting) {
            slot.state = FrameState::Adjusting;
            slot.adjust = adjust;
            slot.frontier = Some(frontier);
        }
    }
}
/// "Accept all as-is": confirm every frame not yet confirmed, highest frame number first.
pub fn confirm_all(sh: &Shared) -> u32 {
    let (m, cv) = &**sh;
    let mut g = m.lock().unwrap();
    if !g.prescan_done { return 0; }
    let mut n = 0;
    for slot in g.frames.iter_mut().rev() {
        if matches!(slot.state, FrameState::Prescanned | FrameState::Adjusting) { slot.state = FrameState::Queued; n += 1; }
    }
    cv.notify_all();
    n
}
/// Operator skips a frame (`PASS` / Space): marks it `Passed` so `fine_worker` bypasses fine-scanning
/// and exporting it completely. Reversible via [`unpass_frame`] until the worker commits it to `Skipped`.
pub fn pass_frame(sh: &Shared, frame: u32) -> bool {
    let (m, cv) = &**sh;
    let mut g = m.lock().unwrap();
    if !g.prescan_done { return false; }
    let Some(slot) = g.frames.get_mut(frame as usize - 1) else { return false };
    if !matches!(slot.state, FrameState::Prescanned | FrameState::Adjusting) { return false; }
    slot.state = FrameState::Passed;
    cv.notify_all();
    true
}
/// Reverse a staged `PASS` back to `Adjusting` before the fine-scan worker skips past the frame.
pub fn unpass_frame(sh: &Shared, frame: u32) -> bool {
    let (m, cv) = &**sh;
    let mut g = m.lock().unwrap();
    if !g.prescan_done { return false; }
    let Some(slot) = g.frames.get_mut(frame.checked_sub(1).unwrap_or(u32::MAX) as usize) else { return false };
    if slot.state != FrameState::Passed { return false; }
    slot.state = FrameState::Adjusting;
    cv.notify_all();
    true
}
/// Atomically commit a 6-frame batch of `(frame, adjust, frontier, pass)`.
/// Returns `(queued_count, passed_count)`.
pub fn confirm_batch(
    sh: &Shared,
    items: &[(u32, Adjust, Option<crate::render::FrontierParams>, bool)],
) -> (u32, u32) {
    let (m, cv) = &**sh;
    let mut g = m.lock().unwrap();
    if !g.prescan_done { return (0, 0); }
    let mut queued = 0u32;
    let mut passed = 0u32;
    for &(frame, adjust, frontier, pass) in items {
        let Some(slot) = g.frames.get_mut(frame.checked_sub(1).unwrap_or(u32::MAX) as usize) else { continue };
        if !matches!(slot.state, FrameState::Prescanned | FrameState::Adjusting | FrameState::Passed) {
            continue;
        }
        slot.adjust = adjust;
        if let Some(fp) = frontier {
            slot.frontier = Some(fp);
        }
        if pass {
            slot.state = FrameState::Passed;
            passed += 1;
        } else {
            slot.state = FrameState::Queued;
            queued += 1;
        }
    }
    if queued > 0 || passed > 0 {
        cv.notify_all();
    }
    (queued, passed)
}
/// `ALL PASS` (`F9` / `Shift+Space`): skip every remaining unconfirmed frame so the roll finishes
/// immediately after any already-queued fine scans complete.
pub fn pass_all(sh: &Shared) -> u32 {
    let (m, cv) = &**sh;
    let mut g = m.lock().unwrap();
    if !g.prescan_done { return 0; }
    let mut n = 0;
    for slot in g.frames.iter_mut().rev() {
        if matches!(slot.state, FrameState::Prescanned | FrameState::Adjusting) {
            slot.state = FrameState::Passed;
            n += 1;
        }
    }
    cv.notify_all();
    n
}
pub fn request_cancel(sh: &Shared) { let (m, cv) = &**sh; m.lock().unwrap().cancel = true; cv.notify_all(); }

/// Store a signed per-frame film-advance shift (`0.01 mm` units) on an editable frame slot without
/// interrupting the scanner during preview. The stored offset is applied directly on the scanner
/// when `fine_worker` executes `FINESCAN_EXECUTION 0x3110 +0x10` for that frame.
pub fn set_frame_shift(sh: &Shared, frame: u32, shift_001mm: i32) -> bool {
    let (m, _) = &**sh;
    let mut g = m.lock().unwrap();
    let Some(slot) = g.frames.get_mut(frame.checked_sub(1).unwrap_or(usize::MAX as u32) as usize) else {
        return false;
    };
    if !matches!(slot.state, FrameState::Prescanned | FrameState::Adjusting) {
        return false;
    }
    slot.frame_shift = shift_001mm;
    slot.state = FrameState::Adjusting;
    true
}

/// Paced single-step per-frame re-prescan request (`REPRESCAN_EXECUTION 0x310f`): queues a physical
/// film-advance shift for `frame` to `target_shift_001mm` (in `0.01 mm` units). Returns `false` if
/// another re-prescan is already in flight, prescan isn't done, or the frame is already locked
/// (`Queued` / `Scanning` / `Done` / `Passed` / `Failed`).
pub fn request_represcan(sh: &Shared, frame: u32, target_shift_001mm: i32) -> bool {
    let (m, cv) = &**sh;
    let mut g = m.lock().unwrap();
    if !g.prescan_done || g.cancel || g.finished || g.represcan_in_flight || g.pending_represcan.is_some() {
        return false;
    }
    let Some(slot) = g.frames.get_mut(frame.checked_sub(1).unwrap_or(usize::MAX as u32) as usize) else {
        return false;
    };
    if !matches!(slot.state, FrameState::Prescanned | FrameState::Adjusting) {
        return false;
    }
    slot.state = FrameState::Adjusting;
    g.represcan_in_flight = true;
    g.pending_represcan = Some((frame, target_shift_001mm));
    cv.notify_all();
    true
}

/// True while a per-frame `REPRESCAN_EXECUTION 0x310f` is queued or executing on the scanner.
pub fn is_represcan_busy(sh: &Shared) -> bool {
    sh.0.lock().unwrap().represcan_in_flight
}

/// A fetched image block.
#[derive(Debug, Clone)]
pub struct Block {
    pub bytes: Vec<u8>,
    pub geom: Option<PackInfo>,
    pub tag: u32,
    /// Real hardware prescan wire format (interleaved u16 LE 10-bit RGB, no header; e.g. 241x384 = 555,264 B) [DATA].
    pub raw_rgb16: Option<(usize, usize)>,
    /// Real hardware fine-scan CCD `(w, h)` for 4-plane 3x10-bit packed honeycomb (`Mode 0/1/2/3`) [CODE].
    pub finescan_ccd: Option<(usize, usize)>,
    /// Fine-scan mode (`0..=3`) used when capturing this block (selects 1/2/4-shot honeycomb decode).
    pub finescan_mode: Option<u32>,
    /// Area A ("Rectify") bytes pulled from `0x7110` alongside Area B (Image).
    pub rectify_bytes: Option<Vec<u8>>,
    /// Signed hardware prescan LED exposure offset `[R, G, B]` in `0.001 D` from `0xb10e`/`0xb115`/`0x710f` Area A.
    pub prescan_exp_rgb: Option<[i32; 3]>,
    /// Signed hardware fine-scan LED exposure readback `[R, G, B]` in `0.001 D` from `0x7110` Area B.
    pub finescan_exp_rgb: Option<[i32; 3]>,
}

impl Block {
    /// Decode the block into a 10-bit `Frame10`, trying:
    /// 1. Real-hardware fine-scan 4-plane 3x10-bit honeycomb (`finescan_ccd`, Mode 0/1/2/3) [CODE ScanMain + SCcore.dll],
    /// 2. Explicit packed 3x10-bit (`geom`: mock or `--geom`),
    /// 3. Raw interleaved 16-bit LE 10-bit RGB (`raw_rgb16` or exact 241x384 prescan byte length) [DATA].
    pub fn decode_frame(&self) -> Option<Frame10> {
        self.decode_frame_with_ir(packed::IrScratchStrength::Off).map(|(f, _)| f)
    }

    /// Decode the block with optional IR dust & scratch removal (`SCcore!doScratch` equivalent run on
    /// aligned RGB+IR planes before Mode 2 `compose_2plane`).
    pub fn decode_frame_with_ir(&self, ir_strength: packed::IrScratchStrength) -> Option<(Frame10, packed::IrCleanStats)> {
        self.decode_frame_full(ir_strength).map(|(f, ir, _)| (f, ir))
    }

    /// Decode the block with sub-pixel inter-shot alignment and optional IR dust & scratch removal,
    /// returning `(frame, ir_stats, align_stats)`.
    pub fn decode_frame_full(
        &self,
        ir_strength: packed::IrScratchStrength,
    ) -> Option<(Frame10, packed::IrCleanStats, packed::ShotAlignStats)> {
        if let Some((w, h)) = self.finescan_ccd {
            let mode = self.finescan_mode.unwrap_or(0);
            if let Ok(res) = packed::unpack_finescan_with_stats(&self.bytes, w, h, mode, ir_strength, true) {
                return Some(res);
            }
        }
        if let Some(pi) = self.geom {
            if let Ok(mut f) = packed::unpack(&self.bytes, &pi, true) {
                let st = packed::remove_dust_ir(&mut f, ir_strength);
                return Some((f, st, packed::ShotAlignStats::default()));
            }
        }
        if let Some((w, h)) = self.raw_rgb16 {
            if self.bytes.len() == w * h * 6 {
                if let Ok(f) = packed::unpack_u16le_rgb(&self.bytes, w, h) {
                    return Some((f, packed::IrCleanStats::default(), packed::ShotAlignStats::default()));
                }
            }
        }
        if self.bytes.len() == crate::payload::prescan::DEFAULT_BYTES {
            return packed::unpack_u16le_rgb(&self.bytes, crate::payload::prescan::DEFAULT_WIDTH, crate::payload::prescan::DEFAULT_HEIGHT)
                .ok()
                .map(|f| (f, packed::IrCleanStats::default(), packed::ShotAlignStats::default()));
        }
        if self.bytes.len() == crate::payload::prescan::HALF_BYTES {
            return packed::unpack_u16le_rgb(&self.bytes, crate::payload::prescan::HALF_WIDTH, crate::payload::prescan::HALF_HEIGHT)
                .ok()
                .map(|f| (f, packed::IrCleanStats::default(), packed::ShotAlignStats::default()));
        }
        None
    }
}

fn rd32(p: &[u8], o: usize) -> u32 { p.get(o..o + 4).map(|s| u32::from_be_bytes([s[0], s[1], s[2], s[3]])).unwrap_or(0) }

fn plausible_geom(pi: PackInfo) -> bool { pi.xsize > pi.dummy && pi.xsize % 3 == 0 && pi.xsize < 20000 && pi.ysize > 0 && pi.ysize < 20000 && (pi.planes == 3 || pi.planes == 4) }

/// Geometry + tag at the MOCK-DEFINED `geom` offsets (fine-scan replies of the mock).
pub fn geom_from(p: &[u8]) -> Option<(PackInfo, u32)> {
    let pi = PackInfo { xsize: rd32(p, geom::XSIZE) as usize, ysize: rd32(p, geom::YSIZE) as usize, dummy: rd32(p, geom::DUMMY) as usize, planes: rd32(p, geom::PLANES) as usize };
    plausible_geom(pi).then_some((pi, rd32(p, geom::TAG)))
}
/// Geometry at the MOCK-DEFINED `pgeom` offsets of a prescan completion.
pub fn pgeom_from(p: &[u8]) -> Option<PackInfo> {
    let pi = PackInfo { xsize: rd32(p, pgeom::XSIZE) as usize, ysize: rd32(p, pgeom::YSIZE) as usize, dummy: rd32(p, pgeom::DUMMY) as usize, planes: rd32(p, pgeom::PLANES) as usize };
    plausible_geom(pi).then_some(pi)
}

/// What the scanner reported after INITIALIZE (read-only observation, see `Scanner::settle`).
#[derive(Debug, Clone, Default)]
pub struct Readiness {
    /// gmb root state of the last 0xb105 (+0x38), if any arrived.
    pub gmb_state: Option<u32>,
    /// The carrier block of the last 0xb105 was not all zero.
    pub carrier_reported: bool,
    /// Decoded carrier block of the last 0xb105 (or 0x7493).
    pub carrier: Option<crate::status::CarrierStatus>,
    /// The carrier reported a serial-link error (0xb129 0x14b4 or the error bits in its status block).
    pub carrier_link_error: bool,
    /// Film indication seen (0xb11e 135 / 0xb11f 240).
    pub film: Option<u16>,
    /// Decoded 0xb105 / 0xb129 / film lines, in order.
    pub notes: Vec<String>,
    /// Calibration ("white adjustment") request level from the last 0xb105 [CODE ScanMain FUN_0044b3d0].
    pub calibration: Option<crate::status::CalibrationStatus>,
    /// Scanner startup word at `0xb105 +0x3c` (`1` = starting, `2` = ready/calibrated).
    pub startup_word: Option<u32>,
    /// Currently active (uncleared) `0xb129` error/warning entries decoded via `ErrorScn.tbl`.
    pub active_errors: Vec<crate::status::ErrorInfo>,
    /// True while carrier data download/upload (`0x15ed`/`0x15ee`) is in progress after reseating.
    pub carrier_syncing: bool,
    /// Latched when a film-stuck / jam / film-remains / middle-lane `0xb129` arrives.
    /// Clears only after the carrier is actually removed (`carrier_removed_since_jam`) and
    /// reinstalled empty and ready (`c.ready() && !c.film_in_carrier() && c.film_state_nibble() == 0`).
    pub film_jam_active: bool,
    /// True once carrier removal / link drop / unready status was seen after `film_jam_active` latched.
    pub carrier_removed_since_jam: bool,
}
impl Readiness {
    /// Carrier is online, not syncing, has no link error, and reports no film inside (or is MFC-10AR).
    pub fn carrier_empty_and_ready(&self) -> bool {
        !self.carrier_link_error
            && !self.carrier_syncing
            && self.carrier.map_or(false, |c| {
                c.ready() && (c.is_mfc() || (!c.film_in_carrier() && c.film_state_nibble() == 0))
            })
    }
    /// True when no carrier fault, sync, or latched film jam blocks starting the next roll.
    pub fn is_normal_for_next_roll(&self) -> bool {
        !self.carrier_link_error
            && !self.carrier_syncing
            && !self.film_jam_active
            && !self.active_errors.iter().any(|e| e.requires_carrier_reseat)
    }
    /// Film indication, or a carrier that is identified, initialised and has no link error or jam.
    /// (0.2.5 accepted any non-zero carrier block; the 0.2.5 hardware run showed a block that only
    /// carried the link-error bits, so that is no longer enough.)
    pub fn ready_for_prescan(&self) -> bool {
        self.is_normal_for_next_roll()
            && (self.film.is_some() || self.carrier.map_or(false, |c| c.ready()))
    }
    /// True if any active error requires physically removing & reinstalling the carrier tray
    /// (e.g. carrier removed, serial link error, film jam, or missing half-frame mask).
    pub fn needs_carrier_recovery(&self) -> bool {
        self.carrier_link_error
            || self.film_jam_active
            || self.active_errors.iter().any(|e| e.requires_carrier_reseat)
    }
    /// Most recent active error (if any).
    pub fn latest_error(&self) -> Option<crate::status::ErrorInfo> {
        self.active_errors.last().copied()
    }
    pub fn carrier_text(&self) -> String {
        match (&self.carrier, self.carrier_link_error) {
            (_, true) => format!("LINK ERROR (the scanner cannot talk to the film carrier: message 0x14b4{})",
                self.carrier.map(|c| format!("; {}", c.describe())).unwrap_or_default()),
            (Some(c), _) if c.ready() => format!("ready ({})", c.describe()),
            (Some(c), _) if !c.all_zero() => format!("reported but NOT ready ({})", c.describe()),
            _ => "has not reported (carrier block all zero / no 0xb105)".into(),
        }
    }
    pub fn summary(&self) -> String {
        format!("gmb state {}; carrier {}; film {}", self.gmb_state.map(|s| s.to_string()).unwrap_or_else(|| "not reported".into()),
            self.carrier_text(), self.film.map(|e| ec::name(e).to_string()).unwrap_or_else(|| "no film indication".into()))
    }
}

pub struct Scanner<T: Transport> { pub c: EdbClient<T>, pub film_seen: Option<u16>,
    /// Last calibration level decoded from 0xb105, and whether level 2 (calibration requested) was seen.
    pub calib_level: Option<u16>, others: std::collections::VecDeque<Edb>, pub calib_last: Option<crate::status::CalibrationStatus>, pub calib_requested: bool,
    /// Last mask sent via `NoticeMask2Gmb (0xb38a)` so intake avoids sending redundant `0xb38a` notifications.
    pub last_notified_mask: Option<crate::payload::ScanMask>,
    /// Most recent `135AfcFeedFull` (`0.01 mm`) sent via `CY_AFC_FEED 0x3440` (default `3810`).
    pub active_afc_feed_full: u16 }

impl<T: Transport> Scanner<T> {
    pub fn new(c: EdbClient<T>) -> Self { Self { c, film_seen: None, calib_level: None, others: Default::default(), calib_last: None, calib_requested: false, last_notified_mask: None, active_afc_feed_full: 3810 } }
    fn o() -> (u16, u16) { (ids::oid::PC_SCANMAIN, ids::oid::GMB_MAIN) }

    fn payload(&self, cfg: Option<&QuickScanConfig>, ec_: u16, len: usize) -> Vec<u8> {
        if let Some(p) = cfg.and_then(|c| c.payloads.get(&ec_)) { return p.clone(); }
        let (o, g) = Self::o();
        Builder::new(o, g).pad_to(len).finish()
    }

    fn req(&mut self, ec_: u16, payload: Vec<u8>, timeout_ms: u32) -> Result<Edb> {
        let r = self.c.request_timeout(ids::oid::GMB_MAIN, ec_, payload, timeout_ms)?;
        let st = rd32(&r.payload, 4);
        if st != 0 {
            let why = if r.ec == 0x7102 { "INITIALIZE FAILED (hardware 0.2.3: the scanner's UPLOAD 0x3128 was not answered in time)" } else { "meaning UNKNOWN; non-zero is treated as an error" };
            self.c.log.note(format!("{} returned result {st:#x}: {why}", ec::name(r.ec)));
        }
        Ok(r)
    }

    /// Link-up: announce our oids (ScanMain 0x3101 + PC rtcsrv 0x1021) and ask for the scanner's main object. Routing only.
    pub fn link_up(&mut self) -> Result<bool> {
        self.c.notify_route(ids::oid::PC_SCANMAIN)?;
        self.c.notify_route(crate::nn::pc::RTCSRV)?;
        self.c.resolve_route(ids::oid::GMB_MAIN)?;
        let _ = self.c.listen(1500)?;
        Ok(self.c.remote_oids.contains(&ids::oid::GMB_MAIN))
    }
    /// PWRON; returns the reply whatever its status (callers decode it). While waiting, scanner-initiated
    /// requests (0x3128 UPLOAD) are serviced by the session.
    pub fn power_on_raw(&mut self) -> Result<Edb> {
        let p = self.payload(None, ec::PWRON, 4);
        let r = self.req(ec::PWRON, p, 60_000)?;
        if r.payload.len() >= 12 { self.c.unit_id4 = Some([r.payload[8], r.payload[9], r.payload[10], r.payload[11]]); }
        Ok(r)
    }
    pub fn initialize_raw(&mut self, cfg: Option<&QuickScanConfig>) -> Result<Edb> {
        let mut p = self.payload(cfg, ec::INITIALIZE, 0x24);
        // PWRON has just reported the serial. Zeros here blank the unit's SetDate [DATA: hardware, v1.5.1].
        let saved = cfg.filter(|c| !c.payloads.contains_key(&ec::INITIALIZE)).and_then(|c| c.unit_dir.as_deref()).zip(self.c.unit_id4);
        if let Some((dir, id4)) = saved {
            let serial = crate::idfile::serial_from_pwron_id4(id4);
            match crate::idfile::load_unit_file(dir, serial) {
                Ok(Some(f)) => {
                    p[4..0x24].copy_from_slice(&f.initialize_params());
                    self.c.log.note(format!("INITIALIZE: using the saved profile of unit {serial}"));
                }
                Ok(None) => self.c.log.warn(format!("INITIALIZE: no saved profile for unit {serial}; sending zeros, which blanks its setup date")),
                Err(e) => return Err(Error::Refused(format!("INITIALIZE not sent: the saved scanner profile cannot be used ({e})"))),
            }
        }
        let r = self.req(ec::INITIALIZE, p, 60_000)?;
        // 0.2.19: Fujifilm S2 only sends 0xb38a (sk0 start) once the carrier is up without a link
        // error; if 0x14b4 is active, S2 waits for carrier re-seat uploads first and sends 0xb38a
        // immediately after 0xb105 reports the carrier ready [DATA vmware_recovery.log L2305-L2316].
        if rd32(&r.payload, 4) == 0 && cfg.map_or(true, |c| c.s2_mode_init) && !self.carrier_link_error_seen() {
            let _ = self.sk_start_ind();
        }
        Ok(r)
    }
    /// PWRON; a non-zero status is an error (`Error::Device(status)`) [0 = OK: CODE; hardware 0.2.3: PWRON 0].
    pub fn power_on(&mut self) -> Result<Edb> { let r = self.power_on_raw()?; Self::ok_status(r) }
    /// INITIALIZE; status 1 = failed (hardware 0.2.3: the scanner's UPLOAD was not serviced) -> `Error::Device(1)`.
    pub fn initialize(&mut self, cfg: Option<&QuickScanConfig>) -> Result<Edb> { let r = self.initialize_raw(cfg)?; Self::ok_status(r) }
    fn ok_status(r: Edb) -> Result<Edb> { match rd32(&r.payload, 4) { 0 => Ok(r), st => Err(Error::Device(st)) } }

    /// Most recent decoded [`CarrierStatus`] from `0xb105` or `0x7493` (state history first, then inbox).
    pub fn latest_carrier(&self) -> Option<crate::status::CarrierStatus> {
        let decode_carrier = |e: &Edb| -> Option<crate::status::CarrierStatus> {
            if e.ec == ec::IND_STATE && e.payload.len() >= 0x20 {
                crate::status::CarrierStatus::decode(&e.payload[4..0x20])
            } else if e.ec == 0x7493 && e.payload.len() >= 0x14 {
                crate::status::CarrierStatus::decode(&e.payload[4..0x14])
            } else {
                None
            }
        };
        self.c.state_history.iter().rev().find_map(decode_carrier)
            .or_else(|| self.c.inbox.iter().rev().find_map(decode_carrier))
    }

    /// True if the latest reported film carrier is an MFC-10AR manual carrier (`kind == 2`).
    pub fn is_mfc(&self) -> bool {
        self.latest_carrier().map_or(false, |c| c.is_mfc())
    }

    /// Non-blocking drain of unsolicited USB indications to detect carrier removal (`0x14b4`/`0x1388`
    /// or `0xb105` `comm_error` / `kind == 0`). Emits `Event::CarrierStatus` on `0xb105` updates.
    fn poll_carrier_removed_nonblocking(&mut self, emit: &mut dyn FnMut(Event)) -> Option<String> {
        let mut removed: Option<String> = None;
        while let Ok(e) = self.c.recv_timeout(5) {
            if e.ec == ec::IND_STATE {
                self.note_calibration(&e, emit);
                if e.payload.len() >= 0x20 {
                    if let Some(c) = crate::status::CarrierStatus::decode(&e.payload[4..0x20]) {
                        emit(Event::CarrierStatus(c));
                        if c.comm_error() || (c.not_initialised() && c.kind() == 0) {
                            removed = Some(format!("carrier detached/comm error ({})", c.describe()));
                        }
                    }
                }
            } else if e.ec == ec::IND_MSG_DISPLAY {
                if let Some(msg) = crate::status::MsgDisplay::decode(&e.payload) {
                    if let Some(info) = msg.info() {
                        if info.category == crate::status::ErrorCategory::CarrierRemoved {
                            removed = Some(format!("[{}] {}", info.error_id, info.title));
                        }
                    } else if msg.msg == 0x14b4 {
                        removed = Some("E-SP-7074 (0x14b4) carrier removed".into());
                    }
                }
                self.c.inbox.push_back(e);
            } else {
                self.c.inbox.push_back(e);
            }
        }
        if removed.is_none() {
            if let Some(info) = self.active_carrier_fault() {
                if info.category == crate::status::ErrorCategory::CarrierRemoved {
                    removed = Some(format!("[{}] {}", info.error_id, info.title));
                }
            }
        }
        if removed.is_none() && self.carrier_link_error_seen() {
            removed = Some("E-SP-7074 (0x14b4) carrier removed".into());
        }
        if removed.is_none() {
            if let Some(c) = self.latest_carrier() {
                if c.comm_error() || (c.not_initialised() && c.kind() == 0) {
                    removed = Some(format!("carrier detached/comm error ({})", c.describe()));
                }
            }
        }
        removed
    }

    /// Did the carrier report a serial-link error so far (0xb129 0x14b4 from CyMain, or the error bits in
    /// a 0xb105 carrier block)? Read from the session's state history; nothing is sent.
    pub fn carrier_link_error_seen(&self) -> bool {
        let mut rd = Readiness::default();
        for e in &self.c.state_history { Self::note_readiness(&mut rd, e); }
        rd.carrier_link_error
    }

    /// CY_VERSION_TABLE 0x3493 payload (0x54 bytes): oids {0x3101, 0x3401}, then the carrier firmware
    /// version table = 4 entries x {u16 carrier type, u16 sub type, char[16] version} [CODE fw
    /// zCyMan_0_m0Ee122s* memcpy(Cy_CmnVerStr, payload+4, 0x50); Cy_Cmn_CmpVerStr]. ScanMain puts one
    /// entry {1, 1, <version string from CYA25.CBF>} there [CODE ScanMain FUN_0043fa20]. **We send an
    /// all-zero table**: Cy_Cmn_CmpVerStr then finds no entry for the carrier and reports "same version",
    /// so the carrier firmware update path (0x3125 file request, flash write) is never entered [CODE].
    pub fn cy_version_table_payload() -> Vec<u8> {
        let mut p = vec![0u8; 0x54];
        p[0..2].copy_from_slice(&ids::oid::PC_SCANMAIN.to_be_bytes());
        p[2..4].copy_from_slice(&0x3401u16.to_be_bytes());
        p
    }
    /// CY_AFC_FEED 0x3440 payload (0xc bytes): oids {0x3101, 0x3401}, u16 full-frame feed, u16 half-frame
    /// feed, 4 zero bytes; values clamped exactly like ScanMain FUN_0043fbd0 [CODE].
    pub fn cy_afc_feed_payload(full: u16, half: u16) -> Vec<u8> {
        let full = full.clamp(0xe10, 4000);
        let half = half.clamp(0x76c, 2000);
        let mut p = vec![0u8; 0xc];
        p[0..2].copy_from_slice(&ids::oid::PC_SCANMAIN.to_be_bytes());
        p[2..4].copy_from_slice(&0x3401u16.to_be_bytes());
        p[4..6].copy_from_slice(&full.to_be_bytes());
        p[6..8].copy_from_slice(&half.to_be_bytes());
        p
    }

    /// Send `CY_AFC_FEED (0x3440)` live to update `135AfcFeedFull` (`3600..=4000`, `0.01 mm`) and
    /// `135AfcFeedHalf` (`1900..=2000`, `0.01 mm`) while idle (`PPC25 zCyMan_0_m0_7e14s3p`).
    /// Returns `Ok(true)` on `0x7440` reply, `Ok(false)` on 10 s timeout.
    pub fn set_afc_feed(&mut self, full: u16, half: u16) -> Result<bool> {
        if self.is_mfc() {
            self.c.log.note("CY_AFC_FEED 0x3440 skipped: MFC-10AR has no transport motor");
            return Ok(false);
        }
        let cf = full.clamp(0xe10, 4000);
        let ch = half.clamp(0x76c, 2000);
        let fp = Self::cy_afc_feed_payload(cf, ch);
        self.c.log.note(format!(
            "CY_AFC_FEED 0x3440: 135F={cf} ({:.2}mm) 135H={ch} ({:.2}mm)",
            cf as f32 * 0.01, ch as f32 * 0.01
        ));
        match self.c.request_timeout(ids::oid::GMB_MAIN, ec::CY_AFC_FEED, fp, 10_000) {
            Ok(_) => { self.active_afc_feed_full = cf; Ok(true) }
            Err(Error::Timeout) => {
                self.c.log.note("no reply to CY_AFC_FEED 0x3440 within 10 s (not fatal)");
                Ok(false)
            }
            Err(e) => Err(e),
        }
    }

    /// Non-invasively query the live carrier status on an already-powered scanner by sending
    /// `CY_VERSION_TABLE (0x3493)` with an all-zero version table. Verified in `PPC25_vxworks.bin`
    /// (`zCyMan_0_m0Ee122s3p` / `s7p` + `Cy_Cmn_CmpVerStr`): no carrier power-cycle, motor motion, or
    /// eject is triggered; the scanner replies `0x7493` (len `0x14`) carrying the current `CarrierStatus`.
    pub fn query_carrier_status(&mut self) -> Result<Option<crate::status::CarrierStatus>> {
        let p = Self::cy_version_table_payload();
        self.c.log.note("querying live carrier status via CY_VERSION_TABLE 0x3493 (all-zero table, non-invasive)");
        let r = self.c.request_timeout(ids::oid::GMB_MAIN, ec::CY_VERSION_TABLE, p, 3_000)?;
        let cs = r.payload.get(4..0x14).and_then(crate::status::CarrierStatus::decode);
        self.c.log.note(crate::status::cy_version_reply(&r.payload).unwrap_or_else(|| format!("0x7493 len {}", r.payload.len())));
        Ok(cs)
    }

    /// The ScanMain step between PWRON OK and INITIALIZE that powers the film carrier [CODE ScanMain
    /// CScnEvsSSStart: PWRON reply -> 0x3493 -> its reply -> 0x3440 -> its reply -> ... -> INITIALIZE].
    /// In the firmware, CyMain powers the carrier only when 0x3493 arrives and the carrier is seated and
    /// latched (Cy_Cmn_GetCySet: DSR and lock lines) [CODE zCyMan_0_m0_1e12s1p]; it then switches carrier
    /// power on, waits 1 s, exchanges version packets with the carrier and replies 0x7493 with the
    /// carrier status. Refuses (sends nothing) if the carrier already reported a serial-link error.
    /// Returns the decoded carrier status from 0x7493 and whether 0x3440 was answered.
    pub fn carrier_power_on(&mut self, cfg: &QuickScanConfig) -> Result<(Option<crate::status::CarrierStatus>, Option<bool>)> {
        // 0.2.11: a 0x14b4 during PWRON no longer stops the carrier power-on. ScanMain sends 0x3493 on
        // PWRON OK without looking at 0x14b4 [CODE ScanMain FUN_0043f220 -> FUN_0043fa20]. The 0.2.9 and
        // 0.2.10 runs reported 0x14b4 ~4 s after PWRON, before the PWRON reply, and 0.2.6..0.2.10 then
        // skipped 0x3493 [DATA]. Whether 0x3493 clears that error is not known [ESTIMATE]; the reply and
        // S7c show the result.
        if self.carrier_link_error_seen() {
            self.c.log.note("carrier power-on: the scanner reported a carrier serial-link error (0x14b4) during PWRON; sending 0x3493 anyway, as ScanMain does (0.2.11 recovery attempt)");
        }
        let p = cfg.payloads.get(&ec::CY_VERSION_TABLE).cloned().unwrap_or_else(Self::cy_version_table_payload);
        self.c.log.note(format!("carrier power-on: {} (all-zero version table: no carrier firmware update can be triggered)", ec::name(ec::CY_VERSION_TABLE)));
        let r = self.c.request_timeout(ids::oid::GMB_MAIN, ec::CY_VERSION_TABLE, p, cfg.carrier_timeout_ms)?;
        let cs = r.payload.get(4..0x14).and_then(crate::status::CarrierStatus::decode);
        self.c.log.note(crate::status::cy_version_reply(&r.payload).unwrap_or_else(|| format!("0x7493 len {}", r.payload.len())));
        let feed_full = cfg.afc_feed.0;
        let fixed_feed = if cfg.mask.is_xpan() { false } else { cfg.fixed_feed_mode };
        let feed = if cs.map_or(false, |c| c.is_mfc()) {
            self.c.log.note("CY_AFC_FEED 0x3440 skipped: MFC-10AR manual carrier detected");
            None
        } else {
            let fp = cfg.payloads.get(&ec::CY_AFC_FEED).cloned().unwrap_or_else(|| Self::cy_afc_feed_payload(feed_full, cfg.afc_feed.1));
            match self.c.request_timeout(ids::oid::GMB_MAIN, ec::CY_AFC_FEED, fp, 10_000) {
                Ok(_) => { self.active_afc_feed_full = feed_full.clamp(0xe10, 4000); Some(true) }
                Err(Error::Timeout) => { self.c.log.note("no reply to CY_AFC_FEED 0x3440 within 10 s (not fatal; the reply format is UNKNOWN)"); Some(false) }
                Err(e) => return Err(e),
            }
        };
        if cfg.s2_mode_init {
            let _ = self.wrt_mode_for_mask_and_feed(cfg.mask, 0, fixed_feed)?;
        }
        Ok((cs, feed))
    }

    /// Diagnostic watch (read-only): listen for `ms` and return one decoded line per state / carrier /
    /// message / film indication, with the time since the watch started. Nothing is sent; scanner
    /// requests (UPLOAD) keep being serviced by the session.
    pub fn watch(&mut self, ms: u32) -> Result<(Vec<String>, Readiness)> {
        let t0 = std::time::Instant::now();
        let deadline = t0 + std::time::Duration::from_millis(ms as u64);
        let mut rd = Readiness::default();
        for e in &self.c.state_history.clone() { Self::note_readiness(&mut rd, e); }
        let mut lines = vec![format!("+0.0 s start: {}", rd.summary())];
        loop {
            let left = deadline.saturating_duration_since(std::time::Instant::now()).as_millis() as u32;
            if left == 0 { break; }
            match self.c.recv_timeout(left.min(500)) {
                Ok(e) => {
                    let n = rd.notes.len();
                    Self::note_readiness(&mut rd, &e);
                    let txt = if rd.notes.len() > n { rd.notes.last().cloned().unwrap_or_default() }
                        else { crate::status::describe_ec(e.ec, &e.payload).unwrap_or_else(|| format!("{} {:04x}->{:04x} len {}", ec::name(e.ec), e.sid, e.did, e.payload.len())) };
                    let line = format!("+{:.1} s {}", t0.elapsed().as_secs_f32(), txt);
                    self.c.log.note(format!("WATCH {line}"));
                    lines.push(line);
                    self.c.inbox.push_back(e);
                }
                Err(Error::Timeout) => {}
                Err(e) => return Err(e),
            }
        }
        if rd.film.is_some() { self.film_seen = rd.film; }
        lines.push(format!("+{:.1} s end: {}", t0.elapsed().as_secs_f32(), rd.summary()));
        Ok((lines, rd))
    }

    /// Wait for a film indication (0xb11e 135 / 0xb11f 240). Returns the ec seen.
    pub fn wait_film(&mut self, ms: u32) -> Result<Option<u16>> {
        let is_film = |e: u16| e == ec::IND_FILM_135 || e == ec::IND_FILM_240;
        let deadline = std::time::Instant::now() + std::time::Duration::from_millis(ms as u64);
        loop {
            if self.film_seen.is_none() { self.film_seen = self.c.inbox.iter().map(|e| e.ec).find(|&e| is_film(e)); }
            if self.film_seen.is_some() { return Ok(self.film_seen); }
            let left = deadline.saturating_duration_since(std::time::Instant::now()).as_millis() as u32;
            if left == 0 { return Ok(None); }
            match self.c.recv_timeout(left.min(250)) { Ok(e) => self.c.inbox.push_back(e), Err(Error::Timeout) => {}, Err(e) => return Err(e) }
        }
    }

    /// Prescan one frame; returns the completion indication (0xb10e / 0xb115).
    pub fn prescan(&mut self, cfg: &QuickScanConfig, frame: u32, fast: bool) -> Result<Edb> {
        let (ec_, len, ind, cancel) = if fast { (ec::FIRST_PRESCAN_EXECUTION, 0xd4, ec::IND_FIRST_PRESCAN_COMPLETION, ec::FIRST_PRESCAN_CANCEL) } else { (ec::PRESCAN_EXECUTION, 0x40, ec::IND_PRESCAN_COMPLETION, ec::PRESCAN_CANCEL) };
        let mut p = if !fast && !cfg.payloads.contains_key(&ec_) {
            crate::payload::prescan::s2_for_mask_and_film(cfg.mask, cfg.film.wire_mode())
        } else {
            self.payload(Some(cfg), ec_, len)
        };
        if fast && !cfg.payloads.contains_key(&ec_) {
            if p.len() >= 8 { p[4..8].copy_from_slice(&frame.to_be_bytes()); }
            if p.len() >= 0x1c { p[0x18..0x1c].copy_from_slice(&(cfg.film.wire_mode() as u32).to_be_bytes()); }
        }
        let r = self.req(ec_, p, 120_000)?;
        let st = rd32(&r.payload, 4);
        if st != 0 {
            // error-responder reply (status 1, a 0xb129 0x3201 message follows): the request was not accepted in this state
            self.c.log.note(format!("{} refused with status {st}: no prescan was started (nothing to cancel)", ec::name(ec_)));
            return Err(Error::Device(st));
        }
        match self.wait_ec(ind, 120_000) {
            Ok(e) => Ok(e),
            Err(e) => {
                // Safe abort: ask the firmware to cancel the running prescan [CODE ec; effect ESTIMATE].
                self.c.log.note(format!("no {} within 120 s ({e:?}): sending {} to stop the prescan", ec::name(ind), ec::name(cancel)));
                let cp = self.payload(None, cancel, 4);
                match self.c.request_timeout(ids::oid::GMB_MAIN, cancel, cp, 10_000) {
                    Ok(r) => self.c.log.note(format!("{} reply status {}", ec::name(cancel), rd32(&r.payload, 4))),
                    Err(e2) => self.c.log.note(format!("{} failed: {e2:?}", ec::name(cancel))),
                }
                Err(e)
            }
        }
    }

    /// 0.2.14: after a prescan reply with status != 0 and no frame, listen (read-only) for up to 1.5 s for
    /// 0xb129 / 0xb105 and classify the refusal from the firmware paths [CODE]:
    /// - status 1 + 0xb129 0x3201: request not handled in the current root state / sub-state
    ///   (Gsgb_RcvMesError -> Gsgb_SendErrorRes). This is what the 0.2.5 and 0.2.12 runs got in root state 1.
    /// - status 1 without 0xb129: the explicit refusal in m0_3e9s0p / m0_3e10s0p, whose only condition is the
    ///   carrier test (AFC and block+9 high nibble != 1), or the real-time-scan path (which also reports 0x3201).
    ///   The 0.2.13 run got status 1 without 0xb129 while the carrier test evaluated false [DATA + CODE].
    fn diagnose_prescan_refusal(&mut self, req: u16) -> String {
        let mut b129: Vec<String> = vec![];
        // 0.2.15: every message that follows the refusal, and the root state of any new 0xb105. The carrier
        // refusal branch of m0_3e9s0p / m0_3e10s0p sets the root back to 1 [CODE]; the "not handled" paths do not.
        let mut after: Vec<String> = vec![];
        let mut new_root: Option<u32> = None;
        let t0 = std::time::Instant::now();
        while t0.elapsed() < std::time::Duration::from_millis(3000) {
            match self.c.recv_timeout(300) {
                Err(Error::Timeout) => continue,
                Ok(e) => {
                    if e.ec == ec::IND_MSG_DISPLAY {
                        b129.push(crate::status::describe_ec(e.ec, &e.payload).unwrap_or_else(|| crate::capture::hex(&e.payload)));
                    }
                    if e.ec == ec::IND_STATE && e.payload.len() >= 0x44 { new_root = Some(rd32(&e.payload, 0x38)); }
                    if e.ec != ec::IND_MSG_DISPLAY {
                        let d = crate::status::describe_ec(e.ec, &e.payload)
                            .unwrap_or_else(|| format!("{} {:04x}->{:04x} len {}", ec::name(e.ec), e.sid, e.did, e.payload.len()));
                        self.c.log.note(format!("after the prescan refusal: {d}"));
                        after.push(format!("{} {:#06x}", ec::name(e.ec), e.ec));
                    }
                    self.c.inbox.push_back(e);
                }
                Err(_) => break,
            }
        }
        let d = self.prescan_state_diag("after the prescan refusal");
        self.c.log.note(d.clone());
        let class = if b129.is_empty() {
            "no 0xb129 followed: not the 'request not handled' path; the firmware refused the prescan explicitly (root state 2 refusal in m0_3e9s0p / m0_3e10s0p) [CODE]".to_string()
        } else {
            format!("0xb129 followed ({}): 'request not handled' in the current root state / sub-state [CODE Gsgb_RcvMesError]", b129.join("; "))
        };
        let cond = match self.latest_ind_state() {
            Some((_, c)) if c.fw_prescan_refusal_condition() => "the firmware carrier refusal condition is TRUE in the last carrier block",
            Some(_) => "the firmware carrier refusal condition is false in the last carrier block",
            None => "no carrier block seen",
        };
        let root = match new_root {
            Some(1) => "a new 0xb105 after the refusal shows gmb root state 1: consistent with the carrier refusal branch (status 1, root -> 1) [CODE m0_3e9s0p]".to_string(),
            Some(st) => format!("a new 0xb105 after the refusal shows gmb root state {st}"),
            None => "no new 0xb105 arrived after the refusal within 3 s, so the root state after the refusal is unknown".to_string(),
        };
        let lst = if after.is_empty() { "none".to_string() } else { after.join(", ") };
        let msg = format!("{class}; {cond}; messages after the refusal (3 s): {lst}; {root}; {d}");
        self.c.log.note(format!("DIAG {} refusal: {msg}", ec::name(req)));
        msg
    }

    /// 0.2.14: latest 0xb105 IND_STATE seen (state history first, then unread inbox), as
    /// (gmb root state at +0x38, carrier block).
    fn latest_ind_state(&self) -> Option<(u32, crate::status::CarrierStatus)> {
        let pick = |it: &mut dyn Iterator<Item = &Edb>| -> Option<(u32, crate::status::CarrierStatus)> {
            it.filter(|e| e.ec == ec::IND_STATE && e.payload.len() >= 0x44).last()
                .and_then(|e| Some((rd32(&e.payload, 0x38), crate::status::CarrierStatus::decode(&e.payload[4..0x20])?)))
        };
        let a = pick(&mut self.c.state_history.iter());
        let b = pick(&mut self.c.inbox.iter());
        b.or(a)
    }
    /// 0.2.14 diagnostic line: gmb root state and carrier block with the firmware prescan-refusal test.
    fn prescan_state_diag(&self, when: &str) -> String {
        match self.latest_ind_state() {
            Some((st, c)) => format!("DIAG {when}: gmb root state {st}; {}", c.prescan_diag()),
            None => format!("DIAG {when}: no 0xb105 IND_STATE seen yet"),
        }
    }

    /// 0.2.13: FRAME_EXECUTION 0x311b (payload {src, dst} only, 4 bytes [CODE layouts]) before the intake
    /// prescan. After INITIALIZE the firmware root state machine is in state 1, which does not handle
    /// FIRST_PRESCAN_EXECUTION 0x3112 / PRESCAN_EXECUTION 0x310c (refused, status 1, 0xb129 0x3201). 0x311b makes
    /// gmb send LOD_FLM 0x3407 to the carrier and move the root to state 2, where the prescans are handled;
    /// the reply 0x711b (0x1c bytes, status at +4) comes when the carrier answers [CODE fw m0_2e3s0p, m0_3e12s1p].
    /// ScanMain's frame search (CScnEvsSearchFrame) sends 0x311b and waits up to 180 s for the reply [CODE].
    pub fn frame_execution(&mut self) -> Result<Edb> {
        let p = self.payload(None, ec::FRAME_EXECUTION, 4);
        self.c.log.note("FRAME_EXECUTION 0x311b: load the film / enter the frame-search state (root state 1 -> 2)");
        let r = self.c.request_timeout(ids::oid::GMB_MAIN, ec::FRAME_EXECUTION, p, 180_000)?;
        if r.ec != 0x711b { self.c.log.note(format!("FRAME_EXECUTION: unexpected reply ec {:04x}", r.ec)); }
        let st = rd32(&r.payload, 4);
        if st != 0 {
            self.c.log.note(format!("FRAME_EXECUTION 0x711b status {st}: the film was not loaded into the frame-search state"));
            if let Some(info) = self.drain_carrier_fault(250) {
                return Err(Error::Refused(format!("[{}] {} — {}", info.error_id, info.title, info.action)));
            }
            return Err(Error::Device(st));
        }
        self.c.log.note(format!("FRAME_EXECUTION reply 0x711b OK ({} bytes)", r.payload.len()));
        // 0.2.14: record the root state and carrier block right after the load (read-only)
        let d = self.prescan_state_diag("after FRAME_EXECUTION 0x711b");
        self.c.log.note(d);
        Ok(r)
    }

    /// 0.2.16: WRT_MODE 0x3130 (16 bytes) [DATA vmware.log #65 (mode=0 before INITIALIZE) and #99 (mode=1 before scan)].
    /// On real hardware 0x7130 answers in ~15-25 ms; a 2 s timeout is treated as non-fatal so historical replay logs
    /// captured without 0x3130 still succeed.
    pub fn wrt_mode(&mut self, mode: u32) -> Result<Option<Edb>> {
        self.wrt_mode_for_mask(crate::payload::ScanMask::Full135, mode as u16)
    }

    /// 1.1.0: WRT_MODE 0x3130 (16 bytes) with explicit [`ScanMask`] (`+0x04`: `0x0000` = 135F, `0x0003` = 135H)
    /// and film-type word (`+0x06`: `0` pre-init, `1` CN, `2` CR, `3` B&W) [CODE ScanMain 0x4483f5..0x4485a3].
    pub fn wrt_mode_for_mask(&mut self, mask: crate::payload::ScanMask, film_mode: u16) -> Result<Option<Edb>> {
        self.wrt_mode_for_mask_and_feed(mask, film_mode, false)
    }

    /// WRT_MODE 0x3130 (16 bytes) with explicit [`ScanMask`], film-type word, and `FrmDtc135`
    /// (`+0x08`: `false` = auto optical border detect, `true` = fixed-pitch `FixPls` feed).
    pub fn wrt_mode_for_mask_and_feed(
        &mut self,
        mask: crate::payload::ScanMask,
        film_mode: u16,
        fixed_feed: bool,
    ) -> Result<Option<Edb>> {
        let ck = if self.is_mfc() { 2 } else { 1 };
        let eff_fixed = if ck == 2 { false } else { fixed_feed };
        let p = crate::payload::s2::wrt_mode_for_carrier(ck, mask, film_mode, eff_fixed);
        self.c.log.note(format!(
            "WRT_MODE 0x3130 carrier_kind={ck} mask={} ({:#06x}) film_mode={film_mode} fixed_feed={} (16 bytes) [CODE ScanMain]",
            mask.code(), mask.wrt_mode_mask_word_for_carrier(ck), if eff_fixed { 1 } else { 0 }
        ));
        match self.c.request_timeout(ids::oid::GMB_MAIN, ec::WRT_MODE, p, 2_000) {
            Ok(r) => {
                let st = rd32(&r.payload, 4);
                self.c.log.note(format!("WRT_MODE reply 0x7130 status {st}"));
                if st != 0 { return Err(Error::Device(st)); }
                Ok(Some(r))
            }
            Err(Error::Timeout) => {
                self.c.log.note("WRT_MODE 0x3130: no 0x7130 reply within 2 s (continuing)");
                Ok(None)
            }
            Err(e) => Err(e),
        }
    }

    /// 0.2.16: SK_B38A / NoticeMask2Gmb (0xb38a, 8 bytes): pass-through indication to sk0 (0x3301) sent right after INITIALIZE OK
    /// (`docs/VMWARE_LOG_TRACE_DECODED.md` #90) [DATA]. No reply is expected.
    pub fn sk_start_ind(&mut self) -> Result<()> {
        let mask = self
            .latest_carrier()
            .and_then(|c| c.mfc_scan_mask())
            .unwrap_or(crate::payload::ScanMask::Full135);
        self.sk_notice_mask(mask)
    }

    /// 1.1.0: NoticeMask2Gmb (0xb38a, 8 bytes) notifying `sk0` of the active [`ScanMask`]
    /// (`0x0001` = 135F, `0x0002` = 135H on AFC; `0x0008`/`0x0009`/`0x000c`/... on MFC-10AR)
    /// [CODE ScanMain 0x44cc4f + 0x45ece0].
    pub fn sk_notice_mask(&mut self, mask: crate::payload::ScanMask) -> Result<()> {
        let (mask_id, is_mfc) = match self.latest_carrier() {
            Some(c) if c.is_mfc() => (mask.gmb_mask_id_for_carrier(2, Some(c.mfc_mask_raw())), true),
            _ => (mask.gmb_mask_id(), false),
        };
        let p = crate::payload::s2::sk_notice_mask_id(mask_id);
        self.c.log.note(format!(
            "NoticeMask2Gmb 0xb38a -> sk0 (0x3301): {} mask={} (id {mask_id:#06x}) [CODE ScanMain]",
            if is_mfc { "MFC" } else { "AFC" },
            mask.code(),
        ));
        self.last_notified_mask = Some(mask);
        self.c.send(ids::oid::GMB_MAIN, ec::SK_START_IND, p)
    }

    /// 0.2.17: SK_B389 (0xb389, 4 bytes): pass-through indication to sk0 (0x3301) to stop/idle engine
    /// (`docs/VMWARE_LOG_TRACE_DECODED.md` #194) [DATA + CODE ScanMain 0x43e813]. No reply is expected.
    pub fn sk_stop_ind(&mut self) -> Result<()> {
        let p = crate::payload::s2::sk_stop_ind();
        self.c.log.note("SK_B389 0xb389 -> sk0 (0x3301): engine stop/idle indication [DATA vmware.log]");
        self.c.send(ids::oid::GMB_MAIN, ec::SK_STOP_IND, p)
    }

    /// 0.2.16 / 1.1.0: RTSCAN_EXECUTION 0x3107 (40 bytes): starts real-time strip scanning
    /// (`121 x 181` for 135F, `121 x 97` for 135H) during film intake (`Gsgb_FlgRealTimeScan = 1`).
    pub fn rtscan_start(&mut self, cfg: &QuickScanConfig) -> Result<Edb> {
        let film_mode = cfg.film.wire_mode();
        let p = cfg.payloads.get(&ec::RTSCAN_EXECUTION)
            .cloned()
            .unwrap_or_else(|| crate::payload::s2::rtscan_execution_for_mask_and_film(cfg.mask, film_mode));
        let (x0, y0, w, h) = cfg.mask.rtscan_rect();
        self.c.log.note(format!(
            "RTSCAN_EXECUTION 0x3107: start real-time strip scan ({w}x{h} @ {x0},{y0}, mask={}, film_mode={film_mode}) before film load [CODE ScanMain]",
            cfg.mask.code()
        ));
        let r = self.c.request_timeout(ids::oid::GMB_MAIN, ec::RTSCAN_EXECUTION, p, 10_000)?;
        let st = rd32(&r.payload, 4);
        self.c.log.note(format!("RTSCAN_EXECUTION reply 0x7107 status {st}"));
        if st != 0 { return Err(Error::Device(st)); }
        Ok(r)
    }

    /// 0.2.16: GET_RTSCAN 0x3109 (4 bytes) [DATA vmware.log #105..#145]: poll for the next 121 x 181 strip buffer,
    /// pulling and releasing it via DTM (`flag = 2`) when `status == 0` so the scanner's CMM buffer stays clear.
    pub fn get_rtscan_and_pull(&mut self) -> Result<Option<Vec<u8>>> {
        let p = self.payload(None, ec::GET_RTSCAN, 4);
        let r = self.c.request_timeout(ids::oid::GMB_MAIN, ec::GET_RTSCAN, p, 3_000)?;
        let st = rd32(&r.payload, 4);
        if st != 0 { return Ok(None); }
        let tag = rd32(&r.payload, 8);
        let nblocks = rd32(&r.payload, 12).max(1);
        let alloc_sz = rd32(&r.payload, 16);
        let actual_sz = rd32(&r.payload, 20);
        if tag == 0 || alloc_sz == 0 { return Ok(None); }
        self.c.log.note(format!("GET_RTSCAN 0x7109: pulling strip tag {tag:#010x} alloc {alloc_sz} actual {actual_sz}"));
        let mut buf = Vec::with_capacity(alloc_sz as usize);
        for i in 0..nblocks {
            buf.extend(self.pull_tagged(tag, alloc_sz, nblocks, i, 10_000)?);
        }
        Ok(Some(buf))
    }

    /// 0.2.16: RTSCAN_COMPLETION 0x310a (4 bytes) [DATA vmware.log #150]: stops real-time strip scanning and clears
    /// `Gsgb_FlgRealTimeScan` before `PRESCAN_EXECUTION 0x310c`.
    pub fn rtscan_stop(&mut self) -> Result<Edb> {
        let p = self.payload(None, ec::RTSCAN_COMPLETION, 4);
        self.c.log.note("RTSCAN_COMPLETION 0x310a: stop real-time strip scan (clears Gsgb_FlgRealTimeScan) [DATA vmware.log]");
        let r = self.c.request_timeout(ids::oid::GMB_MAIN, ec::RTSCAN_COMPLETION, p, 10_000)?;
        let st = rd32(&r.payload, 4);
        self.c.log.note(format!("RTSCAN_COMPLETION reply 0x710a status {st}"));
        if st != 0 { return Err(Error::Device(st)); }
        Ok(r)
    }

    /// 0.2.16: FRAME_DECISION 0x311d (4 bytes) [DATA vmware.log #146-#149]: locks the loaded film frame position
    /// (`DTC_FRM`, advancing carrier status `10 14 52 10 -> 10 18 72 10`) before `PRESCAN_EXECUTION 0x310c`.
    pub fn frame_decision(&mut self) -> Result<Edb> {
        let p = self.payload(None, ec::FRAME_DECISION, 4);
        self.c.log.note("FRAME_DECISION 0x311d: lock frame position (carrier 5210 -> 7210, +0x0b 14 -> 18) [DATA vmware.log]");
        let r = self.c.request_timeout(ids::oid::GMB_MAIN, ec::FRAME_DECISION, p, 30_000)?;
        let st = rd32(&r.payload, 4);
        let desc = crate::status::frame_decision_reply(&r.payload).unwrap_or_else(|| format!("0x711d status {st} len {}", r.payload.len()));
        self.c.log.note(desc);
        if st != 0 { return Err(Error::Device(st)); }
        let d = self.prescan_state_diag("after FRAME_DECISION 0x711d");
        self.c.log.note(d);
        Ok(r)
    }

    /// 0.2.16: AF_EXECUTION 0x3106 (28 bytes) [DATA vmware.log #185]: focus on `frame` after prescan completion.
    pub fn af_execution(&mut self, frame: u32) -> Result<Edb> {
        self.af_execution_with_offset(frame, 0)
    }

    /// 1.4.0: AF_EXECUTION 0x3106 (28 bytes) with Menu `0441` focus offset in `0.01 mm` at `+0x18`.
    pub fn af_execution_with_offset(&mut self, frame: u32, focus_offset_001mm: i32) -> Result<Edb> {
        self.af_execution_with_film_and_offset(frame, 1, focus_offset_001mm)
    }

    /// AF_EXECUTION 0x3106 (28 bytes) with explicit firmware film mode at `+0x0c` (`1 = CN`,
    /// `2 = CR/Slide`, `3 = BW`) and Menu `0441` focus offset in `0.01 mm` at `+0x18`.
    pub fn af_execution_with_film_and_offset(&mut self, frame: u32, film_mode: u16, focus_offset_001mm: i32) -> Result<Edb> {
        let p = crate::payload::s2::af_execution_with_film_and_offset(frame, film_mode, focus_offset_001mm);
        self.c.log.note(format!(
            "AF_EXECUTION 0x3106 frame {frame} film_mode={film_mode} focus_offset={:+.2}mm [CODE PPC25]",
            focus_offset_001mm as f32 * 0.01
        ));
        let r = self.c.request_timeout(ids::oid::GMB_MAIN, ec::AF_EXECUTION, p, 60_000)?;
        let st = rd32(&r.payload, 4);
        self.c.log.note(format!("AF_EXECUTION reply 0x7106 status {st}"));
        if st != 0 { return Err(Error::Device(st)); }
        Ok(r)
    }

    /// 0.3.3: `CY_FILM_ADJUST 0xb440` (8 bytes) sent via `gmb_main (0x3201)` pass-through to
    /// `CyMain (0x3401)`: `[0x31, 0x01, 0x34, 0x01, k0, k1, k2, k3]`
    /// [CODE ScanMain::ScnEvsFilmAdjust 0x43d880 + LukeCtrl.dll 0x10001730 + CYA25.cbf 0xe2ce].
    pub fn film_adjust(&mut self, key: FilmAdjustKey) -> Result<()> {
        let kb = key.key_bytes();
        let mut p = Vec::with_capacity(8);
        p.extend_from_slice(&ids::oid::PC_SCANMAIN.to_be_bytes());
        p.extend_from_slice(&ids::oid::CY_MAIN.to_be_bytes());
        p.extend_from_slice(&kb);
        self.c.log.note(format!(
            "CY_FILM_ADJUST 0xb440 -> CyMain 0x3401: {} ({:02x} {:02x} {:02x} {:02x})",
            key.label(), kb[0], kb[1], kb[2], kb[3]
        ));
        self.c.send(ids::oid::GMB_MAIN, ec::CY_FILM_ADJUST, p)
    }

    /// 0.3.3: `CY_FLM_PRS 0x340b` (8 bytes) mask press (`press=true` -> `0`) / release (`press=false` -> `1`)
    /// [CODE ScanMain::ScnEvsMaskPrsRls 0x43d410 + SeqMaskPress.dll].
    pub fn mask_press(&mut self, press: bool) -> Result<Edb> {
        let mut p = Vec::with_capacity(8);
        p.extend_from_slice(&ids::oid::PC_SCANMAIN.to_be_bytes());
        p.extend_from_slice(&ids::oid::CY_MAIN.to_be_bytes());
        p.extend_from_slice(&(if press { 0u16 } else { 1u16 }).to_be_bytes());
        p.extend_from_slice(&0u16.to_be_bytes());
        self.c.log.note(format!("CY_FLM_PRS 0x340b -> CyMain 0x3401: press={press}"));
        let r = self.c.request_timeout(ids::oid::GMB_MAIN, ec::CY_FLM_PRS, p, 15_000)?;
        let st = r.payload.get(4..6).map(|b| u16::from_be_bytes([b[0], b[1]]) as u32).unwrap_or(0);
        let sub = r.payload.get(6..8).map(|b| u16::from_be_bytes([b[0], b[1]])).unwrap_or(0);
        self.c.log.note(format!("CY_FLM_PRS reply {:#06x} status {st} sub {sub:#06x}", r.ec));
        if st != 0 { return Err(Error::Device(st)); }
        Ok(r)
    }

    /// 0.2.16 / 0.3.3: exact verified Fujifilm S2 film-intake sequence (`docs/VMWARE_LOG_TRACE_DECODED.md` Cycles 8-10)
    /// before `PRESCAN_EXECUTION 0x310c`:
    /// 1. `WRT_MODE 0x3130` (`mode = 1`, scan ready) if `cfg.s2_mode_init`
    /// 2. `RTSCAN_EXECUTION 0x3107` -> `FRAME_EXECUTION 0x311b` (draining `GET_RTSCAN 0x3109` strip chunks over DTM)
    /// 3. If `cfg.manual_first_frame` OR (`FRAME_EXECUTION 0x711b` returned non-zero status because frame 1 was not
    ///    auto-detected), AND `align` is `Some`: enter interactive manual first-frame positioning (`0xb440` + live
    ///    `GET_RTSCAN` 121x181 strip view) until the operator confirms (`FRAME_DECISION 0x311d`) or cancels.
    /// 4. `FRAME_DECISION 0x311d` -> `RTSCAN_COMPLETION 0x310a` (always sent on exit to clear `Gsgb_FlgRealTimeScan`).
    pub fn intake_prepare_film(&mut self, cfg: &QuickScanConfig, emit: &mut dyn FnMut(Event)) -> Result<()> {
        self.intake_prepare_film_with_align(cfg, None, emit)
    }

    pub fn intake_prepare_film_with_align(
        &mut self,
        cfg: &QuickScanConfig,
        align: Option<&FrameAlignShared>,
        emit: &mut dyn FnMut(Event),
    ) -> Result<()> {
        if cfg.s2_mode_init {
            let film_mode = cfg.film.wire_mode();
            let fixed_feed = if cfg.mask.is_xpan() { false } else { cfg.fixed_feed_mode };
            let _ = self.wrt_mode_for_mask_and_feed(cfg.mask, film_mode, fixed_feed)?;
            if self.last_notified_mask != Some(cfg.mask) {
                let _ = self.sk_notice_mask(cfg.mask);
            }
        }
        if !cfg.rtscan_intake && !cfg.manual_first_frame {
            emit(Event::Step("FRAME_EXECUTION 0x311b: loading the film into the frame-search state".into()));
            self.frame_execution()?;
            emit(Event::Step("FRAME_DECISION 0x311d: locking frame position before prescan".into()));
            self.frame_decision()?;
            return Ok(());
        }
        emit(Event::Step("RTSCAN_EXECUTION 0x3107: starting real-time strip scan for film intake".into()));
        if let Err(e) = self.rtscan_start(cfg) {
            if matches!(e, Error::Device(1) | Error::Timeout) {
                self.c.log.warn(format!(
                    "RTSCAN_EXECUTION 0x3107 failed ({e:?}); sending RTSCAN_COMPLETION 0x310a to clear any stale real-time scan state from a previous session and retrying once"
                ));
                let _ = self.rtscan_stop();
                let _ = self.c.listen(200);
                self.c.inbox.retain(|m| !matches!(m.ec, 0x7107 | 0x7109 | ec::IND_MSG_DISPLAY));
                self.rtscan_start(cfg)?;
            } else {
                return Err(e);
            }
        }
        let res = (|| -> Result<()> {
            // Optional initial poll before 0x311b, matching S2 #105/#106
            let _ = self.get_rtscan_and_pull();
            emit(Event::Step("FRAME_EXECUTION 0x311b: loading the film (draining 0x3109 strip buffers)".into()));
            let p = self.payload(None, ec::FRAME_EXECUTION, 4);
            self.c.log.note("FRAME_EXECUTION 0x311b: load the film / enter the frame-search state (root state 1 -> 2)");
            self.c.send(ids::oid::GMB_MAIN, ec::FRAME_EXECUTION, p)?;
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(180);
            let mut rt_pulled = 0u32;
            let fe_reply = loop {
                if let Some(i) = self.c.inbox.iter().position(|e| e.ec == 0x711b) {
                    break self.c.inbox.remove(i).unwrap();
                }
                if let Some(i) = self.c.inbox.iter().position(|e| {
                    e.ec == ec::IND_MSG_DISPLAY && Self::carrier_abort_fault(&e.payload).is_some()
                }) {
                    let fault_edb = self.c.inbox.remove(i).unwrap();
                    let info = Self::carrier_abort_fault(&fault_edb.payload).unwrap();
                    self.c.inbox.push_back(fault_edb);
                    self.c.log.err(format!(
                        "FRAME_EXECUTION 0x311b aborted by carrier fault: [{}] {} (0x{:04x}) — {}",
                        info.error_id, info.title, info.code, info.action
                    ));
                    let drain_until = std::time::Instant::now() + std::time::Duration::from_millis(1500);
                    while std::time::Instant::now() < drain_until {
                        if let Some(idx) = self.c.inbox.iter().position(|e| e.ec == 0x711b) {
                            let _ = self.c.inbox.remove(idx);
                            break;
                        }
                        match self.c.recv_timeout(150) {
                            Ok(m) if m.ec == 0x711b => break,
                            Ok(m) => self.c.inbox.push_back(m),
                            Err(Error::Timeout) => {}
                            Err(_) => break,
                        }
                    }
                    return Err(Error::Refused(format!("[{}] {} — {}", info.error_id, info.title, info.action)));
                }
                if std::time::Instant::now() > deadline {
                    self.c.log.err(format!(
                        "TIMEOUT waiting 180 s for FRAME_EXECUTION reply 0x711b (rt_pulled={rt_pulled}; {})",
                        self.prescan_state_diag("on 0x711b timeout")
                    ));
                    return Err(Error::Timeout);
                }
                match self.c.recv_timeout(40) {
                    Ok(e) if e.ec == 0x711b => break e,
                    Ok(e) if e.ec == ec::IND_MSG_DISPLAY => {
                        if let Some(info) = Self::carrier_abort_fault(&e.payload) {
                            self.c.log.err(format!(
                                "FRAME_EXECUTION 0x311b aborted by carrier fault: [{}] {} (0x{:04x}) — {}",
                                info.error_id, info.title, info.code, info.action
                            ));
                            let drain_until = std::time::Instant::now() + std::time::Duration::from_millis(1500);
                            while std::time::Instant::now() < drain_until {
                                match self.c.recv_timeout(150) {
                                    Ok(m) if m.ec == 0x711b => break,
                                    Ok(m) => self.c.inbox.push_back(m),
                                    Err(Error::Timeout) => {}
                                    Err(_) => break,
                                }
                            }
                            return Err(Error::Refused(format!("[{}] {} — {}", info.error_id, info.title, info.action)));
                        }
                        self.c.inbox.push_back(e);
                    }
                    Ok(e) => self.c.inbox.push_back(e),
                    Err(Error::Timeout) => {}
                    Err(e) => return Err(e),
                }
                if let Some(i) = self.c.inbox.iter().position(|e| e.ec == 0x711b) {
                    break self.c.inbox.remove(i).unwrap();
                }
                if let Some(al) = align {
                    let early_stop = {
                        let mut g = al.0.lock().unwrap();
                        if matches!(g.queue.front(), Some(FrameAlignAction::Shift(FilmAdjustKey::Stop) | FrameAlignAction::Cancel)) {
                            g.queue.pop_front()
                        } else {
                            None
                        }
                    };
                    if early_stop.is_some() {
                        // Sending Stop [1,1,1,1] during LOD_FLM (CYA25 sm3 st 3) halts feed and transitions st 3 -> st 4 -> st 5.
                        if let Err(e) = self.film_adjust(FilmAdjustKey::Stop) {
                            emit(Event::Warn(format!("CY_FILM_ADJUST Stop during film load failed: {e}")));
                        }
                    }
                }
                match self.get_rtscan_and_pull() {
                    Ok(Some(bytes)) => {
                        rt_pulled += 1;
                        if let (Some(al), Some(frame)) = (align, RtScanFrame::from_dtm_bytes_for_mask(&bytes, cfg.mask)) {
                            al.0.lock().unwrap().latest_frame = Some(frame.clone());
                            emit(Event::RtScan { frame });
                        }
                    }
                    Ok(None) => {}
                    Err(Error::Timeout) => {
                        self.c.log.warn("GET_RTSCAN 0x3109 / DTM strip pull timed out during FRAME_EXECUTION (continuing)");
                    }
                    Err(e @ Error::Io(_)) => {
                        self.c.log.err(format!("Fatal transport error during GET_RTSCAN strip pull: {e:?}"));
                        return Err(e);
                    }
                    Err(e) => {
                        self.c.log.warn(format!("GET_RTSCAN strip pull error during FRAME_EXECUTION: {e:?}"));
                    }
                }
            };
            let st = rd32(&fe_reply.payload, 4);
            let w1 = rd32(&fe_reply.payload, 8);
            let w2 = rd32(&fe_reply.payload, 12);
            let w3 = rd32(&fe_reply.payload, 16);
            let w4 = rd32(&fe_reply.payload, 20);
            let w5 = rd32(&fe_reply.payload, 24);
            // CYA25.cbf @0x02a740..0x02a756: when LOD_FLM cleanly detects Frame 1 (frame[1]+0x20 == 1, reported as
            // 0x711b status==0 && w2==1), CYA25 enters sm3 st 10 where 0xb440 is a no-op; otherwise (status!=0 OR
            // status==0 && w2==0) it enters sm3 st 5 waiting for manual Frame-1 alignment.
            let carrier_auto_locked = st == 0 && w2 == 1;
            let auto_failed = st != 0 || (align.is_some() && w2 == 0);
            if st != 0 {
                self.c.log.note(format!(
                    "FRAME_EXECUTION 0x711b status {st} (w1={w1} w2={w2} w3={w3} w4={w4} w5={w5}): scanner could not auto-find first frame"
                ));
                if align.is_none() {
                    return Err(Error::Device(st));
                }
            } else if w2 == 0 {
                self.c.log.note(format!(
                    "FRAME_EXECUTION 0x711b status 0 with w2=0 (CYA25 sm3 st 5, Frame 1 not auto-locked; w1={w1} w3={w3} w4={w4} w5={w5}): entering manual first-frame positioning"
                ));
            } else {
                self.c.log.note(format!(
                    "FRAME_EXECUTION reply 0x711b OK ({} bytes; w1={w1} w2={w2} w3={w3} w4={w4} w5={w5}; drained {rt_pulled} RTSCAN strip chunk(s))",
                    fe_reply.payload.len()
                ));
            }
            // Pull one live strip right after 0x711b (matching S2 #140-#145)
            if let Ok(Some(bytes)) = self.get_rtscan_and_pull() {
                rt_pulled += 1;
                if let (Some(al), Some(frame)) = (align, RtScanFrame::from_dtm_bytes_for_mask(&bytes, cfg.mask)) {
                    al.0.lock().unwrap().latest_frame = Some(frame.clone());
                    emit(Event::RtScan { frame });
                }
            }
            let d = self.prescan_state_diag("after FRAME_EXECUTION 0x711b");
            self.c.log.note(format!("{d} (total RTSCAN strips pulled: {rt_pulled})"));

            // Interactive manual first-frame positioning loop (if auto-search failed OR operator requested manual align)
            if let Some(al) = align {
                if auto_failed || cfg.manual_first_frame {
                    let reason = if st != 0 {
                        format!("Scanner could not auto-detect Frame 1 (0x711b status {st}). Use Z / X / C / V (or arrow keys) to align Frame 1, then press Enter to confirm.")
                    } else if w2 == 0 {
                        "Carrier entered manual Frame-1 alignment (0x711b w2=0, sm3 st 5). Use Z / X / C / V (or arrow keys) to align Frame 1, then press Enter to confirm.".into()
                    } else {
                        "Frame 1 loaded in live gate. Adjust with Z / X / C / V (or arrow keys), or press Enter to start prescan.".into()
                    };
                    al.0.lock().unwrap().active = true;
                    emit(Event::FrameAlignRequired { reason: reason.clone(), auto_failed });
                    emit(Event::Step(format!("Manual first-frame positioning: {reason}")));
                    let mut last_poll = std::time::Instant::now() - std::time::Duration::from_secs(1);
                    let mut confirmed = false;
                    let mut motion_no_change_count = 0u32;
                    let mut st10_warned = false;
                    loop {
                        let next_act = {
                            let (m, cv) = &**al;
                            let mut g = m.lock().unwrap();
                            if g.queue.is_empty() {
                                let (g2, _) = cv.wait_timeout(g, std::time::Duration::from_millis(90)).unwrap();
                                g = g2;
                            }
                            g.queue.pop_front()
                        };
                        let mut shifted = false;
                        let mut was_motion = false;
                        let prev_luma = if matches!(next_act, Some(FrameAlignAction::Shift(k)) if k.is_motion()) {
                            al.0.lock().unwrap().latest_frame.as_ref().map(|f| f.luma.clone())
                        } else {
                            None
                        };
                        match next_act {
                            Some(FrameAlignAction::Shift(key)) => {
                                let res = if key.is_fine_pulse() {
                                    let r1 = self.film_adjust(key);
                                    if r1.is_ok() {
                                        std::thread::sleep(std::time::Duration::from_millis(25));
                                        let _ = self.film_adjust(FilmAdjustKey::Release);
                                        let _ = self.film_adjust(FilmAdjustKey::Stop);
                                    }
                                    r1
                                } else {
                                    self.film_adjust(key)
                                };
                                if let Err(e) = res {
                                    self.c.log.note(format!("CY_FILM_ADJUST 0xb440 error: {e}"));
                                    emit(Event::Warn(format!("Film adjust ({}) failed: {e}", key.label())));
                                } else {
                                    shifted = true;
                                    was_motion = key.is_motion();
                                }
                            }
                            Some(FrameAlignAction::MaskPress(press)) => {
                                if let Err(e) = self.mask_press(press) {
                                    self.c.log.note(format!("CY_FLM_PRS 0x340b error: {e}"));
                                    emit(Event::Warn(format!("Mask press/release failed: {e}")));
                                } else {
                                    shifted = true;
                                }
                            }
                            Some(FrameAlignAction::Confirm) => {
                                confirmed = true;
                                break;
                            }
                            Some(FrameAlignAction::Cancel) | Some(FrameAlignAction::FinishRoll) => {
                                let _ = self.film_adjust(FilmAdjustKey::Stop);
                                break;
                            }
                            None => {}
                        }
                        // Drain unsolicited state indications without blocking; surface routing/carrier errors
                        while let Ok(e) = self.c.recv_timeout(5) {
                            if e.ec == ec::IND_STATE {
                                self.note_calibration(&e, emit);
                                if e.payload.len() >= 0x20 {
                                    if let Some(c) = crate::status::CarrierStatus::decode(&e.payload[4..0x20]) {
                                        emit(Event::CarrierStatus(c));
                                        if c.comm_error() || (c.not_initialised() && c.kind() == 0) {
                                            al.0.lock().unwrap().active = false;
                                            return Err(Error::Refused("Film carrier removed during alignment.".into()));
                                        }
                                    }
                                }
                            } else if e.ec == ec::NN_SEND_ERROR {
                                self.c.log.note(format!("align: NN_SEND_ERROR 0x8020 payload={:02x?}", e.payload));
                                emit(Event::Warn("Scanner router rejected film adjust packet (NN_SEND_ERROR 0x8020).".into()));
                            } else if e.ec == ec::IND_MSG_DISPLAY {
                                self.c.log.note(format!("align: IND_MSG_DISPLAY 0xb129 payload={:02x?}", e.payload));
                                if let Some(info) = Scanner::<T>::carrier_abort_fault(&e.payload) {
                                    al.0.lock().unwrap().active = false;
                                    return Err(Error::Refused(format!("[{}] {} — {}", info.error_id, info.title, info.action)));
                                }
                                self.c.inbox.push_back(e);
                            } else {
                                self.c.inbox.push_back(e);
                            }
                        }
                        if shifted || last_poll.elapsed() >= std::time::Duration::from_millis(180) {
                            if was_motion {
                                std::thread::sleep(std::time::Duration::from_millis(90));
                            }
                            if let Ok(Some(bytes)) = self.get_rtscan_and_pull() {
                                if let Some(frame) = RtScanFrame::from_dtm_bytes_for_mask(&bytes, cfg.mask) {
                                    if was_motion && carrier_auto_locked && !st10_warned {
                                        if let Some(prev) = prev_luma.as_ref() {
                                            if prev.len() == frame.luma.len() && !prev.is_empty() {
                                                let diff_sum: u64 = prev.iter().zip(frame.luma.iter())
                                                    .map(|(&a, &b)| (a as i32 - b as i32).unsigned_abs() as u64)
                                                    .sum();
                                                let mean_diff = diff_sum as f64 / prev.len() as f64;
                                                if mean_diff < 0.35 {
                                                    motion_no_change_count += 1;
                                                    if motion_no_change_count >= 2 {
                                                        st10_warned = true;
                                                        emit(Event::Warn(
                                                            "Carrier auto-locked Frame 1 (CYA25 sm3 st 10, 0x711b w2=1): SP500 firmware ignores 0xb440 jog keys when Frame 1 is already auto-detected. Press Enter to start prescan (jog keys activate automatically whenever auto-detect misses).".into()
                                                        ));
                                                    }
                                                } else {
                                                    motion_no_change_count = 0;
                                                }
                                            }
                                        }
                                    }
                                    al.0.lock().unwrap().latest_frame = Some(frame.clone());
                                    emit(Event::RtScan { frame });
                                }
                            }
                            last_poll = std::time::Instant::now();
                        }
                    }
                    al.0.lock().unwrap().active = false;
                    if !confirmed {
                        return Err(Error::Refused("First-frame alignment cancelled by operator".into()));
                    }
                }
            }

            emit(Event::Step("FRAME_DECISION 0x311d: locking frame position before prescan".into()));
            self.frame_decision()?;
            Ok(())
        })();
        // Drain any pending RTSCAN strip buffers in CMM memory on error/cancel before stopping RTSCAN
        if res.is_err() {
            let mut drained = 0u32;
            let drain_deadline = std::time::Instant::now() + std::time::Duration::from_millis(1500);
            while drained < 8 && std::time::Instant::now() < drain_deadline {
                match self.get_rtscan_and_pull() {
                    Ok(Some(_)) => drained += 1,
                    Ok(None) | Err(_) => break,
                }
            }
            if drained > 0 {
                self.c.log.note(format!("drained {drained} pending RTSCAN strip buffer(s) on intake abort to free CMM buffer"));
            }
        }
        // Always stop RTSCAN so Gsgb_FlgRealTimeScan is never left set in firmware [CODE + DATA]
        emit(Event::Step("RTSCAN_COMPLETION 0x310a: stopping real-time strip scan".into()));
        let stop_res = self.rtscan_stop();
        res?;
        stop_res?;
        Ok(())
    }

    /// 0.2.15 experiment: 0xb138 (8 bytes, mode word 0) as ScanMain's PI search sends it before the intake
    /// prescan [CODE ScanMain FUN_00414860]. The firmware only stores the mode word
    /// (Gsgb_RcvSpInd_EjectMode 0x75218) [CODE]; no reply is expected.
    pub fn exp_intake_eject_mode(&mut self) -> Result<()> {
        let p = self.payload(None, 0xb138, 8);
        self.c.log.note("EXPERIMENT --exp-intake 3112: sending 0xb138 (eject mode 0) before the intake prescan, as ScanMain's PI search does");
        self.c.send(ids::oid::GMB_MAIN, 0xb138, p)
    }

    /// 0.2.13: whole-roll prescan with ONE request, as the Fujifilm software does [CODE].
    ///
    /// After FRAME_EXECUTION 0x311b the firmware root is in state 2. One PRESCAN_EXECUTION 0x310c moves it
    /// to state 3 (normal prescan, m0_4) [CODE fw m0_3e9s0p]; one FIRST_PRESCAN_EXECUTION 0x3112 moves it to
    /// state 4 (fast prescan, m0_5) [CODE fw m0_3e10s0p]. In both cases the firmware prescans frame after
    /// frame by itself, advancing the film with carrier NXT_PRS, and sends one completion indication per
    /// frame (0xb10e normal / 0xb115 fast). The host does not send anything per frame and does not send
    /// 0x311b again [CODE fw m0_4e12s1p / m0_5e14s1p; ScanMain CScnEvsHSearchPI / CScnEvsNSearchPI send one
    /// request and collect the indications]. The end of the film is the film-end flag (koma +0xe == 1) in the
    /// last frame's completion (0xb10e +0x180, 0xb115 +0x1ac); the request's reply (0x710c / 0x7112,
    /// status 0) follows at the end [CODE].
    ///
    /// The normal prescan is used unless `fast` (prescan kind "fast"): FINESCAN 0x3110 is handled in the
    /// normal-prescan state, not in the fast-prescan state [CODE fw m0_4 maps 0x3110, m0_5 does not].
    /// Each completion's image is pulled before the next message is handled. Returns the completions in
    /// arrival order with their images, numbered 1..N by the caller.
    /// 0.2.13: one whole-roll prescan request (0x310c normal or 0x3112 fast) [CODE fw m0_3/m0_4/m0_5].
    /// Returns all `(completion_edb, image_block)` pairs after the roll completes.
    pub fn prescan_whole_roll(&mut self, cfg: &QuickScanConfig, fast: bool, sh: &Shared, emit: &mut dyn FnMut(Event)) -> Result<Vec<(Edb, Block)>> {
        let mut out = vec![];
        self.prescan_whole_roll_streaming(cfg, fast, sh, emit, |_frame, ind, blk, _emit| {
            out.push((ind, blk));
        })?;
        Ok(out)
    }

    /// Real-time streaming whole-roll prescan: invokes `on_frame` immediately after each frame's
    /// completion indication (`0xb10e` / `0xb115`) and DTM block pull completes, so UI filmstrips
    /// can stack previews live as the scanner advances through the roll.
    pub fn prescan_whole_roll_streaming<F>(
        &mut self,
        cfg: &QuickScanConfig,
        fast: bool,
        sh: &Shared,
        emit: &mut dyn FnMut(Event),
        mut on_frame: F,
    ) -> Result<u32>
    where
        F: FnMut(u32, Edb, Block, &mut dyn FnMut(Event)),
    {
        let (req, len, ind, resp_, cancel) = if fast {
            (ec::FIRST_PRESCAN_EXECUTION, 0xd4, ec::IND_FIRST_PRESCAN_COMPLETION, 0x7112u16, ec::FIRST_PRESCAN_CANCEL)
        } else {
            (ec::PRESCAN_EXECUTION, 0x40, ec::IND_PRESCAN_COMPLETION, 0x710cu16, ec::PRESCAN_CANCEL)
        };
        let mut p = if !fast && !cfg.payloads.contains_key(&req) {
            crate::payload::prescan::s2_for_mask_and_film(cfg.mask, cfg.film.wire_mode())
        } else {
            self.payload(Some(cfg), req, len)
        };
        if fast && !cfg.payloads.contains_key(&req) {
            if cfg.exp_intake_first_prescan && p.len() >= 8 {
                // ScanMain sets 0x3112 +4 to 1 (or 2) [CODE FUN_004169c0]; the 0.2.12 run sent +4 = 1 [DATA]
                p[4..8].copy_from_slice(&1u32.to_be_bytes());
            }
            if p.len() >= 0x1c {
                // FIRST_PRESCAN_EXECUTION +0x18 writes global PPC25 film mode 0x0031bfa2 [CODE PPC25 0x00070440]
                p[0x18..0x1c].copy_from_slice(&(cfg.film.wire_mode() as u32).to_be_bytes());
            }
        }
        let prescan_dims = if !fast { crate::payload::prescan::dims_from_payload(&p) } else { None };
        // 0.2.14: the state the prescan is sent in (read-only)
        let d = self.prescan_state_diag(&format!("before {} {:#06x}", ec::name(req), req));
        self.c.log.note(d);
        if p.len() > 4 && p[4..].iter().any(|&b| b != 0) {
            self.c.log.note(format!("{} payload carries non-zero S2 fields (dims {:?})", ec::name(req), prescan_dims));
        } else {
            self.c.log.note(format!("{} payload: all fields zero", ec::name(req)));
        }
        // Discard any stale prescan replies/completions left in inbox from an earlier cancelled/interrupted roll
        // (e.g. a trailing 0x710c status 1 after PRESCAN_CANCEL 0x310d must never abort the next roll!),
        // releasing any CMM TagAreas on discarded completions so scanner SDRAM never leaks across rolls.
        let mut stale = 0usize;
        let mut dropped_prescans = Vec::new();
        let mut kept = std::collections::VecDeque::with_capacity(self.c.inbox.len());
        while let Some(m) = self.c.inbox.pop_front() {
            let drop_it = matches!(
                m.ec,
                0x710c | 0x7112 | ec::IND_PRESCAN_COMPLETION | ec::IND_FIRST_PRESCAN_COMPLETION | ec::IND_FIRST_BASEDENSITY
            );
            if drop_it {
                stale += 1;
                if matches!(m.ec, ec::IND_PRESCAN_COMPLETION | ec::IND_FIRST_PRESCAN_COMPLETION) {
                    dropped_prescans.push(m);
                }
            } else {
                kept.push_back(m);
            }
        }
        self.c.inbox = kept;
        for m in dropped_prescans {
            self.release_completion_buffers(&m);
        }
        // Carrier messages read before now are in `state_history`. Left here, "carrier removed" from a finished
        // jam recovery would stop the first roll after it.
        if self.active_carrier_fault().is_none() {
            self.c.inbox.retain(|m| m.ec != ec::IND_MSG_DISPLAY);
        }
        if stale > 0 {
            self.c.log.note(format!("discarded {stale} stale prescan message(s) from inbox before {:#06x}", req));
        }
        self.c.log.note(format!("{} {:#06x}: one request for the whole roll; the scanner advances the film itself and reports each frame", ec::name(req), req));
        self.c.send(ids::oid::GMB_MAIN, req, p)?;
        let mut received: u32 = 0;
        let mut reply_seen = false;
        let mut end_seen = false;
        // generous per-frame wait: a frame takes seconds on hardware [ESTIMATE]; the whole roll must finish
        let per_frame = std::time::Duration::from_secs(if fast { 180 } else { 240 });
        let mut deadline = std::time::Instant::now() + per_frame;
        let stop = |s: &mut Self, why: String| {
            s.c.log.note(format!("{why}: sending {} to stop the prescan (never POFFCHK)", ec::name(cancel)));
            let cp = s.payload(None, cancel, 4);
            match s.c.request_timeout(ids::oid::GMB_MAIN, cancel, cp, 10_000) {
                Ok(r) => s.c.log.note(format!("{} reply status {}", ec::name(cancel), rd32(&r.payload, 4))),
                Err(e2) => s.c.log.note(format!("{} failed: {e2:?}", ec::name(cancel))),
            }
            // Drain the trailing cancelled PRESCAN_EXECUTION_RES (0x710c status 1) and release any buffered
            // completions so CMM memory does not leak and stale replies cannot abort the next roll.
            let drain_until = std::time::Instant::now() + std::time::Duration::from_millis(1500);
            let mut got_res = s.drain_inbox_prescan_completions(resp_, ind);
            while !got_res && std::time::Instant::now() < drain_until {
                match s.c.recv_timeout(150) {
                    Ok(m) if m.ec == resp_ => {
                        s.c.log.note(format!("drained trailing cancelled {} status {}", ec::name(m.ec), rd32(&m.payload, 4)));
                        got_res = true;
                    }
                    Ok(m) if m.ec == ind => {
                        s.release_completion_buffers(&m);
                    }
                    Ok(m) => s.c.inbox.push_back(m),
                    Err(Error::Timeout) => {}
                    Err(_) => break,
                }
            }
        };
        loop {
            if sh.0.lock().unwrap().cancel {
                stop(self, "cancelled by the operator during the prescan".into());
                return Ok(received);
            }
            // messages already queued first
            let e = if let Some(i) = self.c.inbox.iter().position(|e| {
                e.ec == ind
                    || e.ec == resp_
                    || e.ec == ec::IND_STATE
                    || e.ec == ec::IND_MSG_DISPLAY
                    || e.ec == ec::IND_FILM_135
            }) {
                self.c.inbox.remove(i).unwrap()
            } else {
                match self.c.recv_timeout(250) {
                    Ok(e) => e,
                    Err(Error::Timeout) => {
                        if std::time::Instant::now() > deadline {
                            let why = format!("no prescan completion or reply for {} s ({received} frame(s) received)", per_frame.as_secs());
                            if !reply_seen { stop(self, why.clone()); }
                            if reply_seen && received > 0 { break; }
                            return Err(Error::Refused(format!("whole-roll prescan incomplete: {why}")));
                        }
                        continue;
                    }
                    Err(e) => return Err(e),
                }
            };
            if e.ec == ec::IND_STATE { self.note_calibration(&e, emit); continue; }
            if e.ec == ec::IND_FILM_135 {
                self.c.log.note(format!(
                    "during the whole-roll prescan: {}",
                    crate::status::describe_ec(e.ec, &e.payload)
                        .unwrap_or_else(|| format!("{} {:04x}->{:04x} len {}", ec::name(e.ec), e.sid, e.did, e.payload.len()))
                ));
                if let Some(dx) = crate::dx::DxFilm135::decode_payload(&e.payload) {
                    sh.0.lock().unwrap().roll_dx = Some(dx.clone());
                    emit(Event::DxDetected(dx));
                }
                self.others.push_back(e);
                continue;
            }
            if e.ec == ec::IND_MSG_DISPLAY {
                if let Some(info) = Self::carrier_abort_fault(&e.payload) {
                    self.c.log.err(format!("prescan aborted by carrier fault: [{}] {} (0x{:04x}) — {}", info.error_id, info.title, info.code, info.action));
                    if self.drain_inbox_prescan_completions(resp_, ind) {
                        reply_seen = true;
                    }
                    if !reply_seen && self.drain_prescan_after_abort(resp_, ind, 1500) {
                        reply_seen = true;
                    }
                    if !reply_seen {
                        let cp = self.payload(None, cancel, 4);
                        let _ = self.c.request_timeout(ids::oid::GMB_MAIN, cancel, cp, 3_000);
                        if self.drain_prescan_after_abort(resp_, ind, 1000) {
                            reply_seen = true;
                        }
                    }
                    let _ = reply_seen;
                    while let Some(o) = self.others.pop_front() { self.c.inbox.push_back(o); }
                    return Err(Error::Refused(format!("[{}] {} — {}", info.error_id, info.title, info.action)));
                }
                self.c.log.note(format!("during the whole-roll prescan: {}", crate::status::describe_ec(e.ec, &e.payload)
                    .unwrap_or_else(|| format!("{} {:04x}->{:04x} len {}", ec::name(e.ec), e.sid, e.did, e.payload.len()))));
                self.others.push_back(e);
                continue;
            }
            if e.ec == resp_ {
                let st = rd32(&e.payload, 4);
                self.c.log.note(format!("{} reply {:#06x} status {st} after {received} frame(s)", ec::name(req), e.ec));
                if st != 0 {
                    if let Some(info) = self.drain_carrier_fault(250) {
                        while let Some(o) = self.others.pop_front() { self.c.inbox.push_back(o); }
                        return Err(Error::Refused(format!("[{}] {} — {}", info.error_id, info.title, info.action)));
                    }
                    if received == 0 {
                        self.c.log.note(format!("{} refused with status {st}: no prescan was started (nothing to cancel)", ec::name(req)));
                        let why = self.diagnose_prescan_refusal(req);
                        return Err(Error::Refused(format!("{} {:#06x} refused with status {st}: {why}", ec::name(req), req)));
                    }
                    emit(Event::Warn(format!("Prescan reply {:#06x} status {st} after {received} frame(s)", e.ec)));
                }
                reply_seen = true;
                // the reply comes at the end of the film [CODE]; give a late last completion a moment
                // (1.5 s once frames have been received so post-prescan wait is short; 10 s if zero received)
                if end_seen { break; }
                let grace_ms = if received > 0 { 1_500 } else { 10_000 };
                deadline = std::time::Instant::now() + std::time::Duration::from_millis(grace_ms);
                continue;
            }
            if e.ec == ind {
                let c = crate::prescan::Completion::decode(e.ec, &e.payload);
                let end = c.as_ref().map_or(false, |c| c.is_film_end());
                let n = received + 1;
                emit(Event::Step(format!("Prescan frame {n} (forward, scanner-advanced){}", if end { ": film-end flag set" } else { "" })));
                let blk = self.fetch_with_dims(&e, cfg, prescan_dims, 60_000)?;
                received = n;
                on_frame(n, e, blk, emit);
                deadline = std::time::Instant::now() + per_frame;
                if end { end_seen = true; }
                if end_seen && reply_seen { break; }
                // 135 Half-Frame 36-exp rolls yield 72-76 frames; SP500 firmware table holds 98 slots (1..=96 safe cap).
                if received >= 96 { stop(self, "96 frames received without an end-of-film indication".into()); break; }
                continue;
            }
            self.c.log.note(format!("during the whole-roll prescan: {}", crate::status::describe_ec(e.ec, &e.payload)
                .unwrap_or_else(|| format!("{} {:04x}->{:04x} len {}", ec::name(e.ec), e.sid, e.did, e.payload.len()))));
            self.others.push_back(e);
        }
        // unrelated messages go back to the inbox for the later steps
        while let Some(e) = self.others.pop_front() { self.c.inbox.push_back(e); }
        if !end_seen {
            emit(Event::Warn(format!("Prescan ended ({} reply) without a completion carrying the film-end flag; {received} frame(s) received", if reply_seen { "final" } else { "no" })));
        }
        Ok(received)
    }

    /// Decode the scanner's calibration ("white adjustment") request level from a 0xb105 indication and
    /// report it. Level 2 = the scanner asks for a calibration [CODE ScanMain FUN_0044b3d0].
    pub fn note_calibration(&mut self, e: &Edb, emit: &mut dyn FnMut(Event)) {
        let Some(c) = crate::status::CalibrationStatus::from_ind_state(&e.payload) else { return };
        let changed = self.calib_level != Some(c.level());
        self.calib_level = Some(c.level());
        self.calib_last = Some(c);
        if c.requested() {
            self.calib_requested = true;
            if changed {
                self.c.log.note(format!("{}: the scanner asks for a calibration (white adjustment)", c.describe()));
                emit(Event::Warn(format!("The scanner reports that a calibration (white adjustment) is needed: {}. It is not run automatically.                     After the roll, take the film out and run the calibration only with --allow-hw.", c.describe())));
            }
        } else if changed {
            self.c.log.note(c.describe());
        }
    }

    /// Latest calibration status seen in 0xb105.
    pub fn calibration_status(&self) -> Option<crate::status::CalibrationStatus> { self.calib_last }

    /// 0.2.13: SCANNERCORRECT 0x311a (8 bytes, u16 mode at +4) [CODE ScanMain FUN_00442b40]. In firmware it is
    /// handled only in root state 1 and restarts the sk0 startup sequence [CODE fw m0_2e2s0p]; the reply
    /// 0x711a follows [CODE fw m0_2e14s1p]. ScanMain waits up to 240 s [CODE].
    /// Refused unless `allow_hw`, and unless the last carrier status says no film is in the carrier: whether
    /// the Fujifilm software requires the film out is not settled [ESTIMATE], so this driver requires it.
    pub fn scanner_correct(&mut self, mode: u16, allow_hw: bool) -> Result<Edb> {
        self.scanner_correct_opt(mode, allow_hw, false)
    }

    /// Like [`Self::scanner_correct`], with `allow_resumed_no_status`: on a resumed session
    /// (`RUNNINGLOG` status 0, where the prior process's `0xb105` was not witnessed), allow
    /// calibration when the operator explicitly requested it as long as no film indication or
    /// film-present `0xb105` has been seen.
    pub fn scanner_correct_opt(&mut self, mode: u16, allow_hw: bool, allow_resumed_no_status: bool) -> Result<Edb> {
        if !allow_hw { return Err(Error::Refused("calibration (SCANNERCORRECT 0x311a) needs --allow-hw".into())); }
        // pick up status / film indications that arrived but were not read yet (e.g. after FILMEJECT)
        let t0 = std::time::Instant::now();
        while t0.elapsed() < std::time::Duration::from_millis(1500) {
            match self.c.recv_timeout(300) { Ok(e) => self.c.inbox.push_back(e), Err(_) => break }
        }
        let mut last: Option<Option<crate::status::CarrierStatus>> = None;
        for e in &self.c.state_history {
            if e.ec == ec::IND_FILM_135 || e.ec == ec::IND_FILM_240 { last = Some(None); } // film indication: film in
            if e.ec == ec::IND_STATE && e.payload.len() >= 0x20 { last = Some(crate::status::CarrierStatus::decode(&e.payload[4..0x20])); }
            if e.ec == 0x7493 && e.payload.len() >= 0x14 { last = Some(crate::status::CarrierStatus::decode(&e.payload[4..0x14])); }
        }
        match last {
            Some(Some(c)) if c.is_mfc() && c.mfc_calib_ready() => {}
            Some(Some(c)) if c.is_mfc() => {
                return Err(Error::Refused(format!(
                    "MFC-10AR white calibration refused: {} is installed. Remove the film mask holder (or insert the calibration plate) first.",
                    c.mfc_mask_name()
                )));
            }
            Some(Some(c)) if !c.film_maybe_in_carrier() => {}
            Some(Some(c)) => return Err(Error::Refused(format!("calibration refused: the carrier still reports film ({}); take the film out first", c.describe()))),
            Some(None) => return Err(Error::Refused("calibration refused: the last film report is a film indication, so the film may still be in; take the film out first".into())),
            None if allow_resumed_no_status => {
                self.c.log.note("SCANNERCORRECT 0x311a: resumed session without prior 0xb105 — proceeding per explicit operator calibration request (ensure carrier is empty)");
            }
            None => return Err(Error::Refused("calibration refused: no carrier status seen, so film-out cannot be confirmed".into())),
        }
        let mut p = self.payload(None, ec::SCANNERCORRECT, 8);
        p.resize(8, 0);
        p[4..6].copy_from_slice(&mode.to_be_bytes());
        self.c.log.note(format!("SCANNERCORRECT 0x311a mode {mode} (film out, --allow-hw)"));
        let r = self.c.request_timeout(ids::oid::GMB_MAIN, ec::SCANNERCORRECT, p, 240_000)?;
        let st = rd32(&r.payload, 4);
        self.c.log.note(format!("SCANNERCORRECT reply {:#06x} status {st}", r.ec));
        if st != 0 {
            let _ = self.c.listen(250);
            return Err(Error::Device(st));
        }
        self.calib_requested = false;
        Ok(r)
    }

    /// Read-only: after INITIALIZE, collect state (0xb105), message (0xb129/0xb12a) and film (0xb11e/0xb11f)
    /// indications for `ms`. Scanner requests (UPLOAD) keep being serviced by the session meanwhile.
    pub fn settle(&mut self, ms: u32) -> Result<Readiness> {
        let mut rd = Readiness::default();
        let _ = self.c.listen(ms);
        let evs: Vec<Edb> = self.c.state_history.clone();
        for e in &evs { Self::note_readiness(&mut rd, e); }
        if rd.film.is_some() { self.film_seen = rd.film; }
        Ok(rd)
    }
    /// Most recent active carrier fault requiring tray removal/reinstall, if any.
    pub fn active_carrier_fault(&self) -> Option<crate::status::ErrorInfo> {
        let mut rd = Readiness::default();
        let mut last_jam: Option<crate::status::ErrorInfo> = None;
        for e in &self.c.state_history {
            Self::note_readiness(&mut rd, e);
            if e.ec == ec::IND_MSG_DISPLAY {
                if let Some(info) = crate::status::MsgDisplay::decode(&e.payload).and_then(|m| m.info()) {
                    if info.is_film_stuck() {
                        last_jam = Some(info);
                    }
                }
            }
        }
        if let Some(info) = rd.active_errors.iter().rev().find(|e| e.requires_carrier_reseat).copied() {
            return Some(info);
        }
        if rd.film_jam_active {
            return last_jam.or_else(|| crate::status::lookup_error(0x13ee));
        }
        if rd.carrier_link_error {
            return crate::status::lookup_error(0x14b4);
        }
        None
    }

    fn drain_carrier_fault(&mut self, wait_ms: u32) -> Option<crate::status::ErrorInfo> {
        if let Some(info) = self.active_carrier_fault() {
            return Some(info);
        }
        let deadline = std::time::Instant::now() + std::time::Duration::from_millis(wait_ms as u64);
        while std::time::Instant::now() < deadline {
            let left = deadline.saturating_duration_since(std::time::Instant::now()).as_millis() as u32;
            match self.c.recv_timeout(left.clamp(1, 120)) {
                Ok(e) => {
                    self.c.inbox.push_back(e);
                    if let Some(info) = self.active_carrier_fault() {
                        return Some(info);
                    }
                }
                Err(Error::Timeout) => break,
                Err(_) => break,
            }
        }
        self.active_carrier_fault()
    }

    pub fn note_readiness(rd: &mut Readiness, e: &Edb) {
        match e.ec {
            ec::IND_STATE if e.payload.len() >= 0x44 => {
                rd.gmb_state = Some(rd32(&e.payload, 0x38));
                rd.startup_word = Some(rd32(&e.payload, 0x3c));
                rd.carrier_reported = e.payload[4..0x20].iter().any(|&b| b != 0);
                rd.carrier = crate::status::CarrierStatus::decode(&e.payload[4..0x20]);
                if let Some(c) = rd.carrier {
                    if c.comm_error() {
                        rd.carrier_link_error = true;
                    }
                    if (c.comm_error() || !c.ready()) && rd.film_jam_active {
                        rd.carrier_removed_since_jam = true;
                    }
                    if c.ready() {
                        rd.carrier_link_error = false;
                        rd.carrier_syncing = false;
                        rd.active_errors.retain(|err| !matches!(
                            err.category,
                            crate::status::ErrorCategory::CarrierRemoved
                                | crate::status::ErrorCategory::CarrierSyncing
                                | crate::status::ErrorCategory::CarrierCoverOrLock
                        ));
                        if rd.film_jam_active {
                            if rd.carrier_removed_since_jam && !c.film_in_carrier() && c.film_state_nibble() == 0 {
                                rd.film_jam_active = false;
                                rd.carrier_removed_since_jam = false;
                                rd.active_errors.retain(|err| err.category != crate::status::ErrorCategory::FilmJam);
                            } else if rd.carrier_removed_since_jam && (c.film_in_carrier() || c.film_state_nibble() != 0) {
                                // Carrier was put back WITH film still inside: operator must remove it again.
                                rd.carrier_removed_since_jam = false;
                            }
                        } else {
                            rd.active_errors.retain(|err| err.category != crate::status::ErrorCategory::FilmJam);
                        }
                    }
                }
                rd.notes.push(crate::status::ind_state(&e.payload).unwrap_or_default());
                if let Some(c) = crate::status::CalibrationStatus::from_ind_state(&e.payload) {
                    rd.calibration = Some(c);
                    rd.notes.push(c.describe());
                }
            }
            0x7493 if e.payload.len() >= 0x14 => {
                rd.carrier_reported = e.payload[4..0x14].iter().any(|&b| b != 0);
                rd.carrier = crate::status::CarrierStatus::decode(&e.payload[4..0x14]);
                if let Some(c) = rd.carrier {
                    if c.comm_error() {
                        rd.carrier_link_error = true;
                    }
                    if c.ready() {
                        rd.carrier_link_error = false;
                        rd.carrier_syncing = false;
                        rd.active_errors.retain(|err| !matches!(
                            err.category,
                            crate::status::ErrorCategory::CarrierRemoved
                                | crate::status::ErrorCategory::CarrierSyncing
                                | crate::status::ErrorCategory::CarrierCoverOrLock
                        ));
                    }
                    rd.notes.push(c.describe());
                }
            }
            ec::IND_FILM_135 | ec::IND_FILM_240 => { rd.film = Some(e.ec); rd.notes.push(format!("{} payload {}", ec::name(e.ec), crate::capture::hex(&e.payload))); }
            ec::IND_MSG_DISPLAY | ec::IND_MSG_CLEAR => {
                let m = crate::status::MsgDisplay::decode(&e.payload);
                if let Some(msg) = m {
                    if e.ec == ec::IND_MSG_DISPLAY {
                        if let Some(info) = msg.info() {
                            if info.category == crate::status::ErrorCategory::CarrierRemoved {
                                rd.carrier_link_error = true;
                                if rd.film_jam_active {
                                    rd.carrier_removed_since_jam = true;
                                }
                            }
                            if info.is_film_stuck() {
                                rd.film_jam_active = true;
                                rd.carrier_removed_since_jam = rd.carrier_link_error;
                            }
                            if info.category == crate::status::ErrorCategory::CarrierSyncing {
                                rd.carrier_syncing = true;
                            }
                            if !matches!(
                                info.category,
                                crate::status::ErrorCategory::Info | crate::status::ErrorCategory::Protocol
                            ) && !rd.active_errors.iter().any(|x| x.code == info.code)
                            {
                                rd.active_errors.push(info);
                            }
                        } else if msg.msg == 0x14b4 {
                            rd.carrier_link_error = true;
                            if rd.film_jam_active {
                                rd.carrier_removed_since_jam = true;
                            }
                        }
                    } else {
                        // IND_MSG_CLEAR 0xb12a: clear message text only; never clear `film_jam_active`
                        // until `0xb105` reports carrier removed and reinstalled empty + ready.
                        rd.active_errors.retain(|x| x.code != msg.msg);
                        if matches!(msg.msg, 0x15ed | 0x15ee) {
                            rd.carrier_syncing = false;
                        }
                        if msg.info().map_or(msg.msg == 0x14b4, |i| {
                            i.category == crate::status::ErrorCategory::CarrierRemoved
                        }) && rd.carrier.map_or(false, |c| c.ready())
                            && !rd
                                .active_errors
                                .iter()
                                .any(|e| e.category == crate::status::ErrorCategory::CarrierRemoved)
                        {
                            rd.carrier_link_error = false;
                        }
                    }
                }
                rd.notes.push(m.map(|m| format!("{} {}", ec::name(e.ec), m.describe())).unwrap_or_default());
            }
            0x7493 => {
                rd.carrier = e.payload.get(4..0x14).and_then(crate::status::CarrierStatus::decode);
                rd.notes.push(crate::status::cy_version_reply(&e.payload).unwrap_or_default());
            }
            _ => {}
        }
    }

    /// The conservative gate before the first prescan: settle, then wait for film / carrier, and refuse
    /// unless `cfg.prescan_force`. Carrier link errors and film jams are NEVER overridden. Nothing is sent.
    pub fn prescan_preflight(&mut self, cfg: &QuickScanConfig) -> Result<Readiness> {
        let rd = self.observe_readiness(cfg)?;
        if rd.needs_carrier_recovery() {
            let detail = match rd.latest_error() {
                Some(info) => format!("[{}] {} — {}", info.error_id, info.title, info.action),
                None => format!("{}. Remove and firmly reinstall the empty film carrier until it latches.", rd.summary()),
            };
            return Err(Error::Refused(format!("not prescanning: {detail}")));
        }
        if !rd.ready_for_prescan() && !cfg.prescan_force {
            return Err(Error::Refused(format!("not prescanning: {}. Check that the film carrier is attached and film is loaded (see README_HARDWARE_TEST S8); \
                override with --prescan-force only if the carrier is known to be ready", rd.summary())));
        }
        // Prior resolved carrier messages are preserved in `state_history`; clear them from `inbox`
        // so finished jam/reseat recovery cannot abort the upcoming `FRAME_EXECUTION 0x311b` or `0x310c`.
        if self.active_carrier_fault().is_none() {
            self.c.inbox.retain(|m| m.ec != ec::IND_MSG_DISPLAY);
        }
        Ok(rd)
    }

    /// Settle for `cfg.settle_ms`, then wait up to `cfg.film_wait_ms` for film / carrier. Read-only.
    pub fn observe_readiness(&mut self, cfg: &QuickScanConfig) -> Result<Readiness> {
        let mut rd = self.settle(cfg.settle_ms)?;
        if !rd.ready_for_prescan() && cfg.film_wait_ms > 0 {
            let deadline = std::time::Instant::now() + std::time::Duration::from_millis(cfg.film_wait_ms as u64);
            while !rd.ready_for_prescan() {
                let left = deadline.saturating_duration_since(std::time::Instant::now()).as_millis() as u32;
                if left == 0 { break; }
                match self.c.recv_timeout(left.min(250)) { Ok(e) => { Self::note_readiness(&mut rd, &e); self.c.inbox.push_back(e); }, Err(Error::Timeout) => {}, Err(e) => return Err(e) }
            }
            if rd.film.is_some() { self.film_seen = rd.film; }
        }
        self.c.log.note(format!("after INITIALIZE: {}", rd.summary()));
        Ok(rd)
    }

    /// Fine scan one frame; returns the FINESCAN response (0x7110).
    /// 0.2.17: builds the ScanMain-verified 100-byte 135 full-frame payload (`finescan::s2_135`) unless
    /// `--payload-file` overrides `0x3110` or `cfg.s2_mode_init` is false [CODE ScanMain 0x434be0].
    pub fn finescan(&mut self, cfg: &QuickScanConfig, frame: u32) -> Result<Edb> {
        self.finescan_with_exp(cfg, frame, crate::expcorr::FineExposure::ZERO)
    }

    /// 0.2.22: send `FINESCAN_EXECUTION 0x3110` with per-frame `FineKoryo` LED exposure (`LightexpR/G/B`
    /// at `+0x28/+0x2c/+0x30`) and Digital ICE flag (`+0x44/+0x48`) [DATA vmware_recovery.log + CODE ScanMain].
    pub fn finescan_with_exp(&mut self, cfg: &QuickScanConfig, frame: u32, lightexp: crate::expcorr::FineExposure) -> Result<Edb> {
        self.finescan_with_exp_and_shift(cfg, frame, lightexp, 0)
    }

    /// Send `FINESCAN_EXECUTION 0x3110` with per-frame `FineKoryo` LED exposure, Digital ICE flag,
    /// and signed per-frame film-advance shift offset (`shift_001mm` in `0.01 mm` units, sent negated
    /// at `+0x10`, matching `REPRESCAN_EXECUTION 0x310f +0x30`) [CODE ScanMain 0x434c57].
    pub fn finescan_with_exp_and_shift(
        &mut self,
        cfg: &QuickScanConfig,
        frame: u32,
        lightexp: crate::expcorr::FineExposure,
        shift_001mm: i32,
    ) -> Result<Edb> {
        self.finescan_with_options(cfg, frame, lightexp, shift_001mm, false)
    }

    /// Send `FINESCAN_EXECUTION 0x3110` with per-frame `FineKoryo` LED exposure, Digital ICE flag,
    /// signed per-frame film-advance shift offset, and per-frame AF / post-clamp settle flag (`+0x3c`)
    /// [CODE ScanMain 0x434c57 / 0x434cdc].
    pub fn finescan_with_options(
        &mut self,
        cfg: &QuickScanConfig,
        frame: u32,
        lightexp: crate::expcorr::FineExposure,
        shift_001mm: i32,
        per_frame_af: bool,
    ) -> Result<Edb> {
        let ccd_rect = cfg.effective_ccd_rect_for_frame((0, 0));
        self.finescan_with_rect(cfg, frame, ccd_rect, lightexp, shift_001mm, per_frame_af, cfg.focus_offset_001mm)
    }

    /// Send `FINESCAN_EXECUTION 0x3110` with an explicit CCD ROI `(x0, y0, w, h)` and Menu `0441`
    /// focus offset (`focus_offset_001mm` at `+0x40`).
    #[allow(clippy::too_many_arguments)]
    pub fn finescan_with_rect(
        &mut self,
        cfg: &QuickScanConfig,
        frame: u32,
        ccd_rect: (u32, u32, u32, u32),
        lightexp: crate::expcorr::FineExposure,
        shift_001mm: i32,
        per_frame_af: bool,
        focus_offset_001mm: i32,
    ) -> Result<Edb> {
        let eff_res = cfg.effective_resolution();
        let p = if !cfg.payloads.contains_key(&ec::FINESCAN_EXECUTION) && cfg.s2_mode_init {
            let ice_flag = if cfg.film != FilmType::BwNeg && cfg.ir_scratch != packed::IrScratchStrength::Off { 1 } else { 0 };
            let p = finescan::s2_with_rect_exp_shift_af_focus(
                frame,
                eff_res as u32,
                ccd_rect,
                lightexp.as_array(),
                ice_flag,
                shift_001mm,
                per_frame_af,
                focus_offset_001mm,
            );
            let (x0, y0, cw, ch) = ccd_rect;
            let (ow, oh) = finescan::output_dims(eff_res as u32, cw, ch);
            self.c.log.note(format!(
                "FINESCAN_EXECUTION 0x3110 frame {frame} mask={} mag={}% opt_mag={:.3} def={} mode {} (shots {}, flags {:#06x}, shift={:+.2}mm, AF={}, focus_off={:+.2}mm, Lightexp R={} G={} B={}, ICE {}, CCD ROI {}x{} @ ({},{}), out {}x{}, magni {}) [CODE ScanMain]",
                cfg.mask.code(), cfg.mag_rate_pct, cfg.effective_opt_mag(), cfg.output_def.code(), eff_res as u32, finescan::shots_for_mode(eff_res as u32),
                eff_res.bit() | 0x0f, shift_001mm as f32 * 0.01, if per_frame_af { 1 } else { 0 }, focus_offset_001mm as f32 * 0.01,
                lightexp.r, lightexp.g, lightexp.b, ice_flag,
                cw, ch, x0, y0, ow, oh, finescan::DEFAULT_MAGNI
            ));
            p
        } else {
            let mut p = self.payload(Some(cfg), ec::FINESCAN_EXECUTION, finescan::LEN);
            p.resize(p.len().max(finescan::LEN), 0);
            p[finescan::FRAME..finescan::FRAME + 4].copy_from_slice(&(frame as i32).to_be_bytes()); // [CODE]
            let f = u32::from_be_bytes(p[finescan::MODE_FLAGS..finescan::MODE_FLAGS + 4].try_into().unwrap()) & !0x3c00;
            p[finescan::MODE_FLAGS..finescan::MODE_FLAGS + 4].copy_from_slice(&(f | eff_res.bit()).to_be_bytes()); // [CODE]
            p[finescan::F10..finescan::F10 + 4].copy_from_slice(&shift_001mm.to_be_bytes()); // un-negated; Roll 0024 verified
            p
        };
        let r = self.req(ec::FINESCAN_EXECUTION, p, 300_000)?;
        let st = rd32(&r.payload, 4);
        if st != 0 {
            if let Some(info) = self.drain_carrier_fault(250) {
                return Err(Error::Refused(format!("[{}] {} — {}", info.error_id, info.title, info.action)));
            }
            return Err(Error::Device(st));
        }
        Ok(r)
    }

    /// Re-prescan a single frame at a shifted film-advance position (`REPRESCAN_EXECUTION 0x310f`,
    /// 56 B -> `0x710f`, 364 B + DTM TagArea A/B) [CODE ScanMain `CScnEvsPINm::RequestRePreScan` 0x42ddc5].
    pub fn represcan_frame(&mut self, cfg: &QuickScanConfig, frame: u32, shift_001mm: i32) -> Result<Block> {
        let p = crate::payload::represcan::s2_for_mask(cfg.mask, frame, shift_001mm);
        let wire_shift = shift_001mm;
        self.c.log.note(format!(
            "REPRESCAN_EXECUTION 0x310f frame {frame} mask={} shift={:+.2}mm (wire={wire_shift}) [CODE ScanMain 0x42ddc5]",
            cfg.mask.code(), shift_001mm as f32 * 0.01
        ));
        let r = self.req(ec::REPRESCAN_EXECUTION, p, 120_000)?;
        let st = rd32(&r.payload, 4);
        if st != 0 {
            self.c.log.note(format!("REPRESCAN_EXECUTION reply 0x710f frame {frame} status {st}"));
            if let Some(info) = self.drain_carrier_fault(250) {
                return Err(Error::Refused(format!("[{}] {} — {}", info.error_id, info.title, info.action)));
            }
            return Err(Error::Device(st));
        }
        self.fetch_with_dims(&r, cfg, Some(cfg.mask.prescan_dims()), 60_000)
    }

    pub fn eject(&mut self) -> Result<Edb> {
        let p = self.payload(None, ec::FILMEJECT, 4);
        self.c.log.note("FILMEJECT 0x3119: eject/rewind film strip [DATA vmware.log #191]");
        let r = self.req(ec::FILMEJECT, p, 60_000)?;
        let st = rd32(&r.payload, 4);
        self.c.log.note(format!("FILMEJECT reply 0x7119 status {st}"));
        if st != 0 {
            if let Some(info) = self.drain_carrier_fault(250) {
                return Err(Error::Refused(format!("[{}] {} — {}", info.error_id, info.title, info.action)));
            }
            return Err(Error::Device(st));
        }
        let d = self.prescan_state_diag("after FILMEJECT 0x3119");
        self.c.log.note(d);
        Ok(r)
    }

    /// Clean Frontier S2 scanner shutdown (`CScnEvsSSStartEnd`): sends `SK_B389 0xb389` (stop scan
    /// engine) followed by `POFFCHK 0x3103` (`4 B -> 0x7103 8 B status 0`), which runs firmware
    /// `Cy END 0x3403` + `Sk END 0x330f` to power off the carrier, CCD sensor, and LED light source
    /// cleanly [DATA vmware.log L221565-L221604; CODE PROTOCOL.md 3.17].
    ///
    /// Only call this on explicit user shutdown/exit — NEVER during connect, startup, or abort.
    pub fn power_off(&mut self) -> Result<Edb> {
        let _ = self.sk_stop_ind();
        let p = self.payload(None, ec::POFFCHK, 4);
        self.c.log.note("SHUTDOWN POFFCHK 0x3103: powering off scan engine (0x330f) & carrier (0x3403) [DATA vmware.log L221597]");
        let r = self.req(ec::POFFCHK, p, 15_000)?;
        let st = rd32(&r.payload, 4);
        self.c.log.note(format!("SHUTDOWN reply 0x7103 status {st}"));
        if st != 0 { return Err(Error::Device(st)); }
        Ok(r)
    }

    fn wait_ec(&mut self, want: u16, ms: u32) -> Result<Edb> {
        if let Some(i) = self.c.inbox.iter().position(|e| e.ec == want) { return Ok(self.c.inbox.remove(i).unwrap()); }
        let deadline = std::time::Instant::now() + std::time::Duration::from_millis(ms as u64);
        loop {
            let left = deadline.saturating_duration_since(std::time::Instant::now()).as_millis() as u32;
            if left == 0 {
                self.c.log.err(format!("TIMEOUT waiting {ms} ms for {} ({want:#06x})", ec::name(want)));
                return Err(Error::Timeout);
            }
            let e = match self.c.recv_timeout(left) {
                Ok(e) => e,
                Err(Error::Timeout) => {
                    self.c.log.err(format!("TIMEOUT waiting {ms} ms for {} ({want:#06x})", ec::name(want)));
                    return Err(Error::Timeout);
                }
                Err(err) => return Err(err),
            };
            if e.ec == want { return Ok(e); }
            self.c.inbox.push_back(e);
        }
    }

    /// Pull one image block through DTM. Message shapes follow Ez2DtmApp [CODE]; the values
    /// (tag, block index, channel 2) and the order type4 -> data -> type6 -> type5 are [ESTIMATE].
    /// Data already pushed on lch 2/3 without a request is accepted too.
    pub fn pull_block(&mut self, tag: u32, timeout_ms: u32) -> Result<Vec<u8>> { self.pull_block_sized(tag, 0, timeout_ms) }

    /// `size` = block size in bytes: the firmware sends exactly that many bytes (and refuses a request
    /// larger than its CMM block) [CODE fw GDTM_DataReadReqFunc]. 0 = unknown (images: [ESTIMATE]).
    pub fn pull_block_sized(&mut self, tag: u32, size: u32, timeout_ms: u32) -> Result<Vec<u8>> {
        // Data that may already be waiting (unsolicited push).
        for ch in [ids::lch_index::DTM_DATA_LOW, ids::lch_index::DTM_DATA_HIGH] {
            if let Some(b) = self.c.link.take_pending(ch) { return Ok(b); }
        }
        let _ = self.c.link.take_pending(ids::lch_index::DTM_CTRL); // drain optional mock type-1 ready without stalling
        let tx = self.c.next_dtm_tx();
        // Fujifilm S2 sends DTM op=4 immediately with flag=2 (no pre-read ready packet) [DATA vmware.log]
        self.c.link.send(ids::lch_index::DTM_CTRL, &dtm::read_req(tx, tag, size, 1, 0, 2))?;
        let b = self.c.link.recv_timeout(ids::lch_index::DTM_DATA_LOW, timeout_ms)?;
        self.c.link.send(ids::lch_index::DTM_CTRL, &dtm::release_req(tx, tag, 1, 0))?;
        let _ = self.c.link.recv_timeout(ids::lch_index::DTM_CTRL, 2000); // type 5, optional
        Ok(b)
    }

    /// Read block `block` of `nblocks` of CMM block `tag` (`size` bytes each) and release it.
    pub fn pull_tagged(&mut self, tag: u32, size: u32, nblocks: u32, block: u32, timeout_ms: u32) -> Result<Vec<u8>> {
        let _ = self.c.link.take_pending(ids::lch_index::DTM_CTRL); // drain optional mock type-1 ready without stalling
        let tx = self.c.next_dtm_tx();
        self.c.log.note(format!("DTM read: tx {tx} tag {tag:#010x} size {size} block {}/{nblocks} flag 2", block + 1));
        self.c.link.send(ids::lch_index::DTM_CTRL, &dtm::read_req(tx, tag, size, nblocks, block, 2))?;
        let b = match self.c.link.recv_timeout(ids::lch_index::DTM_DATA_LOW, timeout_ms) {
            Ok(b) => b,
            Err(e) => {
                self.c.log.err(format!(
                    "DTM pull_tagged failed (tx {tx} tag {tag:#010x} size {size} block {}/{nblocks}, timeout {timeout_ms} ms): {e:?}",
                    block + 1
                ));
                return Err(e);
            }
        };
        self.c.link.send(ids::lch_index::DTM_CTRL, &dtm::release_req(tx, tag, nblocks, block))?;
        let _ = self.c.link.recv_timeout(ids::lch_index::DTM_CTRL, 2000); // type 5
        if b.len() as u32 != size { self.c.log.note(format!("DTM block: got {} bytes, requested {size}", b.len())); }
        Ok(b)
    }

    fn carrier_abort_fault(payload: &[u8]) -> Option<crate::status::ErrorInfo> {
        crate::status::MsgDisplay::decode(payload)
            .and_then(|m| m.info())
            .filter(|info| info.is_film_stuck() || info.category == crate::status::ErrorCategory::CarrierRemoved)
    }

    fn drain_inbox_prescan_completions(&mut self, resp_: u16, ind: u16) -> bool {
        let mut got_res = false;
        let mut dropped_inds = Vec::new();
        let mut kept = std::collections::VecDeque::with_capacity(self.c.inbox.len());
        while let Some(m) = self.c.inbox.pop_front() {
            if m.ec == resp_ {
                got_res = true;
            } else if m.ec == ind {
                dropped_inds.push(m);
            } else {
                kept.push_back(m);
            }
        }
        self.c.inbox = kept;
        for m in dropped_inds {
            self.release_completion_buffers(&m);
        }
        got_res
    }

    fn drain_prescan_after_abort(&mut self, resp_: u16, ind: u16, ms: u64) -> bool {
        let drain_until = std::time::Instant::now() + std::time::Duration::from_millis(ms);
        while std::time::Instant::now() < drain_until {
            match self.c.recv_timeout(150) {
                Ok(m2) if m2.ec == resp_ => return true,
                Ok(m2) if m2.ec == ind => { self.release_completion_buffers(&m2); }
                Ok(m2) => self.others.push_back(m2),
                Err(Error::Timeout) => {}
                Err(_) => break,
            }
        }
        false
    }

    /// Release all plausible CMM tag areas announced in a discarded `0xb10e` / `0xb115` completion so
    /// firmware SDRAM buffers never leak across cancelled/aborted rolls (`0x3205`).
    pub fn release_completion_buffers(&mut self, e: &Edb) {
        let Some(c) = crate::prescan::Completion::decode(e.ec, &e.payload) else { return; };
        for (name, area) in &c.areas {
            if !area.plausible() { continue; }
            let n = area.nblocks.max(1);
            let mut ok = true;
            for i in 0..n {
                if let Err(err) = self.pull_tagged(area.tag, area.size, n, i, 3_000) {
                    self.c.log.warn(format!(
                        "discarded {} area {name} pull_tagged failed (tag {:#010x}): {err:?}; sending best-effort DTM release",
                        ec::name(e.ec), area.tag
                    ));
                    let tx = self.c.next_dtm_tx();
                    let _ = self.c.link.send(ids::lch_index::DTM_CTRL, &dtm::release_req(tx, area.tag, n, n - 1));
                    let _ = self.c.link.recv_timeout(ids::lch_index::DTM_CTRL, 500);
                    ok = false;
                    break;
                }
            }
            if ok {
                self.c.log.note(format!(
                    "released discarded {} area {name} (tag {:#010x}, {n} block(s)) to free CMM buffer",
                    ec::name(e.ec), area.tag
                ));
            }
        }
    }

    /// Fetch the image belonging to a completion indication / scan reply.
    /// 0xb10e / 0xb115: tag + size from the [CODE] tag area (see `prescan.rs`), all blocks.
    /// Other replies: the MOCK-DEFINED `geom` offsets (size from the geometry) [ESTIMATE].
    pub fn fetch(&mut self, info: &Edb, cfg: &QuickScanConfig, timeout_ms: u32) -> Result<Block> {
        self.fetch_with_dims(info, cfg, Some(cfg.mask.prescan_dims()), timeout_ms)
    }

    /// Like [`Self::fetch`], with optional `(w, h)` hint for real-hardware interleaved u16 LE RGB prescan blocks.
    pub fn fetch_with_dims(&mut self, info: &Edb, cfg: &QuickScanConfig, raw_rgb16: Option<(usize, usize)>, timeout_ms: u32) -> Result<Block> {
        if let Some(c) = crate::prescan::Completion::decode(info.ec, &info.payload) {
            self.c.log.note(format!("prescan completion: {}", c.describe()));
            let Some(a) = c.image_area() else { return Err(Error::Refused(format!("no image block announced: {}", c.describe()))); };
            let n = a.nblocks.max(1);
            let mut bytes = vec![];
            for i in 0..n { bytes.extend(self.pull_tagged(a.tag, a.size, n, i, timeout_ms)?); }
            // 0.3.8: pull & release EVERY other plausible CMM tag area in 0xb10e/0xb115 (e.g. Area B
            // high-density dual-exposure prescan on dense/bright frames). Leaving Area B unreleased
            // leaked CMM SDRAM across rolls and triggered `0x3205` ("Center memory space is insufficient")
            // stalling the first fine scan of roll 2! [DATA]
            for (name, extra) in &c.areas {
                if extra.plausible() && extra.tag != a.tag {
                    let ne = extra.nblocks.max(1);
                    let mut extra_len = 0usize;
                    for i in 0..ne {
                        extra_len += self.pull_tagged(extra.tag, extra.size, ne, i, timeout_ms)?.len();
                    }
                    self.c.log.note(format!(
                        "prescan area {name} (auxiliary): pulled & released {extra_len} byte(s) (tag {:#010x}) to free CMM buffer",
                        extra.tag
                    ));
                }
            }
            let geom = cfg.geom_override.or(pgeom_from(&info.payload)).filter(|pi| bytes.len() >= pi.total_bytes());
            return Ok(Block { bytes, geom, tag: a.tag, raw_rgb16, finescan_ccd: None, finescan_mode: None, rectify_bytes: None, prescan_exp_rgb: c.prescan_exposure_rgb(), finescan_exp_rgb: None });
        }
        let g = geom_from(&info.payload);
        let tag = g.map(|x| x.1).unwrap_or(0);
        let size = g.map(|x| x.0.total_bytes() as u32).unwrap_or(0); // [ESTIMATE] block size = packed frame size
        let bytes = self.pull_block_sized(tag, size, timeout_ms)?;
        let geom = cfg.geom_override.or(g.map(|x| x.0)).filter(|pi| bytes.len() >= pi.total_bytes());
        Ok(Block { bytes, geom, tag, raw_rgb16: None, finescan_ccd: None, finescan_mode: None, rectify_bytes: None, prescan_exp_rgb: None, finescan_exp_rgb: None })
    }

    /// 0.2.17: fetch a fine-scan `0x7110 FINESCAN_EXECUTION_RES` reply [CODE ScanMain 0x433880 + Ez2DtmApp 0x401bd0].
    ///
    /// On real hardware (and real-wire mock), `0x7110` carries two 7-word CMM TagAreas:
    /// - **Area B (`+0x2c`, Image):** full-res 4-plane 3x10-bit packed fine-scan image (`nblocks = 1/2/4/8`).
    /// - **Area A (`+0x10`, Rectify):** low-res `(ccd_w/8)x(ccd_h/4)` u16le RGB LUT image (`nblocks = 1`).
    /// Both CMM areas are pulled and released via DTM (`flag = 2`) in the exact order ScanMain uses (Image first,
    /// then Rectify) so firmware CMM buffers never leak across frames. Falls back to legacy mock `geom_from` when
    /// Area B is absent.
    pub fn fetch_finescan(&mut self, info: &Edb, cfg: &QuickScanConfig, ccd_dims: Option<(usize, usize)>, timeout_ms: u32) -> Result<Block> {
        if let Some(fs) = crate::prescan::FineScanReply::decode(&info.payload) {
            if fs.has_tag_areas() {
                self.c.log.note(format!("finescan reply: {}", fs.describe()));
                // 1. Pull Area B (Image), all nblocks (1/2/4/8 shots)
                let n = fs.image.nblocks.max(1);
                let mut bytes = Vec::with_capacity((fs.image.size as usize).saturating_mul(n as usize));
                for i in 0..n {
                    bytes.extend(self.pull_tagged(fs.image.tag, fs.image.size, n, i, timeout_ms)?);
                }
                // 2. Pull & release Area A (Rectify) so firmware CMM buffer is freed [CODE ScanMain 0x4343ff]
                let mut rectify_bytes = None;
                if fs.rectify.plausible() {
                    let nr = fs.rectify.nblocks.max(1);
                    let mut rbuf = Vec::with_capacity((fs.rectify.size as usize).saturating_mul(nr as usize));
                    for i in 0..nr {
                        rbuf.extend(self.pull_tagged(fs.rectify.tag, fs.rectify.size, nr, i, timeout_ms)?);
                    }
                    self.c.log.note(format!("finescan area A (Rectify): pulled & released {} byte(s) (tag {:#010x})", rbuf.len(), fs.rectify.tag));
                    rectify_bytes = Some(rbuf);
                }
                let geom = cfg.geom_override.filter(|pi| bytes.len() >= pi.total_bytes());
                let finescan_ccd = if geom.is_some() {
                    None
                } else {
                    ccd_dims.filter(|&(w, h)| {
                        let pi = PackInfo { xsize: w, ysize: h, dummy: 0, planes: 4 };
                        bytes.len() >= pi.total_bytes()
                    })
                };
                return Ok(Block {
                    bytes,
                    geom,
                    tag: fs.image.tag,
                    raw_rgb16: None,
                    finescan_ccd,
                    finescan_mode: Some(cfg.effective_resolution() as u32),
                    rectify_bytes,
                    prescan_exp_rgb: None,
                    finescan_exp_rgb: fs.image.exposure_offset_rgb(),
                });
            }
        }
        self.fetch_with_dims(info, cfg, None, timeout_ms)
    }
}

/// Output file stem: `<roll>_<YYYYMMDD>_F<NN>`; never overwrites (adds `_2`, `_3`...).
pub fn output_stem(dir: &std::path::Path, roll: &str, date: &str, frame: u32, ext: &str) -> PathBuf {
    let clean: String = roll.chars().map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '_' }).collect();
    let clean = if clean.is_empty() { "roll".to_string() } else { clean };
    let base = format!("{clean}_{date}_F{frame:02}");
    let mut n = 1;
    loop {
        let stem = if n == 1 { base.clone() } else { format!("{base}_{n}") };
        if !dir.join(format!("{stem}.{ext}")).exists() && !dir.join(format!("{stem}.json")).exists() && !dir.join(format!("{stem}_raw.tif")).exists() { return dir.join(stem); }
        n += 1;
    }
}

/// Phase 1: power on, initialize, then prescan the whole roll **forward** (frame 1..N).
/// Emits `Prescan` per frame. Marks `prescan_done` when finished.
pub fn prescan_roll<T: Transport>(s: &mut Scanner<T>, cfg: &QuickScanConfig, sh: &Shared, emit: &mut dyn FnMut(Event)) -> Result<()> {
    emit(Event::Step(format!("Quick scan: {} / {} / {} -> {}", cfg.carrier.label(), cfg.film.label(), cfg.format.label(), cfg.out_dir.display())));
    emit(Event::Step("Power on (PWRON)".into()));
    s.power_on()?;
    if cfg.carrier_init {
        emit(Event::Step("Powering the film carrier (0x3493 / 0x3440, as the Fujifilm software does)".into()));
        let (cs, _) = s.carrier_power_on(cfg)?;
        if let Some(c) = cs { emit(Event::Step(format!("Carrier: {}", c.describe()))); }
    }
    emit(Event::Step("Initialize (INITIALIZE)".into()));
    s.initialize(Some(cfg))?;
    emit(Event::Step(format!("Waiting for the scanner to report carrier / film (up to {} s)", (cfg.settle_ms + cfg.film_wait_ms) / 1000)));
    let rd = s.prescan_preflight(cfg)?;
    match rd.film { Some(e) => emit(Event::Step(format!("Film detected ({})", ec::name(e)))),
                    None if rd.carrier.map_or(false, |c| c.ready()) => emit(Event::Step(format!("Carrier {} (no film indication yet)", rd.carrier_text()))),
                    None => emit(Event::Warn("No film or carrier report; prescanning anyway because prescan_force is set".into())) }
    // 0.2.13: report the scanner's calibration ("white adjustment") request level, if it reported one
    if let Some(c) = rd.calibration {
        if c.requested() { s.calib_requested = true; emit(Event::Warn(format!("The scanner reports that a calibration (white adjustment) is needed: {}. It is not run automatically; run it with the film out and --allow-hw.", c.describe()))); }
        else { emit(Event::Step(c.describe())); }
        s.calib_level = Some(c.level()); s.calib_last = Some(c);
    }
    // 0.2.16: verified Fujifilm S2 intake sequence (WRT_MODE -> RTSCAN -> FRAME_EXECUTION + GET_RTSCAN ->
    // FRAME_DECISION -> RTSCAN_COMPLETION) before PRESCAN_EXECUTION [DATA vmware.log Cycles 8-10].
    s.intake_prepare_film(cfg, emit)?;
    if cfg.exp_intake_first_prescan { s.exp_intake_eject_mode()?; }
    let found = whole_roll_pass(s, cfg, sh, emit)?;
    let (m, cv) = &**sh;
    m.lock().unwrap().prescan_done = true;
    cv.notify_all();
    emit(Event::PrescanDone { frames: found });
    Ok(())
}

/// 0.2.13: one prescan request for the whole roll (see [`Scanner::prescan_whole_roll`]); emits `Prescan`
/// for frames 1..N in the order the scanner reports them and sizes the pipeline to the N frames found.
fn whole_roll_pass<T: Transport>(s: &mut Scanner<T>, cfg: &QuickScanConfig, sh: &Shared, emit: &mut dyn FnMut(Event)) -> Result<u32> {
    let fast = cfg.prescan_kind == PrescanKind::AllFast || cfg.exp_intake_first_prescan;
    if cfg.mask.is_xpan() {
        return whole_roll_pass_xpan(s, cfg, fast, sh, emit);
    }
    if cfg.exp_intake_first_prescan {
        s.c.log.note("EXPERIMENT --exp-intake 3112: whole-roll intake with FIRST_PRESCAN_EXECUTION 0x3112 (+4 = 1) instead of 0x310c, as ScanMain's PI search does [CODE ScanMain FUN_00414860]");
        emit(Event::Step("Experiment: intake prescan with FIRST_PRESCAN_EXECUTION 0x3112".into()));
    } else if fast {
        emit(Event::Warn("Prescan kind 'fast' (0x3112): the firmware's fast-prescan state does not handle FINESCAN 0x3110, so the fine scans may be refused. Use the default or 'normal' prescan.".into()));
    }
    emit(Event::Step(format!("Whole-roll prescan: one {} request; the scanner advances the film frame by frame until the end of the film",
        if fast { "FIRST_PRESCAN 0x3112" } else { "PRESCAN 0x310c" })));
    let mut decoded_prescans: Vec<Frame10> = Vec::new();
    let mut warned_uncalibrated_prescan = false;
    let log_ref = s.c.log.clone();
    let found = s.prescan_whole_roll_streaming(cfg, fast, sh, emit, |frame, ind, pre, emit_inner| {
        let raw_fns = crate::prescan::Completion::decode(ind.ec, &ind.payload).and_then(|c| c.dx_code);
        let fns_label = raw_fns
            .and_then(|r| crate::dx::decode_fns(r, cfg.mask == crate::payload::ScanMask::Half135))
            .map(|f| f.label);
        let fns_raw = raw_fns.filter(|&r| r != 0);
        let (sig, center_offset, auto_shift) = match pre.decode_frame() {
            Some(mut img) => {
                // Run frame centering and uncalibrated floor check on raw prescan BEFORE applying 0xB10E dwCoeff.
                let center_off = if cfg.auto_center_frame {
                    img.detect_frame_center_offset_for_film(cfg.mask, cfg.film == FilmType::ColorPos)
                } else {
                    (0, 0)
                };
                if !warned_uncalibrated_prescan {
                    let raw_sig = crate::expcorr::compute_fine_exposure(&img);
                    if raw_sig.p_min[0] <= 12 && raw_sig.p_min[1] <= 12 && raw_sig.p_min[2] <= 12
                        && raw_sig.p_ave[0] < 65 && raw_sig.p_ave[1] < 65 && raw_sig.p_ave[2] < 65
                    {
                        warned_uncalibrated_prescan = true;
                        emit_inner(Event::Warn(
                            "Prescan is clipped at hardware floor (10) — run White Calibration (0x311a) with empty carrier to restore full prescan dynamic range and auto Lightexp.".into()
                        ));
                    }
                }
                if let Some(exp_rgb) = pre.prescan_exp_rgb {
                    crate::expcorr::apply_prescan_exposure_offset(&mut img, exp_rgb);
                }
                let sig = crate::expcorr::compute_fine_exposure(&img);
                let (_, auto_shift_001mm) = cfg.split_vertical_centering(center_off);
                let fns_note = fns_label
                    .as_deref()
                    .map(|l| format!(", fns=#{l}"))
                    .unwrap_or_default();
                let exp_note = pre.prescan_exp_rgb
                    .map(|e| format!(", dwCoeff={e:?}"))
                    .unwrap_or_default();
                log_ref.note(format!(
                    "Frame {frame} FineKoryo: Lightexp R={} G={} B={} (p008={:?}, ave={:?}, center_off_ccd={:?}, auto_shift={:+.2}mm{exp_note}{fns_note})",
                    sig.lightexp.r, sig.lightexp.g, sig.lightexp.b, sig.p_min, sig.p_ave, center_off,
                    auto_shift_001mm as f32 * 0.01
                ));
                decoded_prescans.push(img.clone());
                emit_inner(Event::Prescan { frame, img, fns_raw, fns_label: fns_label.clone() });
                (Some(sig), center_off, auto_shift_001mm)
            }
            None => {
                emit_inner(Event::Warn(format!("Frame {frame}: prescan geometry UNKNOWN ({} bytes); no thumbnail", pre.bytes.len())));
                (None, (0, 0), 0)
            }
        };
        let (m, _) = &**sh;
        let mut g = m.lock().unwrap();
        let idx = frame as usize;
        while g.frames.len() < idx {
            g.frames.push(FrameSlot {
                state: FrameState::Pending,
                adjust: Adjust::default(),
                frontier: None,
                outputs: vec![],
                error: None,
                prescan_sig: None,
                frame_shift: 0,
                center_offset_ccd: (0, 0),
                xpan_geom: None,
                fns_raw: None,
                fns_label: None,
            });
        }
        let slot = &mut g.frames[idx - 1];
        slot.state = FrameState::Prescanned;
        slot.prescan_sig = sig;
        slot.center_offset_ccd = center_offset;
        slot.frame_shift = auto_shift;
        slot.fns_raw = fns_raw;
        slot.fns_label = fns_label;
    })?;
    {
        let (m, _) = &**sh;
        let mut g = m.lock().unwrap();
        // Drop any pre-allocated slots beyond the actual number of frames found so reverse fine scans start at `found`.
        if (found as usize) < g.frames.len() {
            g.frames.truncate(found as usize);
        }
    }
    // 0.3.3: Estimate roll-level clear film-base density & channel gamma balance (`CalculateBaseDensity`)
    if cfg.film == FilmType::ColorNeg && !decoded_prescans.is_empty() {
        let refs: Vec<&Frame10> = decoded_prescans.iter().collect();
        if let Some(rb) = crate::render::RollBaseDensity::estimate_from_prescans_with_tables(&refs, true, crate::render::DEFAULT_NEGA_COLOR_BOOST, cfg.unit_nega_input, cfg.frontier_tables.as_deref()) {
            s.c.log.note(format!(
                "Roll BaseDensity (CalculateBaseDensity, {} frame(s)): base_dippa=[{:.1}, {:.1}, {:.1}] slope_ratio=[{:.3}, {:.3}, {:.3}]",
                refs.len(), rb.base_dippa[0], rb.base_dippa[1], rb.base_dippa[2],
                rb.slope_ratio[0], rb.slope_ratio[1], rb.slope_ratio[2]
            ));
            sh.0.lock().unwrap().roll_base = Some(rb);
        }
    }
    if found == 0 { emit(Event::Warn("No prescan frame was received".into())); }
    else if found != cfg.frames { emit(Event::Step(format!("{found} frame(s) found on the roll (the configured frame count was {})", cfg.frames))); }
    if s.calib_requested {
        emit(Event::Warn("The scanner asked for a calibration (white adjustment) during this roll. Take the film out after the roll before any calibration; it is only run with --allow-hw.".into()));
    }
    Ok(found)
}

/// XPan (`65 × 24 mm`) whole-roll optical-border intake prescan + exact `FrmPos` anchoring +
/// minimal `0x310f` half-reuse stitch.
///
/// 1. Acquires all `0x310c` slots with optical border detection (`FrmDtc135 = 0`), capturing exact
///    per-slot carrier metadata (`FrmPos` at `+0x184`, `Pas` at `+0x168`, `DX` at `+0x164`,
///    `DensInfo` at `+0x16c`).
/// 2. If carrier optical lock onto the `66.50 mm` XPan pitch is detected, performs ONE `+30.00 mm`
///    `0x310f` phase probe to resolve whether `CYA25` locked on Half A, Half B, or Center.
/// 3. Detects exposed XPan frames (rejecting fogged leaders & blank slots), reuses any `0x310c`
///    slot (and cached phase probe) within `±1.80 mm` of a target half, calls `0x310f` only for
///    missing halves, stitches with tightened lateral search (`±5 px`), and emits [`Event::Prescan`].
fn whole_roll_pass_xpan<T: Transport>(
    s: &mut Scanner<T>,
    cfg: &QuickScanConfig,
    fast: bool,
    sh: &Shared,
    emit: &mut dyn FnMut(Event),
) -> Result<u32> {
    let fallback_pitch_001mm = if (3600..=4000).contains(&s.active_afc_feed_full) {
        s.active_afc_feed_full as i32
    } else {
        3810
    };
    let prescan_y_px_per_mm =
        crate::payload::finescan::PRESCAN_Y_PX_PER_MM_AT_UNIT_MAG * cfg.effective_opt_mag();
    emit(Event::Step(format!(
        "XPan intake prescan: optical border detection ({})",
        if fast { "FIRST_PRESCAN 0x3112" } else { "PRESCAN 0x310c" }
    )));

    let mut slots: Vec<crate::stitch::PrescanSlotInfo> = Vec::new();
    let mut slot_exp_rgb: Vec<Option<[i32; 3]>> = Vec::new();
    let n_slots = s.prescan_whole_roll_streaming(cfg, fast, sh, emit, |slot_idx, ind, pre, emit_inner| {
        let comp = crate::prescan::Completion::decode(ind.ec, &ind.payload);
        let (frm_pos_pulses, pass_count, dx_code, dens_info, mode_170) = comp
            .as_ref()
            .map(|c| {
                (
                    c.frm_pos,
                    c.pass_count.unwrap_or(0),
                    c.dx_code.unwrap_or(0),
                    c.dens_info.unwrap_or(0),
                    c.mode_170,
                )
            })
            .unwrap_or((None, 0, 0, 0, 1));
        if let Some(img) = pre.decode_frame() {
            emit_inner(Event::Step(format!(
                "XPan slot {slot_idx} captured ({}×{}, pos={}, pas={pass_count}, dx={dx_code:#06x}, dens={dens_info})",
                img.w,
                img.h,
                frm_pos_pulses.map(|p| p.to_string()).unwrap_or_else(|| "?".into()),
            )));
            slot_exp_rgb.push(pre.prescan_exp_rgb);
            slots.push(crate::stitch::PrescanSlotInfo {
                slot_index: slot_idx,
                frm_pos_pulses,
                pos_001mm: 0,
                pass_count,
                dx_code,
                dens_info,
                mode_170,
                image: img,
            });
        } else {
            emit_inner(Event::Warn(format!(
                "XPan slot {slot_idx}: prescan geometry UNKNOWN ({} bytes)",
                pre.bytes.len()
            )));
        }
    })?;

    if sh.0.lock().unwrap().cancel {
        return Ok(0);
    }
    if slots.is_empty() {
        emit(Event::Warn("XPan intake prescan returned no usable slots".into()));
        return Ok(0);
    }

    crate::stitch::compute_slot_positions_001mm(&mut slots, fallback_pitch_001mm);
    let anchors_001mm: Vec<i32> = slots.iter().map(|sl| sl.pos_001mm).collect();
    sh.0.lock().unwrap().xpan_slot_positions_001mm = anchors_001mm.clone();

    let is_pos = cfg.film == FilmType::ColorPos;
    let mut cached_probe: Option<(u32, i32, Frame10, Option<[i32; 3]>)> = None;
    let phase_probe_info = crate::stitch::find_xpan_optical_phase_probe(&slots, is_pos, prescan_y_px_per_mm);
    let phase_probe_img = if let Some(ref probe) = phase_probe_info {
        emit(Event::Step(format!(
            "XPan optical lock detected (period {:.2} mm): running 1 phase probe at slot {} {:+.2} mm",
            probe.lock_period_mm,
            probe.probe_slot,
            probe.probe_shift_001mm as f64 / 100.0,
        )));
        match s.represcan_frame(cfg, probe.probe_slot, probe.probe_shift_001mm) {
            Ok(blk) => match blk.decode_frame() {
                Some(img) => {
                    cached_probe = Some((probe.probe_slot, probe.probe_shift_001mm, img.clone(), blk.prescan_exp_rgb));
                    Some(img)
                }
                None => {
                    emit(Event::Warn("XPan phase probe decode failed; using rebate fallback".into()));
                    None
                }
            },
            Err(e) => {
                emit(Event::Warn(format!("XPan phase probe failed ({e:?}); using rebate fallback")));
                None
            }
        }
    } else {
        None
    };

    let probe_arg = match (phase_probe_info.as_ref(), phase_probe_img.as_ref()) {
        (Some(info), Some(img)) => Some((info, img)),
        _ => None,
    };
    let detected = crate::stitch::detect_xpan_frames_from_slots(
        &slots,
        probe_arg,
        is_pos,
        prescan_y_px_per_mm,
    );
    let reused_halves: usize = detected
        .iter()
        .map(|d| usize::from(d.geom.reused_a) + usize::from(d.geom.reused_b))
        .sum();
    s.c.log.note(format!(
        "XPan framing summary: {n_slots} carrier slot(s) ({} with FrmPos) -> {} exposed XPan frame(s), {} reused half/halves, probe={}",
        slots.iter().filter(|sl| sl.frm_pos_pulses.is_some()).count(),
        detected.len(),
        reused_halves,
        if cached_probe.is_some() { "yes" } else { "no" },
    ));
    emit(Event::Step(format!(
        "XPan framing: {n_slots} slot(s) -> {} XPan frame(s) (reusing {reused_halves} intake half/halves)",
        detected.len()
    )));

    let ccd_rect = cfg.effective_ccd_rect_for_frame((0, 0));
    let mut decoded_prescans: Vec<Frame10> = Vec::new();
    let mut warned_uncalibrated_prescan = false;
    let mut count = 0u32;

    for det in detected {
        if sh.0.lock().unwrap().cancel {
            break;
        }
        let mut geom = det.geom;
        let slot_a_idx = geom.slot_a.saturating_sub(1) as usize;
        let slot_b_idx = geom.slot_b.saturating_sub(1) as usize;

        let anc_a = anchors_001mm.get(slot_a_idx).copied().unwrap_or(0);
        let anc_b = anchors_001mm.get(slot_b_idx).copied().unwrap_or(0);
        let (raw_a, exp_a, actual_a) = if geom.reused_a {
            (
                slots.get(slot_a_idx).map(|sl| sl.image.clone()),
                slot_exp_rgb.get(slot_a_idx).copied().flatten(),
                anc_a,
            )
        } else if let Some((ps, psh, ref pimg, pexp)) = cached_probe {
            if ps == geom.slot_a && (psh - geom.shift_a_001mm).abs() <= 100 {
                (Some(pimg.clone()), pexp, anchors_001mm.get(ps.saturating_sub(1) as usize).copied().unwrap_or(0) + psh)
            } else {
                (None, None, anc_a + geom.shift_a_001mm)
            }
        } else {
            (None, None, anc_a + geom.shift_a_001mm)
        };
        let (raw_a, exp_a, actual_a) = match raw_a {
            Some(img) => (Some(img), exp_a, actual_a),
            None => {
                emit(Event::Step(format!(
                    "XPan frame {}: prescanning Half A (slot {}, {:+.2} mm)",
                    det.index,
                    geom.slot_a,
                    geom.shift_a_001mm as f64 / 100.0,
                )));
                match s.represcan_frame(cfg, geom.slot_a, geom.shift_a_001mm) {
                    Ok(blk) => (blk.decode_frame(), blk.prescan_exp_rgb, anc_a + geom.shift_a_001mm),
                    Err(e) => {
                        emit(Event::Warn(format!(
                            "XPan frame {} Half A re-prescan failed ({e:?}); falling back to slot {}",
                            det.index, geom.slot_a
                        )));
                        (
                            slots.get(slot_a_idx).map(|sl| sl.image.clone()),
                            slot_exp_rgb.get(slot_a_idx).copied().flatten(),
                            anc_a,
                        )
                    }
                }
            }
        };

        let (raw_b, exp_b, actual_b) = if geom.reused_b {
            (
                slots.get(slot_b_idx).map(|sl| sl.image.clone()),
                slot_exp_rgb.get(slot_b_idx).copied().flatten(),
                anc_b,
            )
        } else if let Some((ps, psh, ref pimg, pexp)) = cached_probe {
            if ps == geom.slot_b && (psh - geom.shift_b_001mm).abs() <= 100 {
                (Some(pimg.clone()), pexp, anchors_001mm.get(ps.saturating_sub(1) as usize).copied().unwrap_or(0) + psh)
            } else {
                (None, None, anc_b + geom.shift_b_001mm)
            }
        } else {
            (None, None, anc_b + geom.shift_b_001mm)
        };
        let (raw_b, exp_b, actual_b) = match raw_b {
            Some(img) => (Some(img), exp_b, actual_b),
            None => {
                emit(Event::Step(format!(
                    "XPan frame {}: prescanning Half B (slot {}, {:+.2} mm)",
                    det.index,
                    geom.slot_b,
                    geom.shift_b_001mm as f64 / 100.0,
                )));
                match s.represcan_frame(cfg, geom.slot_b, geom.shift_b_001mm) {
                    Ok(blk) => (blk.decode_frame(), blk.prescan_exp_rgb, anc_b + geom.shift_b_001mm),
                    Err(e) => {
                        emit(Event::Warn(format!(
                            "XPan frame {} Half B re-prescan failed ({e:?}); falling back to slot {}",
                            det.index, geom.slot_b
                        )));
                        (
                            slots.get(slot_b_idx).map(|sl| sl.image.clone()),
                            slot_exp_rgb.get(slot_b_idx).copied().flatten(),
                            anc_b,
                        )
                    }
                }
            }
        };

        let (Some(mut ra), Some(mut rb)) = (raw_a, raw_b) else {
            emit(Event::Warn(format!(
                "XPan frame {}: unable to decode paired halves; skipping",
                det.index
            )));
            continue;
        };

        if !warned_uncalibrated_prescan {
            let raw_sig = crate::expcorr::compute_fine_exposure(&ra);
            if raw_sig.p_min[0] <= 12 && raw_sig.p_min[1] <= 12 && raw_sig.p_min[2] <= 12
                && raw_sig.p_ave[0] < 65 && raw_sig.p_ave[1] < 65 && raw_sig.p_ave[2] < 65
            {
                warned_uncalibrated_prescan = true;
                emit(Event::Warn(
                    "Prescan is clipped at hardware floor (10) — run White Calibration (0x311a) with empty carrier to restore full prescan dynamic range and auto Lightexp.".into()
                ));
            }
        }
        if let Some(e) = exp_a {
            crate::expcorr::apply_prescan_exposure_offset(&mut ra, e);
        }
        if let Some(e) = exp_b {
            crate::expcorr::apply_prescan_exposure_offset(&mut rb, e);
        }

        geom.prescan_step_001mm = (actual_b - actual_a).max(1000);
        let half_a = ra.crop_xpan_prescan_half(ccd_rect);
        let half_b = rb.crop_xpan_prescan_half(ccd_rect);
        let step_mm = geom.prescan_step_001mm as f64 / 100.0;
        let expected_ov = (half_a.h as f64 - step_mm * prescan_y_px_per_mm)
            .clamp(4.0, (half_a.h.min(half_b.h).saturating_sub(2)).max(4) as f64);
        let search_dy = (1.25 * prescan_y_px_per_mm).round().clamp(6.0, 18.0) as i32;
        let stitched = crate::stitch::stitch_xpan_pair(&half_a, &half_b, expected_ov, 0.0, 3, search_dy);

        geom.prescan_dx_px = stitched.dx_px.round() as i32;
        geom.prescan_overlap_y_px = stitched.overlap_y_px.round() as i32;
        geom.prescan_dims = (half_a.w, half_a.h);

        // Re-center stitched prescan around exact `geom.center_pos_001mm` and trim to 65:24 so
        // prescan framing, exposure, and fine scan match 1:1 even when reusing an offset intake half.
        let dy_step = half_a.h as f64 - stitched.overlap_y_px;
        let yc_a = (half_a.h as f64 - 1.0) * 0.5
            + ((geom.center_pos_001mm - actual_a) as f64 / 100.0) * prescan_y_px_per_mm;
        let yc_b = dy_step
            + (half_b.h as f64 - 1.0) * 0.5
            + ((geom.center_pos_001mm - actual_b) as f64 / 100.0) * prescan_y_px_per_mm;
        let yc = 0.5 * (yc_a + yc_b);
        let img = if cfg.mag_rate_pct >= 99 {
            let target_h = (stitched.frame.w as f64 * 65.0 / 24.0).round() as usize;
            crate::stitch::crop_xpan_centered_y(&stitched.frame, yc, target_h)
        } else {
            stitched.frame
        };
        let sig = crate::expcorr::compute_fine_exposure(&img);
        s.c.log.note(format!(
            "XPan frame {} stitched prescan ({}×{}, reused=[{},{}], step={:.2}mm, dx={:+.2}, ov_y={:.2}, zncc={:.3}, bias={:?}, fallback={}) FineKoryo: Lightexp R={} G={} B={}",
            det.index, img.w, img.h, geom.reused_a, geom.reused_b, step_mm, stitched.dx_px,
            stitched.overlap_y_px, stitched.zncc, stitched.bias_rgb, stitched.used_fallback,
            sig.lightexp.r, sig.lightexp.g, sig.lightexp.b
        ));

        decoded_prescans.push(img.clone());
        let (fns_raw, fns_label) = {
            let ca = slots.get(slot_a_idx).map(|sl| sl.dx_code).unwrap_or(0);
            let cb = slots.get(slot_b_idx).map(|sl| sl.dx_code).unwrap_or(0);
            let la = if ca != 0 { crate::dx::decode_fns(ca, false).map(|f| f.label) } else { None };
            let lb = if cb != 0 { crate::dx::decode_fns(cb, false).map(|f| f.label) } else { None };
            let lbl = match (la, lb) {
                (Some(a), Some(b)) if a != b => Some(format!("{a}-{b}")),
                (Some(a), _) => Some(a),
                (None, Some(b)) => Some(b),
                (None, None) => None,
            };
            let raw = if ca != 0 { Some(ca) } else if cb != 0 { Some(cb) } else { None };
            (raw, lbl)
        };
        {
            let (m, _) = &**sh;
            let mut g = m.lock().unwrap();
            let idx = det.index as usize;
            while g.frames.len() < idx {
                g.frames.push(FrameSlot {
                    state: FrameState::Pending,
                    adjust: Adjust::default(),
                    frontier: None,
                    outputs: vec![],
                    error: None,
                    prescan_sig: None,
                    frame_shift: 0,
                    center_offset_ccd: (0, 0),
                    xpan_geom: None,
                    fns_raw: None,
                    fns_label: None,
                });
            }
            let slot = &mut g.frames[idx - 1];
            slot.state = FrameState::Prescanned;
            slot.prescan_sig = Some(sig);
            slot.center_offset_ccd = (0, 0);
            slot.frame_shift = 0;
            slot.xpan_geom = Some(geom);
            slot.fns_raw = fns_raw;
            slot.fns_label = fns_label.clone();
        }
        emit(Event::Prescan { frame: det.index, img, fns_raw, fns_label });
        count = det.index;
    }

    {
        let (m, _) = &**sh;
        let mut g = m.lock().unwrap();
        if (count as usize) < g.frames.len() {
            g.frames.truncate(count as usize);
        }
    }

    if cfg.film == FilmType::ColorNeg && !decoded_prescans.is_empty() {
        let refs: Vec<&Frame10> = decoded_prescans.iter().collect();
        if let Some(rb) = crate::render::RollBaseDensity::estimate_from_prescans_with_tables(&refs, true, crate::render::DEFAULT_NEGA_COLOR_BOOST, cfg.unit_nega_input, cfg.frontier_tables.as_deref()) {
            s.c.log.note(format!(
                "Roll BaseDensity (XPan, {} frame(s)): base_dippa=[{:.1}, {:.1}, {:.1}] slope_ratio=[{:.3}, {:.3}, {:.3}]",
                refs.len(), rb.base_dippa[0], rb.base_dippa[1], rb.base_dippa[2],
                rb.slope_ratio[0], rb.slope_ratio[1], rb.slope_ratio[2]
            ));
            sh.0.lock().unwrap().roll_base = Some(rb);
        }
    }
    if s.calib_requested {
        emit(Event::Warn("The scanner asked for a calibration (white adjustment) during this roll. Take the film out after the roll before any calibration; it is only run with --allow-hw.".into()));
    }
    Ok(count)
}

/// The prescan part of [`prescan_roll`] for a scanner that `controller::ScannerController::prepare`
/// already powered on, carrier-initialised and initialised: readiness gate, then frames 1..N forward.
pub fn prescan_roll_after_init<T: Transport>(s: &mut Scanner<T>, cfg: &QuickScanConfig, sh: &Shared, emit: &mut dyn FnMut(Event)) -> Result<()> {
    prescan_roll_after_init_with_align(s, cfg, sh, None, emit)
}

/// Like [`prescan_roll_after_init`], with optional interactive manual first-frame positioning channel (`0xb440` + live `RTSCAN`).
pub fn prescan_roll_after_init_with_align<T: Transport>(
    s: &mut Scanner<T>,
    cfg: &QuickScanConfig,
    sh: &Shared,
    align: Option<&FrameAlignShared>,
    emit: &mut dyn FnMut(Event),
) -> Result<()> {
    emit(Event::Step(format!("Quick scan: {} / {} / {} -> {}", cfg.carrier.label(), cfg.film.label(), cfg.format.label(), cfg.out_dir.display())));
    emit(Event::Step(format!("Waiting for the scanner to report carrier / film (up to {} s)", (cfg.settle_ms + cfg.film_wait_ms) / 1000)));
    let rd = s.prescan_preflight(cfg)?;
    match rd.film { Some(e) => emit(Event::Step(format!("Film detected ({})", ec::name(e)))),
                    None if rd.carrier.map_or(false, |c| c.ready()) => emit(Event::Step(format!("Carrier {} (no film indication yet)", rd.carrier_text()))),
                    None => emit(Event::Warn("No film or carrier report; prescanning anyway because prescan_force is set".into())) }
    // 0.2.13: report the scanner's calibration ("white adjustment") request level, if it reported one
    if let Some(c) = rd.calibration {
        if c.requested() { s.calib_requested = true; emit(Event::Warn(format!("The scanner reports that a calibration (white adjustment) is needed: {}. It is not run automatically; run it with the film out and --allow-hw.", c.describe()))); }
        else { emit(Event::Step(c.describe())); }
        s.calib_level = Some(c.level()); s.calib_last = Some(c);
    }
    // 0.2.16 / 0.3.3: verified Fujifilm S2 intake sequence + interactive manual first-frame positioning
    s.intake_prepare_film_with_align(cfg, align, emit)?;
    if cfg.exp_intake_first_prescan { s.exp_intake_eject_mode()?; }
    let found = whole_roll_pass(s, cfg, sh, emit)?;
    let (m, cv) = &**sh;
    m.lock().unwrap().prescan_done = true;
    cv.notify_all();
    emit(Event::PrescanDone { frames: found });
    Ok(())
}

#[cfg(feature = "export")]
enum ExportJobPayload {
    Regular {
        blk: Block,
    },
    XPan {
        blk_a: Block,
        blk_b: Block,
        sa: u32,
        sha: i32,
        sb: u32,
        shb: i32,
        anchors: Vec<i32>,
        geom: crate::stitch::XPanFrameGeom,
    },
}

#[cfg(feature = "export")]
struct ExportJob {
    frame: u32,
    stem: PathBuf,
    cfg: QuickScanConfig,
    adjust: Adjust,
    prescan_sig: Option<crate::expcorr::PrescanSignature>,
    lightexp: crate::expcorr::FineExposure,
    eff_ir: packed::IrScratchStrength,
    eff_res: Resolution,
    roll_base: Option<crate::render::RollBaseDensity>,
    fns_label: Option<String>,
    roll_dx: Option<crate::dx::DxFilm135>,
    payload: ExportJobPayload,
}

#[cfg(feature = "export")]
enum ExportResult {
    Exported {
        paths: Vec<PathBuf>,
        preview: Option<crate::export::FinePreview>,
    },
    Cached {
        full_w: usize,
        full_h: usize,
        proxy: Frame10,
        cache_path: PathBuf,
        pack_info: PackInfo,
        had_ir: bool,
        raw_cache_paths: Vec<(String, PathBuf)>,
    },
}

#[cfg(feature = "export")]
struct ExportOutcome {
    frame: u32,
    res: Result<ExportResult>,
    warn: Option<String>,
}

#[cfg(feature = "export")]
fn run_export_job(
    job: ExportJob,
    log: &crate::capture::CaptureLog,
    xpan_stitch_history: &mut Vec<(f64, f64)>,
) -> ExportOutcome {
    use crate::export;
    let t0 = std::time::Instant::now();
    let ExportJob {
        frame,
        stem,
        cfg,
        adjust,
        prescan_sig,
        lightexp,
        eff_ir,
        eff_res,
        roll_base,
        fns_label,
        roll_dx,
        payload,
    } = job;
    let mut warn: Option<String> = None;

    let res = (|| -> Result<ExportResult> {
        match payload {
            ExportJobPayload::XPan { blk_a, blk_b, sa, sha, sb, shb, anchors, geom } => {
                let (Some((f_b, ir_b, align_b)), Some((f_a, ir_a, align_a))) = (
                    blk_b.decode_frame_full(eff_ir),
                    blk_a.decode_frame_full(eff_ir),
                ) else {
                    let p = if cfg.deferred_export {
                        let cdir = cfg.cache_dir.clone().unwrap_or_else(|| stem.parent().unwrap_or_else(|| std::path::Path::new(".")).to_path_buf());
                        cdir.join(format!("frame_{frame:03}.bin"))
                    } else {
                        stem.with_extension("bin")
                    };
                    std::fs::write(&p, &blk_a.bytes).map_err(|e| Error::Io(e.to_string()))?;
                    warn = Some(format!(
                        "XPan frame {frame}: image geometry UNKNOWN (Half A {} B, Half B {} B)",
                        blk_a.bytes.len(), blk_b.bytes.len()
                    ));
                    return Ok(ExportResult::Exported { paths: vec![p], preview: None });
                };
                if align_a.aligned_shots > 0 || align_b.aligned_shots > 0 {
                    log.note(format!(
                        "XPan frame {frame} shot alignment: A={} (max {:.2}px) B={} (max {:.2}px)",
                        align_a.aligned_shots, align_a.max_shift_px,
                        align_b.aligned_shots, align_b.max_shift_px
                    ));
                }
                if eff_ir != packed::IrScratchStrength::Off {
                    log.note(format!(
                        "XPan frame {frame} IR ({}): A {} px ({:.3}%), B {} px ({:.3}%)",
                        eff_ir.label(),
                        ir_a.detected_pixels, ir_a.fraction_pct,
                        ir_b.detected_pixels, ir_b.fraction_pct
                    ));
                }

                let prescan_y_px_per_mm =
                    crate::payload::finescan::PRESCAN_Y_PX_PER_MM_AT_UNIT_MAG * cfg.effective_opt_mag();
                let res_scale = if matches!(eff_res, Resolution::Mode0 | Resolution::Mode1) {
                    1.0
                } else {
                    2.0
                };
                let fine_y_px_per_mm = 8.0 * res_scale * prescan_y_px_per_mm;
                let fine_x_px_per_mm = crate::payload::finescan::CCD_X_PX_PER_MM_AT_UNIT_MAG
                    * cfg.effective_opt_mag()
                    * res_scale;
                // Compute fine-scan overlap prior strictly from exact physical step & opt_mag
                // (never amplifying low-res prescan overlap/dx errors by 8x/16x).
                let actual_step_001mm = if !anchors.is_empty() {
                    let pa = anchors.get(sa.saturating_sub(1) as usize).copied().unwrap_or(0) + sha;
                    let pb = anchors.get(sb.saturating_sub(1) as usize).copied().unwrap_or(0) + shb;
                    pb - pa
                } else {
                    ((sb as i32 - 1) * geom.survey_pitch_001mm + shb)
                        - ((sa as i32 - 1) * geom.survey_pitch_001mm + sha)
                };
                let step_mm = (actual_step_001mm as f64 / 100.0).max(5.0);
                let is_nominal_step =
                    (actual_step_001mm - 2 * crate::stitch::XPAN_HALF_OFFSET_001MM).abs() <= 5;
                let nominal_ov_fine = (f_a.h as f64 - step_mm * fine_y_px_per_mm)
                    .clamp(8.0, (f_a.h.min(f_b.h).saturating_sub(4)).max(8) as f64);

                let (prior_dx_fine, expected_ov_fine) =
                    if xpan_stitch_history.len() >= 2 && is_nominal_step {
                        let mut dxs: Vec<f64> = xpan_stitch_history.iter().map(|p| p.0).collect();
                        let mut ovs: Vec<f64> = xpan_stitch_history.iter().map(|p| p.1).collect();
                        dxs.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
                        ovs.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
                        let mid = dxs.len() / 2;
                        (dxs[mid], ovs[mid])
                    } else {
                        (0.0, nominal_ov_fine)
                    };

                let search_dx_fine = (0.30 * fine_x_px_per_mm).round().clamp(8.0, 48.0) as i32;
                let search_dy_fine = (1.25 * fine_y_px_per_mm).round().clamp(16.0, 220.0) as i32;

                let mut stitched = crate::stitch::stitch_xpan_pair(
                    &f_a,
                    &f_b,
                    expected_ov_fine,
                    prior_dx_fine,
                    search_dx_fine,
                    search_dy_fine,
                );
                // Roll-consistency outlier guard: lock suspicious jumps to the roll median.
                if xpan_stitch_history.len() >= 2
                    && is_nominal_step
                    && !stitched.used_fallback
                    && stitched.zncc < 0.68
                    && ((stitched.overlap_y_px - expected_ov_fine).abs() > 0.65 * fine_y_px_per_mm
                        || (stitched.dx_px - prior_dx_fine).abs() > 0.25 * fine_x_px_per_mm)
                {
                    log.note(format!(
                        "XPan frame {frame} stitch outlier (dx={:+.2} vs med {:+.2}, ov_y={:.2} vs med {:.2}, zncc={:.3}); locking to roll median",
                        stitched.dx_px, prior_dx_fine, stitched.overlap_y_px, expected_ov_fine, stitched.zncc
                    ));
                    stitched = crate::stitch::stitch_xpan_pair(
                        &f_a,
                        &f_b,
                        expected_ov_fine,
                        prior_dx_fine,
                        0,
                        0,
                    );
                }
                if !stitched.used_fallback && stitched.zncc >= 0.45 && is_nominal_step {
                    xpan_stitch_history.push((stitched.dx_px, stitched.overlap_y_px));
                }
                log.note(format!(
                    "XPan frame {frame} fine stitch: {}×{} -> {}×{} (step={:.2}mm, dx={:+.2}, ov_y={:.2}, zncc={:.3}, bias={:?}, fallback={})",
                    f_a.w, f_a.h, stitched.frame.w, stitched.frame.h, step_mm,
                    stitched.dx_px, stitched.overlap_y_px, stitched.zncc, stitched.bias_rgb, stitched.used_fallback
                ));
                let mut f = if cfg.effective_output_target().is_none() && cfg.mag_rate_pct >= 99 {
                    crate::stitch::crop_xpan_to_aspect(&stitched.frame, 65.0 / 24.0)
                } else {
                    stitched.frame
                };
                if blk_a.finescan_ccd.is_some() || blk_b.finescan_ccd.is_some() {
                    let nominal_slope = crate::expcorr::finescan_to_prescan_slope(cfg.film == FilmType::ColorPos);
                    if let Some(ref sig) = prescan_sig {
                        let lut = crate::expcorr::PreFineLut::fit_fixed_slope(&f, sig, 0.88, nominal_slope);
                        log.note(format!("XPan frame {frame} {} (hw fixed_slope={nominal_slope:.4}, auto_exp={})", lut.summary(), cfg.auto_lightexp));
                        lut.apply(&mut f);
                    } else {
                        let fine_scale = if cfg.film == FilmType::ColorPos {
                            crate::expcorr::RD_SCALE_10BIT
                        } else {
                            crate::expcorr::RD_SCALE_FINESCAN_NEGA
                        };
                        let exp_rgb = blk_a.finescan_exp_rgb.or(blk_b.finescan_exp_rgb).unwrap_or([
                            lightexp.r as i32,
                            lightexp.g as i32,
                            lightexp.b as i32,
                        ]);
                        let lut = crate::expcorr::PreFineLut::from_scale_and_exp(fine_scale, exp_rgb);
                        log.note(format!("XPan frame {frame} {} (hw direct scale fallback, exp={exp_rgb:?})", lut.summary()));
                        lut.apply(&mut f);
                    }
                } else if cfg.auto_lightexp && !lightexp.is_zero() {
                    if let Some(ref sig) = prescan_sig {
                        let lut = crate::expcorr::PreFineLut::fit_with_crop(&f, sig, 0.88);
                        log.note(format!("XPan frame {frame} {}", lut.summary()));
                        lut.apply(&mut f);
                    }
                }
                let pi = PackInfo { xsize: f.w, ysize: f.h, dummy: 0, planes: if f.ir.is_some() { 4 } else { 3 } };
                if cfg.deferred_export {
                    let had_ir = f.ir.is_some();
                    let full_w = f.w;
                    let full_h = f.h;
                    let cdir = cfg.cache_dir.clone().unwrap_or_else(|| stem.parent().unwrap_or_else(|| std::path::Path::new(".")).to_path_buf());
                    let cache_path = cdir.join(format!("frame_{frame:03}.sp500raw"));
                    let (write_res, proxy) = std::thread::scope(|s| {
                        let f_ref = &f;
                        let cp_ref = &cache_path;
                        let wh = s.spawn(move || export::write_cached_frame10(cp_ref, f_ref, &pi, had_ir));
                        let px = export::downsample_frame10(f_ref, 1280);
                        (wh.join().unwrap(), px)
                    });
                    write_res.map_err(Error::Io)?;
                    let mut raw_cache_paths = Vec::new();
                    if cfg.also_raw {
                        let raw_a = cdir.join(format!("frame_{frame:03}_halfA.bin"));
                        let raw_b = cdir.join(format!("frame_{frame:03}_halfB.bin"));
                        std::fs::write(&raw_a, &blk_a.bytes).map_err(|e| Error::Io(e.to_string()))?;
                        std::fs::write(&raw_b, &blk_b.bytes).map_err(|e| Error::Io(e.to_string()))?;
                        raw_cache_paths.push(("_halfA.bin".to_string(), raw_a));
                        raw_cache_paths.push(("_halfB.bin".to_string(), raw_b));
                    }
                    return Ok(ExportResult::Cached {
                        full_w,
                        full_h,
                        proxy,
                        cache_path,
                        pack_info: pi,
                        had_ir,
                        raw_cache_paths,
                    });
                }
                let (mut paths, preview) = export::write_frame_with_base_preview_and_dx(
                    &f, &cfg, &stem, &pi, frame, adjust, roll_base, Some(1440), fns_label.as_deref(), roll_dx.as_ref(),
                ).map_err(Error::Io)?;
                if cfg.also_raw {
                    let raw_a = stem.with_file_name(format!("{}_halfA.bin", stem.file_name().unwrap_or_default().to_string_lossy()));
                    let raw_b = stem.with_file_name(format!("{}_halfB.bin", stem.file_name().unwrap_or_default().to_string_lossy()));
                    std::fs::write(&raw_a, &blk_a.bytes).map_err(|e| Error::Io(e.to_string()))?;
                    std::fs::write(&raw_b, &blk_b.bytes).map_err(|e| Error::Io(e.to_string()))?;
                    paths.push(raw_a);
                    paths.push(raw_b);
                }
                Ok(ExportResult::Exported { paths, preview })
            }
            ExportJobPayload::Regular { blk } => {
                match blk.decode_frame_full(eff_ir) {
                    Some((mut f, ir_stats, align_stats)) => {
                        if align_stats.aligned_shots > 0 {
                            log.note(format!(
                                "Frame {frame} sub-pixel shot alignment: corrected {} shot(s), max shift {:.2}px (s0=({:+.2},{:+.2}) s1=({:+.2},{:+.2}) s2=({:+.2},{:+.2}) s3=({:+.2},{:+.2}))",
                                align_stats.aligned_shots,
                                align_stats.max_shift_px,
                                align_stats.shot_shifts_px[0].0, align_stats.shot_shifts_px[0].1,
                                align_stats.shot_shifts_px[1].0, align_stats.shot_shifts_px[1].1,
                                align_stats.shot_shifts_px[2].0, align_stats.shot_shifts_px[2].1,
                                align_stats.shot_shifts_px[3].0, align_stats.shot_shifts_px[3].1,
                            ));
                        }
                        if eff_ir != packed::IrScratchStrength::Off {
                            log.note(format!(
                                "Frame {frame} IR dust/scratch ({}): cleaned {} / {} px ({:.3}%)",
                                eff_ir.label(), ir_stats.detected_pixels, ir_stats.total_pixels, ir_stats.fraction_pct
                            ));
                        }
                        let crop_frac = if cfg.mag_rate_pct <= 90 { 0.78 } else { 0.90 };
                        if blk.finescan_ccd.is_some() {
                            let nominal_slope = crate::expcorr::finescan_to_prescan_slope(cfg.film == FilmType::ColorPos);
                            if let Some(ref sig) = prescan_sig {
                                let lut = crate::expcorr::PreFineLut::fit_fixed_slope(&f, sig, crop_frac, nominal_slope);
                                log.note(format!("Frame {frame} {} (hw fixed_slope={nominal_slope:.4}, auto_exp={})", lut.summary(), cfg.auto_lightexp));
                                lut.apply(&mut f);
                            } else {
                                let fine_scale = if cfg.film == FilmType::ColorPos {
                                    crate::expcorr::RD_SCALE_10BIT
                                } else {
                                    crate::expcorr::RD_SCALE_FINESCAN_NEGA
                                };
                                let exp_rgb = blk.finescan_exp_rgb.unwrap_or([
                                    lightexp.r as i32,
                                    lightexp.g as i32,
                                    lightexp.b as i32,
                                ]);
                                let lut = crate::expcorr::PreFineLut::from_scale_and_exp(fine_scale, exp_rgb);
                                log.note(format!("Frame {frame} {} (hw direct scale fallback, exp={exp_rgb:?})", lut.summary()));
                                lut.apply(&mut f);
                            }
                        } else if cfg.auto_lightexp && !lightexp.is_zero() {
                            if let Some(ref sig) = prescan_sig {
                                let lut = crate::expcorr::PreFineLut::fit_with_crop(&f, sig, crop_frac);
                                log.note(format!("Frame {frame} {}", lut.summary()));
                                lut.apply(&mut f);
                            }
                        }
                        let pi = blk.geom.unwrap_or(PackInfo { xsize: f.w, ysize: f.h, dummy: 0, planes: if f.ir.is_some() { 4 } else { 3 } });
                        if cfg.deferred_export {
                            let had_ir = f.ir.is_some();
                            let full_w = f.w;
                            let full_h = f.h;
                            let cdir = cfg.cache_dir.clone().unwrap_or_else(|| stem.parent().unwrap_or_else(|| std::path::Path::new(".")).to_path_buf());
                            let cache_path = cdir.join(format!("frame_{frame:03}.sp500raw"));
                            let (write_res, proxy) = std::thread::scope(|s| {
                                let f_ref = &f;
                                let cp_ref = &cache_path;
                                let wh = s.spawn(move || export::write_cached_frame10(cp_ref, f_ref, &pi, had_ir));
                                let px = export::downsample_frame10(f_ref, 1280);
                                (wh.join().unwrap(), px)
                            });
                            write_res.map_err(Error::Io)?;
                            let mut raw_cache_paths = Vec::new();
                            if cfg.also_raw && blk.finescan_ccd.is_some() {
                                let raw_bin = cdir.join(format!("frame_{frame:03}.bin"));
                                std::fs::write(&raw_bin, &blk.bytes).map_err(|e| Error::Io(e.to_string()))?;
                                raw_cache_paths.push((".bin".to_string(), raw_bin));
                            }
                            return Ok(ExportResult::Cached {
                                full_w,
                                full_h,
                                proxy,
                                cache_path,
                                pack_info: pi,
                                had_ir,
                                raw_cache_paths,
                            });
                        }
                        let (mut paths, preview) = export::write_frame_with_base_preview_and_dx(&f, &cfg, &stem, &pi, frame, adjust, roll_base, Some(1440), fns_label.as_deref(), roll_dx.as_ref()).map_err(Error::Io)?;
                        if cfg.also_raw && blk.finescan_ccd.is_some() {
                            let raw_bin = stem.with_extension("bin");
                            std::fs::write(&raw_bin, &blk.bytes).map_err(|e| Error::Io(e.to_string()))?;
                            paths.push(raw_bin);
                        }
                        Ok(ExportResult::Exported { paths, preview })
                    }
                    None => {
                        let p = if cfg.deferred_export {
                            let cdir = cfg.cache_dir.clone().unwrap_or_else(|| stem.parent().unwrap_or_else(|| std::path::Path::new(".")).to_path_buf());
                            cdir.join(format!("frame_{frame:03}.bin"))
                        } else {
                            stem.with_extension("bin")
                        };
                        std::fs::write(&p, &blk.bytes).map_err(|e| Error::Io(e.to_string()))?;
                        warn = Some(format!("Frame {frame}: image geometry UNKNOWN; raw block ({} bytes) saved to {}", blk.bytes.len(), p.display()));
                        Ok(ExportResult::Exported { paths: vec![p], preview: None })
                    }
                }
            }
        }
    })();

    log.note(format!(
        "Frame {frame} export complete ({} ms)",
        t0.elapsed().as_millis()
    ));
    ExportOutcome { frame, res, warn }
}

#[cfg(feature = "export")]
fn apply_export_outcome(
    out: ExportOutcome,
    sh: &Shared,
    saved: &mut usize,
    emit: &mut dyn FnMut(Event),
) -> Result<()> {
    let (m, _cv) = &**sh;
    if let Some(w) = out.warn {
        emit(Event::Warn(w));
    }
    let mut g = m.lock().unwrap();
    if g.scanning == Some(out.frame) {
        g.scanning = None;
    }
    match out.res {
        Ok(ExportResult::Exported { paths, preview }) => {
            g.frames[out.frame as usize - 1].state = FrameState::Done;
            g.frames[out.frame as usize - 1].outputs = paths.clone();
            drop(g);
            if let Some(pv) = preview {
                emit(Event::FinePreview {
                    frame: out.frame,
                    full_w: pv.full_w,
                    full_h: pv.full_h,
                    w: pv.w,
                    h: pv.h,
                    rgb8: pv.rgb8,
                });
            }
            for p in paths {
                emit(Event::Saved { frame: out.frame, path: p });
            }
            emit(Event::FrameDone { frame: out.frame });
            *saved += 1;
            Ok(())
        }
        Ok(ExportResult::Cached { full_w, full_h, proxy, cache_path, pack_info, had_ir, raw_cache_paths }) => {
            g.frames[out.frame as usize - 1].state = FrameState::Done;
            drop(g);
            emit(Event::FineCached {
                frame: out.frame,
                full_w,
                full_h,
                proxy,
                cache_path,
                pack_info,
                had_ir,
                raw_cache_paths,
            });
            emit(Event::FrameDone { frame: out.frame });
            *saved += 1;
            Ok(())
        }
        Err(e) => {
            g.frames[out.frame as usize - 1].state = FrameState::Failed;
            g.frames[out.frame as usize - 1].error = Some(format!("{e:?}"));
            g.finished = true;
            drop(g);
            Err(e)
        }
    }
}

#[cfg(feature = "export")]
fn try_drain_exports(
    rx_done: &std::sync::mpsc::Receiver<ExportOutcome>,
    in_flight: &mut usize,
    sh: &Shared,
    saved: &mut usize,
    emit: &mut dyn FnMut(Event),
) -> Result<()> {
    while let Ok(out) = rx_done.try_recv() {
        *in_flight = in_flight.saturating_sub(1);
        apply_export_outcome(out, sh, saved, emit)?;
    }
    Ok(())
}

#[cfg(feature = "export")]
fn flush_in_flight_exports(
    rx_done: &std::sync::mpsc::Receiver<ExportOutcome>,
    in_flight: &mut usize,
    sh: &Shared,
    saved: &mut usize,
    emit: &mut dyn FnMut(Event),
) -> Result<()> {
    while *in_flight > 0 {
        match rx_done.recv() {
            Ok(out) => {
                *in_flight = in_flight.saturating_sub(1);
                apply_export_outcome(out, sh, saved, emit)?;
            }
            Err(_) => {
                *in_flight = 0;
                return Err(Error::Io("background export worker stopped unexpectedly".into()));
            }
        }
    }
    Ok(())
}

/// Phases 2+3 (scanner side): fine-scan confirmed frames in **reverse order** N..1, waiting for
/// each frame to be confirmed, and hand raw captured blocks to a bounded FIFO background export
/// worker so host decoding/rendering/JPEG encoding overlaps with the next frame's hardware capture.
#[cfg(feature = "export")]
pub fn fine_worker<T: Transport>(s: &mut Scanner<T>, cfg: &QuickScanConfig, sh: &Shared, emit: &mut dyn FnMut(Event)) -> Result<usize> {
    use crate::export;
    let date = export::local_date();
    let goal_dir = cfg.effective_out_dir(&date);
    if cfg.deferred_export {
        let cache_dir = cfg.cache_dir.clone().unwrap_or_else(|| goal_dir.clone());
        std::fs::create_dir_all(&cache_dir).map_err(|e| Error::Io(e.to_string()))?;
    } else {
        std::fs::create_dir_all(&goal_dir).map_err(|e| Error::Io(e.to_string()))?;
    }
    let (m, cv) = &**sh;
    let mut saved = 0usize;
    // 0.2.13: the frames found by the whole-roll prescan (pipeline length), last first
    let n_frames = m.lock().unwrap().frames.len() as u32;
    let eff_af_mode = if !cfg.af_before_finescan { AfMode::Off } else { cfg.af_mode };
    // 0.2.17 / 1.4.0: auto-focus on the last prescanned frame right before reverse-order fine scans
    // (`docs/VMWARE_LOG_TRACE_DECODED.md` Cycle 11 #185) [DATA + CODE ScanMain 0x41e66a].
    // In XPan mode, NEVER send an XPan frame index to `0x3106`; use a valid survey carrier slot.
    let af_frame = if cfg.mask.is_xpan() {
        m.lock().unwrap().frames.last()
            .and_then(|f| f.xpan_geom.map(|g| g.slot_b.max(1)))
            .unwrap_or(1)
    } else {
        n_frames
    };
    let mut af_focused_frame: Option<u32> = None;
    if n_frames > 0 && eff_af_mode != AfMode::Off && cfg.s2_mode_init {
        emit(Event::AfStatus { active: true, frame: af_frame });
        emit(Event::Step(format!(
            "AF_EXECUTION 0x3106: auto-focusing film plane on frame {af_frame} (offset {:+.2} mm) before reverse fine scans",
            cfg.focus_offset_001mm as f32 * 0.01
        )));
        let af_res = s.af_execution_with_film_and_offset(af_frame, cfg.film.wire_mode(), cfg.focus_offset_001mm);
        emit(Event::AfStatus { active: false, frame: af_frame });
        af_res?;
        af_focused_frame = Some(af_frame);
    }

    // Bounded FIFO background export worker (max 2 queued raw blocks ~97 MB in flight).
    let (tx_job, rx_job) = std::sync::mpsc::sync_channel::<ExportJob>(2);
    let (tx_done, rx_done) = std::sync::mpsc::channel::<ExportOutcome>();
    let mut tx_job = Some(tx_job);
    let export_log = s.c.log.clone();
    let export_handle = std::thread::Builder::new()
        .name("sp500-export".into())
        .spawn(move || {
            let mut xpan_stitch_history: Vec<(f64, f64)> = Vec::new();
            while let Ok(job) = rx_job.recv() {
                let out = run_export_job(job, &export_log, &mut xpan_stitch_history);
                if tx_done.send(out).is_err() {
                    break;
                }
            }
        })
        .map_err(|e| Error::Io(format!("failed to spawn export worker: {e}")))?;
    let mut in_flight = 0usize;

    let mut last_scanned_frame: Option<u32> = None;
    let loop_res: Result<bool> = (|| -> Result<bool> {
        for frame in (1..=n_frames).rev() {
            try_drain_exports(&rx_done, &mut in_flight, sh, &mut saved, emit)?;
            // wait until this frame is confirmed or passed (skipped), servicing any queued per-frame
            // `REPRESCAN_EXECUTION 0x310f` positioning requests immediately between scans!
            let mut announced = false;
            let step = loop {
                let (maybe_represcan, should_flush_before_wait, cancelled) = {
                    let mut g = m.lock().unwrap();
                    if let Some(req) = g.pending_represcan.take() {
                        (Some(req), in_flight > 0, false)
                    } else if g.cancel {
                        (None, in_flight > 0, true)
                    } else {
                        let st = g.frames[frame as usize - 1].state;
                        if st == FrameState::Queued || st == FrameState::Passed {
                            g.waiting_for = None;
                            if st == FrameState::Passed {
                                g.frames[frame as usize - 1].state = FrameState::Skipped;
                                break None;
                            } else {
                                g.scanning = Some(frame);
                                g.frames[frame as usize - 1].state = FrameState::Scanning;
                                let slot = &g.frames[frame as usize - 1];
                                break Some((
                                    slot.adjust,
                                    slot.frontier,
                                    slot.prescan_sig.clone(),
                                    slot.frame_shift,
                                    slot.center_offset_ccd,
                                    slot.xpan_geom,
                                    slot.fns_label.clone(),
                                ));
                            }
                        }
                        if !announced && in_flight > 0 {
                            (None, true, false)
                        } else {
                            if !announced {
                                g.waiting_for = Some(frame);
                                announced = true;
                                drop(g);
                                emit(Event::Waiting { frame });
                                let g2 = m.lock().unwrap();
                                let _ = cv.wait_timeout(g2, std::time::Duration::from_millis(200)).unwrap();
                            } else {
                                let _ = cv.wait_timeout(g, std::time::Duration::from_millis(200)).unwrap();
                            }
                            (None, false, false)
                        }
                    }
                };
                if cancelled {
                    let _ = tx_job.take();
                    if should_flush_before_wait {
                        flush_in_flight_exports(&rx_done, &mut in_flight, sh, &mut saved, emit)?;
                    }
                    {
                        let mut g = m.lock().unwrap();
                        g.waiting_for = None;
                        g.scanning = None;
                        g.finished = true;
                    }
                    if let Some(info) = s.active_carrier_fault() {
                        emit(Event::Warn("Cancelled — film carrier fault active; remove carrier tray to extract film.".into()));
                        return Err(Error::Refused(format!("[{}] {} — {}", info.error_id, info.title, info.action)));
                    }
                    if s.carrier_link_error_seen() {
                        emit(Event::Warn("Cancelled — film carrier link lost; remove carrier tray to extract film.".into()));
                        return Err(Error::Refused("Cancelled — carrier link error active; remove and reinstall the empty carrier tray.".into()));
                    }
                    emit(Event::Step("Cancelling — ejecting remaining film (FILMEJECT 0x3119)…".into()));
                    if let Err(e) = s.eject() {
                        if s.active_carrier_fault().is_some() {
                            return Err(e);
                        }
                        emit(Event::Warn(format!("Cancel eject warning: {e:?}")));
                    }
                    emit(Event::Warn("Cancelled — remaining film ejected".into()));
                    return Ok(true);
                }
                if should_flush_before_wait {
                    flush_in_flight_exports(&rx_done, &mut in_flight, sh, &mut saved, emit)?;
                }
                if let Some(why) = s.poll_carrier_removed_nonblocking(emit) {
                    let _ = tx_job.take();
                    flush_in_flight_exports(&rx_done, &mut in_flight, sh, &mut saved, emit)?;
                    {
                        let mut g = m.lock().unwrap();
                        g.waiting_for = None;
                        g.scanning = None;
                        g.finished = true;
                    }
                    emit(Event::Warn(format!(
                        "Film carrier removed ({why}) — auto-finishing current scan…"
                    )));
                    return Ok(true);
                }
                if let Some((rp_frame, rp_shift)) = maybe_represcan {
                    // Film carrier moves for re-prescan; invalidate initial AF focus slot.
                    af_focused_frame = None;
                    if cfg.mask.is_xpan() {
                        let (maybe_geom, anchors) = {
                            let g = m.lock().unwrap();
                            (
                                g.frames.get(rp_frame as usize - 1).and_then(|sl| sl.xpan_geom),
                                g.xpan_slot_positions_001mm.clone(),
                            )
                        };
                        if let Some(mut geom) = maybe_geom {
                            let ((sa, sha), (sb, shb)) = if !anchors.is_empty() {
                                crate::stitch::xpan_half_targets_from_anchors(
                                    geom.center_pos_001mm,
                                    rp_shift,
                                    &anchors,
                                )
                            } else {
                                crate::stitch::xpan_half_targets(
                                    geom.center_pos_001mm,
                                    rp_shift,
                                    geom.survey_slots,
                                    geom.survey_pitch_001mm,
                                )
                            };
                            emit(Event::Step(format!(
                                "XPan re-prescan frame {rp_frame} at {:+.2} mm (Half A slot {sa} {:+.2}mm, Half B slot {sb} {:+.2}mm)",
                                rp_shift as f32 * 0.01,
                                sha as f32 * 0.01,
                                shb as f32 * 0.01,
                            )));
                            let rp_res = (|| -> Result<Frame10> {
                                let ccd_rect = cfg.effective_ccd_rect_for_frame((0, 0));
                                let blk_a = s.represcan_frame(cfg, sa, sha)?;
                                let mut ra = blk_a.decode_frame()
                                    .ok_or(Error::Refused("XPan Half A re-prescan geometry unknown".into()))?;
                                if let Some(e) = blk_a.prescan_exp_rgb {
                                    crate::expcorr::apply_prescan_exposure_offset(&mut ra, e);
                                }
                                let blk_b = s.represcan_frame(cfg, sb, shb)?;
                                let mut rb = blk_b.decode_frame()
                                    .ok_or(Error::Refused("XPan Half B re-prescan geometry unknown".into()))?;
                                if let Some(e) = blk_b.prescan_exp_rgb {
                                    crate::expcorr::apply_prescan_exposure_offset(&mut rb, e);
                                }
                                let half_a = ra.crop_xpan_prescan_half(ccd_rect);
                                let half_b = rb.crop_xpan_prescan_half(ccd_rect);
                                let prescan_y_px_per_mm =
                                    crate::payload::finescan::PRESCAN_Y_PX_PER_MM_AT_UNIT_MAG * cfg.effective_opt_mag();
                                let step_mm = 2.0 * crate::stitch::XPAN_HALF_OFFSET_001MM as f64 / 100.0;
                                let expected_ov = (half_a.h as f64 - step_mm * prescan_y_px_per_mm)
                                    .clamp(4.0, (half_a.h.min(half_b.h).saturating_sub(2)).max(4) as f64);
                                let search_dy = (1.25 * prescan_y_px_per_mm).round().clamp(6.0, 18.0) as i32;
                                let stitched = crate::stitch::stitch_xpan_pair(
                                    &half_a,
                                    &half_b,
                                    expected_ov,
                                    0.0,
                                    3,
                                    search_dy,
                                );
                                geom.slot_a = sa;
                                geom.shift_a_001mm = sha;
                                geom.slot_b = sb;
                                geom.shift_b_001mm = shb;
                                geom.prescan_dx_px = stitched.dx_px.round() as i32;
                                geom.prescan_overlap_y_px = stitched.overlap_y_px.round() as i32;
                                geom.prescan_dims = (half_a.w, half_a.h);
                                geom.reused_a = false;
                                geom.reused_b = false;
                                geom.prescan_step_001mm = 2 * crate::stitch::XPAN_HALF_OFFSET_001MM;
                                let out_img = if cfg.mag_rate_pct >= 99 {
                                    crate::stitch::crop_xpan_to_aspect(&stitched.frame, 65.0 / 24.0)
                                } else {
                                    stitched.frame
                                };
                                Ok(out_img)
                            })();
                            match rp_res {
                                Ok(img) => {
                                    let sig = crate::expcorr::compute_fine_exposure(&img);
                                    {
                                        let mut g = m.lock().unwrap();
                                        if let Some(slot) = g.frames.get_mut(rp_frame as usize - 1) {
                                            slot.prescan_sig = Some(sig);
                                            slot.frame_shift = rp_shift;
                                            slot.xpan_geom = Some(geom);
                                        }
                                        g.represcan_in_flight = false;
                                    }
                                    emit(Event::RePrescan { frame: rp_frame, img, shift_001mm: rp_shift });
                                }
                                Err(e) => {
                                    m.lock().unwrap().represcan_in_flight = false;
                                    let msg = format!("XPan re-prescan frame {rp_frame} failed: {e:?}");
                                    emit(Event::Warn(msg.clone()));
                                    emit(Event::RePrescanFailed { frame: rp_frame, error: msg });
                                }
                            }
                        } else {
                            m.lock().unwrap().represcan_in_flight = false;
                            let msg = format!("XPan re-prescan frame {rp_frame}: missing geometry");
                            emit(Event::Warn(msg.clone()));
                            emit(Event::RePrescanFailed { frame: rp_frame, error: msg });
                        }
                        continue;
                    }
                    emit(Event::Step(format!(
                        "Re-prescan frame {rp_frame} at {:+.2} mm (0x310f)",
                        rp_shift as f32 * 0.01
                    )));
                    match s.represcan_frame(cfg, rp_frame, rp_shift) {
                        Ok(blk) => match blk.decode_frame() {
                            Some(mut img) => {
                                if let Some(e) = blk.prescan_exp_rgb {
                                    crate::expcorr::apply_prescan_exposure_offset(&mut img, e);
                                }
                                let sig = crate::expcorr::compute_fine_exposure(&img);
                                s.c.log.note(format!(
                                    "Frame {rp_frame} Re-Prescan FineKoryo (shift {:+.2}mm): Lightexp R={} G={} B={}",
                                    rp_shift as f32 * 0.01, sig.lightexp.r, sig.lightexp.g, sig.lightexp.b
                                ));
                                {
                                    let mut g = m.lock().unwrap();
                                    if let Some(slot) = g.frames.get_mut(rp_frame as usize - 1) {
                                        slot.prescan_sig = Some(sig);
                                        slot.frame_shift = rp_shift;
                                    }
                                    g.represcan_in_flight = false;
                                }
                                emit(Event::RePrescan { frame: rp_frame, img, shift_001mm: rp_shift });
                            }
                            None => {
                                m.lock().unwrap().represcan_in_flight = false;
                                let msg = format!("Frame {rp_frame}: re-prescan geometry unknown ({} bytes)", blk.bytes.len());
                                emit(Event::Warn(msg.clone()));
                                emit(Event::RePrescanFailed { frame: rp_frame, error: msg });
                            }
                        },
                        Err(e) => {
                            m.lock().unwrap().represcan_in_flight = false;
                            let msg = format!("Re-prescan frame {rp_frame} failed: {e:?}");
                            emit(Event::Warn(msg.clone()));
                            emit(Event::RePrescanFailed { frame: rp_frame, error: msg });
                        }
                    }
                }
            };
            let Some((adjust, slot_frontier, prescan_sig, frame_shift, slot_center_offset, slot_xpan_geom, fns_label)) = step else {
                emit(Event::Step(format!("Frame {frame}: PASS (skipped)")));
                emit(Event::FramePassed { frame });
                continue;
            };
            let lightexp = if cfg.auto_lightexp {
                prescan_sig.as_ref().map(|sig| sig.lightexp).unwrap_or(crate::expcorr::FineExposure::ZERO)
            } else {
                crate::expcorr::FineExposure::ZERO
            };
            let eff_ir = if cfg.film == FilmType::BwNeg { packed::IrScratchStrength::Off } else { cfg.ir_scratch };
            emit(Event::FineStart { frame });
            let eff_res = cfg.effective_resolution();
            let ccd_rect = cfg.effective_ccd_rect_for_frame(slot_center_offset);
            let frame_ccd_dims = cfg.payloads.get(&ec::FINESCAN_EXECUTION)
                .and_then(|p| finescan::ccd_dims_from_payload(p))
                .or_else(|| cfg.s2_mode_init.then_some((ccd_rect.2 as usize, ccd_rect.3 as usize)));
            emit(Event::Step(format!(
                "Fine scan frame {frame} ({} / {} / mag {}%), reverse order (shift {:+.2}mm, Lightexp R={} G={} B={}, IR {})",
                cfg.output_def.label(), eff_res.label(), cfg.mag_rate_pct, frame_shift as f32 * 0.01,
                lightexp.r, lightexp.g, lightexp.b, eff_ir.label()
            )));
            let per_frame_af = match eff_af_mode {
                AfMode::Off => false,
                AfMode::EachFrame => true,
                AfMode::EachFilm => match last_scanned_frame {
                    None => {
                        let target_slot = if cfg.mask.is_xpan() {
                            slot_xpan_geom.map(|g| g.slot_b.max(1)).unwrap_or(frame)
                        } else {
                            frame
                        };
                        af_focused_frame != Some(target_slot)
                    }
                    Some(prev) => prev.saturating_sub(frame) > 1,
                },
            };
            let stem = output_stem(&goal_dir, &cfg.roll, &date, frame, cfg.format.ext());
            let mut frame_cfg = cfg.clone();
            if let Some(fp) = slot_frontier { frame_cfg.frontier = fp; }
            let (roll_base, roll_dx) = {
                let g = m.lock().unwrap();
                (g.roll_base, g.roll_dx.clone())
            };

            let capture_res: Result<ExportJobPayload> = (|| {
                if cfg.mask.is_xpan() {
                    let geom = slot_xpan_geom.ok_or_else(|| {
                        Error::Refused(format!("XPan frame {frame}: missing two-half geometry"))
                    })?;
                    let anchors = m.lock().unwrap().xpan_slot_positions_001mm.clone();
                    let ((sa, sha), (sb, shb)) = if !anchors.is_empty() {
                        crate::stitch::xpan_half_targets_from_anchors(
                            geom.center_pos_001mm,
                            frame_shift,
                            &anchors,
                        )
                    } else {
                        crate::stitch::xpan_half_targets(
                            geom.center_pos_001mm,
                            frame_shift,
                            geom.survey_slots,
                            geom.survey_pitch_001mm,
                        )
                    };
                    emit(Event::Step(format!(
                        "XPan fine scan frame {frame}: Half B (slot {sb}, {:+.2}mm) then Half A (slot {sa}, {:+.2}mm) [unified Lightexp R={} G={} B={}]",
                        shb as f32 * 0.01, sha as f32 * 0.01, lightexp.r, lightexp.g, lightexp.b
                    )));
                    // Capture Half B first (higher slot index >= slot_a) to respect reverse-order travel.
                    if per_frame_af {
                        emit(Event::AfStatus { active: true, frame: sb });
                    }
                    let rb_res = s.finescan_with_rect(
                        cfg,
                        sb,
                        ccd_rect,
                        lightexp,
                        shb,
                        per_frame_af,
                        cfg.focus_offset_001mm,
                    );
                    if per_frame_af {
                        emit(Event::AfStatus { active: false, frame: sb });
                    }
                    let rb = rb_res?;
                    try_drain_exports(&rx_done, &mut in_flight, sh, &mut saved, emit)?;
                    let blk_b = s.fetch_finescan(&rb, cfg, frame_ccd_dims, 300_000)?;
                    try_drain_exports(&rx_done, &mut in_flight, sh, &mut saved, emit)?;
                    // Identical unified Lightexp on Half A; AF disabled on second half of same frame plane.
                    let ra = s.finescan_with_rect(
                        cfg,
                        sa,
                        ccd_rect,
                        lightexp,
                        sha,
                        false,
                        cfg.focus_offset_001mm,
                    )?;
                    try_drain_exports(&rx_done, &mut in_flight, sh, &mut saved, emit)?;
                    let blk_a = s.fetch_finescan(&ra, cfg, frame_ccd_dims, 300_000)?;
                    try_drain_exports(&rx_done, &mut in_flight, sh, &mut saved, emit)?;
                    last_scanned_frame = Some(frame);
                    Ok(ExportJobPayload::XPan { blk_a, blk_b, sa, sha, sb, shb, anchors, geom })
                } else {
                    if per_frame_af {
                        emit(Event::AfStatus { active: true, frame });
                    }
                    let r_res = s.finescan_with_rect(
                        cfg,
                        frame,
                        ccd_rect,
                        lightexp,
                        frame_shift,
                        per_frame_af,
                        cfg.focus_offset_001mm,
                    );
                    if per_frame_af {
                        emit(Event::AfStatus { active: false, frame });
                    }
                    let r = r_res?;
                    try_drain_exports(&rx_done, &mut in_flight, sh, &mut saved, emit)?;
                    last_scanned_frame = Some(frame);
                    let blk = s.fetch_finescan(&r, cfg, frame_ccd_dims, 300_000)?;
                    try_drain_exports(&rx_done, &mut in_flight, sh, &mut saved, emit)?;
                    Ok(ExportJobPayload::Regular { blk })
                }
            })();

            match capture_res {
                Ok(payload) => {
                    let job = ExportJob {
                        frame,
                        stem,
                        cfg: frame_cfg,
                        adjust,
                        prescan_sig,
                        lightexp,
                        eff_ir,
                        eff_res,
                        roll_base,
                        fns_label,
                        roll_dx,
                        payload,
                    };
                    if let Some(ref tx) = tx_job {
                        if tx.send(job).is_err() {
                            return Err(Error::Io("background export worker stopped unexpectedly".into()));
                        }
                        in_flight += 1;
                    }
                }
                Err(e) => {
                    {
                        let mut g = m.lock().unwrap();
                        if g.scanning == Some(frame) {
                            g.scanning = None;
                        }
                        g.frames[frame as usize - 1].state = FrameState::Failed;
                        g.frames[frame as usize - 1].error = Some(format!("{e:?}"));
                        g.finished = true;
                    }
                    return Err(e);
                }
            }
        }
        Ok(false)
    })();

    // Always close the job queue and wait for in-flight background exports before returning.
    let _ = tx_job.take();
    let cancelled = matches!(loop_res, Ok(true));
    let eject_res = if matches!(loop_res, Ok(false)) && cfg.eject_at_end {
        // Overlap mechanical rewind (~0.6 s) with the final frame's background export.
        emit(Event::Step("Eject film (FILMEJECT)".into()));
        s.eject().map(|_| ())
    } else {
        Ok(())
    };
    let flush_res = flush_in_flight_exports(&rx_done, &mut in_flight, sh, &mut saved, emit);
    let _ = export_handle.join();

    if cancelled {
        flush_res?;
        return Ok(saved);
    }
    loop_res?;
    flush_res?;
    eject_res?;
    m.lock().unwrap().finished = true;
    emit(Event::Done { saved });
    Ok(saved)
}

/// Interactive single-frame manual film-carrier workflow for the **MFC-10AR** (`carrier_kind == 2`):
/// repeats `Live View (0x3107 -> 0x3109 -> 0x310A)` -> `Single-Frame Prescan (0x310C)` ->
/// optional host grading / confirm / pass -> `AF (0x3106 frame=0)` -> `Fine Scan (0x3110 frame=1)` ->
/// `Logical Reset (0x3119)` until the operator finishes the roll or cancels.
/// Never sends AFC-only `0x311B`, `0x311D`, `0x3440`, or `0x310F`.
#[cfg(feature = "export")]
pub fn mfc_manual_roll_worker<T: Transport>(
    s: &mut Scanner<T>,
    cfg: &QuickScanConfig,
    sh: &Shared,
    align: Option<&FrameAlignShared>,
    auto_confirm_grade: bool,
    emit: &mut dyn FnMut(Event),
) -> Result<usize> {
    use crate::export;
    let date = export::local_date();
    let goal_dir = cfg.effective_out_dir(&date);
    if cfg.deferred_export {
        let cache_dir = cfg.cache_dir.clone().unwrap_or_else(|| goal_dir.clone());
        std::fs::create_dir_all(&cache_dir).map_err(|e| Error::Io(e.to_string()))?;
    } else {
        std::fs::create_dir_all(&goal_dir).map_err(|e| Error::Io(e.to_string()))?;
    }
    let (m, cv) = &**sh;
    {
        let mut g = m.lock().unwrap();
        g.frames.clear();
        g.waiting_for = None;
        g.scanning = None;
        g.prescan_done = false;
        g.finished = false;
    }

    let (tx_job, rx_job) = std::sync::mpsc::sync_channel::<ExportJob>(2);
    let (tx_done, rx_done) = std::sync::mpsc::channel::<ExportOutcome>();
    let mut tx_job = Some(tx_job);
    let export_log = s.c.log.clone();
    let export_handle = std::thread::Builder::new()
        .name("sp500-mfc-export".into())
        .spawn(move || {
            let mut xpan_stitch_history: Vec<(f64, f64)> = Vec::new();
            while let Ok(job) = rx_job.recv() {
                let out = run_export_job(job, &export_log, &mut xpan_stitch_history);
                if tx_done.send(out).is_err() {
                    break;
                }
            }
        })
        .map_err(|e| Error::Io(format!("failed to spawn MFC export worker: {e}")))?;

    let mut in_flight = 0usize;
    let mut saved = 0usize;
    let mut next_frame = 1u32;
    let mut mfc_af_done = false;
    let mut accumulated_prescans: Vec<Frame10> = Vec::new();
    let mut last_notified_mfc_raw: Option<u8> = None;
    let mut cancelled = false;
    let mut carrier_removed = false;
    let eff_af_mode = if !cfg.af_before_finescan { AfMode::Off } else { cfg.af_mode };

    #[derive(Clone, Copy, PartialEq, Eq)]
    enum GateChoice { Capture, Finish, Cancel, CarrierRemoved }

    let loop_res: Result<()> = (|| -> Result<()> {
        loop {
            try_drain_exports(&rx_done, &mut in_flight, sh, &mut saved, emit)?;
            if m.lock().unwrap().cancel {
                cancelled = true;
                break;
            }
            if s.active_carrier_fault().map_or(false, |i| i.category == crate::status::ErrorCategory::CarrierRemoved)
                || s.carrier_link_error_seen()
                || s.latest_carrier().map_or(false, |c| c.comm_error() || !c.is_mfc())
            {
                carrier_removed = true;
                emit(Event::Warn("Film carrier removed — auto-finishing current scan…".into()));
                break;
            }
            if let Some(info) = s.active_carrier_fault() {
                return Err(Error::Refused(format!("[{}] {} — {}", info.error_id, info.title, info.action)));
            }

            // 1. Wait until MFC-10AR reports a seated sliding stage and valid film mask.
            let mut waited_ready_prompt = false;
            let mut last_emitted_carrier: Option<crate::status::CarrierStatus> = None;
            let ready_carrier = loop {
                try_drain_exports(&rx_done, &mut in_flight, sh, &mut saved, emit)?;
                if m.lock().unwrap().cancel {
                    cancelled = true;
                    break None;
                }
                if let Some(c) = s.latest_carrier() {
                    if last_emitted_carrier != Some(c) {
                        last_emitted_carrier = Some(c);
                        emit(Event::CarrierStatus(c));
                    }
                    if c.comm_error() || !c.is_mfc() {
                        carrier_removed = true;
                        emit(Event::Warn("Film carrier removed — auto-finishing current scan…".into()));
                        break None;
                    }
                    if c.mfc_scan_ready() {
                        break Some(c);
                    }
                    if !waited_ready_prompt {
                        let why = if !c.mfc_stage_seated() {
                            "MFC-10AR: push the sliding stage fully into the gate to resume live view…"
                        } else {
                            "MFC-10AR: install a valid film mask (135F, 135H, or 135 Mount) to begin…"
                        };
                        emit(Event::FrameAlignRequired { reason: why.into(), auto_failed: false });
                        waited_ready_prompt = true;
                    }
                } else if !waited_ready_prompt {
                    emit(Event::FrameAlignRequired {
                        reason: "MFC-10AR: waiting for carrier status (0xb105)…".into(),
                        auto_failed: false,
                    });
                    waited_ready_prompt = true;
                }
                if let Some(al) = align {
                    let act = {
                        let (am, acv) = &**al;
                        let mut g = am.lock().unwrap();
                        if g.queue.is_empty() {
                            let (g2, _) = acv.wait_timeout(g, std::time::Duration::from_millis(120)).unwrap();
                            g = g2;
                        }
                        g.queue.pop_front()
                    };
                    match act {
                        Some(FrameAlignAction::FinishRoll) => { break None; }
                        Some(FrameAlignAction::Cancel) => { cancelled = true; break None; }
                        _ => {}
                    }
                }
                let _ = s.settle(150);
                if s.active_carrier_fault().map_or(false, |i| i.category == crate::status::ErrorCategory::CarrierRemoved)
                    || s.carrier_link_error_seen()
                    || s.latest_carrier().map_or(false, |c| c.comm_error() || !c.is_mfc())
                {
                    carrier_removed = true;
                    emit(Event::Warn("Film carrier removed — auto-finishing current scan…".into()));
                    break None;
                }
                if let Some(info) = s.active_carrier_fault() {
                    return Err(Error::Refused(format!("[{}] {} — {}", info.error_id, info.title, info.action)));
                }
            };
            let Some(mut cur_carrier) = ready_carrier else {
                break;
            };

            let mut eff_cfg = cfg.clone();
            if let Some(detected_mask) = cur_carrier.mfc_scan_mask() {
                eff_cfg.mask = detected_mask;
            }
            if last_notified_mfc_raw != Some(cur_carrier.mfc_mask_raw()) {
                s.sk_notice_mask(eff_cfg.mask)?;
                last_notified_mfc_raw = Some(cur_carrier.mfc_mask_raw());
            }

            // 2. Live View (0x3107 transitions gmb_main m0_2 -> m0_3).
            m.lock().unwrap().prescan_done = false;
            let _ = s.wrt_mode_for_mask_and_feed(eff_cfg.mask, eff_cfg.film.wire_mode(), false);
            emit(Event::Step(format!(
                "MFC-10AR ({}): starting live gate view for frame F{next_frame:02} (0x3107)",
                cur_carrier.mfc_mask_name()
            )));
            if let Err(e) = s.rtscan_start(&eff_cfg) {
                if matches!(e, Error::Device(1))
                    && s.active_carrier_fault().is_none()
                    && !s.carrier_link_error_seen()
                {
                    emit(Event::Warn("MFC-10AR: resetting stale scanner state (0x3119) before retrying live view…".into()));
                    let _ = s.eject();
                    let _ = s.settle(50);
                    s.rtscan_start(&eff_cfg)?;
                } else {
                    return Err(e);
                }
            }
            let mut rtscan_running = true;
            let mut rtscan_started_at = std::time::Instant::now();
            let mut saw_non_idle_state = false;
            let mut saw_root_reset = false;
            last_emitted_carrier = Some(cur_carrier);

            let choice = if let Some(al) = align {
                al.0.lock().unwrap().active = true;
                emit(Event::FrameAlignRequired {
                    reason: format!(
                        "MFC-10AR ({}) — Position Frame F{next_frame:02} in the gate, then press Enter / Capture (or Finish Roll when done).",
                        cur_carrier.mfc_mask_name()
                    ),
                    auto_failed: false,
                });
                let mut last_poll = std::time::Instant::now() - std::time::Duration::from_secs(1);
                let picked = loop {
                    if let Err(e) = try_drain_exports(&rx_done, &mut in_flight, sh, &mut saved, emit) {
                        al.0.lock().unwrap().active = false;
                        if rtscan_running { let _ = s.rtscan_stop(); }
                        return Err(e);
                    }
                    if m.lock().unwrap().cancel {
                        break GateChoice::Cancel;
                    }
                    let act = {
                        let (am, acv) = &**al;
                        let mut g = am.lock().unwrap();
                        if g.queue.is_empty() {
                            let (g2, _) = acv.wait_timeout(g, std::time::Duration::from_millis(90)).unwrap();
                            g = g2;
                        }
                        g.queue.pop_front()
                    };
                    match act {
                        Some(FrameAlignAction::Confirm) if rtscan_running => break GateChoice::Capture,
                        Some(FrameAlignAction::FinishRoll) => break GateChoice::Finish,
                        Some(FrameAlignAction::Cancel) => break GateChoice::Cancel,
                        Some(FrameAlignAction::Shift(_)) | Some(FrameAlignAction::MaskPress(_)) => {}
                        _ => {}
                    }
                    // Drain unsolicited 0xb105/0xb129 indications
                    let mut live_removed = false;
                    while let Ok(e) = s.c.recv_timeout(5) {
                        if e.ec == ec::IND_STATE {
                            s.note_calibration(&e, emit);
                            if e.payload.len() >= 0x20 {
                                if let Some(c) = crate::status::CarrierStatus::decode(&e.payload[4..0x20]) {
                                    if last_emitted_carrier != Some(c) {
                                        last_emitted_carrier = Some(c);
                                        emit(Event::CarrierStatus(c));
                                    }
                                    if c.comm_error() || !c.is_mfc() {
                                        live_removed = true;
                                    }
                                }
                            }
                            if rtscan_running && e.payload.len() >= 0x44 {
                                let gmb_st = rd32(&e.payload, 0x38);
                                if gmb_st != 1 {
                                    saw_non_idle_state = true;
                                } else if saw_non_idle_state || rtscan_started_at.elapsed() >= std::time::Duration::from_millis(500) {
                                    saw_root_reset = true;
                                }
                            }
                        } else if e.ec == ec::IND_MSG_DISPLAY {
                            if let Some(info) = Scanner::<T>::carrier_abort_fault(&e.payload) {
                                if info.category == crate::status::ErrorCategory::CarrierRemoved {
                                    s.c.inbox.push_back(e);
                                    live_removed = true;
                                } else {
                                    al.0.lock().unwrap().active = false;
                                    if rtscan_running { let _ = s.rtscan_stop(); }
                                    return Err(Error::Refused(format!("[{}] {} — {}", info.error_id, info.title, info.action)));
                                }
                            } else {
                                s.c.inbox.push_back(e);
                            }
                        } else {
                            s.c.inbox.push_back(e);
                        }
                    }
                    if live_removed || s.latest_carrier().map_or(false, |c| c.comm_error() || !c.is_mfc()) {
                        carrier_removed = true;
                        rtscan_running = false;
                        al.0.lock().unwrap().active = false;
                        emit(Event::Warn("Film carrier removed — auto-finishing current scan…".into()));
                        break GateChoice::CarrierRemoved;
                    }
                    // Detect stage pull-out or firmware auto-abort back to root state 1
                    let stage_ok = s.latest_carrier().map_or(false, |c| c.mfc_scan_ready());
                    if rtscan_running && (!stage_ok || saw_root_reset) {
                        rtscan_running = false;
                        saw_root_reset = false;
                        emit(Event::FrameAlignRequired {
                            reason: "MFC-10AR sliding stage pulled out — push stage back in to resume live gate…".into(),
                            auto_failed: false,
                        });
                    } else if !rtscan_running && stage_ok {
                        if let Some(c2) = s.latest_carrier() {
                            cur_carrier = c2;
                            if let Some(dm) = cur_carrier.mfc_scan_mask() {
                                eff_cfg.mask = dm;
                            }
                            if last_notified_mfc_raw != Some(cur_carrier.mfc_mask_raw()) {
                                s.sk_notice_mask(eff_cfg.mask)?;
                                last_notified_mfc_raw = Some(cur_carrier.mfc_mask_raw());
                            }
                        }
                        s.rtscan_start(&eff_cfg)?;
                        rtscan_running = true;
                        rtscan_started_at = std::time::Instant::now();
                        saw_non_idle_state = false;
                        saw_root_reset = false;
                        emit(Event::FrameAlignRequired {
                            reason: format!(
                                "MFC-10AR ({}) — Position Frame F{next_frame:02} in the gate, then press Enter / Capture (or Finish Roll when done).",
                                cur_carrier.mfc_mask_name()
                            ),
                            auto_failed: false,
                        });
                    }
                    if rtscan_running && last_poll.elapsed() >= std::time::Duration::from_millis(150) {
                        if let Ok(Some(bytes)) = s.get_rtscan_and_pull() {
                            if let Some(frame) = RtScanFrame::from_dtm_bytes_for_mask(&bytes, eff_cfg.mask) {
                                al.0.lock().unwrap().latest_frame = Some(frame.clone());
                                emit(Event::RtScan { frame });
                            }
                        }
                        last_poll = std::time::Instant::now();
                    }
                };
                al.0.lock().unwrap().active = false;
                picked
            } else {
                let _ = s.get_rtscan_and_pull();
                GateChoice::Capture
            };

            if rtscan_running {
                let _ = s.rtscan_stop();
            }
            match choice {
                GateChoice::Finish => {
                    let _ = s.eject();
                    break;
                }
                GateChoice::Cancel => {
                    let _ = s.eject();
                    cancelled = true;
                    break;
                }
                GateChoice::CarrierRemoved => {
                    break;
                }
                GateChoice::Capture => {}
            }

            // 2b. FRAME_DECISION 0x311d: on PPC25, CyMan 0x3408 returns koma_num=1 so Gsgb_FirstKomaID
            // (0x1EDA82) changes from sentinel 100 -> 1 before PRESCAN_EXECUTION 0x310c.
            emit(Event::Step(format!("MFC-10AR: locking frame F{next_frame:02} (FRAME_DECISION 0x311d)")));
            s.frame_decision()?;

            // 3. Single-frame prescan (0x310C: m0_3 -> m0_4, delivers 1 0xB10E with film_end=1).
            emit(Event::Step(format!("MFC-10AR: prescanning frame F{next_frame:02} (0x310c)")));
            let mut captured_prescan: Option<(Frame10, crate::expcorr::PrescanSignature)> = None;
            let n_pre = s.prescan_whole_roll_streaming(&eff_cfg, false, sh, emit, |_slot, _ind, pre, _e| {
                if let Some(mut img) = pre.decode_frame() {
                    if let Some(e) = pre.prescan_exp_rgb {
                        crate::expcorr::apply_prescan_exposure_offset(&mut img, e);
                    }
                    let sig = crate::expcorr::compute_fine_exposure(&img);
                    captured_prescan = Some((img, sig));
                }
            })?;
            if m.lock().unwrap().cancel {
                let _ = s.eject();
                cancelled = true;
                break;
            }
            if n_pre == 0 || captured_prescan.is_none() {
                let _ = s.eject();
                emit(Event::Warn(format!("MFC-10AR frame F{next_frame:02}: prescan returned no usable image; returning to live view")));
                continue;
            }
            let (pre_img, pre_sig) = captured_prescan.unwrap();
            accumulated_prescans.push(pre_img.clone());
            let roll_base = if eff_cfg.film == FilmType::ColorNeg {
                let refs: Vec<&Frame10> = accumulated_prescans.iter().collect();
                crate::render::RollBaseDensity::estimate_from_prescans_with_tables(
                    &refs,
                    true,
                    crate::render::DEFAULT_NEGA_COLOR_BOOST,
                    eff_cfg.unit_nega_input,
                    eff_cfg.frontier_tables.as_deref(),
                )
            } else {
                None
            };
            {
                let mut g = m.lock().unwrap();
                while g.frames.len() < next_frame as usize {
                    g.frames.push(FrameSlot {
                        state: FrameState::Pending,
                        adjust: Adjust::default(),
                        frontier: None,
                        outputs: vec![],
                        error: None,
                        prescan_sig: None,
                        frame_shift: 0,
                        center_offset_ccd: (0, 0),
                        xpan_geom: None,
                        fns_raw: None,
                        fns_label: None,
                    });
                }
                let slot = &mut g.frames[next_frame as usize - 1];
                slot.state = if auto_confirm_grade { FrameState::Queued } else { FrameState::Prescanned };
                slot.adjust = Adjust::default();
                slot.frontier = Some(eff_cfg.frontier);
                slot.prescan_sig = Some(pre_sig.clone());
                slot.frame_shift = 0;
                slot.center_offset_ccd = (0, 0);
                g.roll_base = roll_base;
                g.prescan_done = true;
            }
            emit(Event::Prescan { frame: next_frame, img: pre_img, fns_raw: None, fns_label: None });

            // 4. Wait for operator to grade & confirm (or pass) Frame F{next_frame}.
            let mut announced = false;
            let grade_step = loop {
                try_drain_exports(&rx_done, &mut in_flight, sh, &mut saved, emit)?;
                if s.poll_carrier_removed_nonblocking(emit).is_some()
                    || s.latest_carrier().map_or(false, |c| c.comm_error() || !c.is_mfc())
                {
                    carrier_removed = true;
                    emit(Event::Warn("Film carrier removed — auto-finishing current scan…".into()));
                    break None;
                }
                let mut g = m.lock().unwrap();
                if g.cancel {
                    cancelled = true;
                    break None;
                }
                let st = g.frames[next_frame as usize - 1].state;
                if st == FrameState::Queued {
                    g.waiting_for = None;
                    g.scanning = Some(next_frame);
                    g.frames[next_frame as usize - 1].state = FrameState::Scanning;
                    let slot = &g.frames[next_frame as usize - 1];
                    break Some((slot.adjust, slot.frontier, slot.prescan_sig.clone(), slot.center_offset_ccd));
                }
                if st == FrameState::Passed {
                    g.waiting_for = None;
                    g.frames[next_frame as usize - 1].state = FrameState::Skipped;
                    break None;
                }
                if !announced {
                    g.waiting_for = Some(next_frame);
                    announced = true;
                    drop(g);
                    emit(Event::Waiting { frame: next_frame });
                    let g2 = m.lock().unwrap();
                    let _ = cv.wait_timeout(g2, std::time::Duration::from_millis(200)).unwrap();
                } else {
                    let _ = cv.wait_timeout(g, std::time::Duration::from_millis(200)).unwrap();
                }
            };
            if carrier_removed {
                break;
            }
            if cancelled {
                let _ = s.eject();
                break;
            }
            let Some((adjust, slot_frontier, prescan_sig, center_off)) = grade_step else {
                emit(Event::Step(format!("MFC-10AR frame F{next_frame:02}: PASS (skipped)")));
                emit(Event::FramePassed { frame: next_frame });
                let _ = s.eject();
                let _ = s.settle(30);
                next_frame += 1;
                continue;
            };

            // 5. Optional AF (0x3106 frame=0) + Fine Scan (0x3110 firmware frame=1, shift=0).
            let lightexp = if eff_cfg.auto_lightexp {
                prescan_sig.as_ref().map(|sig| sig.lightexp).unwrap_or(crate::expcorr::FineExposure::ZERO)
            } else {
                crate::expcorr::FineExposure::ZERO
            };
            let eff_ir = if eff_cfg.film == FilmType::BwNeg { packed::IrScratchStrength::Off } else { eff_cfg.ir_scratch };
            let eff_res = eff_cfg.effective_resolution();
            let ccd_rect = eff_cfg.effective_ccd_rect_for_frame(center_off);
            let frame_ccd_dims = eff_cfg.payloads.get(&ec::FINESCAN_EXECUTION)
                .and_then(|p| finescan::ccd_dims_from_payload(p))
                .or_else(|| eff_cfg.s2_mode_init.then_some((ccd_rect.2 as usize, ccd_rect.3 as usize)));

            let run_af = match eff_af_mode {
                AfMode::Off => false,
                AfMode::EachFrame => true,
                AfMode::EachFilm => !mfc_af_done,
            };
            if run_af && eff_cfg.s2_mode_init {
                emit(Event::AfStatus { active: true, frame: next_frame });
                emit(Event::Step(format!(
                    "AF_EXECUTION 0x3106: auto-focusing MFC-10AR plane (frame=0, offset {:+.2} mm)",
                    eff_cfg.focus_offset_001mm as f32 * 0.01
                )));
                let af_res = s.af_execution_with_film_and_offset(0, eff_cfg.film.wire_mode(), eff_cfg.focus_offset_001mm);
                emit(Event::AfStatus { active: false, frame: next_frame });
                af_res?;
                mfc_af_done = true;
            }

            emit(Event::FineStart { frame: next_frame });
            emit(Event::Step(format!(
                "MFC-10AR fine scan frame F{next_frame:02} ({} / {} / mag {}%, Lightexp R={} G={} B={}, IR {})",
                eff_cfg.output_def.label(), eff_res.label(), eff_cfg.mag_rate_pct,
                lightexp.r, lightexp.g, lightexp.b, eff_ir.label()
            )));
            let r = s.finescan_with_rect(
                &eff_cfg,
                1,
                ccd_rect,
                lightexp,
                0,
                false,
                eff_cfg.focus_offset_001mm,
            )?;
            try_drain_exports(&rx_done, &mut in_flight, sh, &mut saved, emit)?;
            let blk = s.fetch_finescan(&r, &eff_cfg, frame_ccd_dims, 300_000)?;
            try_drain_exports(&rx_done, &mut in_flight, sh, &mut saved, emit)?;
            // Logical reset m0_4 -> m0_2 (instant no-op on MFC; turns scan LED off)
            let _ = s.eject();
            let _ = s.settle(30);

            let stem = output_stem(&goal_dir, &eff_cfg.roll, &date, next_frame, eff_cfg.format.ext());
            let mut frame_cfg = eff_cfg.clone();
            if let Some(fp) = slot_frontier { frame_cfg.frontier = fp; }
            let job = ExportJob {
                frame: next_frame,
                stem,
                cfg: frame_cfg,
                adjust,
                prescan_sig,
                lightexp,
                eff_ir,
                eff_res,
                roll_base,
                fns_label: None,
                roll_dx: None,
                payload: ExportJobPayload::Regular { blk },
            };
            if let Some(ref tx) = tx_job {
                if tx.send(job).is_err() {
                    return Err(Error::Io("MFC background export worker stopped unexpectedly".into()));
                }
                in_flight += 1;
            }
            next_frame += 1;
            if align.is_none() {
                break;
            }
        }
        Ok(())
    })();

    let _ = tx_job.take();
    let flush_res = flush_in_flight_exports(&rx_done, &mut in_flight, sh, &mut saved, emit);
    let _ = export_handle.join();
    if loop_res.is_err() && !carrier_removed && s.active_carrier_fault().is_none() && !s.carrier_link_error_seen() {
        let _ = s.eject();
        let _ = s.settle(30);
    }
    loop_res?;
    flush_res?;
    {
        let mut g = m.lock().unwrap();
        g.waiting_for = None;
        g.scanning = None;
        g.finished = true;
    }
    if !carrier_removed && (!cancelled || saved > 0) {
        emit(Event::Done { saved });
    }
    Ok(saved)
}

/// Non-interactive Quick scan (CLI): prescan forward, accept every frame as-is, fine-scan in
/// reverse order. The GUI drives `prescan_roll` / `confirm` / `fine_worker` itself.
#[cfg(feature = "export")]
pub fn quick_scan<T: Transport>(s: &mut Scanner<T>, cfg: &QuickScanConfig, emit: &mut dyn FnMut(Event)) -> Result<usize> {
    let sh = new_pipeline(cfg.frames);
    prescan_roll(s, cfg, &sh, emit)?;
    confirm_all(&sh);
    fine_worker(s, cfg, &sh, emit)
}
