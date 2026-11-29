use std::sync::Arc;

use async_trait::async_trait;
use serde_json::{json, Value};

use crate::agent::approval::ToolRisk;
use crate::agent::tools::{AgentTool, ToolContext, ToolOutput, ToolRegistry};
use crate::error::{AppError, AppResult};
use crate::mail::smtp::send_smtp_message;
use crate::mail::store::{
    get_mail_account, get_thread_messages, list_mail_accounts, list_mail_contacts,
    list_mail_messages, mail_secret_user, read_mail_detail, record_local_sent_message,
    resolve_recipient_or_contact, save_mail_contact, save_mail_draft, wrap_untrusted_email,
    MailContactInput, SendMailInput,
};
use crate::secrets::KEYRING_SERVICE;

pub fn register_mail_tools(registry: &mut ToolRegistry) {
    registry.register(Arc::new(SearchMailTool));
    registry.register(Arc::new(ReadMailTool));
    registry.register(Arc::new(SummarizeThreadTool));
    registry.register(Arc::new(ListContactsTool));
    registry.register(Arc::new(SaveContactTool));
    registry.register(Arc::new(SendMailTool));
    registry.register(Arc::new(DraftReplyTool));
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
                "folder": { "type": "string", "description": "Optional folder filter: INBOX, SENT, or SPAM (defaults to INBOX and SENT, excluding SPAM)" },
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
        let folder = args
            .get("folder")
            .and_then(|v| v.as_str())
            .map(|s| s.to_string());
        let limit = args.get("limit").and_then(|v| v.as_u64()).unwrap_or(10) as usize;
        let db = ctx.db.clone();
        let msgs = tokio::task::spawn_blocking(move || {
            let q = if query.is_empty() {
                None
            } else {
                Some(query.as_str())
            };
            list_mail_messages(&db, None, folder.as_deref(), q, limit)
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
        "Save a local reply draft to an EXISTING received email by its message id. Do NOT use this to send a new email—use send_mail instead."
    }
    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "required": ["id", "body"],
            "properties": {
                "id": { "type": "string", "description": "Existing received message id from search_mail/read_mail" },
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
    async fn prepare_args(&self, ctx: &ToolContext, args: Value) -> AppResult<Value> {
        let id = args
            .get("id")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| {
                AppError::validation(
                    "draft_reply requires an existing email message 'id'. To compose and send a new email, call send_mail(to, subject, body) instead.",
                )
            })?
            .to_string();
        let db = ctx.db.clone();
        let id_c = id.clone();
        let exists = tokio::task::spawn_blocking(move || read_mail_detail(&db, &id_c).is_ok())
            .await
            .map_err(|e| AppError::internal(e.to_string()))?;
        if !exists {
            return Err(AppError::validation(format!(
                "No cached email with id '{id}'. To send a new email, call send_mail(to, subject, body) instead."
            )));
        }
        Ok(args)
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

struct ListContactsTool;

#[async_trait]
impl AgentTool for ListContactsTool {
    fn name(&self) -> &'static str {
        "list_contacts"
    }
    fn description(&self) -> &'static str {
        "List or search saved email contacts (names and email addresses)."
    }
    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "query": { "type": "string", "description": "Optional name or email search text" }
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
            .map(|s| s.to_string());
        let db = ctx.db.clone();
        let contacts =
            tokio::task::spawn_blocking(move || list_mail_contacts(&db, query.as_deref()))
                .await
                .map_err(|e| AppError::internal(e.to_string()))??;
        Ok(ToolOutput::clean(serde_json::to_string(&contacts)?))
    }
}

struct SaveContactTool;

#[async_trait]
impl AgentTool for SaveContactTool {
    fn name(&self) -> &'static str {
        "save_contact"
    }
    fn description(&self) -> &'static str {
        "Save or update an email contact (name and email address) for quick emailing by name."
    }
    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "required": ["name", "email"],
            "properties": {
                "name": { "type": "string" },
                "email": { "type": "string" },
                "notes": { "type": "string" }
            }
        })
    }
    fn risk(&self) -> ToolRisk {
        ToolRisk::LowSideEffect
    }
    fn summarize(&self, args: &Value) -> String {
        let name = args.get("name").and_then(|v| v.as_str()).unwrap_or("");
        let email = args.get("email").and_then(|v| v.as_str()).unwrap_or("");
        format!("Save contact {name} <{email}>")
    }
    async fn execute(&self, ctx: &ToolContext, args: Value) -> AppResult<ToolOutput> {
        let name = args
            .get("name")
            .and_then(|v| v.as_str())
            .ok_or_else(|| AppError::validation("Missing 'name'"))?
            .to_string();
        let email = args
            .get("email")
            .and_then(|v| v.as_str())
            .ok_or_else(|| AppError::validation("Missing 'email'"))?
            .to_string();
        let notes = args
            .get("notes")
            .and_then(|v| v.as_str())
            .map(|s| s.to_string());
        let db = ctx.db.clone();
        let saved = tokio::task::spawn_blocking(move || {
            let contact = save_mail_contact(&db, MailContactInput { name, email, notes })?;
            let _ = db.checkpoint();
            Ok::<_, AppError>(contact)
        })
        .await
        .map_err(|e| AppError::internal(e.to_string()))??;
        Ok(ToolOutput::clean(serde_json::to_string(&saved)?))
    }
}

struct SendMailTool;

#[async_trait]
impl AgentTool for SendMailTool {
    fn name(&self) -> &'static str {
        "send_mail"
    }
    fn description(&self) -> &'static str {
        "Compose and send a new email via SMTP. Use this whenever the user asks to email or send an email to someone. Pass the recipient's saved email address or contact name in 'to', along with 'subject' and 'body'. Always requires user approval."
    }
    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "required": ["to", "subject", "body"],
            "properties": {
                "to": { "type": "string", "description": "Recipient email address or saved contact name" },
                "cc": { "type": "string", "description": "Optional CC email address or saved contact name" },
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
        if let Some(name) = args.get("recipient_name").and_then(|v| v.as_str()) {
            format!("Send email to {name} <{to}>: \"{subject}\"")
        } else {
            format!("Send email to {to}: \"{subject}\"")
        }
    }
    async fn prepare_args(&self, ctx: &ToolContext, args: Value) -> AppResult<Value> {
        let mut obj = args
            .as_object()
            .cloned()
            .ok_or_else(|| AppError::validation("Tool arguments must be a JSON object."))?;
        let raw_to = obj
            .get("to")
            .and_then(|v| v.as_str())
            .ok_or_else(|| AppError::validation("Missing 'to'"))?
            .to_string();
        let raw_cc = obj
            .get("cc")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|s| s.to_string());

        let db = ctx.db.clone();
        let (resolved_to, resolved_cc) = tokio::task::spawn_blocking(move || {
            let to_res = resolve_recipient_or_contact(&db, &raw_to)?;
            let cc_res = match raw_cc {
                Some(cc) => Some(resolve_recipient_or_contact(&db, &cc)?),
                None => None,
            };
            Ok::<_, AppError>((to_res, cc_res))
        })
        .await
        .map_err(|e| AppError::internal(e.to_string()))??;

        obj.insert("to".into(), json!(resolved_to.email));
        if let Some(name) = resolved_to.display_name {
            obj.insert("recipient_name".into(), json!(name));
        }
        if let Some(cc_r) = resolved_cc {
            obj.insert("cc".into(), json!(cc_r.email));
        }
        Ok(Value::Object(obj))
    }
    async fn execute(&self, ctx: &ToolContext, args: Value) -> AppResult<ToolOutput> {
        let raw_to = args
            .get("to")
            .and_then(|v| v.as_str())
            .ok_or_else(|| AppError::validation("Missing 'to'"))?
            .to_string();
        let raw_cc = args
            .get("cc")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|s| s.to_string());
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
        let (account, to, cc) = tokio::task::spawn_blocking(move || {
            let to_res = resolve_recipient_or_contact(&db, &raw_to)?.email;
            let cc_res = match raw_cc {
                Some(c) => Some(resolve_recipient_or_contact(&db, &c)?.email),
                None => None,
            };
            let acc = match account_id_opt {
                Some(id) => get_mail_account(&db, &id)?,
                None => list_mail_accounts(&db)?
                    .into_iter()
                    .next()
                    .ok_or_else(|| AppError::not_found("No mail account configured."))?,
            };
            Ok::<_, AppError>((acc, to_res, cc_res))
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
            cc,
            subject,
            body,
            in_reply_to,
        };
        send_smtp_message(&account, &password, &input).await?;
        let db_sent = ctx.db.clone();
        let _ = tokio::task::spawn_blocking(move || {
            let _ = record_local_sent_message(&db_sent, &account, &input);
            let _ = db_sent.checkpoint();
        })
        .await;
        Ok(ToolOutput::clean(json!({"sent": true}).to_string()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::Database;
    use crate::secrets::InMemorySecretStore;

    #[tokio::test]
    async fn send_mail_prepare_args_resolves_contact_name() {
        let path =
            std::env::temp_dir().join(format!("igris_mail_tool_{}.db", uuid::Uuid::new_v4()));
        let secrets = Arc::new(InMemorySecretStore::new());
        let db = Database::open(&path, secrets.as_ref()).expect("open db");
        save_mail_contact(
            &db,
            MailContactInput {
                name: "Mom".into(),
                email: "mom@example.com".into(),
                notes: None,
            },
        )
        .unwrap();

        let ctx = ToolContext {
            db,
            secrets,
            workspace_dir: None,
        };
        let tool = SendMailTool;
        let prepared = tool
            .prepare_args(
                &ctx,
                json!({
                    "to": "Mom",
                    "subject": "Dinner",
                    "body": "See you at 7pm!"
                }),
            )
            .await
            .expect("prepare args");
        assert_eq!(prepared["to"], "mom@example.com");
        assert_eq!(prepared["recipient_name"], "Mom");
        assert_eq!(
            tool.summarize(&prepared),
            "Send email to Mom <mom@example.com>: \"Dinner\""
        );

        let _ = std::fs::remove_file(path);
    }
}
