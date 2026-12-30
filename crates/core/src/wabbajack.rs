use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fs::File;
use std::io::{BufReader, Read};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::archive;
use crate::download::{map_nexus_error, sanitize_filename};
use crate::error::{Error, Result};
use crate::games;
use crate::hash::sha256_bytes;
use crate::nexus::NexusClient;
use crate::store::{NexusRef, ProfileSettings, Store, validate_profile_name, validate_mod_id};

#[derive(Clone, Default)]
pub struct WabbajackImportOptions<'a> {
    /// Target ModSmith profile name (default: sanitized Wabbajack list name).
    pub name: Option<&'a str>,
    /// Wabbajack (MO2) profile folder to import (default: selected in ModOrganizer.ini).
    pub source_profile: Option<&'a str>,
    /// Game override (only used to validate; the list's GameType wins).
    pub game: Option<&'a str>,
    /// Import disabled mods into the store too (default true).
    pub include_disabled: bool,
    pub dry_run: bool,
    pub overwrite: bool,
    /// Only update the existing target profile's stored settings/mod order;
    /// do not download or extract mods.
    pub settings_only: bool,
    /// Optional progress callback: phase label, completed steps and total steps.
    pub progress: Option<&'a dyn Fn(&'static str, usize, usize)>,
}

impl std::fmt::Debug for WabbajackImportOptions<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WabbajackImportOptions")
            .field("name", &self.name)
            .field("source_profile", &self.source_profile)
            .field("game", &self.game)
            .field("include_disabled", &self.include_disabled)
            .field("dry_run", &self.dry_run)
            .field("overwrite", &self.overwrite)
            .field("settings_only", &self.settings_only)
            .field("progress", &self.progress.is_some())
            .finish()
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct WabbajackProfileSummary {
    pub name: String,
    pub enabled_mods: usize,
    pub disabled_mods: usize,
}

#[derive(Debug, Clone, Serialize, Default)]
pub struct WabbajackImportReport {
    pub dry_run: bool,
    pub wabbajack: String,
    pub name: String,
    pub author: String,
    pub version: String,
    pub wabbajack_version: String,
    pub game_type: String,
    pub game: String,
    pub target_profile: String,
    pub selected_profile: Option<String>,
    pub source_profile: Option<String>,
    pub profiles: Vec<WabbajackProfileSummary>,
    pub profile_files: Vec<String>,
    pub mod_folders: usize,
    pub importable_mods: usize,
    pub skipped_empty_mods: usize,
    pub enabled_mods: usize,
    pub enabled_empty_mods: usize,
    pub imported_mods: usize,
    pub created_mods: usize,
    pub reused_mods: usize,
    pub directives_in_mods: usize,
    pub deploy_files: usize,
    pub inline_files: usize,
    pub patched_files: usize,
    pub ignored_non_mod_directives: usize,
    pub archives_total: usize,
    pub archives_required: usize,
    pub archives_nexus: usize,
    pub archives_unsupported: Vec<String>,
    pub archive_bytes: u64,
    pub cached_archives: usize,
    pub downloaded_archives: usize,
    pub downloaded_bytes: u64,
    pub warnings: Vec<String>,
}

#[derive(Debug, Deserialize)]
struct RawModlist {
    #[serde(rename = "Archives", default)]
    archives: Vec<RawArchive>,
    #[serde(rename = "Directives", default)]
    directives: Vec<RawDirective>,
    #[serde(rename = "GameType", default)]
    game_type: String,
    #[serde(rename = "Name", default)]
    name: String,
    #[serde(rename = "Author", default)]
    author: String,
    #[serde(rename = "Version", default)]
    version: String,
    #[serde(rename = "WabbajackVersion", default)]
    wabbajack_version: String,
}

#[derive(Debug, Deserialize)]
struct RawArchive {
    #[serde(rename = "Hash")]
    hash: String,
    #[serde(rename = "Name", default)]
    name: String,
    #[serde(rename = "Size", default)]
    size: u64,
    #[serde(rename = "Meta", default)]
    meta: String,
    #[serde(rename = "State", default)]
    state: serde_json::Value,
}

#[derive(Debug, Deserialize)]
struct RawDirective {
    #[serde(rename = "$type")]
    kind: String,
    #[serde(rename = "ArchiveHashPath", default)]
    archive_hash_path: Vec<String>,
    #[serde(rename = "To", default)]
    to: String,
    #[serde(rename = "SourceDataID", default)]
    source_data_id: Option<String>,
    #[serde(rename = "PatchID", default)]
    patch_id: Option<String>,
}

#[derive(Debug, Clone)]
struct ArchivePlan {
    name: String,
    size: u64,
    nexus: Option<(u64, u64)>,
}

#[derive(Debug, Clone)]
enum FileSource {
    Archive {
        archive_hash: String,
        inner: String,
    },
    Patched {
        archive_hash: String,
        inner: String,
        patch_id: String,
    },
    Inline {
        source_id: String,
    },
}

#[derive(Debug, Clone)]
struct PlannedFile {
    rel: String,
    source: FileSource,
}

#[derive(Debug, Clone)]
struct PlannedMod {
    name: String,
    files: Vec<PlannedFile>,
    archive_hashes: BTreeSet<String>,
    nexus: Option<NexusRef>,
}

struct ParsedProfile {
    enabled: Vec<String>,
    disabled: Vec<String>,
    files: BTreeMap<String, String>,
}

struct ParsedWabbajack {
    name: String,
    author: String,
    version: String,
    wabbajack_version: String,
    game_type: String,
    game: String,
    selected_profile: Option<String>,
    profiles: BTreeMap<String, ParsedProfile>,
    mods: BTreeMap<String, PlannedMod>,
    archives: HashMap<String, ArchivePlan>,
    archive_order: Vec<String>,
    mod_folders: usize,
    skipped_empty_mods: usize,
    directives_in_mods: usize,
    ignored_non_mod_directives: usize,
    warnings: Vec<String>,
    remapped_inline_non_meta: Vec<String>,
}

fn normalize_to(raw: &str) -> String {
    raw.replace('\\', "/").trim_start_matches('/').to_owned()
}

fn mod_folder_from_to(normalized: &str) -> Option<(String, String)> {
    let mut parts = normalized.split('/');
    let first = parts.next()?;
    if !first.eq_ignore_ascii_case("mods") {
        return None;
    }
    let name = parts.next()?.to_owned();
    if name.is_empty() {
        return None;
    }
    let rest: Vec<&str> = parts.collect();
    if rest.is_empty() {
        return None;
    }
    Some((name, rest.join("/")))
}

fn safe_rel(raw: &str) -> Option<String> {
    let path = archive::safe_relative_path(raw)?;
    let normalized = path
        .components()
        .map(|component| component.as_os_str().to_string_lossy().into_owned())
        .collect::<Vec<_>>()
        .join("/");
    (!normalized.is_empty()).then_some(normalized)
}

fn meta_field(meta: &str, key: &str) -> Option<u64> {
    for line in meta.lines() {
        let Some((name, value)) = line.split_once('=') else {
            continue;
        };
        if name.trim().eq_ignore_ascii_case(key)
            && let Ok(number) = value.trim().parse::<u64>()
        {
            return Some(number);
        }
    }
    None
}

fn archive_nexus_ids(archive: &RawArchive) -> Option<(u64, u64)> {
    if let Some(state) = archive.state.as_object() {
        let kind = state
            .get("$type")
            .and_then(|value| value.as_str())
            .unwrap_or("");
        if kind.contains("NexusDownloader")
            && let (Some(mod_id), Some(file_id)) = (
                state
                    .get("ModID")
                    .and_then(|value| value.as_u64())
                    .or_else(|| meta_field(&archive.meta, "modID")),
                state
                    .get("FileID")
                    .and_then(|value| value.as_u64())
                    .or_else(|| meta_field(&archive.meta, "fileID")),
            )
        {
            return Some((mod_id, file_id));
        }
    }
    let mod_id = meta_field(&archive.meta, "modID")?;
    let file_id = meta_field(&archive.meta, "fileID")?;
    Some((mod_id, file_id))
}

fn read_zip_entry(zip: &mut zip::ZipArchive<BufReader<File>>, name: &str) -> Result<Vec<u8>> {
    let mut entry = zip
        .by_name(name)
        .map_err(|error| Error::Other(format!("wabbajack entry '{name}' is missing: {error}")))?;
    let mut data = Vec::with_capacity(entry.size() as usize);
    entry.read_to_end(&mut data)?;
    Ok(data)
}

fn parse_modlist_text(text: &str) -> ParsedProfile {
    let mut enabled = Vec::new();
    let mut disabled = Vec::new();
    for line in text.lines() {
        let line = line.trim_end_matches('\r');
        if let Some(name) = line.strip_prefix('+')
            && !name.is_empty()
        {
            enabled.push(name.to_owned());
        } else if let Some(name) = line.strip_prefix('-')
            && !name.is_empty()
        {
            disabled.push(name.to_owned());
        }
    }
    ParsedProfile {
        enabled,
        disabled,
        files: BTreeMap::new(),
    }
}

fn parse_selected_profile(ini: &str) -> Option<String> {
    for line in ini.lines() {
        let line = line.trim_end_matches('\r');
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        if key.trim().eq_ignore_ascii_case("selected_profile") {
            let value = value.trim();
            let value = value
                .strip_prefix("@ByteArray(")
                .and_then(|inner| inner.strip_suffix(')'))
                .unwrap_or(value);
            if !value.is_empty() {
                return Some(value.to_owned());
            }
        }
    }
    None
}

fn parse_wabbajack(path: &Path) -> Result<ParsedWabbajack> {
    let file = File::open(path).map_err(|_| Error::NotFound(path.display().to_string()))?;
    let mut zip = zip::ZipArchive::new(BufReader::new(file))
        .map_err(|error| Error::Other(format!("not a Wabbajack archive {}: {error}", path.display())))?;
    let raw: RawModlist = serde_json::from_slice(&read_zip_entry(&mut zip, "modlist")?)
        .map_err(|error| Error::Other(format!("cannot parse wabbajack modlist JSON: {error}")))?;
    let game = match raw.game_type.trim().to_ascii_lowercase().as_str() {
        "cyberpunk2077" | "cyberpunk 2077" => "cp2077",
        "fallout4" => "fo4",
        "starfield" => "starfield",
        other => {
            return Err(Error::Invalid(format!(
                "Wabbajack game '{other}' is not supported by ModSmith"
            )));
        }
    };
    let domain = games::nexus_domain(game).unwrap_or("cyberpunk2077");

    let mut archives = HashMap::new();
    let mut archive_order = Vec::new();
    for archive in &raw.archives {
        let nexus = archive_nexus_ids(archive);
        archives.insert(
            archive.hash.clone(),
            ArchivePlan {
                name: archive.name.clone(),
                size: archive.size,
                nexus,
            },
        );
        archive_order.push(archive.hash.clone());
    }

    let mut selected_profile = None;
    let mut profiles: BTreeMap<String, ParsedProfile> = BTreeMap::new();
    let mut profile_local_files: BTreeMap<String, BTreeMap<String, String>> = BTreeMap::new();
    let mut profile_warnings: Vec<String> = Vec::new();
    for directive in &raw.directives {
        let to = normalize_to(&directive.to);
        if to.eq_ignore_ascii_case("ModOrganizer.ini")
            && matches!(directive.kind.as_str(), "InlineFile" | "RemappedInlineFile")
            && let Some(source_id) = directive.source_data_id.as_deref()
            && let Ok(bytes) = read_zip_entry(&mut zip, source_id)
        {
            selected_profile = parse_selected_profile(&String::from_utf8_lossy(&bytes));
            continue;
        }
        let lower = to.to_ascii_lowercase();
        if lower.starts_with("profiles/") {
            let parts: Vec<&str> = to.split('/').collect();
            if parts.len() != 3 {
                continue;
            }
            let profile_name = parts[1];
            let file_name = parts[2];
            if file_name.eq_ignore_ascii_case("modlist.txt") {
                let Some(source_id) = directive.source_data_id.as_deref() else {
                    continue;
                };
                let bytes = read_zip_entry(&mut zip, source_id)?;
                profiles.insert(
                    profile_name.to_owned(),
                    parse_modlist_text(&String::from_utf8_lossy(&bytes)),
                );
            } else if !file_name.to_ascii_lowercase().starts_with("modlist.txt.") {
                let Some(source_id) = directive.source_data_id.as_deref() else {
                    continue;
                };
                match directive.kind.as_str() {
                    "InlineFile" | "RemappedInlineFile" => {
                        let bytes = read_zip_entry(&mut zip, source_id)?;
                        match String::from_utf8(bytes) {
                            Ok(text) => {
                                profile_local_files
                                    .entry(profile_name.to_owned())
                                    .or_default()
                                    .insert(file_name.to_owned(), text);
                            }
                            Err(error) => profile_warnings.push(format!(
                                "profile file '{to}' is not UTF-8 text and was skipped: {error}"
                            )),
                        }
                    }
                    other => profile_warnings.push(format!(
                        "profile file '{to}' uses unsupported directive '{other}' and was skipped"
                    )),
                }
            }
        }
    }
    for (profile_name, files) in profile_local_files {
        if let Some(profile) = profiles.get_mut(&profile_name) {
            profile.files = files;
        }
    }

    let mut mods: BTreeMap<String, PlannedMod> = BTreeMap::new();
    let mut mod_folders: BTreeSet<String> = BTreeSet::new();
    let mut skipped_empty_mods = 0usize;
    let mut directives_in_mods = 0usize;
    let mut ignored_non_mod_directives = 0usize;
    let mut warnings = profile_warnings;
    let mut remapped_inline_non_meta = Vec::new();
    let mut meta_only_mods: BTreeSet<String> = BTreeSet::new();

    for directive in &raw.directives {
        let to = normalize_to(&directive.to);
        let Some((mod_name, rel_raw)) = mod_folder_from_to(&to) else {
            ignored_non_mod_directives += 1;
            continue;
        };
        mod_folders.insert(mod_name.clone());
        directives_in_mods += 1;
        let Some(rel) = safe_rel(&rel_raw) else {
            warnings.push(format!("skipped unsafe Wabbajack path: {}", directive.to));
            continue;
        };
        if rel.eq_ignore_ascii_case("meta.ini") {
            meta_only_mods.insert(mod_name);
            continue;
        }
        let source = match directive.kind.as_str() {
            "FromArchive" if directive.archive_hash_path.len() >= 2 => {
                FileSource::Archive {
                    archive_hash: directive.archive_hash_path[0].clone(),
                    inner: directive.archive_hash_path[1].clone(),
                }
            }
            "PatchedFromArchive" if directive.archive_hash_path.len() >= 2 => {
                let Some(patch_id) = directive.patch_id.clone() else {
                    warnings.push(format!("patched directive without PatchID skipped: {}", directive.to));
                    continue;
                };
                FileSource::Patched {
                    archive_hash: directive.archive_hash_path[0].clone(),
                    inner: directive.archive_hash_path[1].clone(),
                    patch_id,
                }
            }
            "InlineFile" | "RemappedInlineFile" => {
                let Some(source_id) = directive.source_data_id.clone() else {
                    warnings.push(format!("inline directive without SourceDataID skipped: {}", directive.to));
                    continue;
                };
                if directive.kind == "RemappedInlineFile" {
                    remapped_inline_non_meta.push(to.clone());
                    warnings.push(format!("remapped inline file skipped (unsupported): {}", directive.to));
                    continue;
                }
                FileSource::Inline { source_id }
            }
            other => {
                warnings.push(format!("unsupported directive type '{other}' skipped: {}", directive.to));
                continue;
            }
        };
        let entry = mods.entry(mod_name.clone()).or_insert_with(|| PlannedMod {
            name: mod_name.clone(),
            files: Vec::new(),
            archive_hashes: BTreeSet::new(),
            nexus: None,
        });
        match &source {
            FileSource::Archive { archive_hash, .. }
            | FileSource::Patched { archive_hash, .. } => {
                entry.archive_hashes.insert(archive_hash.clone());
            }
            FileSource::Inline { .. } => {}
        }
        entry.files.push(PlannedFile { rel, source });
    }

    let mod_folder_count = mod_folders.len();
    for name in mod_folders {
        let has_files = mods.get(&name).is_some_and(|plan| !plan.files.is_empty());
        if !has_files {
            mods.remove(&name);
            skipped_empty_mods += 1;
        }
    }

    for mod_plan in mods.values_mut() {
        let nexus_hashes: Vec<_> = mod_plan
            .archive_hashes
            .iter()
            .filter_map(|hash| archives.get(hash).and_then(|archive| archive.nexus))
            .collect();
        if nexus_hashes.len() == 1 {
            let (mod_id, file_id) = nexus_hashes[0];
            let archive_name = mod_plan
                .archive_hashes
                .iter()
                .find_map(|hash| archives.get(hash).map(|archive| archive.name.clone()));
            mod_plan.nexus = Some(NexusRef {
                game: game.to_owned(),
                mod_id,
                file_id,
                file_name: archive_name,
                collection: Some(format!("wabbajack:{}", raw.name)),
            });
        }
    }

    if let Some(selected) = &selected_profile
        && !profiles.keys().any(|name| name.eq_ignore_ascii_case(selected))
    {
        warnings.push(format!(
            "selected MO2 profile '{selected}' is not present in the Wabbajack archive"
        ));
    }
    let _ = domain;

    Ok(ParsedWabbajack {
        name: raw.name,
        author: raw.author,
        version: raw.version,
        wabbajack_version: raw.wabbajack_version,
        game_type: raw.game_type,
        game: game.to_owned(),
        selected_profile,
        profiles,
        mods,
        archives,
        archive_order,
        mod_folders: mod_folder_count,
        skipped_empty_mods,
        directives_in_mods,
        ignored_non_mod_directives,
        warnings,
        remapped_inline_non_meta,
    })
}

fn select_source_profile<'a>(
    parsed: &'a ParsedWabbajack,
    requested: Option<&str>,
) -> Result<(&'a str, &'a ParsedProfile)> {
    let wanted = if let Some(requested) = requested {
        Some(requested.to_owned())
    } else {
        parsed.selected_profile.clone()
    };
    if let Some(wanted) = wanted {
        if let Some((name, profile)) = parsed
            .profiles
            .iter()
            .find(|(name, _)| name.eq_ignore_ascii_case(&wanted))
        {
            return Ok((name.as_str(), profile));
        }
        if requested.is_some() {
            let available: Vec<_> = parsed.profiles.keys().cloned().collect();
            return Err(Error::NotFound(format!(
                "Wabbajack profile '{wanted}' not found (available: {})",
                available.join(", ")
            )));
        }
    }
    if parsed.profiles.len() == 1 {
        let (name, profile) = parsed.profiles.iter().next().unwrap();
        return Ok((name.as_str(), profile));
    }
    let available: Vec<_> = parsed.profiles.keys().cloned().collect();
    Err(Error::Invalid(format!(
        "multiple Wabbajack profiles found; choose one with --source-profile ({})",
        available.join(", ")
    )))
}

fn profile_target_name(parsed: &ParsedWabbajack, requested: Option<&str>) -> Result<String> {
    let raw = requested
        .map(str::to_owned)
        .unwrap_or_else(|| parsed.name.clone());
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(Error::Invalid("profile name is empty".to_owned()));
    }
    if validate_profile_name(trimmed).is_ok() {
        return Ok(trimmed.to_owned());
    }
    let sanitized: String = trimmed
        .chars()
        .map(|ch| if ch.is_ascii_alphanumeric() || matches!(ch, '-' | '_' | '.') { ch } else { '_' })
        .collect();
    let sanitized = sanitized.trim_matches('.').trim_matches('_').to_owned();
    if sanitized.is_empty() {
        return Err(Error::Invalid(format!("invalid profile name '{trimmed}'")));
    }
    validate_profile_name(&sanitized)?;
    Ok(sanitized)
}

fn mod_id_for(list_name: &str, mod_name: &str) -> String {
    let seed = format!("wabbajack:{list_name}:{mod_name}");
    sha256_bytes(seed.as_bytes()).chars().take(16).collect()
}

/// Some 7z archives store Unix modes as 000; make extracted files/dirs
/// readable for the current user before copying them into the store.
fn make_extracted_tree_readable(root: &Path) -> Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        for entry in walkdir::WalkDir::new(root) {
            let entry = entry.map_err(|error| Error::Other(error.to_string()))?;
            let path = entry.path();
            let meta = std::fs::symlink_metadata(path)?;
            if meta.file_type().is_symlink() {
                continue;
            }
            let mode = meta.permissions().mode();
            let wanted = if meta.is_dir() {
                if mode & 0o700 != 0o700 { mode | 0o700 } else { mode }
            } else if mode & 0o400 == 0 {
                mode | 0o600
            } else {
                mode
            };
            if wanted != mode {
                let mut permissions = meta.permissions();
                permissions.set_mode(wanted);
                std::fs::set_permissions(path, permissions)?;
            }
        }
    }
    #[cfg(not(unix))]
    let _ = root;
    Ok(())
}

fn write_file_creating_parents(path: &Path, bytes: &[u8]) -> Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let mut file = File::create(path)?;
    std::io::Write::write_all(&mut file, bytes)?;
    Ok(())
}

fn resolve_existing_case_insensitive(root: &Path, relative: &str) -> Option<PathBuf> {
    let normalized = relative.replace('\\', "/");
    let direct = root.join(&normalized);
    if direct.is_file() {
        return Some(direct);
    }
    let mut current = root.to_path_buf();
    for part in normalized.split('/').filter(|part| !part.is_empty()) {
        let candidate = current.join(part);
        if candidate.exists() {
            current = candidate;
            continue;
        }
        let lower = part.to_ascii_lowercase();
        let entries = std::fs::read_dir(&current).ok()?;
        let found = entries
            .flatten()
            .find(|entry| entry.file_name().to_string_lossy().to_ascii_lowercase() == lower)?;
        current = found.path();
    }
    current.is_file().then_some(current)
}

/// A minimal Octodiff delta applier (format version 1, SHA1 expected hash).
pub(crate) fn apply_octodiff(basis: &[u8], patch: &[u8]) -> Result<Vec<u8>> {
    const HEADER: &[u8] = b"OCTODELTA";
    if !patch.starts_with(HEADER) {
        return Err(Error::Invalid("not an Octodiff delta".to_owned()));
    }
    let mut pos = HEADER.len();
    if patch.get(pos).copied() != Some(1) {
        return Err(Error::Invalid("unsupported Octodiff delta version".to_owned()));
    }
    pos += 1;
    // .NET BinaryReader.ReadString: 7-bit encoded byte length + UTF-8 bytes.
    let mut length = 0usize;
    let mut shift = 0u32;
    loop {
        let byte = *patch
            .get(pos)
            .ok_or_else(|| Error::Invalid("truncated Octodiff algorithm name".to_owned()))?;
        pos += 1;
        length |= ((byte & 0x7F) as usize) << shift;
        if byte & 0x80 == 0 {
            break;
        }
        shift += 7;
        if shift > 28 {
            return Err(Error::Invalid("invalid Octodiff algorithm name length".to_owned()));
        }
    }
    let algorithm = patch
        .get(pos..pos + length)
        .ok_or_else(|| Error::Invalid("truncated Octodiff algorithm name".to_owned()))?;
    pos += length;
    if algorithm != b"SHA1" {
        return Err(Error::Invalid(format!(
            "unsupported Octodiff hash algorithm '{}'",
            String::from_utf8_lossy(algorithm)
        )));
    }
    let hash_len = read_i32_le(patch, &mut pos)? as usize;
    let expected_hash = patch
        .get(pos..pos + hash_len)
        .ok_or_else(|| Error::Invalid("truncated Octodiff expected hash".to_owned()))?
        .to_vec();
    pos += hash_len;
    if patch.get(pos..pos + 3) != Some(b">>>") {
        return Err(Error::Invalid("invalid Octodiff metadata terminator".to_owned()));
    }
    pos += 3;
    let mut output = Vec::new();
    while pos < patch.len() {
        let command = patch[pos];
        pos += 1;
        match command {
            0x60 => {
                let start = read_i64_le(patch, &mut pos)?;
                let length = read_i64_le(patch, &mut pos)?;
                if start < 0 || length < 0 {
                    return Err(Error::Invalid("negative Octodiff copy range".to_owned()));
                }
                let start = start as usize;
                let length = length as usize;
                let slice = basis
                    .get(start..start + length)
                    .ok_or_else(|| Error::Invalid("Octodiff copy range exceeds basis file".to_owned()))?;
                output.extend_from_slice(slice);
            }
            0x80 => {
                let length = read_i64_le(patch, &mut pos)?;
                if length < 0 {
                    return Err(Error::Invalid("negative Octodiff data length".to_owned()));
                }
                let length = length as usize;
                let data = patch
                    .get(pos..pos + length)
                    .ok_or_else(|| Error::Invalid("truncated Octodiff data command".to_owned()))?;
                pos += length;
                output.extend_from_slice(data);
            }
            other => {
                return Err(Error::Invalid(format!(
                    "unknown Octodiff command 0x{other:02x}"
                )));
            }
        }
    }
    if hash_len == 20 && sha1_bytes(&output) != expected_hash {
        return Err(Error::Invalid(
            "Octodiff patched file hash does not match expected SHA1".to_owned(),
        ));
    }
    Ok(output)
}

fn read_i32_le(patch: &[u8], pos: &mut usize) -> Result<i32> {
    let bytes: [u8; 4] = patch
        .get(*pos..*pos + 4)
        .ok_or_else(|| Error::Invalid("truncated Octodiff header".to_owned()))?
        .try_into()
        .unwrap();
    *pos += 4;
    Ok(i32::from_le_bytes(bytes))
}

fn read_i64_le(patch: &[u8], pos: &mut usize) -> Result<i64> {
    let bytes: [u8; 8] = patch
        .get(*pos..*pos + 8)
        .ok_or_else(|| Error::Invalid("truncated Octodiff command".to_owned()))?
        .try_into()
        .unwrap();
    *pos += 8;
    Ok(i64::from_le_bytes(bytes))
}

/// Small SHA-1 implementation used only to verify Octodiff patched files.
fn sha1_bytes(data: &[u8]) -> Vec<u8> {
    let mut h0: u32 = 0x67452301;
    let mut h1: u32 = 0xEFCDAB89;
    let mut h2: u32 = 0x98BADCFE;
    let mut h3: u32 = 0x10325476;
    let mut h4: u32 = 0xC3D2E1F0;
    let mut message = data.to_vec();
    let bit_len = (data.len() as u64).wrapping_mul(8);
    message.push(0x80);
    while message.len() % 64 != 56 {
        message.push(0);
    }
    message.extend_from_slice(&bit_len.to_be_bytes());
    for chunk in message.as_chunks::<64>().0 {
        let mut w = [0u32; 80];
        for (index, word) in chunk.as_chunks::<4>().0.iter().enumerate() {
            w[index] = u32::from_be_bytes([word[0], word[1], word[2], word[3]]);
        }
        for index in 16..80 {
            w[index] = (w[index - 3] ^ w[index - 8] ^ w[index - 14] ^ w[index - 16]).rotate_left(1);
        }
        let (mut a, mut b, mut c, mut d, mut e) = (h0, h1, h2, h3, h4);
        for (index, word) in w.iter().enumerate() {
            let (f, k) = match index {
                0..=19 => ((b & c) | ((!b) & d), 0x5A827999u32),
                20..=39 => (b ^ c ^ d, 0x6ED9EBA1u32),
                40..=59 => ((b & c) | (b & d) | (c & d), 0x8F1BBCDCu32),
                _ => (b ^ c ^ d, 0xCA62C1D6u32),
            };
            let temp = a
                .rotate_left(5)
                .wrapping_add(f)
                .wrapping_add(e)
                .wrapping_add(k)
                .wrapping_add(*word);
            e = d;
            d = c;
            c = b.rotate_left(30);
            b = a;
            a = temp;
        }
        h0 = h0.wrapping_add(a);
        h1 = h1.wrapping_add(b);
        h2 = h2.wrapping_add(c);
        h3 = h3.wrapping_add(d);
        h4 = h4.wrapping_add(e);
    }
    let mut out = Vec::with_capacity(20);
    for word in [h0, h1, h2, h3, h4] {
        out.extend_from_slice(&word.to_be_bytes());
    }
    out
}

/// Parse a `.wabbajack` file and convert its selected MO2 profile into a
/// ModSmith profile. With `dry_run` nothing is written and no archive is
/// downloaded.
pub fn import_wabbajack_profile(
    store: &Store,
    path: &Path,
    options: &WabbajackImportOptions<'_>,
) -> Result<WabbajackImportReport> {
    if let Some(progress) = options.progress {
        progress("reading Wabbajack list", 0, 0);
    }
    let parsed = parse_wabbajack(path)?;
    if let Some(requested_game) = options.game {
        let Some(canonical) = games::canonical_game(requested_game) else {
            return Err(Error::Invalid(format!(
                "unknown game '{requested_game}' (known: fo4, cp2077, starfield)"
            )));
        };
        if canonical != parsed.game {
            return Err(Error::Invalid(format!(
                "Wabbajack list is for {} but --game {requested_game} was requested",
                parsed.game
            )));
        }
    }
    let (source_profile_name, source_profile) =
        select_source_profile(&parsed, options.source_profile)?;
    let target_profile = profile_target_name(&parsed, options.name)?;
    let profile_path = store.profiles_dir().join(format!("{target_profile}.json"));
    let profile_exists = profile_path.exists();

    let mut warnings = parsed.warnings.clone();
    if profile_exists && !options.overwrite {
        if options.dry_run {
            warnings.push(format!(
                "target profile '{target_profile}' already exists; importing would require --yes"
            ));
        } else {
            return Err(Error::Conflict(format!(
                "profile '{target_profile}' already exists; pass --yes to overwrite it"
            )));
        }
    }

    let profile_settings = if source_profile.files.is_empty() {
        None
    } else {
        Some(ProfileSettings {
            source_profile: Some(source_profile_name.to_owned()),
            source: Some(format!("{} ({})", path.display(), parsed.name)),
            files: source_profile.files.clone(),
        })
    };
    let enabled_importable: Vec<&PlannedMod> = source_profile
        .enabled
        .iter()
        .filter_map(|name| parsed.mods.get(name))
        .collect();
    let enabled_empty_mods = source_profile
        .enabled
        .iter()
        .filter(|name| !parsed.mods.contains_key(name.as_str()))
        .count();

    let selected: Vec<&PlannedMod> = if options.include_disabled {
        parsed.mods.values().collect()
    } else {
        enabled_importable.clone()
    };

    let required_archives: BTreeSet<String> = selected
        .iter()
        .flat_map(|plan| plan.archive_hashes.iter().cloned())
        .collect();
    let mut unsupported = Vec::new();
    let mut archive_bytes = 0u64;
    let mut archives_nexus = 0usize;
    for hash in &required_archives {
        let Some(archive) = parsed.archives.get(hash) else {
            unsupported.push(format!("{hash} (archive metadata missing)"));
            continue;
        };
        archive_bytes += archive.size;
        if archive.nexus.is_some() {
            archives_nexus += 1;
        } else {
            unsupported.push(format!("{} ({hash}, non-Nexus archive)", archive.name));
        }
    }
    if !unsupported.is_empty() {
        warnings.push(format!(
            "{} required archive(s) cannot be downloaded by ModSmith (only Nexus archives are supported)",
            unsupported.len()
        ));
    }
    if !parsed.remapped_inline_non_meta.is_empty() {
        warnings.push(format!(
            "{} remapped inline file(s) skipped (unsupported)",
            parsed.remapped_inline_non_meta.len()
        ));
    }

    let domain = games::nexus_domain(&parsed.game).unwrap_or("");
    let mut cached_archives = 0usize;
    for hash in &required_archives {
        if let Some(archive) = parsed.archives.get(hash)
            && let Some((mod_id, _)) = archive.nexus
            && archive_cached(store, domain, mod_id, archive.size)
        {
            cached_archives += 1;
        }
    }

    let deploy_files: usize = selected.iter().map(|plan| plan.files.len()).sum();
    let inline_files: usize = selected
        .iter()
        .flat_map(|plan| plan.files.iter())
        .filter(|file| matches!(file.source, FileSource::Inline { .. }))
        .count();
    let patched_files: usize = selected
        .iter()
        .flat_map(|plan| plan.files.iter())
        .filter(|file| matches!(file.source, FileSource::Patched { .. }))
        .count();

    let mut report = WabbajackImportReport {
        dry_run: options.dry_run,
        wabbajack: path.display().to_string(),
        name: parsed.name.clone(),
        author: parsed.author.clone(),
        version: parsed.version.clone(),
        wabbajack_version: parsed.wabbajack_version.clone(),
        game_type: parsed.game_type.clone(),
        game: parsed.game.clone(),
        target_profile: target_profile.clone(),
        selected_profile: parsed.selected_profile.clone(),
        source_profile: Some(source_profile_name.to_owned()),
        profiles: parsed
            .profiles
            .iter()
            .map(|(name, profile)| WabbajackProfileSummary {
                name: name.clone(),
                enabled_mods: profile.enabled.len(),
                disabled_mods: profile.disabled.len(),
            })
            .collect(),
        profile_files: profile_settings
            .as_ref()
            .map(|settings| settings.files.keys().cloned().collect())
            .unwrap_or_default(),
        mod_folders: parsed.mod_folders,
        importable_mods: parsed.mods.len(),
        skipped_empty_mods: parsed.skipped_empty_mods,
        enabled_mods: enabled_importable.len(),
        enabled_empty_mods,
        imported_mods: selected.len(),
        directives_in_mods: parsed.directives_in_mods,
        deploy_files,
        inline_files,
        patched_files,
        ignored_non_mod_directives: parsed.ignored_non_mod_directives,
        archives_total: parsed.archive_order.len(),
        archives_required: required_archives.len(),
        archives_nexus,
        archives_unsupported: unsupported,
        archive_bytes,
        cached_archives,
        warnings,
        ..Default::default()
    };

    if options.dry_run {
        return Ok(report);
    }

    if options.settings_only {
        if !profile_exists {
            return Err(Error::NotFound(format!(
                "profile '{target_profile}' does not exist; run a full import first"
            )));
        }
        let mut profile = store.load_profile(&target_profile)?;
        let mut enabled_ids: Vec<String> = enabled_importable
            .iter()
            .map(|plan| mod_id_for(&parsed.name, &plan.name))
            .collect();
        enabled_ids.reverse();
        profile.mods = enabled_ids;
        profile.settings = profile_settings.clone();
        store.save_profile(&profile)?;
        report.reused_mods = selected.len();
        report.imported_mods = selected.len();
        return Ok(report);
    }

    let file = File::open(path).map_err(|_| Error::NotFound(path.display().to_string()))?;
    let mut zip = zip::ZipArchive::new(BufReader::new(file))
        .map_err(|error| Error::Other(format!("not a Wabbajack archive {}: {error}", path.display())))?;

    if !report.archives_unsupported.is_empty() {
        return Err(Error::Invalid(format!(
            "cannot import: {} required archive(s) are not downloadable Nexus archives: {}",
            report.archives_unsupported.len(),
            report.archives_unsupported.iter().take(4).cloned().collect::<Vec<_>>().join("; ")
        )));
    }
    if !parsed.remapped_inline_non_meta.is_empty() {
        return Err(Error::Invalid(format!(
            "cannot import: {} remapped inline file(s) are not supported",
            parsed.remapped_inline_non_meta.len()
        )));
    }

    // Preflight: determine mod ids, detect overwrite conflicts, and prepare dirs.
    struct ModWork {
        id: String,
        root: PathBuf,
        existing: bool,
        archive_hashes: BTreeSet<String>,
    }
    let mut works: BTreeMap<String, ModWork> = BTreeMap::new();
    for plan in &selected {
        let id = mod_id_for(&parsed.name, &plan.name);
        validate_mod_id(&id)?;
        let meta_path = store.mods_dir().join(&id).join("meta.json");
        let existing = meta_path.is_file();
        if existing && !options.overwrite {
            let root = store.mod_root(&id);
            works.insert(
                plan.name.clone(),
                ModWork {
                    id,
                    root,
                    existing: true,
                    archive_hashes: plan.archive_hashes.clone(),
                },
            );
            continue;
        }
        let mod_dir = store.mods_dir().join(&id);
        if mod_dir.exists() {
            std::fs::remove_dir_all(&mod_dir)?;
        }
        let root = store.mod_root(&id);
        std::fs::create_dir_all(&root)?;
        works.insert(
            plan.name.clone(),
            ModWork {
                id,
                root,
                existing: false,
                archive_hashes: plan.archive_hashes.clone(),
            },
        );
    }

    let active_archives: BTreeSet<String> = works
        .values()
        .filter(|work| !work.existing)
        .flat_map(|work| work.archive_hashes.iter().cloned())
        .collect();

    let client = if active_archives.is_empty() {
        None
    } else {
        Some(NexusClient::from_config().map_err(map_nexus_error)?)
    };

    let mut archive_paths: HashMap<String, PathBuf> = HashMap::new();
    let mut downloaded_archives = 0usize;
    let mut downloaded_bytes = 0u64;
    for (index, hash) in active_archives.iter().enumerate() {
        let archive = parsed
            .archives
            .get(hash)
            .ok_or_else(|| Error::Invalid(format!("missing archive metadata for {hash}")))?;
        let client = client.as_ref().expect("Nexus client initialized for archives");
        if let Some(progress) = options.progress {
            progress(
                "downloading/caching archives",
                index + 1,
                active_archives.len(),
            );
        }
        let (path, reused) = ensure_wabbajack_archive(store, client, domain, archive)?;
        if !reused {
            downloaded_archives += 1;
            downloaded_bytes += archive.size;
        }
        eprintln!(
            "wabbajack: archive {}/{} {} ({:.1} MB, {})",
            index + 1,
            active_archives.len(),
            archive.name,
            archive.size as f64 / 1_000_000.0,
            if reused { "cached" } else { "downloaded" }
        );
        archive_paths.insert(hash.clone(), path);
    }

    // Group directives per archive for extraction.
    type ArchiveMember = (String, String, String, Option<String>);
    let mut archive_files: HashMap<String, Vec<ArchiveMember>> = HashMap::new();
    // (mod_name, rel, inner, patch_id)
    for plan in &selected {
        let Some(work) = works.get(&plan.name) else {
            continue;
        };
        if work.existing {
            continue;
        }
        for file in &plan.files {
            match &file.source {
                FileSource::Archive { archive_hash, inner } => {
                    archive_files
                        .entry(archive_hash.clone())
                        .or_default()
                        .push((plan.name.clone(), file.rel.clone(), inner.clone(), None));
                }
                FileSource::Patched {
                    archive_hash,
                    inner,
                    patch_id,
                } => {
                    archive_files
                        .entry(archive_hash.clone())
                        .or_default()
                        .push((plan.name.clone(), file.rel.clone(), inner.clone(), Some(patch_id.clone())));
                }
                FileSource::Inline { .. } => {}
            }
        }
    }

    let mut archive_extract_order: Vec<&String> = archive_files.keys().collect();
    archive_extract_order.sort();
    for (index, archive_hash) in archive_extract_order.iter().enumerate() {
        let members = &archive_files[*archive_hash];
        let Some(archive_path) = archive_paths.get(*archive_hash) else {
            return Err(Error::Other(format!(
                "archive {archive_hash} was not downloaded"
            )));
        };
        if let Some(progress) = options.progress {
            progress(
                "extracting archives",
                index + 1,
                archive_extract_order.len(),
            );
        }
        let extract_dir = store.tmp_dir().join(format!(
            "wabbajack-extract-{}-{index}",
            std::process::id()
        ));
        if extract_dir.exists() {
            let _ = std::fs::remove_dir_all(&extract_dir);
        }
        eprintln!(
            "wabbajack: extract {}/{} {} ({} member(s))",
            index + 1,
            archive_extract_order.len(),
            archive_path
                .file_name()
                .and_then(|name| name.to_str())
                .unwrap_or("archive"),
            members.len()
        );
        let result = (|| -> Result<()> {
            archive::extract(archive_path, &extract_dir)?;
            make_extracted_tree_readable(&extract_dir)?;
            for (mod_name, rel, inner, patch_id) in members {
                let Some(work) = works.get(mod_name) else {
                    continue;
                };
                if work.existing {
                    continue;
                }
                let Some(source_path) = resolve_existing_case_insensitive(&extract_dir, inner) else {
                    return Err(Error::NotFound(format!(
                        "archive '{}' does not contain '{inner}'",
                        archive_path.display()
                    )));
                };
                let dest = work.root.join(rel);
                if let Some(patch_id) = patch_id {
                    let basis = std::fs::read(&source_path)?;
                    let patch = read_zip_entry(&mut zip, patch_id)?;
                    let patched = apply_octodiff(&basis, &patch)?;
                    write_file_creating_parents(&dest, &patched)?;
                } else {
                    if let Some(parent) = dest.parent() {
                        std::fs::create_dir_all(parent)?;
                    }
                    std::fs::copy(&source_path, &dest)?;
                }
            }
            Ok(())
        })();
        let _ = std::fs::remove_dir_all(&extract_dir);
        result?;
    }

    // Inline files (including the one embedded archive in CyberVision's Nova LUT).
    if let Some(progress) = options.progress {
        progress("writing inline files", 0, 0);
    }
    for plan in &selected {
        let Some(work) = works.get(&plan.name) else {
            continue;
        };
        if work.existing {
            continue;
        }
        for file in &plan.files {
            let FileSource::Inline { source_id } = &file.source else {
                continue;
            };
            let bytes = read_zip_entry(&mut zip, source_id)?;
            let dest = work.root.join(&file.rel);
            write_file_creating_parents(&dest, &bytes)?;
        }
    }

    // Finalize mod metadata after all files are present.
    if let Some(progress) = options.progress {
        progress("saving profile", 0, 0);
    }
    let mut created_mods = 0usize;
    let mut reused_mods = 0usize;
    for plan in &selected {
        let Some(work) = works.get(&plan.name) else {
            continue;
        };
        if work.existing {
            reused_mods += 1;
            continue;
        }
        let mut archive_hashes: Vec<String> = work.archive_hashes.iter().cloned().collect();
        archive_hashes.sort();
        let manifest = archive_hashes.join("\n");
        let archive_sha256 = sha256_bytes(manifest.as_bytes());
        let archive_size = work
            .archive_hashes
            .iter()
            .filter_map(|hash| parsed.archives.get(hash).map(|archive| archive.size))
            .sum();
        store.register_prepared_mod(
            &work.id,
            &plan.name,
            &parsed.game,
            format!("{} ({})", path.display(), parsed.name),
            archive_sha256,
            archive_size,
            plan.nexus.clone(),
            Some(String::new()),
            None,
            None,
        )?;
        created_mods += 1;
    }

    // Build the ModSmith profile in low->high priority order (MO2 list is top = highest).
    let mut enabled_ids: Vec<String> = enabled_importable
        .iter()
        .map(|plan| mod_id_for(&parsed.name, &plan.name))
        .collect();
    enabled_ids.reverse();
    if profile_exists {
        let mut profile = store.load_profile(&target_profile)?;
        profile.mods = enabled_ids;
        profile.settings = profile_settings;
        store.save_profile(&profile)?;
    } else {
        let mut profile = store.create_profile(&target_profile, &parsed.game)?;
        profile.mods = enabled_ids;
        profile.settings = profile_settings;
        store.save_profile(&profile)?;
    }

    report.created_mods = created_mods;
    report.reused_mods = reused_mods;
    report.imported_mods = created_mods + reused_mods;
    report.downloaded_archives = downloaded_archives;
    report.downloaded_bytes = downloaded_bytes;
    Ok(report)
}

fn ensure_wabbajack_archive(
    store: &Store,
    client: &NexusClient,
    domain: &str,
    archive: &ArchivePlan,
) -> Result<(PathBuf, bool)> {
    let (mod_id, file_id) = archive
        .nexus
        .ok_or_else(|| Error::Invalid(format!("archive '{}' is not a Nexus archive", archive.name)))?;
    let file_name = sanitize_filename(&archive.name);
    let dir = store
        .ensure_downloads_dir()?
        .join(domain)
        .join(mod_id.to_string());
    let dest = dir.join(&file_name);
    if dest
        .metadata()
        .map(|meta| meta.is_file() && meta.len() == archive.size)
        .unwrap_or(false)
    {
        return Ok((dest, true));
    }
    std::fs::create_dir_all(&dir)?;
    let links = client
        .download_links(domain, mod_id, file_id, None)
        .map_err(map_nexus_error)?;
    let tmp = dir.join(format!("{file_name}.download-{}", std::process::id()));
    let mut last_error: Option<String> = None;
    for link in &links {
        if !link.uri.starts_with("https://") && !link.uri.starts_with("http://") {
            continue;
        }
        let _ = std::fs::remove_file(&tmp);
        match client.download_to_file(&link.uri, &tmp) {
            Ok(()) => {
                let actual = std::fs::metadata(&tmp).map(|meta| meta.len()).unwrap_or(0);
                if actual == archive.size {
                    let _ = std::fs::remove_file(&dest);
                    std::fs::rename(&tmp, &dest)?;
                    return Ok((dest, false));
                }
                last_error = Some(format!(
                    "size mismatch for {}: expected {} bytes, got {actual}",
                    archive.name, archive.size
                ));
                let _ = std::fs::remove_file(&tmp);
            }
            Err(error) => {
                let _ = std::fs::remove_file(&tmp);
                last_error = Some(error.to_string());
            }
        }
    }
    Err(Error::Other(format!(
        "download failed for {} (mod {mod_id}, file {file_id}): {}",
        archive.name,
        last_error.unwrap_or_else(|| "no usable download link".to_owned())
    )))
}

fn archive_cached(store: &Store, domain: &str, mod_id: u64, expected_size: u64) -> bool {
    let dir = store.downloads_dir().join(domain).join(mod_id.to_string());
    let Ok(entries) = std::fs::read_dir(dir) else {
        return false;
    };
    entries.flatten().any(|entry| {
        entry
            .metadata()
            .map(|meta| meta.is_file() && meta.len() == expected_size)
            .unwrap_or(false)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sha1_known_vector() {
        let hex: String = sha1_bytes(b"abc").iter().map(|byte| format!("{byte:02x}")).collect();
        assert_eq!(hex, "a9993e364706816aba3e25717850c26c9cd0d89d");
    }

    #[test]
    fn octodiff_applies_copy_and_data() {
        let basis = b"hello world";
        let mut patch = Vec::new();
        patch.extend_from_slice(b"OCTODELTA");
        patch.push(1);
        patch.push(4);
        patch.extend_from_slice(b"SHA1");
        let expected = {
            // sha1 of "hi world" computed inline below
            let mut out = Vec::new();
            out.extend_from_slice(b"hi");
            out.extend_from_slice(b" world");
            out
        };
        let hash = sha1_bytes(&expected);
        patch.extend_from_slice(&20i32.to_le_bytes());
        patch.extend_from_slice(&hash);
        patch.extend_from_slice(b">>>");
        // data "hi"
        patch.push(0x80);
        patch.extend_from_slice(&2i64.to_le_bytes());
        patch.extend_from_slice(b"hi");
        // copy basis[5..] => " world"
        patch.push(0x60);
        patch.extend_from_slice(&5i64.to_le_bytes());
        patch.extend_from_slice(&6i64.to_le_bytes());
        assert_eq!(apply_octodiff(basis, &patch).unwrap(), expected);
    }

    #[test]
    fn imports_inline_wabbajack_profile_into_store() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path().join("store")).unwrap();
        let wabbajack_path = dir.path().join("TestList.wabbajack");
        let modlist = serde_json::json!({
            "Archives": [],
            "Directives": [
                {
                    "$type": "InlineFile",
                    "To": "profiles\\Test\\modlist.txt",
                    "SourceDataID": "profile-test",
                    "Hash": "",
                    "Size": 0
                },
                {
                    "$type": "InlineFile",
                    "To": "profiles\\Test\\settings.ini",
                    "SourceDataID": "settings-test",
                    "Hash": "",
                    "Size": 0
                },
                {
                    "$type": "InlineFile",
                    "To": "profiles\\Test\\UserSettings.json",
                    "SourceDataID": "user-settings-test",
                    "Hash": "",
                    "Size": 0
                },
                {
                    "$type": "InlineFile",
                    "To": "profiles\\Test\\modlist.txt.2026_01_01_00_00_00",
                    "SourceDataID": "old-modlist",
                    "Hash": "",
                    "Size": 0
                },
                {
                    "$type": "InlineFile",
                    "To": "mods\\Mod A\\meta.ini",
                    "SourceDataID": "meta-a",
                    "Hash": "",
                    "Size": 0
                },
                {
                    "$type": "InlineFile",
                    "To": "mods\\Mod A\\archive\\pc\\mod\\A.archive",
                    "SourceDataID": "file-a",
                    "Hash": "",
                    "Size": 0
                },
                {
                    "$type": "InlineFile",
                    "To": "mods\\Mod B\\r6\\scripts\\b.reds",
                    "SourceDataID": "file-b",
                    "Hash": "",
                    "Size": 0
                },
                {
                    "$type": "InlineFile",
                    "To": "mods\\Separator_separator\\meta.ini",
                    "SourceDataID": "meta-sep",
                    "Hash": "",
                    "Size": 0
                }
            ],
            "GameType": "Cyberpunk2077",
            "Name": "TestList",
            "Author": "Tester",
            "Version": "1.0",
            "WabbajackVersion": "2.2.2.0"
        });
        {
            let file = File::create(&wabbajack_path).unwrap();
            let mut zip = zip::ZipWriter::new(file);
            let options = zip::write::SimpleFileOptions::default();
            zip.start_file("modlist", options).unwrap();
            std::io::Write::write_all(&mut zip, modlist.to_string().as_bytes()).unwrap();
            for (name, bytes) in [
                ("profile-test", b"+Mod A\n+Mod B\n-Separator_separator\n".as_slice()),
                ("settings-test", b"[General]\nLocalSettings=true\n".as_slice()),
                ("user-settings-test", b"{\"version\":140}\n".as_slice()),
                ("old-modlist", b"+Old\n".as_slice()),
                ("meta-a", b"[General]\nmodID=1\n".as_slice()),
                ("file-a", b"archive-bytes".as_slice()),
                ("file-b", b"reds-bytes".as_slice()),
                ("meta-sep", b"[General]\n".as_slice()),
            ] {
                zip.start_file(name, options).unwrap();
                std::io::Write::write_all(&mut zip, bytes).unwrap();
            }
            zip.finish().unwrap();
        }
        let options = WabbajackImportOptions {
            include_disabled: true,
            ..Default::default()
        };
        let dry = import_wabbajack_profile(
            &store,
            &wabbajack_path,
            &WabbajackImportOptions {
                dry_run: true,
                ..options.clone()
            },
        )
        .unwrap();
        assert_eq!(dry.importable_mods, 2);
        assert_eq!(dry.skipped_empty_mods, 1);
        assert_eq!(dry.enabled_mods, 2);
        assert_eq!(dry.enabled_empty_mods, 0);
        assert_eq!(dry.source_profile.as_deref(), Some("Test"));
        assert_eq!(dry.profile_files, vec!["UserSettings.json".to_owned(), "settings.ini".to_owned()]);
        assert_eq!(dry.inline_files, 2);
        assert_eq!(store.list_mods().unwrap().len(), 0);

        let report = import_wabbajack_profile(&store, &wabbajack_path, &options).unwrap();
        assert_eq!(report.created_mods, 2);
        assert_eq!(report.imported_mods, 2);
        assert_eq!(report.deploy_files, 2);
        let mods = store.list_mods().unwrap();
        assert_eq!(mods.len(), 2);
        let mod_a = mods.iter().find(|record| record.name == "Mod A").unwrap();
        assert_eq!(mod_a.files.len(), 1);
        assert_eq!(mod_a.files[0].path, "archive/pc/mod/A.archive");
        let mod_b = mods.iter().find(|record| record.name == "Mod B").unwrap();
        assert_eq!(mod_b.files[0].path, "r6/scripts/b.reds");
        assert_eq!(std::fs::read(store.mod_content_path(&mod_b.id, "r6/scripts/b.reds")).unwrap(), b"reds-bytes");
        let profile = store.load_profile("TestList").unwrap();
        assert_eq!(profile.mods, vec![mod_b.id.clone(), mod_a.id.clone()]);
        let settings = profile.settings.as_ref().expect("profile settings imported");
        assert_eq!(settings.files["settings.ini"], "[General]\nLocalSettings=true\n");
        assert_eq!(settings.files["UserSettings.json"], "{\"version\":140}\n");
        assert!(!settings.files.contains_key("modlist.txt"));
        // A second import without --yes must refuse to overwrite the profile.
        assert!(import_wabbajack_profile(&store, &wabbajack_path, &options).is_err());
        // --settings-only updates the profile without rebuilding mods.
        let settings_only = WabbajackImportOptions {
            overwrite: true,
            settings_only: true,
            ..options.clone()
        };
        let update = import_wabbajack_profile(&store, &wabbajack_path, &settings_only).unwrap();
        assert_eq!(update.created_mods, 0);
        assert_eq!(store.load_profile("TestList").unwrap().settings.unwrap().files.len(), 2);
    }
}
