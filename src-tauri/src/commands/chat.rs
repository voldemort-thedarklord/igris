use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex as StdMutex};

static CHAT_RUN_SEQ: AtomicU64 = AtomicU64::new(1);

use igris_core::agent::approval::{
    ApprovalDecision, ApprovalDecisionPayload, ApprovalGate, ApprovalRequest,
};
use igris_core::agent::{run_agent_turn_with_options, ChatEvent};
use igris_core::chat_store::{
    create_conversation as core_create_conv, delete_conversation as core_delete_conv,
    list_conversations as core_list_convs, list_messages as core_list_msgs, ChatMessage,
    Conversation,
};
use igris_core::error::{AppError, AppResult, ErrorKind};
use igris_core::ollama::client::OllamaClient;
use igris_core::projects::builder::BuildProjectResult;
use igris_core::settings::get_setting_string;
use tauri::{AppHandle, Emitter, Manager, State};
use tokio::sync::{oneshot, watch, Mutex};

use crate::state::{load_voice_config_sync, ActiveChatTurn, AppState};

fn emit_done_event(app: &AppHandle, conversation_id: &str) {
    let _ = app.emit(
        "chat://event",
        ChatEvent {
            conversation_id: conversation_id.to_string(),
            kind: "done".to_string(),
            delta: None,
            tool_name: None,
            args: None,
            risk: None,
            summary: None,
            approval_id: None,
            result: None,
            error: None,
            message_id: None,
        },
    );
}

struct ChatCancelCleanupGuard {
    cancels_map: Arc<Mutex<HashMap<String, ActiveChatTurn>>>,
    conversation_id: String,
    run_id: String,
}

impl Drop for ChatCancelCleanupGuard {
    fn drop(&mut self) {
        let cancels_map = self.cancels_map.clone();
        let conversation_id = self.conversation_id.clone();
        let run_id = self.run_id.clone();
        if let Ok(handle) = tokio::runtime::Handle::try_current() {
            handle.spawn(async move {
                let mut map = cancels_map.lock().await;
                if map
                    .get(&conversation_id)
                    .is_some_and(|entry| entry.run_id == run_id)
                {
                    map.remove(&conversation_id);
                }
            });
        }
    }
}

pub struct TauriApprovalGate {
    pub pending: Arc<Mutex<HashMap<String, oneshot::Sender<ApprovalDecisionPayload>>>>,
}

struct ApprovalCleanupGuard {
    pending: Arc<Mutex<HashMap<String, oneshot::Sender<ApprovalDecisionPayload>>>>,
    id: String,
    armed: bool,
}

impl Drop for ApprovalCleanupGuard {
    fn drop(&mut self) {
        if self.armed {
            let pending = self.pending.clone();
            let id = self.id.clone();
            tokio::spawn(async move {
                pending.lock().await.remove(&id);
            });
        }
    }
}

#[async_trait::async_trait]
impl ApprovalGate for TauriApprovalGate {
    async fn request_approval(&self, req: ApprovalRequest) -> AppResult<ApprovalDecisionPayload> {
        let (tx, rx) = oneshot::channel();
        {
            let mut map = self.pending.lock().await;
            map.insert(req.id.clone(), tx);
        }
        let mut guard = ApprovalCleanupGuard {
            pending: self.pending.clone(),
            id: req.id,
            armed: true,
        };
        let result = rx.await.map_err(|_| {
            AppError::new(
                ErrorKind::Cancelled,
                "Approval request was cancelled before user response.",
            )
        });
        guard.armed = false;
        result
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
    let conv = tokio::task::spawn_blocking(move || core_create_conv(&db, title.as_deref()))
        .await
        .map_err(|e| AppError::internal(e.to_string()))??;
    *state.active_voice_conversation_id.lock().await = Some(conv.id.clone());
    Ok(conv)
}

#[tauri::command]
pub async fn delete_conversation(
    state: State<'_, AppState>,
    conversation_id: String,
) -> Result<(), AppError> {
    {
        let mut active = state.active_voice_conversation_id.lock().await;
        if active.as_deref() == Some(conversation_id.as_str()) {
            *active = None;
        }
    }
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
    *state.active_voice_conversation_id.lock().await = Some(conversation_id.clone());
    let db = state.require_db()?;
    tokio::task::spawn_blocking(move || core_list_msgs(&db, &conversation_id))
        .await
        .map_err(|e| AppError::internal(e.to_string()))?
}

pub async fn launch_agent_turn(
    app: AppHandle,
    conversation_id: String,
    content: String,
    voice_mode: bool,
    auto_speak: Option<bool>,
) -> Result<(), AppError> {
    let state = app.state::<AppState>();
    let db = state.require_db()?;
    let db_for_settings = db.clone();
    let default_ws = state.default_workspace_dir.clone();
    let (active_model, ollama_url, workspace_dir, voice_cfg) =
        tokio::task::spawn_blocking(move || {
            let model = get_setting_string(&db_for_settings, "active_model")?;
            let url = get_setting_string(&db_for_settings, "ollama_url")?;
            let ws = get_setting_string(&db_for_settings, "workspace_dir")?
                .filter(|s| !s.trim().is_empty())
                .map(std::path::PathBuf::from)
                .unwrap_or(default_ws);
            let vcfg = load_voice_config_sync(&db_for_settings);
            Ok::<_, AppError>((model, url, ws, vcfg))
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
    let run_id = format!("run-{}", CHAT_RUN_SEQ.fetch_add(1, Ordering::Relaxed));
    let cancels_map = state.chat_cancels.clone();
    let conv_id_spawn = conversation_id.clone();
    let run_id_spawn = run_id.clone();
    let speak_reply = auto_speak.unwrap_or(voice_mode && voice_cfg.tts_enabled);

    let mut cancels = state.chat_cancels.lock().await;
    if let Some(prev) = cancels.remove(&conversation_id) {
        let _ = prev.cancel_tx.send(true);
    }

    let cancels_for_guard = cancels_map.clone();
    let app_task = app.clone();
    let join_handle = tokio::spawn(async move {
        let app = app_task;
        let _cleanup_guard = ChatCancelCleanupGuard {
            cancels_map: cancels_for_guard,
            conversation_id: conv_id_spawn.clone(),
            run_id: run_id_spawn.clone(),
        };
        let app_emit = app.clone();
        let conv_for_err = conv_id_spawn.clone();
        let reply_buf = Arc::new(StdMutex::new(String::new()));
        let reply_buf_c = reply_buf.clone();
        let app_for_approval = app.clone();

        let res = run_agent_turn_with_options(
            &client,
            &model_name,
            &ctx,
            &registry,
            &gate,
            &conv_id_spawn,
            &content,
            voice_mode,
            cancel_rx,
            move |ev: ChatEvent| {
                if ev.kind == "token" {
                    if let Some(ref d) = ev.delta {
                        if let Ok(mut g) = reply_buf_c.lock() {
                            g.push_str(d);
                        }
                    }
                } else if ev.kind == "reset_content" || ev.kind == "tool_start" {
                    if let Ok(mut g) = reply_buf_c.lock() {
                        g.clear();
                    }
                } else if ev.kind == "approval_required" && voice_mode {
                    crate::tray::show_main_window(&app_for_approval);
                    let app_s = app_for_approval.clone();
                    tokio::spawn(async move {
                        let st = app_s.state::<AppState>();
                        st.voice_ctrl.set_speaking(true);
                        let tts = st.tts.clone();
                        let _ = tokio::task::spawn_blocking(move || {
                            tts.speak_blocking("Please review and approve this action on screen.")
                        })
                        .await;
                        let st_done = app_s.state::<AppState>();
                        if !st_done.tts.was_interrupted() && !st_done.tts.is_speaking() {
                            tokio::time::sleep(std::time::Duration::from_millis(250)).await;
                            if !st_done.tts.was_interrupted() && !st_done.tts.is_speaking() {
                                st_done.voice_ctrl.set_speaking(false);
                            }
                        }
                    });
                } else if ev.kind == "tool_result" && ev.tool_name.as_deref() == Some("build_project") {
                    if let Some(ref json_str) = ev.result {
                        if let Ok(built) = serde_json::from_str::<BuildProjectResult>(json_str) {
                            let _ = app_for_approval.emit("projects://created", &built.project);
                        }
                    }
                }
                let _ = app_emit.emit("chat://event", ev);
            },
        )
        .await;

        if let Err(err) = res {
            if err.kind == ErrorKind::Cancelled {
                emit_done_event(&app, &conv_for_err);
            } else {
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
        } else if speak_reply {
            let spoken = reply_buf
                .lock()
                .map(|g| g.clone())
                .unwrap_or_default();
            if !spoken.trim().is_empty() {
                let st = app.state::<AppState>();
                st.voice_ctrl.set_speaking(true);
                let tts = st.tts.clone();
                let _ = tokio::task::spawn_blocking(move || tts.speak_blocking(&spoken)).await;
                let st_done = app.state::<AppState>();
                if !st_done.tts.was_interrupted() && !st_done.tts.is_speaking() {
                    tokio::time::sleep(std::time::Duration::from_millis(250)).await;
                    if !st_done.tts.was_interrupted() && !st_done.tts.is_speaking() {
                        st_done.voice_ctrl.set_speaking(false);
                    }
                }
            }
        }

        let mut map = cancels_map.lock().await;
        if map
            .get(&conv_id_spawn)
            .is_some_and(|entry| entry.run_id == run_id_spawn)
        {
            map.remove(&conv_id_spawn);
        }
    });

    cancels.insert(
        conversation_id,
        ActiveChatTurn {
            run_id,
            cancel_tx,
            abort_handle: join_handle.abort_handle(),
        },
    );
    drop(cancels);

    Ok(())
}

#[tauri::command]
pub async fn send_chat_message(
    app: AppHandle,
    state: State<'_, AppState>,
    conversation_id: String,
    content: String,
    auto_speak: Option<bool>,
) -> Result<(), AppError> {
    let trimmed = content.trim().to_string();
    if trimmed.is_empty() {
        return Err(AppError::validation("Message cannot be empty."));
    }
    *state.active_voice_conversation_id.lock().await = Some(conversation_id.clone());
    launch_agent_turn(app, conversation_id, trimmed, false, auto_speak).await
}

#[tauri::command]
pub async fn cancel_chat(
    app: AppHandle,
    state: State<'_, AppState>,
    conversation_id: String,
) -> Result<(), AppError> {
    state.tts.stop();
    state.voice_ctrl.set_speaking(false);

    let removed = {
        let mut map = state.chat_cancels.lock().await;
        map.remove(&conversation_id)
    };

    if let Some(active) = removed {
        let _ = active.cancel_tx.send(true);
        let abort_handle = active.abort_handle.clone();
        let app_watchdog = app.clone();
        let conv_watchdog = conversation_id.clone();
        tokio::spawn(async move {
            tokio::time::sleep(std::time::Duration::from_millis(1500)).await;
            if !abort_handle.is_finished() {
                abort_handle.abort();
                emit_done_event(&app_watchdog, &conv_watchdog);
            }
        });
    } else {
        emit_done_event(&app, &conversation_id);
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
