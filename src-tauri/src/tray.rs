use igris_core::error::AppError;
use igris_core::settings::set_setting;
use tauri::menu::{Menu, MenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Manager};

use crate::state::{load_voice_config_sync, AppState};

pub fn toggle_main_window(app: &AppHandle) {
    if let Some(win) = app.get_webview_window("main") {
        let is_visible = win.is_visible().unwrap_or(false);
        if is_visible {
            let _ = win.hide();
        } else {
            let _ = win.show();
            let _ = win.unminimize();
            let _ = win.set_focus();
        }
    }
}

pub fn show_main_window(app: &AppHandle) {
    if let Some(win) = app.get_webview_window("main") {
        let _ = win.show();
        let _ = win.unminimize();
        let _ = win.set_focus();
    }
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
