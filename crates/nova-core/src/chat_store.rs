use chrono::Utc;
use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::db::Database;
use crate::error::{AppError, AppResult};
use crate::ollama::types::OllamaToolCall;

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct Conversation {
    pub id: String,
    pub title: String,
    #[ts(type = "number")]
    pub created_at: i64,
    #[ts(type = "number")]
    pub updated_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct StoredToolCall {
    pub name: String,
    pub arguments: serde_json::Value,
}

impl From<&OllamaToolCall> for StoredToolCall {
    fn from(tc: &OllamaToolCall) -> Self {
        Self {
            name: tc.function.name.clone(),
            arguments: tc.function.arguments.clone(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ChatMessage {
    pub id: String,
    pub conversation_id: String,
    #[ts(type = "number")]
    pub seq: i64,
    pub role: String,
    pub content: String,
    pub tool_calls: Option<Vec<StoredToolCall>>,
    pub tool_name: Option<String>,
    #[ts(type = "number")]
    pub created_at: i64,
}

pub fn auto_title_from_text(text: &str) -> String {
    let collapsed = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if collapsed.is_empty() {
        return "New Chat".to_string();
    }
    let mut out = String::new();
    for (idx, ch) in collapsed.chars().enumerate() {
        if idx >= 57 {
            out.push_str("...");
            break;
        }
        out.push(ch);
    }
    out
}

pub fn create_conversation(db: &Database, title: Option<&str>) -> AppResult<Conversation> {
    let now = Utc::now().timestamp();
    let conv = Conversation {
        id: uuid::Uuid::new_v4().to_string(),
        title: title
            .map(|s| s.trim())
            .filter(|s| !s.is_empty())
            .unwrap_or("New Chat")
            .to_string(),
        created_at: now,
        updated_at: now,
    };
    db.with_conn(|conn| {
        conn.execute(
            "INSERT INTO conversations (id, title, created_at, updated_at) VALUES (?1, ?2, ?3, ?4)",
            rusqlite::params![conv.id, conv.title, conv.created_at, conv.updated_at],
        )?;
        Ok(())
    })?;
    Ok(conv)
}

pub fn list_conversations(db: &Database) -> AppResult<Vec<Conversation>> {
    db.with_conn(|conn| {
        let mut stmt = conn.prepare(
            "SELECT id, title, created_at, updated_at FROM conversations ORDER BY updated_at DESC",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok(Conversation {
                id: r.get(0)?,
                title: r.get(1)?,
                created_at: r.get(2)?,
                updated_at: r.get(3)?,
            })
        })?;
        rows.collect::<Result<Vec<_>, _>>().map_err(AppError::from)
    })
}

pub fn delete_conversation(db: &Database, id: &str) -> AppResult<()> {
    db.with_conn(|conn| {
        conn.execute(
            "DELETE FROM conversations WHERE id = ?1",
            rusqlite::params![id],
        )?;
        Ok(())
    })
}

pub fn update_conversation_title(db: &Database, id: &str, title: &str) -> AppResult<()> {
    let now = Utc::now().timestamp();
    db.with_conn(|conn| {
        conn.execute(
            "UPDATE conversations SET title = ?1, updated_at = ?2 WHERE id = ?3",
            rusqlite::params![title, now, id],
        )?;
        Ok(())
    })
}

pub fn list_messages(db: &Database, conversation_id: &str) -> AppResult<Vec<ChatMessage>> {
    db.with_conn(|conn| {
        let mut stmt = conn.prepare(
            "SELECT id, conversation_id, seq, role, content, tool_calls, tool_name, created_at
             FROM messages
             WHERE conversation_id = ?1
             ORDER BY seq ASC",
        )?;
        let rows = stmt.query_map(rusqlite::params![conversation_id], |r| {
            let tc_raw: Option<String> = r.get(5)?;
            let tool_calls = tc_raw
                .and_then(|s| serde_json::from_str::<Vec<StoredToolCall>>(&s).ok());
            Ok(ChatMessage {
                id: r.get(0)?,
                conversation_id: r.get(1)?,
                seq: r.get(2)?,
                role: r.get(3)?,
                content: r.get(4)?,
                tool_calls,
                tool_name: r.get(6)?,
                created_at: r.get(7)?,
            })
        })?;
        rows.collect::<Result<Vec<_>, _>>().map_err(AppError::from)
    })
}

pub fn append_message(
    db: &Database,
    conversation_id: &str,
    role: &str,
    content: &str,
    tool_calls: Option<Vec<StoredToolCall>>,
    tool_name: Option<&str>,
) -> AppResult<ChatMessage> {
    let now = Utc::now().timestamp();
    db.with_conn_mut(|conn| {
        let tx = conn.transaction()?;
        let next_seq: i64 = tx.query_row(
            "SELECT COALESCE(MAX(seq), 0) + 1 FROM messages WHERE conversation_id = ?1",
            rusqlite::params![conversation_id],
            |r| r.get(0),
        )?;

        let msg = ChatMessage {
            id: uuid::Uuid::new_v4().to_string(),
            conversation_id: conversation_id.to_string(),
            seq: next_seq,
            role: role.to_string(),
            content: content.to_string(),
            tool_calls: tool_calls.clone(),
            tool_name: tool_name.map(|s| s.to_string()),
            created_at: now,
        };

        let tc_json = tool_calls
            .as_ref()
            .map(serde_json::to_string)
            .transpose()?;

        tx.execute(
            "INSERT INTO messages (id, conversation_id, seq, role, content, tool_calls, tool_name, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            rusqlite::params![
                msg.id,
                msg.conversation_id,
                msg.seq,
                msg.role,
                msg.content,
                tc_json,
                msg.tool_name,
                msg.created_at,
            ],
        )?;

        tx.execute(
            "UPDATE conversations SET updated_at = ?1 WHERE id = ?2",
            rusqlite::params![now, conversation_id],
        )?;

        tx.commit()?;
        Ok(msg)
    })
}
