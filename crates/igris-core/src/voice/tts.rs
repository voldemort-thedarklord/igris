use std::process::{Child, Command, Stdio};
use std::sync::Mutex;

use crate::error::{AppError, AppResult};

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

#[derive(Default)]
pub struct SpeechSynthesizer {
    active_child: Mutex<Option<Child>>,
}

impl SpeechSynthesizer {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn stop(&self) {
        if let Ok(mut guard) = self.active_child.lock() {
            if let Some(mut child) = guard.take() {
                let _ = child.kill();
                let _ = child.wait();
            }
        }
    }

    /// Speaks `text` synchronously (blocks until finished or stopped via `stop()`).
    pub fn speak_blocking(&self, text: &str) -> AppResult<()> {
        let clean = sanitize_for_speech(text);
        if clean.is_empty() {
            return Ok(());
        }

        self.stop();

        #[cfg(windows)]
        {
            use std::io::Write;
            use std::os::windows::process::CommandExt;
            let script = r#"
Add-Type -AssemblyName System.Speech
$synth = New-Object System.Speech.Synthesis.SpeechSynthesizer
$voice = $synth.GetInstalledVoices() | Where-Object { $_.VoiceInfo.Gender -eq 'Female' } | Select-Object -First 1
if ($voice) { $synth.SelectVoice($voice.VoiceInfo.Name) }
$synth.Rate = 1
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
            {
                let mut guard = self
                    .active_child
                    .lock()
                    .map_err(|_| AppError::internal("TTS lock poisoned"))?;
                *guard = Some(child);
            }
        }

        #[cfg(target_os = "linux")]
        {
            let child = spawn_linux_tts(&clean)?;
            let mut guard = self
                .active_child
                .lock()
                .map_err(|_| AppError::internal("TTS lock poisoned"))?;
            *guard = Some(child);
        }

        #[cfg(target_os = "macos")]
        {
            let child = Command::new("say")
                .arg(&clean)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .map_err(|e| AppError::io(format!("Failed to start macOS TTS: {e}")))?;
            let mut guard = self
                .active_child
                .lock()
                .map_err(|_| AppError::internal("TTS lock poisoned"))?;
            *guard = Some(child);
        }

        // Poll wait so `stop()` can interrupt cleanly without holding the mutex across wait()
        loop {
            let done = {
                let mut guard = self
                    .active_child
                    .lock()
                    .map_err(|_| AppError::internal("TTS lock poisoned"))?;
                match guard.as_mut() {
                    None => true,
                    Some(child) => match child.try_wait() {
                        Ok(Some(_)) | Err(_) => {
                            *guard = None;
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

#[cfg(target_os = "linux")]
fn spawn_linux_tts(clean: &str) -> AppResult<Child> {
    // Prefer espeak-ng, then espeak, then spd-say
    for (bin, args) in [
        ("espeak-ng", vec!["-v", "en+f3", "-s", "168", "-p", "55", clean]),
        ("espeak", vec!["-v", "en+f3", "-s", "168", "-p", "55", clean]),
        ("spd-say", vec!["--wait", clean]),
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
}
