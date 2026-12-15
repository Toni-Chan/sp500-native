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
use crate::packed::Frame10;

/// Per-frame operator corrections, the legacy C / M / Y / D keys. Each is an integer in -10..=10
/// (the legacy manual allows up to 20 colour and 50 density steps; the owner set the range to ±10).
/// Applied host-side only: no scanner request carries them (see docs/SCAN_FLOW.md "Adjustments").
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Adjust { pub c: i8, pub m: i8, pub y: i8, pub d: i8 }

/// Legacy "Key Step Width Setup", negative master channel: C/M/Y 8, Dc/Dm/Dy 15 key units per click.
/// [DATA] SP500 condition setup manual and Param/imgp/corrch-sys.dat (reversal: 4 / 8).
pub const STEP_WIDTH_CMY: i32 = 8;
pub const STEP_WIDTH_D: i32 = 15;
pub const ADJUST_MIN: i8 = -10;
pub const ADJUST_MAX: i8 = 10;
/// FdiaSetup DCMY: one key unit = 10000/K 12-bit hub codes, K = 4296 on the negative hub. [CODE]
pub const DCMY_K_NEG: f32 = 4296.0;
/// Hub scale, negative: 512 codes per 1.0 D. [CODE formula, ESTIMATE-strong scale]
pub const HUB_CODES_PER_D: f32 = 512.0;
/// 10-bit scanner domain, Normal mode: Rela = 256 codes per 1.0 D (Hi: 384). [CODE initialisers; DATA]
pub const SCANNER_CODES_PER_D_NORMAL: f32 = 256.0;

impl Adjust {
    pub fn new(c: i32, m: i32, y: i32, d: i32) -> Self {
        Self {
            c: c.clamp(-10, 10) as i8,
            m: m.clamp(-10, 10) as i8,
            y: y.clamp(-10, 10) as i8,
            d: d.clamp(-10, 10) as i8,
        }
    }
    pub fn is_neutral(&self) -> bool { *self == Adjust::default() }
    /// Key units per channel (R, G, B) = 8·(C, M, Y) + 15·D. [DATA step widths; ESTIMATE C→R, M→G, Y→B]
    pub fn key_units_rgb(&self) -> [i32; 3] {
        let (c, m, y, d) = (self.c as i32, self.m as i32, self.y as i32, self.d as i32);
        [STEP_WIDTH_CMY * c + STEP_WIDTH_D * d, STEP_WIDTH_CMY * m + STEP_WIDTH_D * d, STEP_WIDTH_CMY * y + STEP_WIDTH_D * d]
    }
    /// Offset added to the 12-bit negative hub code of each channel: −key·10000/4296 (negated for
    /// negatives [CODE FdiaSetup FUN_100048f0]). Hub: higher code = denser negative = brighter print.
    pub fn hub_offset_rgb(&self) -> [f32; 3] {
        let k = self.key_units_rgb();
        [-(k[0] as f32) * 10000.0 / DCMY_K_NEG, -(k[1] as f32) * 10000.0 / DCMY_K_NEG, -(k[2] as f32) * 10000.0 / DCMY_K_NEG]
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
    /// Change one key by `delta` clicks (clamped). 0 = C, 1 = M, 2 = Y, 3 = D.
    pub fn bump(&mut self, key: usize, delta: i32) {
        let f = |v: i8| (v as i32 + delta).clamp(ADJUST_MIN as i32, ADJUST_MAX as i32) as i8;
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
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Orientation {
    #[default]
    Rot0,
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
            film_channel: FilmChannel::Fuji,
            monotone: MonotoneMode::Off,
            orientation: Orientation::Rot0,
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
            film_channel: FilmChannel::Standard,
            monotone: MonotoneMode::Off,
            orientation: Orientation::Rot0,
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
    fn name(&self) -> String;
}

#[derive(Debug, Clone, Copy)]
pub struct SimplePositive {
    pub invert: bool,
    pub lo_pct: f32,
    pub hi_pct: f32,
    pub gamma: f32,
    pub adjust: Adjust,
    /// Effective density span (decades) for negative density -> linear print light conversion.
    /// `0.0` disables the Hurter-Driffield print curve and uses `t^(1/gamma)` directly.
    pub density_span: f32,
    /// Photographic paper highlight-shoulder compression `k` (`L*(1+k)/(L+k)`).
    pub shoulder_k: f32,
    /// Inverse-chroma-weighted neutral midtone balance strength (`0.0..=1.0`, negatives only).
    pub wb_strength: f32,
    /// Apply generic SP500 Nega FFPF density matrix (`INPUT_MTX` + `INPUT_1DLUT_2`) [CODE NegaInput_RD3.prf].
    pub nega_profile: bool,
    /// Mild density-space chroma separation before operator C/M/Y/D `Adjust` (`1.0` = neutral).
    pub color_boost: f32,
    /// Phase B Frontier color, scene light-weighting, tone, Hyper-Tone, sharpness & orientation recipe.
    pub frontier: FrontierParams,
}

/// Exact SP500 (`LUKE`) `NegaInput_RD3.prf` `INPUT_MTX` (3x3 dye-crosstalk matrix in density space)
/// and `INPUT_1DLUT_2` (per-channel dye-gamma equalization) [CODE NegaInput_RD3.prf].
const SP500_NEGA_MTX: [[f32; 3]; 3] = [
    [ 1.082_308, -0.001_018,  0.023_330],
    [-0.038_482,  1.126_231, -0.033_277],
    [ 0.116_454, -0.082_564,  1.008_411],
];
const SP500_NEGA_GAIN: [f32; 3] = [1.108_398, 1.052_734, 0.892_578];

impl SimplePositive {
    /// Strict per-channel negative renderer (C/M/Y keys stay bit-independent across channels).
    /// For full Frontier S2 Image Intelligence (Fuji palette, Auto Hyper-Tone, Hyper-Sharpness,
    /// skin-tone weighting), use `SimplePositive::for_frontier()` or `.with_frontier(FrontierParams::frontier())`.
    pub fn for_negative() -> Self {
        Self {
            invert: false,
            lo_pct: 0.30,
            hi_pct: 99.70,
            gamma: 2.2,
            adjust: Adjust::default(),
            density_span: 2.35,
            shoulder_k: 0.30,
            wb_strength: 0.78,
            nega_profile: true,
            color_boost: 1.10,
            frontier: FrontierParams::neutral(),
        }
    }
    /// Full Frontier S2 color/tone/Image Intelligence negative renderer.
    pub fn for_frontier() -> Self {
        Self::for_negative().with_frontier(FrontierParams::frontier())
    }
    pub fn for_positive() -> Self {
        let mut fp = FrontierParams::default();
        fp.film_channel = FilmChannel::Slide;
        fp.skin_weight = false;
        fp.over_under = ExposureCorrection::Low;
        Self {
            invert: true,
            lo_pct: 0.40,
            hi_pct: 99.60,
            gamma: 2.2,
            adjust: Adjust::default(),
            density_span: 0.0,
            shoulder_k: 0.0,
            wb_strength: 0.0,
            nega_profile: false,
            color_boost: 1.0,
            frontier: fp,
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
}

#[inline(always)]
fn srgb_oetf(l: f32) -> f32 {
    let l = l.clamp(0.0, 1.0);
    if l <= 0.003_130_8 { 12.92 * l } else { 1.055 * l.powf(1.0 / 2.4) - 0.055 }
}

#[inline(always)]
fn input_dippa(r0: f32, g0: f32, b0: f32, nega_profile: bool, color_boost: f32) -> [f32; 3] {
    let (mut r, mut g, mut b) = if nega_profile {
        let r1 = SP500_NEGA_MTX[0][0] * r0 + SP500_NEGA_MTX[0][1] * g0 + SP500_NEGA_MTX[0][2] * b0;
        let g1 = SP500_NEGA_MTX[1][0] * r0 + SP500_NEGA_MTX[1][1] * g0 + SP500_NEGA_MTX[1][2] * b0;
        let b1 = SP500_NEGA_MTX[2][0] * r0 + SP500_NEGA_MTX[2][1] * g0 + SP500_NEGA_MTX[2][2] * b0;
        (r1 * SP500_NEGA_GAIN[0], g1 * SP500_NEGA_GAIN[1], b1 * SP500_NEGA_GAIN[2])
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

/// Clean-room Frontier `COLOR3D` paper-to-sRGB palette sculpt + `CHROMA` (`VividLevel`) + `MONOTONE`.
#[inline(always)]
fn apply_frontier_color(
    mut r: f32,
    mut g: f32,
    mut b: f32,
    fp: &FrontierParams,
    is_neg: bool,
) -> [f32; 3] {
    // 1. CHROMA (VividLevel -9..+9) with vibrance protection near gamut boundary
    if fp.saturation != 0 {
        let y = 0.299 * r + 0.587 * g + 0.114 * b;
        let mx = r.max(g).max(b);
        let mn = r.min(g).min(b);
        let sat_est = mx - mn;
        let delta = fp.saturation as f32 * 0.065;
        // Slightly taper positive boost on already-saturated pixels to avoid clipping
        let eff = if delta > 0.0 { 1.0 + delta * (1.0 - 0.45 * sat_est) } else { 1.0 + delta };
        let eff = eff.max(0.0);
        r = (y + (r - y) * eff).clamp(0.0, 1.0);
        g = (y + (g - y) * eff).clamp(0.0, 1.0);
        b = (y + (b - y) * eff).clamp(0.0, 1.0);
    }

    // 2. COLOR3D parametric Frontier paper look (for color negatives on Fuji / Kodak channels)
    if is_neg && matches!(fp.film_channel, FilmChannel::Fuji | FilmChannel::Kodak) && fp.monotone == MonotoneMode::Off {
        let y = 0.299 * r + 0.587 * g + 0.114 * b;
        let cr = r - y; // red-cyan axis
        let cb = b - y; // blue-yellow axis
        let chroma = (cr * cr + cb * cb).sqrt();

        // Deep toe neutrality (clean photographic blacks without green/magenta shadow mud)
        if y < 0.09 {
            let toe = (y / 0.09).clamp(0.0, 1.0);
            let keep = 0.55 + 0.45 * toe * toe;
            r = y + (r - y) * keep;
            g = y + (g - y) * keep;
            b = y + (b - y) * keep;
        } else if chroma > 0.015 {
            let angle = cb.atan2(cr); // radians: red ~ 0, skin/orange ~ -0.55..-0.15, green ~ -2.3..-1.3, blue ~ +1.6..+2.4
            let mid_bell = (y * (1.0 - y) * 4.0).clamp(0.0, 1.0);

            match fp.film_channel {
                FilmChannel::Fuji => {
                    // Warm-peachy translucent skin rolloff (clears cool/greenish cast on skin)
                    if fp.skin_weight {
                        let d_skin = (angle - (-0.42)).abs();
                        if d_skin < 0.65 && y > 0.20 && y < 0.92 {
                            let w = (1.0 - d_skin / 0.65).powi(2) * mid_bell * (chroma * 3.5).min(1.0);
                            r += 0.018 * w;
                            g -= 0.008 * w;
                            b -= 0.006 * w;
                        }
                    }
                    // Iconic Frontier emerald-cyan foliage depth (tames harsh yellow-green)
                    let d_green = (angle - (-1.95)).abs();
                    if d_green < 0.70 {
                        let w = (1.0 - d_green / 0.70).powi(2) * mid_bell * (chroma * 3.0).min(1.0);
                        r -= 0.014 * w;
                        g += 0.004 * w;
                        b += 0.012 * w;
                    }
                    // Airy highlight warmth
                    if y > 0.72 {
                        let hw = ((y - 0.72) / 0.28).powi(2) * (1.0 - y).min(0.25) * 4.0;
                        r += 0.007 * hw;
                        b -= 0.006 * hw;
                    }
                }
                FilmChannel::Kodak => {
                    // Golden highlights & warm amber skin/midtones
                    let hw = (y * y * (1.0 - y) * 3.5).clamp(0.0, 1.0);
                    r += 0.016 * hw;
                    g += 0.004 * hw;
                    b -= 0.014 * hw;
                    let d_skin = (angle - (-0.38)).abs();
                    if fp.skin_weight && d_skin < 0.65 {
                        let w = (1.0 - d_skin / 0.65).powi(2) * mid_bell * (chroma * 3.0).min(1.0);
                        r += 0.015 * w;
                        b -= 0.012 * w;
                    }
                }
                _ => {}
            }
            r = r.clamp(0.0, 1.0);
            g = g.clamp(0.0, 1.0);
            b = b.clamp(0.0, 1.0);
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
    for y in 0..h {
        let fy = y as f32 * fy_scale;
        let y0 = (fy as usize).min(sh - 1);
        let y1 = (y0 + 1).min(sh - 1);
        let wy = fy - y0 as f32;
        let row0 = y0 * sw;
        let row1 = y1 * sw;
        let out_row = y * w;
        for x in 0..w {
            let fx = x as f32 * fx_scale;
            let x0 = (fx as usize).min(sw - 1);
            let x1 = (x0 + 1).min(sw - 1);
            let wx = fx - x0 as f32;
            let m0 = blur[row0 + x0] * (1.0 - wx) + blur[row0 + x1] * wx;
            let m1 = blur[row1 + x0] * (1.0 - wx) + blur[row1 + x1] * wx;
            let local_y = m0 * (1.0 - wy) + m1 * wy;

            let i = (out_row + x) * 3;
            let r = px[i] as f32 * inv65535;
            let g = px[i + 1] as f32 * inv65535;
            let b = px[i + 2] as f32 * inv65535;
            let lum = 0.299 * r + 0.587 * g + 0.114 * b;
            if lum <= 1e-5 { continue; }

            // Shadow lift acts where local background is dark (< 0.50); highlight recovery where bright (> 0.55)
            let sh_w = ((0.50 - local_y) / 0.50).clamp(0.0, 1.0);
            let hi_w = ((local_y - 0.55) / 0.45).clamp(0.0, 1.0);
            let exp_bias = shadow_lift * sh_w * sh_w * (1.0 - lum) * 0.70
                - hi_compress * hi_w * hi_w * lum * 0.42;
            if exp_bias.abs() < 1e-4 { continue; }

            let new_lum = (lum + exp_bias).clamp(0.0, 1.0);
            let ratio = new_lum / lum;
            // Preserve natural saturation when lifting shadows or pulling down bright highlights
            let chroma_damp = if ratio > 1.0 { 1.0 / (1.0 + 0.25 * (ratio - 1.0)) } else { 1.0 };
            let r2 = (new_lum + (r * ratio - new_lum) * chroma_damp).clamp(0.0, 1.0);
            let g2 = (new_lum + (g * ratio - new_lum) * chroma_damp).clamp(0.0, 1.0);
            let b2 = (new_lum + (b * ratio - new_lum) * chroma_damp).clamp(0.0, 1.0);
            px[i] = (r2 * 65535.0).round() as u16;
            px[i + 1] = (g2 * 65535.0).round() as u16;
            px[i + 2] = (b2 * 65535.0).round() as u16;
        }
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

    // Resolution-scaled kernel stride so 241px prescan, 1751px Mode 0/1, and 3502px Mode 2 match!
    let stride: usize = if w.max(h) >= 3000 { 2 } else { 1 };
    let taps: usize = if w.max(h) < 500 { 3 } else { 5 };
    let rad = (taps / 2) * stride;
    let ring_len = 2 * rad + 1;

    // Rolling horizontal-blurred luminance ring buffer (uses only ring_len * w * 4 bytes!)
    let mut ring = vec![vec![0.0f32; w]; ring_len];
    let mut raw_y = vec![0.0f32; w];

    let fill_hblur = |row_y: usize, px_slice: &[u16], raw: &mut [f32], dst: &mut [f32]| {
        let base = row_y * w * 3;
        for x in 0..w {
            let i = base + x * 3;
            raw[x] = (0.299 * px_slice[i] as f32 + 0.587 * px_slice[i + 1] as f32 + 0.114 * px_slice[i + 2] as f32) * inv65535;
        }
        if taps == 3 {
            for x in 0..w {
                let xm = x.saturating_sub(stride);
                let xp = (x + stride).min(w - 1);
                dst[x] = 0.25 * raw[xm] + 0.50 * raw[x] + 0.25 * raw[xp];
            }
        } else {
            let s2 = stride * 2;
            for x in 0..w {
                let xm2 = x.saturating_sub(s2);
                let xm1 = x.saturating_sub(stride);
                let xp1 = (x + stride).min(w - 1);
                let xp2 = (x + s2).min(w - 1);
                dst[x] = (raw[xm2] + 4.0 * raw[xm1] + 6.0 * raw[x] + 4.0 * raw[xp1] + raw[xp2]) * (1.0 / 16.0);
            }
        }
    };

    // Prime ring buffer for y = 0
    for k in 0..ring_len {
        let ry = (k as isize - rad as isize).clamp(0, (h - 1) as isize) as usize;
        fill_hblur(ry, px, &mut raw_y, &mut ring[k]);
    }

    for y in 0..h {
        let center_slot = (y + rad) % ring_len;
        let lp_row = |offset: isize| -> &[f32] {
            let slot = ((center_slot as isize + offset).rem_euclid(ring_len as isize)) as usize;
            &ring[slot]
        };

        // Compute sharpened pixels for row y using the cached ring buffer
        let base = y * w * 3;
        for x in 0..w {
            let i = base + x * 3;
            let r = px[i] as f32 * inv65535;
            let g = px[i + 1] as f32 * inv65535;
            let b = px[i + 2] as f32 * inv65535;
            let lum = 0.299 * r + 0.587 * g + 0.114 * b;
            let lp = if taps == 3 {
                0.25 * lp_row(-(stride as isize))[x] + 0.50 * lp_row(0)[x] + 0.25 * lp_row(stride as isize)[x]
            } else {
                let s1 = stride as isize;
                let s2 = s1 * 2;
                (lp_row(-s2)[x] + 4.0 * lp_row(-s1)[x] + 6.0 * lp_row(0)[x] + 4.0 * lp_row(s1)[x] + lp_row(s2)[x]) * (1.0 / 16.0)
            };
            let d = lum - lp;
            let ad = d.abs();
            if ad <= thresh { continue; }
            let cored = d.signum() * (ad - thresh);
            let boost = (amount * cored).clamp(-max_delta, max_delta);
            px[i] = ((r + boost).clamp(0.0, 1.0) * 65535.0).round() as u16;
            px[i + 1] = ((g + boost).clamp(0.0, 1.0) * 65535.0).round() as u16;
            px[i + 2] = ((b + boost).clamp(0.0, 1.0) * 65535.0).round() as u16;
        }

        // Advance ring buffer: overwrite the oldest row with y + rad + 1 (read before modification!)
        if y + 1 < h {
            let next_src = (y + rad + 1).min(h - 1);
            let evict_slot = (y + ring_len) % ring_len;
            fill_hblur(next_src, px, &mut raw_y, &mut ring[evict_slot]);
        }
    }
}

/// Stage 26 (`ROTATE`): exact lossless rotation of interleaved RGB16 image.
pub fn rotate_rgb16(px: Vec<u16>, w: usize, h: usize, ori: Orientation) -> (usize, usize, Vec<u16>) {
    match ori {
        Orientation::Rot0 => (w, h, px),
        Orientation::Rot180 => {
            let n = w * h;
            let mut out = vec![0u16; n * 3];
            for i in 0..n {
                let di = (n - 1 - i) * 3;
                let si = i * 3;
                out[di] = px[si];
                out[di + 1] = px[si + 1];
                out[di + 2] = px[si + 2];
            }
            (w, h, out)
        }
        Orientation::Rot90Cw => {
            let (ow, oh) = (h, w);
            let mut out = vec![0u16; ow * oh * 3];
            for y in 0..h {
                let row = y * w;
                let ox = h - 1 - y;
                for x in 0..w {
                    let si = (row + x) * 3;
                    let di = (x * ow + ox) * 3;
                    out[di] = px[si];
                    out[di + 1] = px[si + 1];
                    out[di + 2] = px[si + 2];
                }
            }
            (ow, oh, out)
        }
        Orientation::Rot270Cw => {
            let (ow, oh) = (h, w);
            let mut out = vec![0u16; ow * oh * 3];
            for y in 0..h {
                let row = y * w;
                let ox = y;
                for x in 0..w {
                    let si = (row + x) * 3;
                    let di = ((w - 1 - x) * ow + ox) * 3;
                    out[di] = px[si];
                    out[di + 1] = px[si + 1];
                    out[di + 2] = px[si + 2];
                }
            }
            (ow, oh, out)
        }
    }
}

impl Renderer for SimplePositive {
    fn name(&self) -> String {
        let fp = &self.frontier;
        format!(
            "frontier-v2(scene={},tone={},hi={},sh={},ht={},sharp={},sat={},ch={},mono={},rot={},adjust={:?})",
            fp.scene.as_str(),
            fp.tone.as_str(),
            fp.highlight,
            fp.shadow,
            fp.hypertone.as_str(),
            fp.sharpness,
            fp.saturation,
            fp.film_channel.as_str(),
            fp.monotone.as_str(),
            fp.orientation.degrees(),
            self.adjust
        )
    }

    fn render_with_dims(&self, f: &Frame10) -> (usize, usize, Vec<u16>) {
        let n = f.w * f.h;
        if n == 0 { return (0, 0, vec![]); }
        let fp = self.frontier.clamped();
        let is_neg = !self.invert;

        // Pass 1: Subsampled interior Setup analysis (~300x450 grid — identical statistics on prescan & Mode 2!)
        let (bx, by) = if f.w >= 100 && f.h >= 100 { (f.w / 50, f.h / 50) } else { (0, 0) };
        let step = ((f.w.max(f.h) / 360).max(1)).min(8);

        let mut hists_full = [[0.0f64; 2048]; 3];
        let mut hists_subj = [[0.0f64; 2048]; 3];
        let mut tot_full = 0.0f64;
        let mut tot_subj = 0.0f64;

        let cx_f = f.w as f64 * 0.5;
        let cy_f = f.h as f64 * 0.5;
        let inv_rx = 1.0 / (f.w as f64 * 0.24).max(1.0);
        let inv_ry = 1.0 / (f.h as f64 * 0.24).max(1.0);

        for y in (by..f.h - by).step_by(step) {
            let dy = (y as f64 - cy_f) * inv_ry;
            let row = y * f.w;
            for x in (bx..f.w - bx).step_by(step) {
                let idx = (row + x) * 3;
                let r0 = (f.rgb[idx] & 0x3ff) as f32;
                let g0 = (f.rgb[idx + 1] & 0x3ff) as f32;
                let b0 = (f.rgb[idx + 2] & 0x3ff) as f32;
                let dp = input_dippa(r0, g0, b0, self.nega_profile, self.color_boost);

                let dx = (x as f64 - cx_f) * inv_rx;
                let r2 = dx * dx + dy * dy;
                // Smooth Gaussian center-subject metering weight (peaks at 1.0 in central subject zone)
                let w_subj = (-0.55 * r2).exp();

                for c in 0..3 {
                    let bin = dp[c].round().clamp(0.0, 2047.0) as usize;
                    hists_full[c][bin] += 1.0;
                    hists_subj[c][bin] += w_subj;
                }
                tot_full += 1.0;
                tot_subj += w_subj;
            }
        }

        // Scene-aware percentile selection & metering blend (`Normal / Cloudy / Backlight / Strobe`).
        // Black point (`lo`) stays anchored to the full frame so dark subjects are never crushed to black,
        // while `hi` and midtone exposure follow the subject-weighted distribution.
        let (lo_pct, hi_pct, lo_subj_blend, hi_subj_blend) = match fp.scene {
            SceneMode::Normal => (self.lo_pct, self.hi_pct, 0.10f32, 0.20f32),
            SceneMode::Cloudy => ((self.lo_pct + 0.35).min(1.5), (self.hi_pct - 0.35).max(98.5), 0.15, 0.25),
            SceneMode::Backlight => (self.lo_pct, (self.hi_pct - 0.20).max(98.5), 0.0, 0.45),
            SceneMode::Strobe => (self.lo_pct, 99.88, 0.05, 0.15),
        };

        let mut lo = [0.0f32; 3];
        let mut hi = [1.0f32; 3];
        let mut med = [0.5f32; 3];
        for c in 0..3 {
            let lo_f = percentile_hist_f64(&hists_full[c], tot_full, lo_pct);
            let hi_f = percentile_hist_f64(&hists_full[c], tot_full, hi_pct);
            let lo_s = percentile_hist_f64(&hists_subj[c], tot_subj, lo_pct);
            let hi_s = percentile_hist_f64(&hists_subj[c], tot_subj, hi_pct);
            lo[c] = lo_f * (1.0 - lo_subj_blend) + lo_s * lo_subj_blend;
            hi[c] = (hi_f * (1.0 - hi_subj_blend) + hi_s * hi_subj_blend).max(lo[c] + 1.0);
            let m_s = percentile_hist_f64(&hists_subj[c], tot_subj, 50.0);
            med[c] = ((m_s - lo[c]) / (hi[c] - lo[c])).clamp(0.05, 0.95);
        }

        // Stage 8 (`UNDER_OVER`): protect thin/underexposed frames from turning milky & dense frames from clipping
        let avg_span = ((hi[0] - lo[0]) + (hi[1] - lo[1]) + (hi[2] - lo[2])) / 3.0;
        let avg_med = (med[0] + med[1] + med[2]) / 3.0;
        let ou_w = fp.over_under.weight();
        let mut ou_shadow_anchor = 0.0f32;
        let mut ou_hi_protect = 0.0f32;
        if is_neg && ou_w > 0.0 && f.w >= 64 && f.h >= 64 {
            // Very thin / underexposed negative (< 170 DippA codes ~ < 0.66 D span): anchor toe cleanly
            if avg_span < 170.0 && avg_span > 15.0 {
                let thin = ((170.0 - avg_span) / 110.0).clamp(0.0, 1.0) * ou_w;
                ou_shadow_anchor = 0.22 * thin;
            }
            // Overexposed / dense negative (high median): soften upper highlight rolloff
            if avg_med > 0.62 {
                let dense = ((avg_med - 0.62) / 0.22).clamp(0.0, 1.0) * ou_w;
                ou_hi_protect = 0.25 * dense;
            }
        }

        // Stage 7 (`GRAY_BALANCE`) + Scene/Skin subject-weighted statistics (2nd subsampled pass)
        let wb_str = if is_neg {
            if fp.awb_high { self.wb_strength.max(0.92) } else { self.wb_strength }
        } else {
            0.0
        };
        let mut mid_gamma = [1.0f32; 3];
        let mut dark_frac = 0.0f64;
        let mut bright_frac = 0.0f64;
        let mut subj_lum_sum = 0.0f64;
        let mut subj_lum_w = 0.0f64;
        let mut skin_lum_sum = 0.0f64;
        let mut skin_lum_w = 0.0f64;
        let mut total_s2 = 0.0f64;

        let mut w_mid = [0.0f64; 3];
        let mut wt_mid = 0.0f64;
        let mut w_lo = [0.0f64; 3];
        let mut wt_lo = 0.0f64;

        for y in (by..f.h - by).step_by(step) {
            let dy = (y as f64 - cy_f) * inv_ry;
            let row = y * f.w;
            for x in (bx..f.w - bx).step_by(step) {
                let idx = (row + x) * 3;
                let r0 = (f.rgb[idx] & 0x3ff) as f32;
                let g0 = (f.rgb[idx + 1] & 0x3ff) as f32;
                let b0 = (f.rgb[idx + 2] & 0x3ff) as f32;
                let dp = input_dippa(r0, g0, b0, self.nega_profile, self.color_boost);

                let tr = ((dp[0] - lo[0]) / (hi[0] - lo[0])).clamp(0.0, 1.0) as f64;
                let tg = ((dp[1] - lo[1]) / (hi[1] - lo[1])).clamp(0.0, 1.0) as f64;
                let tb = ((dp[2] - lo[2]) / (hi[2] - lo[2])).clamp(0.0, 1.0) as f64;
                let tm = (tr + tg + tb) * (1.0 / 3.0);

                total_s2 += 1.0;
                if tm < 0.22 { dark_frac += 1.0; }
                if tm > 0.78 { bright_frac += 1.0; }

                let dx = (x as f64 - cx_f) * inv_rx;
                let w_center = (-0.80 * (dx * dx + dy * dy)).exp();
                subj_lum_sum += tm * w_center;
                subj_lum_w += w_center;

                // Skin-tone detector in normalized negative density space (R > G > B, moderate chroma)
                if fp.skin_weight && is_neg && tm > 0.25 && tm < 0.85 && tr > tg + 0.015 && tg > tb + 0.01 && (tr - tb) < 0.35 {
                    let ws = w_center;
                    skin_lum_sum += tm * ws;
                    skin_lum_w += ws;
                }

                if wb_str > 0.0 {
                    let chroma = tr.max(tg).max(tb) - tr.min(tg).min(tb);
                    let w = 1.0 / (1.0 + 18.0 * chroma * chroma);
                    if (0.12..=0.86).contains(&tm) {
                        w_mid[0] += w * tr;
                        w_mid[1] += w * tg;
                        w_mid[2] += w * tb;
                        wt_mid += w;
                    }
                    // Lower-shadow neutrality check to suppress green/magenta shadow crossover
                    if (0.04..=0.28).contains(&tm) {
                        w_lo[0] += w * tr;
                        w_lo[1] += w * tg;
                        w_lo[2] += w * tb;
                        wt_lo += w;
                    }
                }
            }
        }

        if wb_str > 0.0 && wt_mid > 0.0 {
            let m = [w_mid[0] / wt_mid, w_mid[1] / wt_mid, w_mid[2] / wt_mid];
            let m_avg = (m[0] + m[1] + m[2]) / 3.0;
            for c in 0..3 {
                let target = m[c] + (m_avg - m[c]) * wb_str as f64;
                if m[c] > 0.05 && m[c] < 0.95 && target > 0.05 && target < 0.95 {
                    mid_gamma[c] = (target.ln() / m[c].ln()).clamp(0.75, 1.33) as f32;
                }
            }
            // Gentle shadow-crossover anchor trim on `lo[c]` (only ~35% of residual shadow cast)
            if wt_lo > 20.0 {
                let ml = [w_lo[0] / wt_lo, w_lo[1] / wt_lo, w_lo[2] / wt_lo];
                let ml_avg = (ml[0] + ml[1] + ml[2]) / 3.0;
                for c in 0..3 {
                    let shift = ((ml[c] - ml_avg) * 0.35 * wb_str as f64).clamp(-0.04, 0.04) as f32;
                    lo[c] += shift * (hi[c] - lo[c]);
                }
            }
        }

        // Scene light-weighting exposure & warmth bias (`DENSITY` + `SceneCurve`)
        let mut scene_gamma = 1.0f32;
        let mut scene_ch_bias = [0.0f32; 3]; // density-normalized per-channel warmth
        let mut scene_sh_ctrl = 0.0f32;
        let mut scene_mid_ctrl = 0.0f32;
        let mut scene_hi_ctrl = 0.0f32;
        let mut scene_shoulder_add = 0.0f32;

        if is_neg {
            let subj_key = if subj_lum_w > 0.0 { (subj_lum_sum / subj_lum_w) as f32 } else { avg_med };
            let skin_key = if skin_lum_w > 10.0 { Some((skin_lum_sum / skin_lum_w) as f32) } else { None };
            match fp.scene {
                SceneMode::Normal => {
                    // Subtle skin-tone key stabilization if skin dominates the central frame
                    if let Some(sk) = skin_key {
                        if skin_lum_w > subj_lum_w * 0.12 && sk < 0.48 {
                            scene_gamma = (1.0 - (0.48 - sk) * 0.35).clamp(0.88, 1.0);
                        }
                    }
                }
                SceneMode::Cloudy => {
                    scene_ch_bias = [0.014, 0.002, -0.015]; // gentle sunny warmth
                    scene_mid_ctrl = 0.14;
                    scene_sh_ctrl = 0.08;
                }
                SceneMode::Backlight => {
                    // Lift dark central/skin subject strongly (~+0.5..+0.9 stop) while rolling off bright sky
                    let target_key = skin_key.unwrap_or(subj_key);
                    let lift = (0.62 - target_key).clamp(0.16, 0.36);
                    scene_gamma = (1.0 - lift * 0.90).clamp(0.68, 0.86);
                    scene_sh_ctrl = -0.32;
                    scene_hi_ctrl = -0.25;
                    scene_shoulder_add = 0.16;
                }
                SceneMode::Strobe => {
                    // Tame hot flash highlights on foreground while opening dark background
                    scene_hi_ctrl = -0.28;
                    scene_sh_ctrl = -0.18;
                    scene_shoulder_add = 0.18;
                    scene_ch_bias = [0.008, 0.0, -0.008]; // counteract slightly cool xenon flash
                }
            }
        }

        // Stage 12-14 + 21 (`CFdiaProfile::Cascade` — Fused 4096-entry LUT per channel)
        let (t_sh, t_mid, t_hi) = fp.tone.deltas();
        let sh_ctrl = t_sh + (fp.shadow as f32 * 0.045) + scene_sh_ctrl + ou_shadow_anchor;
        let mid_ctrl = t_mid + scene_mid_ctrl;
        let hi_ctrl = t_hi + (fp.highlight as f32 * 0.045) + scene_hi_ctrl - ou_hi_protect;
        let eff_shoulder = (self.shoulder_k + scene_shoulder_add + (-hi_ctrl).max(0.0) * 0.15).max(0.0);

        const LUT_N: usize = 4096;
        let denom = if self.density_span > 0.0 { 10.0_f32.powf(self.density_span) - 1.0 } else { 1.0 };
        let mut luts = [[0.0f32; LUT_N]; 3];
        for c in 0..3 {
            let mg = mid_gamma[c] * scene_gamma;
            for k in 0..LUT_N {
                let mut t = k as f32 / (LUT_N - 1) as f32;
                if self.invert { t = 1.0 - t; }
                t = (t + scene_ch_bias[c]).clamp(0.0, 1.0);
                if t > 0.0 && t < 1.0 && (mg - 1.0).abs() > 1e-4 {
                    t = t.powf(mg);
                }
                let mut y = if self.density_span > 0.0 {
                    let l_raw = (10.0_f32.powf(self.density_span * t) - 1.0) / denom;
                    let l_paper = if eff_shoulder > 0.0 {
                        l_raw * (1.0 + eff_shoulder) / (l_raw + eff_shoulder)
                    } else {
                        l_raw
                    };
                    srgb_oetf(l_paper)
                } else {
                    t.powf(1.0 / self.gamma)
                };
                y = shape_tone_curve(y, sh_ctrl, mid_ctrl, hi_ctrl);
                luts[c][k] = y.clamp(0.0, 1.0);
            }
        }

        // Precompute operator C/M/Y/D density offsets (`DCMY`)
        let adj_off = self.adjust.scanner_offset_rgb();
        let mut off = [0.0f32; 3];
        let mut inv_span = [0.0f32; 3];
        for c in 0..3 {
            let gain = if self.nega_profile { SP500_NEGA_GAIN[c] } else { 1.0 };
            off[c] = adj_off[c] * gain * if self.invert { -1.0 } else { 1.0 };
            inv_span[c] = 1.0 / (hi[c] - lo[c]).max(1e-4);
        }

        // Pass 2: Single streaming pixel pass (`Input` -> fused `Setup+Tone` LUT -> `CHROMA` -> `COLOR3D` -> `MONOTONE`)
        let mut out = vec![0u16; n * 3];
        let lut_scale = (LUT_N - 1) as f32;
        for i in 0..n {
            let base = i * 3;
            let r0 = (f.rgb[base] & 0x3ff) as f32;
            let g0 = (f.rgb[base + 1] & 0x3ff) as f32;
            let b0 = (f.rgb[base + 2] & 0x3ff) as f32;
            let dp = input_dippa(r0, g0, b0, self.nega_profile, self.color_boost);

            let tr = ((dp[0] + off[0] - lo[0]) * inv_span[0]).clamp(0.0, 1.0);
            let tg = ((dp[1] + off[1] - lo[1]) * inv_span[1]).clamp(0.0, 1.0);
            let tb = ((dp[2] + off[2] - lo[2]) * inv_span[2]).clamp(0.0, 1.0);

            let yr = luts[0][(tr * lut_scale).round() as usize];
            let yg = luts[1][(tg * lut_scale).round() as usize];
            let yb = luts[2][(tb * lut_scale).round() as usize];

            let rgb = apply_frontier_color(yr, yg, yb, &fp, is_neg);
            out[base] = (rgb[0] * 65535.0).round() as u16;
            out[base + 1] = (rgb[1] * 65535.0).round() as u16;
            out[base + 2] = (rgb[2] * 65535.0).round() as u16;
        }

        // Stage 17 (`HYPER_TONE`): local luminance shadow lift & highlight recovery
        let df = if total_s2 > 0.0 { (dark_frac / total_s2) as f32 } else { 0.0 };
        let bf = if total_s2 > 0.0 { (bright_frac / total_s2) as f32 } else { 0.0 };
        let (ht_sh, ht_hi) = match fp.hypertone {
            HypertoneLevel::Off => (0.0f32, 0.0f32),
            HypertoneLevel::Low => (0.16, 0.14),
            HypertoneLevel::Normal => (0.28, 0.24),
            HypertoneLevel::High => (0.42, 0.36),
            HypertoneLevel::Auto => {
                // Engage smoothly when both shadows and highlights are heavily populated, or in Backlight/Strobe
                let bimodal = (df.min(bf) * 4.0).clamp(0.0, 1.0);
                let base_sh = 0.24 * bimodal;
                let base_hi = 0.20 * bimodal;
                match fp.scene {
                    SceneMode::Backlight => (base_sh.max(0.28), base_hi.max(0.22)),
                    SceneMode::Strobe => (base_sh.max(0.24), base_hi.max(0.30)),
                    _ => (base_sh, base_hi),
                }
            }
        };
        if ht_sh > 0.01 || ht_hi > 0.01 {
            apply_hypertone(&mut out, f.w, f.h, ht_sh, ht_hi);
        }

        // Stage 18 (`YMIX_HYPER_SHARP`): luminance-only grain-protected sharpening
        apply_hyper_sharp(&mut out, f.w, f.h, fp.sharpness, fp.grain_suppress);

        // Stage 26 (`ROTATE`): exact 0/90/180/270 orientation
        rotate_rgb16(out, f.w, f.h, fp.orientation)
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
        // Deep shadows (150) + backlit darker center subject (280) + bright surround sky (720)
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
                    720u16 // bright sky surround
                };
                rgb[i] = v; rgb[i + 1] = v + 80; rgb[i + 2] = v + 160;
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
        let base = SimplePositive::for_negative().with_frontier(base_fp).render(&f);

        let mut sh_lift = base_fp;
        sh_lift.shadow = -8;
        let lifted = SimplePositive::for_negative().with_frontier(sh_lift).render(&f);

        let dark_i = (16 * 64 + 10) * 3;
        let bright_i = (16 * 64 + 54) * 3;
        assert!(lifted[dark_i + 1] > base[dark_i + 1] + 1500, "negative shadow must lift shadows");
        assert!((lifted[bright_i + 1] as i32 - base[bright_i + 1] as i32).abs() < 400, "shadow slider must leave highlights intact");
    }
}
