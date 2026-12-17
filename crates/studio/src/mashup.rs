use std::collections::HashMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::StudioError;
use crate::morph::source_nif_path;
use crate::nif::NifFile;
use crate::slider::{Slider, SliderDataRef, SliderSet, load_slider_sets, load_presets};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MashupPartSpec {
    pub source_dir: PathBuf,
    pub set_name: String,
    /// Empty = all shapes of the set; otherwise shape (or target) names.
    pub shapes: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MashupShapeReport {
    pub source_dir: String,
    pub source_set: String,
    pub source_shape: String,
    pub source_target: String,
    pub shape: String,
    pub target: String,
    pub data_refs: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MashupReport {
    pub name: String,
    pub project_dir: String,
    pub osp_path: String,
    pub nif_path: String,
    pub shapes: Vec<MashupShapeReport>,
    pub sliders: usize,
    pub osd_files_copied: usize,
    pub output_path: String,
    pub output_file: String,
    /// Body/reference shapes that were selected but are never exported into an
    /// outfit (use them as a preview mannequin instead).
    #[serde(default)]
    pub excluded_body_shapes: Vec<String>,
    pub warnings: Vec<String>,
}

/// Body sets are reference geometry (the body mod builds them); an outfit
/// mashup must only export clothing/armor shapes.
fn is_body_slider_set(set: &SliderSet) -> bool {
    let stem = set
        .output_file
        .trim_end_matches(".nif")
        .trim_end_matches(".NIF")
        .to_ascii_lowercase();
    matches!(
        stem.as_str(),
        "femalebody" | "malebody" | "1stpersonfemalebody" | "1stpersonmalebody"
    )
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
        "Mashup".to_owned()
    } else {
        trimmed.to_owned()
    }
}

fn xml_escape(value: &str) -> String {
    value
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&apos;")
}

fn resolve_osd(base_dir: &Path, set: &SliderSet, shape_folder: Option<&str>, file: &str, local: bool) -> Option<PathBuf> {
    let folder = shape_folder.unwrap_or(&set.data_folder);
    let mut candidates = Vec::new();
    if local {
        candidates.push(base_dir.join("ShapeData").join(folder).join(file));
    } else {
        candidates.push(base_dir.join("ShapeData").join(folder).join(file));
        candidates.push(base_dir.join("ShapeData").join(file));
    }
    candidates.into_iter().find(|candidate| candidate.is_file())
}

struct SelectedShape {
    part_index: usize,
    source_dir: PathBuf,
    source_set: SliderSet,
    source_shape_name: String, // actual shape name in the source NIF
    source_attr_name: String,  // shape attribute name in the source set
    source_target: String,
    source_folder: Option<String>,
    dest_shape_name: String,
    dest_target: String,
}

/// Build a standalone Studio mashup: copy selected shapes from multiple NIFs into
/// one new NIF, copy all needed OSD data under unique names and write a new
/// self-contained slider set (.osp + ShapeData/ + SliderPresets/) under `out_dir`.
pub fn create_mashup(
    out_dir: &Path,
    name: &str,
    parts: &[MashupPartSpec],
    output_path: Option<&str>,
    output_file: Option<&str>,
) -> Result<MashupReport, StudioError> {
    if name.trim().is_empty() {
        return Err(StudioError::Invalid("mashup name is empty".to_owned()));
    }
    if parts.is_empty() {
        return Err(StudioError::Invalid("at least one --part is required".to_owned()));
    }
    let safe_name = safe_file_name(name);
    let mut warnings = Vec::new();
    let mut excluded_body_shapes: Vec<String> = Vec::new();
    let mut selected: Vec<SelectedShape> = Vec::new();
    let mut first_set: Option<SliderSet> = None;
    let mut first_source_dir: Option<PathBuf> = None;

    for (part_index, part) in parts.iter().enumerate() {
        let sets = load_slider_sets(&part.source_dir)?;
        let set = sets
            .values()
            .find(|s| s.name.eq_ignore_ascii_case(&part.set_name))
            .cloned()
            .ok_or_else(|| {
                StudioError::Invalid(format!(
                    "slider set '{}' not found in {}",
                    part.set_name,
                    part.source_dir.display()
                ))
            })?;
        let nif_path = source_nif_path(&part.source_dir, &set);
        if !nif_path.is_file() {
            return Err(StudioError::Invalid(format!(
                "source NIF not found: {}",
                nif_path.display()
            )));
        }
        let nif = NifFile::open(&nif_path)?;
        let nif_shapes = nif.shape_names()?;
        let find_nif_shape = |wanted: &str| -> Option<String> {
            nif_shapes
                .iter()
                .find(|candidate| candidate.eq_ignore_ascii_case(wanted))
                .cloned()
        };
        let chosen_attrs: Vec<_> = if part.shapes.is_empty() {
            set.shapes
                .iter()
                .filter(|shape| find_nif_shape(&shape.name).is_some())
                .cloned()
                .collect()
        } else {
            let mut attrs = Vec::new();
            for wanted in &part.shapes {
                let found = set.shapes.iter().find(|shape| {
                    shape.name.eq_ignore_ascii_case(wanted)
                        || shape.target.eq_ignore_ascii_case(wanted)
                });
                match found {
                    Some(attr) => attrs.push(attr.clone()),
                    None => {
                        return Err(StudioError::Invalid(format!(
                            "shape '{}' not found in set '{}' (available: {})",
                            wanted,
                            set.name,
                            set.shapes
                                .iter()
                                .map(|s| s.name.as_str())
                                .collect::<Vec<_>>()
                                .join(", ")
                        )));
                    }
                }
            }
            attrs
        };
        if chosen_attrs.is_empty() {
            return Err(StudioError::Invalid(format!(
                "no shapes selected from set '{}'",
                set.name
            )));
        }
        for attr in chosen_attrs {
            if is_body_slider_set(&set) {
                excluded_body_shapes.push(format!("{}::{}", set.name, attr.name));
                warnings.push(format!(
                    "body/reference shape '{}' from set '{}' was not exported; use a body set as preview mannequin (--mannequin-set) instead",
                    attr.name, set.name
                ));
                continue;
            }
            let Some(actual) = find_nif_shape(&attr.name) else {
                warnings.push(format!(
                    "shape '{}' from set '{}' not present in {}; skipped",
                    attr.name,
                    set.name,
                    nif_path.display()
                ));
                continue;
            };
            if first_set.is_none() {
                first_set = Some(set.clone());
                first_source_dir = Some(part.source_dir.clone());
            }
            selected.push(SelectedShape {
                part_index,
                source_dir: part.source_dir.clone(),
                source_set: set.clone(),
                source_shape_name: actual,
                source_attr_name: attr.name.clone(),
                source_target: attr.target.clone(),
                source_folder: attr.data_folder.clone(),
                dest_shape_name: String::new(),
                dest_target: String::new(),
            });
        }
    }
    if selected.is_empty() {
        if !excluded_body_shapes.is_empty() {
            return Err(StudioError::Invalid(format!(
                "no outfit shapes selected; body/reference shapes are preview-only and were excluded: {}",
                excluded_body_shapes.join(", ")
            )));
        }
        return Err(StudioError::Invalid("no shapes could be selected".to_owned()));
    }
    let first_set = first_set.expect("first set");

    // Unique destination shape and target names.
    let mut used_shapes: std::collections::BTreeSet<String> = Default::default();
    let mut used_targets: std::collections::BTreeSet<String> = Default::default();
    for (index, shape) in selected.iter_mut().enumerate() {
        let mut dest_shape = shape.source_shape_name.clone();
        let mut counter = 2;
        while !used_shapes.insert(dest_shape.to_ascii_lowercase()) {
            dest_shape = format!("{}_{}", shape.source_shape_name, counter);
            counter += 1;
        }
        shape.dest_shape_name = dest_shape;

        let mut dest_target = shape.source_target.clone();
        let mut counter = 2;
        while !used_targets.insert(dest_target.to_ascii_lowercase()) {
            dest_target = format!("{}_{}", shape.source_target, counter);
            counter += 1;
        }
        shape.dest_target = dest_target;
        let _ = index;
    }

    // Composite NIF: copy of first part's NIF retaining only selected shapes, then
    // clone the other selected shapes from their sources.
    let first_nif_path = source_nif_path(&selected[0].source_dir, &selected[0].source_set);
    let composite = NifFile::open(&first_nif_path)?;
    let keep_first: Vec<&str> = selected
        .iter()
        .filter(|shape| shape.part_index == selected[0].part_index)
        .map(|shape| shape.source_shape_name.as_str())
        .collect();
    composite.retain_shapes(&keep_first)?;
    for shape in selected
        .iter()
        .filter(|shape| shape.part_index != selected[0].part_index)
    {
        let src_path = source_nif_path(&shape.source_dir, &shape.source_set);
        let src_nif = NifFile::open(&src_path)?;
        composite.clone_shape_from(&src_nif, &shape.source_shape_name, &shape.dest_shape_name)?;
    }

    let data_folder = safe_name.clone();
    let shape_data_dir = out_dir.join("ShapeData").join(&data_folder);
    std::fs::create_dir_all(&shape_data_dir)?;
    let nif_filename = format!("{safe_name}.nif");
    let nif_path = shape_data_dir.join(&nif_filename);
    composite.save_to(&nif_path)?;

    // Sliders union + data refs mapped to copied OSD files.
    let mut sliders: Vec<Slider> = Vec::new();
    let mut copied_files: HashMap<PathBuf, String> = HashMap::new();
    let mut used_osd_names: std::collections::BTreeSet<String> = Default::default();
    let mut shape_reports: Vec<MashupShapeReport> = Vec::new();

    for shape in &selected {
        let mut data_refs_count = 0usize;
        for source_slider in &shape.source_set.sliders {
            let matching: Vec<&SliderDataRef> = source_slider
                .data
                .iter()
                .filter(|data_ref| data_ref.target.eq_ignore_ascii_case(&shape.source_target))
                .collect();
            if matching.is_empty() {
                continue;
            }
            let target_slider = if let Some(existing) =
                sliders.iter_mut().find(|s| s.name.eq_ignore_ascii_case(&source_slider.name))
            {
                existing
            } else {
                sliders.push(Slider {
                    name: source_slider.name.clone(),
                    invert: source_slider.invert,
                    hidden: source_slider.hidden,
                    zap: source_slider.zap,
                    clamp: source_slider.clamp,
                    uv: source_slider.uv,
                    default_value: source_slider.default_value,
                    data: Vec::new(),
                    big_value: source_slider.big_value,
                    small_value: source_slider.small_value,
                    zaptoggles: source_slider.zaptoggles.clone(),
                });
                sliders.last_mut().unwrap()
            };
            for data_ref in matching {
                let Some(data_file) = data_ref.data_file.as_deref() else {
                    warnings.push(format!(
                        "{}: no OSD file in data reference '{}'",
                        source_slider.name, data_ref.raw
                    ));
                    continue;
                };
                let Some(source_osd) = resolve_osd(
                    &shape.source_dir,
                    &shape.source_set,
                    shape.source_folder.as_deref(),
                    data_file,
                    data_ref.local,
                ) else {
                    warnings.push(format!(
                        "{}: OSD file '{}' not found in {}",
                        source_slider.name,
                        data_file,
                        shape.source_dir.display()
                    ));
                    continue;
                };
                let dest_file = if let Some(existing) = copied_files.get(&source_osd) {
                    existing.clone()
                } else {
                    let base = safe_file_name(data_file);
                    let mut candidate = format!("p{}_{}", shape.part_index, base);
                    let mut counter = 2;
                    while !used_osd_names.insert(candidate.to_ascii_lowercase()) {
                        candidate = format!("p{}_{}_{}", shape.part_index, counter, base);
                        counter += 1;
                    }
                    std::fs::copy(&source_osd, shape_data_dir.join(&candidate))?;
                    copied_files.insert(source_osd.clone(), candidate.clone());
                    candidate
                };
                target_slider.data.push(SliderDataRef {
                    name: data_ref.name.clone(),
                    target: shape.dest_target.clone(),
                    local: true,
                    data_file: Some(dest_file.clone()),
                    data_name: data_ref.data_name.clone(),
                    raw: format!("{dest_file}\\{}", data_ref.data_name),
                });
                data_refs_count += 1;
            }
        }
        shape_reports.push(MashupShapeReport {
            source_dir: shape.source_dir.display().to_string(),
            source_set: shape.source_set.name.clone(),
            source_shape: shape.source_attr_name.clone(),
            source_target: shape.source_target.clone(),
            shape: shape.dest_shape_name.clone(),
            target: shape.dest_target.clone(),
            data_refs: data_refs_count,
        });
    }
    sliders.retain(|slider| !slider.data.is_empty());

    let output_path = output_path
        .map(str::to_owned)
        .unwrap_or_else(|| {
            if first_set.output_path.is_empty() {
                "Meshes/Actors/Character/CharacterAssets".to_owned()
            } else {
                first_set.output_path.clone()
            }
        });
    let output_file = output_file
        .map(str::to_owned)
        .unwrap_or_else(|| {
            let base = first_set.output_file.trim_end_matches(".nif");
            if base.is_empty() {
                safe_name.clone()
            } else {
                base.to_owned()
            }
        });

    // Write the standalone .osp XML.
    let osp_dir = out_dir.join("SliderSets");
    std::fs::create_dir_all(&osp_dir)?;
    let osp_path = osp_dir.join(format!("{safe_name}.osp"));
    let mut xml = String::from("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<SliderSetInfo version=\"1\">\n");
    xml.push_str(&format!("  <SliderSet name=\"{}\">\n", xml_escape(name)));
    xml.push_str(&format!("    <DataFolder>{}</DataFolder>\n", xml_escape(&data_folder)));
    xml.push_str(&format!("    <SourceFile>{}</SourceFile>\n", xml_escape(&nif_filename)));
    xml.push_str(&format!("    <OutputPath>{}</OutputPath>\n", xml_escape(&output_path.replace('/', "\\"))));
    xml.push_str(&format!(
        "    <OutputFile GenWeights=\"false\" PreventMorphFile=\"false\">{}</OutputFile>\n",
        xml_escape(&output_file)
    ));
    for shape in &selected {
        xml.push_str(&format!(
            "    <Shape target=\"{}\">{}</Shape>\n",
            xml_escape(&shape.dest_target),
            xml_escape(&shape.dest_shape_name)
        ));
    }
    for slider in &sliders {
        let mut attrs = format!(
            "name=\"{}\" invert=\"{}\" default=\"{}\"",
            xml_escape(&slider.name),
            slider.invert,
            slider.default_value
        );
        if slider.hidden {
            attrs.push_str(" hidden=\"true\"");
        }
        if slider.zap {
            attrs.push_str(" zap=\"true\"");
        }
        if slider.clamp {
            attrs.push_str(" clamp=\"true\"");
        }
        if slider.uv {
            attrs.push_str(" uv=\"true\"");
        }
        if !slider.zaptoggles.is_empty() {
            attrs.push_str(&format!(
                " zaptoggles=\"{}\"",
                xml_escape(&format!("{};", slider.zaptoggles.join(";")))
            ));
        }
        xml.push_str(&format!("    <Slider {attrs}>\n"));
        for data_ref in &slider.data {
            xml.push_str(&format!(
                "      <Data name=\"{}\" target=\"{}\" local=\"true\">{}</Data>\n",
                xml_escape(&data_ref.name),
                xml_escape(&data_ref.target),
                xml_escape(data_ref.data_file.as_deref().map(|f| format!("{f}\\{}", data_ref.data_name)).unwrap_or_else(|| data_ref.raw.clone()).as_str())
            ));
        }
        xml.push_str("    </Slider>\n");
    }
    xml.push_str("  </SliderSet>\n</SliderSetInfo>\n");
    std::fs::write(&osp_path, xml)?;

    // Copy slider presets from the first source (optional convenience).
    if let Some(first_dir) = &first_source_dir {
        let presets = load_presets(first_dir);
        if !presets.is_empty() {
            let dest_presets = out_dir.join("SliderPresets");
            std::fs::create_dir_all(&dest_presets)?;
            if let Ok(entries) = std::fs::read_dir(first_dir.join("SliderPresets")) {
                for entry in entries.flatten() {
                    let path = entry.path();
                    if path.is_file()
                        && path
                            .extension()
                            .and_then(|e| e.to_str())
                            .is_some_and(|e| e.eq_ignore_ascii_case("xml"))
                        && let Some(file_name) = path.file_name()
                    {
                        let _ = std::fs::copy(&path, dest_presets.join(file_name));
                    }
                }
            }
        }
    }

    Ok(MashupReport {
        name: name.to_owned(),
        project_dir: out_dir.display().to_string(),
        osp_path: osp_path.display().to_string(),
        nif_path: nif_path.display().to_string(),
        shapes: shape_reports,
        sliders: sliders.len(),
        osd_files_copied: copied_files.len(),
        output_path,
        output_file,
        excluded_body_shapes,
        warnings,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn escapes_xml_and_sanitizes_names() {
        assert_eq!(xml_escape("A & B <x> \"q\" 's'"), "A &amp; B &lt;x&gt; &quot;q&quot; &apos;s&apos;");
        assert_eq!(safe_file_name("My Mod: v1.2!"), "My_Mod__v1.2");
    }

    #[test]
    fn detects_body_sets_but_not_outfits() {
        let mut set = SliderSet {
            name: "CBBE Body".to_owned(),
            data_folder: "CBBE".to_owned(),
            source_file: "CBBEBody.nif".to_owned(),
            output_path: "Meshes/Actors/Character/CharacterAssets".to_owned(),
            output_file: "FemaleBody".to_owned(),
            gen_weights: false,
            prevent_morph_file: false,
            shapes: Vec::new(),
            sliders: Vec::new(),
        };
        assert!(is_body_slider_set(&set));
        set.name = "CBBE Automatron - Mechanist".to_owned();
        set.output_file = "MechanistBody".to_owned();
        assert!(!is_body_slider_set(&set));
    }
}
