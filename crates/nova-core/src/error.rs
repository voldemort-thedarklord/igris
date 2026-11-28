use serde::{Deserialize, Serialize};
use thiserror::Error;
use ts_rs::TS;

/// Structured error kinds returned across the IPC boundary.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, TS)]
#[ts(export)]
pub enum ErrorKind {
    DbKeyMismatch,
    Database,
    SecretStore,
    Validation,
    NotFound,
    Io,
    Network,
    OllamaUnavailable,
    PermissionDenied,
    Cancelled,
    Internal,
}

/// Serializable error returned by all Tauri commands and core APIs.
#[derive(Debug, Clone, Error, Serialize, Deserialize, TS)]
#[error("{message}")]
#[ts(export)]
pub struct AppError {
    pub kind: ErrorKind,
    pub message: String,
}

impl AppError {
    pub fn new(kind: ErrorKind, message: impl Into<String>) -> Self {
        Self {
            kind,
            message: message.into(),
        }
    }

    pub fn db(message: impl Into<String>) -> Self {
        Self::new(ErrorKind::Database, message)
    }

    pub fn db_key_mismatch(message: impl Into<String>) -> Self {
        Self::new(ErrorKind::DbKeyMismatch, message)
    }

    pub fn secret(message: impl Into<String>) -> Self {
        Self::new(ErrorKind::SecretStore, message)
    }

    pub fn validation(message: impl Into<String>) -> Self {
        Self::new(ErrorKind::Validation, message)
    }

    pub fn not_found(message: impl Into<String>) -> Self {
        Self::new(ErrorKind::NotFound, message)
    }

    pub fn io(message: impl Into<String>) -> Self {
        Self::new(ErrorKind::Io, message)
    }

    pub fn network(message: impl Into<String>) -> Self {
        Self::new(ErrorKind::Network, message)
    }

    pub fn internal(message: impl Into<String>) -> Self {
        Self::new(ErrorKind::Internal, message)
    }
}

impl From<rusqlite::Error> for AppError {
    fn from(err: rusqlite::Error) -> Self {
        Self::db(err.to_string())
    }
}

impl From<std::io::Error> for AppError {
    fn from(err: std::io::Error) -> Self {
        Self::io(err.to_string())
    }
}

impl From<serde_json::Error> for AppError {
    fn from(err: serde_json::Error) -> Self {
        Self::validation(err.to_string())
    }
}

pub type AppResult<T> = Result<T, AppError>;
