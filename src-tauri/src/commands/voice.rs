use std::sync::Arc;

use igris_core::error::{AppError, ErrorKind};
use igris_core::hardware::detect_hardware;
use igris_core::settings::set_setting;
use igris_core::voice::audio::{list_input_devices, AudioDeviceInfo};
use igris_core::voice::stt::{
    download_whisper_model as core_download, pick_best_whisper_model, whisper_model_catalog,
};
use igris_core::voice::tts::{download_tts_voice as core_download_tts, tts_voice_catalog};
use igris_core::voice::{
    ActiveVoiceDownloads, TtsVoiceInfo, VoiceConfig, VoiceModelProgressEvent, VoiceState,
    WhisperModelInfo,
};
use tauri::{AppHandle, Emitter, State};
use tokio::sync::{watch, Mutex};

use crate::state::{load_voice_config_sync, ActiveDownloadEntry, AppState};

#[tauri::command]
pub async fn get_voice_config(state: State<'_, AppState>) -> Result<VoiceConfig, AppError> {
    let db = state.require_db()?;
    tokio::task::spawn_blocking(move || load_voice_config_sync(&db))
        .await
        .map_err(|e| AppError::internal(e.to_string()))
}

#[tauri::command]
pub async fn set_voice_config(
    state: State<'_, AppState>,
    config: VoiceConfig,
) -> Result<VoiceConfig, AppError> {
    let db = state.require_db()?;
    let cfg_clone = config.clone();
    tokio::task::spawn_blocking(move || {
        set_setting(&db, "voice_config", &serde_json::to_value(&cfg_clone)?)?;
        let _ = db.checkpoint();
        Ok::<_, AppError>(())
    })
    .await
    .map_err(|e| AppError::internal(e.to_string()))??;

    state.tts.set_voice(&config.tts_voice);
    if config.wake_enabled {
        state.voice_ctrl.start_wake_loop(config.clone());
    } else {
        state.voice_ctrl.update_config(config.clone());
    }
    Ok(config)
}

#[tauri::command]
pub fn get_voice_state(state: State<'_, AppState>) -> VoiceState {
    state.voice_ctrl.current_state()
}

#[tauri::command]
pub async fn list_audio_inputs() -> Result<Vec<AudioDeviceInfo>, AppError> {
    tokio::task::spawn_blocking(list_input_devices)
        .await
        .map_err(|e| AppError::internal(e.to_string()))?
}

#[tauri::command]
pub fn list_whisper_models(state: State<'_, AppState>) -> Vec<WhisperModelInfo> {
    whisper_model_catalog(&state.models_dir)
}

#[derive(Clone)]
struct ProgressReporter {
    app: AppHandle,
    event_name: &'static str,
    progress: Arc<std::sync::Mutex<VoiceModelProgressEvent>>,
}

impl ProgressReporter {
    fn emit(&self, ev: VoiceModelProgressEvent) {
        if let Ok(mut guard) = self.progress.lock() {
            *guard = ev.clone();
        }
        let _ = self.app.emit(self.event_name, ev);
    }

    fn emit_terminal(&self, status: &str) {
        let mut ev = self
            .progress
            .lock()
            .map(|g| g.clone())
            .unwrap_or(VoiceModelProgressEvent {
                model_id: String::new(),
                downloaded_bytes: 0,
                total_bytes: None,
                status: status.to_string(),
            });
        ev.status = status.to_string();
        let _ = self.app.emit(self.event_name, ev);
    }
}

async fn run_or_join_download<F, Fut>(
    app: AppHandle,
    slot: Arc<Mutex<Option<ActiveDownloadEntry>>>,
    requested_id: String,
    event_name: &'static str,
    initial_status: String,
    task_fn: F,
) -> Result<(), AppError>
where
    F: FnOnce(watch::Receiver<bool>, ProgressReporter) -> Fut + Send + 'static,
    Fut: std::future::Future<Output = Result<(), AppError>> + Send + 'static,
{
    let mut done_rx = {
        let mut guard = slot.lock().await;
        if let Some(existing) = guard.as_ref() {
            if existing.model_id == requested_id {
                let rx = existing.done_rx.clone();
                let latest = existing.progress.lock().ok().map(|p| p.clone());
                drop(guard);
                if let Some(ev) = latest {
                    let _ = app.emit(event_name, ev);
                }
                rx
            } else {
                return Err(AppError::validation(format!(
                    "Already downloading '{}'. Wait for it to finish or cancel it first.",
                    existing.model_id
                )));
            }
        } else {
            let (cancel_tx, cancel_rx) = watch::channel(false);
            let (done_tx, done_rx) = watch::channel(None);
            let progress = Arc::new(std::sync::Mutex::new(VoiceModelProgressEvent {
                model_id: requested_id.clone(),
                downloaded_bytes: 0,
                total_bytes: None,
                status: initial_status,
            }));

            *guard = Some(ActiveDownloadEntry {
                model_id: requested_id,
                cancel_tx,
                progress: progress.clone(),
                done_rx: done_rx.clone(),
            });
            drop(guard);

            let slot_c = slot.clone();
            let reporter = ProgressReporter {
                app,
                event_name,
                progress,
            };
            tauri::async_runtime::spawn(async move {
                let res = task_fn(cancel_rx, reporter.clone()).await;
                if let Err(ref err) = res {
                    let terminal = if err.kind == ErrorKind::Cancelled {
                        "cancelled"
                    } else {
                        "error"
                    };
                    reporter.emit_terminal(terminal);
                }
                *slot_c.lock().await = None;
                let _ = done_tx.send(Some(res));
            });

            done_rx
        }
    };

    let _ = done_rx.wait_for(|v| v.is_some()).await;
    let res = done_rx.borrow().clone().unwrap_or_else(|| {
        Err(AppError::internal(
            "Model download task terminated unexpectedly.",
        ))
    });
    res
}

#[tauri::command]
pub async fn download_whisper_model(
    app: AppHandle,
    state: State<'_, AppState>,
    model_id: String,
) -> Result<(), AppError> {
    let models_dir = state.models_dir.clone();
    let slot = state.active_whisper_download.clone();
    let model_id_task = model_id.clone();

    run_or_join_download(
        app,
        slot,
        model_id,
        "voice://model-progress",
        format!("Downloading {model_id_task}..."),
        move |rx, reporter| async move {
            core_download(
                &models_dir,
                &model_id_task,
                move |ev| reporter.emit(ev),
                rx,
            )
            .await
            .map(|_| ())
        },
    )
    .await
}

#[tauri::command]
pub async fn cancel_whisper_download(state: State<'_, AppState>) -> Result<(), AppError> {
    if let Some(entry) = state.active_whisper_download.lock().await.as_ref() {
        let _ = entry.cancel_tx.send(true);
    }
    Ok(())
}

#[tauri::command]
pub async fn get_active_voice_downloads(
    state: State<'_, AppState>,
) -> Result<ActiveVoiceDownloads, AppError> {
    let whisper = state
        .active_whisper_download
        .lock()
        .await
        .as_ref()
        .and_then(|e| e.progress.lock().ok().map(|p| p.clone()));
    let tts = state
        .active_tts_download
        .lock()
        .await
        .as_ref()
        .and_then(|e| e.progress.lock().ok().map(|p| p.clone()));
    Ok(ActiveVoiceDownloads { whisper, tts })
}

#[tauri::command]
pub async fn start_voice_listening(state: State<'_, AppState>) -> Result<(), AppError> {
    let db = state.require_db()?;
    let cfg = tokio::task::spawn_blocking(move || load_voice_config_sync(&db))
        .await
        .map_err(|e| AppError::internal(e.to_string()))?;
    state.tts.stop();
    state.voice_ctrl.set_muted_for_speech(false);
    state.voice_ctrl.start_manual_listen(cfg);
    Ok(())
}

#[tauri::command]
pub fn stop_voice_listening(state: State<'_, AppState>) {
    state.voice_ctrl.stop_manual_listen();
}

#[tauri::command]
pub async fn speak_text(state: State<'_, AppState>, text: String) -> Result<(), AppError> {
    state.voice_ctrl.set_speaking(true);
    let tts = state.tts.clone();
    let res = tokio::task::spawn_blocking(move || tts.speak_blocking(&text))
        .await
        .map_err(|e| AppError::internal(e.to_string()))?;
    if !state.tts.was_interrupted() && !state.tts.is_speaking() {
        tokio::time::sleep(std::time::Duration::from_millis(250)).await;
        if !state.tts.was_interrupted() && !state.tts.is_speaking() {
            state.voice_ctrl.set_speaking(false);
        }
    }
    res
}

#[tauri::command]
pub fn stop_speaking(state: State<'_, AppState>) {
    state.tts.stop();
    state.voice_ctrl.set_speaking(false);
}

#[tauri::command]
pub async fn toggle_wake_word(
    state: State<'_, AppState>,
    enabled: bool,
) -> Result<VoiceConfig, AppError> {
    let db = state.require_db()?;
    let updated = tokio::task::spawn_blocking(move || {
        let mut cfg = load_voice_config_sync(&db);
        cfg.wake_enabled = enabled;
        set_setting(&db, "voice_config", &serde_json::to_value(&cfg)?)?;
        Ok::<_, AppError>(cfg)
    })
    .await
    .map_err(|e| AppError::internal(e.to_string()))??;

    if updated.wake_enabled {
        state.voice_ctrl.start_wake_loop(updated.clone());
    } else {
        state.voice_ctrl.stop();
    }
    Ok(updated)
}

#[tauri::command]
pub async fn get_recommended_whisper_model() -> Result<String, AppError> {
    tokio::task::spawn_blocking(|| {
        let hw = detect_hardware();
        pick_best_whisper_model(&hw).to_string()
    })
    .await
    .map_err(|e| AppError::internal(e.to_string()))
}

#[tauri::command]
pub fn list_tts_voices(state: State<'_, AppState>) -> Vec<TtsVoiceInfo> {
    tts_voice_catalog(&state.tts_dir)
}

pub async fn start_or_join_tts_download(app: AppHandle, voice_id: String) -> Result<(), AppError> {
    let (tts_dir, slot) = {
        use tauri::Manager;
        let state = app.state::<AppState>();
        (state.tts_dir.clone(), state.active_tts_download.clone())
    };
    let voice_id_task = voice_id.clone();

    run_or_join_download(
        app,
        slot,
        voice_id,
        "voice://tts-progress",
        format!("Downloading {voice_id_task}..."),
        move |rx, reporter| async move {
            core_download_tts(
                &tts_dir,
                &voice_id_task,
                move |ev| reporter.emit(ev),
                rx,
            )
            .await
            .map(|_| ())
        },
    )
    .await
}

#[tauri::command]
pub async fn download_tts_voice(app: AppHandle, voice_id: String) -> Result<(), AppError> {
    start_or_join_tts_download(app, voice_id).await
}

#[tauri::command]
pub async fn cancel_tts_download(state: State<'_, AppState>) -> Result<(), AppError> {
    if let Some(entry) = state.active_tts_download.lock().await.as_ref() {
        let _ = entry.cancel_tx.send(true);
    }
    Ok(())
}
