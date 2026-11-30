use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use async_trait::async_trait;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use rand::RngCore;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

use crate::agent::approval::ToolRisk;
use crate::agent::tools::{AgentTool, ToolContext, ToolOutput, ToolRegistry};
use crate::db::Database;
use crate::error::{AppError, AppResult, ErrorKind};

fn spotify_auth_err(message: impl Into<String>) -> AppError {
    AppError::new(ErrorKind::PermissionDenied, message)
}
use crate::integrations::apps::{detect_installed_apps, spawn_detached};
use crate::integrations::browser::open_url_in_browser;
use crate::integrations::{load_integration_settings, SpotifyStatus};
use crate::secrets::{SecretStore, KEYRING_SERVICE};

pub const SPOTIFY_REDIRECT_URI: &str = "http://127.0.0.1:43821/callback";
const SPOTIFY_CALLBACK_BIND: &str = "127.0.0.1:43821";
const SPOTIFY_SECRET_USER: &str = "spotify-tokens";
const SPOTIFY_SCOPES: &str =
    "user-read-playback-state user-modify-playback-state user-read-currently-playing playlist-read-private user-read-private";

#[derive(Debug, Clone, Serialize, Deserialize)]
struct SpotifyTokens {
    client_id: String,
    access_token: String,
    refresh_token: String,
    expires_at: u64,
}

fn now_epoch_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// Generates a `(code_verifier, code_challenge)` pair for OAuth 2.0 PKCE (`S256`).
pub fn generate_pkce_pair() -> (String, String) {
    let mut raw = [0u8; 48];
    rand::thread_rng().fill_bytes(&mut raw);
    let verifier = URL_SAFE_NO_PAD.encode(raw);
    let digest = Sha256::digest(verifier.as_bytes());
    let challenge = URL_SAFE_NO_PAD.encode(digest);
    (verifier, challenge)
}

pub fn build_spotify_authorize_url(client_id: &str, code_challenge: &str, state: &str) -> String {
    let mut ser = url::form_urlencoded::Serializer::new(String::new());
    ser.append_pair("response_type", "code")
        .append_pair("client_id", client_id.trim())
        .append_pair("scope", SPOTIFY_SCOPES)
        .append_pair("redirect_uri", SPOTIFY_REDIRECT_URI)
        .append_pair("state", state)
        .append_pair("code_challenge_method", "S256")
        .append_pair("code_challenge", code_challenge);
    format!("https://accounts.spotify.com/authorize?{}", ser.finish())
}

fn load_tokens(secrets: &dyn SecretStore) -> AppResult<Option<SpotifyTokens>> {
    match secrets.get_secret(KEYRING_SERVICE, SPOTIFY_SECRET_USER)? {
        Some(raw) => Ok(serde_json::from_str::<SpotifyTokens>(&raw).ok()),
        None => Ok(None),
    }
}

fn save_tokens(secrets: &dyn SecretStore, tokens: &SpotifyTokens) -> AppResult<()> {
    let serialized = serde_json::to_string(tokens)?;
    secrets.set_secret(KEYRING_SERVICE, SPOTIFY_SECRET_USER, &serialized)
}

pub fn disconnect_spotify(secrets: &dyn SecretStore) -> AppResult<()> {
    secrets.delete_secret(KEYRING_SERVICE, SPOTIFY_SECRET_USER)
}

fn is_spotify_installed() -> bool {
    detect_installed_apps().iter().any(|a| a.id == "spotify")
}

async fn get_valid_access_token(secrets: &dyn SecretStore) -> AppResult<Option<String>> {
    let Some(mut tokens) = load_tokens(secrets)? else {
        return Ok(None);
    };
    if tokens.expires_at > now_epoch_secs().saturating_add(60) {
        return Ok(Some(tokens.access_token));
    }

    let http = reqwest::Client::builder()
        .timeout(Duration::from_secs(15))
        .build()
        .map_err(|e| AppError::network(e.to_string()))?;

    let mut form = HashMap::new();
    form.insert("grant_type", "refresh_token");
    form.insert("refresh_token", tokens.refresh_token.as_str());
    form.insert("client_id", tokens.client_id.as_str());

    let resp = http
        .post("https://accounts.spotify.com/api/token")
        .form(&form)
        .send()
        .await
        .map_err(|e| AppError::network(format!("Failed to refresh Spotify token: {e}")))?;

    if !resp.status().is_success() {
        let msg = resp.text().await.unwrap_or_default();
        return Err(spotify_auth_err(format!(
            "Spotify token refresh failed: {msg}. Reconnect Spotify in Settings -> Integrations."
        )));
    }

    let json: Value = resp
        .json()
        .await
        .map_err(|e| AppError::network(format!("Invalid Spotify token JSON: {e}")))?;
    let access = json
        .get("access_token")
        .and_then(|v| v.as_str())
        .ok_or_else(|| spotify_auth_err("Spotify refresh response missing access_token."))?
        .to_string();
    let expires_in = json
        .get("expires_in")
        .and_then(|v| v.as_u64())
        .unwrap_or(3600);
    if let Some(new_refresh) = json.get("refresh_token").and_then(|v| v.as_str()) {
        tokens.refresh_token = new_refresh.to_string();
    }
    tokens.access_token = access.clone();
    tokens.expires_at = now_epoch_secs().saturating_add(expires_in);
    save_tokens(secrets, &tokens)?;
    Ok(Some(access))
}

/// Runs Spotify OAuth 2.0 PKCE flow using a local `127.0.0.1:43821/callback` HTTP listener.
pub async fn start_spotify_oauth_pkce(
    db: &Database,
    secrets: &dyn SecretStore,
    client_id_raw: &str,
) -> AppResult<SpotifyStatus> {
    let client_id = client_id_raw.trim().to_string();
    if client_id.is_empty() {
        return Err(AppError::validation(
            "Enter your Spotify App Client ID (from developer.spotify.com) first.",
        ));
    }

    let (verifier, challenge) = generate_pkce_pair();
    let state = uuid::Uuid::new_v4().to_string();
    let auth_url = build_spotify_authorize_url(&client_id, &challenge, &state);
    let browser_pref = load_integration_settings(db).preferred_browser;

    let server = tiny_http::Server::http(SPOTIFY_CALLBACK_BIND).map_err(|e| {
        AppError::io(format!(
            "Could not start Spotify callback listener on {SPOTIFY_CALLBACK_BIND}: {e}"
        ))
    })?;

    open_url_in_browser(&auth_url, &browser_pref, false, false)?;

    let expected_state = state.clone();
    let code = tokio::task::spawn_blocking(move || -> AppResult<String> {
        let req = server
            .recv_timeout(Duration::from_secs(180))
            .map_err(|e| AppError::io(format!("Spotify callback listener error: {e}")))?
            .ok_or_else(|| {
                spotify_auth_err("Timed out waiting for Spotify authorization in the browser.")
            })?;

        let raw_path = req.url().to_string();
        let parsed = url::Url::parse(&format!("http://127.0.0.1{raw_path}"))
            .map_err(|e| spotify_auth_err(format!("Invalid callback URL: {e}")))?;
        let params: HashMap<String, String> = parsed.query_pairs().into_owned().collect();

        if let Some(err) = params.get("error") {
            let _ = req.respond(tiny_http::Response::from_string(
                "Spotify authorization was cancelled or denied. You may close this tab.",
            ));
            return Err(spotify_auth_err(format!("Spotify authorization denied: {err}")));
        }

        if params.get("state").map(|s| s.as_str()) != Some(expected_state.as_str()) {
            let _ = req.respond(tiny_http::Response::from_string(
                "Invalid OAuth state parameter. You may close this tab.",
            ));
            return Err(spotify_auth_err("Spotify OAuth state verification failed."));
        }

        let code = params.get("code").cloned().ok_or_else(|| {
            spotify_auth_err("Spotify callback did not include an authorization code.")
        })?;

        let html = "<html><body style='font-family:sans-serif;background:#111;color:#eee;padding:2rem'><h2>Spotify Connected to Igris</h2><p>You can close this browser tab and return to Igris.</p></body></html>";
        let resp = tiny_http::Response::from_string(html).with_header(
            tiny_http::Header::from_bytes("Content-Type", "text/html; charset=utf-8").unwrap(),
        );
        let _ = req.respond(resp);
        Ok(code)
    })
    .await
    .map_err(|e| AppError::internal(e.to_string()))??;

    let http = reqwest::Client::builder()
        .timeout(Duration::from_secs(15))
        .build()
        .map_err(|e| AppError::network(e.to_string()))?;

    let mut form = HashMap::new();
    form.insert("grant_type", "authorization_code");
    form.insert("code", code.as_str());
    form.insert("redirect_uri", SPOTIFY_REDIRECT_URI);
    form.insert("client_id", client_id.as_str());
    form.insert("code_verifier", verifier.as_str());

    let token_resp = http
        .post("https://accounts.spotify.com/api/token")
        .form(&form)
        .send()
        .await
        .map_err(|e| AppError::network(format!("Failed to exchange Spotify token: {e}")))?;

    if !token_resp.status().is_success() {
        let body = token_resp.text().await.unwrap_or_default();
        return Err(spotify_auth_err(format!(
            "Spotify token exchange failed: {body}"
        )));
    }

    let token_json: Value = token_resp
        .json()
        .await
        .map_err(|e| AppError::network(e.to_string()))?;
    let access_token = token_json
        .get("access_token")
        .and_then(|v| v.as_str())
        .ok_or_else(|| spotify_auth_err("Spotify response missing access_token."))?
        .to_string();
    let refresh_token = token_json
        .get("refresh_token")
        .and_then(|v| v.as_str())
        .ok_or_else(|| spotify_auth_err("Spotify response missing refresh_token."))?
        .to_string();
    let expires_in = token_json
        .get("expires_in")
        .and_then(|v| v.as_u64())
        .unwrap_or(3600);

    save_tokens(
        secrets,
        &SpotifyTokens {
            client_id,
            access_token,
            refresh_token,
            expires_at: now_epoch_secs().saturating_add(expires_in),
        },
    )?;

    let (status, _) = get_spotify_status(db, secrets, false).await?;
    Ok(status)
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

fn local_spotify_status() -> SpotifyStatus {
    let installed = is_spotify_installed();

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
        let is_playing = state_out
            .ok()
            .filter(|o| o.status.success())
            .map(|o| String::from_utf8_lossy(&o.stdout).contains("Playing"))
            .unwrap_or(false);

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
        let (track, artist, album) = meta_out
            .ok()
            .filter(|o| o.status.success())
            .map(|o| parse_mpris_metadata(&String::from_utf8_lossy(&o.stdout)))
            .unwrap_or((None, None, None));

        return SpotifyStatus {
            web_api_connected: false,
            local_app_installed: installed,
            account_name: None,
            is_playing,
            track,
            artist,
            album,
            device: Some("Local Desktop (MPRIS)".to_string()),
            mode: "local_desktop".to_string(),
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
            "(Get-Process Spotify -ErrorAction SilentlyContinue | Where-Object {$_.MainWindowTitle -ne ''} | Select-Object -First 1).MainWindowTitle",
        ])
        .creation_flags(0x08000000);
        let title = cmd
            .output()
            .ok()
            .filter(|o| o.status.success())
            .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
            .filter(|s| !s.is_empty());

        let (artist, track, is_playing) = match title.as_deref() {
            Some(t) if t != "Spotify" && t != "Spotify Free" && t != "Spotify Premium" => {
                if let Some((a, tr)) = t.split_once(" - ") {
                    (Some(a.to_string()), Some(tr.to_string()), true)
                } else {
                    (None, Some(t.to_string()), true)
                }
            }
            _ => (None, None, false),
        };
        return SpotifyStatus {
            web_api_connected: false,
            local_app_installed: installed,
            account_name: None,
            is_playing,
            track,
            artist,
            album: None,
            device: Some("Local Desktop (Windows)".to_string()),
            mode: "local_desktop".to_string(),
        };
    }

    #[cfg(target_os = "macos")]
    {
        use std::process::Command;
        let state = Command::new("osascript")
            .args([
                "-e",
                "if application \"Spotify\" is running then tell application \"Spotify\" to return (player state as string) & \"||\" & (name of current track) & \"||\" & (artist of current track)",
            ])
            .output()
            .ok()
            .filter(|o| o.status.success())
            .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
            .unwrap_or_default();
        let parts: Vec<&str> = state.split("||").collect();
        let is_playing = parts.first().is_some_and(|s| *s == "playing");
        return SpotifyStatus {
            web_api_connected: false,
            local_app_installed: installed,
            account_name: None,
            is_playing,
            track: parts.get(1).map(|s| (*s).to_string()).filter(|s| !s.is_empty()),
            artist: parts.get(2).map(|s| (*s).to_string()).filter(|s| !s.is_empty()),
            album: None,
            device: Some("Local Desktop (macOS)".to_string()),
            mode: "local_desktop".to_string(),
        };
    }
}

fn launch_local_spotify(uri_or_empty: Option<&str>) -> AppResult<()> {
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    {
        if let Some(uri) = uri_or_empty {
            return spawn_detached("xdg-open", &[uri.to_string()]);
        }
        if let Some(app) = detect_installed_apps().into_iter().find(|a| a.id == "spotify") {
            return spawn_detached(&app.executable, &[]);
        }
        return spawn_detached("xdg-open", &["spotify:".to_string()]);
    }

    #[cfg(target_os = "windows")]
    {
        if let Some(uri) = uri_or_empty {
            return spawn_detached("cmd", &["/C".into(), "start".into(), "".into(), uri.to_string()]);
        }
        if let Some(app) = detect_installed_apps().into_iter().find(|a| a.id == "spotify") {
            return spawn_detached(&app.executable, &[]);
        }
        return spawn_detached("cmd", &["/C".into(), "start".into(), "".into(), "spotify:".into()]);
    }

    #[cfg(target_os = "macos")]
    {
        if let Some(uri) = uri_or_empty {
            return spawn_detached("open", &[uri.to_string()]);
        }
        return spawn_detached("open", &["-a".into(), "Spotify".into()]);
    }
}

fn local_spotify_control(action: &str, query: Option<&str>) -> AppResult<Value> {
    if action == "open" {
        launch_local_spotify(None)?;
        return Ok(json!({ "ok": true, "mode": "local_desktop", "action": "open" }));
    }

    if action == "play_query" {
        let q = query
            .map(|s| s.trim())
            .filter(|s| !s.is_empty())
            .ok_or_else(|| AppError::validation("Provide 'query' for play_query."))?;
        let encoded: String = url::form_urlencoded::byte_serialize(q.as_bytes()).collect();
        let uri = format!("spotify:search:{encoded}");
        launch_local_spotify(Some(&uri))?;
        return Ok(json!({
            "ok": true,
            "mode": "local_desktop",
            "action": "play_query",
            "uri": uri,
            "note": "Opened Spotify search in desktop app (connect Spotify OAuth in Settings -> Integrations for direct instant playback)."
        }));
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
                    "Action '{action}' requires Spotify Web API connection in Settings -> Integrations."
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
                launch_local_spotify(None)?;
                return Ok(json!({
                    "ok": true,
                    "mode": "local_desktop",
                    "action": action,
                    "launched": true
                }));
            }
            let err = String::from_utf8_lossy(&out.stderr);
            return Err(AppError::not_found(format!(
                "Spotify is not currently running on this desktop ({err})."
            )));
        }
        return Ok(json!({ "ok": true, "mode": "local_desktop", "action": action }));
    }

    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        use std::process::Command;
        let vk = match action {
            "play" | "pause" | "toggle" => "0xB3", // VK_MEDIA_PLAY_PAUSE
            "next" => "0xB0",                      // VK_MEDIA_NEXT_TRACK
            "previous" => "0xB1",                  // VK_MEDIA_PREV_TRACK
            _ => {
                return Err(AppError::validation(format!(
                    "Action '{action}' requires Spotify Web API connection in Settings -> Integrations."
                )));
            }
        };
        let ps = format!(
            "$sig='[DllImport(\"user32.dll\")] public static extern void keybd_event(byte bVk, byte bScan, int dwFlags, int dwExtraInfo);'; $t=Add-Type -MemberDefinition $sig -Name MediaKey -Namespace Igris -PassThru; $t::keybd_event({vk}, 0, 0, 0); $t::keybd_event({vk}, 0, 2, 0)"
        );
        let mut cmd = Command::new("powershell");
        cmd.args(["-NoProfile", "-Command", &ps])
            .creation_flags(0x08000000);
        let out = cmd
            .output()
            .map_err(|e| AppError::io(format!("Failed to send Windows media key: {e}")))?;
        if !out.status.success() {
            return Err(AppError::io("Windows media key playback control failed."));
        }
        return Ok(json!({ "ok": true, "mode": "local_desktop", "action": action }));
    }

    #[cfg(target_os = "macos")]
    {
        use std::process::Command;
        let script = match action {
            "play" => "tell application \"Spotify\" to play",
            "pause" => "tell application \"Spotify\" to pause",
            "toggle" => "tell application \"Spotify\" to playpause",
            "next" => "tell application \"Spotify\" to next track",
            "previous" => "tell application \"Spotify\" to previous track",
            _ => {
                return Err(AppError::validation(format!(
                    "Action '{action}' requires Spotify Web API connection in Settings -> Integrations."
                )));
            }
        };
        let out = Command::new("osascript")
            .args(["-e", script])
            .output()
            .map_err(|e| AppError::io(format!("Failed to control macOS Spotify: {e}")))?;
        if !out.status.success() {
            return Err(AppError::io("macOS Spotify AppleScript failed."));
        }
        Ok(json!({ "ok": true, "mode": "local_desktop", "action": action }))
    }
}

pub async fn get_spotify_status(
    _db: &Database,
    secrets: &dyn SecretStore,
    include_playlists: bool,
) -> AppResult<(SpotifyStatus, Option<Value>)> {
    let installed = is_spotify_installed();
    if let Some(token) = get_valid_access_token(secrets).await? {
        let http = reqwest::Client::builder()
            .timeout(Duration::from_secs(12))
            .build()
            .map_err(|e| AppError::network(e.to_string()))?;

        let me: Option<Value> = match http
            .get("https://api.spotify.com/v1/me")
            .bearer_auth(&token)
            .send()
            .await
        {
            Ok(r) if r.status().is_success() => r.json().await.ok(),
            _ => None,
        };
        let account_name = me
            .as_ref()
            .and_then(|v| v.get("display_name").or_else(|| v.get("id")))
            .and_then(|v| v.as_str())
            .map(|s| s.to_string());

        let player: Option<Value> = match http
            .get("https://api.spotify.com/v1/me/player")
            .bearer_auth(&token)
            .send()
            .await
        {
            Ok(r) if r.status() == reqwest::StatusCode::OK => r.json().await.ok(),
            _ => None,
        };

        let is_playing = player
            .as_ref()
            .and_then(|v| v.get("is_playing"))
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        let item = player.as_ref().and_then(|v| v.get("item"));
        let track = item
            .and_then(|i| i.get("name"))
            .and_then(|v| v.as_str())
            .map(|s| s.to_string());
        let album = item
            .and_then(|i| i.get("album"))
            .and_then(|a| a.get("name"))
            .and_then(|v| v.as_str())
            .map(|s| s.to_string());
        let artist = item
            .and_then(|i| i.get("artists"))
            .and_then(|a| a.as_array())
            .map(|arr| {
                arr.iter()
                    .filter_map(|x| x.get("name").and_then(|n| n.as_str()))
                    .collect::<Vec<_>>()
                    .join(", ")
            })
            .filter(|s| !s.is_empty());
        let device = player
            .as_ref()
            .and_then(|v| v.get("device"))
            .and_then(|d| d.get("name"))
            .and_then(|v| v.as_str())
            .map(|s| s.to_string());

        let playlists_val = if include_playlists {
            if let Ok(r) = http
                .get("https://api.spotify.com/v1/me/playlists?limit=20")
                .bearer_auth(&token)
                .send()
                .await
            {
                if r.status().is_success() {
                    r.json::<Value>().await.ok().map(|v| {
                        let items: Vec<Value> = v
                            .get("items")
                            .and_then(|i| i.as_array())
                            .map(|arr| {
                                arr.iter()
                                    .map(|p| {
                                        json!({
                                            "name": p.get("name"),
                                            "uri": p.get("uri"),
                                            "tracks": p.get("tracks").and_then(|t| t.get("total"))
                                        })
                                    })
                                    .collect()
                            })
                            .unwrap_or_default();
                        json!(items)
                    })
                } else {
                    None
                }
            } else {
                None
            }
        } else {
            None
        };

        return Ok((
            SpotifyStatus {
                web_api_connected: true,
                local_app_installed: installed,
                account_name,
                is_playing,
                track,
                artist,
                album,
                device,
                mode: "web_api".to_string(),
            },
            playlists_val,
        ));
    }

    Ok((local_spotify_status(), None))
}

pub fn validate_spotify_action(action: &str) -> AppResult<&'static str> {
    match action.trim().to_lowercase().as_str() {
        "play" => Ok("play"),
        "pause" => Ok("pause"),
        "toggle" => Ok("toggle"),
        "next" => Ok("next"),
        "previous" => Ok("previous"),
        "play_query" => Ok("play_query"),
        "queue" => Ok("queue"),
        "volume" => Ok("volume"),
        "open" => Ok("open"),
        other => Err(AppError::validation(format!(
            "Unsupported Spotify action '{other}'. Allowed: play, pause, toggle, next, previous, play_query, queue, volume, open."
        ))),
    }
}

pub async fn control_spotify(
    db: &Database,
    secrets: &dyn SecretStore,
    raw_action: &str,
    query: Option<&str>,
    volume: Option<u8>,
) -> AppResult<Value> {
    let action = validate_spotify_action(raw_action)?;
    if action == "open" {
        return local_spotify_control("open", None);
    }

    if let Some(token) = get_valid_access_token(secrets).await? {
        let http = reqwest::Client::builder()
            .timeout(Duration::from_secs(12))
            .build()
            .map_err(|e| AppError::network(e.to_string()))?;

        match action {
            "play" => {
                let r = http
                    .put("https://api.spotify.com/v1/me/player/play")
                    .bearer_auth(&token)
                    .body("{}")
                    .send()
                    .await
                    .map_err(|e| AppError::network(e.to_string()))?;
                if r.status().is_success() || r.status() == reqwest::StatusCode::NO_CONTENT {
                    return Ok(json!({ "ok": true, "mode": "web_api", "action": "play" }));
                }
                return local_spotify_control("play", None);
            }
            "pause" => {
                let r = http
                    .put("https://api.spotify.com/v1/me/player/pause")
                    .bearer_auth(&token)
                    .body("{}")
                    .send()
                    .await
                    .map_err(|e| AppError::network(e.to_string()))?;
                if r.status().is_success() || r.status() == reqwest::StatusCode::NO_CONTENT {
                    return Ok(json!({ "ok": true, "mode": "web_api", "action": "pause" }));
                }
                return local_spotify_control("pause", None);
            }
            "toggle" => {
                let (st, _) = get_spotify_status(db, secrets, false).await?;
                let next_act = if st.is_playing { "pause" } else { "play" };
                let ep = if next_act == "pause" {
                    "https://api.spotify.com/v1/me/player/pause"
                } else {
                    "https://api.spotify.com/v1/me/player/play"
                };
                let r = http
                    .put(ep)
                    .bearer_auth(&token)
                    .body("{}")
                    .send()
                    .await
                    .map_err(|e| AppError::network(e.to_string()))?;
                if r.status().is_success() || r.status() == reqwest::StatusCode::NO_CONTENT {
                    return Ok(json!({ "ok": true, "mode": "web_api", "action": next_act }));
                }
                return local_spotify_control("toggle", None);
            }
            "next" => {
                let r = http
                    .post("https://api.spotify.com/v1/me/player/next")
                    .bearer_auth(&token)
                    .body("{}")
                    .send()
                    .await
                    .map_err(|e| AppError::network(e.to_string()))?;
                if r.status().is_success() || r.status() == reqwest::StatusCode::NO_CONTENT {
                    return Ok(json!({ "ok": true, "mode": "web_api", "action": "next" }));
                }
                return local_spotify_control("next", None);
            }
            "previous" => {
                let r = http
                    .post("https://api.spotify.com/v1/me/player/previous")
                    .bearer_auth(&token)
                    .body("{}")
                    .send()
                    .await
                    .map_err(|e| AppError::network(e.to_string()))?;
                if r.status().is_success() || r.status() == reqwest::StatusCode::NO_CONTENT {
                    return Ok(json!({ "ok": true, "mode": "web_api", "action": "previous" }));
                }
                return local_spotify_control("previous", None);
            }
            "volume" => {
                let pct = volume
                    .ok_or_else(|| AppError::validation("Provide 'volume' (0-100)."))?
                    .min(100);
                let url = format!("https://api.spotify.com/v1/me/player/volume?volume_percent={pct}");
                let r = http
                    .put(&url)
                    .bearer_auth(&token)
                    .body("{}")
                    .send()
                    .await
                    .map_err(|e| AppError::network(e.to_string()))?;
                if !r.status().is_success() && r.status() != reqwest::StatusCode::NO_CONTENT {
                    let msg = r.text().await.unwrap_or_default();
                    return Err(AppError::network(format!(
                        "Spotify volume update failed: {msg}"
                    )));
                }
                return Ok(json!({ "ok": true, "mode": "web_api", "action": "volume", "volume": pct }));
            }
            "play_query" | "queue" => {
                let q = query
                    .map(|s| s.trim())
                    .filter(|s| !s.is_empty())
                    .ok_or_else(|| AppError::validation("Provide 'query' (song, artist, or playlist name)."))?;
                let search_url = {
                    let mut ser = url::form_urlencoded::Serializer::new(String::new());
                    ser.append_pair("q", q)
                        .append_pair("type", "track,playlist,album,artist")
                        .append_pair("limit", "5");
                    format!("https://api.spotify.com/v1/search?{}", ser.finish())
                };
                let sr = http
                    .get(&search_url)
                    .bearer_auth(&token)
                    .send()
                    .await
                    .map_err(|e| AppError::network(e.to_string()))?;
                let sjson: Value = sr
                    .json()
                    .await
                    .map_err(|e| AppError::network(e.to_string()))?;

                let track_match = sjson
                    .get("tracks")
                    .and_then(|t| t.get("items"))
                    .and_then(|arr| arr.as_array())
                    .and_then(|arr| arr.first())
                    .cloned();
                let context_uri = sjson
                    .get("playlists")
                    .and_then(|p| p.get("items"))
                    .and_then(|arr| arr.as_array())
                    .and_then(|arr| arr.first())
                    .or_else(|| {
                        sjson
                            .get("albums")
                            .and_then(|a| a.get("items"))
                            .and_then(|arr| arr.as_array())
                            .and_then(|arr| arr.first())
                    })
                    .and_then(|x| x.get("uri"))
                    .and_then(|u| u.as_str())
                    .map(|s| s.to_string());

                if action == "queue" {
                    let uri = track_match
                        .as_ref()
                        .and_then(|t| t.get("uri"))
                        .and_then(|u| u.as_str())
                        .ok_or_else(|| AppError::not_found(format!("No track found for '{q}'.")))?;
                    let qurl = {
                        let mut qser = url::form_urlencoded::Serializer::new(String::new());
                        qser.append_pair("uri", uri);
                        format!("https://api.spotify.com/v1/me/player/queue?{}", qser.finish())
                    };
                    let r = http
                        .post(&qurl)
                        .bearer_auth(&token)
                        .body("{}")
                        .send()
                        .await
                        .map_err(|e| AppError::network(e.to_string()))?;
                    if !r.status().is_success() && r.status() != reqwest::StatusCode::NO_CONTENT {
                        let msg = r.text().await.unwrap_or_default();
                        return Err(AppError::network(format!("Spotify queue failed: {msg}")));
                    }
                    return Ok(json!({
                        "ok": true,
                        "mode": "web_api",
                        "action": "queue",
                        "track": track_match.as_ref().and_then(|t| t.get("name")),
                        "uri": uri,
                    }));
                }

                let play_body = if let Some(uri) = track_match
                    .as_ref()
                    .and_then(|t| t.get("uri"))
                    .and_then(|u| u.as_str())
                {
                    json!({ "uris": [uri] })
                } else if let Some(ref ctx_uri) = context_uri {
                    json!({ "context_uri": ctx_uri })
                } else {
                    return Err(AppError::not_found(format!(
                        "No Spotify results found for '{q}'."
                    )));
                };

                let r = http
                    .put("https://api.spotify.com/v1/me/player/play")
                    .bearer_auth(&token)
                    .json(&play_body)
                    .send()
                    .await
                    .map_err(|e| AppError::network(e.to_string()))?;

                if r.status().is_success() || r.status() == reqwest::StatusCode::NO_CONTENT {
                    return Ok(json!({
                        "ok": true,
                        "mode": "web_api",
                        "action": "play_query",
                        "query": q,
                        "matched": track_match.as_ref().and_then(|t| t.get("name")),
                    }));
                }

                // Fallback to desktop URI when no Spotify Connect device is active yet
                if let Some(uri) = play_body
                    .get("uris")
                    .and_then(|u| u.as_array())
                    .and_then(|a| a.first())
                    .and_then(|s| s.as_str())
                    .or(context_uri.as_deref())
                {
                    let _ = launch_local_spotify(Some(uri));
                    return Ok(json!({
                        "ok": true,
                        "mode": "local_uri_fallback",
                        "action": "play_query",
                        "uri": uri,
                    }));
                }
            }
            _ => {}
        }
    }

    local_spotify_control(action, query)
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
        "Check Spotify connection status, currently playing track/artist, and optionally list user playlists."
    }
    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "include_playlists": { "type": "boolean", "description": "Include user playlists when Web API is connected" }
            }
        })
    }
    fn risk(&self) -> ToolRisk {
        ToolRisk::ReadOnly
    }
    async fn execute(&self, ctx: &ToolContext, args: Value) -> AppResult<ToolOutput> {
        let include_playlists = args
            .get("include_playlists")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        let (status, playlists) =
            get_spotify_status(&ctx.db, ctx.secrets.as_ref(), include_playlists).await?;
        Ok(ToolOutput::clean(
            json!({
                "status": status,
                "playlists": playlists,
            })
            .to_string(),
        ))
    }
}

struct SpotifyControlTool;

#[async_trait]
impl AgentTool for SpotifyControlTool {
    fn name(&self) -> &'static str {
        "spotify_control"
    }
    fn description(&self) -> &'static str {
        "Control Spotify playback (play, pause, toggle, next, previous, play_query, queue, volume, open)."
    }
    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "required": ["action"],
            "properties": {
                "action": {
                    "type": "string",
                    "enum": ["play", "pause", "toggle", "next", "previous", "play_query", "queue", "volume", "open"]
                },
                "query": { "type": "string", "description": "Song, artist, or playlist query (for play_query / queue)" },
                "volume": { "type": "integer", "description": "Volume 0-100 (for volume action)" }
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
        let res = control_spotify(&ctx.db, ctx.secrets.as_ref(), action, query, volume).await?;
        Ok(ToolOutput::clean(res.to_string()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pkce_challenge_matches_sha256_s256() {
        let (verifier, challenge) = generate_pkce_pair();
        assert!(verifier.len() >= 43);
        let expected = URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()));
        assert_eq!(challenge, expected);
        assert!(!challenge.contains('='));
    }

    #[test]
    fn builds_spotify_authorize_url_with_pkce_and_redirect() {
        let url = build_spotify_authorize_url("abc123client", "chal_xyz", "state_99");
        assert!(url.starts_with("https://accounts.spotify.com/authorize?"));
        assert!(url.contains("client_id=abc123client"));
        assert!(url.contains("code_challenge_method=S256"));
        assert!(url.contains("code_challenge=chal_xyz"));
        assert!(url.contains("state=state_99"));
        assert!(url.contains("127.0.0.1%3A43821%2Fcallback"));
    }

    #[test]
    fn parses_mpris_metadata_dict() {
        let sample = r#"({'mpris:trackid': <'/com/spotify/track/1'>, 'xesam:album': <'Random Access Memories'>, 'xesam:artist': <['Daft Punk']>, 'xesam:title': <'Instant Crush'>},)"#;
        let (title, artist, album) = parse_mpris_metadata(sample);
        assert_eq!(title.as_deref(), Some("Instant Crush"));
        assert_eq!(artist.as_deref(), Some("Daft Punk"));
        assert_eq!(album.as_deref(), Some("Random Access Memories"));
    }

    #[test]
    fn validates_spotify_actions() {
        assert_eq!(validate_spotify_action("Play_Query").unwrap(), "play_query");
        assert!(validate_spotify_action("invalid_action").is_err());
    }
}
