use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::error::Result;

fn home() -> Option<PathBuf> {
    std::env::var_os("HOME").map(PathBuf::from)
}

/// Base config directory: `$MODSMITH_CONFIG_DIR`, else `$XDG_CONFIG_HOME/modsmith`,
/// falling back to `$HOME/.config/modsmith`.
pub fn config_dir() -> Option<PathBuf> {
    if let Some(dir) = std::env::var_os("MODSMITH_CONFIG_DIR")
        && !dir.is_empty()
    {
        return Some(PathBuf::from(dir));
    }
    if let Some(xdg) = std::env::var_os("XDG_CONFIG_HOME")
        && !xdg.is_empty()
    {
        return Some(PathBuf::from(xdg).join("modsmith"));
    }
    home().map(|home| home.join(".config").join("modsmith"))
}

/// Base data directory: `$MODSMITH_DATA_DIR`, else `$XDG_DATA_HOME/modsmith`,
/// falling back to `$HOME/.local/share/modsmith`.
pub fn data_dir() -> Option<PathBuf> {
    if let Some(dir) = std::env::var_os("MODSMITH_DATA_DIR")
        && !dir.is_empty()
    {
        return Some(PathBuf::from(dir));
    }
    if let Some(xdg) = std::env::var_os("XDG_DATA_HOME")
        && !xdg.is_empty()
    {
        return Some(PathBuf::from(xdg).join("modsmith"));
    }
    home().map(|home| home.join(".local").join("share").join("modsmith"))
}

/// User-configured game paths (persisted in `config_dir()/game_paths.json`).
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct GamePaths {
    /// Fallout 4 install directory or its `Data` directory. Empty = auto-detect.
    #[serde(default)]
    pub fo4_game_path: Option<String>,
    /// Proton/Wine prefix containing `drive_c` (for Plugins.txt / INI files). Empty = auto-detect.
    #[serde(default)]
    pub fo4_prefix_path: Option<String>,
    /// Optional custom command to launch Fallout 4 (run through `sh -c`). Empty = Steam launch.
    #[serde(default)]
    pub fo4_launch_command: Option<String>,
}

pub fn game_paths_path() -> Option<PathBuf> {
    config_dir().map(|dir| dir.join("game_paths.json"))
}

/// Load persisted game paths. Missing or invalid files fall back to auto-detect.
pub fn load_game_paths() -> GamePaths {
    let Some(path) = game_paths_path() else {
        return GamePaths::default();
    };
    let Ok(bytes) = std::fs::read(path) else {
        return GamePaths::default();
    };
    serde_json::from_slice(&bytes).unwrap_or_default()
}

pub fn save_game_paths(paths: &GamePaths) -> Result<()> {
    let Some(path) = game_paths_path() else {
        return Err(crate::error::Error::Invalid(
            "cannot determine config directory for game paths".to_owned(),
        ));
    };
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let bytes = serde_json::to_vec_pretty(paths)?;
    std::fs::write(&path, bytes)?;
    Ok(())
}

/// Path of the Nexus API key file: `config_dir()/nexus_api_key`.
pub fn nexus_api_key_path() -> Option<PathBuf> {
    config_dir().map(|dir| dir.join("nexus_api_key"))
}

pub fn now_unix() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}
