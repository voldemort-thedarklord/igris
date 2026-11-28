use std::collections::HashMap;
use std::sync::Arc;

use nova_core::agent::approval::{
    ApprovalDecision, ApprovalDecisionPayload, ApprovalGate, ApprovalRequest,
};
use nova_core::agent::{run_agent_turn, ChatEvent};
use nova_core::chat_store::{
    create_conversation as core_create_conv, delete_conversation as core_delete_conv,
    list_conversations as core_list_convs, list_messages as core_list_msgs, ChatMessage,
    Conversation,
};
use nova_core::error::{AppError, AppResult, ErrorKind};
use nova_core::ollama::client::OllamaClient;
use nova_core::settings::get_setting_string;
use tauri::{AppHandle, Emitter, State};
use tokio::sync::{oneshot, watch, Mutex};

use crate::state::AppState;

struct TauriApprovalGate {
    pending: Arc<Mutex<HashMap<String, oneshot::Sender<ApprovalDecisionPayload>>>>,
}

#[async_trait::async_trait]
impl ApprovalGate for TauriApprovalGate {
    async fn request_approval(&self, req: ApprovalRequest) -> AppResult<ApprovalDecisionPayload> {
        let (tx, rx) = oneshot::channel();
        {
            let mut map = self.pending.lock().await;
            map.insert(req.id.clone(), tx);
        }
        rx.await.map_err(|_| {
            AppError::new(
                ErrorKind::Cancelled,
                "Approval request was cancelled before user response.",
            )
        })
    }
}

#[tauri::command]
pub async fn list_conversations(state: State<'_, AppState>) -> Result<Vec<Conversation>, AppError> {
    let db = state.require_db()?;
    tokio::task::spawn_blocking(move || core_list_convs(&db))
        .await
        .map_err(|e| AppError::internal(e.to_string()))?
}

#[tauri::command]
pub async fn create_conversation(
    state: State<'_, AppState>,
    title: Option<String>,
) -> Result<Conversation, AppError> {
    let db = state.require_db()?;
    tokio::task::spawn_blocking(move || core_create_conv(&db, title.as_deref()))
        .await
        .map_err(|e| AppError::internal(e.to_string()))?
}

#[tauri::command]
pub async fn delete_conversation(
    state: State<'_, AppState>,
    conversation_id: String,
) -> Result<(), AppError> {
    let db = state.require_db()?;
    tokio::task::spawn_blocking(move || core_delete_conv(&db, &conversation_id))
        .await
        .map_err(|e| AppError::internal(e.to_string()))?
}

#[tauri::command]
pub async fn get_messages(
    state: State<'_, AppState>,
    conversation_id: String,
) -> Result<Vec<ChatMessage>, AppError> {
    let db = state.require_db()?;
    tokio::task::spawn_blocking(move || core_list_msgs(&db, &conversation_id))
        .await
        .map_err(|e| AppError::internal(e.to_string()))?
}

#[tauri::command]
pub async fn send_chat_message(
    app: AppHandle,
    state: State<'_, AppState>,
    conversation_id: String,
    content: String,
) -> Result<(), AppError> {
    let trimmed = content.trim().to_string();
    if trimmed.is_empty() {
        return Err(AppError::validation("Message cannot be empty."));
    }

    let db = state.require_db()?;
    let db_for_settings = db.clone();
    let default_ws = state.default_workspace_dir.clone();
    let (active_model, ollama_url, workspace_dir) = tokio::task::spawn_blocking(move || {
        let model = get_setting_string(&db_for_settings, "active_model")?;
        let url = get_setting_string(&db_for_settings, "ollama_url")?;
        let ws = get_setting_string(&db_for_settings, "workspace_dir")?
            .filter(|s| !s.trim().is_empty())
            .map(std::path::PathBuf::from)
            .unwrap_or(default_ws);
        Ok::<_, AppError>((model, url, ws))
    })
    .await
    .map_err(|e| AppError::internal(e.to_string()))??;

    let model_name = active_model.ok_or_else(|| {
        AppError::validation("No active Ollama model selected. Choose one in Settings.")
    })?;

    let client = OllamaClient::new(ollama_url);
    let ctx = state.build_tool_context(db, workspace_dir);
    let registry = state.build_tool_registry();
    let gate = TauriApprovalGate {
        pending: state.pending_approvals.clone(),
    };

    let (cancel_tx, cancel_rx) = watch::channel(false);
    {
        let mut cancels = state.chat_cancels.lock().await;
        if let Some(prev) = cancels.insert(conversation_id.clone(), cancel_tx) {
            let _ = prev.send(true);
        }
    }

    let cancels_map = state.chat_cancels.clone();
    let conv_id_spawn = conversation_id.clone();

    tokio::spawn(async move {
        let app_emit = app.clone();
        let conv_for_err = conv_id_spawn.clone();
        let res = run_agent_turn(
            &client,
            &model_name,
            &ctx,
            &registry,
            &gate,
            &conv_id_spawn,
            &trimmed,
            cancel_rx,
            move |ev: ChatEvent| {
                let _ = app_emit.emit("chat://event", ev);
            },
        )
        .await;

        if let Err(err) = res {
            let err_ev = ChatEvent {
                conversation_id: conv_for_err,
                kind: "error".to_string(),
                delta: None,
                tool_name: None,
                args: None,
                risk: None,
                summary: None,
                approval_id: None,
                result: None,
                error: Some(err.message),
                message_id: None,
            };
            let _ = app.emit("chat://event", err_ev);
        }

        cancels_map.lock().await.remove(&conv_id_spawn);
    });

    Ok(())
}

#[tauri::command]
pub async fn cancel_chat(
    state: State<'_, AppState>,
    conversation_id: String,
) -> Result<(), AppError> {
    let mut map = state.chat_cancels.lock().await;
    if let Some(tx) = map.remove(&conversation_id) {
        let _ = tx.send(true);
    }
    Ok(())
}

#[tauri::command]
pub async fn resolve_approval(
    state: State<'_, AppState>,
    approval_id: String,
    decision: ApprovalDecision,
    edited_args: Option<serde_json::Value>,
) -> Result<(), AppError> {
    let sender = {
        let mut map = state.pending_approvals.lock().await;
        map.remove(&approval_id)
    };
    let tx = sender.ok_or_else(|| {
        AppError::not_found("Approval request is no longer active or already resolved.")
    })?;
    tx.send(ApprovalDecisionPayload {
        decision,
        edited_args,
    })
    .map_err(|_| AppError::internal("Agent task stopped waiting for approval."))
}
