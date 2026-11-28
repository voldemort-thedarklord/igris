use std::path::PathBuf;
use std::sync::{Arc, RwLock};

use nova_core::db::{reset_corrupt_database, Database};
use nova_core::error::{AppError, AppResult, ErrorKind};
use nova_core::secrets::{KeyringStore, SecretStore};
use tokio::sync::{watch, Mutex};
use tracing_appender::non_blocking::WorkerGuard;

/// Shared application state managed by Tauri.
pub struct AppState {
    pub db: RwLock<Option<Database>>,
    pub db_error: RwLock<Option<AppError>>,
    pub secrets: Arc<dyn SecretStore>,
    pub db_path: PathBuf,
    pub log_dir: PathBuf,
    pub pull_cancel: Arc<Mutex<Option<watch::Sender<bool>>>>,
    pub _log_guard: Option<WorkerGuard>,
}

impl AppState {
    pub fn init(db_path: PathBuf, log_dir: PathBuf, log_guard: Option<WorkerGuard>) -> Self {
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
            pull_cancel: Arc::new(Mutex::new(None)),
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
}
