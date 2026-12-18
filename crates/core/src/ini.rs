use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::error::{Error, Result};

/// One INI tweak file shipped in a collection (`INI Tweaks/<name> [<Target>].ini`).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct IniTweakFile {
    pub name: String,
    /// Target INI file name inside `Documents/My Games/Fallout4`, e.g. `Fallout4Custom.ini`.
    pub target_file: String,
    pub content: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IniApplied {
    pub target_file: String,
    pub ini_path: String,
    pub backup_path: Option<String>,
    pub tweaks: Vec<String>,
    pub keys_set: usize,
}

fn parse_sections(content: &str) -> Vec<(String, Vec<(String, String)>)> {
    let mut sections: Vec<(String, Vec<(String, String)>)> = Vec::new();
    for raw in content.lines() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with(';') || line.starts_with('#') {
            continue;
        }
        if line.starts_with('[') && line.ends_with(']') {
            let name = line[1..line.len() - 1].trim().to_owned();
            if !sections.iter().any(|(existing, _)| existing.eq_ignore_ascii_case(&name)) {
                sections.push((name, Vec::new()));
            }
            continue;
        }
        if let Some((key, value)) = line.split_once('=')
            && let Some((_, entries)) = sections.last_mut()
        {
            entries.push((key.trim().to_owned(), value.trim().to_owned()));
        }
    }
    sections
}

fn set_ini_value(lines: &mut Vec<String>, section: &str, key: &str, value: &str) {
    let section_header = format!("[{section}]");
    let mut section_start = None;
    let mut section_end = lines.len();
    for (index, line) in lines.iter().enumerate() {
        let trimmed = line.trim();
        if trimmed.starts_with('[') && trimmed.ends_with(']') {
            if section_start.is_some() {
                section_end = index;
                break;
            }
            if trimmed[1..trimmed.len() - 1].trim().eq_ignore_ascii_case(section) {
                section_start = Some(index);
            }
        }
    }
    if let Some(start) = section_start {
        let mut last_content = start;
        for (index, line) in lines.iter().enumerate().take(section_end).skip(start + 1) {
            let trimmed = line.trim();
            if trimmed.is_empty() || trimmed.starts_with(';') || trimmed.starts_with('#') {
                continue;
            }
            last_content = index;
            if let Some((existing_key, _)) = trimmed.split_once('=')
                && existing_key.trim().eq_ignore_ascii_case(key)
            {
                lines[index] = format!("{key}={value}");
                return;
            }
        }
        lines.insert(last_content + 1, format!("{key}={value}"));
    } else {
        if lines.last().is_some_and(|last| !last.trim().is_empty()) {
            lines.push(String::new());
        }
        lines.push(section_header);
        lines.push(format!("{key}={value}"));
    }
}

/// Apply collection INI tweaks to `ini_dir` (e.g. FO4's `Documents/My Games/Fallout4`).
/// Existing files are backed up once as `<file>.modsmith.bak`.
pub fn apply_tweaks(
    ini_dir: &Path,
    tweaks: &[IniTweakFile],
    dry_run: bool,
) -> Result<Vec<IniApplied>> {
    let mut by_target: std::collections::BTreeMap<String, Vec<&IniTweakFile>> =
        std::collections::BTreeMap::new();
    for tweak in tweaks {
        by_target
            .entry(tweak.target_file.clone())
            .or_default()
            .push(tweak);
    }
    let mut applied = Vec::new();
    if !dry_run {
        std::fs::create_dir_all(ini_dir)?;
    }
    for (target_file, files) in by_target {
        // Reject path components in target file names.
        if target_file.contains('/') || target_file.contains('\\') || target_file.contains("..") {
            return Err(Error::Invalid(format!(
                "invalid INI tweak target file: {target_file}"
            )));
        }
        let ini_path = ini_dir.join(&target_file);
        let original = if ini_path.is_file() {
            std::fs::read_to_string(&ini_path)?
        } else {
            String::new()
        };
        let mut lines: Vec<String> = original.lines().map(str::to_owned).collect();
        let mut keys_set = 0usize;
        let mut names = Vec::new();
        for tweak in files {
            names.push(tweak.name.clone());
            for (section, entries) in parse_sections(&tweak.content) {
                for (key, value) in entries {
                    set_ini_value(&mut lines, &section, &key, &value);
                    keys_set += 1;
                }
            }
        }
        let mut backup_path = None;
        if !dry_run {
            if ini_path.is_file() {
                let backup = PathBuf::from(format!("{}.modsmith.bak", ini_path.display()));
                std::fs::copy(&ini_path, &backup)?;
                backup_path = Some(backup.display().to_string());
            }
            let mut output = lines.join("\n");
            if !output.is_empty() && !output.ends_with('\n') {
                output.push('\n');
            }
            let tmp = ini_path.with_extension(format!(
                "tmp-{}-{}",
                std::process::id(),
                crate::config::now_unix()
            ));
            std::fs::write(&tmp, output)?;
            std::fs::rename(&tmp, &ini_path)?;
        }
        applied.push(IniApplied {
            target_file,
            ini_path: ini_path.display().to_string(),
            backup_path,
            tweaks: names,
            keys_set,
        });
    }
    Ok(applied)
}

/// Apply collection INI tweaks to Cyberpunk 2077 configuration files under the
/// game install root. Targets without path separators resolve to the known
/// config directories (platform/pc first, then base, r6/config, bin/x64);
/// targets with a safe relative path are resolved directly under the game root.
/// Existing files are backed up as `<file>.modsmith.bak`.
pub fn apply_cp2077_tweaks(
    game_root: &Path,
    tweaks: &[IniTweakFile],
    dry_run: bool,
) -> Result<(Vec<IniApplied>, Vec<String>)> {
    use std::collections::BTreeMap;
    let mut warnings: Vec<String> = Vec::new();
    let mut grouped: BTreeMap<(PathBuf, String), Vec<IniTweakFile>> = BTreeMap::new();
    for tweak in tweaks {
        let normalized = tweak.target_file.trim().replace('\\', "/");
        let target_path = if normalized.contains('/') {
            let Some(relative) = crate::archive::safe_relative_path(&normalized) else {
                warnings.push(format!(
                    "CP2077 INI tweak '{}' has an unsafe target file '{}'; skipped",
                    tweak.name, tweak.target_file
                ));
                continue;
            };
            let candidate = game_root.join(&relative);
            if candidate.is_file() {
                Some(candidate)
            } else {
                None
            }
        } else {
            resolve_cp2077_config_target(game_root, &normalized)
        };
        let Some(path) = target_path else {
            warnings.push(format!(
                "CP2077 INI tweak '{}': target config file '{}' not found under the game install; skipped",
                tweak.name, tweak.target_file
            ));
            continue;
        };
        let Some(parent) = path.parent().map(Path::to_path_buf) else {
            continue;
        };
        let Some(filename) = path.file_name().and_then(|name| name.to_str()) else {
            continue;
        };
        grouped
            .entry((parent, filename.to_owned()))
            .or_default()
            .push(IniTweakFile {
                name: tweak.name.clone(),
                target_file: filename.to_owned(),
                content: tweak.content.clone(),
            });
    }
    let mut applied = Vec::new();
    for ((parent, _filename), files) in grouped {
        let mut result = apply_tweaks(&parent, &files, dry_run)?;
        applied.append(&mut result);
    }
    Ok((applied, warnings))
}

fn resolve_cp2077_config_target(game_root: &Path, filename: &str) -> Option<PathBuf> {
    if filename.is_empty() || filename.contains('/') || filename.contains('\\') {
        return None;
    }
    for relative in [
        "engine/config/platform/pc",
        "engine/config/base",
        "r6/config",
        "bin/x64",
        "engine/config",
    ] {
        let candidate = game_root.join(relative).join(filename);
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    // Fall back to a shallow case-insensitive lookup in the config trees.
    for relative in ["engine/config", "r6/config"] {
        let root = game_root.join(relative);
        if !root.is_dir() {
            continue;
        }
        for entry in walkdir::WalkDir::new(&root)
            .max_depth(5)
            .follow_links(false)
            .into_iter()
            .flatten()
        {
            if entry.file_type().is_file()
                && entry
                    .file_name()
                    .to_str()
                    .is_some_and(|name| name.eq_ignore_ascii_case(filename))
            {
                return Some(entry.path().to_path_buf());
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn merges_sections_and_replaces_existing_keys() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("Fallout4Custom.ini"),
            "[General]\nsLanguage=nl\n\n[Archive]\nbInvalidateOlderFiles=0\n",
        )
        .unwrap();
        let tweaks = vec![
            IniTweakFile {
                name: "Allow Modding".to_owned(),
                target_file: "Fallout4Custom.ini".to_owned(),
                content: "[Archive]\nbInvalidateOlderFiles=1\nsResourceDataDirsFinal=\n".to_owned(),
            },
            IniTweakFile {
                name: "Lights".to_owned(),
                target_file: "Fallout4Custom.ini".to_owned(),
                content: "[Display]\nfPipboyScreenEmitIntensityPA=1.25\n".to_owned(),
            },
            IniTweakFile {
                name: "Allow Modding 1".to_owned(),
                target_file: "Fallout4.ini".to_owned(),
                content: "[Archive]\nsResourceDataDirsFinal=\n".to_owned(),
            },
        ];
        let applied = apply_tweaks(dir.path(), &tweaks, false).unwrap();
        assert_eq!(applied.len(), 2);
        let custom = std::fs::read_to_string(dir.path().join("Fallout4Custom.ini")).unwrap();
        assert!(custom.contains("sLanguage=nl"));
        assert!(custom.contains("bInvalidateOlderFiles=1"));
        assert!(!custom.contains("bInvalidateOlderFiles=0"));
        assert!(custom.contains("sResourceDataDirsFinal=\n"));
        assert!(custom.contains("[Display]\nfPipboyScreenEmitIntensityPA=1.25\n"));
        assert!(dir.path().join("Fallout4Custom.ini.modsmith.bak").is_file());
        let main = std::fs::read_to_string(dir.path().join("Fallout4.ini")).unwrap();
        assert_eq!(main, "[Archive]\nsResourceDataDirsFinal=\n");
        // Idempotent: second run keeps single keys.
        apply_tweaks(dir.path(), &tweaks, false).unwrap();
        let custom = std::fs::read_to_string(dir.path().join("Fallout4Custom.ini")).unwrap();
        assert_eq!(custom.matches("bInvalidateOlderFiles=1").count(), 1);
        assert_eq!(custom.matches("[Display]").count(), 1);
        // Dry run does not create files.
        let dry = apply_tweaks(dir.path(), &tweaks, true).unwrap();
        assert!(dry[0].backup_path.is_none());
    }
    #[test]
    fn cp2077_tweaks_target_platform_config_and_report_missing() {
        let dir = tempfile::tempdir().unwrap();
        let platform = dir.path().join("engine/config/platform/pc");
        let base = dir.path().join("engine/config/base");
        std::fs::create_dir_all(&platform).unwrap();
        std::fs::create_dir_all(&base).unwrap();
        std::fs::write(
            platform.join("rendering.ini"),
            b"[Rendering]\nOldValue=1\n",
        )
        .unwrap();
        std::fs::write(base.join("rendering.ini"), b"[Rendering]\nBaseOnly=1\n").unwrap();
        let tweaks = vec![
            IniTweakFile {
                name: "Test Tweak".to_owned(),
                target_file: "rendering.ini".to_owned(),
                content: "[Rendering]\nOldValue=2\nNewValue=3\n".to_owned(),
            },
            IniTweakFile {
                name: "Missing Tweak".to_owned(),
                target_file: "does_not_exist.ini".to_owned(),
                content: "[General]\nX=1\n".to_owned(),
            },
        ];
        let (applied, warnings) = apply_cp2077_tweaks(dir.path(), &tweaks, false).unwrap();
        assert_eq!(applied.len(), 1);
        assert!(applied[0].ini_path.contains("platform/pc/rendering.ini"));
        assert_eq!(warnings.len(), 1);
        assert!(warnings[0].contains("does_not_exist.ini"));
        let platform_text = std::fs::read_to_string(platform.join("rendering.ini")).unwrap();
        assert!(platform_text.contains("OldValue=2"));
        assert!(platform_text.contains("NewValue=3"));
        assert!(platform.join("rendering.ini.modsmith.bak").is_file());
        let base_text = std::fs::read_to_string(base.join("rendering.ini")).unwrap();
        assert_eq!(base_text, "[Rendering]\nBaseOnly=1\n");
    }

}
