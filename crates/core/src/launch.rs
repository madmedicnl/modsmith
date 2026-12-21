use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use serde::{Deserialize, Serialize};

use crate::config;
use crate::deploy::{self, DeployOptions, OperationReport};
use crate::error::{Error, Result};
use crate::games;
use crate::plugins::{self, PluginsSyncReport};
use crate::store::Store;

pub const FO4_STEAM_APP_ID: &str = games::FO4_APP_ID;
pub const CP2077_STEAM_APP_ID: &str = games::CP2077_APP_ID;
pub const STARFIELD_STEAM_APP_ID: &str = games::STARFIELD_APP_ID;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct LaunchPlan {
    pub game: String,
    pub app_id: String,
    /// `steam` (Steam CLI with URL fallback) or `custom-shell` (`sh -c`).
    pub mode: String,
    /// True when the game is launched in modded mode (`-modded`).
    pub modded: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub shell_command: Option<String>,
    /// Arguments passed to `steam` when `mode` is `steam`.
    pub steam_args: Vec<String>,
    /// Browser-protocol fallback when the Steam CLI cannot be started.
    pub fallback_url: String,
    pub display: String,
}

#[derive(Debug, Clone)]
pub struct PlayOptions {
    pub game_path: Option<PathBuf>,
    pub prefix_path: Option<PathBuf>,
    pub dry_run: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct PlayReport {
    pub profile: String,
    pub game: String,
    pub dry_run: bool,
    pub deploy: OperationReport,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub plugins_sync: Option<PluginsSyncReport>,
    pub launch: LaunchPlan,
    pub launched: bool,
}

/// Resolve the game install root (for Fallout 4 the parent of `Data`).
pub fn resolve_game_root(game: &str, override_path: Option<&Path>) -> Result<PathBuf> {
    let install = games::detect_game(game, override_path)?.ok_or_else(|| {
        Error::NotFound(format!("game install not found for '{}'", game))
    })?;
    let data_dir = std::fs::canonicalize(&install.data_dir)?;
    let is_data_install = matches!(game, "fo4" | "starfield")
        && data_dir
            .file_name()
            .and_then(|name| name.to_str())
            .is_some_and(|name| name.eq_ignore_ascii_case("data"));
    if is_data_install && let Some(parent) = data_dir.parent() {
        return Ok(parent.to_path_buf());
    }
    Ok(data_dir)
}

/// True when the CP2077 install has the REDmod launcher and `redMod.exe`.
pub fn redmod_tooling_installed(game_root: &Path) -> bool {
    game_root.join("REDprelauncher.exe").is_file()
        && game_root.join("tools/redmod/bin/redMod.exe").is_file()
}

/// Build the launch plan for a game profile. CP2077 gets `-modded` when REDmod
/// tooling is installed or REDmods were deployed; Fallout 4 honours an optional
/// custom shell command from `game_paths.json`.
pub fn build_launch_plan(
    game: &str,
    redmod_active: bool,
    fo4_custom_command: Option<&str>,
) -> Result<LaunchPlan> {
    let (app_id, supports_custom) = match game {
        "fo4" => (FO4_STEAM_APP_ID, true),
        "cp2077" => (CP2077_STEAM_APP_ID, false),
        "starfield" => (STARFIELD_STEAM_APP_ID, false),
        other => return Err(Error::Invalid(format!("cannot launch unsupported game '{other}'"))),
    };
    let modded = game == "cp2077" && redmod_active;
    let mut steam_args = vec!["-applaunch".to_owned(), app_id.to_owned()];
    if modded {
        steam_args.push("-modded".to_owned());
    }
    let fallback_url = if modded {
        format!("steam://run/{app_id}//-modded")
    } else {
        format!("steam://rungameid/{app_id}")
    };
    let custom = supports_custom
        .then(|| fo4_custom_command.map(str::trim).filter(|value| !value.is_empty()))
        .flatten();
    if let Some(command) = custom {
        return Ok(LaunchPlan {
            game: game.to_owned(),
            app_id: app_id.to_owned(),
            mode: "custom-shell".to_owned(),
            modded,
            shell_command: Some(command.to_owned()),
            steam_args,
            fallback_url,
            display: format!("sh -c {command}"),
        });
    }
    let display = format!("steam {}", steam_args.join(" "));
    Ok(LaunchPlan {
        game: game.to_owned(),
        app_id: app_id.to_owned(),
        mode: "steam".to_owned(),
        modded,
        shell_command: None,
        steam_args,
        fallback_url,
        display,
    })
}

fn spawn_launch(plan: &LaunchPlan) -> Result<()> {
    match plan.mode.as_str() {
        "custom-shell" => {
            let command = plan
                .shell_command
                .as_deref()
                .ok_or_else(|| Error::Invalid("custom launch plan has no command".to_owned()))?;
            Command::new("sh")
                .arg("-c")
                .arg(command)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .map_err(|error| Error::Other(format!("custom launch command failed: {error}")))?;
            Ok(())
        }
        "steam" => {
            let mut candidates: Vec<PathBuf> = vec![PathBuf::from("steam")];
            if let Ok(home) = std::env::var("HOME") {
                let script = PathBuf::from(home).join(".local/share/Steam/steam.sh");
                if script.is_file() {
                    candidates.push(script);
                }
            }
            for executable in &candidates {
                if Command::new(executable)
                    .args(&plan.steam_args)
                    .stdin(Stdio::null())
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .spawn()
                    .is_ok()
                {
                    return Ok(());
                }
            }
            let launched = Command::new("xdg-open")
                .arg(&plan.fallback_url)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .is_ok();
            if !launched {
                return Err(Error::Other(
                    "could not launch Steam (tried steam, steam.sh and xdg-open)".to_owned(),
                ));
            }
            Ok(())
        }
        other => Err(Error::Invalid(format!("unknown launch mode '{other}'"))),
    }
}

/// Deploy a profile, synchronize Fallout 4/Starfield plugins, and launch the game.
/// With `dry_run` nothing is written, compiled or started; the planned deploy,
/// plugin sync and launch command are returned.
pub fn play(store: &Store, profile_name: &str, options: PlayOptions) -> Result<PlayReport> {
    let profile = store.load_profile(profile_name)?;
    let deploy_report = if deploy::deployment_is_current(
        store,
        &profile.name,
        options.game_path.as_deref(),
    )? {
        deploy::up_to_date_report(store, &profile, options.dry_run)?
    } else {
        deploy::deploy(
            store,
            profile_name,
            DeployOptions {
                game_path: options.game_path.as_deref(),
                dry_run: options.dry_run,
                force: false,
                yes: false,
            },
        )?
    };
    if let Some(redmod) = &deploy_report.redmod_deploy
        && !redmod.success
    {
        return Err(Error::Other(format!(
            "REDmod deploy failed: {}",
            redmod.warnings.join("; ")
        )));
    }
    let plugins_sync = if matches!(profile.game.as_str(), "fo4" | "starfield") {
        Some(plugins::sync_plugins(
            store,
            profile_name,
            options.game_path.as_deref(),
            options.prefix_path.as_deref(),
            options.dry_run,
        )?)
    } else {
        None
    };
    let game_root = resolve_game_root(&profile.game, options.game_path.as_deref())?;
    let redmod_active = profile.game == "cp2077"
        && (redmod_tooling_installed(&game_root)
            || deploy_report.redmod_deploy.is_some()
            || deploy_report
                .generated_files
                .iter()
                .any(|file| file.target.eq_ignore_ascii_case("V2077/modlist.txt")));
    let game_paths = config::load_game_paths();
    let launch = build_launch_plan(
        &profile.game,
        redmod_active,
        game_paths.fo4_launch_command.as_deref(),
    )?;
    let mut launched = false;
    if !options.dry_run {
        spawn_launch(&launch)?;
        launched = true;
    }
    Ok(PlayReport {
        profile: profile.name,
        game: profile.game,
        dry_run: options.dry_run,
        deploy: deploy_report,
        plugins_sync,
        launch,
        launched,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cp2077_plan_enables_modded_mode_when_redmod_is_active() {
        let plan = build_launch_plan("cp2077", true, None).unwrap();
        assert_eq!(plan.mode, "steam");
        assert!(plan.modded);
        assert_eq!(
            plan.steam_args,
            vec!["-applaunch", "1091500", "-modded"]
        );
        assert_eq!(plan.fallback_url, "steam://run/1091500//-modded");
        assert!(plan.display.contains("-modded"));

        let plain = build_launch_plan("cp2077", false, None).unwrap();
        assert!(!plain.modded);
        assert_eq!(plain.steam_args, vec!["-applaunch", "1091500"]);
        assert_eq!(plain.fallback_url, "steam://rungameid/1091500");
    }

    #[test]
    fn fo4_plan_uses_custom_command_or_steam() {
        let custom = build_launch_plan("fo4", false, Some("  ./f4se-launch.sh --safe  ")).unwrap();
        assert_eq!(custom.mode, "custom-shell");
        assert_eq!(custom.shell_command.as_deref(), Some("./f4se-launch.sh --safe"));
        assert_eq!(custom.display, "sh -c ./f4se-launch.sh --safe");
        assert_eq!(custom.steam_args, vec!["-applaunch", "377160"]);

        let blank = build_launch_plan("fo4", false, Some("   ")).unwrap();
        assert_eq!(blank.mode, "steam");
        assert_eq!(blank.display, "steam -applaunch 377160");
        let starfield = build_launch_plan("starfield", false, None).unwrap();
        assert_eq!(starfield.mode, "steam");
        assert_eq!(starfield.display, "steam -applaunch 1716740");
        assert_eq!(starfield.fallback_url, "steam://rungameid/1716740");
    }
}
