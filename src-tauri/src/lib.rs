//! Desktop shell: tray, windows, commands and the background service.

mod commands;
mod providers_rt;
mod service;
mod state;
mod tasks_rt;
mod tray;

use state::{AppState, Shared};
use std::sync::Arc;
use tauri::{Manager, RunEvent};
use umcore::paths::AppPaths;

/// Passed by the autostart entry so we can start hidden.
const AUTOSTART_FLAG: &str = "--autostart";

fn simulation_requested() -> bool {
    std::env::args().any(|a| a == "--simulate")
        || std::env::var("USAGE_MAXXER_SIMULATION")
            .is_ok_and(|v| v == "1" || v.eq_ignore_ascii_case("true"))
}

pub fn run() {
    let simulated = simulation_requested();
    let autostarted = std::env::args().any(|a| a == AUTOSTART_FLAG);
    let paths = AppPaths::default_location();
    let state: Shared = match AppState::new(paths, simulated, autostarted) {
        Ok(s) => Arc::new(s),
        Err(e) => {
            eprintln!("failed to open the local database: {e}");
            std::process::exit(1);
        }
    };

    let app = tauri::Builder::default()
        .plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| {
            // A second launch focuses the running instance.
            tray::show_main(app, None);
        }))
        .plugin(tauri_plugin_autostart::init(
            tauri_plugin_autostart::MacosLauncher::LaunchAgent,
            Some(vec![AUTOSTART_FLAG]),
        ))
        .plugin(tauri_plugin_notification::init())
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_updater::Builder::new().build())
        .manage(state.clone())
        .invoke_handler(tauri::generate_handler![
            commands::get_dashboard,
            commands::refresh_now,
            commands::get_providers,
            commands::redetect_providers,
            commands::claude_preview_install,
            commands::claude_apply_install,
            commands::claude_remove_install,
            commands::get_schedule,
            commands::save_schedule,
            commands::clear_schedule,
            commands::upsert_override,
            commands::delete_override,
            commands::set_vacation,
            commands::set_pause,
            commands::pause_until_tomorrow,
            commands::list_tasks,
            commands::task_templates,
            commands::save_task,
            commands::delete_task,
            commands::set_task_enabled,
            commands::run_task_now,
            commands::task_runs,
            commands::open_report,
            commands::open_data_folder,
            commands::get_recommendations,
            commands::apply_recommendation,
            commands::recommendation_history,
            commands::get_timeline,
            commands::get_insights,
            commands::get_settings,
            commands::save_settings,
            commands::get_launch_at_login,
            commands::set_launch_at_login,
            commands::export_data,
            commands::delete_all_data,
            commands::app_info,
            commands::open_main,
            commands::hide_popover,
            commands::quit_app,
            commands::set_ui_visible,
            commands::sim_info,
            commands::sim_set_scenario,
            commands::sim_advance,
            commands::import_history,
            commands::history_import_status,
            commands::set_schedule_mode,
            commands::check_update,
            commands::install_update,
        ])
        .setup(move |app| {
            #[cfg(target_os = "macos")]
            app.set_activation_policy(tauri::ActivationPolicy::Accessory);

            let handle = app.handle().clone();
            if state.simulated && state.sim.lock().map(|s| s.is_none()).unwrap_or(true) {
                let scenario = state
                    .db()
                    .get_pref("simulation_scenario")
                    .ok()
                    .flatten()
                    .unwrap_or(umcore::sim::Scenario::BothConnected);
                state.load_scenario(scenario)?;
            }
            tray::build(&handle, &state)?;
            // Webviews are created lazily: the popover on first tray click,
            // the main window when opened (and destroyed when closed).
            let settings = state.settings();
            let show = !state.launched_by_autostart
                && (!settings.start_minimized || !settings.onboarded || state.simulated);
            if show {
                tray::show_main(&handle, None);
            }
            if !settings.onboarded && !state.simulated {
                let _ = state.save_settings(state::AppSettings {
                    onboarded: true,
                    ..settings
                });
            }
            tray::update_visibility(&handle);
            service::spawn(handle, state.clone());
            Ok(())
        })
        .build(tauri::generate_context!())
        .expect("error while building the application");

    app.run(|handle, event| match event {
        RunEvent::ExitRequested { code, api, .. } => {
            // Closing windows keeps the tray app alive; only explicit quit exits.
            if code.is_none() {
                api.prevent_exit();
            }
        }
        RunEvent::Exit => {
            let state = handle.state::<Shared>().inner().clone();
            tauri::async_runtime::block_on(async move {
                state.codex.lock().await.shutdown().await;
            });
        }
        _ => {}
    });
}
