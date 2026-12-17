use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::StudioError;
use crate::morph::source_nif_path;
use crate::nif::NifFile;
use crate::slider::{self, ShapeAttribute, SliderSet};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ImportReport {
    pub project_dir: String,
    pub set_name: String,
    pub source_nif: String,
    pub shapes_added: usize,
    pub shapes_total: usize,
    pub shape_names: Vec<String>,
    pub appended: bool,
    pub warnings: Vec<String>,
}

fn safe_file_name(name: &str) -> String {
    let mut out = String::with_capacity(name.len());
    for ch in name.chars() {
        if ch.is_ascii_alphanumeric() || matches!(ch, '.' | '-' | '_') {
            out.push(ch);
        } else {
            out.push('_');
        }
    }
    let trimmed = out.trim_matches('.').trim_matches('_');
    if trimmed.is_empty() {
        "ImportedOutfit".to_owned()
    } else {
        trimmed.to_owned()
    }
}

/// Create a standalone BodySlide-style Studio project from a clothing/outfit
/// NIF (e.g. a piece shipped by another mod). The imported shapes are static
/// (no SliderData/OSD): they can be previewed, sculpted in Edit, textured,
/// conformed, exported and packaged like any other Studio project.
pub fn create_static_project(
    out_dir: &Path,
    name: &str,
    nif_path: &Path,
) -> Result<ImportReport, StudioError> {
    let name = name.trim();
    if name.is_empty() {
        return Err(StudioError::Invalid("project name is empty".to_owned()));
    }
    if !nif_path.is_file() {
        return Err(StudioError::Invalid(format!(
            "clothing NIF not found: {}",
            nif_path.display()
        )));
    }
    let nif = NifFile::open(nif_path)?;
    let names = nif.shape_names()?;
    if names.is_empty() {
        return Err(StudioError::Invalid(format!(
            "NIF contains no shapes: {}",
            nif_path.display()
        )));
    }
    let safe = safe_file_name(name);
    let data_folder = safe.clone();
    let source_file = format!("{safe}.nif");
    let shape_dir = out_dir.join("ShapeData").join(&data_folder);
    std::fs::create_dir_all(&shape_dir)?;
    let dest_nif = shape_dir.join(&source_file);
    if nif_path.canonicalize().ok() != dest_nif.canonicalize().ok() || !dest_nif.is_file() {
        std::fs::copy(nif_path, &dest_nif)?;
    }
    let shapes: Vec<ShapeAttribute> = names
        .iter()
        .map(|shape| ShapeAttribute {
            name: shape.clone(),
            target: shape.clone(),
            data_folder: None,
        })
        .collect();
    let set = SliderSet {
        name: name.to_owned(),
        data_folder,
        source_file,
        output_path: "Meshes/Actors/Character/CharacterAssets".to_owned(),
        output_file: safe.clone(),
        gen_weights: false,
        prevent_morph_file: false,
        shapes: shapes.clone(),
        sliders: Vec::new(),
    };
    let osp = out_dir
        .join("SliderSets")
        .join(format!("{safe}.osp"));
    slider::write_slider_set_file(&osp, std::slice::from_ref(&set))?;
    std::fs::create_dir_all(out_dir.join("SliderPresets"))?;
    Ok(ImportReport {
        project_dir: out_dir.display().to_string(),
        set_name: name.to_owned(),
        source_nif: dest_nif.display().to_string(),
        shapes_added: shapes.len(),
        shapes_total: shapes.len(),
        shape_names: shapes.into_iter().map(|shape| shape.name).collect(),
        appended: false,
        warnings: Vec::new(),
    })
}

/// Append all shapes from another clothing NIF to an existing static Studio
/// project (or any project whose source NIF can accept cloned shapes). Existing
/// shapes/sliders/OSD data are preserved; colliding shape names get `_2` etc.
pub fn append_nif_to_project(
    project_dir: &Path,
    set_name: &str,
    nif_path: &Path,
) -> Result<ImportReport, StudioError> {
    if !nif_path.is_file() {
        return Err(StudioError::Invalid(format!(
            "clothing NIF not found: {}",
            nif_path.display()
        )));
    }
    let sets = slider::load_slider_sets(project_dir)?;
    let mut set = sets
        .values()
        .find(|set| set.name.eq_ignore_ascii_case(set_name))
        .cloned()
        .ok_or_else(|| {
            StudioError::Invalid(format!(
                "slider set '{set_name}' not found in {}",
                project_dir.display()
            ))
        })?;
    let source_path = source_nif_path(project_dir, &set);
    if !source_path.is_file() {
        return Err(StudioError::Invalid(format!(
            "project source NIF not found: {}",
            source_path.display()
        )));
    }
    let source_nif = NifFile::open(nif_path)?;
    let source_names = source_nif.shape_names()?;
    if source_names.is_empty() {
        return Err(StudioError::Invalid(format!(
            "NIF contains no shapes: {}",
            nif_path.display()
        )));
    }
    let target_nif = NifFile::open(&source_path)?;
    let mut used: BTreeSet<String> = target_nif
        .shape_names()?
        .into_iter()
        .map(|name| name.to_ascii_lowercase())
        .collect();
    let mut new_shapes = Vec::new();
    for source_name in &source_names {
        let mut dest_name = source_name.clone();
        let mut counter = 2usize;
        while !used.insert(dest_name.to_ascii_lowercase()) {
            dest_name = format!("{source_name}_{counter}");
            counter += 1;
        }
        target_nif.clone_shape_from(&source_nif, source_name, &dest_name)?;
        new_shapes.push(ShapeAttribute {
            name: dest_name.clone(),
            target: dest_name,
            data_folder: None,
        });
    }
    let temp_path = source_path.with_file_name(format!(
        ".{}.import-tmp.nif",
        source_path
            .file_stem()
            .and_then(|stem| stem.to_str())
            .unwrap_or("outfit")
    ));
    if let Err(error) = target_nif.save_to(&temp_path) {
        let _ = std::fs::remove_file(&temp_path);
        return Err(error.into());
    }
    std::fs::rename(&temp_path, &source_path)?;
    set.shapes.extend(new_shapes.clone());
    let osp = slider::find_slider_set_file(project_dir, &set.name)
        .unwrap_or_else(|| {
            project_dir
                .join("SliderSets")
                .join(format!("{}.osp", safe_file_name(&set.name)))
        });
    let mut file_sets = if osp.is_file() {
        let text = std::fs::read_to_string(&osp)?;
        slider::parse_slider_sets(&text)?
    } else {
        Vec::new()
    };
    if let Some(existing) = file_sets
        .iter_mut()
        .find(|existing| existing.name.eq_ignore_ascii_case(&set.name))
    {
        *existing = set.clone();
    } else {
        file_sets.push(set.clone());
    }
    slider::write_slider_set_file(&osp, &file_sets)?;
    let added_names: Vec<String> = new_shapes.into_iter().map(|shape| shape.name).collect();
    Ok(ImportReport {
        project_dir: project_dir.display().to_string(),
        set_name: set.name.clone(),
        source_nif: source_path.display().to_string(),
        shapes_added: added_names.len(),
        shapes_total: set.shapes.len(),
        shape_names: added_names,
        appended: true,
        warnings: Vec::new(),
    })
}

/// Candidate NIF paths discoverable under installed store mods (for the GUI
/// clothing importer). Returned as `(mod_name, mod_id, relative_path, path)`.
pub fn discover_store_nifs(
    store: &modsmith_core::store::Store,
) -> Vec<(String, String, String, PathBuf)> {
    let mut out = Vec::new();
    let Ok(mods) = store.list_mods() else {
        return out;
    };
    for record in mods {
        let root = store.mod_root(&record.id);
        if !root.is_dir() {
            continue;
        }
        let mut files = Vec::new();
        collect_nifs(&root, &root, &mut files);
        for relative in files {
            let path = root.join(&relative);
            if path.is_file() {
                out.push((
                    record.name.clone(),
                    record.id.clone(),
                    relative.replace('\\', "/"),
                    path,
                ));
            }
        }
    }
    out.sort_by(|a, b| {
        a.0.to_ascii_lowercase()
            .cmp(&b.0.to_ascii_lowercase())
            .then_with(|| a.2.to_ascii_lowercase().cmp(&b.2.to_ascii_lowercase()))
    });
    out
}

fn collect_nifs(root: &Path, dir: &Path, out: &mut Vec<String>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            collect_nifs(root, &path, out);
        } else if path
            .extension()
            .and_then(|ext| ext.to_str())
            .is_some_and(|ext| ext.eq_ignore_ascii_case("nif"))
            && let Ok(rel) = path.strip_prefix(root)
        {
            out.push(rel.to_string_lossy().into_owned());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn safe_names_and_missing_inputs() {
        assert_eq!(safe_file_name("New Outfit!"), "New_Outfit");
        assert_eq!(safe_file_name("..."), "ImportedOutfit");
        let tmp = tempfile::tempdir().unwrap();
        assert!(matches!(
            create_static_project(tmp.path(), "X", &tmp.path().join("missing.nif")),
            Err(StudioError::Invalid(_))
        ));
        assert!(matches!(
            append_nif_to_project(tmp.path(), "X", &tmp.path().join("missing.nif")),
            Err(StudioError::Invalid(_))
        ));
    }
}
