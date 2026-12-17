use std::collections::BTreeMap;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::collections;
use crate::config;
use crate::error::{Error, Result};
use crate::games;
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
    pub updated_at: u64,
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
}

#[derive(Debug, Clone, Copy, Default)]
pub struct DeployOptions<'a> {
    pub game_path: Option<&'a Path>,
    pub dry_run: bool,
    pub force: bool,
    pub yes: bool,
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

pub fn deploy(store: &Store, profile_name: &str, opts: DeployOptions<'_>) -> Result<OperationReport> {
    let profile = store.load_profile(profile_name)?;
    if !matches!(profile.game.as_str(), "fo4" | "cp2077") {
        return Err(Error::Invalid(format!(
            "game '{}' is not deployable yet (supported: fo4, cp2077)",
            profile.game
        )));
    }
    let install = games::detect_game(&profile.game, opts.game_path)?
        .ok_or_else(|| Error::NotFound(format!("game install not found for '{}'", profile.game)))?;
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
        if other.profile == profile_name || other.entries.is_empty() {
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
        && !manifest.entries.is_empty()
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
    let ordered_ids = loadorder::sort_mod_ids_with_edges(
        &profile.mods,
        |id| records.get(id).and_then(|record| record.category.clone()),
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
                category: loadorder::category_label(record.category.as_deref()).to_owned(),
                rank: loadorder::category_rank(record.category.as_deref()),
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
    for (key, planned) in &desired {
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
        return Ok(report);
    }

    // Execute the preflighted plan.
    for (key, backup_rel) in &new_backups {
        let planned = &desired[key];
        let source_path = entry_path(&data_dir, &planned.root, &planned.target);
        let backup_path = store.root().join(backup_rel);
        if let Some(parent) = backup_path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::copy(source_path, &backup_path)?;
    }

    let mut new_entries: Vec<DeployEntry> = Vec::new();
    // Preserve the original manifest-path ordering (case-sensitive) so the
    // first-created directory casing remains deterministic on Linux.
    let mut ordered_desired: Vec<(&String, &PlannedFile)> = desired.iter().collect();
    ordered_desired.sort_by_key(|(_, planned)| key_for(&planned.root, &planned.target));
    for (key, planned) in ordered_desired {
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
    }
    for entry in &stale_remove {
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
        updated_at: config::now_unix(),
    };
    write_json_atomic(&manifest_path(store, profile_name), &manifest)?;
    Ok(report)
}

pub fn purge(store: &Store, profile_name: &str, dry_run: bool, yes: bool) -> Result<OperationReport> {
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
    for entry in &manifest.entries {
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
                updated_at: config::now_unix(),
                ..manifest
            };
            write_json_atomic(&path, &updated)?;
        }
    }
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;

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
