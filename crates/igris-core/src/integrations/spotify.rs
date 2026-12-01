use std::sync::Arc;

use async_trait::async_trait;
use serde_json::{json, Value};

use crate::agent::approval::ToolRisk;
use crate::agent::tools::{AgentTool, ToolContext, ToolOutput, ToolRegistry};
use crate::db::Database;
use crate::error::{AppError, AppResult};
use crate::integrations::apps::{detect_installed_apps, list_all_apps, spawn_detached};
use crate::integrations::SpotifyStatus;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SpotifyUriTarget {
    pub uri: String,
    pub is_direct_item: bool,
}

/// Finds the installed Spotify desktop executable from custom apps, standard installs, or Snap/Flatpak.
pub fn find_installed_spotify_executable(db: Option<&Database>) -> Option<String> {
    if let Some(db_ref) = db {
        if let Some(app) = list_all_apps(db_ref)
            .into_iter()
            .find(|a| a.id == "spotify" || a.name.eq_ignore_ascii_case("spotify"))
        {
            return Some(app.executable);
        }
    } else if let Some(app) = detect_installed_apps()
        .into_iter()
        .find(|a| a.id == "spotify")
    {
        return Some(app.executable);
    }

    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    {
        use std::path::PathBuf;
        let mut extra = vec![
            PathBuf::from("/snap/bin/spotify"),
            PathBuf::from("/var/lib/flatpak/exports/bin/com.spotify.Client"),
        ];
        if let Some(home) = dirs::home_dir() {
            extra.push(home.join(".local/share/flatpak/exports/bin/com.spotify.Client"));
        }
        if let Some(path) = extra.into_iter().find(|p| p.is_file()) {
            return Some(path.to_string_lossy().to_string());
        }
    }

    None
}

/// RFC 3986 percent-encoding using `%20` for spaces (Spotify desktop treats `+` as a literal plus).
pub fn percent_encode_spotify_search(query: &str) -> String {
    let mut out = String::with_capacity(query.len());
    for byte in query.as_bytes() {
        let is_unreserved = byte.is_ascii_alphanumeric() || matches!(*byte, b'-' | b'.' | b'_' | b'~');
        if is_unreserved {
            out.push(*byte as char);
        } else {
            out.push('%');
            out.push_str(&format!("{byte:02X}"));
        }
    }
    out
}

/// Converts a song/artist search query, `spotify:` URI, or `open.spotify.com` URL into a desktop URI.
pub fn build_spotify_desktop_uri(raw: &str) -> AppResult<SpotifyUriTarget> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(AppError::validation(
            "Provide a song, artist, playlist, Spotify URI, or Spotify link.",
        ));
    }

    let lower = trimmed.to_ascii_lowercase();
    if let Some(rest) = lower.strip_prefix("spotify:") {
        let orig_rest = &trimmed["spotify:".len()..];
        let uri = format!("spotify:{orig_rest}");
        let is_direct_item = !rest.starts_with("search:");
        return Ok(SpotifyUriTarget { uri, is_direct_item });
    }

    if lower.starts_with("http://") || lower.starts_with("https://") {
        if let Ok(parsed) = url::Url::parse(trimmed) {
            if let Some(host) = parsed.host_str().map(|h| h.to_ascii_lowercase()) {
                if host == "open.spotify.com" || host == "play.spotify.com" {
                    let mut segs: Vec<&str> = parsed
                        .path_segments()
                        .map(|s| s.filter(|p| !p.is_empty()).collect())
                        .unwrap_or_default();
                    if segs.first().is_some_and(|s| s.starts_with("intl-")) {
                        segs.remove(0);
                    }
                    if segs.len() >= 2 {
                        let kind = segs[0].to_ascii_lowercase();
                        let id = segs[1];
                        if matches!(
                            kind.as_str(),
                            "track" | "album" | "playlist" | "artist" | "episode" | "show"
                        ) && !id.is_empty()
                        {
                            return Ok(SpotifyUriTarget {
                                uri: format!("spotify:{kind}:{id}"),
                                is_direct_item: true,
                            });
                        }
                    }
                }
            }
        }
    }

    Ok(SpotifyUriTarget {
        uri: format!("spotify:search:{}", percent_encode_spotify_search(trimmed)),
        is_direct_item: false,
    })
}

/// Parses `gdbus call ... org.freedesktop.DBus.Properties.Get ... Metadata` output.
pub fn parse_mpris_metadata(raw: &str) -> (Option<String>, Option<String>, Option<String>) {
    let extract_quoted = |key: &str| -> Option<String> {
        let marker = format!("'{key}'");
        let pos = raw.find(&marker)?;
        let rest = &raw[pos + marker.len()..];
        let q1 = rest.find('\'')?;
        let after = &rest[q1 + 1..];
        let q2 = after.find('\'')?;
        let val = after[..q2].trim().to_string();
        (!val.is_empty()).then_some(val)
    };

    let title = extract_quoted("xesam:title");
    let album = extract_quoted("xesam:album");
    let artist = extract_quoted("xesam:artist");
    (title, artist, album)
}

/// Parses `gdbus` MPRIS Volume property (`(<0.75>,)` or `(0.75,)`) into a `0..=100` percentage.
pub fn parse_mpris_volume(raw: &str) -> Option<u8> {
    let cleaned: String = raw
        .chars()
        .map(|c| {
            if c.is_ascii_digit() || c == '.' || c == '-' {
                c
            } else {
                ' '
            }
        })
        .collect();
    let token = cleaned.split_whitespace().next()?;
    let val: f64 = token.parse().ok()?;
    if !val.is_finite() {
        return None;
    }
    Some((val.clamp(0.0, 1.0) * 100.0).round() as u8)
}

/// Parses Windows Spotify `MainWindowTitle` (`"Artist - Track"` vs idle `"Spotify Free"`).
pub fn parse_windows_spotify_title(title: &str) -> (Option<String>, Option<String>, bool) {
    let trimmed = title.trim();
    if trimmed.is_empty()
        || trimmed.eq_ignore_ascii_case("Spotify")
        || trimmed.eq_ignore_ascii_case("Spotify Free")
        || trimmed.eq_ignore_ascii_case("Spotify Premium")
    {
        return (None, None, false);
    }
    if let Some((artist, track)) = trimmed.split_once(" - ") {
        (
            Some(artist.trim().to_string()),
            Some(track.trim().to_string()),
            true,
        )
    } else {
        (None, Some(trimmed.to_string()), true)
    }
}

/// Parses macOS `osascript` output: `"running||playing||Track||Artist||Album||75"`.
pub fn parse_macos_spotify_state(
    raw: &str,
) -> (
    bool,
    bool,
    Option<String>,
    Option<String>,
    Option<String>,
    Option<u8>,
) {
    let parts: Vec<&str> = raw.trim().split("||").collect();
    let app_running = parts.first().is_some_and(|s| s.trim() == "running");
    if !app_running {
        return (false, false, None, None, None, None);
    }
    let is_playing = parts.get(1).is_some_and(|s| s.trim() == "playing");
    let non_empty = |idx: usize| -> Option<String> {
        parts
            .get(idx)
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
    };
    let track = non_empty(2);
    let artist = non_empty(3);
    let album = non_empty(4);
    let volume = parts
        .get(5)
        .and_then(|s| s.trim().parse::<u8>().ok())
        .map(|v| v.min(100));
    (true, is_playing, track, artist, album, volume)
}

fn local_spotify_status(db: Option<&Database>) -> SpotifyStatus {
    let executable = find_installed_spotify_executable(db);

    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    {
        use std::process::Command;
        let state_out = Command::new("gdbus")
            .args([
                "call",
                "--session",
                "--dest",
                "org.mpris.MediaPlayer2.spotify",
                "--object-path",
                "/org/mpris/MediaPlayer2",
                "--method",
                "org.freedesktop.DBus.Properties.Get",
                "org.mpris.MediaPlayer2.Player",
                "PlaybackStatus",
            ])
            .output();
        let state_ok = state_out.as_ref().is_ok_and(|o| o.status.success());
        let is_playing = state_out
            .ok()
            .filter(|o| o.status.success())
            .is_some_and(|o| String::from_utf8_lossy(&o.stdout).contains("Playing"));

        let (track, artist, album, volume) = if state_ok {
            let meta_out = Command::new("gdbus")
                .args([
                    "call",
                    "--session",
                    "--dest",
                    "org.mpris.MediaPlayer2.spotify",
                    "--object-path",
                    "/org/mpris/MediaPlayer2",
                    "--method",
                    "org.freedesktop.DBus.Properties.Get",
                    "org.mpris.MediaPlayer2.Player",
                    "Metadata",
                ])
                .output();
            let (t, a, al) = meta_out
                .ok()
                .filter(|o| o.status.success())
                .map(|o| parse_mpris_metadata(&String::from_utf8_lossy(&o.stdout)))
                .unwrap_or((None, None, None));

            let vol_out = Command::new("gdbus")
                .args([
                    "call",
                    "--session",
                    "--dest",
                    "org.mpris.MediaPlayer2.spotify",
                    "--object-path",
                    "/org/mpris/MediaPlayer2",
                    "--method",
                    "org.freedesktop.DBus.Properties.Get",
                    "org.mpris.MediaPlayer2.Player",
                    "Volume",
                ])
                .output();
            let vol = vol_out
                .ok()
                .filter(|o| o.status.success())
                .and_then(|o| parse_mpris_volume(&String::from_utf8_lossy(&o.stdout)));
            (t, a, al, vol)
        } else {
            (None, None, None, None)
        };

        let app_running = state_ok;
        let app_installed = executable.is_some() || app_running;

        return SpotifyStatus {
            app_installed,
            app_running,
            executable,
            is_playing,
            track,
            artist,
            album,
            volume,
            platform: "linux_mpris".to_string(),
        };
    }

    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        use std::process::Command;
        let mut cmd = Command::new("powershell");
        cmd.args([
            "-NoProfile",
            "-Command",
            "$p = Get-Process Spotify -ErrorAction SilentlyContinue; if ($p) { $t = ($p | Where-Object { $_.MainWindowTitle -ne '' } | Select-Object -First 1).MainWindowTitle; \"RUNNING||$t\" } else { 'STOPPED' }",
        ])
        .creation_flags(0x08000000);
        let raw = cmd
            .output()
            .ok()
            .filter(|o| o.status.success())
            .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
            .unwrap_or_default();

        let (app_running, artist, track, is_playing) = if let Some(title) = raw.strip_prefix("RUNNING||") {
            let (a, tr, playing) = parse_windows_spotify_title(title);
            (true, a, tr, playing)
        } else if raw == "RUNNING" {
            (true, None, None, false)
        } else {
            (false, None, None, false)
        };
        let app_installed = executable.is_some() || app_running;

        return SpotifyStatus {
            app_installed,
            app_running,
            executable,
            is_playing,
            track,
            artist,
            album: None,
            volume: None,
            platform: "windows_desktop".to_string(),
        };
    }

    #[cfg(target_os = "macos")]
    {
        use std::process::Command;
        let script = "if application \"Spotify\" is running then\n\
            tell application \"Spotify\"\n\
                try\n\
                    set tName to name of current track\n\
                    set tArtist to artist of current track\n\
                    set tAlbum to album of current track\n\
                on error\n\
                    set tName to \"\"\n\
                    set tArtist to \"\"\n\
                    set tAlbum to \"\"\n\
                end try\n\
                return \"running||\" & (player state as string) & \"||\" & tName & \"||\" & tArtist & \"||\" & tAlbum & \"||\" & (sound volume as string)\n\
            end tell\n\
        else\n\
            return \"stopped\"\n\
        end if";
        let raw = Command::new("osascript")
            .args(["-e", script])
            .output()
            .ok()
            .filter(|o| o.status.success())
            .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
            .unwrap_or_default();
        let (app_running, is_playing, track, artist, album, volume) =
            parse_macos_spotify_state(&raw);
        let app_installed = executable.is_some() || app_running;
        return SpotifyStatus {
            app_installed,
            app_running,
            executable,
            is_playing,
            track,
            artist,
            album,
            volume,
            platform: "macos_applescript".to_string(),
        };
    }
}

fn launch_local_spotify(db: Option<&Database>, uri_or_empty: Option<&str>) -> AppResult<()> {
    let exe = find_installed_spotify_executable(db);

    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    {
        if let Some(uri) = uri_or_empty {
            if spawn_detached("xdg-open", &[uri.to_string()]).is_ok() {
                return Ok(());
            }
            if let Some(ref path) = exe {
                return spawn_detached(path, &[uri.to_string()]);
            }
            return Err(AppError::not_found(
                "Could not open Spotify URI via xdg-open and no Spotify desktop app was found.",
            ));
        }
        if let Some(ref path) = exe {
            return spawn_detached(path, &[]);
        }
        return spawn_detached("xdg-open", &["spotify:".to_string()]);
    }

    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        use std::process::Command;

        if let Some(uri) = uri_or_empty {
            let escaped = uri.replace('\'', "''");
            let mut cmd = Command::new("powershell");
            cmd.args([
                "-NoProfile",
                "-Command",
                &format!("Start-Process '{escaped}'"),
            ])
            .creation_flags(0x08000000);
            let out = cmd
                .output()
                .map_err(|e| AppError::io(format!("Failed to launch Spotify URI: {e}")))?;
            if !out.status.success() {
                let err = String::from_utf8_lossy(&out.stderr);
                return Err(AppError::io(format!("Failed to open Spotify URI '{uri}': {err}")));
            }
            return Ok(());
        }
        if let Some(ref path) = exe {
            return spawn_detached(path, &[]);
        }
        let mut cmd = Command::new("powershell");
        cmd.args(["-NoProfile", "-Command", "Start-Process 'spotify:'"])
            .creation_flags(0x08000000);
        let out = cmd
            .output()
            .map_err(|e| AppError::io(format!("Failed to launch Spotify: {e}")))?;
        if !out.status.success() {
            return Err(AppError::not_found(
                "Spotify desktop app was not found on this machine.",
            ));
        }
        return Ok(());
    }

    #[cfg(target_os = "macos")]
    {
        if let Some(uri) = uri_or_empty {
            return spawn_detached("open", &[uri.to_string()]);
        }
        if let Some(ref path) = exe {
            return spawn_detached(path, &[]);
        }
        return spawn_detached("open", &["-a".into(), "Spotify".into()]);
    }
}

fn local_spotify_control(
    db: Option<&Database>,
    action: &str,
    query: Option<&str>,
    volume: Option<u8>,
) -> AppResult<Value> {
    if action == "open" {
        launch_local_spotify(db, None)?;
        return Ok(json!({
            "ok": true,
            "mode": "local_desktop",
            "action": "open",
        }));
    }

    if action == "play_query" {
        let q = query
            .map(|s| s.trim())
            .filter(|s| !s.is_empty())
            .ok_or_else(|| {
                AppError::validation(
                    "Provide 'query' (song, artist, album, Spotify URI, or open.spotify.com link).",
                )
            })?;
        let target = build_spotify_desktop_uri(q)?;

        #[cfg(not(any(target_os = "windows", target_os = "macos")))]
        {
            use std::process::Command;
            if target.is_direct_item {
                let out = Command::new("gdbus")
                    .args([
                        "call",
                        "--session",
                        "--dest",
                        "org.mpris.MediaPlayer2.spotify",
                        "--object-path",
                        "/org/mpris/MediaPlayer2",
                        "--method",
                        "org.mpris.MediaPlayer2.Player.OpenUri",
                        &target.uri,
                    ])
                    .output();
                if out.is_ok_and(|o| o.status.success()) {
                    return Ok(json!({
                        "ok": true,
                        "mode": "local_desktop",
                        "action": "play_query",
                        "query": q,
                        "uri": target.uri,
                        "direct_play": true,
                    }));
                }
            }
        }

        #[cfg(target_os = "macos")]
        {
            use std::process::Command;
            if target.is_direct_item {
                let escaped = target.uri.replace('\\', "\\\\").replace('"', "\\\"");
                let script = format!("tell application \"Spotify\" to play track \"{escaped}\"");
                let out = Command::new("osascript").args(["-e", &script]).output();
                if out.is_ok_and(|o| o.status.success()) {
                    return Ok(json!({
                        "ok": true,
                        "mode": "local_desktop",
                        "action": "play_query",
                        "query": q,
                        "uri": target.uri,
                        "direct_play": true,
                    }));
                }
            }
        }

        launch_local_spotify(db, Some(&target.uri))?;
        return Ok(json!({
            "ok": true,
            "mode": "local_desktop",
            "action": "play_query",
            "query": q,
            "uri": target.uri,
            "direct_play": target.is_direct_item,
        }));
    }

    if action == "volume" {
        let pct = volume
            .ok_or_else(|| AppError::validation("Provide 'volume' (0-100)."))?
            .min(100);

        #[cfg(not(any(target_os = "windows", target_os = "macos")))]
        {
            use std::process::Command;
            let vol_double = format!("<double {:.2}>", f64::from(pct) / 100.0);
            let out = Command::new("gdbus")
                .args([
                    "call",
                    "--session",
                    "--dest",
                    "org.mpris.MediaPlayer2.spotify",
                    "--object-path",
                    "/org/mpris/MediaPlayer2",
                    "--method",
                    "org.freedesktop.DBus.Properties.Set",
                    "org.mpris.MediaPlayer2.Player",
                    "Volume",
                    &vol_double,
                ])
                .output()
                .map_err(|e| AppError::io(format!("Failed to set Spotify MPRIS volume: {e}")))?;
            if !out.status.success() {
                let err = String::from_utf8_lossy(&out.stderr);
                return Err(AppError::not_found(format!(
                    "Spotify desktop app is not running or rejected volume control ({err})."
                )));
            }
            return Ok(json!({
                "ok": true,
                "mode": "local_desktop",
                "action": "volume",
                "volume": pct,
                "scope": "spotify_app",
            }));
        }

        #[cfg(target_os = "macos")]
        {
            use std::process::Command;
            let script = format!("tell application \"Spotify\" to set sound volume to {pct}");
            let out = Command::new("osascript")
                .args(["-e", &script])
                .output()
                .map_err(|e| AppError::io(format!("Failed to set macOS Spotify volume: {e}")))?;
            if !out.status.success() {
                return Err(AppError::io("macOS Spotify volume AppleScript failed."));
            }
            return Ok(json!({
                "ok": true,
                "mode": "local_desktop",
                "action": "volume",
                "volume": pct,
                "scope": "spotify_app",
            }));
        }

        #[cfg(target_os = "windows")]
        {
            use std::os::windows::process::CommandExt;
            use std::process::Command;
            // Windows does not expose per-app Spotify volume via MPRIS/AppleScript; set system volume steps (2% each).
            let up_steps = pct / 2;
            let ps = format!(
                "$sig='[DllImport(\"user32.dll\")] public static extern void keybd_event(byte bVk, byte bScan, int dwFlags, int dwExtraInfo);'; \
                 $t=Add-Type -MemberDefinition $sig -Name VolKey -Namespace Igris -PassThru; \
                 for ($i=0; $i -lt 50; $i++) {{ $t::keybd_event(0xAE,0,0,0); $t::keybd_event(0xAE,0,2,0); }} \
                 for ($i=0; $i -lt {up_steps}; $i++) {{ $t::keybd_event(0xAF,0,0,0); $t::keybd_event(0xAF,0,2,0); }}"
            );
            let mut cmd = Command::new("powershell");
            cmd.args(["-NoProfile", "-Command", &ps])
                .creation_flags(0x08000000);
            let out = cmd
                .output()
                .map_err(|e| AppError::io(format!("Failed to set Windows volume: {e}")))?;
            if !out.status.success() {
                return Err(AppError::io("Windows volume key control failed."));
            }
            return Ok(json!({
                "ok": true,
                "mode": "local_desktop",
                "action": "volume",
                "volume": pct,
                "scope": "system_audio",
            }));
        }
    }

    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    {
        use std::process::Command;
        let method = match action {
            "play" => "org.mpris.MediaPlayer2.Player.Play",
            "pause" => "org.mpris.MediaPlayer2.Player.Pause",
            "toggle" => "org.mpris.MediaPlayer2.Player.PlayPause",
            "next" => "org.mpris.MediaPlayer2.Player.Next",
            "previous" => "org.mpris.MediaPlayer2.Player.Previous",
            _ => {
                return Err(AppError::validation(format!(
                    "Unsupported Spotify desktop action '{action}'."
                )));
            }
        };
        let out = Command::new("gdbus")
            .args([
                "call",
                "--session",
                "--dest",
                "org.mpris.MediaPlayer2.spotify",
                "--object-path",
                "/org/mpris/MediaPlayer2",
                "--method",
                method,
            ])
            .output()
            .map_err(|e| AppError::io(format!("Failed to call Spotify MPRIS: {e}")))?;

        if !out.status.success() {
            if action == "play" || action == "toggle" {
                launch_local_spotify(db, None)?;
                return Ok(json!({
                    "ok": true,
                    "mode": "local_desktop",
                    "action": action,
                    "launched": true,
                }));
            }
            let err = String::from_utf8_lossy(&out.stderr);
            return Err(AppError::not_found(format!(
                "Spotify desktop app is not running ({err})."
            )));
        }
        return Ok(json!({
            "ok": true,
            "mode": "local_desktop",
            "action": action,
        }));
    }

    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        use std::process::Command;

        let st = local_spotify_status(db);
        if !st.app_running {
            if action == "play" || action == "toggle" {
                launch_local_spotify(db, None)?;
                return Ok(json!({
                    "ok": true,
                    "mode": "local_desktop",
                    "action": action,
                    "launched": true,
                }));
            }
            return Err(AppError::not_found(
                "Spotify desktop app is not running. Open Spotify first.",
            ));
        }
        if action == "play" && st.is_playing {
            return Ok(json!({
                "ok": true,
                "mode": "local_desktop",
                "action": "play",
                "already_playing": true,
            }));
        }
        if action == "pause" && !st.is_playing {
            return Ok(json!({
                "ok": true,
                "mode": "local_desktop",
                "action": "pause",
                "already_paused": true,
            }));
        }

        let (app_cmd, vk) = match action {
            "play" | "pause" | "toggle" => (14u32 << 16, "0xB3"), // APPCOMMAND_MEDIA_PLAY_PAUSE / VK_MEDIA_PLAY_PAUSE
            "next" => (11u32 << 16, "0xB0"),                      // APPCOMMAND_MEDIA_NEXTTRACK / VK_MEDIA_NEXT_TRACK
            "previous" => (12u32 << 16, "0xB1"),                  // APPCOMMAND_MEDIA_PREVIOUSTRACK / VK_MEDIA_PREV_TRACK
            _ => {
                return Err(AppError::validation(format!(
                    "Unsupported Spotify desktop action '{action}'."
                )));
            }
        };

        let ps = format!(
            "$sig='[DllImport(\"user32.dll\")] public static extern bool PostMessageW(IntPtr hWnd, uint Msg, IntPtr wParam, IntPtr lParam); [DllImport(\"user32.dll\")] public static extern void keybd_event(byte bVk, byte bScan, int dwFlags, int dwExtraInfo);'; \
             $t=Add-Type -MemberDefinition $sig -Name SpotifyCtl -Namespace Igris -PassThru; \
             $hwnd=(Get-Process Spotify -ErrorAction SilentlyContinue | Where-Object {{ $_.MainWindowHandle -ne [IntPtr]::Zero }} | Select-Object -First 1).MainWindowHandle; \
             if ($hwnd -and $hwnd -ne [IntPtr]::Zero) {{ $t::PostMessageW($hwnd, 0x0319, [IntPtr]::Zero, [IntPtr]{app_cmd}) | Out-Null }} \
             else {{ $t::keybd_event({vk}, 0, 0, 0); $t::keybd_event({vk}, 0, 2, 0) }}"
        );
        let mut cmd = Command::new("powershell");
        cmd.args(["-NoProfile", "-Command", &ps])
            .creation_flags(0x08000000);
        let out = cmd
            .output()
            .map_err(|e| AppError::io(format!("Failed to control Windows Spotify: {e}")))?;
        if !out.status.success() {
            return Err(AppError::io("Windows Spotify playback control failed."));
        }
        return Ok(json!({
            "ok": true,
            "mode": "local_desktop",
            "action": action,
        }));
    }

    #[cfg(target_os = "macos")]
    {
        use std::process::Command;
        let st = local_spotify_status(db);
        if !st.app_running && (action == "play" || action == "toggle") {
            launch_local_spotify(db, None)?;
            return Ok(json!({
                "ok": true,
                "mode": "local_desktop",
                "action": action,
                "launched": true,
            }));
        }
        let script = match action {
            "play" => "tell application \"Spotify\" to play",
            "pause" => "tell application \"Spotify\" to pause",
            "toggle" => "tell application \"Spotify\" to playpause",
            "next" => "tell application \"Spotify\" to next track",
            "previous" => "tell application \"Spotify\" to previous track",
            _ => {
                return Err(AppError::validation(format!(
                    "Unsupported Spotify desktop action '{action}'."
                )));
            }
        };
        let out = Command::new("osascript")
            .args(["-e", script])
            .output()
            .map_err(|e| AppError::io(format!("Failed to control macOS Spotify: {e}")))?;
        if !out.status.success() {
            let err = String::from_utf8_lossy(&out.stderr);
            return Err(AppError::io(format!("macOS Spotify AppleScript failed: {err}")));
        }
        Ok(json!({
            "ok": true,
            "mode": "local_desktop",
            "action": action,
        }))
    }
}

pub async fn get_spotify_status(db: &Database) -> AppResult<SpotifyStatus> {
    let db_c = db.clone();
    tokio::task::spawn_blocking(move || local_spotify_status(Some(&db_c)))
        .await
        .map_err(|e| AppError::internal(e.to_string()))
}

pub fn validate_spotify_action(action: &str) -> AppResult<&'static str> {
    match action.trim().to_lowercase().as_str() {
        "open" => Ok("open"),
        "play" => Ok("play"),
        "pause" => Ok("pause"),
        "toggle" => Ok("toggle"),
        "next" => Ok("next"),
        "previous" => Ok("previous"),
        "play_query" => Ok("play_query"),
        "volume" => Ok("volume"),
        other => Err(AppError::validation(format!(
            "Unsupported Spotify action '{other}'. Allowed: open, play, pause, toggle, next, previous, play_query, volume."
        ))),
    }
}

pub async fn control_spotify(
    db: &Database,
    raw_action: &str,
    query: Option<&str>,
    volume: Option<u8>,
) -> AppResult<Value> {
    let action = validate_spotify_action(raw_action)?;
    let query_owned = query.map(|s| s.to_string());
    let db_c = db.clone();
    tokio::task::spawn_blocking(move || {
        local_spotify_control(Some(&db_c), action, query_owned.as_deref(), volume)
    })
    .await
    .map_err(|e| AppError::internal(e.to_string()))?
}

pub fn register_spotify_tools(registry: &mut ToolRegistry) {
    registry.register(Arc::new(SpotifyStatusTool));
    registry.register(Arc::new(SpotifyControlTool));
}

struct SpotifyStatusTool;

#[async_trait]
impl AgentTool for SpotifyStatusTool {
    fn name(&self) -> &'static str {
        "spotify_status"
    }
    fn description(&self) -> &'static str {
        "Check installed Spotify desktop app status, whether it is running/playing, and the current track/artist."
    }
    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {}
        })
    }
    fn risk(&self) -> ToolRisk {
        ToolRisk::ReadOnly
    }
    async fn execute(&self, ctx: &ToolContext, _args: Value) -> AppResult<ToolOutput> {
        let status = get_spotify_status(&ctx.db).await?;
        Ok(ToolOutput::clean(json!({ "status": status }).to_string()))
    }
}

struct SpotifyControlTool;

#[async_trait]
impl AgentTool for SpotifyControlTool {
    fn name(&self) -> &'static str {
        "spotify_control"
    }
    fn description(&self) -> &'static str {
        "Control the installed Spotify desktop app directly (open, play, pause, toggle, next, previous, play_query with a song/artist name or spotify:/open.spotify.com link, volume 0-100)."
    }
    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "required": ["action"],
            "properties": {
                "action": {
                    "type": "string",
                    "enum": ["open", "play", "pause", "toggle", "next", "previous", "play_query", "volume"]
                },
                "query": {
                    "type": "string",
                    "description": "Song/artist search text, spotify: URI, or open.spotify.com URL (for play_query)"
                },
                "volume": {
                    "type": "integer",
                    "description": "Volume 0-100 (for volume action)"
                }
            }
        })
    }
    fn risk(&self) -> ToolRisk {
        ToolRisk::LowSideEffect
    }
    fn summarize(&self, args: &Value) -> String {
        let action = args.get("action").and_then(|v| v.as_str()).unwrap_or("");
        if let Some(q) = args.get("query").and_then(|v| v.as_str()) {
            return format!("Spotify {action}: \"{q}\"");
        }
        format!("Spotify action: {action}")
    }
    async fn execute(&self, ctx: &ToolContext, args: Value) -> AppResult<ToolOutput> {
        let action = args
            .get("action")
            .and_then(|v| v.as_str())
            .ok_or_else(|| AppError::validation("Missing 'action'"))?;
        let query = args.get("query").and_then(|v| v.as_str());
        let volume = args
            .get("volume")
            .and_then(|v| v.as_u64())
            .map(|n| n.min(100) as u8);
        let res = control_spotify(&ctx.db, action, query, volume).await?;
        Ok(ToolOutput::clean(res.to_string()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::integrations::IntegrationSettings;

    #[test]
    fn builds_spotify_desktop_uris_and_percent_encodes_search() {
        assert_eq!(
            build_spotify_desktop_uri("Blinding Lights").unwrap(),
            SpotifyUriTarget {
                uri: "spotify:search:Blinding%20Lights".to_string(),
                is_direct_item: false,
            }
        );
        assert_eq!(
            build_spotify_desktop_uri("https://open.spotify.com/track/0VjIjW4GlUZAMYd2vXMi3b?si=abc")
                .unwrap(),
            SpotifyUriTarget {
                uri: "spotify:track:0VjIjW4GlUZAMYd2vXMi3b".to_string(),
                is_direct_item: true,
            }
        );
        assert_eq!(
            build_spotify_desktop_uri(
                "https://open.spotify.com/intl-en/playlist/37i9dQZF1DXcBWIGoYBM5M"
            )
            .unwrap(),
            SpotifyUriTarget {
                uri: "spotify:playlist:37i9dQZF1DXcBWIGoYBM5M".to_string(),
                is_direct_item: true,
            }
        );
        assert_eq!(
            build_spotify_desktop_uri("spotify:album:4aawyAB9vmqN3uQ7FjRGTy").unwrap(),
            SpotifyUriTarget {
                uri: "spotify:album:4aawyAB9vmqN3uQ7FjRGTy".to_string(),
                is_direct_item: true,
            }
        );
        assert!(build_spotify_desktop_uri("   ").is_err());
    }

    #[test]
    fn parses_mpris_metadata_and_volume() {
        let sample = r#"({'mpris:trackid': <'/com/spotify/track/1'>, 'xesam:album': <'Random Access Memories'>, 'xesam:artist': <['Daft Punk']>, 'xesam:title': <'Instant Crush'>},)"#;
        let (title, artist, album) = parse_mpris_metadata(sample);
        assert_eq!(title.as_deref(), Some("Instant Crush"));
        assert_eq!(artist.as_deref(), Some("Daft Punk"));
        assert_eq!(album.as_deref(), Some("Random Access Memories"));

        assert_eq!(parse_mpris_volume("(<0.75>,)"), Some(75));
        assert_eq!(parse_mpris_volume("(1.0,)"), Some(100));
        assert_eq!(parse_mpris_volume("(<0.0>,)"), Some(0));
    }

    #[test]
    fn parses_windows_and_macos_spotify_status() {
        assert_eq!(
            parse_windows_spotify_title("The Weeknd - Blinding Lights"),
            (
                Some("The Weeknd".to_string()),
                Some("Blinding Lights".to_string()),
                true
            )
        );
        assert_eq!(parse_windows_spotify_title("Spotify Free"), (None, None, false));
        assert_eq!(parse_windows_spotify_title("Spotify Premium"), (None, None, false));
        assert_eq!(parse_windows_spotify_title(""), (None, None, false));

        assert_eq!(
            parse_macos_spotify_state(
                "running||playing||Instant Crush||Daft Punk||Random Access Memories||68"
            ),
            (
                true,
                true,
                Some("Instant Crush".to_string()),
                Some("Daft Punk".to_string()),
                Some("Random Access Memories".to_string()),
                Some(68)
            )
        );
        assert_eq!(
            parse_macos_spotify_state("stopped"),
            (false, false, None, None, None, None)
        );
    }

    #[test]
    fn validates_spotify_actions() {
        assert_eq!(validate_spotify_action("Play_Query").unwrap(), "play_query");
        assert_eq!(validate_spotify_action("open").unwrap(), "open");
        assert_eq!(validate_spotify_action("volume").unwrap(), "volume");
        assert!(validate_spotify_action("queue").is_err());
        assert!(validate_spotify_action("invalid_action").is_err());
    }

    #[test]
    fn old_integration_settings_with_spotify_client_id_still_deserializes() {
        let legacy_json = r#"{
            "os_fs_access_enabled": true,
            "preferred_browser": "chrome",
            "default_code_editor": "vscode",
            "spotify_client_id": "legacy_dev_client_id_123"
        }"#;
        let parsed: IntegrationSettings = serde_json::from_str(legacy_json).unwrap();
        assert!(parsed.os_fs_access_enabled);
        assert_eq!(parsed.preferred_browser, "chrome");
        assert_eq!(parsed.default_code_editor, "vscode");
    }
}
