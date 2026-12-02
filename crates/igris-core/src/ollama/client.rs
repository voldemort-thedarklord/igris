use futures_util::StreamExt;
use reqwest::Client;
use serde::Deserialize;
use tokio::sync::watch;

use crate::error::{AppError, AppResult, ErrorKind};
use crate::ollama::types::{
    InstalledModel, OllamaChatRequest, OllamaStatus, OllamaToolCall, PullProgressEvent,
};

pub const DEFAULT_OLLAMA_URL: &str = "http://127.0.0.1:11434";

async fn wait_for_cancel(cancel: &mut Option<watch::Receiver<bool>>) {
    let Some(rx) = cancel.as_mut() else {
        std::future::pending::<()>().await;
        unreachable!()
    };
    loop {
        if *rx.borrow() {
            return;
        }
        if rx.changed().await.is_err() {
            std::future::pending::<()>().await;
        }
    }
}

#[derive(Clone)]
pub struct OllamaClient {
    http: Client,
    base_url: String,
}

#[derive(Debug, Deserialize)]
struct VersionResp {
    version: String,
}

#[derive(Debug, Deserialize)]
struct TagsResp {
    #[serde(default)]
    models: Vec<TagModelEntry>,
}

#[derive(Debug, Deserialize)]
struct TagModelEntry {
    name: String,
    #[serde(default)]
    size: u64,
    #[serde(default)]
    modified_at: String,
    details: Option<TagModelDetails>,
}

#[derive(Debug, Deserialize)]
struct TagModelDetails {
    parameter_size: Option<String>,
    quantization_level: Option<String>,
}

#[derive(Debug, Deserialize)]
struct PullChunk {
    #[serde(default)]
    status: String,
    completed: Option<u64>,
    total: Option<u64>,
    error: Option<String>,
}

#[derive(Debug, Deserialize)]
struct ChatChunk {
    message: Option<ChatChunkMessage>,
    #[serde(default)]
    done: bool,
    error: Option<String>,
}

#[derive(Debug, Deserialize)]
struct ChatChunkMessage {
    #[serde(default)]
    content: String,
    #[serde(default)]
    tool_calls: Vec<OllamaToolCall>,
}

#[derive(Debug, Clone)]
pub struct AssistantTurn {
    pub content: String,
    pub tool_calls: Vec<OllamaToolCall>,
}

impl OllamaClient {
    pub fn new(base_url: Option<String>) -> Self {
        let candidate = base_url
            .unwrap_or_else(|| DEFAULT_OLLAMA_URL.to_string())
            .trim()
            .trim_end_matches('/')
            .to_string();
        let base = match url::Url::parse(&candidate) {
            Ok(parsed)
                if matches!(parsed.scheme(), "http" | "https") && parsed.host_str().is_some() =>
            {
                candidate
            }
            _ => DEFAULT_OLLAMA_URL.to_string(),
        };
        let http = Client::builder()
            .connect_timeout(std::time::Duration::from_secs(5))
            .build()
            .unwrap_or_else(|_| Client::new());
        Self {
            http,
            base_url: base,
        }
    }

    pub fn base_url(&self) -> &str {
        &self.base_url
    }

    pub async fn version(&self) -> AppResult<String> {
        let url = format!("{}/api/version", self.base_url);
        let resp = self
            .http
            .get(&url)
            .timeout(std::time::Duration::from_secs(3))
            .send()
            .await
            .map_err(|e| AppError::new(ErrorKind::OllamaUnavailable, e.to_string()))?;
        if !resp.status().is_success() {
            return Err(AppError::new(
                ErrorKind::OllamaUnavailable,
                format!("Ollama returned HTTP {}", resp.status()),
            ));
        }
        let body: VersionResp = resp
            .json()
            .await
            .map_err(|e| AppError::network(format!("Invalid /api/version response: {e}")))?;
        Ok(body.version)
    }

    pub async fn is_running(&self) -> bool {
        self.version().await.is_ok()
    }

    pub async fn list_models(&self) -> AppResult<Vec<InstalledModel>> {
        let url = format!("{}/api/tags", self.base_url);
        let resp = self
            .http
            .get(&url)
            .timeout(std::time::Duration::from_secs(5))
            .send()
            .await
            .map_err(|e| AppError::new(ErrorKind::OllamaUnavailable, e.to_string()))?;
        if !resp.status().is_success() {
            return Err(AppError::network(format!(
                "Ollama /api/tags failed with HTTP {}",
                resp.status()
            )));
        }
        let body: TagsResp = resp
            .json()
            .await
            .map_err(|e| AppError::network(format!("Invalid /api/tags payload: {e}")))?;
        Ok(body
            .models
            .into_iter()
            .map(|m| InstalledModel {
                name: m.name,
                size: m.size,
                modified_at: m.modified_at,
                parameter_size: m.details.as_ref().and_then(|d| d.parameter_size.clone()),
                quantization_level: m.details.and_then(|d| d.quantization_level),
            })
            .collect())
    }

    pub async fn pull_model<F>(
        &self,
        model: &str,
        mut on_progress: F,
        cancel: watch::Receiver<bool>,
    ) -> AppResult<()>
    where
        F: FnMut(PullProgressEvent) + Send,
    {
        let mut cancel = Some(cancel);
        if cancel.as_ref().is_some_and(|c| *c.borrow()) {
            return Err(AppError::new(ErrorKind::Cancelled, "Model download cancelled."));
        }
        let url = format!("{}/api/pull", self.base_url);
        let resp = tokio::select! {
            biased;
            _ = wait_for_cancel(&mut cancel) => {
                return Err(AppError::new(ErrorKind::Cancelled, "Model download cancelled."));
            }
            res = self
                .http
                .post(&url)
                .json(&serde_json::json!({ "name": model, "stream": true }))
                .send() => res,
        }
        .map_err(|e| AppError::new(ErrorKind::OllamaUnavailable, e.to_string()))?;

        if !resp.status().is_success() {
            let status = resp.status();
            let text = resp.text().await.unwrap_or_default();
            return Err(AppError::network(format!(
                "Failed to pull {model}: HTTP {status} {text}"
            )));
        }

        let mut stream = resp.bytes_stream();
        let mut buf = String::new();
        loop {
            let chunk = tokio::select! {
                biased;
                _ = wait_for_cancel(&mut cancel) => {
                    return Err(AppError::new(ErrorKind::Cancelled, "Model download cancelled."));
                }
                next = stream.next() => match next {
                    Some(c) => c,
                    None => break,
                }
            };
            let bytes = chunk.map_err(|e| AppError::network(e.to_string()))?;
            buf.push_str(&String::from_utf8_lossy(&bytes));
            while let Some(pos) = buf.find('\n') {
                let line = buf[..pos].trim().to_string();
                buf.drain(..=pos);
                if line.is_empty() {
                    continue;
                }
                if let Ok(parsed) = serde_json::from_str::<PullChunk>(&line) {
                    if let Some(err) = parsed.error {
                        return Err(AppError::network(err));
                    }
                    on_progress(PullProgressEvent {
                        model: model.to_string(),
                        status: parsed.status,
                        completed: parsed.completed,
                        total: parsed.total,
                    });
                }
            }
        }
        Ok(())
    }

    pub async fn delete_model(&self, model: &str) -> AppResult<()> {
        let url = format!("{}/api/delete", self.base_url);
        let resp = self
            .http
            .delete(&url)
            .json(&serde_json::json!({ "name": model }))
            .send()
            .await
            .map_err(|e| AppError::new(ErrorKind::OllamaUnavailable, e.to_string()))?;
        if !resp.status().is_success() {
            let status = resp.status();
            let text = resp.text().await.unwrap_or_default();
            return Err(AppError::network(format!(
                "Failed to delete {model}: HTTP {status} {text}"
            )));
        }
        Ok(())
    }

    pub async fn chat_stream<F>(
        &self,
        request: &OllamaChatRequest,
        mut on_token: F,
        mut cancel: Option<watch::Receiver<bool>>,
    ) -> AppResult<AssistantTurn>
    where
        F: FnMut(&str) + Send,
    {
        if cancel.as_ref().is_some_and(|c| *c.borrow()) {
            return Err(AppError::new(ErrorKind::Cancelled, "Generation cancelled."));
        }
        let url = format!("{}/api/chat", self.base_url);
        let resp = tokio::select! {
            biased;
            _ = wait_for_cancel(&mut cancel) => {
                return Err(AppError::new(ErrorKind::Cancelled, "Generation cancelled."));
            }
            res = self.http.post(&url).json(request).send() => res,
        }
        .map_err(|e| AppError::new(ErrorKind::OllamaUnavailable, e.to_string()))?;
        if !resp.status().is_success() {
            let status = resp.status();
            let text = resp.text().await.unwrap_or_default();
            return Err(AppError::network(format!(
                "Ollama chat error: HTTP {status} {text}"
            )));
        }

        let mut stream = resp.bytes_stream();
        let mut buf = String::new();
        let mut full_content = String::new();
        let mut tool_calls = Vec::new();

        loop {
            let chunk = tokio::select! {
                biased;
                _ = wait_for_cancel(&mut cancel) => {
                    return Err(AppError::new(ErrorKind::Cancelled, "Generation cancelled."));
                }
                next = stream.next() => match next {
                    Some(c) => c,
                    None => break,
                }
            };
            let bytes = chunk.map_err(|e| AppError::network(e.to_string()))?;
            buf.push_str(&String::from_utf8_lossy(&bytes));
            while let Some(pos) = buf.find('\n') {
                let line = buf[..pos].trim().to_string();
                buf.drain(..=pos);
                if line.is_empty() {
                    continue;
                }
                let parsed: ChatChunk = serde_json::from_str(&line).map_err(|e| {
                    AppError::network(format!("Malformed Ollama stream chunk: {e}"))
                })?;
                if let Some(err) = parsed.error {
                    return Err(AppError::network(err));
                }
                if let Some(msg) = parsed.message {
                    if !msg.content.is_empty() {
                        full_content.push_str(&msg.content);
                        on_token(&msg.content);
                    }
                    if !msg.tool_calls.is_empty() {
                        tool_calls.extend(msg.tool_calls);
                    }
                }
                if parsed.done {
                    return Ok(AssistantTurn {
                        content: full_content,
                        tool_calls,
                    });
                }
            }
        }

        Ok(AssistantTurn {
            content: full_content,
            tool_calls,
        })
    }

    pub async fn detect_status(&self) -> OllamaStatus {
        let (cli_installed, cli_version, cli_path) = detect_ollama_cli();
        let server_version = self.version().await.ok();
        OllamaStatus {
            cli_installed,
            cli_version,
            cli_path,
            server_running: server_version.is_some(),
            server_version,
            base_url: self.base_url.clone(),
        }
    }
}

#[allow(unused_mut)]
pub fn find_ollama_executable() -> Option<String> {
    let mut candidates = vec!["ollama".to_string()];
    #[cfg(windows)]
    {
        if let Ok(local_app) = std::env::var("LOCALAPPDATA") {
            let p = std::path::PathBuf::from(local_app)
                .join("Programs")
                .join("Ollama")
                .join("ollama.exe");
            if p.exists() {
                candidates.insert(0, p.to_string_lossy().to_string());
            }
        }
    }

    for candidate in candidates {
        let mut cmd = std::process::Command::new(&candidate);
        cmd.arg("--version");
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(0x08000000);
        }
        if let Ok(out) = cmd.output() {
            if out.status.success() {
                return Some(candidate);
            }
        }
    }
    None
}

#[allow(unused_mut)]
pub fn detect_ollama_cli() -> (bool, Option<String>, Option<String>) {
    let mut candidates = vec!["ollama".to_string()];
    #[cfg(windows)]
    {
        if let Ok(local_app) = std::env::var("LOCALAPPDATA") {
            let p = std::path::PathBuf::from(local_app)
                .join("Programs")
                .join("Ollama")
                .join("ollama.exe");
            if p.exists() {
                candidates.insert(0, p.to_string_lossy().to_string());
            }
        }
    }

    for candidate in candidates {
        let mut cmd = std::process::Command::new(&candidate);
        cmd.arg("--version");
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(0x08000000);
        }
        if let Ok(out) = cmd.output() {
            if out.status.success() {
                let text = String::from_utf8_lossy(&out.stdout).trim().to_string();
                let alt = String::from_utf8_lossy(&out.stderr).trim().to_string();
                let ver = if !text.is_empty() { text } else { alt };
                return (true, Some(ver), Some(candidate));
            }
        }
    }
    (false, None, None)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    #[ignore = "requires local Ollama daemon running on 127.0.0.1:11434"]
    async fn live_ollama_lists_models() {
        let client = OllamaClient::new(None);
        assert!(client.is_running().await, "local Ollama should be running");
        let models = client.list_models().await.expect("list models");
        assert!(!models.is_empty());
    }

    #[tokio::test]
    async fn chat_stream_cancels_while_waiting_for_headers() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind local test listener");
        let addr = listener.local_addr().unwrap();

        let _server = tokio::spawn(async move {
            if let Ok((_socket, _)) = listener.accept().await {
                std::future::pending::<()>().await;
            }
        });

        let client = OllamaClient::new(Some(format!("http://{addr}")));
        let req = OllamaChatRequest {
            model: "qwen2.5:3b".to_string(),
            messages: vec![],
            tools: vec![],
            stream: true,
            options: crate::ollama::types::OllamaOptions { num_ctx: 2048 },
        };
        let (tx, rx) = watch::channel(false);
        tokio::spawn(async move {
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
            let _ = tx.send(true);
        });

        let err = tokio::time::timeout(
            std::time::Duration::from_secs(1),
            client.chat_stream(&req, |_| {}, Some(rx)),
        )
        .await
        .expect("chat_stream must abort cleanly on cancel while waiting for headers")
        .expect_err("must return Cancelled error");

        assert_eq!(err.kind, ErrorKind::Cancelled);
    }
}
