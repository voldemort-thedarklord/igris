use std::sync::Arc;

use async_trait::async_trait;
use serde_json::{json, Value};

use crate::agent::approval::ToolRisk;
use crate::agent::tools::{AgentTool, ToolContext, ToolOutput, ToolRegistry};
use crate::error::{AppError, AppResult};
use crate::mail::smtp::send_smtp_message;
use crate::mail::store::{
    get_mail_account, get_thread_messages, list_mail_accounts, list_mail_messages,
    mail_secret_user, read_mail_detail, save_mail_draft, wrap_untrusted_email, SendMailInput,
};
use crate::secrets::KEYRING_SERVICE;

pub fn register_mail_tools(registry: &mut ToolRegistry) {
    registry.register(Arc::new(SearchMailTool));
    registry.register(Arc::new(ReadMailTool));
    registry.register(Arc::new(SummarizeThreadTool));
    registry.register(Arc::new(DraftReplyTool));
    registry.register(Arc::new(SendMailTool));
}

struct SearchMailTool;

#[async_trait]
impl AgentTool for SearchMailTool {
    fn name(&self) -> &'static str {
        "search_mail"
    }
    fn description(&self) -> &'static str {
        "Search cached emails by keyword across subject, sender, and body."
    }
    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "query": { "type": "string" },
                "limit": { "type": "integer" }
            }
        })
    }
    fn risk(&self) -> ToolRisk {
        ToolRisk::ReadOnly
    }
    async fn execute(&self, ctx: &ToolContext, args: Value) -> AppResult<ToolOutput> {
        let query = args
            .get("query")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        let limit = args.get("limit").and_then(|v| v.as_u64()).unwrap_or(10) as usize;
        let db = ctx.db.clone();
        let msgs = tokio::task::spawn_blocking(move || {
            let q = if query.is_empty() {
                None
            } else {
                Some(query.as_str())
            };
            list_mail_messages(&db, None, q, limit)
        })
        .await
        .map_err(|e| AppError::internal(e.to_string()))??;

        let wrapped: Vec<Value> = msgs
            .into_iter()
            .map(|m| {
                json!({
                    "id": m.id,
                    "content": wrap_untrusted_email(&m.from_addr, &m.subject, m.date_ts, &m.snippet)
                })
            })
            .collect();

        Ok(ToolOutput::tainted(serde_json::to_string(&wrapped)?))
    }
}

struct ReadMailTool;

#[async_trait]
impl AgentTool for ReadMailTool {
    fn name(&self) -> &'static str {
        "read_mail"
    }
    fn description(&self) -> &'static str {
        "Read the full text of a cached email message by id."
    }
    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "required": ["id"],
            "properties": {
                "id": { "type": "string" }
            }
        })
    }
    fn risk(&self) -> ToolRisk {
        ToolRisk::ReadOnly
    }
    async fn execute(&self, ctx: &ToolContext, args: Value) -> AppResult<ToolOutput> {
        let id = args
            .get("id")
            .and_then(|v| v.as_str())
            .ok_or_else(|| AppError::validation("Missing 'id'"))?
            .to_string();
        let db = ctx.db.clone();
        let detail = tokio::task::spawn_blocking(move || read_mail_detail(&db, &id))
            .await
            .map_err(|e| AppError::internal(e.to_string()))??;

        let wrapped = wrap_untrusted_email(
            &detail.from_addr,
            &detail.subject,
            detail.date_ts,
            &detail.body_text,
        );
        Ok(ToolOutput::tainted(
            json!({
                "id": detail.id,
                "account_id": detail.account_id,
                "to": detail.to_addrs,
                "message_id": detail.message_id,
                "content": wrapped
            })
            .to_string(),
        ))
    }
}

struct SummarizeThreadTool;

#[async_trait]
impl AgentTool for SummarizeThreadTool {
    fn name(&self) -> &'static str {
        "summarize_thread"
    }
    fn description(&self) -> &'static str {
        "Fetch all emails belonging to the same thread as a given message id for summarization."
    }
    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "required": ["id"],
            "properties": {
                "id": { "type": "string" }
            }
        })
    }
    fn risk(&self) -> ToolRisk {
        ToolRisk::ReadOnly
    }
    async fn execute(&self, ctx: &ToolContext, args: Value) -> AppResult<ToolOutput> {
        let id = args
            .get("id")
            .and_then(|v| v.as_str())
            .ok_or_else(|| AppError::validation("Missing 'id'"))?
            .to_string();
        let db = ctx.db.clone();
        let thread = tokio::task::spawn_blocking(move || get_thread_messages(&db, &id))
            .await
            .map_err(|e| AppError::internal(e.to_string()))??;

        let items: Vec<Value> = thread
            .into_iter()
            .map(|m| {
                json!({
                    "id": m.id,
                    "content": wrap_untrusted_email(&m.from_addr, &m.subject, m.date_ts, &m.body_text)
                })
            })
            .collect();

        Ok(ToolOutput::tainted(serde_json::to_string(&items)?))
    }
}

struct DraftReplyTool;

#[async_trait]
impl AgentTool for DraftReplyTool {
    fn name(&self) -> &'static str {
        "draft_reply"
    }
    fn description(&self) -> &'static str {
        "Save a local reply draft for an email message without sending it."
    }
    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "required": ["id", "body"],
            "properties": {
                "id": { "type": "string" },
                "body": { "type": "string" }
            }
        })
    }
    fn risk(&self) -> ToolRisk {
        ToolRisk::LowSideEffect
    }
    fn summarize(&self, args: &Value) -> String {
        let id = args.get("id").and_then(|v| v.as_str()).unwrap_or("");
        format!("Save reply draft for message {id}")
    }
    async fn execute(&self, ctx: &ToolContext, args: Value) -> AppResult<ToolOutput> {
        let id = args
            .get("id")
            .and_then(|v| v.as_str())
            .ok_or_else(|| AppError::validation("Missing 'id'"))?
            .to_string();
        let body = args
            .get("body")
            .and_then(|v| v.as_str())
            .ok_or_else(|| AppError::validation("Missing 'body'"))?
            .to_string();
        let db = ctx.db.clone();
        let draft = tokio::task::spawn_blocking(move || {
            let orig = read_mail_detail(&db, &id)?;
            let subject = if orig.subject.to_ascii_lowercase().starts_with("re:") {
                orig.subject.clone()
            } else {
                format!("Re: {}", orig.subject)
            };
            save_mail_draft(
                &db,
                &orig.account_id,
                &orig.from_addr,
                "",
                &subject,
                &body,
                orig.message_id.as_deref(),
            )
        })
        .await
        .map_err(|e| AppError::internal(e.to_string()))??;
        Ok(ToolOutput::clean(serde_json::to_string(&draft)?))
    }
}

struct SendMailTool;

#[async_trait]
impl AgentTool for SendMailTool {
    fn name(&self) -> &'static str {
        "send_mail"
    }
    fn description(&self) -> &'static str {
        "Send an email via the user's configured SMTP account. Always requires user approval."
    }
    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "required": ["to", "subject", "body"],
            "properties": {
                "to": { "type": "string" },
                "subject": { "type": "string" },
                "body": { "type": "string" },
                "account_id": { "type": "string" },
                "in_reply_to": { "type": "string" }
            }
        })
    }
    fn risk(&self) -> ToolRisk {
        ToolRisk::HighSideEffect
    }
    fn summarize(&self, args: &Value) -> String {
        let to = args.get("to").and_then(|v| v.as_str()).unwrap_or("");
        let subject = args.get("subject").and_then(|v| v.as_str()).unwrap_or("");
        format!("Send email to {to}: \"{subject}\"")
    }
    async fn execute(&self, ctx: &ToolContext, args: Value) -> AppResult<ToolOutput> {
        let to = args
            .get("to")
            .and_then(|v| v.as_str())
            .ok_or_else(|| AppError::validation("Missing 'to'"))?
            .to_string();
        let subject = args
            .get("subject")
            .and_then(|v| v.as_str())
            .ok_or_else(|| AppError::validation("Missing 'subject'"))?
            .to_string();
        let body = args
            .get("body")
            .and_then(|v| v.as_str())
            .ok_or_else(|| AppError::validation("Missing 'body'"))?
            .to_string();
        let account_id_opt = args
            .get("account_id")
            .and_then(|v| v.as_str())
            .map(|s| s.to_string());
        let in_reply_to = args
            .get("in_reply_to")
            .and_then(|v| v.as_str())
            .map(|s| s.to_string());

        let db = ctx.db.clone();
        let account = tokio::task::spawn_blocking(move || match account_id_opt {
            Some(id) => get_mail_account(&db, &id),
            None => list_mail_accounts(&db)?
                .into_iter()
                .next()
                .ok_or_else(|| AppError::not_found("No mail account configured.")),
        })
        .await
        .map_err(|e| AppError::internal(e.to_string()))??;

        let password = ctx
            .secrets
            .get_secret(KEYRING_SERVICE, &mail_secret_user(&account.id))?
            .ok_or_else(|| AppError::secret("Mail password missing from OS keyring."))?;

        let input = SendMailInput {
            account_id: account.id.clone(),
            to,
            cc: None,
            subject,
            body,
            in_reply_to,
        };
        send_smtp_message(&account, &password, &input).await?;
        Ok(ToolOutput::clean(json!({"sent": true}).to_string()))
    }
}
