use chrono::{Datelike, Days, Duration, LocalResult, NaiveDate, NaiveDateTime, TimeZone, Utc, Weekday};
use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::calendar::{CalendarEvent, CalendarOccurrence};
use crate::error::{AppError, AppResult};

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, TS)]
#[ts(export)]
pub enum RepeatFreq {
    Daily,
    Weekly,
    Monthly,
    Yearly,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, TS)]
#[ts(export)]
pub enum WeekdayShort {
    MO,
    TU,
    WE,
    TH,
    FR,
    SA,
    SU,
}

impl WeekdayShort {
    pub fn to_chrono(self) -> Weekday {
        match self {
            Self::MO => Weekday::Mon,
            Self::TU => Weekday::Tue,
            Self::WE => Weekday::Wed,
            Self::TH => Weekday::Thu,
            Self::FR => Weekday::Fri,
            Self::SA => Weekday::Sat,
            Self::SU => Weekday::Sun,
        }
    }

    pub fn from_chrono(w: Weekday) -> Self {
        match w {
            Weekday::Mon => Self::MO,
            Weekday::Tue => Self::TU,
            Weekday::Wed => Self::WE,
            Weekday::Thu => Self::TH,
            Weekday::Fri => Self::FR,
            Weekday::Sat => Self::SA,
            Weekday::Sun => Self::SU,
        }
    }

    pub fn code(self) -> &'static str {
        match self {
            Self::MO => "MO",
            Self::TU => "TU",
            Self::WE => "WE",
            Self::TH => "TH",
            Self::FR => "FR",
            Self::SA => "SA",
            Self::SU => "SU",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_uppercase().as_str() {
            "MO" => Some(Self::MO),
            "TU" => Some(Self::TU),
            "WE" => Some(Self::WE),
            "TH" => Some(Self::TH),
            "FR" => Some(Self::FR),
            "SA" => Some(Self::SA),
            "SU" => Some(Self::SU),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, TS)]
#[ts(export)]
pub struct RepeatRule {
    pub freq: RepeatFreq,
    pub interval: u32,
    pub by_weekday: Option<Vec<WeekdayShort>>,
    #[ts(type = "number | null")]
    pub until: Option<i64>,
    pub count: Option<u32>,
}

impl RepeatRule {
    pub fn to_rrule_string(&self) -> String {
        let mut parts = Vec::new();
        let freq_str = match self.freq {
            RepeatFreq::Daily => "DAILY",
            RepeatFreq::Weekly => "WEEKLY",
            RepeatFreq::Monthly => "MONTHLY",
            RepeatFreq::Yearly => "YEARLY",
        };
        parts.push(format!("FREQ={freq_str}"));
        if self.interval > 1 {
            parts.push(format!("INTERVAL={}", self.interval));
        }
        if let Some(days) = &self.by_weekday {
            if !days.is_empty() {
                let joined = days.iter().map(|d| d.code()).collect::<Vec<_>>().join(",");
                parts.push(format!("BYDAY={joined}"));
            }
        }
        if let Some(count) = self.count {
            parts.push(format!("COUNT={count}"));
        }
        if let Some(until) = self.until {
            if let Some(dt) = chrono::DateTime::<Utc>::from_timestamp(until, 0) {
                parts.push(format!("UNTIL={}", dt.format("%Y%m%dT%H%M%SZ")));
            }
        }
        parts.join(";")
    }

    pub fn parse_rrule_string(raw: &str) -> AppResult<Self> {
        let mut freq: Option<RepeatFreq> = None;
        let mut interval = 1u32;
        let mut by_weekday: Option<Vec<WeekdayShort>> = None;
        let mut until: Option<i64> = None;
        let mut count: Option<u32> = None;

        for part in raw.trim().trim_start_matches("RRULE:").split(';') {
            let trimmed = part.trim();
            if trimmed.is_empty() {
                continue;
            }
            let Some((k, v)) = trimmed.split_once('=') else {
                continue;
            };
            match k.to_ascii_uppercase().as_str() {
                "FREQ" => {
                    freq = match v.to_ascii_uppercase().as_str() {
                        "DAILY" => Some(RepeatFreq::Daily),
                        "WEEKLY" => Some(RepeatFreq::Weekly),
                        "MONTHLY" => Some(RepeatFreq::Monthly),
                        "YEARLY" => Some(RepeatFreq::Yearly),
                        other => {
                            return Err(AppError::validation(format!(
                                "Unsupported RRULE FREQ: {other}"
                            )))
                        }
                    };
                }
                "INTERVAL" => {
                    interval = v
                        .parse::<u32>()
                        .map_err(|_| AppError::validation("Invalid RRULE INTERVAL"))?
                        .max(1);
                }
                "BYDAY" => {
                    let mut days = Vec::new();
                    for code in v.split(',') {
                        let d = WeekdayShort::parse(code).ok_or_else(|| {
                            AppError::validation(format!("Unsupported BYDAY value: {code}"))
                        })?;
                        days.push(d);
                    }
                    by_weekday = Some(days);
                }
                "COUNT" => {
                    count = Some(
                        v.parse::<u32>()
                            .map_err(|_| AppError::validation("Invalid RRULE COUNT"))?,
                    );
                }
                "UNTIL" => {
                    let clean = v.trim();
                    if let Ok(naive) = NaiveDateTime::parse_from_str(clean, "%Y%m%dT%H%M%SZ") {
                        until = Some(naive.and_utc().timestamp());
                    } else if let Ok(naive_d) = NaiveDate::parse_from_str(clean, "%Y%m%d") {
                        until = naive_d
                            .and_hms_opt(23, 59, 59)
                            .map(|dt| dt.and_utc().timestamp());
                    }
                }
                other => {
                    return Err(AppError::validation(format!(
                        "Unsupported RRULE property: {other}"
                    )))
                }
            }
        }

        let freq = freq.ok_or_else(|| AppError::validation("RRULE missing FREQ"))?;
        Ok(Self {
            freq,
            interval,
            by_weekday,
            until,
            count,
        })
    }
}

fn resolve_local_ts<Tz: TimeZone>(tz: &Tz, naive: NaiveDateTime) -> Option<i64> {
    match tz.from_local_datetime(&naive) {
        LocalResult::Single(dt) => Some(dt.timestamp()),
        LocalResult::Ambiguous(dt, _) => Some(dt.timestamp()),
        LocalResult::None => {
            // DST spring-forward gap: advance by 1 hour
            let shifted = naive + Duration::hours(1);
            tz.from_local_datetime(&shifted).earliest().map(|d| d.timestamp())
        }
    }
}

fn days_in_month(year: i32, month: u32) -> u32 {
    let next = if month == 12 {
        NaiveDate::from_ymd_opt(year + 1, 1, 1)
    } else {
        NaiveDate::from_ymd_opt(year, month + 1, 1)
    };
    next.and_then(|d| d.pred_opt()).map(|d| d.day()).unwrap_or(28)
}

/// Expands a `CalendarEvent` across `[range_start, range_end]` in timezone `tz`.
pub fn expand_occurrences<Tz: TimeZone>(
    event: &CalendarEvent,
    range_start: i64,
    range_end: i64,
    tz: &Tz,
) -> Vec<CalendarOccurrence> {
    let duration = (event.end_ts - event.start_ts).max(0);
    let mut out = Vec::new();

    let Some(rule_str) = event.rrule.as_deref().filter(|s| !s.trim().is_empty()) else {
        if event.end_ts >= range_start && event.start_ts <= range_end {
            out.push(CalendarOccurrence {
                event: event.clone(),
                occurrence_start: event.start_ts,
                occurrence_end: event.end_ts,
            });
        }
        return out;
    };

    let Ok(rule) = RepeatRule::parse_rrule_string(rule_str) else {
        if event.end_ts >= range_start && event.start_ts <= range_end {
            out.push(CalendarOccurrence {
                event: event.clone(),
                occurrence_start: event.start_ts,
                occurrence_end: event.end_ts,
            });
        }
        return out;
    };

    let Some(utc_start) = chrono::DateTime::<Utc>::from_timestamp(event.start_ts, 0) else {
        return out;
    };
    let local_start = utc_start.with_timezone(tz);
    let start_date = local_start.date_naive();
    let start_time = local_start.time();
    let interval = rule.interval.max(1);
    let max_emitted = rule.count.unwrap_or(5000);
    let mut emitted = 0u32;

    let mut push_if_valid = |occ_start: i64| -> bool {
        if let Some(until) = rule.until {
            if occ_start > until {
                return false;
            }
        }
        if occ_start > range_end {
            return false;
        }
        emitted += 1;
        if emitted > max_emitted {
            return false;
        }
        let occ_end = occ_start + duration;
        if occ_end >= range_start && occ_start <= range_end {
            out.push(CalendarOccurrence {
                event: event.clone(),
                occurrence_start: occ_start,
                occurrence_end: occ_end,
            });
        }
        emitted < max_emitted
    };

    match rule.freq {
        RepeatFreq::Daily => {
            let mut step = 0u64;
            loop {
                let Some(date) = start_date.checked_add_days(Days::new(step * interval as u64)) else {
                    break;
                };
                if let Some(ts) = resolve_local_ts(tz, date.and_time(start_time)) {
                    if !push_if_valid(ts) {
                        break;
                    }
                }
                step += 1;
                if step > 5000 {
                    break;
                }
            }
        }
        RepeatFreq::Weekly => {
            let weekdays: Vec<Weekday> = match &rule.by_weekday {
                Some(days) if !days.is_empty() => days.iter().map(|d| d.to_chrono()).collect(),
                _ => vec![start_date.weekday()],
            };
            // Find Monday of the start week
            let offset_from_mon = start_date.weekday().num_days_from_monday() as u64;
            let week0_monday = start_date - Days::new(offset_from_mon);
            let mut week_idx = 0u64;
            'outer: loop {
                let week_start = week0_monday + Days::new(week_idx * 7 * interval as u64);
                for d_off in 0u64..7 {
                    let candidate = week_start + Days::new(d_off);
                    if candidate < start_date {
                        continue;
                    }
                    if !weekdays.contains(&candidate.weekday()) {
                        continue;
                    }
                    if let Some(ts) = resolve_local_ts(tz, candidate.and_time(start_time)) {
                        if !push_if_valid(ts) {
                            break 'outer;
                        }
                    }
                }
                week_idx += 1;
                if week_idx > 1500 {
                    break;
                }
            }
        }
        RepeatFreq::Monthly => {
            let orig_day = start_date.day();
            let mut m_step = 0u32;
            loop {
                let total_months =
                    (start_date.year() * 12 + (start_date.month0() as i32)) + (m_step * interval) as i32;
                let year = total_months.div_euclid(12);
                let month = (total_months.rem_euclid(12) + 1) as u32;
                if orig_day <= days_in_month(year, month) {
                    if let Some(date) = NaiveDate::from_ymd_opt(year, month, orig_day) {
                        if let Some(ts) = resolve_local_ts(tz, date.and_time(start_time)) {
                            if !push_if_valid(ts) {
                                break;
                            }
                        }
                    }
                }
                m_step += 1;
                if m_step > 600 {
                    break;
                }
            }
        }
        RepeatFreq::Yearly => {
            let mut y_step = 0i32;
            loop {
                let year = start_date.year() + y_step * interval as i32;
                if let Some(date) = NaiveDate::from_ymd_opt(year, start_date.month(), start_date.day()) {
                    if let Some(ts) = resolve_local_ts(tz, date.and_time(start_time)) {
                        if !push_if_valid(ts) {
                            break;
                        }
                    }
                }
                y_step += 1;
                if y_step > 200 {
                    break;
                }
            }
        }
    }

    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::FixedOffset;

    fn sample_event(start_ts: i64, rrule: Option<&str>) -> CalendarEvent {
        CalendarEvent {
            id: "ev-1".into(),
            title: "Standup".into(),
            notes: "".into(),
            start_ts,
            end_ts: start_ts + 1800,
            all_day: false,
            color: "#7C9CFF".into(),
            reminders: vec![15],
            rrule: rrule.map(|s| s.to_string()),
            source: "local".into(),
            external_uid: None,
            created_at: start_ts,
            updated_at: start_ts,
        }
    }

    #[test]
    fn weekly_by_day_and_count_expands_accurately() {
        let tz = FixedOffset::east_opt(0).unwrap();
        // 2026-11-30 is Monday 09:00 UTC
        let start = tz
            .with_ymd_and_hms(2026, 11, 30, 9, 0, 0)
            .unwrap()
            .timestamp();
        let end_range = tz
            .with_ymd_and_hms(2026, 12, 31, 23, 59, 0)
            .unwrap()
            .timestamp();

        let ev = sample_event(start, Some("FREQ=WEEKLY;BYDAY=MO,WE;COUNT=4"));
        let occs = expand_occurrences(&ev, start, end_range, &tz);
        assert_eq!(occs.len(), 4);
        let dates: Vec<String> = occs
            .iter()
            .map(|o| {
                chrono::DateTime::<Utc>::from_timestamp(o.occurrence_start, 0)
                    .unwrap()
                    .format("%Y-%m-%d")
                    .to_string()
            })
            .collect();
        assert_eq!(
            dates,
            vec!["2026-11-30", "2026-12-02", "2026-12-07", "2026-12-09"]
        );
    }

    #[test]
    fn monthly_31st_skips_short_months() {
        let tz = FixedOffset::east_opt(0).unwrap();
        let start = tz
            .with_ymd_and_hms(2026, 1, 31, 10, 0, 0)
            .unwrap()
            .timestamp();
        let end_range = tz
            .with_ymd_and_hms(2026, 5, 31, 23, 59, 0)
            .unwrap()
            .timestamp();

        let ev = sample_event(start, Some("FREQ=MONTHLY;COUNT=3"));
        let occs = expand_occurrences(&ev, start, end_range, &tz);
        let dates: Vec<String> = occs
            .iter()
            .map(|o| {
                chrono::DateTime::<Utc>::from_timestamp(o.occurrence_start, 0)
                    .unwrap()
                    .format("%Y-%m-%d")
                    .to_string()
            })
            .collect();
        // Skips Feb (28 days) and Apr (30 days)
        assert_eq!(dates, vec!["2026-01-31", "2026-03-31", "2026-05-31"]);
    }

    #[test]
    fn rrule_roundtrip_parses_and_serializes() {
        let rule = RepeatRule {
            freq: RepeatFreq::Weekly,
            interval: 2,
            by_weekday: Some(vec![WeekdayShort::MO, WeekdayShort::FR]),
            until: Some(1800000000),
            count: Some(10),
        };
        let encoded = rule.to_rrule_string();
        let decoded = RepeatRule::parse_rrule_string(&encoded).unwrap();
        assert_eq!(decoded.freq, RepeatFreq::Weekly);
        assert_eq!(decoded.interval, 2);
        assert_eq!(
            decoded.by_weekday,
            Some(vec![WeekdayShort::MO, WeekdayShort::FR])
        );
        assert_eq!(decoded.count, Some(10));
        assert_eq!(decoded.until, Some(1800000000));
    }
}
