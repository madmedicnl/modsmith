use serde::{Deserialize, Serialize};
use url::Url;

use crate::collections;
use crate::download::{NxmCredentials, download_mod_file_with_progress, map_nexus_error};
use crate::error::{Error, Result};
use crate::error::Error as CoreError;
use crate::games;
use crate::nexus::NexusClient;
use crate::store::{NexusRef, Store};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum NxmTarget {
    Mod {
        domain: String,
        mod_id: u64,
        file_id: u64,
        key: Option<String>,
        expires: Option<String>,
        user_id: Option<String>,
    },
    Collection {
        domain: String,
        slug: String,
        revision: Option<u32>,
    },
}

pub fn parse_nxm(url: &str) -> Result<NxmTarget> {
    let parsed = Url::parse(url).map_err(|e| Error::Invalid(format!("invalid nxm url: {e}")))?;
    if parsed.scheme() != "nxm" {
        return Err(Error::Invalid(format!(
            "expected nxm:// url, got scheme '{}'",
            parsed.scheme()
        )));
    }
    let domain = parsed
        .host_str()
        .ok_or_else(|| Error::Invalid("nxm url has no game domain".to_owned()))?
        .to_ascii_lowercase();
    let segments: Vec<String> = parsed
        .path_segments()
        .map(|s| s.filter(|p| !p.is_empty()).map(str::to_owned).collect())
        .unwrap_or_default();
    match segments.as_slice() {
        [mods, mod_id, files, file_id] if mods == "mods" && files == "files" => {
            let mod_id: u64 = mod_id
                .parse()
                .map_err(|_| Error::Invalid(format!("invalid mod id '{mod_id}'")))?;
            let file_id: u64 = file_id
                .parse()
                .map_err(|_| Error::Invalid(format!("invalid file id '{file_id}'")))?;
            let query = |name: &str| {
                parsed
                    .query_pairs()
                    .find(|(k, _)| k == name)
                    .map(|(_, v)| v.into_owned())
            };
            Ok(NxmTarget::Mod {
                domain,
                mod_id,
                file_id,
                key: query("key"),
                expires: query("expires"),
                user_id: query("user_id"),
            })
        }
        [collections_seg, slug] if collections_seg == "collections" => Ok(NxmTarget::Collection {
            domain,
            slug: slug.clone(),
            revision: None,
        }),
        [collections_seg, slug, revisions, rev] if collections_seg == "collections" && revisions == "revisions" => {
            let revision: u32 = rev
                .parse()
                .map_err(|_| Error::Invalid(format!("invalid revision '{rev}'")))?;
            Ok(NxmTarget::Collection {
                domain,
                slug: slug.clone(),
                revision: Some(revision),
            })
        }
        _ => Err(Error::Invalid(format!("unsupported nxm url path: {}", parsed.path()))),
    }
}

/// Handle an `nxm://` link: download and import a mod file, or install a collection.
pub fn handle_nxm(
    store: &Store,
    url: &str,
    profile_name: Option<&str>,
) -> Result<serde_json::Value> {
    handle_nxm_with_progress(store, url, profile_name, |_| {})
}

pub fn handle_nxm_with_progress<P>(
    store: &Store,
    url: &str,
    profile_name: Option<&str>,
    mut progress: P,
) -> Result<serde_json::Value>
where
    P: FnMut(crate::download::DownloadProgress),
{
    let target = parse_nxm(url)?;
    let target_json = serde_json::to_value(&target).map_err(CoreError::from)?;
    let client = NexusClient::from_config().map_err(map_nexus_error)?;
    match target {
        NxmTarget::Mod {
            domain,
            mod_id,
            file_id,
            key,
            expires,
            user_id,
        } => {
            let game = games::game_from_domain(&domain)
                .ok_or_else(|| Error::Invalid(format!("unsupported game domain '{domain}'")))?;
            if let Some(name) = profile_name {
                let profile = store.load_profile(name)?;
                if profile.game != game {
                    return Err(Error::Invalid(format!(
                        "profile '{name}' is for game '{}', link is for '{}'",
                        profile.game, game
                    )));
                }
            }
            let credentials = match (key, expires, user_id) {
                (Some(key), Some(expires), Some(user_id)) => Some(NxmCredentials {
                    key,
                    expires,
                    user_id,
                }),
                _ => None,
            };
            let download = download_mod_file_with_progress(
                store,
                &client,
                &domain,
                mod_id,
                file_id,
                credentials.as_ref(),
                None,
                &mut progress,
            )?;
            progress(crate::download::DownloadProgress {
                phase: format!("Installing archive {}", download.file_name),
                file_name: Some(download.file_name.clone()),
                downloaded: download.bytes,
                total: Some(download.bytes),
            });
            let mut record = store.add_archive_with_source(
                std::path::Path::new(&download.path),
                None,
                Some(NexusRef {
                    game: game.to_owned(),
                    mod_id,
                    file_id,
                    file_name: Some(download.file_name.clone()),
                    collection: None,
                }),
            )?;
            // Best effort: remember the real Nexus mod-page category and map it
            // to a load-order category when the mod has no explicit category yet.
            if let Some(game_id) = games::nexus_game_id(game)
                && let Ok(Some(category)) = client.mod_category(game_id, mod_id)
                && let Ok(updated) = store.set_nexus_category(&record.record.id, &category)
            {
                record.record = updated;
            }
            let mut enabled_in = None;
            if let Some(name) = profile_name {
                store.enable_mod(name, &record.record.id)?;
                enabled_in = Some(name.to_owned());
            }
            let fomod_hint = record.record.fomod.as_ref().and_then(|f| {
                f.auto_selected.then(|| {
                    format!(
                        "FOMOD '{}' installed with default options{}. Reconfigure with `modsmith mods configure {} --fomod-choices <file.json>` if the mod has no in-game settings menu.",
                        f.module_name,
                        f.reason.as_deref().map(|r| format!(" ({r})")).unwrap_or_default(),
                        record.record.id
                    )
                })
            });
            Ok(serde_json::json!({
                "target": target_json,
                "download": download,
                "created": record.created,
                "mod": record.record,
                "enabled_in": enabled_in,
                "fomod_hint": fomod_hint,
            }))
        }
        NxmTarget::Collection { domain, slug, revision } => {
            let profile_name = profile_name.ok_or_else(|| {
                Error::Invalid("collection nxm links need --profile <name>".to_owned())
            })?;
            let profile = store.load_profile(profile_name)?;
            if games::nexus_domain(&profile.game) != Some(domain.as_str()) {
                return Err(Error::Invalid(format!(
                    "profile '{profile_name}' is for '{}', link is for '{domain}'",
                    profile.game
                )));
            }
            let report = collections::install_collection(
                store,
                &client,
                &slug,
                revision,
                profile_name,
                false,
                false,
                None,
            )?;
            Ok(serde_json::json!({"target": target_json, "collection": report}))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_mod_links_with_credentials() {
        let target = parse_nxm(
            "nxm://cyberpunk2077/mods/36600/files/171246?key=abc%2F123&expires=1700000000&user_id=42",
        )
        .unwrap();
        assert_eq!(
            target,
            NxmTarget::Mod {
                domain: "cyberpunk2077".to_owned(),
                mod_id: 36600,
                file_id: 171246,
                key: Some("abc/123".to_owned()),
                expires: Some("1700000000".to_owned()),
                user_id: Some("42".to_owned()),
            }
        );
    }

    #[test]
    fn parses_collection_links() {
        let target = parse_nxm("nxm://cyberpunk2077/collections/iszwwe/revisions/484").unwrap();
        assert_eq!(
            target,
            NxmTarget::Collection {
                domain: "cyberpunk2077".to_owned(),
                slug: "iszwwe".to_owned(),
                revision: Some(484),
            }
        );
        let latest = parse_nxm("nxm://fallout4/collections/abcdef").unwrap();
        assert!(matches!(latest, NxmTarget::Collection { revision: None, .. }));
    }

    #[test]
    fn rejects_non_nxm_and_bad_paths() {
        assert!(matches!(
            parse_nxm("https://example.com/mods/1/files/2"),
            Err(Error::Invalid(_))
        ));
        assert!(matches!(
            parse_nxm("nxm://fallout4/mods/notanumber/files/2"),
            Err(Error::Invalid(_))
        ));
        assert!(matches!(
            parse_nxm("nxm://fallout4/something/else"),
            Err(Error::Invalid(_))
        ));
    }
}
