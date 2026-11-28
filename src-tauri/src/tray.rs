use std::sync::atomic::{AtomicU64, Ordering};

use igris_core::error::AppError;
use igris_core::settings::set_setting;
use tauri::menu::{Menu, MenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Manager, UserAttentionType};

use crate::state::{load_voice_config_sync, AppState};

static SHOW_SEQ: AtomicU64 = AtomicU64::new(0);

pub fn hide_main_window(app: &AppHandle) {
    SHOW_SEQ.fetch_add(1, Ordering::SeqCst);
    if let Some(win) = app.get_webview_window("main") {
        let _ = win.set_always_on_top(false);
        let _ = win.hide();
    }
}

pub fn toggle_main_window(app: &AppHandle) {
    if let Some(win) = app.get_webview_window("main") {
        let is_visible = win.is_visible().unwrap_or(false);
        if is_visible {
            hide_main_window(app);
        } else {
            show_main_window(app);
        }
    }
}

pub fn show_main_window(app: &AppHandle) {
    let Some(win) = app.get_webview_window("main") else {
        tracing::warn!("show_main_window: main window not found");
        return;
    };

    let seq = SHOW_SEQ.fetch_add(1, Ordering::SeqCst) + 1;
    let _ = win.unminimize();
    if let Err(err) = win.show() {
        tracing::warn!(error = %err, "win.show() failed");
    }
    let _ = win.set_always_on_top(true);
    let _ = win.set_focus();

    // On Linux/Wayland & GTK3, `win.show()` / `win.unminimize()` queue async GLib requests,
    // so an immediate `set_focus()` can be dropped while `get_visible()` is still false.
    let app_c = app.clone();
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(std::time::Duration::from_millis(90)).await;
        if SHOW_SEQ.load(Ordering::SeqCst) != seq {
            return;
        }
        if let Some(w) = app_c.get_webview_window("main") {
            let _ = w.unminimize();
            let _ = w.show();
            let _ = w.set_focus();
            if !w.is_focused().unwrap_or(false) {
                let _ = w.request_user_attention(Some(UserAttentionType::Informational));
            }
        }

        tokio::time::sleep(std::time::Duration::from_millis(180)).await;
        if SHOW_SEQ.load(Ordering::SeqCst) != seq {
            return;
        }
        if let Some(w) = app_c.get_webview_window("main") {
            let _ = w.set_always_on_top(false);
            if !w.is_focused().unwrap_or(false) {
                let _ = w.set_focus();
            }
        }
    });
}

pub fn setup_tray(app: &AppHandle) -> tauri::Result<()> {
    let toggle_item = MenuItem::with_id(app, "toggle", "Show / Hide Igris", true, None::<&str>)?;
    let wake_item = MenuItem::with_id(app, "toggle_wake", "Toggle Wake Word (Hey Igris)", true, None::<&str>)?;
    let quit_item = MenuItem::with_id(app, "quit", "Quit Igris", true, None::<&str>)?;
    let menu = Menu::with_items(app, &[&toggle_item, &wake_item, &quit_item])?;

    let mut builder = TrayIconBuilder::with_id("igris-tray")
        .menu(&menu)
        .tooltip("Igris")
        .on_menu_event(|app, event| match event.id.as_ref() {
            "toggle" => toggle_main_window(app),
            "toggle_wake" => {
                let app_c = app.clone();
                tauri::async_runtime::spawn(async move {
                    let st = app_c.state::<AppState>();
                    let Ok(db) = st.require_db() else {
                        return;
                    };
                    if let Ok(Ok(cfg)) = tokio::task::spawn_blocking(move || {
                        let mut cfg = load_voice_config_sync(&db);
                        cfg.wake_enabled = !cfg.wake_enabled;
                        set_setting(&db, "voice_config", &serde_json::to_value(&cfg)?)?;
                        Ok::<_, AppError>(cfg)
                    })
                    .await
                    {
                        if cfg.wake_enabled {
                            st.voice_ctrl.start_wake_loop(cfg);
                        } else {
                            st.voice_ctrl.stop();
                        }
                    }
                });
            }
            "quit" => app.exit(0),
            _ => {}
        })
        .on_tray_icon_event(|tray, event| {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = event
            {
                toggle_main_window(tray.app_handle());
            }
        });

    if let Some(icon) = app.default_window_icon() {
        builder = builder.icon(icon.clone());
    }

    builder.build(app)?;
    Ok(())
}
