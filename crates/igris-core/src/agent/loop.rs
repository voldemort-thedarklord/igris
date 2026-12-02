use async_trait::async_trait;
use chrono::Local;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::sync::watch;
use ts_rs::TS;

use crate::agent::approval::{
    requires_approval, ApprovalDecision, ApprovalGate, ApprovalRequest, ToolRisk,
};
use crate::agent::prompt::build_system_prompt_with_apps;
use crate::agent::tool_parse::parse_text_tool_calls;
use crate::agent::tools::{ToolContext, ToolRegistry};
use crate::chat_store::{
    append_message, auto_title_from_text, list_conversations, list_messages,
    update_conversation_title, StoredToolCall,
};
use crate::error::{AppError, AppResult, ErrorKind};
use crate::integrations::apps::list_all_apps;
use crate::mail::store::list_mail_contacts;
use crate::memory::search_relevant_memories;
use crate::ollama::client::{AssistantTurn, OllamaClient};
use crate::ollama::types::{
    OllamaChatMessage, OllamaChatRequest, OllamaOptions, OllamaToolCall, OllamaToolFunctionCall,
};
use crate::projects::builder::{parse_build_command, run_build_project_pipeline};
use crate::settings::get_setting_bool;

const MAX_AGENT_ITERATIONS: usize = 8;
const HISTORY_LIMIT: usize = 30;

async fn wait_cancelled(cancel: &mut watch::Receiver<bool>) {
    loop {
        if *cancel.borrow() {
            return;
        }
        if cancel.changed().await.is_err() {
            std::future::pending::<()>().await;
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ChatEvent {
    pub conversation_id: String,
    pub kind: String,
    pub delta: Option<String>,
    pub tool_name: Option<String>,
    #[ts(type = "unknown | null")]
    pub args: Option<Value>,
    pub risk: Option<ToolRisk>,
    pub summary: Option<String>,
    pub approval_id: Option<String>,
    pub result: Option<String>,
    pub error: Option<String>,
    pub message_id: Option<String>,
}

impl ChatEvent {
    fn base(conversation_id: &str, kind: &str) -> Self {
        Self {
            conversation_id: conversation_id.to_string(),
            kind: kind.to_string(),
            delta: None,
            tool_name: None,
            args: None,
            risk: None,
            summary: None,
            approval_id: None,
            result: None,
            error: None,
            message_id: None,
        }
    }
}

#[async_trait]
pub trait ChatModel: Send + Sync {
    async fn chat_stream(
        &self,
        request: &OllamaChatRequest,
        on_token: &mut (dyn FnMut(String) + Send),
        cancel: Option<watch::Receiver<bool>>,
    ) -> AppResult<AssistantTurn>;
}

#[async_trait]
impl ChatModel for OllamaClient {
    async fn chat_stream(
        &self,
        request: &OllamaChatRequest,
        on_token: &mut (dyn FnMut(String) + Send),
        cancel: Option<watch::Receiver<bool>>,
    ) -> AppResult<AssistantTurn> {
        OllamaClient::chat_stream(self, request, |tok| on_token(tok.to_string()), cancel).await
    }
}

pub async fn run_agent_turn<E>(
    model: &dyn ChatModel,
    model_name: &str,
    ctx: &ToolContext,
    registry: &ToolRegistry,
    approval_gate: &dyn ApprovalGate,
    conversation_id: &str,
    user_text: &str,
    cancel: watch::Receiver<bool>,
    emit: E,
) -> AppResult<()>
where
    E: FnMut(ChatEvent) + Send,
{
    run_agent_turn_with_options(
        model,
        model_name,
        ctx,
        registry,
        approval_gate,
        conversation_id,
        user_text,
        false,
        cancel,
        emit,
    )
    .await
}

pub async fn run_agent_turn_with_options<E>(
    model: &dyn ChatModel,
    model_name: &str,
    ctx: &ToolContext,
    registry: &ToolRegistry,
    approval_gate: &dyn ApprovalGate,
    conversation_id: &str,
    user_text: &str,
    voice_mode: bool,
    cancel: watch::Receiver<bool>,
    mut emit: E,
) -> AppResult<()>
where
    E: FnMut(ChatEvent) + Send,
{
    let db = ctx.db.clone();
    let conv_id = conversation_id.to_string();
    let user_msg_owned = user_text.to_string();

    let (memories, contacts, apps_summary, history, auto_approve_low) = tokio::task::spawn_blocking(move || {
        let convs = list_conversations(&db)?;
        if let Some(conv) = convs.into_iter().find(|c| c.id == conv_id) {
            if conv.title == "New Chat" {
                let title = auto_title_from_text(&user_msg_owned);
                update_conversation_title(&db, &conv_id, &title)?;
            }
        }

        append_message(&db, &conv_id, "user", &user_msg_owned, None, None)?;
        let memories = search_relevant_memories(&db, &user_msg_owned, 5)?;
        let contacts = list_mail_contacts(&db, None).unwrap_or_default();
        let apps = list_all_apps(&db);
        let apps_summary = if apps.is_empty() {
            None
        } else {
            Some(
                apps.iter()
                    .take(25)
                    .map(|a| format!("- {} [{}] (id: {})", a.name, a.category, a.id))
                    .collect::<Vec<_>>()
                    .join("\n"),
            )
        };
        let history = list_messages(&db, &conv_id)?;
        let auto_approve_low = get_setting_bool(&db, "auto_approve_low_risk", false)?;
        Ok::<_, AppError>((memories, contacts, apps_summary, history, auto_approve_low))
    })
    .await
    .map_err(|e| AppError::internal(e.to_string()))??;

    if *cancel.borrow() {
        return Err(AppError::new(ErrorKind::Cancelled, "Generation cancelled."));
    }

    // Deterministic project builder: any command starting with `build ` (or `/build `)
    // scaffolds and generates the requested project directly in one reliable pass.
    if let (Some(ws_dir), Some(intent)) = (ctx.workspace_dir.as_ref(), parse_build_command(user_text))
    {
        let start_args = serde_json::json!({
            "name": intent.project_name,
            "template": intent.template.as_str(),
            "prompt": intent.prompt,
        });
        let mut ev_start = ChatEvent::base(conversation_id, "tool_start");
        ev_start.tool_name = Some("build_project".to_string());
        ev_start.args = Some(start_args);
        emit(ev_start);

        let mut cancel_wait = cancel.clone();
        let build_res = tokio::select! {
            biased;
            _ = wait_cancelled(&mut cancel_wait) => {
                return Err(AppError::new(ErrorKind::Cancelled, "Generation cancelled."));
            }
            res = run_build_project_pipeline(
                model,
                model_name,
                &ctx.db,
                ws_dir,
                &intent,
                None,
                cancel.clone(),
                |prog| {
                    let mut ev_tok = ChatEvent::base(conversation_id, "token");
                    ev_tok.delta = Some(format!("• {}\n", prog.message));
                    emit(ev_tok);
                },
            ) => res?,
        };

        let result_json = serde_json::to_string(&build_res)?;
        let mut ev_res = ChatEvent::base(conversation_id, "tool_result");
        ev_res.tool_name = Some("build_project".to_string());
        ev_res.result = Some(result_json);
        emit(ev_res);

        emit(ChatEvent::base(conversation_id, "reset_content"));
        let mut ev_sum = ChatEvent::base(conversation_id, "token");
        ev_sum.delta = Some(build_res.summary.clone());
        emit(ev_sum);

        let db_clone = ctx.db.clone();
        let conv_id_clone = conversation_id.to_string();
        let summary_clone = build_res.summary.clone();
        let saved_msg = tokio::task::spawn_blocking(move || {
            append_message(&db_clone, &conv_id_clone, "assistant", &summary_clone, None, None)
        })
        .await
        .map_err(|e| AppError::internal(e.to_string()))??;

        let mut msg_done_ev = ChatEvent::base(conversation_id, "message_done");
        msg_done_ev.message_id = Some(saved_msg.id);
        emit(msg_done_ev);
        emit(ChatEvent::base(conversation_id, "done"));
        return Ok(());
    }

    let system_prompt = build_system_prompt_with_apps(
        Local::now(),
        &memories,
        &contacts,
        apps_summary.as_deref(),
        voice_mode,
    );
    let mut ollama_messages = Vec::with_capacity(HISTORY_LIMIT + 2);
    ollama_messages.push(OllamaChatMessage {
        role: "system".to_string(),
        content: system_prompt,
        tool_calls: None,
        tool_name: None,
    });

    let start = history.len().saturating_sub(HISTORY_LIMIT);
    for msg in &history[start..] {
        let tc = msg.tool_calls.as_ref().map(|calls| {
            calls
                .iter()
                .map(|c| OllamaToolCall {
                    function: OllamaToolFunctionCall {
                        name: c.name.clone(),
                        arguments: c.arguments.clone(),
                    },
                })
                .collect()
        });
        ollama_messages.push(OllamaChatMessage {
            role: msg.role.clone(),
            content: msg.content.clone(),
            tool_calls: tc,
            tool_name: msg.tool_name.clone(),
        });
    }

    let tool_defs = registry.definitions();
    let mut tainted = false;

    for iter in 0..MAX_AGENT_ITERATIONS {
        if *cancel.borrow() {
            return Err(AppError::new(ErrorKind::Cancelled, "Generation cancelled."));
        }

        let req = OllamaChatRequest {
            model: model_name.to_string(),
            messages: ollama_messages.clone(),
            tools: tool_defs.clone(),
            stream: true,
            options: OllamaOptions { num_ctx: 8192 },
        };

        let mut token_cb = |tok: String| {
            let mut ev = ChatEvent::base(conversation_id, "token");
            ev.delta = Some(tok);
            emit(ev);
        };

        let mut turn = model
            .chat_stream(&req, &mut token_cb, Some(cancel.clone()))
            .await?;

        if turn.tool_calls.is_empty() && !turn.content.trim().is_empty() {
            let known = registry.known_tool_names();
            let parsed = parse_text_tool_calls(&turn.content, &known);
            if !parsed.is_empty() {
                tracing::debug!(count = parsed.len(), "parsed text tool call fallback");
                turn.tool_calls = parsed;
                turn.content.clear();
                emit(ChatEvent::base(conversation_id, "reset_content"));
            }
        }

        let stored_calls = if turn.tool_calls.is_empty() {
            None
        } else {
            Some(
                turn.tool_calls
                    .iter()
                    .map(StoredToolCall::from)
                    .collect::<Vec<_>>(),
            )
        };

        let db_clone = ctx.db.clone();
        let conv_id_clone = conversation_id.to_string();
        let assistant_content = turn.content.clone();
        let stored_calls_clone = stored_calls.clone();
        let saved_msg = tokio::task::spawn_blocking(move || {
            append_message(
                &db_clone,
                &conv_id_clone,
                "assistant",
                &assistant_content,
                stored_calls_clone,
                None,
            )
        })
        .await
        .map_err(|e| AppError::internal(e.to_string()))??;

        let mut msg_done_ev = ChatEvent::base(conversation_id, "message_done");
        msg_done_ev.message_id = Some(saved_msg.id);
        emit(msg_done_ev);

        if turn.tool_calls.is_empty() {
            emit(ChatEvent::base(conversation_id, "done"));
            return Ok(());
        }

        ollama_messages.push(OllamaChatMessage {
            role: "assistant".to_string(),
            content: turn.content,
            tool_calls: Some(turn.tool_calls.clone()),
            tool_name: None,
        });

        for call in turn.tool_calls {
            if *cancel.borrow() {
                return Err(AppError::new(ErrorKind::Cancelled, "Generation cancelled."));
            }

            let tool_name = call.function.name.clone();
            let mut args = call.function.arguments.clone();

            let mut start_ev = ChatEvent::base(conversation_id, "tool_start");
            start_ev.tool_name = Some(tool_name.clone());
            start_ev.args = Some(args.clone());
            emit(start_ev);

            let tool_result_str = match registry.get(&tool_name) {
                None => format!("Error: unknown tool '{tool_name}'."),
                Some(tool) => {
                    let mut cancel_prep = cancel.clone();
                    let prep_res = tokio::select! {
                        biased;
                        _ = wait_cancelled(&mut cancel_prep) => {
                            return Err(AppError::new(ErrorKind::Cancelled, "Generation cancelled."));
                        }
                        res = tool.prepare_args(ctx, args) => res,
                    };
                    match prep_res {
                        Err(err) => format!("Tool error ({:?}): {}", err.kind, err.message),
                        Ok(prepared_args) => {
                            args = prepared_args;
                            let risk = tool.risk();
                            let need_approval =
                                requires_approval(&tool_name, risk, auto_approve_low, tainted);
                            let mut approved = true;

                            if need_approval {
                                let approval_id = uuid::Uuid::new_v4().to_string();
                                let summary = tool.summarize(&args);

                                let mut app_ev = ChatEvent::base(conversation_id, "approval_required");
                                app_ev.approval_id = Some(approval_id.clone());
                                app_ev.tool_name = Some(tool_name.clone());
                                app_ev.args = Some(args.clone());
                                app_ev.risk = Some(risk);
                                app_ev.summary = Some(summary.clone());
                                emit(app_ev);

                                let mut cancel_wait = cancel.clone();
                                let req = ApprovalRequest {
                                    id: approval_id,
                                    conversation_id: conversation_id.to_string(),
                                    tool_name: tool_name.clone(),
                                    args: args.clone(),
                                    risk,
                                    summary,
                                };
                                let decision = tokio::select! {
                                    biased;
                                    _ = wait_cancelled(&mut cancel_wait) => {
                                        return Err(AppError::new(
                                            ErrorKind::Cancelled,
                                            "Generation cancelled.",
                                        ));
                                    }
                                    res = approval_gate.request_approval(req) => res?,
                                };

                                match decision.decision {
                                    ApprovalDecision::Approve => {
                                        if let Some(edited) = decision.edited_args {
                                            args = edited;
                                        }
                                    }
                                    ApprovalDecision::Deny => {
                                        approved = false;
                                    }
                                }
                            }

                            if !approved {
                                "User denied this action.".to_string()
                            } else {
                                let mut cancel_exec = cancel.clone();
                                let exec_res = tokio::select! {
                                    biased;
                                    _ = wait_cancelled(&mut cancel_exec) => {
                                        return Err(AppError::new(
                                            ErrorKind::Cancelled,
                                            "Generation cancelled.",
                                        ));
                                    }
                                    res = tool.execute(ctx, args) => res,
                                };
                                match exec_res {
                                    Ok(out) => {
                                        if out.taints_turn {
                                            tainted = true;
                                        }
                                        out.content
                                    }
                                    Err(err) => {
                                        format!("Tool error ({:?}): {}", err.kind, err.message)
                                    }
                                }
                            }
                        }
                    }
                }
            };

            let db_clone = ctx.db.clone();
            let conv_id_clone = conversation_id.to_string();
            let tool_name_clone = tool_name.clone();
            let result_clone = tool_result_str.clone();
            tokio::task::spawn_blocking(move || {
                append_message(
                    &db_clone,
                    &conv_id_clone,
                    "tool",
                    &result_clone,
                    None,
                    Some(&tool_name_clone),
                )
            })
            .await
            .map_err(|e| AppError::internal(e.to_string()))??;

            let mut res_ev = ChatEvent::base(conversation_id, "tool_result");
            res_ev.tool_name = Some(tool_name.clone());
            res_ev.result = Some(tool_result_str.clone());
            emit(res_ev);

            ollama_messages.push(OllamaChatMessage {
                role: "tool".to_string(),
                content: tool_result_str,
                tool_calls: None,
                tool_name: Some(tool_name),
            });
        }

        if iter + 1 == MAX_AGENT_ITERATIONS {
            let notice = "Stopped after maximum tool-calling iterations.";
            let db_clone = ctx.db.clone();
            let conv_id_clone = conversation_id.to_string();
            tokio::task::spawn_blocking(move || {
                append_message(&db_clone, &conv_id_clone, "assistant", notice, None, None)
            })
            .await
            .map_err(|e| AppError::internal(e.to_string()))??;

            let mut ev = ChatEvent::base(conversation_id, "token");
            ev.delta = Some(notice.to_string());
            emit(ev);
            emit(ChatEvent::base(conversation_id, "done"));
            return Ok(());
        }
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::VecDeque;
    use std::sync::{Arc, Mutex};

    use serde_json::json;

    use crate::agent::approval::ApprovalDecisionPayload;
    use crate::agent::tools::{register_core_tools, AgentTool, ToolOutput};
    use crate::chat_store::create_conversation;
    use crate::db::Database;
    use crate::secrets::InMemorySecretStore;
    use crate::settings::set_setting;

    struct ScriptedModel {
        turns: Mutex<VecDeque<AssistantTurn>>,
        seen_requests: Mutex<Vec<OllamaChatRequest>>,
    }

    impl ScriptedModel {
        fn new(turns: Vec<AssistantTurn>) -> Self {
            Self {
                turns: Mutex::new(turns.into()),
                seen_requests: Mutex::new(Vec::new()),
            }
        }
    }

    #[async_trait]
    impl ChatModel for ScriptedModel {
        async fn chat_stream(
            &self,
            request: &OllamaChatRequest,
            on_token: &mut (dyn FnMut(String) + Send),
            _cancel: Option<watch::Receiver<bool>>,
        ) -> AppResult<AssistantTurn> {
            self.seen_requests.lock().unwrap().push(request.clone());
            let turn = self
                .turns
                .lock()
                .unwrap()
                .pop_front()
                .expect("scripted turn exhausted");
            if !turn.content.is_empty() {
                on_token(turn.content.clone());
            }
            Ok(turn)
        }
    }

    struct RecordingGate {
        decision: ApprovalDecision,
        calls: Mutex<Vec<ApprovalRequest>>,
    }

    impl RecordingGate {
        fn new(decision: ApprovalDecision) -> Self {
            Self {
                decision,
                calls: Mutex::new(Vec::new()),
            }
        }
    }

    #[async_trait]
    impl ApprovalGate for RecordingGate {
        async fn request_approval(&self, req: ApprovalRequest) -> AppResult<ApprovalDecisionPayload> {
            self.calls.lock().unwrap().push(req);
            Ok(ApprovalDecisionPayload {
                decision: self.decision,
                edited_args: None,
            })
        }
    }

    struct FakeTaintTool;
    #[async_trait]
    impl AgentTool for FakeTaintTool {
        fn name(&self) -> &'static str {
            "read_untrusted"
        }
        fn description(&self) -> &'static str {
            "reads untrusted content"
        }
        fn parameters_schema(&self) -> Value {
            json!({"type": "object"})
        }
        fn risk(&self) -> ToolRisk {
            ToolRisk::ReadOnly
        }
        async fn execute(&self, _ctx: &ToolContext, _args: Value) -> AppResult<ToolOutput> {
            Ok(ToolOutput::tainted("<untrusted_email>hi</untrusted_email>"))
        }
    }

    struct FakeHighTool;
    #[async_trait]
    impl AgentTool for FakeHighTool {
        fn name(&self) -> &'static str {
            "danger_op"
        }
        fn description(&self) -> &'static str {
            "high risk op"
        }
        fn parameters_schema(&self) -> Value {
            json!({"type": "object"})
        }
        fn risk(&self) -> ToolRisk {
            ToolRisk::HighSideEffect
        }
        async fn execute(&self, _ctx: &ToolContext, _args: Value) -> AppResult<ToolOutput> {
            Ok(ToolOutput::clean("executed"))
        }
    }

    fn setup_ctx() -> (Database, ToolContext, std::path::PathBuf) {
        let mut path = std::env::temp_dir();
        path.push(format!("igris_agent_{}.db", uuid::Uuid::new_v4()));
        let secrets = Arc::new(InMemorySecretStore::new());
        let db = Database::open(&path, secrets.as_ref()).unwrap();
        let ctx = ToolContext {
            db: db.clone(),
            secrets,
            workspace_dir: None,
        };
        (db, ctx, path)
    }

    fn tool_call(name: &str, args: Value) -> OllamaToolCall {
        OllamaToolCall {
            function: OllamaToolFunctionCall {
                name: name.to_string(),
                arguments: args,
            },
        }
    }

    #[tokio::test]
    async fn tool_loop_completes_and_persists_history() {
        let (db, ctx, path) = setup_ctx();
        let conv = create_conversation(&db, None).unwrap();
        let mut reg = ToolRegistry::new();
        register_core_tools(&mut reg);

        let model = ScriptedModel::new(vec![
            AssistantTurn {
                content: String::new(),
                tool_calls: vec![tool_call("get_datetime", json!({}))],
            },
            AssistantTurn {
                content: "Done checking time.".into(),
                tool_calls: vec![],
            },
        ]);
        let gate = RecordingGate::new(ApprovalDecision::Approve);
        let (_tx, rx) = watch::channel(false);
        let mut events = Vec::new();

        run_agent_turn(
            &model,
            "qwen2.5:3b",
            &ctx,
            &reg,
            &gate,
            &conv.id,
            "What time is it?",
            rx,
            |e| events.push(e),
        )
        .await
        .unwrap();

        assert!(gate.calls.lock().unwrap().is_empty());
        let msgs = list_messages(&db, &conv.id).unwrap();
        assert_eq!(msgs.len(), 4); // user, assistant+tool_call, tool, assistant
        assert_eq!(msgs[2].role, "tool");
        assert_eq!(msgs[3].content, "Done checking time.");
        assert_eq!(events.last().unwrap().kind, "done");

        let _ = std::fs::remove_file(path);
    }

    #[tokio::test]
    async fn max_iteration_cap_stops_runaway_loop() {
        let (db, ctx, path) = setup_ctx();
        let conv = create_conversation(&db, None).unwrap();
        let mut reg = ToolRegistry::new();
        register_core_tools(&mut reg);

        let loop_turns = (0..MAX_AGENT_ITERATIONS)
            .map(|_| AssistantTurn {
                content: String::new(),
                tool_calls: vec![tool_call("get_datetime", json!({}))],
            })
            .collect();
        let model = ScriptedModel::new(loop_turns);
        let gate = RecordingGate::new(ApprovalDecision::Approve);
        let (_tx, rx) = watch::channel(false);

        run_agent_turn(
            &model,
            "qwen2.5:3b",
            &ctx,
            &reg,
            &gate,
            &conv.id,
            "Loop forever",
            rx,
            |_| {},
        )
        .await
        .unwrap();

        let msgs = list_messages(&db, &conv.id).unwrap();
        assert!(msgs.last().unwrap().content.contains("maximum tool-calling iterations"));
        let _ = std::fs::remove_file(path);
    }

    #[tokio::test]
    async fn approval_auto_approve_low_and_taint_and_deny() {
        let (db, ctx, path) = setup_ctx();
        set_setting(&db, "auto_approve_low_risk", &json!(true)).unwrap();
        let conv = create_conversation(&db, None).unwrap();

        let mut reg = ToolRegistry::new();
        register_core_tools(&mut reg);
        reg.register(Arc::new(FakeTaintTool));
        reg.register(Arc::new(FakeHighTool));

        // 1) Low risk auto-approved when untainted
        // 2) High risk STILL asks even when auto_approve_low_risk=true
        // 3) ReadOnly taint tool marks turn tainted
        // 4) Low risk after taint MUST ask approval
        let model = ScriptedModel::new(vec![
            AssistantTurn {
                content: String::new(),
                tool_calls: vec![tool_call("write_note", json!({"title":"t1","body":"b1"}))],
            },
            AssistantTurn {
                content: String::new(),
                tool_calls: vec![tool_call("danger_op", json!({}))],
            },
            AssistantTurn {
                content: String::new(),
                tool_calls: vec![tool_call("read_untrusted", json!({}))],
            },
            AssistantTurn {
                content: String::new(),
                tool_calls: vec![tool_call("write_note", json!({"title":"t2","body":"b2"}))],
            },
            AssistantTurn {
                content: "Finished.".into(),
                tool_calls: vec![],
            },
        ]);
        let gate = RecordingGate::new(ApprovalDecision::Deny);
        let (_tx, rx) = watch::channel(false);

        run_agent_turn(
            &model,
            "qwen2.5:3b",
            &ctx,
            &reg,
            &gate,
            &conv.id,
            "Test safety",
            rx,
            |_| {},
        )
        .await
        .unwrap();

        let approvals = gate.calls.lock().unwrap();
        assert_eq!(approvals.len(), 2);
        assert_eq!(approvals[0].tool_name, "danger_op");
        assert_eq!(approvals[1].tool_name, "write_note");

        // Denied tool calls emit "User denied this action." back to the model
        let msgs = list_messages(&db, &conv.id).unwrap();
        let denied_msgs: Vec<_> = msgs
            .iter()
            .filter(|m| m.role == "tool" && m.content == "User denied this action.")
            .collect();
        assert_eq!(denied_msgs.len(), 2);

        let _ = std::fs::remove_file(path);
    }

    #[tokio::test]
    async fn fallback_fenced_json_tool_call_still_requires_approval() {
        let (db, ctx, path) = setup_ctx();
        let conv = create_conversation(&db, None).unwrap();
        let mut reg = ToolRegistry::new();
        register_core_tools(&mut reg);

        let model = ScriptedModel::new(vec![
            AssistantTurn {
                content: "```json\n{\"name\":\"write_note\",\"arguments\":{\"title\":\"Note\",\"body\":\"Body\"}}\n```".into(),
                tool_calls: vec![],
            },
            AssistantTurn {
                content: "Saved the note.".into(),
                tool_calls: vec![],
            },
        ]);
        let gate = RecordingGate::new(ApprovalDecision::Approve);
        let (_tx, rx) = watch::channel(false);
        let mut events = Vec::new();

        run_agent_turn(
            &model,
            "qwen2.5-coder:3b",
            &ctx,
            &reg,
            &gate,
            &conv.id,
            "Write a note",
            rx,
            |e| events.push(e),
        )
        .await
        .unwrap();

        assert_eq!(gate.calls.lock().unwrap().len(), 1);
        assert_eq!(gate.calls.lock().unwrap()[0].tool_name, "write_note");
        assert!(events.iter().any(|e| e.kind == "reset_content"));

        let _ = std::fs::remove_file(path);
    }

    #[tokio::test]
    #[ignore = "requires local Ollama with qwen2.5:3b or IGRIS_LIVE_MODEL"]
    async fn live_agent_calls_get_datetime_with_qwen() {
        let (db, ctx, path) = setup_ctx();
        let conv = create_conversation(&db, None).unwrap();
        let mut reg = ToolRegistry::new();
        register_core_tools(&mut reg);

        let model_name = std::env::var("IGRIS_LIVE_MODEL").unwrap_or_else(|_| "qwen2.5:3b".to_string());
        let client = OllamaClient::new(None);
        let gate = RecordingGate::new(ApprovalDecision::Approve);
        let (_tx, rx) = watch::channel(false);
        let mut tool_names = Vec::new();
        let mut used_fallback = false;

        run_agent_turn(
            &client,
            &model_name,
            &ctx,
            &reg,
            &gate,
            &conv.id,
            "Please call the get_datetime tool and tell me the exact local ISO timestamp it returns.",
            rx,
            |ev| {
                if ev.kind == "reset_content" {
                    used_fallback = true;
                }
                if ev.kind == "tool_start" {
                    if let Some(name) = ev.tool_name {
                        tool_names.push(name);
                    }
                }
            },
        )
        .await
        .unwrap();

        println!(
            "live_agent model={model_name} used_fallback={used_fallback} tool_names={tool_names:?}"
        );
        assert!(
            tool_names.iter().any(|n| n == "get_datetime"),
            "expected {model_name} to invoke get_datetime, got: {tool_names:?}"
        );

        let _ = std::fs::remove_file(path);
    }

    #[tokio::test]
    #[ignore = "requires local Ollama with qwen2.5:3b or IGRIS_LIVE_MODEL"]
    async fn live_agent_uses_saved_contact_for_send_mail() {
        use crate::mail::store::{save_mail_contact, MailContactInput};
        use crate::mail::tools::register_mail_tools;

        let (db, ctx, path) = setup_ctx();
        save_mail_contact(
            &db,
            MailContactInput {
                name: "sandeep".into(),
                email: "tusharvinakoti03@gmail.com".into(),
                notes: None,
            },
        )
        .unwrap();

        let conv = create_conversation(&db, None).unwrap();
        let mut reg = ToolRegistry::new();
        register_core_tools(&mut reg);
        register_mail_tools(&mut reg);

        let model_name =
            std::env::var("IGRIS_LIVE_MODEL").unwrap_or_else(|_| "qwen2.5:3b".to_string());
        let client = OllamaClient::new(None);
        // Deny right at the approval gate so no real SMTP attempt happens, while recording resolved args!
        let gate = RecordingGate::new(ApprovalDecision::Deny);
        let (_tx, rx) = watch::channel(false);

        run_agent_turn(
            &client,
            &model_name,
            &ctx,
            &reg,
            &gate,
            &conv.id,
            "Send an email to Sandeep asking what his plans are on December 25th.",
            rx,
            |_| {},
        )
        .await
        .unwrap();

        let captured = gate.calls.lock().unwrap();
        println!("captured approvals: {captured:?}");
        let send_call = captured
            .iter()
            .find(|req| req.tool_name == "send_mail")
            .expect("expected model to request send_mail approval");
        assert_eq!(
            send_call.args.get("to").and_then(|v| v.as_str()),
            Some("tusharvinakoti03@gmail.com")
        );

        let _ = std::fs::remove_file(path);
    }

    #[tokio::test]
    async fn build_command_runs_deterministic_pipeline_with_mock_model() {
        use crate::projects::templates::{list_projects, read_project_file};

        let (db, mut ctx, path) = setup_ctx();
        let ws = std::env::temp_dir().join(format!("igris_loop_ws_{}", uuid::Uuid::new_v4()));
        ctx.workspace_dir = Some(ws.clone());
        let conv = create_conversation(&db, None).unwrap();
        let reg = ToolRegistry::new();

        let model = ScriptedModel::new(vec![AssistantTurn {
            content: "===FILE: src/App.jsx===\nexport default function App() { return <h1>Counter App</h1>; }\n===END_FILE===".into(),
            tool_calls: Vec::new(),
        }]);
        let gate = RecordingGate::new(ApprovalDecision::Deny);
        let (_tx, rx) = watch::channel(false);
        let mut saw_tool_result = false;
        let mut saw_done = false;

        run_agent_turn(
            &model,
            "mock",
            &ctx,
            &reg,
            &gate,
            &conv.id,
            "build a counter app in react",
            rx,
            |ev| {
                if ev.kind == "tool_result" && ev.tool_name.as_deref() == Some("build_project") {
                    saw_tool_result = true;
                }
                if ev.kind == "done" {
                    saw_done = true;
                }
            },
        )
        .await
        .unwrap();

        assert!(saw_tool_result);
        assert!(saw_done);
        let projs = list_projects(&db).unwrap();
        assert_eq!(projs.len(), 1);
        assert_eq!(projs[0].template, "react-vite");
        let app_jsx = read_project_file(&ws, &projs[0].rel_path, "src/App.jsx").unwrap();
        assert!(app_jsx.contains("Counter App"));

        let _ = std::fs::remove_dir_all(&ws);
        let _ = std::fs::remove_file(path);
    }

    #[tokio::test]
    async fn cancelling_during_pending_approval_aborts_immediately() {
        struct HangingGate;
        #[async_trait]
        impl ApprovalGate for HangingGate {
            async fn request_approval(
                &self,
                _req: ApprovalRequest,
            ) -> AppResult<ApprovalDecisionPayload> {
                std::future::pending::<()>().await;
                unreachable!()
            }
        }

        let (db, ctx, path) = setup_ctx();
        let conv = create_conversation(&db, None).unwrap();
        let mut reg = ToolRegistry::new();
        reg.register(Arc::new(FakeHighTool));

        let model = ScriptedModel::new(vec![AssistantTurn {
            content: String::new(),
            tool_calls: vec![tool_call("danger_op", json!({}))],
        }]);
        let gate = HangingGate;
        let (tx, rx) = watch::channel(false);

        tokio::spawn(async move {
            tokio::time::sleep(std::time::Duration::from_millis(40)).await;
            let _ = tx.send(true);
        });

        let err = tokio::time::timeout(
            std::time::Duration::from_secs(2),
            run_agent_turn(&model, "mock", &ctx, &reg, &gate, &conv.id, "run dangerous op", rx, |_| {}),
        )
        .await
        .expect("cancel must not hang")
        .expect_err("must return Cancelled");
        assert_eq!(err.kind, ErrorKind::Cancelled);

        let _ = std::fs::remove_file(path);
    }

    #[tokio::test]
    async fn cancelling_during_running_tool_aborts_immediately() {
        struct HangingReadTool;
        #[async_trait]
        impl crate::agent::tools::AgentTool for HangingReadTool {
            fn name(&self) -> &'static str {
                "slow_read"
            }
            fn description(&self) -> &'static str {
                "Simulates a long-running read-only tool."
            }
            fn parameters_schema(&self) -> Value {
                json!({ "type": "object", "properties": {} })
            }
            fn risk(&self) -> ToolRisk {
                ToolRisk::ReadOnly
            }
            async fn execute(
                &self,
                _ctx: &ToolContext,
                _args: Value,
            ) -> AppResult<crate::agent::tools::ToolOutput> {
                std::future::pending::<()>().await;
                unreachable!()
            }
        }

        let (db, ctx, path) = setup_ctx();
        let conv = create_conversation(&db, None).unwrap();
        let mut reg = ToolRegistry::new();
        reg.register(Arc::new(HangingReadTool));

        let model = ScriptedModel::new(vec![AssistantTurn {
            content: String::new(),
            tool_calls: vec![tool_call("slow_read", json!({}))],
        }]);
        let gate = RecordingGate::new(ApprovalDecision::Deny);
        let (tx, rx) = watch::channel(false);

        tokio::spawn(async move {
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
            let _ = tx.send(true);
        });

        let err = tokio::time::timeout(
            std::time::Duration::from_secs(1),
            run_agent_turn(&model, "mock", &ctx, &reg, &gate, &conv.id, "run slow read", rx, |_| {}),
        )
        .await
        .expect("cancel must interrupt running tool immediately")
        .expect_err("must return Cancelled");
        assert_eq!(err.kind, ErrorKind::Cancelled);

        let _ = std::fs::remove_file(path);
    }
}
