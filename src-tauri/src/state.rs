use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, RwLock};

use nova_core::agent::approval::ApprovalDecisionPayload;
use nova_core::agent::tools::{register_core_tools, ToolContext, ToolRegistry};
use nova_core::calendar::tools::register_calendar_tools;
use nova_core::db::{reset_corrupt_database, Database};
use nova_core::error::{AppError, AppResult, ErrorKind};
use nova_core::mail::tools::register_mail_tools;
use nova_core::projects::commands::ProjectProcessManager;
use nova_core::projects::preview_server::StaticPreviewManager;
use nova_core::projects::tools::register_project_tools;
use nova_core::secrets::{KeyringStore, SecretStore};
use nova_core::settings::get_setting_string;
use tokio::sync::{oneshot, watch, Mutex};
use tracing_appender::non_blocking::WorkerGuard;

/// Shared application state managed by Tauri.
pub struct AppState {
    pub db: RwLock<Option<Database>>,
    pub db_error: RwLock<Option<AppError>>,
    pub secrets: Arc<dyn SecretStore>,
    pub db_path: PathBuf,
    pub log_dir: PathBuf,
    pub default_workspace_dir: PathBuf,
    pub pull_cancel: Arc<Mutex<Option<watch::Sender<bool>>>>,
    pub chat_cancels: Arc<Mutex<HashMap<String, watch::Sender<bool>>>>,
    pub pending_approvals: Arc<Mutex<HashMap<String, oneshot::Sender<ApprovalDecisionPayload>>>>,
    pub proc_mgr: Arc<ProjectProcessManager>,
    pub preview_mgr: Arc<StaticPreviewManager>,
    pub _log_guard: Option<WorkerGuard>,
}

impl AppState {
    pub fn init(
        db_path: PathBuf,
        log_dir: PathBuf,
        default_workspace_dir: PathBuf,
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
            default_workspace_dir,
            pull_cancel: Arc::new(Mutex::new(None)),
            chat_cancels: Arc::new(Mutex::new(HashMap::new())),
            pending_approvals: Arc::new(Mutex::new(HashMap::new())),
            proc_mgr: Arc::new(ProjectProcessManager::new()),
            preview_mgr: Arc::new(StaticPreviewManager::new()),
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

    /// Reads the configured `workspace_dir` setting or falls back to `<Documents>/Nova Projects`.
    pub fn workspace_dir(&self, db: &Database) -> AppResult<PathBuf> {
        let configured = get_setting_string(db, "workspace_dir")?;
        Ok(configured
            .filter(|s| !s.trim().is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| self.default_workspace_dir.clone()))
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
        reg
    }
}
