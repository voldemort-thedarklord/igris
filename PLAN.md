# Igris — Implementation Plan

Igris is a local, privacy-first AI desktop assistant (originally scaffolded as Nova) built with Tauri v2 (Rust), React + TypeScript + Vite + Tailwind CSS v4, Ollama, local voice/wake-word pipelines, and SQLCipher-encrypted SQLite backed by OS keyring secret storage.

## Architecture & Repository Layout

- `crates/igris-core/`: Pure Rust core crate (Tauri-free) containing:
  - Encrypted SQLite (`rusqlite` with `bundled-sqlcipher-vendored-openssl`) and versioned migrations
  - Secret store (`keyring` crate on Windows/Linux/macOS + in-memory test double)
  - Hardware detection (`sysinfo`, `nvidia-smi`, Windows CIM fallback) and model tier picker
  - Ollama HTTP/stream client and Windows installer orchestration
  - Agent loop with tool calling, approval gates, taint tracking, FTS5/LIKE memory, notes, and chat persistence
  - Calendar CRUD, recurrence expansion, ICS import/export, and reminder evaluation
  - Mail IMAP/SMTP clients, thread normalization, MIME parsing, and prompt-injection defense
  - Web project workspace sandbox, templates, allow-listed npm runner, and static preview server
  - `ts-rs` bindings exported directly to `src/bindings/`
- `src-tauri/`: Tauri v2 desktop wrapper (`igris`) with typed IPC commands, structured daily-rolling logging, tray, single-instance, autostart, background reminder worker, background wake-word/voice controller, and `#[cfg(windows)]` Windows Calendar sync (`AppointmentManager`).
- `src/`: React 19 + TypeScript + Tailwind v4 UI with bundled `@fontsource/poppins` font, dark theme (`#0B0B0C`), Zustand state, Markdown + CodeMirror, and Vitest unit tests.
- `scripts/linux-dev-env.sh`: Rootless Linux dev environment helper for WebKitGTK/libsoup pkg-config setup.
- `.github/workflows/windows-build.yml`: GitHub Actions workflow for `windows-latest` full test, build, and MSI/NSIS packaging.

## Milestones

1. **M1 — App skeleton**: Workspace setup, Tauri v2 + React + Tailwind v4 + Poppins, SQLCipher DB + migrations + keyring, typed IPC command layer (`ts-rs`), structured logging, Linux dev-env & Windows cross-check evaluation.
2. **M2 — Ollama setup wizard**: Ollama CLI/HTTP detection, consented Windows installer download + verification, hardware detection (RAM/CPU/disk/GPU), model tier picker, `/api/pull` live progress bar, Settings -> Models management.
3. **M3 — Chat + intelligent agent**: Streaming chat UI, Markdown/code blocks, Ollama tool-calling loop, collapsible tool steps, approval cards (Approve/Edit/Deny) + auto-approve low-risk setting + untrusted taint rule, FTS5 long-term memory, notes/datetime/memory tools.
4. **M4 — Calendar**: Month/week/day views, event CRUD with colors/reminders/RRULE recurrence, native toast reminders (background loop), `.ics` import/export, `#[cfg(windows)]` Windows Calendar Appointments API with documented ICS fallback, calendar agent tools.
5. **M5 — Mail system**: Gmail/Outlook/Custom IMAP+SMTP with keyring credentials, inbox/reader/compose/reply/drafts, `search_mail`/`read_mail`/`summarize_thread`/`draft_reply`/`send_mail` (always requires approval), `<untrusted_email>` escaping and tainting.
6. **M6 — Web projects**: Sandboxed workspace (`..`, ADS, reserved names, symlink escape blocked), embedded templates (`html`, `react-vite`, `nextjs`), allow-listed `npm` runner, static + dev server live preview, file tree, CodeMirror editor, project agent tools.
7. **M7 — Polish & delivery**: System tray (show/hide/quit), close-to-tray, single-instance, autostart (`--minimized`), global Ollama status poll with "Start Ollama", app icons, Windows installer bundle config, CI workflow, comprehensive tests, and final `README.md`.

8. **M8 — Rename to Igris + Background Wake Word & Local Voice Communication**: Rename workspace/crate/bundle identity to `Igris`, add local `cpal` mic capture + adaptive VAD, Whisper (`whisper-rs` / `ggml`) wake-word (`"Hey Igris"`) & speech-to-text, OS-native local TTS with echo suppression, persistent background tray loop, Voice status bar, Settings -> Voice management, and Chat PTT/TTS controls.

## Verification Strategy

1. `cargo test -p igris-core` runs and passes on Linux after every milestone.
2. `npm run typecheck && npm test -- --run && npm run build` runs and passes after every milestone.
3. Live Tauri app smoke testing on Linux via `scripts/linux-dev-env.sh` + live Ollama (`qwen2.5-coder:3b`) ignored integration tests.
4. Windows cross-compile check attempt via `cargo-xwin` + NSIS, plus full `windows-latest` CI workflow for native MSI/NSIS builds.
