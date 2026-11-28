use igris_core::error::AppError;
use igris_core::memory::{
    clear_memories as core_clear, delete_memory as core_delete, list_memories as core_list,
    MemoryItem,
};
use tauri::State;

use crate::state::AppState;

#[tauri::command]
pub async fn list_memories(state: State<'_, AppState>) -> Result<Vec<MemoryItem>, AppError> {
    let db = state.require_db()?;
    tokio::task::spawn_blocking(move || core_list(&db))
        .await
        .map_err(|e| AppError::internal(e.to_string()))?
}

#[tauri::command]
pub async fn delete_memory(state: State<'_, AppState>, id: String) -> Result<(), AppError> {
    let db = state.require_db()?;
    tokio::task::spawn_blocking(move || core_delete(&db, &id))
        .await
        .map_err(|e| AppError::internal(e.to_string()))?
}

#[tauri::command]
pub async fn clear_memories(state: State<'_, AppState>) -> Result<(), AppError> {
    let db = state.require_db()?;
    tokio::task::spawn_blocking(move || core_clear(&db))
        .await
        .map_err(|e| AppError::internal(e.to_string()))?
}
