use std::collections::{BTreeMap, BTreeSet};
use std::fs::File;
use std::io::{BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipArchive, ZipWriter};

use crate::archive;
use crate::collections::{CollectionState, load_collection_state, save_collection_state, state_path};
use crate::config;
use crate::error::{Error, Result};
use crate::games;
use crate::hash::sha256_file;
use crate::ini;
use crate::store::{ModFile, ModRecord, Profile, Store, canonical_game, validate_mod_id, validate_profile_name, write_json_atomic};

pub const PORTABLE_PROFILE_SCHEMA: u32 = 1;
pub const PORTABLE_PROFILE_KIND: &str = "modsmith-profile";
const MANIFEST_NAME: &str = "modsmith-profile.json";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PortableProfileManifest {
    pub schema: u32,
    pub kind: String,
    pub exported_at: u64,
    pub profile: Profile,
    #[serde(default)]
    pub mods: Vec<ModRecord>,
    #[serde(default)]
    pub collection: Option<CollectionState>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ExportProfileReport {
    pub profile: String,
    pub game: String,
    pub archive: String,
    pub mods: usize,
    pub files: usize,
    pub bytes: u64,
    pub collection: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub collection_slug: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub collection_name: Option<String>,
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ImportProfileReport {
    pub profile: String,
    pub game: String,
    pub archive: String,
    pub dry_run: bool,
    pub profile_replaced: bool,
    pub mods_imported: usize,
    pub mods_reused: usize,
    pub mods_overwritten: usize,
    pub mods_total: usize,
    pub files: usize,
    pub bytes: u64,
    pub collection_restored: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub collection_slug: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub collection_name: Option<String>,
    #[serde(default)]
    pub ini_tweaks_applied: Vec<ini::IniApplied>,
    pub warnings: Vec<String>,
}

fn nonce() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0)
}

fn physical_path_for_file(file: &ModFile) -> &str {
    file.source_path.as_deref().unwrap_or(&file.path)
}

/// Physical relative paths inside a mod's store `root` plus expected hashes/sizes.
fn mod_physical_files(record: &ModRecord) -> Result<BTreeMap<String, (String, u64)>> {
    let mut files: BTreeMap<String, (String, u64)> = BTreeMap::new();
    for file in &record.files {
        let raw = physical_path_for_file(file);
        let relative = archive::safe_relative_path(raw).ok_or_else(|| {
            Error::Invalid(format!(
                "mod '{}' contains unsafe file path '{raw}'",
                record.id
            ))
        })?;
        if relative.as_os_str().is_empty() {
            return Err(Error::Invalid(format!(
                "mod '{}' contains an empty file path",
                record.id
            )));
        }
        let key = relative
            .components()
            .map(|c| c.as_os_str().to_string_lossy())
            .collect::<Vec<_>>()
            .join("/");
        match files.get(&key) {
            Some((sha, size)) if sha == &file.sha256 && *size == file.size => {}
            Some(_) => {
                return Err(Error::Invalid(format!(
                    "mod '{}' has conflicting metadata for file '{key}'",
                    record.id
                )));
            }
            None => {
                files.insert(key, (file.sha256.clone(), file.size));
            }
        }
    }
    Ok(files)
}

/// Export a complete profile (enabled mods with their installed content,
/// categories/load order, collection state/rules/load orders/INI tweaks) as a
/// self-contained ModSmith profile archive that can be imported on another
/// machine such as a Steam Deck.
pub fn export_profile(
    store: &Store,
    profile_name: &str,
    out: &Path,
    overwrite: bool,
) -> Result<ExportProfileReport> {
    let profile = store.load_profile(profile_name)?;
    let game = canonical_game(&profile.game).ok_or_else(|| {
        Error::Invalid(format!("profile '{}' has unknown game '{}'", profile.name, profile.game))
    })?;
    if !overwrite && out.exists() {
        return Err(Error::Conflict(format!(
            "output archive already exists: {} (pass --yes to overwrite)",
            out.display()
        )));
    }
    let out = if out.is_absolute() {
        out.to_path_buf()
    } else {
        std::env::current_dir()?.join(out)
    };
    if out.is_dir() {
        return Err(Error::Invalid(format!(
            "output path is a directory: {}",
            out.display()
        )));
    }
    let mut warnings: Vec<String> = Vec::new();
    let mut mods: Vec<ModRecord> = Vec::new();
    let mut seen_mods: BTreeSet<String> = BTreeSet::new();
    for mod_id in &profile.mods {
        if !seen_mods.insert(mod_id.clone()) {
            warnings.push(format!("profile lists mod '{mod_id}' more than once; exported once"));
            continue;
        }
        validate_mod_id(mod_id)?;
        let record = store.load_mod(mod_id).map_err(|_| {
            Error::NotFound(format!(
                "profile '{}' references missing mod '{mod_id}'",
                profile.name
            ))
        })?;
        if let Some(mod_game) = record.game.as_deref().and_then(canonical_game)
            && mod_game != game
        {
            return Err(Error::Invalid(format!(
                "mod '{}' ({}) belongs to game '{}' but profile '{}' is for '{}'",
                record.id, record.name, mod_game, profile.name, game
            )));
        }
        mods.push(record);
    }
    let mut collection = load_collection_state(store, profile_name)?;
    if let Some(state) = collection.as_mut() {
        state.profile = profile.name.clone();
        state.game = game.to_owned();
    }
    let collection_slug = collection.as_ref().map(|state| state.slug.clone());
    let collection_name = collection.as_ref().map(|state| state.name.clone());

    if let Some(parent) = out.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let part = out.with_file_name(format!(
        ".{}.part-{}-{}",
        out.file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("profile"),
        std::process::id(),
        nonce()
    ));
    let result = (|| -> Result<(usize, u64)> {
        let manifest = PortableProfileManifest {
            schema: PORTABLE_PROFILE_SCHEMA,
            kind: PORTABLE_PROFILE_KIND.to_owned(),
            exported_at: config::now_unix(),
            profile: profile.clone(),
            mods: mods.clone(),
            collection: collection.clone(),
        };
        let file = File::create(&part)?;
        let mut writer = ZipWriter::new(file);
        let options = SimpleFileOptions::default()
            .compression_method(CompressionMethod::Deflated)
            .large_file(true);
        let manifest_json = serde_json::to_vec_pretty(&manifest)?;
        writer
            .start_file(MANIFEST_NAME, options)
            .map_err(|e| Error::Other(format!("cannot write profile manifest: {e}")))?;
        writer.write_all(&manifest_json)?;

        let mut file_count = 0usize;
        let mut total_bytes = 0u64;
        for record in &mods {
            let files = mod_physical_files(record)?;
            for (relative, (sha, size)) in files {
                let source = store.mod_content_path(&record.id, &relative);
                let meta = std::fs::metadata(&source).map_err(|_| {
                    Error::NotFound(format!(
                        "mod '{}' ({}) is missing installed file '{relative}' in the store",
                        record.name, record.id
                    ))
                })?;
                if !meta.is_file() {
                    return Err(Error::Invalid(format!(
                        "mod '{}' file is not a regular file: {}",
                        record.id,
                        source.display()
                    )));
                }
                let zip_name = format!("mods/{}/root/{relative}", record.id);
                writer
                    .start_file(&zip_name, options)
                    .map_err(|e| Error::Other(format!("cannot write profile archive entry '{zip_name}': {e}")))?;
                let mut input = File::open(&source)?;
                let mut hasher = Sha256::new();
                let mut buffer = [0u8; 64 * 1024];
                let mut copied = 0u64;
                loop {
                    let read = input.read(&mut buffer)?;
                    if read == 0 {
                        break;
                    }
                    hasher.update(&buffer[..read]);
                    writer.write_all(&buffer[..read]).map_err(|e| {
                        Error::Other(format!(
                            "cannot write profile archive entry '{zip_name}': {e}"
                        ))
                    })?;
                    copied += read as u64;
                }
                let digest = hasher.finalize();
                let mut actual_sha = String::with_capacity(64);
                for byte in digest {
                    use std::fmt::Write as _;
                    let _ = write!(actual_sha, "{byte:02x}");
                }
                if copied != size || actual_sha != sha {
                    return Err(Error::Invalid(format!(
                        "mod '{}' ({}) file '{relative}' changed in the store since it was imported (expected {size} bytes/{sha}, found {copied} bytes/{actual_sha}); re-add or repair the mod before exporting",
                        record.name, record.id
                    )));
                }
                file_count += 1;
                total_bytes = total_bytes.saturating_add(copied);
            }
        }
        writer
            .finish()
            .map_err(|e| Error::Other(format!("cannot finish profile archive: {e}")))?;
        std::fs::rename(&part, &out)?;
        Ok((file_count, total_bytes))
    })();
    let (files, bytes) = match result {
        Ok(value) => value,
        Err(error) => {
            let _ = std::fs::remove_file(&part);
            return Err(error);
        }
    };
    Ok(ExportProfileReport {
        profile: profile.name,
        game: game.to_owned(),
        archive: out.display().to_string(),
        mods: mods.len(),
        files,
        bytes,
        collection: collection.is_some(),
        collection_slug,
        collection_name,
        warnings,
    })
}

#[derive(Debug, Clone)]
pub struct ImportProfileOptions<'a> {
    pub name: Option<&'a str>,
    pub overwrite: bool,
    pub dry_run: bool,
    pub apply_ini_tweaks: bool,
    pub prefix_path: Option<&'a Path>,
}

impl Default for ImportProfileOptions<'_> {
    fn default() -> Self {
        Self {
            name: None,
            overwrite: false,
            dry_run: false,
            apply_ini_tweaks: true,
            prefix_path: None,
        }
    }
}

fn read_manifest(archive: &mut ZipArchive<BufReader<File>>) -> Result<PortableProfileManifest> {
    let mut entry = archive.by_name(MANIFEST_NAME).map_err(|_| {
        Error::Invalid(format!(
            "not a ModSmith profile archive: missing {MANIFEST_NAME}"
        ))
    })?;
    let mut data = Vec::new();
    entry
        .by_ref()
        .take(64 * 1024 * 1024)
        .read_to_end(&mut data)?;
    if data.len() >= 64 * 1024 * 1024 {
        return Err(Error::Invalid(
            "profile archive manifest is too large".to_owned(),
        ));
    }
    let manifest: PortableProfileManifest = serde_json::from_slice(&data)
        .map_err(|e| Error::Invalid(format!("invalid ModSmith profile manifest: {e}")))?;
    if manifest.schema != PORTABLE_PROFILE_SCHEMA {
        return Err(Error::Invalid(format!(
            "unsupported ModSmith profile archive schema {} (expected {})",
            manifest.schema, PORTABLE_PROFILE_SCHEMA
        )));
    }
    if manifest.kind != PORTABLE_PROFILE_KIND {
        return Err(Error::Invalid(format!(
            "unsupported archive kind '{}' (expected '{}')",
            manifest.kind, PORTABLE_PROFILE_KIND
        )));
    }
    Ok(manifest)
}

fn validate_manifest(manifest: &PortableProfileManifest) -> Result<&'static str> {
    let game = canonical_game(&manifest.profile.game).ok_or_else(|| {
        Error::Invalid(format!(
            "archive profile has unknown game '{}'",
            manifest.profile.game
        ))
    })?;
    validate_profile_name(&manifest.profile.name)?;
    let mod_ids: BTreeSet<&str> = manifest.mods.iter().map(|m| m.id.as_str()).collect();
    if mod_ids.len() != manifest.mods.len() {
        return Err(Error::Invalid(
            "profile archive contains duplicate mod ids".to_owned(),
        ));
    }
    for record in &manifest.mods {
        validate_mod_id(&record.id)?;
        if record.files.is_empty() {
            return Err(Error::Invalid(format!(
                "mod '{}' ({}) has no files in the profile archive",
                record.name, record.id
            )));
        }
        if let Some(mod_game) = record.game.as_deref().and_then(canonical_game)
            && mod_game != game
        {
            return Err(Error::Invalid(format!(
                "mod '{}' ({}) belongs to game '{}' but archive profile is for '{}'",
                record.name, record.id, mod_game, game
            )));
        }
        mod_physical_files(record)?;
    }
    for mod_id in &manifest.profile.mods {
        validate_mod_id(mod_id)?;
        if !mod_ids.contains(mod_id.as_str()) {
            return Err(Error::Invalid(format!(
                "profile references mod '{mod_id}' which is missing from the archive"
            )));
        }
    }
    Ok(game)
}

fn expected_entries(manifest: &PortableProfileManifest) -> Result<BTreeMap<String, (String, u64)>> {
    let mut expected: BTreeMap<String, (String, u64)> = BTreeMap::new();
    for record in &manifest.mods {
        for (relative, (sha, size)) in mod_physical_files(record)? {
            let entry = format!("mods/{}/root/{relative}", record.id);
            match expected.get(&entry) {
                Some((existing_sha, existing_size))
                    if existing_sha == &sha && *existing_size == size => {}
                Some(_) => {
                    return Err(Error::Invalid(format!(
                        "archive lists conflicting metadata for '{entry}'"
                    )));
                }
                None => {
                    expected.insert(entry, (sha, size));
                }
            }
        }
    }
    Ok(expected)
}

fn existing_mod_matches(store: &Store, record: &ModRecord) -> Result<bool> {
    let existing = match store.load_mod(&record.id) {
        Ok(existing) => existing,
        Err(_) => return Ok(false),
    };
    if serde_json::to_value(&existing)? != serde_json::to_value(record)? {
        return Ok(false);
    }
    for (relative, (_, size)) in mod_physical_files(record)? {
        let path = store.mod_content_path(&record.id, &relative);
        match std::fs::metadata(&path) {
            Ok(meta) if meta.is_file() && meta.len() == size => {}
            _ => return Ok(false),
        }
    }
    Ok(true)
}

/// Import a self-contained ModSmith profile archive into this store. Mods,
/// profile order/categories and collection state (rules/load orders/INI
/// tweaks) are restored. Existing profiles/mods are only replaced with
/// `overwrite` (`--yes`).
pub fn import_profile(
    store: &Store,
    archive_path: &Path,
    options: &ImportProfileOptions<'_>,
) -> Result<ImportProfileReport> {
    let archive_path = if archive_path.is_absolute() {
        archive_path.to_path_buf()
    } else {
        std::env::current_dir()?.join(archive_path)
    };
    if !archive_path.is_file() {
        return Err(Error::NotFound(archive_path.display().to_string()));
    }
    let file = File::open(&archive_path)?;
    let mut archive = ZipArchive::new(BufReader::new(file))
        .map_err(|e| Error::Other(format!("cannot read zip {}: {e}", archive_path.display())))?;
    let mut manifest = read_manifest(&mut archive)?;
    let game = validate_manifest(&manifest)?;
    for record in &mut manifest.mods {
        record.game = Some(game.to_owned());
    }
    let target_name = options
        .name
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .unwrap_or(&manifest.profile.name)
        .to_owned();
    validate_profile_name(&target_name)?;
    if let Some(name) = options.name
        && name.trim().is_empty()
    {
        return Err(Error::Invalid("profile name is empty".to_owned()));
    }
    let expected = expected_entries(&manifest)?;
    let mut archive_entries: BTreeSet<String> = BTreeSet::new();
    for index in 0..archive.len() {
        let entry = archive
            .by_index(index)
            .map_err(|e| Error::Other(format!("corrupt profile archive entry {index}: {e}")))?;
        let name = entry
            .name()
            .map_err(|e| Error::Other(format!("bad archive entry name: {e}")))?
            .into_owned();
        if !archive_entries.insert(name.clone()) {
            return Err(Error::Invalid(format!(
                "profile archive contains duplicate entry '{name}'"
            )));
        }
    }
    let mut warnings: Vec<String> = Vec::new();
    let mut safe_entries: BTreeSet<String> = BTreeSet::new();
    for raw in &archive_entries {
        if raw.ends_with('/') {
            continue;
        }
        let Some(safe) = archive::safe_relative_path(raw) else {
            return Err(Error::Invalid(format!(
                "profile archive entry escapes destination: {raw}"
            )));
        };
        if safe.as_os_str().is_empty() {
            continue;
        }
        let normalized = safe
            .components()
            .map(|c| c.as_os_str().to_string_lossy())
            .collect::<Vec<_>>()
            .join("/");
        safe_entries.insert(normalized);
    }
    for required in expected.keys() {
        if !safe_entries.contains(required) {
            return Err(Error::Invalid(format!(
                "profile archive is incomplete: missing '{required}'"
            )));
        }
    }
    let ignored = safe_entries
        .iter()
        .filter(|entry| *entry != MANIFEST_NAME && !expected.contains_key(*entry))
        .count();
    if ignored > 0 {
        warnings.push(format!(
            "ignored {ignored} unexpected file(s) in profile archive"
        ));
    }

    let profile_exists = store.profiles_dir().join(format!("{target_name}.json")).exists();
    let mut mods_imported = 0usize;
    let mut mods_reused = 0usize;
    let mut mods_overwritten = 0usize;
    let mut conflicts: Vec<String> = Vec::new();
    for record in &manifest.mods {
        let exists = store.load_mod(&record.id).is_ok();
        if !exists && !manifest.profile.mods.iter().any(|id| id == &record.id) {
            warnings.push(format!(
                "archive mod '{}' ({}) is not referenced by the profile",
                record.name, record.id
            ));
        }
        if existing_mod_matches(store, record)? {
            mods_reused += 1;
        } else if exists {
            mods_overwritten += 1;
            conflicts.push(format!("mod '{}' ({})", record.name, record.id));
        } else {
            mods_imported += 1;
        }
    }
    if profile_exists {
        conflicts.push(format!("profile '{target_name}'"));
    }
    if !conflicts.is_empty() && !options.overwrite {
        if options.dry_run {
            warnings.push(format!(
                "import would replace existing {}; pass --yes to overwrite",
                conflicts.join(", ")
            ));
        } else {
            return Err(Error::Conflict(format!(
                "import would replace existing {}; pass --yes to overwrite",
                conflicts.join(", ")
            )));
        }
    }
    let files_count = expected.len();
    let bytes: u64 = expected.values().map(|(_, size)| *size).sum();
    let collection_name = manifest.collection.as_ref().map(|state| state.name.clone());
    let collection_slug = manifest.collection.as_ref().map(|state| state.slug.clone());
    let mut report = ImportProfileReport {
        profile: target_name.clone(),
        game: game.to_owned(),
        archive: archive_path.display().to_string(),
        dry_run: options.dry_run,
        profile_replaced: profile_exists,
        mods_imported,
        mods_reused,
        mods_overwritten,
        mods_total: manifest.mods.len(),
        files: files_count,
        bytes,
        collection_restored: manifest.collection.is_some(),
        collection_slug,
        collection_name,
        ini_tweaks_applied: Vec::new(),
        warnings,
    };
    if options.dry_run {
        return Ok(report);
    }

    let temp = store
        .tmp_dir()
        .join(format!("profile-import-{}-{}", std::process::id(), nonce()));
    let _ = std::fs::remove_dir_all(&temp);
    let result = (|| -> Result<()> {
        std::fs::create_dir_all(&temp)?;
        // Extract only expected mod files into a temporary directory first so
        // validation/hash checks happen before touching existing store data.
        for index in 0..archive.len() {
            let mut entry = archive
                .by_index(index)
                .map_err(|e| Error::Other(format!("corrupt profile archive entry {index}: {e}")))?;
            let raw = entry
                .name()
                .map_err(|e| Error::Other(format!("bad archive entry name: {e}")))?
                .into_owned();
            let Some(safe) = archive::safe_relative_path(&raw) else {
                return Err(Error::Invalid(format!(
                    "profile archive entry escapes destination: {raw}"
                )));
            };
            if safe.as_os_str().is_empty() || entry.is_dir() {
                continue;
            }
            let normalized = safe
                .components()
                .map(|c| c.as_os_str().to_string_lossy())
                .collect::<Vec<_>>()
                .join("/");
            if normalized == MANIFEST_NAME || !expected.contains_key(&normalized) {
                continue;
            }
            if let Some(mode) = entry.unix_mode()
                && (mode & 0o170000) == 0o120000
            {
                return Err(Error::Invalid(format!(
                    "profile archive contains a symlink entry: {raw}"
                )));
            }
            let target = temp.join(&safe);
            if let Some(parent) = target.parent() {
                std::fs::create_dir_all(parent)?;
            }
            let mut out_file = File::create(&target)?;
            std::io::copy(&mut entry, &mut out_file)?;
        }
        for record in &manifest.mods {
            let physical = mod_physical_files(record)?;
            for (relative, (expected_sha, expected_size)) in &physical {
                let path = temp.join("mods").join(&record.id).join("root").join(relative);
                let meta = std::fs::metadata(&path).map_err(|_| {
                    Error::Invalid(format!(
                        "profile archive is incomplete: missing '{}'",
                        path.display()
                    ))
                })?;
                if meta.len() != *expected_size {
                    return Err(Error::Invalid(format!(
                        "profile archive file '{}' has size {} (expected {})",
                        relative,
                        meta.len(),
                        expected_size
                    )));
                }
                let actual = sha256_file(&path)?;
                if &actual != expected_sha {
                    return Err(Error::Invalid(format!(
                        "profile archive file '{}' failed checksum validation",
                        relative
                    )));
                }
            }
        }
        // Commit mods: reuse identical ones, replace/create the rest from temp.
        for record in &manifest.mods {
            let mut normalized_record = record.clone();
            normalized_record.game = Some(game.to_owned());
            let target_dir = store.mods_dir().join(&record.id);
            if existing_mod_matches(store, &normalized_record)? {
                continue;
            }
            if target_dir.exists() {
                std::fs::remove_dir_all(&target_dir)?;
            }
            let staged = temp.join("mods").join(&record.id);
            std::fs::create_dir_all(&target_dir)?;
            let staged_root = staged.join("root");
            let target_root = target_dir.join("root");
            if std::fs::rename(&staged_root, &target_root).is_err() {
                copy_dir_all(&staged_root, &target_root)?;
            }
            write_json_atomic(&store.mods_dir().join(&record.id).join("meta.json"), &normalized_record)?;
        }
        // Commit profile first, then collection state. Keep mods referenced by
        // the imported profile exactly in exported order.
        let profile = Profile {
            name: target_name.clone(),
            game: game.to_owned(),
            mods: manifest.profile.mods.clone(),
            created_at: manifest.profile.created_at,
            settings: manifest.profile.settings.clone(),
        };
        store.save_profile(&profile)?;
        let collection_path = state_path(store, &target_name);
        let mut collection_state = manifest.collection.clone();
        if let Some(state) = collection_state.as_mut() {
            state.profile = target_name.clone();
            state.game = game.to_owned();
            save_collection_state(store, state)?;
        } else if options.overwrite && collection_path.exists() {
            std::fs::remove_file(&collection_path)?;
        }
        // Re-apply collection INI tweaks from the restored collection state on
        // this machine (best effort; a missing FO4 prefix/CP2077 install warns).
        if let Some(state) = collection_state.as_ref()
            && !state.ini_tweaks.is_empty()
            && matches!(game, "fo4" | "cp2077" | "starfield")
        {
            if !options.apply_ini_tweaks {
                report.warnings.push(
                    "collection INI tweaks were kept in collection state but not applied (--skip-ini-tweaks)"
                        .to_owned(),
                );
            } else if game == "fo4" {
                let prefix = match options.prefix_path {
                    Some(path) => Some(path.to_path_buf()),
                    None => games::detect_fo4(None)?.and_then(|install| install.prefix_dir.map(PathBuf::from)),
                };
                match prefix {
                    Some(prefix) => {
                        let ini_dir = games::fo4_documents_dir(&prefix);
                        let applied = ini::apply_tweaks(&ini_dir, &state.ini_tweaks, false)?;
                        report.ini_tweaks_applied = applied;
                    }
                    None => report.warnings.push(
                        "collection INI tweaks were kept in collection state but not applied: no Fallout 4 Proton prefix detected (pass --prefix-path or set it in Settings)"
                            .to_owned(),
                    ),
                }
            } else if game == "cp2077" {
                match games::detect_cp2077(None)? {
                    Some(install) => {
                        let (applied, tweak_warnings) = ini::apply_cp2077_tweaks(
                            Path::new(&install.data_dir),
                            &state.ini_tweaks,
                            false,
                        )?;
                        report.ini_tweaks_applied = applied;
                        report.warnings.extend(tweak_warnings);
                    }
                    None => report.warnings.push(
                        "collection INI tweaks were kept in collection state but not applied: no Cyberpunk 2077 install detected"
                            .to_owned(),
                    ),
                }
            } else {
                let prefix = match options.prefix_path {
                    Some(path) => Some(path.to_path_buf()),
                    None => games::detect_starfield(None)?
                        .and_then(|install| install.prefix_dir.map(PathBuf::from)),
                };
                match prefix {
                    Some(prefix) => {
                        let ini_dir = games::starfield_documents_dir(&prefix);
                        report.ini_tweaks_applied =
                            ini::apply_tweaks(&ini_dir, &state.ini_tweaks, false)?;
                    }
                    None => report.warnings.push(
                        "collection INI tweaks were kept in collection state but not applied: no Starfield Proton prefix detected (pass --prefix-path or set it in Settings)"
                            .to_owned(),
                    ),
                }
            }
        }
        Ok(())
    })();
    let _ = std::fs::remove_dir_all(&temp);
    result?;
    Ok(report)
}

fn copy_dir_all(from: &Path, to: &Path) -> Result<()> {
    std::fs::create_dir_all(to)?;
    for entry in std::fs::read_dir(from)? {
        let entry = entry?;
        let dest = to.join(entry.file_name());
        if entry.file_type()?.is_dir() {
            copy_dir_all(&entry.path(), &dest)?;
        } else if entry.file_type()?.is_file() {
            if let Some(parent) = dest.parent() {
                std::fs::create_dir_all(parent)?;
            }
            std::fs::copy(entry.path(), &dest)?;
        }
    }
    Ok(())
}
