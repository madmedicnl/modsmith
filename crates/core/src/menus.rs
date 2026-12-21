//! MenuMaker: custom Fallout 4 workshop menus.
//!
//! This module owns the persistent menu configuration and scans the active
//! Fallout 4 plugin load order for workshop menu items (`COBJ` recipes linked
//! to workshop workbenches and menu keyword filters). Plugin generation lives
//! in `modsmith-studio::menu`, which uses the catalog and state defined here.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::io::Read;
use std::path::{Path, PathBuf};

use flate2::read::ZlibDecoder;
use serde::{Deserialize, Serialize};

use crate::error::{Error, Result};
use crate::games;
use crate::loadorder;
use crate::store::{Store, read_json, write_json_atomic};

pub const DEFAULT_PLUGIN_NAME: &str = "ModSmith_MenuMaker.esp";
pub const DEFAULT_MOD_NAME: &str = "MenuMaker";
pub const STATE_VERSION: u32 = 1;

const RECORD_FLAG_COMPRESSED: u32 = 0x0004_0000;
const BASE_GAME_ORDER: [&str; 8] = [
    "Fallout4.esm",
    "DLCRobot.esm",
    "DLCworkshop01.esm",
    "DLCCoast.esm",
    "DLCworkshop02.esm",
    "DLCworkshop03.esm",
    "DLCNukaWorld.esm",
    "DLCUltraHighResolution.esm",
];
const WORKSHOP_MENU_MAIN_KEY: &str = "fallout4.esm:106da2";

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
pub struct MenuMakerItem {
    /// Canonical source key (`owner-plugin:low24`).
    pub key: String,
    pub source_plugin: String,
    pub source_form_id: u32,
    /// Store mod id for mod items; empty for official base/DLC/CC items.
    pub source_mod_id: String,
    pub source_mod_name: String,
    pub editor_id: Option<String>,
    pub name: String,
    pub created_object_name: Option<String>,
    pub model_path: Option<String>,
    pub workbench: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CustomMenu {
    pub id: String,
    pub name: String,
    /// Editor ID root used for generated records (`KYWD`/`ARTO`).
    pub editor_id: String,
    pub created_at: u64,
    #[serde(default)]
    pub items: Vec<MenuMakerItem>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MenuMakerState {
    #[serde(default = "default_version")]
    pub version: u32,
    #[serde(default = "default_plugin_name")]
    pub plugin_name: String,
    #[serde(default = "default_mod_name")]
    pub mod_name: String,
    /// Store mod containing the generated MenuMaker plugin.
    #[serde(default)]
    pub mod_id: Option<String>,
    /// Last profile used for MenuMaker/catalog load-order resolution.
    #[serde(default)]
    pub profile: Option<String>,
    /// Profile in which the generated mod was last enabled.
    #[serde(default)]
    pub enabled_in_profile: Option<String>,
    /// Set when state changed and the generated plugin needs rebuilding.
    #[serde(default)]
    pub plugin_dirty: bool,
    #[serde(default)]
    pub menus: Vec<CustomMenu>,
}

impl Default for MenuMakerState {
    fn default() -> Self {
        Self {
            version: STATE_VERSION,
            plugin_name: default_plugin_name(),
            mod_name: default_mod_name(),
            mod_id: None,
            profile: None,
            enabled_in_profile: None,
            plugin_dirty: false,
            menus: Vec::new(),
        }
    }
}

impl MenuMakerState {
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

    pub fn menu_by_ref(&self, reference: &str) -> Option<&CustomMenu> {
        let trimmed = reference.trim();
        self.menus.iter().find(|menu| {
            menu.id.eq_ignore_ascii_case(trimmed)
                || menu.name.eq_ignore_ascii_case(trimmed)
                || menu.editor_id.eq_ignore_ascii_case(trimmed)
        })
    }

    pub fn menu_index_by_ref(&self, reference: &str) -> Option<usize> {
        let trimmed = reference.trim();
        self.menus.iter().position(|menu| {
            menu.id.eq_ignore_ascii_case(trimmed)
                || menu.name.eq_ignore_ascii_case(trimmed)
                || menu.editor_id.eq_ignore_ascii_case(trimmed)
        })
    }
}

pub fn state_path(store: &Store) -> PathBuf {
    store.root().join("state").join("menumaker.json")
}

pub fn load_state(store: &Store) -> Result<MenuMakerState> {
    let path = state_path(store);
    if !path.is_file() {
        return Ok(MenuMakerState::default());
    }
    let mut state: MenuMakerState = read_json(&path)?;
    state.normalize();
    Ok(state)
}

pub fn save_state(store: &Store, state: &MenuMakerState) -> Result<()> {
    write_json_atomic(&state_path(store), state)
}

/// Remove MenuMaker items that reference a mod being removed from the store.
/// Returns the number of removed items. The generated plugin picks up the
/// cleaned state on the next rebuild.
pub fn prune_removed_mod(store: &Store, mod_id: &str) -> Result<usize> {
    let path = state_path(store);
    if !path.is_file() {
        return Ok(0);
    }
    let mut state = load_state(store)?;
    let mut removed = 0usize;
    for menu in &mut state.menus {
        let before = menu.items.len();
        menu.items.retain(|item| item.source_mod_id != mod_id);
        removed += before.saturating_sub(menu.items.len());
    }
    if removed > 0 {
        state.plugin_dirty = true;
        save_state(store, &state)?;
    }
    Ok(removed)
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct MenuMakerField {
    pub signature: String,
    pub data: Vec<u8>,
}

/// One placed mesh inside a Static Collection (SCOL) preview.
#[derive(Debug, Clone, Default)]
pub struct MenuPreviewPart {
    pub model_path: String,
    pub position: [f32; 3],
    pub rotation: [f32; 3],
    pub scale: f32,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct MenuItemCatalogEntry {
    pub key: String,
    pub source_plugin: String,
    pub source_form_id: u32,
    pub source_signature: String,
    pub source_mod_id: String,
    pub source_mod_name: String,
    pub editor_id: Option<String>,
    pub name: String,
    pub description: Option<String>,
    pub created_object_form_id: Option<u32>,
    pub created_object_key: Option<String>,
    pub created_object_name: Option<String>,
    pub created_object_editor_id: Option<String>,
    pub created_object_signature: Option<String>,
    pub model_path: Option<String>,
    pub workbench_editor_id: Option<String>,
    pub workbench_name: Option<String>,
    pub filter_keyword: Option<String>,
    pub existing_menus: Vec<String>,
    #[serde(skip)]
    pub raw_fields: Vec<MenuMakerField>,
    #[serde(skip)]
    pub source_masters: Vec<String>,
    #[serde(skip)]
    pub source_path: Option<PathBuf>,
    /// SCOL member meshes/transforms used as a preview fallback when the
    /// collection's own generated MODL NIF is not shipped in any archive.
    #[serde(skip)]
    pub preview_parts: Vec<MenuPreviewPart>,
}

impl MenuItemCatalogEntry {
    pub fn into_item(&self) -> MenuMakerItem {
        MenuMakerItem {
            key: self.key.clone(),
            source_plugin: self.source_plugin.clone(),
            source_form_id: self.source_form_id,
            source_mod_id: self.source_mod_id.clone(),
            source_mod_name: self.source_mod_name.clone(),
            editor_id: self.editor_id.clone(),
            name: self.name.clone(),
            created_object_name: self.created_object_name.clone(),
            model_path: self.model_path.clone(),
            workbench: self
                .workbench_name
                .clone()
                .or_else(|| self.workbench_editor_id.clone()),
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct WorkshopMainRecord {
    pub source_plugin: String,
    pub source_mod_id: String,
    pub source_mod_name: String,
    pub source_masters: Vec<String>,
    pub source_path: PathBuf,
    pub fields: Vec<MenuMakerField>,
    /// Canonical keys (`owner:low24`) of the winning FLST LNAM entries.
    pub entries: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct MenuCatalogReport {
    pub profile: String,
    pub plugins_scanned: usize,
    pub items: Vec<MenuItemCatalogEntry>,
    pub warnings: Vec<String>,
    #[serde(skip)]
    pub workshop_main: Option<WorkshopMainRecord>,
    /// Active plugin order used during the scan (case-preserving names).
    #[serde(skip)]
    pub plugin_order: Vec<String>,
    /// Direct masters keyed by lowercase plugin filename.
    #[serde(skip)]
    pub plugin_masters: HashMap<String, Vec<String>>,
}

#[derive(Debug, Clone)]
pub struct CatalogPlugin {
    pub name: String,
    pub path: PathBuf,
    pub source_mod_id: String,
    pub source_mod_name: String,
    pub is_base: bool,
}

#[derive(Debug, Clone, Default)]
pub struct PruneReport {
    pub removed_items: Vec<String>,
    pub menu_changes: Vec<String>,
    pub inactive_items: Vec<String>,
}

fn is_plugin_file(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    lower.ends_with(".esp") || lower.ends_with(".esm") || lower.ends_with(".esl")
}

pub(crate) fn decode_zstring(data: &[u8]) -> Option<String> {
    let end = data
        .iter()
        .position(|byte| *byte == 0)
        .unwrap_or(data.len());
    if end == 0 {
        return None;
    }
    let text = String::from_utf8_lossy(&data[..end]).trim().to_owned();
    (!text.is_empty()).then_some(text)
}

fn looks_like_model_path(text: &str) -> bool {
    let lower = text.trim().to_ascii_lowercase();
    !lower.is_empty()
        && lower.ends_with(".nif")
        && !text.chars().any(|ch| ch.is_control() || ch == '\0')
}

pub fn normalize_model_path(raw: &str) -> Option<String> {
    let trimmed = raw.trim().trim_matches('\0').replace('\\', "/");
    if !looks_like_model_path(&trimmed) {
        return None;
    }
    let trimmed = trimmed.trim_start_matches('/').to_owned();
    if trimmed
        .get(..6)
        .is_some_and(|head| head.eq_ignore_ascii_case("meshes"))
    {
        Some(trimmed)
    } else {
        Some(format!("meshes/{trimmed}"))
    }
}

/// Human-friendly label from a Bethesda editor ID. Keeps the raw ID separately
/// when exact identifiers matter.
pub fn pretty_editor_id(editor_id: &str) -> String {
    let mut text = editor_id.trim();
    for prefix in [
        "workshop_co_",
        "Workshop_co_",
        "workshopco_",
        "wsfw_co_",
        "WSFW_co_",
        "co_",
        "msf_",
    ] {
        if let Some(rest) = text.strip_prefix(prefix) {
            text = rest;
            break;
        }
    }
    let mut out = String::new();
    let mut previous_lower = false;
    for ch in text.chars() {
        if ch == '_' || ch == '-' {
            if !out.ends_with(' ') && !out.is_empty() {
                out.push(' ');
            }
            previous_lower = false;
            continue;
        }
        if ch.is_ascii_uppercase() && previous_lower && !out.ends_with(' ') {
            out.push(' ');
        }
        out.push(ch);
        previous_lower = ch.is_ascii_lowercase() || ch.is_ascii_digit();
    }
    let collapsed = out.split_whitespace().collect::<Vec<_>>().join(" ");
    if collapsed.is_empty() {
        editor_id.to_owned()
    } else {
        collapsed
    }
}

pub(crate) fn parse_subrecords(data: &[u8]) -> Vec<(String, Vec<u8>)> {
    let mut fields = Vec::new();
    let mut offset = 0usize;
    while offset + 6 <= data.len() {
        let sig = String::from_utf8_lossy(&data[offset..offset + 4]).into_owned();
        let size = u16::from_le_bytes([data[offset + 4], data[offset + 5]]) as usize;
        if sig == "XXXX" && size == 4 && offset + 16 <= data.len() {
            let real_size = u32::from_le_bytes([
                data[offset + 6],
                data[offset + 7],
                data[offset + 8],
                data[offset + 9],
            ]) as usize;
            let real_sig = String::from_utf8_lossy(&data[offset + 10..offset + 14]).into_owned();
            let payload_start = offset + 16;
            let Some(payload_end) = payload_start.checked_add(real_size) else {
                break;
            };
            if payload_end > data.len() {
                break;
            }
            fields.push((real_sig, data[payload_start..payload_end].to_vec()));
            offset = payload_end;
            continue;
        }
        let start = offset + 6;
        let Some(end) = start.checked_add(size) else {
            break;
        };
        if end > data.len() {
            break;
        }
        fields.push((sig, data[start..end].to_vec()));
        offset = end;
    }
    fields
}

pub(crate) fn parse_header(bytes: &[u8]) -> Option<(u32, bool, Vec<String>, usize)> {
    if bytes.len() < 24 || &bytes[0..4] != b"TES4" {
        return None;
    }
    let data_size = u32::from_le_bytes([bytes[4], bytes[5], bytes[6], bytes[7]]) as usize;
    let data_end = 24usize.checked_add(data_size)?;
    if data_end > bytes.len() {
        return None;
    }
    let flags = u32::from_le_bytes([bytes[8], bytes[9], bytes[10], bytes[11]]);
    let localized = flags & 0x80 != 0;
    let mut masters = Vec::new();
    let mut offset = 24usize;
    while offset + 6 <= data_end {
        let sig = &bytes[offset..offset + 4];
        let size = u16::from_le_bytes([bytes[offset + 4], bytes[offset + 5]]) as usize;
        let start = offset + 6;
        let Some(end) = start.checked_add(size) else {
            break;
        };
        if end > data_end {
            break;
        }
        if sig == b"MAST"
            && let Some(master) = decode_zstring(&bytes[start..end])
        {
            masters.push(master);
        }
        offset = end;
    }
    Some((flags, localized, masters, data_end))
}

pub(crate) fn record_payload<'a>(
    stored: &'a [u8],
    flags: u32,
    owned: &'a mut Option<Vec<u8>>,
) -> Option<&'a [u8]> {
    if flags & RECORD_FLAG_COMPRESSED == 0 {
        return Some(stored);
    }
    if stored.len() <= 4 {
        return None;
    }
    let mut decoder = ZlibDecoder::new(&stored[4..]);
    let mut out = Vec::new();
    decoder.read_to_end(&mut out).ok()?;
    *owned = Some(out);
    owned.as_deref()
}

pub(crate) type RecordVisitor<'a> = &'a mut dyn FnMut(&[u8; 4], u32, u32, u64, &[u8]);

pub(crate) fn walk_records(
    bytes: &[u8],
    start: usize,
    end: usize,
    on_record: RecordVisitor<'_>,
) -> std::result::Result<(), String> {
    let limit = end.min(bytes.len());
    let mut offset = start;
    while offset + 4 <= limit {
        let sig: &[u8; 4] = bytes[offset..offset + 4]
            .try_into()
            .map_err(|_| "truncated record signature".to_owned())?;
        if sig == b"GRUP" {
            if offset + 24 > limit {
                return Err("truncated GRUP header".to_owned());
            }
            let size = u32::from_le_bytes([
                bytes[offset + 4],
                bytes[offset + 5],
                bytes[offset + 6],
                bytes[offset + 7],
            ]) as usize;
            if size < 24 || offset + size > limit {
                return Err("GRUP extends past end of plugin".to_owned());
            }
            walk_records(bytes, offset + 24, offset + size, on_record)?;
            offset += size;
            continue;
        }
        if offset + 24 > limit {
            return Err("truncated record header".to_owned());
        }
        let data_size = u32::from_le_bytes([
            bytes[offset + 4],
            bytes[offset + 5],
            bytes[offset + 6],
            bytes[offset + 7],
        ]) as usize;
        let flags = u32::from_le_bytes([
            bytes[offset + 8],
            bytes[offset + 9],
            bytes[offset + 10],
            bytes[offset + 11],
        ]);
        let raw_form_id = u32::from_le_bytes([
            bytes[offset + 12],
            bytes[offset + 13],
            bytes[offset + 14],
            bytes[offset + 15],
        ]);
        let data_start = offset + 24;
        let Some(data_end) = data_start.checked_add(data_size) else {
            return Err("record data overruns plugin".to_owned());
        };
        if data_end > limit {
            return Err("record data overruns group".to_owned());
        }
        on_record(
            sig,
            flags,
            raw_form_id,
            offset as u64,
            &bytes[data_start..data_end],
        );
        offset = data_end;
    }
    Ok(())
}

pub(crate) fn canonical_key(raw_form_id: u32, masters: &[String], plugin_name: &str) -> Option<String> {
    let high = (raw_form_id >> 24) as usize;
    let owner = if high < masters.len() {
        masters[high].as_str()
    } else if high == masters.len() {
        plugin_name
    } else {
        return None;
    };
    Some(format!(
        "{}:{:06x}",
        owner.to_ascii_lowercase(),
        raw_form_id & 0x00FF_FFFF
    ))
}

pub(crate) fn resolve_form_key(raw_form_id: u32, masters: &[String], plugin_name: &str) -> Option<String> {
    if raw_form_id == 0 || raw_form_id == 0xFFFF_FFFF {
        return None;
    }
    canonical_key(raw_form_id, masters, plugin_name)
}

fn first_u32(data: &[u8]) -> Option<u32> {
    let bytes = data.get(0..4)?;
    Some(u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
}

pub(crate) fn decode_string_field(data: &[u8], localized: bool) -> Option<String> {
    if localized && data.len() == 4 {
        return None;
    }
    decode_zstring(data)
}

#[derive(Clone, Default)]
struct MetaEntry {
    signature: String,
    editor_id: Option<String>,
    full_name: Option<String>,
    description: Option<String>,
    model_path: Option<String>,
}

#[derive(Debug, Clone, Default)]
struct ScolDef {
    /// (member canonical key, position, rotation radians, scale)
    entries: Vec<(String, [f32; 3], [f32; 3], f32)>,
}

#[derive(Clone)]
struct PendingCobj {
    key: String,
    source_plugin: String,
    source_form_id: u32,
    source_signature: String,
    source_mod_id: String,
    source_mod_name: String,
    source_masters: Vec<String>,
    source_path: PathBuf,
    fields: Vec<MenuMakerField>,
    editor_id: Option<String>,
    description: Option<String>,
    cnam: Option<u32>,
    bnam: Option<u32>,
    fnam: Option<u32>,
}

#[derive(Clone, Default)]
struct FlstDef {
    editor_id: Option<String>,
    full_name: Option<String>,
    entries: Vec<String>,
}

fn parse_flst_entries(
    fields: &[(String, Vec<u8>)],
    masters: &[String],
    plugin_name: &str,
) -> Vec<String> {
    let mut entries = Vec::new();
    for (sig, data) in fields {
        if sig != "LNAM" || !data.len().is_multiple_of(4) {
            continue;
        }
        for chunk in data.as_chunks::<4>().0 {
            let raw = u32::from_le_bytes(*chunk);
            if let Some(key) = resolve_form_key(raw, masters, plugin_name) {
                entries.push(key);
            }
        }
    }
    entries
}

fn extract_model_path(fields: &[(String, Vec<u8>)], localized: bool) -> Option<String> {
    for (sig, data) in fields {
        if !matches!(sig.as_str(), "MODL" | "MOD2" | "MOD3" | "MOD4" | "MOD5") {
            continue;
        }
        if localized && data.len() == 4 {
            continue;
        }
        if let Some(text) = decode_zstring(data)
            && looks_like_model_path(&text)
            && let Some(normalized) = normalize_model_path(&text)
        {
            return Some(normalized);
        }
    }
    None
}

fn parse_meta(signature: &str, fields: &[(String, Vec<u8>)], localized: bool) -> MetaEntry {
    let mut meta = MetaEntry {
        signature: signature.to_owned(),
        ..Default::default()
    };
    for (sig, data) in fields {
        match sig.as_str() {
            "EDID" if meta.editor_id.is_none() => {
                meta.editor_id = decode_zstring(data);
            }
            "FULL" if meta.full_name.is_none() => {
                meta.full_name = decode_string_field(data, localized);
            }
            "DESC" if meta.description.is_none() => {
                meta.description = decode_string_field(data, localized);
            }
            _ => {}
        }
    }
    meta.model_path = extract_model_path(fields, localized);
    meta
}

/// Catalog all workshop menu items in the active Fallout 4 plugins of a
/// profile (base/DLC/CC in the game Data directory + enabled store mods).
pub fn catalog_for_profile(store: &Store, profile_name: &str) -> Result<MenuCatalogReport> {
    let profile = store.load_profile(profile_name)?;
    if !profile.game.eq_ignore_ascii_case("fo4") {
        return Err(Error::Invalid(format!(
            "MenuMaker supports Fallout 4 profiles only (profile '{}' is for '{}')",
            profile_name, profile.game
        )));
    }
    let state = load_state(store)?;
    let plugins = active_plugin_files(store, &profile, Some(&state.plugin_name))?;
    let mut report = catalog_from_plugins(&plugins, Some(&state.plugin_name))?;
    report.profile = profile_name.to_owned();
    Ok(report)
}

pub(crate) fn active_plugin_files(
    store: &Store,
    profile: &crate::store::Profile,
    skip_plugin_name: Option<&str>,
) -> Result<Vec<CatalogPlugin>> {
    let mut plugins = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    let data_dir = games::detect_fo4(None)
        .ok()
        .flatten()
        .map(|install| PathBuf::from(install.data_dir));
    if let Some(data_dir) = &data_dir {
        for name in BASE_GAME_ORDER {
            let path = data_dir.join(name);
            if path.is_file() {
                let key = name.to_ascii_lowercase();
                seen.insert(key);
                plugins.push(CatalogPlugin {
                    name: name.to_owned(),
                    path,
                    source_mod_id: String::new(),
                    source_mod_name: "Fallout 4".to_owned(),
                    is_base: true,
                });
            }
        }
        // Other official plugins (Creation Club) present in Data, sorted.
        let mut extra = Vec::new();
        if let Ok(entries) = std::fs::read_dir(data_dir) {
            for entry in entries.flatten() {
                let path = entry.path();
                if !path.is_file() {
                    continue;
                }
                let Some(name) = path.file_name().and_then(|name| name.to_str()) else {
                    continue;
                };
                if !is_plugin_file(name)
                    || seen.contains(&name.to_ascii_lowercase())
                    || !crate::records::is_official_base_plugin(name)
                {
                    continue;
                }
                extra.push(name.to_owned());
            }
        }
        extra.sort_by_key(|name| name.to_ascii_lowercase());
        for name in extra {
            let path = data_dir.join(&name);
            seen.insert(name.to_ascii_lowercase());
            plugins.push(CatalogPlugin {
                name,
                path,
                source_mod_id: String::new(),
                source_mod_name: "Fallout 4".to_owned(),
                is_base: true,
            });
        }
    }
    let ordered = loadorder::sort_mod_ids(&profile.mods, |id| {
        store.load_mod(id).ok().and_then(|record| record.category)
    });
    for mod_id in ordered {
        let record = store.load_mod(&mod_id)?;
        if record
            .game
            .as_deref()
            .is_some_and(|game| !game.eq_ignore_ascii_case("fo4"))
        {
            continue;
        }
        let mod_root = store.mod_root(&mod_id);
        for file in &record.files {
            if file.root.as_deref() == Some("game") {
                continue;
            }
            let plugin_name = Path::new(&file.path)
                .file_name()
                .and_then(|name| name.to_str())
                .unwrap_or("");
            if !is_plugin_file(plugin_name) {
                continue;
            }
            if skip_plugin_name.is_some_and(|skip| plugin_name.eq_ignore_ascii_case(skip)) {
                continue;
            }
            let key = plugin_name.to_ascii_lowercase();
            if !seen.insert(key) {
                continue;
            }
            let physical = file.source_path.as_deref().unwrap_or(&file.path);
            let path = mod_root.join(physical);
            if !path.is_file() {
                continue;
            }
            plugins.push(CatalogPlugin {
                name: plugin_name.to_owned(),
                path,
                source_mod_id: record.id.clone(),
                source_mod_name: record.name.clone(),
                is_base: false,
            });
        }
    }
    Ok(plugins)
}

/// Scan an explicit ordered plugin list. Used by `catalog_for_profile` and tests.
pub fn catalog_from_plugins(
    plugins: &[CatalogPlugin],
    skip_plugin_name: Option<&str>,
) -> Result<MenuCatalogReport> {
    let mut warnings = Vec::new();
    let mut pending_cobjs: BTreeMap<String, PendingCobj> = BTreeMap::new();
    let mut flsts: HashMap<String, FlstDef> = HashMap::new();
    let mut scols: HashMap<String, ScolDef> = HashMap::new();
    let mut workshop_main: Option<WorkshopMainRecord> = None;
    let mut plugin_order: Vec<String> = Vec::new();
    let mut plugin_masters: HashMap<String, Vec<String>> = HashMap::new();
    let mut scanned = 0usize;

    // Pass 1: winning COBJ and FLST records, plus referenced FormID keys.
    for plugin in plugins {
        if skip_plugin_name.is_some_and(|skip| plugin.name.eq_ignore_ascii_case(skip)) {
            continue;
        }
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
            |sig: &[u8; 4], flags: u32, raw_fid: u32, offset: u64, stored: &[u8]| {
                if sig != b"COBJ" && sig != b"FLST" && sig != b"SCOL" {
                    return;
                }
                let Some(key) = canonical_key(raw_fid, &masters, &plugin.name) else {
                    return;
                };
                let mut owned = None;
                let Some(payload) = record_payload(stored, flags, &mut owned) else {
                    warnings.push(format!(
                        "{} record {:08X} in '{}' could not be decompressed",
                        String::from_utf8_lossy(sig),
                        raw_fid,
                        plugin.name
                    ));
                    return;
                };
                let fields = parse_subrecords(payload);
                if sig == b"FLST" {
                    let mut def = FlstDef::default();
                    for (fsig, data) in &fields {
                        match fsig.as_str() {
                            "EDID" if def.editor_id.is_none() => {
                                def.editor_id = decode_zstring(data);
                            }
                            "FULL" if def.full_name.is_none() => {
                                def.full_name = decode_string_field(data, localized);
                            }
                            _ => {}
                        }
                    }
                    def.entries = parse_flst_entries(&fields, &masters, &plugin.name);
                    if key == WORKSHOP_MENU_MAIN_KEY {
                        workshop_main = Some(WorkshopMainRecord {
                            source_plugin: plugin.name.clone(),
                            source_mod_id: plugin.source_mod_id.clone(),
                            source_mod_name: plugin.source_mod_name.clone(),
                            source_masters: masters.clone(),
                            source_path: plugin.path.clone(),
                            fields: fields
                                .iter()
                                .map(|(signature, data)| MenuMakerField {
                                    signature: signature.clone(),
                                    data: data.clone(),
                                })
                                .collect(),
                            entries: def.entries.clone(),
                        });
                    }
                    flsts.insert(key, def);
                    return;
                }
                if sig == b"SCOL" {
                    let mut def = ScolDef::default();
                    let mut pending_member: Option<String> = None;
                    for (fsig, data) in &fields {
                        match fsig.as_str() {
                            "ONAM" => {
                                pending_member = first_u32(data).and_then(|raw| {
                                    resolve_form_key(raw, &masters, &plugin.name)
                                });
                            }
                            "DATA" => {
                                let Some(member) = pending_member.as_ref() else {
                                    continue;
                                };
                                for chunk in data.as_chunks::<28>().0 {
                                    let mut values = [0.0f32; 7];
                                    for (slot, bytes) in
                                        values.iter_mut().zip(chunk.as_chunks::<4>().0)
                                    {
                                        *slot = f32::from_le_bytes(*bytes);
                                    }
                                    let scale = if values[6].is_finite() && values[6] > 0.0 {
                                        values[6]
                                    } else {
                                        1.0
                                    };
                                    def.entries.push((
                                        member.clone(),
                                        [values[0], values[1], values[2]],
                                        [values[3], values[4], values[5]],
                                        scale,
                                    ));
                                }
                                pending_member = None;
                            }
                            _ => {}
                        }
                    }
                    scols.insert(key, def);
                    return;
                }
                let mut cobj = PendingCobj {
                    key: key.clone(),
                    source_plugin: plugin.name.clone(),
                    source_form_id: raw_fid,
                    source_signature: "COBJ".to_owned(),
                    source_mod_id: plugin.source_mod_id.clone(),
                    source_mod_name: plugin.source_mod_name.clone(),
                    source_masters: masters.clone(),
                    source_path: plugin.path.clone(),
                    fields: fields
                        .iter()
                        .map(|(signature, data)| MenuMakerField {
                            signature: signature.clone(),
                            data: data.clone(),
                        })
                        .collect(),
                    editor_id: None,
                    description: None,
                    cnam: None,
                    bnam: None,
                    fnam: None,
                };
                for (fsig, data) in &fields {
                    match fsig.as_str() {
                        "EDID" if cobj.editor_id.is_none() => {
                            cobj.editor_id = decode_zstring(data);
                        }
                        "DESC" if cobj.description.is_none() => {
                            cobj.description = decode_string_field(data, localized);
                        }
                        "CNAM" if cobj.cnam.is_none() => cobj.cnam = first_u32(data),
                        "BNAM" if cobj.bnam.is_none() => cobj.bnam = first_u32(data),
                        "FNAM" if cobj.fnam.is_none() => cobj.fnam = first_u32(data),
                        _ => {}
                    }
                }
                let _ = offset;
                pending_cobjs.insert(key, cobj);
            };
        if let Err(error) = walk_records(&bytes, data_end, bytes.len(), &mut on_record) {
            warnings.push(format!(
                "plugin '{}' scan stopped early: {error}",
                plugin.name
            ));
        }
    }

    // Collect every key whose record metadata (name/model) we need.
    let mut needed: HashSet<String> = HashSet::new();
    for cobj in pending_cobjs.values() {
        for raw in [cobj.cnam, cobj.bnam, cobj.fnam].into_iter().flatten() {
            if let Some(key) = resolve_form_key(raw, &cobj.source_masters, &cobj.source_plugin) {
                needed.insert(key);
            }
        }
    }
    for flst in flsts.values() {
        for entry in &flst.entries {
            needed.insert(entry.clone());
        }
    }
    for scol in scols.values() {
        for (entry, _, _, _) in &scol.entries {
            needed.insert(entry.clone());
        }
    }

    // Pass 2: metadata (EDID/FULL/DESC/model) for needed records.
    let mut metadata: HashMap<String, MetaEntry> = HashMap::new();
    for plugin in plugins {
        if skip_plugin_name.is_some_and(|skip| plugin.name.eq_ignore_ascii_case(skip)) {
            continue;
        }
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
                let sig_text = String::from_utf8_lossy(sig).into_owned();
                metadata.insert(key, parse_meta(&sig_text, &fields, localized));
            };
        let _ = walk_records(&bytes, data_end, bytes.len(), &mut on_record);
    }

    // Build the existing WorkshopMenuMain -> FLST -> keyword path map.
    let mut keyword_paths: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let root = flsts.get(WORKSHOP_MENU_MAIN_KEY);
    if let Some(root_def) = root {
        let mut stack: Vec<(String, Vec<String>, usize)> = Vec::new();
        for entry in &root_def.entries {
            if flsts.contains_key(entry) {
                stack.push((entry.clone(), Vec::new(), 0));
            } else {
                keyword_paths
                    .entry(entry.clone())
                    .or_default()
                    .push("Workshop".to_owned());
            }
        }
        let mut seen_paths: HashSet<(String, Vec<String>)> = HashSet::new();
        while let Some((flst_key, parent_path, depth)) = stack.pop() {
            if depth > 16 {
                continue;
            }
            let Some(def) = flsts.get(&flst_key) else {
                continue;
            };
            let label = def
                .full_name
                .clone()
                .or_else(|| def.editor_id.as_deref().map(pretty_editor_id))
                .unwrap_or_else(|| flst_key.clone());
            let mut path = parent_path.clone();
            path.push(label);
            for entry in &def.entries {
                if flsts.contains_key(entry) {
                    if seen_paths.insert((entry.clone(), path.clone())) {
                        stack.push((entry.clone(), path.clone(), depth + 1));
                    }
                } else {
                    let paths = keyword_paths.entry(entry.clone()).or_default();
                    let text = path.join(" / ");
                    if !paths.contains(&text) {
                        paths.push(text);
                    }
                }
            }
        }
    } else {
        warnings.push(
            "WorkshopMenuMain FLST (Fallout4.esm 00106DA2) was not found in the scanned plugins"
                .to_owned(),
        );
    }

    let mut items = Vec::new();
    for cobj in pending_cobjs.into_values() {
        let bnam_key = cobj
            .bnam
            .and_then(|raw| resolve_form_key(raw, &cobj.source_masters, &cobj.source_plugin));
        let fnam_key = cobj
            .fnam
            .and_then(|raw| resolve_form_key(raw, &cobj.source_masters, &cobj.source_plugin));
        let cnam_key = cobj
            .cnam
            .and_then(|raw| resolve_form_key(raw, &cobj.source_masters, &cobj.source_plugin));
        let bnam_meta = bnam_key.as_ref().and_then(|key| metadata.get(key));
        let fnam_meta = fnam_key.as_ref().and_then(|key| metadata.get(key));
        let bnam_edid = bnam_meta
            .and_then(|meta| meta.editor_id.clone())
            .unwrap_or_default();
        let is_workshop_workbench = bnam_edid
            .to_ascii_lowercase()
            .starts_with("workshopworkbench");
        let fnam_in_menu_tree = fnam_key
            .as_ref()
            .is_some_and(|key| keyword_paths.contains_key(key));
        // Workshop build items either target a WorkshopWorkbench* keyword or
        // (for scrap/recipe-only entries) have no workbench keyword and are
        // placed by a filter keyword that exists in the workshop menu tree.
        if !is_workshop_workbench && !(cobj.bnam.unwrap_or(0) == 0 && fnam_in_menu_tree) {
            continue;
        }
        let mut created_meta = cnam_key.as_ref().and_then(|key| metadata.get(key));
        // Entries whose created object is missing, or an FLST (a workshop
        // submenu/variant list rather than a placeable item), are not useful
        // selectable menu items.
        if created_meta.is_none()
            || created_meta.is_some_and(|meta| meta.signature == "FLST")
        {
            continue;
        }
        let mut model_path = created_meta.and_then(|meta| meta.model_path.clone());
        if model_path.is_none()
            && let Some(key) = &cnam_key
            && flsts.contains_key(key)
        {
            // Created object is a FLST (alternate forms): use the first model
            // found in its entries for the preview fallback.
            let mut visited = HashSet::new();
            let mut stack = vec![key.clone()];
            while let Some(next) = stack.pop() {
                if !visited.insert(next.clone()) {
                    continue;
                }
                if let Some(meta) = metadata.get(&next) {
                    if let Some(model) = &meta.model_path {
                        model_path = Some(model.clone());
                        break;
                    }
                    if meta.signature == "FLST" {
                        created_meta = Some(meta);
                    }
                }
                if let Some(def) = flsts.get(&next) {
                    stack.extend(def.entries.iter().cloned());
                }
            }
        }
        let created_name = created_meta
            .and_then(|meta| meta.full_name.clone())
            .or_else(|| {
                created_meta
                    .and_then(|meta| meta.editor_id.as_deref())
                    .map(pretty_editor_id)
            });
        let created_edid = created_meta.and_then(|meta| meta.editor_id.clone());
        let created_sig = created_meta.map(|meta| meta.signature.clone());
        let cobj_pretty = cobj.editor_id.as_deref().map(pretty_editor_id);
        let name = created_name
            .clone()
            .or_else(|| cobj_pretty.clone())
            .unwrap_or_else(|| {
                cobj.editor_id
                    .clone()
                    .unwrap_or_else(|| format!("COBJ {:08X}", cobj.source_form_id))
            });
        let description = cobj
            .description
            .clone()
            .or_else(|| created_meta.and_then(|meta| meta.description.clone()));
        let existing_menus = fnam_key
            .as_ref()
            .and_then(|key| keyword_paths.get(key))
            .cloned()
            .unwrap_or_default();
        let mut preview_parts = Vec::new();
        if created_meta.is_some_and(|meta| meta.signature == "SCOL")
            && let Some(def) = cnam_key.as_ref().and_then(|key| scols.get(key))
        {
            for (member, position, rotation, scale) in &def.entries {
                if let Some(path) = metadata
                    .get(member)
                    .and_then(|meta| meta.model_path.as_deref())
                {
                    preview_parts.push(MenuPreviewPart {
                        model_path: path.to_owned(),
                        position: *position,
                        rotation: *rotation,
                        scale: *scale,
                    });
                }
            }
        }
        items.push(MenuItemCatalogEntry {
            key: cobj.key,
            source_plugin: cobj.source_plugin,
            source_form_id: cobj.source_form_id,
            source_signature: cobj.source_signature,
            source_mod_id: cobj.source_mod_id,
            source_mod_name: cobj.source_mod_name,
            editor_id: cobj.editor_id,
            name,
            description,
            created_object_form_id: cobj.cnam,
            created_object_key: cnam_key,
            created_object_name: created_name,
            created_object_editor_id: created_edid,
            created_object_signature: created_sig,
            model_path,
            workbench_editor_id: bnam_meta.and_then(|meta| meta.editor_id.clone()),
            workbench_name: bnam_meta
                .and_then(|meta| meta.full_name.clone())
                .or_else(|| {
                    bnam_meta
                        .and_then(|meta| meta.editor_id.as_deref())
                        .map(pretty_editor_id)
                }),
            filter_keyword: fnam_meta
                .and_then(|meta| meta.editor_id.clone())
                .or_else(|| fnam_key.clone()),
            existing_menus,
            raw_fields: cobj.fields,
            source_masters: cobj.source_masters,
            source_path: Some(cobj.source_path),
            preview_parts,
        });
    }
    items.sort_by(|left, right| {
        left.name
            .to_ascii_lowercase()
            .cmp(&right.name.to_ascii_lowercase())
            .then_with(|| left.key.cmp(&right.key))
    });
    Ok(MenuCatalogReport {
        profile: String::new(),
        plugins_scanned: scanned,
        items,
        warnings,
        workshop_main,
        plugin_order,
        plugin_masters,
    })
}

/// Check configured menu items against the catalog and the store. Items whose
/// source mod was removed (or whose source plugin is gone) are pruned and the
/// state is saved. Items from installed but inactive mods are kept and
/// reported as inactive so re-enabling the mod restores them.
pub fn prune_orphans(
    store: &Store,
    profile_name: &str,
    catalog: &MenuCatalogReport,
) -> Result<PruneReport> {
    let mut state = load_state(store)?;
    let catalog_keys: HashSet<&str> = catalog.items.iter().map(|item| item.key.as_str()).collect();
    let mut report = PruneReport::default();
    let mut changed = false;
    for menu in &mut state.menus {
        let before = menu.items.len();
        let mut kept = Vec::new();
        for item in menu.items.drain(..) {
            if catalog_keys.contains(item.key.as_str()) {
                kept.push(item);
                continue;
            }
            let source_mod_present =
                item.source_mod_id.is_empty() || store.load_mod(&item.source_mod_id).is_ok();
            if source_mod_present && source_plugin_file_available(store, &item) {
                report.inactive_items.push(format!(
                    "{} in '{}': source plugin '{}' is inactive in profile '{}'",
                    item.name, menu.name, item.source_plugin, profile_name
                ));
                kept.push(item);
            } else {
                report
                    .removed_items
                    .push(format!("{} / {} ({})", menu.name, item.name, item.key));
                changed = true;
            }
        }
        menu.items = kept;
        if menu.items.len() != before {
            report.menu_changes.push(format!(
                "{}: removed {} orphan item(s)",
                menu.name,
                before.saturating_sub(menu.items.len())
            ));
        }
    }
    if changed {
        state.plugin_dirty = true;
        save_state(store, &state)?;
    }
    Ok(report)
}

/// Whether the cached source plugin file still exists in the store mod or the
/// game Data directory. Used for orphan decisions on inactive items.
fn source_plugin_file_available(store: &Store, item: &MenuMakerItem) -> bool {
    if item.source_mod_id.is_empty() {
        if let Ok(Some(install)) = games::detect_fo4(None) {
            return PathBuf::from(install.data_dir)
                .join(&item.source_plugin)
                .is_file();
        }
        return false;
    }
    let Ok(record) = store.load_mod(&item.source_mod_id) else {
        return false;
    };
    record.files.iter().any(|file| {
        Path::new(&file.path)
            .file_name()
            .and_then(|name| name.to_str())
            .is_some_and(|name| name.eq_ignore_ascii_case(&item.source_plugin))
            && file.root.as_deref() != Some("game")
            && store
                .mod_root(&item.source_mod_id)
                .join(file.source_path.as_deref().unwrap_or(&file.path))
                .is_file()
    })
}

/// Resolve a catalog key to an item in the catalog.
pub fn find_catalog_item<'a>(
    catalog: &'a MenuCatalogReport,
    reference: &str,
) -> Option<&'a MenuItemCatalogEntry> {
    let trimmed = reference.trim();
    let lower = trimmed.to_ascii_lowercase();
    catalog.items.iter().find(|item| {
        item.key.eq_ignore_ascii_case(&lower)
            || item
                .editor_id
                .as_deref()
                .is_some_and(|edid| edid.eq_ignore_ascii_case(trimmed))
            || item.name.eq_ignore_ascii_case(trimmed)
    })
}

/// Find a source COBJ in the catalog by canonical key, for unit tests/helpers.
pub fn catalog_item_by_key<'a>(
    catalog: &'a MenuCatalogReport,
    key: &str,
) -> Option<&'a MenuItemCatalogEntry> {
    catalog
        .items
        .iter()
        .find(|item| item.key.eq_ignore_ascii_case(key))
}

/// Register or rename a custom menu in the state. Returns the menu id.
pub fn create_menu(store: &Store, state: &mut MenuMakerState, name: &str) -> Result<CustomMenu> {
    let trimmed = name.trim();
    if trimmed.is_empty() {
        return Err(Error::Invalid("menu name is empty".to_owned()));
    }
    if trimmed.chars().count() > 80 {
        return Err(Error::Invalid(
            "menu name is too long (max 80 characters)".to_owned(),
        ));
    }
    if trimmed.chars().any(char::is_control) {
        return Err(Error::Invalid(
            "menu name contains control characters".to_owned(),
        ));
    }
    if state
        .menus
        .iter()
        .any(|menu| menu.name.eq_ignore_ascii_case(trimmed))
    {
        return Err(Error::Conflict(format!("menu '{trimmed}' already exists")));
    }
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or(0);
    let base_id = format!(
        "{:08x}",
        (stamp as u32) ^ (state.menus.len() as u32).wrapping_mul(0x9E37_79B9)
    );
    let mut id = base_id.clone();
    let mut attempt = 1u32;
    while state.menus.iter().any(|menu| menu.id == id) {
        id = format!("{:08x}", (stamp as u32).wrapping_add(attempt));
        attempt = attempt.wrapping_add(1);
    }
    let slug = menu_editor_slug(trimmed);
    let mut editor_id = format!("ModSmithMenu_{slug}");
    let mut suffix = 1u32;
    while state
        .menus
        .iter()
        .any(|menu| menu.editor_id.eq_ignore_ascii_case(&editor_id))
    {
        editor_id = format!("ModSmithMenu_{slug}_{suffix}");
        suffix += 1;
    }
    let menu = CustomMenu {
        id,
        name: trimmed.to_owned(),
        editor_id,
        created_at: crate::config::now_unix(),
        items: Vec::new(),
    };
    state.menus.push(menu.clone());
    state.plugin_dirty = true;
    save_state(store, state)?;
    Ok(menu)
}

pub fn menu_editor_slug(name: &str) -> String {
    let mut out = String::new();
    for ch in name.chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch);
        } else if !out.ends_with('_') {
            out.push('_');
        }
    }
    let trimmed = out.trim_matches('_');
    let candidate: String = trimmed.chars().take(36).collect();
    if candidate.is_empty() {
        "Menu".to_owned()
    } else {
        candidate
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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

    type TestRecordFields<'a> = (&'a [u8; 4], u32, Vec<(&'a [u8; 4], Vec<u8>)>);

    fn build_test_plugin(records: &[TestRecordFields<'_>]) -> Vec<u8> {
        let mut header = Vec::new();
        push_sub(&mut header, b"HEDR", &[0u8; 12]);
        push_sub(&mut header, b"MAST", &zstring("Fallout4.esm"));
        let mut bytes = Vec::new();
        bytes.extend_from_slice(b"TES4");
        bytes.extend_from_slice(&(header.len() as u32).to_le_bytes());
        bytes.extend_from_slice(&[0u8; 16]);
        bytes.extend_from_slice(&header);
        let mut groups: BTreeMap<String, Vec<u8>> = BTreeMap::new();
        for (sig, fid, fields) in records {
            let mut body = Vec::new();
            push_record(&mut body, sig, *fid, fields);
            groups
                .entry(String::from_utf8_lossy(*sig).into_owned())
                .or_default()
                .extend_from_slice(&body);
        }
        // Put FLST/COBJ in one group each.
        for mut body in groups.into_values() {
            let mut group = Vec::new();
            group.extend_from_slice(b"GRUP");
            group.extend_from_slice(&((24 + body.len()) as u32).to_le_bytes());
            group.extend_from_slice(&[0u8; 16]);
            group.append(&mut body);
            bytes.extend_from_slice(&group);
        }
        bytes
    }

    #[test]
    fn catalog_finds_workshop_items_and_menu_paths() {
        let dir = tempfile::tempdir().unwrap();
        // Base plugin (master) with menu root, keywords, and a created object.
        let main_flst = build_test_plugin(&[
            (
                b"KYWD",
                0x0000_1001,
                vec![(b"EDID", zstring("WorkshopWorkbenchTypeFurniture"))],
            ),
            (
                b"KYWD",
                0x0000_1002,
                vec![(b"EDID", zstring("WorkshopRecipeFilterChairs"))],
            ),
            (
                b"KYWD",
                0x0000_1003,
                vec![(b"EDID", zstring("WorkshopRecipeFilterMain"))],
            ),
            (
                b"FLST",
                0x0000_2001,
                vec![
                    (b"EDID", zstring("WorkshopMenu01Furniture")),
                    (b"FULL", zstring("Furniture")),
                    (b"LNAM", 0x0000_1002u32.to_le_bytes().to_vec()),
                ],
            ),
            (
                b"FLST",
                0x0010_6DA2,
                vec![
                    (b"EDID", zstring("WorkshopMenuMain")),
                    (b"FULL", zstring("Workshop")),
                    (b"LNAM", 0x0000_2001u32.to_le_bytes().to_vec()),
                    (b"LNAM", 0x0000_1003u32.to_le_bytes().to_vec()),
                ],
            ),
            (
                b"STAT",
                0x0000_3001,
                vec![
                    (b"EDID", zstring("ChairNice")),
                    (b"FULL", zstring("Nice Chair")),
                    (b"MODL", zstring("Furniture\\Chairs\\Nice.nif")),
                ],
            ),
            (
                b"COBJ",
                0x0000_4001,
                vec![
                    (b"EDID", zstring("workshop_co_NiceChair")),
                    (b"CNAM", 0x0000_3001u32.to_le_bytes().to_vec()),
                    (b"BNAM", 0x0000_1001u32.to_le_bytes().to_vec()),
                    (b"FNAM", 0x0000_1002u32.to_le_bytes().to_vec()),
                ],
            ),
            (
                b"COBJ",
                0x0000_4002,
                vec![
                    (b"EDID", zstring("workshop_co_TopLevel")),
                    (b"CNAM", 0x0000_3001u32.to_le_bytes().to_vec()),
                    (b"BNAM", 0x0000_1001u32.to_le_bytes().to_vec()),
                    (b"FNAM", 0x0000_1003u32.to_le_bytes().to_vec()),
                ],
            ),
            (
                b"COBJ",
                0x0000_4003,
                vec![
                    (b"EDID", zstring("co_chem_NotWorkshop")),
                    (b"CNAM", 0x0000_3001u32.to_le_bytes().to_vec()),
                    (b"BNAM", 0x0000_9999u32.to_le_bytes().to_vec()),
                    (b"FNAM", 0x0000_1002u32.to_le_bytes().to_vec()),
                ],
            ),
        ]);
        let main_path = dir.path().join("Fallout4.esm");
        std::fs::write(&main_path, main_flst).unwrap();
        let plugins = vec![CatalogPlugin {
            name: "Fallout4.esm".to_owned(),
            path: main_path,
            source_mod_id: String::new(),
            source_mod_name: "Fallout 4".to_owned(),
            is_base: true,
        }];
        let report = catalog_from_plugins(&plugins, None).unwrap();
        assert_eq!(report.items.len(), 2, "{:?}", report.items);
        let nice = report
            .items
            .iter()
            .find(|item| item.editor_id.as_deref() == Some("workshop_co_NiceChair"))
            .unwrap();
        assert_eq!(nice.name, "Nice Chair");
        assert_eq!(
            nice.model_path.as_deref(),
            Some("meshes/Furniture/Chairs/Nice.nif")
        );
        assert_eq!(
            nice.workbench_editor_id.as_deref(),
            Some("WorkshopWorkbenchTypeFurniture")
        );
        assert_eq!(nice.existing_menus, vec!["Furniture".to_owned()]);
        let top = report
            .items
            .iter()
            .find(|item| item.editor_id.as_deref() == Some("workshop_co_TopLevel"))
            .unwrap();
        assert_eq!(top.existing_menus, vec!["Workshop".to_owned()]);
        assert!(report.warnings.is_empty(), "{:?}", report.warnings);
    }

    #[test]
    fn store_remove_mod_prunes_orphaned_menu_items() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path().join("store")).unwrap();
        let zip_path = dir.path().join("mod.zip");
        {
            let file = std::fs::File::create(&zip_path).unwrap();
            let mut writer = zip::ZipWriter::new(file);
            let options = zip::write::SimpleFileOptions::default();
            writer.start_file("Data/OrphanSource.esp", options).unwrap();
            std::io::Write::write_all(&mut writer, b"not-a-real-plugin").unwrap();
            writer.finish().unwrap();
        }
        let record = store
            .add_archive(&zip_path, Some("Orphan Source"))
            .unwrap()
            .record;
        let mut state = load_state(&store).unwrap();
        create_menu(&store, &mut state, "Orphans").unwrap();
        state.menus[0].items.push(MenuMakerItem {
            key: "orphansource.esp:000800".to_owned(),
            source_plugin: "OrphanSource.esp".to_owned(),
            source_form_id: 0x0100_0800,
            source_mod_id: record.id.clone(),
            source_mod_name: record.name.clone(),
            editor_id: None,
            name: "Orphan".to_owned(),
            created_object_name: None,
            model_path: None,
            workbench: None,
        });
        state.plugin_dirty = false;
        save_state(&store, &state).unwrap();
        store.remove_mod(&record.id).unwrap();
        let after = load_state(&store).unwrap();
        assert!(after.menus[0].items.is_empty());
        assert!(after.plugin_dirty);
    }

    #[test]
    fn mod_removal_prunes_menu_items_and_deduplicates_source() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path().join("store")).unwrap();
        let mut state = load_state(&store).unwrap();
        let menu = create_menu(&store, &mut state, "My Chairs").unwrap();
        state.menus[0].items.push(MenuMakerItem {
            key: "mod.esp:000800".to_owned(),
            source_plugin: "Mod.esp".to_owned(),
            source_form_id: 0x0100_0800,
            source_mod_id: "abc".to_owned(),
            source_mod_name: "Mod".to_owned(),
            editor_id: None,
            name: "Chair".to_owned(),
            created_object_name: None,
            model_path: None,
            workbench: None,
        });
        save_state(&store, &state).unwrap();
        assert_eq!(prune_removed_mod(&store, "abc").unwrap(), 1);
        let after = load_state(&store).unwrap();
        assert!(after.menus[0].items.is_empty());
        assert_eq!(after.menus[0].id, menu.id);
    }
}
