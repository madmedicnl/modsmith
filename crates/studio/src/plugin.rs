use std::collections::BTreeMap;
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::StudioError;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PluginInfo {
    pub path: String,
    pub is_master: bool,
    pub is_light: bool,
    pub flags: u32,
    pub masters: Vec<String>,
    pub total_records: usize,
    pub record_signatures: BTreeMap<String, usize>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RecordField {
    pub signature: String,
    pub size: usize,
    pub hex: String,
    pub text: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PluginRecord {
    pub signature: String,
    pub form_id: u32,
    pub flags: u32,
    pub fields: Vec<RecordField>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CarrierEslReport {
    pub path: String,
    pub bytes: usize,
    pub is_master: bool,
    pub is_light: bool,
    pub masters: Vec<String>,
}

fn u32_at(bytes: &[u8], offset: usize) -> Option<u32> {
    let slice = bytes.get(offset..offset + 4)?;
    Some(u32::from_le_bytes([slice[0], slice[1], slice[2], slice[3]]))
}

fn cstr(bytes: &[u8]) -> String {
    let end = bytes.iter().position(|b| *b == 0).unwrap_or(bytes.len());
    String::from_utf8_lossy(&bytes[..end]).into_owned()
}

fn scan_group(bytes: &[u8], start: usize, end: usize, out: &mut BTreeMap<String, usize>) -> Result<(), StudioError> {
    let mut offset = start;
    let limit = end.min(bytes.len());
    while offset + 4 <= limit {
        let sig = &bytes[offset..offset + 4];
        if sig == b"GRUP" {
            if offset + 24 > limit {
                return Err(StudioError::Invalid("truncated GRUP header".to_owned()));
            }
            let group_size = u32_at(bytes, offset + 4).ok_or_else(|| StudioError::Invalid("bad group size".to_owned()))? as usize;
            if group_size < 24 || offset + group_size > limit {
                return Err(StudioError::Invalid(format!("bad GRUP size {group_size}")));
            }
            scan_group(bytes, offset + 24, offset + group_size, out)?;
            offset += group_size;
        } else {
            if offset + 24 > limit {
                return Err(StudioError::Invalid("truncated record header".to_owned()));
            }
            let data_size = u32_at(bytes, offset + 4).ok_or_else(|| StudioError::Invalid("bad record size".to_owned()))? as usize;
            let sig_str = String::from_utf8_lossy(sig).into_owned();
            *out.entry(sig_str).or_insert(0) += 1;
            let next = offset + 24 + data_size;
            if next > limit {
                return Err(StudioError::Invalid("record overruns group".to_owned()));
            }
            offset = next;
        }
    }
    Ok(())
}

/// Inspect a Bethesda plugin (ESP/ESM/ESL): header flags, masters and record
/// signature counts (read-only).
pub fn inspect_plugin(path: &Path) -> Result<PluginInfo, StudioError> {
    let bytes = std::fs::read(path)?;
    if bytes.len() < 24 || &bytes[0..4] != b"TES4" {
        return Err(StudioError::Invalid(format!("{} is not a TES4 plugin", path.display())));
    }
    let flags = u32_at(&bytes, 8).ok_or_else(|| StudioError::Invalid("truncated TES4 header".to_owned()))?;
    let data_size = u32_at(&bytes, 4).ok_or_else(|| StudioError::Invalid("truncated TES4 header".to_owned()))? as usize;
    let data_end = 24 + data_size;
    if data_end > bytes.len() {
        return Err(StudioError::Invalid("TES4 header data overruns file".to_owned()));
    }
    let mut masters = Vec::new();
    let mut offset = 24usize;
    while offset + 6 <= data_end {
        let sig = &bytes[offset..offset + 4];
        let size = u16::from_le_bytes([bytes[offset + 4], bytes[offset + 5]]) as usize;
        let field_start = offset + 6;
        let field_end = field_start + size;
        if field_end > data_end {
            break;
        }
        if sig == b"MAST" {
            masters.push(cstr(&bytes[field_start..field_end]));
        }
        offset = field_end;
    }
    let mut signatures = BTreeMap::new();
    scan_group(&bytes, data_end, bytes.len(), &mut signatures)?;
    let total_records = signatures.values().sum();
    Ok(PluginInfo {
        path: path.display().to_string(),
        is_master: flags & 0x1 != 0,
        is_light: flags & 0x200 != 0,
        flags,
        masters,
        total_records,
        record_signatures: signatures,
    })
}

fn collect_records(
    bytes: &[u8],
    start: usize,
    end: usize,
    signature_filter: &[u8; 4],
    limit: usize,
    out: &mut Vec<(u32, usize, usize)>,
) {
    let mut offset = start;
    let limit_end = end.min(bytes.len());
    while offset + 4 <= limit_end && out.len() < limit {
        let sig = &bytes[offset..offset + 4];
        if sig == b"GRUP" {
            if offset + 24 > limit_end {
                break;
            }
            let Some(group_size) = u32_at(bytes, offset + 4) else {
                break;
            };
            let group_size = group_size as usize;
            if group_size < 24 || offset + group_size > limit_end {
                break;
            }
            collect_records(bytes, offset + 24, offset + group_size, signature_filter, limit, out);
            offset += group_size;
        } else {
            if offset + 24 > limit_end {
                break;
            }
            let Some(data_size) = u32_at(bytes, offset + 4) else {
                break;
            };
            let data_size = data_size as usize;
            let form_id = u32_at(bytes, offset + 12).unwrap_or(0);
            let next = offset + 24 + data_size;
            if next > limit_end {
                break;
            }
            if sig == signature_filter {
                out.push((form_id, offset, next));
            }
            offset = next;
        }
    }
}

/// Dump raw subrecords of records with `signature` (e.g. `ARMO`, `ARMA`, `COBJ`).
pub fn dump_plugin_records(
    path: &Path,
    signature: &str,
    limit: usize,
) -> Result<Vec<PluginRecord>, StudioError> {
    let bytes = std::fs::read(path)?;
    if bytes.len() < 24 || &bytes[0..4] != b"TES4" {
        return Err(StudioError::Invalid(format!("{} is not a TES4 plugin", path.display())));
    }
    let data_size = u32_at(&bytes, 4).ok_or_else(|| StudioError::Invalid("truncated TES4 header".to_owned()))? as usize;
    let data_end = 24 + data_size;
    let sig_bytes: [u8; 4] = signature
        .as_bytes()
        .try_into()
        .map_err(|_| StudioError::Invalid("record signature must be 4 characters".to_owned()))?;
    let mut raw = Vec::new();
    collect_records(&bytes, data_end, bytes.len(), &sig_bytes, limit, &mut raw);
    let mut records = Vec::new();
    for (form_id, offset, end) in raw {
        let flags = u32_at(&bytes, offset + 8).unwrap_or(0);
        let mut fields = Vec::new();
        let mut field_offset = offset + 24;
        while field_offset + 6 <= end {
            let field_sig = String::from_utf8_lossy(&bytes[field_offset..field_offset + 4]).into_owned();
            let size = u16::from_le_bytes([bytes[field_offset + 4], bytes[field_offset + 5]]) as usize;
            let data_start = field_offset + 6;
            if data_start + size > end {
                break;
            }
            let data = &bytes[data_start..data_start + size];
            let text = if !data.is_empty()
                && data.iter().all(|b| *b == 0 || (32..127).contains(b))
            {
                Some(cstr(data))
            } else {
                None
            };
            let hex: String = data.iter().take(32).map(|b| format!("{b:02x}")).collect::<Vec<_>>().join(" ");
            fields.push(RecordField {
                signature: field_sig,
                size,
                hex,
                text,
            });
            field_offset = data_start + size;
        }
        records.push(PluginRecord {
            signature: signature.to_owned(),
            form_id,
            flags,
            fields,
        });
    }
    Ok(records)
}

/// Write a minimal Fallout 4 light-master carrier plugin (`.esl`). A carrier
/// plugin has no records; it exists to give the game a plugin slot (e.g. to
/// auto-load a same-named BA2 archive or as a base for later records).
pub fn write_carrier_esl(
    out_path: &Path,
    author: Option<&str>,
    description: Option<&str>,
) -> Result<CarrierEslReport, StudioError> {
    let bytes = if author.is_none() && description.is_none() {
        esl_writer::carrier_plugin(esl_writer::Game::Fallout4)
    } else {
        let mut plugin = esl_writer::Plugin::new(esl_writer::Game::Fallout4);
        if let Some(author) = author {
            plugin = plugin.author(author);
        }
        if let Some(description) = description {
            plugin = plugin.description(description);
        }
        plugin
            .to_bytes()
            .map_err(|e| StudioError::Invalid(format!("carrier ESL write failed: {e}")))?
    };
    if let Some(parent) = out_path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::write(out_path, &bytes)?;
    let info = inspect_plugin(out_path)?;
    Ok(CarrierEslReport {
        path: out_path.display().to_string(),
        bytes: bytes.len(),
        is_master: info.is_master,
        is_light: info.is_light,
        masters: info.masters,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn carrier_esl_roundtrip() {
        let tmp = std::env::temp_dir().join(format!("modsmith-esl-test-{}.esl", std::process::id()));
        let report = write_carrier_esl(&tmp, Some("ModSmith"), Some("test carrier")).unwrap();
        assert!(report.is_master && report.is_light);
        assert!(report.bytes > 24);
        let info = inspect_plugin(&tmp).unwrap();
        assert!(info.is_light);
        assert_eq!(info.masters.len(), 0);
        let _ = std::fs::remove_file(&tmp);
    }
}
