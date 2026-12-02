use std::collections::HashMap;
use std::io::{Read, Write};
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use portable_pty::{native_pty_system, Child, CommandBuilder, MasterPty, PtySize};
use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::error::{AppError, AppResult};
use crate::projects::commands::detect_dev_url;

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ProjectTerminalOutputEvent {
    pub project_id: String,
    pub data: String,
    pub dev_url: Option<String>,
    pub exited: bool,
}

struct TerminalSession {
    session_id: u64,
    master: Box<dyn MasterPty + Send>,
    writer: Box<dyn Write + Send>,
    child: Box<dyn Child + Send + Sync>,
}

/// Manages one persistent interactive PTY shell per project directory.
pub struct ProjectTerminalManager {
    sessions: Arc<Mutex<HashMap<String, TerminalSession>>>,
    next_session_id: AtomicU64,
}

impl Default for ProjectTerminalManager {
    fn default() -> Self {
        Self::new()
    }
}

impl ProjectTerminalManager {
    pub fn new() -> Self {
        Self {
            sessions: Arc::new(Mutex::new(HashMap::new())),
            next_session_id: AtomicU64::new(1),
        }
    }

    /// Attaches to an existing live PTY for `project_id` or spawns a real interactive shell in `project_dir`.
    /// Returns `Ok(true)` if a new shell session was spawned, `Ok(false)` if an existing live shell was reused.
    pub fn start_or_attach<F>(
        &self,
        project_id: &str,
        project_dir: &Path,
        cols: u16,
        rows: u16,
        on_output: F,
    ) -> AppResult<bool>
    where
        F: Fn(ProjectTerminalOutputEvent) + Send + Sync + 'static,
    {
        if !project_dir.is_dir() {
            return Err(AppError::not_found(format!(
                "Project directory does not exist: {}",
                project_dir.display()
            )));
        }

        let size = PtySize {
            rows: rows.clamp(4, 120),
            cols: cols.clamp(10, 400),
            pixel_width: 0,
            pixel_height: 0,
        };

        {
            let mut map = self
                .sessions
                .lock()
                .map_err(|_| AppError::internal("Terminal session mutex poisoned"))?;
            if let Some(session) = map.get_mut(project_id) {
                match session.child.try_wait() {
                    Ok(None) => {
                        let _ = session.master.resize(size);
                        return Ok(false);
                    }
                    _ => {
                        map.remove(project_id);
                    }
                }
            }
        }

        let pty_system = native_pty_system();
        let pair = pty_system
            .openpty(size)
            .map_err(|e| AppError::io(format!("Failed to open PTY: {e}")))?;

        let mut cmd = build_interactive_shell_command(project_dir);
        cmd.cwd(project_dir);
        cmd.env("TERM", "xterm-256color");
        cmd.env("COLORTERM", "truecolor");

        let child = pair
            .slave
            .spawn_command(cmd)
            .map_err(|e| AppError::io(format!("Failed to start shell in PTY: {e}")))?;
        drop(pair.slave);

        let writer = pair
            .master
            .take_writer()
            .map_err(|e| AppError::io(format!("Failed to acquire PTY writer: {e}")))?;
        let mut reader = pair
            .master
            .try_clone_reader()
            .map_err(|e| AppError::io(format!("Failed to acquire PTY reader: {e}")))?;

        let session_id = self.next_session_id.fetch_add(1, Ordering::Relaxed);
        let sessions_ref = self.sessions.clone();
        let pid_reader = project_id.to_string();

        std::thread::Builder::new()
            .name(format!("igris-pty-{}", &project_id.chars().take(8).collect::<String>()))
            .spawn(move || {
                let mut buf = [0u8; 4096];
                let mut pending: Vec<u8> = Vec::new();

                loop {
                    match reader.read(&mut buf) {
                        Ok(0) | Err(_) => {
                            if !pending.is_empty() {
                                let tail = String::from_utf8_lossy(&pending).to_string();
                                let dev_url = detect_dev_url(&tail);
                                on_output(ProjectTerminalOutputEvent {
                                    project_id: pid_reader.clone(),
                                    data: tail,
                                    dev_url,
                                    exited: false,
                                });
                            }
                            break;
                        }
                        Ok(n) => {
                            pending.extend_from_slice(&buf[..n]);
                            if let Some(text) = drain_utf8_chunk(&mut pending) {
                                let dev_url = detect_dev_url(&text);
                                on_output(ProjectTerminalOutputEvent {
                                    project_id: pid_reader.clone(),
                                    data: text,
                                    dev_url,
                                    exited: false,
                                });
                            }
                        }
                    }
                }

                if let Ok(mut map) = sessions_ref.lock() {
                    if map
                        .get(&pid_reader)
                        .is_some_and(|s| s.session_id == session_id)
                    {
                        map.remove(&pid_reader);
                    }
                }

                on_output(ProjectTerminalOutputEvent {
                    project_id: pid_reader,
                    data: String::new(),
                    dev_url: None,
                    exited: true,
                });
            })
            .map_err(|e| AppError::io(format!("Failed to spawn PTY reader thread: {e}")))?;

        let mut map = self
            .sessions
            .lock()
            .map_err(|_| AppError::internal("Terminal session mutex poisoned"))?;
        if let Some(mut old) = map.insert(
            project_id.to_string(),
            TerminalSession {
                session_id,
                master: pair.master,
                writer,
                child,
            },
        ) {
            let _ = old.child.kill();
            let _ = old.child.try_wait();
        }

        Ok(true)
    }

    pub fn write_input(&self, project_id: &str, data: &str) -> AppResult<()> {
        let mut map = self
            .sessions
            .lock()
            .map_err(|_| AppError::internal("Terminal session mutex poisoned"))?;
        let session = map.get_mut(project_id).ok_or_else(|| {
            AppError::not_found("Project terminal session is not running.")
        })?;
        session
            .writer
            .write_all(data.as_bytes())
            .and_then(|()| session.writer.flush())
            .map_err(|e| AppError::io(format!("Failed to write to terminal: {e}")))
    }

    pub fn resize(&self, project_id: &str, cols: u16, rows: u16) -> AppResult<()> {
        let map = self
            .sessions
            .lock()
            .map_err(|_| AppError::internal("Terminal session mutex poisoned"))?;
        if let Some(session) = map.get(project_id) {
            let size = PtySize {
                rows: rows.clamp(4, 120),
                cols: cols.clamp(10, 400),
                pixel_width: 0,
                pixel_height: 0,
            };
            session
                .master
                .resize(size)
                .map_err(|e| AppError::io(format!("Failed to resize terminal: {e}")))?;
        }
        Ok(())
    }

    pub fn close_session(&self, project_id: &str) {
        if let Ok(mut map) = self.sessions.lock() {
            if let Some(mut session) = map.remove(project_id) {
                let _ = session.child.kill();
                let _ = session.child.try_wait();
            }
        }
    }

    pub fn close_all(&self) {
        if let Ok(mut map) = self.sessions.lock() {
            for (_, mut session) in map.drain() {
                let _ = session.child.kill();
                let _ = session.child.try_wait();
            }
        }
    }
}

fn build_interactive_shell_command(_project_dir: &Path) -> CommandBuilder {
    #[cfg(unix)]
    {
        let shell = std::env::var("SHELL")
            .ok()
            .filter(|s| !s.trim().is_empty() && Path::new(s).exists())
            .unwrap_or_else(|| {
                if Path::new("/bin/bash").exists() {
                    "/bin/bash".to_string()
                } else {
                    "/bin/sh".to_string()
                }
            });
        let mut cmd = CommandBuilder::new(shell);
        cmd.arg("-i");
        cmd
    }

    #[cfg(windows)]
    {
        let mut cmd = CommandBuilder::new("powershell.exe");
        cmd.arg("-NoLogo");
        cmd
    }
}

fn drain_utf8_chunk(pending: &mut Vec<u8>) -> Option<String> {
    if pending.is_empty() {
        return None;
    }
    match std::str::from_utf8(pending) {
        Ok(s) => {
            let out = s.to_string();
            pending.clear();
            Some(out)
        }
        Err(err) => {
            let valid_up_to = err.valid_up_to();
            if err.error_len().is_none() {
                if valid_up_to == 0 {
                    return None;
                }
                let valid = String::from_utf8_lossy(&pending[..valid_up_to]).to_string();
                pending.drain(..valid_up_to);
                Some(valid)
            } else {
                let out = String::from_utf8_lossy(pending).to_string();
                pending.clear();
                Some(out)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    #[cfg(unix)]
    #[test]
    fn pty_executes_commands_in_project_directory_and_streams_output() {
        let dir = std::env::temp_dir().join(format!("igris_pty_test_{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let canonical = dir.canonicalize().unwrap_or_else(|_| dir.clone());

        let mgr = ProjectTerminalManager::new();
        let captured = Arc::new(Mutex::new(String::new()));
        let captured_c = captured.clone();

        let spawned = mgr
            .start_or_attach("proj-pty-1", &dir, 100, 28, move |ev| {
                if !ev.data.is_empty() {
                    captured_c.lock().unwrap().push_str(&ev.data);
                }
            })
            .expect("spawn PTY");
        assert!(spawned);

        // Attaching again while alive reuses the same PTY session
        let spawned_again = mgr
            .start_or_attach("proj-pty-1", &dir, 110, 30, |_| {})
            .expect("reattach PTY");
        assert!(!spawned_again);

        mgr.write_input("proj-pty-1", "pwd && echo IGRIS_PTY_OK\n")
            .expect("write command to PTY");

        let deadline = Instant::now() + Duration::from_secs(4);
        let mut saw_ok = false;
        while Instant::now() < deadline {
            let snapshot = captured.lock().unwrap().clone();
            if snapshot.contains("IGRIS_PTY_OK")
                && snapshot.contains(&canonical.to_string_lossy().to_string())
            {
                saw_ok = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(50));
        }

        mgr.close_session("proj-pty-1");
        let _ = std::fs::remove_dir_all(&dir);
        assert!(
            saw_ok,
            "expected PTY output to contain dir {} and IGRIS_PTY_OK; got: {:?}",
            canonical.display(),
            captured.lock().unwrap()
        );
    }
}
