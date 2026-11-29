use igris_core::error::AppError;
use igris_core::settings::{get_setting_bool, get_setting_string, set_setting, AppInfo};
use tauri::State;

use crate::state::AppState;

#[tauri::command]
pub async fn get_app_info(state: State<'_, AppState>) -> Result<AppInfo, AppError> {
    let db = state.require_db()?;
    let (setup_complete, active_model) = tokio::task::spawn_blocking(move || {
        let mut setup_complete = get_setting_bool(&db, "setup_complete", false)?;
        let active_model = get_setting_string(&db, "active_model")?;
        if !setup_complete
            && active_model
                .as_deref()
                .is_some_and(|m| !m.trim().is_empty())
        {
            set_setting(&db, "setup_complete", &serde_json::json!(true))?;
            let _ = db.checkpoint();
            setup_complete = true;
        }
        Ok::<_, AppError>((setup_complete, active_model))
    })
    .await
    .map_err(|e| AppError::internal(format!("Task join error: {e}")))??;

    Ok(AppInfo {
        name: "Igris".to_string(),
        version: env!("CARGO_PKG_VERSION").to_string(),
        platform: std::env::consts::OS.to_string(),
        db_path: state.db_path.to_string_lossy().to_string(),
        log_dir: state.log_dir.to_string_lossy().to_string(),
        setup_complete,
        active_model,
    })
}

#[tauri::command]
pub async fn reset_local_database(state: State<'_, AppState>) -> Result<(), AppError> {
    state.reset_database()
}

#[tauri::command]
pub fn log_frontend(level: String, message: String) {
    match level.as_str() {
        "error" => tracing::error!(source = "frontend", "{message}"),
        "warn" => tracing::warn!(source = "frontend", "{message}"),
        "debug" => tracing::debug!(source = "frontend", "{message}"),
        _ => tracing::info!(source = "frontend", "{message}"),
    }
}
