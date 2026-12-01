#[cfg(windows)]
use futures_util::StreamExt;
#[cfg(windows)]
use tokio::io::AsyncWriteExt;

use crate::error::{AppError, AppResult, ErrorKind};
use crate::ollama::client::{find_ollama_executable, OllamaClient};
use crate::ollama::types::InstallProgressEvent;

#[allow(dead_code)]
const OLLAMA_WINDOWS_INSTALLER_URL: &str = "https://ollama.com/download/OllamaSetup.exe";

/// Spawns `ollama serve` in the background (hidden console on Windows) and polls until ready.
pub async fn start_ollama_server(client: &OllamaClient, timeout_secs: u64) -> AppResult<()> {
    if client.is_running().await {
        return Ok(());
    }

    let exe = find_ollama_executable().ok_or_else(|| {
        AppError::new(
            ErrorKind::OllamaUnavailable,
            "Ollama executable not found. Please install Ollama first.",
        )
    })?;

    let mut cmd = std::process::Command::new(&exe);
    cmd.arg("serve")
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x08000000);
    }
    cmd.spawn()
        .map_err(|e| AppError::io(format!("Failed to start Ollama server: {e}")))?;

    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(timeout_secs);
    while tokio::time::Instant::now() < deadline {
        if client.is_running().await {
            return Ok(());
        }
        tokio::time::sleep(std::time::Duration::from_millis(750)).await;
    }

    Err(AppError::new(
        ErrorKind::OllamaUnavailable,
        "Timed out waiting for Ollama server to respond.",
    ))
}

/// Downloads and runs the official Windows Ollama installer after explicit user consent.
#[cfg(windows)]
pub async fn install_ollama_windows<F>(
    client: &OllamaClient,
    mut on_progress: F,
) -> AppResult<()>
where
    F: FnMut(InstallProgressEvent) + Send,
{
    on_progress(InstallProgressEvent {
        stage: "downloading".into(),
        message: "Downloading official Ollama Windows installer...".into(),
        downloaded_bytes: Some(0),
        total_bytes: None,
    });

    let http = reqwest::Client::builder()
        .connect_timeout(std::time::Duration::from_secs(15))
        .build()
        .map_err(|e| AppError::network(e.to_string()))?;

    let resp = http
        .get(OLLAMA_WINDOWS_INSTALLER_URL)
        .send()
        .await
        .map_err(|e| AppError::network(format!("Failed to download Ollama installer: {e}")))?;
    if !resp.status().is_success() {
        return Err(AppError::network(format!(
            "Ollama installer download failed: HTTP {}",
            resp.status()
        )));
    }

    let total_bytes = resp.content_length();
    let installer_path =
        std::env::temp_dir().join(format!("Igris_OllamaSetup_{}.exe", uuid::Uuid::new_v4()));
    let mut file = tokio::fs::File::create(&installer_path).await?;

    let mut downloaded: u64 = 0;
    let mut stream = resp.bytes_stream();
    let mut header = [0u8; 2];
    let mut header_len = 0usize;

    while let Some(chunk) = stream.next().await {
        let bytes = chunk.map_err(|e| AppError::network(e.to_string()))?;
        if header_len < 2 {
            let take = (2 - header_len).min(bytes.len());
            header[header_len..header_len + take].copy_from_slice(&bytes[..take]);
            header_len += take;
        }
        file.write_all(&bytes).await?;
        downloaded += bytes.len() as u64;
        on_progress(InstallProgressEvent {
            stage: "downloading".into(),
            message: "Downloading official Ollama Windows installer...".into(),
            downloaded_bytes: Some(downloaded),
            total_bytes,
        });
    }
    file.flush().await?;
    drop(file);

    if let Some(expected) = total_bytes {
        if downloaded != expected {
            let _ = tokio::fs::remove_file(&installer_path).await;
            return Err(AppError::network(format!(
                "Ollama installer download incomplete ({downloaded} of {expected} bytes)."
            )));
        }
    }
    if header_len < 2 || &header != b"MZ" || downloaded < 1_000_000 {
        let _ = tokio::fs::remove_file(&installer_path).await;
        return Err(AppError::validation(
            "Downloaded installer failed PE ('MZ') signature or minimum size check.",
        ));
    }

    on_progress(InstallProgressEvent {
        stage: "installing".into(),
        message: "Running silent Ollama installer...".into(),
        downloaded_bytes: Some(downloaded),
        total_bytes,
    });

    use std::os::windows::process::CommandExt;
    let status = tokio::task::spawn_blocking({
        let p = installer_path.clone();
        move || {
            let mut cmd = std::process::Command::new(&p);
            cmd.args(["/VERYSILENT", "/SUPPRESSMSGBOXES", "/NORESTART"]);
            cmd.creation_flags(0x08000000);
            cmd.status()
        }
    })
    .await
    .map_err(|e| AppError::internal(e.to_string()))??;

    let _ = tokio::fs::remove_file(&installer_path).await;

    if !status.success() {
        return Err(AppError::io(format!(
            "Ollama installer exited with status {}",
            status
        )));
    }

    on_progress(InstallProgressEvent {
        stage: "starting".into(),
        message: "Waiting for Ollama server to start...".into(),
        downloaded_bytes: None,
        total_bytes: None,
    });

    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(180);
    let mut tried_spawn = false;
    while tokio::time::Instant::now() < deadline {
        if client.is_running().await {
            on_progress(InstallProgressEvent {
                stage: "ready".into(),
                message: "Ollama is ready.".into(),
                downloaded_bytes: None,
                total_bytes: None,
            });
            return Ok(());
        }
        if !tried_spawn && find_ollama_executable().is_some() {
            tried_spawn = true;
            let _ = start_ollama_server(client, 30).await;
            if client.is_running().await {
                on_progress(InstallProgressEvent {
                    stage: "ready".into(),
                    message: "Ollama is ready.".into(),
                    downloaded_bytes: None,
                    total_bytes: None,
                });
                return Ok(());
            }
        }
        tokio::time::sleep(std::time::Duration::from_secs(1)).await;
    }

    Err(AppError::new(
        ErrorKind::OllamaUnavailable,
        "Ollama installed, but the local server did not respond within 180s.",
    ))
}

#[cfg(not(windows))]
pub async fn install_ollama_windows<F>(
    _client: &OllamaClient,
    _on_progress: F,
) -> AppResult<()>
where
    F: FnMut(InstallProgressEvent) + Send,
{
    Err(AppError::validation(
        "Automatic installer download is only supported on Windows. On Linux/macOS, install Ollama from https://ollama.com and click Re-check.",
    ))
}
