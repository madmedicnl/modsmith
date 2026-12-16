use std::path::{Path, PathBuf};

use serde::Serialize;

use crate::error::{Error, Result};

pub const FO4_APP_ID: &str = "377160";
pub const FO4_INSTALL_DIR: &str = "Fallout 4";

#[derive(Debug, Clone, Serialize)]
pub struct GameInstall {
    pub id: String,
    pub name: String,
    pub install_dir: String,
    pub data_dir: String,
    pub prefix_dir: Option<String>,
    pub source: String,
}

fn fo4_from_dir(path: &Path, source: &str, prefix: Option<PathBuf>) -> GameInstall {
    let data_dir = if path.join("Data").is_dir() {
        path.join("Data")
    } else {
        path.to_path_buf()
    };
    GameInstall {
        id: "fo4".to_owned(),
        name: "Fallout 4".to_owned(),
        install_dir: path.display().to_string(),
        data_dir: data_dir.display().to_string(),
        prefix_dir: prefix.map(|p| p.display().to_string()),
        source: source.to_owned(),
    }
}

fn steam_roots() -> Vec<PathBuf> {
    let mut roots = Vec::new();
    if let Some(home) = std::env::var_os("HOME") {
        let home = PathBuf::from(home);
        roots.push(home.join(".local/share/Steam"));
        roots.push(home.join(".steam/steam"));
    }
    roots
}

fn parse_library_paths(vdf: &str) -> Vec<PathBuf> {
    let mut paths = Vec::new();
    for line in vdf.lines() {
        let line = line.trim();
        if !line.starts_with("\"path\"") {
            continue;
        }
        let rest = line.strip_prefix("\"path\"").unwrap_or("").trim();
        if let Some(start) = rest.find('"')
            && let Some(end_rel) = rest[start + 1..].find('"')
        {
            let value = &rest[start + 1..start + 1 + end_rel];
            if !value.is_empty() {
                paths.push(PathBuf::from(value));
            }
        }
    }
    paths
}

/// Find all Steam library folders from libraryfolders.vdf plus the default locations.
pub fn steam_libraries() -> Vec<PathBuf> {
    let mut libraries: Vec<PathBuf> = Vec::new();
    for root in steam_roots() {
        let vdf = root.join("steamapps/libraryfolders.vdf");
        if let Ok(text) = std::fs::read_to_string(&vdf) {
            libraries.extend(parse_library_paths(&text));
        }
        libraries.push(root);
    }
    let mut seen = std::collections::BTreeSet::new();
    libraries.retain(|path| seen.insert(path.clone()));
    libraries
}

/// Detect a Fallout 4 install. `override_path` may point at the install directory
/// or directly at its Data directory.
pub fn detect_fo4(override_path: Option<&Path>) -> Result<Option<GameInstall>> {
    if let Some(path) = override_path {
        let meta = std::fs::symlink_metadata(path)
            .map_err(|_| Error::NotFound(format!("game path not found: {}", path.display())))?;
        if !meta.is_dir() {
            return Err(Error::Invalid(format!(
                "game path is not a directory: {}",
                path.display()
            )));
        }
        let absolute = std::fs::canonicalize(path)?;
        return Ok(Some(fo4_from_dir(&absolute, "override", None)));
    }
    if let Some(env_path) = std::env::var_os("MODSMITH_FO4_PATH")
        && !env_path.is_empty()
    {
        return detect_fo4(Some(Path::new(&env_path)));
    }
    for library in steam_libraries() {
        let install = library.join("steamapps").join("common").join(FO4_INSTALL_DIR);
        if !install.is_dir() {
            continue;
        }
        let prefix = library
            .join("steamapps")
            .join("compatdata")
            .join(FO4_APP_ID)
            .join("pfx");
        let prefix = prefix.is_dir().then_some(prefix);
        let source = format!("steam:{}", library.display());
        return Ok(Some(fo4_from_dir(&install, &source, prefix)));
    }
    Ok(None)
}
