pub mod ics;
pub mod recurrence;
pub mod reminders;
pub mod tools;

use chrono::{TimeZone, Utc};
use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::calendar::ics::{export_events_to_ics, parse_ics_events};
use crate::calendar::recurrence::{expand_occurrences, RepeatRule};
use crate::db::Database;
use crate::error::{AppError, AppResult};

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct CalendarEvent {
    pub id: String,
    pub title: String,
    pub notes: String,
    #[ts(type = "number")]
    pub start_ts: i64,
    #[ts(type = "number")]
    pub end_ts: i64,
    pub all_day: bool,
    pub color: String,
    #[ts(type = "number[]")]
    pub reminders: Vec<i64>,
    pub rrule: Option<String>,
    pub source: String,
    pub external_uid: Option<String>,
    #[ts(type = "number")]
    pub created_at: i64,
    #[ts(type = "number")]
    pub updated_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct CalendarOccurrence {
    pub event: CalendarEvent,
    #[ts(type = "number")]
    pub occurrence_start: i64,
    #[ts(type = "number")]
    pub occurrence_end: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct WindowsCalendarSyncStatus {
    pub supported: bool,
    pub available: bool,
    pub message: String,
    pub pushed: usize,
    pub pulled: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct EventInput {
    pub title: String,
    pub notes: String,
    #[ts(type = "number")]
    pub start_ts: i64,
    #[ts(type = "number")]
    pub end_ts: i64,
    pub all_day: bool,
    pub color: String,
    #[ts(type = "number[]")]
    pub reminders: Vec<i64>,
    pub rrule: Option<String>,
}

fn row_to_event(r: &rusqlite::Row<'_>) -> rusqlite::Result<CalendarEvent> {
    let reminders_raw: String = r.get(7)?;
    let reminders = serde_json::from_str::<Vec<i64>>(&reminders_raw).unwrap_or_default();
    let all_day_int: i64 = r.get(5)?;
    Ok(CalendarEvent {
        id: r.get(0)?,
        title: r.get(1)?,
        notes: r.get(2)?,
        start_ts: r.get(3)?,
        end_ts: r.get(4)?,
        all_day: all_day_int != 0,
        color: r.get(6)?,
        reminders,
        rrule: r.get(8)?,
        source: r.get(9)?,
        external_uid: r.get(10)?,
        created_at: r.get(11)?,
        updated_at: r.get(12)?,
    })
}

pub fn create_event(
    db: &Database,
    input: EventInput,
    source: &str,
    external_uid: Option<&str>,
) -> AppResult<CalendarEvent> {
    let title = input.title.trim();
    if title.is_empty() {
        return Err(AppError::validation("Event title cannot be empty."));
    }
    if input.end_ts < input.start_ts {
        return Err(AppError::validation("Event end time must be after start time."));
    }
    let normalized_rrule = match input.rrule.as_deref().filter(|s| !s.trim().is_empty()) {
        Some(raw) => Some(RepeatRule::parse_rrule_string(raw)?.to_rrule_string()),
        None => None,
    };

    let now = Utc::now().timestamp();
    let ev = CalendarEvent {
        id: uuid::Uuid::new_v4().to_string(),
        title: title.to_string(),
        notes: input.notes,
        start_ts: input.start_ts,
        end_ts: input.end_ts,
        all_day: input.all_day,
        color: if input.color.trim().is_empty() {
            "#7C9CFF".to_string()
        } else {
            input.color
        },
        reminders: input.reminders,
        rrule: normalized_rrule,
        source: source.to_string(),
        external_uid: external_uid.map(|s| s.to_string()),
        created_at: now,
        updated_at: now,
    };

    let reminders_json = serde_json::to_string(&ev.reminders)?;
    db.with_conn(|conn| {
        conn.execute(
            "INSERT INTO events (id, title, notes, start_ts, end_ts, all_day, color, reminders, rrule, source, external_uid, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)",
            rusqlite::params![
                ev.id,
                ev.title,
                ev.notes,
                ev.start_ts,
                ev.end_ts,
                if ev.all_day { 1 } else { 0 },
                ev.color,
                reminders_json,
                ev.rrule,
                ev.source,
                ev.external_uid,
                ev.created_at,
                ev.updated_at,
            ],
        )?;
        Ok(())
    })?;

    Ok(ev)
}

pub fn update_event(db: &Database, id: &str, input: EventInput) -> AppResult<CalendarEvent> {
    let title = input.title.trim();
    if title.is_empty() {
        return Err(AppError::validation("Event title cannot be empty."));
    }
    if input.end_ts < input.start_ts {
        return Err(AppError::validation("Event end time must be after start time."));
    }
    let normalized_rrule = match input.rrule.as_deref().filter(|s| !s.trim().is_empty()) {
        Some(raw) => Some(RepeatRule::parse_rrule_string(raw)?.to_rrule_string()),
        None => None,
    };
    let now = Utc::now().timestamp();
    let reminders_json = serde_json::to_string(&input.reminders)?;

    db.with_conn(|conn| {
        let changed = conn.execute(
            "UPDATE events
             SET title = ?1, notes = ?2, start_ts = ?3, end_ts = ?4, all_day = ?5,
                 color = ?6, reminders = ?7, rrule = ?8, updated_at = ?9
             WHERE id = ?10",
            rusqlite::params![
                title,
                input.notes,
                input.start_ts,
                input.end_ts,
                if input.all_day { 1 } else { 0 },
                input.color,
                reminders_json,
                normalized_rrule,
                now,
                id,
            ],
        )?;
        if changed == 0 {
            return Err(AppError::not_found(format!("Event '{id}' not found.")));
        }
        conn.query_row(
            "SELECT id, title, notes, start_ts, end_ts, all_day, color, reminders, rrule, source, external_uid, created_at, updated_at
             FROM events WHERE id = ?1",
            rusqlite::params![id],
            row_to_event,
        )
        .map_err(AppError::from)
    })
}

pub fn delete_event(db: &Database, id: &str) -> AppResult<()> {
    db.with_conn(|conn| {
        let changed = conn.execute("DELETE FROM events WHERE id = ?1", rusqlite::params![id])?;
        if changed == 0 {
            return Err(AppError::not_found(format!("Event '{id}' not found.")));
        }
        Ok(())
    })
}

pub fn list_raw_events(db: &Database) -> AppResult<Vec<CalendarEvent>> {
    db.with_conn(|conn| {
        let mut stmt = conn.prepare(
            "SELECT id, title, notes, start_ts, end_ts, all_day, color, reminders, rrule, source, external_uid, created_at, updated_at
             FROM events ORDER BY start_ts ASC",
        )?;
        let rows = stmt.query_map([], row_to_event)?;
        rows.collect::<Result<Vec<_>, _>>().map_err(AppError::from)
    })
}

pub fn list_occurrences<Tz: TimeZone>(
    db: &Database,
    range_start: i64,
    range_end: i64,
    tz: &Tz,
) -> AppResult<Vec<CalendarOccurrence>> {
    let raw = list_raw_events(db)?;
    let mut occs = Vec::new();
    for ev in raw {
        occs.extend(expand_occurrences(&ev, range_start, range_end, tz));
    }
    occs.sort_by_key(|o| o.occurrence_start);
    Ok(occs)
}

pub fn list_local_occurrences(
    db: &Database,
    range_start: i64,
    range_end: i64,
) -> AppResult<Vec<CalendarOccurrence>> {
    list_occurrences(db, range_start, range_end, &chrono::Local)
}

pub fn export_all_ics(db: &Database) -> AppResult<String> {
    let events = list_raw_events(db)?;
    Ok(export_events_to_ics(&events))
}

pub fn import_ics_str(db: &Database, ics_content: &str, source: &str) -> AppResult<usize> {
    let parsed = parse_ics_events(ics_content)?;
    let mut imported = 0usize;
    for item in parsed {
        if let Some(uid) = item.uid.as_deref() {
            let existing: Option<String> = db.with_conn(|conn| {
                let mut stmt = conn.prepare(
                    "SELECT id FROM events WHERE source = ?1 AND external_uid = ?2 LIMIT 1",
                )?;
                let mut rows = stmt.query(rusqlite::params![source, uid])?;
                if let Some(r) = rows.next()? {
                    Ok(Some(r.get(0)?))
                } else {
                    Ok(None)
                }
            })?;
            if let Some(existing_id) = existing {
                update_event(db, &existing_id, item.input)?;
                imported += 1;
                continue;
            }
        }
        create_event(db, item.input, source, item.uid.as_deref())?;
        imported += 1;
    }
    Ok(imported)
}

pub fn find_event_by_external_uid(
    db: &Database,
    source: &str,
    external_uid: &str,
) -> AppResult<Option<CalendarEvent>> {
    db.with_conn(|conn| {
        let mut stmt = conn.prepare(
            "SELECT id, title, notes, start_ts, end_ts, all_day, color, reminders, rrule, source, external_uid, created_at, updated_at
             FROM events WHERE source = ?1 AND external_uid = ?2 LIMIT 1",
        )?;
        let mut rows = stmt.query(rusqlite::params![source, external_uid])?;
        if let Some(r) = rows.next()? {
            Ok(Some(row_to_event(r)?))
        } else {
            Ok(None)
        }
    })
}

pub fn set_event_external_uid(
    db: &Database,
    id: &str,
    external_uid: &str,
) -> AppResult<()> {
    db.with_conn(|conn| {
        conn.execute(
            "UPDATE events SET external_uid = ?1 WHERE id = ?2",
            rusqlite::params![external_uid, id],
        )?;
        Ok(())
    })
}
