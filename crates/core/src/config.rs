use std::path::PathBuf;

/// Base config directory: `$XDG_CONFIG_HOME/modsmith`, falling back to
/// `$HOME/.config/modsmith`.
pub fn config_dir() -> Option<PathBuf> {
    if let Some(xdg) = std::env::var_os("XDG_CONFIG_HOME")
        && !xdg.is_empty()
    {
        return Some(PathBuf::from(xdg).join("modsmith"));
    }
    std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".config").join("modsmith"))
}

/// Path of the Nexus API key file: `config_dir()/nexus_api_key`.
pub fn nexus_api_key_path() -> Option<PathBuf> {
    config_dir().map(|dir| dir.join("nexus_api_key"))
}
