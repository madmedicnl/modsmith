//! Safe Bethesda INI reading/editing for Fallout, Elder Scrolls and Starfield.
//!
//! Files keep their original encoding (UTF-8 / UTF-8 BOM / UTF-16 LE/BE),
//! line endings, comments, spacing and key order for untouched lines. Writes
//! are atomic and create a `*.modsmith.bak` copy of the previous file first.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::config;
use crate::error::{Error, Result};
use crate::games;

const BAK_SUFFIX: &str = ".modsmith.bak";

#[derive(Debug, Clone, Copy)]
pub struct BethesdaIniGameSpec {
    pub id: &'static str,
    pub name: &'static str,
    pub documents_folder: &'static str,
    pub steam_app_id: Option<&'static str>,
    pub preferred_files: &'static [&'static str],
}

pub const BETHESDA_INI_GAMES: [BethesdaIniGameSpec; 9] = [
    BethesdaIniGameSpec {
        id: "fo4",
        name: "Fallout 4",
        documents_folder: "Fallout4",
        steam_app_id: Some("377160"),
        preferred_files: &["Fallout4.ini", "Fallout4Prefs.ini", "Fallout4Custom.ini"],
    },
    BethesdaIniGameSpec {
        id: "starfield",
        name: "Starfield",
        documents_folder: "Starfield",
        steam_app_id: Some("1716740"),
        preferred_files: &["Starfield.ini", "StarfieldPrefs.ini", "StarfieldCustom.ini"],
    },
    BethesdaIniGameSpec {
        id: "skyrimse",
        name: "Skyrim Special Edition / AE",
        documents_folder: "Skyrim Special Edition",
        steam_app_id: Some("489830"),
        preferred_files: &["Skyrim.ini", "SkyrimPrefs.ini", "SkyrimCustom.ini"],
    },
    BethesdaIniGameSpec {
        id: "skyrimle",
        name: "Skyrim (original)",
        documents_folder: "Skyrim",
        steam_app_id: Some("72850"),
        preferred_files: &["Skyrim.ini", "SkyrimPrefs.ini"],
    },
    BethesdaIniGameSpec {
        id: "skyrimvr",
        name: "Skyrim VR",
        documents_folder: "Skyrim VR",
        steam_app_id: Some("611670"),
        preferred_files: &["Skyrim.ini", "SkyrimPrefs.ini", "SkyrimVR.ini"],
    },
    BethesdaIniGameSpec {
        id: "fallout3",
        name: "Fallout 3",
        documents_folder: "Fallout3",
        steam_app_id: Some("22370"),
        preferred_files: &["Fallout.ini", "FalloutPrefs.ini"],
    },
    BethesdaIniGameSpec {
        id: "falloutnv",
        name: "Fallout: New Vegas",
        documents_folder: "FalloutNV",
        steam_app_id: Some("22380"),
        preferred_files: &["Fallout.ini", "FalloutPrefs.ini", "FalloutCustom.ini"],
    },
    BethesdaIniGameSpec {
        id: "oblivion",
        name: "The Elder Scrolls IV: Oblivion",
        documents_folder: "Oblivion",
        steam_app_id: Some("22330"),
        preferred_files: &["Oblivion.ini"],
    },
    BethesdaIniGameSpec {
        id: "morrowind",
        name: "The Elder Scrolls III: Morrowind",
        documents_folder: "Morrowind",
        steam_app_id: Some("22320"),
        preferred_files: &["Morrowind.ini"],
    },
];

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BethesdaIniGame {
    pub id: String,
    pub name: String,
    pub documents_folder: String,
    pub steam_app_id: Option<String>,
    pub preferred_files: Vec<String>,
}

impl From<&BethesdaIniGameSpec> for BethesdaIniGame {
    fn from(spec: &BethesdaIniGameSpec) -> Self {
        Self {
            id: spec.id.to_owned(),
            name: spec.name.to_owned(),
            documents_folder: spec.documents_folder.to_owned(),
            steam_app_id: spec.steam_app_id.map(str::to_owned),
            preferred_files: spec
                .preferred_files
                .iter()
                .map(|name| (*name).to_owned())
                .collect(),
        }
    }
}

pub fn games() -> Vec<BethesdaIniGame> {
    BETHESDA_INI_GAMES.iter().map(BethesdaIniGame::from).collect()
}

pub fn canonical_game_id(raw: &str) -> Option<&'static str> {
    let normalized = raw
        .trim()
        .to_ascii_lowercase()
        .replace([' ', '_', '-'], "");
    match normalized.as_str() {
        "fo4" | "fallout4" => Some("fo4"),
        "starfield" | "sf" => Some("starfield"),
        "skyrimse" | "skyrimae" | "skyrimspecialedition" | "sse" => Some("skyrimse"),
        "skyrim" | "skyrimle" | "skyrimlegendaryedition" | "tesv" | "sle" => Some("skyrimle"),
        "skyrimvr" => Some("skyrimvr"),
        "fallout3" | "fo3" | "fallout" => Some("fallout3"),
        "falloutnv" | "fnv" | "newvegas" | "falloutnewvegas" => Some("falloutnv"),
        "oblivion" | "tes4" => Some("oblivion"),
        "morrowind" | "tes3" => Some("morrowind"),
        _ => None,
    }
}

pub fn game(id: &str) -> Option<BethesdaIniGame> {
    let canonical = canonical_game_id(id)?;
    BETHESDA_INI_GAMES
        .iter()
        .find(|spec| spec.id == canonical)
        .map(BethesdaIniGame::from)
}

fn spec_for(id: &str) -> Option<&'static BethesdaIniGameSpec> {
    let canonical = canonical_game_id(id)?;
    BETHESDA_INI_GAMES.iter().find(|spec| spec.id == canonical)
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct IniFileInfo {
    pub name: String,
    pub path: String,
    pub size: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BethesdaIniLocation {
    pub game: String,
    pub name: String,
    pub documents_folder: String,
    pub ini_dir: Option<String>,
    pub source: String,
    pub configured_dir: Option<String>,
    pub files: Vec<IniFileInfo>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum TextEncoding {
    #[default]
    Utf8,
    Utf8Bom,
    Utf16Le,
    Utf16Be,
}

impl TextEncoding {
    fn label(self) -> &'static str {
        match self {
            TextEncoding::Utf8 => "utf-8",
            TextEncoding::Utf8Bom => "utf-8-bom",
            TextEncoding::Utf16Le => "utf-16-le",
            TextEncoding::Utf16Be => "utf-16-be",
        }
    }
}

struct DecodedText {
    encoding: TextEncoding,
    text: String,
    line_ending: String,
    trailing_newline: bool,
}

fn decode_text(bytes: &[u8]) -> Result<DecodedText> {
    let (encoding, text) = if bytes.starts_with(&[0xFF, 0xFE]) {
        if !(bytes.len() - 2).is_multiple_of(2) {
            return Err(Error::Invalid("invalid UTF-16 LE INI text: odd byte count".to_owned()));
        }
        let units = bytes[2..]
            .as_chunks::<2>()
            .0
            .iter()
            .map(|pair| u16::from_le_bytes(*pair));
        let decoded = char::decode_utf16(units)
            .collect::<std::result::Result<String, _>>()
            .map_err(|error| Error::Invalid(format!("invalid UTF-16 LE INI text: {error}")))?;
        (TextEncoding::Utf16Le, decoded)
    } else if bytes.starts_with(&[0xFE, 0xFF]) {
        if !(bytes.len() - 2).is_multiple_of(2) {
            return Err(Error::Invalid("invalid UTF-16 BE INI text: odd byte count".to_owned()));
        }
        let units = bytes[2..]
            .as_chunks::<2>()
            .0
            .iter()
            .map(|pair| u16::from_be_bytes(*pair));
        let decoded = char::decode_utf16(units)
            .collect::<std::result::Result<String, _>>()
            .map_err(|error| Error::Invalid(format!("invalid UTF-16 BE INI text: {error}")))?;
        (TextEncoding::Utf16Be, decoded)
    } else if let Some(stripped) = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]) {
        let decoded = std::str::from_utf8(stripped)
            .map_err(|error| Error::Invalid(format!("INI file is not valid UTF-8: {error}")))?;
        (TextEncoding::Utf8Bom, decoded.to_owned())
    } else {
        let decoded = std::str::from_utf8(bytes)
            .map_err(|error| Error::Invalid(format!("INI file is not valid UTF-8: {error}")))?;
        (TextEncoding::Utf8, decoded.to_owned())
    };
    let line_ending = if text.contains("\r\n") {
        "\r\n".to_owned()
    } else {
        "\n".to_owned()
    };
    let trailing_newline = text.ends_with('\n') || text.ends_with('\r');
    Ok(DecodedText {
        encoding,
        text,
        line_ending,
        trailing_newline,
    })
}

fn encode_text(
    lines: &[String],
    encoding: TextEncoding,
    line_ending: &str,
    trailing_newline: bool,
) -> Vec<u8> {
    let mut text = lines.join(line_ending);
    if trailing_newline && !lines.is_empty() {
        text.push_str(line_ending);
    }
    match encoding {
        TextEncoding::Utf8 => text.into_bytes(),
        TextEncoding::Utf8Bom => {
            let mut out = Vec::with_capacity(text.len() + 3);
            out.extend_from_slice(&[0xEF, 0xBB, 0xBF]);
            out.extend_from_slice(text.as_bytes());
            out
        }
        TextEncoding::Utf16Le => {
            let mut out = Vec::with_capacity(2 + text.encode_utf16().count() * 2);
            out.extend_from_slice(&[0xFF, 0xFE]);
            for unit in text.encode_utf16() {
                out.extend_from_slice(&unit.to_le_bytes());
            }
            out
        }
        TextEncoding::Utf16Be => {
            let mut out = Vec::with_capacity(2 + text.encode_utf16().count() * 2);
            out.extend_from_slice(&[0xFE, 0xFF]);
            for unit in text.encode_utf16() {
                out.extend_from_slice(&unit.to_be_bytes());
            }
            out
        }
    }
}

fn split_lines(text: &str) -> Vec<String> {
    if text.is_empty() {
        return Vec::new();
    }
    let trimmed = text.strip_suffix('\n').unwrap_or(text);
    let trimmed = trimmed.strip_suffix('\r').unwrap_or(trimmed);
    trimmed
        .split('\n')
        .map(|line| line.strip_suffix('\r').unwrap_or(line).to_owned())
        .collect()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IniEntry {
    pub section: String,
    pub key: String,
    pub value: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IniDocument {
    pub path: String,
    pub name: String,
    pub game: Option<String>,
    pub exists: bool,
    pub encoding: String,
    pub line_ending: String,
    pub sections: Vec<String>,
    pub entries: Vec<IniEntry>,
    pub warnings: Vec<String>,
    #[serde(skip)]
    lines: Vec<String>,
}

impl IniDocument {
    pub fn section_names(&self) -> &[String] {
        &self.sections
    }
}

fn parse_document(
    path: &Path,
    game: Option<String>,
    decoded: &DecodedText,
    exists: bool,
) -> IniDocument {
    let lines = split_lines(&decoded.text);
    let mut sections: Vec<String> = Vec::new();
    let mut entries: Vec<IniEntry> = Vec::new();
    let mut warnings: Vec<String> = Vec::new();
    let mut current_section = String::new();
    let mut duplicate_sections = 0usize;
    for (line_number, raw) in lines.iter().enumerate() {
        let trimmed = raw.trim();
        if trimmed.is_empty() || trimmed.starts_with(';') || trimmed.starts_with('#') {
            continue;
        }
        if trimmed.starts_with('[') && trimmed.ends_with(']') {
            let name = trimmed[1..trimmed.len() - 1].trim().to_owned();
            if name.is_empty() {
                warnings.push(format!("line {}: empty section name", line_number + 1));
                continue;
            }
            if sections.iter().any(|existing| existing.eq_ignore_ascii_case(&name)) {
                duplicate_sections += 1;
            } else {
                sections.push(name.clone());
            }
            current_section = name;
            continue;
        }
        if let Some((key, value)) = trimmed.split_once('=') {
            let key = key.trim();
            if key.is_empty() {
                warnings.push(format!("line {}: empty key ignored", line_number + 1));
                continue;
            }
            if current_section.is_empty() {
                warnings.push(format!(
                    "line {}: key '{key}' appears before any section",
                    line_number + 1
                ));
            }
            entries.push(IniEntry {
                section: current_section.clone(),
                key: key.to_owned(),
                value: value.trim().to_owned(),
            });
        } else {
            warnings.push(format!(
                "line {}: unrecognized line ignored: {}",
                line_number + 1,
                trimmed.chars().take(60).collect::<String>()
            ));
        }
    }
    if duplicate_sections > 0 {
        warnings.push(format!(
            "{duplicate_sections} duplicate section header(s) present; edits use the first matching section"
        ));
    }
    IniDocument {
        path: path.display().to_string(),
        name: path
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("")
            .to_owned(),
        game,
        exists,
        encoding: decoded.encoding.label().to_owned(),
        line_ending: if decoded.line_ending == "\r\n" {
            "crlf".to_owned()
        } else {
            "lf".to_owned()
        },
        sections,
        entries,
        warnings,
        lines,
    }
}

/// Read and parse an INI file without changing it.
pub fn read_document(path: &Path, game_id: Option<&str>) -> Result<IniDocument> {
    if !path.is_file() {
        return Err(Error::NotFound(format!("INI file not found: {}", path.display())));
    }
    let bytes = std::fs::read(path)?;
    let decoded = decode_text(&bytes)?;
    Ok(parse_document(
        path,
        game_id.and_then(canonical_game_id).map(str::to_owned),
        &decoded,
        true,
    ))
}

fn validate_section(section: &str) -> Result<String> {
    let trimmed = section.trim();
    if trimmed.is_empty() {
        return Err(Error::Invalid("section name is empty".to_owned()));
    }
    if trimmed.contains(['[', ']', '\r', '\n', '\0']) {
        return Err(Error::Invalid(format!(
            "invalid section name '{trimmed}' (must not contain brackets or newlines)"
        )));
    }
    Ok(trimmed.to_owned())
}

fn validate_key(key: &str) -> Result<String> {
    let trimmed = key.trim();
    if trimmed.is_empty() {
        return Err(Error::Invalid("key name is empty".to_owned()));
    }
    if trimmed.contains(['=', '\r', '\n', '\0']) {
        return Err(Error::Invalid(format!(
            "invalid key name '{trimmed}' (must not contain '=' or newlines)"
        )));
    }
    Ok(trimmed.to_owned())
}

fn validate_value(value: &str) -> Result<String> {
    if value.contains(['\r', '\n', '\0']) {
        return Err(Error::Invalid(
            "value must not contain newlines or NUL bytes".to_owned(),
        ));
    }
    Ok(value.to_owned())
}

fn line_kind(line: &str) -> Option<(&str, &str)> {
    let trimmed = line.trim();
    if trimmed.is_empty() || trimmed.starts_with(';') || trimmed.starts_with('#') {
        return None;
    }
    if trimmed.starts_with('[') && trimmed.ends_with(']') {
        return Some(("", ""));
    }
    trimmed.split_once('=').map(|(key, value)| (key.trim(), value.trim()))
}

fn section_block(lines: &[String], section: &str) -> Option<(usize, usize)> {
    let mut start = None;
    for (index, line) in lines.iter().enumerate() {
        let trimmed = line.trim();
        if trimmed.starts_with('[') && trimmed.ends_with(']') {
            if let Some(found) = start {
                return Some((found, index));
            }
            if trimmed[1..trimmed.len() - 1]
                .trim()
                .eq_ignore_ascii_case(section)
            {
                start = Some(index);
            }
        }
    }
    start.map(|start| (start, lines.len()))
}

fn set_line_value(
    lines: &mut Vec<String>,
    section: &str,
    key: &str,
    value: &str,
) -> Option<String> {
    if let Some((start, end)) = section_block(lines, section) {
        let mut last_content = start;
        let mut matched: Option<(usize, String)> = None;
        for (index, line) in lines.iter().enumerate().take(end).skip(start + 1) {
            let Some((existing_key, existing_value)) = line_kind(line) else {
                continue;
            };
            if existing_key.is_empty() {
                continue;
            }
            last_content = index;
            if existing_key.eq_ignore_ascii_case(key) {
                matched = Some((index, existing_value.to_owned()));
                break;
            }
        }
        if let Some((index, old)) = matched {
            lines[index] = format!("{key}={value}");
            return Some(old);
        }
        lines.insert(last_content + 1, format!("{key}={value}"));
        None
    } else {
        if lines.last().is_some_and(|last| !last.trim().is_empty()) {
            lines.push(String::new());
        }
        lines.push(format!("[{section}]"));
        lines.push(format!("{key}={value}"));
        None
    }
}

fn remove_line_value(lines: &mut Vec<String>, section: &str, key: &str) -> Option<(String, usize)> {
    let (start, _end) = section_block(lines, section)?;
    let mut old_value = None;
    let mut removed = 0usize;
    let mut index = start + 1;
    while index < lines.len() {
        let trimmed = lines[index].trim();
        if trimmed.starts_with('[') && trimmed.ends_with(']') {
            break;
        }
        if let Some((existing_key, existing_value)) = line_kind(&lines[index])
            && !existing_key.is_empty()
            && existing_key.eq_ignore_ascii_case(key)
        {
            if old_value.is_none() {
                old_value = Some(existing_value.to_owned());
            }
            lines.remove(index);
            removed += 1;
            continue;
        }
        index += 1;
    }
    old_value.map(|old| (old, removed))
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IniEditReport {
    pub path: String,
    pub action: String,
    pub section: Option<String>,
    pub key: Option<String>,
    pub old_value: Option<String>,
    pub new_value: Option<String>,
    pub changed: bool,
    pub dry_run: bool,
    pub created: bool,
    pub backup_path: Option<String>,
    pub bytes_before: usize,
    pub bytes_after: usize,
    pub removed_lines: usize,
    pub warnings: Vec<String>,
}

fn backup_path_for(path: &Path) -> PathBuf {
    PathBuf::from(format!("{}{BAK_SUFFIX}", path.display()))
}

fn write_bytes_atomic(path: &Path, bytes: &[u8]) -> Result<()> {
    let Some(parent) = path.parent() else {
        return Err(Error::Invalid(format!(
            "INI path has no parent directory: {}",
            path.display()
        )));
    };
    if !parent.is_dir() {
        std::fs::create_dir_all(parent)?;
    }
    let file_name = path
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or_else(|| Error::Invalid(format!("invalid INI filename: {}", path.display())))?;
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or(0);
    let temp = parent.join(format!(".{file_name}.tmp-{}-{stamp}", std::process::id()));
    std::fs::write(&temp, bytes)?;
    if let Ok(metadata) = std::fs::metadata(path)
        && let Err(error) = std::fs::set_permissions(&temp, metadata.permissions())
    {
        let _ = std::fs::remove_file(&temp);
        return Err(error.into());
    }
    if let Err(error) = std::fs::rename(&temp, path) {
        let _ = std::fs::remove_file(&temp);
        return Err(error.into());
    }
    Ok(())
}

/// Set (or add) one INI key. `value = None` removes the key instead. Existing
/// files are backed up as `<file>.modsmith.bak` before writing; `dry_run`
/// reports the change without writing. `create` allows creating a missing file
/// (only used for add/set; removing from a missing file is not-found).
pub fn edit_value(
    path: &Path,
    section: &str,
    key: &str,
    value: Option<&str>,
    dry_run: bool,
    create: bool,
) -> Result<IniEditReport> {
    let section = validate_section(section)?;
    let key = validate_key(key)?;
    let value = match value {
        Some(value) => Some(validate_value(value)?),
        None => None,
    };
    let exists = path.is_file();
    if !exists && (!create || value.is_none()) {
        return Err(Error::NotFound(format!(
            "INI file not found: {}",
            path.display()
        )));
    }
    let original_bytes = if exists {
        std::fs::read(path)?
    } else {
        Vec::new()
    };
    let decoded = if exists {
        decode_text(&original_bytes)?
    } else {
        DecodedText {
            encoding: TextEncoding::Utf8,
            text: String::new(),
            line_ending: "\r\n".to_owned(),
            trailing_newline: true,
        }
    };
    let document = parse_document(path, None, &decoded, exists);
    let warnings = document.warnings.clone();
    let mut lines = document.lines.clone();
    let original_lines = lines.clone();
    let (action, old_value, removed_lines) = match &value {
        Some(new_value) => {
            let old = set_line_value(&mut lines, &section, &key, new_value);
            let action = if old.is_some() { "set" } else { "add" };
            (action, old, 0)
        }
        None => match remove_line_value(&mut lines, &section, &key) {
            Some((old, removed)) => ("remove", Some(old), removed),
            None => ("remove", None, 0),
        },
    };
    if value.is_none() && old_value.is_none() {
        return Ok(IniEditReport {
            path: path.display().to_string(),
            action: "unchanged".to_owned(),
            section: Some(section),
            key: Some(key),
            old_value: None,
            new_value: None,
            changed: false,
            dry_run,
            created: false,
            backup_path: None,
            bytes_before: original_bytes.len(),
            bytes_after: original_bytes.len(),
            removed_lines: 0,
            warnings,
        });
    }
    let changed = lines != original_lines;
    let new_bytes = encode_text(
        &lines,
        decoded.encoding,
        &decoded.line_ending,
        decoded.trailing_newline,
    );
    let mut backup_path = None;
    if changed && !dry_run {
        if exists {
            let backup = backup_path_for(path);
            std::fs::copy(path, &backup)?;
            backup_path = Some(backup.display().to_string());
        }
        write_bytes_atomic(path, &new_bytes)?;
    }
    Ok(IniEditReport {
        path: path.display().to_string(),
        action: action.to_owned(),
        section: Some(section),
        key: Some(key),
        old_value,
        new_value: value,
        changed,
        dry_run,
        created: !exists && changed && !dry_run,
        backup_path,
        bytes_before: original_bytes.len(),
        bytes_after: new_bytes.len(),
        removed_lines,
        warnings,
    })
}

/// Restore an INI file from its `<file>.modsmith.bak` backup (atomic write).
pub fn restore_backup(path: &Path, dry_run: bool) -> Result<IniEditReport> {
    let backup = backup_path_for(path);
    if !backup.is_file() {
        return Err(Error::NotFound(format!(
            "no INI backup found: {}",
            backup.display()
        )));
    }
    let backup_bytes = std::fs::read(&backup)?;
    let before_len = std::fs::metadata(path).map(|meta| meta.len() as usize).unwrap_or(0);
    if !dry_run {
        write_bytes_atomic(path, &backup_bytes)?;
    }
    Ok(IniEditReport {
        path: path.display().to_string(),
        action: "restore".to_owned(),
        section: None,
        key: None,
        old_value: None,
        new_value: None,
        changed: true,
        dry_run,
        created: false,
        backup_path: Some(backup.display().to_string()),
        bytes_before: before_len,
        bytes_after: backup_bytes.len(),
        removed_lines: 0,
        warnings: Vec::new(),
    })
}

fn prefix_users(prefix: &Path) -> Vec<PathBuf> {
    let users = prefix.join("drive_c").join("users");
    let mut list: Vec<PathBuf> = std::fs::read_dir(&users)
        .map(|entries| {
            entries
                .flatten()
                .map(|entry| entry.path())
                .filter(|path| path.is_dir())
                .filter(|path| {
                    path.file_name()
                        .and_then(|name| name.to_str())
                        .is_some_and(|name| {
                            !name.eq_ignore_ascii_case("Public")
                                && !name.eq_ignore_ascii_case("Default")
                        })
                })
                .collect()
        })
        .unwrap_or_default();
    list.sort();
    if let Some(steamuser) = list
        .iter()
        .find(|path| {
            path.file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| name.eq_ignore_ascii_case("steamuser"))
        })
        .cloned()
    {
        list.retain(|path| path != &steamuser);
        list.insert(0, steamuser);
    }
    list
}

fn resolve_ci_dir(mut current: PathBuf, components: &[&str]) -> Option<PathBuf> {
    for component in components {
        if !current.is_dir() {
            return None;
        }
        let entries = std::fs::read_dir(&current).ok()?;
        let mut chosen = None;
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if name == *component {
                chosen = Some(entry.path());
                break;
            }
            if chosen.is_none() && name.eq_ignore_ascii_case(component) {
                chosen = Some(entry.path());
            }
        }
        current = chosen?;
    }
    current.is_dir().then_some(current)
}

fn my_games_dir(prefix: &Path, folder: &str) -> Option<PathBuf> {
    for user in prefix_users(prefix) {
        if let Some(found) = resolve_ci_dir(user, &["Documents", "My Games", folder]) {
            return Some(found);
        }
    }
    let fallback = prefix
        .join("drive_c")
        .join("users")
        .join("steamuser")
        .join("Documents")
        .join("My Games")
        .join(folder);
    fallback.is_dir().then_some(fallback)
}

fn steam_prefix(app_id: &str) -> Option<PathBuf> {
    for library in games::steam_libraries() {
        let prefix = library
            .join("steamapps")
            .join("compatdata")
            .join(app_id)
            .join("pfx");
        if prefix.is_dir() {
            return Some(prefix);
        }
    }
    None
}

fn list_ini_files(dir: &Path, spec: &BethesdaIniGameSpec) -> Vec<IniFileInfo> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut seen: std::collections::BTreeSet<String> = std::collections::BTreeSet::new();
    let mut files: Vec<IniFileInfo> = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        let Some(name) = path.file_name().and_then(|name| name.to_str()) else {
            continue;
        };
        if !name.to_ascii_lowercase().ends_with(".ini") {
            continue;
        }
        if !seen.insert(name.to_ascii_lowercase()) {
            continue;
        }
        let size = entry.metadata().map(|meta| meta.len()).unwrap_or(0);
        files.push(IniFileInfo {
            name: name.to_owned(),
            path: path.display().to_string(),
            size,
        });
    }
    files.sort_by_key(|file| {
        let rank = spec
            .preferred_files
            .iter()
            .position(|preferred| preferred.eq_ignore_ascii_case(&file.name))
            .unwrap_or(usize::MAX);
        (rank, file.name.to_ascii_lowercase())
    });
    files
}

fn resolve_location_for_spec(
    spec: &'static BethesdaIniGameSpec,
    configured_dir: Option<PathBuf>,
    configured_prefix: Option<PathBuf>,
    home: Option<&Path>,
) -> BethesdaIniLocation {
    let configured_source = configured_dir
        .as_ref()
        .map(|dir| dir.display().to_string());
    let mut found: Option<(PathBuf, String)> = None;
    if let Some(dir) = configured_dir.as_ref()
        && dir.is_dir()
    {
        found = Some((dir.clone(), "config".to_owned()));
    }
    if found.is_none()
        && let Some(prefix) = configured_prefix.as_ref()
        && prefix.is_dir()
        && let Some(dir) = my_games_dir(prefix, spec.documents_folder)
    {
        found = Some((dir, "prefix".to_owned()));
    }
    if found.is_none()
        && let Some(app_id) = spec.steam_app_id
        && let Some(prefix) = steam_prefix(app_id)
        && let Some(dir) = my_games_dir(&prefix, spec.documents_folder)
    {
        found = Some((dir, "steam-prefix".to_owned()));
    }
    if found.is_none()
        && let Some(home) = home
        && let Some(dir) = resolve_ci_dir(
            home.join("Documents"),
            &["My Games", spec.documents_folder],
        )
    {
        found = Some((dir, "documents".to_owned()));
    }
    let (ini_dir, source, files) = match found {
        Some((dir, source)) => {
            let files = list_ini_files(&dir, spec);
            (Some(dir.display().to_string()), source, files)
        }
        None => (None, "not found".to_owned(), Vec::new()),
    };
    BethesdaIniLocation {
        game: spec.id.to_owned(),
        name: spec.name.to_owned(),
        documents_folder: spec.documents_folder.to_owned(),
        ini_dir,
        source,
        configured_dir: configured_source,
        files,
    }
}

/// Locations of all known Bethesda game INI folders (config override,
/// configured/Steam Proton prefix, then `~/Documents/My Games`).
pub fn detect_games() -> Vec<BethesdaIniLocation> {
    let paths = config::load_game_paths();
    let home = std::env::var_os("HOME").map(PathBuf::from);
    BETHESDA_INI_GAMES
        .iter()
        .map(|spec| {
            let mut configured_prefix = paths.configured_prefix_dir(spec.id);
            if configured_prefix.is_none()
                && spec.id == "fo4"
                && let Some(env_prefix) = std::env::var_os("MODSMITH_FO4_PREFIX")
                && !env_prefix.is_empty()
            {
                let candidate = PathBuf::from(env_prefix);
                if candidate.is_dir() {
                    configured_prefix = Some(candidate);
                }
            }
            resolve_location_for_spec(
                spec,
                paths.configured_ini_dir(spec.id),
                configured_prefix,
                home.as_deref(),
            )
        })
        .collect()
}

pub fn locate_game(game_id: &str) -> Result<BethesdaIniLocation> {
    let spec = spec_for(game_id)
        .ok_or_else(|| Error::Invalid(format!("unknown Bethesda INI game '{game_id}'")))?;
    let paths = config::load_game_paths();
    let mut configured_prefix = paths.configured_prefix_dir(spec.id);
    if configured_prefix.is_none()
        && spec.id == "fo4"
        && let Some(env_prefix) = std::env::var_os("MODSMITH_FO4_PREFIX")
        && !env_prefix.is_empty()
    {
        let candidate = PathBuf::from(env_prefix);
        if candidate.is_dir() {
            configured_prefix = Some(candidate);
        }
    }
    let home = std::env::var_os("HOME").map(PathBuf::from);
    Ok(resolve_location_for_spec(
        spec,
        paths.configured_ini_dir(spec.id),
        configured_prefix,
        home.as_deref(),
    ))
}

/// Resolve an INI filename inside a game's detected directory. Rejects path
/// separators so only files directly inside the game INI folder can be used.
pub fn resolve_game_ini_path(game_id: &str, file: &str) -> Result<(BethesdaIniLocation, PathBuf)> {
    let trimmed = file.trim();
    if trimmed.is_empty() || trimmed.contains(['/', '\\']) || trimmed.contains("..") {
        return Err(Error::Invalid(format!(
            "invalid INI filename '{file}' (use a plain file name)"
        )));
    }
    let location = locate_game(game_id)?;
    let Some(dir) = location.ini_dir.as_deref() else {
        return Err(Error::NotFound(format!(
            "INI folder for '{}' not found; set one with `modsmith ini set-dir {} <dir>`",
            location.name, location.game
        )));
    };
    let dir = PathBuf::from(dir);
    // Preserve the on-disk casing when the requested filename exists with a
    // different casing.
    if let Ok(entries) = std::fs::read_dir(&dir) {
        for entry in entries.flatten() {
            if entry
                .file_name()
                .to_str()
                .is_some_and(|name| name.eq_ignore_ascii_case(trimmed))
            {
                return Ok((location, entry.path()));
            }
        }
    }
    Ok((location, dir.join(trimmed)))
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IniPresetEdit {
    pub section: String,
    pub key: String,
    pub value: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IniPresetFile {
    pub file: String,
    pub create_missing: bool,
    pub edits: Vec<IniPresetEdit>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IniPreset {
    pub id: String,
    pub name: String,
    pub description: String,
    pub game: String,
    pub files: Vec<IniPresetFile>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IniPresetEditReport {
    pub section: String,
    pub key: String,
    pub old_value: Option<String>,
    pub new_value: String,
    pub changed: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IniPresetFileReport {
    pub file: String,
    pub path: String,
    pub changed: bool,
    pub created: bool,
    pub backup_path: Option<String>,
    pub edits: Vec<IniPresetEditReport>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IniPresetApplyReport {
    pub game: String,
    pub preset: String,
    pub preset_name: String,
    pub dry_run: bool,
    pub changed: bool,
    pub files: Vec<IniPresetFileReport>,
    pub warnings: Vec<String>,
}

fn edit(section: &str, key: &str, value: &str) -> IniPresetEdit {
    IniPresetEdit {
        section: section.to_owned(),
        key: key.to_owned(),
        value: value.to_owned(),
    }
}

#[allow(clippy::too_many_arguments)]
fn quality_preset(
    game: &str,
    id: &str,
    name: &str,
    description: &str,
    file: &str,
    shadow_resolution: u32,
    shadow_distance: &str,
    grass_entries: Vec<IniPresetEdit>,
) -> IniPreset {
    let mut edits = vec![
        edit("Display", "iShadowMapResolution", &shadow_resolution.to_string()),
        edit("Display", "fShadowDistance", shadow_distance),
    ];
    if game == "fo4" {
        edits.push(edit("Display", "fDirShadowDistance", shadow_distance));
    }
    edits.extend(grass_entries);
    IniPreset {
        id: id.to_owned(),
        name: name.to_owned(),
        description: description.to_owned(),
        game: game.to_owned(),
        files: vec![IniPresetFile {
            file: file.to_owned(),
            create_missing: false,
            edits,
        }],
    }
}

/// Built-in starter presets for a game. These are conservative, explicit
/// editing presets (shadow/grass quality and loose-file modding readiness), not
/// the full BethINI tweak database; every apply shows what changes and backs up
/// each touched file first.
pub fn presets_for_game(game_id: &str) -> Vec<IniPreset> {
    let Some(game) = canonical_game_id(game_id) else {
        return Vec::new();
    };
    let mut presets = Vec::new();
    if matches!(game, "fo4" | "starfield") {
        let file = if game == "fo4" {
            "Fallout4Custom.ini"
        } else {
            "StarfieldCustom.ini"
        };
        presets.push(IniPreset {
            id: "modding-ready".to_owned(),
            name: "Modding-ready (loose files)".to_owned(),
            description: format!(
                "Creates/updates {file} with [Archive] bInvalidateOlderFiles=1 and sResourceDataDirsFinal= so loose Data files load."
            ),
            game: game.to_owned(),
            files: vec![IniPresetFile {
                file: file.to_owned(),
                create_missing: true,
                edits: vec![
                    edit("Archive", "bInvalidateOlderFiles", "1"),
                    edit("Archive", "sResourceDataDirsFinal", ""),
                ],
            }],
        });
    }
    if game == "fo4" {
        let grass = |start: &str, max: &str| {
            vec![
                edit("Grass", "fGrassStartFadeDistance", start),
                edit("Grass", "fGrassMaxStartFadeDistance", max),
                edit("Grass", "fGrassMinStartFadeDistance", "400.0000"),
            ]
        };
        presets.push(quality_preset(
            game,
            "performance",
            "Performance (shadows/grass)",
            "Lower shadow resolution/distance and grass fade distances in Fallout4Prefs.ini.",
            "Fallout4Prefs.ini",
            1024,
            "6000.0000",
            grass("3000.0000", "3000.0000"),
        ));
        presets.push(quality_preset(
            game,
            "balanced",
            "Balanced (shadows/grass)",
            "Mid-range shadow resolution/distance and grass fade distances in Fallout4Prefs.ini.",
            "Fallout4Prefs.ini",
            2048,
            "12000.0000",
            grass("5000.0000", "5000.0000"),
        ));
        presets.push(quality_preset(
            game,
            "quality",
            "Quality (shadows/grass)",
            "High shadow resolution/distance and grass fade distances in Fallout4Prefs.ini.",
            "Fallout4Prefs.ini",
            4096,
            "20000.0000",
            grass("7000.0000", "7000.0000"),
        ));
    }
    if matches!(game, "skyrimse" | "skyrimle") {
        let grass = |size: &str| vec![edit("Grass", "iMinGrassSize", size)];
        presets.push(quality_preset(
            game,
            "performance",
            "Performance (shadows/grass)",
            "Lower shadow resolution/distance and sparser grass in SkyrimPrefs.ini.",
            "SkyrimPrefs.ini",
            1024,
            "2500.0000",
            grass("80"),
        ));
        presets.push(quality_preset(
            game,
            "balanced",
            "Balanced (shadows/grass)",
            "Mid-range shadow resolution/distance and grass density in SkyrimPrefs.ini.",
            "SkyrimPrefs.ini",
            2048,
            "4000.0000",
            grass("60"),
        ));
        presets.push(quality_preset(
            game,
            "quality",
            "Quality (shadows/grass)",
            "Higher shadow resolution/distance and denser grass in SkyrimPrefs.ini.",
            "SkyrimPrefs.ini",
            4096,
            "8000.0000",
            grass("40"),
        ));
    }
    presets
}

pub fn find_preset(game_id: &str, reference: &str) -> Option<IniPreset> {
    let needle = reference.trim();
    presets_for_game(game_id)
        .into_iter()
        .find(|preset| {
            preset.id.eq_ignore_ascii_case(needle) || preset.name.eq_ignore_ascii_case(needle)
        })
}

/// Apply a preset to existing files inside an explicit INI directory. Each
/// file is backed up once and written atomically once; missing files are
/// skipped unless the preset marks `create_missing`.
pub fn apply_preset_in_dir(
    ini_dir: &Path,
    preset: &IniPreset,
    dry_run: bool,
) -> Result<IniPresetApplyReport> {
    if !ini_dir.is_dir() {
        return Err(Error::NotFound(format!(
            "INI folder not found: {}",
            ini_dir.display()
        )));
    }
    let mut files = Vec::new();
    let mut warnings = Vec::new();
    let mut any_changed = false;
    for file_spec in &preset.files {
        let trimmed = file_spec.file.trim();
        if trimmed.is_empty()
            || trimmed.contains(['/', '\\'])
            || trimmed.contains("..")
            || !trimmed.to_ascii_lowercase().ends_with(".ini")
        {
            warnings.push(format!(
                "skipped unsafe preset target filename '{}'",
                file_spec.file
            ));
            continue;
        }
        let path = ini_dir.join(trimmed);
        let exists = path.is_file();
        if !exists && !file_spec.create_missing {
            warnings.push(format!(
                "{} not found in {}; skipped (preset does not create missing files)",
                trimmed,
                ini_dir.display()
            ));
            files.push(IniPresetFileReport {
                file: trimmed.to_owned(),
                path: path.display().to_string(),
                changed: false,
                created: false,
                backup_path: None,
                edits: Vec::new(),
            });
            continue;
        }
        let original_bytes = if exists { std::fs::read(&path)? } else { Vec::new() };
        let decoded = if exists {
            decode_text(&original_bytes)?
        } else {
            DecodedText {
                encoding: TextEncoding::Utf8,
                text: String::new(),
                line_ending: "\r\n".to_owned(),
                trailing_newline: true,
            }
        };
        let mut lines = split_lines(&decoded.text);
        let mut edit_reports = Vec::new();
        let mut file_changed = false;
        for edit in &file_spec.edits {
            let section = validate_section(&edit.section)?;
            let key = validate_key(&edit.key)?;
            let value = validate_value(&edit.value)?;
            let old = set_line_value(&mut lines, &section, &key, &value);
            let changed = old.as_deref() != Some(value.as_str());
            file_changed |= changed;
            edit_reports.push(IniPresetEditReport {
                section,
                key,
                old_value: old,
                new_value: value,
                changed,
            });
        }
        let new_bytes = encode_text(
            &lines,
            decoded.encoding,
            &decoded.line_ending,
            decoded.trailing_newline,
        );
        let mut backup_path = None;
        let mut created = false;
        if file_changed {
            any_changed = true;
            if !dry_run {
                if exists {
                    let backup = backup_path_for(&path);
                    std::fs::copy(&path, &backup)?;
                    backup_path = Some(backup.display().to_string());
                } else {
                    created = true;
                }
                write_bytes_atomic(&path, &new_bytes)?;
            } else if !exists {
                created = true;
            }
        }
        files.push(IniPresetFileReport {
            file: trimmed.to_owned(),
            path: path.display().to_string(),
            changed: file_changed,
            created,
            backup_path,
            edits: edit_reports,
        });
    }
    Ok(IniPresetApplyReport {
        game: preset.game.clone(),
        preset: preset.id.clone(),
        preset_name: preset.name.clone(),
        dry_run,
        changed: any_changed,
        files,
        warnings,
    })
}

/// Apply a built-in preset to a game's detected/configured INI folder.
pub fn apply_preset(
    game_id: &str,
    preset_reference: &str,
    dry_run: bool,
) -> Result<IniPresetApplyReport> {
    let Some(game) = canonical_game_id(game_id) else {
        return Err(Error::Invalid(format!(
            "unknown Bethesda INI game '{game_id}'"
        )));
    };
    let Some(preset) = find_preset(game, preset_reference) else {
        return Err(Error::NotFound(format!(
            "no preset '{preset_reference}' for game '{game}'"
        )));
    };
    let location = locate_game(game)?;
    let Some(dir) = location.ini_dir.as_deref() else {
        return Err(Error::NotFound(format!(
            "INI folder for '{}' not found; set one with `modsmith ini set-dir {} <dir>`",
            location.name, game
        )));
    };
    apply_preset_in_dir(Path::new(dir), &preset, dry_run)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_and_edits_preserving_comments_and_crlf() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("Fallout4Custom.ini");
        let original = b"; keep me\r\n[Archive]\r\nbInvalidateOlderFiles=0 ; inline\r\n\r\n[Display]\r\nfValue=1.5\r\n";
        std::fs::write(&path, original).unwrap();
        let doc = read_document(&path, Some("fo4")).unwrap();
        assert_eq!(doc.encoding, "utf-8");
        assert_eq!(doc.line_ending, "crlf");
        assert_eq!(doc.sections, vec!["Archive".to_owned(), "Display".to_owned()]);
        assert_eq!(doc.entries.len(), 2);
        assert_eq!(doc.entries[0].value, "0 ; inline");

        let report = edit_value(&path, "Archive", "bInvalidateOlderFiles", Some("1"), false, false).unwrap();
        assert!(report.changed);
        assert!(report.backup_path.is_some());
        let bytes = std::fs::read(&path).unwrap();
        let text = String::from_utf8(bytes.clone()).unwrap();
        assert!(text.contains("; keep me\r\n[Archive]\r\nbInvalidateOlderFiles=1\r\n"));
        assert!(text.contains("[Display]\r\nfValue=1.5\r\n"));
        assert_eq!(std::fs::read(path.with_extension("ini.modsmith.bak")).unwrap_or_else(|_| std::fs::read(dir.path().join("Fallout4Custom.ini.modsmith.bak")).unwrap()), original.to_vec());
        // untouched inline comment on a different key? replace line drops it, documented.

        let add = edit_value(&path, "General", "bNew", Some("1"), false, false).unwrap();
        assert_eq!(add.action, "add");
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.ends_with("[General]\r\nbNew=1\r\n"));

        let dry = edit_value(&path, "General", "bNew", Some("0"), true, false).unwrap();
        assert!(dry.changed && dry.dry_run && dry.backup_path.is_none());
        assert!(std::fs::read_to_string(&path).unwrap().contains("bNew=1"));

        let removed = edit_value(&path, "General", "bNew", None, false, false).unwrap();
        assert_eq!(removed.action, "remove");
        assert_eq!(removed.removed_lines, 1);
        assert!(!std::fs::read_to_string(&path).unwrap().contains("bNew=1"));

        let restored = restore_backup(&path, false).unwrap();
        assert_eq!(restored.action, "restore");
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains("bNew=1"));
        assert!(!text.contains("bNew=1") || text.contains("bInvalidateOlderFiles=1"));
        let _ = original;
    }

    #[test]
    fn supports_utf16_and_rejects_invalid_text() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("Skyrim.ini");
        let text = "[General]\r\nsLanguage=ENGLISH\r\n";
        let mut bytes = vec![0xFF, 0xFE];
        for unit in text.encode_utf16() {
            bytes.extend_from_slice(&unit.to_le_bytes());
        }
        std::fs::write(&path, &bytes).unwrap();
        let doc = read_document(&path, Some("skyrimse")).unwrap();
        assert_eq!(doc.encoding, "utf-16-le");
        edit_value(&path, "General", "sLanguage", Some("DUTCH"), false, false).unwrap();
        let written = std::fs::read(&path).unwrap();
        assert_eq!(&written[..2], &[0xFF, 0xFE]);
        let decoded_units: Vec<u16> = written[2..]
            .as_chunks::<2>()
            .0
            .iter()
            .map(|pair| u16::from_le_bytes(*pair))
            .collect();
        let decoded = String::from_utf16(&decoded_units).unwrap();
        assert!(decoded.contains("sLanguage=DUTCH"));

        let bad = dir.path().join("bad.ini");
        std::fs::write(&bad, [0xFF, 0xFE, 0x00]).unwrap();
        assert!(read_document(&bad, None).is_err());
        let bad_utf8 = dir.path().join("badutf8.ini");
        std::fs::write(&bad_utf8, [0x5B, 0xFF, 0x5D]).unwrap();
        assert!(read_document(&bad_utf8, None).is_err());
    }

    #[test]
    fn resolves_locations_from_config_and_prefix() {
        let tmp = tempfile::tempdir().unwrap();
        let prefix = tmp.path().join("pfx");
        let docs = prefix.join("drive_c/users/alice/Documents/My Games/Skyrim Special Edition");
        std::fs::create_dir_all(&docs).unwrap();
        std::fs::write(docs.join("Skyrim.ini"), "[General]\n").unwrap();
        std::fs::write(docs.join("SkyrimPrefs.ini"), "[Display]\n").unwrap();
        std::fs::write(docs.join("notes.txt"), "not ini").unwrap();
        let spec = spec_for("skyrimse").unwrap();
        let loc = resolve_location_for_spec(spec, None, Some(prefix.clone()), None);
        assert_eq!(loc.source, "prefix");
        assert_eq!(loc.files.len(), 2);
        assert_eq!(loc.files[0].name, "Skyrim.ini");
        assert_eq!(loc.files[1].name, "SkyrimPrefs.ini");

        let custom = tmp.path().join("custom-ini");
        std::fs::create_dir_all(&custom).unwrap();
        std::fs::write(custom.join("My.json"), "{}").unwrap();
        std::fs::write(custom.join("Oblivion.ini"), "[General]\n").unwrap();
        let spec = spec_for("oblivion").unwrap();
        let loc = resolve_location_for_spec(spec, Some(custom), None, None);
        assert_eq!(loc.source, "config");
        assert_eq!(loc.files.len(), 1);
        assert_eq!(loc.files[0].name, "Oblivion.ini");

        assert_eq!(canonical_game_id("Skyrim Special Edition"), Some("skyrimse"));
        assert_eq!(canonical_game_id("fallout4"), Some("fo4"));
        assert_eq!(canonical_game_id("New Vegas"), Some("falloutnv"));
        assert_eq!(canonical_game_id("unknown"), None);
    }

    #[test]
    fn presets_preview_apply_with_single_backup_and_create_modding_file() {
        let dir = tempfile::tempdir().unwrap();
        let prefs = dir.path().join("Fallout4Prefs.ini");
        std::fs::write(
            &prefs,
            "[Display]\r\niShadowMapResolution=2048\r\nfShadowDistance=12000.0000\r\n[Grass]\r\nfGrassStartFadeDistance=5000.0000\r\n",
        )
        .unwrap();
        let preset = find_preset("fo4", "performance").expect("fo4 performance preset");
        let preview = apply_preset_in_dir(dir.path(), &preset, true).unwrap();
        assert!(preview.dry_run && preview.changed);
        assert_eq!(preview.files.len(), 1);
        assert!(preview.files[0].edits.iter().any(|edit| edit.key == "fDirShadowDistance"));
        assert!(!dir.path().join("Fallout4Prefs.ini.modsmith.bak").exists());
        assert_eq!(
            std::fs::read_to_string(&prefs).unwrap(),
            "[Display]\r\niShadowMapResolution=2048\r\nfShadowDistance=12000.0000\r\n[Grass]\r\nfGrassStartFadeDistance=5000.0000\r\n"
        );
        let applied = apply_preset_in_dir(dir.path(), &preset, false).unwrap();
        assert!(applied.changed);
        assert!(applied.files[0].backup_path.is_some());
        let text = std::fs::read_to_string(&prefs).unwrap();
        assert!(text.contains("iShadowMapResolution=1024"));
        assert!(text.contains("fShadowDistance=6000.0000"));
        assert!(text.contains("fDirShadowDistance=6000.0000"));
        assert!(text.contains("fGrassStartFadeDistance=3000.0000"));
        assert!(dir.path().join("Fallout4Prefs.ini.modsmith.bak").is_file());
        let modding = find_preset("fo4", "modding-ready").unwrap();
        let created = apply_preset_in_dir(dir.path(), &modding, false).unwrap();
        assert!(created.changed && created.files[0].created);
        assert!(created.files[0].backup_path.is_none());
        assert_eq!(
            std::fs::read_to_string(dir.path().join("Fallout4Custom.ini")).unwrap(),
            "[Archive]\r\nbInvalidateOlderFiles=1\r\nsResourceDataDirsFinal=\r\n"
        );
        // Repeated apply is a no-op without a new backup.
        let again = apply_preset_in_dir(dir.path(), &modding, false).unwrap();
        assert!(!again.changed);
        assert!(find_preset("fo4", "does-not-exist").is_none());
        assert!(presets_for_game("skyrimse").iter().any(|p| p.id == "quality"));
        assert!(presets_for_game("oblivion").is_empty());
    }

    #[test]
    fn validates_inputs_and_creates_only_when_allowed() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("New.ini");
        assert!(edit_value(&path, "General", "k", Some("v"), false, false).is_err());
        let created = edit_value(&path, "General", "k", Some("v"), false, true).unwrap();
        assert!(created.created && created.changed);
        assert!(path.is_file());
        let text = std::fs::read_to_string(&path).unwrap();
        assert_eq!(text, "[General]\r\nk=v\r\n");
        assert!(edit_value(&path, "Bad]Section", "k", Some("v"), false, false).is_err());
        assert!(edit_value(&path, "General", "bad=key", Some("v"), false, false).is_err());
        assert!(edit_value(&path, "General", "k", Some("a\nb"), false, false).is_err());
    }
}
