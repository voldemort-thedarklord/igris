use igris_core::error::AppError;
use igris_core::settings;
use serde_json::Value;
use tauri::State;

use crate::state::AppState;

#[tauri::command]
pub async fn get_setting(state: State<'_, AppState>, key: String) -> Result<Option<Value>, AppError> {
    let db = state.require_db()?;
    tokio::task::spawn_blocking(move || settings::get_setting(&db, &key))
        .await
        .map_err(|e| AppError::internal(format!("Task join error: {e}")))?
}

#[tauri::command]
pub async fn set_setting(
    state: State<'_, AppState>,
    key: String,
    value: Value,
) -> Result<(), AppError> {
    let db = state.require_db()?;
    tokio::task::spawn_blocking(move || {
        settings::set_setting(&db, &key, &value)?;
        let _ = db.checkpoint();
        Ok::<_, AppError>(())
    })
    .await
    .map_err(|e| AppError::internal(format!("Task join error: {e}")))?
}
