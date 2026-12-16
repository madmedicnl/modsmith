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
}

/// Minimal 20-byte FO4 model texture-data block used by ARMO/ARMA subrecords
/// (`MO2T`, `MO3T`, ...).
fn fo4_model_extra_data() -> Vec<u8> {
    let mut data = vec![0u8; 20];
    data[0..4].copy_from_slice(&4u32.to_le_bytes());
    data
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
        Some(path) if !path.trim().is_empty() => Some(normalize_armor_model_path(path)?),
        _ => None,
    };
    if first_person_female_input.is_some() && first_person_male.is_none() {
        return Err(StudioError::Invalid(
            "a female first-person model requires a male/default first-person model".to_owned(),
        ));
    }
    let first_person_female = first_person_female_input.or_else(|| first_person_male.clone());
    let mut warnings = Vec::new();
    if first_person_male.is_none() {
        warnings.push(
            "no first-person model (ARMA MOD4/MOD5) provided; arms/outfit may not render correctly in first-person view".to_owned(),
        );
    }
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

    // Light-master object IDs live in 0x0100_0800..=0x0100_0FFF (one master:
    // Fallout4.esm, own mod index = 1). Regular ESPs use the same own index.
    const FID_CATEGORY: u32 = 0x0100_0800;
    const FID_ARMA: u32 = 0x0100_0801;
    const FID_ARMO: u32 = 0x0100_0802;
    const FID_COBJ: u32 = 0x0100_0803;
    const HUMAN_RACE: u32 = 0x0001_3746;
    const TRANS_ARMOR_TEMPLATE: u32 = 0x0001_9039; // xTranArmor
    const INNR_CLOTHES: u32 = 0x0020_DE44; // dn_Clothes
    const ARMOR_KEYWORDS: [u32; 3] = [0x0004_F42C, 0x0007_820B, 0x0020_DE40]; // Armor_NoFirstTimeLoot, DogmeatNoVisualsOnRetrieve, ma_Railroad_ClothingArmor
    const ATTACH_KEYWORDS: [u32; 1] = [0x0020_DE3E]; // ap_Railroad_ClothingArmor

    let edid_arma = format!("{editor_root}_ARMA");
    let edid_armo = format!("{editor_root}_ARMO");
    let edid_cobj = format!("{editor_root}_Recipe");
    let edid_category = format!("{editor_root}_RecipeCategory");

    let mut arma = Record::new(b"ARMA", FID_ARMA);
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

    let mut armo = Record::new(b"ARMO", FID_ARMO);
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
    armo = armo.field(b"KSIZ", (ARMOR_KEYWORDS.len() as u32).to_le_bytes());
    let mut kwda = Vec::with_capacity(ARMOR_KEYWORDS.len() * 4);
    for keyword in ARMOR_KEYWORDS {
        kwda.extend_from_slice(&keyword.to_le_bytes());
    }
    armo = armo.field(b"KWDA", kwda);
    armo = armo.field(b"DESC", [0u8]);
    armo = armo.field(b"INRD", INNR_CLOTHES.to_le_bytes());
    armo = armo.field(b"INDX", [0u8; 2]);
    armo = armo.field(b"MODL", FID_ARMA.to_le_bytes());
    let mut item_data = Vec::with_capacity(12);
    item_data.extend_from_slice(&spec.value.to_le_bytes());
    item_data.extend_from_slice(&spec.weight.to_le_bytes());
    item_data.extend_from_slice(&0u32.to_le_bytes());
    armo = armo.field(b"DATA", item_data);
    armo = armo.field(b"FNAM", [0u8; 8]);
    let mut appr = Vec::with_capacity(ATTACH_KEYWORDS.len() * 4);
    for keyword in ATTACH_KEYWORDS {
        appr.extend_from_slice(&keyword.to_le_bytes());
    }
    armo = armo.field(b"APPR", appr);

    let mut cobj = Record::new(b"COBJ", FID_COBJ);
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
    cobj = cobj.field(b"CNAM", FID_ARMO.to_le_bytes());
    cobj = cobj.field(b"BNAM", FO4_WORKBENCH_CHEMLAB.to_le_bytes());
    cobj = cobj.field(b"FNAM", FID_CATEGORY.to_le_bytes());
    cobj = cobj.field(b"INTV", 1u32.to_le_bytes());

    let mut kywd = Record::new(b"KYWD", FID_CATEGORY);
    let (sig, data) = zstring_field(b"EDID", &edid_category, "recipe category editor ID")?;
    kywd = kywd.field(&sig, data);
    kywd = kywd.field(b"CNAM", [0xFF, 0xFF, 0xFF, 0x00]);
    kywd = kywd.field(b"TNAM", 9u32.to_le_bytes());
    let (sig, data) = zstring_field(b"FULL", category_name, "recipe category name")?;
    kywd = kywd.field(&sig, data);

    let mut plugin = Plugin::new(Game::Fallout4)
        .light(spec.light)
        .master_flag(spec.light)
        .master("Fallout4.esm")
        .next_object_id(0x0806);
    if let Some(author) = &spec.author {
        plugin = plugin.author(author);
    }
    if let Some(description) = &spec.description {
        plugin = plugin.description(description);
    }
    plugin = plugin
        .group(Group::top(b"KYWD").record(kywd))
        .group(Group::top(b"ARMO").record(armo))
        .group(Group::top(b"ARMA").record(arma))
        .group(Group::top(b"COBJ").record(cobj));
    let bytes = plugin
        .to_bytes()
        .map_err(|e| StudioError::Invalid(format!("clothing plugin write failed: {e}")))?;
    if let Some(parent) = out_path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::write(out_path, &bytes)?;
    let info = inspect_plugin(out_path)?;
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
        armor_form_id: FID_ARMO,
        armor_addon_form_id: FID_ARMA,
        recipe_form_id: FID_COBJ,
        recipe_category_form_id: FID_CATEGORY,
        station: "WorkbenchChemlab".to_owned(),
        station_form_id: FO4_WORKBENCH_CHEMLAB,
        components,
        record_signatures: info.record_signatures,
        warnings,
    };
    Ok(report)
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
