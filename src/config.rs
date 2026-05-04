use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

use crate::error::Result;

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct Config {
    #[serde(default = "default_editor")]
    pub editor: String,
    #[serde(default = "default_local_repos_root")]
    pub local_repos_root: String,
    #[serde(default = "default_prefetch_delay_ms")]
    pub prefetch_delay_ms: u64,
    #[serde(default = "default_sync_interval_secs")]
    pub sync_interval_secs: u64,
    #[serde(default = "default_active_window_days")]
    pub active_window_days: i64,
}

fn default_editor() -> String {
    std::env::var("VISUAL")
        .ok()
        .filter(|s| !s.is_empty())
        .or_else(|| std::env::var("EDITOR").ok().filter(|s| !s.is_empty()))
        .unwrap_or_else(|| "vi".into())
}
fn default_local_repos_root() -> String {
    // Default to $HOME so the `cd` shell-integration helper has a chance of
    // finding clones for the average user. Override in config.toml if your
    // checkouts live somewhere specific (e.g. "~/code", "~/Work").
    std::env::var("HOME").unwrap_or_else(|_| "~".into())
}
fn default_prefetch_delay_ms() -> u64 {
    150
}
fn default_sync_interval_secs() -> u64 {
    60
}
fn default_active_window_days() -> i64 {
    90
}

impl Default for Config {
    fn default() -> Self {
        Self {
            editor: default_editor(),
            local_repos_root: default_local_repos_root(),
            prefetch_delay_ms: default_prefetch_delay_ms(),
            sync_interval_secs: default_sync_interval_secs(),
            active_window_days: default_active_window_days(),
        }
    }
}

impl Config {
    pub fn load() -> Result<Self> {
        let path = config_path();
        if path.exists() {
            let s = std::fs::read_to_string(&path)?;
            let cfg: Config = toml::from_str(&s)?;
            Ok(cfg)
        } else {
            Ok(Config::default())
        }
    }

    pub fn local_repos_root_expanded(&self) -> PathBuf {
        PathBuf::from(shellexpand::tilde(&self.local_repos_root).into_owned())
    }
}

pub fn config_dir() -> PathBuf {
    dirs::config_dir().map(|p| p.join("ghtui")).unwrap_or_else(|| PathBuf::from(".ghtui"))
}

pub fn state_dir() -> PathBuf {
    dirs::state_dir()
        .or_else(dirs::data_local_dir)
        .map(|p| p.join("ghtui"))
        .unwrap_or_else(|| PathBuf::from(".ghtui-state"))
}

pub fn config_path() -> PathBuf {
    config_dir().join("config.toml")
}

pub fn cache_db_path() -> PathBuf {
    state_dir().join("cache.db")
}

/// Directory containing the daily-rotated log files (`ghtui.YYYY-MM-DD.log`).
pub fn log_dir() -> PathBuf {
    state_dir()
}

pub fn ensure_dirs() -> Result<()> {
    fs_create(&config_dir())?;
    fs_create(&state_dir())?;
    Ok(())
}

fn fs_create(p: &Path) -> Result<()> {
    if !p.exists() {
        std::fs::create_dir_all(p)?;
    }
    Ok(())
}
