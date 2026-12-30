use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::error::{Error, Result};
use crate::hash::{md5_file, sha256_file};
use crate::nexus::{NexusClient, NexusError};
use crate::store::Store;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NxmCredentials {
    pub key: String,
    pub expires: String,
    pub user_id: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct ModDownload {
    pub path: String,
    pub file_name: String,
    pub bytes: u64,
    pub sha256: String,
    pub md5: String,
    pub reused: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DownloadEntry {
    pub path: String,
    pub relative_path: String,
    pub bytes: u64,
}

pub fn map_nexus_error(error: NexusError) -> Error {
    match error {
        NexusError::MissingKey(_) | NexusError::KeyFile { .. } => Error::Invalid(error.to_string()),
        NexusError::Http { status: 404, .. } => Error::NotFound(error.to_string()),
        NexusError::Http { status: 403, .. } => Error::Other(format!(
            "Nexus refused the request (Premium or valid nxm key required?): {error}"
        )),
        NexusError::Api(message) if message.contains("not found") => Error::NotFound(message),
        other => Error::Other(other.to_string()),
    }
}

pub fn sanitize_filename(name: &str) -> String {
    let mut out = String::with_capacity(name.len());
    for ch in name.chars() {
        if ch.is_ascii_alphanumeric() || matches!(ch, '.' | '-' | '_' | ' ') {
            out.push(ch);
        } else {
            out.push('_');
        }
    }
    let trimmed = out.trim().trim_matches('.');
    if trimmed.is_empty() {
        "download.bin".to_owned()
    } else {
        trimmed.to_owned()
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct DownloadProgress {
    pub phase: String,
    pub file_name: Option<String>,
    pub downloaded: u64,
    pub total: Option<u64>,
}

/// Download a pinned Nexus mod file into `<data>/downloads/<domain>/<mod_id>/<file>`.
/// Reuses an existing verified file. Returns the download details.
pub fn download_mod_file(
    store: &Store,
    client: &NexusClient,
    domain: &str,
    mod_id: u64,
    file_id: u64,
    credentials: Option<&NxmCredentials>,
    expected_md5: Option<&str>,
) -> Result<ModDownload> {
    download_mod_file_with_progress(
        store,
        client,
        domain,
        mod_id,
        file_id,
        credentials,
        expected_md5,
        |_| {},
    )
}

/// Same as [`download_mod_file`], reporting phase and byte progress to `progress`.
#[allow(clippy::too_many_arguments)]
pub fn download_mod_file_with_progress<P>(
    store: &Store,
    client: &NexusClient,
    domain: &str,
    mod_id: u64,
    file_id: u64,
    credentials: Option<&NxmCredentials>,
    expected_md5: Option<&str>,
    mut progress: P,
) -> Result<ModDownload>
where
    P: FnMut(DownloadProgress),
{
    progress(DownloadProgress {
        phase: "Resolving Nexus file info".to_owned(),
        file_name: None,
        downloaded: 0,
        total: None,
    });
    let info = client
        .file_info(domain, mod_id, file_id)
        .map_err(map_nexus_error)?;
    let fallback = format!("{domain}-{mod_id}-{file_id}.bin");
    let raw_name = if info.file_name.trim().is_empty() {
        &fallback
    } else {
        &info.file_name
    };
    let file_name = sanitize_filename(raw_name);
    let expected_md5 = expected_md5
        .map(str::to_owned)
        .or_else(|| info.md5.clone())
        .map(|m| m.to_ascii_lowercase());
    let dir = store
        .ensure_downloads_dir()?
        .join(domain)
        .join(mod_id.to_string());
    let dest = dir.join(&file_name);

    let matches_existing = |path: &PathBuf| -> bool {
        if !path.is_file() {
            return false;
        }
        match &expected_md5 {
            Some(want) => md5_file(path).map(|got| got == *want).unwrap_or(false),
            None => std::fs::metadata(path).map(|m| m.len() > 0).unwrap_or(false),
        }
    };

    let reused = matches_existing(&dest);
    if reused {
        progress(DownloadProgress {
            phase: format!("Using verified cached download {file_name}"),
            file_name: Some(file_name.clone()),
            downloaded: std::fs::metadata(&dest).map(|m| m.len()).unwrap_or(0),
            total: std::fs::metadata(&dest).map(|m| m.len()).ok(),
        });
    }
    if !reused {
        std::fs::create_dir_all(&dir)?;
        progress(DownloadProgress {
            phase: format!("Requesting download link for {file_name}"),
            file_name: Some(file_name.clone()),
            downloaded: 0,
            total: None,
        });
        let links = client
            .download_links(
                domain,
                mod_id,
                file_id,
                credentials.map(|c| (c.key.as_str(), c.expires.as_str(), c.user_id.as_str())),
            )
            .map_err(map_nexus_error)?;
        let mut last_error = None;
        let mut downloaded = false;
        for link in &links {
            if !link.uri.starts_with("https://") && !link.uri.starts_with("http://") {
                continue;
            }
            let tmp = dir.join(format!("{file_name}.download"));
            let _ = std::fs::remove_file(&tmp);
            match client.download_to_file_with_progress(&link.uri, &tmp, |downloaded, total| {
                progress(DownloadProgress {
                    phase: format!("Downloading {file_name}"),
                    file_name: Some(file_name.clone()),
                    downloaded,
                    total,
                })
            }) {
                Ok(()) => {
                    progress(DownloadProgress {
                        phase: format!("Verifying {file_name}"),
                        file_name: Some(file_name.clone()),
                        downloaded: std::fs::metadata(&tmp).map(|m| m.len()).unwrap_or(0),
                        total: std::fs::metadata(&tmp).ok().map(|m| m.len()),
                    });
                    if let Some(want) = &expected_md5 {
                        let got = md5_file(&tmp)?;
                        if got != *want {
                            let _ = std::fs::remove_file(&tmp);
                            return Err(Error::Other(format!(
                                "checksum mismatch for {file_name}: expected md5 {want}, got {got}"
                            )));
                        }
                    }
                    std::fs::rename(&tmp, &dest)?;
                    downloaded = true;
                    break;
                }
                Err(error) => {
                    let _ = std::fs::remove_file(&tmp);
                    last_error = Some(error);
                }
            }
        }
        if !downloaded {
            let message = last_error
                .map(|e| e.to_string())
                .unwrap_or_else(|| "no usable download link".to_owned());
            return Err(Error::Other(format!("download failed for {file_name}: {message}")));
        }
    }

    let bytes = std::fs::metadata(&dest)?.len();
    let sha256 = sha256_file(&dest)?;
    let md5 = md5_file(&dest)?;
    Ok(ModDownload {
        path: dest.display().to_string(),
        file_name,
        bytes,
        sha256,
        md5,
        reused,
    })
}


/// List files below `<data>/downloads`, skipping in-progress `.download` temp files.
pub fn list_downloads(store: &Store) -> Result<Vec<DownloadEntry>> {
    let root = store.downloads_dir();
    if !root.is_dir() {
        return Ok(Vec::new());
    }
    let mut entries = Vec::new();
    for entry in walkdir::WalkDir::new(&root)
        .min_depth(1)
        .into_iter()
        .filter_map(|entry| entry.ok())
    {
        if !entry.file_type().is_file() {
            continue;
        }
        let path = entry.path();
        if path
            .file_name()
            .and_then(|name| name.to_str())
            .is_some_and(|name| name.ends_with(".download"))
        {
            continue;
        }
        let bytes = entry.metadata().map(|meta| meta.len()).unwrap_or(0);
        let relative_path = path
            .strip_prefix(&root)
            .unwrap_or(path)
            .to_string_lossy()
            .replace('\\', "/");
        entries.push(DownloadEntry {
            path: path.display().to_string(),
            relative_path,
            bytes,
        });
    }
    entries.sort_by(|a, b| {
        a.relative_path
            .to_ascii_lowercase()
            .cmp(&b.relative_path.to_ascii_lowercase())
    });
    Ok(entries)
}

/// Delete one downloaded archive, refusing paths outside `<data>/downloads`.
pub fn delete_download_file(store: &Store, path: &Path) -> Result<()> {
    let root = store.downloads_dir();
    let root_canon = std::fs::canonicalize(&root)
        .map_err(|_| Error::NotFound(format!("downloads directory {}", root.display())))?;
    let target = std::fs::canonicalize(path)?;
    if target == root_canon || !target.starts_with(&root_canon) {
        return Err(Error::Invalid(format!(
            "refusing to delete outside downloads dir: {}",
            path.display()
        )));
    }
    if !target.is_file() {
        return Err(Error::NotFound(format!("download {}", path.display())));
    }
    std::fs::remove_file(&target)?;
    let mut current = target.parent();
    while let Some(dir) = current {
        if dir == root_canon.as_path() {
            break;
        }
        if std::fs::remove_dir(dir).is_ok() {
            current = dir.parent();
        } else {
            break;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lists_and_safely_deletes_downloads() {
        let tmp = tempfile::tempdir().unwrap();
        let store = Store::open(tmp.path()).unwrap();
        let nested = store.downloads_dir().join("fallout4").join("123");
        std::fs::create_dir_all(&nested).unwrap();
        let archive = nested.join("pack.zip");
        std::fs::write(&archive, b"abc").unwrap();
        std::fs::write(nested.join("partial.download"), b"x").unwrap();
        let entries = list_downloads(&store).unwrap();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].relative_path, "fallout4/123/pack.zip");
        assert_eq!(entries[0].bytes, 3);

        let outside = tmp.path().join("outside.txt");
        std::fs::write(&outside, b"keep").unwrap();
        assert!(matches!(
            delete_download_file(&store, &outside),
            Err(Error::Invalid(_))
        ));
        delete_download_file(&store, &archive).unwrap();
        assert!(!archive.exists());
        assert!(nested.join("partial.download").exists());
        std::fs::remove_file(nested.join("partial.download")).unwrap();
        let lone = store.downloads_dir().join("fallout4").join("456");
        std::fs::create_dir_all(&lone).unwrap();
        std::fs::write(lone.join("two.zip"), b"12").unwrap();
        delete_download_file(&store, &lone.join("two.zip")).unwrap();
        assert!(!lone.exists());
        assert!(list_downloads(&store).unwrap().is_empty());
    }
}
