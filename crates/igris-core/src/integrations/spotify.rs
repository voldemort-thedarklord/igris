use std::sync::Arc;
use std::time::Duration;
#[cfg(not(target_os = "windows"))]
use std::time::Instant;

use async_trait::async_trait;
use serde_json::{json, Value};

use crate::agent::approval::ToolRisk;
use crate::agent::tools::{AgentTool, ToolContext, ToolOutput, ToolRegistry};
use crate::db::Database;
use crate::error::{AppError, AppResult};
use crate::integrations::apps::{detect_installed_apps, list_all_apps, spawn_detached};
use crate::integrations::SpotifyStatus;

const SPOTIFY_HTTP_USER_AGENT: &str = "IgrisDesktop/0.1 (local desktop assistant)";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SpotifyUriTarget {
    pub uri: String,
    pub is_direct_item: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedSpotifyTarget {
    pub uri: String,
    pub is_direct_item: bool,
    pub resolved_title: Option<String>,
    pub match_terms: Vec<String>,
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

/// Validates whether a Spotify ID has the canonical 22-character base62 format.
pub fn is_valid_spotify_id(id: &str) -> bool {
    id.len() == 22 && id.bytes().all(|b| b.is_ascii_alphanumeric())
}

/// Strips conversational filler (`play ...`, `... on spotify`) while keeping non-empty queries intact.
pub fn clean_spotify_query(raw: &str) -> String {
    let mut current = raw.trim().to_string();
    loop {
        let lower = current.to_ascii_lowercase();
        let mut changed = false;
        if let Some(rest) = lower.strip_prefix("play ") {
            if !rest.trim().is_empty() {
                current = current["play ".len()..].trim().to_string();
                changed = true;
            }
        }
        let lower_after = current.to_ascii_lowercase();
        for suffix in [" on spotify", " in spotify", " spotify"] {
            if let Some(prefix) = lower_after.strip_suffix(suffix) {
                if !prefix.trim().is_empty() {
                    let keep_len = current.len() - suffix.len();
                    current = current[..keep_len].trim().to_string();
                    changed = true;
                    break;
                }
            }
        }
        if !changed {
            break;
        }
    }
    current
}

fn is_supported_spotify_kind(kind: &str) -> bool {
    matches!(
        kind,
        "track" | "album" | "playlist" | "artist" | "episode" | "show"
    )
}

/// Parses `spotify:<kind>:<id>` when `<kind>` is a supported Spotify resource and `<id>` is 22-char base62.
pub fn extract_spotify_uri_parts(uri: &str) -> Option<(String, String)> {
    let mut parts = uri.trim().splitn(3, ':');
    let scheme = parts.next()?;
    let kind = parts.next()?.to_ascii_lowercase();
    let id = parts.next()?.trim();
    if !scheme.eq_ignore_ascii_case("spotify") {
        return None;
    }
    if !is_supported_spotify_kind(&kind) || !is_valid_spotify_id(id) {
        return None;
    }
    Some((kind, id.to_string()))
}

fn tokenize_alphanumeric_lower(text: &str) -> Vec<String> {
    let mut tokens = Vec::new();
    for part in text.split(|c: char| !c.is_alphanumeric()) {
        let lower = part.to_ascii_lowercase();
        if lower.len() >= 2 && !tokens.contains(&lower) {
            tokens.push(lower);
        }
    }
    tokens
}

fn significant_spotify_tokens(text: &str) -> Vec<String> {
    const STOP_WORDS: &[&str] = &[
        "the", "by", "on", "in", "of", "and", "feat", "ft", "song", "track", "spotify",
    ];
    let raw = tokenize_alphanumeric_lower(text);
    let filtered: Vec<String> = raw
        .iter()
        .filter(|t| !STOP_WORDS.contains(&t.as_str()))
        .cloned()
        .collect();
    if filtered.is_empty() {
        raw
    } else {
        filtered
    }
}

/// Counts how many unique significant query tokens appear in `candidate_text`.
pub fn score_query_title_match(query: &str, candidate_text: &str) -> usize {
    let q_tokens = significant_spotify_tokens(query);
    let c_tokens = tokenize_alphanumeric_lower(candidate_text);
    q_tokens
        .iter()
        .filter(|qt| c_tokens.iter().any(|ct| ct == *qt))
        .count()
}

/// Picks the highest-scoring candidate in Wikidata search results that carries a valid `P2207` Spotify track ID.
pub fn select_best_wikidata_track(
    query: &str,
    search_qids: &[String],
    entities: &Value,
) -> Option<(String, String)> {
    let cleaned = clean_spotify_query(query).to_ascii_lowercase();
    let sig_tokens = significant_spotify_tokens(query);
    let min_required = if sig_tokens.len() >= 2 {
        sig_tokens.len().div_ceil(2)
    } else {
        1
    };

    let mut best: Option<(usize, usize, String, String)> = None;
    for (idx, qid) in search_qids.iter().enumerate() {
        let Some(entity) = entities.get(qid) else {
            continue;
        };
        let claims = match entity
            .get("claims")
            .and_then(|c| c.get("P2207"))
            .and_then(|arr| arr.as_array())
        {
            Some(arr) => arr,
            None => continue,
        };
        let track_id = claims.iter().find_map(|claim| {
            claim
                .get("mainsnak")
                .and_then(|m| m.get("datavalue"))
                .and_then(|d| d.get("value"))
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|id| is_valid_spotify_id(id))
                .map(str::to_string)
        });
        let Some(track_id) = track_id else {
            continue;
        };

        let label = entity
            .get("labels")
            .and_then(|l| l.get("en"))
            .and_then(|en| en.get("value"))
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .trim()
            .to_string();
        let desc = entity
            .get("descriptions")
            .and_then(|d| d.get("en"))
            .and_then(|en| en.get("value"))
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .trim();
        let combined = format!("{label} {desc}");
        let score = score_query_title_match(query, &combined);
        let label_lower = label.to_ascii_lowercase();
        let exact_label_substring =
            cleaned.len() >= 3 && !label_lower.is_empty() && label_lower.contains(&cleaned);

        if score == 0 || (score < min_required && !exact_label_substring) {
            continue;
        }

        let desc_lower = desc.to_ascii_lowercase();
        let rank_bonus = usize::from(exact_label_substring) * 2
            + usize::from(desc_lower.contains("song") || desc_lower.contains("single"));
        let weighted_score = score * 10 + rank_bonus;
        let display_label = if label.is_empty() {
            qid.clone()
        } else {
            label
        };

        let replace = match &best {
            None => true,
            Some((best_score, best_idx, _, _)) => {
                weighted_score > *best_score
                    || (weighted_score == *best_score && idx < *best_idx)
            }
        };
        if replace {
            best = Some((weighted_score, idx, track_id, display_label));
        }
    }

    best.map(|(_, _, track_id, label)| (track_id, label))
}

async fn verify_spotify_oembed(
    client: &reqwest::Client,
    kind: &str,
    id: &str,
) -> Option<Result<String, AppError>> {
    let target_url = format!("https://open.spotify.com/{kind}/{id}");
    let encoded: String = url::form_urlencoded::byte_serialize(target_url.as_bytes()).collect();
    let oembed_url = format!("https://open.spotify.com/oembed?url={encoded}");
    let resp = client
        .get(&oembed_url)
        .timeout(Duration::from_secs(3))
        .send()
        .await
        .ok()?;
    let status = resp.status().as_u16();
    match status {
        200 => {
            let title = resp
                .json::<Value>()
                .await
                .ok()
                .and_then(|v| {
                    v.get("title")
                        .and_then(|t| t.as_str())
                        .map(|s| s.trim().to_string())
                })
                .unwrap_or_default();
            Some(Ok(title))
        }
        400 | 404 => Some(Err(AppError::validation(format!(
            "Spotify {kind} ID '{id}' does not exist on Spotify. Pass the plain song and artist name instead of inventing a Spotify URI."
        )))),
        _ => None,
    }
}

async fn resolve_track_via_wikidata(
    client: &reqwest::Client,
    query: &str,
) -> Option<(String, String)> {
    let srsearch_raw = format!("{query} haswbstatement:P2207");
    let srsearch = percent_encode_spotify_search(&srsearch_raw);
    let search_url = format!(
        "https://www.wikidata.org/w/api.php?action=query&list=search&srsearch={srsearch}&srlimit=5&format=json"
    );
    let search_resp = client
        .get(&search_url)
        .timeout(Duration::from_secs(4))
        .send()
        .await
        .ok()?;
    if !search_resp.status().is_success() {
        return None;
    }
    let search_json: Value = search_resp.json().await.ok()?;
    let qids: Vec<String> = search_json
        .get("query")
        .and_then(|q| q.get("search"))
        .and_then(|arr| arr.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|item| {
                    item.get("title")
                        .and_then(|v| v.as_str())
                        .map(str::to_string)
                })
                .take(5)
                .collect()
        })
        .unwrap_or_default();
    if qids.is_empty() {
        return None;
    }

    let ids_param = percent_encode_spotify_search(&qids.join("|"));
    let entities_url = format!(
        "https://www.wikidata.org/w/api.php?action=wbgetentities&ids={ids_param}&props=labels|descriptions|claims&languages=en&format=json"
    );
    let ent_resp = client
        .get(&entities_url)
        .timeout(Duration::from_secs(4))
        .send()
        .await
        .ok()?;
    if !ent_resp.status().is_success() {
        return None;
    }
    let ent_json: Value = ent_resp.json().await.ok()?;
    let entities = ent_json.get("entities")?;
    let (track_id, label) = select_best_wikidata_track(query, &qids, entities)?;

    // Confirm the resolved Spotify track ID is real and matches the requested title.
    let oembed_title = match verify_spotify_oembed(client, "track", &track_id).await {
        Some(Ok(t)) => t,
        Some(Err(_)) | None => return None,
    };
    let combined = format!("{label} {oembed_title}");
    if score_query_title_match(query, &combined) == 0 {
        return None;
    }
    let display_title = if !oembed_title.is_empty() {
        oembed_title
    } else {
        label
    };
    Some((track_id, display_title))
}

/// Resolves a Spotify query, URI, or URL and validates IDs / upgrades plain-text songs when resolvable.
pub async fn resolve_spotify_target(raw_query: &str) -> AppResult<ResolvedSpotifyTarget> {
    let target = build_spotify_desktop_uri(raw_query)?;
    let cleaned = clean_spotify_query(raw_query);
    let client = reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(3))
        .timeout(Duration::from_secs(4))
        .user_agent(SPOTIFY_HTTP_USER_AGENT)
        .build()
        .ok();

    let mut uri = target.uri;
    let mut is_direct_item = target.is_direct_item;
    let mut resolved_title: Option<String> = None;

    if is_direct_item {
        let lower_uri = uri.to_ascii_lowercase();
        let is_resource_uri = [
            "spotify:track:",
            "spotify:album:",
            "spotify:playlist:",
            "spotify:artist:",
            "spotify:episode:",
            "spotify:show:",
        ]
        .iter()
        .any(|p| lower_uri.starts_with(p));

        if let Some((kind, id)) = extract_spotify_uri_parts(&uri) {
            if let Some(ref http) = client {
                if let Some(res) = verify_spotify_oembed(http, &kind, &id).await {
                    let title = res?;
                    if !title.is_empty() {
                        resolved_title = Some(title);
                    }
                }
            }
        } else if is_resource_uri {
            return Err(AppError::validation(
                "Invalid Spotify URI ID. Pass the plain song and artist name instead of inventing a Spotify URI.",
            ));
        }
    } else {
        let search_text = if cleaned.is_empty() {
            raw_query.trim().to_string()
        } else {
            cleaned.clone()
        };
        uri = format!(
            "spotify:search:{}",
            percent_encode_spotify_search(&search_text)
        );
        if let Some(ref http) = client {
            if let Some((track_id, title)) = resolve_track_via_wikidata(http, &search_text).await {
                uri = format!("spotify:track:{track_id}");
                is_direct_item = true;
                resolved_title = Some(title);
            }
        }
    }

    let mut match_terms = Vec::new();
    if let Some(ref title) = resolved_title {
        for t in significant_spotify_tokens(title) {
            if !match_terms.contains(&t) {
                match_terms.push(t);
            }
        }
    }
    for t in significant_spotify_tokens(&cleaned) {
        if !match_terms.contains(&t) {
            match_terms.push(t);
        }
    }
    match_terms.truncate(6);

    Ok(ResolvedSpotifyTarget {
        uri,
        is_direct_item,
        resolved_title,
        match_terms,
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

fn sanitize_ps_single_quoted(raw: &str) -> String {
    raw.chars()
        .filter(|c| !matches!(*c, '\r' | '\n' | '\0'))
        .collect::<String>()
        .replace('\'', "''")
}

/// Builds a PowerShell script that opens a Spotify URI on Windows and clicks the main-content Play button via UI Automation.
pub fn build_windows_play_query_script(
    uri: &str,
    match_terms: &[String],
    is_direct_item: bool,
) -> String {
    let escaped_uri = sanitize_ps_single_quoted(uri);
    let ps_terms: Vec<String> = match_terms
        .iter()
        .map(|t| sanitize_ps_single_quoted(&t.trim().to_ascii_lowercase()))
        .filter(|t| !t.is_empty())
        .map(|t| format!("'{t}'"))
        .collect();
    let terms_array = if ps_terms.is_empty() {
        "@()".to_string()
    } else {
        format!("@({})", ps_terms.join(", "))
    };
    let direct_flag = if is_direct_item { "$true" } else { "$false" };

    format!(
        r#"$ErrorActionPreference = 'Stop'
Add-Type -TypeDefinition @'
using System;
using System.Runtime.InteropServices;
namespace Igris {{
    public static class SpotifyWin {{
        [StructLayout(LayoutKind.Sequential)]
        public struct RECT {{ public int Left; public int Top; public int Right; public int Bottom; }}
        [DllImport("user32.dll")] public static extern bool IsIconic(IntPtr hWnd);
        [DllImport("user32.dll")] public static extern bool ShowWindow(IntPtr hWnd, int nCmdShow);
        [DllImport("user32.dll")] public static extern bool SetForegroundWindow(IntPtr hWnd);
        [DllImport("user32.dll")] public static extern IntPtr GetForegroundWindow();
        [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr hWnd, out RECT lpRect);
    }}
}}
'@

function Get-SpotifyProc {{
    Get-Process Spotify -ErrorAction SilentlyContinue | Where-Object {{ $_.MainWindowHandle -ne [IntPtr]::Zero }} | Select-Object -First 1
}}
function Is-IdleTitle([string]$t) {{
    if ([string]::IsNullOrWhiteSpace($t)) {{ return $true }}
    return @('Spotify', 'Spotify Free', 'Spotify Premium') -contains $t.Trim()
}}
function Has-NewPlayback([string]$nowTitle, [string]$beforeTitle) {{
    return (-not (Is-IdleTitle $nowTitle)) -and ($nowTitle.Trim() -ne $beforeTitle.Trim())
}}

$terms = {terms_array}
$isDirect = {direct_flag}
$beforeProc = Get-SpotifyProc
$wasRunning = $null -ne $beforeProc
$beforeTitle = if ($beforeProc) {{ [string]$beforeProc.MainWindowTitle }} else {{ '' }}

Start-Process '{escaped_uri}'

$proc = $null
for ($i = 0; $i -lt 20; $i++) {{
    $proc = Get-SpotifyProc
    if ($proc -and $proc.MainWindowHandle -ne [IntPtr]::Zero) {{ break }}
    Start-Sleep -Milliseconds 400
}}
if (-not $proc -or $proc.MainWindowHandle -eq [IntPtr]::Zero) {{
    [Console]::Error.WriteLine('Spotify window did not appear.')
    exit 1
}}
$hwnd = $proc.MainWindowHandle
if ([Igris.SpotifyWin]::IsIconic($hwnd)) {{
    [Igris.SpotifyWin]::ShowWindow($hwnd, 9) | Out-Null
}}
Start-Sleep -Milliseconds $(if ($wasRunning) {{ 1200 }} else {{ 2400 }})

$proc = Get-SpotifyProc
$nowTitle = if ($proc) {{ [string]$proc.MainWindowTitle }} else {{ '' }}
if (Has-NewPlayback $nowTitle $beforeTitle) {{
    Write-Output "PLAYING||$nowTitle"
    exit 0
}}

Add-Type -AssemblyName UIAutomationClient
Add-Type -AssemblyName UIAutomationTypes
$btnCond = New-Object System.Windows.Automation.PropertyCondition(
    [System.Windows.Automation.AutomationElement]::ControlTypeProperty,
    [System.Windows.Automation.ControlType]::Button
)

for ($attempt = 0; $attempt -lt 12; $attempt++) {{
    $proc = Get-SpotifyProc
    if ($proc -and $proc.MainWindowHandle -ne [IntPtr]::Zero) {{ $hwnd = $proc.MainWindowHandle }}
    $nowTitle = if ($proc) {{ [string]$proc.MainWindowTitle }} else {{ '' }}
    if (Has-NewPlayback $nowTitle $beforeTitle) {{
        Write-Output "PLAYING||$nowTitle"
        exit 0
    }}

    try {{
        $root = [System.Windows.Automation.AutomationElement]::FromHandle($hwnd)
        if ($root) {{
            $rect = New-Object Igris.SpotifyWin+RECT
            $gotRect = [Igris.SpotifyWin]::GetWindowRect($hwnd, [ref]$rect)
            if ($gotRect) {{
                $winLeft = [double]$rect.Left
                $winTop = [double]$rect.Top
                $winBottom = [double]$rect.Bottom
            }} else {{
                $wr = $root.Current.BoundingRectangle
                $winLeft = $wr.Left
                $winTop = $wr.Top
                $winBottom = $wr.Bottom
            }}

            $buttons = $root.FindAll([System.Windows.Automation.TreeScope]::Descendants, $btnCond)
            $best = $null
            $bestScore = -1
            $bestTop = [double]::MaxValue
            $bestName = ''

            foreach ($b in $buttons) {{
                try {{
                    if (-not $b.Current.IsEnabled -or $b.Current.IsOffscreen) {{ continue }}
                    $r = $b.Current.BoundingRectangle
                    if ([double]::IsInfinity($r.Left) -or [double]::IsNaN($r.Left) -or $r.Width -le 0 -or $r.Height -le 0) {{ continue }}
                    # Exclude top titlebar, left sidebar, and bottom Now Playing player bar (winBottom - 130).
                    if ($r.Top -le ($winTop + 40) -or $r.Top -ge ($winBottom - 130) -or $r.Left -le ($winLeft + 140)) {{ continue }}

                    $n = ([string]$b.Current.Name).Trim()
                    if ([string]::IsNullOrEmpty($n)) {{ continue }}
                    if ($n -notmatch '(?i)^Play($|\s)') {{ continue }}
                    if ($n -match '(?i)(Play next|Play previous|Play queue|Shuffle|Repeat)') {{ continue }}

                    $low = $n.ToLowerInvariant()
                    $termHits = 0
                    foreach ($tm in $terms) {{
                        if ($tm -and $low.Contains($tm)) {{ $termHits++ }}
                    }}
                    $score = if ($n -match '(?i)^Play\s+' -and $termHits -gt 0) {{
                        300 + $termHits
                    }} elseif ($isDirect -and $n -ieq 'Play') {{
                        200
                    }} elseif ($n -match '(?i)^Play\s+') {{
                        200
                    }} elseif ($n -ieq 'Play') {{
                        100
                    }} else {{
                        continue
                    }}

                    if ($score -gt $bestScore -or ($score -eq $bestScore -and $r.Top -lt $bestTop)) {{
                        $best = $b
                        $bestScore = $score
                        $bestTop = $r.Top
                        $bestName = $n
                    }}
                }} catch {{}}
            }}

            if ($best) {{
                $triggered = $false
                try {{
                    $pat = $null
                    if ($best.TryGetCurrentPattern([System.Windows.Automation.InvokePattern]::Pattern, [ref]$pat)) {{
                        $pat.Invoke()
                        $triggered = $true
                    }}
                }} catch {{}}
                if (-not $triggered) {{
                    try {{
                        $tpat = $null
                        if ($best.TryGetCurrentPattern([System.Windows.Automation.TogglePattern]::Pattern, [ref]$tpat)) {{
                            $tpat.Toggle()
                            $triggered = $true
                        }}
                    }} catch {{}}
                }}
                if (-not $triggered) {{
                    try {{
                        [Igris.SpotifyWin]::SetForegroundWindow($hwnd) | Out-Null
                        Start-Sleep -Milliseconds 120
                        if ([Igris.SpotifyWin]::GetForegroundWindow() -eq $hwnd) {{
                            $best.SetFocus()
                            Start-Sleep -Milliseconds 120
                            (New-Object -ComObject WScript.Shell).SendKeys('{{ENTER}}')
                            $triggered = $true
                        }}
                    }} catch {{}}
                }}

                if ($triggered) {{
                    for ($p = 0; $p -lt 4; $p++) {{
                        Start-Sleep -Milliseconds 350
                        $proc = Get-SpotifyProc
                        $nowTitle = if ($proc) {{ [string]$proc.MainWindowTitle }} else {{ '' }}
                        if (-not (Is-IdleTitle $nowTitle)) {{
                            Write-Output "PLAYING||$nowTitle"
                            exit 0
                        }}
                    }}
                    Write-Output "INVOKED||$bestName||$nowTitle"
                    exit 0
                }}
            }}
        }}
    }} catch {{}}
    Start-Sleep -Milliseconds 450
}}

$proc = Get-SpotifyProc
$nowTitle = if ($proc) {{ [string]$proc.MainWindowTitle }} else {{ '' }}
Write-Output "OPENED||$nowTitle"
exit 0
"#
    )
}

/// Parses `PLAYING||...`, `INVOKED||...||...`, or `OPENED||...` emitted by `build_windows_play_query_script`.
pub fn parse_windows_play_result(raw: &str) -> (bool, String, Option<String>) {
    let last_line = raw
        .lines()
        .rev()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .unwrap_or("");
    let non_empty = |s: &str| -> Option<String> {
        let trimmed = s.trim();
        (!trimmed.is_empty()).then(|| trimmed.to_string())
    };
    if let Some(title) = last_line.strip_prefix("PLAYING||") {
        return (true, "uia_or_uri_playing".to_string(), non_empty(title));
    }
    if let Some(rest) = last_line.strip_prefix("INVOKED||") {
        let title = rest
            .split_once("||")
            .and_then(|(_, t)| non_empty(t));
        return (true, "uia_invoked".to_string(), title);
    }
    if let Some(title) = last_line.strip_prefix("OPENED||") {
        return (false, "uri_opened_only".to_string(), non_empty(title));
    }
    (false, "unknown".to_string(), None)
}

#[cfg(not(any(target_os = "windows", target_os = "macos")))]
fn mpris_playback_status() -> Option<String> {
    use std::process::Command;
    let out = Command::new("gdbus")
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
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&out.stdout);
    if text.contains("Playing") {
        Some("Playing".to_string())
    } else if text.contains("Paused") {
        Some("Paused".to_string())
    } else if text.contains("Stopped") {
        Some("Stopped".to_string())
    } else {
        Some(text.trim().to_string())
    }
}

#[cfg(not(any(target_os = "windows", target_os = "macos")))]
fn mpris_open_uri(uri: &str) -> bool {
    use std::process::Command;
    Command::new("gdbus")
        .args([
            "call",
            "--session",
            "--dest",
            "org.mpris.MediaPlayer2.spotify",
            "--object-path",
            "/org/mpris/MediaPlayer2",
            "--method",
            "org.mpris.MediaPlayer2.Player.OpenUri",
            uri,
        ])
        .output()
        .is_ok_and(|o| o.status.success())
}

#[cfg(not(any(target_os = "windows", target_os = "macos")))]
fn mpris_call_player_method(method: &str) -> AppResult<std::process::Output> {
    use std::process::Command;
    Command::new("gdbus")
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
        .map_err(|e| AppError::io(format!("Failed to call Spotify MPRIS: {e}")))
}

#[cfg(not(any(target_os = "windows", target_os = "macos")))]
fn wait_for_mpris_ready(max_wait_ms: u64) -> bool {
    let deadline = Instant::now() + Duration::from_millis(max_wait_ms);
    loop {
        if mpris_playback_status().is_some() {
            return true;
        }
        if Instant::now() >= deadline {
            return false;
        }
        std::thread::sleep(Duration::from_millis(350));
    }
}

fn local_spotify_control(
    db: Option<&Database>,
    action: &str,
    query: Option<&str>,
    volume: Option<u8>,
    resolved_target: Option<ResolvedSpotifyTarget>,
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
        let resolved = match resolved_target {
            Some(t) => t,
            None => {
                let target = build_spotify_desktop_uri(q)?;
                let cleaned = clean_spotify_query(q);
                ResolvedSpotifyTarget {
                    uri: target.uri,
                    is_direct_item: target.is_direct_item,
                    resolved_title: None,
                    match_terms: significant_spotify_tokens(&cleaned).into_iter().take(6).collect(),
                }
            }
        };

        #[cfg(not(any(target_os = "windows", target_os = "macos")))]
        {
            if resolved.is_direct_item {
                if mpris_playback_status().is_none() {
                    let _ = launch_local_spotify(db, None);
                    if wait_for_mpris_ready(10_000) {
                        std::thread::sleep(Duration::from_millis(500));
                    }
                }
                if mpris_open_uri(&resolved.uri) {
                    let mut playback_started = false;
                    for attempt in 0..6 {
                        std::thread::sleep(Duration::from_millis(400));
                        if mpris_playback_status().as_deref() == Some("Playing") {
                            playback_started = true;
                            break;
                        }
                        if attempt == 1 || attempt == 3 {
                            let _ = mpris_call_player_method("org.mpris.MediaPlayer2.Player.Play");
                        }
                    }
                    return Ok(json!({
                        "ok": true,
                        "mode": "local_desktop",
                        "action": "play_query",
                        "query": q,
                        "uri": resolved.uri,
                        "direct_play": true,
                        "resolved_title": resolved.resolved_title,
                        "playback_started": playback_started,
                        "method": "linux_mpris_open_uri",
                    }));
                }
                launch_local_spotify(db, Some(&resolved.uri))?;
                return Ok(json!({
                    "ok": true,
                    "mode": "local_desktop",
                    "action": "play_query",
                    "query": q,
                    "uri": resolved.uri,
                    "direct_play": true,
                    "resolved_title": resolved.resolved_title,
                    "playback_started": false,
                    "method": "linux_uri_launch",
                }));
            }

            launch_local_spotify(db, Some(&resolved.uri))?;
            return Ok(json!({
                "ok": true,
                "mode": "local_desktop",
                "action": "play_query",
                "query": q,
                "uri": resolved.uri,
                "direct_play": false,
                "resolved_title": resolved.resolved_title,
                "playback_started": false,
                "opened_search": true,
                "method": "linux_search_open",
                "note": "Opened Spotify search results. Provide a Spotify track link (or a track title indexed on Wikidata) for automatic background playback via MPRIS.",
            }));
        }

        #[cfg(target_os = "macos")]
        {
            use std::process::Command;
            if resolved.is_direct_item {
                if !local_spotify_status(db).app_running {
                    launch_local_spotify(db, None)?;
                    let deadline = Instant::now() + Duration::from_secs(8);
                    while Instant::now() < deadline {
                        if local_spotify_status(db).app_running {
                            std::thread::sleep(Duration::from_millis(500));
                            break;
                        }
                        std::thread::sleep(Duration::from_millis(400));
                    }
                }
                let escaped = resolved.uri.replace('\\', "\\\\").replace('"', "\\\"");
                let script = format!("tell application \"Spotify\" to play track \"{escaped}\"");
                let out = Command::new("osascript").args(["-e", &script]).output();
                if out.is_ok_and(|o| o.status.success()) {
                    std::thread::sleep(Duration::from_millis(450));
                    let mut playing = local_spotify_status(db).is_playing;
                    if !playing {
                        let _ = Command::new("osascript")
                            .args(["-e", "tell application \"Spotify\" to play"])
                            .output();
                        std::thread::sleep(Duration::from_millis(350));
                        playing = local_spotify_status(db).is_playing;
                    }
                    return Ok(json!({
                        "ok": true,
                        "mode": "local_desktop",
                        "action": "play_query",
                        "query": q,
                        "uri": resolved.uri,
                        "direct_play": true,
                        "resolved_title": resolved.resolved_title,
                        "playback_started": playing,
                        "method": "macos_applescript_play_track",
                    }));
                }
                launch_local_spotify(db, Some(&resolved.uri))?;
                return Ok(json!({
                    "ok": true,
                    "mode": "local_desktop",
                    "action": "play_query",
                    "query": q,
                    "uri": resolved.uri,
                    "direct_play": true,
                    "resolved_title": resolved.resolved_title,
                    "playback_started": false,
                    "method": "macos_uri_launch",
                }));
            }

            launch_local_spotify(db, Some(&resolved.uri))?;
            return Ok(json!({
                "ok": true,
                "mode": "local_desktop",
                "action": "play_query",
                "query": q,
                "uri": resolved.uri,
                "direct_play": false,
                "resolved_title": resolved.resolved_title,
                "playback_started": false,
                "opened_search": true,
                "method": "macos_search_open",
            }));
        }

        #[cfg(target_os = "windows")]
        {
            use std::os::windows::process::CommandExt;
            use std::process::Command;

            let ps = build_windows_play_query_script(
                &resolved.uri,
                &resolved.match_terms,
                resolved.is_direct_item,
            );
            let mut cmd = Command::new("powershell");
            cmd.args(["-NoProfile", "-Command", &ps])
                .creation_flags(0x08000000);
            match cmd.output() {
                Ok(out) if out.status.success() => {
                    let stdout = String::from_utf8_lossy(&out.stdout);
                    let (playback_started, method, now_playing) = parse_windows_play_result(&stdout);
                    return Ok(json!({
                        "ok": true,
                        "mode": "local_desktop",
                        "action": "play_query",
                        "query": q,
                        "uri": resolved.uri,
                        "direct_play": resolved.is_direct_item,
                        "resolved_title": resolved.resolved_title,
                        "playback_started": playback_started,
                        "method": method,
                        "now_playing": now_playing,
                    }));
                }
                _ => {
                    launch_local_spotify(db, Some(&resolved.uri))?;
                    return Ok(json!({
                        "ok": true,
                        "mode": "local_desktop",
                        "action": "play_query",
                        "query": q,
                        "uri": resolved.uri,
                        "direct_play": resolved.is_direct_item,
                        "resolved_title": resolved.resolved_title,
                        "playback_started": false,
                        "method": "windows_uri_fallback",
                        "now_playing": Value::Null,
                    }));
                }
            }
        }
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
                let playback_started = if action == "play" && wait_for_mpris_ready(8_000) {
                    std::thread::sleep(Duration::from_millis(400));
                    let _ = mpris_call_player_method("org.mpris.MediaPlayer2.Player.Play");
                    mpris_playback_status().as_deref() == Some("Playing")
                } else {
                    false
                };
                return Ok(json!({
                    "ok": true,
                    "mode": "local_desktop",
                    "action": action,
                    "launched": true,
                    "playback_started": playback_started,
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
    let resolved_target = if action == "play_query" {
        let q = query_owned
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| {
                AppError::validation(
                    "Provide 'query' (song, artist, album, Spotify URI, or open.spotify.com link).",
                )
            })?;
        Some(resolve_spotify_target(q).await?)
    } else {
        None
    };
    let db_c = db.clone();
    tokio::task::spawn_blocking(move || {
        local_spotify_control(
            Some(&db_c),
            action,
            query_owned.as_deref(),
            volume,
            resolved_target,
        )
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
        "Control the installed Spotify desktop app directly (open, play, pause, toggle, next, previous, play_query, volume 0-100). For play_query, pass the plain song and artist name instead of guessing Spotify IDs; it resolves tracks when possible and starts playback automatically."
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

    #[test]
    fn validates_spotify_ids_and_extracts_uri_parts() {
        assert!(is_valid_spotify_id("0VjIjW4GlUZAMYd2vXMi3b"));
        assert!(!is_valid_spotify_id("short_id"));
        assert!(!is_valid_spotify_id("0VjIjW4GlUZAMYd2vXMi3_"));
        assert!(!is_valid_spotify_id("0VjIjW4GlUZAMYd2vXMi3-"));
        assert!(!is_valid_spotify_id("0VjIjW4GlUZAMYd2vXMi3bb"));

        assert_eq!(
            extract_spotify_uri_parts("spotify:track:0VjIjW4GlUZAMYd2vXMi3b"),
            Some(("track".to_string(), "0VjIjW4GlUZAMYd2vXMi3b".to_string()))
        );
        assert_eq!(
            extract_spotify_uri_parts("spotify:PLAYLIST:37i9dQZF1DXcBWIGoYBM5M"),
            Some((
                "playlist".to_string(),
                "37i9dQZF1DXcBWIGoYBM5M".to_string()
            ))
        );
        assert_eq!(extract_spotify_uri_parts("spotify:track:latest_mr_b"), None);
        assert_eq!(extract_spotify_uri_parts("spotify:search:blinding"), None);
    }

    #[test]
    fn cleans_conversational_spotify_queries() {
        assert_eq!(
            clean_spotify_query("  play Blinding Lights on Spotify  "),
            "Blinding Lights"
        );
        assert_eq!(
            clean_spotify_query("Play Starboy in spotify"),
            "Starboy"
        );
        assert_eq!(clean_spotify_query("Starboy"), "Starboy");
        assert_eq!(clean_spotify_query("play"), "play");
        assert_eq!(clean_spotify_query("spotify"), "spotify");
    }

    #[test]
    fn scores_and_selects_wikidata_tracks_safely() {
        assert_eq!(
            score_query_title_match("Blinding Lights by The Weeknd", "Blinding Lights song by The Weeknd"),
            3
        );
        assert_eq!(
            score_query_title_match("Blinding Lights", "Unrelated Classical Piece"),
            0
        );

        let search_qids = vec![
            "Q1".to_string(),
            "Q2".to_string(),
            "Q3".to_string(),
            "Q4".to_string(),
        ];
        let entities = json!({
            "Q1": {
                "labels": { "en": { "value": "Unrelated Track" } },
                "descriptions": { "en": { "value": "2020 single by Someone" } },
                "claims": {
                    "P2207": [{ "mainsnak": { "datavalue": { "value": "1111111111111111111111" } } }]
                }
            },
            "Q2": {
                "labels": { "en": { "value": "Blinding Lights" } },
                "descriptions": { "en": { "value": "2019 single by The Weeknd" } },
                "claims": {
                    "P2207": [{ "mainsnak": { "datavalue": { "value": "bad_id" } } }]
                }
            },
            "Q3": {
                "labels": { "en": { "value": "Blinding Lights" } },
                "descriptions": { "en": { "value": "2019 single by The Weeknd" } },
                "claims": {
                    "P2207": [{ "mainsnak": { "datavalue": { "value": "0VjIjW4GlUZAMYd2vXMi3b" } } }]
                }
            },
            "Q4": {
                "labels": { "en": { "value": "Blinding Lights Acoustic" } },
                "descriptions": { "en": { "value": "cover" } },
                "claims": {
                    "P2207": [{ "mainsnak": { "datavalue": { "value": "2222222222222222222222" } } }]
                }
            }
        });

        assert_eq!(
            select_best_wikidata_track("Blinding Lights", &search_qids, &entities),
            Some((
                "0VjIjW4GlUZAMYd2vXMi3b".to_string(),
                "Blinding Lights".to_string()
            ))
        );
        assert_eq!(
            select_best_wikidata_track("Completely Different Song", &search_qids, &entities),
            None
        );
    }

    #[test]
    fn builds_safe_windows_uia_script_and_parses_results() {
        let script = build_windows_play_query_script(
            "spotify:search:Don't%20Stop\r\nMe\0",
            &["don't".to_string(), "stop\nme".to_string()],
            false,
        );
        assert!(script.contains("Start-Process 'spotify:search:Don''t%20StopMe'"));
        assert!(script.contains("'don''t', 'stopme'"));
        assert!(script.contains("winBottom - 130"));
        assert!(script.contains("winLeft + 140"));
        assert!(script.contains("UIAutomationClient"));
        assert!(script.contains("InvokePattern"));
        assert!(!script.contains('\0'));

        assert_eq!(
            parse_windows_play_result("PLAYING||The Weeknd - Blinding Lights"),
            (
                true,
                "uia_or_uri_playing".to_string(),
                Some("The Weeknd - Blinding Lights".to_string())
            )
        );
        assert_eq!(
            parse_windows_play_result("INVOKED||Play Blinding Lights||Spotify Free"),
            (
                true,
                "uia_invoked".to_string(),
                Some("Spotify Free".to_string())
            )
        );
        assert_eq!(
            parse_windows_play_result("OPENED||Spotify Free"),
            (
                false,
                "uri_opened_only".to_string(),
                Some("Spotify Free".to_string())
            )
        );
        assert_eq!(
            parse_windows_play_result(""),
            (false, "unknown".to_string(), None)
        );
    }
}
