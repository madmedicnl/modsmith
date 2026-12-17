use std::fs::File;
use std::io::{BufReader, Read};
use std::path::{Component, Path, PathBuf};
use std::process::Command;

use crate::error::{Error, Result};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ArchiveKind {
    Zip,
    SevenZip,
    Rar,
}

impl ArchiveKind {
    pub fn as_str(self) -> &'static str {
        match self {
            ArchiveKind::Zip => "zip",
            ArchiveKind::SevenZip => "7z",
            ArchiveKind::Rar => "rar",
        }
    }
}

pub fn detect_kind(path: &Path) -> Result<ArchiveKind> {
    let mut file = File::open(path).map_err(|_| Error::NotFound(path.display().to_string()))?;
    let mut magic = [0u8; 8];
    let read = file.read(&mut magic)?;
    let magic = &magic[..read];
    if magic.starts_with(b"PK\x03\x04") || magic.starts_with(b"PK\x05\x06") {
        return Ok(ArchiveKind::Zip);
    }
    if magic.starts_with(&[0x37, 0x7A, 0xBC, 0xAF, 0x27, 0x1C]) {
        return Ok(ArchiveKind::SevenZip);
    }
    if magic.starts_with(b"Rar!") {
        return Ok(ArchiveKind::Rar);
    }
    match path
        .extension()
        .and_then(|ext| ext.to_str())
        .map(|ext| ext.to_ascii_lowercase())
        .as_deref()
    {
        Some("zip") => Ok(ArchiveKind::Zip),
        Some("7z") => Ok(ArchiveKind::SevenZip),
        Some("rar") => Ok(ArchiveKind::Rar),
        _ => Err(Error::Invalid(format!(
            "unsupported archive format: {}",
            path.display()
        ))),
    }
}

pub fn extract(path: &Path, dest: &Path) -> Result<ArchiveKind> {
    std::fs::create_dir_all(dest)?;
    let kind = detect_kind(path)?;
    match kind {
        ArchiveKind::Zip => extract_zip(path, dest)?,
        ArchiveKind::SevenZip => extract_7z(path, dest)?,
        ArchiveKind::Rar => extract_rar(path, dest)?,
    }
    Ok(kind)
}

/// Turn an archive entry name into a safe relative path, rejecting traversal.
pub(crate) fn safe_relative_path(raw: &str) -> Option<PathBuf> {
    let normalized = raw.replace('\\', "/");
    let mut out = PathBuf::new();
    for component in Path::new(&normalized).components() {
        match component {
            Component::Normal(part) => out.push(part),
            Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => return None,
        }
    }
    if normalized.starts_with('/') {
        return None;
    }
    Some(out)
}

fn is_junk_component(name: &str) -> bool {
    name == "__MACOSX" || name == ".DS_Store"
}

fn extract_zip(path: &Path, dest: &Path) -> Result<()> {
    let file = File::open(path)?;
    let mut archive = zip::ZipArchive::new(BufReader::new(file))
        .map_err(|e| Error::Other(format!("cannot read zip {}: {e}", path.display())))?;
    for index in 0..archive.len() {
        let mut entry = archive
            .by_index(index)
            .map_err(|e| Error::Other(format!("corrupt zip entry {index}: {e}")))?;
        let entry_name = entry
            .name()
            .map_err(|e| Error::Other(format!("bad zip entry name at index {index}: {e}")))?
            .into_owned();
        let Some(relative) =
            safe_relative_path(&entry_name).filter(|p| !p.as_os_str().is_empty())
        else {
            return Err(Error::Invalid(format!(
                "archive entry escapes destination: {entry_name}"
            )));
        };
        if relative.components().any(|c| {
            c.as_os_str()
                .to_str()
                .is_some_and(is_junk_component)
        }) {
            continue;
        }
        let target = dest.join(&relative);
        if entry.is_dir() {
            std::fs::create_dir_all(&target)?;
            continue;
        }
        if let Some(parent) = target.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let mut out = File::create(&target)?;
        std::io::copy(&mut entry, &mut out)?;
    }
    Ok(())
}

fn extract_7z(path: &Path, dest: &Path) -> Result<()> {
    sevenz_rust2::decompress_file(path, dest)
        .map_err(|e| Error::Other(format!("cannot extract 7z {}: {e}", path.display())))?;
    // The 7z crate doesn't filter junk; remove macOS metadata if present.
    let macos = dest.join("__MACOSX");
    if macos.is_dir() {
        std::fs::remove_dir_all(macos)?;
    }
    Ok(())
}

fn extract_rar(path: &Path, dest: &Path) -> Result<()> {
    let status = Command::new("bsdtar")
        .arg("-xf")
        .arg(path)
        .arg("-C")
        .arg(dest)
        .status()
        .map_err(|e| {
            Error::Other(format!(
                "rar extraction needs bsdtar (libarchive) on PATH: {e}"
            ))
        })?;
    if !status.success() {
        return Err(Error::Other(format!(
            "bsdtar failed to extract {} (status {status})",
            path.display()
        )));
    }
    Ok(())
}
