//! Clean-room Frontier-style color, tone, scene light-weighting, Hyper-Tone, Hyper-Sharpness,
//! monotone, and orientation rendering engine (`IceScript.ini` / `FdiaSetup` / `FdiaPreference`
//! architectural equivalent).
//!
//! Pipeline order (matching Fujifilm Frontier S2 `IceScript.ini` [CODE]):
//! 1. **Input (`INPUT_MTX` + `INPUT_1DLUT_2`):** SP500 (`LUKE`) density-space 3x3 dye-crosstalk
//!    separation matrix + per-channel dye-gamma equalization (`DippA` space) [CODE NegaInput_RD3.prf].
//! 2. **Setup Analysis (`GRAY_BALANCE` + `UNDER_OVER` + `DENSITY` + `BLSL`):** Subsampled interior
//!    analysis with Frontier subject/light-weighting metering (`Normal`, `Cloudy`, `Backlight`,
//!    `Strobe`), optional skin-tone weighting, multi-zone neutral midtone/crossover AWB,
//!    over/under-exposure recovery, and film channel slope balance.
//! 3. **Fused 1D LUT Cascade (`CFdiaProfile::Cascade`):** Collapses `GRAY_BALANCE`, `UNDER_OVER`,
//!    `DENSITY`, `BLSL`, operator `DCMY` (`Adjust` C/M/Y/D keys), `CONTRAST_KEY` (`TonePreset` +
//!    independent Highlight/Shadow contrast), and `STDTONE` (Hurter-Driffield photographic paper
//!    S-curve) into one 4096-entry LUT per channel.
//! 4. **Image Intelligence — Hyper-Tone (`HYPER_TONE`):** Scale-invariant downsampled Gaussian
//!    luminance mask for halo-free local shadow lift & highlight recovery (auto or explicit).
//! 5. **Preference (`CHROMA` + `COLOR3D` + `MONOTONE`):** Saturation (`VividLevel -9..+9`),
//!    parametric Frontier paper color look (warm-peachy translucent skin rolloff, rich emerald
//!    foliage, clean neutral toe), and B&W / Sepia / custom-CMY monotone toning.
//! 6. **Image Intelligence — Hyper-Sharpness (`YMIX_HYPER_SHARP`):** Rolling 5-row luminance-only
//!    edge-adaptive sharpening with grain-suppression coring (`ryujo`) and resolution-scaled kernel
//!    so 241x384 prescans and 18 MP Mode 2 scans match in apparent sharpness.
//! 7. **Orientation (`ROTATE`):** Exact 0 / 90 CW / 180 / 270 CW rotation.
use std::sync::Arc;
use crate::frontier_tables::FrontierTables;
use crate::packed::Frame10;

#[cfg(test)]
std::thread_local! {
    static TEST_FORCE_SERIAL: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

std::thread_local! {
    static MAX_RENDER_THREADS_OVERRIDE: std::cell::Cell<Option<usize>> = const { std::cell::Cell::new(None) };
}

/// Return the effective thread budget for the current thread, honoring any active
/// [`with_max_render_threads`] cap.
pub fn effective_max_threads(default_cap: usize) -> usize {
    let avail = std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(1);
    let base = avail.min(default_cap.max(1));
    match MAX_RENDER_THREADS_OVERRIDE.with(|c| c.get()) {
        Some(lim) => lim.max(1).min(avail),
        None => base,
    }
}

/// Temporarily cap inner parallel image-processing thread count on the current thread.
/// Used by multi-frame batch exporters to avoid CPU oversubscription.
pub fn with_max_render_threads<R>(max_threads: usize, f: impl FnOnce() -> R) -> R {
    struct ResetGuard(Option<usize>);
    impl Drop for ResetGuard {
        fn drop(&mut self) {
            MAX_RENDER_THREADS_OVERRIDE.with(|c| c.set(self.0));
        }
    }
    let prev = MAX_RENDER_THREADS_OVERRIDE.with(|c| c.replace(Some(max_threads.max(1))));
    let _guard = ResetGuard(prev);
    f()
}

/// Choose a bounded worker thread count for data-parallel image passes.
/// Returns `1` for small images (e.g. prescans and unit tests) to avoid thread-spawn overhead.
fn parallel_thread_count(total_work: usize, min_work_per_thread: usize) -> usize {
    #[cfg(test)]
    if TEST_FORCE_SERIAL.with(|c| c.get()) {
        return 1;
    }
    let max_t = effective_max_threads(8);
    if max_t <= 1 || total_work < min_work_per_thread * 2 {
        1
    } else {
        (total_work / min_work_per_thread).clamp(1, max_t)
    }
}

/// Per-frame operator corrections, the legacy C / M / Y / D keys. Each is a continuous value in
/// -10.0..=10.0 (the legacy manual allows up to 20 colour and 50 density steps; the owner set the
/// range to ±10). Keyboard/button steps stay integer ±1, while linear UI sliders send fractional
/// values rounded to 0.01 clicks. Applied host-side only: no scanner request carries them (see
/// docs/SCAN_FLOW.md "Adjustments").
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Adjust { pub c: f32, pub m: f32, pub y: f32, pub d: f32 }

/// Legacy "Key Step Width Setup", negative master channel: C/M/Y 8, Dc/Dm/Dy 15 key units per click.
/// [DATA] SP500 condition setup manual and Param/imgp/corrch-sys.dat (reversal: 4 / 8).
pub const STEP_WIDTH_CMY: i32 = 8;
pub const STEP_WIDTH_D: i32 = 15;
pub const ADJUST_MIN: i8 = -10;
pub const ADJUST_MAX: i8 = 10;
pub const ADJUST_MIN_F32: f32 = -10.0;
pub const ADJUST_MAX_F32: f32 = 10.0;
/// FdiaSetup DCMY: one key unit = 10000/K 12-bit hub codes, K = 4296 on the negative hub. [CODE]
pub const DCMY_K_NEG: f32 = 4296.0;
/// Hub scale, negative: 512 codes per 1.0 D. [CODE formula, ESTIMATE-strong scale]
pub const HUB_CODES_PER_D: f32 = 512.0;
/// 10-bit scanner domain, Normal mode: Rela = 256 codes per 1.0 D (Hi: 384). [CODE initialisers; DATA]
pub const SCANNER_CODES_PER_D_NORMAL: f32 = 256.0;

#[inline]
fn clamp_adjust_f32(v: f32) -> f32 {
    if !v.is_finite() {
        return 0.0;
    }
    let clamped = v.clamp(ADJUST_MIN_F32, ADJUST_MAX_F32);
    let rounded = (clamped * 100.0).round() / 100.0;
    if rounded == 0.0 { 0.0 } else { rounded }
}

impl Adjust {
    pub fn new(c: i32, m: i32, y: i32, d: i32) -> Self {
        Self {
            c: c.clamp(ADJUST_MIN as i32, ADJUST_MAX as i32) as f32,
            m: m.clamp(ADJUST_MIN as i32, ADJUST_MAX as i32) as f32,
            y: y.clamp(ADJUST_MIN as i32, ADJUST_MAX as i32) as f32,
            d: d.clamp(ADJUST_MIN as i32, ADJUST_MAX as i32) as f32,
        }
    }
    pub fn from_f32(c: f32, m: f32, y: f32, d: f32) -> Self {
        Self {
            c: clamp_adjust_f32(c),
            m: clamp_adjust_f32(m),
            y: clamp_adjust_f32(y),
            d: clamp_adjust_f32(d),
        }
    }
    pub fn is_neutral(&self) -> bool {
        self.c == 0.0 && self.m == 0.0 && self.y == 0.0 && self.d == 0.0
    }
    /// Continuous key units per channel (R, G, B) = 8·(C, M, Y) + 15·D. [DATA step widths; ESTIMATE C→R, M→G, Y→B]
    pub fn key_units_rgb_f32(&self) -> [f32; 3] {
        let (sc, sd) = (STEP_WIDTH_CMY as f32, STEP_WIDTH_D as f32);
        [sc * self.c + sd * self.d, sc * self.m + sd * self.d, sc * self.y + sd * self.d]
    }
    /// Key units per channel (R, G, B) rounded to nearest integer for legacy API compatibility.
    pub fn key_units_rgb(&self) -> [i32; 3] {
        let k = self.key_units_rgb_f32();
        [k[0].round() as i32, k[1].round() as i32, k[2].round() as i32]
    }
    /// Offset added to the 12-bit negative hub code of each channel: −key·10000/4296 (negated for
    /// negatives [CODE FdiaSetup FUN_100048f0]). Hub: higher code = denser negative = brighter print.
    pub fn hub_offset_rgb(&self) -> [f32; 3] {
        let k = self.key_units_rgb_f32();
        [-k[0] * 10000.0 / DCMY_K_NEG, -k[1] * 10000.0 / DCMY_K_NEG, -k[2] * 10000.0 / DCMY_K_NEG]
    }
    /// The same offset expressed in 10-bit scanner codes (Normal mode, ×256/512).
    pub fn scanner_offset_rgb(&self) -> [f32; 3] {
        let h = self.hub_offset_rgb();
        let r = SCANNER_CODES_PER_D_NORMAL / HUB_CODES_PER_D;
        [h[0] * r, h[1] * r, h[2] * r]
    }
    /// Density change (D) of the hub code per channel; negative = darker print.
    pub fn density_rgb(&self) -> [f32; 3] {
        let h = self.hub_offset_rgb();
        [h[0] / HUB_CODES_PER_D, h[1] / HUB_CODES_PER_D, h[2] / HUB_CODES_PER_D]
    }
    /// Change one key by `delta` integer clicks (clamped). 0 = C, 1 = M, 2 = Y, 3 = D.
    pub fn bump(&mut self, key: usize, delta: i32) {
        let f = |v: f32| clamp_adjust_f32(v + delta as f32);
        match key { 0 => self.c = f(self.c), 1 => self.m = f(self.m), 2 => self.y = f(self.y), _ => self.d = f(self.d) }
    }
}

/// Frontier S2 Scene Correction / Light-Weighting Metering presets
/// (`IDD_SETSCENECORRECTION.csv` & `IDD_PORTCORRECT.csv`: `Normal / Cloudy / Back-light / Strobe`) [CODE].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SceneMode {
    /// Balanced interior + mild center weighting.
    #[default]
    Normal,
    /// Overcast/flat lighting: mild warmth, tighter dynamic range, midtone presence lift.
    Cloudy,
    /// Back-light Pref.: strong center/subject & skin-tone weighting, shadow lift, sky protection.
    Backlight,
    /// Strobe Pref.: protects bright close-range flash foregrounds while lifting dark backgrounds.
    Strobe,
}

impl SceneMode {
    pub fn parse(s: &str) -> Result<Self, String> {
        match s.trim().to_ascii_lowercase().as_str() {
            "normal" | "standard" | "std" => Ok(Self::Normal),
            "cloudy" | "overcast" => Ok(Self::Cloudy),
            "backlight" | "back-light" | "against" => Ok(Self::Backlight),
            "strobe" | "flash" | "vicinity" => Ok(Self::Strobe),
            other => Err(format!("unknown --scene '{other}' (expected normal|cloudy|backlight|strobe)")),
        }
    }
    pub fn as_str(&self) -> &'static str {
        match self { Self::Normal => "normal", Self::Cloudy => "cloudy", Self::Backlight => "backlight", Self::Strobe => "strobe" }
    }
}

/// Frontier S2 Tone Adjustment & Gradation presets (`IDD_IMAGE_CORRECT.csv`, `IDD_RPCORRECT.csv`) [CODE].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TonePreset {
    #[default]
    Standard,
    AllSoft,
    Soft,
    Hard,
    AllHard,
    HighlightSoft,
    HighlightHard,
    ShadowSoft,
    ShadowHard,
    /// Frontier RP Tone (punchy photographic print/reversal-like contrast).
    RpTone,
}

impl TonePreset {
    pub fn parse(s: &str) -> Result<Self, String> {
        match s.trim().to_ascii_lowercase().as_str() {
            "standard" | "normal" | "std" => Ok(Self::Standard),
            "all-soft" | "allsoft" => Ok(Self::AllSoft),
            "soft" => Ok(Self::Soft),
            "hard" => Ok(Self::Hard),
            "all-hard" | "allhard" => Ok(Self::AllHard),
            "highlight-soft" | "hi-soft" | "hisoft" => Ok(Self::HighlightSoft),
            "highlight-hard" | "hi-hard" | "hihard" => Ok(Self::HighlightHard),
            "shadow-soft" | "sh-soft" | "shsoft" => Ok(Self::ShadowSoft),
            "shadow-hard" | "sh-hard" | "shhard" => Ok(Self::ShadowHard),
            "rp" | "rp-tone" | "rptone" => Ok(Self::RpTone),
            other => Err(format!(
                "unknown --tone '{other}' (expected standard|all-soft|soft|hard|all-hard|highlight-soft|highlight-hard|shadow-soft|shadow-hard|rp)"
            )),
        }
    }
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Standard => "standard",
            Self::AllSoft => "all-soft",
            Self::Soft => "soft",
            Self::Hard => "hard",
            Self::AllHard => "all-hard",
            Self::HighlightSoft => "highlight-soft",
            Self::HighlightHard => "highlight-hard",
            Self::ShadowSoft => "shadow-soft",
            Self::ShadowHard => "shadow-hard",
            Self::RpTone => "rp-tone",
        }
    }
    /// Returns `(shadow_contrast, mid_contrast, highlight_contrast)` offsets.
    fn deltas(&self) -> (f32, f32, f32) {
        match self {
            Self::Standard => (0.0, 0.0, 0.0),
            Self::AllSoft => (-0.30, -0.22, -0.30),
            Self::Soft => (-0.15, -0.12, -0.15),
            Self::Hard => (0.15, 0.14, 0.14),
            Self::AllHard => (0.30, 0.26, 0.26),
            Self::HighlightSoft => (0.0, 0.0, -0.32),
            Self::HighlightHard => (0.0, 0.0, 0.28),
            Self::ShadowSoft => (-0.32, 0.0, 0.0),
            Self::ShadowHard => (0.28, 0.0, 0.0),
            Self::RpTone => (0.18, 0.22, -0.10),
        }
    }
}

/// Fujifilm Image Intelligence Hyper-Tone local dynamic-range compression level [CODE].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum HypertoneLevel {
    /// Automatically engages mild-to-moderate local recovery only on high-contrast/flash/backlit frames.
    #[default]
    Auto,
    Off,
    Low,
    Normal,
    High,
}

impl HypertoneLevel {
    pub fn parse(s: &str) -> Result<Self, String> {
        match s.trim().to_ascii_lowercase().as_str() {
            "auto" => Ok(Self::Auto),
            "off" | "none" | "0" => Ok(Self::Off),
            "low" | "weak" | "1" => Ok(Self::Low),
            "normal" | "std" | "on" | "2" => Ok(Self::Normal),
            "high" | "strong" | "3" => Ok(Self::High),
            other => Err(format!("unknown --hypertone '{other}' (expected auto|off|low|normal|high)")),
        }
    }
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Off => "off",
            Self::Low => "low",
            Self::Normal => "normal",
            Self::High => "high",
        }
    }
}

/// Frontier S2 Over/Under Exposure Correction (`IDD_OVERCORRECT.csv` / `IDD_UNDERCORRECT.csv`) [CODE].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ExposureCorrection {
    Off,
    Low,
    #[default]
    Normal,
    High,
}

impl ExposureCorrection {
    pub fn parse(s: &str) -> Result<Self, String> {
        match s.trim().to_ascii_lowercase().as_str() {
            "off" | "none" | "0" => Ok(Self::Off),
            "low" | "weak" | "1" => Ok(Self::Low),
            "normal" | "std" | "2" => Ok(Self::Normal),
            "high" | "strong" | "3" => Ok(Self::High),
            other => Err(format!("unknown --over-under '{other}' (expected off|low|normal|high)")),
        }
    }
    fn weight(&self) -> f32 {
        match self { Self::Off => 0.0, Self::Low => 0.45, Self::Normal => 0.80, Self::High => 1.0 }
    }
}

/// Frontier `BLSL` film-stock channel balance & color palette flavor (`filmch-nega.dat` equivalent).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum FilmChannel {
    /// Strictly neutral C-41 baseline (no hue-specific Frontier paper palette sculpt).
    Standard,
    /// Classic Frontier-on-Fuji palette: luminous peachy skin, emerald-cyan foliage, clean neutral toe.
    #[default]
    Fuji,
    /// Warm Kodak-style C-41 look: golden highlights, rich amber reds, clean neutral shadows.
    Kodak,
    /// Reversal / Slide film positive response.
    Slide,
    /// Monochrome silver-gelatin response.
    Bw,
}

impl FilmChannel {
    pub fn parse(s: &str) -> Result<Self, String> {
        match s.trim().to_ascii_lowercase().as_str() {
            "standard" | "neutral" | "std" => Ok(Self::Standard),
            "fuji" | "frontier" | "c41" => Ok(Self::Fuji),
            "kodak" | "warm" => Ok(Self::Kodak),
            "slide" | "pos" | "reversal" => Ok(Self::Slide),
            "bw" | "mono" => Ok(Self::Bw),
            other => Err(format!("unknown --channel '{other}' (expected standard|fuji|kodak|slide|bw)")),
        }
    }
    pub fn as_str(&self) -> &'static str {
        match self { Self::Standard => "standard", Self::Fuji => "fuji", Self::Kodak => "kodak", Self::Slide => "slide", Self::Bw => "bw" }
    }
}

/// Frontier S2 Monotone / Sepia toning (`IDD_MONOTONESET.csv`) [CODE].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum MonotoneMode {
    #[default]
    Off,
    Bw,
    Sepia1,
    Sepia2,
    Custom { c: i8, m: i8, y: i8 },
}

impl MonotoneMode {
    pub fn parse(s: &str) -> Result<Self, String> {
        let lo = s.trim().to_ascii_lowercase();
        match lo.as_str() {
            "off" | "none" => Ok(Self::Off),
            "bw" | "b&w" | "mono" => Ok(Self::Bw),
            "sepia" | "sepia1" | "sepia-1" => Ok(Self::Sepia1),
            "sepia2" | "sepia-2" => Ok(Self::Sepia2),
            _ => {
                let parts: Vec<&str> = lo.split(',').collect();
                if parts.len() == 3 {
                    let c = parts[0].trim().parse::<i32>().map_err(|_| format!("invalid monotone C '{s}'"))?;
                    let m = parts[1].trim().parse::<i32>().map_err(|_| format!("invalid monotone M '{s}'"))?;
                    let y = parts[2].trim().parse::<i32>().map_err(|_| format!("invalid monotone Y '{s}'"))?;
                    Ok(Self::Custom { c: c.clamp(-99, 99) as i8, m: m.clamp(-99, 99) as i8, y: y.clamp(-99, 99) as i8 })
                } else {
                    Err(format!("unknown --monotone '{s}' (expected off|bw|sepia1|sepia2|C,M,Y)"))
                }
            }
        }
    }
    pub fn as_str(&self) -> String {
        match self {
            Self::Off => "off".into(),
            Self::Bw => "bw".into(),
            Self::Sepia1 => "sepia1".into(),
            Self::Sepia2 => "sepia2".into(),
            Self::Custom { c, m, y } => format!("custom({c},{m},{y})"),
        }
    }
}

/// Exact lossless output orientation (`IceScript` `ROTATE` stage) [CODE].
/// Defaults to `Rot90Cw` (horizontal landscape, matching the horizontal SP500 film transport).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Orientation {
    Rot0,
    #[default]
    Rot90Cw,
    Rot180,
    Rot270Cw,
}

impl Orientation {
    pub fn from_degrees(deg: i32) -> Result<Self, String> {
        let norm = ((deg % 360) + 360) % 360;
        match norm {
            0 => Ok(Self::Rot0),
            90 => Ok(Self::Rot90Cw),
            180 => Ok(Self::Rot180),
            270 => Ok(Self::Rot270Cw),
            _ => Err(format!("--rotate must be 0, 90, 180, or 270 (got {deg})")),
        }
    }
    pub fn degrees(&self) -> u16 {
        match self { Self::Rot0 => 0, Self::Rot90Cw => 90, Self::Rot180 => 180, Self::Rot270Cw => 270 }
    }
    pub fn output_dims(&self, w: usize, h: usize) -> (usize, usize) {
        match self { Self::Rot0 | Self::Rot180 => (w, h), Self::Rot90Cw | Self::Rot270Cw => (h, w) }
    }
}

/// Full Phase B Frontier operator control recipe (all host-side; identical on prescan & fine scan).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FrontierParams {
    /// Subject / light-weighting metering mode (`Normal`, `Cloudy`, `Backlight`, `Strobe`).
    pub scene: SceneMode,
    /// Tone curve preset (`Standard`, `AllSoft`, `HighlightSoft`, `ShadowHard`, `RpTone`, etc.).
    pub tone: TonePreset,
    /// Independent manual Highlight contrast / rolloff (`-10..=10`; negative = softer/recovered, positive = punchier).
    pub highlight: i8,
    /// Independent manual Shadow contrast / lift (`-10..=10`; negative = lifted/softer shadows, positive = deeper/crisp blacks).
    pub shadow: i8,
    /// Local dynamic-range compression (Fujifilm Image Intelligence Hyper-Tone).
    pub hypertone: HypertoneLevel,
    /// Luminance-only edge-adaptive Hyper-Sharpness (`-3..=3`, Frontier `Low3..Normal(0)..High3`; `-3` = off).
    pub sharpness: i8,
    /// Film-grain suppression deadzone for Hyper-Sharpness (`0..=3`, Frontier `sharpness_ryujo_level`).
    pub grain_suppress: u8,
    /// Color saturation / vividness (`-9..=9`, Frontier `VividLevel`).
    pub saturation: i8,
    /// Automatic over/under-exposure recovery (`Off`, `Low`, `Normal`, `High`).
    pub over_under: ExposureCorrection,
    /// High AWB mode (`Different Light Source: High` in Frontier Setup) for mixed tungsten/fluorescent scenes.
    pub awb_high: bool,
    /// Skin-tone weighting in auto-exposure and Frontier warm-peachy skin rolloff (`Hada`).
    pub skin_weight: bool,
    /// Frontier v4 per-channel `STDTONE` split-toning toggle ("Fuji Green" in UI, enabled by default):
    /// engages calibrated per-channel Richards curves for a subtle olive-green shadow toe, clean
    /// rosy-warm highlights, and richer yellow/blue separation. When `false`, uses shared-G `STDTONE`
    /// for a strictly neutral grey ramp while keeping `COLOR3D` and `OUTPUT_3DLUT` colors intact.
    pub green_shift: bool,
    /// Film channel balance & palette (`Fuji`, `Kodak`, `Standard`, `Slide`, `Bw`).
    pub film_channel: FilmChannel,
    /// Monotone / Sepia toning (`Off`, `Bw`, `Sepia1`, `Sepia2`, `Custom`).
    pub monotone: MonotoneMode,
    /// Output image rotation (`0 / 90 / 180 / 270` degrees clockwise).
    pub orientation: Orientation,
}

impl Default for FrontierParams {
    fn default() -> Self {
        Self {
            scene: SceneMode::Normal,
            tone: TonePreset::Standard,
            highlight: 0,
            shadow: 0,
            hypertone: HypertoneLevel::Auto,
            sharpness: 0,
            grain_suppress: 2,
            saturation: 0,
            over_under: ExposureCorrection::Normal,
            awb_high: false,
            skin_weight: true,
            green_shift: true,
            film_channel: FilmChannel::Fuji,
            monotone: MonotoneMode::Off,
            orientation: Orientation::Rot90Cw,
        }
    }
}

impl FrontierParams {
    /// Authentic Fujifilm Frontier S2 Standard defaults (Fuji channel palette, Auto Hyper-Tone,
    /// Frontier Normal grain-protected Hyper-Sharpness, skin-tone awareness, Over/Under Normal).
    pub fn frontier() -> Self { Self::default() }

    /// Strictly per-channel neutral mode (no cross-channel COLOR3D sculpt, Hyper-Tone off,
    /// Hyper-Sharpness off) so operator C/M/Y keys affect only their own channel bit-for-bit.
    pub fn neutral() -> Self {
        Self {
            scene: SceneMode::Normal,
            tone: TonePreset::Standard,
            highlight: 0,
            shadow: 0,
            hypertone: HypertoneLevel::Off,
            sharpness: -3,
            grain_suppress: 2,
            saturation: 0,
            over_under: ExposureCorrection::Off,
            awb_high: false,
            skin_weight: false,
            green_shift: false,
            film_channel: FilmChannel::Standard,
            monotone: MonotoneMode::Off,
            orientation: Orientation::Rot90Cw,
        }
    }

    pub fn clamped(mut self) -> Self {
        self.highlight = self.highlight.clamp(-10, 10);
        self.shadow = self.shadow.clamp(-10, 10);
        self.sharpness = self.sharpness.clamp(-3, 3);
        self.grain_suppress = self.grain_suppress.min(3);
        self.saturation = self.saturation.clamp(-9, 9);
        self
    }
}

pub trait Renderer {
    /// Returns RGB interleaved, 16-bit full range (in output orientation dimensions).
    fn render(&self, f: &Frame10) -> Vec<u16>;
    /// Returns `(out_w, out_h, rgb16)` accounting for any `90°`/`270°` orientation rotation.
    fn render_with_dims(&self, f: &Frame10) -> (usize, usize, Vec<u16>) {
        (f.w, f.h, self.render(f))
    }
    /// Like [`Self::render_with_dims`], computing AE/AWB/tone statistics from `stats_frame` while
    /// rendering pixels from `render_frame` (prevents exposure flicker during preview framing shifts).
    fn render_with_dims_using_stats(&self, _stats_frame: &Frame10, render_frame: &Frame10) -> (usize, usize, Vec<u16>) {
        self.render_with_dims(render_frame)
    }
    fn name(&self) -> String;
}

/// Roll-level clear film-base density and channel gamma balance, mirroring Frontier
/// `ScanMain::CalculateBaseDensity` (`0x45c180` / `0x45c410`, 1.0% clear-base percentile across
/// the roll) + `FdiaSetup` `BLSL` film-stock slope balance [CODE].
///
/// On color negative film, every frame on the roll shares the same physical orange mask + LED
/// clear base at fixed prescan exposure. Anchoring prescan rendering to `RollBaseDensity` prevents
/// per-frame color-dominant scenes (e.g. green foliage or blue sky) from mis-stretching individual
/// RGB channels and causing dark or off-color previews.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RollBaseDensity {
    /// Clear film-base density in 10-bit `DippA` space (`256 codes/D`) `(R, G, B)` at fixed prescan LED exposure.
    pub base_dippa: [f32; 3],
    /// Roll-wide relative channel contrast slope `(R, G, B)` normalized to mean = 1.0 (clamped `0.90..=1.10`).
    pub slope_ratio: [f32; 3],
    /// True when `base_dippa` was estimated from fixed-exposure prescans (anchoring prescan frames directly);
    /// false when derived from `FineKoryo`-compensated fine scans (where only `slope_ratio` applies).
    pub anchor_prescan_base: bool,
    /// Roll-wide interior mean in 10-bit `DippA` (`256 codes/D`), filtered for color-cast outliers
    /// (`FdiaSetup.dll` `FILM_END` `0x10047da4` / `0x10047f9c`).
    pub roll_mean_dippa: Option<[f32; 3]>,
    /// True when `base_dippa` was measured from the unexposed inter-frame clear-base strip.
    pub base_from_gap: bool,
    /// Count of valid prescan frames contributing to this roll estimate.
    pub frame_count: usize,
    /// Unclamped raw `FILM_END` regression slopes (1024-scaled, `[1024; 3]` when unused).
    pub film_end_raw_slopes: [i32; 3],
    /// Unclamped raw `FILM_END` regression intercepts relative to G (`[0; 3]` when unused).
    pub film_end_raw_offsets: [i32; 3],
}

impl RollBaseDensity {
    /// Convert clear film-base density to 12-bit `DippA` (`512 codes/D`).
    #[inline]
    pub(crate) fn base_dippa12(&self) -> [f32; 3] {
        [
            self.base_dippa[0] * 2.0,
            self.base_dippa[1] * 2.0,
            self.base_dippa[2] * 2.0,
        ]
    }

    /// Convert roll-wide interior mean to 12-bit `DippA` (`512 codes/D`), if available.
    #[inline]
    pub(crate) fn roll_mean_dippa12(&self) -> Option<[f32; 3]> {
        self.roll_mean_dippa
            .map(|m| [m[0] * 2.0, m[1] * 2.0, m[2] * 2.0])
    }

    /// Estimate roll clear film-base density and `FILM_END` outlier-filtered roll mean from one or more
    /// prescan frames (raw `241 x 384` full-gate frames or already-cropped frames) [CODE `CalculateBaseDensity`].
    pub fn estimate_from_prescans(frames: &[&Frame10], nega_profile: bool, color_boost: f32) -> Option<Self> {
        Self::estimate_from_prescans_with_profile(frames, nega_profile, color_boost, None)
    }

    /// Like [`Self::estimate_from_prescans`], applying a validated per-unit [`NegaInputProfile`]
    /// from the connected scanner's `Luke_U_idfile.bin` when provided.
    pub fn estimate_from_prescans_with_profile(
        frames: &[&Frame10],
        nega_profile: bool,
        color_boost: f32,
        profile: Option<NegaInputProfile>,
    ) -> Option<Self> {
        Self::estimate_from_prescans_with_tables(frames, nega_profile, color_boost, profile, None)
    }

    /// Like [`Self::estimate_from_prescans_with_profile`], using official Fuji `NegaRefParam.dat`
    /// `FILM_END` roll-mode regression tables when `tables` is provided.
    pub fn estimate_from_prescans_with_tables(
        frames: &[&Frame10],
        nega_profile: bool,
        color_boost: f32,
        profile: Option<NegaInputProfile>,
        tables: Option<&FrontierTables>,
    ) -> Option<Self> {
        let prof = profile.filter(|p| p.is_valid()).unwrap_or(NegaInputProfile::GENERIC);
        if frames.is_empty() {
            return None;
        }
        let mut hists_interior = [[0.0f64; 2048]; 3];
        let mut tot_interior = 0.0f64;
        let mut hists_gap = [[0.0f64; 2048]; 3];
        let mut tot_gap = 0.0f64;
        let mut frame_means: Vec<[f64; 3]> = Vec::new();
        let mut cov_sum = [0.0f64; 3];
        let mut cov_sq = [0.0f64; 3];
        let mut cov_cg = [0.0f64; 3];
        let mut cov_cnt = 0.0f64;
        let mut roll_pixels_12: Vec<[u16; 3]> = Vec::new();

        for &raw in frames {
            if raw.w < 16 || raw.h < 16 || raw.rgb.len() < raw.w * raw.h * 3 {
                continue;
            }
            // If this is a raw SP500 135 prescan (241x384 full or 241x212 half), sample the clear
            // inter-frame film-base strip just outside the top/bottom active gate.
            if raw.is_raw_135_prescan() {
                let (top_range, bot_range) = if raw.is_raw_135_half_prescan() {
                    (8..18, 194..204)
                } else {
                    (10..19, 364..374)
                };
                for y in top_range.chain(bot_range) {
                    let row = y * raw.w;
                    for x in 24..216 {
                        let i = (row + x) * 3;
                        let r0 = (raw.rgb[i] & 0x3ff) as f32;
                        let g0 = (raw.rgb[i + 1] & 0x3ff) as f32;
                        let b0 = (raw.rgb[i + 2] & 0x3ff) as f32;
                        // Clear unexposed C-41 film base sits roughly in 80..500 absolute 10-bit codes
                        // after applying 0xB10E dwCoeff ([0, +77, +127]); reject black carrier notches (< 28)
                        // and bright opaque carrier mask (> 560).
                        if r0 < 28.0 || g0 < 28.0 || b0 < 28.0 || r0 > 560.0 || g0 > 560.0 || b0 > 560.0 {
                            continue;
                        }
                        let dp = input_dippa_with(r0, g0, b0, nega_profile, color_boost, &prof);
                        for c in 0..3 {
                            let bin = dp[c].round().clamp(0.0, 2047.0) as usize;
                            hists_gap[c][bin] += 1.0;
                        }
                        tot_gap += 1.0;
                    }
                }
            }

            let active = raw.crop_135_prescan_active();
            let bx = (active.w / 25).max(1);
            let by = (active.h / 25).max(1);
            let step = ((active.w.max(active.h) / 180).max(1)).min(4);
            let mut f_sum = [0.0f64; 3];
            let mut f_cnt = 0.0f64;
            for y in (by..active.h.saturating_sub(by)).step_by(step) {
                let row = y * active.w;
                for x in (bx..active.w.saturating_sub(bx)).step_by(step) {
                    let i = (row + x) * 3;
                    let r0 = (active.rgb[i] & 0x3ff) as f32;
                    let g0 = (active.rgb[i + 1] & 0x3ff) as f32;
                    let b0 = (active.rgb[i + 2] & 0x3ff) as f32;
                    if (r0 < 22.0 && g0 < 22.0 && b0 < 22.0)
                        || (r0 > 840.0 && g0 > 840.0 && b0 > 840.0)
                        || r0 > 960.0
                        || g0 > 960.0
                        || b0 > 960.0
                    {
                        continue;
                    }
                    let dp = input_dippa_with(r0, g0, b0, nega_profile, color_boost, &prof);
                    let dp12 = [dp[0] * 2.0, dp[1] * 2.0, dp[2] * 2.0];
                    for c in 0..3 {
                        let bin = dp[c].round().clamp(0.0, 2047.0) as usize;
                        hists_interior[c][bin] += 1.0;
                        f_sum[c] += dp[c] as f64;
                        let v = dp12[c] as f64;
                        cov_sum[c] += v;
                        cov_sq[c] += v * v;
                        cov_cg[c] += v * dp12[1] as f64;
                    }
                    if tables.is_some() {
                        roll_pixels_12.push([
                            dp12[0].round().clamp(0.0, 4095.0) as u16,
                            dp12[1].round().clamp(0.0, 4095.0) as u16,
                            dp12[2].round().clamp(0.0, 4095.0) as u16,
                        ]);
                    }
                    cov_cnt += 1.0;
                    f_cnt += 1.0;
                    tot_interior += 1.0;
                }
            }
            if f_cnt >= 32.0 {
                frame_means.push([f_sum[0] / f_cnt, f_sum[1] / f_cnt, f_sum[2] / f_cnt]);
            }
        }

        if tot_interior < 64.0 {
            return None;
        }

        let base_from_gap = tot_gap >= 120.0;
        let mut base_dippa = [0.0f32; 3];
        let mut span = [1.0f32; 3];
        let mut clipped_channels = 0usize;
        for c in 0..3 {
            let p_int_lo = percentile_hist_f64(&hists_interior[c], tot_interior, 0.8);
            let p_int_hi = percentile_hist_f64(&hists_interior[c], tot_interior, 98.5);
            if p_int_lo <= 15.0 && p_int_hi <= 95.0 {
                clipped_channels += 1;
            }
            // Frontier `CalculateBaseDensity`: 1.0% clear-base floor in inter-frame strip when available,
            // blended conservatively with the roll-wide dark floor so base is never above true shadows.
            base_dippa[c] = if base_from_gap {
                let p_gap = percentile_hist_f64(&hists_gap[c], tot_gap, 10.0);
                p_gap.min(p_int_lo + 12.0).max(p_int_lo - 40.0)
            } else {
                p_int_lo
            };
            span[c] = (p_int_hi - base_dippa[c]).max(30.0);
        }
        // Reject uncalibrated/floored prescans (e.g. cold boot without `0x311a`) so they never
        // poison roll-level base density or color balance across the roll.
        if clipped_channels >= 2 {
            return None;
        }

        // Outlier-filtered roll interior mean mirroring `FdiaSetup.dll` `FILM_END` (`0x10047f9c`):
        // include frames whose `(G - R)` is within ±125 and `(B - G)` is within ±90 (10-bit `DippA`,
        // i.e. ±250 / ±180 in 12-bit `DippA`) of the roll median.
        let roll_mean_dippa = if !frame_means.is_empty() {
            let mut gr_vals: Vec<f64> = frame_means.iter().map(|m| m[1] - m[0]).collect();
            let mut bg_vals: Vec<f64> = frame_means.iter().map(|m| m[2] - m[1]).collect();
            gr_vals.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
            bg_vals.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
            let mid = gr_vals.len() / 2;
            let med_gr = if gr_vals.len() % 2 == 0 {
                0.5 * (gr_vals[mid - 1] + gr_vals[mid])
            } else {
                gr_vals[mid]
            };
            let med_bg = if bg_vals.len() % 2 == 0 {
                0.5 * (bg_vals[mid - 1] + bg_vals[mid])
            } else {
                bg_vals[mid]
            };

            let mut acc = [0.0f64; 3];
            let mut kept = 0usize;
            for m in &frame_means {
                let d_gr = (m[1] - m[0] - med_gr).abs();
                let d_bg = (m[2] - m[1] - med_bg).abs();
                if d_gr <= 125.0 && d_bg <= 90.0 {
                    acc[0] += m[0];
                    acc[1] += m[1];
                    acc[2] += m[2];
                    kept += 1;
                }
            }
            if kept == 0 {
                for m in &frame_means {
                    acc[0] += m[0];
                    acc[1] += m[1];
                    acc[2] += m[2];
                }
                kept = frame_means.len();
            }
            let inv = 1.0 / kept as f64;
            Some([(acc[0] * inv) as f32, (acc[1] * inv) as f32, (acc[2] * inv) as f32])
        } else {
            None
        };

        // Clean-room Frontier `FILM_END` pairwise weighted least-squares per-channel dye-gamma slope
        // (`FdiaSetup.dll 0x10048832..0x10049617`, `NegaRefParam.dat @0x20..0x2b` and frame-count ramp `@0x4a`):
        // Equalize R and B slopes to G using roll-wide interior covariance, clamped to R ∈ [0.85..1.10],
        // G = 1.0, B ∈ [0.90..1.15] and ramped 0% (N=1) -> 50% (N=6) -> 100% (N>=11).
        let _ = span;
        let frame_wt = ((frame_means.len() as i32 - 1).clamp(0, 10) as f32) * 0.1;
        let mut film_end_raw_slopes = [1024i32; 3];
        let mut film_end_raw_offsets = [0i32; 3];
        let slope_ratio = if let (Some(t), Some(rm)) = (tables, roll_mean_dippa) {
            if frame_means.len() >= 2 && !roll_pixels_12.is_empty() {
                let fe_roll = crate::frontier_setup::compute_film_end_roll(
                    &roll_pixels_12,
                    [rm[0] as f64 * 2.0, rm[1] as f64 * 2.0, rm[2] as f64 * 2.0],
                    [base_dippa[0] as f64 * 2.0, base_dippa[1] as f64 * 2.0, base_dippa[2] as f64 * 2.0],
                    frame_means.len(),
                    Some(t),
                );
                film_end_raw_slopes = fe_roll.raw_slopes_1024;
                film_end_raw_offsets = fe_roll.raw_offsets;
                fe_roll.slopes_f32
            } else {
                [1.0f32; 3]
            }
        } else if cov_cnt >= 64.0 && frame_wt > 0.0 {
            let inv_n = 1.0 / cov_cnt;
            let mr = cov_sum[0] * inv_n;
            let mg = cov_sum[1] * inv_n;
            let mb = cov_sum[2] * inv_n;
            let var_r = (cov_sq[0] * inv_n - mr * mr).max(0.0);
            let var_g = (cov_sq[1] * inv_n - mg * mg).max(0.0);
            let var_b = (cov_sq[2] * inv_n - mb * mb).max(0.0);
            let cov_rg = cov_cg[0] * inv_n - mr * mg;
            let cov_bg = cov_cg[2] * inv_n - mb * mg;
            // Unbiased symmetric RMA slope avoids attenuation/inversion under chroma variance.
            let raw_sr = if var_r > 25.0 && var_g > 25.0 && cov_rg > 0.0 {
                (var_g / var_r).sqrt() as f32
            } else {
                1.0
            };
            let raw_sb = if var_b > 25.0 && var_g > 25.0 && cov_bg > 0.0 {
                (var_g / var_b).sqrt() as f32
            } else {
                1.0
            };
            let max_r = 1.0 + frame_wt * (1.10 - 1.0);
            let min_r = 1.0 + frame_wt * (0.85 - 1.0);
            let max_b = 1.0 + frame_wt * (1.15 - 1.0);
            let min_b = 1.0 + frame_wt * (0.90 - 1.0);
            [raw_sr.clamp(min_r, max_r), 1.0, raw_sb.clamp(min_b, max_b)]
        } else {
            [1.0f32; 3]
        };

        Some(Self {
            base_dippa,
            slope_ratio,
            anchor_prescan_base: true,
            roll_mean_dippa,
            base_from_gap,
            frame_count: frame_means.len(),
            film_end_raw_slopes,
            film_end_raw_offsets,
        })
    }
}

#[derive(Debug, Clone)]
pub struct SimplePositive {
    pub invert: bool,
    pub lo_pct: f32,
    pub hi_pct: f32,
    pub gamma: f32,
    pub adjust: Adjust,
    /// Effective Hurter-Driffield photographic paper contrast steepness (`k`, ~4.8..5.6 for Frontier S2).
    /// `0.0` disables the Hurter-Driffield print curve and uses `t^(1/gamma)` directly.
    pub density_span: f32,
    /// Additional highlight-shoulder softness (`0.0` = standard Frontier Crystal Archive paper shoulder).
    pub shoulder_k: f32,
    /// Inverse-chroma-weighted neutral midtone balance strength (`0.0..=1.0`, negatives only).
    pub wb_strength: f32,
    /// Apply generic SP500 Nega FFPF density matrix (`INPUT_MTX` + `INPUT_1DLUT_2`) [CODE NegaInput_RD3.prf].
    pub nega_profile: bool,
    /// Per-unit or generic SP500 C-41 negative input profile (`INPUT_MTX` + `INPUT_1DLUT_2`).
    pub nega_input: NegaInputProfile,
    /// Apply clean-room SP500 Reversal (`ColorPos` / E-6 slide) dye-crosstalk matrix & physical log-density
    /// transmittance tone reproduction (`RevInput_RD3.prf` / `StatusM` -> `sRGB` architectural equivalent).
    pub rev_profile: bool,
    /// Mild density-space chroma separation before operator C/M/Y/D `Adjust` (`1.0` = neutral).
    pub color_boost: f32,
    /// Optional roll-level clear film-base calibration (`CalculateBaseDensity`).
    pub roll_base: Option<RollBaseDensity>,
    /// Phase B Frontier color, scene light-weighting, tone, Hyper-Tone, sharpness & orientation recipe.
    pub frontier: FrontierParams,
    /// Optional Frontier-style anti-aliased output sizing target before rotation (`None` = native 1:1).
    pub output_target: Option<OutputTarget>,
    /// Percentage of each border excluded from auto-exposure/AWB metering (`0..=25`, default `4`).
    /// Increased automatically for wide/Bobach Menu `0241` magnifications so black frame borders
    /// never skew exposure or white balance.
    pub border_inset_pct: u8,
    /// Optional official Frontier S2 lookup tables (`ColorData.dat`, `FS3D_PD2Srgb.prf`,
    /// `NegaRefParam.dat`, `NegaAeParam.dat`, `NegaAwbParam.dat`).
    pub frontier_tables: Option<Arc<FrontierTables>>,
}

/// Recommended metering border inset percentage for Menu `0241` print magnification (`50..=200%`).
pub fn border_inset_for_mag(mag_rate_pct: u16) -> u8 {
    if mag_rate_pct >= 98 {
        4
    } else if mag_rate_pct >= 92 {
        7
    } else {
        10
    }
}

/// Desired output sizing constraint applied after color rendering and before Hyper-Tone,
/// Hyper-Sharpness, and orientation rotation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OutputTarget {
    /// Fit long edge to `n` pixels preserving source aspect ratio (never upscaling past 1.20×).
    LongEdge(usize),
    /// Cover and symmetrically center-crop to exact `(short, long)` pixel dimensions
    /// oriented to match the source frame (never upscaling past 1.20×).
    Exact { short: usize, long: usize },
}

/// Exact SP500 (`LUKE`) `NegaInput_RD3.prf` `INPUT_MTX` (3x3 dye-crosstalk matrix in density space)
/// and `INPUT_1DLUT_2` (per-channel dye-gamma equalization) [CODE NegaInput_RD3.prf].
const SP500_NEGA_MTX: [[f32; 3]; 3] = [
    [ 1.082_308, -0.001_018,  0.023_330],
    [-0.038_482,  1.126_231, -0.033_277],
    [ 0.116_454, -0.082_564,  1.008_411],
];
const SP500_NEGA_GAIN: [f32; 3] = [1.108_398, 1.052_734, 0.892_578];

/// Per-scanner C-41 negative input profile (`INPUT_MTX` 3x3 dye-crosstalk matrix + `INPUT_1DLUT_2`
/// linear channel gain) decoded from `Luke_U_idfile.bin` or `NegaInput_RD3.prf`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct NegaInputProfile {
    pub mtx: [[f32; 3]; 3],
    pub gain: [f32; 3],
}

impl NegaInputProfile {
    /// Generic factory SP-500 (`LUKE`) `NegaInput_RD3.prf` baseline.
    pub const GENERIC: Self = Self {
        mtx: SP500_NEGA_MTX,
        gain: SP500_NEGA_GAIN,
    };

    /// Validate that all matrix and gain entries are finite and physically plausible for SP-500.
    pub fn is_valid(&self) -> bool {
        for i in 0..3 {
            if !self.gain[i].is_finite() || !(0.60..=1.50).contains(&self.gain[i]) {
                return false;
            }
            for j in 0..3 {
                let v = self.mtx[i][j];
                if !v.is_finite() {
                    return false;
                }
                if i == j {
                    if !(0.70..=1.40).contains(&v) {
                        return false;
                    }
                } else if !(-0.45..=0.45).contains(&v) {
                    return false;
                }
            }
        }
        true
    }
}

impl Default for NegaInputProfile {
    fn default() -> Self {
        Self::GENERIC
    }
}

/// Default density-space chroma separation for C-41 negatives (`1.0` = exact `NegaInput_RD3.prf`
/// `DippA` space; Frontier's signature chroma sculpting is performed downstream by per-channel
/// `STDTONE`, Stage 23 `COLOR3D`, and Stage 25 `OUTPUT_3DLUT`).
pub const DEFAULT_NEGA_COLOR_BOOST: f32 = 1.0;

/// Clean-room neutral-preserving reversal (E-6 slide) dye-crosstalk separation matrix
/// (row sums = 1.000 so pure grey remains bit-neutral; derived parametrically from SP500
/// reversal channel separation characteristics without copying proprietary LUT tables).
const SP500_REV_MTX: [[f32; 3]; 3] = [
    [ 1.071, -0.055, -0.016],
    [-0.007,  1.046, -0.039],
    [ 0.012, -0.154,  1.142],
];

/// Reversal keystep width ratio relative to negative master (`corrch-sys.dat` Rec 1: CMY 4 / D 8
/// vs Rec 0 negative CMY 8 / D 15 ≈ 0.52).
const REV_ADJUST_SCALE: f32 = 0.52;

impl SimplePositive {
    /// Strict per-channel negative renderer (C/M/Y keys stay bit-independent across channels).
    /// For full Frontier S2 Image Intelligence (Fuji palette, Auto Hyper-Tone, Hyper-Sharpness,
    /// skin-tone weighting), use `SimplePositive::for_frontier()` or `.with_frontier(FrontierParams::frontier())`.
    pub fn for_negative() -> Self {
        Self {
            invert: false,
            lo_pct: 0.35,
            hi_pct: 99.65,
            gamma: 2.2,
            adjust: Adjust::default(),
            density_span: 4.65,
            shoulder_k: 0.0,
            wb_strength: 0.55,
            nega_profile: true,
            nega_input: NegaInputProfile::GENERIC,
            rev_profile: false,
            color_boost: DEFAULT_NEGA_COLOR_BOOST,
            roll_base: None,
            frontier: FrontierParams::neutral(),
            output_target: None,
            border_inset_pct: 4,
            frontier_tables: None,
        }
    }
    /// Full Frontier S2 color/tone/Image Intelligence negative renderer.
    pub fn for_frontier() -> Self {
        Self::for_negative().with_frontier(FrontierParams::frontier())
    }
    /// Clean-room Frontier-style E-6 reversal (colour positive / slide) renderer:
    /// maps 10-bit log optical density (`256 codes/D`) through physical transparency transmittance
    /// with photographic dynamic-range compression and exact sRGB OETF, preserving authentic slide
    /// colour balance and deep shadows while excluding opaque black slide frame borders.
    pub fn for_positive() -> Self {
        let mut fp = FrontierParams::default();
        fp.film_channel = FilmChannel::Slide;
        fp.skin_weight = false;
        fp.green_shift = false;
        fp.over_under = ExposureCorrection::Low;
        Self {
            invert: true,
            lo_pct: 0.35,
            hi_pct: 99.65,
            gamma: 2.2,
            adjust: Adjust::default(),
            density_span: 2.80,
            shoulder_k: 0.0,
            wb_strength: 0.0,
            nega_profile: false,
            nega_input: NegaInputProfile::GENERIC,
            rev_profile: true,
            color_boost: 1.03,
            roll_base: None,
            frontier: fp,
            output_target: None,
            border_inset_pct: 4,
            frontier_tables: None,
        }
    }
    pub fn for_bw() -> Self {
        let mut s = Self::for_negative();
        s.frontier.film_channel = FilmChannel::Bw;
        s.frontier.monotone = MonotoneMode::Bw;
        s.frontier.skin_weight = false;
        s.wb_strength = 0.0;
        s.color_boost = 1.0;
        s
    }
    pub fn with_adjust(mut self, a: Adjust) -> Self { self.adjust = a; self }
    pub fn with_frontier(mut self, fp: FrontierParams) -> Self { self.frontier = fp.clamped(); self }
    pub fn with_roll_base(mut self, rb: Option<RollBaseDensity>) -> Self { self.roll_base = rb; self }
    pub fn with_nega_input(mut self, profile: Option<NegaInputProfile>) -> Self {
        if let Some(p) = profile.filter(|p| p.is_valid()) {
            self.nega_input = p;
        }
        self
    }
    pub fn with_output_target(mut self, target: Option<OutputTarget>) -> Self {
        self.output_target = target;
        self
    }
    pub fn with_output_long_edge(mut self, long_edge: Option<usize>) -> Self {
        self.output_target = long_edge.map(OutputTarget::LongEdge);
        self
    }

    /// Attach optional official Frontier S2 lookup tables loaded at runtime.
    pub fn with_frontier_tables(mut self, tables: Option<Arc<FrontierTables>>) -> Self {
        self.frontier_tables = tables;
        self
    }

    /// Load optional official Frontier S2 lookup tables from environment variables
    /// (`SP500_FRONTIER_DATA_DIR`, `SPEKTRAFILM_COLORDATA`, etc.).
    pub fn with_frontier_tables_from_env(mut self) -> Self {
        self.frontier_tables = FrontierTables::from_env();
        self
    }
    pub fn with_border_inset(mut self, pct: u8) -> Self {
        self.border_inset_pct = pct.min(25);
        self
    }
}

/// Per-channel Richards asymmetric Hurter-Driffield `STDTONE` parameters + 1 smooth Gaussian lower-mid knee
/// (`[pd_min, pd_max, k, x0, nu, g_amp, g_ctr, g_sigma]`) for C-41 negatives (`DippA` -> `EZ2PD`),
/// matching `ColorData.dat` Mode 0 to `1.98–3.50/1023` RMS with 0 monotonicity violations across `0..1023`.
/// Toe floor `0.0303` (`31/1023`) and highlight ceiling `0.9413` (`963/1023`) match Frontier exactly.
const FRONTIER_STDTONE_RICHARDS: [[f32; 8]; 3] = [
    [0.02858, 0.95313, 10.37002, 0.32091, 5.00000, 0.11841, 0.35200, 0.09224], // R (Cyan dye)
    [0.01551, 0.96566,  8.16793, 0.36595, 2.26561, 0.03475, 0.32379, 0.07794], // G (Magenta dye)
    [0.00000, 0.94495, 10.89209, 0.36669, 3.86746, 0.12000, 0.40687, 0.13507], // B (Yellow dye)
];

#[cfg(test)]
#[inline]
fn frontier_stdtone_pd_ch(ch: usize, t: f32, k_scale: f32, extra_shoulder: f32) -> f32 {
    const X_LO: f32 = 0.242;
    const X_HI: f32 = 0.808;
    let x = X_LO + (X_HI - X_LO) * t.clamp(0.0, 1.0);
    frontier_stdtone_pd_dippa10(ch, x * 1023.0, k_scale, extra_shoulder, true)
}

/// Evaluate clean-room Frontier `STDTONE` (`ColorData.dat` Mode 0 Richards H&D model) directly on
/// the 10-bit `DippA` domain (`0.0..=1023.0`) output by `RANGE_ADJ` (`0.875 * x + 64.0`) + `12TO10`.
/// No `X_LO..X_HI` remapping and no `0.55` blend hack: when `use_per_channel` is `true`, each channel
/// uses its own Richards curve (`100%` authentic Frontier `STDTONE`).
#[inline]
fn frontier_stdtone_pd_dippa10(
    ch: usize,
    dippa_10: f32,
    k_scale: f32,
    extra_shoulder: f32,
    use_per_channel: bool,
) -> f32 {
    let p = FRONTIER_STDTONE_RICHARDS[if use_per_channel { ch.min(2) } else { 1 }];
    let k = (p[2] * k_scale.clamp(0.55, 1.65)).clamp(4.5, 18.0);
    let x = (dippa_10 / 1023.0).clamp(0.0, 1.0);
    let mut pd = p[0] + (p[1] - p[0]) / (1.0 + (-k * (x - p[3])).exp()).powf(p[4]);
    let z = (x - p[6]) / p[7];
    if z.abs() < 6.0 {
        pd += p[5] * (-z * z).exp();
    }
    pd = if use_per_channel {
        // Enforce Frontier `STDTONE` Mode 0 shadow toe floor (`31/1023`) and highlight ceiling (`963/1023`)
        pd.clamp(0.0303, 0.9413)
    } else {
        pd.clamp(0.0, 1.0)
    };
    if extra_shoulder > 1e-4 && pd > 0.48 {
        let u = (pd - 0.48) / 0.52;
        let k_s = (1.0 / extra_shoulder.clamp(0.01, 2.0)).max(0.5);
        let u_soft = u * (1.0 + 1.0 / k_s) / (u + 1.0 / k_s);
        let blend = (extra_shoulder * 0.55).clamp(0.0, 0.75);
        pd = (0.48 + 0.52 * (u * (1.0 - blend) + u_soft * blend)).clamp(0.0, 1.0);
    }
    pd
}

/// Exact Frontier `BLSL` master balance offset (12-bit `DippA`, `512 codes/D`).
/// Verified via live `FdiaSetup.dll` oracle that default C-41 `BLSL` outputs `[0.0, 0.0, 0.0]`
/// once `FILM_END` slope and the refit `STDTONE` lower-mid knee are active.
const FRONTIER_BLSL_MASTER_BALANCE_12: [f32; 3] = [0.0, 0.0, 0.0];

/// Nominal C-41 neutral mid-grey offsets above clear film base in 12-bit `DippA` (`512 codes/D`),
/// matching `FdiaSetup.dll` `BLSL` (`0x10054fc4`) `[297, 321, 363]`.
const FRONTIER_NOMINAL_MID_ABOVE_BASE_12: [f32; 3] = [297.0, 321.0, 363.0];

/// Convert 10-bit SP-500 scanner codes (`256 codes/D`) to 12-bit `DippA` (`512 codes/D`)
/// via `NegaInput_RD3.prf` (`INPUT_MTX` + `INPUT_1DLUT_2`).
#[inline(always)]
fn input_dippa12_with(
    r0: f32,
    g0: f32,
    b0: f32,
    nega_profile: bool,
    color_boost: f32,
    prof: &NegaInputProfile,
) -> [f32; 3] {
    const SCALE: f32 = HUB_CODES_PER_D / SCANNER_CODES_PER_D_NORMAL;
    input_dippa_with(r0 * SCALE, g0 * SCALE, b0 * SCALE, nega_profile, color_boost, prof)
}

/// Clean-room Frontier `FILM_END` (`0x100483fa..0x10049617`) linear per-channel alignment:
/// `out[c] = slope[c] * x + offset[c]` using the roll's `0.7/0.3` prior + outlier-filtered roll mean
/// and weighted least-squares per-channel slope when available.
fn compute_film_end_transform_12(
    roll_base: Option<RollBaseDensity>,
    hists_dp12: &[[f64; 4096]; 3],
    tot: f64,
) -> ([f32; 3], [f32; 3], [f32; 3]) {
    if let Some(rb) = roll_base {
        let base12 = rb.base_dippa12();
        let slope = rb.slope_ratio;
        if rb.frame_count >= 2 && rb.film_end_raw_slopes != [1024, 1024, 1024] {
            // Official FdiaSetup.dll FUN_100494ac: evaluate raw regression at cur_mean, then
            // re-anchor the damped roll slope at cur_mean.
            let mut cur_mean = [512.0f32; 3];
            if tot > 0.0 {
                for c in 0..3 {
                    let mut sm = 0.0f64;
                    for (bin, &cnt) in hists_dp12[c].iter().enumerate() {
                        sm += bin as f64 * cnt;
                    }
                    cur_mean[c] = (sm / tot) as f32;
                }
            }
            let mut off = [0.0f32; 3];
            for c in 0..3 {
                let mc = cur_mean[c];
                let raw_s = rb.film_end_raw_slopes[c] as f32 / 1024.0;
                let raw_o = rb.film_end_raw_offsets[c] as f32;
                off[c] = (mc * raw_s + raw_o) - mc * slope[c];
            }
            off[1] = 0.0;
            return (slope, off, base12);
        }
        let nom12 = [
            base12[0] + FRONTIER_NOMINAL_MID_ABOVE_BASE_12[0],
            base12[1] + FRONTIER_NOMINAL_MID_ABOVE_BASE_12[1],
            base12[2] + FRONTIER_NOMINAL_MID_ABOVE_BASE_12[2],
        ];
        // Exact FdiaSetup.dll 0.7 / 0.3 prior blend (0x10136c98 = 0.7, 0x10136ca0 = 0.3)
        let prior12 = if rb.base_from_gap || rb.frame_count >= 2 {
            [
                0.7 * base12[0] + 0.3 * nom12[0],
                0.7 * base12[1] + 0.3 * nom12[1],
                0.7 * base12[2] + 0.3 * nom12[2],
            ]
        } else {
            base12
        };
        let ref12 = if let Some(rm12) = rb.roll_mean_dippa12() {
            // Smooth Bayesian shrinkage toward `prior12` so small rolls retain base anchor stability
            // (`N=2 -> 0.67`, `N=6 -> 0.857`, `N>=19 -> 0.95`).
            let w_roll = match rb.frame_count {
                0 | 1 => 0.0,
                n => 1.0 - (1.0 / (n as f32 + 1.0)).clamp(0.05, 0.33),
            };
            if w_roll > 0.0 {
                [
                    prior12[0] * (1.0 - w_roll) + rm12[0] * w_roll,
                    prior12[1] * (1.0 - w_roll) + rm12[1] * w_roll,
                    prior12[2] * (1.0 - w_roll) + rm12[2] * w_roll,
                ]
            } else {
                prior12
            }
        } else {
            prior12
        };
        let off = [
            ref12[1] - slope[0] * ref12[0],
            ref12[1] - slope[1] * ref12[1],
            ref12[1] - slope[2] * ref12[2],
        ];
        (slope, off, base12)
    } else {
        let mut base12 = [0.0f32; 3];
        let mut mid12 = [0.0f32; 3];
        for c in 0..3 {
            let lo = percentile_hist_f64(&hists_dp12[c], tot, 0.8);
            let hi = percentile_hist_f64(&hists_dp12[c], tot, 99.2);
            base12[c] = lo;
            mid12[c] = 0.5 * (lo + hi);
        }
        ([1.0, 1.0, 1.0], [mid12[1] - mid12[0], 0.0, mid12[1] - mid12[2]], base12)
    }
}

/// Apply the 4 exact Frontier `NegaAwb` physical damping & color-failure guards (`FdiaSetup.dll 0x1004e768`)
/// to a green-anchored additive shift `(raw_dr, raw_db)` in 12-bit `DippA` (`512 codes/D`).
#[inline]
fn apply_nega_awb_guards(
    raw_dr: f32,
    raw_db: f32,
    exp_above_base: f32,
    eff_gain: f32,
    lim: f32,
) -> [f32; 3] {
    let g_under = if exp_above_base < 230.4 {
        (exp_above_base / 230.4).clamp(0.0, 1.0)
    } else {
        1.0
    };
    let g_over = if exp_above_base > 588.8 {
        (1.92 - 0.001_562_5 * exp_above_base).clamp(0.0, 1.0)
    } else {
        1.0
    };
    let d_r = raw_dr * eff_gain;
    let d_b = raw_db * eff_gain;
    let g_cap = if raw_dr.abs() >= 200.0 || raw_db.abs() >= 200.0 || d_r.abs() >= 200.0 || d_b.abs() >= 200.0 {
        0.0
    } else {
        1.0
    };
    let g_quad = if d_r < 0.0 && d_b < 0.0 {
        let dist = (0.866_025_404 * d_r).hypot(d_b - 0.5 * d_r);
        if dist < 50.0 {
            1.0
        } else if dist >= 100.0 {
            0.0
        } else {
            2.0 - 0.02 * dist
        }
    } else {
        1.0
    };
    let g_all = g_under * g_over * g_cap * g_quad;
    [
        (d_r * g_all).clamp(-lim, lim),
        0.0,
        (d_b * g_all).clamp(-lim, lim),
    ]
}

/// Clean-room Frontier `UNDER_OVER` (`0x1005316c` / `NegaRefParam.dat +0x008a`) emulsion toe/shoulder
/// linearization in 12-bit `DippA` (`512 codes/D`).
/// - Normal range `[256.0..=1280.0]` (`2.0 D` wide): exact linear `y = x + 252.0` (slope `1.000`).
/// - Severe underexposure toe (`x < 256.0`): C¹ monotonic cubic Hermite expansion.
/// - Severe overexposure shoulder (`x > 1280.0`): C¹ monotonic smooth expansion up to `4095.0`.
#[inline]
fn under_over_dippa12(x: f32, ou_w: f32) -> f32 {
    let y_lin = x + 252.0;
    if ou_w <= 0.0 {
        return y_lin;
    }
    let y_full = if x < 256.0 {
        if x <= 0.0 {
            0.0
        } else {
            let u = x * (1.0 / 256.0);
            let u2 = u * u;
            let u3 = u2 * u;
            // p0 = 0, m0 = 2.65 * 256, p1 = 508, m1 = 1.0 * 256
            let m0 = 2.65 * 256.0;
            let p1 = 508.0;
            let m1 = 256.0;
            (u3 - 2.0 * u2 + u) * m0 + (-2.0 * u3 + 3.0 * u2) * p1 + (u3 - u2) * m1
        }
    } else if x <= 1280.0 {
        y_lin
    } else {
        let dx = x - 1280.0;
        (1532.0 + dx + 1.04 * (dx - 160.0 * (1.0 - (-dx * (1.0 / 160.0)).exp()))).min(4095.0)
    };
    y_lin + ou_w * (y_full - y_lin)
}

/// Apply `UNDER_OVER` with exact `FdiaSetup.dll` (`0x100536b1..0x1005371b`) `BaseDensity_G`-relative
/// offset: `out = under_over_dippa12(x + 128.0 - base_g, ou_w)`.
#[inline]
fn under_over_dippa12_for_base(x: f32, base_g: f32, ou_w: f32) -> f32 {
    under_over_dippa12_for_base_with_tables(x, base_g, ou_w, None)
}

#[inline]
fn under_over_dippa12_for_base_with_tables(
    x: f32,
    base_g: f32,
    ou_w: f32,
    tables: Option<&FrontierTables>,
) -> f32 {
    let shift = 128.0 - base_g.clamp(128.0, 500.0);
    let xs = x + shift;
    if ou_w > 0.0 {
        if let Some(tbl) = tables.and_then(|t| t.under_over.as_deref()) {
            let y_lin = xs + 252.0;
            let xc = xs.clamp(0.0, 4095.0);
            let i0 = xc.floor() as usize;
            let i1 = (i0 + 1).min(4095);
            let frac = xc - i0 as f32;
            let y_full = tbl[i0] as f32 + (tbl[i1] as f32 - tbl[i0] as f32) * frac;
            return y_lin + ou_w * (y_full - y_lin);
        }
    }
    under_over_dippa12(xs, ou_w)
}

/// Clean-room Frontier `CONTRAST` (`0x100551d8` / `NegaRefParam.dat +0x208a`) underexposure-only
/// contrast boost around pivot `512.0`:
/// - `1.000x` identity for normal/overexposed negatives (`>= 416` 12-bit codes above base),
///   ramping smoothly through `384 -> 1.063`, `352 -> 1.159`, `320 -> 1.275` to `1.333x` for
///   genuinely thin/underexposed negatives (`<= 288`).
/// - Multiplied by Frontier `0x100551d8`'s scene-contrast damping factor
///   `clamp(133 - 100 * extreme_pct / 15, 0, 100) / 100` so normal high-contrast daylight scenes
///   always stay at `1.000x`.
#[inline]
fn nega_under_contrast_gain(exp_above_base: f32, extreme_pct: f32, ou_w: f32) -> f32 {
    let raw_gain = if exp_above_base >= 416.0 {
        1.0
    } else if exp_above_base <= 288.0 {
        1.333
    } else if exp_above_base <= 320.0 {
        1.333 - (1.333 - 1.275) * (exp_above_base - 288.0) / 32.0
    } else if exp_above_base <= 352.0 {
        1.275 - (1.275 - 1.159) * (exp_above_base - 320.0) / 32.0
    } else if exp_above_base <= 384.0 {
        1.159 - (1.159 - 1.063) * (exp_above_base - 352.0) / 32.0
    } else {
        1.063 - (1.063 - 1.000) * (exp_above_base - 384.0) / 32.0
    };
    let damp = ((133.0 - (100.0 * extreme_pct.max(0.0)) / 15.0) / 100.0).clamp(0.0, 1.0);
    1.0 + ou_w * damp * (raw_gain - 1.0)
}

/// Clean-room Frontier `NegaAe` spatial position weight (`0` at border, `100` across inner 20%..80%).
#[inline]
fn nega_ae_pos_weight(u: f32) -> f32 {
    let m = u.min(1.0 - u);
    if m >= 0.40 {
        100.0
    } else {
        let t = m * 2.5;
        100.0 * t * t
    }
}

/// Clean-room Frontier `NegaAe` color-cluster area suppression weight (`pct_x100 = 10000 * count / n`).
#[inline]
fn nega_ae_area_weight(pct_x100: f32) -> f32 {
    if pct_x100 <= 100.0 {
        pct_x100
    } else if pct_x100 >= 300.0 {
        160.0
    } else {
        let t = (pct_x100 - 100.0) * (1.0 / 200.0);
        100.0 + 60.0 * (2.0 * t - t * t)
    }
}

#[inline]
fn hist_pct_u32(h: &[u32; 4096], tot: u32, q: f32) -> f32 {
    let target = tot as f64 * q as f64;
    let mut acc = 0.0f64;
    for (i, &c) in h.iter().enumerate() {
        acc += c as f64;
        if acc >= target {
            return i as f32;
        }
    }
    4095.0
}

#[inline]
fn hist_tail_mean_lo_u32(h: &[u32; 4096], tot: u32, frac: f32) -> f32 {
    let need = ((tot as f64 * frac as f64) as u32).max(1);
    let mut acc = 0u32;
    let mut sum = 0.0f64;
    for (i, &c) in h.iter().enumerate() {
        if c == 0 {
            continue;
        }
        let take = c.min(need - acc);
        sum += take as f64 * i as f64;
        acc += take;
        if acc >= need {
            break;
        }
    }
    (sum / acc.max(1) as f64) as f32
}

#[inline]
fn hist_tail_mean_hi_u32(h: &[u32; 4096], tot: u32, frac: f32) -> f32 {
    let need = ((tot as f64 * frac as f64) as u32).max(1);
    let mut acc = 0u32;
    let mut sum = 0.0f64;
    for (i, &c) in h.iter().enumerate().rev() {
        if c == 0 {
            continue;
        }
        let take = c.min(need - acc);
        sum += take as f64 * i as f64;
        acc += take;
        if acc >= need {
            break;
        }
    }
    (sum / acc.max(1) as f64) as f32
}

/// Clean-room Frontier `NegaAe` (`DENSITY`) per-frame exposure estimator on post-(`FILM_END + GRAY_BALANCE + UNDER_OVER`)
/// pixels, using area-suppressed 8×8×8 RGB color-cube clustering, an achromatic background mask with
/// max-weighted `(min + 3*mid + 6*max) / 10` luminance, 12% RGB tail statistics, zone fractions, and
/// resolution-invariant edge density. Validated by 10-roll strict LORO-CV (`N=121`).
#[allow(clippy::too_many_arguments)]
fn estimate_nega_ae_12(
    rgb: &[u16],
    w: usize,
    h: usize,
    inset_pct: usize,
    filter_carrier: bool,
    is_carrier_px: impl Fn(f32, f32, f32) -> bool,
    nega_profile: bool,
    color_boost: f32,
    nega_input: &NegaInputProfile,
    fe_slope: [f32; 3],
    pre_shift: [f32; 3],
    base_uo_g: f32,
    ou_w: f32,
) -> Option<(f32, f32)> {
    let ae_inset = if w >= 100 && h >= 100 {
        inset_pct.clamp(5, 25)
    } else {
        0
    };
    let x0 = w * ae_inset / 100;
    let y0 = h * ae_inset / 100;
    let x1 = w - x0;
    let y1 = h - y0;
    if x1 <= x0 || y1 <= y0 {
        return None;
    }
    let ae_step = ((w.max(h) as f32) / 356.0).round().max(1.0) as usize;
    let cw = (x1 - x0).div_ceil(ae_step);
    let ch = (y1 - y0).div_ceil(ae_step);
    let n_grid = cw * ch;

    let mut r_buf = vec![0u16; n_grid];
    let mut g_buf = vec![0u16; n_grid];
    let mut b_buf = vec![0u16; n_grid];
    let mut l_buf = vec![0u16; n_grid];
    let mut lm_buf = vec![0u16; n_grid];
    let mut valid = vec![0u8; n_grid];
    let mut hist_l = [0u32; 4096];
    let mut hist_r = [0u32; 4096];
    let mut hist_g = [0u32; 4096];
    let mut hist_b = [0u32; 4096];
    let mut sum_l = 0.0f64;
    let mut n_valid = 0u32;

    for gy in 0..ch {
        let y = y0 + gy * ae_step;
        let row = y * w;
        let g_row = gy * cw;
        for gx in 0..cw {
            let x = x0 + gx * ae_step;
            let idx = (row + x) * 3;
            let r0 = (rgb[idx] & 0x3ff) as f32;
            let g0 = (rgb[idx + 1] & 0x3ff) as f32;
            let b0 = (rgb[idx + 2] & 0x3ff) as f32;
            if filter_carrier && is_carrier_px(r0, g0, b0) {
                continue;
            }
            let dp12 = input_dippa12_with(r0, g0, b0, nega_profile, color_boost, nega_input);
            let r = under_over_dippa12_for_base(dp12[0] * fe_slope[0] + pre_shift[0], base_uo_g, ou_w)
                .round()
                .clamp(0.0, 4095.0) as u16;
            let g = under_over_dippa12_for_base(dp12[1] * fe_slope[1] + pre_shift[1], base_uo_g, ou_w)
                .round()
                .clamp(0.0, 4095.0) as u16;
            let b = under_over_dippa12_for_base(dp12[2] * fe_slope[2] + pre_shift[2], base_uo_g, ou_w)
                .round()
                .clamp(0.0, 4095.0) as u16;
            let l = ((r as u32 + g as u32 + b as u32) / 3) as u16;
            let mut s = [r as u32, g as u32, b as u32];
            if s[0] > s[1] { s.swap(0, 1); }
            if s[1] > s[2] { s.swap(1, 2); }
            if s[0] > s[1] { s.swap(0, 1); }
            let lm = ((s[0] + 3 * s[1] + 6 * s[2]) / 10) as u16;

            let gi = g_row + gx;
            r_buf[gi] = r;
            g_buf[gi] = g;
            b_buf[gi] = b;
            l_buf[gi] = l;
            lm_buf[gi] = lm;
            valid[gi] = 1;
            hist_l[l as usize] += 1;
            hist_r[r as usize] += 1;
            hist_g[g as usize] += 1;
            hist_b[b as usize] += 1;
            sum_l += l as f64;
            n_valid += 1;
        }
    }

    if n_valid < 64 {
        return None;
    }

    let d_mean = (sum_l / n_valid as f64) as f32;
    let d_min = hist_pct_u32(&hist_l, n_valid, 0.01);
    let d_max = hist_pct_u32(&hist_l, n_valid, 0.99);
    if d_max - d_min < 40.0 {
        return Some((d_mean, 0.0));
    }
    let d_span = (d_max - d_min).max(1.0);

    let r_lo = hist_pct_u32(&hist_r, n_valid, 0.01);
    let r_hi = hist_pct_u32(&hist_r, n_valid, 0.99);
    let g_lo = hist_pct_u32(&hist_g, n_valid, 0.01);
    let g_hi = hist_pct_u32(&hist_g, n_valid, 0.99);
    let b_lo = hist_pct_u32(&hist_b, n_valid, 0.01);
    let b_hi = hist_pct_u32(&hist_b, n_valid, 0.99);
    let rgb_hi_mean = (hist_tail_mean_hi_u32(&hist_r, n_valid, 0.12)
        + hist_tail_mean_hi_u32(&hist_g, n_valid, 0.12)
        + hist_tail_mean_hi_u32(&hist_b, n_valid, 0.12))
        / 3.0;
    let rgb_lo_mean = (hist_tail_mean_lo_u32(&hist_r, n_valid, 0.12)
        + hist_tail_mean_lo_u32(&hist_g, n_valid, 0.12)
        + hist_tail_mean_lo_u32(&hist_b, n_valid, 0.12))
        / 3.0;

    let r_den = (r_hi - r_lo).max(1.0);
    let g_den = (g_hi - g_lo).max(1.0);
    let b_den = (b_hi - b_lo).max(1.0);
    let t30 = d_min + 0.3 * d_span;
    let t90 = d_min + 0.9 * d_span;

    let mut bin_cnt = [0u32; 512];
    let mut bin_lum = [0.0f64; 512];
    let mut bin_pw = [0.0f64; 512];
    let mut bin_cnt_m = [0u32; 512];
    let mut bin_lum_m = [0.0f64; 512];
    let mut bin_pw_m = [0.0f64; 512];
    let mut c20_sum = 0.0f64;
    let mut c20_cnt = 0u32;
    let mut c_lo30 = 0u32;
    let mut o_cnt = 0u32;
    let mut o_lo30 = 0u32;
    let mut nb_cnt = 0u32;
    let mut nb_hi90 = 0u32;
    let mut nb_lo30 = 0u32;
    let mut edge_sum = 0.0f64;
    let mut edge_cnt = 0u32;

    for gy in 0..ch {
        let py = nega_ae_pos_weight((gy as f32 + 0.5) / ch as f32);
        let in_cy = gy >= ch / 5 && gy < (4 * ch) / 5;
        let g_row = gy * cw;
        for gx in 0..cw {
            let gi = g_row + gx;
            if valid[gi] == 0 {
                continue;
            }
            let rf = r_buf[gi] as f32;
            let gf = g_buf[gi] as f32;
            let bf = b_buf[gi] as f32;
            let lf = l_buf[gi] as f32;

            let ln = 3000.0 * (lf - d_min) / d_span;
            let rp = (rf - d_min) * (1000.0 / 512.0);
            let gp = (gf - d_min) * (1000.0 / 512.0);
            let bp = (bf - d_min) * (1000.0 / 512.0);
            let c2 = (rp - gp) * (rp - gp) + (gp - bp) * (gp - bp) + (bp - rp) * (bp - rp);
            let is_bg = (c2 < 2500.0 && ln < 600.0) || (c2 < 10000.0 && ln > 2100.0);

            let pw = 0.5 * (py + nega_ae_pos_weight((gx as f32 + 0.5) / cw as f32));
            let br = ((8.0 * (rf - r_lo) / r_den) as i32).clamp(0, 7) as usize;
            let bg = ((8.0 * (gf - g_lo) / g_den) as i32).clamp(0, 7) as usize;
            let bb = ((8.0 * (bf - b_lo) / b_den) as i32).clamp(0, 7) as usize;
            let bi = (br << 6) | (bg << 3) | bb;

            bin_cnt[bi] += 1;
            bin_lum[bi] += lf as f64;
            bin_pw[bi] += pw as f64;

            if !is_bg {
                bin_cnt_m[bi] += 1;
                bin_lum_m[bi] += lm_buf[gi] as f64;
                bin_pw_m[bi] += pw as f64;
                nb_cnt += 1;
                if lf > t90 {
                    nb_hi90 += 1;
                }
                if lf <= t30 {
                    nb_lo30 += 1;
                }
            }

            if in_cy && gx >= cw / 5 && gx < (4 * cw) / 5 {
                c20_sum += lf as f64;
                c20_cnt += 1;
                if lf <= t30 {
                    c_lo30 += 1;
                }
            } else {
                o_cnt += 1;
                if lf <= t30 {
                    o_lo30 += 1;
                }
            }

            if gx + 1 < cw && valid[gi + 1] != 0 {
                let l_r = l_buf[gi + 1];
                if (l_buf[gi] as i32 - l_r as i32).abs() >= 20 {
                    edge_sum += 0.5 * (l_buf[gi] as f64 + l_r as f64);
                    edge_cnt += 1;
                }
            }
            if gy + 1 < ch && valid[gi + cw] != 0 {
                let l_d = l_buf[gi + cw];
                if (l_buf[gi] as i32 - l_d as i32).abs() >= 20 {
                    edge_sum += 0.5 * (l_buf[gi] as f64 + l_d as f64);
                    edge_cnt += 1;
                }
            }
        }
    }

    let mut w_tot = 0.0f64;
    let mut w_l = 0.0f64;
    let mut w_tot_m = 0.0f64;
    let mut w_lm = 0.0f64;
    let inv_nv = 10000.0 / n_valid as f32;
    for bi in 0..512 {
        if bin_cnt[bi] > 0 {
            let cnt = bin_cnt[bi] as f64;
            let bw = (bin_pw[bi] / cnt) * nega_ae_area_weight(bin_cnt[bi] as f32 * inv_nv) as f64;
            w_tot += bw;
            w_l += bw * (bin_lum[bi] / cnt);
        }
        if bin_cnt_m[bi] > 0 {
            let cnt = bin_cnt_m[bi] as f64;
            let bw = (bin_pw_m[bi] / cnt) * nega_ae_area_weight(bin_cnt_m[bi] as f32 * inv_nv) as f64;
            w_tot_m += bw;
            w_lm += bw * (bin_lum_m[bi] / cnt);
        }
    }

    let f01 = (if w_tot > 0.0 { (w_l / w_tot) as f32 } else { d_mean }) - d_mean;
    let f37 = (if w_tot_m > 0.0 { (w_lm / w_tot_m) as f32 } else { d_mean }) - d_mean;
    let f04 = d_max - d_mean;
    let f05 = 100.0 * (d_mean - d_min) / d_span;
    let f10 = rgb_hi_mean - rgb_lo_mean;
    let f11 = rgb_hi_mean - d_mean;
    let f13 = (if edge_cnt > 0 { (edge_sum / edge_cnt as f64) as f32 } else { d_mean }) - d_mean;
    let f16 = 100.0 * c_lo30 as f32 / c20_cnt.max(1) as f32;
    let f20 = 100.0 * o_lo30 as f32 / o_cnt.max(1) as f32;
    let f22 = (if c20_cnt > 0 { (c20_sum / c20_cnt as f64) as f32 } else { d_mean }) - d_mean;
    let f24 = if nb_cnt > 0 { 100.0 * nb_hi90 as f32 / nb_cnt as f32 } else { 0.0 };
    let f26 = if nb_cnt > 0 { 100.0 * nb_lo30 as f32 / nb_cnt as f32 } else { 0.0 };

    let delta = (5.12
        - 0.39 * f01
        + 0.80 * f37
        - 0.16 * f04
        - 0.74 * f05
        - 0.04 * f10
        + 0.20 * f11
        + 0.41 * f13
        + 0.45 * f16
        + 0.01 * f20
        + 0.36 * f22
        - 1.90 * f24
        - 0.02 * f26)
        .clamp(-175.0, 140.0);
    Some((d_mean, delta))
}

/// Apply `CONTRAST_KEY` (`TonePreset` + manual Highlight/Shadow) in 12-bit `DippA` around pivot `512.0`
/// over the active `[64.0..=960.0]` window; exact mathematical identity when all controls are zero.
#[inline]
fn apply_contrast_key_12(x: f32, sh_ctrl: f32, mid_ctrl: f32, hi_ctrl: f32) -> f32 {
    if sh_ctrl.abs() <= 1e-4 && mid_ctrl.abs() <= 1e-4 && hi_ctrl.abs() <= 1e-4 {
        return x;
    }
    if !(64.0..=960.0).contains(&x) {
        return x;
    }
    let u = (x - 64.0) * (1.0 / 896.0);
    64.0 + 896.0 * shape_tone_curve(u, sh_ctrl, mid_ctrl, hi_ctrl)
}

/// Clean-room continuous neutral-anchored smooth residual MLP (`3 -> 32 -> 32 -> 3`, `tanh`).
/// `out[c] = clamp(0, 1, N_c(inp[c]) + M_c(u, v, y) - M_c(0, 0, y))` where `u = r - g`, `v = b - g`,
/// `y = (r + g + b) / 3`, and `N_c` is an analytical 15-term cubic + 11 Gaussian RBF neutral curve.
struct ColorMlp32 {
    neut: [[f32; 15]; 3],
    w1: [[f32; 3]; 32],
    b1: [f32; 32],
    w2: [[f32; 32]; 32],
    b2: [f32; 32],
    w3: [[f32; 32]; 3],
}

const COLOR_MLP_NEUT_CENTERS: [f32; 11] = [
    0.04, 0.09, 0.14, 0.20, 0.27, 0.36, 0.47, 0.59, 0.71, 0.83, 0.94,
];
const COLOR_MLP_NEUT_INV_SIGMA: f32 = 1.0 / 0.065;

impl ColorMlp32 {
    #[inline]
    fn eval_neut(&self, c: usize, p: f32) -> f32 {
        let p = p.clamp(0.0, 1.0);
        let w = &self.neut[c];
        let mut s = w[0] + p * (w[1] + p * (w[2] + p * w[3]));
        for k in 0..11 {
            let d = (p - COLOR_MLP_NEUT_CENTERS[k]) * COLOR_MLP_NEUT_INV_SIGMA;
            s += w[4 + k] * (-d * d).exp();
        }
        s.clamp(0.0, 1.0)
    }

    #[inline]
    fn mlp_raw(&self, u: f32, v: f32, y2: f32) -> [f32; 3] {
        let mut h1 = [0.0f32; 32];
        for i in 0..32 {
            let wi = &self.w1[i];
            h1[i] = (wi[0] * u + wi[1] * v + wi[2] * y2 + self.b1[i]).tanh();
        }
        let mut h2 = [0.0f32; 32];
        for i in 0..32 {
            let wi = &self.w2[i];
            let mut z = self.b2[i];
            for j in 0..32 {
                z += wi[j] * h1[j];
            }
            h2[i] = z.tanh();
        }
        let mut out = [0.0f32; 3];
        for c in 0..3 {
            let wc = &self.w3[c];
            let mut z = 0.0f32;
            for j in 0..32 {
                z += wc[j] * h2[j];
            }
            out[c] = z;
        }
        out
    }

    #[inline]
    fn eval(&self, r: f32, g: f32, b: f32) -> [f32; 3] {
        let r = r.clamp(0.0, 1.0);
        let g = g.clamp(0.0, 1.0);
        let b = b.clamp(0.0, 1.0);
        let nr = self.eval_neut(0, r);
        let ng = self.eval_neut(1, g);
        let nb = self.eval_neut(2, b);
        let u = r - g;
        let v = b - g;
        if u.abs() < 1e-7 && v.abs() < 1e-7 {
            return [nr, ng, nb];
        }
        let y2 = 2.0 * ((r + g + b) * (1.0 / 3.0)) - 1.0;
        let s = self.mlp_raw(u, v, y2);
        let z = self.mlp_raw(0.0, 0.0, y2);
        [
            (nr + s[0] - z[0]).clamp(0.0, 1.0),
            (ng + s[1] - z[1]).clamp(0.0, 1.0),
            (nb + s[2] - z[2]).clamp(0.0, 1.0),
        ]
    }
}

/// Clean-room Stage 23 `COLOR3D` (`EZ2PD -> EZ2PD`) neutral-anchored smooth residual MLP fitted to
/// Frontier S2's C-41 Mode 0 look (`neut_RMS=2.41/1023`, `gamut_RMS=9.94/1023`, `mono_violations=0`).
const FRONTIER_COLOR3D_MLP: ColorMlp32 = ColorMlp32 {
    neut: [
        [0.02835, 0.80151, 0.75108, -0.58483, -0.03167, -0.04632, -0.02686, -0.06239, -0.04665, -0.03890, -0.01612, 0.01163, -0.01372, -0.00398, 0.02141],
        [0.01855, 0.71602, 0.96692, -0.70614, -0.01915, -0.04348, 0.01793, -0.07651, -0.02068, -0.02601, -0.00784, 0.01462, -0.00899, 0.00153, 0.02145],
        [0.00834, 0.58040, 1.31653, -0.91467, -0.00553, -0.04146, 0.03997, -0.04481, 0.01051, 0.00079, -0.00063, 0.00145, -0.00548, 0.00697, 0.02687],
    ],
    w1: [
        [-2.20366, -0.08585, -0.14629],
        [-1.84833, -1.55244, 2.18125],
        [0.00192, 0.00104, 0.00037],
        [0.03251, 0.05029, 0.07720],
        [0.00027, 0.00025, 0.00003],
        [-0.00017, -0.00023, 0.00035],
        [0.00220, 0.00167, 0.00036],
        [0.05346, 0.17886, 0.15267],
        [0.00165, 0.00142, 0.00028],
        [-0.00011, -0.00013, 0.00004],
        [-0.00123, -0.00089, -0.00017],
        [0.00580, -0.08877, -0.06691],
        [0.14832, -0.26119, -2.20192],
        [1.17478, -0.39597, 1.53602],
        [0.00020, 0.00038, -0.00013],
        [1.41806, -0.47799, 0.22508],
        [-0.08187, 2.01609, -2.33016],
        [-0.81519, 3.55870, 0.29166],
        [0.35668, 3.32592, 0.11047],
        [0.00019, 0.00024, -0.00106],
        [-1.29726, -1.81586, 1.48657],
        [3.05679, -2.79531, 1.02494],
        [0.00016, 0.00005, 0.00081],
        [0.00028, 0.00013, 0.00087],
        [0.43174, -2.31643, -1.08886],
        [0.00105, 0.00117, 0.00037],
        [2.61153, -2.51820, -1.34554],
        [0.00117, 0.00083, 0.00022],
        [1.83109, -0.42495, 1.62321],
        [3.87457, -0.79953, 0.07099],
        [1.96496, 2.57593, -0.07776],
        [-1.06827, 1.55687, 0.67087],
    ],
    b1: [-0.78766, 1.20557, -0.00045, -0.97351, 0.00003, 0.00025, -0.00016, -0.91365, 0.00020, -0.00015, 0.00012, 1.08883, -0.86306, -0.40924, 0.00023, -0.81358, -0.43962, 0.61922, -0.31218, -0.00060, -1.27543, 0.20182, 0.00023, 0.00036, 0.67087, 0.00051, 1.00556, -0.00011, 0.30079, -0.22524, -0.00028, 0.76339],
    w2: [
        [0.00025, 0.00129, -0.00004, -0.00049, 0.00000, -0.00003, 0.00000, -0.00048, 0.00003, -0.00001, 0.00000, 0.00041, 0.00089, 0.00041, 0.00004, 0.00005, -0.00152, 0.00032, 0.00130, 0.00009, 0.00091, 0.00090, -0.00006, -0.00006, -0.00012, 0.00002, -0.00049, 0.00000, -0.00100, -0.00187, -0.00132, -0.00123],
        [-0.50729, -0.33152, -0.00108, -0.03068, -0.00026, -0.00009, -0.00136, 0.04873, -0.00086, 0.00020, 0.00102, 0.01994, 0.61295, 0.74279, -0.00016, 0.18398, 0.03441, 0.13881, 0.08313, 0.00018, -0.46582, 0.58715, -0.00012, -0.00028, -0.14351, -0.00033, -0.24782, -0.00117, -0.44724, 0.00857, -0.24746, -0.12552],
        [0.07642, 0.41523, 0.00221, 0.18242, 0.00026, -0.00005, 0.00235, 0.13860, 0.00117, -0.00011, -0.00151, -0.16750, 0.94170, -0.42192, -0.00026, 0.16945, -1.04588, -0.64754, -1.11326, -0.00008, -0.85607, 1.12174, 0.00042, 0.00047, 0.30117, 0.00042, 0.03020, 0.00158, 0.48805, 0.57403, -0.26810, -0.57748],
        [0.11812, 0.28900, 0.00153, -0.01718, 0.00013, 0.00021, 0.00145, -0.00413, 0.00087, 0.00020, -0.00072, 0.01800, -0.77368, 0.12740, -0.00063, -0.14179, -0.37829, -0.31916, -0.14092, -0.00091, -0.28516, -0.12680, 0.00105, 0.00105, 0.16895, 0.00101, -0.25200, 0.00064, 0.71338, -0.12447, 0.52471, 1.00671],
        [0.26654, -0.32868, 0.00074, 0.30508, -0.00001, 0.00017, 0.00037, 0.24154, -0.00022, 0.00016, -0.00026, -0.31950, 0.03917, 0.13206, -0.00046, 0.06839, 0.03392, 0.85475, -0.10239, -0.00060, 0.43705, 0.14643, 0.00051, 0.00047, 0.47159, -0.00046, 0.10107, 0.00026, -0.33039, 0.00015, 0.31631, -0.36457],
        [-0.03496, 0.15425, -0.00040, -0.41966, -0.00010, 0.00065, -0.00080, -0.23132, -0.00074, 0.00015, 0.00042, 0.43534, 0.44213, -0.51455, -0.00036, -0.16403, 0.21028, 0.49709, -0.11937, -0.00155, -0.98951, 0.15855, 0.00097, 0.00096, 0.68153, -0.00033, -0.30951, -0.00036, -0.19172, 0.76663, 0.40043, -0.00071],
        [0.66856, -0.18167, -0.00015, 0.36922, -0.00022, 0.00004, -0.00087, 0.24501, -0.00134, 0.00051, 0.00063, -0.47084, -0.34617, -0.86321, -0.00065, -0.47036, -1.52437, -0.21375, 0.03504, -0.00012, 1.57931, -0.55535, 0.00017, -0.00001, -0.68739, -0.00122, -0.25438, -0.00073, 0.65802, 0.29593, -0.80655, -0.15814],
        [0.17364, 0.07905, -0.00002, 0.18268, 0.00015, -0.00029, 0.00035, 0.37830, 0.00091, -0.00013, -0.00024, -0.33121, -0.71847, -0.52776, 0.00040, -0.02761, 0.59712, 0.27774, -0.10464, 0.00068, -0.40683, 0.99280, -0.00036, -0.00028, -1.34464, 0.00112, -0.60018, 0.00017, -0.22218, 0.19422, -0.37234, 0.33828],
        [-0.48759, 0.48215, 0.00187, -0.10828, 0.00018, 0.00027, 0.00161, -0.03431, 0.00022, 0.00007, -0.00117, 0.16361, 0.01091, -0.03020, -0.00063, 0.07903, 0.61016, 0.39809, -0.67623, -0.00090, 0.05158, -0.59681, 0.00083, 0.00074, 0.59806, -0.00040, 0.36811, 0.00119, 0.49240, 0.51910, -0.79970, -0.08793],
        [0.37408, 0.39103, -0.00003, 0.11891, -0.00009, 0.00015, -0.00016, 0.13485, -0.00079, 0.00013, 0.00016, -0.12625, -0.65136, 0.30877, -0.00023, -0.39388, 0.03145, 0.55879, 0.38142, -0.00026, 0.40612, 0.81788, 0.00001, -0.00011, -0.52859, -0.00109, 0.10819, -0.00017, 0.18151, 0.01018, -0.46804, 0.46346],
        [-0.25543, 0.06469, -0.00341, 0.20461, -0.00021, -0.00022, -0.00281, 0.17601, -0.00127, -0.00015, 0.00181, -0.21748, -0.43722, 0.28911, 0.00102, 0.02524, -0.14534, 0.67631, -0.29298, 0.00110, 0.62281, -0.67240, -0.00127, -0.00128, 0.12412, -0.00067, -0.20625, -0.00174, 0.50945, 0.89358, -0.61220, 0.05579],
        [-0.12120, -0.01981, 0.00198, -0.38171, 0.00035, -0.00018, 0.00241, -0.32217, 0.00171, -0.00032, -0.00153, 0.41853, -0.03790, -0.58778, 0.00002, -0.33344, -0.19736, -0.88396, 0.08844, 0.00012, -0.30673, 0.63266, 0.00020, 0.00030, -0.24598, 0.00118, -0.65364, 0.00151, -0.54588, 0.25770, 0.20172, 0.20335],
        [0.48256, -0.20006, 0.00004, -0.63406, -0.00013, -0.00007, -0.00031, -0.63962, -0.00023, 0.00029, 0.00032, 0.76526, 0.31145, 0.67524, -0.00031, 0.27472, -0.68164, -0.61729, 0.80281, 0.00010, -0.42062, -0.62848, 0.00006, -0.00003, 0.00162, 0.00000, 0.68693, -0.00038, 0.26588, -1.46560, 0.70944, -0.26199],
        [0.41584, -0.25989, 0.00006, 0.18707, 0.00016, -0.00015, 0.00056, 0.27071, 0.00070, -0.00038, -0.00041, -0.24955, 0.32391, -0.00047, 0.00038, 0.33962, -0.67736, 0.38697, -0.33512, 0.00020, -0.46759, 0.22676, -0.00011, -0.00002, -0.17803, 0.00041, -0.59417, 0.00054, -0.09333, 0.20155, -0.16884, -0.02594],
        [-0.13476, 0.04697, 0.00039, -0.40434, 0.00004, -0.00005, 0.00044, -0.43468, 0.00034, -0.00014, -0.00027, 0.39965, -0.10933, -0.85143, 0.00015, -0.90064, 0.31926, -0.03792, -0.16985, 0.00033, -0.19484, -0.60219, -0.00039, -0.00024, 0.17308, 0.00011, 0.00939, 0.00027, -0.03226, -0.35562, 0.05572, 0.58181],
        [0.98742, 0.09134, -0.00159, 0.24904, -0.00005, -0.00039, -0.00137, 0.23260, -0.00012, -0.00031, 0.00075, -0.28509, 0.13317, 0.12751, 0.00066, 0.14938, 0.65021, -0.24901, 0.46505, 0.00144, -0.08092, -0.37324, -0.00114, -0.00108, 0.14266, 0.00006, -0.17256, -0.00068, -0.19037, 0.57986, -0.32150, -0.24136],
        [-0.34957, -0.91544, 0.00101, 0.77094, 0.00005, -0.00008, 0.00077, 0.79607, 0.00027, 0.00024, -0.00043, -0.90807, -0.37150, 0.42645, -0.00035, 1.01057, -0.55233, 1.76187, -0.84591, 0.00019, -1.37464, -0.72939, 0.00019, 0.00007, 0.74822, 0.00003, -0.67365, 0.00039, -0.20761, 0.10604, -0.89713, -0.47289],
        [0.87190, -0.28204, 0.00210, 0.21574, 0.00012, 0.00038, 0.00172, 0.18546, 0.00094, 0.00005, -0.00104, -0.27654, 0.49411, -0.08015, -0.00077, -0.31954, 0.42523, -0.82713, 0.69727, -0.00111, -1.01640, 0.25413, 0.00110, 0.00122, 0.06054, 0.00103, 0.32749, 0.00093, -0.41477, 0.29264, -0.20219, 0.03023],
        [-0.17707, 0.16907, 0.00166, 0.33724, 0.00021, 0.00099, 0.00155, 0.37637, 0.00076, -0.00013, -0.00131, -0.34992, -0.19814, 0.28313, -0.00034, 0.23994, 0.62264, -0.24426, -0.00337, -0.00242, 0.89452, -0.40252, 0.00161, 0.00187, -0.47038, 0.00090, 0.19393, 0.00145, 0.31131, 0.33765, -0.24459, 0.27145],
        [-0.00121, -0.00153, 0.00006, 0.00063, -0.00000, 0.00004, 0.00001, 0.00062, -0.00003, 0.00001, -0.00001, -0.00048, -0.00084, -0.00064, -0.00005, -0.00005, 0.00129, 0.00003, -0.00018, -0.00010, -0.00101, -0.00055, 0.00007, 0.00007, 0.00012, -0.00003, 0.00095, 0.00001, 0.00071, 0.00190, 0.00091, 0.00039],
        [-0.00112, -0.00177, -0.00050, 0.00078, -0.00006, 0.00002, -0.00054, 0.00114, -0.00034, -0.00000, 0.00030, -0.00094, -0.00064, -0.00229, 0.00007, -0.00159, -0.00050, 0.00006, 0.00067, 0.00008, 0.00051, 0.00073, -0.00015, -0.00015, -0.00215, -0.00024, -0.00158, -0.00028, 0.00081, 0.00082, 0.00098, 0.00117],
        [0.00410, 0.00333, 0.00017, -0.00251, 0.00006, -0.00012, 0.00036, -0.00318, 0.00033, -0.00003, -0.00019, 0.00269, 0.00056, 0.00386, 0.00009, 0.00092, -0.00259, -0.00159, -0.00031, 0.00021, 0.00189, 0.00028, -0.00008, -0.00008, 0.00157, 0.00027, 0.00234, 0.00018, -0.00215, -0.00146, -0.00278, -0.00184],
        [0.30296, 0.09279, -0.00260, 0.23653, -0.00012, 0.00031, -0.00211, 0.33860, -0.00066, -0.00025, 0.00117, -0.35312, -0.16889, -0.47723, 0.00084, -0.42694, -0.12387, -0.32484, -0.15968, -0.00079, -0.41505, 0.43932, 0.00011, 0.00024, -0.55997, 0.00001, 0.67454, -0.00092, -1.02536, -0.54565, 0.79016, 1.05559],
        [0.36920, -0.03378, 0.00007, 0.48488, 0.00014, -0.00040, 0.00058, 0.52387, 0.00092, -0.00036, -0.00046, -0.57538, -0.12476, 0.16550, 0.00061, 0.38844, -0.17214, -0.54647, 0.73545, 0.00082, -0.04782, -0.56625, -0.00075, -0.00056, -1.28560, 0.00104, -1.38528, 0.00046, -0.06188, -0.49719, 0.17666, -0.37866],
        [-0.03529, 0.06564, -0.00053, 0.40927, -0.00014, -0.00038, -0.00086, 0.36414, -0.00086, 0.00022, 0.00064, -0.45126, -0.27102, 0.08639, -0.00017, 0.20064, 0.23638, -0.75225, -0.11384, 0.00114, -0.31194, -0.40413, -0.00066, -0.00089, -0.45950, -0.00120, 0.76772, -0.00069, 0.86079, -0.61755, 0.17603, -0.02837],
        [0.00255, 0.00139, -0.00049, -0.00091, -0.00003, -0.00006, -0.00041, -0.00085, -0.00016, -0.00002, 0.00025, 0.00054, 0.00184, -0.00082, 0.00014, -0.00079, -0.00383, -0.00173, -0.00026, 0.00022, 0.00166, 0.00018, -0.00021, -0.00021, -0.00067, -0.00006, -0.00216, -0.00023, -0.00087, -0.00105, -0.00071, -0.00026],
        [-0.62650, 0.23123, 0.00002, 0.47112, 0.00002, -0.00006, 0.00009, 0.37256, 0.00015, -0.00008, -0.00005, -0.49985, -0.20404, -0.38074, 0.00004, 0.33784, -0.07083, -0.67518, 0.39305, 0.00020, -0.69188, 0.05311, -0.00008, -0.00012, -0.24693, 0.00001, -1.22720, 0.00006, -0.34242, -0.91485, -0.41444, -0.81489],
        [0.00351, 0.00258, 0.00021, -0.00221, 0.00006, -0.00012, 0.00039, -0.00286, 0.00034, -0.00003, -0.00020, 0.00245, 0.00079, 0.00434, 0.00007, 0.00143, -0.00208, -0.00117, -0.00037, 0.00019, 0.00207, 0.00046, -0.00006, -0.00006, 0.00139, 0.00028, 0.00190, 0.00019, -0.00196, -0.00092, -0.00261, -0.00161],
        [-0.22244, 2.66510, -0.00223, -0.31813, -0.00035, -0.00022, -0.00255, -0.35252, -0.00173, 0.00009, 0.00155, 0.31728, -0.34243, -0.14527, 0.00037, -0.46386, -1.31182, 0.25658, -0.07149, 0.00124, -0.37277, -0.20894, -0.00129, -0.00143, 0.06241, -0.00165, -0.27125, -0.00154, 0.07377, 0.34449, -0.39918, 0.08054],
        [-0.02513, 0.06979, 0.00085, -0.02638, 0.00021, -0.00022, 0.00122, 0.06407, 0.00091, -0.00008, -0.00075, 0.03865, -1.08891, 0.48158, 0.00011, 0.20073, -0.24203, -0.01676, -0.04693, 0.00055, 0.20651, 0.44939, -0.00008, -0.00008, -0.09497, 0.00031, -0.28648, 0.00076, 0.29354, -0.47505, 0.20719, 0.59546],
        [-0.16110, 0.70070, -0.00007, -0.22309, 0.00011, 0.00041, 0.00017, -0.19497, 0.00018, -0.00014, -0.00033, 0.25392, -0.47154, -0.34913, 0.00004, -0.37891, -0.47522, 0.16490, 0.50464, -0.00134, -0.04433, 0.66326, 0.00088, 0.00098, 0.21300, 0.00028, 0.34027, 0.00047, 0.28938, -0.27054, 0.07851, 0.39343],
        [-0.00380, -0.00307, -0.00028, 0.00189, -0.00006, 0.00010, -0.00044, 0.00243, -0.00035, 0.00002, 0.00023, -0.00210, -0.00148, -0.00414, -0.00004, -0.00173, 0.00107, 0.00093, 0.00052, -0.00014, -0.00135, -0.00012, 0.00001, 0.00001, -0.00145, -0.00027, -0.00185, -0.00022, 0.00129, 0.00046, 0.00215, 0.00228],
    ],
    b2: [-0.00000, -0.07557, -0.24682, 0.05100, -0.45143, 0.52529, -0.50473, -0.33630, 0.29781, -0.13268, -0.28477, 0.62599, 1.03893, -0.37697, 0.59863, -0.40052, -1.21705, -0.46990, -0.41276, 0.00000, 0.00001, -0.00006, -0.45747, -0.76378, -0.70955, -0.00003, -0.68401, -0.00011, 0.49179, 0.11152, 0.36970, 0.00013],
    w3: [
        [0.00051, 0.18631, 0.02023, -0.12855, 0.04740, -0.06741, 0.01308, -0.04728, -0.12723, -0.09754, 0.17986, -0.36866, -0.27726, -0.03917, 0.42568, 0.44562, -0.19369, -0.10115, -0.42459, -0.00053, -0.00262, 0.00338, 0.14689, -0.10230, 0.32231, -0.00156, 0.24473, 0.00312, 0.00217, -0.04506, -0.22479, -0.00293],
        [-0.00018, -0.05327, 0.03273, 0.08292, 0.32161, 0.35499, 0.18771, 0.03590, -0.08787, 0.00197, -0.09365, -0.13656, 0.01999, -0.38180, 0.09861, -0.18713, 0.91238, 0.26575, -0.05426, 0.00025, 0.00008, 0.00074, -0.04499, -0.03764, 0.25339, 0.00091, -0.02005, 0.00090, 0.09736, -0.10287, -0.49419, -0.00087],
        [-0.00041, -0.20543, 0.05285, -0.08731, 0.23191, 0.00771, 0.00435, 0.17890, 0.00389, -0.15659, -0.10712, -0.13356, -0.46264, -0.32692, -0.13870, -0.06750, -0.15408, -0.00974, -0.09832, 0.00055, -0.00057, 0.00023, -0.00416, -0.42501, -0.11211, -0.00047, 0.32060, 0.00052, 0.00462, 0.18345, -0.21640, -0.00077],
    ],
};

/// Clean-room Stage 25 `OUTPUT_3DLUT` (`EZ2PD -> sRGB`) neutral-anchored smooth residual MLP fitted
/// to Fujicolor Crystal Archive characteristics (`neut_RMS=0.41/255`, `gamut_RMS=1.10/255`).
const FRONTIER_FS3D_MLP: ColorMlp32 = ColorMlp32 {
    neut: [
        [-0.01874, 0.46390, 1.57708, -1.02879, 0.02659, 0.00532, 0.01521, 0.00559, 0.00830, 0.01569, 0.00073, -0.01323, -0.01195, 0.01214, 0.01588],
        [0.00349, 0.39435, 1.54936, -0.95416, -0.00777, 0.01807, -0.00300, 0.00473, 0.00376, 0.01481, 0.00584, -0.00790, -0.00562, 0.01183, 0.01811],
        [-0.00055, 0.47848, 1.32028, -0.80123, -0.00057, 0.00870, -0.00331, 0.00407, -0.00086, 0.01165, 0.00404, -0.00589, -0.00433, 0.01037, 0.00783],
    ],
    w1: [
        [-0.00013, -0.00025, -0.00028],
        [-0.00001, -0.00006, 0.00027],
        [0.00011, 0.00021, 0.00020],
        [-0.00001, -0.00002, -0.00012],
        [0.00012, 0.00026, 0.00017],
        [-0.00000, -0.00000, 0.00017],
        [-0.11796, 0.34801, -1.03112],
        [0.43664, 0.23490, -0.04998],
        [0.00015, 0.00020, -0.00017],
        [-0.00003, -0.00009, -0.00017],
        [-0.00001, -0.00004, -0.00012],
        [1.80892, -0.85799, 0.11709],
        [0.00008, 0.00013, -0.00006],
        [-0.00011, -0.00049, -0.00012],
        [0.39654, 0.86898, -0.22654],
        [0.00005, 0.00004, -0.00005],
        [0.14234, -1.94417, -0.98403],
        [-0.00009, -0.00022, -0.00024],
        [1.46835, -0.08395, 0.41887],
        [-0.66794, 1.09835, -0.16859],
        [0.92772, 1.58145, -0.76179],
        [2.30810, -0.15119, -1.18330],
        [-0.91065, 1.31366, -1.30650],
        [0.21599, 0.27556, 1.48762],
        [0.00001, -0.00000, -0.00012],
        [2.17040, 1.26226, -1.12387],
        [-2.14246, 1.26942, -1.96855],
        [0.00008, 0.00003, -0.00013],
        [0.00001, 0.00001, 0.00012],
        [-1.31400, -0.31590, 0.30489],
        [-0.99377, 1.27608, 1.23532],
        [0.00005, 0.00003, -0.00007],
    ],
    b1: [-0.00013, -0.00007, 0.00012, 0.00000, 0.00007, -0.00002, -0.48211, 0.79280, -0.00007, -0.00011, -0.00003, 0.58762, 0.00004, -0.00049, -0.93510, -0.00001, -0.20469, -0.00004, 0.51236, 0.20339, 0.79708, 0.26856, 0.50037, 0.02279, -0.00002, 0.21218, -0.54449, -0.00028, -0.00002, 0.76731, 0.08487, 0.00001],
    w2: [
        [-0.00005, -0.00032, -0.00001, 0.00010, -0.00011, -0.00016, -0.58349, 0.25199, 0.00009, 0.00008, 0.00054, 0.18562, 0.00106, 0.00090, 0.32876, 0.00056, -0.05090, -0.00002, 0.24259, 0.03100, -0.04686, -0.06627, -0.39847, 0.83755, 0.00052, -0.43698, 0.10108, 0.00050, -0.00012, 0.21901, 0.10345, 0.00079],
        [-0.00000, -0.00000, 0.00000, 0.00000, 0.00000, -0.00000, -0.00008, 0.00032, 0.00000, -0.00000, -0.00000, -0.00032, -0.00000, 0.00000, 0.00058, -0.00000, 0.00043, -0.00000, 0.00024, 0.00048, -0.00042, 0.00045, 0.00095, -0.00023, -0.00000, -0.00077, -0.00039, 0.00000, -0.00000, 0.00026, -0.00105, -0.00000],
        [-0.00000, -0.00000, 0.00000, 0.00000, 0.00000, -0.00000, -0.00026, 0.00040, 0.00000, -0.00000, -0.00000, -0.00022, -0.00000, -0.00000, 0.00049, -0.00000, 0.00040, -0.00000, 0.00010, 0.00039, -0.00013, 0.00041, 0.00080, -0.00034, -0.00000, -0.00083, -0.00025, 0.00000, -0.00000, -0.00005, -0.00112, -0.00000],
        [0.00010, 0.00039, -0.00008, -0.00037, -0.00012, 0.00038, 0.11411, 0.02043, -0.00060, 0.00005, -0.00010, 1.09684, 0.00000, -0.00029, -0.07019, 0.00038, -0.38853, 0.00012, 0.26520, -0.66071, 0.88064, -0.13993, -0.87593, -0.59551, -0.00012, -0.26939, -0.52765, -0.00034, 0.00038, 0.35507, -0.35251, 0.00011],
        [0.00016, 0.00027, -0.00011, -0.00003, -0.00014, 0.00013, 0.22577, -0.19291, -0.00023, -0.00018, -0.00009, -0.40463, -0.00051, -0.00079, -0.02111, -0.00055, 0.22573, 0.00019, -0.41111, 0.34105, -0.34714, -0.41795, -0.59910, -0.31207, -0.00008, -0.14674, 0.25637, -0.00053, 0.00004, 0.13492, -0.18737, -0.00060],
        [0.00000, 0.00000, -0.00000, -0.00000, -0.00000, 0.00000, -0.00001, -0.00035, -0.00000, 0.00000, 0.00000, 0.00010, 0.00000, 0.00000, -0.00053, 0.00000, -0.00042, 0.00000, -0.00000, -0.00048, 0.00020, -0.00027, -0.00071, 0.00025, 0.00000, 0.00065, 0.00020, -0.00000, 0.00000, -0.00009, 0.00108, 0.00000],
        [-0.00001, 0.00062, -0.00001, -0.00027, 0.00004, 0.00037, -0.70456, 0.09818, 0.00040, -0.00009, -0.00003, 0.29133, -0.00014, 0.00035, -0.31198, -0.00009, 0.68432, -0.00004, 0.13158, -0.42224, 0.12883, -0.22887, -0.06253, 0.47893, -0.00006, -0.37870, 0.22611, 0.00020, 0.00030, 0.63535, -0.22489, -0.00026],
        [-0.00000, -0.00000, 0.00000, 0.00000, 0.00000, -0.00000, 0.00000, 0.00055, 0.00000, -0.00000, -0.00000, -0.00051, -0.00000, 0.00000, 0.00024, -0.00000, 0.00012, -0.00000, 0.00013, 0.00052, -0.00034, 0.00041, 0.00064, -0.00060, -0.00000, -0.00074, -0.00051, 0.00000, -0.00000, -0.00001, -0.00120, -0.00000],
        [0.00000, 0.00000, -0.00000, -0.00000, -0.00000, 0.00000, 0.00018, -0.00028, -0.00000, 0.00000, 0.00000, -0.00008, 0.00000, 0.00000, -0.00056, 0.00000, -0.00043, 0.00000, -0.00001, -0.00048, 0.00040, -0.00052, -0.00091, 0.00019, 0.00000, 0.00087, 0.00017, -0.00000, 0.00000, -0.00020, 0.00102, 0.00000],
        [0.00040, 0.00035, -0.00033, 0.00005, -0.00036, 0.00003, 0.02913, 0.05883, -0.00084, 0.00026, -0.00008, 0.10976, -0.00027, 0.00109, -0.62046, -0.00012, 0.00959, 0.00033, 0.69467, -0.06150, -0.29164, -0.14185, -0.21087, -0.21692, -0.00015, 0.92946, 0.35621, 0.00002, -0.00006, 0.77580, 0.16605, -0.00006],
        [-0.00023, -0.00089, 0.00012, 0.00048, 0.00026, -0.00072, 0.13700, -0.02528, 0.00142, -0.00005, -0.00042, -0.10778, -0.00088, 0.00049, 0.10910, -0.00027, 0.12022, -0.00037, 0.28041, 0.00378, 0.66096, 0.32882, 0.56928, -0.40613, -0.00042, -0.55757, 0.11865, 0.00052, -0.00050, -0.03587, -0.47447, -0.00039],
        [-0.00000, 0.00021, -0.00003, 0.00014, -0.00004, 0.00002, 0.25560, -0.31367, -0.00009, 0.00013, 0.00017, -0.73346, -0.00018, 0.00110, 0.58711, -0.00046, -0.64479, -0.00010, -0.10962, 0.16146, -0.68386, 0.35301, 0.19007, 0.33724, 0.00016, -0.08038, 0.09369, 0.00058, -0.00009, -0.48994, 0.31384, -0.00028],
        [-0.00000, -0.00000, 0.00000, 0.00000, 0.00000, -0.00000, 0.00006, 0.00048, 0.00000, -0.00000, -0.00000, -0.00034, -0.00000, -0.00000, 0.00009, -0.00000, 0.00024, -0.00000, -0.00023, 0.00030, 0.00001, 0.00020, 0.00034, -0.00059, -0.00000, -0.00050, -0.00016, 0.00000, -0.00000, -0.00035, -0.00135, -0.00000],
        [-0.00033, -0.00009, 0.00026, 0.00025, 0.00030, -0.00025, 0.09997, -0.46020, 0.00032, -0.00013, -0.00016, -0.17684, -0.00035, 0.00011, 0.12136, -0.00019, 0.38337, -0.00031, -0.18272, -0.28302, 0.31157, 0.06320, -0.28829, -0.22433, -0.00017, 0.50378, 0.04704, 0.00023, -0.00027, -0.07002, -0.19828, -0.00025],
        [-0.00027, -0.00037, 0.00021, -0.00003, 0.00011, -0.00007, 0.15993, -0.43746, -0.00004, 0.00008, 0.00034, -0.66807, 0.00048, -0.00025, 0.50395, 0.00049, -0.40775, -0.00012, -0.46040, -0.25120, -0.74302, 0.96520, -0.23880, -0.02571, 0.00039, 0.24035, 0.80721, 0.00019, 0.00000, 0.31134, 0.17747, 0.00057],
        [-0.00000, -0.00000, 0.00000, 0.00000, 0.00000, -0.00000, -0.00009, 0.00046, 0.00000, -0.00000, -0.00000, -0.00062, -0.00000, 0.00000, 0.00008, -0.00000, 0.00013, -0.00000, -0.00025, 0.00044, -0.00022, 0.00046, 0.00069, -0.00068, -0.00000, -0.00068, -0.00061, 0.00000, -0.00000, -0.00039, -0.00132, -0.00000],
        [-0.00048, 0.00027, 0.00032, -0.00018, 0.00038, 0.00026, -0.31611, 0.84962, -0.00001, -0.00031, -0.00040, 0.64175, 0.00005, 0.00014, -0.08026, 0.00007, 0.38513, -0.00050, 1.03113, -0.32280, -0.19592, 0.63730, -0.62688, 0.65747, -0.00039, 0.64434, -1.92448, 0.00009, 0.00022, 0.60577, 0.03921, -0.00003],
        [0.00011, 0.00009, -0.00009, 0.00012, -0.00009, -0.00011, -0.24426, 0.10433, -0.00002, -0.00001, -0.00053, 0.19845, -0.00106, -0.00008, -0.28275, -0.00041, 0.00198, 0.00007, -0.03077, -0.50984, -0.46335, 0.35203, 0.10092, 0.16892, -0.00058, 0.18830, -0.20593, -0.00037, -0.00011, 0.27842, 0.86634, -0.00058],
        [-0.00029, -0.00042, 0.00025, -0.00001, 0.00028, -0.00012, -0.26211, 0.20291, 0.00075, 0.00001, 0.00024, 0.37745, -0.00001, -0.00003, -0.65441, 0.00022, 0.23562, -0.00027, 0.04010, -0.30874, -0.18725, -0.24674, -0.46183, -0.28879, 0.00027, 0.23820, 0.03178, 0.00053, 0.00002, 0.26250, -0.58087, 0.00016],
        [0.00000, 0.00000, -0.00000, -0.00000, -0.00000, 0.00000, 0.00006, -0.00020, -0.00000, 0.00000, 0.00000, -0.00004, -0.00000, -0.00000, -0.00061, -0.00000, -0.00057, 0.00000, -0.00019, -0.00048, 0.00040, -0.00049, -0.00096, 0.00000, 0.00000, 0.00076, 0.00019, -0.00000, 0.00000, -0.00030, 0.00070, -0.00000],
        [0.00010, -0.00089, -0.00004, 0.00054, -0.00012, -0.00066, -0.45962, 0.27954, 0.00000, 0.00027, 0.00036, -0.40697, 0.00049, 0.00015, -0.64118, 0.00039, -0.14110, 0.00016, -0.36843, 0.54824, 0.48235, -0.24349, -0.57770, -0.07093, 0.00038, 0.41235, -0.07600, 0.00027, -0.00059, 0.28451, 0.10762, 0.00059],
        [-0.00035, 0.00032, 0.00024, -0.00022, 0.00027, 0.00027, 0.39206, 0.00619, 0.00043, -0.00028, -0.00011, -0.25495, -0.00039, 0.00024, 0.05739, -0.00041, 0.38837, -0.00034, -0.23715, 0.43538, -0.20127, -0.63640, 0.61599, 0.01029, -0.00012, 0.02090, 0.67154, 0.00005, 0.00023, -0.02064, 0.43343, -0.00040],
        [-0.00000, 0.00000, 0.00000, -0.00000, 0.00000, 0.00000, -0.00018, 0.00026, -0.00000, -0.00000, -0.00000, -0.00026, -0.00000, 0.00000, 0.00032, -0.00000, 0.00025, -0.00000, -0.00003, -0.00026, 0.00053, -0.00020, -0.00034, -0.00014, -0.00000, -0.00038, 0.00029, -0.00000, 0.00000, -0.00034, -0.00113, -0.00000],
        [-0.00022, -0.00017, 0.00026, 0.00031, 0.00033, -0.00031, -0.20494, 0.10049, 0.00070, -0.00007, -0.00035, 0.01237, -0.00106, -0.00091, 0.13413, -0.00066, -0.21109, -0.00018, 0.17374, 0.12195, -0.21268, -0.00302, -0.14902, 0.43016, -0.00035, -0.30082, -0.28501, 0.00012, -0.00029, 0.09892, 0.19637, -0.00070],
        [-0.00000, 0.00000, -0.00000, -0.00000, 0.00000, 0.00000, -0.00017, -0.00004, -0.00000, -0.00000, -0.00000, 0.00001, -0.00000, 0.00000, -0.00005, -0.00000, -0.00010, -0.00000, 0.00007, -0.00021, -0.00017, -0.00003, -0.00003, 0.00019, -0.00000, 0.00003, -0.00013, 0.00000, 0.00000, -0.00008, -0.00023, -0.00000],
        [0.00022, -0.00011, -0.00018, 0.00014, -0.00024, -0.00008, 0.09705, -0.29722, 0.00004, 0.00031, 0.00072, -0.05183, 0.00094, 0.00050, 0.54200, 0.00019, -0.31703, 0.00024, -0.18079, 0.29222, 0.25741, 0.25541, 0.05606, -0.19576, 0.00071, -0.44006, -0.50227, 0.00060, -0.00017, -0.35655, -0.03285, 0.00041],
        [-0.00004, 0.00097, -0.00006, -0.00067, -0.00002, 0.00080, -0.46494, 0.33869, -0.00051, -0.00038, -0.00045, 0.66094, 0.00004, 0.00022, -0.05312, 0.00003, -0.23427, -0.00010, 0.63546, -0.03131, 0.07661, -0.32371, -0.14154, 0.03457, -0.00050, -0.48878, 0.72494, -0.00060, 0.00072, -0.18113, 0.11249, -0.00009],
        [0.00000, 0.00000, -0.00000, -0.00000, 0.00000, 0.00000, 0.00011, -0.00021, -0.00000, 0.00000, 0.00000, 0.00016, -0.00000, 0.00000, -0.00062, -0.00000, -0.00031, 0.00000, 0.00013, -0.00054, 0.00059, -0.00070, -0.00103, 0.00021, 0.00000, 0.00078, 0.00049, -0.00000, 0.00000, -0.00036, 0.00094, -0.00000],
        [-0.00000, -0.00000, 0.00000, 0.00000, 0.00000, -0.00000, -0.00018, 0.00022, 0.00000, -0.00000, -0.00000, -0.00007, -0.00000, -0.00000, 0.00056, -0.00000, 0.00047, -0.00000, 0.00018, 0.00039, -0.00029, 0.00033, 0.00096, -0.00021, -0.00000, -0.00066, -0.00017, 0.00000, -0.00000, 0.00016, -0.00096, -0.00000],
        [-0.00001, 0.00057, 0.00001, -0.00057, -0.00004, 0.00065, 0.37338, 0.11652, -0.00023, 0.00010, 0.00036, 0.46200, 0.00078, -0.00036, -0.32774, 0.00048, -0.13358, 0.00005, 0.06223, 0.27371, 0.73077, -0.21189, 0.21473, -0.34628, 0.00039, -0.36825, -0.52843, -0.00002, 0.00059, 0.46293, 0.74518, 0.00040],
        [0.00011, -0.00017, -0.00008, 0.00000, -0.00009, 0.00000, -0.05603, 0.18368, -0.00003, 0.00005, 0.00016, 0.24215, 0.00048, 0.00007, -0.49301, 0.00022, -0.99777, 0.00010, 0.05793, 0.24030, 0.67213, -0.73050, 0.45067, -0.18339, 0.00018, 0.61770, -0.26596, 0.00000, 0.00001, 0.79360, 1.04132, 0.00027],
        [-0.00000, 0.00000, 0.00000, -0.00000, 0.00000, 0.00000, 0.00036, 0.00024, -0.00000, -0.00000, -0.00000, 0.00006, -0.00000, -0.00000, -0.00022, -0.00000, -0.00067, -0.00000, 0.00017, -0.00043, 0.00057, -0.00054, -0.00097, 0.00021, -0.00000, -0.00033, 0.00031, -0.00000, 0.00000, -0.00028, -0.00057, -0.00000],
    ],
    b2: [0.27517, 0.00000, 0.00000, 0.03716, -0.07535, -0.00000, 0.19974, 0.00000, -0.00000, 0.47002, 0.13734, -0.60640, 0.00000, -0.76519, -0.87975, 0.00000, 0.75652, 0.48816, 0.80763, -0.00000, 0.64579, 0.06089, -0.00000, -0.00051, 0.00000, -0.50162, 0.61514, -0.00000, 0.00000, 0.43950, 0.55581, -0.00000],
    w3: [
        [-0.12268, -0.00008, -0.00009, -0.11781, 0.14681, 0.00008, 0.10988, -0.00007, 0.00009, 0.09762, 0.00907, -0.21328, -0.00005, -0.03268, 0.64391, -0.00004, 0.14748, -0.20744, -0.25212, 0.00005, 0.46008, -0.19122, -0.00003, 0.12518, 0.00002, 0.00122, 0.17027, 0.00007, -0.00009, 0.14138, -0.08113, -0.00003],
        [-0.19642, 0.00004, -0.00002, -0.13225, 0.06815, -0.00002, -0.05363, -0.00005, -0.00007, 0.48003, 0.24407, -0.13567, -0.00010, 0.39650, -0.03712, -0.00009, 0.02415, -0.34125, 0.06582, -0.00009, 0.11456, -0.12682, -0.00019, -0.02491, -0.00010, 0.06289, 0.25248, -0.00008, 0.00005, 0.42271, -0.11322, -0.00014],
        [-0.09511, 0.00026, 0.00025, -0.15202, 0.10257, -0.00024, 0.11463, 0.00021, -0.00030, 0.07022, 0.01171, -0.21633, 0.00021, -0.07381, 0.05083, 0.00023, 0.00821, 0.30299, 0.18566, -0.00025, 0.03100, -0.08788, 0.00009, -0.06300, -0.00003, 0.32444, 0.38866, -0.00029, 0.00025, -0.26588, 0.15000, -0.00008],
    ],
};

#[cfg(test)]
#[inline(always)]
fn frontier_color3d_pd(r: f32, g: f32, b: f32) -> [f32; 3] {
    FRONTIER_COLOR3D_MLP.eval(r, g, b)
}

#[inline(always)]
fn frontier_pd_neutral_srgb(c: usize, p: f32) -> f32 {
    FRONTIER_FS3D_MLP.eval_neut(c.min(2), p)
}

#[cfg(test)]
#[inline(always)]
fn frontier_pd_to_srgb(r: f32, g: f32, b: f32) -> [f32; 3] {
    FRONTIER_FS3D_MLP.eval(r, g, b)
}

/// Runtime-synthesized 33^3 trilinear cache of `FRONTIER_FS3D_MLP(FRONTIER_COLOR3D_MLP(r, g, b))`.
/// Generated purely from the analytical MLPs once per process so full-res rendering stays fast
/// while keeping zero proprietary lookup tables in the repository or binary.
fn frontier_color_composed_lut() -> &'static [[f32; 3]; 33 * 33 * 33] {
    static LUT: std::sync::OnceLock<Box<[[f32; 3]; 33 * 33 * 33]>> = std::sync::OnceLock::new();
    LUT.get_or_init(|| {
        let mut tbl = vec![[0.0f32; 3]; 33 * 33 * 33].into_boxed_slice();
        for ri in 0..33 {
            let r = ri as f32 * (1.0 / 32.0);
            for gi in 0..33 {
                let g = gi as f32 * (1.0 / 32.0);
                for bi in 0..33 {
                    let b = bi as f32 * (1.0 / 32.0);
                    let c3 = FRONTIER_COLOR3D_MLP.eval(r, g, b);
                    tbl[(ri * 33 + gi) * 33 + bi] = FRONTIER_FS3D_MLP.eval(c3[0], c3[1], c3[2]);
                }
            }
        }
        tbl.try_into().expect("33^3 composed LUT length")
    })
}

#[inline(always)]
fn eval_composed_33(r: f32, g: f32, b: f32) -> [f32; 3] {
    let lut = frontier_color_composed_lut();
    let fr = r.clamp(0.0, 1.0) * 32.0;
    let fg = g.clamp(0.0, 1.0) * 32.0;
    let fb = b.clamp(0.0, 1.0) * 32.0;
    let r0 = (fr as usize).min(31);
    let g0 = (fg as usize).min(31);
    let b0 = (fb as usize).min(31);
    let dr = fr - r0 as f32;
    let dg = fg - g0 as f32;
    let db = fb - b0 as f32;
    let i00 = (r0 * 33 + g0) * 33 + b0;
    let i01 = i00 + 33;
    let i10 = i00 + 33 * 33;
    let i11 = i10 + 33;
    let mut out = [0.0f32; 3];
    for c in 0..3 {
        let c00 = lut[i00][c] + (lut[i00 + 1][c] - lut[i00][c]) * db;
        let c01 = lut[i01][c] + (lut[i01 + 1][c] - lut[i01][c]) * db;
        let c10 = lut[i10][c] + (lut[i10 + 1][c] - lut[i10][c]) * db;
        let c11 = lut[i11][c] + (lut[i11 + 1][c] - lut[i11][c]) * db;
        let c0 = c00 + (c01 - c00) * dg;
        let c1 = c10 + (c11 - c10) * dg;
        out[c] = (c0 + (c1 - c0) * dr).clamp(0.0, 1.0);
    }
    out
}

/// Per-channel Hurter–Driffield photographic paper S-curve (used by unit tests for endpoint/slope checks).
#[cfg(test)]
#[inline]
fn frontier_hd_paper_srgb(t: f32, k: f32, extra_shoulder: f32) -> f32 {
    let pd = frontier_stdtone_pd_ch(1, t, k / 4.65, extra_shoulder);
    frontier_pd_neutral_srgb(1, pd)
}

/// Convert relative slide optical density `delta_d` (`0.0` = brightest slide Dmin highlight,
/// `d_span` = deepest shadow density) to display `sRGB` via physical transparency transmittance
/// with mild dynamic-range compression (`alpha = 0.78`) and exact sRGB OETF.
#[inline]
fn reversal_density_to_srgb(delta_d: f32, d_span: f32) -> f32 {
    const ALPHA: f32 = 0.78;
    let d_span = d_span.clamp(1.2, 3.8);
    let t_min = 10.0f32.powf(-ALPHA * d_span);
    let t_raw = 10.0f32.powf(-ALPHA * delta_d.clamp(0.0, d_span));
    let lin = ((t_raw - t_min) / (1.0 - t_min).max(1e-5)).clamp(0.0, 1.0);
    if lin <= 0.003_130_8 {
        (12.92 * lin).clamp(0.0, 1.0)
    } else {
        (1.055 * lin.powf(1.0 / 2.4) - 0.055).clamp(0.0, 1.0)
    }
}

#[inline(always)]
fn input_dippa_with(
    r0: f32,
    g0: f32,
    b0: f32,
    nega_profile: bool,
    color_boost: f32,
    prof: &NegaInputProfile,
) -> [f32; 3] {
    input_density_with(r0, g0, b0, nega_profile, false, color_boost, prof)
}

#[inline(always)]
fn input_density_with(
    r0: f32,
    g0: f32,
    b0: f32,
    nega_profile: bool,
    rev_profile: bool,
    color_boost: f32,
    prof: &NegaInputProfile,
) -> [f32; 3] {
    let (mut r, mut g, mut b) = if nega_profile {
        let m = &prof.mtx;
        let gn = &prof.gain;
        let r1 = m[0][0] * r0 + m[0][1] * g0 + m[0][2] * b0;
        let g1 = m[1][0] * r0 + m[1][1] * g0 + m[1][2] * b0;
        let b1 = m[2][0] * r0 + m[2][1] * g0 + m[2][2] * b0;
        (r1 * gn[0], g1 * gn[1], b1 * gn[2])
    } else if rev_profile {
        let r1 = (SP500_REV_MTX[0][0] * r0 + SP500_REV_MTX[0][1] * g0 + SP500_REV_MTX[0][2] * b0).max(0.0);
        let g1 = (SP500_REV_MTX[1][0] * r0 + SP500_REV_MTX[1][1] * g0 + SP500_REV_MTX[1][2] * b0).max(0.0);
        let b1 = (SP500_REV_MTX[2][0] * r0 + SP500_REV_MTX[2][1] * g0 + SP500_REV_MTX[2][2] * b0).max(0.0);
        (r1, g1, b1)
    } else {
        (r0, g0, b0)
    };
    if (color_boost - 1.0).abs() > 1e-4 {
        let avg = (r + g + b) * (1.0 / 3.0);
        r = avg + (r - avg) * color_boost;
        g = avg + (g - avg) * color_boost;
        b = avg + (b - avg) * color_boost;
    }
    [r, g, b]
}

fn percentile_hist_f64(hist: &[f64], total: f64, pct: f32) -> f32 {
    if total <= 0.0 { return 0.0; }
    let target = total * (pct as f64 / 100.0);
    let mut acc = 0.0f64;
    for (i, &c) in hist.iter().enumerate() {
        acc += c;
        if acc >= target {
            let frac = if c > 1e-9 { ((acc - target) / c).clamp(0.0, 1.0) } else { 0.0 };
            return (i as f64 - frac).max(0.0) as f32;
        }
    }
    (hist.len().saturating_sub(1)) as f32
}

/// Smooth C1 contrast/tone curve shaping for independent shadow (`t < 0.5`), midtone, and
/// highlight (`t > 0.5`) control. `sh`/`hi` in roughly `[-0.6..0.6]`: positive increases contrast
/// (deeper shadows / punchier highlights), negative softens/lifts shadows or softens/recovers highlights.
#[inline]
fn shape_tone_curve(t: f32, sh_ctrl: f32, mid_ctrl: f32, hi_ctrl: f32) -> f32 {
    let mut v = t.clamp(0.0, 1.0);
    // Smooth midtone S-curve around 0.5
    if mid_ctrl.abs() > 1e-4 {
        let s = (std::f32::consts::TAU * v).sin() * (-0.08 * mid_ctrl);
        v = (v + s).clamp(0.0, 1.0);
    }
    // Independent shadow zone (peaks at t = 0.22, vanishes smoothly at 0.0 and 0.65)
    if sh_ctrl.abs() > 1e-4 && v < 0.65 {
        let u = v / 0.65;
        let bell = u * (1.0 - u) * (1.0 - u) * 6.75; // peaks at 1.0 around u = 1/3 (v ~ 0.22)
        v = (v - 0.14 * sh_ctrl * bell).clamp(0.0, 1.0);
    }
    // Independent highlight zone (peaks at t = 0.78, vanishes smoothly at 0.35 and 1.0)
    if hi_ctrl.abs() > 1e-4 && v > 0.35 {
        let u = (1.0 - v) / 0.65;
        let bell = u * (1.0 - u) * (1.0 - u) * 6.75; // peaks at 1.0 around v ~ 0.78
        v = (v + 0.14 * hi_ctrl * bell).clamp(0.0, 1.0);
    }
    v
}

/// Clean-room Frontier `CHROMA` (`VividLevel`) + `OUTPUT_3DLUT` (Fujicolor Crystal Archive
/// `EZ2PD -> sRGB` subtractive paper gamut) + `MONOTONE`.
#[inline(always)]
fn apply_frontier_color(
    r: f32,
    g: f32,
    b: f32,
    fp: &FrontierParams,
    is_neg: bool,
    input_is_pd: bool,
) -> [f32; 3] {
    apply_frontier_color_with_tables(r, g, b, fp, is_neg, input_is_pd, None)
}

#[inline(always)]
fn apply_frontier_color_with_tables(
    mut r: f32,
    mut g: f32,
    mut b: f32,
    fp: &FrontierParams,
    is_neg: bool,
    input_is_pd: bool,
    tables: Option<&FrontierTables>,
) -> [f32; 3] {
    // 1. CHROMA (VividLevel -9..+9) with vibrance protection near gamut boundary (runs in EZ2PD space
    //    before OUTPUT_3DLUT, matching IceScript.ini stage 22 -> stage 25!)
    if fp.saturation != 0 {
        if tables.is_some() {
            // Exact Frontier Stage 22 CHROMA: out = mean + (1 + 0.06*s)*(in - mean) [CODE]
            let m = (r + g + b) * (1.0 / 3.0);
            let eff = (1.0 + 0.06 * fp.saturation as f32).max(0.0);
            r = (m + (r - m) * eff).clamp(0.0, 1.0);
            g = (m + (g - m) * eff).clamp(0.0, 1.0);
            b = (m + (b - m) * eff).clamp(0.0, 1.0);
        } else {
            let y = 0.299 * r + 0.587 * g + 0.114 * b;
            let mx = r.max(g).max(b);
            let mn = r.min(g).min(b);
            let sat_est = mx - mn;
            let delta = fp.saturation as f32 * 0.065;
            let eff = if delta > 0.0 { 1.0 + delta * (1.0 - 0.45 * sat_est) } else { 1.0 + delta };
            let eff = eff.max(0.0);
            r = (y + (r - y) * eff).clamp(0.0, 1.0);
            g = (y + (g - y) * eff).clamp(0.0, 1.0);
            b = (y + (b - y) * eff).clamp(0.0, 1.0);
        }
    }

    // 2. Stage 23 (`COLOR3D`: EZ2PD -> EZ2PD) + Stage 25 (`OUTPUT_3DLUT`: EZ2PD -> sRGB)
    if input_is_pd {
        if is_neg && matches!(fp.film_channel, FilmChannel::Fuji | FilmChannel::Kodak) && fp.monotone == MonotoneMode::Off {
            let srgb = if let Some(t) = tables {
                let pd = t.eval_color3d_pd(r, g, b).unwrap_or([r, g, b]);
                t.eval_fs3d_srgb(pd[0], pd[1], pd[2])
                    .unwrap_or_else(|| eval_composed_33(r, g, b))
            } else {
                eval_composed_33(r, g, b)
            };
            r = srgb[0];
            g = srgb[1];
            b = srgb[2];
            // Subtle Kodak golden midtone/highlight warmth when Kodak channel is selected
            if fp.film_channel == FilmChannel::Kodak {
                let y = 0.299 * r + 0.587 * g + 0.114 * b;
                let hw = (y * y * (1.0 - y) * 3.5).clamp(0.0, 1.0);
                r = (r + 0.016 * hw).clamp(0.0, 1.0);
                g = (g + 0.004 * hw).clamp(0.0, 1.0);
                b = (b - 0.014 * hw).clamp(0.0, 1.0);
            }
        } else {
            r = frontier_pd_neutral_srgb(1, r);
            g = frontier_pd_neutral_srgb(1, g);
            b = frontier_pd_neutral_srgb(1, b);
        }
    }

    // 3. MONOTONE (B&W, Sepia 1, Sepia 2, Custom C/M/Y -99..+99)
    match fp.monotone {
        MonotoneMode::Off => {}
        MonotoneMode::Bw => {
            let y = (0.299 * r + 0.587 * g + 0.114 * b).clamp(0.0, 1.0);
            r = y; g = y; b = y;
        }
        MonotoneMode::Sepia1 => {
            let y = (0.299 * r + 0.587 * g + 0.114 * b).clamp(0.0, 1.0);
            let w = (y * (1.0 - y) * 4.0).clamp(0.0, 1.0);
            r = (y + 0.075 * w).clamp(0.0, 1.0);
            g = (y + 0.012 * w).clamp(0.0, 1.0);
            b = (y - 0.095 * w).clamp(0.0, 1.0);
        }
        MonotoneMode::Sepia2 => {
            let y = (0.299 * r + 0.587 * g + 0.114 * b).clamp(0.0, 1.0);
            let w = (y * (1.0 - y) * 4.0).clamp(0.0, 1.0);
            r = (y + 0.105 * w).clamp(0.0, 1.0);
            g = (y + 0.032 * w).clamp(0.0, 1.0);
            b = (y - 0.120 * w).clamp(0.0, 1.0);
        }
        MonotoneMode::Custom { c, m, y: yel } => {
            let lum = (0.299 * r + 0.587 * g + 0.114 * b).clamp(0.0, 1.0);
            let w = (lum * (1.0 - lum) * 4.0).clamp(0.0, 1.0);
            // Frontier CMY tint: +C subtracts R, +M subtracts G, +Y subtracts B
            r = (lum - (c as f32 / 99.0) * 0.18 * w).clamp(0.0, 1.0);
            g = (lum - (m as f32 / 99.0) * 0.18 * w).clamp(0.0, 1.0);
            b = (lum - (yel as f32 / 99.0) * 0.18 * w).clamp(0.0, 1.0);
        }
    }

    [r, g, b]
}

/// 3-pass separable box blur (= smooth Gaussian approximation) on a small luminance grid.
fn blur_grid(src: &[f32], w: usize, h: usize, radius: usize) -> Vec<f32> {
    if w == 0 || h == 0 || radius == 0 { return src.to_vec(); }
    let mut cur = src.to_vec();
    let mut tmp = vec![0.0f32; w * h];
    let r = radius as isize;
    for _ in 0..3 {
        // Horizontal pass
        for y in 0..h {
            let row = y * w;
            let mut sum = 0.0f32;
            let mut cnt = 0usize;
            for dx in -r..=r {
                let xx = dx.clamp(0, (w - 1) as isize) as usize;
                sum += cur[row + xx];
                cnt += 1;
            }
            let inv = 1.0 / cnt as f32;
            tmp[row] = sum * inv;
            for x in 1..w {
                let x_rem = (x as isize - 1 - r).clamp(0, (w - 1) as isize) as usize;
                let x_add = (x as isize + r).clamp(0, (w - 1) as isize) as usize;
                sum += cur[row + x_add] - cur[row + x_rem];
                tmp[row + x] = sum * inv;
            }
        }
        // Vertical pass
        for x in 0..w {
            let mut sum = 0.0f32;
            let mut cnt = 0usize;
            for dy in -r..=r {
                let yy = dy.clamp(0, (h - 1) as isize) as usize;
                sum += tmp[yy * w + x];
                cnt += 1;
            }
            let inv = 1.0 / cnt as f32;
            cur[x] = sum * inv;
            for y in 1..h {
                let y_rem = (y as isize - 1 - r).clamp(0, (h - 1) as isize) as usize;
                let y_add = (y as isize + r).clamp(0, (h - 1) as isize) as usize;
                sum += tmp[y_add * w + x] - tmp[y_rem * w + x];
                cur[y * w + x] = sum * inv;
            }
        }
    }
    cur
}

/// Stage 17 (`HYPER_TONE`): scale-invariant local dynamic-range compression on 16-bit sRGB image.
fn apply_hypertone(px: &mut [u16], w: usize, h: usize, shadow_lift: f32, hi_compress: f32) {
    if w < 16 || h < 16 || (shadow_lift.abs() < 1e-3 && hi_compress.abs() < 1e-3) { return; }
    // Downsample luminance onto a grid with max side <= 256 (scale-invariant between prescan & Mode 2)
    let scale = ((w.max(h) as f32) / 256.0).ceil().max(1.0) as usize;
    let sw = w.div_ceil(scale);
    let sh = h.div_ceil(scale);
    let mut small = vec![0.0f32; sw * sh];
    let inv65535 = 1.0f32 / 65535.0;
    for sy in 0..sh {
        let y0 = sy * scale;
        let y1 = (y0 + scale).min(h);
        for sx in 0..sw {
            let x0 = sx * scale;
            let x1 = (x0 + scale).min(w);
            let mut acc = 0.0f32;
            let mut cnt = 0u32;
            // Sample at most 2x2 points inside each downsampled cell for speed
            let y_step = ((y1 - y0) / 2).max(1);
            let x_step = ((x1 - x0) / 2).max(1);
            let mut y = y0;
            while y < y1 {
                let row = y * w;
                let mut x = x0;
                while x < x1 {
                    let i = (row + x) * 3;
                    let l = (0.299 * px[i] as f32 + 0.587 * px[i + 1] as f32 + 0.114 * px[i + 2] as f32) * inv65535;
                    acc += l;
                    cnt += 1;
                    x += x_step;
                }
                y += y_step;
            }
            small[sy * sw + sx] = if cnt > 0 { acc / cnt as f32 } else { 0.0 };
        }
    }
    let radius = (sw.min(sh) / 26).clamp(2, 12);
    let blur = blur_grid(&small, sw, sh, radius);

    // Bilinearly sample blurred local luminance and apply smooth shadow lift / highlight compression
    let fx_scale = (sw - 1) as f32 / (w - 1).max(1) as f32;
    let fy_scale = (sh - 1) as f32 / (h - 1).max(1) as f32;
    let apply_band = |band: &mut [u16], y_start: usize| {
        let bh = band.len() / (w * 3);
        for ly in 0..bh {
            let y = y_start + ly;
            let fy = y as f32 * fy_scale;
            let y0 = (fy as usize).min(sh - 1);
            let y1 = (y0 + 1).min(sh - 1);
            let wy = fy - y0 as f32;
            let row0 = y0 * sw;
            let row1 = y1 * sw;
            let out_row = ly * w;
            for x in 0..w {
                let fx = x as f32 * fx_scale;
                let x0 = (fx as usize).min(sw - 1);
                let x1 = (x0 + 1).min(sw - 1);
                let wx = fx - x0 as f32;
                let m0 = blur[row0 + x0] * (1.0 - wx) + blur[row0 + x1] * wx;
                let m1 = blur[row1 + x0] * (1.0 - wx) + blur[row1 + x1] * wx;
                let local_y = m0 * (1.0 - wy) + m1 * wy;

                let i = (out_row + x) * 3;
                let r = band[i] as f32 * inv65535;
                let g = band[i + 1] as f32 * inv65535;
                let b = band[i + 2] as f32 * inv65535;
                let lum = 0.299 * r + 0.587 * g + 0.114 * b;
                if lum <= 1e-5 { continue; }

                // Shadow lift acts where local background is dark (< 0.45); protect true deep blacks (< 0.07)
                // so Hyper-Tone opens shadow detail without lifting blacks into milky grey.
                let sh_w = ((0.45 - local_y) / 0.45).clamp(0.0, 1.0);
                let hi_w = ((local_y - 0.58) / 0.42).clamp(0.0, 1.0);
                let black_protect = (lum / 0.08).clamp(0.0, 1.0);
                let exp_bias = shadow_lift * sh_w * sh_w * (1.0 - lum) * black_protect * 0.65
                    - hi_compress * hi_w * hi_w * lum * 0.40;
                if exp_bias.abs() < 1e-4 { continue; }

                let new_lum = (lum + exp_bias).clamp(0.0, 1.0);
                let ratio = new_lum / lum;
                // Preserve natural saturation when lifting shadows or pulling down bright highlights
                let chroma_damp = if ratio > 1.0 { 1.0 / (1.0 + 0.25 * (ratio - 1.0)) } else { 1.0 };
                let r2 = (new_lum + (r * ratio - new_lum) * chroma_damp).clamp(0.0, 1.0);
                let g2 = (new_lum + (g * ratio - new_lum) * chroma_damp).clamp(0.0, 1.0);
                let b2 = (new_lum + (b * ratio - new_lum) * chroma_damp).clamp(0.0, 1.0);
                band[i] = (r2 * 65535.0).round() as u16;
                band[i + 1] = (g2 * 65535.0).round() as u16;
                band[i + 2] = (b2 * 65535.0).round() as u16;
            }
        }
    };

    let n_threads = parallel_thread_count(w * h, 100_000);
    if n_threads <= 1 {
        apply_band(px, 0);
    } else {
        let row_stride = w * 3;
        let band_rows = h.div_ceil(n_threads);
        std::thread::scope(|s| {
            for (bi, band) in px.chunks_mut(band_rows * row_stride).enumerate() {
                let y_start = bi * band_rows;
                s.spawn(move || apply_band(band, y_start));
            }
        });
    }
}

/// Stage 18 (`YMIX_HYPER_SHARP`): rolling 5-row luminance-only edge-adaptive sharpening with
/// film-grain suppression coring (`ryujo`) and resolution-scaled kernel (prescan vs Mode 0/1 vs Mode 2).
fn apply_hyper_sharp(px: &mut [u16], w: usize, h: usize, sharpness: i8, grain_suppress: u8) {
    if w < 8 || h < 8 || sharpness <= -3 { return; }
    // Map Frontier sharpness (-2..+3) to gain:
    // -2 = soft (-0.20), -1 = mild soft (-0.10), 0 = Frontier Normal (+0.30), +1..+3 = High1..High3
    let amount = match sharpness {
        -2 => -0.22f32,
        -1 => -0.10,
        0 => 0.30,
        1 => 0.55,
        2 => 0.85,
        _ => 1.15,
    };
    if amount.abs() < 1e-4 { return; }

    // Grain-suppression deadzone (`ryujo`): suppresses micro-noise while passing true edges
    let thresh = if amount > 0.0 {
        match grain_suppress {
            0 => 0.002f32,
            1 => 0.007,
            2 => 0.013,
            _ => 0.022,
        }
    } else {
        0.0
    };
    let max_delta = 0.14f32;
    let inv65535 = 1.0f32 / 65535.0;

    // Contiguous kernel selection:
    // - < 500 px: 3-tap [1, 2, 1] / 4
    // - 500..3000 px: 5-tap [1, 4, 6, 4, 1] / 16
    // - >= 3000 px: contiguous 9-tap [1, 8, 28, 56, 70, 56, 28, 8, 1] / 256 (avoids the Nyquist
    //   spectral hole of sparse stride=2 [1,0,4,0,6,0,4,0,1]/16).
    let taps: usize = if w.max(h) >= 3000 { 9 } else if w.max(h) < 500 { 3 } else { 5 };
    let rad = taps / 2;
    let ring_len = 2 * rad + 1;
    let row_stride = w * 3;

    let fill_hblur_row = |row_in: &[u16], raw: &mut [f32], dst: &mut [f32]| {
        for x in 0..w {
            let i = x * 3;
            raw[x] = (0.299 * row_in[i] as f32 + 0.587 * row_in[i + 1] as f32 + 0.114 * row_in[i + 2] as f32) * inv65535;
        }
        if taps == 3 {
            for x in 0..w {
                let xm = x.saturating_sub(1);
                let xp = (x + 1).min(w - 1);
                dst[x] = 0.25 * raw[xm] + 0.50 * raw[x] + 0.25 * raw[xp];
            }
        } else if taps == 5 {
            for x in 0..w {
                let xm2 = x.saturating_sub(2);
                let xm1 = x.saturating_sub(1);
                let xp1 = (x + 1).min(w - 1);
                let xp2 = (x + 2).min(w - 1);
                dst[x] = (raw[xm2] + 4.0 * raw[xm1] + 6.0 * raw[x] + 4.0 * raw[xp1] + raw[xp2]) * (1.0 / 16.0);
            }
        } else {
            let max_x = w - 1;
            for x in 0..w {
                let xm4 = x.saturating_sub(4);
                let xm3 = x.saturating_sub(3);
                let xm2 = x.saturating_sub(2);
                let xm1 = x.saturating_sub(1);
                let xp1 = (x + 1).min(max_x);
                let xp2 = (x + 2).min(max_x);
                let xp3 = (x + 3).min(max_x);
                let xp4 = (x + 4).min(max_x);
                dst[x] = (raw[xm4] + 8.0 * raw[xm3] + 28.0 * raw[xm2] + 56.0 * raw[xm1]
                    + 70.0 * raw[x]
                    + 56.0 * raw[xp1] + 28.0 * raw[xp2] + 8.0 * raw[xp3] + raw[xp4]) * (1.0 / 256.0);
            }
        }
    };

    let run_band = |band_px: &mut [u16], y0: usize, top_start: usize, top_halo: &[u16], bot_halo: &[u16]| {
        let bh = band_px.len() / row_stride;
        let y1 = y0 + bh;
        fn row_slice<'a>(
            band: &'a [u16],
            top_halo: &'a [u16],
            bot_halo: &'a [u16],
            y0: usize,
            y1: usize,
            top_start: usize,
            row_stride: usize,
            ry: usize,
        ) -> &'a [u16] {
            if ry < y0 {
                let o = (ry - top_start) * row_stride;
                &top_halo[o..o + row_stride]
            } else if ry >= y1 {
                let o = (ry - y1) * row_stride;
                &bot_halo[o..o + row_stride]
            } else {
                let o = (ry - y0) * row_stride;
                &band[o..o + row_stride]
            }
        }

        // Rolling horizontal-blurred luminance ring buffer (uses only ring_len * w * 4 bytes per thread!)
        let mut ring = vec![vec![0.0f32; w]; ring_len];
        let mut raw_y = vec![0.0f32; w];

        // Prime ring buffer for row y0
        for k in 0..ring_len {
            let ry = (y0 as isize + k as isize - rad as isize).clamp(0, (h - 1) as isize) as usize;
            fill_hblur_row(row_slice(band_px, top_halo, bot_halo, y0, y1, top_start, row_stride, ry), &mut raw_y, &mut ring[k]);
        }

        for ly in 0..bh {
            let center_slot = (ly + rad) % ring_len;
            let lp_row = |offset: isize| -> &[f32] {
                let slot = ((center_slot as isize + offset).rem_euclid(ring_len as isize)) as usize;
                &ring[slot]
            };

            // Compute sharpened pixels for row (y0 + ly) using the cached ring buffer
            let base = ly * row_stride;
            for x in 0..w {
                let i = base + x * 3;
                let r = band_px[i] as f32 * inv65535;
                let g = band_px[i + 1] as f32 * inv65535;
                let b = band_px[i + 2] as f32 * inv65535;
                let lum = 0.299 * r + 0.587 * g + 0.114 * b;
                let lp = if taps == 3 {
                    0.25 * lp_row(-1)[x] + 0.50 * lp_row(0)[x] + 0.25 * lp_row(1)[x]
                } else if taps == 5 {
                    (lp_row(-2)[x] + 4.0 * lp_row(-1)[x] + 6.0 * lp_row(0)[x] + 4.0 * lp_row(1)[x] + lp_row(2)[x]) * (1.0 / 16.0)
                } else {
                    (lp_row(-4)[x] + 8.0 * lp_row(-3)[x] + 28.0 * lp_row(-2)[x] + 56.0 * lp_row(-1)[x]
                        + 70.0 * lp_row(0)[x]
                        + 56.0 * lp_row(1)[x] + 28.0 * lp_row(2)[x] + 8.0 * lp_row(3)[x] + lp_row(4)[x]) * (1.0 / 256.0)
                };
                let d = lum - lp;
                let ad = d.abs();
                if ad <= thresh { continue; }
                let cored = d.signum() * (ad - thresh);
                let boost = (amount * cored).clamp(-max_delta, max_delta);
                band_px[i] = ((r + boost).clamp(0.0, 1.0) * 65535.0).round() as u16;
                band_px[i + 1] = ((g + boost).clamp(0.0, 1.0) * 65535.0).round() as u16;
                band_px[i + 2] = ((b + boost).clamp(0.0, 1.0) * 65535.0).round() as u16;
            }

            // Advance ring buffer: overwrite the oldest row with y + rad + 1 (read before modification!)
            if ly + 1 < bh {
                let next_src = (y0 + ly + rad + 1).min(h - 1);
                let evict_slot = (ly + ring_len) % ring_len;
                let next_slice = row_slice(band_px, top_halo, bot_halo, y0, y1, top_start, row_stride, next_src);
                fill_hblur_row(next_slice, &mut raw_y, &mut ring[evict_slot]);
            }
        }
    };

    let n_threads = parallel_thread_count(w * h, 100_000);
    if n_threads <= 1 || h < n_threads * (2 * rad + 2) {
        run_band(px, 0, 0, &[], &[]);
    } else {
        let band_rows = h.div_ceil(n_threads);
        // Snapshot boundary halo rows BEFORE splitting `px` mutably so bands never race at seams.
        let mut halos: Vec<(usize, usize, Vec<u16>, Vec<u16>)> = Vec::with_capacity(n_threads);
        let mut y0 = 0;
        while y0 < h {
            let y1 = (y0 + band_rows).min(h);
            let top_start = y0.saturating_sub(rad);
            let top_halo = px[top_start * row_stride..y0 * row_stride].to_vec();
            let bot_end = (y1 + rad).min(h);
            let bot_halo = px[y1 * row_stride..bot_end * row_stride].to_vec();
            halos.push((y0, top_start, top_halo, bot_halo));
            y0 = y1;
        }
        std::thread::scope(|s| {
            for (band_px, (y0, top_start, top_halo, bot_halo)) in
                px.chunks_mut(band_rows * row_stride).zip(halos.iter())
            {
                let (y0, top_start) = (*y0, *top_start);
                s.spawn(move || run_band(band_px, y0, top_start, top_halo, bot_halo));
            }
        });
    }
}

/// Clean-room 2-stage separable anti-aliasing resizer for RGB16, matching the DSP
/// architecture of Frontier S2's `FdiaBase.dll!FdiaFilmResize`:
/// 1. Per-axis Hamming-windowed sinc low-pass filter whose cutoff tracks output Nyquist
///    (`fc = 0.92 * scale`) when downscaling (`scale < 1.0`), and bypassed (identity) when
///    upscaling (`scale >= 1.0`).
/// 2. Per-axis 4-tap Catmull-Rom bicubic interpolation (`a = -0.5`).
///
/// The vertical stage processes 64-column strips (`TILE_W = 64`) so peak scratch RAM stays
/// bounded even on full-gate `3646 x 5470` scans (~4 MB vertical LPF strip instead of ~236 MB).
pub fn resize_aa_rgb16(src: &[u16], sw: usize, sh: usize, dw: usize, dh: usize) -> Vec<u16> {
    if sw == 0 || sh == 0 || dw == 0 || dh == 0 || src.len() < sw * sh * 3 {
        return vec![];
    }
    if sw == dw && sh == dh {
        return src[..sw * sh * 3].to_vec();
    }

    #[inline]
    fn sinc(x: f64) -> f64 {
        if x.abs() < 1e-12 {
            1.0
        } else {
            let px = std::f64::consts::PI * x;
            px.sin() / px
        }
    }

    /// Build symmetric Hamming-windowed sinc AA LPF kernel (`radius` taps each side, sum = 1.0).
    /// Returns `None` when `scale >= 0.9999` (identity bypass).
    fn build_lpf_kernel(scale: f64) -> Option<Vec<f32>> {
        if scale >= 0.9999 {
            return None;
        }
        let radius = 4usize.max((2.0 / scale).ceil() as usize);
        let fc = 0.92 * scale;
        let win_denom = (radius + 1) as f64;
        let mut k = Vec::with_capacity(radius * 2 + 1);
        let mut sum = 0.0f64;
        for d in -(radius as isize)..=(radius as isize) {
            let df = d as f64;
            let w = sinc(fc * df) * (0.54 + 0.46 * (std::f64::consts::PI * df / win_denom).cos());
            k.push(w);
            sum += w;
        }
        let inv = if sum.abs() > 1e-12 { 1.0 / sum } else { 1.0 };
        Some(k.into_iter().map(|v| (v * inv) as f32).collect())
    }

    /// Precompute 4-tap Catmull-Rom (`a = -0.5`) interpolation indices & weights.
    fn build_bicubic_taps(in_len: usize, out_len: usize) -> Vec<([usize; 4], [f32; 4])> {
        let scale = out_len as f64 / in_len as f64;
        let max_i = (in_len - 1) as isize;
        let mut table = Vec::with_capacity(out_len);
        for o in 0..out_len {
            let pos = (o as f64 + 0.5) / scale - 0.5;
            let base = pos.floor() as isize;
            let t = (pos - base as f64) as f32;
            let t2 = t * t;
            let t3 = t2 * t;
            let w = [
                -0.5 * t + t2 - 0.5 * t3,
                1.0 - 2.5 * t2 + 1.5 * t3,
                0.5 * t + 2.0 * t2 - 1.5 * t3,
                -0.5 * t2 + 0.5 * t3,
            ];
            let idx = [
                (base - 1).clamp(0, max_i) as usize,
                base.clamp(0, max_i) as usize,
                (base + 1).clamp(0, max_i) as usize,
                (base + 2).clamp(0, max_i) as usize,
            ];
            table.push((idx, w));
        }
        table
    }

    let x_lpf = build_lpf_kernel(dw as f64 / sw as f64);
    let y_lpf = build_lpf_kernel(dh as f64 / sh as f64);
    let x_taps = build_bicubic_taps(sw, dw);
    let y_taps = build_bicubic_taps(sh, dh);

    // Stage H: optional row LPF (reusing one row buffer per thread) + 4-tap Catmull-Rom -> `htmp` (dw x sh x 3 f32).
    let mut htmp = vec![0.0f32; dw * sh * 3];
    let sw_max = (sw - 1) as isize;
    let hstride = dw * 3;
    let run_h_band = |hband: &mut [f32], y_start: usize| {
        let bh = hband.len() / hstride;
        let mut hrow = if x_lpf.is_some() { vec![0.0f32; sw * 3] } else { Vec::new() };
        for ly in 0..bh {
            let y = y_start + ly;
            let srow = y * sw * 3;
            let drow = ly * hstride;
            if let Some(ref k) = x_lpf {
                let radius = (k.len() / 2) as isize;
                for x in 0..sw {
                    let xi = x as isize;
                    let (mut ar, mut ag, mut ab) = (0.0f32, 0.0f32, 0.0f32);
                    for (ki, &wt) in k.iter().enumerate() {
                        let sx = (xi + ki as isize - radius).clamp(0, sw_max) as usize;
                        let si = srow + sx * 3;
                        ar += src[si] as f32 * wt;
                        ag += src[si + 1] as f32 * wt;
                        ab += src[si + 2] as f32 * wt;
                    }
                    let hi = x * 3;
                    hrow[hi] = ar;
                    hrow[hi + 1] = ag;
                    hrow[hi + 2] = ab;
                }
                for (ox, (idx, w)) in x_taps.iter().enumerate() {
                    let (i0, i1, i2, i3) = (idx[0] * 3, idx[1] * 3, idx[2] * 3, idx[3] * 3);
                    let di = drow + ox * 3;
                    for c in 0..3 {
                        hband[di + c] = hrow[i0 + c] * w[0]
                            + hrow[i1 + c] * w[1]
                            + hrow[i2 + c] * w[2]
                            + hrow[i3 + c] * w[3];
                    }
                }
            } else {
                for (ox, (idx, w)) in x_taps.iter().enumerate() {
                    let (i0, i1, i2, i3) = (srow + idx[0] * 3, srow + idx[1] * 3, srow + idx[2] * 3, srow + idx[3] * 3);
                    let di = drow + ox * 3;
                    for c in 0..3 {
                        hband[di + c] = src[i0 + c] as f32 * w[0]
                            + src[i1 + c] as f32 * w[1]
                            + src[i2 + c] as f32 * w[2]
                            + src[i3 + c] as f32 * w[3];
                    }
                }
            }
        }
    };
    let nh_threads = parallel_thread_count(dw * sh, 100_000);
    if nh_threads <= 1 {
        run_h_band(&mut htmp, 0);
    } else {
        let band_rows = sh.div_ceil(nh_threads);
        std::thread::scope(|s| {
            for (bi, hband) in htmp.chunks_mut(band_rows * hstride).enumerate() {
                let y_start = bi * band_rows;
                s.spawn(move || run_h_band(hband, y_start));
            }
        });
    }

    // Stage V: tiled 64-column strips for optional vertical LPF + 4-tap Catmull-Rom -> RGB16.
    const TILE_W: usize = 64;
    let mut dst = vec![0u16; dw * dh * 3];
    let sh_max = (sh - 1) as isize;
    let htmp_ref = &htmp;
    let y_lpf_ref = &y_lpf;
    let y_taps_ref = &y_taps;
    let run_v_band = |dband: &mut [u16], oy_start: usize| {
        let bh = dband.len() / hstride;
        if bh == 0 { return; }
        let oy_end = oy_start + bh;
        let band_taps = &y_taps_ref[oy_start..oy_end];
        if let Some(ref k) = *y_lpf_ref {
            // `y_taps` indices are monotonic, so the band only needs LPF output for `[in_y0..=in_y1]`.
            let in_y0 = band_taps[0].0[0];
            let in_y1 = band_taps[bh - 1].0[3];
            let in_h = in_y1 - in_y0 + 1;
            let radius = (k.len() / 2) as isize;
            let mut vtmp = vec![0.0f32; TILE_W * in_h * 3];
            let mut x0 = 0;
            while x0 < dw {
                let tw = (dw - x0).min(TILE_W);
                let tstride = tw * 3;
                for y in in_y0..=in_y1 {
                    let yi = y as isize;
                    let vrow = (y - in_y0) * tstride;
                    for dx in 0..tw {
                        let (mut ar, mut ag, mut ab) = (0.0f32, 0.0f32, 0.0f32);
                        let col = (x0 + dx) * 3;
                        for (ki, &wt) in k.iter().enumerate() {
                            let sy = (yi + ki as isize - radius).clamp(0, sh_max) as usize;
                            let si = sy * hstride + col;
                            ar += htmp_ref[si] * wt;
                            ag += htmp_ref[si + 1] * wt;
                            ab += htmp_ref[si + 2] * wt;
                        }
                        let vi = vrow + dx * 3;
                        vtmp[vi] = ar;
                        vtmp[vi + 1] = ag;
                        vtmp[vi + 2] = ab;
                    }
                }
                for (loy, (idx, w)) in band_taps.iter().enumerate() {
                    let (r0, r1, r2, r3) = (
                        (idx[0] - in_y0) * tstride,
                        (idx[1] - in_y0) * tstride,
                        (idx[2] - in_y0) * tstride,
                        (idx[3] - in_y0) * tstride,
                    );
                    let drow = loy * hstride + x0 * 3;
                    for dx in 0..tw {
                        let o = dx * 3;
                        let di = drow + o;
                        for c in 0..3 {
                            let val = vtmp[r0 + o + c] * w[0]
                                + vtmp[r1 + o + c] * w[1]
                                + vtmp[r2 + o + c] * w[2]
                                + vtmp[r3 + o + c] * w[3];
                            dband[di + c] = val.round().clamp(0.0, 65535.0) as u16;
                        }
                    }
                }
                x0 += tw;
            }
        } else {
            let mut x0 = 0;
            while x0 < dw {
                let tw = (dw - x0).min(TILE_W);
                for (loy, (idx, w)) in band_taps.iter().enumerate() {
                    let (r0, r1, r2, r3) = (
                        idx[0] * hstride + x0 * 3,
                        idx[1] * hstride + x0 * 3,
                        idx[2] * hstride + x0 * 3,
                        idx[3] * hstride + x0 * 3,
                    );
                    let drow = loy * hstride + x0 * 3;
                    for dx in 0..tw {
                        let o = dx * 3;
                        let di = drow + o;
                        for c in 0..3 {
                            let val = htmp_ref[r0 + o + c] * w[0]
                                + htmp_ref[r1 + o + c] * w[1]
                                + htmp_ref[r2 + o + c] * w[2]
                                + htmp_ref[r3 + o + c] * w[3];
                            dband[di + c] = val.round().clamp(0.0, 65535.0) as u16;
                        }
                    }
                }
                x0 += tw;
            }
        }
    };
    let nv_threads = parallel_thread_count(dw * dh, 100_000);
    if nv_threads <= 1 {
        run_v_band(&mut dst, 0);
    } else {
        let band_rows = dh.div_ceil(nv_threads);
        std::thread::scope(|s| {
            for (bi, dband) in dst.chunks_mut(band_rows * hstride).enumerate() {
                let oy_start = bi * band_rows;
                s.spawn(move || run_v_band(dband, oy_start));
            }
        });
    }
    dst
}

/// Stage 26 (`ROTATE`): exact lossless rotation of interleaved RGB16 image.
pub fn rotate_rgb16(px: Vec<u16>, w: usize, h: usize, ori: Orientation) -> (usize, usize, Vec<u16>) {
    match ori {
        Orientation::Rot0 => (w, h, px),
        Orientation::Rot180 => {
            let n = w * h;
            let mut out = vec![0u16; n * 3];
            let n_threads = parallel_thread_count(n, 100_000);
            let px_ref = &px;
            let run_chunk = |band: &mut [u16], start_px: usize| {
                let cnt = band.len() / 3;
                for li in 0..cnt {
                    let di_px = start_px + li;
                    let si = (n - 1 - di_px) * 3;
                    let di = li * 3;
                    band[di] = px_ref[si];
                    band[di + 1] = px_ref[si + 1];
                    band[di + 2] = px_ref[si + 2];
                }
            };
            if n_threads <= 1 {
                run_chunk(&mut out, 0);
            } else {
                let chunk_px = n.div_ceil(n_threads);
                std::thread::scope(|s| {
                    for (bi, band) in out.chunks_mut(chunk_px * 3).enumerate() {
                        let start_px = bi * chunk_px;
                        s.spawn(move || run_chunk(band, start_px));
                    }
                });
            }
            (w, h, out)
        }
        Orientation::Rot90Cw => {
            let (ow, oh) = (h, w);
            let mut out = vec![0u16; ow * oh * 3];
            let n_threads = parallel_thread_count(w * h, 100_000);
            let px_ref = &px;
            let row_stride = ow * 3;
            let run_band = |band: &mut [u16], oy_start: usize| {
                let bh = band.len() / row_stride;
                let mut ox0 = 0;
                while ox0 < ow {
                    let ox1 = (ox0 + 32).min(ow);
                    for loy in 0..bh {
                        let sx = oy_start + loy;
                        let drow = loy * ow;
                        for ox in ox0..ox1 {
                            let sy = h - 1 - ox;
                            let si = (sy * w + sx) * 3;
                            let di = (drow + ox) * 3;
                            band[di] = px_ref[si];
                            band[di + 1] = px_ref[si + 1];
                            band[di + 2] = px_ref[si + 2];
                        }
                    }
                    ox0 = ox1;
                }
            };
            if n_threads <= 1 {
                run_band(&mut out, 0);
            } else {
                let band_rows = oh.div_ceil(n_threads);
                std::thread::scope(|s| {
                    for (bi, band) in out.chunks_mut(band_rows * row_stride).enumerate() {
                        let oy_start = bi * band_rows;
                        s.spawn(move || run_band(band, oy_start));
                    }
                });
            }
            (ow, oh, out)
        }
        Orientation::Rot270Cw => {
            let (ow, oh) = (h, w);
            let mut out = vec![0u16; ow * oh * 3];
            let n_threads = parallel_thread_count(w * h, 100_000);
            let px_ref = &px;
            let row_stride = ow * 3;
            let run_band = |band: &mut [u16], oy_start: usize| {
                let bh = band.len() / row_stride;
                let mut ox0 = 0;
                while ox0 < ow {
                    let ox1 = (ox0 + 32).min(ow);
                    for loy in 0..bh {
                        let sx = w - 1 - (oy_start + loy);
                        let drow = loy * ow;
                        for ox in ox0..ox1 {
                            let sy = ox;
                            let si = (sy * w + sx) * 3;
                            let di = (drow + ox) * 3;
                            band[di] = px_ref[si];
                            band[di + 1] = px_ref[si + 1];
                            band[di + 2] = px_ref[si + 2];
                        }
                    }
                    ox0 = ox1;
                }
            };
            if n_threads <= 1 {
                run_band(&mut out, 0);
            } else {
                let band_rows = oh.div_ceil(n_threads);
                std::thread::scope(|s| {
                    for (bi, band) in out.chunks_mut(band_rows * row_stride).enumerate() {
                        let oy_start = bi * band_rows;
                        s.spawn(move || run_band(band, oy_start));
                    }
                });
            }
            (ow, oh, out)
        }
    }
}

impl Renderer for SimplePositive {
    fn name(&self) -> String {
        let fp = &self.frontier;
        format!(
            "frontier-v4(scene={},tone={},hi={},sh={},ht={},sharp={},sat={},ch={},green={},mono={},rot={},adjust={:?})",
            fp.scene.as_str(),
            fp.tone.as_str(),
            fp.highlight,
            fp.shadow,
            fp.hypertone.as_str(),
            fp.sharpness,
            fp.saturation,
            fp.film_channel.as_str(),
            if fp.green_shift { "on" } else { "off" },
            fp.monotone.as_str(),
            fp.orientation.degrees(),
            self.adjust
        )
    }

    fn render_with_dims(&self, f: &Frame10) -> (usize, usize, Vec<u16>) {
        self.render_with_dims_using_stats(f, f)
    }

    fn render_with_dims_using_stats(&self, f: &Frame10, rf: &Frame10) -> (usize, usize, Vec<u16>) {
        let n_stats = f.w * f.h;
        let n = rf.w * rf.h;
        if n_stats == 0 || n == 0 { return (0, 0, vec![]); }
        let fp = self.frontier.clamped();
        let is_neg = !self.invert;
        let use_frontier_color = is_neg
            && matches!(fp.film_channel, FilmChannel::Fuji | FilmChannel::Kodak)
            && fp.monotone == MonotoneMode::Off;
        let use_frontier_toning = use_frontier_color && fp.green_shift;

        // Pass 1: Subsampled interior Setup analysis (~300x450 grid — identical statistics on prescan & Mode 2!)
        // Skip outer border (`border_inset_pct`, default 4%) on real frames so slightly misaligned
        // carrier mask edges or wide-gate black borders never poison histograms.
        let inset = self.border_inset_pct.min(25) as usize;
        let (bx, by) = if f.w >= 100 && f.h >= 100 { (f.w * inset / 100, f.h * inset / 100) } else { (0, 0) };
        let step = ((f.w.max(f.h) / 360).max(1)).min(8);
        let cx_f = f.w as f64 * 0.5;
        let cy_f = f.h as f64 * 0.5;
        let inv_rx = 1.0 / (f.w as f64 * 0.24).max(1.0);
        let inv_ry = 1.0 / (f.h as f64 * 0.24).max(1.0);

        let is_carrier_artifact_px = |r0: f32, g0: f32, b0: f32| -> bool {
            f.w >= 100
                && f.h >= 100
                && if is_neg {
                    (r0 < 22.0 && g0 < 22.0 && b0 < 22.0)
                        || (r0 > 840.0 && g0 > 840.0 && b0 > 840.0)
                        || r0 > 960.0
                        || g0 > 960.0
                        || b0 > 960.0
                } else {
                    (r0 >= 980.0 && g0 >= 980.0 && b0 >= 980.0)
                        || (r0 <= 8.0 && g0 <= 8.0 && b0 <= 8.0)
                }
        };

        let use_pd_space = is_neg && self.density_span > 0.0;
        let (dark_frac, bright_frac, total_s2, mut out);

        if use_pd_space {
            // Fixed-scale 12-bit DippA (512 codes/D) Frontier S2 CNegaSetup -> FdiaPreference pipeline.
            // Eliminates per-frame independent RGB min-max stretching and lo/hi slope trims completely.
            let mut hists_dp12 = [[0.0f64; 4096]; 3];
            let mut hists_dp12_raw = [[0.0f64; 4096]; 3];
            let mut tot_full = 0.0f64;
            let mut tot_raw = 0.0f64;

            for y in (by..f.h - by).step_by(step) {
                let row = y * f.w;
                for x in (bx..f.w - bx).step_by(step) {
                    let idx = (row + x) * 3;
                    let r0 = (f.rgb[idx] & 0x3ff) as f32;
                    let g0 = (f.rgb[idx + 1] & 0x3ff) as f32;
                    let b0 = (f.rgb[idx + 2] & 0x3ff) as f32;
                    let dp12 = input_dippa12_with(r0, g0, b0, self.nega_profile, self.color_boost, &self.nega_input);
                    for c in 0..3 {
                        let bin = dp12[c].round().clamp(0.0, 4095.0) as usize;
                        hists_dp12_raw[c][bin] += 1.0;
                    }
                    tot_raw += 1.0;
                    if !is_carrier_artifact_px(r0, g0, b0) {
                        for c in 0..3 {
                            let bin = dp12[c].round().clamp(0.0, 4095.0) as usize;
                            hists_dp12[c][bin] += 1.0;
                        }
                        tot_full += 1.0;
                    }
                }
            }
            let filter_carrier = f.w >= 100 && f.h >= 100 && tot_full >= tot_raw * 0.15;
            if !filter_carrier {
                hists_dp12 = hists_dp12_raw;
                tot_full = tot_raw;
            }

            // Stage 2: FILM_END — linear per-channel roll alignment (slope + offset, identical on prescans & fine scans)
            let (fe_slope, off_filmend, base12) = compute_film_end_transform_12(self.roll_base, &hists_dp12, tot_full);
            let base_fe = [
                base12[0] * fe_slope[0] + off_filmend[0],
                base12[1] * fe_slope[1] + off_filmend[1],
                base12[2] * fe_slope[2] + off_filmend[2],
            ];
            let base_fe_avg = (base_fe[0] + base_fe[1] + base_fe[2]) * (1.0 / 3.0);
            let base_uo_g = base_fe[1];

            // Stage 3a: Post-FILM_END mean for luminance zone partitioning
            let mut sum_fe = [0.0f64; 3];
            let mut cnt_fe = 0.0f64;
            for y in (by..f.h - by).step_by(step) {
                let row = y * f.w;
                for x in (bx..f.w - bx).step_by(step) {
                    let idx = (row + x) * 3;
                    let r0 = (f.rgb[idx] & 0x3ff) as f32;
                    let g0 = (f.rgb[idx + 1] & 0x3ff) as f32;
                    let b0 = (f.rgb[idx + 2] & 0x3ff) as f32;
                    if filter_carrier && is_carrier_artifact_px(r0, g0, b0) {
                        continue;
                    }
                    let dp12 = input_dippa12_with(r0, g0, b0, self.nega_profile, self.color_boost, &self.nega_input);
                    sum_fe[0] += (dp12[0] * fe_slope[0] + off_filmend[0]) as f64;
                    sum_fe[1] += (dp12[1] * fe_slope[1] + off_filmend[1]) as f64;
                    sum_fe[2] += (dp12[2] * fe_slope[2] + off_filmend[2]) as f64;
                    cnt_fe += 1.0;
                }
            }
            let mean_fe = if cnt_fe > 0.0 {
                [
                    (sum_fe[0] / cnt_fe) as f32,
                    (sum_fe[1] / cnt_fe) as f32,
                    (sum_fe[2] / cnt_fe) as f32,
                ]
            } else {
                [512.0; 3]
            };
            let mean_fe_avg = (mean_fe[0] + mean_fe[1] + mean_fe[2]) * (1.0 / 3.0);

            let tables_ref = self.frontier_tables.as_deref();

            // Stage 3b: GRAY_BALANCE (`NegaAwb`) — exact `NegaAwbParam.dat` model when loaded,
            // falling back to clean-room green-anchored additive shift otherwise.
            // (`FdiaSetup.dll` leaves roll dye-gamma balance to `FILM_END` slope and applies ~±0..20 codes).
            let wb_str = if fp.awb_high {
                self.wb_strength.max(0.85)
            } else {
                self.wb_strength
            };
            let chroma_sig = if self.roll_base.is_some() { 75.0 } else { 55.0 };
            let d_awb = if let Some(awb_model) = tables_ref.and_then(|t| t.nega_awb.as_deref()) {
                if wb_str > 0.0 && f.w >= 64 && f.h >= 64 {
                    // 5%-cropped post-FILM_END 12-bit analysis image (downsampled to <= 324x218 prescan grid)
                    let dy = (f.h * 5) / 100;
                    let dx = (f.w * 5) / 100;
                    let ch = f.h.saturating_sub(2 * dy).max(1);
                    let cw = f.w.saturating_sub(2 * dx).max(1);
                    let aw = cw.min(324);
                    let ah = ch.min(218);
                    let mut awb_img = vec![[0u16; 3]; aw * ah];
                    let mut raw_r_sum = 0.0f64;
                    let mut raw_g_sum = 0.0f64;
                    let mut raw_cnt = 0.0f64;
                    for ay in 0..ah {
                        let y0 = dy + (ay * ch) / ah;
                        let y1 = (dy + ((ay + 1) * ch) / ah).max(y0 + 1).min(f.h - dy);
                        for ax in 0..aw {
                            let x0 = dx + (ax * cw) / aw;
                            let x1 = (dx + ((ax + 1) * cw) / aw).max(x0 + 1).min(f.w - dx);
                            let mut sr = 0.0f64;
                            let mut sg = 0.0f64;
                            let mut sb = 0.0f64;
                            let mut c = 0.0f64;
                            for y in y0..y1 {
                                let row = y * f.w;
                                for x in x0..x1 {
                                    let idx = (row + x) * 3;
                                    let r0 = (f.rgb[idx] & 0x3ff) as f32;
                                    let g0 = (f.rgb[idx + 1] & 0x3ff) as f32;
                                    let b0 = (f.rgb[idx + 2] & 0x3ff) as f32;
                                    let dp12 = input_dippa12_with(r0, g0, b0, self.nega_profile, self.color_boost, &self.nega_input);
                                    raw_r_sum += dp12[0] as f64;
                                    raw_g_sum += dp12[1] as f64;
                                    raw_cnt += 1.0;
                                    sr += (dp12[0] * fe_slope[0] + off_filmend[0] + 512.0).clamp(0.0, 4095.0) as f64;
                                    sg += (dp12[1] * fe_slope[1] + off_filmend[1] + 512.0).clamp(0.0, 4095.0) as f64;
                                    sb += (dp12[2] * fe_slope[2] + off_filmend[2] + 512.0).clamp(0.0, 4095.0) as f64;
                                    c += 1.0;
                                }
                            }
                            if c > 0.0 {
                                awb_img[ay * aw + ax] = [
                                    (sr / c).round().clamp(0.0, 4095.0) as u16,
                                    (sg / c).round().clamp(0.0, 4095.0) as u16,
                                    (sb / c).round().clamp(0.0, 4095.0) as u16,
                                ];
                            }
                        }
                    }
                    let avg_rg = if raw_cnt > 0.0 { [raw_r_sum / raw_cnt, raw_g_sum / raw_cnt] } else { [512.0, 512.0] };
                    let fe12 = [base12[0].round() as i32, base12[1].round() as i32, base12[2].round() as i32];
                    let gb = crate::frontier_setup::compute_nega_awb(&awb_img, aw, ah, avg_rg, fe12, awb_model);
                    [gb[0] as f32, 0.0, gb[2] as f32]
                } else {
                    [0.0; 3]
                }
            } else if wb_str > 0.0 && f.w >= 64 && f.h >= 64 {
                let mut w_all = 0.0f64;
                let mut dr_all = 0.0f64;
                let mut db_all = 0.0f64;
                let mut strict_cnt = 0.0f64;
                let mut valid_cnt = 0.0f64;
                // 3 luminance bands: lower, middle, upper
                let mut bw = [0.0f64; 3];
                let mut bdr = [0.0f64; 3];
                let mut bdb = [0.0f64; 3];

                for y in (by..f.h - by).step_by(step) {
                    let row = y * f.w;
                    for x in (bx..f.w - bx).step_by(step) {
                        let idx = (row + x) * 3;
                        let r0 = (f.rgb[idx] & 0x3ff) as f32;
                        let g0 = (f.rgb[idx + 1] & 0x3ff) as f32;
                        let b0 = (f.rgb[idx + 2] & 0x3ff) as f32;
                        if filter_carrier && is_carrier_artifact_px(r0, g0, b0) {
                            continue;
                        }
                        let dp12 = input_dippa12_with(r0, g0, b0, self.nega_profile, self.color_boost, &self.nega_input);
                        let r = dp12[0] * fe_slope[0] + off_filmend[0];
                        let g = dp12[1] * fe_slope[1] + off_filmend[1];
                        let b = dp12[2] * fe_slope[2] + off_filmend[2];
                        let lum = (r + g + b) * (1.0 / 3.0);
                        let max_ch = r.max(g).max(b);
                        if lum < base_fe_avg + 50.0 || max_ch > 2400.0 {
                            continue;
                        }
                        let chroma = (r - g).abs().max((b - g).abs()).max((r - b).abs());
                        let w = 1.0 / (1.0 + ((chroma as f64) / chroma_sig).powi(2));
                        let dr = (g - r) as f64;
                        let db = (g - b) as f64;
                        w_all += w;
                        dr_all += w * dr;
                        db_all += w * db;
                        valid_cnt += 1.0;
                        if chroma < 65.0 {
                            strict_cnt += 1.0;
                        }
                        let band = if lum < mean_fe_avg - 80.0 {
                            0
                        } else if lum > mean_fe_avg + 80.0 {
                            2
                        } else {
                            1
                        };
                        bw[band] += w;
                        bdr[band] += w * dr;
                        bdb[band] += w * db;
                    }
                }

                if valid_cnt > 16.0 && w_all > 1.0 {
                    let raw_dr = (dr_all / w_all) as f32;
                    let raw_db = (db_all / w_all) as f32;
                    // Inter-tonal illuminant consistency across active bands
                    let mut band_pts: Vec<(f32, f32)> = Vec::with_capacity(3);
                    for b in 0..3 {
                        if bw[b] >= (valid_cnt * 0.04).max(4.0) {
                            band_pts.push(((bdr[b] / bw[b]) as f32, (bdb[b] / bw[b]) as f32));
                        }
                    }
                    let mut band_spread = 0.0f32;
                    for i in 0..band_pts.len() {
                        for j in (i + 1)..band_pts.len() {
                            let d = (band_pts[i].0 - band_pts[j].0).hypot(band_pts[i].1 - band_pts[j].1);
                            if d > band_spread {
                                band_spread = d;
                            }
                        }
                    }
                    let mut consistency = if band_spread > 45.0 {
                        (1.0 - (band_spread - 45.0) / 110.0).clamp(0.0, 1.0)
                    } else {
                        1.0
                    };
                    if self.roll_base.is_some_and(|rb| rb.frame_count >= 2) {
                        consistency = consistency.max(0.35);
                    }
                    let strict_frac = (strict_cnt / valid_cnt) as f32;
                    let wt_frac = (w_all / (valid_cnt * 0.35).max(1.0)) as f32;
                    let raw_nc = (strict_frac / 0.18).clamp(0.0, 1.0) * wt_frac.clamp(0.0, 1.0);
                    let neutral_conf = if fp.awb_high { raw_nc.max(0.25) } else { raw_nc };
                    let eff_gain = wb_str * consistency * neutral_conf;
                    let exp_above_base = mean_fe_avg - base_fe_avg;
                    let lim = if fp.awb_high {
                        90.0
                    } else if self.roll_base.is_some() {
                        55.0
                    } else {
                        50.0
                    };
                    apply_nega_awb_guards(raw_dr, raw_db, exp_above_base, eff_gain, lim)
                } else {
                    [0.0; 3]
                }
            } else {
                [0.0; 3]
            };

            // Stage 4: Pre-AE `UNDER_OVER` transform on BaseDensity and interior pixels (`0x100536b1`).
            // Guarded to real-sized frames (`>= 64x64`) alongside `GRAY_BALANCE`, `delta_scene`, and `CONTRAST`.
            let ou_w = if f.w >= 64 && f.h >= 64 { fp.over_under.weight() } else { 0.0 };
            let base_uo = [
                under_over_dippa12_for_base_with_tables(base_fe[0] + d_awb[0], base_uo_g, ou_w, tables_ref),
                under_over_dippa12_for_base_with_tables(base_fe[1] + d_awb[1], base_uo_g, ou_w, tables_ref),
                under_over_dippa12_for_base_with_tables(base_fe[2] + d_awb[2], base_uo_g, ou_w, tables_ref),
            ];

            // Stage 5: `DENSITY` (`NegaAe`) on post-(`FILM_END + GRAY_BALANCE + UNDER_OVER`) luminance
            let mut lum_hist = [0.0f64; 4096];
            let mut lum_sum = 0.0f64;
            let mut lum_cnt = 0.0f64;
            let mut cnt_chroma = 0.0f64;
            let mut ctr_sum = 0.0f64;
            let mut ctr_w = 0.0f64;
            let mut sur_sum = 0.0f64;
            let mut sur_w = 0.0f64;
            let mut skin_sum = 0.0f64;
            let mut skin_w = 0.0f64;
            let pre_shift = [
                off_filmend[0] + d_awb[0],
                off_filmend[1] + d_awb[1],
                off_filmend[2] + d_awb[2],
            ];

            for y in (by..f.h - by).step_by(step) {
                let dy = (y as f64 - cy_f) * inv_ry;
                let row = y * f.w;
                for x in (bx..f.w - bx).step_by(step) {
                    let idx = (row + x) * 3;
                    let r0 = (f.rgb[idx] & 0x3ff) as f32;
                    let g0 = (f.rgb[idx + 1] & 0x3ff) as f32;
                    let b0 = (f.rgb[idx + 2] & 0x3ff) as f32;
                    if filter_carrier && is_carrier_artifact_px(r0, g0, b0) {
                        continue;
                    }
                    let dp12 = input_dippa12_with(r0, g0, b0, self.nega_profile, self.color_boost, &self.nega_input);
                    let r = under_over_dippa12_for_base(dp12[0] * fe_slope[0] + pre_shift[0], base_uo_g, ou_w);
                    let g = under_over_dippa12_for_base(dp12[1] * fe_slope[1] + pre_shift[1], base_uo_g, ou_w);
                    let b = under_over_dippa12_for_base(dp12[2] * fe_slope[2] + pre_shift[2], base_uo_g, ou_w);
                    let drg = r - g;
                    let dgb = g - b;
                    let dbr = b - r;
                    // Clean-room mirror of FdiaSetup.dll 0x10030ed8 (`0x3004c`): count colorful pixels using the
                    // RGB chroma-squared invariant `(r-g)^2 + (g-b)^2 + (b-r)^2 >= 95^2` in 12-bit DippA.
                    if drg * drg + dgb * dgb + dbr * dbr >= 9_025.0 {
                        cnt_chroma += 1.0;
                    }
                    let lum = (r + g + b) * (1.0 / 3.0);
                    let bin = lum.round().clamp(0.0, 4095.0) as usize;
                    lum_hist[bin] += 1.0;
                    lum_sum += lum as f64;
                    lum_cnt += 1.0;

                    let dx = (x as f64 - cx_f) * inv_rx;
                    let wc = (-0.80 * (dx * dx + dy * dy)).exp();
                    ctr_sum += lum as f64 * wc;
                    ctr_w += wc;
                    let ws = 1.0 - wc;
                    sur_sum += lum as f64 * ws;
                    sur_w += ws;

                    if fp.skin_weight && r > g + 18.0 && g > b + 12.0 && (r - b) < 260.0 {
                        skin_sum += lum as f64 * wc;
                        skin_w += wc;
                    }
                }
            }

            let d_mean = if lum_cnt > 0.0 { (lum_sum / lum_cnt) as f32 } else { 764.0 };
            let d_min = percentile_hist_f64(&lum_hist, lum_cnt, 1.0);
            let d_max = percentile_hist_f64(&lum_hist, lum_cnt, 99.0);
            let mut cnt_ext = 0.0f64;
            for (bin, &c) in lum_hist.iter().enumerate() {
                if c <= 0.0 { continue; }
                let v = bin as f32;
                if (v - d_mean).abs() > 220.0 { cnt_ext += c; }
            }
            let extreme_pct = if lum_cnt > 0.0 { (100.0 * cnt_ext / lum_cnt) as f32 } else { 0.0 };
            let chroma_pct = if lum_cnt > 0.0 { (100.0 * cnt_chroma / lum_cnt) as f32 } else { 0.0 };
            let contrast_damp_pct = chroma_pct.max(extreme_pct);
            let d_center = if ctr_w > 0.0 { (ctr_sum / ctr_w) as f32 } else { d_mean };
            let d_surround = if sur_w > 0.0 { (sur_sum / sur_w) as f32 } else { d_mean };

            let mut delta_scene = 0.0f32;
            let mut scene_ch_bias_12 = [0.0f32; 3];
            let mut scene_sh_ctrl = 0.0f32;
            let mut scene_mid_ctrl = 0.0f32;
            let mut scene_hi_ctrl = 0.0f32;
            let mut scene_shoulder_add = 0.0f32;

            // Optional skin-tone stabilization for portraits
            if f.w >= 64 && f.h >= 64 && fp.skin_weight && skin_w > ctr_w * 0.08 {
                let d_skin = (skin_sum / skin_w) as f32;
                if d_skin < d_mean + 20.0 {
                    delta_scene -= ((d_mean + 25.0 - d_skin) * 0.25).clamp(0.0, 35.0);
                }
            }

            match fp.scene {
                SceneMode::Normal => {}
                SceneMode::Cloudy => {
                    scene_ch_bias_12[0] += 10.0;
                    scene_ch_bias_12[1] += 2.0;
                    scene_ch_bias_12[2] -= 10.0;
                    scene_mid_ctrl = 0.10;
                }
                SceneMode::Backlight => {
                    let diff = (d_surround - d_center).clamp(60.0, 700.0);
                    let lift = (diff * 0.65).clamp(75.0, 420.0);
                    delta_scene -= lift;
                    scene_sh_ctrl = -0.25;
                    scene_hi_ctrl = -0.20;
                    scene_shoulder_add = 0.12;
                }
                SceneMode::Strobe => {
                    if d_center > d_surround {
                        delta_scene += 25.0;
                    }
                    scene_hi_ctrl = -0.25;
                    scene_sh_ctrl = -0.15;
                    scene_shoulder_add = 0.14;
                    scene_ch_bias_12[0] += 7.0;
                    scene_ch_bias_12[2] -= 7.0;
                }
            }

            // Clean-room Frontier `NegaAe` metering (area-suppressed 8×8×8 color-cube clustering,
            // achromatic background mask, 12% RGB tails, zone fractions, and resolution-invariant edges).
            let d_ae = if let Some(t) = tables_ref.filter(|t| t.nega_ae.is_some()) {
                if f.w >= 64 && f.h >= 64 {
                    // Build post-(FILM_END + GRAY_BALANCE + UNDER_OVER) 12-bit image for official NegaAeParam
                    let aw = f.w.min(324);
                    let ah = f.h.min(218);
                    let mut ae_rgb = vec![0u16; aw * ah * 3];
                    for ay in 0..ah {
                        let y0 = (ay * f.h) / ah;
                        let y1 = (((ay + 1) * f.h) / ah).max(y0 + 1).min(f.h);
                        for ax in 0..aw {
                            let x0 = (ax * f.w) / aw;
                            let x1 = (((ax + 1) * f.w) / aw).max(x0 + 1).min(f.w);
                            let mut sr = 0.0f64;
                            let mut sg = 0.0f64;
                            let mut sb = 0.0f64;
                            let mut c = 0.0f64;
                            for y in y0..y1 {
                                let row = y * f.w;
                                for x in x0..x1 {
                                    let idx = (row + x) * 3;
                                    let r0 = (f.rgb[idx] & 0x3ff) as f32;
                                    let g0 = (f.rgb[idx + 1] & 0x3ff) as f32;
                                    let b0 = (f.rgb[idx + 2] & 0x3ff) as f32;
                                    let dp12 = input_dippa12_with(r0, g0, b0, self.nega_profile, self.color_boost, &self.nega_input);
                                    sr += under_over_dippa12_for_base_with_tables(dp12[0] * fe_slope[0] + pre_shift[0], base_uo_g, ou_w, Some(t)) as f64;
                                    sg += under_over_dippa12_for_base_with_tables(dp12[1] * fe_slope[1] + pre_shift[1], base_uo_g, ou_w, Some(t)) as f64;
                                    sb += under_over_dippa12_for_base_with_tables(dp12[2] * fe_slope[2] + pre_shift[2], base_uo_g, ou_w, Some(t)) as f64;
                                    c += 1.0;
                                }
                            }
                            if c > 0.0 {
                                let p = (ay * aw + ax) * 3;
                                ae_rgb[p] = (sr / c).round().clamp(0.0, 4095.0) as u16;
                                ae_rgb[p + 1] = (sg / c).round().clamp(0.0, 4095.0) as u16;
                                ae_rgb[p + 2] = (sb / c).round().clamp(0.0, 4095.0) as u16;
                            }
                        }
                    }
                    let ae_res = crate::frontier_setup::compute_nega_ae(&ae_rgb, aw, ah, false, t);
                    let scene_adj = if fp.scene == SceneMode::Normal { 0.0 } else { delta_scene };
                    ae_res.map(|r| r.density_code as f32).unwrap_or(d_mean + 38.0) + scene_adj
                } else {
                    d_mean + 38.0 + delta_scene
                }
            } else {
                let (d_ae_base, ae_delta) = if f.w >= 64 && f.h >= 64 {
                    estimate_nega_ae_12(
                        &f.rgb, f.w, f.h, inset, filter_carrier, is_carrier_artifact_px,
                        self.nega_profile, self.color_boost, &self.nega_input,
                        fe_slope, pre_shift, base_uo_g, ou_w,
                    )
                    .unwrap_or((d_mean, 0.0))
                } else {
                    (d_mean, 10.0)
                };
                d_ae_base + ae_delta + delta_scene
            };
            let d_shift = 512.0 - d_ae;

            // Unused on the PD-space path (kept initialized for the slide/legacy branch below).
            dark_frac = 0.0;
            bright_frac = 0.0;
            total_s2 = 0.0;

            // Stage 6 & 7: BLSL + DCMY (pure additive in 12-bit DippA)
            let blsl_master = if use_frontier_toning && tables_ref.is_none() {
                FRONTIER_BLSL_MASTER_BALANCE_12
            } else {
                [0.0; 3]
            };
            let adj_12 = self.adjust.hub_offset_rgb();

            // Stage 8: CONTRAST — exact NegaRefParam.dat @0x208a curve (`288..416` above post-UNDER_OVER base),
            // staying at 1.000x on normal/high-contrast daylight frames and boosting thin negatives up to 1.333x.
            let c_gain = if f.w >= 64 && f.h >= 64 {
                nega_under_contrast_gain(d_ae - base_uo[1], contrast_damp_pct, ou_w)
            } else {
                1.0
            };

            // Stage 9: CONTRAST_KEY (`TonePreset` + manual Highlight/Shadow)
            let (t_sh, t_mid, t_hi) = fp.tone.deltas();
            let sh_ctrl = t_sh + (fp.shadow as f32 * 0.045) + scene_sh_ctrl;
            let mid_ctrl = t_mid + scene_mid_ctrl;
            let hi_ctrl = t_hi + (fp.highlight as f32 * 0.045) + scene_hi_ctrl;
            let eff_shoulder = (self.shoulder_k + scene_shoulder_add + (-hi_ctrl).max(0.0) * 0.15).max(0.0);
            let k_scale = (self.density_span / 4.65).clamp(0.55, 1.65);

            // Split Stages 2..12 into:
            //   - `d10_luts`: 12-bit DippA -> post-RANGE_ADJ / 12TO10 10-bit DippA (`0..=1023`)
            //   - `stdtone_luts`: 10-bit DippA (`0..1023`) -> EZ2PD
            // so `HYPER_TONE` runs in 10-bit DippA log-density space *before* `STDTONE` (matching `IceScript.ini`).
            const LUT_N: usize = 4096;
            const ST_N: usize = 1024;
            let mut d10_luts = [[0.0f32; LUT_N]; 3];
            let mut stdtone_luts = [[0.0f32; ST_N]; 3];
            for c in 0..3 {
                let sl = fe_slope[c];
                let pre = pre_shift[c];
                let post = d_shift + blsl_master[c] + scene_ch_bias_12[c] + adj_12[c];
                for k in 0..LUT_N {
                    let mut x = under_over_dippa12_for_base_with_tables(k as f32 * sl + pre, base_uo_g, ou_w, tables_ref);
                    x += post;
                    x = 512.0 + c_gain * (x - 512.0);
                    x = apply_contrast_key_12(x, sh_ctrl, mid_ctrl, hi_ctrl);
                    d10_luts[c][k] = (0.875 * x + 64.0).clamp(0.0, 1023.0);
                }
                for k in 0..ST_N {
                    stdtone_luts[c][k] = if use_frontier_toning {
                        tables_ref
                            .and_then(|t| t.eval_stdtone_pd(c, k as f32))
                            .unwrap_or_else(|| frontier_stdtone_pd_dippa10(c, k as f32, k_scale, eff_shoulder, true))
                    } else {
                        frontier_stdtone_pd_dippa10(c, k as f32, k_scale, eff_shoulder, false)
                    };
                }
            }

            // Stage 17 (`HYPER_TONE`, IceScript.ini order: pre-STDTONE in 10-bit DippA log-density space)
            // Independent shadow (`d10_p01 < 272`) and highlight (`d10_p99 > 792`) triggers matching
            // Frontier `FdiaSetup.dll` (`TBL / 4.0` in 10-bit DippA units).
            let d10_p01 = 0.875 * (512.0 + c_gain * (d_min - d_ae)) + 64.0;
            let d10_p99 = 0.875 * (512.0 + c_gain * (d_max - d_ae)) + 64.0;
            let use_fuji_auto_ht = tables_ref.and_then(|t| t.hypertone_base.as_ref()).is_some()
                && rf.w >= 16 && rf.h >= 16 && fp.hypertone == HypertoneLevel::Auto;
            let (ht_sh_codes, ht_hi_codes) = if !use_fuji_auto_ht && rf.w >= 16 && rf.h >= 16 && fp.hypertone != HypertoneLevel::Off {
                let auto_sh = if d10_p01 < 272.0 {
                    let excess = (271.0 - d10_p01).max(0.0);
                    let entry = ((272.0 - d10_p01) * 0.5).clamp(0.0, 1.0);
                    let entry_s = entry * entry * (3.0 - 2.0 * entry);
                    entry_s * 60.0 + 145.0 * (1.0 - (-excess * (1.0 / 30.0)).exp())
                } else {
                    0.0
                };
                let auto_hi = if d10_p99 > 792.0 {
                    let excess = (d10_p99 - 794.0).max(0.0);
                    let entry = ((d10_p99 - 792.0) * (1.0 / 6.0)).clamp(0.0, 1.0);
                    let entry_s = entry * entry * (3.0 - 2.0 * entry);
                    entry_s * 90.0 + 155.0 * (1.0 - (-excess * (1.0 / 60.0)).exp())
                } else {
                    0.0
                };
                match fp.hypertone {
                    HypertoneLevel::Off => (0.0f32, 0.0f32),
                    HypertoneLevel::Low => (85.0, 95.0),
                    HypertoneLevel::Normal => (145.0, 165.0),
                    HypertoneLevel::High => (205.0, 240.0),
                    HypertoneLevel::Auto => match fp.scene {
                        SceneMode::Backlight => (auto_sh.max(150.0), auto_hi.max(130.0)),
                        SceneMode::Strobe => (auto_sh.max(115.0), auto_hi.max(175.0)),
                        _ => (auto_sh, auto_hi),
                    },
                }
            } else {
                (0.0f32, 0.0f32)
            };

            let ht_map = if ht_sh_codes > 0.5 || ht_hi_codes > 0.5 {
                let scale = ((rf.w.max(rf.h) as f32) / 160.0).ceil().max(1.0) as usize;
                let sw = rf.w.div_ceil(scale);
                let sh = rf.h.div_ceil(scale);
                let mut small = vec![0.0f32; sw * sh];
                for sy in 0..sh {
                    let y0 = sy * scale;
                    let y1 = (y0 + scale).min(rf.h);
                    let y_step = ((y1 - y0) / 2).max(1);
                    for sx in 0..sw {
                        let x0 = sx * scale;
                        let x1 = (x0 + scale).min(rf.w);
                        let x_step = ((x1 - x0) / 2).max(1);
                        let mut acc = 0.0f32;
                        let mut cnt = 0u32;
                        let mut y = y0;
                        while y < y1 {
                            let row = y * rf.w;
                            let mut x = x0;
                            while x < x1 {
                                let i = (row + x) * 3;
                                let r0 = (rf.rgb[i] & 0x3ff) as f32;
                                let g0 = (rf.rgb[i + 1] & 0x3ff) as f32;
                                let b0 = (rf.rgb[i + 2] & 0x3ff) as f32;
                                let dp12 = input_dippa12_with(r0, g0, b0, self.nega_profile, self.color_boost, &self.nega_input);
                                let l0 = d10_luts[0][dp12[0].round().clamp(0.0, 4095.0) as usize];
                                let l1 = d10_luts[1][dp12[1].round().clamp(0.0, 4095.0) as usize];
                                let l2 = d10_luts[2][dp12[2].round().clamp(0.0, 4095.0) as usize];
                                acc += 0.3125 * l0 + 0.3750 * l1 + 0.3125 * l2;
                                cnt += 1;
                                x += x_step;
                            }
                            y += y_step;
                        }
                        small[sy * sw + sx] = if cnt > 0 { acc / cnt as f32 } else { 512.0 };
                    }
                }
                let radius = (sw.min(sh) / 18).clamp(3, 14);
                let mut ht_tbl = [0.0f32; 1024];
                if ht_sh_codes > 0.5 {
                    for k in 0..512 {
                        let t = (512.0 - k as f32) * (1.0 / 512.0);
                        ht_tbl[k] = ht_sh_codes * t.powf(2.2);
                    }
                }
                if ht_hi_codes > 0.5 {
                    for k in 513..1024 {
                        let t = (k as f32 - 512.0) * (1.0 / 511.0);
                        ht_tbl[k] = -ht_hi_codes * t.powf(1.78);
                    }
                }
                Some((sw, sh, blur_grid(&small, sw, sh, radius), ht_tbl))
            } else {
                None
            };

            #[inline(always)]
            fn eval_stdtone_lerp(lut: &[f32; 1024], d10: f32) -> f32 {
                let d = d10.clamp(0.0, 1023.0);
                let i0 = d.floor() as usize;
                let i1 = (i0 + 1).min(1023);
                let frac = d - i0 as f32;
                lut[i0] + (lut[i1] - lut[i0]) * frac
            }

            // Streaming parallel pixel pass aligned on exact full-row boundaries for bit-identical
            // serial vs parallel output with density-domain HYPER_TONE.
            out = vec![0u16; n * 3];
            let rw = rf.w;
            let rh = rf.h;
            let row_stride = rw * 3;
            let prof_ref = &self.nega_input;
            let d10_ref = &d10_luts;
            let st_ref = &stdtone_luts;

            if use_fuji_auto_ht {
                let mut d10_buf = vec![0u16; n * 3];
                let mut hist256 = [0u64; 256];
                for i in 0..n {
                    let base = i * 3;
                    let r0 = (rf.rgb[base] & 0x3ff) as f32;
                    let g0 = (rf.rgb[base + 1] & 0x3ff) as f32;
                    let b0 = (rf.rgb[base + 2] & 0x3ff) as f32;
                    let dp12 = input_dippa12_with(r0, g0, b0, self.nega_profile, self.color_boost, prof_ref);
                    let d0 = d10_ref[0][dp12[0].round().clamp(0.0, 4095.0) as usize].round().clamp(0.0, 1023.0) as u16;
                    let d1 = d10_ref[1][dp12[1].round().clamp(0.0, 4095.0) as usize].round().clamp(0.0, 1023.0) as u16;
                    let d2 = d10_ref[2][dp12[2].round().clamp(0.0, 4095.0) as usize].round().clamp(0.0, 1023.0) as u16;
                    d10_buf[base] = d0;
                    d10_buf[base + 1] = d1;
                    d10_buf[base + 2] = d2;
                    let l10 = ((40 * d0 as u32 + 48 * d1 as u32 + 40 * d2 as u32) >> 7).min(1023) as usize;
                    hist256[l10 >> 2] += 1;
                }
                let ht_lut = crate::frontier_setup::compute_auto_hypertone_lut(&hist256, tables_ref);
                crate::frontier_setup::apply_fuji_hypertone_10bit(&mut d10_buf, rw, rh, &ht_lut);
                for i in 0..n {
                    let base = i * 3;
                    let yr = st_ref[0][d10_buf[base] as usize];
                    let yg = st_ref[1][d10_buf[base + 1] as usize];
                    let yb = st_ref[2][d10_buf[base + 2] as usize];
                    let rgb = apply_frontier_color_with_tables(yr, yg, yb, &fp, true, true, tables_ref);
                    out[base] = (rgb[0] * 65535.0).round() as u16;
                    out[base + 1] = (rgb[1] * 65535.0).round() as u16;
                    out[base + 2] = (rgb[2] * 65535.0).round() as u16;
                }
            } else {
            let run_px_band = |out_band: &mut [u16], src_band: &[u16], y_start: usize| {
                let bh = out_band.len() / row_stride;
                if let Some((sw, sh, ref blur, ref ht_tbl)) = ht_map {
                    let fx_scale = (sw - 1) as f32 / (rw - 1).max(1) as f32;
                    let fy_scale = (sh - 1) as f32 / (rh - 1).max(1) as f32;
                    for ly in 0..bh {
                        let y = y_start + ly;
                        let fy = y as f32 * fy_scale;
                        let y0 = (fy as usize).min(sh - 1);
                        let y1 = (y0 + 1).min(sh - 1);
                        let wy = fy - y0 as f32;
                        let row0 = y0 * sw;
                        let row1 = y1 * sw;
                        let rb = ly * row_stride;
                        for x in 0..rw {
                            let base = rb + x * 3;
                            let r0 = (src_band[base] & 0x3ff) as f32;
                            let g0 = (src_band[base + 1] & 0x3ff) as f32;
                            let b0 = (src_band[base + 2] & 0x3ff) as f32;
                            let dp12 = input_dippa12_with(r0, g0, b0, self.nega_profile, self.color_boost, prof_ref);

                            let mut d0 = d10_ref[0][dp12[0].round().clamp(0.0, 4095.0) as usize];
                            let mut d1 = d10_ref[1][dp12[1].round().clamp(0.0, 4095.0) as usize];
                            let mut d2 = d10_ref[2][dp12[2].round().clamp(0.0, 4095.0) as usize];

                            let fx = x as f32 * fx_scale;
                            let x0 = (fx as usize).min(sw - 1);
                            let x1 = (x0 + 1).min(sw - 1);
                            let wx = fx - x0 as f32;
                            let m0 = blur[row0 + x0] * (1.0 - wx) + blur[row0 + x1] * wx;
                            let m1 = blur[row1 + x0] * (1.0 - wx) + blur[row1 + x1] * wx;
                            let local_d10 = m0 * (1.0 - wy) + m1 * wy;

                            let ld = local_d10.clamp(0.0, 1023.0);
                            let li0 = ld.floor() as usize;
                            let li1 = (li0 + 1).min(1023);
                            let lfrac = ld - li0 as f32;
                            let raw_ht = ht_tbl[li0] + (ht_tbl[li1] - ht_tbl[li0]) * lfrac;
                            let delta_d10 = if raw_ht > 0.0 {
                                let pix_d10 = 0.3125 * d0 + 0.3750 * d1 + 0.3125 * d2;
                                let base_protect = ((pix_d10 - 115.0) * (1.0 / 85.0)).clamp(0.0, 1.0);
                                raw_ht * base_protect
                            } else {
                                raw_ht
                            };
                            d0 = (d0 + delta_d10).clamp(0.0, 1023.0);
                            d1 = (d1 + delta_d10).clamp(0.0, 1023.0);
                            d2 = (d2 + delta_d10).clamp(0.0, 1023.0);

                            let yr = eval_stdtone_lerp(&st_ref[0], d0);
                            let yg = eval_stdtone_lerp(&st_ref[1], d1);
                            let yb = eval_stdtone_lerp(&st_ref[2], d2);

                            let rgb = apply_frontier_color_with_tables(yr, yg, yb, &fp, true, true, tables_ref);
                            out_band[base] = (rgb[0] * 65535.0).round() as u16;
                            out_band[base + 1] = (rgb[1] * 65535.0).round() as u16;
                            out_band[base + 2] = (rgb[2] * 65535.0).round() as u16;
                        }
                    }
                } else {
                    let cnt = out_band.len() / 3;
                    for i in 0..cnt {
                        let base = i * 3;
                        let r0 = (src_band[base] & 0x3ff) as f32;
                        let g0 = (src_band[base + 1] & 0x3ff) as f32;
                        let b0 = (src_band[base + 2] & 0x3ff) as f32;
                        let dp12 = input_dippa12_with(r0, g0, b0, self.nega_profile, self.color_boost, prof_ref);

                        let d0 = d10_ref[0][dp12[0].round().clamp(0.0, 4095.0) as usize];
                        let d1 = d10_ref[1][dp12[1].round().clamp(0.0, 4095.0) as usize];
                        let d2 = d10_ref[2][dp12[2].round().clamp(0.0, 4095.0) as usize];

                        let yr = eval_stdtone_lerp(&st_ref[0], d0);
                        let yg = eval_stdtone_lerp(&st_ref[1], d1);
                        let yb = eval_stdtone_lerp(&st_ref[2], d2);

                        let rgb = apply_frontier_color_with_tables(yr, yg, yb, &fp, true, true, tables_ref);
                        out_band[base] = (rgb[0] * 65535.0).round() as u16;
                        out_band[base + 1] = (rgb[1] * 65535.0).round() as u16;
                        out_band[base + 2] = (rgb[2] * 65535.0).round() as u16;
                    }
                }
            };
            let n_threads = parallel_thread_count(n, 65_536);
            if n_threads <= 1 {
                run_px_band(&mut out, &rf.rgb[..n * 3], 0);
            } else {
                let band_rows = rh.div_ceil(n_threads);
                let chunk_elems = band_rows * row_stride;
                std::thread::scope(|s| {
                    for (bi, (out_band, src_band)) in out
                        .chunks_mut(chunk_elems)
                        .zip(rf.rgb[..n * 3].chunks(chunk_elems))
                        .enumerate()
                    {
                        let y_start = bi * band_rows;
                        s.spawn(move || run_px_band(out_band, src_band, y_start));
                    }
                });
            }
            }
        } else {
            // Reversal (E-6 slide) and legacy `density_span <= 0.0` paths (unchanged).
            let mut hists_full = [[0.0f64; 2048]; 3];
            let mut hists_subj = [[0.0f64; 2048]; 3];
            let mut hists_raw = [[0.0f64; 2048]; 3];
            let mut tot_full = 0.0f64;
            let mut tot_subj = 0.0f64;
            let mut tot_raw = 0.0f64;

            for y in (by..f.h - by).step_by(step) {
                let dy = (y as f64 - cy_f) * inv_ry;
                let row = y * f.w;
                for x in (bx..f.w - bx).step_by(step) {
                    let idx = (row + x) * 3;
                    let r0 = (f.rgb[idx] & 0x3ff) as f32;
                    let g0 = (f.rgb[idx + 1] & 0x3ff) as f32;
                    let b0 = (f.rgb[idx + 2] & 0x3ff) as f32;
                    let dp = input_density_with(r0, g0, b0, self.nega_profile, self.rev_profile, self.color_boost, &self.nega_input);

                    let dx = (x as f64 - cx_f) * inv_rx;
                    let r2 = dx * dx + dy * dy;
                    let w_subj = (-0.55 * r2).exp();

                    for c in 0..3 {
                        let bin = dp[c].round().clamp(0.0, 2047.0) as usize;
                        hists_raw[c][bin] += 1.0;
                    }
                    tot_raw += 1.0;

                    if !is_carrier_artifact_px(r0, g0, b0) {
                        for c in 0..3 {
                            let bin = dp[c].round().clamp(0.0, 2047.0) as usize;
                            hists_full[c][bin] += 1.0;
                            hists_subj[c][bin] += w_subj;
                        }
                        tot_full += 1.0;
                        tot_subj += w_subj;
                    }
                }
            }
            let filter_carrier = f.w >= 100 && f.h >= 100 && tot_full >= tot_raw * 0.15;
            if tot_full < tot_raw * 0.15 {
                hists_full = hists_raw;
                hists_subj = hists_raw;
                tot_full = tot_raw;
                tot_subj = tot_raw;
            }

            let (lo_pct, hi_pct, lo_subj_blend, hi_subj_blend) = match fp.scene {
                SceneMode::Normal => (self.lo_pct, self.hi_pct, 0.08f32, 0.18f32),
                SceneMode::Cloudy => ((self.lo_pct + 0.35).min(1.5), (self.hi_pct - 0.35).max(98.5), 0.12, 0.22),
                SceneMode::Backlight => (self.lo_pct, (self.hi_pct - 0.20).max(98.5), 0.0, 0.45),
                SceneMode::Strobe => (self.lo_pct, 99.85, 0.05, 0.15),
            };

            let mut frame_lo = [0.0f32; 3];
            let mut frame_hi = [1.0f32; 3];
            for c in 0..3 {
                let lo_f = percentile_hist_f64(&hists_full[c], tot_full, lo_pct);
                let hi_f = percentile_hist_f64(&hists_full[c], tot_full, hi_pct);
                let lo_s = percentile_hist_f64(&hists_subj[c], tot_subj, lo_pct);
                let hi_s = percentile_hist_f64(&hists_subj[c], tot_subj, hi_pct);
                frame_lo[c] = lo_f * (1.0 - lo_subj_blend) + lo_s * lo_subj_blend;
                frame_hi[c] = (hi_f * (1.0 - hi_subj_blend) + hi_s * hi_subj_blend).max(frame_lo[c] + 1.0);
            }

            let mut lo = frame_lo;
            let mut hi = frame_hi;
            if !is_neg && self.rev_profile {
                let lo_lum = 0.299 * frame_lo[0] + 0.587 * frame_lo[1] + 0.114 * frame_lo[2];
                let hi_lum = 0.299 * frame_hi[0] + 0.587 * frame_hi[1] + 0.114 * frame_hi[2];
                if f.w >= 64 && f.h >= 64 {
                    let dmin_anchor = lo_lum.min(110.0);
                    let blend = match fp.over_under {
                        ExposureCorrection::Off => 0.15f32,
                        ExposureCorrection::Low => 0.35,
                        ExposureCorrection::Normal => 0.65,
                        ExposureCorrection::High => 0.90,
                    };
                    let d_lo_eff = dmin_anchor + (lo_lum - dmin_anchor) * blend;
                    let span_lum = (hi_lum - d_lo_eff).clamp(460.0, 970.0);
                    lo = [d_lo_eff; 3];
                    hi = [d_lo_eff + span_lum; 3];
                } else {
                    let min_lo = frame_lo[0].min(frame_lo[1]).min(frame_lo[2]);
                    let max_hi = frame_hi[0].max(frame_hi[1]).max(frame_hi[2]);
                    let span_lum = (max_hi - min_lo).max(1.0);
                    lo = [min_lo; 3];
                    hi = [min_lo + span_lum; 3];
                }
            }

            let mut med = [0.5f32; 3];
            for c in 0..3 {
                let m_s = percentile_hist_f64(&hists_subj[c], tot_subj, 50.0);
                let norm = ((m_s - lo[c]) / (hi[c] - lo[c])).clamp(0.05, 0.95);
                med[c] = if is_neg { norm } else { 1.0 - norm };
            }
            let avg_med = (med[0] + med[1] + med[2]) / 3.0;
            let ou_w = fp.over_under.weight();

            let wb_str = if is_neg {
                if fp.awb_high { self.wb_strength.max(0.85) } else { self.wb_strength }
            } else if fp.awb_high {
                0.42
            } else {
                0.0
            };
            let mut mid_gamma = [1.0f32; 3];
            let mut df_acc = 0.0f64;
            let mut bf_acc = 0.0f64;
            let mut subj_lum_sum = 0.0f64;
            let mut subj_lum_w = 0.0f64;
            let mut tot_s2 = 0.0f64;
            let mut w_mid = [0.0f64; 3];
            let mut wt_mid = 0.0f64;
            let mut wt_strict = 0.0f64;
            let mut mid_cnt = 0.0f64;

            for y in (by..f.h - by).step_by(step) {
                let dy = (y as f64 - cy_f) * inv_ry;
                let row = y * f.w;
                for x in (bx..f.w - bx).step_by(step) {
                    let idx = (row + x) * 3;
                    let r0 = (f.rgb[idx] & 0x3ff) as f32;
                    let g0 = (f.rgb[idx + 1] & 0x3ff) as f32;
                    let b0 = (f.rgb[idx + 2] & 0x3ff) as f32;
                    if filter_carrier && is_carrier_artifact_px(r0, g0, b0) {
                        continue;
                    }
                    let dp = input_density_with(r0, g0, b0, self.nega_profile, self.rev_profile, self.color_boost, &self.nega_input);
                    let raw_tr = ((dp[0] - lo[0]) / (hi[0] - lo[0])).clamp(0.0, 1.0) as f64;
                    let raw_tg = ((dp[1] - lo[1]) / (hi[1] - lo[1])).clamp(0.0, 1.0) as f64;
                    let raw_tb = ((dp[2] - lo[2]) / (hi[2] - lo[2])).clamp(0.0, 1.0) as f64;
                    let (tr, tg, tb) = if is_neg {
                        (raw_tr, raw_tg, raw_tb)
                    } else {
                        (1.0 - raw_tr, 1.0 - raw_tg, 1.0 - raw_tb)
                    };
                    let tm = (tr + tg + tb) * (1.0 / 3.0);
                    tot_s2 += 1.0;
                    if tm < 0.22 { df_acc += 1.0; }
                    if tm > 0.78 { bf_acc += 1.0; }
                    let dx = (x as f64 - cx_f) * inv_rx;
                    let w_center = (-0.80 * (dx * dx + dy * dy)).exp();
                    subj_lum_sum += tm * w_center;
                    subj_lum_w += w_center;
                    if wb_str > 0.0 {
                        let chroma = tr.max(tg).max(tb) - tr.min(tg).min(tb);
                        let w = 1.0 / (1.0 + 140.0 * chroma * chroma);
                        if (0.14..=0.94).contains(&tm) {
                            w_mid[0] += w * tr;
                            w_mid[1] += w * tg;
                            w_mid[2] += w * tb;
                            wt_mid += w;
                            mid_cnt += 1.0;
                            if chroma < 0.10 { wt_strict += 1.0; }
                        }
                    }
                }
            }
            dark_frac = df_acc;
            bright_frac = bf_acc;
            total_s2 = tot_s2;

            let df_est = if total_s2 > 0.0 { (dark_frac / total_s2) as f32 } else { 0.0 };
            if wb_str > 0.0 && wt_mid > 0.0 {
                let m = [w_mid[0] / wt_mid, w_mid[1] / wt_mid, w_mid[2] / wt_mid];
                let m_avg = (m[0] + m[1] + m[2]) / 3.0;
                let strict_frac = wt_strict / mid_cnt.max(1.0);
                let wt_frac = wt_mid / mid_cnt.max(1.0);
                let neutral_conf = (wt_frac / 0.32).clamp(0.06, 1.0)
                    * ((strict_frac + 0.03) / 0.18).clamp(0.15, 1.0);
                let wb_mid_eff = wb_str as f64 * neutral_conf;
                for c in 0..3 {
                    let target = m[c] + (m_avg - m[c]) * wb_mid_eff;
                    if m[c] > 0.05 && m[c] < 0.95 && target > 0.05 && target < 0.95 {
                        let (g_lo, g_hi) = if fp.awb_high { (0.76, 1.32) } else { (0.86, 1.16) };
                        mid_gamma[c] = (target.ln() / m[c].ln()).clamp(g_lo, g_hi) as f32;
                    }
                }
            }

            let mut scene_gamma = 1.0f32;
            let mut scene_ch_bias = [0.0f32; 3];
            let mut scene_sh_ctrl = 0.0f32;
            let mut scene_mid_ctrl = 0.0f32;
            let mut scene_hi_ctrl = 0.0f32;
            let mut scene_shoulder_add = 0.0f32;

            if self.rev_profile && f.w >= 64 && f.h >= 64 {
                let subj_key = if subj_lum_w > 0.0 { (subj_lum_sum / subj_lum_w) as f32 } else { avg_med };
                if ou_w > 0.0 {
                    let meter_key = (0.55 * avg_med + 0.45 * subj_key).clamp(0.08, 0.90);
                    let night_slide = df_est > 0.55 && meter_key < 0.30;
                    if !night_slide {
                        let target_key = 0.56f32;
                        let strength = 0.35 * ou_w;
                        let target_eff = (meter_key + strength * (target_key - meter_key)).clamp(0.15, 0.85);
                        if (meter_key - 0.5).abs() > 0.02 {
                            scene_gamma = (target_eff.ln() / meter_key.ln()).clamp(0.82, 1.18);
                        }
                    }
                }
                match fp.scene {
                    SceneMode::Normal => {}
                    SceneMode::Cloudy => {
                        scene_ch_bias[0] += 0.010;
                        scene_ch_bias[2] -= 0.010;
                        scene_mid_ctrl = 0.10;
                    }
                    SceneMode::Backlight => {
                        scene_gamma = (scene_gamma * 0.90).clamp(0.80, 1.15);
                        scene_sh_ctrl = -0.22;
                        scene_hi_ctrl = -0.18;
                        scene_shoulder_add = 0.12;
                    }
                    SceneMode::Strobe => {
                        scene_hi_ctrl = -0.22;
                        scene_shoulder_add = 0.14;
                        scene_ch_bias[0] += 0.006;
                        scene_ch_bias[2] -= 0.006;
                    }
                }
            }

            let (t_sh, t_mid, t_hi) = fp.tone.deltas();
            let sh_ctrl = t_sh + (fp.shadow as f32 * 0.045) + scene_sh_ctrl;
            let mid_ctrl = t_mid + scene_mid_ctrl;
            let hi_ctrl = t_hi + (fp.highlight as f32 * 0.045) + scene_hi_ctrl;
            let eff_shoulder = (self.shoulder_k + scene_shoulder_add + (-hi_ctrl).max(0.0) * 0.15).max(0.0);

            let use_rev_curve = !is_neg && self.rev_profile && self.density_span > 0.0;
            const LUT_N: usize = 4096;
            let mut luts = [[0.0f32; LUT_N]; 3];
            for c in 0..3 {
                let mg = mid_gamma[c] * scene_gamma;
                let rev_span_d = ((hi[c] - lo[c]) / SCANNER_CODES_PER_D_NORMAL).clamp(1.2, 3.8);
                for k in 0..LUT_N {
                    let norm = k as f32 / (LUT_N - 1) as f32;
                    let y = if use_rev_curve {
                        let mut ys = reversal_density_to_srgb(norm * rev_span_d, rev_span_d);
                        ys = (ys + scene_ch_bias[c]).clamp(0.0, 1.0);
                        if ys > 0.0 && ys < 1.0 && (mg - 1.0).abs() > 1e-4 {
                            ys = ys.powf(mg);
                        }
                        let mut ys = shape_tone_curve(ys, sh_ctrl, mid_ctrl, hi_ctrl);
                        if eff_shoulder > 1e-4 && ys > 0.62 {
                            let u = (ys - 0.62) / 0.38;
                            let k_s = (1.0 / eff_shoulder.clamp(0.01, 2.0)).max(0.5);
                            let u_soft = u * (1.0 + 1.0 / k_s) / (u + 1.0 / k_s);
                            let blend = (eff_shoulder * 0.50).clamp(0.0, 0.70);
                            ys = (0.62 + 0.38 * (u * (1.0 - blend) + u_soft * blend)).clamp(0.0, 1.0);
                        }
                        ys
                    } else {
                        let mut t = if self.invert { 1.0 - norm } else { norm };
                        t = (t + scene_ch_bias[c]).clamp(0.0, 1.0);
                        if t > 0.0 && t < 1.0 && (mg - 1.0).abs() > 1e-4 {
                            t = t.powf(mg);
                        }
                        shape_tone_curve(t, sh_ctrl, mid_ctrl, hi_ctrl).powf(1.0 / self.gamma)
                    };
                    luts[c][k] = y.clamp(0.0, 1.0);
                }
            }

            let adj_off = self.adjust.scanner_offset_rgb();
            let mut off = [0.0f32; 3];
            let mut inv_span = [0.0f32; 3];
            for c in 0..3 {
                let gain = if self.nega_profile {
                    SP500_NEGA_GAIN[c]
                } else if self.rev_profile {
                    REV_ADJUST_SCALE
                } else {
                    1.0
                };
                off[c] = adj_off[c] * gain * if self.invert { -1.0 } else { 1.0 };
                inv_span[c] = 1.0 / (hi[c] - lo[c]).max(1e-4);
            }

            out = vec![0u16; n * 3];
            let lut_scale = (LUT_N - 1) as f32;
            let run_px_chunk = |out_chunk: &mut [u16], src_chunk: &[u16]| {
                let cnt = out_chunk.len() / 3;
                for i in 0..cnt {
                    let base = i * 3;
                    let r0 = (src_chunk[base] & 0x3ff) as f32;
                    let g0 = (src_chunk[base + 1] & 0x3ff) as f32;
                    let b0 = (src_chunk[base + 2] & 0x3ff) as f32;
                    let dp = input_density_with(r0, g0, b0, self.nega_profile, self.rev_profile, self.color_boost, &self.nega_input);

                    let tr = ((dp[0] + off[0] - lo[0]) * inv_span[0]).clamp(0.0, 1.0);
                    let tg = ((dp[1] + off[1] - lo[1]) * inv_span[1]).clamp(0.0, 1.0);
                    let tb = ((dp[2] + off[2] - lo[2]) * inv_span[2]).clamp(0.0, 1.0);

                    let yr = luts[0][(tr * lut_scale).round() as usize];
                    let yg = luts[1][(tg * lut_scale).round() as usize];
                    let yb = luts[2][(tb * lut_scale).round() as usize];

                    let rgb = apply_frontier_color(yr, yg, yb, &fp, is_neg, false);
                    out_chunk[base] = (rgb[0] * 65535.0).round() as u16;
                    out_chunk[base + 1] = (rgb[1] * 65535.0).round() as u16;
                    out_chunk[base + 2] = (rgb[2] * 65535.0).round() as u16;
                }
            };
            let n_threads = parallel_thread_count(n, 65_536);
            if n_threads <= 1 {
                run_px_chunk(&mut out, &rf.rgb[..n * 3]);
            } else {
                let chunk_elems = n.div_ceil(n_threads) * 3;
                std::thread::scope(|s| {
                    for (out_chunk, src_chunk) in out.chunks_mut(chunk_elems).zip(rf.rgb[..n * 3].chunks(chunk_elems)) {
                        s.spawn(move || run_px_chunk(out_chunk, src_chunk));
                    }
                });
            }
        }

        // Anti-aliased Frontier-style output resize (before Hyper-Tone & Hyper-Sharpness,
        // matching Frontier S2 `CZoomPage` -> `FdiaFilmResize` placement in `IceScript.ini`).
        const MAX_UPSCALE_RATIO: f64 = 1.20;
        let (mut cur_w, mut cur_h) = (rf.w, rf.h);
        if let Some(target) = self.output_target {
            match target {
                OutputTarget::LongEdge(target_long) => {
                    let cur_long = cur_w.max(cur_h);
                    if target_long > 0 && cur_long != target_long {
                        let scale = target_long as f64 / cur_long as f64;
                        if scale <= MAX_UPSCALE_RATIO {
                            let (rw, rh) = if cur_w >= cur_h {
                                (target_long, ((cur_h as f64 * scale).round() as usize).max(1))
                            } else {
                                (((cur_w as f64 * scale).round() as usize).max(1), target_long)
                            };
                            out = resize_aa_rgb16(&out, cur_w, cur_h, rw, rh);
                            cur_w = rw;
                            cur_h = rh;
                        }
                    }
                }
                OutputTarget::Exact { short, long } => {
                    if short > 0 && long > 0 {
                        let (dw, dh) = if cur_w >= cur_h { (long, short) } else { (short, long) };
                        let scale = (dw as f64 / cur_w as f64).max(dh as f64 / cur_h as f64);
                        if scale <= MAX_UPSCALE_RATIO && (cur_w != dw || cur_h != dh) {
                            let crop_w = ((dw as f64 / scale).round() as usize).clamp(1, cur_w);
                            let crop_h = ((dh as f64 / scale).round() as usize).clamp(1, cur_h);
                            let cx0 = (cur_w - crop_w) / 2;
                            let cy0 = (cur_h - crop_h) / 2;
                            if crop_w != cur_w || crop_h != cur_h {
                                let mut cropped = Vec::with_capacity(crop_w * crop_h * 3);
                                for y in cy0..cy0 + crop_h {
                                    let s0 = (y * cur_w + cx0) * 3;
                                    cropped.extend_from_slice(&out[s0..s0 + crop_w * 3]);
                                }
                                out = cropped;
                                cur_w = crop_w;
                                cur_h = crop_h;
                            }
                            out = resize_aa_rgb16(&out, cur_w, cur_h, dw, dh);
                            cur_w = dw;
                            cur_h = dh;
                        }
                    }
                }
            }
        }

        // Stage 17 (`HYPER_TONE`) for non-PD paths (E-6 slides & legacy `density_span <= 0.0`).
        // C-41 negatives (`use_pd_space`) already executed Hyper-Tone in 10-bit `DippA` log-density
        // space before `STDTONE`, matching `IceScript.ini`.
        if !use_pd_space {
            let df = if total_s2 > 0.0 { (dark_frac / total_s2) as f32 } else { 0.0 };
            let bf = if total_s2 > 0.0 { (bright_frac / total_s2) as f32 } else { 0.0 };
            let (ht_sh, ht_hi) = match fp.hypertone {
                HypertoneLevel::Off => (0.0f32, 0.0f32),
                HypertoneLevel::Low => (0.16, 0.14),
                HypertoneLevel::Normal => (0.28, 0.24),
                HypertoneLevel::High => (0.42, 0.36),
                HypertoneLevel::Auto => {
                    let extreme = ((df.min(bf) - 0.24) * 2.8).clamp(0.0, 1.0);
                    let base_sh = 0.10 * extreme;
                    let base_hi = 0.05 * extreme;
                    match fp.scene {
                        SceneMode::Backlight => (base_sh.max(0.26), base_hi.max(0.20)),
                        SceneMode::Strobe => (base_sh.max(0.20), base_hi.max(0.28)),
                        _ => (base_sh, base_hi),
                    }
                }
            };
            if ht_sh > 0.01 || ht_hi > 0.01 {
                apply_hypertone(&mut out, cur_w, cur_h, ht_sh, ht_hi);
            }
        }

        // Stage 18 (`YMIX_HYPER_SHARP`): luminance-only grain-protected sharpening
        apply_hyper_sharp(&mut out, cur_w, cur_h, fp.sharpness, fp.grain_suppress);

        // Stage 26 (`ROTATE`): exact 0/90/180/270 orientation
        rotate_rgb16(out, cur_w, cur_h, fp.orientation)
    }

    fn render(&self, f: &Frame10) -> Vec<u16> {
        self.render_with_dims(f).2
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn synthetic_gradient_frame(w: usize, h: usize) -> Frame10 {
        let mut rgb = vec![0u16; w * h * 3];
        for y in 0..h {
            for x in 0..w {
                let i = (y * w + x) * 3;
                let t = x as f32 / (w - 1).max(1) as f32;
                rgb[i] = (140.0 + t * 420.0) as u16;
                rgb[i + 1] = (230.0 + t * 420.0) as u16;
                rgb[i + 2] = (320.0 + t * 420.0) as u16;
            }
        }
        Frame10 { w, h, rgb, ir: None }
    }

    #[test]
    fn orientation_rotates_dimensions_and_pixels_losslessly() {
        let mut f = synthetic_gradient_frame(12, 8);
        f.rgb[0] = 900; f.rgb[1] = 200; f.rgb[2] = 200; // distinct top-left corner
        let mut fp = FrontierParams::default();
        fp.orientation = Orientation::Rot90Cw;
        fp.sharpness = -3;
        fp.hypertone = HypertoneLevel::Off;
        let (ow, oh, px) = SimplePositive::for_negative().with_frontier(fp).render_with_dims(&f);
        assert_eq!((ow, oh), (8, 12));
        assert_eq!(px.len(), 8 * 12 * 3);

        // Top-left (0,0) rotated 90 CW lands at top-right (ow-1, 0)
        let tr = (ow - 1) * 3;
        assert!(px[tr] > px[tr + 2], "rotated corner pixel must land at (ow-1, 0)");
    }

    #[test]
    fn scene_backlight_lifts_dark_center_subject() {
        // Deep shadows (150) + realistic ~2.6-stop backlit center subject (280) + bright surround sky (480)
        let (w, h) = (64, 64);
        let mut rgb = vec![0u16; w * h * 3];
        for y in 0..h {
            for x in 0..w {
                let i = (y * w + x) * 3;
                let v = if y < 6 {
                    150u16 // true black shadow anchor
                } else if (20..44).contains(&x) && (20..44).contains(&y) {
                    280u16 // backlit center subject
                } else {
                    480u16 // bright sky surround (~2.6 stops brighter than subject)
                };
                rgb[i] = v; rgb[i + 1] = v + 60; rgb[i + 2] = v + 110;
            }
        }
        let f = Frame10 { w, h, rgb, ir: None };
        let mut fp_norm = FrontierParams::default();
        fp_norm.scene = SceneMode::Normal;
        fp_norm.hypertone = HypertoneLevel::Off;
        fp_norm.sharpness = -3;
        let mut fp_bl = fp_norm;
        fp_bl.scene = SceneMode::Backlight;

        let out_norm = SimplePositive::for_negative().with_frontier(fp_norm).render(&f);
        let out_bl = SimplePositive::for_negative().with_frontier(fp_bl).render(&f);
        let center = (32 * w + 32) * 3;
        assert!(
            out_bl[center + 1] > out_norm[center + 1] + 2000,
            "Backlight scene must lift dark central subject: normal={} backlight={}",
            out_norm[center + 1], out_bl[center + 1]
        );
    }

    #[test]
    fn monotone_bw_and_sepia_produce_expected_chromas() {
        let f = synthetic_gradient_frame(32, 32);
        let mut fp_bw = FrontierParams::default();
        fp_bw.monotone = MonotoneMode::Bw;
        fp_bw.sharpness = -3;
        let out_bw = SimplePositive::for_negative().with_frontier(fp_bw).render(&f);
        for p in out_bw.chunks_exact(3) {
            assert_eq!(p[0], p[1]);
            assert_eq!(p[1], p[2]);
        }

        let mut fp_sep = fp_bw;
        fp_sep.monotone = MonotoneMode::Sepia1;
        let out_sep = SimplePositive::for_negative().with_frontier(fp_sep).render(&f);
        let mid = (16 * 32 + 16) * 3;
        assert!(out_sep[mid] > out_sep[mid + 1] && out_sep[mid + 1] > out_sep[mid + 2],
            "Sepia1 midtone must be warm R>G>B: {:?}", &out_sep[mid..mid + 3]);
    }

    #[test]
    fn hyper_sharp_enhances_edge_without_amplifying_flat_patch() {
        let (w, h) = (40, 40);
        let mut px = vec![32768u16; w * h * 3];
        // Hard vertical edge at x = 20
        for y in 0..h {
            for x in 20..w {
                let i = (y * w + x) * 3;
                px[i] = 48000; px[i + 1] = 48000; px[i + 2] = 48000;
            }
        }
        apply_hyper_sharp(&mut px, w, h, 2, 2);
        // Far flat region unchanged
        assert_eq!(px[(20 * w + 5) * 3], 32768);
        assert_eq!(px[(20 * w + 35) * 3], 48000);
        // Edge pixels boosted in local contrast
        assert!(px[(20 * w + 19) * 3] < 32768);
        assert!(px[(20 * w + 20) * 3] > 48000);
    }

    #[test]
    fn highlight_and_shadow_controls_act_independently() {
        let f = synthetic_gradient_frame(64, 32);
        let mut base_fp = FrontierParams::default();
        base_fp.hypertone = HypertoneLevel::Off;
        base_fp.sharpness = -3;
        base_fp.orientation = Orientation::Rot0;
        let base = SimplePositive::for_negative().with_frontier(base_fp).render(&f);

        let mut sh_lift = base_fp;
        sh_lift.shadow = -8;
        let lifted = SimplePositive::for_negative().with_frontier(sh_lift).render(&f);

        let dark_i = (16 * 64 + 16) * 3; // lower-shadow zone (above pure-black toe on 1.64 D ramp)
        let bright_i = (16 * 64 + 54) * 3;
        assert!(
            lifted[dark_i + 1] > base[dark_i + 1] + 1200,
            "negative shadow must lift shadows: base={} lifted={}",
            base[dark_i + 1], lifted[dark_i + 1]
        );
        assert!((lifted[bright_i + 1] as i32 - base[bright_i + 1] as i32).abs() < 400, "shadow slider must leave highlights intact");
    }

    #[test]
    fn frontier_hd_paper_curve_delivers_deep_toe_and_crisp_midtone_contrast() {
        let y0 = frontier_hd_paper_srgb(0.0, 4.65, 0.0);
        let y10 = frontier_hd_paper_srgb(0.10, 4.65, 0.0);
        let y20 = frontier_hd_paper_srgb(0.20, 4.65, 0.0);
        let y50 = frontier_hd_paper_srgb(0.50, 4.65, 0.0);
        let y75 = frontier_hd_paper_srgb(0.75, 4.65, 0.0);
        let y100 = frontier_hd_paper_srgb(1.0, 4.65, 0.0);
        assert!(y0 < 0.07 && y100 > 0.94 && y100 <= 1.0, "endpoints y0={y0} y100={y100}");
        // Crisp photographic toe matching Frontier S2 standard contrast (`p01 ~ 13, p05 ~ 19`)
        assert!(y10 < 0.13, "toe at t=0.10 should stay clean dark, got {y10}");
        assert!(y20 > 0.13 && y20 < 0.24, "shadow at t=0.20 should retain open detail, got {y20}");
        // Luminous midtones with crisp Frontier S2 standard slope (~1.00-1.40 across [0.20..0.75])
        assert!(y50 > 0.48 && y50 < 0.62, "mid-gray at t=0.50 should sit near 0.56, got {y50}");
        let mid_slope = (y75 - y20) / 0.55;
        assert!(mid_slope > 1.00 && mid_slope < 1.40, "midtone contrast slope must sit in 1.00..1.40, got {mid_slope}");
    }

    #[test]
    fn frontier_paper_gamut_matches_fs3d_pd2srgb_key_colors() {
        // Verify clean-room Fujicolor Crystal Archive EZ2PD -> sRGB fit on neutral & iconic hues:
        let mid = frontier_pd_to_srgb(0.5, 0.5, 0.5);
        assert!((mid[0] * 255.0 - 121.0).abs() < 2.5 && (mid[1] * 255.0 - 120.0).abs() < 2.5, "mid={mid:?}");
        // HiWhite preserves subtle Fujicolor paper base warmth (R > G > B)
        let hi = frontier_pd_to_srgb(28.0 / 32.0, 28.0 / 32.0, 28.0 / 32.0);
        assert!(hi[0] > hi[1] && hi[1] > hi[2], "paper highlight base warmth: {hi:?}");
        // Pure green shifts strongly into Frontier emerald/jade (+B, suppressed G)
        let grn = frontier_pd_to_srgb(0.0, 1.0, 0.0);
        assert!(grn[2] > 0.20 && grn[1] < 0.78, "emerald green shift: {grn:?}");
        // Brick red shifts warm terracotta (+G relative to 1D neutral)
        let brk = frontier_pd_to_srgb(22.0 / 32.0, 10.0 / 32.0, 8.0 / 32.0);
        assert!((brk[0] * 255.0 - 174.0).abs() < 8.0 && (brk[1] * 255.0 - 81.0).abs() < 6.0, "brick={brk:?}");
        // Saturated yellow stays clean without Blue overshoot
        let yel = frontier_pd_to_srgb(28.0 / 32.0, 28.0 / 32.0, 8.0 / 32.0);
        assert!(
            yel[0] > 0.88 && yel[1] > 0.84 && yel[2] * 255.0 < 55.0,
            "saturated yellow Blue overshoot: {yel:?}"
        );
    }

    #[test]
    fn frontier_color3d_boosts_yellow_and_preserves_neutral_monotonicity() {
        // Neutral diagonal must be monotonically non-decreasing across all 3 channels
        let mut prev = [0.0f32; 3];
        for i in 0..=1000 {
            let p = i as f32 / 1000.0;
            let cur = frontier_color3d_pd(p, p, p);
            if i > 0 {
                for c in 0..3 {
                    assert!(
                        cur[c] + 1e-6 >= prev[c],
                        "COLOR3D neutral non-monotonic at p={p:.3} ch={c}: {} -> {}",
                        prev[c],
                        cur[c]
                    );
                }
            }
            prev = cur;
        }
        // Shadow deepening at p=0.25 and warm golden midtone lift at p=0.50
        let sh = frontier_color3d_pd(0.25, 0.25, 0.25);
        assert!(sh[0] < 0.25 && sh[1] < 0.25 && sh[2] < 0.25, "shadow not deepened: {sh:?}");
        let mid = frontier_color3d_pd(0.50, 0.50, 0.50);
        assert!(mid[0] > 0.50 && mid[0] > mid[2], "warm midtone lift missing: {mid:?}");
        // Yellow patch suppresses Blue and lifts R/G luminance (exact ColorData.dat ~ [0.771, 0.811, 0.325])
        let yel = frontier_color3d_pd(0.75, 0.72, 0.35);
        assert!(
            yel[0] > 0.76 && yel[1] > 0.79 && yel[2] < 0.33 && (yel[0].min(yel[1]) - yel[2]) > 0.44,
            "COLOR3D yellow sculpting off: {yel:?}"
        );
    }

    #[test]
    fn warm_yellow_and_red_dominant_scenes_resist_awb_color_failure() {
        let (w, h) = (120usize, 120usize);
        let mut rgb_yel = vec![0u16; w * h * 3];
        let mut rgb_red = vec![0u16; w * h * 3];
        for y in 0..h {
            for x in 0..w {
                let i = (y * w + x) * 3;
                let (yr, yg, yb) = if y < 72 {
                    (390, 440, 385) // vivid golden-yellow wall (60%)
                } else if y < 102 {
                    (190, 260, 330) // neutral shadow road (25%)
                } else {
                    (440, 525, 605) // neutral white highlight (15%)
                };
                rgb_yel[i] = yr; rgb_yel[i + 1] = yg; rgb_yel[i + 2] = yb;

                let (rr, rg, rb) = if y < 78 {
                    (420, 330, 355) // rich red lacquer (65%)
                } else if y < 102 {
                    (170, 240, 310) // dark neutral shadow (20%)
                } else {
                    (420, 505, 585) // neutral white glass reflection (15%)
                };
                rgb_red[i] = rr; rgb_red[i + 1] = rg; rgb_red[i + 2] = rb;
            }
        }
        let mut fp = FrontierParams::frontier();
        fp.orientation = Orientation::Rot0;
        fp.sharpness = -3;
        fp.hypertone = HypertoneLevel::Off;
        let renderer = SimplePositive::for_frontier().with_frontier(fp);

        let out_yel = renderer.render(&Frame10 { w, h, rgb: rgb_yel, ir: None });
        let out_red = renderer.render(&Frame10 { w, h, rgb: rgb_red, ir: None });

        let py = (36 * w + 60) * 3;
        let pw = (110 * w + 60) * 3;
        assert!(
            out_yel[py] > 52000
                && out_yel[py + 1] > 46000
                && (out_yel[py].min(out_yel[py + 1]) as i32 - out_yel[py + 2] as i32) > 30000,
            "yellow wall washed out: {:?}",
            &out_yel[py..py + 3]
        );
        assert!(
            (out_yel[pw + 2] as i32 - out_yel[pw] as i32).abs() < 4500,
            "yellow scene neutral highlight skewed: {:?}",
            &out_yel[pw..pw + 3]
        );
        assert!(
            out_red[py] > 50000
                && (out_red[py] as i32 - out_red[py + 1] as i32) > 20000
                && (out_red[py] as i32 - out_red[py + 2] as i32) > 30000,
            "red shrine washed out: {:?}",
            &out_red[py..py + 3]
        );
        assert!(
            (out_red[pw + 2] as i32 - out_red[pw] as i32).abs() < 4500,
            "red scene neutral glass skewed cyan-blue: {:?}",
            &out_red[pw..pw + 3]
        );
    }

    #[test]
    fn roll_base_density_neutralizes_orange_mask_and_rejects_carrier_borders() {
        // Build a synthetic 241x384 prescan with bright carrier rails (900), black notches (0),
        // clear film-base gap (R=115, G=130, B=150), and a green-foliage-heavy interior (narrower R span).
        let (w, h) = (241usize, 384usize);
        let mut rgb = vec![0u16; w * h * 3];
        for y in 0..h {
            for x in 0..w {
                let i = (y * w + x) * 3;
                let (r, g, b) = if x < 10 || x >= 230 || y < 9 || y >= 375 {
                    (900, 900, 900) // bright white metal carrier border
                } else if (x >= 90 && x <= 150) && (y < 14 || y >= 370) {
                    (2, 2, 2) // opaque black carrier notch
                } else if y < 24 || y >= 360 {
                    (115, 130, 150) // clear inter-frame orange film base
                } else {
                    let t = (x - 10) as f32 / 220.0;
                    // Narrower R span (210) vs G/B (310), simulating foliage-rich scene
                    (
                        (125.0 + t * 210.0) as u16,
                        (140.0 + t * 310.0) as u16,
                        (165.0 + t * 310.0) as u16,
                    )
                };
                rgb[i] = r; rgb[i + 1] = g; rgb[i + 2] = b;
            }
        }
        let raw = Frame10 { w, h, rgb, ir: None };
        let rb = RollBaseDensity::estimate_from_prescans(&[&raw], true, DEFAULT_NEGA_COLOR_BOOST)
            .expect("roll base density must be estimated");
        assert!(rb.anchor_prescan_base);
        for c in 0..3 {
            assert!(rb.base_dippa[c] > 80.0 && rb.base_dippa[c] < 220.0, "base_dippa[{c}]={}", rb.base_dippa[c]);
            assert!(rb.slope_ratio[c] >= 0.90 && rb.slope_ratio[c] <= 1.10);
        }
        let active = raw.crop_135_prescan_active();
        let mut fp = FrontierParams::frontier();
        fp.orientation = Orientation::Rot0;
        let out = SimplePositive::for_frontier().with_frontier(fp).with_roll_base(Some(rb)).render(&active);
        // Bright interior pixels must reach clean luminous values (NOT crushed dark by carrier rails!)
        let bright_px = ((active.h / 2) * active.w + (active.w - 15)) * 3;
        assert!(out[bright_px + 1] > 45000, "carrier borders must not crush preview brightness: g={}", out[bright_px + 1]);
    }

    #[test]
    fn roll_base_density_rejects_uncalibrated_floored_prescans_and_keeps_neutral_slope() {
        // Uncalibrated cold-boot prescan floored at hardware minimum 0x000a = 10 must be rejected
        let (w, h) = (241usize, 384usize);
        let floored = Frame10 { w, h, rgb: vec![10u16; w * h * 3], ir: None };
        assert!(RollBaseDensity::estimate_from_prescans(&[&floored], true, DEFAULT_NEGA_COLOR_BOOST).is_none());

        // Valid calibrated prescan must always keep slope_ratio = [1.0, 1.0, 1.0] so fine scans
        // never inherit prescan-derived per-channel highlight skew (blue whites).
        let mut rgb = vec![0u16; w * h * 3];
        for y in 0..h {
            for x in 0..w {
                let i = (y * w + x) * 3;
                let t = x as f32 / (w - 1) as f32;
                rgb[i] = (120.0 + t * 280.0) as u16;
                rgb[i + 1] = (150.0 + t * 220.0) as u16;
                rgb[i + 2] = (180.0 + t * 180.0) as u16;
            }
        }
        let valid = Frame10 { w, h, rgb, ir: None };
        let rb = RollBaseDensity::estimate_from_prescans(&[&valid], true, DEFAULT_NEGA_COLOR_BOOST).unwrap();
        assert_eq!(rb.slope_ratio, [1.0, 1.0, 1.0]);
    }

    #[test]
    fn neutral_highlight_trim_prevents_blue_whites_and_negae_lifts_right_skewed_scene() {
        // Synthetic right-skewed negative (60% lower-mid shadows, 20% midtones, 20% white highlight
        // with excess blue density simulating daylight C-41 highlight crossover).
        let (w, h) = (80usize, 80usize);
        let mut rgb = vec![0u16; w * h * 3];
        for y in 0..h {
            for x in 0..w {
                let i = (y * w + x) * 3;
                let (r, g, b) = if y < 48 {
                    // Shadow + lower midtone
                    let t = y as f32 / 47.0;
                    ((110.0 + t * 90.0) as u16, (170.0 + t * 95.0) as u16, (230.0 + t * 100.0) as u16)
                } else if y < 64 {
                    // Midtone patch
                    (235, 300, 365)
                } else {
                    // Bright neutral white patch with blue highlight excess (+35 raw codes)
                    (405, 470, 575)
                };
                rgb[i] = r; rgb[i + 1] = g; rgb[i + 2] = b;
            }
        }
        let f = Frame10 { w, h, rgb, ir: None };
        let mut fp = FrontierParams::frontier();
        fp.hypertone = HypertoneLevel::Off;
        fp.sharpness = -3;
        fp.orientation = Orientation::Rot0;
        let out = SimplePositive::for_frontier().with_frontier(fp).render(&f);

        // White patch at (x=40, y=72): must NOT turn predominantly blue (B - R bounded cleanly)
        let wi = (72 * w + 40) * 3;
        let wr = out[wi] as i32;
        let wg = out[wi + 1] as i32;
        let wb = out[wi + 2] as i32;
        assert!(wr > 48000 && wg > 48000 && wb > 48000, "white patch too dark: ({wr},{wg},{wb})");
        assert!((wb - wr) < 3500, "white patch drifted too blue: R={wr} G={wg} B={wb} (B-R={})", wb - wr);

        // Lower-midtone patch at (x=40, y=36): under FdiaSetup.dll-calibrated skewness metering on a
        // bright-highlight / dark-majority frame (d_mean > d_p50), stays cleanly readable without crushing.
        let mi = (36 * w + 40) * 3;
        assert!(out[mi + 1] > 10000, "right-skewed lower midtone crushed too dark: g={}", out[mi + 1]);
    }

    #[test]
    fn optional_green_shift_adds_subtle_frontier_shadow_green_and_highlight_warmth() {
        let mut fp_off = FrontierParams::frontier();
        fp_off.green_shift = false;
        let mut fp_on = fp_off;
        fp_on.green_shift = true;

        let eval_cascade = |dippa_12: f32, fp: &FrontierParams| -> [f32; 3] {
            let blsl = if fp.green_shift {
                FRONTIER_BLSL_MASTER_BALANCE_12
            } else {
                [0.0; 3]
            };
            let d10 = [
                (0.875 * (dippa_12 + blsl[0]) + 64.0).clamp(0.0, 1023.0),
                (0.875 * (dippa_12 + blsl[1]) + 64.0).clamp(0.0, 1023.0),
                (0.875 * (dippa_12 + blsl[2]) + 64.0).clamp(0.0, 1023.0),
            ];
            let pr = frontier_stdtone_pd_dippa10(0, d10[0], 1.0, 0.0, fp.green_shift);
            let pg = frontier_stdtone_pd_dippa10(1, d10[1], 1.0, 0.0, fp.green_shift);
            let pb = frontier_stdtone_pd_dippa10(2, d10[2], 1.0, 0.0, fp.green_shift);
            apply_frontier_color(pr, pg, pb, fp, true, true)
        };

        // Shadow toe neutral (~330 in 12-bit DippA post-DENSITY): 100% per-channel STDTONE +
        // BLSL [12, 0, 8] stays clean without excessive cast while keeping green_shift=false neutral.
        let lo_off = eval_cascade(330.0, &fp_off);
        let lo_on = eval_cascade(330.0, &fp_on);
        let grn_ex_off = lo_off[1] - 0.5 * (lo_off[0] + lo_off[2]);
        let grn_ex_on = lo_on[1] - 0.5 * (lo_on[0] + lo_on[2]);
        assert!(
            grn_ex_off.abs() < 0.015,
            "green_shift=false shadow should stay near-neutral: {grn_ex_off:.4} ({lo_off:?})"
        );
        assert!(
            grn_ex_on.abs() < 0.045,
            "green_shift=true shadow green excess out of subtle range: {grn_ex_on:.4} (on={lo_on:?})"
        );

        // Midtone neutral (~512 in 12-bit DippA): BLSL [12, 0, 8] keeps 100% per-channel STDTONE balanced.
        let mid_on = eval_cascade(512.0, &fp_on);
        let mid_ge = mid_on[1] - 0.5 * (mid_on[0] + mid_on[2]);
        assert!(
            mid_ge.abs() < 0.035,
            "green_shift=true midtone drifted too green/magenta: {mid_ge:.4} ({mid_on:?})"
        );

        // Highlight neutral (~690 in 12-bit DippA): subtle rosy warmth (+R, -G) without yellowing Blue.
        let hi_off = eval_cascade(690.0, &fp_off);
        let hi_on = eval_cascade(690.0, &fp_on);
        let drg_hi = (hi_on[0] - hi_on[1]) - (hi_off[0] - hi_off[1]);
        assert!(
            drg_hi > 0.004 && drg_hi < 0.045,
            "highlight rosy warmth out of subtle range: {drg_hi:.4} (off={hi_off:?}, on={hi_on:?})"
        );

        // Endpoints stay clean dark / clean bright with no clipping artifacts.
        let blk = eval_cascade(0.0, &fp_on);
        let wht = eval_cascade(1024.0, &fp_on);
        assert!(blk[0] < 0.04 && blk[1] < 0.04 && blk[2] < 0.04, "black endpoint too bright: {blk:?}");
        assert!(wht[0] > 0.92 && wht[1] > 0.92 && wht[2] > 0.92, "white endpoint too dark: {wht:?}");
    }

    #[test]
    fn frontier_v4_c41_narrow_rb_span_avoids_green_midtone_cast() {
        // Synthetic 120x120 C-41 neutral step wedge whose raw 10-bit channels yield realistic
        // DippA spans (span_R ~ 0.82 * span_G, span_B ~ 0.89 * span_G).
        let (w, h) = (120usize, 120usize);
        let mut rgb = vec![0u16; w * h * 3];
        for y in 0..h {
            let t = y as f32 / (h - 1) as f32;
            let r0 = (130.0 + t * 230.0).round() as u16;
            let g0 = (145.0 + t * 290.0).round() as u16;
            let b0 = (175.0 + t * 305.0).round() as u16;
            for x in 0..w {
                let i = (y * w + x) * 3;
                rgb[i] = r0;
                rgb[i + 1] = g0;
                rgb[i + 2] = b0;
            }
        }
        let frame = Frame10 { w, h, rgb, ir: None };
        let px_at = |buf: &[u16], y: usize| -> (f32, f32, f32) {
            let i = (y * w + w / 2) * 3;
            (buf[i] as f32, buf[i + 1] as f32, buf[i + 2] as f32)
        };
        let grn_ex = |p: (f32, f32, f32)| -> f32 { p.1 - 0.5 * (p.0 + p.2) };

        let mut fp_on = FrontierParams::frontier();
        fp_on.orientation = Orientation::Rot0;
        fp_on.sharpness = -3;
        fp_on.hypertone = HypertoneLevel::Off;
        fp_on.green_shift = true;
        let r_on = SimplePositive::for_frontier().with_frontier(fp_on);
        assert!(r_on.name().contains("green=on"), "name missing green=on: {}", r_on.name());
        let out_on = r_on.render(&frame);

        let sh_on = px_at(&out_on, 30); // t ~ 0.25
        let md_on = px_at(&out_on, 60); // t ~ 0.50
        let hi_on = px_at(&out_on, 95); // t ~ 0.80
        // 1 sRGB level = 257 u16 codes.
        assert!(
            grn_ex(sh_on) >= -3.5 * 257.0 && grn_ex(sh_on) <= 6.5 * 257.0,
            "v4 toning ON shadow green excess out of range: {:.2} sRGB ({sh_on:?})",
            grn_ex(sh_on) / 257.0
        );
        assert!(
            grn_ex(md_on) < 4.5 * 257.0,
            "v4 toning ON midtone drifted too green: {:.2} sRGB ({md_on:?})",
            grn_ex(md_on) / 257.0
        );
        assert!(
            grn_ex(hi_on) < 4.5 * 257.0 && hi_on.0 >= hi_on.1 - 300.0,
            "v4 toning ON highlight drifted green: {:.2} sRGB ({hi_on:?})",
            grn_ex(hi_on) / 257.0
        );

        // Under fixed-scale 12-bit DippA (no per-frame min-max stretching), `green_shift=false`
        // (shared-G STDTONE) is strictly neutral on an equal-slope neutral wedge, whereas real
        // C-41's narrower R/B dye spans rely on per-channel STDTONE (`green_shift=true`) for neutrality.
        let mut eq_rgb = vec![0u16; w * h * 3];
        for y in 0..h {
            let t = y as f32 / (h - 1) as f32;
            let v = (145.0 + t * 290.0).round() as u16;
            for x in 0..w {
                let i = (y * w + x) * 3;
                eq_rgb[i] = v;
                eq_rgb[i + 1] = v;
                eq_rgb[i + 2] = v;
            }
        }
        let eq_frame = Frame10 { w, h, rgb: eq_rgb, ir: None };
        let mut fp_off = fp_on;
        fp_off.green_shift = false;
        let mut r_off = SimplePositive::for_frontier().with_frontier(fp_off);
        r_off.nega_profile = false; // equal-slope DippA neutral ramp (no uncompensated C-41 dye-gamma spread)
        assert!(r_off.name().contains("green=off"), "name missing green=off: {}", r_off.name());
        let out_off = r_off.render(&eq_frame);

        for (lbl, y) in [("shadow", 30), ("midtone", 60), ("highlight", 95)] {
            let p = px_at(&out_off, y);
            let ge = grn_ex(p);
            assert!(
                ge.abs() < 3.5 * 257.0,
                "v4 toning OFF {lbl} should stay neutral: {:.2} sRGB ({p:?})",
                ge / 257.0
            );
        }
    }

    #[test]
    fn high_key_white_scene_with_vivid_subject_stays_bright_and_neutral_white() {
        // Synthetic 120x180 high-key rooftop portrait: ~48% sunlit white floor, vivid blue sweater,
        // blue jeans, skin patch, and black chair.
        let (w, h) = (120usize, 180usize);
        let mut rgb = vec![0u16; w * h * 3];
        for y in 0..h {
            for x in 0..w {
                let i = (y * w + x) * 3;
                let in_subj = (24..96).contains(&x) && (25..155).contains(&y);
                let (r, g, b) = if !in_subj {
                    let v = if y > 140 { 0.85f32 } else { 0.94f32 };
                    (160.0 + v * 350.0, 180.0 + v * 410.0, 190.0 + v * 440.0)
                } else if y < 48 && (48..74).contains(&x) {
                    (160.0 + 0.72 * 350.0, 180.0 + 0.52 * 410.0, 190.0 + 0.36 * 440.0)
                } else if y < 95 {
                    (160.0 + 0.26 * 350.0, 180.0 + 0.60 * 410.0, 190.0 + 0.80 * 440.0)
                } else if (44..76).contains(&x) && y < 138 {
                    (160.0 + 0.04 * 350.0, 180.0 + 0.04 * 410.0, 190.0 + 0.04 * 440.0)
                } else {
                    (160.0 + 0.16 * 350.0, 180.0 + 0.32 * 410.0, 190.0 + 0.38 * 440.0)
                };
                rgb[i] = r.round().clamp(0.0, 1023.0) as u16;
                rgb[i + 1] = g.round().clamp(0.0, 1023.0) as u16;
                rgb[i + 2] = b.round().clamp(0.0, 1023.0) as u16;
            }
        }
        let f = Frame10 { w, h, rgb, ir: None };
        let mut fp = FrontierParams::frontier();
        fp.orientation = Orientation::Rot0;
        let out = SimplePositive::for_frontier().with_frontier(fp).render(&f);

        // White floor at (10, 10): bright, neutral-rosy, no yellow-green cast
        let wi = (10 * w + 10) * 3;
        let (wr, wg, wb) = (out[wi], out[wi + 1], out[wi + 2]);
        assert!(wg > 55000, "high-key white floor too dark: ({wr},{wg},{wb})");
        assert!(wr as i32 >= wg as i32 - 300, "white floor drifted green: ({wr},{wg},{wb})");
        assert!(wb as i32 - wg as i32 > -1400, "white floor drifted yellow: ({wr},{wg},{wb})");

        // Black chair at (60, 115): stays deep crisp black
        let bi = (115 * w + 60) * 3;
        assert!(out[bi + 1] < 7500, "black chair lifted too milky: g={}", out[bi + 1]);

        // Blue sweater at (40, 65): keeps high saturation
        let si = (65 * w + 40) * 3;
        assert!(
            out[si + 2] as i32 - out[si] as i32 > 24000,
            "blue sweater desaturated: ({},{},{})",
            out[si],
            out[si + 1],
            out[si + 2]
        );
    }

    #[test]
    fn resize_aa_rgb16_preserves_dc_and_suppresses_nyquist_aliasing() {
        let (sw, sh) = (64, 32);
        let mut flat = vec![0u16; sw * sh * 3];
        for p in flat.chunks_exact_mut(3) {
            p[0] = 12345; p[1] = 34567; p[2] = 54321;
        }
        let out_flat = resize_aa_rgb16(&flat, sw, sh, 32, 16);
        assert_eq!(out_flat.len(), 32 * 16 * 3);
        for p in out_flat.chunks_exact(3) {
            assert_eq!(p, &[12345, 34567, 54321]);
        }

        // High-frequency 1px alternating stripe (Nyquist) should be heavily attenuated at 2x downscale
        let mut stripes = vec![0u16; sw * sh * 3];
        for y in 0..sh {
            for x in 0..sw {
                let v = if x & 1 == 0 { 5000u16 } else { 60000u16 };
                let i = (y * sw + x) * 3;
                stripes[i] = v; stripes[i + 1] = v; stripes[i + 2] = v;
            }
        }
        let out_st = resize_aa_rgb16(&stripes, sw, sh, 32, 16);
        let mean = 32500.0f64;
        let max_dev = (4..28)
            .map(|x| (out_st[(8 * 32 + x) * 3] as f64 - mean).abs())
            .fold(0.0f64, f64::max);
        assert!(max_dev < 2750.0, "expected >90% Nyquist attenuation at 0.5x, max_dev={max_dev:.1}");

        // Also check 0.23x downscale (~1-Base ratio from 1751px to 400px)
        let (bw, bh) = (160, 48);
        let mut stripes2 = vec![0u16; bw * bh * 3];
        for y in 0..bh {
            for x in 0..bw {
                let v = if x & 1 == 0 { 5000u16 } else { 60000u16 };
                let i = (y * bw + x) * 3;
                stripes2[i] = v; stripes2[i + 1] = v; stripes2[i + 2] = v;
            }
        }
        let out_st2 = resize_aa_rgb16(&stripes2, bw, bh, 37, 11);
        let max_dev2 = (4..33)
            .map(|x| (out_st2[(5 * 37 + x) * 3] as f64 - mean).abs())
            .fold(0.0f64, f64::max);
        assert!(max_dev2 < 2750.0, "expected >90% Nyquist attenuation at 0.23x, max_dev={max_dev2:.1}");

        // +3.9% upscale (350x520 -> 360x540) preserves flat DC cleanly
        let up_src = vec![24680u16; 350 * 520 * 3];
        let up_out = resize_aa_rgb16(&up_src, 350, 520, 360, 540);
        assert_eq!(up_out.len(), 360 * 540 * 3);
        assert_eq!(&up_out[0..3], &[24680, 24680, 24680]);
        assert_eq!(&up_out[(270 * 360 + 180) * 3..(270 * 360 + 180) * 3 + 3], &[24680, 24680, 24680]);

        // Wide (>128 px, crosses TILE_W=64 boundaries) horizontal gradient must have no strip seams
        let (ww, wh) = (256, 32);
        let mut grad = vec![0u16; ww * wh * 3];
        for y in 0..wh {
            for x in 0..ww {
                let v = (x * 256) as u16;
                let i = (y * ww + x) * 3;
                grad[i] = v; grad[i + 1] = v; grad[i + 2] = v;
            }
        }
        let grad_out = resize_aa_rgb16(&grad, ww, wh, 192, 24);
        for x in [47usize, 48, 63, 64, 127, 128] {
            let a = grad_out[(12 * 192 + x) * 3] as i32;
            let b = grad_out[(12 * 192 + x + 1) * 3] as i32;
            assert!((b - a).abs() < 600 && b >= a, "strip seam detected at x={x}: {a} -> {b}");
        }
    }

    #[test]
    fn output_long_edge_never_upscales_and_downscales_before_rotation() {
        let small = synthetic_gradient_frame(80, 60);
        let mut fp = FrontierParams::default();
        fp.orientation = Orientation::Rot90Cw;
        let (ow, oh, _) = SimplePositive::for_negative()
            .with_frontier(fp)
            .with_output_long_edge(Some(1818))
            .render_with_dims(&small);
        // Never upscales small prescans
        assert_eq!((ow, oh), (60, 80));

        let big = synthetic_gradient_frame(200, 300);
        let (bw, bh, _) = SimplePositive::for_negative()
            .with_frontier(fp)
            .with_output_long_edge(Some(150))
            .render_with_dims(&big);
        // Downscaled from 200x300 -> 100x150, then rotated 90 CW -> 150x100
        assert_eq!((bw, bh), (150, 100));

        // OutputTarget::Exact never upscales tiny prescans
        let (ew, eh, _) = SimplePositive::for_negative()
            .with_frontier(fp)
            .with_output_target(Some(OutputTarget::Exact { short: 3600, long: 5400 }))
            .render_with_dims(&small);
        assert_eq!((ew, eh), (60, 80));

        // 350x520 (+3.9% mild resample) -> Exact 360x540 -> Rot90Cw -> 540x360
        let std_ratio = synthetic_gradient_frame(350, 520);
        let (sw, sh, _) = SimplePositive::for_negative()
            .with_frontier(fp)
            .with_output_target(Some(OutputTarget::Exact { short: 360, long: 540 }))
            .render_with_dims(&std_ratio);
        assert_eq!((sw, sh), (540, 360));

        // 365x547 (full-gate zero-upscale AA) -> Exact 360x540 -> Rot90Cw -> 540x360
        let fg_ratio = synthetic_gradient_frame(365, 547);
        let (fw, fh, _) = SimplePositive::for_negative()
            .with_frontier(fp)
            .with_output_target(Some(OutputTarget::Exact { short: 360, long: 540 }))
            .render_with_dims(&fg_ratio);
        assert_eq!((fw, fh), (540, 360));

        // Custom targets scaled from Mode2 aspect (350x520 ~ 3502x5198) -> 210x140, 360x240, 450x300
        for (short, long) in [(140, 210), (240, 360), (300, 450)] {
            let (cw, ch, _) = SimplePositive::for_negative()
                .with_frontier(fp)
                .with_output_target(Some(OutputTarget::Exact { short, long }))
                .render_with_dims(&std_ratio);
            assert_eq!((cw, ch), (long, short), "target {long}x{short}");
        }
    }

    #[test]
    fn hyper_sharp_contiguous_9tap_runs_cleanly_at_high_res() {
        let (w, h) = (3008, 12);
        let mut px = vec![30000u16; w * h * 3];
        for y in 0..h {
            for x in 1500..w {
                let i = (y * w + x) * 3;
                px[i] = 45000; px[i + 1] = 45000; px[i + 2] = 45000;
            }
        }
        apply_hyper_sharp(&mut px, w, h, 2, 1);
        // Smooth edge enhancement on step edge; flat interior remains steady
        assert_eq!(px[(6 * w + 10) * 3], 30000);
        assert_eq!(px[(6 * w + 2990) * 3], 45000);
        assert!(px[(6 * w + 1500) * 3] > 45000);
        assert!(px[(6 * w + 1499) * 3] < 30000);
    }

    #[test]
    fn slide_reversal_renderer_maps_log_density_physically_and_preserves_color() {
        // Synthetic 120x180 E-6 slide in 10-bit log density (256 codes/D, higher = darker):
        // - outer border: opaque black slide mount / inter-frame gap (1010)
        // - top band (y 12..50): Dmin highlight (55)
        // - mid band (y 50..110): 18% neutral grey (275, ~0.86 D above Dmin)
        // - lower band (y 110..150): warm sunset patch (R=200, G=320, B=460)
        // - bottom band (y 150..168): deep shadow (770, ~2.80 D above Dmin)
        let (w, h) = (120usize, 180usize);
        let mut rgb = vec![0u16; w * h * 3];
        for y in 0..h {
            for x in 0..w {
                let i = (y * w + x) * 3;
                let (r, g, b) = if y < 12 || y >= 168 || x < 8 || x >= 112 {
                    (1010, 1010, 1010)
                } else if y < 50 {
                    (55, 55, 55)
                } else if y < 110 {
                    (275, 275, 275)
                } else if y < 150 {
                    (200, 320, 460)
                } else {
                    (770, 770, 770)
                };
                rgb[i] = r; rgb[i + 1] = g; rgb[i + 2] = b;
            }
        }
        let f = Frame10 { w, h, rgb, ir: None };
        let mut fp = FrontierParams::default();
        fp.film_channel = FilmChannel::Slide;
        fp.skin_weight = false;
        fp.green_shift = false;
        fp.sharpness = -3;
        fp.hypertone = HypertoneLevel::Off;
        fp.orientation = Orientation::Rot0;
        let out = SimplePositive::for_positive().with_frontier(fp).render(&f);

        let px = |x: usize, y: usize| -> (i32, i32, i32) {
            let i = (y * w + x) * 3;
            (out[i] as i32, out[i + 1] as i32, out[i + 2] as i32)
        };
        let hi = px(60, 30);
        let mid = px(60, 80);
        let warm = px(60, 130);
        let sh = px(60, 160);

        assert!(hi.1 > 56000, "slide highlight should be bright: {hi:?}");
        assert!(
            (22000..=39000).contains(&mid.1),
            "18% grey slide midtone must NOT be washed out to ~56000: {mid:?}"
        );
        assert!(sh.1 < 10000, "slide deep shadow should stay crisp and dark: {sh:?}");
        // Pure neutral patches stay neutral (SP500_REV_MTX rows sum to 1.000)
        assert!((mid.0 - mid.1).abs() < 400 && (mid.2 - mid.1).abs() < 400, "neutral drifted: {mid:?}");
        // Warm sunset cast is preserved (R > G > B)
        assert!(warm.0 > warm.1 + 6000 && warm.1 > warm.2 + 6000, "warm slide color lost: {warm:?}");

        // Operator DCMY adjustments: +D darkens, -D brightens, +C shifts toward cyan (lowers R)
        let out_dark = SimplePositive::for_positive().with_frontier(fp).with_adjust(Adjust::new(0, 0, 0, 3)).render(&f);
        let out_bright = SimplePositive::for_positive().with_frontier(fp).with_adjust(Adjust::new(0, 0, 0, -3)).render(&f);
        let out_cyan = SimplePositive::for_positive().with_frontier(fp).with_adjust(Adjust::new(4, 0, 0, 0)).render(&f);
        let mi = (80 * w + 60) * 3;
        assert!(out_dark[mi + 1] < out[mi + 1], "+D must darken slide");
        assert!(out_bright[mi + 1] > out[mi + 1], "-D must brighten slide");
        assert!(out_cyan[mi] < out[mi], "+C must shift slide toward cyan (lower R)");
    }

    fn with_serial<R>(f: impl FnOnce() -> R) -> R {
        TEST_FORCE_SERIAL.with(|c| c.set(true));
        let r = f();
        TEST_FORCE_SERIAL.with(|c| c.set(false));
        r
    }

    #[test]
    fn parallel_render_passes_match_serial_bit_for_bit() {
        let (w, h) = (640, 480);
        let mut rgb = vec![0u16; w * h * 3];
        for y in 0..h {
            for x in 0..w {
                let i = (y * w + x) * 3;
                let fx = x as f32 / (w - 1) as f32;
                let fy = y as f32 / (h - 1) as f32;
                let stripe = if ((x + y * 3) / 7) % 2 == 0 { 60.0 } else { 0.0 };
                rgb[i] = (140.0 + fx * 420.0 + fy * 80.0 + stripe) as u16;
                rgb[i + 1] = (210.0 + fy * 380.0 + (fx * 17.0).sin() * 40.0 + stripe * 0.5) as u16;
                rgb[i + 2] = (290.0 + (1.0 - fx) * 350.0 + fy * 60.0) as u16;
            }
        }
        let frame = Frame10 { w, h, rgb, ir: None };
        let mut fp = FrontierParams::default();
        fp.hypertone = HypertoneLevel::Normal;
        fp.sharpness = 2;
        fp.grain_suppress = 1;
        fp.orientation = Orientation::Rot0;
        let renderer = SimplePositive::for_negative().with_frontier(fp);

        // Full render_with_dims (covers Pass 2 + apply_hypertone + apply_hyper_sharp)
        let (sw, sh, ser_render) = with_serial(|| renderer.render_with_dims(&frame));
        let (pw, ph, par_render) = renderer.render_with_dims(&frame);
        assert_eq!((pw, ph), (sw, sh));
        assert_eq!(par_render, ser_render, "parallel render_with_dims differed from serial");

        // resize_aa_rgb16 downscale (exercises both x_lpf and y_lpf across band seams)
        let ser_dn = with_serial(|| resize_aa_rgb16(&ser_render, w, h, 420, 315));
        let par_dn = resize_aa_rgb16(&ser_render, w, h, 420, 315);
        assert_eq!(par_dn, ser_dn, "parallel downscale resize_aa_rgb16 differed from serial");

        // resize_aa_rgb16 upscale (exercises no-LPF path across band seams)
        let ser_up = with_serial(|| resize_aa_rgb16(&ser_render, w, h, 720, 540));
        let par_up = resize_aa_rgb16(&ser_render, w, h, 720, 540);
        assert_eq!(par_up, ser_up, "parallel upscale resize_aa_rgb16 differed from serial");

        // apply_hypertone directly
        let mut ht_ser = ser_render.clone();
        let mut ht_par = ser_render.clone();
        with_serial(|| apply_hypertone(&mut ht_ser, w, h, 0.30, 0.25));
        apply_hypertone(&mut ht_par, w, h, 0.30, 0.25);
        assert_eq!(ht_par, ht_ser, "parallel apply_hypertone differed from serial");

        // apply_hyper_sharp directly (exercises 5-tap ring buffer & halo snapshots across seams)
        let mut sh_ser = ser_render.clone();
        let mut sh_par = ser_render.clone();
        with_serial(|| apply_hyper_sharp(&mut sh_ser, w, h, 2, 1));
        apply_hyper_sharp(&mut sh_par, w, h, 2, 1);
        assert_eq!(sh_par, sh_ser, "parallel apply_hyper_sharp differed from serial");

        // rotate_rgb16 for Rot90Cw, Rot180, Rot270Cw
        for ori in [Orientation::Rot90Cw, Orientation::Rot180, Orientation::Rot270Cw] {
            let (srw, srh, ser_rot) = with_serial(|| rotate_rgb16(ser_render.clone(), w, h, ori));
            let (prw, prh, par_rot) = rotate_rgb16(ser_render.clone(), w, h, ori);
            assert_eq!((prw, prh), (srw, srh));
            assert_eq!(par_rot, ser_rot, "parallel rotate_rgb16({ori:?}) differed from serial");
        }
    }

    #[test]
    fn sunset_scene_preserves_warm_glow_and_fixed_channel_slopes() {
        // Synthetic C-41 sunset with wide R span, narrow B span, bright warm sky,
        // dark neutral mountain silhouette, and cool upper clouds.
        let (w, h) = (241usize, 384usize);
        let mut rgb = vec![0u16; w * h * 3];
        for y in 0..h {
            for x in 0..w {
                let i = (y * w + x) * 3;
                let (r, g, b) = if y < 24 || y >= 360 {
                    (130, 145, 175) // clear unexposed orange film base
                } else if y < 120 {
                    (230, 275, 345) // cool upper clouds
                } else if y < 230 {
                    (375, 370, 320) // warm golden sunset sky
                } else if y < 280 {
                    (425, 425, 385) // bright glowing horizon
                } else if y < 325 {
                    (275, 290, 290) // warm-neutral water reflection
                } else {
                    (145, 160, 190) // dark neutral mountain silhouette
                };
                rgb[i] = r; rgb[i + 1] = g; rgb[i + 2] = b;
            }
        }
        let raw = Frame10 { w, h, rgb, ir: None };
        let rb = RollBaseDensity::estimate_from_prescans(&[&raw], true, DEFAULT_NEGA_COLOR_BOOST)
            .expect("sunset roll base");
        assert!(rb.base_from_gap);
        let active = raw.crop_135_prescan_active();
        let mut fp = FrontierParams::frontier();
        fp.orientation = Orientation::Rot0;
        fp.sharpness = -3;
        fp.hypertone = HypertoneLevel::Off;
        let out = SimplePositive::for_frontier().with_frontier(fp).with_roll_base(Some(rb)).render(&active);

        let px = |y_raw: usize| -> (i32, i32, i32) {
            let y = y_raw.saturating_sub(26).min(active.h - 1);
            let i = (y * active.w + active.w / 2) * 3;
            (out[i] as i32, out[i + 1] as i32, out[i + 2] as i32)
        };
        let sky = px(175);
        let mtn = px(340);
        // Warm golden sunset sky MUST remain strongly warm (R > G >> B), never washed blue!
        assert!(
            sky.0 > sky.1 && sky.1 > sky.2 + 20000,
            "sunset sky lost warm glow: R={} G={} B={}", sky.0, sky.1, sky.2
        );
        // Dark mountain silhouette must stay neutral (no strong blue/red cast from stretched slopes)
        assert!(
            (mtn.0 - mtn.2).abs() < 3500,
            "dark mountain silhouette skewed: R={} G={} B={}", mtn.0, mtn.1, mtn.2
        );
    }

    #[test]
    fn under_over_dippa12_is_exact_linear_in_normal_range_and_expands_extremes() {
        // Normal range [256..=1280] (2.0 D wide): exact slope 1.000 (y = x + 252.0)
        for &x in &[256.0f32, 384.0, 512.0, 768.0, 1024.0, 1280.0] {
            let y = under_over_dippa12(x, 1.0);
            assert!((y - (x + 252.0)).abs() < 1e-3, "x={x}: expected {}, got {y}", x + 252.0);
        }
        // Monotonic expansion below 256 and above 1280
        let mut prev = under_over_dippa12(0.0, 1.0);
        for xi in 1..=2560 {
            let cur = under_over_dippa12(xi as f32, 1.0);
            assert!(cur >= prev, "UNDER_OVER non-monotonic at x={xi}: {prev} -> {cur}");
            prev = cur;
        }
        assert!(under_over_dippa12(64.0, 1.0) < 64.0 + 252.0, "toe must expand downward");
        assert!(under_over_dippa12(1792.0, 1.0) > 1792.0 + 252.0, "shoulder must expand upward");
        // ou_w == 0.0 is an exact linear identity modulo +252.0
        for &x in &[0.0f32, 64.0, 512.0, 1792.0, 2560.0] {
            assert!((under_over_dippa12(x, 0.0) - (x + 252.0)).abs() < 1e-3);
        }
    }

    #[test]
    fn nega_awb_guards_reject_extreme_shifts_and_damp_under_over_and_magenta_quadrant() {
        // Normal exposure & modest shift passes through unchanged (green always anchored to 0.0)
        let ok = apply_nega_awb_guards(30.0, -20.0, 400.0, 1.0, 65.0);
        assert_eq!(ok[1], 0.0);
        assert!((ok[0] - 30.0).abs() < 1e-3 && (ok[2] + 20.0).abs() < 1e-3);

        // Guard 1: Underexposure damping below 230.4 codes (linear ramp)
        let u = apply_nega_awb_guards(40.0, 20.0, 115.2, 1.0, 65.0);
        assert!((u[0] - 20.0).abs() < 0.2 && (u[2] - 10.0).abs() < 0.2, "under guard: {u:?}");
        assert_eq!(apply_nega_awb_guards(40.0, 20.0, 0.0, 1.0, 65.0), [0.0, 0.0, 0.0]);

        // Guard 2: Overexposure damping above 588.8 codes (zero at 1228.8)
        let o_half = apply_nega_awb_guards(40.0, 20.0, 908.8, 1.0, 65.0);
        assert!((o_half[0] - 20.0).abs() < 0.2, "over guard 50%: {o_half:?}");
        assert_eq!(apply_nega_awb_guards(40.0, 20.0, 1228.8, 1.0, 65.0), [0.0, 0.0, 0.0]);

        // Guard 3: Extreme-shift rejection (|raw_d| >= 200.0 -> 0)
        assert_eq!(apply_nega_awb_guards(200.0, 10.0, 400.0, 0.2, 65.0), [0.0, 0.0, 0.0]);
        assert_eq!(apply_nega_awb_guards(10.0, -205.0, 400.0, 0.2, 65.0), [0.0, 0.0, 0.0]);

        // Guard 4: 60-degree equilateral chromaticity guard when dR < 0 && dB < 0
        // At dR=-40, dB=-40: dist = sqrt((0.866*40)^2 + (-20)^2) = 40 < 50 -> full strength
        let q_in = apply_nega_awb_guards(-40.0, -40.0, 400.0, 1.0, 65.0);
        assert!((q_in[0] + 40.0).abs() < 0.2 && (q_in[2] + 40.0).abs() < 0.2, "quad <50: {q_in:?}");
        // At dR=-75, dB=-75: dist = 75 -> 2.0 - 0.02*75 = 0.5x
        let q_mid = apply_nega_awb_guards(-75.0, -75.0, 400.0, 1.0, 65.0);
        assert!((q_mid[0] + 37.5).abs() < 0.5 && (q_mid[2] + 37.5).abs() < 0.5, "quad 75: {q_mid:?}");
        // At dR=-110, dB=-110: dist = 110 >= 100 -> 0.0
        assert_eq!(apply_nega_awb_guards(-110.0, -110.0, 400.0, 1.0, 65.0), [0.0, 0.0, 0.0]);
    }

    #[test]
    fn prescan_and_finescan_match_with_shared_roll_base() {
        let make_scene = |w: usize, h: usize| -> Frame10 {
            let mut rgb = vec![0u16; w * h * 3];
            for y in 0..h {
                let fy = y as f32 / (h - 1) as f32;
                for x in 0..w {
                    let fx = x as f32 / (w - 1) as f32;
                    let i = (y * w + x) * 3;
                    rgb[i] = (140.0 + fy * 240.0 + fx * 30.0).round() as u16;
                    rgb[i + 1] = (165.0 + fy * 280.0).round() as u16;
                    rgb[i + 2] = (195.0 + fy * 290.0 - fx * 20.0).round() as u16;
                }
            }
            Frame10 { w, h, rgb, ir: None }
        };
        let pre = make_scene(224, 332);
        let fine = make_scene(672, 996); // > 320px wide (fine-scan path)
        let rb = RollBaseDensity::estimate_from_prescans(&[&pre], true, DEFAULT_NEGA_COLOR_BOOST)
            .expect("roll base");

        let mut fp = FrontierParams::frontier();
        fp.orientation = Orientation::Rot0;
        fp.sharpness = -3;
        fp.hypertone = HypertoneLevel::Off;
        let renderer = SimplePositive::for_frontier().with_frontier(fp).with_roll_base(Some(rb));

        let out_pre = renderer.render(&pre);
        let out_fine = renderer.render(&fine);
        // Sample matching normalized coordinates across frame; must match within <= 2 sRGB levels (~514 u16)
        for (fx, fy) in [(0.25f32, 0.25f32), (0.5, 0.5), (0.75, 0.75), (0.2, 0.8), (0.8, 0.2)] {
            let pi = (((fy * 331.0).round() as usize) * 224 + (fx * 223.0).round() as usize) * 3;
            let fi = (((fy * 995.0).round() as usize) * 672 + (fx * 671.0).round() as usize) * 3;
            for c in 0..3 {
                let diff = (out_pre[pi + c] as i32 - out_fine[fi + c] as i32).abs();
                assert!(
                    diff <= 600,
                    "prescan/finescan mismatch at ({fx},{fy}) ch={c}: pre={} fine={} (diff={diff})",
                    out_pre[pi + c], out_fine[fi + c]
                );
            }
        }
    }

    #[test]
    fn standard_channel_cmy_adjust_remains_strictly_bit_independent() {
        let f = synthetic_gradient_frame(80, 80);
        let base = SimplePositive::for_negative().render(&f);
        let cyan = SimplePositive::for_negative().with_adjust(Adjust::new(4, 0, 0, 0)).render(&f);
        let mut r_changed = false;
        for (b, c) in base.chunks_exact(3).zip(cyan.chunks_exact(3)) {
            if b[0] != c[0] { r_changed = true; }
            assert_eq!(b[1], c[1], "Adjust::c must not change G in Standard channel");
            assert_eq!(b[2], c[2], "Adjust::c must not change B in Standard channel");
        }
        assert!(r_changed, "Adjust::c must change R");
    }

    #[test]
    fn nega_under_contrast_gain_stays_unity_on_normal_and_high_contrast_daylight_frames() {
        // Verified NegaRefParam.dat @0x208a / FdiaSetup.dll 0x100551d8 thresholds (`288..416` above base):
        assert_eq!(nega_under_contrast_gain(416.0, 0.0, 0.80), 1.0);
        assert_eq!(nega_under_contrast_gain(480.0, 5.0, 0.80), 1.0);
        // High-contrast daylight frames (extreme_pct >= 20%) damp boost back to 1.000x even if thin
        assert_eq!(nega_under_contrast_gain(310.0, 20.0, 0.80), 1.0);
        assert_eq!(nega_under_contrast_gain(288.0, 25.0, 1.0), 1.0);
        // Genuinely thin, flat, underexposed negative ramps smoothly across 416 -> 384 -> 352 -> 320 -> 288
        let thin = nega_under_contrast_gain(288.0, 0.0, 0.80);
        assert!((thin - (1.0 + 0.80 * 0.333)).abs() < 1e-3, "got {thin}");
        assert!((nega_under_contrast_gain(320.0, 0.0, 1.0) - 1.275).abs() < 1e-3);
        assert!((nega_under_contrast_gain(352.0, 0.0, 1.0) - 1.159).abs() < 1e-3);
        assert!((nega_under_contrast_gain(384.0, 0.0, 1.0) - 1.063).abs() < 1e-3);
    }

    #[test]
    fn normal_daylight_c41_does_not_double_subtract_base_in_contrast_stage() {
        // Synthetic 128x128 C-41 daylight frame in absolute 256/D 10-bit space (after 0xB10E dwCoeff):
        // clear base ~ (140, 220, 260) -> base12_G ~ 440; interior spans ~ 180..480 codes above base
        // so post-UNDER_OVER `d_ae - base_uo[1]` is ~ 450..600 (> 416 => unity contrast 1.000x),
        // whereas the old double-subtracted `d_ae - base_uo_g` erroneously triggered ~1.2x contrast boost.
        let (w, h) = (128usize, 128usize);
        let mut rgb = Vec::with_capacity(w * h * 3);
        for y in 0..h {
            let t = y as f32 / (h - 1) as f32;
            let r = (140.0 + 110.0 + t * 240.0).round() as u16;
            let g = (220.0 + 110.0 + t * 240.0).round() as u16;
            let b = (260.0 + 110.0 + t * 240.0).round() as u16;
            for _x in 0..w {
                rgb.push(r);
                rgb.push(g);
                rgb.push(b);
            }
        }
        let f = Frame10 { w, h, rgb, ir: None };
        let rb = RollBaseDensity {
            base_dippa: [140.0, 220.0, 260.0],
            slope_ratio: [1.0, 1.0, 1.0],
            anchor_prescan_base: true,
            roll_mean_dippa: Some([370.0, 450.0, 490.0]),
            base_from_gap: true,
            frame_count: 1,
            film_end_raw_slopes: [1024; 3],
            film_end_raw_offsets: [0; 3],
        };
        let mut fp_on = FrontierParams::default();
        fp_on.over_under = ExposureCorrection::Normal;
        fp_on.hypertone = HypertoneLevel::Off;
        fp_on.sharpness = -3;
        let mut fp_off = fp_on;
        fp_off.over_under = ExposureCorrection::Off;

        let out_on = SimplePositive::for_negative().with_roll_base(Some(rb)).with_frontier(fp_on).render(&f);
        let out_off = SimplePositive::for_negative().with_roll_base(Some(rb)).with_frontier(fp_off).render(&f);

        let mean_abs_diff: f64 = out_on
            .iter()
            .zip(out_off.iter())
            .map(|(&a, &b)| (a as i32 - b as i32).abs() as f64)
            .sum::<f64>()
            / out_on.len() as f64;
        assert!(mean_abs_diff <= 1.0, "expected unity CONTRAST on normal daylight frame, got mean_abs_diff={mean_abs_diff:.3}");
    }

    #[test]
    fn contrast_chroma_damping_protects_colorful_frames_and_boosts_thin_neutral() {
        let (w, h) = (128usize, 128usize);
        // Build a thin, flat, truly neutral negative (`f_thin`) and estimate `rb` directly from it
        // (matching real RollBaseDensity calibration so post-FILM_END RGB has zero artificial cast).
        // Because `SP500_NEGA_GAIN` scales R/G/B differently, generate `f_thin` in pre-profile codes
        // where post-input_dippa R ≈ G ≈ B across the thin `t = 0..1` ramp (`~180` codes above base).
        let base_dp = [400.0f32, 400.0, 400.0];
        let mut rgb_thin = Vec::with_capacity(w * h * 3);
        let mut rgb_col = Vec::with_capacity(w * h * 3);
        // Approximate inverse of NegaInputProfile::GENERIC diagonal (1.200, 1.186, 0.900)
        let inv_g = [1.0 / 1.200f32, 1.0 / 1.186, 1.0 / 0.900];
        for y in 0..h {
            let t = y as f32 / (h - 1) as f32;
            let d = 175.0 + 35.0 + t * 90.0; // thin, flat (~100 codes above 200 dp base -> 12-bit ~180)
            let r_t = (d * inv_g[0]).round() as u16;
            let g_t = (d * inv_g[1]).round() as u16;
            let b_t = (d * inv_g[2]).round() as u16;
            // Colorful moderate-density frame (`~300` 12-bit above base, >25% chromatic pixels)
            let d_c = 175.0 + 95.0 + t * 110.0;
            for x in 0..w {
                rgb_thin.extend_from_slice(&[r_t, g_t, b_t]);
                let s = if x < w / 2 { 55.0 } else { -55.0 };
                let r_c = ((d_c + s) * inv_g[0]).round().clamp(0.0, 1023.0) as u16;
                let g_c = (d_c * inv_g[1]).round().clamp(0.0, 1023.0) as u16;
                let b_c = ((d_c - s) * inv_g[2]).round().clamp(0.0, 1023.0) as u16;
                rgb_col.extend_from_slice(&[r_c, g_c, b_c]);
            }
        }
        let f_thin = Frame10 { w, h, rgb: rgb_thin, ir: None };
        let f_col = Frame10 { w, h, rgb: rgb_col, ir: None };
        let rb = RollBaseDensity {
            base_dippa: [base_dp[0] * 0.5, base_dp[1] * 0.5, base_dp[2] * 0.5],
            slope_ratio: [1.0, 1.0, 1.0],
            anchor_prescan_base: true,
            roll_mean_dippa: Some([base_dp[0] * 0.5 + 150.0, base_dp[1] * 0.5 + 150.0, base_dp[2] * 0.5 + 150.0]),
            base_from_gap: true,
            frame_count: 1,
            film_end_raw_slopes: [1024; 3],
            film_end_raw_offsets: [0; 3],
        };
        let mut fp_on = FrontierParams::default();
        fp_on.over_under = ExposureCorrection::Normal;
        fp_on.hypertone = HypertoneLevel::Off;
        fp_on.sharpness = -3;
        let mut fp_off = fp_on;
        fp_off.over_under = ExposureCorrection::Off;

        let lum_std = |buf: &[u16]| -> f64 {
            let mut sum = 0.0f64;
            let mut sum2 = 0.0f64;
            let n = (buf.len() / 3) as f64;
            for px in buf.chunks_exact(3) {
                let y = 0.2126 * (px[0] >> 8) as f64 + 0.7152 * (px[1] >> 8) as f64 + 0.0722 * (px[2] >> 8) as f64;
                sum += y;
                sum2 += y * y;
            }
            let m = sum / n;
            (sum2 / n - m * m).max(0.0).sqrt()
        };

        let col_on = SimplePositive::for_negative().with_roll_base(Some(rb)).with_frontier(fp_on).render(&f_col);
        let col_off = SimplePositive::for_negative().with_roll_base(Some(rb)).with_frontier(fp_off).render(&f_col);
        let col_ratio = lum_std(&col_on) / lum_std(&col_off).max(1.0);
        assert!(col_ratio < 1.08, "colorful frame should not get spurious CONTRAST boost (ratio={col_ratio:.3})");

        let thin_on = SimplePositive::for_negative().with_roll_base(Some(rb)).with_frontier(fp_on).render(&f_thin);
        let thin_off = SimplePositive::for_negative().with_roll_base(Some(rb)).with_frontier(fp_off).render(&f_thin);
        let thin_ratio = lum_std(&thin_on) / lum_std(&thin_off).max(1.0);
        assert!(thin_ratio > 1.15, "thin flat low-chroma negative should still receive contrast boost (ratio={thin_ratio:.3})");
    }

    #[test]
    fn film_end_roll_slope_equalizes_c41_dye_gammas_and_ramps_with_frame_count() {
        let (w, h) = (120usize, 180usize);
        let mut rgb = vec![0u16; w * h * 3];
        for y in 0..h {
            let t = y as f32 / (h - 1) as f32;
            // Realistic SP-500 C-41 dye ratio where G has wider span than R and B (OLS G/R > 1.15, G/B > 1.35)
            let r0 = (120.0 + t * 200.0).round() as u16;
            let g0 = (140.0 + t * 280.0).round() as u16;
            let b0 = (150.0 + t * 170.0).round() as u16;
            for x in 0..w {
                let i = (y * w + x) * 3;
                rgb[i] = r0;
                rgb[i + 1] = g0;
                rgb[i + 2] = b0;
            }
        }
        let f = Frame10 { w, h, rgb, ir: None };
        let f1 = [&f];
        let rb1 = RollBaseDensity::estimate_from_prescans(&f1, true, DEFAULT_NEGA_COLOR_BOOST).unwrap();
        assert_eq!(rb1.slope_ratio, [1.0, 1.0, 1.0], "N=1 ramp must be 0%");

        let f6: Vec<&Frame10> = std::iter::repeat(&f).take(6).collect();
        let rb6 = RollBaseDensity::estimate_from_prescans(&f6, true, DEFAULT_NEGA_COLOR_BOOST).unwrap();
        assert!((rb6.slope_ratio[0] - 1.050).abs() < 1e-4, "N=6 R slope: {:?}", rb6.slope_ratio);
        assert_eq!(rb6.slope_ratio[1], 1.0);
        assert!((rb6.slope_ratio[2] - 1.075).abs() < 1e-4, "N=6 B slope: {:?}", rb6.slope_ratio);

        let f12: Vec<&Frame10> = std::iter::repeat(&f).take(12).collect();
        let rb12 = RollBaseDensity::estimate_from_prescans(&f12, true, DEFAULT_NEGA_COLOR_BOOST).unwrap();
        assert!((rb12.slope_ratio[0] - 1.100).abs() < 1e-4, "N=12 R slope: {:?}", rb12.slope_ratio);
        assert_eq!(rb12.slope_ratio[1], 1.0);
        assert!((rb12.slope_ratio[2] - 1.150).abs() < 1e-4, "N=12 B slope: {:?}", rb12.slope_ratio);
    }

    #[test]
    fn under_over_dippa12_for_base_matches_fdiasetup_shift() {
        // Exact FdiaSetup.dll 0x100536b1 oracle check on roll 3639 (BaseDensity_G = 242):
        // out[512] = under_over(512 + 128 - 242) = 398 + 252 = 650.0
        let y512 = under_over_dippa12_for_base(512.0, 242.0, 1.0);
        assert!((y512 - 650.0).abs() < 1e-3, "expected 650.0, got {y512}");
        let y640 = under_over_dippa12_for_base(640.0, 242.0, 1.0);
        assert!((y640 - 778.0).abs() < 1e-3, "expected 778.0, got {y640}");
    }

    #[test]
    fn frontier_stdtone_refit_matches_colordata_toe_and_ceiling_monotonically() {
        for c in 0..3 {
            let mut prev = -1.0f32;
            for k in 0..=1023 {
                let v = frontier_stdtone_pd_dippa10(c, k as f32, 1.0, 0.0, true);
                assert!(v + 1e-6 >= prev, "STDTONE ch={c} non-monotonic at k={k}: {prev} -> {v}");
                prev = v;
            }
            let floor = frontier_stdtone_pd_dippa10(c, 0.0, 1.0, 0.0, true) * 1023.0;
            let ceil = frontier_stdtone_pd_dippa10(c, 1023.0, 1.0, 0.0, true) * 1023.0;
            assert!((floor - 31.0).abs() < 0.5, "ch={c} toe floor={floor}");
            assert!((ceil - 963.0).abs() < 0.5, "ch={c} highlight ceiling={ceil}");
        }
        // Subtle olive-green lower-mid shadow toe (R < G at k=352, matching ColorData.dat 203 vs 212)
        let r352 = frontier_stdtone_pd_dippa10(0, 352.0, 1.0, 0.0, true) * 1023.0;
        let g352 = frontier_stdtone_pd_dippa10(1, 352.0, 1.0, 0.0, true) * 1023.0;
        assert!(r352 < g352 && (g352 - r352) > 5.0 && (g352 - r352) < 20.0, "r352={r352} g352={g352}");
    }

    #[test]
    fn density_hypertone_opens_high_dr_shadows_preserves_pure_blacks_and_hue() {
        let make = |w: usize, h: usize| -> Frame10 {
            let mut rgb = vec![0u16; w * h * 3];
            for y in 0..h {
                for x in 0..w {
                    let i = (y * w + x) * 3;
                    let (r, g, b) = if y < h / 12 {
                        (45, 45, 45) // pure black film rebate / deep shadow <= 160 d10
                    } else if y < h / 2 {
                        // dark shadow pocket with warm/amber hue
                        (135, 128, 115)
                    } else if y < (h * 3) / 4 {
                        // bright sunlit sky/highlight
                        (440, 490, 530)
                    } else {
                        // vivid warm-orange midtone patch
                        (390, 320, 250)
                    };
                    rgb[i] = r; rgb[i + 1] = g; rgb[i + 2] = b;
                }
            }
            Frame10 { w, h, rgb, ir: None }
        };
        let f_pre = make(120, 180);
        let f_fine = make(360, 540);
        let mut fp_off = FrontierParams::frontier();
        fp_off.orientation = Orientation::Rot0;
        fp_off.sharpness = -3;
        fp_off.hypertone = HypertoneLevel::Off;
        let mut fp_auto = fp_off;
        fp_auto.hypertone = HypertoneLevel::Auto;

        let out_off = SimplePositive::for_frontier().with_frontier(fp_off).render(&f_pre);
        let out_auto = SimplePositive::for_frontier().with_frontier(fp_auto).render(&f_pre);
        let out_fine = SimplePositive::for_frontier().with_frontier(fp_auto).render(&f_fine);

        let px = |buf: &[u16], w: usize, h: usize, fy: f32| -> (i32, i32, i32) {
            let y = ((h as f32 * fy).round() as usize).min(h - 1);
            let i = (y * w + w / 2) * 3;
            (buf[i] as i32, buf[i + 1] as i32, buf[i + 2] as i32)
        };
        let blk_auto = px(&out_auto, 120, 180, 0.04);
        assert!(blk_auto.1 < 5000, "pure black border must stay crisp dark: {blk_auto:?}");

        let sh_off = px(&out_off, 120, 180, 0.28);
        let sh_auto = px(&out_auto, 120, 180, 0.28);
        assert!(
            sh_auto.1 > sh_off.1 + 900,
            "Auto density Hyper-Tone must lift high-DR shadows: off={} auto={}",
            sh_off.1, sh_auto.1
        );

        let hi_off = px(&out_off, 120, 180, 0.62);
        let hi_auto = px(&out_auto, 120, 180, 0.62);
        assert!(
            hi_auto.1 < hi_off.1,
            "Auto density Hyper-Tone must soften bright highlights: off={} auto={}",
            hi_off.1, hi_auto.1
        );

        // Warm patch hue ordering (R > G > B) preserved
        let wm_auto = px(&out_auto, 120, 180, 0.88);
        assert!(wm_auto.0 > wm_auto.1 && wm_auto.1 > wm_auto.2, "warm hue skewed: {wm_auto:?}");

        // Scale invariance: prescan and 3x fine scan match closely
        let sh_fine = px(&out_fine, 360, 540, 0.28);
        assert!(
            (sh_auto.1 - sh_fine.1).abs() < 1200,
            "density Hyper-Tone must be scale invariant: pre={} fine={}",
            sh_auto.1, sh_fine.1
        );
    }

    #[test]
    fn unit_nega_input_profile_overrides_generic_matrix() {
        let f = synthetic_gradient_frame(80, 80);
        let base = SimplePositive::for_frontier().render(&f);

        let custom = NegaInputProfile {
            mtx: [
                [1.18, -0.04, 0.01],
                [-0.02, 1.08, -0.02],
                [0.08, -0.06, 1.06],
            ],
            gain: [1.14, 1.04, 0.88],
        };
        assert!(custom.is_valid());
        let with_custom = SimplePositive::for_frontier().with_nega_input(Some(custom)).render(&f);
        assert_ne!(base, with_custom, "valid per-unit NegaInputProfile must affect output");

        // Invalid profile (NaN / out-of-range) must be ignored safely
        let invalid = NegaInputProfile {
            mtx: [[f32::NAN, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
            gain: [1.0, 1.0, 1.0],
        };
        assert!(!invalid.is_valid());
        let with_invalid = SimplePositive::for_frontier().with_nega_input(Some(invalid)).render(&f);
        assert_eq!(base, with_invalid, "invalid NegaInputProfile must fall back to generic");
    }

    #[test]
    fn frontier_color3d_sky_blue_and_composed_cache_match() {
        // Verify saturated azure sky (12, 18, 26) matches Frontier's blue rendering (no cyan-green shift)
        let r = 12.0 * 32.0 / 1023.0;
        let g = 18.0 * 32.0 / 1023.0;
        let b = 26.0 * 32.0 / 1023.0;
        let sky = frontier_color3d_pd(r, g, b);
        assert!(
            (sky[0] - 0.385).abs() < 0.03 && (sky[1] - 0.623).abs() < 0.03 && sky[2] > 0.96,
            "COLOR3D sky blue drifted: {sky:?}"
        );
        // Composed runtime 33^3 cache matches direct MLP composition tightly across the gamut
        for &(tr, tg, tb) in &[
            (0.0f32, 0.0, 0.0),
            (0.25, 0.25, 0.25),
            (0.50, 0.50, 0.50),
            (0.75, 0.72, 0.35),
            (0.37, 0.56, 0.81),
            (0.72, 0.53, 0.41),
            (0.90, 0.90, 0.90),
        ] {
            let c3 = frontier_color3d_pd(tr, tg, tb);
            let direct = frontier_pd_to_srgb(c3[0], c3[1], c3[2]);
            let cached = eval_composed_33(tr, tg, tb);
            for c in 0..3 {
                assert!(
                    (direct[c] - cached[c]).abs() <= 0.008,
                    "composed cache mismatch at ({tr},{tg},{tb}) ch={c}: direct={} cached={}",
                    direct[c], cached[c]
                );
            }
        }
    }

    #[test]
    fn roll_base_rma_slope_resists_chromatic_inversion() {
        // Build 12 frames whose green channel has higher spread than R/B PLUS strong anti-correlated
        // chroma patches (simulating dense/colorful rolls like 0015 where OLS cov/var < 1.0).
        let (w, h) = (64usize, 64usize);
        let mut frames = Vec::new();
        for fi in 0..12 {
            let mut rgb = vec![0u16; w * h * 3];
            let lum_shift = (fi as i32 - 6) * 14;
            let hue_flip = if fi % 2 == 0 { 1i32 } else { -1 };
            for y in 0..h {
                for x in 0..w {
                    let i = (y * w + x) * 3;
                    let stripe = if (x / 8 + y / 8) % 2 == 0 { 1i32 } else { -1 };
                    let g = (400 + lum_shift + stripe * 48).clamp(80, 900) as u16;
                    let r = (390 + lum_shift * 9 / 10 + stripe * 28 + hue_flip * 26).clamp(80, 900) as u16;
                    let b = (380 + lum_shift * 8 / 10 + stripe * 24 - hue_flip * 24).clamp(80, 900) as u16;
                    rgb[i] = r; rgb[i + 1] = g; rgb[i + 2] = b;
                }
            }
            frames.push(Frame10 { w, h, rgb, ir: None });
        }
        let refs: Vec<&Frame10> = frames.iter().collect();
        let rb = RollBaseDensity::estimate_from_prescans(&refs, true, 1.0).expect("rma roll base");
        assert!(
            rb.slope_ratio[0] > 1.04 && rb.slope_ratio[2] > 1.04,
            "RMA slope should stay > 1.04 despite chroma variance, got {:?}",
            rb.slope_ratio
        );
    }

    #[test]
    fn hypertone_auto_stays_silent_on_normal_dr_frames() {
        let (w, h) = (120usize, 180usize);
        let mut rgb = vec![0u16; w * h * 3];
        for y in 0..h {
            for x in 0..w {
                let i = (y * w + x) * 3;
                // Narrow/normal dynamic range (~150 raw codes spread, span_d10 < 450)
                let v = (280 + ((y * 110) / h) + ((x * 20) / w)) as u16;
                rgb[i] = v; rgb[i + 1] = v; rgb[i + 2] = v;
            }
        }
        let frame = Frame10 { w, h, rgb, ir: None };
        let mut fp_off = FrontierParams::frontier();
        fp_off.orientation = Orientation::Rot0;
        fp_off.sharpness = -3;
        fp_off.hypertone = HypertoneLevel::Off;
        let mut fp_auto = fp_off;
        fp_auto.hypertone = HypertoneLevel::Auto;

        let out_off = SimplePositive::for_frontier().with_frontier(fp_off).render(&frame);
        let out_auto = SimplePositive::for_frontier().with_frontier(fp_auto).render(&frame);
        let mae: f64 = out_off
            .iter()
            .zip(out_auto.iter())
            .map(|(&a, &b)| (a as f64 - b as f64).abs() / 65535.0)
            .sum::<f64>()
            / out_off.len() as f64;
        assert!(mae < 0.01, "Auto Hyper-Tone must stay silent on normal DR, got MAE={mae}");
    }

    #[test]
    fn nega_ae_suppresses_bright_and_dark_backgrounds() {
        let make_scene = |w: usize, h: usize, bg: u16, fg: [u16; 3]| -> Vec<u16> {
            let mut rgb = vec![0u16; w * h * 3];
            for y in 0..h {
                for x in 0..w {
                    let i = (y * w + x) * 3;
                    let in_cx = x >= w * 3 / 10 && x < w * 7 / 10;
                    let in_cy = y >= h * 3 / 10 && y < h * 7 / 10;
                    let tex = (((x * 13 + y * 7) % 19) as u16).saturating_sub(9);
                    let (r, g, b) = if in_cx && in_cy {
                        (fg[0] + tex, fg[1] + tex, fg[2] + tex)
                    } else {
                        (bg + tex, bg + tex, bg + tex)
                    };
                    rgb[i] = r.min(1023);
                    rgb[i + 1] = g.min(1023);
                    rgb[i + 2] = b.min(1023);
                }
            }
            rgb
        };
        let bright_bg = make_scene(240, 356, 520, [280, 270, 260]);
        let dark_bg = make_scene(240, 356, 170, [420, 400, 380]);
        let (_, d_bright) = estimate_nega_ae_12(
            &bright_bg,
            240,
            356,
            5,
            false,
            |_, _, _| false,
            true,
            DEFAULT_NEGA_COLOR_BOOST,
            &NegaInputProfile::GENERIC,
            [1.0; 3],
            [0.0; 3],
            128.0,
            1.0,
        )
        .expect("bright_bg nega_ae");
        let (_, d_dark) = estimate_nega_ae_12(
            &dark_bg,
            240,
            356,
            5,
            false,
            |_, _, _| false,
            true,
            DEFAULT_NEGA_COLOR_BOOST,
            &NegaInputProfile::GENERIC,
            [1.0; 3],
            [0.0; 3],
            128.0,
            1.0,
        )
        .expect("dark_bg nega_ae");
        assert!(
            d_bright < -10.0,
            "bright-background high-key scene should lower d_ae, got delta={d_bright}"
        );
        assert!(
            d_dark > 10.0,
            "dark-background scene should raise d_ae, got delta={d_dark}"
        );

        // Resolution invariance: 240x356 vs 3x nearest-neighbor 720x1068
        let mut bright_big = vec![0u16; 720 * 1068 * 3];
        for y in 0..1068 {
            let sy = y / 3;
            for x in 0..720 {
                let sx = x / 3;
                let si = (sy * 240 + sx) * 3;
                let di = (y * 720 + x) * 3;
                bright_big[di..di + 3].copy_from_slice(&bright_bg[si..si + 3]);
            }
        }
        let (m_small, _) = estimate_nega_ae_12(
            &bright_bg,
            240,
            356,
            5,
            false,
            |_, _, _| false,
            true,
            DEFAULT_NEGA_COLOR_BOOST,
            &NegaInputProfile::GENERIC,
            [1.0; 3],
            [0.0; 3],
            128.0,
            1.0,
        )
        .unwrap();
        let (m_big, d_big) = estimate_nega_ae_12(
            &bright_big,
            720,
            1068,
            5,
            false,
            |_, _, _| false,
            true,
            DEFAULT_NEGA_COLOR_BOOST,
            &NegaInputProfile::GENERIC,
            [1.0; 3],
            [0.0; 3],
            128.0,
            1.0,
        )
        .unwrap();
        let diff = ((m_big + d_big) - (m_small + d_bright)).abs();
        assert!(
            diff <= 5.0,
            "NegaAe must be resolution-invariant: small={} big={} diff={diff}",
            m_small + d_bright,
            m_big + d_big
        );
    }

    #[test]
    fn hypertone_auto_compresses_highlights_independently() {
        let (w, h) = (120usize, 180usize);
        let mut rgb_hi = vec![0u16; w * h * 3];
        for y in 0..h {
            for x in 0..w {
                let i = (y * w + x) * 3;
                let v = if y < h * 4 / 100 {
                    580u16
                } else if y < h * 20 / 100 {
                    470u16
                } else if y < h * 94 / 100 {
                    290u16
                } else {
                    230u16
                };
                rgb_hi[i] = v;
                rgb_hi[i + 1] = v;
                rgb_hi[i + 2] = v;
            }
        }
        let frame_hi = Frame10 { w, h, rgb: rgb_hi, ir: None };
        let mut fp_off = FrontierParams::frontier();
        fp_off.orientation = Orientation::Rot0;
        fp_off.sharpness = -3;
        fp_off.hypertone = HypertoneLevel::Off;
        let mut fp_auto = fp_off;
        fp_auto.hypertone = HypertoneLevel::Auto;

        let out_off = SimplePositive::for_frontier().with_frontier(fp_off).render(&frame_hi);
        let out_auto = SimplePositive::for_frontier().with_frontier(fp_auto).render(&frame_hi);
        let sample_g = |buf: &[u16], fy: f32| -> i32 {
            let y = ((h as f32 * fy).round() as usize).min(h - 1);
            buf[(y * w + w / 2) * 3 + 1] as i32
        };
        let hi_off = sample_g(&out_off, 0.12);
        let hi_auto = sample_g(&out_auto, 0.12);
        assert!(
            hi_auto < hi_off - 500,
            "Auto Hyper-Tone must compress high highlights independently: off={hi_off} auto={hi_auto}"
        );
        let sh_off = sample_g(&out_off, 0.97);
        let sh_auto = sample_g(&out_auto, 0.97);
        assert!(
            (sh_auto - sh_off).abs() < 300,
            "Auto Hyper-Tone highlight compression must not lift normal shadows: off={sh_off} auto={sh_auto}"
        );

        // Normal-DR frame with d10_p99 < 785 and d10_p01 > 280 must be strictly bit-identical
        let mut rgb_norm = vec![0u16; w * h * 3];
        for y in 0..h {
            for x in 0..w {
                let i = (y * w + x) * 3;
                let v = (280 + (y * 80) / h) as u16;
                rgb_norm[i] = v;
                rgb_norm[i + 1] = v;
                rgb_norm[i + 2] = v;
            }
        }
        let frame_norm = Frame10 { w, h, rgb: rgb_norm, ir: None };
        let norm_off = SimplePositive::for_frontier().with_frontier(fp_off).render(&frame_norm);
        let norm_auto = SimplePositive::for_frontier().with_frontier(fp_auto).render(&frame_norm);
        assert_eq!(norm_off, norm_auto, "Auto Hyper-Tone must be bit-identical to Off on normal-DR frames");
    }

    #[test]
    fn with_max_render_threads_caps_and_restores_across_panic() {
        let baseline = effective_max_threads(8);
        assert!(baseline >= 1);

        // Cap to 1
        with_max_render_threads(1, || {
            assert_eq!(effective_max_threads(8), 1);
            assert_eq!(parallel_thread_count(100_000_000, 1_000), 1);
            // Nested override restores outer override
            with_max_render_threads(2, || {
                let avail = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(1);
                assert_eq!(effective_max_threads(8), 2.min(avail));
            });
            assert_eq!(effective_max_threads(8), 1);
        });
        assert_eq!(effective_max_threads(8), baseline);

        // Panic inside closure must still restore override
        let res = std::panic::catch_unwind(|| {
            with_max_render_threads(1, || {
                assert_eq!(effective_max_threads(8), 1);
                panic!("boom");
            });
        });
        assert!(res.is_err());
        assert_eq!(effective_max_threads(8), baseline);
    }
}
