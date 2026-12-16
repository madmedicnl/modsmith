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
}

/// Fallout 4 reads and rewrites `Plugins.txt` (capital P) in the prefix. Linux is
/// case-sensitive, so always use that exact name; migrate a legacy lowercase
/// `plugins.txt` if one exists.
fn plugins_txt_path(prefix: &Path) -> Result<PathBuf> {
    let dir = prefix.join("drive_c/users/steamuser/AppData/Local/Fallout4");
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

/// Synchronise `plugins.txt` for a deployed Fallout 4 profile.
///
/// Managed plugins (`.esp`/`.esm`/`.esl` deployed to the Data root by mods in
/// the profile) are removed from the existing file and re-appended enabled in the
/// default category load order (FOUNDATION .. OVERWRITE; uncategorised first;
/// enable order within a category). Unmanaged lines and comments keep their
/// existing order and enabled flag.
pub fn sync_plugins(
    store: &Store,
    profile_name: &str,
    game_path: Option<&Path>,
    prefix_override: Option<&Path>,
    dry_run: bool,
) -> Result<PluginsSyncReport> {
    let profile = store.load_profile(profile_name)?;
    if profile.game != "fo4" {
        return Err(Error::Invalid(format!(
            "plugins sync currently supports fo4 only (profile is for '{}')",
            profile.game
        )));
    }
    let install = games::detect_fo4(game_path)?
        .ok_or_else(|| Error::NotFound("Fallout 4 install not found".to_owned()))?;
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
                "Proton prefix for Fallout 4 not found; pass --prefix-path (looked for compatdata/{})",
                games::FO4_APP_ID
            )))?,
    };
    let plugins_txt = plugins_txt_path(&prefix)?;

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
            if is_cc_plugin_name(&entry.target) {
                cc_present.insert(entry.target.to_ascii_lowercase(), entry.target.clone());
                continue;
            }
            entries_by_mod
                .entry(entry.mod_id.clone())
                .or_default()
                .push(entry.target.clone());
        }
    }
    let mut ordered_mods = loadorder::sort_mod_ids(&profile.mods, |id| {
        store
            .load_mod(id)
            .ok()
            .and_then(|record| record.category)
    });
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
    let collection_plugins = collections::load_collection_state(store, &profile.name)?
        .map(|state| state.manifest.plugins)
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
    let managed = ordered;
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
    };
    let user_content_path = sync_user_downloaded_content(
        &prefix,
        &report.final_lines,
        &cc_present,
        dry_run,
    )?;
    report.cc_plugins = cc_present.values().cloned().collect();
    report.user_content_path = Some(user_content_path.display().to_string());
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
        report.user_content_written = user_content_path.is_file();
    }
    Ok(report)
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
    let path = prefix.join("drive_c/users/steamuser/AppData/Local/Fallout4/UserDownloadedContent.txt");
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
    use super::is_cc_plugin_name;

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
