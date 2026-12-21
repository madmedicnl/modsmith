use std::collections::{BTreeMap, BTreeSet};
use std::fs::File;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::Serialize;
use sha2::{Digest, Sha256};

use crate::collections::{
    CollectionFileLoadOrder, CollectionInfo, CollectionLoadOrderEntry, CollectionManifest,
    CollectionPlugin, CollectionState, save_collection_state, state_path,
};
use crate::config;
use crate::error::{Error, Result};
use crate::games;
use crate::ini::{self, IniApplied, IniTweakFile};
use crate::store::{
    ModFile, ModRecord, NexusRef, Store, canonical_game, plan_loose_mod_dir, validate_profile_name,
    write_json_atomic,
};

#[derive(Debug, Clone)]
pub struct ManagerImportOptions<'a> {
    pub game: Option<&'a str>,
    pub name: Option<&'a str>,
    pub source_profile: Option<&'a str>,
    pub overwrite: bool,
    pub dry_run: bool,
    pub include_disabled: bool,
    pub apply_ini_tweaks: bool,
    pub prefix_path: Option<&'a Path>,
    /// Override the staging / mod directory for Vortex imports.
    pub staging: Option<&'a Path>,
}

impl Default for ManagerImportOptions<'_> {
    fn default() -> Self {
        Self {
            game: None,
            name: None,
            source_profile: None,
            overwrite: false,
            dry_run: false,
            include_disabled: true,
            apply_ini_tweaks: true,
            prefix_path: None,
            staging: None,
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct ManagerImportReport {
    /// `mo2` or `vortex`.
    pub source: String,
    pub profile: String,
    pub game: String,
    pub source_profile: String,
    pub dry_run: bool,
    pub profile_replaced: bool,
    pub mods_total: usize,
    pub mods_enabled: usize,
    pub mods_imported: usize,
    pub mods_reused: usize,
    pub mods_overwritten: usize,
    pub mods_skipped_missing: usize,
    pub mods_skipped_disabled: usize,
    pub files: usize,
    pub bytes: u64,
    pub plugins_ordered: usize,
    pub plugins_enabled: usize,
    #[serde(default)]
    pub categories_assigned: usize,
    #[serde(default)]
    pub categories_uncategorized: usize,
    #[serde(default)]
    pub category_aliases: Vec<CategoryAliasUsage>,
    #[serde(default)]
    pub category_assignments: Vec<CategoryAssignment>,
    #[serde(default)]
    pub file_load_orders: Vec<String>,
    #[serde(default)]
    pub ini_tweaks_applied: Vec<IniApplied>,
    #[serde(default)]
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct CategoryAssignment {
    pub mod_name: String,
    pub category: String,
    pub matched_by: String,
    pub alias: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct CategoryAliasUsage {
    /// `nexus`, `mo2`, `vortex` or `unmapped`.
    pub source: String,
    pub alias: String,
    pub target: String,
    pub mods: usize,
    #[serde(default)]
    pub examples: Vec<String>,
}

struct ManagerModInput {
    source_dir: PathBuf,
    name: String,
    nexus: Option<NexusRef>,
    source_label: String,
    category: Option<String>,
    nexus_category: Option<String>,
    category_source: String,
    category_alias: String,
}

struct ImportPlanData {
    source: &'static str,
    source_profile: String,
    game: &'static str,
    target_name: String,
    candidates: Vec<ManagerModInput>,
    /// Indices into `candidates` in ModSmith low→high deploy order.
    enabled_order: Vec<usize>,
    plugins: Vec<CollectionPlugin>,
    file_load_orders: Vec<CollectionFileLoadOrder>,
    derive_cp2077_archive_order: bool,
    ini_tweaks: Vec<IniTweakFile>,
    warnings: Vec<String>,
    mods_skipped_missing: usize,
}

struct PreparedMod {
    input: ManagerModInput,
    plan: Vec<crate::store::LooseModFilePlan>,
}

fn nonce() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0)
}

fn sanitize_profile_name(raw: &str, fallback: &str) -> (String, bool) {
    let mut cleaned = String::new();
    for ch in raw.trim().chars() {
        if ch.is_ascii_alphanumeric() || matches!(ch, '-' | '_' | '.') {
            cleaned.push(ch);
        } else if !cleaned.ends_with('_') {
            cleaned.push('_');
        }
    }
    let cleaned = cleaned.trim_matches('_').to_owned();
    let mut name = if cleaned.is_empty() {
        fallback.to_owned()
    } else {
        cleaned
    };
    if name.len() > 64 {
        name.truncate(64);
    }
    let changed = name != raw.trim();
    (name, changed)
}

fn canonical_nexus_domain(game: &str) -> &'static str {
    games::nexus_domain(game).unwrap_or("")
}

fn file_files_intact(store: &Store, record: &ModRecord) -> bool {
    for file in &record.files {
        let relative = file.source_path.as_deref().unwrap_or(&file.path);
        let path = store.mod_content_path(&record.id, relative);
        match std::fs::metadata(&path) {
            Ok(meta) if meta.is_file() && meta.len() == file.size => {}
            _ => return false,
        }
    }
    true
}

fn sha256_hex_from_digest(digest: &[u8]) -> String {
    let mut out = String::with_capacity(digest.len() * 2);
    for byte in digest {
        use std::fmt::Write as _;
        let _ = write!(out, "{byte:02x}");
    }
    out
}

fn copy_file_hashed(source: &Path, dest: &Path) -> Result<(String, u64)> {
    if let Some(parent) = dest.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let mut input = File::open(source)?;
    let mut output = File::create(dest)?;
    let mut hasher = Sha256::new();
    let mut buffer = [0u8; 64 * 1024];
    let mut copied = 0u64;
    loop {
        let read = input.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
        output.write_all(&buffer[..read])?;
        copied += read as u64;
    }
    output.flush()?;
    let digest = hasher.finalize();
    Ok((sha256_hex_from_digest(&digest), copied))
}

fn content_id(name: &str, files: &[ModFile]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(name.as_bytes());
    hasher.update([0]);
    let mut sorted: Vec<(&str, &str)> = files
        .iter()
        .map(|file| {
            (
                file.source_path.as_deref().unwrap_or(&file.path),
                file.sha256.as_str(),
            )
        })
        .collect();
    sorted.sort();
    for (physical, sha) in sorted {
        hasher.update(physical.as_bytes());
        hasher.update([0]);
        hasher.update(sha.as_bytes());
        hasher.update(b"\n");
    }
    let digest = hasher.finalize();
    sha256_hex_from_digest(&digest)
}

fn prepare_candidates(
    game: &str,
    candidates: Vec<ManagerModInput>,
    warnings: &mut Vec<String>,
) -> Result<Vec<Option<PreparedMod>>> {
    let mut prepared = Vec::with_capacity(candidates.len());
    for input in candidates {
        if !input.source_dir.is_dir() {
            warnings.push(format!(
                "mod '{}': directory not found: {}",
                input.name,
                input.source_dir.display()
            ));
            prepared.push(None);
            continue;
        }
        let plan = plan_loose_mod_dir(&input.source_dir, game)?;
        if plan.is_empty() {
            warnings.push(format!(
                "mod '{}' has no importable files (only metadata/docs); skipped",
                input.name
            ));
            prepared.push(None);
            continue;
        }
        prepared.push(Some(PreparedMod { input, plan }));
    }
    Ok(prepared)
}

fn apply_ini_tweaks_for_import(
    state: Option<&CollectionState>,
    options: &ManagerImportOptions<'_>,
    report: &mut ManagerImportReport,
) -> Result<()> {
    let Some(state) = state else {
        return Ok(());
    };
    if !matches!(report.game.as_str(), "fo4" | "cp2077" | "starfield")
        || state.ini_tweaks.is_empty()
    {
        return Ok(());
    }
    if !options.apply_ini_tweaks {
        report.warnings.push(
            "INI tweaks are stored in collection state but not applied (--skip-ini-tweaks)".to_owned(),
        );
        return Ok(());
    }
    if report.game == "fo4" {
        let prefix = match options.prefix_path {
            Some(path) => Some(path.to_path_buf()),
            None => games::detect_fo4(None)?.and_then(|install| install.prefix_dir.map(PathBuf::from)),
        };
        match prefix {
            Some(prefix) => {
                let ini_dir = games::fo4_documents_dir(&prefix);
                report.ini_tweaks_applied = ini::apply_tweaks(&ini_dir, &state.ini_tweaks, false)?;
            }
            None => report.warnings.push(
                "INI tweaks were stored in collection state but not applied: no Fallout 4 Proton prefix detected (pass --prefix-path or configure it in Settings)"
                    .to_owned(),
            ),
        }
        return Ok(());
    }
    if report.game == "cp2077" {
        match games::detect_cp2077(None)? {
            Some(install) => {
                let (applied, tweak_warnings) = ini::apply_cp2077_tweaks(
                    std::path::Path::new(&install.data_dir),
                    &state.ini_tweaks,
                    false,
                )?;
                report.ini_tweaks_applied = applied;
                report.warnings.extend(tweak_warnings);
            }
            None => report.warnings.push(
                "INI tweaks were stored in collection state but not applied: no Cyberpunk 2077 install detected"
                    .to_owned(),
            ),
        }
        return Ok(());
    }
    let prefix = match options.prefix_path {
        Some(path) => Some(path.to_path_buf()),
        None => games::detect_starfield(None)?
            .and_then(|install| install.prefix_dir.map(PathBuf::from)),
    };
    match prefix {
        Some(prefix) => {
            let ini_dir = games::starfield_documents_dir(&prefix);
            report.ini_tweaks_applied = ini::apply_tweaks(&ini_dir, &state.ini_tweaks, false)?;
        }
        None => report.warnings.push(
            "INI tweaks were stored in collection state but not applied: no Starfield Proton prefix detected (pass --prefix-path or configure it in Settings)"
                .to_owned(),
        ),
    }
    Ok(())
}

fn finalize_import(
    store: &Store,
    mut data: ImportPlanData,
    options: &ManagerImportOptions<'_>,
) -> Result<ManagerImportReport> {
    let target_name = data.target_name.clone();
    validate_profile_name(&target_name)?;
    let profile_exists = store
        .profiles_dir()
        .join(format!("{target_name}.json"))
        .exists();
    if profile_exists && !options.overwrite && !options.dry_run {
        return Err(Error::Conflict(format!(
            "profile '{target_name}' already exists; pass --yes to overwrite it"
        )));
    }
    let mut warnings = std::mem::take(&mut data.warnings);
    if profile_exists && !options.overwrite && options.dry_run {
        warnings.push(format!(
            "profile '{target_name}' exists; importing would require --yes"
        ));
    }
    let prepared = prepare_candidates(data.game, data.candidates, &mut warnings)?;
    let mods_total = prepared.iter().filter(|item| item.is_some()).count();
    let mut enabled_count = 0usize;
    for index in &data.enabled_order {
        if prepared.get(*index).is_some_and(|item| item.is_some()) {
            enabled_count += 1;
        }
    }
    let files_count: usize = prepared
        .iter()
        .flatten()
        .map(|item| item.plan.len())
        .sum();
    let bytes_total: u64 = prepared
        .iter()
        .flatten()
        .flat_map(|item| item.plan.iter())
        .map(|file| file.size)
        .sum();
    let mut category_assignments: Vec<CategoryAssignment> = Vec::new();
    let mut alias_counts: BTreeMap<(String, String, String), (usize, Vec<String>)> = BTreeMap::new();
    let mut categories_assigned = 0usize;
    let mut categories_uncategorized = 0usize;
    for item in prepared.iter().flatten() {
        let category = item
            .input
            .category
            .clone()
            .unwrap_or_else(|| crate::loadorder::UNCATEGORIZED.to_owned());
        if item.input.category.is_some() {
            categories_assigned += 1;
        } else {
            categories_uncategorized += 1;
        }
        category_assignments.push(CategoryAssignment {
            mod_name: item.input.name.clone(),
            category: category.clone(),
            matched_by: item.input.category_source.clone(),
            alias: item.input.category_alias.clone(),
        });
        let key = (
            item.input.category_source.clone(),
            item.input.category_alias.clone(),
            category,
        );
        let entry = alias_counts.entry(key).or_insert_with(|| (0, Vec::new()));
        entry.0 += 1;
        if entry.1.len() < 4 {
            entry.1.push(item.input.name.clone());
        }
    }
    let mut category_aliases: Vec<CategoryAliasUsage> = alias_counts
        .into_iter()
        .map(|((source, alias, target), (mods, examples))| CategoryAliasUsage {
            source,
            alias,
            target,
            mods,
            examples,
        })
        .collect();
    category_aliases.sort_by(|a, b| {
        crate::loadorder::category_rank(Some(&a.target))
            .cmp(&crate::loadorder::category_rank(Some(&b.target)))
            .then_with(|| a.source.cmp(&b.source))
            .then_with(|| a.alias.to_ascii_lowercase().cmp(&b.alias.to_ascii_lowercase()))
    });

    let mut file_load_orders = std::mem::take(&mut data.file_load_orders);
    if data.game == "cp2077"
        && data.derive_cp2077_archive_order
        && file_load_orders.is_empty()
    {
        let mut entries: Vec<CollectionLoadOrderEntry> = Vec::new();
        let mut seen: BTreeSet<String> = BTreeSet::new();
        for index in data.enabled_order.iter().rev() {
            let Some(Some(item)) = prepared.get(*index) else {
                continue;
            };
            let mut archives: Vec<String> = item
                .plan
                .iter()
                .filter_map(|file| {
                    let target = file.path.replace('\\', "/");
                    let lower = target.to_ascii_lowercase();
                    let rest = lower.strip_prefix("archive/pc/mod/")?;
                    if rest.contains('/') {
                        return None;
                    }
                    let name = target.rsplit('/').next().unwrap_or(&target);
                    name.to_ascii_lowercase()
                        .ends_with(".archive")
                        .then(|| name.to_owned())
                })
                .collect();
            archives.sort();
            for archive in archives {
                if seen.insert(archive.to_ascii_lowercase()) {
                    entries.push(CollectionLoadOrderEntry {
                        id: archive.clone(),
                        name: archive,
                        enabled: true,
                        mod_id: None,
                        redmod_path: None,
                    });
                }
            }
        }
        if !entries.is_empty() {
            file_load_orders.push(CollectionFileLoadOrder {
                id: "cyberpunk2077-archive".to_owned(),
                entries,
            });
        }
    }

    let mut report = ManagerImportReport {
        source: data.source.to_owned(),
        profile: target_name.clone(),
        game: data.game.to_owned(),
        source_profile: data.source_profile.clone(),
        dry_run: options.dry_run,
        profile_replaced: profile_exists,
        mods_total,
        mods_enabled: enabled_count,
        mods_imported: 0,
        mods_reused: 0,
        mods_overwritten: 0,
        mods_skipped_missing: data.mods_skipped_missing,
        mods_skipped_disabled: 0,
        files: files_count,
        bytes: bytes_total,
        plugins_ordered: data.plugins.len(),
        plugins_enabled: data.plugins.iter().filter(|plugin| plugin.enabled).count(),
        categories_assigned,
        categories_uncategorized,
        category_aliases,
        category_assignments,
        file_load_orders: file_load_orders.iter().map(|order| order.id.clone()).collect(),
        ini_tweaks_applied: Vec::new(),
        warnings,
    };

    if options.dry_run {
        report.mods_imported = mods_total;
        return Ok(report);
    }

    // Commit mods: copy into a temp directory, hash while copying, derive a
    // deterministic id (name + content), then move into the store.
    let temp_base = store
        .tmp_dir()
        .join(format!("migrate-{}-{}", std::process::id(), nonce()));
    let _ = std::fs::remove_dir_all(&temp_base);
    std::fs::create_dir_all(&temp_base)?;
    let result = (|| -> Result<Vec<Option<String>>> {
        let mut mod_ids: Vec<Option<String>> = vec![None; prepared.len()];
        for (index, prepared_mod) in prepared.into_iter().enumerate() {
            let Some(prepared_mod) = prepared_mod else {
                continue;
            };
            let mod_temp = temp_base.join(index.to_string());
            let temp_root = mod_temp.join("root");
            std::fs::create_dir_all(&temp_root)?;
            let mut files: Vec<ModFile> = Vec::with_capacity(prepared_mod.plan.len());
            for file in &prepared_mod.plan {
                let dest = temp_root.join(&file.physical);
                let (sha256, size) = copy_file_hashed(&file.source, &dest)?;
                files.push(ModFile {
                    path: file.path.clone(),
                    source_path: file.source_path.clone(),
                    root: file.root.clone(),
                    sha256,
                    size,
                });
            }
            files.sort_by(|a, b| a.path.cmp(&b.path));
            let archive_sha256 = content_id(&prepared_mod.input.name, &files);
            let id = archive_sha256[..16].to_owned();
            let record = ModRecord {
                id: id.clone(),
                name: prepared_mod.input.name.clone(),
                source: prepared_mod.input.source_label.clone(),
                archive_sha256,
                archive_size: files.iter().map(|f| f.size).sum(),
                added_at: config::now_unix(),
                files,
                nexus: prepared_mod.input.nexus.clone(),
                fomod: None,
                category: prepared_mod.input.category.clone(),
                deploy_root: None,
                game: Some(data.game.to_owned()),
                nexus_category: prepared_mod.input.nexus_category.clone(),
                data_root: Some(String::new()),
            };
            let target_dir = store.mods_dir().join(&id);
            let existing = store.load_mod(&id).ok();
            match existing {
                Some(existing) if existing.archive_sha256 == record.archive_sha256
                    && existing.name == record.name
                    && file_files_intact(store, &existing) =>
                {
                    let mut updated = existing;
                    let mut metadata_changed = false;
                    if record.category.is_some() && updated.category != record.category {
                        updated.category = record.category.clone();
                        metadata_changed = true;
                    }
                    if record.nexus_category.is_some()
                        && updated.nexus_category != record.nexus_category
                    {
                        updated.nexus_category = record.nexus_category.clone();
                        metadata_changed = true;
                    }
                    if metadata_changed {
                        write_json_atomic(
                            &store.mods_dir().join(&id).join("meta.json"),
                            &updated,
                        )?;
                    }
                    report.mods_reused += 1;
                    mod_ids[index] = Some(id);
                    let _ = std::fs::remove_dir_all(&mod_temp);
                }
                Some(_) => {
                    if !options.overwrite {
                        return Err(Error::Conflict(format!(
                            "mod '{}' ({id}) already exists in the store with different files/metadata; pass --yes to overwrite",
                            record.name
                        )));
                    }
                    if target_dir.exists() {
                        std::fs::remove_dir_all(&target_dir)?;
                    }
                    std::fs::create_dir_all(&target_dir)?;
                    if std::fs::rename(&temp_root, target_dir.join("root")).is_err() {
                        copy_tree(&temp_root, &target_dir.join("root"))?;
                    }
                    write_json_atomic(
                        &store.mods_dir().join(&id).join("meta.json"),
                        &record,
                    )?;
                    report.mods_overwritten += 1;
                    mod_ids[index] = Some(id);
                }
                None => {
                    std::fs::create_dir_all(&target_dir)?;
                    if std::fs::rename(&temp_root, target_dir.join("root")).is_err() {
                        copy_tree(&temp_root, &target_dir.join("root"))?;
                    }
                    write_json_atomic(
                        &store.mods_dir().join(&id).join("meta.json"),
                        &record,
                    )?;
                    report.mods_imported += 1;
                    mod_ids[index] = Some(id);
                }
            }
            let _ = std::fs::remove_dir_all(&mod_temp);
        }
        let profile_mods: Vec<String> = data
            .enabled_order
            .iter()
            .filter_map(|index| mod_ids.get(*index).cloned().flatten())
            .collect();
        report.mods_enabled = profile_mods.len();
        let profile = crate::store::Profile {
            name: target_name.clone(),
            game: data.game.to_owned(),
            mods: profile_mods,
            created_at: config::now_unix(),
            settings: None,
        };
        store.save_profile(&profile)?;

        let has_collection_state = !data.plugins.is_empty()
            || !file_load_orders.is_empty()
            || !data.ini_tweaks.is_empty();
        let mut collection_state = if has_collection_state {
            let title = match data.source {
                "mo2" => format!("MO2 profile import: {}", data.source_profile),
                _ => format!("Vortex profile import: {}", data.source_profile),
            };
            let manifest = CollectionManifest {
                info: CollectionInfo {
                    name: title.clone(),
                    domain_name: canonical_nexus_domain(data.game).to_owned(),
                    ..Default::default()
                },
                plugins: data.plugins.clone(),
                ..Default::default()
            };
            Some(CollectionState {
                profile: target_name.clone(),
                game: data.game.to_owned(),
                domain: canonical_nexus_domain(data.game).to_owned(),
                slug: format!("{}-import", data.source),
                name: title,
                revision: 0,
                revision_id: 0,
                collection_id: 0,
                installed_at: config::now_unix(),
                manifest,
                ini_tweaks: data.ini_tweaks.clone(),
                mod_rule_warnings: Vec::new(),
                mod_rule_conflicts: Vec::new(),
                plugin_rule_warnings: Vec::new(),
                mod_order_edges: Vec::new(),
                file_load_orders,
                load_order_warnings: Vec::new(),
                collection_tools: Vec::new(),
            })
        } else {
            None
        };
        let collection_path = state_path(store, &target_name);
        if let Some(state) = collection_state.as_mut() {
            save_collection_state(store, state)?;
        } else if options.overwrite && collection_path.exists() {
            std::fs::remove_file(&collection_path)?;
        }
        apply_ini_tweaks_for_import(collection_state.as_ref(), options, &mut report)?;
        Ok(mod_ids)
    })();
    let _ = std::fs::remove_dir_all(&temp_base);
    result?;
    Ok(report)
}

fn copy_tree(from: &Path, to: &Path) -> Result<()> {
    std::fs::create_dir_all(to)?;
    for entry in std::fs::read_dir(from)? {
        let entry = entry?;
        let dest = to.join(entry.file_name());
        if entry.file_type()?.is_dir() {
            copy_tree(&entry.path(), &dest)?;
        } else if entry.file_type()?.is_file() {
            if let Some(parent) = dest.parent() {
                std::fs::create_dir_all(parent)?;
            }
            std::fs::copy(entry.path(), &dest)?;
        }
    }
    Ok(())
}

fn read_ini_lines(path: &Path) -> Result<Vec<String>> {
    let text = std::fs::read_to_string(path)?;
    Ok(text
        .trim_start_matches('\u{feff}')
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with('#') && !line.starts_with(';'))
        .map(str::to_owned)
        .collect())
}

fn parse_mo2_plugins(
    profile_dir: &Path,
) -> Result<(Vec<CollectionPlugin>, Vec<String>)> {
    let mut warnings = Vec::new();
    let loadorder_path = find_entry_ci(profile_dir, "loadorder.txt");
    let plugins_path = find_entry_ci(profile_dir, "plugins.txt");
    let mut order: Vec<String> = Vec::new();
    if let Some(path) = &loadorder_path {
        order = read_ini_lines(path)?;
    }
    let mut enabled: BTreeMap<String, bool> = BTreeMap::new();
    let mut plugins_order: Vec<String> = Vec::new();
    if let Some(path) = &plugins_path {
        for line in read_ini_lines(path)? {
            let (name, is_enabled) = match line.strip_prefix('*') {
                Some(rest) => (rest.trim().to_owned(), true),
                None => (line.trim().to_owned(), false),
            };
            if name.is_empty() {
                continue;
            }
            enabled.insert(name.to_ascii_lowercase(), is_enabled);
            if !plugins_order.iter().any(|existing| existing.eq_ignore_ascii_case(&name)) {
                plugins_order.push(name);
            }
        }
    } else if !order.is_empty() {
        warnings.push("MO2 plugins.txt not found; loadorder.txt entries imported as enabled".to_owned());
    }
    let mut result: Vec<CollectionPlugin> = Vec::new();
    let mut seen: BTreeSet<String> = BTreeSet::new();
    for name in order {
        let lower = name.to_ascii_lowercase();
        if seen.insert(lower.clone()) {
            result.push(CollectionPlugin {
                enabled: enabled.get(&lower).copied().unwrap_or(true),
                name,
            });
        }
    }
    for name in plugins_order {
        let lower = name.to_ascii_lowercase();
        if seen.insert(lower.clone()) {
            result.push(CollectionPlugin {
                enabled: enabled.get(&lower).copied().unwrap_or(true),
                name,
            });
        }
    }
    Ok((result, warnings))
}

fn find_entry_ci(dir: &Path, name: &str) -> Option<PathBuf> {
    let direct = dir.join(name);
    if direct.is_file() {
        return Some(direct);
    }
    let entries = std::fs::read_dir(dir).ok()?;
    for entry in entries.flatten() {
        if entry
            .file_name()
            .to_str()
            .is_some_and(|candidate| candidate.eq_ignore_ascii_case(name))
            && entry.path().is_file()
        {
            return Some(entry.path());
        }
    }
    None
}

fn find_dir_ci(dir: &Path, name: &str) -> Option<PathBuf> {
    let direct = dir.join(name);
    if direct.is_dir() {
        return Some(direct);
    }
    let entries = std::fs::read_dir(dir).ok()?;
    for entry in entries.flatten() {
        if entry
            .file_name()
            .to_str()
            .is_some_and(|candidate| candidate.eq_ignore_ascii_case(name))
            && entry.path().is_dir()
        {
            return Some(entry.path());
        }
    }
    None
}

fn mo2_ini_tweaks(profile_dir: &Path, profile_name: &str) -> Vec<IniTweakFile> {
    let mut tweaks = Vec::new();
    for (file_name, target) in [
        ("fallout4.ini", "Fallout4.ini"),
        ("fallout4prefs.ini", "Fallout4Prefs.ini"),
        ("fallout4custom.ini", "Fallout4Custom.ini"),
    ] {
        let Some(path) = find_entry_ci(profile_dir, file_name) else {
            continue;
        };
        let Ok(content) = std::fs::read_to_string(&path) else {
            continue;
        };
        if content.trim().is_empty() {
            continue;
        }
        tweaks.push(IniTweakFile {
            name: format!("MO2 profile {profile_name} ({target})"),
            target_file: target.to_owned(),
            content,
        });
    }
    tweaks
}

fn detect_mo2_game(instance: &Path, profile_dir: &Path, mods_dir: &Path) -> &'static str {
    let lower = instance.to_string_lossy().to_ascii_lowercase();
    if lower.contains("cyberpunk") {
        return "cp2077";
    }
    if lower.contains("starfield") {
        return "starfield";
    }
    if lower.contains("fallout") {
        return "fo4";
    }
    if let Some(plugins) = find_entry_ci(profile_dir, "plugins.txt")
        && std::fs::read_to_string(plugins)
            .map(|text| text.to_ascii_lowercase().contains("fallout4.esm"))
            .unwrap_or(false)
    {
        return "fo4";
    }
    if let Ok(entries) = std::fs::read_dir(mods_dir) {
        for entry in entries.flatten().take(16) {
            if let Some(meta) = find_entry_ci(&entry.path(), "meta.ini")
                && let Ok(text) = std::fs::read_to_string(meta)
            {
                let lower = text.to_ascii_lowercase();
                if lower.contains("gamename=cyberpunk") {
                    return "cp2077";
                }
                if lower.contains("gamename=starfield") {
                    return "starfield";
                }
                if lower.contains("gamename=fallout") {
                    return "fo4";
                }
            }
        }
    }
    "fo4"
}

/// Import a complete MO2 profile (`<instance>/mods` + `<instance>/profiles/<name>`)
/// into a ModSmith store/profile. Enabled/disabled state, MO2 mod priority
/// order, plugin load order/enabled flags and FO4 profile INI files are
/// restored; disabled mods can be copied into the store with `include_disabled`.
pub fn import_mo2_profile(
    store: &Store,
    instance_path: &Path,
    options: &ManagerImportOptions<'_>,
) -> Result<ManagerImportReport> {
    let instance = if instance_path.is_absolute() {
        instance_path.to_path_buf()
    } else {
        std::env::current_dir()?.join(instance_path)
    };
    if !instance.is_dir() {
        return Err(Error::NotFound(format!(
            "MO2 path not found: {}",
            instance_path.display()
        )));
    }
    let (instance_root, profile_dir, discovered_profile_name) =
        if instance.join("profiles").is_dir() && instance.join("mods").is_dir() {
            let profiles_dir = instance.join("profiles");
            let requested = options.source_profile.unwrap_or("Default");
            let profile_dir = find_dir_ci(&profiles_dir, requested).ok_or_else(|| {
                Error::NotFound(format!(
                    "MO2 profile '{requested}' not found under {} (available: {})",
                    profiles_dir.display(),
                    list_dir_names(&profiles_dir)
                ))
            })?;
            let name = profile_dir
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or(requested)
                .to_owned();
            (instance.clone(), profile_dir, name)
        } else if instance.join("modlist.txt").is_file() {
            // A profile directory was passed directly (…/profiles/<name>)
            let profile_dir = instance.clone();
            let profiles_dir = profile_dir.parent().ok_or_else(|| {
                Error::Invalid("cannot determine MO2 instance from profile directory".to_owned())
            })?;
            let instance_root = profiles_dir.parent().ok_or_else(|| {
                Error::Invalid("cannot determine MO2 instance from profile directory".to_owned())
            })?;
            if !instance_root.join("mods").is_dir() {
                return Err(Error::Invalid(format!(
                    "MO2 instance mods directory not found near {}",
                    profile_dir.display()
                )));
            }
            let name = profile_dir
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("Default")
                .to_owned();
            (instance_root.to_path_buf(), profile_dir, name)
        } else {
            return Err(Error::Invalid(format!(
                "not an MO2 instance (expected mods/ and profiles/) or profile directory (modlist.txt): {}",
                instance.display()
            )));
        };
    let mods_dir = instance_root.join("mods");
    let category_maps = load_mo2_category_maps(&instance_root);
    let game = match options.game {
        Some(raw) => canonical_game(raw).ok_or_else(|| {
            Error::Invalid(format!("unknown game '{raw}' (known: fo4, cp2077, starfield)"))
        })?,
        None => detect_mo2_game(&instance_root, &profile_dir, &mods_dir),
    };
    let (target_name, renamed) = match options.name {
        Some(raw) => {
            validate_profile_name(raw.trim())?;
            (raw.trim().to_owned(), false)
        }
        None => sanitize_profile_name(&discovered_profile_name, "mo2-import"),
    };
    let mut warnings: Vec<String> = Vec::new();
    if renamed {
        warnings.push(format!(
            "MO2 profile name '{}' sanitised to '{}' for ModSmith",
            discovered_profile_name, target_name
        ));
    }
    let modlist_path = find_entry_ci(&profile_dir, "modlist.txt").ok_or_else(|| {
        Error::NotFound(format!(
            "MO2 modlist.txt not found in {}",
            profile_dir.display()
        ))
    })?;
    let mut available_mods: BTreeMap<String, PathBuf> = BTreeMap::new();
    let mut available_lower: BTreeMap<String, String> = BTreeMap::new();
    for entry in std::fs::read_dir(&mods_dir)? {
        let entry = entry?;
        if !entry.file_type()?.is_dir() {
            continue;
        }
        let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
            continue;
        };
        available_lower.insert(name.to_ascii_lowercase(), name.clone());
        available_mods.insert(name, entry.path());
    }
    let mut candidates: Vec<ManagerModInput> = Vec::new();
    let mut enabled_top_to_bottom: Vec<usize> = Vec::new();
    let mut disabled_indices: Vec<usize> = Vec::new();
    let mut skipped_missing = 0usize;
    let mut skipped_unmanaged = 0usize;
    let mut missing_named: Vec<String> = Vec::new();
    for line in read_ini_lines(&modlist_path)? {
        let Some(sign) = line.chars().next() else {
            continue;
        };
        if !matches!(sign, '+' | '-' | '*') {
            continue;
        }
        let raw_name = line[1..].trim();
        if raw_name.is_empty() {
            continue;
        }
        let lower = raw_name.to_ascii_lowercase();
        if lower.starts_with("unmanaged:")
            || lower.starts_with("creation club:")
            || lower.starts_with("dlc:")
        {
            skipped_unmanaged += 1;
            continue;
        }
        let actual_name = if available_mods.contains_key(raw_name) {
            raw_name.to_owned()
        } else if let Some(actual) = available_lower.get(&lower) {
            actual.clone()
        } else {
            skipped_missing += 1;
            if missing_named.len() < 12 {
                missing_named.push(raw_name.to_owned());
            }
            continue;
        };
        let enabled = sign == '+';
        let mod_dir = available_mods[&actual_name].clone();
        let meta = read_mo2_meta(&mod_dir, game, &category_maps);
        let (category, category_source, category_alias) = resolve_category_hint(
            meta.nexus_category_name.as_deref(),
            &meta.mo2_category_names,
            game,
        );
        let index = candidates.len();
        candidates.push(ManagerModInput {
            source_dir: mod_dir.clone(),
            name: actual_name,
            nexus: meta.nexus,
            source_label: format!("mo2:{}", mod_dir.display()),
            category,
            nexus_category: meta.nexus_category_name,
            category_source,
            category_alias,
        });
        if enabled {
            enabled_top_to_bottom.push(index);
        } else {
            disabled_indices.push(index);
        }
    }
    if skipped_unmanaged > 0 {
        warnings.push(format!(
            "skipped {skipped_unmanaged} MO2 unmanaged/Creation Club/DLC entries (not mod folders)"
        ));
    }
    if skipped_missing > 0 {
        let sample = if missing_named.is_empty() {
            String::new()
        } else {
            format!(": {}", missing_named.join(", "))
        };
        warnings.push(format!(
            "{skipped_missing} MO2 modlist entr{} missing from mods/{sample}",
            if skipped_missing == 1 { "y" } else { "ies" }
        ));
    }
    if !options.include_disabled && !disabled_indices.is_empty() {
        // Keep disabled_count for report but drop them from import candidates by
        // removing them from the profile-independent candidate list.
        let skip_set: BTreeSet<usize> = disabled_indices.iter().copied().collect();
        let mut remap: Vec<Option<usize>> = vec![None; candidates.len()];
        let mut kept: Vec<ManagerModInput> = Vec::new();
        for (old_index, candidate) in candidates.into_iter().enumerate() {
            if skip_set.contains(&old_index) {
                continue;
            }
            remap[old_index] = Some(kept.len());
            kept.push(candidate);
        }
        candidates = kept;
        enabled_top_to_bottom = enabled_top_to_bottom
            .into_iter()
            .filter_map(|old| remap[old])
            .collect();
    }
    // MO2 modlist top = highest priority; ModSmith profile.mods is low→high
    // (last enabled wins), so reverse the enabled order.
    let mut enabled_order = enabled_top_to_bottom;
    enabled_order.reverse();
    let (plugins, plugin_warnings) = if game == "fo4" {
        parse_mo2_plugins(&profile_dir)?
    } else {
        (Vec::new(), Vec::new())
    };
    warnings.extend(plugin_warnings);
    let ini_tweaks = if game == "fo4" {
        mo2_ini_tweaks(&profile_dir, &discovered_profile_name)
    } else {
        Vec::new()
    };
    let data = ImportPlanData {
        source: "mo2",
        source_profile: discovered_profile_name,
        game,
        target_name,
        candidates,
        enabled_order,
        plugins,
        file_load_orders: Vec::new(),
        derive_cp2077_archive_order: game == "cp2077",
        ini_tweaks,
        warnings,
        mods_skipped_missing: skipped_missing,
    };
    let mut report = finalize_import(store, data, options)?;
    if !options.include_disabled && !disabled_indices.is_empty() {
        report.mods_skipped_disabled = disabled_indices.len();
    }
    Ok(report)
}

fn list_dir_names(dir: &Path) -> String {
    match std::fs::read_dir(dir) {
        Ok(entries) => {
            let mut names: Vec<String> = entries
                .flatten()
                .filter(|entry| entry.path().is_dir())
                .map(|entry| entry.file_name().to_string_lossy().into_owned())
                .collect();
            names.sort();
            names.join(", ")
        }
        Err(_) => "(none)".to_owned(),
    }
}

#[derive(Default)]
struct Mo2CategoryMaps {
    internal: BTreeMap<String, String>,
    nexus: BTreeMap<String, String>,
}

struct Mo2Meta {
    nexus: Option<NexusRef>,
    mo2_category_names: Vec<String>,
    nexus_category_name: Option<String>,
}

fn load_mo2_category_maps(instance_root: &Path) -> Mo2CategoryMaps {
    let mut maps = Mo2CategoryMaps::default();
    if let Some(path) = find_entry_ci(instance_root, "categories.dat")
        && let Ok(text) = std::fs::read_to_string(path)
    {
        for line in text.lines() {
            let parts: Vec<&str> = line.split('|').map(str::trim).collect();
            if parts.len() >= 2 && !parts[0].is_empty() && !parts[1].is_empty() {
                maps.internal
                    .insert(parts[0].to_owned(), parts[1].to_owned());
            }
        }
    }
    if let Some(path) = find_entry_ci(instance_root, "nexuscatmap.dat")
        && let Ok(text) = std::fs::read_to_string(path)
    {
        for line in text.lines() {
            let parts: Vec<&str> = line.split('|').map(str::trim).collect();
            if parts.len() < 3 || parts[1].is_empty() {
                continue;
            }
            // MO2's cache format is `-1|<name>|<nexusCategoryId>` (some older
            // files put the numeric id first); pick the positive numeric cell.
            let id = parts
                .iter()
                .find(|part| part.parse::<u64>().is_ok_and(|id| id > 0))
                .map(|part| part.to_string());
            if let Some(id) = id {
                maps.nexus.insert(id, parts[1].to_owned());
            }
        }
    }
    maps
}

fn read_mo2_meta(mod_dir: &Path, game: &str, maps: &Mo2CategoryMaps) -> Mo2Meta {
    let Some(meta) = find_entry_ci(mod_dir, "meta.ini") else {
        return Mo2Meta {
            nexus: None,
            mo2_category_names: Vec::new(),
            nexus_category_name: None,
        };
    };
    let Ok(text) = std::fs::read_to_string(meta) else {
        return Mo2Meta {
            nexus: None,
            mo2_category_names: Vec::new(),
            nexus_category_name: None,
        };
    };
    let mut mod_id = None;
    let mut file_id = None;
    let mut file_name = None;
    let mut category_raw: Option<String> = None;
    let mut nexus_category_id: Option<String> = None;
    let mut section = String::new();
    let mut first_installed = false;
    for raw in text.lines() {
        let line = raw.trim();
        if line.starts_with('[') && line.ends_with(']') {
            section = line[1..line.len() - 1].trim().to_ascii_lowercase();
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let key = key.trim().to_ascii_lowercase();
        let value = value.trim().trim_matches('"');
        if section == "general" {
            match key.as_str() {
                "modid" => mod_id = value.parse::<u64>().ok().filter(|id| *id > 0),
                "installationfile" if !value.is_empty() => file_name = Some(value.to_owned()),
                "category" => category_raw = Some(value.to_owned()),
                "nexuscategory" => {
                    nexus_category_id = Some(value.to_owned()).filter(|v| !v.is_empty())
                }
                _ => {}
            }
        } else if section == "installedfiles" && !first_installed {
            let leaf = key.rsplit('\\').next().unwrap_or(&key);
            if leaf.eq_ignore_ascii_case("fileid") {
                file_id = value.parse::<u64>().ok().filter(|id| *id > 0);
                first_installed = true;
            }
        }
    }
    let mut mo2_category_names: Vec<String> = Vec::new();
    if let Some(raw) = category_raw {
        for token in raw.split(',') {
            let token = token.trim();
            if token.is_empty() || token == "-1" || token == "0" {
                continue;
            }
            let name = if let Some(name) = maps.internal.get(token) {
                Some(name.clone())
            } else if token.parse::<i64>().is_err() {
                Some(token.to_owned())
            } else {
                None
            };
            if let Some(name) = name
                && !mo2_category_names
                    .iter()
                    .any(|existing| existing.eq_ignore_ascii_case(&name))
            {
                mo2_category_names.push(name);
            }
        }
    }
    let nexus_category_name = nexus_category_id
        .as_deref()
        .filter(|id| *id != "0" && *id != "-1")
        .and_then(|id| maps.nexus.get(id).cloned());
    let nexus = mod_id.map(|mod_id| NexusRef {
        game: game.to_owned(),
        mod_id,
        file_id: file_id.unwrap_or(0),
        file_name,
        collection: None,
    });
    Mo2Meta {
        nexus,
        mo2_category_names,
        nexus_category_name,
    }
}

fn resolve_category_hint(
    nexus_category: Option<&str>,
    mo2_categories: &[String],
    game: &str,
) -> (Option<String>, String, String) {
    if game.eq_ignore_ascii_case("cp2077") {
        if let Some(name) = nexus_category.map(str::trim).filter(|name| !name.is_empty()) {
            return (Some(name.to_owned()), "nexus".to_owned(), name.to_owned());
        }
        if let Some(name) = mo2_categories
            .iter()
            .map(|name| name.trim())
            .find(|name| !name.is_empty())
        {
            return (Some(name.to_owned()), "mo2".to_owned(), name.to_owned());
        }
        return (None, "unmapped".to_owned(), String::new());
    }
    if let Some(name) = nexus_category
        && let Some(category) = crate::loadorder::category_from_nexus(name)
    {
        return (Some(category.to_owned()), "nexus".to_owned(), name.to_owned());
    }
    for name in mo2_categories {
        if let Some(category) = crate::loadorder::category_from_nexus(name) {
            return (Some(category.to_owned()), "mo2".to_owned(), name.clone());
        }
    }
    let alias = nexus_category
        .map(str::to_owned)
        .or_else(|| mo2_categories.first().cloned())
        .unwrap_or_default();
    (None, "unmapped".to_owned(), alias)
}

fn copy_leveldb_directory(source: &Path, dest: &Path) -> Result<()> {
    std::fs::create_dir_all(dest)?;
    for entry in std::fs::read_dir(source)? {
        let entry = entry?;
        let name = entry.file_name();
        if name == "LOCK" {
            continue;
        }
        let target = dest.join(&name);
        if entry.file_type()?.is_dir() {
            copy_leveldb_directory(&entry.path(), &target)?;
        } else {
            std::fs::copy(entry.path(), target)?;
        }
    }
    Ok(())
}

fn insert_vortex_state_leaf(
    root: &mut serde_json::Map<String, serde_json::Value>,
    path: &[String],
    value: serde_json::Value,
) -> Result<()> {
    let Some((last, parents)) = path.split_last() else {
        return Err(Error::Invalid(
            "Vortex state contains an empty persisted key".to_owned(),
        ));
    };
    let mut current = root;
    for segment in parents {
        let entry = current
            .entry(segment.clone())
            .or_insert_with(|| serde_json::Value::Object(serde_json::Map::new()));
        if !entry.is_object() {
            *entry = serde_json::Value::Object(serde_json::Map::new());
        }
        current = entry
            .as_object_mut()
            .expect("inserted object for persisted parent");
    }
    current.insert(last.clone(), value);
    Ok(())
}

/// Read a live Vortex `state.v2` LevelDB directory directly. Vortex opens it
/// through DuckDB's `level_pivot` storage extension (`TYPE level_pivot`), which
/// stores the raw `kv(key, value)` table in an ordinary LevelDB directory:
/// keys are the persisted Redux paths joined by `###`, values are JSON strings.
/// We copy the directory to a temporary location and iterate it with a pure
/// Rust LevelDB reader so the live database is never locked or modified.
fn load_vortex_state_v2(path: &Path) -> Result<serde_json::Value> {
    if !path.is_dir() {
        return Err(Error::Invalid(format!(
            "Vortex state.v2 path is not a directory: {} (Vortex's DuckDB/level_pivot state is stored as a LevelDB directory)",
            path.display()
        )));
    }
    if !path.join("CURRENT").is_file() {
        return Err(Error::Invalid(format!(
            "{} does not look like a Vortex state.v2 LevelDB directory (missing CURRENT)",
            path.display()
        )));
    }
    let unique = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or(0);
    let temp_dir = std::env::temp_dir().join(format!(
        "modsmith-vortex-state-v2-{}-{unique}",
        std::process::id()
    ));
    let outcome = (|| -> Result<serde_json::Value> {
        copy_leveldb_directory(path, &temp_dir)?;
        let options = rusty_leveldb::Options {
            create_if_missing: false,
            error_if_exists: false,
            ..Default::default()
        };
        let mut db = rusty_leveldb::DB::open(&temp_dir, options).map_err(|error| {
            Error::Invalid(format!(
                "cannot open Vortex state.v2 at {}: {error} (close Vortex so its state is consistent, then retry)",
                path.display()
            ))
        })?;
        use rusty_leveldb::LdbIterator;
        let mut iterator = db.new_iter().map_err(|error| {
            Error::Invalid(format!(
                "cannot iterate Vortex state.v2 at {}: {error}",
                path.display()
            ))
        })?;
        let mut root = serde_json::Map::new();
        let mut rows = 0usize;
        while let Some((key, value)) = iterator.next() {
            rows += 1;
            let key_text = String::from_utf8_lossy(&key);
            let segments: Vec<String> = key_text
                .split("###")
                .map(str::to_owned)
                .collect();
            let raw = String::from_utf8_lossy(&value);
            let parsed = if raw.is_empty() {
                serde_json::Value::String(String::new())
            } else {
                serde_json::from_str(&raw)
                    .unwrap_or_else(|_| serde_json::Value::String(raw.into_owned()))
            };
            insert_vortex_state_leaf(&mut root, &segments, parsed)?;
        }
        if rows == 0 {
            return Err(Error::Invalid(format!(
                "Vortex state.v2 at {} contains no persisted rows",
                path.display()
            )));
        }
        Ok(serde_json::Value::Object(root))
    })();
    let _ = std::fs::remove_dir_all(&temp_dir);
    outcome
}

fn load_vortex_json_file(input: &Path) -> Result<(serde_json::Value, PathBuf)> {
    let data = std::fs::read(input)?;
    let value: serde_json::Value = serde_json::from_slice(&data)
        .map_err(|e| Error::Invalid(format!("invalid Vortex state JSON {}: {e}", input.display())))?;
    Ok((value, input.to_path_buf()))
}

fn find_vortex_json_state(input: &Path) -> Result<(serde_json::Value, PathBuf)> {
    for candidate in [
        input.join("state.json"),
        input.join("state").join("state.json"),
        input.join("temp").join("state_backups_full"),
    ] {
        if candidate.is_file() {
            return load_vortex_json_file(&candidate);
        }
        if candidate.is_dir()
            && let Ok(entries) = std::fs::read_dir(&candidate)
        {
            let mut backups: Vec<PathBuf> = entries
                .flatten()
                .map(|entry| entry.path())
                .filter(|path| path.extension().and_then(|e| e.to_str()) == Some("json"))
                .collect();
            backups.sort();
            if let Some(latest) = backups.pop() {
                return load_vortex_json_file(&latest);
            }
        }
    }
    Err(Error::Invalid(format!(
        "no Vortex state found in {} (expected a state.v2 LevelDB directory, or state.json / state/state.json / temp/state_backups_full/*.json)",
        input.display()
    )))
}

fn load_vortex_state(input: &Path) -> Result<(serde_json::Value, PathBuf)> {
    let input = if input.is_absolute() {
        input.to_path_buf()
    } else {
        std::env::current_dir()?.join(input)
    };
    if input.is_file() {
        let name = input
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("");
        if name.eq_ignore_ascii_case("state.v2") {
            return Err(Error::Invalid(format!(
                "{} is a file named state.v2; Vortex stores its live state as a state.v2 LevelDB directory - pass the userData directory containing state.v2",
                input.display()
            )));
        }
        return load_vortex_json_file(&input);
    }
    if !input.is_dir() {
        return Err(Error::NotFound(format!(
            "Vortex state path not found: {}",
            input.display()
        )));
    }
    let state_v2 = input.join("state.v2");
    if state_v2.is_dir() {
        let value = load_vortex_state_v2(&state_v2)?;
        return Ok((value, state_v2));
    }
    if input
        .file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| name.eq_ignore_ascii_case("state.v2"))
        && input.join("CURRENT").is_file()
    {
        let value = load_vortex_state_v2(&input)?;
        return Ok((value, input));
    }
    find_vortex_json_state(&input)
}

fn vortex_profile_game(profile: &serde_json::Value) -> Option<&'static str> {
    let raw = profile.get("gameId").and_then(|v| v.as_str())?;
    canonical_game(raw).or_else(|| {
        let lower = raw.to_ascii_lowercase();
        if lower.contains("fallout") {
            Some("fo4")
        } else if lower.contains("cyberpunk") {
            Some("cp2077")
        } else if lower.contains("starfield") {
            Some("starfield")
        } else {
            None
        }
    })
}

fn vortex_staging_from_state(state: &serde_json::Value, game_id: &str) -> Option<PathBuf> {
    let paths = state
        .get("settings")
        .and_then(|s| s.get("mods"))
        .and_then(|m| m.get("installPath"))?;
    let entry = paths.get(game_id).or_else(|| {
        paths
            .as_object()
            .and_then(|obj| {
                obj.iter()
                    .find(|(key, _)| key.eq_ignore_ascii_case(game_id))
                    .map(|(_, value)| value)
            })
    })?;
    if let Some(text) = entry.as_str() {
        return Some(PathBuf::from(text));
    }
    if let Some(obj) = entry.as_object() {
        for key in ["path", "installPath", "value"] {
            if let Some(text) = obj.get(key).and_then(|v| v.as_str()) {
                return Some(PathBuf::from(text));
            }
        }
    }
    None
}

fn vortex_enabled_profiles(state: &serde_json::Value) -> Vec<(String, serde_json::Value)> {
    let Some(profiles) = state
        .get("persistent")
        .and_then(|p| p.get("profiles"))
        .and_then(|p| p.as_object())
    else {
        return Vec::new();
    };
    let mut out: Vec<(String, serde_json::Value)> = profiles
        .iter()
        .map(|(id, profile)| (id.clone(), profile.clone()))
        .collect();
    out.sort_by(|a, b| {
        a.1.get("name")
            .and_then(|v| v.as_str())
            .unwrap_or(&a.0)
            .cmp(b.1.get("name").and_then(|v| v.as_str()).unwrap_or(&b.0))
    });
    out
}

fn parse_vortex_load_order_entries(value: &serde_json::Value) -> Vec<CollectionLoadOrderEntry> {
    let mut entries = Vec::new();
    let values: Vec<&serde_json::Value> = match value {
        serde_json::Value::Array(items) => items.iter().collect(),
        serde_json::Value::Object(map) => map.values().collect(),
        _ => Vec::new(),
    };
    for item in values {
        let Some(obj) = item.as_object() else {
            continue;
        };
        let id = obj
            .get("id")
            .or_else(|| obj.get("name"))
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let Some(id) = id else {
            continue;
        };
        let name = obj
            .get("name")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(id)
            .to_owned();
        let enabled = obj
            .get("enabled")
            .and_then(|v| v.as_bool())
            .unwrap_or(true);
        let mod_id = obj.get("modId").map(|v| match v {
            serde_json::Value::String(text) => text.clone(),
            other => other.to_string(),
        });
        let redmod_path = obj
            .get("data")
            .and_then(|data| data.get("redmodInfo"))
            .and_then(|info| info.get("relativePath"))
            .and_then(|value| value.as_str())
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_owned);
        entries.push(CollectionLoadOrderEntry {
            id: id.to_owned(),
            name,
            enabled,
            mod_id,
            redmod_path,
        });
    }
    entries
}

fn parse_vortex_plugins(state: &serde_json::Value) -> Vec<CollectionPlugin> {
    let Some(load_order) = state.get("loadOrder").and_then(|v| v.as_object()) else {
        return Vec::new();
    };
    let mut items: Vec<(i64, String, bool)> = Vec::new();
    for (key, value) in load_order {
        let Some(obj) = value.as_object() else {
            continue;
        };
        // File-based load orders are arrays, not maps; entries in a map with a
        // string `name` are Bethesda plugins.
        let Some(name) = obj.get("name").and_then(|v| v.as_str()) else {
            continue;
        };
        let enabled = obj.get("enabled").and_then(|v| v.as_bool()).unwrap_or(true);
        let order = obj
            .get("loadOrder")
            .and_then(|v| v.as_i64())
            .unwrap_or(i64::MAX - 1);
        let fallback_name = key.clone();
        items.push((
            order,
            if name.trim().is_empty() {
                fallback_name
            } else {
                name.trim().to_owned()
            },
            enabled,
        ));
    }
    items.sort_by_key(|(order, _, _)| *order);
    let mut seen: BTreeSet<String> = BTreeSet::new();
    let mut out = Vec::new();
    for (_, name, enabled) in items {
        if seen.insert(name.to_ascii_lowercase()) {
            out.push(CollectionPlugin { name, enabled });
        }
    }
    out
}

fn collect_vortex_ini_tweaks(
    enabled_mods: &[(PathBuf, Vec<String>)],
) -> (Vec<IniTweakFile>, Vec<String>) {
    let mut tweaks = Vec::new();
    let mut warnings = Vec::new();
    let mut seen_names: BTreeSet<String> = BTreeSet::new();
    for (mod_dir, tweak_names) in enabled_mods {
        if tweak_names.is_empty() {
            continue;
        }
        let Some(tweak_dir) = find_dir_ci(mod_dir, "INI Tweaks") else {
            continue;
        };
        for tweak_name in tweak_names {
            let Some(name) = Path::new(tweak_name)
                .file_name()
                .and_then(|n| n.to_str())
            else {
                continue;
            };
            let path = tweak_dir.join(name);
            if !path.is_file() {
                warnings.push(format!(
                    "Vortex INI tweak '{}' not found in {}",
                    name,
                    mod_dir.display()
                ));
                continue;
            }
            let Some(stem) = path.file_stem().and_then(|s| s.to_str()) else {
                continue;
            };
            let Some(open) = stem.rfind(" [") else {
                warnings.push(format!(
                    "Vortex INI tweak '{}' has no [Target].ini suffix; skipped",
                    name
                ));
                continue;
            };
            if !stem.ends_with(']') {
                continue;
            }
            let label = stem[..open].trim().to_owned();
            let mut target = stem[open + 2..stem.len() - 1].trim().to_owned();
            if !target.to_ascii_lowercase().ends_with(".ini") {
                target.push_str(".ini");
            }
            let Ok(content) = std::fs::read_to_string(&path) else {
                continue;
            };
            let key = format!("{}::{}", target.to_ascii_lowercase(), label.to_ascii_lowercase());
            if seen_names.insert(key) {
                tweaks.push(IniTweakFile {
                    name: label,
                    target_file: target,
                    content,
                });
            }
        }
    }
    (tweaks, warnings)
}

/// Import a Vortex profile from a live `state.v2` directory (DuckDB
/// `level_pivot` storage, read as its underlying LevelDB key/value store from
/// a temporary copy) or a JSON state export (full backup / support-bundle
/// `state.json`), plus its staging folder.
pub fn import_vortex_profile(
    store: &Store,
    state_path: &Path,
    options: &ManagerImportOptions<'_>,
) -> Result<ManagerImportReport> {
    let (state, state_file) = load_vortex_state(state_path)?;
    let persistent = state.get("persistent").cloned().unwrap_or(serde_json::Value::Null);
    let profiles = vortex_enabled_profiles(&state);
    if profiles.is_empty() {
        return Err(Error::Invalid(
            "Vortex state contains no profiles under persistent.profiles".to_owned(),
        ));
    }
    let requested_game = match options.game {
        Some(raw) => Some(canonical_game(raw).ok_or_else(|| {
            Error::Invalid(format!("unknown game '{raw}' (known: fo4, cp2077, starfield)"))
        })?),
        None => None,
    };
    let select_profile = |requested: Option<&str>| -> Result<(String, serde_json::Value, &'static str)> {
        if let Some(wanted) = requested {
            for (id, profile) in &profiles {
                let name = profile.get("name").and_then(|v| v.as_str()).unwrap_or("");
                if id.eq_ignore_ascii_case(wanted) || name.eq_ignore_ascii_case(wanted) {
                    let game = vortex_profile_game(profile).ok_or_else(|| {
                        Error::Invalid(format!(
                            "cannot determine game for Vortex profile '{}'",
                            if name.is_empty() { id } else { name }
                        ))
                    })?;
                    if let Some(override_game) = requested_game
                        && override_game != game
                    {
                        return Err(Error::Invalid(format!(
                            "Vortex profile '{}' is for '{}', not '{}'",
                            if name.is_empty() { id } else { name },
                            game,
                            override_game
                        )));
                    }
                    return Ok((id.clone(), profile.clone(), game));
                }
            }
            return Err(Error::NotFound(format!(
                "Vortex profile '{wanted}' not found (available: {})",
                profiles
                    .iter()
                    .map(|(id, p)| format!(
                        "{} [{}]",
                        p.get("name").and_then(|v| v.as_str()).unwrap_or(id),
                        p.get("gameId").and_then(|v| v.as_str()).unwrap_or("?")
                    ))
                    .collect::<Vec<_>>()
                    .join(", ")
            )));
        }
        let filtered: Vec<&(String, serde_json::Value)> = profiles
            .iter()
            .filter(|(_, p)| {
                requested_game.is_none_or(|game| vortex_profile_game(p) == Some(game))
            })
            .collect();
        if filtered.len() == 1 {
            let (id, profile) = filtered[0];
            let game = vortex_profile_game(profile).ok_or_else(|| {
                Error::Invalid("cannot determine game for Vortex profile".to_owned())
            })?;
            return Ok((id.clone(), profile.clone(), game));
        }
        if let Some((id, profile)) = filtered.iter().find(|(_, p)| {
            p.get("name")
                .and_then(|v| v.as_str())
                .is_some_and(|name| name.eq_ignore_ascii_case("Default"))
        }) {
            let game = vortex_profile_game(profile).ok_or_else(|| {
                Error::Invalid("cannot determine game for Vortex profile".to_owned())
            })?;
            return Ok((id.clone(), profile.clone(), game));
        }
        Err(Error::Invalid(format!(
            "multiple Vortex profiles found; pass the profile name/id with the Vortex profile selector (available: {})",
            profiles
                .iter()
                .map(|(id, p)| format!(
                    "{} [{}]",
                    p.get("name").and_then(|v| v.as_str()).unwrap_or(id),
                    p.get("gameId").and_then(|v| v.as_str()).unwrap_or("?")
                ))
                .collect::<Vec<_>>()
                .join(", ")
        )))
    };
    let (profile_id, profile, game) = select_profile(options.source_profile)?;
    let source_profile_name = profile
        .get("name")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .unwrap_or(&profile_id)
        .to_owned();
    let (target_name, renamed) = match options.name {
        Some(raw) => {
            validate_profile_name(raw.trim())?;
            (raw.trim().to_owned(), false)
        }
        None => sanitize_profile_name(&source_profile_name, "vortex-import"),
    };
    let mut warnings: Vec<String> = Vec::new();
    if renamed {
        warnings.push(format!(
            "Vortex profile name '{}' sanitised to '{}' for ModSmith",
            source_profile_name, target_name
        ));
    }
    let game_id_raw = profile
        .get("gameId")
        .and_then(|v| v.as_str())
        .unwrap_or(game);
    let staging = match options.staging {
        Some(path) => {
            let path = if path.is_absolute() {
                path.to_path_buf()
            } else {
                std::env::current_dir()?.join(path)
            };
            if !path.is_dir() {
                return Err(Error::NotFound(format!(
                    "Vortex staging directory not found: {}",
                    path.display()
                )));
            }
            path
        }
        None => {
            let configured = vortex_staging_from_state(&state, game_id_raw)
                .or_else(|| vortex_staging_from_state(&state, game));
            let Some(configured) = configured else {
                return Err(Error::Invalid(
                    "Vortex state has no settings.mods.installPath for this game; pass --staging <Vortex mods/staging folder>"
                        .to_owned(),
                ));
            };
            let candidate = if configured.is_absolute() {
                configured.clone()
            } else {
                state_file
                    .parent()
                    .map(|dir| dir.join(&configured))
                    .unwrap_or_else(|| configured.clone())
            };
            if candidate.is_dir() {
                candidate
            } else if configured.is_dir() {
                configured
            } else {
                return Err(Error::NotFound(format!(
                    "Vortex staging directory from state not found on this machine: {} (pass --staging <folder>)",
                    configured.display()
                )));
            }
        }
    };
    let mod_state = profile
        .get("modState")
        .and_then(|v| v.as_object())
        .cloned()
        .unwrap_or_default();
    let mods_game_id = if persistent
        .get("mods")
        .and_then(|m| m.get(game_id_raw))
        .is_some()
    {
        game_id_raw.to_owned()
    } else if persistent.get("mods").and_then(|m| m.get(game)).is_some() {
        game.to_owned()
    } else {
        game_id_raw.to_owned()
    };
    let Some(mods_map) = persistent
        .get("mods")
        .and_then(|mods| mods.get(&mods_game_id))
        .and_then(|m| m.as_object())
    else {
        return Err(Error::Invalid(format!(
            "Vortex state contains no mods under persistent.mods['{mods_game_id}']"
        )));
    };
    let mut ordered_ids: Vec<String> = mod_state.keys().cloned().collect();
    for key in mods_map.keys() {
        if !ordered_ids.iter().any(|existing| existing == key) {
            ordered_ids.push(key.clone());
        }
    }
    let mut candidates: Vec<ManagerModInput> = Vec::new();
    let mut enabled_order: Vec<usize> = Vec::new();
    let mut skipped_disabled = 0usize;
    let mut skipped_missing = 0usize;
    let mut enabled_tweak_mods: Vec<(PathBuf, Vec<String>)> = Vec::new();
    let mut skipped_collections = 0usize;
    let mut mods_with_rules = 0usize;
    for mod_id in ordered_ids {
        let Some(mod_value) = mods_map.get(&mod_id) else {
            continue;
        };
        let kind = mod_value
            .get("type")
            .and_then(|v| v.as_str())
            .unwrap_or("mod");
        if kind.eq_ignore_ascii_case("collection") {
            skipped_collections += 1;
            continue;
        }
        let installation_path = mod_value
            .get("installationPath")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|path| !path.is_empty());
        let Some(installation_path) = installation_path else {
            continue;
        };
        let Some(relative) = crate::archive::safe_relative_path(installation_path) else {
            warnings.push(format!(
                "Vortex mod '{mod_id}' has unsafe installationPath '{installation_path}'; skipped"
            ));
            skipped_missing += 1;
            continue;
        };
        let mod_dir = staging.join(relative);
        if !mod_dir.is_dir() {
            warnings.push(format!(
                "Vortex mod '{}' staging folder missing: {}",
                mod_value
                    .get("name")
                    .and_then(|v| v.as_str())
                    .unwrap_or(&mod_id),
                mod_dir.display()
            ));
            skipped_missing += 1;
            continue;
        }
        let enabled = mod_state
            .get(&mod_id)
            .and_then(|state| state.get("enabled"))
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        if !enabled && !options.include_disabled {
            skipped_disabled += 1;
            continue;
        }
        let attributes = mod_value.get("attributes").cloned().unwrap_or(serde_json::Value::Null);
        let name = mod_value
            .get("name")
            .and_then(|v| v.as_str())
            .or_else(|| attributes.get("name").and_then(|v| v.as_str()))
            .or_else(|| attributes.get("customFileName").and_then(|v| v.as_str()))
            .or_else(|| attributes.get("logicalFileName").and_then(|v| v.as_str()))
            .map(str::trim)
            .filter(|name| !name.is_empty())
            .unwrap_or(&mod_id)
            .to_owned();
        let nexus = match (
            attributes.get("modId").and_then(|v| v.as_u64()),
            attributes.get("fileId").and_then(|v| v.as_u64()),
        ) {
            (Some(mod_id_num), Some(file_id_num)) => Some(NexusRef {
                game: game.to_owned(),
                mod_id: mod_id_num,
                file_id: file_id_num,
                file_name: attributes
                    .get("fileName")
                    .and_then(|v| v.as_str())
                    .map(str::to_owned),
                collection: None,
            }),
            _ => None,
        };
        let category_label = attributes
            .get("category")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_owned);
        let (category, category_source, category_alias) =
            resolve_category_hint(category_label.as_deref(), &[], game);
        let index = candidates.len();
        candidates.push(ManagerModInput {
            source_dir: mod_dir.clone(),
            name,
            nexus,
            source_label: format!("vortex:{}", mod_dir.display()),
            category,
            nexus_category: category_label,
            category_source,
            category_alias,
        });
        if enabled {
            enabled_order.push(index);
            let tweaks: Vec<String> = mod_value
                .get("enabledINITweaks")
                .and_then(|v| v.as_array())
                .map(|items| {
                    items
                        .iter()
                        .filter_map(|v| v.as_str().map(str::to_owned))
                        .collect()
                })
                .unwrap_or_default();
            if !tweaks.is_empty() {
                enabled_tweak_mods.push((mod_dir.clone(), tweaks));
            }
        }
        if mod_value
            .get("rules")
            .and_then(|v| v.as_array())
            .is_some_and(|rules| !rules.is_empty())
        {
            mods_with_rules += 1;
        }
    }
    if skipped_collections > 0 {
        warnings.push(format!(
            "skipped {skipped_collections} Vortex collection installer entries"
        ));
    }
    if mods_with_rules > 0 {
        warnings.push(format!(
            "{mods_with_rules} Vortex mod(s) have Vortex dependency/conflict rules; these rules are not imported, review mod order after import"
        ));
    }
    let plugins = if game == "fo4" {
        parse_vortex_plugins(&state)
    } else {
        Vec::new()
    };
    if game == "fo4" && plugins.is_empty() {
        warnings.push(
            "no Vortex plugin load order found in the state JSON; ModSmith will derive plugin order from the imported mods (sync plugins to inspect/apply)"
                .to_owned(),
        );
    }
    let mut file_load_orders: Vec<CollectionFileLoadOrder> = Vec::new();
    let mut derive_archive = game == "cp2077";
    if game == "cp2077" {
        let named = persistent
            .get("loadOrders")
            .and_then(|orders| orders.get(&profile_id))
            .and_then(|orders| orders.as_object());
        if let Some(named) = named {
            for (order_id, value) in named {
                let entries = parse_vortex_load_order_entries(value);
                if entries.is_empty() {
                    continue;
                }
                if order_id.eq_ignore_ascii_case("cyberpunk2077-archive") {
                    file_load_orders.push(CollectionFileLoadOrder {
                        id: "cyberpunk2077-archive".to_owned(),
                        entries,
                    });
                } else if order_id.eq_ignore_ascii_case("cyberpunk2077-redmod") {
                    file_load_orders.push(CollectionFileLoadOrder {
                        id: "cyberpunk2077-redmod".to_owned(),
                        entries,
                    });
                } else {
                    warnings.push(format!(
                        "Vortex file load order '{order_id}' is stored but not applied automatically"
                    ));
                }
            }
        }
        if !file_load_orders
            .iter()
            .any(|order| order.id.eq_ignore_ascii_case("cyberpunk2077-archive"))
            && let Some(value) = persistent
                .get("loadOrder")
                .and_then(|orders| orders.get(&profile_id))
        {
            let entries = parse_vortex_load_order_entries(value);
            if !entries.is_empty() {
                file_load_orders.push(CollectionFileLoadOrder {
                    id: "cyberpunk2077-archive".to_owned(),
                    entries,
                });
            }
        }
        if !file_load_orders.is_empty() {
            derive_archive = false;
        }
    }
    let (ini_tweaks, tweak_warnings) = collect_vortex_ini_tweaks(&enabled_tweak_mods);
    warnings.extend(tweak_warnings);
    let data = ImportPlanData {
        source: "vortex",
        source_profile: source_profile_name,
        game,
        target_name,
        candidates,
        enabled_order,
        plugins,
        file_load_orders,
        derive_cp2077_archive_order: derive_archive,
        ini_tweaks,
        warnings,
        mods_skipped_missing: skipped_missing,
    };
    let mut report = finalize_import(store, data, options)?;
    report.mods_skipped_disabled = skipped_disabled;
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn put_state(db: &mut rusty_leveldb::DB, key: &str, value: serde_json::Value) {
        db.put(key.as_bytes(), value.to_string().as_bytes()).unwrap();
    }

    #[test]
    fn vortex_state_v2_leveldb_directory_imports_directly() {
        let tmp = tempfile::tempdir().unwrap();
        let staging = tmp.path().join("vortex-staging");
        std::fs::create_dir_all(staging.join("PluginMod")).unwrap();
        std::fs::write(staging.join("PluginMod/Alpha.esp"), b"alpha").unwrap();
        std::fs::write(staging.join("PluginMod/Beta.esp"), b"beta").unwrap();
        std::fs::create_dir_all(staging.join("PluginMod/INI Tweaks")).unwrap();
        std::fs::write(
            staging.join("PluginMod/INI Tweaks/Req [Fallout4Custom].ini"),
            b"[General]\nVortexStateV2=1\n",
        )
        .unwrap();

        let user_data = tmp.path().join("Vortex");
        let state_db = user_data.join("state.v2");
        let mut db = rusty_leveldb::DB::open(&state_db, rusty_leveldb::Options::default()).unwrap();
        put_state(
            &mut db,
            "settings###mods###installPath###fallout4",
            serde_json::Value::String(staging.display().to_string()),
        );
        put_state(
            &mut db,
            "persistent###profiles###fo4prof###id",
            serde_json::json!("fo4prof"),
        );
        put_state(
            &mut db,
            "persistent###profiles###fo4prof###gameId",
            serde_json::json!("fallout4"),
        );
        put_state(
            &mut db,
            "persistent###profiles###fo4prof###name",
            serde_json::json!("Vortex Live"),
        );
        put_state(
            &mut db,
            "persistent###profiles###fo4prof###modState###pluginmod###enabled",
            serde_json::json!(true),
        );
        put_state(
            &mut db,
            "persistent###mods###fallout4###pluginmod###id",
            serde_json::json!("pluginmod"),
        );
        put_state(
            &mut db,
            "persistent###mods###fallout4###pluginmod###name",
            serde_json::json!("Plugin Mod"),
        );
        put_state(
            &mut db,
            "persistent###mods###fallout4###pluginmod###type",
            serde_json::json!("mod"),
        );
        put_state(
            &mut db,
            "persistent###mods###fallout4###pluginmod###state",
            serde_json::json!("installed"),
        );
        put_state(
            &mut db,
            "persistent###mods###fallout4###pluginmod###installationPath",
            serde_json::json!("PluginMod"),
        );
        put_state(
            &mut db,
            "persistent###mods###fallout4###pluginmod###enabledINITweaks",
            serde_json::json!(["Req [Fallout4Custom].ini"]),
        );
        put_state(
            &mut db,
            "persistent###mods###fallout4###pluginmod###attributes###modId",
            serde_json::json!(111),
        );
        put_state(
            &mut db,
            "persistent###mods###fallout4###pluginmod###attributes###fileId",
            serde_json::json!(222),
        );
        put_state(
            &mut db,
            "loadOrder###alpha.esp",
            serde_json::json!({"name": "Alpha.esp", "enabled": true, "loadOrder": 0}),
        );
        put_state(
            &mut db,
            "loadOrder###beta.esp",
            serde_json::json!({"name": "Beta.esp", "enabled": false, "loadOrder": 1}),
        );
        db.flush().unwrap();
        drop(db);

        let (state, source) = load_vortex_state(&user_data).unwrap();
        assert_eq!(source, state_db);
        assert_eq!(
            state["persistent"]["profiles"]["fo4prof"]["name"],
            "Vortex Live"
        );
        assert_eq!(state["loadOrder"]["alpha.esp"]["loadOrder"], 0);
        assert_eq!(
            state["persistent"]["mods"]["fallout4"]["pluginmod"]["attributes"]["modId"],
            111
        );

        // Passing the state.v2 directory itself also works.
        let (direct_state, _) = load_vortex_state(&state_db).unwrap();
        assert_eq!(direct_state["persistent"]["profiles"]["fo4prof"]["id"], "fo4prof");

        let store = Store::open(tmp.path().join("store")).unwrap();
        let prefix = tmp.path().join("prefix");
        let ini_dir = prefix.join("drive_c/users/steamuser/Documents/My Games/Fallout4");
        std::fs::create_dir_all(&ini_dir).unwrap();
        std::fs::write(ini_dir.join("Fallout4Custom.ini"), b"[General]\n").unwrap();
        let report = import_vortex_profile(
            &store,
            &user_data,
            &ManagerImportOptions {
                prefix_path: Some(&prefix),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(report.source, "vortex");
        assert_eq!(report.game, "fo4");
        assert_eq!(report.profile, "Vortex_Live");
        assert_eq!(report.mods_total, 1);
        assert_eq!(report.mods_imported, 1);
        assert_eq!(report.plugins_ordered, 2);
        assert_eq!(report.plugins_enabled, 1);
        let profile = store.load_profile("Vortex_Live").unwrap();
        assert_eq!(profile.mods.len(), 1);
        let record = store.load_mod(&profile.mods[0]).unwrap();
        assert_eq!(record.name, "Plugin Mod");
        assert_eq!(record.nexus.as_ref().unwrap().mod_id, 111);
        assert_eq!(record.nexus.as_ref().unwrap().file_id, 222);
        let collection = crate::collections::load_collection_state(&store, "Vortex_Live")
            .unwrap()
            .unwrap();
        let plugins: Vec<(&str, bool)> = collection
            .manifest
            .plugins
            .iter()
            .map(|plugin| (plugin.name.as_str(), plugin.enabled))
            .collect();
        assert_eq!(plugins, vec![("Alpha.esp", true), ("Beta.esp", false)]);
        let ini_text = std::fs::read_to_string(ini_dir.join("Fallout4Custom.ini")).unwrap();
        assert!(ini_text.contains("VortexStateV2=1"), "{ini_text}");
    }
}
