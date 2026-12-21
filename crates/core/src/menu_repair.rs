//! MenuRepair: inspect Fallout 4 workshop menu FormID lists (`FLST`) in the
//! active load order and produce a merged repair view.
//!
//! MenuMaker and other workshop menu mods sometimes override the vanilla
//! `WorkshopMenu*` lists with incomplete copies (for example a pre-DLC copy
//! that drops Nuka-World and Creation Club entries). `MenuRepair` compares
//! every vanilla `WorkshopMenu*` list with all providers in load order, reports
//! missing vanilla entries, lost additions and duplicate entries, and builds a
//! merged list (vanilla order first, then additions from every provider). The
//! actual patch plugin writer lives in `modsmith-studio::menu_repair`.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::error::{Error, Result};
use crate::menus::{
    CatalogPlugin, active_plugin_files, canonical_key, decode_string_field, decode_zstring,
    parse_header, parse_subrecords, record_payload, resolve_form_key, walk_records,
};
use crate::store::{Store, read_json, write_json_atomic};

pub const DEFAULT_PLUGIN_NAME: &str = "ModSmith_MenuRepair.esp";
pub const DEFAULT_MOD_NAME: &str = "MenuRepair";
pub const STATE_VERSION: u32 = 1;

fn default_version() -> u32 {
    STATE_VERSION
}

fn default_plugin_name() -> String {
    DEFAULT_PLUGIN_NAME.to_owned()
}

fn default_mod_name() -> String {
    DEFAULT_MOD_NAME.to_owned()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MenuRepairState {
    #[serde(default = "default_version")]
    pub version: u32,
    #[serde(default = "default_plugin_name")]
    pub plugin_name: String,
    #[serde(default = "default_mod_name")]
    pub mod_name: String,
    #[serde(default)]
    pub mod_id: Option<String>,
    #[serde(default)]
    pub profile: Option<String>,
    #[serde(default)]
    pub enabled_in_profile: Option<String>,
}

impl Default for MenuRepairState {
    fn default() -> Self {
        Self {
            version: STATE_VERSION,
            plugin_name: default_plugin_name(),
            mod_name: default_mod_name(),
            mod_id: None,
            profile: None,
            enabled_in_profile: None,
        }
    }
}

impl MenuRepairState {
    pub fn normalize(&mut self) {
        if self.version == 0 {
            self.version = STATE_VERSION;
        }
        if self.plugin_name.trim().is_empty() {
            self.plugin_name = DEFAULT_PLUGIN_NAME.to_owned();
        }
        if self.mod_name.trim().is_empty() {
            self.mod_name = DEFAULT_MOD_NAME.to_owned();
        }
    }
}

pub fn state_path(store: &Store) -> PathBuf {
    store.root().join("state").join("menu_repair.json")
}

pub fn load_state(store: &Store) -> Result<MenuRepairState> {
    let path = state_path(store);
    if !path.is_file() {
        return Ok(MenuRepairState::default());
    }
    let mut state: MenuRepairState = read_json(&path)?;
    state.normalize();
    Ok(state)
}

pub fn save_state(store: &Store, state: &MenuRepairState) -> Result<()> {
    write_json_atomic(&state_path(store), state)
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct MenuRepairEntry {
    /// Canonical `owner-plugin:low24` source key.
    pub key: String,
    /// Human-readable label (record FULL when available, otherwise EDID/key).
    pub label: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct MenuRepairDuplicate {
    pub entry: MenuRepairEntry,
    pub count: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct MenuRepairProvider {
    pub plugin: String,
    pub mod_id: String,
    pub mod_name: String,
    pub is_base: bool,
    pub editor_id: Option<String>,
    pub full_name: Option<String>,
    pub entry_count: usize,
    pub missing_vanilla: Vec<MenuRepairEntry>,
    pub added: Vec<MenuRepairEntry>,
    pub duplicates: Vec<MenuRepairDuplicate>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct MenuRepairMenu {
    /// Canonical key of the vanilla menu FLST (`owner-plugin:low24`).
    pub key: String,
    pub editor_id: Option<String>,
    pub full_name: Option<String>,
    pub base_plugin: String,
    pub base_entry_count: usize,
    pub winner_plugin: String,
    pub winner_mod_id: String,
    pub winner_mod_name: String,
    /// True when the winning FLST deliberately replaced every vanilla entry
    /// (none of the base entries remain). Such lists are reported but not
    /// auto-merged unless the user targets them explicitly in future options.
    pub full_replacement: bool,
    /// Vanilla entries absent from the currently winning FLST.
    pub missing_vanilla: Vec<MenuRepairEntry>,
    /// Non-vanilla entries added by an earlier provider but lost by the winner.
    pub dropped_additions: Vec<MenuRepairEntry>,
    /// Repeated entries in the currently winning FLST.
    pub duplicates: Vec<MenuRepairDuplicate>,
    /// Vanilla entries first, then every provider's additions in load order.
    pub merged_entries: Vec<MenuRepairEntry>,
    pub needs_repair: bool,
    /// Every provider in load order, including the base game definition.
    pub providers: Vec<MenuRepairProvider>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct MenuRepairReport {
    pub profile: String,
    pub plugins_scanned: usize,
    pub menus_checked: usize,
    pub menus_with_issues: usize,
    pub full_replacements: usize,
    pub issues_total: usize,
    pub menus: Vec<MenuRepairMenu>,
    pub warnings: Vec<String>,
    /// Active plugin order used during the scan (case-preserving names).
    #[serde(default)]
    pub plugin_order: Vec<String>,
    #[serde(default)]
    pub plugin_masters: BTreeMap<String, Vec<String>>,
}

#[derive(Clone, Default)]
struct ProviderDef {
    plugin: String,
    mod_id: String,
    mod_name: String,
    is_base: bool,
    editor_id: Option<String>,
    full_name: Option<String>,
    entries: Vec<String>,
}

#[derive(Clone, Default)]
struct MenuDef {
    key: String,
    editor_id: Option<String>,
    providers: Vec<ProviderDef>,
}

#[derive(Clone, Default)]
struct EntryLabel {
    editor_id: Option<String>,
    full_name: Option<String>,
}

fn non_empty(value: Option<String>) -> Option<String> {
    value.filter(|text| !text.trim().is_empty())
}

fn label_for(key: &str, labels: &HashMap<String, EntryLabel>) -> String {
    labels
        .get(key)
        .and_then(|label| {
            non_empty(label.full_name.clone()).or_else(|| non_empty(label.editor_id.clone()))
        })
        .unwrap_or_else(|| key.to_owned())
}

fn entry_for(key: &str, labels: &HashMap<String, EntryLabel>) -> MenuRepairEntry {
    MenuRepairEntry {
        key: key.to_owned(),
        label: label_for(key, labels),
    }
}

fn unique_keys(keys: impl IntoIterator<Item = String>) -> Vec<String> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for key in keys {
        if seen.insert(key.clone()) {
            out.push(key);
        }
    }
    out
}

fn duplicates_of(
    keys: &[String],
    labels: &HashMap<String, EntryLabel>,
) -> Vec<MenuRepairDuplicate> {
    let mut counts: HashMap<&str, usize> = HashMap::new();
    for key in keys {
        *counts.entry(key.as_str()).or_insert(0) += 1;
    }
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for key in keys {
        if counts.get(key.as_str()).copied().unwrap_or(0) > 1 && seen.insert(key.as_str()) {
            out.push(MenuRepairDuplicate {
                entry: entry_for(key, labels),
                count: counts.get(key.as_str()).copied().unwrap_or(0),
            });
        }
    }
    out
}

fn provider_report_ordered(
    provider: &ProviderDef,
    base_entries: &[String],
    labels: &HashMap<String, EntryLabel>,
) -> MenuRepairProvider {
    let provider_keys: HashSet<&str> = provider.entries.iter().map(String::as_str).collect();
    let mut seen_base = HashSet::new();
    let missing_vanilla = unique_keys(base_entries.iter().cloned())
        .into_iter()
        .filter(|key| !provider_keys.contains(key.as_str()) && seen_base.insert(key.clone()))
        .map(|key| entry_for(&key, labels))
        .collect();
    let base_keys: HashSet<String> = base_entries.iter().cloned().collect();
    let added = unique_keys(
        provider
            .entries
            .iter()
            .filter(|key| !base_keys.contains(key.as_str()))
            .cloned(),
    )
    .into_iter()
    .map(|key| entry_for(&key, labels))
    .collect();
    MenuRepairProvider {
        plugin: provider.plugin.clone(),
        mod_id: provider.mod_id.clone(),
        mod_name: provider.mod_name.clone(),
        is_base: provider.is_base,
        editor_id: provider.editor_id.clone(),
        full_name: provider.full_name.clone(),
        entry_count: provider.entries.len(),
        missing_vanilla,
        added,
        duplicates: duplicates_of(&provider.entries, labels),
    }
}

/// Scan an explicit ordered plugin list (base game/DLC/CC + active mods).
pub fn scan_plugins(profile_name: &str, plugins: &[CatalogPlugin]) -> Result<MenuRepairReport> {
    let mut warnings = Vec::new();
    let mut plugin_order = Vec::new();
    let mut plugin_masters: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut defs: BTreeMap<String, MenuDef> = BTreeMap::new();
    let mut scanned = 0usize;

    // Pass 1: collect every WorkshopMenu* FLST provider in load order.
    for plugin in plugins {
        let bytes = match std::fs::read(&plugin.path) {
            Ok(bytes) => bytes,
            Err(error) => {
                warnings.push(format!(
                    "cannot read plugin '{}': {error}; skipped",
                    plugin.path.display()
                ));
                continue;
            }
        };
        let Some((_flags, localized, masters, data_end)) = parse_header(&bytes) else {
            warnings.push(format!(
                "plugin '{}' is not a readable TES4 plugin; skipped",
                plugin.path.display()
            ));
            continue;
        };
        scanned += 1;
        plugin_order.push(plugin.name.clone());
        plugin_masters.insert(plugin.name.to_ascii_lowercase(), masters.clone());

        let mut on_record =
            |sig: &[u8; 4], flags: u32, raw_fid: u32, _offset: u64, stored: &[u8]| {
                if sig != b"FLST" {
                    return;
                }
                let Some(key) = canonical_key(raw_fid, &masters, &plugin.name) else {
                    return;
                };
                let mut owned = None;
                let Some(payload) = record_payload(stored, flags, &mut owned) else {
                    warnings.push(format!(
                        "FLST record {raw_fid:08X} in '{}' could not be decompressed",
                        plugin.name
                    ));
                    return;
                };
                let fields = parse_subrecords(payload);
                let mut editor_id = None;
                let mut full_name = None;
                let mut entries = Vec::new();
                for (fsig, data) in &fields {
                    match fsig.as_str() {
                        "EDID" if editor_id.is_none() => editor_id = decode_zstring(data),
                        "FULL" if full_name.is_none() => {
                            full_name = decode_string_field(data, localized)
                        }
                        "LNAM" => {
                            for chunk in data.as_chunks::<4>().0 {
                                let raw = u32::from_le_bytes(*chunk);
                                if let Some(entry) = resolve_form_key(raw, &masters, &plugin.name) {
                                    entries.push(entry);
                                }
                            }
                        }
                        _ => {}
                    }
                }
                let Some(editor_id) = editor_id else {
                    return;
                };
                if !editor_id
                    .trim()
                    .to_ascii_lowercase()
                    .starts_with("workshopmenu")
                {
                    return;
                }
                let provider = ProviderDef {
                    plugin: plugin.name.clone(),
                    mod_id: plugin.source_mod_id.clone(),
                    mod_name: plugin.source_mod_name.clone(),
                    is_base: plugin.is_base,
                    editor_id: Some(editor_id.clone()),
                    full_name,
                    entries,
                };
                let def = defs.entry(key.clone()).or_insert_with(|| MenuDef {
                    key,
                    editor_id: Some(editor_id.clone()),
                    providers: Vec::new(),
                });
                if def.editor_id.is_none() {
                    def.editor_id = Some(editor_id);
                }
                def.providers.push(provider);
            };
        if let Err(error) = walk_records(&bytes, data_end, bytes.len(), &mut on_record) {
            warnings.push(format!(
                "plugin '{}' scan stopped early: {error}",
                plugin.name
            ));
        }
    }

    // Pass 2: collect labels for every referenced entry in the active load order.
    let mut needed: HashSet<String> = HashSet::new();
    for def in defs.values() {
        for provider in &def.providers {
            needed.extend(provider.entries.iter().cloned());
        }
    }
    let mut labels: HashMap<String, EntryLabel> = HashMap::new();
    for plugin in plugins {
        let Ok(bytes) = std::fs::read(&plugin.path) else {
            continue;
        };
        let Some((_flags, localized, masters, data_end)) = parse_header(&bytes) else {
            continue;
        };
        let mut on_record =
            |sig: &[u8; 4], flags: u32, raw_fid: u32, _offset: u64, stored: &[u8]| {
                let Some(key) = canonical_key(raw_fid, &masters, &plugin.name) else {
                    return;
                };
                if !needed.contains(&key) {
                    return;
                }
                let mut owned = None;
                let Some(payload) = record_payload(stored, flags, &mut owned) else {
                    return;
                };
                let fields = parse_subrecords(payload);
                let mut label = EntryLabel::default();
                for (fsig, data) in &fields {
                    match fsig.as_str() {
                        "EDID" if label.editor_id.is_none() => {
                            label.editor_id = decode_zstring(data)
                        }
                        "FULL" if label.full_name.is_none() => {
                            label.full_name = decode_string_field(data, localized)
                        }
                        _ => {}
                    }
                }
                // Any record can carry EDID/FULL; only overwrite existing info
                // when the later provider has it.
                let target = labels.entry(key).or_default();
                if label.editor_id.is_some() {
                    target.editor_id = label.editor_id;
                }
                if label.full_name.is_some() {
                    target.full_name = label.full_name;
                }
                let _ = sig;
            };
        let _ = walk_records(&bytes, data_end, bytes.len(), &mut on_record);
    }
    // For vanilla menu FLSTs used as entries of another menu, prefer the
    // official base definition's own name so a later overhaul (e.g. USO
    // renaming WorkshopMenu01Raider to "USO Integrated") does not hide which
    // vanilla entry a repaired parent list restores.
    for def in defs.values() {
        let base = def
            .providers
            .iter()
            .find(|provider| provider.is_base)
            .or_else(|| def.providers.first());
        if let Some(base) = base {
            let target = labels.entry(def.key.clone()).or_default();
            target.editor_id = base.editor_id.clone().or_else(|| target.editor_id.clone());
            target.full_name = base.full_name.clone();
        }
    }

    let mut menus = Vec::new();
    for def in defs.into_values() {
        let Some(owner) = def.key.split_once(':').map(|(owner, _)| owner) else {
            continue;
        };
        let base_provider = def
            .providers
            .iter()
            .find(|provider| provider.is_base && provider.plugin.eq_ignore_ascii_case(owner))
            .or_else(|| def.providers.iter().find(|provider| provider.is_base));
        let Some(base_provider) = base_provider else {
            continue;
        };
        let Some(winner) = def.providers.last() else {
            continue;
        };
        let base_entries = unique_keys(base_provider.entries.iter().cloned());
        let base_keys: HashSet<String> = base_entries.iter().cloned().collect();
        let winner_keys: HashSet<&str> = winner.entries.iter().map(String::as_str).collect();

        let missing_vanilla: Vec<MenuRepairEntry> = base_entries
            .iter()
            .filter(|key| !winner_keys.contains(key.as_str()))
            .map(|key| entry_for(key, &labels))
            .collect();

        let mut merged_keys = base_entries.clone();
        let mut merged_seen: HashSet<String> = merged_keys.iter().cloned().collect();
        for provider in &def.providers {
            for entry in &provider.entries {
                if merged_seen.insert(entry.clone()) {
                    merged_keys.push(entry.clone());
                }
            }
        }
        let dropped_additions: Vec<MenuRepairEntry> = unique_keys(
            def.providers
                .iter()
                .flat_map(|provider| provider.entries.iter())
                .filter(|entry| {
                    !base_keys.contains(*entry) && !winner_keys.contains(entry.as_str())
                })
                .cloned(),
        )
        .into_iter()
        .map(|key| entry_for(&key, &labels))
        .collect();
        let duplicates = duplicates_of(&winner.entries, &labels);
        let full_replacement = !base_entries.is_empty()
            && base_entries
                .iter()
                .all(|key| !winner_keys.contains(key.as_str()));
        let needs_repair = (!missing_vanilla.is_empty() && !full_replacement)
            || !duplicates.is_empty()
            || !dropped_additions.is_empty();
        let providers = def
            .providers
            .iter()
            .map(|provider| provider_report_ordered(provider, &base_entries, &labels))
            .collect();
        let editor_id = winner.editor_id.clone().or_else(|| def.editor_id.clone());
        let full_name = winner
            .full_name
            .clone()
            .or_else(|| base_provider.full_name.clone());
        menus.push(MenuRepairMenu {
            key: def.key,
            editor_id,
            full_name,
            base_plugin: base_provider.plugin.clone(),
            base_entry_count: base_entries.len(),
            winner_plugin: winner.plugin.clone(),
            winner_mod_id: winner.mod_id.clone(),
            winner_mod_name: winner.mod_name.clone(),
            full_replacement,
            missing_vanilla,
            dropped_additions,
            duplicates,
            merged_entries: merged_keys
                .into_iter()
                .map(|key| entry_for(&key, &labels))
                .collect(),
            needs_repair,
            providers,
        });
    }

    let menus_with_issues = menus.iter().filter(|menu| menu.needs_repair).count();
    let full_replacements = menus.iter().filter(|menu| menu.full_replacement).count();
    let issues_total = menus
        .iter()
        .filter(|menu| menu.needs_repair)
        .map(|menu| {
            (if menu.full_replacement {
                0
            } else {
                menu.missing_vanilla.len()
            }) + menu.dropped_additions.len()
                + menu.duplicates.len()
        })
        .sum();
    Ok(MenuRepairReport {
        profile: profile_name.to_owned(),
        plugins_scanned: scanned,
        menus_checked: menus.len(),
        menus_with_issues,
        full_replacements,
        issues_total,
        menus,
        warnings,
        plugin_order,
        plugin_masters,
    })
}

/// Scan the active Fallout 4 plugins of a profile.
pub fn scan_profile(store: &Store, profile_name: &str) -> Result<MenuRepairReport> {
    let profile = store.load_profile(profile_name)?;
    if !profile.game.eq_ignore_ascii_case("fo4") {
        return Err(Error::Invalid(format!(
            "MenuRepair supports Fallout 4 profiles only (profile '{}' is for '{}')",
            profile_name, profile.game
        )));
    }
    let plugins = active_plugin_files(store, &profile, None)?;
    scan_plugins(profile_name, &plugins)
}

/// Resolve a Fallout 4 profile name, defaulting to the first FO4 profile.
pub fn resolve_profile(store: &Store, profile_override: Option<&str>) -> Result<String> {
    if let Some(profile) = profile_override {
        store.load_profile(profile)?;
        return Ok(profile.to_owned());
    }
    let profiles = store.list_profiles()?;
    profiles
        .iter()
        .find(|profile| profile.game.eq_ignore_ascii_case("fo4"))
        .map(|profile| profile.name.clone())
        .ok_or_else(|| {
            Error::Invalid(
                "MenuRepair needs a Fallout 4 profile (pass --profile <name>)".to_owned(),
            )
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn zstring(text: &str) -> Vec<u8> {
        let mut bytes = text.as_bytes().to_vec();
        bytes.push(0);
        bytes
    }

    fn push_sub(build: &mut Vec<u8>, sig: &[u8; 4], data: &[u8]) {
        build.extend_from_slice(sig);
        build.extend_from_slice(&(data.len() as u16).to_le_bytes());
        build.extend_from_slice(data);
    }

    fn push_record(
        build: &mut Vec<u8>,
        sig: &[u8; 4],
        raw_form_id: u32,
        fields: &[(&[u8; 4], Vec<u8>)],
    ) {
        let mut data = Vec::new();
        for (fsig, value) in fields {
            push_sub(&mut data, fsig, value);
        }
        build.extend_from_slice(sig);
        build.extend_from_slice(&(data.len() as u32).to_le_bytes());
        build.extend_from_slice(&0u32.to_le_bytes());
        build.extend_from_slice(&raw_form_id.to_le_bytes());
        build.extend_from_slice(&[0u8; 8]);
        build.extend_from_slice(&data);
    }

    type TestField<'a> = (&'a [u8; 4], Vec<u8>);
    type TestRecord<'a> = (&'a [u8; 4], u32, Vec<TestField<'a>>);

    fn build_plugin(masters: &[&str], records: &[TestRecord<'_>]) -> Vec<u8> {
        let mut header = Vec::new();
        push_sub(&mut header, b"HEDR", &[0u8; 12]);
        for master in masters {
            push_sub(&mut header, b"MAST", &zstring(master));
        }
        let mut bytes = Vec::new();
        bytes.extend_from_slice(b"TES4");
        bytes.extend_from_slice(&(header.len() as u32).to_le_bytes());
        bytes.extend_from_slice(&[0u8; 16]);
        bytes.extend_from_slice(&header);
        if records.is_empty() {
            return bytes;
        }
        let mut group = Vec::new();
        for (sig, fid, fields) in records {
            push_record(&mut group, sig, *fid, fields);
        }
        let mut wrapper = Vec::new();
        wrapper.extend_from_slice(b"GRUP");
        wrapper.extend_from_slice(&((24 + group.len()) as u32).to_le_bytes());
        wrapper.extend_from_slice(&[0u8; 16]);
        wrapper.extend_from_slice(&group);
        bytes.extend_from_slice(&wrapper);
        bytes
    }

    fn write_plugin(dir: &std::path::Path, name: &str, bytes: &[u8]) -> PathBuf {
        let path = dir.join(name);
        let mut file = std::fs::File::create(&path).unwrap();
        file.write_all(bytes).unwrap();
        path
    }

    #[test]
    fn detects_missing_entries_and_builds_merged_list() {
        let dir = tempfile::tempdir().unwrap();
        let base_path = write_plugin(
            dir.path(),
            "Fallout4.esm",
            &build_plugin(
                &[],
                &[
                    (
                        b"FLST",
                        0x0000_2002,
                        vec![
                            (b"EDID", zstring("WorkshopMenu01Raider")),
                            (b"FULL", zstring("Raiders")),
                        ],
                    ),
                    (
                        b"FLST",
                        0x0000_2003,
                        vec![
                            (b"EDID", zstring("WorkshopMenu01CreationClub")),
                            (b"FULL", zstring("Creation Club")),
                        ],
                    ),
                    (
                        b"FLST",
                        0x0010_6DA2,
                        vec![
                            (b"EDID", zstring("WorkshopMenuMain")),
                            (b"FULL", zstring("Workshop")),
                            (b"LNAM", 0x0000_2002u32.to_le_bytes().to_vec()),
                            (b"LNAM", 0x0000_2003u32.to_le_bytes().to_vec()),
                        ],
                    ),
                ],
            ),
        );
        let mod_path = write_plugin(
            dir.path(),
            "OldMod.esp",
            &build_plugin(
                &["Fallout4.esm"],
                &[
                    (b"KYWD", 0x0100_0800, vec![(b"EDID", zstring("OldModMenu"))]),
                    (
                        b"FLST",
                        0x0010_6DA2,
                        vec![
                            (b"EDID", zstring("WorkshopMenuMain")),
                            (b"FULL", zstring("Workshop")),
                            (b"LNAM", 0x0000_2002u32.to_le_bytes().to_vec()),
                            (b"LNAM", 0x0100_0800u32.to_le_bytes().to_vec()),
                        ],
                    ),
                ],
            ),
        );
        let plugins = vec![
            CatalogPlugin {
                name: "Fallout4.esm".to_owned(),
                path: base_path,
                source_mod_id: String::new(),
                source_mod_name: "Fallout 4".to_owned(),
                is_base: true,
            },
            CatalogPlugin {
                name: "OldMod.esp".to_owned(),
                path: mod_path,
                source_mod_id: "mod1".to_owned(),
                source_mod_name: "Old Mod".to_owned(),
                is_base: false,
            },
        ];
        let report = scan_plugins("test", &plugins).unwrap();
        assert_eq!(report.menus_checked, 3);
        assert_eq!(report.menus_with_issues, 1);
        let menu = report
            .menus
            .iter()
            .find(|menu| menu.key == "fallout4.esm:106da2")
            .unwrap();
        assert_eq!(menu.key, "fallout4.esm:106da2");
        assert_eq!(menu.base_entry_count, 2);
        assert!(!menu.full_replacement);
        assert_eq!(
            menu.missing_vanilla
                .iter()
                .map(|entry| entry.key.as_str())
                .collect::<Vec<_>>(),
            vec!["fallout4.esm:002003"]
        );
        assert_eq!(
            menu.merged_entries
                .iter()
                .map(|entry| entry.key.as_str())
                .collect::<Vec<_>>(),
            vec![
                "fallout4.esm:002002",
                "fallout4.esm:002003",
                "oldmod.esp:000800"
            ]
        );
        assert_eq!(menu.winner_plugin, "OldMod.esp");
        assert_eq!(menu.providers.len(), 2);
        assert_eq!(menu.providers[1].missing_vanilla.len(), 1);
        assert_eq!(menu.providers[1].added.len(), 1);
    }

    #[test]
    fn detects_dropped_additions_and_duplicates() {
        let dir = tempfile::tempdir().unwrap();
        let base_path = write_plugin(
            dir.path(),
            "Fallout4.esm",
            &build_plugin(
                &[],
                &[
                    (
                        b"FLST",
                        0x0000_2002,
                        vec![(b"EDID", zstring("WorkshopMenu01Build"))],
                    ),
                    (
                        b"FLST",
                        0x0010_6DA2,
                        vec![
                            (b"EDID", zstring("WorkshopMenuMain")),
                            (b"LNAM", 0x0000_2002u32.to_le_bytes().to_vec()),
                        ],
                    ),
                ],
            ),
        );
        let earlier_path = write_plugin(
            dir.path(),
            "Adds.esp",
            &build_plugin(
                &["Fallout4.esm"],
                &[(
                    b"FLST",
                    0x0010_6DA2,
                    vec![
                        (b"EDID", zstring("WorkshopMenuMain")),
                        (b"LNAM", 0x0000_2002u32.to_le_bytes().to_vec()),
                        (b"LNAM", 0x0100_0800u32.to_le_bytes().to_vec()),
                    ],
                )],
            ),
        );
        let later_path = write_plugin(
            dir.path(),
            "Drops.esp",
            &build_plugin(
                &["Fallout4.esm"],
                &[(
                    b"FLST",
                    0x0010_6DA2,
                    vec![
                        (b"EDID", zstring("WorkshopMenuMain")),
                        (b"LNAM", 0x0000_2002u32.to_le_bytes().to_vec()),
                        (b"LNAM", 0x0000_2002u32.to_le_bytes().to_vec()),
                    ],
                )],
            ),
        );
        let plugins = vec![
            CatalogPlugin {
                name: "Fallout4.esm".to_owned(),
                path: base_path,
                source_mod_id: String::new(),
                source_mod_name: "Fallout 4".to_owned(),
                is_base: true,
            },
            CatalogPlugin {
                name: "Adds.esp".to_owned(),
                path: earlier_path,
                source_mod_id: "m1".to_owned(),
                source_mod_name: "Adds".to_owned(),
                is_base: false,
            },
            CatalogPlugin {
                name: "Drops.esp".to_owned(),
                path: later_path,
                source_mod_id: "m2".to_owned(),
                source_mod_name: "Drops".to_owned(),
                is_base: false,
            },
        ];
        let report = scan_plugins("test", &plugins).unwrap();
        let menu = report
            .menus
            .iter()
            .find(|menu| menu.key == "fallout4.esm:106da2")
            .unwrap();
        assert!(
            menu.dropped_additions
                .iter()
                .any(|entry| entry.key == "adds.esp:000800")
        );
        assert_eq!(menu.duplicates.len(), 1);
        assert_eq!(menu.duplicates[0].count, 2);
        assert!(menu.needs_repair);
    }

    #[test]
    fn full_replacement_is_reported_but_not_auto_repaired() {
        let dir = tempfile::tempdir().unwrap();
        let base_path = write_plugin(
            dir.path(),
            "Fallout4.esm",
            &build_plugin(
                &[],
                &[(
                    b"FLST",
                    0x0010_6DA2,
                    vec![
                        (b"EDID", zstring("WorkshopMenuMain")),
                        (b"LNAM", 0x0000_2002u32.to_le_bytes().to_vec()),
                    ],
                )],
            ),
        );
        let replacement_path = write_plugin(
            dir.path(),
            "Replacement.esp",
            &build_plugin(
                &["Fallout4.esm"],
                &[(
                    b"FLST",
                    0x0010_6DA2,
                    vec![
                        (b"EDID", zstring("WorkshopMenuMain")),
                        (b"LNAM", 0x0100_0800u32.to_le_bytes().to_vec()),
                    ],
                )],
            ),
        );
        let plugins = vec![
            CatalogPlugin {
                name: "Fallout4.esm".to_owned(),
                path: base_path,
                source_mod_id: String::new(),
                source_mod_name: "Fallout 4".to_owned(),
                is_base: true,
            },
            CatalogPlugin {
                name: "Replacement.esp".to_owned(),
                path: replacement_path,
                source_mod_id: "r1".to_owned(),
                source_mod_name: "Replacement".to_owned(),
                is_base: false,
            },
        ];
        let report = scan_plugins("test", &plugins).unwrap();
        assert_eq!(report.menus_with_issues, 0);
        assert_eq!(report.full_replacements, 1);
        let menu = report
            .menus
            .iter()
            .find(|menu| menu.key == "fallout4.esm:106da2")
            .unwrap();
        assert!(menu.full_replacement);
        assert!(!menu.needs_repair);
        assert_eq!(menu.missing_vanilla.len(), 1);
    }

    #[test]
    fn state_round_trips_and_normalizes() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path().join("store")).unwrap();
        let mut state = load_state(&store).unwrap();
        state.mod_id = Some("abc".to_owned());
        state.plugin_name.clear();
        save_state(&store, &state).unwrap();
        let loaded = load_state(&store).unwrap();
        assert_eq!(loaded.plugin_name, DEFAULT_PLUGIN_NAME);
        assert_eq!(loaded.mod_id.as_deref(), Some("abc"));
    }
}
