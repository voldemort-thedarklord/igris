use chrono::Utc;
use rusqlite::Connection;

use crate::error::{AppError, AppResult};

/// Versioned SQL migrations. Entries must only ever be appended, never edited.
pub const MIGRATIONS: &[(i64, &str)] = &[(
    1,
    r#"
    CREATE TABLE IF NOT EXISTS settings (
        key TEXT PRIMARY KEY NOT NULL,
        value TEXT NOT NULL
    );
    "#,
)];

/// Runs all pending migrations inside individual transactions.
pub fn run_migrations(conn: &mut Connection) -> AppResult<i64> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS schema_migrations (
            version INTEGER PRIMARY KEY NOT NULL,
            applied_at INTEGER NOT NULL
        );",
    )?;

    let mut current_version: i64 = conn.query_row(
        "SELECT COALESCE(MAX(version), 0) FROM schema_migrations",
        [],
        |row| row.get(0),
    )?;

    for &(version, sql) in MIGRATIONS {
        if version <= current_version {
            continue;
        }
        let tx = conn.transaction()?;
        tx.execute_batch(sql).map_err(|e| {
            AppError::db(format!("Migration v{version} failed: {e}"))
        })?;
        tx.execute(
            "INSERT INTO schema_migrations (version, applied_at) VALUES (?1, ?2)",
            rusqlite::params![version, Utc::now().timestamp()],
        )?;
        tx.commit()?;
        current_version = version;
    }

    Ok(current_version)
}
