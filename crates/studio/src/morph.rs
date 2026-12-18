use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};

use glam::Vec3;
use serde::{Deserialize, Serialize};

use crate::StudioError;
use crate::nif::{Mesh, NifFile};
use crate::osd::OsdFile;
use crate::slider::{ShapeAttribute, SliderDataRef, SliderSet};
use crate::tri::{TriFile, TriMorph, TriShape};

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
    pub zapped_vertices: usize,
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

pub fn source_nif_path(base_dir: &Path, set: &SliderSet) -> PathBuf {
    let data_root = base_dir.join("ShapeData");
    let primary = data_root.join(&set.data_folder).join(&set.source_file);
    if primary.is_file() {
        primary
    } else {
        data_root.join(&set.source_file)
    }
}

fn resolve_data_paths(
    base_dir: &Path,
    set: &SliderSet,
    shape_folder: Option<&str>,
    data_file: &str,
    local: bool,
) -> Vec<PathBuf> {
    let mut candidates = Vec::new();
    if local {
        // BodySlide: local slider data lives under the set's own DataFolder,
        // even when the Shape element points at a shared target DataFolder
        // (e.g. TWB 3BBB shares CBBE OSD data for common sliders but keeps
        // its TWB-specific OSD under ShapeData/TWB 3BBB Body).
        candidates.push(
            base_dir
                .join("ShapeData")
                .join(&set.data_folder)
                .join(data_file),
        );
    } else {
        let folder = shape_folder.unwrap_or(&set.data_folder);
        candidates.push(base_dir.join("ShapeData").join(folder).join(data_file));
        candidates.push(base_dir.join("ShapeData").join(data_file));
    }
    candidates
}

struct ShapeEffects {
    shape: ShapeAttribute,
    mesh_index: usize,
    vertex_count: usize,
    triangles: usize,
    /// Per slider index: combined (vertex index, offset) pairs for this shape.
    effects: Vec<Vec<(u16, Vec3)>>,
    missing: Vec<String>,
}

/// Cached, reusable morph session for one slider set. Loads the reference NIF and
/// all needed OSD data once so slider changes only recompute vertex positions.
pub struct MorphSession {
    base_dir: PathBuf,
    set: SliderSet,
    base_meshes: Vec<Mesh>,
    /// For each base mesh: current vertex index -> original NIF vertex index.
    original_indices: Vec<Vec<u16>>,
    shapes: Vec<ShapeEffects>,
    values: Vec<f32>,
    small_values: Vec<f32>,
    apply_zaps: bool,
    warnings: Vec<String>,
    source_nif: PathBuf,
}

impl MorphSession {
    pub fn load(base_dir: &Path, set: &SliderSet) -> Result<Self, StudioError> {
        let source_path = source_nif_path(base_dir, set);
        if !source_path.is_file() {
            return Err(StudioError::Invalid(format!(
                "source NIF not found: {}",
                source_path.display()
            )));
        }
        let nif = NifFile::open(&source_path)?;
        let base_meshes = nif.meshes()?;
        let original_indices: Vec<Vec<u16>> = base_meshes
            .iter()
            .map(|mesh| (0..mesh.positions.len() as u16).collect())
            .collect();
        let mut osd_cache: HashMap<PathBuf, OsdFile> = HashMap::new();
        let mut warnings = Vec::new();
        let mut shapes = Vec::new();

        for shape_attr in &set.shapes {
            let Some(mesh_index) = base_meshes.iter().position(|mesh| {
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
            let mut effects: Vec<Vec<(u16, Vec3)>> = vec![Vec::new(); set.sliders.len()];
            let mut missing = Vec::new();
            for (slider_index, slider) in set.sliders.iter().enumerate() {
                let mut combined: Vec<(u16, Vec3)> = Vec::new();
                for data_ref in &slider.data {
                    if !data_ref.target.eq_ignore_ascii_case(&shape_attr.target) {
                        continue;
                    }
                    let Some(data_file) = data_ref.data_file.as_deref() else {
                        missing.push(format!("{}: no OSD file", slider.name));
                        continue;
                    };
                    let candidates = resolve_data_paths(
                        base_dir,
                        set,
                        shape_attr.data_folder.as_deref(),
                        data_file,
                        data_ref.local,
                    );
                    let Some(path) = candidates.into_iter().find(|candidate| candidate.is_file())
                    else {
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
                                missing.push(format!(
                                    "{}: {} ({error})",
                                    slider.name,
                                    path.display()
                                ));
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
                    combined.extend(diffs.iter().map(|diff| (diff.index, diff.offset)));
                }
                effects[slider_index] = combined;
            }
            missing.sort();
            missing.dedup();
            shapes.push(ShapeEffects {
                shape: shape_attr.clone(),
                mesh_index,
                vertex_count: base_meshes[mesh_index].positions.len(),
                triangles: base_meshes[mesh_index].indices.len() / 3,
                effects,
                missing,
            });
        }

        let values: Vec<f32> = set.sliders.iter().map(|s| s.default_value).collect();
        let small_values: Vec<f32> = set
            .sliders
            .iter()
            .map(|s| {
                if set.gen_weights {
                    s.small_value.unwrap_or(s.default_value)
                } else {
                    s.default_value
                }
            })
            .collect();
        Ok(Self {
            base_dir: base_dir.to_path_buf(),
            set: set.clone(),
            base_meshes,
            original_indices,
            shapes,
            values,
            small_values,
            apply_zaps: true,
            warnings,
            source_nif: source_path,
        })
    }

    /// Start an empty outfit project that only shows the preview mannequin.
    /// No NIF is written until clothing is imported/created.
    pub fn empty(base_dir: &Path, name: &str) -> Self {
        let mut safe = String::new();
        for ch in name.chars() {
            if ch.is_ascii_alphanumeric() || matches!(ch, '-' | '_') {
                safe.push(ch);
            } else if !safe.ends_with('_') {
                safe.push('_');
            }
        }
        let safe = safe.trim_matches('_');
        let safe = if safe.is_empty() { "NewOutfit" } else { safe };
        let set = SliderSet {
            name: name.to_owned(),
            data_folder: safe.to_owned(),
            source_file: format!("{safe}.nif"),
            output_path: "Meshes/Actors/Character/CharacterAssets".to_owned(),
            output_file: safe.to_owned(),
            gen_weights: false,
            prevent_morph_file: false,
            shapes: Vec::new(),
            sliders: Vec::new(),
        };
        let source_nif = source_nif_path(base_dir, &set);
        Self {
            base_dir: base_dir.to_path_buf(),
            set,
            base_meshes: Vec::new(),
            original_indices: Vec::new(),
            shapes: Vec::new(),
            values: Vec::new(),
            small_values: Vec::new(),
            apply_zaps: true,
            warnings: Vec::new(),
            source_nif,
        }
    }

    pub fn set(&self) -> &SliderSet {
        &self.set
    }

    pub fn base_dir(&self) -> &Path {
        &self.base_dir
    }

    /// Base (unmorphed) meshes as loaded from the source NIF.
    pub fn base_meshes(&self) -> &[Mesh] {
        &self.base_meshes
    }

    /// Add offsets to base (unmorphed) vertices of one shape. Used by sculpt /
    /// region editing: slider morphs keep working on top of the edited base.
    pub fn add_base_offsets(&mut self, shape_name: &str, offsets: &[(u16, Vec3)]) -> Result<(), StudioError> {
        let Some(shape) = self
            .shapes
            .iter()
            .find(|shape| shape.shape.name.eq_ignore_ascii_case(shape_name))
        else {
            return Err(StudioError::Invalid(format!(
                "shape '{shape_name}' not found in slider set"
            )));
        };
        let mesh = &mut self.base_meshes[shape.mesh_index];
        for &(index, delta) in offsets {
            if let Some(position) = mesh.positions.get_mut(index as usize) {
                position[0] += delta.x;
                position[1] += delta.y;
                position[2] += delta.z;
            }
        }
        mesh.recompute_normals();
        Ok(())
    }

    /// Delete vertices by current base vertex index from one shape. Triangles
    /// referencing deleted vertices are dropped, OSD slider diffs are remapped
    /// to the surviving vertices and original NIF indices are tracked so
    /// [`Self::write_base_nif`] can apply the deletion via nifly (preserving
    /// weights/skin partitions).
    pub fn delete_vertices(&mut self, shape_name: &str, indices: &[u16]) -> Result<usize, StudioError> {
        let Some(shape) = self
            .shapes
            .iter()
            .find(|shape| shape.shape.name.eq_ignore_ascii_case(shape_name))
        else {
            return Err(StudioError::Invalid(format!(
                "shape '{shape_name}' not found in slider set"
            )));
        };
        let mesh_index = shape.mesh_index;
        let vertex_count = self.base_meshes[mesh_index].positions.len();
        let mut remove = vec![false; vertex_count];
        let mut removed_count = 0usize;
        for &index in indices {
            let current = index as usize;
            if current < vertex_count && !remove[current] {
                remove[current] = true;
                removed_count += 1;
            }
        }
        if removed_count == 0 {
            return Ok(0);
        }
        if removed_count >= vertex_count {
            return Err(StudioError::Invalid(
                "cannot delete every vertex of a shape".to_owned(),
            ));
        }
        let mut remap: Vec<i32> = vec![-1; vertex_count];
        let mut next_index = 0i32;
        for (old_index, deleted) in remove.iter().enumerate() {
            if !deleted {
                remap[old_index] = next_index;
                next_index += 1;
            }
        }
        let old_indices = self.base_meshes[mesh_index].indices.clone();
        let mut new_indices = Vec::with_capacity(old_indices.len());
        for tri in old_indices.as_chunks::<3>().0 {
            let a = remap[tri[0] as usize];
            let b = remap[tri[1] as usize];
            let c = remap[tri[2] as usize];
            if a >= 0 && b >= 0 && c >= 0 && a != b && b != c && a != c {
                new_indices.extend_from_slice(&[a as u32, b as u32, c as u32]);
            }
        }
        {
            let mesh = &mut self.base_meshes[mesh_index];
            let old_positions = std::mem::take(&mut mesh.positions);
            mesh.positions = old_positions
                .into_iter()
                .enumerate()
                .filter(|(index, _)| !remove[*index])
                .map(|(_, position)| position)
                .collect();
            if mesh.normals.len() == vertex_count {
                let old_normals = std::mem::take(&mut mesh.normals);
                mesh.normals = old_normals
                    .into_iter()
                    .enumerate()
                    .filter(|(index, _)| !remove[*index])
                    .map(|(_, normal)| normal)
                    .collect();
            }
            if mesh.uvs.len() == vertex_count {
                let old_uvs = std::mem::take(&mut mesh.uvs);
                mesh.uvs = old_uvs
                    .into_iter()
                    .enumerate()
                    .filter(|(index, _)| !remove[*index])
                    .map(|(_, uv)| uv)
                    .collect();
            }
            mesh.indices = new_indices;
            mesh.recompute_normals();
        }
        if self.original_indices.get(mesh_index).map(Vec::len) == Some(vertex_count) {
            let old_original = std::mem::take(&mut self.original_indices[mesh_index]);
            self.original_indices[mesh_index] = old_original
                .into_iter()
                .enumerate()
                .filter(|(index, _)| !remove[*index])
                .map(|(_, original)| original)
                .collect();
        }
        let new_triangles = self.base_meshes[mesh_index].indices.len() / 3;
        let new_vertex_count = next_index as usize;
        for shape in &mut self.shapes {
            if shape.mesh_index != mesh_index {
                continue;
            }
            shape.vertex_count = new_vertex_count;
            shape.triangles = new_triangles;
            for slider_effects in &mut shape.effects {
                let mut kept = Vec::with_capacity(slider_effects.len());
                for &(index, offset) in slider_effects.iter() {
                    let old = index as usize;
                    if old < vertex_count {
                        let mapped = remap[old];
                        if mapped >= 0 {
                            kept.push((mapped as u16, offset));
                        }
                    }
                }
                *slider_effects = kept;
            }
        }
        Ok(removed_count)
    }

    /// After saving the base NIF in place, the source NIF now has the current
    /// vertex counts; reset the current->original index mapping to identity.
    pub fn reset_original_indices(&mut self) {
        self.original_indices = self
            .base_meshes
            .iter()
            .map(|mesh| (0..mesh.positions.len() as u16).collect())
            .collect();
    }

    /// Write the current base meshes into a copy of the source NIF (topology
    /// deletions + positions, normals and UVs; skinning/shader/material blocks
    /// are preserved).
    pub fn write_base_nif(&self, output: &Path) -> Result<(), StudioError> {
        let nif = NifFile::open(&self.source_nif)?;
        for index in 0..nif.shape_count() {
            let Ok(original) = nif.shape_mesh(index) else {
                continue;
            };
            let Some(mesh_index) = self
                .base_meshes
                .iter()
                .position(|mesh| mesh.name.eq_ignore_ascii_case(&original.name))
            else {
                continue;
            };
            let edited = &self.base_meshes[mesh_index];
            if edited.positions.len() < original.positions.len()
                && let Some(surviving) = self.original_indices.get(mesh_index)
            {
                let deleted: Vec<u16> = (0..original.positions.len() as u16)
                    .filter(|original_index| !surviving.contains(original_index))
                    .collect();
                if !deleted.is_empty() {
                    nif.delete_verts(index, &deleted)?;
                }
            }
            if edited.positions.len() > original.positions.len() {
                continue;
            }
            let mut mesh = edited.clone();
            mesh.recompute_normals();
            nif.set_shape_positions(index, &mesh.positions)?;
            nif.set_shape_normals(index, &mesh.normals)?;
            if mesh.uvs.len() == mesh.positions.len() {
                nif.set_shape_uvs(index, &mesh.uvs)?;
            }
        }
        if let Some(parent) = output.parent() {
            std::fs::create_dir_all(parent)?;
        }
        nif.save_to(output)?;
        Ok(())
    }

    pub fn source_nif(&self) -> &Path {
        &self.source_nif
    }

    pub fn slider_count(&self) -> usize {
        self.set.sliders.len()
    }

    pub fn value(&self, index: usize) -> f32 {
        self.values.get(index).copied().unwrap_or(0.0)
    }

    /// Maximum vertex/index counts across the base meshes (un-zapped), used to
    /// size GPU buffers for live zap updates in the GUI.
    pub fn max_mesh_counts(&self) -> (usize, usize) {
        let vertices = self.base_meshes.iter().map(|m| m.positions.len()).sum();
        let indices = self.base_meshes.iter().map(|m| m.indices.len()).sum();
        (vertices, indices)
    }

    pub fn set_zap_removal(&mut self, enabled: bool) {
        self.apply_zaps = enabled;
    }

    pub fn set_value(&mut self, index: usize, value: f32) {
        if let Some(slot) = self.values.get_mut(index) {
            *slot = value;
        }
    }

    pub fn values_snapshot(&self) -> (Vec<f32>, Vec<f32>) {
        (self.values.clone(), self.small_values.clone())
    }

    pub fn restore_values(&mut self, big: &[f32], small: &[f32]) {
        if big.len() == self.values.len() {
            self.values.copy_from_slice(big);
        }
        if small.len() == self.small_values.len() {
            self.small_values.copy_from_slice(small);
        }
    }

    pub fn set_small_value_by_name(&mut self, name: &str, value: f32) -> bool {
        if let Some(index) = self
            .set
            .sliders
            .iter()
            .position(|slider| slider.name.eq_ignore_ascii_case(name))
        {
            self.small_values[index] = value;
            true
        } else {
            false
        }
    }

    pub fn small_value(&self, index: usize) -> f32 {
        self.small_values.get(index).copied().unwrap_or(0.0)
    }

    pub fn set_small_value(&mut self, index: usize, value: f32) {
        if let Some(slot) = self.small_values.get_mut(index) {
            *slot = value;
        }
    }

    pub fn set_value_by_name(&mut self, name: &str, value: f32) -> bool {
        if let Some(index) = self
            .set
            .sliders
            .iter()
            .position(|slider| slider.name.eq_ignore_ascii_case(name))
        {
            self.values[index] = value;
            true
        } else {
            false
        }
    }

    pub fn reset_defaults(&mut self) {
        for (index, slider) in self.set.sliders.iter().enumerate() {
            self.values[index] = slider.default_value;
            self.small_values[index] = if self.set.gen_weights {
                slider.small_value.unwrap_or(slider.default_value)
            } else {
                slider.default_value
            };
        }
    }

    pub fn effective_percent(&self, index: usize) -> f32 {
        let value = self.value(index);
        let mut percent = value / 100.0;
        if self.set.sliders.get(index).is_some_and(|slider| slider.invert) {
            percent = 1.0 - percent;
        }
        percent
    }

    fn active_zap_flags(&self, small: bool) -> Vec<bool> {
        let mut effective: Vec<f32> = (0..self.set.sliders.len())
            .map(|index| {
                if small {
                    self.small_value(index)
                } else {
                    self.value(index)
                }
            })
            .collect();
        // A toggled zap slider flips the default of the zaps listed in zaptoggles.
        for (index, slider) in self.set.sliders.iter().enumerate() {
            if slider.zap
                && !slider.zaptoggles.is_empty()
                && effective[index] > 0.0
            {
                for toggle_name in &slider.zaptoggles {
                    if let Some(target) = self.set.sliders.iter().position(|candidate| {
                        candidate.name.eq_ignore_ascii_case(toggle_name)
                    }) && (effective[target] - self.set.sliders[target].default_value).abs() < 1e-4
                    {
                        effective[target] = 100.0 - effective[target];
                    }
                }
            }
        }
        self.set
            .sliders
            .iter()
            .enumerate()
            .map(|(index, slider)| {
                let value = if slider.invert {
                    100.0 - effective[index]
                } else {
                    effective[index]
                };
                slider.zap && !slider.uv && value > 0.0
            })
            .collect()
    }

    /// Active zapped vertex indices per shape name for the current slider values.
    pub fn zapped_indices(&self, small: bool) -> BTreeMap<String, Vec<u16>> {
        let flags = self.active_zap_flags(small);
        let mut out = BTreeMap::new();
        for shape in &self.shapes {
            let mut indices: BTreeSet<u16> = BTreeSet::new();
            for (slider_index, active) in flags.iter().enumerate() {
                if !*active {
                    continue;
                }
                for &(vertex, offset) in &shape.effects[slider_index] {
                    if offset.x != 0.0 || offset.y != 0.0 || offset.z != 0.0 {
                        indices.insert(vertex);
                    }
                }
            }
            if !indices.is_empty() {
                out.insert(shape.shape.name.clone(), indices.into_iter().collect());
            }
        }
        out
    }

    fn effective_percent_for(&self, index: usize, small: bool) -> f32 {
        let value = if small {
            self.small_value(index)
        } else {
            self.value(index)
        };
        let mut percent = value / 100.0;
        if self
            .set
            .sliders
            .get(index)
            .is_some_and(|slider| slider.invert)
        {
            percent = 1.0 - percent;
        }
        percent
    }

    /// Compute the morphed meshes from cached base geometry and diffs.
    pub fn morphed_meshes(&self) -> Vec<Mesh> {
        self.morphed_meshes_for(false)
    }

    /// Small-weight mesh variant (`_0.nif`) for GenWeights sets; identical to big
    /// when the set does not generate weights.
    pub fn morphed_meshes_small(&self) -> Vec<Mesh> {
        self.morphed_meshes_for(true)
    }

    fn morphed_meshes_for(&self, small: bool) -> Vec<Mesh> {
        self.morphed_meshes_internal(small, self.apply_zaps)
    }

    /// Morphed meshes without applying zap vertex removal (full base vertex
    /// indexing preserved). Used to transfer morph deltas to related meshes
    /// such as first-person models.
    pub fn morphed_meshes_unzapped(&self, small: bool) -> Vec<Mesh> {
        self.morphed_meshes_internal(small, false)
    }

    fn morphed_meshes_internal(&self, small: bool, apply_zaps: bool) -> Vec<Mesh> {
        let mut meshes = self.base_meshes.clone();
        let percents: Vec<f32> = (0..self.set.sliders.len())
            .map(|index| self.effective_percent_for(index, small))
            .collect();
        for shape in &self.shapes {
            let vertex_count = meshes[shape.mesh_index].positions.len();
            let uv_count = meshes[shape.mesh_index].uvs.len();
            for (slider_index, slider) in self.set.sliders.iter().enumerate() {
                if slider.zap {
                    continue;
                }
                let percent = percents[slider_index];
                if percent == 0.0 {
                    continue;
                }
                if slider.uv {
                    if uv_count != vertex_count {
                        continue;
                    }
                    for &(vertex, offset) in &shape.effects[slider_index] {
                        let index = vertex as usize;
                        if index >= uv_count {
                            continue;
                        }
                        let uv = &mut meshes[shape.mesh_index].uvs[index];
                        uv[0] += offset.x * percent;
                        uv[1] += offset.y * percent;
                    }
                } else {
                    for &(vertex, offset) in &shape.effects[slider_index] {
                        let index = vertex as usize;
                        if index >= vertex_count {
                            continue;
                        }
                        let position = &mut meshes[shape.mesh_index].positions[index];
                        position[0] += offset.x * percent;
                        position[1] += offset.y * percent;
                        position[2] += offset.z * percent;
                    }
                }
            }
        }
        if apply_zaps {
            let zaps = self.zapped_indices(small);
            for shape in &self.shapes {
                if let Some(indices) = zaps.get(&shape.shape.name) {
                    remove_vertices(&mut meshes[shape.mesh_index], indices);
                }
            }
        }
        for shape in &self.shapes {
            meshes[shape.mesh_index].recompute_normals();
        }
        meshes
    }

    /// Build the LooksMenu/RaceMenu morph file for this session: one position
    /// morph per non-clamp/non-zap/non-UV slider with non-empty offsets per shape.
    pub fn tri_file(&self) -> TriFile {
        let zaps = if self.apply_zaps {
            self.zapped_indices(false)
        } else {
            BTreeMap::new()
        };
        self.tri_file_with_zaps(&zaps)
    }

    pub fn tri_file_with_zaps(&self, zaps: &BTreeMap<String, Vec<u16>>) -> TriFile {
        let mut shapes = Vec::new();
        let mut uv_shapes = Vec::new();
        for shape in &self.shapes {
            let mut position_morphs = Vec::new();
            let mut uv_morphs = Vec::new();
            for (slider_index, slider) in self.set.sliders.iter().enumerate() {
                if slider.clamp || slider.zap {
                    continue;
                }
                let mut combined: std::collections::BTreeMap<u16, Vec3> =
                    std::collections::BTreeMap::new();
                for &(vertex, offset) in &shape.effects[slider_index] {
                    let vector = if slider.uv {
                        Vec3::new(offset.x, offset.y, 0.0)
                    } else {
                        offset
                    };
                    if vector.x == 0.0 && vector.y == 0.0 && vector.z == 0.0 {
                        continue;
                    }
                    *combined.entry(vertex).or_insert(Vec3::ZERO) += vector;
                }
                let mut offsets: Vec<(u16, Vec3)> = combined
                    .into_iter()
                    .filter(|(_, v)| v.x != 0.0 || v.y != 0.0 || v.z != 0.0)
                    .collect();
                if offsets.is_empty() {
                    continue;
                }
                if let Some(zapped) = zaps.get(&shape.shape.name) {
                    let mut remap: Vec<i32> = vec![-1; shape.vertex_count];
                    let mut zapped_set: BTreeSet<u16> = BTreeSet::new();
                    zapped_set.extend(zapped.iter().copied());
                    let mut next = 0i32;
                    for (old, slot) in remap.iter_mut().enumerate() {
                        if !zapped_set.contains(&(old as u16)) {
                            *slot = next;
                            next += 1;
                        }
                    }
                    offsets = offsets
                        .into_iter()
                        .filter_map(|(id, v)| {
                            let mapped = *remap.get(id as usize)?;
                            if mapped < 0 {
                                None
                            } else {
                                Some((mapped as u16, v))
                            }
                        })
                        .collect();
                    if offsets.is_empty() {
                        continue;
                    }
                }
                let morph = TriMorph {
                    name: slider.name.clone(),
                    offsets,
                };
                if slider.uv {
                    uv_morphs.push(morph);
                } else {
                    position_morphs.push(morph);
                }
            }
            if !position_morphs.is_empty() {
                shapes.push(TriShape {
                    name: shape.shape.name.clone(),
                    morphs: position_morphs,
                });
            }
            if !uv_morphs.is_empty() {
                uv_shapes.push(TriShape {
                    name: shape.shape.name.clone(),
                    morphs: uv_morphs,
                });
            }
        }
        TriFile {
            shapes,
            uv_shapes,
        }
    }

    pub fn report(&self, meshes: &[Mesh]) -> MorphReport {
        self.report_for(meshes, false)
    }

    pub fn report_small(&self, meshes: &[Mesh]) -> MorphReport {
        self.report_for(meshes, true)
    }

    fn report_for(&self, meshes: &[Mesh], small: bool) -> MorphReport {
        let percents: Vec<f32> = (0..self.set.sliders.len())
            .map(|index| self.effective_percent_for(index, small))
            .collect();
        let sliders = self
            .set
            .sliders
            .iter()
            .enumerate()
            .map(|(index, slider)| AppliedSlider {
                name: slider.name.clone(),
                value: if small {
                    self.small_value(index)
                } else {
                    self.values[index]
                },
                effective_percent: percents[index],
                preset_value: None,
            })
            .collect();
        let mut summaries = Vec::new();
        for shape in &self.shapes {
            let applied = (0..self.set.sliders.len())
                .filter(|&index| {
                    !self.set.sliders[index].zap
                        && percents[index] != 0.0
                        && !shape.effects[index].is_empty()
                })
                .count();
            let zapped_flags = self.active_zap_flags(small);
            let zapped: Vec<String> = (0..self.set.sliders.len())
                .filter(|&index| zapped_flags[index])
                .map(|index| self.set.sliders[index].name.clone())
                .collect();
            let zapped_map = self.zapped_indices(small);
            let zapped_vertices = zapped_map
                .get(&shape.shape.name)
                .map(|indices| indices.len())
                .unwrap_or(0);
            let mut max_displacement = 0.0f32;
            let base = &self.base_meshes[shape.mesh_index].positions;
            let after = &meshes[shape.mesh_index].positions;
            for (before, after) in base.iter().zip(after) {
                let d = ((after[0] - before[0]).powi(2)
                    + (after[1] - before[1]).powi(2)
                    + (after[2] - before[2]).powi(2))
                .sqrt();
                if d > max_displacement {
                    max_displacement = d;
                }
            }
            summaries.push(ShapeMorphSummary {
                shape: shape.shape.name.clone(),
                target: shape.shape.target.clone(),
                vertices: base.len(),
                triangles: shape.triangles,
                sliders_applied: applied,
                zapped_sliders: zapped,
                zapped_vertices,
                missing_data: shape.missing.clone(),
                max_displacement,
            });
        }
        MorphReport {
            set: self.set.name.clone(),
            source_nif: self.source_nif.display().to_string(),
            shapes: summaries,
            sliders,
            warnings: self.warnings.clone(),
            normals_recomputed: true,
        }
    }
}

/// Load + apply sliders in one call (used by the CLI `studio morph`).
pub fn build_morphed(
    base_dir: &Path,
    set: &SliderSet,
    explicit_values: &BTreeMap<String, f32>,
    preset_values: &BTreeMap<String, f32>,
) -> Result<MorphResult, StudioError> {
    let mut session = MorphSession::load(base_dir, set)?;
    for (index, slider) in set.sliders.iter().enumerate() {
        if let Some(value) = lookup_value(explicit_values, &slider.name) {
            session.set_value(index, value);
        }
    }
    let meshes = session.morphed_meshes();
    let mut report = session.report(&meshes);
    for slider in &mut report.sliders {
        slider.preset_value = lookup_value(preset_values, &slider.name);
    }
    Ok(MorphResult { report, meshes })
}

/// Write the morphed meshes back into a copy of the source NIF (positions +
/// recomputed normals per matching shape) using nifly's save.
pub fn write_morphed_nif(
    base_dir: &Path,
    set: &SliderSet,
    meshes: &[Mesh],
    output: &Path,
    tri_path: Option<&str>,
    zaps: &BTreeMap<String, Vec<u16>>,
) -> Result<(), StudioError> {
    let source_path = source_nif_path(base_dir, set);
    write_morphed_nif_from_source(&source_path, meshes, output, tri_path, zaps)
}

/// Like [`write_morphed_nif`], but takes an explicit source NIF path (e.g. a
/// temporary copy carrying unsaved base/region edits from the GUI).
pub fn write_morphed_nif_from_source(
    source_path: &Path,
    meshes: &[Mesh],
    output: &Path,
    tri_path: Option<&str>,
    zaps: &BTreeMap<String, Vec<u16>>,
) -> Result<(), StudioError> {
    let nif = NifFile::open(source_path)?;
    for index in 0..nif.shape_count() {
        let Ok(original) = nif.shape_mesh(index) else {
            continue;
        };
        let Some(morphed) = meshes
            .iter()
            .find(|mesh| mesh.name == original.name && mesh.positions.len() <= original.positions.len())
        else {
            continue;
        };
        if let Some(zapped) = zaps
            .iter()
            .find(|(name, _)| name.eq_ignore_ascii_case(&original.name))
            .map(|(_, indices)| indices)
            && !zapped.is_empty()
        {
            nif.delete_verts(index, zapped)?;
            if morphed.positions.len() + zapped.len() != original.positions.len() {
                continue;
            }
        } else if morphed.positions.len() != original.positions.len() {
            continue;
        }
        let mut final_mesh = morphed.clone();
        final_mesh.recompute_normals();
        nif.set_shape_positions(index, &final_mesh.positions)?;
        nif.set_shape_normals(index, &final_mesh.normals)?;
        if final_mesh.uvs.len() == final_mesh.positions.len() {
            nif.set_shape_uvs(index, &final_mesh.uvs)?;
        }
    }
    if let Some(tri) = tri_path {
        nif.set_bodytri_and_dynamic(tri, true)?;
    }
    if let Some(parent) = output.parent() {
        std::fs::create_dir_all(parent)?;
    }
    nif.save_to(output)?;
    Ok(())
}


/// BodySlide output file name for the built NIF (big weight variant when
/// `GenWeights` is enabled).
pub fn output_nif_name(set: &SliderSet) -> String {
    output_nif_name_variant(set, false)
}

pub fn output_nif_name_variant(set: &SliderSet, small: bool) -> String {
    let base = set
        .output_file
        .trim_end_matches(".nif")
        .trim_end_matches(".NIF");
    if set.gen_weights {
        format!("{base}_{}.nif", if small { 0 } else { 1 })
    } else {
        format!("{base}.nif")
    }
}


#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FirstPersonShapeReport {
    pub shape: String,
    pub vertices: usize,
    pub morphed: bool,
    pub max_displacement: f32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FirstPersonMorphReport {
    pub source: String,
    pub output: String,
    pub morphed: bool,
    pub shapes: Vec<FirstPersonShapeReport>,
    pub max_displacement: f32,
    pub warnings: Vec<String>,
}

/// Derive a first-person NIF from `source_path` using the morph deltas of the
/// currently configured build session (preset/values already applied). Each
/// first-person shape with a matching reference shape name (or the only base
/// shape) receives the inverse-distance weighted displacement of its nearest
/// reference vertices, so first-person arms/body follow the same preset as the
/// third-person build. UVs, normals, weights and all other NIF data are kept.
pub fn morph_first_person_nif(
    session: &MorphSession,
    small: bool,
    source_path: &Path,
    output_path: &Path,
) -> Result<FirstPersonMorphReport, StudioError> {
    let nif = NifFile::open(source_path)?;
    let base_meshes = session.base_meshes();
    let morphed_meshes = session.morphed_meshes_unzapped(small);
    let mut shapes = Vec::new();
    let mut warnings = Vec::new();
    let mut any_morphed = false;
    let mut overall_max = 0.0f32;

    for index in 0..nif.shape_count() {
        let Ok(original) = nif.shape_mesh(index) else {
            continue;
        };
        let vertex_count = original.positions.len();
        // Prefer a reference shape with the same name; otherwise fall back to
        // the single base shape if the session only has one.
        let reference = base_meshes
            .iter()
            .zip(morphed_meshes.iter())
            .find(|(base, morphed)| {
                base.name.eq_ignore_ascii_case(&original.name)
                    && base.positions.len() == morphed.positions.len()
            })
            .or_else(|| {
                if base_meshes.len() == 1 {
                    base_meshes.first().zip(morphed_meshes.first())
                } else {
                    None
                }
            });
        let Some((base_mesh, morphed_mesh)) = reference else {
            warnings.push(format!(
                "shape '{}': no matching reference shape for automatic first-person morph; kept as-is",
                original.name
            ));
            shapes.push(FirstPersonShapeReport {
                shape: original.name.clone(),
                vertices: vertex_count,
                morphed: false,
                max_displacement: 0.0,
            });
            continue;
        };
        if base_mesh.positions.len() != morphed_mesh.positions.len() {
            warnings.push(format!(
                "shape '{}': reference shape vertex count mismatch; kept as-is",
                original.name
            ));
            shapes.push(FirstPersonShapeReport {
                shape: original.name.clone(),
                vertices: vertex_count,
                morphed: false,
                max_displacement: 0.0,
            });
            continue;
        }
        let reference_positions = &base_mesh.positions;
        let deltas: Vec<Vec3> = base_mesh
            .positions
            .iter()
            .zip(&morphed_mesh.positions)
            .map(|(base, morphed)| Vec3::from(*morphed) - Vec3::from(*base))
            .collect();
        let mut positions = original.positions.clone();
        let mut shape_max = 0.0f32;
        for (vertex, position) in original.positions.iter().enumerate() {
            let neighbors = nearest_body_vertices(reference_positions, *position, 4);
            let mut total = Vec3::ZERO;
            let mut inv_total = 0.0f32;
            for (reference_vertex, inv_dist) in neighbors {
                if let Some(delta) = deltas.get(reference_vertex as usize) {
                    total += *delta * inv_dist;
                    inv_total += inv_dist;
                }
            }
            if inv_total <= 0.0 {
                continue;
            }
            let movement = total / inv_total;
            let magnitude = movement.length();
            if magnitude > 0.0 {
                let moved = Vec3::from(*position) + movement;
                positions[vertex] = moved.into();
                shape_max = shape_max.max(magnitude);
            }
        }
        if shape_max > 0.0 {
            let mut mesh = original.clone();
            mesh.positions = positions.clone();
            mesh.recompute_normals();
            nif.set_shape_positions(index, &positions)?;
            nif.set_shape_normals(index, &mesh.normals)?;
            any_morphed = true;
        }
        overall_max = overall_max.max(shape_max);
        shapes.push(FirstPersonShapeReport {
            shape: original.name.clone(),
            vertices: vertex_count,
            morphed: shape_max > 0.0,
            max_displacement: shape_max,
        });
    }
    if let Some(parent) = output_path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    nif.save_to(output_path)?;
    Ok(FirstPersonMorphReport {
        source: source_path.display().to_string(),
        output: output_path.display().to_string(),
        morphed: any_morphed,
        shapes,
        max_displacement: overall_max,
        warnings,
    })
}

/// Delete vertices by index (ascending, unique) from a mesh and remap triangles.
pub fn remove_vertices(mesh: &mut Mesh, zapped: &[u16]) {
    if zapped.is_empty() {
        return;
    }
    let zapped_set: BTreeSet<u16> = zapped.iter().copied().collect();
    let old_count = mesh.positions.len();
    let mut remap: Vec<i32> = vec![-1; old_count];
    let mut new_positions = Vec::with_capacity(old_count);
    let mut new_normals = Vec::with_capacity(old_count);
    let has_uvs = mesh.uvs.len() == old_count;
    let mut new_uvs = Vec::with_capacity(if has_uvs { old_count } else { 0 });
    for old in 0..old_count {
        if zapped_set.contains(&(old as u16)) {
            continue;
        }
        remap[old] = new_positions.len() as i32;
        new_positions.push(mesh.positions[old]);
        if old < mesh.normals.len() {
            new_normals.push(mesh.normals[old]);
        }
        if has_uvs {
            new_uvs.push(mesh.uvs[old]);
        }
    }
    let mut new_indices = Vec::with_capacity(mesh.indices.len());
    for tri in mesh.indices.as_chunks::<3>().0 {
        let a = remap.get(tri[0] as usize).copied().unwrap_or(-1);
        let b = remap.get(tri[1] as usize).copied().unwrap_or(-1);
        let c = remap.get(tri[2] as usize).copied().unwrap_or(-1);
        if a >= 0 && b >= 0 && c >= 0 {
            new_indices.push(a as u32);
            new_indices.push(b as u32);
            new_indices.push(c as u32);
        }
    }
    mesh.positions = new_positions;
    mesh.normals = new_normals;
    mesh.uvs = new_uvs;
    mesh.indices = new_indices;
}


#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ConformShapeReport {
    pub shape: String,
    pub vertices: usize,
    pub sliders_added: Vec<String>,
    pub data_points: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ConformReport {
    pub set: String,
    pub body_set: String,
    pub body_shape: String,
    pub max_results: usize,
    pub smooth_iterations: usize,
    pub shapes: Vec<ConformShapeReport>,
    pub osd_file: String,
    pub osd_data_records: usize,
}

fn sanitize_file(name: &str) -> String {
    let mut out = String::new();
    for ch in name.chars() {
        if ch.is_ascii_alphanumeric() || matches!(ch, '.' | '-' | '_') {
            out.push(ch);
        } else {
            out.push('_');
        }
    }
    let trimmed = out.trim_matches('_').trim_matches('.');
    if trimmed.is_empty() {
        "Conform".to_owned()
    } else {
        trimmed.to_owned()
    }
}

fn nearest_body_vertices(
    body_positions: &[[f32; 3]],
    vertex: [f32; 3],
    max_results: usize,
) -> Vec<(u16, f32)> {
    let k = max_results.max(1);
    let mut best: Vec<(f32, u16)> = Vec::with_capacity(k + 1);
    for (index, body) in body_positions.iter().enumerate() {
        let dx = body[0] - vertex[0];
        let dy = body[1] - vertex[1];
        let dz = body[2] - vertex[2];
        let d2 = dx * dx + dy * dy + dz * dz;
        if best.len() == k && d2 >= best[k - 1].0 {
            continue;
        }
        let position = best
            .binary_search_by(|probe| probe.0.partial_cmp(&d2).unwrap_or(std::cmp::Ordering::Equal))
            .unwrap_or_else(|e| e);
        best.insert(position, (d2, index as u16));
        if best.len() > k {
            best.pop();
        }
    }
    best.into_iter()
        .map(|(d2, index)| {
            let inv = if d2 == 0.0 { 1000.0 } else { 1.0 / d2.sqrt() };
            (index, inv)
        })
        .collect()
}

fn smooth_sparse_offsets(
    offsets: &mut BTreeMap<u16, Vec3>,
    mesh: &Mesh,
    iterations: usize,
) {
    if iterations == 0 || offsets.is_empty() {
        return;
    }
    let vertex_count = mesh.positions.len();
    let mut adjacency: Vec<Vec<u32>> = vec![Vec::new(); vertex_count];
    for tri in mesh.indices.as_chunks::<3>().0 {
        for &(a, b) in &[(tri[0], tri[1]), (tri[1], tri[2]), (tri[2], tri[0])] {
            let (a, b) = (a as usize, b as usize);
            if a < vertex_count && b < vertex_count {
                adjacency[a].push(b as u32);
                adjacency[b].push(a as u32);
            }
        }
    }
    for _ in 0..iterations {
        let mut next: BTreeMap<u16, Vec3> = BTreeMap::new();
        for (&vertex, &value) in offsets.iter() {
            let neighbors = &adjacency[vertex as usize];
            let mut sum = value;
            let mut count = 1.0f32;
            for neighbor in neighbors {
                if let Some(neighbor_value) = offsets.get(&(*neighbor as u16)) {
                    sum += *neighbor_value;
                    count += 1.0;
                }
            }
            let averaged = sum / count;
            if averaged.x != 0.0 || averaged.y != 0.0 || averaged.z != 0.0 {
                next.insert(vertex, averaged);
            }
        }
        *offsets = next;
    }
}

/// Conform an outfit slider set to a body slider set: for every outfit shape
/// that has no data for a body position slider, derive per-vertex offsets by
/// inverse-distance weighting the k nearest reference-body vertices' offsets.
/// Returns the updated set, a report, and the new OSD data file to write into
/// `<project>/ShapeData/<DataFolder>/`.
pub fn conform_set(
    outfit_base_dir: &Path,
    set: &SliderSet,
    body_dir: &Path,
    body_set: &SliderSet,
    max_results: usize,
    smooth_iterations: usize,
) -> Result<(SliderSet, ConformReport, OsdFile), StudioError> {
    let outfit_session = MorphSession::load(outfit_base_dir, set)?;
    let body_session = MorphSession::load(body_dir, body_set)?;
    let Some(body_shape) = body_session.shapes.first() else {
        return Err(StudioError::Invalid(format!(
            "body set '{}' has no usable shape",
            body_set.name
        )));
    };
    let body_positions = &body_session.base_meshes[body_shape.mesh_index].positions;
    let osd_file_name = format!("{}_conform.osd", sanitize_file(&set.name));
    let mut new_set = set.clone();
    let mut osd = OsdFile {
        version: 1,
        data: BTreeMap::new(),
    };
    let mut shape_reports: Vec<ConformShapeReport> = outfit_session
        .shapes
        .iter()
        .map(|shape| ConformShapeReport {
            shape: shape.shape.name.clone(),
            vertices: shape.vertex_count,
            sliders_added: Vec::new(),
            data_points: 0,
        })
        .collect();

    // Cache k-nearest body vertices per outfit shape.
    type NeighborList = Vec<Vec<(u16, f32)>>;
    let mut neighbor_cache: Vec<Option<NeighborList>> = vec![None; outfit_session.shapes.len()];

    for (body_slider_idx, body_slider) in body_set.sliders.iter().enumerate() {
        if body_slider.clamp || body_slider.zap || body_slider.uv {
            continue;
        }
        let mut body_diff: BTreeMap<u16, Vec3> = BTreeMap::new();
        for &(vertex, offset) in &body_shape.effects[body_slider_idx] {
            if offset.x == 0.0 && offset.y == 0.0 && offset.z == 0.0 {
                continue;
            }
            *body_diff.entry(vertex).or_insert(Vec3::ZERO) += offset;
        }
        if body_diff.is_empty() {
            continue;
        }
        let needs_shape: Vec<usize> = outfit_session
            .shapes
            .iter()
            .enumerate()
            .filter(|(_, shape)| {
                let outfit_slider_idx = set
                    .sliders
                    .iter()
                    .position(|s| s.name.eq_ignore_ascii_case(&body_slider.name));
                match outfit_slider_idx {
                    Some(idx) => shape.effects[idx].is_empty(),
                    None => true,
                }
            })
            .map(|(index, _)| index)
            .collect();
        if needs_shape.is_empty() {
            continue;
        }
        for shape_index in needs_shape {
            let shape = &outfit_session.shapes[shape_index];
            let mesh = &outfit_session.base_meshes[shape.mesh_index];
            if neighbor_cache[shape_index].is_none() {
                let lists: Vec<Vec<(u16, f32)>> = mesh
                    .positions
                    .iter()
                    .map(|vertex| nearest_body_vertices(body_positions, *vertex, max_results))
                    .collect();
                neighbor_cache[shape_index] = Some(lists);
            }
            let neighbors = neighbor_cache[shape_index].as_ref().unwrap();
            let mut offsets: BTreeMap<u16, Vec3> = BTreeMap::new();
            for (vertex_index, vertex_neighbors) in neighbors.iter().enumerate() {
                let mut total = Vec3::ZERO;
                let mut inv_dist_total = 0.0f32;
                for (rank, (body_vertex, inv_dist)) in vertex_neighbors.iter().enumerate() {
                    match body_diff.get(body_vertex) {
                        Some(diff) => {
                            total += *diff * *inv_dist;
                            inv_dist_total += *inv_dist;
                        }
                        None if rank == 0 => {
                            total = Vec3::ZERO;
                            inv_dist_total = 0.0;
                            break;
                        }
                        None => {}
                    }
                }
                if inv_dist_total > 0.0 {
                    let movement = total / inv_dist_total;
                    if movement.x != 0.0 || movement.y != 0.0 || movement.z != 0.0 {
                        offsets.insert(vertex_index as u16, movement);
                    }
                }
            }
            smooth_sparse_offsets(&mut offsets, mesh, smooth_iterations);
            if offsets.is_empty() {
                continue;
            }
            let data_name_base = format!("{}{}", shape.shape.target, body_slider.name);
            let mut data_name = data_name_base.clone();
            let mut counter = 2;
            while osd.data.contains_key(&data_name) {
                data_name = format!("{data_name_base}_{counter}");
                counter += 1;
            }
            let diffs: Vec<crate::osd::Diff> = offsets
                .iter()
                .map(|(index, offset)| crate::osd::Diff {
                    index: *index,
                    offset: *offset,
                })
                .collect();
            let data_points = diffs.len();
            osd.data.insert(data_name.clone(), diffs);

            // Ensure the slider exists in the outfit set.
            let slider_pos = match new_set
                .sliders
                .iter()
                .position(|s| s.name.eq_ignore_ascii_case(&body_slider.name))
            {
                Some(index) => index,
                None => {
                    let mut cloned = body_slider.clone();
                    cloned.data.clear();
                    new_set.sliders.push(cloned);
                    new_set.sliders.len() - 1
                }
            };
            let target = shape.shape.target.clone();
            if new_set.sliders[slider_pos]
                .data
                .iter()
                .any(|d| d.target.eq_ignore_ascii_case(&target) && d.data_name.eq_ignore_ascii_case(&data_name))
            {
                continue;
            }
            new_set.sliders[slider_pos].data.push(SliderDataRef {
                name: data_name.clone(),
                target,
                local: true,
                data_file: Some(osd_file_name.clone()),
                data_name: data_name.clone(),
                raw: format!("{osd_file_name}\\{data_name}"),
            });
            let shape_report = &mut shape_reports[shape_index];
            shape_report.sliders_added.push(body_slider.name.clone());
            shape_report.data_points += data_points;
        }
    }

    let report = ConformReport {
        set: set.name.clone(),
        body_set: body_set.name.clone(),
        body_shape: body_shape.shape.name.clone(),
        max_results,
        smooth_iterations,
        shapes: shape_reports,
        osd_file: osd_file_name,
        osd_data_records: osd.data.len(),
    };
    Ok((new_set, report, osd))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_set() -> SliderSet {
        SliderSet {
            name: "TWB 3BBB Body".to_owned(),
            data_folder: "TWB 3BBB Body".to_owned(),
            source_file: "TWB 3BBB Body.nif".to_owned(),
            output_path: "Meshes".to_owned(),
            output_file: "FemaleBody".to_owned(),
            gen_weights: false,
            prevent_morph_file: false,
            shapes: vec![ShapeAttribute {
                name: "TWB-3BBB".to_owned(),
                target: "True Wasteland Body".to_owned(),
                data_folder: Some("CBBE".to_owned()),
            }],
            sliders: Vec::new(),
        }
    }

    #[test]
    fn local_osd_data_resolves_against_the_set_data_folder() {
        let set = test_set();
        let base = Path::new("/game/Tools/BodySlide");
        assert_eq!(
            resolve_data_paths(
                base,
                &set,
                Some("CBBE"),
                "The Wasteland Body.osd",
                true
            ),
            vec![base.join("ShapeData/TWB 3BBB Body/The Wasteland Body.osd")]
        );
        assert_eq!(
            resolve_data_paths(base, &set, Some("CBBE"), "CBBEBody.osd", false),
            vec![
                base.join("ShapeData/CBBE/CBBEBody.osd"),
                base.join("ShapeData/CBBEBody.osd")
            ]
        );
    }
}
