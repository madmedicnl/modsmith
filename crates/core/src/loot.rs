use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::io::Read;
use std::path::{Path, PathBuf};

use regex::{Regex, RegexBuilder};
use serde::{Deserialize, Serialize};
use serde_yaml::Value as YamlValue;

use crate::config;
use crate::error::{Error, Result};
use crate::plugins::ManagedPlugin;

const DEFAULT_GROUP: &str = "default";

/// Report for applying a LOOT masterlist/userlist to a managed plugin list.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
pub struct LootSortReport {
    /// Whether the masterlist order was actually applied.
    pub applied: bool,
    /// Masterlist file used, when one was found.
    pub masterlist: Option<String>,
    /// Userlist file used, when one was found.
    pub userlist: Option<String>,
    /// Number of group definitions loaded.
    pub groups: usize,
    /// Number of plugin metadata entries loaded (masterlist + userlist).
    pub metadata_entries: usize,
    /// Number of sorting constraints applied to the plugin graph.
    pub constraints_applied: usize,
    /// Number of plugins whose position changed in the final order.
    pub plugins_moved: usize,
    /// Warnings (condition-skipped rules, unknown groups, cycles, missing files).
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, Default)]
pub struct LootMetadata {
    pub groups: Vec<LootGroupRule>,
    pub plugins: Vec<LootPluginRule>,
}

#[derive(Debug, Clone)]
pub struct LootGroupRule {
    pub name: String,
    pub after: Vec<LootRef>,
}

#[derive(Debug, Clone)]
pub struct LootPluginRule {
    pub name: String,
    pub group: Option<LootGroupRef>,
    pub after: Vec<LootRef>,
    pub req: Vec<LootRef>,
    pub inc: Vec<LootRef>,
}

#[derive(Debug, Clone)]
pub struct LootGroupRef {
    pub name: String,
    pub conditional: bool,
}

#[derive(Debug, Clone)]
pub struct LootRef {
    pub name: String,
    pub conditional: bool,
}

fn mapping_get<'a>(map: &'a serde_yaml::Mapping, key: &str) -> Option<&'a YamlValue> {
    map.iter()
        .find(|(candidate, _)| candidate.as_str() == Some(key))
        .map(|(_, value)| value)
}

fn parse_ref_value(value: &YamlValue) -> Vec<LootRef> {
    match value {
        YamlValue::String(name) => {
            let trimmed = name.trim();
            if trimmed.is_empty() {
                Vec::new()
            } else {
                vec![LootRef {
                    name: trimmed.to_owned(),
                    conditional: false,
                }]
            }
        }
        YamlValue::Sequence(items) => {
            let mut out = Vec::new();
            for item in items {
                out.extend(parse_ref_value(item));
            }
            out
        }
        YamlValue::Mapping(map) => {
            let Some(name) = mapping_get(map, "name").and_then(YamlValue::as_str) else {
                return Vec::new();
            };
            let trimmed = name.trim();
            if trimmed.is_empty() {
                return Vec::new();
            }
            vec![LootRef {
                name: trimmed.to_owned(),
                conditional: mapping_get(map, "condition").is_some(),
            }]
        }
        _ => Vec::new(),
    }
}

fn parse_group_value(value: &YamlValue) -> Option<LootGroupRef> {
    match value {
        YamlValue::String(name) => {
            let trimmed = name.trim();
            (!trimmed.is_empty()).then(|| LootGroupRef {
                name: trimmed.to_owned(),
                conditional: false,
            })
        }
        YamlValue::Mapping(map) => {
            let name = mapping_get(map, "name").and_then(YamlValue::as_str)?.trim();
            (!name.is_empty()).then(|| LootGroupRef {
                name: name.to_owned(),
                conditional: mapping_get(map, "condition").is_some(),
            })
        }
        _ => None,
    }
}

/// Parse a LOOT masterlist or userlist YAML string. Only the fields relevant
/// to plugin sorting (`groups`, `plugins[].group/after/req/inc`) are read;
/// message/dirty/globals sections are ignored.
pub fn parse_loot_metadata(text: &str) -> Result<LootMetadata> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let root: YamlValue = serde_yaml::from_str(text)
        .map_err(|error| Error::Invalid(format!("invalid LOOT YAML: {error}")))?;
    let Some(root_map) = root.as_mapping() else {
        return Err(Error::Invalid(
            "LOOT metadata is not a YAML mapping".to_owned(),
        ));
    };
    let mut metadata = LootMetadata::default();
    if let Some(groups) = mapping_get(root_map, "groups").and_then(YamlValue::as_sequence) {
        for item in groups {
            let Some(map) = item.as_mapping() else {
                continue;
            };
            let Some(name) = mapping_get(map, "name").and_then(YamlValue::as_str) else {
                continue;
            };
            let name = name.trim();
            if name.is_empty() {
                continue;
            }
            let after = mapping_get(map, "after")
                .map(parse_ref_value)
                .unwrap_or_default();
            metadata.groups.push(LootGroupRule {
                name: name.to_owned(),
                after,
            });
        }
    }
    if let Some(plugins) = mapping_get(root_map, "plugins").and_then(YamlValue::as_sequence) {
        for item in plugins {
            let Some(map) = item.as_mapping() else {
                continue;
            };
            let Some(name) = mapping_get(map, "name").and_then(YamlValue::as_str) else {
                continue;
            };
            let name = name.trim();
            if name.is_empty() {
                continue;
            }
            metadata.plugins.push(LootPluginRule {
                name: name.to_owned(),
                group: mapping_get(map, "group").and_then(parse_group_value),
                after: mapping_get(map, "after")
                    .map(parse_ref_value)
                    .unwrap_or_default(),
                req: mapping_get(map, "req")
                    .map(parse_ref_value)
                    .unwrap_or_default(),
                inc: mapping_get(map, "inc")
                    .map(parse_ref_value)
                    .unwrap_or_default(),
            });
        }
    }
    Ok(metadata)
}

pub fn load_loot_metadata(path: &Path) -> Result<LootMetadata> {
    let bytes = std::fs::read(path)?;
    let text = String::from_utf8(bytes).map_err(|error| {
        Error::Invalid(format!(
            "LOOT masterlist {} is not valid UTF-8: {error}",
            path.display()
        ))
    })?;
    parse_loot_metadata(&text)
}

fn scan_prefix_for_masterlist(prefix: &Path) -> Option<PathBuf> {
    let users = prefix.join("drive_c").join("users");
    let entries = std::fs::read_dir(users).ok()?;
    let mut users: Vec<PathBuf> = entries
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.is_dir())
        .collect();
    users.sort();
    for user in users {
        let candidate = user
            .join("AppData")
            .join("Local")
            .join("LOOT")
            .join("games")
            .join("Fallout4")
            .join("masterlist.yaml");
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    None
}

fn config_masterlist_candidates() -> Vec<PathBuf> {
    let Some(config_dir) = config::config_dir() else {
        return Vec::new();
    };
    vec![
        config_dir
            .join("loot")
            .join("fallout4")
            .join("masterlist.yaml"),
        config_dir
            .join("loot")
            .join("fallout4-masterlist.yaml"),
    ]
}

fn config_userlist_candidates() -> Vec<PathBuf> {
    let Some(config_dir) = config::config_dir() else {
        return Vec::new();
    };
    vec![
        config_dir
            .join("loot")
            .join("fallout4")
            .join("userlist.yaml"),
        config_dir
            .join("loot")
            .join("fallout4-userlist.yaml"),
    ]
}

/// Find a Fallout 4 LOOT masterlist. Precedence:
/// explicit path > `MODSMITH_LOOT_MASTERLIST` > ModSmith config dir
/// (`<config>/loot/fallout4/masterlist.yaml`) > LOOT cache in the game prefix >
/// LOOT caches in the default Steam Fallout 4 prefix, `~/Faugus/*` and `~/.wine`.
pub fn find_masterlist(explicit: Option<&Path>, game_prefix: Option<&Path>) -> Result<Option<PathBuf>> {
    if let Some(path) = explicit {
        if !path.is_file() {
            return Err(Error::NotFound(format!(
                "LOOT masterlist not found: {}",
                path.display()
            )));
        }
        return Ok(Some(path.to_path_buf()));
    }
    if let Some(env_path) = std::env::var_os("MODSMITH_LOOT_MASTERLIST")
        && !env_path.is_empty()
    {
        let path = PathBuf::from(env_path);
        if !path.is_file() {
            return Err(Error::NotFound(format!(
                "LOOT masterlist from MODSMITH_LOOT_MASTERLIST not found: {}",
                path.display()
            )));
        }
        return Ok(Some(path));
    }
    for candidate in config_masterlist_candidates() {
        if candidate.is_file() {
            return Ok(Some(candidate));
        }
    }
    if let Some(prefix) = game_prefix
        && let Some(found) = scan_prefix_for_masterlist(prefix)
    {
        return Ok(Some(found));
    }
    if let Some(home) = std::env::var_os("HOME").map(PathBuf::from) {
        let steam_prefix = home
            .join(".local")
            .join("share")
            .join("Steam")
            .join("steamapps")
            .join("compatdata")
            .join(crate::games::FO4_APP_ID)
            .join("pfx");
        if let Some(found) = scan_prefix_for_masterlist(&steam_prefix) {
            return Ok(Some(found));
        }
        if let Ok(entries) = std::fs::read_dir(home.join("Faugus")) {
            let mut prefixes: Vec<PathBuf> = entries
                .flatten()
                .map(|entry| entry.path())
                .filter(|path| path.is_dir())
                .collect();
            prefixes.sort();
            for prefix in prefixes {
                if let Some(found) = scan_prefix_for_masterlist(&prefix) {
                    return Ok(Some(found));
                }
            }
        }
        if let Some(found) = scan_prefix_for_masterlist(&home.join(".wine")) {
            return Ok(Some(found));
        }
    }
    Ok(None)
}

/// Find a LOOT userlist for Fallout 4. Precedence: explicit path >
/// `MODSMITH_LOOT_USERLIST` > ModSmith config dir
/// (`<config>/loot/fallout4/userlist.yaml`) > `userlist.yaml` next to the
/// detected masterlist.
pub fn find_userlist(explicit: Option<&Path>, masterlist: Option<&Path>) -> Result<Option<PathBuf>> {
    if let Some(path) = explicit {
        if !path.is_file() {
            return Err(Error::NotFound(format!(
                "LOOT userlist not found: {}",
                path.display()
            )));
        }
        return Ok(Some(path.to_path_buf()));
    }
    if let Some(env_path) = std::env::var_os("MODSMITH_LOOT_USERLIST")
        && !env_path.is_empty()
    {
        let path = PathBuf::from(env_path);
        if !path.is_file() {
            return Err(Error::NotFound(format!(
                "LOOT userlist from MODSMITH_LOOT_USERLIST not found: {}",
                path.display()
            )));
        }
        return Ok(Some(path));
    }
    for candidate in config_userlist_candidates() {
        if candidate.is_file() {
            return Ok(Some(candidate));
        }
    }
    if let Some(masterlist) = masterlist
        && let Some(parent) = masterlist.parent()
    {
        let candidate = parent.join("userlist.yaml");
        if candidate.is_file() {
            return Ok(Some(candidate));
        }
    }
    Ok(None)
}

/// Read the `MAST` subrecords from a Fallout 4 ESP/ESM/ESL `TES4` header.
pub fn read_plugin_masters(path: &Path) -> Result<Vec<String>> {
    let mut file = std::fs::File::open(path)?;
    let mut header = [0u8; 24];
    file.read_exact(&mut header)?;
    if &header[0..4] != b"TES4" {
        return Err(Error::Invalid(format!(
            "{} is not a TES4 plugin (missing TES4 header)",
            path.display()
        )));
    }
    let data_size = u32::from_le_bytes([header[4], header[5], header[6], header[7]]) as usize;
    if data_size > 8 * 1024 * 1024 {
        return Err(Error::Invalid(format!(
            "{} has an unexpectedly large TES4 header ({data_size} bytes)",
            path.display()
        )));
    }
    let mut data = vec![0u8; data_size];
    file.read_exact(&mut data)?;
    let mut masters = Vec::new();
    let mut pos = 0usize;
    while pos + 6 <= data.len() {
        let kind = &data[pos..pos + 4];
        let size = u16::from_le_bytes([data[pos + 4], data[pos + 5]]) as usize;
        let start = pos + 6;
        let Some(end) = start.checked_add(size) else {
            break;
        };
        if end > data.len() {
            break;
        }
        if kind == b"MAST" {
            let payload = &data[start..end];
            let len = payload.iter().position(|&byte| byte == 0).unwrap_or(payload.len());
            if let Ok(name) = std::str::from_utf8(&payload[..len]) {
                let name = name.trim();
                if !name.is_empty() {
                    masters.push(name.to_owned());
                }
            }
        }
        pos = end;
    }
    Ok(masters)
}

fn looks_like_regex_pattern(name: &str) -> bool {
    name.chars()
        .any(|ch| matches!(ch, '*' | '+' | '?' | '[' | ']' | '{' | '}' | '(' | ')' | '|' | '^' | '$' | '\\'))
}

#[derive(Debug, Clone)]
struct CompiledRule {
    raw_name: String,
    regex: Option<Regex>,
    group: Option<LootGroupRef>,
    after: Vec<LootRef>,
    req: Vec<LootRef>,
    inc: Vec<LootRef>,
}

impl CompiledRule {
    fn matches(&self, plugin_name: &str) -> bool {
        self.raw_name.eq_ignore_ascii_case(plugin_name)
            || self
                .regex
                .as_ref()
                .is_some_and(|regex| regex.is_match(plugin_name))
    }
}

fn compile_rules(rules: &[LootPluginRule], warnings: &mut Vec<String>) -> Vec<CompiledRule> {
    rules
        .iter()
        .map(|rule| {
            let regex = if looks_like_regex_pattern(&rule.name) {
                match RegexBuilder::new(&format!("^(?:{})$", rule.name))
                    .case_insensitive(true)
                    .build()
                {
                    Ok(regex) => Some(regex),
                    Err(error) => {
                        push_warning(
                            warnings,
                            format!(
                                "LOOT metadata pattern '{}' is not a valid regex ({error}); literal matching only",
                                rule.name
                            ),
                        );
                        None
                    }
                }
            } else {
                None
            };
            CompiledRule {
                raw_name: rule.name.clone(),
                regex,
                group: rule.group.clone(),
                after: rule.after.clone(),
                req: rule.req.clone(),
                inc: rule.inc.clone(),
            }
        })
        .collect()
}

fn push_warning(warnings: &mut Vec<String>, message: String) {
    if !warnings.iter().any(|existing| existing == &message) {
        warnings.push(message);
    }
}

fn stable_plugin_sort(
    count: usize,
    edges: &[(usize, usize)],
) -> std::result::Result<Vec<usize>, ()> {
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
    if order.len() == count {
        Ok(order)
    } else {
        Err(())
    }
}

fn cyclic_plugin_indices(count: usize, edges: &[(usize, usize)]) -> Vec<usize> {
    let mut adjacency: Vec<Vec<usize>> = vec![Vec::new(); count];
    for &(before, after) in edges {
        if before < count && after < count && before != after {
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

/// Apply LOOT group/after/req rules, plugin master dependencies and an optional
/// userlist to `managed`. The existing order is preserved as the stable
/// tie-breaker for plugins that are not constrained relative to each other.
/// Cycles are resolved by ignoring the rules of the plugins involved, with a
/// warning; sorting never removes plugins.
pub fn apply_loot_order(
    managed: &mut Vec<ManagedPlugin>,
    masterlist: &LootMetadata,
    userlist: Option<&LootMetadata>,
    plugin_masters: &BTreeMap<String, Vec<String>>,
) -> LootSortReport {
    let mut report = LootSortReport {
        applied: false,
        groups: masterlist.groups.len() + userlist.map_or(0, |list| list.groups.len()),
        metadata_entries: masterlist.plugins.len()
            + userlist.map_or(0, |list| list.plugins.len()),
        ..LootSortReport::default()
    };
    let count = managed.len();
    if count == 0 {
        return report;
    }
    let mut index_of: HashMap<String, usize> = HashMap::new();
    for (index, plugin) in managed.iter().enumerate() {
        index_of.insert(plugin.name.to_ascii_lowercase(), index);
    }
    let mut warnings = Vec::new();
    let master_rules = compile_rules(&masterlist.plugins, &mut warnings);
    let user_rules = userlist
        .map(|list| compile_rules(&list.plugins, &mut warnings))
        .unwrap_or_default();

    let mut plugin_groups: Vec<Option<String>> = vec![None; count];
    let mut edges: Vec<(usize, usize, String)> = Vec::new();
    let mut incompatibilities: Vec<String> = Vec::new();

    // Masterlist metadata first, then userlist metadata (userlist group wins).
    for (source, rules) in [("masterlist", &master_rules), ("userlist", &user_rules)] {
        for index in 0..count {
            let plugin_name = managed[index].name.clone();
            for rule in rules {
                if !rule.matches(&plugin_name) {
                    continue;
                }
                if let Some(group) = &rule.group {
                    if group.conditional {
                        push_warning(
                            &mut warnings,
                            format!(
                                "LOOT {source} group for '{plugin_name}' is conditional; ignored"
                            ),
                        );
                    } else {
                        plugin_groups[index] = Some(group.name.clone());
                    }
                }
                for (field, refs) in [
                    ("after", &rule.after),
                    ("req", &rule.req),
                    ("inc", &rule.inc),
                ] {
                    for entry in refs {
                        if entry.conditional {
                            push_warning(
                                &mut warnings,
                                format!(
                                    "LOOT {source} {field} entry '{}' for '{plugin_name}' is conditional; ignored",
                                    entry.name
                                ),
                            );
                            continue;
                        }
                        let Some(&target_index) =
                            index_of.get(&entry.name.to_ascii_lowercase())
                        else {
                            continue;
                        };
                        if target_index == index {
                            continue;
                        }
                        if field == "inc" {
                            let mut pair = [
                                managed[index].name.clone(),
                                managed[target_index].name.clone(),
                            ];
                            pair.sort_by_key(|name| name.to_ascii_lowercase());
                            incompatibilities.push(format!(
                                "LOOT incompatibility ({source}): '{}' <-> '{}'",
                                pair[0], pair[1]
                            ));
                        } else {
                            edges.push((
                                target_index,
                                index,
                                format!(
                                    "LOOT {source} {field}: '{}' after '{}'",
                                    managed[index].name, entry.name
                                ),
                            ));
                        }
                    }
                }
            }
        }
    }
    for message in incompatibilities {
        push_warning(&mut warnings, message);
    }

    // Plugin master dependencies from TES4 MAST records.
    for (index, plugin) in managed.iter().enumerate() {
        let lower = plugin.name.to_ascii_lowercase();
        if let Some(masters) = plugin_masters.get(&lower) {
            for master in masters {
                if let Some(&master_index) = index_of.get(&master.to_ascii_lowercase())
                    && master_index != index
                {
                    edges.push((
                        master_index,
                        index,
                        format!("plugin master: '{}' after master '{}'", plugin.name, master),
                    ));
                }
            }
        }
    }

    // Group graph: masterlist groups, then userlist groups (same-name overrides).
    let mut group_after: HashMap<String, Vec<String>> = HashMap::new();
    for group in masterlist
        .groups
        .iter()
        .chain(userlist.map(|list| list.groups.iter()).into_iter().flatten())
    {
        let key = group.name.to_ascii_lowercase();
        let mut after = Vec::new();
        for entry in &group.after {
            if entry.conditional {
                push_warning(
                    &mut warnings,
                    format!(
                        "LOOT group rule for '{}' after '{}' is conditional; ignored",
                        group.name, entry.name
                    ),
                );
                continue;
            }
            let target = entry.name.to_ascii_lowercase();
            if target != key {
                after.push(target);
            }
        }
        group_after.insert(key, after);
    }
    // Group membership by resolved group name (case-insensitive).
    let mut members: HashMap<String, Vec<usize>> = HashMap::new();
    let mut unknown_groups: BTreeSet<String> = BTreeSet::new();
    for (index, group) in plugin_groups.iter().enumerate() {
        let requested = group
            .as_deref()
            .map(str::to_ascii_lowercase)
            .unwrap_or_else(|| DEFAULT_GROUP.to_owned());
        let resolved = if group_after.contains_key(&requested) {
            requested
        } else {
            unknown_groups.insert(
                group
                    .as_deref()
                    .unwrap_or(DEFAULT_GROUP)
                    .to_owned(),
            );
            DEFAULT_GROUP.to_owned()
        };
        members.entry(resolved).or_default().push(index);
    }
    for unknown in unknown_groups {
        push_warning(
            &mut warnings,
            format!("LOOT metadata references unknown group '{unknown}'; using default"),
        );
    }
    let mut group_names: Vec<String> = group_after.keys().cloned().collect();
    group_names.sort();
    for group in &group_names {
        let mut ancestors = HashSet::new();
        let mut stack = vec![group.clone()];
        let mut cycle = false;
        while let Some(current) = stack.pop() {
            if let Some(parents) = group_after.get(&current) {
                for parent in parents {
                    if parent == group {
                        cycle = true;
                        continue;
                    }
                    if ancestors.insert(parent.clone()) {
                        stack.push(parent.clone());
                    }
                }
            }
        }
        if cycle {
            push_warning(
                &mut warnings,
                format!("LOOT group rule cycle involving '{group}'; cyclic group edges ignored"),
            );
            ancestors.remove(group);
        }
        let Some(after_members) = members.get(group) else {
            continue;
        };
        for ancestor in ancestors {
            let Some(before_members) = members.get(&ancestor) else {
                continue;
            };
            for &before in before_members {
                for &after in after_members {
                    if before != after {
                        edges.push((
                            before,
                            after,
                            format!(
                                "LOOT group: '{}' after '{}' (group '{}' after '{}')",
                                managed[after].name,
                                managed[before].name,
                                group,
                                ancestor
                            ),
                        ));
                    }
                }
            }
        }
    }

    let mut unique_edges: BTreeSet<(usize, usize)> = BTreeSet::new();
    let mut edge_pairs: Vec<(usize, usize)> = Vec::new();
    for (before, after, _) in edges {
        if unique_edges.insert((before, after)) {
            edge_pairs.push((before, after));
        }
    }
    let order = match stable_plugin_sort(count, &edge_pairs) {
        Ok(order) => order,
        Err(()) => {
            let cyclic = cyclic_plugin_indices(count, &edge_pairs);
            if cyclic.is_empty() {
                push_warning(
                    &mut warnings,
                    "LOOT constraints contain a cycle; plugin order left unchanged".to_owned(),
                );
                report.warnings = warnings;
                return report;
            }
            let names: Vec<String> = cyclic
                .iter()
                .filter_map(|index| managed.get(*index).map(|plugin| plugin.name.clone()))
                .collect();
            let shown = if names.len() > 12 {
                format!("{}... (+{} more)", names[..12].join(", "), names.len() - 12)
            } else {
                names.join(", ")
            };
            push_warning(
                &mut warnings,
                format!(
                    "LOOT constraints cycle involving {shown}; rules for these plugins ignored, rest applied"
                ),
            );
            let cyclic_set: HashSet<usize> = cyclic.into_iter().collect();
            edge_pairs.retain(|(before, after)| {
                !cyclic_set.contains(before) && !cyclic_set.contains(after)
            });
            match stable_plugin_sort(count, &edge_pairs) {
                Ok(order) => {
                    report.constraints_applied = edge_pairs.len();
                    order
                }
                Err(()) => {
                    push_warning(
                        &mut warnings,
                        "remaining LOOT constraints contain a cycle; plugin order left unchanged"
                            .to_owned(),
                    );
                    report.warnings = warnings;
                    return report;
                }
            }
        }
    };
    let mut moved = 0usize;
    for (new_index, old_index) in order.iter().enumerate() {
        if new_index != *old_index {
            moved += 1;
        }
    }
    if report.constraints_applied == 0 {
        report.constraints_applied = edge_pairs.len();
    }
    let original = managed.clone();
    *managed = order
        .into_iter()
        .map(|index| original[index].clone())
        .collect();
    report.applied = true;
    report.plugins_moved = moved;
    report.warnings = warnings;
    report
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plugin(name: &str) -> ManagedPlugin {
        ManagedPlugin {
            name: name.to_owned(),
            mod_id: String::new(),
            category: String::new(),
            enabled: true,
        }
    }

    fn names(plugins: &[ManagedPlugin]) -> Vec<&str> {
        plugins.iter().map(|plugin| plugin.name.as_str()).collect()
    }

    #[test]
    fn parses_groups_and_plugin_metadata() {
        let yaml = r#"
groups:
  - name: Base
  - name: Late
    after: [Base]
plugins:
  - name: 'LateMod.*\.esp'
    group: Late
    after: [BaseMod.esp]
    req:
      - name: Required.esp
  - name: Conditional.esp
    after:
      - name: Other.esp
        condition: file("Other.esp")
  - name: Conflict.esp
    inc: [Other.esp]
"#;
        let parsed = parse_loot_metadata(yaml).unwrap();
        assert_eq!(parsed.groups.len(), 2);
        assert_eq!(parsed.groups[1].after[0].name, "Base");
        assert_eq!(parsed.plugins.len(), 3);
        assert_eq!(parsed.plugins[0].after[0].name, "BaseMod.esp");
        assert_eq!(parsed.plugins[0].req[0].name, "Required.esp");
        assert!(parsed.plugins[1].after[0].conditional);
        assert_eq!(parsed.plugins[2].inc[0].name, "Other.esp");
    }

    #[test]
    fn sorts_by_groups_after_requirements_and_userlist() {
        let masterlist = parse_loot_metadata(
            r#"
groups:
  - name: Early
  - name: default
    after: [Early]
  - name: Late
    after: [default]
plugins:
  - name: LateMod.esp
    group: Late
  - name: EarlyMod.esp
    group: Early
  - name: RequiredMod.esp
    req: [Required.esp]
  - name: BaseMod.esp
    after: [Other.esp]
  - name: Other.esp
  - name: Conflict.esp
    inc: [Other.esp]
  - name: ConditionalMod.esp
    after:
      - name: Other.esp
        condition: file("Other.esp")
"#,
        )
        .unwrap();
        let mut plugins = vec![
            plugin("LateMod.esp"),
            plugin("RequiredMod.esp"),
            plugin("BaseMod.esp"),
            plugin("Other.esp"),
            plugin("Required.esp"),
            plugin("EarlyMod.esp"),
            plugin("Ungrouped.esp"),
            plugin("Conflict.esp"),
            plugin("ConditionalMod.esp"),
        ];
        let report = apply_loot_order(&mut plugins, &masterlist, None, &BTreeMap::new());
        assert!(report.applied);
        let order = names(&plugins);
        let pos = |name: &str| order.iter().position(|item| *item == name).unwrap();
        assert!(pos("EarlyMod.esp") < pos("Ungrouped.esp"));
        assert!(pos("Ungrouped.esp") < pos("LateMod.esp"));
        assert!(pos("Other.esp") < pos("BaseMod.esp"));
        assert!(pos("Required.esp") < pos("RequiredMod.esp"));
        assert!(report.warnings.iter().any(|w| w.contains("conditional")));
        assert!(report.warnings.iter().any(|w| w.contains("incompatibility")));

        let userlist = parse_loot_metadata(
            r#"
groups:
  - name: UserBoost
    after: [Late]
plugins:
  - name: RequiredMod.esp
    group: UserBoost
"#,
        )
        .unwrap();
        let report = apply_loot_order(
            &mut plugins,
            &masterlist,
            Some(&userlist),
            &BTreeMap::new(),
        );
        assert!(report.applied);
        let order = names(&plugins);
        assert_eq!(order.last().copied(), Some("RequiredMod.esp"));
    }

    #[test]
    fn applies_plugin_master_dependencies() {
        let masterlist = parse_loot_metadata("groups: []\nplugins: []\n").unwrap();
        let mut plugins = vec![plugin("Dependent.esp"), plugin("Master.esm")];
        let mut masters = BTreeMap::new();
        masters.insert("dependent.esp".to_owned(), vec!["Master.esm".to_owned()]);
        let report = apply_loot_order(&mut plugins, &masterlist, None, &masters);
        assert_eq!(names(&plugins), vec!["Master.esm", "Dependent.esp"]);
        assert_eq!(report.plugins_moved, 2);
        assert_eq!(report.constraints_applied, 1);
    }

    #[test]
    fn reads_tes4_mast_subrecords() {
        let dir = std::env::temp_dir().join(format!(
            "modsmith-loot-masters-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|value| value.as_nanos())
                .unwrap_or(0)
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("Test.esp");
        let mut data = Vec::new();
        let mut add_sub = |kind: &[u8; 4], payload: &[u8]| {
            data.extend_from_slice(kind);
            data.extend_from_slice(&(payload.len() as u16).to_le_bytes());
            data.extend_from_slice(payload);
        };
        add_sub(b"HEDR", &[0u8; 12]);
        add_sub(b"CNAM", b"TestAuthor\0");
        add_sub(b"MAST", b"Fallout4.esm\0");
        add_sub(b"MAST", b"Other.esm\0");
        let mut bytes = Vec::new();
        bytes.extend_from_slice(b"TES4");
        bytes.extend_from_slice(&(data.len() as u32).to_le_bytes());
        bytes.extend_from_slice(&[0u8; 16]);
        bytes.extend_from_slice(&data);
        std::fs::write(&path, bytes).unwrap();
        let masters = read_plugin_masters(&path).unwrap();
        assert_eq!(masters, vec!["Fallout4.esm", "Other.esm"]);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
