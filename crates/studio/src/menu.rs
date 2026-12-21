use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::io::Write;
use std::path::PathBuf;

use modsmith_core::menus::{
    self, CustomMenu, MenuCatalogReport, MenuItemCatalogEntry, MenuMakerField, MenuMakerItem,
    MenuMakerState,
};
use modsmith_core::store::Store;
use serde::{Deserialize, Serialize};

use crate::StudioError;

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct MenuBuildReport {
    pub mod_id: Option<String>,
    pub mod_name: String,
    pub plugin_name: String,
    pub plugin_path: Option<String>,
    pub profile: String,
    pub menus: usize,
    pub active_items: usize,
    pub inactive_items: usize,
    pub pruned_orphans: Vec<String>,
    pub inactive: Vec<String>,
    pub masters: Vec<String>,
    pub bytes: usize,
    pub rebuilt: bool,
    pub enabled_in: Option<String>,
    pub warnings: Vec<String>,
}

fn core_error(error: impl std::fmt::Display) -> StudioError {
    StudioError::Invalid(error.to_string())
}

fn zstring(text: &str) -> Result<Vec<u8>, StudioError> {
    if !text.is_ascii() || text.bytes().any(|byte| !(0x20..=0x7E).contains(&byte)) {
        return Err(StudioError::Invalid(format!(
            "text '{}' contains non-printable or non-ASCII characters",
            text
        )));
    }
    let mut data = text.as_bytes().to_vec();
    data.push(0);
    Ok(data)
}

fn decode_zstring(data: &[u8]) -> Option<String> {
    let end = data
        .iter()
        .position(|byte| *byte == 0)
        .unwrap_or(data.len());
    if end == 0 {
        None
    } else {
        Some(String::from_utf8_lossy(&data[..end]).into_owned())
    }
}

fn unique_edid(base: &str, suffix: &str, used: &mut HashSet<String>) -> String {
    let lower_suffix = suffix.to_ascii_lowercase();
    let max_base = 100usize.saturating_sub(lower_suffix.len() + 6);
    let mut stem: String = base
        .chars()
        .map(|ch| {
            if ch.is_ascii_alphanumeric() || ch == '_' {
                ch
            } else {
                '_'
            }
        })
        .take(max_base)
        .collect();
    if stem.is_empty() {
        stem = "MSM".to_owned();
    }
    let mut candidate = format!("{stem}{suffix}");
    let mut attempt = 1u32;
    while used.contains(&candidate.to_ascii_lowercase()) {
        candidate = format!("{stem}{suffix}_{attempt}");
        attempt = attempt.saturating_add(1);
    }
    used.insert(candidate.to_ascii_lowercase());
    candidate
}

fn remap_form_id(
    raw: u32,
    source_masters: &[String],
    source_plugin: &str,
    target_index: &HashMap<String, usize>,
) -> Result<u32, StudioError> {
    if raw == 0 || raw == 0xFFFF_FFFF {
        return Ok(raw);
    }
    let high = (raw >> 24) as usize;
    if high == 0xFE {
        return Err(StudioError::Invalid(format!(
            "cannot remap reserved light-master FormID {raw:08X} from '{source_plugin}'"
        )));
    }
    let owner = if high < source_masters.len() {
        source_masters[high].as_str()
    } else if high == source_masters.len() {
        source_plugin
    } else {
        return Err(StudioError::Invalid(format!(
            "FormID {raw:08X} in '{source_plugin}' references master slot {high} but only {} master(s) are declared",
            source_masters.len()
        )));
    };
    let Some(index) = target_index.get(&owner.to_ascii_lowercase()).copied() else {
        return Err(StudioError::Invalid(format!(
            "generated plugin master list is missing owner plugin '{owner}' (referenced by '{source_plugin}')"
        )));
    };
    Ok(((index as u32) << 24) | (raw & 0x00FF_FFFF))
}

fn remap_source_fields(
    record_signature: &str,
    fields: &[MenuMakerField],
    source_masters: &[String],
    source_plugin: &str,
    target_index: &HashMap<String, usize>,
) -> Result<Vec<MenuMakerField>, StudioError> {
    let mut out = fields.to_vec();
    for field in &mut out {
        let offsets =
            crate::plugin::known_formid_offsets(record_signature, &field.signature, &field.data);
        for offset in offsets {
            if offset + 4 > field.data.len() {
                continue;
            }
            let raw = u32::from_le_bytes([
                field.data[offset],
                field.data[offset + 1],
                field.data[offset + 2],
                field.data[offset + 3],
            ]);
            let remapped = remap_form_id(raw, source_masters, source_plugin, target_index)?;
            if remapped != raw {
                field.data[offset..offset + 4].copy_from_slice(&remapped.to_le_bytes());
            }
        }
    }
    Ok(out)
}

pub fn resolve_profile(
    store: &Store,
    state: &MenuMakerState,
    profile_override: Option<&str>,
) -> Result<String, StudioError> {
    if let Some(profile) = profile_override {
        store.load_profile(profile).map_err(core_error)?;
        return Ok(profile.to_owned());
    }
    if let Some(profile) = state.profile.as_deref()
        && store.load_profile(profile).is_ok()
    {
        return Ok(profile.to_owned());
    }
    let profiles = store.list_profiles().map_err(core_error)?;
    profiles
        .iter()
        .find(|profile| profile.game.eq_ignore_ascii_case("fo4"))
        .map(|profile| profile.name.clone())
        .ok_or_else(|| {
            StudioError::Invalid(
                "MenuMaker needs a Fallout 4 profile (pass --profile <name>)".to_owned(),
            )
        })
}

struct BuiltPlugin {
    bytes: Vec<u8>,
    masters: Vec<String>,
    active_items: usize,
    inactive_items: usize,
    inactive: Vec<String>,
    warnings: Vec<String>,
}

#[allow(clippy::too_many_lines)]
fn build_plugin(
    state: &MenuMakerState,
    catalog: &MenuCatalogReport,
) -> Result<BuiltPlugin, StudioError> {
    use esl_writer::{Game, Group, Plugin, Record};

    let mut warnings = Vec::new();
    let mut active_entries: Vec<(&CustomMenu, &MenuMakerItem, &MenuItemCatalogEntry)> = Vec::new();
    let by_key: HashMap<String, &MenuItemCatalogEntry> = catalog
        .items
        .iter()
        .map(|entry| (entry.key.to_ascii_lowercase(), entry))
        .collect();
    let mut inactive = Vec::new();
    let mut inactive_items = 0usize;
    for menu in &state.menus {
        for item in &menu.items {
            if let Some(entry) = by_key.get(&item.key.to_ascii_lowercase()) {
                active_entries.push((menu, item, *entry));
            } else {
                inactive_items += 1;
                inactive.push(format!(
                    "{} in '{}': source item '{}' is not active in this profile",
                    item.name, menu.name, item.key
                ));
            }
        }
    }

    // ---- master list ----
    let mut name_lookup: HashMap<String, String> = HashMap::new();
    let mut remember = |name: &str| {
        if !name.trim().is_empty() {
            name_lookup
                .entry(name.trim().to_ascii_lowercase())
                .or_insert_with(|| name.trim().to_owned());
        }
    };
    for name in &catalog.plugin_order {
        remember(name);
    }
    for masters in catalog.plugin_masters.values() {
        for master in masters {
            remember(master);
        }
    }
    for entry in &catalog.items {
        remember(&entry.source_plugin);
        for master in &entry.source_masters {
            remember(master);
        }
    }
    if let Some(root) = &catalog.workshop_main {
        remember(&root.source_plugin);
        for master in &root.source_masters {
            remember(master);
        }
    }
    let plugin_lower = state.plugin_name.to_ascii_lowercase();
    let mut required: BTreeSet<String> = BTreeSet::new();
    let mut queue: Vec<String> = Vec::new();
    let add_required = |name: &str, required: &mut BTreeSet<String>, queue: &mut Vec<String>| {
        let lower = name.trim().to_ascii_lowercase();
        if lower.is_empty() || lower == plugin_lower {
            return;
        }
        if required.insert(lower.clone()) {
            queue.push(lower);
        }
    };
    add_required("Fallout4.esm", &mut required, &mut queue);
    for (_, _, entry) in &active_entries {
        add_required(&entry.source_plugin, &mut required, &mut queue);
        for master in &entry.source_masters {
            add_required(master, &mut required, &mut queue);
        }
    }
    if let Some(root) = &catalog.workshop_main {
        for entry in &root.entries {
            if let Some((owner, _)) = entry.split_once(':') {
                add_required(owner, &mut required, &mut queue);
            }
        }
    }
    while let Some(lower) = queue.pop() {
        if let Some(child_masters) = catalog.plugin_masters.get(&lower) {
            for master in child_masters {
                add_required(master, &mut required, &mut queue);
            }
        }
    }
    let order_index: HashMap<String, usize> = catalog
        .plugin_order
        .iter()
        .enumerate()
        .map(|(index, name)| (name.to_ascii_lowercase(), index))
        .collect();
    let mut masters: Vec<String> = required
        .iter()
        .map(|lower| {
            name_lookup
                .get(lower)
                .cloned()
                .unwrap_or_else(|| lower.clone())
        })
        .collect();
    masters.sort_by_key(|name| {
        let lower = name.to_ascii_lowercase();
        let base_rank = if lower == "fallout4.esm" { 0usize } else { 1 };
        (
            base_rank,
            order_index.get(&lower).copied().unwrap_or(usize::MAX),
            lower,
        )
    });
    if masters.len() > 0xFE {
        return Err(StudioError::Invalid(format!(
            "MenuMaker needs {} master plugins; Fallout 4 supports at most 254",
            masters.len()
        )));
    }
    for master in &masters {
        let lower = master.to_ascii_lowercase();
        if modsmith_core::records::is_official_base_plugin(master) {
            continue;
        }
        if !order_index.contains_key(&lower) {
            warnings.push(format!(
                "master '{}' was not found in the active plugin scan; generated plugin may fail to load",
                master
            ));
        }
    }
    let target_index: HashMap<String, usize> = masters
        .iter()
        .enumerate()
        .map(|(index, name)| (name.to_ascii_lowercase(), index))
        .collect();
    let fallout_index = *target_index
        .get("fallout4.esm")
        .ok_or_else(|| StudioError::Invalid("master list has no Fallout4.esm".to_owned()))?;
    let own_index = masters.len() as u32;
    if own_index > 0xFE {
        return Err(StudioError::Invalid(
            "too many master plugins; cannot allocate generated record slot".to_owned(),
        ));
    }
    let mut next_low = 0x800u32;
    let mut allocate = || -> Result<u32, StudioError> {
        if next_low > 0x00FF_FFFF {
            return Err(StudioError::Invalid(
                "generated plugin ran out of record FormIDs".to_owned(),
            ));
        }
        let fid = (own_index << 24) | next_low;
        next_low += 1;
        Ok(fid)
    };

    // ---- records ----
    let mut kywd_records = Vec::new();
    let mut arto_records = Vec::new();
    // Only the WorkshopMenuMain override lives in the FLST group; each custom
    // menu is a top-level recipe-filter KYWD appended directly to it (plus an
    // ARTO preview icon), which avoids the formlist first-keyword display trap
    // in Fallout 4 Next-Gen.
    let mut flst_records = Vec::new();
    let mut cobj_records = Vec::new();
    let mut used_edids: HashSet<String> = HashSet::new();
    used_edids.insert("workshopmenumain".to_owned());
    let mut menu_keyword_fids = Vec::new();

    for menu in &state.menus {
        let filter_fid = allocate()?;
        let arto_fid = allocate()?;
        menu_keyword_fids.push(filter_fid);

        let filter_edid = unique_edid(&menu.editor_id, "", &mut used_edids);
        let mut filter = Record::new(b"KYWD", filter_fid);
        filter = filter.field(b"EDID", zstring(&filter_edid)?);
        filter = filter.field(b"CNAM", [0xFF, 0xFF, 0xFF, 0x00]);
        filter = filter.field(b"TNAM", 9u32.to_le_bytes());
        filter = filter.field(b"FULL", zstring(menu.name.trim())?);
        kywd_records.push(filter);

        // ARTO preview icon shown for this top-level menu tile. Use the first
        // item's model when one is known, otherwise the vanilla generic
        // workshop icon (always present in the base game).
        let icon_model = menu
            .items
            .iter()
            .find_map(|item| by_key.get(&item.key.to_ascii_lowercase()))
            .and_then(|entry| entry.model_path.as_deref())
            .map(|model| {
                let normalized = model.replace('/', "\\");
                let lower = normalized.to_ascii_lowercase();
                if lower.starts_with("meshes\\") {
                    normalized[7..].to_owned()
                } else {
                    normalized
                }
            })
            .filter(|model| !model.is_empty() && model.is_ascii())
            .unwrap_or_else(|| "Interface\\Workshop\\Icon_Resources.nif".to_owned());
        let arto_edid = unique_edid(&format!("{}_Icon", menu.editor_id), "", &mut used_edids);
        let mut arto = Record::new(b"ARTO", arto_fid);
        arto = arto.field(b"EDID", zstring(&arto_edid)?);
        arto = arto.field(b"OBND", [0u8; 12]);
        arto = arto.field(b"KSIZ", 1u32.to_le_bytes());
        arto = arto.field(b"KWDA", filter_fid.to_le_bytes());
        arto = arto.field(b"MODL", zstring(&icon_model)?);
        // Vanilla ARTO records carry the 20-byte default material block.
        let mut default_modt = vec![0u8; 20];
        default_modt[0] = 4;
        arto = arto.field(b"MODT", default_modt);
        arto = arto.field(b"DNAM", 0u32.to_le_bytes());
        arto_records.push(arto);

        let mut item_in_menu = 0usize;
        for item in &menu.items {
            let Some(entry) = by_key.get(&item.key.to_ascii_lowercase()) else {
                continue;
            };
            let mut fields = remap_source_fields(
                "COBJ",
                &entry.raw_fields,
                &entry.source_masters,
                &entry.source_plugin,
                &target_index,
            )?;
            let original_edid = fields
                .iter()
                .find(|field| field.signature == "EDID")
                .and_then(|field| decode_zstring(&field.data))
                .unwrap_or_else(|| format!("MSM_Recipe_{item_in_menu}"));
            let unique = unique_edid(
                &original_edid,
                &format!(
                    "_MSM_{}_{}",
                    menu.id.chars().take(8).collect::<String>(),
                    item_in_menu
                ),
                &mut used_edids,
            );
            if let Some(field) = fields.iter_mut().find(|field| field.signature == "EDID") {
                field.data = zstring(&unique)?;
            } else {
                fields.insert(
                    0,
                    MenuMakerField {
                        signature: "EDID".to_owned(),
                        data: zstring(&unique)?,
                    },
                );
            }
            let fnam_value = filter_fid.to_le_bytes().to_vec();
            let mut replaced_fnam = false;
            for field in &mut fields {
                if field.signature == "FNAM" {
                    field.data.clone_from(&fnam_value);
                    replaced_fnam = true;
                    break;
                }
            }
            if !replaced_fnam {
                fields.push(MenuMakerField {
                    signature: "FNAM".to_owned(),
                    data: fnam_value,
                });
            }
            let fid = allocate()?;
            let mut record = Record::new(b"COBJ", fid);
            for field in &fields {
                let sig: [u8; 4] =
                    field.signature.as_bytes().try_into().map_err(|_| {
                        StudioError::Invalid("invalid subrecord signature".to_owned())
                    })?;
                record = record.field(&sig, &field.data);
            }
            cobj_records.push(record);
            item_in_menu += 1;
        }
    }

    // Override WorkshopMenuMain: preserve the current winning list, append our
    // custom top-level menu keywords.
    let root_def = catalog.workshop_main.as_ref().ok_or_else(|| {
        StudioError::Invalid(
            "WorkshopMenuMain (Fallout4.esm 00106DA2) was not found in active plugins; cannot create a workshop menu".to_owned(),
        )
    })?;
    let mut root = Record::new(b"FLST", ((fallout_index as u32) << 24) | 0x0010_6DA2);
    root = root.field(b"EDID", zstring("WorkshopMenuMain")?);
    root = root.field(b"FULL", zstring("Workshop")?);
    let mut root_lnams: Vec<u32> = Vec::new();
    for entry in &root_def.entries {
        let Some((owner, low)) = entry.split_once(':') else {
            continue;
        };
        let Some(index) = target_index.get(&owner.to_ascii_lowercase()).copied() else {
            warnings.push(format!(
                "skipped existing WorkshopMenuMain entry {} (owner '{}' is not available as a master)",
                entry, owner
            ));
            continue;
        };
        let Ok(low_value) = u32::from_str_radix(low, 16) else {
            continue;
        };
        root_lnams.push(((index as u32) << 24) | (low_value & 0x00FF_FFFF));
    }
    for fid in &menu_keyword_fids {
        if !root_lnams.contains(fid) {
            root_lnams.push(*fid);
        }
    }
    for lnam in &root_lnams {
        root = root.field(b"LNAM", lnam.to_le_bytes());
    }
    flst_records.push(root);

    if !state.menus.is_empty() && state.menus.len() > 64 {
        return Err(StudioError::Invalid(
            "too many custom menus (max 64 per MenuMaker plugin)".to_owned(),
        ));
    }

    let mut plugin = Plugin::new(Game::Fallout4)
        .light(false)
        .master_flag(false)
        .next_object_id(next_low.max(1));
    for master in &masters {
        plugin = plugin.master(master.as_str());
    }
    plugin = plugin
        .author("ModSmith MenuMaker")
        .description("Generated custom Fallout 4 workshop menus");
    let mut groups: BTreeMap<&'static str, Group> = BTreeMap::new();
    let mut flst_group = Group::top(b"FLST");
    for record in flst_records {
        flst_group = flst_group.record(record);
    }
    groups.insert("FLST", flst_group);
    let mut kywd_group = Group::top(b"KYWD");
    for record in kywd_records {
        kywd_group = kywd_group.record(record);
    }
    groups.insert("KYWD", kywd_group);
    let mut cobj_group = Group::top(b"COBJ");
    for record in cobj_records {
        cobj_group = cobj_group.record(record);
    }
    groups.insert("COBJ", cobj_group);
    let mut arto_group = Group::top(b"ARTO");
    for record in arto_records {
        arto_group = arto_group.record(record);
    }
    groups.insert("ARTO", arto_group);
    for group in groups.into_values() {
        plugin = plugin.group(group);
    }
    let bytes = plugin
        .to_bytes()
        .map_err(|error| StudioError::Invalid(format!("MenuMaker plugin write failed: {error}")))?;
    Ok(BuiltPlugin {
        bytes,
        masters,
        active_items: active_entries.len(),
        inactive_items,
        inactive,
        warnings,
    })
}

fn write_plugin_archive(
    store: &Store,
    state: &mut MenuMakerState,
    bytes: &[u8],
) -> Result<(String, String), StudioError> {
    let existing_mod_id = state
        .mod_id
        .as_deref()
        .filter(|id| store.load_mod(id).is_ok())
        .map(str::to_owned);
    if let Some(mod_id) = existing_mod_id {
        let record = store
            .write_mod_file(&mod_id, &state.plugin_name, bytes)
            .map_err(core_error)?;
        let record = store
            .set_category(&record.id, Some("OVERWRITE"))
            .map_err(core_error)?;
        let path = store
            .mod_content_path(&record.id, &state.plugin_name)
            .display()
            .to_string();
        return Ok((record.id, path));
    }
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or(0);
    let tmp = store
        .tmp_dir()
        .join(format!("menumaker-{}-{stamp}.zip", std::process::id()));
    let result = (|| -> Result<String, StudioError> {
        if let Some(parent) = tmp.parent() {
            std::fs::create_dir_all(parent)?;
        }
        {
            let file = std::fs::File::create(&tmp)?;
            let mut writer = zip::ZipWriter::new(file);
            let options = zip::write::SimpleFileOptions::default()
                .compression_method(zip::CompressionMethod::Deflated);
            writer
                .start_file(format!("Data/{}", state.plugin_name), options)
                .map_err(|error| StudioError::Io(format!("zip entry error: {error}")))?;
            writer.write_all(bytes)?;
            writer
                .finish()
                .map_err(|error| StudioError::Io(format!("zip finish error: {error}")))?;
        }
        let outcome = store
            .add_archive(&tmp, Some(&state.mod_name))
            .map_err(core_error)?;
        let record = store
            .set_category(&outcome.record.id, Some("OVERWRITE"))
            .map_err(core_error)?;
        Ok(record.id)
    })();
    let _ = std::fs::remove_file(&tmp);
    let mod_id = result?;
    let path = store
        .mod_content_path(&mod_id, &state.plugin_name)
        .display()
        .to_string();
    Ok((mod_id, path))
}

/// Rebuild the generated MenuMaker plugin from the persisted custom menus.
/// Orphan items whose source mod was removed are pruned and reported. Inactive
/// items (source plugin not active in the chosen profile) are temporarily left
/// out of the generated plugin but stay configured for when the source mod is
/// re-enabled.
pub fn rebuild_menu_plugin(
    store: &Store,
    profile_override: Option<&str>,
    enable_in_profile: bool,
) -> Result<MenuBuildReport, StudioError> {
    let state_before = menus::load_state(store).map_err(core_error)?;
    let profile = resolve_profile(store, &state_before, profile_override)?;
    let catalog = menus::catalog_for_profile(store, &profile).map_err(core_error)?;
    rebuild_menu_plugin_with_catalog(store, Some(&profile), enable_in_profile, &catalog)
}

/// Like [`rebuild_menu_plugin`], but reuse an already-scanned catalog (for
/// interactive GUI actions where rescanning every plugin would stall).
pub fn rebuild_menu_plugin_with_catalog(
    store: &Store,
    profile_override: Option<&str>,
    enable_in_profile: bool,
    catalog: &MenuCatalogReport,
) -> Result<MenuBuildReport, StudioError> {
    let state_before = menus::load_state(store).map_err(core_error)?;
    let profile = resolve_profile(store, &state_before, profile_override)?;
    let prune = menus::prune_orphans(store, &profile, catalog).map_err(core_error)?;
    let mut state = menus::load_state(store).map_err(core_error)?;
    state.profile = Some(profile.clone());
    let built = build_plugin(&state, catalog)?;

    let existing_ok = state
        .mod_id
        .as_deref()
        .and_then(|id| store.load_mod(id).ok())
        .is_some();
    let (mod_id, plugin_path) = write_plugin_archive(store, &mut state, &built.bytes)?;
    state.mod_id = Some(mod_id.clone());
    state.plugin_dirty = false;
    if enable_in_profile {
        store
            .enable_mod_last(&profile, &mod_id)
            .map_err(core_error)?;
        state.enabled_in_profile = Some(profile.clone());
    }
    menus::save_state(store, &state).map_err(core_error)?;

    let mut warnings = catalog.warnings.clone();
    warnings.extend(built.warnings);
    let mut inactive = prune.inactive_items;
    inactive.extend(built.inactive);
    Ok(MenuBuildReport {
        mod_id: Some(mod_id),
        mod_name: state.mod_name.clone(),
        plugin_name: state.plugin_name.clone(),
        plugin_path: Some(plugin_path),
        profile,
        menus: state.menus.len(),
        active_items: built.active_items,
        inactive_items: built.inactive_items,
        pruned_orphans: prune.removed_items,
        inactive,
        masters: built.masters,
        bytes: built.bytes.len(),
        rebuilt: existing_ok,
        enabled_in: state.enabled_in_profile.clone(),
        warnings,
    })
}

/// Build plugin bytes without touching the store (tests / dry-run helpers).
pub fn build_menu_plugin_bytes(
    state: &MenuMakerState,
    catalog: &MenuCatalogReport,
) -> Result<(Vec<u8>, Vec<String>, usize, usize), StudioError> {
    let built = build_plugin(state, catalog)?;
    Ok((
        built.bytes,
        built.masters,
        built.active_items,
        built.inactive_items,
    ))
}

/// Remove the generated menu plugin mod if it is no longer referenced and can
/// be safely removed from the store. Returns whether it was removed.
pub fn remove_generated_mod_if_unused(
    store: &Store,
    state: &mut MenuMakerState,
) -> Result<bool, StudioError> {
    if !state.menus.is_empty() {
        return Ok(false);
    }
    let Some(mod_id) = state.mod_id.clone() else {
        return Ok(false);
    };
    if store.load_mod(&mod_id).is_err() {
        state.mod_id = None;
        menus::save_state(store, state).map_err(core_error)?;
        return Ok(false);
    }
    for profile in store.list_profiles().map_err(core_error)? {
        if profile.mods.iter().any(|id| id == &mod_id) {
            return Ok(false);
        }
    }
    for manifest in modsmith_core::deploy::list_manifests(store).map_err(core_error)? {
        if manifest.entries.iter().any(|entry| entry.mod_id == mod_id) {
            return Ok(false);
        }
    }
    store.remove_mod(&mod_id).map_err(core_error)?;
    state.mod_id = None;
    state.enabled_in_profile = None;
    menus::save_state(store, state).map_err(core_error)?;
    Ok(true)
}

/// Helper: add one catalog item to a custom menu in state and save. Returns
/// true when the item was newly added (false when already present).
pub fn add_item_to_menu(
    store: &Store,
    menu_reference: &str,
    entry: &MenuItemCatalogEntry,
) -> Result<bool, StudioError> {
    let mut state = menus::load_state(store).map_err(core_error)?;
    let Some(index) = state.menu_index_by_ref(menu_reference) else {
        return Err(StudioError::Invalid(format!(
            "custom menu '{menu_reference}' not found"
        )));
    };
    let menu = &mut state.menus[index];
    if menu
        .items
        .iter()
        .any(|item| item.key.eq_ignore_ascii_case(&entry.key))
    {
        return Ok(false);
    }
    menu.items.push(entry.into_item());
    state.plugin_dirty = true;
    menus::save_state(store, &state).map_err(core_error)?;
    Ok(true)
}

/// Helper: remove one item from a custom menu (by catalog key/editor ID/name).
pub fn remove_item_from_menu(
    store: &Store,
    menu_reference: &str,
    item_reference: &str,
) -> Result<Option<MenuMakerItem>, StudioError> {
    let mut state = menus::load_state(store).map_err(core_error)?;
    let Some(index) = state.menu_index_by_ref(menu_reference) else {
        return Err(StudioError::Invalid(format!(
            "custom menu '{menu_reference}' not found"
        )));
    };
    let menu = &mut state.menus[index];
    let trimmed = item_reference.trim();
    let lower = trimmed.to_ascii_lowercase();
    let Some(position) = menu.items.iter().position(|item| {
        item.key.eq_ignore_ascii_case(&lower)
            || item
                .editor_id
                .as_deref()
                .is_some_and(|edid| edid.eq_ignore_ascii_case(trimmed))
            || item.name.eq_ignore_ascii_case(trimmed)
    }) else {
        return Ok(None);
    };
    let removed = menu.items.remove(position);
    state.plugin_dirty = true;
    menus::save_state(store, &state).map_err(core_error)?;
    Ok(Some(removed))
}

/// Delete a custom menu from state. Returns the removed menu.
pub fn delete_menu(store: &Store, menu_reference: &str) -> Result<CustomMenu, StudioError> {
    let mut state = menus::load_state(store).map_err(core_error)?;
    let Some(index) = state.menu_index_by_ref(menu_reference) else {
        return Err(StudioError::Invalid(format!(
            "custom menu '{menu_reference}' not found"
        )));
    };
    let removed = state.menus.remove(index);
    state.plugin_dirty = true;
    menus::save_state(store, &state).map_err(core_error)?;
    Ok(removed)
}

pub fn create_menu_and_rebuild(
    store: &Store,
    name: &str,
    profile_override: Option<&str>,
    enable_in_profile: bool,
) -> Result<(CustomMenu, MenuBuildReport), StudioError> {
    let mut state = menus::load_state(store).map_err(core_error)?;
    let menu = menus::create_menu(store, &mut state, name).map_err(core_error)?;
    let report = rebuild_menu_plugin(store, profile_override, enable_in_profile)?;
    Ok((menu, report))
}

/// Ensure a stale generated plugin is rebuilt if state is dirty or missing.
pub fn ensure_menu_plugin_current(
    store: &Store,
    profile_override: Option<&str>,
) -> Result<Option<MenuBuildReport>, StudioError> {
    let state = menus::load_state(store).map_err(core_error)?;
    if state.menus.is_empty() && state.mod_id.is_none() {
        return Ok(None);
    }
    let mod_missing = state
        .mod_id
        .as_deref()
        .is_none_or(|id| store.load_mod(id).is_err());
    if state.plugin_dirty || mod_missing {
        return rebuild_menu_plugin(store, profile_override, false).map(Some);
    }
    Ok(None)
}

pub fn preview_asset_resolver(
    store: &Store,
    profile_name: &str,
) -> Result<std::sync::Arc<crate::assets::LazyAssetResolver>, StudioError> {
    let profile = store.load_profile(profile_name).map_err(core_error)?;
    if !profile.game.eq_ignore_ascii_case("fo4") {
        return Err(StudioError::Invalid(
            "MenuMaker previews require a Fallout 4 profile".to_owned(),
        ));
    }
    let mut dirs: Vec<PathBuf> = Vec::new();
    let mut mod_ba2_paths: Vec<PathBuf> = Vec::new();
    let mut mod_ba2_names: HashSet<String> = HashSet::new();
    let ordered = modsmith_core::loadorder::sort_mod_ids(&profile.mods, |id| {
        store.load_mod(id).ok().and_then(|record| record.category)
    });
    // Loose files: later enabled mods first, then game Data.
    for mod_id in ordered.into_iter().rev() {
        let Ok(record) = store.load_mod(&mod_id) else {
            continue;
        };
        if record
            .game
            .as_deref()
            .is_some_and(|game| !game.eq_ignore_ascii_case("fo4"))
        {
            continue;
        }
        let root = store.mod_root(&mod_id);
        let mut mod_ba2 = Vec::new();
        for candidate in [root.clone(), root.join("Data")] {
            if let Ok(entries) = std::fs::read_dir(&candidate) {
                for entry in entries.flatten() {
                    let path = entry.path();
                    if path.is_file()
                        && path
                            .extension()
                            .and_then(|ext| ext.to_str())
                            .is_some_and(|ext| ext.eq_ignore_ascii_case("ba2"))
                    {
                        mod_ba2.push(path);
                    }
                }
            }
        }
        mod_ba2.sort();
        for path in mod_ba2 {
            let Some(name) = path
                .file_name()
                .and_then(|name| name.to_str())
                .map(str::to_ascii_lowercase)
            else {
                continue;
            };
            if mod_ba2_names.insert(name) {
                mod_ba2_paths.push(path);
            }
        }
        dirs.push(root);
    }
    let mut base_ba2_paths: Vec<PathBuf> = Vec::new();
    if let Ok(Some(install)) = modsmith_core::games::detect_fo4(None) {
        let data = PathBuf::from(install.data_dir);
        dirs.push(data.clone());
        let mut data_ba2 = Vec::new();
        if let Ok(entries) = std::fs::read_dir(&data) {
            for entry in entries.flatten() {
                let path = entry.path();
                if path.is_file()
                    && path
                        .extension()
                        .and_then(|ext| ext.to_str())
                        .is_some_and(|ext| ext.eq_ignore_ascii_case("ba2"))
                {
                    data_ba2.push(path);
                }
            }
        }
        data_ba2.sort();
        for path in data_ba2 {
            let Some(name) = path
                .file_name()
                .and_then(|name| name.to_str())
                .map(str::to_ascii_lowercase)
            else {
                continue;
            };
            // Archives from active store mods are already in mod_ba2_paths;
            // Data-only archives are base game/DLC/CC content. Searching the
            // base archives first keeps MenuMaker previews responsive while
            // active mod BA2s still cover custom assets after them.
            if !mod_ba2_names.contains(&name) {
                base_ba2_paths.push(path);
            }
        }
    }
    let mut ba2_paths = base_ba2_paths;
    ba2_paths.extend(mod_ba2_paths);
    Ok(std::sync::Arc::new(crate::assets::LazyAssetResolver::new(
        dirs, ba2_paths,
    )))
}

fn read_preview_asset(
    resolver: &crate::assets::LazyAssetResolver,
    rel: &str,
) -> Result<Option<Vec<u8>>, StudioError> {
    if let Some(bytes) = resolver.read(rel)? {
        return Ok(Some(bytes));
    }
    let normalized = rel.replace('\\', "/");
    for prefix in ["meshes/", "textures/"] {
        if normalized
            .get(..prefix.len())
            .is_some_and(|head| head.eq_ignore_ascii_case(prefix))
            && let Some(bytes) = resolver.read(&normalized[prefix.len()..])?
        {
            return Ok(Some(bytes));
        }
    }
    Ok(None)
}

fn preview_texture_candidates(
    material_diffuse: Option<String>,
    embedded_paths: &[String],
) -> Vec<String> {
    let mut out = Vec::new();
    let mut push = |path: String| {
        let lower = path.to_ascii_lowercase();
        if lower.ends_with(".dds")
            && !out
                .iter()
                .any(|existing: &String| existing.to_ascii_lowercase() == lower)
        {
            out.push(path);
        }
    };
    if let Some(diffuse) = material_diffuse
        && let Some(normalized) = crate::materials::normalize_texture_path(&diffuse)
    {
        push(normalized);
    }
    let embedded: Vec<String> = embedded_paths
        .iter()
        .filter_map(|path| crate::materials::normalize_texture_path(path))
        .collect();
    for path in &embedded {
        if path.to_ascii_lowercase().ends_with("_d.dds") {
            push(path.clone());
        }
    }
    for path in &embedded {
        let lower = path.to_ascii_lowercase();
        if !lower.ends_with("_n.dds") && !lower.ends_with("_s.dds") {
            push(path.clone());
        }
    }
    out
}

fn material_diffuse_for_shape(
    nif: &crate::nif::NifFile,
    shape_index: u32,
    resolver: &crate::assets::LazyAssetResolver,
) -> Option<String> {
    let material = nif.shape_material(shape_index).ok()?;
    let material_rel = crate::materials::normalize_material_data_path(&material)?;
    let bytes = read_preview_asset(resolver, &material_rel).ok().flatten()?;
    let format_hint = material_rel
        .rsplit('.')
        .next()
        .unwrap_or("bgsm")
        .to_ascii_lowercase();
    crate::materials::diffuse_texture_from_material_bytes(&bytes, &format_hint)
}

/// Resolved MenuMaker preview model plus per-shape diffuse texture.
pub struct MenuPreviewModel {
    pub rel: String,
    pub meshes: Vec<crate::render::TexturedMesh>,
}

/// Load the NIF model and diffuse textures for an item from loose profile
/// files and BA2 archives. The NIF bytes are written to a short-lived temp file
/// because the NIF C shim loads from disk; texture bytes are decoded directly.
pub fn load_item_preview_model(
    store: &Store,
    profile_name: &str,
    model_path: &str,
) -> Result<Option<MenuPreviewModel>, StudioError> {
    let resolver = preview_asset_resolver(store, profile_name)?;
    load_item_preview_model_with_resolver(store, &resolver, model_path)
}

/// Like [`load_item_preview_model`], reusing a caller-owned resolver. GUI
/// MenuMaker previews keep one resolver per profile so BA2 indexes are opened
/// once across selections.
pub fn load_item_preview_model_with_resolver(
    store: &Store,
    resolver: &crate::assets::LazyAssetResolver,
    model_path: &str,
) -> Result<Option<MenuPreviewModel>, StudioError> {
    let rel = normalize_preview_model_rel(model_path);
    let mut texture_cache = HashMap::new();
    let Some(meshes) =
        load_textured_meshes_from_path(store, resolver, &rel, &mut texture_cache)?
    else {
        return Ok(None);
    };
    if meshes.is_empty() {
        Ok(None)
    } else {
        Ok(Some(MenuPreviewModel { rel, meshes }))
    }
}

fn normalize_preview_model_rel(model_path: &str) -> String {
    let normalized = model_path
        .replace('\\', "/")
        .trim_start_matches('/')
        .to_owned();
    if normalized
        .get(..7)
        .is_some_and(|head| head.eq_ignore_ascii_case("meshes/"))
    {
        normalized
    } else {
        format!("meshes/{normalized}")
    }
}

fn load_textured_meshes_from_path(
    store: &Store,
    resolver: &crate::assets::LazyAssetResolver,
    rel: &str,
    texture_cache: &mut HashMap<String, Option<std::sync::Arc<crate::render::TextureImage>>>,
) -> Result<Option<Vec<crate::render::TexturedMesh>>, StudioError> {
    let Some(bytes) = read_preview_asset(resolver, rel)? else {
        return Ok(None);
    };
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or(0);
    let tmp_dir = store
        .tmp_dir()
        .join(format!("menu-preview-{}-{stamp}", std::process::id()));
    std::fs::create_dir_all(&tmp_dir)?;
    let tmp = tmp_dir.join("preview.nif");
    let result = (|| -> Result<Vec<crate::render::TexturedMesh>, StudioError> {
        std::fs::write(&tmp, &bytes)?;
        let nif = crate::nif::NifFile::open(&tmp)?;
        let mut meshes = Vec::new();
        for index in 0..nif.shape_count() {
            let Ok(mesh) = nif.shape_mesh(index) else {
                continue;
            };
            if mesh.indices.is_empty() {
                continue;
            }
            let material_diffuse = material_diffuse_for_shape(&nif, index, resolver);
            let embedded = nif.shape_texture_paths(index).unwrap_or_default();
            let mut texture = None;
            for texture_rel in preview_texture_candidates(material_diffuse, &embedded) {
                let key = texture_rel.to_ascii_lowercase();
                if let Some(cached) = texture_cache.get(&key).cloned() {
                    if cached.is_some() {
                        texture = cached;
                        break;
                    }
                    continue;
                }
                let loaded = match read_preview_asset(resolver, &texture_rel) {
                    Ok(Some(bytes)) => crate::dds::decode_dds(&bytes).ok().map(|(width, height, rgba)| {
                        std::sync::Arc::new(crate::render::TextureImage { width, height, rgba })
                    }),
                    _ => None,
                };
                let found = loaded.is_some();
                texture_cache.insert(key, loaded.clone());
                if found {
                    texture = loaded;
                    break;
                }
            }
            meshes.push(crate::render::TexturedMesh { mesh, texture });
        }
        Ok(meshes)
    })();
    let _ = std::fs::remove_dir_all(&tmp_dir);
    Ok(Some(result?))
}

fn rotate_euler(point: [f32; 3], rotation: [f32; 3]) -> [f32; 3] {
    let [rx, ry, rz] = rotation;
    let (sx, cx) = rx.sin_cos();
    let (sy, cy) = ry.sin_cos();
    let (sz, cz) = rz.sin_cos();
    let [x, y, z] = point;
    // Rotate around X, then Y, then Z (Creation Kit Z-up Euler angles).
    let y1 = y * cx - z * sx;
    let z1 = y * sx + z * cx;
    let x2 = x * cy + z1 * sy;
    let z2 = -x * sy + z1 * cy;
    let x3 = x2 * cz - y1 * sz;
    let y3 = x2 * sz + y1 * cz;
    [x3, y3, z2]
}

fn apply_scol_transform(mesh: &mut crate::nif::Mesh, part: &menus::MenuPreviewPart) {
    let scale = if part.scale.is_finite() && part.scale > 0.0 {
        part.scale
    } else {
        1.0
    };
    for position in &mut mesh.positions {
        let scaled = [position[0] * scale, position[1] * scale, position[2] * scale];
        let rotated = rotate_euler(scaled, part.rotation);
        *position = [
            rotated[0] + part.position[0],
            rotated[1] + part.position[1],
            rotated[2] + part.position[2],
        ];
    }
    for normal in &mut mesh.normals {
        let rotated = rotate_euler(*normal, part.rotation);
        let length = (rotated[0] * rotated[0]
            + rotated[1] * rotated[1]
            + rotated[2] * rotated[2])
            .sqrt();
        *normal = if length > 1e-6 {
            [rotated[0] / length, rotated[1] / length, rotated[2] / length]
        } else {
            [0.0, 1.0, 0.0]
        };
    }
}

/// Load a catalog entry preview: the created object's own model when its NIF
/// exists, otherwise (for Static Collections whose generated NIF was not
/// packed) render the SCOL member meshes at their recorded transforms.
pub fn load_item_catalog_preview_with_resolver(
    store: &Store,
    resolver: &crate::assets::LazyAssetResolver,
    entry: &MenuItemCatalogEntry,
) -> Result<Option<MenuPreviewModel>, StudioError> {
    let mut texture_cache = HashMap::new();
    if let Some(model_path) = entry.model_path.as_deref() {
        let rel = normalize_preview_model_rel(model_path);
        if let Some(meshes) =
            load_textured_meshes_from_path(store, resolver, &rel, &mut texture_cache)?
            && !meshes.is_empty()
        {
            return Ok(Some(MenuPreviewModel { rel, meshes }));
        }
    }
    if entry.preview_parts.is_empty() {
        return Ok(None);
    }
    let mut combined = Vec::new();
    let mut loaded_parts = 0usize;
    for part in &entry.preview_parts {
        let rel = normalize_preview_model_rel(&part.model_path);
        if let Ok(Some(mut meshes)) =
            load_textured_meshes_from_path(store, resolver, &rel, &mut texture_cache)
        {
            for textured in &mut meshes {
                apply_scol_transform(&mut textured.mesh, part);
            }
            if !meshes.is_empty() {
                loaded_parts += 1;
                combined.extend(meshes);
            }
        }
    }
    if combined.is_empty() {
        Ok(None)
    } else {
        Ok(Some(MenuPreviewModel {
            rel: format!("{} SCOL part(s)", loaded_parts),
            meshes: combined,
        }))
    }
}

pub fn load_item_catalog_preview(
    store: &Store,
    profile_name: &str,
    entry: &MenuItemCatalogEntry,
) -> Result<Option<MenuPreviewModel>, StudioError> {
    let resolver = preview_asset_resolver(store, profile_name)?;
    load_item_catalog_preview_with_resolver(store, &resolver, entry)
}

#[cfg(test)]
mod tests {
    use super::*;
    use modsmith_core::store::Store;
    use std::path::Path;

    fn push_sub(build: &mut Vec<u8>, sig: &[u8; 4], data: &[u8]) {
        build.extend_from_slice(sig);
        build.extend_from_slice(&(data.len() as u16).to_le_bytes());
        build.extend_from_slice(data);
    }

    fn zstr(text: &str) -> Vec<u8> {
        let mut bytes = text.as_bytes().to_vec();
        bytes.push(0);
        bytes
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

    type TestRecord<'a> = (&'a [u8; 4], u32, Vec<(&'a [u8; 4], Vec<u8>)>);

    fn make_plugin(extra_flag: bool, records: &[TestRecord<'_>]) -> Vec<u8> {
        let mut header = Vec::new();
        push_sub(&mut header, b"HEDR", &[0u8; 12]);
        push_sub(&mut header, b"MAST", &zstr("Fallout4.esm"));
        let mut bytes = Vec::new();
        bytes.extend_from_slice(b"TES4");
        bytes.extend_from_slice(&(header.len() as u32).to_le_bytes());
        let flags = if extra_flag { 0x1u32 } else { 0u32 };
        bytes.extend_from_slice(&flags.to_le_bytes());
        bytes.extend_from_slice(&[0u8; 12]);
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

    fn catalog_fixture(dir: &Path) -> MenuCatalogReport {
        let base = make_plugin(
            true,
            &[
                (
                    b"KYWD",
                    0x0000_1001,
                    vec![(b"EDID", zstr("WorkshopWorkbenchTypeFurniture"))],
                ),
                (
                    b"KYWD",
                    0x0000_1002,
                    vec![(b"EDID", zstr("WorkshopRecipeFilterChairs"))],
                ),
                (
                    b"FLST",
                    0x0000_2001,
                    vec![
                        (b"EDID", zstr("WorkshopMenu01Furniture")),
                        (b"LNAM", 0x0000_1002u32.to_le_bytes().to_vec()),
                    ],
                ),
                (
                    b"FLST",
                    0x0010_6DA2,
                    vec![
                        (b"EDID", zstr("WorkshopMenuMain")),
                        (b"LNAM", 0x0000_2001u32.to_le_bytes().to_vec()),
                    ],
                ),
                (
                    b"STAT",
                    0x0000_3001,
                    vec![
                        (b"EDID", zstr("ChairNice")),
                        (b"FULL", zstr("Nice Chair")),
                        (b"MODL", zstr("Furniture\\Chairs\\Nice.nif")),
                    ],
                ),
                (
                    b"COBJ",
                    0x0000_4001,
                    vec![
                        (b"EDID", zstr("workshop_co_NiceChair")),
                        (b"CNAM", 0x0000_3001u32.to_le_bytes().to_vec()),
                        (b"BNAM", 0x0000_1001u32.to_le_bytes().to_vec()),
                        (b"FNAM", 0x0000_1002u32.to_le_bytes().to_vec()),
                    ],
                ),
            ],
        );
        let path = dir.join("Fallout4.esm");
        std::fs::write(&path, base).unwrap();
        let plugins = vec![menus::CatalogPlugin {
            name: "Fallout4.esm".to_owned(),
            path,
            source_mod_id: String::new(),
            source_mod_name: "Fallout 4".to_owned(),
            is_base: true,
        }];
        menus::catalog_from_plugins(&plugins, None).unwrap()
    }

    #[test]
    fn builds_menu_plugin_with_top_level_keyword_and_icon() {
        let dir = tempfile::tempdir().unwrap();
        let catalog = catalog_fixture(dir.path());
        let mut state = MenuMakerState::default();
        state.menus.push(CustomMenu {
            id: "abc12345".to_owned(),
            name: "My Chairs".to_owned(),
            editor_id: "ModSmithMenu_My_Chairs".to_owned(),
            created_at: 0,
            items: vec![catalog.items[0].into_item()],
        });
        let (bytes, masters, active, inactive) = build_menu_plugin_bytes(&state, &catalog).unwrap();
        assert_eq!(masters, vec!["Fallout4.esm".to_owned()]);
        assert_eq!(active, 1);
        assert_eq!(inactive, 0);
        let out = dir.path().join("MenuMaker.esp");
        std::fs::write(&out, &bytes).unwrap();
        let records = modsmith_core::records::read_plugin_records(&out).unwrap();
        let signatures: HashMap<String, usize> =
            records.iter().fold(HashMap::new(), |mut acc, (_, rec)| {
                *acc.entry(rec.signature.clone()).or_insert(0) += 1;
                acc
            });
        assert_eq!(signatures.get("FLST"), Some(&1));
        assert_eq!(signatures.get("KYWD"), Some(&1));
        assert_eq!(signatures.get("ARTO"), Some(&1));
        assert_eq!(signatures.get("COBJ"), Some(&1));
        let root = records
            .iter()
            .find(|(_, rec)| rec.signature == "FLST" && rec.raw_form_id == 0x0010_6DA2)
            .map(|(_, rec)| rec)
            .unwrap();
        let lnam_fids: Vec<u32> = root
            .fields
            .iter()
            .filter(|field| field.signature == "LNAM")
            .map(|field| u32::from_le_bytes(field.data[..4].try_into().unwrap()))
            .collect();
        assert_eq!(lnam_fids, vec![0x0000_2001, 0x0100_0800]);
        let keyword = records
            .iter()
            .find(|(_, rec)| rec.signature == "KYWD")
            .map(|(_, rec)| rec)
            .unwrap();
        assert_eq!(keyword.raw_form_id, lnam_fids[1]);
        let keyword_edid = keyword
            .fields
            .iter()
            .find(|field| field.signature == "EDID")
            .map(|field| {
                String::from_utf8_lossy(&field.data)
                    .trim_end_matches('\0')
                    .to_owned()
            })
            .unwrap();
        assert_eq!(keyword_edid, "ModSmithMenu_My_Chairs");
        let arto = records
            .iter()
            .find(|(_, rec)| rec.signature == "ARTO")
            .map(|(_, rec)| rec)
            .unwrap();
        let kwda = arto
            .fields
            .iter()
            .find(|field| field.signature == "KWDA")
            .unwrap();
        assert_eq!(
            u32::from_le_bytes(kwda.data[..4].try_into().unwrap()),
            keyword.raw_form_id
        );
        let modl = arto
            .fields
            .iter()
            .find(|field| field.signature == "MODL")
            .unwrap();
        assert_eq!(modl.data, zstr("Furniture\\Chairs\\Nice.nif"));
        let cobj = records
            .iter()
            .find(|(_, rec)| rec.signature == "COBJ")
            .map(|(_, rec)| rec)
            .unwrap();
        let fnam = cobj
            .fields
            .iter()
            .find(|field| field.signature == "FNAM")
            .unwrap();
        assert_eq!(
            u32::from_le_bytes(fnam.data[..4].try_into().unwrap()),
            keyword.raw_form_id
        );
    }

    #[test]
    fn builds_multiple_custom_menus_as_direct_root_keywords() {
        let dir = tempfile::tempdir().unwrap();
        let catalog = catalog_fixture(dir.path());
        let mut state = MenuMakerState::default();
        state.menus.push(CustomMenu {
            id: "aaa11111".to_owned(),
            name: "My Chairs".to_owned(),
            editor_id: "ModSmithMenu_My_Chairs".to_owned(),
            created_at: 0,
            items: vec![catalog.items[0].into_item()],
        });
        state.menus.push(CustomMenu {
            id: "bbb22222".to_owned(),
            name: "Empty Menu".to_owned(),
            editor_id: "ModSmithMenu_Empty_Menu".to_owned(),
            created_at: 0,
            items: Vec::new(),
        });
        let (bytes, _masters, active, inactive) = build_menu_plugin_bytes(&state, &catalog).unwrap();
        assert_eq!(active, 1);
        assert_eq!(inactive, 0);
        let out = dir.path().join("MenuMaker.esp");
        std::fs::write(&out, &bytes).unwrap();
        let records = modsmith_core::records::read_plugin_records(&out).unwrap();
        let root = records
            .iter()
            .find(|(_, rec)| rec.signature == "FLST" && rec.raw_form_id == 0x0010_6DA2)
            .map(|(_, rec)| rec)
            .unwrap();
        let lnam_fids: Vec<u32> = root
            .fields
            .iter()
            .filter(|field| field.signature == "LNAM")
            .map(|field| u32::from_le_bytes(field.data[..4].try_into().unwrap()))
            .collect();
        assert_eq!(lnam_fids.len(), 3);
        assert_eq!(lnam_fids[0], 0x0000_2001);
        let keyword_fids: BTreeSet<u32> = records
            .iter()
            .filter(|(_, rec)| rec.signature == "KYWD")
            .map(|(_, rec)| rec.raw_form_id)
            .collect();
        assert_eq!(keyword_fids.len(), 2);
        assert_eq!(
            lnam_fids[1..].iter().copied().collect::<BTreeSet<_>>(),
            keyword_fids
        );
        let fallback = zstr("Interface\\Workshop\\Icon_Resources.nif");
        let mut fallback_icons = 0usize;
        for (_, arto) in records.iter().filter(|(_, rec)| rec.signature == "ARTO") {
            let kwda = arto
                .fields
                .iter()
                .find(|field| field.signature == "KWDA")
                .unwrap();
            let target = u32::from_le_bytes(kwda.data[..4].try_into().unwrap());
            assert!(keyword_fids.contains(&target));
            let modl = arto
                .fields
                .iter()
                .find(|field| field.signature == "MODL")
                .unwrap();
            if modl.data == fallback {
                fallback_icons += 1;
            }
        }
        assert_eq!(fallback_icons, 1);
        assert_eq!(
            records
                .iter()
                .filter(|(_, rec)| rec.signature == "ARTO")
                .count(),
            2
        );
        assert_eq!(
            records
                .iter()
                .filter(|(_, rec)| rec.signature == "COBJ")
                .count(),
            1
        );
    }

    #[test]
    fn preview_texture_candidates_prefer_material_diffuse_and_d_maps() {
        let candidates = preview_texture_candidates(
            Some("Textures\\Armor\\Coat_d.dds".to_owned()),
            &[
                "Textures\\Armor\\Coat_n.dds".to_owned(),
                "Textures\\Armor\\Coat_s.dds".to_owned(),
                "Textures\\Armor\\Extra_d.dds".to_owned(),
                "Textures\\Armor\\Coat_d.dds".to_owned(),
            ],
        );
        assert_eq!(candidates[0], "Textures/Armor/Coat_d.dds");
        assert_eq!(candidates[1], "Textures/Armor/Extra_d.dds");
        assert!(!candidates.iter().any(|path| path.ends_with("_n.dds")));
        let material = crate::materials::diffuse_texture_from_material_bytes(
            br#"{"sDiffuseTexture":"Textures\\Armor\\Coat_d.dds"}"#,
            "bgsm",
        );
        assert_eq!(material.as_deref(), Some("Textures/Armor/Coat_d.dds"));
    }

    #[test]
    fn rebuild_creates_store_mod_and_prunes_removed_source() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path().join("store")).unwrap();
        // Build a synthetic store mod containing a plugin with a workshop COBJ.
        let mod_plugin = make_plugin(
            true,
            &[
                (
                    b"STAT",
                    0x0100_0800,
                    vec![
                        (b"EDID", zstr("ModChair")),
                        (b"FULL", zstr("Mod Chair")),
                        (b"MODL", zstr("Furniture\\ModChair.nif")),
                    ],
                ),
                (
                    b"COBJ",
                    0x0100_0801,
                    vec![
                        (b"EDID", zstr("workshop_co_ModChair")),
                        (b"CNAM", 0x0100_0800u32.to_le_bytes().to_vec()),
                        (b"BNAM", 0x0000_1001u32.to_le_bytes().to_vec()),
                        (b"FNAM", 0x0000_1002u32.to_le_bytes().to_vec()),
                    ],
                ),
            ],
        );
        let zip_path = dir.path().join("mod.zip");
        {
            let file = std::fs::File::create(&zip_path).unwrap();
            let mut writer = zip::ZipWriter::new(file);
            let options = zip::write::SimpleFileOptions::default();
            writer.start_file("Data/MyMenuMod.esp", options).unwrap();
            writer.write_all(&mod_plugin).unwrap();
            writer.finish().unwrap();
        }
        let outcome = store.add_archive(&zip_path, Some("My Menu Mod")).unwrap();
        let source_mod = outcome.record.id.clone();
        let profile = store.create_profile("main", "fo4").unwrap();
        store.enable_mod(&profile.name, &source_mod).unwrap();

        // We cannot rely on a real game install in unit tests; build catalog
        // manually from a base fixture plus the store mod's plugin path.
        let mut base = catalog_fixture(dir.path());
        let mod_plugin_path = store.mod_content_path(&source_mod, "MyMenuMod.esp");
        let source_plugins = vec![
            menus::CatalogPlugin {
                name: "Fallout4.esm".to_owned(),
                path: dir.path().join("Fallout4.esm"),
                source_mod_id: String::new(),
                source_mod_name: "Fallout 4".to_owned(),
                is_base: true,
            },
            menus::CatalogPlugin {
                name: "MyMenuMod.esp".to_owned(),
                path: mod_plugin_path,
                source_mod_id: source_mod.clone(),
                source_mod_name: "My Menu Mod".to_owned(),
                is_base: false,
            },
        ];
        // Note: the synthetic mod plugin declares only Fallout4.esm as master;
        // its own records use master index 1 for its own forms (valid TES4).
        let full = menus::catalog_from_plugins(&source_plugins, None).unwrap();
        base.workshop_main = full.workshop_main.clone();
        base.items.extend(
            full.items
                .into_iter()
                .filter(|item| item.source_mod_id == source_mod),
        );
        let mut state = MenuMakerState {
            profile: Some("main".to_owned()),
            ..Default::default()
        };
        let menu = menus::create_menu(&store, &mut state, "Mod Chairs").unwrap();
        let mod_item = base
            .items
            .iter()
            .find(|item| item.source_mod_id == source_mod)
            .expect("mod workshop item in catalog")
            .into_item();
        state.menus[0].items.push(mod_item.clone());
        menus::save_state(&store, &state).unwrap();
        let (bytes, masters, active, _) = build_menu_plugin_bytes(&state, &base).unwrap();
        assert_eq!(active, 1);
        assert_eq!(masters.len(), 2);
        assert!(masters.iter().any(|m| m == "MyMenuMod.esp"));
        assert!(!bytes.is_empty());
        assert_eq!(state.menus[0].id, menu.id);
        assert_eq!(state.menus[0].items.len(), 1);
    }
}
