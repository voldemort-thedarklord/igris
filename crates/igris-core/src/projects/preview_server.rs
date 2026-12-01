use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc, Mutex,
};

use tiny_http::{Header, Response, Server};

use crate::error::{AppError, AppResult};
use crate::projects::sandbox::resolve_sandboxed;

struct RunningStaticServer {
    url: String,
    stop: Arc<AtomicBool>,
}

/// Manages lightweight localhost `tiny_http` static preview servers for HTML projects.
#[derive(Default)]
pub struct StaticPreviewManager {
    servers: Mutex<HashMap<String, RunningStaticServer>>,
}

fn content_type_for(path: &str) -> &'static str {
    if path.ends_with(".html") || path.ends_with(".htm") {
        "text/html; charset=utf-8"
    } else if path.ends_with(".css") {
        "text/css; charset=utf-8"
    } else if path.ends_with(".js") || path.ends_with(".mjs") {
        "application/javascript; charset=utf-8"
    } else if path.ends_with(".json") {
        "application/json; charset=utf-8"
    } else if path.ends_with(".svg") {
        "image/svg+xml"
    } else if path.ends_with(".png") {
        "image/png"
    } else {
        "application/octet-stream"
    }
}

fn percent_decode_url_path(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            let h1 = bytes[i + 1];
            let h2 = bytes[i + 2];
            if let (Some(d1), Some(d2)) = (hex_val(h1), hex_val(h2)) {
                out.push((d1 << 4) | d2);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

impl StaticPreviewManager {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn stop_project(&self, project_id: &str) {
        if let Ok(mut guard) = self.servers.lock() {
            if let Some(srv) = guard.remove(project_id) {
                srv.stop.store(true, Ordering::Relaxed);
            }
        }
    }

    pub fn start_or_get(&self, project_id: &str, project_root: PathBuf) -> AppResult<String> {
        let mut guard = self
            .servers
            .lock()
            .map_err(|_| AppError::internal("preview server lock poisoned"))?;
        if let Some(existing) = guard.get(project_id) {
            return Ok(existing.url.clone());
        }

        let server = Server::http("127.0.0.1:0")
            .map_err(|e| AppError::io(format!("Failed to bind preview server: {e}")))?;
        let port = server
            .server_addr()
            .to_ip()
            .map(|a| a.port())
            .ok_or_else(|| AppError::io("Failed to determine preview port"))?;
        let url = format!("http://127.0.0.1:{port}");
        let stop = Arc::new(AtomicBool::new(false));
        let stop_clone = stop.clone();

        std::thread::spawn(move || {
            while !stop_clone.load(Ordering::Relaxed) {
                let Ok(Some(req)) = server.recv_timeout(std::time::Duration::from_millis(250)) else {
                    continue;
                };
                let raw_path = req.url().split('?').next().unwrap_or("/");
                let decoded = percent_decode_url_path(raw_path);
                let trimmed = decoded.trim_start_matches('/');
                let rel = if trimmed.is_empty() { "index.html" } else { trimmed };

                match resolve_sandboxed(&project_root, rel) {
                    Ok(file_path) if file_path.is_file() => match std::fs::read(&file_path) {
                        Ok(bytes) => {
                            let ctype = content_type_for(rel);
                            let mut resp = Response::from_data(bytes);
                            if let Ok(hdr) = Header::from_bytes("Content-Type", ctype) {
                                resp.add_header(hdr);
                            }
                            if let Ok(hdr) = Header::from_bytes("X-Content-Type-Options", "nosniff") {
                                resp.add_header(hdr);
                            }
                            if let Ok(hdr) = Header::from_bytes("Cache-Control", "no-store") {
                                resp.add_header(hdr);
                            }
                            let _ = req.respond(resp);
                        }
                        Err(_) => {
                            let _ = req.respond(Response::from_string("Read error").with_status_code(500));
                        }
                    },
                    _ => {
                        let _ = req.respond(Response::from_string("Not found").with_status_code(404));
                    }
                }
            }
        });

        guard.insert(
            project_id.to_string(),
            RunningStaticServer {
                url: url.clone(),
                stop,
            },
        );
        Ok(url)
    }

    pub fn stop_all(&self) {
        if let Ok(mut guard) = self.servers.lock() {
            for (_, srv) in guard.drain() {
                srv.stop.store(true, Ordering::Relaxed);
            }
        }
    }
}
