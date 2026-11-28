# Nova

*(Alternative name idea: **Lumen**)*

A local, privacy-first AI desktop assistant built with Tauri v2, React, TypeScript, Tailwind CSS, Ollama, and SQLCipher-encrypted SQLite.

## Assumptions

- **Target vs. Host Platform**: The target deliverable is a Windows desktop application (`x86_64-pc-windows-msvc`), developed and verified on a Linux host without `sudo`. Windows-specific integrations (Credential Manager native API, Windows Appointments API, NSIS/MSI packaging, `CREATE_NO_WINDOW` process flags) are guarded with `#[cfg(windows)]` and documented honestly alongside verification status.
- **Local AI Engine**: Ollama (`http://127.0.0.1:11434` by default, configurable in Settings) is the sole AI backend. Tool-calling models (e.g., `qwen2.5` / `llama3.1` / `llama3.2` families) are recommended by hardware tier.
- **Credentials & Encryption**: All secrets (database encryption key, mail account passwords) are stored exclusively in the OS keyring (`keyring` crate; Windows Credential Manager on Windows) under service `Nova`, never in plaintext files, SQLite settings, or logs.
- **Local-Only Network Policy**: Outbound network traffic is restricted strictly to downloading Ollama / models from `ollama.com` / local Ollama daemon and connecting to the user's configured IMAP/SMTP mail servers.
- **Mail Auth**: IMAP/SMTP accounts use app passwords (no OAuth2 browser flow). Note that Microsoft has deprecated basic/app-password auth on personal Outlook.com accounts in favor of OAuth2; custom or enterprise/IMAP-enabled servers work normally.

*(Additional implementation details, architecture diagram, setup instructions, security notes, and known limitations will be completed through Milestone 7.)*
