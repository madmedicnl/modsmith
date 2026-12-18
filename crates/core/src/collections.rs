use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::archive;
use crate::config;
use crate::download::{download_mod_file, map_nexus_error, sanitize_filename};
use crate::error::{Error, Result};
use crate::games;
use crate::ini::{self, IniApplied, IniTweakFile};
use crate::nexus::{CollectionRevisionInfo, NexusClient};
use crate::store::{AddOutcome, NexusRef, Store, write_json_atomic};

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct CollectionInfo {
    #[serde(default)]
    pub author: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub domain_name: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct CollectionModSource {
    #[serde(rename = "type", default)]
    pub kind: Option<String>,
    #[serde(default)]
    pub mod_id: Option<u64>,
    #[serde(default)]
    pub file_id: Option<u64>,
    #[serde(default)]
    pub md5: Option<String>,
    #[serde(default)]
    pub file_size: Option<u64>,
    #[serde(default)]
    pub logical_filename: Option<String>,
    #[serde(default)]
    pub file_expression: Option<String>,
    #[serde(default)]
    pub tag: Option<String>,
    #[serde(default)]
    pub url: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct CollectionModDetails {
    #[serde(default)]
    pub category: Option<String>,
    #[serde(rename = "type", default)]
    pub kind: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct CollectionMod {
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub version: String,
    #[serde(default)]
    pub optional: bool,
    #[serde(default)]
    pub domain_name: String,
    #[serde(default)]
    pub source: CollectionModSource,
    #[serde(default)]
    pub phase: Option<u32>,
    #[serde(default)]
    pub choices: Option<serde_json::Value>,
    #[serde(default)]
    pub details: Option<CollectionModDetails>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct CollectionPlugin {
    #[serde(default)]
    pub name: String,
    #[serde(default = "default_true")]
    pub enabled: bool,
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct CollectionLoadOrderEntry {
    pub id: String,
    #[serde(default)]
    pub name: String,
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default, rename = "modId")]
    pub mod_id: Option<String>,
    /// REDmod folder path from Vortex `data.redmodInfo.relativePath` (if present).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub redmod_path: Option<String>,
}

impl CollectionLoadOrderEntry {
    pub fn display_name(&self) -> &str {
        let name = self.name.trim();
        if name.is_empty() { &self.id } else { name }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq, Eq)]
pub struct CollectionFileLoadOrder {
    pub id: String,
    #[serde(default)]
    pub entries: Vec<CollectionLoadOrderEntry>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq, Eq)]
pub struct ModOrderEdge {
    pub before: String,
    pub after: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct CollectionManifest {
    #[serde(default)]
    pub info: CollectionInfo,
    #[serde(default)]
    pub mods: Vec<CollectionMod>,
    #[serde(default, rename = "modRules")]
    pub mod_rules: Vec<serde_json::Value>,
    #[serde(default, rename = "loadOrder")]
    pub load_order: serde_json::Value,
    #[serde(default, rename = "fbLoadOrders")]
    pub fb_load_orders: Vec<serde_json::Value>,
    #[serde(default)]
    pub tools: Vec<serde_json::Value>,
    #[serde(default)]
    pub plugins: Vec<CollectionPlugin>,
    #[serde(default, rename = "pluginRules")]
    pub plugin_rules: Option<serde_json::Value>,
    #[serde(default, rename = "collectionConfig")]
    pub collection_config: Option<serde_json::Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CollectionState {
    pub profile: String,
    pub game: String,
    pub domain: String,
    pub slug: String,
    pub name: String,
    pub revision: u32,
    pub revision_id: u64,
    pub collection_id: u64,
    pub installed_at: u64,
    pub manifest: CollectionManifest,
    #[serde(default)]
    pub ini_tweaks: Vec<IniTweakFile>,
    #[serde(default)]
    pub mod_rule_warnings: Vec<String>,
    #[serde(default)]
    pub mod_rule_conflicts: Vec<String>,
    #[serde(default)]
    pub plugin_rule_warnings: Vec<String>,
    /// Resolved collection `modRules` precedence edges (hard load-order
    /// constraints; category order is only used for unconstrained mods).
    #[serde(default)]
    pub mod_order_edges: Vec<ModOrderEdge>,
    /// Resolved collection file-based load orders (e.g. `cyberpunk2077-archive`).
    #[serde(default)]
    pub file_load_orders: Vec<CollectionFileLoadOrder>,
    /// Warnings about collection load orders/tools that are stored but not applied.
    #[serde(default)]
    pub load_order_warnings: Vec<String>,
    /// Collection `tools` entries as display names (not executed automatically).
    #[serde(default)]
    pub collection_tools: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct FomodNotice {
    pub mod_id: String,
    pub name: String,
    pub module_name: String,
    pub auto_selected: bool,
    pub reason: Option<String>,
    pub can_reconfigure: bool,
    pub hint: String,
}

#[derive(Debug, Clone, Serialize, Default)]
pub struct CollectionInstallReport {
    pub slug: String,
    pub name: String,
    pub revision: u32,
    pub revision_id: u64,
    pub collection_id: u64,
    pub profile: String,
    pub game: String,
    pub domain: String,
    pub dry_run: bool,
    pub include_optional: bool,
    pub mods_total: usize,
    pub mods_required: usize,
    pub mods_optional: usize,
    pub mods_installed: usize,
    pub mods_reused: usize,
    pub mods_skipped_optional: usize,
    pub mods_skipped_unsupported: usize,
    pub downloaded_bytes: u64,
    pub skipped_unsupported: Vec<String>,
    pub errors: Vec<String>,
    /// FOMOD mods installed with default options; reconfigure these if the mod
    /// has no in-game settings menu.
    pub fomod_defaulted: Vec<FomodNotice>,
    pub ini_tweaks_applied: Vec<IniApplied>,
    #[serde(default)]
    pub ini_tweak_warnings: Vec<String>,
    #[serde(default)]
    pub mod_rules_applied: Vec<String>,
    #[serde(default)]
    pub mod_rule_conflicts: Vec<String>,
    #[serde(default)]
    pub mod_rule_warnings: Vec<String>,
    #[serde(default)]
    pub file_load_orders: Vec<CollectionFileLoadOrder>,
    #[serde(default)]
    pub load_order_warnings: Vec<String>,
    #[serde(default)]
    pub collection_tools: Vec<String>,
    pub complete: bool,
    pub manifest_path: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct ModRulesReport {
    pub applied: Vec<String>,
    pub conflicts: Vec<String>,
    pub warnings: Vec<String>,
    pub reordered: bool,
}

fn parse_load_order_entries(value: Option<&serde_json::Value>) -> Vec<CollectionLoadOrderEntry> {
    let Some(value) = value else {
        return Vec::new();
    };
    let mut entries = Vec::new();
    if let Some(array) = value.as_array() {
        for item in array {
            let Some(object) = item.as_object() else {
                continue;
            };
            let id = object
                .get("id")
                .or_else(|| object.get("name"))
                .or_else(|| object.get("file"))
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|id| !id.is_empty());
            let Some(id) = id else {
                continue;
            };
            let name = object
                .get("name")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .unwrap_or(id)
                .to_owned();
            let enabled = object
                .get("enabled")
                .and_then(|v| v.as_bool())
                .unwrap_or(true);
            let mod_id = object.get("modId").map(|v| match v {
                serde_json::Value::String(text) => text.clone(),
                other => other.to_string(),
            });
            let redmod_path = object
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
    } else if let Some(object) = value.as_object() {
        // Some games/versions encode loadOrder as { "<mod/file id>": {pos, enabled} }.
        let mut keyed: Vec<(i64, CollectionLoadOrderEntry)> = object
            .iter()
            .filter_map(|(key, info)| {
                let id = info
                    .get("id")
                    .and_then(|v| v.as_str())
                    .unwrap_or(key)
                    .trim()
                    .to_owned();
                if id.is_empty() {
                    return None;
                }
                let name = info
                    .get("name")
                    .and_then(|v| v.as_str())
                    .unwrap_or(&id)
                    .to_owned();
                let enabled = info
                    .get("enabled")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(true);
                let position = info.get("pos").and_then(|v| v.as_i64()).unwrap_or(i64::MAX);
                Some((
                    position,
                    CollectionLoadOrderEntry {
                        id,
                        name,
                        enabled,
                        mod_id: None,
                        redmod_path: None,
                    },
                ))
            })
            .collect();
        keyed.sort_by_key(|(position, _)| *position);
        entries.extend(keyed.into_iter().map(|(_, entry)| entry));
    }
    entries
}

fn collection_tool_names(tools: &[serde_json::Value]) -> Vec<String> {
    let mut names = Vec::new();
    for (index, tool) in tools.iter().enumerate() {
        let name = if let Some(text) = tool.as_str() {
            text.trim().to_owned()
        } else if let Some(object) = tool.as_object() {
            ["name", "title", "label", "executable", "path"]
                .iter()
                .find_map(|key| {
                    object
                        .get(*key)
                        .and_then(|v| v.as_str())
                        .map(str::trim)
                        .filter(|text| !text.is_empty())
                        .map(str::to_owned)
                })
                .unwrap_or_else(|| format!("tool #{}", index + 1))
        } else {
            format!("tool #{}", index + 1)
        };
        if !name.is_empty() && !names.iter().any(|existing: &String| existing == &name) {
            names.push(name);
        }
    }
    names
}

/// Resolve collection `loadOrder`/`fbLoadOrders` into file-based load orders
/// that ModSmith can persist and apply. Currently `cyberpunk2077-archive`
/// (written to `archive/pc/mod/modlist.txt` at deploy) is supported; other
/// non-empty orders are stored but reported as warnings instead of aborting.
pub fn resolve_collection_load_orders(
    game: &str,
    manifest: &CollectionManifest,
) -> (Vec<CollectionFileLoadOrder>, Vec<String>, Vec<String>) {
    let mut orders: Vec<CollectionFileLoadOrder> = Vec::new();
    let mut warnings: Vec<String> = Vec::new();
    let mut push_order = |id: String, entries: Vec<CollectionLoadOrderEntry>| {
        if entries.is_empty() {
            return;
        }
        if let Some(existing) = orders.iter_mut().find(|order| order.id.eq_ignore_ascii_case(&id)) {
            existing.entries = entries;
        } else {
            orders.push(CollectionFileLoadOrder { id, entries });
        }
    };
    let load_entries = parse_load_order_entries(Some(&manifest.load_order));
    if !load_entries.is_empty() {
        if game == "cp2077" {
            push_order("cyberpunk2077-archive".to_owned(), load_entries.clone());
        } else {
            warnings.push(format!(
                "collection loadOrder ({} entries) is stored but not applied for game '{}' (only cp2077 archive order is written automatically)",
                load_entries.len(),
                game
            ));
            push_order("primary".to_owned(), load_entries);
        }
    }
    for raw in &manifest.fb_load_orders {
        let Some(object) = raw.as_object() else {
            continue;
        };
        let id = object
            .get("id")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|id| !id.is_empty());
        let Some(id) = id else {
            continue;
        };
        let entries = parse_load_order_entries(object.get("entries"));
        if entries.is_empty() {
            continue;
        }
        if game == "cp2077" && id.eq_ignore_ascii_case("cyberpunk2077-archive") {
            push_order("cyberpunk2077-archive".to_owned(), entries);
        } else if game == "cp2077" && id.eq_ignore_ascii_case("cyberpunk2077-redmod") {
            push_order("cyberpunk2077-redmod".to_owned(), entries);
        } else {
            let count = entries.len();
            push_order(id.to_owned(), entries);
            warnings.push(format!(
                "collection file load order '{}' ({} entries) is stored but not applied for game '{}'",
                id, count, game
            ));
        }
    }
    let tools = collection_tool_names(&manifest.tools);
    if !tools.is_empty() {
        warnings.push(format!(
            "collection defines {} tool(s) that are not executed automatically: {}",
            tools.len(),
            tools.join(", ")
        ));
    }
    (orders, warnings, tools)
}

pub fn inspect_collection(
    client: &NexusClient,
    slug: &str,
    domain: Option<&str>,
    revision: Option<u32>,
) -> Result<CollectionRevisionInfo> {
    client
        .collection_revision(slug, domain, revision)
        .map_err(map_nexus_error)
}

pub fn state_path(store: &Store, profile: &str) -> PathBuf {
    store.collections_dir().join(format!("{profile}.json"))
}

pub fn load_collection_state(store: &Store, profile: &str) -> Result<Option<CollectionState>> {
    let path = state_path(store, profile);
    if !path.exists() {
        return Ok(None);
    }
    let data = std::fs::read(&path)?;
    let state = serde_json::from_slice(&data).map_err(|e| {
        Error::Other(format!(
            "corrupt collection state {}: {e}",
            path.display()
        ))
    })?;
    Ok(Some(state))
}

pub fn save_collection_state(store: &Store, state: &CollectionState) -> Result<()> {
    write_json_atomic(&state_path(store, &state.profile), state)
}

/// Resolved modRules precedence edges from the collection installed in this
/// profile, as `(before_mod_id, after_mod_id)` pairs.
pub fn load_mod_order_edges(store: &Store, profile_name: &str) -> Result<Vec<(String, String)>> {
    Ok(load_collection_state(store, profile_name)?
        .map(|state| {
            state
                .mod_order_edges
                .into_iter()
                .map(|edge| (edge.before, edge.after))
                .collect()
        })
        .unwrap_or_default())
}

fn normalize_rule_identifier(raw: &str) -> String {
    let lower = raw.trim().to_ascii_lowercase();
    for ext in [".zip", ".7z", ".rar"] {
        if let Some(stripped) = lower.strip_suffix(ext) {
            return stripped.to_owned();
        }
    }
    lower
}

fn rule_identifier_matches(wanted: &str, candidate: &str) -> bool {
    let wanted = normalize_rule_identifier(wanted);
    let candidate = normalize_rule_identifier(candidate);
    if wanted.is_empty() || candidate.is_empty() {
        return false;
    }
    wanted == candidate
        || wanted
            .strip_prefix(candidate.as_str())
            .is_some_and(|rest| rest.starts_with('-'))
}

fn rule_reference_identifiers(value: &serde_json::Value) -> Vec<String> {
    let mut out = Vec::new();
    let mut push = |raw: &str| {
        let normalized = normalize_rule_identifier(raw);
        if !normalized.is_empty() && !out.contains(&normalized) {
            out.push(normalized);
        }
    };
    if let Some(text) = value.as_str() {
        push(text);
    }
    for key in [
        "fileExpression",
        "logicalFileName",
        "idHint",
        "name",
        "fileMD5",
        "md5",
    ] {
        if let Some(text) = value.get(key).and_then(|v| v.as_str()) {
            push(text);
        }
    }
    out
}

fn rule_reference_label(reference: &serde_json::Value) -> String {
    for key in ["logicalFileName", "fileExpression", "idHint", "name", "fileMD5"] {
        if let Some(text) = reference.get(key).and_then(|value| value.as_str())
            && !text.trim().is_empty()
        {
            return text.trim().to_owned();
        }
    }
    reference
        .as_str()
        .map(str::trim)
        .filter(|text| !text.is_empty())
        .unwrap_or("(unknown reference)")
        .to_owned()
}

fn reference_matches_manifest_item(reference: &serde_json::Value, item: &CollectionMod) -> bool {
    if let Some(md5) = reference
        .get("fileMD5")
        .or_else(|| reference.get("md5"))
        .and_then(|v| v.as_str())
        && item
            .source
            .md5
            .as_deref()
            .is_some_and(|candidate| candidate.eq_ignore_ascii_case(md5.trim()))
    {
        return true;
    }
    if let Some(tag) = reference.get("tag").and_then(|v| v.as_str())
        && item
            .source
            .tag
            .as_deref()
            .is_some_and(|candidate| candidate.eq_ignore_ascii_case(tag.trim()))
    {
        return true;
    }
    let refs = rule_reference_identifiers(reference);
    if refs.is_empty() {
        return false;
    }
    let mut ids: Vec<String> = vec![normalize_rule_identifier(&item.name)];
    if let Some(value) = &item.source.logical_filename {
        let lower = normalize_rule_identifier(value);
        if !lower.is_empty() && !ids.contains(&lower) {
            ids.push(lower);
        }
    }
    if let Some(value) = &item.source.file_expression {
        let lower = normalize_rule_identifier(value);
        if !lower.is_empty() && !ids.contains(&lower) {
            ids.push(lower);
        }
    }
    for reference_id in &refs {
        for candidate in &ids {
            if rule_identifier_matches(reference_id, candidate) {
                return true;
            }
        }
    }
    false
}

fn resolve_rule_mod(
    reference: &serde_json::Value,
    manifest: &CollectionManifest,
    records: &[crate::store::ModRecord],
) -> Option<(String, String)> {
    // Prefer an item from this collection; match the imported record by name.
    for item in &manifest.mods {
        if reference_matches_manifest_item(reference, item)
            && let Some(record) = records
                .iter()
                .find(|record| record.name.eq_ignore_ascii_case(item.name.trim()))
        {
            return Some((record.id.clone(), record.name.clone()));
        }
    }
    // External rule: match enabled profile records by name/filename/ID.
    let refs = rule_reference_identifiers(reference);
    for record in records {
        let mut ids = vec![
            normalize_rule_identifier(&record.name),
            normalize_rule_identifier(&record.id),
        ];
        if let Some(nexus) = &record.nexus {
            if let Some(file_name) = &nexus.file_name {
                ids.push(normalize_rule_identifier(file_name));
            }
            ids.push(format!("{}-{}", nexus.mod_id, nexus.file_id));
        }
        if refs
            .iter()
            .any(|wanted| ids.iter().any(|candidate| rule_identifier_matches(wanted, candidate)))
        {
            return Some((record.id.clone(), record.name.clone()));
        }
    }
    None
}

fn stable_topological_sort(
    mod_ids: &[String],
    edges: &[(String, String)],
) -> std::result::Result<Vec<String>, String> {
    if edges.is_empty() {
        return Ok(mod_ids.to_vec());
    }
    let mut index_of: std::collections::HashMap<&str, usize> = std::collections::HashMap::new();
    for (index, id) in mod_ids.iter().enumerate() {
        index_of.insert(id.as_str(), index);
    }
    let mut unique_edges: std::collections::BTreeSet<(usize, usize)> =
        std::collections::BTreeSet::new();
    let mut adjacency: Vec<Vec<usize>> = vec![Vec::new(); mod_ids.len()];
    let mut indegree = vec![0usize; mod_ids.len()];
    for (before, after) in edges {
        let (Some(&a), Some(&b)) = (index_of.get(before.as_str()), index_of.get(after.as_str()))
        else {
            continue;
        };
        if a == b {
            continue;
        }
        if unique_edges.insert((a, b)) {
            adjacency[a].push(b);
            indegree[b] += 1;
        }
    }
    let mut ready: std::collections::BinaryHeap<std::cmp::Reverse<usize>> =
        std::collections::BinaryHeap::new();
    for (index, degree) in indegree.iter().enumerate() {
        if *degree == 0 {
            ready.push(std::cmp::Reverse(index));
        }
    }
    let mut ordered = Vec::with_capacity(mod_ids.len());
    while let Some(std::cmp::Reverse(index)) = ready.pop() {
        ordered.push(mod_ids[index].clone());
        for &next in &adjacency[index] {
            indegree[next] -= 1;
            if indegree[next] == 0 {
                ready.push(std::cmp::Reverse(next));
            }
        }
    }
    if ordered.len() != mod_ids.len() {
        return Err("modRules contain a cycle".to_owned());
    }
    Ok(ordered)
}

fn cyclic_mod_ids(ids: &[String], edges: &[(String, String)]) -> Vec<String> {
    use std::collections::{HashMap, HashSet};
    let mut adjacency: HashMap<String, Vec<String>> = HashMap::new();
    for (before, after) in edges {
        adjacency
            .entry(before.clone())
            .or_default()
            .push(after.clone());
    }
    fn reaches(
        adjacency: &HashMap<String, Vec<String>>,
        start: &str,
        current: &str,
        visited: &mut HashSet<String>,
    ) -> bool {
        if let Some(nexts) = adjacency.get(current) {
            for next in nexts {
                if next == start {
                    return true;
                }
                if visited.insert(next.clone()) && reaches(adjacency, start, next, visited) {
                    return true;
                }
            }
        }
        false
    }
    ids.iter()
        .filter(|id| {
            let mut visited = HashSet::new();
            reaches(&adjacency, id.as_str(), id.as_str(), &mut visited)
        })
        .cloned()
        .collect()
}

/// Apply a stored collection's `modRules` (`before`/`after` ordering and
/// `conflicts` warnings) to the profile's mod order. Rules touching a mod that
/// produced a warning are ignored for that mod while the remaining rules and
/// the normal load order are still applied.
pub fn apply_collection_mod_rules(
    store: &Store,
    profile_name: &str,
    state: &mut CollectionState,
    dry_run: bool,
) -> Result<ModRulesReport> {
    use std::collections::HashSet;
    let mut profile = store.load_profile(profile_name)?;
    let mut records = Vec::new();
    for mod_id in &profile.mods {
        if let Ok(record) = store.load_mod(mod_id) {
            records.push(record);
        }
    }
    let mut report = ModRulesReport::default();
    let mut ignored_mods: HashSet<String> = HashSet::new();
    let mut ordering_rules: Vec<(String, String, String)> = Vec::new();
    let mut active_edges_for_state: Vec<(String, String)> = Vec::new();
    for rule in &state.manifest.mod_rules {
        let kind = rule
            .get("type")
            .and_then(|value| value.as_str())
            .unwrap_or("")
            .trim()
            .to_ascii_lowercase();
        let source_value = rule.get("source");
        let reference_value = rule.get("reference");
        let (Some(source_value), Some(reference_value)) = (source_value, reference_value) else {
            report
                .warnings
                .push(format!("modRule without source/reference ignored: {rule}"));
            continue;
        };
        let source = resolve_rule_mod(source_value, &state.manifest, &records);
        let reference = resolve_rule_mod(reference_value, &state.manifest, &records);
        match kind.as_str() {
            "before" | "after" => {
                let (Some((source_id, source_name)), Some((reference_id, reference_name))) =
                    (source.clone(), reference.clone())
                else {
                    if let Some((id, _)) = source.as_ref().or(reference.as_ref()) {
                        ignored_mods.insert(id.clone());
                    }
                    let missing = if source.is_none() {
                        rule_reference_label(source_value)
                    } else {
                        rule_reference_label(reference_value)
                    };
                    report.warnings.push(format!(
                        "{kind} rule skipped: mod not enabled/installed ({missing}); rules for affected mod(s) ignored, rest applied"
                    ));
                    continue;
                };
                let (before_id, before_name, after_id, after_name) = if kind == "before" {
                    (
                        source_id.clone(),
                        source_name.clone(),
                        reference_id.clone(),
                        reference_name.clone(),
                    )
                } else {
                    (
                        reference_id.clone(),
                        reference_name.clone(),
                        source_id.clone(),
                        source_name.clone(),
                    )
                };
                // Category is administrative only: modRules load-order edges
                // are hard constraints across categories (rules first, then
                // category for unconstrained mods, then existing order).
                ordering_rules.push((
                    before_id,
                    after_id,
                    format!("{kind}: '{before_name}' before '{after_name}'"),
                ));
            }
            "conflicts" => {
                if let (Some((source_id, source_name)), Some((reference_id, reference_name))) =
                    (source, reference)
                    && !source_id.eq_ignore_ascii_case(&reference_id)
                {
                    ignored_mods.insert(source_id);
                    ignored_mods.insert(reference_id);
                    let message = format!("'{source_name}' conflicts with '{reference_name}'");
                    report.conflicts.push(message.clone());
                    report.warnings.push(format!(
                        "collection conflict rule: {message}; ordering rules for these mod(s) ignored, rest applied"
                    ));
                }
            }
            "requires" | "recommends" | "provides" => {
                report
                    .warnings
                    .push(format!("modRule type '{kind}' is stored but not enforced"));
            }
            other => {
                report
                    .warnings
                    .push(format!("unsupported modRule type '{other}' ignored"));
            }
        }
    }
    if !ordering_rules.is_empty() {
        let mut active: Vec<(String, String, String)> = ordering_rules
            .iter()
            .filter(|(before, after, description)| {
                let keep = !ignored_mods.contains(before) && !ignored_mods.contains(after);
                if !keep {
                    report.warnings.push(format!(
                        "ignored rule touching warned mod: {description}"
                    ));
                }
                keep
            })
            .cloned()
            .collect();
        let mut edges: Vec<(String, String)> = active
            .iter()
            .map(|(before, after, _)| (before.clone(), after.clone()))
            .collect();
        let mut ordered = match stable_topological_sort(&profile.mods, &edges) {
            Ok(order) => Some(order),
            Err(_) => {
                let cyclic = cyclic_mod_ids(&profile.mods, &edges);
                if cyclic.is_empty() {
                    report
                        .warnings
                        .push("modRules contain a cycle; profile order left unchanged".to_owned());
                    None
                } else {
                    report.warnings.push(format!(
                        "cycle in modRules involving {}; rules for these mod(s) ignored, rest applied",
                        cyclic.join(", ")
                    ));
                    let cyclic_lower: HashSet<String> =
                        cyclic.iter().map(|id| id.to_ascii_lowercase()).collect();
                    active.retain(|(before, after, description)| {
                        let keep = !cyclic_lower.contains(&before.to_ascii_lowercase())
                            && !cyclic_lower.contains(&after.to_ascii_lowercase());
                        if !keep {
                            report.warnings.push(format!(
                                "ignored cycle rule: {description}"
                            ));
                        }
                        keep
                    });
                    edges = active
                        .iter()
                        .map(|(before, after, _)| (before.clone(), after.clone()))
                        .collect();
                    match stable_topological_sort(&profile.mods, &edges) {
                        Ok(order) => Some(order),
                        Err(_) => {
                            report.warnings.push(
                                "remaining modRules still contain a cycle; profile order left unchanged"
                                    .to_owned(),
                            );
                            None
                        }
                    }
                }
            }
        };
        active_edges_for_state = active
            .iter()
            .map(|(before, after, _)| (before.clone(), after.clone()))
            .collect();
        report.applied = active
            .iter()
            .map(|(_, _, description)| description.clone())
            .collect();
        if let Some(order) = ordered.take()
            && order != profile.mods
        {
            report.reordered = true;
            if !dry_run {
                profile.mods = order;
                store.save_profile(&profile)?;
            }
        }
    }
    state.mod_rule_warnings = report.warnings.clone();
    state.mod_rule_conflicts = report.conflicts.clone();
    state.mod_order_edges = active_edges_for_state
        .into_iter()
        .map(|(before, after)| ModOrderEdge { before, after })
        .collect();
    if !dry_run {
        save_collection_state(store, state)?;
    }
    Ok(report)
}

fn find_manifest(dir: &Path) -> Option<PathBuf> {
    let direct = dir.join("collection.json");
    if direct.is_file() {
        return Some(direct);
    }
    for entry in walkdir::WalkDir::new(dir).max_depth(3).into_iter().flatten() {
        if entry.file_type().is_file() && entry.file_name().to_str() == Some("collection.json") {
            return Some(entry.path().to_path_buf());
        }
    }
    None
}

fn download_and_extract_collection(
    store: &Store,
    client: &NexusClient,
    revision: &CollectionRevisionInfo,
    slug: &str,
    domain: &str,
) -> Result<(CollectionManifest, PathBuf)> {
    let archive_path = store
        .downloads_dir()
        .join(domain)
        .join("collections")
        .join(format!(
            "{slug}-r{}-{}.7z",
            revision.revision_number, revision.id
        ));
    if !archive_path.is_file() {
        client
            .download_collection_archive(revision, &archive_path)
            .map_err(map_nexus_error)?;
    }
    let temp = store.tmp_dir().join(format!(
        "collection-{}-{}-{}",
        sanitize_filename(slug),
        revision.revision_number,
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&temp);
    archive::extract(&archive_path, &temp)?;
    let manifest_path = find_manifest(&temp).ok_or_else(|| {
        Error::Other(format!(
            "collection archive has no collection.json: {}",
            archive_path.display()
        ))
    })?;
    let data = std::fs::read(&manifest_path)?;
    let manifest: CollectionManifest = serde_json::from_slice(&data)
        .map_err(|e| Error::Other(format!("invalid collection.json: {e}")))?;
    Ok((manifest, temp))
}

fn collect_ini_tweaks(extract_dir: &Path) -> Vec<IniTweakFile> {
    let Some(tweak_dir) = std::fs::read_dir(extract_dir).ok().and_then(|entries| {
        entries
            .filter_map(|e| e.ok())
            .map(|e| e.path())
            .find(|p| {
                p.is_dir()
                    && p.file_name()
                        .and_then(|n| n.to_str())
                        .is_some_and(|n| n.eq_ignore_ascii_case("INI Tweaks"))
            })
    }) else {
        return Vec::new();
    };
    let mut tweaks = Vec::new();
    let Ok(entries) = std::fs::read_dir(&tweak_dir) else {
        return Vec::new();
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_file()
            || path
                .extension()
                .and_then(|e| e.to_str())
                .is_none_or(|e| !e.eq_ignore_ascii_case("ini"))
        {
            continue;
        }
        let Some(stem) = path.file_stem().and_then(|s| s.to_str()) else {
            continue;
        };
        // "Req - Allow Modding - 1 [Fallout4].ini" -> target Fallout4.ini
        let Some(open) = stem.rfind(" [") else {
            continue;
        };
        if !stem.ends_with(']') {
            continue;
        }
        let name = stem[..open].trim().to_owned();
        let mut target = stem[open + 2..stem.len() - 1].trim().to_owned();
        if !target.to_ascii_lowercase().ends_with(".ini") {
            target.push_str(".ini");
        }
        let Ok(content) = std::fs::read_to_string(&path) else {
            continue;
        };
        tweaks.push(IniTweakFile {
            name,
            target_file: target,
            content,
        });
    }
    tweaks.sort_by(|a, b| a.target_file.cmp(&b.target_file).then(a.name.cmp(&b.name)));
    tweaks
}

fn find_bundle_dir(extract_dir: &Path, item: &CollectionMod) -> Option<PathBuf> {
    let bundled = std::fs::read_dir(extract_dir)
        .ok()?
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .find(|p| {
            p.is_dir()
                && p.file_name()
                    .and_then(|n| n.to_str())
                    .is_some_and(|n| n.eq_ignore_ascii_case("bundled"))
        })?;
    let mut candidates: Vec<String> = Vec::new();
    for candidate in [
        item.source.file_expression.clone(),
        item.source.logical_filename.clone(),
        Some(item.name.clone()),
    ]
    .into_iter()
    .flatten()
    {
        if !candidate.trim().is_empty() {
            candidates.push(candidate.trim().to_ascii_lowercase());
        }
    }
    let dirs: Vec<PathBuf> = std::fs::read_dir(&bundled)
        .ok()?
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .filter(|p| p.is_dir())
        .collect();
    for candidate in &candidates {
        if let Some(found) = dirs.iter().find(|dir| {
            dir.file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|name| name.to_ascii_lowercase() == *candidate)
        }) {
            return Some(found.clone());
        }
    }
    for candidate in &candidates {
        if let Some(found) = dirs.iter().find(|dir| {
            dir.file_name().and_then(|n| n.to_str()).is_some_and(|name| {
                let lower = name.to_ascii_lowercase();
                lower.starts_with(candidate.as_str()) || candidate.starts_with(&lower)
            })
        }) {
            return Some(found.clone());
        }
    }
    None
}

fn zip_dir(src_dir: &Path, zip_path: &Path) -> Result<()> {
    if let Some(parent) = zip_path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let file = std::fs::File::create(zip_path)?;
    let mut writer = zip::ZipWriter::new(file);
    let options = zip::write::SimpleFileOptions::default()
        .compression_method(zip::CompressionMethod::Deflated);
    let mut files: Vec<PathBuf> = walkdir::WalkDir::new(src_dir)
        .follow_links(false)
        .into_iter()
        .filter_map(|e| e.ok())
        .filter(|e| e.file_type().is_file())
        .map(|e| e.path().to_path_buf())
        .collect();
    files.sort();
    for file_path in files {
        let rel = file_path
            .strip_prefix(src_dir)
            .map_err(|e| Error::Other(e.to_string()))?;
        let rel_name = rel
            .components()
            .map(|c| c.as_os_str().to_string_lossy())
            .collect::<Vec<_>>()
            .join("/");
        writer
            .start_file(rel_name, options)
            .map_err(|e| Error::Other(format!("bundle zip entry: {e}")))?;
        let mut source = std::fs::File::open(&file_path)?;
        std::io::copy(&mut source, &mut writer)?;
    }
    writer
        .finish()
        .map_err(|e| Error::Other(format!("finishing bundle zip: {e}")))?;
    Ok(())
}

fn register_mod(
    store: &Store,
    profile_name: &str,
    outcome: &AddOutcome,
    report: &mut CollectionInstallReport,
) -> Result<()> {
    if outcome.created {
        report.mods_installed += 1;
    } else {
        report.mods_reused += 1;
    }
    if let Some(applied) = &outcome.record.fomod
        && applied.auto_selected
        && !report
            .fomod_defaulted
            .iter()
            .any(|notice| notice.mod_id == outcome.record.id)
    {
        report.fomod_defaulted.push(FomodNotice {
            mod_id: outcome.record.id.clone(),
            name: outcome.record.name.clone(),
            module_name: applied.module_name.clone(),
            auto_selected: applied.auto_selected,
            reason: applied.reason.clone(),
            can_reconfigure: applied.config.is_some(),
            hint: format!(
                "modsmith mods configure {} --fomod-choices <file.json>",
                outcome.record.id
            ),
        });
    }
    store.enable_mod(profile_name, &outcome.record.id)?;
    Ok(())
}

#[allow(clippy::too_many_arguments)]
pub fn install_collection(
    store: &Store,
    client: &NexusClient,
    slug: &str,
    revision: Option<u32>,
    profile_name: &str,
    dry_run: bool,
    include_optional: bool,
    prefix_override: Option<&Path>,
) -> Result<CollectionInstallReport> {
    let profile = store.load_profile(profile_name)?;
    let domain = games::nexus_domain(&profile.game)
        .ok_or_else(|| Error::Invalid(format!("unknown game '{}'", profile.game)))?
        .to_owned();
    let rev = client
        .collection_revision(slug, Some(&domain), revision)
        .map_err(map_nexus_error)?;
    let mut report = CollectionInstallReport {
        slug: slug.to_owned(),
        name: rev.collection.name.clone(),
        revision: rev.revision_number,
        revision_id: rev.id,
        collection_id: rev.collection_id,
        profile: profile.name.clone(),
        game: profile.game.clone(),
        domain: domain.clone(),
        dry_run,
        include_optional,
        mods_total: rev.mod_count as usize,
        ..Default::default()
    };
    if dry_run {
        let optional = rev.mod_files.iter().filter(|m| m.optional).count();
        report.mods_optional = optional;
        report.mods_required = rev.mod_files.len().saturating_sub(optional);
        if !include_optional {
            report.mods_skipped_optional = optional;
        }
        report.complete = true;
        return Ok(report);
    }

    let (manifest, extract_dir) =
        download_and_extract_collection(store, client, &rev, slug, &domain)?;
    if !manifest.info.domain_name.is_empty()
        && manifest.info.domain_name.to_ascii_lowercase() != domain
    {
        let _ = std::fs::remove_dir_all(&extract_dir);
        return Err(Error::Invalid(format!(
            "collection '{slug}' is for game '{}' but profile '{profile_name}' is for '{}'",
            manifest.info.domain_name, domain
        )));
    }

    let ini_tweaks = collect_ini_tweaks(&extract_dir);
    let outcome = (|| -> Result<()> {
        let mut indexed: Vec<(usize, &CollectionMod)> =
            manifest.mods.iter().enumerate().collect();
        indexed.sort_by_key(|(index, m)| (m.phase.unwrap_or(0), *index));

        for (_, item) in &indexed {
            if item.optional {
                report.mods_optional += 1;
                if !include_optional {
                    report.mods_skipped_optional += 1;
                    continue;
                }
            } else {
                report.mods_required += 1;
            }
            let kind = item
                .source
                .kind
                .as_deref()
                .unwrap_or("nexus")
                .to_ascii_lowercase();
            match kind.as_str() {
                "nexus" => {
                    let (Some(mod_id), Some(file_id)) = (item.source.mod_id, item.source.file_id)
                    else {
                        report.mods_skipped_unsupported += 1;
                        report
                            .skipped_unsupported
                            .push(format!("{} (nexus source without modId/fileId)", item.name));
                        continue;
                    };
                    let download = match download_mod_file(
                        store,
                        client,
                        &domain,
                        mod_id,
                        file_id,
                        None,
                        item.source.md5.as_deref(),
                    ) {
                        Ok(download) => download,
                        Err(error) => {
                            report.errors.push(format!("{}: {error}", item.name));
                            continue;
                        }
                    };
                    if !download.reused {
                        report.downloaded_bytes += download.bytes;
                    }
                    let archive = PathBuf::from(&download.path);
                    match store.add_archive_full(
                        &archive,
                        Some(&item.name),
                        Some(NexusRef {
                            game: profile.game.clone(),
                            mod_id,
                            file_id,
                            file_name: Some(download.file_name.clone()),
                            collection: Some(format!("{slug}@{}", rev.revision_number)),
                        }),
                        item.choices.as_ref(),
                    ) {
                        Ok(outcome) => {
                            if let Some(category) = item
                                .details
                                .as_ref()
                                .and_then(|details| details.category.as_deref())
                            {
                                let _ = store.set_nexus_category(&outcome.record.id, category);
                            }
                            if let Err(error) = register_mod(store, profile_name, &outcome, &mut report)
                            {
                                report.errors.push(format!("{}: {error}", item.name));
                            }
                        }
                        Err(error) => {
                            report.errors.push(format!("{}: {error}", item.name));
                        }
                    }
                }
                "bundle" => {
                    let Some(bundle_dir) = find_bundle_dir(&extract_dir, item) else {
                        report.mods_skipped_unsupported += 1;
                        report
                            .skipped_unsupported
                            .push(format!("{} (bundle payload not found in archive)", item.name));
                        continue;
                    };
                    let zip_path = store
                        .downloads_dir()
                        .join(&domain)
                        .join("collections")
                        .join(format!("{slug}-r{}", rev.revision_number))
                        .join(format!("{}.zip", sanitize_filename(&item.name)));
                    if let Err(error) = zip_dir(&bundle_dir, &zip_path) {
                        report.errors.push(format!("{}: {error}", item.name));
                        continue;
                    }
                    let outcome = match store.add_archive_full_opts(
                        &zip_path,
                        Some(&item.name),
                        None,
                        None,
                        false,
                    ) {
                        Ok(outcome) => outcome,
                        Err(error) => {
                            report.errors.push(format!("{}: {error}", item.name));
                            continue;
                        }
                    };
                    let is_dinput = item
                        .details
                        .as_ref()
                        .and_then(|d| d.kind.as_deref())
                        .is_some_and(|kind| kind.eq_ignore_ascii_case("dinput"));
                    if is_dinput
                        && let Err(error) = store.set_deploy_root(&outcome.record.id, Some("game"))
                    {
                        report.errors.push(format!("{}: {error}", item.name));
                        continue;
                    }
                    if let Some(category) = item
                        .details
                        .as_ref()
                        .and_then(|details| details.category.as_deref())
                    {
                        let _ = store.set_nexus_category(&outcome.record.id, category);
                    }
                    if let Err(error) = register_mod(store, profile_name, &outcome, &mut report) {
                        report.errors.push(format!("{}: {error}", item.name));
                    }
                }
                other => {
                    report.mods_skipped_unsupported += 1;
                    report
                        .skipped_unsupported
                        .push(format!("{} (source {other})", item.name));
                }
            }
        }

        if !ini_tweaks.is_empty() {
            match profile.game.as_str() {
                "fo4" => {
                    let prefix = match prefix_override {
                        Some(path) => Some(path.to_path_buf()),
                        None => games::detect_fo4(None)?.and_then(|install| {
                            install.prefix_dir.map(PathBuf::from)
                        }),
                    };
                    match prefix {
                        Some(prefix) => {
                            let ini_dir = games::fo4_documents_dir(&prefix);
                            match ini::apply_tweaks(&ini_dir, &ini_tweaks, false) {
                                Ok(applied) => report.ini_tweaks_applied = applied,
                                Err(error) => report
                                    .errors
                                    .push(format!("applying INI tweaks failed: {error}")),
                            }
                        }
                        None => report.errors.push(
                            "INI tweaks not applied: Fallout 4 Proton prefix not found (pass --prefix-path)"
                                .to_owned(),
                        ),
                    }
                }
                "cp2077" => match games::detect_cp2077(None)? {
                    Some(install) => {
                        let root = PathBuf::from(&install.data_dir);
                        match ini::apply_cp2077_tweaks(&root, &ini_tweaks, false) {
                            Ok((applied, warnings)) => {
                                report.ini_tweaks_applied = applied;
                                report.ini_tweak_warnings.extend(warnings);
                            }
                            Err(error) => report
                                .errors
                                .push(format!("applying CP2077 INI tweaks failed: {error}")),
                        }
                    }
                    None => report.ini_tweak_warnings.push(
                        "CP2077 INI tweaks not applied: Cyberpunk 2077 install not found"
                            .to_owned(),
                    ),
                },
                other => report.ini_tweak_warnings.push(format!(
                    "INI tweaks not applied for game '{other}' yet"
                )),
            }
        }

        let (file_load_orders, load_order_warnings, collection_tools) =
            resolve_collection_load_orders(&profile.game, &manifest);
        report.file_load_orders = file_load_orders.clone();
        report.load_order_warnings = load_order_warnings.clone();
        report.collection_tools = collection_tools.clone();
        // Persist the full manifest and INI tweaks for load order and later reference.
        let mut state = CollectionState {
            profile: profile.name.clone(),
            game: profile.game.clone(),
            domain: domain.clone(),
            slug: slug.to_owned(),
            name: rev.collection.name.clone(),
            revision: rev.revision_number,
            revision_id: rev.id,
            collection_id: rev.collection_id,
            installed_at: config::now_unix(),
            manifest: manifest.clone(),
            ini_tweaks,
            mod_rule_warnings: Vec::new(),
            mod_rule_conflicts: Vec::new(),
            plugin_rule_warnings: Vec::new(),
            mod_order_edges: Vec::new(),
            file_load_orders,
            load_order_warnings,
            collection_tools,
        };
        let path = state_path(store, profile_name);
        write_json_atomic(&path, &state)?;
        report.manifest_path = Some(path.display().to_string());
        match apply_collection_mod_rules(store, profile_name, &mut state, false) {
            Ok(rules) => {
                report.mod_rules_applied = rules.applied;
                report.mod_rule_conflicts = rules.conflicts;
                report.mod_rule_warnings = rules.warnings;
            }
            Err(error) => report
                .errors
                .push(format!("applying collection modRules failed: {error}")),
        }
        Ok(())
    })();
    let _ = std::fs::remove_dir_all(&extract_dir);
    outcome?;
    report.complete = report.errors.is_empty();
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_collection_manifest_subset() {
        let json = r#"{
            "info": {"author": "someone", "name": "Test Collection", "domainName": "cyberpunk2077"},
            "mods": [
                {"name": "Core", "version": "1.0", "optional": false, "phase": 1,
                 "domainName": "cyberpunk2077",
                 "source": {"type": "nexus", "modId": 123, "fileId": 456, "md5": "abc",
                            "logicalFilename": "Core", "updatePolicy": "exact"},
                 "choices": {"1": ["2"]}},
                {"name": "Bundled", "version": "2", "optional": true,
                 "source": {"type": "bundle", "fileExpression": "Bundled - x.zip (v1)"},
                 "details": {"type": "dinput"}},
                {"name": "External", "version": "2", "optional": true,
                 "source": {"type": "direct", "url": "https://example.com/x.zip"}}
            ],
            "plugins": [{"name": "Core.esp", "enabled": true}, {"name": "Off.esp", "enabled": false}],
            "modRules": [{"type": "before", "reference": {"fileExpression": "a"}, "source": {"fileExpression": "b"}}],
            "fbLoadOrders": [{"id": "cyberpunk2077-archive", "entries": []}],
            "collectionConfig": {"recommendNewProfile": false}
        }"#;
        let manifest: CollectionManifest = serde_json::from_str(json).unwrap();
        assert_eq!(manifest.info.name, "Test Collection");
        assert_eq!(manifest.info.domain_name, "cyberpunk2077");
        assert_eq!(manifest.mods.len(), 3);
        assert_eq!(manifest.mods[0].source.mod_id, Some(123));
        assert_eq!(manifest.mods[0].source.file_id, Some(456));
        assert_eq!(manifest.mods[0].phase, Some(1));
        assert_eq!(manifest.mods[0].choices.as_ref().unwrap()["1"][0], "2");
        assert!(manifest.mods[1].optional);
        assert_eq!(manifest.mods[1].source.kind.as_deref(), Some("bundle"));
        assert_eq!(
            manifest.mods[1].source.file_expression.as_deref(),
            Some("Bundled - x.zip (v1)")
        );
        assert_eq!(
            manifest.mods[1].details.as_ref().unwrap().kind.as_deref(),
            Some("dinput")
        );
        assert_eq!(manifest.mods[2].source.kind.as_deref(), Some("direct"));
        assert_eq!(manifest.plugins.len(), 2);
        assert!(manifest.plugins[0].enabled);
        assert!(!manifest.plugins[1].enabled);
        assert_eq!(manifest.mod_rules.len(), 1);
        assert_eq!(manifest.fb_load_orders.len(), 1);
    }

    #[test]
    fn resolves_cp2077_file_load_orders_and_settings_warnings() {
        let manifest: CollectionManifest = serde_json::from_str(
            r#"{
                "info": {"name": "CP order", "domainName": "cyberpunk2077"},
                "mods": [],
                "loadOrder": [],
                "fbLoadOrders": [
                    {"id": "cyberpunk2077-archive", "entries": [
                        {"id": "b.archive", "name": "b.archive", "enabled": true, "modId": "mod-b"},
                        {"id": "a.archive", "name": "a.archive", "enabled": false, "modId": "mod-a"}
                    ]},
                    {"id": "cyberpunk2077-redmod", "entries": [
                        {"id": "some-vortex-id", "name": "some display", "enabled": true,
                         "data": {"redmodInfo": {"relativePath": "mods\\SomeRed"}}}
                    ]},
                    {"id": "cyberpunk2077-redmod-empty", "entries": []}
                ],
                "tools": [{"name": "Tool A", "path": "tools/a.exe"}, {"name": "Tool A"}]
            }"#,
        )
        .unwrap();
        let (orders, warnings, tools) = resolve_collection_load_orders("cp2077", &manifest);
        assert_eq!(orders.len(), 2);
        let archive = orders
            .iter()
            .find(|order| order.id == "cyberpunk2077-archive")
            .unwrap();
        assert_eq!(archive.entries.len(), 2);
        assert_eq!(archive.entries[0].id, "b.archive");
        assert!(!archive.entries[1].enabled);
        assert_eq!(tools, vec!["Tool A".to_owned()]);
        let text = warnings.join("\n");
        assert!(!text.contains("not applied automatically"));
        assert!(text.contains("Tool A"));
        let redmod = orders
            .iter()
            .find(|order| order.id == "cyberpunk2077-redmod")
            .unwrap();
        assert_eq!(redmod.entries.len(), 1);
        assert_eq!(redmod.entries[0].redmod_path.as_deref(), Some(r"mods\SomeRed"));

        let legacy: CollectionManifest = serde_json::from_str(
            r#"{
                "info": {"name": "Legacy", "domainName": "cyberpunk2077"},
                "mods": [],
                "loadOrder": [
                    {"id": "v.archive", "name": "v.archive", "enabled": true},
                    {"id": "u.archive", "name": "u.archive", "enabled": true}
                ]
            }"#,
        )
        .unwrap();
        let (orders, warnings, _) = resolve_collection_load_orders("cp2077", &legacy);
        assert_eq!(orders.len(), 1);
        assert_eq!(orders[0].id, "cyberpunk2077-archive");
        assert_eq!(orders[0].entries[0].id, "v.archive");
        assert!(warnings.is_empty());

        let keyed: CollectionManifest = serde_json::from_str(
            r#"{
                "info": {"name": "Keyed", "domainName": "cp2077"},
                "mods": [],
                "loadOrder": {"first.pak": {"enabled": true, "pos": 0}, "second.pak": {"enabled": true, "pos": 1}}
            }"#,
        )
        .unwrap();
        let (orders, warnings, _) = resolve_collection_load_orders("cp2077", &keyed);
        assert_eq!(orders[0].entries[0].id, "first.pak");
        assert!(warnings.is_empty());
    }

    #[test]
    fn stable_toposort_orders_rules_and_detects_cycles() {
        let ids: Vec<String> = ["a", "b", "c", "d"].into_iter().map(str::to_owned).collect();
        let ordered = stable_topological_sort(
            &ids,
            &[
                ("c".to_owned(), "a".to_owned()),
                ("b".to_owned(), "d".to_owned()),
            ],
        )
        .unwrap();
        assert_eq!(ordered, vec!["b", "c", "a", "d"]);
        assert!(stable_topological_sort(
            &ids,
            &[
                ("a".to_owned(), "b".to_owned()),
                ("b".to_owned(), "a".to_owned()),
            ],
        )
        .is_err());
    }

    #[test]
    fn mod_rules_reorder_same_category_profile_mods() {
        let tmp = tempfile::tempdir().unwrap();
        let store = Store::open(tmp.path().join("store")).unwrap();
        let write_mod = |id: &str, name: &str, category: &str| {
            let dir = store.mods_dir().join(id);
            std::fs::create_dir_all(&dir).unwrap();
            let record = crate::store::ModRecord {
                id: id.to_owned(),
                name: name.to_owned(),
                source: "test".to_owned(),
                archive_sha256: String::new(),
                archive_size: 0,
                added_at: 0,
                files: Vec::new(),
                nexus: None,
                fomod: None,
                category: Some(category.to_owned()),
                deploy_root: None,
                game: Some("fo4".to_owned()),
                nexus_category: None,
            data_root: None,
            };
            write_json_atomic(&dir.join("meta.json"), &record).unwrap();
        };
        write_mod("aaaaaaaaaaaaaaaa", "First Mod", "VISUALS");
        write_mod("bbbbbbbbbbbbbbbb", "Second Mod", "VISUALS");
        write_mod("cccccccccccccccc", "Other Mod", "GAMEPLAY");
        let mut profile = store.create_profile("main", "fo4").unwrap();
        profile.mods = vec![
            "bbbbbbbbbbbbbbbb".to_owned(),
            "aaaaaaaaaaaaaaaa".to_owned(),
            "cccccccccccccccc".to_owned(),
        ];
        store.save_profile(&profile).unwrap();
        let manifest: CollectionManifest = serde_json::from_str(
            r#"{
                "info": {"name": "Rules", "domainName": "fallout4"},
                "mods": [
                    {"name": "First Mod", "version": "1", "source": {"type": "nexus", "logicalFilename": "First Mod"}},
                    {"name": "Second Mod", "version": "1", "source": {"type": "nexus", "logicalFilename": "Second Mod"}},
                    {"name": "Other Mod", "version": "1", "source": {"type": "nexus", "logicalFilename": "Other Mod"}}
                ],
                "modRules": [
                    {"type": "before", "source": {"logicalFileName": "First Mod"}, "reference": {"logicalFileName": "Second Mod"}}
                ]
            }"#,
        )
        .unwrap();
        let mut state = CollectionState {
            profile: "main".to_owned(),
            game: "fo4".to_owned(),
            domain: "fallout4".to_owned(),
            slug: "rules".to_owned(),
            name: "Rules".to_owned(),
            revision: 1,
            revision_id: 1,
            collection_id: 1,
            installed_at: 0,
            manifest,
            ini_tweaks: Vec::new(),
            mod_rule_warnings: Vec::new(),
            mod_rule_conflicts: Vec::new(),
            plugin_rule_warnings: Vec::new(),
            mod_order_edges: Vec::new(),
            file_load_orders: Vec::new(),
            load_order_warnings: Vec::new(),
            collection_tools: Vec::new(),
        };
        let report = apply_collection_mod_rules(&store, "main", &mut state, false).unwrap();
        assert!(report.reordered);
        assert_eq!(report.applied.len(), 1);
        assert!(report.warnings.is_empty());
        let profile = store.load_profile("main").unwrap();
        assert_eq!(
            profile.mods,
            vec![
                "aaaaaaaaaaaaaaaa".to_owned(),
                "bbbbbbbbbbbbbbbb".to_owned(),
                "cccccccccccccccc".to_owned()
            ]
        );
    }

    #[test]
    fn mod_rule_warning_ignores_only_affected_rules_and_applies_rest() {
        let tmp = tempfile::tempdir().unwrap();
        let store = Store::open(tmp.path().join("store")).unwrap();
        let write_mod = |id: &str, name: &str, category: &str| {
            let dir = store.mods_dir().join(id);
            std::fs::create_dir_all(&dir).unwrap();
            let record = crate::store::ModRecord {
                id: id.to_owned(),
                name: name.to_owned(),
                source: "test".to_owned(),
                archive_sha256: String::new(),
                archive_size: 0,
                added_at: 0,
                files: Vec::new(),
                nexus: None,
                fomod: None,
                category: Some(category.to_owned()),
                deploy_root: None,
                game: Some("fo4".to_owned()),
                nexus_category: None,
            data_root: None,
            };
            write_json_atomic(&dir.join("meta.json"), &record).unwrap();
        };
        write_mod("aaaaaaaaaaaaaaaa", "First Mod", "VISUALS");
        write_mod("bbbbbbbbbbbbbbbb", "Second Mod", "VISUALS");
        write_mod("cccccccccccccccc", "Other Mod", "GAMEPLAY");
        write_mod("dddddddddddddddd", "Fourth Mod", "VISUALS");
        let mut profile = store.create_profile("main", "fo4").unwrap();
        profile.mods = vec![
            "bbbbbbbbbbbbbbbb".to_owned(),
            "aaaaaaaaaaaaaaaa".to_owned(),
            "cccccccccccccccc".to_owned(),
            "dddddddddddddddd".to_owned(),
        ];
        store.save_profile(&profile).unwrap();
        let manifest: CollectionManifest = serde_json::from_str(
            r#"{
                "info": {"name": "Rules", "domainName": "fallout4"},
                "mods": [
                    {"name": "First Mod", "version": "1", "source": {"type": "nexus", "logicalFilename": "First Mod"}},
                    {"name": "Second Mod", "version": "1", "source": {"type": "nexus", "logicalFilename": "Second Mod"}},
                    {"name": "Other Mod", "version": "1", "source": {"type": "nexus", "logicalFilename": "Other Mod"}},
                    {"name": "Fourth Mod", "version": "1", "source": {"type": "nexus", "logicalFilename": "Fourth Mod"}}
                ],
                "modRules": [
                    {"type": "before", "source": {"logicalFileName": "First Mod"}, "reference": {"logicalFileName": "Second Mod"}},
                    {"type": "conflicts", "source": {"logicalFileName": "Other Mod"}, "reference": {"logicalFileName": "Fourth Mod"}}
                ]
            }"#,
        )
        .unwrap();
        let mut state = CollectionState {
            profile: "main".to_owned(),
            game: "fo4".to_owned(),
            domain: "fallout4".to_owned(),
            slug: "rules".to_owned(),
            name: "Rules".to_owned(),
            revision: 1,
            revision_id: 1,
            collection_id: 1,
            installed_at: 0,
            manifest,
            ini_tweaks: Vec::new(),
            mod_rule_warnings: Vec::new(),
            mod_rule_conflicts: Vec::new(),
            plugin_rule_warnings: Vec::new(),
            mod_order_edges: Vec::new(),
            file_load_orders: Vec::new(),
            load_order_warnings: Vec::new(),
            collection_tools: Vec::new(),
        };
        let report = apply_collection_mod_rules(&store, "main", &mut state, false).unwrap();
        assert!(report.reordered);
        assert_eq!(report.applied.len(), 1);
        assert!(report.warnings.iter().any(|w| w.contains("conflict")));
        let profile = store.load_profile("main").unwrap();
        // The valid First -> Second rule is still applied; only the warned
        // Other/Fourth conflict is isolated.
        assert_eq!(profile.mods[0], "aaaaaaaaaaaaaaaa");
        assert_eq!(profile.mods[1], "bbbbbbbbbbbbbbbb");
        assert_eq!(state.mod_rule_warnings, report.warnings);
        assert_eq!(
            state.mod_order_edges,
            vec![ModOrderEdge {
                before: "aaaaaaaaaaaaaaaa".to_owned(),
                after: "bbbbbbbbbbbbbbbb".to_owned()
            }]
        );
    }

    #[test]
    fn cross_category_mod_rules_are_hard_load_order_edges() {
        let tmp = tempfile::tempdir().unwrap();
        let store = Store::open(tmp.path().join("store")).unwrap();
        let write_mod = |id: &str, name: &str, category: &str| {
            let dir = store.mods_dir().join(id);
            std::fs::create_dir_all(&dir).unwrap();
            let record = crate::store::ModRecord {
                id: id.to_owned(),
                name: name.to_owned(),
                source: "test".to_owned(),
                archive_sha256: String::new(),
                archive_size: 0,
                added_at: 0,
                files: Vec::new(),
                nexus: None,
                fomod: None,
                category: Some(category.to_owned()),
                deploy_root: None,
                game: Some("fo4".to_owned()),
                nexus_category: None,
            data_root: None,
            };
            write_json_atomic(&dir.join("meta.json"), &record).unwrap();
        };
        write_mod("aaaaaaaaaaaaaaaa", "Gameplay Mod", "GAMEPLAY");
        write_mod("bbbbbbbbbbbbbbbb", "Visual Mod", "VISUALS");
        let mut profile = store.create_profile("main", "fo4").unwrap();
        profile.mods = vec!["aaaaaaaaaaaaaaaa".to_owned(), "bbbbbbbbbbbbbbbb".to_owned()];
        store.save_profile(&profile).unwrap();
        let manifest: CollectionManifest = serde_json::from_str(
            r#"{
                "info": {"name": "Rules", "domainName": "fallout4"},
                "mods": [
                    {"name": "Gameplay Mod", "version": "1", "source": {"type": "nexus", "logicalFilename": "Gameplay Mod"}},
                    {"name": "Visual Mod", "version": "1", "source": {"type": "nexus", "logicalFilename": "Visual Mod"}}
                ],
                "modRules": [
                    {"type": "after", "source": {"logicalFileName": "Gameplay Mod"}, "reference": {"logicalFileName": "Visual Mod"}}
                ]
            }"#,
        )
        .unwrap();
        let mut state = CollectionState {
            profile: "main".to_owned(),
            game: "fo4".to_owned(),
            domain: "fallout4".to_owned(),
            slug: "rules".to_owned(),
            name: "Rules".to_owned(),
            revision: 1,
            revision_id: 1,
            collection_id: 1,
            installed_at: 0,
            manifest,
            ini_tweaks: Vec::new(),
            mod_rule_warnings: Vec::new(),
            mod_rule_conflicts: Vec::new(),
            plugin_rule_warnings: Vec::new(),
            mod_order_edges: Vec::new(),
            file_load_orders: Vec::new(),
            load_order_warnings: Vec::new(),
            collection_tools: Vec::new(),
        };
        let report = apply_collection_mod_rules(&store, "main", &mut state, false).unwrap();
        // Gameplay Mod after Visual Mod: rule overrides category order.
        assert_eq!(report.applied.len(), 1);
        assert!(report.warnings.is_empty());
        assert_eq!(
            state.mod_order_edges,
            vec![ModOrderEdge {
                before: "bbbbbbbbbbbbbbbb".to_owned(),
                after: "aaaaaaaaaaaaaaaa".to_owned()
            }]
        );
        let categories = [("aaaaaaaaaaaaaaaa", Some("GAMEPLAY")), ("bbbbbbbbbbbbbbbb", Some("VISUALS"))];
        let sorted = crate::loadorder::sort_mod_ids_with_edges(
            &profile.mods,
            |id| categories.iter().find(|(candidate, _)| *candidate == id).and_then(|(_, c)| c.map(str::to_owned)),
            &[("bbbbbbbbbbbbbbbb".to_owned(), "aaaaaaaaaaaaaaaa".to_owned())],
        );
        assert_eq!(sorted, vec!["bbbbbbbbbbbbbbbb", "aaaaaaaaaaaaaaaa"]);
    }

    #[test]
    fn matches_mod_rule_references_by_md5_name_and_idhint() {
        let manifest: CollectionManifest = serde_json::from_str(
            r#"{
                "info": {"name": "Rules", "domainName": "fallout4"},
                "mods": [
                    {"name": "ENB Helper for Fallout 4", "version": "1.0.2",
                     "source": {"type": "nexus", "modId": 56566, "fileId": 268795,
                                "md5": "bbf65ccae4a6e350a8eb80c361ae702e",
                                "logicalFilename": "ENB Helper for Fallout 4"}},
                    {"name": "NAC X Legacy edition", "version": "1.0.0",
                     "source": {"type": "nexus", "modId": 46722, "fileId": 1,
                                "logicalFilename": "NAC X Legacy edition"}}
                ]
            }"#,
        )
        .unwrap();
        let helper = crate::store::ModRecord {
            id: "aaaaaaaaaaaaaaaa".to_owned(),
            name: "ENB Helper for Fallout 4".to_owned(),
            source: "test".to_owned(),
            archive_sha256: String::new(),
            archive_size: 0,
            added_at: 0,
            files: Vec::new(),
            nexus: None,
            fomod: None,
            category: Some("VISUALS".to_owned()),
            deploy_root: None,
            game: Some("fo4".to_owned()),
            nexus_category: None,
            data_root: None,
        };
        let nac = crate::store::ModRecord {
            id: "bbbbbbbbbbbbbbbb".to_owned(),
            name: "NAC X Legacy edition".to_owned(),
            ..helper.clone()
        };
        let records = vec![helper.clone(), nac.clone()];
        let by_md5 = rule_reference_identifiers(&serde_json::json!({
            "fileMD5": "bbf65ccae4a6e350a8eb80c361ae702e",
            "logicalFileName": "ENB Helper for Fallout 4",
            "versionMatch": "1.0.2"
        }));
        assert!(rule_reference_identifiers(&serde_json::json!({"fileMD5": "bbf65ccae4a6e350a8eb80c361ae702e"})).len() == 1);
        assert!(by_md5.iter().any(|id| id == "bbf65ccae4a6e350a8eb80c361ae702e"));
        assert_eq!(
            resolve_rule_mod(
                &serde_json::json!({"fileMD5": "bbf65ccae4a6e350a8eb80c361ae702e"}),
                &manifest,
                &records
            )
            .unwrap()
            .0,
            helper.id
        );
        assert_eq!(
            resolve_rule_mod(
                &serde_json::json!({"idHint": "NAC X Legacy edition-46722-1-0-0-1596620706"}),
                &manifest,
                &records
            )
            .unwrap()
            .0,
            nac.id
        );
        assert!(resolve_rule_mod(
            &serde_json::json!({"logicalFileName": "Not Installed"}),
            &manifest,
            &records
        )
        .is_none());
    }
    #[test]
    fn mod_rule_identifiers_match_bundle_tags_and_zip_suffixes() {
        let item = CollectionMod {
            name: "[Module 02 - Settings] FallUI - Minimal.zip".to_owned(),
            source: CollectionModSource {
                kind: Some("bundle".to_owned()),
                file_expression: Some(
                    "Bundled - [Module 02 - Settings] FallUI - Minimal.zip (v_63_)".to_owned(),
                ),
                tag: Some("N_ykpPtEGz".to_owned()),
                ..Default::default()
            },
            ..Default::default()
        };
        assert!(reference_matches_manifest_item(
            &serde_json::json!({"fileExpression": "[Module 02 - Settings] FallUI - Minimal"}),
            &item
        ));
        assert!(reference_matches_manifest_item(
            &serde_json::json!({"tag": "N_ykpPtEGz", "fileExpression": "something else"}),
            &item
        ));
        assert!(!reference_matches_manifest_item(
            &serde_json::json!({"fileExpression": "[Module 05 - Settings] FallUI - Minimal"}),
            &item
        ));
    }

}
