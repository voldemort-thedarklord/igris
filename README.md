# Nova

*(Alternative name idea: **Lumen**)*

A local, privacy-first AI desktop assistant built with **Tauri v2**, **React**, **TypeScript**, **Tailwind CSS v4**, **Ollama**, and **SQLCipher**-encrypted SQLite.

## Features

- **First-Run Ollama Wizard**: Detects the Ollama CLI and local HTTP server (`127.0.0.1:11434`), supports consented silent Windows installer download (`OllamaSetup.exe` with PE header + size verification), inspects RAM/CPU/disk/GPU (`nvidia-smi` + Windows CIM fallback), recommends a tool-capable model tier, verifies disk headroom, and pulls models with live progress & cancel/retry.
- **Intelligent Local Agent & Chat**: Streaming Markdown + syntax-highlighted code blocks with copy button, collapsible tool steps, FTS5 long-term memory retrieval, conversation persistence, and inline **Approve / Edit / Deny** cards.
- **Calendar & Reminders**: Month, week, and day views with recurring events (`RRULE`), color swatches, multi-interval reminders, background 30s notification worker (continues while minimized to tray), `.ics` import/export, and `#[cfg(windows)]` Windows Appointments API sync with automatic `.ics` fallback.
- **Mail Client & AI Tools**: IMAP/SMTP account presets (Gmail, Outlook, Custom) with passwords stored solely in OS Credential Manager, inbox cache, message reader (remote HTML stripped), compose/reply/drafts, and prompt-injection defense (`<untrusted_email>` tag escaping + per-turn tainting).
- **Sandboxed Web Projects**: Embedded `html`, `react-vite`, and `nextjs` templates inside a dedicated workspace directory, strict path-traversal & symlink-escape sandbox, allow-listed `npm` runner (`npm install`, `npm run dev|build|start|lint`), CodeMirror editor, and live localhost preview.
- **Desktop Polish**: System tray (Show/Hide, Quit), close-to-tray, single-instance focus, launch-on-startup (`--minimized`), and live Ollama status banner with a one-click **Start Ollama** button.

## Architecture

```
+-----------------------------------------------------------------------+
|                       React + TypeScript + Vite                       |
|   Sidebar | SetupWizard | ChatView | Calendar | Mail | Projects       |
|   Zustand store | CodeMirror | react-markdown | Tailwind v4 + Poppins |
+-----------------------------------+-----------------------------------+
                                    | Tauri v2 IPC (ts-rs typed bindings)
+-----------------------------------v-----------------------------------+
|                        src-tauri (nova binary)                        |
|  Commands | Tray | Single-Instance | Autostart | 30s Reminder Worker  |
|  Structured JSON Logs (tracing-appender) | #[cfg(windows)] Cal Sync   |
+-----------------------------------+-----------------------------------+
                                    |
+-----------------------------------v-----------------------------------+
|                     crates/nova-core (Pure Rust)                      |
|  SQLCipher DB + Migrations | Keyring SecretStore | Hardware/Tiers     |
|  Ollama HTTP/Stream Client | Agent Loop + ApprovalGate + FTS5 Memory  |
|  Calendar + RRULE + ICS | IMAP/SMTP Mail | Sandboxed Projects + Preview|
+-----------------------------------+-----------------------------------+
                                    |
        +---------------------------+---------------------------+
        v                           v                           v
 Local SQLCipher DB        OS Credential Manager        Local Ollama Daemon
  (AES-256 + WAL)         (Windows Cred Manager)         (127.0.0.1:11434)
```

## Prerequisites & Setup

### Windows (Target Platform)
- **WebView2 Runtime** (pre-installed on Windows 10/11; installer uses `downloadBootstrapper`)
- **Node.js 22+** and **npm**
- **Rust (stable MSVC toolchain)** via `rustup`
- **Visual Studio Build Tools** (Desktop development with C++)
- **Strawberry Perl** (required on Windows to compile `openssl-src` for `rusqlite`'s `bundled-sqlcipher-vendored-openssl`)
- **WiX Toolset / NSIS** (automatically fetched by `tauri build` or installed via winget/chocolatey)

### Linux (Rootless Development Convenience)
On Ubuntu/Debian without `sudo`, `scripts/linux-dev-env.sh` downloads `libwebkit2gtk-4.1-dev`, `libjavascriptcoregtk-4.1-dev`, `libsoup-3.0-dev`, and transitive `.pc` dev headers into `~/.local/devsys` and exports `PKG_CONFIG_PATH`, `LIBRARY_PATH`, and `CPATH`.

```bash
source scripts/linux-dev-env.sh
```

## Development, Test, and Build Commands

```bash
# Install frontend dependencies
npm install

# Run Rust core unit tests & regenerate TypeScript bindings in src/bindings/
cargo test -p nova-core

# Run live Ollama integration tests (requires local Ollama + qwen2.5:3b)
cargo test -p nova-core -- --ignored --nocapture

# Frontend typecheck, Vitest unit tests, and production bundle
npm run typecheck
npm test -- --run
npm run build

# Run desktop app in development mode (on Linux, source scripts/linux-dev-env.sh first)
npm run tauri dev

# Build native Windows MSI and NSIS installers (run on Windows or via GitHub Actions)
npm run tauri build
```

## Security Notes

- **Encrypted Local Storage**: All application data (settings, chat history, memories, notes, calendar events, cached mail, projects metadata) lives in SQLite encrypted via SQLCipher (`PRAGMA key = "x'<256-bit-hex>'"`).
- **OS Keyring Secrets**: The 256-bit DB key (`Nova` / `db-key`) and mail app passwords (`Nova` / `mail:<account_id>`) are stored exclusively in Windows Credential Manager (or Secret Service on Linux) via `keyring`. Secrets are never written to settings, DB tables, or logs.
- **Local-Only Network Policy**: The app never sends telemetry or cloud AI requests. Allowed network traffic is strictly limited to:
  1. `http://127.0.0.1:11434` (local Ollama API)
  2. `https://ollama.com/download/OllamaSetup.exe` and Ollama model registry pulls (only during explicit user-approved setup/model management)
  3. The user's configured IMAP/SMTP servers
- **Agent Approval & Taint Tracking**:
  - `ReadOnly` tools execute automatically.
  - `LowSideEffect` tools prompt unless `auto_approve_low_risk` is enabled.
  - `HighSideEffect` tools (`delete_event`, `create_project`, `write_file`, `run_command`) always prompt.
  - `send_mail` is hard-coded to **always** require explicit user approval.
  - Once untrusted content (emails) enters a turn, the turn is marked **tainted** and all side-effect tools require approval regardless of `auto_approve_low_risk`. Email bodies are wrapped in `<untrusted_email>` tags with inner closing tags escaped.
- **Workspace Sandbox & Allow-Listed Commands**: Project file operations reject empty paths, absolute/UNC/drive paths, `..`, NUL bytes, NTFS Alternate Data Streams (`:`), Windows reserved device names (`CON`, `NUL`, `COM1`, etc.), and symlink escapes. Command execution invokes `npm` directly (no shell) and allows only `npm install [<valid-pkg>...]` and `npm run dev|build|start|lint`.

## Windows Calendar Sync Status

Nova includes a `#[cfg(windows)]` integration using `Windows.ApplicationModel.Appointments.AppointmentManager::RequestStoreAsync(AppCalendarsReadWrite)`. On Windows, unpackaged desktop executables without an MSIX package identity typically receive an access/identity error from WinRT `AppointmentManager`. When that occurs, Nova reports `SyncUnavailable` cleanly and falls back to **Import `.ics`**, **Export `.ics`**, and **Open in Windows Calendar** (which writes a temporary `.ics` and opens it with Windows' default calendar handler).

## Assumptions

- **Target vs. Host Platform**: Target deliverable is Windows (`x86_64-pc-windows-msvc`), developed on Linux (`x86_64-unknown-linux-gnu`) without `sudo`.
- **Single-User Desktop Profile**: One local encrypted database per OS user profile.
- **Mail Authentication**: IMAP/SMTP uses app passwords; OAuth2 browser flows are out of scope.
- **Ollama Models**: Tool-calling catalog models (`qwen2.5:*`, `llama3.1:8b`, `llama3.2:3b`) are recommended; a bounded whole-content fallback parser also supports small models (like `qwen2.5-coder:3b`) that emit `<tool_call>` or single fenced JSON blocks.

## Known Limitations

- **Windows-Only Paths Verified via CI Only**: Cross-checking `x86_64-pc-windows-msvc` from Linux with `cargo-xwin` failed during `openssl-src` configure because Linux `perl` rejects `VC-WIN64A` Windows path generation (`nmake` is also Windows-only). Native Windows compilation and MSI/NSIS installer generation are configured in `.github/workflows/windows-build.yml` (`windows-latest`).
- **Outlook Consumer Basic Auth**: Microsoft deprecated basic/app-password IMAP/SMTP authentication on personal Outlook.com accounts in favor of OAuth2; Gmail (with App Passwords) and standard IMAP/SMTP servers work directly.
- **Windows `AdapterRAM` 4 GiB Cap**: WMI `Win32_VideoController.AdapterRAM` is a 32-bit value capped at 4 GiB; non-NVIDIA GPUs fall back to system RAM for tier recommendations.
- **Mail Sync Scope**: Syncs the latest 100 messages from `INBOX` only.
- **Delete Project Behavior**: Deleting a project in the UI removes its database record and stops any running dev server, while keeping files on disk in the workspace folder so user code is never silently destroyed.
- **Bundle Size**: Frontend JS bundle is ~1.3 MB unsplit (due to bundled CodeMirror + highlight.js + markdown).

## Verification Matrix

| Check | Status | Environment |
| --- | --- | --- |
| `cargo test -p nova-core` (73 unit tests) | Passed | Linux (`x86_64-unknown-linux-gnu`) |
| `live_ollama_lists_models` | Passed | Local Ollama 0.24 |
| `live_agent_calls_get_datetime_with_qwen` (`qwen2.5:3b` & `qwen2.5-coder:3b`) | Passed | Local Ollama 0.24 |
| `live_agent_creates_html_project` (`qwen2.5:3b`) | Passed | Local Ollama 0.24 |
| `npm run typecheck` (`tsc --noEmit`) | Passed | Node v26.7.0 |
| `npm test -- --run` (5 Vitest suites) | Passed | jsdom + React Testing Library |
| `npm run build` (`vite build` + bundled Poppins) | Passed | Vite 7.3.8 |
| `cargo build -p nova` & `npm run tauri dev` smoke launch | Passed | Linux + `scripts/linux-dev-env.sh` |
| `cargo xwin check --target x86_64-pc-windows-msvc -p nova` | Blocked (`openssl-src` needs Windows Perl/nmake) | Linux host |
| Windows MSI / NSIS build & `#[cfg(windows)]` runtime | Configured in `.github/workflows/windows-build.yml` (unexecuted locally) | `windows-latest` CI |
