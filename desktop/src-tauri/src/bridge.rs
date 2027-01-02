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
    Mfc10ar,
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
    Reviewing,
    Exporting,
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

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct FrontierTablesStatusDto {
    pub enabled: bool,
    pub active: bool,
    pub data_dir: String,
    pub has_colordata: bool,
    pub has_fs3d: bool,
    pub has_negaref: bool,
    pub has_negaae: bool,
    pub loaded_count: usize,
}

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
    pub deferred_export: bool,
    #[serde(default)]
    pub use_frontier_tables: bool,
    #[serde(default)]
    pub frontier_tables_status: FrontierTablesStatusDto,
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
    pub is_mfc: bool,
    pub mfc_mask_raw: u8,
    pub mfc_mask_name: String,
    pub mfc_stage_seated: bool,
    pub mfc_calib_ready: bool,
    pub mfc_scan_ready: bool,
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
            is_mfc: c.is_mfc(),
            mfc_mask_raw: c.mfc_mask_raw(),
            mfc_mask_name: c.mfc_mask_name().to_string(),
            mfc_stage_seated: c.mfc_stage_seated(),
            mfc_calib_ready: c.mfc_calib_ready(),
            mfc_scan_ready: c.mfc_scan_ready(),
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
pub struct DxInfoDto {
    pub raw_w0: u16,
    pub raw_w1: u16,
    pub product_group: u8,
    pub specified_film: u8,
    pub code: String,
    pub brand: Option<String>,
    pub film_name: Option<String>,
    pub display_name: String,
    pub badge: String,
    pub is_fuji: bool,
    pub suggested_channel: String,
}

impl From<&sp500_core::dx::DxFilm135> for DxInfoDto {
    fn from(d: &sp500_core::dx::DxFilm135) -> Self {
        Self {
            raw_w0: d.raw_w0,
            raw_w1: d.raw_w1,
            product_group: d.product_group,
            specified_film: d.specified_film,
            code: d.code.clone(),
            brand: d.brand.clone(),
            film_name: d.film_name.clone(),
            display_name: d.display_name(),
            badge: d.badge_text(),
            is_fuji: d.is_fuji,
            suggested_channel: d.suggested_channel.as_str().to_string(),
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct FrameDto {
    pub frame: u32,
    pub state: String,
    pub state_label: String,
    pub has_image: bool,
    pub has_fine_image: bool,
    pub tone_editable: bool,
    pub position_editable: bool,
    pub passable: bool,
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
    /// Raw edge Frame Number Barcode (`Fns`, `0xb10e`/`0xb115` `+0x164`).
    pub fns_code: Option<u16>,
    /// Decoded edge Frame Number label (e.g. `"1"`, `"1A"`).
    pub fns_label: Option<String>,
    pub outputs: Vec<String>,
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
            || g.active_errors
                .iter()
                .any(|e| e.category == "film_jam" && e.requires_carrier_reseat)
        {
            return CarrierRecoveryStage::FilmStuck;
        }
        if g.active_errors.iter().any(|e| e.requires_carrier_reseat) {
            return CarrierRecoveryStage::CarrierRemoved;
        }
        return CarrierRecoveryStage::ReadyToConfirm;
    }
    if g.active_errors
        .iter()
        .any(|e| e.category == "film_jam" && e.requires_carrier_reseat)
    {
        return CarrierRecoveryStage::FilmStuck;
    }
    if g.active_errors.iter().any(|e| e.requires_carrier_reseat) {
        return CarrierRecoveryStage::CarrierRemoved;
    }
    if g.carrier_needs_reidentify {
        return CarrierRecoveryStage::ReadyToConfirm;
    }
    CarrierRecoveryStage::None
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BgExportJobDto {
    pub job_id: u64,
    pub roll: String,
    pub out_dir: String,
    pub done: usize,
    pub total: usize,
    /// `"queued"` | `"exporting"` | `"done"` | `"error"`
    pub status: String,
    pub error: Option<String>,
    pub contact_sheet_path: Option<String>,
    pub saved: usize,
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
    pub roll_dx: Option<DxInfoDto>,
    pub unit_id: Option<UnitIdDto>,
    pub unit_profile: Option<UnitProfileDto>,
    pub watch_lines: Vec<String>,
    pub discovered_frames: Option<usize>,
    pub prescanned_count: usize,
    pub confirmed_count: usize,
    pub done_count: usize,
    pub passed_count: usize,
    pub roll_deferred_export: bool,
    pub export_done: usize,
    pub export_total: usize,
    pub bg_exports: Vec<BgExportJobDto>,
    pub bg_export_active: bool,
    pub waiting_for: Option<u32>,
    pub scanning: Option<u32>,
    pub worker_frame: Option<u32>,
    pub af_active: bool,
    pub represcan_busy: bool,
    pub represcan_frame: Option<u32>,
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
    /// In-RAM 10-bit sharp grading proxy (`<= 1280 px`) kept during deferred-export post-scan grading.
    pub fine_proxy: Option<Frame10>,
    /// Lossless 10-bit packed RGB temp cache file written during deferred-export fine scanning.
    pub fine_cache_path: Option<PathBuf>,
    /// Source `PackInfo` saved alongside `fine_cache_path` for JSON sidecar export.
    pub fine_pack_info: Option<sp500_core::packed::PackInfo>,
    /// Whether the cached fine scan originally contained an IR plane (applied & discarded before caching).
    pub fine_had_ir: bool,
    /// Optional raw `.bin` files saved in temp cache (`(suffix, temp_path)`) when `also_raw` is enabled.
    pub fine_raw_cache_paths: Vec<(String, PathBuf)>,
    /// True when the operator passed a frame after it entered fine-scan queue / cache (reversible before final export).
    pub post_passed: bool,
    /// Full exported pixel dimensions of the fine scan (`(full_w, full_h)`).
    pub fine_full_dims: Option<(usize, usize)>,
    pub adjust: Adjust,
    pub frontier: FrontierParams,
    pub frame_shift: i32,
    /// Film-advance shift already baked into `img` (0 for normal prescan, `shift_001mm` after `RePrescan`).
    pub img_shift_001mm: i32,
    pub center_offset_ccd: (i32, i32),
    /// Raw edge Frame Number Barcode (`Fns`, `0xb10e`/`0xb115` `+0x164`).
    pub fns_code: Option<u16>,
    /// Decoded edge Frame Number label (e.g. `"1"`, `"1A"`).
    pub fns_label: Option<String>,
    pub state: FrameState,
    pub outputs: Vec<String>,
    pub error: Option<String>,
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
    pub roll_dx: Option<DxInfoDto>,
    pub roll_dx_core: Option<sp500_core::dx::DxFilm135>,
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
    pub last_ready_carrier_kind: Option<u16>,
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
    pub frames: Vec<FrameSlotData>,
    pub saved_files: Vec<SavedFileDto>,
    pub deferred_export: bool,
    pub use_frontier_tables: bool,
    pub frontier_tables_dir: PathBuf,
    pub loaded_frontier_tables: Option<Arc<sp500_core::frontier_tables::FrontierTables>>,
    pub roll_deferred_export: bool,
    pub roll_cache_dir: Option<PathBuf>,
    pub roll_export_cfg: Option<QuickScanConfig>,
    pub export_progress: Option<(usize, usize)>,
    pub next_bg_export_id: u64,
    pub roll_cache_seq: u64,
    pub bg_exports: Vec<BgExportJobDto>,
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

impl BridgeInner {
    pub fn active_frontier_tables(&self) -> Option<Arc<sp500_core::frontier_tables::FrontierTables>> {
        if self.use_frontier_tables {
            self.loaded_frontier_tables.clone()
        } else {
            None
        }
    }

    pub fn sync_frontier_tables_cfg(&mut self) {
        self.cfg.frontier_tables = self.active_frontier_tables();
    }

    pub fn frontier_tables_status(&self) -> FrontierTablesStatusDto {
        let sum = self
            .loaded_frontier_tables
            .as_deref()
            .map(|t| t.summary())
            .unwrap_or_default();
        FrontierTablesStatusDto {
            enabled: self.use_frontier_tables,
            active: self.use_frontier_tables && sum.loaded_count > 0,
            data_dir: self.frontier_tables_dir.display().to_string(),
            has_colordata: sum.has_colordata,
            has_fs3d: sum.has_fs3d,
            has_negaref: sum.has_negaref,
            has_negaae: sum.has_negaae,
            loaded_count: sum.loaded_count,
        }
    }

    pub fn is_frame_tone_editable(&self, slot: &FrameSlotData) -> bool {
        if matches!(self.roll_stage, RollStageDto::Exporting | RollStageDto::Complete) {
            return false;
        }
        match slot.state {
            FrameState::Prescanned | FrameState::Adjusting => true,
            FrameState::Queued | FrameState::Scanning => self.roll_deferred_export && !slot.post_passed,
            FrameState::Done => {
                self.roll_deferred_export && slot.fine_cache_path.is_some() && !slot.post_passed
            }
            _ => false,
        }
    }

    pub fn is_frame_position_editable(&self, slot: &FrameSlotData) -> bool {
        self.roll_stage == RollStageDto::Adjusting
            && matches!(slot.state, FrameState::Prescanned | FrameState::Adjusting)
    }

    pub fn is_frame_passable(&self, slot: &FrameSlotData) -> bool {
        if matches!(self.roll_stage, RollStageDto::Exporting | RollStageDto::Complete) {
            return false;
        }
        match slot.state {
            FrameState::Prescanned | FrameState::Adjusting => true,
            FrameState::Passed => {
                self.roll_stage == RollStageDto::Adjusting
                    || (self.roll_deferred_export
                        && (slot.post_passed || slot.fine_cache_path.is_some()))
            }
            FrameState::Queued | FrameState::Scanning => self.roll_deferred_export,
            FrameState::Done => self.roll_deferred_export && slot.fine_cache_path.is_some(),
            _ => false,
        }
    }

    pub fn cleanup_roll_cache(&mut self) {
        if let Some(dir) = self.roll_cache_dir.take() {
            let _ = std::fs::remove_dir_all(dir);
        }
        for slot in &mut self.frames {
            slot.fine_proxy = None;
            slot.fine_cache_path = None;
            slot.fine_pack_info = None;
            slot.fine_had_ir = false;
            slot.fine_raw_cache_paths.clear();
            slot.post_passed = false;
        }
        self.roll_export_cfg = None;
        self.export_progress = None;
    }

    /// Reset roll-scoped UI & session state and return cleanly to the Stage 2 Start Screen.
    pub(crate) fn return_to_start_screen(&mut self) {
        self.cleanup_roll_cache();
        self.phase = Phase::Idle;
        self.roll_stage = RollStageDto::Idle;
        self.roll_deferred_export = false;
        self.insert_prompt = None;
        self.align_prompt = None;
        self.align_auto_failed = false;
        self.roll_base = None;
        self.roll_dx = None;
        self.roll_dx_core = None;
        self.last_roll_summary = None;
        self.film_detected = None;
        self.shared = None;
        self.discovered_frames = None;
        self.waiting_for = None;
        self.scanning = None;
        self.represcan_busy = false;
        self.represcan_frame = None;
        self.frames.clear();
        self.saved_files.clear();
    }

    /// Load the saved ID file of unit `serial`, if any, and note what differs in the one it just reported.
    pub fn apply_unit_profile(&mut self, serial: u32, reported: Option<&IdFile>) {
        let saved = self.cfg.unit_dir.as_deref().and_then(|d| idfile::load_unit_file(d, serial).ok().flatten());
        if let Some(prof) = reported
            .and_then(IdFile::nega_input_profile)
            .or_else(|| saved.as_ref().and_then(IdFile::nega_input_profile))
        {
            self.cfg.unit_nega_input = Some(prof);
        } else {
            self.cfg.unit_nega_input = None;
        }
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
        if !p.scan_mode.trim().is_empty() {
            self.cfg.resolution = parse_resolution(&p.scan_mode);
        }
        let has_dims = p.target_short > 0 && p.target_long > 0;
        if !has_dims {
            self.cfg.output_def = OutputDefinition::Native;
            self.cfg.custom_target = None;
        } else {
            let short = p.target_short.min(p.target_long);
            let long = p.target_short.max(p.target_long);
            let builtin_def = OutputDefinition::parse(&p.output_def)
                .filter(|d| *d != OutputDefinition::Native);
            let matches_builtin = builtin_def.map_or(false, |d| {
                let dims_ok = d.target_dims(sp500_core::payload::ScanMask::Full135)
                    == Some(sp500_core::render::OutputTarget::Exact { short, long });
                let mode_ok = d.auto_resolution().map_or(true, |r| {
                    p.scan_mode.trim().is_empty() || r == parse_resolution(&p.scan_mode)
                });
                dims_ok && mode_ok
            });
            if matches_builtin {
                self.cfg.output_def = builtin_def.unwrap();
                self.cfg.custom_target = None;
            } else {
                self.cfg.output_def = OutputDefinition::Native;
                self.cfg.custom_target = Some(match self.cfg.mask {
                    sp500_core::payload::ScanMask::Full135 => {
                        sp500_core::render::OutputTarget::Exact { short, long }
                    }
                    sp500_core::payload::ScanMask::Half135 => {
                        sp500_core::render::OutputTarget::LongEdge(long)
                    }
                    sp500_core::payload::ScanMask::XPan135 => {
                        let xpan_long =
                            ((short as f64 * 65.0 / 24.0).round() as usize).max(long);
                        sp500_core::render::OutputTarget::Exact {
                            short,
                            long: xpan_long,
                        }
                    }
                });
            }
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

pub(crate) fn batch_export_concurrency(cpus: usize, mask: sp500_core::payload::ScanMask) -> usize {
    let base = match cpus {
        0..=1 => 1,
        2..=5 => 2,
        6..=11 => 3,
        _ => 4,
    };
    if mask == sp500_core::payload::ScanMask::XPan135 {
        base.min(2)
    } else {
        base
    }
}

pub(crate) fn batch_export_plan(
    cpus: usize,
    mask: sp500_core::payload::ScanMask,
    item_count: usize,
) -> (usize, usize) {
    let workers = batch_export_concurrency(cpus, mask)
        .min(item_count.max(1))
        .max(1);
    let budget = if cpus > 2 { cpus - 1 } else { cpus.max(1) };
    let per_frame_threads = (budget / workers).clamp(1, 8);
    (workers, per_frame_threads)
}

fn trim_bg_exports(list: &mut Vec<BgExportJobDto>) {
    const MAX_DONE_KEEP: usize = 4;
    let done_count = list.iter().filter(|j| j.status == "done").count();
    if done_count <= MAX_DONE_KEEP {
        return;
    }
    let mut to_drop = done_count - MAX_DONE_KEEP;
    list.retain(|j| {
        if j.status == "done" && to_drop > 0 {
            to_drop -= 1;
            false
        } else {
            true
        }
    });
}

#[derive(Clone)]
struct BgExportItem {
    frame: u32,
    adjust: Adjust,
    frontier: FrontierParams,
    fns_label: Option<String>,
    cache_path: PathBuf,
    pack_info: sp500_core::packed::PackInfo,
    had_ir: bool,
    raw_cache_paths: Vec<(String, PathBuf)>,
}

#[derive(Clone)]
struct BgRollExportJob {
    job_id: u64,
    roll_cfg: QuickScanConfig,
    done_date: String,
    goal_dir: PathBuf,
    roll_label: String,
    roll_base: Option<sp500_core::render::RollBaseDensity>,
    roll_dx_core: Option<sp500_core::dx::DxFilm135>,
    roll_dx_display: Option<String>,
    cache_dir: Option<PathBuf>,
    contact_sheet_enabled: bool,
    contact_sheet_cfg: sp500_core::contact_sheet::ContactSheetConfig,
    items: Vec<BgExportItem>,
}

struct FrameExportOut {
    frame: u32,
    paths: Vec<PathBuf>,
    preview: Option<sp500_core::export::FinePreview>,
    orientation: sp500_core::render::Orientation,
    fns_label: Option<String>,
}

struct BgExportQueueState {
    pending: std::collections::VecDeque<BgRollExportJob>,
    running_job_id: Option<u64>,
    worker_started: bool,
    failed_jobs: Vec<BgRollExportJob>,
}

pub struct BgExportQueue {
    state: Mutex<BgExportQueueState>,
    cv: std::sync::Condvar,
    app_handle: Mutex<Option<AppHandle>>,
}

impl BgExportQueue {
    pub fn new() -> Self {
        Self {
            state: Mutex::new(BgExportQueueState {
                pending: std::collections::VecDeque::new(),
                running_job_id: None,
                worker_started: false,
                failed_jobs: Vec::new(),
            }),
            cv: std::sync::Condvar::new(),
            app_handle: Mutex::new(None),
        }
    }

    fn set_app(&self, app: Option<AppHandle>) {
        if let Some(a) = app {
            *self.app_handle.lock().unwrap() = Some(a);
        }
    }

    fn app(&self) -> Option<AppHandle> {
        self.app_handle.lock().unwrap().clone()
    }
}

impl Default for BgExportQueue {
    fn default() -> Self {
        Self::new()
    }
}

fn export_one_cached_item(
    item: &BgExportItem,
    job: &BgRollExportJob,
    preview_max_dim: Option<usize>,
) -> Result<FrameExportOut, String> {
    let (f, pi_file, had_ir_file) = sp500_core::export::read_cached_frame10(&item.cache_path)?;
    let pi = if pi_file.xsize > 0 && pi_file.ysize > 0 {
        pi_file
    } else {
        item.pack_info
    };
    let mut frame_cfg = job.roll_cfg.clone();
    frame_cfg.frontier = item.frontier;
    let stem = scanflow::output_stem(
        &job.goal_dir,
        &job.roll_cfg.roll,
        &job.done_date,
        item.frame,
        job.roll_cfg.format.ext(),
    );
    let (mut paths, preview) = sp500_core::export::write_frame_with_base_preview_dx_and_ir(
        &f,
        &frame_cfg,
        &stem,
        &pi,
        item.frame,
        item.adjust,
        job.roll_base,
        preview_max_dim,
        item.fns_label.as_deref(),
        job.roll_dx_core.as_ref(),
        had_ir_file || item.had_ir,
    )?;
    if job.roll_cfg.also_raw {
        for (suffix, src_tmp) in &item.raw_cache_paths {
            if !src_tmp.exists() {
                continue;
            }
            let dst = if suffix == ".bin" {
                stem.with_extension("bin")
            } else {
                let stem_name = stem
                    .file_name()
                    .unwrap_or_default()
                    .to_string_lossy();
                stem.with_file_name(format!("{stem_name}{suffix}"))
            };
            if std::fs::rename(src_tmp, &dst).is_err() {
                std::fs::copy(src_tmp, &dst).map_err(|e| e.to_string())?;
                let _ = std::fs::remove_file(src_tmp);
            }
            paths.push(dst);
        }
    }
    Ok(FrameExportOut {
        frame: item.frame,
        paths,
        preview,
        orientation: item.frontier.orientation,
        fns_label: item.fns_label.clone(),
    })
}

fn export_cached_items_parallel(
    job: &BgRollExportJob,
    preview_max_dim: Option<usize>,
    on_frame_done: &(dyn Fn(usize, usize, u32) + Send + Sync),
) -> Result<Vec<FrameExportOut>, String> {
    let total = job.items.len();
    if total == 0 {
        return Ok(Vec::new());
    }
    if let Err(e) = std::fs::create_dir_all(&job.goal_dir) {
        return Err(format!(
            "Failed to create output folder {}: {e}",
            job.goal_dir.display()
        ));
    }

    let cpus = std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(1);
    let (workers, per_frame_threads) = batch_export_plan(cpus, job.roll_cfg.mask, total);

    let next_idx = std::sync::atomic::AtomicUsize::new(0);
    let done_count = std::sync::atomic::AtomicUsize::new(0);
    let slots: Mutex<Vec<Option<FrameExportOut>>> = Mutex::new((0..total).map(|_| None).collect());
    let first_err: Mutex<Option<String>> = Mutex::new(None);

    std::thread::scope(|s| {
        for _ in 0..workers {
            let next_idx = &next_idx;
            let done_count = &done_count;
            let slots = &slots;
            let first_err = &first_err;
            s.spawn(move || loop {
                if first_err.lock().unwrap().is_some() {
                    break;
                }
                let idx = next_idx.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                if idx >= total {
                    break;
                }
                let item = &job.items[idx];
                let res = sp500_core::render::with_max_render_threads(per_frame_threads, || {
                    export_one_cached_item(item, job, preview_max_dim)
                });
                match res {
                    Ok(out) => {
                        let frame = out.frame;
                        slots.lock().unwrap()[idx] = Some(out);
                        let done = done_count.fetch_add(1, std::sync::atomic::Ordering::SeqCst) + 1;
                        on_frame_done(done, total, frame);
                    }
                    Err(e) => {
                        let msg = format!("Export failed on Frame F{:02}: {e}", item.frame);
                        let mut err_g = first_err.lock().unwrap();
                        if err_g.is_none() {
                            *err_g = Some(msg);
                        }
                        break;
                    }
                }
            });
        }
    });

    if let Some(msg) = first_err.into_inner().unwrap() {
        return Err(msg);
    }
    let outs = slots
        .into_inner()
        .unwrap()
        .into_iter()
        .enumerate()
        .map(|(i, s)| s.ok_or_else(|| format!("Missing export result for item {i}")))
        .collect::<Result<Vec<_>, _>>()?;
    Ok(outs)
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
    /// Persistent FIFO queue for non-blocking parallel background roll exports.
    pub bg_export_queue: Arc<BgExportQueue>,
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
    pub deferred_export: bool,
    #[serde(default)]
    pub use_frontier_tables: bool,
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
            deferred_export: true,
            use_frontier_tables: false,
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
pub fn units_dir() -> PathBuf {
    settings_path().with_file_name("units")
}

/// Optional user-supplied official Frontier S2 lookup tables (`ColorData.dat`, `FS3D_PD2Srgb.prf`,
/// `NegaRefParam.dat`, `NegaAeParam.dat`), stored next to `settings.json` (never inside the repo).
pub fn frontier_data_dir() -> PathBuf {
    settings_path().with_file_name("frontier-data")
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

fn generate_contact_sheet_from_frames(
    cs_frames: &[sp500_core::contact_sheet::ContactFrame],
    cs_cfg: &sp500_core::contact_sheet::ContactSheetConfig,
    cfg: &QuickScanConfig,
    roll_dx_display: Option<&str>,
    done_date: &str,
    goal_dir: &std::path::Path,
    log: &CaptureLog,
) -> (Option<String>, Vec<SavedFileDto>) {
    if !cs_cfg.enabled || cs_frames.is_empty() {
        return (None, Vec::new());
    }
    let film_type_lbl = match cfg.film {
        FilmType::ColorNeg => "C-41",
        FilmType::ColorPos => "E-6",
        FilmType::BwNeg => "B&W",
    };
    let cs_film_stock = if cfg.meta.film_stock.trim().is_empty() {
        roll_dx_display.unwrap_or_default().to_string()
    } else {
        cfg.meta.film_stock.clone()
    };
    let cs_meta = sp500_core::contact_sheet::ContactSheetMeta {
        order_id: scanflow::format_order_id_digits(cfg.meta.roll_id, cfg.meta.order_id_digits),
        roll_name: cfg.resolved_folder_name(done_date),
        request_user: cfg.meta.request_user.clone(),
        date: done_date.to_string(),
        camera: cfg.meta.camera.clone(),
        lens: cfg.meta.lens.clone(),
        film_stock: cs_film_stock.clone(),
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
        &cs_film_stock,
        film_type_lbl,
        &cs_meta.roll_name,
        0,
        "Frontier SP500 Contact Sheet",
        dt,
    )
    .with_author(&cfg.meta.author, &cfg.meta.copyright);
    let mut contact_sheet_path: Option<String> = None;
    let mut saved_dtos = Vec::new();
    match sp500_core::contact_sheet::write_contact_sheets(
        goal_dir,
        &cfg.roll,
        cs_frames,
        cfg.mask,
        cs_cfg,
        &cs_meta,
        Some(&exif),
    ) {
        Ok(paths) => {
            for p in paths {
                let path_str = p.display().to_string();
                if contact_sheet_path.is_none() {
                    contact_sheet_path = Some(path_str.clone());
                }
                let name = p
                    .file_name()
                    .and_then(|s| s.to_str())
                    .unwrap_or("")
                    .to_string();
                saved_dtos.push(SavedFileDto {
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
    (contact_sheet_path, saved_dtos)
}

fn generate_roll_contact_sheet(
    g: &mut BridgeInner,
    cfg: &QuickScanConfig,
    saved: usize,
    done_date: &str,
    goal_dir: &std::path::Path,
    log: &CaptureLog,
) -> Option<String> {
    if !g.contact_sheet_enabled || saved == 0 {
        return None;
    }
    let cs_cfg = g.contact_sheet_config();
    let mut cs_slots: Vec<&FrameSlotData> = g
        .frames
        .iter()
        .filter(|s| {
            !matches!(s.state, FrameState::Passed | FrameState::Skipped)
                && !s.post_passed
                && (s.fine_img.is_some() || s.img.is_some())
        })
        .collect();
    cs_slots.sort_by_key(|s| s.frame);
    let mut cs_frames = Vec::with_capacity(cs_slots.len());
    for s in cs_slots {
        if let Some((fw, fh, ref rgb8)) = s.fine_img {
            cs_frames.push(sp500_core::contact_sheet::ContactFrame {
                frame: s.frame,
                w: fw,
                h: fh,
                rgb8: rgb8.clone(),
                current_orientation: Some(s.frontier.orientation),
                fns_label: s.fns_label.clone(),
            });
        } else if let Some(ref raw) = s.img {
            let active = raw.crop_135_prescan_active();
            let mut fp = s.frontier;
            fp.orientation = match cfg.mask {
                sp500_core::payload::ScanMask::Full135 | sp500_core::payload::ScanMask::XPan135 => {
                    sp500_core::render::Orientation::Rot90Cw
                }
                sp500_core::payload::ScanMask::Half135 => sp500_core::render::Orientation::Rot0,
            };
            let rend = sp500_core::export::renderer_for_with_base_mag_unit_and_tables(
                cfg.film,
                s.adjust,
                fp,
                g.roll_base,
                cfg.mag_rate_pct,
                cfg.unit_nega_input,
                cfg.frontier_tables.clone(),
            );
            let px16 = sp500_core::render::Renderer::render(&rend, &active);
            let (ow, oh) = fp.orientation.output_dims(active.w, active.h);
            cs_frames.push(sp500_core::contact_sheet::ContactFrame {
                frame: s.frame,
                w: ow,
                h: oh,
                rgb8: sp500_core::export::to8(&px16),
                current_orientation: Some(fp.orientation),
                fns_label: s.fns_label.clone(),
            });
        }
    }
    let roll_dx_display = g.roll_dx.as_ref().map(|d| d.display_name.clone());
    let (cs_path, cs_files) = generate_contact_sheet_from_frames(
        &cs_frames,
        &cs_cfg,
        cfg,
        roll_dx_display.as_deref(),
        done_date,
        goal_dir,
        log,
    );
    g.saved_files.extend(cs_files);
    cs_path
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
        cfg.eject_at_end = true;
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
        let frontier_tables_dir = frontier_data_dir();
        let (loaded_frontier_tables, use_frontier_tables) = if cfg!(test) {
            (None, saved.use_frontier_tables)
        } else if let Ok(env_dir) = std::env::var("SP500_FRONTIER_DATA_DIR") {
            let trimmed = env_dir.trim();
            if !trimmed.is_empty() {
                let t = sp500_core::frontier_tables::FrontierTables::load_from_dir(std::path::Path::new(trimmed));
                if !t.is_empty() {
                    let s = t.summary();
                    log.note(format!(
                        "DESKTOP frontier-tables: loaded {}/4 official tables from SP500_FRONTIER_DATA_DIR ({trimmed})",
                        s.loaded_count
                    ));
                    (Some(Arc::new(t)), true)
                } else {
                    (None, saved.use_frontier_tables)
                }
            } else {
                (None, saved.use_frontier_tables)
            }
        } else {
            let t = sp500_core::frontier_tables::FrontierTables::load_from_dir(&frontier_tables_dir);
            if !t.is_empty() {
                let s = t.summary();
                log.note(format!(
                    "DESKTOP frontier-tables: found {}/4 official tables in {} (enabled={})",
                    s.loaded_count,
                    frontier_tables_dir.display(),
                    saved.use_frontier_tables
                ));
                (Some(Arc::new(t)), saved.use_frontier_tables)
            } else {
                (None, saved.use_frontier_tables)
            }
        };
        cfg.frontier_tables = if use_frontier_tables {
            loaded_frontier_tables.clone()
        } else {
            None
        };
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
            roll_dx: None,
            roll_dx_core: None,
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
            last_ready_carrier_kind: None,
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
            frames: vec![],
            saved_files: vec![],
            deferred_export: saved.deferred_export,
            use_frontier_tables,
            frontier_tables_dir,
            loaded_frontier_tables,
            roll_deferred_export: false,
            roll_cache_dir: None,
            roll_export_cfg: None,
            export_progress: None,
            next_bg_export_id: 1,
            roll_cache_seq: 0,
            bg_exports: vec![],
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
            bg_export_queue: Arc::new(BgExportQueue::new()),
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
        if let Ok(mut g) = self.inner.try_lock() {
            g.cleanup_roll_cache();
        }
    }

    pub fn import_frontier_tables_from_dir(&self, src_dir: &std::path::Path) -> Result<SnapshotDto, String> {
        let dst_dir = {
            let g = self.inner.lock().unwrap();
            g.frontier_tables_dir.clone()
        };
        let (tables, count) = sp500_core::frontier_tables::FrontierTables::import_from_dir(src_dir, &dst_dir)?;
        let summary = tables.summary();
        let arc = Arc::new(tables);
        {
            let mut g = self.inner.lock().unwrap();
            g.loaded_frontier_tables = Some(arc);
            g.use_frontier_tables = true;
            g.sync_frontier_tables_cfg();
            g.status = format!(
                "Imported {count} official Frontier S2 table file(s) ({}/4 loaded) — exact Frontier mode enabled.",
                summary.loaded_count
            );
            g.status_kind = StatusKind::Ok;
        }
        self.save_persistent_settings();
        Ok(self.snapshot())
    }

    pub fn clear_frontier_tables(&self) -> Result<SnapshotDto, String> {
        let dst_dir = {
            let g = self.inner.lock().unwrap();
            g.frontier_tables_dir.clone()
        };
        sp500_core::frontier_tables::FrontierTables::clear_dir(&dst_dir)
            .map_err(|e| format!("Failed to clear Frontier tables folder: {e}"))?;
        {
            let mut g = self.inner.lock().unwrap();
            g.loaded_frontier_tables = None;
            g.use_frontier_tables = false;
            g.sync_frontier_tables_cfg();
            g.status = "Cleared official Frontier S2 tables — reverted to clean-room renderer.".into();
            g.status_kind = StatusKind::Info;
        }
        self.save_persistent_settings();
        Ok(self.snapshot())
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
            deferred_export: g.deferred_export,
            use_frontier_tables: g.use_frontier_tables,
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
            deferred_export: g.deferred_export,
            use_frontier_tables: g.use_frontier_tables,
            frontier_tables_status: g.frontier_tables_status(),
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
            if matches!(st, FrameState::Queued | FrameState::Scanning | FrameState::Done | FrameState::Passed | FrameState::Skipped) {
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
                state: state_slug(st).into(),
                state_label: st.label().into(),
                has_image: slot.img.is_some() || slot.fine_proxy.is_some() || slot.fine_img.is_some(),
                has_fine_image: slot.fine_proxy.is_some() || slot.fine_img.is_some(),
                tone_editable: g.is_frame_tone_editable(slot),
                position_editable: g.is_frame_position_editable(slot),
                passable: g.is_frame_passable(slot),
                width,
                height,
                fine_width,
                fine_height,
                has_ir,
                adjust: slot.adjust.into(),
                frontier: slot.frontier.into(),
                metrics: slot.adjust.into(),
                frame_shift: slot.frame_shift,
                fns_code: slot.fns_code,
                fns_label: slot.fns_label.clone(),
                outputs: slot.outputs.clone(),
                error: slot.error.clone(),
            });
        }

        let prescan_resolution = frames
            .iter()
            .find(|f| f.has_image && f.width > 0 && f.height > 0)
            .map(|f| format!("{}×{}", f.width, f.height));

        SnapshotDto {
            version: env!("CARGO_PKG_VERSION").into(),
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
            roll_dx: g.roll_dx.clone(),
            unit_id: g.unit_id.clone(),
            unit_profile: g.unit_profile.clone(),
            watch_lines: g.watch_lines.clone(),
            discovered_frames: g.discovered_frames,
            prescanned_count,
            confirmed_count,
            done_count,
            passed_count,
            roll_deferred_export: g.roll_deferred_export,
            export_done: g
                .export_progress
                .map(|p| p.0)
                .or_else(|| {
                    g.bg_exports
                        .iter()
                        .find(|j| j.status == "exporting")
                        .map(|j| j.done)
                })
                .unwrap_or(0),
            export_total: g
                .export_progress
                .map(|p| p.1)
                .or_else(|| {
                    g.bg_exports
                        .iter()
                        .find(|j| j.status == "exporting")
                        .map(|j| j.total)
                })
                .unwrap_or(0),
            bg_exports: g.bg_exports.clone(),
            bg_export_active: g
                .bg_exports
                .iter()
                .any(|j| j.status == "queued" || j.status == "exporting"),
            waiting_for,
            scanning,
            worker_frame: scanning.or(waiting_for),
            af_active: g.af_active,
            represcan_busy: g.represcan_busy,
            represcan_frame: g.represcan_frame,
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
                        if c.ready() && c.kind() != 0 {
                            inner.last_ready_carrier_kind = Some(c.kind());
                        }
                        if c.is_mfc() {
                            if let Some(m) = c.mfc_scan_mask() {
                                if inner.active_mask != m || inner.cfg.mask != m {
                                    inner.active_mask = m;
                                    inner.cfg.mask = m;
                                    inner.apply_active_format();
                                }
                            }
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
                        if c.ready() && c.kind() != 0 {
                            inner.last_ready_carrier_kind = Some(c.kind());
                        }
                        if c.is_mfc() {
                            if let Some(m) = c.mfc_scan_mask() {
                                if inner.active_mask != m || inner.cfg.mask != m {
                                    inner.active_mask = m;
                                    inner.cfg.mask = m;
                                    inner.apply_active_format();
                                }
                            }
                        }
                        inner.carrier = Some(c.into());
                    }
                }
                ec::IND_FILM_135 | ec::IND_FILM_240 => {
                    live_film = Some(ec::name(e.ec).to_string());
                }
                ec::IND_MSG_DISPLAY => {
                    if let Some(msg) = sp500_core::status::MsgDisplay::decode(&e.payload) {
                        let removed = msg.info().map_or(msg.msg == 0x14b4, |i| {
                            i.category == sp500_core::status::ErrorCategory::CarrierRemoved
                        });
                        if removed {
                            live_film = None;
                        }
                    }
                }
                _ => {}
            }
        }
        if rd.carrier_link_error {
            live_film = None;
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
                if inner.backend == BackendKind::Usb && id.set_date.is_set() {
                    if let Some(dir) = inner.cfg.unit_dir.as_deref() {
                        if matches!(idfile::load_unit_file(dir, id.serial), Ok(None)) {
                            let _ = idfile::save_unit_file(dir, &u.bytes);
                        }
                    }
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
            let mut pending_swap: Option<(bool, sp500_core::payload::ScanMask, FilmType, (u16, u16), bool, u16, String)> = None;
            {
                let mut g = inner.lock().unwrap();
                if g.busy || !g.connected {
                    continue;
                }
                let prev_film = g.film_detected.clone();
                let prev_err = g.carrier_link_error;
                let prev_sync = g.carrier_syncing;
                let prev_errors = g.active_errors.clone();
                let prev_reid = g.carrier_needs_reidentify;
                let prev_ready = g.ready_for_prescan;
                let prev_kind = g.last_ready_carrier_kind;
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
                        if c.is_mfc() {
                            if let Some(m) = c.mfc_scan_mask() {
                                if g.active_mask != m || g.cfg.mask != m {
                                    g.active_mask = m;
                                    g.cfg.mask = m;
                                    g.apply_active_format();
                                    changed = true;
                                }
                            }
                        }
                        if c.ready() && c.kind() != 0 {
                            let swapped = prev_kind.is_some() && prev_kind != Some(c.kind());
                            if swapped && !g.film_jam_locked && !r.carrier_link_error && !r.carrier_syncing {
                                let allow = g.allow_hw || g.backend == BackendKind::Mock;
                                let target_mask = if c.is_mfc() {
                                    c.mfc_scan_mask().unwrap_or(sp500_core::payload::ScanMask::Full135)
                                } else {
                                    sp500_core::payload::ScanMask::Full135
                                };
                                let label = if c.is_mfc() {
                                    c.mfc_mask_name().to_string()
                                } else {
                                    c.kind_name().to_string()
                                };
                                pending_swap = Some((
                                    allow,
                                    target_mask,
                                    g.cfg.film,
                                    g.cfg.afc_feed,
                                    g.cfg.fixed_feed_mode,
                                    c.kind(),
                                    label,
                                ));
                            } else {
                                g.last_ready_carrier_kind = Some(c.kind());
                            }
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
                    if ((!prev_err && g.carrier_link_error)
                        || (prev_kind.is_some()
                            && r.carrier.map_or(false, |c| c.ready() && c.kind() != 0 && Some(c.kind()) != prev_kind)))
                        && (!g.frames.is_empty() || g.phase != Phase::Idle || g.roll_stage != RollStageDto::Idle)
                    {
                        g.return_to_start_screen();
                        changed = true;
                    }
                    let was_recovering = matches!(
                        prev_stage,
                        CarrierRecoveryStage::CarrierRemoved | CarrierRecoveryStage::Syncing
                    ) || (prev_stage == CarrierRecoveryStage::FilmStuck && g.carrier_removed_seen);
                    if was_recovering
                        && !g.carrier_link_error
                        && !g.carrier_syncing
                        && r.carrier.map_or(false, |c| c.ready())
                    {
                        if g.film_jam_locked && (film.is_some() || r.film_jam_active) {
                            // Put back WITH film still inside: require removing the tray again.
                            g.carrier_removed_seen = false;
                            g.status = "Film still detected in carrier — remove the carrier tray again, clear all film, and firmly reinstall empty.".into();
                            g.status_kind = StatusKind::Error;
                        } else if pending_swap.is_none() {
                            g.carrier_needs_reidentify = true;
                            g.status = "Film carrier reinstalled and confirmed empty — click Confirm Normal (or Re-identify & Calibrate) to unlock scanning.".into();
                            g.status_kind = StatusKind::Ok;
                        }
                    }
                }
                g.film_detected = if g.carrier_link_error { None } else { film.clone() };
                let next_stage = compute_carrier_recovery_stage(&g);
                g.ready_for_prescan = g.initialized
                    && rd.as_ref().map_or(false, |r| r.ready_for_prescan())
                    && next_stage == CarrierRecoveryStage::None;
                if next_stage != prev_stage && pending_swap.is_none() {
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
                            if g.status_kind != StatusKind::Ok {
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
                    || g.ready_for_prescan != prev_ready
                    || next_stage != prev_stage
                {
                    changed = true;
                    if g.initialized && next_stage == CarrierRecoveryStage::None && pending_swap.is_none() {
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
            if let Some((allow, target_mask, film_ty, afc_feed, fixed_feed, new_kind, mask_label)) = pending_swap {
                if allow {
                    s.arming.allow_hw = true;
                    s.scanner.c.policy.allow_hw = true;
                    let sync_res = s.sync_swapped_carrier(target_mask, film_ty, afc_feed, fixed_feed);
                    s.scanner.c.policy.allow_hw = false;
                    s.arming.allow_hw = false;
                    let mut g = inner.lock().unwrap();
                    match sync_res {
                        Ok(new_rd) => {
                            g.carrier_needs_reidentify = false;
                            g.active_errors.clear();
                            g.carrier_link_error = false;
                            g.carrier_syncing = false;
                            g.calib_requested = true;
                            g.active_mask = s.active_mask;
                            g.cfg.mask = s.active_mask;
                            g.apply_active_format();
                            g.return_to_start_screen();
                            g.last_ready_carrier_kind = Some(new_kind);
                            g.ready_for_prescan = new_rd.ready_for_prescan();
                            g.status = if new_kind == 2 {
                                format!("Switched to MFC-10AR manual carrier ({mask_label}) — ready for manual scanning.")
                            } else {
                                "Switched to NC-100AR regular film carrier — ready to scan (white calibration recommended).".into()
                            };
                            g.status_kind = StatusKind::Ok;
                            changed = true;
                        }
                        Err(_) => {
                            g.last_ready_carrier_kind = Some(new_kind);
                            g.carrier_needs_reidentify = true;
                            changed = true;
                        }
                    }
                } else {
                    let mut g = inner.lock().unwrap();
                    g.last_ready_carrier_kind = Some(new_kind);
                    g.carrier_needs_reidentify = true;
                    changed = true;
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
        if rd.carrier_link_error {
            inner.film_detected = None;
            inner.roll_dx = None;
            inner.roll_dx_core = None;
        } else if let Some(f) = rd.film {
            if inner.film_detected.is_none() {
                inner.film_detected = Some(ec::name(f).to_string());
            }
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
            g.roll_dx = None;
            g.roll_dx_core = None;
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
                        MockScenario::Mfc10ar => {
                            mock::MockScanner::mfc_10ar()
                                .with_fine_delay(mock_fine_ms)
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
            let mut connected_ok = false;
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
                        connected_ok = g.connected;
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
                            g.status = if rep.initialized {
                                "Carrier link error (0x14b4): remove and firmly re-seat the empty film carrier (stay connected so carrier uploads finish), then click Wait & Re-sync or Confirm Normal.".into()
                            } else {
                                "Carrier link error (0x14b4): remove and firmly re-seat the film carrier, then reconnect.".into()
                            };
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
            if connected_ok || emit_ready.is_some() {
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
            g.cleanup_roll_cache();
            let mut cfg = g.cfg.clone();
            if g.backend == BackendKind::Mock {
                cfg.settle_ms = 350;
                cfg.film_wait_ms = 1200;
            }
            let use_deferred = g.deferred_export;
            g.roll_deferred_export = use_deferred;
            g.export_progress = None;
            if use_deferred {
                g.roll_cache_seq += 1;
                let nonce = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.as_nanos())
                    .unwrap_or(0);
                let cache_dir = std::env::temp_dir().join(format!(
                    "sp500-native-cache-{}-{}-{nonce}",
                    std::process::id(),
                    g.roll_cache_seq
                ));
                g.roll_cache_dir = Some(cache_dir.clone());
                cfg.deferred_export = true;
                cfg.cache_dir = Some(cache_dir);
            } else {
                cfg.deferred_export = false;
                cfg.cache_dir = None;
            }
            let sh = scanflow::new_pipeline(cfg.frames);
            g.shared = Some(sh.clone());
            g.discovered_frames = None;
            g.waiting_for = None;
            g.scanning = None;
            g.represcan_busy = false;
            g.represcan_frame = None;
            // Start empty: frames are discovered dynamically during intake prescan (any frame number).
            g.frames.clear();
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
            g.roll_dx = None;
            g.roll_dx_core = None;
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
                            Event::FineStart { frame } => *last_step_cb.lock().unwrap() = format!("Fine scan frame F{frame:02}"),
                            Event::AfStatus { active: true, frame } => *last_step_cb.lock().unwrap() = format!("Auto-focus frame F{frame:02}"),
                            _ => {}
                        }
                        let mut frame_ready: Option<u32> = None;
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
                                Event::CarrierStatus(c) => {
                                    if c.ready() && c.kind() != 0 {
                                        g.last_ready_carrier_kind = Some(c.kind());
                                    }
                                    if c.is_mfc() {
                                        if let Some(m) = c.mfc_scan_mask() {
                                            if g.active_mask != m || g.cfg.mask != m {
                                                g.active_mask = m;
                                                g.cfg.mask = m;
                                                g.apply_active_format();
                                            }
                                        }
                                    }
                                    g.carrier = Some(CarrierDto::from(c));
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
                                Event::DxDetected(dx) => {
                                    log.note(format!("DX detected: {}", dx.badge_text()));
                                    g.roll_dx_core = Some(dx.clone());
                                    g.roll_dx = Some(DxInfoDto::from(&dx));
                                }
                                Event::Prescan { frame, img, fns_raw, fns_label } => {
                                    g.insert_prompt = None;
                                    g.align_prompt = None;
                                    g.align_auto_failed = false;
                                    if g.carrier.as_ref().map_or(false, |c| c.is_mfc) {
                                        g.phase = Phase::Adjusting;
                                        g.roll_stage = RollStageDto::Adjusting;
                                    } else {
                                        g.roll_stage = RollStageDto::Prescanning;
                                    }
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
                                        slot.fns_code = fns_raw;
                                        slot.fns_label = fns_label;
                                        slot.state = FrameState::Prescanned;
                                    } else {
                                        let default_fp = g.cfg.frontier;
                                        g.frames.push(FrameSlotData {
                                            frame,
                                            img: Some(img),
                                            fine_img: None,
                                            fine_proxy: None,
                                            fine_cache_path: None,
                                            fine_pack_info: None,
                                            fine_had_ir: false,
                                            fine_raw_cache_paths: vec![],
                                            post_passed: false,
                                            fine_full_dims: None,
                                            adjust: Adjust::default(),
                                            frontier: default_fp,
                                            frame_shift: auto_shift,
                                            img_shift_001mm: 0,
                                            center_offset_ccd: center_off,
                                            fns_code: fns_raw,
                                            fns_label,
                                            state: FrameState::Prescanned,
                                            outputs: vec![],
                                            error: None,
                                        });
                                        g.frames.sort_by_key(|s| s.frame);
                                    }
                                    if g.cfg.film == FilmType::ColorNeg {
                                        let refs: Vec<&Frame10> = g.frames.iter().filter_map(|s| s.img.as_ref()).collect();
                                        let ft = g.active_frontier_tables();
                                        g.roll_base = RollBaseDensity::estimate_from_prescans_with_tables(&refs, true, sp500_core::render::DEFAULT_NEGA_COLOR_BOOST, g.cfg.unit_nega_input, ft.as_deref());
                                    }
                                    frame_ready = Some(frame);
                                }
                                Event::RePrescan { frame, img, shift_001mm } => {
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
                                        let ft = g.active_frontier_tables();
                                        g.roll_base = RollBaseDensity::estimate_from_prescans_with_tables(&refs, true, sp500_core::render::DEFAULT_NEGA_COLOR_BOOST, g.cfg.unit_nega_input, ft.as_deref());
                                    }
                                    g.status = format!(
                                        "Frame F{frame:02} positioned to {:+.2} mm",
                                        shift_001mm as f32 * 0.01
                                    );
                                    g.status_kind = StatusKind::Ok;
                                    frame_ready = Some(frame);
                                }
                                Event::RePrescanFailed { frame, error } => {
                                    g.represcan_busy = false;
                                    g.represcan_frame = None;
                                    g.status = format!("Frame F{frame:02} position shift failed: {error}");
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
                                        let ft = g.active_frontier_tables();
                                        g.roll_base = RollBaseDensity::estimate_from_prescans_with_tables(&refs, true, sp500_core::render::DEFAULT_NEGA_COLOR_BOOST, g.cfg.unit_nega_input, ft.as_deref());
                                    }
                                    let found = if g.frames.is_empty() {
                                        frames as usize
                                    } else {
                                        g.frames.len()
                                    };
                                    g.discovered_frames = Some(found);
                                    let range_desc = match (g.frames.first(), g.frames.last()) {
                                        (Some(lo), Some(hi)) => {
                                            format!("F{:02} → F{:02}", hi.frame, lo.frame)
                                        }
                                        _ => format!("{found} frames"),
                                    };
                                    g.status = format!(
                                        "Prescan complete — {found} frame(s) found. Adjust in reverse order ({range_desc}) and press Enter to confirm."
                                    );
                                    g.status_kind = StatusKind::Ok;
                                    if auto_demo && g.frames.len() >= 3 {
                                        auto_demo_frames = Some(g.frames.len() as u32);
                                    }
                                }
                                Event::Waiting { frame } => {
                                    g.waiting_for = Some(frame);
                                    g.status = format!(
                                        "Scanner waiting for Frame F{frame:02} — confirm with Enter"
                                    );
                                    g.status_kind = StatusKind::Warn;
                                }
                                Event::FineStart { frame } => {
                                    if g.waiting_for == Some(frame) {
                                        g.waiting_for = None;
                                    }
                                    g.scanning = Some(frame);
                                    if let Some(slot) = g.frames.iter_mut().find(|s| s.frame == frame) {
                                        slot.state = FrameState::Scanning;
                                    }
                                    g.status = format!("Fine scanning Frame F{frame:02}…");
                                    g.status_kind = StatusKind::Info;
                                }
                                Event::FinePreview { frame, full_w, full_h, w, h, rgb8 } => {
                                    if let Some(slot) = g.frames.iter_mut().find(|s| s.frame == frame) {
                                        slot.fine_img = Some((w, h, rgb8));
                                        slot.fine_full_dims = Some((full_w, full_h));
                                    }
                                    frame_ready = Some(frame);
                                }
                                Event::FineCached { frame, full_w, full_h, proxy, cache_path, pack_info, had_ir, raw_cache_paths } => {
                                    if let Some(slot) = g.frames.iter_mut().find(|s| s.frame == frame) {
                                        slot.fine_proxy = Some(proxy);
                                        slot.fine_full_dims = Some((full_w, full_h));
                                        slot.fine_cache_path = Some(cache_path);
                                        slot.fine_pack_info = Some(pack_info);
                                        slot.fine_had_ir = had_ir;
                                        slot.fine_raw_cache_paths = raw_cache_paths;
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
                                    if g.scanning == Some(frame) {
                                        g.scanning = None;
                                    }
                                    if let Some(slot) = g.frames.iter_mut().find(|s| s.frame == frame) {
                                        if !slot.post_passed {
                                            slot.state = FrameState::Done;
                                        }
                                        if slot.fine_proxy.is_some() || slot.fine_img.is_some() {
                                            frame_ready = Some(frame);
                                        }
                                    }
                                    g.status = if cfg.deferred_export {
                                        format!("Frame F{frame:02} scanned & cached (editable & passable)")
                                    } else {
                                        format!("Frame F{frame:02} fine scan written")
                                    };
                                    g.status_kind = StatusKind::Ok;
                                }
                                Event::AfStatus { active, frame } => {
                                    g.af_active = active;
                                    if active {
                                        g.status = format!("Auto-focusing film plane (Frame F{frame:02})…");
                                        g.status_kind = StatusKind::Info;
                                    }
                                }
                                Event::FramePassed { frame } => {
                                    if g.waiting_for == Some(frame) {
                                        g.waiting_for = None;
                                    }
                                    if let Some(slot) = g.frames.iter_mut().find(|s| s.frame == frame) {
                                        slot.state = FrameState::Skipped;
                                    }
                                    g.status = format!("Frame F{frame:02} skipped (PASS)");
                                    g.status_kind = StatusKind::Info;
                                }
                                Event::Done { saved } => {
                                    g.waiting_for = None;
                                    g.scanning = None;
                                    g.af_active = false;
                                    g.represcan_busy = false;
                                    g.represcan_frame = None;
                                    g.insert_prompt = None;
                                    g.align_prompt = None;
                                    g.align_auto_failed = false;
                                    let has_cached = g.frames.iter().any(|s| s.fine_cache_path.is_some());
                                    if cfg.deferred_export && (saved > 0 || has_cached) {
                                        let active_done = g
                                            .frames
                                            .iter()
                                            .filter(|s| s.state == FrameState::Done && !s.post_passed && s.fine_cache_path.is_some())
                                            .count();
                                        g.film_detected = None;
                                        g.phase = Phase::Adjusting;
                                        g.roll_stage = RollStageDto::Reviewing;
                                        g.roll_export_cfg = Some(cfg.clone());
                                        g.status = format!(
                                            "All {active_done} frame(s) scanned & film ejected — auto-saving in 10s (refine color/tone or PASS to adjust)."
                                        );
                                        g.status_kind = StatusKind::Ok;
                                    } else {
                                        if saved == 0 {
                                            g.cleanup_roll_cache();
                                        }
                                        g.phase = Phase::Finished;
                                        g.roll_stage = RollStageDto::Complete;
                                        let done_date = sp500_core::export::local_date();
                                        let goal_dir = cfg.effective_out_dir(&done_date);
                                        let contact_sheet_path = generate_roll_contact_sheet(
                                            &mut g, &cfg, saved, &done_date, &goal_dir, &log,
                                        );
                                        let summary = RollCompleteDto {
                                            roll: cfg.resolved_folder_name(&done_date),
                                            saved,
                                            out_dir: goal_dir.display().to_string(),
                                            file_count: g.saved_files.len(),
                                            ejected: cfg.eject_at_end,
                                            contact_sheet_path: contact_sheet_path.clone(),
                                        };
                                        g.last_roll_summary = Some(summary.clone());
                                        roll_complete_ev = Some(summary);
                                        let next_id = scanflow::next_order_id_wrapped_digits(cfg.meta.roll_id, cfg.meta.order_id_digits);
                                        let next_id_str = scanflow::format_order_id_digits(next_id, cfg.meta.order_id_digits);
                                        g.cfg.meta.roll_id = next_id;
                                        g.cfg.roll = next_id_str.clone();
                                        g.cfg.meta.folder_override = None;
                                        let ej_note = if cfg.eject_at_end { " · Film ejected" } else { " · Auto-eject off" };
                                        let cs_note = if contact_sheet_path.is_some() { " · Contact sheet saved" } else { "" };
                                        g.status = format!(
                                            "Roll complete — {saved} frame(s) written to {}{cs_note}{ej_note} (next order #{next_id_str} ready)",
                                            goal_dir.display()
                                        );
                                        g.status_kind = StatusKind::Ok;
                                    }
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
                            let eff_mask = if s.scanner.is_mfc() {
                                s.scanner
                                    .latest_carrier()
                                    .and_then(|c| c.mfc_scan_mask())
                                    .unwrap_or(sp500_core::payload::ScanMask::Full135)
                            } else {
                                cfg.mask
                            };
                            if (!s.film_mode_synced || s.active_film != cfg.film || s.active_mask != eff_mask)
                                && allow
                            {
                                if let Err(e) = s.apply_film_mode(eff_mask, cfg.film) {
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
                            if !s.scanner.is_mfc()
                                && (s.active_afc_feed != desired_feed || s.active_fixed_feed != desired_fixed_feed)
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
                        if s.scanner.is_mfc() {
                            return Ok(());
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

                    let is_mfc_session = s.scanner.is_mfc();
                    let cancelled_before_fine = sh.0.lock().unwrap().cancel;
                    let res = if is_mfc_session {
                        res.and_then(|_| s.run_mfc_roll(&cfg, &sh, Some(&frame_align), false, &mut handle_event))
                    } else if cancelled_before_fine {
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
                    let carrier_removed_or_swapped = {
                        let mut g = inner.lock().unwrap();
                        g.af_active = false;
                        Self::extract_telemetry_from_scanner(&mut g, &s.scanner);
                        let removed = g.carrier_link_error
                            || g.carrier_needs_reidentify
                            || s.scanner.is_mfc() != is_mfc_session;
                        if res.is_err() && (g.film_jam_locked || g.carrier_link_error) {
                            s.carrier_recovery_required = true;
                            s.roll_stage = sp500_core::controller::RollStage::Idle;
                        }
                        removed
                    };
                    if carrier_removed_or_swapped {
                        let mut g = inner.lock().unwrap();
                        let saved_n = res.as_ref().copied().unwrap_or_else(|_| g.saved_files.len());
                        g.return_to_start_screen();
                        g.status = if saved_n > 0 {
                            format!(
                                "Film carrier removed — finished current scan ({saved_n} frame(s) saved) and returned to start screen. Install a carrier to continue."
                            )
                        } else {
                            "Film carrier removed — scan finished and returned to start screen. Install a carrier to continue.".into()
                        };
                        g.status_kind = StatusKind::Warn;
                        if let Err(e) = &res {
                            log.note(format!("carrier removed/swapped ended roll cleanly: {e:?}"));
                        }
                    } else if let Err(e) = res {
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
                if g.roll_stage == RollStageDto::AligningFrame {
                    g.align_prompt = None;
                    g.align_auto_failed = false;
                    if g.frames.is_empty() {
                        g.roll_stage = RollStageDto::Idle;
                        g.phase = Phase::Idle;
                    } else {
                        g.roll_stage = RollStageDto::Complete;
                        g.phase = Phase::Finished;
                    }
                } else if g.roll_stage != RollStageDto::Reviewing
                    && matches!(g.phase, Phase::Prescanning | Phase::Adjusting)
                {
                    g.phase = Phase::Finished;
                }
                if !matches!(g.roll_stage, RollStageDto::Reviewing | RollStageDto::Exporting) {
                    g.cleanup_roll_cache();
                }
                g.busy = false;
            }
            state_ref.emit_snapshot(&app);
        });
    }

    /// Finalize a deferred-export roll from its lossless 10-bit temp cache into `goal_dir`
    /// using parallel multi-frame batch saving. Runs synchronously (retained for unit tests
    /// and direct callers); desktop UI uses [`Self::enqueue_finish_roll`] so the next roll can
    /// start immediately.
    pub fn run_finish_roll_export(
        &self,
        mut on_progress: impl FnMut() + Send,
    ) -> Result<RollCompleteDto, String> {
        let done_date = sp500_core::export::local_date();
        let job = {
            let mut g = self.inner.lock().unwrap();
            if g.busy {
                return Err("Scanner or export is busy.".into());
            }
            if g.roll_stage != RollStageDto::Reviewing {
                return Err("No scanned roll is waiting to be finalized.".into());
            }
            let roll_cfg = g
                .roll_export_cfg
                .clone()
                .unwrap_or_else(|| g.cfg.clone());
            let goal_dir = roll_cfg.effective_out_dir(&done_date);
            let roll_label = roll_cfg.resolved_folder_name(&done_date);
            let mut items: Vec<BgExportItem> = g
                .frames
                .iter()
                .filter(|s| s.state == FrameState::Done && !s.post_passed && s.fine_cache_path.is_some())
                .map(|s| BgExportItem {
                    frame: s.frame,
                    adjust: s.adjust,
                    frontier: s.frontier,
                    fns_label: s.fns_label.clone(),
                    cache_path: s.fine_cache_path.clone().unwrap(),
                    pack_info: s.fine_pack_info.unwrap_or(sp500_core::packed::PackInfo {
                        xsize: 0,
                        ysize: 0,
                        dummy: 0,
                        planes: if s.fine_had_ir { 4 } else { 3 },
                    }),
                    had_ir: s.fine_had_ir,
                    raw_cache_paths: s.fine_raw_cache_paths.clone(),
                })
                .collect();
            items.sort_by_key(|it| it.frame);
            let total = items.len();
            g.busy = true;
            g.roll_stage = RollStageDto::Exporting;
            g.export_progress = Some((0, total));
            g.status = format!("Saving finalized roll (0/{total})…");
            g.status_kind = StatusKind::Info;
            BgRollExportJob {
                job_id: 0,
                roll_cfg,
                done_date: done_date.clone(),
                goal_dir,
                roll_label,
                roll_base: g.roll_base,
                roll_dx_core: g.roll_dx_core.clone(),
                roll_dx_display: g.roll_dx.as_ref().map(|d| d.display_name.clone()),
                cache_dir: None, // kept in g.roll_cache_dir and cleaned below
                contact_sheet_enabled: g.contact_sheet_enabled,
                contact_sheet_cfg: g.contact_sheet_config(),
                items,
            }
        };
        on_progress();

        let on_progress_mx = Mutex::new(&mut on_progress);
        let inner_ref = &self.inner;
        let export_res = export_cached_items_parallel(&job, Some(1440), &|done, total, frame| {
            {
                let mut g = inner_ref.lock().unwrap();
                g.export_progress = Some((done, total));
                g.status = format!("Saving finalized roll ({done}/{total}) — F{frame:02}…");
                g.status_kind = StatusKind::Info;
            }
            (on_progress_mx.lock().unwrap())();
        });

        let outs = match export_res {
            Ok(o) => o,
            Err(msg) => {
                self.log.err(&msg);
                {
                    let mut g = self.inner.lock().unwrap();
                    g.busy = false;
                    g.roll_stage = RollStageDto::Reviewing;
                    g.export_progress = None;
                    g.status = msg.clone();
                    g.status_kind = StatusKind::Error;
                }
                (on_progress_mx.lock().unwrap())();
                return Err(msg);
            }
        };

        let saved = outs.len();
        let summary = {
            let mut g = self.inner.lock().unwrap();
            for out in outs {
                if let Some(slot) = g.frames.iter_mut().find(|s| s.frame == out.frame) {
                    if let Some(pv) = out.preview {
                        slot.fine_img = Some((pv.w, pv.h, pv.rgb8));
                        slot.fine_full_dims = Some((pv.full_w, pv.full_h));
                    }
                    for p in &out.paths {
                        slot.outputs.push(p.display().to_string());
                    }
                }
                for p in out.paths {
                    let path_str = p.display().to_string();
                    let name = p
                        .file_name()
                        .and_then(|s| s.to_str())
                        .unwrap_or("")
                        .to_string();
                    let kind = classify_output(&p).to_string();
                    g.saved_files.push(SavedFileDto {
                        frame: out.frame,
                        path: path_str,
                        name,
                        kind,
                    });
                }
            }
            let contact_sheet_path = if saved > 0 {
                generate_roll_contact_sheet(
                    &mut g,
                    &job.roll_cfg,
                    saved,
                    &job.done_date,
                    &job.goal_dir,
                    &self.log,
                )
            } else {
                None
            };
            let summary = RollCompleteDto {
                roll: job.roll_label.clone(),
                saved,
                out_dir: job.goal_dir.display().to_string(),
                file_count: g.saved_files.len(),
                ejected: job.roll_cfg.eject_at_end,
                contact_sheet_path: contact_sheet_path.clone(),
            };
            g.last_roll_summary = Some(summary.clone());
            g.phase = Phase::Finished;
            g.roll_stage = RollStageDto::Complete;
            g.busy = false;
            g.cleanup_roll_cache();

            let next_id = scanflow::next_order_id_wrapped_digits(
                job.roll_cfg.meta.roll_id,
                job.roll_cfg.meta.order_id_digits,
            );
            let next_id_str =
                scanflow::format_order_id_digits(next_id, job.roll_cfg.meta.order_id_digits);
            g.cfg.meta.roll_id = next_id;
            g.cfg.roll = next_id_str.clone();
            g.cfg.meta.folder_override = None;
            let ej_note = if job.roll_cfg.eject_at_end {
                " · Film ejected"
            } else {
                " · Auto-eject off"
            };
            let cs_note = if contact_sheet_path.is_some() {
                " · Contact sheet saved"
            } else {
                ""
            };
            g.status = format!(
                "Roll complete — {saved} frame(s) written to {}{cs_note}{ej_note} (next order #{next_id_str} ready)",
                job.goal_dir.display()
            );
            g.status_kind = StatusKind::Ok;
            summary
        };
        self.save_persistent_settings();
        (on_progress_mx.lock().unwrap())();
        Ok(summary)
    }

    pub fn has_pending_bg_exports(&self) -> bool {
        let q = self.bg_export_queue.state.lock().unwrap();
        !q.pending.is_empty() || q.running_job_id.is_some()
    }

    pub fn wait_for_bg_exports(&self) {
        let mut q = self.bg_export_queue.state.lock().unwrap();
        while !q.pending.is_empty() || q.running_job_id.is_some() {
            q = self.bg_export_queue.cv.wait(q).unwrap();
        }
    }

    fn ensure_bg_export_worker(&self) {
        let mut q = self.bg_export_queue.state.lock().unwrap();
        if q.worker_started {
            self.bg_export_queue.cv.notify_all();
            return;
        }
        q.worker_started = true;
        drop(q);
        let state_ref = self.clone();
        let spawned = std::thread::Builder::new()
            .name("sp500-bg-export".into())
            .spawn(move || {
                state_ref.run_bg_export_worker_loop();
            });
        if spawned.is_err() {
            let mut q = self.bg_export_queue.state.lock().unwrap();
            q.worker_started = false;
            self.bg_export_queue.cv.notify_all();
        }
    }

    fn run_bg_export_worker_loop(&self) {
        loop {
            let job = {
                let mut q = self.bg_export_queue.state.lock().unwrap();
                while q.pending.is_empty() {
                    q = self.bg_export_queue.cv.wait(q).unwrap();
                }
                let job = q.pending.pop_front().unwrap();
                q.running_job_id = Some(job.job_id);
                job
            };

            let total = job.items.len();
            let job_id = job.job_id;
            let cpus = std::thread::available_parallelism()
                .map(|n| n.get())
                .unwrap_or(1);
            let (workers, per_frame_threads) =
                batch_export_plan(cpus, job.roll_cfg.mask, total);

            {
                let mut g = self.inner.lock().unwrap();
                if let Some(entry) = g.bg_exports.iter_mut().find(|j| j.job_id == job_id) {
                    entry.status = "exporting".into();
                    entry.done = 0;
                    entry.total = total;
                    entry.error = None;
                }
            }
            if let Some(app) = self.bg_export_queue.app() {
                self.emit_snapshot(&app);
            }

            let t0 = std::time::Instant::now();
            self.log.note(format!(
                "DESKTOP bg-export: starting roll '{}' ({total} frame(s), workers={workers}, per_frame_threads={per_frame_threads}) -> {}",
                job.roll_label,
                job.goal_dir.display()
            ));

            let pv_max = if job.contact_sheet_enabled {
                Some(960)
            } else {
                None
            };
            let state_cb = self.clone();
            let export_res = export_cached_items_parallel(&job, pv_max, &|done, _total, _frame| {
                {
                    let mut g = state_cb.inner.lock().unwrap();
                    if let Some(entry) = g.bg_exports.iter_mut().find(|j| j.job_id == job_id) {
                        entry.done = done;
                    }
                }
                if let Some(app) = state_cb.bg_export_queue.app() {
                    state_cb.emit_snapshot(&app);
                }
            });

            match export_res {
                Ok(outs) => {
                    let saved = outs.len();
                    let mut saved_files = Vec::new();
                    let mut cs_frames = Vec::new();
                    for out in &outs {
                        for p in &out.paths {
                            let path_str = p.display().to_string();
                            let name = p
                                .file_name()
                                .and_then(|s| s.to_str())
                                .unwrap_or("")
                                .to_string();
                            let kind = classify_output(p).to_string();
                            saved_files.push(SavedFileDto {
                                frame: out.frame,
                                path: path_str,
                                name,
                                kind,
                            });
                        }
                        if job.contact_sheet_enabled {
                            if let Some(ref pv) = out.preview {
                                cs_frames.push(sp500_core::contact_sheet::ContactFrame {
                                    frame: out.frame,
                                    w: pv.w,
                                    h: pv.h,
                                    rgb8: pv.rgb8.clone(),
                                    current_orientation: Some(out.orientation),
                                    fns_label: out.fns_label.clone(),
                                });
                            }
                        }
                    }

                    let (contact_sheet_path, cs_saved_files) = if job.contact_sheet_enabled && saved > 0 {
                        generate_contact_sheet_from_frames(
                            &cs_frames,
                            &job.contact_sheet_cfg,
                            &job.roll_cfg,
                            job.roll_dx_display.as_deref(),
                            &job.done_date,
                            &job.goal_dir,
                            &self.log,
                        )
                    } else {
                        (None, Vec::new())
                    };
                    saved_files.extend(cs_saved_files);

                    if let Some(ref dir) = job.cache_dir {
                        let _ = std::fs::remove_dir_all(dir);
                    }

                    let elapsed = t0.elapsed().as_secs_f32();
                    let summary = RollCompleteDto {
                        roll: job.roll_label.clone(),
                        saved,
                        out_dir: job.goal_dir.display().to_string(),
                        file_count: saved_files.len(),
                        ejected: job.roll_cfg.eject_at_end,
                        contact_sheet_path: contact_sheet_path.clone(),
                    };
                    {
                        let mut g = self.inner.lock().unwrap();
                        if let Some(entry) = g.bg_exports.iter_mut().find(|j| j.job_id == job_id) {
                            entry.status = "done".into();
                            entry.done = total;
                            entry.saved = saved;
                            entry.error = None;
                            entry.contact_sheet_path = contact_sheet_path.clone();
                        }
                        trim_bg_exports(&mut g.bg_exports);
                        if g.roll_stage == RollStageDto::Idle && !g.busy {
                            let cs_note = if contact_sheet_path.is_some() {
                                " · Contact sheet saved"
                            } else {
                                ""
                            };
                            g.saved_files = saved_files;
                            g.last_roll_summary = Some(summary.clone());
                            g.status = format!(
                                "Roll \"{}\" saved — {saved} frame(s) written to {}{cs_note} (parallel {elapsed:.1}s)",
                                job.roll_label,
                                job.goal_dir.display()
                            );
                            g.status_kind = StatusKind::Ok;
                        }
                    }
                    self.log.note(format!(
                        "DESKTOP bg-export: completed roll '{}' ({saved} frame(s), {} files) in {elapsed:.2}s",
                        job.roll_label,
                        summary.file_count
                    ));
                    if let Some(app) = self.bg_export_queue.app() {
                        self.emit_snapshot(&app);
                        let _ = app.emit("sp500:roll-complete", summary);
                    }
                }
                Err(msg) => {
                    self.log.err(&msg);
                    {
                        let mut q = self.bg_export_queue.state.lock().unwrap();
                        q.failed_jobs.push(job);
                    }
                    {
                        let mut g = self.inner.lock().unwrap();
                        if let Some(entry) = g.bg_exports.iter_mut().find(|j| j.job_id == job_id) {
                            entry.status = "error".into();
                            entry.error = Some(msg.clone());
                        }
                        if g.roll_stage == RollStageDto::Idle && !g.busy {
                            g.status = msg.clone();
                            g.status_kind = StatusKind::Error;
                        }
                    }
                    if let Some(app) = self.bg_export_queue.app() {
                        self.emit_snapshot(&app);
                    }
                }
            }

            {
                let mut q = self.bg_export_queue.state.lock().unwrap();
                q.running_job_id = None;
                self.bg_export_queue.cv.notify_all();
            }
        }
    }

    /// Snapshot the current `Reviewing` roll into an immutable background export job,
    /// transfer ownership of its temp cache directory, advance Order ID, and immediately
    /// return the scanner UI to Stage 2 so the operator can load the next roll.
    pub fn enqueue_finish_roll(&self, app: Option<AppHandle>) -> Result<u64, String> {
        self.bg_export_queue.set_app(app.clone());
        let done_date = sp500_core::export::local_date();
        let (job_opt, cache_to_delete_now) = {
            let mut g = self.inner.lock().unwrap();
            if g.busy {
                return Err("Scanner or export is busy.".into());
            }
            if g.roll_stage != RollStageDto::Reviewing {
                return Err("No scanned roll is waiting to be finalized.".into());
            }
            let roll_cfg = g
                .roll_export_cfg
                .take()
                .unwrap_or_else(|| g.cfg.clone());
            let goal_dir = roll_cfg.effective_out_dir(&done_date);
            let roll_label = roll_cfg.resolved_folder_name(&done_date);
            let mut items: Vec<BgExportItem> = g
                .frames
                .iter()
                .filter(|s| s.state == FrameState::Done && !s.post_passed && s.fine_cache_path.is_some())
                .map(|s| BgExportItem {
                    frame: s.frame,
                    adjust: s.adjust,
                    frontier: s.frontier,
                    fns_label: s.fns_label.clone(),
                    cache_path: s.fine_cache_path.clone().unwrap(),
                    pack_info: s.fine_pack_info.unwrap_or(sp500_core::packed::PackInfo {
                        xsize: 0,
                        ysize: 0,
                        dummy: 0,
                        planes: if s.fine_had_ir { 4 } else { 3 },
                    }),
                    had_ir: s.fine_had_ir,
                    raw_cache_paths: s.fine_raw_cache_paths.clone(),
                })
                .collect();
            items.sort_by_key(|it| it.frame);

            // CRITICAL: take ownership of cache_dir BEFORE return_to_start_screen() runs!
            let cache_dir = g.roll_cache_dir.take();
            let roll_base = g.roll_base;
            let roll_dx_core = g.roll_dx_core.clone();
            let roll_dx_display = g.roll_dx.as_ref().map(|d| d.display_name.clone());
            let contact_sheet_enabled = g.contact_sheet_enabled;
            let contact_sheet_cfg = g.contact_sheet_config();

            let next_id = scanflow::next_order_id_wrapped_digits(
                roll_cfg.meta.roll_id,
                roll_cfg.meta.order_id_digits,
            );
            let next_id_str =
                scanflow::format_order_id_digits(next_id, roll_cfg.meta.order_id_digits);
            g.cfg.meta.roll_id = next_id;
            g.cfg.roll = next_id_str.clone();
            g.cfg.meta.folder_override = None;

            g.return_to_start_screen();

            if items.is_empty() {
                g.status = format!(
                    "Roll \"{roll_label}\" finished — 0 frames saved (all passed; next order #{next_id_str} ready)"
                );
                g.status_kind = StatusKind::Ok;
                (None, cache_dir)
            } else {
                let job_id = g.next_bg_export_id;
                g.next_bg_export_id += 1;
                let total = items.len();
                g.bg_exports.push(BgExportJobDto {
                    job_id,
                    roll: roll_label.clone(),
                    out_dir: goal_dir.display().to_string(),
                    done: 0,
                    total,
                    status: "queued".into(),
                    error: None,
                    contact_sheet_path: None,
                    saved: 0,
                });
                trim_bg_exports(&mut g.bg_exports);
                g.status = format!(
                    "Queued \"{roll_label}\" ({total} frame(s)) for parallel background save — ready for Order #{next_id_str}"
                );
                g.status_kind = StatusKind::Info;
                let job = BgRollExportJob {
                    job_id,
                    roll_cfg,
                    done_date,
                    goal_dir,
                    roll_label,
                    roll_base,
                    roll_dx_core,
                    roll_dx_display,
                    cache_dir,
                    contact_sheet_enabled,
                    contact_sheet_cfg,
                    items,
                };
                (Some(job), None)
            }
        };

        if let Some(dir) = cache_to_delete_now {
            let _ = std::fs::remove_dir_all(dir);
        }

        self.save_persistent_settings();

        let job_id = if let Some(job) = job_opt {
            let id = job.job_id;
            {
                let mut q = self.bg_export_queue.state.lock().unwrap();
                q.pending.push_back(job);
            }
            self.ensure_bg_export_worker();
            id
        } else {
            0
        };

        if let Some(app_ev) = app {
            self.emit_snapshot(&app_ev);
        }
        Ok(job_id)
    }

    pub fn retry_bg_export(&self, job_id: u64, app: Option<AppHandle>) -> Result<(), String> {
        self.bg_export_queue.set_app(app.clone());
        let job = {
            let mut q = self.bg_export_queue.state.lock().unwrap();
            let pos = q
                .failed_jobs
                .iter()
                .position(|j| j.job_id == job_id)
                .ok_or_else(|| format!("Failed background export job #{job_id} not found."))?;
            q.failed_jobs.remove(pos)
        };
        let total = job.items.len();
        {
            let mut g = self.inner.lock().unwrap();
            if let Some(entry) = g.bg_exports.iter_mut().find(|j| j.job_id == job_id) {
                entry.status = "queued".into();
                entry.done = 0;
                entry.total = total;
                entry.error = None;
            }
        }
        {
            let mut q = self.bg_export_queue.state.lock().unwrap();
            q.pending.push_back(job);
        }
        self.ensure_bg_export_worker();
        if let Some(app_ev) = app {
            self.emit_snapshot(&app_ev);
        }
        Ok(())
    }

    pub fn dismiss_bg_export(&self, job_id: u64, app: Option<AppHandle>) -> Result<(), String> {
        {
            let q = self.bg_export_queue.state.lock().unwrap();
            if q.running_job_id == Some(job_id) || q.pending.iter().any(|j| j.job_id == job_id) {
                return Err("Cannot dismiss an active or queued background export.".into());
            }
        }
        let cache_to_remove = {
            let mut q = self.bg_export_queue.state.lock().unwrap();
            if let Some(pos) = q.failed_jobs.iter().position(|j| j.job_id == job_id) {
                q.failed_jobs.remove(pos).cache_dir
            } else {
                None
            }
        };
        if let Some(dir) = cache_to_remove {
            let _ = std::fs::remove_dir_all(dir);
        }
        {
            let mut g = self.inner.lock().unwrap();
            g.bg_exports.retain(|j| j.job_id != job_id);
        }
        if let Some(app_ev) = app {
            self.emit_snapshot(&app_ev);
        }
        Ok(())
    }

    pub fn spawn_finish_roll(&self, app: AppHandle) -> Result<(), String> {
        self.enqueue_finish_roll(Some(app)).map(|_| ())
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
                    let connected_ok;
                    {
                        let mut g = inner.lock().unwrap();
                        connected_ok = g.connected;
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
                    }
                    if connected_ok || emit_ready {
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
                        g.roll_dx = None;
                        g.roll_dx_core = None;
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
                        g.apply_active_format();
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
                        g.apply_active_format();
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
                        g.roll_dx = None;
                        g.roll_dx_core = None;
                        g.active_mask = s.active_mask;
                        g.cfg.mask = s.active_mask;
                        g.apply_active_format();
                        g.carrier_needs_reidentify = false;
                        g.ready_for_prescan = rd.ready_for_prescan();
                        if calibrate {
                            g.calibrated_this_session = true;
                            g.calib_requested = false;
                        }
                        if let Some(ref c) = g.carrier {
                            if c.ready && c.kind != 0 {
                                g.last_ready_carrier_kind = Some(c.kind);
                            }
                        }
                        g.return_to_start_screen();
                        g.status = format!(
                            "Carrier confirmed normal & ready for {} — you may insert film for the next roll.",
                            s.active_mask.label()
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
        let state_bg = self.clone();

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
            if state_bg.has_pending_bg_exports() {
                {
                    let mut g = inner.lock().unwrap();
                    g.status = "Waiting for background roll save(s) to finish before exiting…".into();
                    g.status_kind = StatusKind::Info;
                }
                state_bg.emit_snapshot(&app);
                log.note("DESKTOP exit_app: waiting for pending background roll export(s) to finish");
                state_bg.wait_for_bg_exports();
                log.note("DESKTOP exit_app: all background roll exports finished");
            }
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
                bg_export_queue: Arc::new(BgExportQueue::new()),
            };
            let mut emit = |e: Event| {
                {
                    let mut g = inner.lock().unwrap();
                    match e {
                        Event::Prescan { frame, img, fns_raw, fns_label } => {
                            if let Some(s) = g.frames.iter_mut().find(|s| s.frame == frame) {
                                s.img = Some(img);
                                s.fns_code = fns_raw;
                                s.fns_label = fns_label;
                                s.state = FrameState::Prescanned;
                            } else {
                                g.frames.push(FrameSlotData {
                                    frame,
                                    img: Some(img),
                                    fine_img: None,
                                    fine_proxy: None,
                                    fine_cache_path: None,
                                    fine_pack_info: None,
                                    fine_had_ir: false,
                                    fine_raw_cache_paths: vec![],
                                    post_passed: false,
                                    fine_full_dims: None,
                                    adjust: Adjust::default(),
                                    frontier: FrontierParams::default(),
                                    frame_shift: 0,
                                    img_shift_001mm: 0,
                                    center_offset_ccd: (0, 0),
                                    fns_code: fns_raw,
                                    fns_label,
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
                    fine_proxy: None,
                    fine_cache_path: None,
                    fine_pack_info: None,
                    fine_had_ir: false,
                    fine_raw_cache_paths: vec![],
                    post_passed: false,
                    fine_full_dims: None,
                    adjust: Adjust::default(),
                    frontier: FrontierParams::default(),
                    frame_shift: 0,
                    img_shift_001mm: 0,
                    center_offset_ccd: (0, 0),
                    fns_code: None,
                    fns_label: None,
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

        let mut s_feed = PersistentSettings::default();
        s_feed.afc_feed_full = 3795;
        s_feed.afc_feed_half = 1900;
        s_feed.fixed_feed_mode = true;
        let json_feed = serde_json::to_string(&s_feed).expect("serialize feed");
        let back_feed: PersistentSettings = serde_json::from_str(&json_feed).expect("deserialize feed");
        assert_eq!(back_feed.afc_feed_full, 3795);
        assert_eq!(back_feed.afc_feed_half, 1900);
        assert!(back_feed.fixed_feed_mode);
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
    fn apply_active_format_honors_custom_and_edited_presets() {
        use sp500_core::payload::ScanMask;
        use sp500_core::render::OutputTarget;

        let state = AppState::new();
        let mut g = state.inner.lock().unwrap();
        g.cfg.mask = ScanMask::Full135;

        // 1. Untouched built-in 4base keeps Base4 / Mode1 / 1840x1232
        g.active_format_id = "4base".into();
        g.apply_active_format();
        assert_eq!(g.cfg.output_def, OutputDefinition::Base4);
        assert_eq!(g.cfg.effective_resolution(), Resolution::Mode1);
        assert_eq!(
            g.cfg.effective_output_target(),
            Some(OutputTarget::Exact { short: 1232, long: 1840 })
        );

        // 2. Edited built-in 4base with stale output_def: "4base" honors edited W/H/Mode
        if let Some(p) = g.format_presets.iter_mut().find(|p| p.id == "4base") {
            p.scan_mode = "Mode2".into();
            p.target_short = 2400;
            p.target_long = 3600;
        }
        g.active_format_id = "4base".into();
        g.apply_active_format();
        assert_eq!(g.cfg.output_def, OutputDefinition::Native);
        assert_eq!(g.cfg.custom_target, Some(OutputTarget::Exact { short: 2400, long: 3600 }));
        assert_eq!(g.cfg.effective_resolution(), Resolution::Mode2);
        assert_eq!(
            g.cfg.effective_output_target(),
            Some(OutputTarget::Exact { short: 2400, long: 3600 })
        );

        // 3. Custom presets (2100x1400 Mode1/Mode2, 3600x2400 Mode2, 4500x3000 Mode2, swapped W<H)
        let mk_custom = |id: &str, mode: &str, s: usize, l: usize| ScanFormatPresetDto {
            id: id.into(),
            label: id.into(),
            output_def: "custom".into(),
            scan_mode: mode.into(),
            target_short: s,
            target_long: l,
            mag_rate_pct: 100,
            auto_center: false,
            visible: true,
            builtin: false,
        };
        g.format_presets.push(mk_custom("c_2100_m1", "Mode1", 1400, 2100));
        g.format_presets.push(mk_custom("c_2100_m2", "Mode2", 1400, 2100));
        g.format_presets.push(mk_custom("c_3600", "Mode2", 2400, 3600));
        g.format_presets.push(mk_custom("c_4500", "Mode2", 3000, 4500));
        g.format_presets.push(mk_custom("c_swapped", "Mode2", 3600, 2400));
        g.format_presets.push(mk_custom("c_zero", "Mode2", 0, 0));

        for (id, exp_res, exp_target) in [
            ("c_2100_m1", Resolution::Mode1, OutputTarget::Exact { short: 1400, long: 2100 }),
            ("c_2100_m2", Resolution::Mode2, OutputTarget::Exact { short: 1400, long: 2100 }),
            ("c_3600", Resolution::Mode2, OutputTarget::Exact { short: 2400, long: 3600 }),
            ("c_4500", Resolution::Mode2, OutputTarget::Exact { short: 3000, long: 4500 }),
            ("c_swapped", Resolution::Mode2, OutputTarget::Exact { short: 2400, long: 3600 }),
        ] {
            g.active_format_id = id.into();
            g.apply_active_format();
            assert_eq!(g.cfg.effective_resolution(), exp_res, "preset {id} mode");
            assert_eq!(g.cfg.effective_output_target(), Some(exp_target), "preset {id} target");
        }

        // 4. Custom preset with 0x0 falls back to Native (not Base16)
        g.active_format_id = "c_zero".into();
        g.apply_active_format();
        assert_eq!(g.cfg.output_def, OutputDefinition::Native);
        assert_eq!(g.cfg.custom_target, None);
        assert_eq!(g.cfg.effective_output_target(), None);
        assert_eq!(g.cfg.effective_resolution(), Resolution::Mode2);

        // 5. Switching mask updates custom_target cleanly
        g.active_format_id = "c_3600".into();
        g.cfg.mask = ScanMask::Half135;
        g.apply_active_format();
        assert_eq!(g.cfg.custom_target, Some(OutputTarget::LongEdge(3600)));

        g.cfg.mask = ScanMask::XPan135;
        g.apply_active_format();
        assert_eq!(g.cfg.custom_target, Some(OutputTarget::Exact { short: 2400, long: 6500 }));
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
                fine_proxy: None,
                fine_cache_path: None,
                fine_pack_info: None,
                fine_had_ir: false,
                fine_raw_cache_paths: vec![],
                post_passed: false,
                fine_full_dims: None,
                adjust: Adjust::default(),
                frontier: FrontierParams::default(),
                frame_shift: 0,
                img_shift_001mm: 0,
                center_offset_ccd: (0, 0),
                fns_code: None,
                fns_label: None,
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

    #[test]
    fn imported_unit_profile_is_checked_and_saved() {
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
        assert!(g.unit_profile.as_ref().unwrap().changes.is_empty());

        // the scanner later reports a blank setup date
        let mut blank = bytes.clone();
        blank[0x1c..0x20].fill(0);
        g.apply_unit_profile(file.serial, Some(&IdFile::decode(&blank).unwrap()));
        let changes = &g.unit_profile.as_ref().unwrap().changes;
        assert!(changes.len() == 1 && changes[0].starts_with("SetDate"), "{changes:?}");

        // an unknown scanner clears the active unit profile
        g.apply_unit_profile(1, None);
        assert!(g.unit_profile.is_none());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn multi_tick_0x14b4_and_w_sp_7001_clear_film_and_recover() {
        use sp500_core::capture::CaptureLog;
        use sp500_core::edb::Edb;
        use sp500_core::mock::MockScanner;
        use sp500_core::safety::Policy;
        use sp500_core::scanflow::Scanner;
        use sp500_core::session::EdbClient;
        use sp500_core::{ec, ids};

        let mut s: Scanner<crate::bridge::Link> = Scanner::new(EdbClient::with(
            Box::new(MockScanner::app()),
            Policy { allow_hw: true, allow_boot: true, dry_run: false },
            CaptureLog::memory(),
        ));
        // Film was loaded, then carrier pulled out (0x1388 W-SP-7001) -> stale film must clear
        s.c.state_history.push(Edb::new(ids::oid::GMB_MAIN, ids::oid::PC_SCANMAIN, ec::IND_FILM_135, vec![]));
        let mut msg = vec![0x34, 0x01, 0x31, 0x01, 0x34, 0x01, 0x13, 0x88];
        s.c.state_history.push(Edb::new(ids::oid::GMB_MAIN, ids::oid::PC_SCANMAIN, ec::IND_MSG_DISPLAY, msg.clone()));

        let state = AppState::new();
        let mut g = state.inner.lock().unwrap();
        AppState::extract_telemetry_from_scanner(&mut g, &s);
        assert!(g.carrier_link_error);
        assert!(g.film_detected.is_none(), "W-SP-7001 must clear stale film_detected");

        // Multi-tick: CarrierRemoved -> Syncing -> CarrierRemoved (even before 0xb105 ready clears 0x1388, never FilmStuck!)
        g.carrier_needs_reidentify = true;
        assert_eq!(compute_carrier_recovery_stage(&g), CarrierRecoveryStage::CarrierRemoved);
        g.carrier_link_error = false;
        g.carrier_syncing = true;
        assert_eq!(compute_carrier_recovery_stage(&g), CarrierRecoveryStage::Syncing);
        g.carrier_syncing = false;
        assert_eq!(compute_carrier_recovery_stage(&g), CarrierRecoveryStage::CarrierRemoved);
        // Once 0xb105 ready arrives, note_readiness clears CarrierRemoved active_errors -> ReadyToConfirm
        g.active_errors.clear();
        assert_eq!(compute_carrier_recovery_stage(&g), CarrierRecoveryStage::ReadyToConfirm);
        g.carrier_needs_reidentify = false;
        assert_eq!(compute_carrier_recovery_stage(&g), CarrierRecoveryStage::None);

        // And apply_readiness never restores stale rd.film when carrier_link_error is true
        msg[6..8].copy_from_slice(&0x14b4u16.to_be_bytes());
        s.c.state_history.push(Edb::new(ids::oid::GMB_MAIN, ids::oid::PC_SCANMAIN, ec::IND_MSG_DISPLAY, msg));
        let rd = s.settle(10).unwrap();
        assert!(rd.carrier_link_error);
        AppState::apply_readiness(&mut g, &rd);
        assert!(g.film_detected.is_none());
    }

    #[test]
    fn apply_unit_profile_loads_nega_input_profile_from_saved_idfile() {
        let dir = std::env::temp_dir().join(format!("sp500-bridge-unit-prof-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let bytes = sp500_core::idfile::synthetic();
        let file = IdFile::decode(&bytes).unwrap();
        let expected = file.nega_input_profile().expect("synthetic profile");
        idfile::save_unit_file(&dir, &bytes).unwrap();

        let state = AppState::new();
        {
            let mut g = state.inner.lock().unwrap();
            g.cfg.unit_dir = Some(dir.clone());
            assert!(g.cfg.unit_nega_input.is_none());
            g.apply_unit_profile(file.serial, None);
            assert_eq!(g.cfg.unit_nega_input, Some(expected));
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn return_to_start_screen_and_carrier_swap_sync_mask() {
        use sp500_core::capture::CaptureLog;
        use sp500_core::edb::Edb;
        use sp500_core::mock::MockScanner;
        use sp500_core::safety::Policy;
        use sp500_core::scanflow::Scanner;
        use sp500_core::session::EdbClient;
        use sp500_core::{ec, ids};

        let state = AppState::new();
        let mut g = state.inner.lock().unwrap();
        g.phase = Phase::Adjusting;
        g.roll_stage = RollStageDto::AligningFrame;
        g.align_prompt = Some("MFC live".into());
        g.discovered_frames = Some(3);
        g.waiting_for = Some(1);
        g.scanning = Some(1);
        let fp = g.cfg.frontier;
        g.frames.push(FrameSlotData {
            frame: 1,
            img: None,
            fine_img: None,
            fine_proxy: None,
            fine_cache_path: None,
            fine_pack_info: None,
            fine_had_ir: false,
            fine_raw_cache_paths: vec![],
            post_passed: false,
            fine_full_dims: None,
            adjust: Adjust::default(),
            frontier: fp,
            frame_shift: 0,
            img_shift_001mm: 0,
            center_offset_ccd: (0, 0),
            fns_code: None,
            fns_label: None,
            state: FrameState::Prescanned,
            outputs: vec![],
            error: None,
        });
        g.return_to_start_screen();
        assert_eq!(g.phase, Phase::Idle);
        assert_eq!(g.roll_stage, RollStageDto::Idle);
        assert!(g.frames.is_empty());
        assert!(g.align_prompt.is_none());
        assert!(g.waiting_for.is_none());
        assert!(g.scanning.is_none());

        // MFC-10AR 135H status block syncs active_mask & cfg.mask to Half135 and sets last_ready_carrier_kind = 2
        let mut s: Scanner<crate::bridge::Link> = Scanner::new(EdbClient::with(
            Box::new(MockScanner::mfc_10ar()),
            Policy { allow_hw: true, allow_boot: true, dry_run: false },
            CaptureLog::memory(),
        ));
        let mut mfc_st = vec![0u8; 0x44];
        mfc_st[4..0x20].copy_from_slice(&[
            0, 0, 0, 0, 0x22, 0x01, 0, 0, 0, 0, 0x10, 0x50, 0xff, 0xff, 0x00, 0x0e,
            0x80, 0x80, 0x17, 0x09, 0, 0, 0, 0, 0, 0, 0, 0,
        ]);
        s.c.state_history.push(Edb::new(ids::oid::GMB_MAIN, ids::oid::PC_SCANMAIN, ec::IND_STATE, mfc_st));
        AppState::extract_telemetry_from_scanner(&mut g, &s);
        assert_eq!(g.last_ready_carrier_kind, Some(2));
        assert_eq!(g.active_mask, sp500_core::payload::ScanMask::Half135);
        assert_eq!(g.cfg.mask, sp500_core::payload::ScanMask::Half135);

        // Swapping to NC-100AR (kind == 1, ready) updates last_ready_carrier_kind -> 1
        let mut afc_st = vec![0u8; 0x44];
        afc_st[4..0x20].copy_from_slice(&[
            0, 0, 0, 0, 0x12, 0x01, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
            0, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0, 0,
        ]);
        s.c.state_history.push(Edb::new(ids::oid::GMB_MAIN, ids::oid::PC_SCANMAIN, ec::IND_STATE, afc_st));
        AppState::extract_telemetry_from_scanner(&mut g, &s);
        assert_eq!(g.last_ready_carrier_kind, Some(1));
        assert!(!g.carrier.as_ref().unwrap().is_mfc);
    }

    #[test]
    fn persistent_settings_deferred_export_defaults_true_and_roundtrips() {
        let p = std::env::temp_dir().join(format!("sp500-def-settings-{}.json", std::process::id()));
        let _ = std::fs::remove_file(&p);

        std::fs::write(&p, r#"{"order_id": 12}"#).unwrap();
        let legacy = PersistentSettings::load_from(&p);
        assert!(legacy.deferred_export);

        let s = PersistentSettings {
            deferred_export: false,
            ..Default::default()
        };
        s.save_to(&p).unwrap();
        let loaded = PersistentSettings::load_from(&p);
        assert!(!loaded.deferred_export);
        let _ = std::fs::remove_file(&p);
    }

    #[test]
    fn deferred_export_post_scan_grading_and_finish_roll() {
        let out_dir = std::env::temp_dir().join(format!("sp500-post-grade-out-{}", std::process::id()));
        let cache_dir = std::env::temp_dir().join(format!("sp500-post-grade-cache-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&out_dir);
        let _ = std::fs::remove_dir_all(&cache_dir);
        std::fs::create_dir_all(&cache_dir).unwrap();

        let state = AppState::new();
        let (w, h) = (80usize, 60usize);
        let frame_img = Frame10 { w, h, rgb: vec![420u16; w * h * 3], ir: None };
        let pi = sp500_core::packed::PackInfo { xsize: w, ysize: h, dummy: 0, planes: 3 };
        let cache_path = cache_dir.join("frame_001.sp500raw");
        sp500_core::export::write_cached_frame10(&cache_path, &frame_img, &pi, false).unwrap();

        let start_order_id;
        {
            let mut g = state.inner.lock().unwrap();
            start_order_id = g.cfg.meta.roll_id;
            g.cfg.out_dir = out_dir.clone();
            g.cfg.meta.use_roll_subfolder = false;
            g.cfg.write_sidecar = true;
            g.deferred_export = true;
            g.roll_deferred_export = true;
            g.roll_cache_dir = Some(cache_dir.clone());
            g.roll_export_cfg = Some(g.cfg.clone());
            g.phase = Phase::Adjusting;
            g.roll_stage = RollStageDto::Reviewing;
            g.frames.push(FrameSlotData {
                frame: 1,
                img: None,
                fine_img: None,
                fine_proxy: Some(frame_img.clone()),
                fine_cache_path: Some(cache_path),
                fine_pack_info: Some(pi),
                fine_had_ir: false,
                fine_raw_cache_paths: vec![],
                post_passed: false,
                fine_full_dims: Some((w, h)),
                adjust: Adjust::default(),
                frontier: FrontierParams::default(),
                frame_shift: 0,
                img_shift_001mm: 0,
                center_offset_ccd: (0, 0),
                fns_code: None,
                fns_label: None,
                state: FrameState::Done,
                outputs: vec![],
                error: None,
            });
        }

        let snap = state.snapshot();
        assert_eq!(snap.roll_stage, RollStageDto::Reviewing);
        assert!(snap.frames[0].tone_editable);
        assert!(!snap.frames[0].position_editable);
        assert!(snap.frames[0].passable);
        assert!(snap.frames[0].has_fine_image);

        {
            let mut g = state.inner.lock().unwrap();
            g.frames[0].adjust = Adjust::new(2, -1, 1, 3);
            g.frames[0].frontier.orientation = sp500_core::render::Orientation::Rot0;
        }
        let proxy_bin = crate::imaging::render_fine_proxy_binary(
            &frame_img,
            FilmType::ColorNeg,
            Adjust::new(2, -1, 1, 3),
            FrontierParams::default(),
            None,
            false,
            100,
            false,
        );
        let flags = u32::from_le_bytes([proxy_bin[8], proxy_bin[9], proxy_bin[10], proxy_bin[11]]);
        assert_ne!(flags & (1 << 3), 0, "proxy render must set is_hires flag");

        let mut progress_ticks = 0usize;
        let summary = state.run_finish_roll_export(|| progress_ticks += 1).expect("finish_roll");
        assert_eq!(summary.saved, 1);
        assert!(progress_ticks >= 2);
        assert!(!cache_dir.exists(), "temp cache directory must be cleaned up after finish_roll");

        let after = state.snapshot();
        assert_eq!(after.phase, Phase::Finished);
        assert_eq!(after.roll_stage, RollStageDto::Complete);
        assert!(!after.busy);
        assert_eq!(after.config.roll_id, scanflow::next_order_id_wrapped_digits(start_order_id, after.config.order_id_digits));
        assert!(after.frames[0].has_fine_image, "fine_img preview must remain after cache cleanup");
        assert!(!after.frames[0].tone_editable);
        assert!(!after.frames[0].passable);

        let _ = std::fs::remove_dir_all(&out_dir);
    }

    #[test]
    fn deferred_export_allows_passing_and_unpassing_cached_frames() {
        let out_dir = std::env::temp_dir().join(format!("sp500-post-pass-out-{}", std::process::id()));
        let cache_dir = std::env::temp_dir().join(format!("sp500-post-pass-cache-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&out_dir);
        let _ = std::fs::remove_dir_all(&cache_dir);
        std::fs::create_dir_all(&cache_dir).unwrap();

        let state = AppState::new();
        let (w, h) = (64usize, 48usize);
        let frame_img = Frame10 { w, h, rgb: vec![400u16; w * h * 3], ir: None };
        let pi = sp500_core::packed::PackInfo { xsize: w, ysize: h, dummy: 0, planes: 3 };
        let cp1 = cache_dir.join("frame_001.sp500raw");
        let cp2 = cache_dir.join("frame_002.sp500raw");
        sp500_core::export::write_cached_frame10(&cp1, &frame_img, &pi, false).unwrap();
        sp500_core::export::write_cached_frame10(&cp2, &frame_img, &pi, false).unwrap();

        {
            let mut g = state.inner.lock().unwrap();
            g.cfg.out_dir = out_dir.clone();
            g.cfg.meta.use_roll_subfolder = false;
            g.cfg.write_sidecar = false;
            g.contact_sheet_enabled = false;
            g.deferred_export = true;
            g.roll_deferred_export = true;
            g.roll_cache_dir = Some(cache_dir.clone());
            g.roll_export_cfg = Some(g.cfg.clone());
            g.phase = Phase::Adjusting;
            g.roll_stage = RollStageDto::Reviewing;
            for (frame, cp) in [(1u32, cp1), (2u32, cp2)] {
                g.frames.push(FrameSlotData {
                    frame,
                    img: None,
                    fine_img: None,
                    fine_proxy: Some(frame_img.clone()),
                    fine_cache_path: Some(cp),
                    fine_pack_info: Some(pi),
                    fine_had_ir: false,
                    fine_raw_cache_paths: vec![],
                    post_passed: false,
                    fine_full_dims: Some((w, h)),
                    adjust: Adjust::default(),
                    frontier: FrontierParams::default(),
                    frame_shift: 0,
                    img_shift_001mm: 0,
                    center_offset_ccd: (0, 0),
                    fns_code: None,
                    fns_label: None,
                    state: FrameState::Done,
                    outputs: vec![],
                    error: None,
                });
            }
        }

        // PASS frame 1 -> becomes Passed + post_passed, not tone-editable, still undo-passable
        {
            let mut g = state.inner.lock().unwrap();
            g.frames[0].state = FrameState::Passed;
            g.frames[0].post_passed = true;
            assert!(!g.is_frame_tone_editable(&g.frames[0]));
            assert!(g.is_frame_passable(&g.frames[0]));
            assert_eq!(g.frames.iter().filter(|s| s.state == FrameState::Done).count(), 1);
        }

        // Undo PASS frame 1 -> restored to Done & tone-editable
        {
            let mut g = state.inner.lock().unwrap();
            g.frames[0].post_passed = false;
            g.frames[0].state = FrameState::Done;
            assert!(g.is_frame_tone_editable(&g.frames[0]));
        }

        // PASS frame 2 and finalize roll -> only frame 1 written to disk
        {
            let mut g = state.inner.lock().unwrap();
            g.frames[1].state = FrameState::Passed;
            g.frames[1].post_passed = true;
        }
        let summary = state.run_finish_roll_export(|| {}).expect("finish_roll with frame 2 passed");
        assert_eq!(summary.saved, 1);
        let written: Vec<_> = std::fs::read_dir(&out_dir).unwrap().filter_map(|e| e.ok()).collect();
        assert_eq!(written.len(), 1, "only non-passed frame 1 must be written: {written:?}");
        assert!(written[0].file_name().to_string_lossy().contains("F01"));
        assert!(!cache_dir.exists());
        let _ = std::fs::remove_dir_all(&out_dir);
    }

    fn make_cached_frame_slot(frame: u32, cache_path: PathBuf, img: &Frame10, pi: sp500_core::packed::PackInfo) -> FrameSlotData {
        FrameSlotData {
            frame,
            img: None,
            fine_img: None,
            fine_proxy: Some(img.clone()),
            fine_cache_path: Some(cache_path),
            fine_pack_info: Some(pi),
            fine_had_ir: false,
            fine_raw_cache_paths: vec![],
            post_passed: false,
            fine_full_dims: Some((img.w, img.h)),
            adjust: Adjust::default(),
            frontier: FrontierParams::default(),
            frame_shift: 0,
            img_shift_001mm: 0,
            center_offset_ccd: (0, 0),
            fns_code: None,
            fns_label: None,
            state: FrameState::Done,
            outputs: vec![],
            error: None,
        }
    }

    #[test]
    fn batch_export_concurrency_bounds_xpan_and_cpu_counts() {
        use sp500_core::payload::ScanMask;
        for cpus in [1usize, 2, 4, 8, 16] {
            let (wf, tf) = batch_export_plan(cpus, ScanMask::Full135, 12);
            let (wx, tx) = batch_export_plan(cpus, ScanMask::XPan135, 12);
            assert!(wf >= 1 && wf <= 4, "Full135 workers out of bounds for cpus={cpus}: {wf}");
            assert!(wx >= 1 && wx <= 2, "XPan135 workers must be capped at 2 for cpus={cpus}: {wx}");
            assert!(wf * tf <= cpus, "Full135 budget exceeded for cpus={cpus}: {wf}*{tf}");
            assert!(wx * tx <= cpus, "XPan135 budget exceeded for cpus={cpus}: {wx}*{tx}");
            assert!(tf >= 1 && tx >= 1);
            // Fewer items than workers caps worker count
            let (w_small, _) = batch_export_plan(cpus, ScanMask::Full135, 1);
            assert_eq!(w_small, 1);
        }
    }

    #[test]
    fn parallel_batch_export_writes_all_frames_and_contact_sheet_deterministically() {
        let out_dir = std::env::temp_dir().join(format!("sp500-par-batch-out-{}", std::process::id()));
        let cache_dir = std::env::temp_dir().join(format!("sp500-par-batch-cache-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&out_dir);
        let _ = std::fs::remove_dir_all(&cache_dir);
        std::fs::create_dir_all(&cache_dir).unwrap();

        let state = AppState::new();
        let (w, h) = (64usize, 48usize);
        let pi = sp500_core::packed::PackInfo { xsize: w, ysize: h, dummy: 0, planes: 3 };
        {
            let mut g = state.inner.lock().unwrap();
            g.cfg.out_dir = out_dir.clone();
            g.cfg.meta.use_roll_subfolder = false;
            g.cfg.write_sidecar = false;
            g.contact_sheet_enabled = true;
            g.deferred_export = true;
            g.roll_deferred_export = true;
            g.roll_cache_dir = Some(cache_dir.clone());
            g.roll_export_cfg = Some(g.cfg.clone());
            g.phase = Phase::Adjusting;
            g.roll_stage = RollStageDto::Reviewing;
            // Push out of order to verify deterministic ascending output ordering
            for frame in [6u32, 2, 4, 1, 5, 3] {
                let img = Frame10 { w, h, rgb: vec![(300 + frame * 20) as u16; w * h * 3], ir: None };
                let cp = cache_dir.join(format!("frame_{frame:03}.sp500raw"));
                sp500_core::export::write_cached_frame10(&cp, &img, &pi, false).unwrap();
                g.frames.push(make_cached_frame_slot(frame, cp, &img, pi));
            }
        }

        let summary = state.run_finish_roll_export(|| {}).expect("parallel finish_roll");
        assert_eq!(summary.saved, 6);
        assert!(summary.contact_sheet_path.is_some(), "contact sheet must be generated");
        assert!(!cache_dir.exists(), "cache dir must be cleaned after finish_roll");
        let after = state.snapshot();
        let img_frames: Vec<u32> = after
            .saved_files
            .iter()
            .filter(|f| f.kind == "image")
            .map(|f| f.frame)
            .collect();
        assert_eq!(img_frames, vec![1, 2, 3, 4, 5, 6], "saved_files must be sorted ascending by frame");
        let _ = std::fs::remove_dir_all(&out_dir);
    }

    #[test]
    fn background_export_queue_unlocks_next_roll_and_preserves_cache_isolation() {
        let out_dir = std::env::temp_dir().join(format!("sp500-bg-q-out-{}", std::process::id()));
        let cache1 = std::env::temp_dir().join(format!("sp500-bg-q-cache1-{}", std::process::id()));
        let cache2 = std::env::temp_dir().join(format!("sp500-bg-q-cache2-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&out_dir);
        let _ = std::fs::remove_dir_all(&cache1);
        let _ = std::fs::remove_dir_all(&cache2);
        std::fs::create_dir_all(&cache1).unwrap();
        std::fs::create_dir_all(&cache2).unwrap();

        let state = AppState::new();
        let (w, h) = (64usize, 48usize);
        let pi = sp500_core::packed::PackInfo { xsize: w, ysize: h, dummy: 0, planes: 3 };
        let start_order_id;
        {
            let mut g = state.inner.lock().unwrap();
            start_order_id = g.cfg.meta.roll_id;
            g.cfg.out_dir = out_dir.clone();
            g.cfg.meta.use_roll_subfolder = false;
            g.cfg.write_sidecar = false;
            g.contact_sheet_enabled = true;
            g.deferred_export = true;
            g.roll_deferred_export = true;
            g.roll_cache_dir = Some(cache1.clone());
            g.roll_export_cfg = Some(g.cfg.clone());
            g.phase = Phase::Adjusting;
            g.roll_stage = RollStageDto::Reviewing;
            for frame in 1u32..=4 {
                let img = Frame10 { w, h, rgb: vec![(350 + frame * 15) as u16; w * h * 3], ir: None };
                let cp = cache1.join(format!("frame_{frame:03}.sp500raw"));
                sp500_core::export::write_cached_frame10(&cp, &img, &pi, false).unwrap();
                g.frames.push(make_cached_frame_slot(frame, cp, &img, pi));
            }
        }

        let job_id = state.enqueue_finish_roll(None).expect("enqueue_finish_roll");
        assert!(job_id > 0);
        // Immediately unlocked for next roll before worker finishes
        {
            let snap = state.snapshot();
            assert!(!snap.busy);
            assert_eq!(snap.roll_stage, RollStageDto::Idle);
            assert_eq!(snap.config.roll_id, scanflow::next_order_id_wrapped_digits(start_order_id, snap.config.order_id_digits));
            let g = state.inner.lock().unwrap();
            assert!(g.roll_cache_dir.is_none(), "ownership of roll #1 cache must move to background job");
        }

        // Simulate Roll #2 creating and cleaning its own cache while Roll #1 is queued/exporting
        {
            let mut g = state.inner.lock().unwrap();
            g.roll_cache_dir = Some(cache2.clone());
            g.cleanup_roll_cache();
        }
        assert!(!cache2.exists());

        state.wait_for_bg_exports();
        let final_snap = state.snapshot();
        assert!(!final_snap.bg_export_active);
        let job = final_snap.bg_exports.iter().find(|j| j.job_id == job_id).expect("job dto");
        assert_eq!(job.status, "done", "job error: {:?}", job.error);
        assert_eq!(job.saved, 4);
        assert!(job.contact_sheet_path.is_some());
        assert!(!cache1.exists(), "roll #1 cache must be removed after background export completes");
        let _ = std::fs::remove_dir_all(&out_dir);
    }

    #[test]
    fn background_export_failure_retains_cache_and_supports_retry_and_dismiss() {
        let blocker = std::env::temp_dir().join(format!("sp500-bg-fail-blocker-{}", std::process::id()));
        let cache_retry = std::env::temp_dir().join(format!("sp500-bg-fail-cache1-{}", std::process::id()));
        let cache_dismiss = std::env::temp_dir().join(format!("sp500-bg-fail-cache2-{}", std::process::id()));
        let _ = std::fs::remove_file(&blocker);
        let _ = std::fs::remove_dir_all(&blocker);
        let _ = std::fs::remove_dir_all(&cache_retry);
        let _ = std::fs::remove_dir_all(&cache_dismiss);
        // Create a regular file at `blocker` so create_dir_all(&blocker) fails
        std::fs::write(&blocker, b"not a directory").unwrap();
        std::fs::create_dir_all(&cache_retry).unwrap();

        let state = AppState::new();
        let (w, h) = (48usize, 36usize);
        let img = Frame10 { w, h, rgb: vec![410u16; w * h * 3], ir: None };
        let pi = sp500_core::packed::PackInfo { xsize: w, ysize: h, dummy: 0, planes: 3 };
        let cp1 = cache_retry.join("frame_001.sp500raw");
        sp500_core::export::write_cached_frame10(&cp1, &img, &pi, false).unwrap();

        {
            let mut g = state.inner.lock().unwrap();
            g.cfg.out_dir = blocker.clone();
            g.cfg.meta.use_roll_subfolder = false;
            g.cfg.write_sidecar = false;
            g.contact_sheet_enabled = false;
            g.deferred_export = true;
            g.roll_deferred_export = true;
            g.roll_cache_dir = Some(cache_retry.clone());
            g.roll_export_cfg = Some(g.cfg.clone());
            g.phase = Phase::Adjusting;
            g.roll_stage = RollStageDto::Reviewing;
            g.frames.push(make_cached_frame_slot(1, cp1, &img, pi));
        }

        let job1 = state.enqueue_finish_roll(None).expect("enqueue failing job");
        state.wait_for_bg_exports();
        let snap_err = state.snapshot();
        let j1 = snap_err.bg_exports.iter().find(|j| j.job_id == job1).unwrap();
        assert_eq!(j1.status, "error");
        assert!(cache_retry.exists(), "cache must be retained on background export failure");

        // Remove blocker file and retry -> should succeed and clean cache
        std::fs::remove_file(&blocker).unwrap();
        state.retry_bg_export(job1, None).expect("retry_bg_export");
        state.wait_for_bg_exports();
        let snap_ok = state.snapshot();
        let j1_ok = snap_ok.bg_exports.iter().find(|j| j.job_id == job1).unwrap();
        assert_eq!(j1_ok.status, "done", "retry error: {:?}", j1_ok.error);
        assert_eq!(j1_ok.saved, 1);
        assert!(!cache_retry.exists(), "cache must be cleaned after retry succeeds");
        let _ = std::fs::remove_dir_all(&blocker);

        // Now test dismiss on a failed job removes both DTO entry and retained cache
        std::fs::write(&blocker, b"block again").unwrap();
        std::fs::create_dir_all(&cache_dismiss).unwrap();
        let cp2 = cache_dismiss.join("frame_001.sp500raw");
        sp500_core::export::write_cached_frame10(&cp2, &img, &pi, false).unwrap();
        {
            let mut g = state.inner.lock().unwrap();
            g.cfg.out_dir = blocker.clone();
            g.roll_deferred_export = true;
            g.roll_cache_dir = Some(cache_dismiss.clone());
            g.roll_export_cfg = Some(g.cfg.clone());
            g.phase = Phase::Adjusting;
            g.roll_stage = RollStageDto::Reviewing;
            g.frames.push(make_cached_frame_slot(1, cp2, &img, pi));
        }
        let job2 = state.enqueue_finish_roll(None).expect("enqueue second failing job");
        state.wait_for_bg_exports();
        assert!(cache_dismiss.exists());
        state.dismiss_bg_export(job2, None).expect("dismiss_bg_export");
        assert!(!cache_dismiss.exists(), "dismiss must delete retained cache dir");
        assert!(state.snapshot().bg_exports.iter().all(|j| j.job_id != job2));
        let _ = std::fs::remove_file(&blocker);
    }

    #[test]
    fn persistent_settings_use_frontier_tables_defaults_false_and_roundtrips() {
        let legacy: PersistentSettings = serde_json::from_str(r#"{"order_id": 7}"#).unwrap();
        assert!(!legacy.use_frontier_tables, "use_frontier_tables must default to false (opt-in)");

        let custom = PersistentSettings {
            use_frontier_tables: true,
            ..Default::default()
        };
        let encoded = serde_json::to_string(&custom).unwrap();
        let decoded: PersistentSettings = serde_json::from_str(&encoded).unwrap();
        assert!(decoded.use_frontier_tables);
    }

    #[test]
    fn import_and_clear_frontier_tables_updates_status_and_toggle() {
        let base = std::env::temp_dir().join(format!("sp500-ft-bridge-{}", std::process::id()));
        let src = base.join("src");
        let dst = base.join("installed");
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&src).unwrap();
        let mut negaref = vec![0u8; sp500_core::frontier_tables::NEGAREF_FULL_MIN_LEN];
        negaref[0x20..0x22].copy_from_slice(&1126i16.to_le_bytes());
        std::fs::write(src.join("NegaRefParam.dat"), negaref).unwrap();

        let state = AppState::new();
        {
            let mut g = state.inner.lock().unwrap();
            g.frontier_tables_dir = dst.clone();
            assert!(!g.use_frontier_tables);
            assert!(g.active_frontier_tables().is_none());
        }

        let snap_after_import = state.import_frontier_tables_from_dir(&src).expect("import");
        assert!(snap_after_import.config.use_frontier_tables);
        assert!(snap_after_import.config.frontier_tables_status.active);
        assert!(snap_after_import.config.frontier_tables_status.has_negaref);
        assert_eq!(snap_after_import.config.frontier_tables_status.loaded_count, 1);

        let snap_after_clear = state.clear_frontier_tables().expect("clear");
        assert!(!snap_after_clear.config.use_frontier_tables);
        assert!(!snap_after_clear.config.frontier_tables_status.active);
        assert_eq!(snap_after_clear.config.frontier_tables_status.loaded_count, 0);
        let _ = std::fs::remove_dir_all(&base);
    }
}
