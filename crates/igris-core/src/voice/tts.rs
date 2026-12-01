use std::collections::VecDeque;
use std::io::Read;
use std::path::{Component, Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use futures_util::StreamExt;
use tokio::io::AsyncWriteExt;
use tokio::sync::watch;

use crate::error::{AppError, AppResult, ErrorKind};
use crate::voice::{TtsVoiceInfo, VoiceModelProgressEvent, DEFAULT_TTS_VOICE};

struct TtsVoiceCatalogSpec {
    id: &'static str,
    label: &'static str,
    accent: &'static str,
    gender: &'static str,
    approx_size_bytes: u64,
    onnx_url: &'static str,
    json_url: &'static str,
}

const TTS_VOICES: &[TtsVoiceCatalogSpec] = &[
    TtsVoiceCatalogSpec {
        id: "en_US-ryan-high",
        label: "Ryan HD — Natural Male (US, Studio Quality)",
        accent: "US",
        gender: "male",
        approx_size_bytes: 120_786_792,
        onnx_url: "https://huggingface.co/rhasspy/piper-voices/resolve/v1.0.0/en/en_US/ryan/high/en_US-ryan-high.onnx",
        json_url: "https://huggingface.co/rhasspy/piper-voices/resolve/v1.0.0/en/en_US/ryan/high/en_US-ryan-high.onnx.json",
    },
    TtsVoiceCatalogSpec {
        id: "en_US-ryan-medium",
        label: "Ryan — Natural Male (US, Fast)",
        accent: "US",
        gender: "male",
        approx_size_bytes: 63_201_294,
        onnx_url: "https://huggingface.co/rhasspy/piper-voices/resolve/v1.0.0/en/en_US/ryan/medium/en_US-ryan-medium.onnx",
        json_url: "https://huggingface.co/rhasspy/piper-voices/resolve/v1.0.0/en/en_US/ryan/medium/en_US-ryan-medium.onnx.json",
    },
    TtsVoiceCatalogSpec {
        id: "en_GB-alan-medium",
        label: "Alan — Calm Male (UK, Composed)",
        accent: "UK",
        gender: "male",
        approx_size_bytes: 63_201_294,
        onnx_url: "https://huggingface.co/rhasspy/piper-voices/resolve/v1.0.0/en/en_GB/alan/medium/en_GB-alan-medium.onnx",
        json_url: "https://huggingface.co/rhasspy/piper-voices/resolve/v1.0.0/en/en_GB/alan/medium/en_GB-alan-medium.onnx.json",
    },
];

pub fn piper_binary_path(tts_dir: &Path) -> PathBuf {
    #[cfg(windows)]
    {
        tts_dir.join("piper").join("piper.exe")
    }
    #[cfg(not(windows))]
    {
        tts_dir.join("piper").join("piper")
    }
}

fn voice_paths(tts_dir: &Path, voice_id: &str) -> (PathBuf, PathBuf) {
    let dir = tts_dir.join("voices");
    (
        dir.join(format!("{voice_id}.onnx")),
        dir.join(format!("{voice_id}.onnx.json")),
    )
}

fn piper_engine_url() -> Option<(&'static str, bool)> {
    #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
    {
        Some((
            "https://github.com/rhasspy/piper/releases/download/2023.11.14-2/piper_linux_x86_64.tar.gz",
            false,
        ))
    }
    #[cfg(all(target_os = "windows", target_arch = "x86_64"))]
    {
        Some((
            "https://github.com/rhasspy/piper/releases/download/2023.11.14-2/piper_windows_amd64.zip",
            true,
        ))
    }
    #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
    {
        Some((
            "https://github.com/rhasspy/piper/releases/download/2023.11.14-2/piper_macos_aarch64.tar.gz",
            false,
        ))
    }
    #[cfg(all(target_os = "macos", target_arch = "x86_64"))]
    {
        Some((
            "https://github.com/rhasspy/piper/releases/download/2023.11.14-2/piper_macos_x64.tar.gz",
            false,
        ))
    }
    #[cfg(not(any(
        all(target_os = "linux", target_arch = "x86_64"),
        all(target_os = "windows", target_arch = "x86_64"),
        all(target_os = "macos", target_arch = "aarch64"),
        all(target_os = "macos", target_arch = "x86_64"),
    )))]
    {
        None
    }
}

pub fn tts_voice_catalog(tts_dir: &Path) -> Vec<TtsVoiceInfo> {
    let engine_installed = piper_binary_path(tts_dir).is_file();
    TTS_VOICES
        .iter()
        .map(|spec| {
            let (onnx, json) = voice_paths(tts_dir, spec.id);
            TtsVoiceInfo {
                id: spec.id.to_string(),
                label: spec.label.to_string(),
                accent: spec.accent.to_string(),
                gender: spec.gender.to_string(),
                approx_size_bytes: spec.approx_size_bytes,
                installed: engine_installed && onnx.is_file() && json.is_file(),
                engine_installed,
            }
        })
        .collect()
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

#[allow(clippy::too_many_arguments)]
async fn download_atomic_file<F>(
    http: &reqwest::Client,
    url: &str,
    dest_path: &Path,
    voice_id: &str,
    status_label: &str,
    approx_total: Option<u64>,
    min_bytes: u64,
    on_progress: &mut F,
    cancel: &watch::Receiver<bool>,
) -> AppResult<u64>
where
    F: FnMut(VoiceModelProgressEvent) + Send,
{
    let mut cancel_rx = cancel.clone();
    if *cancel_rx.borrow() {
        return Err(AppError::new(
            ErrorKind::Cancelled,
            "TTS voice download cancelled.",
        ));
    }

    if let Some(parent) = dest_path.parent() {
        tokio::fs::create_dir_all(parent).await.map_err(|e| {
            AppError::io(format!(
                "Failed to create TTS directory '{}': {e}",
                parent.display()
            ))
        })?;
    }

    let file_name = dest_path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("tts_asset");
    let part_path = dest_path.with_file_name(format!("{}.{}.part", file_name, uuid::Uuid::new_v4()));

    on_progress(VoiceModelProgressEvent {
        model_id: voice_id.to_string(),
        downloaded_bytes: 0,
        total_bytes: approx_total,
        status: status_label.to_string(),
    });

    let resp = tokio::select! {
        biased;
        _ = wait_for_cancel(&mut cancel_rx) => {
            return Err(AppError::new(
                ErrorKind::Cancelled,
                "TTS voice download cancelled.",
            ));
        }
        res = http.get(url).send() => {
            res.map_err(|e| AppError::network(format!("Failed to download TTS asset: {e}")))?
        }
    };

    if !resp.status().is_success() {
        return Err(AppError::network(format!(
            "TTS download failed: HTTP {}",
            resp.status()
        )));
    }

    let expected_bytes = resp.content_length();
    let total_bytes = expected_bytes.or(approx_total);
    let mut file = tokio::fs::File::create(&part_path).await.map_err(|e| {
        AppError::io(format!(
            "Failed to create partial TTS file '{}': {e}",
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
            _ = wait_for_cancel(&mut cancel_rx) => {
                drop(file);
                let _ = tokio::fs::remove_file(&part_path).await;
                return Err(AppError::new(
                    ErrorKind::Cancelled,
                    "TTS voice download cancelled.",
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
                return Err(AppError::network(format!("TTS download stream error: {e}")));
            }
        };

        if let Err(e) = file.write_all(&bytes).await {
            drop(file);
            let _ = tokio::fs::remove_file(&part_path).await;
            return Err(AppError::io(format!(
                "Failed to write TTS asset '{}': {e}",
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
                model_id: voice_id.to_string(),
                downloaded_bytes: downloaded,
                total_bytes,
                status: status_label.to_string(),
            });
        }
    }

    if let Err(e) = file.flush().await {
        drop(file);
        let _ = tokio::fs::remove_file(&part_path).await;
        return Err(AppError::io(format!(
            "Failed to flush TTS asset '{}': {e}",
            part_path.display()
        )));
    }
    drop(file);

    if let Some(expected) = expected_bytes {
        if downloaded != expected {
            let _ = tokio::fs::remove_file(&part_path).await;
            return Err(AppError::network(format!(
                "TTS asset download incomplete ({downloaded} of {expected} bytes)."
            )));
        }
    }

    if downloaded < min_bytes {
        let _ = tokio::fs::remove_file(&part_path).await;
        return Err(AppError::validation(format!(
            "Downloaded TTS asset failed minimum size verification ({downloaded} bytes)."
        )));
    }

    if let Err(e) = tokio::fs::rename(&part_path, dest_path).await {
        let _ = tokio::fs::remove_file(&part_path).await;
        return Err(AppError::io(format!(
            "Failed to finalize TTS asset '{}': {e}",
            dest_path.display()
        )));
    }
    Ok(downloaded)
}

fn validate_safe_rel_path(path: &Path) -> AppResult<()> {
    for comp in path.components() {
        match comp {
            Component::Prefix(_) | Component::RootDir | Component::ParentDir => {
                return Err(AppError::validation(format!(
                    "Unsafe archive path component: {}",
                    path.display()
                )));
            }
            Component::Normal(_) | Component::CurDir => {}
        }
    }
    Ok(())
}

fn verify_relative_symlink_stays_inside(entry_rel: &Path, link_target: &Path) -> AppResult<()> {
    let mut depth: isize = entry_rel
        .parent()
        .map(|p| {
            p.components()
                .filter(|c| matches!(c, Component::Normal(_)))
                .count() as isize
        })
        .unwrap_or(0);
    for comp in link_target.components() {
        match comp {
            Component::Prefix(_) | Component::RootDir => {
                return Err(AppError::validation(format!(
                    "Unsafe absolute symlink target in Piper archive: {}",
                    link_target.display()
                )));
            }
            Component::CurDir => {}
            Component::Normal(_) => depth += 1,
            Component::ParentDir => {
                depth -= 1;
                if depth < 0 {
                    return Err(AppError::validation(format!(
                        "Symlink target escapes archive root: {}",
                        link_target.display()
                    )));
                }
            }
        }
    }
    Ok(())
}

fn extract_piper_archive(archive_path: &Path, tts_dir: &Path, is_zip: bool) -> AppResult<()> {
    const MAX_EXTRACT_BYTES: u64 = 512 * 1024 * 1024;
    let mut total_extracted: u64 = 0;

    if is_zip {
        use std::io::Read;
        let file = std::fs::File::open(archive_path)?;
        let mut archive = zip::ZipArchive::new(file)
            .map_err(|e| AppError::io(format!("Invalid Piper zip archive: {e}")))?;
        for i in 0..archive.len() {
            let entry = archive
                .by_index(i)
                .map_err(|e| AppError::io(format!("Zip entry read failed: {e}")))?;
            let Some(enclosed) = entry.enclosed_name() else {
                continue;
            };
            let out_path = tts_dir.join(enclosed);
            if entry.is_dir() {
                std::fs::create_dir_all(&out_path)?;
            } else {
                if let Some(parent) = out_path.parent() {
                    std::fs::create_dir_all(parent)?;
                }
                let remaining = MAX_EXTRACT_BYTES.saturating_sub(total_extracted);
                let mut out_file = std::fs::File::create(&out_path)?;
                let mut limited = entry.take(remaining.saturating_add(1));
                let copied = std::io::copy(&mut limited, &mut out_file)?;
                total_extracted = total_extracted.saturating_add(copied);
                if total_extracted > MAX_EXTRACT_BYTES {
                    return Err(AppError::validation(
                        "Piper zip archive exceeds 512 MB uncompressed size limit.",
                    ));
                }
            }
        }
    } else {
        let file = std::fs::File::open(archive_path)?;
        let gz = flate2::read::GzDecoder::new(file);
        let mut archive = tar::Archive::new(gz);
        for entry in archive
            .entries()
            .map_err(|e| AppError::io(format!("Invalid Piper tar.gz archive: {e}")))?
        {
            let mut entry = entry.map_err(|e| AppError::io(format!("Tar read failed: {e}")))?;
            let rel = entry
                .path()
                .map_err(|e| AppError::io(format!("Tar path invalid: {e}")))?
                .into_owned();
            validate_safe_rel_path(&rel)?;

            let etype = entry.header().entry_type();
            if etype.is_hard_link() {
                return Err(AppError::validation(format!(
                    "Unsafe hardlink entry rejected in Piper archive: {}",
                    rel.display()
                )));
            }
            if etype.is_symlink() {
                let target = entry
                    .link_name()
                    .map_err(|e| AppError::io(format!("Invalid tar symlink target: {e}")))?
                    .ok_or_else(|| {
                        AppError::validation("Tar symlink entry missing target path.")
                    })?;
                verify_relative_symlink_stays_inside(&rel, &target)?;
            }
            let entry_size = entry.header().size().unwrap_or(0);
            total_extracted = total_extracted.saturating_add(entry_size);
            if total_extracted > MAX_EXTRACT_BYTES {
                return Err(AppError::validation(
                    "Piper tar archive exceeds 512 MB uncompressed size limit.",
                ));
            }

            let out_path = tts_dir.join(&rel);
            if let Some(parent) = out_path.parent() {
                std::fs::create_dir_all(parent)?;
            }
            entry
                .unpack_in(tts_dir)
                .map_err(|e| AppError::io(format!("Failed to unpack {}: {e}", rel.display())))?;
        }

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let bin = piper_binary_path(tts_dir);
            if bin.is_file() {
                if let Ok(meta) = std::fs::metadata(&bin) {
                    let mut perms = meta.permissions();
                    perms.set_mode(perms.mode() | 0o755);
                    let _ = std::fs::set_permissions(&bin, perms);
                }
            }
        }
    }
    Ok(())
}

/// Downloads the local Piper neural TTS runtime (once per machine) plus the selected male voice model.
pub async fn download_tts_voice<F>(
    tts_dir: &Path,
    voice_id: &str,
    mut on_progress: F,
    cancel: watch::Receiver<bool>,
) -> AppResult<PathBuf>
where
    F: FnMut(VoiceModelProgressEvent) + Send,
{
    let spec = TTS_VOICES
        .iter()
        .find(|v| v.id == voice_id)
        .ok_or_else(|| AppError::validation(format!("Unknown TTS voice '{voice_id}'.")))?;

    let voices_dir = tts_dir.join("voices");
    tokio::fs::create_dir_all(&voices_dir).await.map_err(|e| {
        AppError::io(format!(
            "Failed to create TTS voices directory '{}': {e}",
            voices_dir.display()
        ))
    })?;

    let http = reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(20))
        .read_timeout(Duration::from_secs(60))
        .build()
        .map_err(|e| AppError::network(e.to_string()))?;

    let bin_path = piper_binary_path(tts_dir);
    if !bin_path.is_file() {
        let (engine_url, is_zip) = piper_engine_url().ok_or_else(|| {
            AppError::internal(
                "Prebuilt Piper neural TTS binary is not available for this CPU/OS; using system male voice.",
            )
        })?;
        let archive_path = tts_dir.join(format!(
            "piper_engine.{}.{}",
            uuid::Uuid::new_v4(),
            if is_zip { "zip" } else { "tar.gz" }
        ));

        download_atomic_file(
            &http,
            engine_url,
            &archive_path,
            voice_id,
            "Downloading neural voice engine (Piper)...",
            Some(25_000_000),
            5_000_000,
            &mut on_progress,
            &cancel,
        )
        .await?;

        on_progress(VoiceModelProgressEvent {
            model_id: voice_id.to_string(),
            downloaded_bytes: 0,
            total_bytes: None,
            status: "Extracting neural voice engine...".into(),
        });

        let arch_c = archive_path.clone();
        let dir_c = tts_dir.to_path_buf();
        let extract_res =
            tokio::task::spawn_blocking(move || extract_piper_archive(&arch_c, &dir_c, is_zip))
                .await
                .map_err(|e| AppError::internal(e.to_string()))?;
        let _ = tokio::fs::remove_file(&archive_path).await;
        extract_res?;

        if !bin_path.is_file() {
            return Err(AppError::internal(
                "Piper binary missing after archive extraction.",
            ));
        }
    }

    let (onnx_path, json_path) = voice_paths(tts_dir, voice_id);
    if !json_path.is_file() {
        download_atomic_file(
            &http,
            spec.json_url,
            &json_path,
            voice_id,
            "Downloading voice configuration...",
            Some(5_000),
            100,
            &mut on_progress,
            &cancel,
        )
        .await?;
    }

    if !onnx_path.is_file() {
        let dl_label = format!("Downloading {}...", spec.label);
        download_atomic_file(
            &http,
            spec.onnx_url,
            &onnx_path,
            voice_id,
            &dl_label,
            Some(spec.approx_size_bytes),
            1_000_000,
            &mut on_progress,
            &cancel,
        )
        .await?;
    }

    on_progress(VoiceModelProgressEvent {
        model_id: voice_id.to_string(),
        downloaded_bytes: spec.approx_size_bytes,
        total_bytes: Some(spec.approx_size_bytes),
        status: "ready".into(),
    });
    Ok(onnx_path)
}

/// Strips markdown code blocks, links, and formatting syntax into clean spoken prose.
pub fn sanitize_for_speech(markdown: &str) -> String {
    let mut out = String::with_capacity(markdown.len());
    let mut in_fence = false;

    for line in markdown.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with("```") {
            if !in_fence {
                out.push_str(" Code block omitted. ");
            }
            in_fence = !in_fence;
            continue;
        }
        if in_fence {
            continue;
        }
        if trimmed.starts_with('|') && trimmed.ends_with('|') {
            continue;
        }

        // Convert markdown links [label](url) -> label
        let mut s = line.to_string();
        while let Some(open) = s.find('[') {
            if let Some(mid) = s[open..].find("](") {
                let mid_abs = open + mid;
                if let Some(close) = s[mid_abs..].find(')') {
                    let close_abs = mid_abs + close;
                    let label = s[open + 1..mid_abs].to_string();
                    s.replace_range(open..=close_abs, &label);
                    continue;
                }
            }
            break;
        }

        let clean: String = s
            .chars()
            .filter(|&c| !matches!(c, '`' | '*' | '#' | '>' | '_'))
            .collect();
        if !clean.trim().is_empty() {
            out.push_str(clean.trim());
            out.push(' ');
        }
    }

    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Phase-continuous linear resampler so streamed Piper stdout chunks play smoothly with zero clicks.
pub struct StreamingLinearResampler {
    src_rate: u32,
    dst_rate: u32,
    phase: f64,
    prev_sample: Option<f32>,
}

impl StreamingLinearResampler {
    pub fn new(src_rate: u32, dst_rate: u32) -> Self {
        Self {
            src_rate: src_rate.max(1),
            dst_rate: dst_rate.max(1),
            phase: 0.0,
            prev_sample: None,
        }
    }

    pub fn push(&mut self, samples: &[f32]) -> Vec<f32> {
        if samples.is_empty() {
            return Vec::new();
        }
        if self.src_rate == self.dst_rate {
            self.prev_sample = samples.last().copied();
            return samples.to_vec();
        }

        let step = self.src_rate as f64 / self.dst_rate as f64;
        let est_out =
            ((samples.len() as f64) * (self.dst_rate as f64) / (self.src_rate as f64)).ceil()
                as usize
                + 2;
        let mut out = Vec::with_capacity(est_out);

        let mut buf: Vec<f32> = Vec::with_capacity(samples.len() + 1);
        let offset = if let Some(prev) = self.prev_sample {
            buf.push(prev);
            1.0
        } else {
            0.0
        };
        buf.extend_from_slice(samples);

        let mut pos = self.phase + offset;
        let max_pos = (buf.len() - 1) as f64;
        while pos < max_pos {
            let idx = pos.floor() as usize;
            let frac = (pos - idx as f64) as f32;
            let s0 = buf[idx];
            let s1 = buf[idx + 1];
            out.push(s0 * (1.0 - frac) + s1 * frac);
            pos += step;
        }

        // Preserve fractional offset relative to the last sample of this chunk so the next
        // chunk picks up seamlessly at `prev_sample = samples.last()` with phase in [0, step).
        self.phase = pos - (buf.len() - 1) as f64;
        self.prev_sample = samples.last().copied();
        out
    }
}

/// Linearly resamples mono `f32` PCM from `src_rate` to `dst_rate`.
pub fn resample_mono_linear(samples: &[f32], src_rate: u32, dst_rate: u32) -> Vec<f32> {
    if samples.is_empty() || src_rate == 0 || dst_rate == 0 {
        return Vec::new();
    }
    if src_rate == dst_rate {
        return samples.to_vec();
    }
    let out_len = ((samples.len() as f64) * (dst_rate as f64) / (src_rate as f64)).ceil() as usize;
    let mut out = Vec::with_capacity(out_len.max(1));
    let ratio = src_rate as f64 / dst_rate as f64;
    for i in 0..out_len.max(1) {
        let pos = (i as f64) * ratio;
        let idx = pos.floor() as usize;
        let frac = (pos - idx as f64) as f32;
        if idx + 1 < samples.len() {
            out.push(samples[idx] * (1.0 - frac) + samples[idx + 1] * frac);
        } else if idx < samples.len() {
            out.push(samples[idx]);
        }
    }
    out
}

fn read_piper_sample_rate(json_path: &Path) -> u32 {
    std::fs::read_to_string(json_path)
        .ok()
        .and_then(|s| serde_json::from_str::<serde_json::Value>(&s).ok())
        .and_then(|v| v.get("audio")?.get("sample_rate")?.as_u64())
        .map(|r| r as u32)
        .filter(|&r| (8000..=96000).contains(&r))
        .unwrap_or(22_050)
}

#[derive(Default)]
struct ActivePlayback {
    child: Option<Child>,
    cancel: Option<Arc<AtomicBool>>,
}

struct SpeakerGuard<'a>(&'a AtomicUsize);

impl<'a> SpeakerGuard<'a> {
    fn enter(counter: &'a AtomicUsize) -> Self {
        counter.fetch_add(1, Ordering::SeqCst);
        Self(counter)
    }
}

impl Drop for SpeakerGuard<'_> {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

pub(crate) struct PlaybackSlot<'a> {
    synth: &'a SpeechSynthesizer,
    pub(crate) cancel: Arc<AtomicBool>,
    _lock: MutexGuard<'a, ()>,
}

impl Drop for PlaybackSlot<'_> {
    fn drop(&mut self) {
        if let Ok(mut guard) = self.synth.state.lock() {
            if let Some(mut c) = guard.child.take() {
                if self.cancel.load(Ordering::SeqCst) {
                    let _ = c.kill();
                }
                let _ = c.wait();
            }
            if guard
                .cancel
                .as_ref()
                .is_some_and(|c| Arc::ptr_eq(c, &self.cancel))
            {
                guard.cancel = None;
            }
        }
    }
}

pub struct SpeechSynthesizer {
    tts_dir: Option<PathBuf>,
    voice_id: Mutex<String>,
    playback_lock: Mutex<()>,
    state: Mutex<ActivePlayback>,
    generation: AtomicU64,
    active_speakers: AtomicUsize,
    last_interrupted: AtomicBool,
}

impl Default for SpeechSynthesizer {
    fn default() -> Self {
        Self::new()
    }
}

impl SpeechSynthesizer {
    pub fn new() -> Self {
        Self {
            tts_dir: None,
            voice_id: Mutex::new(DEFAULT_TTS_VOICE.to_string()),
            playback_lock: Mutex::new(()),
            state: Mutex::new(ActivePlayback::default()),
            generation: AtomicU64::new(0),
            active_speakers: AtomicUsize::new(0),
            last_interrupted: AtomicBool::new(false),
        }
    }

    pub fn with_tts_dir(tts_dir: PathBuf) -> Self {
        Self {
            tts_dir: Some(tts_dir),
            voice_id: Mutex::new(DEFAULT_TTS_VOICE.to_string()),
            playback_lock: Mutex::new(()),
            state: Mutex::new(ActivePlayback::default()),
            generation: AtomicU64::new(0),
            active_speakers: AtomicUsize::new(0),
            last_interrupted: AtomicBool::new(false),
        }
    }

    pub fn set_voice(&self, voice_id: &str) {
        if voice_id.trim().is_empty() {
            return;
        }
        if let Ok(mut guard) = self.voice_id.lock() {
            *guard = voice_id.trim().to_string();
        }
    }

    pub fn was_interrupted(&self) -> bool {
        self.last_interrupted.load(Ordering::SeqCst)
    }

    pub fn is_speaking(&self) -> bool {
        self.active_speakers.load(Ordering::SeqCst) > 0
    }

    fn cancel_active_playback(&self) {
        let mut child_to_kill = None;
        if let Ok(mut guard) = self.state.lock() {
            if let Some(cancel) = guard.cancel.as_ref() {
                cancel.store(true, Ordering::SeqCst);
            }
            child_to_kill = guard.child.take();
        }
        if let Some(mut child) = child_to_kill {
            let _ = child.kill();
            let _ = child.wait();
        }
    }

    pub fn stop(&self) {
        self.generation.fetch_add(1, Ordering::SeqCst);
        self.last_interrupted.store(true, Ordering::SeqCst);
        self.cancel_active_playback();
    }

    pub(crate) fn acquire_playback_slot(&self) -> AppResult<Option<PlaybackSlot<'_>>> {
        let my_gen = self.generation.fetch_add(1, Ordering::SeqCst) + 1;
        self.cancel_active_playback();

        let playback_guard = self
            .playback_lock
            .lock()
            .map_err(|_| AppError::internal("TTS playback lock poisoned"))?;

        let my_cancel = {
            let mut state_guard = self
                .state
                .lock()
                .map_err(|_| AppError::internal("TTS state lock poisoned"))?;
            if self.generation.load(Ordering::SeqCst) != my_gen {
                return Ok(None);
            }
            self.last_interrupted.store(false, Ordering::SeqCst);
            let cancel = Arc::new(AtomicBool::new(false));
            state_guard.cancel = Some(cancel.clone());
            cancel
        };

        Ok(Some(PlaybackSlot {
            synth: self,
            cancel: my_cancel,
            _lock: playback_guard,
        }))
    }

    fn register_child(&self, mut child: Child, cancel: &Arc<AtomicBool>) -> AppResult<bool> {
        let mut guard = self
            .state
            .lock()
            .map_err(|_| AppError::internal("TTS lock poisoned"))?;
        if cancel.load(Ordering::SeqCst) {
            drop(guard);
            let _ = child.kill();
            let _ = child.wait();
            return Ok(false);
        }
        guard.child = Some(child);
        Ok(true)
    }

    fn resolve_piper_paths(&self) -> Option<(PathBuf, PathBuf, PathBuf)> {
        let dir = self.tts_dir.as_ref()?;
        let bin = piper_binary_path(dir);
        if !bin.is_file() {
            return None;
        }
        let preferred = self
            .voice_id
            .lock()
            .map(|g| g.clone())
            .unwrap_or_else(|_| DEFAULT_TTS_VOICE.to_string());
        let (onnx, json) = voice_paths(dir, &preferred);
        if onnx.is_file() && json.is_file() {
            return Some((bin, onnx, json));
        }
        for spec in TTS_VOICES {
            let (alt_onnx, alt_json) = voice_paths(dir, spec.id);
            if alt_onnx.is_file() && alt_json.is_file() {
                return Some((bin, alt_onnx, alt_json));
            }
        }
        None
    }

    fn speak_with_piper_blocking(
        &self,
        bin: &Path,
        onnx: &Path,
        json: &Path,
        clean: &str,
        cancel: &Arc<AtomicBool>,
    ) -> AppResult<()> {
        use std::io::Write;

        let src_rate = read_piper_sample_rate(json);
        let piper_dir = bin.parent().unwrap_or_else(|| Path::new("."));

        let mut cmd = Command::new(bin);
        cmd.args([
            "--model",
            onnx.to_str().unwrap_or_default(),
            "--config",
            json.to_str().unwrap_or_default(),
            "--output_raw",
            "--sentence_silence",
            "0.28",
            "--length_scale",
            "1.0",
            "--noise_scale",
            "0.667",
            "--noise_w",
            "0.8",
        ])
        .current_dir(piper_dir)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());

        #[cfg(target_os = "linux")]
        {
            let prev = std::env::var("LD_LIBRARY_PATH").unwrap_or_default();
            let joined = if prev.is_empty() {
                piper_dir.display().to_string()
            } else {
                format!("{}:{prev}", piper_dir.display())
            };
            cmd.env("LD_LIBRARY_PATH", joined);
        }

        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(0x08000000);
        }

        let mut child = cmd
            .spawn()
            .map_err(|e| AppError::io(format!("Failed to launch Piper TTS: {e}")))?;

        let mut stdin = child
            .stdin
            .take()
            .ok_or_else(|| AppError::io("Piper stdin unavailable"))?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| AppError::io("Piper stdout unavailable"))?;

        if !self.register_child(child, cancel)? {
            return Ok(());
        }

        let input_text = format!("{clean}\n");
        std::thread::spawn(move || {
            let _ = stdin.write_all(input_text.as_bytes());
            let _ = stdin.flush();
        });

        let play_res = play_pcm_stream_via_cpal(stdout, src_rate, cancel);

        let mut child_to_finish = None;
        if let Ok(mut guard) = self.state.lock() {
            child_to_finish = guard.child.take();
        }
        if let Some(mut c) = child_to_finish {
            if cancel.load(Ordering::SeqCst) {
                let _ = c.kill();
            }
            let _ = c.wait();
        }

        play_res
    }

    /// Speaks `text` synchronously (blocks until finished, interrupted via `stop()`, or superseded).
    pub fn speak_blocking(&self, text: &str) -> AppResult<()> {
        let clean = sanitize_for_speech(text);
        if clean.is_empty() {
            return Ok(());
        }

        let _speaker_guard = SpeakerGuard::enter(&self.active_speakers);
        let Some(slot) = self.acquire_playback_slot()? else {
            return Ok(());
        };
        let cancel = slot.cancel.clone();

        if let Some((bin, onnx, json)) = self.resolve_piper_paths() {
            match self.speak_with_piper_blocking(&bin, &onnx, &json, &clean, &cancel) {
                Ok(()) => return Ok(()),
                Err(err) => {
                    if cancel.load(Ordering::SeqCst) {
                        return Ok(());
                    }
                    tracing::warn!(error = %err.message, "Piper neural TTS failed; falling back to system male voice");
                }
            }
        }

        if cancel.load(Ordering::SeqCst) {
            return Ok(());
        }

        #[cfg(windows)]
        {
            use std::io::Write;
            use std::os::windows::process::CommandExt;
            let script = r#"
Add-Type -AssemblyName System.Speech
$synth = New-Object System.Speech.Synthesis.SpeechSynthesizer
$voice = $synth.GetInstalledVoices() | Where-Object { $_.VoiceInfo.Gender -eq 'Male' } | Select-Object -First 1
if ($voice) { $synth.SelectVoice($voice.VoiceInfo.Name) }
$synth.Rate = 0
$text = [Console]::In.ReadToEnd()
if ($text.Trim().Length -gt 0) { $synth.Speak($text) }
"#;
            let mut cmd = Command::new("powershell");
            cmd.args(["-NoProfile", "-Command", script])
                .stdin(Stdio::piped())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .creation_flags(0x08000000);
            let mut child = cmd
                .spawn()
                .map_err(|e| AppError::io(format!("Failed to start Windows TTS: {e}")))?;
            if let Some(mut stdin) = child.stdin.take() {
                let _ = stdin.write_all(clean.as_bytes());
            }
            if !self.register_child(child, &cancel)? {
                return Ok(());
            }
        }

        #[cfg(target_os = "linux")]
        {
            let child = spawn_linux_tts(&clean)?;
            if !self.register_child(child, &cancel)? {
                return Ok(());
            }
        }

        #[cfg(target_os = "macos")]
        {
            let child = Command::new("say")
                .args(["-v", "Daniel", &clean])
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .or_else(|_| {
                    Command::new("say")
                        .arg(&clean)
                        .stdin(Stdio::null())
                        .stdout(Stdio::null())
                        .stderr(Stdio::null())
                        .spawn()
                })
                .map_err(|e| AppError::io(format!("Failed to start macOS TTS: {e}")))?;
            if !self.register_child(child, &cancel)? {
                return Ok(());
            }
        }

        // Poll wait so `stop()` or superseding speech can interrupt cleanly without holding the mutex across wait()
        loop {
            if cancel.load(Ordering::SeqCst) {
                self.cancel_active_playback();
                break;
            }
            let done = {
                let mut guard = self
                    .state
                    .lock()
                    .map_err(|_| AppError::internal("TTS lock poisoned"))?;
                match guard.child.as_mut() {
                    None => true,
                    Some(child) => match child.try_wait() {
                        Ok(Some(_)) | Err(_) => {
                            guard.child = None;
                            true
                        }
                        Ok(None) => false,
                    },
                }
            };
            if done {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }

        Ok(())
    }
}

fn play_pcm_stream_via_cpal<R: Read + Send + 'static>(
    mut stdout: R,
    src_rate: u32,
    interrupt: &Arc<AtomicBool>,
) -> AppResult<()> {
    use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
    use cpal::SampleFormat;

    let host = cpal::default_host();
    let device = host
        .default_output_device()
        .ok_or_else(|| AppError::not_found("No audio output device found."))?;
    let supported = device
        .default_output_config()
        .map_err(|e| AppError::io(format!("Failed to read audio output config: {e}")))?;

    let sample_format = supported.sample_format();
    let dst_rate = supported.sample_rate().0;
    let channels = supported.channels() as usize;

    let queue: Arc<Mutex<VecDeque<f32>>> = Arc::new(Mutex::new(VecDeque::with_capacity(
        dst_rate as usize * 2,
    )));
    let producer_done = Arc::new(AtomicBool::new(false));
    let queue_w = queue.clone();
    let done_w = producer_done.clone();
    let int_w = interrupt.clone();

    let stream = match sample_format {
        SampleFormat::F32 => {
            let q = queue.clone();
            let int_c = interrupt.clone();
            device.build_output_stream(
                &supported.into(),
                move |data: &mut [f32], _| {
                    let muted = int_c.load(Ordering::SeqCst);
                    let mut guard = q.lock().ok();
                    for frame in data.chunks_mut(channels) {
                        let s = if muted {
                            0.0
                        } else {
                            guard.as_mut().and_then(|g| g.pop_front()).unwrap_or(0.0)
                        };
                        for ch in frame {
                            *ch = s;
                        }
                    }
                },
                |_| {},
                None,
            )
        }
        SampleFormat::I16 => {
            let q = queue.clone();
            let int_c = interrupt.clone();
            device.build_output_stream(
                &supported.into(),
                move |data: &mut [i16], _| {
                    let muted = int_c.load(Ordering::SeqCst);
                    let mut guard = q.lock().ok();
                    for frame in data.chunks_mut(channels) {
                        let s = if muted {
                            0.0
                        } else {
                            guard.as_mut().and_then(|g| g.pop_front()).unwrap_or(0.0)
                        };
                        let v = (s.clamp(-1.0, 1.0) * i16::MAX as f32) as i16;
                        for ch in frame {
                            *ch = v;
                        }
                    }
                },
                |_| {},
                None,
            )
        }
        SampleFormat::U16 => {
            let q = queue.clone();
            let int_c = interrupt.clone();
            device.build_output_stream(
                &supported.into(),
                move |data: &mut [u16], _| {
                    let muted = int_c.load(Ordering::SeqCst);
                    let mut guard = q.lock().ok();
                    for frame in data.chunks_mut(channels) {
                        let s = if muted {
                            0.0
                        } else {
                            guard.as_mut().and_then(|g| g.pop_front()).unwrap_or(0.0)
                        };
                        let v = ((s.clamp(-1.0, 1.0) * 0.5 + 0.5) * u16::MAX as f32) as u16;
                        for ch in frame {
                            *ch = v;
                        }
                    }
                },
                |_| {},
                None,
            )
        }
        other => {
            return Err(AppError::io(format!(
                "Unsupported output sample format: {other:?}"
            )));
        }
    }
    .map_err(|e| AppError::io(format!("Failed to open audio output stream: {e}")))?;

    stream
        .play()
        .map_err(|e| AppError::io(format!("Failed to play audio output stream: {e}")))?;

    let reader_handle = std::thread::spawn(move || {
        let mut buf = [0u8; 4096];
        let mut leftover: Option<u8> = None;
        let mut resampler = StreamingLinearResampler::new(src_rate, dst_rate);
        let max_buffered = (dst_rate as usize).saturating_mul(2);

        loop {
            if int_w.load(Ordering::SeqCst) {
                break;
            }
            match stdout.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => {
                    let mut mono = Vec::with_capacity(n / 2 + 1);
                    let mut start = 0;
                    if let Some(prev) = leftover.take() {
                        let s = i16::from_le_bytes([prev, buf[0]]) as f32 / 32768.0;
                        mono.push(s);
                        start = 1;
                    }
                    let slice = &buf[start..n];
                    let mut chunks = slice.chunks_exact(2);
                    for c in &mut chunks {
                        let s = i16::from_le_bytes([c[0], c[1]]) as f32 / 32768.0;
                        mono.push(s);
                    }
                    if let Some(&rem) = chunks.remainder().first() {
                        leftover = Some(rem);
                    }

                    let resampled = resampler.push(&mono);
                    while !int_w.load(Ordering::SeqCst) {
                        let len = queue_w.lock().map(|g| g.len()).unwrap_or(0);
                        if len < max_buffered {
                            break;
                        }
                        std::thread::sleep(std::time::Duration::from_millis(10));
                    }
                    if !int_w.load(Ordering::SeqCst) {
                        if let Ok(mut g) = queue_w.lock() {
                            g.extend(resampled);
                        }
                    }
                }
                Err(_) => break,
            }
        }
        done_w.store(true, Ordering::SeqCst);
    });

    while !interrupt.load(Ordering::SeqCst) {
        let empty = queue.lock().map(|g| g.is_empty()).unwrap_or(true);
        if producer_done.load(Ordering::SeqCst) && empty {
            std::thread::sleep(std::time::Duration::from_millis(80));
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }

    let _ = reader_handle.join();
    drop(stream);
    Ok(())
}

#[cfg(target_os = "linux")]
fn spawn_linux_tts(clean: &str) -> AppResult<Child> {
    // Prefer male US espeak voice (softer, deeper than default), then spd-say male1
    for (bin, args) in [
        ("espeak-ng", vec!["-v", "en-us+m3", "-s", "155", "-p", "40", clean]),
        ("espeak", vec!["-v", "en-us+m3", "-s", "155", "-p", "40", clean]),
        ("spd-say", vec!["--voice-type", "male1", "--wait", clean]),
    ] {
        if let Ok(child) = Command::new(bin)
            .args(&args)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
        {
            return Ok(child);
        }
    }
    Err(AppError::not_found(
        "No Linux TTS engine found (tried espeak-ng, espeak, spd-say).",
    ))
}

/// Plays a gentle two-tone chime via `cpal` default output device when the wake word triggers.
pub fn play_wake_chime() {
    std::thread::spawn(|| {
        let _ = play_chime_inner();
    });
}

fn play_chime_inner() -> Result<(), Box<dyn std::error::Error>> {
    use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
    let host = cpal::default_host();
    let device = host.default_output_device().ok_or("no output device")?;
    let config = device.default_output_config()?;
    let sr = config.sample_rate().0 as f32;
    let channels = config.channels() as usize;
    let total_samples = (sr * 0.22) as usize;
    let mut idx = 0usize;

    let stream = device.build_output_stream(
        &config.into(),
        move |data: &mut [f32], _| {
            for frame in data.chunks_mut(channels) {
                let sample = if idx < total_samples {
                    let t = idx as f32 / sr;
                    let freq = if t < 0.09 { 587.33 } else { 880.0 };
                    let env = (1.0 - (idx as f32 / total_samples as f32)).min(1.0);
                    (2.0 * std::f32::consts::PI * freq * t).sin() * 0.14 * env
                } else {
                    0.0
                };
                idx += 1;
                for ch in frame {
                    *ch = sample;
                }
            }
        },
        |_| {},
        None,
    )?;
    stream.play()?;
    std::thread::sleep(std::time::Duration::from_millis(240));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sanitizes_markdown_for_speech() {
        let md = "## Schedule\nYou have **Team Sync** at [Calendar](https://example.com).\n```js\nconsole.log(1);\n```\nDone!";
        let spoken = sanitize_for_speech(md);
        assert_eq!(
            spoken,
            "Schedule You have Team Sync at Calendar. Code block omitted. Done!"
        );
    }

    #[test]
    fn tts_voice_catalog_lists_male_voices() {
        let dir = std::env::temp_dir().join(format!("igris_tts_cat_{}", uuid::Uuid::new_v4()));
        let voices = tts_voice_catalog(&dir);
        assert_eq!(voices.len(), 3);
        assert!(voices.iter().all(|v| v.gender == "male"));
        assert!(voices.iter().any(|v| v.id == DEFAULT_TTS_VOICE));
        assert!(voices.iter().all(|v| !v.installed && !v.engine_installed));
    }

    #[test]
    fn resamples_pcm_linearly() {
        let input: Vec<f32> = (0..220).map(|i| (i as f32) / 220.0).collect();
        let out = resample_mono_linear(&input, 22_050, 44_100);
        assert_eq!(out.len(), 440);
        assert!((out[0] - 0.0).abs() < 1e-4);
        let same = resample_mono_linear(&input, 22_050, 22_050);
        assert_eq!(same.len(), input.len());
    }

    #[test]
    fn streaming_resampler_has_no_chunk_boundary_discontinuity() {
        // Linear ramp streamed in odd-sized chunks must stay strictly monotonic & continuous
        let ramp: Vec<f32> = (0..300).map(|i| i as f32 / 300.0).collect();
        let mut r = StreamingLinearResampler::new(22_050, 48_000);
        let mut streamed = Vec::new();
        for chunk in ramp.chunks(37) {
            streamed.extend(r.push(chunk));
        }
        assert!(streamed.len() > 600);
        for w in streamed.windows(2) {
            let diff = w[1] - w[0];
            assert!(
                diff >= -1e-6 && diff < 0.005,
                "discontinuity between {} and {} (diff={})",
                w[0],
                w[1],
                diff
            );
        }
    }

    #[tokio::test]
    #[ignore = "downloads Piper runtime + en_US-ryan-high (~145MB) and synthesizes male PCM"]
    async fn live_piper_downloads_and_synthesizes_male_voice() {
        use std::io::Write;
        let tts_dir = std::env::temp_dir().join("igris_piper_live_test");
        let _ = std::fs::remove_dir_all(tts_dir.join("voices"));
        let (_tx, rx) = watch::channel(false);
        let onnx_path = download_tts_voice(&tts_dir, DEFAULT_TTS_VOICE, |_| {}, rx)
            .await
            .expect("download piper + ryan male voice");
        assert!(onnx_path.is_file());
        let json_path = onnx_path.with_extension("onnx.json");
        assert!(json_path.is_file());

        let bin = piper_binary_path(&tts_dir);
        assert!(bin.is_file());
        let piper_dir = bin.parent().unwrap();

        let mut cmd = Command::new(&bin);
        cmd.args([
            "--model",
            onnx_path.to_str().unwrap(),
            "--config",
            json_path.to_str().unwrap(),
            "--output_raw",
            "--sentence_silence",
            "0.22",
        ])
        .current_dir(piper_dir)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());

        #[cfg(target_os = "linux")]
        cmd.env("LD_LIBRARY_PATH", piper_dir);

        let mut child = cmd.spawn().expect("spawn piper");
        child
            .stdin
            .take()
            .unwrap()
            .write_all(b"Hello, I am Igris, your local desktop assistant.\n")
            .unwrap();
        let output = child.wait_with_output().expect("piper wait output");
        assert!(output.status.success());
        assert!(
            output.stdout.len() > 20_000,
            "expected > 20KB raw PCM, got {} bytes",
            output.stdout.len()
        );
        let has_signal = output
            .stdout
            .chunks_exact(2)
            .any(|c| i16::from_le_bytes([c[0], c[1]]).abs() > 200);
        assert!(has_signal, "expected non-silent male PCM output from Piper");
    }

    #[tokio::test]
    async fn concurrent_tts_atomic_downloads_succeed_without_race() {
        let dir = std::env::temp_dir().join(format!("igris_tts_concurrent_{}", uuid::Uuid::new_v4()));
        let dest_path = dir.join("voices").join("en_US-ryan-high.onnx.json");
        let payload = br#"{"audio":{"sample_rate":22050}}"#.repeat(32);

        let server = tiny_http::Server::http("127.0.0.1:0").expect("bind test server");
        let addr = server.server_addr().to_ip().expect("ip addr");
        let url = format!("http://{addr}/en_US-ryan-high.onnx.json");

        let payload_srv = payload.clone();
        let handle = std::thread::spawn(move || {
            for _ in 0..2 {
                if let Ok(req) = server.recv() {
                    let resp = tiny_http::Response::from_data(payload_srv.clone());
                    let _ = req.respond(resp);
                }
            }
        });

        let http = reqwest::Client::builder().build().expect("http client");
        let (_tx1, rx1) = watch::channel(false);
        let (_tx2, rx2) = watch::channel(false);
        let mut cb1 = |_| {};
        let mut cb2 = |_| {};

        let (r1, r2) = tokio::join!(
            download_atomic_file(
                &http,
                &url,
                &dest_path,
                "en_US-ryan-high",
                "Downloading voice config...",
                Some(payload.len() as u64),
                64,
                &mut cb1,
                &rx1,
            ),
            download_atomic_file(
                &http,
                &url,
                &dest_path,
                "en_US-ryan-high",
                "Downloading voice config...",
                Some(payload.len() as u64),
                64,
                &mut cb2,
                &rx2,
            ),
        );

        assert_eq!(r1.expect("first atomic download"), payload.len() as u64);
        assert_eq!(r2.expect("second atomic download"), payload.len() as u64);
        assert_eq!(std::fs::read(&dest_path).expect("read dest"), payload);
        let leftover_parts = std::fs::read_dir(dest_path.parent().unwrap())
            .expect("read dir")
            .filter_map(|e| e.ok())
            .filter(|e| {
                e.file_name()
                    .to_str()
                    .is_some_and(|n| n.ends_with(".part"))
            })
            .count();
        assert_eq!(leftover_parts, 0);

        let _ = handle.join();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn playback_slots_serialize_and_supersede_older_utterances() {
        let synth = Arc::new(SpeechSynthesizer::new());
        let active_count = Arc::new(AtomicUsize::new(0));
        let max_concurrent = Arc::new(AtomicUsize::new(0));

        // Utterance 1 acquires slot inside t1 and holds it until utterance 2 cancels it.
        let (entered1_tx, entered1_rx) = std::sync::mpsc::channel::<()>();
        let (release1_tx, release1_rx) = std::sync::mpsc::channel::<()>();

        let s1 = synth.clone();
        let ac1 = active_count.clone();
        let mc1 = max_concurrent.clone();
        let t1 = std::thread::spawn(move || {
            let slot1 = s1
                .acquire_playback_slot()
                .expect("slot1 ok")
                .expect("slot1 active");
            let cancel1 = slot1.cancel.clone();
            let cur = ac1.fetch_add(1, Ordering::SeqCst) + 1;
            mc1.fetch_max(cur, Ordering::SeqCst);
            let _ = entered1_tx.send(());
            while !cancel1.load(Ordering::SeqCst) {
                std::thread::sleep(Duration::from_millis(5));
            }
            let _ = release1_rx.recv();
            ac1.fetch_sub(1, Ordering::SeqCst);
            drop(slot1);
        });

        entered1_rx.recv().expect("t1 entered");

        // Utterance 2 requests a slot: it must immediately flip cancel1=true while waiting on playback_lock.
        let s2 = synth.clone();
        let ac2 = active_count.clone();
        let mc2 = max_concurrent.clone();
        let (waiting2_tx, waiting2_rx) = std::sync::mpsc::channel::<()>();
        let (slot2_res_tx, slot2_res_rx) = std::sync::mpsc::channel::<bool>();
        let t2 = std::thread::spawn(move || {
            let _ = waiting2_tx.send(());
            let slot2 = s2.acquire_playback_slot().expect("slot2 ok");
            if let Some(slot) = slot2 {
                let cur = ac2.fetch_add(1, Ordering::SeqCst) + 1;
                mc2.fetch_max(cur, Ordering::SeqCst);
                ac2.fetch_sub(1, Ordering::SeqCst);
                drop(slot);
                let _ = slot2_res_tx.send(true);
            } else {
                let _ = slot2_res_tx.send(false);
            }
        });

        waiting2_rx.recv().expect("t2 waiting");
        // Wait briefly for t2 to bump generation and trigger cancel1, then launch t3 while slot1 is still held.
        for _ in 0..50 {
            if synth.generation.load(Ordering::SeqCst) >= 2 {
                break;
            }
            std::thread::sleep(Duration::from_millis(5));
        }

        let s3 = synth.clone();
        let (slot3_res_tx, slot3_res_rx) = std::sync::mpsc::channel::<bool>();
        let t3 = std::thread::spawn(move || {
            let slot3 = s3.acquire_playback_slot().expect("slot3 ok");
            let acquired = slot3.is_some();
            drop(slot3);
            let _ = slot3_res_tx.send(acquired);
        });

        for _ in 0..50 {
            if synth.generation.load(Ordering::SeqCst) >= 3 {
                break;
            }
            std::thread::sleep(Duration::from_millis(5));
        }

        // Now allow slot1 to finish and unlock playback_lock.
        let _ = release1_tx.send(());
        t1.join().expect("t1 join");
        t2.join().expect("t2 join");
        t3.join().expect("t3 join");

        let s2_acquired = slot2_res_rx.recv().expect("t2 res");
        let s3_acquired = slot3_res_rx.recv().expect("t3 res");

        // Utterance 2 must have been superseded by Utterance 3; never more than 1 concurrent slot.
        assert!(!s2_acquired, "older queued utterance 2 should be superseded");
        assert!(s3_acquired, "latest utterance 3 must acquire playback");
        assert_eq!(max_concurrent.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn stop_cancels_active_slot_and_sets_interrupted() {
        let synth = SpeechSynthesizer::new();
        let slot = synth
            .acquire_playback_slot()
            .expect("acquire")
            .expect("active slot");
        let cancel = slot.cancel.clone();
        assert!(!cancel.load(Ordering::SeqCst));
        assert!(!synth.was_interrupted());

        let gen_before = synth.generation.load(Ordering::SeqCst);
        synth.stop();

        assert!(cancel.load(Ordering::SeqCst));
        assert!(synth.was_interrupted());
        assert_eq!(synth.generation.load(Ordering::SeqCst), gen_before + 1);
    }
}
