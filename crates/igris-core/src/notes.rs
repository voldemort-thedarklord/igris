use chrono::Utc;
use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::db::Database;
use crate::error::{AppError, AppResult};

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct NoteItem {
    pub id: String,
    pub title: String,
    pub body: String,
    #[ts(type = "number")]
    pub created_at: i64,
    #[ts(type = "number")]
    pub updated_at: i64,
}

pub fn write_note(db: &Database, title: &str, body: &str) -> AppResult<NoteItem> {
    let title = title.trim();
    if title.is_empty() {
        return Err(AppError::validation("Note title cannot be empty."));
    }
    let now = Utc::now().timestamp();
    let existing_id: Option<String> = db.with_conn(|conn| {
        let mut stmt = conn.prepare("SELECT id FROM notes WHERE lower(title) = lower(?1) LIMIT 1")?;
        let mut rows = stmt.query(rusqlite::params![title])?;
        if let Some(row) = rows.next()? {
            Ok(Some(row.get(0)?))
        } else {
            Ok(None)
        }
    })?;

    if let Some(id) = existing_id {
        db.with_conn(|conn| {
            conn.execute(
                "UPDATE notes SET body = ?1, updated_at = ?2 WHERE id = ?3",
                rusqlite::params![body, now, id],
            )?;
            Ok(())
        })?;
        let created_at: i64 = db.with_conn(|conn| {
            conn.query_row(
                "SELECT created_at FROM notes WHERE id = ?1",
                rusqlite::params![id],
                |r| r.get(0),
            )
            .map_err(AppError::from)
        })?;
        Ok(NoteItem {
            id,
            title: title.to_string(),
            body: body.to_string(),
            created_at,
            updated_at: now,
        })
    } else {
        let item = NoteItem {
            id: uuid::Uuid::new_v4().to_string(),
            title: title.to_string(),
            body: body.to_string(),
            created_at: now,
            updated_at: now,
        };
        db.with_conn(|conn| {
            conn.execute(
                "INSERT INTO notes (id, title, body, created_at, updated_at) VALUES (?1, ?2, ?3, ?4, ?5)",
                rusqlite::params![item.id, item.title, item.body, item.created_at, item.updated_at],
            )?;
            Ok(())
        })?;
        Ok(item)
    }
}

pub fn search_notes(db: &Database, query: &str) -> AppResult<Vec<NoteItem>> {
    let trimmed = query.trim();
    db.with_conn(|conn| {
        if trimmed.is_empty() {
            let mut stmt = conn.prepare(
                "SELECT id, title, body, created_at, updated_at FROM notes ORDER BY updated_at DESC LIMIT 20",
            )?;
            let rows = stmt.query_map([], |r| {
                Ok(NoteItem {
                    id: r.get(0)?,
                    title: r.get(1)?,
                    body: r.get(2)?,
                    created_at: r.get(3)?,
                    updated_at: r.get(4)?,
                })
            })?;
            return rows.collect::<Result<Vec<_>, _>>().map_err(AppError::from);
        }

        let pattern = format!("%{trimmed}%");
        let mut stmt = conn.prepare(
            "SELECT id, title, body, created_at, updated_at FROM notes
             WHERE title LIKE ?1 OR body LIKE ?1
             ORDER BY updated_at DESC LIMIT 20",
        )?;
        let rows = stmt.query_map(rusqlite::params![pattern], |r| {
            Ok(NoteItem {
                id: r.get(0)?,
                title: r.get(1)?,
                body: r.get(2)?,
                created_at: r.get(3)?,
                updated_at: r.get(4)?,
            })
        })?;
        rows.collect::<Result<Vec<_>, _>>().map_err(AppError::from)
    })
}
