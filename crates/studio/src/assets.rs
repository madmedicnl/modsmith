use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use std::collections::HashMap;

use ba2::fo4::{Archive, ArchiveKey, FileWriteOptions};
use ba2::prelude::*;
use ba2::ByteSlice;

use crate::StudioError;
use crate::nif::NifFile;

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct AssetBundleReport {
    pub referenced: usize,
    pub copied: Vec<String>,
    pub copied_from_ba2: Vec<String>,
    pub missing: Vec<String>,
}

struct Ba2Source {
    archive: Archive<'static>,
    options: FileWriteOptions,
    keys: HashMap<String, ArchiveKey<'static>>,
}

impl Ba2Source {
    fn open(path: &Path) -> Result<Self, StudioError> {
        let (archive, meta) = Archive::read(path)
            .map_err(|e| StudioError::Invalid(format!("cannot read BA2 {}: {e}", path.display())))?;
        let options: FileWriteOptions = meta.into();
        let mut keys = HashMap::new();
        for key in archive.keys() {
            let name = key.name().to_str_lossy().replace('\\', "/").to_ascii_lowercase();
            keys.insert(name, key.clone());
        }
        Ok(Self {
            archive,
            options,
            keys,
        })
    }

    fn extract(&self, rel: &str, dest: &Path) -> Result<bool, StudioError> {
        let Some(bytes) = self.read_bytes(rel)? else {
            return Ok(false);
        };
        if let Some(parent) = dest.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::write(dest, bytes)?;
        Ok(true)
    }

    fn read_bytes(&self, rel: &str) -> Result<Option<Vec<u8>>, StudioError> {
        let normalized = rel.replace('\\', "/");
        let lower = normalized.to_ascii_lowercase();
        let key = if let Some(key) = self.keys.get(&lower) {
            key.clone()
        } else {
            ArchiveKey::from(normalized.as_bytes())
        };
        let Some(file) = self.archive.get(&key) else {
            return Ok(None);
        };
        let mut out = Vec::new();
        file.write(&mut out, &self.options)
            .map_err(|e| StudioError::Io(format!("reading {rel} from BA2: {e}")))?;
        Ok(Some(out))
    }
}

/// Search loose directories and FO4 BA2 archives for a Data-relative asset
/// (case-insensitive) and return its bytes.
pub struct AssetResolver {
    dirs: Vec<PathBuf>,
    ba2: Vec<Ba2Source>,
}

impl AssetResolver {
    pub fn new(dirs: &[PathBuf], ba2_paths: &[PathBuf]) -> Result<Self, StudioError> {
        let mut ba2 = Vec::new();
        for path in ba2_paths {
            ba2.push(Ba2Source::open(path)?);
        }
        Ok(Self {
            dirs: dirs.to_vec(),
            ba2,
        })
    }

    pub fn read(&self, rel: &str) -> Result<Option<Vec<u8>>, StudioError> {
        let normalized = rel.replace('\\', "/");
        let trimmed = normalized.trim_start_matches('/');
        let rel = if trimmed
            .get(..5)
            .is_some_and(|head| head.eq_ignore_ascii_case("data/"))
        {
            &trimmed[5..]
        } else {
            trimmed
        };
        if rel.is_empty() {
            return Ok(None);
        }
        if let Some(path) = self.dirs.iter().find_map(|dir| resolve_ci(dir, rel)) {
            // Files may be hardlinked or read while the game is running; read directly.
            return Ok(Some(std::fs::read(path)?));
        }
        for source in &self.ba2 {
            if let Some(bytes) = source.read_bytes(rel)? {
                return Ok(Some(bytes));
            }
        }
        Ok(None)
    }
}

/// Extract one Data-relative file from a FO4 BA2 archive (GNRL/DX10).
pub fn extract_asset_from_ba2(ba2_path: &Path, rel: &str, dest: &Path) -> Result<bool, StudioError> {
    let source = Ba2Source::open(ba2_path)?;
    source.extract(rel, dest)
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
    ba2_paths: &[PathBuf],
) -> Result<AssetBundleReport, StudioError> {
    let nif = NifFile::open(nif_path)?;
    let textures = nif.all_texture_paths()?;
    let ba2_sources: Vec<Ba2Source> = ba2_paths
        .iter()
        .map(|path| Ba2Source::open(path))
        .collect::<Result<_, _>>()?;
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
            None => {
                let dest = dest_data_root.join(&rel);
                let mut extracted = false;
                for source in &ba2_sources {
                    if source.extract(&rel, &dest)? {
                        extracted = true;
                        break;
                    }
                }
                if extracted {
                    report.copied.push(rel.clone());
                    report.copied_from_ba2.push(rel);
                } else {
                    report.missing.push(rel);
                }
            }
        }
    }
    report.copied.sort();
    report.copied_from_ba2.sort();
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

    #[test]
    fn resolver_reads_loose_texture() {
        let tmp = std::env::temp_dir().join(format!("modsmith-resolver-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(tmp.join("Textures/Actors")).unwrap();
        std::fs::write(tmp.join("Textures/Actors/Body.DDS"), b"dds-bytes").unwrap();
        let resolver = AssetResolver::new(std::slice::from_ref(&tmp), &[]).unwrap();
        assert_eq!(
            resolver.read("textures\\actors\\body.dds").unwrap().as_deref(),
            Some(b"dds-bytes".as_slice())
        );
        assert!(resolver.read("textures/missing.dds").unwrap().is_none());
        let _ = std::fs::remove_dir_all(&tmp);
    }
}


#[cfg(test)]
mod ba2_tests {
    use super::*;
    use ba2::fo4::{ArchiveOptions, Chunk, File};

    #[test]
    fn extracts_asset_from_generated_ba2() {
        let tmp = std::env::temp_dir().join(format!("modsmith-ba2-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp).unwrap();
        let ba2_path = tmp.join("test.ba2");
        let chunk = Chunk::from_decompressed(b"DDS-test-bytes");
        let file: File = [chunk].into_iter().collect();
        let key: ArchiveKey = b"textures/test/body_d.dds".as_slice().into();
        let archive: Archive = [(key, file)].into_iter().collect();
        let mut out = std::fs::File::create(&ba2_path).unwrap();
        archive.write(&mut out, &ArchiveOptions::default()).unwrap();
        drop(out);
        let dest = tmp.join("out/body_d.dds");
        let extracted = extract_asset_from_ba2(&ba2_path, "textures/test/body_d.dds", &dest).unwrap();
        assert!(extracted);
        assert_eq!(std::fs::read(&dest).unwrap(), b"DDS-test-bytes");
        let missing = extract_asset_from_ba2(&ba2_path, "textures/none.dds", &dest).unwrap();
        assert!(!missing);
        let _ = std::fs::remove_dir_all(&tmp);
    }
}
