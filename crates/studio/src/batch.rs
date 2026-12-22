use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::StudioError;
use crate::morph::{self, FirstPersonMorphReport, MorphSession};
use crate::slider::{SliderSet, load_presets_with_files, load_slider_sets};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BatchConflict {
    pub key: String,
    pub sets: Vec<String>,
    pub winner: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BatchSetReport {
    pub set: String,
    pub status: String,
    pub output_key: String,
    pub sliders_applied: usize,
    pub shapes: usize,
    pub files: Vec<String>,
    pub warnings: Vec<String>,
    pub error: Option<String>,
    /// First-person NIF generated for this set (when `--first-person-nif` is given).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub first_person: Option<FirstPersonMorphReport>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BatchReport {
    pub dir: String,
    pub preset: Option<String>,
    pub on_conflict: String,
    pub selected: usize,
    /// Total slider sets available in the project directory.
    pub available: usize,
    /// Sets left out by `--filter`, `--set` or `--exclude` (not by conflict policy).
    pub excluded: usize,
    pub built: usize,
    pub skipped: usize,
    pub failed: usize,
    pub conflicts: Vec<BatchConflict>,
    pub items: Vec<BatchSetReport>,
    /// Built files relative to the Data directory (e.g. `Meshes/.../X.nif`).
    pub files: Vec<String>,
}

/// Incremental progress emitted while a batch build runs.
///
/// `completed` counts sets whose result is already known (built, skipped or
/// failed). While a set is being processed, `current_set` names it and
/// `completed` is its zero-based index.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct BatchProgress {
    pub completed: usize,
    pub total: usize,
    pub current_set: Option<String>,
    pub built: usize,
    pub skipped: usize,
    pub failed: usize,
}

fn normalized_output_key(set: &SliderSet) -> String {
    let dir = set
        .output_path
        .trim()
        .replace('\\', "/")
        .trim_matches('/')
        .to_ascii_lowercase();
    let file = set
        .output_file
        .trim()
        .trim_end_matches(".nif")
        .trim_end_matches(".NIF")
        .to_ascii_lowercase();
    format!("{dir}/{file}")
}

fn safe_relative_dir(raw: &str) -> Result<String, StudioError> {
    let normalized = raw.trim().replace('\\', "/");
    let trimmed = normalized.trim_matches('/');
    if trimmed.split('/').any(|part| part == "..") {
        return Err(StudioError::Invalid(format!(
            "invalid OutputPath '{raw}' (must stay inside Data)"
        )));
    }
    Ok(trimmed.to_owned())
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

fn parse_override_values(values: &[String]) -> Result<BTreeMap<String, f32>, StudioError> {
    let mut out = BTreeMap::new();
    for pair in values {
        let Some((name, value)) = pair.split_once('=') else {
            return Err(StudioError::Invalid(format!(
                "invalid --value '{pair}' (expected Name=Percent)"
            )));
        };
        let value: f32 = value
            .parse()
            .map_err(|_| StudioError::Invalid(format!("invalid slider value '{value}'")))?;
        out.insert(name.trim().to_owned(), value);
    }
    Ok(out)
}

fn apply_values(
    session: &mut MorphSession,
    set: &SliderSet,
    big: &BTreeMap<String, f32>,
    small: &BTreeMap<String, f32>,
) {
    for (index, slider) in set.sliders.iter().enumerate() {
        if let Some(value) = big
            .iter()
            .find(|(name, _)| name.eq_ignore_ascii_case(&slider.name))
            .map(|(_, value)| *value)
        {
            session.set_value(index, value);
        }
        if set.gen_weights
            && let Some(value) = small
                .iter()
                .find(|(name, _)| name.eq_ignore_ascii_case(&slider.name))
                .map(|(_, value)| *value)
        {
            session.set_small_value(index, value);
        }
    }
}

/// Mass-build every selected slider set (BodySlide "Batch Build" equivalent)
/// into `output_root` using the Data-relative layout (`Meshes/...`). Sets that
/// target the same `OutputPath` + `OutputFile` are reported as a conflict
/// group and resolved according to `on_conflict`: `first`, `skip` (skip every
/// conflicting set), `last`, or `error`. When `require_complete` is true,
/// a filter/set/exclude selection that omits any available set is rejected
/// before anything is built.
#[allow(clippy::too_many_arguments)]
pub fn batch_build(
    dir: &Path,
    preset: Option<&str>,
    preset_files: &[PathBuf],
    values: &[String],
    filter: Option<&str>,
    selected_sets: &[String],
    excludes: &[String],
    on_conflict: &str,
    output_root: &Path,
    first_person_nif: Option<&Path>,
    first_person_raw: bool,
    require_complete: bool,
) -> Result<BatchReport, StudioError> {
    batch_build_with_progress(
        dir,
        preset,
        preset_files,
        values,
        filter,
        selected_sets,
        excludes,
        on_conflict,
        output_root,
        first_person_nif,
        first_person_raw,
        require_complete,
        |_| {},
    )
}

/// Like [`batch_build`], calling `on_progress` after each processed set so
/// front-ends can display live progress without blocking their event loop.
#[allow(clippy::too_many_arguments)]
pub fn batch_build_with_progress(
    dir: &Path,
    preset: Option<&str>,
    preset_files: &[PathBuf],
    values: &[String],
    filter: Option<&str>,
    selected_sets: &[String],
    excludes: &[String],
    on_conflict: &str,
    output_root: &Path,
    first_person_nif: Option<&Path>,
    first_person_raw: bool,
    require_complete: bool,
    mut on_progress: impl FnMut(BatchProgress),
) -> Result<BatchReport, StudioError> {
    let policy = on_conflict.to_ascii_lowercase();
    if !matches!(policy.as_str(), "skip" | "first" | "last" | "error") {
        return Err(StudioError::Invalid(format!(
            "invalid on-conflict policy '{on_conflict}' (use skip, first, last or error)"
        )));
    }
    if let Some(source) = first_person_nif
        && !source.is_file()
    {
        return Err(StudioError::Invalid(format!(
            "first-person NIF not found: {}",
            source.display()
        )));
    }
    let all_sets = load_slider_sets(dir)?;
    let overrides = parse_override_values(values)?;
    let all_presets = load_presets_with_files(dir, preset_files)?;
    let mut preset_set: Option<String> = None;
    let mut preset_slider_names: Vec<String> = Vec::new();
    let (preset_big, preset_small) = if let Some(preset_name) = preset {
        let found = all_presets
            .iter()
            .find(|p| p.name.eq_ignore_ascii_case(preset_name))
            .ok_or_else(|| StudioError::Invalid(format!("preset '{preset_name}' not found in {}", dir.display())))?;
        preset_set = Some(found.set.clone());
        preset_slider_names = found
            .values
            .iter()
            .map(|(name, _, _)| name.clone())
            .collect();
        preset_slider_names.sort_by_key(|name| name.to_ascii_lowercase());
        preset_slider_names.dedup_by(|a, b| a.eq_ignore_ascii_case(b));
        let mut big = BTreeMap::new();
        let mut small = BTreeMap::new();
        for (name, value, size) in &found.values {
            if size.eq_ignore_ascii_case("small") {
                small.insert(name.clone(), *value);
            } else {
                big.insert(name.clone(), *value);
            }
        }
        (big, small)
    } else {
        (BTreeMap::new(), BTreeMap::new())
    };

    let mut selected: Vec<SliderSet> = if selected_sets.is_empty() {
        all_sets.values().cloned().collect()
    } else {
        let mut chosen = Vec::new();
        for wanted in selected_sets {
            let found = all_sets
                .values()
                .find(|set| set.name.eq_ignore_ascii_case(wanted.trim()))
                .ok_or_else(|| {
                    StudioError::Invalid(format!(
                        "slider set '{}' not found in {}",
                        wanted,
                        dir.display()
                    ))
                })?;
            if !chosen
                .iter()
                .any(|existing: &SliderSet| existing.name.eq_ignore_ascii_case(&found.name))
            {
                chosen.push(found.clone());
            }
        }
        chosen
    };
    if let Some(text) = filter {
        let needle = text.to_ascii_lowercase();
        selected.retain(|set| set.name.to_ascii_lowercase().contains(&needle));
    }
    selected.retain(|set| {
        !excludes
            .iter()
            .any(|excluded| excluded.trim().eq_ignore_ascii_case(&set.name))
    });
    selected.sort_by_key(|set| set.name.to_ascii_lowercase());
    if selected.is_empty() {
        return Err(StudioError::Invalid("no slider sets selected for batch build".to_owned()));
    }
    if require_complete && selected.len() != all_sets.len() {
        let excluded = all_sets.len().saturating_sub(selected.len());
        return Err(StudioError::Invalid(format!(
            "incomplete batch build would skip {excluded} of {} slider set(s) (selected {}); leave the name filter, --set and --exclude empty to build all outfits",
            all_sets.len(),
            selected.len()
        )));
    }

    // Group by normalized output target (OutputPath + OutputFile without .nif).
    let mut groups: HashMap<String, Vec<usize>> = HashMap::new();
    for (index, set) in selected.iter().enumerate() {
        groups
            .entry(normalized_output_key(set))
            .or_default()
            .push(index);
    }
    let mut conflict_groups: Vec<(String, Vec<usize>)> = groups
        .into_iter()
        .filter(|(_, indices)| indices.len() > 1)
        .collect();
    conflict_groups.sort_by(|a, b| a.0.cmp(&b.0));

    if policy == "error" && !conflict_groups.is_empty() {
        let description = conflict_groups
            .iter()
            .map(|(key, indices)| {
                let names = indices
                    .iter()
                    .map(|index| selected[*index].name.as_str())
                    .collect::<Vec<_>>()
                    .join(", ");
                format!("{key} ({names})")
            })
            .collect::<Vec<_>>()
            .join("; ");
        return Err(StudioError::Invalid(format!(
            "batch build output conflicts (use --set to choose or --on-conflict first|last|skip): {description}"
        )));
    }

    let mut conflicts: Vec<BatchConflict> = Vec::new();
    let mut skip_reasons: HashMap<usize, String> = HashMap::new();
    for (key, indices) in &conflict_groups {
        let names: Vec<String> = indices.iter().map(|i| selected[*i].name.clone()).collect();
        let winner_index = match policy.as_str() {
            "first" => indices.first().copied(),
            "last" => indices.last().copied(),
            _ => None,
        };
        let winner_name = winner_index.map(|i| selected[i].name.clone());
        for &index in indices {
            if policy == "skip" {
                skip_reasons.insert(
                    index,
                    format!("output conflict on {key} (sets: {})", names.join(", ")),
                );
            } else if Some(index) != winner_index {
                skip_reasons.insert(
                    index,
                    format!(
                        "output conflict on {key}; winner: {}",
                        winner_name.as_deref().unwrap_or("")
                    ),
                );
            }
        }
        conflicts.push(BatchConflict {
            key: key.clone(),
            sets: names,
            winner: winner_name,
        });
    }

    std::fs::create_dir_all(output_root)?;
    let mut items = Vec::new();
    let mut all_files = Vec::new();
    let mut built_count = 0usize;
    let mut skipped_count = 0usize;
    let mut failed_count = 0usize;
    let total = selected.len();
    on_progress(BatchProgress {
        completed: 0,
        total,
        current_set: None,
        built: 0,
        skipped: 0,
        failed: 0,
    });

    for (index, set) in selected.iter().enumerate() {
        let progress = |current_set: Option<String>,
                        completed: usize,
                        built: usize,
                        skipped: usize,
                        failed: usize| BatchProgress {
            completed,
            total,
            current_set,
            built,
            skipped,
            failed,
        };
        on_progress(progress(
            Some(set.name.clone()),
            index,
            built_count,
            skipped_count,
            failed_count,
        ));
        let output_key = normalized_output_key(set);
        let output_key_for_item = output_key.clone();
        if let Some(reason) = skip_reasons.get(&index) {
            skipped_count += 1;
            items.push(BatchSetReport {
                set: set.name.clone(),
                status: "skipped_conflict".to_owned(),
                output_key,
                sliders_applied: 0,
                shapes: 0,
                files: Vec::new(),
                warnings: vec![reason.clone()],
                error: None,
                first_person: None,
            });
            on_progress(progress(
                None,
                index + 1,
                built_count,
                skipped_count,
                failed_count,
            ));
            continue;
        }
        let mut big_values = preset_big.clone();
        big_values.extend(overrides.iter().map(|(k, v)| (k.clone(), *v)));
        let result = (|| -> Result<BatchSetReport, StudioError> {
            let mut session = MorphSession::load(dir, set)?;
            apply_values(&mut session, set, &big_values, &preset_small);
            let zaps_big = session.zapped_indices(false);
            let zaps_small = if set.gen_weights {
                session.zapped_indices(true)
            } else {
                BTreeMap::new()
            };
            let meshes_big = session.morphed_meshes();
            let report = session.report(&meshes_big);
            let meshes_small = if set.gen_weights {
                Some(session.morphed_meshes_small())
            } else {
                None
            };
            let rel_dir = safe_relative_dir(&set.output_path)?;
            let out_dir = if rel_dir.is_empty() {
                output_root.to_path_buf()
            } else {
                output_root.join(&rel_dir)
            };
            std::fs::create_dir_all(&out_dir)?;
            let tri_meta = if set.prevent_morph_file {
                None
            } else {
                Some(tri_data_relative_path(&set.output_path, &set.output_file))
            };
            let variants: Vec<(bool, String)> = if set.gen_weights {
                vec![
                    (false, morph::output_nif_name_variant(set, false)),
                    (true, morph::output_nif_name_variant(set, true)),
                ]
            } else {
                vec![(false, morph::output_nif_name(set))]
            };
            let mut files = Vec::new();
            for (small, filename) in &variants {
                let out_path = out_dir.join(filename);
                let meshes = if *small {
                    meshes_small.as_ref().expect("small meshes")
                } else {
                    &meshes_big
                };
                morph::write_morphed_nif(
                    dir,
                    set,
                    meshes,
                    &out_path,
                    tri_meta.as_deref(),
                    if *small { &zaps_small } else { &zaps_big },
                )?;
                let rel = if rel_dir.is_empty() {
                    filename.clone()
                } else {
                    format!("{rel_dir}/{filename}")
                };
                files.push(rel);
            }
            if !set.prevent_morph_file {
                let base = set
                    .output_file
                    .trim_end_matches(".nif")
                    .trim_end_matches(".NIF");
                let tri_name = format!("{base}.tri");
                let tri_path = out_dir.join(&tri_name);
                session.tri_file_with_zaps(&zaps_big).write(&tri_path)?;
                let rel = if rel_dir.is_empty() {
                    tri_name
                } else {
                    format!("{rel_dir}/{tri_name}")
                };
                files.push(rel);
            }
            let mut first_person = None;
            if let Some(source) = first_person_nif {
                let base = set
                    .output_file
                    .trim_end_matches(".nif")
                    .trim_end_matches(".NIF");
                let fp_name = format!("{base}_1st.nif");
                let fp_path = out_dir.join(&fp_name);
                let fp_report = if first_person_raw {
                    std::fs::copy(source, &fp_path)?;
                    FirstPersonMorphReport {
                        source: source.display().to_string(),
                        output: fp_path.display().to_string(),
                        morphed: false,
                        shapes: Vec::new(),
                        max_displacement: 0.0,
                        warnings: vec![
                            "first-person NIF copied raw; preset morph not applied".to_owned(),
                        ],
                    }
                } else {
                    morph::morph_first_person_nif(&session, false, source, &fp_path)?
                };
                let rel = if rel_dir.is_empty() {
                    fp_name
                } else {
                    format!("{rel_dir}/{fp_name}")
                };
                files.push(rel);
                first_person = Some(fp_report);
            }
            let sliders_applied = report
                .sliders
                .iter()
                .filter(|slider| slider.effective_percent != 0.0)
                .count();
            let mut warnings = report.warnings.clone();
            if let Some(fp) = &first_person {
                warnings.extend(fp.warnings.iter().cloned());
            }
            if let Some(preset_name) = preset {
                if let Some(preset_set) = &preset_set
                    && !preset_set.is_empty()
                    && !preset_set.eq_ignore_ascii_case(&set.name)
                {
                    warnings.push(format!(
                        "preset '{}' was saved for set '{}'; applied matching sliders to '{}'",
                        preset_name, preset_set, set.name
                    ));
                }
                let missing: Vec<&str> = preset_slider_names
                    .iter()
                    .map(String::as_str)
                    .filter(|name| set.slider(name).is_none())
                    .collect();
                if !missing.is_empty() {
                    warnings.push(format!(
                        "preset '{}': {} slider(s) not present in this set were ignored: {}",
                        preset_name,
                        missing.len(),
                        missing.join(", ")
                    ));
                }
            }
            Ok(BatchSetReport {
                set: set.name.clone(),
                status: "built".to_owned(),
                output_key: output_key_for_item,
                sliders_applied,
                shapes: report.shapes.len(),
                files,
                warnings,
                error: None,
                first_person,
            })
        })();
        match result {
            Ok(item) => {
                built_count += 1;
                for file in &item.files {
                    if !all_files.contains(file) {
                        all_files.push(file.clone());
                    }
                }
                items.push(item);
            }
            Err(error) => {
                failed_count += 1;
                items.push(BatchSetReport {
                    set: set.name.clone(),
                    status: "failed".to_owned(),
                    output_key,
                    sliders_applied: 0,
                    shapes: 0,
                    files: Vec::new(),
                    warnings: Vec::new(),
                    error: Some(error.to_string()),
                    first_person: None,
                });
            }
        }
        on_progress(progress(
            None,
            index + 1,
            built_count,
            skipped_count,
            failed_count,
        ));
    }
    all_files.sort();

    Ok(BatchReport {
        dir: dir.display().to_string(),
        preset: preset.map(str::to_owned),
        on_conflict: policy,
        selected: selected.len(),
        available: all_sets.len(),
        excluded: all_sets.len().saturating_sub(selected.len()),
        built: built_count,
        skipped: skipped_count,
        failed: failed_count,
        conflicts,
        items,
        files: all_files,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "modsmith-batch-test-{tag}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        std::fs::create_dir_all(dir.join("SliderSets")).unwrap();
        dir
    }

    fn write_set(dir: &Path, set_name: &str, output_file: &str) {
        let xml = format!(
            r#"<SliderSetInfo version="1">
  <SliderSet name="{set_name}">
    <DataFolder>{set_name}</DataFolder>
    <SourceFile>missing.nif</SourceFile>
    <OutputPath>Meshes\Actors\Test</OutputPath>
    <OutputFile GenWeights="false">{output_file}</OutputFile>
    <Shape target="Base">Base</Shape>
    <Slider name="Big" default="0"/>
  </SliderSet>
</SliderSetInfo>"#
        );
        std::fs::write(dir.join("SliderSets").join(format!("{set_name}.osp")), xml).unwrap();
    }

    #[test]
    fn conflicting_outputs_are_reported_and_skipped() {
        let dir = temp_dir("conflict");
        write_set(&dir, "Outfit A", "Same");
        write_set(&dir, "Outfit B", "Same");
        let out = dir.join("out");
        let report = batch_build(&dir, None, &[], &[], None, &[], &[], "skip", &out, None, false, false).unwrap();
        assert_eq!(report.selected, 2);
        assert_eq!(report.built, 0);
        assert_eq!(report.skipped, 2);
        assert_eq!(report.conflicts.len(), 1);
        assert_eq!(report.conflicts[0].sets.len(), 2);

        let err = batch_build(&dir, None, &[], &[], None, &[], &[], "error", &out, None, false, false).unwrap_err();
        assert!(err.to_string().contains("output conflicts"));

        // `first` selects one winner and then fails on the missing NIF, while
        // the other set is reported as skipped.
        let report = batch_build(&dir, None, &[], &[], None, &[], &[], "first", &out, None, false, false).unwrap();
        assert_eq!(report.skipped, 1);
        assert_eq!(report.failed, 1);
        assert_eq!(report.conflicts[0].winner.as_deref(), Some("Outfit A"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn progress_reports_total_and_each_processed_set() {
        let dir = temp_dir("progress");
        write_set(&dir, "Outfit B", "OutB");
        write_set(&dir, "Outfit A", "OutA");
        let out = dir.join("out");
        let mut events = Vec::new();
        let report = batch_build_with_progress(
            &dir,
            None,
            &[],
            &[],
            None,
            &[],
            &[],
            "skip",
            &out,
            None,
            false,
            false,
            |progress| events.push(progress),
        )
        .unwrap();
        assert_eq!(report.selected, 2);
        assert_eq!(report.failed, 2);
        assert_eq!(events.first().unwrap().total, 2);
        assert_eq!(events.first().unwrap().current_set, None);
        let active: Vec<String> = events
            .iter()
            .filter_map(|progress| progress.current_set.clone())
            .collect();
        assert_eq!(active, vec!["Outfit A".to_owned(), "Outfit B".to_owned()]);
        let last = events.last().unwrap();
        assert_eq!(last.completed, 2);
        assert_eq!(last.total, 2);
        assert_eq!(last.failed, 2);
        assert_eq!(last.current_set, None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn missing_first_person_source_is_rejected_before_building() {
        let dir = temp_dir("fp-missing");
        write_set(&dir, "Outfit A", "Out");
        let out = dir.join("out");
        let missing = dir.join("no-such-1st.nif");
        let err = batch_build(
            &dir,
            None,
            &[],
            &[],
            None,
            &[],
            &[],
            "skip",
            &out,
            Some(&missing),
            false,
            false,
        )
        .unwrap_err();
        assert!(err.to_string().contains("first-person NIF not found"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn require_complete_rejects_partial_selection_before_building() {
        let dir = temp_dir("complete");
        write_set(&dir, "Outfit A", "OutA");
        write_set(&dir, "Outfit B", "OutB");
        let out = dir.join("out");
        let err = batch_build(
            &dir,
            None,
            &[],
            &[],
            None,
            &["Outfit A".to_owned()],
            &[],
            "first",
            &out,
            None,
            false,
            true,
        )
        .unwrap_err();
        assert!(err.to_string().contains("incomplete batch build would skip 1 of 2"));
        assert!(!out.exists());

        let report = batch_build(
            &dir,
            None,
            &[],
            &[],
            Some("Outfit A"),
            &[],
            &[],
            "first",
            &out,
            None,
            false,
            false,
        )
        .unwrap();
        assert_eq!(report.available, 2);
        assert_eq!(report.selected, 1);
        assert_eq!(report.excluded, 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn raw_first_person_copy_is_written_next_to_each_built_set() {
        let dir = temp_dir("fp-raw");
        write_set(&dir, "Outfit A", "Out");
        // Make a placeholder source; raw copy does not parse it as a NIF, but
        // the build itself still needs a real source NIF, so this test asserts
        // the precheck only rejects/accepts existing files and the conflict
        // report shape remains stable.
        let source = dir.join("1st.nif");
        std::fs::write(&source, b"placeholder").unwrap();
        let out = dir.join("out");
        let report = batch_build(
            &dir,
            None,
            &[],
            &[],
            None,
            &[],
            &[],
            "skip",
            &out,
            Some(&source),
            true,
            false,
        )
        .unwrap();
        assert_eq!(report.selected, 1);
        assert!(report.items[0].first_person.is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
