use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use walkdir::WalkDir;

use crate::archive;
use crate::config;
use crate::error::{Error, Result};
use crate::hash::{ensure_regular_file, sha256_file};

pub const KNOWN_GAMES: [&str; 3] = ["fo4", "cp2077", "starfield"];

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ModFile {
    pub path: String,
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
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AddOutcome {
    pub created: bool,
    pub archive_kind: String,
    pub record: ModRecord,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Profile {
    pub name: String,
    pub game: String,
    pub mods: Vec<String>,
    pub created_at: u64,
}

pub struct Store {
    root: PathBuf,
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
        let store = Store { root: root.into() };
        for dir in [
            store.mods_dir(),
            store.profiles_dir(),
            store.deploy_dir(),
            store.backups_dir(),
            store.downloads_dir(),
            store.collections_dir(),
            store.tmp_dir(),
        ] {
            std::fs::create_dir_all(dir)?;
        }
        Ok(store)
    }

    pub fn open_default() -> Result<Self> {
        let root = config::data_dir()
            .ok_or_else(|| Error::Invalid("cannot determine data directory".to_owned()))?;
        Self::open(root)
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

    pub fn downloads_dir(&self) -> PathBuf {
        self.root.join("downloads")
    }

    pub fn collections_dir(&self) -> PathBuf {
        self.root.join("state").join("collections")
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
    pub fn add_archive(&self, archive_path: &Path, name: Option<&str>) -> Result<AddOutcome> {
        self.add_archive_with_source(archive_path, name, None)
    }

    pub fn add_archive_with_source(
        &self,
        archive_path: &Path,
        name: Option<&str>,
        nexus: Option<NexusRef>,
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

        let temp = self
            .tmp_dir()
            .join(format!("mod-{id}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&temp);
        let extracted = temp.join("content");
        let result = (|| -> Result<ModRecord> {
            archive::extract(&archive_path, &extracted)?;
            let content_root = normalize_content_root(&extracted);
            let files = collect_files(&content_root)?;
            if files.is_empty() {
                return Err(Error::Invalid(format!(
                    "archive contains no files: {}",
                    archive_path.display()
                )));
            }
            let default_name = archive_path
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("mod")
                .to_owned();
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
            };
            let final_dir = self.mods_dir().join(&id);
            let final_root = final_dir.join("root");
            if final_dir.exists() {
                std::fs::remove_dir_all(&final_dir)?;
            }
            std::fs::create_dir_all(&final_dir)?;
            // Move the extracted content root into place, then write metadata last so a
            // partially imported mod is never visible in list_mods.
            if content_root != extracted {
                let staging = final_dir.join("root");
                if std::fs::rename(&content_root, &staging).is_err() {
                    copy_dir(&content_root, &staging)?;
                }
            } else {
                let staging = final_dir.join("root");
                if std::fs::rename(&extracted, &staging).is_err() {
                    copy_dir(&extracted, &staging)?;
                }
            }
            if !final_root.is_dir() {
                copy_dir(&extracted, &final_root)?;
            }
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
        let _ = self.load_mod(mod_id)?;
        let mut profile = self.load_profile(profile_name)?;
        if !profile.mods.iter().any(|m| m == mod_id) {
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
            sha256,
            size,
        });
    }
    files.sort_by(|a, b| a.path.cmp(&b.path));
    Ok(files)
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
