pub mod apps;
pub mod browser;
pub mod fs;
pub mod spotify;

use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::agent::tools::ToolRegistry;
use crate::db::Database;
use crate::error::AppResult;
use crate::settings::{get_setting, set_setting};

const INTEGRATION_SETTINGS_KEY: &str = "integration_settings";

fn default_true() -> bool {
    true
}

fn default_browser() -> String {
    "default".to_string()
}

fn default_editor() -> String {
    "auto".to_string()
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct IntegrationSettings {
    #[serde(default = "default_true")]
    pub os_fs_access_enabled: bool,
    #[serde(default = "default_browser")]
    pub preferred_browser: String,
    #[serde(default = "default_editor")]
    pub default_code_editor: String,
    #[serde(default)]
    pub spotify_client_id: String,
}

impl Default for IntegrationSettings {
    fn default() -> Self {
        Self {
            os_fs_access_enabled: true,
            preferred_browser: default_browser(),
            default_code_editor: default_editor(),
            spotify_client_id: String::new(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct DetectedApp {
    pub id: String,
    pub name: String,
    pub category: String,
    pub executable: String,
    pub default_args: Vec<String>,
    pub is_custom: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct CustomAppInput {
    pub id: Option<String>,
    pub name: String,
    pub category: String,
    pub executable: String,
    pub default_args: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct SpotifyStatus {
    pub web_api_connected: bool,
    pub local_app_installed: bool,
    pub account_name: Option<String>,
    pub is_playing: bool,
    pub track: Option<String>,
    pub artist: Option<String>,
    pub album: Option<String>,
    pub device: Option<String>,
    pub mode: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct OsFileEntry {
    pub name: String,
    pub path: String,
    pub is_dir: bool,
    #[ts(type = "number")]
    pub size_bytes: u64,
    pub modified_at: Option<String>,
}

pub fn load_integration_settings(db: &Database) -> IntegrationSettings {
    get_setting(db, INTEGRATION_SETTINGS_KEY)
        .ok()
        .flatten()
        .and_then(|v| serde_json::from_value::<IntegrationSettings>(v).ok())
        .unwrap_or_default()
}

pub fn save_integration_settings(db: &Database, cfg: &IntegrationSettings) -> AppResult<()> {
    let val = serde_json::to_value(cfg)?;
    set_setting(db, INTEGRATION_SETTINGS_KEY, &val)?;
    let _ = db.checkpoint();
    Ok(())
}

/// Registers all OS file system, browser, Spotify, and app/editor integration tools.
pub fn register_integration_tools(registry: &mut ToolRegistry) {
    fs::register_fs_tools(registry);
    browser::register_browser_tools(registry);
    spotify::register_spotify_tools(registry);
    apps::register_app_tools(registry);
}
