use std::sync::Arc;
use tokio::sync::{watch, Mutex};

use igris_core::error::AppError;
use igris_core::hardware::{detect_hardware, HardwareInfo};
use igris_core::models_catalog::{
    check_disk_for_tag, model_catalog, pick_tier, CatalogModel, DiskCheckResult,
    ModelRecommendation,
};
use igris_core::ollama::client::OllamaClient;
use igris_core::ollama::installer::{install_ollama_windows, start_ollama_server};
use igris_core::ollama::types::{
    InstallProgressEvent, InstalledModel, OllamaStatus, PullProgressEvent,
};
use igris_core::settings::{get_setting_string, set_setting};
use tauri::{AppHandle, Emitter, State};

use crate::state::AppState;

async fn make_ollama_client(state: &AppState) -> Result<OllamaClient, AppError> {
    let db = state.require_db()?;
    let url = tokio::task::spawn_blocking(move || get_setting_string(&db, "ollama_url"))
        .await
        .map_err(|e| AppError::internal(e.to_string()))??;
    Ok(OllamaClient::new(url))
}

#[tauri::command]
pub async fn check_ollama_status(state: State<'_, AppState>) -> Result<OllamaStatus, AppError> {
    let client = make_ollama_client(&state).await?;
    Ok(client.detect_status().await)
}

#[tauri::command]
pub async fn start_ollama(state: State<'_, AppState>) -> Result<OllamaStatus, AppError> {
    let client = make_ollama_client(&state).await?;
    start_ollama_server(&client, 30).await?;
    Ok(client.detect_status().await)
}

#[tauri::command]
pub async fn install_ollama(
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<OllamaStatus, AppError> {
    let client = make_ollama_client(&state).await?;
    install_ollama_windows(&client, |ev: InstallProgressEvent| {
        let _ = app.emit("setup://install-progress", ev);
    })
    .await?;
    Ok(client.detect_status().await)
}

#[tauri::command]
pub async fn get_hardware_info() -> Result<HardwareInfo, AppError> {
    tokio::task::spawn_blocking(detect_hardware)
        .await
        .map_err(|e| AppError::internal(e.to_string()))
}

#[tauri::command]
pub async fn get_model_recommendation() -> Result<ModelRecommendation, AppError> {
    let hw = tokio::task::spawn_blocking(detect_hardware)
        .await
        .map_err(|e| AppError::internal(e.to_string()))?;
    Ok(pick_tier(&hw))
}

#[tauri::command]
pub fn get_model_catalog() -> Vec<CatalogModel> {
    model_catalog()
}

#[tauri::command]
pub async fn check_disk_for_model(model: String) -> Result<DiskCheckResult, AppError> {
    let hw = tokio::task::spawn_blocking(detect_hardware)
        .await
        .map_err(|e| AppError::internal(e.to_string()))?;
    Ok(check_disk_for_tag(hw.free_disk_bytes, &model))
}

#[tauri::command]
pub async fn list_installed_models(
    state: State<'_, AppState>,
) -> Result<Vec<InstalledModel>, AppError> {
    let client = make_ollama_client(&state).await?;
    client.list_models().await
}

#[tauri::command]
pub async fn pull_model(
    app: AppHandle,
    state: State<'_, AppState>,
    model: String,
) -> Result<(), AppError> {
    let client = make_ollama_client(&state).await?;
    let (tx, rx) = watch::channel(false);
    {
        let mut slot = state.pull_cancel.lock().await;
        *slot = Some(tx);
    }

    let app_clone = app.clone();
    let res = client
        .pull_model(
            &model,
            move |ev: PullProgressEvent| {
                let _ = app_clone.emit("ollama://pull-progress", ev);
            },
            rx,
        )
        .await;

    let mut slot = state.pull_cancel.lock().await;
    *slot = None;
    res
}

#[tauri::command]
pub async fn cancel_pull(state: State<'_, AppState>) -> Result<(), AppError> {
    let slot: Arc<Mutex<Option<watch::Sender<bool>>>> = state.pull_cancel.clone();
    if let Some(tx) = slot.lock().await.as_ref() {
        let _ = tx.send(true);
    }
    Ok(())
}

#[tauri::command]
pub async fn delete_model(state: State<'_, AppState>, model: String) -> Result<(), AppError> {
    let client = make_ollama_client(&state).await?;
    client.delete_model(&model).await?;

    let db = state.require_db()?;
    tokio::task::spawn_blocking(move || {
        if let Ok(Some(active)) = get_setting_string(&db, "active_model") {
            if active == model {
                let _ = set_setting(&db, "active_model", &serde_json::Value::Null);
            }
        }
    })
    .await
    .map_err(|e| AppError::internal(e.to_string()))?;

    Ok(())
}

#[tauri::command]
pub async fn complete_setup(state: State<'_, AppState>, active_model: String) -> Result<(), AppError> {
    let db = state.require_db()?;
    tokio::task::spawn_blocking(move || {
        set_setting(&db, "active_model", &serde_json::json!(active_model))?;
        set_setting(&db, "setup_complete", &serde_json::json!(true))?;
        Ok::<_, AppError>(())
    })
    .await
    .map_err(|e| AppError::internal(e.to_string()))?
}
