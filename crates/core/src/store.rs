use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use walkdir::WalkDir;

use crate::archive;
use crate::config;
use crate::error::{Error, Result};
use crate::fomod::{self, FomodApplied};
use crate::hash::{ensure_regular_file, sha256_bytes, sha256_file};

pub const KNOWN_GAMES: [&str; 3] = ["fo4", "cp2077", "starfield"];

/// Canonical game id used in store metadata/profiles.
pub fn canonical_game(raw: &str) -> Option<&'static str> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "fo4" | "fallout4" | "fallout 4" => Some("fo4"),
        "cp2077" | "cyberpunk2077" | "cyberpunk 2077" | "cyberpunk" => Some("cp2077"),
        "starfield" | "sf" => Some("starfield"),
        _ => None,
    }
}

/// Legacy-only heuristic for backfilling old mod records that predate the
/// explicit `game` field and were never enabled in a profile or Nexus-linked.
fn infer_legacy_mod_game(record: &ModRecord) -> Option<&'static str> {
    let mut cp = false;
    let mut fo4 = record.deploy_root.as_deref() == Some("game");
    for file in &record.files {
        let path = file.path.replace('\\', "/").to_ascii_lowercase();
        let first = path.split('/').next().unwrap_or("");
        if matches!(first, "archive" | "bin" | "r6" | "red4ext" | "redmod" | "mods" | "engine" | "tools")
            || path.ends_with(".archive")
            || path.ends_with(".redmod")
            || path.contains("/pc/mod/")
        {
            cp = true;
        }
        if matches!(
            first,
            "data" | "meshes" | "textures" | "scripts" | "interface" | "sound" | "materials" | "f4se" | "vis" | "strings"
        ) || path.ends_with(".esp")
            || path.ends_with(".esm")
            || path.ends_with(".esl")
            || path.ends_with(".ba2")
            || path.ends_with(".nif")
            || path.ends_with(".dds")
            || path.ends_with(".psc")
            || path.ends_with(".pex")
            || path.ends_with(".dll")
            || path.ends_with(".exe")
            || path.ends_with(".fuz")
            || path.ends_with(".xwm")
            || path.ends_with(".lip")
            || path.ends_with(".hkx")
        {
            fo4 = true;
        }
    }
    if cp {
        Some("cp2077")
    } else if fo4 {
        Some("fo4")
    } else {
        None
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ModFile {
    /// Target path relative to the file's deploy root (game data directory by default).
    pub path: String,
    /// Physical path inside the store mod's `root` directory when it differs from
    /// `path` (mixed-layout archives such as F4SE with `Data/` plus loader files).
    #[serde(default)]
    pub source_path: Option<String>,
    /// Per-file deploy root override: `data` or `game`.
    #[serde(default)]
    pub root: Option<String>,
    pub sha256: String,
    pub size: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct NexusRef {
    pub game: String,
    pub mod_id: u64,
    pub file_id: u64,
    #[serde(default)]
    pub file_name: Option<String>,
    #[serde(default)]
    pub collection: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ModRecord {
    pub id: String,
    pub name: String,
    pub source: String,
    pub archive_sha256: String,
    pub archive_size: u64,
    pub added_at: u64,
    pub files: Vec<ModFile>,
    #[serde(default)]
    pub nexus: Option<NexusRef>,
    #[serde(default)]
    pub fomod: Option<FomodApplied>,
    /// Load-order category (one of [`crate::loadorder::DEFAULT_CATEGORIES`]).
    #[serde(default)]
    pub category: Option<String>,
    /// Deploy root: `None`/`"data"` = game data directory, `"game"` = install root.
    #[serde(default)]
    pub deploy_root: Option<String>,
    /// Game this mod belongs to: `"fo4"`, `"cp2077"` or `"starfield"`.
    #[serde(default)]
    pub game: Option<String>,
    /// Original category label from Nexus/collection metadata, if known.
    #[serde(default)]
    pub nexus_category: Option<String>,
    /// Data-relative root chosen inside the source archive (`""` = archive root).
    #[serde(default)]
    pub data_root: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ArchiveDataRoot {
    /// Folder path inside the archive using `/` (`""` = archive root).
    pub path: String,
    pub files: usize,
    pub score: usize,
    pub indicators: Vec<String>,
    pub recommended: bool,
    pub has_fomod: bool,
    pub mixed_data_root: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ArchiveLayoutReport {
    pub archive: String,
    pub archive_kind: String,
    /// Relative folder of the automatically selected Data root (`""` = root).
    pub auto_root: String,
    /// True when there are unrelated candidate roots; the GUI asks the user.
    pub needs_choice: bool,
    pub candidates: Vec<ArchiveDataRoot>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AddOutcome {
    pub created: bool,
    pub archive_kind: String,
    pub record: ModRecord,
}

/// Profile-local files captured from a Wabbajack/MO2 profile (for example
/// `UserSettings.json`, `initweaks.ini` and `settings.ini`). Preserved verbatim
/// so collection settings can be applied when the profile is deployed/played.
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct ProfileSettings {
    #[serde(default)]
    pub source_profile: Option<String>,
    #[serde(default)]
    pub source: Option<String>,
    #[serde(default)]
    pub files: BTreeMap<String, String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Profile {
    pub name: String,
    pub game: String,
    pub mods: Vec<String>,
    pub created_at: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub settings: Option<ProfileSettings>,
}

pub struct Store {
    root: PathBuf,
    honor_downloads_preference: bool,
}

pub fn write_json_atomic<T: Serialize>(path: &Path, value: &T) -> Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let data = serde_json::to_vec_pretty(value)?;
    let tmp = path.with_extension(format!(
        "tmp-{}-{}",
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0)
    ));
    std::fs::write(&tmp, &data)?;
    std::fs::rename(&tmp, path)?;
    Ok(())
}

pub fn read_json<T: for<'de> Deserialize<'de>>(path: &Path) -> Result<T> {
    let data = std::fs::read(path).map_err(|_| Error::NotFound(path.display().to_string()))?;
    let value = serde_json::from_slice(&data)
        .map_err(|e| Error::Other(format!("corrupt state file {}: {e}", path.display())))?;
    Ok(value)
}

impl Store {
    pub fn open(root: impl Into<PathBuf>) -> Result<Self> {
        let store = Store {
            root: root.into(),
            honor_downloads_preference: false,
        };
        store.initialize()?;
        Ok(store)
    }

    fn initialize(&self) -> Result<()> {
        for dir in [
            self.mods_dir(),
            self.profiles_dir(),
            self.deploy_dir(),
            self.backups_dir(),
            self.collections_dir(),
            self.plugins_dir(),
            self.tmp_dir(),
        ] {
            std::fs::create_dir_all(dir)?;
        }
        std::fs::create_dir_all(self.default_downloads_dir())?;
        let _ = self.backfill_mod_games();
        let _ = self.backfill_nexus_categories();
        Ok(())
    }

    fn backfill_mod_games(&self) -> Result<()> {
        let marker = self.root.join("state").join("mod_games_v1");
        if marker.is_file() {
            return Ok(());
        }
        let mut mods: BTreeMap<String, ModRecord> = self
            .list_mods()?
            .into_iter()
            .map(|record| (record.id.clone(), record))
            .collect();
        for profile in self.list_profiles()? {
            let game = canonical_game(&profile.game).unwrap_or(profile.game.as_str());
            for mod_id in &profile.mods {
                if let Some(record) = mods.get_mut(mod_id)
                    && record.game.is_none()
                {
                    record.game = Some(game.to_owned());
                }
            }
        }
        for record in mods.values_mut() {
            if record.game.is_none()
                && let Some(nexus) = &record.nexus
                && let Some(game) = canonical_game(&nexus.game)
            {
                record.game = Some(game.to_owned());
            }
            if record.game.is_none()
                && let Some(game) = infer_legacy_mod_game(record)
            {
                record.game = Some(game.to_owned());
            }
            if record.game.as_deref().and_then(canonical_game).is_some()
                && let Some(canonical) = record.game.as_deref().and_then(canonical_game)
                && record.game.as_deref() != Some(canonical)
            {
                record.game = Some(canonical.to_owned());
            }
        }
        for record in mods.values() {
            write_json_atomic(&self.mod_meta_path(&record.id), record)?;
        }
        write_json_atomic(&marker, &serde_json::json!({"version": 1}))?;
        Ok(())
    }

    /// Change the display title of a mod in the store. Only metadata changes;
    /// record IDs, files, profiles, categories and deploy manifests stay valid.
    pub fn rename_mod(&self, mod_id: &str, name: &str) -> Result<ModRecord> {
        validate_mod_id(mod_id)?;
        let trimmed = name.trim();
        if trimmed.is_empty() {
            return Err(Error::Invalid("mod title is empty".to_owned()));
        }
        if trimmed.chars().count() > 120 {
            return Err(Error::Invalid(
                "mod title is too long (max 120 characters)".to_owned(),
            ));
        }
        if trimmed.chars().any(char::is_control) {
            return Err(Error::Invalid(
                "mod title contains control characters".to_owned(),
            ));
        }
        let mut record = self.load_mod(mod_id)?;
        if record.name != trimmed {
            record.name = trimmed.to_owned();
            write_json_atomic(&self.mod_meta_path(mod_id), &record)?;
        }
        Ok(record)
    }

    /// Delete a mod's content and metadata from the store. Callers are
    /// responsible for checking that no profile/deploy manifest references it.
    pub fn remove_mod(&self, mod_id: &str) -> Result<ModRecord> {
        validate_mod_id(mod_id)?;
        let record = self.load_mod(mod_id)?;
        // MenuMaker: a removed mod must never leave orphan items in custom
        // menus. Prune its menu entries before deleting the mod files.
        crate::menus::prune_removed_mod(self, mod_id)?;
        let dir = self.mods_dir().join(mod_id);
        if dir.is_dir() {
            std::fs::remove_dir_all(&dir)?;
        }
        Ok(record)
    }

    /// Delete a profile JSON file. Callers are responsible for checking that it
    /// is not deployed and has no active mods (or accepting that consequence).
    pub fn remove_profile(&self, name: &str) -> Result<Profile> {
        validate_profile_name(name)?;
        let profile = self.load_profile(name)?;
        let path = self.profile_path(name);
        match std::fs::remove_file(&path) {
            Ok(()) => Ok(profile),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                Err(Error::NotFound(format!("profile '{name}'")))
            }
            Err(error) => Err(Error::Io(error)),
        }
    }

    /// Explicitly assign a mod to a game (`fo4`, `cp2077`, `starfield`).
    pub fn set_mod_game(&self, mod_id: &str, game: &str) -> Result<ModRecord> {
        let canonical = canonical_game(game)
            .ok_or_else(|| Error::Invalid(format!("unknown game '{game}'")))?;
        let mut record = self.load_mod(mod_id)?;
        record.game = Some(canonical.to_owned());
        write_json_atomic(&self.mod_meta_path(mod_id), &record)?;
        Ok(record)
    }

    pub fn open_default() -> Result<Self> {
        let root = config::data_dir()
            .ok_or_else(|| Error::Invalid("cannot determine data directory".to_owned()))?;
        let store = Store {
            root,
            honor_downloads_preference: true,
        };
        store.initialize()?;
        Ok(store)
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn mods_dir(&self) -> PathBuf {
        self.root.join("mods")
    }

    pub fn profiles_dir(&self) -> PathBuf {
        self.root.join("profiles")
    }

    pub fn deploy_dir(&self) -> PathBuf {
        self.root.join("state").join("deploy")
    }

    pub fn backups_dir(&self) -> PathBuf {
        self.root.join("backups")
    }

    fn default_downloads_dir(&self) -> PathBuf {
        self.root.join("downloads")
    }

    /// Effective downloads directory: the user-configured preference for the
    /// default store when set, otherwise the default `<data>/downloads`.
    /// Explicit stores opened with `Store::open(root)` stay isolated at `root/downloads`.
    pub fn downloads_dir(&self) -> PathBuf {
        if self.honor_downloads_preference {
            crate::config::load_game_paths()
                .configured_downloads_dir()
                .unwrap_or_else(|| self.default_downloads_dir())
        } else {
            self.default_downloads_dir()
        }
    }

    /// Resolve the downloads directory for writing, refusing a missing external
    /// preference instead of creating folders on an unmounted drive.
    pub fn ensure_downloads_dir(&self) -> Result<PathBuf> {
        let dir = self.downloads_dir();
        if !dir.is_dir() {
            return Err(Error::Invalid(format!(
                "downloads directory is not available: {}",
                dir.display()
            )));
        }
        Ok(dir)
    }

    pub fn collections_dir(&self) -> PathBuf {
        self.root.join("state").join("collections")
    }

    pub fn plugins_dir(&self) -> PathBuf {
        self.root.join("state").join("plugins")
    }

    pub fn tmp_dir(&self) -> PathBuf {
        self.root.join("tmp")
    }

    pub fn mod_root(&self, id: &str) -> PathBuf {
        self.mods_dir().join(id).join("root")
    }

    pub fn mod_content_path(&self, id: &str, relative: &str) -> PathBuf {
        self.mod_root(id).join(relative)
    }

    fn mod_meta_path(&self, id: &str) -> PathBuf {
        self.mods_dir().join(id).join("meta.json")
    }

    pub fn load_mod(&self, id: &str) -> Result<ModRecord> {
        validate_mod_id(id)?;
        read_json(&self.mod_meta_path(id))
    }

    pub fn list_mods(&self) -> Result<Vec<ModRecord>> {
        let mut mods: Vec<ModRecord> = Vec::new();
        for entry in std::fs::read_dir(self.mods_dir())? {
            let entry = entry?;
            if !entry.file_type()?.is_dir() {
                continue;
            }
            let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
                continue;
            };
            if validate_mod_id(&name).is_err() {
                continue;
            }
            let meta = entry.path().join("meta.json");
            if meta.is_file() {
                mods.push(read_json(&meta)?);
            }
        }
        mods.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()).then(a.id.cmp(&b.id)));
        Ok(mods)
    }

    /// Import an archive into the content-addressed store. Idempotent: the same
    /// archive yields the same mod id and is not re-extracted.
    /// Record the Nexus category label and derive the deploy-order category
    /// when the mod does not have an explicit category yet.
    pub fn set_nexus_category(&self, mod_id: &str, category: &str) -> Result<ModRecord> {
        let mut record = self.load_mod(mod_id)?;
        let trimmed = category.trim();
        if trimmed.is_empty() {
            return Ok(record);
        }
        record.nexus_category = Some(trimmed.to_owned());
        let game = record
            .game
            .as_deref()
            .and_then(canonical_game)
            .or_else(|| {
                record
                    .nexus
                    .as_ref()
                    .and_then(|nexus| canonical_game(&nexus.game))
            });
        if game == Some("cp2077") {
            // Cyberpunk 2077 uses Nexus Mods category labels as-is; they are
            // descriptive and must not reorder the profile.
            record.category = Some(trimmed.to_owned());
        } else if record.category.is_none() {
            record.category = Some(
                crate::loadorder::category_from_nexus(trimmed)
                    .unwrap_or(crate::loadorder::UNCATEGORIZED)
                    .to_owned(),
            );
        }
        write_json_atomic(&self.mod_meta_path(mod_id), &record)?;
        Ok(record)
    }

    fn backfill_nexus_categories(&self) -> Result<()> {
        let marker = self.root.join("state").join("mod_categories_v3");
        if marker.is_file() {
            return Ok(());
        }
        let mut mods = self.list_mods()?;
        let mut by_nexus: std::collections::HashMap<(u64, Option<String>), usize> = std::collections::HashMap::new();
        let mut by_name: std::collections::HashMap<String, usize> = std::collections::HashMap::new();
        for (index, record) in mods.iter().enumerate() {
            if let Some(nexus) = &record.nexus {
                by_nexus.insert((nexus.mod_id, nexus.collection.clone()), index);
                by_nexus.insert((nexus.mod_id, None), index);
            }
            by_name.insert(record.name.to_ascii_lowercase(), index);
        }
        if let Ok(entries) = std::fs::read_dir(self.collections_dir()) {
            for entry in entries.flatten() {
                let path = entry.path();
                if path.extension().and_then(|e| e.to_str()) != Some("json") {
                    continue;
                }
                let Ok(text) = std::fs::read_to_string(&path) else {
                    continue;
                };
                let Ok(value) = serde_json::from_str::<serde_json::Value>(&text) else {
                    continue;
                };
                let Some(items) = value
                    .get("manifest")
                    .and_then(|manifest| manifest.get("mods"))
                    .and_then(|mods| mods.as_array())
                else {
                    continue;
                };
                for item in items {
                    let Some(category) = item
                        .get("details")
                        .and_then(|details| details.get("category"))
                        .and_then(|value| value.as_str())
                        .map(str::trim)
                        .filter(|category| !category.is_empty())
                    else {
                        continue;
                    };
                    let mod_id = item
                        .get("source")
                        .and_then(|source| source.get("modId"))
                        .and_then(|value| value.as_u64());
                    let name = item.get("name").and_then(|value| value.as_str());
                    let found = mod_id
                        .and_then(|id| by_nexus.get(&(id, None)).copied())
                        .or_else(|| name.and_then(|name| by_name.get(&name.to_ascii_lowercase()).copied()));
                    let Some(index) = found else {
                        continue;
                    };
                    let record = &mut mods[index];
                    let had_nexus_category = record.nexus_category.is_some();
                    let game = record
                        .game
                        .as_deref()
                        .and_then(canonical_game)
                        .or_else(|| {
                            record
                                .nexus
                                .as_ref()
                                .and_then(|nexus| canonical_game(&nexus.game))
                        });
                    if game == Some("cp2077") {
                        record.nexus_category = Some(category.to_owned());
                        record.category = Some(category.to_owned());
                        continue;
                    }
                    if record.nexus_category.is_none() {
                        record.nexus_category = Some(category.to_owned());
                    }
                    if (record.category.is_none() || had_nexus_category)
                        && let Some(mapped) = crate::loadorder::category_from_nexus(category)
                    {
                        record.category = Some(mapped.to_owned());
                    } else if had_nexus_category && crate::loadorder::category_from_nexus(category).is_none() {
                        record.category = Some(crate::loadorder::UNCATEGORIZED.to_owned());
                    }
                }
            }
        }
        for record in &mods {
            write_json_atomic(&self.mod_meta_path(&record.id), record)?;
        }
        write_json_atomic(&marker, &serde_json::json!({"version": 1}))?;
        Ok(())
    }

    pub fn add_archive(&self, archive_path: &Path, name: Option<&str>) -> Result<AddOutcome> {
        self.add_archive_with_source(archive_path, name, None)
    }

    pub fn add_archive_with_source(
        &self,
        archive_path: &Path,
        name: Option<&str>,
        nexus: Option<NexusRef>,
    ) -> Result<AddOutcome> {
        self.add_archive_full(archive_path, name, nexus, None)
    }

    /// Import an archive, optionally applying FOMOD choices. FOMOD problems never
    /// abort the import: they fall back to default options and are recorded in
    /// `record.fomod` so the caller can report them.
    pub fn add_archive_full(
        &self,
        archive_path: &Path,
        name: Option<&str>,
        nexus: Option<NexusRef>,
        fomod_choices: Option<&serde_json::Value>,
    ) -> Result<AddOutcome> {
        self.add_archive_full_opts(archive_path, name, nexus, fomod_choices, true)
    }

    /// Import an archive while choosing a specific Data root inside it (e.g.
    /// `MyMod/Data` or `""` for the archive root). The path is validated against
    /// traversal and normalized in the same way as automatic imports.
    pub fn add_archive_with_data_root(
        &self,
        archive_path: &Path,
        name: Option<&str>,
        nexus: Option<NexusRef>,
        fomod_choices: Option<&serde_json::Value>,
        data_root: Option<&str>,
    ) -> Result<AddOutcome> {
        if let Some(raw) = data_root {
            let trimmed = raw.trim();
            if !trimmed.is_empty()
                && trimmed != "."
                && archive::safe_relative_path(trimmed).is_none()
            {
                return Err(Error::Invalid(format!("invalid data root '{raw}'")));
            }
        }
        self.add_archive_full_opts_inner(archive_path, name, nexus, fomod_choices, true, data_root)
    }

    /// Like [`add_archive_full`], with `normalize_layout` controlling whether a
    /// wrapper folder / `Data/` prefix is stripped. Collection bundle payloads
    /// are already laid out and use `false`.
    pub fn add_archive_full_opts(
        &self,
        archive_path: &Path,
        name: Option<&str>,
        nexus: Option<NexusRef>,
        fomod_choices: Option<&serde_json::Value>,
        normalize_layout: bool,
    ) -> Result<AddOutcome> {
        self.add_archive_full_opts_inner(
            archive_path,
            name,
            nexus,
            fomod_choices,
            normalize_layout,
            None,
        )
    }

    fn add_archive_full_opts_inner(
        &self,
        archive_path: &Path,
        name: Option<&str>,
        nexus: Option<NexusRef>,
        fomod_choices: Option<&serde_json::Value>,
        normalize_layout: bool,
        data_root: Option<&str>,
    ) -> Result<AddOutcome> {
        let archive_path = if archive_path.is_absolute() {
            archive_path.to_path_buf()
        } else {
            std::env::current_dir()?.join(archive_path)
        };
        ensure_regular_file(&archive_path)?;
        let archive_sha256 = sha256_file(&archive_path)?;
        let archive_size = std::fs::metadata(&archive_path)?.len();
        let id = archive_sha256[..16].to_owned();
        let kind = archive::detect_kind(&archive_path)?;

        if self.mod_meta_path(&id).is_file() {
            let record = self.load_mod(&id)?;
            return Ok(AddOutcome {
                created: false,
                archive_kind: kind.as_str().to_owned(),
                record,
            });
        }

        let mut choice_reasons: Vec<String> = Vec::new();
        let parsed_choices: Option<fomod::ChoiceMap> = match fomod_choices {
            Some(value) => match fomod::parse_choices_value(value) {
                Ok(map) => Some(map),
                Err(error) => {
                    choice_reasons.push(format!(
                        "supplied FOMOD choices could not be read ({error}); used defaults"
                    ));
                    None
                }
            },
            None => None,
        };

        let temp = self
            .tmp_dir()
            .join(format!("mod-{id}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&temp);
        let extracted = temp.join("content");
        let result = (|| -> Result<ModRecord> {
            archive::extract(&archive_path, &extracted)?;
            let base_root = match data_root {
                Some(raw) => {
                    let trimmed = raw.trim();
                    let relative = if trimmed.is_empty() || trimmed == "." {
                        PathBuf::new()
                    } else {
                        archive::safe_relative_path(trimmed).ok_or_else(|| {
                            Error::Invalid(format!("invalid data root '{raw}'"))
                        })?
                    };
                    let selected = if relative.as_os_str().is_empty() {
                        extracted.clone()
                    } else {
                        extracted.join(&relative)
                    };
                    if !selected.is_dir() {
                        return Err(Error::NotFound(format!(
                            "data root '{raw}' not found in archive: {}",
                            archive_path.display()
                        )));
                    }
                    selected
                }
                None => extracted.clone(),
            };
            let content_root = if normalize_layout {
                choose_auto_content_root(&base_root, data_root.is_some())
            } else {
                base_root
            };
            let chosen_data_root = relative_path_from_root(&extracted, &content_root);
            let default_name = archive_path
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("mod")
                .to_owned();
            let final_dir = self.mods_dir().join(&id);
            if final_dir.exists() {
                std::fs::remove_dir_all(&final_dir)?;
            }
            std::fs::create_dir_all(&final_dir)?;
            let final_root = final_dir.join("root");

            let mut fomod_applied: Option<FomodApplied> = None;
            let mut files_from_mixed: Option<Vec<ModFile>> = None;
            if let Some((config_path, data_root)) = fomod::find_config(&content_root) {
                let rel_config = config_path
                    .strip_prefix(&content_root)
                    .map(|p| p.to_string_lossy().replace('\\', "/"))
                    .unwrap_or_else(|_| "fomod/ModuleConfig.xml".to_owned());
                let rel_data = data_root
                    .strip_prefix(&content_root)
                    .map(|p| p.to_path_buf())
                    .unwrap_or_else(|_| PathBuf::new());
                let parsed_xml = fomod::read_xml_file(&config_path)
                    .and_then(|xml| fomod::parse_config(&xml));
                match parsed_xml {
                    Ok(config) => {
                        let raw_root = final_dir.join("raw");
                        move_dir(&content_root, &raw_root)?;
                        let raw_data_root = raw_root.join(&rel_data);
                        let resolved = fomod::resolve_selection(&config, parsed_choices.as_ref());
                        let mut reasons = choice_reasons.clone();
                        reasons.extend(resolved.reasons.clone());
                        let auto_selected = resolved.auto_selected || !choice_reasons.is_empty();
                        fomod::build_root(&raw_data_root, &final_root, &config, &resolved.selected)?;
                        fomod_applied = Some(FomodApplied {
                            module_name: config.module_name.clone(),
                            config_path: rel_config,
                            selected: resolved.selected,
                            auto_selected,
                            reason: (!reasons.is_empty()).then(|| reasons.join("; ")),
                            config: Some(config),
                        });
                    }
                    Err(error) => {
                        // Unparseable config: keep the raw tree for diagnostics, install the
                        // data tree without the fomod metadata folder, and flag it.
                        let raw_root = final_dir.join("raw");
                        move_dir(&content_root, &raw_root)?;
                        let raw_data_root = raw_root.join(&rel_data);
                        let fomod_dir_rel = config_path
                            .strip_prefix(&data_root)
                            .ok()
                            .and_then(|p| p.parent())
                            .map(|p| p.to_path_buf())
                            .unwrap_or_default();
                        fomod::copy_data_root_without_fomod(
                            &raw_data_root,
                            &final_root,
                            &fomod_dir_rel.to_string_lossy(),
                        )?;
                        fomod_applied = Some(FomodApplied {
                            module_name: "(unparsed)".to_owned(),
                            config_path: rel_config,
                            selected: Vec::new(),
                            auto_selected: true,
                            reason: Some(format!(
                                "FOMOD config could not be parsed ({error}); installed all data files with default content, fomod folder excluded"
                            )),
                            config: None,
                        });
                    }
                }
            } else if normalize_layout && has_mixed_data_root(&content_root) {
                move_dir(&content_root, &final_root)?;
                files_from_mixed = Some(collect_mixed_files(&final_root)?);
            } else {
                move_dir(&content_root, &final_root)?;
            }

            let files = match files_from_mixed {
                Some(files) => files,
                None => {
                    let mut files = collect_files(&final_root)?;
                    if normalize_layout {
                        apply_root_heuristics(&mut files);
                    }
                    files
                }
            };
            if files.is_empty() {
                return Err(Error::Invalid(format!(
                    "archive contains no files: {}",
                    archive_path.display()
                )));
            }
            let record = ModRecord {
                id: id.clone(),
                name: name
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .unwrap_or(&default_name)
                    .to_owned(),
                source: archive_path.display().to_string(),
                archive_sha256: archive_sha256.clone(),
                archive_size,
                added_at: config::now_unix(),
                files,
                nexus: nexus.clone(),
                fomod: fomod_applied,
                category: None,
                deploy_root: None,
                game: nexus
                    .as_ref()
                    .and_then(|nexus| canonical_game(&nexus.game))
                    .map(str::to_owned),
                nexus_category: None,
                data_root: Some(chosen_data_root),
            };
            // Metadata is written last so a partially imported mod is never listed.
            write_json_atomic(&self.mod_meta_path(&id), &record)?;
            Ok(record)
        })();
        let _ = std::fs::remove_dir_all(&temp);
        let record = result?;
        Ok(AddOutcome {
            created: true,
            archive_kind: kind.as_str().to_owned(),
            record,
        })
    }

    /// Finalize a mod whose files were written directly into its store root
    /// (for importers that assemble a mod from several sources, such as
    /// Wabbajack directives). Metadata is written last so a partial import
    /// never appears in the mod list.
    #[allow(clippy::too_many_arguments)]
    pub fn register_prepared_mod(
        &self,
        id: &str,
        name: &str,
        game: &str,
        source: String,
        archive_sha256: String,
        archive_size: u64,
        nexus: Option<NexusRef>,
        data_root: Option<String>,
        category: Option<String>,
        nexus_category: Option<String>,
    ) -> Result<ModRecord> {
        validate_mod_id(id)?;
        let root = self.mod_root(id);
        if !root.is_dir() {
            return Err(Error::NotFound(format!(
                "prepared mod root not found: {}",
                root.display()
            )));
        }
        let files = collect_files(&root)?;
        if files.is_empty() {
            return Err(Error::Invalid(format!(
                "prepared mod '{name}' has no files"
            )));
        }
        let record = ModRecord {
            id: id.to_owned(),
            name: name.to_owned(),
            source,
            archive_sha256,
            archive_size,
            added_at: config::now_unix(),
            files,
            nexus,
            fomod: None,
            category,
            deploy_root: None,
            game: Some(game.to_owned()),
            nexus_category,
            data_root,
        };
        write_json_atomic(&self.mod_meta_path(id), &record)?;
        Ok(record)
    }

    /// Assign a load-order category to a mod. Built-in categories are
    /// canonicalized; custom categories must have been added with
    /// [`Store::add_custom_category`] first.
    pub fn set_category(&self, mod_id: &str, category: Option<&str>) -> Result<ModRecord> {
        let mut record = self.load_mod(mod_id)?;
        match category {
            None => record.category = None,
            Some(input) => {
                let trimmed = input.trim();
                let resolved = if let Some(canonical) =
                    crate::loadorder::canonical_category(trimmed)
                {
                    canonical.to_owned()
                } else {
                    self.list_custom_categories()?
                        .into_iter()
                        .find(|custom| custom.eq_ignore_ascii_case(trimmed))
                        .ok_or_else(|| {
                            Error::Invalid(format!(
                                "unknown category '{input}' (use a built-in category or add one first with `modsmith mods add-category <name>`)"
                            ))
                        })?
                };
                record.category = Some(resolved);
            }
        }
        write_json_atomic(&self.mod_meta_path(mod_id), &record)?;
        Ok(record)
    }

    fn custom_categories_path(&self) -> PathBuf {
        self.root.join("state").join("mod_categories_custom.json")
    }

    /// List user-created load-order categories, in insertion order.
    pub fn list_custom_categories(&self) -> Result<Vec<String>> {
        let path = self.custom_categories_path();
        match read_json::<serde_json::Value>(&path) {
            Ok(value) => Ok(value
                .get("categories")
                .and_then(|categories| categories.as_array())
                .map(|items| {
                    items
                        .iter()
                        .filter_map(|item| item.as_str().map(str::to_owned))
                        .collect()
                })
                .unwrap_or_default()),
            Err(Error::NotFound(_)) => Ok(Vec::new()),
            Err(error) => Err(error),
        }
    }

    /// Add a custom load-order category and return the updated list.
    /// Re-adding an existing custom category (case-insensitively) is a no-op.
    pub fn add_custom_category(&self, name: &str) -> Result<Vec<String>> {
        let trimmed = name.trim();
        if trimmed.is_empty() {
            return Err(Error::Invalid("category name is empty".to_owned()));
        }
        if trimmed.chars().count() > 48 {
            return Err(Error::Invalid(
                "category name is too long (max 48 characters)".to_owned(),
            ));
        }
        if trimmed.chars().any(|ch| ch.is_control()) {
            return Err(Error::Invalid(
                "category name contains control characters".to_owned(),
            ));
        }
        if trimmed.eq_ignore_ascii_case(crate::loadorder::UNCATEGORIZED)
            || crate::loadorder::canonical_category(trimmed).is_some()
            || crate::loadorder::category_from_alias(trimmed).is_some()
            || crate::loadorder::category_from_nexus(trimmed).is_some()
        {
            return Err(Error::Invalid(format!(
                "category '{trimmed}' conflicts with a built-in category"
            )));
        }
        let mut categories = self.list_custom_categories()?;
        if categories
            .iter()
            .any(|category| category.eq_ignore_ascii_case(trimmed))
        {
            return Ok(categories);
        }
        categories.push(trimmed.to_owned());
        write_json_atomic(
            &self.custom_categories_path(),
            &serde_json::json!({ "version": 1, "categories": categories }),
        )?;
        Ok(categories)
    }

    /// Set where a mod deploys: `None`/`"data"` = game data directory,
    /// `"game"` = game install root (e.g. FO4 preloader DLL/XML next to the exe).
    pub fn set_deploy_root(&self, mod_id: &str, root: Option<&str>) -> Result<ModRecord> {
        let mut record = self.load_mod(mod_id)?;
        record.deploy_root = match root {
            None => None,
            Some(value) if value.eq_ignore_ascii_case("data") => None,
            Some(value) if value.eq_ignore_ascii_case("game") => Some("game".to_owned()),
            Some(other) => {
                return Err(Error::Invalid(format!(
                    "unknown deploy root '{other}' (use data or game)"
                )));
            }
        };
        write_json_atomic(&self.mod_meta_path(mod_id), &record)?;
        Ok(record)
    }

    /// Re-run FOMOD selection for an already imported FOMOD mod and rebuild its
    /// deployed file tree. Without choices, default options are applied.
    /// Completely re-extract an archive over an existing store mod while
    /// keeping its mod ID, display name, profile memberships, category and
    /// deploy root. Used for Nexus updates and full reinstalls. On failure the
    /// previous store directory is restored. The caller must deploy afterwards
    /// to update game files.
    pub fn replace_mod_from_archive(
        &self,
        mod_id: &str,
        archive_path: &Path,
        nexus: Option<NexusRef>,
        fomod_choices: Option<&serde_json::Value>,
    ) -> Result<ModRecord> {
        validate_mod_id(mod_id)?;
        let existing = self.load_mod(mod_id)?;
        let target_dir = self.mods_dir().join(mod_id);
        if !target_dir.is_dir() {
            return Err(Error::NotFound(format!(
                "store mod directory not found: {}",
                target_dir.display()
            )));
        }
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|duration| duration.as_nanos())
            .unwrap_or(0);
        let temp_root = self.tmp_dir().join(format!(
            "replace-{mod_id}-{}-{stamp}",
            std::process::id()
        ));
        let backup_dir = self.mods_dir().join(format!(
            ".backup-{mod_id}-{}-{stamp}",
            std::process::id()
        ));
        let result = (|| -> Result<ModRecord> {
            let staged_store = Store::open(&temp_root)?;
            let fresh = staged_store
                .add_archive_full_opts(
                    archive_path,
                    Some(&existing.name),
                    nexus.clone(),
                    fomod_choices,
                    true,
                )?
                .record;
            let staged_dir = staged_store.mods_dir().join(&fresh.id);
            if !staged_dir.is_dir() {
                return Err(Error::NotFound(format!(
                    "staged mod directory not found: {}",
                    staged_dir.display()
                )));
            }
            let mut updated = fresh.clone();
            updated.id = existing.id.clone();
            updated.name = existing.name.clone();
            updated.added_at = existing.added_at;
            updated.category = existing.category.clone();
            updated.deploy_root = existing.deploy_root.clone();
            updated.game = existing.game.clone().or(fresh.game.clone());
            updated.nexus_category = existing
                .nexus_category
                .clone()
                .or(fresh.nexus_category.clone());
            updated.nexus = nexus.or(existing.nexus.clone());

            std::fs::rename(&target_dir, &backup_dir)?;
            if let Err(error) = std::fs::rename(&staged_dir, &target_dir) {
                let _ = std::fs::rename(&backup_dir, &target_dir);
                return Err(error.into());
            }
            if let Err(error) = write_json_atomic(&self.mod_meta_path(mod_id), &updated) {
                let _ = std::fs::remove_dir_all(&target_dir);
                let _ = std::fs::rename(&backup_dir, &target_dir);
                return Err(error);
            }
            let _ = std::fs::remove_dir_all(&backup_dir);
            Ok(updated)
        })();
        let _ = std::fs::remove_dir_all(&temp_root);
        result
    }

    pub fn configure_fomod(
        &self,
        mod_id: &str,
        choices: Option<&serde_json::Value>,
    ) -> Result<ModRecord> {
        let mut record = self.load_mod(mod_id)?;
        let Some(applied) = record.fomod.clone() else {
            return Err(Error::Invalid(format!(
                "mod {mod_id} has no FOMOD configuration"
            )));
        };
        let Some(stored_config) = applied.config.clone() else {
            return Err(Error::Invalid(format!(
                "mod {mod_id}'s FOMOD config could not be parsed; re-import the archive"
            )));
        };
        let raw_root = self.mods_dir().join(mod_id).join("raw");
        if !raw_root.is_dir() {
            return Err(Error::NotFound(format!(
                "raw FOMOD tree for mod {mod_id} not found; re-import the archive"
            )));
        }
        let config = fomod::read_xml_file(&raw_root.join(&applied.config_path))
            .and_then(|xml| fomod::parse_config(&xml))
            .unwrap_or(stored_config);
        let config_file = raw_root.join(&applied.config_path);
        let data_root = config_file
            .parent()
            .and_then(|p| p.parent())
            .map(PathBuf::from)
            .ok_or_else(|| Error::Other("invalid stored FOMOD config path".to_owned()))?;
        let mut reasons = Vec::new();
        let parsed_choices = match choices {
            Some(value) => match fomod::parse_choices_value(value) {
                Ok(map) => Some(map),
                Err(error) => {
                    reasons.push(format!(
                        "supplied FOMOD choices could not be read ({error}); used defaults"
                    ));
                    None
                }
            },
            None => None,
        };
        let resolved = fomod::resolve_selection(&config, parsed_choices.as_ref());
        reasons.extend(resolved.reasons.clone());
        let root = self.mod_root(mod_id);
        fomod::build_root(&data_root, &root, &config, &resolved.selected)?;
        record.files = collect_files(&root)?;
        let auto_selected = resolved.auto_selected || !reasons.is_empty();
        record.fomod = Some(FomodApplied {
            module_name: applied.module_name,
            config_path: applied.config_path,
            selected: resolved.selected,
            auto_selected,
            reason: (!reasons.is_empty()).then(|| reasons.join("; ")),
            config: Some(config),
        });
        write_json_atomic(&self.mod_meta_path(mod_id), &record)?;
        Ok(record)
    }

    /// Atomically write or replace one deployed data file inside an existing
    /// store mod and refresh its metadata hash/size. Used by generated patch
    /// plugins such as an empty base plugin receiving appended overrides.
    pub fn write_mod_file(&self, mod_id: &str, relative_path: &str, bytes: &[u8]) -> Result<ModRecord> {
        validate_mod_id(mod_id)?;
        let mut record = self.load_mod(mod_id)?;
        let Some(relative) = archive::safe_relative_path(relative_path)
            .filter(|path| !path.as_os_str().is_empty())
        else {
            return Err(Error::Invalid(format!(
                "invalid store mod file path '{relative_path}'"
            )));
        };
        let normalized = relative
            .components()
            .map(|component| component.as_os_str().to_string_lossy())
            .collect::<Vec<_>>()
            .join("/");
        let root = self.mod_root(mod_id);
        let target = root.join(&relative);
        if let Some(parent) = target.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let file_name = target
            .file_name()
            .and_then(|name| name.to_str())
            .ok_or_else(|| Error::Invalid("store mod file has no filename".to_owned()))?;
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|duration| duration.as_nanos())
            .unwrap_or(0);
        let temp = target.with_file_name(format!(
            ".{file_name}.tmp-{}-{stamp}",
            std::process::id()
        ));
        std::fs::write(&temp, bytes)?;
        if let Err(error) = std::fs::rename(&temp, &target) {
            let _ = std::fs::remove_file(&temp);
            return Err(error.into());
        }
        let sha256 = sha256_bytes(bytes);
        let size = bytes.len() as u64;
        if let Some(file) = record
            .files
            .iter_mut()
            .find(|file| file.path.eq_ignore_ascii_case(&normalized))
        {
            file.path = normalized;
            file.source_path = None;
            file.root = None;
            file.sha256 = sha256;
            file.size = size;
        } else {
            record.files.push(ModFile {
                path: normalized,
                source_path: None,
                root: None,
                sha256,
                size,
            });
            record.files.sort_by(|a, b| a.path.cmp(&b.path));
        }
        write_json_atomic(&self.mod_meta_path(mod_id), &record)?;
        Ok(record)
    }

    fn profile_path(&self, name: &str) -> PathBuf {
        self.profiles_dir().join(format!("{name}.json"))
    }

    pub fn create_profile(&self, name: &str, game: &str) -> Result<Profile> {
        validate_profile_name(name)?;
        if !KNOWN_GAMES.contains(&game) {
            return Err(Error::Invalid(format!(
                "unknown game '{game}' (known: {})",
                KNOWN_GAMES.join(", ")
            )));
        }
        let path = self.profile_path(name);
        if path.exists() {
            return Err(Error::Conflict(format!("profile '{name}' already exists")));
        }
        let profile = Profile {
            name: name.to_owned(),
            game: game.to_owned(),
            mods: Vec::new(),
            created_at: config::now_unix(),
            settings: None,
        };
        write_json_atomic(&path, &profile)?;
        Ok(profile)
    }

    pub fn load_profile(&self, name: &str) -> Result<Profile> {
        validate_profile_name(name)?;
        read_json(&self.profile_path(name))
    }

    pub fn save_profile(&self, profile: &Profile) -> Result<()> {
        validate_profile_name(&profile.name)?;
        write_json_atomic(&self.profile_path(&profile.name), profile)
    }

    pub fn list_profiles(&self) -> Result<Vec<Profile>> {
        let mut profiles = Vec::new();
        for entry in std::fs::read_dir(self.profiles_dir())? {
            let entry = entry?;
            let path = entry.path();
            if path.extension().and_then(|e| e.to_str()) != Some("json") {
                continue;
            }
            match read_json::<Profile>(&path) {
                Ok(profile) => profiles.push(profile),
                Err(Error::NotFound(_)) => {}
                Err(error) => return Err(error),
            }
        }
        profiles.sort_by(|a, b| a.name.cmp(&b.name));
        Ok(profiles)
    }

    pub fn enable_mod(&self, profile_name: &str, mod_id: &str) -> Result<Profile> {
        let mut record = self.load_mod(mod_id)?;
        let mut profile = self.load_profile(profile_name)?;
        let profile_game = canonical_game(&profile.game).unwrap_or(profile.game.as_str());
        match record.game.as_deref().and_then(canonical_game) {
            None => {
                record.game = Some(profile_game.to_owned());
                write_json_atomic(&self.mod_meta_path(mod_id), &record)?;
            }
            Some(mod_game) if mod_game == profile_game => {}
            Some(mod_game) => {
                return Err(Error::Invalid(format!(
                    "mod '{mod_id}' belongs to game '{mod_game}' and cannot be enabled in {} profile '{profile_name}'",
                    profile.game
                )));
            }
        }
        if !profile.mods.iter().any(|m| m == mod_id) {
            profile.mods.push(mod_id.to_owned());
            self.save_profile(&profile)?;
        }
        Ok(profile)
    }

    /// Like [`Store::enable_mod`], but also moves the mod to the end of the
    /// profile's enable order. Within a load-order category the profile order
    /// is the tiebreaker, so this makes generated override mods win over older
    /// outfit mods in the same category.
    pub fn enable_mod_last(&self, profile_name: &str, mod_id: &str) -> Result<Profile> {
        let mut profile = self.enable_mod(profile_name, mod_id)?;
        if profile.mods.last().map(String::as_str) != Some(mod_id) {
            profile.mods.retain(|existing| existing != mod_id);
            profile.mods.push(mod_id.to_owned());
            self.save_profile(&profile)?;
        }
        Ok(profile)
    }

    pub fn disable_mod(&self, profile_name: &str, mod_id: &str) -> Result<Profile> {
        validate_mod_id(mod_id)?;
        let mut profile = self.load_profile(profile_name)?;
        let before = profile.mods.len();
        profile.mods.retain(|m| m != mod_id);
        if profile.mods.len() != before {
            self.save_profile(&profile)?;
        }
        Ok(profile)
    }
}

pub fn validate_mod_id(id: &str) -> Result<()> {
    if id.len() == 16 && id.chars().all(|c| c.is_ascii_hexdigit()) {
        Ok(())
    } else {
        Err(Error::Invalid(format!("invalid mod id '{id}'")))
    }
}

pub fn validate_profile_name(name: &str) -> Result<()> {
    let ok = !name.is_empty()
        && name.len() <= 64
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_' || c == '.')
        && name != "."
        && name != "..";
    if ok {
        Ok(())
    } else {
        Err(Error::Invalid(format!(
            "invalid profile name '{name}' (use letters, digits, '-', '_', '.')"
        )))
    }
}

fn is_junk(name: &str) -> bool {
    name == "__MACOSX" || name == ".DS_Store"
}

/// Standard top-level folders inside a game's Data directory. Never strip these
/// while normalising archive layouts.
const DATA_FOLDERS: &[&str] = &[
    "meshes",
    "textures",
    "materials",
    "sound",
    "music",
    "scripts",
    "interface",
    "strings",
    "video",
    "shadersfx",
    "lodsettings",
    "vis",
    "programs",
    "seq",
    "facegen",
    "f4se",
    "mcm",
    "menus",
    "creationkitplatformextended",
    // Cyberpunk 2077 top-level data folders.
    "archive",
    "bin",
    "r6",
    "mods",
    "engine",
    "red4ext",
    "redmod",
];

fn non_junk_entries(dir: &Path) -> Vec<PathBuf> {
    let mut entries: Vec<PathBuf> = std::fs::read_dir(dir)
        .map(|iter| {
            iter.filter_map(|e| e.ok())
                .map(|e| e.path())
                .filter(|p| {
                    p.file_name()
                        .and_then(|n| n.to_str())
                        .is_some_and(|name| !is_junk(name))
                })
                .collect()
        })
        .unwrap_or_default();
    entries.sort();
    entries
}

/// Decide which directory inside the extracted archive corresponds to the game's
/// Data directory. Strips a single wrapper folder (`Data/`, `MyMod/`, `MyMod/Data/`).
fn normalize_content_root(extracted: &Path) -> PathBuf {
    let mut dir = extracted.to_path_buf();
    loop {
        let entries = non_junk_entries(&dir);
        if entries.len() != 1 || !entries[0].is_dir() {
            break;
        }
        let child = &entries[0];
        let Some(name) = child.file_name().and_then(|n| n.to_str()) else {
            break;
        };
        let lower = name.to_ascii_lowercase();
        if lower == "data" {
            dir = child.clone();
            break;
        }
        if DATA_FOLDERS.contains(&lower.as_str()) {
            break;
        }
        dir = child.clone();
    }
    dir
}

#[derive(Debug, Clone)]
pub(crate) struct LooseModFilePlan {
    pub source: PathBuf,
    /// Physical path inside the store mod's `root` folder.
    pub physical: String,
    /// Deploy target path (relative to the file's deploy root).
    pub path: String,
    /// Per-file deploy root override (`None` = profile data root).
    pub root: Option<String>,
    pub source_path: Option<String>,
    pub size: u64,
}

fn normalized_components(raw: &str) -> Vec<String> {
    raw.replace('\\', "/")
        .split('/')
        .filter(|part| !part.is_empty() && *part != ".")
        .map(str::to_owned)
        .collect()
}

/// Plan importing a loose mod directory (MO2 `mods/<name>` or Vortex staging
/// folder) into the ModSmith store. Handles `root/` (MO2 RootBuilder) merges,
/// single wrapper folders, `fomod/` and `meta.ini` exclusions, and mixed
/// `Data/` + game-root layouts using the same rules as archive imports.
pub(crate) fn plan_loose_mod_dir(source_dir: &Path, game: &str) -> Result<Vec<LooseModFilePlan>> {
    if !source_dir.is_dir() {
        return Err(Error::NotFound(format!(
            "mod directory not found: {}",
            source_dir.display()
        )));
    }
    let mut regular: BTreeMap<String, PathBuf> = BTreeMap::new();
    let mut rootbuilder: BTreeMap<String, PathBuf> = BTreeMap::new();
    for entry in WalkDir::new(source_dir)
        .follow_links(false)
        .into_iter()
        .filter_entry(|entry| {
            let name = entry.file_name().to_string_lossy();
            !is_junk(&name)
                && !name.eq_ignore_ascii_case("__pycache__")
                && !name.eq_ignore_ascii_case("fomod")
        })
    {
        let entry = entry.map_err(|e| Error::Other(format!("walking mod directory: {e}")))?;
        if !entry.file_type().is_file() {
            continue;
        }
        let rel = entry
            .path()
            .strip_prefix(source_dir)
            .map_err(|e| Error::Other(e.to_string()))?;
        let parts: Vec<String> = rel
            .components()
            .map(|component| component.as_os_str().to_string_lossy().into_owned())
            .collect();
        if parts.is_empty() {
            continue;
        }
        if parts.len() == 1 && parts[0].eq_ignore_ascii_case("meta.ini") {
            continue;
        }
        if parts.iter().any(|part| part.eq_ignore_ascii_case("fomod")) {
            continue;
        }
        let rel_str = parts.join("/");
        if parts[0].eq_ignore_ascii_case("root") && parts.len() > 1 {
            let stripped = parts[1..].join("/");
            rootbuilder.insert(stripped, entry.path().to_path_buf());
        } else {
            regular.insert(rel_str, entry.path().to_path_buf());
        }
    }
    regular.extend(rootbuilder);
    if regular.is_empty() {
        return Ok(Vec::new());
    }
    // Strip a single wrapper directory (unless it is Data/ or a known data
    // folder), mirroring normalize_content_root for archives.
    loop {
        let firsts: BTreeSet<&str> = regular
            .keys()
            .filter_map(|rel| rel.split('/').next())
            .collect();
        if firsts.len() != 1 {
            break;
        }
        let wrapper = *firsts.iter().next().unwrap_or(&"");
        let lower = wrapper.to_ascii_lowercase();
        if lower == "data" || DATA_FOLDERS.contains(&lower.as_str()) {
            break;
        }
        if regular.keys().any(|rel| !rel.contains('/')) {
            break;
        }
        let mut stripped: BTreeMap<String, PathBuf> = BTreeMap::new();
        for (rel, path) in &regular {
            let rest = rel
                .split_once('/')
                .map(|(_, rest)| rest.to_owned())
                .unwrap_or_default();
            if !rest.is_empty() {
                stripped.insert(rest, path.clone());
            }
        }
        if stripped.is_empty() {
            break;
        }
        regular = stripped;
    }
    let top_entries: BTreeSet<String> = regular
        .keys()
        .filter_map(|rel| rel.split('/').next().map(str::to_ascii_lowercase))
        .collect();
    let has_data_dir = regular
        .keys()
        .any(|rel| rel.split_once('/').is_some_and(|(first, _)| first.eq_ignore_ascii_case("data")));
    let mixed = has_data_dir && top_entries.len() > 1;
    let mut out: Vec<LooseModFilePlan> = Vec::new();
    for (rel, source) in regular {
        let parts = normalized_components(&rel);
        if parts.is_empty() {
            continue;
        }
        let size = std::fs::metadata(&source)?.len();
        if mixed {
            let first = parts[0].to_ascii_lowercase();
            if first == "data" {
                if parts.len() < 2 {
                    continue;
                }
                let target = parts[1..].join("/");
                out.push(LooseModFilePlan {
                    source,
                    physical: rel.clone(),
                    path: target,
                    root: Some("data".to_owned()),
                    source_path: Some(rel),
                    size,
                });
                continue;
            }
            if matches!(first.as_str(), "src" | "docs" | "documentation")
                || first.starts_with("readme")
                || first.starts_with("changelog")
                || first.starts_with("whatsnew")
                || first.starts_with("f4se_readme")
                || first.starts_with("f4se_whatsnew")
                || (parts.len() == 1 && is_top_level_doc(&rel))
            {
                continue;
            }
            let root_label = if first == "customcontrolmap.txt" {
                "data"
            } else {
                "game"
            };
            out.push(LooseModFilePlan {
                source,
                physical: rel.clone(),
                path: rel.clone(),
                root: Some(root_label.to_owned()),
                source_path: Some(rel),
                size,
            });
        } else {
            let mut root = None;
            if game == "fo4" && parts.len() == 1 {
                let ext = Path::new(&parts[0])
                    .extension()
                    .and_then(|ext| ext.to_str())
                    .map(str::to_ascii_lowercase);
                if matches!(
                    ext.as_deref(),
                    Some("dll" | "exe" | "ini" | "xml" | "asi" | "bat" | "cmd")
                ) {
                    root = Some("game".to_owned());
                }
            }
            out.push(LooseModFilePlan {
                source,
                physical: rel.clone(),
                path: rel,
                root,
                source_path: None,
                size,
            });
        }
    }
    out.sort_by(|a, b| a.path.cmp(&b.path).then(a.physical.cmp(&b.physical)));
    Ok(out)
}

fn relative_path_from_root(root: &Path, path: &Path) -> String {
    path.strip_prefix(root)
        .ok()
        .map(|relative| {
            relative
                .components()
                .filter_map(|component| match component {
                    std::path::Component::Normal(value) => {
                        Some(value.to_string_lossy().into_owned())
                    }
                    _ => None,
                })
                .collect::<Vec<_>>()
                .join("/")
        })
        .unwrap_or_default()
}

fn directory_data_indicators(dir: &Path) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut push = |value: String| {
        if !value.is_empty() && !out.contains(&value) {
            out.push(value);
        }
    };
    for entry in non_junk_top_entries(dir) {
        let Some(name) = entry.file_name().and_then(|name| name.to_str()) else {
            continue;
        };
        let lower = name.to_ascii_lowercase();
        if entry.is_dir() {
            if DATA_FOLDERS.contains(&lower.as_str()) {
                push(lower);
            } else if lower == "data" {
                push("data/".to_owned());
            } else if lower == "fomod" {
                push("fomod".to_owned());
            }
        } else if entry.is_file() {
            if lower == "customcontrolmap.txt" {
                push("CustomControlMap.txt".to_owned());
                continue;
            }
            if let Some(ext) = entry.extension().and_then(|ext| ext.to_str()) {
                let ext = ext.to_ascii_lowercase();
                if matches!(
                    ext.as_str(),
                    "esp" | "esm" | "esl" | "ba2" | "ini" | "dll" | "exe" | "xml"
                ) {
                    push(format!(".{ext}"));
                }
            }
        }
    }
    out.sort();
    out
}

fn paths_related(a: &str, b: &str) -> bool {
    if a.is_empty() || b.is_empty() || a.eq_ignore_ascii_case(b) {
        return true;
    }
    let a = a.to_ascii_lowercase();
    let b = b.to_ascii_lowercase();
    a.strip_prefix(&b).is_some_and(|rest| rest.starts_with('/'))
        || b.strip_prefix(&a).is_some_and(|rest| rest.starts_with('/'))
}

fn raw_data_root_candidates(extracted: &Path) -> Vec<ArchiveDataRoot> {
    let mut candidates = Vec::new();
    let walker = WalkDir::new(extracted)
        .max_depth(5)
        .follow_links(false)
        .into_iter()
        .filter_entry(|entry| {
            !entry
                .file_name()
                .to_str()
                .is_some_and(is_junk)
        });
    for entry in walker.flatten() {
        if !entry.file_type().is_dir() {
            continue;
        }
        let dir = entry.path();
        let relative = relative_path_from_root(extracted, dir);
        let indicators = directory_data_indicators(dir);
        if indicators.is_empty() {
            continue;
        }
        let files = WalkDir::new(dir)
            .follow_links(false)
            .into_iter()
            .flatten()
            .filter(|entry| entry.file_type().is_file())
            .count();
        let has_fomod = non_junk_top_entries(dir).iter().any(|path| {
            path.is_dir()
                && path
                    .file_name()
                    .and_then(|name| name.to_str())
                    .is_some_and(|name| name.eq_ignore_ascii_case("fomod"))
        });
        let mixed_data_root = has_mixed_data_root(dir);
        if indicators.len() == 1 && indicators[0] == "data/" && !mixed_data_root {
            // Pure wrapper around a Data/ folder: the actual Data root is listed separately.
            continue;
        }
        let score = indicators.len() * 10
            + if has_fomod { 15 } else { 0 }
            + if mixed_data_root { 20 } else { 0 }
            + usize::from(files > 0);
        candidates.push(ArchiveDataRoot {
            path: relative,
            files,
            score,
            indicators,
            recommended: false,
            has_fomod,
            mixed_data_root,
        });
    }
    candidates
}

fn analyze_extracted_layout(extracted: &Path) -> (String, bool, Vec<ArchiveDataRoot>) {
    let normalized = normalize_content_root(extracted);
    let normalized_rel = relative_path_from_root(extracted, &normalized);
    let normalized_has_indicators = !directory_data_indicators(&normalized).is_empty();
    let mut candidates = raw_data_root_candidates(extracted);
    let auto_root = if normalized != extracted || normalized_has_indicators {
        normalized_rel
    } else {
        candidates
            .iter()
            .max_by_key(|candidate| (candidate.score, candidate.files))
            .map(|candidate| candidate.path.clone())
            .unwrap_or_default()
    };
    if let Some(existing) = candidates
        .iter_mut()
        .find(|candidate| candidate.path == auto_root)
    {
        existing.recommended = true;
    } else {
        let dir = if auto_root.is_empty() {
            extracted.to_path_buf()
        } else {
            extracted.join(&auto_root)
        };
        let indicators = directory_data_indicators(&dir);
        let files = WalkDir::new(&dir)
            .follow_links(false)
            .into_iter()
            .flatten()
            .filter(|entry| entry.file_type().is_file())
            .count();
        let has_fomod = non_junk_top_entries(&dir).iter().any(|path| {
            path.is_dir()
                && path
                    .file_name()
                    .and_then(|name| name.to_str())
                    .is_some_and(|name| name.eq_ignore_ascii_case("fomod"))
        });
        let mixed_data_root = has_mixed_data_root(&dir);
        candidates.push(ArchiveDataRoot {
            path: auto_root.clone(),
            files,
            score: indicators.len() * 10
                + if has_fomod { 15 } else { 0 }
                + if mixed_data_root { 20 } else { 0 },
            indicators,
            recommended: true,
            has_fomod,
            mixed_data_root,
        });
    }
    candidates.sort_by(|a, b| {
        b.recommended
            .cmp(&a.recommended)
            .then_with(|| b.score.cmp(&a.score))
            .then_with(|| {
                a.path
                    .split('/')
                    .count()
                    .cmp(&b.path.split('/').count())
            })
            .then_with(|| a.path.to_ascii_lowercase().cmp(&b.path.to_ascii_lowercase()))
    });
    let needs_choice = candidates.iter().any(|candidate| {
        !candidate.recommended
            && candidate.score > 0
            && !paths_related(&candidate.path, &auto_root)
    });
    (auto_root, needs_choice, candidates)
}

fn choose_auto_content_root(base_root: &Path, explicit_root: bool) -> PathBuf {
    if explicit_root {
        return normalize_content_root(base_root);
    }
    let normalized = normalize_content_root(base_root);
    if normalized != base_root || !directory_data_indicators(&normalized).is_empty() {
        return normalized;
    }
    let (auto_root, _, _) = analyze_extracted_layout(base_root);
    let selected = if auto_root.is_empty() {
        base_root.to_path_buf()
    } else {
        base_root.join(&auto_root)
    };
    if selected.is_dir() {
        normalize_content_root(&selected)
    } else {
        normalized
    }
}

/// Inspect an archive before importing and list candidate Data roots. Useful for
/// archives with wrapper folders, multiple variants or a non-standard layout.
pub fn inspect_archive_layout(archive_path: &Path) -> Result<ArchiveLayoutReport> {
    let archive_path = if archive_path.is_absolute() {
        archive_path.to_path_buf()
    } else {
        std::env::current_dir()?.join(archive_path)
    };
    ensure_regular_file(&archive_path)?;
    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or(0);
    let temp = std::env::temp_dir().join(format!(
        "modsmith-layout-{}-{nonce}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&temp);
    let result = (|| -> Result<ArchiveLayoutReport> {
        let kind = archive::extract(&archive_path, &temp)?;
        let (auto_root, needs_choice, candidates) = analyze_extracted_layout(&temp);
        Ok(ArchiveLayoutReport {
            archive: archive_path.display().to_string(),
            archive_kind: kind.as_str().to_owned(),
            auto_root,
            needs_choice,
            candidates,
        })
    })();
    let _ = std::fs::remove_dir_all(&temp);
    result
}

fn collect_files(root: &Path) -> Result<Vec<ModFile>> {
    let mut files = Vec::new();
    let walker = WalkDir::new(root)
        .follow_links(false)
        .into_iter()
        .filter_entry(|entry| {
            !entry
                .file_name()
                .to_str()
                .is_some_and(is_junk)
        });
    for entry in walker {
        let entry = entry.map_err(|e| Error::Other(format!("walking extracted files: {e}")))?;
        if !entry.file_type().is_file() {
            continue;
        }
        let rel = entry
            .path()
            .strip_prefix(root)
            .map_err(|e| Error::Other(e.to_string()))?;
        let rel_str = rel
            .components()
            .map(|c| c.as_os_str().to_string_lossy())
            .collect::<Vec<_>>()
            .join("/");
        let sha256 = sha256_file(entry.path())?;
        let size = entry
            .metadata()
            .map_err(|e| Error::Other(format!("reading metadata: {e}")))?
            .len();
        files.push(ModFile {
            path: rel_str,
            source_path: None,
            root: None,
            sha256,
            size,
        });
    }
    files.sort_by(|a, b| a.path.cmp(&b.path));
    Ok(files)
}

fn is_doc_extension(ext: &str) -> bool {
    matches!(
        ext.to_ascii_lowercase().as_str(),
        "txt" | "md" | "pdf" | "docx" | "doc" | "html" | "htm" | "rtf" | "jpg" | "jpeg" | "png"
    )
}

fn is_top_level_doc(rel: &str) -> bool {
    if rel.contains('/') {
        return false;
    }
    if rel.eq_ignore_ascii_case("CustomControlMap.txt") {
        return false;
    }
    let lower = rel.to_ascii_lowercase();
    if lower.starts_with("readme")
        || lower.starts_with("changelog")
        || lower.starts_with("whatsnew")
        || lower.starts_with("license")
    {
        return true;
    }
    Path::new(rel)
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(is_doc_extension)
}

fn non_junk_top_entries(dir: &Path) -> Vec<PathBuf> {
    let mut entries: Vec<PathBuf> = std::fs::read_dir(dir)
        .map(|iter| {
            iter.filter_map(|e| e.ok())
                .map(|e| e.path())
                .filter(|p| {
                    p.file_name()
                        .and_then(|n| n.to_str())
                        .is_some_and(|name| !is_junk(name))
                })
                .collect()
        })
        .unwrap_or_default();
    entries.sort();
    entries
}

/// True when the content root has a `Data/` directory next to other entries
/// (mixed layout: some files belong to Data, others to the game root).
fn has_mixed_data_root(dir: &Path) -> bool {
    let entries = non_junk_top_entries(dir);
    entries.len() > 1
        && entries.iter().any(|p| {
            p.is_dir()
                && p.file_name()
                    .and_then(|n| n.to_str())
                    .is_some_and(|n| n.eq_ignore_ascii_case("data"))
        })
}

fn apply_root_heuristics(files: &mut [ModFile]) {
    for file in files {
        if file.root.is_some() || file.path.contains('/') {
            continue;
        }
        let is_game_root_file = Path::new(&file.path)
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|ext| {
                matches!(
                    ext.to_ascii_lowercase().as_str(),
                    "dll" | "exe" | "ini" | "xml" | "asi" | "bat" | "cmd"
                )
            });
        if is_game_root_file {
            file.root = Some("game".to_owned());
        }
    }
}

/// Files from a mixed-layout archive: `Data/**` deploys into the data root,
/// runtime files at the archive root deploy into the game root, docs/src are
/// skipped.
fn collect_mixed_files(root: &Path) -> Result<Vec<ModFile>> {
    let mut files = Vec::new();
    for entry in WalkDir::new(root).follow_links(false).into_iter().filter_entry(|entry| {
        !entry
            .file_name()
            .to_str()
            .is_some_and(is_junk)
    }) {
        let entry = entry.map_err(|e| Error::Other(format!("walking extracted files: {e}")))?;
        if !entry.file_type().is_file() {
            continue;
        }
        let physical = entry
            .path()
            .strip_prefix(root)
            .map_err(|e| Error::Other(e.to_string()))?
            .components()
            .map(|c| c.as_os_str().to_string_lossy())
            .collect::<Vec<_>>()
            .join("/");
        if physical.is_empty() {
            continue;
        }
        let first = physical.split('/').next().unwrap_or("");
        let first_lower = first.to_ascii_lowercase();
        let (target, root_label) = if first_lower == "data" {
            match physical.split_once('/') {
                Some((_, rest)) if !rest.is_empty() => (rest.to_owned(), "data"),
                _ => continue,
            }
        } else if first_lower == "src"
            || first_lower == "docs"
            || first_lower == "documentation"
            || first_lower.starts_with("readme")
            || first_lower.starts_with("changelog")
            || first_lower.starts_with("whatsnew")
            || first_lower.starts_with("f4se_readme")
            || first_lower.starts_with("f4se_whatsnew")
            || (!physical.contains('/') && is_top_level_doc(&physical))
        {
            continue;
        } else if first_lower == "customcontrolmap.txt" {
            (physical.clone(), "data")
        } else {
            (physical.clone(), "game")
        };
        let sha256 = sha256_file(entry.path())?;
        let size = entry
            .metadata()
            .map_err(|e| Error::Other(format!("reading metadata: {e}")))?
            .len();
        files.push(ModFile {
            path: target,
            source_path: Some(physical),
            root: Some(root_label.to_owned()),
            sha256,
            size,
        });
    }
    files.sort_by(|a, b| a.path.cmp(&b.path));
    Ok(files)
}

fn move_dir(from: &Path, to: &Path) -> Result<()> {
    if let Some(parent) = to.parent() {
        std::fs::create_dir_all(parent)?;
    }
    if std::fs::rename(from, to).is_err() {
        copy_dir(from, to)?;
    }
    Ok(())
}

fn copy_dir(from: &Path, to: &Path) -> Result<()> {
    std::fs::create_dir_all(to)?;
    for entry in WalkDir::new(from).follow_links(false) {
        let entry = entry.map_err(|e| Error::Other(e.to_string()))?;
        let rel = entry
            .path()
            .strip_prefix(from)
            .map_err(|e| Error::Other(e.to_string()))?;
        let dest = to.join(rel);
        if entry.file_type().is_dir() {
            std::fs::create_dir_all(&dest)?;
        } else if entry.file_type().is_file() {
            if let Some(parent) = dest.parent() {
                std::fs::create_dir_all(parent)?;
            }
            std::fs::copy(entry.path(), &dest)?;
        }
    }
    Ok(())
}

/// Validate a relative target path inside a game data directory.
pub fn safe_target_path(relative: &str) -> Result<PathBuf> {
    if relative.is_empty() || relative.starts_with('/') || relative.contains('\\') {
        return Err(Error::Invalid(format!(
            "unsafe relative path in mod: '{relative}'"
        )));
    }
    let mut out = PathBuf::new();
    for component in Path::new(relative).components() {
        match component {
            std::path::Component::Normal(part) => out.push(part),
            _ => {
                return Err(Error::Invalid(format!(
                    "unsafe relative path in mod: '{relative}'"
                )));
            }
        }
    }
    Ok(out)
}

#[cfg(test)]
mod game_scope_tests {
    use super::*;

    fn fake_mod(id: &str) -> ModRecord {
        ModRecord {
            id: id.to_owned(),
            name: "Fake Mod".to_owned(),
            source: "test.zip".to_owned(),
            archive_sha256: "0".repeat(64),
            archive_size: 1,
            added_at: 1,
            files: vec![ModFile {
                path: "Fake.esp".to_owned(),
                source_path: None,
                root: None,
                sha256: "0".repeat(64),
                size: 1,
            }],
            nexus: None,
            fomod: None,
            category: None,
            deploy_root: None,
            game: None,
            nexus_category: None,
            data_root: None,
        }
    }

    #[test]
    fn rename_mod_updates_only_the_display_title() {
        let tmp = tempfile::tempdir().unwrap();
        let store = Store::open(tmp.path()).unwrap();
        let id = "0123456789abcdef";
        std::fs::create_dir_all(store.mods_dir().join(id)).unwrap();
        write_json_atomic(&store.mod_meta_path(id), &fake_mod(id)).unwrap();
        let renamed = store.rename_mod(id, "  Recognizable Mod Title  ").unwrap();
        assert_eq!(renamed.name, "Recognizable Mod Title");
        assert_eq!(store.load_mod(id).unwrap().name, "Recognizable Mod Title");
        assert!(store.rename_mod(id, "   ").is_err());
        assert!(store.rename_mod(id, "bad\ntitle").is_err());
    }

    #[test]
    fn enable_assigns_game_and_rejects_wrong_profile_game() {
        let tmp = tempfile::tempdir().unwrap();
        let store = Store::open(tmp.path()).unwrap();
        store.create_profile("fo", "fo4").unwrap();
        store.create_profile("cp", "cp2077").unwrap();
        let id = "0123456789abcdef";
        std::fs::create_dir_all(store.mods_dir().join(id)).unwrap();
        write_json_atomic(&store.mod_meta_path(id), &fake_mod(id)).unwrap();
        store.enable_mod("fo", id).unwrap();
        assert_eq!(store.load_mod(id).unwrap().game.as_deref(), Some("fo4"));
        let later_id = "fedcba9876543210";
        std::fs::create_dir_all(store.mods_dir().join(later_id)).unwrap();
        write_json_atomic(&store.mod_meta_path(later_id), &fake_mod(later_id)).unwrap();
        store.enable_mod("fo", later_id).unwrap();
        let profile = store.enable_mod_last("fo", id).unwrap();
        assert_eq!(profile.mods, vec![later_id.to_owned(), id.to_owned()]);
        let err = store.enable_mod("cp", id).unwrap_err();
        assert!(matches!(err, Error::Invalid(_)));
        store.set_mod_game(id, "cp2077").unwrap();
        assert_eq!(store.load_mod(id).unwrap().game.as_deref(), Some("cp2077"));
    }

    fn write_test_zip(path: &Path, entries: &[(&str, &[u8])]) {
        let file = std::fs::File::create(path).unwrap();
        let mut writer = zip::ZipWriter::new(file);
        let options = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Deflated);
        use std::io::Write;
        for (name, bytes) in entries {
            writer.start_file(*name, options).unwrap();
            writer.write_all(bytes).unwrap();
        }
        writer.finish().unwrap();
    }

    #[test]
    fn archive_layout_candidates_support_manual_data_root() {
        let tmp = tempfile::tempdir().unwrap();
        let archive = tmp.path().join("variants.zip");
        write_test_zip(
            &archive,
            &[
                ("Variant A/Data/Meshes/a.nif", b"a"),
                ("Variant A/Data/VariantA.esp", b"esp"),
                ("Variant B/Data/Meshes/b.nif", b"b"),
                ("Variant B/Data/VariantB.esp", b"esp"),
                ("readme.txt", b"docs"),
            ],
        );
        let report = inspect_archive_layout(&archive).unwrap();
        assert!(report.needs_choice);
        assert!(report.candidates.iter().any(|c| c.path == "Variant A/Data"));
        assert!(report.candidates.iter().any(|c| c.path == "Variant B/Data"));
        let store = Store::open(tmp.path().join("store")).unwrap();
        let outcome = store
            .add_archive_with_data_root(&archive, Some("Picked B"), None, None, Some("Variant B/Data"))
            .unwrap();
        let paths: Vec<&str> = outcome
            .record
            .files
            .iter()
            .map(|file| file.path.as_str())
            .collect();
        assert_eq!(paths, vec!["Meshes/b.nif", "VariantB.esp"]);
        assert_eq!(outcome.record.data_root.as_deref(), Some("Variant B/Data"));
        // Explicit traversal paths are rejected.
        assert!(
            store
                .add_archive_with_data_root(&archive, None, None, None, Some("../Variant A"))
                .is_err()
        );
    }

    #[test]
    fn keeps_top_level_mcm_folder_when_importing() {
        let tmp = tempfile::tempdir().unwrap();
        let archive = tmp.path().join("minimal.zip");
        write_test_zip(
            &archive,
            &[
                ("MCM/Config/FallUIHUD/settings.ini", b"config"),
                ("MCM/Settings/FallUIHUD.ini", b"settings"),
            ],
        );
        let store = Store::open(tmp.path().join("store")).unwrap();
        let outcome = store
            .add_archive_with_data_root(&archive, Some("Minimal"), None, None, None)
            .unwrap();
        let paths: Vec<&str> = outcome
            .record
            .files
            .iter()
            .map(|file| file.path.as_str())
            .collect();
        assert_eq!(
            paths,
            vec![
                "MCM/Config/FallUIHUD/settings.ini",
                "MCM/Settings/FallUIHUD.ini"
            ]
        );
    }

    #[test]
    fn nexus_categories_are_verbatim_for_cp2077_and_mapped_for_fo4() {
        let tmp = tempfile::tempdir().unwrap();
        let store = Store::open(tmp.path()).unwrap();
        let cp_id = "1111111111111111";
        let fo_id = "2222222222222222";
        for (id, game) in [(cp_id, "cp2077"), (fo_id, "fo4")] {
            std::fs::create_dir_all(store.mods_dir().join(id)).unwrap();
            let mut record = fake_mod(id);
            record.game = Some(game.to_owned());
            write_json_atomic(&store.mod_meta_path(id), &record).unwrap();
        }
        let cp = store
            .set_nexus_category(cp_id, "User Interface")
            .unwrap();
        assert_eq!(cp.nexus_category.as_deref(), Some("User Interface"));
        assert_eq!(cp.category.as_deref(), Some("User Interface"));
        let fo = store.set_nexus_category(fo_id, "User Interface").unwrap();
        assert_eq!(fo.nexus_category.as_deref(), Some("User Interface"));
        assert_eq!(fo.category.as_deref(), Some("UI / HUD"));
    }

    #[test]
    fn custom_categories_are_added_persisted_and_assignable() {
        let tmp = tempfile::tempdir().unwrap();
        let store = Store::open(tmp.path()).unwrap();
        let id = "3333333333333333";
        std::fs::create_dir_all(store.mods_dir().join(id)).unwrap();
        let mut record = fake_mod(id);
        record.game = Some("fo4".to_owned());
        write_json_atomic(&store.mod_meta_path(id), &record).unwrap();

        assert!(store.set_category(id, Some("My Favorites")).is_err());
        assert!(store.add_custom_category("GAMEPLAY").is_err());
        assert!(store.add_custom_category("Gameplay").is_err());
        assert!(store.add_custom_category("  ").is_err());
        let categories = store.add_custom_category("  My Favorites ").unwrap();
        assert_eq!(categories, vec!["My Favorites".to_owned()]);
        assert_eq!(
            store.add_custom_category("my favorites").unwrap(),
            vec!["My Favorites".to_owned()]
        );
        let updated = store.set_category(id, Some("my favorites")).unwrap();
        assert_eq!(updated.category.as_deref(), Some("My Favorites"));

        let reopened = Store::open(tmp.path()).unwrap();
        assert_eq!(
            reopened.list_custom_categories().unwrap(),
            vec!["My Favorites".to_owned()]
        );
        assert_eq!(
            reopened.load_mod(id).unwrap().category.as_deref(),
            Some("My Favorites")
        );
    }

    #[test]
    fn write_mod_file_updates_content_and_metadata() {
        let tmp = tempfile::tempdir().unwrap();
        let store = Store::open(tmp.path()).unwrap();
        let id = "4444444444444444";
        std::fs::create_dir_all(store.mods_dir().join(id)).unwrap();
        let mut record = fake_mod(id);
        record.game = Some("fo4".to_owned());
        record.files.clear();
        write_json_atomic(&store.mod_meta_path(id), &record).unwrap();

        let first = store.write_mod_file(id, "NewBase.esp", &[1, 2, 3]).unwrap();
        assert_eq!(first.files.len(), 1);
        assert_eq!(first.files[0].path, "NewBase.esp");
        assert_eq!(first.files[0].sha256, sha256_bytes(&[1, 2, 3]));
        assert_eq!(first.files[0].size, 3);
        assert_eq!(
            std::fs::read(store.mod_content_path(id, "NewBase.esp")).unwrap(),
            vec![1, 2, 3]
        );

        let second = store.write_mod_file(id, "NewBase.esp", &[4, 5, 6, 7]).unwrap();
        assert_eq!(second.files.len(), 1);
        assert_eq!(second.files[0].sha256, sha256_bytes(&[4, 5, 6, 7]));
        assert_eq!(second.files[0].size, 4);
        assert_eq!(
            std::fs::read(store.mod_content_path(id, "NewBase.esp")).unwrap(),
            vec![4, 5, 6, 7]
        );
        assert!(store.write_mod_file(id, "../Escape.esp", &[1]).is_err());
        assert!(store.write_mod_file(id, "/abs.esp", &[1]).is_err());
    }

    #[test]
    fn canonical_game_names() {
        assert_eq!(canonical_game("fallout4"), Some("fo4"));
        assert_eq!(canonical_game("cp2077"), Some("cp2077"));
        assert_eq!(canonical_game("Cyberpunk 2077"), Some("cp2077"));
        assert_eq!(canonical_game("unknown"), None);
    }
}

#[cfg(test)]
mod replace_mod_tests {
    use super::*;
    use std::io::Write;

    fn zip_with(path: &Path, file_name: &str, contents: &[u8]) {
        let file = std::fs::File::create(path).unwrap();
        let mut writer = zip::ZipWriter::new(file);
        writer
            .start_file(file_name, zip::write::SimpleFileOptions::default())
            .unwrap();
        writer.write_all(contents).unwrap();
        writer.finish().unwrap();
    }

    #[test]
    fn replace_mod_from_archive_preserves_identity_and_reextracts() {
        let tmp = tempfile::tempdir().unwrap();
        let store = Store::open(tmp.path().join("store")).unwrap();
        let first = tmp.path().join("first.zip");
        let second = tmp.path().join("second.zip");
        zip_with(&first, "Meshes/Old.nif", b"old");
        zip_with(&second, "Meshes/New.nif", b"new");
        let record = store.add_archive(&first, Some("My Mod")).unwrap().record;
        let id = record.id.clone();
        store.set_category(&id, Some("VISUALS")).unwrap();
        store.create_profile("p", "fo4").unwrap();
        store.enable_mod("p", &id).unwrap();
        let replaced = store
            .replace_mod_from_archive(
                &id,
                &second,
                Some(NexusRef {
                    game: "fo4".to_owned(),
                    mod_id: 42,
                    file_id: 99,
                    file_name: Some("second.zip".to_owned()),
                    collection: None,
                }),
                None,
            )
            .unwrap();
        assert_eq!(replaced.id, id);
        assert_eq!(replaced.name, "My Mod");
        assert_eq!(replaced.category.as_deref(), Some("VISUALS"));
        assert_eq!(replaced.nexus.as_ref().unwrap().file_id, 99);
        assert_eq!(
            std::fs::read(store.mod_root(&id).join("Meshes/New.nif")).unwrap(),
            b"new"
        );
        assert!(!store.mod_root(&id).join("Meshes/Old.nif").exists());
        assert!(store.load_profile("p").unwrap().mods.contains(&id));
    }

    #[test]
    fn replace_mod_from_archive_rejects_missing_archive_without_losing_mod() {
        let tmp = tempfile::tempdir().unwrap();
        let store = Store::open(tmp.path().join("store")).unwrap();
        let first = tmp.path().join("first.zip");
        zip_with(&first, "Meshes/Old.nif", b"old");
        let id = store.add_archive(&first, Some("My Mod")).unwrap().record.id;
        let result = store.replace_mod_from_archive(
            &id,
            &tmp.path().join("missing.zip"),
            None,
            None,
        );
        assert!(result.is_err());
        assert!(store.mod_root(&id).join("Meshes/Old.nif").is_file());
    }
}
