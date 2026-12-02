pub mod audio;
pub mod engine;
pub mod stt;
pub mod tts;
pub mod wakeword;

use serde::{Deserialize, Serialize};
use ts_rs::TS;

pub const DEFAULT_TTS_VOICE: &str = "en_US-ryan-high";

fn default_wake_word() -> String {
    "hey igris".to_string()
}

fn default_true() -> bool {
    true
}

fn default_vad_threshold() -> f32 {
    0.025
}

fn default_whisper_model() -> String {
    "tiny.en".to_string()
}

fn default_tts_voice() -> String {
    DEFAULT_TTS_VOICE.to_string()
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, TS)]
#[ts(export)]
pub enum VoiceState {
    Disabled,
    NeedsModel,
    ListeningWakeWord,
    ListeningCommand,
    Transcribing,
    Thinking,
    Speaking,
    Error,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct VoiceConfig {
    #[serde(default)]
    pub wake_enabled: bool,
    #[serde(default = "default_wake_word")]
    pub wake_word: String,
    #[serde(default = "default_true")]
    pub tts_enabled: bool,
    #[serde(default = "default_tts_voice")]
    pub tts_voice: String,
    #[serde(default = "default_true")]
    pub show_window_on_wake: bool,
    #[serde(default)]
    pub input_device: Option<String>,
    #[serde(default = "default_vad_threshold")]
    pub vad_threshold: f32,
    #[serde(default = "default_whisper_model")]
    pub whisper_model: String,
}

impl Default for VoiceConfig {
    fn default() -> Self {
        Self {
            wake_enabled: false,
            wake_word: default_wake_word(),
            tts_enabled: true,
            tts_voice: default_tts_voice(),
            show_window_on_wake: true,
            input_device: None,
            vad_threshold: default_vad_threshold(),
            whisper_model: default_whisper_model(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct VoiceEvent {
    pub kind: String,
    pub state: VoiceState,
    pub transcript: Option<String>,
    pub wake_phrase: Option<String>,
    pub message: Option<String>,
    pub rms: Option<f32>,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct WhisperModelInfo {
    pub id: String,
    pub label: String,
    pub filename: String,
    pub url: String,
    #[ts(type = "number")]
    pub approx_size_bytes: u64,
    pub installed: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct TtsVoiceInfo {
    pub id: String,
    pub label: String,
    pub accent: String,
    pub gender: String,
    #[ts(type = "number")]
    pub approx_size_bytes: u64,
    pub installed: bool,
    pub engine_installed: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct VoiceModelProgressEvent {
    pub model_id: String,
    #[ts(type = "number")]
    pub downloaded_bytes: u64,
    #[ts(type = "number | null")]
    pub total_bytes: Option<u64>,
    pub status: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ActiveVoiceDownloads {
    pub whisper: Option<VoiceModelProgressEvent>,
    pub tts: Option<VoiceModelProgressEvent>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn old_voice_config_without_tts_voice_deserializes_with_default() {
        let legacy_json = r#"{
            "wake_enabled": true,
            "wake_word": "hey igris",
            "tts_enabled": true,
            "show_window_on_wake": true,
            "input_device": null,
            "vad_threshold": 0.02,
            "whisper_model": "base.en"
        }"#;
        let cfg: VoiceConfig = serde_json::from_str(legacy_json).expect("deserialize legacy");
        assert!(cfg.wake_enabled);
        assert_eq!(cfg.whisper_model, "base.en");
        assert_eq!(cfg.tts_voice, DEFAULT_TTS_VOICE);
    }
}
