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
        spawn_detached(
            "cmd",
            &[
                "/C".to_string(),
                "start".to_string(),
                "".to_string(),
                url.to_string(),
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
            let lower = cleaned.to_lowercase();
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

pub fn register_browser_tools(registry: &mut ToolRegistry) {
    registry.register(Arc::new(OpenWebsiteTool));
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

        let db = ctx.db.clone();
        let opened = tokio::task::spawn_blocking(move || {
            let pref = explicit_browser.unwrap_or_else(|| load_integration_settings(&db).preferred_browser);
            let mut results = Vec::with_capacity(raw_urls.len());
            for (idx, raw) in raw_urls.iter().enumerate() {
                let url = open_url_in_browser(raw, &pref, incognito, new_window && idx == 0)?;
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
        let url = normalize_website_url(raw)?;

        let http = reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(10))
            .timeout(Duration::from_secs(15))
            .user_agent("IgrisAssistant/0.1")
            .build()
            .map_err(|e| AppError::network(e.to_string()))?;

        let resp = http
            .get(&url)
            .send()
            .await
            .map_err(|e| AppError::network(format!("Failed to fetch webpage: {e}")))?;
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
        let safe_text = text.replace("</untrusted_webpage>", "&lt;/untrusted_webpage&gt;");
        let wrapped = format!(
            "<untrusted_webpage url=\"{}\">\n{}\n</untrusted_webpage>",
            final_url, safe_text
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
}
