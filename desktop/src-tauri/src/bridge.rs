//! Bridge between the Tauri 2 frontend and `sp500-core`.
//!
//! Keeps 100% of protocol, safety policy, carrier power-on, unit ID upload,
//! forward prescan, and pipelined reverse fine-scan behavior identical to
//! `sp500-core` without modifying any backend source files.

use crate::imaging::{AdjustDto, AdjustMetricsDto, FrontierParamsDto};
use crate::win_driver::WindowsDriverStatusDto;
use serde::{Deserialize, Serialize};
use sp500_core::capture::{CaptureLog, Logged};
use sp500_core::controller::{Arming, ScannerController, StartupOptions};
use sp500_core::handshake::{Outcome, ProbeOptions, StepResult};
use sp500_core::idfile::{self, IdFile};
use sp500_core::nn::Stage;
use sp500_core::packed::Frame10;
use sp500_core::render::{Adjust, FrontierParams, RollBaseDensity};
use sp500_core::safety::Policy;
use sp500_core::scanflow::{
    self, Carrier, Event, FilmType, Format, FrameState, OutputDefinition, PrescanKind,
    QuickScanConfig, Readiness, Resolution, Scanner, Shared,
};
use sp500_core::session::EdbClient;
use sp500_core::status::{CarrierStatus, ErrorInfo};
use sp500_core::transport::Transport;
use sp500_core::{ec, mock, usb};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use tauri::{AppHandle, Emitter};

pub type Link = Box<dyn Transport + Send>;
pub type Dev = ScannerController<Link>;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BackendKind {
    Mock,
    Usb,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MockScenario {
    AppNormal,
    ResumedSession,
    LoaderStage,
    CarrierLinkError,
    ManualFrameAlign,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Phase {
    Idle,
    Prescanning,
    Adjusting,
    Finished,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RollStageDto {
    Idle,
    Preparing,
    WaitingForFilm,
    FilmIn,
    AligningFrame,
    Prescanning,
    Adjusting,
    Complete,
}

#[derive(Debug, Clone, Serialize)]
pub struct RollCompleteDto {
    pub roll: String,
    pub saved: usize,
    pub out_dir: String,
    pub file_count: usize,
    pub ejected: bool,
    pub contact_sheet_path: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StatusKind {
    Info,
    Ok,
    Warn,
    Error,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ScanFormatPresetDto {
    pub id: String,
    pub label: String,
    #[serde(default = "default_output_def")]
    pub output_def: String,
    #[serde(default)]
    pub scan_mode: String,
    #[serde(default)]
    pub target_short: usize,
    #[serde(default)]
    pub target_long: usize,
    #[serde(default = "default_mag_100")]
    pub mag_rate_pct: u16,
    #[serde(default)]
    pub auto_center: bool,
    #[serde(default = "default_true")]
    pub visible: bool,
    #[serde(default)]
    pub builtin: bool,
}

pub fn default_format_presets() -> Vec<ScanFormatPresetDto> {
    let mk = |id: &str, label: &str, def: &str, mode: &str, s: usize, l: usize, mag: u16, ac: bool, vis: bool| {
        ScanFormatPresetDto {
            id: id.into(),
            label: label.into(),
            output_def: def.into(),
            scan_mode: mode.into(),
            target_short: s,
            target_long: l,
            mag_rate_pct: mag,
            auto_center: ac,
            visible: vis,
            builtin: true,
        }
    };
    vec![
        // 6 default visible presets (matching Frontier Menu 0220 Simple Setting 1–6).
        // Regular 100% presets keep Frontier's fixed STD_SCAN_RANGE framing (auto_center: false);
        // widened Bobach 85% presets keep motor auto-centering enabled (auto_center: true).
        mk("16base", "16-Base", "16base", "Mode2", 2240, 3360, 100, false, true),
        mk("4base", "4-Base", "4base", "Mode1", 1232, 1840, 100, false, true),
        mk("10x15", "10×15\"", "10x15", "Mode2", 3000, 4500, 100, false, true),
        mk("12x18", "Max 12×18\"", "12x18", "Mode2", 3600, 5400, 100, false, true),
        mk("bobach_85", "Full Border / Bobach (85%)", "native", "Mode2", 0, 0, 85, true, true),
        mk("native", "Native 1:1", "native", "Mode2", 0, 0, 100, false, true),
        // Hidden-by-default official Menu 0220 / 0241 print sizes (300 dpi)
        mk("1base", "1-Base (600×400)", "1base", "Mode0", 400, 600, 100, false, false),
        mk("3r", "3R (89×127 mm)", "custom", "Mode1", 1050, 1500, 100, false, false),
        mk("4r", "4R (102×152 mm)", "custom", "Mode1", 1200, 1800, 100, false, false),
        mk("5r", "5R (127×178 mm)", "custom", "Mode2", 1500, 2100, 100, false, false),
        mk("6r", "6R (152×203 mm)", "custom", "Mode2", 1800, 2400, 100, false, false),
        mk("6rw", "6RW (152×216 mm)", "custom", "Mode2", 1800, 2550, 100, false, false),
        mk("8r", "8R (203×254 mm)", "custom", "Mode2", 2400, 3000, 100, false, false),
        mk("8rw", "8RW (203×305 mm)", "custom", "Mode2", 2400, 3600, 100, false, false),
        mk("a5", "A5 (148×210 mm)", "custom", "Mode2", 1748, 2480, 100, false, false),
        mk("a4", "A4 (210×297 mm)", "custom", "Mode2", 2480, 3508, 100, false, false),
        mk("bobach_16base", "Full Border 16-Base (85%)", "16base", "Mode2", 2240, 3360, 85, true, false),
    ]
}

pub fn format_presets_summary(
    presets: &[ScanFormatPresetDto],
    active_id: &str,
    mask: sp500_core::payload::ScanMask,
) -> String {
    let enabled: Vec<String> = presets
        .iter()
        .filter(|p| p.visible)
        .map(|p| {
            let dims = if p.target_long > 0 && p.target_short > 0 {
                format!("{}x{}", p.target_long, p.target_short)
            } else {
                "native".into()
            };
            format!(
                "{}({} {} {}% ctr={})",
                p.id,
                p.scan_mode,
                dims,
                if p.mag_rate_pct == 0 { 100 } else { p.mag_rate_pct },
                if p.auto_center { "on" } else { "off" }
            )
        })
        .collect();
    let active_desc = presets
        .iter()
        .find(|p| p.id == active_id)
        .map(|p| {
            let mag = if p.mag_rate_pct == 0 { 100 } else { p.mag_rate_pct };
            let roi = sp500_core::payload::finescan::ccd_rect_for_mag(mask, mag, 0, 0);
            format!(
                "{} '{}' {} {}% ctr={} roi={}x{}@({},{})",
                p.id, p.label, p.scan_mode, mag, p.auto_center, roi.2, roi.3, roi.0, roi.1
            )
        })
        .unwrap_or_else(|| format!("{active_id} (custom/unlisted)"));
    format!(
        "Format Management (0220/0241/0421) active=[{active_desc}] enabled({}): [{}]",
        enabled.len(),
        enabled.join(", ")
    )
}

fn default_mag_100() -> u16 { 100 }
fn default_af_mode() -> String { "each-film".into() }
fn default_active_format_id() -> String { "16base".into() }

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ConfigDto {
    pub backend: BackendKind,
    pub mock_scenario: MockScenario,
    pub mock_fine_ms: u64,
    pub start_app: bool,
    pub allow_hw: bool,
    #[serde(default = "default_true")]
    pub calibrate_on_connect: bool,
    #[serde(default)]
    pub debug_mode: bool,
    pub prescan_force: bool,
    pub carrier_init: bool,
    pub carrier: String,
    #[serde(default = "default_mask")]
    pub mask: String,
    pub film: String,
    pub resolution: String,
    #[serde(default = "default_output_def")]
    pub output_def: String,
    #[serde(default)]
    pub effective_resolution: String,
    pub format: String,
    pub prescan_kind: String,
    pub jpeg_quality: u8,
    pub also_raw: bool,
    pub roll: String,
    pub frames: u32,
    pub eject_at_end: bool,
    pub out_dir: String,
    #[serde(default = "default_afc_full")]
    pub afc_feed_full: u16,
    #[serde(default = "default_afc_half")]
    pub afc_feed_half: u16,
    #[serde(default)]
    pub fixed_feed_mode: bool,
    #[serde(default)]
    pub scan_ahead: bool,
    #[serde(default)]
    pub reverse_order: bool,
    /// Look & Tone every new frame starts with.
    #[serde(default)]
    pub look: FrontierParamsDto,
    pub payload_file: Option<String>,
    pub payload_count: usize,
    #[serde(default)]
    pub roll_id: u32,
    #[serde(default)]
    pub order_id_str: String,
    #[serde(default = "default_order_id_digits")]
    pub order_id_digits: u8,
    #[serde(default)]
    pub request_user: String,
    #[serde(default = "default_folder_template")]
    pub folder_template: String,
    #[serde(default)]
    pub camera: String,
    #[serde(default)]
    pub lens: String,
    #[serde(default)]
    pub film_stock: String,
    #[serde(default)]
    pub author: String,
    #[serde(default)]
    pub copyright: String,
    #[serde(default)]
    pub roll_folder: String,
    #[serde(default)]
    pub default_roll_folder: String,
    #[serde(default)]
    pub effective_out_dir: String,
    #[serde(default = "default_true")]
    pub use_roll_subfolder: bool,
    #[serde(default = "default_ir")]
    pub ir_scratch: String,
    #[serde(default = "default_true")]
    pub auto_lightexp: bool,
    #[serde(default)]
    pub manual_first_frame: bool,
    #[serde(default = "default_true")]
    pub contact_sheet_enabled: bool,
    #[serde(default = "default_cs_style")]
    pub contact_sheet_style: String,
    #[serde(default)]
    pub contact_sheet_title: String,
    #[serde(default = "default_cs_subtitle")]
    pub contact_sheet_subtitle: String,
    #[serde(default = "default_cs_accent")]
    pub contact_sheet_accent: String,
    #[serde(default)]
    pub contact_sheet_logo_path: String,
    #[serde(default)]
    pub contact_sheet_bg_path: String,
    #[serde(default)]
    pub contact_sheet_footer: String,
    #[serde(default = "default_af_mode")]
    pub af_mode: String,
    #[serde(default)]
    pub focus_offset_001mm: i32,
    #[serde(default = "default_active_format_id")]
    pub active_format_id: String,
    #[serde(default = "default_format_presets")]
    pub format_presets: Vec<ScanFormatPresetDto>,
    #[serde(default = "default_mag_100")]
    pub mag_rate_pct: u16,
    #[serde(default)]
    pub auto_center_frame: bool,
    #[serde(default)]
    pub mask_offset_x_001mm: i32,
    #[serde(default)]
    pub mask_offset_y_001mm: i32,
}

fn default_true() -> bool { true }
fn default_afc_full() -> u16 { 3810 }
fn default_afc_half() -> u16 { 1940 }
fn default_ir() -> String { "normal".into() }
fn default_mask() -> String { "135f".into() }
fn default_output_def() -> String { "16base".into() }
fn default_folder_template() -> String { scanflow::DEFAULT_FOLDER_TEMPLATE.into() }
fn default_cs_style() -> String { "fuji".into() }
fn default_cs_subtitle() -> String { "FRONTIER SP500 - INDEX PRINT".into() }
fn default_cs_accent() -> String { "#00915A".into() }

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct ScannerErrorDto {
    pub code: u16,
    pub code_hex: String,
    pub error_id: String,
    pub category: String,
    pub title: String,
    pub action: String,
    pub requires_carrier_reseat: bool,
}

impl From<ErrorInfo> for ScannerErrorDto {
    fn from(e: ErrorInfo) -> Self {
        Self {
            code: e.code,
            code_hex: format!("{:#06x}", e.code),
            error_id: e.error_id.to_string(),
            category: e.category.as_str().to_string(),
            title: e.title.to_string(),
            action: e.action.to_string(),
            requires_carrier_reseat: e.requires_carrier_reseat,
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct StepResultDto {
    pub id: String,
    pub title: String,
    pub confidence: String,
    pub outcome: String,
    pub detail: String,
}

impl From<&StepResult> for StepResultDto {
    fn from(r: &StepResult) -> Self {
        Self {
            id: r.id.to_string(),
            title: r.title.to_string(),
            confidence: r.confidence.to_string(),
            outcome: r.outcome.tag().to_string(),
            detail: r.detail.clone(),
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct CarrierDto {
    pub kind: u16,
    pub kind_name: String,
    pub ready: bool,
    pub comm_error: bool,
    pub not_initialised: bool,
    pub version_known: bool,
    pub version_text: String,
    pub describe: String,
    pub all_zero: bool,
}

impl From<CarrierStatus> for CarrierDto {
    fn from(c: CarrierStatus) -> Self {
        let version_text = match c.ver {
            Some((a, b)) if a != 0 || b != 0 => format!("{a:#06x} / {b:#06x}"),
            Some(_) => "Not read (0)".into(),
            None => "N/A".into(),
        };
        Self {
            kind: c.kind(),
            kind_name: c.kind_name().to_string(),
            ready: c.ready(),
            comm_error: c.comm_error(),
            not_initialised: c.not_initialised(),
            version_known: c.version_known(),
            version_text,
            describe: c.describe(),
            all_zero: c.all_zero(),
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct UnitIdDto {
    pub serial: u32,
    pub serial_hex: String,
    pub ship_date: String,
    pub set_date: String,
    pub start_date: String,
    pub opt_mag: f64,
    pub led_cur: [u16; 7],
    pub error_count: usize,
    pub gray_pix_counts: [usize; 3],
    pub has_nega_ffpf: bool,
    pub has_posi_ffpf: bool,
    pub scan_ope_time: [u32; 4],
    pub summary_lines: Vec<String>,
}

/// The saved ID file of the connected scanner, and what differs in the one it just reported.
#[derive(Debug, Clone, Serialize)]
pub struct UnitProfileDto {
    pub serial: u32,
    pub set_date: String,
    pub changes: Vec<String>,
}

impl From<&IdFile> for UnitIdDto {
    fn from(f: &IdFile) -> Self {
        let g0 = f.gray_pix.first().map(|v| v.len()).unwrap_or(0);
        let g1 = f.gray_pix.get(1).map(|v| v.len()).unwrap_or(0);
        let g2 = f.gray_pix.get(2).map(|v| v.len()).unwrap_or(0);
        Self {
            serial: f.serial,
            serial_hex: format!("{:#010x}", f.serial),
            ship_date: f.ship_date.show(),
            set_date: f.set_date.show(),
            start_date: f.start_date.show(),
            opt_mag: f.opt_mag as f64 / 1000.0,
            led_cur: f.led_cur,
            error_count: f.error_log.len(),
            gray_pix_counts: [g0, g1, g2],
            has_nega_ffpf: f.nega.is_some(),
            has_posi_ffpf: f.posi.is_some(),
            scan_ope_time: f.scan_ope_time,
            summary_lines: f.describe(),
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct FrameDto {
    /// Position on the film; the id for every command.
    pub frame: u32,
    /// The number to show. None while the first pass is still counting a roll that is numbered from the far end.
    pub number: Option<u32>,
    pub state: String,
    pub state_label: String,
    pub has_image: bool,
    pub has_fine_image: bool,
    pub width: usize,
    pub height: usize,
    pub fine_width: usize,
    pub fine_height: usize,
    pub has_ir: bool,
    pub adjust: AdjustDto,
    pub frontier: FrontierParamsDto,
    pub metrics: AdjustMetricsDto,
    /// Signed per-frame film-advance shift offset in `0.01 mm` units (`100` = `1.00 mm`).
    pub frame_shift: i32,
    pub outputs: Vec<String>,
    pub error: Option<String>,
}

/// The frame being moved and scanned again, for the positioning screen.
#[derive(Debug, Clone, Serialize)]
pub struct RescanDto {
    pub frame: u32,
    /// The scanner has not shown the current position yet.
    pub busy: bool,
    pub scanning: bool,
    /// It was skipped, so there is no old scan to go back to.
    pub first: bool,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct SavedFileDto {
    pub frame: u32,
    pub path: String,
    pub name: String,
    pub kind: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum CarrierRecoveryStage {
    None,
    FilmStuck,
    CarrierRemoved,
    Syncing,
    ReadyToConfirm,
}

pub(crate) fn compute_carrier_recovery_stage(g: &BridgeInner) -> CarrierRecoveryStage {
    if g.carrier_syncing {
        return CarrierRecoveryStage::Syncing;
    }
    if g.carrier_link_error {
        return CarrierRecoveryStage::CarrierRemoved;
    }
    if g.film_jam_locked {
        if !g.carrier_removed_seen {
            return CarrierRecoveryStage::FilmStuck;
        }
        if g.film_detected.is_some()
            || g.active_errors.iter().any(|e| e.requires_carrier_reseat)
        {
            return CarrierRecoveryStage::FilmStuck;
        }
        return CarrierRecoveryStage::ReadyToConfirm;
    }
    if g.active_errors.iter().any(|e| e.requires_carrier_reseat) {
        return CarrierRecoveryStage::FilmStuck;
    }
    if g.carrier_needs_reidentify {
        return CarrierRecoveryStage::ReadyToConfirm;
    }
    CarrierRecoveryStage::None
}

#[derive(Debug, Clone, Serialize)]
pub struct SnapshotDto {
    pub version: String,
    pub platform: String,
    pub usb_label: String,
    pub driver_status: Option<WindowsDriverStatusDto>,
    pub config: ConfigDto,
    pub connected: bool,
    pub initialized: bool,
    pub resumed_session: bool,
    pub calibrated_this_session: bool,
    pub calib_requested: bool,
    pub ready_for_prescan: bool,
    pub busy: bool,
    pub roll_settings_locked: bool,
    pub phase: Phase,
    pub roll_stage: RollStageDto,
    pub insert_prompt: Option<String>,
    pub align_prompt: Option<String>,
    pub align_auto_failed: bool,
    pub roll_base_estimated: bool,
    pub prescan_resolution: Option<String>,
    pub last_roll_summary: Option<RollCompleteDto>,
    pub status: String,
    pub status_kind: StatusKind,
    pub usb_speed: Option<String>,
    pub stage: String,
    pub handshake_steps: Vec<StepResultDto>,
    pub carrier: Option<CarrierDto>,
    pub carrier_link_error: bool,
    pub carrier_syncing: bool,
    pub carrier_needs_reidentify: bool,
    pub carrier_recovery_stage: CarrierRecoveryStage,
    pub carrier_locked_for_next_roll: bool,
    pub active_mask: String,
    pub active_errors: Vec<ScannerErrorDto>,
    pub film_detected: Option<String>,
    pub unit_id: Option<UnitIdDto>,
    pub unit_profile: Option<UnitProfileDto>,
    pub watch_lines: Vec<String>,
    pub discovered_frames: Option<usize>,
    pub prescanned_count: usize,
    pub confirmed_count: usize,
    pub done_count: usize,
    pub passed_count: usize,
    pub waiting_for: Option<u32>,
    pub scanning: Option<u32>,
    pub worker_frame: Option<u32>,
    pub af_active: bool,
    pub represcan_busy: bool,
    pub represcan_frame: Option<u32>,
    /// A scanned frame can still be moved and scanned again.
    pub can_rescan: bool,
    /// Every frame is scanned and the film is still in: it can go out while grading goes on.
    pub can_eject: bool,
    pub carrier_fault: Option<String>,
    pub rescan: Option<RescanDto>,
    pub frames: Vec<FrameDto>,
    pub saved_files: Vec<SavedFileDto>,
    pub log_path: Option<String>,
    pub log_total: usize,
}

pub struct FrameSlotData {
    pub frame: u32,
    pub img: Option<Frame10>,
    /// Display-resolution RGB8 render of the completed fine scan (`(w, h, rgb8)`).
    pub fine_img: Option<(usize, usize, Vec<u8>)>,
    /// Fine-scan data at display resolution, to grade on (`Event::SharpPreview`).
    pub sharp: Option<Arc<Frame10>>,
    /// The same picture for thumbnails.
    pub sharp_small: Option<Arc<Frame10>>,
    /// Full exported pixel dimensions of the fine scan (`(full_w, full_h)`).
    pub fine_full_dims: Option<(usize, usize)>,
    pub adjust: Adjust,
    pub frontier: FrontierParams,
    pub frame_shift: i32,
    /// Film-advance shift already baked into `img` (0 for normal prescan, `shift_001mm` after `RePrescan`).
    pub img_shift_001mm: i32,
    pub center_offset_ccd: (i32, i32),
    pub state: FrameState,
    pub outputs: Vec<String>,
    pub error: Option<String>,
}

/// A frame being moved and scanned again. Its slot shows the prescan meanwhile; this keeps what to go back to.
pub struct RescanState {
    pub show: RescanDto,
    sharp: Option<Arc<Frame10>>,
    sharp_small: Option<Arc<Frame10>>,
    img: Option<Frame10>,
    frame_shift: i32,
    img_shift_001mm: i32,
}

pub struct BridgeInner {
    pub backend: BackendKind,
    pub mock_scenario: MockScenario,
    pub mock_fine_ms: u64,
    pub allow_hw: bool,
    pub start_app: bool,
    pub calibrate_on_connect: bool,
    pub debug_mode: bool,
    pub cfg: QuickScanConfig,
    pub payload_file: Option<String>,
    pub busy: bool,
    pub connected: bool,
    pub initialized: bool,
    pub resumed_session: bool,
    pub calibrated_this_session: bool,
    pub calib_requested: bool,
    pub ready_for_prescan: bool,
    pub phase: Phase,
    pub roll_stage: RollStageDto,
    pub insert_prompt: Option<String>,
    pub align_prompt: Option<String>,
    pub align_auto_failed: bool,
    pub roll_base: Option<RollBaseDensity>,
    /// `cfg.reverse_order` when this roll started: changing the setting mid-roll must not renumber it.
    pub roll_reversed: bool,
    pub last_roll_summary: Option<RollCompleteDto>,
    pub status: String,
    pub status_kind: StatusKind,
    pub usb_speed: Option<String>,
    pub driver_status: Option<WindowsDriverStatusDto>,
    pub stage: Stage,
    pub handshake_steps: Vec<StepResultDto>,
    pub carrier: Option<CarrierDto>,
    pub carrier_link_error: bool,
    pub carrier_syncing: bool,
    pub carrier_needs_reidentify: bool,
    pub film_jam_locked: bool,
    pub carrier_removed_seen: bool,
    pub active_mask: sp500_core::payload::ScanMask,
    pub active_errors: Vec<ScannerErrorDto>,
    pub film_detected: Option<String>,
    pub unit_id: Option<UnitIdDto>,
    pub unit_profile: Option<UnitProfileDto>,
    pub watch_lines: Vec<String>,
    pub shared: Option<Shared>,
    pub discovered_frames: Option<usize>,
    pub waiting_for: Option<u32>,
    pub scanning: Option<u32>,
    pub af_active: bool,
    pub represcan_busy: bool,
    pub represcan_frame: Option<u32>,
    pub can_rescan: bool,
    pub can_eject: bool,
    /// The film got stuck during this roll; its scans can still be confirmed.
    pub carrier_fault: Option<String>,
    /// Eject Film was used during this roll.
    pub ejected_early: bool,
    pub rescan: Option<RescanState>,
    pub frames: Vec<FrameSlotData>,
    pub saved_files: Vec<SavedFileDto>,
    pub contact_sheet_enabled: bool,
    pub contact_sheet_style: String,
    pub contact_sheet_title: String,
    pub contact_sheet_subtitle: String,
    pub contact_sheet_accent: String,
    pub contact_sheet_logo_path: String,
    pub contact_sheet_bg_path: String,
    pub contact_sheet_footer: String,
    pub active_format_id: String,
    pub format_presets: Vec<ScanFormatPresetDto>,
}

impl FrameSlotData {
    /// Why this frame (shown as `tag`) cannot be moved on the film any more, if it cannot.
    pub fn position_lock(&self, tag: &str, scanning: Option<u32>) -> Option<String> {
        if !matches!(self.state, FrameState::Prescanned | FrameState::Adjusting) {
            return Some(format!("Frame {tag} is locked ({})", self.state.label()));
        }
        (self.sharp.is_some() || scanning == Some(self.frame))
            .then(|| format!("Frame {tag} is already scanned. Use Rescan to move it."))
    }
}

impl BridgeInner {
    /// Show `frame` as its prescan, to be moved. The scan it had comes back with [`Self::rescan_restore`].
    pub fn rescan_begin(&mut self, frame: u32) -> Result<(), String> {
        let tag = self.frame_tag(frame);
        if self.phase != Phase::Adjusting || self.rescan.is_some() {
            return Err("Finish the current rescan first.".into());
        }
        if !self.can_rescan {
            return Err("The film is out of the scanner, so this frame cannot be scanned again.".into());
        }
        let slot = self.frames.iter_mut().find(|s| s.frame == frame).ok_or("Frame not found")?;
        let first = slot.sharp.is_none();
        if !(if first { slot.state == FrameState::Skipped } else { matches!(slot.state, FrameState::Prescanned | FrameState::Adjusting) }) {
            return Err(format!("Frame {tag} cannot be scanned again now ({})", slot.state.label()));
        }
        slot.state = FrameState::Scanning;
        self.rescan = Some(RescanState {
            show: RescanDto { frame, busy: true, scanning: false, first, error: None },
            sharp: slot.sharp.take(),
            sharp_small: slot.sharp_small.take(),
            img: slot.img.clone(),
            frame_shift: slot.frame_shift,
            img_shift_001mm: slot.img_shift_001mm,
        });
        Ok(())
    }
    /// Back to the scan the frame had.
    pub fn rescan_restore(&mut self) {
        let Some(r) = self.rescan.take() else { return };
        if let Some(slot) = self.frames.iter_mut().find(|s| s.frame == r.show.frame) {
            slot.state = if r.show.first { FrameState::Skipped } else { FrameState::Adjusting };
            slot.sharp = r.sharp;
            slot.sharp_small = r.sharp_small;
            slot.img = r.img;
            slot.frame_shift = r.frame_shift;
            slot.img_shift_001mm = r.img_shift_001mm;
        }
    }

    /// The number to show for a film position, see [`FrameDto::number`].
    pub fn frame_number(&self, frame: u32) -> Option<u32> {
        match self.discovered_frames {
            _ if !self.roll_reversed => Some(frame),
            Some(total) => Some((total as u32 + 1).saturating_sub(frame)),
            None => None,
        }
    }
    pub fn frame_tag(&self, frame: u32) -> String {
        self.frame_number(frame).map_or("F--".into(), |n| format!("F{n:02}"))
    }

    /// Use the saved ID file of unit `serial`, else the one it just reported, for colour; note what changed.
    pub fn apply_unit_profile(&mut self, serial: u32, reported: Option<&IdFile>) {
        let saved = self.cfg.unit_dir.as_deref().and_then(|d| idfile::load_unit_file(d, serial).ok().flatten());
        self.cfg.nega_mtx = saved.as_ref().or(reported).and_then(IdFile::nega_matrix)
            .unwrap_or(sp500_core::render::SP500_NEGA_MTX);
        self.unit_profile = saved.map(|f| UnitProfileDto {
            serial,
            set_date: f.set_date.show(),
            changes: reported.map(|r| f.calibration_changes(r)).unwrap_or_default(),
        });
    }

    pub fn import_unit_file(&mut self, bytes: &[u8]) -> Result<(), String> {
        if self.busy {
            return Err("Wait until the scanner is idle, then import the profile.".into());
        }
        let f = IdFile::decode(bytes).map_err(|e| format!("Not a scanner ID file: {e}"))?;
        if let Some(u) = self.unit_id.as_ref().filter(|u| u.serial != f.serial) {
            return Err(format!("This profile is for scanner {}, but {} is connected.", f.serial, u.serial));
        }
        let dir = self.cfg.unit_dir.clone().ok_or("No folder for scanner profiles")?;
        idfile::save_unit_file(&dir, bytes)?;
        self.apply_unit_profile(f.serial, None);
        self.status = format!("Saved the profile of scanner {} (setup date {}). It is used from the next connection.", f.serial, f.set_date.show());
        self.status_kind = StatusKind::Ok;
        Ok(())
    }

    pub fn apply_active_format(&mut self) {
        let Some(p) = self
            .format_presets
            .iter()
            .find(|p| p.id == self.active_format_id)
            .cloned()
        else {
            return;
        };
        if p.output_def == "custom" && p.target_short > 0 && p.target_long > 0 {
            self.cfg.output_def = OutputDefinition::Native;
            self.cfg.custom_target = Some(match self.cfg.mask {
                sp500_core::payload::ScanMask::Full135 => sp500_core::render::OutputTarget::Exact {
                    short: p.target_short,
                    long: p.target_long,
                },
                sp500_core::payload::ScanMask::Half135 => {
                    sp500_core::render::OutputTarget::LongEdge(p.target_long)
                }
                sp500_core::payload::ScanMask::XPan135 => {
                    let xpan_long = ((p.target_short as f64 * 65.0 / 24.0).round() as usize).max(p.target_long);
                    sp500_core::render::OutputTarget::Exact {
                        short: p.target_short,
                        long: xpan_long,
                    }
                }
            });
        } else {
            self.cfg.output_def = parse_output_def(&p.output_def);
            self.cfg.custom_target = None;
        }
        if !p.scan_mode.trim().is_empty() {
            self.cfg.resolution = parse_resolution(&p.scan_mode);
        }
        self.cfg.mag_rate_pct = if p.mag_rate_pct == 0 {
            100
        } else {
            p.mag_rate_pct.clamp(50, 200)
        };
        self.cfg.auto_center_frame = p.auto_center;
    }

    pub fn contact_sheet_config(&self) -> sp500_core::contact_sheet::ContactSheetConfig {
        let non_empty = |s: &str| {
            let t = s.trim();
            if t.is_empty() { None } else { Some(PathBuf::from(t)) }
        };
        sp500_core::contact_sheet::ContactSheetConfig {
            enabled: self.contact_sheet_enabled,
            style: if self.contact_sheet_style.trim().is_empty() {
                "fuji".into()
            } else {
                self.contact_sheet_style.trim().to_string()
            },
            title: self.contact_sheet_title.clone(),
            subtitle: self.contact_sheet_subtitle.clone(),
            accent_hex: if self.contact_sheet_accent.trim().is_empty() {
                "#00915A".into()
            } else {
                self.contact_sheet_accent.trim().to_string()
            },
            logo_path: non_empty(&self.contact_sheet_logo_path),
            background_path: non_empty(&self.contact_sheet_bg_path),
            footer: self.contact_sheet_footer.clone(),
            jpeg_quality: self.cfg.jpeg_quality,
        }
    }
}

#[derive(Clone)]
pub struct AppState {
    pub dev: Arc<Mutex<Option<Dev>>>,
    pub log: CaptureLog,
    pub inner: Arc<Mutex<BridgeInner>>,
    /// 0.2.12: operator confirmation that the film is in (used while waiting for film).
    pub film_confirm: Arc<sp500_core::controller::FilmConfirm>,
    /// 0.3.3: interactive manual first-frame positioning channel (`0xb440` + live `RTSCAN`).
    pub frame_align: scanflow::FrameAlignShared,
    /// 0.3.9: ensures at most one lightweight read-only idle film-detection poller runs.
    pub idle_monitor_started: Arc<std::sync::atomic::AtomicBool>,
    /// True once clean app exit (`spawn_exit`) has begun so OS close/quit events proceed directly.
    pub exiting: Arc<std::sync::atomic::AtomicBool>,
}

/// Canonical OS identifier exposed to the frontend (`"macos"`, `"windows"`, `"linux"`, ...).
pub fn platform_id() -> &'static str {
    std::env::consts::OS
}

/// Short USB transport badge for segmented controls (`"WinUSB"` on Windows, `"USB"` on macOS/Linux).
pub fn usb_short_label() -> &'static str {
    #[cfg(target_os = "windows")]
    {
        "WinUSB"
    }
    #[cfg(not(target_os = "windows"))]
    {
        "USB"
    }
}

/// Descriptive USB backend label for menus and status text.
pub fn usb_backend_label() -> String {
    format!("SP500 via {}", usb::transport_label())
}

#[cfg(any(target_os = "windows", test))]
fn resolve_windows_log_dir(
    exe_dir: Option<&std::path::Path>,
    local_app_data: Option<&std::path::Path>,
    exe_dir_writable: bool,
) -> PathBuf {
    if exe_dir_writable {
        if let Some(d) = exe_dir {
            return d.join("sp500-logs");
        }
    }
    if let Some(local) = local_app_data {
        return local.join("SP500Native").join("logs");
    }
    exe_dir
        .map(|d| d.join("sp500-logs"))
        .unwrap_or_else(|| PathBuf::from("sp500-logs"))
}

#[cfg(target_os = "windows")]
fn is_dir_writable(dir: &std::path::Path) -> bool {
    let target = dir.join("sp500-logs");
    if std::fs::create_dir_all(&target).is_err() {
        return false;
    }
    let probe = target.join(format!(".write-probe-{}", std::process::id()));
    match std::fs::OpenOptions::new().create(true).write(true).open(&probe) {
        Ok(_) => {
            let _ = std::fs::remove_file(&probe);
            true
        }
        Err(_) => false,
    }
}

pub fn log_dir() -> PathBuf {
    #[cfg(target_os = "macos")]
    {
        if let Some(home) = std::env::var_os("HOME") {
            return PathBuf::from(home).join("Library").join("Logs").join("SP500Native");
        }
    }
    #[cfg(target_os = "windows")]
    {
        let exe_dir = std::env::current_exe()
            .ok()
            .and_then(|p| p.parent().map(|d| d.to_path_buf()));
        let local = std::env::var_os("LOCALAPPDATA").map(PathBuf::from);
        let writable = exe_dir.as_deref().map(is_dir_writable).unwrap_or(false);
        return resolve_windows_log_dir(exe_dir.as_deref(), local.as_deref(), writable);
    }
    #[cfg(not(target_os = "windows"))]
    {
        std::env::current_exe()
            .ok()
            .and_then(|p| p.parent().map(|d| d.join("sp500-logs")))
            .unwrap_or_else(|| PathBuf::from("sp500-logs"))
    }
}

/// Persistent operator preferences saved across restarts:
/// - Windows: `%LOCALAPPDATA%/SP500Native/settings.json`
/// - macOS: `~/Library/Application Support/SP500Native/settings.json`
/// - Linux: `$XDG_CONFIG_HOME/sp500-native/settings.json` (or `~/.config/sp500-native/settings.json`)
pub const CURRENT_SETTINGS_VERSION: u32 = 2;

fn default_order_id_digits() -> u8 {
    scanflow::DEFAULT_ORDER_ID_DIGITS
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PersistentSettings {
    #[serde(default)]
    pub settings_version: u32,
    #[serde(default)]
    pub out_dir: Option<String>,
    #[serde(default)]
    pub roll_prefix: Option<String>,
    #[serde(default)]
    pub output_def: Option<String>,
    #[serde(default)]
    pub resolution: Option<String>,
    #[serde(default)]
    pub order_id: Option<u32>,
    #[serde(default = "default_order_id_digits")]
    pub order_id_digits: u8,
    #[serde(default)]
    pub request_user: String,
    #[serde(default)]
    pub folder_template: Option<String>,
    #[serde(default)]
    pub author: String,
    #[serde(default)]
    pub copyright: String,
    #[serde(default = "default_true")]
    pub contact_sheet_enabled: bool,
    #[serde(default = "default_cs_style")]
    pub contact_sheet_style: String,
    #[serde(default)]
    pub contact_sheet_title: String,
    #[serde(default = "default_cs_subtitle")]
    pub contact_sheet_subtitle: String,
    #[serde(default = "default_cs_accent")]
    pub contact_sheet_accent: String,
    #[serde(default)]
    pub contact_sheet_logo_path: String,
    #[serde(default)]
    pub contact_sheet_bg_path: String,
    #[serde(default)]
    pub contact_sheet_footer: String,
    #[serde(default = "default_af_mode")]
    pub af_mode: String,
    #[serde(default)]
    pub focus_offset_001mm: i32,
    #[serde(default = "default_active_format_id")]
    pub active_format_id: String,
    #[serde(default)]
    pub format_presets: Vec<ScanFormatPresetDto>,
    #[serde(default)]
    pub mask_offset_x_001mm: i32,
    #[serde(default)]
    pub mask_offset_y_001mm: i32,
    #[serde(default = "default_afc_full")]
    pub afc_feed_full: u16,
    #[serde(default = "default_afc_half")]
    pub afc_feed_half: u16,
    #[serde(default)]
    pub fixed_feed_mode: bool,
    #[serde(default)]
    pub scan_ahead: bool,
    #[serde(default = "default_true")]
    pub eject_at_end: bool,
    #[serde(default = "default_true")]
    pub auto_lightexp: bool,
    #[serde(default)]
    pub also_raw: bool,
    #[serde(default)]
    pub manual_first_frame: bool,
    #[serde(default)]
    pub format: Option<String>,
    #[serde(default)]
    pub jpeg_quality: Option<u8>,
    #[serde(default)]
    pub ir_scratch: Option<String>,
    #[serde(default)]
    pub reverse_order: bool,
    /// Look & Tone every new frame starts with.
    #[serde(default)]
    pub look: FrontierParamsDto,
}

impl Default for PersistentSettings {
    fn default() -> Self {
        Self {
            settings_version: CURRENT_SETTINGS_VERSION,
            out_dir: None,
            roll_prefix: None,
            output_def: None,
            resolution: None,
            order_id: None,
            order_id_digits: default_order_id_digits(),
            request_user: String::new(),
            folder_template: None,
            author: String::new(),
            copyright: String::new(),
            contact_sheet_enabled: true,
            contact_sheet_style: default_cs_style(),
            contact_sheet_title: String::new(),
            contact_sheet_subtitle: default_cs_subtitle(),
            contact_sheet_accent: default_cs_accent(),
            contact_sheet_logo_path: String::new(),
            contact_sheet_bg_path: String::new(),
            contact_sheet_footer: String::new(),
            af_mode: default_af_mode(),
            focus_offset_001mm: 0,
            active_format_id: default_active_format_id(),
            format_presets: default_format_presets(),
            mask_offset_x_001mm: 0,
            mask_offset_y_001mm: 0,
            afc_feed_full: default_afc_full(),
            afc_feed_half: default_afc_half(),
            fixed_feed_mode: false,
            scan_ahead: false,
            eject_at_end: true,
            auto_lightexp: true,
            also_raw: false,
            manual_first_frame: false,
            format: None,
            jpeg_quality: None,
            ir_scratch: None,
            reverse_order: false,
            look: Default::default(),
        }
    }
}

pub fn settings_path() -> PathBuf {
    #[cfg(target_os = "macos")]
    {
        if let Some(home) = std::env::var_os("HOME") {
            return PathBuf::from(home)
                .join("Library")
                .join("Application Support")
                .join("SP500Native")
                .join("settings.json");
        }
    }
    if let Some(local) = std::env::var_os("LOCALAPPDATA") {
        return PathBuf::from(local).join("SP500Native").join("settings.json");
    }
    if let Some(xdg) = std::env::var_os("XDG_CONFIG_HOME") {
        return PathBuf::from(xdg).join("sp500-native").join("settings.json");
    }
    if let Some(home) = std::env::var_os("HOME") {
        return PathBuf::from(home).join(".config").join("sp500-native").join("settings.json");
    }
    log_dir().join("settings.json")
}

/// Saved scanner ID files, `<serial>.bin`, next to the settings file.
/// The default look from the settings. Rotation and drawn curves are not part of it.
pub fn starting_look(look: FrontierParamsDto) -> FrontierParams {
    let plain = FrontierParams::default();
    FrontierParams { orientation: plain.orientation, curves: plain.curves, ..look.into() }
}

pub fn units_dir() -> PathBuf {
    settings_path().with_file_name("units")
}

impl PersistentSettings {
    pub fn load_from(path: &std::path::Path) -> Self {
        std::fs::read_to_string(path)
            .ok()
            .and_then(|s| serde_json::from_str::<Self>(&s).ok())
            .unwrap_or_default()
    }
    pub fn save_to(&self, path: &std::path::Path) -> std::io::Result<()> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let body = serde_json::to_string_pretty(self)
            .map_err(|e| std::io::Error::new(std::io::ErrorKind::Other, e))?;
        std::fs::write(path, body)
    }
    pub fn load() -> Self {
        let primary = settings_path();
        if primary.exists() {
            return Self::load_from(&primary);
        }
        #[cfg(target_os = "macos")]
        if let Some(home) = std::env::var_os("HOME") {
            let legacy = PathBuf::from(home)
                .join(".config")
                .join("sp500-native")
                .join("settings.json");
            if legacy.exists() {
                return Self::load_from(&legacy);
            }
        }
        Self::default()
    }
    pub fn save(&self) {
        let _ = self.save_to(&settings_path());
    }
}

fn default_out() -> PathBuf {
    std::env::var_os("USERPROFILE")
        .or_else(|| std::env::var_os("HOME"))
        .map(|h| PathBuf::from(h).join("Pictures").join("SP500"))
        .unwrap_or_else(|| PathBuf::from("scans"))
}

pub fn carrier_code(c: Carrier) -> &'static str {
    match c {
        Carrier::Strip135 => "Strip135",
        Carrier::Mount135 => "Mount135",
        Carrier::Aps240 => "Aps240",
    }
}
pub fn parse_carrier(s: &str) -> Carrier {
    match s {
        "Mount135" => Carrier::Mount135,
        "Aps240" => Carrier::Aps240,
        _ => Carrier::Strip135,
    }
}

pub fn film_code(f: FilmType) -> &'static str {
    match f {
        FilmType::ColorNeg => "ColorNeg",
        FilmType::ColorPos => "ColorPos",
        FilmType::BwNeg => "BwNeg",
    }
}
pub fn parse_film(s: &str) -> FilmType {
    match s {
        "ColorPos" => FilmType::ColorPos,
        "BwNeg" => FilmType::BwNeg,
        _ => FilmType::ColorNeg,
    }
}

pub fn resolution_code(r: Resolution) -> &'static str {
    match r {
        Resolution::Mode0 => "Mode0",
        Resolution::Mode1 => "Mode1",
        Resolution::Mode2 => "Mode2",
        Resolution::Mode3 => "Mode3",
    }
}
pub fn parse_resolution(s: &str) -> Resolution {
    match s {
        "Mode0" => Resolution::Mode0,
        "Mode2" => Resolution::Mode2,
        "Mode3" => Resolution::Mode3,
        _ => Resolution::Mode1,
    }
}

pub fn output_def_code(d: OutputDefinition) -> &'static str {
    d.code()
}
pub fn parse_output_def(s: &str) -> OutputDefinition {
    OutputDefinition::parse(s).unwrap_or(OutputDefinition::Base16)
}

pub fn format_code(f: Format) -> &'static str {
    match f {
        Format::Jpeg => "Jpeg",
        Format::Tiff16 => "Tiff16",
        Format::Png => "Png",
    }
}
pub fn parse_format(s: &str) -> Format {
    match s {
        "Tiff16" => Format::Tiff16,
        "Png" => Format::Png,
        _ => Format::Jpeg,
    }
}

pub fn prescan_kind_code(k: PrescanKind) -> &'static str {
    match k {
        PrescanKind::FirstThenNormal => "FirstThenNormal",
        PrescanKind::AllNormal => "AllNormal",
        PrescanKind::AllFast => "AllFast",
    }
}
pub fn parse_prescan_kind(s: &str) -> PrescanKind {
    match s {
        "AllNormal" => PrescanKind::AllNormal,
        "AllFast" => PrescanKind::AllFast,
        _ => PrescanKind::FirstThenNormal,
    }
}

fn state_slug(s: FrameState) -> &'static str {
    match s {
        FrameState::Pending => "pending",
        FrameState::Prescanned => "prescanned",
        FrameState::Adjusting => "adjusting",
        FrameState::Queued => "queued",
        FrameState::Scanning => "scanning",
        FrameState::Done => "done",
        FrameState::Passed => "passed",
        FrameState::Skipped => "skipped",
        FrameState::Failed => "failed",
    }
}

fn stage_label(s: Stage) -> &'static str {
    match s {
        Stage::Application => "Application",
        Stage::Loader => "Loader",
        Stage::Unknown => "Unknown",
    }
}

fn classify_output(path: &PathBuf) -> &'static str {
    let name = path.file_name().and_then(|s| s.to_str()).unwrap_or("");
    if name.ends_with(".json") {
        "sidecar"
    } else if name.ends_with("_raw.tif") {
        "raw"
    } else if name.ends_with(".bin") {
        "bin"
    } else {
        "image"
    }
}

impl AppState {
    pub fn new() -> Self {
        let backend = match std::env::var("SP500_GUI_BACKEND").as_deref() {
            Ok("mock") => BackendKind::Mock,
            Ok("usb") => BackendKind::Usb,
            _ => BackendKind::Usb,
        };
        let debug_mode = backend == BackendKind::Mock || std::env::var_os("SP500_DEBUG_MODE").is_some();
        let log = if cfg!(test) {
            let mem = CaptureLog::memory();
            mem.set_verbose_usb(debug_mode);
            mem
        } else if debug_mode {
            CaptureLog::create(&log_dir(), "debug").unwrap_or_else(|_| CaptureLog::memory())
        } else {
            CaptureLog::create_error_log(&log_dir(), sp500_core::capture::MAX_ERROR_LOG_BYTES)
                .unwrap_or_else(|_| {
                    let mem = CaptureLog::memory();
                    mem.set_verbose_usb(false);
                    mem
                })
        };
        let saved = if cfg!(test) {
            PersistentSettings::default()
        } else {
            PersistentSettings::load()
        };
        let mut cfg = QuickScanConfig {
            out_dir: saved
                .out_dir
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(PathBuf::from)
                .unwrap_or_else(default_out),
            ..Default::default()
        };
        if let Some(o) = std::env::var_os("SP500_GUI_OUT") {
            cfg.out_dir = PathBuf::from(o);
        }
        if !cfg!(test) {
            cfg.output_def = saved
                .output_def
                .as_deref()
                .map(parse_output_def)
                .unwrap_or(OutputDefinition::Base16);
            if let Some(res) = saved.resolution.as_deref() {
                cfg.resolution = parse_resolution(res);
            }
        }
        let order_digits = scanflow::clamp_order_id_digits(saved.order_id_digits);
        let order_mod = scanflow::order_id_modulus(order_digits);
        let order_id = saved.order_id.map(|v| v % order_mod).unwrap_or(1);
        cfg.meta.order_id_digits = order_digits;
        cfg.meta.roll_id = order_id;
        cfg.roll = if saved.order_id.is_some() {
            saved
                .roll_prefix
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(String::from)
                .unwrap_or_else(|| scanflow::format_order_id_digits(order_id, order_digits))
        } else {
            scanflow::format_order_id_digits(order_id, order_digits)
        };
        cfg.meta.request_user = saved.request_user;
        cfg.meta.folder_template = Some(
            saved
                .folder_template
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or(scanflow::DEFAULT_FOLDER_TEMPLATE)
                .to_string(),
        );
        cfg.meta.author = saved.author;
        cfg.meta.copyright = saved.copyright;
        cfg.meta.use_roll_subfolder = true;
        cfg.write_sidecar = debug_mode;
        let mut migrated_settings = false;
        let format_presets = if saved.format_presets.is_empty() {
            default_format_presets()
        } else {
            let mut list = saved.format_presets;
            if saved.settings_version < CURRENT_SETTINGS_VERSION {
                // One-time v2 migration: restore Frontier fixed framing (auto_center: false)
                // on all built-in 100% presets while keeping widened/Bobach presets auto-centered.
                for p in &mut list {
                    let mag = if p.mag_rate_pct == 0 { 100 } else { p.mag_rate_pct };
                    if p.builtin && mag >= 99 && p.auto_center {
                        p.auto_center = false;
                    }
                }
                migrated_settings = true;
            }
            list
        };
        let active_format_id = if saved.active_format_id.trim().is_empty() {
            saved
                .output_def
                .clone()
                .filter(|id| format_presets.iter().any(|p| p.id == *id))
                .unwrap_or_else(default_active_format_id)
        } else {
            saved.active_format_id
        };
        cfg.af_mode = scanflow::AfMode::parse(&saved.af_mode).unwrap_or(scanflow::AfMode::EachFilm);
        cfg.af_before_finescan = cfg.af_mode != scanflow::AfMode::Off;
        cfg.focus_offset_001mm = saved.focus_offset_001mm.clamp(-200, 200);
        cfg.unit_dir = Some(units_dir());
        cfg.mask_offset_x_001mm = saved.mask_offset_x_001mm.clamp(-200, 200);
        cfg.mask_offset_y_001mm = saved.mask_offset_y_001mm.clamp(-200, 200);
        cfg.afc_feed = (
            saved.afc_feed_full.clamp(3600, 4000),
            saved.afc_feed_half.clamp(1900, 2000),
        );
        cfg.fixed_feed_mode = saved.fixed_feed_mode;
        cfg.scan_ahead = saved.scan_ahead;
        cfg.eject_at_end = saved.eject_at_end;
        cfg.auto_lightexp = saved.auto_lightexp;
        cfg.also_raw = saved.also_raw;
        cfg.manual_first_frame = saved.manual_first_frame;
        if let Some(f) = saved.format.as_deref() {
            cfg.format = parse_format(f);
        }
        if let Some(q) = saved.jpeg_quality {
            cfg.jpeg_quality = q.clamp(50, 100);
        }
        if let Some(ir) = saved.ir_scratch.as_deref().and_then(sp500_core::packed::IrScratchStrength::from_str_opt) {
            cfg.ir_scratch = ir;
        }
        cfg.reverse_order = saved.reverse_order;
        cfg.frontier = starting_look(saved.look);
        let mock_fine_ms = std::env::var("SP500_MOCK_FINE_MS")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(2400);

        let mut inner = BridgeInner {
            backend,
            mock_scenario: MockScenario::AppNormal,
            mock_fine_ms,
            allow_hw: true,
            start_app: true,
            calibrate_on_connect: true,
            debug_mode,
            cfg,
            payload_file: None,
            busy: false,
            connected: false,
            initialized: false,
            resumed_session: false,
            calibrated_this_session: false,
            calib_requested: false,
            ready_for_prescan: false,
            phase: Phase::Idle,
            roll_stage: RollStageDto::Idle,
            insert_prompt: None,
            align_prompt: None,
            align_auto_failed: false,
            roll_base: None,
            roll_reversed: false,
            last_roll_summary: None,
            status: "Ready to connect".into(),
            status_kind: StatusKind::Info,
            usb_speed: None,
            driver_status: if cfg!(test) {
                None
            } else {
                crate::win_driver::probe_status()
            },
            stage: Stage::Unknown,
            handshake_steps: vec![],
            carrier: None,
            carrier_link_error: false,
            carrier_syncing: false,
            carrier_needs_reidentify: false,
            film_jam_locked: false,
            carrier_removed_seen: false,
            active_mask: sp500_core::payload::ScanMask::Full135,
            active_errors: vec![],
            film_detected: None,
            unit_id: None,
            unit_profile: None,
            watch_lines: vec![],
            shared: None,
            discovered_frames: None,
            waiting_for: None,
            scanning: None,
            af_active: false,
            represcan_busy: false,
            represcan_frame: None,
            can_rescan: false,
            can_eject: false,
            carrier_fault: None,
            ejected_early: false,
            rescan: None,
            frames: vec![],
            saved_files: vec![],
            contact_sheet_enabled: saved.contact_sheet_enabled,
            contact_sheet_style: saved.contact_sheet_style,
            contact_sheet_title: saved.contact_sheet_title,
            contact_sheet_subtitle: saved.contact_sheet_subtitle,
            contact_sheet_accent: saved.contact_sheet_accent,
            contact_sheet_logo_path: saved.contact_sheet_logo_path,
            contact_sheet_bg_path: saved.contact_sheet_bg_path,
            contact_sheet_footer: saved.contact_sheet_footer,
            active_format_id,
            format_presets,
        };
        if !cfg!(test) {
            inner.apply_active_format();
            log.note(format_presets_summary(
                &inner.format_presets,
                &inner.active_format_id,
                inner.cfg.mask,
            ));
        }

        let state = Self {
            dev: Arc::new(Mutex::new(None)),
            log,
            inner: Arc::new(Mutex::new(inner)),
            film_confirm: Arc::new(Default::default()),
            frame_align: scanflow::new_frame_align(),
            idle_monitor_started: Arc::new(std::sync::atomic::AtomicBool::new(false)),
            exiting: Arc::new(std::sync::atomic::AtomicBool::new(false)),
        };
        if !cfg!(test) && migrated_settings {
            state.save_persistent_settings();
        }
        state
    }

    pub fn is_exiting(&self) -> bool {
        self.exiting.load(std::sync::atomic::Ordering::SeqCst)
    }

    /// True while connected to an initialized SP500 session whose sensor/lamp may still be on.
    pub fn is_powered_session(&self) -> bool {
        let g = self.inner.lock().unwrap();
        g.connected && g.initialized
    }

    /// Drop the active USB transport handle so macOS IOKit / Windows WinUSB releases interface 0 cleanly.
    pub fn release_usb(&self) {
        if let Ok(mut guard) = self.dev.try_lock() {
            *guard = None;
        }
    }

    /// Persist storage location, order ID, roll prefix, requested user, folder template, and author info across restarts.
    pub fn save_persistent_settings(&self) {
        if cfg!(test) {
            return;
        }
        let g = self.inner.lock().unwrap();
        let order_digits = scanflow::clamp_order_id_digits(g.cfg.meta.order_id_digits);
        let order_mod = scanflow::order_id_modulus(order_digits);
        let s = PersistentSettings {
            settings_version: CURRENT_SETTINGS_VERSION,
            out_dir: Some(g.cfg.out_dir.display().to_string()),
            roll_prefix: Some(g.cfg.roll.clone()),
            output_def: Some(output_def_code(g.cfg.output_def).into()),
            resolution: Some(resolution_code(g.cfg.resolution).into()),
            order_id: Some(g.cfg.meta.roll_id % order_mod),
            order_id_digits: order_digits,
            request_user: g.cfg.meta.request_user.clone(),
            folder_template: g.cfg.meta.folder_template.clone(),
            author: g.cfg.meta.author.clone(),
            copyright: g.cfg.meta.copyright.clone(),
            contact_sheet_enabled: g.contact_sheet_enabled,
            contact_sheet_style: g.contact_sheet_style.clone(),
            contact_sheet_title: g.contact_sheet_title.clone(),
            contact_sheet_subtitle: g.contact_sheet_subtitle.clone(),
            contact_sheet_accent: g.contact_sheet_accent.clone(),
            contact_sheet_logo_path: g.contact_sheet_logo_path.clone(),
            contact_sheet_bg_path: g.contact_sheet_bg_path.clone(),
            contact_sheet_footer: g.contact_sheet_footer.clone(),
            af_mode: g.cfg.af_mode.code().into(),
            focus_offset_001mm: g.cfg.focus_offset_001mm,
            active_format_id: g.active_format_id.clone(),
            format_presets: g.format_presets.clone(),
            mask_offset_x_001mm: g.cfg.mask_offset_x_001mm,
            mask_offset_y_001mm: g.cfg.mask_offset_y_001mm,
            afc_feed_full: g.cfg.afc_feed.0,
            afc_feed_half: g.cfg.afc_feed.1,
            fixed_feed_mode: g.cfg.fixed_feed_mode,
            scan_ahead: g.cfg.scan_ahead,
            eject_at_end: g.cfg.eject_at_end,
            auto_lightexp: g.cfg.auto_lightexp,
            also_raw: g.cfg.also_raw,
            manual_first_frame: g.cfg.manual_first_frame,
            format: Some(format_code(g.cfg.format).into()),
            jpeg_quality: Some(g.cfg.jpeg_quality),
            ir_scratch: Some(g.cfg.ir_scratch.label().into()),
            reverse_order: g.cfg.reverse_order,
            look: g.cfg.frontier.into(),
        };
        drop(g);
        s.save();
    }

    pub fn snapshot(&self) -> SnapshotDto {
        let g = self.inner.lock().unwrap();
        let date = sp500_core::export::local_date();
        let folder_template = g
            .cfg
            .meta
            .folder_template
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(scanflow::DEFAULT_FOLDER_TEMPLATE)
            .to_string();
        let default_roll_folder = g
            .cfg
            .meta
            .expand_folder_template(&folder_template, &date, &g.cfg.roll, g.cfg.film, g.cfg.mask);
        let roll_folder = g.cfg.resolved_folder_name(&date);
        let effective_out_dir = g.cfg.effective_out_dir(&date).display().to_string();
        let order_digits = scanflow::clamp_order_id_digits(g.cfg.meta.order_id_digits);
        let order_mod = scanflow::order_id_modulus(order_digits);
        let order_id = g.cfg.meta.roll_id % order_mod;
        let order_id_str = scanflow::format_order_id_digits(order_id, order_digits);
        let roll_settings_locked = g.busy || matches!(g.phase, Phase::Prescanning | Phase::Adjusting);
        let config = ConfigDto {
            backend: g.backend,
            mock_scenario: g.mock_scenario,
            mock_fine_ms: g.mock_fine_ms,
            start_app: g.start_app,
            allow_hw: g.allow_hw,
            calibrate_on_connect: g.calibrate_on_connect,
            debug_mode: g.debug_mode,
            prescan_force: g.cfg.prescan_force,
            carrier_init: g.cfg.carrier_init,
            carrier: carrier_code(g.cfg.carrier).into(),
            mask: g.cfg.mask.code().into(),
            film: film_code(g.cfg.film).into(),
            resolution: resolution_code(g.cfg.resolution).into(),
            output_def: output_def_code(g.cfg.output_def).into(),
            effective_resolution: resolution_code(g.cfg.effective_resolution()).into(),
            format: format_code(g.cfg.format).into(),
            prescan_kind: prescan_kind_code(g.cfg.prescan_kind).into(),
            jpeg_quality: g.cfg.jpeg_quality,
            also_raw: g.cfg.also_raw,
            roll: g.cfg.roll.clone(),
            frames: g.cfg.frames,
            eject_at_end: g.cfg.eject_at_end,
            out_dir: g.cfg.out_dir.display().to_string(),
            afc_feed_full: g.cfg.afc_feed.0,
            afc_feed_half: g.cfg.afc_feed.1,
            fixed_feed_mode: g.cfg.fixed_feed_mode,
            scan_ahead: g.cfg.scan_ahead,
            reverse_order: g.cfg.reverse_order,
            look: g.cfg.frontier.into(),
            payload_file: g.payload_file.clone(),
            payload_count: g.cfg.payloads.len(),
            roll_id: order_id,
            order_id_str,
            order_id_digits: order_digits,
            request_user: g.cfg.meta.request_user.clone(),
            folder_template,
            camera: g.cfg.meta.camera.clone(),
            lens: g.cfg.meta.lens.clone(),
            film_stock: g.cfg.meta.film_stock.clone(),
            author: g.cfg.meta.author.clone(),
            copyright: g.cfg.meta.copyright.clone(),
            roll_folder,
            default_roll_folder,
            effective_out_dir,
            use_roll_subfolder: g.cfg.meta.use_roll_subfolder,
            ir_scratch: g.cfg.ir_scratch.label().to_ascii_lowercase(),
            auto_lightexp: g.cfg.auto_lightexp,
            manual_first_frame: g.cfg.manual_first_frame,
            contact_sheet_enabled: g.contact_sheet_enabled,
            contact_sheet_style: g.contact_sheet_style.clone(),
            contact_sheet_title: g.contact_sheet_title.clone(),
            contact_sheet_subtitle: g.contact_sheet_subtitle.clone(),
            contact_sheet_accent: g.contact_sheet_accent.clone(),
            contact_sheet_logo_path: g.contact_sheet_logo_path.clone(),
            contact_sheet_bg_path: g.contact_sheet_bg_path.clone(),
            contact_sheet_footer: g.contact_sheet_footer.clone(),
            af_mode: g.cfg.af_mode.code().into(),
            focus_offset_001mm: g.cfg.focus_offset_001mm,
            active_format_id: g.active_format_id.clone(),
            format_presets: g.format_presets.clone(),
            mag_rate_pct: g.cfg.mag_rate_pct,
            auto_center_frame: g.cfg.auto_center_frame,
            mask_offset_x_001mm: g.cfg.mask_offset_x_001mm,
            mask_offset_y_001mm: g.cfg.mask_offset_y_001mm,
        };

        // IMPORTANT: Never lock `g.shared` (sh.0) here!
        // `scanflow::fine_worker` invokes the event callback while holding `sh.0`
        // (e.g. `Event::Waiting`), so reading mirrored state from `BridgeInner`
        // guarantees zero re-entrant or AB/BA mutex deadlocks.
        let waiting_for = g.waiting_for;
        let scanning = g.scanning;

        let mut frames = Vec::with_capacity(g.frames.len());
        let mut prescanned_count = 0usize;
        let mut confirmed_count = 0usize;
        let mut done_count = 0usize;
        let mut passed_count = 0usize;

        for slot in &g.frames {
            let st = slot.state;
            if slot.img.is_some() {
                prescanned_count += 1;
            }
            let rescanning = g.rescan.as_ref().map_or(false, |r| r.show.frame == slot.frame);
            if !rescanning && matches!(st, FrameState::Queued | FrameState::Scanning | FrameState::Done | FrameState::Passed | FrameState::Skipped) {
                confirmed_count += 1;
            }
            if matches!(st, FrameState::Done | FrameState::Passed | FrameState::Skipped) {
                done_count += 1;
            }
            if matches!(st, FrameState::Passed | FrameState::Skipped) {
                passed_count += 1;
            }
            let (width, height, has_ir) = slot
                .img
                .as_ref()
                .map(|i| (i.w, i.h, i.ir.is_some()))
                .unwrap_or((0, 0, false));
            let (fine_width, fine_height) = slot.fine_full_dims.unwrap_or((0, 0));
            frames.push(FrameDto {
                frame: slot.frame,
                number: g.frame_number(slot.frame),
                state: state_slug(st).into(),
                state_label: if rescanning && g.rescan.as_ref().map_or(false, |r| !r.show.first) { "rescanning" } else { st.label() }.into(),
                has_image: slot.img.is_some() || slot.fine_img.is_some(),
                has_fine_image: slot.fine_img.is_some() || slot.sharp.is_some(),
                width,
                height,
                fine_width,
                fine_height,
                has_ir,
                adjust: slot.adjust.into(),
                frontier: slot.frontier.into(),
                metrics: slot.adjust.into(),
                frame_shift: slot.frame_shift,
                outputs: slot.outputs.clone(),
                error: slot.error.clone(),
            });
        }

        let prescan_resolution = frames
            .iter()
            .find(|f| f.has_image && f.width > 0 && f.height > 0)
            .map(|f| format!("{}×{}", f.width, f.height));

        SnapshotDto {
            // SP500_BUILD: set when building, tells builds of the same version apart
            version: match option_env!("SP500_BUILD") {
                Some(build) => format!("{} · build {build}", env!("CARGO_PKG_VERSION")),
                None => env!("CARGO_PKG_VERSION").into(),
            },
            platform: platform_id().into(),
            usb_label: usb_short_label().into(),
            driver_status: g.driver_status.clone(),
            config,
            connected: g.connected,
            initialized: g.initialized,
            resumed_session: g.resumed_session,
            calibrated_this_session: g.calibrated_this_session,
            calib_requested: g.calib_requested,
            ready_for_prescan: g.ready_for_prescan,
            busy: g.busy,
            roll_settings_locked,
            phase: g.phase,
            roll_stage: g.roll_stage,
            insert_prompt: g.insert_prompt.clone(),
            align_prompt: g.align_prompt.clone(),
            align_auto_failed: g.align_auto_failed,
            roll_base_estimated: g.roll_base.is_some(),
            prescan_resolution,
            last_roll_summary: g.last_roll_summary.clone(),
            status: g.status.clone(),
            status_kind: g.status_kind,
            usb_speed: g.usb_speed.clone(),
            stage: stage_label(g.stage).into(),
            handshake_steps: g.handshake_steps.clone(),
            carrier: g.carrier.clone(),
            carrier_link_error: g.carrier_link_error,
            carrier_syncing: g.carrier_syncing,
            carrier_needs_reidentify: g.carrier_needs_reidentify,
            carrier_recovery_stage: compute_carrier_recovery_stage(&g),
            carrier_locked_for_next_roll: compute_carrier_recovery_stage(&g) != CarrierRecoveryStage::None,
            active_mask: g.active_mask.code().into(),
            active_errors: g.active_errors.clone(),
            film_detected: g.film_detected.clone(),
            unit_id: g.unit_id.clone(),
            unit_profile: g.unit_profile.clone(),
            watch_lines: g.watch_lines.clone(),
            discovered_frames: g.discovered_frames,
            prescanned_count,
            confirmed_count,
            done_count,
            passed_count,
            waiting_for,
            scanning,
            worker_frame: scanning.or(waiting_for),
            af_active: g.af_active,
            represcan_busy: g.represcan_busy,
            represcan_frame: g.represcan_frame,
            can_rescan: g.can_rescan,
            can_eject: g.can_eject && g.rescan.is_none(),
            carrier_fault: g.carrier_fault.clone(),
            rescan: g.rescan.as_ref().map(|r| r.show.clone()),
            frames,
            saved_files: g.saved_files.clone(),
            log_path: self.log.path().map(|p| p.display().to_string()),
            log_total: self.log.lines().len(),
        }
    }

    pub fn emit_snapshot(&self, app: &AppHandle) {
        let snap = self.snapshot();
        let _ = app.emit("sp500:snapshot", snap);
    }

    pub fn extract_telemetry_from_scanner(inner: &mut BridgeInner, s: &Scanner<Link>) {
        inner.stage = s.c.evidence().stage();
        // Inspect state_history in chronological order via the same `note_readiness` state machine
        // used by `sp500-core` so seated film jams are never wiped by `c.ready()`.
        let mut live_film: Option<String> = None;
        let mut rd = Readiness::default();
        for e in &s.c.state_history {
            Scanner::<Link>::note_readiness(&mut rd, e);
            match e.ec {
                ec::IND_STATE if e.payload.len() >= 0x44 => {
                    if let Some(c) = CarrierStatus::decode(&e.payload[4..0x20]) {
                        if c.film_in_carrier() || (c.kind() == 1 && (c.w[4] >> 12) == 3) {
                            live_film = Some(format!(
                                "Film in carrier (status {})",
                                c.film_status()
                            ));
                        } else {
                            live_film = None;
                        }
                        inner.carrier = Some(c.into());
                    }
                    if let Some(cal) = sp500_core::status::CalibrationStatus::from_ind_state(&e.payload) {
                        if cal.requested() {
                            inner.calib_requested = true;
                        }
                    }
                }
                0x7493 => {
                    if let Some(c) = e.payload.get(4..0x14).and_then(CarrierStatus::decode) {
                        inner.carrier = Some(c.into());
                    }
                }
                ec::IND_FILM_135 | ec::IND_FILM_240 => {
                    live_film = Some(ec::name(e.ec).to_string());
                }
                _ => {}
            }
        }
        inner.carrier_link_error = rd.carrier_link_error;
        inner.carrier_syncing = rd.carrier_syncing;
        inner.active_errors = rd.active_errors.iter().copied().map(ScannerErrorDto::from).collect();
        inner.film_detected = live_film;
        if rd.film_jam_active || rd.active_errors.iter().any(|e| e.is_film_stuck()) {
            inner.film_jam_locked = true;
            inner.carrier_needs_reidentify = true;
            if rd.carrier_removed_since_jam {
                inner.carrier_removed_seen = true;
            }
        }
        if rd.carrier_link_error {
            inner.carrier_needs_reidentify = true;
            if inner.film_jam_locked {
                inner.carrier_removed_seen = true;
            }
        } else if rd.carrier_removed_since_jam {
            inner.carrier_removed_seen = true;
        }
        // Inspect uploaded unit ID file (Luke_U_idfile.bin) if present
        let mut reported = None;
        for u in &s.c.uploads {
            if let Ok(id) = IdFile::decode(&u.bytes) {
                let dto = UnitIdDto::from(&id);
                if dto.opt_mag.is_finite() && (0.40..=0.80).contains(&dto.opt_mag) {
                    inner.cfg.opt_mag = dto.opt_mag;
                }
                inner.unit_id = Some(dto);
                reported = Some(id);
            }
        }
        if let Some(id) = reported {
            inner.apply_unit_profile(id.serial, Some(&id));
        }
    }

    /// Lightweight read-only background poller that watches for film insertion/removal while
    /// connected, initialized, and idle on Stage 2 (Roll Setup). Sends zero commands to the SP500.
    pub fn ensure_idle_film_monitor(&self, app: AppHandle) {
        if self
            .idle_monitor_started
            .swap(true, std::sync::atomic::Ordering::SeqCst)
        {
            return;
        }
        let dev = self.dev.clone();
        let inner = self.inner.clone();
        let state_ref = self.clone();
        std::thread::spawn(move || loop {
            std::thread::sleep(std::time::Duration::from_millis(250));
            let should_poll = {
                let g = inner.lock().unwrap();
                g.connected
                    && g.initialized
                    && !g.busy
                    && !matches!(g.phase, Phase::Prescanning | Phase::Adjusting)
            };
            if !should_poll {
                continue;
            }
            let Ok(mut guard) = dev.try_lock() else {
                continue;
            };
            let Some(s) = guard.as_mut() else {
                continue;
            };
            let (film, rd) = s.poll_idle_film(160);
            let mut changed = false;
            {
                let mut g = inner.lock().unwrap();
                if g.busy || !g.connected || !g.initialized {
                    continue;
                }
                let prev_film = g.film_detected.clone();
                let prev_err = g.carrier_link_error;
                let prev_sync = g.carrier_syncing;
                let prev_errors = g.active_errors.clone();
                let prev_reid = g.carrier_needs_reidentify;
                let prev_stage = compute_carrier_recovery_stage(&g);
                if let Some(ref r) = rd {
                    if let Some(c) = r.carrier {
                        let next_c: CarrierDto = c.into();
                        if g.carrier.as_ref().map(|x| x.describe.as_str())
                            != Some(next_c.describe.as_str())
                        {
                            g.carrier = Some(next_c);
                            changed = true;
                        }
                    }
                    g.carrier_link_error = r.carrier_link_error;
                    g.carrier_syncing = r.carrier_syncing;
                    g.active_errors = r.active_errors.iter().copied().map(ScannerErrorDto::from).collect();
                    if r.film_jam_active || r.active_errors.iter().any(|e| e.is_film_stuck()) {
                        g.film_jam_locked = true;
                        g.carrier_needs_reidentify = true;
                        if r.carrier_removed_since_jam {
                            g.carrier_removed_seen = true;
                        }
                    }
                    if g.carrier_link_error {
                        g.carrier_needs_reidentify = true;
                        if g.film_jam_locked {
                            g.carrier_removed_seen = true;
                        }
                    }
                    if prev_err && !g.carrier_link_error && r.carrier.map_or(false, |c| c.ready()) {
                        if g.film_jam_locked && (film.is_some() || r.film_jam_active) {
                            // Put back WITH film still inside: require removing the tray again.
                            g.carrier_removed_seen = false;
                            g.status = "Film still detected in carrier — remove the carrier tray again, clear all film, and firmly reinstall empty.".into();
                            g.status_kind = StatusKind::Error;
                        } else {
                            g.carrier_needs_reidentify = true;
                            g.status = "Film carrier reinstalled and confirmed empty — click Confirm Normal (or Re-identify & Calibrate) to unlock scanning.".into();
                            g.status_kind = StatusKind::Ok;
                        }
                    }
                }
                g.film_detected = film.clone();
                let next_stage = compute_carrier_recovery_stage(&g);
                if next_stage != prev_stage {
                    match next_stage {
                        CarrierRecoveryStage::FilmStuck => {
                            if let Some(err) = g.active_errors.iter().rev().find(|e| e.requires_carrier_reseat) {
                                g.status = format!("[{}] {} — {}", err.error_id, err.title, err.action);
                            } else {
                                g.status = "Film stuck in carrier — remove the entire carrier tray, extract the film, and firmly reinstall empty.".into();
                            }
                            g.status_kind = StatusKind::Error;
                        }
                        CarrierRecoveryStage::CarrierRemoved => {
                            if let Some(err) = g.active_errors.last() {
                                g.status = format!("[{}] {} — {}", err.error_id, err.title, err.action);
                            } else {
                                g.status = "Film carrier removed or link lost — clear any film and firmly reinstall the empty carrier tray.".into();
                            }
                            g.status_kind = StatusKind::Error;
                        }
                        CarrierRecoveryStage::Syncing => {
                            g.status = "Carrier reinstalled — uploading calibration data from carrier (please wait)…".into();
                            g.status_kind = StatusKind::Info;
                        }
                        CarrierRecoveryStage::ReadyToConfirm => {
                            if g.status_kind == StatusKind::Error {
                                g.status = "Film carrier reinstalled and confirmed empty — click Confirm Normal (or Re-identify & Calibrate) to unlock scanning.".into();
                                g.status_kind = StatusKind::Ok;
                            }
                        }
                        CarrierRecoveryStage::None => {}
                    }
                }
                if g.film_detected != prev_film
                    || g.carrier_link_error != prev_err
                    || g.carrier_syncing != prev_sync
                    || g.active_errors != prev_errors
                    || g.carrier_needs_reidentify != prev_reid
                    || next_stage != prev_stage
                {
                    changed = true;
                    if next_stage == CarrierRecoveryStage::None {
                        if prev_film.is_none() && g.film_detected.is_some() && g.roll_stage == RollStageDto::Idle {
                            g.status = "Film inserted — starting scan automatically in 10 s (or click Start Scan Now)".into();
                            g.status_kind = StatusKind::Ok;
                        } else if prev_film.is_some() && g.film_detected.is_none() && g.roll_stage == RollStageDto::Idle {
                            g.status = "Carrier empty — insert a film strip to enable scanning".into();
                            g.status_kind = StatusKind::Info;
                        }
                    }
                }
            }
            drop(guard);
            if changed {
                state_ref.emit_snapshot(&app);
            }
        });
    }

    pub fn apply_readiness(inner: &mut BridgeInner, rd: &Readiness) {
        if let Some(c) = rd.carrier {
            inner.carrier = Some(c.into());
        }
        inner.carrier_link_error = rd.carrier_link_error;
        inner.carrier_syncing = rd.carrier_syncing;
        inner.active_errors = rd.active_errors.iter().copied().map(ScannerErrorDto::from).collect();
        if let Some(f) = rd.film {
            inner.film_detected = Some(ec::name(f).to_string());
        }
    }

    pub fn spawn_connect(&self, app: AppHandle, auto_demo: bool) {
        let (backend, mock_scenario, mock_fine_ms, allow_hw, start_app, calibrate_on_connect, scan_cfg) = {
            let mut g = self.inner.lock().unwrap();
            if g.busy {
                return;
            }
            g.busy = true;
            g.connected = false;
            g.initialized = false;
            g.resumed_session = false;
            g.calibrated_this_session = false;
            g.calib_requested = false;
            g.ready_for_prescan = false;
            g.roll_stage = RollStageDto::Preparing;
            g.insert_prompt = None;
            g.last_roll_summary = None;
            g.handshake_steps.clear();
            g.carrier = None;
            g.carrier_link_error = false;
            g.film_detected = None;
            g.unit_id = None;
            g.unit_profile = None;
            g.watch_lines.clear();
            g.usb_speed = None;
            g.stage = Stage::Unknown;
            g.status = match g.backend {
                BackendKind::Mock => "Connecting & starting simulated SP500 scanner…".into(),
                BackendKind::Usb => format!(
                    "Connecting & starting Frontier SP500 over {} (04CB:6121)…",
                    usb::transport_label()
                ),
            };
            g.status_kind = StatusKind::Info;
            let mut cfg = g.cfg.clone();
            if g.backend == BackendKind::Mock {
                cfg.settle_ms = 250;
                cfg.film_wait_ms = 300;
            }
            (
                g.backend,
                g.mock_scenario,
                g.mock_fine_ms,
                g.allow_hw || g.backend == BackendKind::Mock,
                g.start_app,
                g.calibrate_on_connect,
                cfg,
            )
        };
        self.emit_snapshot(&app);

        let dev = self.dev.clone();
        let log = self.log.clone();
        let inner = self.inner.clone();
        let state_for_auto = self.clone();

        *dev.lock().unwrap() = None;

        std::thread::spawn(move || {
            let open_res: Result<(Box<dyn Transport + Send>, String), String> = match backend {
                BackendKind::Mock => {
                    let mut m = match mock_scenario {
                        MockScenario::AppNormal => {
                            let mut m = mock::MockScanner::app().with_upload_demo().with_fine_delay(mock_fine_ms);
                            m.film_on_init = false;
                            m.film_insert_after_prompt = Some(std::time::Duration::from_millis(1500));
                            m
                        }
                        MockScenario::ResumedSession => {
                            let mut m = mock::MockScanner::app_already_initialized().with_upload_demo().with_fine_delay(mock_fine_ms);
                            m.film_on_init = false;
                            m.film_insert_after_prompt = Some(std::time::Duration::from_millis(1500));
                            m
                        }
                        MockScenario::LoaderStage => {
                            let mut m = mock::MockScanner::loader().with_upload_demo().with_fine_delay(mock_fine_ms);
                            m.film_on_init = false;
                            m.film_insert_after_prompt = Some(std::time::Duration::from_millis(1500));
                            m
                        }
                        MockScenario::CarrierLinkError => {
                            let mut m = mock::MockScanner::app()
                                .with_upload_demo()
                                .with_fine_delay(mock_fine_ms);
                            m.carrier_link_error = true;
                            m
                        }
                        MockScenario::ManualFrameAlign => {
                            let mut m = mock::MockScanner::app()
                                .with_upload_demo()
                                .with_fine_delay(mock_fine_ms);
                            m.film_on_init = false;
                            m.film_insert_after_prompt = Some(std::time::Duration::from_millis(1200));
                            m.fail_auto_frame_search = true;
                            m
                        }
                    };
                    m.fine_delay_ms = mock_fine_ms;
                    m.listen_manual_insert = true;
                    log.note(format!(
                        "Desktop GUI backend: MOCK ({mock_scenario:?}, fine scan {mock_fine_ms} ms, calibrate {calibrate_on_connect})"
                    ));
                    Ok((
                        Box::new(Logged::new(m, log.clone())),
                        "Simulated USB 2.0 High-Speed (480 Mbps)".into(),
                    ))
                }
                BackendKind::Usb => usb::UsbScanner::open(&usb::OpenOptions::default(), log.clone())
                    .map(|(s, r)| {
                        log.note(format!("Desktop GUI: opened USB, speed {}", r.speed));
                        (
                            Box::new(s) as Box<dyn Transport + Send>,
                            format!("{}", r.speed),
                        )
                    })
                    .map_err(|e| format!("{e:?}")),
            };

            let mut should_auto_scan = false;
            let mut emit_ready: Option<(bool, bool, bool, bool)> = None;
            match open_res {
                Ok((t, speed)) => {
                    {
                        let mut g = inner.lock().unwrap();
                        g.usb_speed = Some(speed);
                    }
                    let pol = Policy {
                        allow_hw,
                        allow_boot: start_app,
                        dry_run: false,
                    };
                    let arming = Arming { allow_hw, start_app };
                    let mut s = ScannerController::new(Scanner::new(EdbClient::with(t, pol, log.clone())), arming);
                    let startup_opts = StartupOptions {
                        scan: scan_cfg.clone(),
                        calibrate: calibrate_on_connect,
                        auto_start_app: start_app,
                        listen_ms: if backend == BackendKind::Mock { 250 } else { 1500 },
                    };
                    let mut rep = s.startup(&startup_opts, &mut |r| {
                        log.note(format!("{} {} {}", r.outcome.tag(), r.id, r.title));
                        let mut g = inner.lock().unwrap();
                        g.handshake_steps.push(StepResultDto::from(r));
                        g.status = format!("{} — {}", r.title, r.detail);
                        drop(g);
                        let _ = app.emit("sp500:step", StepResultDto::from(r));
                    });

                    // Real USB reconnect after 0x1077 loader -> application jump
                    if backend == BackendKind::Usb && rep.needs_reconnect {
                        drop(s);
                        {
                            let mut g = inner.lock().unwrap();
                            g.status = "Starting SP500 application firmware; waiting for USB reconnect (up to 60 s)…".into();
                            g.status_kind = StatusKind::Warn;
                        }
                        state_for_auto.emit_snapshot(&app);
                        log.note("Desktop GUI: waiting for USB reconnect after 0x1077");
                        std::thread::sleep(std::time::Duration::from_millis(1500));
                        let mut t2 = None;
                        for _ in 0..60 {
                            if let Ok((t, _)) =
                                usb::UsbScanner::open(&usb::OpenOptions::default(), log.clone())
                            {
                                t2 = Some(Box::new(t) as Box<dyn Transport + Send>);
                                break;
                            }
                            std::thread::sleep(std::time::Duration::from_secs(1));
                        }
                        let Some(t2) = t2 else {
                            let mut g = inner.lock().unwrap();
                            g.busy = false;
                            g.connected = false;
                            g.roll_stage = RollStageDto::Idle;
                            g.status = "SP500 did not reappear on USB within 60 s after starting firmware.".into();
                            g.status_kind = StatusKind::Error;
                            drop(g);
                            state_for_auto.emit_snapshot(&app);
                            return;
                        };
                        let pol2 = Policy { allow_hw, allow_boot: false, dry_run: false };
                        s = ScannerController::new(Scanner::new(EdbClient::with(t2, pol2, log.clone())), arming);
                        let mut prior_steps = rep.steps.clone();
                        rep = s.startup(
                            &StartupOptions { auto_start_app: false, ..startup_opts.clone() },
                            &mut |r| {
                                log.note(format!("{} {} {}", r.outcome.tag(), r.id, r.title));
                                let mut g = inner.lock().unwrap();
                                g.handshake_steps.push(StepResultDto::from(r));
                                g.status = format!("{} — {}", r.title, r.detail);
                                drop(g);
                                let _ = app.emit("sp500:step", StepResultDto::from(r));
                            },
                        );
                        prior_steps.extend(rep.steps.clone());
                        rep.steps = prior_steps;
                    }

                    // If startup timed out on a stale powered-on USB session, reopen USB and retry once automatically.
                    let timed_out_on_connect = rep.stage == Stage::Unknown
                        || rep.summary.contains("Timeout")
                        || rep.steps.iter().any(|st| st.outcome == Outcome::Failed && st.detail.contains("Timeout"));
                    if backend == BackendKind::Usb && !rep.initialized && !rep.needs_reconnect && timed_out_on_connect {
                        log.warn(format!(
                            "Desktop GUI: startup timed out on first USB attempt ({}); reopening USB handle and retrying once…",
                            rep.summary
                        ));
                        drop(s);
                        {
                            let mut g = inner.lock().unwrap();
                            g.handshake_steps.clear();
                            g.status = "Connection timed out on stale scanner session — reopening USB and retrying (2/2)…".into();
                            g.status_kind = StatusKind::Warn;
                        }
                        state_for_auto.emit_snapshot(&app);
                        std::thread::sleep(std::time::Duration::from_millis(600));
                        match usb::UsbScanner::open(&usb::OpenOptions::default(), log.clone()) {
                            Ok((t_retry, speed_retry)) => {
                                {
                                    let mut g = inner.lock().unwrap();
                                    g.usb_speed = Some(format!("{}", speed_retry.speed));
                                }
                                let pol_retry = Policy { allow_hw, allow_boot: start_app, dry_run: false };
                                s = ScannerController::new(
                                    Scanner::new(EdbClient::with(Box::new(t_retry) as Box<dyn Transport + Send>, pol_retry, log.clone())),
                                    arming,
                                );
                                rep = s.startup(&startup_opts, &mut |r| {
                                    log.note(format!("{} {} {}", r.outcome.tag(), r.id, r.title));
                                    let mut g = inner.lock().unwrap();
                                    g.handshake_steps.push(StepResultDto::from(r));
                                    g.status = format!("{} — {}", r.title, r.detail);
                                    drop(g);
                                    let _ = app.emit("sp500:step", StepResultDto::from(r));
                                });
                            }
                            Err(reopen_err) => {
                                log.err(format!("Desktop GUI: USB reopen retry failed: {reopen_err:?}"));
                                let mut g = inner.lock().unwrap();
                                g.busy = false;
                                g.connected = false;
                                g.roll_stage = RollStageDto::Idle;
                                g.status = format!("Reconnect retry failed: {reopen_err:?}");
                                g.status_kind = StatusKind::Error;
                                drop(g);
                                state_for_auto.emit_snapshot(&app);
                                return;
                            }
                        }
                    }

                    // Keep hardware policy gated until user starts a roll / eject / calibrate
                    s.scanner.c.policy.allow_hw = false;
                    s.arming.allow_hw = false;

                    {
                        let mut g = inner.lock().unwrap();
                        g.roll_stage = RollStageDto::Idle;
                        Self::extract_telemetry_from_scanner(&mut g, &s.scanner);
                        if let Some(rd) = &rep.readiness {
                            Self::apply_readiness(&mut g, rd);
                        }
                        if g.unit_id.is_none() && backend == BackendKind::Usb {
                            // A resumed session never reports its serial; a single saved scanner is unambiguous.
                            if let Some(serial) = idfile::only_saved_unit(&units_dir()) {
                                g.apply_unit_profile(serial, None);
                            }
                        }
                        let link_err = rep.readiness.as_ref().map_or(false, |r| r.carrier_link_error)
                            || g.carrier_link_error;
                        g.connected = rep.stage == Stage::Application;
                        g.initialized = rep.initialized;
                        g.resumed_session = rep.resumed;
                        g.calibrated_this_session = rep.calibrated;
                        g.active_mask = s.active_mask;
                        g.calib_requested = rep.calib_requested && !rep.calibrated;
                        g.ready_for_prescan = rep.ready_for_prescan && !link_err;

                        let calib_failed_detail = rep
                            .steps
                            .iter()
                            .find(|st| st.id == "CALIB" && st.outcome == Outcome::Failed)
                            .map(|st| st.detail.clone());

                        if link_err {
                            g.status = "Carrier link error (0x14b4): remove and firmly re-seat the film carrier, then reconnect.".into();
                            g.status_kind = StatusKind::Error;
                        } else if rep.initialized {
                            if let Some(err_detail) = calib_failed_detail {
                                log.err(format!("Connect white calibration failed: {err_detail}"));
                                g.status = format!("Initialized, but white calibration failed — {err_detail}");
                                g.status_kind = StatusKind::Error;
                            } else {
                                g.status = rep.summary.clone();
                                g.status_kind = StatusKind::Ok;
                            }
                            if let Some(p) = g.unit_profile.as_ref().filter(|p| !p.changes.is_empty()) {
                                let msg = format!("Scanner {} no longer matches its saved profile: {}", p.serial, p.changes.join("; "));
                                log.warn(&msg);
                                g.status = msg;
                                g.status_kind = StatusKind::Warn;
                            }
                            emit_ready = Some((rep.initialized, g.ready_for_prescan, rep.resumed, rep.calibrated));
                            should_auto_scan = auto_demo;
                        } else if rep.stage == Stage::Application && !allow_hw {
                            g.status = "Connected in read-only mode (arm “Allow hardware commands” in Safety to initialize).".into();
                            g.status_kind = StatusKind::Warn;
                        } else {
                            if rep.stage != Stage::Loader && allow_hw {
                                log.err(format!("Connect did not initialize: {}", rep.summary));
                            }
                            g.status = rep.summary.clone();
                            g.status_kind = if rep.stage == Stage::Loader { StatusKind::Warn } else { StatusKind::Error };
                        }
                        g.busy = false;
                    }
                    *dev.lock().unwrap() = Some(s);
                }
                Err(e) => {
                    log.err(format!("Connect failed: {e}"));
                    let refreshed_drv = if backend == BackendKind::Usb {
                        crate::win_driver::probe_status()
                    } else {
                        None
                    };
                    let mut g = inner.lock().unwrap();
                    if let Some(drv) = refreshed_drv {
                        g.driver_status = Some(drv);
                    }
                    g.busy = false;
                    g.connected = false;
                    g.roll_stage = RollStageDto::Idle;
                    g.status = format!("Connect failed: {e}");
                    g.status_kind = StatusKind::Error;
                }
            }
            if let Some((initialized, ready_for_prescan, resumed, calibrated)) = emit_ready {
                let _ = app.emit(
                    "sp500:backend-ready",
                    serde_json::json!({
                        "initialized": initialized,
                        "ready_for_prescan": ready_for_prescan,
                        "resumed": resumed,
                        "calibrated": calibrated,
                    }),
                );
            }
            state_for_auto.emit_snapshot(&app);
            if emit_ready.is_some() {
                state_for_auto.ensure_idle_film_monitor(app.clone());
            }
            if should_auto_scan {
                state_for_auto.spawn_start_roll(app, true);
            }
        });
    }

    pub fn spawn_start_roll(&self, app: AppHandle, auto_demo: bool) {
        let (cfg, allow, sh) = {
            let mut g = self.inner.lock().unwrap();
            if g.busy || !g.connected {
                return;
            }
            let rec_stage = compute_carrier_recovery_stage(&g);
            if rec_stage != CarrierRecoveryStage::None {
                g.status = match rec_stage {
                    CarrierRecoveryStage::FilmStuck => "Cannot start roll: film is stuck in the carrier. Remove the carrier tray, extract the film, reinstall empty, and confirm recovery.".into(),
                    CarrierRecoveryStage::CarrierRemoved => "Cannot start roll: film carrier is removed. Clear any film and firmly reinstall the empty carrier tray.".into(),
                    CarrierRecoveryStage::Syncing => "Cannot start roll: carrier is syncing calibration data (0x3128). Please wait.".into(),
                    CarrierRecoveryStage::ReadyToConfirm => "Cannot start roll: carrier was reinstalled — click Confirm Normal (or Re-identify & Calibrate) to confirm normal state first.".into(),
                    CarrierRecoveryStage::None => unreachable!(),
                };
                g.status_kind = StatusKind::Error;
                drop(g);
                self.emit_snapshot(&app);
                return;
            }
            let allow = g.allow_hw || g.backend == BackendKind::Mock;
            if !allow {
                g.status = "Hardware commands are locked. Arm “Allow hardware commands” in Safety before scanning.".into();
                g.status_kind = StatusKind::Warn;
                drop(g);
                self.emit_snapshot(&app);
                return;
            }
            let mut cfg = g.cfg.clone();
            if g.backend == BackendKind::Mock {
                cfg.settle_ms = 350;
                cfg.film_wait_ms = 1200;
            }
            let sh = scanflow::new_pipeline(cfg.frames);
            g.shared = Some(sh.clone());
            g.discovered_frames = None;
            g.waiting_for = None;
            g.scanning = None;
            g.represcan_busy = false;
            g.represcan_frame = None;
            g.can_rescan = cfg.scan_ahead;
            g.can_eject = false;
            g.ejected_early = false;
            g.rescan = None;
            // Start empty: frames are discovered dynamically during intake prescan (any frame number).
            g.frames.clear();
            g.roll_reversed = cfg.reverse_order;
            g.saved_files.clear();
            g.insert_prompt = None;
            g.last_roll_summary = None;
            g.phase = Phase::Prescanning;
            g.roll_stage = if g.initialized {
                RollStageDto::WaitingForFilm
            } else {
                RollStageDto::Preparing
            };
            g.busy = true;
            g.status = format!("Starting roll “{}”…", cfg.roll);
            g.status_kind = StatusKind::Info;
            (cfg, allow, sh)
        };
        // 0.3.9: wait indefinitely for film (0 = no timeout; operator can cancel at any time)
        let insert_timeout_ms: u32 = 0;
        self.emit_snapshot(&app);

        let dev = self.dev.clone();
        let log = self.log.clone();
        let inner = self.inner.clone();
        let film_confirm = self.film_confirm.clone();
        let frame_align = self.frame_align.clone();
        {
            let mut al = frame_align.0.lock().unwrap();
            al.active = false;
            al.queue.clear();
            al.latest_frame = None;
        }
        {
            let mut g = self.inner.lock().unwrap();
            g.align_prompt = None;
            g.align_auto_failed = false;
            g.roll_base = None;
        }
        let state_ref = self.clone();

        std::thread::spawn(move || {
            let mut guard = dev.lock().unwrap();
            match guard.as_mut() {
                None => {
                    let mut g = inner.lock().unwrap();
                    g.phase = Phase::Finished;
                    g.status = "Stopped: scanner not connected".into();
                    g.status_kind = StatusKind::Error;
                }
                Some(s) => {
                    // arming follows the Safety switch (mock counts as armed, as before)
                    s.arming.allow_hw = allow;
                    s.scanner.c.policy.allow_hw = allow;
                    let last_step = Arc::new(Mutex::new(String::from("roll startup")));
                    let last_step_cb = last_step.clone();
                    let mut handle_event = |e: Event| {
                        match &e {
                            Event::Step(msg) => *last_step_cb.lock().unwrap() = msg.clone(),
                            Event::FineStart { frame } => *last_step_cb.lock().unwrap() = format!("Fine scan frame {}", inner.lock().unwrap().frame_tag(*frame)),
                            Event::AfStatus { active: true, frame } => *last_step_cb.lock().unwrap() = format!("Auto-focus frame {}", inner.lock().unwrap().frame_tag(*frame)),
                            _ => {}
                        }
                        let mut frame_ready: Option<u32> = None;
                        let mut rescan_view: Option<u32> = None;
                        let mut rtscan_ready = false;
                        let mut auto_demo_frames: Option<u32> = None;
                        let mut roll_complete_ev: Option<RollCompleteDto> = None;
                        {
                            let mut g = inner.lock().unwrap();
                            match e {
                                Event::Step(msg) => {
                                    if g.roll_stage == RollStageDto::AligningFrame
                                        && (msg.contains("FRAME_DECISION")
                                            || msg.contains("RTSCAN_COMPLETION")
                                            || msg.contains("Whole-roll prescan")
                                            || msg.contains("Prescan frame"))
                                    {
                                        g.roll_stage = RollStageDto::Prescanning;
                                        g.align_prompt = None;
                                        g.align_auto_failed = false;
                                    }
                                    g.status = msg;
                                    g.status_kind = StatusKind::Info;
                                }
                                Event::Warn(msg) => {
                                    log.warn(&msg);
                                    g.status = format!("Warning: {msg}");
                                    g.status_kind = StatusKind::Warn;
                                }
                                Event::FrameAlignRequired { reason, auto_failed } => {
                                    g.insert_prompt = None;
                                    g.roll_stage = RollStageDto::AligningFrame;
                                    g.align_prompt = Some(reason.clone());
                                    g.align_auto_failed = auto_failed;
                                    g.status = reason;
                                    g.status_kind = if auto_failed { StatusKind::Warn } else { StatusKind::Info };
                                }
                                Event::RtScan { .. } => {
                                    rtscan_ready = true;
                                }
                                Event::Prescan { frame, img } => {
                                    g.insert_prompt = None;
                                    g.align_prompt = None;
                                    g.align_auto_failed = false;
                                    g.roll_stage = RollStageDto::Prescanning;
                                    let center_off = if g.cfg.auto_center_frame && !g.cfg.mask.is_xpan() {
                                        img.detect_frame_center_offset_for_film(
                                            g.cfg.mask,
                                            g.cfg.film == FilmType::ColorPos,
                                        )
                                    } else {
                                        (0, 0)
                                    };
                                    let (_, auto_shift) = g.cfg.split_vertical_centering(center_off);
                                    if let Some(slot) = g.frames.iter_mut().find(|s| s.frame == frame) {
                                        slot.img = Some(img);
                                        slot.center_offset_ccd = center_off;
                                        slot.frame_shift = auto_shift;
                                        slot.img_shift_001mm = 0;
                                        slot.state = FrameState::Prescanned;
                                    } else {
                                        let default_fp = cfg.frontier; // as the roll started
                                        g.frames.push(FrameSlotData {
                                            frame,
                                            img: Some(img),
                                            fine_img: None,
                                            sharp: None,
                                            sharp_small: None,
                                            fine_full_dims: None,
                                            adjust: Adjust::default(),
                                            frontier: default_fp,
                                            frame_shift: auto_shift,
                                            img_shift_001mm: 0,
                                            center_offset_ccd: center_off,
                                            state: FrameState::Prescanned,
                                            outputs: vec![],
                                            error: None,
                                        });
                                        g.frames.sort_by_key(|s| s.frame);
                                    }
                                    frame_ready = Some(frame);
                                }
                                Event::RePrescan { frame, img, shift_001mm } => {
                                    let tag = g.frame_tag(frame);
                                    g.represcan_busy = false;
                                    g.represcan_frame = None;
                                    if let Some(slot) = g.frames.iter_mut().find(|s| s.frame == frame) {
                                        slot.img = Some(img);
                                        slot.frame_shift = shift_001mm;
                                        slot.img_shift_001mm = shift_001mm;
                                        if matches!(slot.state, FrameState::Pending | FrameState::Prescanned) {
                                            slot.state = FrameState::Adjusting;
                                        }
                                    }
                                    if g.cfg.film == FilmType::ColorNeg {
                                        let refs: Vec<&Frame10> = g.frames.iter().filter_map(|s| s.img.as_ref()).collect();
                                        g.roll_base = RollBaseDensity::estimate_from_prescans(&refs, Some(&g.cfg.nega_mtx), sp500_core::render::DEFAULT_NEGA_COLOR_BOOST);
                                    }
                                    g.status = format!(
                                        "Frame {tag} positioned to {:+.2} mm",
                                        shift_001mm as f32 * 0.01
                                    );
                                    g.status_kind = StatusKind::Ok;
                                    frame_ready = Some(frame);
                                }
                                Event::RePrescanFailed { frame, error } => {
                                    let tag = g.frame_tag(frame);
                                    g.represcan_busy = false;
                                    g.represcan_frame = None;
                                    g.status = format!("Frame {tag} position shift failed: {error}");
                                    g.status_kind = StatusKind::Warn;
                                }
                                Event::PrescanDone { frames } => {
                                    g.insert_prompt = None;
                                    g.align_prompt = None;
                                    g.align_auto_failed = false;
                                    g.phase = Phase::Adjusting;
                                    g.roll_stage = RollStageDto::Adjusting;
                                    for slot in &mut g.frames {
                                        if slot.state == FrameState::Pending {
                                            slot.state = FrameState::Prescanned;
                                        }
                                    }
                                    if g.cfg.film == FilmType::ColorNeg {
                                        let refs: Vec<&Frame10> = g.frames.iter().filter_map(|s| s.img.as_ref()).collect();
                                        g.roll_base = RollBaseDensity::estimate_from_prescans(&refs, Some(&g.cfg.nega_mtx), sp500_core::render::DEFAULT_NEGA_COLOR_BOOST);
                                    }
                                    let found = if g.frames.is_empty() {
                                        frames as usize
                                    } else {
                                        g.frames.len()
                                    };
                                    g.discovered_frames = Some(found);
                                    let range_desc = match (g.frames.first(), g.frames.last()) {
                                        (Some(lo), Some(hi)) => {
                                            format!("{} → {}", g.frame_tag(hi.frame), g.frame_tag(lo.frame))
                                        }
                                        _ => format!("{found} frames"),
                                    };
                                    g.status = format!(
                                        "Prescan complete — {found} frame(s) found. Adjust in scan order ({range_desc}) and press Enter to confirm."
                                    );
                                    g.status_kind = StatusKind::Ok;
                                    if auto_demo && g.frames.len() >= 3 {
                                        auto_demo_frames = Some(g.frames.len() as u32);
                                    }
                                }
                                Event::Waiting { frame } => {
                                    let tag = g.frame_tag(frame);
                                    g.waiting_for = Some(frame);
                                    let unsaved = g.frames.iter().find(|s| s.frame == frame).and_then(|s| s.error.as_ref());
                                    g.status = match unsaved {
                                        Some(e) => format!("Frame {tag} was not saved ({e}). The scan is kept: fix that, then confirm again."),
                                        None => format!("Scanner waiting for Frame {tag} — confirm with Enter"),
                                    };
                                    g.status_kind = StatusKind::Warn;
                                }
                                Event::FineStart { frame } => {
                                    let tag = g.frame_tag(frame);
                                    if g.waiting_for == Some(frame) {
                                        g.waiting_for = None;
                                    }
                                    g.scanning = Some(frame);
                                    if let Some(slot) = g.frames.iter_mut().find(|s| s.frame == frame) {
                                        slot.state = FrameState::Scanning;
                                    }
                                    g.status = format!("Fine scanning Frame {tag}…");
                                    g.status_kind = StatusKind::Info;
                                }
                                Event::ScanAhead { frame } => {
                                    let tag = g.frame_tag(frame);
                                    g.scanning = Some(frame);
                                    if g.waiting_for == Some(frame) { g.waiting_for = None; }
                                    g.status = format!("Scanning Frame {tag} for a sharp preview. You can edit any frame meanwhile.");
                                    g.status_kind = StatusKind::Info;
                                }
                                Event::RescanView { frame, img, shift_001mm } => {
                                    let g = &mut *g;
                                    if let Some(r) = g.rescan.as_mut().filter(|r| r.show.frame == frame) {
                                        if let Some(slot) = g.frames.iter_mut().find(|s| s.frame == frame) {
                                            r.show.busy = slot.frame_shift != shift_001mm; // nudged again meanwhile
                                            slot.img = Some(img);
                                            slot.img_shift_001mm = shift_001mm;
                                        }
                                        rescan_view = Some(frame);
                                    }
                                }
                                Event::RescanProblem { frame, error } => {
                                    let tag = g.frame_tag(frame);
                                    log.warn(&format!("Rescan of frame {tag}: {error}"));
                                    if let Some(r) = g.rescan.as_mut() {
                                        r.show.busy = false;
                                        r.show.scanning = false;
                                        let kept = if r.show.first { String::new() } else { format!("The old scan of {tag} is kept; ") };
                                        r.show.error = Some(format!("The scanner could not do that ({error}). {kept}try again or cancel."));
                                    }
                                }
                                Event::AllScanned => g.can_eject = true,
                                Event::CarrierFault { error } => {
                                    log.err(format!("Carrier: {error}"));
                                    g.carrier_fault = Some(error);
                                    g.rescan_restore();
                                    g.can_rescan = false;
                                    g.can_eject = false;
                                }
                                Event::RescanClosed => {
                                    g.can_rescan = false;
                                    if std::mem::take(&mut g.can_eject) {
                                        g.ejected_early = true;
                                        g.film_detected = None;
                                        g.status = "Film ejected. The scans are kept, so you can go on editing.".into();
                                        g.status_kind = StatusKind::Ok;
                                    }
                                }
                                Event::SharpPreview { frame, img, small } => {
                                    g.scanning = None;
                                    if g.rescan.as_ref().map_or(false, |r| r.show.frame == frame) {
                                        let again = if g.rescan.take().map_or(false, |r| r.show.first) { "" } else { " again" };
                                        if let Some(slot) = g.frames.iter_mut().find(|s| s.frame == frame) {
                                            slot.state = FrameState::Adjusting;
                                        }
                                        g.status = format!("Frame {} was scanned{again}", g.frame_tag(frame));
                                        g.status_kind = StatusKind::Ok;
                                    }
                                    if let Some(slot) = g.frames.iter_mut().find(|s| s.frame == frame) {
                                        slot.sharp = Some(Arc::new(img));
                                        slot.sharp_small = Some(Arc::new(small));
                                    }
                                    frame_ready = Some(frame);
                                }
                                Event::FrameProblem { frame, state, error } => {
                                    let tag = g.frame_tag(frame);
                                    log.err(format!("Frame {tag}: {error}"));
                                    if g.scanning == Some(frame) { g.scanning = None; }
                                    if let Some(slot) = g.frames.iter_mut().find(|s| s.frame == frame) {
                                        slot.state = state;
                                        slot.error = Some(error);
                                    }
                                }
                                Event::FinePreview { frame, full_w, full_h, w, h, rgb8 } => {
                                    if let Some(slot) = g.frames.iter_mut().find(|s| s.frame == frame) {
                                        slot.fine_img = Some((w, h, rgb8));
                                        slot.fine_full_dims = Some((full_w, full_h));
                                    }
                                    frame_ready = Some(frame);
                                }
                                Event::Saved { frame, path } => {
                                    let path_str = path.display().to_string();
                                    let name = path
                                        .file_name()
                                        .and_then(|s| s.to_str())
                                        .unwrap_or("")
                                        .to_string();
                                    let kind = classify_output(&path).to_string();
                                    if let Some(slot) = g.frames.iter_mut().find(|s| s.frame == frame) {
                                        slot.outputs.push(path_str.clone());
                                    }
                                    g.saved_files.push(SavedFileDto {
                                        frame,
                                        path: path_str,
                                        name,
                                        kind,
                                    });
                                }
                                Event::FrameDone { frame } => {
                                    let tag = g.frame_tag(frame);
                                    if g.scanning == Some(frame) {
                                        g.scanning = None;
                                    }
                                    if let Some(slot) = g.frames.iter_mut().find(|s| s.frame == frame) {
                                        slot.state = FrameState::Done;
                                        slot.error = None;
                                        if slot.fine_img.is_some() {
                                            frame_ready = Some(frame);
                                        }
                                    }
                                    g.status = format!("Frame {tag} fine scan written");
                                    g.status_kind = StatusKind::Ok;
                                }
                                Event::AfStatus { active, frame } => {
                                    let tag = g.frame_tag(frame);
                                    g.af_active = active;
                                    if active {
                                        g.status = format!("Auto-focusing film plane (Frame {tag})…");
                                        g.status_kind = StatusKind::Info;
                                    }
                                }
                                Event::FramePassed { frame } => {
                                    let tag = g.frame_tag(frame);
                                    if g.waiting_for == Some(frame) {
                                        g.waiting_for = None;
                                    }
                                    if let Some(slot) = g.frames.iter_mut().find(|s| s.frame == frame) {
                                        slot.state = FrameState::Skipped;
                                    }
                                    g.status = format!("Frame {tag} skipped (PASS)");
                                    g.status_kind = StatusKind::Info;
                                }
                                Event::Done { saved } => {
                                    g.waiting_for = None;
                                    g.scanning = None;
                                    g.af_active = false;
                                    g.represcan_busy = false;
                                    g.represcan_frame = None;
                                    g.insert_prompt = None;
                                    g.phase = Phase::Finished;
                                    g.roll_stage = RollStageDto::Complete;
                                    let done_date = sp500_core::export::local_date();
                                    let goal_dir = cfg.effective_out_dir(&done_date);
                                    let mut contact_sheet_path: Option<String> = None;
                                    if g.contact_sheet_enabled && saved > 0 {
                                        let cs_cfg = g.contact_sheet_config();
                                        let mut cs_slots: Vec<&FrameSlotData> = g
                                            .frames
                                            .iter()
                                            .filter(|s| !matches!(s.state, FrameState::Passed | FrameState::Skipped) && (s.fine_img.is_some() || s.img.is_some()))
                                            .collect();
                                        cs_slots.sort_by_key(|s| g.frame_number(s.frame));
                                        let mut cs_frames = Vec::with_capacity(cs_slots.len());
                                        for s in cs_slots {
                                            if let Some((fw, fh, ref rgb8)) = s.fine_img {
                                                cs_frames.push(sp500_core::contact_sheet::ContactFrame {
                                                    frame: g.frame_number(s.frame).unwrap_or(s.frame),
                                                    w: fw,
                                                    h: fh,
                                                    rgb8: rgb8.clone(),
                                                    current_orientation: Some(s.frontier.orientation),
                                                });
                                            } else if let Some(ref raw) = s.img {
                                                let active = raw.crop_135_prescan_active();
                                                let mut fp = s.frontier;
                                                fp.orientation = match cfg.mask {
                                                    sp500_core::payload::ScanMask::Full135 | sp500_core::payload::ScanMask::XPan135 => sp500_core::render::Orientation::Rot90Cw,
                                                    sp500_core::payload::ScanMask::Half135 => sp500_core::render::Orientation::Rot0,
                                                };
                                                let rend = sp500_core::export::renderer_for_with_base(cfg.film, s.adjust, fp, g.roll_base).with_nega_mtx(cfg.nega_mtx);
                                                let px16 = sp500_core::render::Renderer::render(&rend, &active);
                                                let (ow, oh) = fp.orientation.output_dims(active.w, active.h);
                                                cs_frames.push(sp500_core::contact_sheet::ContactFrame {
                                                    frame: g.frame_number(s.frame).unwrap_or(s.frame),
                                                    w: ow,
                                                    h: oh,
                                                    rgb8: sp500_core::export::to8(&px16),
                                                    current_orientation: Some(fp.orientation),
                                                });
                                            }
                                        }
                                        let film_type_lbl = match cfg.film {
                                            FilmType::ColorNeg => "C-41",
                                            FilmType::ColorPos => "E-6",
                                            FilmType::BwNeg => "B&W",
                                        };
                                        let cs_meta = sp500_core::contact_sheet::ContactSheetMeta {
                                            order_id: scanflow::format_order_id_digits(cfg.meta.roll_id, cfg.meta.order_id_digits),
                                            roll_name: cfg.resolved_folder_name(&done_date),
                                            request_user: cfg.meta.request_user.clone(),
                                            date: done_date.clone(),
                                            camera: cfg.meta.camera.clone(),
                                            lens: cfg.meta.lens.clone(),
                                            film_stock: cfg.meta.film_stock.clone(),
                                            film_type: film_type_lbl.into(),
                                            author: cfg.meta.author.clone(),
                                            copyright: cfg.meta.copyright.clone(),
                                        };
                                        let dt = sp500_core::export::local_exif_datetime();
                                        let exif = sp500_core::exif::ExifInfo::for_scan(
                                            sp500_core::contact_sheet::SHEET_W as u32,
                                            sp500_core::contact_sheet::SHEET_H as u32,
                                            &cfg.meta.camera,
                                            &cfg.meta.lens,
                                            &cfg.meta.film_stock,
                                            film_type_lbl,
                                            &cs_meta.roll_name,
                                            0,
                                            "Frontier SP500 Contact Sheet",
                                            dt,
                                        )
                                        .with_author(&cfg.meta.author, &cfg.meta.copyright);
                                        match sp500_core::contact_sheet::write_contact_sheets(
                                            &goal_dir,
                                            &cfg.roll,
                                            &cs_frames,
                                            cfg.mask,
                                            &cs_cfg,
                                            &cs_meta,
                                            Some(&exif),
                                        ) {
                                            Ok(paths) => {
                                                for p in paths {
                                                    let path_str = p.display().to_string();
                                                    if contact_sheet_path.is_none() {
                                                        contact_sheet_path = Some(path_str.clone());
                                                    }
                                                    let name = p.file_name().and_then(|s| s.to_str()).unwrap_or("").to_string();
                                                    g.saved_files.push(SavedFileDto {
                                                        frame: 0,
                                                        path: path_str,
                                                        name,
                                                        kind: "contact_sheet".into(),
                                                    });
                                                }
                                            }
                                            Err(err) => {
                                                log.warn(&format!("Contact sheet generation failed: {err}"));
                                            }
                                        }
                                    }
                                    let summary = RollCompleteDto {
                                        roll: cfg.resolved_folder_name(&done_date),
                                        saved,
                                        out_dir: goal_dir.display().to_string(),
                                        file_count: g.saved_files.len(),
                                        ejected: cfg.eject_at_end || g.ejected_early,
                                        contact_sheet_path: contact_sheet_path.clone(),
                                    };
                                    g.last_roll_summary = Some(summary.clone());
                                    roll_complete_ev = Some(summary);
                                    // Roll fully output: advance 4-digit wrapping Order ID (9999 -> 0000),
                                    // sync roll prefix to the new Order ID, clear any one-off override,
                                    // and keep `request_user` + `folder_template` persistent across rolls.
                                    let next_id = scanflow::next_order_id_wrapped_digits(cfg.meta.roll_id, cfg.meta.order_id_digits);
                                    let next_id_str = scanflow::format_order_id_digits(next_id, cfg.meta.order_id_digits);
                                    g.cfg.meta.roll_id = next_id;
                                    g.cfg.roll = next_id_str.clone();
                                    g.cfg.meta.folder_override = None;
                                    let ej_note = if cfg.eject_at_end || g.ejected_early { " · Film ejected" } else { " · Auto-eject off" };
                                    let cs_note = if contact_sheet_path.is_some() { " · Contact sheet saved" } else { "" };
                                    g.status = format!(
                                        "Roll complete — {saved} frame(s) written to {}{cs_note}{ej_note} (next order #{next_id_str} ready)",
                                        goal_dir.display()
                                    );
                                    g.status_kind = StatusKind::Ok;
                                }
                                Event::Failed(msg) => {
                                    log.err(&msg);
                                    g.waiting_for = None;
                                    g.represcan_busy = false;
                                    g.represcan_frame = None;
                                    g.insert_prompt = None;
                                    if let Some(f) = g.scanning.take() {
                                        if let Some(slot) = g.frames.iter_mut().find(|s| s.frame == f) {
                                            slot.state = FrameState::Failed;
                                            slot.error = Some(msg.clone());
                                        }
                                    }
                                    g.phase = Phase::Finished;
                                    g.roll_stage = RollStageDto::Idle;
                                    g.status = format!("Stopped: {msg}");
                                    g.status_kind = StatusKind::Error;
                                }
                            }
                        }
                        // Perform auto-demo confirms outside `inner` lock so `inner` and `sh.0` never nest.
                        if auto_demo_frames.is_some() {
                            let top3: Vec<u32> = {
                                let g = inner.lock().unwrap();
                                g.frames.iter().rev().take(3).map(|s| s.frame).collect()
                            };
                            if top3.len() == 3 {
                                let demo_adj = Adjust::new(3, -2, 1, 2);
                                scanflow::confirm(&sh, top3[0], Adjust::default());
                                scanflow::confirm(&sh, top3[1], Adjust::default());
                                scanflow::mark_adjusting(&sh, top3[2], demo_adj);
                                let mut g = inner.lock().unwrap();
                                if let Some(slot) = g.frames.iter_mut().find(|s| s.frame == top3[0]) {
                                    slot.state = FrameState::Queued;
                                }
                                if let Some(slot) = g.frames.iter_mut().find(|s| s.frame == top3[1]) {
                                    slot.state = FrameState::Queued;
                                }
                                if let Some(slot) = g.frames.iter_mut().find(|s| s.frame == top3[2]) {
                                    slot.adjust = demo_adj;
                                    slot.state = FrameState::Adjusting;
                                }
                            }
                        }
                        if rtscan_ready {
                            let _ = app.emit("sp500:rtscan-frame", true);
                            return;
                        }
                        state_ref.emit_snapshot(&app);
                        if let Some(f) = frame_ready {
                            let _ = app.emit("sp500:prescan-frame", f);
                        }
                        if let Some(f) = rescan_view {
                            let _ = app.emit("sp500:rescan-view", f);
                        }
                        if let Some(summary) = roll_complete_ev {
                            state_ref.save_persistent_settings();
                            let _ = app.emit("sp500:roll-complete", summary);
                        }
                    };

                    // 0.2.10 per-roll order: prepare -> configure -> INSERT FILM -> (film detected) ->
                    // intake prescan -> reverse-order fine scans. The intake prescan is never run before
                    // the film was detected in the insert slot.
                    let res = (|| -> sp500_core::Result<()> {
                        use sp500_core::controller::{Phase as CtlPhase, RollStage};
                        if s.roll_stage == RollStage::IntakePrescanned {
                            // a previous roll finished its intake prescan: start a new roll from configure
                            s.roll_stage = sp500_core::controller::RollStage::Idle;
                        }
                        if s.roll_stage == RollStage::Idle {
                            if s.phase != CtlPhase::Initialized {
                                if s.phase != CtlPhase::Connected {
                                    return Err(sp500_core::Error::Refused("start roll: the scanner is not connected / not ready".into()));
                                }
                                handle_event(Event::Step("Prepare: power on, carrier power-on, initialize (keep NO film in the carrier)".into()));
                                let o = ProbeOptions { allow_hw: true, prescan: false, scan: cfg.clone(), ..Default::default() };
                                let prep = s.prepare(&o, &mut |r| {
                                    log.note(format!("{} {} {}", r.outcome.tag(), r.id, r.title));
                                    let mut g = inner.lock().unwrap();
                                    g.handshake_steps.push(StepResultDto::from(r));
                                    g.status = format!("{}: {}", r.id, r.title);
                                    drop(g);
                                    let _ = app.emit("sp500:step", StepResultDto::from(r));
                                });
                                {
                                    let mut g = inner.lock().unwrap();
                                    g.initialized = prep.initialized;
                                    g.ready_for_prescan = prep.ready_for_prescan;
                                    if let Some(rd) = &prep.readiness {
                                        Self::apply_readiness(&mut g, rd);
                                    }
                                    Self::extract_telemetry_from_scanner(&mut g, &s.scanner);
                                }
                                if !prep.initialized {
                                    return Err(sp500_core::Error::Refused("start roll: prepare did not finish (INITIALIZE)".into()));
                                }
                                if prep.readiness.as_ref().map_or(false, |r| r.carrier_link_error) {
                                    return Err(sp500_core::Error::Refused("start roll: carrier link error (0x14b4). Switch off, re-seat the carrier, switch on with NO film".into()));
                                }
                            }
                            let cr = s.configure(&cfg)?;
                            {
                                let g = inner.lock().unwrap();
                                log.note(format_presets_summary(
                                    &g.format_presets,
                                    &g.active_format_id,
                                    cfg.mask,
                                ));
                            }
                            handle_event(Event::Step(format!("Configured: {} (applied on the PC, nothing sent)", cr.settings.join(", "))));
                            if (!s.film_mode_synced || s.active_film != cfg.film || s.active_mask != cfg.mask)
                                && allow
                            {
                                if let Err(e) = s.apply_film_mode(cfg.mask, cfg.film) {
                                    handle_event(Event::Warn(format!(
                                        "Could not sync film mode {} (WRT_MODE 0x3130): {e}. Eject and reinsert film to latch Slide/B&W mode.",
                                        cfg.film.label()
                                    )));
                                }
                            }
                            let desired_feed = cfg.afc_feed;
                            let desired_fixed_feed = if cfg.mask.is_xpan() {
                                false
                            } else {
                                cfg.fixed_feed_mode
                            };
                            if (s.active_afc_feed != desired_feed || s.active_fixed_feed != desired_fixed_feed)
                                && s.film_present_now().is_none()
                                && allow
                            {
                                let _ = s.apply_afc_feed(
                                    desired_feed.0,
                                    desired_feed.1,
                                    desired_fixed_feed,
                                );
                            }
                        }
                        if s.roll_stage != RollStage::FilmIn && s.roll_stage != RollStage::IntakePrescanned {
                            // 0.3.9: If film was already inserted while idle on Stage 2 (enabling the
                            // Start button / 10 s auto-start), accept it immediately and start prescan!
                            let fi = if let Some(already) = s.accept_present_film()? {
                                already
                            } else {
                                let inner2 = inner.clone();
                                let app2 = app.clone();
                                let st2 = state_ref.clone();
                                s.film_confirm = film_confirm.clone();
                                s.await_film_insert(insert_timeout_ms, &mut |m| {
                                    let mut g = inner2.lock().unwrap();
                                    g.roll_stage = RollStageDto::WaitingForFilm;
                                    g.insert_prompt = Some(format!("{m} — waiting indefinitely (click Cancel to abort)"));
                                    g.status = format!("{m}");
                                    g.status_kind = StatusKind::Warn;
                                    drop(g);
                                    st2.emit_snapshot(&app2);
                                })?
                            };
                            {
                                let mut g = inner.lock().unwrap();
                                g.film_detected = Some(fi.detected_by);
                                g.insert_prompt = None;
                                g.roll_stage = RollStageDto::FilmIn;
                                g.status = "Film detected — starting low-res intake prescan…".into();
                                g.status_kind = StatusKind::Ok;
                            }
                            state_ref.emit_snapshot(&app);
                        }
                        if s.roll_stage == RollStage::IntakePrescanned { Ok(()) } else { s.intake_prescan_with_align(&cfg, &sh, Some(&frame_align), &mut handle_event) }
                    })();
                    // Pull fresh telemetry (Unit ID file uploaded during INITIALIZE + carrier state)
                    {
                        let mut g = inner.lock().unwrap();
                        Self::extract_telemetry_from_scanner(&mut g, &s.scanner);
                    }
                    state_ref.emit_snapshot(&app);

                    let cancelled_before_fine = sh.0.lock().unwrap().cancel;
                    let res = if cancelled_before_fine {
                        if s.scanner.active_carrier_fault().is_some() || s.scanner.carrier_link_error_seen() {
                            Err(sp500_core::Error::Refused(
                                "Cancelled — film carrier fault active; remove carrier tray to extract film.".into(),
                            ))
                        } else {
                            let mut ej_err: Option<sp500_core::Error> = None;
                            if s.arming.allow_hw && s.film_present_now().is_some() {
                                handle_event(Event::Step("Cancelling — ejecting remaining film (FILMEJECT 0x3119)…".into()));
                                if let Err(e) = s.eject() {
                                    if s.scanner.active_carrier_fault().is_some() {
                                        ej_err = Some(e);
                                    } else {
                                        handle_event(Event::Warn(format!("Cancel eject warning: {e:?}")));
                                    }
                                }
                                s.roll_stage = sp500_core::controller::RollStage::Idle;
                            }
                            match ej_err {
                                Some(e) => Err(e),
                                None => {
                                    handle_event(Event::Warn("Cancelled — remaining film ejected".into()));
                                    Ok(0)
                                }
                            }
                        }
                    } else {
                        res.and_then(|_| s.fine_worker(&cfg, &sh, &mut handle_event))
                    };
                    {
                        let mut g = inner.lock().unwrap();
                        g.af_active = false;
                        Self::extract_telemetry_from_scanner(&mut g, &s.scanner);
                        if res.is_err() && (g.film_jam_locked || g.carrier_link_error) {
                            s.carrier_recovery_required = true;
                            s.roll_stage = sp500_core::controller::RollStage::Idle;
                        }
                    }
                    if let Err(e) = res {
                        let msg = if matches!(e, sp500_core::Error::Timeout) {
                            let step = last_step.lock().unwrap().clone();
                            format!("Timeout during: {step}")
                        } else {
                            format!("{e:?}")
                        };
                        log.err(format!("scan stopped: {msg}"));
                        handle_event(Event::Failed(msg));
                        let mut g = inner.lock().unwrap();
                        if g.film_jam_locked || g.carrier_link_error {
                            g.status = "Film stuck or carrier fault — remove the carrier tray, gently extract any film, reinstall empty, and confirm recovery before starting the next roll.".into();
                            g.status_kind = StatusKind::Error;
                        }
                    }
                    s.scanner.c.policy.allow_hw = false;
                    s.arming.allow_hw = false;
                }
            }
            {
                let mut g = inner.lock().unwrap();
                if matches!(g.phase, Phase::Prescanning | Phase::Adjusting) {
                    g.phase = Phase::Finished;
                }
                g.can_rescan = false;
                g.can_eject = false;
                g.carrier_fault = None; // from here on `carrier_recovery_stage` tells it
                g.rescan_restore();
                g.busy = false;
            }
            state_ref.emit_snapshot(&app);
        });
    }

    /// Power on + carrier power-on + INITIALIZE (S7a, S7a2, S7b, S7c) and then a read-only watch of
    /// `watch_ms` (S7w), through `ScannerController::prepare`: the desktop equivalent of
    /// `sp500-probe probe --listen 5 --allow-hw --watch N`. Needs the Safety switch "Allow hardware
    /// commands" (mock counts as armed, like start_roll). Appends the S7 steps to `handshake_steps`.
    pub fn spawn_prepare(&self, app: AppHandle, watch_ms: u32) {
        let (cfg, allow) = {
            let mut g = self.inner.lock().unwrap();
            if g.busy || !g.connected {
                return;
            }
            let allow = g.allow_hw || g.backend == BackendKind::Mock;
            if !allow {
                g.status = "Hardware commands are locked. Arm “Allow hardware commands” in Safety before powering on.".into();
                g.status_kind = StatusKind::Warn;
                drop(g);
                self.emit_snapshot(&app);
                return;
            }
            let mut cfg = g.cfg.clone();
            if g.backend == BackendKind::Mock {
                cfg.settle_ms = 350;
                cfg.film_wait_ms = 1200;
            }
            g.busy = true;
            g.roll_stage = RollStageDto::Preparing;
            g.status = "Power on + carrier power-on + initialize…".into();
            g.status_kind = StatusKind::Info;
            (cfg, allow)
        };
        self.emit_snapshot(&app);

        let dev = self.dev.clone();
        let log = self.log.clone();
        let inner = self.inner.clone();
        let state_ref = self.clone();

        std::thread::spawn(move || {
            let mut guard = dev.lock().unwrap();
            match guard.as_mut() {
                None => {
                    let mut g = inner.lock().unwrap();
                    g.status = "Stopped: scanner not connected".into();
                    g.status_kind = StatusKind::Error;
                }
                Some(s) => {
                    s.arming.allow_hw = allow;
                    s.scanner.c.policy.allow_hw = allow;
                    let o = ProbeOptions {
                        allow_hw: true,
                        prescan: false,
                        scan: cfg,
                        watch_ms,
                        ..Default::default()
                    };
                    let rep = s.prepare(&o, &mut |r| {
                        log.note(format!("{} {} {}", r.outcome.tag(), r.id, r.title));
                        let mut g = inner.lock().unwrap();
                        g.handshake_steps.push(StepResultDto::from(r));
                        g.status = format!("{}: {}", r.id, r.title);
                        drop(g);
                        let _ = app.emit("sp500:step", StepResultDto::from(r));
                    });
                    s.scanner.c.policy.allow_hw = false;
                    s.arming.allow_hw = false;
                    let mut emit_ready = false;
                    {
                        let mut g = inner.lock().unwrap();
                        g.roll_stage = RollStageDto::Idle;
                        g.initialized = rep.initialized;
                        g.ready_for_prescan = rep.ready_for_prescan;
                        Self::extract_telemetry_from_scanner(&mut g, &s.scanner);
                        if let Some(rd) = &rep.readiness {
                            Self::apply_readiness(&mut g, rd);
                        }
                        if let Some(w) = rep.step("S7w") {
                            g.watch_lines = w.detail.lines().map(|l| l.to_string()).collect();
                        }
                        let summary = rep
                            .steps
                            .iter()
                            .map(|r| format!("{}:{}", r.id, r.outcome.tag()))
                            .collect::<Vec<_>>()
                            .join(" ");
                        let link_err = rep.readiness.as_ref().map_or(false, |r| r.carrier_link_error)
                            || g.carrier_link_error;
                        if link_err {
                            g.status = format!("Carrier link error (0x14b4): switch the scanner off, re-seat the carrier until it latches, switch on, reconnect ({summary})");
                            g.status_kind = StatusKind::Error;
                        } else if !rep.initialized {
                            let why = rep
                                .steps
                                .iter()
                                .find(|r| r.outcome == Outcome::Skipped || r.outcome == Outcome::Failed)
                                .map(|r| format!("{} {}", r.id, r.detail.lines().next().unwrap_or("")))
                                .unwrap_or_default();
                            g.status = format!("Not initialised: {why} ({summary})");
                            g.status_kind = StatusKind::Warn;
                        } else if rep.ready_for_prescan {
                            emit_ready = true;
                            g.status = format!("Initialised — carrier ready for roll setup ({summary})");
                            g.status_kind = StatusKind::Ok;
                        } else {
                            emit_ready = true;
                            g.status = format!("Initialised — ready for roll setup ({summary})");
                            g.status_kind = StatusKind::Ok;
                        }
                    }
                    if emit_ready {
                        let _ = app.emit(
                            "sp500:backend-ready",
                            serde_json::json!({
                                "initialized": rep.initialized,
                                "ready_for_prescan": rep.ready_for_prescan,
                            }),
                        );
                        state_ref.ensure_idle_film_monitor(app.clone());
                    }
                }
            }
            {
                let mut g = inner.lock().unwrap();
                g.busy = false;
            }
            state_ref.emit_snapshot(&app);
        });
    }

    /// Manually send `FILMEJECT 0x3119` to eject a strip still sitting in the film carrier.
    pub fn spawn_eject(&self, app: AppHandle) {
        let allow = {
            let mut g = self.inner.lock().unwrap();
            if g.busy || !g.connected || !g.initialized {
                return;
            }
            if g.film_jam_locked {
                g.status = "Film is jammed in the carrier — do NOT motor-eject. Pull out the entire film carrier tray and gently remove the film by hand.".into();
                g.status_kind = StatusKind::Error;
                drop(g);
                self.emit_snapshot(&app);
                return;
            }
            let allow = g.allow_hw || g.backend == BackendKind::Mock;
            if !allow {
                g.status = "Hardware commands are locked. Arm “Allow hardware commands” in Safety to eject film.".into();
                g.status_kind = StatusKind::Warn;
                drop(g);
                self.emit_snapshot(&app);
                return;
            }
            g.busy = true;
            g.status = "Ejecting film (FILMEJECT 0x3119)…".into();
            g.status_kind = StatusKind::Info;
            allow
        };
        self.emit_snapshot(&app);

        let dev = self.dev.clone();
        let log = self.log.clone();
        let inner = self.inner.clone();
        let state_ref = self.clone();
        std::thread::spawn(move || {
            let mut guard = dev.lock().unwrap();
            if let Some(s) = guard.as_mut() {
                s.arming.allow_hw = allow;
                s.scanner.c.policy.allow_hw = allow;
                let r = s.eject();
                s.scanner.c.policy.allow_hw = false;
                s.arming.allow_hw = false;
                let mut g = inner.lock().unwrap();
                Self::extract_telemetry_from_scanner(&mut g, &s.scanner);
                match r {
                    Ok(_) => {
                        g.film_detected = None;
                        if let Some(sum) = g.last_roll_summary.as_mut() {
                            sum.ejected = true;
                        }
                        g.status = "Film ejected (FILMEJECT 0x3119 OK)".into();
                        g.status_kind = StatusKind::Ok;
                    }
                    Err(e) => {
                        log.err(format!("eject failed: {e:?}"));
                        g.status = format!("Eject failed: {e:?}");
                        g.status_kind = StatusKind::Error;
                    }
                }
            }
            {
                let mut g = inner.lock().unwrap();
                g.busy = false;
            }
            state_ref.emit_snapshot(&app);
        });
    }

    /// Run white calibration (`SCANNERCORRECT 0x311a`, mode 1) on demand while the carrier is empty.
    pub fn spawn_calibrate(&self, app: AppHandle) {
        let allow = {
            let mut g = self.inner.lock().unwrap();
            if g.busy || !g.connected || !g.initialized {
                return;
            }
            if matches!(
                compute_carrier_recovery_stage(&g),
                CarrierRecoveryStage::FilmStuck
                    | CarrierRecoveryStage::CarrierRemoved
                    | CarrierRecoveryStage::Syncing
            ) {
                g.status = "Remove the film carrier tray, extract any film, and reinstall it empty before calibrating.".into();
                g.status_kind = StatusKind::Error;
                drop(g);
                self.emit_snapshot(&app);
                return;
            }
            let allow = g.allow_hw || g.backend == BackendKind::Mock;
            if !allow {
                g.status = "Hardware commands are locked. Arm “Allow hardware commands” in Safety to calibrate.".into();
                g.status_kind = StatusKind::Warn;
                drop(g);
                self.emit_snapshot(&app);
                return;
            }
            if let Some(film) = &g.film_detected {
                g.status = format!("Remove film before calibrating ({film} detected). Eject film first.");
                g.status_kind = StatusKind::Warn;
                drop(g);
                self.emit_snapshot(&app);
                return;
            }
            g.busy = true;
            g.status = "Running white calibration (SCANNERCORRECT 0x311a) — keep carrier empty…".into();
            g.status_kind = StatusKind::Info;
            allow
        };
        self.emit_snapshot(&app);

        let dev = self.dev.clone();
        let log = self.log.clone();
        let inner = self.inner.clone();
        let state_ref = self.clone();
        std::thread::spawn(move || {
            let mut guard = dev.lock().unwrap();
            if let Some(s) = guard.as_mut() {
                s.arming.allow_hw = allow;
                s.scanner.c.policy.allow_hw = allow;
                let r = s.calibrate();
                s.scanner.c.policy.allow_hw = false;
                s.arming.allow_hw = false;
                let mut g = inner.lock().unwrap();
                Self::extract_telemetry_from_scanner(&mut g, &s.scanner);
                match r {
                    Ok(_) => {
                        g.calibrated_this_session = true;
                        g.calib_requested = false;
                        g.active_mask = s.active_mask;
                        g.cfg.mask = s.active_mask;
                        g.carrier_needs_reidentify = false;
                        g.status = format!(
                            "White calibration ({}, SCANNERCORRECT 0x311a mode {}) completed cleanly.",
                            s.active_mask.label(),
                            s.active_mask.calibrate_mode()
                        );
                        g.status_kind = StatusKind::Ok;
                    }
                    Err(e) => {
                        log.err(format!("calibration failed: {e:?}"));
                        g.status = format!("White calibration failed: {e:?}");
                        g.status_kind = StatusKind::Error;
                    }
                }
            }
            {
                let mut g = inner.lock().unwrap();
                g.busy = false;
            }
            state_ref.emit_snapshot(&app);
        });
    }

    /// Synchronize `WRT_MODE (0x3130)` with the selected mask & film type (`1=CN, 2=CR/Slide, 3=BW`)
    /// while idle on Stage 2 (before film insertion) so the NC100AY carrier switches border detection
    /// (`Cy_Z35ModeInf.FlmKnd`) prior to strip intake.
    pub fn spawn_sync_film_mode(
        &self,
        app: AppHandle,
        mask: sp500_core::payload::ScanMask,
        film: FilmType,
    ) {
        let allow = {
            let g = self.inner.lock().unwrap();
            if g.busy
                || !g.connected
                || !g.initialized
                || matches!(g.phase, Phase::Prescanning | Phase::Adjusting)
                || g.carrier_link_error
            {
                return;
            }
            let allow = g.allow_hw || g.backend == BackendKind::Mock;
            if !allow {
                return;
            }
            allow
        };
        let dev = self.dev.clone();
        let log = self.log.clone();
        let inner = self.inner.clone();
        let state_ref = self.clone();
        std::thread::spawn(move || {
            let mut guard = dev.lock().unwrap();
            if let Some(s) = guard.as_mut() {
                let busy_now = {
                    let g = inner.lock().unwrap();
                    g.busy
                        || !g.connected
                        || !g.initialized
                        || matches!(g.phase, Phase::Prescanning | Phase::Adjusting)
                };
                if busy_now {
                    return;
                }
                s.arming.allow_hw = allow;
                s.scanner.c.policy.allow_hw = allow;
                let res = s.apply_film_mode(mask, film);
                s.scanner.c.policy.allow_hw = false;
                s.arming.allow_hw = false;
                match res {
                    Ok(()) => {
                        log.note(format!(
                            "WRT_MODE synced for film mode {} (mask={}, film_present={})",
                            film.label(),
                            mask.code(),
                            s.film_present_now().is_some()
                        ));
                    }
                    Err(e) => {
                        let msg = if s.film_present_now().is_some() {
                            format!("Film mode sync refused while film is inserted ({e}). Eject and reinsert strip for {} mode.", film.label())
                        } else {
                            format!("Film mode sync failed: {e}")
                        };
                        log.err(format!("apply_film_mode failed: {e:?}"));
                        let mut g = inner.lock().unwrap();
                        g.status = msg;
                        g.status_kind = StatusKind::Warn;
                        drop(g);
                        state_ref.emit_snapshot(&app);
                    }
                }
            }
        });
    }

    /// Push updated `CY_AFC_FEED (0x3440)` and `WRT_MODE (0x3130 +0x08 FrmDtc135)` to the
    /// carrier while idle so frame pitch / advance mode changes take effect immediately without
    /// waiting for a cold reboot.
    pub fn spawn_sync_afc_feed(
        &self,
        app: AppHandle,
        full: u16,
        half: u16,
        fixed_feed: bool,
    ) {
        let allow = {
            let g = self.inner.lock().unwrap();
            if g.busy
                || !g.connected
                || !g.initialized
                || matches!(g.phase, Phase::Prescanning | Phase::Adjusting)
                || g.carrier_link_error
            {
                return;
            }
            g.allow_hw || g.backend == BackendKind::Mock
        };
        if !allow {
            return;
        }
        let dev = self.dev.clone();
        let log = self.log.clone();
        let inner = self.inner.clone();
        let state_ref = self.clone();
        std::thread::spawn(move || {
            let mut guard = dev.lock().unwrap();
            if let Some(s) = guard.as_mut() {
                let busy_now = {
                    let g = inner.lock().unwrap();
                    g.busy
                        || !g.connected
                        || !g.initialized
                        || matches!(g.phase, Phase::Prescanning | Phase::Adjusting)
                };
                if busy_now || s.film_present_now().is_some() {
                    return;
                }
                s.arming.allow_hw = allow;
                s.scanner.c.policy.allow_hw = allow;
                let res = s.apply_afc_feed(full, half, fixed_feed);
                s.scanner.c.policy.allow_hw = false;
                s.arming.allow_hw = false;
                match res {
                    Ok(()) => {
                        log.note(format!(
                            "CY_AFC_FEED synced live: 135F={full} ({:.2}mm) 135H={half} ({:.2}mm) fixed_feed={fixed_feed}",
                            full as f32 * 0.01,
                            half as f32 * 0.01
                        ));
                    }
                    Err(e) => {
                        log.err(format!("apply_afc_feed failed: {e:?}"));
                        let mut g = inner.lock().unwrap();
                        g.status = format!("Carrier feed pitch sync failed: {e}");
                        g.status_kind = StatusKind::Error;
                        drop(g);
                        state_ref.emit_snapshot(&app);
                    }
                }
            }
        });
    }

    /// Switch the 135 scanning mask (`Full135` <-> `Half135`) on Stage 2 (before scanning) and
    /// optionally run mask verification + white calibration (`0x3130` -> `0xb38a` -> `0x311a` mode 1/3).
    pub fn spawn_apply_mask(
        &self,
        app: AppHandle,
        mask: sp500_core::payload::ScanMask,
        calibrate: bool,
    ) {
        let allow = {
            let mut g = self.inner.lock().unwrap();
            if g.busy || !g.connected || !g.initialized {
                return;
            }
            if matches!(g.phase, Phase::Prescanning | Phase::Adjusting) {
                g.status = "Cannot change scanning mask while a roll is active.".into();
                g.status_kind = StatusKind::Warn;
                drop(g);
                self.emit_snapshot(&app);
                return;
            }
            if matches!(
                compute_carrier_recovery_stage(&g),
                CarrierRecoveryStage::FilmStuck
                    | CarrierRecoveryStage::CarrierRemoved
                    | CarrierRecoveryStage::Syncing
            ) {
                g.status = "Complete carrier recovery (remove, clear film, reinstall empty) before switching scanning mask.".into();
                g.status_kind = StatusKind::Error;
                drop(g);
                self.emit_snapshot(&app);
                return;
            }
            let allow = g.allow_hw || g.backend == BackendKind::Mock;
            if !allow {
                g.status = "Hardware commands are locked. Arm “Allow hardware commands” in Safety to switch mask.".into();
                g.status_kind = StatusKind::Warn;
                drop(g);
                self.emit_snapshot(&app);
                return;
            }
            if calibrate && g.film_detected.is_some() {
                g.status = "Remove film from the carrier before calibrating the new mask.".into();
                g.status_kind = StatusKind::Warn;
                drop(g);
                self.emit_snapshot(&app);
                return;
            }
            g.busy = true;
            g.status = if calibrate {
                format!(
                    "Switching mask to {} & running calibration (0x3130 -> 0xb38a -> 0x311a mode {}) — keep carrier empty…",
                    mask.label(),
                    mask.calibrate_mode()
                )
            } else {
                format!("Switching scanning mask to {} (0x3130 -> 0xb38a)…", mask.label())
            };
            g.status_kind = StatusKind::Info;
            allow
        };
        self.emit_snapshot(&app);

        let dev = self.dev.clone();
        let log = self.log.clone();
        let inner = self.inner.clone();
        let state_ref = self.clone();
        std::thread::spawn(move || {
            let mut guard = dev.lock().unwrap();
            if let Some(s) = guard.as_mut() {
                let (user_feed, user_fixed) = {
                    let g = inner.lock().unwrap();
                    (g.cfg.afc_feed, g.cfg.fixed_feed_mode)
                };
                s.arming.allow_hw = allow;
                s.scanner.c.policy.allow_hw = allow;
                let r = s.apply_mask_and_calibrate(mask, calibrate);
                if r.is_ok() && !mask.is_xpan() && s.film_present_now().is_none()
                    && (s.active_afc_feed != user_feed || s.active_fixed_feed != user_fixed)
                {
                    let _ = s.apply_afc_feed(user_feed.0, user_feed.1, user_fixed);
                }
                s.scanner.c.policy.allow_hw = false;
                s.arming.allow_hw = false;
                let mut g = inner.lock().unwrap();
                Self::extract_telemetry_from_scanner(&mut g, &s.scanner);
                match r {
                    Ok(()) => {
                        g.active_mask = mask;
                        g.cfg.mask = mask;
                        if calibrate {
                            g.calibrated_this_session = true;
                            g.calib_requested = false;
                        }
                        g.carrier_needs_reidentify = false;
                        g.status = if calibrate {
                            format!("{} mask active & calibrated — ready to insert film.", mask.label())
                        } else {
                            format!("{} mask selected — run calibration if you swapped the physical mask.", mask.label())
                        };
                        g.status_kind = StatusKind::Ok;
                    }
                    Err(e) => {
                        log.err(format!("apply_mask_and_calibrate failed: {e:?}"));
                        g.status = format!("Mask switch failed: {e}");
                        g.status_kind = StatusKind::Error;
                    }
                }
            }
            {
                let mut g = inner.lock().unwrap();
                g.busy = false;
            }
            state_ref.emit_snapshot(&app);
        });
    }

    /// Wait for a removed/jammed carrier to be reinstalled (servicing autonomous `0x3128` uploads),
    /// then re-identify the carrier and calibrate for `mask` (`0x3130` -> `0xb38a` -> `0x311a` mode 1/3).
    pub fn spawn_reidentify_carrier(
        &self,
        app: AppHandle,
        mask: sp500_core::payload::ScanMask,
        calibrate: bool,
    ) {
        let allow = {
            let mut g = self.inner.lock().unwrap();
            if g.busy || !g.connected || !g.initialized {
                return;
            }
            if compute_carrier_recovery_stage(&g) == CarrierRecoveryStage::FilmStuck
                || (g.film_jam_locked && !g.carrier_removed_seen)
            {
                g.status = "Remove the film carrier tray and extract all stuck film first, then reinstall the empty carrier before confirming.".into();
                g.status_kind = StatusKind::Error;
                drop(g);
                self.emit_snapshot(&app);
                return;
            }
            let allow = g.allow_hw || g.backend == BackendKind::Mock;
            if !allow {
                g.status = "Hardware commands are locked. Arm “Allow hardware commands” in Safety to re-identify carrier.".into();
                g.status_kind = StatusKind::Warn;
                drop(g);
                self.emit_snapshot(&app);
                return;
            }
            g.busy = true;
            g.status = format!(
                "Re-identifying carrier for {} (waiting for carrier ready & servicing uploads)…",
                mask.label()
            );
            g.status_kind = StatusKind::Info;
            allow
        };
        self.emit_snapshot(&app);

        let dev = self.dev.clone();
        let log = self.log.clone();
        let inner = self.inner.clone();
        let state_ref = self.clone();
        std::thread::spawn(move || {
            let mut guard = dev.lock().unwrap();
            if let Some(s) = guard.as_mut() {
                s.arming.allow_hw = allow;
                s.scanner.c.policy.allow_hw = allow;
                let mut prompt_cb = |msg: &str| {
                    let mut g = inner.lock().unwrap();
                    g.status = msg.to_string();
                    g.status_kind = StatusKind::Warn;
                    drop(g);
                    state_ref.emit_snapshot(&app);
                };
                let r = s.reidentify_carrier(mask, calibrate, 90_000, &mut prompt_cb);
                s.scanner.c.policy.allow_hw = false;
                s.arming.allow_hw = false;
                let mut g = inner.lock().unwrap();
                Self::extract_telemetry_from_scanner(&mut g, &s.scanner);
                match r {
                    Ok(rd) => {
                        Self::apply_readiness(&mut g, &rd);
                        g.active_errors.clear();
                        g.carrier_link_error = false;
                        g.film_jam_locked = false;
                        g.carrier_removed_seen = false;
                        g.film_detected = None;
                        g.active_mask = mask;
                        g.cfg.mask = mask;
                        g.carrier_needs_reidentify = false;
                        g.ready_for_prescan = rd.ready_for_prescan();
                        if calibrate {
                            g.calibrated_this_session = true;
                            g.calib_requested = false;
                        }
                        if g.phase == Phase::Finished && g.last_roll_summary.is_none() {
                            g.frames.clear();
                            g.phase = Phase::Idle;
                            g.roll_stage = RollStageDto::Idle;
                        }
                        g.status = format!(
                            "Carrier confirmed normal & ready for {} — you may insert film for the next roll.",
                            mask.label()
                        );
                        g.status_kind = StatusKind::Ok;
                    }
                    Err(e) => {
                        log.err(format!("reidentify_carrier failed: {e:?}"));
                        g.status = format!("Carrier re-identification failed: {e}");
                        g.status_kind = StatusKind::Error;
                    }
                }
            }
            {
                let mut g = inner.lock().unwrap();
                g.busy = false;
            }
            state_ref.emit_snapshot(&app);
        });
    }

    pub fn spawn_watch(&self, app: AppHandle, duration_ms: u32) {
        {
            let mut g = self.inner.lock().unwrap();
            if g.busy || !g.connected {
                return;
            }
            g.busy = true;
            g.status = format!(
                "Read-only diagnostic watch ({:.1} s)…",
                duration_ms as f32 / 1000.0
            );
            g.status_kind = StatusKind::Info;
        }
        self.emit_snapshot(&app);

        let dev = self.dev.clone();
        let inner = self.inner.clone();
        let state_ref = self.clone();

        std::thread::spawn(move || {
            let mut guard = dev.lock().unwrap();
            if let Some(s) = guard.as_mut() {
                match s.watch(duration_ms) {
                    Ok((lines, rd)) => {
                        let mut g = inner.lock().unwrap();
                        Self::apply_readiness(&mut g, &rd);
                        Self::extract_telemetry_from_scanner(&mut g, &s.scanner);
                        g.watch_lines = lines;
                        g.status = format!("Diagnostic watch complete: {}", rd.summary());
                        g.status_kind = if rd.carrier_link_error {
                            StatusKind::Error
                        } else if rd.ready_for_prescan() {
                            StatusKind::Ok
                        } else {
                            StatusKind::Warn
                        };
                    }
                    Err(e) => {
                        let mut g = inner.lock().unwrap();
                        g.status = format!("Diagnostic watch error: {e:?}");
                        g.status_kind = StatusKind::Error;
                    }
                }
            }
            {
                let mut g = inner.lock().unwrap();
                g.busy = false;
            }
            state_ref.emit_snapshot(&app);
        });
    }

    /// Cleanly exit the desktop app. When `power_off_scanner` is true and an SP500 session is
    /// connected and initialized (with `allow_hw` armed), cancels any active roll, ejects loaded
    /// film if needed, sends `SK_B389 0xb389` + `POFFCHK 0x3103` to switch off the SP500 sensor
    /// and LED lamp cleanly, releases the USB handle, and exits the process.
    pub fn spawn_exit(&self, app: AppHandle, power_off_scanner: bool) {
        self.exiting.store(true, std::sync::atomic::Ordering::SeqCst);
        let (allow, sh) = {
            let mut g = self.inner.lock().unwrap();
            let sh = g.shared.clone();
            g.busy = true;
            g.status = if power_off_scanner && g.connected && g.initialized {
                "Powering off SP500 sensor & exiting…".into()
            } else {
                "Closing scanner link & exiting…".into()
            };
            g.status_kind = StatusKind::Info;
            (g.backend == BackendKind::Mock || g.allow_hw, sh)
        };
        if let Some(sh) = sh {
            scanflow::request_cancel(&sh);
        }
        scanflow::align_cancel(&self.frame_align);
        self.emit_snapshot(&app);

        let dev = self.dev.clone();
        let log = self.log.clone();
        let inner = self.inner.clone();

        std::thread::spawn(move || {
            log.note(format!(
                "DESKTOP exit_app: requested (power_off_scanner={power_off_scanner}, allow_hw={allow})"
            ));
            let mut guard = dev.lock().unwrap();
            if power_off_scanner && allow {
                if let Some(s) = guard.as_mut() {
                    if matches!(
                        s.phase,
                        sp500_core::controller::Phase::Initialized | sp500_core::controller::Phase::Powered
                    ) {
                        s.arming.allow_hw = true;
                        s.scanner.c.policy.allow_hw = true;
                        match s.shutdown(true) {
                            Ok(_) => log.note("DESKTOP exit_app: SP500 sensor & carrier powered off cleanly (0xb389 -> 0x3103)"),
                            Err(e) => log.note(format!("DESKTOP exit_app: scanner shutdown returned {e:?} (continuing exit)")),
                        }
                        s.scanner.c.policy.allow_hw = false;
                        s.arming.allow_hw = false;
                    }
                }
            }
            // Drop USB handle before process exit so Windows WinUSB / macOS IOKit releases interface 0 cleanly
            *guard = None;
            drop(guard);
            {
                let mut g = inner.lock().unwrap();
                g.connected = false;
                g.initialized = false;
                g.busy = false;
            }
            log.note("DESKTOP exit_app: USB released; exiting application");
            app.exit(0);
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    /// Regression test: `scanflow::fine_worker` invokes the event callback while holding `sh.0`
    /// (`Event::Waiting`). Calling `AppState::snapshot()` inside the event callback and
    /// confirming frames from another thread must never deadlock.
    #[test]
    fn reversed_roll_shows_flipped_numbers_once_counted_and_ignores_a_change_mid_roll() {
        let state = AppState::new();
        let mut g = state.inner.lock().unwrap();
        assert_eq!((g.frame_number(3), g.frame_tag(3)), (Some(3), "F03".into()));
        g.roll_reversed = true;
        assert_eq!((g.frame_number(3), g.frame_tag(3)), (None, "F--".into()), "still counting");
        g.discovered_frames = Some(24);
        assert_eq!((g.frame_tag(24), g.frame_tag(1)), ("F01".into(), "F24".into()));
        g.cfg.reverse_order = false; // for the next roll
        assert_eq!(g.frame_tag(24), "F01");
    }

    #[test]
    fn imported_unit_profile_is_checked_saved_and_used_for_colour() {
        let dir = std::env::temp_dir().join(format!("sp500-desktop-units-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let st = AppState::new();
        let mut g = st.inner.lock().unwrap();
        g.cfg.unit_dir = Some(dir.clone());
        let bytes = sp500_core::idfile::synthetic();
        let file = IdFile::decode(&bytes).unwrap();

        g.busy = true;
        assert!(g.import_unit_file(&bytes).is_err(), "not during a roll");
        g.busy = false;
        assert!(g.import_unit_file(b"something else").is_err());
        let mut other = UnitIdDto::from(&file);
        other.serial = 7;
        g.unit_id = Some(other);
        assert!(g.import_unit_file(&bytes).is_err(), "another scanner is connected");
        assert!(!dir.exists(), "refused imports write nothing");

        g.unit_id = Some(UnitIdDto::from(&file));
        g.import_unit_file(&bytes).unwrap();
        assert_eq!(Some(g.cfg.nega_mtx), file.nega_matrix());
        assert!(g.unit_profile.as_ref().unwrap().changes.is_empty());

        // the scanner later reports a blank setup date
        let mut blank = bytes.clone();
        blank[0x1c..0x20].fill(0);
        g.apply_unit_profile(file.serial, Some(&IdFile::decode(&blank).unwrap()));
        let changes = &g.unit_profile.as_ref().unwrap().changes;
        assert!(changes.len() == 1 && changes[0].starts_with("SetDate"), "{changes:?}");

        // an unknown scanner goes back to the generic colour matrix
        g.apply_unit_profile(1, None);
        assert!(g.unit_profile.is_none());
        assert_eq!(g.cfg.nega_mtx, sp500_core::render::SP500_NEGA_MTX);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn snapshot_inside_waiting_callback_never_deadlocks() {
        let state = AppState::new();
        let out_dir = std::env::temp_dir().join(format!(
            "sp500-desktop-deadlock-test-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&out_dir);

        let cfg = QuickScanConfig {
            out_dir: out_dir.clone(),
            frames: 3,
            settle_ms: 50,
            film_wait_ms: 200,
            ..Default::default()
        };
        let sh = scanflow::new_pipeline(cfg.frames);
        {
            let mut g = state.inner.lock().unwrap();
            g.cfg = cfg.clone();
            g.shared = Some(sh.clone());
            g.discovered_frames = None;
            g.frames.clear();
        }

        let inner = state.inner.clone();
        let log = state.log.clone();
        let sh_worker = sh.clone();
        let worker = std::thread::spawn(move || {
            let mock = mock::MockScanner::app().with_upload_demo().with_fine_delay(10);
            let mut scanner = Scanner::new(EdbClient::with(
                Box::new(mock) as Box<dyn Transport + Send>,
                Policy { allow_hw: true, ..Policy::read_only() },
                log.clone(),
            ));
            let snap_state = AppState {
                dev: Arc::new(Mutex::new(None)),
                log: log.clone(),
                inner: inner.clone(),
                film_confirm: Arc::new(Default::default()),
                frame_align: scanflow::new_frame_align(),
                idle_monitor_started: Arc::new(std::sync::atomic::AtomicBool::new(false)),
                exiting: Arc::new(std::sync::atomic::AtomicBool::new(false)),
            };
            let mut emit = |e: Event| {
                {
                    let mut g = inner.lock().unwrap();
                    match e {
                        Event::Prescan { frame, img } => {
                            if let Some(s) = g.frames.iter_mut().find(|s| s.frame == frame) {
                                s.img = Some(img);
                                s.state = FrameState::Prescanned;
                            } else {
                                g.frames.push(FrameSlotData {
                                    frame,
                                    img: Some(img),
                                    fine_img: None,
                                    sharp: None,
                                    sharp_small: None,
                                    fine_full_dims: None,
                                    adjust: Adjust::default(),
                                    frontier: FrontierParams::default(),
                                    frame_shift: 0,
                                    img_shift_001mm: 0,
                                    center_offset_ccd: (0, 0),
                                    state: FrameState::Prescanned,
                                    outputs: vec![],
                                    error: None,
                                });
                                g.frames.sort_by_key(|s| s.frame);
                            }
                        }
                        Event::PrescanDone { .. } => {
                            g.phase = Phase::Adjusting;
                            g.discovered_frames = Some(g.frames.len());
                        }
                        Event::Waiting { frame } => {
                            g.waiting_for = Some(frame);
                        }
                        Event::FineStart { frame } => {
                            g.waiting_for = None;
                            g.scanning = Some(frame);
                            if let Some(s) = g.frames.iter_mut().find(|s| s.frame == frame) {
                                s.state = FrameState::Scanning;
                            }
                        }
                        Event::FinePreview { frame, full_w, full_h, w, h, rgb8 } => {
                            if let Some(s) = g.frames.iter_mut().find(|s| s.frame == frame) {
                                s.fine_img = Some((w, h, rgb8));
                                s.fine_full_dims = Some((full_w, full_h));
                            }
                        }
                        Event::FrameDone { frame } => {
                            g.scanning = None;
                            if let Some(s) = g.frames.iter_mut().find(|s| s.frame == frame) {
                                s.state = FrameState::Done;
                            }
                        }
                        Event::FramePassed { frame } => {
                            if g.waiting_for == Some(frame) {
                                g.waiting_for = None;
                            }
                            if let Some(s) = g.frames.iter_mut().find(|s| s.frame == frame) {
                                s.state = FrameState::Skipped;
                            }
                        }
                        Event::Done { .. } => {
                            g.phase = Phase::Finished;
                        }
                        _ => {}
                    }
                }
                // This used to deadlock re-entrantly when called from `Event::Waiting`!
                let _ = snap_state.snapshot();
            };
            scanflow::prescan_roll(&mut scanner, &cfg, &sh_worker, &mut emit).unwrap();
            scanflow::fine_worker(&mut scanner, &cfg, &sh_worker, &mut emit).unwrap()
        });

        // Wait until worker reaches `Waiting { frame: 3 }`
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            let snap = state.snapshot();
            if snap.waiting_for == Some(3) {
                break;
            }
            assert!(Instant::now() < deadline, "timed out waiting for Event::Waiting");
            std::thread::sleep(Duration::from_millis(20));
        }

        // Confirm all frames outside `inner` lock; worker should complete cleanly
        assert_eq!(scanflow::confirm_all(&sh), 3);
        let saved = worker.join().expect("worker panicked");
        assert_eq!(saved, 3);
        let final_snap = state.snapshot();
        assert_eq!(final_snap.phase, Phase::Finished);
        assert_eq!(final_snap.discovered_frames, Some(3));
        assert_eq!(final_snap.done_count, 3);
        assert_eq!(final_snap.prescan_resolution.as_deref(), Some("300×200"));
        assert!(
            final_snap.frames.iter().all(|f| f.has_fine_image && f.fine_width > 0 && f.fine_height > 0),
            "completed frames must carry high-res fine scan previews"
        );

        let _ = std::fs::remove_dir_all(&out_dir);
    }

    #[test]
    fn arbitrary_frame_numbers_and_dynamic_discovery() {
        let state = AppState::new();
        {
            let mut g = state.inner.lock().unwrap();
            g.phase = Phase::Prescanning;
            g.roll_stage = RollStageDto::Prescanning;
            g.discovered_frames = None;
            for f in [42u32, 0u32, 14u32] {
                g.frames.push(FrameSlotData {
                    frame: f,
                    img: None,
                    fine_img: None,
                    sharp: None,
                    sharp_small: None,
                    fine_full_dims: None,
                    adjust: Adjust::default(),
                    frontier: FrontierParams::default(),
                    frame_shift: 0,
                    img_shift_001mm: 0,
                    center_offset_ccd: (0, 0),
                    state: FrameState::Prescanned,
                    outputs: vec![],
                    error: None,
                });
                g.frames.sort_by_key(|s| s.frame);
            }
        }
        let during = state.snapshot();
        assert_eq!(during.discovered_frames, None);
        let nums: Vec<u32> = during.frames.iter().map(|f| f.frame).collect();
        assert_eq!(nums, vec![0, 14, 42]);

        {
            let mut g = state.inner.lock().unwrap();
            g.phase = Phase::Adjusting;
            g.roll_stage = RollStageDto::Adjusting;
            g.discovered_frames = Some(g.frames.len());
        }
        let after = state.snapshot();
        assert_eq!(after.discovered_frames, Some(3));
    }

    #[test]
    fn snapshot_defaults_uninitialized_and_mirrors_roll_lifecycle() {
        let state = AppState::new();
        let s0 = state.snapshot();
        assert!(!s0.connected);
        assert!(!s0.initialized);
        assert!(!s0.ready_for_prescan);
        assert_eq!(s0.roll_stage, RollStageDto::Idle);
        assert!(s0.insert_prompt.is_none());
        assert!(s0.prescan_resolution.is_none());
        assert!(s0.last_roll_summary.is_none());

        {
            let mut g = state.inner.lock().unwrap();
            g.connected = true;
            g.initialized = true;
            g.ready_for_prescan = true;
            g.roll_stage = RollStageDto::WaitingForFilm;
            g.insert_prompt = Some("INSERT FILM NOW".into());
        }
        let s1 = state.snapshot();
        assert!(s1.initialized);
        assert!(s1.ready_for_prescan);
        assert_eq!(s1.roll_stage, RollStageDto::WaitingForFilm);
        assert_eq!(s1.insert_prompt.as_deref(), Some("INSERT FILM NOW"));

        {
            let mut g = state.inner.lock().unwrap();
            g.insert_prompt = None;
            g.phase = Phase::Finished;
            g.roll_stage = RollStageDto::Complete;
            g.last_roll_summary = Some(RollCompleteDto {
                roll: "roll_01".into(),
                saved: 6,
                out_dir: "/tmp/out".into(),
                file_count: 12,
                ejected: true,
                contact_sheet_path: None,
            });
        }
        let s2 = state.snapshot();
        assert_eq!(s2.roll_stage, RollStageDto::Complete);
        assert!(s2.insert_prompt.is_none());
        let sum = s2.last_roll_summary.expect("summary present");
        assert_eq!(sum.roll, "roll_01");
        assert_eq!(sum.saved, 6);
        assert_eq!(sum.file_count, 12);
        assert!(sum.ejected);
    }

    #[test]
    fn regular_mode_defaults_suppress_usb_and_sidecar_and_enable_calibration() {
        let state = AppState::new();
        let snap = state.snapshot();
        assert!(!snap.config.debug_mode, "debug_mode must default to false in regular mode");
        assert!(snap.config.calibrate_on_connect, "white calibration must be enabled by default in regular mode");
        assert_eq!(snap.config.backend, BackendKind::Usb);
        assert!(!state.log.verbose_usb(), "per-packet USB logging must be off in regular mode");
        assert!(!state.inner.lock().unwrap().cfg.write_sidecar, "JSON sidecar must be off in regular mode");

        // Regular mode skips raw USB transfers, still records NOTE & ERR
        let n0 = state.log.lines().len();
        state.log.transfer("OUT", 0x03, &[0x00, 0x01, 0x02, 0x03], "ok:4");
        assert_eq!(state.log.lines().len(), n0, "OUT transfer should be skipped when verbose_usb=false");
        state.log.err("carrier removed");
        assert_eq!(state.log.lines().len(), n0 + 1, "ERR must still be recorded in regular mode");

        // Debug mode records OUT/IN transfers
        state.log.set_verbose_usb(true);
        state.log.transfer("OUT", 0x03, &[0x00, 0x01, 0x02, 0x03], "ok:4");
        assert!(state.log.lines().len() >= n0 + 2, "OUT transfer must be recorded in debug mode");
    }

    #[test]
    fn persistent_settings_roundtrip_storage_prefix_and_author() {
        let p = std::env::temp_dir().join(format!("sp500-settings-test-{}.json", std::process::id()));
        let _ = std::fs::remove_file(&p);
        let s = PersistentSettings {
            out_dir: Some("D:\\Scans\\Film".into()),
            roll_prefix: Some("9999".into()),
            output_def: Some("8base".into()),
            resolution: Some("Mode2".into()),
            order_id: Some(9999),
            request_user: "Alice Chen".into(),
            folder_template: Some("{ID}_{RequestUser}_{FilmType}_{Date}".into()),
            author: "S. Chen".into(),
            copyright: "© 2026 S. Chen".into(),
            contact_sheet_enabled: false,
            contact_sheet_style: "dark".into(),
            contact_sheet_title: "TOKYO FILM LAB".into(),
            contact_sheet_subtitle: "CUSTOM INDEX".into(),
            contact_sheet_accent: "#E11D48".into(),
            contact_sheet_logo_path: "C:\\Lab\\logo.png".into(),
            contact_sheet_bg_path: "C:\\Lab\\sheet_bg.png".into(),
            contact_sheet_footer: "Thank you for shooting film".into(),
            eject_at_end: false,
            auto_lightexp: false,
            also_raw: true,
            manual_first_frame: true,
            format: Some(format_code(Format::Tiff16).into()),
            jpeg_quality: Some(77),
            ir_scratch: Some(sp500_core::packed::IrScratchStrength::High.label().into()),
            ..Default::default()
        };
        s.save_to(&p).expect("save_to");
        let loaded = PersistentSettings::load_from(&p);
        assert_eq!(loaded.out_dir.as_deref(), Some("D:\\Scans\\Film"));
        assert_eq!(loaded.roll_prefix.as_deref(), Some("9999"));
        assert_eq!(loaded.output_def.as_deref(), Some("8base"));
        assert_eq!(loaded.resolution.as_deref(), Some("Mode2"));
        assert_eq!(loaded.order_id, Some(9999));
        assert_eq!(loaded.request_user, "Alice Chen");
        assert_eq!(loaded.folder_template.as_deref(), Some("{ID}_{RequestUser}_{FilmType}_{Date}"));
        assert_eq!(loaded.author, "S. Chen");
        assert_eq!(loaded.copyright, "© 2026 S. Chen");
        assert!(!loaded.contact_sheet_enabled);
        assert_eq!(loaded.contact_sheet_style, "dark");
        assert_eq!(loaded.contact_sheet_title, "TOKYO FILM LAB");
        assert_eq!(loaded.contact_sheet_accent, "#E11D48");
        assert_eq!(loaded.contact_sheet_logo_path, "C:\\Lab\\logo.png");
        assert_eq!(loaded.contact_sheet_bg_path, "C:\\Lab\\sheet_bg.png");
        assert_eq!(loaded.contact_sheet_footer, "Thank you for shooting film");
        assert!(!loaded.eject_at_end && !loaded.auto_lightexp && loaded.also_raw && loaded.manual_first_frame);
        assert_eq!(parse_format(loaded.format.as_deref().unwrap()), Format::Tiff16);
        assert_eq!(loaded.jpeg_quality, Some(77));
        assert_eq!(sp500_core::packed::IrScratchStrength::from_str_opt(loaded.ir_scratch.as_deref().unwrap()), Some(sp500_core::packed::IrScratchStrength::High));
        // a settings file from before these were saved: as the app always started
        std::fs::write(&p, "{}").unwrap();
        let old = PersistentSettings::load_from(&p);
        assert!(old.eject_at_end && old.auto_lightexp && !old.also_raw && !old.manual_first_frame && old.format.is_none() && old.jpeg_quality.is_none() && old.ir_scratch.is_none());
        assert_eq!(scanflow::next_order_id_wrapped(loaded.order_id.unwrap()), 0);
        assert_eq!(scanflow::format_order_id(0), "0000");
        let _ = std::fs::remove_file(&p);
    }

    #[test]
    fn persistent_settings_order_id_digits_roundtrip_and_legacy_default() {
        let p = std::env::temp_dir().join(format!("sp500-order-digits-{}.json", std::process::id()));
        let _ = std::fs::remove_file(&p);
        let s = PersistentSettings {
            order_id: Some(99999),
            order_id_digits: 5,
            ..Default::default()
        };
        s.save_to(&p).expect("save_to");
        let loaded = PersistentSettings::load_from(&p);
        assert_eq!(loaded.order_id_digits, 5);
        assert_eq!(loaded.order_id, Some(99999));
        let wrapped = scanflow::next_order_id_wrapped_digits(loaded.order_id.unwrap(), loaded.order_id_digits);
        assert_eq!(wrapped, 0);
        assert_eq!(scanflow::format_order_id_digits(wrapped, loaded.order_id_digits), "00000");
        let _ = std::fs::remove_file(&p);

        // Legacy JSON missing order_id_digits defaults to 4
        let legacy: PersistentSettings = serde_json::from_str(r#"{"order_id": 42}"#).expect("legacy parse");
        assert_eq!(legacy.order_id_digits, 4);
        assert_eq!(legacy.order_id, Some(42));
    }

    #[test]
    fn snapshot_tracks_output_def_and_effective_resolution() {
        let state = AppState::new();
        {
            let mut g = state.inner.lock().unwrap();
            g.cfg.output_def = OutputDefinition::Base16;
            g.cfg.resolution = Resolution::Mode0;
        }
        let s1 = state.snapshot();
        assert_eq!(s1.config.output_def, "16base");
        assert_eq!(s1.config.resolution, "Mode0");
        assert_eq!(s1.config.effective_resolution, "Mode2");

        {
            let mut g = state.inner.lock().unwrap();
            g.cfg.output_def = OutputDefinition::Base4;
        }
        let s2 = state.snapshot();
        assert_eq!(s2.config.output_def, "4base");
        assert_eq!(s2.config.effective_resolution, "Mode1");

        {
            let mut g = state.inner.lock().unwrap();
            g.cfg.output_def = OutputDefinition::Native;
        }
        let s3 = state.snapshot();
        assert_eq!(s3.config.output_def, "native");
        assert_eq!(s3.config.effective_resolution, "Mode0");
        {
            let mut g = state.inner.lock().unwrap();
            g.cfg.output_def = OutputDefinition::Max12x18;
            g.cfg.mag_rate_pct = 85;
        }
        let s4 = state.snapshot();
        assert_eq!(s4.config.output_def, "12x18");
        assert_eq!(s4.config.mag_rate_pct, 85);
        assert_eq!(s4.config.effective_resolution, "Mode2");
    }

    #[test]
    fn platform_paths_and_snapshot_metadata_match_os() {
        let state = AppState::new();
        let snap = state.snapshot();
        assert_eq!(snap.platform, std::env::consts::OS);
        #[cfg(target_os = "macos")]
        {
            assert_eq!(snap.platform, "macos");
            assert_eq!(snap.usb_label, "USB");
            assert!(log_dir().ends_with("Library/Logs/SP500Native"));
            assert!(settings_path().ends_with("Library/Application Support/SP500Native/settings.json"));
        }
        #[cfg(target_os = "windows")]
        {
            assert_eq!(snap.platform, "windows");
            assert_eq!(snap.usb_label, "WinUSB");
        }
        assert!(!state.is_powered_session());
        {
            let mut g = state.inner.lock().unwrap();
            g.connected = true;
            g.initialized = true;
        }
        assert!(state.is_powered_session());

        // Windows log dir: portable writable dir stays beside exe; read-only Program Files falls back to %LOCALAPPDATA%
        let portable = resolve_windows_log_dir(
            Some(std::path::Path::new("/portable/SP500")),
            Some(std::path::Path::new("/users/me/AppData/Local")),
            true,
        );
        assert_eq!(portable, PathBuf::from("/portable/SP500/sp500-logs"));
        let installed = resolve_windows_log_dir(
            Some(std::path::Path::new("/Program Files/SP500 Native")),
            Some(std::path::Path::new("/users/me/AppData/Local")),
            false,
        );
        assert_eq!(
            installed,
            PathBuf::from("/users/me/AppData/Local/SP500Native/logs")
        );
    }

    #[test]
    fn persistent_settings_v140_roundtrip_and_legacy_backcompat() {
        // Legacy v1.3.1 JSON missing all v1.4.0 fields must deserialize cleanly via #[serde(default)]
        let legacy_json = r#"{"out_dir":"/tmp/scans","roll_prefix":"0012","author":"Legacy"}"#;
        let legacy: PersistentSettings = serde_json::from_str(legacy_json).expect("legacy parse");
        assert_eq!(legacy.af_mode, "each-film");
        assert_eq!(legacy.focus_offset_001mm, 0);
        assert_eq!(legacy.active_format_id, "16base");
        assert!(legacy.format_presets.is_empty());

        // v1.4.0 roundtrip with custom preset & offsets
        let mut s = PersistentSettings::default();
        s.af_mode = "each-frame".into();
        s.focus_offset_001mm = -15;
        s.mask_offset_x_001mm = 20;
        s.mask_offset_y_001mm = -10;
        s.active_format_id = "bobach_85".into();
        s.format_presets.push(ScanFormatPresetDto {
            id: "custom_1".into(),
            label: "My Lab 85%".into(),
            output_def: "custom".into(),
            scan_mode: "Mode2".into(),
            target_short: 2400,
            target_long: 3600,
            mag_rate_pct: 85,
            auto_center: true,
            visible: true,
            builtin: false,
        });
        let json = serde_json::to_string(&s).expect("serialize");
        let back: PersistentSettings = serde_json::from_str(&json).expect("deserialize");
        assert_eq!(back.af_mode, "each-frame");
        assert_eq!(back.focus_offset_001mm, -15);
        assert_eq!(back.mask_offset_x_001mm, 20);
        assert_eq!(back.mask_offset_y_001mm, -10);
        assert_eq!(back.active_format_id, "bobach_85");
        assert!(back.format_presets.iter().any(|p| p.id == "custom_1" && p.mag_rate_pct == 85));
        assert_eq!(legacy.afc_feed_full, 3810);
        assert_eq!(legacy.afc_feed_half, 1940);
        assert!(!legacy.fixed_feed_mode);
        assert!(!legacy.reverse_order, "off unless asked for");

        let mut s_feed = PersistentSettings::default();
        s_feed.afc_feed_full = 3795;
        s_feed.afc_feed_half = 1900;
        s_feed.fixed_feed_mode = true;
        s_feed.reverse_order = true;
        s_feed.look.tone = "none".into();
        s_feed.look.rotate = 180;
        let json_feed = serde_json::to_string(&s_feed).expect("serialize feed");
        let back_feed: PersistentSettings = serde_json::from_str(&json_feed).expect("deserialize feed");
        assert_eq!(back_feed.afc_feed_full, 3795);
        assert_eq!(back_feed.afc_feed_half, 1900);
        assert!(back_feed.fixed_feed_mode);
        assert!(back_feed.reverse_order);
        let look = starting_look(back_feed.look);
        assert_eq!(look, FrontierParams { tone: sp500_core::render::TonePreset::Flat, ..Default::default() }, "rotation is not part of it");
        assert_eq!(starting_look(legacy.look), FrontierParams::default(), "unchanged unless set");
    }

    #[test]
    fn default_presets_disable_auto_center_for_regular_100_and_keep_bobach_85() {
        let presets = default_format_presets();
        for p in &presets {
            if p.mag_rate_pct >= 99 {
                assert!(!p.auto_center, "100% preset {} must keep fixed Frontier framing", p.id);
            } else {
                assert!(p.auto_center, "widened preset {} should enable motor auto-centering", p.id);
            }
        }
        let legacy_json = r#"{
            "out_dir": "/tmp/scans",
            "full_gate": true,
            "active_format_id": "16base",
            "format_presets": [
                {"id":"16base","label":"16-Base","output_def":"16base","scan_mode":"Mode2","target_short":2240,"target_long":3360,"mag_rate_pct":100,"auto_center":true,"full_gate":true,"visible":true,"builtin":true},
                {"id":"bobach_85","label":"Bobach","output_def":"native","scan_mode":"Mode2","target_short":0,"target_long":0,"mag_rate_pct":85,"auto_center":true,"visible":true,"builtin":true}
            ]
        }"#;
        let parsed: PersistentSettings = serde_json::from_str(legacy_json).expect("legacy full_gate JSON must parse");
        assert_eq!(parsed.settings_version, 0);
        assert_eq!(parsed.format_presets.len(), 2);
    }

    #[test]
    fn apply_shift_to_remaining_updates_only_editable_frames() {
        let state = AppState::new();
        let sh = scanflow::new_pipeline(4);
        {
            let mut g = sh.0.lock().unwrap();
            g.prescan_done = true;
            g.frames[0].state = FrameState::Prescanned;
            g.frames[1].state = FrameState::Adjusting;
            g.frames[2].state = FrameState::Queued;
            g.frames[3].state = FrameState::Done;
        }
        {
            let mut g = state.inner.lock().unwrap();
            g.shared = Some(sh.clone());
            g.frames = vec![
                (1, FrameState::Prescanned),
                (2, FrameState::Adjusting),
                (3, FrameState::Queued),
                (4, FrameState::Done),
            ]
            .into_iter()
            .map(|(frame, st)| FrameSlotData {
                frame,
                img: None,
                fine_img: None,
                fine_full_dims: None,
                sharp: None,
                sharp_small: None,
                adjust: Adjust::default(),
                frontier: FrontierParams::default(),
                frame_shift: 0,
                img_shift_001mm: 0,
                center_offset_ccd: (0, 0),
                state: st,
                outputs: vec![],
                error: None,
            })
            .collect();
        }

        // Mirror `commands::apply_shift_to_remaining` logic without needing an AppHandle
        let clamped = 150i32;
        let editable: Vec<u32> = {
            let mut g = state.inner.lock().unwrap();
            let mut ed = vec![];
            for slot in g.frames.iter_mut() {
                if matches!(slot.state, FrameState::Prescanned | FrameState::Adjusting) {
                    slot.frame_shift = clamped;
                    slot.state = FrameState::Adjusting;
                    ed.push(slot.frame);
                }
            }
            ed
        };
        for &f in &editable {
            scanflow::set_frame_shift(&sh, f, clamped);
        }

        assert_eq!(editable, vec![1, 2]);
        let g = state.inner.lock().unwrap();
        assert_eq!(g.frames[0].frame_shift, 150);
        assert_eq!(g.frames[1].frame_shift, 150);
        assert_eq!(g.frames[2].frame_shift, 0);
        assert_eq!(g.frames[3].frame_shift, 0);
        let pg = sh.0.lock().unwrap();
        assert_eq!(pg.frames[0].frame_shift, 150);
        assert_eq!(pg.frames[1].frame_shift, 150);
        assert_eq!(pg.frames[2].frame_shift, 0);
        assert_eq!(pg.frames[3].frame_shift, 0);
    }

    #[test]
    fn film_jam_recovery_stages_lock_and_unlock_next_roll() {
        let state = AppState::new();
        let mut g = state.inner.lock().unwrap();

        // Initially normal / unlocked
        assert_eq!(compute_carrier_recovery_stage(&g), CarrierRecoveryStage::None);

        // Seated film jam -> FilmStuck (locked)
        g.film_jam_locked = true;
        g.carrier_needs_reidentify = true;
        g.carrier_removed_seen = false;
        g.film_detected = Some("135".into());
        assert_eq!(compute_carrier_recovery_stage(&g), CarrierRecoveryStage::FilmStuck);

        // Carrier physically removed -> CarrierRemoved (locked)
        g.carrier_link_error = true;
        g.carrier_removed_seen = true;
        g.film_detected = None;
        assert_eq!(compute_carrier_recovery_stage(&g), CarrierRecoveryStage::CarrierRemoved);

        // Reinstalled and uploading 0x3128 -> Syncing (locked)
        g.carrier_link_error = false;
        g.carrier_syncing = true;
        assert_eq!(compute_carrier_recovery_stage(&g), CarrierRecoveryStage::Syncing);

        // Reinstalled WITH film still inside -> back to FilmStuck (locked)
        g.carrier_syncing = false;
        g.film_detected = Some("135".into());
        assert_eq!(compute_carrier_recovery_stage(&g), CarrierRecoveryStage::FilmStuck);

        // Removed again -> CarrierRemoved
        g.carrier_link_error = true;
        g.carrier_removed_seen = true;
        g.film_detected = None;
        assert_eq!(compute_carrier_recovery_stage(&g), CarrierRecoveryStage::CarrierRemoved);

        // Reinstalled empty -> ReadyToConfirm (still locked until operator confirms!)
        g.carrier_link_error = false;
        assert_eq!(compute_carrier_recovery_stage(&g), CarrierRecoveryStage::ReadyToConfirm);

        // Operator confirms normal state -> None (unlocked)
        g.film_jam_locked = false;
        g.carrier_removed_seen = false;
        g.carrier_needs_reidentify = false;
        assert_eq!(compute_carrier_recovery_stage(&g), CarrierRecoveryStage::None);
    }
}
