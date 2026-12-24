//! Fallout 4 settlement scanner and read-only precombine/previs audit.
//!
//! The scanner reads the active plugin load order (through the same
//! `Plugins.txt` sync path as the rest of ModSmith, in dry-run mode) and finds:
//! workshop workbenches, map markers and workshop location records (`LCTN`).
//! The audit additionally inspects the player INIs, loose mod INIs and `CELL`
//! overrides that remove precombine/previs subrecords (`VISI`, `RVIS`, `PCMB`,
//! `XPRI`, `XCRI`). Nothing here writes plugins, saves, profiles or game data.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

use flate2::read::ZlibDecoder;
use serde::{Deserialize, Serialize};
use walkdir::WalkDir;

use crate::bethesda_ini;
use crate::error::{Error, Result};
use crate::games;
use crate::plugins::{self, PluginsSyncOptions};
use crate::records;
use crate::store::Store;

const RECORD_FLAG_COMPRESSED: u32 = 0x0004_0000;
const RECORD_FLAG_DELETED: u32 = 0x0000_0020;
const RECORD_FLAG_INITIALLY_DISABLED: u32 = 0x0000_0800;
const RECORD_FLAG_LOCALIZED: u32 = 0x0000_0080;
const RECORD_FLAG_LIGHT: u32 = 0x0000_0200;

const BASE_GAME_ORDER: [&str; 8] = [
    "Fallout4.esm",
    "DLCRobot.esm",
    "DLCworkshop01.esm",
    "DLCCoast.esm",
    "DLCworkshop02.esm",
    "DLCworkshop03.esm",
    "DLCNukaWorld.esm",
    "DLCUltraHighResolution.esm",
];

const MAP_MARKER_BASE_KEY: &str = "Fallout4.esm:000010";
const KEYWORD_WORKSHOP_SETTLEMENT_KEY: &str = "Fallout4.esm:083C9A";
const KEYWORD_WORKSHOP_KEY: &str = "Fallout4.esm:0234F1";
const KEYWORD_SETTLEMENT_KEY: &str = "Fallout4.esm:022611";
const COMMONWEALTH_WORLD_KEY: &str = "Fallout4.esm:00003C";
/// Base-game workshop link keywords used by All Settlements Extended and
/// vanilla workshop links to attach buildable primitives/borders to a workbench.
const WORKSHOP_LINK_KEYWORDS: [&str; 8] = [
    "Fallout4.esm:054BA6", // WorkshopItemKeyword
    "Fallout4.esm:054BA8", // WorkshopInternalPowersItem
    "Fallout4.esm:0B91E6", // WorkshopLinkedPrimitive
    "Fallout4.esm:1A0DD8", // WorkshopLinkedBuildAreaEdge
    "Fallout4.esm:22B5A7", // WorkshopLinkSandbox
    "Fallout4.esm:02E006", // RELinkMarker
    "Fallout4.esm:02A198", // WorkshopLinkSpawn
    "Fallout4.esm:038C0B", // WorkshopLinkCenter
];

const FIELD_VISI: u8 = 1 << 0;
const FIELD_RVIS: u8 = 1 << 1;
const FIELD_PCMB: u8 = 1 << 2;
const FIELD_XPRI: u8 = 1 << 3;
const FIELD_XCRI: u8 = 1 << 4;
const ALL_PRECOMBINE_FIELDS: u8 = FIELD_VISI | FIELD_RVIS | FIELD_PCMB | FIELD_XPRI | FIELD_XCRI;
const PRECOMBINE_MESH_FIELDS: u8 = FIELD_PCMB | FIELD_XPRI | FIELD_XCRI;
const PREVIS_FIELDS: u8 = FIELD_VISI | FIELD_RVIS;

const FO4_INI_FILES: [&str; 3] = ["Fallout4.ini", "Fallout4Prefs.ini", "Fallout4Custom.ini"];

/// Fallout 4 exterior worldspace cells are 4096 game units on each axis.
/// Grid coordinates are `floor(x / 4096)`, `floor(y / 4096)`.
const EXTERIOR_CELL_UNITS: f32 = 4096.0;

// Urban Boston heuristic: downtown/Cambridge/South Boston/Airport area in the
// Commonwealth worldspace. Kept deliberately simple and documented so the
// risk classifier stays transparent; cell names are checked as well.
const BOSTON_GRID_MIN_X: i32 = -5;
const BOSTON_GRID_MAX_X: i32 = 9;
const BOSTON_GRID_MIN_Y: i32 = -10;
const BOSTON_GRID_MAX_Y: i32 = 4;

const URBAN_NAME_KEYWORDS: [&str; 18] = [
    "boston",
    "diamondcity",
    "diamond city",
    "goodneighbor",
    "good neighbor",
    "faneuil",
    "financial",
    "theater",
    "theatre",
    "cambridge",
    "beaconhill",
    "beacon hill",
    "northend",
    "north end",
    "southboston",
    "south boston",
    "bunkerhill",
    "bunker hill",
];

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, PartialOrd, Ord, Default)]
#[serde(rename_all = "snake_case")]
pub enum Confidence {
    #[default]
    Low,
    Medium,
    High,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum PluginOrigin {
    #[default]
    Vanilla,
    Dlc,
    Mod,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, PartialOrd, Ord, Default)]
#[serde(rename_all = "snake_case")]
pub enum RiskLevel {
    #[default]
    Low,
    Medium,
    High,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq, Eq)]
pub struct PrecombineFieldCounts {
    pub visi: usize,
    pub rvis: usize,
    pub pcmb: usize,
    pub xpri: usize,
    pub xcri: usize,
}

impl PrecombineFieldCounts {
    fn add(&mut self, field: u8) {
        match field {
            FIELD_VISI => self.visi += 1,
            FIELD_RVIS => self.rvis += 1,
            FIELD_PCMB => self.pcmb += 1,
            FIELD_XPRI => self.xpri += 1,
            FIELD_XCRI => self.xcri += 1,
            _ => {}
        }
    }

    pub fn total(&self) -> usize {
        self.visi + self.rvis + self.pcmb + self.xpri + self.xcri
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq, Eq)]
pub struct PrecombineXcriStats {
    pub bytes: usize,
    /// Number of mesh hashes in the XCRI header (and unique hashes found).
    pub hashes: usize,
    /// Number of reference/hash pairs.
    pub pairs: usize,
    /// Number of distinct reference FormID low-24 values in the pairs.
    pub refs: usize,
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct SettlementCellInfo {
    pub cell_key: String,
    pub editor_id: Option<String>,
    pub full_name: Option<String>,
    pub grid: Option<[i32; 2]>,
    pub worldspace_key: Option<String>,
    pub worldspace_editor_id: Option<String>,
    pub interior: bool,
    /// How this cell was associated with the settlement: `main`, `xlcn`
    /// (CELL.XLCN), or `linked-ref` (REFR.XLKR to the workbench).
    #[serde(default)]
    pub source: Option<String>,
    /// True when the cell is associated with more than one settlement.
    #[serde(default)]
    pub shared: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SettlementInfo {
    /// Stable canonical key of the workbench REFR (or marker/location fallback):
    /// `<owner-plugin>:<low24 hex>`.
    pub key: String,
    pub display_name: String,
    pub editor_id: Option<String>,
    /// Canonical owner plugin of the workbench REFR (vanilla/DLC/mod).
    pub source_plugin: String,
    pub source_origin: PluginOrigin,
    /// Winning provider of the REFR record (same as source unless overridden).
    pub defining_plugin: Option<String>,
    /// 8-digit uppercase runtime FormID, suitable for `prid` in the console.
    pub workbench_ref_id: Option<String>,
    pub workbench_base_key: Option<String>,
    pub workbench_base_editor_id: Option<String>,
    pub workbench_initially_disabled: bool,
    /// 8-digit uppercase runtime FormID of the linked map marker, if any.
    pub marker_ref_id: Option<String>,
    pub marker_name: Option<String>,
    pub marker_editor_id: Option<String>,
    pub marker_key: Option<String>,
    pub marker_flags: Option<u8>,
    /// Marker type is not stored as a separate enum in Fallout 4 REFRs; flags
    /// are reported in `marker_flags`.
    pub marker_type: Option<String>,
    /// Main resolved settlement cell. For exterior settlements this is the
    /// marker's exterior cell (or the cell found from the marker position and
    /// worldspace grid), not the persistent holding cell where REFRs live.
    pub cell: Option<SettlementCellInfo>,
    /// Reliably related settlement cells. Currently this contains only the
    /// resolved main cell: Fallout 4 plugins describe a settlement across many
    /// exterior cells and do not carry a complete, reliable boundary list.
    #[serde(default)]
    pub cells: Vec<SettlementCellInfo>,
    /// How `cell` was resolved, e.g. `marker-parent-cell`,
    /// `marker-position-grid`, `workbench-parent-cell-interior`,
    /// `workbench-position-grid`, or a low-confidence parent-cell fallback.
    #[serde(default)]
    pub cell_source: Option<String>,
    /// Confidence of the cell resolution itself (separate from `confidence`,
    /// which describes the workbench/marker/location link).
    #[serde(default)]
    pub cell_confidence: Option<Confidence>,
    pub location_key: Option<String>,
    pub location_editor_id: Option<String>,
    pub location_name: Option<String>,
    pub location_keywords: Vec<String>,
    pub confidence: Confidence,
    pub match_reasons: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SettlementListReport {
    pub profile: String,
    pub game: String,
    pub data_dir: String,
    pub plugins_in_load_order: usize,
    pub plugins_scanned: usize,
    pub workbench_refs_found: usize,
    pub workbench_ref_occurrences: usize,
    pub map_markers_found: usize,
    pub map_marker_occurrences: usize,
    pub workshop_locations_found: usize,
    pub settlements: Vec<SettlementInfo>,
    pub warnings: Vec<String>,
    pub notes: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct GlobalIniFileAudit {
    pub name: String,
    pub path: Option<String>,
    pub exists: bool,
    pub relevant_settings: Vec<PrecombineIniSetting>,
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct PrecombineIniSetting {
    pub file: String,
    pub section: String,
    pub key: String,
    pub value: String,
    pub disables_precombines: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct ModIniPrecombineFinding {
    pub path: String,
    pub section: String,
    pub key: String,
    pub value: String,
    pub disables_precombines: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct GlobalPrecombineAudit {
    pub prefix_dir: Option<String>,
    pub documents_dir: Option<String>,
    pub files: Vec<GlobalIniFileAudit>,
    pub disabled_settings: Vec<PrecombineIniSetting>,
    pub mod_inis_scanned: usize,
    pub mod_ini_findings: Vec<ModIniPrecombineFinding>,
    pub warnings: Vec<String>,
    pub notes: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct PluginCellAudit {
    pub plugin: String,
    pub order: usize,
    pub base_game: bool,
    pub cell_records: usize,
    pub cell_overrides: usize,
    /// Overrides in which each target field is present in the overriding CELL.
    pub fields_present: PrecombineFieldCounts,
    /// Overrides in which each target field is absent in the overriding CELL.
    pub fields_missing: PrecombineFieldCounts,
    /// Overrides where a field present in the previous provider was removed.
    pub removed_fields: PrecombineFieldCounts,
    pub removes_precombine_fields: bool,
    pub cells_removing_fields: Vec<String>,
    pub cells_missing_fields: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct CellAudit {
    pub cell_key: String,
    pub editor_id: Option<String>,
    pub full_name: Option<String>,
    pub worldspace_key: Option<String>,
    pub grid: Option<[i32; 2]>,
    pub interior: bool,
    /// Plugins that override this CELL record (excluding the original provider).
    pub plugins: Vec<String>,
    pub base_plugin: Option<String>,
    pub winning_plugin: String,
    pub base_fields_present: Vec<String>,
    pub winning_fields_present: Vec<String>,
    /// All target precombine/previs fields absent in the winning CELL.
    pub winning_fields_missing: Vec<String>,
    /// Target fields that were removed by at least one override relative to the
    /// previous provider (the winning record may or may not have restored them).
    pub removed_fields: Vec<String>,
    pub base_had_precombines: bool,
    pub base_had_previs: bool,
    pub winning_has_precombines: bool,
    pub winning_has_previs: bool,
    pub winning_xcri: Option<PrecombineXcriStats>,
    pub base_xcri: Option<PrecombineXcriStats>,
    pub override_count: usize,
    pub risk: RiskLevel,
    pub risk_score: u32,
    pub risk_reasons: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct SettlementAudit {
    pub key: String,
    pub display_name: String,
    pub source_plugin: String,
    pub source_origin: PluginOrigin,
    pub workbench_ref_id: Option<String>,
    pub marker_ref_id: Option<String>,
    pub confidence: Confidence,
    pub cell_key: Option<String>,
    pub cell_editor_id: Option<String>,
    pub cell_grid: Option<[i32; 2]>,
    pub cell_worldspace: Option<String>,
    #[serde(default)]
    pub cells: Vec<SettlementCellInfo>,
    #[serde(default)]
    pub cell_source: Option<String>,
    #[serde(default)]
    pub cell_confidence: Option<Confidence>,
    pub winning_cell_plugin: Option<String>,
    pub winning_cell_fields_present: Vec<String>,
    pub winning_cell_fields_missing: Vec<String>,
    pub winning_cell_has_precombines: Option<bool>,
    pub winning_cell_has_previs: Option<bool>,
    pub winning_cell_xcri: Option<PrecombineXcriStats>,
    pub cell_override_plugins: Vec<String>,
    pub cell_affected: bool,
    pub cell_removed_fields: Vec<String>,
    pub cell_risk: Option<RiskLevel>,
    pub cell_risk_score: Option<u32>,
    /// Number of resolved settlement cells (main + extensions).
    #[serde(default)]
    pub cell_count: usize,
    /// Number of those cells present in the CELL audit.
    #[serde(default)]
    pub audited_cell_count: usize,
    /// Number of audited settlement cells with removed precombine/previs fields.
    #[serde(default)]
    pub affected_cell_count: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SettlementAuditReport {
    pub profile: String,
    pub game: String,
    pub data_dir: String,
    pub game_root: String,
    pub prefix_dir: Option<String>,
    pub plugins_in_load_order: usize,
    pub plugins_scanned: usize,
    pub global_precombine: GlobalPrecombineAudit,
    pub plugin_cell_audits: Vec<PluginCellAudit>,
    pub cells: Vec<CellAudit>,
    pub settlements: Vec<SettlementAudit>,
    pub warnings: Vec<String>,
    pub notes: Vec<String>,
}

// ---------------------------------------------------------------------------
// Low-level Bethesda plugin parsing helpers
// ---------------------------------------------------------------------------

fn u32_at(bytes: &[u8], offset: usize) -> Option<u32> {
    let slice = bytes.get(offset..offset + 4)?;
    Some(u32::from_le_bytes([slice[0], slice[1], slice[2], slice[3]]))
}

fn f32_at(bytes: &[u8], offset: usize) -> Option<f32> {
    let slice = bytes.get(offset..offset + 4)?;
    Some(f32::from_le_bytes([slice[0], slice[1], slice[2], slice[3]]))
}

fn decode_text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).trim().to_owned()
}

fn cstr(bytes: &[u8]) -> String {
    let end = bytes
        .iter()
        .position(|byte| *byte == 0)
        .unwrap_or(bytes.len());
    decode_text(&bytes[..end])
}

fn text_payload(payload: &[u8]) -> Option<String> {
    let end = payload
        .iter()
        .position(|byte| *byte == 0)
        .unwrap_or(payload.len());
    let bytes = &payload[..end];
    if bytes.is_empty() {
        return None;
    }
    let printable = bytes
        .iter()
        .all(|byte| (0x20..0x7F).contains(byte) || *byte >= 0xA0);
    if !printable {
        return None;
    }
    Some(decode_text(bytes))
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

fn walk_subrecords(data: &[u8], mut on_field: impl FnMut(&[u8; 4], &[u8])) -> bool {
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
            let real_size = u32_at(data, offset + 6).unwrap_or(0) as usize;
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

fn contains_ascii_ci(haystack: &[u8], needle: &[u8]) -> bool {
    if needle.is_empty() || needle.len() > haystack.len() {
        return false;
    }
    haystack
        .windows(needle.len())
        .any(|window| window.eq_ignore_ascii_case(needle))
}

#[derive(Debug, Clone)]
struct PluginHeader {
    flags: u32,
    masters: Vec<String>,
    data_end: usize,
}

fn read_plugin_header_prefix(path: &Path) -> Result<PluginHeader> {
    let mut file = std::fs::File::open(path)?;
    let mut fixed = [0u8; 24];
    file.read_exact(&mut fixed)
        .map_err(|_| Error::Invalid(format!("truncated TES4 header: {}", path.display())))?;
    if &fixed[0..4] != b"TES4" {
        return Err(Error::Invalid(format!(
            "file is not a TES4 plugin: {}",
            path.display()
        )));
    }
    let data_size = u32_at(&fixed, 4)
        .ok_or_else(|| Error::Invalid("truncated TES4 header".to_owned()))?
        as usize;
    if data_size > 16 * 1024 * 1024 {
        return Err(Error::Invalid(format!(
            "TES4 header is implausibly large: {}",
            path.display()
        )));
    }
    let mut data = vec![0u8; data_size];
    file.read_exact(&mut data)
        .map_err(|_| Error::Invalid(format!("truncated TES4 header: {}", path.display())))?;
    let flags = u32_at(&fixed, 8).unwrap_or(0);
    let mut masters = Vec::new();
    let mut offset = 0usize;
    while offset + 6 <= data.len() {
        let sig = &data[offset..offset + 4];
        let size = u16::from_le_bytes([data[offset + 4], data[offset + 5]]) as usize;
        let start = offset + 6;
        let Some(end) = start.checked_add(size) else {
            break;
        };
        if end > data.len() {
            break;
        }
        if sig == b"MAST" {
            masters.push(cstr(&data[start..end]));
        }
        offset = end;
    }
    Ok(PluginHeader {
        flags,
        masters,
        data_end: 24 + data_size,
    })
}

type RecordVisitor<'a> =
    &'a mut dyn FnMut(&[u8; 4], u32, u32, usize, &[u8], Option<u32>, Option<u32>);

fn walk_groups(
    bytes: &[u8],
    start: usize,
    end: usize,
    cell_ctx: Option<u32>,
    world_ctx: Option<u32>,
    on_record: RecordVisitor<'_>,
) -> Result<()> {
    let limit = end.min(bytes.len());
    let mut offset = start;
    while offset + 4 <= limit {
        if &bytes[offset..offset + 4] == b"GRUP" {
            if offset + 24 > limit {
                return Err(Error::Invalid("truncated GRUP header".to_owned()));
            }
            let group_size = u32_at(bytes, offset + 4)
                .ok_or_else(|| Error::Invalid("bad GRUP size".to_owned()))?
                as usize;
            if group_size < 24 || offset + group_size > limit {
                return Err(Error::Invalid("GRUP extends past end of plugin".to_owned()));
            }
            let label = u32_at(bytes, offset + 8).unwrap_or(0);
            let group_type = u32_at(bytes, offset + 12).unwrap_or(0);
            let mut next_cell = cell_ctx;
            let mut next_world = world_ctx;
            match group_type {
                0 => {
                    next_cell = None;
                    next_world = None;
                }
                1 => {
                    next_world = Some(label);
                    next_cell = None;
                }
                6 | 8 | 9 | 10 => {
                    next_cell = Some(label);
                }
                _ => {}
            }
            walk_groups(
                bytes,
                offset + 24,
                offset + group_size,
                next_cell,
                next_world,
                on_record,
            )?;
            offset += group_size;
            continue;
        }
        if offset + 24 > limit {
            break;
        }
        let data_size = u32_at(bytes, offset + 4)
            .ok_or_else(|| Error::Invalid("bad record size".to_owned()))?
            as usize;
        let flags = u32_at(bytes, offset + 8)
            .ok_or_else(|| Error::Invalid("bad record flags".to_owned()))?;
        let raw_form_id = u32_at(bytes, offset + 12)
            .ok_or_else(|| Error::Invalid("bad record FormID".to_owned()))?;
        let start = offset + 24;
        let end = start
            .checked_add(data_size)
            .ok_or_else(|| Error::Invalid("record size overflow".to_owned()))?;
        if end > limit {
            return Err(Error::Invalid(
                "record extends past end of plugin".to_owned(),
            ));
        }
        let Ok(sig) = <&[u8; 4]>::try_from(&bytes[offset..offset + 4]) else {
            return Err(Error::Invalid("invalid record signature".to_owned()));
        };
        on_record(
            sig,
            raw_form_id,
            flags,
            offset,
            &bytes[start..end],
            cell_ctx,
            world_ctx,
        );
        offset = end;
    }
    Ok(())
}

fn resolve_owner<'a>(plugin_name: &'a str, masters: &'a [String], raw_form_id: u32) -> &'a str {
    let high = (raw_form_id >> 24) as usize;
    if high == 0xFE {
        plugin_name
    } else if high < masters.len() {
        &masters[high]
    } else {
        plugin_name
    }
}

fn canonical_key(plugin_name: &str, masters: &[String], raw_form_id: u32) -> String {
    let owner = resolve_owner(plugin_name, masters, raw_form_id);
    let low = raw_form_id & 0x00FF_FFFF;
    format!("{owner}:{low:06X}")
}

fn key_low(key: &str) -> Option<u32> {
    u32::from_str_radix(key.rsplit(':').next()?, 16).ok()
}

fn grid_from_position(position: [f32; 3]) -> [i32; 2] {
    [
        (position[0] / EXTERIOR_CELL_UNITS).floor() as i32,
        (position[1] / EXTERIOR_CELL_UNITS).floor() as i32,
    ]
}

fn find_cell_at_grid(
    cells: &HashMap<String, CellMeta>,
    world_key: &str,
    grid: [i32; 2],
) -> Option<String> {
    let mut matches: Vec<&String> = cells
        .iter()
        .filter(|(_, meta)| {
            !meta.interior
                && meta.grid == Some(grid)
                && meta
                    .world_key
                    .as_deref()
                    .is_some_and(|key| key_eq(key, world_key))
        })
        .map(|(key, _)| key)
        .collect();
    matches.sort();
    matches.first().map(|key| (*key).clone())
}

fn make_settlement_cell_info(
    cell_key: &str,
    cells: &HashMap<String, CellMeta>,
    worlds: &HashMap<String, WorldInfo>,
    fallback_world_key: Option<&str>,
    fallback_interior: bool,
) -> SettlementCellInfo {
    let meta = cells.get(cell_key);
    let world_key = meta
        .and_then(|meta| meta.world_key.clone())
        .or_else(|| fallback_world_key.map(str::to_owned));
    let world_editor_id = world_key
        .as_deref()
        .and_then(|key| worlds.get(key))
        .and_then(|world| world.editor_id.clone());
    SettlementCellInfo {
        cell_key: cell_key.to_owned(),
        editor_id: meta.and_then(|meta| meta.editor_id.clone()),
        full_name: meta.and_then(|meta| meta.full_name.clone()),
        grid: meta.and_then(|meta| meta.grid),
        worldspace_key: world_key,
        worldspace_editor_id: world_editor_id,
        interior: meta.map(|meta| meta.interior).unwrap_or(fallback_interior),
        source: None,
        shared: false,
    }
}

fn resolve_settlement_cell(
    workbench: Option<&RefCandidate>,
    marker: Option<&RefCandidate>,
    cells: &HashMap<String, CellMeta>,
    worlds: &HashMap<String, WorldInfo>,
) -> (
    Option<SettlementCellInfo>,
    Option<String>,
    Option<Confidence>,
) {
    let workbench_world = workbench.and_then(|workbench| {
        workbench.world_key.clone().or_else(|| {
            workbench
                .cell_key
                .as_ref()
                .and_then(|key| cells.get(key))
                .and_then(|meta| meta.world_key.clone())
        })
    });

    // A workbench genuinely placed in an interior CELL group always keeps its
    // own interior cell (Home Plate, Vault 88, Mechanist's Lair, basements...).
    if let Some(workbench) = workbench
        && let Some(cell_key) = workbench.cell_key.as_deref()
    {
        let meta = cells.get(cell_key);
        let interior = meta
            .map(|meta| meta.interior)
            .unwrap_or(workbench.world_key.is_none());
        if interior {
            let info = make_settlement_cell_info(
                cell_key,
                cells,
                worlds,
                workbench_world.as_deref(),
                true,
            );
            return (
                Some(info),
                Some("workbench-parent-cell-interior".to_owned()),
                Some(Confidence::High),
            );
        }
    }

    // Exterior settlements: prefer the linked marker's cell hierarchy, then
    // its worldspace position/grid when the marker REFR itself sits in the
    // worldspace persistent holding cell (the usual Fallout 4 layout).
    if let Some(marker) = marker {
        let marker_world = marker
            .world_key
            .clone()
            .or_else(|| {
                marker
                    .cell_key
                    .as_ref()
                    .and_then(|key| cells.get(key))
                    .and_then(|meta| meta.world_key.clone())
            })
            .or_else(|| workbench_world.clone());
        if let Some(cell_key) = marker.cell_key.as_deref() {
            let meta = cells.get(cell_key);
            let interior = meta.is_some_and(|meta| meta.interior)
                || (meta.is_none() && marker.world_key.is_none());
            if interior {
                let info = make_settlement_cell_info(
                    cell_key,
                    cells,
                    worlds,
                    marker_world.as_deref(),
                    true,
                );
                return (
                    Some(info),
                    Some("marker-parent-cell-interior".to_owned()),
                    Some(Confidence::High),
                );
            }
            if let Some(position) = marker.position {
                let grid = grid_from_position(position);
                if let Some(meta) = meta
                    && meta.grid == Some(grid)
                    && meta.world_key.as_deref().is_none_or(|world| {
                        marker_world
                            .as_deref()
                            .is_none_or(|marker_world| key_eq(world, marker_world))
                    })
                {
                    let info = make_settlement_cell_info(
                        cell_key,
                        cells,
                        worlds,
                        marker_world.as_deref(),
                        false,
                    );
                    return (
                        Some(info),
                        Some("marker-parent-cell".to_owned()),
                        Some(Confidence::High),
                    );
                }
                if let Some(world_key) = marker_world.as_deref()
                    && let Some(target_key) = find_cell_at_grid(cells, world_key, grid)
                {
                    let info = make_settlement_cell_info(
                        &target_key,
                        cells,
                        worlds,
                        Some(world_key),
                        false,
                    );
                    return (
                        Some(info),
                        Some("marker-position-grid".to_owned()),
                        Some(Confidence::High),
                    );
                }
            } else if meta.is_some() {
                let same_as_workbench = workbench
                    .and_then(|workbench| workbench.cell_key.as_deref())
                    .is_some_and(|workbench_key| key_eq(workbench_key, cell_key));
                let workbench_has_position = workbench.is_some_and(|wb| wb.position.is_some());
                if !(same_as_workbench && workbench_has_position) {
                    let info = make_settlement_cell_info(
                        cell_key,
                        cells,
                        worlds,
                        marker_world.as_deref(),
                        false,
                    );
                    return (
                        Some(info),
                        Some("marker-parent-cell-unverified".to_owned()),
                        Some(Confidence::Medium),
                    );
                }
            }
        } else if let Some(position) = marker.position
            && let Some(world_key) = marker_world.as_deref()
            && let Some(target_key) =
                find_cell_at_grid(cells, world_key, grid_from_position(position))
        {
            let info =
                make_settlement_cell_info(&target_key, cells, worlds, Some(world_key), false);
            return (
                Some(info),
                Some("marker-position-grid".to_owned()),
                Some(Confidence::High),
            );
        }
    }

    // No usable marker cell: use a workbench that sits directly in an exterior
    // cell, else its position/grid, else fall back to its parent cell.
    if let Some(workbench) = workbench
        && let Some(cell_key) = workbench.cell_key.as_deref()
    {
        let meta = cells.get(cell_key);
        if let Some(position) = workbench.position {
            let grid = grid_from_position(position);
            if meta.is_some_and(|meta| meta.grid == Some(grid)) {
                let info = make_settlement_cell_info(
                    cell_key,
                    cells,
                    worlds,
                    workbench_world.as_deref(),
                    false,
                );
                return (
                    Some(info),
                    Some("workbench-parent-cell".to_owned()),
                    Some(Confidence::High),
                );
            }
            if let Some(world_key) = workbench_world.as_deref()
                && let Some(target_key) = find_cell_at_grid(cells, world_key, grid)
            {
                let info =
                    make_settlement_cell_info(&target_key, cells, worlds, Some(world_key), false);
                return (
                    Some(info),
                    Some("workbench-position-grid".to_owned()),
                    Some(Confidence::Medium),
                );
            }
        }
        if meta.is_some() {
            let info = make_settlement_cell_info(
                cell_key,
                cells,
                worlds,
                workbench_world.as_deref(),
                false,
            );
            return (
                Some(info),
                Some("workbench-parent-cell-fallback".to_owned()),
                Some(Confidence::Low),
            );
        }
    }

    if let Some(marker) = marker
        && let Some(cell_key) = marker.cell_key.as_deref()
    {
        let world = marker
            .world_key
            .clone()
            .or_else(|| {
                marker
                    .cell_key
                    .as_ref()
                    .and_then(|key| cells.get(key))
                    .and_then(|meta| meta.world_key.clone())
            })
            .or_else(|| workbench_world.clone());
        let info = make_settlement_cell_info(
            cell_key,
            cells,
            worlds,
            world.as_deref(),
            marker.world_key.is_none(),
        );
        return (
            Some(info),
            Some("marker-parent-cell-fallback".to_owned()),
            Some(Confidence::Low),
        );
    }
    if let Some(workbench) = workbench
        && let Some(cell_key) = workbench.cell_key.as_deref()
    {
        let info = make_settlement_cell_info(
            cell_key,
            cells,
            worlds,
            workbench_world.as_deref(),
            workbench.world_key.is_none(),
        );
        return (
            Some(info),
            Some("workbench-parent-cell-fallback".to_owned()),
            Some(Confidence::Low),
        );
    }
    (None, None, None)
}

fn key_eq(left: &str, right: &str) -> bool {
    left.eq_ignore_ascii_case(right)
}

fn plugin_origin(plugin_name: &str) -> PluginOrigin {
    if plugin_name.eq_ignore_ascii_case("Fallout4.esm") {
        PluginOrigin::Vanilla
    } else if records::is_official_base_plugin(plugin_name) {
        PluginOrigin::Dlc
    } else {
        PluginOrigin::Mod
    }
}

fn is_plugin_file_name(name: &str) -> bool {
    name.rsplit_once('.')
        .map(|(_, ext)| {
            ext.eq_ignore_ascii_case("esp")
                || ext.eq_ignore_ascii_case("esm")
                || ext.eq_ignore_ascii_case("esl")
        })
        .unwrap_or(false)
}

fn game_root_from_data(data_dir: &Path) -> PathBuf {
    if data_dir
        .file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| name.eq_ignore_ascii_case("data"))
    {
        data_dir
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_else(|| data_dir.to_path_buf())
    } else {
        data_dir.to_path_buf()
    }
}

fn find_ci_file(dir: &Path, wanted: &str) -> Option<PathBuf> {
    let entries = std::fs::read_dir(dir).ok()?;
    let mut fallback = None;
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if name == wanted {
            return Some(entry.path());
        }
        if fallback.is_none() && name.eq_ignore_ascii_case(wanted) {
            fallback = Some(entry.path());
        }
    }
    fallback
}

fn find_ci_path_components(base: &Path, components: &[&str]) -> Option<PathBuf> {
    let mut current = base.to_path_buf();
    for component in components {
        if !current.is_dir() {
            return None;
        }
        let entries = std::fs::read_dir(&current).ok()?;
        let mut chosen = None;
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if name == *component {
                chosen = Some(entry.path());
                break;
            }
            if chosen.is_none() && name.eq_ignore_ascii_case(component) {
                chosen = Some(entry.path());
            }
        }
        current = chosen?;
    }
    Some(current)
}

// ---------------------------------------------------------------------------
// Active plugin load order
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
struct ActivePlugin {
    order: usize,
    name: String,
    path: PathBuf,
    base_game: bool,
    is_light: bool,
    flags: u32,
    masters: Vec<String>,
    header_end: usize,
    full_index: Option<u32>,
    light_index: Option<u32>,
}

impl ActivePlugin {
    fn localized(&self) -> bool {
        self.flags & RECORD_FLAG_LOCALIZED != 0
    }
}

struct ScanContext {
    profile: String,
    game: String,
    data_dir: PathBuf,
    game_root: PathBuf,
    prefix: Option<PathBuf>,
    plugins: Vec<ActivePlugin>,
    warnings: Vec<String>,
    notes: Vec<String>,
}

fn prepare_context(
    store: &Store,
    profile_name: &str,
    game_path: Option<&Path>,
    prefix_override: Option<&Path>,
) -> Result<ScanContext> {
    let profile = store.load_profile(profile_name)?;
    if profile.game != "fo4" {
        return Err(Error::Invalid(format!(
            "settlement scanner is Fallout 4 only (profile '{}' is '{}')",
            profile_name, profile.game
        )));
    }
    let install = games::detect_fo4(game_path)?
        .ok_or_else(|| Error::NotFound("Fallout 4 install not found".to_owned()))?;
    let data_dir = PathBuf::from(&install.data_dir);
    let game_root = game_root_from_data(&data_dir);
    let prefix = prefix_override
        .map(Path::to_path_buf)
        .or_else(|| install.prefix_dir.as_ref().map(PathBuf::from));
    let report = plugins::sync_plugins_with_options(
        store,
        profile_name,
        game_path,
        prefix_override,
        true,
        &PluginsSyncOptions::default(),
    )?;
    let mut warnings: Vec<String> = report.plugin_rule_warnings.clone();
    let mut notes: Vec<String> = Vec::new();

    let mut available: HashMap<String, (String, PathBuf)> = HashMap::new();
    if let Ok(entries) = std::fs::read_dir(&data_dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            if !path.is_file() {
                continue;
            }
            let Some(name) = path.file_name().and_then(|name| name.to_str()) else {
                continue;
            };
            if !is_plugin_file_name(name) {
                continue;
            }
            available.insert(name.to_ascii_lowercase(), (name.to_owned(), path));
        }
    } else {
        warnings.push(format!(
            "could not read Fallout 4 Data directory: {}",
            data_dir.display()
        ));
    }

    let mut wanted: Vec<String> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    let mut push_wanted = |name: &str, wanted: &mut Vec<String>| {
        let lower = name.to_ascii_lowercase();
        if seen.insert(lower) {
            wanted.push(name.to_owned());
        }
    };
    for base in BASE_GAME_ORDER {
        push_wanted(base, &mut wanted);
    }
    for cc in &report.cc_plugins {
        push_wanted(cc, &mut wanted);
    }
    for line in &report.final_lines {
        let trimmed = line.trim();
        let Some(name) = trimmed.strip_prefix('*') else {
            continue;
        };
        if is_plugin_file_name(name) {
            push_wanted(name, &mut wanted);
        }
    }

    let mut plugins_out: Vec<ActivePlugin> = Vec::new();
    let mut order = 0usize;
    for wanted_name in wanted {
        let key = wanted_name.to_ascii_lowercase();
        let Some((actual_name, path)) = available.get(&key) else {
            warnings.push(format!(
                "active plugin '{wanted_name}' was not found in {}",
                data_dir.display()
            ));
            continue;
        };
        match read_plugin_header_prefix(path) {
            Ok(header) => {
                if header.data_end
                    > std::fs::metadata(path)
                        .map(|m| m.len() as usize)
                        .unwrap_or(0)
                {
                    warnings.push(format!(
                        "skipping plugin '{actual_name}': header extends past end of file"
                    ));
                    continue;
                }
                let is_light = header.flags & RECORD_FLAG_LIGHT != 0
                    || actual_name.to_ascii_lowercase().ends_with(".esl");
                plugins_out.push(ActivePlugin {
                    order,
                    name: actual_name.clone(),
                    path: path.clone(),
                    base_game: records::is_official_base_plugin(actual_name),
                    is_light,
                    flags: header.flags,
                    masters: header.masters,
                    header_end: header.data_end,
                    full_index: None,
                    light_index: None,
                });
                order += 1;
            }
            Err(error) => warnings.push(format!("skipping plugin '{actual_name}': {error}")),
        }
    }

    let mut full_next = 0u32;
    let mut light_next = 0u32;
    for plugin in &mut plugins_out {
        if plugin.is_light {
            plugin.light_index = Some(light_next);
            light_next += 1;
        } else {
            plugin.full_index = Some(full_next);
            full_next += 1;
        }
    }
    if light_next > 0x1000 {
        warnings.push(format!(
            "load order has {light_next} light plugins, beyond the 4096 light-plugin FormID range"
        ));
    }
    if full_next > 0xFE {
        warnings.push(format!(
            "load order has {full_next} full plugins, beyond the 254 full-plugin FormID range"
        ));
    }
    notes.push(format!(
        "active Fallout 4 load order: {} plugin(s) ({} base/DLC/CC, {} other)",
        plugins_out.len(),
        plugins_out.iter().filter(|plugin| plugin.base_game).count(),
        plugins_out
            .iter()
            .filter(|plugin| !plugin.base_game)
            .count()
    ));
    Ok(ScanContext {
        profile: profile_name.to_owned(),
        game: profile.game,
        data_dir,
        game_root,
        prefix,
        plugins: plugins_out,
        warnings,
        notes,
    })
}

#[derive(Debug, Clone, Copy)]
enum RuntimeSlot {
    Full(u32),
    Light(u32),
}

struct FormIdResolver {
    slots: HashMap<String, RuntimeSlot>,
}

impl FormIdResolver {
    fn new(plugins: &[ActivePlugin]) -> Self {
        let mut slots = HashMap::new();
        for plugin in plugins {
            let slot = if let Some(index) = plugin.light_index {
                RuntimeSlot::Light(index)
            } else {
                RuntimeSlot::Full(plugin.full_index.unwrap_or(0))
            };
            slots.insert(plugin.name.to_ascii_lowercase(), slot);
        }
        Self { slots }
    }

    fn runtime_id(&self, owner: &str, raw_or_low: u32) -> u32 {
        let low = raw_or_low & 0x00FF_FFFF;
        match self.slots.get(&owner.to_ascii_lowercase()) {
            Some(RuntimeSlot::Full(index)) => ((index & 0xFF) << 24) | low,
            Some(RuntimeSlot::Light(index)) => {
                0xFE00_0000 | ((index & 0xFFF) << 12) | (low & 0xFFF)
            }
            None => low,
        }
    }
}

// ---------------------------------------------------------------------------
// Fallout 4 localized strings (loose .STRINGS or BA2 Interface/Main archives)
// ---------------------------------------------------------------------------

struct LocalizedStrings {
    data_dir: PathBuf,
    cache: HashMap<String, Option<HashMap<u32, String>>>,
    warnings: Vec<String>,
}

impl LocalizedStrings {
    fn new(data_dir: &Path) -> Self {
        Self {
            data_dir: data_dir.to_path_buf(),
            cache: HashMap::new(),
            warnings: Vec::new(),
        }
    }

    fn resolve(&mut self, plugin_name: &str, localized: bool, payload: &[u8]) -> Option<String> {
        if localized && payload.len() == 4 {
            let id = u32::from_le_bytes([payload[0], payload[1], payload[2], payload[3]]);
            if let Some(table) = self.table_for(plugin_name)
                && let Some(value) = table.get(&id)
                && !value.is_empty()
            {
                return Some(value.clone());
            }
        }
        text_payload(payload)
    }

    fn table_for(&mut self, plugin_name: &str) -> Option<&HashMap<u32, String>> {
        let key = plugin_name.to_ascii_lowercase();
        if !self.cache.contains_key(&key) {
            let table = self.load_table(plugin_name);
            self.cache.insert(key.clone(), table);
        }
        self.cache.get(&key).and_then(|value| value.as_ref())
    }

    fn load_table(&mut self, plugin_name: &str) -> Option<HashMap<u32, String>> {
        let stem = Path::new(plugin_name).file_stem()?.to_str()?.to_owned();
        let file_name = format!("{stem}_en.STRINGS");
        if let Some(strings_dir) = find_ci_path_components(&self.data_dir, &["Strings"])
            && let Some(path) = find_ci_file(&strings_dir, &file_name)
        {
            match std::fs::read(&path) {
                Ok(bytes) => {
                    if let Some(table) = parse_string_table(&bytes) {
                        return Some(table);
                    }
                    self.warnings.push(format!(
                        "could not parse Fallout 4 string table {}",
                        path.display()
                    ));
                }
                Err(error) => self.warnings.push(format!(
                    "could not read Fallout 4 string table {}: {error}",
                    path.display()
                )),
            }
        }
        let target = format!("strings/{file_name}").to_ascii_lowercase();
        let ba2_names: Vec<String> = if stem.eq_ignore_ascii_case("Fallout4") {
            vec!["Fallout4 - Interface.ba2".to_owned()]
        } else {
            vec![
                format!("{stem} - Main.ba2"),
                format!("{stem} - Interface.ba2"),
            ]
        };
        for ba2_name in ba2_names {
            let Some(path) = find_ci_file(&self.data_dir, &ba2_name) else {
                continue;
            };
            if let Some(bytes) = extract_ba2_file(&path, &target)
                && let Some(table) = parse_string_table(&bytes)
            {
                return Some(table);
            }
        }
        None
    }
}

fn parse_string_table(bytes: &[u8]) -> Option<HashMap<u32, String>> {
    if bytes.len() < 8 {
        return None;
    }
    let count = u32_at(bytes, 0)? as usize;
    let data_size = u32_at(bytes, 4)? as usize;
    let table_end = 8usize.checked_add(count.checked_mul(8)?)?;
    if table_end > bytes.len() || table_end.checked_add(data_size)? > bytes.len() {
        return None;
    }
    let data = &bytes[table_end..table_end + data_size];
    let mut out = HashMap::with_capacity(count.min(100_000));
    for index in 0..count {
        let base = 8 + index * 8;
        let id = u32_at(bytes, base)?;
        let offset = u32_at(bytes, base + 4)? as usize;
        if offset >= data.len() {
            continue;
        }
        let end = data[offset..]
            .iter()
            .position(|byte| *byte == 0)
            .map(|pos| offset + pos)
            .unwrap_or(data.len());
        let value = decode_text(&data[offset..end]);
        if !value.is_empty() {
            out.insert(id, value);
        }
    }
    Some(out)
}

fn extract_ba2_file(ba2_path: &Path, target_lower: &str) -> Option<Vec<u8>> {
    let mut file = std::fs::File::open(ba2_path).ok()?;
    let mut header = [0u8; 24];
    file.read_exact(&mut header).ok()?;
    if &header[0..4] != b"BTDX" || &header[8..12] != b"GNRL" {
        return None;
    }
    let file_count = u32_at(&header, 12)? as usize;
    let name_table = u64::from_le_bytes([
        header[16], header[17], header[18], header[19], header[20], header[21], header[22],
        header[23],
    ]);
    file.seek(SeekFrom::Start(name_table)).ok()?;
    let mut target_index = None;
    for index in 0..file_count {
        let mut len_bytes = [0u8; 2];
        file.read_exact(&mut len_bytes).ok()?;
        let len = u16::from_le_bytes(len_bytes) as usize;
        let mut name_bytes = vec![0u8; len];
        file.read_exact(&mut name_bytes).ok()?;
        let name = String::from_utf8_lossy(&name_bytes)
            .trim_end_matches('\0')
            .replace('\\', "/")
            .to_ascii_lowercase();
        if name == target_lower {
            target_index = Some(index);
            break;
        }
    }
    let index = target_index?;
    let mut record_offset = 24u64;
    for current in 0..=index {
        file.seek(SeekFrom::Start(record_offset)).ok()?;
        let mut record = [0u8; 16];
        file.read_exact(&mut record).ok()?;
        let chunk_count = record[13] as u64;
        if current == index {
            if chunk_count == 0 {
                return Some(Vec::new());
            }
            let mut chunk = [0u8; 20];
            file.read_exact(&mut chunk).ok()?;
            let offset = u64::from_le_bytes(chunk[0..8].try_into().ok()?);
            let packed = u32::from_le_bytes(chunk[8..12].try_into().ok()?);
            let unpacked = u32::from_le_bytes(chunk[12..16].try_into().ok()?);
            let stored = if packed > 0 { packed } else { unpacked } as usize;
            file.seek(SeekFrom::Start(offset)).ok()?;
            let mut bytes = vec![0u8; stored];
            file.read_exact(&mut bytes).ok()?;
            if packed > 0 {
                for candidate in [&bytes[..], bytes.get(4..).unwrap_or(&[])] {
                    let mut decoder = ZlibDecoder::new(candidate);
                    let mut out = Vec::new();
                    if decoder.read_to_end(&mut out).is_ok() && !out.is_empty() {
                        return Some(out);
                    }
                }
                return None;
            }
            return Some(bytes);
        }
        record_offset = record_offset.checked_add(16 + chunk_count * 20)?;
    }
    None
}

// ---------------------------------------------------------------------------
// Settlement name matching and discovery .bat output
// ---------------------------------------------------------------------------

fn split_identifier_tokens(raw: &str) -> Vec<String> {
    let chars: Vec<char> = raw.chars().collect();
    let mut tokens = Vec::new();
    let mut current = String::new();
    for (index, ch) in chars.iter().copied().enumerate() {
        let prev = index.checked_sub(1).map(|i| chars[i]);
        let next = chars.get(index + 1).copied();
        let boundary = !ch.is_ascii_alphanumeric()
            || (ch.is_ascii_uppercase()
                && !current.is_empty()
                && prev.is_some_and(|p| {
                    p.is_ascii_lowercase()
                        || p.is_ascii_digit()
                        || (p.is_ascii_uppercase() && next.is_some_and(|n| n.is_ascii_lowercase()))
                }));
        if boundary {
            if !current.is_empty() {
                tokens.push(std::mem::take(&mut current));
            }
            if ch.is_ascii_alphanumeric() {
                current.push(ch);
            }
        } else {
            current.push(ch);
        }
    }
    if !current.is_empty() {
        tokens.push(current);
    }
    tokens
}

fn is_name_filler(token: &str) -> bool {
    matches!(
        token.to_ascii_lowercase().as_str(),
        "the"
            | "poi"
            | "dlc"
            | "dlc01"
            | "dlc02"
            | "dlc03"
            | "dlc04"
            | "dlc05"
            | "dlc06"
            | "workshop"
            | "workbench"
            | "workshopref"
            | "workshoprefr"
            | "workshopreference"
            | "ref"
            | "refr"
            | "reference"
            | "mapmarker"
            | "mapmarkerref"
            | "marker"
            | "markerref"
            | "location"
            | "loc"
            | "settlement"
    ) || token.to_ascii_lowercase().starts_with("duplicate")
}

fn strip_structural_affixes(mut text: String) -> String {
    const AFFIXES: [&str; 7] = [
        "workshopreference",
        "workshoprefr",
        "workshopref",
        "workshop",
        "workbench",
        "mapmarker",
        "marker",
    ];
    loop {
        let lower = text.to_ascii_lowercase();
        let mut changed = false;
        for suffix in ["location", "settlement", "reference", "refr", "ref", "loc"] {
            if lower.ends_with(suffix) && text.len() > suffix.len() + 1 {
                text.truncate(text.len() - suffix.len());
                changed = true;
                break;
            }
        }
        if changed {
            continue;
        }
        for suffix in AFFIXES {
            if lower.ends_with(suffix) && text.len() > suffix.len() + 1 {
                text.truncate(text.len() - suffix.len());
                changed = true;
                break;
            }
        }
        if changed {
            continue;
        }
        for prefix in ["poi"] {
            if lower.starts_with(prefix) && text.len() > prefix.len() + 1 {
                text = text[prefix.len()..].to_owned();
                changed = true;
                break;
            }
        }
        if !changed {
            break;
        }
    }
    text
}

fn name_core(raw: &str) -> String {
    let tokens = split_identifier_tokens(raw);
    let mut filtered: Vec<String> = tokens
        .into_iter()
        .filter(|token| !is_name_filler(token))
        .collect();
    if filtered.is_empty() {
        filtered = split_identifier_tokens(raw);
    }
    let compact: String = filtered
        .iter()
        .flat_map(|token| token.chars())
        .filter(|ch| ch.is_ascii_alphanumeric())
        .map(|ch| ch.to_ascii_lowercase())
        .collect();
    strip_structural_affixes(compact)
}

fn name_match_strength(left: &str, right: &str) -> u8 {
    let a = name_core(left);
    let b = name_core(right);
    if a.is_empty() || b.is_empty() {
        return 0;
    }
    if a == b {
        return 3;
    }
    let (shorter, longer) = if a.len() <= b.len() {
        (a.as_str(), b.as_str())
    } else {
        (b.as_str(), a.as_str())
    };
    if shorter.len() >= 4 && longer.contains(shorter) {
        return 2;
    }
    0
}

fn best_name_strength(left: &[String], right: &[String]) -> u8 {
    let mut best = 0u8;
    for a in left {
        for b in right {
            best = best.max(name_match_strength(a, b));
        }
    }
    best
}

fn pretty_edid(raw: &str) -> String {
    let tokens = split_identifier_tokens(raw);
    let filtered: Vec<String> = tokens
        .into_iter()
        .filter(|token| !is_name_filler(token))
        .collect();
    if filtered.is_empty() {
        return raw.trim().to_owned();
    }
    let compact = strip_structural_affixes(filtered.join("").to_ascii_lowercase());
    if compact.is_empty() {
        raw.trim().to_owned()
    } else {
        filtered.join(" ")
    }
}

fn display_name_from(editor_id: &str) -> Option<String> {
    let raw = editor_id.trim();
    if raw.is_empty() {
        return None;
    }
    let pretty = pretty_edid(raw);
    if pretty.is_empty() {
        None
    } else {
        Some(pretty)
    }
}

fn slugify(raw: &str) -> String {
    let mut slug = String::new();
    let mut last_sep = false;
    for ch in raw.chars() {
        if ch.is_ascii_alphanumeric() {
            slug.push(ch.to_ascii_lowercase());
            last_sep = false;
        } else if !last_sep && !slug.is_empty() {
            slug.push('_');
            last_sep = true;
        }
        if slug.len() >= 48 {
            break;
        }
    }
    let slug = slug.trim_matches('_').to_owned();
    if slug.is_empty() {
        "settlement".to_owned()
    } else {
        slug
    }
}

fn sanitize_batch_comment(raw: &str) -> String {
    raw.chars()
        .map(|ch| {
            if ch == '\r' || ch == '\n' || ch == '\t' || ch.is_control() {
                ' '
            } else {
                ch
            }
        })
        .collect::<String>()
        .trim()
        .to_owned()
}

/// Write a small console batch file into the Fallout 4 game root that reveals
/// a settlement's map marker. No save file is edited; the user runs the `.bat`
/// from the in-game console. Fails when no valid marker FormID is known.
pub fn write_discover_bat(
    game_root_or_data: &Path,
    settlement: &SettlementInfo,
    allow_fast_travel: bool,
) -> Result<PathBuf> {
    let game_root = if game_root_or_data
        .file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| name.eq_ignore_ascii_case("data"))
    {
        game_root_or_data
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_else(|| game_root_or_data.to_path_buf())
    } else {
        game_root_or_data.to_path_buf()
    };
    if !game_root.is_dir() {
        return Err(Error::NotFound(format!(
            "Fallout 4 game root not found: {}",
            game_root.display()
        )));
    }
    let marker_ref = settlement.marker_ref_id.as_deref().ok_or_else(|| {
        Error::Invalid(format!(
            "settlement '{}' has no known map marker REFR; refusing to write a discover bat",
            settlement.display_name
        ))
    })?;
    if marker_ref.len() != 8 || !marker_ref.chars().all(|ch| ch.is_ascii_hexdigit()) {
        return Err(Error::Invalid(format!(
            "settlement '{}' has an invalid marker RefID '{}' (expected 8 hex digits)",
            settlement.display_name, marker_ref
        )));
    }
    if u32::from_str_radix(marker_ref, 16).unwrap_or(0) == 0 {
        return Err(Error::Invalid(
            "marker RefID is zero; refusing to write a discover bat".to_owned(),
        ));
    }
    let marker_ref = marker_ref.to_ascii_uppercase();
    let slug_source = if settlement.display_name.trim().is_empty() {
        settlement
            .editor_id
            .as_deref()
            .unwrap_or(settlement.key.as_str())
    } else {
        settlement.display_name.as_str()
    };
    let slug = slugify(slug_source);
    let file_name = format!("ModSmith_Discover_{slug}.bat");
    let path = game_root.join(&file_name);
    let flag = if allow_fast_travel { "1" } else { "0" };
    let content = format!(
        "@echo off\r\nrem Generated by ModSmith. No save edits; run from the in-game console.\r\nrem Settlement: {} [{}]\r\nrem Usage: bat {}\r\nprid {}\r\ncf \"ObjectReference.AddToMap\" {}\r\n",
        sanitize_batch_comment(&settlement.display_name),
        sanitize_batch_comment(&settlement.key),
        file_name,
        marker_ref,
        flag
    );
    std::fs::write(&path, content)?;
    Ok(path)
}

// ---------------------------------------------------------------------------
// Settlement scanner
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
struct WorkshopBase {
    editor_id: Option<String>,
}

#[derive(Debug, Clone)]
struct CellMeta {
    plugin: String,
    editor_id: Option<String>,
    full_name: Option<String>,
    grid: Option<[i32; 2]>,
    world_key: Option<String>,
    location_key: Option<String>,
    interior: bool,
}

impl CellMeta {
    fn merge_from(&mut self, other: &CellMeta) {
        if other.editor_id.is_some() {
            self.editor_id = other.editor_id.clone();
        }
        if other.full_name.is_some() {
            self.full_name = other.full_name.clone();
        }
        if other.grid.is_some() {
            self.grid = other.grid;
        }
        if other.world_key.is_some() {
            self.world_key = other.world_key.clone();
        }
        if !other.interior {
            self.interior = false;
        }
        // XLCN belongs to the winning CELL record; an override that omits it
        // must not keep a stale location from an earlier provider.
        self.location_key = other.location_key.clone();
        self.plugin = other.plugin.clone();
    }
}

/// Winning REFR link/location metadata used to associate extension cells with
/// a workbench (All Settlements Extended and similar settlement expanders).
#[derive(Debug, Clone, Default)]
struct RefMeta {
    cell_key: Option<String>,
    location_key: Option<String>,
    links: Vec<(String, String)>,
}

#[derive(Debug, Clone)]
struct RefCandidate {
    key: String,
    owner_plugin: String,
    defining_plugin: String,
    raw_form_id: u32,
    edid: Option<String>,
    full_name: Option<String>,
    base_key: Option<String>,
    cell_key: Option<String>,
    world_key: Option<String>,
    position: Option<[f32; 3]>,
    flags: u32,
    marker_flags: Option<u8>,
    detection_reasons: Vec<String>,
}

#[derive(Debug, Clone)]
struct LocationInfo {
    key: String,
    plugin: String,
    editor_id: Option<String>,
    full_name: Option<String>,
    keywords: BTreeSet<String>,
    has_workshop_settlement: bool,
    has_workshop: bool,
}

#[derive(Debug, Clone, Default)]
struct WorldInfo {
    editor_id: Option<String>,
}

struct SettlementScan {
    workbench_candidates: HashMap<String, RefCandidate>,
    marker_candidates: HashMap<String, RefCandidate>,
    locations: HashMap<String, LocationInfo>,
    cells: HashMap<String, CellMeta>,
    refs: HashMap<String, RefMeta>,
    worlds: HashMap<String, WorldInfo>,
    workshop_bases: HashMap<String, WorkshopBase>,
    workbench_occurrences: usize,
    marker_occurrences: usize,
    plugins_scanned: usize,
    warnings: Vec<String>,
    notes: Vec<String>,
}

fn scan_workshop_bases(
    plugins: &[ActivePlugin],
    warnings: &mut Vec<String>,
) -> HashMap<String, WorkshopBase> {
    let mut bases = HashMap::new();
    for plugin in plugins {
        let bytes = match std::fs::read(&plugin.path) {
            Ok(bytes) => bytes,
            Err(error) => {
                warnings.push(format!("could not read {}: {error}", plugin.name));
                continue;
            }
        };
        if bytes.len() < plugin.header_end {
            warnings.push(format!(
                "skipping {}: header extends past end of file",
                plugin.name
            ));
            continue;
        }
        let on_record: RecordVisitor<'_> =
            &mut |sig, raw_form_id, flags, _offset, data, _cell, _world| {
                if !matches!(
                    sig,
                    b"ACTI" | b"CONT" | b"MISC" | b"STAT" | b"FURN" | b"FLOR"
                ) || flags & RECORD_FLAG_DELETED != 0
                {
                    return;
                }
                let compressed = flags & RECORD_FLAG_COMPRESSED != 0;
                let mut owned = None;
                let Some(view) = record_data_view(data, compressed, &mut owned) else {
                    return;
                };
                let mut edid = None;
                let mut vmad = None;
                walk_subrecords(view, |sub_sig, payload| {
                    if sub_sig == b"EDID" && edid.is_none() {
                        let value = cstr(payload);
                        if !value.is_empty() {
                            edid = Some(value);
                        }
                    } else if sub_sig == b"VMAD" && vmad.is_none() {
                        vmad = Some(payload.to_vec());
                    }
                });
                let edid_lower = edid.as_deref().unwrap_or("").to_ascii_lowercase();
                let is_workshop_workbench = edid_lower.contains("workshopworkbench");
                let vmad_workshop = vmad.as_deref().is_some_and(|bytes| {
                    contains_ascii_ci(bytes, b"workshopscript")
                        && (contains_ascii_ci(bytes, b"workshopparent")
                            || edid_lower.contains("workbench"))
                });
                if !is_workshop_workbench && !vmad_workshop {
                    return;
                }
                let key = canonical_key(&plugin.name, &plugin.masters, raw_form_id);
                bases.insert(key, WorkshopBase { editor_id: edid });
            };
        if let Err(error) = walk_groups(
            &bytes,
            plugin.header_end,
            bytes.len(),
            None,
            None,
            on_record,
        ) {
            warnings.push(format!(
                "stopped scanning base records in {}: {error}",
                plugin.name
            ));
        }
    }
    bases
}

fn parse_position(payload: &[u8]) -> Option<[f32; 3]> {
    if payload.len() < 12 {
        return None;
    }
    let pos = [
        f32_at(payload, 0)?,
        f32_at(payload, 4)?,
        f32_at(payload, 8)?,
    ];
    if pos.iter().all(|value| value.is_finite()) {
        Some(pos)
    } else {
        None
    }
}

fn scan_settlements_inner(
    data_dir: &Path,
    plugins: &[ActivePlugin],
    extra_warnings: Vec<String>,
) -> SettlementScan {
    let mut warnings = extra_warnings;
    let mut notes = Vec::new();
    let mut strings = LocalizedStrings::new(data_dir);
    let workshop_bases = scan_workshop_bases(plugins, &mut warnings);
    let mut workbench_candidates: HashMap<String, RefCandidate> = HashMap::new();
    let mut marker_candidates: HashMap<String, RefCandidate> = HashMap::new();
    let mut locations: HashMap<String, LocationInfo> = HashMap::new();
    let mut cells: HashMap<String, CellMeta> = HashMap::new();
    let mut refs: HashMap<String, RefMeta> = HashMap::new();
    let mut worlds: HashMap<String, WorldInfo> = HashMap::new();
    let mut workbench_occurrences = 0usize;
    let mut marker_occurrences = 0usize;
    let mut plugins_scanned = 0usize;
    let marker_base_key = MAP_MARKER_BASE_KEY;

    for plugin in plugins {
        let bytes = match std::fs::read(&plugin.path) {
            Ok(bytes) => bytes,
            Err(error) => {
                warnings.push(format!("could not read {}: {error}", plugin.name));
                continue;
            }
        };
        if bytes.len() < plugin.header_end {
            warnings.push(format!(
                "skipping {}: header extends past end of file",
                plugin.name
            ));
            continue;
        }
        plugins_scanned += 1;
        let localized = plugin.localized();

        // CELL metadata and WRLD editor IDs.
        let collect_cell: RecordVisitor<'_> =
            &mut |sig, raw_form_id, flags, _offset, data, _cell, world_ctx| {
                if sig == b"CELL" {
                    if flags & RECORD_FLAG_DELETED != 0 {
                        return;
                    }
                    let compressed = flags & RECORD_FLAG_COMPRESSED != 0;
                    let mut owned = None;
                    let Some(view) = record_data_view(data, compressed, &mut owned) else {
                        warnings.push(format!(
                            "could not decompress CELL {:08X} in {}",
                            raw_form_id, plugin.name
                        ));
                        return;
                    };
                    let mut edid = None;
                    let mut full_payload = None;
                    let mut grid = None;
                    let mut xlcn_raw = None;
                    walk_subrecords(view, |sub_sig, payload| {
                        if sub_sig == b"EDID" && edid.is_none() {
                            let value = cstr(payload);
                            if !value.is_empty() {
                                edid = Some(value);
                            }
                        } else if sub_sig == b"FULL" && full_payload.is_none() {
                            full_payload = Some(payload.to_vec());
                        } else if sub_sig == b"XLCN"
                            && xlcn_raw.is_none()
                            && payload.len() >= 4
                        {
                            xlcn_raw = u32_at(payload, 0);
                        } else if sub_sig == b"XCLC"
                            && grid.is_none()
                            && payload.len() >= 8
                            && let (Some(x), Some(y)) = (u32_at(payload, 0), u32_at(payload, 4))
                        {
                            grid = Some([x as i32, y as i32]);
                        }
                    });
                    let full_name = full_payload
                        .as_deref()
                        .and_then(|payload| strings.resolve(&plugin.name, localized, payload));
                    let key = canonical_key(&plugin.name, &plugin.masters, raw_form_id);
                    let world_key =
                        world_ctx.map(|raw| canonical_key(&plugin.name, &plugin.masters, raw));
                    let location_key = xlcn_raw
                        .map(|raw| canonical_key(&plugin.name, &plugin.masters, raw));
                    let meta = CellMeta {
                        plugin: plugin.name.clone(),
                        editor_id: edid,
                        full_name,
                        grid,
                        world_key,
                        location_key,
                        interior: world_ctx.is_none(),
                    };
                    match cells.get_mut(&key) {
                        Some(existing) => existing.merge_from(&meta),
                        None => {
                            cells.insert(key, meta);
                        }
                    }
                } else if sig == b"WRLD" {
                    if flags & RECORD_FLAG_DELETED != 0 {
                        return;
                    }
                    let compressed = flags & RECORD_FLAG_COMPRESSED != 0;
                    let mut owned = None;
                    let Some(view) = record_data_view(data, compressed, &mut owned) else {
                        return;
                    };
                    let mut edid = None;
                    walk_subrecords(view, |sub_sig, payload| {
                        if sub_sig == b"EDID" && edid.is_none() {
                            let value = cstr(payload);
                            if !value.is_empty() {
                                edid = Some(value);
                            }
                        }
                    });
                    let key = canonical_key(&plugin.name, &plugin.masters, raw_form_id);
                    worlds.insert(key, WorldInfo { editor_id: edid });
                }
            };
        if let Err(error) = walk_groups(
            &bytes,
            plugin.header_end,
            bytes.len(),
            None,
            None,
            collect_cell,
        ) {
            warnings.push(format!(
                "stopped scanning CELL/WRLD records in {}: {error}",
                plugin.name
            ));
        }

        // REFRs (workbenches + map markers) and LCTN locations.
        let collect_refs: RecordVisitor<'_> =
            &mut |sig, raw_form_id, flags, _offset, data, cell_ctx, world_ctx| {
                if sig == b"REFR" {
                    if flags & RECORD_FLAG_DELETED != 0 {
                        return;
                    }
                    let compressed = flags & RECORD_FLAG_COMPRESSED != 0;
                    let mut owned = None;
                    let Some(view) = record_data_view(data, compressed, &mut owned) else {
                        return;
                    };
                    let mut edid = None;
                    let mut full_payload = None;
                    let mut base_raw = None;
                    let mut has_xmrk = false;
                    let mut marker_flags = None;
                    let mut position = None;
                    let mut xlrl_raw = None;
                    let mut xlkr_raw: Vec<(u32, u32)> = Vec::new();
                    walk_subrecords(view, |sub_sig, payload| {
                        if sub_sig == b"EDID" && edid.is_none() {
                            let value = cstr(payload);
                            if !value.is_empty() {
                                edid = Some(value);
                            }
                        } else if sub_sig == b"FULL" && full_payload.is_none() {
                            full_payload = Some(payload.to_vec());
                        } else if sub_sig == b"NAME" && base_raw.is_none() && payload.len() >= 4 {
                            base_raw = u32_at(payload, 0);
                        } else if sub_sig == b"XMRK" {
                            has_xmrk = true;
                        } else if sub_sig == b"FNAM"
                            && marker_flags.is_none()
                            && !payload.is_empty()
                        {
                            marker_flags = Some(payload[0]);
                        } else if sub_sig == b"DATA" && position.is_none() {
                            position = parse_position(payload);
                        } else if sub_sig == b"XLRL" && xlrl_raw.is_none() && payload.len() >= 4 {
                            xlrl_raw = u32_at(payload, 0);
                        } else if sub_sig == b"XLKR"
                            && payload.len() >= 8
                            && let (Some(keyword), Some(target)) =
                                (u32_at(payload, 0), u32_at(payload, 4))
                        {
                            xlkr_raw.push((keyword, target));
                        }
                    });
                    let base_key =
                        base_raw.map(|raw| canonical_key(&plugin.name, &plugin.masters, raw));
                    let full_name = full_payload
                        .as_deref()
                        .and_then(|payload| strings.resolve(&plugin.name, localized, payload));
                    let key = canonical_key(&plugin.name, &plugin.masters, raw_form_id);
                    let owner_plugin =
                        resolve_owner(&plugin.name, &plugin.masters, raw_form_id).to_owned();
                    let cell_key =
                        cell_ctx.map(|raw| canonical_key(&plugin.name, &plugin.masters, raw));
                    let world_key =
                        world_ctx.map(|raw| canonical_key(&plugin.name, &plugin.masters, raw));
                    let ref_meta = RefMeta {
                        cell_key: cell_key.clone(),
                        location_key: xlrl_raw
                            .map(|raw| canonical_key(&plugin.name, &plugin.masters, raw)),
                        links: xlkr_raw
                            .into_iter()
                            .map(|(keyword, target)| {
                                (
                                    canonical_key(&plugin.name, &plugin.masters, keyword),
                                    canonical_key(&plugin.name, &plugin.masters, target),
                                )
                            })
                            .collect(),
                    };
                    refs.insert(key.clone(), ref_meta);

                    let mut workshop_reasons = Vec::new();
                    let base_is_workshop = base_key
                        .as_deref()
                        .is_some_and(|key| workshop_bases.contains_key(key));
                    if base_is_workshop {
                        workshop_reasons.push("base-is-workshop-workbench".to_owned());
                    }
                    let edid_is_workshop = edid.as_deref().is_some_and(|value| {
                        let lower = value.to_ascii_lowercase();
                        lower.contains("workshopref") || lower.ends_with("workshop")
                    });
                    if !base_is_workshop && edid_is_workshop {
                        workshop_reasons.push("edid-looks-like-workshop-ref".to_owned());
                    }
                    if base_is_workshop || edid_is_workshop {
                        workbench_occurrences += 1;
                        workbench_candidates.insert(
                            key.clone(),
                            RefCandidate {
                                key: key.clone(),
                                owner_plugin: owner_plugin.clone(),
                                defining_plugin: plugin.name.clone(),
                                raw_form_id,
                                edid: edid.clone(),
                                full_name: full_name.clone(),
                                base_key: base_key.clone(),
                                cell_key: cell_key.clone(),
                                world_key: world_key.clone(),
                                position,
                                flags,
                                marker_flags: None,
                                detection_reasons: workshop_reasons,
                            },
                        );
                    }
                    let marker_base = base_key
                        .as_deref()
                        .is_some_and(|key| key_eq(key, marker_base_key));
                    if marker_base || has_xmrk {
                        let mut reasons = Vec::new();
                        if marker_base {
                            reasons.push("base-is-map-marker".to_owned());
                        }
                        if has_xmrk {
                            reasons.push("has-xmrk-subrecord".to_owned());
                        }
                        marker_occurrences += 1;
                        marker_candidates.insert(
                            key.clone(),
                            RefCandidate {
                                key,
                                owner_plugin,
                                defining_plugin: plugin.name.clone(),
                                raw_form_id,
                                edid,
                                full_name,
                                base_key,
                                cell_key,
                                world_key,
                                position,
                                flags,
                                marker_flags,
                                detection_reasons: reasons,
                            },
                        );
                    }
                    return;
                }
                if sig != b"LCTN" || flags & RECORD_FLAG_DELETED != 0 {
                    return;
                }
                let compressed = flags & RECORD_FLAG_COMPRESSED != 0;
                let mut owned = None;
                let Some(view) = record_data_view(data, compressed, &mut owned) else {
                    return;
                };
                let mut edid = None;
                let mut full_payload = None;
                let mut keywords = BTreeSet::new();
                walk_subrecords(view, |sub_sig, payload| {
                    if sub_sig == b"EDID" && edid.is_none() {
                        let value = cstr(payload);
                        if !value.is_empty() {
                            edid = Some(value);
                        }
                    } else if sub_sig == b"FULL" && full_payload.is_none() {
                        full_payload = Some(payload.to_vec());
                    } else if sub_sig == b"KWDA" {
                        let mut offset = 0usize;
                        while offset + 4 <= payload.len() {
                            if let Some(raw) = u32_at(payload, offset) {
                                keywords.insert(canonical_key(&plugin.name, &plugin.masters, raw));
                            }
                            offset += 4;
                        }
                    }
                });
                let has_workshop_settlement = keywords
                    .iter()
                    .any(|key| key_eq(key, KEYWORD_WORKSHOP_SETTLEMENT_KEY));
                let has_workshop = keywords.iter().any(|key| key_eq(key, KEYWORD_WORKSHOP_KEY));
                let has_settlement = keywords
                    .iter()
                    .any(|key| key_eq(key, KEYWORD_SETTLEMENT_KEY));
                if !has_workshop_settlement && !has_workshop && !has_settlement {
                    return;
                }
                let full_name = full_payload
                    .as_deref()
                    .and_then(|payload| strings.resolve(&plugin.name, localized, payload));
                let key = canonical_key(&plugin.name, &plugin.masters, raw_form_id);
                locations.insert(
                    key.clone(),
                    LocationInfo {
                        key,
                        plugin: plugin.name.clone(),
                        editor_id: edid,
                        full_name,
                        keywords,
                        has_workshop_settlement,
                        has_workshop,
                    },
                );
            };
        if let Err(error) = walk_groups(
            &bytes,
            plugin.header_end,
            bytes.len(),
            None,
            None,
            collect_refs,
        ) {
            warnings.push(format!(
                "stopped scanning REFR/LCTN records in {}: {error}",
                plugin.name
            ));
        }
    }
    warnings.extend(strings.warnings);
    if !workbench_candidates.is_empty() {
        notes.push(format!(
            "found {} unique workshop workbench REFR(s) ({} occurrence(s) across active plugins) from {} workshop base record(s)",
            workbench_candidates.len(),
            workbench_occurrences,
            workshop_bases.len()
        ));
    }
    if !marker_candidates.is_empty() {
        notes.push(format!(
            "found {} unique map marker REFR(s) ({} occurrence(s) across active plugins)",
            marker_candidates.len(),
            marker_occurrences
        ));
    }
    if !locations.is_empty() {
        notes.push(format!(
            "found {} LCTN location record(s) with workshop/settlement keywords",
            locations.len()
        ));
    }
    SettlementScan {
        workbench_candidates,
        marker_candidates,
        locations,
        cells,
        refs,
        worlds,
        workshop_bases,
        workbench_occurrences,
        marker_occurrences,
        plugins_scanned,
        warnings,
        notes,
    }
}

fn candidate_position_distance(left: &RefCandidate, right: &RefCandidate) -> Option<f64> {
    let a = left.position?;
    let b = right.position?;
    let dx = f64::from(a[0]) - f64::from(b[0]);
    let dy = f64::from(a[1]) - f64::from(b[1]);
    let dz = f64::from(a[2]) - f64::from(b[2]);
    Some((dx * dx + dy * dy + dz * dz).sqrt())
}

fn refs_world_compatible(left: &RefCandidate, right: &RefCandidate) -> bool {
    match (&left.world_key, &right.world_key) {
        (Some(a), Some(b)) => key_eq(a, b),
        (None, None) => match (&left.cell_key, &right.cell_key) {
            (Some(a), Some(b)) => key_eq(a, b),
            _ => true,
        },
        _ => false,
    }
}

fn candidate_names(candidate: &RefCandidate) -> Vec<String> {
    let mut names = Vec::new();
    if let Some(name) = &candidate.full_name
        && !name.trim().is_empty()
    {
        names.push(name.clone());
    }
    if let Some(edid) = &candidate.edid
        && !edid.trim().is_empty()
    {
        names.push(edid.clone());
    }
    names
}

fn match_location<'a>(
    workbench: &RefCandidate,
    locations: &'a HashMap<String, LocationInfo>,
) -> Option<&'a LocationInfo> {
    let wb_names = candidate_names(workbench);
    if wb_names.is_empty() {
        return None;
    }
    let mut best: Option<(u8, bool, &str, &LocationInfo)> = None;
    for location in locations.values() {
        let mut loc_names = Vec::new();
        if let Some(name) = &location.full_name
            && !name.trim().is_empty()
        {
            loc_names.push(name.clone());
        }
        if let Some(edid) = &location.editor_id
            && !edid.trim().is_empty()
        {
            loc_names.push(edid.clone());
        }
        let strength = best_name_strength(&wb_names, &loc_names);
        if strength < 2 {
            continue;
        }
        let candidate = (
            strength,
            location.has_workshop_settlement,
            location.key.as_str(),
            location,
        );
        let better = match &best {
            None => true,
            Some((best_strength, best_ws, best_key, _)) => {
                strength > *best_strength
                    || (strength == *best_strength
                        && candidate.1 >= *best_ws
                        && candidate.2 < *best_key)
            }
        };
        if better {
            best = Some(candidate);
        }
    }
    best.map(|(_, _, _, location)| location)
}

fn link_marker<'a>(
    workbench: &RefCandidate,
    locations: Option<&LocationInfo>,
    markers: &'a HashMap<String, RefCandidate>,
) -> Option<(&'a RefCandidate, Confidence, Vec<String>)> {
    let mut left_names = candidate_names(workbench);
    if let Some(location) = locations {
        if let Some(name) = &location.full_name
            && !name.trim().is_empty()
        {
            left_names.push(name.clone());
        }
        if let Some(edid) = &location.editor_id
            && !edid.trim().is_empty()
        {
            left_names.push(edid.clone());
        }
    }
    struct MarkerScore<'a> {
        marker: &'a RefCandidate,
        strength: u8,
        distance: Option<f64>,
    }
    let mut strong: Vec<MarkerScore<'_>> = Vec::new();
    let mut all_distances: Vec<(f64, &RefCandidate)> = Vec::new();
    for marker in markers.values() {
        if !refs_world_compatible(workbench, marker) {
            continue;
        }
        let right_names = candidate_names(marker);
        let strength = best_name_strength(&left_names, &right_names);
        let distance = candidate_position_distance(workbench, marker);
        if let Some(dist) = distance {
            all_distances.push((dist, marker));
        }
        if strength >= 2 && distance.is_none_or(|dist| dist <= 12_000.0) {
            strong.push(MarkerScore {
                marker,
                strength,
                distance,
            });
        }
    }
    if !strong.is_empty() {
        strong.sort_by(|left, right| {
            right
                .strength
                .cmp(&left.strength)
                .then_with(|| {
                    let left_dist = left.distance.unwrap_or(f64::MAX);
                    let right_dist = right.distance.unwrap_or(f64::MAX);
                    left_dist
                        .partial_cmp(&right_dist)
                        .unwrap_or(std::cmp::Ordering::Equal)
                })
                .then_with(|| left.marker.key.cmp(&right.marker.key))
        });
        let best = &strong[0];
        if strong.len() > 1 {
            let second = &strong[1];
            if second.strength == best.strength
                && let (Some(a), Some(b)) = (best.distance, second.distance)
                && (a - b).abs() < 500.0
            {
                return None;
            }
        }
        let confidence = match best.strength {
            3 if best.distance.is_some_and(|dist| dist <= 6000.0) => Confidence::High,
            3 => Confidence::Medium,
            _ if best.distance.is_some_and(|dist| dist <= 6000.0) => Confidence::High,
            _ => Confidence::Medium,
        };
        let mut reasons = vec![format!(
            "map marker name match strength {} (distance {})",
            best.strength,
            best.distance
                .map(|dist| format!("{dist:.0}"))
                .unwrap_or_else(|| "unknown".to_owned())
        )];
        reasons.push(format!("marker key {}", best.marker.key));
        return Some((best.marker, confidence, reasons));
    }
    // No name match: accept only a clear, unique nearest marker.
    all_distances.sort_by(|left, right| {
        left.0
            .partial_cmp(&right.0)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| left.1.key.cmp(&right.1.key))
    });
    let (nearest_dist, nearest_marker) = *all_distances.first()?;
    if nearest_dist > 2500.0 {
        return None;
    }
    if let Some((second_dist, _)) = all_distances.get(1)
        && *second_dist < nearest_dist + 1000.0
    {
        return None;
    }
    Some((
        nearest_marker,
        Confidence::Medium,
        vec![format!(
            "nearest compatible map marker at distance {nearest_dist:.0} with no closer competing marker"
        )],
    ))
}

type BuiltSettlements = (
    Vec<SettlementInfo>,
    HashMap<String, LocationInfo>,
    HashMap<String, CellMeta>,
    HashMap<String, WorldInfo>,
    Vec<String>,
    Vec<String>,
);

fn is_workshop_link_keyword(key: &str) -> bool {
    WORKSHOP_LINK_KEYWORDS.iter().any(|known| key_eq(known, key))
}

/// Infer the settlement LCTN used by refs linked to a workbench (for example
/// All Settlements Extended buildable primitives/borders carrying XLRL).
fn infer_linked_location_key(
    workbench_key: &str,
    refs: &HashMap<String, RefMeta>,
    locations: &HashMap<String, LocationInfo>,
) -> Option<String> {
    let mut counts: BTreeMap<String, usize> = BTreeMap::new();
    for meta in refs.values() {
        let linked = meta.links.iter().any(|(keyword, target)| {
            key_eq(target, workbench_key) && is_workshop_link_keyword(keyword)
        });
        if !linked {
            continue;
        }
        let Some(location_key) = meta.location_key.as_deref() else {
            continue;
        };
        let Some(existing) = locations
            .keys()
            .find(|key| key_eq(key, location_key))
            .cloned()
        else {
            continue;
        };
        *counts.entry(existing).or_default() += 1;
    }
    counts
        .into_iter()
        .max_by(|left, right| left.1.cmp(&right.1).then_with(|| right.0.cmp(&left.0)))
        .map(|(key, _)| key)
}

fn build_settlement_cells(
    workbench: &RefCandidate,
    main_cell: Option<&SettlementCellInfo>,
    settlement_location_key: Option<&str>,
    cells: &HashMap<String, CellMeta>,
    worlds: &HashMap<String, WorldInfo>,
    refs: &HashMap<String, RefMeta>,
) -> Vec<SettlementCellInfo> {
    let mut chosen: BTreeMap<String, String> = BTreeMap::new();
    if let Some(main) = main_cell {
        chosen.insert(main.cell_key.clone(), "main".to_owned());
    }
    let mut excluded: HashSet<String> = HashSet::new();
    if let Some(cell_key) = workbench.cell_key.as_deref() {
        excluded.insert(cell_key.to_ascii_lowercase());
    }
    let add = |cell_key: String, source: &str, chosen: &mut BTreeMap<String, String>| {
        if excluded.contains(&cell_key.to_ascii_lowercase()) {
            return;
        }
        let Some(meta) = cells.get(&cell_key) else {
            return;
        };
        if meta.interior {
            return;
        }
        let replace = match chosen.get(&cell_key).map(String::as_str) {
            None => true,
            Some("main") => false,
            Some(existing) => source == "linked-ref" && existing == "xlcn",
        };
        if replace {
            chosen.insert(cell_key, source.to_owned());
        }
    };
    if let Some(location_key) = settlement_location_key {
        for (cell_key, meta) in cells {
            if meta
                .location_key
                .as_deref()
                .is_some_and(|candidate| key_eq(candidate, location_key))
            {
                add(cell_key.clone(), "xlcn", &mut chosen);
            }
        }
    }
    for meta in refs.values() {
        let linked = meta.links.iter().any(|(keyword, target)| {
            key_eq(target, &workbench.key) && is_workshop_link_keyword(keyword)
        });
        if !linked {
            continue;
        }
        if let Some(cell_key) = &meta.cell_key {
            add(cell_key.clone(), "linked-ref", &mut chosen);
        }
    }
    let mut out: Vec<SettlementCellInfo> = Vec::with_capacity(chosen.len());
    for (cell_key, source) in chosen {
        let mut info = make_settlement_cell_info(&cell_key, cells, worlds, None, false);
        info.source = Some(source);
        out.push(info);
    }
    // Main cell first, remaining cells deterministic by cell key.
    out.sort_by(|left, right| {
        let left_main = left.source.as_deref() == Some("main");
        let right_main = right.source.as_deref() == Some("main");
        right_main
            .cmp(&left_main)
            .then_with(|| left.cell_key.cmp(&right.cell_key))
    });
    out
}

fn build_settlements(scan: SettlementScan, plugins: &[ActivePlugin]) -> BuiltSettlements {
    let resolver = FormIdResolver::new(plugins);
    let SettlementScan {
        workbench_candidates,
        marker_candidates,
        locations,
        cells,
        refs,
        worlds,
        workshop_bases,
        mut warnings,
        notes: scan_notes,
        ..
    } = scan;
    let mut notes = scan_notes;
    let mut settlements: Vec<SettlementInfo> = Vec::new();

    for workbench in workbench_candidates.values() {
        let name_location = match_location(workbench, &locations);
        let linked_location = infer_linked_location_key(&workbench.key, &refs, &locations);
        if let (Some(name), Some(linked)) = (name_location, linked_location.as_deref())
            && !key_eq(&name.key, linked)
        {
            warnings.push(format!(
                "workbench '{}' location conflict: name match {} vs linked buildable refs {} (using name match)",
                workbench.key, name.key, linked
            ));
        }
        let location = name_location.or_else(|| {
            linked_location
                .as_deref()
                .and_then(|key| locations.get(key))
        });
        let marker_link = link_marker(workbench, location, &marker_candidates);
        let mut reasons = workbench.detection_reasons.clone();
        let mut confidence = if marker_link.is_some() {
            let known_base = workbench
                .base_key
                .as_deref()
                .is_some_and(|key| workshop_bases.contains_key(key));
            let detection = if known_base {
                Confidence::High
            } else {
                Confidence::Low
            };
            let link_conf = marker_link
                .as_ref()
                .map(|(_, conf, _)| *conf)
                .unwrap_or(Confidence::Low);
            detection.min(link_conf)
        } else {
            Confidence::Low
        };
        if workbench.base_key.is_none() && workbench.edid.is_some() {
            reasons.push("base not resolved; workbench inferred from EDID".to_owned());
            confidence = Confidence::Low;
        }
        let marker = marker_link.as_ref().map(|(marker, _, _)| *marker);
        let marker_conf = marker_link.as_ref().map(|(_, conf, _)| *conf);
        if let Some((_, _, marker_reasons)) = &marker_link {
            reasons.extend(marker_reasons.iter().cloned());
        }
        let mut display_name = None;
        if let Some(marker) = marker {
            if let Some(name) = &marker.full_name
                && !name.trim().is_empty()
            {
                display_name = Some(name.clone());
            } else if let Some(edid) = marker.edid.as_deref().and_then(display_name_from) {
                display_name = Some(edid);
            }
        }
        if display_name.is_none()
            && let Some(location) = location
        {
            if let Some(name) = &location.full_name
                && !name.trim().is_empty()
            {
                display_name = Some(name.clone());
            } else if let Some(edid) = location.editor_id.as_deref().and_then(display_name_from) {
                display_name = Some(edid);
            }
        }
        if display_name.is_none()
            && let Some(name) = &workbench.full_name
            && !name.trim().is_empty()
        {
            display_name = Some(name.clone());
        }
        if display_name.is_none() {
            display_name = workbench
                .edid
                .as_deref()
                .and_then(display_name_from)
                .or_else(|| {
                    marker
                        .and_then(|m| m.edid.as_deref())
                        .and_then(display_name_from)
                });
        }
        let display_name = display_name.unwrap_or_else(|| {
            let low = key_low(&workbench.key).unwrap_or(0);
            format!("Unnamed Settlement {low:06X}")
        });
        let editor_id = workbench
            .edid
            .clone()
            .or_else(|| location.and_then(|loc| loc.editor_id.clone()))
            .or_else(|| marker.and_then(|marker| marker.edid.clone()));
        let (cell, cell_source, cell_confidence) =
            resolve_settlement_cell(Some(workbench), marker, &cells, &worlds);
        let cells_list = build_settlement_cells(
            workbench,
            cell.as_ref(),
            location.map(|loc| loc.key.as_str()),
            &cells,
            &worlds,
            &refs,
        );
        let workbench_base_info = workbench
            .base_key
            .as_deref()
            .and_then(|key| workshop_bases.get(key));
        let mut location_keywords = Vec::new();
        if let Some(location) = location {
            location_keywords = location.keywords.iter().cloned().collect();
            location_keywords.sort();
            reasons.push(format!("location name match ({})", location.key));
        }
        if let Some(conf) = marker_conf {
            reasons.push(format!("link confidence {conf:?}"));
        } else {
            reasons.push("no map marker linked".to_owned());
        }
        let marker_ref_id = marker.map(|marker| {
            format!(
                "{:08X}",
                resolver.runtime_id(&marker.owner_plugin, marker.raw_form_id)
            )
        });
        let workbench_ref_id = (workbench.flags & RECORD_FLAG_DELETED == 0).then(|| {
            format!(
                "{:08X}",
                resolver.runtime_id(&workbench.owner_plugin, workbench.raw_form_id)
            )
        });
        settlements.push(SettlementInfo {
            key: workbench.key.clone(),
            display_name,
            editor_id,
            source_plugin: workbench.owner_plugin.clone(),
            source_origin: plugin_origin(&workbench.owner_plugin),
            defining_plugin: Some(workbench.defining_plugin.clone()),
            workbench_ref_id,
            workbench_base_key: workbench.base_key.clone(),
            workbench_base_editor_id: workbench_base_info.and_then(|base| base.editor_id.clone()),
            workbench_initially_disabled: workbench.flags & RECORD_FLAG_INITIALLY_DISABLED != 0,
            marker_ref_id,
            marker_name: marker
                .and_then(|marker| marker.full_name.clone().or_else(|| marker.edid.clone())),
            marker_editor_id: marker.and_then(|marker| marker.edid.clone()),
            marker_key: marker.map(|marker| marker.key.clone()),
            marker_flags: marker.and_then(|marker| marker.marker_flags),
            marker_type: None,
            cell,
            cells: cells_list,
            cell_source,
            cell_confidence,
            location_key: location.map(|loc| loc.key.clone()),
            location_editor_id: location.and_then(|loc| loc.editor_id.clone()),
            location_name: location.and_then(|loc| loc.full_name.clone()),
            location_keywords,
            confidence,
            match_reasons: reasons,
        });
    }

    // LCTN-only workshop/settlement locations (no workbench REFR found).
    let mut matched_locations: HashSet<String> = settlements
        .iter()
        .filter_map(|settlement| settlement.location_key.clone())
        .collect();
    for location in locations.values() {
        if !(location.has_workshop_settlement || location.has_workshop) {
            continue;
        }
        if matched_locations.contains(&location.key) {
            continue;
        }
        let loc_names: Vec<String> = [location.full_name.clone(), location.editor_id.clone()]
            .into_iter()
            .flatten()
            .filter(|value| !value.trim().is_empty())
            .collect();
        let mut marker_match: Option<(&RefCandidate, u8)> = None;
        for marker in marker_candidates.values() {
            let marker_names = candidate_names(marker);
            let strength = best_name_strength(&loc_names, &marker_names);
            if strength >= 2 && marker_match.is_none_or(|(_, best)| strength > best) {
                marker_match = Some((marker, strength));
            }
        }
        let marker = marker_match.map(|(marker, _)| marker);
        let display_name = location
            .full_name
            .clone()
            .or_else(|| location.editor_id.as_deref().and_then(display_name_from))
            .or_else(|| {
                marker.and_then(|marker| marker.edid.as_deref().and_then(display_name_from))
            })
            .unwrap_or_else(|| {
                let low = key_low(&location.key).unwrap_or(0);
                format!("Unnamed Location {low:06X}")
            });
        let key = marker
            .map(|marker| marker.key.clone())
            .unwrap_or_else(|| location.key.clone());
        let marker_ref_id = marker.map(|marker| {
            format!(
                "{:08X}",
                resolver.runtime_id(&marker.owner_plugin, marker.raw_form_id)
            )
        });
        let mut reasons = vec!["LCTN-only entry (no workbench REFR found)".to_owned()];
        if let Some(marker) = marker {
            reasons.push(format!("location name matches marker {}", marker.key));
        }
        let (cell, cell_source, cell_confidence) =
            resolve_settlement_cell(None, marker, &cells, &worlds);
        let cells_list: Vec<SettlementCellInfo> = cell.clone().into_iter().collect();
        settlements.push(SettlementInfo {
            key,
            display_name,
            editor_id: location.editor_id.clone(),
            source_plugin: location.plugin.clone(),
            source_origin: plugin_origin(&location.plugin),
            defining_plugin: Some(location.plugin.clone()),
            workbench_ref_id: None,
            workbench_base_key: None,
            workbench_base_editor_id: None,
            workbench_initially_disabled: false,
            marker_ref_id,
            marker_name: marker
                .and_then(|marker| marker.full_name.clone().or_else(|| marker.edid.clone())),
            marker_editor_id: marker.and_then(|marker| marker.edid.clone()),
            marker_key: marker.map(|marker| marker.key.clone()),
            marker_flags: marker.and_then(|marker| marker.marker_flags),
            marker_type: None,
            cell,
            cells: cells_list,
            cell_source,
            cell_confidence,
            location_key: Some(location.key.clone()),
            location_editor_id: location.editor_id.clone(),
            location_name: location.full_name.clone(),
            location_keywords: location.keywords.iter().cloned().collect(),
            confidence: Confidence::Low,
            match_reasons: reasons,
        });
        matched_locations.insert(location.key.clone());
    }

    // Deduplicate entries that resolve to the same map marker or the same
    // location+cell (for example a second modded workbench in one location).
    let mut merged = 0usize;
    let mut seen_marker: HashMap<String, usize> = HashMap::new();
    let mut seen_location_cell: HashMap<(String, String), usize> = HashMap::new();
    let mut deduped: Vec<SettlementInfo> = Vec::new();
    for info in settlements {
        let mut replaced = false;
        if let Some(marker_ref) = info.marker_ref_id.clone()
            && let Some(&index) = seen_marker.get(&marker_ref)
        {
            if confidence_rank(info.confidence) > confidence_rank(deduped[index].confidence)
                || (info.confidence == deduped[index].confidence
                    && info.workbench_ref_id.is_some()
                    && deduped[index].workbench_ref_id.is_none())
            {
                deduped[index] = info.clone();
            }
            merged += 1;
            replaced = true;
        }
        if !replaced
            && let (Some(location_key), Some(cell)) = (&info.location_key, &info.cell)
            && let Some(&index) =
                seen_location_cell.get(&(location_key.clone(), cell.cell_key.clone()))
        {
            if confidence_rank(info.confidence) > confidence_rank(deduped[index].confidence)
                || (info.confidence == deduped[index].confidence
                    && info.workbench_ref_id.is_some()
                    && deduped[index].workbench_ref_id.is_none())
            {
                deduped[index] = info.clone();
            }
            merged += 1;
            replaced = true;
        }
        if replaced {
            continue;
        }
        let index = deduped.len();
        if let Some(marker_ref) = info.marker_ref_id.clone() {
            seen_marker.insert(marker_ref, index);
        }
        if let (Some(location_key), Some(cell)) = (&info.location_key, &info.cell) {
            seen_location_cell.insert((location_key.clone(), cell.cell_key.clone()), index);
        }
        deduped.push(info);
    }
    if merged > 0 {
        notes.push(format!(
            "merged {merged} duplicate settlement occurrence(s) sharing a map marker or location/cell"
        ));
    }
    deduped.sort_by(|left, right| {
        left.display_name
            .to_ascii_lowercase()
            .cmp(&right.display_name.to_ascii_lowercase())
            .then_with(|| left.key.cmp(&right.key))
    });
    let mut cell_usage: BTreeMap<String, usize> = BTreeMap::new();
    for settlement in &deduped {
        for cell in &settlement.cells {
            *cell_usage.entry(cell.cell_key.clone()).or_default() += 1;
        }
    }
    for settlement in &mut deduped {
        for cell in &mut settlement.cells {
            cell.shared = cell_usage.get(&cell.cell_key).copied().unwrap_or(0) > 1;
        }
    }
    let multi_cell = deduped
        .iter()
        .filter(|settlement| settlement.cells.len() > 1)
        .count();
    let total_cells: usize = deduped.iter().map(|settlement| settlement.cells.len()).sum();
    let shared_cells: usize = cell_usage.values().filter(|count| **count > 1).count();
    if multi_cell > 0 || total_cells > deduped.len() {
        notes.push(format!(
            "resolved {total_cells} settlement cell association(s) across {} settlement(s): {multi_cell} with extension cells, {shared_cells} shared cell(s)",
            deduped.len()
        ));
    }
    let mut cell_sources: BTreeMap<String, usize> = BTreeMap::new();
    for settlement in &deduped {
        *cell_sources
            .entry(
                settlement
                    .cell_source
                    .clone()
                    .unwrap_or_else(|| "none".to_owned()),
            )
            .or_insert(0usize) += 1;
    }
    if !cell_sources.is_empty() {
        let summary = cell_sources
            .iter()
            .map(|(source, count)| format!("{source}={count}"))
            .collect::<Vec<_>>()
            .join(", ");
        notes.push(format!(
            "settlement main-cell resolution sources: {summary}"
        ));
        let mut extension_sources: BTreeMap<String, usize> = BTreeMap::new();
        for settlement in &deduped {
            for cell in &settlement.cells {
                if cell.source.as_deref() == Some("main") {
                    continue;
                }
                *extension_sources
                    .entry(cell.source.clone().unwrap_or_else(|| "unknown".to_owned()))
                    .or_default() += 1;
            }
        }
        if !extension_sources.is_empty() {
            let summary = extension_sources
                .iter()
                .map(|(source, count)| format!("{source}={count}"))
                .collect::<Vec<_>>()
                .join(", ");
            notes.push(format!(
                "settlement extension cell association sources: {summary} (CELL.XLCN + REFR.XLKR to workbench; XPRM geometry fallback not applied)"
            ));
        }
    }
    let no_marker = deduped
        .iter()
        .filter(|settlement| settlement.marker_ref_id.is_none())
        .count();
    if no_marker > 0 {
        notes.push(format!(
            "{no_marker} settlement entr{} without a linked map marker (marker-RefID is None; low confidence)",
            if no_marker == 1 { "y" } else { "ies" }
        ));
    }
    let initially_disabled = deduped
        .iter()
        .filter(|settlement| settlement.workbench_initially_disabled)
        .count();
    if initially_disabled > 0 {
        notes.push(format!(
            "{initially_disabled} settlement entr{} with an initially disabled workbench (template/prototype or dynamic settlement framework; not a guaranteed live settlement)",
            if initially_disabled == 1 { "y" } else { "ies" }
        ));
    }
    if workbench_candidates.is_empty() {
        let mut warnings = warnings;
        warnings.push(
            "no workshop workbench REFRs were found in the active plugin load order".to_owned(),
        );
        return (deduped, locations, cells, worlds, warnings, notes);
    }
    (deduped, locations, cells, worlds, warnings, notes)
}

fn confidence_rank(confidence: Confidence) -> u8 {
    match confidence {
        Confidence::Low => 0,
        Confidence::Medium => 1,
        Confidence::High => 2,
    }
}

/// Scan the active Fallout 4 plugins of a profile for settlement workbenches,
/// map markers and workshop locations. Read-only: no plugin, profile or game
/// files are changed (Plugins.txt is prepared with dry-run only).
pub fn list_settlements(
    store: &Store,
    profile_name: &str,
    game_path: Option<&Path>,
    prefix_override: Option<&Path>,
) -> Result<SettlementListReport> {
    let context = prepare_context(store, profile_name, game_path, prefix_override)?;
    let warnings = context.warnings.clone();
    let scan = scan_settlements_inner(&context.data_dir, &context.plugins, warnings);
    let plugins_scanned = scan.plugins_scanned;
    let workbench_refs_found = scan.workbench_candidates.len();
    let workbench_ref_occurrences = scan.workbench_occurrences;
    let map_markers_found = scan.marker_candidates.len();
    let map_marker_occurrences = scan.marker_occurrences;
    let workshop_locations_found = scan.locations.len();
    let (settlements, _locations, _cells, _worlds, warnings, mut notes) =
        build_settlements(scan, &context.plugins);
    for note in context.notes {
        notes.push(note);
    }
    Ok(SettlementListReport {
        profile: context.profile,
        game: context.game,
        data_dir: context.data_dir.display().to_string(),
        plugins_in_load_order: context.plugins.len(),
        plugins_scanned,
        workbench_refs_found,
        workbench_ref_occurrences,
        map_markers_found,
        map_marker_occurrences,
        workshop_locations_found,
        settlements,
        warnings,
        notes,
    })
}

// ---------------------------------------------------------------------------
// CELL precombine/previs audit
// ---------------------------------------------------------------------------

fn field_name(bit: u8) -> &'static str {
    match bit {
        FIELD_VISI => "VISI",
        FIELD_RVIS => "RVIS",
        FIELD_PCMB => "PCMB",
        FIELD_XPRI => "XPRI",
        FIELD_XCRI => "XCRI",
        _ => "?",
    }
}

fn field_names(mask: u8) -> Vec<String> {
    [FIELD_VISI, FIELD_RVIS, FIELD_PCMB, FIELD_XPRI, FIELD_XCRI]
        .into_iter()
        .filter(|bit| mask & bit != 0)
        .map(|bit| field_name(bit).to_owned())
        .collect()
}

fn missing_field_names(mask: u8) -> Vec<String> {
    [FIELD_VISI, FIELD_RVIS, FIELD_PCMB, FIELD_XPRI, FIELD_XCRI]
        .into_iter()
        .filter(|bit| mask & bit == 0)
        .map(|bit| field_name(bit).to_owned())
        .collect()
}

fn parse_xcri_stats(payload: &[u8]) -> std::result::Result<PrecombineXcriStats, String> {
    if payload.len() < 8 {
        return Err(format!("XCRI payload is too short ({})", payload.len()));
    }
    let mesh_count = u32_at(payload, 0).unwrap_or(0) as usize;
    let word_count = u32_at(payload, 4).unwrap_or(0) as usize;
    let expected = 8usize
        .checked_add(mesh_count.saturating_mul(4))
        .and_then(|value| value.checked_add(word_count.saturating_mul(4)))
        .ok_or_else(|| "XCRI size overflow".to_owned())?;
    if expected != payload.len() {
        return Err(format!(
            "XCRI size mismatch: header says {mesh_count} hashes and {word_count} words, expected {expected} bytes, got {}",
            payload.len()
        ));
    }
    if !word_count.is_multiple_of(2) {
        return Err(format!("XCRI pair word count {word_count} is odd"));
    }
    let mut warnings = Vec::new();
    let mut hash_set = HashSet::with_capacity(mesh_count);
    let mut cursor = 8usize;
    for _ in 0..mesh_count {
        if let Some(hash) = u32_at(payload, cursor) {
            hash_set.insert(hash);
        }
        cursor += 4;
    }
    let mut refs = HashSet::new();
    let pairs = word_count / 2;
    for _ in 0..pairs {
        let reference = u32_at(payload, cursor).unwrap_or(0) & 0x00FF_FFFF;
        let hash = u32_at(payload, cursor + 4).unwrap_or(0);
        cursor += 8;
        refs.insert(reference);
        if !hash_set.contains(&hash) && warnings.len() < 4 {
            warnings.push(format!(
                "XCRI pair references mesh hash {hash:08X} not present in its hash list"
            ));
        }
    }
    Ok(PrecombineXcriStats {
        bytes: payload.len(),
        hashes: mesh_count,
        pairs,
        refs: refs.len(),
        warnings,
    })
}

fn is_urban_cell(
    editor_id: Option<&str>,
    full_name: Option<&str>,
    grid: Option<[i32; 2]>,
    world_key: Option<&str>,
) -> bool {
    for name in [editor_id, full_name].into_iter().flatten() {
        let lower = name.to_ascii_lowercase();
        if URBAN_NAME_KEYWORDS
            .iter()
            .any(|keyword| lower.contains(keyword))
        {
            return true;
        }
    }
    let Some([x, y]) = grid else {
        return false;
    };
    let commonwealth = world_key.is_some_and(|key| key_eq(key, COMMONWEALTH_WORLD_KEY));
    commonwealth
        && (BOSTON_GRID_MIN_X..=BOSTON_GRID_MAX_X).contains(&x)
        && (BOSTON_GRID_MIN_Y..=BOSTON_GRID_MAX_Y).contains(&y)
}

#[allow(clippy::too_many_arguments)]
fn evaluate_cell_risk(
    base_has_precombines: bool,
    base_has_previs: bool,
    winning_has_precombines: bool,
    winning_has_previs: bool,
    base_xcri_present: bool,
    winning_xcri_present: bool,
    refs: usize,
    hashes: usize,
    pairs: usize,
    urban: bool,
    override_count: usize,
    removed_field_count: usize,
) -> (u32, RiskLevel, Vec<String>) {
    let mut score = 0u32;
    let mut reasons = Vec::new();
    if base_has_precombines && !winning_has_precombines {
        score += 4;
        reasons.push("precombine mesh fields (PCMB/XPRI/XCRI) removed from cell".to_owned());
    }
    if base_has_previs && !winning_has_previs {
        score += 2;
        reasons.push("previs fields (VISI/RVIS) removed from cell".to_owned());
    }
    if base_xcri_present && !winning_xcri_present {
        score += 1;
        reasons.push("XCRI subrecord missing in winning CELL (was present in base)".to_owned());
    }
    if refs >= 250 || pairs >= 500 || hashes >= 100 {
        score += 2;
        reasons.push(format!(
            "large precombine cell (refs {refs}, hashes {hashes}, pairs {pairs})"
        ));
    } else if refs >= 50 || pairs >= 100 || hashes >= 25 {
        score += 1;
        reasons.push(format!(
            "medium precombine cell (refs {refs}, hashes {hashes}, pairs {pairs})"
        ));
    }
    if urban {
        score += 2;
        reasons.push("urban/dense Boston-area cell (name or commonwealth grid)".to_owned());
    }
    if override_count >= 4 {
        score += 2;
        reasons.push(format!(
            "many plugins override this CELL ({override_count} plugins)"
        ));
    } else if override_count >= 2 {
        score += 1;
        reasons.push(format!(
            "multiple plugins override this CELL ({override_count} plugins)"
        ));
    }
    if removed_field_count >= 3 {
        score += 1;
        reasons.push(format!(
            "{removed_field_count} precombine/previs fields removed by overrides"
        ));
    }
    let level = if score >= 5 {
        RiskLevel::High
    } else if score >= 3 {
        RiskLevel::Medium
    } else {
        RiskLevel::Low
    };
    (score, level, reasons)
}

#[derive(Debug, Clone)]
struct AuditCellState {
    key: String,
    editor_id: Option<String>,
    full_name: Option<String>,
    world_key: Option<String>,
    grid: Option<[i32; 2]>,
    interior: bool,
    base_plugin: Option<String>,
    first_mask: u8,
    first_xcri: Option<PrecombineXcriStats>,
    winning_plugin: String,
    winning_mask: u8,
    winning_xcri: Option<PrecombineXcriStats>,
    override_plugins: Vec<String>,
    removed_union: u8,
}

impl AuditCellState {
    fn merge_meta(
        &mut self,
        editor_id: Option<String>,
        full_name: Option<String>,
        world_key: Option<String>,
        grid: Option<[i32; 2]>,
        interior: bool,
    ) {
        if editor_id.is_some() {
            self.editor_id = editor_id;
        }
        if full_name.is_some() {
            self.full_name = full_name;
        }
        if world_key.is_some() {
            self.world_key = world_key;
        }
        if grid.is_some() {
            self.grid = grid;
        }
        if !interior {
            self.interior = false;
        }
    }
}

struct CellAuditScan {
    states: BTreeMap<String, AuditCellState>,
    plugin_audits: Vec<PluginCellAudit>,
    cells: Vec<CellAudit>,
    plugins_scanned: usize,
    warnings: Vec<String>,
    notes: Vec<String>,
}

fn scan_cell_audit(
    data_dir: &Path,
    plugins: &[ActivePlugin],
    extra_warnings: Vec<String>,
) -> CellAuditScan {
    let mut warnings = extra_warnings;
    let mut notes = Vec::new();
    let mut strings = LocalizedStrings::new(data_dir);
    let mut states: BTreeMap<String, AuditCellState> = BTreeMap::new();
    let mut plugin_acc: BTreeMap<usize, PluginCellAudit> = BTreeMap::new();
    let mut plugins_scanned = 0usize;

    for plugin in plugins {
        let bytes = match std::fs::read(&plugin.path) {
            Ok(bytes) => bytes,
            Err(error) => {
                warnings.push(format!("could not read {}: {error}", plugin.name));
                continue;
            }
        };
        if bytes.len() < plugin.header_end {
            warnings.push(format!(
                "skipping {}: header extends past end of file",
                plugin.name
            ));
            continue;
        }
        plugins_scanned += 1;
        let localized = plugin.localized();
        let mut acc = PluginCellAudit {
            plugin: plugin.name.clone(),
            order: plugin.order,
            base_game: plugin.base_game,
            ..PluginCellAudit::default()
        };
        let mut cells_removing: BTreeSet<String> = BTreeSet::new();
        let mut cells_missing: BTreeSet<String> = BTreeSet::new();
        let on_record: RecordVisitor<'_> =
            &mut |sig, raw_form_id, flags, _offset, data, _cell, world_ctx| {
                if sig != b"CELL" || flags & RECORD_FLAG_DELETED != 0 {
                    return;
                }
                let compressed = flags & RECORD_FLAG_COMPRESSED != 0;
                let mut owned = None;
                let Some(view) = record_data_view(data, compressed, &mut owned) else {
                    warnings.push(format!(
                        "could not decompress CELL {:08X} in {}",
                        raw_form_id, plugin.name
                    ));
                    return;
                };
                let mut edid = None;
                let mut full_payload = None;
                let mut grid = None;
                let mut mask = 0u8;
                let mut xcri = None;
                walk_subrecords(view, |sub_sig, payload| {
                    if sub_sig == b"VISI" {
                        mask |= FIELD_VISI;
                    } else if sub_sig == b"RVIS" {
                        mask |= FIELD_RVIS;
                    } else if sub_sig == b"PCMB" {
                        mask |= FIELD_PCMB;
                    } else if sub_sig == b"XPRI" {
                        mask |= FIELD_XPRI;
                    } else if sub_sig == b"XCRI" {
                        mask |= FIELD_XCRI;
                        if xcri.is_none() {
                            xcri = Some(parse_xcri_stats(payload).unwrap_or_else(|error| {
                                PrecombineXcriStats {
                                    bytes: payload.len(),
                                    warnings: vec![error],
                                    ..PrecombineXcriStats::default()
                                }
                            }));
                        }
                    } else if sub_sig == b"EDID" && edid.is_none() {
                        let value = cstr(payload);
                        if !value.is_empty() {
                            edid = Some(value);
                        }
                    } else if sub_sig == b"FULL" && full_payload.is_none() {
                        full_payload = Some(payload.to_vec());
                    } else if sub_sig == b"XCLC"
                        && grid.is_none()
                        && payload.len() >= 8
                        && let (Some(x), Some(y)) = (u32_at(payload, 0), u32_at(payload, 4))
                    {
                        grid = Some([x as i32, y as i32]);
                    }
                });
                let full_name = full_payload
                    .as_deref()
                    .and_then(|payload| strings.resolve(&plugin.name, localized, payload));
                let key = canonical_key(&plugin.name, &plugin.masters, raw_form_id);
                let world_key =
                    world_ctx.map(|raw| canonical_key(&plugin.name, &plugin.masters, raw));
                let interior = world_ctx.is_none();
                if let Some(state) = states.get_mut(&key) {
                    let previous_mask = state.winning_mask;
                    let removed = previous_mask & !mask;
                    acc.cell_overrides += 1;
                    for bit in [FIELD_VISI, FIELD_RVIS, FIELD_PCMB, FIELD_XPRI, FIELD_XCRI] {
                        if mask & bit != 0 {
                            acc.fields_present.add(bit);
                        } else {
                            acc.fields_missing.add(bit);
                        }
                        if removed & bit != 0 {
                            acc.removed_fields.add(bit);
                        }
                    }
                    if removed != 0 {
                        cells_removing.insert(key.clone());
                    }
                    if mask & ALL_PRECOMBINE_FIELDS != ALL_PRECOMBINE_FIELDS {
                        cells_missing.insert(key.clone());
                    }
                    state.removed_union |= removed;
                    if state.override_plugins.last().map(String::as_str)
                        != Some(plugin.name.as_str())
                    {
                        state.override_plugins.push(plugin.name.clone());
                    }
                    state.merge_meta(edid, full_name, world_key, grid, interior);
                    state.winning_plugin = plugin.name.clone();
                    state.winning_mask = mask;
                    state.winning_xcri = xcri;
                } else {
                    acc.cell_records += 1;
                    let base_plugin =
                        Some(resolve_owner(&plugin.name, &plugin.masters, raw_form_id).to_owned());
                    states.insert(
                        key.clone(),
                        AuditCellState {
                            key,
                            editor_id: edid,
                            full_name,
                            world_key,
                            grid,
                            interior,
                            base_plugin,
                            first_mask: mask,
                            first_xcri: xcri.clone(),
                            winning_plugin: plugin.name.clone(),
                            winning_mask: mask,
                            winning_xcri: xcri,
                            override_plugins: Vec::new(),
                            removed_union: 0,
                        },
                    );
                }
            };
        if let Err(error) = walk_groups(
            &bytes,
            plugin.header_end,
            bytes.len(),
            None,
            None,
            on_record,
        ) {
            warnings.push(format!(
                "stopped scanning CELL records in {}: {error}",
                plugin.name
            ));
        }
        acc.cells_removing_fields = cells_removing.into_iter().collect();
        acc.cells_missing_fields = cells_missing.into_iter().collect();
        acc.removes_precombine_fields = acc.removed_fields.total() > 0;
        if acc.cell_overrides > 0 || acc.removes_precombine_fields {
            plugin_acc.insert(plugin.order, acc);
        }
    }
    warnings.extend(strings.warnings);

    let mut cells = Vec::new();
    for state in states.values() {
        if state.removed_union == 0 {
            continue;
        }
        let base_has_precombines = state.first_mask & PRECOMBINE_MESH_FIELDS != 0;
        let base_has_previs = state.first_mask & PREVIS_FIELDS != 0;
        let winning_has_precombines = state.winning_mask & PRECOMBINE_MESH_FIELDS != 0;
        let winning_has_previs = state.winning_mask & PREVIS_FIELDS != 0;
        let effective_xcri = state.winning_xcri.as_ref().or(state.first_xcri.as_ref());
        let refs = effective_xcri.map(|xcri| xcri.refs).unwrap_or(0);
        let hashes = effective_xcri.map(|xcri| xcri.hashes).unwrap_or(0);
        let pairs = effective_xcri.map(|xcri| xcri.pairs).unwrap_or(0);
        let override_plugins: Vec<String> = state.override_plugins.to_vec();
        let override_count = override_plugins.len();
        let urban = is_urban_cell(
            state.editor_id.as_deref(),
            state.full_name.as_deref(),
            state.grid,
            state.world_key.as_deref(),
        );
        let removed_count = state.removed_union.count_ones() as usize;
        let (risk_score, risk, risk_reasons) = evaluate_cell_risk(
            base_has_precombines,
            base_has_previs,
            winning_has_precombines,
            winning_has_previs,
            state.first_xcri.is_some(),
            state.winning_xcri.is_some(),
            refs,
            hashes,
            pairs,
            urban,
            override_count,
            removed_count,
        );
        cells.push(CellAudit {
            cell_key: state.key.clone(),
            editor_id: state.editor_id.clone(),
            full_name: state.full_name.clone(),
            worldspace_key: state.world_key.clone(),
            grid: state.grid,
            interior: state.interior,
            plugins: override_plugins,
            base_plugin: state.base_plugin.clone(),
            winning_plugin: state.winning_plugin.clone(),
            base_fields_present: field_names(state.first_mask),
            winning_fields_present: field_names(state.winning_mask),
            winning_fields_missing: missing_field_names(state.winning_mask),
            removed_fields: field_names(state.removed_union),
            base_had_precombines: base_has_precombines,
            base_had_previs: base_has_previs,
            winning_has_precombines,
            winning_has_previs,
            winning_xcri: state.winning_xcri.clone(),
            base_xcri: state.first_xcri.clone(),
            override_count,
            risk,
            risk_score,
            risk_reasons,
        });
    }
    cells.sort_by(|left, right| {
        right
            .risk
            .cmp(&left.risk)
            .then_with(|| right.risk_score.cmp(&left.risk_score))
            .then_with(|| left.cell_key.cmp(&right.cell_key))
    });
    if !cells.is_empty() {
        notes.push(format!(
            "{} CELL(s) have precombine/previs fields removed by overrides ({} High, {} Medium, {} Low risk)",
            cells.len(),
            cells
                .iter()
                .filter(|cell| cell.risk == RiskLevel::High)
                .count(),
            cells
                .iter()
                .filter(|cell| cell.risk == RiskLevel::Medium)
                .count(),
            cells
                .iter()
                .filter(|cell| cell.risk == RiskLevel::Low)
                .count()
        ));
    }
    let plugin_audits: Vec<PluginCellAudit> = plugin_acc.into_values().collect();
    CellAuditScan {
        states,
        plugin_audits,
        cells,
        plugins_scanned,
        warnings,
        notes,
    }
}

// ---------------------------------------------------------------------------
// Global INI / loose mod INI precombine checks
// ---------------------------------------------------------------------------

fn is_precombine_setting_key(key: &str) -> bool {
    let lower = key.trim().to_ascii_lowercase();
    lower.contains("combinedobject")
        || lower.contains("precull")
        || lower.contains("precombined")
        || lower.contains("precombine")
        || lower.contains("preculled")
}

fn value_is_false(value: &str) -> bool {
    matches!(
        value.trim().to_ascii_lowercase().as_str(),
        "0" | "false" | "off" | "no" | "disabled"
    )
}

fn audit_global_precombines(
    data_dir: &Path,
    game_root: &Path,
    prefix: Option<&Path>,
) -> GlobalPrecombineAudit {
    let mut out = GlobalPrecombineAudit {
        prefix_dir: prefix.map(|path| path.display().to_string()),
        ..GlobalPrecombineAudit::default()
    };
    let documents_dir = prefix.map(games::fo4_documents_dir);
    out.documents_dir = documents_dir
        .as_ref()
        .map(|path| path.display().to_string());
    if documents_dir.is_none() {
        out.warnings.push(
            "Proton prefix not found; could not check Documents/My Games/Fallout4 INIs".to_owned(),
        );
    }
    if let Some(docs_dir) = documents_dir {
        for file_name in FO4_INI_FILES {
            let path = find_ci_file(&docs_dir, file_name);
            let mut file_audit = GlobalIniFileAudit {
                name: file_name.to_owned(),
                path: path.as_ref().map(|path| path.display().to_string()),
                exists: path.is_some(),
                ..GlobalIniFileAudit::default()
            };
            if let Some(path) = path {
                match bethesda_ini::read_document(&path, Some("fo4")) {
                    Ok(document) => {
                        for entry in document.entries {
                            if !is_precombine_setting_key(&entry.key) {
                                continue;
                            }
                            let setting = PrecombineIniSetting {
                                file: path.display().to_string(),
                                section: entry.section,
                                key: entry.key,
                                value: entry.value.clone(),
                                disables_precombines: value_is_false(&entry.value),
                            };
                            file_audit.relevant_settings.push(setting);
                        }
                    }
                    Err(error) => file_audit
                        .warnings
                        .push(format!("could not parse {}: {error}", path.display())),
                }
            } else {
                file_audit
                    .warnings
                    .push(format!("{file_name} not found in {}", docs_dir.display()));
            }
            out.disabled_settings.extend(
                file_audit
                    .relevant_settings
                    .iter()
                    .filter(|setting| setting.disables_precombines)
                    .cloned(),
            );
            out.files.push(file_audit);
        }
        if out.disabled_settings.is_empty() {
            out.notes.push(
                "no bUseCombinedObjects/bUsePreCulledObjects-style setting is disabled in Fallout4.ini/Fallout4Prefs.ini/Fallout4Custom.ini"
                    .to_owned(),
            );
        } else {
            out.notes.push(format!(
                "{} disabled precombine/previs INI setting(s) in the player INIs",
                out.disabled_settings.len()
            ));
        }
    }

    // Loose mod INIs in Data (recursively) and top-level game-root INIs.
    let mut ini_paths: Vec<PathBuf> = Vec::new();
    for entry in WalkDir::new(data_dir)
        .follow_links(false)
        .into_iter()
        .filter_map(std::result::Result::ok)
    {
        let path = entry.path();
        if path.is_file()
            && path
                .extension()
                .and_then(|ext| ext.to_str())
                .is_some_and(|ext| ext.eq_ignore_ascii_case("ini"))
        {
            ini_paths.push(path.to_path_buf());
        }
    }
    if let Ok(entries) = std::fs::read_dir(game_root) {
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_file()
                && path
                    .extension()
                    .and_then(|ext| ext.to_str())
                    .is_some_and(|ext| ext.eq_ignore_ascii_case("ini"))
            {
                ini_paths.push(path);
            }
        }
    }
    ini_paths.sort();
    ini_paths.dedup_by(|left, right| {
        left.to_string_lossy().to_ascii_lowercase() == right.to_string_lossy().to_ascii_lowercase()
    });
    let mut findings = Vec::new();
    for path in &ini_paths {
        out.mod_inis_scanned += 1;
        match bethesda_ini::read_document(path, None) {
            Ok(document) => {
                for entry in document.entries {
                    if !is_precombine_setting_key(&entry.key) {
                        continue;
                    }
                    let disables = value_is_false(&entry.value);
                    if disables {
                        findings.push(ModIniPrecombineFinding {
                            path: path.display().to_string(),
                            section: entry.section,
                            key: entry.key,
                            value: entry.value,
                            disables_precombines: true,
                        });
                    }
                }
            }
            Err(error) => {
                if out.warnings.len() < 20 {
                    out.warnings.push(format!(
                        "could not parse mod INI {}: {error}",
                        path.display()
                    ));
                }
            }
        }
    }
    findings.sort_by(|left, right| {
        left.path
            .cmp(&right.path)
            .then_with(|| left.section.cmp(&right.section))
            .then_with(|| left.key.cmp(&right.key))
    });
    if !findings.is_empty() {
        out.notes.push(format!(
            "{} loose mod INI setting(s) disable precombines/previs (report-only; files were not modified)",
            findings.len()
        ));
    }
    out.mod_ini_findings = findings;
    out
}

fn settlement_audit_state_risk(state: &AuditCellState) -> (RiskLevel, u32) {
    let winning_has_precombines = state.winning_mask & PRECOMBINE_MESH_FIELDS != 0;
    let winning_has_previs = state.winning_mask & PREVIS_FIELDS != 0;
    let base_has_precombines = state.first_mask & PRECOMBINE_MESH_FIELDS != 0;
    let base_has_previs = state.first_mask & PREVIS_FIELDS != 0;
    let effective_xcri = state.winning_xcri.as_ref().or(state.first_xcri.as_ref());
    let refs = effective_xcri.map(|xcri| xcri.refs).unwrap_or(0);
    let hashes = effective_xcri.map(|xcri| xcri.hashes).unwrap_or(0);
    let pairs = effective_xcri.map(|xcri| xcri.pairs).unwrap_or(0);
    let override_count = state.override_plugins.len();
    let urban = is_urban_cell(
        state.editor_id.as_deref(),
        state.full_name.as_deref(),
        state.grid,
        state.world_key.as_deref(),
    );
    let removed_count = state.removed_union.count_ones() as usize;
    let (risk_score, risk, _) = evaluate_cell_risk(
        base_has_precombines,
        base_has_previs,
        winning_has_precombines,
        winning_has_previs,
        state.first_xcri.is_some(),
        state.winning_xcri.is_some(),
        refs,
        hashes,
        pairs,
        urban,
        override_count,
        removed_count,
    );
    (risk, risk_score)
}

fn build_settlement_audits(
    settlements: &[SettlementInfo],
    cell_scan: &CellAuditScan,
) -> Vec<SettlementAudit> {
    let mut out = Vec::with_capacity(settlements.len());
    for settlement in settlements {
        let mut cell_keys: Vec<String> = settlement
            .cells
            .iter()
            .map(|cell| cell.cell_key.clone())
            .collect();
        if let Some(main) = &settlement.cell
            && !cell_keys
                .iter()
                .any(|key| key.eq_ignore_ascii_case(&main.cell_key))
        {
            cell_keys.insert(0, main.cell_key.clone());
        }
        let cell_key = settlement.cell.as_ref().map(|cell| cell.cell_key.clone());
        let state = cell_key
            .as_deref()
            .and_then(|key| cell_scan.states.get(key));
        let mut audit = SettlementAudit {
            key: settlement.key.clone(),
            display_name: settlement.display_name.clone(),
            source_plugin: settlement.source_plugin.clone(),
            source_origin: settlement.source_origin,
            workbench_ref_id: settlement.workbench_ref_id.clone(),
            marker_ref_id: settlement.marker_ref_id.clone(),
            confidence: settlement.confidence,
            cell_key: cell_key.clone(),
            cell_editor_id: settlement
                .cell
                .as_ref()
                .and_then(|cell| cell.editor_id.clone()),
            cell_grid: settlement.cell.as_ref().and_then(|cell| cell.grid),
            cell_worldspace: settlement
                .cell
                .as_ref()
                .and_then(|cell| cell.worldspace_key.clone()),
            cells: settlement.cells.clone(),
            cell_source: settlement.cell_source.clone(),
            cell_confidence: settlement.cell_confidence,
            cell_count: cell_keys.len(),
            ..SettlementAudit::default()
        };
        let mut audited_count = 0usize;
        let mut affected_count = 0usize;
        let mut removed_union = 0u8;
        let mut plugins: BTreeSet<String> = BTreeSet::new();
        let mut worst_risk: Option<RiskLevel> = None;
        let mut worst_score = 0u32;
        for key in &cell_keys {
            let Some(cell_state) = cell_scan.states.get(key) else {
                continue;
            };
            audited_count += 1;
            if cell_state.removed_union != 0 {
                affected_count += 1;
            }
            removed_union |= cell_state.removed_union;
            plugins.extend(cell_state.override_plugins.iter().cloned());
            let (risk, score) = settlement_audit_state_risk(cell_state);
            if worst_risk.is_none_or(|current| {
                risk > current || (risk == current && score > worst_score)
            }) {
                worst_risk = Some(risk);
                worst_score = score;
            }
        }
        audit.audited_cell_count = audited_count;
        audit.affected_cell_count = affected_count;
        audit.cell_affected = affected_count > 0;
        audit.cell_removed_fields = field_names(removed_union);
        audit.cell_override_plugins = plugins.into_iter().collect();
        audit.cell_risk = worst_risk;
        audit.cell_risk_score = worst_risk.map(|_| worst_score);
        if let Some(state) = state {
            let winning_has_precombines = state.winning_mask & PRECOMBINE_MESH_FIELDS != 0;
            let winning_has_previs = state.winning_mask & PREVIS_FIELDS != 0;
            audit.winning_cell_plugin = Some(state.winning_plugin.clone());
            audit.winning_cell_fields_present = field_names(state.winning_mask);
            audit.winning_cell_fields_missing = missing_field_names(state.winning_mask);
            audit.winning_cell_has_precombines = Some(winning_has_precombines);
            audit.winning_cell_has_previs = Some(winning_has_previs);
            audit.winning_cell_xcri = state.winning_xcri.clone();
        }
        out.push(audit);
    }
    out
}

/// Audit active Fallout 4 settlement cells and global precombine/previs
/// settings. Read-only: INIs, plugins, profiles and saves are never modified.
pub fn audit(
    store: &Store,
    profile_name: &str,
    game_path: Option<&Path>,
    prefix_override: Option<&Path>,
) -> Result<SettlementAuditReport> {
    let context = prepare_context(store, profile_name, game_path, prefix_override)?;
    let mut warnings = context.warnings.clone();
    let mut notes = context.notes.clone();
    let mut scan = scan_settlements_inner(&context.data_dir, &context.plugins, Vec::new());
    let plugins_scanned_settlements = scan.plugins_scanned;
    let list_warnings = std::mem::take(&mut scan.warnings);
    let list_notes = std::mem::take(&mut scan.notes);
    let (settlements, _locations, _cells, _worlds, mut build_warnings, mut build_notes) =
        build_settlements(scan, &context.plugins);
    warnings.extend(list_warnings);
    warnings.append(&mut build_warnings);
    notes.extend(list_notes);
    notes.append(&mut build_notes);

    let cell_scan_warnings = std::mem::take(&mut warnings);
    let mut cell_scan = scan_cell_audit(&context.data_dir, &context.plugins, cell_scan_warnings);
    warnings = std::mem::take(&mut cell_scan.warnings);
    notes.append(&mut cell_scan.notes);
    let plugins_scanned = plugins_scanned_settlements.max(cell_scan.plugins_scanned);

    let global = audit_global_precombines(
        &context.data_dir,
        &context.game_root,
        context.prefix.as_deref(),
    );
    warnings.extend(global.warnings.clone());
    notes.extend(global.notes.clone());
    let settlement_audits = build_settlement_audits(&settlements, &cell_scan);
    let without_cell = settlement_audits
        .iter()
        .filter(|settlement| {
            settlement.cell_key.is_some() && settlement.winning_cell_plugin.is_none()
        })
        .count();
    if without_cell > 0 {
        warnings.push(format!(
            "{without_cell} settlement workbench cell reference(s) could not be resolved to an active CELL record"
        ));
    }
    notes.push(format!(
        "audited {} settlement(s); {} affected CELL record(s) across {} plugin CELL audit(s)",
        settlement_audits.len(),
        cell_scan.cells.len(),
        cell_scan.plugin_audits.len()
    ));
    Ok(SettlementAuditReport {
        profile: context.profile,
        game: context.game,
        data_dir: context.data_dir.display().to_string(),
        game_root: context.game_root.display().to_string(),
        prefix_dir: context
            .prefix
            .as_ref()
            .map(|path| path.display().to_string()),
        plugins_in_load_order: context.plugins.len(),
        plugins_scanned,
        global_precombine: global,
        plugin_cell_audits: cell_scan.plugin_audits,
        cells: cell_scan.cells,
        settlements: settlement_audits,
        warnings,
        notes,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "modsmith-settlements-test-{tag}-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|value| value.as_nanos())
                .unwrap_or(0)
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn sub(sig: &[u8; 4], payload: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(sig);
        out.extend_from_slice(&(payload.len() as u16).to_le_bytes());
        out.extend_from_slice(payload);
        out
    }

    fn zstring(value: &str) -> Vec<u8> {
        let mut out = value.as_bytes().to_vec();
        out.push(0);
        out
    }

    fn record(sig: &[u8; 4], form_id: u32, flags: u32, data: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(sig);
        out.extend_from_slice(&(data.len() as u32).to_le_bytes());
        out.extend_from_slice(&flags.to_le_bytes());
        out.extend_from_slice(&form_id.to_le_bytes());
        out.extend_from_slice(&[0u8; 8]);
        out.extend_from_slice(data);
        out
    }

    fn group(label: [u8; 4], group_type: u32, content: &[u8]) -> Vec<u8> {
        let size = 24 + content.len();
        let mut out = Vec::new();
        out.extend_from_slice(b"GRUP");
        out.extend_from_slice(&(size as u32).to_le_bytes());
        out.extend_from_slice(&label);
        out.extend_from_slice(&group_type.to_le_bytes());
        out.extend_from_slice(&[0u8; 8]);
        out.extend_from_slice(content);
        out
    }

    fn group_u32(label: u32, group_type: u32, content: &[u8]) -> Vec<u8> {
        group(label.to_le_bytes(), group_type, content)
    }

    fn plugin_header(masters: &[&str], flags: u32) -> Vec<u8> {
        let mut data = Vec::new();
        data.extend(sub(b"HEDR", &[0u8; 12]));
        for master in masters {
            data.extend(sub(b"MAST", &zstring(master)));
            data.extend(sub(b"DATA", &[0u8; 8]));
        }
        let mut out = Vec::new();
        out.extend_from_slice(b"TES4");
        out.extend_from_slice(&(data.len() as u32).to_le_bytes());
        out.extend_from_slice(&flags.to_le_bytes());
        out.extend_from_slice(&[0u8; 12]);
        out.extend_from_slice(&data);
        out
    }

    fn active_plugin(
        order: usize,
        name: &str,
        path: &Path,
        header_end: usize,
        is_light: bool,
    ) -> ActivePlugin {
        ActivePlugin {
            order,
            name: name.to_owned(),
            path: path.to_path_buf(),
            base_game: records::is_official_base_plugin(name),
            is_light,
            flags: 0,
            masters: vec!["Fallout4.esm".to_owned()],
            header_end,
            full_index: Some(order as u32),
            light_index: is_light.then_some(order as u32),
        }
    }

    fn xcri_payload(mesh_count: u32, pairs: &[(u32, u32)]) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(&mesh_count.to_le_bytes());
        out.extend_from_slice(&((pairs.len() as u32) * 2).to_le_bytes());
        let mut hashes: Vec<u32> = pairs.iter().map(|(_, hash)| *hash).collect();
        hashes.sort_unstable();
        hashes.dedup();
        while (hashes.len() as u32) < mesh_count {
            hashes.push(0xABCD_0000 + hashes.len() as u32);
        }
        hashes.truncate(mesh_count as usize);
        for hash in hashes {
            out.extend_from_slice(&hash.to_le_bytes());
        }
        for (reference, hash) in pairs {
            out.extend_from_slice(&reference.to_le_bytes());
            out.extend_from_slice(&hash.to_le_bytes());
        }
        out
    }

    fn build_master_plugin() -> Vec<u8> {
        // Base records: WorkshopWorkbench CONT 000C1AEB, MapMarker STAT 00000010.
        let base_data = sub(b"EDID", &zstring("WorkshopWorkbench"));
        let mut bases = record(b"CONT", 0x000C_1AEB, 0, &base_data).to_vec();
        bases.extend(record(
            b"STAT",
            0x0000_0010,
            0,
            &sub(b"EDID", &zstring("MapMarker")),
        ));
        let bases_group = group(*b"CONT", 0, &bases);

        // CELL 00000100 in an interior group. Include XCLC grid and a ref.
        let cell_data = [
            sub(b"EDID", &zstring("TestSettlementCell")),
            sub(b"XCLC", &{
                let mut xclc = Vec::new();
                xclc.extend_from_slice(&1i32.to_le_bytes());
                xclc.extend_from_slice(&2i32.to_le_bytes());
                xclc.extend_from_slice(&0u32.to_le_bytes());
                xclc
            }),
        ]
        .concat();
        let cell = record(b"CELL", 0x0000_0100, 0, &cell_data);
        let mut refs = Vec::new();
        let workbench_data = [
            sub(b"EDID", &zstring("TestWorkshopRef")),
            sub(b"NAME", &0x000C_1AEB_u32.to_le_bytes()),
            sub(b"DATA", &{
                let mut data = Vec::new();
                data.extend_from_slice(&100.0f32.to_le_bytes());
                data.extend_from_slice(&0.0f32.to_le_bytes());
                data.extend_from_slice(&0.0f32.to_le_bytes());
                data.extend_from_slice(&[0u8; 12]);
                data
            }),
        ]
        .concat();
        refs.extend(record(b"REFR", 0x0000_0200, 0, &workbench_data));
        let marker_data = [
            sub(b"EDID", &zstring("TestSettlementMapMarker")),
            sub(b"NAME", &0x0000_0010u32.to_le_bytes()),
            sub(b"XMRK", &[]),
            sub(b"FNAM", &[0u8]),
            sub(b"FULL", &zstring("Test Settlement")),
            sub(b"DATA", &{
                let mut data = Vec::new();
                data.extend_from_slice(&120.0f32.to_le_bytes());
                data.extend_from_slice(&0.0f32.to_le_bytes());
                data.extend_from_slice(&0.0f32.to_le_bytes());
                data.extend_from_slice(&[0u8; 12]);
                data
            }),
        ]
        .concat();
        refs.extend(record(b"REFR", 0x0000_0201, 0, &marker_data));
        let cell_children = group_u32(0x0000_0100, 8, &refs);
        let cell_block = group_u32(1, 2, &{
            let mut content = cell;
            content.extend(cell_children);
            content
        });
        let cell_top = group(*b"CELL", 0, &cell_block);

        // LCTN with workshop keywords.
        let mut kwda = Vec::new();
        kwda.extend_from_slice(&0x0008_3C9Au32.to_le_bytes());
        kwda.extend_from_slice(&0x0002_34F1u32.to_le_bytes());
        let lctn_data = [
            sub(b"EDID", &zstring("TestSettlementLocation")),
            sub(b"FULL", &zstring("Test Settlement")),
            sub(b"KWDA", &kwda),
        ]
        .concat();
        let lctn = record(b"LCTN", 0x0000_0300, 0, &lctn_data);
        let lctn_top = group(*b"LCTN", 0, &lctn);

        let mut bytes = plugin_header(&[], 0);
        bytes.extend(bases_group);
        bytes.extend(cell_top);
        bytes.extend(lctn_top);
        bytes
    }

    fn scan_from_plugins(tag: &str, plugins: &[(&str, Vec<u8>)]) -> (PathBuf, Vec<ActivePlugin>) {
        let dir = temp_dir(tag);
        let data = dir.join("Data");
        std::fs::create_dir_all(&data).unwrap();
        let mut active = Vec::new();
        for (order, (name, bytes)) in plugins.iter().enumerate() {
            let path = data.join(name);
            std::fs::write(&path, bytes).unwrap();
            let header = read_plugin_header_prefix(&path).unwrap();
            let mut plugin = active_plugin(order, name, &path, header.data_end, false);
            plugin.masters = header.masters;
            plugin.flags = header.flags;
            active.push(plugin);
        }
        (dir, active)
    }

    #[test]
    fn scanner_finds_workbench_marker_location_and_cell() {
        let (dir, plugins) =
            scan_from_plugins("scanner", &[("Fallout4.esm", build_master_plugin())]);
        let scan = scan_settlements_inner(&dir.join("Data"), &plugins, Vec::new());
        let (settlements, _locations, cells, worlds, warnings, notes) =
            build_settlements(scan, &plugins);
        assert!(warnings.is_empty(), "warnings: {warnings:?}");
        assert_eq!(settlements.len(), 1);
        let settlement = &settlements[0];
        assert_eq!(settlement.key, "Fallout4.esm:000200");
        assert_eq!(settlement.display_name, "Test Settlement");
        assert_eq!(settlement.editor_id.as_deref(), Some("TestWorkshopRef"));
        assert_eq!(settlement.source_origin, PluginOrigin::Vanilla);
        assert_eq!(settlement.workbench_ref_id.as_deref(), Some("00000200"));
        assert_eq!(settlement.marker_ref_id.as_deref(), Some("00000201"));
        assert_eq!(settlement.marker_name.as_deref(), Some("Test Settlement"));
        assert_eq!(settlement.marker_flags, Some(0));
        assert_eq!(settlement.confidence, Confidence::High);
        assert_eq!(
            settlement.location_key.as_deref(),
            Some("Fallout4.esm:000300")
        );
        let cell = settlement.cell.as_ref().expect("cell info");
        assert_eq!(cell.cell_key, "Fallout4.esm:000100");
        assert_eq!(cell.editor_id.as_deref(), Some("TestSettlementCell"));
        assert_eq!(cell.grid, Some([1, 2]));
        assert!(cell.interior);
        assert_eq!(
            settlement.cell_source.as_deref(),
            Some("workbench-parent-cell-interior")
        );
        assert_eq!(settlement.cell_confidence, Some(Confidence::High));
        assert_eq!(settlement.cells.len(), 1);
        assert_eq!(settlement.cells[0].cell_key, "Fallout4.esm:000100");
        assert!(cells.contains_key("Fallout4.esm:000100"));
        assert!(worlds.is_empty());
        assert!(
            notes
                .iter()
                .any(|note| note.contains("1 unique workshop workbench"))
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    fn xclc(grid: [i32; 2]) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(&grid[0].to_le_bytes());
        out.extend_from_slice(&grid[1].to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes());
        out
    }

    fn refr_data(
        edid: &str,
        base: u32,
        pos: Option<[f32; 3]>,
        full: Option<&str>,
        marker: bool,
    ) -> Vec<u8> {
        let mut out = sub(b"EDID", &zstring(edid));
        if let Some(full) = full {
            out.extend(sub(b"FULL", &zstring(full)));
        }
        out.extend(sub(b"NAME", &base.to_le_bytes()));
        if marker {
            out.extend(sub(b"XMRK", &[]));
            out.extend(sub(b"FNAM", &[0u8]));
        }
        if let Some([x, y, z]) = pos {
            let mut data = Vec::new();
            data.extend_from_slice(&x.to_le_bytes());
            data.extend_from_slice(&y.to_le_bytes());
            data.extend_from_slice(&z.to_le_bytes());
            data.extend_from_slice(&[0u8; 12]);
            out.extend(sub(b"DATA", &data));
        }
        out
    }

    fn external_world_plugin(marker_in_exterior_cell: bool) -> Vec<u8> {
        let mut bases = record(
            b"CONT",
            0x000C_1AEB,
            0,
            &sub(b"EDID", &zstring("WorkshopWorkbench")),
        );
        bases.extend(record(
            b"STAT",
            0x0000_0010,
            0,
            &sub(b"EDID", &zstring("MapMarker")),
        ));

        // Persistent holding cell 0x18AA2 (grid 0,0): workbench lives here.
        let holding_cell = record(
            b"CELL",
            0x0000_18AA2,
            0,
            &[sub(b"XCLC", &xclc([0, 0]))].concat(),
        );
        let workbench = record(
            b"REFR",
            0x0000_0200,
            0,
            &refr_data(
                "SanctuaryTestWorkshopRef",
                0x000C_1AEB,
                Some([-79047.0, 89586.0, 7846.0]),
                None,
                false,
            ),
        );
        let holding_refs = group_u32(0x0000_18AA2, 8, &workbench);

        // SanctuaryExt grid (-20,21), cell 0xDD60.
        let exterior_cell = record(
            b"CELL",
            0x0000_DD60,
            0,
            &[
                sub(b"EDID", &zstring("SanctuaryExt")),
                sub(b"XCLC", &xclc([-20, 21])),
            ]
            .concat(),
        );
        let marker = record(
            b"REFR",
            0x0000_0201,
            0,
            &refr_data(
                "SanctuaryTestMapMarker",
                0x0000_0010,
                Some([-80768.0, 88174.0, 8199.0]),
                Some("Sanctuary Test"),
                true,
            ),
        );
        let marker_cell_refs = group_u32(0x0000_DD60, 8, &marker);
        let holding_marker_refs = group_u32(
            0x0000_18AA2,
            8,
            &record(
                b"REFR",
                0x0000_0201,
                0,
                &refr_data(
                    "SanctuaryTestMapMarker",
                    0x0000_0010,
                    Some([-80768.0, 88174.0, 8199.0]),
                    Some("Sanctuary Test"),
                    true,
                ),
            ),
        );

        let mut world_content = record(
            b"WRLD",
            0x0000_003C,
            0,
            &sub(b"EDID", &zstring("Commonwealth")),
        );
        world_content.extend(holding_cell);
        world_content.extend(holding_refs);
        if marker_in_exterior_cell {
            world_content.extend(exterior_cell);
            world_content.extend(marker_cell_refs);
        } else {
            world_content.extend(exterior_cell);
            world_content.extend(holding_marker_refs);
        }
        let mut bytes = plugin_header(&[], 0);
        bytes.extend(group(*b"CONT", 0, &bases));
        bytes.extend(group(
            *b"WRLD",
            0,
            &group_u32(0x0000_003C, 1, &world_content),
        ));
        bytes
    }

    #[test]
    fn exterior_settlement_uses_marker_cell_and_grid_fallback() {
        for (tag, marker_in_exterior) in [("exterior-marker", true), ("holding-marker", false)] {
            let (dir, plugins) = scan_from_plugins(
                tag,
                &[("Fallout4.esm", external_world_plugin(marker_in_exterior))],
            );
            let scan = scan_settlements_inner(&dir.join("Data"), &plugins, Vec::new());
            let (settlements, _, _, _, warnings, _) = build_settlements(scan, &plugins);
            assert!(warnings.is_empty(), "warnings: {warnings:?}");
            assert_eq!(settlements.len(), 1);
            let settlement = &settlements[0];
            assert_eq!(settlement.display_name, "Sanctuary Test");
            let cell = settlement.cell.as_ref().expect("cell");
            assert_eq!(cell.cell_key, "Fallout4.esm:00DD60");
            assert_eq!(cell.editor_id.as_deref(), Some("SanctuaryExt"));
            assert_eq!(cell.grid, Some([-20, 21]));
            assert!(!cell.interior);
            assert_eq!(settlement.cell_confidence, Some(Confidence::High));
            let expected_source = if marker_in_exterior {
                "marker-parent-cell"
            } else {
                "marker-position-grid"
            };
            assert_eq!(settlement.cell_source.as_deref(), Some(expected_source));
            assert_eq!(settlement.cells.len(), 1);
            assert_eq!(settlement.cells[0].cell_key, "Fallout4.esm:00DD60");
            let _ = std::fs::remove_dir_all(dir);
        }
    }

    fn extension_fixture() -> Vec<u8> {
        let mut bases = record(
            b"CONT",
            0x000C_1AEB,
            0,
            &sub(b"EDID", &zstring("WorkshopWorkbench")),
        );
        bases.extend(record(
            b"STAT",
            0x0000_0010,
            0,
            &sub(b"EDID", &zstring("MapMarker")),
        ));
        let holding_cell = record(
            b"CELL",
            0x0000_18AA2,
            0,
            &sub(b"XCLC", &xclc([0, 0])),
        );
        let workbench = record(
            b"REFR",
            0x0000_0200,
            0,
            &refr_data(
                "SanctuaryWorkshopREF",
                0x000C_1AEB,
                Some([-79047.0, 89586.0, 7846.0]),
                None,
                false,
            ),
        );
        let holding_refs = group_u32(0x0000_18AA2, 8, &workbench);

        let main_cell = record(
            b"CELL",
            0x0000_DD60,
            0,
            &[
                sub(b"EDID", &zstring("SanctuaryExt")),
                sub(b"XCLC", &xclc([-20, 21])),
                sub(b"XLCN", &0x0000_0300u32.to_le_bytes()),
            ]
            .concat(),
        );
        let marker = record(
            b"REFR",
            0x0000_0201,
            0,
            &refr_data(
                "SanctuaryMapMarker",
                0x0000_0010,
                Some([-80768.0, 88174.0, 8199.0]),
                Some("Sanctuary Test"),
                true,
            ),
        );
        let marker_group = group_u32(0x0000_DD60, 8, &marker);

        let xlcn_cell = record(
            b"CELL",
            0x0000_E000,
            0,
            &[
                sub(b"EDID", &zstring("SanctuaryExtraXlcn")),
                sub(b"XCLC", &xclc([-21, 21])),
                sub(b"XLCN", &0x0000_0300u32.to_le_bytes()),
            ]
            .concat(),
        );

        let linked_cell = record(
            b"CELL",
            0x0000_E001,
            0,
            &[
                sub(b"EDID", &zstring("SanctuaryExtraLinked")),
                sub(b"XCLC", &xclc([-19, 21])),
            ]
            .concat(),
        );
        let mut linked_ref_data = refr_data(
            "SanctuaryLinkedPrimitive",
            0x0000_000F,
            Some([-79047.0, 89586.0, 7846.0]),
            None,
            false,
        );
        let mut xlkr = Vec::new();
        xlkr.extend_from_slice(&0x0005_4BA6u32.to_le_bytes());
        xlkr.extend_from_slice(&0x0000_0200u32.to_le_bytes());
        linked_ref_data.extend(sub(b"XLKR", &xlkr));
        let linked_ref = record(b"REFR", 0x0000_0500, 0, &linked_ref_data);
        let linked_group = group_u32(0x0000_E001, 8, &linked_ref);

        let mut kwda = Vec::new();
        kwda.extend_from_slice(&0x0008_3C9Au32.to_le_bytes());
        kwda.extend_from_slice(&0x0002_34F1u32.to_le_bytes());
        let lctn = record(
            b"LCTN",
            0x0000_0300,
            0,
            &[
                sub(b"EDID", &zstring("SanctuaryLocation")),
                sub(b"FULL", &zstring("Sanctuary Test")),
                sub(b"KWDA", &kwda),
            ]
            .concat(),
        );

        let mut world_content = record(
            b"WRLD",
            0x0000_003C,
            0,
            &sub(b"EDID", &zstring("Commonwealth")),
        );
        world_content.extend(holding_cell);
        world_content.extend(holding_refs);
        world_content.extend(main_cell);
        world_content.extend(marker_group);
        world_content.extend(xlcn_cell);
        world_content.extend(linked_cell);
        world_content.extend(linked_group);

        let mut bytes = plugin_header(&[], 0);
        bytes.extend(group(*b"CONT", 0, &bases));
        bytes.extend(group(*b"WRLD", 0, &group_u32(0x0000_003C, 1, &world_content)));
        bytes.extend(group(*b"LCTN", 0, &lctn));
        bytes
    }

    #[test]
    fn extension_cells_join_xlcn_and_linked_refs_without_holding_cell() {
        let (dir, plugins) = scan_from_plugins(
            "extensions",
            &[("Fallout4.esm", extension_fixture())],
        );
        let scan = scan_settlements_inner(&dir.join("Data"), &plugins, Vec::new());
        let (settlements, _, _, _, warnings, notes) = build_settlements(scan, &plugins);
        assert!(warnings.is_empty(), "warnings: {warnings:?}");
        assert_eq!(settlements.len(), 1);
        let settlement = &settlements[0];
        let keys: Vec<(&str, Option<&str>)> = settlement
            .cells
            .iter()
            .map(|cell| (cell.cell_key.as_str(), cell.source.as_deref()))
            .collect();
        assert_eq!(keys.len(), 3, "cells: {keys:?}");
        assert!(keys.contains(&("Fallout4.esm:00DD60", Some("main"))));
        assert!(keys.contains(&("Fallout4.esm:00E000", Some("xlcn"))));
        assert!(keys.contains(&("Fallout4.esm:00E001", Some("linked-ref"))));
        assert!(!keys.iter().any(|(key, _)| key.contains("18AA2")));
        assert!(notes.iter().any(|note| note.contains("extension cell")));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn exterior_settlement_uses_marker_cell_from_override_plugin() {
        // Override plugin moves the marker REFR into SanctuaryExt (0xDD60).
        let override_marker = record(
            b"REFR",
            0x0000_0201,
            0,
            &refr_data(
                "SanctuaryTestMapMarker",
                0x0000_0010,
                Some([-80768.0, 88174.0, 8199.0]),
                Some("Sanctuary Test"),
                true,
            ),
        );
        let mut patch = plugin_header(&["Fallout4.esm"], 0);
        patch.extend(group(
            *b"WRLD",
            0,
            &group_u32(0x0000_003C, 1, &group_u32(0x0000_DD60, 8, &override_marker)),
        ));
        // Base plugin keeps its marker in the holding cell; the patch's full
        // record must replace it and supply the exterior cell key.
        let base = external_world_plugin(false);
        let (dir, plugins) = scan_from_plugins(
            "exterior-override",
            &[("Fallout4.esm", base), ("Patch.esp", patch)],
        );
        let scan = scan_settlements_inner(&dir.join("Data"), &plugins, Vec::new());
        assert_eq!(
            scan.marker_candidates
                .get("Fallout4.esm:000201")
                .and_then(|marker| marker.cell_key.as_deref()),
            Some("Fallout4.esm:00DD60")
        );
        let (settlements, _, _, _, _, _) = build_settlements(scan, &plugins);
        assert_eq!(settlements.len(), 1);
        let settlement = &settlements[0];
        let cell = settlement.cell.as_ref().expect("cell");
        assert_eq!(cell.cell_key, "Fallout4.esm:00DD60");
        assert_eq!(cell.editor_id.as_deref(), Some("SanctuaryExt"));
        assert_eq!(cell.grid, Some([-20, 21]));
        assert_eq!(
            settlement.cell_source.as_deref(),
            Some("marker-parent-cell")
        );
        assert_eq!(settlement.cell_confidence, Some(Confidence::High));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn interior_workbench_keeps_its_interior_cell() {
        let mut base = plugin_header(&[], 0);
        base.extend(group(
            *b"CONT",
            0,
            &record(
                b"CONT",
                0x000C_1AEB,
                0,
                &sub(b"EDID", &zstring("WorkshopWorkbench")),
            ),
        ));
        let cell = record(
            b"CELL",
            0x0000_1E58,
            0,
            &sub(b"EDID", &zstring("HomePlateInterior")),
        );
        let workbench = record(
            b"REFR",
            0x0000_0200,
            0,
            &refr_data(
                "HomePlateTestWorkshopRef",
                0x000C_1AEB,
                Some([100.0, 200.0, 0.0]),
                None,
                false,
            ),
        );
        let interior_children = group_u32(0x0000_1E58, 8, &workbench);
        let cell_block = group_u32(1, 2, &{
            let mut content = cell;
            content.extend(interior_children);
            content
        });
        base.extend(group(*b"CELL", 0, &cell_block));
        let (dir, plugins) = scan_from_plugins("interior", &[("Fallout4.esm", base)]);
        let scan = scan_settlements_inner(&dir.join("Data"), &plugins, Vec::new());
        let (settlements, _, _, _, _, _) = build_settlements(scan, &plugins);
        assert_eq!(settlements.len(), 1);
        let settlement = &settlements[0];
        let cell = settlement.cell.as_ref().expect("cell");
        assert_eq!(cell.cell_key, "Fallout4.esm:001E58");
        assert_eq!(cell.editor_id.as_deref(), Some("HomePlateInterior"));
        assert!(cell.interior);
        assert_eq!(
            settlement.cell_source.as_deref(),
            Some("workbench-parent-cell-interior")
        );
        assert_eq!(settlement.cell_confidence, Some(Confidence::High));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn unknown_cell_falls_back_to_workbench_parent_cell_with_low_confidence() {
        let mut base = plugin_header(&[], 0);
        base.extend(group(
            *b"CONT",
            0,
            &record(
                b"CONT",
                0x000C_1AEB,
                0,
                &sub(b"EDID", &zstring("WorkshopWorkbench")),
            ),
        ));
        let holding_cell = record(b"CELL", 0x0000_18AA2, 0, &sub(b"XCLC", &xclc([0, 0])));
        let workbench = record(
            b"REFR",
            0x0000_0200,
            0,
            &refr_data("MysteryWorkshopRef", 0x000C_1AEB, None, None, false),
        );
        let refs = group_u32(0x0000_18AA2, 8, &workbench);
        let mut world_content = record(
            b"WRLD",
            0x0000_003C,
            0,
            &sub(b"EDID", &zstring("Commonwealth")),
        );
        world_content.extend(holding_cell);
        world_content.extend(refs);
        base.extend(group(
            *b"WRLD",
            0,
            &group_u32(0x0000_003C, 1, &world_content),
        ));
        let (dir, plugins) = scan_from_plugins("unknown-fallback", &[("Fallout4.esm", base)]);
        let scan = scan_settlements_inner(&dir.join("Data"), &plugins, Vec::new());
        let (settlements, _, _, _, _, _) = build_settlements(scan, &plugins);
        assert_eq!(settlements.len(), 1);
        let settlement = &settlements[0];
        let cell = settlement.cell.as_ref().expect("cell");
        assert_eq!(cell.cell_key, "Fallout4.esm:018AA2");
        assert_eq!(settlement.cell_confidence, Some(Confidence::Low));
        assert_eq!(
            settlement.cell_source.as_deref(),
            Some("workbench-parent-cell-fallback")
        );
        assert_eq!(settlement.confidence, Confidence::Low);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn scanner_dedupes_override_and_supports_mod_workbench_base() {
        let master = build_master_plugin();
        let override_data = [
            sub(b"EDID", &zstring("TestWorkshopRef")),
            sub(b"NAME", &0x000C_1AEB_u32.to_le_bytes()),
            sub(b"DATA", &[0u8; 24]),
        ]
        .concat();
        let override_refr = record(b"REFR", 0x0000_0200, 0, &override_data);
        let mut mod_bytes = plugin_header(&["Fallout4.esm"], 0);
        mod_bytes.extend(group(*b"CELL", 0, &group_u32(0x0100, 8, &override_refr)));
        let (dir, plugins) = scan_from_plugins(
            "override",
            &[("Fallout4.esm", master), ("Patch.esp", mod_bytes)],
        );
        let scan = scan_settlements_inner(&dir.join("Data"), &plugins, Vec::new());
        assert_eq!(scan.workbench_candidates.len(), 1);
        assert_eq!(scan.workbench_occurrences, 2);
        let (settlements, _, _, _, _, _) = build_settlements(scan, &plugins);
        assert_eq!(settlements.len(), 1);
        assert_eq!(settlements[0].key, "Fallout4.esm:000200");
        assert_eq!(settlements[0].defining_plugin.as_deref(), Some("Patch.esp"));
        assert_eq!(settlements[0].source_origin, PluginOrigin::Vanilla);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn scanner_finds_mod_added_workbench_via_vmad_and_location_only() {
        let mut base = plugin_header(&[], 0);
        base.extend(group(
            *b"CONT",
            0,
            &{
                let mut content = record(
                    b"CONT",
                    0x0000_0010,
                    0,
                    &[
                        sub(b"EDID", &zstring("ModWorkshopWorkbench")),
                        sub(b"VMAD", &{
                            let mut vmad = Vec::new();
                            vmad.extend_from_slice(b"\x06\x00\x02\x00\x01\x00\x0e\x00workshopscript\x00\x01\x00\x0e\x00WorkshopParent");
                            vmad
                        }),
                    ]
                    .concat(),
                );
                content.extend(record(
                    b"STAT",
                    0x0000_0020,
                    0,
                    &sub(b"EDID", &zstring("MapMarker")),
                ));
                content
            },
        ));
        let ref_data = [
            sub(b"EDID", &zstring("ModWorkshopRef")),
            sub(b"NAME", &0x0000_0010u32.to_le_bytes()),
            sub(b"DATA", &[0u8; 24]),
        ]
        .concat();
        let cell_data = sub(b"EDID", &zstring("ModCell"));
        let mut mod_bytes = plugin_header(&["Fallout4.esm"], 0);
        mod_bytes.extend(group(
            *b"CELL",
            0,
            &group_u32(0x0100_0100, 6, &{
                let mut content = record(b"CELL", 0x0100_0100, 0, &cell_data);
                content.extend(record(b"REFR", 0x0100_0200, 0, &ref_data));
                content
            }),
        ));
        let lctn = record(
            b"LCTN",
            0x0000_0400,
            0,
            &[
                sub(b"EDID", &zstring("OrphanWorkshopLocation")),
                sub(b"FULL", &zstring("Orphan Settlement")),
                sub(b"KWDA", &0x0008_3C9Au32.to_le_bytes()),
            ]
            .concat(),
        );
        mod_bytes.extend(group(*b"LCTN", 0, &lctn));
        let (dir, plugins) = scan_from_plugins(
            "modadded",
            &[("Fallout4.esm", base), ("Mod.esp", mod_bytes)],
        );
        let scan = scan_settlements_inner(&dir.join("Data"), &plugins, Vec::new());
        assert_eq!(scan.workbench_candidates.len(), 1);
        let (settlements, _, _, _, _, _) = build_settlements(scan, &plugins);
        assert_eq!(settlements.len(), 2);
        let orphan = settlements
            .iter()
            .find(|settlement| settlement.display_name == "Orphan Settlement")
            .unwrap();
        assert_eq!(orphan.confidence, Confidence::Low);
        assert!(orphan.workbench_ref_id.is_none());
        let mod_wb = settlements
            .iter()
            .find(|settlement| settlement.editor_id.as_deref() == Some("ModWorkshopRef"))
            .unwrap();
        assert_eq!(mod_wb.source_origin, PluginOrigin::Mod);
        // Mod is the second active full plugin: runtime high byte 01.
        let expected_ref = format!("{:08X}", 0x0100_0200u32);
        assert_eq!(
            mod_wb.workbench_ref_id.as_deref(),
            Some(expected_ref.as_str())
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn discover_bat_writes_valid_console_script_and_rejects_unknown_marker() {
        let dir = temp_dir("discover");
        let data = dir.join("Data");
        std::fs::create_dir_all(&data).unwrap();
        let mut settlement = SettlementInfo {
            key: "Fallout4.esm:000200".to_owned(),
            display_name: "Test Settlement / evil\r\nrm -rf".to_owned(),
            editor_id: Some("TestWorkshopRef".to_owned()),
            source_plugin: "Fallout4.esm".to_owned(),
            source_origin: PluginOrigin::Vanilla,
            defining_plugin: Some("Fallout4.esm".to_owned()),
            workbench_ref_id: Some("00000200".to_owned()),
            workbench_base_key: Some("Fallout4.esm:0C1AEB".to_owned()),
            workbench_base_editor_id: Some("WorkshopWorkbench".to_owned()),
            workbench_initially_disabled: false,
            marker_ref_id: Some("00000201".to_owned()),
            marker_name: Some("Test Settlement".to_owned()),
            marker_editor_id: Some("TestSettlementMapMarker".to_owned()),
            marker_key: Some("Fallout4.esm:000201".to_owned()),
            marker_flags: Some(0),
            marker_type: None,
            cell: None,
            cells: Vec::new(),
            cell_source: None,
            cell_confidence: None,
            location_key: None,
            location_editor_id: None,
            location_name: None,
            location_keywords: Vec::new(),
            confidence: Confidence::High,
            match_reasons: Vec::new(),
        };
        let path = write_discover_bat(&data, &settlement, true).unwrap();
        assert_eq!(path.parent(), Some(dir.as_path()));
        assert_eq!(
            path.file_name().and_then(|name| name.to_str()),
            Some("ModSmith_Discover_test_settlement_evil_rm_rf.bat")
        );
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains("prid 00000201\r\n"));
        assert!(text.contains("cf \"ObjectReference.AddToMap\" 1\r\n"));
        assert!(!text.contains("rm -rf\n"));
        let path_no_ft = write_discover_bat(dir.as_path(), &settlement, false).unwrap();
        let text = std::fs::read_to_string(path_no_ft).unwrap();
        assert!(text.contains("cf \"ObjectReference.AddToMap\" 0\r\n"));

        settlement.marker_ref_id = None;
        assert!(write_discover_bat(&dir, &settlement, true).is_err());
        settlement.marker_ref_id = Some("NOTHEX".to_owned());
        assert!(write_discover_bat(&dir, &settlement, true).is_err());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn audit_detects_cell_field_removal_and_links_settlement_cell() {
        let xcri = xcri_payload(2, &[(0x0000_0200, 0x1111_2222), (0x0000_0201, 0x3333_4444)]);
        let cell_data = [
            sub(b"EDID", &zstring("GoodneighborTestCell")),
            sub(b"XCLC", &{
                let mut xclc = Vec::new();
                xclc.extend_from_slice(&4i32.to_le_bytes());
                xclc.extend_from_slice(&(-3i32).to_le_bytes());
                xclc.extend_from_slice(&0u32.to_le_bytes());
                xclc
            }),
            sub(b"VISI", &[1, 2, 3, 4]),
            sub(b"RVIS", &[5, 6, 7, 8]),
            sub(b"PCMB", &[9, 10]),
            sub(b"XPRI", &[11, 12]),
            sub(b"XCRI", &xcri),
        ]
        .concat();
        let cell = record(b"CELL", 0x0000_0100, 0, &cell_data);
        let base_data = [sub(b"EDID", &zstring("WorkshopWorkbench"))].concat();
        let mut master = plugin_header(&[], 0);
        master.extend(group(
            *b"CONT",
            0,
            &record(b"CONT", 0x000C_1AEB, 0, &base_data),
        ));
        let workshop_ref = record(
            b"REFR",
            0x0000_0200,
            0,
            &[
                sub(b"EDID", &zstring("TestWorkshopRef")),
                sub(b"NAME", &0x000C_1AEB_u32.to_le_bytes()),
                sub(b"DATA", &[0u8; 24]),
            ]
            .concat(),
        );
        let world_top = group_u32(0x0000_003C, 1, &{
            let mut content = record(
                b"WRLD",
                0x0000_003C,
                0,
                &sub(b"EDID", &zstring("Commonwealth")),
            );
            content.extend(cell);
            content.extend(group_u32(0x0000_0100, 8, &workshop_ref));
            content
        });
        master.extend(group(*b"WRLD", 0, &world_top));

        let override_cell = record(
            b"CELL",
            0x0000_0100,
            0,
            &sub(b"EDID", &zstring("GoodneighborTestCell")),
        );
        let mut patch = plugin_header(&["Fallout4.esm"], 0);
        patch.extend(group(
            *b"WRLD",
            0,
            &group_u32(0x0000_003C, 1, &override_cell),
        ));

        let (dir, plugins) =
            scan_from_plugins("audit", &[("Fallout4.esm", master), ("Patch.esp", patch)]);
        let scan = scan_settlements_inner(&dir.join("Data"), &plugins, Vec::new());
        let (settlements, _, _, _, _, _) = build_settlements(scan, &plugins);
        assert_eq!(settlements.len(), 1);
        let cell_scan = scan_cell_audit(&dir.join("Data"), &plugins, Vec::new());
        assert_eq!(cell_scan.plugin_audits.len(), 1);
        let patch_audit = &cell_scan.plugin_audits[0];
        assert!(patch_audit.removes_precombine_fields);
        assert_eq!(patch_audit.cell_overrides, 1);
        assert_eq!(patch_audit.removed_fields.visi, 1);
        assert_eq!(patch_audit.removed_fields.rvis, 1);
        assert_eq!(patch_audit.removed_fields.pcmb, 1);
        assert_eq!(patch_audit.removed_fields.xpri, 1);
        assert_eq!(patch_audit.removed_fields.xcri, 1);
        assert_eq!(
            patch_audit.cells_removing_fields,
            vec!["Fallout4.esm:000100"]
        );
        assert_eq!(cell_scan.cells.len(), 1);
        let audit_cell = &cell_scan.cells[0];
        assert_eq!(audit_cell.cell_key, "Fallout4.esm:000100");
        assert!(audit_cell.base_had_precombines);
        assert!(audit_cell.base_had_previs);
        assert!(!audit_cell.winning_has_precombines);
        assert!(!audit_cell.winning_has_previs);
        assert_eq!(audit_cell.winning_fields_missing.len(), 5);
        assert_eq!(audit_cell.override_count, 1);
        assert_eq!(audit_cell.risk, RiskLevel::High);
        assert!(audit_cell.risk_score >= 5);
        assert!(
            audit_cell
                .risk_reasons
                .iter()
                .any(|reason| reason.contains("urban"))
        );
        let base_xcri = audit_cell.base_xcri.as_ref().unwrap();
        assert_eq!(base_xcri.hashes, 2);
        assert_eq!(base_xcri.pairs, 2);
        assert_eq!(base_xcri.refs, 2);
        let settlement_audits = build_settlement_audits(&settlements, &cell_scan);
        assert_eq!(settlement_audits.len(), 1);
        assert_eq!(
            settlement_audits[0].winning_cell_has_precombines,
            Some(false)
        );
        assert_eq!(settlement_audits[0].cell_risk, Some(RiskLevel::High));
        assert!(settlement_audits[0].cell_affected);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn audit_detects_global_and_mod_ini_settings_without_modifying_them() {
        let dir = temp_dir("ini");
        let data = dir.join("Data");
        std::fs::create_dir_all(&data).unwrap();
        let prefix = dir.join("pfx");
        let docs = prefix.join("drive_c/users/steamuser/Documents/My Games/Fallout4");
        std::fs::create_dir_all(&docs).unwrap();
        let custom = docs.join("Fallout4Custom.ini");
        std::fs::write(
            &custom,
            "[General]\nbUseCombinedObjects=0\nbUsePreCulledObjects=1\n",
        )
        .unwrap();
        let before = std::fs::read(&custom).unwrap();
        let mod_ini = data.join("BadMod.ini");
        std::fs::write(&mod_ini, "[General]\nbUseCombinedObjects=0\n").unwrap();
        let mod_before = std::fs::read(&mod_ini).unwrap();
        let report = audit_global_precombines(&data, dir.as_path(), Some(prefix.as_path()));
        assert!(report.documents_dir.is_some());
        assert_eq!(report.disabled_settings.len(), 1);
        assert_eq!(report.disabled_settings[0].key, "bUseCombinedObjects");
        assert_eq!(report.disabled_settings[0].value, "0");
        assert!(
            report
                .files
                .iter()
                .any(|file| file.name == "Fallout4Custom.ini" && file.exists)
        );
        assert_eq!(report.mod_ini_findings.len(), 1);
        assert_eq!(report.mod_ini_findings[0].key, "bUseCombinedObjects");
        assert!(report.mod_ini_findings[0].disables_precombines);
        assert_eq!(std::fs::read(&custom).unwrap(), before);
        assert_eq!(std::fs::read(&mod_ini).unwrap(), mod_before);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn risk_classifier_is_transparent_and_matches_thresholds() {
        let (score, level, reasons) = evaluate_cell_risk(
            true, true, false, false, true, false, 10, 5, 10, false, 1, 5,
        );
        assert!(score >= 5);
        assert_eq!(level, RiskLevel::High);
        assert!(
            reasons
                .iter()
                .any(|reason| reason.contains("precombine mesh"))
        );
        let (score, level, _) =
            evaluate_cell_risk(true, false, true, false, true, true, 0, 0, 0, false, 1, 0);
        assert_eq!(score, 0);
        assert_eq!(level, RiskLevel::Low);
        let (score, level, _) = evaluate_cell_risk(
            true, false, false, false, true, false, 300, 120, 600, true, 4, 3,
        );
        assert!(score >= 10);
        assert_eq!(level, RiskLevel::High);
    }

    #[test]
    fn rejects_non_fallout4_profiles() {
        let dir = temp_dir("profile");
        let store = Store::open(&dir).unwrap();
        store.create_profile("cp", "cp2077").unwrap();
        let error = list_settlements(&store, "cp", None, None).unwrap_err();
        assert!(matches!(error, Error::Invalid(message) if message.contains("Fallout 4 only")));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn canonical_keys_resolve_masters_new_records_and_light_formids() {
        let masters = vec!["Fallout4.esm".to_owned(), "DLCCoast.esm".to_owned()];
        assert_eq!(
            canonical_key("Mod.esp", &masters, 0x0000_0200),
            "Fallout4.esm:000200"
        );
        assert_eq!(
            canonical_key("Mod.esp", &masters, 0x0100_0200),
            "DLCCoast.esm:000200"
        );
        assert_eq!(
            canonical_key("Mod.esp", &masters, 0x0200_0200),
            "Mod.esp:000200"
        );
        assert_eq!(
            canonical_key("Mod.esp", &masters, 0xFE00_0200),
            "Mod.esp:000200"
        );
        assert_eq!(
            canonical_key("Fallout4.esm", &[], 0x0000_DD60),
            "Fallout4.esm:00DD60"
        );
    }

    #[test]
    fn parses_localized_string_table_format() {
        let mut bytes = Vec::new();
        bytes.extend_from_slice(&2u32.to_le_bytes());
        let data = b"Hello\0World\0";
        bytes.extend_from_slice(&(data.len() as u32).to_le_bytes());
        bytes.extend_from_slice(&10u32.to_le_bytes());
        bytes.extend_from_slice(&0u32.to_le_bytes());
        bytes.extend_from_slice(&20u32.to_le_bytes());
        bytes.extend_from_slice(&6u32.to_le_bytes());
        bytes.extend_from_slice(data);
        let table = parse_string_table(&bytes).unwrap();
        assert_eq!(table.get(&10).map(String::as_str), Some("Hello"));
        assert_eq!(table.get(&20).map(String::as_str), Some("World"));
    }

    #[test]
    #[ignore = "manual read-only smoke test against the real Fallout 4 profile"]
    fn real_profile_smoke() {
        let store = Store::open_default().unwrap();
        let list = list_settlements(&store, "fallout4", None, None).unwrap();
        eprintln!(
            "list: plugins={} scanned={} workbench_unique={} workbench_occ={} markers_unique={} markers_occ={} locations={} settlements={} warnings={}",
            list.plugins_in_load_order,
            list.plugins_scanned,
            list.workbench_refs_found,
            list.workbench_ref_occurrences,
            list.map_markers_found,
            list.map_marker_occurrences,
            list.workshop_locations_found,
            list.settlements.len(),
            list.warnings.len()
        );
        for warning in &list.warnings {
            eprintln!("  warning: {warning}");
        }
        for note in &list.notes {
            eprintln!("  note: {note}");
        }
        let mut by_origin = BTreeMap::new();
        for settlement in &list.settlements {
            *by_origin
                .entry(format!("{:?}", settlement.source_origin))
                .or_insert(0usize) += 1;
        }
        eprintln!("  settlements by origin: {by_origin:?}");
        for settlement in &list.settlements {
            eprintln!(
                "  {} [{}] origin={:?} src={} wb={:?} marker={:?} conf={:?} cell={:?}",
                settlement.display_name,
                settlement.key,
                settlement.source_origin,
                settlement.source_plugin,
                settlement.workbench_ref_id,
                settlement.marker_ref_id,
                settlement.confidence,
                settlement.cell.as_ref().map(|cell| cell.cell_key.as_str()),
            );
        }
        let report = audit(&store, "fallout4", None, None).unwrap();
        eprintln!(
            "audit: plugins={} scanned={} plugin_audits={} affected_cells={} settlements={} disabled_ini={} mod_ini_findings={} warnings={}",
            report.plugins_in_load_order,
            report.plugins_scanned,
            report.plugin_cell_audits.len(),
            report.cells.len(),
            report.settlements.len(),
            report.global_precombine.disabled_settings.len(),
            report.global_precombine.mod_ini_findings.len(),
            report.warnings.len()
        );
        for note in &report.notes {
            eprintln!("  audit note: {note}");
        }
        for warning in &report.warnings {
            eprintln!("  audit warning: {warning}");
        }
        let mut risk_counts = BTreeMap::new();
        for cell in &report.cells {
            *risk_counts
                .entry(format!("{:?}", cell.risk))
                .or_insert(0usize) += 1;
        }
        eprintln!("  cell risk counts: {risk_counts:?}");
        for cell in report.cells.iter().take(20) {
            eprintln!(
                "  cell {} {:?} winning={} plugins={} missing={:?} xcri={:?} risk={:?}/{}",
                cell.cell_key,
                cell.editor_id,
                cell.winning_plugin,
                cell.plugins.len(),
                cell.winning_fields_missing,
                cell.winning_xcri
                    .as_ref()
                    .map(|x| (x.refs, x.hashes, x.pairs)),
                cell.risk,
                cell.risk_score
            );
        }
        for finding in &report.global_precombine.mod_ini_findings {
            eprintln!(
                "  mod ini: {} [{}] {}={}",
                finding.path, finding.section, finding.key, finding.value
            );
        }
        for audit in report.settlements.iter().take(12) {
            eprintln!(
                "  settlement audit {} cell={:?} has_precombines={:?} has_previs={:?} affected={} risk={:?}",
                audit.display_name,
                audit.cell_key,
                audit.winning_cell_has_precombines,
                audit.winning_cell_has_previs,
                audit.cell_affected,
                audit.cell_risk
            );
        }
    }
}
