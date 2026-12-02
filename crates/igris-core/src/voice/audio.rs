use std::sync::mpsc::SyncSender;

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{Sample, SampleFormat};
use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::error::{AppError, AppResult};

pub const TARGET_SAMPLE_RATE: u32 = 16_000;

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct AudioDeviceInfo {
    pub name: String,
    pub is_default: bool,
}

/// Converts interleaved multi-channel PCM at `sample_rate` Hz into 16 kHz mono f32 samples.
pub fn downsample_to_16k_mono(input: &[f32], channels: u16, sample_rate: u32) -> Vec<f32> {
    if input.is_empty() || channels == 0 || sample_rate == 0 {
        return Vec::new();
    }
    let ch = channels as usize;
    let frame_count = input.len() / ch;
    if frame_count == 0 {
        return Vec::new();
    }

    let mut mono = Vec::with_capacity(frame_count);
    for i in 0..frame_count {
        let mut sum = 0.0f32;
        for c in 0..ch {
            sum += input[i * ch + c];
        }
        mono.push(sum / ch as f32);
    }

    if sample_rate == TARGET_SAMPLE_RATE {
        return mono;
    }

    let ratio = sample_rate as f64 / TARGET_SAMPLE_RATE as f64;
    let out_len = ((frame_count as f64) / ratio).floor() as usize;
    if out_len == 0 {
        return Vec::new();
    }

    let mut out = Vec::with_capacity(out_len);
    for o in 0..out_len {
        let pos = o as f64 * ratio;
        let idx = pos.floor() as usize;
        let frac = (pos - idx as f64) as f32;
        let s0 = mono[idx.min(mono.len() - 1)];
        let s1 = mono[(idx + 1).min(mono.len() - 1)];
        out.push(s0 + (s1 - s0) * frac);
    }
    out
}

pub fn frame_rms(samples: &[f32]) -> f32 {
    if samples.is_empty() {
        return 0.0;
    }
    let sum_sq: f32 = samples.iter().map(|s| s * s).sum();
    (sum_sq / samples.len() as f32).sqrt()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VadOutcome {
    Silence,
    SpeechOngoing,
    SegmentComplete,
}

/// Adaptive Voice Activity Detector accumulating 16 kHz mono speech segments with pre-roll.
pub struct VadDetector {
    threshold: f32,
    noise_floor: f32,
    in_speech: bool,
    onset_samples: usize,
    voiced_samples: usize,
    silence_samples: usize,
    min_onset_samples: usize,
    min_voiced_samples: usize,
    end_silence_samples: usize,
    max_segment_samples: usize,
    pre_roll: Vec<f32>,
    max_pre_roll: usize,
    buffer: Vec<f32>,
}

impl VadDetector {
    pub fn new(threshold: f32, end_silence_ms: u32, max_segment_ms: u32) -> Self {
        let sr = TARGET_SAMPLE_RATE as usize;
        Self {
            threshold: threshold.clamp(0.003, 0.25),
            noise_floor: 0.005,
            in_speech: false,
            onset_samples: 0,
            voiced_samples: 0,
            silence_samples: 0,
            min_onset_samples: (sr * 160) / 1000,   // 160ms sustained voice onset
            min_voiced_samples: (sr * 240) / 1000,  // 240ms total voiced audio required
            end_silence_samples: (sr * end_silence_ms as usize) / 1000,
            max_segment_samples: (sr * max_segment_ms as usize) / 1000,
            pre_roll: Vec::new(),
            max_pre_roll: (sr * 400) / 1000, // 400ms pre-roll
            buffer: Vec::new(),
        }
    }

    pub fn set_limits(&mut self, threshold: f32, end_silence_ms: u32, max_segment_ms: u32) {
        let sr = TARGET_SAMPLE_RATE as usize;
        self.threshold = threshold.clamp(0.003, 0.25);
        self.end_silence_samples = (sr * end_silence_ms as usize) / 1000;
        self.max_segment_samples = (sr * max_segment_ms as usize) / 1000;
    }

    pub fn reset(&mut self) {
        self.in_speech = false;
        self.onset_samples = 0;
        self.voiced_samples = 0;
        self.silence_samples = 0;
        self.pre_roll.clear();
        self.buffer.clear();
    }

    pub fn push_chunk(&mut self, samples_16k: &[f32]) -> (VadOutcome, Option<Vec<f32>>) {
        if samples_16k.is_empty() {
            return (
                if self.in_speech {
                    VadOutcome::SpeechOngoing
                } else {
                    VadOutcome::Silence
                },
                None,
            );
        }

        let rms = frame_rms(samples_16k);
        let active_thresh = self.threshold.max(self.noise_floor * 2.5);
        let is_voice = rms >= active_thresh;

        if !self.in_speech {
            if !is_voice {
                self.noise_floor = self.noise_floor * 0.96 + rms * 0.04;
                self.onset_samples = 0;
                self.append_preroll(samples_16k);
                return (VadOutcome::Silence, None);
            }

            self.append_preroll(samples_16k);
            self.onset_samples += samples_16k.len();
            if self.onset_samples >= self.min_onset_samples {
                self.in_speech = true;
                self.voiced_samples = self.onset_samples;
                self.silence_samples = 0;
                self.buffer.clear();
                self.buffer.extend_from_slice(&self.pre_roll);
                self.pre_roll.clear();
                return (VadOutcome::SpeechOngoing, None);
            }
            return (VadOutcome::Silence, None);
        }

        self.buffer.extend_from_slice(samples_16k);
        if is_voice {
            self.voiced_samples += samples_16k.len();
            self.silence_samples = 0;
        } else {
            self.silence_samples += samples_16k.len();
        }

        if self.silence_samples >= self.end_silence_samples
            || self.buffer.len() >= self.max_segment_samples
        {
            if self.voiced_samples < self.min_voiced_samples {
                self.reset();
                return (VadOutcome::Silence, None);
            }
            let seg = std::mem::take(&mut self.buffer);
            self.reset();
            return (VadOutcome::SegmentComplete, Some(seg));
        }

        (VadOutcome::SpeechOngoing, None)
    }

    pub fn take_current_segment(&mut self) -> Option<Vec<f32>> {
        if self.buffer.len() >= (TARGET_SAMPLE_RATE as usize / 5) {
            let seg = std::mem::take(&mut self.buffer);
            self.reset();
            Some(seg)
        } else {
            self.reset();
            None
        }
    }

    fn append_preroll(&mut self, samples: &[f32]) {
        self.pre_roll.extend_from_slice(samples);
        if self.pre_roll.len() > self.max_pre_roll {
            let drain = self.pre_roll.len() - self.max_pre_roll;
            self.pre_roll.drain(..drain);
        }
    }
}

pub fn list_input_devices() -> AppResult<Vec<AudioDeviceInfo>> {
    let host = cpal::default_host();
    let default_name = host
        .default_input_device()
        .and_then(|d| d.name().ok());
    let devices = host
        .input_devices()
        .map_err(|e| AppError::io(format!("Failed to enumerate audio input devices: {e}")))?;

    let mut out = Vec::new();
    for dev in devices {
        if let Ok(name) = dev.name() {
            let is_default = default_name.as_deref() == Some(name.as_str());
            out.push(AudioDeviceInfo { name, is_default });
        }
    }
    Ok(out)
}

pub struct MicCaptureHandle {
    _stream: cpal::Stream,
}

/// Starts capturing audio from the selected (or default) input device and pushes
/// 16 kHz mono f32 chunks into `tx`.
pub fn start_mic_capture(
    device_name: Option<&str>,
    tx: SyncSender<Vec<f32>>,
) -> AppResult<MicCaptureHandle> {
    let host = cpal::default_host();
    let device = match device_name.filter(|s| !s.trim().is_empty()) {
        Some(target) => host
            .input_devices()
            .map_err(|e| AppError::io(format!("Failed to list input devices: {e}")))?
            .find(|d| d.name().ok().as_deref() == Some(target))
            .ok_or_else(|| AppError::not_found(format!("Microphone '{target}' not found.")))?,
        None => host
            .default_input_device()
            .ok_or_else(|| AppError::not_found("No default microphone input device found."))?,
    };

    let supported = device
        .default_input_config()
        .map_err(|e| AppError::io(format!("Failed to query microphone config: {e}")))?;
    let channels = supported.channels();
    let sample_rate = supported.sample_rate().0;
    let sample_format = supported.sample_format();
    let config: cpal::StreamConfig = supported.into();

    let err_fn = |err| {
        tracing::warn!(error = %err, "Audio input stream error");
    };

    let stream = match sample_format {
        SampleFormat::F32 => device.build_input_stream(
            &config,
            move |data: &[f32], _| {
                let pcm = downsample_to_16k_mono(data, channels, sample_rate);
                if !pcm.is_empty() {
                    let _ = tx.try_send(pcm);
                }
            },
            err_fn,
            None,
        ),
        SampleFormat::I16 => device.build_input_stream(
            &config,
            move |data: &[i16], _| {
                let floats: Vec<f32> = data.iter().map(|&s| f32::from_sample(s)).collect();
                let pcm = downsample_to_16k_mono(&floats, channels, sample_rate);
                if !pcm.is_empty() {
                    let _ = tx.try_send(pcm);
                }
            },
            err_fn,
            None,
        ),
        SampleFormat::U16 => device.build_input_stream(
            &config,
            move |data: &[u16], _| {
                let floats: Vec<f32> = data.iter().map(|&s| f32::from_sample(s)).collect();
                let pcm = downsample_to_16k_mono(&floats, channels, sample_rate);
                if !pcm.is_empty() {
                    let _ = tx.try_send(pcm);
                }
            },
            err_fn,
            None,
        ),
        other => {
            return Err(AppError::io(format!(
                "Unsupported microphone sample format: {other:?}"
            )));
        }
    }
    .map_err(|e| AppError::io(format!("Failed to build microphone stream: {e}")))?;

    stream
        .play()
        .map_err(|e| AppError::io(format!("Failed to start microphone stream: {e}")))?;

    Ok(MicCaptureHandle { _stream: stream })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn downsamples_stereo_48k_to_16k_mono() {
        // 48000 stereo frames = 1 second -> 16000 mono frames
        let stereo = vec![0.5f32; 48_000 * 2];
        let mono = downsample_to_16k_mono(&stereo, 2, 48_000);
        assert_eq!(mono.len(), 16_000);
        assert!((mono[0] - 0.5).abs() < 1e-4);
    }

    #[test]
    fn vad_detects_speech_onset_and_trailing_silence() {
        let mut vad = VadDetector::new(0.02, 500, 5000);
        let silence = vec![0.0f32; 1600]; // 100ms
        let speech = vec![0.1f32; 1600]; // 100ms

        let (out1, seg1) = vad.push_chunk(&silence);
        assert_eq!(out1, VadOutcome::Silence);
        assert!(seg1.is_none());

        // 300ms sustained speech passes 160ms onset and 240ms min voiced duration
        assert_eq!(vad.push_chunk(&speech).0, VadOutcome::Silence);
        let (out2, _) = vad.push_chunk(&speech);
        assert_eq!(out2, VadOutcome::SpeechOngoing);
        assert_eq!(vad.push_chunk(&speech).0, VadOutcome::SpeechOngoing);

        // Push 500ms of silence -> completes segment
        let mut final_seg = None;
        for _ in 0..6 {
            let (out, seg) = vad.push_chunk(&silence);
            if out == VadOutcome::SegmentComplete {
                final_seg = seg;
                break;
            }
        }
        assert!(final_seg.is_some());
        assert!(final_seg.unwrap().len() >= 8000);
    }

    #[test]
    fn vad_rejects_brief_click_impulse_noise() {
        let mut vad = VadDetector::new(0.02, 500, 5000);
        let silence = vec![0.0f32; 1600]; // 100ms
        let impulse = vec![0.15f32; 1600]; // 100ms click/tap

        let (out, seg) = vad.push_chunk(&impulse);
        assert_eq!(out, VadOutcome::Silence);
        assert!(seg.is_none());

        for _ in 0..8 {
            let (o, s) = vad.push_chunk(&silence);
            assert_eq!(o, VadOutcome::Silence);
            assert!(s.is_none());
        }
    }
}
