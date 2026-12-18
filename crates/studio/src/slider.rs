use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::StudioError;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SliderDataRef {
    pub name: String,
    pub target: String,
    pub local: bool,
    /// OSD file name extracted from the `<Data>` text (e.g. `CBBEBody.osd`).
    pub data_file: Option<String>,
    /// Data record name inside the OSD file (e.g. `CBBEBreasts`).
    pub data_name: String,
    pub raw: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Slider {
    pub name: String,
    pub invert: bool,
    pub hidden: bool,
    pub zap: bool,
    pub clamp: bool,
    pub uv: bool,
    /// Default slider value in percent (0..100).
    pub default_value: f32,
    pub data: Vec<SliderDataRef>,
    /// Legacy / alternate source used in some older files (`default` vs `big`/`small`).
    pub big_value: Option<f32>,
    pub small_value: Option<f32>,
    /// Sliders whose zap state this zap slider flips when toggled (`zaptoggles`).
    #[serde(default)]
    pub zaptoggles: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ShapeAttribute {
    /// Shape name in the source NIF (text of `<Shape>`).
    pub name: String,
    /// Target name used by `<Data target="...">`.
    pub target: String,
    pub data_folder: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SliderSet {
    pub name: String,
    pub data_folder: String,
    pub source_file: String,
    pub output_path: String,
    pub output_file: String,
    pub gen_weights: bool,
    #[serde(default)]
    pub prevent_morph_file: bool,
    pub shapes: Vec<ShapeAttribute>,
    pub sliders: Vec<Slider>,
}

impl SliderSet {
    pub fn slider(&self, name: &str) -> Option<&Slider> {
        self.sliders
            .iter()
            .find(|slider| slider.name.eq_ignore_ascii_case(name))
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Preset {
    pub name: String,
    pub set: String,
    /// Slider name -> value in percent, plus the optional size (`big`/`small`).
    pub values: Vec<(String, f32, String)>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SliderGroup {
    pub name: String,
    pub members: Vec<String>,
}

fn normalize_rel(raw: &str) -> String {
    raw.trim().replace('\\', "/")
}

fn attr_bool(node: roxmltree::Node<'_, '_>, name: &str) -> bool {
    node.attribute(name)
        .is_some_and(|value| value.eq_ignore_ascii_case("true"))
}

fn parse_data_ref(node: roxmltree::Node<'_, '_>, slider_name: &str) -> SliderDataRef {
    // Preserve trailing spaces in OSD data names: TWB's `True Wasteland BodyShades `
    // is stored with a trailing space in both the OSP and the OSD key. Only
    // strip line breaks/indentation from multiline XML, never content spaces.
    let raw_text = node.text().unwrap_or("");
    let raw_text = if raw_text.contains('\n') || raw_text.contains('\r') {
        raw_text.trim()
    } else {
        raw_text.trim_start_matches(['\r', '\n', '\t'])
    };
    let raw = raw_text.replace('\\', "/");
    let target = node.attribute("target").unwrap_or("").to_owned();
    let local = node
        .attribute("local")
        .map(|value| value.eq_ignore_ascii_case("true"))
        .unwrap_or(false);
    let name = node
        .attribute("name")
        .map(str::to_owned)
        .unwrap_or_else(|| slider_name.to_owned());
    let (data_file, data_name) = match raw.rsplit_once('/') {
        Some((file, record)) if !record.is_empty() => (
            Some(file.to_owned()),
            if record.is_empty() { name.clone() } else { record.to_owned() },
        ),
        _ => (None, name.clone()),
    };
    SliderDataRef {
        name,
        target,
        local,
        data_file,
        data_name,
        raw,
    }
}

fn parse_slider(node: roxmltree::Node<'_, '_>, version: i32, gen_weights: bool) -> Slider {
    let name = node.attribute("name").unwrap_or("").to_owned();
    let data_tag = if version >= 1 { "Data" } else { "datafile" };
    let mut data = Vec::new();
    for child in node.children().filter(|c| c.is_element() && c.has_tag_name(data_tag)) {
        data.push(parse_data_ref(child, &name));
    }
    let default_attr = node
        .attribute("default")
        .and_then(|v| v.parse::<f32>().ok())
        .unwrap_or(0.0);
    let big_value = node.attribute("big").and_then(|v| v.parse::<f32>().ok());
    let small_value = node.attribute("small").and_then(|v| v.parse::<f32>().ok());
    // BodySlide reads `<big>/<small>` defaults for GenWeights sets and `<default>` otherwise.
    let default_value = if gen_weights {
        big_value.unwrap_or(default_attr)
    } else {
        default_attr
    };
    Slider {
        name,
        invert: node.attribute("invert").is_some_and(|v| v.eq_ignore_ascii_case("true")),
        hidden: attr_bool(node, "hidden"),
        zap: attr_bool(node, "zap"),
        clamp: attr_bool(node, "clamp"),
        uv: attr_bool(node, "uv"),
        default_value,
        data,
        big_value,
        small_value,
        zaptoggles: node
            .attribute("zaptoggles")
            .map(|value| {
                value
                    .split(';')
                    .map(|name| name.trim().to_owned())
                    .filter(|name| !name.is_empty())
                    .collect()
            })
            .unwrap_or_default(),
    }
}

fn parse_slider_set(node: roxmltree::Node<'_, '_>, version: i32) -> SliderSet {
    let shape_tag = if version >= 1 { "Shape" } else { "BaseShapeName" };
    let folder_tag = if version >= 1 { "DataFolder" } else { "SetFolder" };
    let name = node.attribute("name").unwrap_or("").to_owned();
    let child_text = |tag: &str| -> Option<String> {
        node.children()
            .find(|c| c.is_element() && c.has_tag_name(tag))
            .and_then(|c| c.text())
            .map(|t| t.trim().to_owned())
    };
    let data_folder = child_text(folder_tag).map(|v| normalize_rel(&v)).unwrap_or_default();
    let source_file = child_text("SourceFile").map(|v| normalize_rel(&v)).unwrap_or_default();
    let output_path = child_text("OutputPath").map(|v| normalize_rel(&v)).unwrap_or_default();
    let output_file_node = node
        .children()
        .find(|c| c.is_element() && c.has_tag_name("OutputFile"));
    let output_file = output_file_node
        .and_then(|c| c.text())
        .map(|t| t.trim().to_owned())
        .unwrap_or_default();
    let gen_weights = output_file_node
        .and_then(|c| c.attribute("GenWeights"))
        .map(|v| v.eq_ignore_ascii_case("true"))
        .unwrap_or(true);
    let prevent_morph_file = output_file_node
        .and_then(|c| c.attribute("PreventMorphFile"))
        .map(|v| v.eq_ignore_ascii_case("true"))
        .unwrap_or(false);
    let mut shapes = Vec::new();
    for shape_node in node.children().filter(|c| c.is_element() && c.has_tag_name(shape_tag)) {
        let shape_name = shape_node.text().unwrap_or("").trim().to_owned();
        if shape_name.is_empty() {
            continue;
        }
        let target = shape_node
            .attribute("target")
            .map(str::to_owned)
            .unwrap_or_else(|| shape_name.clone());
        let data_folder_attr = shape_node.attribute("DataFolder").map(normalize_rel);
        shapes.push(ShapeAttribute {
            name: shape_name,
            target,
            data_folder: data_folder_attr,
        });
    }
    let sliders = node
        .children()
        .filter(|c| c.is_element() && c.has_tag_name("Slider"))
        .map(|slider_node| parse_slider(slider_node, version, gen_weights))
        .collect();
    SliderSet {
        name,
        data_folder,
        source_file,
        output_path,
        output_file,
        gen_weights,
        prevent_morph_file,
        shapes,
        sliders,
    }
}

/// Parse a BodySlide project file (`.osp`, `<SliderSetInfo>`) or a legacy
/// SliderSet XML file. Returns all contained slider sets.
pub fn parse_slider_sets(xml: &str) -> Result<Vec<SliderSet>, StudioError> {
    let xml = xml.trim_start_matches('\u{feff}');
    let doc = roxmltree::Document::parse(xml)
        .map_err(|e| StudioError::Invalid(format!("invalid slider set XML: {e}")))?;
    let root = doc.root_element();
    let version = root.attribute("version").and_then(|v| v.parse::<i32>().ok()).unwrap_or(0);
    let mut sets = Vec::new();
    for node in root.descendants().filter(|n| n.is_element()) {
        if node.has_tag_name("SliderSet") || node.has_tag_name("SliderSetAddOn") {
            sets.push(parse_slider_set(node, version));
        }
    }
    if sets.is_empty() {
        // Maybe the root itself is a SliderSet-like file without a wrapper.
        if root.has_tag_name("SliderSetInfo") {
            return Err(StudioError::Invalid("no <SliderSet> elements found".to_owned()));
        }
    }
    Ok(sets)
}

pub fn parse_presets(xml: &str) -> Result<Vec<Preset>, StudioError> {
    let xml = xml.trim_start_matches('\u{feff}');
    let doc = roxmltree::Document::parse(xml)
        .map_err(|e| StudioError::Invalid(format!("invalid preset XML: {e}")))?;
    let mut presets = Vec::new();
    for node in doc
        .descendants()
        .filter(|n| n.is_element() && n.has_tag_name("Preset"))
    {
        let name = node.attribute("name").unwrap_or("").to_owned();
        let set = node.attribute("set").unwrap_or("").to_owned();
        let mut values = Vec::new();
        for slider in node
            .children()
            .filter(|c| c.is_element() && c.has_tag_name("SetSlider"))
        {
            let Some(slider_name) = slider.attribute("name") else {
                continue;
            };
            let value = slider
                .attribute("value")
                .and_then(|v| v.parse::<f32>().ok())
                .unwrap_or(0.0);
            let size = slider.attribute("size").unwrap_or("big").to_owned();
            values.push((slider_name.to_owned(), value, size));
        }
        presets.push(Preset { name, set, values });
    }
    Ok(presets)
}

pub fn parse_groups(xml: &str) -> Result<Vec<SliderGroup>, StudioError> {
    let xml = xml.trim_start_matches('\u{feff}');
    let doc = roxmltree::Document::parse(xml)
        .map_err(|e| StudioError::Invalid(format!("invalid group XML: {e}")))?;
    let mut groups = Vec::new();
    for node in doc
        .descendants()
        .filter(|n| n.is_element() && n.has_tag_name("Group"))
    {
        let name = node.attribute("name").unwrap_or("").to_owned();
        let members = node
            .children()
            .filter(|c| c.is_element() && c.has_tag_name("Member"))
            .filter_map(|c| c.attribute("name").map(str::to_owned))
            .collect();
        groups.push(SliderGroup { name, members });
    }
    Ok(groups)
}

/// Load all `.osp`/`.xml` slider sets from `<dir>/SliderSets`.
pub fn load_slider_sets(dir: &Path) -> Result<BTreeMap<String, SliderSet>, StudioError> {
    let sets_dir = dir.join("SliderSets");
    let mut out = BTreeMap::new();
    let entries = std::fs::read_dir(&sets_dir)
        .map_err(|e| StudioError::Io(format!("{}: {e}", sets_dir.display())))?;
    for entry in entries.flatten() {
        let path: PathBuf = entry.path();
        if !path.is_file() {
            continue;
        }
        let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase();
        if ext != "osp" && ext != "xml" {
            continue;
        }
        let text = std::fs::read_to_string(&path)
            .map_err(|e| StudioError::Io(format!("{}: {e}", path.display())))?;
        for set in parse_slider_sets(&text)? {
            out.insert(set.name.clone(), set);
        }
    }
    Ok(out)
}

pub fn load_presets(dir: &Path) -> Vec<Preset> {
    let mut out = Vec::new();
    let Ok(entries) = std::fs::read_dir(dir.join("SliderPresets")) else {
        return out;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_file()
            && path.extension().and_then(|e| e.to_str()).is_some_and(|e| e.eq_ignore_ascii_case("xml"))
            && let Ok(text) = std::fs::read_to_string(&path)
            && let Ok(presets) = parse_presets(&text)
        {
            out.extend(presets);
        }
    }
    out
}

/// Load presets from `<dir>/SliderPresets` plus extra preset XML files (e.g.
/// presets shipped by a mod archive). Extra files are validated and errors are
/// reported instead of silently ignoring them.
pub fn load_presets_with_files(dir: &Path, extra_files: &[PathBuf]) -> Result<Vec<Preset>, StudioError> {
    let mut out = load_presets(dir);
    for path in extra_files {
        let text = std::fs::read_to_string(path).map_err(|e| {
            StudioError::Io(format!("preset file {}: {e}", path.display()))
        })?;
        let presets = parse_presets(&text).map_err(|e| {
            StudioError::Invalid(format!("preset file {}: {e}", path.display()))
        })?;
        if presets.is_empty() {
            return Err(StudioError::Invalid(format!(
                "preset file {} contains no <Preset> entries",
                path.display()
            )));
        }
        out.extend(presets);
    }
    Ok(out)
}

fn xml_attr_escape(value: &str) -> String {
    value
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&apos;")
}

fn format_preset_value(value: f32) -> String {
    if value.is_finite() && value.fract() == 0.0 {
        format!("{value:.0}")
    } else {
        format!("{value}")
    }
}

/// Serialize presets to BodySlide-compatible `SliderPresets` XML.
pub fn presets_to_xml(presets: &[Preset]) -> String {
    let mut xml = String::from("<SliderPresets>\n");
    for preset in presets {
        xml.push_str(&format!(
            "    <Preset name=\"{}\" set=\"{}\">\n",
            xml_attr_escape(&preset.name),
            xml_attr_escape(&preset.set)
        ));
        for (name, value, size) in &preset.values {
            let size = if size.eq_ignore_ascii_case("small") { "small" } else { "big" };
            xml.push_str(&format!(
                "        <SetSlider name=\"{}\" size=\"{}\" value=\"{}\"/>\n",
                xml_attr_escape(name),
                size,
                format_preset_value(*value)
            ));
        }
        xml.push_str("    </Preset>\n");
    }
    xml.push_str("</SliderPresets>\n");
    xml
}

/// Write one or more presets to an XML file, creating parent directories.
pub fn write_presets_file(path: &Path, presets: &[Preset]) -> Result<(), StudioError> {
    if presets.is_empty() {
        return Err(StudioError::Invalid("no presets to write".to_owned()));
    }
    for preset in presets {
        if preset.name.trim().is_empty() {
            return Err(StudioError::Invalid("preset name is empty".to_owned()));
        }
    }
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::write(path, presets_to_xml(presets)).map_err(StudioError::from)
}

/// Safe file name for a preset saved under `<dir>/SliderPresets/<name>.xml`.
pub fn preset_save_path(dir: &Path, name: &str) -> PathBuf {
    let mut out = String::new();
    for ch in name.trim().chars() {
        if ch.is_ascii_alphanumeric() || matches!(ch, '.' | '-' | '_' | ' ') {
            out.push(ch);
        } else {
            out.push('_');
        }
    }
    let out = out.trim().trim_matches('.').trim();
    let base = if out.is_empty() { "Preset" } else { out };
    dir.join("SliderPresets").join(format!("{base}.xml"))
}

#[allow(clippy::items_after_test_module)]
#[cfg(test)]
mod tests {
    use super::*;

    const OSP: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<SliderSetInfo version="1">
  <SliderSet name="Test Body">
    <DataFolder>TestBody</DataFolder>
    <SourceFile>Body.nif</SourceFile>
    <OutputPath>Meshes\Actors</OutputPath>
    <OutputFile GenWeights="false">OutBody</OutputFile>
    <Shape target="Base">Base</Shape>
    <Slider name="Big" invert="false" default="0">
      <Data name="BigData" target="Base" local="true">Body.osd\BigData</Data>
    </Slider>
    <Slider name="Inverted" invert="true" default="100">
      <Data target="Base" local="true">Body.osd\InvData</Data>
    </Slider>
    <Slider name="Zap" default="100" hidden="true" zap="true">
      <Data target="Base" local="true">Body.osd\ZapData</Data>
    </Slider>
  </SliderSet>
</SliderSetInfo>"#;

    #[test]
    fn parses_osp_sets_sliders_and_data_refs() {
        let sets = parse_slider_sets(OSP).unwrap();
        assert_eq!(sets.len(), 1);
        let set = &sets[0];
        assert_eq!(set.name, "Test Body");
        assert_eq!(set.data_folder, "TestBody");
        assert_eq!(set.output_path, "Meshes/Actors");
        assert!(!set.gen_weights);
        assert_eq!(set.shapes[0].name, "Base");
        assert_eq!(set.shapes[0].target, "Base");
        assert_eq!(set.sliders.len(), 3);
        assert_eq!(set.sliders[0].data[0].data_file.as_deref(), Some("Body.osd"));
        assert_eq!(set.sliders[0].data[0].data_name, "BigData");
        assert!(set.sliders[1].invert);
        assert_eq!(set.sliders[1].data[0].data_name, "InvData");
        assert!(set.sliders[2].zap && set.sliders[2].hidden);
        assert_eq!(set.sliders[2].default_value, 100.0);

        let gen_xml = r#"<SliderSetInfo version="1">
          <SliderSet name="Weights Set">
            <DataFolder>W</DataFolder><SourceFile>Body.nif</SourceFile><OutputPath>Meshes</OutputPath>
            <OutputFile GenWeights="true">OutBody</OutputFile>
            <Shape target="Base">Base</Shape>
            <Slider name="Shape" big="30" small="10" default="0">
              <Data name="D" target="Base" local="true">Body.osd\D</Data>
            </Slider>
          </SliderSet></SliderSetInfo>"#;
        let sets = parse_slider_sets(gen_xml).unwrap();
        assert!(sets[0].gen_weights);
        assert_eq!(sets[0].sliders[0].default_value, 30.0);
        assert_eq!(sets[0].sliders[0].big_value, Some(30.0));
        assert_eq!(sets[0].sliders[0].small_value, Some(10.0));
    }

    #[test]
    fn preserves_trailing_spaces_in_osd_data_references() {
        let xml = r#"<SliderSetInfo version="1">
          <SliderSet name="TWB 3BBB Body">
            <DataFolder>TWB 3BBB Body</DataFolder><SourceFile>Body.nif</SourceFile>
            <OutputPath>Meshes</OutputPath><OutputFile>FemaleBody</OutputFile>
            <Shape target="True Wasteland Body" DataFolder="CBBE">TWB-3BBB</Shape>
            <Slider name="Shades " invert="false" default="0">
              <Data name="True Wasteland BodyShades " target="True Wasteland Body" local="true">The Wasteland Body.osd\True Wasteland BodyShades </Data>
            </Slider>
          </SliderSet></SliderSetInfo>"#;
        let sets = parse_slider_sets(xml).unwrap();
        assert_eq!(sets[0].sliders[0].name, "Shades ");
        assert_eq!(
            sets[0].sliders[0].data[0].data_name,
            "True Wasteland BodyShades "
        );
        assert_eq!(
            sets[0].sliders[0].data[0].data_file.as_deref(),
            Some("The Wasteland Body.osd")
        );
    }

    #[test]
    fn parses_presets() {
        let xml = r#"<SliderPresets>
          <Preset name="Curvy" set="Test Body">
            <Group name="Test"/>
            <SetSlider name="Big" size="big" value="25"/>
            <SetSlider name="Inverted" size="small" value="75"/>
          </Preset>
        </SliderPresets>"#;
        let presets = parse_presets(xml).unwrap();
        assert_eq!(presets.len(), 1);
        assert_eq!(presets[0].name, "Curvy");
        assert_eq!(presets[0].set, "Test Body");
        assert_eq!(presets[0].values[0], ("Big".to_owned(), 25.0, "big".to_owned()));
        assert_eq!(presets[0].values[1].1, 75.0);

        let written = presets_to_xml(&presets);
        let reparsed = parse_presets(&written).unwrap();
        assert_eq!(reparsed.len(), 1);
        assert_eq!(reparsed[0].name, "Curvy");
        assert_eq!(reparsed[0].values, presets[0].values);
        assert_eq!(preset_save_path(Path::new("/tmp/bs"), "Mijn: Preset!"), Path::new("/tmp/bs/SliderPresets/Mijn_ Preset_.xml"));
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

fn format_number(value: f32) -> String {
    if (value - value.round()).abs() < 1e-4 {
        format!("{}", value.round() as i64)
    } else {
        format!("{value}")
    }
}

/// Serialize slider sets into BodySlide `.osp` XML (`SliderSetInfo version="1"`).
pub fn slider_sets_to_xml(sets: &[SliderSet]) -> String {
    let mut xml = String::from("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<SliderSetInfo version=\"1\">\n");
    for set in sets {
        xml.push_str(&format!("  <SliderSet name=\"{}\">\n", xml_escape(&set.name)));
        xml.push_str(&format!("    <DataFolder>{}</DataFolder>\n", xml_escape(&set.data_folder)));
        xml.push_str(&format!("    <SourceFile>{}</SourceFile>\n", xml_escape(&set.source_file)));
        xml.push_str(&format!(
            "    <OutputPath>{}</OutputPath>\n",
            xml_escape(&set.output_path.replace('/', "\\"))
        ));
        xml.push_str(&format!(
            "    <OutputFile GenWeights=\"{}\" PreventMorphFile=\"{}\">{}</OutputFile>\n",
            set.gen_weights, set.prevent_morph_file, xml_escape(&set.output_file)
        ));
        for shape in &set.shapes {
            if let Some(folder) = &shape.data_folder {
                xml.push_str(&format!(
                    "    <Shape target=\"{}\" DataFolder=\"{}\">{}</Shape>\n",
                    xml_escape(&shape.target),
                    xml_escape(folder),
                    xml_escape(&shape.name)
                ));
            } else {
                xml.push_str(&format!(
                    "    <Shape target=\"{}\">{}</Shape>\n",
                    xml_escape(&shape.target),
                    xml_escape(&shape.name)
                ));
            }
        }
        for slider in &set.sliders {
            let mut attrs = format!(
                "name=\"{}\" invert=\"{}\" default=\"{}\"",
                xml_escape(&slider.name),
                slider.invert,
                format_number(slider.default_value)
            );
            if let Some(big) = slider.big_value {
                attrs.push_str(&format!(" big=\"{}\"", format_number(big)));
            }
            if let Some(small) = slider.small_value {
                attrs.push_str(&format!(" small=\"{}\"", format_number(small)));
            }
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
                let text = data_ref
                    .data_file
                    .as_deref()
                    .map(|file| format!("{file}\\{}", data_ref.data_name))
                    .unwrap_or_else(|| data_ref.raw.clone());
                xml.push_str(&format!(
                    "      <Data name=\"{}\" target=\"{}\" local=\"{}\">{}</Data>\n",
                    xml_escape(&data_ref.name),
                    xml_escape(&data_ref.target),
                    data_ref.local,
                    xml_escape(&text)
                ));
            }
            xml.push_str("    </Slider>\n");
        }
        xml.push_str("  </SliderSet>\n");
    }
    xml.push_str("</SliderSetInfo>\n");
    xml
}

pub fn write_slider_set_file(path: &Path, sets: &[SliderSet]) -> Result<(), StudioError> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::write(path, slider_sets_to_xml(sets))?;
    Ok(())
}

/// Find the `.osp`/`.xml` file under `<dir>/SliderSets` that contains a set with
/// this name (case-insensitive).
pub fn find_slider_set_file(dir: &Path, set_name: &str) -> Option<PathBuf> {
    let entries = std::fs::read_dir(dir.join("SliderSets")).ok()?;
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase();
        if ext != "osp" && ext != "xml" {
            continue;
        }
        if let Ok(text) = std::fs::read_to_string(&path)
            && let Ok(sets) = parse_slider_sets(&text)
            && sets.iter().any(|s| s.name.eq_ignore_ascii_case(set_name))
        {
            return Some(path);
        }
    }
    None
}
