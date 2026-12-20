//! Safe Linux Steam launch-option presets and `localconfig.vdf` updater.
//!
//! Steam stores per-game Launch Options in
//! `userdata/<account>/config/localconfig.vdf`. Editing that file while Steam
//! is running is unsafe (Steam can overwrite it on exit), so writes are refused
//! unless Steam is closed. Every modified file is backed up first and written
//! atomically; previews/inspection never write.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::error::{Error, Result};

pub const FO4_APP_ID: &str = "377160";
pub const CP2077_APP_ID: &str = "1091500";
pub const STARFIELD_APP_ID: &str = "1716740";

pub const FO4_LAUNCH_OPTIONS: &str =
    r#"WINEDLLOVERRIDES="winhttp=n,b" bash -c 'args=("$@"); for i in "${!args[@]}"; do case "${args[$i]}" in *Fallout4Launcher.exe|*Fallout4.exe) args[$i]="${args[$i]%/*}/f4se_loader.exe";; esac; done; exec "${args[@]}"' -- %command%"#;

/// Cyberpunk 2077 CET/redscript DLL overrides plus the `TZ=UTC` workaround
/// for redscript failing to start on some Proton versions.
pub const CP2077_LAUNCH_OPTIONS: &str = r#"WINEDLLOVERRIDES="winmm,version=n,b" TZ=UTC %command%"#;

/// Starfield Script Extender: replace Starfield.exe in Steam's command with
/// sfse_loader.exe (the loader must exist in the game root).
pub const STARFIELD_LAUNCH_OPTIONS: &str =
    r#"bash -c 'exec "${@/Starfield.exe/sfse_loader.exe}"' -- %command%"#;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct LaunchOptionPreset {
    pub game: String,
    pub name: String,
    pub app_id: String,
    pub launch_options: String,
    pub notes: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SteamLocalConfigFile {
    pub path: String,
    pub current: Option<String>,
    pub changed: bool,
    pub applied: bool,
    pub backup_path: Option<String>,
    pub created_app_block: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SteamLaunchOptionsReport {
    pub game: String,
    pub name: String,
    pub app_id: String,
    pub recommended: String,
    pub options_to_write: String,
    pub reset: bool,
    pub apply_requested: bool,
    pub applied: bool,
    pub dry_run: bool,
    pub steam_running: bool,
    pub localconfigs: Vec<SteamLocalConfigFile>,
    pub notes: String,
    pub warnings: Vec<String>,
}

pub fn preset_for_game(raw: &str) -> Option<LaunchOptionPreset> {
    let game = match raw.trim().to_ascii_lowercase().replace([' ', '_'], "").as_str() {
        "fo4" | "fallout4" => "fo4",
        "cp2077" | "cyberpunk2077" | "cyberpunk" => "cp2077",
        "starfield" | "sf" => "starfield",
        _ => return None,
    };
    Some(match game {
        "fo4" => LaunchOptionPreset {
            game: "fo4".to_owned(),
            name: "Fallout 4".to_owned(),
            app_id: FO4_APP_ID.to_owned(),
            launch_options: FO4_LAUNCH_OPTIONS.to_owned(),
            notes: "Starts f4se_loader.exe instead of Fallout4Launcher.exe/Fallout4.exe; WINEDLLOVERRIDES lets the WinHTTP.dll xSE PluginPreloader load. Install F4SE in the game root first.".to_owned(),
        },
        "cp2077" => LaunchOptionPreset {
            game: "cp2077".to_owned(),
            name: "Cyberpunk 2077".to_owned(),
            app_id: CP2077_APP_ID.to_owned(),
            launch_options: CP2077_LAUNCH_OPTIONS.to_owned(),
            notes: "WINEDLLOVERRIDES loads CET/redscript/REDmod DLLs through Proton; TZ=UTC prevents the redscript startup failure on some Proton versions. Add trailing -modded if you launch directly from Steam with REDmods and need REDmod recompilation on start (ModSmith Play adds -modded itself when REDmods are active).".to_owned(),
        },
        _ => LaunchOptionPreset {
            game: "starfield".to_owned(),
            name: "Starfield".to_owned(),
            app_id: STARFIELD_APP_ID.to_owned(),
            launch_options: STARFIELD_LAUNCH_OPTIONS.to_owned(),
            notes: "Replaces Starfield.exe in Steam's launch command with sfse_loader.exe so SFSE plugins load; install SFSE (sfse_loader.exe and its DLL) in the Starfield game root first.".to_owned(),
        },
    })
}

pub fn all_presets() -> Vec<LaunchOptionPreset> {
    ["fo4", "cp2077", "starfield"]
        .into_iter()
        .filter_map(preset_for_game)
        .collect()
}

fn home_dir() -> Option<PathBuf> {
    std::env::var_os("HOME").map(PathBuf::from)
}

pub fn steam_running() -> bool {
    let Ok(entries) = std::fs::read_dir("/proc") else {
        return false;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(name) = name.to_str() else {
            continue;
        };
        if !name.chars().all(|ch| ch.is_ascii_digit()) {
            continue;
        }
        let Ok(comm) = std::fs::read_to_string(entry.path().join("comm")) else {
            continue;
        };
        let comm = comm.trim().to_ascii_lowercase();
        if comm == "steam" || comm.starts_with("steamwebhelper") {
            return true;
        }
    }
    false
}

pub fn find_localconfig_files(steam_root: Option<&Path>) -> Vec<PathBuf> {
    let roots: Vec<PathBuf> = if let Some(root) = steam_root {
        vec![root.to_path_buf()]
    } else if let Some(env_root) = std::env::var_os("MODSMITH_STEAM_ROOT")
        && !env_root.is_empty()
    {
        vec![PathBuf::from(env_root)]
    } else if let Some(home) = home_dir() {
        vec![
            home.join(".local/share/Steam"),
            home.join(".steam/steam"),
            home.join(".steam/root"),
            home.join(".var/app/com.valvesoftware.Steam/.local/share/Steam"),
        ]
    } else {
        Vec::new()
    };
    let mut seen_roots: HashSet<PathBuf> = HashSet::new();
    let mut files: Vec<PathBuf> = Vec::new();
    for root in roots {
        let canonical = std::fs::canonicalize(&root).unwrap_or(root);
        if !seen_roots.insert(canonical.clone()) {
            continue;
        }
        let userdata = canonical.join("userdata");
        let Ok(entries) = std::fs::read_dir(&userdata) else {
            continue;
        };
        let mut account_dirs: Vec<PathBuf> = entries
            .flatten()
            .map(|entry| entry.path())
            .filter(|path| path.is_dir())
            .collect();
        account_dirs.sort();
        for account in account_dirs {
            let candidate = account.join("config/localconfig.vdf");
            if candidate.is_file() && !files.contains(&candidate) {
                files.push(candidate);
            }
        }
    }
    files
}

fn parse_quoted(input: &str) -> Option<(String, &str)> {
    let mut chars = input.char_indices();
    let (_, first) = chars.next()?;
    if first != '"' {
        return None;
    }
    let mut value = String::new();
    let mut escaped = false;
    for (index, ch) in chars {
        if escaped {
            match ch {
                'n' => value.push('\n'),
                't' => value.push('\t'),
                '\\' => value.push('\\'),
                '"' => value.push('"'),
                other => value.push(other),
            }
            escaped = false;
        } else if ch == '\\' {
            escaped = true;
        } else if ch == '"' {
            return Some((value, &input[index + 1..]));
        } else {
            value.push(ch);
        }
    }
    None
}

fn escape_vdf_value(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for ch in value.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => {}
            other => out.push(other),
        }
    }
    out
}

fn line_ending(line: &str) -> &'static str {
    if line.ends_with("\r\n") {
        "\r\n"
    } else if line.ends_with('\n') {
        "\n"
    } else {
        ""
    }
}

fn detect_newline(text: &str) -> &'static str {
    if text.contains("\r\n") { "\r\n" } else { "\n" }
}

#[derive(Default)]
struct AppBlock {
    start_line: Option<usize>,
    end_line: Option<usize>,
    launch_line: Option<usize>,
    launch_value: Option<String>,
}

struct VdfScan {
    apps_close_line: Option<usize>,
    app: AppBlock,
    found_apps: bool,
}

fn scan_localconfig(lines: &[&str], app_id: &str) -> Result<VdfScan> {
    let apps_path = [
        "UserLocalConfigStore",
        "Software",
        "Valve",
        "Steam",
        "apps",
    ];
    let mut stack: Vec<String> = Vec::new();
    let mut pending_key: Option<String> = None;
    let mut scan = VdfScan {
        apps_close_line: None,
        app: AppBlock::default(),
        found_apps: false,
    };
    for (line_index, raw_line) in lines.iter().enumerate() {
        let trimmed = raw_line.trim();
        if trimmed.is_empty() || trimmed.starts_with("//") {
            continue;
        }
        if trimmed == "{" {
            let key = pending_key.take().unwrap_or_default();
            let is_apps = key == "apps" && stack.len() == 4 && {
                stack[0] == apps_path[0]
                    && stack[1] == apps_path[1]
                    && stack[2] == apps_path[2]
                    && stack[3] == apps_path[3]
            };
            let is_app_block = key == app_id
                && stack.len() == apps_path.len()
                && stack.iter().zip(apps_path).all(|(left, right)| left == right);
            if is_apps {
                scan.found_apps = true;
            }
            if is_app_block {
                scan.app.start_line = Some(line_index);
            }
            stack.push(key);
            continue;
        }
        if trimmed == "}" {
            let popped = stack.pop();
            let under_apps = stack.len() == apps_path.len()
                && stack.iter().zip(apps_path).all(|(left, right)| left == right);
            if under_apps && popped.as_deref() == Some(app_id) {
                scan.app.end_line = Some(line_index);
            }
            let under_apps_parent = stack.len() == 4
                && stack[0] == apps_path[0]
                && stack[1] == apps_path[1]
                && stack[2] == apps_path[2]
                && stack[3] == apps_path[3];
            if under_apps_parent && popped.as_deref() == Some("apps") {
                scan.apps_close_line = Some(line_index);
            }
            pending_key = None;
            continue;
        }
        let Some((key, rest)) = parse_quoted(trimmed) else {
            return Err(Error::Invalid(format!(
                "unsupported localconfig.vdf line {}: {}",
                line_index + 1,
                trimmed
            )));
        };
        let rest = rest.trim();
        if rest.is_empty() {
            pending_key = Some(key);
            continue;
        }
        if let Some((value, trailing)) = parse_quoted(rest) {
            if !trailing.trim().is_empty() {
                return Err(Error::Invalid(format!(
                    "unexpected trailing data in localconfig.vdf line {}",
                    line_index + 1
                )));
            }
            if stack.len() == 6
                && stack[0] == apps_path[0]
                && stack[1] == apps_path[1]
                && stack[2] == apps_path[2]
                && stack[3] == apps_path[3]
                && stack[4] == "apps"
                && stack[5] == app_id
                && key == "LaunchOptions"
            {
                scan.app.launch_line = Some(line_index);
                scan.app.launch_value = Some(value);
            }
        } else {
            return Err(Error::Invalid(format!(
                "unsupported localconfig.vdf value at line {}",
                line_index + 1
            )));
        }
    }
    if scan.apps_close_line.is_none() && scan.found_apps {
        // The stack check above must see the pop from ["...","apps"] back to
        // the four parent entries; detect it through a second lightweight pass
        // when the first pass did not record it.
        let mut stack: Vec<String> = Vec::new();
        let mut pending_key: Option<String> = None;
        for (line_index, raw_line) in lines.iter().enumerate() {
            let trimmed = raw_line.trim();
            if trimmed == "{" {
                stack.push(pending_key.take().unwrap_or_default());
            } else if trimmed == "}" {
                if stack.len() == 5
                    && stack[0] == apps_path[0]
                    && stack[1] == apps_path[1]
                    && stack[2] == apps_path[2]
                    && stack[3] == apps_path[3]
                    && stack[4] == "apps"
                {
                    scan.apps_close_line = Some(line_index);
                    break;
                }
                stack.pop();
                pending_key = None;
            } else if let Some((key, rest)) = parse_quoted(trimmed)
                && rest.trim().is_empty()
            {
                pending_key = Some(key);
            }
        }
    }
    Ok(scan)
}

pub fn current_launch_options(text: &str, app_id: &str) -> Result<Option<String>> {
    let lines: Vec<&str> = text.split_inclusive('\n').collect();
    let scan = scan_localconfig(&lines, app_id)?;
    Ok(scan.app.launch_value)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PatchedLocalConfig {
    pub text: String,
    pub old: Option<String>,
    pub changed: bool,
    pub created_app_block: bool,
}

pub fn patch_localconfig_text(
    text: &str,
    app_id: &str,
    options: &str,
) -> Result<PatchedLocalConfig> {
    if options.contains('\n') || options.contains('\r') {
        return Err(Error::Invalid(
            "Steam launch options must be a single line".to_owned(),
        ));
    }
    let lines: Vec<&str> = text.split_inclusive('\n').collect();
    let scan = scan_localconfig(&lines, app_id)?;
    if !scan.found_apps {
        return Err(Error::NotFound(
            "localconfig.vdf has no Software/Valve/Steam/apps block".to_owned(),
        ));
    }
    if scan.app.launch_value.as_deref() == Some(options) {
        return Ok(PatchedLocalConfig {
            text: text.to_owned(),
            old: scan.app.launch_value,
            changed: false,
            created_app_block: false,
        });
    }
    let newline = detect_newline(text);
    let mut output_lines: Vec<String> = lines.iter().map(|line| (*line).to_owned()).collect();
    let old = scan.app.launch_value.clone();
    if let Some(line_index) = scan.app.launch_line {
        let original = output_lines[line_index].as_str();
        let indent: String = original
            .chars()
            .take_while(|ch| *ch == ' ' || *ch == '\t')
            .collect();
        let ending = line_ending(original);
        let escaped = escape_vdf_value(options);
        output_lines[line_index] =
            format!("{indent}\"LaunchOptions\"\t\t\"{escaped}\"{ending}");
    } else if let Some(close_line) = scan.app.end_line {
        let closing = output_lines[close_line].as_str();
        let close_indent: String = closing
            .chars()
            .take_while(|ch| *ch == ' ' || *ch == '\t')
            .collect();
        let indent = format!("{close_indent}\t");
        let ending = line_ending(closing);
        let ending = if ending.is_empty() { newline } else { ending };
        let escaped = escape_vdf_value(options);
        output_lines.insert(
            close_line,
            format!("{indent}\"LaunchOptions\"\t\t\"{escaped}\"{ending}"),
        );
    } else {
        let Some(apps_close_line) = scan.apps_close_line else {
            return Err(Error::Invalid(
                "localconfig.vdf apps block has no closing brace".to_owned(),
            ));
        };
        let closing = output_lines[apps_close_line].as_str();
        let apps_indent: String = closing
            .chars()
            .take_while(|ch| *ch == ' ' || *ch == '\t')
            .collect();
        let app_indent = format!("{apps_indent}\t");
        let inner_indent = format!("{app_indent}\t");
        let escaped = escape_vdf_value(options);
        let inserted = format!(
            "{app_indent}\"{app_id}\"{newline}{app_indent}{{{newline}{inner_indent}\"LaunchOptions\"\t\t\"{escaped}\"{newline}{app_indent}}}{newline}"
        );
        output_lines.insert(apps_close_line, inserted);
        return Ok(PatchedLocalConfig {
            text: output_lines.concat(),
            old,
            changed: true,
            created_app_block: true,
        });
    }
    Ok(PatchedLocalConfig {
        text: output_lines.concat(),
        old,
        changed: true,
        created_app_block: false,
    })
}

fn backup_path_for(path: &Path) -> PathBuf {
    let file_name = path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("localconfig.vdf");
    path.with_file_name(format!("{file_name}.modsmith.bak"))
}

fn write_atomic(path: &Path, text: &str) -> Result<()> {
    let parent = path
        .parent()
        .ok_or_else(|| Error::Invalid("localconfig.vdf has no parent directory".to_owned()))?;
    let permissions = std::fs::metadata(path)?.permissions();
    let tmp = parent.join(format!(
        ".{}.modsmith-tmp-{}",
        path.file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("localconfig.vdf"),
        std::process::id()
    ));
    std::fs::write(&tmp, text)?;
    std::fs::set_permissions(&tmp, permissions)?;
    if let Err(error) = std::fs::rename(&tmp, path) {
        let _ = std::fs::remove_file(&tmp);
        return Err(error.into());
    }
    Ok(())
}

fn apply_to_file(
    path: &Path,
    app_id: &str,
    options: &str,
    apply: bool,
) -> Result<SteamLocalConfigFile> {
    let text = std::fs::read_to_string(path)?;
    let patched = patch_localconfig_text(&text, app_id, options)?;
    let mut backup = None;
    let mut applied = false;
    if apply && patched.changed {
        let backup_file = backup_path_for(path);
        std::fs::copy(path, &backup_file)?;
        write_atomic(path, &patched.text)?;
        backup = Some(backup_file.display().to_string());
        applied = true;
    }
    Ok(SteamLocalConfigFile {
        path: path.display().to_string(),
        current: patched.old,
        changed: patched.changed,
        applied,
        backup_path: backup,
        created_app_block: patched.created_app_block,
    })
}

/// Inspect and optionally apply the recommended Linux Steam launch options for
/// `game`. Without `apply` this only reads the localconfig files. Writes require
/// Steam to be closed, create `localconfig.vdf.modsmith.bak` and use an atomic
/// rename.
pub fn steam_launch_options(
    game: Option<&str>,
    steam_root: Option<&Path>,
    apply: bool,
    reset: bool,
) -> Result<SteamLaunchOptionsReport> {
    let preset = match game {
        Some(raw) => preset_for_game(raw)
            .ok_or_else(|| Error::Invalid(format!("unknown game '{raw}' (known: fo4, cp2077, starfield)")))?,
        None => return Err(Error::Invalid("game is required (fo4, cp2077 or starfield)".to_owned())),
    };
    let options = if reset {
        String::new()
    } else {
        preset.launch_options.clone()
    };
    let localconfigs = find_localconfig_files(steam_root);
    if localconfigs.is_empty() {
        return Err(Error::NotFound(
            "Steam localconfig.vdf not found (looked for userdata/*/config/localconfig.vdf; pass --steam-root)".to_owned(),
        ));
    }
    let running = steam_running();
    if apply && running {
        return Err(Error::Conflict(
            "Steam is running; close Steam completely (Steam → Exit) before applying launch options, otherwise Steam may overwrite localconfig.vdf on exit".to_owned(),
        ));
    }
    let mut files = Vec::new();
    let warnings = Vec::new();
    for path in localconfigs {
        files.push(apply_to_file(&path, &preset.app_id, &options, apply)?);
    }
    let applied = files.iter().any(|file| file.applied);
    Ok(SteamLaunchOptionsReport {
        game: preset.game.clone(),
        name: preset.name.clone(),
        app_id: preset.app_id.clone(),
        recommended: preset.launch_options.clone(),
        options_to_write: options,
        reset,
        apply_requested: apply,
        applied,
        dry_run: !apply,
        steam_running: running,
        localconfigs: files,
        notes: preset.notes.clone(),
        warnings,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_localconfig() -> String {
        "\"UserLocalConfigStore\"\n{\n\t\"Software\"\n\t{\n\t\t\"Valve\"\n\t\t{\n\t\t\t\"Steam\"\n\t\t\t{\n\t\t\t\t\"apps\"\n\t\t\t\t{\n\t\t\t\t\t\"377160\"\n\t\t\t\t\t{\n\t\t\t\t\t\t\"Playtime\"\t\t\"10\"\n\t\t\t\t\t\t\"LaunchOptions\"\t\t\"old \\\"value\\\"\"\n\t\t\t\t\t}\n\t\t\t\t\t\"1091500\"\n\t\t\t\t\t{\n\t\t\t\t\t\t\"Playtime\"\t\t\"5\"\n\t\t\t\t\t}\n\t\t\t\t}\n\t\t\t}\n\t\t}\n\t}\n}\n"
            .to_owned()
    }

    #[test]
    fn preset_values_cover_supported_games() {
        assert!(preset_for_game("Fallout 4").unwrap().launch_options.contains("f4se_loader.exe"));
        assert!(preset_for_game("cp2077").unwrap().launch_options.contains("winmm,version=n,b"));
        assert!(preset_for_game("starfield").unwrap().launch_options.contains("sfse_loader.exe"));
        assert!(preset_for_game("unknown").is_none());
        assert_eq!(all_presets().len(), 3);
    }

    #[test]
    fn patches_existing_launch_options_and_preserves_rest() {
        let original = sample_localconfig();
        assert_eq!(
            current_launch_options(&original, "377160").unwrap().as_deref(),
            Some("old \"value\"")
        );
        let patched = patch_localconfig_text(&original, "377160", CP2077_LAUNCH_OPTIONS).unwrap();
        assert!(patched.changed);
        assert_eq!(patched.old.as_deref(), Some("old \"value\""));
        assert_eq!(
            current_launch_options(&patched.text, "377160").unwrap().as_deref(),
            Some(CP2077_LAUNCH_OPTIONS)
        );
        assert!(patched.text.contains("\"Playtime\"\t\t\"10\""));
        let again = patch_localconfig_text(&patched.text, "377160", CP2077_LAUNCH_OPTIONS).unwrap();
        assert!(!again.changed);
    }

    #[test]
    fn inserts_missing_launch_options_and_missing_app_block() {
        let original = sample_localconfig();
        let added = patch_localconfig_text(&original, "1091500", CP2077_LAUNCH_OPTIONS).unwrap();
        assert!(added.changed && !added.created_app_block);
        assert_eq!(
            current_launch_options(&added.text, "1091500").unwrap().as_deref(),
            Some(CP2077_LAUNCH_OPTIONS)
        );
        let created = patch_localconfig_text(&original, "1716740", STARFIELD_LAUNCH_OPTIONS).unwrap();
        assert!(created.changed && created.created_app_block);
        assert_eq!(
            current_launch_options(&created.text, "1716740").unwrap().as_deref(),
            Some(STARFIELD_LAUNCH_OPTIONS)
        );
        assert_eq!(
            current_launch_options(&created.text, "377160").unwrap().as_deref(),
            Some("old \"value\"")
        );
    }

    #[test]
    fn preserves_crlf_and_writes_backup_atomically() {
        let original = sample_localconfig().replace('\n', "\r\n");
        let patched = patch_localconfig_text(&original, "377160", FO4_LAUNCH_OPTIONS).unwrap();
        assert!(!patched.text.replace("\r\n", "").contains('\n'));
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("localconfig.vdf");
        std::fs::write(&file, &original).unwrap();
        let report = apply_to_file(&file, "377160", FO4_LAUNCH_OPTIONS, true).unwrap();
        assert!(report.applied && report.changed);
        let backup = report.backup_path.unwrap();
        assert_eq!(std::fs::read_to_string(&backup).unwrap(), original);
        let updated = std::fs::read_to_string(&file).unwrap();
        assert_eq!(
            current_launch_options(&updated, "377160").unwrap().as_deref(),
            Some(FO4_LAUNCH_OPTIONS)
        );
        assert!(updated.contains("\r\n"));
        let preview = apply_to_file(&file, "377160", FO4_LAUNCH_OPTIONS, false).unwrap();
        assert!(!preview.changed && !preview.applied);
    }
}
