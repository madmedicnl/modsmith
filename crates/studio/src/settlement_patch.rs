//! Generic Fallout 4 CELL override plugin writer.
//!
//! Builds a regular `.esp` from the active load order that overrides selected
//! CELL records and drops chosen subrecords (`VISI`, `RVIS`, `PCMB`, `XPRI`,
//! `XCRI`, ...). Source records are read from the last active provider in load
//! order, decompressed when needed, and written uncompressed inside the exact
//! nested GRUP container path (for example `WRLD -> world children -> exterior
//! cell block -> exterior cell sub-block -> CELL`, plus an empty `Cell Children`
//! group type 6 like Creation Kit/FO4Edit overrides).
//!
//! Master list choice: the output plugin lists the union of the winning source
//! plugins' masters (in active load order), followed by any source plugin whose
//! own forms are referenced by the copied CELL records. When all copied records
//! come from one plugin this is the source plugin's master list (plus the source
//! plugin itself only when it owns a copied record or is referenced by one), so
//! raw FormID master-index bytes stay unchanged. If combining cells from
//! different plugins shifts any master slot, known CELL FormID offsets (and
//! FormID-group labels) are remapped and the result is verified byte-for-byte;
//! unknown residual references fail loudly instead of writing a broken plugin.
//!
//! The restore-patch variant additionally keeps the winning record of cells
//! that earlier plugins stripped and fills missing restore fields from the
//! nearest earlier active provider that still carries each field (eventually
//! the master). Restored field payloads are remapped from their source
//! provider's master space, and missing fields are inserted relative to the
//! source provider's own CELL subrecord order.

use std::collections::{HashMap, HashSet};
use std::ffi::OsString;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use flate2::read::ZlibDecoder;
use serde::{Deserialize, Serialize};

use modsmith_core::games;
use modsmith_core::plugins::{self, PluginsSyncOptions};
use modsmith_core::records;
use modsmith_core::store::Store;

use crate::StudioError;

const FLAG_COMPRESSED: u32 = 0x0004_0000;
const XXXX_SIGNATURE: [u8; 4] = *b"XXXX";
const CELL_SIGNATURE: [u8; 4] = *b"CELL";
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

/// One active plugin file in ascending load order.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CellSource {
    pub name: String,
    pub path: PathBuf,
    pub order: usize,
}

/// Per-cell report entry for a written CELL override.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CellOverrideCellReport {
    /// Canonical `owner:XXXXXX` cell key.
    pub key: String,
    /// Original query string.
    pub query: String,
    /// Winning provider plugin that supplied the CELL record.
    pub source_plugin: String,
    /// Active load-order index of the winning provider.
    pub source_order: usize,
    /// Byte offset of the winning record in the source plugin.
    pub source_offset: u64,
    /// Raw FormID of the written CELL record.
    pub written_form_id: u32,
    /// Deleted subrecord signatures in source order (strip cells).
    pub deleted_fields: Vec<String>,
    /// Requested delete fields that were not present in the winning record.
    pub absent_fields: Vec<String>,
    /// Patch action for this cell: `"strip"` or `"restore"`.
    #[serde(default)]
    pub action: String,
    /// Restore fields actually inserted from an earlier provider.
    #[serde(default)]
    pub restored_fields: Vec<String>,
    /// Restore fields missing from the winning record and every earlier
    /// provider (skipped and reported in warnings).
    #[serde(default)]
    pub unavailable_fields: Vec<String>,
    /// Subrecord count in the winning CELL record before deletion.
    pub fields_before: usize,
    /// Subrecord count in the written CELL record.
    pub fields_after: usize,
    /// Total bytes of the written CELL record (24-byte header + data).
    pub bytes: usize,
    /// Written record data size (`dataSize` in the record header).
    pub data_bytes: usize,
    /// Decompressed source record data size before deletion.
    pub original_data_bytes: usize,
}

/// Report returned by [`write_cell_field_override_plugin`].
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CellOverrideReport {
    pub path: String,
    pub bytes: usize,
    pub masters: Vec<String>,
    pub total_cells: usize,
    pub total_fields_deleted: usize,
    #[serde(default)]
    pub total_fields_restored: usize,
    pub cells: Vec<CellOverrideCellReport>,
    #[serde(default)]
    pub warnings: Vec<String>,
}

/// Write regular `.esp` overrides for cells that must stay stripped and cells
/// that must regain fields stripped by earlier plugins.
///
/// - `cells_to_strip`: winning CELL record copied with `delete_fields` removed.
/// - `cells_to_restore`: winning CELL record copied with all of its other
///   fields (for example a later lighting override's `XCLC`) preserved; every
///   missing `restore_fields` subrecord is copied from the nearest earlier
///   active provider that still has it, inserted according to that provider's
///   CELL field order, and remapped from that provider's master space.
/// - Fields missing from the winner and all earlier providers are skipped and
///   reported in `unavailable_fields` plus `warnings`.
/// - A cell may not appear in both lists. All cells are resolved before any
///   file is created; unknown cells fail without touching `out_path`.
///
/// Output is regular (non-light, non-master) `.esp` with nested GRUP paths,
/// unified masters and atomic validated write.
#[allow(clippy::too_many_arguments)]
pub fn write_cell_field_restore_patch_plugin(
    profile_name: &str,
    store: &Store,
    cells_to_strip: &[String],
    cells_to_restore: &[String],
    delete_fields: &[String],
    restore_fields: &[String],
    out_path: &Path,
    author: Option<&str>,
    game_path: Option<&Path>,
) -> Result<CellOverrideReport, StudioError> {
    let profile = store
        .load_profile(profile_name)
        .map_err(|error| StudioError::Invalid(error.to_string()))?;
    if profile.game != "fo4" {
        return Err(StudioError::Invalid(format!(
            "cell restore patch plugin is Fallout 4 only (profile '{}' is '{}')",
            profile_name, profile.game
        )));
    }
    if cells_to_strip.is_empty() && cells_to_restore.is_empty() {
        return Err(StudioError::Invalid(
            "cell restore patch requires at least one strip or restore cell".to_owned(),
        ));
    }
    let _ = parse_cell_queries_allow_empty(cells_to_strip)?;
    let _ = parse_cell_queries_allow_empty(cells_to_restore)?;
    let _ = normalize_fields(delete_fields, "delete")?;
    let _ = normalize_fields(restore_fields, "restore")?;

    let sync = plugins::sync_plugins_with_options(
        store,
        profile_name,
        game_path,
        None,
        true,
        &PluginsSyncOptions::default(),
    )
    .map_err(|error| StudioError::Invalid(error.to_string()))?;
    let install = games::detect_fo4(game_path)
        .map_err(|error| StudioError::Invalid(error.to_string()))?
        .ok_or_else(|| StudioError::Invalid("Fallout 4 install not found".to_owned()))?;
    let data_dir = PathBuf::from(install.data_dir);
    let (sources, warnings) =
        resolve_active_plugin_sources(&data_dir, &sync.cc_plugins, &sync.final_lines)?;
    let mut report = write_cell_field_restore_patch_plugin_from_sources(
        &sources,
        cells_to_strip,
        cells_to_restore,
        delete_fields,
        restore_fields,
        out_path,
        author,
    )?;
    report.warnings.extend(warnings);
    Ok(report)
}

/// Lower-level mixed strip/restore writer used by tests and CLI integration.
/// `sources` must be in ascending active load order.
#[allow(clippy::too_many_arguments)]
pub fn write_cell_field_restore_patch_plugin_from_sources(
    sources: &[CellSource],
    cells_to_strip: &[String],
    cells_to_restore: &[String],
    delete_fields: &[String],
    restore_fields: &[String],
    out_path: &Path,
    author: Option<&str>,
) -> Result<CellOverrideReport, StudioError> {
    if cells_to_strip.is_empty() && cells_to_restore.is_empty() {
        return Err(StudioError::Invalid(
            "cell restore patch requires at least one strip or restore cell".to_owned(),
        ));
    }
    let delete_specs = normalize_fields(delete_fields, "delete")?;
    let restore_specs = normalize_fields(restore_fields, "restore")?;
    let strip_queries = parse_cell_queries_allow_empty(cells_to_strip)?;
    let restore_queries = parse_cell_queries_allow_empty(cells_to_restore)?;

    let mut all_queries = Vec::with_capacity(strip_queries.len() + restore_queries.len());
    all_queries.extend(strip_queries.iter().cloned());
    all_queries.extend(restore_queries.iter().cloned());
    let mut histories = resolve_cell_histories(sources, &all_queries)?;
    let restore_histories = histories.split_off(strip_queries.len());
    let strip_winners = histories
        .iter()
        .filter_map(|history| history.winner().cloned())
        .collect::<Vec<_>>();
    let strip_filtered = filter_winners(&strip_winners, &delete_specs);

    let mut warnings = Vec::new();
    let restore_plans = plan_restore_cells(&restore_histories, &restore_specs, &mut warnings);

    let mut master_uses = Vec::new();
    for cell in &strip_filtered {
        master_uses.push(MasterSourceUse {
            name: cell.winner.source_name.clone(),
            path: cell.winner.source_path.clone(),
            order: cell.winner.source_order,
            masters: cell.winner.source_masters.clone(),
            raw_form_id: Some(cell.winner.raw_form_id),
            path_headers: cell.winner.path.clone(),
            fields: cell.kept_fields.clone(),
        });
    }
    for plan in &restore_plans {
        master_uses.push(MasterSourceUse {
            name: plan.winner.source_name.clone(),
            path: plan.winner.source_path.clone(),
            order: plan.winner.source_order,
            masters: plan.winner.source_masters.clone(),
            raw_form_id: Some(plan.winner.raw_form_id),
            path_headers: plan.winner.path.clone(),
            fields: plan.winner_fields.clone(),
        });
        for pick in &plan.picks {
            master_uses.push(MasterSourceUse {
                name: pick.provider_name.clone(),
                path: pick.provider_path.clone(),
                order: pick.provider_order,
                masters: pick.provider_masters.clone(),
                raw_form_id: None,
                path_headers: Vec::new(),
                fields: vec![pick.field.clone()],
            });
        }
    }
    let master_plan = build_master_plan(&master_uses, sources)?;

    let strip_signatures = delete_specs
        .iter()
        .map(|spec| spec.signature)
        .collect::<Vec<_>>();
    let mut prepared = Vec::with_capacity(strip_filtered.len() + restore_plans.len());
    for cell in &strip_filtered {
        let fields = cell.kept_fields.clone();
        let base = prepare_cell_base(&cell.winner, fields, &master_plan)?;
        prepared.push(finalize_prepared_cell(
            base,
            CellAction::Strip,
            cell.deleted_fields.clone(),
            cell.absent_fields.clone(),
            Vec::new(),
            Vec::new(),
            Vec::new(),
            strip_signatures.clone(),
            cell.fields_before,
        )?);
    }
    for plan in &restore_plans {
        prepared.push(prepare_restore_cell(plan, &master_plan)?);
    }

    let report = finish_and_write_plugin(
        out_path,
        &prepared,
        &master_plan.masters,
        author,
        warnings,
    )?;
    Ok(report)
}

/// Write a regular `.esp` overriding selected CELL records from the active
/// profile load order and remove `delete_fields` subrecords from each winning
/// CELL record.
///
/// `cells` entries are `"Plugin.esp:00E0D7"` keys or hexadecimal FormIDs
/// (`"00E0D7"` / `"0000E0D7"`). The requested cells are resolved completely
/// before anything is written; an unknown cell leaves the output untouched.
/// The output is written atomically (unique temp file in the target directory,
/// validated with the existing plugin/record readers, then renamed).
pub fn write_cell_field_override_plugin(
    profile_name: &str,
    store: &Store,
    cells: &[String],
    delete_fields: &[String],
    out_path: &Path,
    author: Option<&str>,
    game_path: Option<&Path>,
) -> Result<CellOverrideReport, StudioError> {
    let profile = store
        .load_profile(profile_name)
        .map_err(|error| StudioError::Invalid(error.to_string()))?;
    if profile.game != "fo4" {
        return Err(StudioError::Invalid(format!(
            "cell override plugin is Fallout 4 only (profile '{}' is '{}')",
            profile_name, profile.game
        )));
    }
    let _ = parse_cell_queries(cells)?;
    let _ = normalize_fields(delete_fields, "delete")?;

    let sync = plugins::sync_plugins_with_options(
        store,
        profile_name,
        game_path,
        None,
        true,
        &PluginsSyncOptions::default(),
    )
    .map_err(|error| StudioError::Invalid(error.to_string()))?;
    let install = games::detect_fo4(game_path)
        .map_err(|error| StudioError::Invalid(error.to_string()))?
        .ok_or_else(|| StudioError::Invalid("Fallout 4 install not found".to_owned()))?;
    let data_dir = PathBuf::from(install.data_dir);
    let (sources, warnings) =
        resolve_active_plugin_sources(&data_dir, &sync.cc_plugins, &sync.final_lines)?;
    let mut report = write_cell_field_override_plugin_from_sources(
        &sources,
        cells,
        delete_fields,
        out_path,
        author,
    )?;
    report.warnings.extend(warnings);
    Ok(report)
}

/// Lower-level writer used by [`write_cell_field_override_plugin`] and tests.
/// `sources` must be in ascending active load order; the last provider wins.
pub fn write_cell_field_override_plugin_from_sources(
    sources: &[CellSource],
    cells: &[String],
    delete_fields: &[String],
    out_path: &Path,
    author: Option<&str>,
) -> Result<CellOverrideReport, StudioError> {
    let delete_specs = normalize_fields(delete_fields, "delete")?;
    let queries = parse_cell_queries(cells)?;
    let histories = resolve_cell_histories(sources, &queries)?;
    let winners = histories
        .iter()
        .filter_map(|history| history.winner().cloned())
        .collect::<Vec<_>>();
    let filtered = filter_winners(&winners, &delete_specs);
    let master_uses = filtered
        .iter()
        .map(|cell| MasterSourceUse {
            name: cell.winner.source_name.clone(),
            path: cell.winner.source_path.clone(),
            order: cell.winner.source_order,
            masters: cell.winner.source_masters.clone(),
            raw_form_id: Some(cell.winner.raw_form_id),
            path_headers: cell.winner.path.clone(),
            fields: cell.kept_fields.clone(),
        })
        .collect::<Vec<_>>();
    let master_plan = build_master_plan(&master_uses, sources)?;
    let delete_signatures = delete_specs
        .iter()
        .map(|spec| spec.signature)
        .collect::<Vec<_>>();
    let mut prepared = Vec::with_capacity(filtered.len());
    for cell in &filtered {
        let base = prepare_cell_base(
            &cell.winner,
            cell.kept_fields.clone(),
            &master_plan,
        )?;
        prepared.push(finalize_prepared_cell(
            base,
            CellAction::Strip,
            cell.deleted_fields.clone(),
            cell.absent_fields.clone(),
            Vec::new(),
            Vec::new(),
            Vec::new(),
            delete_signatures.clone(),
            cell.fields_before,
        )?);
    }
    finish_and_write_plugin(
        out_path,
        &prepared,
        &master_plan.masters,
        author,
        Vec::new(),
    )
}

fn is_plugin_filename(name: &str) -> bool {
    Path::new(name)
        .extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| {
            extension.eq_ignore_ascii_case("esp")
                || extension.eq_ignore_ascii_case("esm")
                || extension.eq_ignore_ascii_case("esl")
        })
}

fn resolve_active_plugin_sources(
    data_dir: &Path,
    cc_plugins: &[String],
    final_lines: &[String],
) -> Result<(Vec<CellSource>, Vec<String>), StudioError> {
    let mut available: HashMap<String, (String, PathBuf)> = HashMap::new();
    if let Ok(entries) = std::fs::read_dir(data_dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            if !path.is_file() {
                continue;
            }
            let Some(name) = path.file_name().and_then(|name| name.to_str()) else {
                continue;
            };
            if !is_plugin_filename(name) {
                continue;
            }
            available.insert(name.to_ascii_lowercase(), (name.to_owned(), path));
        }
    }
    let mut active: Vec<(String, PathBuf)> = Vec::new();
    let mut warnings = Vec::new();
    let push_active = |wanted: &str,
                           active: &mut Vec<(String, PathBuf)>,
                           warnings: &mut Vec<String>| {
        let wanted = wanted.trim();
        if wanted.is_empty() {
            return;
        }
        if active
            .iter()
            .any(|(name, _)| name.eq_ignore_ascii_case(wanted))
        {
            return;
        }
        if let Some((actual, path)) = available.get(&wanted.to_ascii_lowercase()) {
            active.push((actual.clone(), path.clone()));
        } else {
            let warning = format!(
                "active plugin '{wanted}' was not found in {}",
                data_dir.display()
            );
            if !warnings.contains(&warning) {
                warnings.push(warning);
            }
        }
    };
    for base in BASE_GAME_PLUGINS {
        push_active(base, &mut active, &mut warnings);
    }
    for cc in cc_plugins {
        push_active(cc, &mut active, &mut warnings);
    }
    for line in final_lines {
        let trimmed = line.trim();
        let Some(name) = trimmed.strip_prefix('*') else {
            continue;
        };
        let name = name.trim();
        if is_plugin_filename(name) {
            push_active(name, &mut active, &mut warnings);
        }
    }
    let sources = active
        .into_iter()
        .enumerate()
        .map(|(order, (name, path))| CellSource { name, path, order })
        .collect();
    Ok((sources, warnings))
}

// ---------------------------------------------------------------------------
// Low-level Fallout 4 plugin parsing/writing primitives
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
struct Subrecord {
    signature: [u8; 4],
    data: Vec<u8>,
}

#[derive(Debug, Clone)]
struct RawGroupHeader {
    label: [u8; 4],
    group_type: i32,
    tail: [u8; 8],
}

#[derive(Debug, Clone)]
struct PluginHeaderInfo {
    masters: Vec<String>,
    data_end: usize,
}

fn u16_at(bytes: &[u8], offset: usize) -> Option<u16> {
    let slice = bytes.get(offset..offset.checked_add(2)?)?;
    Some(u16::from_le_bytes([slice[0], slice[1]]))
}

fn u32_at(bytes: &[u8], offset: usize) -> Option<u32> {
    let slice = bytes.get(offset..offset.checked_add(4)?)?;
    Some(u32::from_le_bytes([slice[0], slice[1], slice[2], slice[3]]))
}

fn array4_at(bytes: &[u8], offset: usize) -> Option<[u8; 4]> {
    let slice = bytes.get(offset..offset.checked_add(4)?)?;
    Some([slice[0], slice[1], slice[2], slice[3]])
}

fn array8_at(bytes: &[u8], offset: usize) -> Option<[u8; 8]> {
    let slice = bytes.get(offset..offset.checked_add(8)?)?;
    Some([
        slice[0], slice[1], slice[2], slice[3], slice[4], slice[5], slice[6], slice[7],
    ])
}

fn cstr(bytes: &[u8]) -> String {
    let end = bytes
        .iter()
        .position(|byte| *byte == 0)
        .unwrap_or(bytes.len());
    String::from_utf8_lossy(&bytes[..end]).trim().to_owned()
}

fn signature_text(signature: &[u8; 4]) -> String {
    String::from_utf8_lossy(signature).into_owned()
}

fn parse_subrecords(data: &[u8]) -> Result<Vec<Subrecord>, String> {
    let mut out = Vec::new();
    let mut offset = 0usize;
    while offset < data.len() {
        if offset + 6 > data.len() {
            return Err(format!(
                "truncated subrecord header at record-data offset {offset}"
            ));
        }
        let signature = array4_at(data, offset).ok_or_else(|| "bad subrecord".to_owned())?;
        let size = u16_at(data, offset + 4).ok_or_else(|| "bad subrecord size".to_owned())? as usize;
        if signature == XXXX_SIGNATURE {
            if size != 4 {
                return Err(format!("malformed XXXX overflow header (size {size})"));
            }
            if offset + 16 > data.len() {
                return Err("truncated XXXX overflow subrecord".to_owned());
            }
            let real_size =
                u32_at(data, offset + 6).ok_or_else(|| "bad XXXX size".to_owned())? as usize;
            let real_signature = array4_at(data, offset + 10)
                .ok_or_else(|| "bad XXXX signature".to_owned())?;
            let start = offset + 16;
            let end = start
                .checked_add(real_size)
                .filter(|end| *end <= data.len())
                .ok_or_else(|| "XXXX subrecord overruns record data".to_owned())?;
            out.push(Subrecord {
                signature: real_signature,
                data: data[start..end].to_vec(),
            });
            offset = end;
        } else {
            let start = offset + 6;
            let end = start
                .checked_add(size)
                .filter(|end| *end <= data.len())
                .ok_or_else(|| "subrecord overruns record data".to_owned())?;
            out.push(Subrecord {
                signature,
                data: data[start..end].to_vec(),
            });
            offset = end;
        }
    }
    Ok(out)
}

fn parse_plugin_header_bytes(bytes: &[u8]) -> Result<PluginHeaderInfo, String> {
    if bytes.len() < 24 || &bytes[0..4] != b"TES4" {
        return Err("file is not a TES4 plugin".to_owned());
    }
    let data_size = u32_at(bytes, 4).ok_or_else(|| "truncated TES4 header".to_owned())? as usize;
    let data_end = 24usize
        .checked_add(data_size)
        .filter(|end| *end <= bytes.len())
        .ok_or_else(|| "TES4 header extends past end of file".to_owned())?;
    let fields = parse_subrecords(&bytes[24..data_end])
        .map_err(|error| format!("invalid TES4 header subrecords: {error}"))?;
    let mut masters = Vec::new();
    for field in fields {
        if field.signature == *b"MAST" {
            masters.push(cstr(&field.data));
        }
    }
    Ok(PluginHeaderInfo { masters, data_end })
}

fn decompress_record_body(stored: &[u8]) -> Result<Vec<u8>, String> {
    if stored.len() <= 4 {
        return Err("compressed record is too short".to_owned());
    }
    // Fallout 4 compressed record data is `[u32 uncompressed_size][zlib stream]`;
    // like the existing records reader, trust the zlib stream and write the
    // decompressed payload uncompressed.
    let mut decoder = ZlibDecoder::new(&stored[4..]);
    let mut out = Vec::new();
    decoder
        .read_to_end(&mut out)
        .map_err(|error| format!("zlib decompression failed: {error}"))?;
    Ok(out)
}

// ---------------------------------------------------------------------------
// Win-1252 strings for TES4 author/master names
// ---------------------------------------------------------------------------

fn encode_win1252(value: &str) -> Result<Vec<u8>, char> {
    value
        .chars()
        .map(|ch| win1252_byte(ch).ok_or(ch))
        .collect()
}

fn win1252_byte(ch: char) -> Option<u8> {
    match ch {
        '\u{0000}'..='\u{007F}' => Some(ch as u8),
        '\u{00A0}'..='\u{00FF}' => Some(ch as u8),
        '\u{20AC}' => Some(0x80),
        '\u{201A}' => Some(0x82),
        '\u{0192}' => Some(0x83),
        '\u{201E}' => Some(0x84),
        '\u{2026}' => Some(0x85),
        '\u{2020}' => Some(0x86),
        '\u{2021}' => Some(0x87),
        '\u{02C6}' => Some(0x88),
        '\u{2030}' => Some(0x89),
        '\u{0160}' => Some(0x8A),
        '\u{2039}' => Some(0x8B),
        '\u{0152}' => Some(0x8C),
        '\u{017D}' => Some(0x8E),
        '\u{2018}' => Some(0x91),
        '\u{2019}' => Some(0x92),
        '\u{201C}' => Some(0x93),
        '\u{201D}' => Some(0x94),
        '\u{2022}' => Some(0x95),
        '\u{2013}' => Some(0x96),
        '\u{2014}' => Some(0x97),
        '\u{02DC}' => Some(0x98),
        '\u{2122}' => Some(0x99),
        '\u{0161}' => Some(0x9A),
        '\u{203A}' => Some(0x9B),
        '\u{0153}' => Some(0x9C),
        '\u{017E}' => Some(0x9E),
        '\u{0178}' => Some(0x9F),
        _ => None,
    }
}

// ---------------------------------------------------------------------------
// Query parsing and winning CELL resolution
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
struct CellQuery {
    raw: String,
    matcher: QueryMatcher,
}

#[derive(Debug, Clone)]
enum QueryMatcher {
    Key { key_lower: String },
    Low { low: u32 },
    Raw { value: u32 },
}

fn parse_hex_u32(input: &str) -> Result<u32, String> {
    let digits = input
        .strip_prefix("0x")
        .or_else(|| input.strip_prefix("0X"))
        .unwrap_or(input);
    if digits.is_empty() {
        return Err("empty hexadecimal FormID".to_owned());
    }
    if digits.len() > 8 {
        return Err(format!("hexadecimal FormID '{input}' is longer than 8 digits"));
    }
    if !digits.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err(format!("FormID '{input}' is not hexadecimal"));
    }
    u32::from_str_radix(digits, 16).map_err(|error| format!("invalid FormID '{input}': {error}"))
}

fn parse_cell_queries(cells: &[String]) -> Result<Vec<CellQuery>, StudioError> {
    if cells.is_empty() {
        return Err(StudioError::Invalid(
            "cell override requires at least one cell".to_owned(),
        ));
    }
    parse_cell_queries_allow_empty(cells)
}

fn parse_cell_queries_allow_empty(cells: &[String]) -> Result<Vec<CellQuery>, StudioError> {
    let mut queries = Vec::with_capacity(cells.len());
    for raw in cells {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return Err(StudioError::Invalid("cell query is empty".to_owned()));
        }
        let matcher = if let Some((owner, rest)) = trimmed.split_once(':') {
            let owner = owner.trim();
            if owner.is_empty() {
                return Err(StudioError::Invalid(format!(
                    "cell query '{raw}' has an empty owner plugin"
                )));
            }
            let low = parse_hex_u32(rest.trim())
                .map_err(|error| StudioError::Invalid(format!("cell query '{raw}': {error}")))?;
            if low > 0x00FF_FFFF {
                return Err(StudioError::Invalid(format!(
                    "cell query '{raw}': local FormID {low:08X} does not fit in 24 bits"
                )));
            }
            QueryMatcher::Key {
                key_lower: format!("{}:{low:06x}", owner.to_ascii_lowercase()),
            }
        } else {
            let value = parse_hex_u32(trimmed)
                .map_err(|error| StudioError::Invalid(format!("cell query '{raw}': {error}")))?;
            let digits = trimmed
                .strip_prefix("0x")
                .or_else(|| trimmed.strip_prefix("0X"))
                .unwrap_or(trimmed);
            if digits.len() <= 6 {
                QueryMatcher::Low { low: value }
            } else {
                QueryMatcher::Raw { value }
            }
        };
        queries.push(CellQuery {
            raw: trimmed.to_owned(),
            matcher,
        });
    }
    Ok(queries)
}

fn query_matches(
    query: &CellQuery,
    canonical_key_lower: &str,
    raw_form_id: u32,
    low: u32,
) -> bool {
    match &query.matcher {
        QueryMatcher::Key { key_lower } => key_lower == canonical_key_lower,
        QueryMatcher::Low { low: target } => *target == low,
        QueryMatcher::Raw { value } => *value == raw_form_id,
    }
}

#[derive(Debug, Clone)]
struct ResolvedWinner {
    query: String,
    key: String,
    source_name: String,
    source_path: PathBuf,
    source_order: usize,
    source_offset: u64,
    source_masters: Vec<String>,
    raw_form_id: u32,
    raw_flags: u32,
    timestamp: u16,
    version_control: u16,
    form_version: u16,
    unknown_header: u16,
    path: Vec<RawGroupHeader>,
    children_tail: [u8; 8],
    fields: Vec<Subrecord>,
    original_data_bytes: usize,
}

#[derive(Default)]
struct ScanOutput {
    matches: HashMap<usize, HashMap<String, Vec<ResolvedWinner>>>,
    children_tails: HashMap<u32, [u8; 8]>,
}

struct PluginScanner<'a> {
    bytes: &'a [u8],
    source: &'a CellSource,
    masters: &'a [String],
    queries: &'a [CellQuery],
    out: ScanOutput,
}

impl PluginScanner<'_> {
    fn walk(&mut self, start: usize, end: usize, path: &mut Vec<RawGroupHeader>) -> Result<(), String> {
        let limit = end.min(self.bytes.len());
        let mut offset = start;
        while offset + 4 <= limit {
            let signature = array4_at(self.bytes, offset).ok_or_else(|| "bad signature".to_owned())?;
            if signature == *b"GRUP" {
                if offset + 24 > limit {
                    return Err("truncated GRUP header".to_owned());
                }
                let group_size = u32_at(self.bytes, offset + 4)
                    .ok_or_else(|| "bad GRUP size".to_owned())?
                    as usize;
                if group_size < 24 || offset + group_size > limit {
                    return Err(format!("bad GRUP size {group_size}"));
                }
                let label = array4_at(self.bytes, offset + 8)
                    .ok_or_else(|| "bad GRUP label".to_owned())?;
                let kind = u32_at(self.bytes, offset + 12)
                    .ok_or_else(|| "bad GRUP type".to_owned())?
                    as i32;
                let tail = array8_at(self.bytes, offset + 16)
                    .ok_or_else(|| "bad GRUP trailer".to_owned())?;
                if kind == 6 {
                    self.out
                        .children_tails
                        .insert(u32::from_le_bytes(label), tail);
                }
                path.push(RawGroupHeader {
                    label,
                    group_type: kind,
                    tail,
                });
                self.walk(offset + 24, offset + group_size, path)?;
                path.pop();
                offset += group_size;
                continue;
            }
            if offset + 24 > limit {
                return Err("truncated record header".to_owned());
            }
            let data_size = u32_at(self.bytes, offset + 4)
                .ok_or_else(|| "bad record size".to_owned())? as usize;
            let flags = u32_at(self.bytes, offset + 8)
                .ok_or_else(|| "bad record flags".to_owned())?;
            let raw_form_id = u32_at(self.bytes, offset + 12)
                .ok_or_else(|| "bad record FormID".to_owned())?;
            let data_start = offset + 24;
            let data_end = data_start
                .checked_add(data_size)
                .filter(|end| *end <= limit)
                .ok_or_else(|| "record extends past group".to_owned())?;
            if signature == CELL_SIGNATURE {
                let high = (raw_form_id >> 24) as usize;
                let low = raw_form_id & 0x00FF_FFFF;
                let owner = if high == 0xFE {
                    self.source.name.clone()
                } else if high < self.masters.len() {
                    self.masters[high].clone()
                } else {
                    self.source.name.clone()
                };
                let key = format!("{owner}:{low:06X}");
                let key_lower = key.to_ascii_lowercase();
                let matching: Vec<usize> = self
                    .queries
                    .iter()
                    .enumerate()
                    .filter_map(|(index, query)| {
                        query_matches(query, &key_lower, raw_form_id, low).then_some(index)
                    })
                    .collect();
                if !matching.is_empty() {
                    let stored = &self.bytes[data_start..data_end];
                    let body = if flags & FLAG_COMPRESSED != 0 {
                        decompress_record_body(stored).map_err(|error| {
                            format!("CELL record {key} cannot be decompressed: {error}")
                        })?
                    } else {
                        stored.to_vec()
                    };
                    let fields = parse_subrecords(&body).map_err(|error| {
                        format!("CELL record {key} has invalid subrecords: {error}")
                    })?;
                    let timestamp =
                        u16_at(self.bytes, offset + 16).ok_or_else(|| "bad timestamp".to_owned())?;
                    let version_control =
                        u16_at(self.bytes, offset + 18).ok_or_else(|| "bad version".to_owned())?;
                    let form_version =
                        u16_at(self.bytes, offset + 20).ok_or_else(|| "bad form version".to_owned())?;
                    let unknown_header =
                        u16_at(self.bytes, offset + 22).ok_or_else(|| "bad header".to_owned())?;
                    let winner = ResolvedWinner {
                        query: String::new(),
                        key,
                        source_name: self.source.name.clone(),
                        source_path: self.source.path.clone(),
                        source_order: self.source.order,
                        source_offset: offset as u64,
                        source_masters: self.masters.to_vec(),
                        raw_form_id,
                        raw_flags: flags,
                        timestamp,
                        version_control,
                        form_version,
                        unknown_header,
                        path: path.clone(),
                        children_tail: [0; 8],
                        fields,
                        original_data_bytes: body.len(),
                    };
                    for query_index in matching {
                        let mut candidate = winner.clone();
                        candidate.query = self.queries[query_index].raw.clone();
                        self.out
                            .matches
                            .entry(query_index)
                            .or_default()
                            .entry(key_lower.clone())
                            .or_default()
                            .push(candidate);
                    }
                }
            }
            offset = data_end;
        }
        Ok(())
    }
}

#[derive(Debug, Clone)]
struct ResolvedCellHistory {
    key: String,
    providers: Vec<ResolvedWinner>,
}

impl ResolvedCellHistory {
    fn winner(&self) -> Option<&ResolvedWinner> {
        self.providers.last()
    }
}

fn resolve_cell_histories(
    sources: &[CellSource],
    queries: &[CellQuery],
) -> Result<Vec<ResolvedCellHistory>, StudioError> {
    if sources.is_empty() {
        return Err(StudioError::Invalid(
            "no active plugins are available to resolve cells".to_owned(),
        ));
    }
    let mut histories: Vec<HashMap<String, Vec<ResolvedWinner>>> =
        (0..queries.len()).map(|_| HashMap::new()).collect();
    for source in sources {
        let bytes = std::fs::read(&source.path).map_err(|error| {
            StudioError::Invalid(format!(
                "cannot read active plugin '{}' ({}): {error}",
                source.name,
                source.path.display()
            ))
        })?;
        let header = parse_plugin_header_bytes(&bytes).map_err(|error| {
            StudioError::Invalid(format!(
                "active plugin '{}' has an invalid header: {error}",
                source.name
            ))
        })?;
        let mut scanner = PluginScanner {
            bytes: &bytes,
            source,
            masters: &header.masters,
            queries,
            out: ScanOutput::default(),
        };
        let mut path = Vec::new();
        scanner
            .walk(header.data_end, bytes.len(), &mut path)
            .map_err(|error| {
                StudioError::Invalid(format!("active plugin '{}': {error}", source.name))
            })?;
        for query_map in scanner.out.matches.values_mut() {
            for candidates in query_map.values_mut() {
                for candidate in candidates {
                    if let Some(tail) = scanner.out.children_tails.get(&candidate.raw_form_id) {
                        candidate.children_tail = *tail;
                    }
                }
            }
        }
        for (query_index, query_map) in scanner.out.matches {
            let target = &mut histories[query_index];
            for (key, mut candidates) in query_map {
                target.entry(key).or_default().append(&mut candidates);
            }
        }
    }

    let mut missing = Vec::new();
    let mut ambiguous = Vec::new();
    let mut selected = Vec::new();
    for (query_index, query) in queries.iter().enumerate() {
        let map = &histories[query_index];
        if map.is_empty() {
            missing.push(query.raw.clone());
            continue;
        }
        if map.len() > 1 {
            let mut keys = map.keys().cloned().collect::<Vec<_>>();
            keys.sort();
            ambiguous.push(format!(
                "cell query '{}' matches multiple cells: {}",
                query.raw,
                keys.join(", ")
            ));
            continue;
        }
        if let Some((_, providers)) = map.iter().next()
            && let Some(winner) = providers.last()
        {
            selected.push(ResolvedCellHistory {
                key: winner.key.clone(),
                providers: providers.clone(),
            });
        }
    }
    if !missing.is_empty() {
        return Err(StudioError::Invalid(format!(
            "cell(s) not found in the active load order: {} (checked {} active plugin(s))",
            missing
                .iter()
                .map(|query| format!("'{query}'"))
                .collect::<Vec<_>>()
                .join(", "),
            sources.len()
        )));
    }
    if !ambiguous.is_empty() {
        return Err(StudioError::Invalid(ambiguous.join("; ")));
    }
    let mut seen: HashMap<String, usize> = HashMap::new();
    for (index, history) in selected.iter().enumerate() {
        let lower = history.key.to_ascii_lowercase();
        if let Some(previous) = seen.insert(lower, index) {
            return Err(StudioError::Invalid(format!(
                "cell '{}' resolves to {} which was already requested by '{}'",
                queries[index].raw, history.key, queries[previous].raw
            )));
        }
    }
    Ok(selected)
}

// ---------------------------------------------------------------------------
// Field deletion, master union and FormID remapping
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
struct DeleteField {
    signature: [u8; 4],
    name: String,
}

fn normalize_fields(raw: &[String], kind: &str) -> Result<Vec<DeleteField>, StudioError> {
    let mut out = Vec::new();
    for item in raw {
        let trimmed = item.trim();
        if trimmed.len() != 4
            || !trimmed
                .bytes()
                .all(|byte| (0x20..=0x7E).contains(&byte))
        {
            return Err(StudioError::Invalid(format!(
                "{kind} field signature '{item}' must be exactly 4 printable ASCII characters"
            )));
        }
        let name = trimmed.to_ascii_uppercase();
        let signature = [
            name.as_bytes()[0],
            name.as_bytes()[1],
            name.as_bytes()[2],
            name.as_bytes()[3],
        ];
        if signature == XXXX_SIGNATURE {
            return Err(StudioError::Invalid(format!(
                "'XXXX' is the subrecord overflow marker and cannot be used as a {kind} field"
            )));
        }
        if !out
            .iter()
            .any(|existing: &DeleteField| existing.signature == signature)
        {
            out.push(DeleteField { signature, name });
        }
    }
    Ok(out)
}

struct FilteredCell {
    winner: ResolvedWinner,
    kept_fields: Vec<Subrecord>,
    deleted_fields: Vec<String>,
    absent_fields: Vec<String>,
    fields_before: usize,
}

fn filter_winners(winners: &[ResolvedWinner], delete_specs: &[DeleteField]) -> Vec<FilteredCell> {
    let mut out = Vec::with_capacity(winners.len());
    for winner in winners {
        let mut kept_fields = Vec::new();
        let mut deleted_fields = Vec::new();
        let mut present = vec![false; delete_specs.len()];
        for field in &winner.fields {
            if let Some(index) = delete_specs
                .iter()
                .position(|delete| field.signature.eq_ignore_ascii_case(&delete.signature))
            {
                present[index] = true;
                deleted_fields.push(signature_text(&field.signature));
            } else {
                kept_fields.push(field.clone());
            }
        }
        let absent_fields = delete_specs
            .iter()
            .enumerate()
            .filter(|(index, _)| !present[*index])
            .map(|(_, delete)| delete.name.clone())
            .collect();
        out.push(FilteredCell {
            winner: winner.clone(),
            kept_fields,
            deleted_fields,
            absent_fields,
            fields_before: winner.fields.len(),
        });
    }
    out
}

struct SourceGroupInfo {
    key_lower: String,
    name: String,
    order: usize,
    path: PathBuf,
    masters: Vec<String>,
    self_needed: bool,
    scan_fields: Vec<Subrecord>,
}

struct MasterSourceUse {
    name: String,
    path: PathBuf,
    order: usize,
    masters: Vec<String>,
    raw_form_id: Option<u32>,
    path_headers: Vec<RawGroupHeader>,
    fields: Vec<Subrecord>,
}

struct ChangedSlot {
    old: u8,
    new: u8,
    ids: HashSet<u32>,
    owner: String,
}

struct SourceSlotPlan {
    slot_map: Vec<Option<usize>>,
    changed: Vec<ChangedSlot>,
}

struct MasterPlan {
    masters: Vec<String>,
    source_plans: HashMap<String, SourceSlotPlan>,
}

fn is_formid_group_type(group_type: i32) -> bool {
    matches!(group_type, 1 | 6 | 7 | 8 | 9 | 10)
}

fn find_plugin_next_to(parent: &Path, name: &str) -> Option<PathBuf> {
    let entries = std::fs::read_dir(parent).ok()?;
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        if path
            .file_name()
            .and_then(|file_name| file_name.to_str())
            .is_some_and(|file_name| file_name.eq_ignore_ascii_case(name))
        {
            return Some(path);
        }
    }
    None
}

fn load_plugin_form_ids(
    owner: &str,
    owner_is_self: bool,
    source_path: &Path,
    sources: &[CellSource],
    cache: &mut HashMap<String, HashSet<u32>>,
) -> Result<HashSet<u32>, StudioError> {
    let key = owner.to_ascii_lowercase();
    if let Some(cached) = cache.get(&key) {
        return Ok(cached.clone());
    }
    let path = if owner_is_self {
        Some(source_path.to_path_buf())
    } else if let Some(source) = sources
        .iter()
        .find(|source| source.name.eq_ignore_ascii_case(owner))
    {
        Some(source.path.clone())
    } else {
        source_path
            .parent()
            .and_then(|parent| find_plugin_next_to(parent, owner))
    };
    let Some(path) = path else {
        return Err(StudioError::Invalid(format!(
            "cannot remap FormID references to '{}' for '{}': plugin file was not found next to '{}'",
            owner,
            source_path.display(),
            source_path
                .parent()
                .map(|parent| parent.display().to_string())
                .unwrap_or_else(|| "?".to_owned())
        )));
    };
    let ids = records::plugin_record_form_ids(&path).map_err(|error| {
        StudioError::Invalid(format!(
            "cannot read FormID table of '{}' ({}): {error}",
            owner,
            path.display()
        ))
    })?;
    let set = ids.into_iter().collect::<HashSet<u32>>();
    cache.insert(key, set.clone());
    Ok(set)
}

fn build_master_plan(
    uses: &[MasterSourceUse],
    sources: &[CellSource],
) -> Result<MasterPlan, StudioError> {
    let mut source_groups: Vec<SourceGroupInfo> = Vec::new();
    let mut index_by_name: HashMap<String, usize> = HashMap::new();
    for source_use in uses {
        let key = source_use.name.to_ascii_lowercase();
        let index = if let Some(index) = index_by_name.get(&key).copied() {
            index
        } else {
            let index = source_groups.len();
            index_by_name.insert(key.clone(), index);
            source_groups.push(SourceGroupInfo {
                key_lower: key,
                name: source_use.name.clone(),
                order: source_use.order,
                path: source_use.path.clone(),
                masters: source_use.masters.clone(),
                self_needed: false,
                scan_fields: Vec::new(),
            });
            index
        };
        let info = &mut source_groups[index];
        let master_count = info.masters.len();
        if source_use
            .raw_form_id
            .is_some_and(|raw| ((raw >> 24) as usize) == master_count)
        {
            info.self_needed = true;
        }
        for group in &source_use.path_headers {
            if is_formid_group_type(group.group_type) {
                let value = u32::from_le_bytes(group.label);
                if ((value >> 24) as usize) == master_count {
                    info.self_needed = true;
                    break;
                }
            }
        }
        info.scan_fields.extend(source_use.fields.iter().cloned());
    }

    for info in &mut source_groups {
        if info.self_needed || info.scan_fields.is_empty() {
            continue;
        }
        let ids = records::plugin_record_form_ids(&info.path)
            .map_err(|error| {
                StudioError::Invalid(format!(
                    "cannot read own FormIDs of '{}' to check embedded references: {error}",
                    info.name
                ))
            })?
            .into_iter()
            .collect::<HashSet<u32>>();
        if ids.is_empty() {
            continue;
        }
        let self_slot = info.masters.len();
        'outer: for field in &info.scan_fields {
            for window in field.data.windows(4) {
                let value = u32::from_le_bytes([window[0], window[1], window[2], window[3]]);
                if ((value >> 24) as usize) == self_slot
                    && ids.contains(&(value & 0x00FF_FFFF))
                {
                    info.self_needed = true;
                    break 'outer;
                }
            }
        }
    }

    source_groups.sort_by(|left, right| {
        left.order
            .cmp(&right.order)
            .then_with(|| left.key_lower.cmp(&right.key_lower))
    });

    let mut masters: Vec<String> = Vec::new();
    let mut master_index: HashMap<String, usize> = HashMap::new();
    for info in &source_groups {
        for master in &info.masters {
            let lower = master.to_ascii_lowercase();
            if let std::collections::hash_map::Entry::Vacant(entry) =
                master_index.entry(lower)
            {
                entry.insert(masters.len());
                masters.push(master.clone());
            }
        }
    }
    for info in &source_groups {
        if !info.self_needed {
            continue;
        }
        let lower = info.name.to_ascii_lowercase();
        if let std::collections::hash_map::Entry::Vacant(entry) =
            master_index.entry(lower)
        {
            entry.insert(masters.len());
            masters.push(info.name.clone());
        }
    }
    if masters.len() > 0xFE {
        return Err(StudioError::Invalid(format!(
            "too many master files for a Fallout 4 plugin ({} masters)",
            masters.len()
        )));
    }

    let mut plans: HashMap<String, SourceSlotPlan> = HashMap::new();
    let mut ids_cache: HashMap<String, HashSet<u32>> = HashMap::new();
    for info in &source_groups {
        let master_count = info.masters.len();
        let mut slot_map = Vec::with_capacity(master_count + 1);
        for master in &info.masters {
            let position = master_index
                .get(&master.to_ascii_lowercase())
                .copied()
                .ok_or_else(|| StudioError::Invalid("internal master map mismatch".to_owned()))?;
            slot_map.push(Some(position));
        }
        slot_map.push(master_index.get(&info.name.to_ascii_lowercase()).copied());
        let mut changed = Vec::new();
        for (old, target) in slot_map.iter().enumerate() {
            let Some(new) = *target else {
                continue;
            };
            if old == new {
                continue;
            }
            let owner_is_self = old == master_count;
            let owner = if owner_is_self {
                info.name.clone()
            } else {
                info.masters[old].clone()
            };
            let ids = load_plugin_form_ids(
                &owner,
                owner_is_self,
                &info.path,
                sources,
                &mut ids_cache,
            )?;
            let old_slot = u8::try_from(old).map_err(|_| {
                StudioError::Invalid(format!(
                    "source plugin '{}' has too many master slots to remap",
                    info.name
                ))
            })?;
            let new_slot = u8::try_from(new).map_err(|_| {
                StudioError::Invalid(format!(
                    "output plugin has too many master slots to remap '{}'",
                    info.name
                ))
            })?;
            changed.push(ChangedSlot {
                old: old_slot,
                new: new_slot,
                ids,
                owner,
            });
        }
        plans.insert(
            info.key_lower.clone(),
            SourceSlotPlan { slot_map, changed },
        );
    }
    Ok(MasterPlan {
        masters,
        source_plans: plans,
    })
}

fn known_cell_formid_offsets(signature: &[u8; 4], data: &[u8]) -> Vec<usize> {
    let len = data.len();
    match signature {
        b"LTMP" | b"XLCN" | b"XOWN" | b"XCWT" | b"XILL" | b"XCCM" | b"XCAS" | b"XEZN"
        | b"XCMO" | b"XCIM" | b"XGDR" | b"RVIS" => {
            if len == 4 {
                vec![0]
            } else {
                Vec::new()
            }
        }
        b"XILW" if len >= 4 => vec![0],
        b"XCLR" | b"XPRI" if len.is_multiple_of(4) => (0..len).step_by(4).collect(),
        b"XCRI" if len >= 8 => {
            let mesh_count = u32::from_le_bytes([data[0], data[1], data[2], data[3]]) as usize;
            let pair_word_count =
                u32::from_le_bytes([data[4], data[5], data[6], data[7]]) as usize;
            let offsets = 8usize.saturating_add(mesh_count.saturating_mul(4));
            if pair_word_count.is_multiple_of(2)
                && offsets
                    .checked_add(pair_word_count.saturating_mul(4))
                    .is_some_and(|end| end <= len)
            {
                // pair_word_count counts u32 words: each (REFR, mesh hash) pair
                // is two words, and the FormID is the first word of the pair.
                let pair_count = pair_word_count / 2;
                (0..pair_count)
                    .map(|index| offsets + index * 8)
                    .collect()
            } else {
                Vec::new()
            }
        }
        _ => Vec::new(),
    }
}

fn is_known_non_formid_cell_field(signature: &[u8; 4]) -> bool {
    matches!(
        signature,
        b"EDID"
            | b"FULL"
            | b"DATA"
            | b"XCLC"
            | b"MHDT"
            | b"XCLL"
            | b"XCLW"
            | b"VISI"
            | b"PCMB"
            | b"XRNK"
            | b"XWCN"
            | b"XWCU"
            | b"TVDT"
    )
}

fn remap_cell_fields(
    fields: &mut [Subrecord],
    changed: &[ChangedSlot],
    key: &str,
    source_name: &str,
) -> Result<(), StudioError> {
    if changed.is_empty() {
        return Ok(());
    }
    for field in fields.iter_mut() {
        let offsets = known_cell_formid_offsets(&field.signature, &field.data);
        for offset in offsets {
            if offset + 4 > field.data.len() {
                continue;
            }
            let value = u32::from_le_bytes([
                field.data[offset],
                field.data[offset + 1],
                field.data[offset + 2],
                field.data[offset + 3],
            ]);
            let old_slot = (value >> 24) as u8;
            let Some(change) = changed.iter().find(|change| change.old == old_slot) else {
                continue;
            };
            if !change.ids.contains(&(value & 0x00FF_FFFF)) {
                continue;
            }
            let updated = (u32::from(change.new) << 24) | (value & 0x00FF_FFFF);
            field.data[offset..offset + 4].copy_from_slice(&updated.to_le_bytes());
        }
    }
    for change in changed {
        if change.ids.is_empty() {
            continue;
        }
        for field in fields.iter() {
            if known_cell_formid_offsets(&field.signature, &field.data).is_empty()
                && !is_known_non_formid_cell_field(&field.signature)
            {
                // Unknown layout: conservatively reject any 4-byte window that
                // could be a stale FormID referring to the moved master slot.
                for window in field.data.windows(4) {
                    let value = u32::from_le_bytes([window[0], window[1], window[2], window[3]]);
                    if (value >> 24) as u8 == change.old
                        && change.ids.contains(&(value & 0x00FF_FFFF))
                    {
                        return Err(StudioError::Invalid(format!(
                            "CELL '{key}' from '{source_name}': subrecord '{}' still references old master slot {} ('{}'); unknown FormID layout cannot be remapped safely",
                            signature_text(&field.signature),
                            change.old,
                            change.owner
                        )));
                    }
                }
            }
        }
    }
    Ok(())
}

fn remap_group_label(
    header: &RawGroupHeader,
    plan: &SourceSlotPlan,
    key: &str,
    source_name: &str,
) -> Result<[u8; 4], StudioError> {
    if !is_formid_group_type(header.group_type) {
        return Ok(header.label);
    }
    let value = u32::from_le_bytes(header.label);
    let old = (value >> 24) as usize;
    if old == 0xFE {
        return Err(StudioError::Invalid(format!(
            "CELL '{key}' from '{source_name}': group type {} uses an unsupported raw 0xFE FormID label",
            header.group_type
        )));
    }
    let new = plan
        .slot_map
        .get(old)
        .and_then(|slot| *slot)
        .ok_or_else(|| {
            StudioError::Invalid(format!(
                "CELL '{key}' from '{source_name}': group type {} FormID {value:08X} references unmapped master slot {old}",
                header.group_type
            ))
        })?;
    Ok((((new as u32) << 24) | (value & 0x00FF_FFFF)).to_le_bytes())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CellAction {
    Strip,
    Restore,
}

struct PreparedCellBase {
    query: String,
    key: String,
    source_plugin: String,
    source_order: usize,
    source_offset: u64,
    written_form_id: u32,
    flags: u32,
    timestamp: u16,
    version_control: u16,
    form_version: u16,
    unknown_header: u16,
    path: Vec<RawGroupHeader>,
    children_tail: [u8; 8],
    fields: Vec<Subrecord>,
    original_data_bytes: usize,
}

struct PreparedCell {
    query: String,
    key: String,
    source_plugin: String,
    source_order: usize,
    source_offset: u64,
    written_form_id: u32,
    flags: u32,
    timestamp: u16,
    version_control: u16,
    form_version: u16,
    unknown_header: u16,
    path: Vec<RawGroupHeader>,
    children_tail: [u8; 8],
    fields: Vec<Subrecord>,
    action: CellAction,
    deleted_fields: Vec<String>,
    absent_fields: Vec<String>,
    restored_fields: Vec<String>,
    unavailable_fields: Vec<String>,
    required_present: Vec<[u8; 4]>,
    required_absent: Vec<[u8; 4]>,
    fields_before: usize,
    record_bytes: usize,
    data_bytes: usize,
    original_data_bytes: usize,
}

fn field_encoded_len(data_len: usize) -> usize {
    if data_len > u16::MAX as usize {
        16 + data_len
    } else {
        6 + data_len
    }
}

fn encoded_fields_len(fields: &[Subrecord]) -> Result<usize, StudioError> {
    let mut total = 0usize;
    for field in fields {
        if field.signature == XXXX_SIGNATURE {
            return Err(StudioError::Invalid(
                "record contains reserved XXXX subrecord signature".to_owned(),
            ));
        }
        if field.data.len() > u32::MAX as usize {
            return Err(StudioError::Invalid(
                "subrecord payload exceeds the 32-bit size limit".to_owned(),
            ));
        }
        total = total
            .checked_add(field_encoded_len(field.data.len()))
            .ok_or_else(|| StudioError::Invalid("record is too large".to_owned()))?;
    }
    Ok(total)
}

fn prepare_cell_base(
    winner: &ResolvedWinner,
    mut fields: Vec<Subrecord>,
    plan: &MasterPlan,
) -> Result<PreparedCellBase, StudioError> {
    let source_plan = plan
        .source_plans
        .get(&winner.source_name.to_ascii_lowercase())
        .ok_or_else(|| StudioError::Invalid("internal source slot plan missing".to_owned()))?;
    let high = (winner.raw_form_id >> 24) as usize;
    if high == 0xFE {
        return Err(StudioError::Invalid(format!(
            "cannot copy CELL '{}' from '{}': record FormID {:08X} uses an unsupported raw 0xFE light-master index",
            winner.key, winner.source_name, winner.raw_form_id
        )));
    }
    if high > winner.source_masters.len() {
        return Err(StudioError::Invalid(format!(
            "CELL '{}' from '{}': record FormID {:08X} references master index {} but plugin has only {} master(s)",
            winner.key,
            winner.source_name,
            winner.raw_form_id,
            high,
            winner.source_masters.len()
        )));
    }
    let new_high = source_plan
        .slot_map
        .get(high)
        .and_then(|slot| *slot)
        .ok_or_else(|| {
            StudioError::Invalid(format!(
                "CELL '{}' from '{}': cannot map record FormID master slot {high}",
                winner.key, winner.source_name
            ))
        })?;
    let written_form_id = ((new_high as u32) << 24) | (winner.raw_form_id & 0x00FF_FFFF);
    remap_cell_fields(
        &mut fields,
        &source_plan.changed,
        &winner.key,
        &winner.source_name,
    )?;
    let mut path = Vec::with_capacity(winner.path.len());
    for header in &winner.path {
        path.push(RawGroupHeader {
            label: remap_group_label(header, source_plan, &winner.key, &winner.source_name)?,
            group_type: header.group_type,
            tail: header.tail,
        });
    }
    Ok(PreparedCellBase {
        query: winner.query.clone(),
        key: winner.key.clone(),
        source_plugin: winner.source_name.clone(),
        source_order: winner.source_order,
        source_offset: winner.source_offset,
        written_form_id,
        flags: winner.raw_flags & !FLAG_COMPRESSED,
        timestamp: winner.timestamp,
        version_control: winner.version_control,
        form_version: winner.form_version,
        unknown_header: winner.unknown_header,
        path,
        children_tail: winner.children_tail,
        fields,
        original_data_bytes: winner.original_data_bytes,
    })
}

#[allow(clippy::too_many_arguments)]
fn finalize_prepared_cell(
    base: PreparedCellBase,
    action: CellAction,
    deleted_fields: Vec<String>,
    absent_fields: Vec<String>,
    restored_fields: Vec<String>,
    unavailable_fields: Vec<String>,
    required_present: Vec<[u8; 4]>,
    required_absent: Vec<[u8; 4]>,
    fields_before: usize,
) -> Result<PreparedCell, StudioError> {
    let data_bytes = encoded_fields_len(&base.fields)?;
    let record_bytes = 24usize
        .checked_add(data_bytes)
        .ok_or_else(|| StudioError::Invalid("CELL record is too large".to_owned()))?;
    Ok(PreparedCell {
        query: base.query,
        key: base.key,
        source_plugin: base.source_plugin,
        source_order: base.source_order,
        source_offset: base.source_offset,
        written_form_id: base.written_form_id,
        flags: base.flags,
        timestamp: base.timestamp,
        version_control: base.version_control,
        form_version: base.form_version,
        unknown_header: base.unknown_header,
        path: base.path,
        children_tail: base.children_tail,
        fields: base.fields,
        action,
        deleted_fields,
        absent_fields,
        restored_fields,
        unavailable_fields,
        required_present,
        required_absent,
        fields_before,
        record_bytes,
        data_bytes,
        original_data_bytes: base.original_data_bytes,
    })
}

struct RestorePick {
    field: Subrecord,
    provider_name: String,
    provider_path: PathBuf,
    provider_order: usize,
    provider_masters: Vec<String>,
    provider_fields: Vec<Subrecord>,
    provider_index: usize,
}

struct RestoreCellPlan {
    winner: ResolvedWinner,
    winner_fields: Vec<Subrecord>,
    picks: Vec<RestorePick>,
    restored_fields: Vec<String>,
    unavailable_fields: Vec<String>,
    unavailable_signatures: Vec<[u8; 4]>,
    required_present: Vec<[u8; 4]>,
    fields_before: usize,
}

fn plan_restore_cells(
    histories: &[ResolvedCellHistory],
    restore_specs: &[DeleteField],
    warnings: &mut Vec<String>,
) -> Vec<RestoreCellPlan> {
    let mut plans = Vec::with_capacity(histories.len());
    for history in histories {
        let Some(winner_index) = history.providers.len().checked_sub(1) else {
            continue;
        };
        let winner = &history.providers[winner_index];
        let mut picks = Vec::new();
        let mut restored_fields = Vec::new();
        let mut unavailable_fields = Vec::new();
        let mut unavailable_signatures = Vec::new();
        let mut required_present = Vec::new();
        for spec in restore_specs {
            if winner
                .fields
                .iter()
                .any(|field| field.signature.eq_ignore_ascii_case(&spec.signature))
            {
                required_present.push(spec.signature);
                continue;
            }
            let mut source = None;
            for provider in history.providers[..winner_index].iter().rev() {
                if let Some(index) = provider
                    .fields
                    .iter()
                    .position(|field| field.signature.eq_ignore_ascii_case(&spec.signature))
                {
                    source = Some((provider, index));
                    break;
                }
            }
            if let Some((provider, provider_index)) = source {
                picks.push(RestorePick {
                    field: provider.fields[provider_index].clone(),
                    provider_name: provider.source_name.clone(),
                    provider_path: provider.source_path.clone(),
                    provider_order: provider.source_order,
                    provider_masters: provider.source_masters.clone(),
                    provider_fields: provider.fields.clone(),
                    provider_index,
                });
                required_present.push(spec.signature);
                restored_fields.push(spec.name.clone());
            } else {
                unavailable_fields.push(spec.name.clone());
                unavailable_signatures.push(spec.signature);
                warnings.push(format!(
                    "cell '{}': restore field '{}' is absent from the winning CELL and every earlier provider; skipped",
                    history.key, spec.name
                ));
            }
        }
        plans.push(RestoreCellPlan {
            winner: winner.clone(),
            winner_fields: winner.fields.clone(),
            picks,
            restored_fields,
            unavailable_fields,
            unavailable_signatures,
            required_present,
            fields_before: winner.fields.len(),
        });
    }
    plans
}

fn insert_restored_field(
    output_fields: &mut Vec<Subrecord>,
    field: Subrecord,
    provider_fields: &[Subrecord],
    provider_index: usize,
) {
    let next_position = provider_fields
        .iter()
        .skip(provider_index + 1)
        .find_map(|candidate| {
            output_fields
                .iter()
                .position(|existing| existing.signature.eq_ignore_ascii_case(&candidate.signature))
        });
    if let Some(position) = next_position {
        output_fields.insert(position, field);
        return;
    }
    let previous_position = provider_fields[..provider_index]
        .iter()
        .rev()
        .find_map(|candidate| {
            output_fields
                .iter()
                .position(|existing| existing.signature.eq_ignore_ascii_case(&candidate.signature))
        });
    if let Some(position) = previous_position {
        output_fields.insert(position + 1, field);
    } else {
        output_fields.push(field);
    }
}

fn prepare_restore_cell(
    plan: &RestoreCellPlan,
    master_plan: &MasterPlan,
) -> Result<PreparedCell, StudioError> {
    let base = prepare_cell_base(
        &plan.winner,
        plan.winner_fields.clone(),
        master_plan,
    )?;
    let mut prepared = finalize_prepared_cell(
        base,
        CellAction::Restore,
        Vec::new(),
        Vec::new(),
        plan.restored_fields.clone(),
        plan.unavailable_fields.clone(),
        plan.required_present.clone(),
        plan.unavailable_signatures.clone(),
        plan.fields_before,
    )?;
    for pick in &plan.picks {
        let provider_plan = master_plan
            .source_plans
            .get(&pick.provider_name.to_ascii_lowercase())
            .ok_or_else(|| {
                StudioError::Invalid(format!(
                    "internal slot plan missing for restore provider '{}'",
                    pick.provider_name
                ))
            })?;
        let mut field = pick.field.clone();
        remap_cell_fields(
            std::slice::from_mut(&mut field),
            &provider_plan.changed,
            &plan.winner.key,
            &pick.provider_name,
        )?;
        insert_restored_field(
            &mut prepared.fields,
            field,
            &pick.provider_fields,
            pick.provider_index,
        );
    }
    let data_bytes = encoded_fields_len(&prepared.fields)?;
    let record_bytes = 24usize
        .checked_add(data_bytes)
        .ok_or_else(|| StudioError::Invalid("CELL record is too large".to_owned()))?;
    prepared.data_bytes = data_bytes;
    prepared.record_bytes = record_bytes;
    Ok(prepared)
}

// ---------------------------------------------------------------------------
// Nested group tree and plugin serialization
// ---------------------------------------------------------------------------

struct OutputRecord {
    signature: [u8; 4],
    raw_form_id: u32,
    flags: u32,
    timestamp: u16,
    version_control: u16,
    form_version: u16,
    unknown_header: u16,
    fields: Vec<Subrecord>,
}

struct GroupNode {
    label: [u8; 4],
    group_type: i32,
    tail: [u8; 8],
    children: Vec<GroupChild>,
}

enum GroupChild {
    Group(GroupNode),
    Record(OutputRecord),
}

fn insert_cell_children(
    children: &mut Vec<GroupChild>,
    path: &[RawGroupHeader],
    record: OutputRecord,
    cell_children: GroupNode,
) {
    if let Some((first, rest)) = path.split_first() {
        let existing = children.iter().position(|child| match child {
            GroupChild::Group(group) => {
                group.group_type == first.group_type && group.label == first.label
            }
            GroupChild::Record(_) => false,
        });
        if let Some(position) = existing {
            if let GroupChild::Group(group) = &mut children[position] {
                insert_cell_children(&mut group.children, rest, record, cell_children);
            }
        } else {
            let mut group = GroupNode {
                label: first.label,
                group_type: first.group_type,
                tail: first.tail,
                children: Vec::new(),
            };
            insert_cell_children(&mut group.children, rest, record, cell_children);
            children.push(GroupChild::Group(group));
        }
    } else {
        children.push(GroupChild::Record(record));
        children.push(GroupChild::Group(cell_children));
    }
}

fn build_group_tree(cells: &[PreparedCell]) -> Vec<GroupChild> {
    let mut roots = Vec::new();
    for cell in cells {
        let record = OutputRecord {
            signature: CELL_SIGNATURE,
            raw_form_id: cell.written_form_id,
            flags: cell.flags,
            timestamp: cell.timestamp,
            version_control: cell.version_control,
            form_version: cell.form_version,
            unknown_header: cell.unknown_header,
            fields: cell.fields.clone(),
        };
        let cell_children = GroupNode {
            label: cell.written_form_id.to_le_bytes(),
            group_type: 6,
            tail: cell.children_tail,
            children: Vec::new(),
        };
        insert_cell_children(&mut roots, &cell.path, record, cell_children);
    }
    roots
}

fn count_tree_nodes(children: &[GroupChild], groups: &mut usize, records: &mut usize) {
    for child in children {
        match child {
            GroupChild::Group(group) => {
                *groups += 1;
                count_tree_nodes(&group.children, groups, records);
            }
            GroupChild::Record(_) => *records += 1,
        }
    }
}

fn push_header_field(out: &mut Vec<u8>, signature: &[u8; 4], payload: &[u8]) -> Result<(), StudioError> {
    let len = u16::try_from(payload.len())
        .map_err(|_| StudioError::Invalid("TES4 header field is too large".to_owned()))?;
    out.extend_from_slice(signature);
    out.extend_from_slice(&len.to_le_bytes());
    out.extend_from_slice(payload);
    Ok(())
}

fn push_record_field(out: &mut Vec<u8>, signature: &[u8; 4], data: &[u8]) -> Result<(), StudioError> {
    if *signature == XXXX_SIGNATURE {
        return Err(StudioError::Invalid(
            "'XXXX' is reserved for large subrecord overflow".to_owned(),
        ));
    }
    if data.len() > u16::MAX as usize {
        let real_size = u32::try_from(data.len())
            .map_err(|_| StudioError::Invalid("subrecord exceeds 32-bit size".to_owned()))?;
        out.extend_from_slice(b"XXXX");
        out.extend_from_slice(&4u16.to_le_bytes());
        out.extend_from_slice(&real_size.to_le_bytes());
        out.extend_from_slice(signature);
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(data);
    } else {
        out.extend_from_slice(signature);
        out.extend_from_slice(&(data.len() as u16).to_le_bytes());
        out.extend_from_slice(data);
    }
    Ok(())
}

fn write_output_record(out: &mut Vec<u8>, record: &OutputRecord) -> Result<(), StudioError> {
    let mut body = Vec::new();
    for field in &record.fields {
        push_record_field(&mut body, &field.signature, &field.data)?;
    }
    let data_size = u32::try_from(body.len())
        .map_err(|_| StudioError::Invalid("CELL record data exceeds 32-bit size".to_owned()))?;
    out.extend_from_slice(&record.signature);
    out.extend_from_slice(&data_size.to_le_bytes());
    out.extend_from_slice(&record.flags.to_le_bytes());
    out.extend_from_slice(&record.raw_form_id.to_le_bytes());
    out.extend_from_slice(&record.timestamp.to_le_bytes());
    out.extend_from_slice(&record.version_control.to_le_bytes());
    out.extend_from_slice(&record.form_version.to_le_bytes());
    out.extend_from_slice(&record.unknown_header.to_le_bytes());
    out.extend_from_slice(&body);
    Ok(())
}

fn write_output_child(out: &mut Vec<u8>, child: &GroupChild) -> Result<(), StudioError> {
    match child {
        GroupChild::Group(group) => write_output_group(out, group),
        GroupChild::Record(record) => write_output_record(out, record),
    }
}

fn write_output_group(out: &mut Vec<u8>, group: &GroupNode) -> Result<(), StudioError> {
    let start = out.len();
    out.extend_from_slice(b"GRUP");
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&group.label);
    out.extend_from_slice(&group.group_type.to_le_bytes());
    out.extend_from_slice(&group.tail);
    for child in &group.children {
        write_output_child(out, child)?;
    }
    let size = u32::try_from(out.len() - start)
        .map_err(|_| StudioError::Invalid("GRUP group exceeds 32-bit size".to_owned()))?;
    out[start + 4..start + 8].copy_from_slice(&size.to_le_bytes());
    Ok(())
}

fn encode_plugin(
    masters: &[String],
    roots: &[GroupChild],
    author: Option<&str>,
) -> Result<Vec<u8>, StudioError> {
    let mut groups = 0usize;
    let mut records = 0usize;
    count_tree_nodes(roots, &mut groups, &mut records);
    let record_count = u32::try_from(groups.saturating_add(records))
        .map_err(|_| StudioError::Invalid("plugin has too many group/record entries".to_owned()))?;

    let mut header_body = Vec::new();
    let mut hedr = [0u8; 12];
    hedr[0..4].copy_from_slice(&1.0f32.to_le_bytes());
    hedr[4..8].copy_from_slice(&record_count.to_le_bytes());
    hedr[8..12].copy_from_slice(&1u32.to_le_bytes());
    push_header_field(&mut header_body, b"HEDR", &hedr)?;
    if let Some(author) = author.map(str::trim).filter(|author| !author.is_empty()) {
        if author.contains('\0') {
            return Err(StudioError::Invalid(
                "author contains an interior NUL character".to_owned(),
            ));
        }
        let mut payload = encode_win1252(author).map_err(|ch| {
            StudioError::Invalid(format!(
                "author contains character '{ch}' that is not Windows-1252 encodable"
            ))
        })?;
        payload.push(0);
        push_header_field(&mut header_body, b"CNAM", &payload)?;
    }
    for master in masters {
        if master.contains('\0') {
            return Err(StudioError::Invalid(format!(
                "master name '{master}' contains an interior NUL character"
            )));
        }
        let mut payload = encode_win1252(master).map_err(|ch| {
            StudioError::Invalid(format!(
                "master name '{master}' contains character '{ch}' that is not Windows-1252 encodable"
            ))
        })?;
        payload.push(0);
        push_header_field(&mut header_body, b"MAST", &payload)?;
        push_header_field(&mut header_body, b"DATA", &0u64.to_le_bytes())?;
    }

    let header_size = u32::try_from(header_body.len())
        .map_err(|_| StudioError::Invalid("TES4 header body is too large".to_owned()))?;
    let mut out = Vec::with_capacity(24 + header_body.len());
    out.extend_from_slice(b"TES4");
    out.extend_from_slice(&header_size.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&131u16.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&header_body);
    for child in roots {
        write_output_child(&mut out, child)?;
    }
    Ok(out)
}

// ---------------------------------------------------------------------------
// Atomic write and validation through the existing ModSmith plugin readers
// ---------------------------------------------------------------------------

fn validate_written_plugin(
    path: &Path,
    masters: &[String],
    expected: &[PreparedCell],
) -> Result<(), StudioError> {
    let info = crate::plugin::inspect_plugin(path)?;
    if info.is_master || info.is_light {
        return Err(StudioError::Invalid(
            "written override plugin unexpectedly has master/light flags".to_owned(),
        ));
    }
    if info.masters != masters {
        return Err(StudioError::Invalid(format!(
            "written override plugin masters mismatch (expected {:?}, got {:?})",
            masters, info.masters
        )));
    }
    if info.total_records != expected.len()
        || info.record_signatures.len() != 1
        || info.record_signatures.get("CELL").copied() != Some(expected.len())
    {
        return Err(StudioError::Invalid(format!(
            "written override plugin record index mismatch (records {:?}, expected {} CELL)",
            info.record_signatures,
            expected.len()
        )));
    }
    let header =
        records::read_plugin_header(path).map_err(|error| StudioError::Invalid(error.to_string()))?;
    if header.masters != masters {
        return Err(StudioError::Invalid(format!(
            "written override plugin header masters mismatch (expected {:?}, got {:?})",
            masters, header.masters
        )));
    }
    let written = records::read_plugin_records(path)
        .map_err(|error| StudioError::Invalid(format!("written plugin could not be parsed: {error}")))?;
    if written.len() != expected.len() {
        return Err(StudioError::Invalid(format!(
            "written override plugin has {} record(s), expected {}",
            written.len(),
            expected.len()
        )));
    }
    let mut by_form_id: HashMap<u32, &records::RawRecord> = HashMap::new();
    for (_, record) in &written {
        if record.signature != "CELL" {
            return Err(StudioError::Invalid(format!(
                "written override plugin contains unexpected {} record",
                record.signature
            )));
        }
        if record.compressed {
            return Err(StudioError::Invalid(
                "written CELL record is unexpectedly still compressed".to_owned(),
            ));
        }
        if by_form_id.insert(record.raw_form_id, record).is_some() {
            return Err(StudioError::Invalid(format!(
                "written override plugin contains duplicate FormID {:08X}",
                record.raw_form_id
            )));
        }
    }
    for cell in expected {
        let record = by_form_id.get(&cell.written_form_id).ok_or_else(|| {
            StudioError::Invalid(format!(
                "written CELL {:08X} for '{}' was not found by the plugin reader",
                cell.written_form_id, cell.key
            ))
        })?;
        if record.flags != cell.flags || record.form_version != cell.form_version {
            return Err(StudioError::Invalid(format!(
                "written CELL {:08X} flags/form version mismatch",
                cell.written_form_id
            )));
        }
        let high = (record.raw_form_id >> 24) as usize;
        if high >= masters.len() {
            return Err(StudioError::Invalid(format!(
                "written CELL {:08X} uses own/out-of-range master slot {}",
                record.raw_form_id, high
            )));
        }
        let key = format!("{}:{:06X}", masters[high], record.raw_form_id & 0x00FF_FFFF);
        if !key.eq_ignore_ascii_case(&cell.key) {
            return Err(StudioError::Invalid(format!(
                "written CELL {:08X} resolves to {key}, expected {}",
                record.raw_form_id, cell.key
            )));
        }
        if record.fields.len() != cell.fields.len() {
            return Err(StudioError::Invalid(format!(
                "written CELL '{}' has {} subrecord(s), expected {}",
                cell.key,
                record.fields.len(),
                cell.fields.len()
            )));
        }
        for (got, want) in record.fields.iter().zip(&cell.fields) {
            if got.signature.as_bytes() != want.signature
                || got.data != want.data
            {
                return Err(StudioError::Invalid(format!(
                    "written CELL '{}' field '{}' does not match the expected output",
                    cell.key,
                    signature_text(&want.signature)
                )));
            }
        }
        for signature in &cell.required_present {
            if !record
                .fields
                .iter()
                .any(|field| field.signature.as_bytes().eq_ignore_ascii_case(signature))
            {
                return Err(StudioError::Invalid(format!(
                    "written CELL '{}' is missing required restored/present subrecord '{}'",
                    cell.key,
                    signature_text(signature)
                )));
            }
        }
        for signature in &cell.required_absent {
            if record
                .fields
                .iter()
                .any(|field| field.signature.as_bytes().eq_ignore_ascii_case(signature))
            {
                return Err(StudioError::Invalid(format!(
                    "written CELL '{}' still contains forbidden/absent subrecord '{}'",
                    cell.key,
                    signature_text(signature)
                )));
            }
        }
    }
    Ok(())
}

fn write_plugin_atomic(
    out_path: &Path,
    bytes: &[u8],
    masters: &[String],
    expected: &[PreparedCell],
) -> Result<(), StudioError> {
    if let Some(parent) = out_path.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent)?;
    }
    let file_name = out_path.file_name().ok_or_else(|| {
        StudioError::Invalid(format!(
            "output plugin path '{}' has no filename",
            out_path.display()
        ))
    })?;
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or(0);
    let mut temp_name = OsString::from(".");
    temp_name.push(file_name);
    temp_name.push(format!(".tmp-{}-{stamp}", std::process::id()));
    let temp_path = out_path.with_file_name(temp_name);
    if let Err(error) = std::fs::write(&temp_path, bytes) {
        let _ = std::fs::remove_file(&temp_path);
        return Err(error.into());
    }
    if let Err(error) = validate_written_plugin(&temp_path, masters, expected) {
        let _ = std::fs::remove_file(&temp_path);
        return Err(error);
    }
    if let Err(error) = std::fs::rename(&temp_path, out_path) {
        let _ = std::fs::remove_file(&temp_path);
        return Err(error.into());
    }
    Ok(())
}

fn finish_and_write_plugin(
    out_path: &Path,
    prepared: &[PreparedCell],
    masters: &[String],
    author: Option<&str>,
    warnings: Vec<String>,
) -> Result<CellOverrideReport, StudioError> {
    if let Some(file_name) = out_path.file_name().and_then(|name| name.to_str())
        && masters
            .iter()
            .any(|master| master.eq_ignore_ascii_case(file_name))
    {
        return Err(StudioError::Invalid(format!(
            "output plugin '{}' cannot be listed as its own master; choose another output filename",
            file_name
        )));
    }
    let roots = build_group_tree(prepared);
    let bytes = encode_plugin(masters, &roots, author)?;
    write_plugin_atomic(out_path, &bytes, masters, prepared)?;
    let cells_report = prepared
        .iter()
        .map(|cell| CellOverrideCellReport {
            key: cell.key.clone(),
            query: cell.query.clone(),
            source_plugin: cell.source_plugin.clone(),
            source_order: cell.source_order,
            source_offset: cell.source_offset,
            written_form_id: cell.written_form_id,
            deleted_fields: cell.deleted_fields.clone(),
            absent_fields: cell.absent_fields.clone(),
            action: match cell.action {
                CellAction::Strip => "strip".to_owned(),
                CellAction::Restore => "restore".to_owned(),
            },
            restored_fields: cell.restored_fields.clone(),
            unavailable_fields: cell.unavailable_fields.clone(),
            fields_before: cell.fields_before,
            fields_after: cell.fields.len(),
            bytes: cell.record_bytes,
            data_bytes: cell.data_bytes,
            original_data_bytes: cell.original_data_bytes,
        })
        .collect::<Vec<_>>();
    let total_fields_deleted = cells_report
        .iter()
        .map(|cell| cell.deleted_fields.len())
        .sum();
    let total_fields_restored = cells_report
        .iter()
        .map(|cell| cell.restored_fields.len())
        .sum();
    Ok(CellOverrideReport {
        path: out_path.display().to_string(),
        bytes: bytes.len(),
        masters: masters.to_vec(),
        total_cells: cells_report.len(),
        total_fields_deleted,
        total_fields_restored,
        cells: cells_report,
        warnings,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    type TestField = ([u8; 4], Vec<u8>);

    fn sub(signature: &[u8; 4], payload: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        if payload.len() > u16::MAX as usize {
            out.extend_from_slice(b"XXXX");
            out.extend_from_slice(&4u16.to_le_bytes());
            out.extend_from_slice(&u32::try_from(payload.len()).unwrap().to_le_bytes());
            out.extend_from_slice(signature);
            out.extend_from_slice(&0u16.to_le_bytes());
        } else {
            out.extend_from_slice(signature);
            out.extend_from_slice(&(payload.len() as u16).to_le_bytes());
        }
        out.extend_from_slice(payload);
        out
    }

    fn zstr(value: &str) -> Vec<u8> {
        let mut out = value.as_bytes().to_vec();
        out.push(0);
        out
    }

    fn raw_record(
        signature: &[u8; 4],
        form_id: u32,
        flags: u32,
        fields: &[TestField],
        compress: bool,
        header_tail: [u16; 4],
    ) -> Vec<u8> {
        let mut body = Vec::new();
        for (signature, payload) in fields {
            body.extend_from_slice(&sub(signature, payload));
        }
        let mut stored = body.clone();
        let mut flags = flags;
        if compress {
            flags |= FLAG_COMPRESSED;
            let mut encoder =
                flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
            encoder.write_all(&body).unwrap();
            let compressed = encoder.finish().unwrap();
            stored = u32::try_from(body.len()).unwrap().to_le_bytes().to_vec();
            stored.extend_from_slice(&compressed);
        }
        let mut out = Vec::new();
        out.extend_from_slice(signature);
        out.extend_from_slice(&(stored.len() as u32).to_le_bytes());
        out.extend_from_slice(&flags.to_le_bytes());
        out.extend_from_slice(&form_id.to_le_bytes());
        for part in header_tail {
            out.extend_from_slice(&part.to_le_bytes());
        }
        out.extend_from_slice(&stored);
        out
    }

    fn record(signature: &[u8; 4], form_id: u32, fields: &[TestField]) -> Vec<u8> {
        raw_record(signature, form_id, 0, fields, false, [0, 0, 131, 0])
    }

    fn grup(label: [u8; 4], group_type: i32, tail: [u8; 8], children: &[Vec<u8>]) -> Vec<u8> {
        let mut content = Vec::new();
        for child in children {
            content.extend_from_slice(child);
        }
        let mut out = Vec::new();
        out.extend_from_slice(b"GRUP");
        out.extend_from_slice(&((24 + content.len()) as u32).to_le_bytes());
        out.extend_from_slice(&label);
        out.extend_from_slice(&group_type.to_le_bytes());
        out.extend_from_slice(&tail);
        out.extend_from_slice(&content);
        out
    }

    fn plugin_bytes(
        masters: &[&str],
        flags: u32,
        groups: &[Vec<u8>],
        record_count: u32,
    ) -> Vec<u8> {
        let mut body = Vec::new();
        let mut hedr = [0u8; 12];
        hedr[0..4].copy_from_slice(&1.0f32.to_le_bytes());
        hedr[4..8].copy_from_slice(&record_count.to_le_bytes());
        hedr[8..12].copy_from_slice(&1u32.to_le_bytes());
        body.extend_from_slice(&sub(b"HEDR", &hedr));
        for master in masters {
            body.extend_from_slice(&sub(b"MAST", &zstr(master)));
            body.extend_from_slice(&sub(b"DATA", &[0u8; 8]));
        }
        let mut out = Vec::new();
        out.extend_from_slice(b"TES4");
        out.extend_from_slice(&(body.len() as u32).to_le_bytes());
        out.extend_from_slice(&flags.to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&131u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&body);
        for group in groups {
            out.extend_from_slice(group);
        }
        out
    }

    fn source_plugin(masters: &[&str], groups: &[Vec<u8>]) -> Vec<u8> {
        plugin_bytes(masters, if masters.is_empty() { 0x81 } else { 0 }, groups, 0)
    }

    fn write_source(dir: &Path, name: &str, bytes: &[u8]) -> CellSource {
        let path = dir.join(name);
        std::fs::write(&path, bytes).unwrap();
        CellSource {
            name: name.to_owned(),
            path,
            order: 0,
        }
    }

    type TestPath = Vec<(i32, [u8; 4])>;
    type TestCellEntry = (u32, TestPath);
    type TestRecordEntry = ([u8; 4], u32, u32, [u16; 4], usize);

    #[derive(Default)]
    struct ScanResult {
        groups: Vec<(i32, [u8; 4], [u8; 8], usize)>,
        cells: Vec<TestCellEntry>,
        records: Vec<TestRecordEntry>,
    }

    fn scan_structure(bytes: &[u8]) -> ScanResult {
        let header = parse_plugin_header_bytes(bytes).unwrap();
        let mut result = ScanResult::default();
        fn walk(
            bytes: &[u8],
            start: usize,
            end: usize,
            path: &mut Vec<(i32, [u8; 4])>,
            result: &mut ScanResult,
        ) {
            let mut offset = start;
            while offset + 4 <= end {
                let signature = array4_at(bytes, offset).unwrap();
                if signature == *b"GRUP" {
                    let size = u32_at(bytes, offset + 4).unwrap() as usize;
                    assert!(size >= 24 && offset + size <= end, "invalid GRUP size");
                    let label = array4_at(bytes, offset + 8).unwrap();
                    let kind = u32_at(bytes, offset + 12).unwrap() as i32;
                    let tail = array8_at(bytes, offset + 16).unwrap();
                    result.groups.push((kind, label, tail, size));
                    path.push((kind, label));
                    walk(bytes, offset + 24, offset + size, path, result);
                    path.pop();
                    offset += size;
                } else {
                    let data_size = u32_at(bytes, offset + 4).unwrap() as usize;
                    let flags = u32_at(bytes, offset + 8).unwrap();
                    let form_id = u32_at(bytes, offset + 12).unwrap();
                    let tail = [
                        u16_at(bytes, offset + 16).unwrap(),
                        u16_at(bytes, offset + 18).unwrap(),
                        u16_at(bytes, offset + 20).unwrap(),
                        u16_at(bytes, offset + 22).unwrap(),
                    ];
                    let end_offset = offset + 24 + data_size;
                    assert!(end_offset <= end, "record overruns group");
                    result
                        .records
                        .push((signature, form_id, flags, tail, data_size));
                    if signature == *b"CELL" {
                        result.cells.push((form_id, path.clone()));
                    }
                    offset = end_offset;
                }
            }
        }
        let mut path = Vec::new();
        walk(
            bytes,
            header.data_end,
            bytes.len(),
            &mut path,
            &mut result,
        );
        result
    }

    fn header_record_count(bytes: &[u8]) -> u32 {
        let data_size = u32_at(bytes, 4).unwrap() as usize;
        let fields = parse_subrecords(&bytes[24..24 + data_size]).unwrap();
        let hedr = fields
            .iter()
            .find(|field| field.signature == *b"HEDR")
            .unwrap();
        u32_at(&hedr.data, 4).unwrap()
    }

    fn group_label_u32(value: u32) -> [u8; 4] {
        value.to_le_bytes()
    }

    #[test]
    fn writes_nested_compressed_cell_override_and_deletes_fields() {
        let dir = tempfile::tempdir().unwrap();
        let source_visi = vec![0x24, 0x1f];
        let source_xcll = vec![1u8; 16];
        let source_rvis = 0x0000_DDC1u32.to_le_bytes().to_vec();
        let source_xpri = vec![0xCDu8; 70_000];
        let source_xcri = vec![9u8; 24];
        let source_xclr = vec![0xABu8; 70_000];

        let base_fields: Vec<TestField> = vec![
            (*b"EDID", zstr("BaseGluttony")),
            (*b"VISI", source_visi.clone()),
        ];
        let base_cell = record(b"CELL", 0x0000_DDA0, &base_fields);
        let refr = record(
            b"REFR",
            0x0001_0001,
            &[
                (*b"NAME", 0x0000_1000u32.to_le_bytes().to_vec()),
                (*b"DATA", vec![0u8; 24]),
            ],
        );
        let base_children = grup(
            group_label_u32(0x0000_DDA0),
            6,
            [0; 8],
            &[grup(
                group_label_u32(0x0000_DDA0),
                9,
                [0; 8],
                &[refr],
            )],
        );
        let base_plugin = source_plugin(
            &[],
            &[grup(
                b"WRLD".to_owned(),
                0,
                [0; 8],
                &[grup(
                    group_label_u32(0x3c),
                    1,
                    [0; 8],
                    &[grup(
                        group_label_u32(0xffff_0000),
                        4,
                        [0; 8],
                        &[grup(
                            group_label_u32(0xfffd_0002),
                            5,
                            [0; 8],
                            &[base_cell, base_children],
                        )],
                    )],
                )],
            )],
        );
        let base = write_source(dir.path(), "Fallout4.esm", &base_plugin);

        let win_fields: Vec<TestField> = vec![
            (*b"EDID", zstr("RedRocketExt02")),
            (*b"FULL", zstr("Red Rocket")),
            (*b"XCLL", source_xcll.clone()),
            (*b"VISI", source_visi.clone()),
            (*b"RVIS", source_rvis.clone()),
            (*b"PCMB", source_visi.clone()),
            (*b"XPRI", source_xpri.clone()),
            (*b"XCRI", source_xcri.clone()),
            (*b"XCLR", source_xclr.clone()),
        ];
        let header_tail = [0x1234u16, 0x0056, 131, 0x0007];
        let win_cell = raw_record(
            b"CELL",
            0x0000_DDA0,
            0x0000_0800,
            &win_fields,
            true,
            header_tail,
        );
        let children_tail = [0xbf, 0x20, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00];
        let win_children = grup(group_label_u32(0x0000_DDA0), 6, children_tail, &[]);
        let patch_plugin = source_plugin(
            &["Fallout4.esm"],
            &[grup(
                b"WRLD".to_owned(),
                0,
                [0; 8],
                &[grup(
                    group_label_u32(0x3c),
                    1,
                    [0x11; 8],
                    &[grup(
                        group_label_u32(0xffff_0000),
                        4,
                        [0x22; 8],
                        &[grup(
                            group_label_u32(0xfffd_0002),
                            5,
                            [0x33; 8],
                            &[win_cell, win_children],
                        )],
                    )],
                )],
            )],
        );
        let mut patch = write_source(dir.path(), "Patch.esp", &patch_plugin);
        patch.order = 1;

        let out = dir.path().join("nested/out/CellOverride.esp");
        let report = write_cell_field_override_plugin_from_sources(
            &[base, patch],
            &["Fallout4.esm:00DDA0".to_owned()],
            &[
                "VISI".to_owned(),
                "RVIS".to_owned(),
                "PCMB".to_owned(),
                "XPRI".to_owned(),
                "XCRI".to_owned(),
                "LTMP".to_owned(),
            ],
            &out,
            Some("ModSmith"),
        )
        .unwrap();

        assert_eq!(report.masters, vec!["Fallout4.esm"]);
        assert_eq!(report.total_cells, 1);
        assert_eq!(report.total_fields_deleted, 5);
        assert_eq!(report.bytes, std::fs::metadata(&out).unwrap().len() as usize);
        let cell = &report.cells[0];
        assert_eq!(cell.key, "Fallout4.esm:00DDA0");
        assert_eq!(cell.query, "Fallout4.esm:00DDA0");
        assert_eq!(cell.source_plugin, "Patch.esp");
        assert_eq!(cell.source_order, 1);
        assert_eq!(cell.written_form_id, 0x0000_DDA0);
        assert_eq!(
            cell.deleted_fields,
            vec!["VISI", "RVIS", "PCMB", "XPRI", "XCRI"]
        );
        assert_eq!(cell.absent_fields, vec!["LTMP"]);
        assert_eq!(cell.fields_before, 9);
        assert_eq!(cell.fields_after, 4);
        assert_eq!(cell.bytes, 24 + cell.data_bytes);
        assert_eq!(cell.bytes, 24 + 21 + 17 + 22 + (16 + 70_000));
        assert!(cell.original_data_bytes > cell.data_bytes);

        let bytes = std::fs::read(&out).unwrap();
        let info = crate::plugin::inspect_plugin(&out).unwrap();
        assert!(!info.is_master && !info.is_light);
        assert_eq!(info.masters, vec!["Fallout4.esm"]);
        assert_eq!(info.total_records, 1);
        assert_eq!(info.record_signatures.get("CELL"), Some(&1));
        let header = records::read_plugin_header(&out).unwrap();
        assert_eq!(header.masters, vec!["Fallout4.esm"]);
        assert_eq!((header.flags & 1, header.flags & 0x200), (0, 0));

        let written = records::read_plugin_records(&out).unwrap();
        assert_eq!(written.len(), 1);
        let raw = &written[0].1;
        assert_eq!(raw.signature, "CELL");
        assert_eq!(raw.raw_form_id, 0x0000_DDA0);
        assert!(!raw.compressed);
        assert_eq!(raw.flags, 0x0000_0800);
        assert_eq!(raw.form_version, 131);
        let kept: Vec<(&str, &[u8])> = raw
            .fields
            .iter()
            .map(|field| (field.signature.as_str(), field.data.as_slice()))
            .collect();
        assert_eq!(
            kept,
            vec![
                ("EDID", b"RedRocketExt02\0".as_slice()),
                ("FULL", b"Red Rocket\0".as_slice()),
                ("XCLL", source_xcll.as_slice()),
                ("XCLR", source_xclr.as_slice()),
            ]
        );
        for deleted in ["VISI", "RVIS", "PCMB", "XPRI", "XCRI"] {
            assert!(!raw.fields.iter().any(|field| field.signature == deleted));
        }

        let scan = scan_structure(&bytes);
        assert_eq!(scan.records.len(), 1);
        assert_eq!(scan.cells.len(), 1);
        assert_eq!(scan.cells[0].0, 0x0000_DDA0);
        let expected_path = vec![
            (0, *b"WRLD"),
            (1, group_label_u32(0x3c)),
            (4, group_label_u32(0xffff_0000)),
            (5, group_label_u32(0xfffd_0002)),
        ];
        assert_eq!(scan.cells[0].1, expected_path);
        let (_, _, _, _, data_size) = scan.records[0];
        assert_eq!(data_size, cell.data_bytes);
        assert_eq!(scan.records[0].3, header_tail);
        assert_eq!(scan.records[0].2, 0x0000_0800);
        for (kind, _, tail, _) in &scan.groups {
            match kind {
                1 => assert_eq!(*tail, [0x11; 8]),
                4 => assert_eq!(*tail, [0x22; 8]),
                5 => assert_eq!(*tail, [0x33; 8]),
                6 => assert_eq!(*tail, children_tail),
                _ => {}
            }
        }
        let cell_children: Vec<_> = scan
            .groups
            .iter()
            .filter(|(kind, label, _, _)| {
                *kind == 6 && *label == group_label_u32(0x0000_DDA0)
            })
            .collect();
        assert_eq!(cell_children.len(), 1);
        assert_eq!(cell_children[0].2, children_tail);
        assert_eq!(cell_children[0].3, 24);
        assert_eq!(
            header_record_count(&bytes) as usize,
            scan.groups.len() + scan.records.len()
        );
    }

    #[test]
    fn merges_multiple_cells_into_shared_groups_and_accepts_raw_formids() {
        let dir = tempfile::tempdir().unwrap();
        let ext = |low: u32, editor: &str| {
            record(
                b"CELL",
                low,
                &[
                    (*b"EDID", zstr(editor)),
                    (*b"VISI", vec![0x24, 0x1f]),
                    (*b"XCLL", vec![0u8; 16]),
                ],
            )
        };
        let cell_children = |low: u32| grup(group_label_u32(low), 6, [0; 8], &[]);
        let ext_group = grup(
            b"WRLD".to_owned(),
            0,
            [0; 8],
            &[grup(
                group_label_u32(0x3c),
                1,
                [0; 8],
                &[grup(
                    group_label_u32(0xffff_0000),
                    4,
                    [0; 8],
                    &[grup(
                        group_label_u32(0xfffd_0002),
                        5,
                        [0; 8],
                        &[
                            ext(0x0000_DDA0, "RedRocketExt02"),
                            cell_children(0x0000_DDA0),
                            ext(0x0000_DDA1, "RedRocketExt03"),
                            cell_children(0x0000_DDA1),
                        ],
                    )],
                )],
            )],
        );
        let interior_cell = record(
            b"CELL",
            0x0005_E62F,
            &[
                (*b"EDID", zstr("RedRocket01")),
                (*b"VISI", vec![0x24, 0x1f]),
                (*b"PCMB", vec![0x24, 0x1f]),
            ],
        );
        let interior_group = grup(
            b"CELL".to_owned(),
            0,
            [0; 8],
            &[grup(
                group_label_u32(7),
                2,
                [0; 8],
                &[grup(
                    group_label_u32(0),
                    3,
                    [0; 8],
                    &[interior_cell, cell_children(0x0005_E62F)],
                )],
            )],
        );
        let base_plugin = source_plugin(&[], &[ext_group, interior_group]);
        let base = write_source(dir.path(), "Fallout4.esm", &base_plugin);
        let out = dir.path().join("Merged.esp");
        let report = write_cell_field_override_plugin_from_sources(
            &[base],
            &[
                "Fallout4.esm:00DDA0".to_owned(),
                "0000DDA1".to_owned(),
                "05E62F".to_owned(),
            ],
            &["VISI".to_owned()],
            &out,
            None,
        )
        .unwrap();

        assert_eq!(report.masters, vec!["Fallout4.esm"]);
        assert_eq!(report.total_cells, 3);
        assert_eq!(report.total_fields_deleted, 3);
        assert_eq!(
            report
                .cells
                .iter()
                .map(|cell| cell.key.as_str())
                .collect::<Vec<_>>(),
            vec![
                "Fallout4.esm:00DDA0",
                "Fallout4.esm:00DDA1",
                "Fallout4.esm:05E62F"
            ]
        );
        assert!(report.cells.iter().all(|cell| cell.absent_fields.is_empty()));
        assert!(report.cells.iter().all(|cell| cell.fields_after == cell.fields_before - 1));

        let bytes = std::fs::read(&out).unwrap();
        let info = crate::plugin::inspect_plugin(&out).unwrap();
        assert_eq!(info.total_records, 3);
        assert_eq!(info.record_signatures.get("CELL"), Some(&3));
        let written = records::read_plugin_records(&out).unwrap();
        assert_eq!(written.len(), 3);
        for (_, raw) in &written {
            assert_eq!(raw.signature, "CELL");
            assert!(!raw.compressed);
            assert!(!raw.fields.iter().any(|field| field.signature == "VISI"));
        }
        let scan = scan_structure(&bytes);
        assert_eq!(scan.cells.len(), 3);
        assert_eq!(scan.cells[0].1, scan.cells[1].1);
        assert_eq!(scan.cells[0].1[1], (1, group_label_u32(0x3c)));
        assert_eq!(scan.cells[2].1[0], (0, *b"CELL"));
        assert_eq!(scan.cells[2].1[1].0, 2);
        assert_eq!(scan.cells[2].1[2].0, 3);
        let type1_count = scan.groups.iter().filter(|(kind, _, _, _)| *kind == 1).count();
        let type4_count = scan.groups.iter().filter(|(kind, _, _, _)| *kind == 4).count();
        let type5_count = scan.groups.iter().filter(|(kind, _, _, _)| *kind == 5).count();
        let type2_count = scan.groups.iter().filter(|(kind, _, _, _)| *kind == 2).count();
        let type3_count = scan.groups.iter().filter(|(kind, _, _, _)| *kind == 3).count();
        let type6_count = scan.groups.iter().filter(|(kind, _, _, _)| *kind == 6).count();
        assert_eq!(
            (type1_count, type4_count, type5_count, type2_count, type3_count, type6_count),
            (1, 1, 1, 1, 1, 3)
        );
        assert_eq!(
            header_record_count(&bytes) as usize,
            scan.groups.len() + scan.records.len()
        );
    }

    #[test]
    fn unions_masters_remaps_formids_and_group_labels_across_source_plugins() {
        let dir = tempfile::tempdir().unwrap();
        let base_plugin = source_plugin(
            &[],
            &[grup(
                b"STAT".to_owned(),
                0,
                [0; 8],
                &[record(
                    b"STAT",
                    0x0000_1000,
                    &[(*b"EDID", zstr("BaseForm"))],
                )],
            )],
        );
        let base = write_source(dir.path(), "Fallout4.esm", &base_plugin);
        let dlc_plugin = source_plugin(
            &["Fallout4.esm"],
            &[grup(
                b"STAT".to_owned(),
                0,
                [0; 8],
                &[record(
                    b"STAT",
                    0x0100_0900,
                    &[(*b"EDID", zstr("DlcForm"))],
                )],
            )],
        );
        let dlc = write_source(dir.path(), "DLCRobot.esm", &dlc_plugin);

        let mod_a_cell = record(
            b"CELL",
            0x0100_0800,
            &[
                (*b"EDID", zstr("ModACell")),
                (*b"RVIS", 0x0100_0801u32.to_le_bytes().to_vec()),
                (*b"XLCN", 0x0000_1000u32.to_le_bytes().to_vec()),
                (*b"VISI", vec![0x24, 0x1f]),
            ],
        );
        let mod_a_form = record(
            b"STAT",
            0x0100_0801,
            &[(*b"EDID", zstr("ModAForm"))],
        );
        let mod_a_plugin = source_plugin(
            &["Fallout4.esm"],
            &[
                grup(
                    b"WRLD".to_owned(),
                    0,
                    [0; 8],
                    &[grup(
                        group_label_u32(0x0100_003c),
                        1,
                        [0; 8],
                        &[grup(
                            group_label_u32(0),
                            4,
                            [0; 8],
                            &[grup(
                                group_label_u32(0),
                                5,
                                [0; 8],
                                &[mod_a_cell, grup(group_label_u32(0x0100_0800), 6, [0; 8], &[])],
                            )],
                        )],
                    )],
                ),
                grup(b"STAT".to_owned(), 0, [0; 8], &[mod_a_form]),
            ],
        );
        let mut mod_a = write_source(dir.path(), "ModA.esp", &mod_a_plugin);
        mod_a.order = 2;

        let mod_b_cell = record(
            b"CELL",
            0x0200_0800,
            &[
                (*b"EDID", zstr("ModBCell")),
                (*b"XLCN", 0x0200_0801u32.to_le_bytes().to_vec()),
                (*b"RVIS", 0x0100_0900u32.to_le_bytes().to_vec()),
                (*b"VISI", vec![0x24, 0x1f]),
            ],
        );
        let mod_b_form = record(
            b"STAT",
            0x0200_0801,
            &[(*b"EDID", zstr("ModBForm"))],
        );
        let mod_b_plugin = source_plugin(
            &["Fallout4.esm", "DLCRobot.esm"],
            &[
                grup(
                    b"WRLD".to_owned(),
                    0,
                    [0; 8],
                    &[grup(
                        group_label_u32(0x0000_003c),
                        1,
                        [0; 8],
                        &[grup(
                            group_label_u32(0),
                            4,
                            [0; 8],
                            &[grup(
                                group_label_u32(0),
                                5,
                                [0; 8],
                                &[mod_b_cell, grup(group_label_u32(0x0200_0800), 6, [0; 8], &[])],
                            )],
                        )],
                    )],
                ),
                grup(b"STAT".to_owned(), 0, [0; 8], &[mod_b_form]),
            ],
        );
        let mut mod_b = write_source(dir.path(), "ModB.esp", &mod_b_plugin);
        mod_b.order = 3;

        let out = dir.path().join("Union.esp");
        let report = write_cell_field_override_plugin_from_sources(
            &[base, dlc, mod_a, mod_b],
            &[
                "ModA.esp:000800".to_owned(),
                "ModB.esp:000800".to_owned(),
            ],
            &["VISI".to_owned()],
            &out,
            None,
        )
        .unwrap();

        assert_eq!(
            report.masters,
            vec!["Fallout4.esm", "DLCRobot.esm", "ModA.esp", "ModB.esp"]
        );
        assert_eq!(report.total_cells, 2);
        assert_eq!(report.total_fields_deleted, 2);
        assert_eq!(report.cells[0].key, "ModA.esp:000800");
        assert_eq!(report.cells[0].written_form_id, 0x0200_0800);
        assert_eq!(report.cells[1].key, "ModB.esp:000800");
        assert_eq!(report.cells[1].written_form_id, 0x0300_0800);
        assert_eq!(report.cells[0].deleted_fields, vec!["VISI"]);
        assert_eq!(report.cells[1].deleted_fields, vec!["VISI"]);

        let written = records::read_plugin_records(&out).unwrap();
        assert_eq!(written.len(), 2);
        let mod_a_record = written
            .iter()
            .find(|(_, raw)| raw.raw_form_id == 0x0200_0800)
            .unwrap();
        assert_eq!(mod_a_record.1.fields.len(), 3);
        assert_eq!(
            mod_a_record
                .1
                .fields
                .iter()
                .find(|field| field.signature == "RVIS")
                .unwrap()
                .data,
            0x0200_0801u32.to_le_bytes().to_vec()
        );
        assert_eq!(
            mod_a_record
                .1
                .fields
                .iter()
                .find(|field| field.signature == "XLCN")
                .unwrap()
                .data,
            0x0000_1000u32.to_le_bytes().to_vec()
        );
        let mod_b_record = written
            .iter()
            .find(|(_, raw)| raw.raw_form_id == 0x0300_0800)
            .unwrap();
        assert_eq!(mod_b_record.1.fields.len(), 3);
        assert_eq!(
            mod_b_record
                .1
                .fields
                .iter()
                .find(|field| field.signature == "XLCN")
                .unwrap()
                .data,
            0x0300_0801u32.to_le_bytes().to_vec()
        );
        assert_eq!(
            mod_b_record
                .1
                .fields
                .iter()
                .find(|field| field.signature == "RVIS")
                .unwrap()
                .data,
            0x0100_0900u32.to_le_bytes().to_vec()
        );

        let bytes = std::fs::read(&out).unwrap();
        let scan = scan_structure(&bytes);
        assert_eq!(scan.cells.len(), 2);
        let world_labels: Vec<[u8; 4]> = scan
            .groups
            .iter()
            .filter(|(kind, _, _, _)| *kind == 1)
            .map(|(_, label, _, _)| *label)
            .collect();
        assert!(world_labels.contains(&group_label_u32(0x0200_003c)));
        assert!(world_labels.contains(&group_label_u32(0x0000_003c)));
        let info = crate::plugin::inspect_plugin(&out).unwrap();
        assert_eq!(info.total_records, 2);
        assert_eq!(info.masters.len(), 4);
    }

    #[test]
    fn refuses_unknown_formid_layout_in_remapped_cell_field() {
        let dir = tempfile::tempdir().unwrap();
        let base = write_source(dir.path(), "Fallout4.esm", &source_plugin(&[], &[]));
        let dlc = write_source(
            dir.path(),
            "DLCRobot.esm",
            &source_plugin(&["Fallout4.esm"], &[]),
        );
        let mod_c_cell = record(
            b"CELL",
            0x0100_0800,
            &[
                (*b"EDID", zstr("ModCCell")),
                (*b"ZZZZ", 0x0100_0801u32.to_le_bytes().to_vec()),
            ],
        );
        let mod_c_form = record(
            b"STAT",
            0x0100_0801,
            &[(*b"EDID", zstr("ModCForm"))],
        );
        let mod_c_plugin = source_plugin(
            &["Fallout4.esm"],
            &[
                grup(
                    b"CELL".to_owned(),
                    0,
                    [0; 8],
                    &[grup(
                        group_label_u32(0),
                        2,
                        [0; 8],
                        &[grup(
                            group_label_u32(0),
                            3,
                            [0; 8],
                            &[mod_c_cell, grup(group_label_u32(0x0100_0800), 6, [0; 8], &[])],
                        )],
                    )],
                ),
                grup(b"STAT".to_owned(), 0, [0; 8], &[mod_c_form]),
            ],
        );
        let mut mod_c = write_source(dir.path(), "ModC.esp", &mod_c_plugin);
        mod_c.order = 2;
        let other_cell = record(
            b"CELL",
            0x0200_0800,
            &[(*b"EDID", zstr("OtherCell"))],
        );
        let other_plugin = source_plugin(
            &["Fallout4.esm", "DLCRobot.esm"],
            &[grup(
                b"CELL".to_owned(),
                0,
                [0; 8],
                &[grup(
                    group_label_u32(0),
                    2,
                    [0; 8],
                    &[grup(
                        group_label_u32(0),
                        3,
                        [0; 8],
                        &[other_cell, grup(group_label_u32(0x0200_0800), 6, [0; 8], &[])],
                    )],
                )],
            )],
        );
        let mut other = write_source(dir.path(), "Other.esp", &other_plugin);
        other.order = 3;
        let out = dir.path().join("Rejected.esp");
        std::fs::write(&out, b"sentinel").unwrap();
        let error = write_cell_field_override_plugin_from_sources(
            &[base, dlc, mod_c, other],
            &[
                "ModC.esp:000800".to_owned(),
                "Other.esp:000800".to_owned(),
            ],
            &[],
            &out,
            None,
        )
        .unwrap_err();
        let message = error.to_string();
        assert!(
            message.contains("ZZZZ") && message.contains("old master slot 1"),
            "unexpected error: {message}"
        );
        assert_eq!(std::fs::read(&out).unwrap(), b"sentinel");
        let entries: Vec<_> = std::fs::read_dir(dir.path())
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        assert!(!entries.iter().any(|name| name.contains(".tmp-")));
    }

    #[test]
    fn unknown_cell_fails_without_creating_or_modifying_output() {
        let dir = tempfile::tempdir().unwrap();
        let cell = record(
            b"CELL",
            0x0000_E0D7,
            &[(*b"EDID", zstr("KnownCell"))],
        );
        let base_plugin = source_plugin(
            &[],
            &[grup(
                b"CELL".to_owned(),
                0,
                [0; 8],
                &[grup(
                    group_label_u32(0),
                    2,
                    [0; 8],
                    &[grup(
                        group_label_u32(0),
                        3,
                        [0; 8],
                        &[cell, grup(group_label_u32(0x0000_E0D7), 6, [0; 8], &[])],
                    )],
                )],
            )],
        );
        let base = write_source(dir.path(), "Fallout4.esm", &base_plugin);
        let missing_out = dir.path().join("new-parent").join("Missing.esp");
        let error = write_cell_field_override_plugin_from_sources(
            std::slice::from_ref(&base),
            &["Fallout4.esm:000001".to_owned()],
            &["VISI".to_owned()],
            &missing_out,
            None,
        )
        .unwrap_err();
        assert!(
            error.to_string().contains("not found in the active load order"),
            "unexpected error: {error}"
        );
        assert!(!missing_out.exists());
        assert!(!missing_out.parent().unwrap().exists());

        let existing_out = dir.path().join("Existing.esp");
        std::fs::write(&existing_out, b"old-bytes").unwrap();
        let error = write_cell_field_override_plugin_from_sources(
            std::slice::from_ref(&base),
            &["Fallout4.esm:000002".to_owned()],
            &[],
            &existing_out,
            None,
        )
        .unwrap_err();
        assert!(error.to_string().contains("not found"));
        assert_eq!(std::fs::read(&existing_out).unwrap(), b"old-bytes");

        let error = write_cell_field_override_plugin_from_sources(
            &[base],
            &["Fallout4.esm:00E0D7".to_owned()],
            &["VIS".to_owned()],
            &existing_out,
            None,
        )
        .unwrap_err();
        assert!(error.to_string().contains("exactly 4 printable ASCII"));
        assert_eq!(std::fs::read(&existing_out).unwrap(), b"old-bytes");
    }

    fn xcri_payload(mesh_hash: u32, ref_form_id: u32) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(&1u32.to_le_bytes());
        out.extend_from_slice(&2u32.to_le_bytes());
        out.extend_from_slice(&mesh_hash.to_le_bytes());
        out.extend_from_slice(&ref_form_id.to_le_bytes());
        out.extend_from_slice(&mesh_hash.to_le_bytes());
        out
    }

    #[test]
    fn restore_patch_restores_precombines_preserves_lighting_and_strips_target() {
        let dir = tempfile::tempdir().unwrap();
        let base_xcll = vec![0x55u8; 16];
        let base_xclc = vec![1u8, 0, 0, 0, 2, 0, 0, 0, 0, 0, 0, 0];
        let lighting_xclc = vec![9u8, 0, 0, 0, 8, 0, 0, 0, 7, 0, 0, 0];
        let base_xclr = vec![0x11u8; 8];
        let base_a_xpri = vec![0xCDu8; 70_000];
        let base_c_xpri = 0x0001_0001u32.to_le_bytes().to_vec();
        let base_a_xcri = xcri_payload(0xAABB_CCDD, 0x0001_0001);
        let base_c_xcri = xcri_payload(0x1122_3344, 0x0001_0002);
        let visi = vec![0x24, 0x1f];
        let pcmb = vec![0x24, 0x1f];
        let a_rvis = 0x0000_DAA7u32.to_le_bytes().to_vec();
        let b_rvis = 0x0000_DAA8u32.to_le_bytes().to_vec();
        let c_rvis = 0x0000_DD61u32.to_le_bytes().to_vec();
        let mid_rvis = 0x0000_DDC1u32.to_le_bytes().to_vec();

        let full_cell = |id: u32, editor: &str, full: &str, rvis: &[u8], xpri: &[u8], xcri: &[u8]| {
            record(
                b"CELL",
                id,
                &[
                    (*b"EDID", zstr(editor)),
                    (*b"FULL", zstr(full)),
                    (*b"XCLL", base_xcll.clone()),
                    (*b"VISI", visi.clone()),
                    (*b"RVIS", rvis.to_vec()),
                    (*b"PCMB", pcmb.clone()),
                    (*b"XCLC", base_xclc.clone()),
                    (*b"XPRI", xpri.to_vec()),
                    (*b"XCRI", xcri.to_vec()),
                    (*b"XCLR", base_xclr.clone()),
                ],
            )
        };
        let cell_a = full_cell(0x0000_DDA0, "CellA", "Settlement A", &a_rvis, &base_a_xpri, &base_a_xcri);
        let cell_b = full_cell(0x0000_DDA1, "CellB", "Settlement B", &b_rvis, &base_c_xpri, &base_c_xcri);
        let cell_c = full_cell(0x0000_DDA2, "CellC", "Settlement C", &c_rvis, &base_c_xpri, &base_c_xcri);
        let base_groups = [grup(
            b"WRLD".to_owned(),
            0,
            [0; 8],
            &[grup(
                group_label_u32(0x3c),
                1,
                [0; 8],
                &[grup(
                    group_label_u32(0xffff_0000),
                    4,
                    [0; 8],
                    &[grup(
                        group_label_u32(0xfffd_0002),
                        5,
                        [0; 8],
                        &[
                            cell_a,
                            grup(group_label_u32(0x0000_DDA0), 6, [0; 8], &[]),
                            cell_b,
                            grup(group_label_u32(0x0000_DDA1), 6, [0; 8], &[]),
                            cell_c,
                            grup(group_label_u32(0x0000_DDA2), 6, [0; 8], &[]),
                        ],
                    )],
                )],
            )],
        )];
        let base = write_source(dir.path(), "Fallout4.esm", &source_plugin(&[], &base_groups));

        let stripped_cell = |id: u32, editor: &str, full: &str| {
            record(
                b"CELL",
                id,
                &[
                    (*b"EDID", zstr(editor)),
                    (*b"FULL", zstr(full)),
                    (*b"XCLL", base_xcll.clone()),
                    (*b"XCLC", base_xclc.clone()),
                    (*b"XCLR", base_xclr.clone()),
                ],
            )
        };
        let scrap_groups = [grup(
            b"WRLD".to_owned(),
            0,
            [0; 8],
            &[grup(
                group_label_u32(0x3c),
                1,
                [0; 8],
                &[grup(
                    group_label_u32(0xffff_0000),
                    4,
                    [0; 8],
                    &[grup(
                        group_label_u32(0xfffd_0002),
                        5,
                        [0; 8],
                        &[
                            stripped_cell(0x0000_DDA0, "CellA", "Settlement A"),
                            grup(group_label_u32(0x0000_DDA0), 6, [0; 8], &[]),
                            stripped_cell(0x0000_DDA2, "CellC", "Settlement C"),
                            grup(group_label_u32(0x0000_DDA2), 6, [0; 8], &[]),
                        ],
                    )],
                )],
            )],
        )];
        let mut scrap = write_source(
            dir.path(),
            "ScrapEverything.esp",
            &source_plugin(&["Fallout4.esm"], &scrap_groups),
        );
        scrap.order = 1;

        let mid_cell = record(
            b"CELL",
            0x0000_DDA0,
            &[
                (*b"EDID", zstr("CellA")),
                (*b"FULL", zstr("Settlement A")),
                (*b"XCLL", base_xcll.clone()),
                (*b"RVIS", mid_rvis.clone()),
                (*b"XCLC", base_xclc.clone()),
                (*b"XCLR", base_xclr.clone()),
            ],
        );
        let mid_groups = [grup(
            b"WRLD".to_owned(),
            0,
            [0; 8],
            &[grup(
                group_label_u32(0x3c),
                1,
                [0; 8],
                &[grup(
                    group_label_u32(0xffff_0000),
                    4,
                    [0; 8],
                    &[grup(
                        group_label_u32(0xfffd_0002),
                        5,
                        [0; 8],
                        &[mid_cell, grup(group_label_u32(0x0000_DDA0), 6, [0; 8], &[])],
                    )],
                )],
            )],
        )];
        let mut mid = write_source(
            dir.path(),
            "Mid.esp",
            &source_plugin(&["Fallout4.esm"], &mid_groups),
        );
        mid.order = 2;

        let lighting_cell = raw_record(
            b"CELL",
            0x0000_DDA0,
            0,
            &[
                (*b"EDID", zstr("CellA")),
                (*b"FULL", zstr("Settlement A")),
                (*b"XCLL", base_xcll.clone()),
                (*b"XCLC", lighting_xclc.clone()),
                (*b"XCLR", base_xclr.clone()),
            ],
            true,
            [0x2222, 0x0011, 131, 0x0003],
        );
        let lighting_groups = [grup(
            b"WRLD".to_owned(),
            0,
            [0; 8],
            &[grup(
                group_label_u32(0x3c),
                1,
                [0; 8],
                &[grup(
                    group_label_u32(0xffff_0000),
                    4,
                    [0; 8],
                    &[grup(
                        group_label_u32(0xfffd_0002),
                        5,
                        [0; 8],
                        &[lighting_cell, grup(group_label_u32(0x0000_DDA0), 6, [0; 8], &[])],
                    )],
                )],
            )],
        )];
        let mut lighting = write_source(
            dir.path(),
            "Lighting.esp",
            &source_plugin(&["Fallout4.esm"], &lighting_groups),
        );
        lighting.order = 3;

        let out = dir.path().join("RestorePatch.esp");
        let report = write_cell_field_restore_patch_plugin_from_sources(
            &[base, scrap, mid, lighting],
            &["Fallout4.esm:00DDA1".to_owned()],
            &[
                "Fallout4.esm:00DDA0".to_owned(),
                "Fallout4.esm:00DDA2".to_owned(),
            ],
            &[
                "VISI".to_owned(),
                "RVIS".to_owned(),
                "PCMB".to_owned(),
                "XPRI".to_owned(),
                "XCRI".to_owned(),
            ],
            &[
                "VISI".to_owned(),
                "RVIS".to_owned(),
                "PCMB".to_owned(),
                "XPRI".to_owned(),
                "XCRI".to_owned(),
                "XCLC".to_owned(),
                "ZZZZ".to_owned(),
            ],
            &out,
            Some("ModSmith"),
        )
        .unwrap();

        assert_eq!(report.masters, vec!["Fallout4.esm"]);
        assert_eq!(report.total_cells, 3);
        assert_eq!(report.total_fields_deleted, 5);
        assert_eq!(report.total_fields_restored, 10);
        assert_eq!(
            report
                .cells
                .iter()
                .map(|cell| (cell.key.as_str(), cell.action.as_str()))
                .collect::<Vec<_>>(),
            vec![
                ("Fallout4.esm:00DDA1", "strip"),
                ("Fallout4.esm:00DDA0", "restore"),
                ("Fallout4.esm:00DDA2", "restore"),
            ]
        );
        let strip_report = &report.cells[0];
        assert_eq!(strip_report.deleted_fields, vec!["VISI", "RVIS", "PCMB", "XPRI", "XCRI"]);
        assert!(strip_report.absent_fields.is_empty());
        assert_eq!((strip_report.fields_before, strip_report.fields_after), (10, 5));
        for restore_report in &report.cells[1..] {
            assert!(restore_report.deleted_fields.is_empty());
            assert_eq!(
                restore_report.restored_fields,
                vec!["VISI", "RVIS", "PCMB", "XPRI", "XCRI"]
            );
            assert_eq!(restore_report.unavailable_fields, vec!["ZZZZ"]);
            assert_eq!((restore_report.fields_before, restore_report.fields_after), (5, 10));
            assert_eq!(restore_report.bytes, 24 + restore_report.data_bytes);
        }
        assert!(
            report
                .warnings
                .iter()
                .filter(|warning| warning.contains("ZZZZ"))
                .count()
                == 2
        );

        let written = records::read_plugin_records(&out).unwrap();
        assert_eq!(written.len(), 3);
        let field_map = |raw: &records::RawRecord| {
            raw.fields
                .iter()
                .map(|field| (field.signature.clone(), field.data.clone()))
                .collect::<HashMap<String, Vec<u8>>>()
        };
        let field_order = |raw: &records::RawRecord| {
            raw.fields
                .iter()
                .map(|field| field.signature.clone())
                .collect::<Vec<_>>()
        };
        let a = written
            .iter()
            .find(|(_, raw)| raw.raw_form_id == 0x0000_DDA0)
            .map(|(_, raw)| raw)
            .unwrap();
        assert_eq!(
            field_order(a),
            vec![
                "EDID", "FULL", "XCLL", "VISI", "RVIS", "PCMB", "XCLC", "XPRI", "XCRI",
                "XCLR"
            ]
        );
        assert!(!a.compressed);
        let a_fields = field_map(a);
        assert_eq!(a_fields["EDID"], b"CellA\0");
        assert_eq!(a_fields["FULL"], b"Settlement A\0");
        assert_eq!(a_fields["XCLL"], base_xcll.as_slice());
        assert_eq!(a_fields["VISI"], visi.as_slice());
        assert_eq!(a_fields["RVIS"], mid_rvis.as_slice());
        assert_eq!(a_fields["PCMB"], pcmb.as_slice());
        assert_eq!(a_fields["XCLC"], lighting_xclc.as_slice());
        assert_eq!(a_fields["XPRI"], base_a_xpri.as_slice());
        assert_eq!(a_fields["XCRI"], base_a_xcri.as_slice());
        assert_eq!(a_fields["XCLR"], base_xclr.as_slice());

        let b = written
            .iter()
            .find(|(_, raw)| raw.raw_form_id == 0x0000_DDA1)
            .map(|(_, raw)| raw)
            .unwrap();
        assert_eq!(field_order(b), vec!["EDID", "FULL", "XCLL", "XCLC", "XCLR"]);
        let b_fields = field_map(b);
        assert_eq!(b_fields["EDID"], b"CellB\0");
        assert_eq!(b_fields["XCLC"], base_xclc.as_slice());
        for deleted in ["VISI", "RVIS", "PCMB", "XPRI", "XCRI"] {
            assert!(!b_fields.contains_key(deleted));
        }

        let c = written
            .iter()
            .find(|(_, raw)| raw.raw_form_id == 0x0000_DDA2)
            .map(|(_, raw)| raw)
            .unwrap();
        assert_eq!(
            field_order(c),
            vec![
                "EDID", "FULL", "XCLL", "VISI", "RVIS", "PCMB", "XCLC", "XPRI", "XCRI",
                "XCLR"
            ]
        );
        let c_fields = field_map(c);
        assert_eq!(c_fields["EDID"], b"CellC\0");
        assert_eq!(c_fields["VISI"], visi.as_slice());
        assert_eq!(c_fields["RVIS"], c_rvis.as_slice());
        assert_eq!(c_fields["PCMB"], pcmb.as_slice());
        assert_eq!(c_fields["XCLC"], base_xclc.as_slice());
        assert_eq!(c_fields["XPRI"], base_c_xpri.as_slice());
        assert_eq!(c_fields["XCRI"], base_c_xcri.as_slice());
        assert_eq!(c_fields["XCLR"], base_xclr.as_slice());

        let bytes = std::fs::read(&out).unwrap();
        let scan = scan_structure(&bytes);
        assert_eq!(scan.cells.len(), 3);
        assert_eq!(scan.records.len(), 3);
        assert_eq!(
            header_record_count(&bytes) as usize,
            scan.groups.len() + scan.records.len()
        );
        let info = crate::plugin::inspect_plugin(&out).unwrap();
        assert_eq!(info.total_records, 3);
        assert_eq!(info.record_signatures.get("CELL"), Some(&3));
    }

    #[test]
    fn restore_patch_remaps_formids_in_restored_fields_from_provider_master_space() {
        let dir = tempfile::tempdir().unwrap();
        let base = write_source(dir.path(), "Fallout4.esm", &source_plugin(&[], &[]));
        let dlc = write_source(
            dir.path(),
            "DLCRobot.esm",
            &source_plugin(
                &["Fallout4.esm"],
                &[grup(
                    b"STAT".to_owned(),
                    0,
                    [0; 8],
                    &[record(
                        b"STAT",
                        0x0100_0900,
                        &[(*b"EDID", zstr("DlcForm"))],
                    )],
                )],
            ),
        );

        let provider_rvis = 0x0100_0801u32.to_le_bytes().to_vec();
        let provider_xpri = [
            0x0100_0801u32.to_le_bytes(),
            0x0100_0802u32.to_le_bytes(),
        ]
        .concat();
        let provider_xcri = xcri_payload(0xAABB_CCDD, 0x0100_0801);
        let provider_cell = record(
            b"CELL",
            0x0000_DDA0,
            &[
                (*b"EDID", zstr("RemapCell")),
                (*b"VISI", visi_bytes()),
                (*b"RVIS", provider_rvis.clone()),
                (*b"PCMB", visi_bytes()),
                (*b"XPRI", provider_xpri.clone()),
                (*b"XCRI", provider_xcri.clone()),
            ],
        );
        let provider_forms = grup(
            b"STAT".to_owned(),
            0,
            [0; 8],
            &[
                record(b"STAT", 0x0100_0801, &[(*b"EDID", zstr("ProviderForm1"))]),
                record(b"STAT", 0x0100_0802, &[(*b"EDID", zstr("ProviderForm2"))]),
            ],
        );
        let provider_plugin = source_plugin(
            &["Fallout4.esm"],
            &[
                grup(
                    b"CELL".to_owned(),
                    0,
                    [0; 8],
                    &[grup(
                        group_label_u32(0),
                        2,
                        [0; 8],
                        &[grup(
                            group_label_u32(0),
                            3,
                            [0; 8],
                            &[provider_cell, grup(group_label_u32(0x0000_DDA0), 6, [0; 8], &[])],
                        )],
                    )],
                ),
                provider_forms,
            ],
        );
        let mut provider = write_source(dir.path(), "Provider.esp", &provider_plugin);
        provider.order = 1;

        let winner_cell = record(
            b"CELL",
            0x0000_DDA0,
            &[
                (*b"EDID", zstr("RemapCell")),
                (*b"XCLC", vec![4u8, 0, 0, 0, 5, 0, 0, 0, 0, 0, 0, 0]),
            ],
        );
        let winner_plugin = source_plugin(
            &["Fallout4.esm", "DLCRobot.esm", "Provider.esp"],
            &[grup(
                b"CELL".to_owned(),
                0,
                [0; 8],
                &[grup(
                    group_label_u32(0),
                    2,
                    [0; 8],
                    &[grup(
                        group_label_u32(0),
                        3,
                        [0; 8],
                        &[winner_cell, grup(group_label_u32(0x0000_DDA0), 6, [0; 8], &[])],
                    )],
                )],
            )],
        );
        let mut winner = write_source(dir.path(), "Winner.esp", &winner_plugin);
        winner.order = 2;

        let out = dir.path().join("RemappedRestore.esp");
        let report = write_cell_field_restore_patch_plugin_from_sources(
            &[base, dlc, provider, winner],
            &[],
            &["Fallout4.esm:00DDA0".to_owned()],
            &[],
            &[
                "VISI".to_owned(),
                "RVIS".to_owned(),
                "PCMB".to_owned(),
                "XPRI".to_owned(),
                "XCRI".to_owned(),
            ],
            &out,
            None,
        )
        .unwrap();

        assert_eq!(
            report.masters,
            vec!["Fallout4.esm", "DLCRobot.esm", "Provider.esp"]
        );
        assert_eq!(report.total_cells, 1);
        assert_eq!(report.total_fields_restored, 5);
        assert_eq!(
            report.cells[0].restored_fields,
            vec!["VISI", "RVIS", "PCMB", "XPRI", "XCRI"]
        );
        let written = records::read_plugin_records(&out).unwrap();
        assert_eq!(written.len(), 1);
        let raw = &written[0].1;
        assert_eq!(raw.raw_form_id, 0x0000_DDA0);
        let fields = raw
            .fields
            .iter()
            .map(|field| (field.signature.as_str(), field.data.as_slice()))
            .collect::<HashMap<_, _>>();
        assert_eq!(
            fields["RVIS"],
            0x0200_0801u32.to_le_bytes().as_slice()
        );
        assert_eq!(
            fields["XPRI"],
            [
                0x0200_0801u32.to_le_bytes(),
                0x0200_0802u32.to_le_bytes()
            ]
            .concat()
            .as_slice()
        );
        assert_eq!(
            fields["XCRI"],
            xcri_payload(0xAABB_CCDD, 0x0200_0801).as_slice()
        );
        assert_eq!(fields["VISI"], visi_bytes().as_slice());
        assert_eq!(fields["PCMB"], visi_bytes().as_slice());
        assert_eq!(
            raw.fields
                .iter()
                .map(|field| field.signature.as_str())
                .collect::<Vec<_>>(),
            vec!["EDID", "VISI", "RVIS", "PCMB", "XPRI", "XCRI", "XCLC"]
        );
        let info = crate::plugin::inspect_plugin(&out).unwrap();
        assert_eq!(info.masters, vec!["Fallout4.esm", "DLCRobot.esm", "Provider.esp"]);
        assert_eq!(info.total_records, 1);
    }

    fn visi_bytes() -> Vec<u8> {
        vec![0x24, 0x1f]
    }

    #[test]
    fn restore_patch_refuses_unknown_restored_field_layout() {
        let dir = tempfile::tempdir().unwrap();
        let base = write_source(dir.path(), "Fallout4.esm", &source_plugin(&[], &[]));
        let dlc = write_source(
            dir.path(),
            "DLCRobot.esm",
            &source_plugin(&["Fallout4.esm"], &[]),
        );
        let provider_cell = record(
            b"CELL",
            0x0100_0800,
            &[
                (*b"EDID", zstr("ProviderCell")),
                (*b"ZZZZ", 0x0100_0801u32.to_le_bytes().to_vec()),
            ],
        );
        let provider_plugin = source_plugin(
            &["Fallout4.esm"],
            &[
                grup(
                    b"CELL".to_owned(),
                    0,
                    [0; 8],
                    &[grup(
                        group_label_u32(0),
                        2,
                        [0; 8],
                        &[grup(
                            group_label_u32(0),
                            3,
                            [0; 8],
                            &[provider_cell, grup(group_label_u32(0x0100_0800), 6, [0; 8], &[])],
                        )],
                    )],
                ),
                grup(
                    b"STAT".to_owned(),
                    0,
                    [0; 8],
                    &[record(b"STAT", 0x0100_0801, &[(*b"EDID", zstr("ProviderForm"))])],
                ),
            ],
        );
        let mut provider = write_source(dir.path(), "Provider.esp", &provider_plugin);
        provider.order = 1;
        let winner_cell = record(
            b"CELL",
            0x0200_0800,
            &[(*b"EDID", zstr("ProviderCell"))],
        );
        let winner_plugin = source_plugin(
            &["Fallout4.esm", "DLCRobot.esm", "Provider.esp"],
            &[grup(
                b"CELL".to_owned(),
                0,
                [0; 8],
                &[grup(
                    group_label_u32(0),
                    2,
                    [0; 8],
                    &[grup(
                        group_label_u32(0),
                        3,
                        [0; 8],
                        &[winner_cell, grup(group_label_u32(0x0200_0800), 6, [0; 8], &[])],
                    )],
                )],
            )],
        );
        let mut winner = write_source(dir.path(), "Winner.esp", &winner_plugin);
        winner.order = 2;
        let out = dir.path().join("RejectedRestore.esp");
        std::fs::write(&out, b"sentinel").unwrap();
        let error = write_cell_field_restore_patch_plugin_from_sources(
            &[base, dlc, provider, winner],
            &[],
            &["Provider.esp:000800".to_owned()],
            &[],
            &["ZZZZ".to_owned()],
            &out,
            None,
        )
        .unwrap_err();
        let message = error.to_string();
        assert!(
            message.contains("ZZZZ") && message.contains("old master slot 1"),
            "unexpected error: {message}"
        );
        assert_eq!(std::fs::read(&out).unwrap(), b"sentinel");
    }

    #[test]
    fn restore_patch_unknown_or_duplicate_cell_fails_before_writing() {
        let dir = tempfile::tempdir().unwrap();
        let cell = record(
            b"CELL",
            0x0000_E0D7,
            &[(*b"EDID", zstr("KnownCell")), (*b"VISI", visi_bytes())],
        );
        let base_plugin = source_plugin(
            &[],
            &[grup(
                b"CELL".to_owned(),
                0,
                [0; 8],
                &[grup(
                    group_label_u32(0),
                    2,
                    [0; 8],
                    &[grup(
                        group_label_u32(0),
                        3,
                        [0; 8],
                        &[cell, grup(group_label_u32(0x0000_E0D7), 6, [0; 8], &[])],
                    )],
                )],
            )],
        );
        let base = write_source(dir.path(), "Fallout4.esm", &base_plugin);
        let out = dir.path().join("missing-dir").join("RestoreUnknown.esp");
        let error = write_cell_field_restore_patch_plugin_from_sources(
            std::slice::from_ref(&base),
            &[],
            &["Fallout4.esm:000001".to_owned()],
            &[],
            &["VISI".to_owned()],
            &out,
            None,
        )
        .unwrap_err();
        assert!(
            error.to_string().contains("not found in the active load order"),
            "unexpected error: {error}"
        );
        assert!(!out.exists());
        assert!(!out.parent().unwrap().exists());

        let existing = dir.path().join("ExistingRestore.esp");
        std::fs::write(&existing, b"old").unwrap();
        let error = write_cell_field_restore_patch_plugin_from_sources(
            std::slice::from_ref(&base),
            &["Fallout4.esm:00E0D7".to_owned()],
            &["Fallout4.esm:00E0D7".to_owned()],
            &["VISI".to_owned()],
            &["VISI".to_owned()],
            &existing,
            None,
        )
        .unwrap_err();
        assert!(error.to_string().contains("was already requested"));
        assert_eq!(std::fs::read(&existing).unwrap(), b"old");
    }

    #[test]
    fn active_plugin_sources_follow_load_order_case_insensitively() {
        let dir = tempfile::tempdir().unwrap();
        for name in [
            "fallout4.esm",
            "dlccoast.esm",
            "CCMOCK.esl",
            "custom.ESP",
            "disabled.esp",
            "notes.txt",
        ] {
            std::fs::write(dir.path().join(name), b"x").unwrap();
        }
        let cc = vec!["ccMock.esl".to_owned(), "missing-cc.esl".to_owned()];
        let final_lines = vec![
            "# comment".to_owned(),
            "*custom.esp".to_owned(),
            "disabled.esp".to_owned(),
            "*fallout4.esm".to_owned(),
            "*notes.txt".to_owned(),
            "*custom.ESP".to_owned(),
        ];
        let (sources, warnings) =
            resolve_active_plugin_sources(dir.path(), &cc, &final_lines).unwrap();
        assert_eq!(
            sources
                .iter()
                .map(|source| source.name.as_str())
                .collect::<Vec<_>>(),
            vec!["fallout4.esm", "dlccoast.esm", "CCMOCK.esl", "custom.ESP"]
        );
        assert_eq!(
            sources
                .iter()
                .map(|source| source.order)
                .collect::<Vec<_>>(),
            vec![0, 1, 2, 3]
        );
        assert!(sources.iter().all(|source| source.path.is_file()));
        assert!(warnings.iter().any(|warning| warning.contains("DLCRobot.esm")));
        assert!(
            !warnings
                .iter()
                .any(|warning| warning.to_ascii_lowercase().contains("ccmock.esl"))
        );
        assert!(
            warnings
                .iter()
                .any(|warning| warning.contains("missing-cc.esl"))
        );
        assert!(!warnings.iter().any(|warning| warning.contains("custom.esp")));
    }
}
