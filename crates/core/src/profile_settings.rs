use std::path::{Path, PathBuf};

use serde::Serialize;

use crate::error::Result;
use crate::games;
use crate::store::{Profile, Store};

#[derive(Debug, Clone, Serialize)]
pub struct ProfileSettingAction {
    pub name: String,
    pub target: String,
    pub action: String,
    pub bytes: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub backup: Option<String>,
}

#[derive(Debug, Clone, Serialize, Default)]
pub struct ProfileSettingsReport {
    pub profile: String,
    pub game: String,
    pub dry_run: bool,
    pub applied: Vec<ProfileSettingAction>,
    pub warnings: Vec<String>,
}

fn backup_path(target: &Path) -> PathBuf {
    PathBuf::from(format!("{}.modsmith.bak", target.display()))
}

fn atomic_write(path: &Path, bytes: &[u8]) -> Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let tmp = PathBuf::from(format!(
        "{}.tmp-{}",
        path.display(),
        std::process::id()
    ));
    std::fs::write(&tmp, bytes)?;
    if let Err(error) = std::fs::rename(&tmp, path) {
        let _ = std::fs::remove_file(&tmp);
        return Err(error.into());
    }
    Ok(())
}

/// Apply profile-local game settings. For Cyberpunk 2077 the MO2-profile
/// `UserSettings.json` (graphics, controls, HUD, language, keybinds) is written
/// to the game's user config path inside the Proton prefix, with the previous
/// file backed up as `UserSettings.json.modsmith.bak`.
pub fn apply_profile_settings(
    _store: &Store,
    profile: &Profile,
    prefix_dir: Option<&Path>,
    dry_run: bool,
) -> Result<ProfileSettingsReport> {
    let mut report = ProfileSettingsReport {
        profile: profile.name.clone(),
        game: profile.game.clone(),
        dry_run,
        ..Default::default()
    };
    let Some(settings) = profile.settings.as_ref() else {
        return Ok(report);
    };
    let Some(contents) = settings.files.get("UserSettings.json") else {
        return Ok(report);
    };
    if profile.game != "cp2077" {
        report.warnings.push(format!(
            "profile settings file UserSettings.json is only applied for Cyberpunk 2077 (profile game '{}')",
            profile.game
        ));
        return Ok(report);
    }
    let Some(prefix) = prefix_dir else {
        report.warnings.push(
            "UserSettings.json not applied: no Cyberpunk 2077 Proton prefix detected".to_owned(),
        );
        return Ok(report);
    };
    let target = games::cp2077_user_settings_path(prefix);
    let bytes = contents.as_bytes();
    let existing = std::fs::read(&target).ok();
    if existing.as_deref() == Some(bytes) {
        report.applied.push(ProfileSettingAction {
            name: "UserSettings.json".to_owned(),
            target: target.display().to_string(),
            action: "unchanged".to_owned(),
            bytes: bytes.len(),
            backup: None,
        });
        return Ok(report);
    }
    let action = if existing.is_some() { "update" } else { "create" };
    let backup = backup_path(&target);
    let backup_value = if !dry_run && existing.is_some() {
        if !backup.is_file() {
            if let Some(parent) = backup.parent() {
                std::fs::create_dir_all(parent)?;
            }
            std::fs::copy(&target, &backup)?;
        }
        Some(backup.display().to_string())
    } else if existing.is_some() && backup.is_file() {
        Some(backup.display().to_string())
    } else {
        None
    };
    if !dry_run {
        atomic_write(&target, bytes)?;
    }
    report.applied.push(ProfileSettingAction {
        name: "UserSettings.json".to_owned(),
        target: target.display().to_string(),
        action: if dry_run { format!("would_{action}") } else { action.to_owned() },
        bytes: bytes.len(),
        backup: backup_value,
    });
    Ok(report)
}

/// Restore the pre-deploy UserSettings.json backup when a Cyberpunk 2077 profile
/// with profile-local settings is purged.
pub fn restore_profile_settings(
    profile: &Profile,
    prefix_dir: Option<&Path>,
    dry_run: bool,
) -> Result<ProfileSettingsReport> {
    let mut report = ProfileSettingsReport {
        profile: profile.name.clone(),
        game: profile.game.clone(),
        dry_run,
        ..Default::default()
    };
    let Some(settings) = profile.settings.as_ref() else {
        return Ok(report);
    };
    if profile.game != "cp2077" || !settings.files.contains_key("UserSettings.json") {
        return Ok(report);
    }
    let Some(prefix) = prefix_dir else {
        report.warnings.push(
            "UserSettings.json backup not restored: no Cyberpunk 2077 Proton prefix detected"
                .to_owned(),
        );
        return Ok(report);
    };
    let target = games::cp2077_user_settings_path(prefix);
    let backup = backup_path(&target);
    if backup.is_file() {
        if !dry_run {
            atomic_write(&target, &std::fs::read(&backup)?)?;
            let _ = std::fs::remove_file(&backup);
        }
        report.applied.push(ProfileSettingAction {
            name: "UserSettings.json".to_owned(),
            target: target.display().to_string(),
            action: if dry_run { "would_restore".to_owned() } else { "restored".to_owned() },
            bytes: std::fs::metadata(&backup).map(|m| m.len() as usize).unwrap_or(0),
            backup: Some(backup.display().to_string()),
        });
    }
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;
    use crate::store::{Profile, ProfileSettings};

    fn test_profile(prefix_file: &str) -> Profile {
        let mut files = BTreeMap::new();
        files.insert("UserSettings.json".to_owned(), prefix_file.to_owned());
        files.insert("settings.ini".to_owned(), "[General]\nLocalSettings=true\n".to_owned());
        Profile {
            name: "cv".to_owned(),
            game: "cp2077".to_owned(),
            mods: Vec::new(),
            created_at: 0,
            settings: Some(ProfileSettings {
                source_profile: Some("04".to_owned()),
                source: Some("test".to_owned()),
                files,
            }),
        }
    }

    #[test]
    fn applies_and_restores_cp2077_user_settings_with_backup() {
        let dir = tempfile::tempdir().unwrap();
        let prefix = dir.path().join("pfx");
        let target = games::cp2077_user_settings_path(&prefix);
        std::fs::create_dir_all(target.parent().unwrap()).unwrap();
        std::fs::write(&target, "original").unwrap();
        let store = Store::open(dir.path().join("store")).unwrap();
        let profile = test_profile("{\"version\":140,\"data\":[]}\n");

        let dry = apply_profile_settings(&store, &profile, Some(&prefix), true).unwrap();
        assert_eq!(dry.applied[0].action, "would_update");
        assert_eq!(std::fs::read_to_string(&target).unwrap(), "original");

        let applied = apply_profile_settings(&store, &profile, Some(&prefix), false).unwrap();
        assert_eq!(applied.applied[0].action, "update");
        assert_eq!(std::fs::read_to_string(&target).unwrap(), "{\"version\":140,\"data\":[]}\n");
        assert_eq!(std::fs::read_to_string(format!("{}.modsmith.bak", target.display())).unwrap(), "original");

        let again = apply_profile_settings(&store, &profile, Some(&prefix), false).unwrap();
        assert_eq!(again.applied[0].action, "unchanged");

        let restored = restore_profile_settings(&profile, Some(&prefix), false).unwrap();
        assert_eq!(restored.applied[0].action, "restored");
        assert_eq!(std::fs::read_to_string(&target).unwrap(), "original");
        assert!(!PathBuf::from(format!("{}.modsmith.bak", target.display())).exists());
    }

    #[test]
    fn missing_prefix_warns_without_writing() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path().join("store")).unwrap();
        let profile = test_profile("x");
        let report = apply_profile_settings(&store, &profile, None, false).unwrap();
        assert!(report.applied.is_empty());
        assert_eq!(report.warnings.len(), 1);
    }
}
