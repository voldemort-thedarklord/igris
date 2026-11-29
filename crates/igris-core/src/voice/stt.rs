use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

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

pub async fn download_whisper_model<F>(
    models_dir: &Path,
    model_id: &str,
    mut on_progress: F,
    cancel: watch::Receiver<bool>,
) -> AppResult<PathBuf>
where
    F: FnMut(VoiceModelProgressEvent) + Send,
{
    let info = whisper_model_catalog(models_dir)
        .into_iter()
        .find(|m| m.id == model_id)
        .ok_or_else(|| AppError::validation(format!("Unknown Whisper model '{model_id}'.")))?;

    tokio::fs::create_dir_all(models_dir).await?;
    let dest_path = models_dir.join(&info.filename);
    if dest_path.is_file() {
        on_progress(VoiceModelProgressEvent {
            model_id: model_id.to_string(),
            downloaded_bytes: info.approx_size_bytes,
            total_bytes: Some(info.approx_size_bytes),
            status: "ready".into(),
        });
        return Ok(dest_path);
    }

    let part_path = models_dir.join(format!("{}.part", info.filename));
    on_progress(VoiceModelProgressEvent {
        model_id: model_id.to_string(),
        downloaded_bytes: 0,
        total_bytes: Some(info.approx_size_bytes),
        status: format!("Downloading {}...", info.label),
    });

    let http = reqwest::Client::builder()
        .connect_timeout(std::time::Duration::from_secs(15))
        .build()
        .map_err(|e| AppError::network(e.to_string()))?;

    let resp = http
        .get(&info.url)
        .send()
        .await
        .map_err(|e| AppError::network(format!("Failed to download Whisper model: {e}")))?;
    if !resp.status().is_success() {
        return Err(AppError::network(format!(
            "Whisper model download failed: HTTP {}",
            resp.status()
        )));
    }

    let total_bytes = resp.content_length().or(Some(info.approx_size_bytes));
    let mut file = tokio::fs::File::create(&part_path).await?;
    let mut downloaded: u64 = 0;
    let mut stream = resp.bytes_stream();

    while let Some(chunk) = stream.next().await {
        if *cancel.borrow() {
            drop(file);
            let _ = tokio::fs::remove_file(&part_path).await;
            return Err(AppError::new(
                ErrorKind::Cancelled,
                "Whisper model download cancelled.",
            ));
        }
        let bytes = chunk.map_err(|e| AppError::network(e.to_string()))?;
        file.write_all(&bytes).await?;
        downloaded += bytes.len() as u64;
        on_progress(VoiceModelProgressEvent {
            model_id: model_id.to_string(),
            downloaded_bytes: downloaded,
            total_bytes,
            status: "downloading".into(),
        });
    }
    file.flush().await?;
    drop(file);

    if downloaded < 1_000_000 {
        let _ = tokio::fs::remove_file(&part_path).await;
        return Err(AppError::validation(
            "Downloaded Whisper model failed minimum size verification.",
        ));
    }

    tokio::fs::rename(&part_path, &dest_path).await?;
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
            text.push_str(&seg.to_string());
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
            .transcribe(&samples, Some("Hey Igris. Igris."), false)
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
}
