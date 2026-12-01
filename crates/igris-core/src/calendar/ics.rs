use chrono::{DateTime, Local, NaiveDate, NaiveDateTime, TimeZone, Utc};

use crate::calendar::recurrence::RepeatRule;
use crate::calendar::{CalendarEvent, EventInput};
use crate::error::AppResult;

fn escape_ics(s: &str) -> String {
    s.replace('\\', "\\\\")
        .replace('\n', "\\n")
        .replace(';', "\\;")
        .replace(',', "\\,")
}

fn unescape_ics(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars();
    while let Some(c) = chars.next() {
        if c == '\\' {
            match chars.next() {
                Some('n') | Some('N') => out.push('\n'),
                Some('\\') => out.push('\\'),
                Some(';') => out.push(';'),
                Some(',') => out.push(','),
                Some(other) => out.push(other),
                None => {}
            }
        } else {
            out.push(c);
        }
    }
    out
}

fn unfold_ics_lines(raw: &str) -> Vec<String> {
    let normalized = raw.replace("\r\n", "\n").replace('\r', "\n");
    let mut lines: Vec<String> = Vec::new();
    for line in normalized.split('\n') {
        if (line.starts_with(' ') || line.starts_with('\t')) && !lines.is_empty() {
            if let Some(last) = lines.last_mut() {
                last.push_str(&line[1..]);
            }
        } else {
            lines.push(line.to_string());
        }
    }
    lines
}

pub fn export_events_to_ics(events: &[CalendarEvent]) -> String {
    let mut out = String::from(
        "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//Igris//Local Calendar//EN\r\nCALSCALE:GREGORIAN\r\n",
    );

    for ev in events {
        let uid = ev
            .external_uid
            .clone()
            .unwrap_or_else(|| format!("{}@igris.local", ev.id));
        out.push_str("BEGIN:VEVENT\r\n");
        out.push_str(&format!("UID:{}\r\n", uid));
        let stamp = DateTime::<Utc>::from_timestamp(ev.updated_at, 0)
            .unwrap_or_else(Utc::now)
            .format("%Y%m%dT%H%M%SZ");
        out.push_str(&format!("DTSTAMP:{stamp}\r\n"));

        if ev.all_day {
            let s_date = DateTime::<Utc>::from_timestamp(ev.start_ts, 0)
                .unwrap_or_else(Utc::now)
                .format("%Y%m%d");
            let e_date = DateTime::<Utc>::from_timestamp(ev.end_ts.max(ev.start_ts + 86400), 0)
                .unwrap_or_else(Utc::now)
                .format("%Y%m%d");
            out.push_str(&format!("DTSTART;VALUE=DATE:{s_date}\r\n"));
            out.push_str(&format!("DTEND;VALUE=DATE:{e_date}\r\n"));
        } else {
            let s = DateTime::<Utc>::from_timestamp(ev.start_ts, 0)
                .unwrap_or_else(Utc::now)
                .format("%Y%m%dT%H%M%SZ");
            let e = DateTime::<Utc>::from_timestamp(ev.end_ts, 0)
                .unwrap_or_else(Utc::now)
                .format("%Y%m%dT%H%M%SZ");
            out.push_str(&format!("DTSTART:{s}\r\n"));
            out.push_str(&format!("DTEND:{e}\r\n"));
        }

        out.push_str(&format!("SUMMARY:{}\r\n", escape_ics(&ev.title)));
        if !ev.notes.trim().is_empty() {
            out.push_str(&format!("DESCRIPTION:{}\r\n", escape_ics(&ev.notes)));
        }
        if let Some(rrule) = ev.rrule.as_deref().filter(|r| !r.trim().is_empty()) {
            out.push_str(&format!("RRULE:{rrule}\r\n"));
        }
        for &mins in &ev.reminders {
            out.push_str("BEGIN:VALARM\r\nACTION:DISPLAY\r\n");
            out.push_str(&format!("DESCRIPTION:{}\r\n", escape_ics(&ev.title)));
            out.push_str(&format!("TRIGGER:-PT{}M\r\n", mins.max(0)));
            out.push_str("END:VALARM\r\n");
        }
        out.push_str("END:VEVENT\r\n");
    }

    out.push_str("END:VCALENDAR\r\n");
    out
}

#[derive(Debug, Clone)]
pub struct ParsedIcsEvent {
    pub uid: Option<String>,
    pub input: EventInput,
}

fn parse_ics_datetime(prop: &str, value: &str) -> Option<(i64, bool)> {
    let val = value.trim();
    if prop.to_ascii_uppercase().contains("VALUE=DATE") && val.len() == 8 {
        let d = NaiveDate::parse_from_str(val, "%Y%m%d").ok()?;
        let ts = d.and_hms_opt(0, 0, 0)?.and_utc().timestamp();
        return Some((ts, true));
    }
    if val.len() == 8 && val.chars().all(|c| c.is_ascii_digit()) {
        let d = NaiveDate::parse_from_str(val, "%Y%m%d").ok()?;
        let ts = d.and_hms_opt(0, 0, 0)?.and_utc().timestamp();
        return Some((ts, true));
    }
    if let Ok(naive) = NaiveDateTime::parse_from_str(val, "%Y%m%dT%H%M%SZ") {
        return Some((naive.and_utc().timestamp(), false));
    }
    if let Ok(naive) = NaiveDateTime::parse_from_str(val, "%Y%m%dT%H%M%S") {
        // Floating or TZID treated as local time per spec
        let ts = Local
            .from_local_datetime(&naive)
            .earliest()
            .map(|dt| dt.timestamp())
            .unwrap_or_else(|| naive.and_utc().timestamp());
        return Some((ts, false));
    }
    None
}

fn parse_valarm_trigger_minutes(val: &str) -> Option<i64> {
    let v = val.trim().to_ascii_uppercase();
    if let Some(rest) = v.strip_prefix("-PT") {
        if let Some(m) = rest.strip_suffix('M') {
            return m.parse::<i64>().ok();
        }
        if let Some(h) = rest.strip_suffix('H') {
            return h.parse::<i64>().ok().map(|hours| hours * 60);
        }
    }
    if let Some(rest) = v.strip_prefix("-P") {
        if let Some(d) = rest.strip_suffix('D') {
            return d.parse::<i64>().ok().map(|days| days * 1440);
        }
    }
    None
}

pub fn parse_ics_events(raw: &str) -> AppResult<Vec<ParsedIcsEvent>> {
    let lines = unfold_ics_lines(raw);
    let mut events = Vec::new();
    let mut in_event = false;
    let mut in_alarm = false;

    let mut uid: Option<String> = None;
    let mut title = String::new();
    let mut notes = String::new();
    let mut start_ts: Option<i64> = None;
    let mut end_ts: Option<i64> = None;
    let mut all_day = false;
    let mut rrule: Option<String> = None;
    let mut reminders: Vec<i64> = Vec::new();

    for line in lines {
        let trimmed = line.trim();
        if trimmed.eq_ignore_ascii_case("BEGIN:VEVENT") {
            in_event = true;
            in_alarm = false;
            uid = None;
            title.clear();
            notes.clear();
            start_ts = None;
            end_ts = None;
            all_day = false;
            rrule = None;
            reminders.clear();
            continue;
        }
        if trimmed.eq_ignore_ascii_case("END:VEVENT") {
            if in_event {
                if let Some(st) = start_ts {
                    let et = end_ts.unwrap_or_else(|| if all_day { st + 86400 } else { st + 3600 });
                    events.push(ParsedIcsEvent {
                        uid: uid.take(),
                        input: EventInput {
                            title: if title.is_empty() {
                                "Untitled Event".to_string()
                            } else {
                                title.clone()
                            },
                            notes: notes.clone(),
                            start_ts: st,
                            end_ts: et,
                            all_day,
                            color: "#7C9CFF".to_string(),
                            reminders: if reminders.is_empty() {
                                vec![15]
                            } else {
                                reminders.clone()
                            },
                            rrule: rrule.clone(),
                        },
                    });
                }
            }
            in_event = false;
            in_alarm = false;
            continue;
        }
        if !in_event {
            continue;
        }
        if trimmed.eq_ignore_ascii_case("BEGIN:VALARM") {
            in_alarm = true;
            continue;
        }
        if trimmed.eq_ignore_ascii_case("END:VALARM") {
            in_alarm = false;
            continue;
        }

        let Some((prop, val)) = line.split_once(':') else {
            continue;
        };
        let prop_name = prop.split(';').next().unwrap_or("").to_ascii_uppercase();

        if in_alarm {
            if prop_name == "TRIGGER" {
                if let Some(mins) = parse_valarm_trigger_minutes(val) {
                    if !reminders.contains(&mins) {
                        reminders.push(mins);
                    }
                }
            }
            continue;
        }

        match prop_name.as_str() {
            "UID" => uid = Some(val.trim().to_string()),
            "SUMMARY" => title = unescape_ics(val.trim()),
            "DESCRIPTION" => notes = unescape_ics(val.trim()),
            "DTSTART" => {
                if let Some((ts, is_all_day)) = parse_ics_datetime(prop, val) {
                    start_ts = Some(ts);
                    if is_all_day {
                        all_day = true;
                    }
                }
            }
            "DTEND" => {
                if let Some((ts, _)) = parse_ics_datetime(prop, val) {
                    end_ts = Some(ts);
                }
            }
            "RRULE" => match RepeatRule::parse_rrule_string(val) {
                Ok(parsed) => rrule = Some(parsed.to_rrule_string()),
                Err(e) => {
                    tracing::warn!(rrule = val, error = %e.message, "Unsupported ICS RRULE imported as single event");
                }
            },
            _ => {}
        }
    }

    Ok(events)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ics_export_and_import_roundtrip() {
        let ev = CalendarEvent {
            id: "e1".into(),
            title: "Team Sync, Q4".into(),
            notes: "Line 1\nLine 2; important".into(),
            start_ts: 1_795_968_000,
            end_ts: 1_795_971_600,
            all_day: false,
            color: "#7C9CFF".into(),
            reminders: vec![15, 60],
            rrule: Some("FREQ=WEEKLY;BYDAY=MO".into()),
            source: "local".into(),
            external_uid: Some("uid-123".into()),
            created_at: 1_795_900_000,
            updated_at: 1_795_900_000,
        };

        let ics = export_events_to_ics(std::slice::from_ref(&ev));
        let parsed = parse_ics_events(&ics).unwrap();
        assert_eq!(parsed.len(), 1);
        assert_eq!(parsed[0].uid.as_deref(), Some("uid-123"));
        assert_eq!(parsed[0].input.title, ev.title);
        assert_eq!(parsed[0].input.notes, ev.notes);
        assert_eq!(parsed[0].input.start_ts, ev.start_ts);
        assert_eq!(parsed[0].input.end_ts, ev.end_ts);
        assert_eq!(parsed[0].input.reminders, vec![15, 60]);
        assert_eq!(parsed[0].input.rrule, Some("FREQ=WEEKLY;BYDAY=MO".into()));
    }
}
