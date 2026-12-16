use std::path::PathBuf;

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
