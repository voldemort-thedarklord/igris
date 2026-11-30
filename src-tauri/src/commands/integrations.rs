use igris_core::error::AppError;
use igris_core::integrations::apps::{
    delete_custom_app as core_delete_app, launch_registered_app, list_all_apps,
    save_custom_app as core_save_app,
};
use igris_core::integrations::browser::open_url_in_browser;
use igris_core::integrations::spotify::{
    control_spotify as core_control_spotify, disconnect_spotify as core_disconnect_spotify,
    get_spotify_status as core_get_spotify_status, start_spotify_oauth_pkce,
};
use igris_core::integrations::{
    load_integration_settings, save_integration_settings, CustomAppInput, DetectedApp,
    IntegrationSettings, SpotifyStatus,
};
use serde_json::Value;
use tauri::State;

use crate::state::AppState;

#[tauri::command]
pub async fn get_integration_settings(
    state: State<'_, AppState>,
) -> Result<IntegrationSettings, AppError> {
    let db = state.require_db()?;
    tokio::task::spawn_blocking(move || load_integration_settings(&db))
        .await
        .map_err(|e| AppError::internal(e.to_string()))
}

#[tauri::command]
pub async fn set_integration_settings(
    state: State<'_, AppState>,
    config: IntegrationSettings,
) -> Result<IntegrationSettings, AppError> {
    let db = state.require_db()?;
    let cfg_c = config.clone();
    tokio::task::spawn_blocking(move || save_integration_settings(&db, &cfg_c))
        .await
        .map_err(|e| AppError::internal(e.to_string()))??;
    Ok(config)
}

#[tauri::command]
pub async fn list_connected_apps(state: State<'_, AppState>) -> Result<Vec<DetectedApp>, AppError> {
    let db = state.require_db()?;
    tokio::task::spawn_blocking(move || list_all_apps(&db))
        .await
        .map_err(|e| AppError::internal(e.to_string()))
}

#[tauri::command]
pub async fn save_custom_app(
    state: State<'_, AppState>,
    input: CustomAppInput,
) -> Result<DetectedApp, AppError> {
    let db = state.require_db()?;
    tokio::task::spawn_blocking(move || core_save_app(&db, input))
        .await
        .map_err(|e| AppError::internal(e.to_string()))?
}

#[tauri::command]
pub async fn delete_custom_app(state: State<'_, AppState>, id: String) -> Result<(), AppError> {
    let db = state.require_db()?;
    tokio::task::spawn_blocking(move || core_delete_app(&db, &id))
        .await
        .map_err(|e| AppError::internal(e.to_string()))?
}

#[tauri::command]
pub async fn launch_connected_app(
    state: State<'_, AppState>,
    app_query: String,
    target_path: Option<String>,
) -> Result<DetectedApp, AppError> {
    let db = state.require_db()?;
    tokio::task::spawn_blocking(move || {
        launch_registered_app(&db, &app_query, &[], target_path.as_deref())
    })
    .await
    .map_err(|e| AppError::internal(e.to_string()))?
}

#[tauri::command]
pub async fn open_browser_url(
    state: State<'_, AppState>,
    url: String,
    browser: Option<String>,
) -> Result<String, AppError> {
    let db = state.require_db()?;
    tokio::task::spawn_blocking(move || {
        let pref = browser.unwrap_or_else(|| load_integration_settings(&db).preferred_browser);
        open_url_in_browser(&url, &pref, false, false)
    })
    .await
    .map_err(|e| AppError::internal(e.to_string()))?
}

#[tauri::command]
pub async fn get_spotify_status(state: State<'_, AppState>) -> Result<SpotifyStatus, AppError> {
    let db = state.require_db()?;
    let (status, _) = core_get_spotify_status(&db, state.secrets.as_ref(), false).await?;
    Ok(status)
}

#[tauri::command]
pub async fn connect_spotify(
    state: State<'_, AppState>,
    client_id: String,
) -> Result<SpotifyStatus, AppError> {
    let db = state.require_db()?;
    let db_c = db.clone();
    let cid = client_id.trim().to_string();
    tokio::task::spawn_blocking(move || {
        let mut cfg = load_integration_settings(&db_c);
        cfg.spotify_client_id = cid;
        save_integration_settings(&db_c, &cfg)
    })
    .await
    .map_err(|e| AppError::internal(e.to_string()))??;

    start_spotify_oauth_pkce(&db, state.secrets.as_ref(), &client_id).await
}

#[tauri::command]
pub async fn disconnect_spotify(state: State<'_, AppState>) -> Result<(), AppError> {
    core_disconnect_spotify(state.secrets.as_ref())
}

#[tauri::command]
pub async fn control_spotify(
    state: State<'_, AppState>,
    action: String,
    query: Option<String>,
    volume: Option<u8>,
) -> Result<Value, AppError> {
    let db = state.require_db()?;
    core_control_spotify(
        &db,
        state.secrets.as_ref(),
        &action,
        query.as_deref(),
        volume,
    )
    .await
}
