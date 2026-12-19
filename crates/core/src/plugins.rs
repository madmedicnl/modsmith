use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::collections;
use crate::config;
use crate::deploy;
use crate::error::{Error, Result};
use crate::games;
use crate::loadorder;
use crate::store::{Store, write_json_atomic};

/// Creation Club plugin names look like `ccBGSFO4001-...`, `ccFSVFO4001-...`,
/// `ccZSEF04001-...` (cc + org letters + f[o0] + digits). Bethesda.net mods can
/// also start with "cc" (e.g. "cclub - slocum joe's.esl") and are NOT CC content.
pub fn is_cc_plugin_name(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    let bytes = lower.as_bytes();
    if !lower.starts_with("cc") || bytes.len() < 6 {
        return false;
    }
    for index in 2..bytes.len().saturating_sub(2).min(9) {
        if bytes[index] == b'f'
            && (bytes[index + 1] == b'o' || bytes[index + 1] == b'0')
            && bytes[index + 2].is_ascii_digit()
        {
            return true;
        }
    }
    false
}

fn is_plugin_name(name: &str) -> bool {
    Path::new(name)
        .extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| {
            ext.eq_ignore_ascii_case("esp")
                || ext.eq_ignore_ascii_case("esm")
                || ext.eq_ignore_ascii_case("esl")
        })
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ManagedPlugin {
    pub name: String,
    pub mod_id: String,
    pub category: String,
    #[serde(default = "default_true")]
    pub enabled: bool,
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PluginsSyncReport {
    pub profile: String,
    pub game: String,
    pub plugins_txt: String,
    pub dry_run: bool,
    pub written: bool,
    pub backup_path: Option<String>,
    pub preserved: Vec<String>,
    pub managed: Vec<ManagedPlugin>,
    pub final_lines: Vec<String>,
    #[serde(default)]
    pub user_content_path: Option<String>,
    #[serde(default)]
    pub user_content_written: bool,
    #[serde(default)]
    pub cc_plugins: Vec<String>,
    #[serde(default)]
    pub plugin_rules_applied: usize,
    #[serde(default)]
    pub plugin_rule_warnings: Vec<String>,
    /// LOOT masterlist/userlist sorting result, when LOOT sorting was requested.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub loot: Option<crate::loot::LootSortReport>,
}

#[derive(Debug, Clone, Default)]
pub struct PluginsSyncOptions {
    /// Apply the Fallout 4 LOOT masterlist (and optional userlist) to managed plugins.
    pub loot: bool,
    /// Explicit masterlist path; overrides auto-detection.
    pub loot_masterlist: Option<PathBuf>,
    /// Explicit LOOT userlist path; overrides auto-detection.
    pub loot_userlist: Option<PathBuf>,
}

/// Fallout 4 and Starfield read and rewrite `Plugins.txt` in their
/// `AppData/Local/<Game>` directory inside the prefix. Linux is case-sensitive,
/// so always use that exact name; migrate a legacy differently-cased
/// `plugins.txt` if one exists.
fn plugins_txt_path(prefix: &Path, game: &str) -> Result<PathBuf> {
    let dir = if game == "starfield" {
        games::starfield_local_appdata_dir(prefix)
    } else {
        games::fo4_local_appdata_dir(prefix)
    };
    std::fs::create_dir_all(&dir)?;
    let canonical = dir.join("Plugins.txt");
    let mut legacy: Option<PathBuf> = None;
    if let Ok(entries) = std::fs::read_dir(&dir) {
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if name.eq_ignore_ascii_case("plugins.txt") && name != "Plugins.txt" {
                legacy = Some(entry.path());
            }
        }
    }
    if let Some(legacy) = legacy {
        if !canonical.exists() {
            std::fs::rename(&legacy, &canonical)?;
        } else {
            std::fs::remove_file(&legacy)?;
        }
    }
    Ok(canonical)
}

fn atomic_write_text(path: &Path, text: &str) -> Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let tmp = path.with_extension(format!(
        "tmp-{}-{}",
        std::process::id(),
        config::now_unix()
    ));
    std::fs::write(&tmp, text)?;
    std::fs::rename(&tmp, path)?;
    Ok(())
}

/// Synchronise `Plugins.txt` for a deployed Fallout 4 or Starfield profile.
///
/// Managed plugins (`.esp`/`.esm`/`.esl` deployed to the Data root by mods in
/// the profile) are removed from the existing file and re-appended enabled in the
/// default category load order (FOUNDATION .. OVERWRITE; uncategorised first;
/// enable order within a category). Unmanaged lines and comments keep their
/// existing order and enabled flag. Fallout 4 also updates
/// `UserDownloadedContent.txt`; Starfield writes `AppData/Local/Starfield/Plugins.txt`
/// and has no `UserDownloadedContent.txt` step.
pub fn sync_plugins(
    store: &Store,
    profile_name: &str,
    game_path: Option<&Path>,
    prefix_override: Option<&Path>,
    dry_run: bool,
) -> Result<PluginsSyncReport> {
    sync_plugins_with_options(
        store,
        profile_name,
        game_path,
        prefix_override,
        dry_run,
        &PluginsSyncOptions::default(),
    )
}

/// Like [`sync_plugins`], with optional LOOT masterlist/userlist sorting.
pub fn sync_plugins_with_options(
    store: &Store,
    profile_name: &str,
    game_path: Option<&Path>,
    prefix_override: Option<&Path>,
    dry_run: bool,
    options: &PluginsSyncOptions,
) -> Result<PluginsSyncReport> {
    let profile = store.load_profile(profile_name)?;
    let game = profile.game.as_str();
    if !matches!(game, "fo4" | "starfield") {
        return Err(Error::Invalid(format!(
            "plugins sync supports fo4 and starfield only (profile is for '{}')",
            profile.game
        )));
    }
    let install = match game {
        "fo4" => games::detect_fo4(game_path)?,
        _ => games::detect_starfield(game_path)?,
    }
    .ok_or_else(|| {
        Error::NotFound(format!(
            "{} install not found",
            games::display_name(game)
        ))
    })?;
    let data_dir = PathBuf::from(&install.data_dir);
    let app_id = if game == "fo4" {
        games::FO4_APP_ID
    } else {
        games::STARFIELD_APP_ID
    };
    let prefix = match prefix_override {
        Some(path) => {
            if !path.is_dir() {
                return Err(Error::NotFound(format!(
                    "prefix path not found: {}",
                    path.display()
                )));
            }
            path.to_path_buf()
        }
        None => install
            .prefix_dir
            .map(PathBuf::from)
            .ok_or_else(|| Error::NotFound(format!(
                "Proton prefix for {} not found; pass --prefix-path (looked for compatdata/{})",
                games::display_name(game),
                app_id
            )))?,
    };
    let plugins_txt = plugins_txt_path(&prefix, game)?;

    let existing_text = if plugins_txt.is_file() {
        std::fs::read_to_string(&plugins_txt)?
    } else {
        String::new()
    };

    // Managed plugins come from the active deploy manifest of this profile.
    let manifest = deploy::load_manifest(store, profile_name)?;
    let mut entries_by_mod: std::collections::BTreeMap<String, Vec<String>> =
        std::collections::BTreeMap::new();
    // Creation Club plugins are tracked in UserDownloadedContent.txt, not Plugins.txt.
    let mut cc_present: std::collections::BTreeMap<String, String> =
        std::collections::BTreeMap::new();
    if let Some(manifest) = &manifest {
        for entry in &manifest.entries {
            if entry.target.contains('/') || !is_plugin_name(&entry.target) {
                continue;
            }
            if game == "fo4" && is_cc_plugin_name(&entry.target) {
                cc_present.insert(entry.target.to_ascii_lowercase(), entry.target.clone());
                continue;
            }
            entries_by_mod
                .entry(entry.mod_id.clone())
                .or_default()
                .push(entry.target.clone());
        }
    }
    let mut collection_state = collections::load_collection_state(store, &profile.name)?;
    let mod_order_edges: Vec<(String, String)> = collection_state
        .as_ref()
        .map(|state| {
            state
                .mod_order_edges
                .iter()
                .map(|edge| (edge.before.clone(), edge.after.clone()))
                .collect()
        })
        .unwrap_or_default();
    let mut ordered_mods = loadorder::sort_mod_ids_with_edges(
        &profile.mods,
        |id| {
            store
                .load_mod(id)
                .ok()
                .and_then(|record| record.category)
        },
        &mod_order_edges,
    );
    // Only mods that still own a deployed plugin matter.
    ordered_mods.retain(|id| entries_by_mod.contains_key(id));

    let mut managed = Vec::new();
    for mod_id in &ordered_mods {
        let record = store.load_mod(mod_id)?;
        let category = loadorder::category_label(record.category.as_deref()).to_owned();
        let mut targets = entries_by_mod.remove(mod_id).unwrap_or_default();
        targets.sort_by_key(|name| name.to_ascii_lowercase());
        for name in targets {
            managed.push(ManagedPlugin {
                name,
                mod_id: mod_id.clone(),
                category: category.clone(),
                enabled: true,
            });
        }
    }
    // Honour the explicit plugin order and enabled flags from the installed
    // collection manifest; plugins it does not mention stay enabled and keep the
    // category order, appended after the collection's listed plugins.
    let collection_plugins = collection_state
        .as_ref()
        .map(|state| collections::collection_plugin_order(&state.manifest, game))
        .unwrap_or_default();
    let mut ordered: Vec<ManagedPlugin> = Vec::new();
    for listed in &collection_plugins {
        if let Some(position) = managed
            .iter()
            .position(|plugin| plugin.name.eq_ignore_ascii_case(listed.name.trim()))
        {
            let mut plugin = managed.remove(position);
            plugin.enabled = listed.enabled;
            ordered.push(plugin);
        }
    }
    ordered.extend(managed);
    let mut managed = ordered;
    let mut plugin_rules_applied = 0usize;
    let mut plugin_rule_warnings = Vec::new();
    if let Some(state) = &collection_state {
        let exclude_rules = state
            .manifest
            .collection_config
            .as_ref()
            .and_then(|config| config.get("excludePluginRules"))
            .and_then(|value| value.as_bool())
            .unwrap_or(false);
        if let Some(rules) = &state.manifest.plugin_rules {
            if exclude_rules {
                plugin_rule_warnings.push(
                    "collection pluginRules skipped (collectionConfig.excludePluginRules=true)"
                        .to_owned(),
                );
            } else {
                let (applied, warnings) = apply_plugin_rules(&mut managed, rules);
                plugin_rules_applied = applied;
                plugin_rule_warnings = warnings;
            }
        }
    }
    if let Some(state) = &mut collection_state
        && !dry_run
        && state.plugin_rule_warnings != plugin_rule_warnings
    {
        state.plugin_rule_warnings = plugin_rule_warnings.clone();
        collections::save_collection_state(store, state)?;
    }
    let mut loot_report = None;
    if game == "fo4" && (options.loot || options.loot_masterlist.is_some()) {
        let masterlist_path = crate::loot::find_masterlist(
            options.loot_masterlist.as_deref(),
            Some(&prefix),
        )?;
        if let Some(masterlist_path) = masterlist_path {
            let masterlist = crate::loot::load_loot_metadata(&masterlist_path)?;
            let userlist_path = crate::loot::find_userlist(
                options.loot_userlist.as_deref(),
                Some(&masterlist_path),
            )?;
            let userlist = match &userlist_path {
                Some(path) => Some(crate::loot::load_loot_metadata(path)?),
                None => None,
            };
            let mut root_files = std::collections::HashMap::new();
            if let Ok(entries) = std::fs::read_dir(&data_dir) {
                for entry in entries.flatten() {
                    if entry.path().is_file()
                        && let Ok(name) = entry.file_name().into_string()
                    {
                        root_files
                            .entry(name.to_ascii_lowercase())
                            .or_insert_with(|| entry.path());
                    }
                }
            }
            let mut plugin_masters: std::collections::BTreeMap<String, Vec<String>> =
                std::collections::BTreeMap::new();
            let mut master_warnings = Vec::new();
            for plugin in &managed {
                let lower = plugin.name.to_ascii_lowercase();
                if let Some(path) = root_files.get(&lower) {
                    match crate::loot::read_plugin_masters(path) {
                        Ok(masters) => {
                            plugin_masters.insert(lower, masters);
                        }
                        Err(error) => master_warnings.push(format!(
                            "could not read plugin masters for '{}': {error}",
                            plugin.name
                        )),
                    }
                }
            }
            let mut report = crate::loot::apply_loot_order(
                &mut managed,
                &masterlist,
                userlist.as_ref(),
                &plugin_masters,
            );
            for warning in master_warnings {
                if !report.warnings.contains(&warning) {
                    report.warnings.push(warning);
                }
            }
            report.masterlist = Some(masterlist_path.display().to_string());
            report.userlist = userlist_path.map(|path| path.display().to_string());
            loot_report = Some(report);
        } else {
            loot_report = Some(crate::loot::LootSortReport {
                warnings: vec![
                    "LOOT sorting skipped: no Fallout 4 masterlist found (place one in ~/.config/modsmith/loot/fallout4/masterlist.yaml, set MODSMITH_LOOT_MASTERLIST, or pass --loot-masterlist)".to_owned(),
                ],
                ..crate::loot::LootSortReport::default()
            });
        }
    }
    let managed_names: std::collections::BTreeSet<String> = managed
        .iter()
        .map(|p| p.name.to_ascii_lowercase())
        .collect();
    // Plugins we managed on the previous sync must be removed even when their mod
    // was disabled since (otherwise they'd look like unmanaged entries).
    let state_path = store.plugins_dir().join(format!("{}.json", profile.name));
    let previous_managed: Vec<String> = if state_path.is_file() {
        std::fs::read(&state_path)
            .ok()
            .and_then(|data| serde_json::from_slice::<serde_json::Value>(&data).ok())
            .and_then(|value| {
                value
                    .get("managed")
                    .and_then(|m| m.as_array())
                    .map(|items| {
                        items
                            .iter()
                            .filter_map(|v| v.as_str().map(|s| s.to_ascii_lowercase()))
                            .collect()
                    })
            })
            .unwrap_or_default()
    } else {
        Vec::new()
    };
    let mut strip_names = managed_names.clone();
    strip_names.extend(previous_managed);

    let mut preserved_lines: Vec<String> = Vec::new();
    let mut preserved: Vec<String> = Vec::new();
    for raw_line in existing_text.lines() {
        let trimmed = raw_line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if trimmed.starts_with('#') {
            // Keep user comments except our own header.
            if !trimmed.contains("Managed by ModSmith") {
                preserved_lines.push(raw_line.to_owned());
            }
            continue;
        }
        let name = trimmed.strip_prefix('*').unwrap_or(trimmed).trim();
        if strip_names.contains(&name.to_ascii_lowercase()) {
            continue;
        }
        preserved_lines.push(raw_line.to_owned());
        preserved.push(name.to_owned());
    }

    let mut final_lines = preserved_lines.clone();
    for plugin in &managed {
        if plugin.enabled {
            final_lines.push(format!("*{}", plugin.name));
        } else {
            final_lines.push(plugin.name.clone());
        }
    }
    let mut output = String::from("# Managed by ModSmith; unmanaged entries preserved\n");
    for line in &final_lines {
        output.push_str(line);
        output.push('\n');
    }

    let managed_state: Vec<String> = managed.iter().map(|p| p.name.clone()).collect();
    let mut report = PluginsSyncReport {
        profile: profile.name.clone(),
        game: profile.game.clone(),
        plugins_txt: plugins_txt.display().to_string(),
        dry_run,
        written: false,
        backup_path: None,
        preserved,
        managed,
        final_lines,
        user_content_path: None,
        user_content_written: false,
        cc_plugins: Vec::new(),
        plugin_rules_applied,
        plugin_rule_warnings,
        loot: loot_report,
    };
    let user_content_path = if game == "fo4" {
        let path = sync_user_downloaded_content(
            &prefix,
            &report.final_lines,
            &cc_present,
            dry_run,
        )?;
        report.cc_plugins = cc_present.values().cloned().collect();
        report.user_content_path = Some(path.display().to_string());
        Some(path)
    } else {
        None
    };
    if !dry_run {
        if plugins_txt.is_file() {
            let backup = plugins_txt.with_extension("txt.modsmith.bak");
            std::fs::copy(&plugins_txt, &backup)?;
            report.backup_path = Some(backup.display().to_string());
        }
        atomic_write_text(&plugins_txt, &output)?;
        write_json_atomic(
            &state_path,
            &serde_json::json!({
                "profile": profile.name,
                "managed": managed_state,
                "updated_at": config::now_unix(),
            }),
        )?;
        report.written = true;
        report.user_content_written = user_content_path
            .as_ref()
            .is_some_and(|path| path.is_file());
    }
    Ok(report)
}

fn plugin_rule_array_names(value: &serde_json::Value) -> (Vec<String>, bool) {
    let mut names = Vec::new();
    let mut has_condition = false;
    match value {
        serde_json::Value::String(name) => {
            if !name.trim().is_empty() {
                names.push(name.trim().to_owned());
            }
        }
        serde_json::Value::Array(items) => {
            for item in items {
                let (mut item_names, conditioned) = plugin_rule_array_names(item);
                names.append(&mut item_names);
                has_condition |= conditioned;
            }
        }
        serde_json::Value::Object(map) => {
            if map.get("condition").is_some() {
                has_condition = true;
            }
            if let Some(name) = map.get("name").and_then(|value| value.as_str())
                && !name.trim().is_empty()
            {
                names.push(name.trim().to_owned());
            }
        }
        _ => {}
    }
    (names, has_condition)
}

fn cyclic_plugin_indices(count: usize, edges: &[(usize, usize)]) -> Vec<usize> {
    use std::collections::HashSet;
    let mut adjacency: Vec<Vec<usize>> = vec![Vec::new(); count];
    for &(before, after) in edges {
        if before < count && after < count {
            adjacency[before].push(after);
        }
    }
    fn reaches(
        adjacency: &[Vec<usize>],
        start: usize,
        current: usize,
        visited: &mut HashSet<usize>,
    ) -> bool {
        for &next in &adjacency[current] {
            if next == start {
                return true;
            }
            if visited.insert(next) && reaches(adjacency, start, next, visited) {
                return true;
            }
        }
        false
    }
    (0..count)
        .filter(|&index| {
            let mut visited = HashSet::new();
            reaches(&adjacency, index, index, &mut visited)
        })
        .collect()
}

fn stable_plugin_sort(
    count: usize,
    edges: &[(usize, usize)],
) -> std::result::Result<Vec<usize>, ()> {
    use std::collections::BTreeSet;
    let mut unique: BTreeSet<(usize, usize)> = BTreeSet::new();
    let mut adjacency: Vec<Vec<usize>> = vec![Vec::new(); count];
    let mut indegree = vec![0usize; count];
    for &(before, after) in edges {
        if before < count && after < count && before != after && unique.insert((before, after)) {
            adjacency[before].push(after);
            indegree[after] += 1;
        }
    }
    let mut ready: std::collections::BinaryHeap<std::cmp::Reverse<usize>> =
        std::collections::BinaryHeap::new();
    for (index, degree) in indegree.iter().enumerate() {
        if *degree == 0 {
            ready.push(std::cmp::Reverse(index));
        }
    }
    let mut order = Vec::with_capacity(count);
    while let Some(std::cmp::Reverse(index)) = ready.pop() {
        order.push(index);
        for &next in &adjacency[index] {
            indegree[next] -= 1;
            if indegree[next] == 0 {
                ready.push(std::cmp::Reverse(next));
            }
        }
    }
    if order.len() == count { Ok(order) } else { Err(()) }
}

/// Apply collection `pluginRules` (LOOT-style userlist) to the managed plugin
/// order: per-plugin `after`/`req`/`requires` edges and group `after` edges.
/// Rules touching a plugin that produces a warning are ignored for that plugin
/// while all other rules and the base load order are still applied. Cycles are
/// resolved by dropping the rules of the cyclic plugins (and warning), never by
/// failing the sync.
pub fn apply_plugin_rules(
    managed: &mut Vec<ManagedPlugin>,
    rules: &serde_json::Value,
) -> (usize, Vec<String>) {
    use std::collections::{BTreeSet, HashMap, HashSet};

    let mut warnings = Vec::new();
    let count = managed.len();
    let mut index_of: HashMap<String, usize> = HashMap::new();
    for (index, plugin) in managed.iter().enumerate() {
        index_of.insert(plugin.name.trim().to_ascii_lowercase(), index);
    }
    let mut warned_indices: HashSet<usize> = HashSet::new();
    let mut candidate_edges: Vec<(usize, usize, String)> = Vec::new();
    let mut plugin_groups: HashMap<usize, String> = HashMap::new();

    if let Some(entries) = rules.get("plugins").and_then(|value| value.as_array()) {
        for entry in entries {
            let Some(name) = entry.get("name").and_then(|value| value.as_str()) else {
                continue;
            };
            let Some(&plugin_index) = index_of.get(&name.trim().to_ascii_lowercase()) else {
                continue;
            };
            if let Some(group) = entry.get("group").and_then(|value| value.as_str()) {
                let group = group.trim().to_ascii_lowercase();
                if !group.is_empty() {
                    plugin_groups.insert(plugin_index, group);
                }
            }
            for key in ["after", "req", "requires"] {
                if let Some(value) = entry.get(key) {
                    let (names, conditioned) = plugin_rule_array_names(value);
                    if conditioned {
                        warned_indices.insert(plugin_index);
                        for target in &names {
                            if let Some(&target_index) = index_of.get(&target.to_ascii_lowercase()) {
                                warned_indices.insert(target_index);
                            }
                        }
                        warnings.push(format!(
                            "plugin rule '{name}' ({key}) has a condition; rule ignored for this plugin, rest applied"
                        ));
                        continue;
                    }
                    for target in names {
                        if let Some(&before_index) = index_of.get(&target.to_ascii_lowercase())
                            && before_index != plugin_index
                        {
                            candidate_edges.push((
                                before_index,
                                plugin_index,
                                format!("'{}' after '{}'", managed[plugin_index].name, target),
                            ));
                        }
                    }
                }
            }
            for key in ["inc", "incompatible"] {
                if let Some(value) = entry.get(key)
                    && !matches!(value, serde_json::Value::Null)
                {
                    warned_indices.insert(plugin_index);
                    let (names, _) = plugin_rule_array_names(value);
                    for target in &names {
                        if let Some(&target_index) = index_of.get(&target.to_ascii_lowercase()) {
                            warned_indices.insert(target_index);
                        }
                    }
                    warnings.push(format!(
                        "plugin rule '{name}' has '{key}' (incompatibility); rule ignored for this plugin, rest applied"
                    ));
                }
            }
        }
    }

    let mut group_after: HashMap<String, Vec<String>> = HashMap::new();
    if let Some(entries) = rules.get("groups").and_then(|value| value.as_array()) {
        for entry in entries {
            let Some(name) = entry.get("name").and_then(|value| value.as_str()) else {
                continue;
            };
            let Some(after) = entry.get("after") else {
                continue;
            };
            let (targets, conditioned) = plugin_rule_array_names(after);
            if conditioned {
                let group = name.trim().to_ascii_lowercase();
                for (&plugin_index, plugin_group) in &plugin_groups {
                    if *plugin_group == group {
                        warned_indices.insert(plugin_index);
                    }
                }
                warnings.push(format!(
                    "group rule '{name}' has a condition; rule ignored for this group, rest applied"
                ));
                continue;
            }
            if !targets.is_empty() {
                group_after.insert(
                    name.trim().to_ascii_lowercase(),
                    targets
                        .into_iter()
                        .map(|target| target.trim().to_ascii_lowercase())
                        .collect(),
                );
            }
        }
    }
    let mut group_members: HashMap<String, Vec<usize>> = HashMap::new();
    for (&plugin_index, group) in &plugin_groups {
        group_members.entry(group.clone()).or_default().push(plugin_index);
    }
    let group_names: Vec<String> = group_after.keys().cloned().collect();
    for group in group_names {
        let mut ancestors = HashSet::new();
        let mut stack = vec![group.clone()];
        while let Some(current) = stack.pop() {
            if let Some(parents) = group_after.get(&current) {
                for parent in parents {
                    if ancestors.insert(parent.clone()) {
                        stack.push(parent.clone());
                    }
                }
            }
        }
        if ancestors.contains(&group) {
            warnings.push(format!(
                "plugin group rule cycle involving '{group}'; cyclic group rules ignored, rest applied"
            ));
            ancestors.remove(&group);
        }
        let Some(members) = group_members.get(&group) else {
            continue;
        };
        for ancestor in ancestors {
            if let Some(parent_members) = group_members.get(&ancestor) {
                for &before_index in parent_members {
                    for &after_index in members {
                        if before_index != after_index {
                            candidate_edges.push((
                                before_index,
                                after_index,
                                format!(
                                    "'{}' before '{}' (group '{}' after '{}')",
                                    managed[before_index].name,
                                    managed[after_index].name,
                                    group,
                                    ancestor
                                ),
                            ));
                        }
                    }
                }
            }
        }
    }

    let mut active: Vec<(usize, usize, String)> = candidate_edges
        .into_iter()
        .filter(|(before, after, description)| {
            let keep = !warned_indices.contains(before) && !warned_indices.contains(after);
            if !keep {
                warnings.push(format!(
                    "ignored plugin rule touching warned plugin: {description}"
                ));
            }
            keep
        })
        .collect();
    if active.is_empty() {
        return (0, warnings);
    }
    let mut edges: Vec<(usize, usize)> = active
        .iter()
        .map(|(before, after, _)| (*before, *after))
        .collect();
    let mut order = match stable_plugin_sort(count, &edges) {
        Ok(order) => order,
        Err(()) => {
            let cyclic = cyclic_plugin_indices(count, &edges);
            if cyclic.is_empty() {
                warnings.push(
                    "pluginRules contain a cycle; plugin order left unchanged".to_owned(),
                );
                return (0, warnings);
            }
            let names: Vec<String> = cyclic
                .iter()
                .filter_map(|index| managed.get(*index).map(|plugin| plugin.name.clone()))
                .collect();
            warnings.push(format!(
                "pluginRules cycle involving {}; rules for these plugins ignored, rest applied",
                names.join(", ")
            ));
            let cyclic_set: HashSet<usize> = cyclic.into_iter().collect();
            active.retain(|(before, after, description)| {
                let keep = !cyclic_set.contains(before) && !cyclic_set.contains(after);
                if !keep {
                    warnings.push(format!("ignored cyclic plugin rule: {description}"));
                }
                keep
            });
            edges = active
                .iter()
                .map(|(before, after, _)| (*before, *after))
                .collect();
            match stable_plugin_sort(count, &edges) {
                Ok(order) => order,
                Err(()) => {
                    warnings.push(
                        "remaining pluginRules still contain a cycle; plugin order left unchanged"
                            .to_owned(),
                    );
                    return (0, warnings);
                }
            }
        }
    };
    let original = managed.clone();
    *managed = order
        .drain(..)
        .map(|index| original[index].clone())
        .collect();
    let unique_edges: BTreeSet<(usize, usize)> = active
        .iter()
        .map(|(before, after, _)| (*before, *after))
        .collect();
    (unique_edges.len(), warnings)
}

/// Keep `UserDownloadedContent.txt` consistent with the deployed content:
/// DLC lines are preserved, Creation Club lines are present (starred) only while
/// the CC mod is deployed, and all other plugin lines mirror `Plugins.txt`.
fn sync_user_downloaded_content(
    prefix: &Path,
    final_plugin_lines: &[String],
    cc_present: &std::collections::BTreeMap<String, String>,
    dry_run: bool,
) -> Result<PathBuf> {
    let path = games::fo4_local_appdata_dir(prefix).join("UserDownloadedContent.txt");
    let existing = if path.is_file() {
        std::fs::read_to_string(&path)?
    } else {
        String::new()
    };
    let mut comments: Vec<String> = Vec::new();
    let mut dlc_lines: Vec<String> = Vec::new();
    let mut cc_order: Vec<String> = Vec::new();
    let mut seen_cc: std::collections::BTreeSet<String> = std::collections::BTreeSet::new();
    for raw in existing.lines() {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            continue;
        }
        if trimmed.starts_with('#') {
            if !comments.iter().any(|c| c == trimmed) {
                comments.push(trimmed.to_owned());
            }
            continue;
        }
        let name = trimmed.strip_prefix('*').unwrap_or(trimmed).trim();
        let lower = name.to_ascii_lowercase();
        if lower.starts_with("dlc") {
            dlc_lines.push(raw.trim().to_owned());
        } else if is_cc_plugin_name(name)
            && is_plugin_name(name)
            && let Some(actual) = cc_present.get(&lower)
        {
            cc_order.push(format!("*{actual}"));
            seen_cc.insert(lower);
        }
    }
    if comments.is_empty() {
        comments.push("# This file is used by Fallout4 to keep track of your downloaded content.".to_owned());
        comments.push("# Please do not modify this file.".to_owned());
    }
    for (lower, actual) in cc_present {
        if !seen_cc.contains(lower) {
            cc_order.push(format!("*{actual}"));
        }
    }
    let mut out = String::new();
    for line in &comments {
        out.push_str(line);
        out.push('\n');
    }
    for line in &dlc_lines {
        out.push_str(line);
        out.push('\n');
    }
    for line in &cc_order {
        out.push_str(line);
        out.push('\n');
    }
    for line in final_plugin_lines {
        if !line.trim().is_empty() && !line.trim_start().starts_with('#') {
            out.push_str(line);
            out.push('\n');
        }
    }
    if !dry_run {
        if path.is_file() {
            let backup = path.with_extension("txt.modsmith.bak");
            std::fs::copy(&path, &backup)?;
        }
        atomic_write_text(&path, &out)?;
    }
    Ok(path)
}


#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn managed(names: &[&str]) -> Vec<ManagedPlugin> {
        names
            .iter()
            .map(|name| ManagedPlugin {
                name: (*name).to_owned(),
                mod_id: "0000000000000001".to_owned(),
                category: "FRAMEWORKS".to_owned(),
                enabled: true,
            })
            .collect()
    }

    #[test]
    fn plugin_rules_reorder_after_and_groups_stably() {
        let mut plugins = managed(&["a.esp", "b.esp", "c.esp", "d.esp"]);
        let rules = json!({
            "plugins": [
                {"name": "d.esp", "after": ["b.esp"]},
                {"name": "c.esp", "group": "late"}
            ],
            "groups": [
                {"name": "late", "after": ["early"]}
            ]
        });
        // No early group members, so only d after b applies.
        let (applied, warnings) = apply_plugin_rules(&mut plugins, &rules);
        assert_eq!(applied, 1);
        assert!(warnings.is_empty());
        assert_eq!(
            plugins.iter().map(|p| p.name.as_str()).collect::<Vec<_>>(),
            vec!["a.esp", "b.esp", "c.esp", "d.esp"]
        );
        let mut plugins = managed(&["a.esp", "b.esp", "c.esp", "d.esp"]);
        let rules = json!({
            "plugins": [
                {"name": "a.esp", "group": "late"},
                {"name": "d.esp", "group": "early"},
                {"name": "b.esp", "after": [{"name": "c.esp"}]}
            ],
            "groups": [{"name": "late", "after": ["early"]}]
        });
        let (applied, warnings) = apply_plugin_rules(&mut plugins, &rules);
        assert_eq!(applied, 2);
        assert!(warnings.is_empty());
        let names: Vec<&str> = plugins.iter().map(|p| p.name.as_str()).collect();
        // d (early) before a (late), and c before b; stable for unrelated.
        assert!(names.iter().position(|n| *n == "d.esp") < names.iter().position(|n| *n == "a.esp"));
        assert!(names.iter().position(|n| *n == "c.esp") < names.iter().position(|n| *n == "b.esp"));
    }

    #[test]
    fn plugin_rule_incompatible_ignores_that_plugin_but_applies_rest() {
        let mut plugins = managed(&["a.esp", "b.esp", "c.esp"]);
        let rules = json!({
            "plugins": [
                {"name": "a.esp", "after": ["c.esp"], "incompatible": ["x.esp"]},
                {"name": "b.esp", "after": ["c.esp"]}
            ]
        });
        let (applied, warnings) = apply_plugin_rules(&mut plugins, &rules);
        assert_eq!(applied, 1);
        assert!(warnings.iter().any(|w| w.contains("incompatibility")));
        assert!(warnings.iter().any(|w| w.contains("ignored plugin rule")));
        // Rule for a is ignored; b after c still moves c before b.
        let names: Vec<&str> = plugins.iter().map(|p| p.name.as_str()).collect();
        assert!(names.iter().position(|n| *n == "c.esp") < names.iter().position(|n| *n == "b.esp"));
    }

    #[test]
    fn plugin_rule_cycle_warns_and_applies_remaining_rules() {
        let mut plugins = managed(&["a.esp", "b.esp", "c.esp", "d.esp"]);
        let rules = json!({
            "plugins": [
                {"name": "a.esp", "after": ["b.esp"]},
                {"name": "b.esp", "after": ["a.esp"]},
                {"name": "c.esp", "after": ["d.esp"]}
            ]
        });
        let (applied, warnings) = apply_plugin_rules(&mut plugins, &rules);
        assert_eq!(applied, 1);
        assert!(warnings.iter().any(|w| w.contains("cycle")));
        assert_eq!(
            plugins.iter().map(|p| p.name.as_str()).collect::<Vec<_>>(),
            vec!["a.esp", "b.esp", "d.esp", "c.esp"]
        );
    }

    #[test]
    fn distinguishes_cc_content_from_cc_prefixed_mods() {
        assert!(is_cc_plugin_name("ccBGSFO4001-PipBoy(Black).esl"));
        assert!(is_cc_plugin_name("ccfsvfo4004-vrworkshopgnrplaza.esl"));
        assert!(is_cc_plugin_name("cczsef04001-bhouse.esm"));
        assert!(is_cc_plugin_name("ccBGSFO4115-X02.esl"));
        assert!(!is_cc_plugin_name("cclub - slocum joe's.esl"));
        assert!(!is_cc_plugin_name("Normal.esp"));
    }
}
