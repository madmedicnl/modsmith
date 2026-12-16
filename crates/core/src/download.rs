use std::path::PathBuf;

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
    let dir = store.downloads_dir().join(domain).join(mod_id.to_string());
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
    if !reused {
        std::fs::create_dir_all(&dir)?;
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
            match client.download_to_file(&link.uri, &tmp) {
                Ok(()) => {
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
