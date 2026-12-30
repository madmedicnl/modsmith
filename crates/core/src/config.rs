use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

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

fn default_managed() -> bool {
    true
}

/// Per-game management configuration (persisted inside `game_paths.json`).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct GameConfig {
    /// Whether ModSmith manages (auto-detects / deploys / launches) this game.
    #[serde(default = "default_managed")]
    pub managed: bool,
    /// Manually added install directory (or Data directory for Fallout 4/Starfield).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub install_dir: Option<String>,
    /// Optional Proton/Wine prefix containing `drive_c`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prefix_dir: Option<String>,
    /// Optional manual Bethesda INI folder (Documents/My Games/<game>).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ini_dir: Option<String>,
}

impl Default for GameConfig {
    fn default() -> Self {
        Self {
            managed: true,
            install_dir: None,
            prefix_dir: None,
            ini_dir: None,
        }
    }
}

/// User-configured game paths and managed games (persisted in `config_dir()/game_paths.json`).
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
    /// Managed-game flags and manual paths for Fallout 4, Cyberpunk 2077 and Starfield.
    #[serde(default)]
    pub games: BTreeMap<String, GameConfig>,
    /// Optional custom downloads directory for Nexus/collection archives.
    /// Empty/absent uses `<data>/downloads`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub downloads_dir: Option<String>,
}

impl GamePaths {
    pub fn game(&self, game: &str) -> Option<&GameConfig> {
        self.games.get(game)
    }

    pub fn game_mut(&mut self, game: &str) -> &mut GameConfig {
        self.games.entry(game.to_owned()).or_default()
    }

    /// Games without an explicit entry are managed by default (preserves the
    /// historical auto-detect behaviour until the user opts out).
    pub fn is_game_managed(&self, game: &str) -> bool {
        self.game(game).map(|config| config.managed).unwrap_or(true)
    }

    /// Configured install directory for a game. Fallout 4 keeps using the
    /// legacy `fo4_game_path` field; Cyberpunk/Starfield use `games[id]`.
    pub fn configured_install_dir(&self, game: &str) -> Option<PathBuf> {
        let generic = self
            .game(game)
            .and_then(|config| config.install_dir.as_deref())
            .map(str::trim)
            .filter(|path| !path.is_empty())
            .map(PathBuf::from);
        if game == "fo4" {
            self.fo4_game_path
                .as_deref()
                .map(str::trim)
                .filter(|path| !path.is_empty())
                .map(PathBuf::from)
                .or(generic)
        } else {
            generic
        }
    }

    pub fn configured_ini_dir(&self, game: &str) -> Option<PathBuf> {
        self.game(game)
            .and_then(|config| config.ini_dir.as_deref())
            .map(str::trim)
            .filter(|path| !path.is_empty())
            .map(PathBuf::from)
    }

    pub fn configured_prefix_dir(&self, game: &str) -> Option<PathBuf> {
        let generic = self
            .game(game)
            .and_then(|config| config.prefix_dir.as_deref())
            .map(str::trim)
            .filter(|path| !path.is_empty())
            .map(PathBuf::from);
        if game == "fo4" {
            self.fo4_prefix_path
                .as_deref()
                .map(str::trim)
                .filter(|path| !path.is_empty())
                .map(PathBuf::from)
                .or(generic)
        } else {
            generic
        }
    }

    /// User-configured downloads directory, if set and non-empty.
    pub fn configured_downloads_dir(&self) -> Option<PathBuf> {
        self.downloads_dir
            .as_deref()
            .map(str::trim)
            .filter(|path| !path.is_empty())
            .map(PathBuf::from)
    }
}

fn store_canonical_path(path: &Path, label: &str) -> Result<String> {
    if !path.is_dir() {
        return Err(crate::error::Error::Invalid(format!(
            "{label} is not a directory: {}",
            path.display()
        )));
    }
    let absolute = std::fs::canonicalize(path)?;
    Ok(absolute.display().to_string())
}

/// Enable or disable managing a supported game.
pub fn set_game_managed(game: &str, managed: bool) -> Result<GamePaths> {
    let mut paths = load_game_paths();
    paths.game_mut(game).managed = managed;
    save_game_paths(&paths)?;
    Ok(paths)
}

/// Add/update a manual game install path and mark the game managed. Passing
/// `None` clears the manual path (back to auto-detect) without changing the
/// managed flag.
pub fn set_game_install_dir(game: &str, dir: Option<&Path>) -> Result<GamePaths> {
    let mut paths = load_game_paths();
    let canonical = match dir {
        Some(path) => Some(store_canonical_path(path, &format!("{game} game path"))?),
        None => None,
    };
    if game == "fo4" {
        paths.fo4_game_path = canonical;
    } else {
        let config = paths.games.entry(game.to_owned()).or_default();
        config.install_dir = canonical;
    }
    if dir.is_some() {
        paths.game_mut(game).managed = true;
    }
    save_game_paths(&paths)?;
    Ok(paths)
}

/// Set or clear the manual Proton/Wine prefix for a game.
pub fn set_game_prefix_dir(game: &str, dir: Option<&Path>) -> Result<GamePaths> {
    let mut paths = load_game_paths();
    let canonical = match dir {
        Some(path) => Some(store_canonical_path(path, &format!("{game} prefix path"))?),
        None => None,
    };
    if game == "fo4" {
        paths.fo4_prefix_path = canonical;
    } else {
        paths.games.entry(game.to_owned()).or_default().prefix_dir = canonical;
    }
    save_game_paths(&paths)?;
    Ok(paths)
}

/// Set or clear the manual Bethesda INI folder (Documents/My Games/<game>).
pub fn set_game_ini_dir(game: &str, dir: Option<&Path>) -> Result<GamePaths> {
    let mut paths = load_game_paths();
    let canonical = match dir {
        Some(path) => Some(store_canonical_path(path, &format!("{game} INI folder"))?),
        None => None,
    };
    paths.game_mut(game).ini_dir = canonical;
    save_game_paths(&paths)?;
    Ok(paths)
}

/// Set or clear the custom downloads directory. Passing `None` restores `<data>/downloads`.
pub fn set_downloads_dir(dir: Option<&Path>) -> Result<GamePaths> {
    let mut paths = load_game_paths();
    paths.downloads_dir = match dir {
        Some(path) => Some(store_canonical_path(path, "downloads directory")?),
        None => None,
    };
    save_game_paths(&paths)?;
    Ok(paths)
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn configured_downloads_dir_ignores_blank_values() {
        let paths = GamePaths {
            downloads_dir: Some("  /mnt/Reserve/modsmith-downloads  ".to_owned()),
            ..GamePaths::default()
        };
        assert_eq!(
            paths.configured_downloads_dir(),
            Some(PathBuf::from("/mnt/Reserve/modsmith-downloads"))
        );
        let blank = GamePaths {
            downloads_dir: Some("   ".to_owned()),
            ..GamePaths::default()
        };
        assert_eq!(blank.configured_downloads_dir(), None);
        assert_eq!(GamePaths::default().configured_downloads_dir(), None);
    }
}
