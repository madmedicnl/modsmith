//! MenuRepair patch generation.
//!
//! Builds a small override plugin containing repaired `FLST` records for the
//! Fallout 4 workshop menus selected by [`modsmith_core::menu_repair`].

use std::collections::{BTreeSet, HashMap};
use std::io::Write;
use std::path::PathBuf;

use esl_writer::{Game, Group, Plugin, Record};
use modsmith_core::menu_repair::{
    self, MenuRepairDuplicate, MenuRepairEntry, MenuRepairMenu, MenuRepairReport, MenuRepairState,
};
use modsmith_core::store::Store;
use serde::{Deserialize, Serialize};

use crate::StudioError;

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct MenuRepairChange {
    pub key: String,
    pub editor_id: Option<String>,
    pub full_name: Option<String>,
    pub missing_vanilla_restored: Vec<MenuRepairEntry>,
    pub dropped_additions_restored: Vec<MenuRepairEntry>,
    pub duplicates_removed: Vec<MenuRepairDuplicate>,
    pub merged_entry_count: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct MenuRepairApplyOptions {
    pub profile: Option<String>,
    /// Mod display name used when creating the generated patch mod.
    pub mod_name: Option<String>,
    /// Restrict repair to menus matching one of these selectors.
    pub menus: Vec<String>,
    pub dry_run: bool,
    pub enable: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct MenuRepairApplyReport {
    pub profile: String,
    pub mod_id: Option<String>,
    pub mod_name: String,
    pub plugin_name: String,
    pub plugin_path: Option<String>,
    pub bytes: usize,
    pub created: bool,
    pub updated: bool,
    pub enabled: bool,
    pub dry_run: bool,
    pub menus_patched: usize,
    pub entries_total: usize,
    pub issues_fixed: usize,
    pub masters: Vec<String>,
    pub changes: Vec<MenuRepairChange>,
    pub warnings: Vec<String>,
}

fn core_error(error: impl std::fmt::Display) -> StudioError {
    StudioError::Invalid(error.to_string())
}

fn zstring(text: &str) -> Result<Vec<u8>, StudioError> {
    if !text.is_ascii() || text.bytes().any(|byte| !(0x20..=0x7E).contains(&byte)) {
        return Err(StudioError::Invalid(format!(
            "text '{text}' contains non-printable or non-ASCII characters"
        )));
    }
    let mut data = text.as_bytes().to_vec();
    data.push(0);
    Ok(data)
}

fn optional_zstring(text: Option<&str>) -> Option<Vec<u8>> {
    let text = text?;
    if text.is_empty()
        || !text.is_ascii()
        || text.bytes().any(|byte| !(0x20..=0x7E).contains(&byte))
    {
        return None;
    }
    let mut data = text.as_bytes().to_vec();
    data.push(0);
    Some(data)
}

fn owner_of(key: &str) -> Result<(String, u32), StudioError> {
    let Some((owner, low)) = key.split_once(':') else {
        return Err(StudioError::Invalid(format!(
            "invalid canonical FormID key '{key}'"
        )));
    };
    let low = u32::from_str_radix(low, 16)
        .map_err(|_| StudioError::Invalid(format!("invalid FormID key '{key}'")))?;
    Ok((owner.to_ascii_lowercase(), low & 0x00FF_FFFF))
}

fn menu_matches(menu: &MenuRepairMenu, selector: &str) -> bool {
    let trimmed = selector.trim();
    menu.key.eq_ignore_ascii_case(trimmed)
        || menu
            .editor_id
            .as_deref()
            .is_some_and(|value| value.eq_ignore_ascii_case(trimmed))
        || menu
            .full_name
            .as_deref()
            .is_some_and(|value| value.eq_ignore_ascii_case(trimmed))
}

fn selected_menus<'a>(
    report: &'a MenuRepairReport,
    selectors: &[String],
    warnings: &mut Vec<String>,
) -> Result<Vec<&'a MenuRepairMenu>, StudioError> {
    for selector in selectors {
        if !report.menus.iter().any(|menu| menu_matches(menu, selector)) {
            return Err(StudioError::Invalid(format!(
                "workshop menu '{selector}' was not found in profile '{}'",
                report.profile
            )));
        }
    }
    let mut selected = Vec::new();
    for menu in &report.menus {
        let matches = selectors.is_empty()
            || selectors
                .iter()
                .any(|selector| menu_matches(menu, selector));
        if !matches {
            continue;
        }
        if menu.needs_repair {
            selected.push(menu);
        } else if !selectors.is_empty() {
            warnings.push(format!(
                "menu {} ({}) needs no repair",
                menu.editor_id.as_deref().unwrap_or(&menu.key),
                menu.key
            ));
        }
    }
    Ok(selected)
}

fn build_masters(
    report: &MenuRepairReport,
    selected: &[&MenuRepairMenu],
) -> Result<(Vec<String>, HashMap<String, usize>), StudioError> {
    let mut needed: BTreeSet<String> = BTreeSet::new();
    needed.insert("fallout4.esm".to_owned());
    for menu in selected {
        needed.insert(owner_of(&menu.key)?.0);
        for entry in &menu.merged_entries {
            needed.insert(owner_of(&entry.key)?.0);
        }
    }
    let order_index: HashMap<String, usize> = report
        .plugin_order
        .iter()
        .enumerate()
        .map(|(index, name)| (name.to_ascii_lowercase(), index))
        .collect();
    let mut masters = Vec::new();
    for lower in needed {
        let Some(index) = order_index.get(&lower).copied() else {
            return Err(StudioError::Invalid(format!(
                "menu repair needs master plugin '{lower}', but it was not found in the active load order"
            )));
        };
        masters.push((index, report.plugin_order[index].clone()));
    }
    masters.sort_by_key(|(index, name)| {
        let fallback = if name.eq_ignore_ascii_case("fallout4.esm") {
            0
        } else {
            1
        };
        (fallback, *index)
    });
    if masters.len() > 0xFE {
        return Err(StudioError::Invalid(format!(
            "MenuRepair needs {} master plugins; Fallout 4 supports at most 254",
            masters.len()
        )));
    }
    if !masters
        .iter()
        .any(|(_, name)| name.eq_ignore_ascii_case("fallout4.esm"))
    {
        return Err(StudioError::Invalid(
            "Fallout4.esm was not found in the active load order".to_owned(),
        ));
    }
    let target_index: HashMap<String, usize> = masters
        .iter()
        .enumerate()
        .map(|(index, (_, name))| (name.to_ascii_lowercase(), index))
        .collect();
    Ok((
        masters.into_iter().map(|(_, name)| name).collect(),
        target_index,
    ))
}

fn target_form_id(key: &str, target_index: &HashMap<String, usize>) -> Result<u32, StudioError> {
    let (owner, low) = owner_of(key)?;
    let Some(index) = target_index.get(&owner).copied() else {
        return Err(StudioError::Invalid(format!(
            "FormID key '{key}' references plugin '{owner}' which is missing from the repair master list"
        )));
    };
    Ok(((index as u32) << 24) | (low & 0x00FF_FFFF))
}

struct BuiltRepairPlugin {
    bytes: Vec<u8>,
    masters: Vec<String>,
    entries_total: usize,
}

fn build_plugin(
    report: &MenuRepairReport,
    selected: &[&MenuRepairMenu],
) -> Result<BuiltRepairPlugin, StudioError> {
    let (masters, target_index) = build_masters(report, selected)?;
    let mut entries_total = 0usize;
    let mut flst_group = Group::top(b"FLST");
    for menu in selected {
        let raw = target_form_id(&menu.key, &target_index)?;
        let mut record = Record::new(b"FLST", raw);
        if let Some(editor_id) = menu.editor_id.as_deref() {
            record = record.field(b"EDID", zstring(editor_id)?);
        }
        if let Some(full_name) = optional_zstring(menu.full_name.as_deref()) {
            record = record.field(b"FULL", full_name);
        }
        for entry in &menu.merged_entries {
            let fid = target_form_id(&entry.key, &target_index)?;
            record = record.field(b"LNAM", fid.to_le_bytes());
            entries_total += 1;
        }
        flst_group = flst_group.record(record);
    }
    let mut plugin = Plugin::new(Game::Fallout4)
        .light(false)
        .master_flag(false)
        .next_object_id(0x800);
    for master in &masters {
        plugin = plugin.master(master.as_str());
    }
    plugin = plugin
        .author("ModSmith MenuRepair")
        .description("Generated repaired Fallout 4 workshop menu lists")
        .group(flst_group);
    let bytes = plugin.to_bytes().map_err(|error| {
        StudioError::Invalid(format!("MenuRepair plugin write failed: {error}"))
    })?;
    Ok(BuiltRepairPlugin {
        bytes,
        masters,
        entries_total,
    })
}

/// Build repair plugin bytes without touching the store (tests / dry-run).
pub fn build_menu_repair_plugin_bytes(
    report: &MenuRepairReport,
    selected: &[&MenuRepairMenu],
) -> Result<(Vec<u8>, Vec<String>, usize), StudioError> {
    let built = build_plugin(report, selected)?;
    Ok((built.bytes, built.masters, built.entries_total))
}

fn write_repair_archive(
    store: &Store,
    state: &mut MenuRepairState,
    bytes: &[u8],
) -> Result<(String, String, bool, bool), StudioError> {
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
        return Ok((record.id, path, false, true));
    }
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or(0);
    let tmp: PathBuf = store
        .tmp_dir()
        .join(format!("menurepair-{}-{stamp}.zip", std::process::id()));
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
    Ok((mod_id, path, true, false))
}

/// Scan the profile, build a merged repair plugin for every broken
/// `WorkshopMenu*` FLST, write it to the store as a generated mod, and enable
/// it last in the profile (unless `dry_run`/`enable=false`).
pub fn apply_menu_repair(
    store: &Store,
    options: &MenuRepairApplyOptions,
) -> Result<MenuRepairApplyReport, StudioError> {
    let profile =
        menu_repair::resolve_profile(store, options.profile.as_deref()).map_err(core_error)?;
    let mut state = menu_repair::load_state(store).map_err(core_error)?;
    let report = menu_repair::scan_profile(store, &profile).map_err(core_error)?;
    let mut warnings = report.warnings.clone();
    let selected = selected_menus(&report, &options.menus, &mut warnings)?;
    let mod_name = if state
        .mod_id
        .as_deref()
        .is_some_and(|id| store.load_mod(id).is_ok())
    {
        state.mod_name.clone()
    } else {
        options
            .mod_name
            .clone()
            .unwrap_or_else(|| state.mod_name.clone())
    };
    if selected.is_empty() {
        return Ok(MenuRepairApplyReport {
            profile,
            mod_id: None,
            mod_name,
            plugin_name: state.plugin_name,
            plugin_path: None,
            bytes: 0,
            created: false,
            updated: false,
            enabled: false,
            dry_run: options.dry_run,
            menus_patched: 0,
            entries_total: 0,
            issues_fixed: 0,
            masters: Vec::new(),
            changes: Vec::new(),
            warnings,
        });
    }
    let built = build_plugin(&report, &selected)?;
    let changes: Vec<MenuRepairChange> = selected
        .iter()
        .map(|menu| MenuRepairChange {
            key: menu.key.clone(),
            editor_id: menu.editor_id.clone(),
            full_name: menu.full_name.clone(),
            missing_vanilla_restored: menu.missing_vanilla.clone(),
            dropped_additions_restored: menu.dropped_additions.clone(),
            duplicates_removed: menu.duplicates.clone(),
            merged_entry_count: menu.merged_entries.len(),
        })
        .collect();
    let issues_fixed = changes
        .iter()
        .map(|change| {
            change.missing_vanilla_restored.len()
                + change.dropped_additions_restored.len()
                + change.duplicates_removed.len()
        })
        .sum();

    if options.dry_run {
        return Ok(MenuRepairApplyReport {
            profile,
            mod_id: state.mod_id,
            mod_name,
            plugin_name: state.plugin_name,
            plugin_path: None,
            bytes: built.bytes.len(),
            created: false,
            updated: false,
            enabled: false,
            dry_run: true,
            menus_patched: selected.len(),
            entries_total: built.entries_total,
            issues_fixed,
            masters: built.masters,
            changes,
            warnings,
        });
    }

    state.mod_name = mod_name.clone();
    let (mod_id, plugin_path, created, updated) =
        write_repair_archive(store, &mut state, &built.bytes)?;
    state.mod_id = Some(mod_id.clone());
    state.profile = Some(profile.clone());
    let mut enabled = false;
    if options.enable {
        store
            .enable_mod_last(&profile, &mod_id)
            .map_err(core_error)?;
        state.enabled_in_profile = Some(profile.clone());
        enabled = true;
    }
    menu_repair::save_state(store, &state).map_err(core_error)?;
    Ok(MenuRepairApplyReport {
        profile,
        mod_id: Some(mod_id),
        mod_name,
        plugin_name: state.plugin_name,
        plugin_path: Some(plugin_path),
        bytes: built.bytes.len(),
        created,
        updated,
        enabled,
        dry_run: false,
        menus_patched: selected.len(),
        entries_total: built.entries_total,
        issues_fixed,
        masters: built.masters,
        changes,
        warnings,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use modsmith_core::menu_repair::{MenuRepairMenu, MenuRepairProvider};

    #[test]
    fn builds_override_flst_records_with_remapped_entries() {
        let menu = MenuRepairMenu {
            key: "fallout4.esm:106da2".to_owned(),
            editor_id: Some("WorkshopMenuMain".to_owned()),
            full_name: Some("Workshop".to_owned()),
            base_plugin: "Fallout4.esm".to_owned(),
            base_entry_count: 2,
            winner_plugin: "Old.esp".to_owned(),
            winner_mod_id: "m".to_owned(),
            winner_mod_name: "Old".to_owned(),
            missing_vanilla: vec![MenuRepairEntry {
                key: "fallout4.esm:002002".to_owned(),
                label: "WorkshopMenu01Raider".to_owned(),
            }],
            dropped_additions: Vec::new(),
            duplicates: Vec::new(),
            merged_entries: vec![
                MenuRepairEntry {
                    key: "fallout4.esm:002002".to_owned(),
                    label: "WorkshopMenu01Raider".to_owned(),
                },
                MenuRepairEntry {
                    key: "old.esp:000800".to_owned(),
                    label: "Old Menu".to_owned(),
                },
            ],
            needs_repair: true,
            full_replacement: false,
            providers: vec![MenuRepairProvider::default()],
        };
        let report = MenuRepairReport {
            profile: "test".to_owned(),
            plugin_order: vec!["Fallout4.esm".to_owned(), "Old.esp".to_owned()],
            ..Default::default()
        };
        let (bytes, masters, entries) = build_menu_repair_plugin_bytes(&report, &[&menu]).unwrap();
        assert_eq!(
            masters,
            vec!["Fallout4.esm".to_owned(), "Old.esp".to_owned()]
        );
        assert_eq!(entries, 2);
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("MenuRepair.esp");
        std::fs::write(&path, &bytes).unwrap();
        let records = modsmith_core::records::read_plugin_records(&path).unwrap();
        assert_eq!(records.len(), 1);
        let (_, record) = &records[0];
        assert_eq!(record.signature, "FLST");
        assert_eq!(record.raw_form_id, 0x0010_6DA2);
        let lnam: Vec<u32> = record
            .fields
            .iter()
            .filter(|field| field.signature == "LNAM")
            .map(|field| u32::from_le_bytes(field.data[..4].try_into().unwrap()))
            .collect();
        assert_eq!(lnam, vec![0x0000_2002, 0x0100_0800]);
    }

    #[test]
    fn dry_run_rejects_unknown_menu_selector() {
        let report = MenuRepairReport {
            profile: "test".to_owned(),
            menus: vec![MenuRepairMenu {
                key: "fallout4.esm:106da2".to_owned(),
                editor_id: Some("WorkshopMenuMain".to_owned()),
                needs_repair: false,
                ..Default::default()
            }],
            ..Default::default()
        };
        let mut warnings = Vec::new();
        let err = selected_menus(&report, &["MissingMenu".to_owned()], &mut warnings).unwrap_err();
        assert!(err.to_string().contains("MissingMenu"));
    }
}
