//! Fallout 4 material library and static material swaps.
//!
//! FO4 meshes reference `.bgsm`/`.bgem` material files through the
//! `BSLightingShaderProperty` root material name. A static material swap can
//! therefore be applied without a plugin: copy the NIF, rewrite the material
//! path of the chosen shapes, and package the replacement material (plus its
//! textures) as a mod. This module handles scanning the material library,
//! parsing BGSM/BGEM (binary and Material Editor JSON), previewing diffuse
//! textures, and producing the swapped NIF / mod zip.

use std::collections::{BTreeSet, HashSet};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::StudioError;
use crate::assets::AssetResolver;
use crate::dds;
use crate::nif::NifFile;
use crate::plugin;

/// Root directory that contains a `Materials/` folder (a mod root, game Data
/// directory, or a loose data folder).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MaterialRoot {
    pub label: String,
    pub path: PathBuf,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MaterialEntry {
    pub name: String,
    /// Data-relative path using forward slashes, e.g. `Materials/Armor/X.bgsm`.
    pub data_path: String,
    /// `bgsm`, `bgem` or `json`.
    pub format: String,
    pub source_label: String,
    pub source_path: String,
    pub root_path: String,
    pub diffuse: Option<String>,
    pub normal: Option<String>,
    pub specular: Option<String>,
    /// All texture references, normalised Data-relative (`Textures/...`).
    pub textures: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MaterialSlot {
    pub shape: String,
    /// Raw material reference in the NIF (may be empty for texture-set-only shapes).
    pub material: String,
    pub normalized_material: Option<String>,
    pub texture_paths: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MaterialAssignment {
    /// `*`, a shape name, a material path (raw or normalised) to replace.
    pub select: String,
    /// Replacement material Data path (`Materials/...bgsm|bgem`).
    pub replacement: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SwappedShape {
    pub shape: String,
    pub original_material: String,
    pub original_normalized: Option<String>,
    pub new_material: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NifSwapReport {
    pub source: String,
    pub output: String,
    pub swapped: Vec<SwappedShape>,
    pub unmatched: Vec<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct MaterialBundleReport {
    pub materials_copied: Vec<String>,
    pub textures_copied: Vec<String>,
    pub missing_textures: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MaterialSwapBuildReport {
    pub mesh_path: String,
    #[serde(default)]
    pub mesh_paths: Vec<String>,
    pub files: Vec<String>,
    /// Primary (first) NIF swap report, kept for backwards-compatible JSON.
    pub swap: NifSwapReport,
    #[serde(default)]
    pub swaps: Vec<NifSwapReport>,
    pub materials: Vec<String>,
    pub textures: Vec<String>,
    pub missing_textures: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MaterialSwapTarget {
    pub source_nif: PathBuf,
    pub mesh_path: String,
}

/// Options for a dynamic Workbench skin mod (MSWP + OMOD plugin instead of a
/// statically rewritten NIF).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkbenchSwapSpec {
    pub item_name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub editor_id: Option<String>,
    pub skin_name: String,
    pub attach_point_label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plugin_filename: Option<String>,
    pub light: bool,
    #[serde(default)]
    pub components: Vec<plugin::RecipeComponent>,
    pub category_name: String,
    pub value: u32,
    pub weight: f32,
    pub slot_mask: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub author: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// Optional first-person mesh path (ARMA `MOD4`), relative to `Data\Meshes`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub first_person_male: Option<String>,
    /// Optional separate female first-person mesh path (ARMA `MOD5`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub first_person_female: Option<String>,
    /// Auto-detect a sibling first-person NIF in the source NIF folder that
    /// shares a material with the source NIF (default true).
    #[serde(default = "default_true")]
    pub auto_first_person: bool,
    /// Override an existing `ARMO` record instead of creating a new craftable item.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub armor_override: Option<plugin::ArmorOverrideSpec>,
}

fn default_true() -> bool {
    true
}

impl WorkbenchSwapSpec {
    pub fn new(item_name: impl Into<String>, skin_name: impl Into<String>) -> Self {
        Self {
            item_name: item_name.into(),
            editor_id: None,
            skin_name: skin_name.into(),
            attach_point_label: "Appearance".to_owned(),
            plugin_filename: None,
            light: true,
            components: Vec::new(),
            category_name: "Clothing".to_owned(),
            value: 50,
            weight: 1.0,
            slot_mask: 0x7C8,
            author: Some("ModSmith".to_owned()),
            description: None,
            first_person_male: None,
            first_person_female: None,
            auto_first_person: true,
            armor_override: None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkbenchSwapBuildReport {
    pub mesh_path: String,
    pub plugin_file: String,
    pub plugin: plugin::ClothingPluginReport,
    pub files: Vec<String>,
    pub materials: Vec<String>,
    pub textures: Vec<String>,
    pub missing_textures: Vec<String>,
    pub substitutions: Vec<plugin::MaterialSwapSubstitution>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub first_person_male: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub first_person_female: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub armor_override: Option<plugin::ArmorOverrideReport>,
}

fn find_child_ci(dir: &Path, wanted: &str) -> Option<PathBuf> {
    let entries = std::fs::read_dir(dir).ok()?;
    let mut fallback = None;
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if name == wanted && entry.path().is_dir() {
            return Some(entry.path());
        }
        if name.eq_ignore_ascii_case(wanted) && entry.path().is_dir() && fallback.is_none() {
            fallback = Some(entry.path());
        }
    }
    fallback
}

fn collect_material_dirs(root: &Path) -> Vec<PathBuf> {
    if !root.is_dir() {
        return Vec::new();
    }
    if root
        .file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| name.eq_ignore_ascii_case("materials"))
    {
        return vec![root.to_path_buf()];
    }
    if let Some(materials) = find_child_ci(root, "materials") {
        return vec![materials];
    }
    // Some loose folders are wrapper directories with Materials a few levels down.
    let mut found = Vec::new();
    let mut queue = vec![(root.to_path_buf(), 0usize)];
    while let Some((dir, depth)) = queue.pop() {
        if depth > 4 {
            continue;
        }
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let Ok(file_type) = entry.file_type() else {
                continue;
            };
            if !file_type.is_dir() {
                continue;
            }
            let name = entry.file_name().to_string_lossy().into_owned();
            if name.eq_ignore_ascii_case("materials") {
                found.push(entry.path());
            } else if depth < 4
                && !name.eq_ignore_ascii_case("textures")
                && !name.eq_ignore_ascii_case("meshes")
                && !name.eq_ignore_ascii_case("scripts")
            {
                queue.push((entry.path(), depth + 1));
            }
        }
    }
    found
}

fn visit_materials(dir: &Path, out: &mut Vec<PathBuf>, depth: usize) {
    if depth > 20 {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let Ok(file_type) = entry.file_type() else {
            continue;
        };
        let path = entry.path();
        if file_type.is_dir() {
            visit_materials(&path, out, depth + 1);
        } else if file_type.is_file()
            && path
                .extension()
                .and_then(|ext| ext.to_str())
                .is_some_and(|ext| ext.eq_ignore_ascii_case("bgsm") || ext.eq_ignore_ascii_case("bgem"))
        {
            out.push(path);
        }
    }
}

/// Convert a material reference (NIF or plugin style, any slash/casing/prefix)
/// into the canonical Data-relative `Materials/...` path.
pub fn normalize_material_data_path(raw: &str) -> Option<String> {
    let normalized = raw.trim().replace('\\', "/");
    let trimmed = normalized.trim_matches('/');
    if trimmed.is_empty() {
        return None;
    }
    let lower = trimmed.to_ascii_lowercase();
    let relative = if let Some(pos) = lower.rfind("materials/") {
        &trimmed[pos + "materials/".len()..]
    } else if let Some(rest) = lower.strip_prefix("data/") {
        &trimmed[trimmed.len() - rest.len()..]
    } else {
        trimmed
    };
    let relative = relative.trim_matches('/');
    if relative.is_empty() {
        return None;
    }
    Some(format!("Materials/{relative}"))
}

/// NIF shader material reference (backslash form with `Materials\` prefix).
pub fn nif_material_path(data_path: &str) -> Result<String, StudioError> {
    let normalized = normalize_material_data_path(data_path)
        .ok_or_else(|| StudioError::Invalid("material path is empty".to_owned()))?;
    let lower = normalized.to_ascii_lowercase();
    if !(lower.ends_with(".bgsm") || lower.ends_with(".bgem")) {
        return Err(StudioError::Invalid(format!(
            "replacement material must be .bgsm or .bgem: {data_path}"
        )));
    }
    Ok(normalized.replace('/', "\\"))
}

/// Convert a texture path stored in a BGSM/BGEM to Data-relative `Textures/...`.
pub fn normalize_texture_path(raw: &str) -> Option<String> {
    let normalized = raw.trim().replace('\\', "/");
    let trimmed = normalized.trim_matches('/');
    if trimmed.is_empty() {
        return None;
    }
    let lower = trimmed.to_ascii_lowercase();
    let relative = if let Some(pos) = lower.rfind("textures/") {
        &trimmed[pos + "textures/".len()..]
    } else {
        trimmed
    };
    let relative = relative.trim_matches('/');
    if relative.is_empty() {
        return None;
    }
    Some(format!("Textures/{relative}"))
}

fn material_data_path_from_file(file: &Path) -> String {
    let mut components: Vec<String> = file
        .components()
        .filter_map(|component| match component {
            std::path::Component::Normal(value) => Some(value.to_string_lossy().into_owned()),
            _ => None,
        })
        .collect();
    if let Some(index) = components
        .iter()
        .rposition(|component| component.eq_ignore_ascii_case("materials"))
    {
        components.drain(0..=index);
        return format!("Materials/{}", components.join("/"));
    }
    let name = file
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| "material.bgsm".to_owned());
    format!("Materials/{name}")
}

fn material_root_from_file(file: &Path) -> PathBuf {
    let mut current = file.parent().map(Path::to_path_buf).unwrap_or_default();
    while !current.as_os_str().is_empty() {
        let is_materials = current
            .file_name()
            .and_then(|name| name.to_str())
            .is_some_and(|name| name.eq_ignore_ascii_case("materials"));
        if is_materials {
            return current.parent().map(Path::to_path_buf).unwrap_or_default();
        }
        current = current.parent().map(Path::to_path_buf).unwrap_or_default();
    }
    file.parent().map(Path::to_path_buf).unwrap_or_default()
}

fn read_u32_le(bytes: &[u8], offset: usize) -> Option<u32> {
    let slice = bytes.get(offset..offset + 4)?;
    Some(u32::from_le_bytes([slice[0], slice[1], slice[2], slice[3]]))
}

fn parse_binary_material_strings(data: &[u8]) -> Vec<String> {
    let limit = data.len().min(400);
    let mut start = None;
    'outer: for offset in 8..limit.saturating_sub(8) {
        let Some(len) = read_u32_le(data, offset) else {
            continue;
        };
        let len = len as usize;
        if !(5..=260).contains(&len) || offset + 4 + len > data.len() {
            continue;
        }
        let raw = &data[offset + 4..offset + 4 + len];
        if raw.last() != Some(&0) {
            continue;
        }
        let Ok(text) = std::str::from_utf8(&raw[..len - 1]) else {
            continue;
        };
        if text.to_ascii_lowercase().contains(".dds")
            && text.chars().all(|ch| (32..127).contains(&(ch as u32)))
        {
            start = Some(offset);
            break 'outer;
        }
    }
    let Some(mut offset) = start else {
        return Vec::new();
    };
    let mut strings = Vec::new();
    while offset + 4 <= data.len() {
        let Some(len) = read_u32_le(data, offset) else {
            break;
        };
        let len = len as usize;
        if !(1..=260).contains(&len) || offset + 4 + len > data.len() {
            break;
        }
        let raw = &data[offset + 4..offset + 4 + len];
        if raw.last() != Some(&0) {
            break;
        }
        let Ok(text) = std::str::from_utf8(&raw[..len - 1]) else {
            break;
        };
        if text.chars().any(|ch| !(32..127).contains(&(ch as u32))) {
            break;
        }
        strings.push(text.to_owned());
        offset += 4 + len;
    }
    strings
}

fn pick_suffix(textures: &[String], suffix: &str) -> Option<String> {
    textures.iter().find_map(|path| {
        let lower = path.to_ascii_lowercase();
        let stem = lower.strip_suffix(".dds").unwrap_or(&lower);
        stem.ends_with(suffix).then(|| path.clone())
    })
}

fn parse_material_bytes(data: &[u8], format: &str) -> (Option<String>, Option<String>, Option<String>, Vec<String>) {
    let trimmed = data
        .iter()
        .position(|byte| !byte.is_ascii_whitespace())
        .map(|index| &data[index..])
        .unwrap_or(data);
    if trimmed.first() == Some(&b'{') {
        if let Ok(value) = serde_json::from_slice::<serde_json::Value>(trimmed) {
            let mut all = Vec::new();
            if let Some(object) = value.as_object() {
                for key in [
                    "sDiffuseTexture",
                    "sNormalTexture",
                    "sSmoothSpecTexture",
                    "sSpecularTexture",
                    "sGreyscaleTexture",
                    "sGlowTexture",
                    "sEnvmapTexture",
                    "sDisplacementTexture",
                    "sWrinklesTexture",
                    "sInnerLayerTexture",
                ] {
                    if let Some(text) = object.get(key).and_then(|value| value.as_str())
                        && let Some(normalized) = normalize_texture_path(text)
                        && !all.iter().any(|existing: &String| existing.eq_ignore_ascii_case(&normalized))
                    {
                        all.push(normalized);
                    }
                }
            }
            let diffuse = value
                .get("sDiffuseTexture")
                .and_then(|value| value.as_str())
                .and_then(normalize_texture_path)
                .or_else(|| pick_suffix(&all, "_d"))
                .or_else(|| all.first().cloned());
            let normal = value
                .get("sNormalTexture")
                .and_then(|value| value.as_str())
                .and_then(normalize_texture_path)
                .or_else(|| pick_suffix(&all, "_n"));
            let specular = value
                .get("sSmoothSpecTexture")
                .and_then(|value| value.as_str())
                .and_then(normalize_texture_path)
                .or_else(|| {
                    value
                        .get("sSpecularTexture")
                        .and_then(|value| value.as_str())
                        .and_then(normalize_texture_path)
                })
                .or_else(|| pick_suffix(&all, "_s"));
            return (diffuse, normal, specular, all);
        }
        return (None, None, None, Vec::new());
    }
    let raw_strings = parse_binary_material_strings(data);
    let mut ordered = Vec::new();
    for raw in raw_strings {
        if let Some(normalized) = normalize_texture_path(&raw) {
            ordered.push(normalized);
        }
    }
    let mut all = Vec::new();
    for normalized in &ordered {
        if !all.iter().any(|existing: &String| existing.eq_ignore_ascii_case(normalized)) {
            all.push(normalized.clone());
        }
    }
    if format.eq_ignore_ascii_case("bgem") {
        let diffuse = pick_suffix(&all, "_d").or_else(|| ordered.first().cloned());
        let normal = pick_suffix(&all, "_n");
        let specular = pick_suffix(&all, "_s");
        (diffuse, normal, specular, all)
    } else {
        // BGSM binary order: diffuse, normal, smooth-spec, greyscale, ...
        let diffuse = ordered.first().cloned();
        let normal = ordered.get(1).cloned().or_else(|| pick_suffix(&all, "_n"));
        let specular = ordered.get(2).cloned().or_else(|| pick_suffix(&all, "_s"));
        (diffuse, normal, specular, all)
    }
}

/// Extract the normalized diffuse texture path from raw `.bgsm`/`.bgem`
/// (binary or Material Editor JSON) material bytes.
pub fn diffuse_texture_from_material_bytes(data: &[u8], format_hint: &str) -> Option<String> {
    let (diffuse, _, _, _) = parse_material_bytes(data, format_hint);
    diffuse
}

fn parse_material_file(path: &Path, label: &str, root: &Path) -> Result<MaterialEntry, StudioError> {
    let bytes = std::fs::read(path)?;
    let raw_format = path
        .extension()
        .and_then(|ext| ext.to_str())
        .map(str::to_ascii_lowercase)
        .unwrap_or_else(|| "bgsm".to_owned());
    let trimmed = bytes
        .iter()
        .position(|byte| !byte.is_ascii_whitespace())
        .map(|index| &bytes[index..])
        .unwrap_or(&bytes);
    let (diffuse, normal, specular, textures) = parse_material_bytes(&bytes, &raw_format);
    let format = if trimmed.first() == Some(&b'{') {
        "json".to_owned()
    } else {
        raw_format
    };
    let data_path = material_data_path_from_file(path);
    let name = Path::new(&data_path)
        .file_stem()
        .map(|stem| stem.to_string_lossy().into_owned())
        .unwrap_or_else(|| data_path.clone());
    Ok(MaterialEntry {
        name,
        data_path,
        format,
        source_label: label.to_owned(),
        source_path: path.display().to_string(),
        root_path: root.display().to_string(),
        diffuse,
        normal,
        specular,
        textures,
    })
}

/// Scan all material roots for `.bgsm`/`.bgem` files (binary or JSON).
pub fn scan_materials(roots: &[MaterialRoot]) -> Vec<MaterialEntry> {
    let mut files: Vec<(MaterialRoot, PathBuf)> = Vec::new();
    for root in roots {
        let mut material_dirs = collect_material_dirs(&root.path);
        material_dirs.sort();
        material_dirs.dedup();
        for material_dir in material_dirs {
            let mut found = Vec::new();
            visit_materials(&material_dir, &mut found, 0);
            for file in found {
                files.push((root.clone(), file));
            }
        }
    }
    let mut entries: Vec<MaterialEntry> = Vec::new();
    let mut seen: BTreeSet<(String, String)> = BTreeSet::new();
    for (root, file) in files {
        let key = (
            material_data_path_from_file(&file).to_ascii_lowercase(),
            file.display().to_string(),
        );
        if !seen.insert(key) {
            continue;
        }
        if let Ok(entry) = parse_material_file(&file, &root.label, &root.path) {
            entries.push(entry);
        }
    }
    entries.sort_by(|a, b| {
        a.name
            .to_ascii_lowercase()
            .cmp(&b.name.to_ascii_lowercase())
            .then_with(|| a.data_path.to_ascii_lowercase().cmp(&b.data_path.to_ascii_lowercase()))
            .then_with(|| a.source_label.cmp(&b.source_label))
    });
    entries
}

/// Filter material entries by name/path/source label/texture path (all terms must match).
pub fn filter_materials<'a>(entries: &'a [MaterialEntry], query: &str) -> Vec<&'a MaterialEntry> {
    let terms: Vec<String> = query
        .split_whitespace()
        .map(|term| term.to_ascii_lowercase())
        .collect();
    if terms.is_empty() {
        return entries.iter().collect();
    }
    entries
        .iter()
        .filter(|entry| {
            let haystack = format!(
                "{} {} {} {} {}",
                entry.name,
                entry.data_path,
                entry.source_label,
                entry.diffuse.as_deref().unwrap_or(""),
                entry.textures.join(" ")
            )
            .to_ascii_lowercase();
            terms.iter().all(|term| haystack.contains(term))
        })
        .collect()
}

/// Resolve a user/CLI material specification: an existing file path, a
/// Data-relative path, or an unambiguous material name from `library`.
pub fn resolve_material(library: &[MaterialEntry], spec: &str) -> Result<MaterialEntry, StudioError> {
    let spec = spec.trim();
    if spec.is_empty() {
        return Err(StudioError::Invalid("material name/path is empty".to_owned()));
    }
    let path = Path::new(spec);
    if path.is_file() {
        let root = material_root_from_file(path);
        return parse_material_file(path, "local", &root);
    }
    let lower = spec.to_ascii_lowercase();
    let looks_like_path = lower.ends_with(".bgsm")
        || lower.ends_with(".bgem")
        || spec.contains('/')
        || spec.contains('\\');
    if looks_like_path {
        let normalized = normalize_material_data_path(spec).ok_or_else(|| {
            StudioError::Invalid(format!("invalid material path '{spec}'"))
        })?;
        if let Some(entry) = library
            .iter()
            .find(|entry| entry.data_path.eq_ignore_ascii_case(&normalized))
        {
            return Ok(entry.clone());
        }
        // A relative/absolute path that exists but was skipped by the extension
        // check above.
        if Path::new(&normalized).is_file() {
            let root = material_root_from_file(Path::new(&normalized));
            return parse_material_file(Path::new(&normalized), "local", &root);
        }
        return Err(StudioError::Invalid(format!(
            "material '{normalized}' not found in the scanned material library"
        )));
    }
    let matches: Vec<&MaterialEntry> = library
        .iter()
        .filter(|entry| {
            entry.name.eq_ignore_ascii_case(spec)
                || Path::new(&entry.data_path)
                    .file_name()
                    .and_then(|name| name.to_str())
                    .is_some_and(|name| name.eq_ignore_ascii_case(spec))
        })
        .collect();
    match matches.len() {
        0 => Err(StudioError::Invalid(format!(
            "material '{spec}' not found (use a file path, Materials/... path, or exact material name)"
        ))),
        1 => Ok(matches[0].clone()),
        count => {
            let sample = matches
                .iter()
                .take(5)
                .map(|entry| entry.data_path.as_str())
                .collect::<Vec<_>>()
                .join(", ");
            Err(StudioError::Invalid(format!(
                "material name '{spec}' is ambiguous ({count} matches: {sample}...); use the full Materials/... path"
            )))
        }
    }
}

/// List material slots (shape, shader material, texture paths) of a NIF.
pub fn inspect_nif_materials(path: &Path) -> Result<Vec<MaterialSlot>, StudioError> {
    let nif = NifFile::open(path)?;
    let names = nif.shape_names()?;
    let mut slots = Vec::new();
    for (index, shape) in names.into_iter().enumerate() {
        let material = nif.shape_material(index as u32).unwrap_or_default();
        let normalized_material = normalize_material_data_path(&material);
        let texture_paths = nif.shape_texture_paths(index as u32).unwrap_or_default();
        slots.push(MaterialSlot {
            shape,
            material,
            normalized_material,
            texture_paths,
        });
    }
    Ok(slots)
}

/// Find NIFs in the same folder as `main_nif` that reference at least one of
/// `material_paths` (e.g. an outfit's `_1st.nif` or a first-person body), and
/// return them as extra swap targets with the same Data-relative mesh folder.
pub fn find_material_sibling_nifs(
    main_nif: &Path,
    main_mesh_path: &str,
    material_paths: &[String],
) -> Vec<MaterialSwapTarget> {
    find_material_sibling_nifs_limit(main_nif, main_mesh_path, material_paths, 8)
}

fn find_material_sibling_nifs_limit(
    main_nif: &Path,
    main_mesh_path: &str,
    material_paths: &[String],
    limit: usize,
) -> Vec<MaterialSwapTarget> {
    let wanted: HashSet<String> = material_paths
        .iter()
        .filter_map(|path| normalize_material_data_path(path))
        .map(|path| path.to_ascii_lowercase())
        .collect();
    if wanted.is_empty() {
        return Vec::new();
    }
    let Some(parent) = main_nif.parent() else {
        return Vec::new();
    };
    let Ok(entries) = std::fs::read_dir(parent) else {
        return Vec::new();
    };
    let Ok(main_mesh_path) = normalize_mesh_path(main_mesh_path) else {
        return Vec::new();
    };
    let mesh_dir = main_mesh_path
        .rsplit_once('/')
        .map(|(dir, _)| dir.to_owned())
        .unwrap_or_default();
    let main_name = main_nif
        .file_name()
        .map(|name| name.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default();
    let mut candidates: Vec<PathBuf> = entries
        .flatten()
        .filter_map(|entry| {
            let path = entry.path();
            if !path.is_file() {
                return None;
            }
            let name = path.file_name()?.to_string_lossy().to_ascii_lowercase();
            if name == main_name || !name.ends_with(".nif") {
                return None;
            }
            Some(path)
        })
        .collect();
    candidates.sort_by_key(|path| path.to_string_lossy().to_ascii_lowercase());
    let mut targets = Vec::new();
    for candidate in candidates {
        let Ok(slots) = inspect_nif_materials(&candidate) else {
            continue;
        };
        let matches = slots.iter().any(|slot| {
            slot.normalized_material
                .as_deref()
                .is_some_and(|material| wanted.contains(&material.to_ascii_lowercase()))
        });
        if !matches {
            continue;
        }
        let Some(file_name) = candidate.file_name().map(|name| name.to_string_lossy().into_owned()) else {
            continue;
        };
        let rel = if mesh_dir.is_empty() {
            file_name
        } else {
            format!("{mesh_dir}/{file_name}")
        };
        if let Ok(mesh_path) = normalize_mesh_path(&rel) {
            targets.push(MaterialSwapTarget {
                source_nif: candidate,
                mesh_path,
            });
        }
        if targets.len() >= limit {
            break;
        }
    }
    targets
}

fn is_first_person_sibling_name(mesh_path: &str) -> bool {
    let name = mesh_path
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or(mesh_path)
        .to_ascii_lowercase();
    name.contains("1st")
        || name.contains("firstperson")
        || name.contains("first_person")
        || name.ends_with("_fp.nif")
        || name.contains("_fp_")
}

fn is_female_first_person_name(mesh_path: &str) -> bool {
    let name = mesh_path
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or(mesh_path)
        .to_ascii_lowercase();
    if name.contains("female")
        || name.contains("1stpersonf")
        || name.contains("firstpersonf")
        || name.contains("_1st_f")
    {
        return true;
    }
    let stem = name.strip_suffix(".nif").unwrap_or(&name);
    let core = stem
        .replace("firstperson", "")
        .replace("1stperson", "")
        .replace("first", "")
        .replace("1st", "")
        .replace("person", "");
    let trimmed = core.trim_matches(|ch: char| !ch.is_ascii_alphanumeric());
    trimmed.starts_with('f') || trimmed.ends_with('f')
}

/// Find sibling first-person NIFs next to `main_nif` sharing an original
/// material and return Data-relative mesh paths `(male/default, female)`.
pub fn detect_first_person_sibling_models(
    main_nif: &Path,
    main_mesh_path: &str,
    original_materials: &[String],
) -> (Option<String>, Option<String>) {
    let mut candidates: Vec<MaterialSwapTarget> =
        find_material_sibling_nifs_limit(main_nif, main_mesh_path, original_materials, usize::MAX)
            .into_iter()
            .filter(|target| is_first_person_sibling_name(&target.mesh_path))
            .collect();
    candidates.sort_by(|a, b| {
        a.mesh_path
            .to_ascii_lowercase()
            .cmp(&b.mesh_path.to_ascii_lowercase())
    });
    let female = candidates
        .iter()
        .find(|target| is_female_first_person_name(&target.mesh_path))
        .map(|target| target.mesh_path.clone());
    let male = candidates
        .iter()
        .find(|target| !is_female_first_person_name(&target.mesh_path))
        .map(|target| target.mesh_path.clone());
    let male = male.or_else(|| female.clone());
    let female = female.or_else(|| male.clone());
    (male, female)
}

fn assignment_matches(assignment: &MaterialAssignment, shape: &str, raw: &str, normalized: Option<&str>) -> bool {
    if assignment.select.trim() == "*" {
        return true;
    }
    if assignment.select.eq_ignore_ascii_case(shape) || assignment.select.eq_ignore_ascii_case(raw) {
        return true;
    }
    if let (Some(select_norm), Some(norm)) = (
        normalize_material_data_path(&assignment.select),
        normalized,
    ) && select_norm.eq_ignore_ascii_case(norm)
    {
        return true;
    }
    false
}

/// Copy `source` to `dest` while rewriting matching shapes' material paths.
pub fn write_swapped_nif(
    source: &Path,
    dest: &Path,
    assignments: &[MaterialAssignment],
) -> Result<NifSwapReport, StudioError> {
    if assignments.is_empty() {
        return Err(StudioError::Invalid(
            "no material swap assignments provided".to_owned(),
        ));
    }
    let nif = NifFile::open(source)?;
    let names = nif.shape_names()?;
    let mut swapped = Vec::new();
    let mut used = vec![false; assignments.len()];
    for (index, shape) in names.iter().enumerate() {
        let raw = nif.shape_material(index as u32).unwrap_or_default();
        let normalized = normalize_material_data_path(&raw);
        let Some((assignment_index, assignment)) = assignments
            .iter()
            .enumerate()
            .find(|(_, assignment)| {
                assignment_matches(assignment, shape, &raw, normalized.as_deref())
            })
        else {
            continue;
        };
        let new_material = nif_material_path(&assignment.replacement)?;
        nif.set_shape_material(index as u32, &new_material)?;
        used[assignment_index] = true;
        swapped.push(SwappedShape {
            shape: shape.clone(),
            original_material: raw,
            original_normalized: normalized,
            new_material,
        });
    }
    if swapped.is_empty() {
        return Err(StudioError::Invalid(format!(
            "no shape in {} matched the material assignment(s)",
            source.display()
        )));
    }
    if let Some(parent) = dest.parent() {
        std::fs::create_dir_all(parent)?;
    }
    nif.save_to(dest)?;
    let unmatched = assignments
        .iter()
        .zip(used)
        .filter(|(_, used)| !used)
        .map(|(assignment, _)| assignment.select.clone())
        .collect();
    Ok(NifSwapReport {
        source: source.display().to_string(),
        output: dest.display().to_string(),
        swapped,
        unmatched,
    })
}

/// Compute a 4x4 average-colour swatch from a Data-relative diffuse texture path.
pub fn texture_swatch(texture_path: &str, resolver: &AssetResolver) -> Option<Vec<[u8; 3]>> {
    let bytes = resolver.read(texture_path).ok()??;
    let (width, height, rgba) = dds::decode_dds(&bytes).ok()?;
    let width = width as usize;
    let height = height as usize;
    if width == 0 || height == 0 || rgba.len() < width * height * 4 {
        return None;
    }
    const GRID: usize = 4;
    let mut grid = Vec::with_capacity(GRID * GRID);
    for gy in 0..GRID {
        for gx in 0..GRID {
            let x0 = gx * width / GRID;
            let x1 = ((gx + 1) * width / GRID).max(x0 + 1).min(width);
            let y0 = gy * height / GRID;
            let y1 = ((gy + 1) * height / GRID).max(y0 + 1).min(height);
            let mut sum = [0u64; 3];
            let mut count = 0u64;
            let step_x = ((x1 - x0) / 4).max(1);
            let step_y = ((y1 - y0) / 4).max(1);
            let mut y = y0;
            while y < y1 {
                let mut x = x0;
                while x < x1 {
                    let index = (y * width + x) * 4;
                    sum[0] += rgba[index] as u64;
                    sum[1] += rgba[index + 1] as u64;
                    sum[2] += rgba[index + 2] as u64;
                    count += 1;
                    x += step_x;
                }
                y += step_y;
            }
            if count == 0 {
                grid.push([32, 36, 44]);
                continue;
            }
            let divisor = count.max(1);
            grid.push([
                (sum[0] / divisor) as u8,
                (sum[1] / divisor) as u8,
                (sum[2] / divisor) as u8,
            ]);
        }
    }
    Some(grid)
}

/// Compute a 4x4 average-colour swatch from the material's diffuse texture.
pub fn material_swatch(entry: &MaterialEntry, resolver: &AssetResolver) -> Option<Vec<[u8; 3]>> {
    let diffuse = entry.diffuse.as_ref()?;
    texture_swatch(diffuse, resolver)
}

/// Deterministic fallback swatch when the diffuse texture is missing or uses an
/// unsupported compression format.
pub fn fallback_swatch(seed: &str) -> Vec<[u8; 3]> {
    let mut hash: u32 = 0x811C_9DC5;
    for byte in seed.as_bytes() {
        hash ^= u32::from(*byte);
        hash = hash.wrapping_mul(0x0100_0193);
    }
    let base = [
        70 + (hash & 0x7F) as u8,
        70 + ((hash >> 8) & 0x7F) as u8,
        70 + ((hash >> 16) & 0x7F) as u8,
    ];
    let mut grid = Vec::with_capacity(16);
    for index in 0..16 {
        let shade = 0.75 + (index % 4) as f32 * 0.06 + (index / 4) as f32 * 0.04;
        grid.push([
            (base[0] as f32 * shade).min(255.0) as u8,
            (base[1] as f32 * shade).min(255.0) as u8,
            (base[2] as f32 * shade).min(255.0) as u8,
        ]);
    }
    grid
}

/// Copy replacement material files and their referenced textures into
/// `dest_root` (a Data-layout root, e.g. `.../Data`).
pub fn bundle_material_assets(
    entries: &[MaterialEntry],
    resolver: &AssetResolver,
    dest_root: &Path,
) -> Result<MaterialBundleReport, StudioError> {
    let mut report = MaterialBundleReport::default();
    let mut seen_materials = HashSet::new();
    let mut seen_textures = HashSet::new();
    for entry in entries {
        if !seen_materials.insert(entry.data_path.to_ascii_lowercase()) {
            continue;
        }
        let source = Path::new(&entry.source_path);
        let dest = dest_root.join(&entry.data_path);
        if let Some(parent) = dest.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::copy(source, &dest)?;
        report.materials_copied.push(entry.data_path.clone());
        for texture in &entry.textures {
            if !seen_textures.insert(texture.to_ascii_lowercase()) {
                continue;
            }
            match resolver.read(texture)? {
                Some(bytes) => {
                    let dest = dest_root.join(texture);
                    if let Some(parent) = dest.parent() {
                        std::fs::create_dir_all(parent)?;
                    }
                    std::fs::write(&dest, &bytes)?;
                    report.textures_copied.push(texture.clone());
                }
                None => report.missing_textures.push(texture.clone()),
            }
        }
    }
    report.materials_copied.sort();
    report.textures_copied.sort();
    report.missing_textures.sort();
    Ok(report)
}

fn safe_data_relative(path: &str, fallback_prefix: &str) -> Result<String, StudioError> {
    let normalized = path.trim().replace('\\', "/");
    let trimmed = normalized.trim_matches('/');
    if trimmed.is_empty()
        || trimmed.split('/').any(|part| part == ".." || part == ".")
        || trimmed.contains(':')
    {
        return Err(StudioError::Invalid(format!(
            "invalid Data-relative path '{path}'"
        )));
    }
    let lower = trimmed.to_ascii_lowercase();
    if lower.starts_with("data/") {
        return Ok(trimmed["data/".len()..].to_owned());
    }
    if lower.starts_with(&fallback_prefix.to_ascii_lowercase()) {
        return Ok(trimmed.to_owned());
    }
    Ok(format!("{fallback_prefix}{trimmed}"))
}

/// Normalize a mesh path for a generated mod (`Meshes/...nif`).
pub fn normalize_mesh_path(path: &str) -> Result<String, StudioError> {
    let safe = safe_data_relative(path, "Meshes/")?;
    if !safe.to_ascii_lowercase().ends_with(".nif") {
        return Err(StudioError::Invalid(format!(
            "mesh path must end with .nif: {path}"
        )));
    }
    if safe.matches('/').count() == 0 {
        return Ok(format!("Meshes/{safe}"));
    }
    let first = safe.split('/').next().unwrap_or("");
    if first.eq_ignore_ascii_case("meshes") {
        Ok(safe)
    } else {
        Ok(format!("Meshes/{safe}"))
    }
}

/// Derive MSWP material substitutions from the shapes selected by
/// `assignments` in `nif`. Only shapes with a material already set in the NIF
/// can participate in a runtime MSWP swap.
pub fn material_substitutions_for_assignments(
    nif: &Path,
    assignments: &[MaterialAssignment],
) -> Result<Vec<plugin::MaterialSwapSubstitution>, StudioError> {
    if assignments.is_empty() {
        return Err(StudioError::Invalid(
            "no material swap assignments provided".to_owned(),
        ));
    }
    let slots = inspect_nif_materials(nif)?;
    let mut substitutions: Vec<plugin::MaterialSwapSubstitution> = Vec::new();
    let mut matched_any = false;
    for slot in slots {
        let normalized = slot.normalized_material.as_deref();
        let Some(assignment) = assignments
            .iter()
            .find(|assignment| assignment_matches(assignment, &slot.shape, &slot.material, normalized))
        else {
            continue;
        };
        matched_any = true;
        let Some(original) = slot.normalized_material.clone() else {
            continue;
        };
        let replacement = normalize_material_data_path(&assignment.replacement).ok_or_else(|| {
            StudioError::Invalid(format!(
                "invalid replacement material path '{}'",
                assignment.replacement
            ))
        })?;
        if original.eq_ignore_ascii_case(&replacement) {
            continue;
        }
        if !substitutions
            .iter()
            .any(|existing| existing.original.eq_ignore_ascii_case(&original))
        {
            substitutions.push(plugin::MaterialSwapSubstitution {
                original,
                replacement,
            });
        }
    }
    if !matched_any {
        return Err(StudioError::Invalid(format!(
            "no shape in {} matched the material assignment(s)",
            nif.display()
        )));
    }
    if substitutions.is_empty() {
        return Err(StudioError::Invalid(format!(
            "no material-bound shape in {} could be used for an MSWP swap",
            nif.display()
        )));
    }
    Ok(substitutions)
}

fn sanitize_plugin_file_stem(raw: &str) -> String {
    let mut out = String::new();
    for ch in raw.chars() {
        if ch.is_ascii_alphanumeric() || ch == '_' || ch == '-' {
            out.push(ch);
        } else if !out.ends_with('_') {
            out.push('_');
        }
    }
    let trimmed = out.trim_matches('_');
    if trimmed.is_empty() {
        "ModSmith_MaterialSwap".to_owned()
    } else {
        trimmed.chars().take(48).collect()
    }
}

fn normalize_plugin_filename(raw: Option<&str>, item_name: &str) -> String {
    if let Some(raw) = raw.map(str::trim).filter(|value| !value.is_empty()) {
        let base = raw
            .trim_end_matches(".esl")
            .trim_end_matches(".ESL")
            .trim_end_matches(".esp")
            .trim_end_matches(".ESP");
        let stem = sanitize_plugin_file_stem(base);
        if raw.to_ascii_lowercase().ends_with(".esp") {
            return format!("{stem}.esp");
        }
        return format!("{stem}.esl");
    }
    format!("ModSmith_{}.esl", sanitize_plugin_file_stem(item_name))
}

/// Build a Data-layout zip for a dynamic Armor Workbench material-swap skin:
/// an `MSWP` + `OMOD` + keywords + recipe plugin, a new craftable ARMO item
/// referencing the original (unmodified) NIF, plus the replacement material
/// files and textures. The target NIF itself is NOT copied or rewritten; the
/// source mod that provides it must remain installed/enabled.
#[allow(clippy::too_many_arguments)]
pub fn build_material_swap_workbench_zip(
    zip_path: &Path,
    source_nif: &Path,
    mesh_path: &str,
    assignments: &[MaterialAssignment],
    entries: &[MaterialEntry],
    resolver: &AssetResolver,
    bundle_textures: bool,
    options: &WorkbenchSwapSpec,
) -> Result<WorkbenchSwapBuildReport, StudioError> {
    let normalized_mesh_path = normalize_mesh_path(mesh_path)?;
    let substitutions = material_substitutions_for_assignments(source_nif, assignments)?;
    let (first_person_male, first_person_female) = if options.armor_override.is_some() {
        (None, None)
    } else {
        let mut male = options
            .first_person_male
            .as_deref()
            .map(str::trim)
            .filter(|path| !path.is_empty())
            .map(str::to_owned);
        let mut female = options
            .first_person_female
            .as_deref()
            .map(str::trim)
            .filter(|path| !path.is_empty())
            .map(str::to_owned);
        if male.is_none() && female.is_none() && options.auto_first_person {
            let originals: Vec<String> = substitutions
                .iter()
                .map(|pair| pair.original.clone())
                .collect();
            let (auto_male, auto_female) = detect_first_person_sibling_models(
                source_nif,
                &normalized_mesh_path,
                &originals,
            );
            male = auto_male;
            female = auto_female;
        }
        (male, female)
    };
    let plugin_file = normalize_plugin_filename(
        options.plugin_filename.as_deref(),
        &options.item_name,
    );
    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or(0);
    let temp_dir = std::env::temp_dir().join(format!(
        "modsmith-material-workbench-{}-{nonce}",
        std::process::id()
    ));
    std::fs::create_dir_all(&temp_dir)?;
    let plugin_temp_path = temp_dir.join(&plugin_file);
    let mut plugin_spec = plugin::ClothingPluginSpec::new(&options.item_name, &normalized_mesh_path);
    plugin_spec.editor_id = options.editor_id.clone();
    plugin_spec.value = options.value;
    plugin_spec.weight = options.weight;
    plugin_spec.slot_mask = options.slot_mask;
    plugin_spec.category_name = options.category_name.clone();
    plugin_spec.light = options.light && plugin_file.to_ascii_lowercase().ends_with(".esl");
    plugin_spec.author = options.author.clone();
    plugin_spec.description = options.description.clone();
    plugin_spec.first_person_male = first_person_male.clone();
    plugin_spec.first_person_female = first_person_female.clone();
    plugin_spec.armor_override = options.armor_override.clone();
    plugin_spec.workbench_skin = Some(plugin::WorkbenchSkinSpec {
        skin_name: options.skin_name.clone(),
        attach_point_label: options.attach_point_label.clone(),
        substitutions: substitutions
            .iter()
            .map(|pair| plugin::MaterialSwapSubstitution {
                original: pair.original.clone(),
                replacement: pair.replacement.clone(),
            })
            .collect(),
        recipe_components: options.components.clone(),
    });
    let mut plugin_report = match plugin::write_clothing_plugin(&plugin_temp_path, &plugin_spec) {
        Ok(report) => report,
        Err(error) => {
            let _ = std::fs::remove_dir_all(&temp_dir);
            return Err(error);
        }
    };
    plugin_report.path = format!("Data/{plugin_file}");
    let plugin_bytes = match std::fs::read(&plugin_temp_path) {
        Ok(bytes) => bytes,
        Err(error) => {
            let _ = std::fs::remove_dir_all(&temp_dir);
            return Err(StudioError::Io(error.to_string()));
        }
    };
    let mut files = Vec::new();
    let mut materials = Vec::new();
    let mut textures = Vec::new();
    let mut missing_textures = Vec::new();
    let zip_result = (|| -> Result<(), StudioError> {
        let file = std::fs::File::create(zip_path)?;
        let mut writer = zip::ZipWriter::new(file);
        let zip_options = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Deflated);
        let mut add_bytes = |writer: &mut zip::ZipWriter<std::fs::File>,
                             rel: &str,
                             bytes: &[u8]|
         -> Result<(), StudioError> {
            writer
                .start_file(format!("Data/{rel}"), zip_options)
                .map_err(|error| StudioError::Io(format!("zip entry {rel}: {error}")))?;
            std::io::Write::write_all(writer, bytes)?;
            files.push(rel.to_owned());
            Ok(())
        };
        add_bytes(&mut writer, &plugin_file, &plugin_bytes)?;
        let mut seen_materials = HashSet::new();
        let mut seen_textures = HashSet::new();
        for entry in entries {
            if !seen_materials.insert(entry.data_path.to_ascii_lowercase()) {
                continue;
            }
            let bytes = std::fs::read(&entry.source_path)?;
            let rel = normalize_material_data_path(&entry.data_path)
                .ok_or_else(|| StudioError::Invalid("invalid material data path".to_owned()))?;
            add_bytes(&mut writer, &rel, &bytes)?;
            materials.push(rel);
            if bundle_textures {
                for texture in &entry.textures {
                    if !seen_textures.insert(texture.to_ascii_lowercase()) {
                        continue;
                    }
                    match resolver.read(texture)? {
                        Some(bytes) => {
                            let rel = normalize_texture_path(texture).ok_or_else(|| {
                                StudioError::Invalid("invalid texture path".to_owned())
                            })?;
                            add_bytes(&mut writer, &rel, &bytes)?;
                            textures.push(rel);
                        }
                        None => missing_textures.push(texture.clone()),
                    }
                }
            }
        }
        writer
            .finish()
            .map_err(|error| StudioError::Io(format!("finish zip: {error}")))?;
        Ok(())
    })();
    let _ = std::fs::remove_dir_all(&temp_dir);
    zip_result?;
    materials.sort();
    textures.sort();
    missing_textures.sort();
    files.sort();
    let first_person_male = plugin_report.first_person_male.clone();
    let first_person_female = plugin_report.first_person_female.clone();
    let armor_override = plugin_report.armor_override.clone();
    Ok(WorkbenchSwapBuildReport {
        mesh_path: normalized_mesh_path,
        plugin_file,
        plugin: plugin_report,
        files,
        materials,
        textures,
        missing_textures,
        substitutions,
        first_person_male,
        first_person_female,
        armor_override,
    })
}

/// Build a Data-layout zip for a static material swap: the modified NIF(s),
/// replacement material file(s), and (unless disabled) their textures.
pub fn build_material_swap_zip(
    zip_path: &Path,
    source_nif: &Path,
    mesh_path: &str,
    assignments: &[MaterialAssignment],
    entries: &[MaterialEntry],
    resolver: &AssetResolver,
    bundle_textures: bool,
) -> Result<MaterialSwapBuildReport, StudioError> {
    build_material_swap_zip_multi(
        zip_path,
        &[MaterialSwapTarget {
            source_nif: source_nif.to_path_buf(),
            mesh_path: mesh_path.to_owned(),
        }],
        assignments,
        entries,
        resolver,
        bundle_textures,
    )
}

/// Multi-NIF variant of [`build_material_swap_zip`], used to swap e.g. an outfit
/// and its first-person sibling NIFs in one mod.
pub fn build_material_swap_zip_multi(
    zip_path: &Path,
    targets: &[MaterialSwapTarget],
    assignments: &[MaterialAssignment],
    entries: &[MaterialEntry],
    resolver: &AssetResolver,
    bundle_textures: bool,
) -> Result<MaterialSwapBuildReport, StudioError> {
    if targets.is_empty() {
        return Err(StudioError::Invalid(
            "no target NIFs provided for material swap".to_owned(),
        ));
    }
    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or(0);
    let temp_dir = std::env::temp_dir().join(format!(
        "modsmith-material-swap-{}-{nonce}",
        std::process::id()
    ));
    std::fs::create_dir_all(&temp_dir)?;
    let mut normalized_targets: Vec<(String, PathBuf, PathBuf)> = Vec::new();
    let mut seen_mesh_paths = HashSet::new();
    for (index, target) in targets.iter().enumerate() {
        let mesh_path = normalize_mesh_path(&target.mesh_path)?;
        if !seen_mesh_paths.insert(mesh_path.to_ascii_lowercase()) {
            let _ = std::fs::remove_dir_all(&temp_dir);
            return Err(StudioError::Invalid(format!(
                "duplicate mesh path in material swap target: {mesh_path}"
            )));
        }
        let temp_nif = temp_dir.join(format!("swapped-{index}.nif"));
        if let Err(error) = write_swapped_nif(&target.source_nif, &temp_nif, assignments) {
            let _ = std::fs::remove_dir_all(&temp_dir);
            return Err(error);
        }
        normalized_targets.push((mesh_path, temp_nif, target.source_nif.clone()));
    }
    // Build per-NIF swap reports from the rewritten temp NIFs.
    let mut swaps: Vec<NifSwapReport> = Vec::new();
    for (mesh_path, temp_nif, source) in &normalized_targets {
        let info_slots = inspect_nif_materials(temp_nif)?;
        let mut swapped_shapes = Vec::new();
        for slot in info_slots {
            let normalized = slot.normalized_material.clone();
            let Some(assignment) = assignments.iter().find(|assignment| {
                assignment_matches(assignment, &slot.shape, &slot.material, normalized.as_deref())
            }) else {
                continue;
            };
            let new_material = nif_material_path(&assignment.replacement)?;
            swapped_shapes.push(SwappedShape {
                shape: slot.shape,
                original_material: slot.material,
                original_normalized: normalized,
                new_material,
            });
        }
        let mut unmatched = Vec::new();
        for assignment in assignments {
            if !swapped_shapes.iter().any(|shape| {
                assignment_matches(
                    assignment,
                    &shape.shape,
                    &shape.original_material,
                    shape.original_normalized.as_deref(),
                )
            }) {
                unmatched.push(assignment.select.clone());
            }
        }
        swaps.push(NifSwapReport {
            source: source.display().to_string(),
            output: format!("Data/{mesh_path}"),
            swapped: swapped_shapes,
            unmatched,
        });
    }
    let mut files = Vec::new();
    let mut materials = Vec::new();
    let mut textures = Vec::new();
    let mut missing_textures = Vec::new();
    let zip_result = (|| -> Result<(), StudioError> {
        let file = std::fs::File::create(zip_path)?;
        let mut writer = zip::ZipWriter::new(file);
        let options = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Deflated);
        let mut add_bytes = |writer: &mut zip::ZipWriter<std::fs::File>,
                             rel: &str,
                             bytes: &[u8]|
         -> Result<(), StudioError> {
            writer
                .start_file(format!("Data/{rel}"), options)
                .map_err(|error| StudioError::Io(format!("zip entry {rel}: {error}")))?;
            std::io::Write::write_all(writer, bytes)?;
            files.push(rel.to_owned());
            Ok(())
        };
        for (mesh_path, temp_nif, _) in &normalized_targets {
            let swapped_bytes = std::fs::read(temp_nif)?;
            add_bytes(&mut writer, mesh_path, &swapped_bytes)?;
        }
        let mut seen_materials = HashSet::new();
        let mut seen_textures = HashSet::new();
        for entry in entries {
            if !seen_materials.insert(entry.data_path.to_ascii_lowercase()) {
                continue;
            }
            let bytes = std::fs::read(&entry.source_path)?;
            let rel = normalize_material_data_path(&entry.data_path)
                .ok_or_else(|| StudioError::Invalid("invalid material data path".to_owned()))?;
            add_bytes(&mut writer, &rel, &bytes)?;
            materials.push(rel);
            if bundle_textures {
                for texture in &entry.textures {
                    if !seen_textures.insert(texture.to_ascii_lowercase()) {
                        continue;
                    }
                    match resolver.read(texture)? {
                        Some(bytes) => {
                            let rel = normalize_texture_path(texture).ok_or_else(|| {
                                StudioError::Invalid("invalid texture path".to_owned())
                            })?;
                            add_bytes(&mut writer, &rel, &bytes)?;
                            textures.push(rel);
                        }
                        None => missing_textures.push(texture.clone()),
                    }
                }
            }
        }
        writer
            .finish()
            .map_err(|error| StudioError::Io(format!("finish zip: {error}")))?;
        Ok(())
    })();
    let _ = std::fs::remove_dir_all(&temp_dir);
    zip_result?;
    materials.sort();
    textures.sort();
    missing_textures.sort();
    files.sort();
    let mesh_paths: Vec<String> = normalized_targets
        .iter()
        .map(|(mesh_path, _, _)| mesh_path.clone())
        .collect();
    let mesh_path = mesh_paths
        .first()
        .cloned()
        .unwrap_or_else(|| "Meshes/Outfit.nif".to_owned());
    let swap = swaps
        .first()
        .cloned()
        .ok_or_else(|| StudioError::Invalid("material swap produced no NIF report".to_owned()))?;
    Ok(MaterialSwapBuildReport {
        mesh_path,
        mesh_paths,
        files,
        swap,
        swaps,
        materials,
        textures,
        missing_textures,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "modsmith-materials-test-{tag}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|duration| duration.as_nanos())
                .unwrap_or(0)
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn json_material(diffuse: &str, normal: &str, specular: &str) -> Vec<u8> {
        format!(
            r#"{{"sDiffuseTexture":"{diffuse}","sNormalTexture":"{normal}","sSmoothSpecTexture":"{specular}"}}"#
        )
        .into_bytes()
    }

    #[test]
    fn normalizes_material_and_texture_paths() {
        assert_eq!(
            normalize_material_data_path(r"Data\Materials\Armor\Coat.BGSM").as_deref(),
            Some("Materials/Armor/Coat.BGSM")
        );
        assert_eq!(
            normalize_material_data_path("Armor/Coat.bgsm").as_deref(),
            Some("Materials/Armor/Coat.bgsm")
        );
        assert_eq!(
            normalize_texture_path(r"Data\Textures\Actors\Body_d.dds").as_deref(),
            Some("Textures/Actors/Body_d.dds")
        );
        assert_eq!(
            normalize_texture_path("Actors/Body_n.dds").as_deref(),
            Some("Textures/Actors/Body_n.dds")
        );
        assert_eq!(
            nif_material_path("Materials/Armor/Coat.BGSM").unwrap(),
            r"Materials\Armor\Coat.BGSM"
        );
        assert!(nif_material_path("Materials/Armor/Coat.txt").is_err());
    }

    #[test]
    fn parses_binary_bgsm_strings() {
        // Minimal BGSM-like prefix with three length-prefixed texture strings.
        let mut bytes = vec![0u8; 65];
        bytes[0..4].copy_from_slice(b"BGSM");
        for text in [
            "Actors/Character/Body_d.dds",
            "Actors/Character/Body_n.dds",
            "Actors/Character/Body_s.dds",
        ] {
            let len = (text.len() + 1) as u32;
            bytes.extend_from_slice(&len.to_le_bytes());
            bytes.extend_from_slice(text.as_bytes());
            bytes.push(0);
        }
        let (diffuse, normal, specular, all) = parse_material_bytes(&bytes, "bgsm");
        assert_eq!(diffuse.as_deref(), Some("Textures/Actors/Character/Body_d.dds"));
        assert_eq!(normal.as_deref(), Some("Textures/Actors/Character/Body_n.dds"));
        assert_eq!(specular.as_deref(), Some("Textures/Actors/Character/Body_s.dds"));
        assert_eq!(all.len(), 3);
    }

    #[test]
    fn scans_json_and_binary_materials_with_roots() {
        let dir = temp_dir("scan");
        let mod_a = dir.join("Mod A");
        std::fs::create_dir_all(mod_a.join("Materials/Armor")).unwrap();
        std::fs::write(
            mod_a.join("Materials/Armor/Coat.bgsm"),
            json_material("Armor/Coat_d.dds", "Armor/Coat_n.dds", "Armor/Coat_s.dds"),
        )
        .unwrap();
        let mod_b = dir.join("Mod B");
        std::fs::create_dir_all(mod_b.join("materials/Armor")).unwrap();
        let mut binary = vec![0u8; 65];
        binary[0..4].copy_from_slice(b"BGSM");
        let text = "Armor/Skin_d.dds";
        binary.extend_from_slice(&((text.len() + 1) as u32).to_le_bytes());
        binary.extend_from_slice(text.as_bytes());
        binary.push(0);
        std::fs::write(mod_b.join("materials/Armor/Skin.bgsm"), binary).unwrap();
        let roots = vec![
            MaterialRoot { label: "Mod A".to_owned(), path: mod_a },
            MaterialRoot { label: "Mod B".to_owned(), path: mod_b },
        ];
        let entries = scan_materials(&roots);
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0].name, "Coat");
        assert_eq!(entries[0].data_path, "Materials/Armor/Coat.bgsm");
        assert_eq!(entries[0].format, "json");
        assert_eq!(entries[0].source_label, "Mod A");
        assert_eq!(entries[0].diffuse.as_deref(), Some("Textures/Armor/Coat_d.dds"));
        assert_eq!(entries[1].name, "Skin");
        assert_eq!(entries[1].diffuse.as_deref(), Some("Textures/Armor/Skin_d.dds"));
        assert_eq!(entries[1].normal, None);
        assert_eq!(entries[1].specular, None);
        assert_eq!(filter_materials(&entries, "coat armor").len(), 1);
        assert_eq!(resolve_material(&entries, "Coat").unwrap().data_path, "Materials/Armor/Coat.bgsm");
        assert_eq!(
            resolve_material(&entries, "materials/armor/skin.bgsm").unwrap().name,
            "Skin"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn classifies_first_person_sibling_mesh_names() {
        assert!(is_first_person_sibling_name("Armor/Outfit/outfit_1st.nif"));
        assert!(is_first_person_sibling_name("Armor/1stPersonFemaleBody.nif"));
        assert!(is_first_person_sibling_name("Armor/FOutfit1stPerson.nif"));
        assert!(is_first_person_sibling_name("Armor/outfit_fp.nif"));
        assert!(!is_first_person_sibling_name("Armor/outfit.nif"));
        assert!(is_female_first_person_name("Actors/Character/1stPersonFemaleBody.nif"));
        assert!(is_female_first_person_name("Armor/OutfitF1st.nif"));
        assert!(is_female_first_person_name("Armor/outfit_1st_f.nif"));
        assert!(!is_female_first_person_name("Armor/outfit_1st.nif"));
        let spec = WorkbenchSwapSpec::new("Outfit", "Skin");
        assert!(spec.auto_first_person);
        assert!(spec.armor_override.is_none());
    }

    #[test]
    fn normalizes_mesh_paths() {
        assert_eq!(normalize_mesh_path("Meshes\\Armor\\Coat.nif").unwrap(), "Meshes/Armor/Coat.nif");
        assert_eq!(normalize_mesh_path("Armor/Coat.nif").unwrap(), "Meshes/Armor/Coat.nif");
        assert_eq!(normalize_mesh_path("Data/Meshes/Armor/Coat.nif").unwrap(), "Meshes/Armor/Coat.nif");
        assert!(normalize_mesh_path("../evil.nif").is_err());
        assert!(normalize_mesh_path("Meshes/Armor/Coat.txt").is_err());
    }

    #[test]
    fn fallback_swatch_is_deterministic() {
        assert_eq!(fallback_swatch("Armor/Coat"), fallback_swatch("Armor/Coat"));
        assert_eq!(fallback_swatch("Armor/Coat").len(), 16);
        assert_ne!(fallback_swatch("Armor/Coat"), fallback_swatch("Armor/Hat"));
    }
}
