use std::collections::{BTreeMap, HashMap};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use modsmith_core::games;
use modsmith_core::precombines;
use modsmith_core::store::Store;

use crate::StudioError;
use crate::assets::AssetResolver;
use crate::nif::{self, InlinePrecombineSource};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PrecombineBuildHashReport {
    pub hash: String,
    pub file: String,
    pub refs: usize,
    pub source_shapes: usize,
    pub skipped_shapes: usize,
    pub nif_bytes: usize,
    pub note: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PrecombineBuildCellReport {
    pub key: String,
    pub editor_id: Option<String>,
    pub hashes: Vec<PrecombineBuildHashReport>,
    pub skipped_extra_refs: usize,
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PrecombineBuildReport {
    pub name: String,
    pub profile: String,
    pub dry_run: bool,
    pub mod_id: Option<String>,
    pub category: Option<String>,
    pub enabled_in: Option<String>,
    pub files_written: usize,
    pub total_shapes: usize,
    pub total_skipped_shapes: usize,
    pub cells: Vec<PrecombineBuildCellReport>,
    pub warnings: Vec<String>,
    pub note: String,
}

fn normalize_model_path(raw: &str) -> String {
    let lower = raw.replace('\\', "/").to_ascii_lowercase();
    let trimmed = lower.trim_start_matches('/');
    if trimmed.starts_with("meshes/") {
        trimmed.to_owned()
    } else {
        format!("meshes/{trimmed}")
    }
}

fn maybe_unzlib(bytes: Vec<u8>) -> Result<Vec<u8>, StudioError> {
    if bytes.first().copied() == Some(0x78) {
        let mut decoder = flate2::read::ZlibDecoder::new(bytes.as_slice());
        let mut out = Vec::new();
        decoder
            .read_to_end(&mut out)
            .map_err(|error| StudioError::Invalid(format!("zlib source NIF failed: {error}")))?;
        if out.starts_with(b"Gamebryo File Format") {
            return Ok(out);
        }
    }
    Ok(bytes)
}

fn rotation_matrix_zyx(rx: f32, ry: f32, rz: f32) -> [f32; 9] {
    let (sx, cx) = rx.sin_cos();
    let (sy, cy) = ry.sin_cos();
    let (sz, cz) = rz.sin_cos();
    // R = Rz(rz) * Ry(ry) * Rx(rx), row-major 3x3.
    [
        cz * cy,
        cz * sy * sx - sz * cx,
        cz * sy * cx + sz * sx,
        sz * cy,
        sz * sy * sx + cz * cx,
        sz * sy * cx - cz * sx,
        -sy,
        cy * sx,
        cy * cx,
    ]
}

fn unique_label(base: &str, used: &mut HashMap<String, u32>) -> String {
    let count = used.entry(base.to_owned()).or_insert(0);
    let label = format!("{base}_{count}");
    *count += 1;
    label
}

/// Build an own offline precombine test mod for eligible static references
/// in base Fallout 4 cells. Output is a new PATCHES store mod with loose
/// `Meshes/PreCombined/*_OC.NIF` overrides; no existing file is edited and
/// collision/physics/previs files are intentionally not generated yet.
#[allow(clippy::too_many_arguments)]
pub fn build_inline_precombine_mod(
    store: &Store,
    profile_name: &str,
    cells: &[String],
    scrap_opt_in: &[String],
    name: &str,
    dry_run: bool,
    enable_profile: Option<&str>,
    game_path: Option<&Path>,
) -> Result<PrecombineBuildReport, StudioError> {
    let name = name.trim();
    if name.is_empty() {
        return Err(StudioError::Invalid("precombine mod name is empty".to_owned()));
    }
    if !scrap_opt_in.is_empty() {
        return Err(StudioError::Invalid(
            "scrap opt-in changes CELL XCRI pairs and needs the plugin override path; run 3b builder without --scrap-opt-in for the inline visual precombine test".to_owned(),
        ));
    }
    let profile = store
        .load_profile(profile_name)
        .map_err(|error| StudioError::Invalid(error.to_string()))?;
    if profile.game != "fo4" {
        return Err(StudioError::Invalid(format!(
            "precombine builder is Fallout 4 only (profile '{}' is '{}')",
            profile_name, profile.game
        )));
    }
    let install = games::detect_fo4(game_path)
        .map_err(|error| StudioError::Invalid(error.to_string()))?
        .ok_or_else(|| StudioError::Invalid("Fallout 4 install not found".to_owned()))?;
    let data_dir = PathBuf::from(install.data_dir);
    let plan = precombines::plan_base_precombine_cells(
        store,
        profile_name,
        cells,
        game_path,
        &[],
    )
    .map_err(|error| StudioError::Invalid(error.to_string()))?;

    let mut ba2_paths = Vec::new();
    for archive in ["Fallout4 - MeshesExtra.ba2", "Fallout4 - Meshes.ba2"] {
        let candidate = data_dir.join(archive);
        if candidate.is_file() {
            ba2_paths.push(candidate);
        }
    }
    let resolver = AssetResolver::new(std::slice::from_ref(&data_dir), &ba2_paths)?;

    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or(0);
    let temp_dir = store
        .tmp_dir()
        .join(format!("precombine-build-{}-{stamp}", std::process::id()));
    let source_dir = temp_dir.join("sources");
    let output_root = temp_dir.join("mod/Data");
    std::fs::create_dir_all(&source_dir)?;
    std::fs::create_dir_all(output_root.join("Meshes/PreCombined"))?;

    let result = (|| -> Result<PrecombineBuildReport, StudioError> {
        let mut report = PrecombineBuildReport {
            name: name.to_owned(),
            profile: profile_name.to_owned(),
            dry_run,
            mod_id: None,
            category: None,
            enabled_in: None,
            files_written: 0,
            total_shapes: 0,
            total_skipped_shapes: 0,
            cells: Vec::new(),
            warnings: plan.warnings.clone(),
            note: "inline visual precombine builder (step 3b): standard BSTriShape geometry baked from static source meshes; no CSG, no previs, no physics/collision regeneration, no scrap opt-in yet".to_owned(),
        };
        let mut source_cache: HashMap<String, PathBuf> = HashMap::new();
        let mut source_index = 0usize;
        let mut cell_reports = Vec::new();
        for cell in &plan.cells {
            let mut by_hash: BTreeMap<String, Vec<&precombines::PrecombineBaseRefPlan>> =
                BTreeMap::new();
            let mut skipped_extra_refs = 0usize;
            let mut cell_warnings = Vec::new();
            for reference in &cell.refs {
                if reference.in_base_xcri {
                    if !reference.eligible {
                        cell_warnings.push(format!(
                            "{}: base-XCRI reference is not eligible: {}",
                            reference.refr_form_id,
                            reference.exclusion_reasons.join(", ")
                        ));
                        continue;
                    }
                    let Some(hash) = reference.base_xcri_hash.as_ref() else {
                        cell_warnings.push(format!(
                            "{}: base-XCRI reference has no mesh hash",
                            reference.refr_form_id
                        ));
                        continue;
                    };
                    by_hash.entry(hash.clone()).or_default().push(reference);
                } else if reference.eligible {
                    skipped_extra_refs += 1;
                }
            }
            if cell_warnings
                .iter()
                .any(|warning| warning.contains("not eligible") || warning.contains("no mesh hash"))
            {
                return Err(StudioError::Invalid(format!(
                    "cell {} cannot be rebuilt safely: {}",
                    cell.key,
                    cell_warnings.join("; ")
                )));
            }
            let mut hash_reports = Vec::new();
            for hash in &cell.xcri_mesh_hashes {
                let hash_upper = hash.to_ascii_uppercase();
                let Some(references) = by_hash.get(&hash_upper) else {
                    cell_warnings.push(format!("hash {hash_upper}: no references in planner output"));
                    continue;
                };
                let mut sources = Vec::new();
                let mut used_labels = HashMap::new();
                for reference in references {
                    let Some(model) = reference.model.as_deref() else {
                        return Err(StudioError::Invalid(format!(
                            "{}: missing model path",
                            reference.refr_form_id
                        )));
                    };
                    let logical = normalize_model_path(model);
                    let source_path = if let Some(path) = source_cache.get(&logical) {
                        path.clone()
                    } else {
                        let bytes = resolver.read(&logical)?.ok_or_else(|| {
                            StudioError::Invalid(format!(
                                "source model not found in loose Data/BA2: {logical}"
                            ))
                        })?;
                        let bytes = maybe_unzlib(bytes)?;
                        if !bytes.starts_with(b"Gamebryo File Format") {
                            return Err(StudioError::Invalid(format!(
                                "source model is not a readable NIF: {logical}"
                            )));
                        }
                        source_index += 1;
                        let path = source_dir.join(format!("source_{source_index}.nif"));
                        std::fs::write(&path, &bytes)?;
                        source_cache.insert(logical.clone(), path.clone());
                        path
                    };
                    let rotation = reference.rotation.unwrap_or([0.0, 0.0, 0.0]);
                    let translation = reference.position.unwrap_or([0.0, 0.0, 0.0]);
                    let base_label = format!("{:06X}", reference.refr_form_id_u32());
                    let label = unique_label(&base_label, &mut used_labels);
                    sources.push(InlinePrecombineSource {
                        path: source_path,
                        label,
                        translation,
                        rotation: rotation_matrix_zyx(rotation[0], rotation[1], rotation[2]),
                        scale: reference.scale.unwrap_or(1.0),
                    });
                }
                if sources.is_empty() {
                    cell_warnings.push(format!("hash {hash_upper}: no usable source references"));
                    continue;
                }
                let cell_low = cell
                    .key
                    .split(':')
                    .next_back()
                    .unwrap_or("00000000")
                    .to_ascii_uppercase();
                let cell_low = format!("{cell_low:0>8}");
                let stem = format!("{cell_low}_{hash_upper}_OC.NIF");
                let out_path = output_root.join("Meshes/PreCombined").join(&stem);
                let outcome = nif::build_inline_precombine(&out_path, &stem, &sources)?;
                if outcome.shapes == 0 {
                    return Err(StudioError::Invalid(format!(
                        "built {stem} but no renderable static shapes were produced"
                    )));
                }
                let nif_bytes = std::fs::metadata(&out_path)?.len() as usize;
                report.total_shapes += outcome.shapes as usize;
                report.total_skipped_shapes += outcome.skipped as usize;
                hash_reports.push(PrecombineBuildHashReport {
                    hash: hash_upper,
                    file: format!("Meshes/PreCombined/{stem}"),
                    refs: references.len(),
                    source_shapes: outcome.shapes as usize,
                    skipped_shapes: outcome.skipped as usize,
                    nif_bytes,
                    note: String::new(),
                });
                report.files_written += 1;
            }
            cell_reports.push(PrecombineBuildCellReport {
                key: cell.key.clone(),
                editor_id: cell.editor_id.clone(),
                hashes: hash_reports,
                skipped_extra_refs,
                warnings: cell_warnings,
            });
        }
        report.cells = cell_reports;
        if report.files_written == 0 {
            return Err(StudioError::Invalid(
                "precombine builder produced no files".to_owned(),
            ));
        }
        if !dry_run {
            let zip_path = temp_dir.join("precombine-build.zip");
            let file = std::fs::File::create(&zip_path)?;
            let mut writer = zip::ZipWriter::new(file);
            let options = zip::write::SimpleFileOptions::default()
                .compression_method(zip::CompressionMethod::Deflated);
            for entry in walk_files(&output_root)? {
                let rel = entry
                    .strip_prefix(&output_root)
                    .map_err(|_| StudioError::Invalid("zip path prefix failure".to_owned()))?
                    .components()
                    .map(|component| component.as_os_str().to_string_lossy())
                    .collect::<Vec<_>>()
                    .join("/");
                writer
                    .start_file(format!("Data/{rel}"), options)
                    .map_err(|error| StudioError::Io(format!("zip entry error: {error}")))?;
                let bytes = std::fs::read(&entry)?;
                writer.write_all(&bytes)?;
            }
            writer
                .finish()
                .map_err(|error| StudioError::Io(format!("zip finish error: {error}")))?;
            let outcome = store
                .add_archive(&zip_path, Some(name))
                .map_err(|error| StudioError::Invalid(error.to_string()))?;
            let record = store
                .set_category(&outcome.record.id, Some("PATCHES"))
                .map_err(|error| StudioError::Invalid(error.to_string()))?;
            report.mod_id = Some(record.id.clone());
            report.category = Some("PATCHES".to_owned());
            if let Some(profile) = enable_profile {
                store
                    .enable_mod_last(profile, &record.id)
                    .map_err(|error| StudioError::Invalid(error.to_string()))?;
                report.enabled_in = Some(profile.to_owned());
            }
        }
        Ok(report)
    })();
    let _ = std::fs::remove_dir_all(&temp_dir);
    result
}

fn walk_files(root: &Path) -> Result<Vec<PathBuf>, StudioError> {
    let mut out = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        for entry in std::fs::read_dir(&dir)? {
            let entry = entry?;
            let path = entry.path();
            if path.is_dir() {
                stack.push(path);
            } else if path.is_file() {
                out.push(path);
            }
        }
    }
    out.sort();
    Ok(out)
}

trait RefrFormIdExt {
    fn refr_form_id_u32(&self) -> u32;
}

impl RefrFormIdExt for precombines::PrecombineBaseRefPlan {
    fn refr_form_id_u32(&self) -> u32 {
        u32::from_str_radix(&self.refr_form_id, 16).unwrap_or(0)
    }
}


#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_model_paths() {
        assert_eq!(
            normalize_model_path(r"Landscape\Plants\Shrub01.nif"),
            "meshes/landscape/plants/shrub01.nif"
        );
        assert_eq!(
            normalize_model_path(r"Meshes\SCOL\Fallout4.esm\CM00035887.NIF"),
            "meshes/scol/fallout4.esm/cm00035887.nif"
        );
    }

    #[test]
    fn rotation_zyx_matches_refr_basis() {
        let r = rotation_matrix_zyx(-0.0422115, -0.113373, 0.7496074);
        // Compare against vanilla combined[] transpose convention for A776F5AC.
        let expected: [f32; 9] = [
            0.727_257_4, -0.677_250_2, -0.111_485_06,
            0.676_977_3, 0.734_557_2, -0.046_125_06,
            0.113_130_35, -0.041_928_06, 0.992_695_1,
        ];
        for (got, want) in r.iter().zip(expected) {
            assert!((got - want).abs() < 0.002, "got {got}, want {want}");
        }
    }
}
