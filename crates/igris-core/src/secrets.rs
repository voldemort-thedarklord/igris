use std::collections::HashMap;
use std::sync::Mutex;

use crate::error::{AppError, AppResult};

pub const KEYRING_SERVICE: &str = "Igris";
pub const DB_KEY_USER: &str = "db-key";

/// Abstraction over secret storage so production uses OS keyring
/// (Windows Credential Manager on Windows) and unit tests use an in-memory store.
pub trait SecretStore: Send + Sync {
    fn get_secret(&self, service: &str, user: &str) -> AppResult<Option<String>>;
    fn set_secret(&self, service: &str, user: &str, value: &str) -> AppResult<()>;
    fn delete_secret(&self, service: &str, user: &str) -> AppResult<()>;
}

/// OS keyring implementation backed by the `keyring` crate.
#[derive(Debug, Default)]
pub struct KeyringStore;

impl SecretStore for KeyringStore {
    fn get_secret(&self, service: &str, user: &str) -> AppResult<Option<String>> {
        let entry = keyring::Entry::new(service, user)
            .map_err(|e| AppError::secret(format!("Failed to access keyring entry: {e}")))?;
        match entry.get_password() {
            Ok(pw) => Ok(Some(pw)),
            Err(keyring::Error::NoEntry) => Ok(None),
            Err(e) => Err(AppError::secret(format!("Failed to read secret: {e}"))),
        }
    }

    fn set_secret(&self, service: &str, user: &str, value: &str) -> AppResult<()> {
        let entry = keyring::Entry::new(service, user)
            .map_err(|e| AppError::secret(format!("Failed to access keyring entry: {e}")))?;
        entry
            .set_password(value)
            .map_err(|e| AppError::secret(format!("Failed to store secret: {e}")))
    }

    fn delete_secret(&self, service: &str, user: &str) -> AppResult<()> {
        let entry = keyring::Entry::new(service, user)
            .map_err(|e| AppError::secret(format!("Failed to access keyring entry: {e}")))?;
        match entry.delete_credential() {
            Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
            Err(e) => Err(AppError::secret(format!("Failed to delete secret: {e}"))),
        }
    }
}

/// In-memory secret store for automated tests and isolated checks.
#[derive(Debug, Default)]
pub struct InMemorySecretStore {
    inner: Mutex<HashMap<(String, String), String>>,
}

impl InMemorySecretStore {
    pub fn new() -> Self {
        Self::default()
    }
}

impl SecretStore for InMemorySecretStore {
    fn get_secret(&self, service: &str, user: &str) -> AppResult<Option<String>> {
        let guard = self
            .inner
            .lock()
            .map_err(|_| AppError::internal("Secret store lock poisoned"))?;
        Ok(guard.get(&(service.to_string(), user.to_string())).cloned())
    }

    fn set_secret(&self, service: &str, user: &str, value: &str) -> AppResult<()> {
        let mut guard = self
            .inner
            .lock()
            .map_err(|_| AppError::internal("Secret store lock poisoned"))?;
        guard.insert((service.to_string(), user.to_string()), value.to_string());
        Ok(())
    }

    fn delete_secret(&self, service: &str, user: &str) -> AppResult<()> {
        let mut guard = self
            .inner
            .lock()
            .map_err(|_| AppError::internal("Secret store lock poisoned"))?;
        guard.remove(&(service.to_string(), user.to_string()));
        Ok(())
    }
}
