use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};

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


/// Fallout 4 chemistry station workbench keyword (`WorkbenchChemlab`).
pub const FO4_WORKBENCH_CHEMLAB: u32 = 0x0010_2158;

/// A crafting ingredient in a Fallout 4 COBJ recipe.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecipeComponent {
    pub form_id: u32,
    pub count: u32,
}

/// Parse a recipe component such as `001223C7:4` (FormID in hex, count after `:`).
pub fn parse_recipe_component(spec: &str) -> Result<RecipeComponent, StudioError> {
    let (id_text, count_text) = spec
        .split_once(':')
        .or_else(|| spec.split_once('='))
        .ok_or_else(|| {
            StudioError::Invalid(format!(
                "invalid recipe component '{spec}' (expected <hex-formid>:<count>, e.g. 001223C7:4)"
            ))
        })?;
    let id_text = id_text.trim().trim_start_matches("0x").trim_start_matches("0X");
    let form_id = u32::from_str_radix(id_text, 16)
        .map_err(|_| StudioError::Invalid(format!("invalid component FormID in '{spec}'")))?;
    if form_id == 0 {
        return Err(StudioError::Invalid("component FormID cannot be 00000000".to_owned()));
    }
    let count: u32 = count_text
        .trim()
        .parse()
        .map_err(|_| StudioError::Invalid(format!("invalid component count in '{spec}'")))?;
    if count == 0 {
        return Err(StudioError::Invalid("component count must be at least 1".to_owned()));
    }
    Ok(RecipeComponent { form_id, count })
}

fn encode_win1252(value: &str, field: &str) -> Result<Vec<u8>, StudioError> {
    // Windows-1252 characters in 0x80..=0x9F that differ from Unicode Latin-1.
    const EXTRA: [(char, u8); 27] = [
        ('\u{20AC}', 0x80),
        ('\u{201A}', 0x82),
        ('\u{0192}', 0x83),
        ('\u{201E}', 0x84),
        ('\u{2026}', 0x85),
        ('\u{2020}', 0x86),
        ('\u{2021}', 0x87),
        ('\u{02C6}', 0x88),
        ('\u{2030}', 0x89),
        ('\u{0160}', 0x8A),
        ('\u{2039}', 0x8B),
        ('\u{0152}', 0x8C),
        ('\u{017D}', 0x8E),
        ('\u{2018}', 0x91),
        ('\u{2019}', 0x92),
        ('\u{201C}', 0x93),
        ('\u{201D}', 0x94),
        ('\u{2022}', 0x95),
        ('\u{2013}', 0x96),
        ('\u{2014}', 0x97),
        ('\u{02DC}', 0x98),
        ('\u{2122}', 0x99),
        ('\u{0161}', 0x9A),
        ('\u{203A}', 0x9B),
        ('\u{0153}', 0x9C),
        ('\u{017E}', 0x9E),
        ('\u{0178}', 0x9F),
    ];
    let mut out = Vec::with_capacity(value.len() + 1);
    for ch in value.chars() {
        if ch == '\0' {
            return Err(StudioError::Invalid(format!(
                "{field} contains an interior NUL byte"
            )));
        }
        if let Some(byte) = EXTRA.iter().find(|(c, _)| *c == ch).map(|(_, b)| *b) {
            out.push(byte);
            continue;
        }
        let code = ch as u32;
        if code <= 0xFF && !(0x80..0xA0).contains(&code) {
            out.push(code as u8);
        } else {
            return Err(StudioError::Invalid(format!(
                "{field} contains character '{ch}' which cannot be stored in a Fallout 4 Windows-1252 string"
            )));
        }
    }
    out.push(0);
    Ok(out)
}

fn zstring_field(sig: &[u8; 4], value: &str, field: &str) -> Result<([u8; 4], Vec<u8>), StudioError> {
    Ok((*sig, encode_win1252(value, field)?))
}

/// Normalize a NIF model path for an ARMO/ARMA record: backslashes, relative to
/// `Data\Meshes` (a leading `Data\Meshes\` or `Meshes\` prefix is stripped).
pub fn normalize_armor_model_path(input: &str) -> Result<String, StudioError> {
    let mut normalized = input.trim().replace('\\', "/");
    while let Some(rest) = normalized.strip_prefix("./") {
        normalized = rest.to_owned();
    }
    while let Some(rest) = normalized.strip_prefix('/') {
        normalized = rest.to_owned();
    }
    for prefix in ["data/meshes/", "meshes/"] {
        if normalized
            .get(..prefix.len())
            .is_some_and(|head| head.eq_ignore_ascii_case(prefix))
        {
            normalized = normalized[prefix.len()..].to_owned();
            break;
        }
    }
    if normalized.is_empty() {
        return Err(StudioError::Invalid("model path is empty".to_owned()));
    }
    if normalized.starts_with('/') || normalized.split('/').any(|part| part == "..") {
        return Err(StudioError::Invalid(format!(
            "invalid model path '{input}' (must stay inside Data/Meshes)"
        )));
    }
    Ok(normalized.replace('/', "\\"))
}

fn normalize_material_swap_path(raw: &str) -> Result<String, StudioError> {
    let normalized = crate::materials::normalize_material_data_path(raw)
        .ok_or_else(|| StudioError::Invalid(format!("invalid material path '{raw}'")))?;
    let relative = normalized
        .strip_prefix("Materials/")
        .unwrap_or(normalized.as_str())
        .trim_matches('/');
    if relative.is_empty()
        || relative.split('/').any(|part| part == ".." || part == "." || part.is_empty())
    {
        return Err(StudioError::Invalid(format!(
            "invalid material swap path '{raw}'"
        )));
    }
    let lower = relative.to_ascii_lowercase();
    if !(lower.ends_with(".bgsm") || lower.ends_with(".bgem")) {
        return Err(StudioError::Invalid(format!(
            "material swap paths must end with .bgsm or .bgem: {raw}"
        )));
    }
    Ok(relative.replace('/', "\\"))
}

fn sanitize_editor_fragment(raw: &str) -> String {
    let mut out = String::new();
    for ch in raw.chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch);
        } else if !out.ends_with('_') {
            out.push('_');
        }
    }
    out.trim_matches('_').to_owned()
}

fn fnv1a_hex(text: &str) -> String {
    let mut hash: u32 = 0x811C_9DC5;
    for byte in text.as_bytes() {
        hash ^= u32::from(*byte);
        hash = hash.wrapping_mul(0x0100_0193);
    }
    format!("{hash:08X}")
}

fn default_editor_root(name: &str) -> String {
    let fragment = sanitize_editor_fragment(name);
    let fragment = if fragment.is_empty() {
        format!("Outfit_{}", fnv1a_hex(name))
    } else if fragment.len() > 40 {
        format!("{}_{}", &fragment[..32], fnv1a_hex(name))
    } else {
        fragment
    };
    format!("ModSmith_{fragment}")
}

fn validate_editor_root(editor_id: &str) -> Result<String, StudioError> {
    if editor_id.is_empty()
        || editor_id.len() > 64
        || !editor_id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_')
    {
        return Err(StudioError::Invalid(format!(
            "invalid editor ID '{editor_id}' (use 1-64 ASCII letters, digits and underscores)"
        )));
    }
    Ok(editor_id.to_owned())
}

/// One material substitution in an `MSWP` record. Paths are Data-relative
/// (with or without a leading `Materials/` segment).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MaterialSwapSubstitution {
    pub original: String,
    pub replacement: String,
}

/// Optional dynamic Workbench skin data: adds an `MSWP`, an armor `OMOD`
/// (`pwMaterialSwaps` ADD), attach-point / mod-association keywords and a
/// workbench recipe for the OMOD. The item's base NIF is left untouched; the
/// swap is applied at the Armor Workbench.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkbenchSkinSpec {
    /// Display name of the workbench modification (OMOD FULL).
    pub skin_name: String,
    /// Attach-point label/category shown at the Armor Workbench.
    pub attach_point_label: String,
    pub substitutions: Vec<MaterialSwapSubstitution>,
    /// Optional Armor Workbench recipe components; empty = free appearance slot.
    #[serde(default)]
    pub recipe_components: Vec<RecipeComponent>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkbenchSkinReport {
    pub skin_name: String,
    pub attach_point_label: String,
    pub attach_point_keyword_form_id: u32,
    pub mod_association_keyword_form_id: u32,
    pub mswp_form_id: u32,
    pub omod_form_id: u32,
    pub omod_recipe_form_id: u32,
    pub substitutions: Vec<MaterialSwapSubstitution>,
    pub components: Vec<RecipeComponent>,
}

/// Existing `ARMO` record to override instead of creating a new craftable item.
/// `form_id` is the raw FormID stored in `source_plugin`; when both selectors are
/// omitted the plugin must contain exactly one ARMO record.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ArmorOverrideSpec {
    pub source_plugin: PathBuf,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub form_id: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub editor_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ArmorOverrideReport {
    pub source_plugin: String,
    pub form_id: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub editor_id: Option<String>,
    pub keywords_added: Vec<u32>,
    pub attach_point_keywords_added: Vec<u32>,
    pub preserved_fields: usize,
}

/// Specification for a standalone Fallout 4 craftable clothing plugin.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ClothingPluginSpec {
    /// Display name shown in-game (FULL), chosen by the user.
    pub name: String,
    /// Base editor ID (defaults to `ModSmith_<sanitized name>`).
    pub editor_id: Option<String>,
    /// Male/third-person mesh path relative to `Data\Meshes` (also used for ground model).
    pub model_male: String,
    /// Female mesh path relative to `Data\Meshes` (defaults to `model_male`).
    pub model_female: Option<String>,
    /// Item value in caps.
    pub value: u32,
    /// Item weight.
    pub weight: f32,
    /// Optional male/default first-person mesh path (ARMA `MOD4`), relative to `Data\Meshes`.
    pub first_person_male: Option<String>,
    /// Optional female first-person mesh path (ARMA `MOD5`); defaults to `first_person_male`.
    pub first_person_female: Option<String>,
    /// ARMO armor slot mask (`BOD2`), default `0x7C8` (full outfit slots).
    pub slot_mask: u32,
    /// Crafting ingredients (defaults to 4 cloth when empty).
    pub components: Vec<RecipeComponent>,
    /// Recipe category display name shown at the chemistry station.
    pub category_name: String,
    /// Write a light-master ESL (true) or a regular ESP (false).
    pub light: bool,
    pub author: Option<String>,
    pub description: Option<String>,
    /// Optional dynamic Armor Workbench material-swap slot (MSWP/OMOD plugin records).
    #[serde(default)]
    pub workbench_skin: Option<WorkbenchSkinSpec>,
    /// Override an existing `ARMO` record (adding the workbench skin keywords)
    /// instead of generating a new craftable ARMO/ARMA item.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub armor_override: Option<ArmorOverrideSpec>,
}

impl ClothingPluginSpec {
    pub fn new(name: impl Into<String>, model_male: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            editor_id: None,
            model_male: model_male.into(),
            model_female: None,
            value: 50,
            weight: 1.0,
            first_person_male: None,
            first_person_female: None,
            slot_mask: 0x7C8,
            components: Vec::new(),
            category_name: "Clothing".to_owned(),
            light: true,
            author: Some("ModSmith".to_owned()),
            description: None,
            workbench_skin: None,
            armor_override: None,
        }
    }
}

/// Result of generating a Fallout 4 clothing plugin.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ClothingPluginReport {
    pub path: String,
    pub bytes: usize,
    pub is_master: bool,
    pub is_light: bool,
    pub masters: Vec<String>,
    pub full_name: String,
    pub editor_id: String,
    pub model_male: String,
    pub model_female: String,
    pub first_person_male: Option<String>,
    pub first_person_female: Option<String>,
    pub armor_form_id: u32,
    pub armor_addon_form_id: u32,
    pub recipe_form_id: u32,
    pub recipe_category_form_id: u32,
    pub station: String,
    pub station_form_id: u32,
    pub components: Vec<RecipeComponent>,
    pub record_signatures: BTreeMap<String, usize>,
    pub warnings: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workbench_skin: Option<WorkbenchSkinReport>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub armor_override: Option<ArmorOverrideReport>,
}

/// Minimal 20-byte FO4 model texture-data block used by ARMO/ARMA subrecords
/// (`MO2T`, `MO3T`, ...).
fn fo4_model_extra_data() -> Vec<u8> {
    let mut data = vec![0u8; 20];
    data[0..4].copy_from_slice(&4u32.to_le_bytes());
    data
}

struct ArmorSourceRecord {
    plugin_name: String,
    plugin_masters: Vec<String>,
    plugin_is_master: bool,
    plugin_is_light: bool,
    form_id: u32,
    flags: u32,
    form_version: u16,
    editor_id: Option<String>,
    model_male: Option<String>,
    model_female: Option<String>,
    fields: RawRecordFields,
}

type RawSubrecord = ([u8; 4], Vec<u8>);
type RawRecordFields = Vec<RawSubrecord>;
type RawArmoRecord = (u32, u32, u16, RawRecordFields);

fn parse_record_fields(data: &[u8]) -> RawRecordFields {
    let mut fields = Vec::new();
    let mut offset = 0usize;
    while offset + 6 <= data.len() {
        let mut sig = [0u8; 4];
        sig.copy_from_slice(&data[offset..offset + 4]);
        let size = u16::from_le_bytes([data[offset + 4], data[offset + 5]]) as usize;
        let start = offset + 6;
        let Some(end) = start.checked_add(size) else {
            break;
        };
        if end > data.len() {
            break;
        }
        fields.push((sig, data[start..end].to_vec()));
        offset = end;
    }
    fields
}

fn string_field(fields: &[RawSubrecord], sig: &[u8; 4]) -> Option<String> {
    let data = fields.iter().find(|(field_sig, _)| field_sig == sig)? .1.as_slice();
    if data.is_empty() {
        return None;
    }
    let end = data.iter().position(|b| *b == 0).unwrap_or(data.len());
    Some(String::from_utf8_lossy(&data[..end]).into_owned())
}

fn collect_armo_records(
    bytes: &[u8],
    start: usize,
    end: usize,
    out: &mut Vec<RawArmoRecord>,
) -> Result<(), StudioError> {
    let mut offset = start;
    let limit = end.min(bytes.len());
    while offset + 4 <= limit {
        if &bytes[offset..offset + 4] == b"GRUP" {
            if offset + 24 > limit {
                return Err(StudioError::Invalid("truncated ARMO search group".to_owned()));
            }
            let group_size = u32_at(bytes, offset + 4).ok_or_else(|| {
                StudioError::Invalid("bad ARMO search group size".to_owned())
            })? as usize;
            if group_size < 24 || offset + group_size > limit {
                return Err(StudioError::Invalid("bad ARMO search group bounds".to_owned()));
            }
            collect_armo_records(bytes, offset + 24, offset + group_size, out)?;
            offset += group_size;
            continue;
        }
        if offset + 24 > limit {
            break;
        }
        let data_size = u32_at(bytes, offset + 4)
            .ok_or_else(|| StudioError::Invalid("bad record size while searching ARMO".to_owned()))?
            as usize;
        let next = offset + 24 + data_size;
        if next > limit {
            return Err(StudioError::Invalid(
                "record overruns plugin while searching ARMO".to_owned(),
            ));
        }
        if &bytes[offset..offset + 4] == b"ARMO" {
            let flags = u32_at(bytes, offset + 8).unwrap_or(0);
            if flags & 0x0004_0000 != 0 {
                return Err(StudioError::Invalid(
                    "compressed ARMO records are not supported for overrides; decompress/resave the source plugin in xEdit"
                        .to_owned(),
                ));
            }
            let form_id = u32_at(bytes, offset + 12)
                .ok_or_else(|| StudioError::Invalid("truncated ARMO record header".to_owned()))?;
            let form_version = u16::from_le_bytes([bytes[offset + 20], bytes[offset + 21]]);
            let fields = parse_record_fields(&bytes[offset + 24..next]);
            out.push((form_id, flags, form_version, fields));
        }
        offset = next;
    }
    Ok(())
}

fn read_armor_source(spec: &ArmorOverrideSpec) -> Result<ArmorSourceRecord, StudioError> {
    let bytes = std::fs::read(&spec.source_plugin)?;
    if bytes.len() < 24 || &bytes[0..4] != b"TES4" {
        return Err(StudioError::Invalid(format!(
            "{} is not a Fallout 4 plugin (missing TES4 header)",
            spec.source_plugin.display()
        )));
    }
    let flags = u32_at(&bytes, 8).ok_or_else(|| StudioError::Invalid("truncated TES4 header".to_owned()))?;
    let data_size = u32_at(&bytes, 4).ok_or_else(|| StudioError::Invalid("truncated TES4 header".to_owned()))? as usize;
    let data_end = 24usize
        .checked_add(data_size)
        .ok_or_else(|| StudioError::Invalid("TES4 header size overflow".to_owned()))?;
    if data_end > bytes.len() {
        return Err(StudioError::Invalid("TES4 header overruns plugin".to_owned()));
    }
    let mut masters = Vec::new();
    let mut offset = 24usize;
    while offset + 6 <= data_end {
        let sig = &bytes[offset..offset + 4];
        let size = u16::from_le_bytes([bytes[offset + 4], bytes[offset + 5]]) as usize;
        let start = offset + 6;
        let end = start + size;
        if end > data_end {
            break;
        }
        if sig == b"MAST" {
            masters.push(cstr(&bytes[start..end]));
        }
        offset = end;
    }
    let mut records = Vec::new();
    collect_armo_records(&bytes, data_end, bytes.len(), &mut records)?;
    if records.is_empty() {
        return Err(StudioError::Invalid(format!(
            "{} contains no ARMO records",
            spec.source_plugin.display()
        )));
    }
    let selected = if let Some(form_id) = spec.form_id {
        records
            .into_iter()
            .find(|(fid, _, _, _)| *fid == form_id)
            .ok_or_else(|| {
                StudioError::Invalid(format!(
                    "ARMO FormID {:08X} not found in {}",
                    form_id,
                    spec.source_plugin.display()
                ))
            })?
    } else if let Some(editor_id) = spec
        .editor_id
        .as_deref()
        .map(str::trim)
        .filter(|id| !id.is_empty())
    {
        records
            .into_iter()
            .find(|(_, _, _, fields)| {
                string_field(fields, b"EDID")
                    .is_some_and(|candidate| candidate.eq_ignore_ascii_case(editor_id))
            })
            .ok_or_else(|| {
                StudioError::Invalid(format!(
                    "ARMO with editor ID '{editor_id}' not found in {}",
                    spec.source_plugin.display()
                ))
            })?
    } else if records.len() == 1 {
        records.into_iter().next().unwrap()
    } else {
        let sample: Vec<String> = records
            .iter()
            .take(8)
            .map(|(fid, _, _, fields)| {
                format!(
                    "{:08X}{}",
                    fid,
                    string_field(fields, b"EDID")
                        .map(|id| format!(" ({id})"))
                        .unwrap_or_default()
                )
            })
            .collect();
        return Err(StudioError::Invalid(format!(
            "{} contains {} ARMO records; pass a FormID or editor ID (e.g. {})",
            spec.source_plugin.display(),
            records.len(),
            sample.join(", ")
        )));
    };
    let (form_id, record_flags, form_version, fields) = selected;
    let editor_id = string_field(&fields, b"EDID");
    let model_male = string_field(&fields, b"MOD2");
    let model_female = string_field(&fields, b"MOD3").or_else(|| model_male.clone());
    let plugin_name = spec
        .source_plugin
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or_else(|| StudioError::Invalid("source plugin path has no filename".to_owned()))?
        .to_owned();
    Ok(ArmorSourceRecord {
        plugin_name,
        plugin_masters: masters,
        plugin_is_master: flags & 0x1 != 0,
        plugin_is_light: flags & 0x200 != 0,
        form_id,
        flags: record_flags,
        form_version,
        editor_id,
        model_male,
        model_female,
        fields,
    })
}

fn patch_armor_override_fields(
    fields: &[RawSubrecord],
    new_ma_keyword: u32,
    new_ap_keyword: u32,
) -> (RawRecordFields, bool, bool) {
    let keyword_values = |sig: &[u8; 4]| -> Vec<u32> {
        fields
            .iter()
            .find(|(field_sig, _)| field_sig == sig)
            .map(|(_, data)| {
                data.as_chunks::<4>()
                    .0
                    .iter()
                    .map(|chunk| u32::from_le_bytes(*chunk))
                    .collect()
            })
            .unwrap_or_default()
    };
    let mut keywords = keyword_values(b"KWDA");
    let mut attach_points = keyword_values(b"APPR");
    let added_ma = if keywords.contains(&new_ma_keyword) {
        false
    } else {
        keywords.push(new_ma_keyword);
        true
    };
    let added_ap = if attach_points.contains(&new_ap_keyword) {
        false
    } else {
        attach_points.push(new_ap_keyword);
        true
    };
    let kw_bytes = |values: &[u32]| -> Vec<u8> {
        let mut bytes = Vec::with_capacity(values.len() * 4);
        for value in values {
            bytes.extend_from_slice(&value.to_le_bytes());
        }
        bytes
    };
    let mut out: Vec<([u8; 4], Vec<u8>)> = Vec::with_capacity(fields.len() + 2);
    let mut saw_kwda = false;
    let mut saw_ksiz = false;
    let mut saw_appr = false;
    for (sig, data) in fields {
        if sig == b"KSIZ" {
            out.push((*sig, (keywords.len() as u32).to_le_bytes().to_vec()));
            saw_ksiz = true;
        } else if sig == b"KWDA" {
            if !saw_ksiz {
                out.push((*b"KSIZ", (keywords.len() as u32).to_le_bytes().to_vec()));
                saw_ksiz = true;
            }
            out.push((*sig, kw_bytes(&keywords)));
            saw_kwda = true;
        } else if sig == b"APPR" {
            out.push((*sig, kw_bytes(&attach_points)));
            saw_appr = true;
        } else {
            out.push((*sig, data.clone()));
        }
    }
    if !saw_kwda {
        out.push((*b"KSIZ", (keywords.len() as u32).to_le_bytes().to_vec()));
        out.push((*b"KWDA", kw_bytes(&keywords)));
    }
    if !saw_appr {
        out.push((*b"APPR", kw_bytes(&attach_points)));
    }
    (out, added_ma, added_ap)
}

/// Generate a standalone Fallout 4 plugin that adds a craftable clothing item:
/// `ARMA` (worn model), `ARMO` (inventory item with user-given name) and a
/// `COBJ` recipe at the chemistry station (`WorkbenchChemlab`), plus a recipe
/// category keyword (`KYWD`). Masters: `Fallout4.esm` only.
pub fn write_clothing_plugin(
    out_path: &Path,
    spec: &ClothingPluginSpec,
) -> Result<ClothingPluginReport, StudioError> {
    use esl_writer::{Game, Group, Plugin, Record};

    let name = spec.name.trim();
    if name.is_empty() {
        return Err(StudioError::Invalid("clothing name is empty".to_owned()));
    }
    if !spec.weight.is_finite() || spec.weight < 0.0 {
        return Err(StudioError::Invalid(format!(
            "invalid weight {} (must be finite and >= 0)",
            spec.weight
        )));
    }
    let override_source = match spec.armor_override.as_ref() {
        Some(override_spec) => Some(read_armor_source(override_spec)?),
        None => None,
    };
    if override_source.is_some() && spec.workbench_skin.is_none() {
        return Err(StudioError::Invalid(
            "an existing ARMO override requires a workbench skin (MSWP/OMOD)".to_owned(),
        ));
    }
    let (model_male, model_female, first_person_male, first_person_female, mut warnings) =
        if let Some(source) = &override_source {
            if spec.first_person_male.as_deref().is_some_and(|p| !p.trim().is_empty())
                || spec
                    .first_person_female
                    .as_deref()
                    .is_some_and(|p| !p.trim().is_empty())
            {
                return Err(StudioError::Invalid(
                    "an existing ARMO override keeps its own ARMA/first-person models; remove the first-person model flags"
                        .to_owned(),
                ));
            }
            let male = source
                .model_male
                .clone()
                .or_else(|| source.model_female.clone())
                .unwrap_or_else(|| spec.model_male.clone());
            let female = source
                .model_female
                .clone()
                .unwrap_or_else(|| male.clone());
            (male, female, None, None, Vec::new())
        } else {
            let model_male = normalize_armor_model_path(&spec.model_male)?;
            let model_female = match spec.model_female.as_deref() {
                Some(path) if !path.trim().is_empty() => normalize_armor_model_path(path)?,
                _ => model_male.clone(),
            };
            let first_person_male = match spec.first_person_male.as_deref() {
                Some(path) if !path.trim().is_empty() => Some(normalize_armor_model_path(path)?),
                _ => None,
            };
            let first_person_female_input = match spec.first_person_female.as_deref() {
                Some(path) if !path.trim().is_empty() => {
                    Some(normalize_armor_model_path(path)?)
                }
                _ => None,
            };
            if first_person_female_input.is_some() && first_person_male.is_none() {
                return Err(StudioError::Invalid(
                    "a female first-person model requires a male/default first-person model"
                        .to_owned(),
                ));
            }
            let first_person_female =
                first_person_female_input.or_else(|| first_person_male.clone());
            let mut warnings = Vec::new();
            if first_person_male.is_none() {
                warnings.push(
                    "no first-person model (ARMA MOD4/MOD5) provided; arms/outfit may not render correctly in first-person view".to_owned(),
                );
            }
            (model_male, model_female, first_person_male, first_person_female, warnings)
        };
    let editor_root = match spec.editor_id.as_deref() {
        Some(id) => validate_editor_root(id.trim())?,
        None => default_editor_root(name),
    };
    let category_name = spec.category_name.trim();
    let category_name = if category_name.is_empty() {
        "Clothing"
    } else {
        category_name
    };
    let components: Vec<RecipeComponent> = if spec.components.is_empty() {
        // 4 x vanilla cloth (`c_Cloth`), craftable at a chemistry station.
        vec![RecipeComponent {
            form_id: 0x0012_23C7,
            count: 4,
        }]
    } else {
        spec.components.clone()
    };

    // Validate/normalize optional Workbench skin data before writing records.
    let workbench_prepared: Option<(String, String, Vec<MaterialSwapSubstitution>, Vec<RecipeComponent>)> =
        if let Some(workbench) = spec.workbench_skin.as_ref() {
            let skin_name = workbench.skin_name.trim();
            if skin_name.is_empty() {
                return Err(StudioError::Invalid(
                    "workbench skin name is empty".to_owned(),
                ));
            }
            let attach_label = workbench.attach_point_label.trim();
            let attach_label = if attach_label.is_empty() {
                "Appearance"
            } else {
                attach_label
            };
            if workbench.substitutions.is_empty() {
                return Err(StudioError::Invalid(
                    "workbench skin needs at least one material substitution".to_owned(),
                ));
            }
            let mut substitutions: Vec<MaterialSwapSubstitution> = Vec::new();
            for pair in &workbench.substitutions {
                let original = normalize_material_swap_path(&pair.original)?;
                let replacement = normalize_material_swap_path(&pair.replacement)?;
                if original.eq_ignore_ascii_case(&replacement) {
                    continue;
                }
                if !substitutions.iter().any(|existing| {
                    existing.original.eq_ignore_ascii_case(&original)
                        && existing.replacement.eq_ignore_ascii_case(&replacement)
                }) {
                    substitutions.push(MaterialSwapSubstitution {
                        original,
                        replacement,
                    });
                }
            }
            if substitutions.is_empty() {
                return Err(StudioError::Invalid(
                    "workbench skin has no effective material substitutions (original equals replacement)"
                        .to_owned(),
                ));
            }
            for component in &workbench.recipe_components {
                if component.count == 0 {
                    return Err(StudioError::Invalid(
                        "workbench recipe component count must be at least 1".to_owned(),
                    ));
                }
            }
            Some((
                skin_name.to_owned(),
                attach_label.to_owned(),
                substitutions,
                workbench.recipe_components.clone(),
            ))
        } else {
            None
        };

    if override_source.is_some() && workbench_prepared.is_none() {
        return Err(StudioError::Invalid(
            "an existing ARMO override requires a workbench skin (MSWP/OMOD)".to_owned(),
        ));
    }
    let (masters, own_index) = if let Some(source) = &override_source {
        let mut masters = source.plugin_masters.clone();
        if !masters
            .iter()
            .any(|master| master.eq_ignore_ascii_case(&source.plugin_name))
        {
            masters.push(source.plugin_name.clone());
        }
        let own_index = masters.len() as u32;
        if own_index > 0xFE {
            return Err(StudioError::Invalid(
                "too many master files (plugin mod index exceeds 0xFE)".to_owned(),
            ));
        }
        if !source.plugin_is_master && !source.plugin_is_light {
            warnings.push(format!(
                "master '{}' is a regular ESP; if Fallout 4 refuses it as a master, ESM-flag it or export an ESP plugin",
                source.plugin_name
            ));
        }
        (masters, own_index)
    } else {
        (vec!["Fallout4.esm".to_owned()], 1u32)
    };
    let own_base = (own_index << 24) | 0x0000_0800;
    // Light-master object IDs live in own_base..=own_base+0xFFF.
    let fid_category = own_base;
    let fid_arma = own_base + 1;
    let fid_armo = own_base + 2;
    let fid_cobj = own_base + 3;
    let fid_mswp = own_base + 4;
    let fid_ap_kw = own_base + 5;
    let fid_ma_kw = own_base + 6;
    let fid_omod = own_base + 7;
    let fid_omod_cobj = own_base + 8;
    const HUMAN_RACE: u32 = 0x0001_3746;
    const TRANS_ARMOR_TEMPLATE: u32 = 0x0001_9039; // xTranArmor
    const INNR_CLOTHES: u32 = 0x0020_DE44; // dn_Clothes
    const ARMOR_KEYWORDS: [u32; 3] = [0x0004_F42C, 0x0007_820B, 0x0020_DE40]; // Armor_NoFirstTimeLoot, DogmeatNoVisualsOnRetrieve, ma_Railroad_ClothingArmor
    const ATTACH_KEYWORDS: [u32; 1] = [0x0020_DE3E]; // ap_Railroad_ClothingArmor

    let mut kywd_group = Group::top(b"KYWD");
    let mut cobj_group = Group::top(b"COBJ");
    let mut new_item_groups: Option<(Record, Record)> = None;
    let mut override_record_parts: Option<(Record, bool, bool)> = None;
    if let Some(source) = &override_source {
        let (patched, added_ma, added_ap) =
            patch_armor_override_fields(&source.fields, fid_ma_kw, fid_ap_kw);
        let mut record = Record::new(b"ARMO", source.form_id)
            .flags(source.flags & !0x0004_0000)
            .form_version(source.form_version);
        for (sig, data) in &patched {
            record = record.field(sig, data);
        }
        override_record_parts = Some((record, added_ma, added_ap));
    } else {
        let edid_arma = format!("{editor_root}_ARMA");
        let edid_armo = format!("{editor_root}_ARMO");
        let edid_cobj = format!("{editor_root}_Recipe");
        let edid_category = format!("{editor_root}_RecipeCategory");

        let mut arma = Record::new(b"ARMA", fid_arma);
        let (sig, data) = zstring_field(b"EDID", &edid_arma, "armor addon editor ID")?;
        arma = arma.field(&sig, data);
        arma = arma.field(b"BOD2", 8u32.to_le_bytes());
        arma = arma.field(b"RNAM", HUMAN_RACE.to_le_bytes());
        arma = arma.field(b"DNAM", [0u8, 0, 0, 0, 2, 0, 0, 0x17, 0, 0, 0, 0]);
        let (sig, data) = zstring_field(b"MOD2", &model_male, "male model path")?;
        arma = arma.field(&sig, data).field(b"MO2T", fo4_model_extra_data());
        let (sig, data) = zstring_field(b"MOD3", &model_female, "female model path")?;
        arma = arma.field(&sig, data).field(b"MO3T", fo4_model_extra_data());
        if let Some(first_person) = &first_person_male {
            let (sig, data) = zstring_field(b"MOD4", first_person, "male first-person model path")?;
            arma = arma.field(&sig, data).field(b"MO4T", fo4_model_extra_data());
        }
        if let Some(first_person) = &first_person_female {
            let (sig, data) = zstring_field(b"MOD5", first_person, "female first-person model path")?;
            arma = arma.field(&sig, data).field(b"MO5T", fo4_model_extra_data());
        }

        let mut armo_keywords: Vec<u32> = ARMOR_KEYWORDS.to_vec();
        if workbench_prepared.is_some() {
            armo_keywords.push(fid_ma_kw);
        }
        let armo_attach_keywords: Vec<u32> = if workbench_prepared.is_some() {
            vec![fid_ap_kw]
        } else {
            ATTACH_KEYWORDS.to_vec()
        };
        let mut armo = Record::new(b"ARMO", fid_armo);
        let (sig, data) = zstring_field(b"EDID", &edid_armo, "armor editor ID")?;
        armo = armo.field(&sig, data);
        armo = armo.field(b"OBND", [0u8; 12]);
        armo = armo.field(b"PTRN", TRANS_ARMOR_TEMPLATE.to_le_bytes());
        let (sig, data) = zstring_field(b"FULL", name, "clothing name")?;
        armo = armo.field(&sig, data);
        let (sig, data) = zstring_field(b"MOD2", &model_male, "armor world model path")?;
        armo = armo.field(&sig, data).field(b"MO2T", fo4_model_extra_data());
        armo = armo.field(b"BOD2", spec.slot_mask.to_le_bytes());
        armo = armo.field(b"RNAM", HUMAN_RACE.to_le_bytes());
        armo = armo.field(b"KSIZ", (armo_keywords.len() as u32).to_le_bytes());
        let mut kwda = Vec::with_capacity(armo_keywords.len() * 4);
        for keyword in &armo_keywords {
            kwda.extend_from_slice(&keyword.to_le_bytes());
        }
        armo = armo.field(b"KWDA", kwda);
        armo = armo.field(b"DESC", [0u8]);
        armo = armo.field(b"INRD", INNR_CLOTHES.to_le_bytes());
        armo = armo.field(b"INDX", [0u8; 2]);
        armo = armo.field(b"MODL", fid_arma.to_le_bytes());
        let mut item_data = Vec::with_capacity(12);
        item_data.extend_from_slice(&spec.value.to_le_bytes());
        item_data.extend_from_slice(&spec.weight.to_le_bytes());
        item_data.extend_from_slice(&0u32.to_le_bytes());
        armo = armo.field(b"DATA", item_data);
        armo = armo.field(b"FNAM", [0u8; 8]);
        let mut appr = Vec::with_capacity(armo_attach_keywords.len() * 4);
        for keyword in &armo_attach_keywords {
            appr.extend_from_slice(&keyword.to_le_bytes());
        }
        armo = armo.field(b"APPR", appr);

        let mut cobj = Record::new(b"COBJ", fid_cobj);
        let (sig, data) = zstring_field(b"EDID", &edid_cobj, "recipe editor ID")?;
        cobj = cobj.field(&sig, data);
        let mut fvpa = Vec::with_capacity(components.len() * 8);
        for component in &components {
            if component.count == 0 {
                return Err(StudioError::Invalid(
                    "recipe component count must be at least 1".to_owned(),
                ));
            }
            fvpa.extend_from_slice(&component.form_id.to_le_bytes());
            fvpa.extend_from_slice(&component.count.to_le_bytes());
        }
        cobj = cobj.field(b"FVPA", fvpa);
        cobj = cobj.field(b"DESC", [0u8]);
        cobj = cobj.field(b"CNAM", fid_armo.to_le_bytes());
        cobj = cobj.field(b"BNAM", FO4_WORKBENCH_CHEMLAB.to_le_bytes());
        cobj = cobj.field(b"FNAM", fid_category.to_le_bytes());
        cobj = cobj.field(b"INTV", 1u32.to_le_bytes());

        let mut kywd = Record::new(b"KYWD", fid_category);
        let (sig, data) = zstring_field(b"EDID", &edid_category, "recipe category editor ID")?;
        kywd = kywd.field(&sig, data);
        kywd = kywd.field(b"CNAM", [0xFF, 0xFF, 0xFF, 0x00]);
        kywd = kywd.field(b"TNAM", 9u32.to_le_bytes());
        let (sig, data) = zstring_field(b"FULL", category_name, "recipe category name")?;
        kywd = kywd.field(&sig, data);

        kywd_group = kywd_group.record(kywd);
        cobj_group = cobj_group.record(cobj);
        new_item_groups = Some((armo, arma));
    }

    let mut workbench_groups: Vec<Group> = Vec::new();
    let mut workbench_report: Option<WorkbenchSkinReport> = None;
    if let Some((skin_name, attach_label, substitutions, skin_components)) = workbench_prepared {
        // MSWP: original -> replacement material pairs (paths relative to Data\Materials).
        let mut mswp = Record::new(b"MSWP", fid_mswp);
        let (sig, data) = zstring_field(b"EDID", &format!("{editor_root}_MSWP"), "MSWP editor ID")?;
        mswp = mswp.field(&sig, data);
        for pair in &substitutions {
            let (sig, data) = zstring_field(b"BNAM", &pair.original, "MSWP original material")?;
            mswp = mswp.field(&sig, data);
            let (sig, data) = zstring_field(b"SNAM", &pair.replacement, "MSWP replacement material")?;
            mswp = mswp.field(&sig, data);
        }
        let mut kywd_ap = Record::new(b"KYWD", fid_ap_kw);
        let (sig, data) = zstring_field(b"EDID", &format!("{editor_root}_ap_Skin"), "attach point editor ID")?;
        kywd_ap = kywd_ap.field(&sig, data);
        kywd_ap = kywd_ap.field(b"CNAM", [0xFF, 0xFF, 0xFF, 0x00]);
        kywd_ap = kywd_ap.field(b"TNAM", 2u32.to_le_bytes());
        let (sig, data) = zstring_field(b"FULL", &attach_label, "attach point label")?;
        kywd_ap = kywd_ap.field(&sig, data);
        let mut kywd_ma = Record::new(b"KYWD", fid_ma_kw);
        let (sig, data) = zstring_field(b"EDID", &format!("{editor_root}_ma_Skin"), "mod association editor ID")?;
        kywd_ma = kywd_ma.field(&sig, data);
        kywd_ma = kywd_ma.field(b"CNAM", [0xFF, 0xFF, 0xFF, 0x00]);
        kywd_ma = kywd_ma.field(b"TNAM", 5u32.to_le_bytes());
        let (sig, data) = zstring_field(b"FULL", &attach_label, "mod association label")?;
        kywd_ma = kywd_ma.field(&sig, data);
        kywd_group = kywd_group.record(kywd_ap).record(kywd_ma);

        let mut omod = Record::new(b"OMOD", fid_omod);
        let (sig, data) = zstring_field(b"EDID", &format!("{editor_root}_Skin_OMOD"), "OMOD editor ID")?;
        omod = omod.field(&sig, data);
        let (sig, data) = zstring_field(b"FULL", &skin_name, "skin name")?;
        omod = omod.field(&sig, data);
        let (sig, data) = zstring_field(b"DESC", "", "skin description")?;
        omod = omod.field(&sig, data);
        let mut omod_data: Vec<u8> = Vec::with_capacity(52);
        omod_data.extend_from_slice(&0u32.to_le_bytes()); // include count
        omod_data.extend_from_slice(&1u32.to_le_bytes()); // property count
        omod_data.extend_from_slice(&0u16.to_le_bytes()); // unknown bools
        omod_data.extend_from_slice(b"ARMO"); // target form type
        omod_data.push(0); // max rank
        omod_data.push(0); // level tier scaled offset
        omod_data.extend_from_slice(&fid_ap_kw.to_le_bytes()); // attach point
        omod_data.extend_from_slice(&0u32.to_le_bytes()); // attach parent slots count
        omod_data.extend_from_slice(&0u32.to_le_bytes()); // items count
        // Property: ValueType FormID,Int (4), Function ADD (2), Armor MaterialSwaps (13)
        omod_data.push(4);
        omod_data.extend_from_slice(&[0, 0, 0]);
        omod_data.push(2);
        omod_data.extend_from_slice(&[0, 0, 0]);
        omod_data.extend_from_slice(&13u16.to_le_bytes());
        omod_data.extend_from_slice(&[0, 0]);
        omod_data.extend_from_slice(&fid_mswp.to_le_bytes()); // Value 1: MSWP FormID
        omod_data.extend_from_slice(&0u32.to_le_bytes()); // Value 2: unused
        omod_data.extend_from_slice(&0.0f32.to_le_bytes()); // Step
        omod = omod.field(b"DATA", omod_data);
        omod = omod.field(b"MNAM", fid_ma_kw.to_le_bytes());

        let mut cobj_omod = Record::new(b"COBJ", fid_omod_cobj);
        let (sig, data) = zstring_field(b"EDID", &format!("{editor_root}_Skin_Recipe"), "skin recipe editor ID")?;
        cobj_omod = cobj_omod.field(&sig, data);
        if !skin_components.is_empty() {
            let mut fvpa = Vec::with_capacity(skin_components.len() * 8);
            for component in &skin_components {
                fvpa.extend_from_slice(&component.form_id.to_le_bytes());
                fvpa.extend_from_slice(&component.count.to_le_bytes());
            }
            cobj_omod = cobj_omod.field(b"FVPA", fvpa);
        }
        cobj_omod = cobj_omod.field(b"DESC", [0u8]);
        cobj_omod = cobj_omod.field(b"CNAM", fid_omod.to_le_bytes());
        cobj_omod = cobj_omod.field(b"INTV", 1u32.to_le_bytes());
        cobj_group = cobj_group.record(cobj_omod);

        workbench_groups.push(Group::top(b"MSWP").record(mswp));
        workbench_groups.push(Group::top(b"OMOD").record(omod));
        workbench_report = Some(WorkbenchSkinReport {
            skin_name,
            attach_point_label: attach_label,
            attach_point_keyword_form_id: fid_ap_kw,
            mod_association_keyword_form_id: fid_ma_kw,
            mswp_form_id: fid_mswp,
            omod_form_id: fid_omod,
            omod_recipe_form_id: fid_omod_cobj,
            substitutions,
            components: skin_components,
        });
    }

    let next_object_id = if workbench_report.is_some() { 0x080B } else { 0x0806 };
    let mut plugin = Plugin::new(Game::Fallout4)
        .light(spec.light)
        .master_flag(spec.light)
        .next_object_id(next_object_id);
    for master in &masters {
        plugin = plugin.master(master.as_str());
    }
    if let Some(author) = &spec.author {
        plugin = plugin.author(author);
    }
    if let Some(description) = &spec.description {
        plugin = plugin.description(description);
    }
    plugin = plugin.group(kywd_group);
    if let Some((override_record, _, _)) = override_record_parts.as_ref() {
        plugin = plugin.group(Group::top(b"ARMO").record(override_record.clone()));
    } else if let Some((armo, arma)) = new_item_groups {
        plugin = plugin
            .group(Group::top(b"ARMO").record(armo))
            .group(Group::top(b"ARMA").record(arma));
    }
    plugin = plugin.group(cobj_group);
    for group in workbench_groups {
        plugin = plugin.group(group);
    }
    let bytes = plugin
        .to_bytes()
        .map_err(|e| StudioError::Invalid(format!("clothing plugin write failed: {e}")))?;
    if let Some(parent) = out_path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::write(out_path, &bytes)?;
    let info = inspect_plugin(out_path)?;
    let armor_override_report = override_source.as_ref().map(|source| {
        let (added_ma, added_ap) = override_record_parts
            .as_ref()
            .map(|(_, added_ma, added_ap)| (*added_ma, *added_ap))
            .unwrap_or((false, false));
        ArmorOverrideReport {
            source_plugin: source.plugin_name.clone(),
            form_id: source.form_id,
            editor_id: source.editor_id.clone(),
            keywords_added: if added_ma { vec![fid_ma_kw] } else { Vec::new() },
            attach_point_keywords_added: if added_ap {
                vec![fid_ap_kw]
            } else {
                Vec::new()
            },
            preserved_fields: source.fields.len(),
        }
    });
    let report = ClothingPluginReport {
        path: out_path.display().to_string(),
        bytes: bytes.len(),
        is_master: info.is_master,
        is_light: info.is_light,
        masters: info.masters,
        full_name: name.to_owned(),
        editor_id: editor_root,
        model_male,
        model_female,
        first_person_male,
        first_person_female,
        armor_form_id: override_source
            .as_ref()
            .map(|source| source.form_id)
            .unwrap_or(fid_armo),
        armor_addon_form_id: if override_source.is_some() { 0 } else { fid_arma },
        recipe_form_id: if override_source.is_some() { 0 } else { fid_cobj },
        recipe_category_form_id: if override_source.is_some() { 0 } else { fid_category },
        station: "WorkbenchChemlab".to_owned(),
        station_form_id: FO4_WORKBENCH_CHEMLAB,
        components,
        record_signatures: info.record_signatures,
        warnings,
        workbench_skin: workbench_report,
        armor_override: armor_override_report,
    };
    Ok(report)
}

/// One subrecord to write into an override plugin.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct OverrideField {
    pub signature: String,
    pub data: Vec<u8>,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct OverridePluginReport {
    pub path: String,
    pub bytes: usize,
    pub is_master: bool,
    pub is_light: bool,
    pub masters: Vec<String>,
    pub signature: String,
    pub form_id: u32,
    pub field_count: usize,
    /// True when appending replaced an existing record with the same signature/FormID.
    #[serde(default)]
    pub replaced: bool,
    /// Total records in the written plugin after the operation.
    #[serde(default)]
    pub total_records: usize,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct EmptyPluginReport {
    pub path: String,
    pub bytes: usize,
    pub is_master: bool,
    pub is_light: bool,
    pub masters: Vec<String>,
}

fn override_output_light(out_path: &Path) -> Result<bool, StudioError> {
    let extension = out_path
        .extension()
        .and_then(|extension| extension.to_str())
        .map(str::to_ascii_lowercase)
        .unwrap_or_default();
    match extension.as_str() {
        "esp" => Ok(false),
        "esl" => Ok(true),
        _ => Err(StudioError::Invalid(format!(
            "override output must end in .esp or .esl (got '{}')",
            out_path.display()
        ))),
    }
}

fn override_record_from_fields(
    signature: &str,
    raw_form_id: u32,
    flags: u32,
    form_version: u16,
    fields: &[OverrideField],
) -> Result<esl_writer::Record, StudioError> {
    let signature: [u8; 4] = signature
        .as_bytes()
        .try_into()
        .map_err(|_| StudioError::Invalid("record signature is not 4 ASCII bytes".to_owned()))?;
    let mut record = esl_writer::Record::new(&signature, raw_form_id)
        .flags(flags & !0x0004_0000)
        .form_version(form_version);
    for field in fields {
        let field_sig: [u8; 4] = field
            .signature
            .as_bytes()
            .try_into()
            .map_err(|_| {
                StudioError::Invalid(format!(
                    "field signature '{}' is not 4 ASCII bytes",
                    field.signature
                ))
            })?;
        record = record.field(&field_sig, &field.data);
    }
    Ok(record)
}

fn write_plugin_bytes_atomic(out_path: &Path, bytes: &[u8]) -> Result<(), StudioError> {
    if let Some(parent) = out_path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let extension = out_path
        .extension()
        .and_then(|extension| extension.to_str())
        .map(str::to_ascii_lowercase)
        .unwrap_or_default();
    let temp = out_path.with_extension(format!("{extension}.tmp"));
    std::fs::write(&temp, bytes)?;
    std::fs::rename(&temp, out_path)?;
    Ok(())
}

/// Create a valid empty TES4 plugin with no masters or records. `.esl`
/// outputs are light masters, `.esp` outputs regular plugins.
pub fn write_empty_plugin(
    out_path: &Path,
    author: Option<&str>,
) -> Result<EmptyPluginReport, StudioError> {
    use esl_writer::{Game, Plugin};
    let light = override_output_light(out_path)?;
    let mut plugin = Plugin::new(Game::Fallout4)
        .light(light)
        .master_flag(light)
        .next_object_id(0x800);
    if let Some(author) = author.map(str::trim).filter(|author| !author.is_empty()) {
        plugin = plugin.author(author);
    }
    let bytes = plugin
        .to_bytes()
        .map_err(|error| StudioError::Invalid(format!("empty plugin write failed: {error}")))?;
    write_plugin_bytes_atomic(out_path, &bytes)?;
    let info = inspect_plugin(out_path)?;
    Ok(EmptyPluginReport {
        path: out_path.display().to_string(),
        bytes: bytes.len(),
        is_master: info.is_master,
        is_light: info.is_light,
        masters: info.masters,
    })
}

/// Append (or replace) one copied/edited record in an existing target plugin,
/// preserving its other records. The target must have compatible masters:
/// the source master list must be a prefix of the target master list (or the
/// target has no masters yet), so raw FormIDs stay valid without deep FormID
/// remapping inside subrecord payloads. Source-plugin-owned records require
/// that plugin to occupy the raw FormID's master slot or be appended at the
/// next slot.
// CTDA condition function index -> param1/param2 encoding (bit 0-1 param1,
// bit 2-3 param2): 0 = not a FormID, 1 = always FormID, 2 = reference-like
// (FormID unless the aliases/packdata flags in the CTDA type byte are set).
// Derived from the Fallout 4 condition function definitions (0..810 indices).
const CTDA_PARAM_KINDS: &[(u16, u8)] = &[
    (1, 2), (27, 2), (32, 2), (42, 2), (43, 2), (44, 2), (45, 2), (47, 1),
    (56, 1), (58, 1), (59, 1), (60, 9), (66, 2), (67, 1), (68, 1), (69, 1),
    (71, 1), (72, 1), (73, 1), (74, 1), (79, 2), (84, 1), (99, 2), (117, 1),
    (122, 2), (131, 1), (132, 2), (136, 2), (142, 1), (149, 1), (152, 1), (161, 2),
    (162, 2), (163, 1), (172, 2), (180, 6), (181, 4), (182, 1), (193, 1), (195, 1),
    (197, 1), (199, 1), (214, 1), (223, 1), (228, 1), (230, 9), (246, 1), (248, 1),
    (250, 1), (258, 6), (259, 2), (261, 2), (262, 1), (264, 1), (278, 1), (280, 5),
    (310, 1), (359, 1), (362, 1), (366, 1), (370, 2), (372, 1), (373, 1), (375, 1),
    (376, 1), (378, 2), (398, 1), (403, 2), (408, 2), (409, 1), (410, 5), (414, 2),
    (426, 1), (438, 2), (439, 1), (444, 1), (448, 1), (449, 2), (450, 1), (459, 1),
    (463, 2), (465, 1), (477, 2), (493, 1), (497, 1), (501, 1), (507, 1), (510, 1),
    (512, 2), (513, 2), (515, 2), (516, 2), (517, 2), (518, 2), (522, 2), (523, 2),
    (524, 2), (525, 2), (533, 1), (534, 1), (535, 1), (543, 1), (550, 1), (552, 1),
    (560, 1), (561, 1), (562, 1), (563, 1), (565, 1), (576, 4), (577, 10), (584, 2),
    (591, 5), (592, 5), (595, 1), (596, 4), (600, 4), (601, 4), (603, 6), (604, 4),
    (605, 4), (606, 5), (608, 4), (610, 4), (617, 1), (624, 2), (625, 1), (629, 1),
    (637, 1), (639, 2), (650, 6), (651, 1), (652, 2), (664, 1), (678, 2), (682, 1),
    (691, 1), (693, 1), (697, 1), (699, 1), (705, 2), (707, 1), (713, 1), (719, 2),
    (720, 2), (722, 1), (736, 1), (741, 1), (742, 1), (749, 1), (753, 2), (754, 2),
    (766, 1), (772, 2), (773, 2), (783, 1), (802, 2), (804, 2), (806, 2), (807, 2),
    (808, 2), (809, 2), (810, 2),
];

fn ctda_param_kinds(function: u16) -> u8 {
    CTDA_PARAM_KINDS
        .iter()
        .find(|(index, _)| *index == function)
        .map(|(_, kinds)| *kinds)
        .unwrap_or(0)
}

pub(crate) fn known_formid_offsets(record_signature: &str, field_signature: &str, data: &[u8]) -> Vec<usize> {
    let len = data.len();
    let single_if = |condition: bool| {
        if condition && len == 4 {
            vec![0]
        } else {
            Vec::new()
        }
    };
    if field_signature == "CTDA" && len >= 32 {
        let type_flags = data[0];
        let function = u16::from_le_bytes([data[8], data[9]]);
        let kinds = ctda_param_kinds(function);
        let flags_use_formid = type_flags & 0x02 == 0 && type_flags & 0x08 == 0;
        let mut offsets = Vec::new();
        if type_flags & 0x04 != 0 {
            offsets.push(4);
        }
        let param1 = kinds & 0x03;
        if param1 == 1 || (param1 == 2 && flags_use_formid) {
            offsets.push(12);
        }
        let param2 = (kinds >> 2) & 0x03;
        if param2 == 1 || (param2 == 2 && flags_use_formid) {
            offsets.push(16);
        }
        let run_on = u32::from_le_bytes([data[20], data[21], data[22], data[23]]);
        if run_on == 2 {
            offsets.push(24);
        }
        return offsets;
    }
    match field_signature {
        "KWDA" if len.is_multiple_of(4) => (0..len).step_by(4).collect(),
        "APPR" if len.is_multiple_of(4) => (0..len).step_by(4).collect(),
        "CNTO" if len.is_multiple_of(8) => (0..len).step_by(8).collect(),
        "DAMC" if len.is_multiple_of(8) => (0..len).step_by(8).collect(),
        "COED" if len >= 4 => vec![0],
        "EFID" | "FIMD" => single_if(true),
        "LNAM" if record_signature == "FLST" => single_if(true),
        _ => match record_signature {
            "COBJ" => match field_signature {
                "FVPA" if len.is_multiple_of(8) => (0..len).step_by(8).collect(),
                "FNAM" if len.is_multiple_of(4) => (0..len).step_by(4).collect(),
                "YNAM" | "ZNAM" | "CNAM" | "BNAM" | "ANAM" => single_if(true),
                _ => Vec::new(),
            },
            "MISC" => match field_signature {
                "YNAM" | "ZNAM" => single_if(true),
                "CVPA" if len.is_multiple_of(8) => (0..len).step_by(8).collect(),
                _ => Vec::new(),
            },
            "BOOK" => match field_signature {
                "YNAM" | "ZNAM" | "INAM" => single_if(true),
                "DNAM" if len >= 13 => vec![1],
                _ => Vec::new(),
            },
            "ALCH" => match field_signature {
                "YNAM" | "ZNAM" | "CUSD" => single_if(true),
                "ENIT" if len >= 20 => vec![8, 16],
                _ => Vec::new(),
            },
            "AMMO" => match field_signature {
                "YNAM" | "ZNAM" => single_if(true),
                "DNAM" if len >= 4 => vec![0],
                _ => Vec::new(),
            },
            "ARMO" => match field_signature {
                "YNAM" | "ZNAM" | "BIDS" | "BAMT" | "INRD" | "RNAM" => single_if(true),
                "KWDA" if len.is_multiple_of(4) => (0..len).step_by(4).collect(),
                _ => Vec::new(),
            },
            "ARMA" => match field_signature {
                "RNAM" | "NAM0" | "NAM1" | "NAM2" | "NAM3" | "SNDD" | "ONAM" | "MODL" => {
                    single_if(true)
                }
                _ => Vec::new(),
            },
            "WEAP" => match field_signature {
                "BIDS" | "BAMT" | "INRD" | "NNAM" | "WAMD" | "WZMD" | "CNAM" | "LNAM"
                | "INAM" | "YNAM" | "ZNAM" => single_if(true),
                "DNAM" if len >= 132 => vec![0, 40, 44, 73, 77, 81, 85, 89, 93, 97, 101],
                "FNAM" if len >= 41 => vec![29],
                "CRDT" if len >= 12 => vec![8],
                "DAMA" if len.is_multiple_of(8) => (0..len).step_by(8).collect(),
                _ => Vec::new(),
            },
            "STAT" => match field_signature {
                "DNAM" if len >= 8 => vec![4],
                _ => Vec::new(),
            },
            "LVLI" => match field_signature {
                "LVLG" => single_if(true),
                _ => Vec::new(),
            },
            "ACTI" => match field_signature {
                "SNAM" | "VNAM" | "WNAM" | "KNAM" => single_if(true),
                _ => Vec::new(),
            },
            "NPC_" => match field_signature {
                "RNAM" | "WNAM" | "ANAM" | "ATKR" | "SPOR" | "OCOR" | "GWOR" | "ECOR"
                | "FCPL" | "RCLR" | "CNAM" | "HCLF" | "BCLF" | "ZNAM" | "GNAM" | "CSCR"
                | "PFRN" | "DOFT" | "SOFT" | "DPLT" | "CRIF" | "FTST" | "INAM" | "VTCK"
                | "TPLT" | "LTPT" | "LTPC" => single_if(true),
                "PKID" if len.is_multiple_of(4) => (0..len).step_by(4).collect(),
                _ => Vec::new(),
            },
            "REFR" | "ACHR" => match field_signature {
                "NAME" | "XLCN" | "XLRL" | "XOWN" | "XEMI" | "XMBR" | "XLYR" | "XRFG"
                | "XLTW" | "XTNM" | "XASP" | "XMSP" | "XSPC" | "XLIB" | "XEZN" => single_if(true),
                "XESP" if len >= 4 => vec![0],
                "XLKR" if len >= 8 => vec![0, 4],
                "XAPR" if len >= 4 => vec![0],
                "XLOC" if len >= 8 => vec![4],
                "XNDP" if len >= 4 => vec![0],
                "XTEL" if len >= 36 => vec![0, 32],
                "XLRT" if len.is_multiple_of(4) => (0..len).step_by(4).collect(),
                _ => Vec::new(),
            },
            "WRLD" => match field_signature {
                "LTMP" | "XEZN" | "XLCN" | "CNAM" | "NAM2" | "NAM3" | "WNAM" => single_if(true),
                _ => Vec::new(),
            },
            "CELL" => match field_signature {
                "LTMP" | "XLCN" | "XOWN" | "XCWT" | "XILL" | "XCCM" | "XCAS" | "XEZN"
                | "XCMO" | "XCIM" | "XGDR" => single_if(true),
                "XILW" if len >= 4 => vec![0],
                "XCLR" | "XPRI" if len.is_multiple_of(4) => (0..len).step_by(4).collect(),
                "XCRI" if len >= 8 => {
                    let mesh_count =
                        u32::from_le_bytes([data[0], data[1], data[2], data[3]]) as usize;
                    let ref_count =
                        u32::from_le_bytes([data[4], data[5], data[6], data[7]]) as usize;
                    let offsets = 8usize.saturating_add(mesh_count.saturating_mul(4));
                    if offsets
                        .checked_add(ref_count.saturating_mul(8))
                        .is_some_and(|end| end <= len)
                    {
                        (0..ref_count)
                            .map(|index| offsets + index * 8)
                            .collect()
                    } else {
                        Vec::new()
                    }
                }
                _ => Vec::new(),
            },
            "FURN" => match field_signature {
                "WNAM" => single_if(true),
                _ => Vec::new(),
            },
            "CONT" => match field_signature {
                "SNAM" | "QNAM" | "TNAM" | "ONAM" => single_if(true),
                _ => Vec::new(),
            },
            _ => Vec::new(),
        },
    }
}

fn remap_fields_formid_references(
    record_signature: &str,
    fields: &[OverrideField],
    changed_slots: &[(usize, usize, Vec<u32>)],
) -> Result<Vec<OverrideField>, String> {
    let sets: Vec<(u8, u8, HashSet<u32>)> = changed_slots
        .iter()
        .map(|(old_slot, new_slot, ids)| {
            (
                *old_slot as u8,
                *new_slot as u8,
                ids.iter().copied().collect(),
            )
        })
        .collect();
    let mut remapped = fields.to_vec();
    for field in &mut remapped {
        let offsets = known_formid_offsets(record_signature, &field.signature, &field.data);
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
            let Some((_, new_slot, ids)) =
                sets.iter().find(|(candidate, _, _)| *candidate == old_slot)
            else {
                continue;
            };
            if ids.contains(&(value & 0x00FF_FFFF)) {
                let updated = ((u32::from(*new_slot)) << 24) | (value & 0x00FF_FFFF);
                field.data[offset..offset + 4].copy_from_slice(&updated.to_le_bytes());
            }
        }
    }
    for (old_slot, _, ids) in changed_slots {
        if let Some(field) = fields_reference_master_slot(&remapped, *old_slot as u8, ids) {
            return Err(format!(
                "field {} still contains FormID references to remapped source master slot {}; deep FormID remapping inside that subrecord is not implemented yet",
                field, old_slot
            ));
        }
    }
    Ok(remapped)
}

fn fields_reference_master_slot(
    fields: &[OverrideField],
    slot: u8,
    ids: &[u32],
) -> Option<String> {
    if ids.is_empty() {
        return None;
    }
    let id_set: HashSet<u32> = ids.iter().copied().collect();
    for field in fields {
        if field.data.len() < 4 {
            continue;
        }
        for window in field.data.windows(4) {
            let value = u32::from_le_bytes([window[0], window[1], window[2], window[3]]);
            if value >> 24 == u32::from(slot)
                && id_set.contains(&(value & 0x00FF_FFFF))
            {
                return Some(field.signature.clone());
            }
        }
    }
    None
}

pub fn append_record_override_plugin(
    target_plugin: &Path,
    source_plugin: &Path,
    source_offset: u64,
    flags: u32,
    fields: &[OverrideField],
    author: Option<&str>,
) -> Result<OverridePluginReport, StudioError> {
    use esl_writer::{Game, Group, Plugin};
    let target_header = modsmith_core::records::read_plugin_header(target_plugin)
        .map_err(|error| StudioError::Invalid(error.to_string()))?;
    let raw = modsmith_core::records::read_raw_record(source_plugin, source_offset)
        .map_err(|error| StudioError::Invalid(error.to_string()))?;
    let source_header = modsmith_core::records::read_plugin_header(source_plugin)
        .map_err(|error| StudioError::Invalid(error.to_string()))?;
    let source_name = source_plugin
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or_else(|| StudioError::Invalid("source plugin has no filename".to_owned()))?
        .to_owned();
    let light = override_output_light(target_plugin)?;
    let high = (raw.raw_form_id >> 24) as usize;
    if high == 0xFE {
        return Err(StudioError::Invalid(
            "copying records with raw 0xFE light-master FormIDs is not supported yet".to_owned(),
        ));
    }
    let existing = modsmith_core::records::read_plugin_records(target_plugin)
        .map_err(|error| StudioError::Invalid(error.to_string()))?;
    let source_masters = source_header.masters.clone();
    if high > source_masters.len() {
        return Err(StudioError::Invalid(format!(
            "record FormID {:08X} references master index {} but '{}' has only {} master(s)",
            raw.raw_form_id,
            high,
            source_name,
            source_masters.len()
        )));
    }
    let old_target_master_count = target_header.masters.len();
    let mut masters = target_header.masters.clone();
    let mut source_slot_target: Vec<usize> = Vec::with_capacity(source_masters.len());
    for master in &source_masters {
        if let Some(position) = masters
            .iter()
            .position(|existing| existing.eq_ignore_ascii_case(master))
        {
            source_slot_target.push(position);
        } else {
            source_slot_target.push(masters.len());
            masters.push(master.clone());
        }
    }
    let source_self_target = if high == source_masters.len() {
        if let Some(position) = masters
            .iter()
            .position(|master| master.eq_ignore_ascii_case(&source_name))
        {
            position
        } else {
            let position = masters.len();
            masters.push(source_name.clone());
            position
        }
    } else {
        0
    };
    if masters.len() > old_target_master_count {
        // Adding any master at the end would collide with record FormIDs owned
        // by the target plugin itself (for example newly created records).
        let own_slot = old_target_master_count as u32;
        if existing
            .iter()
            .any(|(_, record)| record.raw_form_id >> 24 >= own_slot)
        {
            return Err(StudioError::Invalid(format!(
                "cannot extend target master list for '{}': target plugin contains its own/new records at slot {}; finalize the master list before creating new records",
                source_name, own_slot
            )));
        }
    }
    if masters.len() > 0xFE {
        return Err(StudioError::Invalid(
            "too many master files for a Fallout 4 plugin".to_owned(),
        ));
    }
    let target_high = if high < source_masters.len() {
        source_slot_target[high]
    } else {
        source_self_target
    };
    let written_form_id =
        ((target_high as u32) << 24) | (raw.raw_form_id & 0x00FF_FFFF);

    // When a source master index changes in the target, remap known FormID
    // fields and then verify at every byte offset that no reference to the old
    // slot/object IDs remains. Unknown layouts are refused instead of guessed.
    let mut remapped_slots: Vec<(usize, usize, Vec<u32>)> = Vec::new();
    for (source_index, target_index) in source_slot_target.iter().enumerate() {
        if source_index == *target_index {
            continue;
        }
        let master_name = &source_masters[source_index];
        let parent = source_plugin.parent().ok_or_else(|| {
            StudioError::Invalid("source plugin has no parent directory".to_owned())
        })?;
        let master_path = parent.join(master_name);
        if !master_path.is_file() {
            return Err(StudioError::Invalid(format!(
                "cannot merge record from '{}': master '{}' was not found next to it to verify embedded FormIDs for remapped master slot {}",
                source_name, master_name, source_index
            )));
        }
        let ids = modsmith_core::records::plugin_record_form_ids(&master_path)
            .map_err(|error| StudioError::Invalid(error.to_string()))?;
        remapped_slots.push((source_index, *target_index, ids));
    }
    let source_name_target_position = masters
        .iter()
        .position(|master| master.eq_ignore_ascii_case(&source_name));
    let source_self_ids =
        modsmith_core::records::plugin_record_form_ids(source_plugin)
            .map_err(|error| StudioError::Invalid(error.to_string()))?;
    match source_name_target_position {
        Some(target_position) if target_position != source_masters.len() => {
            remapped_slots.push((source_masters.len(), target_position, source_self_ids));
        }
        None => {
            if let Some(field) = fields_reference_master_slot(
                fields,
                source_masters.len() as u8,
                &source_self_ids,
            ) {
                return Err(StudioError::Invalid(format!(
                    "cannot append record from '{}' to '{}': field {} references the source plugin's own forms; add the source plugin as a master first",
                    source_name,
                    target_plugin.display(),
                    field
                )));
            }
        }
        _ => {}
    }
    let remapped_fields = if remapped_slots.is_empty() {
        fields.to_vec()
    } else {
        remap_fields_formid_references(&raw.signature, fields, &remapped_slots).map_err(
            |error| {
                StudioError::Invalid(format!(
                    "cannot append record from '{}' to '{}': {}",
                    source_name,
                    target_plugin.display(),
                    error
                ))
            },
        )?
    };
    let mut replaced = false;
    let mut groups: BTreeMap<String, Vec<esl_writer::Record>> = BTreeMap::new();
    for (_offset, record) in existing {
        if record.signature == raw.signature && record.raw_form_id == written_form_id {
            replaced = true;
            continue;
        }
        let converted: Vec<OverrideField> = record
            .fields
            .iter()
            .map(|field| OverrideField {
                signature: field.signature.clone(),
                data: field.data.clone(),
            })
            .collect();
        let built = override_record_from_fields(
            &record.signature,
            record.raw_form_id,
            record.flags,
            record.form_version,
            &converted,
        )?;
        groups.entry(record.signature).or_default().push(built);
    }
    let new_record = override_record_from_fields(
        &raw.signature,
        written_form_id,
        flags,
        raw.form_version,
        &remapped_fields,
    )?;
    groups
        .entry(raw.signature.clone())
        .or_default()
        .push(new_record);
    let total_records = groups.values().map(Vec::len).sum();
    let mut plugin = Plugin::new(Game::Fallout4)
        .light(light)
        .master_flag(light || target_header.is_master)
        .next_object_id(target_header.next_object_id.max(1));
    for master in &masters {
        plugin = plugin.master(master.as_str());
    }
    if let Some(author) = author.map(str::trim).filter(|author| !author.is_empty()) {
        plugin = plugin.author(author);
    }
    for (signature, records) in groups {
        let sig: [u8; 4] = signature
            .as_bytes()
            .try_into()
            .map_err(|_| StudioError::Invalid("record signature is not 4 ASCII bytes".to_owned()))?;
        let mut group = Group::top(&sig);
        for record in records {
            group = group.record(record);
        }
        plugin = plugin.group(group);
    }
    let bytes = plugin
        .to_bytes()
        .map_err(|error| StudioError::Invalid(format!("base plugin write failed: {error}")))?;
    write_plugin_bytes_atomic(target_plugin, &bytes)?;
    let info = inspect_plugin(target_plugin)?;
    Ok(OverridePluginReport {
        path: target_plugin.display().to_string(),
        bytes: bytes.len(),
        is_master: info.is_master,
        is_light: info.is_light,
        masters: info.masters,
        signature: raw.signature,
        form_id: written_form_id,
        field_count: fields.len(),
        replaced,
        total_records,
    })
}

/// Append a brand-new record owned by `target_plugin`, allocating the next
/// object ID from its HEDR and writing it at the plugin's own master slot.
/// The target must already have a fixed master list (at least one master) and
/// must not later gain new master slots, because its own records occupy the
/// slot at `masters.len()`.
pub fn write_new_record_to_plugin(
    target_plugin: &Path,
    signature: &str,
    editor_id: Option<&str>,
    flags: u32,
    fields: &[OverrideField],
    author: Option<&str>,
) -> Result<OverridePluginReport, StudioError> {
    use esl_writer::{Game, Group, Plugin, Record};
    let target_header = modsmith_core::records::read_plugin_header(target_plugin)
        .map_err(|error| StudioError::Invalid(error.to_string()))?;
    if target_header.masters.is_empty() {
        return Err(StudioError::Invalid(
            "target base plugin has no masters yet; append at least one override record first so the master list is fixed before creating new records"
                .to_owned(),
        ));
    }
    let signature_trimmed = signature.trim();
    if signature_trimmed.len() != 4
        || !signature_trimmed.is_ascii()
        || !signature_trimmed
            .bytes()
            .all(|byte| (0x20..=0x7E).contains(&byte))
    {
        return Err(StudioError::Invalid(format!(
            "record signature must be exactly 4 printable ASCII bytes (got '{signature}')"
        )));
    }
    if signature_trimmed.eq_ignore_ascii_case("XXXX") {
        return Err(StudioError::Invalid(
            "XXXX is reserved and cannot be a record signature".to_owned(),
        ));
    }
    let signature_bytes: [u8; 4] = signature_trimmed
        .as_bytes()
        .try_into()
        .map_err(|_| StudioError::Invalid("record signature is not 4 ASCII bytes".to_owned()))?;
    let light = override_output_light(target_plugin)?;
    let existing = modsmith_core::records::read_plugin_records(target_plugin)
        .map_err(|error| StudioError::Invalid(error.to_string()))?;
    let own_slot = u32::try_from(target_header.masters.len())
        .map_err(|_| StudioError::Invalid("master list too large".to_owned()))?;
    if own_slot >= 0xFE {
        return Err(StudioError::Invalid(
            "too many master files to allocate a new record slot".to_owned(),
        ));
    }
    let object_mask = if light { 0x0FFF } else { 0x00FF_FFFF };
    let existing_max = existing
        .iter()
        .filter(|(_, record)| record.raw_form_id >> 24 == own_slot)
        .map(|(_, record)| record.raw_form_id & object_mask)
        .filter(|object_id| *object_id >= 0x800)
        .max();
    let header_next = target_header.next_object_id & object_mask;
    let mut object_id = if header_next >= 0x800 {
        header_next
    } else {
        existing_max
            .map(|value| value.saturating_add(1))
            .unwrap_or(0x800)
            .max(0x800)
    };
    if let Some(existing_max) = existing_max {
        object_id = object_id.max(existing_max.saturating_add(1));
    }
    if object_id > object_mask {
        object_id = 0x800;
    }
    let mut form_id = (own_slot << 24) | object_id;
    let mut attempts = 0u32;
    let range = object_mask - 0x800 + 1;
    while existing
        .iter()
        .any(|(_, record)| record.signature == signature_trimmed && record.raw_form_id == form_id)
    {
        attempts += 1;
        if attempts >= range {
            return Err(StudioError::Invalid(
                "no free FormID available in target plugin".to_owned(),
            ));
        }
        object_id += 1;
        if object_id > object_mask {
            object_id = 0x800;
        }
        form_id = (own_slot << 24) | object_id;
    }
    let next_object_id = if object_id + 1 > object_mask {
        0x800
    } else {
        object_id + 1
    };
    let mut record_fields: Vec<OverrideField> = Vec::new();
    let trimmed_editor_id = editor_id.map(str::trim).filter(|value| !value.is_empty());
    if let Some(editor_id) = trimmed_editor_id {
        if editor_id.bytes().any(|byte| !(0x20..=0x7E).contains(&byte)) {
            return Err(StudioError::Invalid(
                "Editor ID must contain printable ASCII characters only".to_owned(),
            ));
        }
        let mut data = editor_id.as_bytes().to_vec();
        data.push(0);
        record_fields.push(OverrideField {
            signature: "EDID".to_owned(),
            data,
        });
    }
    for field in fields {
        if trimmed_editor_id.is_some() && field.signature == "EDID" {
            continue;
        }
        record_fields.push(field.clone());
    }
    let mut groups: BTreeMap<String, Vec<Record>> = BTreeMap::new();
    for (_offset, record) in existing {
        let converted: Vec<OverrideField> = record
            .fields
            .iter()
            .map(|field| OverrideField {
                signature: field.signature.clone(),
                data: field.data.clone(),
            })
            .collect();
        let built = override_record_from_fields(
            &record.signature,
            record.raw_form_id,
            record.flags,
            record.form_version,
            &converted,
        )?;
        groups.entry(record.signature).or_default().push(built);
    }
    let mut new_record = Record::new(&signature_bytes, form_id).flags(flags & !0x0004_0000);
    for field in &record_fields {
        let field_sig: [u8; 4] = field
            .signature
            .as_bytes()
            .try_into()
            .map_err(|_| {
                StudioError::Invalid(format!(
                    "field signature '{}' is not 4 ASCII bytes",
                    field.signature
                ))
            })?;
        if &field_sig == b"XXXX" {
            return Err(StudioError::Invalid(
                "XXXX is reserved and managed automatically for large fields".to_owned(),
            ));
        }
        new_record = new_record.field(&field_sig, &field.data);
    }
    groups
        .entry(signature_trimmed.to_owned())
        .or_default()
        .push(new_record);
    let total_records = groups.values().map(Vec::len).sum();
    let mut plugin = Plugin::new(Game::Fallout4)
        .light(light)
        .master_flag(light || target_header.is_master)
        .next_object_id(next_object_id);
    for master in &target_header.masters {
        plugin = plugin.master(master.as_str());
    }
    if let Some(author) = author.map(str::trim).filter(|author| !author.is_empty()) {
        plugin = plugin.author(author);
    }
    for (group_signature, records) in groups {
        let sig: [u8; 4] = group_signature
            .as_bytes()
            .try_into()
            .map_err(|_| StudioError::Invalid("record signature is not 4 ASCII bytes".to_owned()))?;
        let mut group = Group::top(&sig);
        for record in records {
            group = group.record(record);
        }
        plugin = plugin.group(group);
    }
    let bytes = plugin
        .to_bytes()
        .map_err(|error| StudioError::Invalid(format!("base plugin write failed: {error}")))?;
    write_plugin_bytes_atomic(target_plugin, &bytes)?;
    let info = inspect_plugin(target_plugin)?;
    Ok(OverridePluginReport {
        path: target_plugin.display().to_string(),
        bytes: bytes.len(),
        is_master: info.is_master,
        is_light: info.is_light,
        masters: info.masters,
        signature: signature_trimmed.to_owned(),
        form_id,
        field_count: record_fields.len(),
        replaced: false,
        total_records,
    })
}

/// Remove any provably-unused masters (including non-trailing) when all
/// higher-master references can be remapped safely through known FormID field
/// layouts and a full byte-offset verification. If an unknown/nested layout
/// still references a shifted master, falls back to the safe trailing-only
/// cleanup. Never guesses byte positions.
pub fn clean_plugin_masters_full(
    source_path: &Path,
    output_path: &Path,
    master_paths: &BTreeMap<String, PathBuf>,
) -> Result<modsmith_core::records::MasterCleanupReport, StudioError> {
    use esl_writer::{Game, Group, Plugin};
    let fallback = |error: StudioError| -> Result<modsmith_core::records::MasterCleanupReport, StudioError> {
        let _ = error;
        modsmith_core::records::clean_plugin_masters(source_path, output_path, master_paths)
            .map_err(|error| StudioError::Invalid(error.to_string()))
    };
    let header = modsmith_core::records::read_plugin_header(source_path)
        .map_err(|error| StudioError::Invalid(error.to_string()))?;
    let records = modsmith_core::records::read_plugin_records(source_path)
        .map_err(|error| StudioError::Invalid(error.to_string()))?;
    let masters = header.masters.clone();
    let source_bytes_len = std::fs::metadata(source_path)?.len() as usize;
    let lowered_paths: BTreeMap<String, PathBuf> = master_paths
        .iter()
        .map(|(name, path)| (name.to_ascii_lowercase(), path.clone()))
        .collect();
    let mut master_ids: Vec<Vec<u32>> = Vec::with_capacity(masters.len());
    let mut id_sets: Vec<Option<HashSet<u32>>> = Vec::with_capacity(masters.len());
    for name in &masters {
        let path = lowered_paths
            .get(&name.to_ascii_lowercase())
            .cloned()
            .or_else(|| {
                source_path
                    .parent()
                    .map(|parent| parent.join(name))
                    .filter(|candidate| candidate.is_file())
            });
        if let Some(path) = path.filter(|candidate| candidate.is_file()) {
            let ids = modsmith_core::records::plugin_record_form_ids(&path)
                .map_err(|error| StudioError::Invalid(error.to_string()))?;
            let set: HashSet<u32> = ids.iter().copied().collect();
            master_ids.push(ids);
            id_sets.push(Some(set));
        } else {
            master_ids.push(Vec::new());
            id_sets.push(None);
        }
    }
    let mut used = vec![false; masters.len()];
    for (_, record) in &records {
        let high = (record.raw_form_id >> 24) as usize;
        if high < used.len() {
            used[high] = true;
        }
    }
    for (_, record) in &records {
        for field in &record.fields {
            let data = &field.data;
            if data.len() < 4 {
                continue;
            }
            for window in data.windows(4) {
                let high = window[3] as usize;
                if high >= used.len() || used[high] {
                    continue;
                }
                let Some(set) = &id_sets[high] else {
                    continue;
                };
                let value = u32::from_le_bytes([window[0], window[1], window[2], window[3]]);
                if set.contains(&(value & 0x00FF_FFFF)) {
                    used[high] = true;
                }
            }
        }
    }
    for (index, set) in id_sets.iter().enumerate() {
        if set.is_none() {
            // Unknown master file: keep it rather than guessing it is unused.
            used[index] = true;
        }
    }
    let removed_indices: Vec<usize> = (0..masters.len()).filter(|index| !used[*index]).collect();
    if removed_indices.is_empty() {
        let bytes = std::fs::read(source_path)?;
        if let Some(parent) = output_path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::write(output_path, &bytes)?;
        return Ok(modsmith_core::records::MasterCleanupReport {
            source_plugin: source_path.display().to_string(),
            output_plugin: output_path.display().to_string(),
            bytes_before: source_bytes_len,
            bytes_after: bytes.len(),
            removed_masters: Vec::new(),
            remaining_masters: masters,
            skipped_unused_masters: Vec::new(),
        });
    }
    let mut new_masters: Vec<String> = Vec::new();
    let mut new_index_map: Vec<Option<usize>> = vec![None; masters.len() + 1];
    for (index, name) in masters.iter().enumerate() {
        if used[index] {
            let new_index = new_masters.len();
            new_masters.push(name.clone());
            new_index_map[index] = Some(new_index);
        }
    }
    let own_slot_old = masters.len();
    let own_slot_new = new_masters.len();
    let own_ids = modsmith_core::records::plugin_record_form_ids(source_path)
        .map_err(|error| StudioError::Invalid(error.to_string()))?;
    let mut changed_slots: Vec<(usize, usize, Vec<u32>)> = Vec::new();
    for old_index in 0..masters.len() {
        if let Some(new_index) = new_index_map[old_index]
            && new_index != old_index
        {
            changed_slots.push((old_index, new_index, master_ids[old_index].clone()));
        }
    }
    if own_slot_new != own_slot_old {
        changed_slots.push((own_slot_old, own_slot_new, own_ids));
    }
    let build = (|| -> Result<Vec<u8>, StudioError> {
        let mut groups: BTreeMap<String, Vec<esl_writer::Record>> = BTreeMap::new();
        for (_, record) in &records {
            let old_high = (record.raw_form_id >> 24) as usize;
            let new_high = if old_high == own_slot_old {
                own_slot_new
            } else {
                new_index_map
                    .get(old_high)
                    .and_then(|value| *value)
                    .ok_or_else(|| {
                        StudioError::Invalid(format!(
                            "record {} references removed master slot {}",
                            record.signature, old_high
                        ))
                    })?
            };
            let new_form_id = ((new_high as u32) << 24) | (record.raw_form_id & 0x00FF_FFFF);
            let converted: Vec<OverrideField> = record
                .fields
                .iter()
                .map(|field| OverrideField {
                    signature: field.signature.clone(),
                    data: field.data.clone(),
                })
                .collect();
            let remapped = if changed_slots.is_empty() {
                converted
            } else {
                remap_fields_formid_references(&record.signature, &converted, &changed_slots)
                    .map_err(StudioError::Invalid)?
            };
            let built = override_record_from_fields(
                &record.signature,
                new_form_id,
                record.flags,
                record.form_version,
                &remapped,
            )?;
            groups.entry(record.signature.clone()).or_default().push(built);
        }
        let mut plugin = Plugin::new(Game::Fallout4)
            .light(header.is_light)
            .master_flag(header.is_master)
            .next_object_id(header.next_object_id.max(1));
        for master in &new_masters {
            plugin = plugin.master(master.as_str());
        }
        if let Some(author) = header.author.as_deref().map(str::trim).filter(|v| !v.is_empty()) {
            plugin = plugin.author(author);
        }
        if let Some(description) = header
            .description
            .as_deref()
            .map(str::trim)
            .filter(|v| !v.is_empty())
        {
            plugin = plugin.description(description);
        }
        for (signature, records) in groups {
            let sig: [u8; 4] = signature
                .as_bytes()
                .try_into()
                .map_err(|_| StudioError::Invalid("record signature is not 4 ASCII bytes".to_owned()))?;
            let mut group = Group::top(&sig);
            for record in records {
                group = group.record(record);
            }
            plugin = plugin.group(group);
        }
        plugin
            .to_bytes()
            .map_err(|error| StudioError::Invalid(format!("clean-masters rebuild failed: {error}")))
    })();
    let output_bytes = match build {
        Ok(bytes) => bytes,
        Err(error) => return fallback(error),
    };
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
    std::fs::write(&temp, &output_bytes)?;
    std::fs::rename(&temp, output_path)?;
    Ok(modsmith_core::records::MasterCleanupReport {
        source_plugin: source_path.display().to_string(),
        output_plugin: output_path.display().to_string(),
        bytes_before: source_bytes_len,
        bytes_after: output_bytes.len(),
        removed_masters: removed_indices
            .iter()
            .map(|index| masters[*index].clone())
            .collect(),
        remaining_masters: new_masters,
        skipped_unused_masters: Vec::new(),
    })
}

/// Create a Fallout 4 override plugin containing a single copied record.
/// Source record data is read through `modsmith_core::records` (compressed
/// records are decompressed and written uncompressed). `fields` replace the
/// record's subrecords while preserving their order. The output format is
/// chosen from `out_path`: `.esp` (regular plugin) or `.esl` (light master).
pub fn write_record_override_plugin(
    source_plugin: &Path,
    source_offset: u64,
    out_path: &Path,
    flags: u32,
    fields: &[OverrideField],
    author: Option<&str>,
) -> Result<OverridePluginReport, StudioError> {
    use esl_writer::{Game, Group, Plugin, Record};

    let raw = modsmith_core::records::read_raw_record(source_plugin, source_offset)
        .map_err(|error| StudioError::Invalid(error.to_string()))?;
    let header = modsmith_core::records::read_plugin_header(source_plugin)
        .map_err(|error| StudioError::Invalid(error.to_string()))?;
    let source_name = source_plugin
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or_else(|| StudioError::Invalid("source plugin has no filename".to_owned()))?
        .to_owned();
    let mut masters = header.masters.clone();
    let high = (raw.raw_form_id >> 24) as usize;
    if high == 0xFE {
        return Err(StudioError::Invalid(
            "copying records owned by a light (ESL) plugin is not supported yet".to_owned(),
        ));
    }
    if high < masters.len() {
        // Master-owned record: keep the source master list and raw FormID.
    } else if high == masters.len() {
        // Record owned by the source plugin: add it as a master so the same
        // FormID index stays valid (references inside the record also match).
        if !masters
            .iter()
            .any(|master| master.eq_ignore_ascii_case(&source_name))
        {
            masters.push(source_name.clone());
        }
    } else {
        return Err(StudioError::Invalid(format!(
            "record FormID {:08X} references master index {} but '{}' has only {} master(s)",
            raw.raw_form_id,
            high,
            source_name,
            masters.len()
        )));
    }
    if masters.len() > 0xFE {
        return Err(StudioError::Invalid(
            "too many master files for a Fallout 4 plugin".to_owned(),
        ));
    }
    let extension = out_path
        .extension()
        .and_then(|extension| extension.to_str())
        .map(str::to_ascii_lowercase)
        .unwrap_or_default();
    let light = match extension.as_str() {
        "esp" => false,
        "esl" => true,
        _ => {
            return Err(StudioError::Invalid(format!(
                "override output must end in .esp or .esl (got '{}')",
                out_path.display()
            )));
        }
    };
    let signature: [u8; 4] = raw
        .signature
        .as_bytes()
        .try_into()
        .map_err(|_| StudioError::Invalid("source record signature is not 4 ASCII bytes".to_owned()))?;
    let mut record = Record::new(&signature, raw.raw_form_id)
        .flags(flags & !0x0004_0000)
        .form_version(raw.form_version);
    for field in fields {
        let field_sig: [u8; 4] = field
            .signature
            .as_bytes()
            .try_into()
            .map_err(|_| {
                StudioError::Invalid(format!(
                    "field signature '{}' is not 4 ASCII bytes",
                    field.signature
                ))
            })?;
        record = record.field(&field_sig, &field.data);
    }
    let group = Group::top(&signature).record(record);
    let mut plugin = Plugin::new(Game::Fallout4)
        .light(light)
        .master_flag(light)
        .next_object_id(1);
    for master in &masters {
        plugin = plugin.master(master.as_str());
    }
    if let Some(author) = author.map(str::trim).filter(|author| !author.is_empty()) {
        plugin = plugin.author(author);
    }
    plugin = plugin.group(group);
    let bytes = plugin
        .to_bytes()
        .map_err(|error| StudioError::Invalid(format!("override plugin write failed: {error}")))?;
    if let Some(parent) = out_path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let temp = out_path.with_extension(format!("{}.tmp", extension));
    std::fs::write(&temp, &bytes)?;
    std::fs::rename(&temp, out_path)?;
    let info = inspect_plugin(out_path)?;
    Ok(OverridePluginReport {
        path: out_path.display().to_string(),
        bytes: bytes.len(),
        is_master: info.is_master,
        is_light: info.is_light,
        masters: info.masters,
        signature: raw.signature,
        form_id: raw.raw_form_id,
        field_count: fields.len(),
        replaced: false,
        total_records: 1,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clothing_plugin_has_arma_armo_and_chem_recipe() {
        let tmp = std::env::temp_dir().join(format!("modsmith-clothing-test-{}.esl", std::process::id()));
        let mut spec = ClothingPluginSpec::new("My Mashup Outfit", r"Meshes\Armor\MyOutfit\outfit.nif");
        spec.weight = 1.5;
        spec.value = 75;
        spec.first_person_male = Some(r"Meshes\Armor\MyOutfit\outfit_1st.nif".to_owned());
        spec.first_person_female = Some(r"Meshes\Armor\MyOutfit\outfit_1st_f.nif".to_owned());
        let report = write_clothing_plugin(&tmp, &spec).unwrap();
        assert!(report.is_light && report.is_master);
        assert_eq!(report.masters, vec!["Fallout4.esm".to_owned()]);
        assert_eq!(report.model_male, r"Armor\MyOutfit\outfit.nif");
        assert_eq!(report.model_female, report.model_male);
        assert_eq!(report.first_person_male.as_deref(), Some(r"Armor\MyOutfit\outfit_1st.nif"));
        assert_eq!(
            report.first_person_female.as_deref(),
            Some(r"Armor\MyOutfit\outfit_1st_f.nif")
        );
        assert!(report.warnings.is_empty());
        assert_eq!(report.station_form_id, FO4_WORKBENCH_CHEMLAB);
        assert_eq!(report.record_signatures.get("ARMA"), Some(&1));
        assert_eq!(report.record_signatures.get("ARMO"), Some(&1));
        assert_eq!(report.record_signatures.get("COBJ"), Some(&1));
        assert_eq!(report.record_signatures.get("KYWD"), Some(&1));

        let armos = dump_plugin_records(&tmp, "ARMO", 1).unwrap();
        let fields = &armos[0].fields;
        let full = fields.iter().find(|f| f.signature == "FULL").unwrap();
        assert_eq!(full.text.as_deref(), Some("My Mashup Outfit"));
        let modl = fields.iter().find(|f| f.signature == "MODL").unwrap();
        assert_eq!(modl.hex, "01 08 00 01");
        let mod2 = fields.iter().find(|f| f.signature == "MOD2").unwrap();
        assert_eq!(mod2.text.as_deref(), Some(r"Armor\MyOutfit\outfit.nif"));

        let armas = dump_plugin_records(&tmp, "ARMA", 1).unwrap();
        let arma_fields = &armas[0].fields;
        assert_eq!(
            arma_fields
                .iter()
                .find(|f| f.signature == "MOD4")
                .and_then(|f| f.text.as_deref()),
            Some(r"Armor\MyOutfit\outfit_1st.nif")
        );
        assert_eq!(
            arma_fields
                .iter()
                .find(|f| f.signature == "MOD5")
                .and_then(|f| f.text.as_deref()),
            Some(r"Armor\MyOutfit\outfit_1st_f.nif")
        );
        assert!(arma_fields.iter().any(|f| f.signature == "MO4T"));
        assert!(arma_fields.iter().any(|f| f.signature == "MO5T"));

        let cobj = dump_plugin_records(&tmp, "COBJ", 1).unwrap();
        let fields = &cobj[0].fields;
        let bnam = fields.iter().find(|f| f.signature == "BNAM").unwrap();
        assert_eq!(bnam.hex, "58 21 10 00");
        let cnam = fields.iter().find(|f| f.signature == "CNAM").unwrap();
        assert_eq!(cnam.hex, "02 08 00 01");
        let _ = std::fs::remove_file(&tmp);
    }

    #[test]
    fn clothing_plugin_esp_is_not_light() {
        let tmp = std::env::temp_dir().join(format!("modsmith-clothing-test-{}.esp", std::process::id()));
        let mut spec = ClothingPluginSpec::new("Café Outfit", "Armor/My/outfit.nif");
        spec.light = false;
        spec.components = vec![parse_recipe_component("001223C7:2").unwrap()];
        let report = write_clothing_plugin(&tmp, &spec).unwrap();
        assert!(!report.is_light && !report.is_master);
        let info = inspect_plugin(&tmp).unwrap();
        assert!(!info.is_light);
        assert_eq!(info.masters, vec!["Fallout4.esm".to_owned()]);
        let _ = std::fs::remove_file(&tmp);
    }

    #[test]
    fn recipe_component_and_model_path_parsing() {
        assert_eq!(
            parse_recipe_component("0x001223C7:4").unwrap(),
            RecipeComponent { form_id: 0x0012_23C7, count: 4 }
        );
        assert!(parse_recipe_component("bad").is_err());
        assert_eq!(
            normalize_armor_model_path(r"Data\Meshes\Armor\X.nif").unwrap(),
            r"Armor\X.nif"
        );
        assert!(normalize_armor_model_path("Meshes/../evil.nif").is_err());
    }

    #[test]
    fn clothing_plugin_without_first_person_warns_and_rejects_orphan_female() {
        let tmp = std::env::temp_dir().join(format!("modsmith-clothing-fp-{}.esl", std::process::id()));
        let spec = ClothingPluginSpec::new("No First Person", "Armor/X.nif");
        let report = write_clothing_plugin(&tmp, &spec).unwrap();
        assert!(report.first_person_male.is_none());
        assert!(report.first_person_female.is_none());
        assert_eq!(report.warnings.len(), 1);
        let armas = dump_plugin_records(&tmp, "ARMA", 1).unwrap();
        assert!(!armas[0].fields.iter().any(|f| f.signature == "MOD4"));
        let _ = std::fs::remove_file(&tmp);

        let mut bad = ClothingPluginSpec::new("Bad FP", "Armor/X.nif");
        bad.first_person_female = Some("Armor/X_1st_f.nif".to_owned());
        assert!(write_clothing_plugin(&tmp, &bad).is_err());
        let _ = std::fs::remove_file(&tmp);
    }

    #[test]
    fn clothing_plugin_rejects_unencodable_name() {
        let tmp = std::env::temp_dir().join(format!("modsmith-clothing-bad-{}.esl", std::process::id()));
        let spec = ClothingPluginSpec::new("Bad 😀 Name", "Armor/X.nif");
        assert!(write_clothing_plugin(&tmp, &spec).is_err());
        let _ = std::fs::remove_file(&tmp);
    }

    #[test]
    fn workbench_skin_plugin_has_mswp_omod_keywords_and_recipe() {
        let tmp = std::env::temp_dir().join(format!(
            "modsmith-workbench-skin-test-{}.esl",
            std::process::id()
        ));
        let mut spec = ClothingPluginSpec::new("Workbench Outfit", "Armor/Workbench/outfit.nif");
        spec.workbench_skin = Some(WorkbenchSkinSpec {
            skin_name: "Adonis Skin".to_owned(),
            attach_point_label: "Appearance".to_owned(),
            substitutions: vec![MaterialSwapSubstitution {
                original: "Materials/Armor/Base.bgsm".to_owned(),
                replacement: "Materials/Armor/Adonis.bgsm".to_owned(),
            }],
            recipe_components: Vec::new(),
        });
        let report = write_clothing_plugin(&tmp, &spec).unwrap();
        assert_eq!(report.record_signatures.get("KYWD"), Some(&3));
        assert_eq!(report.record_signatures.get("COBJ"), Some(&2));
        assert_eq!(report.record_signatures.get("MSWP"), Some(&1));
        assert_eq!(report.record_signatures.get("OMOD"), Some(&1));
        let workbench = report.workbench_skin.as_ref().unwrap();
        assert_eq!(workbench.skin_name, "Adonis Skin");
        assert_eq!(workbench.substitutions[0].original, r"Armor\Base.bgsm");
        assert_eq!(workbench.substitutions[0].replacement, r"Armor\Adonis.bgsm");

        let mswp = dump_plugin_records(&tmp, "MSWP", 1).unwrap();
        assert_eq!(
            mswp[0]
                .fields
                .iter()
                .find(|f| f.signature == "BNAM")
                .and_then(|f| f.text.as_deref()),
            Some(r"Armor\Base.bgsm")
        );
        assert_eq!(
            mswp[0]
                .fields
                .iter()
                .find(|f| f.signature == "SNAM")
                .and_then(|f| f.text.as_deref()),
            Some(r"Armor\Adonis.bgsm")
        );

        let omod = dump_plugin_records(&tmp, "OMOD", 1).unwrap();
        assert!(omod[0].fields.iter().any(|f| f.signature == "DATA"));
        let mnam = omod[0].fields.iter().find(|f| f.signature == "MNAM").unwrap();
        assert_eq!(mnam.hex, "06 08 00 01");
        let data = omod[0].fields.iter().find(|f| f.signature == "DATA").unwrap();
        assert_eq!(data.size, 52);
        assert_eq!(
            data.hex,
            "00 00 00 00 01 00 00 00 00 00 41 52 4d 4f 00 00 05 08 00 01 00 00 00 00 00 00 00 00 04 00 00 00"
        );

        let armos = dump_plugin_records(&tmp, "ARMO", 1).unwrap();
        let fields = &armos[0].fields;
        let kwda = fields.iter().find(|f| f.signature == "KWDA").unwrap();
        assert!(kwda.hex.contains("06 08 00 01"));
        let appr = fields.iter().find(|f| f.signature == "APPR").unwrap();
        assert_eq!(appr.hex, "05 08 00 01");
        let recipe = dump_plugin_records(&tmp, "COBJ", 2).unwrap();
        assert!(recipe.iter().any(|rec| {
            rec.fields
                .iter()
                .find(|f| f.signature == "CNAM")
                .is_some_and(|f| f.hex == "07 08 00 01")
        }));
        let _ = std::fs::remove_file(&tmp);
    }

    #[test]
    fn workbench_skin_overrides_existing_armo_without_new_arma_or_item_recipe() {
        let base = format!("modsmith-override-test-{}", std::process::id());
        let source = std::env::temp_dir().join(format!("{base}-source.esl"));
        let target = std::env::temp_dir().join(format!("{base}-skin.esl"));
        let source_spec = ClothingPluginSpec::new("Existing Outfit", r"Armor\Existing\outfit.nif");
        let source_report = write_clothing_plugin(&source, &source_spec).unwrap();
        let mut spec = ClothingPluginSpec::new("Existing Outfit Adonis", r"Armor\Existing\outfit.nif");
        spec.workbench_skin = Some(WorkbenchSkinSpec {
            skin_name: "Adonis Skin".to_owned(),
            attach_point_label: "Appearance".to_owned(),
            substitutions: vec![MaterialSwapSubstitution {
                original: "Materials/Armor/Base.bgsm".to_owned(),
                replacement: "Materials/Armor/Adonis.bgsm".to_owned(),
            }],
            recipe_components: Vec::new(),
        });
        spec.armor_override = Some(ArmorOverrideSpec {
            source_plugin: source.clone(),
            form_id: None,
            editor_id: None,
        });
        let report = write_clothing_plugin(&target, &spec).unwrap();
        assert_eq!(report.masters.len(), 2);
        assert_eq!(report.masters[0], "Fallout4.esm");
        assert!(report.masters[1].ends_with("-source.esl"));
        assert_eq!(report.armor_form_id, source_report.armor_form_id);
        assert_eq!(report.armor_addon_form_id, 0);
        assert_eq!(report.recipe_form_id, 0);
        assert_eq!(report.record_signatures.get("ARMA"), None);
        assert_eq!(report.record_signatures.get("ARMO"), Some(&1));
        assert_eq!(report.record_signatures.get("COBJ"), Some(&1));
        assert_eq!(report.record_signatures.get("MSWP"), Some(&1));
        assert_eq!(report.record_signatures.get("OMOD"), Some(&1));
        assert_eq!(report.record_signatures.get("KYWD"), Some(&2));
        let override_report = report.armor_override.as_ref().unwrap();
        assert_eq!(override_report.form_id, source_report.armor_form_id);
        assert_eq!(override_report.keywords_added, vec![0x0200_0806]);
        assert_eq!(override_report.attach_point_keywords_added, vec![0x0200_0805]);
        let armos = dump_plugin_records(&target, "ARMO", 1).unwrap();
        assert_eq!(armos[0].form_id, source_report.armor_form_id);
        let kwda = armos[0].fields.iter().find(|f| f.signature == "KWDA").unwrap();
        assert!(kwda.hex.contains("06 08 00 02"));
        let appr = armos[0].fields.iter().find(|f| f.signature == "APPR").unwrap();
        assert!(appr.hex.contains("05 08 00 02"));
        let omod = dump_plugin_records(&target, "OMOD", 1).unwrap();
        let mnam = omod[0].fields.iter().find(|f| f.signature == "MNAM").unwrap();
        assert_eq!(mnam.hex, "06 08 00 02");
        let _ = std::fs::remove_file(&source);
        let _ = std::fs::remove_file(&target);
    }

    #[test]
    fn workbench_skin_rejects_empty_or_identical_substitutions() {
        let tmp = std::env::temp_dir().join(format!(
            "modsmith-workbench-bad-{}.esl",
            std::process::id()
        ));
        let mut spec = ClothingPluginSpec::new("Workbench Outfit", "Armor/X.nif");
        spec.workbench_skin = Some(WorkbenchSkinSpec {
            skin_name: "Bad".to_owned(),
            attach_point_label: "Appearance".to_owned(),
            substitutions: vec![MaterialSwapSubstitution {
                original: "Materials/Armor/Same.bgsm".to_owned(),
                replacement: "Armor/Same.bgsm".to_owned(),
            }],
            recipe_components: Vec::new(),
        });
        assert!(write_clothing_plugin(&tmp, &spec).is_err());
        spec.workbench_skin.as_mut().unwrap().substitutions[0].replacement =
            "Materials/Armor/Other.bgsm".to_owned();
        spec.workbench_skin.as_mut().unwrap().substitutions[0].original =
            "Materials/Armor/Bad.txt".to_owned();
        assert!(write_clothing_plugin(&tmp, &spec).is_err());
        let _ = std::fs::remove_file(&tmp);
    }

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

    #[test]
    fn record_override_plugin_roundtrip() {
        let dir = std::env::temp_dir().join(format!(
            "modsmith-override-test-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|value| value.as_nanos())
                .unwrap_or(0)
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let source = dir.join("Source.esp");
        let mut tes4_fields = Vec::new();
        let add_field = |out: &mut Vec<u8>, sig: &[u8; 4], payload: &[u8]| {
            out.extend_from_slice(sig);
            out.extend_from_slice(&(payload.len() as u16).to_le_bytes());
            out.extend_from_slice(payload);
        };
        add_field(&mut tes4_fields, b"HEDR", &[0u8; 12]);
        add_field(&mut tes4_fields, b"MAST", b"Fallout4.esm\0");
        add_field(&mut tes4_fields, b"DATA", &0u64.to_le_bytes());
        let mut record_fields = Vec::new();
        add_field(&mut record_fields, b"EDID", b"TestArmor\0");
        add_field(&mut record_fields, b"FULL", b"Test Armor\0");
        let mut record = Vec::new();
        record.extend_from_slice(b"ARMO");
        record.extend_from_slice(&(record_fields.len() as u32).to_le_bytes());
        record.extend_from_slice(&0u32.to_le_bytes());
        record.extend_from_slice(&0x0012_3456u32.to_le_bytes());
        record.extend_from_slice(&0x0000_0083u32.to_le_bytes());
        record.extend_from_slice(&[0u8; 4]);
        record.extend_from_slice(&record_fields);
        let mut source_bytes = Vec::new();
        source_bytes.extend_from_slice(b"TES4");
        source_bytes.extend_from_slice(&(tes4_fields.len() as u32).to_le_bytes());
        source_bytes.extend_from_slice(&[0u8; 16]);
        source_bytes.extend_from_slice(&tes4_fields);
        source_bytes.extend_from_slice(b"GRUP");
        source_bytes.extend_from_slice(&((24 + record.len()) as u32).to_le_bytes());
        source_bytes.extend_from_slice(&[0u8; 16]);
        source_bytes.extend_from_slice(&record);
        std::fs::write(&source, source_bytes).unwrap();
        let record_offset = 24 + tes4_fields.len() as u64 + 24;
        let raw = modsmith_core::records::read_raw_record(&source, record_offset).unwrap();
        let fields: Vec<OverrideField> = raw
            .fields
            .iter()
            .map(|field| OverrideField {
                signature: field.signature.clone(),
                data: if field.signature == "FULL" {
                    b"Edited Armor\0".to_vec()
                } else {
                    field.data.clone()
                },
            })
            .collect();
        let out = dir.join("Override.esp");
        let report = write_record_override_plugin(&source, record_offset, &out, 0, &fields, Some("ModSmith")).unwrap();
        assert_eq!(report.masters, vec!["Fallout4.esm"]);
        assert_eq!(report.signature, "ARMO");
        assert_eq!(report.field_count, 2);
        let info = inspect_plugin(&out).unwrap();
        assert_eq!(info.masters, vec!["Fallout4.esm"]);
        assert_eq!(info.record_signatures.get("ARMO"), Some(&1));
        let bytes = std::fs::read(&out).unwrap();
        let written = bytes
            .windows(4)
            .enumerate()
            .filter(|(_, window)| *window == b"ARMO")
            .find_map(|(pos, _)| {
                modsmith_core::records::read_raw_record(&out, pos as u64)
                    .ok()
                    .filter(|record| record.raw_form_id == 0x0012_3456 && record.signature == "ARMO")
            })
            .expect("written ARMO record");
        assert!(written.fields.iter().any(|field| field.signature == "FULL" && field.data == b"Edited Armor\0"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn large_field_xxxx_roundtrip() {
        use esl_writer::{Game, Group, Plugin, Record};
        let dir = std::env::temp_dir().join(format!(
            "modsmith-xxxx-test-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|value| value.as_nanos())
                .unwrap_or(0)
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let source = dir.join("BigSource.esp");
        let big = vec![0xABu8; 70_000];
        let bytes = Plugin::new(Game::Fallout4)
            .master("Fallout4.esm")
            .group(Group::top(b"KYWD").record(
                Record::new(b"KYWD", 0x00123456)
                    .field(b"EDID", b"BigKeyword\0")
                    .field(b"DATA", &big),
            ))
            .to_bytes()
            .unwrap();
        std::fs::write(&source, bytes).unwrap();
        let source_records =
            modsmith_core::records::read_plugin_records(&source).unwrap();
        assert_eq!(source_records.len(), 1);
        let (source_offset, raw) = &source_records[0];
        let data = raw
            .fields
            .iter()
            .find(|field| field.signature == "DATA")
            .unwrap();
        assert_eq!(data.data, big);
        let fields: Vec<OverrideField> = raw
            .fields
            .iter()
            .map(|field| OverrideField {
                signature: field.signature.clone(),
                data: field.data.clone(),
            })
            .collect();
        let out = dir.join("BigOverride.esp");
        let report = write_record_override_plugin(
            &source,
            *source_offset,
            &out,
            0,
            &fields,
            Some("ModSmith"),
        )
        .unwrap();
        assert_eq!(report.field_count, 2);
        let written = modsmith_core::records::read_plugin_records(&out).unwrap();
        let data = written[0]
            .1
            .fields
            .iter()
            .find(|field| field.signature == "DATA")
            .unwrap();
        assert_eq!(data.data, big);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn known_formid_offsets_cover_extended_refr_cell_cont_layouts() {
        assert_eq!(known_formid_offsets("REFR", "XLCN", &[0; 4]), vec![0]);
        assert_eq!(
            known_formid_offsets("REFR", "XTEL", &[0; 36]),
            vec![0, 32]
        );
        assert_eq!(known_formid_offsets("REFR", "XLOC", &[0; 16]), vec![4]);
        assert_eq!(known_formid_offsets("CONT", "SNAM", &[0; 4]), vec![0]);
        assert_eq!(known_formid_offsets("CELL", "XPRI", &[0; 12]), vec![0, 4, 8]);
        let mut xcri = vec![0u8; 28];
        xcri[0..4].copy_from_slice(&1u32.to_le_bytes());
        xcri[4..8].copy_from_slice(&2u32.to_le_bytes());
        assert_eq!(known_formid_offsets("CELL", "XCRI", &xcri), vec![12, 20]);

        let mut ctda = vec![0u8; 32];
        ctda[0] = 0x04; // comparison value is a Global FormID
        ctda[8..10].copy_from_slice(&1u16.to_le_bytes()); // GetDistance -> ref-like param1
        ctda[20..24].copy_from_slice(&2u32.to_le_bytes()); // Run On: Reference
        assert_eq!(known_formid_offsets("COBJ", "CTDA", &ctda), vec![4, 12, 24]);
        ctda[0] = 0x06; // aliases flag disables ref-like param1 FormID
        assert_eq!(known_formid_offsets("COBJ", "CTDA", &ctda), vec![4, 24]);
        ctda[0] = 0;
        ctda[8..10].copy_from_slice(&60u16.to_le_bytes()); // param1 FormID + param2 ref-like
        assert_eq!(known_formid_offsets("COBJ", "CTDA", &ctda), vec![12, 16, 24]);

        assert_eq!(known_formid_offsets("BOOK", "DNAM", &[0; 13]), vec![1]);
        assert_eq!(
            known_formid_offsets("WEAP", "DNAM", &[0; 132]),
            vec![0, 40, 44, 73, 77, 81, 85, 89, 93, 97, 101]
        );
        assert_eq!(known_formid_offsets("WEAP", "FNAM", &[0; 41]), vec![29]);
        assert_eq!(known_formid_offsets("WEAP", "CRDT", &[0; 12]), vec![8]);
        assert_eq!(known_formid_offsets("ARMO", "CNTO", &[0; 16]), vec![0, 8]);
        assert_eq!(known_formid_offsets("ARMO", "DAMC", &[0; 16]), vec![0, 8]);
        assert_eq!(known_formid_offsets("ARMO", "APPR", &[0; 12]), vec![0, 4, 8]);
    }

    #[test]
    fn full_master_cleanup_removes_unused_middle_master_and_remaps_fields() {
        use esl_writer::{Game, Group, Plugin, Record};
        let dir = std::env::temp_dir().join(format!(
            "modsmith-middle-master-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|value| value.as_nanos())
                .unwrap_or(0)
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let unused_middle = dir.join("UnusedMiddle.esm");
        std::fs::write(
            &unused_middle,
            Plugin::new(Game::Fallout4)
                .master("Fallout4.esm")
                .to_bytes()
                .unwrap(),
        )
        .unwrap();
        let used_later = dir.join("UsedLater.esm");
        std::fs::write(
            &used_later,
            Plugin::new(Game::Fallout4)
                .master("Fallout4.esm")
                .group(Group::top(b"KYWD").record(
                    Record::new(b"KYWD", 0x0100_0800).field(b"EDID", b"LaterKeyword\0"),
                ))
                .to_bytes()
                .unwrap(),
        )
        .unwrap();
        let source = dir.join("MiddleSource.esp");
        std::fs::write(
            &source,
            Plugin::new(Game::Fallout4)
                .master("Fallout4.esm")
                .master("UnusedMiddle.esm")
                .master("UsedLater.esm")
                .group(Group::top(b"ALCH").record(
                    Record::new(b"ALCH", 0x0200_0801)
                        .field(b"EDID", b"LaterPotion\0")
                        .field(b"YNAM", 0x0200_0800u32.to_le_bytes()),
                ))
                .to_bytes()
                .unwrap(),
        )
        .unwrap();
        let mut paths = BTreeMap::new();
        paths.insert("UnusedMiddle.esm".to_owned(), unused_middle);
        paths.insert("UsedLater.esm".to_owned(), used_later);
        let out = dir.join("MiddleCleaned.esp");
        let report = clean_plugin_masters_full(&source, &out, &paths).unwrap();
        assert_eq!(report.removed_masters, vec!["UnusedMiddle.esm".to_owned()]);
        assert_eq!(
            report.remaining_masters,
            vec!["Fallout4.esm".to_owned(), "UsedLater.esm".to_owned()]
        );
        let header = modsmith_core::records::read_plugin_header(&out).unwrap();
        assert_eq!(
            header.masters,
            vec!["Fallout4.esm".to_owned(), "UsedLater.esm".to_owned()]
        );
        let records = modsmith_core::records::read_plugin_records(&out).unwrap();
        assert_eq!(records.len(), 1);
        assert_eq!(records[0].1.raw_form_id, 0x0100_0801);
        let ynam = records[0]
            .1
            .fields
            .iter()
            .find(|field| field.signature == "YNAM")
            .unwrap();
        assert_eq!(ynam.data, 0x0100_0800u32.to_le_bytes());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn new_record_allocation_updates_hedr_and_guards_master_growth() {
        use esl_writer::{Game, Group, Plugin, Record};
        let dir = std::env::temp_dir().join(format!(
            "modsmith-new-record-test-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|value| value.as_nanos())
                .unwrap_or(0)
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let base = dir.join("BaseNew.esp");
        write_empty_plugin(&base, Some("ModSmith")).unwrap();
        let seed = dir.join("Seed.esp");
        let seed_bytes = Plugin::new(Game::Fallout4)
            .master("Fallout4.esm")
            .group(Group::top(b"ARMO").record(
                Record::new(b"ARMO", 0x00123456).field(b"EDID", b"SeedArmor\0"),
            ))
            .to_bytes()
            .unwrap();
        std::fs::write(&seed, seed_bytes).unwrap();
        let (seed_offset, _) = modsmith_core::records::read_plugin_records(&seed).unwrap()[0];
        append_record_override_plugin(
            &base,
            &seed,
            seed_offset,
            0,
            &[OverrideField {
                signature: "EDID".to_owned(),
                data: b"SeedArmor\0".to_vec(),
            }],
            Some("ModSmith"),
        )
        .unwrap();
        let report = write_new_record_to_plugin(
            &base,
            "KYWD",
            Some("NewKeyword"),
            0,
            &[OverrideField {
                signature: "CNAM".to_owned(),
                data: b"Tag\0".to_vec(),
            }],
            Some("ModSmith"),
        )
        .unwrap();
        assert_eq!(report.signature, "KYWD");
        assert_eq!(report.form_id, 0x0100_0800);
        assert_eq!(report.total_records, 2);
        assert_eq!(report.field_count, 2);
        let header = modsmith_core::records::read_plugin_header(&base).unwrap();
        assert_eq!(header.next_object_id, 0x801);
        let records = modsmith_core::records::read_plugin_records(&base).unwrap();
        let new_record = records
            .iter()
            .find(|(_, record)| record.signature == "KYWD")
            .unwrap();
        assert_eq!(new_record.1.raw_form_id, 0x0100_0800);
        assert!(new_record.1.fields.iter().any(|field| {
            field.signature == "EDID" && field.data == b"NewKeyword\0"
        }));

        let base_esl = dir.join("BaseNew.esl");
        write_empty_plugin(&base_esl, Some("ModSmith")).unwrap();
        append_record_override_plugin(
            &base_esl,
            &seed,
            seed_offset,
            0,
            &[OverrideField {
                signature: "EDID".to_owned(),
                data: b"SeedArmor\0".to_vec(),
            }],
            Some("ModSmith"),
        )
        .unwrap();
        let esl_first = write_new_record_to_plugin(
            &base_esl,
            "KYWD",
            Some("EslKeyOne"),
            0,
            &[],
            Some("ModSmith"),
        )
        .unwrap();
        assert_eq!(esl_first.form_id, 0x0100_0800);
        assert_eq!(esl_first.form_id & 0x00FF_F000, 0);
        let esl_second = write_new_record_to_plugin(
            &base_esl,
            "KYWD",
            Some("EslKeyTwo"),
            0,
            &[],
            Some("ModSmith"),
        )
        .unwrap();
        assert_eq!(esl_second.form_id, 0x0100_0801);
        assert_eq!(
            modsmith_core::records::read_plugin_header(&base_esl)
                .unwrap()
                .next_object_id,
            0x802
        );

        let own_source = dir.join("Own.esp");
        let own_bytes = Plugin::new(Game::Fallout4)
            .master("Fallout4.esm")
            .group(Group::top(b"KYWD").record(
                Record::new(b"KYWD", 0x0100_0800).field(b"EDID", b"OwnKeyword\0"),
            ))
            .to_bytes()
            .unwrap();
        std::fs::write(&own_source, own_bytes).unwrap();
        let (own_offset, _) =
            modsmith_core::records::read_plugin_records(&own_source).unwrap()[0];
        let error = append_record_override_plugin(
            &base,
            &own_source,
            own_offset,
            0,
            &[OverrideField {
                signature: "EDID".to_owned(),
                data: b"OwnKeyword\0".to_vec(),
            }],
            Some("ModSmith"),
        )
        .unwrap_err();
        assert!(error.to_string().contains("own/new records"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn empty_base_and_append_override_roundtrip() {
        let dir = std::env::temp_dir().join(format!(
            "modsmith-base-test-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|value| value.as_nanos())
                .unwrap_or(0)
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let base = dir.join("Base.esp");
        let empty = write_empty_plugin(&base, Some("ModSmith")).unwrap();
        assert_eq!(empty.masters.len(), 0);
        assert!(!empty.is_light && !empty.is_master);
        let base_esl = dir.join("Base.esl");
        let empty_esl = write_empty_plugin(&base_esl, Some("ModSmith")).unwrap();
        assert!(empty_esl.is_light && empty_esl.is_master);
        assert_eq!(inspect_plugin(&base).unwrap().total_records, 0);

        let source = dir.join("BaseSource.esp");
        let add_field = |out: &mut Vec<u8>, sig: &[u8; 4], payload: &[u8]| {
            out.extend_from_slice(sig);
            out.extend_from_slice(&(payload.len() as u16).to_le_bytes());
            out.extend_from_slice(payload);
        };
        let mut tes4 = Vec::new();
        add_field(&mut tes4, b"HEDR", &[0u8; 12]);
        add_field(&mut tes4, b"MAST", b"Fallout4.esm\0");
        add_field(&mut tes4, b"DATA", &0u64.to_le_bytes());
        let make_record = |signature: &[u8; 4], form_id: u32, editor: &[u8]| {
            let mut fields = Vec::new();
            add_field(&mut fields, b"EDID", editor);
            let mut record = Vec::new();
            record.extend_from_slice(signature);
            record.extend_from_slice(&(fields.len() as u32).to_le_bytes());
            record.extend_from_slice(&0u32.to_le_bytes());
            record.extend_from_slice(&form_id.to_le_bytes());
            record.extend_from_slice(&0x0000_0083u32.to_le_bytes());
            record.extend_from_slice(&[0u8; 4]);
            record.extend_from_slice(&fields);
            let mut group = Vec::new();
            group.extend_from_slice(b"GRUP");
            group.extend_from_slice(&((24 + record.len()) as u32).to_le_bytes());
            group.extend_from_slice(&[0u8; 16]);
            group.extend_from_slice(&record);
            group
        };
        let mut source_bytes = Vec::new();
        source_bytes.extend_from_slice(b"TES4");
        source_bytes.extend_from_slice(&(tes4.len() as u32).to_le_bytes());
        source_bytes.extend_from_slice(&[0u8; 16]);
        source_bytes.extend_from_slice(&tes4);
        source_bytes.extend_from_slice(&make_record(b"ARMO", 0x0012_3456, b"TestArmor\0"));
        source_bytes.extend_from_slice(&make_record(b"WEAP", 0x0100_0800, b"OwnWeapon\0"));
        std::fs::write(&source, source_bytes).unwrap();
        let source_records = modsmith_core::records::read_plugin_records(&source).unwrap();
        let armo_offset = source_records
            .iter()
            .find(|(_, record)| record.signature == "ARMO")
            .unwrap()
            .0;
        let weap_offset = source_records
            .iter()
            .find(|(_, record)| record.signature == "WEAP")
            .unwrap()
            .0;
        let armo_fields = vec![
            OverrideField { signature: "EDID".to_owned(), data: b"TestArmor\0".to_vec() },
            OverrideField { signature: "FULL".to_owned(), data: b"Base Armor\0".to_vec() },
        ];
        let first = append_record_override_plugin(
            &base,
            &source,
            armo_offset,
            0,
            &armo_fields,
            Some("ModSmith"),
        )
        .unwrap();
        assert!(!first.replaced);
        assert_eq!(first.total_records, 1);
        assert_eq!(first.masters, vec!["Fallout4.esm"]);
        let weap_fields = vec![OverrideField {
            signature: "EDID".to_owned(),
            data: b"OwnWeapon\0".to_vec(),
        }];
        let second = append_record_override_plugin(
            &base,
            &source,
            weap_offset,
            0,
            &weap_fields,
            Some("ModSmith"),
        )
        .unwrap();
        assert!(!second.replaced);
        assert_eq!(second.total_records, 2);
        assert_eq!(second.masters, vec!["Fallout4.esm", "BaseSource.esp"]);
        let info = inspect_plugin(&base).unwrap();
        assert_eq!(info.record_signatures.get("ARMO"), Some(&1));
        assert_eq!(info.record_signatures.get("WEAP"), Some(&1));

        let mut edited = armo_fields.clone();
        edited[1].data = b"Edited Base Armor\0".to_vec();
        let replaced = append_record_override_plugin(
            &base,
            &source,
            armo_offset,
            0,
            &edited,
            Some("ModSmith"),
        )
        .unwrap();
        assert!(replaced.replaced);
        assert_eq!(replaced.total_records, 2);
        let esl_report = append_record_override_plugin(
            &base_esl,
            &source,
            armo_offset,
            0,
            &armo_fields,
            Some("ModSmith"),
        )
        .unwrap();
        assert!(esl_report.is_light && esl_report.is_master);
        assert_eq!(esl_report.masters, vec!["Fallout4.esm"]);
        assert_eq!(
            inspect_plugin(&base_esl).unwrap().record_signatures.get("ARMO"),
            Some(&1)
        );
        let records = modsmith_core::records::read_plugin_records(&base).unwrap();
        let armo = records
            .iter()
            .find(|(_, record)| record.signature == "ARMO")
            .unwrap()
            .1
            .clone();
        assert_eq!(armo.raw_form_id, 0x0012_3456);
        assert!(armo.fields.iter().any(|field| {
            field.signature == "FULL" && field.data == b"Edited Base Armor\0"
        }));

        // A source with an incompatible master list is refused instead of
        // corrupting raw FormIDs in either plugin.
        let other = dir.join("Other.esp");
        let mut other_tes4 = Vec::new();
        add_field(&mut other_tes4, b"HEDR", &[0u8; 12]);
        add_field(&mut other_tes4, b"MAST", b"Fallout4.esm\0");
        add_field(&mut other_tes4, b"DATA", &0u64.to_le_bytes());
        add_field(&mut other_tes4, b"MAST", b"DLCRobot.esm\0");
        add_field(&mut other_tes4, b"DATA", &0u64.to_le_bytes());
        let mut other_bytes = Vec::new();
        other_bytes.extend_from_slice(b"TES4");
        other_bytes.extend_from_slice(&(other_tes4.len() as u32).to_le_bytes());
        other_bytes.extend_from_slice(&[0u8; 16]);
        other_bytes.extend_from_slice(&other_tes4);
        other_bytes.extend_from_slice(&make_record(b"ARMO", 0x0112_3456, b"OtherArmor\0"));
        std::fs::write(&other, other_bytes).unwrap();
        let other_offset = modsmith_core::records::read_plugin_records(&other).unwrap()[0].0;
        let error = append_record_override_plugin(
            &base,
            &other,
            other_offset,
            0,
            &armo_fields,
            Some("ModSmith"),
        )
        .unwrap_err();
        assert!(
            error.to_string().contains("master") || error.to_string().contains("FormID")
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn append_remaps_record_formid_when_no_embedded_refs_and_rejects_embedded_refs() {
        use esl_writer::{Game, Group, Plugin, Record};
        let dir = std::env::temp_dir().join(format!(
            "modsmith-remap-test-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|value| value.as_nanos())
                .unwrap_or(0)
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let master_a = dir.join("MasterA.esm");
        let master_b = dir.join("MasterB.esm");
        let master_a_bytes = Plugin::new(Game::Fallout4)
            .master("Fallout4.esm")
            .group(Group::top(b"KYWD").record(
                Record::new(b"KYWD", 0x0100_0800).field(b"EDID", b"MasterKeyword\0"),
            ))
            .to_bytes()
            .unwrap();
        let master_b_bytes = Plugin::new(Game::Fallout4)
            .master("Fallout4.esm")
            .to_bytes()
            .unwrap();
        std::fs::write(&master_a, master_a_bytes).unwrap();
        std::fs::write(&master_b, master_b_bytes).unwrap();
        let target = dir.join("TargetBase.esp");
        let target_bytes = Plugin::new(Game::Fallout4)
            .master("Fallout4.esm")
            .master("MasterB.esm")
            .master("MasterA.esm")
            .group(Group::top(b"KYWD").record(
                Record::new(b"KYWD", 0x0200_0800).field(b"EDID", b"Seed\0"),
            ))
            .to_bytes()
            .unwrap();
        std::fs::write(&target, target_bytes).unwrap();
        let source = dir.join("RemapSource.esp");
        let source_bytes = Plugin::new(Game::Fallout4)
            .master("Fallout4.esm")
            .master("MasterA.esm")
            .master("MasterB.esm")
            .group(Group::top(b"ARMO").record(
                Record::new(b"ARMO", 0x0100_0800).field(b"EDID", b"VanillaArmor\0"),
            ))
            .to_bytes()
            .unwrap();
        std::fs::write(&source, source_bytes).unwrap();
        let (offset, _) = modsmith_core::records::read_plugin_records(&source).unwrap()[0];
        let fields = vec![OverrideField {
            signature: "EDID".to_owned(),
            data: b"VanillaArmor\0".to_vec(),
        }];
        let report = append_record_override_plugin(
            &target,
            &source,
            offset,
            0,
            &fields,
            Some("ModSmith"),
        )
        .unwrap();
        assert_eq!(report.form_id, 0x0200_0800);
        assert_eq!(report.masters, vec!["Fallout4.esm", "MasterB.esm", "MasterA.esm"]);
        let records = modsmith_core::records::read_plugin_records(&target).unwrap();
        let armo = records
            .iter()
            .find(|(_, record)| record.signature == "ARMO")
            .unwrap();
        assert_eq!(armo.1.raw_form_id, 0x0200_0800);

        let embedded = dir.join("Embedded.esp");
        let embedded_bytes = Plugin::new(Game::Fallout4)
            .master("Fallout4.esm")
            .master("MasterA.esm")
            .master("MasterB.esm")
            .group(Group::top(b"ARMO").record(
                Record::new(b"ARMO", 0x0100_0800)
                    .field(b"EDID", b"VanillaArmor\0")
                    .field(b"DATA", 0x0100_0800u32.to_le_bytes()),
            ))
            .to_bytes()
            .unwrap();
        std::fs::write(&embedded, embedded_bytes).unwrap();
        let (embedded_offset, _) =
            modsmith_core::records::read_plugin_records(&embedded).unwrap()[0];
        let embedded_fields = vec![
            OverrideField {
                signature: "EDID".to_owned(),
                data: b"VanillaArmor\0".to_vec(),
            },
            OverrideField {
                signature: "DATA".to_owned(),
                data: 0x0100_0800u32.to_le_bytes().to_vec(),
            },
        ];
        let error = append_record_override_plugin(
            &target,
            &embedded,
            embedded_offset,
            0,
            &embedded_fields,
            Some("ModSmith"),
        )
        .unwrap_err();
        assert!(error.to_string().contains("FormID"));

        let known = dir.join("KnownField.esp");
        let known_bytes = Plugin::new(Game::Fallout4)
            .master("Fallout4.esm")
            .master("MasterA.esm")
            .master("MasterB.esm")
            .group(Group::top(b"ALCH").record(
                Record::new(b"ALCH", 0x0100_0801)
                    .field(b"EDID", b"MasterPotion\0")
                    .field(b"YNAM", 0x0100_0800u32.to_le_bytes()),
            ))
            .to_bytes()
            .unwrap();
        std::fs::write(&known, known_bytes).unwrap();
        let (known_offset, _) =
            modsmith_core::records::read_plugin_records(&known).unwrap()[0];
        let known_fields = vec![
            OverrideField {
                signature: "EDID".to_owned(),
                data: b"MasterPotion\0".to_vec(),
            },
            OverrideField {
                signature: "YNAM".to_owned(),
                data: 0x0100_0800u32.to_le_bytes().to_vec(),
            },
        ];
        let report = append_record_override_plugin(
            &target,
            &known,
            known_offset,
            0,
            &known_fields,
            Some("ModSmith"),
        )
        .unwrap();
        assert_eq!(report.form_id, 0x0200_0801);
        let records = modsmith_core::records::read_plugin_records(&target).unwrap();
        let alch = records
            .iter()
            .find(|(_, record)| record.signature == "ALCH")
            .unwrap();
        let ynam = alch
            .1
            .fields
            .iter()
            .find(|field| field.signature == "YNAM")
            .unwrap();
        assert_eq!(ynam.data, 0x0200_0800u32.to_le_bytes());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
