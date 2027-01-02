pub mod bridge;
pub mod commands;
pub mod imaging;
pub mod win_driver;

use bridge::AppState;
use tauri::{Emitter, Manager, RunEvent, WindowEvent};

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let state = AppState::new();
    let auto = std::env::var_os("SP500_GUI_AUTOSCAN").is_some();

    let app = tauri::Builder::default()
        .manage(state)
        .setup(move |app| {
            if auto {
                let handle = app.handle().clone();
                let st = app.state::<AppState>();
                st.spawn_connect(handle, true);
            }
            Ok(())
        })
        .on_window_event(|window, event| {
            if let WindowEvent::CloseRequested { api, .. } = event {
                let st = window.state::<AppState>();
                if !st.is_exiting() && (st.is_powered_session() || st.has_pending_bg_exports()) {
                    api.prevent_close();
                    let _ = window.show();
                    let _ = window.set_focus();
                    let _ = window.app_handle().emit("sp500:request-exit", ());
                } else if !st.is_exiting() {
                    st.release_usb();
                }
            }
        })
        .invoke_handler(tauri::generate_handler![
            commands::get_snapshot,
            commands::refresh_windows_driver_status,
            commands::install_windows_driver,
            commands::set_debug_mode,
            commands::set_user_settings,
            commands::set_author_info,
            commands::pick_contact_sheet_image,
            commands::update_config,
            commands::connect_scanner,
            commands::disconnect_scanner,
            commands::exit_app,
            commands::start_roll,
            commands::confirm_film_loaded,
            commands::simulate_mock_film_insert,
            commands::shift_film,
            commands::confirm_first_frame,
            commands::cancel_first_frame,
            commands::finish_mfc_roll,
            commands::get_rtscan_buffer,
            commands::cancel_roll,
            commands::eject_film,
            commands::calibrate_scanner,
            commands::apply_scan_mask,
            commands::reidentify_carrier,
            commands::simulate_mock_carrier_event,
            commands::finish_roll,
            commands::retry_bg_export,
            commands::dismiss_bg_export,
            commands::reset_roll,
            commands::watch_scanner,
            commands::prepare_scanner,
            commands::set_frame_adjust,
            commands::set_frame_frontier,
            commands::apply_adjust_to_remaining,
            commands::apply_adjust_to_after,
            commands::apply_grade_to_remaining,
            commands::apply_look_to_after,
            commands::reset_adjust_from,
            commands::nudge_frame_position,
            commands::set_frame_shift_exact,
            commands::apply_shift_to_remaining,
            commands::confirm_frame,
            commands::confirm_all_remaining,
            commands::confirm_batch_frames,
            commands::pass_frame,
            commands::unpass_frame,
            commands::pass_all_remaining,
            commands::rotate_all_remaining,
            commands::save_format_presets,
            commands::select_format_preset,
            commands::render_frame_buffer,
            commands::get_logs,
            commands::pick_output_folder,
            commands::pick_payload_file,
            commands::clear_payload_file,
            commands::import_unit_profile,
            commands::import_frontier_tables,
            commands::clear_frontier_tables,
            commands::open_folder,
            commands::get_backend_options,
        ])
        .build(tauri::generate_context!())
        .expect("error while building sp500-desktop");

    app.run(|app_handle, event| match event {
        RunEvent::ExitRequested { code, api, .. } => {
            if code.is_none() {
                let st = app_handle.state::<AppState>();
                if !st.is_exiting() && (st.is_powered_session() || st.has_pending_bg_exports()) {
                    api.prevent_exit();
                    if let Some(win) = app_handle.get_webview_window("main") {
                        let _ = win.show();
                        let _ = win.set_focus();
                    }
                    let _ = app_handle.emit("sp500:request-exit", ());
                }
            }
        }
        RunEvent::Exit => {
            app_handle.state::<AppState>().release_usb();
        }
        _ => {}
    });
}
