use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::archive;
use crate::config;
use crate::download::{download_mod_file, map_nexus_error};
use crate::error::{Error, Result};
use crate::games;
use crate::nexus::{CollectionRevisionInfo, NexusClient};
use crate::store::{NexusRef, Store, write_json_atomic};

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
    pub url: Option<String>,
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
    let state = serde_json::from_slice(&data)
        .map_err(|e| Error::Other(format!("corrupt collection state {}: {e}", path.display())))?;
    Ok(Some(state))
}

fn extract_collection_manifest(
    store: &Store,
    client: &NexusClient,
    revision: &CollectionRevisionInfo,
    slug: &str,
    domain: &str,
) -> Result<CollectionManifest> {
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
        "collection-{}-{}",
        crate::download::sanitize_filename(slug),
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&temp);
    archive::extract(&archive_path, &temp)?;
    let manifest_path = find_manifest(&temp)
        .ok_or_else(|| Error::Other(format!(
            "collection archive has no collection.json: {}",
            archive_path.display()
        )))?;
    let data = std::fs::read(&manifest_path)?;
    let manifest: CollectionManifest = serde_json::from_slice(&data)
        .map_err(|e| Error::Other(format!("invalid collection.json: {e}")))?;
    let _ = std::fs::remove_dir_all(&temp);
    Ok(manifest)
}

fn find_manifest(dir: &std::path::Path) -> Option<PathBuf> {
    let direct = dir.join("collection.json");
    if direct.is_file() {
        return Some(direct);
    }
    for entry in walkdir::WalkDir::new(dir).max_depth(3).into_iter().flatten() {
        if entry.file_type().is_file()
            && entry.file_name().to_str() == Some("collection.json")
        {
            return Some(entry.path().to_path_buf());
        }
    }
    None
}

pub fn install_collection(
    store: &Store,
    client: &NexusClient,
    slug: &str,
    revision: Option<u32>,
    profile_name: &str,
    dry_run: bool,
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
        mods_total: rev.mod_count as usize,
        ..Default::default()
    };
    if dry_run {
        let optional = rev.mod_files.iter().filter(|m| m.optional).count();
        report.mods_optional = optional;
        report.mods_required = rev.mod_files.len().saturating_sub(optional);
        report.complete = true;
        return Ok(report);
    }

    let manifest = extract_collection_manifest(store, client, &rev, slug, &domain)?;
    if !manifest.info.domain_name.is_empty()
        && manifest.info.domain_name.to_ascii_lowercase() != domain
    {
        return Err(Error::Invalid(format!(
            "collection '{slug}' is for game '{}' but profile '{}' is for '{}'",
            manifest.info.domain_name, profile_name, domain
        )));
    }

    let mut indexed: Vec<(usize, &CollectionMod)> = manifest.mods.iter().enumerate().collect();
    indexed.sort_by_key(|(index, m)| (m.phase.unwrap_or(0), *index));

    let mut enabled_ids: Vec<String> = Vec::new();
    for (_, item) in &indexed {
        if item.optional {
            report.mods_skipped_optional += 1;
            continue;
        }
        let kind = item
            .source
            .kind
            .as_deref()
            .unwrap_or("nexus")
            .to_ascii_lowercase();
        let (Some(mod_id), Some(file_id)) = (item.source.mod_id, item.source.file_id) else {
            report.mods_skipped_unsupported += 1;
            report
                .skipped_unsupported
                .push(format!("{} (source {kind})", item.name));
            continue;
        };
        if kind != "nexus" {
            report.mods_skipped_unsupported += 1;
            report
                .skipped_unsupported
                .push(format!("{} (source {kind})", item.name));
            continue;
        }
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
        let outcome = match store.add_archive_full(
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
            Ok(outcome) => outcome,
            Err(error) => {
                report.errors.push(format!("{}: {error}", item.name));
                continue;
            }
        };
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
        if outcome.created {
            report.mods_installed += 1;
        } else {
            report.mods_reused += 1;
        }
        match store.enable_mod(profile_name, &outcome.record.id) {
            Ok(_) => enabled_ids.push(outcome.record.id),
            Err(error) => report.errors.push(format!("{}: {error}", item.name)),
        }
    }

    // Persist the collection manifest and its rules for later load-order phases.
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
        manifest,
    };
    let path = state_path(store, profile_name);
    write_json_atomic(&path, &state)?;
    report.manifest_path = Some(path.display().to_string());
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
                {"name": "External", "version": "2", "optional": true,
                 "source": {"type": "direct", "url": "https://example.com/x.zip"}}
            ],
            "modRules": [{"type": "before", "reference": {"fileExpression": "a"}, "source": {"fileExpression": "b"}}],
            "fbLoadOrders": [{"id": "cyberpunk2077-archive", "entries": []}],
            "collectionConfig": {"recommendNewProfile": false}
        }"#;
        let manifest: CollectionManifest = serde_json::from_str(json).unwrap();
        assert_eq!(manifest.info.name, "Test Collection");
        assert_eq!(manifest.info.domain_name, "cyberpunk2077");
        assert_eq!(manifest.mods.len(), 2);
        assert_eq!(manifest.mods[0].source.mod_id, Some(123));
        assert_eq!(manifest.mods[0].source.file_id, Some(456));
        assert_eq!(manifest.mods[0].phase, Some(1));
        assert_eq!(manifest.mods[0].choices.as_ref().unwrap()["1"][0], "2");
        assert!(manifest.mods[1].optional);
        assert_eq!(manifest.mods[1].source.kind.as_deref(), Some("direct"));
        assert_eq!(manifest.mod_rules.len(), 1);
        assert_eq!(manifest.fb_load_orders.len(), 1);
    }
}
