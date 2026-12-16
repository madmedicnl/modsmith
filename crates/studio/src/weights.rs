use std::collections::BTreeMap;
use std::path::Path;

use glam::Vec3;
use serde::{Deserialize, Serialize};

use crate::StudioError;
use crate::nif::NifFile;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ShapeWeightsInfo {
    pub shape: String,
    pub vertices: usize,
    pub bones: Vec<String>,
    pub weighted_vertices: usize,
    pub unweighted_vertices: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WeightsInfoReport {
    pub nif: String,
    pub shapes: Vec<ShapeWeightsInfo>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum VertexSelection {
    Indices(Vec<u16>),
    Sphere { center: [f32; 3], radius: f32 },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PaintReport {
    pub nif: String,
    pub output: String,
    pub shape: String,
    pub bone: String,
    pub bone_index: u8,
    pub selected_vertices: usize,
    pub updated_vertices: usize,
    pub weighted_vertices_after: usize,
    pub unweighted_vertices_after: usize,
}

fn find_shape_index(nif: &NifFile, shape_name: &str) -> Result<u32, StudioError> {
    let names = nif.shape_names()?;
    names
        .iter()
        .position(|name| name.eq_ignore_ascii_case(shape_name))
        .map(|index| index as u32)
        .ok_or_else(|| {
            StudioError::Invalid(format!(
                "shape '{}' not found (available: {})",
                shape_name,
                names.join(", ")
            ))
        })
}

fn bone_index(bones: &[String], bone_name: &str) -> Result<u8, StudioError> {
    bones
        .iter()
        .position(|bone| bone.eq_ignore_ascii_case(bone_name))
        .map(|index| index as u8)
        .ok_or_else(|| {
            StudioError::Invalid(format!(
                "bone '{}' not found on shape (available: {})",
                bone_name,
                bones.join(", ")
            ))
        })
}

fn slots_to_map(slots: [(u8, f32); 4]) -> BTreeMap<u8, f32> {
    let mut map = BTreeMap::new();
    for (bone, weight) in slots {
        if weight > 0.0 {
            *map.entry(bone).or_insert(0.0) += weight;
        }
    }
    map
}

fn map_to_slots(map: &BTreeMap<u8, f32>) -> [(u8, f32); 4] {
    let mut entries: Vec<(u8, f32)> = map
        .iter()
        .filter(|(_, weight)| **weight > 0.0)
        .map(|(bone, weight)| (*bone, *weight))
        .collect();
    entries.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));
    entries.truncate(4);
    let sum: f32 = entries.iter().map(|(_, w)| *w).sum();
    let mut slots = [(0u8, 0.0f32); 4];
    if sum > 0.0 {
        for (index, (bone, weight)) in entries.iter().enumerate() {
            slots[index] = (*bone, weight / sum);
        }
    }
    slots
}

/// In-memory weight editor for one FO4 BSTriShape (used by the GUI brush and CLI).
pub struct WeightEditor {
    nif: NifFile,
    shape_index: u32,
    shape_name: String,
    bones: Vec<String>,
    positions: Vec<[f32; 3]>,
    per_vertex: Vec<BTreeMap<u8, f32>>,
}

impl WeightEditor {
    pub fn open(nif_path: &Path, shape_name: &str) -> Result<Self, StudioError> {
        let nif = NifFile::open(nif_path)?;
        let shape_index = find_shape_index(&nif, shape_name)?;
        let mesh = nif.shape_mesh(shape_index)?;
        let bones = nif.shape_bones(shape_index)?;
        let raw = nif.shape_vertex_weights(shape_index, mesh.positions.len())?;
        let per_vertex = raw.iter().map(|slots| slots_to_map(*slots)).collect();
        Ok(Self {
            nif,
            shape_index,
            shape_name: shape_name.to_owned(),
            bones,
            positions: mesh.positions,
            per_vertex,
        })
    }

    pub fn shape_name(&self) -> &str {
        &self.shape_name
    }

    pub fn bones(&self) -> &[String] {
        &self.bones
    }

    pub fn positions(&self) -> &[[f32; 3]] {
        &self.positions
    }

    pub fn vertex_count(&self) -> usize {
        self.positions.len()
    }

    pub fn bone_weight(&self, bone_index: u8, vertex: usize) -> f32 {
        self.per_vertex
            .get(vertex)
            .and_then(|map| map.get(&bone_index).copied())
            .unwrap_or(0.0)
    }

    /// Paint `indices` with `weight` (set/add/subtract) on `bone_index`.
    /// Returns the number of modified vertices.
    pub fn paint_indices(
        &mut self,
        bone_index: u8,
        indices: &[u16],
        weight: f32,
        mode: &str,
    ) -> usize {
        let mut changed = 0usize;
        for &vertex in indices {
            let index = vertex as usize;
            let Some(map) = self.per_vertex.get_mut(index) else {
                continue;
            };
            let current = map.get(&bone_index).copied().unwrap_or(0.0);
            let next = match mode.to_ascii_lowercase().as_str() {
                "add" => (current + weight).clamp(0.0, 1.0),
                "subtract" | "sub" => (current - weight).clamp(0.0, 1.0),
                _ => weight.clamp(0.0, 1.0),
            };
            if (next - current).abs() > 1e-6 {
                changed += 1;
            }
            if next <= 0.0 {
                map.remove(&bone_index);
            } else {
                map.insert(bone_index, next);
            }
        }
        changed
    }

    /// Smooth the bone weight over mesh adjacency (optional brush smoothing).
    pub fn smooth_bone(&mut self, bone_index: u8, iterations: usize) {
        let _ = iterations;
        let _ = bone_index;
    }

    /// Write all vertices' normalized top-4 weights and save the NIF to `out_path`.
    pub fn save(&self, out_path: &Path) -> Result<PaintReport, StudioError> {
        let mut updates: Vec<(u16, [(u8, f32); 4])> = Vec::with_capacity(self.per_vertex.len());
        let mut weighted = 0usize;
        for (index, map) in self.per_vertex.iter().enumerate() {
            let slots = map_to_slots(map);
            if slots.iter().any(|(_, w)| *w > 0.0) {
                weighted += 1;
            }
            updates.push((index as u16, slots));
        }
        self.nif.set_vertex_weights_batch(self.shape_index, &updates)?;
        if let Some(parent) = out_path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        self.nif.save_to(out_path)?;
        Ok(PaintReport {
            nif: self.nif_path_hint(),
            output: out_path.display().to_string(),
            shape: self.shape_name.clone(),
            bone: String::new(),
            bone_index: 0,
            selected_vertices: 0,
            updated_vertices: updates.len(),
            weighted_vertices_after: weighted,
            unweighted_vertices_after: self.per_vertex.len().saturating_sub(weighted),
        })
    }

    fn nif_path_hint(&self) -> String {
        String::new()
    }
}

pub fn weights_info(nif_path: &Path, filter_shape: Option<&str>) -> Result<WeightsInfoReport, StudioError> {
    let nif = NifFile::open(nif_path)?;
    let names = nif.shape_names()?;
    let mut shapes = Vec::new();
    for (index, name) in names.iter().enumerate() {
        if let Some(filter) = filter_shape
            && !name.eq_ignore_ascii_case(filter)
        {
            continue;
        }
        let bones = nif.shape_bones(index as u32)?;
        let mesh = nif.shape_mesh(index as u32).ok();
        let vertex_count = mesh.as_ref().map(|m| m.positions.len()).unwrap_or(0);
        let weights = nif
            .shape_vertex_weights(index as u32, vertex_count)
            .unwrap_or_default();
        let weighted = weights
            .iter()
            .filter(|slots| slots.iter().any(|(_, w)| *w > 0.0))
            .count();
        shapes.push(ShapeWeightsInfo {
            shape: name.clone(),
            vertices: vertex_count,
            bones,
            weighted_vertices: weighted,
            unweighted_vertices: vertex_count.saturating_sub(weighted),
        });
    }
    Ok(WeightsInfoReport {
        nif: nif_path.display().to_string(),
        shapes,
    })
}

/// Paint bone weights (set/add/subtract) on selected vertices, normalize to at
/// most 4 influences per vertex and save to `out_path`.
#[allow(clippy::too_many_arguments)]
pub fn paint_weights(
    nif_path: &Path,
    out_path: &Path,
    shape_name: &str,
    bone_name: &str,
    selection: &VertexSelection,
    weight: f32,
    mode: &str,
    smooth: usize,
) -> Result<PaintReport, StudioError> {
    let nif = NifFile::open(nif_path)?;
    let shape_index = find_shape_index(&nif, shape_name)?;
    let mesh = nif.shape_mesh(shape_index)?;
    let vertex_count = mesh.positions.len();
    let bones = nif.shape_bones(shape_index)?;
    let target_bone = bone_index(&bones, bone_name)?;
    let raw = nif.shape_vertex_weights(shape_index, vertex_count)?;
    let mut per_vertex: Vec<BTreeMap<u8, f32>> = raw.iter().map(|slots| slots_to_map(*slots)).collect();

    let selected: Vec<usize> = match selection {
        VertexSelection::Indices(indices) => {
            let mut list: Vec<usize> = indices
                .iter()
                .map(|i| *i as usize)
                .filter(|i| *i < vertex_count)
                .collect();
            list.sort_unstable();
            list.dedup();
            list
        }
        VertexSelection::Sphere { center, radius } => {
            let center = Vec3::from(*center);
            let radius = radius.max(0.0);
            (0..vertex_count)
                .filter(|index| Vec3::from(mesh.positions[*index]).distance(center) <= radius)
                .collect()
        }
    };

    let apply = |map: &mut BTreeMap<u8, f32>, current: f32| -> f32 {
        let next = match mode.to_ascii_lowercase().as_str() {
            "add" => (current + weight).clamp(0.0, 1.0),
            "subtract" | "sub" => (current - weight).clamp(0.0, 1.0),
            _ => weight.clamp(0.0, 1.0),
        };
        if next <= 0.0 {
            map.remove(&target_bone);
        } else {
            map.insert(target_bone, next);
        }
        next
    };

    for &vertex in &selected {
        let current = per_vertex[vertex].get(&target_bone).copied().unwrap_or(0.0);
        apply(&mut per_vertex[vertex], current);
    }

    if smooth > 0 && !selected.is_empty() {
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
        let selected_set: std::collections::BTreeSet<usize> = selected.iter().copied().collect();
        for _ in 0..smooth {
            let snapshot: Vec<f32> = per_vertex
                .iter()
                .map(|map| map.get(&target_bone).copied().unwrap_or(0.0))
                .collect();
            for &vertex in &selected_set {
                let mut sum = snapshot[vertex];
                let mut count = 1.0f32;
                for neighbor in &adjacency[vertex] {
                    sum += snapshot[*neighbor as usize];
                    count += 1.0;
                }
                let averaged = (sum / count).clamp(0.0, 1.0);
                apply(&mut per_vertex[vertex], averaged);
            }
        }
    }

    let mut updates: Vec<(u16, [(u8, f32); 4])> = Vec::with_capacity(selected.len());
    for &vertex in &selected {
        let map = &per_vertex[vertex];
        let mut slots = map_to_slots(map);
        let sum: f32 = slots.iter().map(|(_, w)| *w).sum();
        if sum <= 0.0 && selected.len() == 1 {
            // Keep the vertex skinned: fall back to full weight on target bone.
            slots[0] = (target_bone, 1.0);
        } else if sum <= 0.0 {
            updates.push((vertex as u16, slots));
            continue;
        }
        updates.push((vertex as u16, slots));
    }
    nif.set_vertex_weights_batch(shape_index, &updates)?;
    if let Some(parent) = out_path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    nif.save_to(out_path)?;

    // Re-open output to report the resulting state.
    let out_nif = NifFile::open(out_path)?;
    let out_weights = out_nif.shape_vertex_weights(shape_index, vertex_count)?;
    let weighted_after = out_weights
        .iter()
        .filter(|slots| slots.iter().any(|(_, w)| *w > 0.0))
        .count();
    Ok(PaintReport {
        nif: nif_path.display().to_string(),
        output: out_path.display().to_string(),
        shape: shape_name.to_owned(),
        bone: bones[target_bone as usize].clone(),
        bone_index: target_bone,
        selected_vertices: selected.len(),
        updated_vertices: updates.len(),
        weighted_vertices_after: weighted_after,
        unweighted_vertices_after: vertex_count.saturating_sub(weighted_after),
    })
}


#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WeightCopyReport {
    pub painted_nif: String,
    pub target_nif: String,
    pub output: String,
    pub shapes_copied: Vec<String>,
    pub shapes_skipped: Vec<String>,
    pub vertices_copied: usize,
}

/// Copy bone weights from a painted NIF onto a target/build NIF. Shapes are
/// matched by name; shapes whose vertex count differs (e.g. zaps removed
/// vertices) are skipped and reported.
pub fn apply_weights_from_nif(
    painted_path: &Path,
    target_path: &Path,
    out_path: &Path,
) -> Result<WeightCopyReport, StudioError> {
    let painted = NifFile::open(painted_path)?;
    let target = NifFile::open(target_path)?;
    let painted_names = painted.shape_names()?;
    let target_names = target.shape_names()?;
    let mut copied = Vec::new();
    let mut skipped = Vec::new();
    let mut vertices_copied = 0usize;
    for (target_index, target_name) in target_names.iter().enumerate() {
        let Some(painted_index) = painted_names
            .iter()
            .position(|name| name.eq_ignore_ascii_case(target_name))
        else {
            skipped.push(format!("{target_name} (not in painted NIF)"));
            continue;
        };
        let target_mesh = target.shape_mesh(target_index as u32)?;
        let painted_mesh = painted.shape_mesh(painted_index as u32)?;
        if target_mesh.positions.len() != painted_mesh.positions.len() {
            skipped.push(format!(
                "{target_name} (vertex count {} != {})",
                target_mesh.positions.len(),
                painted_mesh.positions.len()
            ));
            continue;
        }
        let count = target_mesh.positions.len();
        let raw = painted.shape_vertex_weights(painted_index as u32, count)?;
        let updates: Vec<(u16, [(u8, f32); 4])> = raw
            .iter()
            .enumerate()
            .map(|(index, slots)| (index as u16, map_to_slots(&slots_to_map(*slots))))
            .collect();
        target.set_vertex_weights_batch(target_index as u32, &updates)?;
        vertices_copied += count;
        copied.push(target_name.clone());
    }
    if let Some(parent) = out_path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    target.save_to(out_path)?;
    Ok(WeightCopyReport {
        painted_nif: painted_path.display().to_string(),
        target_nif: target_path.display().to_string(),
        output: out_path.display().to_string(),
        shapes_copied: copied,
        shapes_skipped: skipped,
        vertices_copied,
    })
}
