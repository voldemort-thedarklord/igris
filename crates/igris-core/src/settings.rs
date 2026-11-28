use serde::{Deserialize, Serialize};
use serde_json::Value;
use ts_rs::TS;

use crate::db::Database;
use crate::error::AppResult;

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct SettingEntry {
    pub key: String,
    pub value: Value,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct AppInfo {
    pub name: String,
    pub version: String,
    pub platform: String,
    pub db_path: String,
    pub log_dir: String,
    pub setup_complete: bool,
    pub active_model: Option<String>,
}

pub fn get_setting(db: &Database, key: &str) -> AppResult<Option<Value>> {
    db.with_conn(|conn| {
        let mut stmt = conn.prepare("SELECT value FROM settings WHERE key = ?1")?;
        let mut rows = stmt.query(rusqlite::params![key])?;
        if let Some(row) = rows.next()? {
            let raw: String = row.get(0)?;
            let val: Value = serde_json::from_str(&raw)?;
            Ok(Some(val))
        } else {
            Ok(None)
        }
    })
}

pub fn set_setting(db: &Database, key: &str, value: &Value) -> AppResult<()> {
    let serialized = serde_json::to_string(value)?;
    db.with_conn(|conn| {
        conn.execute(
            "INSERT INTO settings (key, value) VALUES (?1, ?2)
             ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            rusqlite::params![key, serialized],
        )?;
        Ok(())
    })
}

pub fn get_setting_bool(db: &Database, key: &str, default: bool) -> AppResult<bool> {
    Ok(get_setting(db, key)?
        .and_then(|v| v.as_bool())
        .unwrap_or(default))
}

pub fn get_setting_string(db: &Database, key: &str) -> AppResult<Option<String>> {
    Ok(get_setting(db, key)?
        .and_then(|v| v.as_str().map(|s| s.to_string())))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::Database;
    use crate::secrets::InMemorySecretStore;
    use serde_json::json;

    #[test]
    fn settings_roundtrip() {
        let mut path = std::env::temp_dir();
        path.push(format!("igris_settings_{}.db", uuid::Uuid::new_v4()));
        let secrets = InMemorySecretStore::new();
        let db = Database::open(&path, &secrets).unwrap();

        assert_eq!(get_setting(&db, "active_model").unwrap(), None);
        set_setting(&db, "active_model", &json!("qwen2.5:7b")).unwrap();
        set_setting(&db, "setup_complete", &json!(true)).unwrap();

        assert_eq!(
            get_setting_string(&db, "active_model").unwrap().as_deref(),
            Some("qwen2.5:7b")
        );
        assert!(get_setting_bool(&db, "setup_complete", false).unwrap());

        // Overwrite existing setting.
        set_setting(&db, "active_model", &json!("qwen2.5:3b")).unwrap();
        assert_eq!(
            get_setting_string(&db, "active_model").unwrap().as_deref(),
            Some("qwen2.5:3b")
        );

        let _ = std::fs::remove_file(path);
    }
}
