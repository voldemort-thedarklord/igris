pub mod commands;
pub mod logging;
pub mod state;
pub mod tray;
pub mod windows_calendar;

use std::sync::Arc;

use igris_core::chat_store::{create_conversation, list_conversations};
use igris_core::voice::engine::VoiceController;
use igris_core::voice::stt::whisper_model_catalog;
use igris_core::voice::VoiceEvent;
use serde::Serialize;
use tauri::{Emitter, Manager, RunEvent, WindowEvent};
use tauri_plugin_notification::NotificationExt;

#[derive(Debug, Clone, Serialize)]
struct VoiceCommandDispatch {
    conversation_id: String,
    transcript: String,
}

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
            let models_dir = data_dir.join("models").join("whisper");
            let tts_dir = data_dir.join("models").join("tts");
            let default_workspace_dir = app
                .path()
                .document_dir()
                .unwrap_or_else(|_| data_dir.clone())
                .join("Igris Projects");
            let db_path = data_dir.join("igris.db");

            let log_guard = logging::init_logging(&log_dir);
            tracing::info!(db = %db_path.display(), "Starting Igris");

            let app_for_voice = app.handle().clone();
            let sink = Arc::new(move |ev: VoiceEvent| {
                let _ = app_for_voice.emit("voice://event", &ev);
                if ev.kind == "barge_in_stop" {
                    // Synchronously halt TTS on the caller thread for minimal latency
                    app_for_voice.state::<state::AppState>().tts.stop();
                    tracing::info!(
                        phrase = ?ev.wake_phrase,
                        transcript = ?ev.transcript,
                        "Barge-in wake word detected: stopped TTS"
                    );
                    let app_bg = app_for_voice.clone();
                    tauri::async_runtime::spawn(async move {
                        let show_win = match app_bg.state::<state::AppState>().require_db() {
                            Ok(db) => tokio::task::spawn_blocking(move || {
                                state::load_voice_config_sync(&db).show_window_on_wake
                            })
                            .await
                            .unwrap_or(true),
                            Err(_) => true,
                        };
                        if show_win {
                            tray::show_main_window(&app_bg);
                        }
                    });
                } else if ev.kind == "wake_word_detected" {
                    app_for_voice.state::<state::AppState>().tts.stop();
                    let app_bg = app_for_voice.clone();
                    let phrase = ev.wake_phrase.clone();
                    let transcript = ev.transcript.clone();
                    tauri::async_runtime::spawn(async move {
                        let show_win = match app_bg.state::<state::AppState>().require_db() {
                            Ok(db) => tokio::task::spawn_blocking(move || {
                                state::load_voice_config_sync(&db).show_window_on_wake
                            })
                            .await
                            .unwrap_or(true),
                            Err(_) => true,
                        };
                        tracing::info!(
                            phrase = ?phrase,
                            transcript = ?transcript,
                            show_window_on_wake = show_win,
                            "Wake word detected"
                        );
                        if show_win {
                            tray::show_main_window(&app_bg);
                        }
                    });
                } else if ev.kind == "command_transcribed" {
                    if let Some(transcript) = ev.transcript.clone() {
                        let app_bg = app_for_voice.clone();
                        tauri::async_runtime::spawn(async move {
                            let st = app_bg.state::<state::AppState>();
                            let Ok(db) = st.require_db() else {
                                return;
                            };
                            let db_c = db.clone();
                            let vcfg = tokio::task::spawn_blocking(move || {
                                state::load_voice_config_sync(&db_c)
                            })
                            .await
                            .unwrap_or_default();

                            if vcfg.show_window_on_wake {
                                tray::show_main_window(&app_bg);
                            }

                            let mut conv_id = st.active_voice_conversation_id.lock().await.clone();
                            if conv_id.is_none() {
                                let db_conv = db.clone();
                                if let Ok(Ok(cid)) = tokio::task::spawn_blocking(move || {
                                    let existing = list_conversations(&db_conv)?;
                                    if let Some(first) = existing.into_iter().next() {
                                        Ok::<_, igris_core::error::AppError>(first.id)
                                    } else {
                                        let created =
                                            create_conversation(&db_conv, Some("Voice Assistant"))?;
                                        Ok(created.id)
                                    }
                                })
                                .await
                                {
                                    *st.active_voice_conversation_id.lock().await = Some(cid.clone());
                                    conv_id = Some(cid);
                                }
                            }

                            if let Some(cid) = conv_id {
                                let _ = app_bg.emit(
                                    "voice://command",
                                    VoiceCommandDispatch {
                                        conversation_id: cid.clone(),
                                        transcript: transcript.clone(),
                                    },
                                );
                                if let Err(err) = commands::chat::launch_agent_turn(
                                    app_bg.clone(),
                                    cid,
                                    transcript,
                                    true,
                                    None,
                                )
                                .await
                                {
                                    tracing::warn!(error = %err.message, "Voice turn failed to start");
                                }
                            }
                        });
                    }
                }
            });

            let voice_ctrl = Arc::new(VoiceController::start_with_models_dir(
                models_dir.clone(),
                sink,
            ));

            let state = state::AppState::init(
                db_path,
                log_dir,
                models_dir.clone(),
                tts_dir.clone(),
                default_workspace_dir,
                voice_ctrl.clone(),
                log_guard,
            );

            // Auto-start background wake-word loop and configure selected voice
            let startup_tts_cfg = if let Ok(db) = state.require_db() {
                let vcfg = state::load_voice_config_sync(&db);
                state.tts.set_voice(&vcfg.tts_voice);
                if vcfg.wake_enabled {
                    let installed = whisper_model_catalog(&models_dir)
                        .into_iter()
                        .any(|m| m.id == vcfg.whisper_model && m.installed);
                    if installed {
                        voice_ctrl.start_wake_loop(vcfg.clone());
                    }
                }
                Some(vcfg)
            } else {
                None
            };

            app.manage(state);

            // Auto-install neural male Piper voice in background if TTS is enabled and missing
            if let Some(vcfg) = startup_tts_cfg {
                if vcfg.tts_enabled
                    && !igris_core::voice::tts::tts_voice_catalog(&tts_dir)
                        .iter()
                        .any(|v| v.installed)
                {
                    let app_tts = app.handle().clone();
                    let target_voice = if igris_core::voice::tts::tts_voice_catalog(&tts_dir)
                        .iter()
                        .any(|v| v.id == vcfg.tts_voice)
                    {
                        vcfg.tts_voice
                    } else {
                        igris_core::voice::DEFAULT_TTS_VOICE.to_string()
                    };
                    tauri::async_runtime::spawn(async move {
                        tracing::info!(voice = %target_voice, "Auto-installing Piper neural male voice in background");
                        let res = commands::voice::start_or_join_tts_download(
                            app_tts,
                            target_voice.clone(),
                        )
                        .await;
                        match res {
                            Ok(_) => tracing::info!(voice = %target_voice, "Piper neural male voice ready"),
                            Err(err) => tracing::warn!(voice = %target_voice, error = %err.message, "Background Piper neural voice install skipped"),
                        }
                    });
                }
            }

            if let Err(err) = tray::setup_tray(app.handle()) {
                tracing::warn!(error = %err, "Failed to initialize system tray icon");
            }

            if std::env::args().any(|a| a == "--minimized") {
                tray::hide_main_window(app.handle());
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
                        igris_core::calendar::reminders::poll_and_record_due_reminders(&db, now_ts)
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
                                .title("Igris Reminder")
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
            commands::mail::list_mail_contacts,
            commands::mail::save_mail_contact,
            commands::mail::delete_mail_contact,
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
            commands::projects::list_project_templates,
            commands::projects::delete_project_file,
            commands::projects::build_project_with_ai,
            commands::projects::start_project_terminal,
            commands::projects::write_project_terminal,
            commands::projects::resize_project_terminal,
            commands::projects::close_project_terminal,
            commands::projects::project_ai_chat,
            commands::projects::cancel_project_ai,
            commands::voice::get_voice_config,
            commands::voice::set_voice_config,
            commands::voice::get_voice_state,
            commands::voice::list_audio_inputs,
            commands::voice::list_whisper_models,
            commands::voice::download_whisper_model,
            commands::voice::cancel_whisper_download,
            commands::voice::get_active_voice_downloads,
            commands::voice::start_voice_listening,
            commands::voice::stop_voice_listening,
            commands::voice::speak_text,
            commands::voice::stop_speaking,
            commands::voice::toggle_wake_word,
            commands::voice::get_recommended_whisper_model,
            commands::voice::list_tts_voices,
            commands::voice::download_tts_voice,
            commands::voice::cancel_tts_download,
            commands::integrations::get_integration_settings,
            commands::integrations::set_integration_settings,
            commands::integrations::list_connected_apps,
            commands::integrations::save_custom_app,
            commands::integrations::delete_custom_app,
            commands::integrations::launch_connected_app,
            commands::integrations::open_browser_url,
            commands::integrations::get_spotify_status,
            commands::integrations::control_spotify,
        ])
        .build(tauri::generate_context!())
        .expect("error while building Igris");

    app.run(|app_handle, event| match event {
        RunEvent::WindowEvent {
            label,
            event: WindowEvent::CloseRequested { api, .. },
            ..
        } if label == "main" => {
            api.prevent_close();
            tray::hide_main_window(app_handle);
        }
        RunEvent::Exit => {
            let state = app_handle.state::<state::AppState>();
            state.voice_ctrl.stop();
            state.tts.stop();
            tauri::async_runtime::block_on(state.proc_mgr.stop_all());
            state.terminal_mgr.close_all();
            state.preview_mgr.stop_all();
            if let Ok(db) = state.require_db() {
                let _ = db.checkpoint();
            }
        }
        _ => {}
    });
}
