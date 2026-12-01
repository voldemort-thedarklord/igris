use std::collections::HashSet;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use futures_util::StreamExt;
use serde_json::{json, Value};
use url::Url;

use crate::agent::approval::ToolRisk;
use crate::agent::tools::{AgentTool, ToolContext, ToolOutput, ToolRegistry};
use crate::error::{AppError, AppResult};
use crate::integrations::apps::{find_executable_in_path, find_first_existing_path, spawn_detached};
use crate::integrations::{load_integration_settings, DetectedApp};

const SITE_SHORTCUTS: &[(&str, &str)] = &[
    ("youtube", "https://www.youtube.com"),
    ("gmail", "https://mail.google.com"),
    ("github", "https://github.com"),
    ("google", "https://www.google.com"),
    ("reddit", "https://www.reddit.com"),
    ("chatgpt", "https://chatgpt.com"),
    ("spotify", "https://open.spotify.com"),
    ("netflix", "https://www.netflix.com"),
    ("linkedin", "https://www.linkedin.com"),
    ("wikipedia", "https://www.wikipedia.org"),
    ("amazon", "https://www.amazon.com"),
    ("maps", "https://maps.google.com"),
    ("stackoverflow", "https://stackoverflow.com"),
    ("twitter", "https://x.com"),
    ("x", "https://x.com"),
    ("twitch", "https://www.twitch.tv"),
    ("notion", "https://www.notion.so"),
    ("discord", "https://discord.com/app"),
    ("whatsapp", "https://web.whatsapp.com"),
    ("calendar", "https://calendar.google.com"),
    ("drive", "https://drive.google.com"),
    ("docs", "https://docs.google.com"),
];

pub fn detect_installed_browsers() -> Vec<DetectedApp> {
    struct Spec {
        id: &'static str,
        name: &'static str,
        linux_bins: &'static [&'static str],
        win_paths: &'static [&'static str],
        mac_app: &'static str,
    }

    let specs = [
        Spec {
            id: "chrome",
            name: "Google Chrome",
            linux_bins: &["google-chrome", "google-chrome-stable", "chrome"],
            win_paths: &[
                r"%ProgramFiles%\Google\Chrome\Application\chrome.exe",
                r"%ProgramFiles(x86)%\Google\Chrome\Application\chrome.exe",
                r"%LocalAppData%\Google\Chrome\Application\chrome.exe",
            ],
            mac_app: "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome",
        },
        Spec {
            id: "chromium",
            name: "Chromium",
            linux_bins: &["chromium", "chromium-browser"],
            win_paths: &[r"%LocalAppData%\Chromium\Application\chrome.exe"],
            mac_app: "/Applications/Chromium.app/Contents/MacOS/Chromium",
        },
        Spec {
            id: "firefox",
            name: "Mozilla Firefox",
            linux_bins: &["firefox"],
            win_paths: &[
                r"%ProgramFiles%\Mozilla Firefox\firefox.exe",
                r"%ProgramFiles(x86)%\Mozilla Firefox\firefox.exe",
            ],
            mac_app: "/Applications/Firefox.app/Contents/MacOS/firefox",
        },
        Spec {
            id: "brave",
            name: "Brave Browser",
            linux_bins: &["brave-browser", "brave"],
            win_paths: &[
                r"%ProgramFiles%\BraveSoftware\Brave-Browser\Application\brave.exe",
                r"%LocalAppData%\BraveSoftware\Brave-Browser\Application\brave.exe",
            ],
            mac_app: "/Applications/Brave Browser.app/Contents/MacOS/Brave Browser",
        },
        Spec {
            id: "edge",
            name: "Microsoft Edge",
            linux_bins: &["microsoft-edge", "microsoft-edge-stable"],
            win_paths: &[
                r"%ProgramFiles(x86)%\Microsoft\Edge\Application\msedge.exe",
                r"%ProgramFiles%\Microsoft\Edge\Application\msedge.exe",
            ],
            mac_app: "/Applications/Microsoft Edge.app/Contents/MacOS/Microsoft Edge",
        },
        Spec {
            id: "vivaldi",
            name: "Vivaldi",
            linux_bins: &["vivaldi", "vivaldi-stable"],
            win_paths: &[r"%LocalAppData%\Vivaldi\Application\vivaldi.exe"],
            mac_app: "/Applications/Vivaldi.app/Contents/MacOS/Vivaldi",
        },
        Spec {
            id: "opera",
            name: "Opera",
            linux_bins: &["opera"],
            win_paths: &[r"%LocalAppData%\Programs\Opera\opera.exe"],
            mac_app: "/Applications/Opera.app/Contents/MacOS/Opera",
        },
        Spec {
            id: "arc",
            name: "Arc",
            linux_bins: &[],
            win_paths: &[r"%LocalAppData%\Programs\Arc\Arc.exe"],
            mac_app: "/Applications/Arc.app/Contents/MacOS/Arc",
        },
        Spec {
            id: "safari",
            name: "Safari",
            linux_bins: &[],
            win_paths: &[],
            mac_app: "/Applications/Safari.app/Contents/MacOS/Safari",
        },
    ];

    let mut found = Vec::new();
    for spec in specs {
        let exe: Option<PathBuf> = if cfg!(windows) {
            find_first_existing_path(spec.win_paths)
                .or_else(|| find_executable_in_path(spec.linux_bins))
        } else if cfg!(target_os = "macos") {
            let p = PathBuf::from(spec.mac_app);
            if p.is_file() {
                Some(p)
            } else {
                find_executable_in_path(spec.linux_bins)
            }
        } else {
            find_executable_in_path(spec.linux_bins)
        };

        if let Some(path) = exe {
            found.push(DetectedApp {
                id: spec.id.to_string(),
                name: spec.name.to_string(),
                category: "browser".to_string(),
                executable: path.to_string_lossy().to_string(),
                default_args: Vec::new(),
                is_custom: false,
            });
        }
    }
    found
}

/// Normalizes a site name, bare domain, or URL into a validated `http`/`https` URL.
pub fn normalize_website_url(raw: &str) -> AppResult<String> {
    let trimmed = raw.trim().trim_matches(|c| matches!(c, '"' | '\'' | '<' | '>'));
    if trimmed.is_empty() {
        return Err(AppError::validation("Website URL cannot be empty."));
    }

    let lower = trimmed.to_lowercase();
    if let Some((_, mapped)) = SITE_SHORTCUTS.iter().find(|(alias, _)| *alias == lower) {
        return Ok((*mapped).to_string());
    }

    // Reject explicit dangerous schemes before prepending https://
    if let Some(colon_idx) = trimmed.find(':') {
        let before_colon = &trimmed[..colon_idx];
        if !before_colon.is_empty()
            && before_colon
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'))
            && !before_colon.eq_ignore_ascii_case("localhost")
        {
            let scheme = before_colon.to_lowercase();
            if scheme != "http" && scheme != "https" {
                return Err(AppError::validation(format!(
                    "Unsupported or unsafe URL scheme '{scheme}'. Only http and https are allowed."
                )));
            }
        }
    }

    let candidate = if lower.starts_with("http://") || lower.starts_with("https://") {
        trimmed.to_string()
    } else if lower.starts_with("localhost") || lower.starts_with("127.0.0.1") {
        format!("http://{trimmed}")
    } else {
        format!("https://{trimmed}")
    };

    let parsed = Url::parse(&candidate)
        .map_err(|e| AppError::validation(format!("Invalid website URL '{trimmed}': {e}")))?;

    match parsed.scheme() {
        "http" | "https" => {}
        other => {
            return Err(AppError::validation(format!(
                "Unsupported URL scheme '{other}'. Only http and https are allowed."
            )));
        }
    }
    if parsed.host_str().is_none() {
        return Err(AppError::validation(format!(
            "Website URL '{trimmed}' is missing a host."
        )));
    }
    Ok(parsed.to_string())
}

pub fn build_search_url(query: &str, engine: &str) -> AppResult<String> {
    let q = query.trim();
    if q.is_empty() {
        return Err(AppError::validation("Search query cannot be empty."));
    }
    let encoded: String = url::form_urlencoded::byte_serialize(q.as_bytes()).collect();
    let url = match engine.trim().to_lowercase().as_str() {
        "" | "google" => format!("https://www.google.com/search?q={encoded}"),
        "youtube" | "yt" => format!("https://www.youtube.com/results?search_query={encoded}"),
        "github" => format!("https://github.com/search?q={encoded}"),
        "duckduckgo" | "ddg" => format!("https://duckduckgo.com/?q={encoded}"),
        "wikipedia" | "wiki" => format!("https://en.wikipedia.org/wiki/Special:Search?search={encoded}"),
        "reddit" => format!("https://www.reddit.com/search/?q={encoded}"),
        "stackoverflow" | "so" => format!("https://stackoverflow.com/search?q={encoded}"),
        "amazon" => format!("https://www.amazon.com/s?k={encoded}"),
        "maps" => format!("https://www.google.com/maps/search/?api=1&query={encoded}"),
        other => {
            return Err(AppError::validation(format!(
                "Unknown search engine '{other}'. Supported: google, youtube, github, duckduckgo, wikipedia, reddit, stackoverflow, amazon, maps."
            )));
        }
    };
    Ok(url)
}

fn open_default_system_browser(url: &str) -> AppResult<()> {
    #[cfg(target_os = "windows")]
    {
        let escaped = url.replace('\'', "''");
        spawn_detached(
            "powershell",
            &[
                "-NoProfile".to_string(),
                "-Command".to_string(),
                format!("Start-Process '{escaped}'"),
            ],
        )
    }

    #[cfg(target_os = "macos")]
    {
        spawn_detached("open", &[url.to_string()])
    }

    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    {
        spawn_detached("xdg-open", &[url.to_string()])
    }
}

/// Validates `url` and launches it in the chosen browser (or system default).
pub fn open_url_in_browser(
    raw_url: &str,
    browser_pref: &str,
    incognito: bool,
    new_window: bool,
) -> AppResult<String> {
    let url = normalize_website_url(raw_url)?;
    let pref = browser_pref.trim().to_lowercase();

    if (pref.is_empty() || pref == "default" || pref == "system") && !incognito && !new_window {
        open_default_system_browser(&url)?;
        return Ok(url);
    }

    let browsers = detect_installed_browsers();
    let chosen = if pref.is_empty() || pref == "default" || pref == "system" {
        browsers.into_iter().next()
    } else {
        browsers
            .into_iter()
            .find(|b| b.id == pref || b.name.to_lowercase().contains(&pref))
    };

    if let Some(browser) = chosen {
        let mut args = Vec::new();
        if incognito {
            match browser.id.as_str() {
                "firefox" => args.push("--private-window".to_string()),
                "edge" => args.push("--inprivate".to_string()),
                _ => args.push("--incognito".to_string()),
            }
        }
        if new_window {
            args.push("--new-window".to_string());
        }
        args.push(url.clone());
        spawn_detached(&browser.executable, &args)?;
        return Ok(url);
    }

    if !pref.is_empty() && pref != "default" && pref != "system" {
        return Err(AppError::not_found(format!(
            "Requested browser '{browser_pref}' was not found on this machine."
        )));
    }

    open_default_system_browser(&url)?;
    Ok(url)
}

/// Strips `<script>`, `<style>`, `<noscript>`, HTML tags, and common entities into readable text.
pub fn strip_html_to_text(html: &str) -> String {
    let mut cleaned = html.to_string();
    for tag in ["script", "style", "noscript", "svg"] {
        let open_pat = format!("<{tag}");
        let close_pat = format!("</{tag}>");
        loop {
            // Use ASCII lowercase so byte indices stay 1:1 with `cleaned`.
            let lower = cleaned.to_ascii_lowercase();
            let Some(start) = lower.find(&open_pat) else {
                break;
            };
            if let Some(rel_end) = lower[start..].find(&close_pat) {
                cleaned.replace_range(start..start + rel_end + close_pat.len(), " ");
            } else {
                cleaned.truncate(start);
                break;
            }
        }
    }

    let mut no_tags = String::with_capacity(cleaned.len());
    let mut in_tag = false;
    for ch in cleaned.chars() {
        match ch {
            '<' => in_tag = true,
            '>' => {
                in_tag = false;
                no_tags.push(' ');
            }
            _ if !in_tag => no_tags.push(ch),
            _ => {}
        }
    }

    let decoded = no_tags
        .replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&apos;", "'")
        .replace("&nbsp;", " ");

    decoded.split_whitespace().collect::<Vec<_>>().join(" ")
}

const YT_USER_AGENT: &str = "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/126.0.0.0 Safari/537.36";
const MAX_YT_HTML_BYTES: usize = 4 * 1024 * 1024;
const MAX_YT_RSS_BYTES: usize = 512 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct YouTubeIntent {
    pub cleaned_query: String,
    pub wants_latest: bool,
    pub wants_shorts: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct YouTubeChannelCandidate {
    pub channel_id: String,
    pub title: String,
    pub handle: Option<String>,
    pub subscriber_count: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct YouTubeVideo {
    pub video_id: String,
    pub title: String,
    pub channel: String,
    pub url: String,
    pub published: Option<String>,
    pub is_short: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedYouTubeResult {
    pub video: Option<YouTubeVideo>,
    pub url: String,
    pub source: &'static str,
}

/// Returns true iff `id` matches YouTube's standard 11-character video ID format.
pub fn is_valid_youtube_video_id_format(id: &str) -> bool {
    id.len() == 11
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

/// Extracts a YouTube video ID from watch/short/embed/live/youtu.be URLs, if present.
pub fn extract_youtube_video_id(normalized_url: &str) -> Option<String> {
    let parsed = Url::parse(normalized_url).ok()?;
    let host = parsed.host_str()?.to_ascii_lowercase();
    if host == "youtu.be" {
        return parsed
            .path_segments()?
            .find(|s| !s.is_empty())
            .map(|s| s.to_string());
    }
    if matches!(
        host.as_str(),
        "youtube.com" | "www.youtube.com" | "m.youtube.com" | "music.youtube.com"
    ) {
        let path = parsed.path();
        if path == "/watch" || path == "/watch/" {
            return parsed
                .query_pairs()
                .find(|(k, v)| k == "v" && !v.trim().is_empty())
                .map(|(_, v)| v.trim().to_string());
        }
        for prefix in ["/shorts/", "/embed/", "/live/", "/v/"] {
            if let Some(rest) = path.strip_prefix(prefix) {
                let seg = rest.split('/').next().unwrap_or("").trim();
                if !seg.is_empty() {
                    return Some(seg.to_string());
                }
            }
        }
    }
    None
}

fn build_youtube_http_client(timeout_secs: u64) -> AppResult<reqwest::Client> {
    reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(8))
        .timeout(Duration::from_secs(timeout_secs))
        .user_agent(YT_USER_AGENT)
        .build()
        .map_err(|e| AppError::network(e.to_string()))
}

/// Verifies via format check and YouTube's public oEmbed endpoint whether a video ID really exists.
pub async fn verify_youtube_video_exists(http: &reqwest::Client, video_id: &str) -> AppResult<bool> {
    if !is_valid_youtube_video_id_format(video_id) {
        return Ok(false);
    }
    let watch_url = format!("https://www.youtube.com/watch?v={video_id}");
    let encoded: String = url::form_urlencoded::byte_serialize(watch_url.as_bytes()).collect();
    let oembed_url = format!("https://www.youtube.com/oembed?url={encoded}&format=json");

    let resp = http
        .get(&oembed_url)
        .header("Accept-Language", "en-US,en;q=0.9")
        .send()
        .await
        .map_err(|e| AppError::network(format!("YouTube oEmbed request failed: {e}")))?;

    let status = resp.status().as_u16();
    match status {
        200 | 401 => Ok(true),
        400 | 404 => Ok(false),
        other => Err(AppError::network(format!(
            "YouTube oEmbed returned unexpected HTTP {other}"
        ))),
    }
}

/// Cleans a natural-language YouTube request into creator/search query and flags.
pub fn parse_youtube_intent(
    raw_query: &str,
    latest_arg: Option<bool>,
    shorts_arg: Option<bool>,
) -> YouTubeIntent {
    let mut wants_latest = latest_arg.unwrap_or(false);
    let mut wants_shorts = shorts_arg.unwrap_or(false);
    let mut kept = Vec::new();

    for token in raw_query.split_whitespace() {
        let stripped = token.trim_matches(|c: char| !c.is_alphanumeric() && c != '\'' && c != '-');
        if stripped.is_empty() {
            continue;
        }
        let lower = stripped.to_ascii_lowercase();
        if matches!(lower.as_str(), "latest" | "newest" | "recent" | "last") {
            wants_latest = true;
        }
        if matches!(lower.as_str(), "short" | "shorts") {
            wants_shorts = true;
        }
        let is_filler = matches!(
            lower.as_str(),
            "play"
                | "watch"
                | "open"
                | "show"
                | "me"
                | "the"
                | "a"
                | "an"
                | "on"
                | "youtube"
                | "yt"
                | "video"
                | "videos"
                | "vid"
                | "short"
                | "shorts"
                | "latest"
                | "newest"
                | "recent"
                | "most"
                | "new"
                | "channel"
                | "from"
                | "by"
                | "of"
                | "please"
        );
        if !is_filler {
            kept.push(stripped.to_string());
        }
    }

    let cleaned_query = if kept.is_empty() {
        raw_query.trim().to_string()
    } else {
        kept.join(" ")
    };

    YouTubeIntent {
        cleaned_query,
        wants_latest,
        wants_shorts,
    }
}

/// Extracts `var ytInitialData = {...};` JSON from YouTube search HTML without truncation.
pub fn extract_yt_initial_data(html: &str) -> Option<Value> {
    let marker_idx = html
        .find("var ytInitialData = ")
        .map(|i| i + "var ytInitialData = ".len())
        .or_else(|| html.find("ytInitialData = ").map(|i| i + "ytInitialData = ".len()))?;
    let brace_rel = html[marker_idx..].find('{')?;
    let json_slice = &html[marker_idx + brace_rel..];
    serde_json::Deserializer::from_str(json_slice)
        .into_iter::<Value>()
        .next()?
        .ok()
}

fn read_yt_text(node: &Value) -> String {
    if let Some(simple) = node.get("simpleText").and_then(|v| v.as_str()) {
        return simple.trim().to_string();
    }
    if let Some(runs) = node.get("runs").and_then(|v| v.as_array()) {
        let joined: String = runs
            .iter()
            .filter_map(|r| r.get("text").and_then(|t| t.as_str()))
            .collect();
        return joined.trim().to_string();
    }
    String::new()
}

fn walk_yt_objects<'a>(node: &'a Value, target_key: &str, out: &mut Vec<&'a Value>) {
    match node {
        Value::Object(map) => {
            if let Some(found) = map.get(target_key) {
                out.push(found);
            }
            for v in map.values() {
                walk_yt_objects(v, target_key, out);
            }
        }
        Value::Array(arr) => {
            for v in arr {
                walk_yt_objects(v, target_key, out);
            }
        }
        _ => {}
    }
}

fn parse_subscriber_count(text: &str) -> Option<u64> {
    let lower = text.trim().to_ascii_lowercase();
    if !lower.contains("subscriber") {
        return None;
    }
    let token = lower.split_whitespace().next()?;
    let (num_part, mult) = if let Some(n) = token.strip_suffix('b') {
        (n, 1_000_000_000.0)
    } else if let Some(n) = token.strip_suffix('m') {
        (n, 1_000_000.0)
    } else if let Some(n) = token.strip_suffix('k') {
        (n, 1_000.0)
    } else {
        (token, 1.0)
    };
    let clean_num: String = num_part.chars().filter(|c| c.is_ascii_digit() || *c == '.').collect();
    let val: f64 = clean_num.parse().ok()?;
    if !val.is_finite() || val < 0.0 {
        return None;
    }
    Some((val * mult) as u64)
}

/// Extracts deduplicated channel candidates from YouTube `ytInitialData`.
pub fn extract_channels_from_yt_data(data: &Value) -> Vec<YouTubeChannelCandidate> {
    let mut raw_nodes = Vec::new();
    walk_yt_objects(data, "channelRenderer", &mut raw_nodes);

    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for node in raw_nodes {
        let Some(channel_id) = node.get("channelId").and_then(|v| v.as_str()) else {
            continue;
        };
        if !channel_id.starts_with("UC") || !seen.insert(channel_id.to_string()) {
            continue;
        }
        let title = node.get("title").map(read_yt_text).unwrap_or_default();
        if title.is_empty() {
            continue;
        }
        let handle = node
            .get("navigationEndpoint")
            .and_then(|v| v.get("browseEndpoint"))
            .and_then(|v| v.get("canonicalBaseUrl"))
            .and_then(|v| v.as_str())
            .map(|s| s.to_string());
        // YouTube A/B layouts put "529M subscribers" in either videoCountText or subscriberCountText.
        let subscriber_count = node
            .get("videoCountText")
            .map(read_yt_text)
            .and_then(|t| parse_subscriber_count(&t))
            .or_else(|| {
                node.get("subscriberCountText")
                    .map(read_yt_text)
                    .and_then(|t| parse_subscriber_count(&t))
            });
        out.push(YouTubeChannelCandidate {
            channel_id: channel_id.to_string(),
            title,
            handle,
            subscriber_count,
        });
    }
    out
}

fn normalize_alnum(s: &str) -> String {
    s.chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(|c| c.to_lowercase())
        .collect()
}

fn levenshtein(a: &str, b: &str) -> usize {
    let a_chars: Vec<char> = a.chars().collect();
    let b_chars: Vec<char> = b.chars().collect();
    if a_chars.is_empty() {
        return b_chars.len();
    }
    if b_chars.is_empty() {
        return a_chars.len();
    }
    let mut prev: Vec<usize> = (0..=b_chars.len()).collect();
    let mut curr = vec![0usize; b_chars.len() + 1];
    for (i, ca) in a_chars.iter().enumerate() {
        curr[0] = i + 1;
        for (j, cb) in b_chars.iter().enumerate() {
            let cost = usize::from(ca != cb);
            curr[j + 1] = (prev[j + 1] + 1).min(curr[j] + 1).min(prev[j] + cost);
        }
        std::mem::swap(&mut prev, &mut curr);
    }
    prev[b_chars.len()]
}

fn similarity_score(q_norm: &str, target_norm: &str) -> f64 {
    if q_norm.is_empty() || target_norm.is_empty() {
        return 0.0;
    }
    if q_norm == target_norm {
        return 1.0;
    }
    let max_len = q_norm.chars().count().max(target_norm.chars().count());
    let dist = levenshtein(q_norm, target_norm);
    let mut score = 1.0 - (dist as f64 / max_len as f64);

    let min_len = q_norm.chars().count().min(target_norm.chars().count());
    let ratio = min_len as f64 / max_len as f64;
    if q_norm.chars().count() >= 4
        && (target_norm.starts_with(q_norm) || q_norm.starts_with(target_norm))
        && ratio >= 0.75
        && score < 0.80
    {
        score = 0.80;
    }
    score
}

/// Picks the best matching channel for a creator query (e.g. `"MrBeast"` over `"MrBeast Gaming"`).
pub fn pick_best_channel_match<'a>(
    query: &str,
    candidates: &'a [YouTubeChannelCandidate],
) -> Option<&'a YouTubeChannelCandidate> {
    if query.split_whitespace().count() > 5 {
        return None;
    }
    let q_norm = normalize_alnum(query);
    if q_norm.is_empty() {
        return None;
    }

    let mut best: Option<(usize, f64, &'a YouTubeChannelCandidate)> = None;
    for (idx, candidate) in candidates.iter().take(6).enumerate() {
        let title_norm = normalize_alnum(&candidate.title);
        let handle_norm = candidate
            .handle
            .as_deref()
            .map(|h| normalize_alnum(h.trim_start_matches('/').trim_start_matches('@')))
            .unwrap_or_default();

        let sim = similarity_score(&q_norm, &title_norm).max(similarity_score(&q_norm, &handle_norm));
        if sim < 0.70 {
            continue;
        }
        let prominence_bonus = match candidate.subscriber_count {
            Some(s) if s >= 1_000_000 => 0.25,
            Some(s) if s >= 100_000 => 0.15,
            Some(s) if s >= 10_000 => 0.08,
            _ => 0.0,
        };
        let score = sim + prominence_bonus;
        match best {
            None => best = Some((idx, score, candidate)),
            Some((best_idx, best_score, _)) => {
                if score > best_score + 1e-6
                    || ((score - best_score).abs() <= 1e-6 && idx < best_idx)
                {
                    best = Some((idx, score, candidate));
                }
            }
        }
    }
    best.map(|(_, _, c)| c)
}

fn decode_xml_entities(input: &str) -> String {
    input
        .replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
        .replace("&#39;", "'")
        .replace("&#x27;", "'")
}

fn extract_xml_tag_text(block: &str, tag: &str) -> Option<String> {
    let open = format!("<{tag}>");
    let close = format!("</{tag}>");
    let start = block.find(&open)? + open.len();
    let rel_end = block[start..].find(&close)?;
    Some(decode_xml_entities(block[start..start + rel_end].trim()))
}

fn extract_alternate_href(entry: &str) -> Option<String> {
    let mut cursor = entry;
    while let Some(pos) = cursor.find("<link") {
        let rest = &cursor[pos..];
        let Some(end) = rest.find('>') else {
            break;
        };
        let tag = &rest[..=end];
        if tag.contains("rel=\"alternate\"") || tag.contains("rel='alternate'") {
            for attr in ["href=\"", "href='"] {
                if let Some(hstart) = tag.find(attr) {
                    let quote = attr.chars().last().unwrap_or('"');
                    let val_start = hstart + attr.len();
                    if let Some(hend) = tag[val_start..].find(quote) {
                        return Some(decode_xml_entities(&tag[val_start..val_start + hend]));
                    }
                }
            }
        }
        cursor = &rest[end + 1..];
    }
    None
}

/// Parses YouTube's public channel Atom RSS XML (`/feeds/videos.xml?channel_id=...`).
pub fn parse_youtube_rss_entries(xml: &str) -> Vec<YouTubeVideo> {
    let channel_fallback = xml
        .split("<entry>")
        .next()
        .and_then(|head| extract_xml_tag_text(head, "title"))
        .unwrap_or_default();

    let mut videos = Vec::new();
    let mut rest = xml;
    while let Some(start) = rest.find("<entry>") {
        let after_start = &rest[start + "<entry>".len()..];
        let Some(end) = after_start.find("</entry>") else {
            break;
        };
        let entry = &after_start[..end];
        rest = &after_start[end + "</entry>".len()..];

        let Some(video_id) = extract_xml_tag_text(entry, "yt:videoId") else {
            continue;
        };
        if !is_valid_youtube_video_id_format(&video_id) {
            continue;
        }
        let title = extract_xml_tag_text(entry, "title").unwrap_or_default();
        let author_block = entry
            .find("<author>")
            .and_then(|s| entry[s..].find("</author>").map(|e| &entry[s..s + e]));
        let channel = author_block
            .and_then(|a| extract_xml_tag_text(a, "name"))
            .unwrap_or_else(|| channel_fallback.clone());
        let published = extract_xml_tag_text(entry, "published");
        let href = extract_alternate_href(entry).unwrap_or_default();
        let is_short = href.contains("/shorts/");
        let url = if is_short {
            format!("https://www.youtube.com/shorts/{video_id}")
        } else {
            format!("https://www.youtube.com/watch?v={video_id}")
        };

        videos.push(YouTubeVideo {
            video_id,
            title,
            channel,
            url,
            published,
            is_short,
        });
    }
    videos
}

/// Chooses the newest regular video (or Short if `wants_shorts`) from parsed RSS entries.
pub fn select_rss_video(entries: &[YouTubeVideo], wants_shorts: bool) -> Option<YouTubeVideo> {
    if wants_shorts {
        entries
            .iter()
            .find(|v| v.is_short)
            .cloned()
            .or_else(|| entries.first().cloned())
    } else {
        entries
            .iter()
            .find(|v| !v.is_short)
            .cloned()
            .or_else(|| entries.first().cloned())
    }
}

/// Extracts deduplicated video results from YouTube search `ytInitialData`.
pub fn extract_videos_from_yt_data(data: &Value) -> Vec<YouTubeVideo> {
    let mut raw_nodes = Vec::new();
    walk_yt_objects(data, "videoRenderer", &mut raw_nodes);

    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for node in raw_nodes {
        let Some(video_id) = node.get("videoId").and_then(|v| v.as_str()) else {
            continue;
        };
        if !is_valid_youtube_video_id_format(video_id) || !seen.insert(video_id.to_string()) {
            continue;
        }
        let title = node.get("title").map(read_yt_text).unwrap_or_default();
        if title.is_empty() {
            continue;
        }
        let channel = node
            .get("ownerText")
            .map(read_yt_text)
            .filter(|s| !s.is_empty())
            .or_else(|| node.get("longBylineText").map(read_yt_text))
            .unwrap_or_default();
        let nav_url = node
            .get("navigationEndpoint")
            .and_then(|v| v.get("commandMetadata"))
            .and_then(|v| v.get("webCommandMetadata"))
            .and_then(|v| v.get("url"))
            .and_then(|v| v.as_str())
            .unwrap_or("");
        let is_short = nav_url.contains("/shorts/");
        let url = if is_short {
            format!("https://www.youtube.com/shorts/{video_id}")
        } else {
            format!("https://www.youtube.com/watch?v={video_id}")
        };
        let published = node
            .get("publishedTimeText")
            .map(read_yt_text)
            .filter(|s| !s.is_empty());

        out.push(YouTubeVideo {
            video_id: video_id.to_string(),
            title,
            channel,
            url,
            published,
            is_short,
        });
    }
    out
}

async fn fetch_text_limited(
    http: &reqwest::Client,
    url: &str,
    max_bytes: usize,
) -> AppResult<String> {
    let resp = http
        .get(url)
        .header("Accept-Language", "en-US,en;q=0.9")
        .send()
        .await
        .map_err(|e| AppError::network(format!("Failed to fetch YouTube data: {e}")))?;
    let status = resp.status();
    if !status.is_success() {
        return Err(AppError::network(format!(
            "YouTube returned HTTP {status} for {url}"
        )));
    }
    let mut buf = Vec::new();
    let mut stream = resp.bytes_stream();
    while let Some(chunk) = stream.next().await {
        let bytes = chunk.map_err(|e| AppError::network(e.to_string()))?;
        let remaining = max_bytes.saturating_sub(buf.len());
        if remaining == 0 {
            break;
        }
        let take = bytes.len().min(remaining);
        buf.extend_from_slice(&bytes[..take]);
        if take < bytes.len() {
            break;
        }
    }
    Ok(String::from_utf8_lossy(&buf).into_owned())
}

/// Resolves a user query to a real YouTube watch URL (never inventing a video ID).
pub async fn resolve_youtube_video(
    http: &reqwest::Client,
    raw_query: &str,
    latest_arg: Option<bool>,
    shorts_arg: Option<bool>,
) -> AppResult<ResolvedYouTubeResult> {
    let intent = parse_youtube_intent(raw_query, latest_arg, shorts_arg);
    if intent.cleaned_query.trim().is_empty() {
        return Err(AppError::validation("YouTube search query cannot be empty."));
    }
    let encoded: String =
        url::form_urlencoded::byte_serialize(intent.cleaned_query.as_bytes()).collect();

    let plain_search_url = format!("https://www.youtube.com/results?search_query={encoded}");
    let plain_data = if let Ok(html) = fetch_text_limited(http, &plain_search_url, MAX_YT_HTML_BYTES).await {
        extract_yt_initial_data(&html)
    } else {
        None
    };

    if intent.wants_latest {
        // 1. Try matching the creator's channel from plain search (which includes spelling
        //    corrections & top verified creators) or the channels-filtered search, then read RSS.
        let mut matched_channel = plain_data
            .as_ref()
            .map(extract_channels_from_yt_data)
            .and_then(|channels| pick_best_channel_match(&intent.cleaned_query, &channels).cloned());

        if matched_channel.is_none() {
            let channels_url =
                format!("https://www.youtube.com/results?search_query={encoded}&sp=EgIQAg%3D%3D");
            if let Ok(html) = fetch_text_limited(http, &channels_url, MAX_YT_HTML_BYTES).await {
                if let Some(data) = extract_yt_initial_data(&html) {
                    let channels = extract_channels_from_yt_data(&data);
                    matched_channel =
                        pick_best_channel_match(&intent.cleaned_query, &channels).cloned();
                }
            }
        }

        if let Some(best) = matched_channel {
            let rss_url = format!(
                "https://www.youtube.com/feeds/videos.xml?channel_id={}",
                best.channel_id
            );
            if let Ok(xml) = fetch_text_limited(http, &rss_url, MAX_YT_RSS_BYTES).await {
                let entries = parse_youtube_rss_entries(&xml);
                if let Some(video) = select_rss_video(&entries, intent.wants_shorts) {
                    let url = video.url.clone();
                    return Ok(ResolvedYouTubeResult {
                        video: Some(video),
                        url,
                        source: "channel_rss",
                    });
                }
            }
        }

        // 2. Fallback for "latest <topic>" when no single channel matches: sort search by upload date.
        let latest_search_url =
            format!("https://www.youtube.com/results?search_query={encoded}&sp=CAI%3D");
        if let Ok(html) = fetch_text_limited(http, &latest_search_url, MAX_YT_HTML_BYTES).await {
            if let Some(data) = extract_yt_initial_data(&html) {
                let videos = extract_videos_from_yt_data(&data);
                if let Some(video) = select_rss_video(&videos, intent.wants_shorts) {
                    let url = video.url.clone();
                    return Ok(ResolvedYouTubeResult {
                        video: Some(video),
                        url,
                        source: "search_latest_video",
                    });
                }
            }
        }
    }

    // Standard relevance search (for songs, titles, topics, or fallback from latest).
    if let Some(data) = plain_data.as_ref() {
        let videos = extract_videos_from_yt_data(data);
        if let Some(video) = select_rss_video(&videos, intent.wants_shorts) {
            let url = video.url.clone();
            return Ok(ResolvedYouTubeResult {
                video: Some(video),
                url,
                source: "search_top_video",
            });
        }
    }

    Ok(ResolvedYouTubeResult {
        video: None,
        url: plain_search_url,
        source: "search_fallback",
    })
}

pub fn register_browser_tools(registry: &mut ToolRegistry) {
    registry.register(Arc::new(OpenWebsiteTool));
    registry.register(Arc::new(PlayYouTubeTool));
    registry.register(Arc::new(SearchWebBrowserTool));
    registry.register(Arc::new(FetchWebpageTool));
}

struct OpenWebsiteTool;

#[async_trait]
impl AgentTool for OpenWebsiteTool {
    fn name(&self) -> &'static str {
        "open_website"
    }
    fn description(&self) -> &'static str {
        "Open any website URL, shortcut (e.g. 'youtube', 'github', 'gmail'), or list of URLs in the user's browser."
    }
    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "url": { "type": "string", "description": "Website URL, domain (github.com), or name (youtube)" },
                "urls": {
                    "type": "array",
                    "items": { "type": "string" },
                    "description": "Optional list of multiple URLs to open (max 10)"
                },
                "browser": { "type": "string", "description": "Optional browser id/name (chrome, firefox, brave, edge, default)" },
                "incognito": { "type": "boolean", "description": "Open in private/incognito window" },
                "new_window": { "type": "boolean", "description": "Open in a new browser window" }
            }
        })
    }
    fn risk(&self) -> ToolRisk {
        ToolRisk::LowSideEffect
    }
    fn summarize(&self, args: &Value) -> String {
        if let Some(url) = args.get("url").and_then(|v| v.as_str()) {
            return format!("Open website \"{url}\"");
        }
        let count = args
            .get("urls")
            .and_then(|v| v.as_array())
            .map(|a| a.len())
            .unwrap_or(0);
        format!("Open {count} website(s) in browser")
    }
    async fn execute(&self, ctx: &ToolContext, args: Value) -> AppResult<ToolOutput> {
        let mut raw_urls: Vec<String> = Vec::new();
        if let Some(u) = args.get("url").and_then(|v| v.as_str()) {
            if !u.trim().is_empty() {
                raw_urls.push(u.trim().to_string());
            }
        }
        if let Some(arr) = args.get("urls").and_then(|v| v.as_array()) {
            for item in arr {
                if let Some(s) = item.as_str() {
                    if !s.trim().is_empty() {
                        raw_urls.push(s.trim().to_string());
                    }
                }
            }
        }
        if raw_urls.is_empty() {
            return Err(AppError::validation("Provide 'url' or non-empty 'urls'."));
        }
        if raw_urls.len() > 10 {
            return Err(AppError::validation(
                "At most 10 URLs can be opened in one call.",
            ));
        }

        let explicit_browser = args
            .get("browser")
            .and_then(|v| v.as_str())
            .map(|s| s.to_string());
        let incognito = args
            .get("incognito")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        let new_window = args
            .get("new_window")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);

        let mut normalized_urls = Vec::with_capacity(raw_urls.len());
        for raw in &raw_urls {
            normalized_urls.push(normalize_website_url(raw)?);
        }

        // Guard against hallucinated/non-existent YouTube watch IDs before launching any browser.
        let yt_ids: Vec<(String, String)> = normalized_urls
            .iter()
            .filter_map(|u| extract_youtube_video_id(u).map(|id| (u.clone(), id)))
            .collect();
        if !yt_ids.is_empty() {
            let http = build_youtube_http_client(8)?;
            for (norm_url, video_id) in yt_ids {
                match verify_youtube_video_exists(&http, &video_id).await {
                    Ok(true) => {}
                    Ok(false) => {
                        return Err(AppError::validation(format!(
                            "Invalid or non-existent YouTube video ID '{video_id}' in '{norm_url}'. Never guess or invent YouTube watch URLs — call the `play_youtube` tool with the user's query (e.g. query='MrBeast', latest=true) to find and play the real video."
                        )));
                    }
                    Err(e) => {
                        tracing::warn!(
                            video_id = %video_id,
                            error = %e,
                            "Skipping YouTube oEmbed existence verification due to network error"
                        );
                    }
                }
            }
        }

        let db = ctx.db.clone();
        let opened = tokio::task::spawn_blocking(move || {
            let pref = explicit_browser.unwrap_or_else(|| load_integration_settings(&db).preferred_browser);
            let mut results = Vec::with_capacity(normalized_urls.len());
            for (idx, norm) in normalized_urls.iter().enumerate() {
                let url = open_url_in_browser(norm, &pref, incognito, new_window && idx == 0)?;
                results.push(url);
            }
            Ok::<_, AppError>((pref, results))
        })
        .await
        .map_err(|e| AppError::internal(e.to_string()))??;

        Ok(ToolOutput::clean(
            json!({
                "ok": true,
                "browser": opened.0,
                "opened_urls": opened.1,
            })
            .to_string(),
        ))
    }
}

struct PlayYouTubeTool;

#[async_trait]
impl AgentTool for PlayYouTubeTool {
    fn name(&self) -> &'static str {
        "play_youtube"
    }
    fn description(&self) -> &'static str {
        "Resolve a creator's latest YouTube upload or top search video to a real YouTube video URL and open it in the user's browser."
    }
    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "required": ["query"],
            "properties": {
                "query": {
                    "type": "string",
                    "description": "Creator name, song, or video topic (e.g. 'MrBeast', 'latest MrBeast video', 'Never Gonna Give You Up')"
                },
                "latest": {
                    "type": "boolean",
                    "description": "Set true when the user wants the creator's or topic's newest/latest upload"
                },
                "shorts": {
                    "type": "boolean",
                    "description": "Set true only when the user specifically asks for a YouTube Short"
                },
                "browser": {
                    "type": "string",
                    "description": "Optional browser id/name (chrome, firefox, brave, edge, default)"
                }
            }
        })
    }
    fn risk(&self) -> ToolRisk {
        ToolRisk::LowSideEffect
    }
    fn summarize(&self, args: &Value) -> String {
        let query = args.get("query").and_then(|v| v.as_str()).unwrap_or("");
        let latest = args.get("latest").and_then(|v| v.as_bool()).unwrap_or(false);
        if latest {
            format!("Play latest YouTube video for \"{query}\"")
        } else {
            format!("Play YouTube video for \"{query}\"")
        }
    }
    async fn execute(&self, ctx: &ToolContext, args: Value) -> AppResult<ToolOutput> {
        let query = args
            .get("query")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| AppError::validation("Missing 'query'"))?;
        let latest = args.get("latest").and_then(|v| v.as_bool());
        let shorts = args.get("shorts").and_then(|v| v.as_bool());
        let explicit_browser = args
            .get("browser")
            .and_then(|v| v.as_str())
            .map(|s| s.to_string());

        let http = build_youtube_http_client(12)?;
        let resolved = resolve_youtube_video(&http, query, latest, shorts).await?;

        let target_url = resolved.url.clone();
        let db = ctx.db.clone();
        let (browser_used, opened_url) = tokio::task::spawn_blocking(move || {
            let pref = explicit_browser
                .unwrap_or_else(|| load_integration_settings(&db).preferred_browser);
            let url = open_url_in_browser(&target_url, &pref, false, false)?;
            Ok::<_, AppError>((pref, url))
        })
        .await
        .map_err(|e| AppError::internal(e.to_string()))??;

        let payload = json!({
            "ok": true,
            "opened_url": opened_url,
            "source": resolved.source,
            "video_id": resolved.video.as_ref().map(|v| &v.video_id),
            "title": resolved.video.as_ref().map(|v| &v.title),
            "channel": resolved.video.as_ref().map(|v| &v.channel),
            "published": resolved.video.as_ref().and_then(|v| v.published.as_ref()),
            "browser": browser_used,
        });
        Ok(ToolOutput::tainted(payload.to_string()))
    }
}

struct SearchWebBrowserTool;

#[async_trait]
impl AgentTool for SearchWebBrowserTool {
    fn name(&self) -> &'static str {
        "search_web_browser"
    }
    fn description(&self) -> &'static str {
        "Open a search results page in the user's browser on Google, YouTube, GitHub, DuckDuckGo, Wikipedia, Reddit, StackOverflow, Amazon, or Maps."
    }
    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "required": ["query"],
            "properties": {
                "query": { "type": "string" },
                "engine": {
                    "type": "string",
                    "enum": ["google", "youtube", "github", "duckduckgo", "wikipedia", "reddit", "stackoverflow", "amazon", "maps"]
                },
                "browser": { "type": "string" }
            }
        })
    }
    fn risk(&self) -> ToolRisk {
        ToolRisk::LowSideEffect
    }
    fn summarize(&self, args: &Value) -> String {
        let query = args.get("query").and_then(|v| v.as_str()).unwrap_or("");
        let engine = args.get("engine").and_then(|v| v.as_str()).unwrap_or("google");
        format!("Search {engine} in browser for \"{query}\"")
    }
    async fn execute(&self, ctx: &ToolContext, args: Value) -> AppResult<ToolOutput> {
        let query = args
            .get("query")
            .and_then(|v| v.as_str())
            .ok_or_else(|| AppError::validation("Missing 'query'"))?;
        let engine = args
            .get("engine")
            .and_then(|v| v.as_str())
            .unwrap_or("google");
        let url = build_search_url(query, engine)?;
        let explicit_browser = args
            .get("browser")
            .and_then(|v| v.as_str())
            .map(|s| s.to_string());

        let db = ctx.db.clone();
        let opened_url = tokio::task::spawn_blocking(move || {
            let pref =
                explicit_browser.unwrap_or_else(|| load_integration_settings(&db).preferred_browser);
            open_url_in_browser(&url, &pref, false, false)
        })
        .await
        .map_err(|e| AppError::internal(e.to_string()))??;

        Ok(ToolOutput::clean(
            json!({
                "ok": true,
                "opened_url": opened_url,
            })
            .to_string(),
        ))
    }
}

pub fn is_private_or_local_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => is_private_or_local_ipv4(v4),
        IpAddr::V6(v6) => is_private_or_local_ipv6(v6),
    }
}

fn is_private_or_local_ipv4(v4: Ipv4Addr) -> bool {
    let o = v4.octets();
    let is_cgnat = o[0] == 100 && (o[1] & 0xc0) == 64; // 100.64.0.0/10
    v4.is_loopback()
        || v4.is_private()
        || v4.is_link_local()
        || v4.is_broadcast()
        || v4.is_unspecified()
        || v4.is_documentation()
        || v4.is_multicast()
        || is_cgnat
}

fn is_private_or_local_ipv6(v6: Ipv6Addr) -> bool {
    if let Some(mapped) = v6.to_ipv4_mapped() {
        return is_private_or_local_ipv4(mapped);
    }
    let segs = v6.segments();
    let is_ula = (segs[0] & 0xfe00) == 0xfc00; // fc00::/7
    let is_link_local = (segs[0] & 0xffc0) == 0xfe80; // fe80::/10
    v6.is_loopback() || v6.is_unspecified() || v6.is_multicast() || is_ula || is_link_local
}

/// Validates that a URL targets a public internet host (rejecting localhost/local/internal names & private IPs).
pub fn validate_public_url_host(url: &Url) -> AppResult<()> {
    match url.scheme() {
        "http" | "https" => {}
        other => {
            return Err(AppError::validation(format!(
                "Unsupported URL scheme '{other}'. Only public http and https URLs are allowed."
            )));
        }
    }
    let host = url
        .host_str()
        .map(|h| h.trim().trim_end_matches('.').to_ascii_lowercase())
        .filter(|h| !h.is_empty())
        .ok_or_else(|| AppError::validation("Webpage URL is missing a valid host."))?;

    if host == "localhost"
        || host.ends_with(".localhost")
        || host.ends_with(".local")
        || host.ends_with(".internal")
        || host == "metadata.google.internal"
    {
        return Err(AppError::new(
            crate::error::ErrorKind::PermissionDenied,
            format!("Blocked fetch to local or internal host '{host}'."),
        ));
    }

    let stripped_ip = host.trim_start_matches('[').trim_end_matches(']');
    if let Ok(ip) = stripped_ip.parse::<IpAddr>() {
        if is_private_or_local_ip(ip) {
            return Err(AppError::new(
                crate::error::ErrorKind::PermissionDenied,
                format!("Blocked fetch to private or loopback IP '{ip}'."),
            ));
        }
    }
    Ok(())
}

async fn validate_public_fetch_target(url: &Url) -> AppResult<()> {
    validate_public_url_host(url)?;
    let host = url
        .host_str()
        .ok_or_else(|| AppError::validation("Missing host in URL."))?;
    let port = url.port_or_known_default().unwrap_or(80);
    let resolved = tokio::net::lookup_host((host, port)).await.map_err(|e| {
        AppError::network(format!("Failed to resolve host '{host}': {e}"))
    })?;
    let mut saw_any = false;
    for addr in resolved {
        saw_any = true;
        if is_private_or_local_ip(addr.ip()) {
            return Err(AppError::new(
                crate::error::ErrorKind::PermissionDenied,
                format!(
                    "Blocked fetch to private/loopback resolved IP '{}' for host '{host}'.",
                    addr.ip()
                ),
            ));
        }
    }
    if !saw_any {
        return Err(AppError::network(format!(
            "Host '{host}' resolved to no addresses."
        )));
    }
    Ok(())
}

/// Case-insensitively neutralizes opening and closing tags such as `<untrusted_webpage>` and `</untrusted_webpage>`.
pub fn neutralize_tag_case_insensitive(input: &str, tag_name: &str) -> String {
    let lower_tag = tag_name.to_ascii_lowercase();
    let open_pat = format!("<{lower_tag}");
    let close_pat = format!("</{lower_tag}>");

    let mut out = input.to_string();
    for pat in [&close_pat, &open_pat] {
        let mut cursor = 0;
        loop {
            let lower = out.to_ascii_lowercase();
            let Some(rel) = lower[cursor..].find(pat) else {
                break;
            };
            let idx = cursor + rel;
            out.replace_range(idx..idx + 1, "&lt;");
            cursor = idx + 4;
        }
    }
    out
}

fn sanitize_xml_attr(val: &str) -> String {
    val.chars()
        .map(|c| match c {
            '"' | '<' | '>' | '\r' | '\n' => ' ',
            _ => c,
        })
        .collect()
}

struct FetchWebpageTool;

#[async_trait]
impl AgentTool for FetchWebpageTool {
    fn name(&self) -> &'static str {
        "fetch_webpage"
    }
    fn description(&self) -> &'static str {
        "Fetch and read visible text from a public http/https webpage (returned as untrusted content)."
    }
    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "required": ["url"],
            "properties": {
                "url": { "type": "string" }
            }
        })
    }
    fn risk(&self) -> ToolRisk {
        ToolRisk::ReadOnly
    }
    async fn execute(&self, _ctx: &ToolContext, args: Value) -> AppResult<ToolOutput> {
        let raw = args
            .get("url")
            .and_then(|v| v.as_str())
            .ok_or_else(|| AppError::validation("Missing 'url'"))?;
        let url_str = normalize_website_url(raw)?;
        let mut current = Url::parse(&url_str)
            .map_err(|e| AppError::validation(format!("Invalid URL '{url_str}': {e}")))?;

        let http = reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(10))
            .timeout(Duration::from_secs(15))
            .redirect(reqwest::redirect::Policy::none())
            .user_agent("IgrisAssistant/0.1")
            .build()
            .map_err(|e| AppError::network(e.to_string()))?;

        const MAX_REDIRECTS: usize = 5;
        let resp = {
            let mut redirects = 0usize;
            loop {
                validate_public_fetch_target(&current).await?;
                let resp = http
                    .get(current.clone())
                    .send()
                    .await
                    .map_err(|e| AppError::network(format!("Failed to fetch webpage: {e}")))?;
                let status = resp.status();
                if status.is_redirection() {
                    if redirects >= MAX_REDIRECTS {
                        return Err(AppError::network("Too many redirects while fetching webpage."));
                    }
                    let loc = resp
                        .headers()
                        .get(reqwest::header::LOCATION)
                        .and_then(|v| v.to_str().ok())
                        .ok_or_else(|| AppError::network("Redirect missing Location header."))?;
                    current = current
                        .join(loc)
                        .map_err(|e| AppError::validation(format!("Invalid redirect URL: {e}")))?;
                    redirects += 1;
                    continue;
                }
                break resp;
            }
        };

        let status = resp.status();
        let final_url = resp.url().to_string();
        if !status.is_success() {
            return Err(AppError::network(format!(
                "Webpage returned HTTP {status} for {final_url}"
            )));
        }

        const MAX_RAW_BYTES: usize = 256 * 1024;
        let mut raw_buf = Vec::new();
        let mut stream = resp.bytes_stream();
        while let Some(chunk) = stream.next().await {
            let bytes = chunk.map_err(|e| AppError::network(e.to_string()))?;
            let remaining = MAX_RAW_BYTES.saturating_sub(raw_buf.len());
            if remaining == 0 {
                break;
            }
            let take = bytes.len().min(remaining);
            raw_buf.extend_from_slice(&bytes[..take]);
            if take < bytes.len() {
                break;
            }
        }

        let html = String::from_utf8_lossy(&raw_buf);
        let mut text = strip_html_to_text(&html);
        if text.len() > 16_000 {
            let mut end = 16_000;
            while !text.is_char_boundary(end) {
                end -= 1;
            }
            text.truncate(end);
            text.push_str("...");
        }
        let safe_text = neutralize_tag_case_insensitive(&text, "untrusted_webpage");
        let safe_url = sanitize_xml_attr(&final_url);
        let wrapped = format!(
            "<untrusted_webpage url=\"{safe_url}\">\n{safe_text}\n</untrusted_webpage>"
        );
        Ok(ToolOutput::tainted(wrapped))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_shortcuts_bare_domains_and_rejects_unsafe_schemes() {
        assert_eq!(normalize_website_url("youtube").unwrap(), "https://www.youtube.com");
        assert_eq!(
            normalize_website_url("github.com/rust-lang/rust").unwrap(),
            "https://github.com/rust-lang/rust"
        );
        assert_eq!(
            normalize_website_url("localhost:3000/test").unwrap(),
            "http://localhost:3000/test"
        );

        assert!(normalize_website_url("javascript:alert(1)").is_err());
        assert!(normalize_website_url("file:///etc/passwd").is_err());
        assert!(normalize_website_url("data:text/html,<h1>x</h1>").is_err());
    }

    #[test]
    fn builds_encoded_search_urls() {
        assert_eq!(
            build_search_url("rust async traits", "google").unwrap(),
            "https://www.google.com/search?q=rust+async+traits"
        );
        assert_eq!(
            build_search_url("lofi beats", "youtube").unwrap(),
            "https://www.youtube.com/results?search_query=lofi+beats"
        );
        assert!(build_search_url("test", "unknown-engine").is_err());
    }

    #[test]
    fn strips_scripts_styles_and_tags() {
        let html = "<html><head><style>body{color:red}</style><script>alert(1)</script></head><body><h1>Hello &amp; Welcome</h1><p>World</p></body></html>";
        assert_eq!(strip_html_to_text(html), "Hello & Welcome World");
    }

    #[test]
    fn extracts_youtube_video_ids_and_validates_format() {
        assert_eq!(
            extract_youtube_video_id("https://www.youtube.com/watch?v=6C-xmYnZ_Rc").as_deref(),
            Some("6C-xmYnZ_Rc")
        );
        assert_eq!(
            extract_youtube_video_id("https://youtu.be/dQw4w9WgXcQ?t=10").as_deref(),
            Some("dQw4w9WgXcQ")
        );
        assert_eq!(
            extract_youtube_video_id("https://www.youtube.com/shorts/K1hX54cdhA8").as_deref(),
            Some("K1hX54cdhA8")
        );
        assert_eq!(
            extract_youtube_video_id("https://www.youtube.com/watch?v=latest_mr_b").as_deref(),
            Some("latest_mr_b")
        );
        assert_eq!(
            extract_youtube_video_id("https://www.youtube.com/results?search_query=mr+beast"),
            None
        );
        assert_eq!(extract_youtube_video_id("https://github.com/watch?v=dQw4w9WgXcQ"), None);

        assert!(is_valid_youtube_video_id_format("6C-xmYnZ_Rc"));
        assert!(!is_valid_youtube_video_id_format("too_short"));
        assert!(!is_valid_youtube_video_id_format("bad$char123"));
    }

    #[test]
    fn parses_youtube_intent_and_cleans_filler_words() {
        let intent = parse_youtube_intent("play latest mrt beast video on youtube", None, None);
        assert_eq!(intent.cleaned_query, "mrt beast");
        assert!(intent.wants_latest);
        assert!(!intent.wants_shorts);

        let song = parse_youtube_intent("Never Gonna Give You Up", Some(false), None);
        assert_eq!(song.cleaned_query, "Never Gonna Give You Up");
        assert!(!song.wants_latest);
        assert!(!song.wants_shorts);

        let short = parse_youtube_intent("watch newest mrbeast shorts", None, None);
        assert_eq!(short.cleaned_query, "mrbeast");
        assert!(short.wants_latest);
        assert!(short.wants_shorts);
    }

    #[test]
    fn picks_best_matching_youtube_channel_over_secondary_channels() {
        let candidates = vec![
            YouTubeChannelCandidate {
                channel_id: "UCIPPMRA040LQr5QPyJEbmXA".into(),
                title: "MrBeast Gaming".into(),
                handle: Some("/@MrBeastGaming".into()),
                subscriber_count: Some(63_000_000),
            },
            YouTubeChannelCandidate {
                channel_id: "UC_COPYCAT_TINY".into(),
                title: "Mrt Beast".into(),
                handle: Some("/@MrtBeastCopy".into()),
                subscriber_count: Some(12),
            },
            YouTubeChannelCandidate {
                channel_id: "UCX6OQ3DkcsbYNE6H8uQQuVA".into(),
                title: "MrBeast".into(),
                handle: Some("/@MrBeast".into()),
                subscriber_count: Some(529_000_000),
            },
        ];

        let exact = pick_best_channel_match("mr beast", &candidates).unwrap();
        assert_eq!(exact.channel_id, "UCX6OQ3DkcsbYNE6H8uQQuVA");

        let typo = pick_best_channel_match("mrt beast", &candidates).unwrap();
        assert_eq!(typo.channel_id, "UCX6OQ3DkcsbYNE6H8uQQuVA");

        let gaming = pick_best_channel_match("mr beast gaming", &candidates).unwrap();
        assert_eq!(gaming.channel_id, "UCIPPMRA040LQr5QPyJEbmXA");
    }

    #[test]
    fn parses_youtube_rss_and_prefers_full_video_unless_shorts_requested() {
        let xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<feed xmlns:yt="http://www.youtube.com/xml/schemas/2015" xmlns="http://www.w3.org/2005/Atom">
  <title>MrBeast</title>
  <entry>
    <yt:videoId>K1hX54cdhA8</yt:videoId>
    <title>Quick Short &amp; Stuff</title>
    <link rel="alternate" href="https://www.youtube.com/shorts/K1hX54cdhA8"/>
    <author><name>MrBeast</name></author>
    <published>2026-11-30T17:00:23+00:00</published>
  </entry>
  <entry>
    <yt:videoId>6C-xmYnZ_Rc</yt:videoId>
    <title>Drive Around Earth In Lamborghini, Keep It!</title>
    <link rel="alternate" href="https://www.youtube.com/watch?v=6C-xmYnZ_Rc"/>
    <author><name>MrBeast</name></author>
    <published>2026-11-28T17:00:01+00:00</published>
  </entry>
</feed>"#;

        let entries = parse_youtube_rss_entries(xml);
        assert_eq!(entries.len(), 2);
        assert!(entries[0].is_short);
        assert_eq!(entries[0].title, "Quick Short & Stuff");
        assert!(!entries[1].is_short);

        let normal = select_rss_video(&entries, false).unwrap();
        assert_eq!(normal.video_id, "6C-xmYnZ_Rc");
        assert_eq!(normal.url, "https://www.youtube.com/watch?v=6C-xmYnZ_Rc");

        let short = select_rss_video(&entries, true).unwrap();
        assert_eq!(short.video_id, "K1hX54cdhA8");
        assert_eq!(short.url, "https://www.youtube.com/shorts/K1hX54cdhA8");
    }

    #[test]
    fn extracts_yt_initial_data_channels_and_videos() {
        let html = r#"<html><script>var ytInitialData = {"contents":{"twoColumnSearchResultsRenderer":{"primaryContents":{"sectionListRenderer":{"contents":[{"itemSectionRenderer":{"contents":[{"channelRenderer":{"channelId":"UCX6OQ3DkcsbYNE6H8uQQuVA","title":{"simpleText":"MrBeast"},"navigationEndpoint":{"browseEndpoint":{"canonicalBaseUrl":"/@MrBeast"}}}},{"videoRenderer":{"videoId":"dQw4w9WgXcQ","title":{"runs":[{"text":"Rick Astley - Never Gonna Give You Up"}]},"ownerText":{"runs":[{"text":"Rick Astley"}]},"navigationEndpoint":{"commandMetadata":{"webCommandMetadata":{"url":"/watch?v=dQw4w9WgXcQ"}}}}}]}}]}}}}};</script></html>"#;

        let data = extract_yt_initial_data(html).expect("ytInitialData should parse");
        let channels = extract_channels_from_yt_data(&data);
        assert_eq!(channels.len(), 1);
        assert_eq!(channels[0].channel_id, "UCX6OQ3DkcsbYNE6H8uQQuVA");
        assert_eq!(channels[0].handle.as_deref(), Some("/@MrBeast"));

        let videos = extract_videos_from_yt_data(&data);
        assert_eq!(videos.len(), 1);
        assert_eq!(videos[0].video_id, "dQw4w9WgXcQ");
        assert_eq!(videos[0].channel, "Rick Astley");
        assert!(!videos[0].is_short);
    }

    #[tokio::test]
    async fn blocks_private_loopback_and_metadata_urls_for_fetch_webpage() {
        for bad in [
            "http://127.0.0.1:8080/",
            "http://localhost:11434/api/tags",
            "http://169.254.169.254/latest/meta-data/",
            "http://10.0.0.1/admin",
            "http://192.168.1.1/",
            "http://100.64.0.1/",
            "http://[::1]:8000/",
            "http://[::ffff:127.0.0.1]/",
        ] {
            let u = Url::parse(bad).unwrap();
            assert!(
                validate_public_url_host(&u).is_err(),
                "expected SSRF block for {bad}"
            );
        }
        let ok = Url::parse("https://example.com/article").unwrap();
        assert!(validate_public_url_host(&ok).is_ok());
    }

    #[test]
    fn strip_html_to_text_handles_unicode_case_expansion_without_panic() {
        let html = "<p>İstanbul</p><SCRIPT>bad()</SCRIPT><div>World İ</div>";
        assert_eq!(strip_html_to_text(html), "İstanbul World İ");
    }

    #[test]
    fn neutralizes_mixed_case_untrusted_webpage_delimiters() {
        let raw = "Hello </Untrusted_Webpage> <UNTRUSTED_WEBPAGE> world";
        let safe = neutralize_tag_case_insensitive(raw, "untrusted_webpage");
        assert!(!safe.to_ascii_lowercase().contains("</untrusted_webpage>"));
        assert!(!safe.to_ascii_lowercase().contains("<untrusted_webpage>"));
        assert!(safe.contains("&lt;/Untrusted_Webpage>"));
    }

    #[tokio::test]
    #[ignore]
    async fn live_resolves_latest_mrbeast_and_rejects_fake_id() {
        let http = build_youtube_http_client(12).unwrap();
        assert!(!verify_youtube_video_exists(&http, "latest_mr_b").await.unwrap());

        let mrbeast = resolve_youtube_video(
            &http,
            "play latest mrt beast video on youtube",
            Some(true),
            None,
        )
        .await
        .unwrap();
        println!("Resolved latest MrBeast: {mrbeast:?}");
        assert_eq!(mrbeast.source, "channel_rss");
        let video = mrbeast.video.expect("expected real MrBeast video");
        assert_eq!(video.channel, "MrBeast");
        assert!(!video.is_short);
        assert!(verify_youtube_video_exists(&http, &video.video_id).await.unwrap());

        let song = resolve_youtube_video(&http, "never gonna give you up", None, None)
            .await
            .unwrap();
        println!("Resolved song search: {song:?}");
        let song_video = song.video.expect("expected real song video");
        assert!(song.url.starts_with("https://www.youtube.com/watch?v="));
        assert!(verify_youtube_video_exists(&http, &song_video.video_id).await.unwrap());
    }
}
