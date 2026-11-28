# Igris

A local, privacy-first AI desktop assistant with background wake-word detection (`"Hey Igris"`) and local voice communication, built with **Tauri v2**, **React**, **TypeScript**, **Tailwind CSS v4**, **Ollama**, **whisper.cpp** (`whisper-rs` + `cpal`), and **SQLCipher**-encrypted SQLite.

## Features

- **Background Wake Word & Local Voice Communication**:
  - Continuous low-overhead background microphone listener (`cpal`) + adaptive VAD + local `whisper.cpp` STT (`tiny.en` 32 MB / `base.en` 60 MB), running even while minimized to the system tray.
  - Detects `"Hey Igris"` (and single-breath commands like `"Hey Igris, what time is it?"`), plays a subtle chime, dispatches to the local agent, and speaks concise answers aloud via local TTS (`espeak-ng` / `espeak` / `spd-say` on Linux, `System.Speech` on Windows, `say` on macOS) with mic mute-during-speech echo protection.
  - Push-to-Talk microphone button, per-message Read Aloud, Auto-Speak toggle, and tray **Toggle Wake Word** shortcut.
- **First-Run Ollama Wizard**: Detects the Ollama CLI and local HTTP server (`127.0.0.1:11434`), supports consented silent Windows installer download (`OllamaSetup.exe` with PE header + size verification), inspects RAM/CPU/disk/GPU (`nvidia-smi` + Windows CIM fallback), recommends a tool-capable model tier, verifies disk headroom, and pulls models with live progress & cancel/retry.
- **Intelligent Local Agent & Chat**: Streaming Markdown + syntax-highlighted code blocks with copy button, collapsible tool steps, FTS5 long-term memory retrieval, conversation persistence, and inline **Approve / Edit / Deny** cards (approval cards always surface the window during voice turns and are never bypassed).
- **Calendar & Reminders**: Month, week, and day views with recurring events (`RRULE`), color swatches, multi-interval reminders, background 30s notification worker, `.ics` import/export, and `#[cfg(windows)]` Windows Appointments API sync with automatic `.ics` fallback.
- **Mail Client & AI Tools**: IMAP/SMTP account presets (Gmail, Outlook, Custom) with passwords stored solely in OS Credential Manager, inbox cache, message reader (remote HTML stripped), compose/reply/drafts, and prompt-injection defense (`<untrusted_email>` tag escaping + per-turn tainting).
- **Sandboxed Web Projects**: Embedded `html`, `react-vite`, and `nextjs` templates inside a dedicated workspace directory, strict path-traversal & symlink-escape sandbox, allow-listed `npm` runner (`npm install`, `npm run dev|build|start|lint`), CodeMirror editor, and live localhost preview.
- **Desktop Polish**: System tray (Show/Hide, Toggle Wake Word, Quit), close-to-tray, single-instance focus, launch-on-startup (`--minimized`), and live Ollama status banner with a one-click **Start Ollama** button.

## Architecture

```
+-----------------------------------------------------------------------+
|                       React + TypeScript + Vite                       |
|   Sidebar | VoiceBar | SetupWizard | Chat | Calendar | Mail | Projects|
|   Zustand store | CodeMirror | react-markdown | Tailwind v4 + Poppins |
+-----------------------------------+-----------------------------------+
                                    | Tauri v2 IPC (ts-rs typed bindings)
+-----------------------------------v-----------------------------------+
|                        src-tauri (igris binary)                       |
|  Commands | Tray | Single-Instance | Autostart | Voice Bridge         |
|  30s Reminder Worker | JSON Logs | #[cfg(windows)] Cal Sync           |
+-----------------------------------+-----------------------------------+
                                    |
+-----------------------------------v-----------------------------------+
|                    crates/igris-core (Pure Rust)                      |
|  SQLCipher DB + Migrations | Keyring SecretStore | Hardware/Tiers     |
|  Voice (cpal + VAD + whisper-rs STT + Wake Word + local TTS)          |
|  Ollama HTTP/Stream Client | Agent Loop + ApprovalGate + FTS5 Memory  |
|  Calendar + RRULE + ICS | IMAP/SMTP Mail | Sandboxed Projects + Preview|
+-----------------------------------+-----------------------------------+
                                    |
     +------------------------------+------------------------------+
     v                              v                              v
Local SQLCipher DB         OS Credential Manager         Local Ollama + Mic
 (AES-256 + WAL)          (Keyring / Cred Manager)        (100% Offline)
```

## Prerequisites & Setup

### Linux
- Runtime dependencies: `webkit2gtk-4.1`, `libsoup-3.0`, `libasound2`, `libclang`, `cmake`, `espeak-ng` or `espeak` (for local TTS), `ollama`.
- On Ubuntu/Debian without `sudo`, `scripts/linux-dev-env.sh` downloads missing `-dev` headers into `~/.local/devsys`, links `libclang.so`, and exports `PKG_CONFIG_PATH`, `LIBRARY_PATH`, `CPATH`, `LIBCLANG_PATH`, and `CMAKE_POLICY_VERSION_MINIMUM=3.5`.

```bash
source scripts/linux-dev-env.sh
```

### Windows (Target Platform)
- **WebView2 Runtime**, **Node.js 22+**, **Rust (stable MSVC)**, **Visual Studio Build Tools (C++)**
- **Strawberry Perl** (for `bundled-sqlcipher-vendored-openssl`)
- **LLVM (`libclang`)** + **CMake** (for `whisper-rs` / `whisper.cpp`)

## Development, Test, and Build Commands

```bash
# On Linux without sudo, always source the dev env first
source scripts/linux-dev-env.sh

# Install frontend dependencies
npm install

# Run Rust core unit tests & regenerate TypeScript bindings in src/bindings/
cargo test -p igris-core

# Run live Ollama + live Whisper end-to-end tests
cargo test -p igris-core -- --ignored --nocapture

# Frontend typecheck, Vitest unit tests, and production bundle
npm run typecheck
npm test -- --run
npm run build

# Run desktop app in development mode (Linux or Windows)
npm run tauri dev

# Build Linux binary without bundler, or Windows MSI + NSIS on Windows
npm run tauri build -- --no-bundle   # Linux binary
npm run tauri build                 # Windows MSI + NSIS
```

## Security Notes

- **Encrypted Local Storage**: All application data lives in SQLite encrypted via SQLCipher (`PRAGMA key = "x'<256-bit-hex>'"`).
- **OS Keyring Secrets**: The 256-bit DB key (`Igris` / `db-key`) and mail app passwords (`Igris` / `mail:<account_id>`) are stored exclusively in the OS credential store via `keyring`.
- **100% Local Voice**: Microphone capture (`cpal`), VAD, wake-word detection, Whisper STT (`whisper.cpp`), and TTS all run locally on your machine. No audio ever leaves the device.
- **Local-Only Network Policy**: Allowed network traffic is strictly limited to `http://127.0.0.1:11434` (local Ollama), explicit user-initiated downloads (`OllamaSetup.exe`, Ollama models, Hugging Face `whisper.cpp` GGML models), and the user's configured IMAP/SMTP servers.
- **Agent Approval & Taint Tracking**: Side-effecting tools respect `ReadOnly` / `LowSideEffect` / `HighSideEffect` risk tiers, `send_mail` always requires approval, and `<untrusted_email>` content taints the turn. Voice-triggered approvals bring the window to the foreground and ask you to approve on screen.
- **Workspace Sandbox**: Project file operations block `..`, absolute/UNC/drive paths, NUL bytes, ADS (`:`), Windows reserved names, and symlink escapes; command execution allows only allow-listed `npm` commands without a shell.

## Verification Matrix

| Check | Status | Environment |
| --- | --- | --- |
| `cargo test -p igris-core` (87 unit tests incl. VAD, wake word, TTS sanitizer, sandbox, SQLCipher, agent) | Passed | Linux (`x86_64-unknown-linux-gnu`) |
| `live_whisper_transcribes_espeak_hey_igris` (real audio `"Hey Igris, what time is it?"` → `tiny.en`) | Passed | Linux + `espeak` + `ffmpeg` + `whisper-rs` |
| `live_ollama_lists_models`, `live_agent_calls_get_datetime_with_qwen`, `live_agent_creates_html_project` | Passed | Local Ollama (`qwen2.5:3b`) |
| `cargo build -p igris` & `npm run tauri dev` smoke launch | Passed | Linux + `scripts/linux-dev-env.sh` |
| `npm run typecheck`, `npm test -- --run` (6 Vitest suites), `npm run build` | Passed | Node v26.7.0 + Vite |
| Windows MSI / NSIS build & `#[cfg(windows)]` runtime | Configured in `.github/workflows/windows-build.yml` (unexecuted locally) | `windows-latest` CI |
