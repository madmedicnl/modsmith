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

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct CollectionManifest {
    #[serde(default)]
    pub info: CollectionInfo,
    #[serde(default)]
    pub mods: Vec<CollectionMod>,
    #[serde(default, rename = "modRules")]
    pub mod_rules: Vec<serde_json::Value>,
    #[serde(default, rename = "loadOrder")]
    pub load_order: Vec<serde_json::Value>,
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
    pub complete: bool,
    pub manifest_path: Option<String>,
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

        if !ini_tweaks.is_empty() && profile.game == "fo4" {
            let prefix = match prefix_override {
                Some(path) => Some(path.to_path_buf()),
                None => games::detect_fo4(None)?.and_then(|install| {
                    install.prefix_dir.map(PathBuf::from)
                }),
            };
            match prefix {
                Some(prefix) => {
                    let ini_dir = prefix
                        .join("drive_c/users/steamuser/Documents/My Games/Fallout4");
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

        // Persist the full manifest and INI tweaks for load order and later reference.
        let state = CollectionState {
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
        };
        let path = state_path(store, profile_name);
        write_json_atomic(&path, &state)?;
        report.manifest_path = Some(path.display().to_string());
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
}
