use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender, SyncSender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crate::error::AppResult;
use crate::voice::audio::{frame_rms, start_mic_capture, MicCaptureHandle, VadDetector, VadOutcome};
use crate::voice::stt::{load_local_whisper, SpeechRecognizer};
use crate::voice::tts::play_wake_chime;
use crate::voice::wakeword::{detect_wake_word, detect_wake_word_strict, is_stop_only_command};
use crate::voice::{VoiceConfig, VoiceEvent, VoiceState};

const MIN_WAKE_SEGMENT_SAMPLES: usize = 4_800; // 300ms @ 16kHz
const WAKE_COOLDOWN_MS: u64 = 1_200;
const BARGE_WINDOW_SAMPLES: usize = 35_200; // 2.2s @ 16kHz
const BARGE_STEP_SAMPLES: usize = 11_200; // check every 0.7s during TTS

enum VoiceCommand {
    StartWakeLoop(VoiceConfig),
    Stop,
    StartManualListen(VoiceConfig),
    StopManualListen,
    UpdateConfig(VoiceConfig),
    SetSpeaking(bool),
}

pub type VoiceEventSink = Arc<dyn Fn(VoiceEvent) + Send + Sync>;

/// Manages background microphone capture, VAD, wake word spotting, barge-in interruption,
/// and command STT on a dedicated worker thread (since `cpal::Stream` is `!Send` on some backends).
pub struct VoiceController {
    cmd_tx: Sender<VoiceCommand>,
    state: Arc<Mutex<VoiceState>>,
    speaking: Arc<AtomicBool>,
}

impl VoiceController {
    pub fn start_with_models_dir(
        models_dir: std::path::PathBuf,
        sink: VoiceEventSink,
    ) -> Self {
        let (cmd_tx, cmd_rx) = mpsc::channel();
        let state = Arc::new(Mutex::new(VoiceState::Disabled));
        let speaking = Arc::new(AtomicBool::new(false));

        let state_c = state.clone();
        let speaking_c = speaking.clone();
        std::thread::Builder::new()
            .name("igris-voice".into())
            .spawn(move || {
                run_voice_worker(cmd_rx, models_dir, state_c, speaking_c, sink);
            })
            .expect("spawn voice worker thread");

        Self {
            cmd_tx,
            state,
            speaking,
        }
    }

    pub fn current_state(&self) -> VoiceState {
        self.state.lock().map(|g| *g).unwrap_or(VoiceState::Error)
    }

    pub fn set_speaking(&self, is_speaking: bool) {
        self.speaking.store(is_speaking, Ordering::SeqCst);
        let _ = self.cmd_tx.send(VoiceCommand::SetSpeaking(is_speaking));
    }

    pub fn set_muted_for_speech(&self, muted: bool) {
        self.set_speaking(muted);
    }

    pub fn start_wake_loop(&self, config: VoiceConfig) {
        let _ = self.cmd_tx.send(VoiceCommand::StartWakeLoop(config));
    }

    pub fn stop(&self) {
        let _ = self.cmd_tx.send(VoiceCommand::Stop);
    }

    pub fn start_manual_listen(&self, config: VoiceConfig) {
        let _ = self.cmd_tx.send(VoiceCommand::StartManualListen(config));
    }

    pub fn stop_manual_listen(&self) {
        let _ = self.cmd_tx.send(VoiceCommand::StopManualListen);
    }

    pub fn update_config(&self, config: VoiceConfig) {
        let _ = self.cmd_tx.send(VoiceCommand::UpdateConfig(config));
    }
}

fn set_state(state_lock: &Arc<Mutex<VoiceState>>, sink: &VoiceEventSink, next: VoiceState, msg: Option<String>) {
    if let Ok(mut g) = state_lock.lock() {
        *g = next;
    }
    sink(VoiceEvent {
        kind: "state".into(),
        state: next,
        transcript: None,
        wake_phrase: None,
        message: msg,
        rms: None,
    });
}

fn run_voice_worker(
    cmd_rx: Receiver<VoiceCommand>,
    models_dir: std::path::PathBuf,
    state_lock: Arc<Mutex<VoiceState>>,
    speaking: Arc<AtomicBool>,
    sink: VoiceEventSink,
) {
    let mut cfg = VoiceConfig::default();
    let mut recognizer: Option<(String, Arc<dyn SpeechRecognizer>)> = None;
    let mut mic: Option<(MicCaptureHandle, Receiver<Vec<f32>>)> = None;
    let mut mode = VoiceState::Disabled;
    let mut vad = VadDetector::new(cfg.vad_threshold, 700, 3500);
    let mut cmd_deadline: Option<Instant> = None;
    let mut wake_cooldown_until: Option<Instant> = None;
    let mut barge_buf: VecDeque<f32> = VecDeque::with_capacity(BARGE_WINDOW_SAMPLES);
    let mut barge_since_check: usize = 0;

    let ensure_recognizer = |model_id: &str,
                             cache: &mut Option<(String, Arc<dyn SpeechRecognizer>)>|
     -> AppResult<Arc<dyn SpeechRecognizer>> {
        if let Some((cached_id, rec)) = cache {
            if cached_id == model_id {
                return Ok(rec.clone());
            }
        }
        let rec = load_local_whisper(&models_dir, model_id)?;
        *cache = Some((model_id.to_string(), rec.clone()));
        Ok(rec)
    };

    let ensure_mic = |device: Option<&str>,
                      slot: &mut Option<(MicCaptureHandle, Receiver<Vec<f32>>)>|
     -> AppResult<()> {
        if slot.is_some() {
            return Ok(());
        }
        let (tx, rx): (SyncSender<Vec<f32>>, Receiver<Vec<f32>>) = mpsc::sync_channel(64);
        let handle = start_mic_capture(device, tx)?;
        *slot = Some((handle, rx));
        Ok(())
    };

    loop {
        while let Ok(cmd) = cmd_rx.try_recv() {
            match cmd {
                VoiceCommand::Stop => {
                    mic = None;
                    vad.reset();
                    cmd_deadline = None;
                    mode = VoiceState::Disabled;
                    set_state(&state_lock, &sink, mode, None);
                }
                VoiceCommand::UpdateConfig(next_cfg) => {
                    let device_changed = next_cfg.input_device != cfg.input_device;
                    let model_changed = next_cfg.whisper_model != cfg.whisper_model;
                    cfg = next_cfg;
                    if device_changed {
                        mic = None;
                    }
                    if model_changed {
                        recognizer = None;
                    }
                    if !cfg.wake_enabled && mode == VoiceState::ListeningWakeWord {
                        mic = None;
                        vad.reset();
                        mode = VoiceState::Disabled;
                        set_state(&state_lock, &sink, mode, None);
                    } else if cfg.wake_enabled && mode == VoiceState::Disabled {
                        if ensure_recognizer(&cfg.whisper_model, &mut recognizer).is_ok()
                            && ensure_mic(cfg.input_device.as_deref(), &mut mic).is_ok()
                        {
                            vad.set_limits(cfg.vad_threshold, 700, 3500);
                            vad.reset();
                            mode = VoiceState::ListeningWakeWord;
                            set_state(&state_lock, &sink, mode, None);
                        }
                    } else if mode == VoiceState::ListeningWakeWord {
                        vad.set_limits(cfg.vad_threshold, 700, 3500);
                        let _ = ensure_mic(cfg.input_device.as_deref(), &mut mic);
                    }
                }
                VoiceCommand::StartWakeLoop(next_cfg) => {
                    let device_changed = next_cfg.input_device != cfg.input_device;
                    cfg = next_cfg;
                    if device_changed {
                        mic = None;
                    }
                    match ensure_recognizer(&cfg.whisper_model, &mut recognizer) {
                        Err(err) => {
                            mic = None;
                            mode = VoiceState::NeedsModel;
                            set_state(&state_lock, &sink, mode, Some(err.message));
                        }
                        Ok(_) => match ensure_mic(cfg.input_device.as_deref(), &mut mic) {
                            Err(err) => {
                                mode = VoiceState::Error;
                                set_state(&state_lock, &sink, mode, Some(err.message));
                            }
                            Ok(()) => {
                                vad.set_limits(cfg.vad_threshold, 700, 3500);
                                vad.reset();
                                cmd_deadline = None;
                                mode = VoiceState::ListeningWakeWord;
                                set_state(&state_lock, &sink, mode, None);
                            }
                        },
                    }
                }
                VoiceCommand::StartManualListen(next_cfg) => {
                    let device_changed = next_cfg.input_device != cfg.input_device;
                    cfg = next_cfg;
                    if device_changed {
                        mic = None;
                    }
                    match ensure_recognizer(&cfg.whisper_model, &mut recognizer) {
                        Err(err) => {
                            mode = VoiceState::NeedsModel;
                            set_state(&state_lock, &sink, mode, Some(err.message));
                        }
                        Ok(_) => match ensure_mic(cfg.input_device.as_deref(), &mut mic) {
                            Err(err) => {
                                mode = VoiceState::Error;
                                set_state(&state_lock, &sink, mode, Some(err.message));
                            }
                            Ok(()) => {
                                vad.set_limits(cfg.vad_threshold, 1200, 15_000);
                                vad.reset();
                                cmd_deadline = Some(Instant::now() + Duration::from_secs(16));
                                mode = VoiceState::ListeningCommand;
                                set_state(&state_lock, &sink, mode, None);
                            }
                        },
                    }
                }
                VoiceCommand::StopManualListen => {
                    if mode == VoiceState::ListeningCommand {
                        if let Some(seg) = vad.take_current_segment() {
                            if let Ok(rec) = ensure_recognizer(&cfg.whisper_model, &mut recognizer) {
                                handle_command_segment(
                                    rec.as_ref(),
                                    &seg,
                                    &cfg,
                                    &state_lock,
                                    &sink,
                                );
                            }
                        }
                        cmd_deadline = None;
                        if cfg.wake_enabled {
                            vad.set_limits(cfg.vad_threshold, 700, 3500);
                            vad.reset();
                            wake_cooldown_until =
                                Some(Instant::now() + Duration::from_millis(WAKE_COOLDOWN_MS));
                            mode = VoiceState::ListeningWakeWord;
                        } else {
                            mic = None;
                            mode = VoiceState::Disabled;
                        }
                        set_state(&state_lock, &sink, mode, None);
                    }
                }
                VoiceCommand::SetSpeaking(is_speaking) => {
                    if is_speaking {
                        barge_buf.clear();
                        barge_since_check = 0;
                        vad.reset();
                        set_state(&state_lock, &sink, VoiceState::Speaking, None);
                    } else if mode != VoiceState::ListeningCommand {
                        barge_buf.clear();
                        barge_since_check = 0;
                        vad.reset();
                        if cfg.wake_enabled {
                            wake_cooldown_until =
                                Some(Instant::now() + Duration::from_millis(WAKE_COOLDOWN_MS));
                            mode = VoiceState::ListeningWakeWord;
                        } else {
                            mode = VoiceState::Disabled;
                        }
                        set_state(&state_lock, &sink, mode, None);
                    }
                }
            }
        }

        if let Some((_, ref rx)) = mic {
            match rx.recv_timeout(Duration::from_millis(50)) {
                Ok(chunk) => {
                    if speaking.load(Ordering::SeqCst) {
                        // During TTS playback, keep listening strictly for `"Hey Igris"` barge-in
                        // while resetting normal VAD so speaker playback never enters command capture.
                        vad.reset();
                        for &s in &chunk {
                            if barge_buf.len() >= BARGE_WINDOW_SAMPLES {
                                barge_buf.pop_front();
                            }
                            barge_buf.push_back(s);
                        }
                        barge_since_check += chunk.len();
                        if barge_since_check >= BARGE_STEP_SAMPLES && barge_buf.len() >= 9_600 {
                            barge_since_check = 0;
                            let window: Vec<f32> = barge_buf.iter().copied().collect();
                            if frame_rms(&window) >= cfg.vad_threshold.max(0.03) {
                                if let Ok(rec) = ensure_recognizer(&cfg.whisper_model, &mut recognizer) {
                                    if process_barge_in_window(
                                        rec.as_ref(),
                                        &window,
                                        &cfg,
                                        &mut vad,
                                        &mut mode,
                                        &mut cmd_deadline,
                                        &state_lock,
                                        &speaking,
                                        &sink,
                                    ) {
                                        barge_buf.clear();
                                        wake_cooldown_until = Some(
                                            Instant::now() + Duration::from_millis(WAKE_COOLDOWN_MS),
                                        );
                                    }
                                }
                            }
                        }
                        continue;
                    }
                    if !barge_buf.is_empty() {
                        barge_buf.clear();
                        barge_since_check = 0;
                    }
                    if mode == VoiceState::ListeningWakeWord {
                        if wake_cooldown_until.is_some_and(|t| Instant::now() < t) {
                            vad.reset();
                            continue;
                        }
                        wake_cooldown_until = None;
                    }
                    let (outcome, maybe_seg) = vad.push_chunk(&chunk);
                    if outcome == VadOutcome::SegmentComplete {
                        if let Some(seg) = maybe_seg {
                            if let Ok(rec) = ensure_recognizer(&cfg.whisper_model, &mut recognizer) {
                                if mode == VoiceState::ListeningWakeWord {
                                    if process_wake_segment(
                                        rec.as_ref(),
                                        &seg,
                                        &cfg,
                                        &mut vad,
                                        &mut mode,
                                        &mut cmd_deadline,
                                        &state_lock,
                                        &sink,
                                    ) {
                                        wake_cooldown_until = Some(
                                            Instant::now() + Duration::from_millis(WAKE_COOLDOWN_MS),
                                        );
                                    }
                                } else if mode == VoiceState::ListeningCommand {
                                    handle_command_segment(
                                        rec.as_ref(),
                                        &seg,
                                        &cfg,
                                        &state_lock,
                                        &sink,
                                    );
                                    cmd_deadline = None;
                                    if cfg.wake_enabled {
                                        vad.set_limits(cfg.vad_threshold, 700, 3500);
                                        vad.reset();
                                        wake_cooldown_until = Some(
                                            Instant::now() + Duration::from_millis(WAKE_COOLDOWN_MS),
                                        );
                                        mode = VoiceState::ListeningWakeWord;
                                    } else {
                                        mic = None;
                                        mode = VoiceState::Disabled;
                                    }
                                    set_state(&state_lock, &sink, mode, None);
                                }
                            }
                        }
                    } else if mode == VoiceState::ListeningCommand {
                        if let Some(deadline) = cmd_deadline {
                            if Instant::now() >= deadline {
                                if let Some(seg) = vad.take_current_segment() {
                                    if let Ok(rec) =
                                        ensure_recognizer(&cfg.whisper_model, &mut recognizer)
                                    {
                                        handle_command_segment(
                                            rec.as_ref(),
                                            &seg,
                                            &cfg,
                                            &state_lock,
                                            &sink,
                                        );
                                    }
                                }
                                cmd_deadline = None;
                                if cfg.wake_enabled {
                                    vad.set_limits(cfg.vad_threshold, 700, 3500);
                                    vad.reset();
                                    wake_cooldown_until = Some(
                                        Instant::now() + Duration::from_millis(WAKE_COOLDOWN_MS),
                                    );
                                    mode = VoiceState::ListeningWakeWord;
                                } else {
                                    mic = None;
                                    mode = VoiceState::Disabled;
                                }
                                set_state(&state_lock, &sink, mode, None);
                            }
                        }
                    }
                }
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => {
                    mic = None;
                    mode = VoiceState::Error;
                    set_state(
                        &state_lock,
                        &sink,
                        mode,
                        Some("Microphone stream disconnected.".into()),
                    );
                }
            }
        } else {
            // Idle wait for command
            match cmd_rx.recv_timeout(Duration::from_millis(120)) {
                Ok(cmd) => {
                    // Re-process via loop top by handling inline
                    match cmd {
                        VoiceCommand::Stop => {
                            mode = VoiceState::Disabled;
                            set_state(&state_lock, &sink, mode, None);
                        }
                        VoiceCommand::UpdateConfig(next_cfg) => {
                            cfg = next_cfg;
                            if cfg.wake_enabled {
                                if ensure_recognizer(&cfg.whisper_model, &mut recognizer).is_ok()
                                    && ensure_mic(cfg.input_device.as_deref(), &mut mic).is_ok()
                                {
                                    vad.set_limits(cfg.vad_threshold, 700, 3500);
                                    vad.reset();
                                    mode = VoiceState::ListeningWakeWord;
                                    set_state(&state_lock, &sink, mode, None);
                                }
                            }
                        }
                        VoiceCommand::StartWakeLoop(next_cfg) => {
                            cfg = next_cfg;
                            match ensure_recognizer(&cfg.whisper_model, &mut recognizer) {
                                Err(err) => {
                                    mode = VoiceState::NeedsModel;
                                    set_state(&state_lock, &sink, mode, Some(err.message));
                                }
                                Ok(_) => match ensure_mic(cfg.input_device.as_deref(), &mut mic) {
                                    Err(err) => {
                                        mode = VoiceState::Error;
                                        set_state(&state_lock, &sink, mode, Some(err.message));
                                    }
                                    Ok(()) => {
                                        vad.set_limits(cfg.vad_threshold, 700, 3500);
                                        vad.reset();
                                        mode = VoiceState::ListeningWakeWord;
                                        set_state(&state_lock, &sink, mode, None);
                                    }
                                },
                            }
                        }
                        VoiceCommand::StartManualListen(next_cfg) => {
                            cfg = next_cfg;
                            match ensure_recognizer(&cfg.whisper_model, &mut recognizer) {
                                Err(err) => {
                                    mode = VoiceState::NeedsModel;
                                    set_state(&state_lock, &sink, mode, Some(err.message));
                                }
                                Ok(_) => match ensure_mic(cfg.input_device.as_deref(), &mut mic) {
                                    Err(err) => {
                                        mode = VoiceState::Error;
                                        set_state(&state_lock, &sink, mode, Some(err.message));
                                    }
                                    Ok(()) => {
                                        vad.set_limits(cfg.vad_threshold, 1200, 15_000);
                                        vad.reset();
                                        cmd_deadline =
                                            Some(Instant::now() + Duration::from_secs(16));
                                        mode = VoiceState::ListeningCommand;
                                        set_state(&state_lock, &sink, mode, None);
                                    }
                                },
                            }
                        }
                        VoiceCommand::StopManualListen => {}
                        VoiceCommand::SetSpeaking(is_speaking) => {
                            set_state(
                                &state_lock,
                                &sink,
                                if is_speaking {
                                    VoiceState::Speaking
                                } else {
                                    mode
                                },
                                None,
                            );
                        }
                    }
                }
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => break,
            }
        }
    }
}

/// Checks an audio window captured during active TTS playback for a strict `"Hey Igris"`
/// barge-in trigger, halting TTS immediately and capturing any follow-up command.
#[allow(clippy::too_many_arguments)]
pub fn process_barge_in_window(
    rec: &dyn SpeechRecognizer,
    window: &[f32],
    cfg: &VoiceConfig,
    vad: &mut VadDetector,
    mode: &mut VoiceState,
    cmd_deadline: &mut Option<Instant>,
    state_lock: &Arc<Mutex<VoiceState>>,
    speaking: &Arc<AtomicBool>,
    sink: &VoiceEventSink,
) -> bool {
    if window.len() < MIN_WAKE_SEGMENT_SAMPLES || frame_rms(window) < cfg.vad_threshold.max(0.03) {
        return false;
    }
    let Ok(transcript) = rec.transcribe(window, None, true) else {
        return false;
    };
    let m = detect_wake_word_strict(&transcript, &cfg.wake_word);
    if !m.triggered {
        return false;
    }

    speaking.store(false, Ordering::SeqCst);
    sink(VoiceEvent {
        kind: "barge_in_stop".into(),
        state: VoiceState::ListeningCommand,
        transcript: Some(transcript.clone()),
        wake_phrase: m.matched_phrase.clone(),
        message: None,
        rms: None,
    });
    play_wake_chime();

    if let Some(tail) = m.trailing_command {
        if is_stop_only_command(&tail) {
            vad.set_limits(cfg.vad_threshold, 700, 3500);
            vad.reset();
            *cmd_deadline = None;
            *mode = VoiceState::ListeningWakeWord;
            set_state(state_lock, sink, *mode, None);
            return true;
        }
        if tail.split_whitespace().count() >= 2 {
            sink(VoiceEvent {
                kind: "command_transcribed".into(),
                state: VoiceState::Thinking,
                transcript: Some(tail),
                wake_phrase: m.matched_phrase,
                message: None,
                rms: None,
            });
            vad.set_limits(cfg.vad_threshold, 700, 3500);
            vad.reset();
            *cmd_deadline = None;
            *mode = VoiceState::ListeningWakeWord;
            set_state(state_lock, sink, *mode, None);
            return true;
        }
    }

    vad.set_limits(cfg.vad_threshold, 1200, 15_000);
    vad.reset();
    *cmd_deadline = Some(Instant::now() + Duration::from_secs(16));
    *mode = VoiceState::ListeningCommand;
    set_state(state_lock, sink, *mode, None);
    true
}

#[allow(clippy::too_many_arguments)]
pub fn process_wake_segment(
    rec: &dyn SpeechRecognizer,
    seg: &[f32],
    cfg: &VoiceConfig,
    vad: &mut VadDetector,
    mode: &mut VoiceState,
    cmd_deadline: &mut Option<Instant>,
    state_lock: &Arc<Mutex<VoiceState>>,
    sink: &VoiceEventSink,
) -> bool {
    if seg.len() < MIN_WAKE_SEGMENT_SAMPLES || frame_rms(seg) < cfg.vad_threshold * 0.75 {
        return false;
    }
    let Ok(transcript) = rec.transcribe(seg, None, true) else {
        return false;
    };
    let m = detect_wake_word(&transcript, &cfg.wake_word);
    if !m.triggered {
        return false;
    }

    play_wake_chime();
    sink(VoiceEvent {
        kind: "wake_word_detected".into(),
        state: VoiceState::ListeningCommand,
        transcript: Some(transcript.clone()),
        wake_phrase: m.matched_phrase.clone(),
        message: None,
        rms: None,
    });

    if let Some(tail) = m.trailing_command {
        let word_count = tail.split_whitespace().count();
        if word_count >= 2 {
            sink(VoiceEvent {
                kind: "command_transcribed".into(),
                state: VoiceState::Thinking,
                transcript: Some(tail),
                wake_phrase: m.matched_phrase,
                message: None,
                rms: None,
            });
            vad.set_limits(cfg.vad_threshold, 700, 3500);
            vad.reset();
            *mode = VoiceState::ListeningWakeWord;
            set_state(state_lock, sink, *mode, None);
            return true;
        }
    }

    vad.set_limits(cfg.vad_threshold, 1200, 15_000);
    vad.reset();
    *cmd_deadline = Some(Instant::now() + Duration::from_secs(16));
    *mode = VoiceState::ListeningCommand;
    set_state(state_lock, sink, *mode, None);
    true
}

pub fn handle_command_segment(
    rec: &dyn SpeechRecognizer,
    seg: &[f32],
    _cfg: &VoiceConfig,
    state_lock: &Arc<Mutex<VoiceState>>,
    sink: &VoiceEventSink,
) {
    set_state(state_lock, sink, VoiceState::Transcribing, None);
    match rec.transcribe(seg, None, false) {
        Ok(raw) => {
            let clean = crate::voice::wakeword::normalize_transcript(&raw);
            if !clean.is_empty() {
                sink(VoiceEvent {
                    kind: "command_transcribed".into(),
                    state: VoiceState::Thinking,
                    transcript: Some(raw.trim().to_string()),
                    wake_phrase: None,
                    message: None,
                    rms: None,
                });
            }
        }
        Err(err) => {
            sink(VoiceEvent {
                kind: "error".into(),
                state: VoiceState::Error,
                transcript: None,
                wake_phrase: None,
                message: Some(err.message),
                rms: None,
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::VecDeque;

    struct FakeRecognizer {
        outputs: Mutex<VecDeque<String>>,
    }

    impl SpeechRecognizer for FakeRecognizer {
        fn transcribe(
            &self,
            _pcm_16k: &[f32],
            _initial_prompt: Option<&str>,
            _single_segment: bool,
        ) -> AppResult<String> {
            Ok(self
                .outputs
                .lock()
                .unwrap()
                .pop_front()
                .unwrap_or_default())
        }
    }

    #[test]
    fn wake_word_and_trailing_command_flow() {
        let rec = FakeRecognizer {
            outputs: Mutex::new(VecDeque::from([
                "Hey Igris, what time is it?".to_string(),
                "Hey Igris".to_string(),
                "Create a meeting tomorrow at 3 PM".to_string(),
            ])),
        };
        let cfg = VoiceConfig::default();
        let mut vad = VadDetector::new(0.025, 700, 3500);
        let mut mode = VoiceState::ListeningWakeWord;
        let mut deadline = None;
        let state_lock = Arc::new(Mutex::new(mode));
        let events = Arc::new(Mutex::new(Vec::<VoiceEvent>::new()));
        let events_c = events.clone();
        let sink: VoiceEventSink = Arc::new(move |ev| {
            events_c.lock().unwrap().push(ev);
        });

        // 1) Single-breath wake + trailing command emits command immediately and stays in wake mode
        assert!(process_wake_segment(
            &rec,
            &[0.1; 8_000],
            &cfg,
            &mut vad,
            &mut mode,
            &mut deadline,
            &state_lock,
            &sink,
        ));
        assert_eq!(mode, VoiceState::ListeningWakeWord);
        assert!(events
            .lock()
            .unwrap()
            .iter()
            .any(|e| e.kind == "command_transcribed"
                && e.transcript.as_deref() == Some("what time is it")));

        // 2) Bare wake word transitions to ListeningCommand, then command segment transcribes
        events.lock().unwrap().clear();
        assert!(process_wake_segment(
            &rec,
            &[0.1; 8_000],
            &cfg,
            &mut vad,
            &mut mode,
            &mut deadline,
            &state_lock,
            &sink,
        ));
        assert_eq!(mode, VoiceState::ListeningCommand);
        handle_command_segment(&rec, &[0.1; 8_000], &cfg, &state_lock, &sink);
        assert!(events
            .lock()
            .unwrap()
            .iter()
            .any(|e| e.kind == "command_transcribed"
                && e.transcript.as_deref() == Some("Create a meeting tomorrow at 3 PM")));
    }

    #[test]
    fn barge_in_strict_wake_stops_tts_and_ignores_self_name() {
        let rec = FakeRecognizer {
            outputs: Mutex::new(VecDeque::from([
                "I am Igris, your desktop assistant.".to_string(),
                "Hey Igris".to_string(),
                "Hey Igris, stop".to_string(),
            ])),
        };
        let cfg = VoiceConfig::default();
        let mut vad = VadDetector::new(0.025, 700, 3500);
        let mut mode = VoiceState::ListeningWakeWord;
        let mut deadline = None;
        let state_lock = Arc::new(Mutex::new(mode));
        let speaking = Arc::new(AtomicBool::new(true));
        let events = Arc::new(Mutex::new(Vec::<VoiceEvent>::new()));
        let events_c = events.clone();
        let sink: VoiceEventSink = Arc::new(move |ev| {
            events_c.lock().unwrap().push(ev);
        });

        // 1) Self-echo containing bare "Igris" must NOT interrupt TTS
        assert!(!process_barge_in_window(
            &rec,
            &[0.1; 8_000],
            &cfg,
            &mut vad,
            &mut mode,
            &mut deadline,
            &state_lock,
            &speaking,
            &sink,
        ));
        assert!(speaking.load(Ordering::SeqCst));

        // 2) User saying "Hey Igris" stops TTS and enters ListeningCommand
        assert!(process_barge_in_window(
            &rec,
            &[0.1; 8_000],
            &cfg,
            &mut vad,
            &mut mode,
            &mut deadline,
            &state_lock,
            &speaking,
            &sink,
        ));
        assert!(!speaking.load(Ordering::SeqCst));
        assert_eq!(mode, VoiceState::ListeningCommand);
        assert!(events
            .lock()
            .unwrap()
            .iter()
            .any(|e| e.kind == "barge_in_stop"));

        // 3) User saying "Hey Igris, stop" stops TTS and returns to wake mode without chat dispatch
        events.lock().unwrap().clear();
        speaking.store(true, Ordering::SeqCst);
        assert!(process_barge_in_window(
            &rec,
            &[0.1; 8_000],
            &cfg,
            &mut vad,
            &mut mode,
            &mut deadline,
            &state_lock,
            &speaking,
            &sink,
        ));
        assert!(!speaking.load(Ordering::SeqCst));
        assert_eq!(mode, VoiceState::ListeningWakeWord);
        assert!(!events
            .lock()
            .unwrap()
            .iter()
            .any(|e| e.kind == "command_transcribed"));
    }

    #[test]
    fn wake_segment_skips_short_or_quiet_noise_and_uses_no_initial_prompt() {
        struct RecordingRecognizer {
            calls: Mutex<Vec<Option<String>>>,
        }
        impl SpeechRecognizer for RecordingRecognizer {
            fn transcribe(
                &self,
                _pcm_16k: &[f32],
                initial_prompt: Option<&str>,
                _single_segment: bool,
            ) -> AppResult<String> {
                self.calls
                    .lock()
                    .unwrap()
                    .push(initial_prompt.map(str::to_string));
                Ok("Hey Igris".to_string())
            }
        }

        let rec = RecordingRecognizer {
            calls: Mutex::new(Vec::new()),
        };
        let cfg = VoiceConfig::default();
        let mut vad = VadDetector::new(0.025, 700, 3500);
        let mut mode = VoiceState::ListeningWakeWord;
        let mut deadline = None;
        let state_lock = Arc::new(Mutex::new(mode));
        let events = Arc::new(Mutex::new(Vec::<VoiceEvent>::new()));
        let events_c = events.clone();
        let sink: VoiceEventSink = Arc::new(move |ev| {
            events_c.lock().unwrap().push(ev);
        });

        // Too short (< 300ms): must not call Whisper
        assert!(!process_wake_segment(
            &rec,
            &[0.1; 1_600],
            &cfg,
            &mut vad,
            &mut mode,
            &mut deadline,
            &state_lock,
            &sink,
        ));
        // Too quiet (< vad_threshold * 0.75): must not call Whisper
        assert!(!process_wake_segment(
            &rec,
            &[0.005; 8_000],
            &cfg,
            &mut vad,
            &mut mode,
            &mut deadline,
            &state_lock,
            &sink,
        ));
        assert!(rec.calls.lock().unwrap().is_empty());

        // Real voiced speech invokes Whisper WITHOUT initial_prompt
        assert!(process_wake_segment(
            &rec,
            &[0.1; 8_000],
            &cfg,
            &mut vad,
            &mut mode,
            &mut deadline,
            &state_lock,
            &sink,
        ));
        assert_eq!(rec.calls.lock().unwrap().as_slice(), &[None]);
    }
}
