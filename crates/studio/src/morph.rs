use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::StudioError;
use crate::nif::{Mesh, NifFile};
use crate::osd::OsdFile;
use crate::slider::SliderSet;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AppliedSlider {
    pub name: String,
    pub value: f32,
    pub effective_percent: f32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub preset_value: Option<f32>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ShapeMorphSummary {
    pub shape: String,
    pub target: String,
    pub vertices: usize,
    pub triangles: usize,
    pub sliders_applied: usize,
    pub zapped_sliders: Vec<String>,
    pub missing_data: Vec<String>,
    pub max_displacement: f32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MorphReport {
    pub set: String,
    pub source_nif: String,
    pub shapes: Vec<ShapeMorphSummary>,
    pub sliders: Vec<AppliedSlider>,
    pub warnings: Vec<String>,
    pub normals_recomputed: bool,
}

pub struct MorphResult {
    pub report: MorphReport,
    pub meshes: Vec<Mesh>,
}

fn lookup_value(map: &BTreeMap<String, f32>, name: &str) -> Option<f32> {
    map.iter()
        .find(|(key, _)| key.eq_ignore_ascii_case(name))
        .map(|(_, value)| *value)
}

fn resolve_data_path(
    base_dir: &Path,
    set: &SliderSet,
    shape_folder: Option<&str>,
    data_file: &str,
    local: bool,
) -> Vec<PathBuf> {
    let mut candidates = Vec::new();
    let folder = shape_folder.unwrap_or(&set.data_folder);
    if local {
        candidates.push(
            base_dir
                .join("ShapeData")
                .join(folder)
                .join(data_file),
        );
    } else {
        candidates.push(base_dir.join("ShapeData").join(folder).join(data_file));
        candidates.push(base_dir.join("ShapeData").join(data_file));
    }
    candidates
}

/// Load the reference NIF, apply slider morphs from the BodySlide data (`*.osd`
/// per-slider vertex offset sets) and return the morphed meshes plus a report.
///
/// `explicit_values` maps slider names to percent values (0..100). Sliders not in
/// the map use their `default` attribute. `preset_values` are only reported.
pub fn build_morphed(
    base_dir: &Path,
    set: &SliderSet,
    explicit_values: &BTreeMap<String, f32>,
    preset_values: &BTreeMap<String, f32>,
) -> Result<MorphResult, StudioError> {
    let data_root = base_dir.join("ShapeData");
    let folder = if set.data_folder.is_empty() {
        ""
    } else {
        set.data_folder.as_str()
    };
    let source_path = data_root.join(folder).join(&set.source_file);
    let source_path = if source_path.is_file() {
        source_path
    } else {
        data_root.join(&set.source_file)
    };
    if !source_path.is_file() {
        return Err(StudioError::Invalid(format!(
            "source NIF not found: {}",
            source_path.display()
        )));
    }
    let nif = NifFile::open(&source_path)?;
    let nif_meshes = nif.meshes()?;
    let mut meshes: Vec<Mesh> = nif_meshes;
    let mut osd_cache: HashMap<PathBuf, OsdFile> = HashMap::new();
    let mut warnings = Vec::new();
    let mut applied_sliders: Vec<AppliedSlider> = Vec::new();
    let mut summaries: Vec<ShapeMorphSummary> = Vec::new();

    // Precompute effective percent per slider.
    let mut percents: BTreeMap<String, f32> = BTreeMap::new();
    for slider in &set.sliders {
        let value = lookup_value(explicit_values, &slider.name).unwrap_or(slider.default_value);
        let mut percent = value / 100.0;
        if slider.invert {
            percent = 1.0 - percent;
        }
        percents.insert(slider.name.clone(), percent);
        applied_sliders.push(AppliedSlider {
            name: slider.name.clone(),
            value,
            effective_percent: percent,
            preset_value: lookup_value(preset_values, &slider.name),
        });
    }

    for shape_attr in &set.shapes {
        let Some(mesh_index) = meshes.iter().position(|mesh| {
            mesh.name.eq_ignore_ascii_case(&shape_attr.name)
                || mesh.name.eq_ignore_ascii_case(&shape_attr.target)
        }) else {
            warnings.push(format!(
                "shape '{}' not found in {}",
                shape_attr.name,
                source_path.display()
            ));
            continue;
        };
        let vertex_count = meshes[mesh_index].positions.len();
        let original: Vec<[f32; 3]> = meshes[mesh_index].positions.clone();
        let mut sliders_applied = 0usize;
        let mut zapped = Vec::new();
        let mut missing = Vec::new();

        for slider in &set.sliders {
            let percent = *percents.get(&slider.name).unwrap_or(&0.0);
            if slider.zap {
                if percent > 0.0 {
                    zapped.push(slider.name.clone());
                }
                continue;
            }
            if slider.uv {
                continue;
            }
            if percent == 0.0 {
                continue;
            }
            let mut used = false;
            for data_ref in &slider.data {
                if !data_ref.target.eq_ignore_ascii_case(&shape_attr.target) {
                    continue;
                }
                let Some(data_file) = data_ref.data_file.as_deref() else {
                    missing.push(format!("{}: no OSD file", slider.name));
                    continue;
                };
                let candidates = resolve_data_path(
                    base_dir,
                    set,
                    shape_attr.data_folder.as_deref(),
                    data_file,
                    data_ref.local,
                );
                let Some(path) = candidates.into_iter().find(|candidate| candidate.is_file()) else {
                    missing.push(format!(
                        "{}: data file '{}' not found",
                        slider.name, data_ref.raw
                    ));
                    continue;
                };
                if !osd_cache.contains_key(&path) {
                    match OsdFile::read(&path) {
                        Ok(osd) => {
                            osd_cache.insert(path.clone(), osd);
                        }
                        Err(error) => {
                            missing.push(format!("{}: {} ({error})", slider.name, path.display()));
                            continue;
                        }
                    }
                }
                let osd = &osd_cache[&path];
                let Some(diffs) = osd.data.get(&data_ref.data_name) else {
                    missing.push(format!(
                        "{}: data '{}' not in {}",
                        slider.name,
                        data_ref.data_name,
                        path.display()
                    ));
                    continue;
                };
                for diff in diffs {
                    let index = diff.index as usize;
                    if index >= vertex_count {
                        continue;
                    }
                    let position = &mut meshes[mesh_index].positions[index];
                    position[0] += diff.offset.x * percent;
                    position[1] += diff.offset.y * percent;
                    position[2] += diff.offset.z * percent;
                    used = true;
                }
            }
            if used {
                sliders_applied += 1;
            }
        }

        let mut max_displacement = 0.0f32;
        for (before, after) in original.iter().zip(&meshes[mesh_index].positions) {
            let d = ((after[0] - before[0]).powi(2)
                + (after[1] - before[1]).powi(2)
                + (after[2] - before[2]).powi(2))
            .sqrt();
            if d > max_displacement {
                max_displacement = d;
            }
        }
        missing.sort();
        missing.dedup();
        summaries.push(ShapeMorphSummary {
            shape: shape_attr.name.clone(),
            target: shape_attr.target.clone(),
            vertices: vertex_count,
            triangles: meshes[mesh_index].indices.len() / 3,
            sliders_applied,
            zapped_sliders: zapped,
            missing_data: missing,
            max_displacement,
        });
    }

    Ok(MorphResult {
        report: MorphReport {
            set: set.name.clone(),
            source_nif: source_path.display().to_string(),
            shapes: summaries,
            sliders: applied_sliders,
            warnings,
            normals_recomputed: false,
        },
        meshes,
    })
}
