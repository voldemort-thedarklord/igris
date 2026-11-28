pub mod audio;
pub mod engine;
pub mod stt;
pub mod tts;
pub mod wakeword;

use serde::{Deserialize, Serialize};
use ts_rs::TS;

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
    pub wake_enabled: bool,
    pub wake_word: String,
    pub tts_enabled: bool,
    pub show_window_on_wake: bool,
    pub input_device: Option<String>,
    pub vad_threshold: f32,
    pub whisper_model: String,
}

impl Default for VoiceConfig {
    fn default() -> Self {
        Self {
            wake_enabled: false,
            wake_word: "hey igris".to_string(),
            tts_enabled: true,
            show_window_on_wake: true,
            input_device: None,
            vad_threshold: 0.015,
            whisper_model: "tiny.en".to_string(),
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
pub struct VoiceModelProgressEvent {
    pub model_id: String,
    #[ts(type = "number")]
    pub downloaded_bytes: u64,
    #[ts(type = "number | null")]
    pub total_bytes: Option<u64>,
    pub status: String,
}
