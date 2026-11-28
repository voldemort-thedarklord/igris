use chrono::Utc;
use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::db::Database;
use crate::error::{AppError, AppResult};

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct MemoryItem {
    pub id: String,
    pub content: String,
    pub category: String,
    #[ts(type = "number")]
    pub created_at: i64,
}

/// Sanitizes free-form user text into a safe FTS5 OR-query of alphanumeric tokens.
pub fn sanitize_fts_query(input: &str) -> String {
    let mut tokens: Vec<String> = Vec::new();
    let mut current = String::new();

    for ch in input.chars() {
        if ch.is_alphanumeric() || ch == '_' {
            current.push(ch.to_ascii_lowercase());
        } else if !current.is_empty() {
            if current.len() >= 2 && !tokens.contains(&current) {
                tokens.push(std::mem::take(&mut current));
            } else {
                current.clear();
            }
        }
    }
    if current.len() >= 2 && !tokens.contains(&current) {
        tokens.push(current);
    }

    tokens.truncate(12);
    tokens
        .into_iter()
        .map(|t| format!("\"{t}\""))
        .collect::<Vec<_>>()
        .join(" OR ")
}

pub fn save_memory(db: &Database, content: &str, category: &str) -> AppResult<MemoryItem> {
    let content = content.trim();
    if content.is_empty() {
        return Err(AppError::validation("Memory content cannot be empty."));
    }
    let category = if category.trim().is_empty() {
        "general"
    } else {
        category.trim()
    };
    let item = MemoryItem {
        id: uuid::Uuid::new_v4().to_string(),
        content: content.to_string(),
        category: category.to_string(),
        created_at: Utc::now().timestamp(),
    };

    db.with_conn(|conn| {
        conn.execute(
            "INSERT INTO memories (id, content, category, created_at) VALUES (?1, ?2, ?3, ?4)",
            rusqlite::params![item.id, item.content, item.category, item.created_at],
        )?;
        Ok(())
    })?;

    Ok(item)
}

pub fn list_memories(db: &Database) -> AppResult<Vec<MemoryItem>> {
    db.with_conn(|conn| {
        let mut stmt = conn.prepare(
            "SELECT id, content, category, created_at FROM memories ORDER BY created_at DESC",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok(MemoryItem {
                id: r.get(0)?,
                content: r.get(1)?,
                category: r.get(2)?,
                created_at: r.get(3)?,
            })
        })?;
        rows.collect::<Result<Vec<_>, _>>().map_err(AppError::from)
    })
}

pub fn delete_memory(db: &Database, id: &str) -> AppResult<()> {
    db.with_conn(|conn| {
        conn.execute("DELETE FROM memories WHERE id = ?1", rusqlite::params![id])?;
        Ok(())
    })
}

pub fn clear_memories(db: &Database) -> AppResult<()> {
    db.with_conn(|conn| {
        conn.execute("DELETE FROM memories", [])?;
        Ok(())
    })
}

/// Retrieves up to `limit` relevant memories using FTS5 BM25 ranking,
/// falling back to the most recent memories when no FTS tokens match.
pub fn search_relevant_memories(
    db: &Database,
    query: &str,
    limit: usize,
) -> AppResult<Vec<MemoryItem>> {
    let fts_query = sanitize_fts_query(query);
    let limit_i64 = limit.max(1) as i64;

    db.with_conn(|conn| {
        if !fts_query.is_empty() {
            let mut stmt = conn.prepare(
                "SELECT m.id, m.content, m.category, m.created_at
                 FROM memories_fts f
                 JOIN memories m ON m.rowid = f.rowid
                 WHERE memories_fts MATCH ?1
                 ORDER BY bm25(memories_fts)
                 LIMIT ?2",
            )?;
            let matches = stmt
                .query_map(rusqlite::params![fts_query, limit_i64], |r| {
                    Ok(MemoryItem {
                        id: r.get(0)?,
                        content: r.get(1)?,
                        category: r.get(2)?,
                        created_at: r.get(3)?,
                    })
                })?
                .collect::<Result<Vec<_>, _>>()?;
            if !matches.is_empty() {
                return Ok(matches);
            }
        }

        let mut stmt = conn.prepare(
            "SELECT id, content, category, created_at FROM memories ORDER BY created_at DESC LIMIT ?1",
        )?;
        let recent = stmt
            .query_map(rusqlite::params![limit_i64], |r| {
                Ok(MemoryItem {
                    id: r.get(0)?,
                    content: r.get(1)?,
                    category: r.get(2)?,
                    created_at: r.get(3)?,
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(recent)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::secrets::InMemorySecretStore;

    #[test]
    fn fts_query_sanitizer_strips_special_operators() {
        assert_eq!(
            sanitize_fts_query("What's my favorite coffee shop? (near 5th!)"),
            "\"what\" OR \"my\" OR \"favorite\" OR \"coffee\" OR \"shop\" OR \"near\" OR \"5th\""
        );
        assert_eq!(sanitize_fts_query("? ! * :"), "");
    }

    #[test]
    fn fts5_memory_search_and_fallback() {
        let mut path = std::env::temp_dir();
        path.push(format!("igris_mem_{}.db", uuid::Uuid::new_v4()));
        let secrets = InMemorySecretStore::new();
        let db = Database::open(&path, &secrets).unwrap();

        save_memory(&db, "User prefers dark roast espresso in the morning.", "preference").unwrap();
        save_memory(&db, "User works as a systems engineer in Seattle.", "bio").unwrap();

        let hits = search_relevant_memories(&db, "espresso morning", 5).unwrap();
        assert_eq!(hits.len(), 1);
        assert!(hits[0].content.contains("espresso"));

        // Non-matching query falls back to recent memories
        let fallback = search_relevant_memories(&db, "unrelatedxyz", 5).unwrap();
        assert_eq!(fallback.len(), 2);

        let _ = std::fs::remove_file(path);
    }
}
