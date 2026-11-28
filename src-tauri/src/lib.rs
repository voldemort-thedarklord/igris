pub mod commands;
pub mod logging;
pub mod state;
pub mod tray;
pub mod windows_calendar;

use tauri::{Emitter, Manager, RunEvent, WindowEvent};
use tauri_plugin_notification::NotificationExt;

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let mut builder = tauri::Builder::default();

    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    {
        builder = builder.plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| {
            tray::show_main_window(app);
        }));
    }

    let app = builder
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
            let default_workspace_dir = app
                .path()
                .document_dir()
                .unwrap_or_else(|_| data_dir.clone())
                .join("Nova Projects");
            let db_path = data_dir.join("nova.db");

            let log_guard = logging::init_logging(&log_dir);
            tracing::info!(db = %db_path.display(), "Starting Nova");

            let state = state::AppState::init(db_path, log_dir, default_workspace_dir, log_guard);
            app.manage(state);

            if let Err(err) = tray::setup_tray(app.handle()) {
                tracing::warn!(error = %err, "Failed to initialize system tray icon");
            }

            if std::env::args().any(|a| a == "--minimized") {
                if let Some(win) = app.get_webview_window("main") {
                    let _ = win.hide();
                }
            }

            // Background calendar reminder worker (every 30s)
            let app_handle = app.handle().clone();
            tauri::async_runtime::spawn(async move {
                let mut ticker = tokio::time::interval(std::time::Duration::from_secs(30));
                loop {
                    ticker.tick().await;
                    let Ok(db) = app_handle.state::<state::AppState>().require_db() else {
                        continue;
                    };
                    let now_ts = std::time::SystemTime::now()
                        .duration_since(std::time::UNIX_EPOCH)
                        .map(|d| d.as_secs() as i64)
                        .unwrap_or(0);
                    if let Ok(Ok(due)) = tokio::task::spawn_blocking(move || {
                        nova_core::calendar::reminders::poll_and_record_due_reminders(&db, now_ts)
                    })
                    .await
                    {
                        for r in due {
                            let body = if r.minutes_before == 0 {
                                format!("{} is starting now", r.title)
                            } else {
                                format!("{} starts in {} min", r.title, r.minutes_before)
                            };
                            let _ = app_handle
                                .notification()
                                .builder()
                                .title("Nova Reminder")
                                .body(&body)
                                .show();
                            let _ = app_handle.emit("calendar://reminder", r);
                        }
                    }
                }
            });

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
            commands::chat::list_conversations,
            commands::chat::create_conversation,
            commands::chat::delete_conversation,
            commands::chat::get_messages,
            commands::chat::send_chat_message,
            commands::chat::cancel_chat,
            commands::chat::resolve_approval,
            commands::memory::list_memories,
            commands::memory::delete_memory,
            commands::memory::clear_memories,
            commands::calendar::list_calendar_events,
            commands::calendar::create_calendar_event,
            commands::calendar::update_calendar_event,
            commands::calendar::delete_calendar_event,
            commands::calendar::export_calendar_ics,
            commands::calendar::import_calendar_ics,
            commands::calendar::open_in_windows_calendar,
            commands::calendar::sync_windows_calendar,
            commands::mail::test_mail_account,
            commands::mail::save_mail_account,
            commands::mail::list_mail_accounts,
            commands::mail::delete_mail_account,
            commands::mail::sync_mail_inbox,
            commands::mail::list_mail_messages,
            commands::mail::read_mail_message,
            commands::mail::send_mail_message,
            commands::mail::list_mail_drafts,
            commands::mail::save_mail_draft,
            commands::mail::delete_mail_draft,
            commands::projects::get_workspace_dir,
            commands::projects::set_workspace_dir,
            commands::projects::list_projects,
            commands::projects::create_project,
            commands::projects::delete_project,
            commands::projects::list_project_files,
            commands::projects::read_project_file,
            commands::projects::write_project_file,
            commands::projects::run_project_command,
            commands::projects::stop_project_command,
            commands::projects::start_preview,
        ])
        .build(tauri::generate_context!())
        .expect("error while building Nova");

    app.run(|app_handle, event| match event {
        RunEvent::WindowEvent {
            label,
            event: WindowEvent::CloseRequested { api, .. },
            ..
        } if label == "main" => {
            api.prevent_close();
            if let Some(win) = app_handle.get_webview_window("main") {
                let _ = win.hide();
            }
        }
        RunEvent::Exit => {
            let state = app_handle.state::<state::AppState>();
            tauri::async_runtime::block_on(state.proc_mgr.stop_all());
            state.preview_mgr.stop_all();
        }
        _ => {}
    });
}
