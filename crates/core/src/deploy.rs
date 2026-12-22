use std::collections::BTreeMap;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::collections;
use crate::config;
use crate::error::{Error, Result};
use crate::games;
use crate::profile_settings;
use crate::hash::sha256_file;
use crate::loadorder::{self, LoadOrderEntry};
use crate::store::{Store, read_json, safe_target_path, write_json_atomic};

fn default_root() -> String {
    "data".to_owned()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DeployEntry {
    pub target: String,
    /// `data` (game data directory) or `game` (install root, e.g. FO4 preloader
    /// XML/DLL next to the executable).
    #[serde(default = "default_root")]
    pub root: String,
    pub mod_id: String,
    pub sha256: String,
    pub size: u64,
    pub method: String,
    pub backup: Option<String>,
}

impl DeployEntry {
    fn key(&self) -> String {
        key_for(&self.root, &self.target)
    }
}

/// Manager-generated file tracked in the deploy manifest so purge/deploy can
/// restore the previous content (e.g. CP2077 `archive/pc/mod/modlist.txt`).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct GeneratedFile {
    pub target: String,
    pub sha256: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub backup: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct GeneratedFileAction {
    pub target: String,
    pub action: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub backup: Option<String>,
}

fn key_for(root: &str, target: &str) -> String {
    if root == "game" {
        format!("@game/{target}")
    } else {
        target.to_owned()
    }
}

fn normalize_key(key: &str) -> String {
    key.to_ascii_lowercase()
}

fn root_name(deploy_root: Option<&str>) -> &'static str {
    match deploy_root {
        Some(value) if value.eq_ignore_ascii_case("game") => "game",
        _ => "data",
    }
}

/// Directory that an entry's relative target is resolved against. For FO4 the
/// manifest stores the `Data` directory, so `game` root is its parent.
fn base_dir<'a>(data_dir: &'a Path, root: &str) -> &'a Path {
    if root == "game"
        && data_dir
            .file_name()
            .and_then(|name| name.to_str())
            .is_some_and(|name| name.eq_ignore_ascii_case("data"))
        && let Some(parent) = data_dir.parent()
    {
        return parent;
    }
    data_dir
}

/// Resolve a target path beneath the game directory the way a case-insensitive
/// Windows filesystem would: each existing directory component is matched
/// case-insensitively (exact case preferred) so `scripts/` and `Scripts/` merge
/// instead of becoming two separate Linux directories.
/// CP2077 runs natively on Linux (case-sensitive), so its known game folders must
/// keep their exact lowercase spelling even when a mod archive uses different case.
/// Names below a known prefix (e.g. REDmod folder names) keep their original case.
fn canonical_cp2077_target(target: &str) -> String {
    const KNOWN: [&str; 34] = [
        "archive",
        "archive/pc",
        "archive/pc/mod",
        "archive/pc/content",
        "archive/pc/ep1",
        "bin",
        "bin/x64",
        "bin/x64/plugins",
        "bin/x64/plugins/cyber_engine_tweaks",
        "bin/x64/plugins/cyber_engine_tweaks/mods",
        "bin/x64/plugins/cyber_engine_tweaks/mods/cyberenginetweaks",
        "bin/x64/plugins/red4ext",
        "bin/x64/plugins/red4ext/plugins",
        "r6",
        "r6/scripts",
        "r6/tweaks",
        "r6/input",
        "r6/config",
        "r6/cache",
        "r6/cache/modded",
        "mods",
        "red4ext",
        "engine",
        "engine/config",
        "tools",
        "redmod",
        "steam",
        "steam_settings",
        "steamapps",
        "bin/x64/plugins/cyber_engine_tweaks/mods/cyberenginetweaks/cache",
        "r6/scripts/cyberpunk2077",
        "r6/tweaks/cyberpunk2077",
        "r6/input/cyberpunk2077",
        "red4ext/plugins",
    ];
    let components: Vec<&str> = target.split('/').collect();
    if components.len() < 2 {
        return target.to_owned();
    }
    let mut out: Vec<String> = Vec::new();
    let mut prefix = String::new();
    let mut index = 0usize;
    while index < components.len() - 1 {
        let lower = components[index].to_ascii_lowercase();
        let candidate = if prefix.is_empty() {
            lower.clone()
        } else {
            format!("{prefix}/{lower}")
        };
        if KNOWN.contains(&candidate.as_str()) {
            out.push(lower);
            prefix = candidate;
            index += 1;
        } else {
            break;
        }
    }
    for component in &components[index..] {
        out.push((*component).to_owned());
    }
    out.join("/")
}

fn entry_path(data_dir: &Path, root: &str, target: &str) -> PathBuf {
    let mut current = base_dir(data_dir, root).to_path_buf();
    for component in target.split('/').filter(|c| !c.is_empty() && *c != ".") {
        if current.is_dir()
            && let Ok(entries) = std::fs::read_dir(&current)
        {
            let mut exact = None;
            let mut insensitive = None;
            for entry in entries.flatten() {
                let name = entry.file_name().to_string_lossy().into_owned();
                if name == component {
                    exact = Some(name);
                    break;
                }
                if insensitive.is_none() && name.eq_ignore_ascii_case(component) {
                    insensitive = Some(name);
                }
            }
            if let Some(name) = exact.or(insensitive) {
                current.push(name);
                continue;
            }
        }
        current.push(component);
    }
    current
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DeployManifest {
    pub profile: String,
    pub game: String,
    pub data_dir: String,
    pub entries: Vec<DeployEntry>,
    #[serde(default)]
    pub generated_files: Vec<GeneratedFile>,
    pub updated_at: u64,
    /// Hash of the profile state (mod order, mod metadata and profile settings)
    /// used to skip a full deploy when nothing changed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub profile_fingerprint: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ParkedDll {
    pub target: String,
    pub parked_path: String,
}

#[derive(Debug, Clone, Serialize, Default)]
pub struct OperationReport {
    pub profile: String,
    pub game: String,
    pub data_dir: String,
    pub dry_run: bool,
    pub linked: usize,
    pub copied: usize,
    pub unchanged: usize,
    pub removed: usize,
    pub restored: usize,
    pub backed_up: usize,
    pub files: usize,
    pub skipped_modified: Vec<String>,
    /// Effective deploy/load order after applying category ranks (lowest first).
    pub load_order: Vec<LoadOrderEntry>,
    /// DLLs that were moved out of the game directory with a `.off` extension
    /// because their mod was disabled, removed or purged.
    pub parked_dlls: Vec<ParkedDll>,
    /// Manager-generated files (e.g. CP2077 archive/REDmod modlists) created/updated/restored.
    #[serde(default)]
    pub generated_files: Vec<GeneratedFileAction>,
    #[serde(default)]
    pub load_order_warnings: Vec<String>,
    /// Result of running `tools/redmod/bin/redMod.exe deploy` for CP2077 profiles
    /// with deployed `mods/<folder>` REDmods (Proton/Wine).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub redmod_deploy: Option<RedmodDeployReport>,
    /// Profile-local game settings applied during deploy (e.g. CP2077 UserSettings.json).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub profile_settings: Option<profile_settings::ProfileSettingsReport>,
    /// True when launching found the existing deployment already up to date
    /// and skipped a full deploy.
    #[serde(default)]
    pub up_to_date: bool,
}

#[derive(Debug, Clone, Serialize, Default)]
pub struct RedmodDeployReport {
    pub attempted: bool,
    pub success: bool,
    pub tool_installed: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub runner: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub exit_code: Option<i32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub modlist: Option<String>,
    #[serde(default)]
    pub output: String,
    #[serde(default)]
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, Copy, Default)]
pub struct DeployOptions<'a> {
    pub game_path: Option<&'a Path>,
    pub dry_run: bool,
    pub force: bool,
    pub yes: bool,
}

/// Coarse-grained progress event for long-running deploy/purge operations.
/// `total == 0` means the phase is indeterminate (e.g. waiting on an external
/// tool such as REDmod).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OperationProgress {
    pub phase: &'static str,
    pub done: usize,
    pub total: usize,
}

fn manifest_path(store: &Store, profile: &str) -> PathBuf {
    store.deploy_dir().join(format!("{profile}.json"))
}

pub fn load_manifest(store: &Store, profile: &str) -> Result<Option<DeployManifest>> {
    let path = manifest_path(store, profile);
    if !path.exists() {
        return Ok(None);
    }
    Ok(Some(read_json(&path)?))
}

pub fn list_manifests(store: &Store) -> Result<Vec<DeployManifest>> {
    let mut manifests = Vec::new();
    for entry in std::fs::read_dir(store.deploy_dir())? {
        let entry = entry?;
        let path = entry.path();
        if path.extension().and_then(|e| e.to_str()) != Some("json") {
            continue;
        }
        if path.is_file() {
            manifests.push(read_json::<DeployManifest>(&path)?);
        }
    }
    manifests.sort_by(|a, b| a.profile.cmp(&b.profile));
    Ok(manifests)
}

fn backup_rel_path(profile: &str, key: &str) -> String {
    format!("backups/{profile}/{key}")
}

fn unique_backup_path(store: &Store, profile: &str, key: &str) -> PathBuf {
    let base = store.root().join(backup_rel_path(profile, key));
    if !base.exists() {
        return base;
    }
    for n in 1..10_000 {
        let candidate = PathBuf::from(format!("{}.{n}", base.display()));
        if !candidate.exists() {
            return candidate;
        }
    }
    base
}

fn same_device(a: &Path, b: &Path) -> bool {
    match (std::fs::metadata(a), std::fs::metadata(b)) {
        (Ok(ma), Ok(mb)) => ma.dev() == mb.dev(),
        _ => false,
    }
}

pub fn is_dll_target(target: &str) -> bool {
    Path::new(target)
        .extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("dll"))
}

fn parked_rel_path(profile: &str, key: &str) -> String {
    format!("parked-dlls/{profile}/{key}.off")
}

/// Move a deployed DLL out of the game directory into the store's parked folder
/// with an additional `.off` extension so it can never be loaded.
fn park_dll(
    store: &Store,
    profile: &str,
    source: &Path,
    key: &str,
) -> Result<Option<ParkedDll>> {
    match std::fs::symlink_metadata(source) {
        Ok(meta) if meta.file_type().is_file() => {}
        _ => return Ok(None),
    }
    let parked = store.root().join(parked_rel_path(profile, key));
    if let Some(parent) = parked.parent() {
        std::fs::create_dir_all(parent)?;
    }
    // A previous parked copy can be a hardlink to the same store inode as the
    // newly redeployed DLL; rename() onto the same inode is a no-op and would
    // leave the active DLL in place, so drop the old parked copy first.
    if parked.exists() {
        std::fs::remove_file(&parked)?;
    }
    if std::fs::rename(source, &parked).is_err() {
        std::fs::copy(source, &parked)?;
        std::fs::remove_file(source)?;
    }
    Ok(Some(ParkedDll {
        target: key.to_owned(),
        parked_path: parked.display().to_string(),
    }))
}

/// Immediately deactivate any deployed DLLs belonging to `mod_id` for a profile:
/// move them to the parked `.off` location and drop them from the deploy manifest.
/// Non-DLL files stay deployed until the next deploy/purge.
pub fn deactivate_mod_dlls(
    store: &Store,
    profile_name: &str,
    mod_id: &str,
) -> Result<Vec<ParkedDll>> {
    let Some(manifest) = load_manifest(store, profile_name)? else {
        return Ok(Vec::new());
    };
    let data_dir = PathBuf::from(&manifest.data_dir);
    let mut parked = Vec::new();
    let mut kept = Vec::new();
    let mut changed = false;
    for entry in &manifest.entries {
        if entry.mod_id == mod_id && is_dll_target(&entry.target) {
            let source = entry_path(&data_dir, &entry.root, &entry.target);
            if let Some(item) = park_dll(store, profile_name, &source, &entry.key())? {
                parked.push(item);
            }
            changed = true;
        } else {
            kept.push(entry.clone());
        }
    }
    if changed {
        let path = manifest_path(store, profile_name);
        if kept.is_empty() {
            if path.exists() {
                std::fs::remove_file(&path)?;
            }
        } else {
            let updated = DeployManifest {
                entries: kept,
                updated_at: config::now_unix(),
                ..manifest
            };
            write_json_atomic(&path, &updated)?;
        }
    }
    Ok(parked)
}

fn file_hash_if_regular(path: &Path) -> Option<String> {
    match std::fs::symlink_metadata(path) {
        Ok(meta) if meta.file_type().is_file() => sha256_file(path).ok(),
        _ => None,
    }
}

fn place_file(store_file: &Path, target: &Path, want_hardlink: bool) -> Result<&'static str> {
    if let Some(parent) = target.parent() {
        std::fs::create_dir_all(parent)?;
    }
    if want_hardlink && std::fs::hard_link(store_file, target).is_ok() {
        return Ok("hardlink");
    }
    std::fs::copy(store_file, target)?;
    Ok("copy")
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Action {
    Unchanged,
    Create,
    Replace,
    ReplaceBackup,
}

struct PlannedFile {
    mod_id: String,
    sha256: String,
    size: u64,
    source: PathBuf,
    root: String,
    target: String,
}

struct PlannedGeneratedFile {
    target: String,
    content: Vec<u8>,
    sha256: String,
}

fn cp2077_archive_plan(
    desired: &BTreeMap<String, PlannedFile>,
    collection_state: Option<&collections::CollectionState>,
    warnings: &mut Vec<String>,
) -> Option<PlannedGeneratedFile> {
    let mod_ships_modlist = desired.values().any(|planned| {
        planned.root == "data" && planned.target.eq_ignore_ascii_case("archive/pc/mod/modlist.txt")
    });
    if mod_ships_modlist {
        warnings.push(
            "archive/pc/mod/modlist.txt is shipped by an enabled mod; generated collection archive order was not written"
                .to_owned(),
        );
        return None;
    }
    let order = collection_state.and_then(|state| {
        state
            .file_load_orders
            .iter()
            .find(|order| order.id.eq_ignore_ascii_case("cyberpunk2077-archive"))
    })?;
    if order.entries.is_empty() {
        return None;
    }
    let mut deployed: BTreeMap<String, String> = BTreeMap::new();
    for planned in desired.values() {
        if planned.root != "data" {
            continue;
        }
        let target = planned.target.replace('\\', "/");
        let lower = target.to_ascii_lowercase();
        let Some(rest) = lower.strip_prefix("archive/pc/mod/") else {
            continue;
        };
        if rest.contains('/') {
            continue;
        }
        let original_name = target.rsplit('/').next().unwrap_or(&target);
        if original_name.to_ascii_lowercase().ends_with(".archive") {
            deployed
                .entry(original_name.to_ascii_lowercase())
                .or_insert_with(|| original_name.to_owned());
        }
    }
    let mut lines: Vec<String> = Vec::new();
    let mut seen = std::collections::HashSet::new();
    let mut missing = 0usize;
    for entry in &order.entries {
        if !entry.enabled {
            continue;
        }
        let raw = entry.display_name().trim();
        let filename = raw.rsplit(['/', '\\']).next().unwrap_or(raw).trim();
        if filename.is_empty() || !filename.to_ascii_lowercase().ends_with(".archive") {
            continue;
        }
        let key = filename.to_ascii_lowercase();
        let Some(actual) = deployed.get(&key) else {
            missing += 1;
            continue;
        };
        if seen.insert(key) {
            lines.push(actual.clone());
        }
    }
    if missing > 0 {
        warnings.push(format!(
            "collection archive load order references {} archive(s) not deployed in this profile; omitted from modlist.txt",
            missing
        ));
    }
    let mut extras: Vec<String> = deployed
        .iter()
        .filter(|(key, _)| !seen.contains(*key))
        .map(|(_, name)| name.clone())
        .collect();
    extras.sort();
    lines.extend(extras);
    if lines.is_empty() {
        return None;
    }
    let mut content = String::new();
    for line in &lines {
        content.push_str(line);
        content.push('\n');
    }
    let bytes = content.into_bytes();
    let sha256 = crate::hash::sha256_bytes(&bytes);
    Some(PlannedGeneratedFile {
        target: "archive/pc/mod/modlist.txt".to_owned(),
        content: bytes,
        sha256,
    })
}

/// redMod rebuilds changed files but does not notice a pure load-order change
/// when the same set of mods is already compiled. Like Vortex, clear the
/// generated `r6/cache/modded` directory before redeploying in that case.
fn cp2077_redmod_reorder_requires_reset(previous: &[u8], next: &[u8]) -> bool {
    let (Ok(previous), Ok(next)) = (std::str::from_utf8(previous), std::str::from_utf8(next))
    else {
        return true;
    };
    let lines = |text: &str| -> Vec<String> {
        text.split('\n')
            .map(|line| line.trim_end_matches('\r'))
            .filter(|line| !line.is_empty())
            .map(str::to_owned)
            .collect()
    };
    let previous_lines = lines(previous);
    let next_lines = lines(next);
    let mut previous_sorted = previous_lines.clone();
    let mut next_sorted = next_lines.clone();
    previous_sorted.sort();
    next_sorted.sort();
    previous_sorted == next_sorted && previous_lines != next_lines
}

fn cp2077_redmod_folders(desired: &BTreeMap<String, PlannedFile>) -> BTreeMap<String, String> {
    let mut deployed: BTreeMap<String, String> = BTreeMap::new();
    for planned in desired.values() {
        if planned.root != "data" {
            continue;
        }
        let target = planned.target.replace('\\', "/");
        let lower = target.to_ascii_lowercase();
        let Some(rest) = lower.strip_prefix("mods/") else {
            continue;
        };
        let Some((folder_lower, _)) = rest.split_once('/') else {
            continue;
        };
        if folder_lower.is_empty() {
            continue;
        }
        let original_folder = target
            .split('/')
            .nth(1)
            .unwrap_or(folder_lower)
            .to_owned();
        deployed
            .entry(folder_lower.to_owned())
            .or_insert(original_folder);
    }
    deployed
}

fn cp2077_redmod_plan(
    desired: &BTreeMap<String, PlannedFile>,
    collection_state: Option<&collections::CollectionState>,
    warnings: &mut Vec<String>,
) -> Option<PlannedGeneratedFile> {
    let mod_ships_modlist = desired.values().any(|planned| {
        planned.root == "data" && planned.target.eq_ignore_ascii_case("V2077/modlist.txt")
    });
    if mod_ships_modlist {
        warnings.push(
            "V2077/modlist.txt is shipped by an enabled mod; generated collection REDmod order was not written"
                .to_owned(),
        );
        return None;
    }
    let deployed = cp2077_redmod_folders(desired);
    if deployed.is_empty() {
        return None;
    }
    let order = collection_state.and_then(|state| {
        state
            .file_load_orders
            .iter()
            .find(|order| order.id.eq_ignore_ascii_case("cyberpunk2077-redmod"))
    });
    let mut lines: Vec<String> = Vec::new();
    let mut seen = std::collections::HashSet::new();
    let mut missing = 0usize;
    if let Some(order) = order {
        for entry in &order.entries {
            if !entry.enabled {
                continue;
            }
            let mut candidates: Vec<&str> = Vec::new();
            if let Some(path) = entry.redmod_path.as_deref() {
                candidates.push(path);
            }
            candidates.push(entry.id.as_str());
            candidates.push(entry.name.as_str());
            let folder = candidates.into_iter().find_map(|candidate| {
                let normalized = candidate.trim().replace('\\', "/");
                let basename = normalized
                    .trim_end_matches('/')
                    .rsplit('/')
                    .next()
                    .unwrap_or(normalized.as_str())
                    .trim();
                if basename.is_empty() {
                    return None;
                }
                deployed.get(&basename.to_ascii_lowercase()).cloned()
            });
            let Some(folder) = folder else {
                missing += 1;
                continue;
            };
            let key = folder.to_ascii_lowercase();
            if seen.insert(key) {
                lines.push(folder);
            }
        }
    }
    if missing > 0 {
        warnings.push(format!(
            "collection REDmod load order references {} mod folder(s) not deployed in this profile; omitted from V2077/modlist.txt",
            missing
        ));
    }
    let mut extras: Vec<String> = deployed
        .iter()
        .filter(|(key, _)| !seen.contains(*key))
        .map(|(_, name)| name.clone())
        .collect();
    extras.sort();
    lines.extend(extras);
    if lines.is_empty() {
        return None;
    }
    // redMod reads the load-order file with Windows (CRLF) line endings.
    let content = lines.join("\r\n");
    let bytes = content.into_bytes();
    let sha256 = crate::hash::sha256_bytes(&bytes);
    Some(PlannedGeneratedFile {
        target: "V2077/modlist.txt".to_owned(),
        content: bytes,
        sha256,
    })
}

pub(crate) fn find_proton_script() -> Option<PathBuf> {
    if let Some(raw) = std::env::var_os("MODSMITH_PROTON")
        && !raw.is_empty()
    {
        let path = PathBuf::from(raw);
        if path.is_file() {
            return Some(path);
        }
    }
    let mut candidates: Vec<PathBuf> = Vec::new();
    for library in games::steam_libraries() {
        let common = library.join("steamapps").join("common");
        let Ok(entries) = std::fs::read_dir(&common) else {
            continue;
        };
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().to_ascii_lowercase();
            if !name.starts_with("proton") {
                continue;
            }
            let script = entry.path().join("proton");
            if script.is_file() {
                candidates.push(script);
            }
        }
    }
    candidates.sort_by_key(|path| path.to_string_lossy().to_ascii_lowercase());
    candidates.pop()
}

fn default_cp2077_compat_data() -> Option<PathBuf> {
    for library in games::steam_libraries() {
        let candidate = library
            .join("steamapps")
            .join("compatdata")
            .join(games::CP2077_APP_ID);
        if candidate.join("pfx").is_dir() {
            return Some(candidate);
        }
    }
    None
}

pub(crate) fn steam_root_from_compat_data(compat_data: &Path) -> Option<PathBuf> {
    compat_data
        .ancestors()
        .find(|path| path.file_name().and_then(|name| name.to_str()) == Some("steamapps"))
        .and_then(Path::parent)
        .map(Path::to_path_buf)
}

fn tail_text(text: &str, max_chars: usize) -> String {
    let count = text.chars().count();
    if count <= max_chars {
        return text.to_owned();
    }
    text.chars().skip(count - max_chars).collect()
}

/// redMod.exe is a Windows binary, so paths passed on its command line must use
/// Wine's `Z:` drive mapping for the host root.
pub(crate) fn wine_path(path: &Path) -> String {
    let text = path.to_string_lossy().replace('/', "\\");
    if text.starts_with("\\\\") || text.chars().nth(1) == Some(':') {
        text
    } else if text.starts_with('\\') {
        format!("Z:{text}")
    } else {
        format!("Z:\\{text}")
    }
}

fn redmod_log_path(redmod_exe: &Path) -> Option<PathBuf> {
    redmod_exe.parent().map(|dir| dir.join("REDmodLog.txt"))
}

/// Run `tools/redmod/bin/redMod.exe deploy` for a CP2077 install via Proton/Wine.
/// `compat_data` is the Steam `compatdata/1091500` directory (not the `pfx`
/// subdirectory); when omitted it is discovered from Steam libraries.
pub fn run_cp2077_redmod_deploy(
    game_root: &Path,
    compat_data: Option<&Path>,
    proton_override: Option<&Path>,
) -> RedmodDeployReport {
    let redmod_exe = game_root.join("tools/redmod/bin/redMod.exe");
    let metadata = game_root.join("tools/redmod/metadata.json");
    let modlist = game_root.join("V2077/modlist.txt");
    if !redmod_exe.is_file() || !metadata.is_file() {
        return RedmodDeployReport {
            attempted: false,
            success: true,
            tool_installed: false,
            warnings: vec![format!(
                "REDmod tooling not installed at {}; REDmod deployment skipped",
                redmod_exe.display()
            )],
            ..Default::default()
        };
    }
    if !modlist.is_file() {
        return RedmodDeployReport {
            attempted: false,
            success: true,
            tool_installed: true,
            warnings: vec![format!(
                "REDmod deployment skipped: {} does not exist (no REDmod order generated)",
                modlist.display()
            )],
            ..Default::default()
        };
    }
    let Some(proton) = proton_override
        .map(Path::to_path_buf)
        .or_else(find_proton_script)
    else {
        return RedmodDeployReport {
            attempted: false,
            success: true,
            tool_installed: true,
            modlist: Some(modlist.display().to_string()),
            warnings: vec![
                "REDmod tooling is installed but no Proton runner was found (set MODSMITH_PROTON to a Proton script); REDmod deployment skipped"
                    .to_owned(),
            ],
            ..Default::default()
        };
    };
    let compat = compat_data
        .map(Path::to_path_buf)
        .or_else(default_cp2077_compat_data);
    let Some(compat) = compat else {
        return RedmodDeployReport {
            attempted: false,
            success: true,
            tool_installed: true,
            runner: Some(proton.display().to_string()),
            modlist: Some(modlist.display().to_string()),
            warnings: vec![format!(
                "REDmod deployment skipped: Proton prefix compatdata/{} not found",
                games::CP2077_APP_ID
            )],
            ..Default::default()
        };
    };
    let mut command = std::process::Command::new(&proton);
    command
        .arg("run")
        .arg(&redmod_exe)
        .arg("deploy")
        .arg("-reportProgress")
        .arg("-root")
        .arg(wine_path(game_root))
        .arg(format!("-rttiSchemaPath={}", wine_path(&metadata)))
        .arg(format!("-modlist={}", wine_path(&modlist)))
        .current_dir(redmod_exe.parent().unwrap_or(game_root))
        .env("STEAM_COMPAT_DATA_PATH", &compat)
        .env("STEAM_COMPAT_APP_ID", games::CP2077_APP_ID)
        .stdin(std::process::Stdio::null());
    if let Some(steam_root) = steam_root_from_compat_data(&compat) {
        command.env("STEAM_COMPAT_CLIENT_INSTALL_PATH", steam_root);
    }
    let output = command.output();
    let mut report = RedmodDeployReport {
        attempted: true,
        success: false,
        tool_installed: true,
        runner: Some(proton.display().to_string()),
        modlist: Some(modlist.display().to_string()),
        ..Default::default()
    };
    match output {
        Ok(output) => {
            let log = redmod_log_path(&redmod_exe)
                .and_then(|path| std::fs::read_to_string(path).ok())
                .unwrap_or_default();
            let log = log.trim();
            let log_lower = log.to_ascii_lowercase();
            let error_lines: Vec<&str> = log
                .lines()
                .map(str::trim)
                .filter(|line| {
                    let lower = line.to_ascii_lowercase();
                    lower.contains("[redmod][error]")
                        || lower.contains("invalid root path")
                        || lower.contains("has failed")
                        || lower.contains("deployment failed")
                })
                .collect();
            let log_failed = !error_lines.is_empty();
            let log_succeeded = log_lower.contains("commandlet deploy has succeeded");
            let mut parts: Vec<String> = Vec::new();
            let stdout = String::from_utf8_lossy(&output.stdout).trim().to_owned();
            if !stdout.is_empty() {
                parts.push(stdout);
            }
            let stderr = String::from_utf8_lossy(&output.stderr).trim().to_owned();
            if !stderr.is_empty() {
                parts.push(stderr);
            }
            if !log.is_empty() {
                parts.push(log.to_owned());
            }
            let combined = parts.join("\n");
            report.output = tail_text(&combined, 8000);
            report.exit_code = output.status.code();
            report.success = output.status.success()
                && !log_failed
                && (log.is_empty() || log_succeeded);
            if !report.success {
                let reason = if !error_lines.is_empty() {
                    tail_text(&error_lines.join("; "), 500)
                } else if !log.is_empty() && !log_succeeded {
                    tail_text(log, 500)
                } else if !report.output.trim().is_empty() {
                    tail_text(report.output.trim(), 500)
                } else {
                    format!("exit code {}", output.status.code().unwrap_or(-1))
                };
                report.warnings.push(format!("REDmod deploy failed: {reason}"));
            }
        }
        Err(error) => {
            report.attempted = false;
            report.success = true;
            report
                .warnings
                .push(format!("REDmod deploy could not start Proton: {error}"));
        }
    }
    report
}

fn build_cp2077_generated_files(
    profile: &crate::store::Profile,
    desired: &BTreeMap<String, PlannedFile>,
    collection_state: Option<&collections::CollectionState>,
) -> (Vec<PlannedGeneratedFile>, Vec<String>) {
    let mut warnings: Vec<String> = collection_state
        .map(|state| state.load_order_warnings.clone())
        .unwrap_or_default();
    if profile.game != "cp2077" {
        return (Vec::new(), warnings);
    }
    let mut files = Vec::new();
    if let Some(plan) = cp2077_archive_plan(desired, collection_state, &mut warnings) {
        files.push(plan);
    }
    if let Some(plan) = cp2077_redmod_plan(desired, collection_state, &mut warnings) {
        files.push(plan);
    }
    (files, warnings)
}

pub fn deploy(store: &Store, profile_name: &str, opts: DeployOptions<'_>) -> Result<OperationReport> {
    deploy_impl(store, profile_name, opts, None)
}

pub fn deploy_with_progress(
    store: &Store,
    profile_name: &str,
    opts: DeployOptions<'_>,
    progress: &mut dyn FnMut(OperationProgress),
) -> Result<OperationReport> {
    deploy_impl(store, profile_name, opts, Some(progress))
}

fn deploy_impl(
    store: &Store,
    profile_name: &str,
    opts: DeployOptions<'_>,
    mut progress: Option<&mut dyn FnMut(OperationProgress)>,
) -> Result<OperationReport> {
    let report_progress = |progress: &mut Option<&mut dyn FnMut(OperationProgress)>,
                           phase: &'static str,
                           done: usize,
                           total: usize| {
        if let Some(callback) = progress.as_mut() {
            callback(OperationProgress { phase, done, total });
        }
    };
    report_progress(&mut progress, "preparing profile", 0, 0);
    let profile = store.load_profile(profile_name)?;
    if !matches!(profile.game.as_str(), "fo4" | "cp2077" | "starfield") {
        return Err(Error::Invalid(format!(
            "game '{}' is not deployable yet (supported: fo4, cp2077, starfield)",
            profile.game
        )));
    }
    if opts.game_path.is_none() && !games::is_managed(&profile.game) {
        return Err(Error::Invalid(format!(
            "game '{}' is not managed in ModSmith; enable it in Games settings or add a manual install path (or pass --game-path for a one-off override)",
            profile.game
        )));
    }
    let install = games::detect_game(&profile.game, opts.game_path)?
        .ok_or_else(|| Error::NotFound(format!("game install not found for '{}'", profile.game)))?;
    let install_prefix_dir = install.prefix_dir.clone();
    let data_dir = std::fs::canonicalize(&install.data_dir).map_err(|_| {
        Error::NotFound(format!(
            "game data directory not found: {}",
            install.data_dir
        ))
    })?;
    if !data_dir.is_dir() {
        return Err(Error::Invalid(format!(
            "game data path is not a directory: {}",
            data_dir.display()
        )));
    }
    let data_dir_str = data_dir.display().to_string();

    for other in list_manifests(store)? {
        if other.profile == profile_name
            || (other.entries.is_empty() && other.generated_files.is_empty())
        {
            continue;
        }
        if let Ok(other_dir) = std::fs::canonicalize(&other.data_dir)
            && other_dir == data_dir
        {
            return Err(Error::Conflict(format!(
                "profile '{}' is already deployed to {}; purge it first",
                other.profile,
                data_dir.display()
            )));
        }
    }

    let existing_manifest = load_manifest(store, profile_name)?;
    if let Some(manifest) = &existing_manifest
        && (!manifest.entries.is_empty() || !manifest.generated_files.is_empty())
    {
        let manifest_dir = std::fs::canonicalize(&manifest.data_dir).map_err(|_| {
            Error::Conflict(format!(
                "existing deploy for profile '{profile_name}' targets {}, which no longer exists; run purge --yes first",
                manifest.data_dir
            ))
        })?;
        if manifest_dir != data_dir {
            return Err(Error::Conflict(format!(
                "profile '{profile_name}' is already deployed to {}; purge it first",
                manifest_dir.display()
            )));
        }
    }
    let existing: BTreeMap<String, DeployEntry> = existing_manifest
        .as_ref()
        .map(|m| {
            m.entries
                .iter()
                .map(|e| (normalize_key(&e.key()), e.clone()))
                .collect()
        })
        .unwrap_or_default();

    // Effective load order: default category order (uncategorised first, then
    // FOUNDATION .. OVERWRITE), preserving enable order inside each bucket.
    // Later mods win file conflicts.
    let mut records: BTreeMap<String, crate::store::ModRecord> = BTreeMap::new();
    for mod_id in &profile.mods {
        records.insert(mod_id.clone(), store.load_mod(mod_id)?);
    }
    let mod_order_edges = collections::load_mod_order_edges(store, profile_name)?;
    let cp2077 = profile.game.eq_ignore_ascii_case("cp2077");
    let ordered_ids = loadorder::sort_mod_ids_with_edges(
        &profile.mods,
        |id| {
            if cp2077 {
                None
            } else {
                records.get(id).and_then(|record| record.category.clone())
            }
        },
        &mod_order_edges,
    );
    let load_order: Vec<LoadOrderEntry> = ordered_ids
        .iter()
        .enumerate()
        .map(|(index, id)| {
            let record = &records[id];
            LoadOrderEntry {
                position: index + 1,
                mod_id: id.clone(),
                name: record.name.clone(),
                category: loadorder::category_label_for_game(
                    record.category.as_deref(),
                    &profile.game,
                )
                .to_owned(),
                rank: loadorder::category_rank_for_game(
                    record.category.as_deref(),
                    &profile.game,
                ),
            }
        })
        .collect();

    let mut desired: BTreeMap<String, PlannedFile> = BTreeMap::new();
    for mod_id in &ordered_ids {
        let record = &records[mod_id];
        let root = root_name(record.deploy_root.as_deref()).to_owned();
        for file in &record.files {
            let _ = safe_target_path(&file.path)?;
            let physical = file.source_path.as_deref().unwrap_or(&file.path);
            let _ = safe_target_path(physical)?;
            let source = store.mod_content_path(&record.id, physical);
            let file_root = file
                .root
                .as_deref()
                .map(|r| root_name(Some(r)))
                .unwrap_or(root.as_str());
            let target = if profile.game == "cp2077" && file_root == "data" {
                canonical_cp2077_target(&file.path)
            } else {
                file.path.clone()
            };
            let key = normalize_key(&key_for(file_root, &target));
            desired.insert(
                key,
                PlannedFile {
                    mod_id: record.id.clone(),
                    sha256: file.sha256.clone(),
                    size: file.size,
                    source,
                    root: file_root.to_owned(),
                    target,
                },
            );
        }
    }

    let can_overwrite = opts.force && opts.yes;
    let mut conflicts = Vec::new();
    let mut actions: BTreeMap<String, Action> = BTreeMap::new();
    let mut new_backups: BTreeMap<String, String> = BTreeMap::new();
    let desired_total = desired.len();
    for (index, (key, planned)) in desired.iter().enumerate() {
        let target_path = entry_path(&data_dir, &planned.root, &planned.target);
        let old = existing.get(key);
        let meta = std::fs::symlink_metadata(&target_path).ok();
        let action = match meta {
            None => Action::Create,
            Some(m) if m.file_type().is_file() => {
                let current_hash = sha256_file(&target_path)?;
                match old {
                    Some(old_entry) if current_hash == old_entry.sha256 => {
                        if current_hash == planned.sha256 {
                            Action::Unchanged
                        } else {
                            Action::Replace
                        }
                    }
                    // Tracked file changed at runtime (e.g. BetterConsole.mem) while
                    // the mod's own content is unchanged: leave it in place.
                    Some(old_entry) if old_entry.sha256 == planned.sha256 => Action::Unchanged,
                    _ => {
                        if can_overwrite {
                            match old.and_then(|e| e.backup.clone()) {
                                Some(existing_backup)
                                    if store.root().join(&existing_backup).is_file() => {}
                                _ => {
                                    let path = unique_backup_path(store, profile_name, key);
                                    let rel = path
                                        .strip_prefix(store.root())
                                        .map(|p| p.to_string_lossy().into_owned())
                                        .unwrap_or_else(|_| backup_rel_path(profile_name, key));
                                    new_backups.insert(key.clone(), rel);
                                }
                            }
                            Action::ReplaceBackup
                        } else {
                            conflicts.push(key.clone());
                            Action::Create
                        }
                    }
                }
            }
            Some(_) => {
                conflicts.push(key.clone());
                Action::Create
            }
        };
        actions.insert(key.clone(), action);
        report_progress(
            &mut progress,
            "checking existing files",
            index + 1,
            desired_total,
        );
    }
    if !conflicts.is_empty() {
        return Err(Error::Conflict(format!(
            "refusing to overwrite {} file(s) not managed by this deploy (use --force --yes): {}",
            conflicts.len(),
            conflicts.join(", ")
        )));
    }

    // Existing files that are no longer provided by the profile.
    let mut stale_remove = Vec::new();
    let mut stale_keep = Vec::new();
    let mut skipped_modified = Vec::new();
    for entry in existing.values() {
        let key = entry.key();
        if desired.contains_key(&normalize_key(&key)) {
            continue;
        }
        let target_path = entry_path(&data_dir, &entry.root, &entry.target);
        match file_hash_if_regular(&target_path) {
            None => {
                if entry.backup.is_some() {
                    stale_keep.push(entry.clone());
                }
            }
            Some(hash) if hash == entry.sha256 => stale_remove.push(entry.clone()),
            Some(_) => {
                skipped_modified.push(key);
                stale_keep.push(entry.clone());
            }
        }
    }

    let collection_state = collections::load_collection_state(store, profile_name)?;
    let (planned_generated, load_order_warnings) =
        build_cp2077_generated_files(&profile, &desired, collection_state.as_ref());
    let redmod_reorder_reset = if !opts.dry_run && profile.game.eq_ignore_ascii_case("cp2077") {
        planned_generated
            .iter()
            .find(|file| file.target.eq_ignore_ascii_case("V2077/modlist.txt"))
            .is_some_and(|planned| {
                match std::fs::read(data_dir.join("V2077/modlist.txt")) {
                    Ok(previous) => {
                        cp2077_redmod_reorder_requires_reset(&previous, &planned.content)
                    }
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => false,
                    Err(_) => true,
                }
            })
    } else {
        false
    };
    let previous_generated: BTreeMap<String, GeneratedFile> = existing_manifest
        .as_ref()
        .map(|manifest| {
            manifest
                .generated_files
                .iter()
                .map(|file| (normalize_key(&file.target), file.clone()))
                .collect()
        })
        .unwrap_or_default();
    let mut generated_entries: Vec<GeneratedFile> = Vec::new();
    let mut generated_actions: Vec<GeneratedFileAction> = Vec::new();
    let mut generated_writes: Vec<(PathBuf, Vec<u8>)> = Vec::new();
    let mut generated_backups_to_copy: Vec<(PathBuf, PathBuf)> = Vec::new();
    let mut generated_targets: std::collections::HashSet<String> = std::collections::HashSet::new();
    for planned in planned_generated {
        let target_path = entry_path(&data_dir, "data", &planned.target);
        let target_key = normalize_key(&planned.target);
        generated_targets.insert(target_key.clone());
        let old = previous_generated.get(&target_key);
        let mut backup = old.and_then(|entry| entry.backup.clone());
        let action;
        let mut need_write = false;
        match std::fs::symlink_metadata(&target_path) {
            Ok(meta) if meta.file_type().is_file() => {
                let current = sha256_file(&target_path)?;
                if current == planned.sha256 {
                    action = "unchanged";
                } else if old.is_some_and(|entry| entry.sha256 == current) {
                    action = "update";
                    need_write = true;
                } else {
                    let has_backup = backup
                        .as_ref()
                        .is_some_and(|rel| store.root().join(rel).is_file());
                    if !has_backup {
                        let key = format!("generated/{}", normalize_key(&planned.target));
                        let backup_path = unique_backup_path(store, profile_name, &key);
                        let rel = backup_path
                            .strip_prefix(store.root())
                            .map(|path| path.to_string_lossy().into_owned())
                            .unwrap_or_else(|_| backup_rel_path(profile_name, &key));
                        backup = Some(rel);
                        generated_backups_to_copy.push((target_path.clone(), backup_path));
                        action = "write+backup";
                    } else {
                        action = "update";
                    }
                    need_write = true;
                }
            }
            Ok(_) => {
                return Err(Error::Conflict(format!(
                    "cannot write generated file {}: target exists and is not a regular file",
                    target_path.display()
                )));
            }
            Err(_) => {
                action = "create";
                need_write = true;
            }
        }
        if need_write {
            generated_writes.push((target_path, planned.content));
        }
        generated_entries.push(GeneratedFile {
            target: planned.target.clone(),
            sha256: planned.sha256,
            backup: backup.clone(),
        });
        generated_actions.push(GeneratedFileAction {
            target: planned.target,
            action: action.to_owned(),
            backup,
        });
    }
    let mut stale_generated: Vec<(PathBuf, GeneratedFile, String)> = Vec::new();
    for old in previous_generated.values() {
        let key = normalize_key(&old.target);
        if generated_targets.contains(&key) {
            continue;
        }
        let target_path = entry_path(&data_dir, "data", &old.target);
        let backup_path = old.backup.as_ref().map(|rel| store.root().join(rel));
        let current = file_hash_if_regular(&target_path);
        let action = match &current {
            Some(hash) if hash == &old.sha256 => {
                if backup_path.as_ref().is_some_and(|path| path.is_file()) {
                    "restore_backup"
                } else {
                    "remove"
                }
            }
            Some(_) => "skip_modified",
            None => {
                if backup_path.as_ref().is_some_and(|path| path.is_file()) {
                    "restore_backup"
                } else {
                    "none"
                }
            }
        };
        if action == "skip_modified" {
            skipped_modified.push(format!("generated/{}", old.target));
        }
        generated_actions.push(GeneratedFileAction {
            target: old.target.clone(),
            action: action.to_owned(),
            backup: old.backup.clone(),
        });
        stale_generated.push((target_path, old.clone(), action.to_owned()));
    }

    let want_hardlink = |planned: &PlannedFile| {
        planned
            .source
            .parent()
            .map(|p| same_device(p, base_dir(&data_dir, &planned.root)))
            .unwrap_or(false)
    };
    let mut report = OperationReport {
        profile: profile.name.clone(),
        game: profile.game.clone(),
        data_dir: data_dir_str.clone(),
        dry_run: opts.dry_run,
        skipped_modified: skipped_modified.clone(),
        files: desired.len(),
        backed_up: new_backups.len(),
        load_order,
        generated_files: generated_actions.clone(),
        load_order_warnings: load_order_warnings.clone(),
        ..Default::default()
    };

    if opts.dry_run {
        for (key, action) in &actions {
            let planned = &desired[key];
            match action {
                Action::Unchanged => report.unchanged += 1,
                Action::Create | Action::Replace | Action::ReplaceBackup => {
                    if want_hardlink(planned) {
                        report.linked += 1;
                    } else {
                        report.copied += 1;
                    }
                }
            }
        }
        report.removed = stale_remove.len();
        if profile.settings.is_some() {
            report.profile_settings = Some(profile_settings::apply_profile_settings(
                store,
                &profile,
                install_prefix_dir.as_deref().map(Path::new),
                true,
            )?);
        }
        return Ok(report);
    }

    // Execute the preflighted plan.
    let backup_total = new_backups.len();
    for (index, (key, backup_rel)) in new_backups.iter().enumerate() {
        let planned = &desired[key];
        let source_path = entry_path(&data_dir, &planned.root, &planned.target);
        let backup_path = store.root().join(backup_rel);
        if let Some(parent) = backup_path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::copy(source_path, &backup_path)?;
        report_progress(
            &mut progress,
            "backing up replaced files",
            index + 1,
            backup_total,
        );
    }

    let mut new_entries: Vec<DeployEntry> = Vec::new();
    // Preserve the original manifest-path ordering (case-sensitive) so the
    // first-created directory casing remains deterministic on Linux.
    let mut ordered_desired: Vec<(&String, &PlannedFile)> = desired.iter().collect();
    ordered_desired.sort_by_key(|(_, planned)| key_for(&planned.root, &planned.target));
    let apply_total = ordered_desired.len();
    for (index, (key, planned)) in ordered_desired.into_iter().enumerate() {
        let action = actions.get(key).cloned().unwrap_or(Action::Create);
        let target_path = entry_path(&data_dir, &planned.root, &planned.target);
        let old_backup = existing.get(key).and_then(|e| e.backup.clone());
        let backup = new_backups.get(key).cloned().or(old_backup);
        match action {
            Action::Unchanged => {
                report.unchanged += 1;
                let old_method = existing
                    .get(key)
                    .map(|e| e.method.clone())
                    .unwrap_or_else(|| "hardlink".to_owned());
                new_entries.push(DeployEntry {
                    target: planned.target.clone(),
                    root: planned.root.clone(),
                    mod_id: planned.mod_id.clone(),
                    sha256: planned.sha256.clone(),
                    size: planned.size,
                    method: old_method,
                    backup,
                });
            }
            Action::Create | Action::Replace | Action::ReplaceBackup => {
                if target_path.exists() {
                    std::fs::remove_file(&target_path)?;
                }
                let want_link = want_hardlink(planned);
                let method = place_file(&planned.source, &target_path, want_link)?;
                match method {
                    "hardlink" => report.linked += 1,
                    _ => report.copied += 1,
                }
                new_entries.push(DeployEntry {
                    target: planned.target.clone(),
                    root: planned.root.clone(),
                    mod_id: planned.mod_id.clone(),
                    sha256: planned.sha256.clone(),
                    size: planned.size,
                    method: method.to_owned(),
                    backup,
                });
            }
        }
        report_progress(&mut progress, "applying files", index + 1, apply_total);
    }
    let stale_total = stale_remove.len();
    for (index, entry) in stale_remove.iter().enumerate() {
        let key = entry.key();
        let target_path = entry_path(&data_dir, &entry.root, &entry.target);
        if file_hash_if_regular(&target_path).as_deref() == Some(entry.sha256.as_str()) {
            if is_dll_target(&entry.target) {
                if let Some(parked) = park_dll(store, &profile.name, &target_path, &key)? {
                    report.parked_dlls.push(parked);
                }
            } else {
                std::fs::remove_file(&target_path)?;
                report.removed += 1;
            }
        }
        report_progress(&mut progress, "removing stale files", index + 1, stale_total);
    }
    let generated_total =
        generated_backups_to_copy.len() + stale_generated.len() + generated_writes.len();
    let mut generated_done = 0usize;
    for (source_path, backup_path) in &generated_backups_to_copy {
        if let Some(parent) = backup_path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::copy(source_path, backup_path)?;
        generated_done += 1;
        report_progress(
            &mut progress,
            "updating generated files",
            generated_done,
            generated_total,
        );
    }
    for (target_path, old, action) in &stale_generated {
        match action.as_str() {
            "restore_backup" => {
                if let Some(backup_rel) = &old.backup {
                    let backup_path = store.root().join(backup_rel);
                    if backup_path.is_file() {
                        if let Some(parent) = target_path.parent() {
                            std::fs::create_dir_all(parent)?;
                        }
                        if target_path.exists() {
                            std::fs::remove_file(target_path)?;
                        }
                        std::fs::copy(&backup_path, target_path)?;
                        let _ = std::fs::remove_file(&backup_path);
                    }
                }
            }
            "remove" => {
                if let Ok(meta) = std::fs::symlink_metadata(target_path)
                    && meta.file_type().is_file()
                {
                    std::fs::remove_file(target_path)?;
                }
            }
            _ => {}
        }
        generated_done += 1;
        report_progress(
            &mut progress,
            "updating generated files",
            generated_done,
            generated_total,
        );
    }
    for (target_path, content) in &generated_writes {
        if let Some(parent) = target_path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::write(target_path, content)?;
        generated_done += 1;
        report_progress(
            &mut progress,
            "updating generated files",
            generated_done,
            generated_total,
        );
    }
    let mut all_entries = new_entries;
    for kept in stale_keep {
        let key = normalize_key(&kept.key());
        if !all_entries
            .iter()
            .any(|e| normalize_key(&e.key()) == key)
        {
            all_entries.push(kept);
        }
    }
    all_entries.sort_by_key(|entry| normalize_key(&entry.key()));
    let manifest = DeployManifest {
        profile: profile.name.clone(),
        game: profile.game.clone(),
        data_dir: data_dir_str,
        entries: all_entries,
        generated_files: generated_entries,
        updated_at: config::now_unix(),
        profile_fingerprint: Some(profile_fingerprint(store, &profile)?),
    };
    report_progress(&mut progress, "writing deploy manifest", 0, 1);
    write_json_atomic(&manifest_path(store, profile_name), &manifest)?;
    if profile.settings.is_some() {
        report.profile_settings = Some(profile_settings::apply_profile_settings(
            store,
            &profile,
            install_prefix_dir.as_deref().map(Path::new),
            false,
        )?);
    }
    if profile.game.eq_ignore_ascii_case("cp2077")
        && !cp2077_redmod_folders(&desired).is_empty()
    {
        report_progress(&mut progress, "deploying REDmod", 0, 0);
        let mut cache_warning = None;
        if redmod_reorder_reset {
            let cache_dir = data_dir.join("r6/cache/modded");
            if cache_dir.exists() {
                match std::fs::remove_dir_all(&cache_dir) {
                    Ok(()) => report.generated_files.push(GeneratedFileAction {
                        target: "r6/cache/modded".to_owned(),
                        action: "reset".to_owned(),
                        backup: None,
                    }),
                    Err(error) => {
                        cache_warning = Some(format!(
                            "could not clear REDmod cache {} before redeploy: {error}",
                            cache_dir.display()
                        ));
                    }
                }
            }
        }
        let compat_data = install_prefix_dir
            .as_deref()
            .and_then(|prefix| Path::new(prefix).parent().map(Path::to_path_buf));
        let mut redmod_report = run_cp2077_redmod_deploy(
            &data_dir,
            compat_data.as_deref(),
            None,
        );
        if let Some(warning) = cache_warning {
            redmod_report.warnings.insert(0, warning);
        }
        report.redmod_deploy = Some(redmod_report);
    }
    Ok(report)
}

/// Compute a cheap fingerprint of the profile state that determines a deploy:
/// mod order, mod metadata files (mtime + size) and profile-local settings.
pub(crate) fn profile_fingerprint(store: &Store, profile: &crate::store::Profile) -> Result<String> {
    let mut data = String::new();
    data.push_str(&profile.name);
    data.push('\n');
    data.push_str(&profile.game);
    data.push('\n');
    for mod_id in &profile.mods {
        let meta_path = store.mods_dir().join(mod_id).join("meta.json");
        let meta = std::fs::metadata(&meta_path).ok();
        let len = meta.as_ref().map(|m| m.len()).unwrap_or(0);
        let mtime = meta
            .as_ref()
            .and_then(|m| m.modified().ok())
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        data.push_str(mod_id);
        data.push(':');
        data.push_str(&len.to_string());
        data.push(':');
        data.push_str(&mtime.to_string());
        data.push('\n');
    }
    if let Ok(edges) = collections::load_mod_order_edges(store, &profile.name) {
        for (before, after) in edges {
            data.push_str("edge:");
            data.push_str(&before);
            data.push('>');
            data.push_str(&after);
            data.push('\n');
        }
    }
    if let Some(settings) = profile.settings.as_ref() {
        for (name, contents) in &settings.files {
            data.push_str("setting:");
            data.push_str(name);
            data.push(':');
            data.push_str(&contents.len().to_string());
            data.push(':');
            data.push_str(contents);
            data.push('\n');
        }
    }
    Ok(crate::hash::sha256_bytes(data.as_bytes()))
}

/// Check whether the profile's existing deploy manifest matches the current
/// mod set, effective load order, target files and profile-local game settings.
/// Used by Play to skip an expensive full deploy when nothing changed.
pub fn deployment_is_current(
    store: &Store,
    profile_name: &str,
    game_path: Option<&Path>,
) -> Result<bool> {
    let profile = store.load_profile(profile_name)?;
    if !matches!(profile.game.as_str(), "fo4" | "cp2077" | "starfield") {
        return Ok(false);
    }
    if game_path.is_none() && !games::is_managed(&profile.game) {
        return Ok(false);
    }
    let Some(install) = games::detect_game(&profile.game, game_path)? else {
        return Ok(false);
    };
    let Ok(data_dir) = std::fs::canonicalize(&install.data_dir) else {
        return Ok(false);
    };
    if !data_dir.is_dir() {
        return Ok(false);
    }
    let Some(manifest) = load_manifest(store, profile_name)? else {
        return Ok(false);
    };
    if manifest.profile != profile.name || manifest.game != profile.game {
        return Ok(false);
    }
    let Ok(manifest_dir) = std::fs::canonicalize(&manifest.data_dir) else {
        return Ok(false);
    };
    if manifest_dir != data_dir {
        return Ok(false);
    }
    if !manifest.generated_files.is_empty() {
        return Ok(false);
    }
    for other in list_manifests(store)? {
        if other.profile == profile_name
            || (other.entries.is_empty() && other.generated_files.is_empty())
        {
            continue;
        }
        if let Ok(other_dir) = std::fs::canonicalize(&other.data_dir)
            && other_dir == data_dir
        {
            return Ok(false);
        }
    }

    if let Some(stored_fingerprint) = manifest.profile_fingerprint.as_deref() {
        let current = profile_fingerprint(store, &profile)?;
        if stored_fingerprint != current {
            return Ok(false);
        }
        for entry in &manifest.entries {
            let direct = base_dir(&data_dir, &entry.root).join(&entry.target);
            let (path, meta) = match std::fs::symlink_metadata(&direct) {
                Ok(meta) if meta.file_type().is_file() => (direct, meta),
                _ => {
                    let resolved = entry_path(&data_dir, &entry.root, &entry.target);
                    match std::fs::symlink_metadata(&resolved) {
                        Ok(meta) if meta.file_type().is_file() => (resolved, meta),
                        _ => return Ok(false),
                    }
                }
            };
            let _ = path;
            if meta.len() != entry.size {
                return Ok(false);
            }
        }
        if profile.game.eq_ignore_ascii_case("cp2077")
            && let Some(settings) = profile.settings.as_ref()
            && let Some(contents) = settings.files.get("UserSettings.json")
        {
            let Some(prefix) = install.prefix_dir.as_deref().map(Path::new) else {
                return Ok(false);
            };
            let target = games::cp2077_user_settings_path(prefix);
            if std::fs::read(&target).ok().as_deref() != Some(contents.as_bytes()) {
                return Ok(false);
            }
        }
        return Ok(true);
    }

    let mut records: BTreeMap<String, crate::store::ModRecord> = BTreeMap::new();
    for mod_id in &profile.mods {
        let record = store.load_mod(mod_id)?;
        records.insert(mod_id.clone(), record);
    }
    let edges = collections::load_mod_order_edges(store, profile_name)?;
    let cp2077 = profile.game.eq_ignore_ascii_case("cp2077");
    let ordered_ids = loadorder::sort_mod_ids_with_edges(
        &profile.mods,
        |id| {
            if cp2077 {
                None
            } else {
                records.get(id).and_then(|record| record.category.clone())
            }
        },
        &edges,
    );
    let mut desired: BTreeMap<String, (String, String, String, u64, String)> = BTreeMap::new();
    for mod_id in &ordered_ids {
        let record = &records[mod_id];
        let root = root_name(record.deploy_root.as_deref()).to_owned();
        for file in &record.files {
            if safe_target_path(&file.path).is_err() {
                return Ok(false);
            }
            let file_root = file
                .root
                .as_deref()
                .map(|r| root_name(Some(r)))
                .unwrap_or(root.as_str())
                .to_owned();
            let target = if profile.game == "cp2077" && file_root == "data" {
                canonical_cp2077_target(&file.path)
            } else {
                file.path.clone()
            };
            let key = normalize_key(&key_for(&file_root, &target));
            desired.insert(
                key,
                (
                    mod_id.clone(),
                    record.id.clone(),
                    file.sha256.clone(),
                    file.size,
                    format!("{file_root}\0{target}"),
                ),
            );
        }
    }
    if manifest.entries.len() != desired.len() {
        return Ok(false);
    }
    for entry in &manifest.entries {
        let key = normalize_key(&entry.key());
        let Some((planned_mod, record_id, sha, size, root_target)) = desired.get(&key) else {
            return Ok(false);
        };
        if planned_mod != &entry.mod_id
            || record_id != &entry.mod_id
            || sha != &entry.sha256
            || *size != entry.size
            || root_target != &format!("{}\0{}", entry.root, entry.target)
        {
            return Ok(false);
        }
        let direct = base_dir(&data_dir, &entry.root).join(&entry.target);
        let ok = match std::fs::symlink_metadata(&direct) {
            Ok(meta) if meta.file_type().is_file() => meta.len() == entry.size,
            _ => {
                let path = entry_path(&data_dir, &entry.root, &entry.target);
                std::fs::symlink_metadata(&path)
                    .map(|meta| meta.file_type().is_file() && meta.len() == entry.size)
                    .unwrap_or(false)
            }
        };
        if !ok {
            return Ok(false);
        }
    }
    if profile.game.eq_ignore_ascii_case("cp2077")
        && let Some(settings) = profile.settings.as_ref()
        && let Some(contents) = settings.files.get("UserSettings.json")
    {
        let Some(prefix) = install.prefix_dir.as_deref().map(Path::new) else {
            return Ok(false);
        };
        let target = games::cp2077_user_settings_path(prefix);
        if std::fs::read(&target).ok().as_deref() != Some(contents.as_bytes()) {
            return Ok(false);
        }
    }
    Ok(true)
}

/// Lightweight OperationReport for a skipped up-to-date deploy.
pub fn up_to_date_report(
    store: &Store,
    profile: &crate::store::Profile,
    dry_run: bool,
) -> Result<OperationReport> {
    let manifest = load_manifest(store, &profile.name)?
        .ok_or_else(|| Error::NotFound(format!("no deploy manifest for '{}'", profile.name)))?;
    Ok(OperationReport {
        profile: profile.name.clone(),
        game: profile.game.clone(),
        data_dir: manifest.data_dir.clone(),
        dry_run,
        unchanged: manifest.entries.len(),
        files: manifest.entries.len(),
        up_to_date: true,
        ..Default::default()
    })
}

pub fn purge(store: &Store, profile_name: &str, dry_run: bool, yes: bool) -> Result<OperationReport> {
    purge_impl(store, profile_name, dry_run, yes, None)
}

pub fn purge_with_progress(
    store: &Store,
    profile_name: &str,
    dry_run: bool,
    yes: bool,
    progress: &mut dyn FnMut(OperationProgress),
) -> Result<OperationReport> {
    purge_impl(store, profile_name, dry_run, yes, Some(progress))
}

fn purge_impl(
    store: &Store,
    profile_name: &str,
    dry_run: bool,
    yes: bool,
    mut progress: Option<&mut dyn FnMut(OperationProgress)>,
) -> Result<OperationReport> {
    let report_progress = |progress: &mut Option<&mut dyn FnMut(OperationProgress)>,
                           phase: &'static str,
                           done: usize,
                           total: usize| {
        if let Some(callback) = progress.as_mut() {
            callback(OperationProgress { phase, done, total });
        }
    };
    report_progress(&mut progress, "preparing purge", 0, 0);
    let profile = store.load_profile(profile_name)?;
    if !yes && !dry_run {
        return Err(Error::Invalid(
            "purge removes deployed files; pass --yes (or --dry-run)".to_owned(),
        ));
    }
    let Some(manifest) = load_manifest(store, profile_name)? else {
        return Ok(OperationReport {
            profile: profile.name,
            game: profile.game,
            ..Default::default()
        });
    };
    let data_dir = PathBuf::from(&manifest.data_dir);
    if !data_dir.is_dir() {
        return Err(Error::NotFound(format!(
            "game data directory not found: {}",
            data_dir.display()
        )));
    }
    let mut report = OperationReport {
        profile: profile.name.clone(),
        game: profile.game.clone(),
        data_dir: manifest.data_dir.clone(),
        dry_run,
        ..Default::default()
    };
    let mut remaining: Vec<DeployEntry> = Vec::new();
    let entry_total = manifest.entries.len();
    for (index, entry) in manifest.entries.iter().enumerate() {
        let key = entry.key();
        let target_path = entry_path(&data_dir, &entry.root, &entry.target);
        let mut still_exists = false;
        match file_hash_if_regular(&target_path) {
            None => {}
            Some(hash) if hash == entry.sha256 => {
                if is_dll_target(&entry.target) {
                    if dry_run {
                        let parked = store.root().join(parked_rel_path(&profile.name, &key));
                        report.parked_dlls.push(ParkedDll {
                            target: key,
                            parked_path: parked.display().to_string(),
                        });
                    } else if let Some(parked) = park_dll(store, &profile.name, &target_path, &key)?
                    {
                        report.parked_dlls.push(parked);
                    }
                } else {
                    if !dry_run {
                        std::fs::remove_file(&target_path)?;
                    }
                    report.removed += 1;
                }
            }
            Some(_) => {
                report.skipped_modified.push(key);
                still_exists = true;
            }
        }
        let mut restored_backup = false;
        if let Some(backup_rel) = &entry.backup {
            let backup_path = store.root().join(backup_rel);
            if backup_path.is_file() && !still_exists {
                if !dry_run {
                    if let Some(parent) = target_path.parent() {
                        std::fs::create_dir_all(parent)?;
                    }
                    std::fs::copy(&backup_path, &target_path)?;
                    std::fs::remove_file(&backup_path)?;
                }
                report.restored += 1;
                restored_backup = true;
            }
        }
        let keep = still_exists || (entry.backup.is_some() && !restored_backup);
        if keep {
            remaining.push(entry.clone());
        }
        report_progress(
            &mut progress,
            "purging deployed files",
            index + 1,
            entry_total,
        );
    }
    let generated_total = manifest.generated_files.len();
    for (index, generated) in manifest.generated_files.iter().enumerate() {
        let target_path = entry_path(&data_dir, "data", &generated.target);
        let current = file_hash_if_regular(&target_path);
        let backup_path = generated.backup.as_ref().map(|rel| store.root().join(rel));
        let action = match &current {
            Some(hash) if hash == &generated.sha256 => {
                if backup_path.as_ref().is_some_and(|path| path.is_file()) {
                    "restore_backup"
                } else {
                    "remove"
                }
            }
            Some(_) => "skip_modified",
            None => {
                if backup_path.as_ref().is_some_and(|path| path.is_file()) {
                    "restore_backup"
                } else {
                    "none"
                }
            }
        };
        match action {
            "restore_backup" => {
                if !dry_run
                    && let Some(backup_path) = &backup_path
                {
                    if let Some(parent) = target_path.parent() {
                        std::fs::create_dir_all(parent)?;
                    }
                    if target_path.exists() {
                        std::fs::remove_file(&target_path)?;
                    }
                    std::fs::copy(backup_path, &target_path)?;
                    let _ = std::fs::remove_file(backup_path);
                }
                report.restored += 1;
            }
            "remove" => {
                if !dry_run && target_path.exists() {
                    std::fs::remove_file(&target_path)?;
                }
                report.removed += 1;
            }
            "skip_modified" => {
                report
                    .skipped_modified
                    .push(format!("generated/{}", generated.target));
            }
            _ => {}
        }
        report.generated_files.push(GeneratedFileAction {
            target: generated.target.clone(),
            action: action.to_owned(),
            backup: generated.backup.clone(),
        });
        report_progress(
            &mut progress,
            "cleaning generated files",
            index + 1,
            generated_total,
        );
    }
    if profile.game.eq_ignore_ascii_case("cp2077")
        && manifest
            .generated_files
            .iter()
            .any(|file| file.target.eq_ignore_ascii_case("V2077/modlist.txt"))
    {
        let cache_dir = data_dir.join("r6/cache/modded");
        if cache_dir.exists() {
            if !dry_run {
                std::fs::remove_dir_all(&cache_dir)?;
            }
            report.generated_files.push(GeneratedFileAction {
                target: "r6/cache/modded".to_owned(),
                action: if dry_run { "would_remove" } else { "remove" }.to_owned(),
                backup: None,
            });
        }
    }
    if !dry_run {
        let path = manifest_path(store, profile_name);
        if remaining.is_empty() {
            if path.exists() {
                std::fs::remove_file(&path)?;
            }
        } else {
            let updated = DeployManifest {
                entries: remaining,
                generated_files: Vec::new(),
                updated_at: config::now_unix(),
                ..manifest
            };
            write_json_atomic(&path, &updated)?;
        }
    }
    if profile.settings.is_some() && profile.game.eq_ignore_ascii_case("cp2077") {
        let prefix_dir = games::detect_game(&profile.game, Some(&data_dir))
            .ok()
            .flatten()
            .and_then(|install| install.prefix_dir);
        report.profile_settings = Some(profile_settings::restore_profile_settings(
            &profile,
            prefix_dir.as_deref().map(Path::new),
            dry_run,
        )?);
    }
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn redmod_reorder_reset_only_for_reordered_same_mods() {
        assert!(cp2077_redmod_reorder_requires_reset(
            b"ModA\r\nModB",
            b"ModB\r\nModA"
        ));
        assert!(!cp2077_redmod_reorder_requires_reset(
            b"ModA\r\nModB",
            b"ModA\r\nModB"
        ));
        assert!(!cp2077_redmod_reorder_requires_reset(
            b"ModA\r\nModB",
            b"ModA\r\nModB\r\nModC"
        ));
        assert!(cp2077_redmod_reorder_requires_reset(
            b"\xff\xfe",
            b"ModA"
        ));
    }

    #[test]
    fn deploy_keys_are_case_insensitive() {
        assert_eq!(
            normalize_key(&key_for("data", "Textures/Actors/Character/FemaleBody_d.dds")),
            normalize_key(&key_for("data", "textures/actors/character/femalebody_d.dds"))
        );
        assert_eq!(
            normalize_key(&key_for("game", "F4SE/Plugins/Foo.dll")),
            normalize_key(&key_for("game", "f4se/plugins/foo.dll"))
        );
    }
}
