pub mod migrations;

use std::path::Path;
use std::sync::{Arc, Mutex};

use rand::RngCore;
use rusqlite::Connection;

use crate::error::{AppError, AppResult};
use crate::secrets::{SecretStore, DB_KEY_USER, KEYRING_SERVICE};

/// Thread-safe handle to the SQLCipher-encrypted SQLite connection.
#[derive(Clone)]
pub struct Database {
    conn: Arc<Mutex<Connection>>,
}

impl Database {
    /// Opens (or initializes) the encrypted SQLite database at `db_path`,
    /// retrieving or generating the 256-bit key via `secret_store`.
    pub fn open(db_path: &Path, secret_store: &dyn SecretStore) -> AppResult<Self> {
        if let Some(parent) = db_path.parent() {
            std::fs::create_dir_all(parent)?;
        }

        let db_exists = db_path.exists() && std::fs::metadata(db_path)?.len() > 0;
        let existing_key = secret_store.get_secret(KEYRING_SERVICE, DB_KEY_USER)?;

        let hex_key = match (db_exists, existing_key) {
            (true, None) => {
                return Err(AppError::db_key_mismatch(
                    "Encrypted database exists, but its encryption key is missing from the OS credential store.",
                ));
            }
            (true, Some(k)) => k,
            (false, Some(k)) => k,
            (false, None) => {
                let mut bytes = [0u8; 32];
                rand::thread_rng().fill_bytes(&mut bytes);
                let generated = hex::encode(bytes);
                secret_store.set_secret(KEYRING_SERVICE, DB_KEY_USER, &generated)?;
                generated
            }
        };

        Self::open_with_hex_key(db_path, &hex_key)
    }

    /// Opens an encrypted database directly with a 64-character hex key.
    pub fn open_with_hex_key(db_path: &Path, hex_key: &str) -> AppResult<Self> {
        if hex_key.len() != 64 || !hex_key.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(AppError::db_key_mismatch("Invalid database encryption key format."));
        }

        let mut conn = Connection::open(db_path)?;
        let pragma_key = format!("PRAGMA key = \"x'{hex_key}'\";");
        conn.execute_batch(&pragma_key)?;

        // Verify the key works against existing pages before applying pragmas/migrations.
        conn.query_row("SELECT count(*) FROM sqlite_master", [], |r| r.get::<_, i64>(0))
            .map_err(|_| {
                AppError::db_key_mismatch(
                    "Database encryption key does not match the existing database file.",
                )
            })?;

        conn.execute_batch(
            "PRAGMA journal_mode = WAL;
             PRAGMA synchronous = FULL;
             PRAGMA foreign_keys = ON;
             PRAGMA busy_timeout = 5000;",
        )?;

        migrations::run_migrations(&mut conn)?;

        Ok(Self {
            conn: Arc::new(Mutex::new(conn)),
        })
    }

    /// Flushes and truncates the WAL into the encrypted database file so critical settings
    /// (e.g. `setup_complete`) survive sudden termination or restarts.
    pub fn checkpoint(&self) -> AppResult<()> {
        self.with_conn(|conn| {
            conn.execute_batch("PRAGMA wal_checkpoint(TRUNCATE);")?;
            Ok(())
        })
    }

    /// Executes a synchronous closure against the underlying SQLite connection.
    /// Never hold this lock across an `.await`.
    pub fn with_conn<T>(&self, f: impl FnOnce(&Connection) -> AppResult<T>) -> AppResult<T> {
        let guard = self
            .conn
            .lock()
            .map_err(|_| AppError::internal("Database mutex poisoned"))?;
        f(&guard)
    }

    /// Executes a mutable synchronous closure against the underlying SQLite connection.
    pub fn with_conn_mut<T>(&self, f: impl FnOnce(&mut Connection) -> AppResult<T>) -> AppResult<T> {
        let mut guard = self
            .conn
            .lock()
            .map_err(|_| AppError::internal("Database mutex poisoned"))?;
        f(&mut guard)
    }
}

/// Renames an unreadable encrypted database to `.bak.<timestamp>` and clears the stored key
/// so the app can start fresh during recovery.
pub fn reset_corrupt_database(db_path: &Path, secret_store: &dyn SecretStore) -> AppResult<()> {
    if db_path.exists() {
        let ts = chrono::Utc::now().timestamp();
        let bak_name = format!(
            "{}.bak.{ts}",
            db_path
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("igris.db")
        );
        let bak_path = db_path.with_file_name(bak_name);
        std::fs::rename(db_path, bak_path)?;
    }
    for suffix in ["-wal", "-shm"] {
        let sidecar = Path::new(&format!("{}{}", db_path.display(), suffix)).to_path_buf();
        if sidecar.exists() {
            let _ = std::fs::remove_file(sidecar);
        }
    }
    secret_store.delete_secret(KEYRING_SERVICE, DB_KEY_USER)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::secrets::InMemorySecretStore;

    fn temp_db_path(name: &str) -> std::path::PathBuf {
        let mut p = std::env::temp_dir();
        p.push(format!("igris_test_{}_{}.db", name, uuid::Uuid::new_v4()));
        p
    }

    #[test]
    fn migrations_apply_and_are_idempotent() {
        let path = temp_db_path("migrations");
        let secrets = InMemorySecretStore::new();
        let db = Database::open(&path, &secrets).expect("open fresh encrypted db");

        let v1 = db
            .with_conn(|conn| {
                let ver: i64 =
                    conn.query_row("SELECT MAX(version) FROM schema_migrations", [], |r| r.get(0))?;
                Ok(ver)
            })
            .unwrap();
        assert_eq!(v1, migrations::MIGRATIONS.last().unwrap().0);

        // Re-running migrations should remain idempotent and keep the same version.
        let v2 = db.with_conn_mut(migrations::run_migrations).unwrap();
        assert_eq!(v2, v1);

        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn encrypted_db_rejects_wrong_or_missing_key() {
        let path = temp_db_path("wrong_key");
        let secrets = InMemorySecretStore::new();
        {
            let db = Database::open(&path, &secrets).expect("create db");
            db.with_conn(|conn| {
                conn.execute(
                    "INSERT INTO settings (key, value) VALUES ('probe', '\"ok\"')",
                    [],
                )?;
                Ok(())
            })
            .unwrap();
        }

        // Opening without key in a fresh SecretStore must fail with DbKeyMismatch.
        let empty_secrets = InMemorySecretStore::new();
        let err = Database::open(&path, &empty_secrets).err().unwrap();
        assert_eq!(err.kind, crate::error::ErrorKind::DbKeyMismatch);

        // Opening with a wrong 64-hex key must also fail with DbKeyMismatch.
        let wrong_key = "0".repeat(64);
        let err_wrong = Database::open_with_hex_key(&path, &wrong_key).err().unwrap();
        assert_eq!(err_wrong.kind, crate::error::ErrorKind::DbKeyMismatch);

        // Plain sqlite3 header check: SQLCipher files do NOT start with "SQLite format 3\0".
        let raw = std::fs::read(&path).unwrap();
        assert!(!raw.starts_with(b"SQLite format 3\0"));

        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn settings_persist_across_reopen_after_checkpoint() {
        let path = temp_db_path("checkpoint_persist");
        let secrets = InMemorySecretStore::new();
        {
            let db = Database::open(&path, &secrets).expect("open fresh db");
            crate::settings::set_setting(&db, "setup_complete", &serde_json::json!(true)).unwrap();
            crate::settings::set_setting(&db, "active_model", &serde_json::json!("qwen2.5:7b"))
                .unwrap();
            crate::settings::set_setting(
                &db,
                "voice_config",
                &serde_json::json!({
                    "wake_enabled": true,
                    "wake_word": "hey igris",
                    "tts_enabled": true,
                    "tts_voice": "en_US-ryan-medium",
                    "show_window_on_wake": true,
                    "input_device": null,
                    "vad_threshold": 0.015,
                    "whisper_model": "small.en"
                }),
            )
            .unwrap();
            db.checkpoint().expect("checkpoint WAL");
        }

        let reopened = Database::open(&path, &secrets).expect("reopen encrypted db");
        assert!(crate::settings::get_setting_bool(&reopened, "setup_complete", false).unwrap());
        assert_eq!(
            crate::settings::get_setting_string(&reopened, "active_model")
                .unwrap()
                .as_deref(),
            Some("qwen2.5:7b")
        );
        let vcfg = crate::settings::get_setting(&reopened, "voice_config")
            .unwrap()
            .expect("voice_config persisted");
        assert_eq!(vcfg.get("wake_enabled").and_then(|v| v.as_bool()), Some(true));
        assert_eq!(
            vcfg.get("tts_voice").and_then(|v| v.as_str()),
            Some("en_US-ryan-medium")
        );

        let _ = std::fs::remove_file(path);
    }
}
