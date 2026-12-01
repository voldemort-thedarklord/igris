use std::collections::HashSet;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::Arc;

use async_trait::async_trait;
use serde_json::{json, Value};

use crate::agent::approval::ToolRisk;
use crate::agent::tools::{AgentTool, ToolContext, ToolOutput, ToolRegistry};
use crate::db::Database;
use crate::error::{AppError, AppResult};
use crate::integrations::browser::detect_installed_browsers;
use crate::integrations::fs::expand_user_path;
use crate::integrations::{load_integration_settings, CustomAppInput, DetectedApp};
use crate::settings::{get_setting, set_setting};

const CONNECTED_APPS_KEY: &str = "connected_apps";

/// Scans `PATH` (cross-platform) for the first matching executable binary name.
pub fn find_executable_in_path(candidates: &[&str]) -> Option<PathBuf> {
    let path_var = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&path_var) {
        for name in candidates {
            let full = dir.join(name);
            if full.is_file() {
                return Some(full);
            }
            #[cfg(windows)]
            {
                if !name.contains('.') {
                    for ext in [".exe", ".cmd", ".bat"] {
                        let with_ext = dir.join(format!("{name}{ext}"));
                        if with_ext.is_file() {
                            return Some(with_ext);
                        }
                    }
                }
            }
        }
    }
    None
}

/// Expands `%ENV_VAR%` placeholders on Windows/Unix and returns the first existing file path.
pub fn find_first_existing_path(templates: &[&str]) -> Option<PathBuf> {
    for raw in templates {
        let mut resolved = String::new();
        let mut rest = *raw;
        while let Some(start) = rest.find('%') {
            resolved.push_str(&rest[..start]);
            let after_start = &rest[start + 1..];
            if let Some(end) = after_start.find('%') {
                let var = &after_start[..end];
                if let Ok(val) = std::env::var(var) {
                    resolved.push_str(&val);
                }
                rest = &after_start[end + 1..];
            } else {
                resolved.push('%');
                rest = after_start;
                break;
            }
        }
        resolved.push_str(rest);
        if resolved.is_empty() {
            continue;
        }
        let p = PathBuf::from(&resolved);
        if p.exists() {
            return Some(p);
        }
    }
    None
}

/// Spawns an external GUI/CLI application detached without blocking Igris.
pub fn spawn_detached(executable: &str, args: &[String]) -> AppResult<()> {
    let trimmed = executable.trim();
    if trimmed.is_empty() {
        return Err(AppError::validation("Application executable cannot be empty."));
    }

    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        let lower = trimmed.to_lowercase();
        if lower.ends_with(".cmd") || lower.ends_with(".bat") {
            for arg in args {
                if arg.contains(['&', '|', '^', '%', '<', '>', '\n', '\r', '\0']) {
                    return Err(AppError::validation(
                        "Rejected unsafe shell metacharacter in Windows batch argument.",
                    ));
                }
            }
            let mut cmd = Command::new("cmd");
            cmd.arg("/C").arg(trimmed).args(args);
            cmd.stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .creation_flags(0x08000000);
            cmd.spawn()
                .map_err(|e| AppError::io(format!("Failed to launch '{trimmed}': {e}")))?;
            return Ok(());
        }
        let mut cmd = Command::new(trimmed);
        cmd.args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .creation_flags(0x08000000);
        cmd.spawn()
            .map_err(|e| AppError::io(format!("Failed to launch '{trimmed}': {e}")))?;
        return Ok(());
    }

    #[cfg(not(windows))]
    {
        let mut cmd = Command::new(trimmed);
        cmd.args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        cmd.spawn()
            .map_err(|e| AppError::io(format!("Failed to launch '{trimmed}': {e}")))?;
        Ok(())
    }
}

pub fn detect_installed_apps() -> Vec<DetectedApp> {
    struct AppSpec {
        id: &'static str,
        name: &'static str,
        category: &'static str,
        bins: &'static [&'static str],
        win_paths: &'static [&'static str],
        mac_app: &'static str,
    }

    let specs = [
        AppSpec {
            id: "vscode",
            name: "Visual Studio Code",
            category: "editor",
            bins: &["code"],
            win_paths: &[
                r"%LocalAppData%\Programs\Microsoft VS Code\Code.exe",
                r"%LocalAppData%\Programs\Microsoft VS Code\bin\code.cmd",
                r"%ProgramFiles%\Microsoft VS Code\Code.exe",
                r"%ProgramFiles%\Microsoft VS Code\bin\code.cmd",
            ],
            mac_app: "/Applications/Visual Studio Code.app/Contents/Resources/app/bin/code",
        },
        AppSpec {
            id: "vscode-insiders",
            name: "VS Code Insiders",
            category: "editor",
            bins: &["code-insiders"],
            win_paths: &[
                r"%LocalAppData%\Programs\Microsoft VS Code Insiders\bin\code-insiders.cmd",
            ],
            mac_app: "/Applications/Visual Studio Code - Insiders.app/Contents/Resources/app/bin/code",
        },
        AppSpec {
            id: "cursor",
            name: "Cursor",
            category: "editor",
            bins: &["cursor"],
            win_paths: &[
                r"%LocalAppData%\Programs\cursor\Cursor.exe",
                r"%LocalAppData%\Programs\Cursor\Cursor.exe",
            ],
            mac_app: "/Applications/Cursor.app/Contents/Resources/app/bin/cursor",
        },
        AppSpec {
            id: "windsurf",
            name: "Windsurf",
            category: "editor",
            bins: &["windsurf"],
            win_paths: &[r"%LocalAppData%\Programs\Windsurf\Windsurf.exe"],
            mac_app: "/Applications/Windsurf.app/Contents/Resources/app/bin/windsurf",
        },
        AppSpec {
            id: "zed",
            name: "Zed",
            category: "editor",
            bins: &["zed", "zeditor"],
            win_paths: &[r"%LocalAppData%\Programs\Zed\Zed.exe"],
            mac_app: "/Applications/Zed.app/Contents/MacOS/cli",
        },
        AppSpec {
            id: "sublime",
            name: "Sublime Text",
            category: "editor",
            bins: &["subl"],
            win_paths: &[
                r"%ProgramFiles%\Sublime Text\subl.exe",
                r"%ProgramFiles%\Sublime Text 3\subl.exe",
            ],
            mac_app: "/Applications/Sublime Text.app/Contents/SharedSupport/bin/subl",
        },
        AppSpec {
            id: "agy",
            name: "Antigravity",
            category: "editor",
            bins: &["agy"],
            win_paths: &[r"%LocalAppData%\Programs\Antigravity\Antigravity.exe"],
            mac_app: "/Applications/Antigravity.app/Contents/MacOS/Antigravity",
        },
        AppSpec {
            id: "nvim",
            name: "Neovim",
            category: "editor",
            bins: &["nvim"],
            win_paths: &[r"%ProgramFiles%\Neovim\bin\nvim.exe"],
            mac_app: "",
        },
        AppSpec {
            id: "idea",
            name: "IntelliJ IDEA",
            category: "editor",
            bins: &["idea", "intellij-idea-community", "intellij-idea-ultimate"],
            win_paths: &[],
            mac_app: "/Applications/IntelliJ IDEA.app/Contents/MacOS/idea",
        },
        AppSpec {
            id: "pycharm",
            name: "PyCharm",
            category: "editor",
            bins: &["pycharm", "pycharm-community", "pycharm-professional"],
            win_paths: &[],
            mac_app: "/Applications/PyCharm.app/Contents/MacOS/pycharm",
        },
        AppSpec {
            id: "webstorm",
            name: "WebStorm",
            category: "editor",
            bins: &["webstorm"],
            win_paths: &[],
            mac_app: "/Applications/WebStorm.app/Contents/MacOS/webstorm",
        },
        AppSpec {
            id: "android-studio",
            name: "Android Studio",
            category: "editor",
            bins: &["studio", "android-studio"],
            win_paths: &[r"%ProgramFiles%\Android\Android Studio\bin\studio64.exe"],
            mac_app: "/Applications/Android Studio.app/Contents/MacOS/studio",
        },
        AppSpec {
            id: "spotify",
            name: "Spotify",
            category: "media",
            bins: &["spotify", "com.spotify.Client"],
            win_paths: &[
                r"%AppData%\Spotify\Spotify.exe",
                r"%LocalAppData%\Microsoft\WindowsApps\Spotify.exe",
                r"%LocalAppData%\Spotify\Spotify.exe",
            ],
            mac_app: "/Applications/Spotify.app/Contents/MacOS/Spotify",
        },
        AppSpec {
            id: "discord",
            name: "Discord",
            category: "app",
            bins: &["discord"],
            win_paths: &[r"%LocalAppData%\Discord\Update.exe"],
            mac_app: "/Applications/Discord.app/Contents/MacOS/Discord",
        },
        AppSpec {
            id: "slack",
            name: "Slack",
            category: "app",
            bins: &["slack"],
            win_paths: &[r"%LocalAppData%\slack\slack.exe"],
            mac_app: "/Applications/Slack.app/Contents/MacOS/Slack",
        },
        AppSpec {
            id: "telegram",
            name: "Telegram",
            category: "app",
            bins: &["telegram-desktop", "Telegram"],
            win_paths: &[r"%AppData%\Telegram Desktop\Telegram.exe"],
            mac_app: "/Applications/Telegram.app/Contents/MacOS/Telegram",
        },
        AppSpec {
            id: "obsidian",
            name: "Obsidian",
            category: "app",
            bins: &["obsidian"],
            win_paths: &[r"%LocalAppData%\Programs\obsidian\Obsidian.exe"],
            mac_app: "/Applications/Obsidian.app/Contents/MacOS/Obsidian",
        },
        AppSpec {
            id: "postman",
            name: "Postman",
            category: "app",
            bins: &["postman"],
            win_paths: &[r"%LocalAppData%\Postman\Postman.exe"],
            mac_app: "/Applications/Postman.app/Contents/MacOS/Postman",
        },
        AppSpec {
            id: "vlc",
            name: "VLC Media Player",
            category: "media",
            bins: &["vlc"],
            win_paths: &[r"%ProgramFiles%\VideoLAN\VLC\vlc.exe"],
            mac_app: "/Applications/VLC.app/Contents/MacOS/VLC",
        },
    ];

    let mut out = Vec::new();
    for spec in specs {
        let exe: Option<PathBuf> = if cfg!(windows) {
            find_first_existing_path(spec.win_paths).or_else(|| find_executable_in_path(spec.bins))
        } else if cfg!(target_os = "macos") {
            let mac_p = if spec.mac_app.is_empty() {
                None
            } else {
                let p = PathBuf::from(spec.mac_app);
                p.exists().then_some(p)
            };
            mac_p.or_else(|| find_executable_in_path(spec.bins))
        } else {
            let mut found = find_executable_in_path(spec.bins);
            if found.is_none() && spec.id == "spotify" {
                let mut extra: Vec<PathBuf> = vec![
                    PathBuf::from("/snap/bin/spotify"),
                    PathBuf::from("/var/lib/flatpak/exports/bin/com.spotify.Client"),
                ];
                if let Some(home) = dirs::home_dir() {
                    extra.push(home.join(".local/share/flatpak/exports/bin/com.spotify.Client"));
                }
                found = extra.into_iter().find(|p| p.is_file());
            }
            found
        };

        if let Some(path) = exe {
            out.push(DetectedApp {
                id: spec.id.to_string(),
                name: spec.name.to_string(),
                category: spec.category.to_string(),
                executable: path.to_string_lossy().to_string(),
                default_args: Vec::new(),
                is_custom: false,
            });
        }
    }

    out.extend(detect_installed_browsers());
    out
}

pub fn list_custom_apps(db: &Database) -> Vec<DetectedApp> {
    get_setting(db, CONNECTED_APPS_KEY)
        .ok()
        .flatten()
        .and_then(|v| serde_json::from_value::<Vec<DetectedApp>>(v).ok())
        .unwrap_or_default()
}

pub fn save_custom_app(db: &Database, input: CustomAppInput) -> AppResult<DetectedApp> {
    let name = input.name.trim().to_string();
    let executable = input.executable.trim().to_string();
    if name.is_empty() || executable.is_empty() {
        return Err(AppError::validation(
            "App name and executable command/path are required.",
        ));
    }
    let category = match input.category.trim().to_lowercase().as_str() {
        "editor" | "browser" | "media" | "app" => input.category.trim().to_lowercase(),
        _ => "app".to_string(),
    };
    let slug: String = name
        .to_lowercase()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect();
    let id = input
        .id
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| format!("custom-{}", slug.trim_matches('-')));

    let entry = DetectedApp {
        id: id.clone(),
        name,
        category,
        executable,
        default_args: input
            .default_args
            .into_iter()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect(),
        is_custom: true,
    };

    let mut list = list_custom_apps(db);
    if let Some(pos) = list.iter().position(|a| a.id == id) {
        list[pos] = entry.clone();
    } else {
        list.push(entry.clone());
    }
    set_setting(db, CONNECTED_APPS_KEY, &serde_json::to_value(&list)?)?;
    let _ = db.checkpoint();
    Ok(entry)
}

pub fn delete_custom_app(db: &Database, id: &str) -> AppResult<()> {
    let mut list = list_custom_apps(db);
    let before = list.len();
    list.retain(|a| a.id != id);
    if list.len() == before {
        return Err(AppError::not_found(format!("Custom app '{id}' not found.")));
    }
    set_setting(db, CONNECTED_APPS_KEY, &serde_json::to_value(&list)?)?;
    let _ = db.checkpoint();
    Ok(())
}

pub fn list_all_apps(db: &Database) -> Vec<DetectedApp> {
    let mut all = list_custom_apps(db);
    let mut seen_ids: HashSet<String> = all.iter().map(|a| a.id.clone()).collect();
    for detected in detect_installed_apps() {
        if seen_ids.insert(detected.id.clone()) {
            all.push(detected);
        }
    }
    all
}

/// Formats CLI arguments to open `target_path` (optionally at `line`) for the chosen code editor.
pub fn build_editor_args(
    editor_id: &str,
    default_args: &[String],
    target_path: &str,
    line: Option<u64>,
) -> Vec<String> {
    let mut args = default_args.to_vec();
    let lower = editor_id.to_lowercase();
    if let Some(ln) = line.filter(|&l| l > 0) {
        if matches!(
            lower.as_str(),
            "vscode" | "vscode-insiders" | "cursor" | "windsurf"
        ) || lower.contains("code")
        {
            args.push("-g".to_string());
            args.push(format!("{target_path}:{ln}"));
            return args;
        }
        if matches!(lower.as_str(), "zed" | "sublime") {
            args.push(format!("{target_path}:{ln}"));
            return args;
        }
    }
    args.push(target_path.to_string());
    args
}

fn find_app_by_query<'a>(apps: &'a [DetectedApp], query: &str) -> Option<&'a DetectedApp> {
    let q = query.trim().to_lowercase();
    if q.is_empty() {
        return None;
    }
    let normalized = match q.as_str() {
        "vs code" | "vscode" | "visual studio code" => "vscode",
        "sublime" | "sublime text" => "sublime",
        "google chrome" => "chrome",
        "firefox" | "mozilla firefox" => "firefox",
        _ => q.as_str(),
    };

    apps.iter()
        .find(|a| a.id.eq_ignore_ascii_case(normalized))
        .or_else(|| apps.iter().find(|a| a.name.eq_ignore_ascii_case(&q)))
        .or_else(|| {
            apps.iter()
                .find(|a| a.id.to_lowercase().contains(normalized) || a.name.to_lowercase().contains(&q))
        })
}

pub fn open_in_code_editor(
    db: &Database,
    raw_path: &str,
    editor_opt: Option<&str>,
    line: Option<u64>,
) -> AppResult<(DetectedApp, String)> {
    let path = expand_user_path(raw_path)?;
    if !path.exists() {
        return Err(AppError::not_found(format!(
            "Target path does not exist: {}",
            path.display()
        )));
    }
    let all = list_all_apps(db);
    let editors: Vec<DetectedApp> = all
        .into_iter()
        .filter(|a| a.category == "editor")
        .collect();
    if editors.is_empty() {
        return Err(AppError::not_found(
            "No code editor detected. Add your editor in Settings -> Integrations.",
        ));
    }

    let pref = editor_opt
        .filter(|s| !s.trim().is_empty())
        .map(|s| s.to_string())
        .unwrap_or_else(|| load_integration_settings(db).default_code_editor);

    let chosen = if pref.eq_ignore_ascii_case("auto") {
        editors[0].clone()
    } else {
        find_app_by_query(&editors, &pref)
            .cloned()
            .ok_or_else(|| {
                AppError::not_found(format!(
                    "Requested code editor '{pref}' not found. Available: {}",
                    editors
                        .iter()
                        .map(|e| e.name.as_str())
                        .collect::<Vec<_>>()
                        .join(", ")
                ))
            })?
    };

    let target_str = path.to_string_lossy().to_string();
    let args = build_editor_args(&chosen.id, &chosen.default_args, &target_str, line);
    spawn_detached(&chosen.executable, &args)?;
    Ok((chosen, target_str))
}

pub fn launch_registered_app(
    db: &Database,
    app_query: &str,
    extra_args: &[String],
    target_path: Option<&str>,
) -> AppResult<DetectedApp> {
    let all = list_all_apps(db);
    let chosen = find_app_by_query(&all, app_query).cloned().ok_or_else(|| {
        AppError::not_found(format!(
            "App '{app_query}' was not detected and is not in Custom Apps (add it in Settings -> Integrations)."
        ))
    })?;

    let mut args = chosen.default_args.clone();
    args.extend(extra_args.iter().cloned());
    if let Some(tp) = target_path.filter(|s| !s.trim().is_empty()) {
        let expanded = expand_user_path(tp)?;
        args.push(expanded.to_string_lossy().to_string());
    }
    spawn_detached(&chosen.executable, &args)?;
    Ok(chosen)
}

pub fn register_app_tools(registry: &mut ToolRegistry) {
    registry.register(Arc::new(ListInstalledAppsTool));
    registry.register(Arc::new(OpenInEditorTool));
    registry.register(Arc::new(LaunchAppTool));
}

struct ListInstalledAppsTool;

#[async_trait]
impl AgentTool for ListInstalledAppsTool {
    fn name(&self) -> &'static str {
        "list_installed_apps"
    }
    fn description(&self) -> &'static str {
        "List detected and custom connected apps, code editors, and browsers installed on this computer."
    }
    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "category": {
                    "type": "string",
                    "enum": ["all", "editor", "browser", "media", "app"],
                    "description": "Optional category filter"
                }
            }
        })
    }
    fn risk(&self) -> ToolRisk {
        ToolRisk::ReadOnly
    }
    async fn execute(&self, ctx: &ToolContext, args: Value) -> AppResult<ToolOutput> {
        let cat = args
            .get("category")
            .and_then(|v| v.as_str())
            .unwrap_or("all")
            .to_lowercase();
        let db = ctx.db.clone();
        let apps = tokio::task::spawn_blocking(move || {
            let mut list = list_all_apps(&db);
            if cat != "all" && !cat.is_empty() {
                list.retain(|a| a.category == cat);
            }
            list
        })
        .await
        .map_err(|e| AppError::internal(e.to_string()))?;
        Ok(ToolOutput::clean(serde_json::to_string(&apps)?))
    }
}

struct OpenInEditorTool;

#[async_trait]
impl AgentTool for OpenInEditorTool {
    fn name(&self) -> &'static str {
        "open_in_editor"
    }
    fn description(&self) -> &'static str {
        "Open any file or folder in a code editor (VS Code, Cursor, Zed, Sublime, Windsurf, or configured default)."
    }
    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "required": ["path"],
            "properties": {
                "path": { "type": "string", "description": "File or project folder path (~ supported)" },
                "editor": { "type": "string", "description": "Optional editor id/name (e.g. vscode, cursor, zed, subl)" },
                "line": { "type": "integer", "description": "Optional 1-based line number to jump to" }
            }
        })
    }
    fn risk(&self) -> ToolRisk {
        ToolRisk::LowSideEffect
    }
    fn summarize(&self, args: &Value) -> String {
        let path = args.get("path").and_then(|v| v.as_str()).unwrap_or("");
        let editor = args
            .get("editor")
            .and_then(|v| v.as_str())
            .unwrap_or("default code editor");
        format!("Open \"{path}\" in {editor}")
    }
    async fn execute(&self, ctx: &ToolContext, args: Value) -> AppResult<ToolOutput> {
        let path = args
            .get("path")
            .and_then(|v| v.as_str())
            .ok_or_else(|| AppError::validation("Missing 'path'"))?
            .to_string();
        let editor = args
            .get("editor")
            .and_then(|v| v.as_str())
            .map(|s| s.to_string());
        let line = args.get("line").and_then(|v| v.as_u64());
        let db = ctx.db.clone();
        let (chosen, opened) = tokio::task::spawn_blocking(move || {
            open_in_code_editor(&db, &path, editor.as_deref(), line)
        })
        .await
        .map_err(|e| AppError::internal(e.to_string()))??;
        Ok(ToolOutput::clean(
            json!({
                "ok": true,
                "editor": chosen.name,
                "executable": chosen.executable,
                "path": opened,
                "line": line,
            })
            .to_string(),
        ))
    }
}

struct LaunchAppTool;

#[async_trait]
impl AgentTool for LaunchAppTool {
    fn name(&self) -> &'static str {
        "launch_app"
    }
    fn description(&self) -> &'static str {
        "Launch any detected or custom connected third-party application (Spotify, Discord, Slack, VS Code, VLC, etc.)."
    }
    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "required": ["app"],
            "properties": {
                "app": { "type": "string", "description": "Application name or id" },
                "target_path": { "type": "string", "description": "Optional file/folder path to pass as final argument" },
                "args": {
                    "type": "array",
                    "items": { "type": "string" },
                    "description": "Optional CLI arguments"
                }
            }
        })
    }
    fn risk(&self) -> ToolRisk {
        ToolRisk::LowSideEffect
    }
    fn summarize(&self, args: &Value) -> String {
        let app = args.get("app").and_then(|v| v.as_str()).unwrap_or("");
        let extra = args
            .get("args")
            .and_then(|v| v.as_array())
            .map(|a| {
                a.iter()
                    .filter_map(|x| x.as_str())
                    .collect::<Vec<_>>()
                    .join(" ")
            })
            .unwrap_or_default();
        if extra.is_empty() {
            format!("Launch application \"{app}\"")
        } else {
            format!("Launch application \"{app}\" with args \"{extra}\"")
        }
    }
    async fn execute(&self, ctx: &ToolContext, args: Value) -> AppResult<ToolOutput> {
        let app = args
            .get("app")
            .and_then(|v| v.as_str())
            .ok_or_else(|| AppError::validation("Missing 'app'"))?
            .to_string();
        let target_path = args
            .get("target_path")
            .and_then(|v| v.as_str())
            .map(|s| s.to_string());
        let extra_args: Vec<String> = args
            .get("args")
            .and_then(|v| v.as_array())
            .map(|arr| {
                arr.iter()
                    .filter_map(|v| v.as_str().map(|s| s.to_string()))
                    .collect()
            })
            .unwrap_or_default();
        if extra_args.len() > 16 {
            return Err(AppError::validation(
                "At most 16 CLI arguments may be passed to launch_app.",
            ));
        }
        for arg in &extra_args {
            if arg.contains(['\0', '\r', '\n']) {
                return Err(AppError::validation(
                    "Application arguments cannot contain NUL or newline characters.",
                ));
            }
        }

        let db = ctx.db.clone();
        let chosen = tokio::task::spawn_blocking(move || {
            launch_registered_app(&db, &app, &extra_args, target_path.as_deref())
        })
        .await
        .map_err(|e| AppError::internal(e.to_string()))??;
        Ok(ToolOutput::clean(
            json!({
                "ok": true,
                "app": chosen.name,
                "executable": chosen.executable,
            })
            .to_string(),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::secrets::InMemorySecretStore;

    #[test]
    fn builds_correct_editor_line_args() {
        assert_eq!(
            build_editor_args("vscode", &[], "/tmp/a.rs", Some(42)),
            vec!["-g", "/tmp/a.rs:42"]
        );
        assert_eq!(
            build_editor_args("cursor", &["--reuse-window".into()], "/tmp/a.rs", Some(10)),
            vec!["--reuse-window", "-g", "/tmp/a.rs:10"]
        );
        assert_eq!(
            build_editor_args("zed", &[], "/tmp/a.rs", Some(5)),
            vec!["/tmp/a.rs:5"]
        );
        assert_eq!(
            build_editor_args("custom-notepad", &[], "/tmp/a.rs", Some(5)),
            vec!["/tmp/a.rs"]
        );
    }

    #[test]
    fn custom_app_crud_and_alias_lookup() {
        let dir = std::env::temp_dir().join(format!("igris_apps_test_{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let db = Database::open(&dir.join("test.db"), &InMemorySecretStore::new()).unwrap();

        let saved = save_custom_app(
            &db,
            CustomAppInput {
                id: None,
                name: "Helix Editor".into(),
                category: "editor".into(),
                executable: "hx".into(),
                default_args: vec!["--vsplit".into()],
            },
        )
        .expect("save custom app");
        assert!(saved.is_custom);
        assert_eq!(list_custom_apps(&db).len(), 1);

        let all = list_all_apps(&db);
        assert_eq!(find_app_by_query(&all, "helix").unwrap().executable, "hx");

        delete_custom_app(&db, &saved.id).expect("delete custom app");
        assert!(list_custom_apps(&db).is_empty());

        let _ = std::fs::remove_dir_all(dir);
    }
}
