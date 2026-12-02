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

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedProjectCommand {
    pub program: String,
    pub args: Vec<String>,
    pub is_daemon: bool,
}

fn contains_shell_metachar(tok: &str) -> bool {
    tok.contains([';', '|', '&', '$', '`', '>', '<', '(', ')', '\n', '\r'])
}

fn is_safe_rel_path_arg(tok: &str) -> bool {
    if tok.is_empty()
        || tok.starts_with('-')
        || tok.starts_with('/')
        || tok.starts_with('\\')
        || tok.contains("..")
        || tok.contains(':')
        || contains_shell_metachar(tok)
    {
        return false;
    }
    true
}

fn is_valid_java_main_class(tok: &str) -> bool {
    !tok.is_empty()
        && tok
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '_' || c == '$')
        && !tok.starts_with('.')
        && !tok.ends_with('.')
}

/// Validates and parses an allow-listed multi-language command without invoking a shell.
pub fn parse_allowed_project_command(raw: &str) -> AppResult<ParsedProjectCommand> {
    let tokens: Vec<&str> = raw.split_whitespace().collect();
    if tokens.is_empty() {
        return Err(AppError::new(
            ErrorKind::PermissionDenied,
            "Command cannot be empty.",
        ));
    }
    for tok in &tokens {
        if contains_shell_metachar(tok) {
            return Err(AppError::new(
                ErrorKind::PermissionDenied,
                "Shell metacharacters are not permitted.",
            ));
        }
    }

    match tokens[0] {
        "npm" => {
            if tokens.len() < 2 {
                return Err(AppError::new(
                    ErrorKind::PermissionDenied,
                    "Expected 'npm install ...' or 'npm run <dev|build|start|lint|test>'.",
                ));
            }
            let args = match tokens[1] {
                "install" => {
                    let mut out = vec!["install".to_string()];
                    for &pkg in &tokens[2..] {
                        if !is_valid_npm_pkg(pkg) {
                            return Err(AppError::new(
                                ErrorKind::PermissionDenied,
                                format!("Disallowed npm package argument: '{pkg}'"),
                            ));
                        }
                        out.push(pkg.to_string());
                    }
                    out
                }
                "run" => {
                    if tokens.len() != 3 {
                        return Err(AppError::new(
                            ErrorKind::PermissionDenied,
                            "Expected 'npm run <dev|build|start|lint|test>'.",
                        ));
                    }
                    let script = tokens[2];
                    if !matches!(script, "dev" | "build" | "start" | "lint" | "test") {
                        return Err(AppError::new(
                            ErrorKind::PermissionDenied,
                            format!("Script '{script}' is not in the allow-list (dev, build, start, lint, test)."),
                        ));
                    }
                    vec!["run".to_string(), script.to_string()]
                }
                other => {
                    return Err(AppError::new(
                        ErrorKind::PermissionDenied,
                        format!("npm subcommand '{other}' is not allow-listed."),
                    ));
                }
            };
            let is_daemon = args.first().map(String::as_str) == Some("run")
                && matches!(args.get(1).map(String::as_str), Some("dev" | "start"));
            Ok(ParsedProjectCommand {
                program: if cfg!(windows) { "npm.cmd" } else { "npm" }.to_string(),
                args,
                is_daemon,
            })
        }
        "node" => {
            if tokens.len() != 2 || !is_safe_rel_path_arg(tokens[1]) {
                return Err(AppError::new(
                    ErrorKind::PermissionDenied,
                    "Expected 'node <safe-relative-file>'.",
                ));
            }
            Ok(ParsedProjectCommand {
                program: "node".to_string(),
                args: vec![tokens[1].to_string()],
                is_daemon: false,
            })
        }
        "python" | "python3" => {
            if tokens.len() != 2 || !is_safe_rel_path_arg(tokens[1]) {
                return Err(AppError::new(
                    ErrorKind::PermissionDenied,
                    "Expected 'python3 <safe-relative-file.py>'.",
                ));
            }
            Ok(ParsedProjectCommand {
                program: if cfg!(windows) { "python" } else { tokens[0] }.to_string(),
                args: vec![tokens[1].to_string()],
                is_daemon: false,
            })
        }
        "pip" | "pip3" => {
            if tokens.len() < 3 || tokens[1] != "install" {
                return Err(AppError::new(
                    ErrorKind::PermissionDenied,
                    "Expected 'pip install -r requirements.txt' or 'pip install <pkg...>'.",
                ));
            }
            let args = if tokens.len() == 4 && tokens[2] == "-r" {
                if !is_safe_rel_path_arg(tokens[3]) {
                    return Err(AppError::new(
                        ErrorKind::PermissionDenied,
                        "Unsafe requirements path.",
                    ));
                }
                vec!["install".into(), "-r".into(), tokens[3].to_string()]
            } else {
                let mut out = vec!["install".to_string()];
                for &pkg in &tokens[2..] {
                    if !is_valid_npm_pkg(pkg) {
                        return Err(AppError::new(
                            ErrorKind::PermissionDenied,
                            format!("Disallowed pip package argument: '{pkg}'"),
                        ));
                    }
                    out.push(pkg.to_string());
                }
                out
            };
            Ok(ParsedProjectCommand {
                program: if cfg!(windows) { "pip" } else { tokens[0] }.to_string(),
                args,
                is_daemon: false,
            })
        }
        "pytest" => {
            if tokens.len() > 2
                || (tokens.len() == 2 && !matches!(tokens[1], "-q" | "-v"))
            {
                return Err(AppError::new(
                    ErrorKind::PermissionDenied,
                    "Expected 'pytest' or 'pytest -q|-v'.",
                ));
            }
            Ok(ParsedProjectCommand {
                program: "pytest".to_string(),
                args: tokens[1..].iter().map(|s| (*s).to_string()).collect(),
                is_daemon: false,
            })
        }
        "uvicorn" => {
            if tokens.len() < 2 {
                return Err(AppError::new(
                    ErrorKind::PermissionDenied,
                    "Expected 'uvicorn <module:app> [--reload] [--port <port>]'.",
                ));
            }
            let target = tokens[1];
            let valid_target = target.contains(':')
                && target
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | ':'));
            if !valid_target {
                return Err(AppError::new(
                    ErrorKind::PermissionDenied,
                    "Invalid uvicorn app target.",
                ));
            }
            let mut args = vec![target.to_string()];
            let mut idx = 2;
            while idx < tokens.len() {
                match tokens[idx] {
                    "--reload" => {
                        args.push("--reload".into());
                        idx += 1;
                    }
                    "--port" => {
                        let Some(&port_s) = tokens.get(idx + 1) else {
                            return Err(AppError::new(
                                ErrorKind::PermissionDenied,
                                "Missing port after --port.",
                            ));
                        };
                        let port: u16 = port_s.parse().map_err(|_| {
                            AppError::new(ErrorKind::PermissionDenied, "Invalid uvicorn port.")
                        })?;
                        if port < 1024 {
                            return Err(AppError::new(
                                ErrorKind::PermissionDenied,
                                "Port must be >= 1024.",
                            ));
                        }
                        args.push("--port".into());
                        args.push(port_s.to_string());
                        idx += 2;
                    }
                    other => {
                        return Err(AppError::new(
                            ErrorKind::PermissionDenied,
                            format!("Disallowed uvicorn flag '{other}'."),
                        ));
                    }
                }
            }
            Ok(ParsedProjectCommand {
                program: "uvicorn".to_string(),
                args,
                is_daemon: true,
            })
        }
        "cargo" => {
            if tokens.len() < 2
                || tokens.len() > 3
                || !matches!(tokens[1], "run" | "build" | "check" | "test")
                || (tokens.len() == 3 && tokens[2] != "--release")
            {
                return Err(AppError::new(
                    ErrorKind::PermissionDenied,
                    "Expected 'cargo <run|build|check|test> [--release]'.",
                ));
            }
            Ok(ParsedProjectCommand {
                program: "cargo".to_string(),
                args: tokens[1..].iter().map(|s| (*s).to_string()).collect(),
                is_daemon: false,
            })
        }
        "go" => {
            if tokens.len() < 2 || tokens.len() > 3 || !matches!(tokens[1], "run" | "build" | "test" | "mod") {
                return Err(AppError::new(
                    ErrorKind::PermissionDenied,
                    "Expected 'go <run|build|test|mod> [target]'.",
                ));
            }
            if tokens[1] == "mod" {
                if tokens.get(2).copied() != Some("tidy") {
                    return Err(AppError::new(
                        ErrorKind::PermissionDenied,
                        "Only 'go mod tidy' is allow-listed.",
                    ));
                }
            } else if let Some(&arg) = tokens.get(2) {
                if arg != "." && arg != "./..." && !is_safe_rel_path_arg(arg) {
                    return Err(AppError::new(
                        ErrorKind::PermissionDenied,
                        format!("Disallowed go target '{arg}'."),
                    ));
                }
            }
            Ok(ParsedProjectCommand {
                program: "go".to_string(),
                args: tokens[1..].iter().map(|s| (*s).to_string()).collect(),
                is_daemon: false,
            })
        }
        "javac" => {
            let mut idx = 1;
            let mut args = Vec::new();
            if tokens.get(idx).copied() == Some("-cp") {
                let Some(&cp_dir) = tokens.get(idx + 1) else {
                    return Err(AppError::new(
                        ErrorKind::PermissionDenied,
                        "Expected classpath directory after '-cp'.",
                    ));
                };
                if !is_safe_rel_path_arg(cp_dir) {
                    return Err(AppError::new(
                        ErrorKind::PermissionDenied,
                        "Unsafe classpath directory for 'javac -cp'.",
                    ));
                }
                args.push("-cp".to_string());
                args.push(cp_dir.to_string());
                idx += 2;
            }
            let file_args = &tokens[idx..];
            if file_args.is_empty()
                || file_args.len() > 16
                || !file_args
                    .iter()
                    .all(|tok| is_safe_rel_path_arg(tok) && tok.ends_with(".java"))
            {
                return Err(AppError::new(
                    ErrorKind::PermissionDenied,
                    "Expected 'javac [-cp <safe-dir>] <safe-relative-file.java...>'.",
                ));
            }
            for &f in file_args {
                args.push(f.to_string());
            }
            Ok(ParsedProjectCommand {
                program: "javac".to_string(),
                args,
                is_daemon: false,
            })
        }
        "java" => {
            if tokens.len() == 4
                && tokens[1] == "-cp"
                && is_safe_rel_path_arg(tokens[2])
                && is_valid_java_main_class(tokens[3])
            {
                Ok(ParsedProjectCommand {
                    program: "java".to_string(),
                    args: vec!["-cp".into(), tokens[2].to_string(), tokens[3].to_string()],
                    is_daemon: false,
                })
            } else if tokens.len() == 2 && is_valid_java_main_class(tokens[1]) {
                Ok(ParsedProjectCommand {
                    program: "java".to_string(),
                    args: vec![tokens[1].to_string()],
                    is_daemon: false,
                })
            } else {
                Err(AppError::new(
                    ErrorKind::PermissionDenied,
                    "Expected 'java -cp <dir> <MainClass>' or 'java <MainClass>'.",
                ))
            }
        }
        "g++" | "clang++" => {
            // Supports `g++ [-std=c++17|-std=c++20] <src> -o <out>`
            let mut idx = 1;
            let mut args = Vec::new();
            if tokens.get(idx).is_some_and(|t| matches!(*t, "-std=c++17" | "-std=c++20")) {
                args.push(tokens[idx].to_string());
                idx += 1;
            }
            if tokens.len() == idx + 3
                && is_safe_rel_path_arg(tokens[idx])
                && tokens[idx + 1] == "-o"
                && is_safe_rel_path_arg(tokens[idx + 2])
            {
                args.push(tokens[idx].to_string());
                args.push("-o".into());
                args.push(tokens[idx + 2].to_string());
                Ok(ParsedProjectCommand {
                    program: tokens[0].to_string(),
                    args,
                    is_daemon: false,
                })
            } else {
                Err(AppError::new(
                    ErrorKind::PermissionDenied,
                    "Expected 'g++ [-std=c++17|-std=c++20] <src.cpp> -o <bin>'.",
                ))
            }
        }
        bin if tokens.len() == 1 && bin.starts_with("./") => {
            let rel = &bin[2..];
            if !is_safe_rel_path_arg(rel) {
                return Err(AppError::new(
                    ErrorKind::PermissionDenied,
                    "Invalid local executable path.",
                ));
            }
            Ok(ParsedProjectCommand {
                program: format!("./{rel}"),
                args: Vec::new(),
                is_daemon: false,
            })
        }
        other => Err(AppError::new(
            ErrorKind::PermissionDenied,
            format!("Command '{other}' is not allow-listed."),
        )),
    }
}

pub fn detect_dev_url(line: &str) -> Option<String> {
    for prefix in ["http://localhost:", "http://127.0.0.1:", "http://0.0.0.0:"] {
        if let Some(idx) = line.find(prefix) {
            let tail = &line[idx + prefix.len()..];
            let digits: String = tail.chars().take_while(|c| c.is_ascii_digit()).collect();
            if !digits.is_empty() {
                let norm_prefix = if prefix == "http://0.0.0.0:" {
                    "http://127.0.0.1:"
                } else {
                    prefix
                };
                return Some(format!("{norm_prefix}{digits}"));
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
        let child_opt = self.running.lock().await.remove(project_id);
        if let Some(mut child) = child_opt {
            let _ = child.kill().await;
            let _ = child.wait().await;
        }
    }

    pub async fn stop_all(&self) {
        let drained: Vec<Child> = self.running.lock().await.drain().map(|(_, c)| c).collect();
        for mut child in drained {
            let _ = child.kill().await;
            let _ = child.wait().await;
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
        let parsed = parse_allowed_project_command(raw_cmd)?;
        let is_daemon = parsed.is_daemon;

        if is_daemon {
            self.stop_project(project_id).await;
        }

        let program_path: std::path::PathBuf = if let Some(rel) = parsed.program.strip_prefix("./") {
            let candidate = project_dir.join(rel);
            #[cfg(windows)]
            {
                let exe_candidate = project_dir.join(format!("{rel}.exe"));
                if exe_candidate.is_file() {
                    exe_candidate
                } else {
                    candidate
                }
            }
            #[cfg(not(windows))]
            {
                candidate
            }
        } else {
            std::path::PathBuf::from(&parsed.program)
        };

        let mut cmd = Command::new(&program_path);
        cmd.args(&parsed.args)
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
            .map_err(|e| AppError::io(format!("Failed to launch {}: {e}", parsed.program)))?;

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
        assert_eq!(
            detect_dev_url("INFO: Uvicorn running on http://0.0.0.0:8000"),
            Some("http://127.0.0.1:8000".to_string())
        );
    }

    #[test]
    fn allowlisted_multi_language_parser_accepts_safe_and_blocks_unsafe() {
        let py = parse_allowed_project_command("python3 main.py").unwrap();
        assert_eq!(py.args, vec!["main.py"]);
        assert!(!py.is_daemon);

        let uv = parse_allowed_project_command("uvicorn main:app --reload --port 8000").unwrap();
        assert_eq!(uv.program, "uvicorn");
        assert!(uv.is_daemon);

        let cargo_cmd = parse_allowed_project_command("cargo test").unwrap();
        assert_eq!(cargo_cmd.program, "cargo");
        assert_eq!(cargo_cmd.args, vec!["test"]);

        let go_cmd = parse_allowed_project_command("go run .").unwrap();
        assert_eq!(go_cmd.program, "go");
        assert_eq!(go_cmd.args, vec!["run", "."]);

        let cpp = parse_allowed_project_command("g++ -std=c++17 src/main.cpp -o app").unwrap();
        assert_eq!(cpp.program, "g++");
        assert_eq!(cpp.args, vec!["-std=c++17", "src/main.cpp", "-o", "app"]);

        let javac_multi = parse_allowed_project_command("javac -cp src src/Main.java").unwrap();
        assert_eq!(javac_multi.program, "javac");
        assert_eq!(javac_multi.args, vec!["-cp", "src", "src/Main.java"]);

        let bin = parse_allowed_project_command("./app").unwrap();
        assert_eq!(bin.program, "./app");

        for bad in [
            "python3 /etc/passwd",
            "python3 ../evil.py",
            "cargo run; rm -rf /",
            "uvicorn main:app --port 80",
            "./../evil",
            "bash -c whoami",
            "javac -cp /etc src/Main.java",
            "javac src/Main.java; rm -rf",
        ] {
            let err = parse_allowed_project_command(bad).unwrap_err();
            assert_eq!(err.kind, ErrorKind::PermissionDenied, "expected block for {bad}");
        }
    }
}
