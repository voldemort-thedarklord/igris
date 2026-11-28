use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender, SyncSender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crate::error::AppResult;
use crate::voice::audio::{start_mic_capture, MicCaptureHandle, VadDetector, VadOutcome};
use crate::voice::stt::{load_local_whisper, SpeechRecognizer};
use crate::voice::tts::play_wake_chime;
use crate::voice::wakeword::detect_wake_word;
use crate::voice::{VoiceConfig, VoiceEvent, VoiceState};

const WAKE_PROMPT: &str = "Hey Igris. Igris.";

enum VoiceCommand {
    StartWakeLoop(VoiceConfig),
    Stop,
    StartManualListen(VoiceConfig),
    StopManualListen,
    UpdateConfig(VoiceConfig),
}

pub type VoiceEventSink = Arc<dyn Fn(VoiceEvent) + Send + Sync>;

/// Manages background microphone capture, VAD, wake word spotting, and command STT
/// on a dedicated worker thread (since `cpal::Stream` is `!Send` on some backends).
pub struct VoiceController {
    cmd_tx: Sender<VoiceCommand>,
    state: Arc<Mutex<VoiceState>>,
    muted_for_speech: Arc<AtomicBool>,
}

impl VoiceController {
    pub fn start_with_models_dir(
        models_dir: std::path::PathBuf,
        sink: VoiceEventSink,
    ) -> Self {
        let (cmd_tx, cmd_rx) = mpsc::channel();
        let state = Arc::new(Mutex::new(VoiceState::Disabled));
        let muted = Arc::new(AtomicBool::new(false));

        let state_c = state.clone();
        let muted_c = muted.clone();
        std::thread::Builder::new()
            .name("igris-voice".into())
            .spawn(move || {
                run_voice_worker(cmd_rx, models_dir, state_c, muted_c, sink);
            })
            .expect("spawn voice worker thread");

        Self {
            cmd_tx,
            state,
            muted_for_speech: muted,
        }
    }

    pub fn current_state(&self) -> VoiceState {
        self.state.lock().map(|g| *g).unwrap_or(VoiceState::Error)
    }

    pub fn set_muted_for_speech(&self, muted: bool) {
        self.muted_for_speech.store(muted, Ordering::SeqCst);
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
    muted: Arc<AtomicBool>,
    sink: VoiceEventSink,
) {
    let mut cfg = VoiceConfig::default();
    let mut recognizer: Option<(String, Arc<dyn SpeechRecognizer>)> = None;
    let mut mic: Option<(MicCaptureHandle, Receiver<Vec<f32>>)> = None;
    let mut mode = VoiceState::Disabled;
    let mut vad = VadDetector::new(cfg.vad_threshold, 700, 3500);
    let mut cmd_deadline: Option<Instant> = None;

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

        if let Some((_, ref rx)) = mic {
            match rx.recv_timeout(Duration::from_millis(50)) {
                Ok(chunk) => {
                    if muted.load(Ordering::SeqCst) {
                        vad.reset();
                        continue;
                    }
                    let (outcome, maybe_seg) = vad.push_chunk(&chunk);
                    if outcome == VadOutcome::SegmentComplete {
                        if let Some(seg) = maybe_seg {
                            if let Ok(rec) = ensure_recognizer(&cfg.whisper_model, &mut recognizer) {
                                if mode == VoiceState::ListeningWakeWord {
                                    process_wake_segment(
                                        rec.as_ref(),
                                        &seg,
                                        &cfg,
                                        &mut vad,
                                        &mut mode,
                                        &mut cmd_deadline,
                                        &state_lock,
                                        &sink,
                                    );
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
                    }
                }
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => break,
            }
        }
    }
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
) {
    let Ok(transcript) = rec.transcribe(seg, Some(WAKE_PROMPT), true) else {
        return;
    };
    let m = detect_wake_word(&transcript, &cfg.wake_word);
    if !m.triggered {
        return;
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
            return;
        }
    }

    vad.set_limits(cfg.vad_threshold, 1200, 15_000);
    vad.reset();
    *cmd_deadline = Some(Instant::now() + Duration::from_secs(16));
    *mode = VoiceState::ListeningCommand;
    set_state(state_lock, sink, *mode, None);
}

pub fn handle_command_segment(
    rec: &dyn SpeechRecognizer,
    seg: &[f32],
    _cfg: &VoiceConfig,
    state_lock: &Arc<Mutex<VoiceState>>,
    sink: &VoiceEventSink,
) {
    set_state(state_lock, sink, VoiceState::Transcribing, None);
    match rec.transcribe(seg, Some(WAKE_PROMPT), false) {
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
        let mut vad = VadDetector::new(0.015, 700, 3500);
        let mut mode = VoiceState::ListeningWakeWord;
        let mut deadline = None;
        let state_lock = Arc::new(Mutex::new(mode));
        let events = Arc::new(Mutex::new(Vec::<VoiceEvent>::new()));
        let events_c = events.clone();
        let sink: VoiceEventSink = Arc::new(move |ev| {
            events_c.lock().unwrap().push(ev);
        });

        // 1) Single-breath wake + trailing command emits command immediately and stays in wake mode
        process_wake_segment(
            &rec,
            &[0.1; 1600],
            &cfg,
            &mut vad,
            &mut mode,
            &mut deadline,
            &state_lock,
            &sink,
        );
        assert_eq!(mode, VoiceState::ListeningWakeWord);
        assert!(events
            .lock()
            .unwrap()
            .iter()
            .any(|e| e.kind == "command_transcribed"
                && e.transcript.as_deref() == Some("what time is it")));

        // 2) Bare wake word transitions to ListeningCommand, then command segment transcribes
        events.lock().unwrap().clear();
        process_wake_segment(
            &rec,
            &[0.1; 1600],
            &cfg,
            &mut vad,
            &mut mode,
            &mut deadline,
            &state_lock,
            &sink,
        );
        assert_eq!(mode, VoiceState::ListeningCommand);
        handle_command_segment(&rec, &[0.1; 1600], &cfg, &state_lock, &sink);
        assert!(events
            .lock()
            .unwrap()
            .iter()
            .any(|e| e.kind == "command_transcribed"
                && e.transcript.as_deref() == Some("Create a meeting tomorrow at 3 PM")));
    }
}
