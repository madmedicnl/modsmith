use std::path::{Path, PathBuf};

use serde::Serialize;

use crate::error::{Error, Result};

pub const FO4_APP_ID: &str = "377160";
pub const FO4_INSTALL_DIR: &str = "Fallout 4";
pub const CP2077_APP_ID: &str = "1091500";
pub const CP2077_INSTALL_DIR: &str = "Cyberpunk 2077";
pub const STARFIELD_APP_ID: &str = "1716740";
pub const STARFIELD_INSTALL_DIR: &str = "Starfield";

pub const SUPPORTED_GAME_IDS: [&str; 3] = ["fo4", "cp2077", "starfield"];

/// Normalise a game id or Nexus domain to ModSmith's internal short id.
pub fn canonical_game(raw: &str) -> Option<&'static str> {
    match raw.trim().to_ascii_lowercase().replace([' ', '_'], "").as_str() {
        "fo4" | "fallout4" => Some("fo4"),
        "cp2077" | "cyberpunk2077" | "cyberpunk" => Some("cp2077"),
        "starfield" | "sf" => Some("starfield"),
        _ => None,
    }
}

pub fn display_name(game: &str) -> &'static str {
    match canonical_game(game) {
        Some("fo4") => "Fallout 4",
        Some("cp2077") => "Cyberpunk 2077",
        Some("starfield") => "Starfield",
        _ => "Unknown game",
    }
}

/// Whether the user has enabled managing this game (default: true).
pub fn is_managed(game: &str) -> bool {
    let id = canonical_game(game).unwrap_or(game);
    crate::config::load_game_paths().is_game_managed(id)
}

pub fn game_steam_app_id(game: &str) -> Option<&'static str> {
    match canonical_game(game) {
        Some("fo4") => Some(FO4_APP_ID),
        Some("cp2077") => Some(CP2077_APP_ID),
        Some("starfield") => Some(STARFIELD_APP_ID),
        _ => None,
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct GameInstall {
    pub id: String,
    pub name: String,
    pub install_dir: String,
    pub data_dir: String,
    pub prefix_dir: Option<String>,
    pub source: String,
}

pub fn nexus_domain(game_id: &str) -> Option<&'static str> {
    match game_id {
        "fo4" => Some("fallout4"),
        "cp2077" => Some("cyberpunk2077"),
        "starfield" => Some("starfield"),
        _ => None,
    }
}

/// Numeric Nexus game id used by the Nexus GraphQL API (`mod(gameId, modId)`).
pub fn nexus_game_id(game_id: &str) -> Option<u64> {
    match game_id {
        "fo4" => Some(1151),
        "cp2077" => Some(3333),
        "starfield" => Some(4187),
        _ => None,
    }
}

pub fn game_from_domain(domain: &str) -> Option<&'static str> {
    match domain.to_ascii_lowercase().as_str() {
        "fallout4" => Some("fo4"),
        "cyberpunk2077" => Some("cp2077"),
        "starfield" => Some("starfield"),
        _ => None,
    }
}

fn install_from_dir(
    id: &str,
    name: &str,
    path: &Path,
    data_dir: PathBuf,
    source: &str,
    prefix: Option<PathBuf>,
) -> GameInstall {
    GameInstall {
        id: id.to_owned(),
        name: name.to_owned(),
        install_dir: path.display().to_string(),
        data_dir: data_dir.display().to_string(),
        prefix_dir: prefix.map(|p| p.display().to_string()),
        source: source.to_owned(),
    }
}

fn fo4_from_dir(path: &Path, source: &str, prefix: Option<PathBuf>) -> GameInstall {
    let data_dir = if path.join("Data").is_dir() {
        path.join("Data")
    } else {
        path.to_path_buf()
    };
    install_from_dir("fo4", "Fallout 4", path, data_dir, source, prefix)
}

fn cp2077_from_dir(path: &Path, source: &str, prefix: Option<PathBuf>) -> GameInstall {
    install_from_dir(
        "cp2077",
        "Cyberpunk 2077",
        path,
        path.to_path_buf(),
        source,
        prefix,
    )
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

fn absolute_dir(path: &Path) -> Result<PathBuf> {
    let meta = std::fs::symlink_metadata(path)
        .map_err(|_| Error::NotFound(format!("game path not found: {}", path.display())))?;
    if !meta.is_dir() {
        return Err(Error::Invalid(format!(
            "game path is not a directory: {}",
            path.display()
        )));
    }
    Ok(std::fs::canonicalize(path)?)
}

fn configured_fo4_prefix() -> Option<PathBuf> {
    if let Some(env_prefix) = std::env::var_os("MODSMITH_FO4_PREFIX")
        && !env_prefix.is_empty()
    {
        let path = PathBuf::from(env_prefix);
        return path.is_dir().then_some(path);
    }
    crate::config::load_game_paths()
        .configured_prefix_dir("fo4")
        .filter(|path| path.is_dir())
}

fn find_existing_steam_prefix(app_id: &str) -> Option<PathBuf> {
    steam_libraries()
        .into_iter()
        .find_map(|library| steam_prefix(&library, app_id))
}

fn resolve_existing_ci(base: &Path, components: &[&str]) -> Option<PathBuf> {
    let mut current = base.to_path_buf();
    for component in components {
        if !current.is_dir() {
            return None;
        }
        let entries = std::fs::read_dir(&current).ok()?;
        let mut chosen = None;
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if name == *component {
                chosen = Some(entry.path());
                break;
            }
            if chosen.is_none() && name.eq_ignore_ascii_case(component) {
                chosen = Some(entry.path());
            }
        }
        current = chosen?;
    }
    Some(current)
}

fn prefix_users(prefix: &Path) -> Vec<PathBuf> {
    let users = prefix.join("drive_c").join("users");
    let mut list: Vec<PathBuf> = std::fs::read_dir(&users)
        .map(|entries| {
            entries
                .flatten()
                .map(|entry| entry.path())
                .filter(|path| path.is_dir())
                .filter(|path| {
                    path.file_name()
                        .and_then(|name| name.to_str())
                        .is_some_and(|name| !name.eq_ignore_ascii_case("Public") && !name.eq_ignore_ascii_case("Default"))
                })
                .collect()
        })
        .unwrap_or_default();
    list.sort();
    if let Some(steamuser) = list
        .iter()
        .find(|path| path.file_name().and_then(|name| name.to_str()).is_some_and(|name| name.eq_ignore_ascii_case("steamuser")))
        .cloned()
    {
        list.retain(|path| path != &steamuser);
        list.insert(0, steamuser);
    }
    list
}

fn prefix_fallback_user(prefix: &Path) -> PathBuf {
    prefix_users(prefix)
        .into_iter()
        .next()
        .unwrap_or_else(|| prefix.join("drive_c").join("users").join("steamuser"))
}

/// Resolve an `<AppData>/Local/<folder>` directory inside a Wine/Proton prefix,
/// supporting both Steam's `steamuser` and custom Wine user names.
fn local_appdata_dir(prefix: &Path, folder: &str) -> PathBuf {
    for user in prefix_users(prefix) {
        if let Some(found) = resolve_existing_ci(&user, &["AppData", "Local", folder]) {
            return found;
        }
    }
    prefix_fallback_user(prefix)
        .join("AppData")
        .join("Local")
        .join(folder)
}

/// Resolve the Fallout 4 `AppData/Local/Fallout4` directory inside a Wine/Proton
/// prefix.
pub fn fo4_local_appdata_dir(prefix: &Path) -> PathBuf {
    local_appdata_dir(prefix, "Fallout4")
}

/// Resolve the Starfield `AppData/Local/Starfield` directory inside a
/// Wine/Proton prefix (holds `Plugins.txt`).
pub fn starfield_local_appdata_dir(prefix: &Path) -> PathBuf {
    local_appdata_dir(prefix, "Starfield")
}

/// Resolve the Cyberpunk 2077 `UserSettings.json` path inside a Wine/Proton
/// prefix (`AppData/Local/CD Projekt Red/Cyberpunk 2077/UserSettings.json`).
pub fn cp2077_user_settings_path(prefix: &Path) -> PathBuf {
    for user in prefix_users(prefix) {
        if let Some(found) = resolve_existing_ci(
            &user,
            &["AppData", "Local", "CD Projekt Red", "Cyberpunk 2077"],
        ) {
            return found.join("UserSettings.json");
        }
    }
    prefix_fallback_user(prefix)
        .join("AppData")
        .join("Local")
        .join("CD Projekt Red")
        .join("Cyberpunk 2077")
        .join("UserSettings.json")
}

/// Resolve `Documents/My Games/Fallout4` inside a Wine/Proton prefix.
pub fn fo4_documents_dir(prefix: &Path) -> PathBuf {
    documents_my_games_dir(prefix, "Fallout4")
}

/// Resolve `Documents/My Games/<folder>` inside a Wine/Proton prefix, preferring
/// existing directories and Steam's `steamuser` account.
pub fn documents_my_games_dir(prefix: &Path, folder: &str) -> PathBuf {
    for user in prefix_users(prefix) {
        if let Some(found) = resolve_existing_ci(&user, &["Documents", "My Games", folder]) {
            return found;
        }
    }
    prefix_fallback_user(prefix)
        .join("Documents")
        .join("My Games")
        .join(folder)
}

/// Resolve `Documents/My Games/Starfield` inside a Wine/Proton prefix.
pub fn starfield_documents_dir(prefix: &Path) -> PathBuf {
    documents_my_games_dir(prefix, "Starfield")
}

fn detect_fo4_resolved(override_path: Option<&Path>) -> Result<Option<GameInstall>> {
    if let Some(path) = override_path {
        let absolute = absolute_dir(path)?;
        let prefix = configured_fo4_prefix()
            .or_else(|| find_existing_steam_prefix(FO4_APP_ID));
        return Ok(Some(fo4_from_dir(&absolute, "override", prefix)));
    }
    if let Some(env_path) = std::env::var_os("MODSMITH_FO4_PATH")
        && !env_path.is_empty()
    {
        return detect_fo4_resolved(Some(Path::new(&env_path)));
    }
    let paths = crate::config::load_game_paths();
    if let Some(config_path) = paths.configured_install_dir("fo4")
        && config_path.is_dir()
    {
        let absolute = absolute_dir(&config_path)?;
        let prefix = configured_fo4_prefix()
            .or_else(|| find_existing_steam_prefix(FO4_APP_ID));
        return Ok(Some(fo4_from_dir(&absolute, "config", prefix)));
    }
    for library in steam_libraries() {
        let install = library
            .join("steamapps")
            .join("common")
            .join(FO4_INSTALL_DIR);
        if !install.is_dir() {
            continue;
        }
        let prefix = configured_fo4_prefix().or_else(|| steam_prefix(&library, FO4_APP_ID));
        let source = format!("steam:{}", library.display());
        return Ok(Some(fo4_from_dir(&install, &source, prefix)));
    }
    Ok(None)
}

/// Detect a Fallout 4 install. `override_path` may point at the install directory
/// or directly at its Data directory. Precedence: CLI override, then
/// `MODSMITH_FO4_PATH`, then persisted `game_paths.json` (when managed), then
/// Steam auto-detection. The Proton/Wine prefix comes from `--prefix-path` at
/// call sites, then `MODSMITH_FO4_PREFIX`, then persisted config, then Steam
/// `compatdata/377160/pfx`.
pub fn detect_fo4(override_path: Option<&Path>) -> Result<Option<GameInstall>> {
    if override_path.is_some()
        || std::env::var_os("MODSMITH_FO4_PATH").is_some_and(|value| !value.is_empty())
    {
        return detect_fo4_resolved(override_path);
    }
    if !crate::config::load_game_paths().is_game_managed("fo4") {
        return Ok(None);
    }
    detect_fo4_resolved(None)
}

/// Auto-detected/config-path install regardless of the managed toggle (used by
/// the Games manager to show what can be added/enabled).
pub fn detect_fo4_installed() -> Result<Option<GameInstall>> {
    detect_fo4_resolved(None)
}

fn cp2077_from_manual(path: &Path, prefix: Option<PathBuf>) -> GameInstall {
    let absolute = match absolute_dir(path) {
        Ok(path) => path,
        Err(_) => path.to_path_buf(),
    };
    cp2077_from_dir(&absolute, "config", prefix)
}

fn detect_cp2077_resolved(override_path: Option<&Path>) -> Result<Option<GameInstall>> {
    if let Some(path) = override_path {
        let absolute = absolute_dir(path)?;
        let prefix = crate::config::load_game_paths()
            .configured_prefix_dir("cp2077")
            .filter(|path| path.is_dir())
            .or_else(|| find_existing_steam_prefix(CP2077_APP_ID));
        return Ok(Some(cp2077_from_dir(&absolute, "override", prefix)));
    }
    if let Some(env_path) = std::env::var_os("MODSMITH_CP2077_PATH")
        && !env_path.is_empty()
    {
        return detect_cp2077_resolved(Some(Path::new(&env_path)));
    }
    let paths = crate::config::load_game_paths();
    if let Some(config_path) = paths.configured_install_dir("cp2077")
        && config_path.is_dir()
    {
        let prefix = paths
            .configured_prefix_dir("cp2077")
            .filter(|path| path.is_dir())
            .or_else(|| find_existing_steam_prefix(CP2077_APP_ID));
        return Ok(Some(cp2077_from_manual(&config_path, prefix)));
    }
    for library in steam_libraries() {
        let install = library
            .join("steamapps")
            .join("common")
            .join(CP2077_INSTALL_DIR);
        if !install.is_dir() {
            continue;
        }
        let prefix = paths
            .configured_prefix_dir("cp2077")
            .filter(|path| path.is_dir())
            .or_else(|| steam_prefix(&library, CP2077_APP_ID));
        let source = format!("steam:{}", library.display());
        return Ok(Some(cp2077_from_dir(&install, &source, prefix)));
    }
    Ok(None)
}

/// Detect a Cyberpunk 2077 install. The install root doubles as the data directory.
pub fn detect_cp2077(override_path: Option<&Path>) -> Result<Option<GameInstall>> {
    if override_path.is_some()
        || std::env::var_os("MODSMITH_CP2077_PATH").is_some_and(|value| !value.is_empty())
    {
        return detect_cp2077_resolved(override_path);
    }
    if !crate::config::load_game_paths().is_game_managed("cp2077") {
        return Ok(None);
    }
    detect_cp2077_resolved(None)
}

pub fn detect_cp2077_installed() -> Result<Option<GameInstall>> {
    detect_cp2077_resolved(None)
}

fn starfield_from_dir(path: &Path, source: &str, prefix: Option<PathBuf>) -> GameInstall {
    let data_dir = if path.join("Data").is_dir() {
        path.join("Data")
    } else {
        path.to_path_buf()
    };
    install_from_dir("starfield", "Starfield", path, data_dir, source, prefix)
}

fn detect_starfield_resolved(override_path: Option<&Path>) -> Result<Option<GameInstall>> {
    if let Some(path) = override_path {
        let absolute = absolute_dir(path)?;
        let prefix = crate::config::load_game_paths()
            .configured_prefix_dir("starfield")
            .filter(|path| path.is_dir())
            .or_else(|| find_existing_steam_prefix(STARFIELD_APP_ID));
        return Ok(Some(starfield_from_dir(&absolute, "override", prefix)));
    }
    if let Some(env_path) = std::env::var_os("MODSMITH_STARFIELD_PATH")
        && !env_path.is_empty()
    {
        return detect_starfield_resolved(Some(Path::new(&env_path)));
    }
    let paths = crate::config::load_game_paths();
    if let Some(config_path) = paths.configured_install_dir("starfield")
        && config_path.is_dir()
    {
        let absolute = absolute_dir(&config_path)?;
        let prefix = paths
            .configured_prefix_dir("starfield")
            .filter(|path| path.is_dir())
            .or_else(|| find_existing_steam_prefix(STARFIELD_APP_ID));
        return Ok(Some(starfield_from_dir(&absolute, "config", prefix)));
    }
    for library in steam_libraries() {
        let install = library
            .join("steamapps")
            .join("common")
            .join(STARFIELD_INSTALL_DIR);
        if !install.is_dir() {
            continue;
        }
        let prefix = paths
            .configured_prefix_dir("starfield")
            .filter(|path| path.is_dir())
            .or_else(|| steam_prefix(&library, STARFIELD_APP_ID));
        let source = format!("steam:{}", library.display());
        return Ok(Some(starfield_from_dir(&install, &source, prefix)));
    }
    Ok(None)
}

/// Detect a Starfield install (managed games only for automatic detection).
pub fn detect_starfield(override_path: Option<&Path>) -> Result<Option<GameInstall>> {
    if override_path.is_some()
        || std::env::var_os("MODSMITH_STARFIELD_PATH").is_some_and(|value| !value.is_empty())
    {
        return detect_starfield_resolved(override_path);
    }
    if !crate::config::load_game_paths().is_game_managed("starfield") {
        return Ok(None);
    }
    detect_starfield_resolved(None)
}

pub fn detect_starfield_installed() -> Result<Option<GameInstall>> {
    detect_starfield_resolved(None)
}

/// Auto-detected/configured install ignoring the managed toggle.
pub fn detect_game_installed(game_id: &str) -> Result<Option<GameInstall>> {
    match canonical_game(game_id) {
        Some("fo4") => detect_fo4_installed(),
        Some("cp2077") => detect_cp2077_installed(),
        Some("starfield") => detect_starfield_installed(),
        _ => Ok(None),
    }
}

fn steam_prefix(library: &Path, app_id: &str) -> Option<PathBuf> {
    let prefix = library
        .join("steamapps")
        .join("compatdata")
        .join(app_id)
        .join("pfx");
    prefix.is_dir().then_some(prefix)
}

/// Detect the install of a supported game by internal id (`fo4`, `cp2077`,
/// `starfield`). Disabled games are skipped unless an explicit override path is
/// supplied.
pub fn detect_game(game_id: &str, override_path: Option<&Path>) -> Result<Option<GameInstall>> {
    match canonical_game(game_id) {
        Some("fo4") => detect_fo4(override_path),
        Some("cp2077") => detect_cp2077(override_path),
        Some("starfield") => detect_starfield(override_path),
        _ => Err(Error::Invalid(format!(
            "game '{game_id}' is not supported (known: fo4, cp2077, starfield)"
        ))),
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct GameRegistryEntry {
    pub id: String,
    pub name: String,
    pub managed: bool,
    pub deploy_supported: bool,
    pub configured_path: Option<String>,
    pub configured_prefix: Option<String>,
    pub install: Option<GameInstall>,
}

/// All supported games with their managed flag, manual paths and the install
/// that auto-detection/configuration currently resolves (ignoring the toggle).
pub fn game_registry() -> Result<Vec<GameRegistryEntry>> {
    let paths = crate::config::load_game_paths();
    let mut entries = Vec::new();
    for id in SUPPORTED_GAME_IDS {
        entries.push(GameRegistryEntry {
            id: id.to_owned(),
            name: display_name(id).to_owned(),
            managed: paths.is_game_managed(id),
            deploy_supported: matches!(id, "fo4" | "cp2077" | "starfield"),
            configured_path: paths
                .configured_install_dir(id)
                .map(|path| path.display().to_string()),
            configured_prefix: paths
                .configured_prefix_dir(id)
                .map(|path| path.display().to_string()),
            install: detect_game_installed(id)?,
        });
    }
    Ok(entries)
}

/// Detect all supported games. With an explicit `override_path`, classify the
/// directory by its contents so a single path isn't reported as every game.
pub fn detect_all(override_path: Option<&Path>) -> Result<Vec<GameInstall>> {
    if let Some(path) = override_path {
        let absolute = absolute_dir(path)?;
        let name = absolute
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        let is_fo4 = absolute.join("Data").is_dir()
            || name == "data"
            || name.contains("fallout 4")
            || absolute.join("Fallout4.exe").is_file();
        let is_cp = absolute.join("bin/x64").is_dir()
            || absolute.join("r6").is_dir()
            || name.contains("cyberpunk");
        if is_cp && !is_fo4 {
            return Ok(vec![cp2077_from_dir(&absolute, "override", None)]);
        }
        return Ok(vec![fo4_from_dir(&absolute, "override", None)]);
    }
    let mut found = Vec::new();
    if let Some(game) = detect_fo4(None)? {
        found.push(game);
    }
    if let Some(game) = detect_cp2077(None)? {
        found.push(game);
    }
    if let Some(game) = detect_starfield(None)? {
        found.push(game);
    }
    Ok(found)
}


#[cfg(test)]
mod nexus_id_tests {
    use super::*;

    #[test]
    fn resolves_wine_user_dirs_for_custom_prefixes() {
        let tmp = tempfile::tempdir().unwrap();
        let prefix = tmp.path().join("pfx");
        let user = prefix.join("drive_c/users/alice");
        std::fs::create_dir_all(user.join("AppData/Local/Fallout4")).unwrap();
        std::fs::create_dir_all(user.join("Documents/My Games/Fallout4")).unwrap();
        assert_eq!(fo4_local_appdata_dir(&prefix), user.join("AppData/Local/Fallout4"));
        assert_eq!(fo4_documents_dir(&prefix), user.join("Documents/My Games/Fallout4"));
        std::fs::create_dir_all(user.join("AppData/Local/Starfield")).unwrap();
        std::fs::create_dir_all(user.join("Documents/My Games/Starfield")).unwrap();
        assert_eq!(
            starfield_local_appdata_dir(&prefix),
            user.join("AppData/Local/Starfield")
        );
        assert_eq!(
            starfield_documents_dir(&prefix),
            user.join("Documents/My Games/Starfield")
        );
        // Missing dirs fall back to steamuser when no user exists yet.
        let empty = tmp.path().join("empty-prefix");
        assert_eq!(
            fo4_local_appdata_dir(&empty),
            empty.join("drive_c/users/steamuser/AppData/Local/Fallout4")
        );
        assert_eq!(
            starfield_local_appdata_dir(&empty),
            empty.join("drive_c/users/steamuser/AppData/Local/Starfield")
        );
    }

    #[test]
    fn maps_nexus_game_ids() {
        assert_eq!(nexus_game_id("fo4"), Some(1151));
        assert_eq!(nexus_game_id("cp2077"), Some(3333));
        assert_eq!(nexus_game_id("starfield"), Some(4187));
        assert_eq!(nexus_game_id("unknown"), None);
    }
}
