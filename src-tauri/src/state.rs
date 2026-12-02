use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, RwLock};

use igris_core::agent::approval::ApprovalDecisionPayload;
use igris_core::agent::tools::{register_core_tools, ToolContext, ToolRegistry};
use igris_core::calendar::tools::register_calendar_tools;
use igris_core::db::{reset_corrupt_database, Database};
use igris_core::error::{AppError, AppResult, ErrorKind};
use igris_core::mail::tools::register_mail_tools;
use igris_core::projects::commands::ProjectProcessManager;
use igris_core::projects::preview_server::StaticPreviewManager;
use igris_core::projects::terminal::ProjectTerminalManager;
use igris_core::projects::tools::register_project_tools;
use igris_core::secrets::{KeyringStore, SecretStore};
use igris_core::settings::get_setting;
use igris_core::voice::engine::VoiceController;
use igris_core::voice::tts::SpeechSynthesizer;
use igris_core::voice::{VoiceConfig, VoiceModelProgressEvent};
use tokio::sync::{oneshot, watch, Mutex};
use tracing_appender::non_blocking::WorkerGuard;

#[derive(Debug, Clone)]
pub struct ActiveDownloadEntry {
    pub model_id: String,
    pub cancel_tx: watch::Sender<bool>,
    pub progress: Arc<std::sync::Mutex<VoiceModelProgressEvent>>,
    pub done_rx: watch::Receiver<Option<Result<(), AppError>>>,
}

pub struct ActiveChatTurn {
    pub run_id: String,
    pub cancel_tx: watch::Sender<bool>,
    pub abort_handle: tokio::task::AbortHandle,
}

/// Shared application state managed by Tauri.
pub struct AppState {
    pub db: RwLock<Option<Database>>,
    pub db_error: RwLock<Option<AppError>>,
    pub secrets: Arc<dyn SecretStore>,
    pub db_path: PathBuf,
    pub log_dir: PathBuf,
    pub models_dir: PathBuf,
    pub tts_dir: PathBuf,
    pub default_workspace_dir: PathBuf,
    pub pull_cancel: Arc<Mutex<Option<watch::Sender<bool>>>>,
    pub active_whisper_download: Arc<Mutex<Option<ActiveDownloadEntry>>>,
    pub active_tts_download: Arc<Mutex<Option<ActiveDownloadEntry>>>,
    pub chat_cancels: Arc<Mutex<HashMap<String, ActiveChatTurn>>>,
    pub pending_approvals: Arc<Mutex<HashMap<String, oneshot::Sender<ApprovalDecisionPayload>>>>,
    pub proc_mgr: Arc<ProjectProcessManager>,
    pub preview_mgr: Arc<StaticPreviewManager>,
    pub terminal_mgr: Arc<ProjectTerminalManager>,
    pub project_ai_cancels: Arc<Mutex<HashMap<String, watch::Sender<bool>>>>,
    pub voice_ctrl: Arc<VoiceController>,
    pub tts: Arc<SpeechSynthesizer>,
    pub active_voice_conversation_id: Arc<Mutex<Option<String>>>,
    pub _log_guard: Option<WorkerGuard>,
}

impl AppState {
    pub fn init(
        db_path: PathBuf,
        log_dir: PathBuf,
        models_dir: PathBuf,
        tts_dir: PathBuf,
        default_workspace_dir: PathBuf,
        voice_ctrl: Arc<VoiceController>,
        log_guard: Option<WorkerGuard>,
    ) -> Self {
        let secrets: Arc<dyn SecretStore> = Arc::new(KeyringStore);
        let (db, db_error) = match Database::open(&db_path, secrets.as_ref()) {
            Ok(db) => (Some(db), None),
            Err(err) => {
                tracing::error!(kind = ?err.kind, error = %err.message, "Failed to open encrypted database");
                (None, Some(err))
            }
        };

        Self {
            db: RwLock::new(db),
            db_error: RwLock::new(db_error),
            secrets,
            db_path,
            log_dir,
            models_dir,
            tts_dir: tts_dir.clone(),
            default_workspace_dir,
            pull_cancel: Arc::new(Mutex::new(None)),
            active_whisper_download: Arc::new(Mutex::new(None)),
            active_tts_download: Arc::new(Mutex::new(None)),
            chat_cancels: Arc::new(Mutex::new(HashMap::new())),
            pending_approvals: Arc::new(Mutex::new(HashMap::new())),
            proc_mgr: Arc::new(ProjectProcessManager::new()),
            preview_mgr: Arc::new(StaticPreviewManager::new()),
            terminal_mgr: Arc::new(ProjectTerminalManager::new()),
            project_ai_cancels: Arc::new(Mutex::new(HashMap::new())),
            voice_ctrl,
            tts: Arc::new(SpeechSynthesizer::with_tts_dir(tts_dir)),
            active_voice_conversation_id: Arc::new(Mutex::new(None)),
            _log_guard: log_guard,
        }
    }

    pub fn require_db(&self) -> AppResult<Database> {
        if let Some(err) = self
            .db_error
            .read()
            .map_err(|_| AppError::internal("db_error lock poisoned"))?
            .clone()
        {
            return Err(err);
        }
        self.db
            .read()
            .map_err(|_| AppError::internal("db lock poisoned"))?
            .clone()
            .ok_or_else(|| AppError::new(ErrorKind::Database, "Database is not initialized"))
    }

    pub fn reset_database(&self) -> AppResult<()> {
        reset_corrupt_database(&self.db_path, self.secrets.as_ref())?;
        let new_db = Database::open(&self.db_path, self.secrets.as_ref())?;
        *self
            .db
            .write()
            .map_err(|_| AppError::internal("db lock poisoned"))? = Some(new_db);
        *self
            .db_error
            .write()
            .map_err(|_| AppError::internal("db_error lock poisoned"))? = None;
        Ok(())
    }

    pub fn build_tool_context(&self, db: Database, workspace_dir: PathBuf) -> ToolContext {
        ToolContext {
            db,
            secrets: self.secrets.clone(),
            workspace_dir: Some(workspace_dir),
        }
    }

    pub fn build_tool_registry(&self) -> ToolRegistry {
        let mut reg = ToolRegistry::new();
        register_core_tools(&mut reg);
        register_calendar_tools(&mut reg);
        register_mail_tools(&mut reg);
        register_project_tools(&mut reg, self.proc_mgr.clone(), self.preview_mgr.clone());
        igris_core::integrations::register_integration_tools(&mut reg);
        reg
    }
}

pub fn load_voice_config_sync(db: &Database) -> VoiceConfig {
    get_setting(db, "voice_config")
        .ok()
        .flatten()
        .and_then(|v| serde_json::from_value::<VoiceConfig>(v).ok())
        .unwrap_or_default()
}
