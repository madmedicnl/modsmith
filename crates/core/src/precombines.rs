//! Precombines Baker integration and a read-only precombine impact audit.
//!
//! The integration manages an externally installed F4SE mod (Precombines Baker):
//! it detects its files, reads/writes its INI settings, reports known conflicts
//! and can start its Offline Baker through Proton. The audit is ModSmith's own
//! plugin scanner: it lists cell references changed, added or deleted by active
//! mods, which are the changes that can invalidate Fallout 4 precombines.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use flate2::read::ZlibDecoder;
use serde::{Deserialize, Serialize};

use crate::deploy;
use crate::error::{Error, Result};
use crate::games;
use crate::plugins::PluginsSyncOptions;
use crate::records;
use crate::store::{self, Store};

const RECORD_FLAG_COMPRESSED: u32 = 0x0004_0000;
const RECORD_FLAG_DELETED: u32 = 0x0000_0020;

fn u32_at(bytes: &[u8], offset: usize) -> Option<u32> {
    let slice = bytes.get(offset..offset + 4)?;
    Some(u32::from_le_bytes([slice[0], slice[1], slice[2], slice[3]]))
}

fn cstr(bytes: &[u8]) -> String {
    let end = bytes.iter().position(|byte| *byte == 0).unwrap_or(bytes.len());
    String::from_utf8_lossy(&bytes[..end]).into_owned()
}

fn text_payload(payload: &[u8]) -> Option<String> {
    let end = payload.iter().position(|byte| *byte == 0).unwrap_or(payload.len());
    let bytes = &payload[..end];
    if bytes.is_empty() {
        return None;
    }
    let printable = bytes
        .iter()
        .all(|byte| (0x20..0x7F).contains(byte) || *byte >= 0xA0);
    if !printable {
        return None;
    }
    Some(String::from_utf8_lossy(bytes).into_owned())
}

fn resolve_ci(base: &Path, relative: &str) -> Option<PathBuf> {
    let parts: Vec<&str> = relative
        .split('/')
        .filter(|part| !part.is_empty())
        .collect();
    if parts.is_empty() {
        return None;
    }
    let mut current = base.to_path_buf();
    for (index, part) in parts.iter().enumerate() {
        let entries = std::fs::read_dir(&current).ok()?;
        let mut exact = None;
        let mut fallback = None;
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if name == *part {
                exact = Some(entry.path());
                break;
            }
            if fallback.is_none() && name.eq_ignore_ascii_case(part) {
                fallback = Some(entry.path());
            }
        }
        current = exact.or(fallback)?;
        if index + 1 == parts.len() {
            return current.exists().then_some(current);
        }
        if !current.is_dir() {
            return None;
        }
    }
    None
}

fn display_opt(path: &Option<PathBuf>) -> Option<String> {
    path.as_ref().map(|path| path.display().to_string())
}

fn game_root_from_data(data_dir: &Path) -> PathBuf {
    if data_dir
        .file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| name.eq_ignore_ascii_case("data"))
    {
        data_dir
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_else(|| data_dir.to_path_buf())
    } else {
        data_dir.to_path_buf()
    }
}

/// One expected key/value pair of the Precombines Baker configuration.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub struct SettingSpec {
    pub name: &'static str,
    pub section: &'static str,
    pub key: &'static str,
    pub label: &'static str,
    pub kind: SettingKind,
    pub default: &'static str,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum SettingKind {
    Bool,
    BakeMode,
    PrevisQuality,
    CacheLocation,
    CacheFolder,
    Threads,
}

pub const SETTING_SPECS: [SettingSpec; 12] = [
    SettingSpec {
        name: "enabled",
        section: "General",
        key: "bEnabled",
        label: "Precombines Baker enabled",
        kind: SettingKind::Bool,
        default: "1",
    },
    SettingSpec {
        name: "status-overlay",
        section: "General",
        key: "bStatusOverlay",
        label: "Status overlay",
        kind: SettingKind::Bool,
        default: "0",
    },
    SettingSpec {
        name: "cache-location",
        section: "Cache",
        key: "iCacheLocation",
        label: "Cache location (0 game, 1 LocalAppData, 2 custom)",
        kind: SettingKind::CacheLocation,
        default: "0",
    },
    SettingSpec {
        name: "cache-folder",
        section: "Cache",
        key: "sCacheFolder",
        label: "Custom cache folder",
        kind: SettingKind::CacheFolder,
        default: "",
    },
    SettingSpec {
        name: "compress-files",
        section: "Cache",
        key: "bCompressFiles",
        label: "Compress cache files",
        kind: SettingKind::Bool,
        default: "1",
    },
    SettingSpec {
        name: "settlements",
        section: "Features",
        key: "bSettlements",
        label: "Merge player-built settlements",
        kind: SettingKind::Bool,
        default: "1",
    },
    SettingSpec {
        name: "bake-mode",
        section: "Pipeline",
        key: "iBakeMode",
        label: "Bake mode (0 in-game, 1 offline only)",
        kind: SettingKind::BakeMode,
        default: "0",
    },
    SettingSpec {
        name: "bake-previs",
        section: "Pipeline",
        key: "bBakePrevis",
        label: "Bake previs",
        kind: SettingKind::Bool,
        default: "1",
    },
    SettingSpec {
        name: "optimize-intact-cells",
        section: "Pipeline",
        key: "bOptimizeIntactCells",
        label: "Optimize intact cells",
        kind: SettingKind::Bool,
        default: "1",
    },
    SettingSpec {
        name: "bake-during-play",
        section: "Pipeline",
        key: "bBakeDuringPlay",
        label: "Bake during play",
        kind: SettingKind::Bool,
        default: "1",
    },
    SettingSpec {
        name: "previs-quality",
        section: "Pipeline",
        key: "iPrevisQuality",
        label: "Previs quality (0 Fast, 1 Exact, 2 Fast then Exact)",
        kind: SettingKind::PrevisQuality,
        default: "2",
    },
    SettingSpec {
        name: "previs-menu-threads",
        section: "Pipeline",
        key: "iPrevisMenuThreads",
        label: "Menu/Offline Baker threads (0 auto)",
        kind: SettingKind::Threads,
        default: "0",
    },
];

pub fn setting_spec(name: &str) -> Option<SettingSpec> {
    let needle = name.trim().to_ascii_lowercase();
    SETTING_SPECS.iter().copied().find(|spec| {
        spec.name.eq_ignore_ascii_case(&needle)
            || spec.key.eq_ignore_ascii_case(&needle)
            || spec.label.eq_ignore_ascii_case(&needle)
    })
}

fn normalize_setting(spec: SettingSpec, raw: &str) -> Result<String> {
    let value = raw.trim();
    match spec.kind {
        SettingKind::Bool => match value.to_ascii_lowercase().as_str() {
            "1" | "true" | "on" | "yes" | "enabled" => Ok("1".to_owned()),
            "0" | "false" | "off" | "no" | "disabled" => Ok("0".to_owned()),
            _ => Err(Error::Invalid(format!(
                "{} expects 0/1 (on/off), got '{}'",
                spec.name, raw
            ))),
        },
        SettingKind::BakeMode => match value {
            "0" | "1" => Ok(value.to_owned()),
            _ => Err(Error::Invalid(format!(
                "{} expects 0 (in-game) or 1 (offline only), got '{}'",
                spec.name, raw
            ))),
        },
        SettingKind::PrevisQuality => match value {
            "0" | "1" | "2" => Ok(value.to_owned()),
            "fast" => Ok("0".to_owned()),
            "exact" => Ok("1".to_owned()),
            "fast-then-exact" | "fast_then_exact" | "fastthenexact" => Ok("2".to_owned()),
            _ => Err(Error::Invalid(format!(
                "{} expects 0 (Fast), 1 (Exact) or 2 (Fast then Exact), got '{}'",
                spec.name, raw
            ))),
        },
        SettingKind::CacheLocation => match value.to_ascii_lowercase().as_str() {
            "0" | "game" => Ok("0".to_owned()),
            "1" | "localappdata" | "local" => Ok("1".to_owned()),
            "2" | "custom" => Ok("2".to_owned()),
            _ => Err(Error::Invalid(format!(
                "{} expects 0 (game), 1 (LocalAppData) or 2 (custom), got '{}'",
                spec.name, raw
            ))),
        },
        SettingKind::CacheFolder => {
            if value.contains(['\n', '\r']) {
                return Err(Error::Invalid(format!(
                    "{} cannot contain line breaks",
                    spec.name
                )));
            }
            if value.len() > 240 {
                return Err(Error::Invalid(format!(
                    "{} is too long (max 240 characters)",
                    spec.name
                )));
            }
            Ok(value.to_owned())
        }
        SettingKind::Threads => {
            let value: u32 = value.parse().map_err(|_| {
                Error::Invalid(format!(
                    "{} expects a whole number from 0 to 64, got '{}'",
                    spec.name, raw
                ))
            })?;
            if value > 64 {
                return Err(Error::Invalid(format!(
                    "{} must be between 0 and 64, got {value}",
                    spec.name
                )));
            }
            Ok(value.to_string())
        }
    }
}

fn parse_bool(raw: Option<&str>, default: bool) -> bool {
    match raw.map(|value| value.trim().to_ascii_lowercase()) {
        Some(value) if matches!(value.as_str(), "1" | "true" | "on" | "yes") => true,
        Some(value) if matches!(value.as_str(), "0" | "false" | "off" | "no") => false,
        _ => default,
    }
}

fn parse_u8(raw: Option<&str>, default: u8, max: u8) -> u8 {
    raw.and_then(|value| value.trim().parse::<u8>().ok())
        .filter(|value| *value <= max)
        .unwrap_or(default)
}

fn parse_u32(raw: Option<&str>, default: u32) -> u32 {
    raw.and_then(|value| value.trim().parse::<u32>().ok())
        .unwrap_or(default)
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PrecombineSettings {
    pub enabled: bool,
    pub status_overlay: bool,
    pub cache_location: u8,
    pub cache_folder: String,
    pub compress_files: bool,
    pub settlements: bool,
    pub bake_mode: u8,
    pub bake_previs: bool,
    pub optimize_intact_cells: bool,
    pub bake_during_play: bool,
    pub previs_quality: u8,
    pub previs_menu_threads: u32,
}

impl PrecombineSettings {
    /// Effective value formatted as it is written to RuntimeBaker.ini.
    pub fn value_for(&self, name: &str) -> Option<String> {
        let value = match name {
            "enabled" => (if self.enabled { "1" } else { "0" }).to_owned(),
            "status-overlay" => (if self.status_overlay { "1" } else { "0" }).to_owned(),
            "cache-location" => self.cache_location.to_string(),
            "cache-folder" => self.cache_folder.clone(),
            "compress-files" => (if self.compress_files { "1" } else { "0" }).to_owned(),
            "settlements" => (if self.settlements { "1" } else { "0" }).to_owned(),
            "bake-mode" => self.bake_mode.to_string(),
            "bake-previs" => (if self.bake_previs { "1" } else { "0" }).to_owned(),
            "optimize-intact-cells" => (if self.optimize_intact_cells { "1" } else { "0" }).to_owned(),
            "bake-during-play" => (if self.bake_during_play { "1" } else { "0" }).to_owned(),
            "previs-quality" => self.previs_quality.to_string(),
            "previs-menu-threads" => self.previs_menu_threads.to_string(),
            _ => return None,
        };
        Some(value)
    }
}

impl Default for PrecombineSettings {
    fn default() -> Self {
        Self {
            enabled: true,
            status_overlay: false,
            cache_location: 0,
            cache_folder: String::new(),
            compress_files: true,
            settlements: true,
            bake_mode: 0,
            bake_previs: true,
            optimize_intact_cells: true,
            bake_during_play: true,
            previs_quality: 2,
            previs_menu_threads: 0,
        }
    }
}

/// Parse the effective value of a key from one INI-ish file (last match wins).
fn ini_get(path: &Path, section: &str, key: &str) -> Option<String> {
    let text = std::fs::read_to_string(path).ok()?;
    let mut current = String::new();
    let mut found = None;
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with(';') || trimmed.starts_with('#') {
            continue;
        }
        if let Some(rest) = trimmed.strip_prefix('[').and_then(|rest| rest.strip_suffix(']')) {
            current = rest.trim().to_owned();
            continue;
        }
        if !current.eq_ignore_ascii_case(section) {
            continue;
        }
        if let Some((left, right)) = trimmed.split_once('=')
            && left.trim().eq_ignore_ascii_case(key)
        {
            found = Some(right.trim().to_owned());
        }
    }
    found
}

fn effective_raw(plugin_ini: &Path, mcm_settings: Option<&Path>, spec: SettingSpec) -> Option<String> {
    if let Some(mcm) = mcm_settings
        && let Some(value) = ini_get(mcm, spec.section, spec.key)
    {
        return Some(value);
    }
    ini_get(plugin_ini, spec.section, spec.key)
}

fn settings_from_files(plugin_ini: &Path, mcm_settings: Option<&Path>) -> PrecombineSettings {
    let raw = |spec: SettingSpec| effective_raw(plugin_ini, mcm_settings, spec);
    let defaults = PrecombineSettings::default();
    PrecombineSettings {
        enabled: parse_bool(raw(SETTING_SPECS[0]).as_deref(), defaults.enabled),
        status_overlay: parse_bool(raw(SETTING_SPECS[1]).as_deref(), defaults.status_overlay),
        cache_location: parse_u8(raw(SETTING_SPECS[2]).as_deref(), defaults.cache_location, 2),
        cache_folder: raw(SETTING_SPECS[3]).unwrap_or_default().trim().to_owned(),
        compress_files: parse_bool(raw(SETTING_SPECS[4]).as_deref(), defaults.compress_files),
        settlements: parse_bool(raw(SETTING_SPECS[5]).as_deref(), defaults.settlements),
        bake_mode: parse_u8(raw(SETTING_SPECS[6]).as_deref(), defaults.bake_mode, 1),
        bake_previs: parse_bool(raw(SETTING_SPECS[7]).as_deref(), defaults.bake_previs),
        optimize_intact_cells: parse_bool(
            raw(SETTING_SPECS[8]).as_deref(),
            defaults.optimize_intact_cells,
        ),
        bake_during_play: parse_bool(raw(SETTING_SPECS[9]).as_deref(), defaults.bake_during_play),
        previs_quality: parse_u8(
            raw(SETTING_SPECS[10]).as_deref(),
            defaults.previs_quality,
            2,
        ),
        previs_menu_threads: parse_u32(
            raw(SETTING_SPECS[11]).as_deref(),
            defaults.previs_menu_threads,
        ),
    }
}

/// Replace/add a key in an INI text while keeping comments, sections and
/// unrelated lines untouched. Returns true when the text changed.
fn ini_set_text(text: &str, section: &str, key: &str, value: &str) -> (String, bool) {
    let newline = if text.contains("\r\n") { "\r\n" } else { "\n" };
    let trailing_newline = text.ends_with('\n');
    let mut lines: Vec<String> = text
        .split('\n')
        .map(|line| line.strip_suffix('\r').unwrap_or(line).to_owned())
        .collect();
    if trailing_newline && lines.last().is_some_and(|line| line.is_empty()) {
        lines.pop();
    }
    let mut current = String::new();
    let mut section_found = false;
    let mut key_found = false;
    for line in &mut lines {
        let trimmed = line.trim();
        if trimmed.starts_with(';') || trimmed.starts_with('#') {
            continue;
        }
        if let Some(rest) = trimmed.strip_prefix('[').and_then(|rest| rest.strip_suffix(']')) {
            current = rest.trim().to_owned();
            if current.eq_ignore_ascii_case(section) {
                section_found = true;
            }
            continue;
        }
        if current.eq_ignore_ascii_case(section)
            && let Some((left, _)) = trimmed.split_once('=')
            && left.trim().eq_ignore_ascii_case(key)
        {
            let prefix_len = line.len() - line.trim_start().len();
            let prefix = &line[..prefix_len];
            let left_trimmed_end = left.trim_end();
            *line = format!("{prefix}{left_trimmed_end}={value}");
            key_found = true;
        }
    }
    if !key_found {
        if section_found {
            // Insert after the last non-empty line of the target section.
            let mut insert_at = lines.len();
            let mut in_section = false;
            for (index, line) in lines.iter().enumerate() {
                let trimmed = line.trim();
                if let Some(rest) = trimmed.strip_prefix('[').and_then(|rest| rest.strip_suffix(']')) {
                    if in_section {
                        insert_at = index;
                        while insert_at > 0 && lines[insert_at - 1].trim().is_empty() {
                            insert_at -= 1;
                        }
                        break;
                    }
                    in_section = rest.trim().eq_ignore_ascii_case(section);
                }
            }
            lines.insert(insert_at, format!("{key}={value}"));
        } else {
            if !lines.is_empty() && lines.last().is_some_and(|line| !line.trim().is_empty()) {
                lines.push(String::new());
            }
            lines.push(format!("[{section}]"));
            lines.push(format!("{key}={value}"));
        }
    }
    let mut out = lines.join(newline);
    if trailing_newline || out.is_empty() {
        out.push_str(newline);
    }
    let changed = out != text;
    (out, changed)
}

fn write_ini_with_backup(path: &Path, text: &str) -> Result<Option<PathBuf>> {
    let parent = path
        .parent()
        .ok_or_else(|| Error::Invalid("INI path has no parent folder".to_owned()))?;
    std::fs::create_dir_all(parent)?;
    let backup = if path.is_file() {
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|value| value.as_secs())
            .unwrap_or(0);
        let backup = path.with_extension(format!("ini.modsmith.bak-{stamp}"));
        std::fs::copy(path, &backup)?;
        Some(backup)
    } else {
        None
    };
    let tmp = path.with_extension(format!(
        "ini.modsmith.tmp-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|value| value.as_nanos())
            .unwrap_or(0)
    ));
    std::fs::write(&tmp, text)?;
    std::fs::rename(&tmp, path)?;
    Ok(backup)
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PrecombineConfigChange {
    pub setting: String,
    pub section: String,
    pub key: String,
    pub previous: Option<String>,
    pub value: String,
    pub changed: bool,
    pub plugin_ini: String,
    pub mcm_settings: Option<String>,
    pub backup: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PrecombineToolPaths {
    pub data_dir: String,
    pub game_root: String,
    pub dll: Option<String>,
    pub offline_exe: Option<String>,
    pub ini: Option<String>,
    pub mcm_config: Option<String>,
    pub mcm_settings: Option<String>,
    pub f4se_loader: Option<String>,
    pub installed: bool,
    pub complete: bool,
    pub version: Option<String>,
    pub cache_dir: String,
    pub cache_exists: bool,
}

fn extract_version(text: &str) -> Option<String> {
    // Look for "Precombines Baker X.Y.Z" / "Runtime Baker X.Y.Z".
    let lower = text.to_ascii_lowercase();
    for needle in ["precombines baker ", "runtime baker "] {
        if let Some(pos) = lower.find(needle) {
            let rest = &text[pos + needle.len()..];
            let version: String = rest
                .chars()
                .take_while(|ch| ch.is_ascii_digit() || *ch == '.')
                .collect::<String>()
                .trim_end_matches('.')
                .to_owned();
            if version.matches('.').count() >= 1 {
                return Some(version);
            }
        }
    }
    None
}

fn read_version(paths: &PrecombineToolPaths) -> Option<String> {
    if let Some(config) = paths.mcm_config.as_deref()
        && let Ok(text) = std::fs::read_to_string(config)
        && let Some(version) = extract_version(&text)
    {
        return Some(version);
    }
    if let Some(ini) = paths.ini.as_deref()
        && let Ok(text) = std::fs::read_to_string(ini)
    {
        return extract_version(&text.lines().take(5).collect::<Vec<_>>().join("\n"));
    }
    None
}

fn local_appdata_runtime_baker(prefix: Option<&Path>) -> Option<PathBuf> {
    let prefix = prefix?;
    let local = games::fo4_local_appdata_dir(prefix)
        .parent()
        .map(Path::to_path_buf)?;
    Some(local.join("RuntimeBaker"))
}

fn expand_cache_folder(raw: &str, prefix: Option<&Path>) -> (String, Option<String>) {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return (String::new(), Some("iCacheLocation=2 but sCacheFolder is empty".to_owned()));
    }
    let local_appdata = local_appdata_runtime_baker(prefix)
        .and_then(|path| path.parent().map(Path::to_path_buf));
    let mut expanded = trimmed.to_owned();
    if expanded.to_ascii_lowercase().contains("%localappdata%") {
        if let Some(local_appdata) = &local_appdata {
            expanded = replace_case_insensitive(
                &expanded,
                "%LOCALAPPDATA%",
                &local_appdata.display().to_string(),
            );
        } else {
            return (
                expanded,
                Some("cannot resolve %LOCALAPPDATA% (Pass --prefix-path or configure the prefix)".to_owned()),
            );
        }
    }
    if expanded.contains('%') {
        let mut warning = None;
        for token in ["%MO2%", "%VORTEX%"] {
            if expanded.to_ascii_lowercase().contains(&token.to_ascii_lowercase()) {
                warning = Some(format!(
                    "cache folder uses {token}, which ModSmith cannot resolve outside Mod Organizer 2/Vortex"
                ));
            }
        }
        if warning.is_none() {
            warning = Some(format!(
                "cache folder contains an unresolved environment variable: {expanded}"
            ));
        }
        return (expanded, warning);
    }
    if expanded.chars().nth(1) == Some(':') {
        return (
            expanded.clone(),
            Some(format!(
                "cache folder is a Windows path; inspect it from Windows/Proton: {expanded}"
            )),
        );
    }
    (expanded, None)
}

fn replace_case_insensitive(text: &str, needle: &str, replacement: &str) -> String {
    let lower = text.to_ascii_lowercase();
    let needle_lower = needle.to_ascii_lowercase();
    if let Some(pos) = lower.find(&needle_lower) {
        let mut out = String::new();
        out.push_str(&text[..pos]);
        out.push_str(replacement);
        out.push_str(&text[pos + needle.len()..]);
        out
    } else {
        text.to_owned()
    }
}

fn resolve_cache_dir(settings: &PrecombineSettings, game_root: &Path, prefix: Option<&Path>) -> (String, bool, Option<String>) {
    match settings.cache_location {
        1 => {
            if let Some(path) = local_appdata_runtime_baker(prefix) {
                let exists = path.is_dir();
                (path.display().to_string(), exists, None)
            } else {
                (
                    "%LOCALAPPDATA%\\RuntimeBaker".to_owned(),
                    false,
                    Some("cannot resolve prefix for iCacheLocation=1 (%LOCALAPPDATA%\\RuntimeBaker)".to_owned()),
                )
            }
        }
        2 => {
            let (expanded, warning) = expand_cache_folder(&settings.cache_folder, prefix);
            let exists = !expanded.is_empty()
                && !expanded.contains('%')
                && expanded.chars().nth(1) != Some(':')
                && Path::new(&expanded).is_dir();
            (expanded, exists, warning)
        }
        _ => {
            let primary = game_root.join("Runtime Baker Cache");
            if primary.is_dir() {
                return (primary.display().to_string(), true, None);
            }
            if let Some(fallback) = local_appdata_runtime_baker(prefix)
                && fallback.is_dir()
            {
                return (
                    fallback.display().to_string(),
                    true,
                    Some(format!(
                        "game-folder cache not found; using fallback {}",
                        fallback.display()
                    )),
                );
            }
            (primary.display().to_string(), false, None)
        }
    }
}

/// Detect the installed Precombines Baker files and read its effective settings.
pub fn detect_tool(
    data_dir: &Path,
    game_root: &Path,
    prefix: Option<&Path>,
) -> (PrecombineToolPaths, PrecombineSettings) {
    let dll = resolve_ci(data_dir, "F4SE/Plugins/RuntimeBaker.dll").filter(|path| path.is_file());
    let offline_exe = resolve_ci(
        data_dir,
        "F4SE/Plugins/RuntimeBaker/RuntimeBakerOffline.exe",
    )
    .filter(|path| path.is_file());
    let ini = resolve_ci(data_dir, "F4SE/Plugins/RuntimeBaker.ini").filter(|path| path.is_file());
    let mcm_config = resolve_ci(data_dir, "MCM/Config/RuntimeBaker/config.json")
        .filter(|path| path.is_file());
    let mcm_settings = resolve_ci(data_dir, "MCM/Settings/RuntimeBaker.ini")
        .filter(|path| path.is_file());
    let f4se_loader = resolve_ci(game_root, "f4se_loader.exe").filter(|path| path.is_file());
    let settings = match ini.as_deref() {
        Some(ini_path) => settings_from_files(ini_path, mcm_settings.as_deref()),
        None => PrecombineSettings::default(),
    };
    let (cache_dir, cache_exists, cache_warning) =
        resolve_cache_dir(&settings, game_root, prefix);
    let installed = dll.is_some() || offline_exe.is_some() || ini.is_some();
    let complete = dll.is_some() && offline_exe.is_some() && ini.is_some();
    let mut paths = PrecombineToolPaths {
        data_dir: data_dir.display().to_string(),
        game_root: game_root.display().to_string(),
        dll: display_opt(&dll),
        offline_exe: display_opt(&offline_exe),
        ini: display_opt(&ini),
        mcm_config: display_opt(&mcm_config),
        mcm_settings: display_opt(&mcm_settings),
        f4se_loader: display_opt(&f4se_loader),
        installed,
        complete,
        version: None,
        cache_dir,
        cache_exists,
    };
    paths.version = read_version(&paths);
    // Cache resolution warnings are surfaced by status_report; keep this helper
    // warning-free by deriving them again there.
    let _ = cache_warning;
    (paths, settings)
}

fn collect_active_plugin_names(store: &Store, profile_name: &str) -> Result<Vec<String>> {
    let profile = store.load_profile(profile_name)?;
    let mut names = BTreeSet::new();
    for mod_id in &profile.mods {
        let Ok(record) = store.load_mod(mod_id) else {
            continue;
        };
        for file in &record.files {
            let Some(name) = Path::new(&file.path)
                .file_name()
                .and_then(|name| name.to_str())
            else {
                continue;
            };
            let lower = name.to_ascii_lowercase();
            if lower.ends_with(".esp") || lower.ends_with(".esm") || lower.ends_with(".esl") {
                names.insert(name.to_owned());
            }
        }
    }
    Ok(names.into_iter().collect())
}

fn known_compat_findings(names: &[String]) -> (Vec<String>, Vec<String>) {
    let mut warnings = BTreeSet::new();
    let mut notes = BTreeSet::new();
    for name in names {
        let lower = name.to_ascii_lowercase();
        if lower == "prp.esp"
            || (lower.starts_with("prp") && lower.ends_with(".esp"))
        {
            warnings.insert(format!(
                "{name}: Precombines Baker replaces PRP; disable PRP.esp and keep only PPF.esm if you want its base-game mesh/flicker fixes"
            ));
        }
        if lower.contains("broc")
            || lower.contains("cbro")
            || lower.contains("room bounds")
            || lower.contains("roombounds")
        {
            warnings.insert(format!(
                "{name}: BROC/CBRO/Room Bounds and Portals is listed as incompatible with Precombines Baker; disable it"
            ));
        }
        if lower.contains("guardian") || lower.contains("runtime breaker") {
            warnings.insert(format!(
                "{name}: Precombine/Previs Guardian or Runtime Breaker is no longer needed with Precombines Baker; remove it"
            ));
        } else if lower.contains("no previs") || lower.contains("noprevis") {
            warnings.insert(format!(
                "{name}: Previs/Precombine removal mod is listed as incompatible with Precombines Baker"
            ));
        }
        if lower.contains("scrap everything") || lower.contains("spring cleaning") {
            notes.insert(format!(
                "{name}: supported; rebuilt settlement cells leave scrappable objects out"
            ));
        }
    }
    (warnings.into_iter().collect(), notes.into_iter().collect())
}

/// Deployment readiness for the Offline Baker: the manifest must match the
/// current profile fingerprint. Unlike Play's strict check this tolerates a
/// stale, user-modified managed file that deploy deliberately kept (for example
/// a customized MCM settings file) because it does not affect the baked cells.
fn baker_deployment_ready(
    store: &Store,
    profile_name: &str,
    profile: &crate::store::Profile,
    game_path: Option<&Path>,
) -> bool {
    let Ok(Some(install)) = games::detect_fo4(game_path) else {
        return false;
    };
    let Ok(data_dir) = std::fs::canonicalize(&install.data_dir) else {
        return false;
    };
    let Ok(Some(manifest)) = deploy::load_manifest(store, profile_name) else {
        return false;
    };
    if manifest.profile != profile.name || manifest.game != profile.game {
        return false;
    }
    let Ok(manifest_dir) = std::fs::canonicalize(&manifest.data_dir) else {
        return false;
    };
    if manifest_dir != data_dir || !manifest.generated_files.is_empty() {
        return false;
    }
    let Some(stored) = manifest.profile_fingerprint.as_deref() else {
        return false;
    };
    match deploy::profile_fingerprint(store, profile) {
        Ok(current) => stored == current,
        Err(_) => false,
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PrecombineStatusReport {
    pub profile: String,
    pub game: String,
    pub paths: PrecombineToolPaths,
    pub settings: PrecombineSettings,
    pub deployment_current: bool,
    pub mcm_overrides_ini: Vec<String>,
    pub warnings: Vec<String>,
    pub notes: Vec<String>,
}

/// State file listing store mods generated by ModSmith's internal precombine
/// builder. Used to make the choice between internal precombines and
/// Precombines Baker runtime explicit and prevent silent coexistence.
fn internal_precombine_state_path(store: &Store) -> PathBuf {
    store
        .root()
        .join("state")
        .join("precombines_internal_mods.json")
}

pub fn internal_precombine_mod_ids(store: &Store) -> Vec<String> {
    let path = internal_precombine_state_path(store);
    let text = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(_) => return Vec::new(),
    };
    let mut ids: Vec<String> = serde_json::from_str(&text).unwrap_or_default();
    ids.sort();
    ids.dedup();
    ids
}

pub fn register_internal_precombine_mod(store: &Store, mod_id: &str) -> Result<()> {
    let mut ids = internal_precombine_mod_ids(store);
    if !ids.iter().any(|id| id == mod_id) {
        ids.push(mod_id.to_owned());
        ids.sort();
        store::write_json_atomic(&internal_precombine_state_path(store), &ids)?;
    }
    Ok(())
}

/// Internal precombine mods from the store that are enabled in this profile.
pub fn enabled_internal_precombine_mods(
    store: &Store,
    profile_name: &str,
) -> Result<Vec<(String, String)>> {
    let profile = store.load_profile(profile_name)?;
    let mut out = Vec::new();
    for id in internal_precombine_mod_ids(store) {
        if !profile.mods.iter().any(|enabled| enabled == &id) {
            continue;
        }
        let name = store
            .load_mod(&id)
            .map(|record| record.name)
            .unwrap_or_else(|_| id.clone());
        out.push((id, name));
    }
    Ok(out)
}

pub fn status_report(
    store: &Store,
    profile_name: &str,
    game_path: Option<&Path>,
    prefix_override: Option<&Path>,
) -> Result<PrecombineStatusReport> {
    let profile = store.load_profile(profile_name)?;
    if profile.game != "fo4" {
        return Err(Error::Invalid(format!(
            "Precombines Baker is Fallout 4 only (profile '{}' is '{}')",
            profile_name, profile.game
        )));
    }
    let install = games::detect_fo4(game_path)?
        .ok_or_else(|| Error::NotFound("Fallout 4 install not found".to_owned()))?;
    let data_dir = PathBuf::from(&install.data_dir);
    let game_root = game_root_from_data(&data_dir);
    let prefix = prefix_override
        .map(Path::to_path_buf)
        .or_else(|| install.prefix_dir.as_ref().map(PathBuf::from));
    let (paths, settings) = detect_tool(&data_dir, &game_root, prefix.as_deref());
    let mut warnings = Vec::new();
    let mut notes = Vec::new();
    if paths.dll.is_none() {
        warnings.push(format!(
            "RuntimeBaker.dll not found under {}/F4SE/Plugins",
            data_dir.display()
        ));
    }
    if paths.offline_exe.is_none() {
        warnings.push(format!(
            "RuntimeBakerOffline.exe not found under {}/F4SE/Plugins/RuntimeBaker",
            data_dir.display()
        ));
    }
    if paths.ini.is_none() {
        warnings.push(format!(
            "RuntimeBaker.ini not found under {}/F4SE/Plugins",
            data_dir.display()
        ));
    }
    if paths.f4se_loader.is_none() {
        warnings.push(format!(
            "f4se_loader.exe not found in {}; Precombines Baker needs F4SE",
            game_root.display()
        ));
    }
    if !paths.installed {
        notes.push(
            "Install Precombines Baker (Nexus Fallout 4 mod 111987) or copy its F4SE folder into Data first"
                .to_owned(),
        );
    }
    let (cache_dir, cache_exists, cache_warning) =
        resolve_cache_dir(&settings, &game_root, prefix.as_deref());
    let mut paths = paths;
    paths.cache_dir = cache_dir;
    paths.cache_exists = cache_exists;
    if let Some(warning) = cache_warning {
        warnings.push(warning);
    }
    if paths.installed && settings.cache_location == 0 && !cache_exists {
        notes.push(format!(
            "Runtime Baker Cache not found yet ({})",
            paths.cache_dir
        ));
    }
    if paths.installed {
        if settings.enabled {
            notes.push("runtime plugin bEnabled=1 (Precombines Baker active in game)".to_owned());
        } else {
            notes.push("runtime plugin bEnabled=0 (Precombines Baker disabled in game)".to_owned());
        }
        if settings.bake_mode == 1 {
            notes.push(
                "iBakeMode=1: in-game baking of the load order is off; run the Offline Baker after load-order changes"
                    .to_owned(),
            );
        }
    }
    let mut mcm_overrides_ini = Vec::new();
    if let (Some(ini), Some(mcm)) = (paths.ini.as_deref(), paths.mcm_settings.as_deref()) {
        let ini_path = PathBuf::from(ini);
        let mcm_path = PathBuf::from(mcm);
        for spec in SETTING_SPECS {
            let ini_value = ini_get(&ini_path, spec.section, spec.key);
            let mcm_value = ini_get(&mcm_path, spec.section, spec.key);
            if mcm_value.is_some() && mcm_value != ini_value {
                mcm_overrides_ini.push(format!("{}.{}", spec.section, spec.key));
            }
        }
        if !mcm_overrides_ini.is_empty() {
            warnings.push(format!(
                "MCM settings override RuntimeBaker.ini keys: {} (ModSmith updates both files when you change a setting)",
                mcm_overrides_ini.join(", ")
            ));
        }
    }
    let active_plugins = collect_active_plugin_names(store, profile_name)?;
    let (compat_warnings, compat_notes) = known_compat_findings(&active_plugins);
    warnings.extend(compat_warnings);
    notes.extend(compat_notes);
    let deployment_current = baker_deployment_ready(store, profile_name, &profile, game_path);
    if !deployment_current {
        notes.push(
            "profile deployment is not current; deploy before running the Offline Baker"
                .to_owned(),
        );
    }
    if settings.enabled {
        let internal = enabled_internal_precombine_mods(store, profile_name)?;
        if !internal.is_empty() {
            let names = internal
                .iter()
                .map(|(_, name)| name.as_str())
                .collect::<Vec<_>>()
                .join(", ");
            warnings.push(format!(
                "EXCLUSIVE CHOICE: Precombines Baker runtime is enabled (bEnabled=1) while ModSmith internal precombine mods are enabled in profile '{}': {}. Use one system only: set Precombines Baker enabled=0 (or disable its mod), or disable the internal precombine mods. Do not run both together.",
                profile_name, names
            ));
        }
    }
    Ok(PrecombineStatusReport {
        profile: profile_name.to_owned(),
        game: profile.game,
        paths,
        settings: settings.clone(),
        deployment_current,
        mcm_overrides_ini,
        warnings,
        notes,
    })
}

fn update_ini_file(path: &Path, spec: SettingSpec, value: &str) -> Result<(bool, Option<PathBuf>)> {
    let text = std::fs::read_to_string(path)?;
    let (new_text, changed) = ini_set_text(&text, spec.section, spec.key, value);
    if !changed {
        return Ok((false, None));
    }
    let backup = write_ini_with_backup(path, &new_text)?;
    Ok((true, backup))
}

/// Change one Precombines Baker setting. Writes the plugin INI (and an existing
/// MCM Settings override file when it contains the same section/key).
#[allow(clippy::too_many_arguments)]
pub fn set_setting(
    store: &Store,
    profile_name: &str,
    setting: &str,
    raw_value: &str,
    game_path: Option<&Path>,
    prefix_override: Option<&Path>,
    dry_run: bool,
    yes: bool,
) -> Result<PrecombineConfigChange> {
    let spec = setting_spec(setting)
        .ok_or_else(|| Error::Invalid(format!("unknown Precombines Baker setting '{setting}'")))?;
    let value = normalize_setting(spec, raw_value)?;
    if !dry_run && !yes {
        return Err(Error::Invalid(
            "refusing to edit RuntimeBaker.ini without --yes (or use --dry-run)".to_owned(),
        ));
    }
    let profile = store.load_profile(profile_name)?;
    if profile.game != "fo4" {
        return Err(Error::Invalid(format!(
            "Precombines Baker is Fallout 4 only (profile '{}' is '{}')",
            profile_name, profile.game
        )));
    }
    if spec.name == "enabled" && value == "1" {
        let internal = enabled_internal_precombine_mods(store, profile_name)?;
        if !internal.is_empty() {
            let names = internal
                .iter()
                .map(|(_, name)| name.as_str())
                .collect::<Vec<_>>()
                .join(", ");
            return Err(Error::Invalid(format!(
                "cannot enable Precombines Baker runtime while ModSmith internal precombine mods are enabled in profile '{}': {}. Choose one system: disable those internal precombine mods first, or keep Precombines Baker disabled and use ModSmith's internal precombine builder.",
                profile_name, names
            )));
        }
    }
    let install = games::detect_fo4(game_path)?
        .ok_or_else(|| Error::NotFound("Fallout 4 install not found".to_owned()))?;
    let data_dir = PathBuf::from(&install.data_dir);
    let game_root = game_root_from_data(&data_dir);
    let prefix = prefix_override
        .map(Path::to_path_buf)
        .or_else(|| install.prefix_dir.as_ref().map(PathBuf::from));
    let (paths, _) = detect_tool(&data_dir, &game_root, prefix.as_deref());
    let ini = paths
        .ini
        .as_deref()
        .ok_or_else(|| Error::NotFound("RuntimeBaker.ini not found; install Precombines Baker first".to_owned()))?;
    let previous_raw = effective_raw(
        Path::new(ini),
        paths.mcm_settings.as_deref().map(Path::new),
        spec,
    );
    let mut changed = false;
    let mut backup = None;
    let mut mcm_settings_written = None;
    if !dry_run {
        let (plugin_changed, plugin_backup) = update_ini_file(Path::new(ini), spec, &value)?;
        changed |= plugin_changed;
        backup = plugin_backup;
        if let Some(mcm) = paths.mcm_settings.as_deref() {
            let mcm_path = Path::new(mcm);
            if ini_get(mcm_path, spec.section, spec.key).is_some() {
                let (mcm_changed, mcm_backup) = update_ini_file(mcm_path, spec, &value)?;
                changed |= mcm_changed;
                if backup.is_none() {
                    backup = mcm_backup;
                }
                mcm_settings_written = Some(mcm.to_owned());
            }
        }
    } else {
        let text = std::fs::read_to_string(ini)?;
        let (new_text, plugin_changed) = ini_set_text(&text, spec.section, spec.key, &value);
        changed |= plugin_changed;
        if let Some(mcm) = paths.mcm_settings.as_deref() {
            let text = std::fs::read_to_string(mcm)?;
            let (new_text, mcm_changed) = ini_set_text(&text, spec.section, spec.key, &value);
            let _ = new_text;
            changed |= mcm_changed;
            mcm_settings_written = Some(mcm.to_owned());
        }
        let _ = new_text;
    }
    Ok(PrecombineConfigChange {
        setting: spec.name.to_owned(),
        section: spec.section.to_owned(),
        key: spec.key.to_owned(),
        previous: previous_raw,
        value,
        changed,
        plugin_ini: ini.to_owned(),
        mcm_settings: mcm_settings_written,
        backup: backup.map(|path| path.display().to_string()),
    })
}

#[derive(Debug, Clone, Default)]
pub struct OfflineBakerOptions {
    pub game_path: Option<PathBuf>,
    pub prefix_path: Option<PathBuf>,
    pub proton_script: Option<PathBuf>,
    pub dry_run: bool,
    pub yes: bool,
    pub wait: bool,
    pub args: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OfflineBakerReport {
    pub profile: String,
    pub game: String,
    pub exe: String,
    pub args: Vec<String>,
    pub cwd: String,
    pub env: BTreeMap<String, String>,
    pub runner: String,
    pub display: String,
    pub dry_run: bool,
    pub deployment_current: bool,
    pub launched: bool,
    pub detached: bool,
    pub exit_code: Option<i32>,
    pub success: bool,
    pub output: String,
    pub warnings: Vec<String>,
}

fn compat_data_from_prefix(prefix: &Path) -> PathBuf {
    let is_compat_root = prefix
        .file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| name.eq_ignore_ascii_case("pfx"));
    if is_compat_root {
        prefix.parent().map(Path::to_path_buf).unwrap_or_else(|| prefix.to_path_buf())
    } else if prefix.join("pfx").is_dir() {
        prefix.to_path_buf()
    } else {
        prefix.parent().map(Path::to_path_buf).unwrap_or_else(|| prefix.to_path_buf())
    }
}

fn find_steam_compat_data(app_id: &str) -> Option<PathBuf> {
    for library in games::steam_libraries() {
        let candidate = library
            .join("steamapps")
            .join("compatdata")
            .join(app_id);
        if candidate.join("pfx").is_dir() {
            return Some(candidate);
        }
    }
    None
}

fn shell_quote_arg(text: &str) -> String {
    if !text.is_empty()
        && text.chars().all(|ch| {
            ch.is_ascii_alphanumeric()
                || matches!(ch, '_' | '-' | '.' | '/' | ':' | '=' | '+' | '@' | '%' | ',')
        })
    {
        return text.to_owned();
    }
    format!("'{}'", text.replace('\'', "'\\''"))
}

/// Start Precombines Baker's Offline Baker for an already deployed profile.
pub fn run_offline_baker(
    store: &Store,
    profile_name: &str,
    options: OfflineBakerOptions,
) -> Result<OfflineBakerReport> {
    let profile = store.load_profile(profile_name)?;
    if profile.game != "fo4" {
        return Err(Error::Invalid(format!(
            "Precombines Baker is Fallout 4 only (profile '{}' is '{}')",
            profile_name, profile.game
        )));
    }
    if !options.dry_run && !options.yes {
        return Err(Error::Invalid(
            "refusing to start RuntimeBakerOffline.exe without --yes (or use --dry-run)".to_owned(),
        ));
    }
    let install = games::detect_fo4(options.game_path.as_deref())?
        .ok_or_else(|| Error::NotFound("Fallout 4 install not found".to_owned()))?;
    let data_dir = PathBuf::from(&install.data_dir);
    let game_root = game_root_from_data(&data_dir);
    let prefix = options
        .prefix_path
        .clone()
        .or_else(|| install.prefix_dir.as_ref().map(PathBuf::from));
    let (paths, _) = detect_tool(&data_dir, &game_root, prefix.as_deref());
    let exe = paths
        .offline_exe
        .as_deref()
        .ok_or_else(|| Error::NotFound("RuntimeBakerOffline.exe not found; install Precombines Baker first".to_owned()))?;
    let exe_path = PathBuf::from(exe);
    let deployment_current = baker_deployment_ready(
        store,
        profile_name,
        &profile,
        options.game_path.as_deref(),
    );
    let mut warnings = Vec::new();
    if !deployment_current {
        if options.dry_run {
            warnings.push(
                "profile deployment is not current; the Offline Baker would bake the wrong load order"
                    .to_owned(),
            );
        } else {
            return Err(Error::Invalid(format!(
                "profile '{profile_name}' deployment is not current; deploy it first (`modsmith deploy --profile {profile_name}`)"
            )));
        }
    }
    let proton = options
        .proton_script
        .clone()
        .or_else(|| {
            std::env::var_os("MODSMITH_PROTON")
                .filter(|value| !value.is_empty())
                .map(PathBuf::from)
        })
        .or_else(deploy::find_proton_script)
        .ok_or_else(|| {
            Error::NotFound(
                "RuntimeBakerOffline.exe requires Proton (set MODSMITH_PROTON to a Proton script)".to_owned(),
            )
        })?;
    if !proton.is_file() {
        return Err(Error::NotFound(format!(
            "Proton script not found: {}",
            proton.display()
        )));
    }
    let compat = prefix
        .as_deref()
        .map(compat_data_from_prefix)
        .filter(|path| path.join("pfx").is_dir())
        .or_else(|| find_steam_compat_data(games::FO4_APP_ID))
        .ok_or_else(|| {
            Error::NotFound(format!(
                "Proton prefix compatdata/{} not found for RuntimeBakerOffline.exe (pass --prefix-path)",
                games::FO4_APP_ID
            ))
        })?;
    let mut env = BTreeMap::new();
    env.insert(
        "STEAM_COMPAT_DATA_PATH".to_owned(),
        compat.display().to_string(),
    );
    env.insert(
        "STEAM_COMPAT_APP_ID".to_owned(),
        games::FO4_APP_ID.to_owned(),
    );
    if let Some(steam_root) = deploy::steam_root_from_compat_data(&compat) {
        env.insert(
            "STEAM_COMPAT_CLIENT_INSTALL_PATH".to_owned(),
            steam_root.display().to_string(),
        );
    }
    let wine_exe = deploy::wine_path(&exe_path);
    let mut display_args = vec![
        "run".to_owned(),
        exe_path.display().to_string(),
    ];
    display_args.extend(options.args.iter().cloned());
    let display = format!(
        "{} {}",
        shell_quote_arg(&proton.display().to_string()),
        display_args
            .iter()
            .map(|arg| shell_quote_arg(arg))
            .collect::<Vec<_>>()
            .join(" ")
    );
    if options.dry_run {
        return Ok(OfflineBakerReport {
            profile: profile_name.to_owned(),
            game: profile.game,
            exe: exe.to_owned(),
            args: options.args,
            cwd: game_root.display().to_string(),
            env,
            runner: "proton".to_owned(),
            display,
            dry_run: true,
            deployment_current,
            launched: false,
            detached: false,
            exit_code: None,
            success: false,
            output: String::new(),
            warnings,
        });
    }
    let mut command = Command::new(&proton);
    command.arg("run").arg(&wine_exe);
    command.args(&options.args);
    command.current_dir(&game_root);
    command.envs(&env);
    command.stdin(Stdio::null());
    let wait = options.wait;
    let mut report = OfflineBakerReport {
        profile: profile_name.to_owned(),
        game: profile.game,
        exe: exe.to_owned(),
        args: options.args,
        cwd: game_root.display().to_string(),
        env,
        runner: "proton".to_owned(),
        display,
        dry_run: false,
        deployment_current,
        launched: false,
        detached: !wait,
        exit_code: None,
        success: false,
        output: String::new(),
        warnings,
    };
    if wait {
        let output = command.output().map_err(|error| {
            Error::Other(format!("could not start RuntimeBakerOffline.exe: {error}"))
        })?;
        report.launched = true;
        report.exit_code = output.status.code();
        report.success = output.status.success();
        let mut combined = String::from_utf8_lossy(&output.stdout).into_owned();
        combined.push_str(&String::from_utf8_lossy(&output.stderr));
        if combined.chars().count() > 4000 {
            combined = combined
                .chars()
                .rev()
                .take(4000)
                .collect::<String>()
                .chars()
                .rev()
                .collect();
        }
        report.output = combined;
    } else {
        command.stdout(Stdio::null()).stderr(Stdio::null());
        command.spawn().map_err(|error| {
            Error::Other(format!("could not start RuntimeBakerOffline.exe: {error}"))
        })?;
        report.launched = true;
        report.success = true;
    }
    let _ = &report.warnings;
    Ok(report)
}

// ---------------------------------------------------------------------------
// Precombine impact audit (own plugin scanner)
// ---------------------------------------------------------------------------

fn is_reference_signature(sig: &str) -> bool {
    matches!(sig, "REFR" | "ACHR" | "ACRE" | "PHZD" | "PGRE" | "PMIS")
}

fn record_flags_deleted(flags: u32) -> bool {
    flags & RECORD_FLAG_DELETED != 0
}

fn decompress_record_data(data: &[u8]) -> Option<Vec<u8>> {
    if data.len() <= 4 {
        return None;
    }
    let mut decoder = ZlibDecoder::new(&data[4..]);
    let mut out = Vec::new();
    decoder.read_to_end(&mut out).ok()?;
    Some(out)
}

fn record_edid(stored: &[u8], flags: u32) -> Option<String> {
    let owned = if flags & RECORD_FLAG_COMPRESSED != 0 {
        decompress_record_data(stored)
    } else {
        None
    };
    let data: &[u8] = if flags & RECORD_FLAG_COMPRESSED != 0 {
        owned.as_deref()?
    } else {
        stored
    };
    let mut offset = 0usize;
    while offset + 6 <= data.len() {
        let sig = data.get(offset..offset + 4)?;
        let size = u16::from_le_bytes([data[offset + 4], data[offset + 5]]) as usize;
        if sig == b"XXXX" {
            if size != 4 || offset + 10 + 6 > data.len() {
                return None;
            }
            let real_size = u32_at(data, offset + 6)? as usize;
            let real_sig = data.get(offset + 10..offset + 14)?;
            let start = offset + 14;
            let end = start.checked_add(real_size)?;
            if end > data.len() {
                return None;
            }
            if real_sig == b"EDID" {
                return Some(cstr(&data[start..end]));
            }
            offset = end;
            continue;
        }
        let start = offset + 6;
        let end = start.checked_add(size)?;
        if end > data.len() {
            return None;
        }
        if sig == b"EDID" {
            return Some(cstr(&data[start..end]));
        }
        offset = end;
    }
    None
}

#[derive(Debug, Clone)]
struct ScannedInfo {
    signature: String,
    raw_form_id: u32,
    offset: u64,
    flags: u32,
    cell_raw: Option<u32>,
    world_raw: Option<u32>,
    editor_id: Option<String>,
}

fn parse_plugin_header(bytes: &[u8]) -> Result<(usize, Vec<String>)> {
    if bytes.len() < 24 || &bytes[0..4] != b"TES4" {
        return Err(Error::Invalid("file is not a TES4 plugin".to_owned()));
    }
    let data_size = u32_at(bytes, 4)
        .ok_or_else(|| Error::Invalid("truncated TES4 header".to_owned()))?
        as usize;
    let data_end = 24usize
        .checked_add(data_size)
        .filter(|end| *end <= bytes.len())
        .ok_or_else(|| Error::Invalid("TES4 header extends past end of file".to_owned()))?;
    let mut masters = Vec::new();
    let mut offset = 24usize;
    while offset + 6 <= data_end {
        let sig = &bytes[offset..offset + 4];
        let size = u16::from_le_bytes([bytes[offset + 4], bytes[offset + 5]]) as usize;
        let start = offset + 6;
        let Some(end) = start.checked_add(size) else {
            break;
        };
        if end > data_end {
            break;
        }
        if sig == b"MAST" {
            masters.push(cstr(&bytes[start..end]));
        }
        offset = end;
    }
    Ok((data_end, masters))
}

fn walk_groups(
    bytes: &[u8],
    start: usize,
    end: usize,
    cell_ctx: Option<u32>,
    world_ctx: Option<u32>,
    out: &mut Vec<ScannedInfo>,
) -> Result<()> {
    let limit = end.min(bytes.len());
    let mut offset = start;
    while offset + 4 <= limit {
        if &bytes[offset..offset + 4] == b"GRUP" {
            if offset + 24 > limit {
                return Err(Error::Invalid("truncated GRUP header".to_owned()));
            }
            let group_size = u32_at(bytes, offset + 4)
                .ok_or_else(|| Error::Invalid("bad GRUP size".to_owned()))?
                as usize;
            if group_size < 24 || offset + group_size > limit {
                return Err(Error::Invalid("GRUP extends past end of plugin".to_owned()));
            }
            let label = u32_at(bytes, offset + 8).unwrap_or(0);
            let group_type = u32_at(bytes, offset + 12).unwrap_or(0);
            let mut next_cell = cell_ctx;
            let mut next_world = world_ctx;
            match group_type {
                0 => {
                    next_cell = None;
                    next_world = None;
                }
                1 => {
                    next_world = Some(label);
                    next_cell = None;
                }
                6 | 8 | 9 | 10 => {
                    next_cell = Some(label);
                }
                _ => {}
            }
            walk_groups(
                bytes,
                offset + 24,
                offset + group_size,
                next_cell,
                next_world,
                out,
            )?;
            offset += group_size;
            continue;
        }
        if offset + 24 > limit {
            break;
        }
        let data_size = u32_at(bytes, offset + 4)
            .ok_or_else(|| Error::Invalid("bad record size".to_owned()))?
            as usize;
        let flags = u32_at(bytes, offset + 8)
            .ok_or_else(|| Error::Invalid("bad record flags".to_owned()))?;
        let raw_form_id = u32_at(bytes, offset + 12)
            .ok_or_else(|| Error::Invalid("bad record FormID".to_owned()))?;
        let start = offset + 24;
        let end = start
            .checked_add(data_size)
            .ok_or_else(|| Error::Invalid("record size overflow".to_owned()))?;
        if end > limit {
            return Err(Error::Invalid("record extends past end of plugin".to_owned()));
        }
        let signature = String::from_utf8_lossy(&bytes[offset..offset + 4]).into_owned();
        let editor_id = if signature == "CELL" {
            record_edid(&bytes[start..end], flags)
        } else {
            None
        };
        out.push(ScannedInfo {
            signature,
            raw_form_id,
            offset: offset as u64,
            flags,
            cell_raw: cell_ctx,
            world_raw: world_ctx,
            editor_id,
        });
        offset = end;
    }
    Ok(())
}

fn scan_plugin_structure(bytes: &[u8]) -> Result<Vec<ScannedInfo>> {
    let (data_end, _masters) = parse_plugin_header(bytes)?;
    let mut out = Vec::new();
    walk_groups(bytes, data_end, bytes.len(), None, None, &mut out)?;
    Ok(out)
}

fn resolve_owner<'a>(plugin_name: &'a str, masters: &'a [String], raw_form_id: u32) -> &'a str {
    let high = (raw_form_id >> 24) as usize;
    if high == 0xFE {
        plugin_name
    } else if high < masters.len() {
        &masters[high]
    } else {
        plugin_name
    }
}

fn canonical_form_key(plugin_name: &str, masters: &[String], raw_form_id: u32) -> String {
    let owner = resolve_owner(plugin_name, masters, raw_form_id);
    let low = raw_form_id & 0x00FF_FFFF;
    format!("{}:{low:06X}", owner.to_ascii_lowercase())
}

fn owner_of_key(key: &str) -> &str {
    key.split(':').next().unwrap_or("")
}

#[derive(Debug, Clone, Default)]
struct ProviderState {
    itm: bool,
    udr: bool,
    winning: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct RefImpactExample {
    pub form_key: String,
    pub signature: String,
    pub change: String,
    pub plugin: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PrecombineCellImpact {
    pub cell_key: String,
    pub editor_id: Option<String>,
    pub full_name: Option<String>,
    pub worldspace_key: Option<String>,
    pub interior: bool,
    pub changed_refs: usize,
    pub added_refs: usize,
    pub deleted_refs: usize,
    pub cell_record_overrides: usize,
    pub plugins: Vec<String>,
    pub examples: Vec<RefImpactExample>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PrecombinePluginImpact {
    pub plugin: String,
    pub order: usize,
    pub changed_refs: usize,
    pub added_refs: usize,
    pub deleted_refs: usize,
    pub cell_record_overrides: usize,
    pub cells_affected: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PrecombineAuditReport {
    pub profile: String,
    pub game: String,
    pub data_dir: String,
    pub plugins_in_load_order: usize,
    pub mod_plugins_scanned: usize,
    pub records_scanned: usize,
    pub cells_affected: usize,
    pub changed_refs: usize,
    pub added_refs: usize,
    pub deleted_refs: usize,
    pub cell_record_overrides: usize,
    pub cells_truncated: bool,
    pub plugins: Vec<PrecombinePluginImpact>,
    pub cells: Vec<PrecombineCellImpact>,
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, Default)]
struct CellAccumulator {
    cell_key: String,
    editor_id: Option<String>,
    full_name: Option<String>,
    worldspace_key: Option<String>,
    interior: Option<bool>,
    changed_refs: usize,
    added_refs: usize,
    deleted_refs: usize,
    cell_record_overrides: usize,
    plugins: BTreeSet<String>,
    examples: Vec<RefImpactExample>,
}

#[derive(Debug, Clone, Default)]
struct PluginAccumulator {
    plugin: String,
    order: usize,
    changed_refs: usize,
    added_refs: usize,
    deleted_refs: usize,
    cell_record_overrides: usize,
    cells: BTreeSet<String>,
}

/// Audit active Fallout 4 plugins for CELL/REFR changes that invalidate
/// precombines. Read-only. Only effective winning, non-ITM overrides and new
/// references in existing cells are reported; references inside new mod cells
/// are ignored.
#[allow(clippy::too_many_arguments)]
pub fn audit_profile(
    store: &Store,
    profile_name: &str,
    game_path: Option<&Path>,
    prefix_override: Option<&Path>,
    cell_limit: usize,
) -> Result<PrecombineAuditReport> {
    let profile = store.load_profile(profile_name)?;
    if profile.game != "fo4" {
        return Err(Error::Invalid(format!(
            "Precombines Baker audit is Fallout 4 only (profile '{}' is '{}')",
            profile_name, profile.game
        )));
    }
    let index = records::index_profile_plugins(
        store,
        profile_name,
        game_path,
        prefix_override,
        &PluginsSyncOptions::default(),
        |_| {},
    )?;
    let mut providers: HashMap<(String, u64), ProviderState> = HashMap::new();
    let mut cell_names: HashMap<String, (Option<String>, Option<String>)> = HashMap::new();
    for conflict in &index.conflicts {
        let key_lower = conflict.key.to_ascii_lowercase();
        if conflict.signature == "CELL" {
            cell_names.insert(
                key_lower,
                (conflict.editor_id.clone(), conflict.full_name.clone()),
            );
        }
        let last_index = conflict.providers.len().saturating_sub(1);
        for (position, provider) in conflict.providers.iter().enumerate() {
            providers.insert(
                (provider.plugin_name.to_ascii_lowercase(), provider.offset),
                ProviderState {
                    itm: provider.itm,
                    udr: provider.udr,
                    winning: position == last_index,
                },
            );
        }
    }
    let mut report = PrecombineAuditReport {
        profile: profile_name.to_owned(),
        game: profile.game.clone(),
        data_dir: index
            .plugins
            .first()
            .map(|plugin| {
                Path::new(&plugin.path)
                    .parent()
                    .map(|path| path.display().to_string())
                    .unwrap_or_default()
            })
            .unwrap_or_default(),
        plugins_in_load_order: index.plugins.len(),
        mod_plugins_scanned: 0,
        records_scanned: 0,
        cells_affected: 0,
        changed_refs: 0,
        added_refs: 0,
        deleted_refs: 0,
        cell_record_overrides: 0,
        cells_truncated: false,
        plugins: Vec::new(),
        cells: Vec::new(),
        warnings: index.warnings.clone(),
    };
    let mut cells: BTreeMap<String, CellAccumulator> = BTreeMap::new();
    let mut plugin_acc: BTreeMap<String, PluginAccumulator> = BTreeMap::new();
    let mut unscoped_refs = 0usize;
    for plugin in &index.plugins {
        if plugin.base_game {
            continue;
        }
        let path = Path::new(&plugin.path);
        let bytes = match std::fs::read(path) {
            Ok(bytes) => bytes,
            Err(error) => {
                report
                    .warnings
                    .push(format!("skipping {}: {error}", plugin.name));
                continue;
            }
        };
        let (_, masters) = match parse_plugin_header(&bytes) {
            Ok(header) => header,
            Err(error) => {
                report
                    .warnings
                    .push(format!("skipping {}: {error}", plugin.name));
                continue;
            }
        };
        let scans = match scan_plugin_structure(&bytes) {
            Ok(scans) => scans,
            Err(error) => {
                report
                    .warnings
                    .push(format!("stopped scanning {}: {error}", plugin.name));
                continue;
            }
        };
        report.mod_plugins_scanned += 1;
        report.records_scanned += scans.len();
        let provider_for = |offset: u64| -> Option<&ProviderState> {
            providers.get(&(plugin.name.to_ascii_lowercase(), offset))
        };
        let mut new_cells: HashSet<String> = HashSet::new();
        for info in &scans {
            if info.signature != "CELL" {
                continue;
            }
            let key = canonical_form_key(&plugin.name, &masters, info.raw_form_id);
            if provider_for(info.offset).is_none() && owner_of_key(&key) == plugin.name.to_ascii_lowercase() {
                new_cells.insert(key);
            }
        }
        for info in &scans {
            let state = provider_for(info.offset);
            if info.signature == "CELL" {
                let key = canonical_form_key(&plugin.name, &masters, info.raw_form_id);
                let changed = match state {
                    Some(state) => state.winning && !state.itm,
                    None => !new_cells.contains(&key) && owner_of_key(&key) != plugin.name.to_ascii_lowercase(),
                };
                if changed {
                    report.cell_record_overrides += 1;
                    let acc = cells.entry(key.clone()).or_insert_with(|| CellAccumulator {
                        cell_key: key.clone(),
                        editor_id: info.editor_id.clone(),
                        interior: info.world_raw.is_none().then_some(true),
                        ..CellAccumulator::default()
                    });
                    if acc.editor_id.is_none() {
                        acc.editor_id = info.editor_id.clone();
                    }
                    if let Some((editor_id, full_name)) = cell_names.get(&key) {
                        if acc.editor_id.is_none() {
                            acc.editor_id = editor_id.clone();
                        }
                        if acc.full_name.is_none() {
                            acc.full_name = full_name.clone();
                        }
                    }
                    acc.cell_record_overrides += 1;
                    acc.plugins.insert(plugin.name.clone());
                    let p = plugin_acc
                        .entry(plugin.name.to_ascii_lowercase())
                        .or_insert_with(|| PluginAccumulator {
                            plugin: plugin.name.clone(),
                            order: plugin.order,
                            ..PluginAccumulator::default()
                        });
                    p.cell_record_overrides += 1;
                    p.cells.insert(key);
                }
                continue;
            }
            if !is_reference_signature(&info.signature) {
                continue;
            }
            let Some(cell_raw) = info.cell_raw else {
                unscoped_refs += 1;
                continue;
            };
            let cell_key = canonical_form_key(&plugin.name, &masters, cell_raw);
            if new_cells.contains(&cell_key)
                || (owner_of_key(&cell_key) == plugin.name.to_ascii_lowercase()
                    && !cell_names.contains_key(&cell_key))
            {
                continue;
            }
            let form_key = canonical_form_key(&plugin.name, &masters, info.raw_form_id);
            let change = match state {
                Some(state) => {
                    if state.itm || !state.winning {
                        continue;
                    }
                    if state.udr || record_flags_deleted(info.flags) {
                        "deleted"
                    } else {
                        "changed"
                    }
                }
                None => "added",
            };
            let worldspace_key = info
                .world_raw
                .map(|raw| canonical_form_key(&plugin.name, &masters, raw));
            let acc = cells.entry(cell_key.clone()).or_insert_with(|| CellAccumulator {
                cell_key: cell_key.clone(),
                interior: Some(worldspace_key.is_none()),
                worldspace_key: worldspace_key.clone(),
                ..CellAccumulator::default()
            });
            if acc.worldspace_key.is_none() {
                acc.worldspace_key = worldspace_key;
            }
            acc.interior = Some(acc.worldspace_key.is_none());
            if let Some((editor_id, full_name)) = cell_names.get(&cell_key) {
                if acc.editor_id.is_none() {
                    acc.editor_id = editor_id.clone();
                }
                if acc.full_name.is_none() {
                    acc.full_name = full_name.clone();
                }
            }
            match change {
                "deleted" => {
                    acc.deleted_refs += 1;
                    report.deleted_refs += 1;
                }
                "added" => {
                    acc.added_refs += 1;
                    report.added_refs += 1;
                }
                _ => {
                    acc.changed_refs += 1;
                    report.changed_refs += 1;
                }
            }
            acc.plugins.insert(plugin.name.clone());
            if acc.examples.len() < 5 {
                acc.examples.push(RefImpactExample {
                    form_key: form_key.clone(),
                    signature: info.signature.clone(),
                    change: change.to_owned(),
                    plugin: plugin.name.clone(),
                });
            }
            let p = plugin_acc
                .entry(plugin.name.to_ascii_lowercase())
                .or_insert_with(|| PluginAccumulator {
                    plugin: plugin.name.clone(),
                    order: plugin.order,
                    ..PluginAccumulator::default()
                });
            match change {
                "deleted" => p.deleted_refs += 1,
                "added" => p.added_refs += 1,
                _ => p.changed_refs += 1,
            }
            p.cells.insert(cell_key);
        }
    }
    if unscoped_refs > 0 {
        report.warnings.push(format!(
            "{unscoped_refs} reference record(s) were outside a cell group and could not be attributed to a cell"
        ));
    }
    report.cells_affected = cells.len();
    let mut cell_list: Vec<PrecombineCellImpact> = cells
        .into_values()
        .map(|acc| PrecombineCellImpact {
            cell_key: acc.cell_key,
            editor_id: acc.editor_id,
            full_name: acc.full_name,
            worldspace_key: acc.worldspace_key,
            interior: acc.interior.unwrap_or(true),
            changed_refs: acc.changed_refs,
            added_refs: acc.added_refs,
            deleted_refs: acc.deleted_refs,
            cell_record_overrides: acc.cell_record_overrides,
            plugins: acc.plugins.into_iter().collect(),
            examples: acc.examples,
        })
        .collect();
    cell_list.sort_by(|left, right| {
        let left_score = left.changed_refs + left.added_refs + left.deleted_refs + left.cell_record_overrides;
        let right_score = right.changed_refs + right.added_refs + right.deleted_refs + right.cell_record_overrides;
        right_score
            .cmp(&left_score)
            .then_with(|| left.cell_key.cmp(&right.cell_key))
    });
    if cell_limit > 0 && cell_list.len() > cell_limit {
        cell_list.truncate(cell_limit);
        report.cells_truncated = true;
    }
    report.cells = cell_list;
    let mut plugin_list: Vec<PrecombinePluginImpact> = plugin_acc
        .into_values()
        .map(|acc| PrecombinePluginImpact {
            plugin: acc.plugin,
            order: acc.order,
            changed_refs: acc.changed_refs,
            added_refs: acc.added_refs,
            deleted_refs: acc.deleted_refs,
            cell_record_overrides: acc.cell_record_overrides,
            cells_affected: acc.cells.len(),
        })
        .collect();
    plugin_list.sort_by(|left, right| {
        let left_score = left.changed_refs + left.added_refs + left.deleted_refs + left.cell_record_overrides;
        let right_score = right.changed_refs + right.added_refs + right.deleted_refs + right.cell_record_overrides;
        right_score
            .cmp(&left_score)
            .then_with(|| left.order.cmp(&right.order))
            .then_with(|| left.plugin.cmp(&right.plugin))
    });
    report.plugins = plugin_list;
    Ok(report)
}

// ---------------------------------------------------------------------------
// Step 3a: read-only precombine/previs probe and BA2 name lookup
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PrecombineXcriSummary {
    pub mesh_count: usize,
    pub pair_count: usize,
    /// Hash suffixes (8 uppercase hex digits) of `Meshes/PreCombined/<cell>_<hash>_OC.NIF`.
    pub mesh_hashes: Vec<String>,
    /// `(reference FormID low-24 hex, mesh hash 8 hex)` mapping for each combined reference.
    pub pairs: Vec<(String, String)>,
    pub warnings: Vec<String>,
}

fn parse_xcri(payload: &[u8]) -> Result<PrecombineXcriSummary> {
    if payload.len() < 8 {
        return Err(Error::Invalid(format!(
            "XCRI payload is too short ({})",
            payload.len()
        )));
    }
    let mesh_count = u32_at(payload, 0).unwrap() as usize;
    let word_count = u32_at(payload, 4).unwrap() as usize;
    let expected = 8usize
        .checked_add(mesh_count.saturating_mul(4))
        .and_then(|value| value.checked_add(word_count.saturating_mul(4)))
        .ok_or_else(|| Error::Invalid("XCRI size overflow".to_owned()))?;
    if expected != payload.len() {
        return Err(Error::Invalid(format!(
            "XCRI size mismatch: header says {mesh_count} hashes and {word_count} words, expected {expected} bytes, got {}",
            payload.len()
        )));
    }
    if !word_count.is_multiple_of(2) {
        return Err(Error::Invalid(format!(
            "XCRI pair word count {word_count} is odd"
        )));
    }
    let mut cursor = 8usize;
    let mut hashes = Vec::with_capacity(mesh_count);
    for _ in 0..mesh_count {
        hashes.push(format!("{:08X}", u32_at(payload, cursor).unwrap()));
        cursor += 4;
    }
    let hash_set: HashSet<&str> = hashes.iter().map(String::as_str).collect();
    let mut pairs = Vec::with_capacity(word_count / 2);
    let mut warnings = Vec::new();
    for _ in 0..word_count / 2 {
        let reference = u32_at(payload, cursor).unwrap();
        let hash = u32_at(payload, cursor + 4).unwrap();
        cursor += 8;
        let hash_text = format!("{hash:08X}");
        if !hash_set.contains(hash_text.as_str()) {
            warnings.push(format!(
                "XCRI pair references mesh hash {hash_text} not present in its mesh hash list"
            ));
        }
        pairs.push((format!("{reference:06X}"), hash_text));
    }
    Ok(PrecombineXcriSummary {
        mesh_count,
        pair_count: pairs.len(),
        mesh_hashes: hashes,
        pairs,
        warnings,
    })
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct PrecombineCellRecordProbe {
    pub plugin: String,
    pub order: usize,
    pub itm: bool,
    pub editor_id: Option<String>,
    pub full_name: Option<String>,
    pub xcri_present: bool,
    pub xcri_bytes: usize,
    pub xcri: Option<PrecombineXcriSummary>,
    pub rvis_raw: Option<u32>,
    pub rvis_key: Option<String>,
    pub visi_hex: Option<String>,
    pub pcmb_hex: Option<String>,
    pub xclc_grid: Option<(i32, i32)>,
    pub field_signatures: Vec<String>,
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PrecombineProviderSummary {
    pub plugin: String,
    pub order: usize,
    pub itm: bool,
    pub xcri_present: bool,
    pub xcri_mesh_count: Option<usize>,
    pub xcri_pair_count: Option<usize>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PrecombineAssetProbe {
    /// Logical Data-relative path with `/` separators.
    pub path: String,
    pub found: bool,
    pub source: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PrecombineCellProbe {
    pub query: String,
    pub key: String,
    pub editor_id: Option<String>,
    pub full_name: Option<String>,
    pub winning_plugin: String,
    pub winning_order: usize,
    pub winning_itm: bool,
    pub providers: Vec<PrecombineProviderSummary>,
    pub base_record: Option<PrecombineCellRecordProbe>,
    pub winning_record: Option<PrecombineCellRecordProbe>,
    pub cell_id8: String,
    pub oc_expected: usize,
    pub oc_found: usize,
    pub oc_missing: Vec<String>,
    pub physics: Option<PrecombineAssetProbe>,
    pub previs: Option<PrecombineAssetProbe>,
    pub previs_id: Option<String>,
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PrecombineProbeReport {
    pub profile: String,
    pub game: String,
    pub data_dir: String,
    pub cells: Vec<PrecombineCellProbe>,
    pub archives_scanned: usize,
    pub warnings: Vec<String>,
}

fn raw_field<'a>(raw: &'a records::RawRecord, signature: &str) -> Option<&'a [u8]> {
    raw.fields
        .iter()
        .find(|field| field.signature.eq_ignore_ascii_case(signature))
        .map(|field| field.data.as_slice())
}

fn probe_cell_record(
    plugin_name: &str,
    plugin_order: usize,
    plugin_path: &Path,
    offset: u64,
    itm: bool,
) -> Result<PrecombineCellRecordProbe> {
    let raw = records::read_raw_record(plugin_path, offset)?;
    let masters = records::read_plugin_header(plugin_path)
        .map(|header| header.masters)
        .unwrap_or_default();
    let mut out = PrecombineCellRecordProbe {
        plugin: plugin_name.to_owned(),
        order: plugin_order,
        itm,
        ..PrecombineCellRecordProbe::default()
    };
    for field in &raw.fields {
        out.field_signatures.push(field.signature.clone());
    }
    let text_field = |signature: &str| -> Option<String> {
        raw_field(&raw, signature).and_then(text_payload)
    };
    out.editor_id = text_field("EDID");
    out.full_name = text_field("FULL");
    if let Some(xcri) = raw_field(&raw, "XCRI") {
        out.xcri_present = true;
        out.xcri_bytes = xcri.len();
        match parse_xcri(xcri) {
            Ok(parsed) => {
                out.xcri = Some(parsed);
            }
            Err(error) => {
                out.warnings.push(error.to_string());
            }
        }
    }
    if let Some(rvis) = raw_field(&raw, "RVIS")
        && rvis.len() >= 4
    {
        let value = u32_at(rvis, 0).unwrap();
        out.rvis_raw = Some(value);
        out.rvis_key = Some(canonical_form_key(plugin_name, &masters, value));
    }
    out.visi_hex = raw_field(&raw, "VISI").map(|bytes| bytes.iter().map(|byte| format!("{byte:02x}")).collect());
    out.pcmb_hex = raw_field(&raw, "PCMB").map(|bytes| bytes.iter().map(|byte| format!("{byte:02x}")).collect());
    if let Some(xclc) = raw_field(&raw, "XCLC")
        && xclc.len() >= 8
    {
        out.xclc_grid = Some((
            i32::from_le_bytes([xclc[0], xclc[1], xclc[2], xclc[3]]),
            i32::from_le_bytes([xclc[4], xclc[5], xclc[6], xclc[7]]),
        ));
    }
    Ok(out)
}

/// Read the filename table of a Fallout 4/76 General (GNRL) BA2 archive
/// without extracting data. DX10 texture archives are rejected; precombine
/// meshes and previs assets are GNRL files.
fn ba2_gnrl_names(path: &Path) -> Result<Vec<String>> {
    let mut file = std::fs::File::open(path)?;
    let mut header = [0u8; 24];
    file.read_exact(&mut header)
        .map_err(|_| Error::Invalid(format!("truncated BA2 header: {}", path.display())))?;
    let magic = &header[0..4];
    let kind = &header[8..12];
    if magic != b"BTDX" {
        return Err(Error::Invalid(format!("not a BA2 archive: {}", path.display())));
    }
    if kind != b"GNRL" {
        return Err(Error::Invalid(format!(
            "unsupported BA2 type {} in {}",
            String::from_utf8_lossy(kind),
            path.display()
        )));
    }
    let file_count = u32_at(&header, 12).unwrap_or(0) as usize;
    let name_table = u64::from_le_bytes([
        header[16], header[17], header[18], header[19], header[20], header[21], header[22],
        header[23],
    ]);
    let mut record_offset = 24u64;
    let mut name_offset = name_table;
    let mut names = Vec::with_capacity(file_count);
    for _ in 0..file_count {
        file.seek(SeekFrom::Start(record_offset))?;
        let mut record = [0u8; 16];
        file.read_exact(&mut record)?;
        let chunk_count = record[13] as u64;
        let chunk_size = u16::from_le_bytes([record[14], record[15]]);
        if chunk_size != 0x10 {
            return Err(Error::Invalid(format!(
                "unexpected GNRL chunk size {chunk_size} in {}",
                path.display()
            )));
        }
        record_offset = record_offset
            .checked_add(16)
            .and_then(|value| value.checked_add(chunk_count.saturating_mul(20)))
            .ok_or_else(|| Error::Invalid("BA2 record offset overflow".to_owned()))?;
        file.seek(SeekFrom::Start(name_offset))?;
        let mut len_bytes = [0u8; 2];
        file.read_exact(&mut len_bytes)?;
        let len = u16::from_le_bytes(len_bytes) as usize;
        let mut bytes = vec![0u8; len];
        file.read_exact(&mut bytes)?;
        name_offset += 2 + len as u64;
        let name = String::from_utf8_lossy(&bytes)
            .trim_end_matches('\0')
            .replace('\\', "/");
        names.push(name);
    }
    Ok(names)
}

fn asset_lookup(
    data_dir: &Path,
    wanted: &HashSet<String>,
    archive_names: &BTreeMap<String, String>,
) -> BTreeMap<String, PrecombineAssetProbe> {
    let mut result = BTreeMap::new();
    for wanted in wanted {
        let logical = wanted.replace('\\', "/").to_ascii_lowercase();
        let mut found = archive_names.get(&logical).cloned();
        let mut source = found.as_ref().map(|archive| format!("ba2:{archive}"));
        if found.is_none()
            && let Some(path) = resolve_ci(data_dir, &logical)
            && path.is_file()
        {
            found = Some(path.display().to_string());
            source = Some("loose".to_owned());
        }
        result.insert(
            logical.clone(),
            PrecombineAssetProbe {
                path: logical,
                found: found.is_some(),
                source,
            },
        );
    }
    result
}

fn load_base_archive_names(data_dir: &Path) -> (BTreeMap<String, String>, usize, Vec<String>) {
    // Precombined meshes and Vis UVD files ship in Fallout4 - MeshesExtra.ba2
    // (older/patched installs may also place some in Fallout4 - Meshes.ba2).
    let mut map = BTreeMap::new();
    let mut scanned = 0usize;
    let mut warnings = Vec::new();
    for archive in ["Fallout4 - MeshesExtra.ba2", "Fallout4 - Meshes.ba2"] {
        let Some(path) = resolve_ci(data_dir, archive) else {
            warnings.push(format!("base archive {archive} not found"));
            continue;
        };
        scanned += 1;
        match ba2_gnrl_names(&path) {
            Ok(names) => {
                for name in names {
                    map.entry(name.to_ascii_lowercase())
                        .or_insert_with(|| archive.to_owned());
                }
            }
            Err(error) => warnings.push(format!("{archive}: {error}")),
        }
    }
    (map, scanned, warnings)
}

fn key_local_hex(key: &str, width: usize) -> String {
    let low = key
        .rsplit(':')
        .next()
        .unwrap_or(key)
        .trim_start_matches("0x");
    let upper = low.to_ascii_uppercase();
    if upper.len() >= width {
        upper[upper.len() - width..].to_owned()
    } else {
        format!("{upper:0>width$}")
    }
}

/// Probe one or more active Fallout 4 cells for precombine/previs reference
/// data (`XCRI`/`RVIS`) and expected archive assets. Read-only; no game files
/// are changed.
pub fn probe_precombine_cells(
    store: &Store,
    profile_name: &str,
    queries: &[String],
    game_path: Option<&Path>,
    prefix_override: Option<&Path>,
) -> Result<PrecombineProbeReport> {
    let profile = store.load_profile(profile_name)?;
    if profile.game != "fo4" {
        return Err(Error::Invalid(format!(
            "precombine probe is Fallout 4 only (profile '{}' is '{}')",
            profile_name, profile.game
        )));
    }
    if queries.is_empty() {
        return Err(Error::Invalid(
            "precombine probe requires at least one --cell (Editor ID or FormID/key)".to_owned(),
        ));
    }
    let index = records::index_profile_plugins(
        store,
        profile_name,
        game_path,
        prefix_override,
        &PluginsSyncOptions::default(),
        |_| {},
    )?;
    let install = games::detect_fo4(game_path)?
        .ok_or_else(|| Error::NotFound("Fallout 4 install not found".to_owned()))?;
    let data_dir = PathBuf::from(install.data_dir);
    let (archive_names, archives_scanned, mut report_warnings) = load_base_archive_names(&data_dir);
    let plugin_paths: HashMap<usize, PathBuf> = index
        .plugins
        .iter()
        .map(|plugin| (plugin.order, PathBuf::from(&plugin.path)))
        .collect();
    let mut cells = Vec::new();
    for query in queries {
        let needle = query.trim();
        if needle.is_empty() {
            continue;
        }
        let conflict = index.conflicts.iter().find(|conflict| {
            if conflict.signature != "CELL" {
                return false;
            }
            conflict
                .editor_id
                .as_deref()
                .is_some_and(|id| id.eq_ignore_ascii_case(needle))
                || conflict
                    .full_name
                    .as_deref()
                    .is_some_and(|name| name.eq_ignore_ascii_case(needle))
                || conflict.key.eq_ignore_ascii_case(needle)
                || key_local_hex(&conflict.key, 8).eq_ignore_ascii_case(needle)
                || conflict
                    .key
                    .rsplit(':')
                    .next()
                    .is_some_and(|low| low.eq_ignore_ascii_case(needle))
        });
        let Some(conflict) = conflict else {
            report_warnings.push(format!(
                "cell '{query}' was not found in the active plugin conflict index (only cells overridden by 2+ active plugins are indexed; check the Editor ID/FormID and active plugins)"
            ));
            continue;
        };
        let Some(last) = conflict.providers.last() else {
            continue;
        };
        let winning_plugin = last.plugin_name.clone();
        let winning_order = last.plugin_order;
        let winning_itm = last.itm;
        let mut warnings = Vec::new();
        let mut providers = Vec::new();
        let mut base_record = None;
        let mut winning_record = None;
        let mut winning_xcri_present = false;
        for provider in &conflict.providers {
            let Some(path) = plugin_paths.get(&provider.plugin_order) else {
                warnings.push(format!(
                    "plugin path unknown for {} (order {})",
                    provider.plugin_name, provider.plugin_order
                ));
                continue;
            };
            let record = probe_cell_record(
                &provider.plugin_name,
                provider.plugin_order,
                path,
                provider.offset,
                provider.itm,
            );
            match record {
                Ok(record) => {
                    providers.push(PrecombineProviderSummary {
                        plugin: provider.plugin_name.clone(),
                        order: provider.plugin_order,
                        itm: provider.itm,
                        xcri_present: record.xcri_present,
                        xcri_mesh_count: record.xcri.as_ref().map(|xcri| xcri.mesh_count),
                        xcri_pair_count: record.xcri.as_ref().map(|xcri| xcri.pair_count),
                    });
                    if provider.plugin_name.eq_ignore_ascii_case("Fallout4.esm") {
                        base_record = Some(record);
                    } else if provider.plugin_name.eq_ignore_ascii_case(&winning_plugin)
                        && provider.plugin_order == winning_order
                    {
                        winning_xcri_present = record.xcri_present;
                        winning_record = Some(record);
                    }
                }
                Err(error) => warnings.push(format!(
                    "cannot read CELL record from {} at {}: {error}",
                    provider.plugin_name, provider.offset
                )),
            }
        }
        if winning_record.is_none() {
            // In rare cases the winner is the base Fallout4.esm provider itself.
            winning_record = base_record.clone();
        }
        let source_record = winning_record
            .as_ref()
            .filter(|record| record.xcri.is_some())
            .or_else(|| base_record.as_ref().filter(|record| record.xcri.is_some()));
        let cell_id8 = key_local_hex(&conflict.key, 8);
        let mut wanted: HashSet<String> = HashSet::new();
        let mut oc_expected = 0usize;
        if let Some(xcri) = source_record.and_then(|record| record.xcri.as_ref()) {
            oc_expected = xcri.mesh_count;
            for hash in &xcri.mesh_hashes {
                wanted.insert(format!(
                    "meshes/precombined/{cell_id8}_{hash}_OC.NIF"
                ));
            }
            wanted.insert(format!("meshes/precombined/{cell_id8}_physics.nif"));
        }
        let winning_rvis_key = winning_record
            .as_ref()
            .and_then(|record| record.rvis_key.clone())
            .or_else(|| base_record.as_ref().and_then(|record| record.rvis_key.clone()));
        let cell_owner = conflict
            .key
            .split(':')
            .next()
            .unwrap_or("Fallout4.esm")
            .to_owned();
        let previs_id = winning_rvis_key.clone();
        // RVIS (resolved through the winning plugin's masters) names the UVD
        // file ID; without RVIS the interior cell's own FormID is used.
        let (previs_owner, previs_low) = if let Some(key) = winning_rvis_key.as_deref() {
            let (owner, low) = key.split_once(':').unwrap_or((&cell_owner, &cell_id8));
            (
                owner.to_owned(),
                u32::from_str_radix(low, 16).unwrap_or(0),
            )
        } else {
            let low = u32::from_str_radix(&cell_id8, 16).unwrap_or(0);
            (cell_owner.clone(), low)
        };
        let previs_logical = format!(
            "vis/{}/{previs_low:08X}.UVD",
            previs_owner
        );
        if source_record.is_some() {
            wanted.insert(previs_logical.to_ascii_lowercase());
        }
        let assets = asset_lookup(&data_dir, &wanted, &archive_names);
        if let Some(xcri) = source_record.and_then(|record| record.xcri.as_ref()) {
            warnings.extend(xcri.warnings.clone());
        }
        let mut oc_found = 0usize;
        let mut oc_missing = Vec::new();
        let mut physics = None;
        let mut previs = None;
        for (path, status) in &assets {
            if path.ends_with("_oc.nif") {
                if status.found {
                    oc_found += 1;
                } else {
                    oc_missing.push(path.clone());
                }
            } else if path.ends_with("_physics.nif") {
                physics = Some(status.clone());
            } else if path.ends_with(".uvd") {
                previs = Some(status.clone());
            }
        }
        if !winning_xcri_present && base_record.is_some() {
            warnings.push(format!(
                "winning CELL record from {winning_plugin} has no XCRI (precombine reference index); base precombine files were probed for reference"
            ));
        }
        for record in [base_record.as_ref(), winning_record.as_ref()]
            .into_iter()
            .flatten()
        {
            warnings.extend(record.warnings.iter().cloned());
        }
        cells.push(PrecombineCellProbe {
            query: query.clone(),
            key: conflict.key.clone(),
            editor_id: conflict
                .editor_id
                .clone()
                .or_else(|| winning_record.as_ref().and_then(|r| r.editor_id.clone()))
                .or_else(|| base_record.as_ref().and_then(|r| r.editor_id.clone())),
            full_name: conflict
                .full_name
                .clone()
                .or_else(|| winning_record.as_ref().and_then(|r| r.full_name.clone()))
                .or_else(|| base_record.as_ref().and_then(|r| r.full_name.clone())),
            winning_plugin,
            winning_order,
            winning_itm,
            providers,
            base_record,
            winning_record,
            cell_id8,
            oc_expected,
            oc_found,
            oc_missing,
            physics,
            previs,
            previs_id,
            warnings,
        });
    }
    Ok(PrecombineProbeReport {
        profile: profile_name.to_owned(),
        game: profile.game,
        data_dir: data_dir.display().to_string(),
        cells,
        archives_scanned,
        warnings: report_warnings,
    })
}

// ---------------------------------------------------------------------------
// Step 3b: read-only base-cell precombine planner (eligibility + models)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PrecombineBaseRefPlan {
    pub refr_form_id: String,
    pub base_form_id: Option<String>,
    pub base_signature: Option<String>,
    pub base_editor_id: Option<String>,
    pub base_flags: u32,
    pub model: Option<String>,
    pub group_type: u32,
    pub ref_flags: u32,
    pub subrecords: Vec<String>,
    pub scale: Option<f32>,
    pub position: Option<[f32; 3]>,
    pub rotation: Option<[f32; 3]>,
    pub in_base_xcri: bool,
    pub base_xcri_hash: Option<String>,
    pub eligible: bool,
    pub exclusion_reasons: Vec<String>,
    pub scrap_category: Option<String>,
    pub scrap_leave_uncombined: bool,
    /// Active profile overlay: winning profile override for this reference, if any.
    #[serde(default)]
    pub active_override_plugin: Option<String>,
    #[serde(default)]
    pub active_in_xcri: bool,
    #[serde(default)]
    pub active_xcri_hash: Option<String>,
    #[serde(default)]
    pub active_deleted_by_override: bool,
    #[serde(default)]
    pub active_eligible: bool,
    #[serde(default)]
    pub active_base_record_changed: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PrecombineBaseCellPlan {
    pub key: String,
    pub editor_id: Option<String>,
    pub full_name: Option<String>,
    pub grid: Option<(i32, i32)>,
    pub refs_seen: usize,
    pub candidates: usize,
    pub eligible: usize,
    pub base_xcri_meshes: Option<usize>,
    pub base_xcri_pairs: Option<usize>,
    pub xcri_mesh_hashes: Vec<String>,
    pub eligible_in_base_xcri: usize,
    pub eligible_not_in_base_xcri: usize,
    pub base_xcri_not_eligible: usize,
    pub model_missing: usize,
    pub exclusion_counts: BTreeMap<String, usize>,
    pub eligible_not_in_base_sample: Vec<String>,
    pub eligible_by_scrap_category: BTreeMap<String, usize>,
    pub leave_uncombined: usize,
    pub leave_uncombined_by_scrap_category: BTreeMap<String, usize>,
    pub protected_unknown_candidates: usize,
    pub refs: Vec<PrecombineBaseRefPlan>,
    /// Active profile overlay for this CELL (winner metadata + effective XCRI).
    #[serde(default)]
    pub active_winning_plugin: Option<String>,
    #[serde(default)]
    pub active_xcri_present: bool,
    #[serde(default)]
    pub active_pcmb_present: bool,
    #[serde(default)]
    pub active_precombines_enabled: bool,
    #[serde(default)]
    pub active_xcri_mesh_hashes: Vec<String>,
    #[serde(default)]
    pub active_xcri_unmatched_pairs: usize,
    #[serde(default)]
    pub active_notes: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PrecombinePlanReport {
    pub profile: String,
    pub game: String,
    pub source_plugin: String,
    pub source_note: String,
    pub cells: Vec<PrecombineBaseCellPlan>,
    pub scrap_opt_in: Vec<String>,
    pub effective_scrap_categories: Vec<String>,
    pub protected_scrap_categories: Vec<String>,
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone)]
struct BaseRefScan {
    form_id: u32,
    flags: u32,
    subrecords: Vec<(String, Vec<u8>)>,
    group_type: u32,
}

#[derive(Debug, Clone)]
struct BaseCellScan {
    form_id: u32,
    editor_id: Option<String>,
    full_name: Option<String>,
    grid: Option<(i32, i32)>,
    xcri: Option<PrecombineXcriSummary>,
    refs: Vec<BaseRefScan>,
}

#[derive(Debug, Clone, Default)]
struct BaseObjectScan {
    signature: String,
    flags: u32,
    editor_id: Option<String>,
    model: Option<String>,
}

fn parse_subrecords_owned(stored: &[u8], flags: u32) -> Vec<(String, Vec<u8>)> {
    let owned = if flags & RECORD_FLAG_COMPRESSED != 0 {
        decompress_record_data(stored)
    } else {
        None
    };
    let data: &[u8] = if flags & RECORD_FLAG_COMPRESSED != 0 {
        match owned.as_deref() {
            Some(data) => data,
            None => return Vec::new(),
        }
    } else {
        stored
    };
    let mut out = Vec::new();
    let mut offset = 0usize;
    while offset + 6 <= data.len() {
        let sig = &data[offset..offset + 4];
        let size = u16::from_le_bytes([data[offset + 4], data[offset + 5]]) as usize;
        if sig == b"XXXX" {
            if size != 4 || offset + 16 > data.len() {
                break;
            }
            let Some(real_size) = u32_at(data, offset + 6) else {
                break;
            };
            let real_size = real_size as usize;
            let real_sig = String::from_utf8_lossy(&data[offset + 10..offset + 14]).into_owned();
            let start = offset + 14;
            let Some(end) = start.checked_add(real_size) else {
                break;
            };
            if end > data.len() {
                break;
            }
            out.push((real_sig, data[start..end].to_vec()));
            offset = end;
            continue;
        }
        let start = offset + 6;
        let Some(end) = start.checked_add(size) else {
            break;
        };
        if end > data.len() {
            break;
        }
        out.push((
            String::from_utf8_lossy(sig).into_owned(),
            data[start..end].to_vec(),
        ));
        offset = end;
    }
    out
}

fn subrecord<'a>(fields: &'a [(String, Vec<u8>)], signature: &str) -> Option<&'a [u8]> {
    fields
        .iter()
        .find(|(sig, _)| sig.eq_ignore_ascii_case(signature))
        .map(|(_, data)| data.as_slice())
}

fn refr_transform(fields: &[(String, Vec<u8>)]) -> (Option<[f32; 3]>, Option<[f32; 3]>, Option<f32>) {
    let data = subrecord(fields, "DATA");
    let mut position = None;
    let mut rotation = None;
    if let Some(data) = data
        && data.len() >= 24
    {
        let float = |offset: usize| {
            f32::from_le_bytes([
                data[offset],
                data[offset + 1],
                data[offset + 2],
                data[offset + 3],
            ])
        };
        position = Some([float(0), float(4), float(8)]);
        rotation = Some([float(12), float(16), float(20)]);
    }
    let scale = subrecord(fields, "XSCL").and_then(|bytes| {
        (bytes.len() >= 4).then(|| f32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
    });
    (position, rotation, scale)
}

fn normalize_model_logical(raw: &str) -> String {
    let lower = raw.replace('\\', "/").to_ascii_lowercase();
    let trimmed = lower.trim_start_matches('/');
    if trimmed.starts_with("meshes/") {
        trimmed.to_owned()
    } else {
        format!("meshes/{trimmed}")
    }
}

fn base_query_matches(query: &str, form_id: u32, editor_id: Option<&str>, full_name: Option<&str>) -> bool {
    let needle = query.trim();
    let hex = format!("{form_id:08X}");
    let low6 = format!("{:06X}", form_id & 0x00FF_FFFF);
    editor_id.is_some_and(|id| id.eq_ignore_ascii_case(needle))
        || full_name.is_some_and(|name| name.eq_ignore_ascii_case(needle))
        || hex.eq_ignore_ascii_case(needle)
        || low6.eq_ignore_ascii_case(needle)
        || format!("fallout4.esm:{low6}").eq_ignore_ascii_case(needle)
}

struct BasePlanWalk<'a> {
    bytes: &'a [u8],
    queries: &'a [String],
    matched_queries: HashSet<usize>,
    cells: BTreeMap<u32, BaseCellScan>,
}

impl<'a> BasePlanWalk<'a> {
    fn walk(&mut self, start: usize, end: usize, world: Option<u32>, cell: Option<u32>, group_type: Option<u32>) -> Result<()> {
        let limit = end.min(self.bytes.len());
        let mut offset = start;
        while offset + 4 <= limit {
            let sig = &self.bytes[offset..offset + 4];
            if sig == b"GRUP" {
                if offset + 24 > limit {
                    return Err(Error::Invalid("truncated GRUP header".to_owned()));
                }
                let group_size = u32_at(self.bytes, offset + 4)
                    .ok_or_else(|| Error::Invalid("bad GRUP size".to_owned()))?
                    as usize;
                if group_size < 24 || offset + group_size > limit {
                    return Err(Error::Invalid("GRUP extends past end of plugin".to_owned()));
                }
                let label = u32_at(self.bytes, offset + 8).unwrap_or(0);
                let typ = u32_at(self.bytes, offset + 12).unwrap_or(0);
                let mut next_world = world;
                let mut next_cell = cell;
                let mut next_type = Some(typ);
                match typ {
                    0 => {
                        next_world = None;
                        next_cell = None;
                    }
                    1 => {
                        next_world = Some(label);
                        next_cell = None;
                    }
                    6 | 8 | 9 | 10 => {
                        next_cell = Some(label);
                    }
                    _ => {}
                }
                self.walk(
                    offset + 24,
                    offset + group_size,
                    next_world,
                    next_cell,
                    next_type,
                )?;
                next_type = None;
                let _ = next_type;
                offset += group_size;
                continue;
            }
            if offset + 24 > limit {
                break;
            }
            let data_size = u32_at(self.bytes, offset + 4)
                .ok_or_else(|| Error::Invalid("bad record size".to_owned()))? as usize;
            let flags = u32_at(self.bytes, offset + 8)
                .ok_or_else(|| Error::Invalid("bad record flags".to_owned()))?;
            let form_id = u32_at(self.bytes, offset + 12)
                .ok_or_else(|| Error::Invalid("bad record FormID".to_owned()))?;
            let data_start = offset + 24;
            let done = data_start
                .checked_add(data_size)
                .filter(|end| *end <= limit)
                .ok_or_else(|| Error::Invalid("record extends past end of plugin".to_owned()))?;
            if sig == b"CELL" {
                let fields = parse_subrecords_owned(&self.bytes[data_start..done], flags);
                let editor_id = subrecord(&fields, "EDID").and_then(text_payload);
                let full_name = subrecord(&fields, "FULL").and_then(text_payload);
                let mut is_target = self.cells.contains_key(&form_id);
                for (index, query) in self.queries.iter().enumerate() {
                    if base_query_matches(query, form_id, editor_id.as_deref(), full_name.as_deref()) {
                        is_target = true;
                        self.matched_queries.insert(index);
                    }
                }
                if is_target {
                    let grid = subrecord(&fields, "XCLC").and_then(|xclc| {
                        (xclc.len() >= 8).then(|| {
                            (
                                i32::from_le_bytes([xclc[0], xclc[1], xclc[2], xclc[3]]),
                                i32::from_le_bytes([xclc[4], xclc[5], xclc[6], xclc[7]]),
                            )
                        })
                    });
                    let xcri = subrecord(&fields, "XCRI").and_then(|bytes| parse_xcri(bytes).ok());
                    self.cells.insert(
                        form_id,
                        BaseCellScan {
                            form_id,
                            editor_id,
                            full_name,
                            grid,
                            xcri,
                            refs: Vec::new(),
                        },
                    );
                }
            } else if sig == b"REFR"
                && let Some(cell_id) = cell
                && let Some(cell_scan) = self.cells.get_mut(&cell_id)
            {
                let fields = parse_subrecords_owned(&self.bytes[data_start..done], flags);
                cell_scan.refs.push(BaseRefScan {
                    form_id,
                    flags,
                    subrecords: fields,
                    group_type: group_type.unwrap_or(0),
                });
            }
            offset = done;
        }
        Ok(())
    }
}

fn collect_base_objects(
    bytes: &[u8],
    start: usize,
    end: usize,
    needed: &HashSet<u32>,
    out: &mut HashMap<u32, BaseObjectScan>,
) {
    let limit = end.min(bytes.len());
    let mut offset = start;
    while offset + 4 <= limit {
        if &bytes[offset..offset + 4] == b"GRUP" {
            if offset + 24 > limit {
                break;
            }
            let group_size = u32_at(bytes, offset + 4).unwrap_or(0) as usize;
            if group_size < 24 || offset + group_size > limit {
                break;
            }
            collect_base_objects(bytes, offset + 24, offset + group_size, needed, out);
            offset += group_size;
            continue;
        }
        if offset + 24 > limit {
            break;
        }
        let data_size = u32_at(bytes, offset + 4).unwrap_or(0) as usize;
        let flags = u32_at(bytes, offset + 8).unwrap_or(0);
        let form_id = u32_at(bytes, offset + 12).unwrap_or(0);
        let data_start = offset + 24;
        let Some(done) = data_start.checked_add(data_size).filter(|done| *done <= limit) else {
            break;
        };
        let sig = &bytes[offset..offset + 4];
        if needed.contains(&form_id) && sig != b"CELL" && sig != b"REFR" {
            let fields = parse_subrecords_owned(&bytes[data_start..done], flags);
            let editor_id = subrecord(&fields, "EDID").and_then(text_payload);
            let model = subrecord(&fields, "MODL").and_then(text_payload);
            out.entry(form_id).or_insert_with(|| BaseObjectScan {
                signature: String::from_utf8_lossy(sig).into_owned(),
                flags,
                editor_id,
                model,
            });
        }
        offset = done;
    }
}

const ALLOWED_PRECOMBINE_REF_SUBRECORDS: [&str; 6] =
    ["NAME", "DATA", "XSCL", "XLYR", "XMSP", "XALP"];

pub const SCRAP_SELECTABLE_CATEGORIES: [&str; 6] = [
    "debris",
    "foliage",
    "props",
    "vehicles",
    "structures",
    "workshop_objects",
];
pub const PROTECTED_SCRAP_CATEGORIES: [&str; 2] = ["terrain", "unknown"];

/// Classify a candidate for the safe-scrap policy.  Paths are normalized model
/// paths (without `meshes/` prefix is accepted) and editor ids are the base
/// object EDID.  The rule is deliberately conservative: unknown objects and
/// terrain stay protected unless a selectable category is explicitly chosen.
pub fn classify_scrap_category(editor_id: Option<&str>, model: Option<&str>) -> &'static str {
    let edid = editor_id.unwrap_or("").to_ascii_lowercase();
    let model = model
        .unwrap_or("")
        .replace('\\', "/")
        .to_ascii_lowercase();
    let haystack = format!("{edid} {model}");

    // Terrain, ground, water and world-space safety geometry is never scrap.
    if model.contains("landscape/terrain")
        || model.contains("/terrain/")
        || model.contains("water")
        || model.contains("ocean")
        || edid.contains("terrain")
        || edid.contains("water")
        || edid.contains("ocean")
    {
        return "terrain";
    }
    if model.starts_with("meshes/vehicles/") || haystack.contains("stationwagon") {
        return "vehicles";
    }
    if model.starts_with("meshes/architecture/")
        || model.contains("/architecture/")
        || edid.starts_with("house")
        || edid.contains("building")
        || edid.contains("wall")
        || edid.contains("floor")
        || edid.contains("roof")
        || edid.contains("stair")
        || edid.contains("foundation")
        || edid.contains("shack_single")
    {
        return "structures";
    }
    if model.starts_with("meshes/landscape/plants/")
        || model.starts_with("meshes/landscape/trees/")
        || edid.contains("tree")
        || edid.contains("flora")
        || edid.contains("vine")
        || edid.contains("branch")
        || edid.contains("leaf")
        || edid.contains("bush")
        || edid.contains("grass")
    {
        return "foliage";
    }
    let debris_words = [
        "trash", "garbage", "rubble", "debris", "leaf", "branch", "pile", "heap",
        "junk", "scrap", "broken", "burnt", "bottle", "cardboard", "package",
        "crate", "barrel", "tire", "bathtub", "toilet", "sink", "refrigerator",
        "marshscum", "privet", "hedge", "rubble", "dead",
    ];
    if debris_words.iter().any(|word| haystack.contains(word)) {
        return "debris";
    }
    if edid.starts_with("workshop_") || edid.contains("workshop") {
        return "workshop_objects";
    }
    if model.starts_with("meshes/setdressing/")
        || model.starts_with("meshes/interiors/")
        || edid.contains("playerhouse")
        || edid.contains("furniture")
        || edid.contains("lamp")
        || edid.contains("sign")
        || edid.contains("chair")
        || edid.contains("table")
        || edid.contains("rack")
        || edid.contains("booth")
        || edid.contains("cooler")
        || edid.contains("container")
    {
        return "props";
    }
    "unknown"
}

fn resolve_scrap_opt_in(requested: &[String]) -> Result<Vec<String>> {
    let mut selected = BTreeSet::new();
    for raw in requested {
        let normalized = raw.trim().to_ascii_lowercase().replace('-', "_");
        if normalized.is_empty() {
            continue;
        }
        if normalized == "all_except_terrain" || normalized == "all" {
            selected.extend(SCRAP_SELECTABLE_CATEGORIES.iter().map(|value| (*value).to_owned()));
            continue;
        }
        if PROTECTED_SCRAP_CATEGORIES.contains(&normalized.as_str()) {
            return Err(Error::Invalid(format!(
                "scrap category '{raw}' is always protected and cannot be opted in"
            )));
        }
        if SCRAP_SELECTABLE_CATEGORIES.contains(&normalized.as_str()) {
            selected.insert(normalized);
        } else {
            return Err(Error::Invalid(format!(
                "unknown scrap category '{raw}'; selectable: {} or all-except-terrain",
                SCRAP_SELECTABLE_CATEGORIES.join(", ")
            )));
        }
    }
    Ok(selected.into_iter().collect())
}

/// Build a read-only precombine eligibility plan from base `Fallout4.esm` CELL
/// records for the requested cells and compare it with the shipped XCRI pairs.
/// No files are written and active mod overrides are not merged (step 3b
/// starts from the base cells as golden references).
pub fn plan_base_precombine_cells(
    store: &Store,
    profile_name: &str,
    queries: &[String],
    game_path: Option<&Path>,
    scrap_opt_in_requested: &[String],
) -> Result<PrecombinePlanReport> {
    let profile = store.load_profile(profile_name)?;
    if profile.game != "fo4" {
        return Err(Error::Invalid(format!(
            "precombine plan is Fallout 4 only (profile '{}' is '{}')",
            profile_name, profile.game
        )));
    }
    if queries.is_empty() {
        return Err(Error::Invalid(
            "precombine plan requires at least one --cell (Editor ID or FormID/key)".to_owned(),
        ));
    }
    let effective_scrap_categories = resolve_scrap_opt_in(scrap_opt_in_requested)?;
    let install = games::detect_fo4(game_path)?
        .ok_or_else(|| Error::NotFound("Fallout 4 install not found".to_owned()))?;
    let data_dir = PathBuf::from(install.data_dir);
    let mut warnings = Vec::new();
    let mut expanded_queries = Vec::new();
    let needs_alias = queries.iter().any(|query| {
        let trimmed = query.trim();
        !trimmed.chars().all(|ch| ch.is_ascii_hexdigit() || ch == ':' || ch == ' ')
    });
    let alias_index = if needs_alias {
        Some(records::index_profile_plugins(
            store,
            profile_name,
            game_path,
            None,
            &PluginsSyncOptions::default(),
            |_| {},
        )?)
    } else {
        None
    };
    for query in queries {
        let trimmed = query.trim();
        let mut resolved = trimmed.to_owned();
        if let Some(index) = alias_index.as_ref()
            && !trimmed.chars().all(|ch| ch.is_ascii_hexdigit() || ch == ':')
            && let Some(conflict) = index.conflicts.iter().find(|conflict| {
                conflict.signature == "CELL"
                    && (conflict
                        .editor_id
                        .as_deref()
                        .is_some_and(|id| id.eq_ignore_ascii_case(trimmed))
                        || conflict
                            .full_name
                            .as_deref()
                            .is_some_and(|name| name.eq_ignore_ascii_case(trimmed)))
            })
        {
            let owner = conflict
                .key
                .split(':')
                .next()
                .unwrap_or("")
                .to_ascii_lowercase();
            if owner == "fallout4.esm" {
                resolved = conflict.key.clone();
            } else {
                warnings.push(format!(
                    "cell query '{query}' resolves to {} from {owner}; the base planner can only plan cells owned by Fallout4.esm",
                    conflict.key
                ));
            }
        }
        expanded_queries.push(resolved);
    }
    let queries = expanded_queries.as_slice();
    let Some(base_path) = resolve_ci(&data_dir, "Fallout4.esm") else {
        return Err(Error::NotFound("Fallout4.esm not found in Data".to_owned()));
    };
    let bytes = std::fs::read(&base_path)?;
    let (data_end, _masters) = parse_plugin_header(&bytes)?;
    let mut walk = BasePlanWalk {
        bytes: &bytes,
        queries,
        matched_queries: HashSet::new(),
        cells: BTreeMap::new(),
    };
    walk.walk(data_end, bytes.len(), None, None, None)?;
    for (index, query) in queries.iter().enumerate() {
        if !walk.matched_queries.contains(&index) {
            warnings.push(format!(
                "cell query '{query}' did not match a base Fallout4.esm CELL record"
            ));
        }
    }
    let mut needed_objects = HashSet::new();
    for cell in walk.cells.values() {
        for reference in &cell.refs {
            if let Some(name) = subrecord(&reference.subrecords, "NAME")
                && name.len() >= 4
                && let Some(value) = u32_at(name, 0)
            {
                needed_objects.insert(value);
            }
        }
    }
    let mut objects = HashMap::new();
    collect_base_objects(&bytes, data_end, bytes.len(), &needed_objects, &mut objects);
    let (archive_names, _archives_scanned, archive_warnings) = load_base_archive_names(&data_dir);
    warnings.extend(archive_warnings);
    let mut cells = Vec::new();
    for cell in walk.cells.into_values() {
        let base_hash_by_ref: HashMap<u32, String> = cell
            .xcri
            .as_ref()
            .map(|xcri| {
                xcri.pairs
                    .iter()
                    .filter_map(|(reference, mesh_hash)| {
                        u32::from_str_radix(reference, 16)
                            .ok()
                            .map(|form_id| (form_id, mesh_hash.clone()))
                    })
                    .collect()
            })
            .unwrap_or_default();
        let mut refs = Vec::new();
        let mut exclusion_counts: BTreeMap<String, usize> = BTreeMap::new();
        let mut eligible_in_base = 0usize;
        let mut eligible_not_in_base = 0usize;
        let mut eligible_not_in_base_sample = Vec::new();
        let mut model_missing = 0usize;
        let mut eligible_by_scrap_category: BTreeMap<String, usize> = BTreeMap::new();
        let mut leave_uncombined = 0usize;
        let mut leave_uncombined_by_scrap_category: BTreeMap<String, usize> = BTreeMap::new();
        let mut protected_unknown_candidates = 0usize;
        for reference in &cell.refs {
            let name_form = subrecord(&reference.subrecords, "NAME")
                .and_then(|name| (name.len() >= 4).then(|| u32_at(name, 0)).flatten());
            let object = name_form.and_then(|form| objects.get(&form));
            let mut reasons = Vec::new();
            if reference.group_type != 9 {
                reasons.push(format!("group type {} (not temporary children)", reference.group_type));
            }
            if !matches!(reference.flags & !RECORD_FLAG_COMPRESSED, 0 | 0x8000) {
                reasons.push(format!(
                    "reference flags 0x{:X}",
                    reference.flags & !RECORD_FLAG_COMPRESSED
                ));
            }
            if subrecord(&reference.subrecords, "NAME").is_none()
                || subrecord(&reference.subrecords, "DATA").is_none()
            {
                reasons.push("missing NAME or DATA".to_owned());
            }
            let Some(object) = object else {
                reasons.push("base object record not found".to_owned());
                let (position, rotation, scale) = refr_transform(&reference.subrecords);
                refs.push(PrecombineBaseRefPlan {
                    refr_form_id: format!("{:08X}", reference.form_id),
                    base_form_id: name_form.map(|form| format!("{form:08X}")),
                    base_signature: None,
                    base_editor_id: None,
                    base_flags: 0,
                    model: None,
                    group_type: reference.group_type,
                    ref_flags: reference.flags & !RECORD_FLAG_COMPRESSED,
                    subrecords: reference
                        .subrecords
                        .iter()
                        .map(|(sig, _)| sig.clone())
                        .collect(),
                    scale,
                    position,
                    rotation,
                    in_base_xcri: base_hash_by_ref.contains_key(&reference.form_id),
                    base_xcri_hash: base_hash_by_ref.get(&reference.form_id).cloned(),
                    eligible: false,
                    exclusion_reasons: reasons.clone(),
                    scrap_category: None,
                    scrap_leave_uncombined: false,
                    active_override_plugin: None,
                    active_in_xcri: base_hash_by_ref.contains_key(&reference.form_id),
                    active_xcri_hash: base_hash_by_ref.get(&reference.form_id).cloned(),
                    active_deleted_by_override: false,
                    active_eligible: false,
                    active_base_record_changed: false,
                });
                for reason in reasons {
                    *exclusion_counts.entry(reason).or_insert(0) += 1;
                }
                continue;
            };
            let scrap_category = classify_scrap_category(
                object.editor_id.as_deref(),
                object.model.as_deref(),
            );
            let scrap_selected = effective_scrap_categories
                .iter()
                .any(|category| category == scrap_category);
            if !matches!(object.signature.as_str(), "STAT" | "SCOL") {
                reasons.push(format!("base type {}", object.signature));
            }
            if object.flags & 0x0080_0000 != 0 {
                reasons.push("base marker flag (0x800000)".to_owned());
            }
            let model_logical = object.model.as_deref().map(normalize_model_logical);
            let model_found = model_logical
                .as_ref()
                .is_some_and(|model| archive_names.contains_key(model));
            if object.model.is_none() {
                reasons.push("base record has no MODL".to_owned());
            } else if !model_found {
                model_missing += 1;
                reasons.push("base model missing from base mesh archives".to_owned());
            }
            for (sig, _) in &reference.subrecords {
                if !ALLOWED_PRECOMBINE_REF_SUBRECORDS
                    .iter()
                    .any(|allowed| sig.eq_ignore_ascii_case(allowed))
                {
                    reasons.push(format!("reference subrecord {sig}"));
                }
            }
            let eligible = reasons.is_empty();
            if eligible {
                *eligible_by_scrap_category
                    .entry(scrap_category.to_owned())
                    .or_insert(0) += 1;
                if scrap_category == "unknown" {
                    protected_unknown_candidates += 1;
                }
                if scrap_selected {
                    leave_uncombined += 1;
                    *leave_uncombined_by_scrap_category
                        .entry(scrap_category.to_owned())
                        .or_insert(0) += 1;
                }
                if base_hash_by_ref.contains_key(&reference.form_id) {
                    eligible_in_base += 1;
                } else {
                    eligible_not_in_base += 1;
                    if eligible_not_in_base_sample.len() < 12 {
                        eligible_not_in_base_sample.push(format!(
                            "{:08X}{}",
                            reference.form_id,
                            object
                                .editor_id
                                .as_deref()
                                .map(|id| format!(" ({id})"))
                                .unwrap_or_default()
                        ));
                    }
                }
            } else {
                for reason in &reasons {
                    *exclusion_counts.entry(reason.clone()).or_insert(0) += 1;
                }
            }
            let (position, rotation, scale) = refr_transform(&reference.subrecords);
            refs.push(PrecombineBaseRefPlan {
                refr_form_id: format!("{:08X}", reference.form_id),
                base_form_id: name_form.map(|form| format!("{form:08X}")),
                base_signature: Some(object.signature.clone()),
                base_editor_id: object.editor_id.clone(),
                base_flags: object.flags & !RECORD_FLAG_COMPRESSED,
                model: object.model.clone(),
                group_type: reference.group_type,
                ref_flags: reference.flags & !RECORD_FLAG_COMPRESSED,
                subrecords: reference
                    .subrecords
                    .iter()
                    .map(|(sig, _)| sig.clone())
                    .collect(),
                scale,
                position,
                rotation,
                in_base_xcri: base_hash_by_ref.contains_key(&reference.form_id),
                base_xcri_hash: base_hash_by_ref.get(&reference.form_id).cloned(),
                eligible,
                exclusion_reasons: reasons,
                scrap_category: Some(scrap_category.to_owned()),
                scrap_leave_uncombined: eligible && scrap_selected,
                active_override_plugin: None,
                active_in_xcri: base_hash_by_ref.contains_key(&reference.form_id),
                active_xcri_hash: base_hash_by_ref.get(&reference.form_id).cloned(),
                active_deleted_by_override: false,
                active_eligible: eligible,
                active_base_record_changed: false,
            });
        }
        refs.sort_by_key(|reference| reference.refr_form_id.clone());
        let eligible = refs.iter().filter(|reference| reference.eligible).count();
        let base_xcri_not_eligible = refs
            .iter()
            .filter(|reference| reference.in_base_xcri && !reference.eligible)
            .count();
        warnings.extend(
            cell.xcri
                .as_ref()
                .map(|xcri| xcri.warnings.clone())
                .unwrap_or_default(),
        );
        cells.push(PrecombineBaseCellPlan {
            key: format!("fallout4.esm:{:06X}", cell.form_id & 0x00FF_FFFF),
            editor_id: cell.editor_id,
            full_name: cell.full_name,
            grid: cell.grid,
            refs_seen: cell.refs.len(),
            candidates: refs.len(),
            eligible,
            base_xcri_meshes: cell.xcri.as_ref().map(|xcri| xcri.mesh_count),
            base_xcri_pairs: cell.xcri.as_ref().map(|xcri| xcri.pair_count),
            xcri_mesh_hashes: cell
                .xcri
                .as_ref()
                .map(|xcri| xcri.mesh_hashes.clone())
                .unwrap_or_default(),
            eligible_in_base_xcri: eligible_in_base,
            eligible_not_in_base_xcri: eligible_not_in_base,
            base_xcri_not_eligible,
            model_missing,
            exclusion_counts,
            eligible_not_in_base_sample,
            eligible_by_scrap_category,
            leave_uncombined,
            leave_uncombined_by_scrap_category,
            protected_unknown_candidates,
            refs,
            active_winning_plugin: None,
            active_xcri_present: cell.xcri.is_some(),
            active_pcmb_present: cell.xcri.is_some(),
            active_precombines_enabled: cell.xcri.is_some(),
            active_xcri_mesh_hashes: cell
                .xcri
                .as_ref()
                .map(|xcri| xcri.mesh_hashes.clone())
                .unwrap_or_default(),
            active_xcri_unmatched_pairs: 0,
            active_notes: Vec::new(),
        });
    }
    Ok(PrecombinePlanReport {
        profile: profile_name.to_owned(),
        game: profile.game,
        source_plugin: base_path.display().to_string(),
        source_note: "base Fallout4.esm only; active mod overrides are not merged yet (read-only step 3b planner)".to_owned(),
        cells,
        scrap_opt_in: scrap_opt_in_requested.to_vec(),
        effective_scrap_categories,
        protected_scrap_categories: PROTECTED_SCRAP_CATEGORIES
            .iter()
            .map(|value| (*value).to_owned())
            .collect(),
        warnings,
    })
}


/// Build a precombine plan with active-profile CELL/REFR/object overrides
/// applied on top of the base Fallout4.esm plan. Read-only.
///
/// The active winning CELL decides whether the cell still has precombines
/// enabled (`XCRI` + `PCMB`) and which XCRI hash buckets/pairs are effective.
/// Winning REFR/STAT/SCOL overrides update transforms, base models and
/// existence flags for the builder; base fields remain available for
/// diagnostics.
pub fn plan_profile_precombine_cells(
    store: &Store,
    profile_name: &str,
    queries: &[String],
    game_path: Option<&Path>,
    scrap_opt_in_requested: &[String],
) -> Result<PrecombinePlanReport> {
    let mut report =
        plan_base_precombine_cells(store, profile_name, queries, game_path, scrap_opt_in_requested)?;
    report.source_note =
        "base Fallout4.esm plan overlaid with active profile CELL/REFR/STAT/SCOL winners".to_owned();
    let index = records::index_profile_plugins(
        store,
        profile_name,
        game_path,
        None,
        &PluginsSyncOptions::default(),
        |_| {},
    )?;
    report.warnings.extend(index.warnings.clone());
    let conflicts: HashMap<String, &records::ConflictRecord> = index
        .conflicts
        .iter()
        .map(|conflict| (conflict.key.to_ascii_lowercase(), conflict))
        .collect();
    let plugin_paths: HashMap<usize, PathBuf> = index
        .plugins
        .iter()
        .map(|plugin| (plugin.order, PathBuf::from(&plugin.path)))
        .collect();
    let mut masters_cache: HashMap<usize, Vec<String>> = HashMap::new();
    let plugin_by_name: HashMap<String, (usize, PathBuf, Vec<String>)> = index
        .plugins
        .iter()
        .map(|plugin| {
            (
                plugin.name.to_ascii_lowercase(),
                (
                    plugin.order,
                    PathBuf::from(&plugin.path),
                    plugin.masters.clone(),
                ),
            )
        })
        .collect();
    let mut plugin_summaries: HashMap<usize, Vec<records::PluginRecordSummary>> = HashMap::new();
    type SingleObjectRecord = Option<(String, String, Option<String>, u32)>;
    let mut single_object_cache: HashMap<String, SingleObjectRecord> = HashMap::new();

    let read_winner = |conflict: &records::ConflictRecord,
                           masters_cache: &mut HashMap<usize, Vec<String>>|
     -> Result<Option<(String, records::RawRecord, Vec<String>)>> {
        let Some(provider) = conflict.providers.last() else {
            return Ok(None);
        };
        let Some(path) = plugin_paths.get(&provider.plugin_order) else {
            return Ok(None);
        };
        let masters = if let Some(cached) = masters_cache.get(&provider.plugin_order) {
            cached.clone()
        } else {
            let masters = records::read_plugin_header(path)
                .map(|header| header.masters)
                .unwrap_or_default();
            masters_cache.insert(provider.plugin_order, masters.clone());
            masters
        };
        let raw = records::read_raw_record(path, provider.offset)?;
        Ok(Some((provider.plugin_name.clone(), raw, masters)))
    };

    for cell in &mut report.cells {
        cell.active_notes.clear();
        let cell_key_lower = cell.key.to_ascii_lowercase();
        if let Some(conflict) = conflicts.get(&cell_key_lower)
            && let Some((winner_plugin, raw, _masters)) =
                read_winner(conflict, &mut masters_cache)?
        {
            cell.active_winning_plugin = Some(winner_plugin.clone());
            let mut pair_map: HashMap<String, String> = HashMap::new();
            let mut mesh_hashes = Vec::new();
            let mut xcri_present = false;
            if let Some(xcri_payload) = raw_field(&raw, "XCRI") {
                xcri_present = true;
                match parse_xcri(xcri_payload) {
                    Ok(xcri) => {
                        mesh_hashes = xcri.mesh_hashes.clone();
                        for (reference, hash) in &xcri.pairs {
                            pair_map.insert(reference.to_ascii_uppercase(), hash.to_ascii_uppercase());
                        }
                        cell.active_notes.extend(xcri.warnings);
                    }
                    Err(error) => {
                        cell.active_xcri_present = false;
                        cell.active_precombines_enabled = false;
                        cell.active_notes.push(format!(
                            "winning CELL from {winner_plugin} has unreadable XCRI: {error}"
                        ));
                        cell.active_xcri_mesh_hashes.clear();
                        for reference in &mut cell.refs {
                            reference.active_in_xcri = false;
                            reference.active_xcri_hash = None;
                            reference.active_eligible = false;
                        }
                        continue;
                    }
                }
            }
            let pcmb_present = raw_field(&raw, "PCMB").is_some();
            cell.active_xcri_present = xcri_present;
            cell.active_pcmb_present = pcmb_present;
            cell.active_precombines_enabled = xcri_present && pcmb_present;
            cell.active_xcri_mesh_hashes = mesh_hashes.clone();
            if let Some(editor_id) = raw_field(&raw, "EDID").and_then(text_payload) {
                cell.editor_id = Some(editor_id);
            }
            if let Some(full_name) = raw_field(&raw, "FULL").and_then(text_payload) {
                cell.full_name = Some(full_name);
            }
            if !cell.active_precombines_enabled {
                cell.active_notes.push(format!(
                    "winning CELL from {winner_plugin} has no effective precombines (XCRI present: {xcri_present}, PCMB present: {pcmb_present})"
                ));
            }
            for reference in &mut cell.refs {
                let low6 = reference
                    .refr_form_id
                    .chars()
                    .rev()
                    .take(6)
                    .collect::<String>()
                    .chars()
                    .rev()
                    .collect::<String>()
                    .to_ascii_uppercase();
                reference.active_in_xcri = pair_map.contains_key(&low6);
                reference.active_xcri_hash = pair_map.get(&low6).cloned();
                reference.active_eligible = reference.active_in_xcri
                    && !reference.active_deleted_by_override
                    && reference.model.is_some();
            }
            let matched_low6: HashSet<String> = cell
                .refs
                .iter()
                .filter(|reference| reference.active_in_xcri)
                .map(|reference| {
                    reference
                        .refr_form_id
                        .chars()
                        .rev()
                        .take(6)
                        .collect::<String>()
                        .chars()
                        .rev()
                        .collect::<String>()
                        .to_ascii_uppercase()
                })
                .collect();
            cell.active_xcri_unmatched_pairs = pair_map
                .keys()
                .filter(|key| !matched_low6.contains(*key))
                .count();
            if cell.active_xcri_unmatched_pairs > 0 {
                cell.active_notes.push(format!(
                    "{} active XCRI pair(s) refer to references not present in the base cell temporary children; builder will skip this cell",
                    cell.active_xcri_unmatched_pairs
                ));
            }
        } else {
            cell.active_winning_plugin = Some("Fallout4.esm".to_owned());
            cell.active_precombines_enabled =
                cell.active_xcri_present && cell.active_pcmb_present;
        }

        let ref_keys: Vec<String> = cell
            .refs
            .iter()
            .map(|reference| {
                let low6 = reference
                    .refr_form_id
                    .chars()
                    .rev()
                    .take(6)
                    .collect::<String>()
                    .chars()
                    .rev()
                    .collect::<String>()
                    .to_ascii_uppercase();
                format!("fallout4.esm:{low6}").to_ascii_lowercase()
            })
            .collect();
        for (reference, key) in cell
            .refs
            .iter_mut()
            .zip(ref_keys.iter())
        {
            let Some(conflict) = conflicts.get(key) else {
                continue;
            };
            let Some((winner_plugin, raw, masters)) =
                read_winner(conflict, &mut masters_cache)?
            else {
                continue;
            };
            reference.active_override_plugin = Some(winner_plugin.clone());
            let ref_fields: Vec<(String, Vec<u8>)> = raw
                .fields
                .iter()
                .map(|field| (field.signature.clone(), field.data.clone()))
                .collect();
            reference.ref_flags = raw.flags & !RECORD_FLAG_COMPRESSED;
            reference.subrecords = raw.fields.iter().map(|field| field.signature.clone()).collect();
            if raw.flags & RECORD_FLAG_DELETED != 0 {
                reference.active_deleted_by_override = true;
                cell.active_notes.push(format!(
                    "{} is deleted by active override {winner_plugin}",
                    reference.refr_form_id
                ));
            }
            // Active overrides commonly add metadata (XLRL/XBSD/etc.) and may
            // change flags while the winning XCRI still keeps the reference.
            // The active XCRI membership is authoritative for precombines, so
            // these are not treated as builder exclusions; deleted refs are
            // skipped separately below.
            let (position, rotation, scale) = refr_transform(&ref_fields);
            if let Some(position) = position {
                reference.position = Some(position);
            }
            if let Some(rotation) = rotation {
                reference.rotation = Some(rotation);
            }
            if let Some(scale) = scale {
                reference.scale = Some(scale);
            }
            if let Some(name_bytes) = subrecord(&ref_fields, "NAME")
                && name_bytes.len() >= 4
                && let Some(raw_form) = u32_at(name_bytes, 0)
            {
                let object_key = canonical_form_key(&winner_plugin, &masters, raw_form);
                let base_key = format!(
                    "fallout4.esm:{}",
                    reference
                        .base_form_id
                        .as_deref()
                        .unwrap_or("000000")
                        .chars()
                        .rev()
                        .take(6)
                        .collect::<String>()
                        .chars()
                        .rev()
                        .collect::<String>()
                );
                if let Some(object_conflict) = conflicts.get(&object_key.to_ascii_lowercase()) {
                    if let Some((_object_plugin, object_raw, _)) =
                        read_winner(object_conflict, &mut masters_cache)?
                    {
                        reference.active_base_record_changed = true;
                        if let Some(model) = raw_field(&object_raw, "MODL").and_then(text_payload) {
                            reference.model = Some(model);
                        }
                        if let Some(editor_id) =
                            raw_field(&object_raw, "EDID").and_then(text_payload)
                        {
                            reference.base_editor_id = Some(editor_id);
                        }
                        reference.base_flags = object_raw.flags & !RECORD_FLAG_COMPRESSED;
                        reference.base_signature = Some(object_conflict.signature.clone());
                    }
                } else if object_key.eq_ignore_ascii_case(&base_key) {
                    // Same base object, only REFR fields changed.
                } else {
                    // Object defined as a single-provider record by an active mod
                    // plugin (not present in the multi-provider conflict list).
                    let cached = if let Some(entry) = single_object_cache.get(&object_key.to_ascii_lowercase()) {
                        entry.clone()
                    } else {
                        let mut resolved = None;
                        let owner = owner_of_key(&object_key).to_ascii_lowercase();
                        if let Some((order, path, object_masters)) = plugin_by_name.get(&owner) {
                            if !plugin_summaries.contains_key(order)
                                && let Ok(summaries) = records::list_plugin_records(path)
                            {
                                plugin_summaries.insert(*order, summaries);
                            }
                            if let Some(summaries) = plugin_summaries.get(order) {
                                for summary in summaries {
                                    let key = canonical_form_key(
                                        &owner,
                                        object_masters,
                                        summary.raw_form_id,
                                    );
                                    if !key.eq_ignore_ascii_case(&object_key) {
                                        continue;
                                    }
                                    if let Ok(object_raw) =
                                        records::read_raw_record(path, summary.offset)
                                    {
                                        let model = raw_field(&object_raw, "MODL")
                                            .and_then(text_payload);
                                        let editor_id = raw_field(&object_raw, "EDID")
                                            .and_then(text_payload);
                                        resolved = Some((
                                            summary.signature.clone(),
                                            editor_id.unwrap_or_default(),
                                            model,
                                            object_raw.flags & !RECORD_FLAG_COMPRESSED,
                                        ));
                                    }
                                    break;
                                }
                            }
                        }
                        single_object_cache.insert(object_key.to_ascii_lowercase(), resolved.clone());
                        resolved
                    };
                    if let Some((signature, editor_id, model, flags)) = cached {
                        reference.active_base_record_changed = true;
                        reference.base_signature = Some(signature);
                        reference.base_flags = flags;
                        if !editor_id.is_empty() {
                            reference.base_editor_id = Some(editor_id);
                        }
                        reference.model = model;
                    } else {
                        reference.model = None;
                        cell.active_notes.push(format!(
                            "{} active override {winner_plugin} points at object {object_key} that could not be resolved",
                            reference.refr_form_id
                        ));
                    }
                }
            }
            if reference.active_in_xcri {
                reference.active_eligible =
                    !reference.active_deleted_by_override && reference.model.is_some();
            }
        }
    }
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "modsmith-precombines-test-{tag}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|value| value.as_nanos())
                .unwrap_or(0)
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn record(sig: &[u8; 4], form_id: u32, flags: u32, data: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(sig);
        out.extend_from_slice(&(data.len() as u32).to_le_bytes());
        out.extend_from_slice(&flags.to_le_bytes());
        out.extend_from_slice(&form_id.to_le_bytes());
        out.extend_from_slice(&[0u8; 8]);
        out.extend_from_slice(data);
        out
    }

    fn sub(sig: &[u8; 4], payload: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(sig);
        out.extend_from_slice(&(payload.len() as u16).to_le_bytes());
        out.extend_from_slice(payload);
        out
    }

    fn group(label: [u8; 4], group_type: u32, content: &[u8]) -> Vec<u8> {
        let size = 24 + content.len();
        let mut out = Vec::new();
        out.extend_from_slice(b"GRUP");
        out.extend_from_slice(&(size as u32).to_le_bytes());
        out.extend_from_slice(&label);
        out.extend_from_slice(&group_type.to_le_bytes());
        out.extend_from_slice(&[0u8; 8]);
        out.extend_from_slice(content);
        out
    }

    fn plugin_header(masters: &[&str]) -> Vec<u8> {
        let mut data = Vec::new();
        data.extend(sub(b"HEDR", &[0u8; 12]));
        for master in masters {
            let mut payload = master.as_bytes().to_vec();
            payload.push(0);
            data.extend(sub(b"MAST", &payload));
            data.extend(sub(b"DATA", &[0u8; 8]));
        }
        let mut out = Vec::new();
        out.extend_from_slice(b"TES4");
        out.extend_from_slice(&(data.len() as u32).to_le_bytes());
        out.extend_from_slice(&[0u8; 16]);
        out.extend_from_slice(&data);
        out
    }

    #[test]
    fn ini_set_preserves_comments_sections_and_updates_existing_key() {
        let text = "; header\n[General]\nbEnabled=1\n\n[Cache]\n; where\niCacheLocation=0\nsCacheFolder=\n";
        let (updated, changed) = ini_set_text(text, "Cache", "iCacheLocation", "2");
        assert!(changed);
        assert!(updated.contains("; header\n[General]\nbEnabled=1"));
        assert!(updated.contains("; where\niCacheLocation=2"));
        let (again, changed_again) = ini_set_text(&updated, "Cache", "iCacheLocation", "2");
        assert!(!changed_again);
        assert_eq!(again, updated);
        let (added, added_changed) = ini_set_text(&updated, "Pipeline", "iBakeMode", "1");
        assert!(added_changed);
        assert!(added.contains("[Pipeline]\niBakeMode=1"));
        assert_eq!(ini_get_from_text(&added, "Pipeline", "iBakeMode").as_deref(), Some("1"));
    }

    fn ini_get_from_text(text: &str, section: &str, key: &str) -> Option<String> {
        let mut current = String::new();
        let mut found = None;
        for line in text.lines() {
            let trimmed = line.trim();
            if let Some(rest) = trimmed.strip_prefix('[').and_then(|rest| rest.strip_suffix(']')) {
                current = rest.trim().to_owned();
                continue;
            }
            if current.eq_ignore_ascii_case(section)
                && let Some((left, right)) = trimmed.split_once('=')
                && left.trim().eq_ignore_ascii_case(key)
            {
                found = Some(right.trim().to_owned());
            }
        }
        found
    }

    #[test]
    fn settings_are_read_from_plugin_ini_with_mcm_override() {
        let dir = temp_dir("ini");
        let ini = dir.join("RuntimeBaker.ini");
        let mcm = dir.join("RuntimeBaker.mcm.ini");
        std::fs::write(
            &ini,
            "[Pipeline]\niBakeMode=0\niPrevisQuality=2\nbOptimizeIntactCells=1\n\n[Cache]\niCacheLocation=0\n",
        )
        .unwrap();
        std::fs::write(&mcm, "[Pipeline]\niBakeMode=1\n").unwrap();
        let settings = settings_from_files(&ini, Some(&mcm));
        assert_eq!(settings.bake_mode, 1);
        assert_eq!(settings.previs_quality, 2);
        assert!(settings.optimize_intact_cells);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn detection_finds_layout_version_and_default_cache() {
        let dir = temp_dir("detect");
        let data = dir.join("Data");
        std::fs::create_dir_all(data.join("F4SE/Plugins/RuntimeBaker")).unwrap();
        std::fs::create_dir_all(data.join("MCM/Config/RuntimeBaker")).unwrap();
        std::fs::write(data.join("F4SE/Plugins/RuntimeBaker.dll"), b"dll").unwrap();
        std::fs::write(
            data.join("F4SE/Plugins/RuntimeBaker/RuntimeBakerOffline.exe"),
            b"exe",
        )
        .unwrap();
        std::fs::write(
            data.join("F4SE/Plugins/RuntimeBaker.ini"),
            "; Precombines Baker 1.4.3 settings. Missing keys and invalid values use the defaults shown here.\n[General]\nbEnabled=1\n",
        )
        .unwrap();
        std::fs::write(
            data.join("MCM/Config/RuntimeBaker/config.json"),
            r#"{"displayName":"Precombines Baker","content":[{"text":"Precombines Baker 1.4.3. Changes apply after you restart the game."}]}"#,
        )
        .unwrap();
        std::fs::write(dir.join("f4se_loader.exe"), b"loader").unwrap();
        std::fs::create_dir_all(dir.join("Runtime Baker Cache")).unwrap();
        let (paths, settings) = detect_tool(&data, &dir, None);
        assert!(paths.installed && paths.complete);
        assert_eq!(paths.version.as_deref(), Some("1.4.3"));
        assert!(settings.enabled);
        assert!(paths.cache_exists);
        assert!(paths.cache_dir.ends_with("Runtime Baker Cache"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn known_conflicts_warn_for_prp_and_incompatible_mods() {
        let names = vec![
            "PRP.esp".to_owned(),
            "BROC.esp".to_owned(),
            "Precombines Runtime Breaker.esp".to_owned(),
            "Scrap Everything - Ultimate Edition.esp".to_owned(),
        ];
        let (warnings, notes) = known_compat_findings(&names);
        assert!(warnings.iter().any(|line| line.contains("PRP.esp")));
        assert!(warnings.iter().any(|line| line.contains("BROC.esp")));
        assert!(warnings.iter().any(|line| line.contains("Runtime Breaker")));
        assert!(notes.iter().any(|line| line.contains("Scrap Everything")));
    }

    #[test]
    fn scanner_tracks_interior_and_exterior_cell_context() {
        let mut interior_group = Vec::new();
        let cell_edid = sub(b"EDID", b"TestCell\0");
        interior_group.extend(record(b"CELL", 0x0000_0101, 0, &cell_edid));
        let mut refs = Vec::new();
        refs.extend(record(b"REFR", 0x0000_0202, 0, &[]));
        interior_group.extend(group([0x01, 0x01, 0x00, 0x00], 6, &refs));
        let interior_top = group(*b"CELL", 0, &group([1, 0, 0, 0], 2, &group([1, 0, 0, 0], 3, &interior_group)));

        let world_cell = record(b"CELL", 0x0000_0303, 0, &[]);
        let mut world_refs = Vec::new();
        world_refs.extend(record(b"REFR", 0x0000_0404, 0, &[]));
        let world_children = group([0x03, 0x03, 0x00, 0x00], 6, &world_refs);
        let mut world_group_content = Vec::new();
        world_group_content.extend(world_cell);
        world_group_content.extend(world_children);
        let world_top = group(*b"WRLD", 0, &{
            let mut content = record(b"WRLD", 0x0000_0010, 0, &[]);
            content.extend(group([0x10, 0x00, 0x00, 0x00], 1, &world_group_content));
            content
        });

        let mut bytes = plugin_header(&["Fallout4.esm"]);
        bytes.extend(interior_top);
        bytes.extend(world_top);
        let scans = scan_plugin_structure(&bytes).unwrap();
        let cell = scans.iter().find(|info| info.signature == "CELL" && info.raw_form_id == 0x101).unwrap();
        assert_eq!(cell.editor_id.as_deref(), Some("TestCell"));
        let interior_ref = scans.iter().find(|info| info.signature == "REFR" && info.raw_form_id == 0x202).unwrap();
        assert_eq!(interior_ref.cell_raw, Some(0x101));
        assert_eq!(interior_ref.world_raw, None);
        let exterior_ref = scans.iter().find(|info| info.signature == "REFR" && info.raw_form_id == 0x404).unwrap();
        assert_eq!(exterior_ref.cell_raw, Some(0x303));
        assert_eq!(exterior_ref.world_raw, Some(0x10));
    }

    fn test_tool_game(tag: &str) -> (PathBuf, PathBuf) {
        let root = temp_dir(tag);
        let data = root.join("Data");
        std::fs::create_dir_all(data.join("F4SE/Plugins/RuntimeBaker")).unwrap();
        std::fs::write(data.join("F4SE/Plugins/RuntimeBaker.dll"), b"dll").unwrap();
        std::fs::write(
            data.join("F4SE/Plugins/RuntimeBaker/RuntimeBakerOffline.exe"),
            b"exe",
        )
        .unwrap();
        std::fs::write(
            data.join("F4SE/Plugins/RuntimeBaker.ini"),
            "; Precombines Baker 1.4.3 settings.\n[General]\nbEnabled=1\n\n[Pipeline]\niBakeMode=0\niPrevisQuality=2\n",
        )
        .unwrap();
        std::fs::create_dir_all(root.join("compat/pfx/drive_c")).unwrap();
        (root, data)
    }

    #[test]
    fn set_setting_updates_plugin_ini_and_mcm_override_with_backup() {
        let (game_root, data) = test_tool_game("set-setting");
        let store = Store::open(temp_root_for(&game_root)).unwrap();
        store.create_profile("test", "fo4").unwrap();
        let mcm_dir = data.join("MCM/Settings");
        std::fs::create_dir_all(&mcm_dir).unwrap();
        let mcm = mcm_dir.join("RuntimeBaker.ini");
        std::fs::write(&mcm, "[Pipeline]\niBakeMode=0\n").unwrap();
        let err = set_setting(
            &store,
            "test",
            "bake-mode",
            "1",
            Some(&game_root),
            None,
            false,
            false,
        )
        .unwrap_err();
        assert!(err.to_string().contains("--yes"));
        let report = set_setting(
            &store,
            "test",
            "bake-mode",
            "1",
            Some(&game_root),
            None,
            false,
            true,
        )
        .unwrap();
        assert!(report.changed);
        assert!(report.setting == "bake-mode");
        assert!(report.previous.as_deref() == Some("0"));
        assert!(report.value == "1");
        assert!(report.backup.is_some());
        let ini_text = std::fs::read_to_string(data.join("F4SE/Plugins/RuntimeBaker.ini")).unwrap();
        assert!(ini_text.contains("iBakeMode=1"));
        assert!(!ini_text.contains("bPrevisQuality"));
        let mcm_text = std::fs::read_to_string(&mcm).unwrap();
        assert!(mcm_text.contains("iBakeMode=1"));
        let (_, settings) = detect_tool(&data, &game_root, None);
        assert_eq!(settings.bake_mode, 1);
        let _ = std::fs::remove_dir_all(&game_root);
        let _ = std::fs::remove_dir_all(store.root().parent().unwrap().join("store"));
    }

    fn temp_root_for(game_root: &Path) -> PathBuf {
        game_root.join("store")
    }

    #[test]
    fn offline_baker_dry_run_builds_proton_command_for_deployed_profile() {
        let (game_root, _data) = test_tool_game("offline-dry");
        let store = Store::open(temp_root_for(&game_root)).unwrap();
        store.create_profile("test", "fo4").unwrap();
        let proton = game_root.join("fake-proton");
        std::fs::write(&proton, "#!/bin/sh\nexit 0\n").unwrap();
        let prefix = game_root.join("compat/pfx");
        let report = run_offline_baker(
            &store,
            "test",
            OfflineBakerOptions {
                game_path: Some(game_root.clone()),
                prefix_path: Some(prefix),
                proton_script: Some(proton.clone()),
                dry_run: true,
                yes: false,
                wait: false,
                args: vec!["--author".to_owned(), "Test.esp".to_owned()],
            },
        )
        .unwrap();
        assert!(report.dry_run);
        assert!(!report.launched);
        assert!(!report.deployment_current);
        assert!(report.display.contains("fake-proton"));
        assert!(report.display.contains("RuntimeBakerOffline.exe"));
        assert!(report.display.contains("--author Test.esp"));
        assert_eq!(
            report.env.get("STEAM_COMPAT_APP_ID").map(String::as_str),
            Some(games::FO4_APP_ID)
        );
        assert!(report
            .env
            .get("STEAM_COMPAT_DATA_PATH")
            .is_some_and(|path| path.ends_with("compat")));
        let _ = std::fs::remove_dir_all(&game_root);
    }

    #[test]
    fn xcri_payload_parses_mesh_hashes_and_reference_pairs() {
        let mut payload = Vec::new();
        payload.extend_from_slice(&2u32.to_le_bytes()); // mesh hashes
        payload.extend_from_slice(&4u32.to_le_bytes()); // pair words (2 pairs)
        payload.extend_from_slice(&u32::from_le_bytes([0xEF, 0xCD, 0xAB, 0x89]).to_le_bytes());
        payload.extend_from_slice(&0x0123_4567u32.to_le_bytes());
        payload.extend_from_slice(&0x001E_4E12u32.to_le_bytes()); // ref 1
        payload.extend_from_slice(&u32::from_le_bytes([0xEF, 0xCD, 0xAB, 0x89]).to_le_bytes());
        payload.extend_from_slice(&0x001E_4E0Bu32.to_le_bytes()); // ref 2
        payload.extend_from_slice(&0x0123_4567u32.to_le_bytes());
        let parsed = parse_xcri(&payload).unwrap();
        assert_eq!(parsed.mesh_count, 2);
        assert_eq!(parsed.pair_count, 2);
        assert_eq!(parsed.mesh_hashes, vec!["89ABCDEF", "01234567"]);
        assert_eq!(
            parsed.pairs,
            vec![
                ("1E4E12".to_owned(), "89ABCDEF".to_owned()),
                ("1E4E0B".to_owned(), "01234567".to_owned()),
            ]
        );
        assert!(parsed.warnings.is_empty());

        let mut wrong_hash = payload.clone();
        wrong_hash[8 + 8 + 4..8 + 8 + 8].copy_from_slice(&0xDEAD_BEEFu32.to_le_bytes());
        let parsed = parse_xcri(&wrong_hash).unwrap();
        assert!(parsed.warnings.iter().any(|line| line.contains("not present")));

        let mut odd = payload.clone();
        odd[4..8].copy_from_slice(&3u32.to_le_bytes());
        odd.extend_from_slice(&[0u8; 4]);
        assert!(parse_xcri(&odd).is_err());
        assert!(parse_xcri(&payload[..payload.len() - 1]).is_err());
    }

    #[test]
    fn key_local_hex_and_ba2_name_listing() {
        assert_eq!(key_local_hex("Fallout4.esm:00DAA6", 8), "0000DAA6");
        assert_eq!(key_local_hex("Fallout4.esm:05E62F", 8), "0005E62F");
        let dir = temp_dir("ba2");
        let path = dir.join("test.ba2");
        let name = "Meshes\\PreCombined\\0000DAA6_01B8656E_OC.NIF";
        let mut bytes = Vec::new();
        bytes.extend_from_slice(b"BTDX");
        bytes.extend_from_slice(&1u32.to_le_bytes());
        bytes.extend_from_slice(b"GNRL");
        bytes.extend_from_slice(&1u32.to_le_bytes());
        let name_table_offset = 24 + 16 + 20;
        bytes.extend_from_slice(&(name_table_offset as u64).to_le_bytes());
        bytes.extend_from_slice(&[0u8; 12]);
        bytes.extend_from_slice(&[0, 1, 0x10, 0]);
        bytes.extend_from_slice(&[0u8; 20]);
        bytes.extend_from_slice(&(name.len() as u16).to_le_bytes());
        bytes.extend_from_slice(name.as_bytes());
        std::fs::write(&path, bytes).unwrap();
        let listed = ba2_gnrl_names(&path).unwrap();
        assert_eq!(listed, vec!["Meshes/PreCombined/0000DAA6_01B8656E_OC.NIF"]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn plan_helpers_parse_models_transforms_and_queries() {
        assert_eq!(
            normalize_model_logical("SetDressing\\Park\\PicnicTable03.nif"),
            "meshes/setdressing/park/picnictable03.nif"
        );
        assert_eq!(
            normalize_model_logical("meshes/Already/Here.nif"),
            "meshes/already/here.nif"
        );
        assert_eq!(text_payload(b"RedRocketExt\0"), Some("RedRocketExt".to_owned()));
        assert_eq!(text_payload(&[0, 1, 2]), None);
        assert_eq!(text_payload(b""), None);
        assert!(base_query_matches("0000DAA6", 0xDAA6, None, None));
        assert!(base_query_matches("fallout4.esm:00DAA6", 0xDAA6, None, None));
        assert!(!base_query_matches("Gluttonydiner", 0xDAA6, None, None));
        assert!(base_query_matches("Gluttonydiner", 0xDAA6, Some("Gluttonydiner"), None));

        let mut data = Vec::new();
        for value in [1.0f32, 2.0, 3.0, 0.5, 0.25, 0.125] {
            data.extend_from_slice(&value.to_le_bytes());
        }
        let fields = vec![
            ("DATA".to_owned(), data),
            ("XSCL".to_owned(), 1.5f32.to_le_bytes().to_vec()),
        ];
        let (position, rotation, scale) = refr_transform(&fields);
        assert_eq!(position, Some([1.0, 2.0, 3.0]));
        assert_eq!(rotation, Some([0.5, 0.25, 0.125]));
        assert_eq!(scale, Some(1.5));

        let sub = parse_subrecords_owned(b"NAME\x04\x00\x01\x02\x03\x04DATA\x02\x00ab", 0);
        assert_eq!(sub.len(), 2);
        assert_eq!(sub[0].0, "NAME");
        assert_eq!(sub[0].1, vec![1, 2, 3, 4]);
        assert_eq!(sub[1].0, "DATA");
    }

    #[test]
    fn scrap_policy_classifies_terrain_structures_and_optional_debris() {
        assert_eq!(
            classify_scrap_category(Some("TerrainRock"), Some("meshes/landscape/terrain/rock.nif")),
            "terrain"
        );
        assert_eq!(
            classify_scrap_category(Some("Shack_Single_Plywood01"), Some("meshes/architecture/shacks/shack_single_plywood01.nif")),
            "structures"
        );
        assert_eq!(
            classify_scrap_category(Some("GRailStrShort01"), Some("meshes/landscape/guardrails/grailstrshort01.nif")),
            "unknown"
        );
        assert_eq!(
            classify_scrap_category(Some("LeafPile01"), Some("meshes/landscape/plants/leafpile01.nif")),
            "foliage"
        );
        assert_eq!(
            classify_scrap_category(Some("BathroomBathtubBroken01"), Some("meshes/setdressing/building/bathtubbroken01.nif")),
            "debris"
        );
        assert_eq!(
            classify_scrap_category(Some("RedRocketGasSign01"), Some("meshes/setdressing/redrocket/redrocketgassign01.nif")),
            "props"
        );
        assert_eq!(
            classify_scrap_category(Some("StationWagon04A_Static"), Some("meshes/vehicles/automotive/stationwagon01_postwar_static.nif")),
            "vehicles"
        );
        assert_eq!(
            classify_scrap_category(Some("workshop_Res01ModernRubble02"), Some("meshes/architecture/residential/workshop_res01modernrubble02.nif")),
            "structures"
        );
        assert!(resolve_scrap_opt_in(&["all-except-terrain".to_owned()]).is_ok());
        assert_eq!(resolve_scrap_opt_in(&["all-except-terrain".to_owned()]).unwrap().len(), 6);
        assert!(resolve_scrap_opt_in(&["terrain".to_owned()]).is_err());
        assert!(resolve_scrap_opt_in(&["nonsense".to_owned()]).is_err());
        assert!(resolve_scrap_opt_in(&["debris".to_owned(), "props".to_owned()]).unwrap().contains(&"debris".to_owned()));
    }

    #[test]
    fn normalize_setting_validates_ranges_and_aliases() {
        let quality = setting_spec("previs-quality").unwrap();
        assert_eq!(normalize_setting(quality, "fast").unwrap(), "0");
        assert_eq!(normalize_setting(quality, "exact").unwrap(), "1");
        assert_eq!(normalize_setting(quality, "fast-then-exact").unwrap(), "2");
        assert!(normalize_setting(quality, "9").is_err());
        let enabled = setting_spec("bEnabled").unwrap();
        assert_eq!(normalize_setting(enabled, "on").unwrap(), "1");
        assert_eq!(normalize_setting(enabled, "off").unwrap(), "0");
        let threads = setting_spec("previs-menu-threads").unwrap();
        assert_eq!(normalize_setting(threads, "8").unwrap(), "8");
        assert!(normalize_setting(threads, "99").is_err());
    }
}
