use std::sync::Arc;

use async_trait::async_trait;
use chrono::{DateTime, Local, NaiveDate, NaiveDateTime, TimeZone};
use serde_json::{json, Value};

use crate::agent::approval::ToolRisk;
use crate::agent::tools::{AgentTool, ToolContext, ToolOutput, ToolRegistry};
use crate::calendar::{
    create_event, delete_event, list_occurrences, update_event, EventInput,
};
use crate::error::{AppError, AppResult};

fn parse_local_iso(raw: &str) -> AppResult<i64> {
    let trimmed = raw.trim();
    if let Ok(dt) = DateTime::parse_from_rfc3339(trimmed) {
        return Ok(dt.timestamp());
    }
    for fmt in ["%Y-%m-%dT%H:%M:%S", "%Y-%m-%dT%H:%M", "%Y-%m-%d %H:%M"] {
        if let Ok(naive) = NaiveDateTime::parse_from_str(trimmed, fmt) {
            return Local
                .from_local_datetime(&naive)
                .earliest()
                .map(|d| d.timestamp())
                .ok_or_else(|| AppError::validation("Invalid local date/time."));
        }
    }
    if let Ok(d) = NaiveDate::parse_from_str(trimmed, "%Y-%m-%d") {
        let naive = d.and_hms_opt(0, 0, 0).unwrap();
        return Local
            .from_local_datetime(&naive)
            .earliest()
            .map(|dt| dt.timestamp())
            .ok_or_else(|| AppError::validation("Invalid local date."));
    }
    Err(AppError::validation(format!(
        "Unrecognized date/time format '{raw}'. Use YYYY-MM-DDTHH:MM."
    )))
}

pub fn register_calendar_tools(registry: &mut ToolRegistry) {
    registry.register(Arc::new(ListEventsTool));
    registry.register(Arc::new(CreateEventTool));
    registry.register(Arc::new(UpdateEventTool));
    registry.register(Arc::new(DeleteEventTool));
}

struct ListEventsTool;

#[async_trait]
impl AgentTool for ListEventsTool {
    fn name(&self) -> &'static str {
        "list_events"
    }
    fn description(&self) -> &'static str {
        "List calendar events within a local ISO date/time range [start, end]."
    }
    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "required": ["start", "end"],
            "properties": {
                "start": { "type": "string", "description": "Local ISO 8601 start, e.g. 2026-11-28T00:00" },
                "end": { "type": "string", "description": "Local ISO 8601 end, e.g. 2026-12-05T23:59" }
            }
        })
    }
    fn risk(&self) -> ToolRisk {
        ToolRisk::ReadOnly
    }
    async fn execute(&self, ctx: &ToolContext, args: Value) -> AppResult<ToolOutput> {
        let start = parse_local_iso(
            args.get("start")
                .and_then(|v| v.as_str())
                .ok_or_else(|| AppError::validation("Missing 'start'"))?,
        )?;
        let end = parse_local_iso(
            args.get("end")
                .and_then(|v| v.as_str())
                .ok_or_else(|| AppError::validation("Missing 'end'"))?,
        )?;
        let db = ctx.db.clone();
        let occs = tokio::task::spawn_blocking(move || list_occurrences(&db, start, end, &Local))
            .await
            .map_err(|e| AppError::internal(e.to_string()))??;
        let formatted: Vec<Value> = occs
            .into_iter()
            .map(|o| {
                let s = Local
                    .timestamp_opt(o.occurrence_start, 0)
                    .single()
                    .map(|d| d.format("%Y-%m-%dT%H:%M").to_string())
                    .unwrap_or_default();
                let e = Local
                    .timestamp_opt(o.occurrence_end, 0)
                    .single()
                    .map(|d| d.format("%Y-%m-%dT%H:%M").to_string())
                    .unwrap_or_default();
                json!({
                    "id": o.event.id,
                    "title": o.event.title,
                    "start": s,
                    "end": e,
                    "all_day": o.event.all_day,
                    "notes": o.event.notes,
                    "reminders": o.event.reminders,
                    "rrule": o.event.rrule,
                })
            })
            .collect();
        Ok(ToolOutput::clean(serde_json::to_string(&formatted)?))
    }
}

struct CreateEventTool;

#[async_trait]
impl AgentTool for CreateEventTool {
    fn name(&self) -> &'static str {
        "create_event"
    }
    fn description(&self) -> &'static str {
        "Create a new local calendar event with title, start/end local ISO times, optional notes, reminders (minutes before), and rrule."
    }
    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "required": ["title", "start"],
            "properties": {
                "title": { "type": "string" },
                "start": { "type": "string", "description": "Local ISO 8601 YYYY-MM-DDTHH:MM" },
                "end": { "type": "string", "description": "Optional local ISO 8601 YYYY-MM-DDTHH:MM (defaults to +1h)" },
                "all_day": { "type": "boolean" },
                "notes": { "type": "string" },
                "reminders": { "type": "array", "items": { "type": "integer" } },
                "rrule": { "type": "string", "description": "Optional RRULE e.g. FREQ=WEEKLY;BYDAY=FR" }
            }
        })
    }
    fn risk(&self) -> ToolRisk {
        ToolRisk::LowSideEffect
    }
    fn summarize(&self, args: &Value) -> String {
        let title = args.get("title").and_then(|v| v.as_str()).unwrap_or("Event");
        let start = args.get("start").and_then(|v| v.as_str()).unwrap_or("");
        format!("Create calendar event \"{title}\" at {start}")
    }
    async fn execute(&self, ctx: &ToolContext, args: Value) -> AppResult<ToolOutput> {
        let title = args
            .get("title")
            .and_then(|v| v.as_str())
            .ok_or_else(|| AppError::validation("Missing 'title'"))?
            .to_string();
        let start_ts = parse_local_iso(
            args.get("start")
                .and_then(|v| v.as_str())
                .ok_or_else(|| AppError::validation("Missing 'start'"))?,
        )?;
        let all_day = args.get("all_day").and_then(|v| v.as_bool()).unwrap_or(false);
        let end_ts = match args.get("end").and_then(|v| v.as_str()) {
            Some(e) if !e.trim().is_empty() => parse_local_iso(e)?,
            _ => {
                if all_day {
                    start_ts + 86400
                } else {
                    start_ts + 3600
                }
            }
        };
        let notes = args
            .get("notes")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        let reminders = args
            .get("reminders")
            .and_then(|v| v.as_array())
            .map(|arr| arr.iter().filter_map(|n| n.as_i64()).collect())
            .unwrap_or_else(|| vec![15]);
        let rrule = args
            .get("rrule")
            .and_then(|v| v.as_str())
            .map(|s| s.to_string());

        let input = EventInput {
            title,
            notes,
            start_ts,
            end_ts,
            all_day,
            color: "#7C9CFF".to_string(),
            reminders,
            rrule,
        };
        let db = ctx.db.clone();
        let ev = tokio::task::spawn_blocking(move || create_event(&db, input, "local", None))
            .await
            .map_err(|e| AppError::internal(e.to_string()))??;
        Ok(ToolOutput::clean(serde_json::to_string(&ev)?))
    }
}

struct UpdateEventTool;

#[async_trait]
impl AgentTool for UpdateEventTool {
    fn name(&self) -> &'static str {
        "update_event"
    }
    fn description(&self) -> &'static str {
        "Update an existing calendar event by id."
    }
    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "required": ["id", "title", "start", "end"],
            "properties": {
                "id": { "type": "string" },
                "title": { "type": "string" },
                "start": { "type": "string" },
                "end": { "type": "string" },
                "all_day": { "type": "boolean" },
                "notes": { "type": "string" },
                "reminders": { "type": "array", "items": { "type": "integer" } },
                "rrule": { "type": "string" }
            }
        })
    }
    fn risk(&self) -> ToolRisk {
        ToolRisk::LowSideEffect
    }
    fn summarize(&self, args: &Value) -> String {
        let id = args.get("id").and_then(|v| v.as_str()).unwrap_or("");
        let title = args.get("title").and_then(|v| v.as_str()).unwrap_or("");
        format!("Update calendar event \"{title}\" ({id})")
    }
    async fn execute(&self, ctx: &ToolContext, args: Value) -> AppResult<ToolOutput> {
        let id = args
            .get("id")
            .and_then(|v| v.as_str())
            .ok_or_else(|| AppError::validation("Missing 'id'"))?
            .to_string();
        let title = args
            .get("title")
            .and_then(|v| v.as_str())
            .ok_or_else(|| AppError::validation("Missing 'title'"))?
            .to_string();
        let start_ts = parse_local_iso(
            args.get("start")
                .and_then(|v| v.as_str())
                .ok_or_else(|| AppError::validation("Missing 'start'"))?,
        )?;
        let end_ts = parse_local_iso(
            args.get("end")
                .and_then(|v| v.as_str())
                .ok_or_else(|| AppError::validation("Missing 'end'"))?,
        )?;
        let all_day = args.get("all_day").and_then(|v| v.as_bool()).unwrap_or(false);
        let notes = args
            .get("notes")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        let reminders = args
            .get("reminders")
            .and_then(|v| v.as_array())
            .map(|arr| arr.iter().filter_map(|n| n.as_i64()).collect())
            .unwrap_or_else(|| vec![15]);
        let rrule = args
            .get("rrule")
            .and_then(|v| v.as_str())
            .map(|s| s.to_string());

        let input = EventInput {
            title,
            notes,
            start_ts,
            end_ts,
            all_day,
            color: "#7C9CFF".to_string(),
            reminders,
            rrule,
        };
        let db = ctx.db.clone();
        let ev = tokio::task::spawn_blocking(move || update_event(&db, &id, input))
            .await
            .map_err(|e| AppError::internal(e.to_string()))??;
        Ok(ToolOutput::clean(serde_json::to_string(&ev)?))
    }
}

struct DeleteEventTool;

#[async_trait]
impl AgentTool for DeleteEventTool {
    fn name(&self) -> &'static str {
        "delete_event"
    }
    fn description(&self) -> &'static str {
        "Permanently delete a calendar event by id."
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
        ToolRisk::HighSideEffect
    }
    fn summarize(&self, args: &Value) -> String {
        let id = args.get("id").and_then(|v| v.as_str()).unwrap_or("");
        format!("Delete calendar event {id}")
    }
    async fn execute(&self, ctx: &ToolContext, args: Value) -> AppResult<ToolOutput> {
        let id = args
            .get("id")
            .and_then(|v| v.as_str())
            .ok_or_else(|| AppError::validation("Missing 'id'"))?
            .to_string();
        let db = ctx.db.clone();
        tokio::task::spawn_blocking(move || delete_event(&db, &id))
            .await
            .map_err(|e| AppError::internal(e.to_string()))??;
        Ok(ToolOutput::clean(json!({"deleted": true}).to_string()))
    }
}
