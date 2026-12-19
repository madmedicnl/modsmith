use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use std::collections::{BTreeMap, HashMap};
use std::sync::Mutex;

use ba2::fo4::{Archive, ArchiveKey, FileWriteOptions};
use ba2::prelude::*;
use ba2::ByteSlice;

use crate::StudioError;
use crate::nif::NifFile;

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct AssetBundleReport {
    pub referenced: usize,
    pub copied: Vec<String>,
    pub copied_from_ba2: Vec<String>,
    pub missing: Vec<String>,
}

struct Ba2Source {
    archive: Archive<'static>,
    options: FileWriteOptions,
    keys: HashMap<String, ArchiveKey<'static>>,
}

impl Ba2Source {
    fn open(path: &Path) -> Result<Self, StudioError> {
        let (archive, meta) = Archive::read(path)
            .map_err(|e| StudioError::Invalid(format!("cannot read BA2 {}: {e}", path.display())))?;
        let options: FileWriteOptions = meta.into();
        let mut keys = HashMap::new();
        for key in archive.keys() {
            let name = key.name().to_str_lossy().replace('\\', "/").to_ascii_lowercase();
            keys.insert(name, key.clone());
        }
        Ok(Self {
            archive,
            options,
            keys,
        })
    }

    fn extract(&self, rel: &str, dest: &Path) -> Result<bool, StudioError> {
        let Some(bytes) = self.read_bytes(rel)? else {
            return Ok(false);
        };
        if let Some(parent) = dest.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::write(dest, bytes)?;
        Ok(true)
    }

    fn read_bytes(&self, rel: &str) -> Result<Option<Vec<u8>>, StudioError> {
        let normalized = rel.replace('\\', "/");
        let lower = normalized.to_ascii_lowercase();
        let key = if let Some(key) = self.keys.get(&lower) {
            key.clone()
        } else {
            ArchiveKey::from(normalized.as_bytes())
        };
        let Some(file) = self.archive.get(&key) else {
            return Ok(None);
        };
        let mut out = Vec::new();
        file.write(&mut out, &self.options)
            .map_err(|e| StudioError::Io(format!("reading {rel} from BA2: {e}")))?;
        Ok(Some(out))
    }
}

/// Search loose directories and FO4 BA2 archives for a Data-relative asset
/// (case-insensitive) and return its bytes.
pub struct AssetResolver {
    dirs: Vec<PathBuf>,
    ba2: Vec<Ba2Source>,
}

impl AssetResolver {
    pub fn new(dirs: &[PathBuf], ba2_paths: &[PathBuf]) -> Result<Self, StudioError> {
        let mut ba2 = Vec::new();
        for path in ba2_paths {
            ba2.push(Ba2Source::open(path)?);
        }
        Ok(Self {
            dirs: dirs.to_vec(),
            ba2,
        })
    }

    pub fn read(&self, rel: &str) -> Result<Option<Vec<u8>>, StudioError> {
        let normalized = rel.replace('\\', "/");
        let trimmed = normalized.trim_start_matches('/');
        let rel = if trimmed
            .get(..5)
            .is_some_and(|head| head.eq_ignore_ascii_case("data/"))
        {
            &trimmed[5..]
        } else {
            trimmed
        };
        if rel.is_empty() {
            return Ok(None);
        }
        if let Some(path) = self.dirs.iter().find_map(|dir| resolve_ci(dir, rel)) {
            // Files may be hardlinked or read while the game is running; read directly.
            return Ok(Some(std::fs::read(path)?));
        }
        for source in &self.ba2 {
            if let Some(bytes) = source.read_bytes(rel)? {
                return Ok(Some(bytes));
            }
        }
        Ok(None)
    }
}

/// Lazily-opened variant of [`AssetResolver`] for interactive previews. BA2
/// archive indexes are opened on first lookup and cached, so repeated previews
/// do not re-read every archive header while still honouring loose-file and
/// archive priority order. Corrupt/unreadable archives are skipped on lookup.
pub struct LazyAssetResolver {
    dirs: Vec<PathBuf>,
    ba2_paths: Vec<PathBuf>,
    opened: Mutex<HashMap<PathBuf, Option<Ba2Source>>>,
}

impl LazyAssetResolver {
    pub fn new(dirs: Vec<PathBuf>, ba2_paths: Vec<PathBuf>) -> Self {
        Self {
            dirs,
            ba2_paths,
            opened: Mutex::new(HashMap::new()),
        }
    }

    pub fn read(&self, rel: &str) -> Result<Option<Vec<u8>>, StudioError> {
        let normalized = rel.replace('\\', "/");
        let trimmed = normalized.trim_start_matches('/');
        let rel = if trimmed
            .get(..5)
            .is_some_and(|head| head.eq_ignore_ascii_case("data/"))
        {
            &trimmed[5..]
        } else {
            trimmed
        };
        if rel.is_empty() {
            return Ok(None);
        }
        if let Some(path) = self.dirs.iter().find_map(|dir| resolve_ci(dir, rel)) {
            return Ok(Some(std::fs::read(path)?));
        }
        for path in &self.ba2_paths {
            let mut guard = self
                .opened
                .lock()
                .map_err(|_| StudioError::Invalid("preview asset cache lock poisoned".to_owned()))?;
            if !guard.contains_key(path) {
                let source = Ba2Source::open(path).ok();
                guard.insert(path.clone(), source);
            }
            if let Some(source) = guard.get(path).and_then(Option::as_ref)
                && let Some(bytes) = source.read_bytes(rel)?
            {
                return Ok(Some(bytes));
            }
        }
        Ok(None)
    }
}

/// Extract one Data-relative file from a FO4 BA2 archive (GNRL/DX10).
pub fn extract_asset_from_ba2(ba2_path: &Path, rel: &str, dest: &Path) -> Result<bool, StudioError> {
    let source = Ba2Source::open(ba2_path)?;
    source.extract(rel, dest)
}

/// Read one Data-relative file from a FO4 BA2 archive (GNRL/DX10).
pub fn read_asset_from_ba2(ba2_path: &Path, rel: &str) -> Result<Option<Vec<u8>>, StudioError> {
    let source = Ba2Source::open(ba2_path)?;
    source.read_bytes(rel)
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct AssetMergeReport {
    pub name: String,
    pub dry_run: bool,
    pub mod_id: Option<String>,
    pub mod_name: Option<String>,
    pub enabled_in: Option<String>,
    pub sources: Vec<String>,
    pub output_files: usize,
    pub copied_loose_files: usize,
    pub extracted_ba2_archives: usize,
    pub extracted_ba2_files: usize,
    pub overridden_files: usize,
    pub skipped_plugin_files: usize,
    pub skipped_game_root_files: usize,
    pub warnings: Vec<String>,
}

fn normalized_merge_rel(raw: &str) -> Option<String> {
    let normalized = raw.replace('\\', "/");
    if normalized.starts_with('/') {
        return None;
    }
    let mut parts: Vec<&str> = Vec::new();
    for component in normalized.split('/') {
        match component {
            "" | "." => {}
            ".." => return None,
            other => parts.push(other),
        }
    }
    if parts.is_empty() {
        None
    } else {
        Some(parts.join("/"))
    }
}

fn write_merged_entry(
    merged_root: &Path,
    dest_rel: &str,
    key: &str,
    source_file: Option<&Path>,
    bytes: Option<&[u8]>,
    written: &mut BTreeMap<String, String>,
    overridden: &mut usize,
) -> Result<(), StudioError> {
    if written.contains_key(key) {
        *overridden += 1;
    } else {
        written.insert(key.to_owned(), dest_rel.to_owned());
    }
    let target = merged_root.join(dest_rel);
    if let Some(parent) = target.parent() {
        std::fs::create_dir_all(parent)?;
    }
    if let Some(bytes) = bytes {
        std::fs::write(&target, bytes)?;
    } else if let Some(source) = source_file {
        std::fs::copy(source, &target)?;
    }
    Ok(())
}

/// Merge non-plugin assets from selected store mods (in listed order; later
/// mods win path conflicts) into a new store mod in `PATCHES`. Loose scripts,
/// facegen/mesh/texture assets and files inside FO4 BA2 archives are included;
/// BA2 archives are extracted to loose Data-relative files. Plugin files are
/// skipped (merge those separately with the Records tools).
pub fn merge_mod_assets(
    store: &modsmith_core::store::Store,
    name: &str,
    sources: &[String],
    enable_profile: Option<&str>,
    dry_run: bool,
) -> Result<AssetMergeReport, StudioError> {
    let trimmed_name = name.trim();
    if trimmed_name.is_empty() {
        return Err(StudioError::Invalid("merged mod name is empty".to_owned()));
    }
    if trimmed_name.chars().count() > 120 {
        return Err(StudioError::Invalid(
            "merged mod name is too long (max 120 characters)".to_owned(),
        ));
    }
    if sources.is_empty() {
        return Err(StudioError::Invalid(
            "select at least one source mod (--mod ID_OR_NAME)".to_owned(),
        ));
    }
    let all_mods = store
        .list_mods()
        .map_err(|error| StudioError::Invalid(error.to_string()))?;
    let mut records = Vec::new();
    for spec in sources {
        let spec_trimmed = spec.trim();
        let record = all_mods
            .iter()
            .find(|record| record.id.eq_ignore_ascii_case(spec_trimmed))
            .or_else(|| {
                all_mods
                    .iter()
                    .find(|record| record.name.eq_ignore_ascii_case(spec_trimmed))
            })
            .cloned()
            .ok_or_else(|| {
                StudioError::Invalid(format!("source mod '{spec}' not found in store"))
            })?;
        if records
            .iter()
            .any(|existing: &modsmith_core::store::ModRecord| existing.id == record.id)
        {
            return Err(StudioError::Invalid(format!(
                "source mod '{}' is listed more than once",
                record.id
            )));
        }
        records.push(record);
    }
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or(0);
    let temp_dir = store
        .tmp_dir()
        .join(format!("asset-merge-{}-{stamp}", std::process::id()));
    let merged_root = temp_dir.join("merged");
    let data_root = merged_root.join("Data");
    let result = (|| -> Result<AssetMergeReport, StudioError> {
        std::fs::create_dir_all(&data_root)?;
        let mut written: BTreeMap<String, String> = BTreeMap::new();
        let mut report = AssetMergeReport {
            name: trimmed_name.to_owned(),
            dry_run,
            sources: records
                .iter()
                .map(|record| format!("{} ({})", record.id, record.name))
                .collect(),
            ..Default::default()
        };
        for record in &records {
            let mod_root = store.mod_root(&record.id);
            for file in &record.files {
                let path_normalized = file
                    .path
                    .replace('\\', "/");
                let lower_path = path_normalized.to_ascii_lowercase();
                if lower_path.ends_with(".esp")
                    || lower_path.ends_with(".esm")
                    || lower_path.ends_with(".esl")
                {
                    report.skipped_plugin_files += 1;
                    continue;
                }
                let physical = file.source_path.as_deref().unwrap_or(&file.path);
                let source_path = mod_root.join(physical);
                if !source_path.is_file() {
                    report.warnings.push(format!(
                        "{}: missing file {}",
                        record.name,
                        source_path.display()
                    ));
                    continue;
                }
                if file.root.as_deref() == Some("game") {
                    report.skipped_game_root_files += 1;
                    report.warnings.push(format!(
                        "{}: skipped game-root file {} (asset merge covers Data assets)",
                        record.name, file.path
                    ));
                    continue;
                }
                let Some(rel) = normalized_merge_rel(&path_normalized) else {
                    report.warnings.push(format!(
                        "{}: skipped unsafe asset path {}",
                        record.name, file.path
                    ));
                    continue;
                };
                if lower_path.ends_with(".ba2") {
                    match Ba2Source::open(&source_path) {
                        Ok(source) => {
                            report.extracted_ba2_archives += 1;
                            let keys: Vec<ArchiveKey<'static>> = source
                                .archive
                                .keys()
                                .filter(|key| !key.name().to_str_lossy().is_empty())
                                .cloned()
                                .collect();
                            if keys.is_empty() {
                                report.warnings.push(format!(
                                    "{}: BA2 {} has no embedded filename table; copied archive file unchanged (may require its source plugin to load)",
                                    record.name, file.path
                                ));
                                let dest_rel = format!("Data/{rel}");
                                let key_lower = rel.to_ascii_lowercase();
                                write_merged_entry(
                                    &merged_root,
                                    &dest_rel,
                                    &key_lower,
                                    Some(&source_path),
                                    None,
                                    &mut written,
                                    &mut report.overridden_files,
                                )?;
                                report.copied_loose_files += 1;
                                continue;
                            }
                            for key in keys {
                                let raw_name = key.name().to_str_lossy().replace('\\', "/");
                                let Some(entry_rel) = normalized_merge_rel(&raw_name) else {
                                    report.warnings.push(format!(
                                        "{}: skipped unsafe BA2 path {}",
                                        record.name, raw_name
                                    ));
                                    continue;
                                };
                                let entry_lower = entry_rel.to_ascii_lowercase();
                                if entry_lower.ends_with(".esp")
                                    || entry_lower.ends_with(".esm")
                                    || entry_lower.ends_with(".esl")
                                {
                                    report.skipped_plugin_files += 1;
                                    continue;
                                }
                                let Some(bytes) = source.read_bytes(&entry_rel)? else {
                                    continue;
                                };
                                let dest_rel = format!("Data/{entry_rel}");
                                let key_lower = entry_lower.clone();
                                write_merged_entry(
                                    &merged_root,
                                    &dest_rel,
                                    &key_lower,
                                    None,
                                    Some(&bytes),
                                    &mut written,
                                    &mut report.overridden_files,
                                )?;
                                report.extracted_ba2_files += 1;
                            }
                        }
                        Err(error) => {
                            report.warnings.push(format!(
                                "{}: could not parse BA2 {} ({error}); copied archive file unchanged (may require its source plugin to load)",
                                record.name, file.path
                            ));
                            let dest_rel = format!("Data/{rel}");
                            let key = rel.to_ascii_lowercase();
                            write_merged_entry(
                                &merged_root,
                                &dest_rel,
                                &key,
                                Some(&source_path),
                                None,
                                &mut written,
                                &mut report.overridden_files,
                            )?;
                            report.copied_loose_files += 1;
                        }
                    }
                } else {
                    let dest_rel = format!("Data/{rel}");
                    let key = rel.to_ascii_lowercase();
                    write_merged_entry(
                        &merged_root,
                        &dest_rel,
                        &key,
                        Some(&source_path),
                        None,
                        &mut written,
                        &mut report.overridden_files,
                    )?;
                    report.copied_loose_files += 1;
                }
            }
        }
        report.output_files = written.len();
        if written.is_empty() {
            return Err(StudioError::Invalid(
                "selected mods contain no mergeable Data assets (only plugins or empty mods)".to_owned(),
            ));
        }
        if !dry_run {
            let zip_path = temp_dir.join("merged-assets.zip");
            let file = std::fs::File::create(&zip_path)?;
            let mut writer = zip::ZipWriter::new(file);
            let options = zip::write::SimpleFileOptions::default()
                .compression_method(zip::CompressionMethod::Deflated);
            for dest_rel in written.values() {
                writer
                    .start_file(dest_rel.as_str(), options)
                    .map_err(|error| StudioError::Io(format!("zip entry error: {error}")))?;
                let mut source = std::fs::File::open(merged_root.join(dest_rel))?;
                std::io::copy(&mut source, &mut writer)?;
            }
            writer
                .finish()
                .map_err(|error| StudioError::Io(format!("zip finish error: {error}")))?;
            let outcome = store
                .add_archive(&zip_path, Some(trimmed_name))
                .map_err(|error| StudioError::Invalid(error.to_string()))?;
            let record = store
                .set_category(&outcome.record.id, Some("PATCHES"))
                .map_err(|error| StudioError::Invalid(error.to_string()))?;
            report.mod_id = Some(record.id.clone());
            report.mod_name = Some(record.name.clone());
            if let Some(profile) = enable_profile {
                store
                    .enable_mod_last(profile, &record.id)
                    .map_err(|error| StudioError::Invalid(error.to_string()))?;
                report.enabled_in = Some(profile.to_owned());
            }
        }
        Ok(report)
    })();
    let _ = std::fs::remove_dir_all(&temp_dir);
    result
}

/// Resolve a relative path under `base` matching existing directory/file names
/// case-insensitively (exact match first), like Windows/Proton does.
fn resolve_ci(base: &Path, rel: &str) -> Option<PathBuf> {
    let mut current = base.to_path_buf();
    for component in rel.split('/').filter(|c| !c.is_empty() && *c != ".") {
        if !current.is_dir() {
            return None;
        }
        let entries = std::fs::read_dir(&current).ok()?;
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
        let chosen = exact.or(insensitive)?;
        current.push(chosen);
    }
    current.is_file().then_some(current)
}

/// Copy the texture files referenced by the NIF's shaders from `search_dirs`
/// into `dest_data_root`, preserving Data-relative paths. Missing files are
/// reported (common when the source mod packs assets in BA2 archives).
pub fn bundle_nif_textures(
    nif_path: &Path,
    dest_data_root: &Path,
    search_dirs: &[PathBuf],
    ba2_paths: &[PathBuf],
) -> Result<AssetBundleReport, StudioError> {
    let nif = NifFile::open(nif_path)?;
    let textures = nif.all_texture_paths()?;
    let ba2_sources: Vec<Ba2Source> = ba2_paths
        .iter()
        .map(|path| Ba2Source::open(path))
        .collect::<Result<_, _>>()?;
    let mut report = AssetBundleReport {
        referenced: textures.len(),
        ..Default::default()
    };
    for texture in textures {
        let normalized = texture.replace('\\', "/");
        let trimmed = normalized.trim_start_matches('/').to_owned();
        let rel = if trimmed.to_ascii_lowercase().starts_with("data/") {
            trimmed[5..].to_owned()
        } else {
            trimmed.clone()
        };
        if rel.is_empty() {
            continue;
        }
        if report
            .copied
            .iter()
            .any(|existing| existing.eq_ignore_ascii_case(&rel))
            || report
                .missing
                .iter()
                .any(|existing| existing.eq_ignore_ascii_case(&rel))
        {
            continue;
        }
        let found = search_dirs
            .iter()
            .find_map(|dir| resolve_ci(dir, &rel))
            .or_else(|| resolve_ci(dest_data_root, &rel));
        match found {
            Some(source) => {
                let dest = dest_data_root.join(&rel);
                if let Some(parent) = dest.parent() {
                    std::fs::create_dir_all(parent)?;
                }
                std::fs::copy(&source, &dest)?;
                report.copied.push(rel);
            }
            None => {
                let dest = dest_data_root.join(&rel);
                let mut extracted = false;
                for source in &ba2_sources {
                    if source.extract(&rel, &dest)? {
                        extracted = true;
                        break;
                    }
                }
                if extracted {
                    report.copied.push(rel.clone());
                    report.copied_from_ba2.push(rel);
                } else {
                    report.missing.push(rel);
                }
            }
        }
    }
    report.copied.sort();
    report.copied_from_ba2.sort();
    report.missing.sort();
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_paths_case_insensitively() {
        let tmp = std::env::temp_dir().join(format!("modsmith-assets-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(tmp.join("Textures/Actors")).unwrap();
        std::fs::write(tmp.join("Textures/Actors/Body.DDS"), b"dds").unwrap();
        let found = resolve_ci(&tmp, "textures/actors/body.dds").unwrap();
        assert!(found.is_file());
        assert!(resolve_ci(&tmp, "textures/missing.dds").is_none());
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn resolver_reads_loose_texture() {
        let tmp = std::env::temp_dir().join(format!("modsmith-resolver-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(tmp.join("Textures/Actors")).unwrap();
        std::fs::write(tmp.join("Textures/Actors/Body.DDS"), b"dds-bytes").unwrap();
        let resolver = AssetResolver::new(std::slice::from_ref(&tmp), &[]).unwrap();
        assert_eq!(
            resolver.read("textures\\actors\\body.dds").unwrap().as_deref(),
            Some(b"dds-bytes".as_slice())
        );
        assert!(resolver.read("textures/missing.dds").unwrap().is_none());
        let _ = std::fs::remove_dir_all(&tmp);
    }
}


#[cfg(test)]
mod merge_tests {
    use super::*;
    use ba2::fo4::{ArchiveOptions, Chunk, File};
    use modsmith_core::store::Store;

    fn make_zip(path: &Path, entries: &[(&str, &[u8])]) {
        let file = std::fs::File::create(path).unwrap();
        let mut writer = zip::ZipWriter::new(file);
        let options = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Deflated);
        for (name, bytes) in entries {
            writer.start_file(*name, options).unwrap();
            std::io::Write::write_all(&mut writer, bytes).unwrap();
        }
        writer.finish().unwrap();
    }

    #[test]
    fn merges_loose_assets_and_extracts_ba2_archives() {
        let root = tempfile::tempdir().unwrap();
        let store = Store::open(root.path().join("store")).unwrap();
        let src_dir = root.path().join("src");
        std::fs::create_dir_all(&src_dir).unwrap();
        let ba2_path = src_dir.join("TestMod - Main.ba2");
        let chunk = Chunk::from_decompressed(b"DDS-test-bytes");
        let file: File = [chunk].into_iter().collect();
        let key: ArchiveKey = b"textures/test/body_d.dds".as_slice().into();
        let archive: Archive = [(key, file)].into_iter().collect();
        let mut out = std::fs::File::create(&ba2_path).unwrap();
        let options = ArchiveOptions::builder().strings(true).build();
        archive.write(&mut out, &options).unwrap();
        drop(out);
        let ba2_bytes = std::fs::read(&ba2_path).unwrap();
        let zip_a = root.path().join("ModA.zip");
        make_zip(
            &zip_a,
            &[
                ("Data/Textures/shared.dds", b"A"),
                ("Data/Scripts/example.pex", b"pex-a"),
                ("Data/ModA.esp", b"plugin-should-be-skipped"),
                ("Data/TestMod - Main.ba2", &ba2_bytes),
            ],
        );
        let zip_b = root.path().join("ModB.zip");
        make_zip(
            &zip_b,
            &[
                ("Data/Textures/shared.dds", b"B"),
                ("Data/Meshes/unique.nif", b"nif-b"),
            ],
        );
        let mod_a = store
            .add_archive(&zip_a, Some("Mod A"))
            .unwrap()
            .record;
        let mod_b = store
            .add_archive(&zip_b, Some("Mod B"))
            .unwrap()
            .record;
        let report = merge_mod_assets(
            &store,
            "Merged Assets",
            &[mod_a.id.clone(), mod_b.id.clone()],
            None,
            false,
        )
        .unwrap();
        assert_eq!(report.extracted_ba2_archives, 1);
        assert_eq!(report.extracted_ba2_files, 1);
        assert_eq!(report.overridden_files, 1);
        assert_eq!(report.skipped_plugin_files, 1);
        let merged = store.load_mod(report.mod_id.as_deref().unwrap()).unwrap();
        let paths: Vec<&str> = merged.files.iter().map(|file| file.path.as_str()).collect();
        assert!(paths.iter().any(|path| path.ends_with("shared.dds")));
        assert!(paths.iter().any(|path| path.ends_with("example.pex")));
        assert!(paths.iter().any(|path| path.ends_with("unique.nif")));
        assert!(paths
            .iter()
            .any(|path| path.ends_with("textures/test/body_d.dds")));
        assert!(!paths.iter().any(|path| path.ends_with(".esp")));
        assert!(!paths.iter().any(|path| path.ends_with(".ba2")));
        let shared = merged
            .files
            .iter()
            .find(|file| file.path.ends_with("Textures/shared.dds") || file.path.ends_with("textures/shared.dds"))
            .unwrap();
        assert_eq!(
            std::fs::read(store.mod_root(&merged.id).join(&shared.path)).unwrap(),
            b"B"
        );
        let extracted = merged
            .files
            .iter()
            .find(|file| file.path.ends_with("textures/test/body_d.dds"))
            .unwrap();
        assert_eq!(
            std::fs::read(store.mod_root(&merged.id).join(&extracted.path)).unwrap(),
            b"DDS-test-bytes"
        );
        let before = store.list_mods().unwrap().len();
        let dry = merge_mod_assets(
            &store,
            "Dry Merged",
            &[mod_a.id, mod_b.id],
            None,
            true,
        )
        .unwrap();
        assert!(dry.mod_id.is_none());
        assert_eq!(store.list_mods().unwrap().len(), before);
    }
}

#[cfg(test)]
mod ba2_tests {
    use super::*;
    use ba2::fo4::{ArchiveOptions, Chunk, File};

    #[test]
    fn extracts_asset_from_generated_ba2() {
        let tmp = std::env::temp_dir().join(format!("modsmith-ba2-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp).unwrap();
        let ba2_path = tmp.join("test.ba2");
        let chunk = Chunk::from_decompressed(b"DDS-test-bytes");
        let file: File = [chunk].into_iter().collect();
        let key: ArchiveKey = b"textures/test/body_d.dds".as_slice().into();
        let archive: Archive = [(key, file)].into_iter().collect();
        let mut out = std::fs::File::create(&ba2_path).unwrap();
        let options = ArchiveOptions::builder().strings(true).build();
        archive.write(&mut out, &options).unwrap();
        drop(out);
        let dest = tmp.join("out/body_d.dds");
        let extracted = extract_asset_from_ba2(&ba2_path, "textures/test/body_d.dds", &dest).unwrap();
        assert!(extracted);
        assert_eq!(std::fs::read(&dest).unwrap(), b"DDS-test-bytes");
        let missing = extract_asset_from_ba2(&ba2_path, "textures/none.dds", &dest).unwrap();
        assert!(!missing);
        let _ = std::fs::remove_dir_all(&tmp);
    }
}
