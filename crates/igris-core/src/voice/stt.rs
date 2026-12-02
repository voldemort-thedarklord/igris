use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use futures_util::StreamExt;
use tokio::io::AsyncWriteExt;
use tokio::sync::watch;
use whisper_rs::{FullParams, SamplingStrategy, WhisperContext, WhisperContextParameters};

use crate::error::{AppError, AppResult, ErrorKind};
use crate::voice::{VoiceModelProgressEvent, WhisperModelInfo};

pub trait SpeechRecognizer: Send + Sync {
    fn transcribe(
        &self,
        pcm_16k: &[f32],
        initial_prompt: Option<&str>,
        single_segment: bool,
    ) -> AppResult<String>;
}

pub fn whisper_model_catalog(models_dir: &Path) -> Vec<WhisperModelInfo> {
    let entries = [
        (
            "tiny.en",
            "Whisper Tiny English (Fast, ~32 MB)",
            "ggml-tiny.en-q5_1.bin",
            "https://huggingface.co/ggerganov/whisper.cpp/resolve/main/ggml-tiny.en-q5_1.bin",
            32_000_000u64,
        ),
        (
            "base.en",
            "Whisper Base English (Balanced accuracy, ~60 MB)",
            "ggml-base.en-q5_1.bin",
            "https://huggingface.co/ggerganov/whisper.cpp/resolve/main/ggml-base.en-q5_1.bin",
            60_000_000u64,
        ),
        (
            "small.en",
            "Whisper Small English (Best accuracy, ~190 MB)",
            "ggml-small.en-q5_1.bin",
            "https://huggingface.co/ggerganov/whisper.cpp/resolve/main/ggml-small.en-q5_1.bin",
            190_100_000u64,
        ),
    ];

    entries
        .into_iter()
        .map(|(id, label, filename, url, approx_size_bytes)| WhisperModelInfo {
            id: id.to_string(),
            label: label.to_string(),
            filename: filename.to_string(),
            url: url.to_string(),
            approx_size_bytes,
            installed: models_dir.join(filename).is_file(),
        })
        .collect()
}

/// Chooses the highest-accuracy Whisper model that runs comfortably on the detected hardware.
pub fn pick_best_whisper_model(hw: &crate::hardware::HardwareInfo) -> &'static str {
    let ram_gb = hw.total_ram_bytes as f64 / (1024.0 * 1024.0 * 1024.0);
    let vram_gb = hw
        .gpu
        .as_ref()
        .and_then(|g| g.vram_mb)
        .map(|m| m as f64 / 1024.0);

    if vram_gb.is_some_and(|v| v >= 5.5) || (ram_gb >= 12.0 && hw.cpu_cores >= 8) {
        "small.en"
    } else if ram_gb >= 7.0 || hw.cpu_cores >= 4 {
        "base.en"
    } else {
        "tiny.en"
    }
}

pub fn resolve_model_path(models_dir: &Path, model_id: &str) -> AppResult<PathBuf> {
    let catalog = whisper_model_catalog(models_dir);
    let info = catalog
        .into_iter()
        .find(|m| m.id == model_id)
        .ok_or_else(|| AppError::validation(format!("Unknown Whisper model '{model_id}'.")))?;
    Ok(models_dir.join(info.filename))
}

async fn wait_for_cancel(cancel: &mut watch::Receiver<bool>) {
    loop {
        if *cancel.borrow() {
            return;
        }
        if cancel.changed().await.is_err() {
            std::future::pending::<()>().await;
        }
    }
}

pub async fn download_whisper_model<F>(
    models_dir: &Path,
    model_id: &str,
    on_progress: F,
    cancel: watch::Receiver<bool>,
) -> AppResult<PathBuf>
where
    F: FnMut(VoiceModelProgressEvent) + Send,
{
    let info = whisper_model_catalog(models_dir)
        .into_iter()
        .find(|m| m.id == model_id)
        .ok_or_else(|| AppError::validation(format!("Unknown Whisper model '{model_id}'.")))?;

    download_whisper_model_from_url(
        models_dir,
        model_id,
        &info.label,
        &info.filename,
        &info.url,
        info.approx_size_bytes,
        1_000_000,
        on_progress,
        cancel,
    )
    .await
}

#[allow(clippy::too_many_arguments)]
pub(crate) async fn download_whisper_model_from_url<F>(
    models_dir: &Path,
    model_id: &str,
    label: &str,
    filename: &str,
    url: &str,
    approx_size_bytes: u64,
    min_bytes: u64,
    mut on_progress: F,
    mut cancel: watch::Receiver<bool>,
) -> AppResult<PathBuf>
where
    F: FnMut(VoiceModelProgressEvent) + Send,
{
    if *cancel.borrow() {
        return Err(AppError::new(
            ErrorKind::Cancelled,
            "Whisper model download cancelled.",
        ));
    }

    tokio::fs::create_dir_all(models_dir).await.map_err(|e| {
        AppError::io(format!(
            "Failed to create Whisper models directory '{}': {e}",
            models_dir.display()
        ))
    })?;

    let dest_path = models_dir.join(filename);
    if dest_path.is_file() {
        on_progress(VoiceModelProgressEvent {
            model_id: model_id.to_string(),
            downloaded_bytes: approx_size_bytes,
            total_bytes: Some(approx_size_bytes),
            status: "ready".into(),
        });
        return Ok(dest_path);
    }

    let part_path = models_dir.join(format!("{filename}.{}.part", uuid::Uuid::new_v4()));
    let status_label = format!("Downloading {label}...");
    on_progress(VoiceModelProgressEvent {
        model_id: model_id.to_string(),
        downloaded_bytes: 0,
        total_bytes: Some(approx_size_bytes),
        status: status_label.clone(),
    });

    let http = reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(15))
        .read_timeout(Duration::from_secs(60))
        .build()
        .map_err(|e| AppError::network(e.to_string()))?;

    let resp = tokio::select! {
        biased;
        _ = wait_for_cancel(&mut cancel) => {
            return Err(AppError::new(
                ErrorKind::Cancelled,
                "Whisper model download cancelled.",
            ));
        }
        res = http.get(url).send() => {
            res.map_err(|e| AppError::network(format!("Failed to download Whisper model: {e}")))?
        }
    };

    if !resp.status().is_success() {
        return Err(AppError::network(format!(
            "Whisper model download failed: HTTP {}",
            resp.status()
        )));
    }

    let expected_bytes = resp.content_length();
    let total_bytes = expected_bytes.or(Some(approx_size_bytes));
    let mut file = tokio::fs::File::create(&part_path).await.map_err(|e| {
        AppError::io(format!(
            "Failed to create partial Whisper file '{}': {e}",
            part_path.display()
        ))
    })?;
    let mut downloaded: u64 = 0;
    let mut last_emit_bytes: u64 = 0;
    let mut last_emit_at = Instant::now();
    let mut stream = resp.bytes_stream();

    loop {
        let next_chunk = tokio::select! {
            biased;
            _ = wait_for_cancel(&mut cancel) => {
                drop(file);
                let _ = tokio::fs::remove_file(&part_path).await;
                return Err(AppError::new(
                    ErrorKind::Cancelled,
                    "Whisper model download cancelled.",
                ));
            }
            chunk = stream.next() => chunk,
        };

        let Some(chunk) = next_chunk else {
            break;
        };

        let bytes = match chunk {
            Ok(b) => b,
            Err(e) => {
                drop(file);
                let _ = tokio::fs::remove_file(&part_path).await;
                return Err(AppError::network(format!(
                    "Whisper model download stream error: {e}"
                )));
            }
        };

        if let Err(e) = file.write_all(&bytes).await {
            drop(file);
            let _ = tokio::fs::remove_file(&part_path).await;
            return Err(AppError::io(format!(
                "Failed to write Whisper model '{}': {e}",
                part_path.display()
            )));
        }

        downloaded += bytes.len() as u64;
        if downloaded - last_emit_bytes >= 256 * 1024
            || last_emit_at.elapsed() >= Duration::from_millis(100)
        {
            last_emit_bytes = downloaded;
            last_emit_at = Instant::now();
            on_progress(VoiceModelProgressEvent {
                model_id: model_id.to_string(),
                downloaded_bytes: downloaded,
                total_bytes,
                status: status_label.clone(),
            });
        }
    }

    if let Err(e) = file.flush().await {
        drop(file);
        let _ = tokio::fs::remove_file(&part_path).await;
        return Err(AppError::io(format!(
            "Failed to flush Whisper model '{}': {e}",
            part_path.display()
        )));
    }
    drop(file);

    if let Some(expected) = expected_bytes {
        if downloaded != expected {
            let _ = tokio::fs::remove_file(&part_path).await;
            return Err(AppError::network(format!(
                "Whisper model download incomplete ({downloaded} of {expected} bytes)."
            )));
        }
    }

    if downloaded < min_bytes {
        let _ = tokio::fs::remove_file(&part_path).await;
        return Err(AppError::validation(
            "Downloaded Whisper model failed minimum size verification.",
        ));
    }

    if let Err(e) = tokio::fs::rename(&part_path, &dest_path).await {
        let _ = tokio::fs::remove_file(&part_path).await;
        return Err(AppError::io(format!(
            "Failed to finalize Whisper model '{}': {e}",
            dest_path.display()
        )));
    }

    on_progress(VoiceModelProgressEvent {
        model_id: model_id.to_string(),
        downloaded_bytes: downloaded,
        total_bytes: Some(downloaded),
        status: "ready".into(),
    });
    Ok(dest_path)
}

pub struct LocalWhisperStt {
    ctx: Mutex<WhisperContext>,
}

impl LocalWhisperStt {
    pub fn from_file(model_path: &Path) -> AppResult<Self> {
        if !model_path.is_file() {
            return Err(AppError::not_found(format!(
                "Whisper model file missing at {}. Download it in Settings -> Voice.",
                model_path.display()
            )));
        }
        let path_str = model_path
            .to_str()
            .ok_or_else(|| AppError::validation("Invalid non-UTF8 model path."))?;
        let ctx = WhisperContext::new_with_params(path_str, WhisperContextParameters::default())
            .map_err(|e| AppError::internal(format!("Failed to load Whisper model: {e:?}")))?;
        Ok(Self {
            ctx: Mutex::new(ctx),
        })
    }
}

/// Returns true when a Whisper segment represents genuine speech rather than a noise hallucination.
pub fn should_accept_whisper_segment(
    no_speech_prob: f32,
    avg_token_prob: Option<f32>,
    single_segment: bool,
) -> bool {
    let max_no_speech = if single_segment { 0.50 } else { 0.65 };
    if !no_speech_prob.is_finite() || no_speech_prob >= max_no_speech {
        return false;
    }
    if let Some(p) = avg_token_prob {
        let min_token_prob = if single_segment { 0.45 } else { 0.30 };
        if !p.is_finite() || p < min_token_prob {
            return false;
        }
    }
    true
}

impl SpeechRecognizer for LocalWhisperStt {
    fn transcribe(
        &self,
        pcm_16k: &[f32],
        initial_prompt: Option<&str>,
        single_segment: bool,
    ) -> AppResult<String> {
        if pcm_16k.len() < 1600 {
            return Ok(String::new());
        }
        let ctx = self
            .ctx
            .lock()
            .map_err(|_| AppError::internal("Whisper context mutex poisoned"))?;
        let mut state = ctx
            .create_state()
            .map_err(|e| AppError::internal(format!("Failed to create Whisper state: {e:?}")))?;

        let mut params = FullParams::new(SamplingStrategy::Greedy { best_of: 1 });
        let threads = std::thread::available_parallelism()
            .map(|n| n.get().min(4) as i32)
            .unwrap_or(2);
        params.set_n_threads(threads);
        params.set_language(Some("en"));
        params.set_translate(false);
        params.set_no_context(true);
        params.set_no_timestamps(true);
        params.set_single_segment(single_segment);
        params.set_suppress_blank(true);
        params.set_suppress_nst(true);
        params.set_no_speech_thold(0.6);
        params.set_logprob_thold(-1.0);
        params.set_temperature(0.0);
        params.set_temperature_inc(0.0);
        params.set_print_special(false);
        params.set_print_progress(false);
        params.set_print_realtime(false);
        params.set_print_timestamps(false);
        if let Some(prompt) = initial_prompt {
            if !prompt.contains('\0') {
                params.set_initial_prompt(prompt);
            }
        }

        state
            .full(params, pcm_16k)
            .map_err(|e| AppError::internal(format!("Whisper inference failed: {e:?}")))?;

        let mut text = String::new();
        for seg in state.as_iter() {
            let no_speech = seg.no_speech_probability();
            let mut prob_sum = 0.0f32;
            let mut prob_count = 0usize;
            for i in 0..seg.n_tokens() {
                if let Some(tok) = seg.get_token(i) {
                    if let Ok(tok_str) = tok.to_str_lossy() {
                        let t = tok_str.trim();
                        if !t.is_empty()
                            && !t.starts_with('[')
                            && !t.starts_with('<')
                            && !t.starts_with('(')
                        {
                            prob_sum += tok.token_probability();
                            prob_count += 1;
                        }
                    }
                }
            }
            let avg_token_prob = (prob_count > 0).then(|| prob_sum / prob_count as f32);
            if should_accept_whisper_segment(no_speech, avg_token_prob, single_segment) {
                if let Ok(seg_str) = seg.to_str_lossy() {
                    text.push_str(&seg_str);
                }
            }
        }
        Ok(text.trim().to_string())
    }
}

pub fn load_local_whisper(models_dir: &Path, model_id: &str) -> AppResult<Arc<dyn SpeechRecognizer>> {
    let path = resolve_model_path(models_dir, model_id)?;
    let stt = LocalWhisperStt::from_file(&path)?;
    Ok(Arc::new(stt))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::voice::wakeword::detect_wake_word;

    #[test]
    fn catalog_lists_tiny_base_and_small_english() {
        let dir = std::env::temp_dir().join("igris_whisper_cat_test");
        let cat = whisper_model_catalog(&dir);
        assert_eq!(cat.len(), 3);
        assert_eq!(cat[0].id, "tiny.en");
        assert_eq!(cat[1].id, "base.en");
        assert_eq!(cat[2].id, "small.en");
    }

    #[test]
    fn whisper_segment_filter_rejects_high_no_speech_and_low_confidence() {
        assert!(!should_accept_whisper_segment(0.70, Some(0.90), true));
        assert!(!should_accept_whisper_segment(0.50, Some(0.90), true));
        assert!(!should_accept_whisper_segment(0.10, Some(0.30), true));
        assert!(!should_accept_whisper_segment(f32::NAN, Some(0.90), true));
        assert!(should_accept_whisper_segment(0.15, Some(0.65), true));
        assert!(should_accept_whisper_segment(0.55, Some(0.40), false));
        assert!(!should_accept_whisper_segment(0.55, Some(0.20), false));
    }

    #[test]
    fn pick_best_whisper_model_tiers() {
        use crate::hardware::{GpuInfo, HardwareInfo};

        let gib = 1024 * 1024 * 1024u64;
        let hw = |cores: usize, ram_gib: u64, vram_mb: Option<u64>| HardwareInfo {
            total_ram_bytes: ram_gib * gib,
            available_ram_bytes: (ram_gib / 2) * gib,
            cpu_brand: "Test CPU".into(),
            cpu_cores: cores,
            free_disk_bytes: 100 * gib,
            models_dir: "/tmp".into(),
            gpu: vram_mb.map(|v| GpuInfo {
                name: "Test GPU".into(),
                vram_mb: Some(v),
                vendor: "NVIDIA".into(),
            }),
        };

        assert_eq!(pick_best_whisper_model(&hw(2, 4, None)), "tiny.en");
        assert_eq!(pick_best_whisper_model(&hw(4, 8, None)), "base.en");
        assert_eq!(pick_best_whisper_model(&hw(16, 14, None)), "small.en");
        assert_eq!(pick_best_whisper_model(&hw(4, 8, Some(8192))), "small.en");
    }

    #[tokio::test]
    #[ignore = "downloads tiny.en (~32MB) and runs espeak+ffmpeg+whisper end-to-end"]
    async fn live_whisper_transcribes_espeak_hey_igris() {
        let models_dir = std::env::temp_dir().join("igris_whisper_live_models");
        let (_tx, rx) = watch::channel(false);
        let model_path = download_whisper_model(&models_dir, "tiny.en", |_| {}, rx)
            .await
            .expect("download tiny.en");

        let wav_path = std::env::temp_dir().join("igris_live_wake.wav");
        let status = std::process::Command::new("espeak")
            .args(["-s", "145", "-w"])
            .arg(&wav_path)
            .arg("Hey Igris, what time is it?")
            .status()
            .expect("run espeak");
        assert!(status.success());

        // Convert to raw 16kHz mono f32le using ffmpeg
        let pcm_out = std::process::Command::new("ffmpeg")
            .args(["-y", "-i"])
            .arg(&wav_path)
            .args(["-ar", "16000", "-ac", "1", "-f", "f32le", "pipe:1"])
            .output()
            .expect("run ffmpeg");
        assert!(pcm_out.status.success());

        let samples: Vec<f32> = pcm_out
            .stdout
            .chunks_exact(4)
            .map(|c| f32::from_le_bytes([c[0], c[1], c[2], c[3]]))
            .collect();

        let stt = LocalWhisperStt::from_file(&model_path).expect("load whisper");
        let transcript = stt
            .transcribe(&samples, None, false)
            .expect("transcribe");
        println!("Live whisper transcript: {transcript:?}");

        let m = detect_wake_word(&transcript, "hey igris");
        assert!(
            m.triggered,
            "expected wake word trigger on transcript {transcript:?}"
        );
        assert!(
            m.trailing_command.is_some(),
            "expected trailing command from {transcript:?}"
        );

        let _ = std::fs::remove_file(wav_path);
    }

    fn count_part_files(dir: &Path) -> usize {
        std::fs::read_dir(dir)
            .into_iter()
            .flatten()
            .filter_map(|e| e.ok())
            .filter(|e| {
                e.file_name()
                    .to_str()
                    .is_some_and(|n| n.ends_with(".part"))
            })
            .count()
    }

    #[tokio::test]
    async fn concurrent_whisper_downloads_do_not_fail_with_enoent() {
        let dir = std::env::temp_dir().join(format!("igris_stt_concurrent_{}", uuid::Uuid::new_v4()));
        let payload = vec![0x42u8; 4096];

        let server = tiny_http::Server::http("127.0.0.1:0").expect("bind test server");
        let addr = server.server_addr().to_ip().expect("ip addr");
        let url = format!("http://{addr}/ggml-test.bin");

        let payload_srv = payload.clone();
        let handle = std::thread::spawn(move || {
            for _ in 0..2 {
                if let Ok(req) = server.recv() {
                    let resp = tiny_http::Response::from_data(payload_srv.clone());
                    let _ = req.respond(resp);
                }
            }
        });

        let (_tx1, rx1) = watch::channel(false);
        let (_tx2, rx2) = watch::channel(false);

        let (r1, r2) = tokio::join!(
            download_whisper_model_from_url(
                &dir,
                "small.en",
                "Whisper Small English",
                "ggml-test.bin",
                &url,
                4096,
                1024,
                |_| {},
                rx1,
            ),
            download_whisper_model_from_url(
                &dir,
                "small.en",
                "Whisper Small English",
                "ggml-test.bin",
                &url,
                4096,
                1024,
                |_| {},
                rx2,
            )
        );

        let p1 = r1.expect("first download must succeed");
        let p2 = r2.expect("second concurrent download must succeed without ENOENT");
        assert_eq!(p1, p2);
        assert_eq!(std::fs::read(&p1).expect("read model"), payload);
        assert_eq!(count_part_files(&dir), 0);

        let _ = handle.join();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn truncated_whisper_download_is_rejected_and_cleaned_up() {
        use std::io::Write;

        let dir = std::env::temp_dir().join(format!("igris_stt_trunc_{}", uuid::Uuid::new_v4()));

        // Case 1: Content-Length larger than actual bytes sent
        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind tcp");
        let addr = listener.local_addr().expect("addr");
        let url_cl = format!("http://{addr}/ggml-trunc.bin");
        let handle = std::thread::spawn(move || {
            if let Ok((mut stream, _)) = listener.accept() {
                let mut buf = [0u8; 512];
                let _ = std::io::Read::read(&mut stream, &mut buf);
                let header = b"HTTP/1.1 200 OK\r\nContent-Length: 4096\r\nConnection: close\r\n\r\n";
                let _ = stream.write_all(header);
                let _ = stream.write_all(&vec![0x11u8; 1024]);
                let _ = stream.flush();
            }
        });

        let (_tx, rx) = watch::channel(false);
        let err = download_whisper_model_from_url(
            &dir,
            "small.en",
            "Whisper Small English",
            "ggml-trunc.bin",
            &url_cl,
            4096,
            512,
            |_| {},
            rx,
        )
        .await
        .expect_err("truncated Content-Length download must fail");
        assert!(
            matches!(err.kind, ErrorKind::Network | ErrorKind::Io),
            "unexpected error: {err:?}"
        );
        assert!(!dir.join("ggml-trunc.bin").exists());
        assert_eq!(count_part_files(&dir), 0);
        let _ = handle.join();

        // Case 2: Valid Content-Length but below minimum size threshold
        let server = tiny_http::Server::http("127.0.0.1:0").expect("bind server");
        let saddr = server.server_addr().to_ip().expect("ip");
        let url_small = format!("http://{saddr}/ggml-small.bin");
        let shandle = std::thread::spawn(move || {
            if let Ok(req) = server.recv() {
                let _ = req.respond(tiny_http::Response::from_data(vec![0x22u8; 128]));
            }
        });
        let (_tx2, rx2) = watch::channel(false);
        let err2 = download_whisper_model_from_url(
            &dir,
            "small.en",
            "Whisper Small English",
            "ggml-small.bin",
            &url_small,
            4096,
            1024,
            |_| {},
            rx2,
        )
        .await
        .expect_err("too-small download must fail");
        assert_eq!(err2.kind, ErrorKind::Validation);
        assert!(!dir.join("ggml-small.bin").exists());
        assert_eq!(count_part_files(&dir), 0);
        let _ = shandle.join();

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn cancelled_whisper_download_cleans_up_part_file() {
        use std::io::Write;

        let dir = std::env::temp_dir().join(format!("igris_stt_cancel_{}", uuid::Uuid::new_v4()));
        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind tcp");
        let addr = listener.local_addr().expect("addr");
        let url = format!("http://{addr}/ggml-cancel.bin");

        let (tx, rx) = watch::channel(false);
        let (started_tx, started_rx) = tokio::sync::oneshot::channel::<()>();

        let handle = std::thread::spawn(move || {
            if let Ok((mut stream, _)) = listener.accept() {
                let mut buf = [0u8; 512];
                let _ = std::io::Read::read(&mut stream, &mut buf);
                let header = b"HTTP/1.1 200 OK\r\nContent-Length: 65536\r\nConnection: close\r\n\r\n";
                let _ = stream.write_all(header);
                let _ = stream.write_all(&vec![0x33u8; 2048]);
                let _ = stream.flush();
                let _ = started_tx.send(());
                std::thread::sleep(std::time::Duration::from_secs(2));
            }
        });

        let dl_handle = tokio::spawn({
            let dir = dir.clone();
            async move {
                download_whisper_model_from_url(
                    &dir,
                    "small.en",
                    "Whisper Small English",
                    "ggml-cancel.bin",
                    &url,
                    65536,
                    1024,
                    |_| {},
                    rx,
                )
                .await
            }
        });

        let _ = started_rx.await;
        tokio::time::sleep(Duration::from_millis(50)).await;
        let _ = tx.send(true);

        let err = dl_handle
            .await
            .expect("join")
            .expect_err("cancelled download must return Err");
        assert_eq!(err.kind, ErrorKind::Cancelled);
        assert!(!dir.join("ggml-cancel.bin").exists());
        assert_eq!(count_part_files(&dir), 0);

        let _ = handle.join();
        let _ = std::fs::remove_dir_all(&dir);
    }
}
