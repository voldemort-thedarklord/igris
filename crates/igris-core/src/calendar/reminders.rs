use std::collections::HashSet;

use chrono::Local;
use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::calendar::{list_occurrences, CalendarOccurrence};
use crate::db::Database;
use crate::error::AppResult;

const MAX_GRACE_SECONDS: i64 = 15 * 60;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, TS)]
#[ts(export)]
pub struct DueReminder {
    pub event_id: String,
    pub title: String,
    #[ts(type = "number")]
    pub occurrence_start: i64,
    #[ts(type = "number")]
    pub minutes_before: i64,
}

/// Pure function that determines which reminders should fire at `now_ts`.
/// Skips reminders already present in `already_sent` and reminders older than 15 minutes.
pub fn find_due_reminders(
    occurrences: &[CalendarOccurrence],
    now_ts: i64,
    already_sent: &HashSet<(String, i64, i64)>,
) -> Vec<DueReminder> {
    let mut due = Vec::new();
    for occ in occurrences {
        for &mins in &occ.event.reminders {
            if mins < 0 {
                continue;
            }
            let trigger_ts = occ.occurrence_start - mins * 60;
            if now_ts >= trigger_ts && now_ts <= trigger_ts + MAX_GRACE_SECONDS {
                let key = (occ.event.id.clone(), occ.occurrence_start, mins);
                if !already_sent.contains(&key) {
                    due.push(DueReminder {
                        event_id: occ.event.id.clone(),
                        title: occ.event.title.clone(),
                        occurrence_start: occ.occurrence_start,
                        minutes_before: mins,
                    });
                }
            }
        }
    }
    due
}

/// Queries upcoming occurrences within 24 hours, detects newly due reminders,
/// persists them in `reminder_log`, and returns them for notification dispatch.
pub fn poll_and_record_due_reminders(db: &Database, now_ts: i64) -> AppResult<Vec<DueReminder>> {
    let range_start = now_ts - 3600;
    let range_end = now_ts + 86400;
    let occurrences = list_occurrences(db, range_start, range_end, &Local)?;

    let already_sent: HashSet<(String, i64, i64)> = db.with_conn(|conn| {
        let mut stmt = conn.prepare(
            "SELECT event_id, occurrence_start, minutes_before FROM reminder_log
             WHERE occurrence_start >= ?1 AND occurrence_start <= ?2",
        )?;
        let rows = stmt.query_map(rusqlite::params![range_start, range_end], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?, r.get::<_, i64>(2)?))
        })?;
        rows.collect::<Result<HashSet<_>, _>>().map_err(Into::into)
    })?;

    let due = find_due_reminders(&occurrences, now_ts, &already_sent);
    if !due.is_empty() {
        db.with_conn(|conn| {
            for item in &due {
                conn.execute(
                    "INSERT OR IGNORE INTO reminder_log (event_id, occurrence_start, minutes_before)
                     VALUES (?1, ?2, ?3)",
                    rusqlite::params![item.event_id, item.occurrence_start, item.minutes_before],
                )?;
            }
            Ok(())
        })?;
    }

    Ok(due)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::calendar::CalendarEvent;

    #[test]
    fn due_reminder_respects_window_and_dedupe() {
        let occ = CalendarOccurrence {
            event: CalendarEvent {
                id: "e1".into(),
                title: "Standup".into(),
                notes: "".into(),
                start_ts: 10_000,
                end_ts: 11_000,
                all_day: false,
                color: "#7C9CFF".into(),
                reminders: vec![15],
                rrule: None,
                source: "local".into(),
                external_uid: None,
                created_at: 0,
                updated_at: 0,
            },
            occurrence_start: 10_000,
            occurrence_end: 11_000,
        };
        let trigger = 10_000 - 15 * 60; // 9_100
        let sent = HashSet::new();

        // Too early
        assert!(find_due_reminders(std::slice::from_ref(&occ), trigger - 1, &sent).is_empty());
        // Within 15 min window
        let due = find_due_reminders(std::slice::from_ref(&occ), trigger + 60, &sent);
        assert_eq!(due.len(), 1);
        // Past 15 min grace window
        assert!(find_due_reminders(std::slice::from_ref(&occ), trigger + MAX_GRACE_SECONDS + 1, &sent).is_empty());
        // Already sent
        let mut sent2 = HashSet::new();
        sent2.insert(("e1".to_string(), 10_000, 15));
        assert!(find_due_reminders(&[occ], trigger + 60, &sent2).is_empty());
    }
}
