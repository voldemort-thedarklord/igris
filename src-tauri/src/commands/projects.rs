use igris_core::error::AppError;
use igris_core::projects::commands::ProjectCommandOutputEvent;
use igris_core::projects::sandbox::resolve_sandboxed;
use igris_core::projects::templates::{
    create_project_from_template, delete_project_record, find_project, list_project_files as core_list_files,
    list_projects as core_list_projects, read_project_file as core_read_file,
    write_project_file as core_write_file, ProjectFileEntry, ProjectRecord, ProjectTemplate,
};
use igris_core::settings::set_setting;
use tauri::{AppHandle, Emitter, State};

use crate::state::AppState;

async fn resolve_ws(state: &AppState) -> Result<(igris_core::db::Database, std::path::PathBuf), AppError> {
    let db = state.require_db()?;
    let db_c = db.clone();
    let default_ws = state.default_workspace_dir.clone();
    let ws = tokio::task::spawn_blocking(move || {
        igris_core::settings::get_setting_string(&db_c, "workspace_dir")?
            .filter(|s| !s.trim().is_empty())
            .map(std::path::PathBuf::from)
            .ok_or(())
            .or_else(|_| Ok::<_, AppError>(default_ws))
    })
    .await
    .map_err(|e| AppError::internal(e.to_string()))??;
    Ok((db, ws))
}

#[tauri::command]
pub async fn get_workspace_dir(state: State<'_, AppState>) -> Result<String, AppError> {
    let (_, ws) = resolve_ws(&state).await?;
    Ok(ws.to_string_lossy().to_string())
}

#[tauri::command]
pub async fn set_workspace_dir(
    state: State<'_, AppState>,
    path: String,
) -> Result<String, AppError> {
    let trimmed = path.trim().to_string();
    if trimmed.is_empty() {
        return Err(AppError::validation("Workspace path cannot be empty."));
    }
    tokio::fs::create_dir_all(&trimmed).await?;
    let db = state.require_db()?;
    let p_clone = trimmed.clone();
    tokio::task::spawn_blocking(move || {
        set_setting(&db, "workspace_dir", &serde_json::json!(p_clone))
    })
    .await
    .map_err(|e| AppError::internal(e.to_string()))??;
    Ok(trimmed)
}

#[tauri::command]
pub async fn list_projects(state: State<'_, AppState>) -> Result<Vec<ProjectRecord>, AppError> {
    let db = state.require_db()?;
    tokio::task::spawn_blocking(move || core_list_projects(&db))
        .await
        .map_err(|e| AppError::internal(e.to_string()))?
}

#[tauri::command]
pub async fn create_project(
    state: State<'_, AppState>,
    name: String,
    template: String,
) -> Result<ProjectRecord, AppError> {
    let tmpl = ProjectTemplate::parse(&template)?;
    let (db, ws) = resolve_ws(&state).await?;
    tokio::task::spawn_blocking(move || create_project_from_template(&db, &ws, &name, tmpl))
        .await
        .map_err(|e| AppError::internal(e.to_string()))?
}

#[tauri::command]
pub async fn delete_project(
    state: State<'_, AppState>,
    project_id: String,
) -> Result<(), AppError> {
    state.proc_mgr.stop_project(&project_id).await;
    let db = state.require_db()?;
    tokio::task::spawn_blocking(move || delete_project_record(&db, &project_id))
        .await
        .map_err(|e| AppError::internal(e.to_string()))?
}

#[tauri::command]
pub async fn list_project_files(
    state: State<'_, AppState>,
    project_id: String,
) -> Result<Vec<ProjectFileEntry>, AppError> {
    let (db, ws) = resolve_ws(&state).await?;
    tokio::task::spawn_blocking(move || {
        let proj = find_project(&db, &project_id)?;
        core_list_files(&ws, &proj.rel_path)
    })
    .await
    .map_err(|e| AppError::internal(e.to_string()))?
}

#[tauri::command]
pub async fn read_project_file(
    state: State<'_, AppState>,
    project_id: String,
    path: String,
) -> Result<String, AppError> {
    let (db, ws) = resolve_ws(&state).await?;
    tokio::task::spawn_blocking(move || {
        let proj = find_project(&db, &project_id)?;
        core_read_file(&ws, &proj.rel_path, &path)
    })
    .await
    .map_err(|e| AppError::internal(e.to_string()))?
}

#[tauri::command]
pub async fn write_project_file(
    state: State<'_, AppState>,
    project_id: String,
    path: String,
    content: String,
) -> Result<(), AppError> {
    let (db, ws) = resolve_ws(&state).await?;
    tokio::task::spawn_blocking(move || {
        let proj = find_project(&db, &project_id)?;
        core_write_file(&ws, &proj.rel_path, &path, &content)
    })
    .await
    .map_err(|e| AppError::internal(e.to_string()))?
}

#[tauri::command]
pub async fn run_project_command(
    app: AppHandle,
    state: State<'_, AppState>,
    project_id: String,
    command: String,
) -> Result<Option<i32>, AppError> {
    let (db, ws) = resolve_ws(&state).await?;
    let pid_c = project_id.clone();
    let (proj, proj_dir) = tokio::task::spawn_blocking(move || {
        let proj = find_project(&db, &pid_c)?;
        let dir = resolve_sandboxed(&ws, &proj.rel_path)?;
        Ok::<_, AppError>((proj, dir))
    })
    .await
    .map_err(|e| AppError::internal(e.to_string()))??;

    state
        .proc_mgr
        .run_allowlisted(&proj.id, &proj_dir, &command, move |ev: ProjectCommandOutputEvent| {
            let _ = app.emit("projects://command-output", ev);
        })
        .await
}

#[tauri::command]
pub async fn stop_project_command(
    state: State<'_, AppState>,
    project_id: String,
) -> Result<(), AppError> {
    state.proc_mgr.stop_project(&project_id).await;
    Ok(())
}

#[tauri::command]
pub async fn start_preview(
    state: State<'_, AppState>,
    project_id: String,
) -> Result<String, AppError> {
    let (db, ws) = resolve_ws(&state).await?;
    let pid_c = project_id.clone();
    let (proj, proj_dir) = tokio::task::spawn_blocking(move || {
        let proj = find_project(&db, &pid_c)?;
        let dir = resolve_sandboxed(&ws, &proj.rel_path)?;
        Ok::<_, AppError>((proj, dir))
    })
    .await
    .map_err(|e| AppError::internal(e.to_string()))??;

    if proj.template == "html" {
        state.preview_mgr.start_or_get(&proj.id, proj_dir)
    } else {
        Err(AppError::validation(
            "Start `npm run dev` first; the preview URL is detected automatically from dev server output.",
        ))
    }
}
