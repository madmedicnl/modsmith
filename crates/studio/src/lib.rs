pub mod assets;
pub mod batch;
pub mod convert;
pub mod dds;
pub mod font;
pub mod import;
pub mod itemsort;
pub mod mashup;
pub mod materials;
pub mod menu;
pub mod menu_repair;
pub mod morph;
pub mod nif;
pub mod osd;
pub mod plugin;
pub mod precombine_build;
pub mod render;
pub mod settlement_helper;
pub mod settlement_patch;
pub mod slider;
pub mod tri;
pub mod weights;

use std::path::Path;

/// Errors raised by the native Studio core (BodySlide/Outfit Studio formats).
#[derive(Debug, thiserror::Error)]
pub enum StudioError {
    #[error("invalid Studio input: {0}")]
    Invalid(String),
    #[error("Studio I/O error: {0}")]
    Io(String),
    #[error(transparent)]
    Osd(#[from] OsdError),
    #[error(transparent)]
    Nif(#[from] nif::NifError),
}

impl From<std::io::Error> for StudioError {
    fn from(error: std::io::Error) -> Self {
        StudioError::Io(error.to_string())
    }
}

#[derive(Debug, thiserror::Error)]
pub enum OsdError {
    #[error("not a BodySlide OSD v1 file (bad header)")]
    BadHeader,
    #[error("unsupported OSD version {0}")]
    UnsupportedVersion(u32),
    #[error("truncated OSD file while reading {0}")]
    Truncated(&'static str),
    #[error("OSD I/O error: {0}")]
    Io(String),
}

impl From<std::io::Error> for OsdError {
    fn from(error: std::io::Error) -> Self {
        OsdError::Io(error.to_string())
    }
}

pub fn read_text_lossy(path: &Path) -> Result<String, StudioError> {
    let bytes = std::fs::read(path)?;
    if bytes.starts_with(&[0xFF, 0xFE]) || bytes.starts_with(&[0xFE, 0xFF]) {
        // UTF-16 XML is rare for slider sets but decode it just in case.
        let big = bytes.starts_with(&[0xFE, 0xFF]);
        let units = bytes[2..].as_chunks::<2>().0.iter().map(|pair| {
            if big {
                u16::from_be_bytes(*pair)
            } else {
                u16::from_le_bytes(*pair)
            }
        });
        return char::decode_utf16(units)
            .collect::<Result<String, _>>()
            .map_err(|_| StudioError::Invalid("invalid UTF-16 text file".to_owned()));
    }
    let bytes = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(&bytes);
    String::from_utf8(bytes.to_vec())
        .map_err(|e| StudioError::Invalid(format!("text file is not valid UTF-8: {e}")))
}
