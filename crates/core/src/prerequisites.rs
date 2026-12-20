//! First-run / on-demand checks for external modding prerequisites:
//! Fallout 4 Script Extender (F4SE), Cyberpunk 2077 REDmod DLC and Starfield
//! Script Extender (SFSE). These are separate downloads/tools; ModSmith must
//! never imply that installing a mod or deploying a profile installs them.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::error::Result;
use crate::games;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PrerequisiteStatus {
    pub game: String,
    pub game_name: String,
    pub tool: String,
    pub required_for: String,
    pub game_detected: bool,
    pub installed: bool,
    pub install_dir: Option<String>,
    pub checked_path: Option<String>,
    pub hint: String,
}

fn game_root(install_data_dir: &Path, strip_data: bool) -> PathBuf {
    if strip_data
        && install_data_dir
            .file_name()
            .and_then(|name| name.to_str())
            .is_some_and(|name| name.eq_ignore_ascii_case("data"))
    {
        install_data_dir
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_else(|| install_data_dir.to_path_buf())
    } else {
        install_data_dir.to_path_buf()
    }
}

fn resolve_file_ci(base: &Path, relative: &str) -> Option<PathBuf> {
    let components: Vec<&str> = relative
        .split('/')
        .filter(|component| !component.is_empty())
        .collect();
    if components.is_empty() {
        return None;
    }
    let mut current = base.to_path_buf();
    for (index, component) in components.iter().enumerate() {
        let entries = std::fs::read_dir(&current).ok()?;
        let mut fallback: Option<PathBuf> = None;
        let mut exact: Option<PathBuf> = None;
        for entry in entries.flatten() {
            let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
                continue;
            };
            if name == *component {
                exact = Some(entry.path());
                break;
            }
            if fallback.is_none() && name.eq_ignore_ascii_case(component) {
                fallback = Some(entry.path());
            }
        }
        current = exact.or(fallback)?;
        if index + 1 == components.len() {
            return current.is_file().then_some(current);
        }
        if !current.is_dir() {
            return None;
        }
    }
    None
}

fn missing_hint(tool: &str, checked_path: &Path) -> String {
    match tool {
        "F4SE" => "Missing f4se_loader.exe in the Fallout 4 game root. Download F4SE from https://f4se.silverlock.org/ and extract f4se_loader.exe + its DLLs next to Fallout4.exe. For xSE PluginPreloader mods also place WinHTTP.dll and xSE PluginPreloader.xml there.".to_owned(),
        "REDmod" => "Missing tools/redmod/bin/redMod.exe. Install the free REDmod DLC in Steam (Cyberpunk 2077 -> Manage -> DLC -> REDmod); mods that ship REDmod folders need it.".to_owned(),
        "SFSE" => "Missing sfse_loader.exe in the Starfield game root. Install SFSE (Nexus Mods Starfield mod 106: sfse_loader.exe + its DLL) next to Starfield.exe.".to_owned(),
        _ => format!("Missing at {}", checked_path.display()),
    }
}

fn check_for_root(
    game: &str,
    game_name: &str,
    tool: &str,
    required_for: &str,
    root: &Path,
    relative: &str,
    extra_required: Option<&str>,
) -> PrerequisiteStatus {
    let found = resolve_file_ci(root, relative);
    let extra_ok = extra_required.is_none_or(|extra| resolve_file_ci(root, extra).is_some());
    let installed = found.is_some() && extra_ok;
    let checked_path = if let Some(found) = &found {
        found.clone()
    } else {
        root.join(relative)
    };
    let hint = if installed {
        format!("Found: {}", checked_path.display())
    } else if found.is_some() && !extra_ok {
        let extra = extra_required.unwrap_or("required companion file");
        format!(
            "Found {}, but missing {} (incomplete REDmod DLC installation; verify the DLC in Steam).",
            checked_path.display(),
            root.join(extra).display()
        )
    } else {
        missing_hint(tool, &checked_path)
    };
    PrerequisiteStatus {
        game: game.to_owned(),
        game_name: game_name.to_owned(),
        tool: tool.to_owned(),
        required_for: required_for.to_owned(),
        game_detected: true,
        installed,
        install_dir: Some(root.display().to_string()),
        checked_path: Some(checked_path.display().to_string()),
        hint,
    }
}

fn missing_game_status(
    game: &str,
    game_name: &str,
    tool: &str,
    required_for: &str,
    hint: &str,
) -> PrerequisiteStatus {
    PrerequisiteStatus {
        game: game.to_owned(),
        game_name: game_name.to_owned(),
        tool: tool.to_owned(),
        required_for: required_for.to_owned(),
        game_detected: false,
        installed: false,
        install_dir: None,
        checked_path: None,
        hint: format!(
            "{} not detected. Set its install path in Settings -> Games. {hint}",
            game_name
        ),
    }
}

fn check_fo4() -> Result<PrerequisiteStatus> {
    let Some(install) = games::detect_fo4_installed()? else {
        return Ok(missing_game_status(
            "fo4",
            "Fallout 4",
            "F4SE",
            "F4SE script-extender mods and plugins",
            "Install F4SE from https://f4se.silverlock.org/ into the game root.",
        ));
    };
    let root = game_root(Path::new(&install.data_dir), true);
    Ok(check_for_root(
        "fo4",
        "Fallout 4",
        "F4SE",
        "F4SE script-extender mods and plugins",
        &root,
        "f4se_loader.exe",
        None,
    ))
}

fn check_cp2077() -> Result<PrerequisiteStatus> {
    let Some(install) = games::detect_cp2077_installed()? else {
        return Ok(missing_game_status(
            "cp2077",
            "Cyberpunk 2077",
            "REDmod",
            "REDmod mods and REDmod compilation/deployment",
            "Install the free REDmod DLC in Steam (Cyberpunk 2077 -> Manage -> DLC).",
        ));
    };
    let root = game_root(Path::new(&install.data_dir), false);
    Ok(check_for_root(
        "cp2077",
        "Cyberpunk 2077",
        "REDmod",
        "REDmod mods and REDmod compilation/deployment",
        &root,
        "tools/redmod/bin/redMod.exe",
        Some("tools/redmod/metadata.json"),
    ))
}

fn check_starfield() -> Result<PrerequisiteStatus> {
    let Some(install) = games::detect_starfield_installed()? else {
        return Ok(missing_game_status(
            "starfield",
            "Starfield",
            "SFSE",
            "SFSE plugins and script-extender mods",
            "Install SFSE (Nexus Mods Starfield mod 106) into the game root.",
        ));
    };
    let root = game_root(Path::new(&install.data_dir), true);
    Ok(check_for_root(
        "starfield",
        "Starfield",
        "SFSE",
        "SFSE plugins and script-extender mods",
        &root,
        "sfse_loader.exe",
        None,
    ))
}

/// Check F4SE, REDmod and SFSE for the detected (or manually configured) games.
pub fn check_prerequisites() -> Result<Vec<PrerequisiteStatus>> {
    Ok(vec![check_fo4()?, check_cp2077()?, check_starfield()?])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_f4se_redmod_and_sfse_paths_case_insensitively() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::create_dir_all(root.join("Tools/REDmod/Bin")).unwrap();
        std::fs::write(root.join("Tools/REDmod/Metadata.json"), b"{}").unwrap();
        std::fs::write(root.join("Tools/REDmod/Bin/RedMod.EXE"), b"exe").unwrap();
        let fo4 = check_for_root(
            "fo4",
            "Fallout 4",
            "F4SE",
            "mods",
            root,
            "f4se_loader.exe",
            None,
        );
        assert!(!fo4.installed);
        std::fs::write(root.join("F4SE_Loader.EXE"), b"exe").unwrap();
        let fo4 = check_for_root(
            "fo4",
            "Fallout 4",
            "F4SE",
            "mods",
            root,
            "f4se_loader.exe",
            None,
        );
        assert!(fo4.installed);
        let cp = check_for_root(
            "cp2077",
            "Cyberpunk 2077",
            "REDmod",
            "mods",
            root,
            "tools/redmod/bin/redMod.exe",
            Some("tools/redmod/metadata.json"),
        );
        assert!(cp.installed);
        let starfield = check_for_root(
            "starfield",
            "Starfield",
            "SFSE",
            "mods",
            root,
            "sfse_loader.exe",
            None,
        );
        assert!(!starfield.installed);
    }

    #[test]
    fn strips_data_folder_for_bethesda_roots() {
        let root = Path::new("/games/Fallout 4");
        let data = root.join("Data");
        assert_eq!(game_root(&data, true), root);
        assert_eq!(game_root(&data, false), data);
    }

    #[test]
    fn returns_three_statuses_with_required_tools() {
        let statuses = check_prerequisites().unwrap();
        assert_eq!(statuses.len(), 3);
        assert_eq!(statuses[0].tool, "F4SE");
        assert_eq!(statuses[1].tool, "REDmod");
        assert_eq!(statuses[2].tool, "SFSE");
        assert!(
            statuses
                .iter()
                .all(|status| !status.required_for.is_empty())
        );
        assert!(statuses.iter().all(|status| !status.hint.is_empty()));
    }
}
