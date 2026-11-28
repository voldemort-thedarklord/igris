use igris_core::calendar::WindowsCalendarSyncStatus;
use igris_core::db::Database;

#[cfg(windows)]
pub fn sync_windows_calendar(db: &Database) -> WindowsCalendarSyncStatus {
    use igris_core::calendar::{
        create_event, find_event_by_external_uid, list_raw_events, set_event_external_uid,
        update_event, EventInput,
    };
    use windows::core::HSTRING;
    use windows::ApplicationModel::Appointments::{
        Appointment, AppointmentManager, AppointmentStoreAccessType,
    };
    use windows::Foundation::DateTime as WinDateTime;

    let store_res = AppointmentManager::RequestStoreAsync(
        AppointmentStoreAccessType::AppCalendarsReadWrite,
    );
    let store = match store_res.and_then(|op| op.get()) {
        Ok(s) => s,
        Err(e) => {
            return WindowsCalendarSyncStatus {
                supported: true,
                available: false,
                message: format!(
                    "Windows Appointments API unavailable for unpackaged desktop apps ({e}). Use ICS import/export or Open in Windows Calendar."
                ),
                pushed: 0,
                pulled: 0,
            };
        }
    };

    let calendars = match store.FindAppointmentCalendarsAsync().and_then(|op| op.get()) {
        Ok(c) => c,
        Err(e) => {
            return WindowsCalendarSyncStatus {
                supported: true,
                available: false,
                message: format!("Failed to enumerate Windows calendars: {e}"),
                pushed: 0,
                pulled: 0,
            };
        }
    };

    let mut igris_cal = None;
    if let Ok(len) = calendars.Size() {
        for i in 0..len {
            if let Ok(cal) = calendars.GetAt(i) {
                if let Ok(name) = cal.DisplayName() {
                    if name == "Igris" {
                        igris_cal = Some(cal);
                        break;
                    }
                }
            }
        }
    }

    let cal = match igris_cal {
        Some(c) => c,
        None => match store
            .CreateAppointmentCalendarAsync(&HSTRING::from("Igris"))
            .and_then(|op| op.get())
        {
            Ok(c) => c,
            Err(e) => {
                return WindowsCalendarSyncStatus {
                    supported: true,
                    available: false,
                    message: format!("Failed to create Igris Windows calendar: {e}"),
                    pushed: 0,
                    pulled: 0,
                };
            }
        },
    };

    let mut pushed = 0usize;
    if let Ok(events) = list_raw_events(db) {
        for ev in events
            .into_iter()
            .filter(|e| e.source == "local" && e.external_uid.is_none())
        {
            if let Ok(appt) = Appointment::new() {
                let _ = appt.SetSubject(&HSTRING::from(ev.title.as_str()));
                let _ = appt.SetDetails(&HSTRING::from(ev.notes.as_str()));
                // Windows FILETIME: 100ns intervals since 1601-01-01
                const UNIX_EPOCH_FILETIME: i64 = 116_444_736_000_000_000;
                let start_ft = UNIX_EPOCH_FILETIME + ev.start_ts * 10_000_000;
                let _ = appt.SetStartTime(WinDateTime {
                    UniversalTime: start_ft,
                });
                let dur_100ns = (ev.end_ts - ev.start_ts).max(1800) * 10_000_000;
                let _ = appt.SetDuration(windows::Foundation::TimeSpan {
                    Duration: dur_100ns,
                });
                let _ = appt.SetAllDay(ev.all_day);
                if let Ok(op) = cal.SaveAppointmentAsync(&appt) {
                    if op.get().is_ok() {
                        if let Ok(local_id) = appt.LocalId() {
                            let _ = set_event_external_uid(db, &ev.id, &local_id.to_string());
                        }
                        pushed += 1;
                    }
                }
            }
        }
    }

    let mut pulled = 0usize;
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    const UNIX_EPOCH_FILETIME: i64 = 116_444_736_000_000_000;
    let range_start = WinDateTime {
        UniversalTime: UNIX_EPOCH_FILETIME + (now - 90 * 86400) * 10_000_000,
    };
    let range_len = windows::Foundation::TimeSpan {
        Duration: 180 * 86400 * 10_000_000,
    };
    if let Ok(op) = store.FindAppointmentsAsync(range_start, range_len) {
        if let Ok(list) = op.get() {
            if let Ok(size) = list.Size() {
                for i in 0..size {
                    if let Ok(appt) = list.GetAt(i) {
                        let uid = appt
                            .LocalId()
                            .map(|s| s.to_string())
                            .unwrap_or_default();
                        if uid.is_empty() {
                            continue;
                        }
                        let title = appt
                            .Subject()
                            .map(|s| s.to_string())
                            .unwrap_or_else(|_| "Windows Event".to_string());
                        let start_ts = appt
                            .StartTime()
                            .map(|t| (t.UniversalTime - UNIX_EPOCH_FILETIME) / 10_000_000)
                            .unwrap_or(now);
                        let dur_s = appt
                            .Duration()
                            .map(|d| d.Duration / 10_000_000)
                            .unwrap_or(3600);
                        let all_day = appt.AllDay().unwrap_or(false);
                        let input = EventInput {
                            title,
                            notes: appt.Details().map(|s| s.to_string()).unwrap_or_default(),
                            start_ts,
                            end_ts: start_ts + dur_s.max(0),
                            all_day,
                            color: "#7C9CFF".to_string(),
                            reminders: vec![15],
                            rrule: None,
                        };
                        if let Ok(Some(existing)) =
                            find_event_by_external_uid(db, "windows", &uid)
                        {
                            if update_event(db, &existing.id, input).is_ok() {
                                pulled += 1;
                            }
                        } else if create_event(db, input, "windows", Some(&uid)).is_ok() {
                            pulled += 1;
                        }
                    }
                }
            }
        }
    }

    WindowsCalendarSyncStatus {
        supported: true,
        available: true,
        message: format!("Synced with Windows Calendar (pushed {pushed}, pulled {pulled})."),
        pushed,
        pulled,
    }
}

#[cfg(not(windows))]
pub fn sync_windows_calendar(_db: &Database) -> WindowsCalendarSyncStatus {
    WindowsCalendarSyncStatus {
        supported: false,
        available: false,
        message: "Windows Appointments API is only available on Windows. Use ICS import/export on this platform.".to_string(),
        pushed: 0,
        pulled: 0,
    }
}
