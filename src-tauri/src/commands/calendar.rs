use igris_core::calendar::{
    create_event as core_create, delete_event as core_delete, export_all_ics, import_ics_str,
    list_local_occurrences as core_list, update_event as core_update, CalendarEvent,
    CalendarOccurrence, EventInput, WindowsCalendarSyncStatus,
};
use igris_core::error::AppError;
use tauri::{AppHandle, Manager, State};
use tauri_plugin_opener::OpenerExt;

use crate::state::AppState;
use crate::windows_calendar::sync_windows_calendar as win_sync;

#[tauri::command]
pub async fn list_calendar_events(
    state: State<'_, AppState>,
    range_start: i64,
    range_end: i64,
) -> Result<Vec<CalendarOccurrence>, AppError> {
    let db = state.require_db()?;
    tokio::task::spawn_blocking(move || core_list(&db, range_start, range_end))
        .await
        .map_err(|e| AppError::internal(e.to_string()))?
}

#[tauri::command]
pub async fn create_calendar_event(
    state: State<'_, AppState>,
    input: EventInput,
) -> Result<CalendarEvent, AppError> {
    let db = state.require_db()?;
    tokio::task::spawn_blocking(move || core_create(&db, input, "local", None))
        .await
        .map_err(|e| AppError::internal(e.to_string()))?
}

#[tauri::command]
pub async fn update_calendar_event(
    state: State<'_, AppState>,
    id: String,
    input: EventInput,
) -> Result<CalendarEvent, AppError> {
    let db = state.require_db()?;
    tokio::task::spawn_blocking(move || core_update(&db, &id, input))
        .await
        .map_err(|e| AppError::internal(e.to_string()))?
}

#[tauri::command]
pub async fn delete_calendar_event(
    state: State<'_, AppState>,
    id: String,
) -> Result<(), AppError> {
    let db = state.require_db()?;
    tokio::task::spawn_blocking(move || core_delete(&db, &id))
        .await
        .map_err(|e| AppError::internal(e.to_string()))?
}

#[tauri::command]
pub async fn export_calendar_ics(
    state: State<'_, AppState>,
    file_path: String,
) -> Result<(), AppError> {
    let db = state.require_db()?;
    let ics = tokio::task::spawn_blocking(move || export_all_ics(&db))
        .await
        .map_err(|e| AppError::internal(e.to_string()))??;
    tokio::fs::write(&file_path, ics).await?;
    Ok(())
}

#[tauri::command]
pub async fn import_calendar_ics(
    state: State<'_, AppState>,
    file_path: String,
) -> Result<usize, AppError> {
    let db = state.require_db()?;
    let content = tokio::fs::read_to_string(&file_path).await?;
    tokio::task::spawn_blocking(move || import_ics_str(&db, &content, "ics"))
        .await
        .map_err(|e| AppError::internal(e.to_string()))?
}

#[tauri::command]
pub async fn open_in_windows_calendar(
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<(), AppError> {
    let db = state.require_db()?;
    let ics = tokio::task::spawn_blocking(move || export_all_ics(&db))
        .await
        .map_err(|e| AppError::internal(e.to_string()))??;
    let dir = app
        .path()
        .app_cache_dir()
        .unwrap_or_else(|_| std::env::temp_dir());
    tokio::fs::create_dir_all(&dir).await?;
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let path = dir.join(format!("igris-calendar-{}-{nanos}.ics", std::process::id()));
    tokio::fs::write(&path, ics).await?;
    app.opener()
        .open_path(path.to_string_lossy().to_string(), None::<&str>)
        .map_err(|e| AppError::io(format!("Failed to open ICS with default app: {e}")))?;
    Ok(())
}

#[tauri::command]
pub async fn sync_windows_calendar(
    state: State<'_, AppState>,
) -> Result<WindowsCalendarSyncStatus, AppError> {
    let db = state.require_db()?;
    tokio::task::spawn_blocking(move || win_sync(&db))
        .await
        .map_err(|e| AppError::internal(e.to_string()))
}
