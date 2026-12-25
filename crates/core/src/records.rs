use std::collections::{BTreeMap, HashMap};
use std::collections::HashSet;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

use flate2::read::ZlibDecoder;
use serde::{Deserialize, Serialize};

use crate::error::{Error, Result};
use crate::games;
use crate::plugins::{self, PluginsSyncOptions};
use crate::store::Store;

const RECORD_FLAG_COMPRESSED: u32 = 0x0004_0000;
const RECORD_FLAG_DELETED: u32 = 0x0000_0020;
const RECORD_FLAG_INITIALLY_DISABLED: u32 = 0x0000_0800;

fn is_reference_signature(sig: &[u8; 4]) -> bool {
    matches!(
        sig,
        b"REFR" | b"ACHR" | b"ACRE" | b"PHZD" | b"PGRE" | b"PMIS"
    )
}
const BASE_GAME_PLUGINS: [&str; 8] = [
    "Fallout4.esm",
    "DLCRobot.esm",
    "DLCworkshop01.esm",
    "DLCCoast.esm",
    "DLCworkshop02.esm",
    "DLCworkshop03.esm",
    "DLCNukaWorld.esm",
    "DLCUltraHighResolution.esm",
];

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PluginFileInfo {
    pub order: usize,
    pub name: String,
    pub path: String,
    pub is_master: bool,
    pub is_light: bool,
    pub masters: Vec<String>,
    pub record_count: usize,
    pub size_bytes: u64,
    pub base_game: bool,
    /// Number of providers in this plugin flagged as identical-to-master.
    #[serde(default)]
    pub itm_count: usize,
    /// Number of deleted reference records (UDR candidates) in this plugin.
    #[serde(default)]
    pub udr_count: usize,
    /// Deleted NAVM records (cannot be auto-undeleted safely; manual CK/NAVI repair).
    #[serde(default)]
    pub deleted_navmesh_count: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RecordProvider {
    pub plugin_order: usize,
    pub plugin_name: String,
    pub signature: String,
    pub raw_form_id: u32,
    pub offset: u64,
    pub stored_size: u32,
    pub flags: u32,
    pub compressed: bool,
    pub editor_id: Option<String>,
    pub full_name: Option<String>,
    /// Record data (after decompression) is byte-identical to the owner/master
    /// provider of this record (an ITM / no-op override).
    #[serde(default)]
    pub itm: bool,
    /// Deleted reference record (Deleted flag 0x20 on a reference signature).
    #[serde(default)]
    pub udr: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ConflictRecord {
    /// Canonical record key (`owner:XXXXXX`), master/light/ESL independent.
    pub key: String,
    pub signature: String,
    pub editor_id: Option<String>,
    pub full_name: Option<String>,
    /// Providers in effective load order; the last entry is the winner.
    pub providers: Vec<RecordProvider>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RecordFieldDetail {
    pub signature: String,
    pub size: usize,
    pub preview: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RecordDetail {
    pub signature: String,
    pub raw_form_id: u32,
    pub flags: u32,
    pub compressed: bool,
    pub fields: Vec<RecordFieldDetail>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RawSubrecord {
    pub signature: String,
    pub data: Vec<u8>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RawRecord {
    pub signature: String,
    pub raw_form_id: u32,
    pub flags: u32,
    pub form_version: u16,
    pub compressed: bool,
    pub fields: Vec<RawSubrecord>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RawPluginHeader {
    pub flags: u32,
    pub masters: Vec<String>,
    pub is_master: bool,
    pub is_light: bool,
    /// HEDR record count (0 when absent).
    #[serde(default)]
    pub record_count: u32,
    /// HEDR next object ID used to allocate new records.
    #[serde(default = "default_next_object_id")]
    pub next_object_id: u32,
    #[serde(default)]
    pub author: Option<String>,
    #[serde(default)]
    pub description: Option<String>,
}

fn default_next_object_id() -> u32 {
    1
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct RecordsIndex {
    pub profile: String,
    pub plugins: Vec<PluginFileInfo>,
    pub conflicts: Vec<ConflictRecord>,
    /// Total record headers scanned across active plugins.
    pub scanned_records: usize,
    pub warnings: Vec<String>,
    /// File offsets of deleted reference records (UDR) per plugin order.
    #[serde(default)]
    pub udr_offsets: BTreeMap<usize, Vec<u64>>,
    /// File offsets of deleted NAVM records per plugin order.
    #[serde(default)]
    pub deleted_navmesh_offsets: BTreeMap<usize, Vec<u64>>,
}

struct HeaderInfo {
    flags: u32,
    masters: Vec<String>,
    data_end: usize,
    record_count: u32,
    next_object_id: u32,
    author: Option<String>,
    description: Option<String>,
}

fn u32_at(bytes: &[u8], offset: usize) -> Option<u32> {
    let slice = bytes.get(offset..offset + 4)?;
    Some(u32::from_le_bytes([slice[0], slice[1], slice[2], slice[3]]))
}

fn cstr(bytes: &[u8]) -> String {
    let end = bytes.iter().position(|byte| *byte == 0).unwrap_or(bytes.len());
    decode_bethesda_string(&bytes[..end])
}

/// Decode a Fallout 4 zstring payload without its terminating NUL.
/// Valid UTF-8 is kept as-is, otherwise the bytes are decoded as Windows-1252 so
/// names with curly quotes or other cp1252 punctuation round-trip cleanly.
pub fn decode_bethesda_string(bytes: &[u8]) -> String {
    match std::str::from_utf8(bytes) {
        Ok(text) => text.trim().to_owned(),
        Err(_) => {
            let decoded: String = bytes.iter().map(|byte| win1252_char(*byte)).collect();
            decoded.trim().to_owned()
        }
    }
}

/// Encode a Fallout 4 string (without the terminating NUL) as Windows-1252.
/// Returns the offending character when it cannot be represented.
pub fn encode_bethesda_string(value: &str) -> std::result::Result<Vec<u8>, char> {
    value
        .chars()
        .map(|ch| win1252_byte(ch).ok_or(ch))
        .collect()
}

const WIN1252_EXTRA: [(u8, char); 27] = [
    (0x80, '\u{20AC}'),
    (0x82, '\u{201A}'),
    (0x83, '\u{0192}'),
    (0x84, '\u{201E}'),
    (0x85, '\u{2026}'),
    (0x86, '\u{2020}'),
    (0x87, '\u{2021}'),
    (0x88, '\u{02C6}'),
    (0x89, '\u{2030}'),
    (0x8A, '\u{0160}'),
    (0x8B, '\u{2039}'),
    (0x8C, '\u{0152}'),
    (0x8E, '\u{017D}'),
    (0x91, '\u{2018}'),
    (0x92, '\u{2019}'),
    (0x93, '\u{201C}'),
    (0x94, '\u{201D}'),
    (0x95, '\u{2022}'),
    (0x96, '\u{2013}'),
    (0x97, '\u{2014}'),
    (0x98, '\u{02DC}'),
    (0x99, '\u{2122}'),
    (0x9A, '\u{0161}'),
    (0x9B, '\u{203A}'),
    (0x9C, '\u{0153}'),
    (0x9E, '\u{017E}'),
    (0x9F, '\u{0178}'),
];

fn win1252_char(byte: u8) -> char {
    WIN1252_EXTRA
        .iter()
        .find(|(value, _)| *value == byte)
        .map(|(_, ch)| *ch)
        .unwrap_or_else(|| char::from(byte))
}

fn win1252_byte(ch: char) -> Option<u8> {
    match ch {
        '\u{0000}'..='\u{007F}' => Some(ch as u8),
        '\u{0080}'..='\u{009F}' => Some(ch as u8),
        '\u{00A0}'..='\u{00FF}' => Some(ch as u8),
        _ => WIN1252_EXTRA
            .iter()
            .find(|(_, extra)| *extra == ch)
            .map(|(byte, _)| *byte),
    }
}

fn parse_header(bytes: &[u8]) -> Result<HeaderInfo> {
    if bytes.len() < 24 || &bytes[0..4] != b"TES4" {
        return Err(Error::Invalid("file is not a TES4 plugin".to_owned()));
    }
    let flags = u32_at(bytes, 8).ok_or_else(|| Error::Invalid("truncated TES4 header".to_owned()))?;
    let data_size = u32_at(bytes, 4).ok_or_else(|| Error::Invalid("truncated TES4 header".to_owned()))?
        as usize;
    let data_end = 24usize
        .checked_add(data_size)
        .filter(|end| *end <= bytes.len())
        .ok_or_else(|| Error::Invalid("TES4 header extends past end of file".to_owned()))?;
    let mut masters = Vec::new();
    let mut record_count = 0u32;
    let mut next_object_id = 1u32;
    let mut author = None;
    let mut description = None;
    let mut offset = 24usize;
    while offset + 6 <= data_end {
        let kind = &bytes[offset..offset + 4];
        let size = u16::from_le_bytes([bytes[offset + 4], bytes[offset + 5]]) as usize;
        let start = offset + 6;
        let Some(end) = start.checked_add(size) else {
            break;
        };
        if end > data_end {
            break;
        }
        if kind == b"MAST" {
            masters.push(cstr(&bytes[start..end]));
        } else if kind == b"CNAM" {
            author = Some(cstr(&bytes[start..end]));
        } else if kind == b"SNAM" {
            description = Some(cstr(&bytes[start..end]));
        } else if kind == b"HEDR" && size >= 12 {
            record_count = u32::from_le_bytes([
                bytes[start + 4],
                bytes[start + 5],
                bytes[start + 6],
                bytes[start + 7],
            ]);
            next_object_id = u32::from_le_bytes([
                bytes[start + 8],
                bytes[start + 9],
                bytes[start + 10],
                bytes[start + 11],
            ])
            .max(1);
        }
        offset = end;
    }
    Ok(HeaderInfo {
        flags,
        masters,
        data_end,
        record_count,
        next_object_id,
        author,
        description,
    })
}

fn decompress_record_data(data: &[u8]) -> Option<Vec<u8>> {
    if data.len() <= 4 {
        return None;
    }
    let mut decoder = ZlibDecoder::new(&data[4..]);
    let mut out = Vec::new();
    decoder.read_to_end(&mut out).ok()?;
    Some(out)
}

fn record_data_view<'a>(
    stored: &'a [u8],
    compressed: bool,
    decompressed: &'a mut Option<Vec<u8>>,
) -> Option<&'a [u8]> {
    if compressed {
        *decompressed = decompress_record_data(stored);
        decompressed.as_deref()
    } else {
        Some(stored)
    }
}

fn parse_subrecords(
    data: &[u8],
    mut on_field: impl FnMut(&[u8; 4], &[u8]),
) -> bool {
    let mut offset = 0usize;
    while offset + 6 <= data.len() {
        let Ok(sig) = <&[u8; 4]>::try_from(&data[offset..offset + 4]) else {
            return false;
        };
        let size = u16::from_le_bytes([data[offset + 4], data[offset + 5]]) as usize;
        if sig == b"XXXX" {
            if size != 4 || offset + 10 + 6 > data.len() {
                return false;
            }
            let real_size = u32::from_le_bytes([
                data[offset + 6],
                data[offset + 7],
                data[offset + 8],
                data[offset + 9],
            ]) as usize;
            let next = offset + 10;
            let Ok(real_sig) = <&[u8; 4]>::try_from(&data[next..next + 4]) else {
                return false;
            };
            let payload_start = next + 6;
            let Some(payload_end) = payload_start.checked_add(real_size) else {
                return false;
            };
            if payload_end > data.len() {
                return false;
            }
            on_field(real_sig, &data[payload_start..payload_end]);
            offset = payload_end;
            continue;
        }
        let start = offset + 6;
        let end = start.saturating_add(size);
        if end > data.len() {
            return false;
        }
        on_field(sig, &data[start..end]);
        offset = end;
    }
    true
}

fn parse_identifiers(data: &[u8], compressed: bool) -> (Option<String>, Option<String>) {
    let mut owned = None;
    let Some(view) = record_data_view(data, compressed, &mut owned) else {
        return (None, None);
    };
    let mut editor_id = None;
    let mut full_name = None;
    parse_subrecords(view, |sig, payload| {
        if sig == b"EDID" && editor_id.is_none() {
            let value = cstr(payload);
            if !value.is_empty() {
                editor_id = Some(value);
            }
        } else if sig == b"FULL" && full_name.is_none() {
            let value = cstr(payload);
            if !value.is_empty() {
                full_name = Some(value);
            }
        }
    });
    (editor_id, full_name)
}

type RecordVisitor<'a> = &'a mut dyn FnMut(&[u8; 4], u32, u32, usize, u32, &[u8]);

fn scan_records(
    bytes: &[u8],
    start: usize,
    end: usize,
    on_record: RecordVisitor<'_>,
) -> Result<()> {
    let limit = end.min(bytes.len());
    let mut offset = start;
    while offset + 4 <= limit {
        let sig = &bytes[offset..offset + 4];
        if sig == b"GRUP" {
            if offset + 24 > limit {
                return Err(Error::Invalid("truncated GRUP header".to_owned()));
            }
            let group_size =
                u32_at(bytes, offset + 4).ok_or_else(|| Error::Invalid("bad GRUP size".to_owned()))?
                    as usize;
            if group_size < 24 || offset + group_size > limit {
                return Err(Error::Invalid("GRUP extends past end of plugin".to_owned()));
            }
            scan_records(bytes, offset + 24, offset + group_size, on_record)?;
            offset += group_size;
            continue;
        }
        if offset + 24 > limit {
            break;
        }
        let data_size =
            u32_at(bytes, offset + 4).ok_or_else(|| Error::Invalid("bad record size".to_owned()))?;
        let flags =
            u32_at(bytes, offset + 8).ok_or_else(|| Error::Invalid("bad record flags".to_owned()))?;
        let form_id =
            u32_at(bytes, offset + 12).ok_or_else(|| Error::Invalid("bad record FormID".to_owned()))?;
        let stored_size = data_size as usize;
        let data_start = offset + 24;
        let Some(data_end) = data_start.checked_add(stored_size) else {
            break;
        };
        if data_end > limit {
            return Err(Error::Invalid("record extends past end of plugin".to_owned()));
        }
        let sig_array: [u8; 4] = sig.try_into().unwrap_or(*b"????");
        on_record(
            &sig_array,
            form_id,
            flags,
            offset,
            data_size,
            &bytes[data_start..data_end],
        );
        offset = data_end;
    }
    Ok(())
}

fn fnv1a64(bytes: &[u8]) -> u64 {
    let mut hash = 0xcbf29ce484222325u64;
    for byte in bytes {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x100000001b3);
    }
    hash
}

fn record_content_hash(data: &[u8], compressed: bool) -> u64 {
    let mut owned = None;
    match record_data_view(data, compressed, &mut owned) {
        Some(view) => fnv1a64(view),
        None => 0,
    }
}

fn is_base_game_plugin(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    BASE_GAME_PLUGINS
        .iter()
        .any(|base| base.eq_ignore_ascii_case(&lower))
        || plugins::is_cc_plugin_name(name)
}

/// Whether a plugin filename belongs to an official base-game, DLC or
/// Creation Club plugin that ModSmith never rewrites/cleans.
pub fn is_official_base_plugin(name: &str) -> bool {
    is_base_game_plugin(name)
}

fn is_plugin_file(name: &str) -> bool {
    name.rsplit_once('.')
        .map(|(_, ext)| {
            ext.eq_ignore_ascii_case("esp")
                || ext.eq_ignore_ascii_case("esm")
                || ext.eq_ignore_ascii_case("esl")
        })
        .unwrap_or(false)
}

#[derive(Default)]
struct Accum {
    signature: [u8; 4],
    provider_indices: Vec<usize>,
    editor_id: Option<String>,
    full_name: Option<String>,
}

struct ProviderInternal {
    plugin_order: usize,
    plugin_name: String,
    signature: [u8; 4],
    raw_form_id: u32,
    offset: u64,
    stored_size: u32,
    flags: u32,
    compressed: bool,
    content_hash: u64,
    editor_id: Option<String>,
    full_name: Option<String>,
}

struct OwnerTable {
    ids: HashMap<String, u32>,
    names: Vec<String>,
}

impl OwnerTable {
    fn new() -> Self {
        Self {
            ids: HashMap::new(),
            names: Vec::new(),
        }
    }

    fn id(&mut self, owner: &str) -> u32 {
        let key = owner.to_ascii_lowercase();
        if let Some(&id) = self.ids.get(&key) {
            return id;
        }
        let id = self.names.len() as u32;
        self.names.push(owner.to_owned());
        self.ids.insert(key, id);
        id
    }

    fn name(&self, id: u32) -> &str {
        self.names.get(id as usize).map(String::as_str).unwrap_or("?")
    }
}

fn normalized_record_key(
    owners: &mut OwnerTable,
    plugin_name: &str,
    masters: &[String],
    raw_form_id: u32,
) -> u64 {
    let high = (raw_form_id >> 24) as usize;
    let low = raw_form_id & 0x00FF_FFFF;
    let owner = if high == 0xFE {
        plugin_name.to_owned()
    } else if high < masters.len() {
        masters[high].clone()
    } else {
        plugin_name.to_owned()
    };
    ((owners.id(&owner) as u64) << 32) | low as u64
}

fn key_owner_low(key: u64) -> (u32, u32) {
    ((key >> 32) as u32, (key & 0xFFFF_FFFF) as u32)
}

/// Index deployed/active Fallout 4 plugins in effective load order and return
/// all records provided by at least two plugins (overrides/conflicts). The
/// last provider is the winning record. Read-only: no files or plugin orders
/// are modified.
pub fn index_profile_plugins<F: FnMut(&str)>(
    store: &Store,
    profile_name: &str,
    game_path: Option<&Path>,
    prefix_override: Option<&Path>,
    sync_options: &PluginsSyncOptions,
    mut progress: F,
) -> Result<RecordsIndex> {
    let report = plugins::sync_plugins_with_options(
        store,
        profile_name,
        game_path,
        prefix_override,
        true,
        sync_options,
    )?;
    let install = games::detect_fo4(game_path)?
        .ok_or_else(|| Error::NotFound("Fallout 4 install not found".to_owned()))?;
    let data_dir = PathBuf::from(install.data_dir);
    let mut available: HashMap<String, (String, PathBuf, u64)> = HashMap::new();
    if let Ok(entries) = std::fs::read_dir(&data_dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            if !path.is_file() {
                continue;
            }
            let Some(name) = path.file_name().and_then(|name| name.to_str()) else {
                continue;
            };
            if !is_plugin_file(name) {
                continue;
            }
            let size = entry.metadata().map(|metadata| metadata.len()).unwrap_or(0);
            available.insert(name.to_ascii_lowercase(), (name.to_owned(), path, size));
        }
    }
    let mut index = RecordsIndex {
        profile: profile_name.to_owned(),
        ..RecordsIndex::default()
    };
    let mut active_names: Vec<String> = Vec::new();
    let mut push_active = |wanted: &str, index: &mut RecordsIndex| {
        let key = wanted.to_ascii_lowercase();
        if active_names.iter().any(|name| name.eq_ignore_ascii_case(wanted)) {
            return;
        }
        if let Some((actual, _, _)) = available.get(&key) {
            active_names.push(actual.clone());
        } else {
            let warning = format!("active plugin '{wanted}' was not found in {}", data_dir.display());
            if !index.warnings.contains(&warning) {
                index.warnings.push(warning);
            }
        }
    };
    for base in BASE_GAME_PLUGINS {
        push_active(base, &mut index);
    }
    for cc in &report.cc_plugins {
        push_active(cc, &mut index);
    }
    for line in &report.final_lines {
        let trimmed = line.trim();
        let Some(name) = trimmed.strip_prefix('*') else {
            continue;
        };
        if is_plugin_file(name) {
            push_active(name, &mut index);
        }
    }

    let mut owners = OwnerTable::new();
    let mut accum: HashMap<u64, Accum> = HashMap::new();
    let mut providers: Vec<ProviderInternal> = Vec::new();
    let mut plugin_infos: Vec<PluginFileInfo> = Vec::new();
    let total_plugins = active_names.len();
    let mut mod_order: Vec<usize> = Vec::new();
    let mut base_order: Vec<usize> = Vec::new();
    for (order, name) in active_names.iter().enumerate() {
        let lower = name.to_ascii_lowercase();
        let Some((_, path, size)) = available.get(&lower) else {
            continue;
        };
        let base_game = is_base_game_plugin(name);
        if base_game {
            base_order.push(order);
        } else {
            mod_order.push(order);
        }
        plugin_infos.push(PluginFileInfo {
            order,
            name: name.clone(),
            path: path.display().to_string(),
            is_master: false,
            is_light: false,
            masters: Vec::new(),
            record_count: 0,
            size_bytes: *size,
            base_game,
            itm_count: 0,
            udr_count: 0,
            deleted_navmesh_count: 0,
        });
    }
    // Scan mod plugins first to collect every record they touch, then scan the
    // base masters only for those keys to keep memory bounded.
    let scan_order: Vec<usize> = mod_order.into_iter().chain(base_order).collect();
    let mut base_started = false;
    for (position, order) in scan_order.iter().enumerate() {
        let info_index = plugin_infos
            .iter()
            .position(|info| info.order == *order)
            .ok_or_else(|| Error::Other("internal plugin index mismatch".to_owned()))?;
        let name = plugin_infos[info_index].name.clone();
        let path = PathBuf::from(&plugin_infos[info_index].path);
        let base_game = plugin_infos[info_index].base_game;
        if base_game && !base_started {
            base_started = true;
            progress(&format!("Indexing base masters for {} override(s)...", accum.len()));
        } else if !base_game {
            progress(&format!(
                "Indexing {} ({}/{})...",
                name,
                position + 1,
                total_plugins
            ));
        }
        let bytes = std::fs::read(&path)?;
        let header = match parse_header(&bytes) {
            Ok(header) => header,
            Err(error) => {
                let warning = format!("skipping plugin '{}': {error}", name);
                index.warnings.push(warning);
                continue;
            }
        };
        plugin_infos[info_index].is_master = header.flags & 0x1 != 0;
        plugin_infos[info_index].is_light = header.flags & 0x200 != 0;
        plugin_infos[info_index].masters = header.masters.clone();
        let records_before = accum.len();
        let mut record_count = 0usize;
        let mut udr_offsets_plugin: Vec<u64> = Vec::new();
        let mut deleted_navmesh_offsets_plugin: Vec<u64> = Vec::new();
        let mut on_record = |sig: &[u8; 4],
                             raw_form_id: u32,
                             flags: u32,
                             offset: usize,
                             data_size: u32,
                             data: &[u8]| {
                record_count += 1;
                if is_reference_signature(sig) && flags & RECORD_FLAG_DELETED != 0 {
                    udr_offsets_plugin.push(offset as u64);
                }
                if sig == b"NAVM" && flags & RECORD_FLAG_DELETED != 0 {
                    deleted_navmesh_offsets_plugin.push(offset as u64);
                }
                let key = normalized_record_key(
                    &mut owners,
                    &name,
                    &header.masters,
                    raw_form_id,
                );
                if base_game && !accum.contains_key(&key) {
                    return;
                }
                let compressed = flags & RECORD_FLAG_COMPRESSED != 0;
                let (editor_id, full_name) = if base_game {
                    (None, None)
                } else {
                    parse_identifiers(data, compressed)
                };
                let content_hash = record_content_hash(data, compressed);
                let provider_index = providers.len();
                providers.push(ProviderInternal {
                    plugin_order: *order,
                    plugin_name: name.clone(),
                    signature: *sig,
                    raw_form_id,
                    offset: offset as u64,
                    stored_size: data_size,
                    flags,
                    compressed,
                    content_hash,
                    editor_id: editor_id.clone(),
                    full_name: full_name.clone(),
                });
                let entry = accum.entry(key).or_insert_with(|| Accum {
                    signature: *sig,
                    ..Accum::default()
                });
                entry.provider_indices.push(provider_index);
                if entry.editor_id.is_none() {
                    entry.editor_id = editor_id;
                }
                if entry.full_name.is_none() {
                    entry.full_name = full_name;
                }
            };
        let scan_result = scan_records(
            &bytes,
            header.data_end,
            bytes.len(),
            &mut on_record,
        );
        match scan_result {
            Ok(()) => {}
            Err(error) => {
                let warning = format!("plugin '{}' stopped early: {error}", name);
                index.warnings.push(warning);
            }
        }
        plugin_infos[info_index].record_count = record_count;
        plugin_infos[info_index].udr_count = udr_offsets_plugin.len();
        plugin_infos[info_index].deleted_navmesh_count =
            deleted_navmesh_offsets_plugin.len();
        if !udr_offsets_plugin.is_empty() {
            index.udr_offsets.insert(*order, udr_offsets_plugin);
        }
        if !deleted_navmesh_offsets_plugin.is_empty() {
            index
                .deleted_navmesh_offsets
                .insert(*order, deleted_navmesh_offsets_plugin);
        }
        index.scanned_records += record_count;
        let _ = records_before;
    }

    let mut conflicts = Vec::new();
    for (key, entry) in accum {
        if entry.provider_indices.len() < 2 {
            continue;
        }
        let (owner_id, low) = key_owner_low(key);
        let key_text = format!("{}:{:06X}", owners.name(owner_id), low);
        let owner_lower = key_text
            .split(':')
            .next()
            .unwrap_or("")
            .to_ascii_lowercase();
        let mut resolved: Vec<&ProviderInternal> = entry
            .provider_indices
            .iter()
            .filter_map(|index| providers.get(*index))
            .collect();
        resolved.sort_by_key(|provider| provider.plugin_order);
        let master_index = resolved
            .iter()
            .position(|provider| provider.plugin_name.eq_ignore_ascii_case(&owner_lower))
            .unwrap_or(0);
        let master_signature = resolved
            .get(master_index)
            .map(|provider| provider.signature);
        let master_hash = resolved
            .get(master_index)
            .map(|provider| provider.content_hash);
        let record_providers: Vec<RecordProvider> = resolved
            .iter()
            .enumerate()
            .map(|(index, provider)| {
                let signature = String::from_utf8_lossy(&provider.signature).into_owned();
                let itm = index != master_index
                    && Some(provider.signature) == master_signature
                    && Some(provider.content_hash) == master_hash;
                let udr = is_reference_signature(&provider.signature)
                    && provider.flags & RECORD_FLAG_DELETED != 0;
                RecordProvider {
                    plugin_order: provider.plugin_order,
                    plugin_name: provider.plugin_name.clone(),
                    signature,
                    raw_form_id: provider.raw_form_id,
                    offset: provider.offset,
                    stored_size: provider.stored_size,
                    flags: provider.flags,
                    compressed: provider.compressed,
                    editor_id: provider.editor_id.clone(),
                    full_name: provider.full_name.clone(),
                    itm,
                    udr,
                }
            })
            .collect();
        conflicts.push(ConflictRecord {
            key: key_text,
            signature: String::from_utf8_lossy(&entry.signature).into_owned(),
            editor_id: entry.editor_id,
            full_name: entry.full_name,
            providers: record_providers,
        });
    }
    conflicts.sort_by(|left, right| {
        left.key
            .to_ascii_lowercase()
            .cmp(&right.key.to_ascii_lowercase())
            .then_with(|| left.signature.cmp(&right.signature))
    });
    for conflict in &conflicts {
        for provider in &conflict.providers {
            if provider.itm
                && let Some(plugin) = plugin_infos
                    .iter_mut()
                    .find(|plugin| plugin.order == provider.plugin_order)
            {
                plugin.itm_count += 1;
            }
        }
    }
    plugin_infos.sort_by_key(|info| info.order);
    index.plugins = plugin_infos;
    index.conflicts = conflicts;
    progress("Records index ready.");
    Ok(index)
}

/// Read header flags and masters from a plugin file without scanning records.
pub fn read_plugin_header(plugin_path: &Path) -> Result<RawPluginHeader> {
    let bytes = std::fs::read(plugin_path)?;
    let header = parse_header(&bytes)?;
    Ok(RawPluginHeader {
        flags: header.flags,
        masters: header.masters,
        is_master: header.flags & 0x1 != 0,
        is_light: header.flags & 0x200 != 0,
        record_count: header.record_count,
        next_object_id: header.next_object_id,
        author: header.author,
        description: header.description,
    })
}

/// Read one record at `offset` with decompressed raw subrecords (for editing).
pub fn read_raw_record(plugin_path: &Path, offset: u64) -> Result<RawRecord> {
    let mut file = std::fs::File::open(plugin_path)?;
    file.seek(SeekFrom::Start(offset))?;
    let mut header = [0u8; 24];
    file.read_exact(&mut header)?;
    if &header[0..4] == b"GRUP" {
        return Err(Error::Invalid(
            "offset points to a GRUP, not a record".to_owned(),
        ));
    }
    let signature = String::from_utf8_lossy(&header[0..4]).into_owned();
    let data_size =
        u32_at(&header, 4).ok_or_else(|| Error::Invalid("bad record size".to_owned()))? as usize;
    let flags = u32_at(&header, 8).ok_or_else(|| Error::Invalid("bad record flags".to_owned()))?;
    let raw_form_id =
        u32_at(&header, 12).ok_or_else(|| Error::Invalid("bad record FormID".to_owned()))?;
    let form_version = u16::from_le_bytes([header[20], header[21]]);
    let compressed = flags & RECORD_FLAG_COMPRESSED != 0;
    let mut stored = vec![0u8; data_size];
    file.read_exact(&mut stored)?;
    let mut owned = None;
    let view = record_data_view(&stored, compressed, &mut owned)
        .ok_or_else(|| Error::Invalid("could not decompress record data".to_owned()))?;
    let mut fields = Vec::new();
    let parsed = parse_subrecords(view, |sig, payload| {
        fields.push(RawSubrecord {
            signature: String::from_utf8_lossy(sig).into_owned(),
            data: payload.to_vec(),
        });
    });
    if !parsed {
        return Err(Error::Invalid(format!(
            "record '{signature}' at offset {offset} has truncated subrecords"
        )));
    }
    Ok(RawRecord {
        signature,
        raw_form_id,
        flags,
        form_version,
        compressed,
        fields,
    })
}

/// Lightweight metadata for browsing all records of one plugin (including
/// records that are not conflicts), without keeping raw subrecords in memory.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PluginRecordSummary {
    pub offset: u64,
    pub signature: String,
    pub raw_form_id: u32,
    pub flags: u32,
    pub stored_size: u32,
    pub compressed: bool,
    pub editor_id: Option<String>,
    pub full_name: Option<String>,
}

fn summary_text(payload: &[u8]) -> Option<String> {
    if payload.is_empty() || payload.last() != Some(&0) {
        return None;
    }
    let text_bytes = &payload[..payload.len() - 1];
    if text_bytes
        .iter()
        .any(|byte| !((*byte >= 0x20 && *byte < 0x7F) || *byte >= 0xA0))
    {
        return None;
    }
    Some(decode_bethesda_string(text_bytes))
}

/// Scan one plugin and return metadata for every record in it (file order).
/// Record data is decompressed only to find EDID/FULL; raw subrecords are not
/// returned. Use [`read_raw_record`] for details/editing of a selected offset.
pub fn list_plugin_records(plugin_path: &Path) -> Result<Vec<PluginRecordSummary>> {
    let bytes = std::fs::read(plugin_path)?;
    let header = parse_header(&bytes)?;
    let mut out = Vec::new();
    let mut on_record = |sig: &[u8; 4],
                         raw_form_id: u32,
                         flags: u32,
                         offset: usize,
                         stored_size: u32,
                         data: &[u8]| {
        let compressed = flags & RECORD_FLAG_COMPRESSED != 0;
        let mut editor_id = None;
        let mut full_name = None;
        let mut owned = None;
        if let Some(view) = record_data_view(data, compressed, &mut owned) {
            let _ = parse_subrecords(view, |subsig, payload| {
                if subsig == b"EDID" && editor_id.is_none() {
                    editor_id = summary_text(payload);
                } else if subsig == b"FULL" && full_name.is_none() {
                    full_name = summary_text(payload);
                }
            });
        }
        out.push(PluginRecordSummary {
            offset: offset as u64,
            signature: String::from_utf8_lossy(sig).into_owned(),
            raw_form_id,
            flags,
            stored_size,
            compressed,
            editor_id,
            full_name,
        });
    };
    scan_records(&bytes, header.data_end, bytes.len(), &mut on_record)?;
    Ok(out)
}

/// Read every record in a plugin together with its file offset. Compressed
/// record data is returned decompressed through [`read_raw_record`].
pub fn read_plugin_records(plugin_path: &Path) -> Result<Vec<(u64, RawRecord)>> {
    let bytes = std::fs::read(plugin_path)?;
    let header = parse_header(&bytes)?;
    let mut offsets = Vec::new();
    scan_records(
        &bytes,
        header.data_end,
        bytes.len(),
        &mut |_sig, _form_id, _flags, offset, _data_size, _data| {
            offsets.push(offset as u64);
        },
    )?;
    let mut records = Vec::with_capacity(offsets.len());
    for offset in offsets {
        records.push((offset, read_raw_record(plugin_path, offset)?));
    }
    Ok(records)
}

/// Read raw subrecord details of one record at `offset` for the detail pane.
pub fn read_record_detail(plugin_path: &Path, offset: u64) -> Result<RecordDetail> {
    let raw = read_raw_record(plugin_path, offset)?;
    let fields = raw
        .fields
        .iter()
        .map(|field| {
            let payload = field.data.as_slice();
            let text_bytes = payload
                .iter()
                .take_while(|byte| **byte != 0)
                .copied()
                .collect::<Vec<_>>();
            let preview = if !text_bytes.is_empty()
                && text_bytes.len() <= 160
                && text_bytes
                    .iter()
                    .all(|byte| (*byte >= 0x20 && *byte < 0x7F) || *byte >= 0xA0)
                && payload.last().copied() == Some(0)
            {
                decode_bethesda_string(&text_bytes)
            } else {
                payload
                    .iter()
                    .take(24)
                    .map(|byte| format!("{byte:02X}"))
                    .collect::<Vec<_>>()
                    .join(" ")
            };
            RecordFieldDetail {
                signature: field.signature.clone(),
                size: field.data.len(),
                preview,
            }
        })
        .collect();
    Ok(RecordDetail {
        signature: raw.signature,
        raw_form_id: raw.raw_form_id,
        flags: raw.flags,
        compressed: raw.compressed,
        fields,
    })
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CleanItmReport {
    pub source_plugin: String,
    pub output_plugin: String,
    pub bytes_before: usize,
    pub bytes_after: usize,
    pub removed_records: usize,
    pub removed_groups: usize,
    pub remaining_records: usize,
    /// Deleted references converted to initially-disabled non-deleted refs.
    #[serde(default)]
    pub udr_fixed: usize,
}

struct CleanStats {
    removed_records: usize,
    removed_groups: usize,
    remaining_records: usize,
    udr_fixed: usize,
}

#[allow(clippy::too_many_arguments)]
fn rewrite_clean_range(
    bytes: &[u8],
    start: usize,
    end: usize,
    remove_offsets: &HashSet<u64>,
    udr_offsets: &HashSet<u64>,
    stats: &mut CleanStats,
    out: &mut Vec<u8>,
) -> Result<()> {
    let limit = end.min(bytes.len());
    let mut pos = start;
    while pos + 4 <= limit {
        if &bytes[pos..pos + 4] == b"GRUP" {
            if pos + 24 > limit {
                return Err(Error::Invalid("truncated GRUP header".to_owned()));
            }
            let group_size = u32_at(bytes, pos + 4)
                .ok_or_else(|| Error::Invalid("bad GRUP size".to_owned()))?
                as usize;
            if group_size < 24 || pos + group_size > limit {
                return Err(Error::Invalid("GRUP extends past end of plugin".to_owned()));
            }
            let mut children = Vec::new();
            rewrite_clean_range(
                bytes,
                pos + 24,
                pos + group_size,
                remove_offsets,
                udr_offsets,
                stats,
                &mut children,
            )?;
            if children.is_empty() {
                stats.removed_groups += 1;
            } else {
                let group_start = out.len();
                out.extend_from_slice(&bytes[pos..pos + 24]);
                out.extend_from_slice(&children);
                let new_size = (out.len() - group_start) as u32;
                out[group_start + 4..group_start + 8].copy_from_slice(&new_size.to_le_bytes());
            }
            pos += group_size;
            continue;
        }
        if pos + 24 > limit {
            break;
        }
        let data_size = u32_at(bytes, pos + 4)
            .ok_or_else(|| Error::Invalid("bad record size".to_owned()))? as usize;
        let next = pos
            .checked_add(24)
            .and_then(|value| value.checked_add(data_size))
            .ok_or_else(|| Error::Invalid("record size overflow".to_owned()))?;
        if next > limit {
            return Err(Error::Invalid("record extends past end of plugin".to_owned()));
        }
        if remove_offsets.contains(&(pos as u64)) {
            stats.removed_records += 1;
        } else if udr_offsets.contains(&(pos as u64)) {
            let old_flags = u32_at(bytes, pos + 8).unwrap_or(0);
            let new_flags =
                (old_flags & !RECORD_FLAG_DELETED) | RECORD_FLAG_INITIALLY_DISABLED;
            out.extend_from_slice(&bytes[pos..pos + 8]);
            out.extend_from_slice(&new_flags.to_le_bytes());
            out.extend_from_slice(&bytes[pos + 12..next]);
            stats.udr_fixed += 1;
            stats.remaining_records += 1;
        } else {
            out.extend_from_slice(&bytes[pos..next]);
            stats.remaining_records += 1;
        }
        pos = next;
    }
    Ok(())
}

/// Copy a plugin while applying cleanups at original file offsets:
/// records in `remove_offsets` (ITM) are dropped, records in `udr_offsets`
/// (deleted references) have the Deleted flag cleared and Initially Disabled
/// set, and groups that become empty are pruned. Kept record bytes remain
/// byte-identical except for the UDR flag word; HEDR's record counter is
/// reduced by removed ITM records.
pub fn clean_plugin_records(
    source_path: &Path,
    output_path: &Path,
    remove_offsets: &HashSet<u64>,
    udr_offsets: &HashSet<u64>,
) -> Result<CleanItmReport> {
    let bytes = std::fs::read(source_path)?;
    let header = parse_header(&bytes)?;
    let mut stats = CleanStats {
        removed_records: 0,
        removed_groups: 0,
        remaining_records: 0,
        udr_fixed: 0,
    };
    let mut content = Vec::new();
    rewrite_clean_range(
        &bytes,
        header.data_end,
        bytes.len(),
        remove_offsets,
        udr_offsets,
        &mut stats,
        &mut content,
    )?;
    let mut out = bytes[..header.data_end].to_vec();
    let mut pos = 24usize;
    while pos + 6 <= header.data_end {
        let size = u16::from_le_bytes([bytes[pos + 4], bytes[pos + 5]]) as usize;
        let start = pos + 6;
        let Some(end) = start.checked_add(size) else {
            break;
        };
        if end > header.data_end {
            break;
        }
        if &bytes[pos..pos + 4] == b"HEDR" && size >= 12 {
            let old_count = u32_at(&out, start + 4).unwrap_or(0);
            let new_count = old_count.saturating_sub(stats.removed_records as u32);
            out[start + 4..start + 8].copy_from_slice(&new_count.to_le_bytes());
            break;
        }
        pos = end;
    }
    out.extend_from_slice(&content);
    if let Some(parent) = output_path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let extension = output_path
        .extension()
        .and_then(|ext| ext.to_str())
        .unwrap_or("tmp");
    let temp = output_path.with_extension(format!("{extension}.tmp"));
    std::fs::write(&temp, &out)?;
    std::fs::rename(&temp, output_path)?;
    Ok(CleanItmReport {
        source_plugin: source_path.display().to_string(),
        output_plugin: output_path.display().to_string(),
        bytes_before: bytes.len(),
        bytes_after: out.len(),
        removed_records: stats.removed_records,
        removed_groups: stats.removed_groups,
        remaining_records: stats.remaining_records,
        udr_fixed: stats.udr_fixed,
    })
}

/// Collect the low-24-bit object IDs of records owned by a plugin (its own
/// master slot = master count), without decompressing record payloads.
pub fn plugin_record_form_ids(plugin_path: &Path) -> Result<Vec<u32>> {
    let bytes = std::fs::read(plugin_path)?;
    let header = parse_header(&bytes)?;
    let own_slot = header.masters.len() as u32;
    let mut ids = Vec::new();
    scan_records(
        &bytes,
        header.data_end,
        bytes.len(),
        &mut |_sig, form_id, _flags, _offset, _data_size, _data| {
            if form_id >> 24 == own_slot {
                ids.push(form_id & 0x00FF_FFFF);
            }
        },
    )?;
    ids.sort_unstable();
    ids.dedup();
    Ok(ids)
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MasterCleanupReport {
    pub source_plugin: String,
    pub output_plugin: String,
    pub bytes_before: usize,
    pub bytes_after: usize,
    pub removed_masters: Vec<String>,
    pub remaining_masters: Vec<String>,
    /// Masters before the trailing removals that appear unused too, but cannot
    /// be removed without index remapping of higher masters.
    pub skipped_unused_masters: Vec<String>,
}

fn field_uses_master(
    records: &[(u64, RawRecord)],
    master_index: u32,
    master_ids: &[u32],
) -> bool {
    if master_ids.is_empty() {
        return false;
    }
    let id_set: HashSet<u32> = master_ids.iter().copied().collect();
    for (_, record) in records {
        if record.raw_form_id >> 24 == master_index {
            return true;
        }
        for field in &record.fields {
            let data = &field.data;
            if data.len() < 4 {
                continue;
            }
            for window in data.windows(4) {
                let value = u32::from_le_bytes([window[0], window[1], window[2], window[3]]);
                if value >> 24 == master_index && id_set.contains(&(value & 0x00FF_FFFF)) {
                    return true;
                }
            }
        }
    }
    false
}

/// Remove only provably-unused trailing masters from a plugin. Middle masters
/// are left in place because removing them would require remapping FormIDs
/// inside arbitrary subrecord payloads (not schema-safe without xEdit record
/// definitions). Field payloads are scanned at every byte offset against all
/// object IDs owned by each candidate master; false positives may retain a
/// master but never remove a referenced one, and trailing removal does not
/// shift any remaining master index.
pub fn clean_plugin_masters(
    source_path: &Path,
    output_path: &Path,
    master_paths: &BTreeMap<String, PathBuf>,
) -> Result<MasterCleanupReport> {
    let bytes = std::fs::read(source_path)?;
    let header = parse_header(&bytes)?;
    let masters = header.masters.clone();
    let records = read_plugin_records(source_path)?;
    let mut used = vec![false; masters.len()];
    for (_, record) in &records {
        let high = (record.raw_form_id >> 24) as usize;
        if high < used.len() {
            used[high] = true;
        }
    }
    let lowered_paths: BTreeMap<String, PathBuf> = master_paths
        .iter()
        .map(|(name, path)| (name.to_ascii_lowercase(), path.clone()))
        .collect();
    let mut keep = masters.len();
    while keep > 0 {
        let index = keep - 1;
        if used[index] {
            break;
        }
        let name = &masters[index];
        let Some(path) = lowered_paths.get(&name.to_ascii_lowercase()) else {
            break;
        };
        if !path.is_file() {
            break;
        }
        let master_ids = plugin_record_form_ids(path)?;
        if field_uses_master(&records, index as u32, &master_ids) {
            break;
        }
        keep -= 1;
    }
    let mut skipped_unused_masters: Vec<String> = Vec::new();
    for index in 0..keep {
        if used[index] {
            continue;
        }
        let name = &masters[index];
        let Some(path) = lowered_paths.get(&name.to_ascii_lowercase()) else {
            continue;
        };
        if !path.is_file() {
            continue;
        }
        let master_ids = plugin_record_form_ids(path)?;
        if !field_uses_master(&records, index as u32, &master_ids) {
            skipped_unused_masters.push(name.clone());
        }
    }
    let mut output = Vec::with_capacity(bytes.len());
    if keep == masters.len() {
        output.extend_from_slice(&bytes);
    } else {
        let mut header_fields: Vec<(bool, &[u8])> = Vec::new();
        let mut offset = 24usize;
        let mut master_index = 0usize;
        let mut skip_data = false;
        while offset + 6 <= header.data_end {
            let sig = &bytes[offset..offset + 4];
            let size = u16::from_le_bytes([bytes[offset + 4], bytes[offset + 5]]) as usize;
            let end = offset + 6 + size;
            if end > header.data_end {
                return Err(Error::Invalid("truncated TES4 header field".to_owned()));
            }
            let include = if sig == b"MAST" {
                let include = master_index < keep;
                master_index += 1;
                skip_data = !include;
                include
            } else if sig == b"DATA" && skip_data {
                false
            } else {
                skip_data = false;
                true
            };
            header_fields.push((include, &bytes[offset..end]));
            offset = end;
        }
        let new_header_payload: usize =
            header_fields.iter().filter(|(include, _)| *include).map(|(_, bytes)| bytes.len()).sum();
        output.extend_from_slice(&bytes[0..4]);
        output.extend_from_slice(&(new_header_payload as u32).to_le_bytes());
        output.extend_from_slice(&bytes[8..24]);
        for (include, field) in header_fields {
            if include {
                output.extend_from_slice(field);
            }
        }
        output.extend_from_slice(&bytes[header.data_end..]);
    }
    if let Some(parent) = output_path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let temp = output_path.with_extension(format!(
        "{}.tmp-{}",
        output_path
            .extension()
            .and_then(|extension| extension.to_str())
            .unwrap_or("tmp"),
        std::process::id()
    ));
    std::fs::write(&temp, &output)?;
    std::fs::rename(&temp, output_path)?;
    Ok(MasterCleanupReport {
        source_plugin: source_path.display().to_string(),
        output_plugin: output_path.display().to_string(),
        bytes_before: bytes.len(),
        bytes_after: output.len(),
        removed_masters: masters[keep..].to_vec(),
        remaining_masters: masters[..keep].to_vec(),
        skipped_unused_masters,
    })
}

/// Remove ITM records only (kept for API compatibility); see
/// [`clean_plugin_records`] for ITM + UDR cleaning.
pub fn clean_plugin_itm(
    source_path: &Path,
    output_path: &Path,
    remove_offsets: &HashSet<u64>,
) -> Result<CleanItmReport> {
    clean_plugin_records(
        source_path,
        output_path,
        remove_offsets,
        &HashSet::new(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    type TestRecord<'a> = (&'a [u8; 4], u32, Option<&'a str>, Option<&'a str>);

    fn build_plugin_in_groups(
        masters: &[&str],
        groups: &[(&[u8; 4], Vec<TestRecord<'_>>)],
    ) -> Vec<u8> {
        let mut data = Vec::new();
        let mut add_sub = |kind: &[u8; 4], payload: &[u8]| {
            data.extend_from_slice(kind);
            data.extend_from_slice(&(payload.len() as u16).to_le_bytes());
            data.extend_from_slice(payload);
        };
        add_sub(b"HEDR", &[0u8; 12]);
        for master in masters {
            let mut payload = master.as_bytes().to_vec();
            payload.push(0);
            add_sub(b"MAST", &payload);
        }
        let mut bytes = Vec::new();
        bytes.extend_from_slice(b"TES4");
        bytes.extend_from_slice(&(data.len() as u32).to_le_bytes());
        bytes.extend_from_slice(&[0u8; 16]);
        bytes.extend_from_slice(&data);
        for (group_sig, records) in groups {
            let mut record_data = Vec::new();
            for (sig, form_id, editor, full) in records {
                let mut fields = Vec::new();
                let mut add_field = |kind: &[u8; 4], value: &str| {
                    fields.extend_from_slice(kind);
                    let mut payload = value.as_bytes().to_vec();
                    payload.push(0);
                    fields.extend_from_slice(&(payload.len() as u16).to_le_bytes());
                    fields.extend_from_slice(&payload);
                };
                if let Some(editor) = editor {
                    add_field(b"EDID", editor);
                }
                if let Some(full) = full {
                    add_field(b"FULL", full);
                }
                record_data.extend_from_slice(*sig);
                record_data.extend_from_slice(&(fields.len() as u32).to_le_bytes());
                record_data.extend_from_slice(&0u32.to_le_bytes());
                record_data.extend_from_slice(&form_id.to_le_bytes());
                record_data.extend_from_slice(&[0u8; 8]);
                record_data.extend_from_slice(&fields);
            }
            let group_size = 24 + record_data.len();
            bytes.extend_from_slice(b"GRUP");
            bytes.extend_from_slice(&(group_size as u32).to_le_bytes());
            bytes.extend_from_slice(&[0u8; 16]);
            bytes.extend_from_slice(&record_data);
            let _ = group_sig;
        }
        bytes
    }

    #[test]
    fn cleans_itm_records_and_prunes_empty_groups() {
        let dir = std::env::temp_dir().join(format!(
            "modsmith-clean-itm-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|value| value.as_nanos())
                .unwrap_or(0)
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let source = dir.join("Source.esp");
        let bytes = build_plugin_in_groups(
            &["Fallout4.esm"],
            &[
                (
                    b"ARMO",
                    vec![
                        (b"ARMO", 0x00111111, Some("One"), Some("One")),
                        (b"ARMO", 0x00222222, Some("Two"), Some("Two")),
                    ],
                ),
                (
                    b"WEAP",
                    vec![(b"WEAP", 0x00333333, Some("Gun"), Some("Gun"))],
                ),
            ],
        );
        std::fs::write(&source, &bytes).unwrap();
        let header = parse_header(&bytes).unwrap();
        let mut offsets = Vec::new();
        let mut on_record = |_sig: &[u8; 4],
                             _form_id: u32,
                             _flags: u32,
                             offset: usize,
                             _data_size: u32,
                             _data: &[u8]| {
            offsets.push(offset as u64);
        };
        scan_records(&bytes, header.data_end, bytes.len(), &mut on_record).unwrap();
        assert_eq!(offsets.len(), 3);
        let remove: HashSet<u64> = [offsets[0], offsets[2]].into_iter().collect();
        let out = dir.join("Cleaned.esp");
        let report = clean_plugin_itm(&source, &out, &remove).unwrap();
        assert_eq!(report.removed_records, 2);
        assert_eq!(report.removed_groups, 1);
        assert_eq!(report.remaining_records, 1);
        assert!(report.bytes_after < report.bytes_before);
        let cleaned = std::fs::read(&out).unwrap();
        let cleaned_header = parse_header(&cleaned).unwrap();
        let mut found = Vec::new();
        let mut on_cleaned = |sig: &[u8; 4],
                              form_id: u32,
                              _flags: u32,
                              _offset: usize,
                              _size: u32,
                              _data: &[u8]| { found.push((*sig, form_id)); };
        scan_records(&cleaned, cleaned_header.data_end, cleaned.len(), &mut on_cleaned).unwrap();
        assert_eq!(found, vec![(*b"ARMO", 0x00222222)]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn cleans_udr_deleted_reference_flags() {
        let dir = std::env::temp_dir().join(format!(
            "modsmith-clean-udr-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|value| value.as_nanos())
                .unwrap_or(0)
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let source = dir.join("UdrSource.esp");
        let mut bytes = build_plugin_in_groups(
            &["Fallout4.esm"],
            &[(
                b"REFR",
                vec![(b"REFR", 0x0012_3456, Some("DeletedRef"), None)],
            )],
        );
        let header = parse_header(&bytes).unwrap();
        let mut offsets = Vec::new();
        let mut on_record = |_sig: &[u8; 4],
                             _form_id: u32,
                             _flags: u32,
                             offset: usize,
                             _data_size: u32,
                             _data: &[u8]| {
            offsets.push(offset as u64);
        };
        scan_records(&bytes, header.data_end, bytes.len(), &mut on_record).unwrap();
        let record_offset = offsets[0] as usize;
        bytes[record_offset + 8..record_offset + 12].copy_from_slice(&0x20u32.to_le_bytes());
        std::fs::write(&source, &bytes).unwrap();
        let out = dir.join("UdrCleaned.esp");
        let udr: HashSet<u64> = [record_offset as u64].into_iter().collect();
        let report =
            clean_plugin_records(&source, &out, &HashSet::new(), &udr).unwrap();
        assert_eq!(report.removed_records, 0);
        assert_eq!(report.udr_fixed, 1);
        let written =
            read_raw_record(&out, record_offset as u64).unwrap();
        assert_eq!(written.flags & RECORD_FLAG_DELETED, 0);
        assert_ne!(written.flags & RECORD_FLAG_INITIALLY_DISABLED, 0);
        assert!(written.fields.iter().any(|field| field.signature == "EDID"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn build_plugin(masters: &[&str], records: &[TestRecord<'_>]) -> Vec<u8> {
        let mut data = Vec::new();
        let mut add_sub = |kind: &[u8; 4], payload: &[u8]| {
            data.extend_from_slice(kind);
            data.extend_from_slice(&(payload.len() as u16).to_le_bytes());
            data.extend_from_slice(payload);
        };
        add_sub(b"HEDR", &[0u8; 12]);
        for master in masters {
            let mut payload = master.as_bytes().to_vec();
            payload.push(0);
            add_sub(b"MAST", &payload);
        }
        let header_size = 24 + data.len();
        let mut record_data = Vec::new();
        for (sig, form_id, editor, full) in records {
            let mut fields = Vec::new();
            let mut add_field = |kind: &[u8; 4], value: &str| {
                fields.extend_from_slice(kind);
                let mut payload = value.as_bytes().to_vec();
                payload.push(0);
                fields.extend_from_slice(&(payload.len() as u16).to_le_bytes());
                fields.extend_from_slice(&payload);
            };
            if let Some(editor) = editor {
                add_field(b"EDID", editor);
            }
            if let Some(full) = full {
                add_field(b"FULL", full);
            }
            record_data.extend_from_slice(*sig);
            record_data.extend_from_slice(&(fields.len() as u32).to_le_bytes());
            record_data.extend_from_slice(&0u32.to_le_bytes());
            record_data.extend_from_slice(&form_id.to_le_bytes());
            record_data.extend_from_slice(&[0u8; 8]);
            record_data.extend_from_slice(&fields);
        }
        let group_size = 24 + record_data.len();
        let mut bytes = Vec::new();
        bytes.extend_from_slice(b"TES4");
        bytes.extend_from_slice(&(data.len() as u32).to_le_bytes());
        bytes.extend_from_slice(&[0u8; 16]);
        bytes.extend_from_slice(&data);
        bytes.extend_from_slice(b"GRUP");
        bytes.extend_from_slice(&(group_size as u32).to_le_bytes());
        bytes.extend_from_slice(&[0u8; 16]);
        bytes.extend_from_slice(&record_data);
        let _ = header_size;
        bytes
    }

    #[test]
    fn cleans_trailing_unused_masters_safely() {
        let dir = std::env::temp_dir().join(format!(
            "modsmith-clean-masters-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|value| value.as_nanos())
                .unwrap_or(0)
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let unused_master = dir.join("Unused.esm");
        let master_bytes = build_plugin_in_groups(
            &["Fallout4.esm"],
            &[(
                b"KYWD",
                vec![(b"KYWD", 0x0100_0800, Some("MasterKeyword"), None)],
            )],
        );
        std::fs::write(&unused_master, master_bytes).unwrap();
        let mut paths = BTreeMap::new();
        paths.insert("Unused.esm".to_owned(), unused_master);

        let make_source = |reference: Option<u32>| -> Vec<u8> {
            let mut header = Vec::new();
            let mut add_header = |sig: &[u8; 4], payload: &[u8]| {
                header.extend_from_slice(sig);
                header.extend_from_slice(&(payload.len() as u16).to_le_bytes());
                header.extend_from_slice(payload);
            };
            add_header(b"HEDR", &[0u8; 12]);
            add_header(b"MAST", b"Fallout4.esm\0");
            add_header(b"MAST", b"Unused.esm\0");
            let mut fields = Vec::new();
            fields.extend_from_slice(b"EDID");
            fields.extend_from_slice(&5u16.to_le_bytes());
            fields.extend_from_slice(b"Test\0");
            if let Some(reference) = reference {
                fields.extend_from_slice(b"DATA");
                fields.extend_from_slice(&4u16.to_le_bytes());
                fields.extend_from_slice(&reference.to_le_bytes());
            }
            let mut record = Vec::new();
            record.extend_from_slice(b"ARMO");
            record.extend_from_slice(&(fields.len() as u32).to_le_bytes());
            record.extend_from_slice(&0u32.to_le_bytes());
            record.extend_from_slice(&0x0012_3456u32.to_le_bytes());
            record.extend_from_slice(&[0u8; 8]);
            record.extend_from_slice(&fields);
            let mut bytes = Vec::new();
            bytes.extend_from_slice(b"TES4");
            bytes.extend_from_slice(&(header.len() as u32).to_le_bytes());
            bytes.extend_from_slice(&[0u8; 16]);
            bytes.extend_from_slice(&header);
            bytes.extend_from_slice(b"GRUP");
            bytes.extend_from_slice(&((24 + record.len()) as u32).to_le_bytes());
            bytes.extend_from_slice(&[0u8; 16]);
            bytes.extend_from_slice(&record);
            bytes
        };

        let clean_source = dir.join("CleanSource.esp");
        std::fs::write(&clean_source, make_source(None)).unwrap();
        let clean_out = dir.join("CleanOut.esp");
        let report = clean_plugin_masters(&clean_source, &clean_out, &paths).unwrap();
        assert_eq!(report.removed_masters, vec!["Unused.esm".to_owned()]);
        assert_eq!(report.remaining_masters, vec!["Fallout4.esm".to_owned()]);
        let out_header = read_plugin_header(&clean_out).unwrap();
        assert_eq!(out_header.masters, vec!["Fallout4.esm".to_owned()]);
        assert_eq!(read_plugin_records(&clean_out).unwrap().len(), 1);

        let ref_source = dir.join("RefSource.esp");
        std::fs::write(&ref_source, make_source(Some(0x0100_0800))).unwrap();
        let ref_out = dir.join("RefOut.esp");
        let report = clean_plugin_masters(&ref_source, &ref_out, &paths).unwrap();
        assert!(report.removed_masters.is_empty());
        assert_eq!(
            read_plugin_header(&ref_out).unwrap().masters,
            vec!["Fallout4.esm".to_owned(), "Unused.esm".to_owned()]
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn parses_header_and_record_identifiers() {
        let bytes = build_plugin(
            &["Fallout4.esm"],
            &[(b"ARMO", 0x00123456, Some("TestArmor"), Some("Test Armor"))],
        );
        let header = parse_header(&bytes).unwrap();
        assert_eq!(header.masters, vec!["Fallout4.esm"]);
        let mut seen = false;
        let mut on_record = |sig: &[u8; 4],
                             form_id: u32,
                             _flags: u32,
                             _offset: usize,
                             _data_size: u32,
                             data: &[u8]| {
            seen = true;
            assert_eq!(sig, b"ARMO");
            assert_eq!(form_id, 0x00123456);
            let (edid, full) = parse_identifiers(data, false);
            assert_eq!(edid.as_deref(), Some("TestArmor"));
            assert_eq!(full.as_deref(), Some("Test Armor"));
        };
        scan_records(&bytes, header.data_end, bytes.len(), &mut on_record).unwrap();
        assert!(seen);
    }

    #[test]
    fn lists_plugin_records_with_identifiers() {
        let bytes = build_plugin(
            &["Fallout4.esm"],
            &[
                (b"ARMO", 0x00123456, Some("TestArmor"), Some("Test Armor")),
                (b"COBJ", 0x01000800, Some("Recipe"), None),
            ],
        );
        let dir = std::env::temp_dir().join(format!(
            "modsmith-list-records-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|value| value.as_nanos())
                .unwrap_or(0)
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let plugin = dir.join("Listed.esp");
        std::fs::write(&plugin, bytes).unwrap();
        let records = list_plugin_records(&plugin).unwrap();
        assert_eq!(records.len(), 2);
        assert_eq!(records[0].signature, "ARMO");
        assert_eq!(records[0].raw_form_id, 0x00123456);
        assert_eq!(records[0].editor_id.as_deref(), Some("TestArmor"));
        assert_eq!(records[0].full_name.as_deref(), Some("Test Armor"));
        assert_eq!(records[1].signature, "COBJ");
        assert_eq!(records[1].raw_form_id, 0x01000800);
        assert_eq!(records[1].editor_id.as_deref(), Some("Recipe"));
        assert!(records[1].offset > records[0].offset);
        let _ = std::fs::remove_dir_all(&dir);
    }
    #[test]
    fn bethesda_strings_roundtrip_utf8_and_cp1252() {
        assert_eq!(decode_bethesda_string(b"  Plain Name  "), "Plain Name");
        assert_eq!(
            decode_bethesda_string(b"Vault-Tec\x92s Caf\xe9"),
            "Vault-Tec\u{2019}s Caf\u{e9}"
        );
        let encoded = encode_bethesda_string("Vault-Tec\u{2019}s Caf\u{e9}").unwrap();
        assert_eq!(encoded, b"Vault-Tec\x92s Caf\xe9");
        assert_eq!(
            decode_bethesda_string(&encoded),
            "Vault-Tec\u{2019}s Caf\u{e9}"
        );
        assert!(encode_bethesda_string("\u{4E2D}").is_err());
    }

}
