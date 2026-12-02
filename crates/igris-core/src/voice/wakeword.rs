use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WakeWordMatch {
    pub triggered: bool,
    pub matched_phrase: Option<String>,
    pub trailing_command: Option<String>,
}

const GREETINGS: &[&str] = &["hey", "hay", "hi", "ok", "okay"];

/// Exact and common Whisper phonetic spellings of "igris" (when paired with a greeting or standalone).
const STRICT_NAME_VARIANTS: &[&str] = &[
    "igris", "igres", "egris", "igras", "igrys", "aigris", "eegris", "igress", "igrus",
];

/// Broader phonetic variants accepted ONLY immediately following a greeting token ("hey <x>").
const GREETING_PAIR_VARIANTS: &[&str] = &[
    "igris", "igres", "egris", "igras", "igrys", "aigris", "eegris", "igress", "igrus", "igriss",
    "iris", "egress", "idris",
];

/// Normalizes a Whisper transcript: removes bracketed noise tags like `[BLANK_AUDIO]`,
/// strips punctuation except apostrophes, and lowercases whitespace-separated tokens.
pub fn normalize_transcript(raw: &str) -> String {
    let mut cleaned = String::with_capacity(raw.len());
    let mut skip_bracket: Option<char> = None;

    for ch in raw.chars() {
        if let Some(close) = skip_bracket {
            if ch == close {
                skip_bracket = None;
            }
            continue;
        }
        match ch {
            '[' => skip_bracket = Some(']'),
            '(' => skip_bracket = Some(')'),
            '*' => {}
            _ => cleaned.push(ch),
        }
    }

    cleaned
        .split_whitespace()
        .map(|w| {
            w.trim_matches(|c: char| !c.is_alphanumeric() && c != '\'')
                .to_ascii_lowercase()
        })
        .filter(|w| !w.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

fn levenshtein(a: &str, b: &str) -> usize {
    let a_bytes = a.as_bytes();
    let b_bytes = b.as_bytes();
    let mut prev: Vec<usize> = (0..=b_bytes.len()).collect();
    let mut curr = vec![0usize; b_bytes.len() + 1];

    for (i, &ca) in a_bytes.iter().enumerate() {
        curr[0] = i + 1;
        for (j, &cb) in b_bytes.iter().enumerate() {
            let cost = usize::from(ca != cb);
            curr[j + 1] = (prev[j + 1] + 1).min(curr[j] + 1).min(prev[j] + cost);
        }
        std::mem::swap(&mut prev, &mut curr);
    }
    prev[b_bytes.len()]
}

fn is_name_token(token: &str, custom_name: &str, with_greeting: bool) -> bool {
    if token == custom_name {
        return true;
    }
    if custom_name == "igris" && STRICT_NAME_VARIANTS.contains(&token) {
        return true;
    }
    if levenshtein(token, custom_name) <= 1 && token.len() >= 5 {
        return true;
    }
    if with_greeting && custom_name == "igris" && GREETING_PAIR_VARIANTS.contains(&token) {
        return true;
    }
    false
}

/// Detects the wake word (default `"hey igris"`) in a raw STT transcript and extracts
/// any trailing spoken command (e.g. `"Hey Igris, what time is it?"` -> `"what time is it"`).
pub fn detect_wake_word(raw_transcript: &str, configured_wake_phrase: &str) -> WakeWordMatch {
    detect_wake_word_inner(raw_transcript, configured_wake_phrase, true)
}

/// Strict wake-word detector used during active TTS playback for barge-in interruption:
/// requires a multi-word greeting+name (`"Hey Igris"`) or the full configured wake phrase,
/// ignoring bare standalone `"igris"` so Igris cannot self-interrupt while saying its own name.
pub fn detect_wake_word_strict(raw_transcript: &str, configured_wake_phrase: &str) -> WakeWordMatch {
    detect_wake_word_inner(raw_transcript, configured_wake_phrase, false)
}

/// Returns true when the trailing words after a barge-in wake word simply ask Igris to stop talking
/// (e.g. `"Hey Igris, stop"` / `"Hey Igris, quiet"`).
pub fn is_stop_only_command(cmd: &str) -> bool {
    let norm = normalize_transcript(cmd);
    matches!(
        norm.as_str(),
        "stop"
            | "quiet"
            | "be quiet"
            | "shut up"
            | "cancel"
            | "silence"
            | "never mind"
            | "nevermind"
            | "stop talking"
            | "stop speaking"
    )
}

fn detect_wake_word_inner(
    raw_transcript: &str,
    configured_wake_phrase: &str,
    allow_bare_name: bool,
) -> WakeWordMatch {
    let norm = normalize_transcript(raw_transcript);
    if norm.is_empty() {
        return WakeWordMatch {
            triggered: false,
            matched_phrase: None,
            trailing_command: None,
        };
    }

    let words: Vec<&str> = norm.split_whitespace().collect();
    let wake_norm = normalize_transcript(configured_wake_phrase);
    let wake_words: Vec<&str> = wake_norm.split_whitespace().collect();
    let custom_name = wake_words.last().copied().unwrap_or("igris");

    // 1) Check exact configured multi-word phrase (e.g., custom wake word)
    if !wake_words.is_empty() && words.len() >= wake_words.len() {
        for start in 0..=words.len() - wake_words.len() {
            if words[start..start + wake_words.len()] == wake_words[..] {
                let tail = words[start + wake_words.len()..].join(" ");
                return WakeWordMatch {
                    triggered: true,
                    matched_phrase: Some(wake_words.join(" ")),
                    trailing_command: (!tail.is_empty()).then_some(tail),
                };
            }
        }
    }

    // 2) Greeting + Igris (or phonetic variant)
    if words.len() >= 2 {
        for start in 0..words.len() - 1 {
            if GREETINGS.contains(&words[start])
                && is_name_token(words[start + 1], custom_name, true)
            {
                let matched = format!("{} {}", words[start], words[start + 1]);
                let tail = words[start + 2..].join(" ");
                return WakeWordMatch {
                    triggered: true,
                    matched_phrase: Some(matched),
                    trailing_command: (!tail.is_empty()).then_some(tail),
                };
            }
        }
    }

    // 3) Standalone single-word wake only when a 1-word wake phrase is explicitly configured
    if allow_bare_name && wake_words.len() == 1 {
        for (idx, &w) in words.iter().enumerate() {
            if is_name_token(w, custom_name, false) {
                let tail = words[idx + 1..].join(" ");
                return WakeWordMatch {
                    triggered: true,
                    matched_phrase: Some(w.to_string()),
                    trailing_command: (!tail.is_empty()).then_some(tail),
                };
            }
        }
    }

    WakeWordMatch {
        triggered: false,
        matched_phrase: None,
        trailing_command: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_exact_and_trailing_command() {
        let m = detect_wake_word("Hey Igris, what time is it?", "hey igris");
        assert!(m.triggered);
        assert_eq!(m.matched_phrase.as_deref(), Some("hey igris"));
        assert_eq!(m.trailing_command.as_deref(), Some("what time is it"));
    }

    #[test]
    fn detects_greeting_paired_and_fuzzy_whisper_variants() {
        assert!(!detect_wake_word("Igris!", "hey igris").triggered);
        assert!(detect_wake_word("Igris!", "igris").triggered);
        assert!(detect_wake_word("Hey Igris", "hey igris").triggered);
        assert!(detect_wake_word("Hey Egris, open my calendar", "hey igris").triggered);
        // "Hey Iris" is accepted when paired with greeting because Whisper often maps Igris -> Iris
        let m = detect_wake_word("Hey Iris check my mail", "hey igris");
        assert!(m.triggered);
        assert_eq!(m.trailing_command.as_deref(), Some("check my mail"));
    }

    #[test]
    fn rejects_blank_audio_and_unrelated_false_positives() {
        assert!(!detect_wake_word("[BLANK_AUDIO] (music)", "hey igris").triggered);
        assert!(!detect_wake_word("The iris flower is purple.", "hey igris").triggered);
        assert!(!detect_wake_word("I agree with that plan.", "hey igris").triggered);
        assert!(!detect_wake_word("Okay agree", "hey igris").triggered);
        assert!(!detect_wake_word("Hey eagles", "hey igris").triggered);
        assert!(!detect_wake_word("Hello Igor", "hey igris").triggered);
        assert!(!detect_wake_word("Hey Igris", "computer").triggered);
    }

    #[test]
    fn strict_wake_word_for_barge_in_ignores_bare_name_and_triggers_on_hey_igris() {
        assert!(!detect_wake_word_strict("I am Igris, your assistant.", "hey igris").triggered);
        let m = detect_wake_word_strict("Hey Igris, stop", "hey igris");
        assert!(m.triggered);
        assert_eq!(m.matched_phrase.as_deref(), Some("hey igris"));
        assert!(is_stop_only_command(m.trailing_command.as_deref().unwrap()));

        let ask = detect_wake_word_strict("Hey Igris what time is it", "hey igris");
        assert!(ask.triggered);
        assert!(!is_stop_only_command(ask.trailing_command.as_deref().unwrap()));
    }
}
