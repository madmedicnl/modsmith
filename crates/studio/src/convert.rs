use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::StudioError;
use crate::morph::{self, MorphSession};
use crate::slider::{Slider, SliderSet};

/// One source slider carried over to a target slider in the conversion plan.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ConvertedSlider {
    pub source: String,
    pub target: String,
    /// `alias`, `exact` or `normalized`.
    pub matched_by: String,
    pub invert_adjusted: bool,
    pub source_value: f32,
    pub target_value: f32,
    pub source_default: f32,
    pub target_default: f32,
    pub changed: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_small: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_small: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_default_small: Option<f32>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TargetDefault {
    pub slider: String,
    pub value: f32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub small_value: Option<f32>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ConversionPlan {
    pub source_set: String,
    pub target_set: String,
    pub source_sliders: usize,
    pub target_sliders: usize,
    pub mapped: Vec<ConvertedSlider>,
    pub mapped_count: usize,
    pub unmapped_source: Vec<String>,
    pub target_defaults: Vec<TargetDefault>,
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ConversionBuildReport {
    /// Full paths of every written file.
    pub written_files: Vec<String>,
    /// Files relative to the Data root (for store mod packaging); empty for a standalone NIF export.
    pub data_files: Vec<String>,
    pub tri_file: Option<String>,
    pub big_nif: String,
    pub small_nif: Option<String>,
    pub sliders_applied: usize,
    pub shapes: usize,
    pub warnings: Vec<String>,
}

impl ConversionPlan {
    pub fn describe(&self) -> String {
        let target_defaults = self.target_defaults.len();
        let source_skipped = self.unmapped_source.len();
        format!(
            "'{}' -> '{}': {}/{} slider(s) mapped ({} target default(s), {} source slider(s) skipped, {} warning(s))",
            self.source_set,
            self.target_set,
            self.mapped_count,
            self.source_sliders,
            target_defaults,
            source_skipped,
            self.warnings.len()
        )
    }
}

fn lookup(map: &BTreeMap<String, f32>, name: &str) -> Option<f32> {
    map.iter()
        .find(|(key, _)| key.eq_ignore_ascii_case(name))
        .map(|(_, value)| *value)
}

fn normalized_key(name: &str) -> String {
    name.chars()
        .filter(|ch| ch.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}

fn slider_default(slider: &Slider) -> f32 {
    slider.default_value
}

fn slider_small_default(slider: &Slider, gen_weights: bool) -> Option<f32> {
    if gen_weights {
        Some(slider.small_value.unwrap_or(slider.default_value))
    } else {
        None
    }
}

/// Parse one `--map Source=Target` pair.
pub fn parse_alias(raw: &str) -> Result<(String, String), StudioError> {
    let Some((source, target)) = raw.split_once('=') else {
        return Err(StudioError::Invalid(format!(
            "invalid slider map '{raw}' (expected Source=Target)"
        )));
    };
    let source = source.trim();
    let target = target.trim();
    if source.is_empty() || target.is_empty() {
        return Err(StudioError::Invalid(format!(
            "invalid slider map '{raw}' (expected Source=Target)"
        )));
    }
    Ok((source.to_owned(), target.to_owned()))
}

pub fn parse_aliases(raw: &[String]) -> Result<Vec<(String, String)>, StudioError> {
    raw.iter().map(|value| parse_alias(value)).collect()
}

fn compatibility_warnings(source: &SliderSet, target: &SliderSet) -> Vec<String> {
    let mut warnings = Vec::new();
    let target_lower = target.name.to_ascii_lowercase();
    let source_lower = source.name.to_ascii_lowercase();
    if target_lower != source_lower
        && (target_lower.contains("fusion girl")
            || target_lower.contains("atomic girl")
            || target_lower.contains("atomic beauty"))
    {
        warnings.push(format!(
            "target '{}' looks like Fusion Girl/Atomic Girl; those bodies use a different topology and automatic conversion is not supported - prefer a CBBE-derived set such as CBBE Body Physics or 3BBB",
            target.name
        ));
    }
    if target.gen_weights && !source.gen_weights {
        warnings.push(format!(
            "target '{}' has GenWeights but source '{}' has no small-weight values; target small (_0) values keep target defaults",
            target.name, source.name
        ));
    }
    if source.gen_weights && !target.gen_weights {
        warnings.push(format!(
            "source '{}' has GenWeights small values, but target '{}' has no GenWeights; small values were ignored",
            source.name, target.name
        ));
    }
    warnings
}

/// Plan a slider-value conversion from a source set to a target set.
///
/// Matching order: explicit `Source=Target` aliases, exact case-insensitive
/// names, then a conservative normalized-name match (case/punctuation ignored,
/// only when the normalized key is unique on both sides). Inverted sliders are
/// converted with `100 - value` when the source and target invert flags differ.
pub fn plan_conversion(
    source: &SliderSet,
    source_big: &BTreeMap<String, f32>,
    source_small: &BTreeMap<String, f32>,
    target: &SliderSet,
    aliases: &[(String, String)],
) -> Result<ConversionPlan, StudioError> {
    let mut warnings = compatibility_warnings(source, target);
    let mut source_used = vec![false; source.sliders.len()];
    let mut target_used = vec![false; target.sliders.len()];
    let mut pairs: Vec<(usize, usize, String)> = Vec::new();

    let find_source = |name: &str| {
        source
            .sliders
            .iter()
            .position(|slider| slider.name.eq_ignore_ascii_case(name))
            .or_else(|| {
                let key = normalized_key(name);
                let matches: Vec<usize> = source
                    .sliders
                    .iter()
                    .enumerate()
                    .filter(|(_, slider)| normalized_key(&slider.name) == key)
                    .map(|(index, _)| index)
                    .collect();
                if matches.len() == 1 {
                    matches.first().copied()
                } else {
                    None
                }
            })
    };
    let find_target = |name: &str| {
        target
            .sliders
            .iter()
            .position(|slider| slider.name.eq_ignore_ascii_case(name))
            .or_else(|| {
                let key = normalized_key(name);
                let matches: Vec<usize> = target
                    .sliders
                    .iter()
                    .enumerate()
                    .filter(|(_, slider)| normalized_key(&slider.name) == key)
                    .map(|(index, _)| index)
                    .collect();
                if matches.len() == 1 {
                    matches.first().copied()
                } else {
                    None
                }
            })
    };

    for (alias_source, alias_target) in aliases {
        let Some(source_index) = find_source(alias_source) else {
            warnings.push(format!(
                "slider map '{} -> {}': source slider '{}' not found in '{}'",
                alias_source, alias_target, alias_source, source.name
            ));
            continue;
        };
        let Some(target_index) = find_target(alias_target) else {
            warnings.push(format!(
                "slider map '{} -> {}': target slider '{}' not found in '{}'",
                alias_source, alias_target, alias_target, target.name
            ));
            continue;
        };
        if source_used[source_index] {
            warnings.push(format!(
                "slider map '{} -> {}' ignored: source slider '{}' is already mapped",
                alias_source, alias_target, source.sliders[source_index].name
            ));
            continue;
        }
        if target_used[target_index] {
            warnings.push(format!(
                "slider map '{} -> {}' ignored: target slider '{}' is already mapped",
                alias_source, alias_target, target.sliders[target_index].name
            ));
            continue;
        }
        source_used[source_index] = true;
        target_used[target_index] = true;
        pairs.push((source_index, target_index, "alias".to_owned()));
    }

    // Exact case-insensitive name matches.
    for (source_index, source_slider) in source.sliders.iter().enumerate() {
        if source_used[source_index] {
            continue;
        }
        if let Some(target_index) =
            target
                .sliders
                .iter()
                .enumerate()
                .find_map(|(index, candidate)| {
                    (!target_used[index]
                        && candidate.name.eq_ignore_ascii_case(&source_slider.name))
                        .then_some(index)
                })
        {
            source_used[source_index] = true;
            target_used[target_index] = true;
            pairs.push((source_index, target_index, "exact".to_owned()));
        }
    }

    // Conservative normalized fallback for punctuation/case differences.
    let mut source_buckets: HashMap<String, Vec<usize>> = HashMap::new();
    let mut target_buckets: HashMap<String, Vec<usize>> = HashMap::new();
    for (index, slider) in source.sliders.iter().enumerate() {
        if !source_used[index] {
            source_buckets
                .entry(normalized_key(&slider.name))
                .or_default()
                .push(index);
        }
    }
    for (index, slider) in target.sliders.iter().enumerate() {
        if !target_used[index] {
            target_buckets
                .entry(normalized_key(&slider.name))
                .or_default()
                .push(index);
        }
    }
    for (key, source_matches) in &source_buckets {
        if source_matches.len() != 1 {
            continue;
        }
        let Some(target_matches) = target_buckets.get(key) else {
            continue;
        };
        if target_matches.len() != 1 {
            continue;
        }
        let source_index = source_matches[0];
        let target_index = target_matches[0];
        if source_used[source_index] || target_used[target_index] {
            continue;
        }
        source_used[source_index] = true;
        target_used[target_index] = true;
        pairs.push((source_index, target_index, "normalized".to_owned()));
    }

    if pairs.is_empty() {
        return Err(StudioError::Invalid(format!(
            "no matching sliders between source '{}' and target '{}'; supply --map Source=Target or check that this target is CBBE-derived",
            source.name, target.name
        )));
    }
    pairs.sort_by_key(|(source_index, _, _)| *source_index);

    let mut mapped = Vec::with_capacity(pairs.len());
    for (source_index, target_index, matched_by) in pairs {
        let source_slider = &source.sliders[source_index];
        let target_slider = &target.sliders[target_index];
        let source_default = slider_default(source_slider);
        let source_value = lookup(source_big, &source_slider.name).unwrap_or(source_default);
        let source_small = if source.gen_weights {
            let small_default = slider_small_default(source_slider, true).unwrap_or(source_default);
            Some(lookup(source_small, &source_slider.name).unwrap_or(small_default))
        } else {
            None
        };
        let target_default = slider_default(target_slider);
        let target_default_small = slider_small_default(target_slider, target.gen_weights);
        let invert_adjusted = source_slider.invert != target_slider.invert;
        let convert_value = |value: f32| {
            if invert_adjusted {
                100.0 - value
            } else {
                value
            }
        };
        let target_value = convert_value(source_value);
        let target_small = if target.gen_weights {
            source_small
                .map(convert_value)
                .or(target_default_small)
        } else {
            None
        };
        let changed = (target_value - target_default).abs() > 1e-4
            || target_small
                .zip(target_default_small)
                .is_some_and(|(value, default)| (value - default).abs() > 1e-4);
        mapped.push(ConvertedSlider {
            source: source_slider.name.clone(),
            target: target_slider.name.clone(),
            matched_by,
            invert_adjusted,
            source_value,
            target_value,
            source_default,
            target_default,
            changed,
            source_small,
            target_small,
            target_default_small,
        });
    }

    let unmapped_source: Vec<String> = source
        .sliders
        .iter()
        .enumerate()
        .filter(|(index, _)| !source_used[*index])
        .map(|(_, slider)| slider.name.clone())
        .collect();
    let meaningful_skipped: Vec<String> = source
        .sliders
        .iter()
        .enumerate()
        .filter(|(index, _)| !source_used[*index])
        .filter_map(|(_, slider)| {
            let big_default = slider.default_value;
            let big = lookup(source_big, &slider.name).unwrap_or(big_default);
            let non_default_big = (big - big_default).abs() > 1e-4;
            let non_default_small = if source.gen_weights {
                let small_default = slider.small_value.unwrap_or(big_default);
                let small = lookup(source_small, &slider.name).unwrap_or(small_default);
                (small - small_default).abs() > 1e-4
            } else {
                false
            };
            (non_default_big || non_default_small).then(|| slider.name.clone())
        })
        .collect();
    if !meaningful_skipped.is_empty() {
        warnings.push(format!(
            "{} source slider(s) with non-default values have no target equivalent and were skipped: {}",
            meaningful_skipped.len(),
            meaningful_skipped.join(", ")
        ));
    }

    let target_defaults: Vec<TargetDefault> = target
        .sliders
        .iter()
        .enumerate()
        .filter(|(index, _)| !target_used[*index])
        .map(|(_, slider)| TargetDefault {
            slider: slider.name.clone(),
            value: slider.default_value,
            small_value: slider_small_default(slider, target.gen_weights),
        })
        .collect();
    if !target_defaults.is_empty() {
        let names: Vec<&str> = target_defaults
            .iter()
            .map(|item| item.slider.as_str())
            .collect();
        warnings.push(format!(
            "{} target slider(s) not present in the source keep their defaults: {}",
            target_defaults.len(),
            names.join(", ")
        ));
    }
    if mapped.len() * 2 < source.sliders.len().max(1) {
        warnings.push(format!(
            "low slider overlap: only {}/{} source sliders mapped to '{}'",
            mapped.len(),
            source.sliders.len(),
            target.name
        ));
    }
    if target.name.eq_ignore_ascii_case(&source.name) {
        warnings.push(format!(
            "source and target are the same set '{}'; values were still copied",
            target.name
        ));
    }
    let source_set = source.name.clone();
    let target_set = target.name.clone();
    let source_sliders = source.sliders.len();
    let target_sliders = target.sliders.len();
    let mapped_count = mapped.len();
    Ok(ConversionPlan {
        source_set,
        target_set,
        source_sliders,
        target_sliders,
        mapped,
        mapped_count,
        unmapped_source,
        target_defaults,
        warnings,
    })
}

struct BuiltConversion {
    big_meshes: Vec<crate::nif::Mesh>,
    small_meshes: Option<Vec<crate::nif::Mesh>>,
    zaps_big: BTreeMap<String, Vec<u16>>,
    zaps_small: BTreeMap<String, Vec<u16>>,
    session: MorphSession,
}

fn apply_plan_and_build(
    target_dir: &Path,
    target_set: &SliderSet,
    plan: &ConversionPlan,
) -> Result<BuiltConversion, StudioError> {
    let mut session = MorphSession::load(target_dir, target_set)?;
    session.reset_defaults();
    let mut applied = HashSet::new();
    for mapping in &plan.mapped {
        let Some(index) = target_set
            .sliders
            .iter()
            .position(|slider| slider.name.eq_ignore_ascii_case(&mapping.target))
        else {
            continue;
        };
        session.set_value(index, mapping.target_value);
        if target_set.gen_weights
            && let Some(small) = mapping.target_small
        {
            session.set_small_value(index, small);
        }
        applied.insert(index);
    }
    let zaps_big = session.zapped_indices(false);
    let big_meshes = session.morphed_meshes();
    let (small_meshes, zaps_small) = if target_set.gen_weights {
        (
            Some(session.morphed_meshes_small()),
            session.zapped_indices(true),
        )
    } else {
        (None, BTreeMap::new())
    };
    Ok(BuiltConversion {
        big_meshes,
        small_meshes,
        zaps_big,
        zaps_small,
        session,
    })
}

fn conversion_build_warnings(
    plan: &ConversionPlan,
    target_set: &SliderSet,
    session: &MorphSession,
    big_meshes: &[crate::nif::Mesh],
) -> Vec<String> {
    let mut warnings = plan.warnings.clone();
    let report = session.report(big_meshes);
    warnings.extend(report.warnings.clone());
    for shape in &report.shapes {
        if shape.missing_data.is_empty() {
            continue;
        }
        let examples: Vec<&str> = shape
            .missing_data
            .iter()
            .take(3)
            .map(String::as_str)
            .collect();
        warnings.push(format!(
            "target '{}' shape '{}' is missing {} OSD slider data entr{} ({}); affected sliders keep their base geometry",
            target_set.name,
            shape.shape,
            shape.missing_data.len(),
            if shape.missing_data.len() == 1 { "y" } else { "ies" },
            examples.join("; ")
        ));
    }
    warnings.sort();
    warnings.dedup();
    warnings
}

fn tri_data_relative_path(output_path: &str, output_file: &str) -> String {
    let base = output_file
        .trim_end_matches(".nif")
        .trim_end_matches(".NIF");
    let normalized = output_path.trim_matches('/').replace('\\', "/");
    let lower = normalized.to_ascii_lowercase();
    let rel_dir = if let Some(rest) = lower.strip_prefix("meshes/") {
        normalized[normalized.len() - rest.len()..].to_owned()
    } else if lower == "meshes" {
        String::new()
    } else {
        normalized
    };
    let rel = if rel_dir.is_empty() {
        format!("{base}.tri")
    } else {
        format!("{rel_dir}/{base}.tri")
    };
    rel.replace('/', "\\")
}

fn small_sibling_path(big: &Path) -> PathBuf {
    let stem = big
        .file_stem()
        .and_then(|name| name.to_str())
        .unwrap_or("output");
    let small_stem = if let Some(prefix) = stem.strip_suffix("_1") {
        format!("{prefix}_0")
    } else {
        format!("{stem}_0")
    };
    let name = format!("{small_stem}.nif");
    match big.parent() {
        Some(parent) if !parent.as_os_str().is_empty() => parent.join(name),
        _ => PathBuf::from(name),
    }
}

fn standalone_tri_path(out: &Path) -> PathBuf {
    let stem = out
        .file_stem()
        .and_then(|name| name.to_str())
        .unwrap_or("output");
    if let Some(base) = stem.strip_suffix("_1") {
        let name = format!("{base}.tri");
        match out.parent() {
            Some(parent) if !parent.as_os_str().is_empty() => parent.join(name),
            _ => PathBuf::from(name),
        }
    } else {
        out.with_extension("tri")
    }
}

/// Build the converted body into an explicit output NIF path (with `_0`
/// sibling when the target uses GenWeights, plus a `.tri` file).
pub fn write_converted_nif(
    target_dir: &Path,
    target_set: &SliderSet,
    plan: &ConversionPlan,
    out: &Path,
) -> Result<ConversionBuildReport, StudioError> {
    let built = apply_plan_and_build(target_dir, target_set, plan)?;
    let mut warnings =
        conversion_build_warnings(plan, target_set, &built.session, &built.big_meshes);
    let tri_meta = if target_set.prevent_morph_file {
        None
    } else {
        Some(tri_data_relative_path(
            &target_set.output_path,
            &target_set.output_file,
        ))
    };
    if let Some(parent) = out.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent)?;
    }
    morph::write_morphed_nif(
        target_dir,
        target_set,
        &built.big_meshes,
        out,
        tri_meta.as_deref(),
        &built.zaps_big,
    )?;
    let mut written = vec![out.display().to_string()];
    let mut small_nif = None;
    if target_set.gen_weights {
        let small_path = small_sibling_path(out);
        let meshes = built.small_meshes.as_ref().ok_or_else(|| {
            StudioError::Invalid("GenWeights target has no small-weight mesh".to_owned())
        })?;
        morph::write_morphed_nif(
            target_dir,
            target_set,
            meshes,
            &small_path,
            tri_meta.as_deref(),
            &built.zaps_small,
        )?;
        written.push(small_path.display().to_string());
        small_nif = Some(small_path.display().to_string());
    }
    let mut tri_file = None;
    if !target_set.prevent_morph_file {
        let tri_path = standalone_tri_path(out);
        built
            .session
            .tri_file_with_zaps(&built.zaps_big)
            .write(&tri_path)?;
        written.push(tri_path.display().to_string());
        tri_file = Some(tri_path.display().to_string());
    } else {
        warnings.push(format!(
            "target '{}' has PreventMorphFile set; no .tri file was written",
            target_set.name
        ));
    }
    let shapes = built
        .session
        .set()
        .shapes
        .iter()
        .filter(|shape| {
            built
                .big_meshes
                .iter()
                .any(|mesh| mesh.name.eq_ignore_ascii_case(&shape.name) || mesh.name.eq_ignore_ascii_case(&shape.target))
        })
        .count();
    Ok(ConversionBuildReport {
        written_files: written,
        data_files: Vec::new(),
        tri_file,
        big_nif: out.display().to_string(),
        small_nif,
        sliders_applied: plan.mapped_count,
        shapes,
        warnings,
    })
}

fn safe_output_dir(raw: &str) -> Result<String, StudioError> {
    let normalized = raw.trim().replace('\\', "/");
    let trimmed = normalized.trim_matches('/').to_owned();
    if trimmed.split('/').any(|part| part == "..") {
        return Err(StudioError::Invalid(format!(
            "invalid OutputPath '{raw}' (must stay inside Data)"
        )));
    }
    Ok(trimmed)
}

/// Build the converted body with BodySlide Data layout under `data_root`
/// (`<OutputPath>/<OutputFile>`, `_0` sibling, `.tri`). Returns Data-relative
/// file paths in `data_files` so callers can zip them as `Data/<path>`.
pub fn write_converted_data_files(
    target_dir: &Path,
    target_set: &SliderSet,
    plan: &ConversionPlan,
    data_root: &Path,
) -> Result<ConversionBuildReport, StudioError> {
    let built = apply_plan_and_build(target_dir, target_set, plan)?;
    let mut warnings =
        conversion_build_warnings(plan, target_set, &built.session, &built.big_meshes);
    let output_path = safe_output_dir(&target_set.output_path)?;
    let output_dir = if output_path.is_empty() {
        data_root.to_path_buf()
    } else {
        data_root.join(&output_path)
    };
    std::fs::create_dir_all(&output_dir)?;
    let big_name = morph::output_nif_name_variant(target_set, false);
    let small_name = if target_set.gen_weights {
        Some(morph::output_nif_name_variant(target_set, true))
    } else {
        None
    };
    let tri_meta = if target_set.prevent_morph_file {
        None
    } else {
        Some(tri_data_relative_path(
            &target_set.output_path,
            &target_set.output_file,
        ))
    };
    let big_dest = output_dir.join(&big_name);
    morph::write_morphed_nif(
        target_dir,
        target_set,
        &built.big_meshes,
        &big_dest,
        tri_meta.as_deref(),
        &built.zaps_big,
    )?;
    let rel_join = |name: &str| -> String {
        if output_path.is_empty() {
            name.to_owned()
        } else {
            format!("{output_path}/{name}")
        }
    };
    let mut data_files = vec![rel_join(&big_name)];
    let mut written = vec![big_dest.display().to_string()];
    let mut small_nif = None;
    if let Some(small_name) = &small_name {
        let meshes = built.small_meshes.as_ref().ok_or_else(|| {
            StudioError::Invalid("GenWeights target has no small-weight mesh".to_owned())
        })?;
        let small_dest = output_dir.join(small_name);
        morph::write_morphed_nif(
            target_dir,
            target_set,
            meshes,
            &small_dest,
            tri_meta.as_deref(),
            &built.zaps_small,
        )?;
        data_files.push(rel_join(small_name));
        written.push(small_dest.display().to_string());
        small_nif = Some(small_dest.display().to_string());
    }
    let mut tri_file = None;
    if !target_set.prevent_morph_file {
        let tri_name = format!(
            "{}.tri",
            target_set
                .output_file
                .trim_end_matches(".nif")
                .trim_end_matches(".NIF")
        );
        let tri_dest = output_dir.join(&tri_name);
        built
            .session
            .tri_file_with_zaps(&built.zaps_big)
            .write(&tri_dest)?;
        data_files.push(rel_join(&tri_name));
        written.push(tri_dest.display().to_string());
        tri_file = Some(tri_dest.display().to_string());
    } else {
        warnings.push(format!(
            "target '{}' has PreventMorphFile set; no .tri file was written",
            target_set.name
        ));
    }
    let shapes = built
        .session
        .set()
        .shapes
        .iter()
        .filter(|shape| {
            built
                .big_meshes
                .iter()
                .any(|mesh| mesh.name.eq_ignore_ascii_case(&shape.name) || mesh.name.eq_ignore_ascii_case(&shape.target))
        })
        .count();
    Ok(ConversionBuildReport {
        written_files: written,
        data_files,
        tri_file,
        big_nif: big_dest.display().to_string(),
        small_nif,
        sliders_applied: plan.mapped_count,
        shapes,
        warnings,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::slider::{ShapeAttribute, SliderDataRef};

    fn slider(name: &str, invert: bool, default_value: f32) -> Slider {
        Slider {
            name: name.to_owned(),
            invert,
            hidden: false,
            zap: false,
            clamp: false,
            uv: false,
            default_value,
            data: vec![SliderDataRef {
                name: name.to_owned(),
                target: "Body".to_owned(),
                local: false,
                data_file: None,
                data_name: name.to_owned(),
                raw: String::new(),
            }],
            big_value: Some(default_value),
            small_value: Some(default_value),
            zaptoggles: Vec::new(),
        }
    }

    fn set(name: &str, sliders: Vec<Slider>, gen_weights: bool) -> SliderSet {
        SliderSet {
            name: name.to_owned(),
            data_folder: "Test".to_owned(),
            source_file: "body.nif".to_owned(),
            output_path: "Meshes/Test".to_owned(),
            output_file: "Body".to_owned(),
            gen_weights,
            prevent_morph_file: false,
            shapes: vec![ShapeAttribute {
                name: "Body".to_owned(),
                target: "Body".to_owned(),
                data_folder: None,
            }],
            sliders,
        }
    }

    #[test]
    fn exact_mapping_handles_invert_and_values() {
        let source = set(
            "CBBE Body",
            vec![slider("Breasts", false, 0.0), slider("Butt", true, 50.0)],
            true,
        );
        let target = set(
            "CBBE Body Physics",
            vec![slider("Breasts", false, 0.0), slider("Butt", false, 50.0)],
            true,
        );
        let mut big = BTreeMap::new();
        big.insert("Breasts".to_owned(), 40.0);
        big.insert("Butt".to_owned(), 20.0);
        let mut small = BTreeMap::new();
        small.insert("Breasts".to_owned(), 30.0);
        small.insert("Butt".to_owned(), 70.0);
        let plan = plan_conversion(&source, &big, &small, &target, &[]).unwrap();
        assert_eq!(plan.mapped_count, 2);
        assert!(plan.warnings.is_empty(), "{:?}", plan.warnings);
        let breasts = plan.mapped.iter().find(|m| m.target == "Breasts").unwrap();
        assert_eq!(breasts.target_value, 40.0);
        assert_eq!(breasts.target_small, Some(30.0));
        assert!(!breasts.invert_adjusted);
        let butt = plan.mapped.iter().find(|m| m.target == "Butt").unwrap();
        assert!(butt.invert_adjusted);
        assert_eq!(butt.target_value, 80.0);
        assert_eq!(butt.target_small, Some(30.0));
    }

    #[test]
    fn aliases_normalized_matches_and_warnings() {
        let source = set(
            "CBBE Body",
            vec![
                slider("Breasts", false, 0.0),
                slider("Butt", false, 0.0),
                slider("Extra Source", false, 0.0),
            ],
            false,
        );
        let target = set(
            "3BBB",
            vec![
                slider("BreastsBig", false, 0.0),
                slider("Butt", false, 0.0),
                slider("3BBB Extra", false, 0.0),
            ],
            false,
        );
        let mut big = BTreeMap::new();
        big.insert("Breasts".to_owned(), 55.0);
        big.insert("Butt".to_owned(), 20.0);
        big.insert("Extra Source".to_owned(), 90.0);
        let plan = plan_conversion(
            &source,
            &big,
            &BTreeMap::new(),
            &target,
            &[("Breasts".to_owned(), "BreastsBig".to_owned())],
        )
        .unwrap();
        assert_eq!(plan.mapped_count, 2);
        let breasts = plan.mapped.iter().find(|m| m.source == "Breasts").unwrap();
        assert_eq!(breasts.matched_by, "alias");
        assert_eq!(breasts.target_value, 55.0);
        assert_eq!(plan.unmapped_source, vec!["Extra Source"]);
        assert_eq!(plan.target_defaults.len(), 1);
        assert_eq!(plan.target_defaults[0].slider, "3BBB Extra");
        let warnings = plan.warnings.join("\n");
        assert!(warnings.contains("Extra Source"));
        assert!(warnings.contains("3BBB Extra"));
        assert!(plan.mapped.iter().all(|m| m.target != "3BBB Extra"));
    }

    #[test]
    fn unsupported_target_and_empty_overlap_are_reported() {
        let source = set("CBBE Body", vec![slider("Breasts", false, 0.0)], false);
        let target = set("Fusion Girl Body", vec![slider("FG Torso", false, 0.0)], false);
        let error = plan_conversion(
            &source,
            &BTreeMap::new(),
            &BTreeMap::new(),
            &target,
            &[],
        )
        .unwrap_err();
        assert!(error.to_string().contains("no matching sliders"));

        let target = set(
            "Fusion Girl Body",
            vec![slider("Breasts", false, 0.0)],
            false,
        );
        let plan = plan_conversion(
            &source,
            &BTreeMap::new(),
            &BTreeMap::new(),
            &target,
            &[],
        )
        .unwrap();
        assert!(plan.warnings.join("\n").contains("Fusion Girl/Atomic Girl"));
    }

    #[test]
    fn alias_parser_rejects_bad_pairs() {
        assert!(parse_alias("MissingEquals").is_err());
        assert!(parse_alias("=Target").is_err());
        assert_eq!(
            parse_alias("A=B").unwrap(),
            ("A".to_owned(), "B".to_owned())
        );
    }
}
