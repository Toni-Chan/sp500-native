//! Tauri IPC command handlers for the SP500 Native darkroom UI.

use crate::bridge::{
    parse_carrier, parse_film, parse_format, parse_output_def, parse_prescan_kind,
    parse_resolution, AppState, BackendKind, ConfigDto, MockScenario, Phase, RollStageDto,
    SnapshotDto, StatusKind,
};
use crate::imaging::{self, AdjustDto, AdjustMetricsDto, FrontierParamsDto};
use serde::Serialize;
use sp500_core::packed::IrScratchStrength;
use sp500_core::render::{Adjust, FrontierParams};
use sp500_core::scanflow::{self, FrameState};
use std::path::PathBuf;
use tauri::ipc::Response;
use tauri::{AppHandle, State};

#[derive(Debug, Clone, Serialize)]
pub struct LogBatchDto {
    pub total: usize,
    pub path: Option<String>,
    pub lines: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ConfirmResultDto {
    pub confirmed: bool,
    pub next_frame: Option<u32>,
}

#[tauri::command]
pub fn get_snapshot(state: State<'_, AppState>) -> SnapshotDto {
    state.snapshot()
}

#[tauri::command]
pub async fn refresh_windows_driver_status(
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<SnapshotDto, String> {
    let probed = tauri::async_runtime::spawn_blocking(crate::win_driver::probe_status)
        .await
        .map_err(|e| format!("Driver status probe task failed: {e}"))?;
    {
        let mut g = state.inner.lock().unwrap();
        g.driver_status = probed;
    }
    let snap = state.snapshot();
    state.emit_snapshot(&app);
    Ok(snap)
}

#[tauri::command]
pub async fn install_windows_driver(
    app: AppHandle,
    state: State<'_, AppState>,
    force: Option<bool>,
) -> Result<SnapshotDto, String> {
    let do_force = force.unwrap_or(false);
    {
        let mut g = state.inner.lock().unwrap();
        if g.busy {
            return Err("Cannot install USB driver while the scanner is busy.".into());
        }
        g.busy = true;
        g.status = "Installing Fujifilm Frontier SP500 Windows USB driver (WinUSB)…".into();
        g.status_kind = StatusKind::Info;
        if let Some(ref mut d) = g.driver_status {
            d.state = "installing".into();
            d.message = "Running Windows WinUSB driver setup (confirm the Administrator prompt if shown)…".into();
        }
    }
    state.emit_snapshot(&app);
    state.log.note(format!("DESKTOP install_windows_driver: starting (force={do_force})"));

    let res = tauri::async_runtime::spawn_blocking(move || {
        crate::win_driver::run_elevated_install(do_force)
    })
    .await
    .map_err(|e| format!("Driver install worker failed: {e}"))?;

    match res {
        Ok(drv) => {
            state.log.note(format!(
                "DESKTOP install_windows_driver: completed (state={}, bound={:?})",
                drv.state, drv.bound_service
            ));
            let mut g = state.inner.lock().unwrap();
            g.busy = false;
            g.status = drv.message.clone();
            g.status_kind = if drv.state == "ready" {
                StatusKind::Ok
            } else {
                StatusKind::Warn
            };
            g.driver_status = Some(drv);
            drop(g);
            let snap = state.snapshot();
            state.emit_snapshot(&app);
            Ok(snap)
        }
        Err(err) => {
            state.log.err(format!("DESKTOP install_windows_driver: {err}"));
            let refreshed = crate::win_driver::probe_status();
            {
                let mut g = state.inner.lock().unwrap();
                g.busy = false;
                g.status = err.clone();
                g.status_kind = StatusKind::Error;
                g.driver_status = refreshed.map(|mut d| {
                    if d.state != "ready" {
                        d.detail = Some(err.clone());
                    }
                    d
                });
            }
            state.emit_snapshot(&app);
            Err(err)
        }
    }
}

#[tauri::command]
pub fn set_debug_mode(
    app: AppHandle,
    state: State<'_, AppState>,
    enabled: bool,
) -> SnapshotDto {
    {
        let mut g = state.inner.lock().unwrap();
        g.debug_mode = enabled;
        g.cfg.write_sidecar = enabled;
        state.log.set_debug_capture(enabled, &crate::bridge::log_dir());
        if !enabled && !g.busy && !g.connected {
            g.backend = BackendKind::Usb;
        }
        state.log.note(format!(
            "DESKTOP debug_mode={} (verbose_usb={}, write_sidecar={})",
            enabled, enabled, enabled
        ));
    }
    let snap = state.snapshot();
    state.emit_snapshot(&app);
    snap
}

#[derive(Debug, Clone, serde::Deserialize)]
pub struct UserSettingsInput {
    pub author: String,
    pub copyright: String,
    pub contact_sheet_enabled: bool,
    pub contact_sheet_style: String,
    pub contact_sheet_title: String,
    pub contact_sheet_subtitle: String,
    pub contact_sheet_accent: String,
    pub contact_sheet_logo_path: String,
    pub contact_sheet_bg_path: String,
    pub contact_sheet_footer: String,
    #[serde(default)]
    pub folder_template: Option<String>,
    #[serde(default)]
    pub out_dir: Option<String>,
    #[serde(default)]
    pub af_mode: Option<String>,
    #[serde(default)]
    pub focus_offset_001mm: Option<i32>,
    #[serde(default)]
    pub mask_offset_x_001mm: Option<i32>,
    #[serde(default)]
    pub mask_offset_y_001mm: Option<i32>,
    #[serde(default)]
    pub afc_feed_full: Option<u16>,
    #[serde(default)]
    pub afc_feed_half: Option<u16>,
    #[serde(default)]
    pub fixed_feed_mode: Option<bool>,
    #[serde(default)]
    pub order_id_digits: Option<u8>,
    #[serde(default)]
    pub deferred_export: Option<bool>,
    #[serde(default)]
    pub use_frontier_tables: Option<bool>,
}

#[tauri::command]
pub fn set_user_settings(
    app: AppHandle,
    state: State<'_, AppState>,
    settings: UserSettingsInput,
) -> SnapshotDto {
    let mut afc_sync: Option<(u16, u16, bool)> = None;
    {
        let mut g = state.inner.lock().unwrap();
        g.cfg.meta.author = settings.author.trim().to_string();
        g.cfg.meta.copyright = settings.copyright.trim().to_string();
        if let Some(def) = settings.deferred_export {
            g.deferred_export = def;
        }
        if let Some(use_ft) = settings.use_frontier_tables {
            g.use_frontier_tables = use_ft;
            g.sync_frontier_tables_cfg();
        }
        g.contact_sheet_enabled = settings.contact_sheet_enabled;
        g.contact_sheet_style = if settings.contact_sheet_style.trim().is_empty() {
            "fuji".into()
        } else {
            settings.contact_sheet_style.trim().to_ascii_lowercase()
        };
        g.contact_sheet_title = settings.contact_sheet_title.trim().to_string();
        g.contact_sheet_subtitle = settings.contact_sheet_subtitle.trim().to_string();
        g.contact_sheet_accent = if settings.contact_sheet_accent.trim().is_empty() {
            "#00915A".into()
        } else {
            settings.contact_sheet_accent.trim().to_string()
        };
        g.contact_sheet_logo_path = settings.contact_sheet_logo_path.trim().to_string();
        g.contact_sheet_bg_path = settings.contact_sheet_bg_path.trim().to_string();
        g.contact_sheet_footer = settings.contact_sheet_footer.trim().to_string();
        if let Some(ref tpl) = settings.folder_template {
            let trimmed = tpl.trim();
            g.cfg.meta.folder_template = Some(if trimmed.is_empty() {
                scanflow::DEFAULT_FOLDER_TEMPLATE.to_string()
            } else {
                trimmed.to_string()
            });
            g.cfg.meta.folder_override = None;
        }
        if let Some(ref dir) = settings.out_dir {
            let trimmed = dir.trim();
            if !trimmed.is_empty() {
                g.cfg.out_dir = PathBuf::from(trimmed);
            }
        }
        if let Some(ref af) = settings.af_mode {
            if let Some(parsed) = scanflow::AfMode::parse(af) {
                g.cfg.af_mode = parsed;
                g.cfg.af_before_finescan = parsed != scanflow::AfMode::Off;
            }
        }
        if let Some(fo) = settings.focus_offset_001mm {
            g.cfg.focus_offset_001mm = fo.clamp(-200, 200);
        }
        if let Some(mx) = settings.mask_offset_x_001mm {
            g.cfg.mask_offset_x_001mm = mx.clamp(-200, 200);
        }
        if let Some(my) = settings.mask_offset_y_001mm {
            g.cfg.mask_offset_y_001mm = my.clamp(-200, 200);
        }
        let prev_feed = g.cfg.afc_feed;
        let prev_fixed = g.cfg.fixed_feed_mode;
        if let Some(full) = settings.afc_feed_full {
            g.cfg.afc_feed.0 = full.clamp(3600, 4000);
        }
        if let Some(half) = settings.afc_feed_half {
            g.cfg.afc_feed.1 = half.clamp(1900, 2000);
        }
        if let Some(fixed) = settings.fixed_feed_mode {
            g.cfg.fixed_feed_mode = fixed;
        }
        if let Some(d) = settings.order_id_digits {
            let prev_digits = scanflow::clamp_order_id_digits(g.cfg.meta.order_id_digits);
            let prev_id_str = scanflow::format_order_id_digits(g.cfg.meta.roll_id, prev_digits);
            let next_digits = scanflow::clamp_order_id_digits(d);
            g.cfg.meta.order_id_digits = next_digits;
            g.cfg.meta.roll_id %= scanflow::order_id_modulus(next_digits);
            let next_id_str = scanflow::format_order_id_digits(g.cfg.meta.roll_id, next_digits);
            if g.cfg.roll.trim().is_empty() || g.cfg.roll.trim() == prev_id_str {
                g.cfg.roll = next_id_str;
            }
        }
        if (g.cfg.afc_feed != prev_feed || g.cfg.fixed_feed_mode != prev_fixed)
            && g.connected
            && g.initialized
            && !g.busy
            && !matches!(g.phase, Phase::Prescanning | Phase::Adjusting)
            && g.film_detected.is_none()
            && (g.allow_hw || g.backend == BackendKind::Mock)
        {
            afc_sync = Some((g.cfg.afc_feed.0, g.cfg.afc_feed.1, g.cfg.fixed_feed_mode));
        }
    }
    state.save_persistent_settings();
    if let Some((full, half, fixed)) = afc_sync {
        state.spawn_sync_afc_feed(app.clone(), full, half, fixed);
    }
    let snap = state.snapshot();
    state.emit_snapshot(&app);
    snap
}

#[tauri::command]
pub fn set_author_info(
    app: AppHandle,
    state: State<'_, AppState>,
    author: String,
    copyright: String,
) -> SnapshotDto {
    {
        let mut g = state.inner.lock().unwrap();
        g.cfg.meta.author = author.trim().to_string();
        g.cfg.meta.copyright = copyright.trim().to_string();
    }
    state.save_persistent_settings();
    let snap = state.snapshot();
    state.emit_snapshot(&app);
    snap
}

#[tauri::command]
pub fn update_config(
    app: AppHandle,
    state: State<'_, AppState>,
    cfg: ConfigDto,
) -> Result<SnapshotDto, String> {
    let mut persist_changed = false;
    let mut film_sync: Option<(sp500_core::payload::ScanMask, sp500_core::scanflow::FilmType)> = None;
    let mut afc_sync: Option<(u16, u16, bool)> = None;
    {
        let mut g = state.inner.lock().unwrap();
        let locked_job = g.busy || matches!(g.phase, Phase::Prescanning | Phase::Adjusting);
        if g.debug_mode != cfg.debug_mode {
            g.debug_mode = cfg.debug_mode;
            g.cfg.write_sidecar = cfg.debug_mode;
            state.log.set_debug_capture(cfg.debug_mode, &crate::bridge::log_dir());
        }
        // Safety & backend flags allowed when not busy
        if !g.busy {
            g.backend = if g.debug_mode { cfg.backend } else { BackendKind::Usb };
            g.mock_scenario = cfg.mock_scenario;
            g.mock_fine_ms = cfg.mock_fine_ms.clamp(0, 15_000);
            g.start_app = cfg.start_app;
            g.allow_hw = cfg.allow_hw;
            g.calibrate_on_connect = cfg.calibrate_on_connect;
            g.cfg.prescan_force = cfg.prescan_force;
            g.cfg.carrier_init = cfg.carrier_init;
        }
        if locked_job {
            let cur_date = sp500_core::export::local_date();
            let cur_folder = g.cfg.resolved_folder_name(&cur_date);
            let cur_tpl = g
                .cfg
                .meta
                .folder_template
                .as_deref()
                .unwrap_or(scanflow::DEFAULT_FOLDER_TEMPLATE);
            let cfg_digits = scanflow::clamp_order_id_digits(if cfg.order_id_digits > 0 {
                cfg.order_id_digits
            } else {
                g.cfg.meta.order_id_digits
            });
            let cfg_mod = scanflow::order_id_modulus(cfg_digits);
            let cur_mod = scanflow::order_id_modulus(g.cfg.meta.order_id_digits);
            let job_changed = parse_carrier(&cfg.carrier) != g.cfg.carrier
                || sp500_core::payload::ScanMask::parse(&cfg.mask).unwrap_or(g.cfg.mask) != g.cfg.mask
                || parse_film(&cfg.film) != g.cfg.film
                || parse_resolution(&cfg.resolution) != g.cfg.resolution
                || parse_output_def(&cfg.output_def) != g.cfg.output_def
                || parse_format(&cfg.format) != g.cfg.format
                || cfg.also_raw != g.cfg.also_raw
                || cfg.roll != g.cfg.roll
                || cfg_digits != scanflow::clamp_order_id_digits(g.cfg.meta.order_id_digits)
                || (cfg.roll_id % cfg_mod) != (g.cfg.meta.roll_id % cur_mod)
                || cfg.request_user.trim() != g.cfg.meta.request_user
                || (!cfg.folder_template.trim().is_empty() && cfg.folder_template.trim() != cur_tpl)
                || cfg.camera != g.cfg.meta.camera
                || cfg.lens != g.cfg.meta.lens
                || cfg.film_stock != g.cfg.meta.film_stock
                || cfg.auto_lightexp != g.cfg.auto_lightexp
                || IrScratchStrength::from_str_opt(&cfg.ir_scratch).unwrap_or(g.cfg.ir_scratch) != g.cfg.ir_scratch
                || (!cfg.roll_folder.trim().is_empty() && cfg.roll_folder.trim() != cur_folder)
                || (!cfg.out_dir.trim().is_empty() && PathBuf::from(cfg.out_dir.trim()) != g.cfg.out_dir);
            if job_changed {
                return Err("Roll settings and output folder are locked from prescan until all frames finish exporting.".into());
            }
        } else {
            g.cfg.carrier = parse_carrier(&cfg.carrier);
            if let Some(m) = sp500_core::payload::ScanMask::parse(&cfg.mask) {
                if m != g.cfg.mask {
                    g.cfg.mask = m;
                    g.apply_active_format();
                }
            }
            let next_film = parse_film(&cfg.film);
            let film_changed = next_film != g.cfg.film;
            g.cfg.film = next_film;
            if film_changed && g.connected && g.initialized && !g.busy && !matches!(g.phase, Phase::Prescanning | Phase::Adjusting) {
                film_sync = Some((g.active_mask, next_film));
            }
            if g.cfg.custom_target.is_none() && g.cfg.output_def == scanflow::OutputDefinition::Native {
                let next_res = parse_resolution(&cfg.resolution);
                if next_res != g.cfg.resolution {
                    g.cfg.resolution = next_res;
                    persist_changed = true;
                }
            }
            g.cfg.format = parse_format(&cfg.format);
            g.cfg.prescan_kind = parse_prescan_kind(&cfg.prescan_kind);
            g.cfg.jpeg_quality = cfg.jpeg_quality.clamp(50, 100);
            g.cfg.also_raw = cfg.also_raw;
            g.cfg.frames = cfg.frames.max(1);
            g.cfg.eject_at_end = cfg.eject_at_end;
            let trimmed = cfg.out_dir.trim();
            if !trimmed.is_empty() {
                let next_dir = PathBuf::from(trimmed);
                if next_dir != g.cfg.out_dir {
                    g.cfg.out_dir = next_dir;
                    persist_changed = true;
                }
            }
            let prev_digits = scanflow::clamp_order_id_digits(g.cfg.meta.order_id_digits);
            let next_digits = scanflow::clamp_order_id_digits(if cfg.order_id_digits > 0 {
                cfg.order_id_digits
            } else {
                prev_digits
            });
            let digits_changed = next_digits != prev_digits;
            if digits_changed {
                g.cfg.meta.order_id_digits = next_digits;
                persist_changed = true;
            }
            let prev_mod = scanflow::order_id_modulus(prev_digits);
            let next_mod = scanflow::order_id_modulus(next_digits);
            let prev_id = g.cfg.meta.roll_id % prev_mod;
            let prev_id_str = scanflow::format_order_id_digits(prev_id, prev_digits);
            let next_id = cfg.roll_id % next_mod;
            let id_changed = next_id != prev_id || digits_changed;
            if id_changed {
                g.cfg.meta.roll_id = next_id;
                persist_changed = true;
            }
            let next_id_str = scanflow::format_order_id_digits(next_id, next_digits);
            // Keep roll prefix synced with the Order ID when Order ID changes or prefix is blank
            let next_roll = if cfg.roll.trim().is_empty()
                || (id_changed && (cfg.roll.trim() == g.cfg.roll || cfg.roll.trim() == prev_id_str))
            {
                next_id_str.clone()
            } else {
                cfg.roll.trim().to_string()
            };
            if g.cfg.roll != next_roll {
                g.cfg.roll = next_roll;
                persist_changed = true;
            }
            let req_user = cfg.request_user.trim().to_string();
            if g.cfg.meta.request_user != req_user {
                g.cfg.meta.request_user = req_user;
                persist_changed = true;
            }
            let next_tpl = if cfg.folder_template.trim().is_empty() {
                scanflow::DEFAULT_FOLDER_TEMPLATE.to_string()
            } else {
                cfg.folder_template.trim().to_string()
            };
            if g.cfg.meta.folder_template.as_deref() != Some(next_tpl.as_str()) {
                g.cfg.meta.folder_template = Some(next_tpl);
                persist_changed = true;
            }
            g.cfg.meta.camera = cfg.camera;
            g.cfg.meta.lens = cfg.lens;
            g.cfg.meta.film_stock = cfg.film_stock;
            if g.cfg.meta.author != cfg.author.trim() || g.cfg.meta.copyright != cfg.copyright.trim() {
                g.cfg.meta.author = cfg.author.trim().to_string();
                g.cfg.meta.copyright = cfg.copyright.trim().to_string();
                persist_changed = true;
            }
            g.cfg.meta.use_roll_subfolder = cfg.use_roll_subfolder;
            g.cfg.auto_lightexp = cfg.auto_lightexp;
            g.cfg.manual_first_frame = cfg.manual_first_frame;
            if let Some(ir) = IrScratchStrength::from_str_opt(&cfg.ir_scratch) {
                g.cfg.ir_scratch = ir;
            }
            // Folder name is driven by `folder_template`; clear any legacy manual override
            g.cfg.meta.folder_override = None;
            if let Some(af) = scanflow::AfMode::parse(&cfg.af_mode) {
                if af != g.cfg.af_mode {
                    g.cfg.af_mode = af;
                    g.cfg.af_before_finescan = af != scanflow::AfMode::Off;
                    persist_changed = true;
                }
            }
            let fo = cfg.focus_offset_001mm.clamp(-200, 200);
            if fo != g.cfg.focus_offset_001mm {
                g.cfg.focus_offset_001mm = fo;
                persist_changed = true;
            }
            let mx = cfg.mask_offset_x_001mm.clamp(-200, 200);
            let my = cfg.mask_offset_y_001mm.clamp(-200, 200);
            if mx != g.cfg.mask_offset_x_001mm || my != g.cfg.mask_offset_y_001mm {
                g.cfg.mask_offset_x_001mm = mx;
                g.cfg.mask_offset_y_001mm = my;
                persist_changed = true;
            }
            let next_full = cfg.afc_feed_full.clamp(3600, 4000);
            let next_half = cfg.afc_feed_half.clamp(1900, 2000);
            let next_fixed = cfg.fixed_feed_mode;
            if (next_full, next_half) != g.cfg.afc_feed || next_fixed != g.cfg.fixed_feed_mode {
                g.cfg.afc_feed = (next_full, next_half);
                g.cfg.fixed_feed_mode = next_fixed;
                persist_changed = true;
                if g.connected
                    && g.initialized
                    && !g.busy
                    && !matches!(g.phase, Phase::Prescanning | Phase::Adjusting)
                    && g.film_detected.is_none()
                    && (g.allow_hw || g.backend == BackendKind::Mock)
                {
                    afc_sync = Some((next_full, next_half, next_fixed));
                }
            }
        }
    }
    if persist_changed {
        state.save_persistent_settings();
    }
    if let Some((mask, film)) = film_sync {
        state.spawn_sync_film_mode(app.clone(), mask, film);
    }
    if let Some((full, half, fixed)) = afc_sync {
        state.spawn_sync_afc_feed(app.clone(), full, half, fixed);
    }
    let snap = state.snapshot();
    state.emit_snapshot(&app);
    Ok(snap)
}

#[tauri::command]
pub fn connect_scanner(app: AppHandle, state: State<'_, AppState>) {
    state.spawn_connect(app, false);
}

#[tauri::command]
pub fn disconnect_scanner(app: AppHandle, state: State<'_, AppState>) -> Result<SnapshotDto, String> {
    {
        let g = state.inner.lock().unwrap();
        if g.busy {
            return Err("Cannot disconnect while a scan or handshake is active.".into());
        }
    }
    *state.dev.lock().unwrap() = None;
    {
        let mut g = state.inner.lock().unwrap();
        g.connected = false;
        g.initialized = false;
        g.resumed_session = false;
        g.calibrated_this_session = false;
        g.calib_requested = false;
        g.ready_for_prescan = false;
        g.phase = Phase::Idle;
        g.roll_stage = RollStageDto::Idle;
        g.insert_prompt = None;
        g.last_roll_summary = None;
        g.film_jam_locked = false;
        g.carrier_removed_seen = false;
        g.carrier_needs_reidentify = false;
        g.carrier_link_error = false;
        g.carrier_syncing = false;
        g.active_errors.clear();
        g.stage = sp500_core::nn::Stage::Unknown;
        g.usb_speed = None;
        g.status = "Disconnected".into();
        g.status_kind = StatusKind::Info;
    }
    let snap = state.snapshot();
    state.emit_snapshot(&app);
    Ok(snap)
}

#[tauri::command]
pub fn exit_app(app: AppHandle, state: State<'_, AppState>, power_off_scanner: bool) {
    state.spawn_exit(app, power_off_scanner);
}

/// 0.2.12: operator fallback while waiting for film. If the film has been taken in but the scanner
/// did not report it, this lets the roll continue to the intake prescan. Sends nothing itself.
/// Returns true if a film wait was in progress.
#[tauri::command]
pub fn confirm_film_loaded(app: AppHandle, state: State<'_, AppState>) -> bool {
    let ok = state.film_confirm.confirm();
    {
        let mut g = state.inner.lock().unwrap();
        if ok {
            g.status = "Film confirmed by the operator — starting intake prescan…".into();
            g.status_kind = StatusKind::Ok;
            state.log.note("DESKTOP confirm_film_loaded: operator confirmed the film is in");
        } else {
            state.log.note("DESKTOP confirm_film_loaded ignored: not waiting for film");
        }
    }
    state.emit_snapshot(&app);
    ok
}

#[tauri::command]
pub fn start_roll(app: AppHandle, state: State<'_, AppState>) {
    state.spawn_start_roll(app, false);
}

#[tauri::command]
pub fn cancel_roll(app: AppHandle, state: State<'_, AppState>) {
    state.film_confirm.cancel();
    scanflow::align_cancel(&state.frame_align);
    let sh = state.inner.lock().unwrap().shared.clone();
    if let Some(sh) = sh {
        scanflow::request_cancel(&sh);
        let mut g = state.inner.lock().unwrap();
        g.status = "Cancelling — ejecting remaining film…".into();
        g.status_kind = StatusKind::Warn;
    }
    state.emit_snapshot(&app);
}

/// Mock-only helper: simulates inserting a 135 film strip into the carrier while idle on Stage 2.
#[tauri::command]
pub fn simulate_mock_film_insert(state: State<'_, AppState>) -> bool {
    let g = state.inner.lock().unwrap();
    if !g.debug_mode || g.backend != BackendKind::Mock {
        return false;
    }
    drop(g);
    sp500_core::mock::MOCK_INSERT_SEQ.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    true
}

#[tauri::command]
pub fn eject_film(app: AppHandle, state: State<'_, AppState>) {
    state.spawn_eject(app);
}

#[tauri::command]
pub fn calibrate_scanner(app: AppHandle, state: State<'_, AppState>) {
    state.spawn_calibrate(app);
}

#[tauri::command]
pub fn apply_scan_mask(
    app: AppHandle,
    state: State<'_, AppState>,
    mask: String,
    calibrate: bool,
) -> Result<(), String> {
    let parsed = sp500_core::payload::ScanMask::parse(&mask)
        .ok_or_else(|| format!("Unknown scanning mask '{mask}' (expected 135f or 135h)"))?;
    state.spawn_apply_mask(app, parsed, calibrate);
    Ok(())
}

#[tauri::command]
pub fn reidentify_carrier(
    app: AppHandle,
    state: State<'_, AppState>,
    mask: Option<String>,
    calibrate: bool,
) -> Result<(), String> {
    let chosen = match mask {
        Some(ref s) => sp500_core::payload::ScanMask::parse(s)
            .ok_or_else(|| format!("Unknown scanning mask '{s}'"))?,
        None => state.inner.lock().unwrap().cfg.mask,
    };
    state.spawn_reidentify_carrier(app, chosen, calibrate);
    Ok(())
}

/// Mock-only helper: simulate carrier removal (`remove`), film jam (`jam`), or carrier reinstall (`reinstall`).
#[tauri::command]
pub fn simulate_mock_carrier_event(state: State<'_, AppState>, action: String) -> bool {
    let g = state.inner.lock().unwrap();
    if !g.debug_mode || g.backend != BackendKind::Mock {
        return false;
    }
    drop(g);
    let code: u8 = match action.trim().to_ascii_lowercase().as_str() {
        "remove" => 1,
        "jam" => 2,
        "reinstall" => 3,
        _ => return false,
    };
    sp500_core::mock::MOCK_CARRIER_EVENT.store(code, std::sync::atomic::Ordering::SeqCst);
    true
}

#[tauri::command]
pub fn shift_film(state: State<'_, AppState>, key: String) -> Result<(), String> {
    let parsed = scanflow::FilmAdjustKey::parse(&key)
        .ok_or_else(|| format!("Unknown film adjust key '{key}'"))?;
    scanflow::align_send_key(&state.frame_align, parsed);
    Ok(())
}

#[tauri::command]
pub fn confirm_first_frame(app: AppHandle, state: State<'_, AppState>) {
    scanflow::align_confirm(&state.frame_align);
    {
        let mut g = state.inner.lock().unwrap();
        if g.roll_stage == RollStageDto::AligningFrame {
            g.roll_stage = RollStageDto::Prescanning;
            g.align_prompt = None;
            g.align_auto_failed = false;
            g.status = "Locking Frame 1 and starting prescan…".into();
            g.status_kind = StatusKind::Info;
        }
    }
    state.emit_snapshot(&app);
}

#[tauri::command]
pub fn cancel_first_frame(state: State<'_, AppState>) {
    scanflow::align_cancel(&state.frame_align);
}

#[tauri::command]
pub fn finish_mfc_roll(app: AppHandle, state: State<'_, AppState>) {
    scanflow::align_finish_roll(&state.frame_align);
    state.emit_snapshot(&app);
}

#[tauri::command]
pub fn get_rtscan_buffer(state: State<'_, AppState>) -> Result<Response, String> {
    let frame = scanflow::align_latest_rtscan(&state.frame_align)
        .ok_or_else(|| "No live RTSCAN strip frame yet".to_string())?;
    Ok(Response::new(imaging::render_rtscan_binary(&frame)))
}

#[tauri::command]
pub fn finish_roll(app: AppHandle, state: State<'_, AppState>) -> Result<(), String> {
    state.spawn_finish_roll(app)
}

#[tauri::command]
pub fn retry_bg_export(app: AppHandle, state: State<'_, AppState>, job_id: u64) -> Result<(), String> {
    state.retry_bg_export(job_id, Some(app))
}

#[tauri::command]
pub fn dismiss_bg_export(app: AppHandle, state: State<'_, AppState>, job_id: u64) -> Result<(), String> {
    state.dismiss_bg_export(job_id, Some(app))
}

#[tauri::command]
pub fn reset_roll(app: AppHandle, state: State<'_, AppState>) -> Result<SnapshotDto, String> {
    {
        let mut g = state.inner.lock().unwrap();
        if g.busy {
            return Err("Cannot reset roll while scanner is busy.".into());
        }
        g.cleanup_roll_cache();
        g.phase = Phase::Idle;
        g.roll_stage = RollStageDto::Idle;
        g.roll_deferred_export = false;
        g.insert_prompt = None;
        g.align_prompt = None;
        g.align_auto_failed = false;
        g.roll_base = None;
        g.last_roll_summary = None;
        g.film_detected = None;
        g.shared = None;
        g.discovered_frames = None;
        g.waiting_for = None;
        g.scanning = None;
        g.represcan_busy = false;
        g.represcan_frame = None;
        g.frames.clear();
        g.saved_files.clear();
        if crate::bridge::compute_carrier_recovery_stage(&g) == crate::bridge::CarrierRecoveryStage::None {
            g.status = if g.initialized {
                "Scanner ready — choose resolution & film type for next roll".into()
            } else if g.connected {
                "Connected — initialize scanner to begin".into()
            } else {
                "Ready to connect".into()
            };
            g.status_kind = StatusKind::Info;
        }
    }
    let snap = state.snapshot();
    state.emit_snapshot(&app);
    Ok(snap)
}

/// Power on + carrier power-on + INITIALIZE, then a read-only watch (default 60 s).
/// Same steps and gates as `sp500-probe probe --listen 5 --allow-hw --watch 60`.
#[tauri::command]
pub fn prepare_scanner(app: AppHandle, state: State<'_, AppState>, watch_ms: Option<u32>) {
    let ms = watch_ms.unwrap_or(60_000).clamp(0, 600_000);
    state.spawn_prepare(app, ms);
}

#[tauri::command]
pub fn watch_scanner(app: AppHandle, state: State<'_, AppState>, duration_ms: Option<u32>) {
    // 0.2.7: upper bound raised from 30 s to 600 s so a 60 s watch (as in the CLI `--watch 60`) is possible
    let ms = duration_ms.unwrap_or(5000).clamp(1000, 600_000);
    state.spawn_watch(app, ms);
}

#[tauri::command]
pub fn set_frame_adjust(
    app: AppHandle,
    state: State<'_, AppState>,
    frame: u32,
    adjust: AdjustDto,
) -> Result<AdjustMetricsDto, String> {
    let adj: Adjust = adjust.into();
    let (sh, sync_core) = {
        let mut g = state.inner.lock().unwrap();
        let idx = g
            .frames
            .iter()
            .position(|s| s.frame == frame)
            .ok_or_else(|| format!("Frame F{frame:02} not found"))?;
        if !g.is_frame_tone_editable(&g.frames[idx]) {
            return Err(format!("Frame F{frame:02} is locked ({})", g.frames[idx].state.label()));
        }
        let slot = &mut g.frames[idx];
        slot.adjust = adj;
        let sync_core = matches!(slot.state, FrameState::Prescanned | FrameState::Adjusting);
        if slot.state == FrameState::Prescanned {
            slot.state = FrameState::Adjusting;
        }
        (g.shared.clone(), sync_core)
    };
    // Lock `sh` strictly outside `state.inner` lock (prevents AB/BA deadlock with worker).
    if sync_core {
        if let Some(sh) = sh {
            scanflow::mark_adjusting(&sh, frame, adj);
        }
    }
    state.emit_snapshot(&app);
    Ok(adj.into())
}

#[tauri::command]
pub fn set_frame_frontier(
    app: AppHandle,
    state: State<'_, AppState>,
    frame: u32,
    frontier: FrontierParamsDto,
) -> Result<FrontierParamsDto, String> {
    let fp: FrontierParams = frontier.into();
    let (sh, adj, sync_core) = {
        let mut g = state.inner.lock().unwrap();
        let idx = g
            .frames
            .iter()
            .position(|s| s.frame == frame)
            .ok_or_else(|| format!("Frame F{frame:02} not found"))?;
        if !g.is_frame_tone_editable(&g.frames[idx]) {
            return Err(format!("Frame F{frame:02} is locked ({})", g.frames[idx].state.label()));
        }
        let slot = &mut g.frames[idx];
        slot.frontier = fp;
        let sync_core = matches!(slot.state, FrameState::Prescanned | FrameState::Adjusting);
        if slot.state == FrameState::Prescanned {
            slot.state = FrameState::Adjusting;
        }
        let adj = slot.adjust;
        (g.shared.clone(), adj, sync_core)
    };
    if sync_core {
        if let Some(sh) = sh {
            scanflow::mark_adjusting_with_frontier(&sh, frame, adj, fp);
        }
    }
    state.emit_snapshot(&app);
    Ok(fp.into())
}

#[tauri::command]
pub fn apply_adjust_to_remaining(
    app: AppHandle,
    state: State<'_, AppState>,
    adjust: AdjustDto,
) -> Result<u32, String> {
    let adj: Adjust = adjust.into();
    let (sh, count, to_sync) = {
        let mut g = state.inner.lock().unwrap();
        let mut count = 0u32;
        let mut to_sync = vec![];
        for i in 0..g.frames.len() {
            if g.is_frame_tone_editable(&g.frames[i]) {
                let slot = &mut g.frames[i];
                slot.adjust = adj;
                if matches!(slot.state, FrameState::Prescanned | FrameState::Adjusting) {
                    slot.state = FrameState::Adjusting;
                    to_sync.push(slot.frame);
                }
                count += 1;
            }
        }
        (g.shared.clone(), count, to_sync)
    };
    if let Some(sh) = sh {
        for &f in &to_sync {
            scanflow::mark_adjusting(&sh, f, adj);
        }
    }
    state.emit_snapshot(&app);
    Ok(count)
}

/// Apply CMY + Density (`adjust`) ONLY to all editable subsequent frames AFTER `from_frame`
/// in reverse scan order (`frame < from_frame`), preserving each frame's individual Frontier
/// look/tone/orientation settings. Used by the Hold toggle to couple CMY/D to subsequent frames.
#[tauri::command]
pub fn apply_adjust_to_after(
    app: AppHandle,
    state: State<'_, AppState>,
    from_frame: u32,
    adjust: AdjustDto,
) -> Result<u32, String> {
    let adj: Adjust = adjust.into();
    let (sh, count, to_sync) = {
        let mut g = state.inner.lock().unwrap();
        let mut count = 0u32;
        let mut to_sync = vec![];
        for i in 0..g.frames.len() {
            if g.frames[i].frame < from_frame && g.is_frame_tone_editable(&g.frames[i]) {
                let slot = &mut g.frames[i];
                slot.adjust = adj;
                if matches!(slot.state, FrameState::Prescanned | FrameState::Adjusting) {
                    slot.state = FrameState::Adjusting;
                    to_sync.push(slot.frame);
                }
                count += 1;
            }
        }
        (g.shared.clone(), count, to_sync)
    };
    if let Some(sh) = sh {
        for &f in &to_sync {
            scanflow::mark_adjusting(&sh, f, adj);
        }
    }
    state.emit_snapshot(&app);
    Ok(count)
}

#[tauri::command]
pub fn apply_grade_to_remaining(
    app: AppHandle,
    state: State<'_, AppState>,
    adjust: AdjustDto,
    frontier: FrontierParamsDto,
) -> Result<u32, String> {
    let adj: Adjust = adjust.into();
    let fp: FrontierParams = frontier.into();
    let (sh, count, to_sync) = {
        let mut g = state.inner.lock().unwrap();
        let mut count = 0u32;
        let mut to_sync = vec![];
        for i in 0..g.frames.len() {
            if g.is_frame_tone_editable(&g.frames[i]) {
                let slot = &mut g.frames[i];
                slot.adjust = adj;
                slot.frontier = fp;
                if matches!(slot.state, FrameState::Prescanned | FrameState::Adjusting) {
                    slot.state = FrameState::Adjusting;
                    to_sync.push(slot.frame);
                }
                count += 1;
            }
        }
        (g.shared.clone(), count, to_sync)
    };
    if let Some(sh) = sh {
        for &f in &to_sync {
            scanflow::mark_adjusting_with_frontier(&sh, f, adj, fp);
        }
    }
    state.emit_snapshot(&app);
    Ok(count)
}

/// Apply all Frontier Look/Tone/Effects settings (scene, tone, highlight/shadow contrast, saturation,
/// Hyper-Sharpness, Hyper-Tone, monotone, High AWB, Skin Weight, Fuji Green, film channel) to every
/// tone-editable frame AFTER `from_frame` in reverse scan order (`frame < from_frame`), preserving each
/// frame's individual DCMY `adjust` and `orientation`.
#[tauri::command]
pub fn apply_look_to_after(
    app: AppHandle,
    state: State<'_, AppState>,
    from_frame: u32,
    frontier: FrontierParamsDto,
) -> Result<u32, String> {
    let src_fp: FrontierParams = frontier.into();
    let (sh, count, to_sync) = {
        let mut g = state.inner.lock().unwrap();
        let mut count = 0u32;
        let mut to_sync = vec![];
        for i in 0..g.frames.len() {
            if g.frames[i].frame < from_frame && g.is_frame_tone_editable(&g.frames[i]) {
                let slot = &mut g.frames[i];
                let keep_orient = slot.frontier.orientation;
                let mut next_fp = src_fp;
                next_fp.orientation = keep_orient;
                slot.frontier = next_fp;
                if matches!(slot.state, FrameState::Prescanned | FrameState::Adjusting) {
                    slot.state = FrameState::Adjusting;
                    to_sync.push((slot.frame, slot.adjust, next_fp));
                }
                count += 1;
            }
        }
        (g.shared.clone(), count, to_sync)
    };
    if let Some(sh) = sh {
        for &(f, adj, fp) in &to_sync {
            scanflow::mark_adjusting_with_frontier(&sh, f, adj, fp);
        }
    }
    state.emit_snapshot(&app);
    Ok(count)
}

#[tauri::command]
pub fn nudge_frame_position(
    app: AppHandle,
    state: State<'_, AppState>,
    frame: u32,
    action: String,
) -> Result<i32, String> {
    use sp500_core::payload::represcan;
    let (sh, next_shift, changed) = {
        let mut g = state.inner.lock().unwrap();
        if g.phase != crate::bridge::Phase::Adjusting {
            return Err("Frame positioning is only available during adjustment.".into());
        }
        let max_s = represcan::max_shift_for_mask(g.cfg.mask);
        let idx = g
            .frames
            .iter()
            .position(|s| s.frame == frame)
            .ok_or_else(|| format!("Frame F{frame:02} not found"))?;
        if !g.is_frame_position_editable(&g.frames[idx]) {
            return Err(format!("Frame F{frame:02} is locked ({})", g.frames[idx].state.label()));
        }
        let slot = &mut g.frames[idx];
        let cur = slot.frame_shift;
        let next = match action.trim().to_ascii_lowercase().as_str() {
            "frame_back" | "frame-back" | "z" => (cur - represcan::COARSE_STEP_001MM).clamp(-max_s, max_s),
            "step1_back" | "step1-back" => (cur - represcan::STEP_1MM_001MM).clamp(-max_s, max_s),
            "micro_back" | "micro-back" | "x" => (cur - represcan::MICRO_STEP_001MM).clamp(-max_s, max_s),
            "fine_back" | "fine-back" => (cur - represcan::FINE_STEP_001MM).clamp(-max_s, max_s),
            "fine_fwd" | "fine-fwd" => (cur + represcan::FINE_STEP_001MM).clamp(-max_s, max_s),
            "micro_fwd" | "micro-fwd" | "c" => (cur + represcan::MICRO_STEP_001MM).clamp(-max_s, max_s),
            "step1_fwd" | "step1-fwd" => (cur + represcan::STEP_1MM_001MM).clamp(-max_s, max_s),
            "frame_fwd" | "frame-fwd" | "v" => (cur + represcan::COARSE_STEP_001MM).clamp(-max_s, max_s),
            "reset" | "center" | "0" => 0,
            other => return Err(format!("Unknown frame position action: {other}")),
        };
        let changed = next != cur;
        if changed {
            slot.frame_shift = next;
            slot.state = FrameState::Adjusting;
        }
        (g.shared.clone(), next, changed)
    };
    if changed {
        if let Some(sh) = sh {
            scanflow::set_frame_shift(&sh, frame, next_shift);
        }
        state.emit_snapshot(&app);
    }
    Ok(next_shift)
}

#[tauri::command]
pub fn set_frame_shift_exact(
    app: AppHandle,
    state: State<'_, AppState>,
    frame: u32,
    shift_001mm: i32,
) -> Result<i32, String> {
    use sp500_core::payload::represcan;
    let (sh, clamped, changed) = {
        let mut g = state.inner.lock().unwrap();
        let max_s = represcan::max_shift_for_mask(g.cfg.mask);
        let clamped = shift_001mm.clamp(-max_s, max_s);
        let idx = g
            .frames
            .iter()
            .position(|s| s.frame == frame)
            .ok_or_else(|| format!("Frame F{frame:02} not found"))?;
        if !g.is_frame_position_editable(&g.frames[idx]) {
            return Err(format!("Frame F{frame:02} is locked ({})", g.frames[idx].state.label()));
        }
        let slot = &mut g.frames[idx];
        let changed = slot.frame_shift != clamped;
        if changed {
            slot.frame_shift = clamped;
            slot.state = FrameState::Adjusting;
        }
        (g.shared.clone(), clamped, changed)
    };
    if changed {
        if let Some(sh) = sh {
            scanflow::set_frame_shift(&sh, frame, clamped);
        }
        state.emit_snapshot(&app);
    }
    Ok(clamped)
}

#[tauri::command]
pub fn apply_shift_to_remaining(
    app: AppHandle,
    state: State<'_, AppState>,
    shift_001mm: i32,
) -> Result<u32, String> {
    use sp500_core::payload::represcan;
    let (sh, clamped, editable) = {
        let mut g = state.inner.lock().unwrap();
        let max_s = represcan::max_shift_for_mask(g.cfg.mask);
        let clamped = shift_001mm.clamp(-max_s, max_s);
        let mut editable = vec![];
        for slot in g.frames.iter_mut() {
            if matches!(slot.state, FrameState::Prescanned | FrameState::Adjusting) {
                slot.frame_shift = clamped;
                slot.state = FrameState::Adjusting;
                editable.push(slot.frame);
            }
        }
        (g.shared.clone(), clamped, editable)
    };
    // Lock `sh` strictly outside `state.inner` lock (prevents AB/BA deadlock with worker).
    if let Some(sh) = sh {
        for &f in &editable {
            scanflow::set_frame_shift(&sh, f, clamped);
        }
    }
    state.emit_snapshot(&app);
    Ok(editable.len() as u32)
}

/// Reset CMY/D adjustments to neutral `(0, 0, 0, 0)` on `from_frame` and all subsequent editable
/// frames (`frame <= from_frame`) — used when toggling Hold OFF per SP500 manual §10.10.
#[tauri::command]
pub fn reset_adjust_from(
    app: AppHandle,
    state: State<'_, AppState>,
    from_frame: u32,
) -> Result<u32, String> {
    let neutral = Adjust::default();
    let (sh, count, to_sync) = {
        let mut g = state.inner.lock().unwrap();
        let mut count = 0u32;
        let mut to_sync = vec![];
        for i in 0..g.frames.len() {
            if g.frames[i].frame <= from_frame && g.is_frame_tone_editable(&g.frames[i]) {
                let slot = &mut g.frames[i];
                slot.adjust = neutral;
                if matches!(slot.state, FrameState::Prescanned | FrameState::Adjusting) {
                    slot.state = FrameState::Adjusting;
                    to_sync.push(slot.frame);
                }
                count += 1;
            }
        }
        (g.shared.clone(), count, to_sync)
    };
    if let Some(sh) = sh {
        for &f in &to_sync {
            scanflow::mark_adjusting(&sh, f, neutral);
        }
    }
    state.emit_snapshot(&app);
    Ok(count)
}

#[tauri::command]
pub fn unpass_frame(
    app: AppHandle,
    state: State<'_, AppState>,
    frame: u32,
) -> Result<bool, String> {
    let (local_restored, sh) = {
        let mut g = state.inner.lock().unwrap();
        let scanning = g.scanning;
        if let Some(slot) = g.frames.iter_mut().find(|s| s.frame == frame) {
            if slot.state == FrameState::Passed && (slot.post_passed || slot.fine_cache_path.is_some()) {
                slot.post_passed = false;
                slot.state = if slot.fine_cache_path.is_some() {
                    FrameState::Done
                } else if scanning == Some(frame) {
                    FrameState::Scanning
                } else {
                    FrameState::Queued
                };
                (true, None)
            } else {
                (false, g.shared.clone())
            }
        } else {
            return Ok(false);
        }
    };
    if local_restored {
        state.emit_snapshot(&app);
        return Ok(true);
    }
    let Some(sh) = sh else { return Ok(false); };
    let ok = scanflow::unpass_frame(&sh, frame);
    if ok {
        let mut g = state.inner.lock().unwrap();
        if let Some(slot) = g.frames.iter_mut().find(|s| s.frame == frame) {
            if slot.state == FrameState::Passed {
                slot.state = FrameState::Adjusting;
            }
        }
    }
    state.emit_snapshot(&app);
    Ok(ok)
}

#[derive(Debug, Clone, serde::Deserialize)]
pub struct BatchFrameItemDto {
    pub frame: u32,
    pub pass: bool,
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct BatchConfirmResultDto {
    pub queued: u32,
    pub passed: u32,
}

#[tauri::command]
pub fn confirm_batch_frames(
    app: AppHandle,
    state: State<'_, AppState>,
    items: Vec<BatchFrameItemDto>,
) -> Result<BatchConfirmResultDto, String> {
    let (sh, payload) = {
        let g = state.inner.lock().unwrap();
        let mut out = Vec::with_capacity(items.len());
        for it in &items {
            if let Some(slot) = g.frames.iter().find(|s| s.frame == it.frame) {
                out.push((slot.frame, slot.adjust, Some(slot.frontier), it.pass));
            }
        }
        (g.shared.clone(), out)
    };
    let Some(sh) = sh else {
        return Ok(BatchConfirmResultDto { queued: 0, passed: 0 });
    };
    let (queued, passed) = scanflow::confirm_batch(&sh, &payload);
    if queued > 0 || passed > 0 {
        let mut g = state.inner.lock().unwrap();
        for &(frame, _adj, _fp, pass) in &payload {
            if let Some(slot) = g.frames.iter_mut().find(|s| s.frame == frame) {
                if matches!(slot.state, FrameState::Prescanned | FrameState::Adjusting | FrameState::Passed) {
                    slot.state = if pass { FrameState::Passed } else { FrameState::Queued };
                }
            }
            if g.waiting_for == Some(frame) {
                g.waiting_for = None;
            }
        }
    }
    state.emit_snapshot(&app);
    Ok(BatchConfirmResultDto { queued, passed })
}

#[tauri::command]
pub fn save_format_presets(
    app: AppHandle,
    state: State<'_, AppState>,
    presets: Vec<crate::bridge::ScanFormatPresetDto>,
    active_id: String,
) -> Result<SnapshotDto, String> {
    {
        let mut g = state.inner.lock().unwrap();
        if presets.is_empty() {
            return Err("At least one format preset is required.".into());
        }
        g.format_presets = presets;
        if g.format_presets.iter().any(|p| p.id == active_id) {
            g.active_format_id = active_id;
        } else if let Some(first_vis) = g.format_presets.iter().find(|p| p.visible) {
            g.active_format_id = first_vis.id.clone();
        } else {
            g.active_format_id = g.format_presets[0].id.clone();
        }
        g.apply_active_format();
        state.log.note(format!(
            "Saved {}",
            crate::bridge::format_presets_summary(&g.format_presets, &g.active_format_id, g.cfg.mask)
        ));
    }
    state.save_persistent_settings();
    let snap = state.snapshot();
    state.emit_snapshot(&app);
    Ok(snap)
}

#[tauri::command]
pub fn select_format_preset(
    app: AppHandle,
    state: State<'_, AppState>,
    id: String,
) -> Result<SnapshotDto, String> {
    {
        let mut g = state.inner.lock().unwrap();
        if g.busy || matches!(g.phase, Phase::Prescanning | Phase::Adjusting) {
            return Err("Scan format is locked once prescan begins.".into());
        }
        if !g.format_presets.iter().any(|p| p.id == id) {
            return Err(format!("Format preset '{id}' not found."));
        }
        g.active_format_id = id;
        g.apply_active_format();
        state.log.note(format!(
            "Selected {}",
            crate::bridge::format_presets_summary(&g.format_presets, &g.active_format_id, g.cfg.mask)
        ));
    }
    state.save_persistent_settings();
    let snap = state.snapshot();
    state.emit_snapshot(&app);
    Ok(snap)
}

#[tauri::command]
pub fn confirm_frame(
    app: AppHandle,
    state: State<'_, AppState>,
    frame: u32,
) -> Result<ConfirmResultDto, String> {
    let (sh, adj, fp) = {
        let g = state.inner.lock().unwrap();
        let (adj, fp) = g
            .frames
            .iter()
            .find(|s| s.frame == frame)
            .map(|s| (s.adjust, s.frontier))
            .unwrap_or_else(|| (Adjust::default(), g.cfg.frontier));
        (g.shared.clone(), adj, fp)
    };
    let Some(sh) = sh else {
        return Ok(ConfirmResultDto {
            confirmed: false,
            next_frame: None,
        });
    };
    // Call `scanflow::confirm_with_frontier` outside `state.inner` lock.
    let ok = scanflow::confirm_with_frontier(&sh, frame, adj, fp);
    let next_frame = if ok {
        let mut g = state.inner.lock().unwrap();
        if let Some(slot) = g.frames.iter_mut().find(|s| s.frame == frame) {
            if matches!(slot.state, FrameState::Prescanned | FrameState::Adjusting) {
                slot.state = FrameState::Queued;
            }
        }
        if g.waiting_for == Some(frame) {
            g.waiting_for = None;
        }
        // Pick the next unconfirmed frame in reverse frame-number order (highest below `frame`, else highest overall).
        let mut found = g
            .frames
            .iter()
            .rev()
            .find(|s| {
                s.frame < frame
                    && matches!(s.state, FrameState::Prescanned | FrameState::Adjusting)
            })
            .map(|s| s.frame);
        if found.is_none() {
            found = g
                .frames
                .iter()
                .rev()
                .find(|s| matches!(s.state, FrameState::Prescanned | FrameState::Adjusting))
                .map(|s| s.frame);
        }
        found
    } else {
        None
    };
    state.emit_snapshot(&app);
    Ok(ConfirmResultDto {
        confirmed: ok,
        next_frame,
    })
}

#[tauri::command]
pub fn confirm_all_remaining(app: AppHandle, state: State<'_, AppState>) -> u32 {
    let (sh, to_sync) = {
        let g = state.inner.lock().unwrap();
        let list: Vec<(u32, Adjust, FrontierParams)> = g
            .frames
            .iter()
            .filter(|s| matches!(s.state, FrameState::Prescanned | FrameState::Adjusting))
            .map(|s| (s.frame, s.adjust, s.frontier))
            .collect();
        (g.shared.clone(), list)
    };
    let Some(sh) = sh else { return 0 };
    for (f, adj, fp) in to_sync {
        scanflow::mark_adjusting_with_frontier(&sh, f, adj, fp);
    }
    let n = scanflow::confirm_all(&sh);
    if n > 0 {
        let mut g = state.inner.lock().unwrap();
        for slot in &mut g.frames {
            if matches!(slot.state, FrameState::Prescanned | FrameState::Adjusting) {
                slot.state = FrameState::Queued;
            }
        }
        g.waiting_for = None;
    }
    state.emit_snapshot(&app);
    n
}

#[tauri::command]
pub fn pass_frame(
    app: AppHandle,
    state: State<'_, AppState>,
    frame: u32,
) -> Result<ConfirmResultDto, String> {
    let (local_done, sh) = {
        let mut g = state.inner.lock().unwrap();
        let roll_stage = g.roll_stage;
        let deferred = g.roll_deferred_export;
        let Some(idx) = g.frames.iter().position(|s| s.frame == frame) else {
            return Ok(ConfirmResultDto { confirmed: false, next_frame: None });
        };
        let st = g.frames[idx].state;
        if matches!(st, FrameState::Prescanned | FrameState::Adjusting) {
            (None, g.shared.clone())
        } else if deferred
            && !matches!(roll_stage, RollStageDto::Exporting | RollStageDto::Complete)
            && matches!(st, FrameState::Queued | FrameState::Scanning | FrameState::Done)
            && (st != FrameState::Done || g.frames[idx].fine_cache_path.is_some())
        {
            g.frames[idx].state = FrameState::Passed;
            g.frames[idx].post_passed = true;
            let next_frame = if roll_stage == RollStageDto::Reviewing {
                g.frames
                    .iter()
                    .rev()
                    .find(|s| s.frame < frame && s.state == FrameState::Done && !s.post_passed)
                    .or_else(|| {
                        g.frames
                            .iter()
                            .rev()
                            .find(|s| s.state == FrameState::Done && !s.post_passed)
                    })
                    .map(|s| s.frame)
            } else {
                g.frames
                    .iter()
                    .rev()
                    .find(|s| {
                        s.frame < frame
                            && matches!(s.state, FrameState::Prescanned | FrameState::Adjusting)
                    })
                    .or_else(|| {
                        g.frames
                            .iter()
                            .rev()
                            .find(|s| matches!(s.state, FrameState::Prescanned | FrameState::Adjusting))
                    })
                    .or_else(|| {
                        g.frames
                            .iter()
                            .rev()
                            .find(|s| s.frame < frame && s.state == FrameState::Done && !s.post_passed)
                    })
                    .map(|s| s.frame)
            };
            (Some(next_frame), None)
        } else {
            return Ok(ConfirmResultDto { confirmed: false, next_frame: None });
        }
    };
    if let Some(next_frame) = local_done {
        state.emit_snapshot(&app);
        return Ok(ConfirmResultDto { confirmed: true, next_frame });
    }
    let Some(sh) = sh else {
        return Ok(ConfirmResultDto {
            confirmed: false,
            next_frame: None,
        });
    };
    let ok = scanflow::pass_frame(&sh, frame);
    let next_frame = if ok {
        let mut g = state.inner.lock().unwrap();
        if let Some(slot) = g.frames.iter_mut().find(|s| s.frame == frame) {
            if matches!(slot.state, FrameState::Prescanned | FrameState::Adjusting) {
                slot.state = FrameState::Passed;
            }
        }
        if g.waiting_for == Some(frame) {
            g.waiting_for = None;
        }
        let mut found = g
            .frames
            .iter()
            .rev()
            .find(|s| {
                s.frame < frame
                    && matches!(s.state, FrameState::Prescanned | FrameState::Adjusting)
            })
            .map(|s| s.frame);
        if found.is_none() {
            found = g
                .frames
                .iter()
                .rev()
                .find(|s| matches!(s.state, FrameState::Prescanned | FrameState::Adjusting))
                .map(|s| s.frame);
        }
        found
    } else {
        None
    };
    state.emit_snapshot(&app);
    Ok(ConfirmResultDto {
        confirmed: ok,
        next_frame,
    })
}

#[tauri::command]
pub fn pass_all_remaining(app: AppHandle, state: State<'_, AppState>) -> u32 {
    let sh = state.inner.lock().unwrap().shared.clone();
    let Some(sh) = sh else { return 0 };
    let n = scanflow::pass_all(&sh);
    if n > 0 {
        let mut g = state.inner.lock().unwrap();
        for slot in &mut g.frames {
            if matches!(slot.state, FrameState::Prescanned | FrameState::Adjusting) {
                slot.state = FrameState::Passed;
            }
        }
        g.waiting_for = None;
    }
    state.emit_snapshot(&app);
    n
}

#[tauri::command]
pub fn rotate_all_remaining(
    app: AppHandle,
    state: State<'_, AppState>,
    delta_deg: i32,
) -> Result<u32, String> {
    let (sh, count, to_sync) = {
        let mut g = state.inner.lock().unwrap();
        let mut count = 0u32;
        let mut to_sync = vec![];
        for i in 0..g.frames.len() {
            if g.is_frame_tone_editable(&g.frames[i]) {
                let slot = &mut g.frames[i];
                let cur_deg = slot.frontier.orientation.degrees() as i32;
                let next_deg = (cur_deg + delta_deg).rem_euclid(360);
                if let Ok(orient) = sp500_core::render::Orientation::from_degrees(next_deg) {
                    slot.frontier.orientation = orient;
                }
                if matches!(slot.state, FrameState::Prescanned | FrameState::Adjusting) {
                    slot.state = FrameState::Adjusting;
                    to_sync.push((slot.frame, slot.adjust, slot.frontier));
                }
                count += 1;
            }
        }
        (g.shared.clone(), count, to_sync)
    };
    if let Some(sh) = sh {
        for &(f, adj, fp) in &to_sync {
            scanflow::mark_adjusting_with_frontier(&sh, f, adj, fp);
        }
    }
    state.emit_snapshot(&app);
    Ok(count)
}

/// Fast binary frame render returning RGBA8 + 256-bin R/G/B/Luma histogram via `tauri::ipc::Response`.
/// Once a frame's high-resolution fine scan has finished, returns the scanned high-res image instead
/// of the low-resolution prescan preview (for graded viewing).
/// `async`: a plain command runs on the window's own thread and would freeze it for the whole redraw.
#[tauri::command(async)]
pub fn render_frame_buffer(
    state: State<'_, AppState>,
    frame: u32,
    adjust: Option<AdjustDto>,
    frontier: Option<FrontierParamsDto>,
    neutral: Option<bool>,
    frame_shift: Option<i32>,
) -> Result<Response, String> {
    let want_neutral = neutral.unwrap_or(false);
    let (proxy_opt, fine_opt, img_opt, film, eff_adj, eff_fp, preview_shift, roll_base, has_ir, fine_had_ir, mask, mag_rate_pct, ccd_rect, opt_mag, unit_nega, frontier_tables) = {
        let g = state.inner.lock().unwrap();
        let slot = g.frames.iter().find(|s| s.frame == frame).ok_or("Frame not found")?;
        let eff_adj: Adjust = adjust.map(Into::into).unwrap_or(slot.adjust);
        let eff_fp: FrontierParams = frontier.map(Into::into).unwrap_or(slot.frontier);
        let eff_shift: i32 = frame_shift.unwrap_or(slot.frame_shift);
        let preview_shift: i32 = eff_shift.saturating_sub(slot.img_shift_001mm);
        let has_ir = slot.img.as_ref().map(|i| i.ir.is_some()).unwrap_or(false);
        let proxy_opt = slot.fine_proxy.clone();
        let fine_had_ir = slot.fine_had_ir;
        let fine_opt = if proxy_opt.is_none() && !want_neutral && slot.fine_img.is_some() {
            slot.fine_img.clone()
        } else {
            None
        };
        let img_opt = if proxy_opt.is_none() && fine_opt.is_none() { slot.img.clone() } else { None };
        let center_off = if g.cfg.auto_center_frame { slot.center_offset_ccd } else { (0, 0) };
        let ccd_rect = g.cfg.effective_ccd_rect_for_frame(center_off);
        (proxy_opt, fine_opt, img_opt, g.cfg.film, eff_adj, eff_fp, preview_shift, g.roll_base, has_ir, fine_had_ir, g.cfg.mask, g.cfg.mag_rate_pct, ccd_rect, g.cfg.effective_opt_mag(), g.cfg.unit_nega_input, g.active_frontier_tables())
    };
    if let Some(proxy) = proxy_opt {
        let bytes = imaging::render_fine_proxy_binary_with_unit_and_tables(
            &proxy,
            film,
            eff_adj,
            eff_fp,
            roll_base,
            want_neutral,
            mag_rate_pct,
            fine_had_ir,
            unit_nega,
            frontier_tables,
        );
        return Ok(Response::new(bytes));
    }
    if let Some((fw, fh, rgb8)) = fine_opt {
        let is_bw = film == sp500_core::scanflow::FilmType::BwNeg
            || matches!(eff_fp.monotone, sp500_core::render::MonotoneMode::Bw);
        let bytes = imaging::pack_rgb8_binary(fw, fh, &rgb8, has_ir, is_bw, true);
        return Ok(Response::new(bytes));
    }
    let img = img_opt.ok_or("Frame not prescanned yet")?;
    let bytes = imaging::render_binary_with_ccd_rect_unit_and_tables(
        &img,
        film,
        eff_adj,
        eff_fp,
        roll_base,
        want_neutral,
        preview_shift,
        mask,
        mag_rate_pct,
        ccd_rect,
        opt_mag,
        unit_nega,
        frontier_tables,
    );
    Ok(Response::new(bytes))
}

#[tauri::command]
pub fn get_logs(state: State<'_, AppState>, limit: Option<usize>) -> LogBatchDto {
    let n = limit.unwrap_or(400).clamp(20, 4000);
    let debug_mode = state.inner.lock().unwrap().debug_mode;
    let all = state.log.lines();
    let filtered: Vec<String> = if debug_mode {
        all
    } else {
        all.into_iter()
            .filter(|line| {
                line.contains("\tERR\t") || line.contains("\tWARN\t") || line.contains("\tNOTE\t")
            })
            .collect()
    };
    let total = filtered.len();
    let start = total.saturating_sub(n);
    LogBatchDto {
        total,
        path: state.log.path().map(|p| p.display().to_string()),
        lines: filtered[start..].to_vec(),
    }
}

#[tauri::command]
pub async fn pick_contact_sheet_image(kind: String) -> Result<Option<String>, String> {
    let title = if kind.eq_ignore_ascii_case("background") {
        "Choose Custom Contact Sheet Background Template (2:3 Vertical PNG/JPG)"
    } else {
        "Choose Custom Lab Logo Image (PNG/JPG)"
    };
    let Some(handle) = rfd::AsyncFileDialog::new()
        .set_title(title)
        .add_filter("Image files", &["png", "jpg", "jpeg"])
        .pick_file()
        .await
    else {
        return Ok(None);
    };
    Ok(Some(handle.path().display().to_string()))
}

#[tauri::command]
pub async fn pick_output_folder(
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<Option<String>, String> {
    let current = state.inner.lock().unwrap().cfg.out_dir.clone();
    let mut dlg = rfd::AsyncFileDialog::new().set_title("Choose SP500 Output Folder");
    if current.exists() {
        dlg = dlg.set_directory(&current);
    } else if let Some(parent) = current.parent().filter(|p| p.exists()) {
        dlg = dlg.set_directory(parent);
    }
    let Some(picked_handle) = dlg.pick_folder().await else {
        return Ok(None);
    };
    let picked = picked_handle.path().to_path_buf();
    let path_str = picked.display().to_string();
    {
        let mut g = state.inner.lock().unwrap();
        if !g.busy && !matches!(g.phase, Phase::Prescanning | Phase::Adjusting) {
            g.cfg.out_dir = picked;
            g.cfg.meta.folder_override = None;
        }
    }
    state.save_persistent_settings();
    state.emit_snapshot(&app);
    Ok(Some(path_str))
}

#[tauri::command]
pub async fn pick_payload_file(
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<Option<SnapshotDto>, String> {
    let Some(handle) = rfd::AsyncFileDialog::new()
        .set_title("Load Captured XP Payload File (.txt)")
        .add_filter("Text files", &["txt", "log"])
        .pick_file()
        .await
    else {
        return Ok(None);
    };
    let path = handle.path().to_path_buf();
    let text = std::fs::read_to_string(&path).map_err(|e| format!("Failed to read file: {e}"))?;
    let parsed = scanflow::load_payload_file(&text)?;
    let count = parsed.len();
    {
        let mut g = state.inner.lock().unwrap();
        g.cfg.payloads = parsed;
        g.payload_file = Some(path.display().to_string());
        g.status = format!("Loaded {count} captured XP payload(s) from {}", path.display());
        g.status_kind = StatusKind::Ok;
    }
    let snap = state.snapshot();
    state.emit_snapshot(&app);
    Ok(Some(snap))
}

/// Save a scanner's ID file (`Luke_U_idfile.bin`), used from then on whenever that scanner connects.
#[tauri::command]
pub async fn import_unit_profile(app: AppHandle, state: State<'_, AppState>) -> Result<Option<SnapshotDto>, String> {
    let Some(handle) = rfd::AsyncFileDialog::new()
        .set_title("Import Scanner Profile (Luke_U_idfile.bin)")
        .add_filter("Scanner ID file", &["bin"])
        .pick_file()
        .await
    else {
        return Ok(None);
    };
    let bytes = std::fs::read(handle.path()).map_err(|e| format!("Failed to read file: {e}"))?;
    {
        let mut g = state.inner.lock().unwrap();
        g.import_unit_file(&bytes)?;
    }
    let snap = state.snapshot();
    state.emit_snapshot(&app);
    Ok(Some(snap))
}

#[tauri::command]
pub fn clear_payload_file(app: AppHandle, state: State<'_, AppState>) -> SnapshotDto {
    {
        let mut g = state.inner.lock().unwrap();
        g.cfg.payloads.clear();
        g.payload_file = None;
    }
    let snap = state.snapshot();
    state.emit_snapshot(&app);
    snap
}

#[tauri::command]
pub fn import_frontier_tables(app: AppHandle, state: State<'_, AppState>) -> Result<Option<SnapshotDto>, String> {
    let dir = rfd::FileDialog::new()
        .set_title("Select Frontier S2 Profile Folder (ColorData.dat / FS3D_PD2Srgb.prf / NegaRefParam.dat / NegaAeParam.dat)")
        .pick_folder();
    let Some(dir) = dir else {
        return Ok(None);
    };
    let snap = state.import_frontier_tables_from_dir(&dir)?;
    state.emit_snapshot(&app);
    Ok(Some(snap))
}

#[tauri::command]
pub fn clear_frontier_tables(app: AppHandle, state: State<'_, AppState>) -> Result<SnapshotDto, String> {
    let snap = state.clear_frontier_tables()?;
    state.emit_snapshot(&app);
    Ok(snap)
}

#[tauri::command]
pub fn open_folder(path: String) -> Result<(), String> {
    let p = PathBuf::from(&path);
    let target = if p.is_file() {
        p.parent().map(|d| d.to_path_buf()).unwrap_or(p)
    } else {
        p
    };
    if !target.exists() {
        std::fs::create_dir_all(&target).map_err(|e| format!("Could not create folder: {e}"))?;
    }
    #[cfg(target_os = "macos")]
    let res = std::process::Command::new("open").arg(&target).spawn();
    #[cfg(target_os = "windows")]
    let res = std::process::Command::new("explorer").arg(&target).spawn();
    #[cfg(all(not(target_os = "macos"), not(target_os = "windows")))]
    let res = std::process::Command::new("xdg-open").arg(&target).spawn();

    res.map(|_| ()).map_err(|e| format!("Could not open folder: {e}"))
}

#[tauri::command]
pub fn get_backend_options() -> serde_json::Value {
    serde_json::json!({
        "carriers": [
            { "id": "Strip135", "label": "135 Strip / Roll (NC)", "short": "135 Strip" },
            { "id": "Mount135", "label": "135 Mounted Slides (SC)", "short": "135 Slides" },
            { "id": "Aps240", "label": "240 / APS (IX)", "short": "240 APS" }
        ],
        "films": [
            { "id": "ColorNeg", "label": "Colour Negative (C-41)", "short": "C-41 Neg" },
            { "id": "ColorPos", "label": "Colour Positive (Slide)", "short": "Slide" },
            { "id": "BwNeg", "label": "B&W Negative", "short": "B&W Neg" }
        ],
        "output_definitions": [
            { "id": "1base", "label": "1-Base (600×400, Mode 0 AA)", "mode": "Mode0" },
            { "id": "4base", "label": "4-Base (1840×1232, Mode 1 AA)", "mode": "Mode1" },
            { "id": "16base", "label": "16-Base (3360×2240, Mode 2 AA)", "mode": "Mode2" },
            { "id": "10x15", "label": "10×15\" (4500×3000, Mode 2 AA)", "mode": "Mode2" },
            { "id": "12x18", "label": "Max 12×18\" (5400×3600, Mode 2)", "mode": "Mode2" },
            { "id": "native", "label": "Native 1:1 (Raw Sensor, No Resize)", "mode": null }
        ],
        "resolutions": [
            { "id": "Mode0", "label": "Mode 0 (1-shot, ~1751×2599)", "bit": "0x0400" },
            { "id": "Mode1", "label": "Mode 1 (2-shot, ~1751×2600)", "bit": "0x0800" },
            { "id": "Mode2", "label": "Mode 2 (4-shot, ~3502×5198)", "bit": "0x1000" }
        ],
        "formats": [
            { "id": "Jpeg", "label": "JPEG 8-bit", "ext": "jpg" },
            { "id": "Tiff16", "label": "TIFF 16-bit", "ext": "tif" },
            { "id": "Png", "label": "PNG 8-bit", "ext": "png" }
        ],
        "prescan_kinds": [
            { "id": "FirstThenNormal", "label": "Fast F01 (0x3112), then Normal (0x310c)" },
            { "id": "AllNormal", "label": "Normal prescan (0x310c) for all frames" },
            { "id": "AllFast", "label": "Fast prescan (0x3112) for all frames" }
        ],
        "backends": [
            { "id": BackendKind::Mock, "label": "Simulated (Mock)" },
            { "id": BackendKind::Usb, "label": crate::bridge::usb_backend_label() }
        ],
        "mock_scenarios": [
            { "id": MockScenario::AppNormal, "label": "Normal Cold Start + Unit ID" },
            { "id": MockScenario::ResumedSession, "label": "Resumed Session (Already Initialized)" },
            { "id": MockScenario::LoaderStage, "label": "Loader Stage (Auto-Boot 0x1077)" },
            { "id": MockScenario::CarrierLinkError, "label": "Carrier Link Error (0x14b4 fault)" },
            { "id": MockScenario::ManualFrameAlign, "label": "Manual 1st-Frame Align (0x311b fallback)" },
            { "id": MockScenario::Mfc10ar, "label": "MFC-10AR Manual Carrier (Single-Frame Live Gate)" }
        ]
    })
}
