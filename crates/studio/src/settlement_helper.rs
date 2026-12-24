//! Optional in-game helper mod for revealing settlement map markers.
//!
//! The helper is a normal Fallout 4 MCM mod: an empty `ModSmithSettlementTools.esp`
//! (so the profile and MCM can detect it), a compiled vanilla-Papyrus script, and
//! a generated `MCM/Config/ModSmithSettlementTools/config.json`. The config lists
//! map markers from ModSmith's active settlement scan; each button calls a global
//! Papyrus function using `ObjectReference.AddToMap` / `EnableFastTravel`.
//!
//! Nothing is installed or enabled unless the user explicitly runs the helper
//! command or presses the optional helper button in the Settlements workspace.

use std::fs::File;
use std::io::Write;
use std::path::Path;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use modsmith_core::error::{Error, Result};
use modsmith_core::settlements;
use modsmith_core::store::{ModRecord, Store};

/// Display and store name for the optional helper mod.
pub const HELPER_MOD_NAME: &str = "ModSmith Settlement Tools";
/// Plugin required by the generated MCM config.
pub const HELPER_PLUGIN: &str = "ModSmithSettlementTools.esp";
/// Script name compiled into the bundled PEX and called from MCM buttons.
pub const HELPER_SCRIPT: &str = "ModSmithSettlementTools";
/// Config folder / modName used by MCM.
pub const HELPER_MCM_NAME: &str = "ModSmithSettlementTools";

const HELPER_ESP_PATH: &str = "ModSmithSettlementTools.esp";
const HELPER_PEX_PATH: &str = "Scripts/ModSmithSettlementTools.pex";
const HELPER_CONFIG_PATH: &str =
    "MCM/Config/ModSmithSettlementTools/config.json";

const HELPER_PEX: &[u8] = include_bytes!("../../../assets/helper/ModSmithSettlementTools.pex");

/// Read-only status of the helper mod for a profile.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HelperStatus {
    pub profile: String,
    pub installed: bool,
    pub enabled_in_profile: bool,
    pub mod_id: Option<String>,
    pub mod_name: Option<String>,
    pub marker_count: Option<usize>,
    pub config_path: Option<String>,
    pub mcm_detected: bool,
    pub mcm_enabled: bool,
    pub warnings: Vec<String>,
}

/// Result of installing/updating the helper mod.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HelperInstallReport {
    pub profile: String,
    pub dry_run: bool,
    pub installed: bool,
    pub updated_existing: bool,
    pub enabled: bool,
    pub mod_id: Option<String>,
    pub mod_name: String,
    pub marker_count: usize,
    pub settlement_count: usize,
    pub skipped_without_marker: Vec<String>,
    #[serde(default)]
    pub skipped_disabled_workbenches: Vec<String>,
    pub pages: usize,
    pub config_bytes: usize,
    pub warnings: Vec<String>,
    pub deploy_required: bool,
}

/// Find the helper mod in the store by its known plugin file (or display name).
pub fn find_helper_mod(store: &Store) -> Result<Option<ModRecord>> {
    for record in store.list_mods()? {
        if record
            .files
            .iter()
            .any(|file| file.path.eq_ignore_ascii_case(HELPER_ESP_PATH))
            || record.name.eq_ignore_ascii_case(HELPER_MOD_NAME)
        {
            return Ok(Some(record));
        }
    }
    Ok(None)
}

fn find_mcm(store: &Store) -> Result<Option<ModRecord>> {
    for record in store.list_mods()? {
        if record.name.to_ascii_lowercase().contains("mod configuration menu")
            || record
                .files
                .iter()
                .any(|file| file.path.to_ascii_lowercase().ends_with("f4se/plugins/mcm.dll"))
        {
            return Ok(Some(record));
        }
    }
    Ok(None)
}

fn load_profile_mods(store: &Store, profile: &str) -> Result<Vec<String>> {
    let profile = store.load_profile(profile)?;
    Ok(profile.mods)
}

fn count_config_markers(bytes: &[u8]) -> Option<usize> {
    let value: Value = serde_json::from_slice(bytes).ok()?;
    let mut count = 0usize;
    let mut visit = |content: &Value| {
        if let Some(items) = content.as_array() {
            for item in items {
                if item.get("type").and_then(Value::as_str) == Some("dropdown")
                    || matches!(
                        item.get("action")
                            .and_then(|action| action.get("function"))
                            .and_then(Value::as_str),
                        Some("SetSettlementState" | "ToggleFastTravel")
                    )
                {
                    count += 1;
                }
            }
        }
    };
    visit(&value["content"]);
    if let Some(pages) = value.get("pages").and_then(Value::as_array) {
        for page in pages {
            visit(&page["content"]);
        }
    }
    Some(count)
}

/// Return helper mod status for a profile without changing anything.
pub fn status(store: &Store, profile: &str) -> Result<HelperStatus> {
    let profile_mods = load_profile_mods(store, profile)?;
    let record = find_helper_mod(store)?;
    let mcm = find_mcm(store)?;
    let mcm_detected = mcm.is_some();
    let mcm_enabled = mcm
        .as_ref()
        .is_some_and(|record| profile_mods.iter().any(|id| id == &record.id));
    let mut warnings = Vec::new();
    if !mcm_detected {
        warnings.push(
            "Mod Configuration Menu (MCM) was not detected in the store; the helper mod's in-game menu requires MCM and F4SE."
                .to_owned(),
        );
    } else if !mcm_enabled {
        warnings.push(
            "Mod Configuration Menu is installed but not enabled in this profile; enable it to see the helper menu."
                .to_owned(),
        );
    }
    if record.is_none() {
        warnings.push(
            "Optional helper mod not installed. Console .bat discovery remains available."
                .to_owned(),
        );
    }
    let (installed, enabled_in_profile, mod_id, mod_name, marker_count, config_path) = match record {
        Some(record) => {
            let config_path = store.mod_content_path(&record.id, HELPER_CONFIG_PATH);
            let marker_count = std::fs::read(&config_path)
                .ok()
                .and_then(|bytes| count_config_markers(&bytes));
            let enabled = profile_mods.iter().any(|id| id == &record.id);
            (
                true,
                enabled,
                Some(record.id),
                Some(record.name),
                marker_count,
                Some(config_path.display().to_string()),
            )
        }
        None => (false, false, None, None, None, None),
    };
    Ok(HelperStatus {
        profile: profile.to_owned(),
        installed,
        enabled_in_profile,
        mod_id,
        mod_name,
        marker_count,
        config_path,
        mcm_detected,
        mcm_enabled,
        warnings,
    })
}

fn signed_marker_id(hex: &str) -> Option<i32> {
    let value = u32::from_str_radix(hex.trim(), 16).ok()?;
    Some(value as i32)
}


fn build_mcm_config(
    report: &settlements::SettlementListReport,
) -> (Vec<u8>, usize, Vec<String>, Vec<String>) {
    let mut marker_entries: Vec<(String, i32)> = Vec::new();
    let mut skipped_without_marker = Vec::new();
    let mut skipped_disabled_workbenches = Vec::new();
    for settlement in &report.settlements {
        if settlement.workbench_initially_disabled {
            skipped_disabled_workbenches.push(format!(
                "{} (initially disabled workbench/template)",
                settlement.display_name
            ));
            continue;
        }
        let Some(marker) = settlement
            .marker_ref_id
            .as_deref()
            .and_then(signed_marker_id)
        else {
            skipped_without_marker.push(format!(
                "{} (no map marker RefID)",
                settlement.display_name
            ));
            continue;
        };
        marker_entries.push((settlement.display_name.clone(), marker));
    }

    let intro = json!([
        {
            "type": "section",
            "text": "ModSmith Settlement Tools"
        },
        {
            "type": "text",
            "html": false,
            "text": "This optional helper menu lists settlement map markers detected by ModSmith for the active Fallout 4 profile. The list is generated when ModSmith installs or updates the helper; rerun the install/update action after changing your load order. No markers are changed until you select a different state in a dropdown below."
        },
        {
            "type": "text",
            "html": false,
            "text": format!("Settlements with a map marker: {}. Without a marker (not listed): {}.", marker_entries.len(), skipped_without_marker.len())
        },
        {
            "type": "text",
            "html": false,
            "text": "Each row shows the state MCM last applied for that settlement (Default / no change until you choose something). It is stored in MCM settings, not read live from your save. Default / no change does not reset discovery. Discovered only calls AddToMap(false); Discovered + fast travel calls AddToMap(true); Fast travel off calls EnableFastTravel(false). Fallout 4 has no Papyrus function to return a marker to undiscovered. Save before testing."
        }
    ]);

    let mut pages: Vec<Value> = Vec::new();
    let chunk_size = 15usize;
    for (page_index, chunk) in marker_entries.chunks(chunk_size).enumerate() {
        let start = page_index * chunk_size;
        let end = start + chunk.len();
        let mut content: Vec<Value> = vec![json!({
            "type": "section",
            "text": format!("Settlements {}-{}", start + 1, end)
        })];
        for (name, marker) in chunk {
            let unsigned_marker = *marker as u32;
            let setting_id = format!("iState_{unsigned_marker:08X}:Settlements");
            content.push(json!({
                "id": setting_id,
                "type": "dropdown",
                "text": name,
                "help": format!(
                    "{} (RefID {:08X}). The dropdown shows the last state applied by MCM, not a live save read. Default / no change does nothing and cannot reset discovery; Discovered only = AddToMap(false); Discovered + fast travel = AddToMap(true); Fast travel off = EnableFastTravel(false).",
                    name, unsigned_marker
                ),
                "valueOptions": {
                    "sourceType": "ModSettingInt",
                    "options": [
                        "Default / no change",
                        "Discovered only",
                        "Discovered + fast travel",
                        "Fast travel off"
                    ]
                },
                "action": {
                    "type": "CallGlobalFunction",
                    "script": HELPER_SCRIPT,
                    "function": "SetSettlementState",
                    "params": [
                        format!("{{i}}{}", *marker),
                        "{i}{value}"
                    ]
                }
            }));
        }
        pages.push(json!({
            "pageDisplayName": format!("Settlements {}-{}", start + 1, end),
            "content": content,
        }));
    }

    let config = json!({
        "modName": HELPER_MCM_NAME,
        "displayName": HELPER_MOD_NAME,
        "author": "ModSmith",
        "minMcmVersion": 2,
        "pluginRequirements": [HELPER_PLUGIN],
        "content": intro,
        "pages": pages,
    });
    let bytes = serde_json::to_vec_pretty(&config).unwrap_or_default();
    (
        bytes,
        marker_entries.len(),
        skipped_without_marker,
        skipped_disabled_workbenches,
    )
}

fn empty_helper_plugin_bytes() -> Vec<u8> {
    let mut body = Vec::new();
    let mut hedr = [0u8; 12];
    hedr[0..4].copy_from_slice(&1.0f32.to_le_bytes());
    hedr[4..8].copy_from_slice(&0u32.to_le_bytes());
    hedr[8..12].copy_from_slice(&0x800u32.to_le_bytes());
    body.extend_from_slice(b"HEDR");
    body.extend_from_slice(&(hedr.len() as u16).to_le_bytes());
    body.extend_from_slice(&hedr);
    let master = b"Fallout4.esm\0";
    body.extend_from_slice(b"MAST");
    body.extend_from_slice(&(master.len() as u16).to_le_bytes());
    body.extend_from_slice(master);
    body.extend_from_slice(b"DATA");
    body.extend_from_slice(&8u16.to_le_bytes());
    body.extend_from_slice(&[0u8; 8]);

    let mut out = Vec::with_capacity(24 + body.len());
    out.extend_from_slice(b"TES4");
    out.extend_from_slice(&(body.len() as u32).to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes()); // flags: regular ESP
    out.extend_from_slice(&0u32.to_le_bytes()); // form id
    out.extend_from_slice(&0u16.to_le_bytes()); // timestamp
    out.extend_from_slice(&0u16.to_le_bytes()); // version control
    out.extend_from_slice(&131u16.to_le_bytes()); // internal version
    out.extend_from_slice(&0u16.to_le_bytes()); // unknown
    out.extend_from_slice(&body);
    out
}

fn build_helper_zip(
    config: &[u8],
    zip_path: &Path,
) -> Result<()> {
    let file = File::create(zip_path)?;
    let mut writer = zip::ZipWriter::new(file);
    let options = zip::write::SimpleFileOptions::default()
        .compression_method(zip::CompressionMethod::Deflated);
    for (path, bytes) in [
        (HELPER_ESP_PATH, empty_helper_plugin_bytes()),
        (HELPER_PEX_PATH, HELPER_PEX.to_vec()),
        (HELPER_CONFIG_PATH, config.to_vec()),
    ] {
        writer
            .start_file(format!("Data/{path}"), options)
            .map_err(|error| Error::Other(format!("helper zip error: {error}")))?;
        writer.write_all(&bytes)?;
    }
    writer
        .finish()
        .map_err(|error| Error::Other(format!("helper zip finish error: {error}")))?;
    Ok(())
}

/// Install or update the optional helper mod. `enable` enables it last in the
/// profile (and leaves an already enabled mod in place). No deploy or plugin
/// sync is performed; callers must still run Deploy + Sync Plugins.
pub fn install(
    store: &Store,
    profile: &str,
    enable: bool,
    dry_run: bool,
    game_path: Option<&Path>,
    prefix_path: Option<&Path>,
) -> Result<HelperInstallReport> {
    let report = settlements::list_settlements(store, profile, game_path, prefix_path)?;
    let (config, marker_count, skipped_without_marker, skipped_disabled_workbenches) =
        build_mcm_config(&report);
    let pages = marker_count.div_ceil(15);
    let mut warnings = Vec::new();
    if !status(store, profile)?.mcm_detected {
        warnings.push(
            "Mod Configuration Menu (MCM) was not detected in the store; the helper mod menu will not appear until MCM and F4SE are installed."
                .to_owned(),
        );
    }
    if dry_run {
        return Ok(HelperInstallReport {
            profile: profile.to_owned(),
            dry_run: true,
            installed: false,
            updated_existing: false,
            enabled: false,
            mod_id: None,
            mod_name: HELPER_MOD_NAME.to_owned(),
            marker_count,
            settlement_count: report.settlements.len(),
            skipped_without_marker,
            skipped_disabled_workbenches,
            pages,
            config_bytes: config.len(),
            warnings,
            deploy_required: false,
        });
    }

    let existing = find_helper_mod(store)?;
    let mut updated_existing = false;
    let updated = if let Some(record) = existing {
        updated_existing = true;
        let _ = store.set_category(&record.id, Some("PATCHES"))?;
        store.write_mod_file(&record.id, HELPER_ESP_PATH, &empty_helper_plugin_bytes())?;
        store.write_mod_file(&record.id, HELPER_PEX_PATH, HELPER_PEX)?;
        store.write_mod_file(&record.id, HELPER_CONFIG_PATH, &config)?
    } else {
        let temp_dir = std::env::temp_dir().join(format!(
            "modsmith-settlement-helper-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|duration| duration.as_nanos())
                .unwrap_or(0)
        ));
        std::fs::create_dir_all(&temp_dir)?;
        let zip_path = temp_dir.join("modsmith-settlement-tools.zip");
        let result = (|| -> Result<ModRecord> {
            build_helper_zip(&config, &zip_path)?;
            let outcome = store.add_archive(&zip_path, Some(HELPER_MOD_NAME))?;
            let mut record = store.set_category(&outcome.record.id, Some("PATCHES"))?;
            record = store.set_mod_game(&record.id, "fo4")?;
            Ok(record)
        })();
        let _ = std::fs::remove_dir_all(&temp_dir);
        result?
    };
    let mod_id = updated.id.clone();

    let mut enabled = load_profile_mods(store, profile)?
        .iter()
        .any(|id| id == &mod_id);
    if enable && !enabled {
        store.enable_mod_last(profile, &mod_id)?;
        enabled = true;
    }
    Ok(HelperInstallReport {
        profile: profile.to_owned(),
        dry_run: false,
        installed: true,
        updated_existing,
        enabled,
        mod_id: Some(mod_id),
        mod_name: updated.name,
        marker_count,
        settlement_count: report.settlements.len(),
        skipped_without_marker,
        skipped_disabled_workbenches,
        pages,
        config_bytes: config.len(),
        warnings,
        deploy_required: true,
    })
}

/// Disable the helper mod in a profile. The store mod and its files are kept;
/// run Deploy afterwards to remove its deployed files from the game data.
pub fn disable(store: &Store, profile: &str) -> Result<HelperStatus> {
    if let Some(record) = find_helper_mod(store)? {
        store.disable_mod(profile, &record.id)?;
    }
    status(store, profile)
}

/// Generate a helper config preview without touching the store (used by tests).
pub fn preview_config(report: &settlements::SettlementListReport) -> Result<Value> {
    let (bytes, _, _, _) = build_mcm_config(report);
    serde_json::from_slice(&bytes).map_err(Error::from)
}

#[cfg(test)]
mod tests {
    use super::*;
    use modsmith_core::settlements::{SettlementInfo, SettlementListReport};

    fn report_with(markers: &[(&str, Option<&str>)]) -> SettlementListReport {
        SettlementListReport {
            profile: "test".to_owned(),
            game: "fo4".to_owned(),
            data_dir: String::new(),
            plugins_in_load_order: 0,
            plugins_scanned: 0,
            workbench_refs_found: 0,
            workbench_ref_occurrences: 0,
            map_markers_found: 0,
            map_marker_occurrences: 0,
            workshop_locations_found: 0,
            settlements: markers
                .iter()
                .enumerate()
                .map(|(index, (name, marker))| SettlementInfo {
                    key: format!("Fallout4.esm:{:06X}", 0x100 + index as u32),
                    display_name: (*name).to_owned(),
                    editor_id: None,
                    source_plugin: "Fallout4.esm".to_owned(),
                    source_origin: settlements::PluginOrigin::Vanilla,
                    defining_plugin: None,
                    workbench_ref_id: None,
                    workbench_base_key: None,
                    workbench_base_editor_id: None,
                    workbench_initially_disabled: false,
                    marker_ref_id: marker.map(str::to_owned),
                    marker_name: None,
                    marker_editor_id: None,
                    marker_key: None,
                    marker_flags: None,
                    marker_type: None,
                    cell: None,
                    cells: Vec::new(),
                    cell_source: None,
                    cell_confidence: None,
                    location_key: None,
                    location_editor_id: None,
                    location_name: None,
                    location_keywords: Vec::new(),
                    confidence: settlements::Confidence::High,
                    match_reasons: Vec::new(),
                })
                .collect(),
            warnings: Vec::new(),
            notes: Vec::new(),
        }
    }

    #[test]
    fn config_lists_each_marker_as_state_dropdown() {
        let report = report_with(&[
            ("Sanctuary", Some("00072A48")),
            ("Modded", Some("FE123456")),
            ("NoMarker", None),
        ]);
        let (bytes, markers, skipped, skipped_disabled) = build_mcm_config(&report);
        assert_eq!(markers, 2);
        assert_eq!(skipped.len(), 1);
        assert!(skipped_disabled.is_empty());
        let value: Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(value["modName"], "ModSmithSettlementTools");
        assert_eq!(value["pluginRequirements"][0], "ModSmithSettlementTools.esp");
        let pages = value["pages"].as_array().unwrap();
        assert!(!pages.is_empty());
        let content = pages[0]["content"].as_array().unwrap();
        let sanctuary = content
            .iter()
            .find(|item| item["type"] == "dropdown" && item["text"] == "Sanctuary")
            .expect("Sanctuary dropdown");
        assert_eq!(sanctuary["id"], "iState_00072A48:Settlements");
        assert_eq!(
            sanctuary["valueOptions"]["sourceType"],
            "ModSettingInt"
        );
        let options = sanctuary["valueOptions"]["options"].as_array().unwrap();
        assert_eq!(options.len(), 4);
        assert_eq!(options[0], "Default / no change");
        assert_eq!(
            sanctuary["action"]["function"],
            "SetSettlementState"
        );
        assert_eq!(sanctuary["action"]["params"][0], "{i}469576");
        assert_eq!(sanctuary["action"]["params"][1], "{i}{value}");

        let modded = content
            .iter()
            .find(|item| item["type"] == "dropdown" && item["text"] == "Modded")
            .expect("Modded dropdown");
        let signed = signed_marker_id("FE123456").unwrap();
        assert_eq!(
            modded["action"]["params"][0],
            format!("{{i}}{signed}")
        );
        assert!(value["content"].as_array().unwrap().iter().any(|item| {
            item["type"] == "text" && item["text"].as_str().unwrap().contains("Without a marker")
        }));
    }

    #[test]
    fn skips_initially_disabled_template_workbench_markers() {
        let mut report = report_with(&[
            ("Real Settlement", Some("00072A48")),
            ("Proto Slot", Some("0100D804")),
        ]);
        report.settlements[1].workbench_initially_disabled = true;
        let (bytes, markers, skipped, skipped_disabled) = build_mcm_config(&report);
        assert_eq!(markers, 1);
        assert!(skipped.is_empty());
        assert_eq!(skipped_disabled.len(), 1);
        assert!(skipped_disabled[0].contains("Proto Slot"));
        let value: Value = serde_json::from_slice(&bytes).unwrap();
        assert!(!value.to_string().contains("Proto Slot"));
        assert!(value.to_string().contains("Real Settlement"));
    }

    #[test]
    fn empty_plugin_header_is_well_formed() {
        let plugin = empty_helper_plugin_bytes();
        let size = u32::from_le_bytes(plugin[4..8].try_into().unwrap()) as usize;
        assert_eq!(plugin.len(), 24 + size);
        assert_eq!(
            u32::from_le_bytes(plugin[24 + size - 4..24 + size].try_into().unwrap()),
            0
        );
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("ModSmithSettlementTools.esp");
        std::fs::write(&path, &plugin).unwrap();
        let ids = modsmith_core::records::plugin_record_form_ids(&path).unwrap();
        assert!(ids.is_empty());
    }
}
