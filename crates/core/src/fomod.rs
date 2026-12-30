use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use walkdir::WalkDir;

use crate::error::{Error, Result};

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct FomodConfig {
    pub module_name: String,
    /// Files/folders copied unconditionally (`requiredInstallFiles`).
    #[serde(default)]
    pub required_files: Vec<FomodEntry>,
    pub steps: Vec<FomodStep>,
    /// Conditional file install patterns (`conditionalFileInstalls`).
    pub patterns: Vec<FomodPattern>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FomodStep {
    pub name: String,
    pub groups: Vec<FomodGroup>,
    /// Optional `<visible><dependencies>` condition; hidden steps are skipped.
    #[serde(default)]
    pub visible: Option<FomodDependencies>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct FomodDependencies {
    /// `And` (default) or `Or`.
    #[serde(default)]
    pub operator: String,
    #[serde(default)]
    pub flags: Vec<FomodFlag>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FomodGroup {
    pub name: String,
    /// Raw group type from XML, e.g. `SelectExactlyOne`, `SelectAny`, `SelectAll`, `SelectAtLeastOne`.
    pub kind: String,
    pub options: Vec<FomodOption>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FomodOption {
    pub name: String,
    pub description: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub image: Option<String>,
    pub default_type: Option<String>,
    pub flags: Vec<FomodFlag>,
    pub files: Vec<FomodEntry>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct FomodFlag {
    pub name: String,
    pub value: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct FomodEntry {
    /// `folder` or `file`.
    pub kind: String,
    pub source: String,
    pub destination: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FomodPattern {
    pub dependencies: Vec<FomodFlag>,
    pub files: Vec<FomodEntry>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SelectedChoice {
    pub step: String,
    pub group: String,
    pub option: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FomodApplied {
    pub module_name: String,
    /// Config path relative to the raw extracted tree, for diagnostics.
    pub config_path: String,
    pub selected: Vec<SelectedChoice>,
    /// True when at least one configurable group fell back to default options.
    pub auto_selected: bool,
    pub reason: Option<String>,
    #[serde(default)]
    pub config: Option<FomodConfig>,
}

/// User-provided choices: `(step, group) -> ordered option names`.
pub type ChoiceMap = Vec<(String, String, Vec<ChoiceRef>)>;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChoiceRef {
    pub name: String,
    #[serde(default)]
    pub idx: Option<usize>,
}

fn attr<'a>(node: roxmltree::Node<'a, 'a>, name: &str) -> Option<&'a str> {
    node.attribute(name)
}

fn child<'a>(node: roxmltree::Node<'a, 'a>, tag: &str) -> Option<roxmltree::Node<'a, 'a>> {
    node.children()
        .find(|c| c.is_element() && c.has_tag_name(tag))
}

fn text_of(node: roxmltree::Node<'_, '_>, tag: &str) -> String {
    child(node, tag)
        .and_then(|n| n.text())
        .map(str::trim)
        .unwrap_or("")
        .to_owned()
}

/// Clean a Windows-style relative path from FOMOD XML. Returns `None` when the
/// path is absolute or contains traversal components.
fn clean_rel(raw: &str) -> Option<PathBuf> {
    let normalized = raw.trim().replace('\\', "/");
    let normalized = normalized.trim_start_matches("./");
    let mut out = PathBuf::new();
    for component in Path::new(normalized).components() {
        match component {
            std::path::Component::Normal(part) => out.push(part),
            std::path::Component::CurDir => {}
            _ => return None,
        }
    }
    Some(out)
}

fn parse_entries(files_node: roxmltree::Node<'_, '_>) -> Vec<FomodEntry> {
    let mut entries = Vec::new();
    for child_node in files_node.children().filter(|c| c.is_element()) {
        let kind = if child_node.has_tag_name("folder") {
            "folder"
        } else if child_node.has_tag_name("file") {
            "file"
        } else {
            continue;
        };
        let Some(source_raw) = attr(child_node, "source") else {
            continue;
        };
        let destination_raw = attr(child_node, "destination").unwrap_or("");
        let Some(source_clean) = clean_rel(source_raw) else {
            continue;
        };
        let dest_is_dir = destination_raw.ends_with('/') || destination_raw.ends_with('\\');
        let Some(dest_clean) = clean_rel(destination_raw) else {
            continue;
        };
        let mut destination = dest_clean
            .components()
            .map(|c| c.as_os_str().to_string_lossy())
            .collect::<Vec<_>>()
            .join("/");
        if dest_is_dir && !destination.is_empty() {
            destination.push('/');
        }
        entries.push(FomodEntry {
            kind: kind.to_owned(),
            source: source_clean
                .components()
                .map(|c| c.as_os_str().to_string_lossy())
                .collect::<Vec<_>>()
                .join("/"),
            destination,
        });
    }
    entries
}

fn parse_flags(node: roxmltree::Node<'_, '_>) -> Vec<FomodFlag> {
    let Some(flags_node) = child(node, "conditionFlags") else {
        return Vec::new();
    };
    flags_node
        .children()
        .filter(|c| c.is_element() && c.has_tag_name("flag"))
        .filter_map(|flag| {
            let name = attr(flag, "name")?.to_owned();
            let value = attr(flag, "value")
                .map(str::to_owned)
                .or_else(|| flag.text().map(|t| t.trim().to_owned()))
                .unwrap_or_default();
            Some(FomodFlag { name, value })
        })
        .collect()
}

/// Read a FOMOD XML file, handling UTF-8 (with or without BOM) and UTF-16 LE/BE
/// with BOM, which the FOMOD Creation Tool emits.
pub fn read_xml_file(path: &Path) -> Result<String> {
    let bytes = std::fs::read(path)?;
    if bytes.starts_with(&[0xFF, 0xFE]) {
        return decode_utf16(&bytes[2..], false).ok_or_else(|| {
            Error::Invalid(format!("invalid UTF-16LE FOMOD config: {}", path.display()))
        });
    }
    if bytes.starts_with(&[0xFE, 0xFF]) {
        return decode_utf16(&bytes[2..], true).ok_or_else(|| {
            Error::Invalid(format!("invalid UTF-16BE FOMOD config: {}", path.display()))
        });
    }
    let bytes = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(&bytes);
    String::from_utf8(bytes.to_vec())
        .map_err(|e| Error::Invalid(format!("FOMOD config is not valid UTF-8: {e}")))
}

fn decode_utf16(bytes: &[u8], big_endian: bool) -> Option<String> {
    if !bytes.len().is_multiple_of(2) {
        return None;
    }
    let units = bytes.as_chunks::<2>().0.iter().map(|pair| {
        if big_endian {
            u16::from_be_bytes(*pair)
        } else {
            u16::from_le_bytes(*pair)
        }
    });
    char::decode_utf16(units)
        .collect::<std::result::Result<String, _>>()
        .ok()
}

fn parse_dependencies(node: roxmltree::Node<'_, '_>) -> Option<FomodDependencies> {
    let deps_node = child(node, "dependencies")?;
    let operator = attr(deps_node, "operator").unwrap_or("And").to_owned();
    let mut flags = Vec::new();
    for flag in deps_node
        .children()
        .filter(|c| c.is_element() && c.has_tag_name("flagDependency"))
    {
        if let Some(name) = attr(flag, "flag") {
            flags.push(FomodFlag {
                name: name.to_owned(),
                value: attr(flag, "value").unwrap_or("").to_owned(),
            });
        }
    }
    Some(FomodDependencies { operator, flags })
}

pub fn parse_config(xml: &str) -> Result<FomodConfig> {
    let doc = roxmltree::Document::parse(xml)
        .map_err(|e| Error::Invalid(format!("invalid FOMOD ModuleConfig.xml: {e}")))?;
    let root = doc.root_element();
    if !root.has_tag_name("config") {
        return Err(Error::Invalid(
            "FOMOD ModuleConfig.xml has no <config> root".to_owned(),
        ));
    }
    let module_name = text_of(root, "moduleName");
    let required_files = child(root, "requiredInstallFiles")
        .map(parse_entries)
        .unwrap_or_default();
    let mut steps = Vec::new();
    if let Some(install_steps) = child(root, "installSteps") {
        for step_node in install_steps
            .children()
            .filter(|c| c.is_element() && c.has_tag_name("installStep"))
        {
            let step_name = attr(step_node, "name").unwrap_or("").to_owned();
            let visible = child(step_node, "visible").and_then(parse_dependencies);
            let mut groups = Vec::new();
            if let Some(groups_node) = child(step_node, "optionalFileGroups") {
                for group_node in groups_node
                    .children()
                    .filter(|c| c.is_element() && c.has_tag_name("group"))
                {
                    let group_name = attr(group_node, "name").unwrap_or("").to_owned();
                    let kind = attr(group_node, "type").unwrap_or("SelectAny").to_owned();
                    let mut options = Vec::new();
                    if let Some(plugins_node) = child(group_node, "plugins") {
                        for plugin_node in plugins_node
                            .children()
                            .filter(|c| c.is_element() && c.has_tag_name("plugin"))
                        {
                            let name = attr(plugin_node, "name").unwrap_or("").to_owned();
                            let description = child(plugin_node, "description")
                                .and_then(|d| d.text())
                                .map(|t| t.trim().to_owned())
                                .filter(|t| !t.is_empty());
                            let image = child(plugin_node, "image")
                                .and_then(|node| attr(node, "path"))
                                .and_then(clean_rel)
                                .map(|path| {
                                    path.components()
                                        .map(|component| {
                                            component.as_os_str().to_string_lossy()
                                        })
                                        .collect::<Vec<_>>()
                                        .join("/")
                                })
                                .filter(|path| !path.is_empty());
                            let files = child(plugin_node, "files")
                                .map(parse_entries)
                                .unwrap_or_default();
                            let flags = parse_flags(plugin_node);
                            let default_type = child(plugin_node, "typeDescriptor")
                                .and_then(|td| {
                                    child(td, "type")
                                        .and_then(|node| attr(node, "name"))
                                        .or_else(|| {
                                            child(td, "dependencyType")
                                                .and_then(|dt| child(dt, "defaultType"))
                                                .and_then(|dt| attr(dt, "name"))
                                        })
                                        .or_else(|| {
                                            child(td, "defaultType")
                                                .and_then(|dt| attr(dt, "name"))
                                        })
                                })
                                .map(str::to_owned);
                            options.push(FomodOption {
                                name,
                                description,
                                image,
                                default_type,
                                flags,
                                files,
                            });
                        }
                    }
                    groups.push(FomodGroup {
                        name: group_name,
                        kind,
                        options,
                    });
                }
            }
            steps.push(FomodStep {
                name: step_name,
                groups,
                visible,
            });
        }
    }

    let mut patterns = Vec::new();
    if let Some(cfi) = child(root, "conditionalFileInstalls")
        && let Some(patterns_node) = child(cfi, "patterns")
    {
        for pattern_node in patterns_node
            .children()
            .filter(|c| c.is_element() && c.has_tag_name("pattern"))
        {
            let mut dependencies = Vec::new();
            if let Some(deps) = child(pattern_node, "dependencies") {
                for flag in deps
                    .descendants()
                    .filter(|n| n.is_element() && n.has_tag_name("flagDependency"))
                {
                    if let Some(name) = attr(flag, "flag") {
                        dependencies.push(FomodFlag {
                            name: name.to_owned(),
                            value: attr(flag, "value").unwrap_or("").to_owned(),
                        });
                    }
                }
            }
            let files = child(pattern_node, "files")
                .map(parse_entries)
                .unwrap_or_default();
            patterns.push(FomodPattern {
                dependencies,
                files,
            });
        }
    }

    Ok(FomodConfig {
        module_name,
        required_files,
        steps,
        patterns,
    })
}

/// Find `fomod/ModuleConfig.xml` case-insensitively under an extracted tree.
/// Returns `(config_path, data_root)` where `data_root` is the directory that
/// FOMOD source/destination paths are relative to (the parent of `fomod/`).
pub fn find_config(raw_root: &Path) -> Option<(PathBuf, PathBuf)> {
    let mut candidates: Vec<PathBuf> = WalkDir::new(raw_root)
        .max_depth(4)
        .into_iter()
        .filter_map(|e| e.ok())
        .filter(|e| {
            e.file_type().is_file()
                && e.file_name()
                    .to_str()
                    .is_some_and(|n| n.eq_ignore_ascii_case("moduleconfig.xml"))
                && e.path()
                    .parent()
                    .and_then(|p| p.file_name())
                    .and_then(|n| n.to_str())
                    .is_some_and(|n| n.eq_ignore_ascii_case("fomod"))
        })
        .map(|e| e.path().to_path_buf())
        .collect();
    candidates.sort_by_key(|p| p.components().count());
    let config_path = candidates.into_iter().next()?;
    let data_root = config_path.parent()?.parent()?.to_path_buf();
    Some((config_path, data_root))
}

fn default_options_for_group(group: &FomodGroup) -> Vec<String> {
    let kind = group.kind.to_ascii_lowercase();
    match kind.as_str() {
        "selectall" => group
            .options
            .iter()
            .filter(|o| {
                o.default_type
                    .as_deref()
                    .map(|t| !t.eq_ignore_ascii_case("NotUsable"))
                    .unwrap_or(true)
            })
            .map(|o| o.name.clone())
            .collect(),
        "selectany" => {
            let preferred: Vec<String> = group
                .options
                .iter()
                .filter(|o| {
                    o.default_type.as_deref().is_some_and(|t| {
                        t.eq_ignore_ascii_case("Required") || t.eq_ignore_ascii_case("Recommended")
                    })
                })
                .map(|o| o.name.clone())
                .collect();
            preferred
        }
        // SelectExactlyOne and SelectAtLeastOne: first option is the conventional default.
        _ => group
            .options
            .first()
            .map(|o| vec![o.name.clone()])
            .unwrap_or_default(),
    }
}

/// Parse a JSON choice document. Accepts:
/// - Nexus collection format: `{"type":"fomod","options":[{"name":"Step","groups":[{"name":"Group","choices":[{"name":"Option","idx":0}]}]}]}`
/// - flat map: `{"Step/Group": ["Option"]}` or `{"Step": {"Group": ["Option"]}}`
pub fn parse_choices_value(value: &serde_json::Value) -> Result<ChoiceMap> {
    let mut map: ChoiceMap = Vec::new();
    if let Some(options) = value.get("options").and_then(|o| o.as_array()) {
        for step in options {
            let step_name = step
                .get("name")
                .and_then(|n| n.as_str())
                .unwrap_or("")
                .to_owned();
            let Some(groups) = step.get("groups").and_then(|g| g.as_array()) else {
                continue;
            };
            for group in groups {
                let group_name = group
                    .get("name")
                    .and_then(|n| n.as_str())
                    .unwrap_or("")
                    .to_owned();
                let choices = group
                    .get("choices")
                    .and_then(|c| c.as_array())
                    .map(|arr| {
                        arr.iter()
                            .filter_map(|c| {
                                let name = c.get("name")?.as_str()?.trim().to_owned();
                                let idx = c.get("idx").and_then(|i| i.as_u64()).map(|i| i as usize);
                                Some(ChoiceRef { name, idx })
                            })
                            .collect::<Vec<_>>()
                    })
                    .unwrap_or_default();
                map.push((step_name.clone(), group_name, choices));
            }
        }
        return Ok(map);
    }
    let Some(object) = value.as_object() else {
        return Err(Error::Invalid(
            "FOMOD choices JSON must be an object or collection fomod options".to_owned(),
        ));
    };
    for (key, value) in object {
        if let Some(rest) = key.strip_prefix("type")
            && rest.is_empty()
        {
            continue;
        }
        if let Some((step, group)) = key.split_once('/') {
            let names = value
                .as_array()
                .map(|arr| {
                    arr.iter()
                        .filter_map(|v| v.as_str())
                        .map(|s| ChoiceRef {
                            name: s.trim().to_owned(),
                            idx: None,
                        })
                        .collect::<Vec<_>>()
                })
                .unwrap_or_default();
            map.push((step.trim().to_owned(), group.trim().to_owned(), names));
        } else if let Some(groups) = value.as_object() {
            for (group, choices) in groups {
                let names = choices
                    .as_array()
                    .map(|arr| {
                        arr.iter()
                            .filter_map(|v| v.as_str())
                            .map(|s| ChoiceRef {
                                name: s.trim().to_owned(),
                                idx: None,
                            })
                            .collect::<Vec<_>>()
                    })
                    .unwrap_or_default();
                map.push((key.trim().to_owned(), group.trim().to_owned(), names));
            }
        }
    }
    Ok(map)
}

#[derive(Debug, Clone)]
pub struct ResolvedSelection {
    pub selected: Vec<SelectedChoice>,
    /// True when any configurable group used its default options.
    pub auto_selected: bool,
    pub reasons: Vec<String>,
}

fn find_choice<'a>(
    map: &'a ChoiceMap,
    step: &str,
    group: &str,
) -> Option<&'a Vec<ChoiceRef>> {
    map.iter()
        .find(|(s, g, _)| s.eq_ignore_ascii_case(step) && g.eq_ignore_ascii_case(group))
        .map(|(_, _, choices)| choices)
        .or_else(|| {
            map.iter()
                .find(|(s, g, _)| g.eq_ignore_ascii_case(group) && s.eq_ignore_ascii_case(step))
                .map(|(_, _, choices)| choices)
        })
}

/// Resolve selections. Never fails: explicit choices that don't match fall back to
/// the default option for that group so the mod still installs, with a reason.
pub fn resolve_selection(config: &FomodConfig, choices: Option<&ChoiceMap>) -> ResolvedSelection {
    let mut selected = Vec::new();
    let mut auto_selected = false;
    let mut reasons = Vec::new();
    let mut selected_flags: Vec<FomodFlag> = Vec::new();
    let dependencies_match = |deps: &FomodDependencies, flags: &[FomodFlag]| -> bool {
        if deps.flags.is_empty() {
            return true;
        }
        let flag_matches = |dep: &FomodFlag| {
            if dep.value.is_empty() {
                !flags
                    .iter()
                    .any(|flag| flag.name == dep.name && !flag.value.is_empty())
            } else {
                flags
                    .iter()
                    .any(|flag| flag.name == dep.name && flag.value == dep.value)
            }
        };
        if deps.operator.eq_ignore_ascii_case("or") {
            deps.flags.iter().any(flag_matches)
        } else {
            deps.flags.iter().all(flag_matches)
        }
    };
    for step in &config.steps {
        if let Some(visible) = &step.visible
            && !dependencies_match(visible, &selected_flags)
        {
            continue;
        }
        for group in &step.groups {
            let kind = group.kind.to_ascii_lowercase();
            let defaults = default_options_for_group(group);
            let is_select_all = kind == "selectall";
            let explicit = choices.and_then(|map| find_choice(map, &step.name, &group.name));
            let mut chosen: Vec<String> = Vec::new();
            if is_select_all {
                chosen = defaults.clone();
            } else if let Some(explicit) = explicit
                && !explicit.is_empty()
            {
                let mut unknown = Vec::new();
                for choice in explicit {
                    let matched = group
                        .options
                        .iter()
                        .find(|o| o.name.trim().eq_ignore_ascii_case(choice.name.trim()))
                        .map(|o| o.name.clone())
                        .or_else(|| {
                            choice.idx.and_then(|idx| group.options.get(idx).map(|o| o.name.clone()))
                        });
                    match matched {
                        Some(name) if !chosen.contains(&name) => chosen.push(name),
                        Some(_) => {}
                        None => unknown.push(choice.name.clone()),
                    }
                }
                if !unknown.is_empty() || chosen.is_empty() {
                    reasons.push(format!(
                        "'{}' / '{}': requested option(s) {} not found, used defaults",
                        step.name,
                        group.name,
                        if unknown.is_empty() {
                            "(none matched)".to_owned()
                        } else {
                            unknown.join(", ")
                        }
                    ));
                    chosen = defaults.clone();
                    auto_selected = true;
                } else if kind == "selectexactlyone" && chosen.len() > 1 {
                    let kept = chosen[0].clone();
                    reasons.push(format!(
                        "'{}' / '{}': multiple options given for SelectExactlyOne, kept '{}'",
                        step.name, group.name, kept
                    ));
                    chosen = vec![kept];
                    auto_selected = true;
                } else if kind == "selectatleastone" && chosen.is_empty() {
                    chosen = defaults.clone();
                    auto_selected = true;
                }
            } else {
                chosen = defaults.clone();
                auto_selected = true;
            }
            for option_name in chosen {
                if let Some(option) = group
                    .options
                    .iter()
                    .find(|o| o.name.eq_ignore_ascii_case(&option_name))
                {
                    selected_flags.extend(option.flags.iter().cloned());
                    selected.push(SelectedChoice {
                        step: step.name.clone(),
                        group: group.name.clone(),
                        option: option.name.clone(),
                    });
                }
            }
        }
    }
    ResolvedSelection {
        selected,
        auto_selected,
        reasons,
    }
}

fn selected_options<'a>(config: &'a FomodConfig, selected: &[SelectedChoice]) -> Vec<&'a FomodOption> {
    let mut out = Vec::new();
    for choice in selected {
        for step in &config.steps {
            if !step.name.eq_ignore_ascii_case(&choice.step) {
                continue;
            }
            for group in &step.groups {
                if !group.name.eq_ignore_ascii_case(&choice.group) {
                    continue;
                }
                if let Some(option) = group
                    .options
                    .iter()
                    .find(|o| o.name.eq_ignore_ascii_case(&choice.option))
                {
                    out.push(option);
                }
            }
        }
    }
    out
}

fn resolve_source_ci(data_root: &Path, relative: &str) -> Option<PathBuf> {
    let mut current = data_root.to_path_buf();
    for component in Path::new(relative).components() {
        let std::path::Component::Normal(part) = component else {
            return None;
        };
        let part = part.to_str()?;
        let direct = current.join(part);
        if direct.exists() {
            current = direct;
            continue;
        }
        let mut found = None;
        for entry in std::fs::read_dir(&current).ok()?.flatten() {
            if entry
                .file_name()
                .to_str()
                .is_some_and(|name| name.eq_ignore_ascii_case(part))
            {
                found = Some(entry.path());
                break;
            }
        }
        current = found?;
    }
    Some(current)
}

/// Resolve an option image path from a FOMOD config. Some packages store
/// `<image path="fomod\images\x.jpg">` relative to the data root, others use
/// `images\x.jpg` relative to the `fomod` folder; try both (and the raw root)
/// case-insensitively and only return existing files.
pub fn resolve_image_path(
    raw_root: &Path,
    config_path: &str,
    image_path: &str,
) -> Option<PathBuf> {
    let relative = clean_rel(image_path)?;
    let relative = relative
        .components()
        .map(|component| component.as_os_str().to_string_lossy())
        .collect::<Vec<_>>()
        .join("/");
    if relative.is_empty() {
        return None;
    }
    let config_file = resolve_source_ci(raw_root, config_path)?;
    let fomod_dir = config_file.parent()?;
    let data_root = fomod_dir.parent()?;
    for base in [data_root, fomod_dir, raw_root] {
        if let Some(found) = resolve_source_ci(base, &relative)
            && found.is_file()
        {
            return Some(found);
        }
    }
    None
}

fn copy_entry(data_root: &Path, dest_root: &Path, entry: &FomodEntry) -> Result<()> {
    match entry.kind.as_str() {
        "folder" => {
            let Some(source_dir) = resolve_source_ci(data_root, &entry.source) else {
                return Ok(());
            };
            if !source_dir.is_dir() {
                return Ok(());
            }
            let dest_dir = if entry.destination.is_empty() {
                dest_root.to_path_buf()
            } else {
                dest_root.join(entry.destination.trim_end_matches('/'))
            };
            for walked in WalkDir::new(&source_dir).follow_links(false) {
                let walked = walked.map_err(|e| Error::Other(format!("FOMOD folder walk: {e}")))?;
                if !walked.file_type().is_file() {
                    continue;
                }
                let rel = walked
                    .path()
                    .strip_prefix(&source_dir)
                    .map_err(|e| Error::Other(e.to_string()))?;
                let target = dest_dir.join(rel);
                if let Some(parent) = target.parent() {
                    std::fs::create_dir_all(parent)?;
                }
                std::fs::copy(walked.path(), &target)?;
            }
        }
        "file" => {
            let Some(source_file) = resolve_source_ci(data_root, &entry.source) else {
                return Ok(());
            };
            if !source_file.is_file() {
                return Ok(());
            }
            let source_name = source_file
                .file_name()
                .map(PathBuf::from)
                .unwrap_or_default();
            let target = if entry.destination.is_empty() {
                dest_root.join(&source_name)
            } else if entry.destination.ends_with('/') {
                dest_root.join(entry.destination.trim_end_matches('/')).join(&source_name)
            } else {
                dest_root.join(&entry.destination)
            };
            if let Some(parent) = target.parent() {
                std::fs::create_dir_all(parent)?;
            }
            std::fs::copy(&source_file, &target)?;
        }
        _ => {}
    }
    Ok(())
}

/// Best-effort fallback for an unparseable FOMOD config: copy the data root but
/// leave the `fomod/` metadata directory (given relative to the data root) out.
pub fn copy_data_root_without_fomod(
    data_root: &Path,
    dest_root: &Path,
    fomod_dir_rel: &str,
) -> Result<()> {
    if dest_root.exists() {
        std::fs::remove_dir_all(dest_root)?;
    }
    std::fs::create_dir_all(dest_root)?;
    let skip_prefix = PathBuf::from(fomod_dir_rel);
    for walked in WalkDir::new(data_root).follow_links(false) {
        let walked = walked.map_err(|e| Error::Other(format!("FOMOD fallback walk: {e}")))?;
        if !walked.file_type().is_file() {
            continue;
        }
        let rel = walked
            .path()
            .strip_prefix(data_root)
            .map_err(|e| Error::Other(e.to_string()))?;
        if rel.starts_with(&skip_prefix) {
            continue;
        }
        let target = dest_root.join(rel);
        if let Some(parent) = target.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::copy(walked.path(), &target)?;
    }
    Ok(())
}

/// Build the selected file tree: selected plugin files in order, then conditional
/// file install patterns whose flag dependencies are all satisfied.
pub fn build_root(
    data_root: &Path,
    dest_root: &Path,
    config: &FomodConfig,
    selected: &[SelectedChoice],
) -> Result<()> {
    if dest_root.exists() {
        std::fs::remove_dir_all(dest_root)?;
    }
    std::fs::create_dir_all(dest_root)?;
    let options = selected_options(config, selected);

    for entry in &config.required_files {
        copy_entry(data_root, dest_root, entry)?;
    }
    let mut flags: Vec<FomodFlag> = Vec::new();
    for option in &options {
        flags.extend(option.flags.iter().cloned());
    }
    for option in &options {
        for entry in &option.files {
            copy_entry(data_root, dest_root, entry)?;
        }
    }
    for pattern in &config.patterns {
        let applies = pattern.dependencies.iter().all(|dep| {
            flags
                .iter()
                .any(|f| f.name == dep.name && f.value == dep.value)
        });
        if applies {
            for entry in &pattern.files {
                copy_entry(data_root, dest_root, entry)?;
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const XML: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<config>
  <moduleName>Test FOMOD</moduleName>
  <requiredInstallFiles>
    <file source="Core\root.esp" destination="root.esp"/>
  </requiredInstallFiles>
  <installSteps order="Explicit">
    <installStep name="Step One">
      <optionalFileGroups order="Explicit">
        <group name="Variant" type="SelectExactlyOne">
          <plugins order="Explicit">
            <plugin name="Option A">
              <description>First</description>
              <files>
                <folder source="OptionA" destination="meshes"/>
              </files>
              <conditionFlags><flag name="variant">A</flag></conditionFlags>
              <typeDescriptor><dependencyType><defaultType name="Optional"/></dependencyType></typeDescriptor>
            </plugin>
            <plugin name="Option B">
              <files>
                <file source="OptionB\extra.nif" destination="meshes\extra.nif"/>
              </files>
              <conditionFlags><flag name="variant">B</flag></conditionFlags>
            </plugin>
          </plugins>
        </group>
        <group name="Extras" type="SelectAny">
          <plugins>
            <plugin name="Recommended Extra">
              <files><file source="extras\rec.txt" destination="rec.txt"/></files>
              <typeDescriptor><dependencyType><defaultType name="Recommended"/></dependencyType></typeDescriptor>
            </plugin>
            <plugin name="Unrecommended Extra">
              <files><file source="extras\unrec.txt" destination="unrec.txt"/></files>
            </plugin>
          </plugins>
        </group>
      </optionalFileGroups>
    </installStep>
  </installSteps>
  <conditionalFileInstalls>
    <patterns>
      <pattern>
        <dependencies><flagDependency flag="variant" value="A"/></dependencies>
        <files><file source="conditional\a.txt" destination="cond/a.txt"/></files>
      </pattern>
      <pattern>
        <dependencies><flagDependency flag="variant" value="B"/></dependencies>
        <files><file source="conditional\b.txt" destination="cond/b.txt"/></files>
      </pattern>
    </patterns>
  </conditionalFileInstalls>
</config>"#;

    fn temp_tree() -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("raw");
        std::fs::create_dir_all(root.join("Core")).unwrap();
        std::fs::write(root.join("Core/root.esp"), b"root").unwrap();
        std::fs::create_dir_all(root.join("OptionA/sub")).unwrap();
        std::fs::write(root.join("OptionA/a.nif"), b"a").unwrap();
        std::fs::write(root.join("OptionA/sub/b.nif"), b"b").unwrap();
        std::fs::create_dir_all(root.join("OptionB")).unwrap();
        std::fs::write(root.join("OptionB/extra.nif"), b"extra").unwrap();
        std::fs::create_dir_all(root.join("extras")).unwrap();
        std::fs::write(root.join("extras/rec.txt"), b"rec").unwrap();
        std::fs::write(root.join("extras/unrec.txt"), b"unrec").unwrap();
        std::fs::create_dir_all(root.join("conditional")).unwrap();
        std::fs::write(root.join("conditional/a.txt"), b"condA").unwrap();
        std::fs::write(root.join("conditional/b.txt"), b"condB").unwrap();
        dir
    }

    #[test]
    fn parses_config_and_resolves_defaults() {
        let config = parse_config(XML).unwrap();
        assert_eq!(config.module_name, "Test FOMOD");
        assert_eq!(config.required_files.len(), 1);
        assert_eq!(config.required_files[0].source, "Core/root.esp");
        assert_eq!(config.steps.len(), 1);
        assert_eq!(config.steps[0].groups.len(), 2);
        assert_eq!(config.steps[0].groups[0].options.len(), 2);
        assert_eq!(
            config.steps[0].groups[0].options[0].files[0],
            FomodEntry {
                kind: "folder".to_owned(),
                source: "OptionA".to_owned(),
                destination: "meshes".to_owned()
            }
        );
        assert_eq!(config.steps[0].groups[0].options[1].files[0].source, "OptionB/extra.nif");
        assert_eq!(config.steps[0].groups[1].options[0].default_type.as_deref(), Some("Recommended"));
        assert_eq!(config.patterns.len(), 2);

        let resolved = resolve_selection(&config, None);
        assert!(resolved.auto_selected);
        let names: Vec<(&str, &str)> = resolved
            .selected
            .iter()
            .map(|c| (c.group.as_str(), c.option.as_str()))
            .collect();
        // SelectExactlyOne -> first; SelectAny -> only Recommended.
        assert_eq!(names, vec![("Variant", "Option A"), ("Extras", "Recommended Extra")]);
    }

    #[test]
    fn explicit_choices_override_and_invalid_falls_back() {
        let config = parse_config(XML).unwrap();
        let value = serde_json::json!({
            "options": [{"name": "Step One", "groups": [
                {"name": "Variant", "choices": [{"name": "Option B", "idx": 1}]},
                {"name": "Extras", "choices": []}
            ]}]
        });
        let map = parse_choices_value(&value).unwrap();
        let resolved = resolve_selection(&config, Some(&map));
        assert!(resolved.auto_selected, "Extras had no explicit choice");
        assert!(resolved.selected.iter().any(|c| c.option == "Option B"));
        assert!(resolved.selected.iter().any(|c| c.option == "Recommended Extra"));
        assert!(!resolved.selected.iter().any(|c| c.option == "Option A"));

        // Unknown option name falls back to default and records a reason.
        let bad = serde_json::json!({"Step One/Variant": ["Does Not Exist"]});
        let map = parse_choices_value(&bad).unwrap();
        let resolved = resolve_selection(&config, Some(&map));
        assert!(resolved.auto_selected);
        assert!(resolved.reasons.iter().any(|r| r.contains("Does Not Exist")));
        assert!(resolved.selected.iter().any(|c| c.option == "Option A"));
    }

    #[test]
    fn explicit_complete_choices_are_not_auto() {
        let config = parse_config(XML).unwrap();
        let value = serde_json::json!({
            "Step One/Variant": ["Option B"],
            "Step One/Extras": ["Unrecommended Extra"]
        });
        let map = parse_choices_value(&value).unwrap();
        let resolved = resolve_selection(&config, Some(&map));
        assert!(!resolved.auto_selected);
        assert_eq!(resolved.selected.len(), 2);
    }

    #[test]
    fn builds_selected_tree_with_conditional_files() {
        let dir = temp_tree();
        let raw = dir.path().join("raw");
        let config = parse_config(XML).unwrap();
        let out_a = dir.path().join("out_a");
        let selected_a = resolve_selection(&config, None).selected;
        build_root(&raw, &out_a, &config, &selected_a).unwrap();
        assert_eq!(std::fs::read(out_a.join("root.esp")).unwrap(), b"root");
        assert_eq!(std::fs::read(out_a.join("meshes/a.nif")).unwrap(), b"a");
        assert_eq!(std::fs::read(out_a.join("meshes/sub/b.nif")).unwrap(), b"b");
        assert_eq!(std::fs::read(out_a.join("rec.txt")).unwrap(), b"rec");
        assert_eq!(std::fs::read(out_a.join("cond/a.txt")).unwrap(), b"condA");
        assert!(!out_a.join("cond/b.txt").exists());
        assert!(!out_a.join("unrec.txt").exists());
        assert!(!out_a.join("meshes/extra.nif").exists());

        let out_b = dir.path().join("out_b");
        let map = parse_choices_value(&serde_json::json!({"Step One/Variant": ["Option B"]})).unwrap();
        let selected_b = resolve_selection(&config, Some(&map)).selected;
        build_root(&raw, &out_b, &config, &selected_b).unwrap();
        assert_eq!(std::fs::read(out_b.join("root.esp")).unwrap(), b"root");
        assert_eq!(std::fs::read(out_b.join("meshes/extra.nif")).unwrap(), b"extra");
        assert_eq!(std::fs::read(out_b.join("cond/b.txt")).unwrap(), b"condB");
        assert!(!out_b.join("cond/a.txt").exists());
        assert!(!out_b.join("meshes/a.nif").exists());
    }

    #[test]
    fn supports_modern_type_descriptor_hidden_steps_and_ci_sources() {
        let xml = r#"<?xml version="1.0"?>
<config>
  <moduleName>FIS-like</moduleName>
  <installSteps order="Explicit">
    <installStep name="Main">
      <optionalFileGroups>
        <group name="Main files" type="SelectAny">
          <plugins>
            <plugin name="Sorter"><files><folder source="FIS2\Interface" destination="Interface"/></files><conditionFlags><flag name="main" value="selected"/></conditionFlags><typeDescriptor><type name="Recommended"/></typeDescriptor></plugin>
            <plugin name="Other"><files/></plugin>
          </plugins>
        </group>
        <group name="Sorting" type="SelectExactlyOne">
          <plugins>
            <plugin name="Light"><files/><conditionFlags><flag name="sorting_light" value="selected"/></conditionFlags><typeDescriptor><type name="Optional"/></typeDescriptor></plugin>
            <plugin name="Basic"><files/><conditionFlags><flag name="sorting_innr" value="selected"/></conditionFlags><typeDescriptor><type name="Recommended"/></typeDescriptor></plugin>
          </plugins>
        </group>
      </optionalFileGroups>
    </installStep>
    <installStep name="Language">
      <visible><dependencies><flagDependency flag="sorting_innr" value="selected"/></dependencies></visible>
      <optionalFileGroups>
        <group name="Language" type="SelectExactlyOne">
          <plugins><plugin name="English"><files><file source="Static Sorting\EN.esp" destination="EN.esp"/></files></plugin></plugins>
        </group>
      </optionalFileGroups>
    </installStep>
  </installSteps>
</config>"#;
        let config = parse_config(xml).unwrap();
        assert_eq!(
            config.steps[0].groups[0].options[0].default_type.as_deref(),
            Some("Recommended")
        );
        assert!(config.steps[1].visible.is_some());
        let resolved = resolve_selection(&config, None);
        let names: Vec<(&str, &str)> = resolved
            .selected
            .iter()
            .map(|c| (c.group.as_str(), c.option.as_str()))
            .collect();
        assert_eq!(names, vec![("Main files", "Sorter"), ("Sorting", "Light")]);
        assert!(!resolved.selected.iter().any(|c| c.step == "Language"));

        let dir = tempfile::tempdir().unwrap();
        let raw = dir.path().join("raw");
        std::fs::create_dir_all(raw.join("FIS2/Interface")).unwrap();
        std::fs::write(raw.join("FIS2/Interface/a.txt"), b"a").unwrap();
        std::fs::create_dir_all(raw.join("Static sorting")).unwrap();
        std::fs::write(raw.join("Static sorting/EN.esp"), b"esp").unwrap();
        let out = dir.path().join("out");
        build_root(&raw, &out, &config, &resolved.selected).unwrap();
        assert_eq!(std::fs::read(out.join("Interface/a.txt")).unwrap(), b"a");
        assert!(!out.join("EN.esp").exists());
    }

    #[test]
    fn rejects_traversal_paths_in_entries() {
        let xml = r#"<config><moduleName>Evil</moduleName><installSteps><installStep name="S">
            <optionalFileGroups><group name="G" type="SelectAll"><plugins>
            <plugin name="Evil"><files><file source="../secret.txt" destination="../escape.txt"/></files></plugin>
            </plugins></group></optionalFileGroups></installStep></installSteps></config>"#;
        let config = parse_config(xml).unwrap();
        assert!(config.steps[0].groups[0].options[0].files.is_empty());
    }

    #[test]
    fn parses_and_resolves_option_images_case_insensitively() {
        let xml = r#"<config><moduleName>Images</moduleName><installSteps><installStep name="S">
            <optionalFileGroups><group name="G" type="SelectExactlyOne"><plugins>
            <plugin name="A"><image path="fomod\images\preview.JPG"/><files/></plugin>
            <plugin name="B"><image path="../escape.png"/><files/></plugin>
            </plugins></group></optionalFileGroups></installStep></installSteps></config>"#;
        let config = parse_config(xml).unwrap();
        assert_eq!(
            config.steps[0].groups[0].options[0].image.as_deref(),
            Some("fomod/images/preview.JPG")
        );
        assert_eq!(config.steps[0].groups[0].options[1].image, None);

        let dir = tempfile::tempdir().unwrap();
        let raw = dir.path().join("raw");
        std::fs::create_dir_all(raw.join("fomod/images")).unwrap();
        std::fs::write(raw.join("fomod/ModuleConfig.xml"), b"<config/>").unwrap();
        std::fs::write(raw.join("fomod/images/preview.jpg"), b"jpg").unwrap();
        std::fs::write(raw.join("fomod/images/second.png"), b"png").unwrap();

        let first =
            resolve_image_path(&raw, "fomod/ModuleConfig.xml", "fomod\\images\\PREVIEW.JPG")
                .unwrap();
        assert_eq!(first, raw.join("fomod/images/preview.jpg"));
        // Also accept paths relative to the fomod folder itself.
        let second = resolve_image_path(&raw, "fomod/ModuleConfig.xml", "images/second.png")
            .unwrap();
        assert_eq!(second, raw.join("fomod/images/second.png"));
        assert!(resolve_image_path(&raw, "fomod/ModuleConfig.xml", "../escape.png").is_none());
        assert!(resolve_image_path(&raw, "fomod/ModuleConfig.xml", "images/missing.png").is_none());
    }
}
