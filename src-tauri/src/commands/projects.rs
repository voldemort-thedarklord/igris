use igris_core::error::AppError;
use igris_core::ollama::client::OllamaClient;
use igris_core::projects::builder::{
    derive_project_name, detect_template_from_prompt, parse_build_command,
    run_build_project_pipeline, run_project_ai_edit, BuildIntent, BuildProjectResult,
    ProjectAiEditResult, ProjectAiMessage, ProjectAiStreamEvent, ProjectBuildProgressEvent,
};
use igris_core::projects::commands::ProjectCommandOutputEvent;
use igris_core::projects::sandbox::resolve_sandboxed;
use igris_core::projects::templates::{
    all_project_templates, create_project_from_template, delete_project_file as core_delete_file,
    delete_project_record, find_project, list_project_files as core_list_files,
    list_projects as core_list_projects, read_project_file as core_read_file,
    write_project_file as core_write_file, ProjectFileEntry, ProjectRecord, ProjectTemplate,
    ProjectTemplateInfo,
};
use igris_core::projects::terminal::ProjectTerminalOutputEvent;
use igris_core::settings::{get_setting_string, set_setting};
use tauri::{AppHandle, Emitter, State};
use tokio::sync::watch;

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
            .or(Ok::<_, AppError>(default_ws))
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
    state.preview_mgr.stop_project(&project_id);
    state.terminal_mgr.close_session(&project_id);
    if let Some(tx) = state.project_ai_cancels.lock().await.remove(&project_id) {
        let _ = tx.send(true);
    }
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
            "Start the dev server (e.g. `npm run dev` or `uvicorn main:app --reload --port 8000`) first; the preview URL is detected automatically.",
        ))
    }
}

#[tauri::command]
pub async fn list_project_templates() -> Result<Vec<ProjectTemplateInfo>, AppError> {
    Ok(all_project_templates())
}

#[tauri::command]
pub async fn delete_project_file(
    state: State<'_, AppState>,
    project_id: String,
    path: String,
) -> Result<(), AppError> {
    let (db, ws) = resolve_ws(&state).await?;
    tokio::task::spawn_blocking(move || {
        let proj = find_project(&db, &project_id)?;
        core_delete_file(&ws, &proj.rel_path, &path)
    })
    .await
    .map_err(|e| AppError::internal(e.to_string()))?
}

#[tauri::command]
pub async fn build_project_with_ai(
    app: AppHandle,
    state: State<'_, AppState>,
    prompt: String,
    template_override: Option<String>,
    name_override: Option<String>,
) -> Result<BuildProjectResult, AppError> {
    let trimmed = prompt.trim();
    if trimmed.is_empty() {
        return Err(AppError::validation("Describe the project to build."));
    }

    let (db, ws) = resolve_ws(&state).await?;
    let db_c = db.clone();
    let (active_model, ollama_url) = tokio::task::spawn_blocking(move || {
        let m = get_setting_string(&db_c, "active_model")?;
        let u = get_setting_string(&db_c, "ollama_url")?;
        Ok::<_, AppError>((m, u))
    })
    .await
    .map_err(|e| AppError::internal(e.to_string()))??;

    let model_name = active_model.ok_or_else(|| {
        AppError::validation("No active Ollama model selected. Choose one in Settings.")
    })?;

    let mut intent = parse_build_command(trimmed).unwrap_or_else(|| BuildIntent {
        prompt: trimmed.to_string(),
        project_name: derive_project_name(trimmed),
        template: detect_template_from_prompt(trimmed),
    });

    if let Some(ref tmpl_str) = template_override {
        if !tmpl_str.trim().is_empty() {
            intent.template = ProjectTemplate::parse(tmpl_str)?;
        }
    }
    if let Some(ref name_str) = name_override {
        if !name_str.trim().is_empty() {
            intent.project_name = name_str.trim().to_string();
        }
    }

    let client = OllamaClient::new(ollama_url);
    let (_cancel_tx, cancel_rx) = watch::channel(false);
    let app_prog = app.clone();
    let result = run_build_project_pipeline(
        &client,
        &model_name,
        &db,
        &ws,
        &intent,
        Some(state.preview_mgr.as_ref()),
        cancel_rx,
        move |ev: ProjectBuildProgressEvent| {
            let _ = app_prog.emit("projects://build-progress", ev);
        },
    )
    .await?;

    let _ = app.emit("projects://created", &result.project);
    Ok(result)
}

#[tauri::command]
pub async fn start_project_terminal(
    app: AppHandle,
    state: State<'_, AppState>,
    project_id: String,
    cols: u16,
    rows: u16,
) -> Result<bool, AppError> {
    let (db, ws) = resolve_ws(&state).await?;
    let pid_c = project_id.clone();
    let proj_dir = tokio::task::spawn_blocking(move || {
        let proj = find_project(&db, &pid_c)?;
        resolve_sandboxed(&ws, &proj.rel_path)
    })
    .await
    .map_err(|e| AppError::internal(e.to_string()))??;

    let app_emit = app.clone();
    state
        .terminal_mgr
        .start_or_attach(&project_id, &proj_dir, cols, rows, move |ev: ProjectTerminalOutputEvent| {
            let _ = app_emit.emit("projects://terminal-output", ev);
        })
}

#[tauri::command]
pub async fn write_project_terminal(
    state: State<'_, AppState>,
    project_id: String,
    data: String,
) -> Result<(), AppError> {
    state.terminal_mgr.write_input(&project_id, &data)
}

#[tauri::command]
pub async fn resize_project_terminal(
    state: State<'_, AppState>,
    project_id: String,
    cols: u16,
    rows: u16,
) -> Result<(), AppError> {
    state.terminal_mgr.resize(&project_id, cols, rows)
}

#[tauri::command]
pub async fn close_project_terminal(
    state: State<'_, AppState>,
    project_id: String,
) -> Result<(), AppError> {
    state.terminal_mgr.close_session(&project_id);
    Ok(())
}

#[tauri::command]
pub async fn project_ai_chat(
    app: AppHandle,
    state: State<'_, AppState>,
    project_id: String,
    instruction: String,
    active_file: Option<String>,
    history: Vec<ProjectAiMessage>,
) -> Result<ProjectAiEditResult, AppError> {
    let trimmed = instruction.trim();
    if trimmed.is_empty() {
        return Err(AppError::validation("Enter an instruction or question."));
    }

    let (db, ws) = resolve_ws(&state).await?;
    let db_c = db.clone();
    let pid_c = project_id.clone();
    let (proj, active_model, ollama_url) = tokio::task::spawn_blocking(move || {
        let proj = find_project(&db_c, &pid_c)?;
        let m = get_setting_string(&db_c, "active_model")?;
        let u = get_setting_string(&db_c, "ollama_url")?;
        Ok::<_, AppError>((proj, m, u))
    })
    .await
    .map_err(|e| AppError::internal(e.to_string()))??;

    let model_name = active_model.ok_or_else(|| {
        AppError::validation("No active Ollama model selected. Choose one in Settings.")
    })?;

    let (cancel_tx, cancel_rx) = watch::channel(false);
    {
        let mut cancels = state.project_ai_cancels.lock().await;
        if let Some(prev) = cancels.insert(project_id.clone(), cancel_tx) {
            let _ = prev.send(true);
        }
    }

    let client = OllamaClient::new(ollama_url);
    let app_ev = app.clone();
    let res = run_project_ai_edit(
        &client,
        &model_name,
        &ws,
        &proj,
        trimmed,
        active_file.as_deref(),
        &history,
        cancel_rx,
        move |ev: ProjectAiStreamEvent| {
            let _ = app_ev.emit("projects://ai-event", ev);
        },
    )
    .await;

    state.project_ai_cancels.lock().await.remove(&project_id);
    res
}

#[tauri::command]
pub async fn cancel_project_ai(
    state: State<'_, AppState>,
    project_id: String,
) -> Result<(), AppError> {
    if let Some(tx) = state.project_ai_cancels.lock().await.remove(&project_id) {
        let _ = tx.send(true);
    }
    Ok(())
}
