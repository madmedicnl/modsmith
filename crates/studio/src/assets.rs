use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::StudioError;
use crate::nif::NifFile;

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct AssetBundleReport {
    pub referenced: usize,
    pub copied: Vec<String>,
    pub missing: Vec<String>,
}

/// Resolve a relative path under `base` matching existing directory/file names
/// case-insensitively (exact match first), like Windows/Proton does.
fn resolve_ci(base: &Path, rel: &str) -> Option<PathBuf> {
    let mut current = base.to_path_buf();
    for component in rel.split('/').filter(|c| !c.is_empty() && *c != ".") {
        if !current.is_dir() {
            return None;
        }
        let entries = std::fs::read_dir(&current).ok()?;
        let mut exact = None;
        let mut insensitive = None;
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if name == component {
                exact = Some(name);
                break;
            }
            if insensitive.is_none() && name.eq_ignore_ascii_case(component) {
                insensitive = Some(name);
            }
        }
        let chosen = exact.or(insensitive)?;
        current.push(chosen);
    }
    current.is_file().then_some(current)
}

/// Copy the texture files referenced by the NIF's shaders from `search_dirs`
/// into `dest_data_root`, preserving Data-relative paths. Missing files are
/// reported (common when the source mod packs assets in BA2 archives).
pub fn bundle_nif_textures(
    nif_path: &Path,
    dest_data_root: &Path,
    search_dirs: &[PathBuf],
) -> Result<AssetBundleReport, StudioError> {
    let nif = NifFile::open(nif_path)?;
    let textures = nif.all_texture_paths()?;
    let mut report = AssetBundleReport {
        referenced: textures.len(),
        ..Default::default()
    };
    for texture in textures {
        let normalized = texture.replace('\\', "/");
        let trimmed = normalized.trim_start_matches('/').to_owned();
        let rel = if trimmed.to_ascii_lowercase().starts_with("data/") {
            trimmed[5..].to_owned()
        } else {
            trimmed.clone()
        };
        if rel.is_empty() {
            continue;
        }
        if report
            .copied
            .iter()
            .any(|existing| existing.eq_ignore_ascii_case(&rel))
            || report
                .missing
                .iter()
                .any(|existing| existing.eq_ignore_ascii_case(&rel))
        {
            continue;
        }
        let found = search_dirs
            .iter()
            .find_map(|dir| resolve_ci(dir, &rel))
            .or_else(|| resolve_ci(dest_data_root, &rel));
        match found {
            Some(source) => {
                let dest = dest_data_root.join(&rel);
                if let Some(parent) = dest.parent() {
                    std::fs::create_dir_all(parent)?;
                }
                std::fs::copy(&source, &dest)?;
                report.copied.push(rel);
            }
            None => report.missing.push(rel),
        }
    }
    report.copied.sort();
    report.missing.sort();
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_paths_case_insensitively() {
        let tmp = std::env::temp_dir().join(format!("modsmith-assets-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(tmp.join("Textures/Actors")).unwrap();
        std::fs::write(tmp.join("Textures/Actors/Body.DDS"), b"dds").unwrap();
        let found = resolve_ci(&tmp, "textures/actors/body.dds").unwrap();
        assert!(found.is_file());
        assert!(resolve_ci(&tmp, "textures/missing.dds").is_none());
        let _ = std::fs::remove_dir_all(&tmp);
    }
}
