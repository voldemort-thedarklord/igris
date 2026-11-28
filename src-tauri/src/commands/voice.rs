use igris_core::error::AppError;
use igris_core::settings::set_setting;
use igris_core::voice::audio::{list_input_devices, AudioDeviceInfo};
use igris_core::voice::stt::{download_whisper_model as core_download, whisper_model_catalog};
use igris_core::voice::{VoiceConfig, VoiceModelProgressEvent, VoiceState, WhisperModelInfo};
use tauri::{AppHandle, Emitter, State};
use tokio::sync::watch;

use crate::state::{load_voice_config_sync, AppState};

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
        set_setting(&db, "voice_config", &serde_json::to_value(&cfg_clone)?)
    })
    .await
    .map_err(|e| AppError::internal(e.to_string()))??;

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

#[tauri::command]
pub async fn download_whisper_model(
    app: AppHandle,
    state: State<'_, AppState>,
    model_id: String,
) -> Result<(), AppError> {
    let (tx, rx) = watch::channel(false);
    {
        let mut slot = state.voice_download_cancel.lock().await;
        *slot = Some(tx);
    }

    let models_dir = state.models_dir.clone();
    let app_c = app.clone();
    let res = core_download(
        &models_dir,
        &model_id,
        move |ev: VoiceModelProgressEvent| {
            let _ = app_c.emit("voice://model-progress", ev);
        },
        rx,
    )
    .await;

    *state.voice_download_cancel.lock().await = None;
    res.map(|_| ())
}

#[tauri::command]
pub async fn cancel_whisper_download(state: State<'_, AppState>) -> Result<(), AppError> {
    if let Some(tx) = state.voice_download_cancel.lock().await.as_ref() {
        let _ = tx.send(true);
    }
    Ok(())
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
    state.voice_ctrl.set_muted_for_speech(true);
    let tts = state.tts.clone();
    let res = tokio::task::spawn_blocking(move || tts.speak_blocking(&text))
        .await
        .map_err(|e| AppError::internal(e.to_string()))?;
    tokio::time::sleep(std::time::Duration::from_millis(450)).await;
    state.voice_ctrl.set_muted_for_speech(false);
    res
}

#[tauri::command]
pub fn stop_speaking(state: State<'_, AppState>) {
    state.tts.stop();
    state.voice_ctrl.set_muted_for_speech(false);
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
