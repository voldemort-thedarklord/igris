pub mod commands;
pub mod logging;
pub mod state;

use tauri::Manager;

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_notification::init())
        .plugin(tauri_plugin_autostart::init(
            tauri_plugin_autostart::MacosLauncher::LaunchAgent,
            Some(vec!["--minimized"]),
        ))
        .setup(|app| {
            let data_dir = app
                .path()
                .app_data_dir()
                .expect("failed to resolve app data dir");
            let log_dir = app
                .path()
                .app_log_dir()
                .unwrap_or_else(|_| data_dir.join("logs"));
            let db_path = data_dir.join("nova.db");

            let log_guard = logging::init_logging(&log_dir);
            tracing::info!(db = %db_path.display(), "Starting Nova");

            let state = state::AppState::init(db_path, log_dir, log_guard);
            app.manage(state);

            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            commands::system::get_app_info,
            commands::system::reset_local_database,
            commands::system::log_frontend,
            commands::settings::get_setting,
            commands::settings::set_setting,
            commands::setup::check_ollama_status,
            commands::setup::start_ollama,
            commands::setup::install_ollama,
            commands::setup::get_hardware_info,
            commands::setup::get_model_recommendation,
            commands::setup::get_model_catalog,
            commands::setup::check_disk_for_model,
            commands::setup::list_installed_models,
            commands::setup::pull_model,
            commands::setup::cancel_pull,
            commands::setup::delete_model,
            commands::setup::complete_setup,
        ])
        .run(tauri::generate_context!())
        .expect("error while running Nova");
}
