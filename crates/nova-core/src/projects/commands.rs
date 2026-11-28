use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::process::{Child, Command};
use tokio::sync::Mutex;
use ts_rs::TS;

use crate::error::{AppError, AppResult, ErrorKind};

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ProjectCommandOutputEvent {
    pub project_id: String,
    pub stream: String,
    pub line: String,
    pub dev_url: Option<String>,
    pub exited: bool,
    pub exit_code: Option<i32>,
}

fn is_valid_npm_pkg(token: &str) -> bool {
    if token.is_empty() || token.len() > 214 || token.starts_with('-') {
        return false;
    }
    let rest = if let Some(after_at) = token.strip_prefix('@') {
        let Some((scope, pkg)) = after_at.split_once('/') else {
            return false;
        };
        if !is_valid_pkg_segment(scope) {
            return false;
        }
        pkg
    } else {
        token
    };

    let (name, version) = match rest.split_once('@') {
        Some((n, v)) => (n, Some(v)),
        None => (rest, None),
    };
    if !is_valid_pkg_segment(name) {
        return false;
    }
    if let Some(ver) = version {
        if ver.is_empty()
            || !ver
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_' | '^' | '~' | '<' | '>' | '=' | '*'))
        {
            return false;
        }
    }
    true
}

fn is_valid_pkg_segment(s: &str) -> bool {
    let mut chars = s.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    if !(first.is_ascii_lowercase() || first.is_ascii_digit() || first == '~' || first == '-') {
        return false;
    }
    s.chars()
        .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '-' | '.' | '_' | '~'))
}

/// Validates and parses an allow-listed npm command without invoking a shell.
/// Allowed:
/// - `npm install`
/// - `npm install <valid-npm-pkgs...>`
/// - `npm run dev|build|start|lint`
pub fn parse_allowed_npm_command(raw: &str) -> AppResult<Vec<String>> {
    let tokens: Vec<&str> = raw.split_whitespace().collect();
    if tokens.len() < 2 || tokens[0] != "npm" {
        return Err(AppError::new(
            ErrorKind::PermissionDenied,
            "Only allow-listed 'npm install ...' or 'npm run <dev|build|start|lint>' commands are permitted.",
        ));
    }

    for tok in &tokens {
        if tok.contains([';', '|', '&', '$', '`', '>', '<', '(', ')', '\n', '\r']) {
            return Err(AppError::new(
                ErrorKind::PermissionDenied,
                "Shell metacharacters are not permitted.",
            ));
        }
    }

    match tokens[1] {
        "install" => {
            let mut args = vec!["install".to_string()];
            for &pkg in &tokens[2..] {
                if !is_valid_npm_pkg(pkg) {
                    return Err(AppError::new(
                        ErrorKind::PermissionDenied,
                        format!("Disallowed npm package argument: '{pkg}'"),
                    ));
                }
                args.push(pkg.to_string());
            }
            Ok(args)
        }
        "run" => {
            if tokens.len() != 3 {
                return Err(AppError::new(
                    ErrorKind::PermissionDenied,
                    "Expected 'npm run <dev|build|start|lint>'.",
                ));
            }
            let script = tokens[2];
            if !matches!(script, "dev" | "build" | "start" | "lint") {
                return Err(AppError::new(
                    ErrorKind::PermissionDenied,
                    format!("Script '{script}' is not in the allow-list (dev, build, start, lint)."),
                ));
            }
            Ok(vec!["run".to_string(), script.to_string()])
        }
        other => Err(AppError::new(
            ErrorKind::PermissionDenied,
            format!("npm subcommand '{other}' is not allow-listed."),
        )),
    }
}

pub fn detect_dev_url(line: &str) -> Option<String> {
    for prefix in ["http://localhost:", "http://127.0.0.1:"] {
        if let Some(idx) = line.find(prefix) {
            let tail = &line[idx + prefix.len()..];
            let digits: String = tail.chars().take_while(|c| c.is_ascii_digit()).collect();
            if !digits.is_empty() {
                return Some(format!("{prefix}{digits}"));
            }
        }
    }
    None
}

#[derive(Default)]
pub struct ProjectProcessManager {
    running: Arc<Mutex<HashMap<String, Child>>>,
}

impl ProjectProcessManager {
    pub fn new() -> Self {
        Self::default()
    }

    pub async fn stop_project(&self, project_id: &str) {
        if let Some(mut child) = self.running.lock().await.remove(project_id) {
            let _ = child.kill().await;
        }
    }

    pub async fn stop_all(&self) {
        let mut map = self.running.lock().await;
        for (_, mut child) in map.drain() {
            let _ = child.kill().await;
        }
    }

    pub async fn run_allowlisted<F>(
        &self,
        project_id: &str,
        project_dir: &Path,
        raw_cmd: &str,
        mut on_event: F,
    ) -> AppResult<Option<i32>>
    where
        F: FnMut(ProjectCommandOutputEvent) + Send + 'static,
    {
        let args = parse_allowed_npm_command(raw_cmd)?;
        let is_daemon = args.first().map(String::as_str) == Some("run")
            && matches!(args.get(1).map(String::as_str), Some("dev" | "start"));

        if is_daemon {
            self.stop_project(project_id).await;
        }

        let npm_bin = if cfg!(windows) { "npm.cmd" } else { "npm" };
        let mut cmd = Command::new(npm_bin);
        cmd.args(&args)
            .current_dir(project_dir)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped());

        #[cfg(windows)]
        {
            cmd.creation_flags(0x08000000);
        }

        let mut child = cmd
            .spawn()
            .map_err(|e| AppError::io(format!("Failed to launch {npm_bin}: {e}")))?;

        let stdout = child.stdout.take();
        let stderr = child.stderr.take();

        if is_daemon {
            self.running
                .lock()
                .await
                .insert(project_id.to_string(), child);

            let pid_str = project_id.to_string();
            let on_ev = Arc::new(Mutex::new(on_event));

            if let Some(out) = stdout {
                let pid_c = pid_str.clone();
                let cb = on_ev.clone();
                tokio::spawn(async move {
                    let mut lines = BufReader::new(out).lines();
                    while let Ok(Some(line)) = lines.next_line().await {
                        let dev_url = detect_dev_url(&line);
                        cb.lock().await(ProjectCommandOutputEvent {
                            project_id: pid_c.clone(),
                            stream: "stdout".into(),
                            line,
                            dev_url,
                            exited: false,
                            exit_code: None,
                        });
                    }
                });
            }
            if let Some(err) = stderr {
                let pid_c = pid_str;
                let cb = on_ev;
                tokio::spawn(async move {
                    let mut lines = BufReader::new(err).lines();
                    while let Ok(Some(line)) = lines.next_line().await {
                        let dev_url = detect_dev_url(&line);
                        cb.lock().await(ProjectCommandOutputEvent {
                            project_id: pid_c.clone(),
                            stream: "stderr".into(),
                            line,
                            dev_url,
                            exited: false,
                            exit_code: None,
                        });
                    }
                });
            }
            return Ok(None);
        }

        // Foreground command (install / build / lint)
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<(String, String)>();
        if let Some(out) = stdout {
            let tx_c = tx.clone();
            tokio::spawn(async move {
                let mut lines = BufReader::new(out).lines();
                while let Ok(Some(line)) = lines.next_line().await {
                    let _ = tx_c.send(("stdout".into(), line));
                }
            });
        }
        if let Some(err) = stderr {
            let tx_c = tx.clone();
            tokio::spawn(async move {
                let mut lines = BufReader::new(err).lines();
                while let Ok(Some(line)) = lines.next_line().await {
                    let _ = tx_c.send(("stderr".into(), line));
                }
            });
        }
        drop(tx);

        while let Some((stream, line)) = rx.recv().await {
            let dev_url = detect_dev_url(&line);
            on_event(ProjectCommandOutputEvent {
                project_id: project_id.to_string(),
                stream,
                line,
                dev_url,
                exited: false,
                exit_code: None,
            });
        }

        let status = child
            .wait()
            .await
            .map_err(|e| AppError::io(format!("Command wait failed: {e}")))?;
        let code = status.code();
        on_event(ProjectCommandOutputEvent {
            project_id: project_id.to_string(),
            stream: "system".into(),
            line: format!("Exited with status {}", code.unwrap_or(-1)),
            dev_url: None,
            exited: true,
            exit_code: code,
        });
        Ok(code)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn allowlisted_npm_parser_accepts_safe_and_blocks_unsafe() {
        assert_eq!(
            parse_allowed_npm_command("npm install").unwrap(),
            vec!["install"]
        );
        assert_eq!(
            parse_allowed_npm_command("npm install lucide-react @tanstack/react-table@1.0.0").unwrap(),
            vec!["install", "lucide-react", "@tanstack/react-table@1.0.0"]
        );
        assert_eq!(
            parse_allowed_npm_command("npm run dev").unwrap(),
            vec!["run", "dev"]
        );
        assert_eq!(
            parse_allowed_npm_command("npm run build").unwrap(),
            vec!["run", "build"]
        );

        for bad in [
            "rm -rf /",
            "npm exec something",
            "npm run eject",
            "npm install lodash && whoami",
            "npm install --ignore-scripts",
        ] {
            let err = parse_allowed_npm_command(bad).unwrap_err();
            assert_eq!(err.kind, ErrorKind::PermissionDenied, "expected block for {bad}");
        }
    }

    #[test]
    fn extracts_dev_server_url() {
        assert_eq!(
            detect_dev_url("  ➜  Local:   http://localhost:5173/ "),
            Some("http://localhost:5173".to_string())
        );
        assert_eq!(
            detect_dev_url("Listening on http://127.0.0.1:3000"),
            Some("http://127.0.0.1:3000".to_string())
        );
    }
}
