//! Native Fallout 4 Item Sorter backend.
//!
//! Generates a regular `.esp` patch that overrides item records (`ALCH`,
//! `AMMO`, `ARMO`, `BOOK`, `KEYM`, `MISC`, `NOTE`, `WEAP`) from the active
//! Fallout 4 load order, prefixes their `FULL` name with a FallUI Item Sorter
//! (FIS2) style `[Tag]` and optionally packages the plugin as a `PATCHES` store
//! mod.
//!
//! The implementation is independent: it only uses ModSmith's plugin readers
//! and writes its own minimal TES4 encoder. Heuristics are approximate and
//! based on EDID, FULL name and resolved `KYWD` keyword editor IDs.
//!
//! Known limitations (also included in [`ItemSortReport::limitations`]):
//! - For `WEAP`/`ARMO`, an `INRD` subrecord is removed because instance naming
//!   rules would otherwise override the tagged `FULL` name; INNR records and
//!   subrecords are not rewritten.
//! - Only the record FormID, `KWDA` keyword arrays and aligned plain FormID
//!   references to shifted master slots are remapped.
//! - Winning records from light plugins (ESL flagged) and records whose owner
//!   cannot be safely remapped are skipped and reported.
//! - No in-game verification is performed; the generated plugin is validated
//!   with ModSmith's plugin inspector and record reader before installation.
//!
//! User rules JSON schema (optional file, default lookup:
//! `<store>/state/itemsort_rules.json`, then
//! `~/.local/share/modsmith/itemsort_rules.json`):
//! ```json
//! {
//!   "rules": [
//!     {
//!       "record_types": ["WEAP"],
//!       "edid_contains": ["katana"],
//!       "name_contains": ["katana"],
//!       "keywords_any": ["WeaponTypeMelee"],
//!       "any_contains": ["katana", "wakizashi"],
//!       "tag": "Sword"
//!     }
//!   ]
//! }
//! ```
//! All specified match fields must match (AND). Arrays are OR within a field.
//! `edid_contains`, `name_contains` and `keywords_any` are case-insensitive
//! substring matches against the record EDID, the stripped FULL name and the
//! resolved keyword editor IDs. `any_contains` matches any needle against the
//! EDID, stripped FULL name or any resolved keyword editor ID. User rules run
//! before built-in heuristics and the first matching rule wins. `tag` must be
//! a known FIS2 tag name.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use flate2::read::ZlibDecoder;
use serde::{Deserialize, Serialize};

use modsmith_core::games;
use modsmith_core::plugins::{self, PluginsSyncOptions};
use modsmith_core::records::{self, RawRecord};
use modsmith_core::store::{ModRecord, Store};

use crate::{StudioError, plugin};

/// Default display name of the generated store mod.
pub const DEFAULT_MOD_NAME: &str = "ModSmith Item Sorter";
/// Default output plugin filename inside `Data/`.
pub const DEFAULT_PLUGIN_NAME: &str = "ModSmith_ItemSorter.esp";
/// Own FallUI tag configuration XML filename (no FIS dependency).
pub const OWN_FALLUI_XML: &str = "ModSmith Item Sorter.xml";

const FLAG_COMPRESSED: u32 = 0x0004_0000;
const BASE_GAME_PLUGINS: [&str; 8] = [
    "Fallout4.esm",
    "DLCRobot.esm",
    "DLCworkshop01.esm",
    "DLCCoast.esm",
    "DLCworkshop02.esm",
    "DLCworkshop03.esm",
    "DLCNukaWorld.esm",
    "DLCUltraHighResolution.esm",
];
const SUPPORTED_SIGNATURES: [&str; 8] = [
    "ALCH", "AMMO", "ARMO", "BOOK", "KEYM", "MISC", "NOTE", "WEAP",
];

/// Built-in FallUI Item Sorter (FIS2) tag keywords. Used for validation and to
/// keep all built-in heuristics on real tag names. An installed FIS XML in the
/// game Data directory is overlaid at runtime when present.
pub const FIS2_TAGS: [&str; 241] = [
    "Unique", "Unarmed", "MeleeOneHand", "MeleeTwoHand", "BoxingGlove", "Gauntlet",
    "PowerFist", "Knuckles", "Melee", "BaseballBat", "SuperSledge", "TireIron",
    "WalkingCane", "PoolCue", "RollingPin", "LeadPipe", "Baton", "PipeWrench", "Board",
    "PaddleBall", "CombatKnife", "SwitchBlade", "Shish", "Sword", "RevDword", "Machete",
    "Ripper", "Axe", "PoleHook", "Pistol", "10mm", "TheDeliverer", "44P",
    "InstitutePistol", "PipeRevolver", "LaserPistol", "PlasmaPistol", "AlienGun",
    "FlareGun", "ThirstZapper", "AcidSoaker", "Gamma", "Rifle", "Cryo", "Syringer",
    "PipeRifle", "Leveraction", "InstituteRifle", "HuntingRifle", "Railway", "GaussRifle",
    "LaserRifle", "PlasmaRifle", "RadiumRifle", "HarpoonGun", "LaserMusket",
    "HandmadeRifle", "CombatRifle", "AssaultRifle", "Shotgun", "DoubleShotgun", "SMB",
    "Minigun", "Gatling", "JunkJet", "Cannon", "Flamethrower", "Rocketlauncher", "Fatman",
    "Ranged", "Grenade", "GrenadeCryo", "GrenadePlasma", "GrenadePulse", "Molotov", "Mine",
    "MineCryo", "MinePlasma", "MinePulse", "MineBottlecap", "Trap", "Clothes", "Hat", "Cap",
    "Bandana", "Eyes", "Mask", "GasMask", "FullGasMask", "Neck", "Ring", "Gloves",
    "Underwear", "FullOutfit", "Dress", "ProtectionSuit", "Jetpack", "FullHelm", "Helm",
    "Armor", "Holster", "Pack", "FullArmor", "VaultSuit", "SetRaider", "SetLeather",
    "SetMetal", "SetMarine", "SetDCGuard", "SetSynth", "SetCombat", "SetCustom", "SetRobot",
    "ArmL", "ArmR", "Torso", "LegL", "LegR", "PowerHelm", "PowerArmL", "PowerArmR",
    "PowerTorso", "PowerLegL", "PowerLegR", "PA_Raider", "T45", "T51", "T60", "X01",
    "PowerArmor", "NonHuman", "SuperMutant", "Food", "RadFood", "Soup", "Stew", "Steak",
    "FoodStick", "Meat", "Vegetables", "Leaf", "Shroom", "Cake", "Boxed", "Canned", "Drink",
    "Nuka", "Liquor", "Beer", "Aid", "Chem", "Stimpak", "MedPills", "RadX", "MedSyringe",
    "MedSyringeGreen", "MedSyringeOrange", "MedInhalor", "MedRobot", "MedPackRed",
    "RadAway", "DrugPills", "DrugPillsBlue", "DrugPillsPurple", "DrugPillsOrange",
    "DrugSyringe", "DrugSyringeRed", "DrugSyringeOrange", "DrugSyringePurple",
    "DrugInhalor", "StealthBoy", "SyringerDart", "Camping", "Pipboy", "Lockpick",
    "PerkBobblehead", "PerkMag", "Collectible", "Valuable", "Note", "NotePubOcc",
    "NoteMisc", "Password", "Holotape", "HolotapeT", "HolotapeV", "HolotapeP", "Game",
    "Key", "Passcard", "Other", "OtherALCH", "Currency", "Resource", "Scrap", "Bottle",
    "Trash", "Mod", "Settings", "Device", "AmmoCaliber", "AmmoShells", "AmmoEnergy", "Ammo",
    "AmmoCannon", "AmmoMissile", "FusionCore", "Brotherhood", "Minutemen", "Institute",
    "Railroad", "VaultTec", "Companion", "Quest", "MainQuest", "DiamondCity", "Goodneighbor",
    "Cabot", "Robot", "FarHarbor", "Acadia", "Atom", "Harbor", "NukaWorld", "Raid", "Radio",
    "SilverShroud", "Warning", "Military", "Distress", "Skylane", "Fire", "SkullCowboy",
    "Atom2", "Anarchy", "Energy", "StarOutline", "Defense2", "Biohazard", "Water", "Water2",
];

/// Options for [`sort_profile`].
#[derive(Debug, Clone, Default)]
pub struct ItemSortOptions {
    /// Analyze and validate the generated plugin in a temporary directory, but
    /// never write to the store or change the profile.
    pub dry_run: bool,
    /// Keep the existing FallUI item sorter config (for example FIS) instead of
    /// generating and selecting ModSmith's own FallUI tag configuration.
    pub keep_fis: bool,
    /// Explicit JSON rules file. When `None`, the default rule paths are
    /// checked if they exist.
    pub rules_path: Option<PathBuf>,
    /// Install the generated plugin as a store mod in category `PATCHES` when
    /// not a dry run.
    pub install_mod: bool,
    /// Enable and move the installed patch mod last in the profile.
    pub enable_in_profile: bool,
    /// Store mod display name (default [`DEFAULT_MOD_NAME`]).
    pub output_name: Option<String>,
    /// Optional Fallout 4 install directory or Data directory override.
    pub game_path: Option<PathBuf>,
    /// Optional Proton/Wine prefix override for `Plugins.txt`.
    pub prefix_path: Option<PathBuf>,
}

/// One skipped or unmatched item example (capped at 50 entries in the report).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UnmatchedExample {
    pub signature: String,
    pub key: String,
    pub editor_id: Option<String>,
    pub name: Option<String>,
    pub reason: String,
}

/// Serializable report returned by [`sort_profile`].
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ItemSortReport {
    pub profile: String,
    pub dry_run: bool,
    pub mod_id: Option<String>,
    pub mod_name: Option<String>,
    /// Total record headers scanned across active plugins.
    pub records_scanned: usize,
    /// Relevant item records (`ALCH`/`AMMO`/`ARMO`/`BOOK`/`KEYM`/`MISC`/`NOTE`/`WEAP`)
    /// seen across all active plugins before last-wins resolution.
    pub item_records_scanned: usize,
    /// Unique winning item records after canonical FormID last-wins resolution.
    pub unique_items: usize,
    /// Item records tagged and written into the output plugin.
    pub items_tagged: usize,
    /// Count of written records per FIS2 tag.
    pub tags: BTreeMap<String, usize>,
    /// Count of skipped winning records per reason.
    pub skipped: BTreeMap<String, usize>,
    /// Winning WEAP/ARMO records whose INRD subrecord was removed.
    pub innr_removed: usize,
    pub warnings: Vec<String>,
    pub unmatched_examples: Vec<UnmatchedExample>,
    /// Output plugin filename (e.g. `ModSmith_ItemSorter.esp`), if one was built.
    pub output_plugin: Option<String>,
    /// Size in bytes of the generated plugin.
    pub output_bytes: usize,
    pub masters: Vec<String>,
    pub enabled: bool,
    /// Rules file actually loaded, if any.
    pub rules_source: Option<String>,
    /// `built-in` or `built-in + <path>` when an installed FIS XML was overlaid.
    pub fis_tags_source: String,
    /// Own FallUI tag configuration installed/selected for this build.
    pub fallui_config: Option<String>,
    pub limitations: Vec<String>,
}

/// Result of listing supported FIS2 tags.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ItemSortTagList {
    pub count: usize,
    pub source: String,
    pub warnings: Vec<String>,
    pub tags: Vec<String>,
}

/// One user rule. All specified fields are AND; arrays are OR within a field.
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct ItemSortRule {
    #[serde(default)]
    pub record_types: Vec<String>,
    #[serde(default)]
    pub edid_contains: Vec<String>,
    #[serde(default)]
    pub name_contains: Vec<String>,
    #[serde(default)]
    pub keywords_any: Vec<String>,
    /// Any case-insensitive substring match against EDID, stripped FULL name
    /// or resolved keyword EDIDs.
    #[serde(default)]
    pub any_contains: Vec<String>,
    pub tag: String,
}

/// Top-level user rules file schema.
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct ItemSortRulesFile {
    #[serde(default)]
    pub rules: Vec<ItemSortRule>,
    /// Plugin filenames whose winning item records must not be overridden by
    /// the sorter (for example script-heavy workshop mods such as cVc).
    #[serde(default)]
    pub excluded_plugins: Vec<String>,
}

/// List FIS2 tags known to the sorter (built-ins plus installed FIS XML tags).
pub fn supported_tags(game_path: Option<&Path>) -> Result<ItemSortTagList, StudioError> {
    let data_dir = games::detect_fo4(game_path)
        .map_err(|error| StudioError::Invalid(error.to_string()))?
        .map(|install| PathBuf::from(install.data_dir));
    let tags = FisTags::load(data_dir.as_deref());
    let mut names: Vec<String> = tags.canonical.values().cloned().collect();
    names.sort_by_key(|name| name.to_ascii_lowercase());
    Ok(ItemSortTagList {
        count: names.len(),
        source: tags.source.clone(),
        warnings: tags.warnings.clone(),
        tags: names,
    })
}

/// Tag all relevant winning item records of a Fallout 4 profile and optionally
/// install/enable the generated patch as a `PATCHES` store mod.
pub fn sort_profile(
    store: &Store,
    profile: &str,
    options: &ItemSortOptions,
) -> Result<ItemSortReport, StudioError> {
    let profile_record = store
        .load_profile(profile)
        .map_err(|error| StudioError::Invalid(error.to_string()))?;
    if profile_record.game != "fo4" {
        return Err(StudioError::Invalid(format!(
            "item sorter is Fallout 4 only (profile '{}' is '{}')",
            profile, profile_record.game
        )));
    }

    let sync = plugins::sync_plugins_with_options(
        store,
        profile,
        options.game_path.as_deref(),
        options.prefix_path.as_deref(),
        true,
        &PluginsSyncOptions::default(),
    )
    .map_err(|error| StudioError::Invalid(error.to_string()))?;
    let install = games::detect_fo4(options.game_path.as_deref())
        .map_err(|error| StudioError::Invalid(error.to_string()))?
        .ok_or_else(|| StudioError::Invalid("Fallout 4 install not found".to_owned()))?;
    let data_dir = PathBuf::from(&install.data_dir);

    let mut warnings = Vec::new();
    let (sources, mut source_warnings) = resolve_active_sources(
        &data_dir,
        &sync.cc_plugins,
        &sync.final_lines,
        DEFAULT_PLUGIN_NAME,
    )?;
    warnings.append(&mut source_warnings);

    let tags = FisTags::load(Some(&data_dir));
    warnings.extend(tags.warnings.iter().cloned());
    let (rules, excluded_plugins, rules_source) =
        load_rules(store, options.rules_path.as_deref(), &tags)?;

    let build = build_sorted_plugin(
        &sources,
        &rules,
        &excluded_plugins,
        &tags,
        DEFAULT_PLUGIN_NAME,
        &data_dir,
    )?;
    warnings.extend(build.warnings.iter().cloned());

    let mod_name = options
        .output_name
        .as_deref()
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .unwrap_or(DEFAULT_MOD_NAME)
        .to_owned();

    let mut report = ItemSortReport {
        profile: profile.to_owned(),
        dry_run: options.dry_run,
        mod_id: None,
        mod_name: None,
        records_scanned: build.records_scanned,
        item_records_scanned: build.item_records_scanned,
        unique_items: build.unique_items,
        items_tagged: build.items_tagged,
        tags: build.tags.clone(),
        skipped: build.skipped.clone(),
        innr_removed: build.innr_removed,
        warnings,
        unmatched_examples: build.unmatched_examples.clone(),
        output_plugin: None,
        output_bytes: 0,
        masters: build.masters.clone(),
        enabled: false,
        rules_source,
        fis_tags_source: tags.source.clone(),
        fallui_config: None,
        limitations: limitations(),
    };

    if build.items_tagged == 0 {
        report
            .warnings
            .push("no items were tagged; no plugin was written or installed".to_owned());
        return Ok(report);
    }

    let temp_dir = std::env::temp_dir().join(format!(
        "modsmith-itemsort-{}-{}",
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|duration| duration.as_nanos())
            .unwrap_or(0)
    ));
    std::fs::create_dir_all(&temp_dir)?;
    let temp_plugin = temp_dir.join(DEFAULT_PLUGIN_NAME);

    let outcome = (|| -> Result<(usize, Option<ModRecord>, bool), StudioError> {
        std::fs::write(&temp_plugin, &build.bytes)?;
        validate_output_plugin(&temp_plugin, &build.masters, build.items_tagged, &build.tags)?;
        if options.dry_run {
            return Ok((build.bytes.len(), None, false));
        }
        if !options.install_mod {
            return Ok((build.bytes.len(), None, false));
        }

        let zip_path = temp_dir.join("itemsort.zip");
        let file = std::fs::File::create(&zip_path)?;
        let mut writer = zip::ZipWriter::new(file);
        let zip_options = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Deflated);
        writer
            .start_file(format!("Data/{DEFAULT_PLUGIN_NAME}"), zip_options)
            .map_err(|error| StudioError::Io(format!("zip error: {error}")))?;
        let mut source = std::fs::File::open(&temp_plugin)?;
        std::io::copy(&mut source, &mut writer)
            .map_err(|error| StudioError::Io(format!("zip error: {error}")))?;
        if !options.keep_fis {
            let (tag_xml, categories_xml) = own_fallui_xml();
            for (path, contents) in [
                (format!("Data/Interface/ItemSorter/{OWN_FALLUI_XML}"), tag_xml),
                (
                    "Data/Interface/ItemSorter/ModSmith/ModSmith Categories.xml".to_owned(),
                    categories_xml,
                ),
                (
                    "Data/Interface/ItemSorter/ModSmith/Translation/ModSmithCategories_en.txt".to_owned(),
                    "$ModSmithItemSorter\tModSmith Item Sorter\n".to_owned(),
                ),
            ] {
                writer
                    .start_file(path, zip_options)
                    .map_err(|error| StudioError::Io(format!("zip error: {error}")))?;
                writer
                    .write_all(contents.as_bytes())
                    .map_err(|error| StudioError::Io(format!("zip error: {error}")))?;
            }
        }
        writer
            .finish()
            .map_err(|error| StudioError::Io(format!("zip finish error: {error}")))?;

        // Rebuilding the sorter must update the existing store mod instead
        // of creating a new content-addressed duplicate on every run.
        let existing = store
            .list_mods()
            .map_err(|error| StudioError::Invalid(error.to_string()))?
            .into_iter()
            .find(|record| {
                record.name.eq_ignore_ascii_case(&mod_name)
                    && record.files.iter().any(|file| {
                        file.path
                            .replace('\\', "/")
                            .to_ascii_lowercase()
                            .ends_with(&DEFAULT_PLUGIN_NAME.to_ascii_lowercase())
                    })
            });
        let record = if let Some(existing) = existing {
            store
                .replace_mod_from_archive(&existing.id, &zip_path, None, None)
                .map_err(|error| StudioError::Invalid(error.to_string()))?
        } else {
            let outcome = store
                .add_archive(&zip_path, Some(&mod_name))
                .map_err(|error| StudioError::Invalid(error.to_string()))?;
            store
                .set_category(&outcome.record.id, Some("PATCHES"))
                .map_err(|error| StudioError::Invalid(error.to_string()))?
        };
        let mut enabled = store
            .load_profile(profile)
            .map_err(|error| StudioError::Invalid(error.to_string()))?
            .mods
            .iter()
            .any(|id| id == &record.id);
        if options.enable_in_profile {
            store
                .enable_mod_last(profile, &record.id)
                .map_err(|error| StudioError::Invalid(error.to_string()))?;
            enabled = true;
        }
        let fallui_selected = if !options.keep_fis {
            match select_own_fallui_config(&data_dir) {
                Ok(Some(path)) => {
                    report.fallui_config = Some(path);
                    true
                }
                Ok(None) => {
                    report.warnings.push(format!(
                        "FallUI.ini not found under {}; own tag XML installed but not selected",
                        data_dir.join("MCM/Settings").display()
                    ));
                    true
                }
                Err(error) => {
                    report.warnings.push(format!("could not update FallUI.ini: {error}"));
                    false
                }
            }
        } else {
            false
        };
        if fallui_selected && report.fallui_config.is_none() {
            report.fallui_config = Some(format!("Data/Interface/ItemSorter/{OWN_FALLUI_XML}"));
        }
        Ok((build.bytes.len(), Some(record), enabled))
    })();
    let _ = std::fs::remove_dir_all(&temp_dir);
    let (bytes_len, installed_record, enabled) = outcome?;

    report.output_plugin = Some(DEFAULT_PLUGIN_NAME.to_owned());
    report.output_bytes = bytes_len;
    if let Some(record) = installed_record {
        report.mod_id = Some(record.id);
        report.mod_name = Some(record.name);
        report.enabled = enabled;
    } else if !options.dry_run {
        report.warnings.push(
            "plugin was built and validated but not installed (install_mod=false)".to_owned(),
        );
    }
    Ok(report)
}

fn limitations() -> Vec<String> {
    vec![
        "INRD (instance naming rules) is removed from tagged WEAP/ARMO records; INNR records/subrecords are not rewritten (no INNR rewrite yet)".to_owned(),
        "Built-in heuristics are approximate: they use EDID, stripped FULL name and resolved KYWD keyword EDIDs, not full record semantics".to_owned(),
        "Winning records from light plugins (ESL flagged) and records whose FormID owner cannot be safely remapped are skipped and reported".to_owned(),
        "Only the record FormID, KWDA keyword arrays and aligned plain FormID references to shifted master slots are remapped".to_owned(),
        "No in-game test is performed; the output plugin is validated with ModSmith's plugin inspector and record reader before installation".to_owned(),
    ]
}

// ---------------------------------------------------------------------------
// FIS2 tags and user rules
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
struct FisTags {
    canonical: BTreeMap<String, String>,
    source: String,
    warnings: Vec<String>,
}

impl FisTags {
    fn load(data_dir: Option<&Path>) -> Self {
        let mut canonical = BTreeMap::new();
        for tag in FIS2_TAGS {
            canonical.insert(tag.to_ascii_lowercase(), tag.to_owned());
        }
        let mut source = "built-in".to_owned();
        let mut warnings = Vec::new();
        if let Some(data_dir) = data_dir
            && let Some(path) = find_fis_xml(data_dir)
        {
            match crate::read_text_lossy(&path) {
                Ok(text) => match roxmltree::Document::parse(&text) {
                    Ok(document) => {
                        let mut found = 0usize;
                        for node in document.descendants() {
                            if node.is_element()
                                && node.tag_name().name() == "tag"
                                && let Some(keyword) = node.attribute("keyword")
                            {
                                let keyword = keyword.trim();
                                if !keyword.is_empty() {
                                    canonical
                                        .entry(keyword.to_ascii_lowercase())
                                        .or_insert_with(|| keyword.to_owned());
                                    found += 1;
                                }
                            }
                        }
                        if found > 0 {
                            source = format!("built-in + {}", path.display());
                        } else {
                            warnings.push(format!(
                                "FIS tag XML '{}' contained no <tag keyword=...> entries; using built-in tags",
                                path.display()
                            ));
                        }
                    }
                    Err(error) => warnings.push(format!(
                        "could not parse FIS tag XML '{}': {error}; using built-in tags",
                        path.display()
                    )),
                },
                Err(error) => warnings.push(format!(
                    "could not read FIS tag XML '{}': {error}; using built-in tags",
                    path.display()
                )),
            }
        }
        Self {
            canonical,
            source,
            warnings,
        }
    }

    fn canonical(&self, tag: &str) -> Option<&str> {
        self.canonical
            .get(&tag.trim().to_ascii_lowercase())
            .map(String::as_str)
    }
}

fn find_fis_xml(data_dir: &Path) -> Option<PathBuf> {
    let interface = find_dir_ci(data_dir, "Interface")?;
    let item_sorter = find_dir_ci(&interface, "ItemSorter")?;
    let mut candidates = Vec::new();
    for entry in std::fs::read_dir(&item_sorter).ok()?.flatten() {
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        let Some(name) = path.file_name().and_then(|name| name.to_str()) else {
            continue;
        };
        let lower = name.to_ascii_lowercase();
        if lower.ends_with(".xml")
            && (lower.contains("fallui item sorter") || lower.starts_with("fis"))
        {
            candidates.push((lower, path));
        }
    }
    candidates.sort_by(|left, right| left.0.cmp(&right.0));
    candidates.into_iter().next().map(|(_, path)| path)
}

fn find_dir_ci(parent: &Path, wanted: &str) -> Option<PathBuf> {
    for entry in std::fs::read_dir(parent).ok()?.flatten() {
        let path = entry.path();
        if path.is_dir()
            && path
                .file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| name.eq_ignore_ascii_case(wanted))
        {
            return Some(path);
        }
    }
    None
}

fn default_rules_candidates(store: &Store) -> Vec<PathBuf> {
    let mut candidates = vec![store.root().join("state").join("itemsort_rules.json")];
    if let Some(home) = std::env::var_os("HOME") {
        candidates.push(
            PathBuf::from(home)
                .join(".local")
                .join("share")
                .join("modsmith")
                .join("itemsort_rules.json"),
        );
    }
    candidates
}

/// Path of the store-local user rules file edited by the GUI.
pub fn user_rules_path(store: &Store) -> PathBuf {
    store.root().join("state").join("itemsort_rules.json")
}

fn read_rules_file(path: &Path) -> Result<ItemSortRulesFile, StudioError> {
    if !path.is_file() {
        return Ok(ItemSortRulesFile::default());
    }
    let text = std::fs::read_to_string(path).map_err(|error| {
        StudioError::Invalid(format!("cannot read rules file '{}': {error}", path.display()))
    })?;
    serde_json::from_str(&text).map_err(|error| {
        StudioError::Invalid(format!("invalid rules JSON in '{}': {error}", path.display()))
    })
}

/// Read the store-local user rules file (empty when it does not exist yet).
pub fn read_user_rules(store: &Store) -> Result<Vec<ItemSortRule>, StudioError> {
    Ok(read_rules_file(&user_rules_path(store))?.rules)
}

/// Validate and append one user rule to the store-local rules file.
pub fn add_user_rule(store: &Store, rule: ItemSortRule) -> Result<(PathBuf, usize), StudioError> {
    let mut rule = rule;
    let supported = SUPPORTED_SIGNATURES;
    let mut tags: Vec<String> = FIS2_TAGS.iter().map(|tag| (*tag).to_owned()).collect();
    tags.sort_by_key(|tag| tag.to_ascii_lowercase());
    let canonical_tag = tags
        .iter()
        .find(|tag| tag.eq_ignore_ascii_case(rule.tag.trim()))
        .cloned()
        .ok_or_else(|| {
            StudioError::Invalid(format!(
                "unknown FIS2 tag '{}' (use Itemsort tags/list to see supported tags)",
                rule.tag.trim()
            ))
        })?;
    rule.tag = canonical_tag;
    for record_type in &mut rule.record_types {
        *record_type = record_type.trim().to_ascii_uppercase();
        if !supported.contains(&record_type.as_str()) {
            return Err(StudioError::Invalid(format!(
                "unsupported record type '{record_type}' (supported: {})",
                supported.join(", ")
            )));
        }
    }
    rule.record_types.retain(|value| !value.is_empty());
    let fields: [(&str, &mut Vec<String>); 5] = [
        ("edid_contains", &mut rule.edid_contains),
        ("name_contains", &mut rule.name_contains),
        ("keywords_any", &mut rule.keywords_any),
        ("any_contains", &mut rule.any_contains),
        ("record_types", &mut rule.record_types),
    ];
    for (field, entries) in fields.into_iter().take(4) {
        let mut cleaned = Vec::new();
        for entry in entries.drain(..) {
            let entry = entry.trim();
            if entry.is_empty() {
                return Err(StudioError::Invalid(format!(
                    "rule field '{field}' contains an empty entry"
                )));
            }
            cleaned.push(entry.to_owned());
        }
        *entries = cleaned;
    }
    if rule.record_types.is_empty()
        && rule.edid_contains.is_empty()
        && rule.name_contains.is_empty()
        && rule.keywords_any.is_empty()
        && rule.any_contains.is_empty()
    {
        return Err(StudioError::Invalid(
            "rule has no match criteria (add record types or keyword/text matches)".to_owned(),
        ));
    }
    let path = user_rules_path(store);
    let mut file = read_rules_file(&path)?;
    file.rules.push(rule);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let payload = serde_json::to_vec_pretty(&file)
        .map_err(|error| StudioError::Invalid(format!("cannot serialize rules: {error}")))?;
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, payload)?;
    std::fs::rename(&tmp, &path)?;
    Ok((path, file.rules.len()))
}

type LoadedRules = (Vec<ItemSortRule>, Vec<String>, Option<String>);

fn load_rules(
    store: &Store,
    explicit: Option<&Path>,
    tags: &FisTags,
) -> Result<LoadedRules, StudioError> {
    let selected = match explicit {
        Some(path) => Some((path.to_path_buf(), true)),
        None => default_rules_candidates(store)
            .into_iter()
            .find(|path| path.is_file())
            .map(|path| (path, false)),
    };
    let Some((path, required)) = selected else {
        return Ok((Vec::new(), Vec::new(), None));
    };
    if required && !path.is_file() {
        return Err(StudioError::Invalid(format!(
            "rules file not found: {}",
            path.display()
        )));
    }
    let text = std::fs::read_to_string(&path).map_err(|error| {
        StudioError::Invalid(format!("cannot read rules file '{}': {error}", path.display()))
    })?;
    let parsed: ItemSortRulesFile = serde_json::from_str(&text).map_err(|error| {
        StudioError::Invalid(format!(
            "invalid rules JSON in '{}': {error} (expected {{\"rules\":[{{\"record_types\":[\"WEAP\"],\"name_contains\":[\"word\"],\"tag\":\"Tag\"}}]}})",
            path.display()
        ))
    })?;
    let rules = validate_rules(parsed.rules, tags, &path.display().to_string())?;
    let mut excluded_plugins = Vec::new();
    for plugin in parsed.excluded_plugins {
        let plugin = plugin.trim();
        if !plugin.is_empty()
            && !excluded_plugins
                .iter()
                .any(|existing: &String| existing.eq_ignore_ascii_case(plugin))
        {
            excluded_plugins.push(plugin.to_owned());
        }
    }
    Ok((rules, excluded_plugins, Some(path.display().to_string())))
}

fn clean_rule_entries(
    entries: &mut Vec<String>,
    rule_index: usize,
    field: &str,
    source: &str,
) -> Result<(), StudioError> {
    let mut cleaned = Vec::with_capacity(entries.len());
    for entry in entries.drain(..) {
        let trimmed = entry.trim();
        if trimmed.is_empty() {
            return Err(StudioError::Invalid(format!(
                "rules file '{source}' rule {rule_index} has an empty '{field}' entry"
            )));
        }
        cleaned.push(trimmed.to_owned());
    }
    *entries = cleaned;
    Ok(())
}

fn validate_rules(
    mut rules: Vec<ItemSortRule>,
    tags: &FisTags,
    source: &str,
) -> Result<Vec<ItemSortRule>, StudioError> {
    for (index, rule) in rules.iter_mut().enumerate() {
        let number = index + 1;
        clean_rule_entries(&mut rule.record_types, number, "record_types", source)?;
        clean_rule_entries(&mut rule.edid_contains, number, "edid_contains", source)?;
        clean_rule_entries(&mut rule.name_contains, number, "name_contains", source)?;
        clean_rule_entries(&mut rule.keywords_any, number, "keywords_any", source)?;
        clean_rule_entries(&mut rule.any_contains, number, "any_contains", source)?;
        for record_type in &mut rule.record_types {
            *record_type = record_type.to_ascii_uppercase();
            if !SUPPORTED_SIGNATURES.contains(&record_type.as_str()) {
                return Err(StudioError::Invalid(format!(
                    "rules file '{source}' rule {number} has unsupported record type '{record_type}' (supported: {})",
                    SUPPORTED_SIGNATURES.join(", ")
                )));
            }
        }
        let tag = rule.tag.trim();
        if tag.is_empty() {
            return Err(StudioError::Invalid(format!(
                "rules file '{source}' rule {number} is missing 'tag'"
            )));
        }
        let canonical = tags.canonical(tag).ok_or_else(|| {
            StudioError::Invalid(format!(
                "rules file '{source}' rule {number} uses unknown FIS2 tag '{tag}' (see `modsmith itemsort tags`)"
            ))
        })?;
        rule.tag = canonical.to_owned();
        if rule.record_types.is_empty()
            && rule.edid_contains.is_empty()
            && rule.name_contains.is_empty()
            && rule.keywords_any.is_empty()
            && rule.any_contains.is_empty()
        {
            return Err(StudioError::Invalid(format!(
                "rules file '{source}' rule {number} has no match criteria (add record_types, edid_contains, name_contains, keywords_any or any_contains)"
            )));
        }
    }
    Ok(rules)
}

fn rule_matches(
    rule: &ItemSortRule,
    signature: &str,
    editor_id: &str,
    base_name: &str,
    keywords: &[String],
) -> bool {
    if !rule.record_types.is_empty()
        && !rule
            .record_types
            .iter()
            .any(|record_type| record_type.eq_ignore_ascii_case(signature))
    {
        return false;
    }
    let edid_lower = editor_id.to_ascii_lowercase();
    if !rule.edid_contains.is_empty()
        && !rule
            .edid_contains
            .iter()
            .any(|needle| edid_lower.contains(&needle.to_ascii_lowercase()))
    {
        return false;
    }
    let name_lower = base_name.to_ascii_lowercase();
    if !rule.name_contains.is_empty()
        && !rule
            .name_contains
            .iter()
            .any(|needle| name_lower.contains(&needle.to_ascii_lowercase()))
    {
        return false;
    }
    if !rule.keywords_any.is_empty() {
        let keyword_lowers: Vec<String> = keywords
            .iter()
            .map(|keyword| keyword.to_ascii_lowercase())
            .collect();
        let matched = rule.keywords_any.iter().any(|needle| {
            let needle = needle.to_ascii_lowercase();
            keyword_lowers.iter().any(|keyword| keyword.contains(&needle))
        });
        if !matched {
            return false;
        }
    }
    if !rule.any_contains.is_empty() {
        let keywords_lower: Vec<String> = keywords
            .iter()
            .map(|keyword| keyword.to_ascii_lowercase())
            .collect();
        let matched = rule.any_contains.iter().any(|needle| {
            let needle = needle.to_ascii_lowercase();
            edid_lower.contains(&needle)
                || name_lower.contains(&needle)
                || keywords_lower.iter().any(|keyword| keyword.contains(&needle))
        });
        if !matched {
            return false;
        }
    }
    true
}

fn match_user_rules<'a>(
    rules: &'a [ItemSortRule],
    signature: &str,
    editor_id: &str,
    base_name: &str,
    keywords: &[String],
) -> Option<&'a str> {
    rules
        .iter()
        .find(|rule| rule_matches(rule, signature, editor_id, base_name, keywords))
        .map(|rule| rule.tag.as_str())
}

// ---------------------------------------------------------------------------
// String tag handling
// ---------------------------------------------------------------------------

/// Strip one or more leading `[Tag]` prefixes from a display name and return
/// the remaining trimmed base name. Existing tags are removed so the output
/// never becomes `[X][Tag] Name`.
pub fn strip_tag_prefixes(name: &str) -> String {
    let mut rest = name.trim();
    while let Some(after_open) = rest.strip_prefix('[') {
        let Some(close) = after_open.find(']') else {
            break;
        };
        let tag = &after_open[..close];
        if tag.is_empty() || tag.len() > 64 || tag.contains('[') {
            break;
        }
        let after = after_open[close + 1..].trim_start();
        if after.is_empty() {
            break;
        }
        // Only treat a bracketed prefix as a tag when something follows it;
        // strings like "[REDACTED]" keep their text.
        rest = after;
    }
    rest.trim().to_owned()
}

// ---------------------------------------------------------------------------
// Active plugin source resolution
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
struct ActiveSource {
    name: String,
    path: PathBuf,
    order: usize,
    masters: Vec<String>,
    is_light: bool,
    localized: bool,
}

fn is_plugin_filename(name: &str) -> bool {
    Path::new(name)
        .extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| {
            extension.eq_ignore_ascii_case("esp")
                || extension.eq_ignore_ascii_case("esm")
                || extension.eq_ignore_ascii_case("esl")
        })
}

fn resolve_active_sources(
    data_dir: &Path,
    cc_plugins: &[String],
    final_lines: &[String],
    output_plugin: &str,
) -> Result<(Vec<ActiveSource>, Vec<String>), StudioError> {
    let mut available: HashMap<String, (String, PathBuf)> = HashMap::new();
    if let Ok(entries) = std::fs::read_dir(data_dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            if !path.is_file() {
                continue;
            }
            let Some(name) = path.file_name().and_then(|name| name.to_str()) else {
                continue;
            };
            if !is_plugin_filename(name) {
                continue;
            }
            available.insert(name.to_ascii_lowercase(), (name.to_owned(), path));
        }
    }

    let mut active: Vec<(String, PathBuf)> = Vec::new();
    let mut warnings = Vec::new();
    let push_active = |wanted: &str, active: &mut Vec<(String, PathBuf)>, warnings: &mut Vec<String>| {
        let wanted = wanted.trim();
        if wanted.is_empty() {
            return;
        }
        if active
            .iter()
            .any(|(name, _)| name.eq_ignore_ascii_case(wanted))
        {
            return;
        }
        if wanted.eq_ignore_ascii_case(output_plugin) {
            let warning = format!(
                "ignored active plugin '{wanted}' because it is the output plugin filename"
            );
            if !warnings.contains(&warning) {
                warnings.push(warning);
            }
            return;
        }
        if let Some((actual, path)) = available.get(&wanted.to_ascii_lowercase()) {
            active.push((actual.clone(), path.clone()));
        } else {
            let warning = format!(
                "active plugin '{wanted}' was not found in {}",
                data_dir.display()
            );
            if !warnings.contains(&warning) {
                warnings.push(warning);
            }
        }
    };
    for base in BASE_GAME_PLUGINS {
        push_active(base, &mut active, &mut warnings);
    }
    for cc in cc_plugins {
        push_active(cc, &mut active, &mut warnings);
    }
    for line in final_lines {
        let trimmed = line.trim();
        let Some(name) = trimmed.strip_prefix('*') else {
            continue;
        };
        let name = name.trim();
        if is_plugin_filename(name) {
            push_active(name, &mut active, &mut warnings);
        }
    }

    let mut sources = Vec::new();
    for (name, path) in active {
        match records::read_plugin_header(&path) {
            Ok(header) => {
                let esl_extension = path
                    .extension()
                    .and_then(|extension| extension.to_str())
                    .is_some_and(|extension| extension.eq_ignore_ascii_case("esl"));
                sources.push(ActiveSource {
                    name,
                    order: sources.len(),
                    masters: header.masters,
                    is_light: header.is_light || esl_extension,
                    localized: header.flags & 0x80 != 0,
                    path,
                });
            }
            Err(error) => warnings.push(format!(
                "skipped active plugin '{}': cannot read header: {error}",
                path.display()
            )),
        }
    }
    Ok((sources, warnings))
}

// ---------------------------------------------------------------------------
// Record scanning, keyword resolution and tagging
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
struct Winner {
    signature: String,
    source_index: usize,
    offset: u64,
    raw_form_id: u32,
    owner: String,
    key_low: u32,
    editor_id: Option<String>,
    full_name: Option<String>,
}

#[derive(Debug, Clone)]
struct Candidate {
    winner: Winner,
    source_index: usize,
    raw: RawRecord,
    tag: String,
    new_full_payload: Vec<u8>,
    has_inrd: bool,
}

struct BuiltPlugin {
    bytes: Vec<u8>,
    records_scanned: usize,
    item_records_scanned: usize,
    unique_items: usize,
    items_tagged: usize,
    tags: BTreeMap<String, usize>,
    skipped: BTreeMap<String, usize>,
    innr_removed: usize,
    warnings: Vec<String>,
    unmatched_examples: Vec<UnmatchedExample>,
    masters: Vec<String>,
}

fn canonical_ref(
    raw: u32,
    source_name: &str,
    masters: &[String],
    is_light: bool,
) -> Option<(String, u32)> {
    let high = (raw >> 24) as usize;
    let low = raw & 0x00FF_FFFF;
    if high == 0xFE {
        if is_light {
            Some((source_name.to_owned(), low))
        } else {
            None
        }
    } else if high < masters.len() {
        Some((masters[high].clone(), low))
    } else if high == masters.len() {
        Some((source_name.to_owned(), low))
    } else {
        None
    }
}

fn field_text(payload: &[u8]) -> String {
    let end = payload
        .iter()
        .position(|byte| *byte == 0)
        .unwrap_or(payload.len());
    records::decode_bethesda_string(&payload[..end])
}

fn raw_field_text(raw: &RawRecord, signature: &str) -> Option<String> {
    raw.fields
        .iter()
        .find(|field| field.signature == signature)
        .map(|field| field_text(&field.data))
        .filter(|text| !text.is_empty())
}

fn resolve_keyword(
    raw_id: u32,
    source: &ActiveSource,
    keyword_map: &HashMap<(String, u32), String>,
    light_keyword_low: &HashMap<u32, Option<String>>,
) -> Option<String> {
    let high = (raw_id >> 24) as usize;
    let low = raw_id & 0x00FF_FFFF;
    if let Some((owner, low)) = canonical_ref(raw_id, &source.name, &source.masters, source.is_light)
        && let Some(edid) = keyword_map.get(&(owner.to_ascii_lowercase(), low))
    {
        return Some(edid.clone());
    }
    if high == 0xFE && !source.is_light {
        return light_keyword_low.get(&low).and_then(Clone::clone);
    }
    None
}

fn bump(counter: &mut BTreeMap<String, usize>, reason: &str) {
    *counter.entry(reason.to_owned()).or_insert(0) += 1;
}

fn push_example(
    examples: &mut Vec<UnmatchedExample>,
    signature: &str,
    owner: &str,
    low: u32,
    editor_id: Option<&str>,
    name: Option<&str>,
    reason: &str,
) {
    if examples.len() >= 50 {
        return;
    }
    examples.push(UnmatchedExample {
        signature: signature.to_owned(),
        key: format!("{owner}:{low:06X}"),
        editor_id: editor_id.map(str::to_owned),
        name: name.map(str::to_owned),
        reason: reason.to_owned(),
    });
}

fn skip_winner(
    skipped: &mut BTreeMap<String, usize>,
    examples: &mut Vec<UnmatchedExample>,
    winner: &Winner,
    reason: &str,
    name: Option<&str>,
) {
    bump(skipped, reason);
    push_example(
        examples,
        &winner.signature,
        &winner.owner,
        winner.key_low,
        winner.editor_id.as_deref(),
        name,
        reason,
    );
}

fn plugin_excluded(name: &str, excluded_plugins: &[String]) -> bool {
    excluded_plugins
        .iter()
        .any(|plugin| plugin.eq_ignore_ascii_case(name))
}

fn build_sorted_plugin(
    sources: &[ActiveSource],
    rules: &[ItemSortRule],
    excluded_plugins: &[String],
    tags: &FisTags,
    output_plugin: &str,
    data_dir: &Path,
) -> Result<BuiltPlugin, StudioError> {
    let mut localized = LocalizedStrings::new(data_dir);
    let mut warnings = Vec::new();
    let mut skipped: BTreeMap<String, usize> = BTreeMap::new();
    let mut unmatched_examples = Vec::new();
    let mut records_scanned = 0usize;
    let mut item_records_scanned = 0usize;
    let mut unresolved_keywords = 0usize;
    let mut unencodable_names = 0usize;
    let mut keyword_map: HashMap<(String, u32), String> = HashMap::new();
    let mut light_keyword_low: HashMap<u32, Option<String>> = HashMap::new();
    let mut item_map: BTreeMap<(String, u32), Winner> = BTreeMap::new();

    for (source_index, source) in sources.iter().enumerate() {
        if source.name.eq_ignore_ascii_case(output_plugin) {
            continue;
        }
        let summaries = records::list_plugin_records(&source.path).map_err(|error| {
            StudioError::Invalid(format!("cannot read plugin '{}': {error}", source.name))
        })?;
        records_scanned += summaries.len();
        for summary in summaries {
            if summary.signature == "KYWD" {
                let raw = records::read_raw_record(&source.path, summary.offset).map_err(|error| {
                    StudioError::Invalid(format!(
                        "cannot read KYWD record in '{}': {error}",
                        source.name
                    ))
                })?;
                let Some(edid) = raw_field_text(&raw, "EDID").or(summary.editor_id) else {
                    continue;
                };
                let Some((owner, low)) = canonical_ref(
                    summary.raw_form_id,
                    &source.name,
                    &source.masters,
                    source.is_light,
                ) else {
                    continue;
                };
                let key = (owner.to_ascii_lowercase(), low);
                keyword_map.insert(key, edid.clone());
                if source.is_light {
                    match light_keyword_low.get(&low) {
                        Some(Some(existing)) if existing.eq_ignore_ascii_case(&edid) => {}
                        Some(_) => {
                            light_keyword_low.insert(low, None);
                        }
                        None => {
                            light_keyword_low.insert(low, Some(edid));
                        }
                    }
                }
                continue;
            }
            if !SUPPORTED_SIGNATURES.contains(&summary.signature.as_str()) {
                continue;
            }
            item_records_scanned += 1;
            match canonical_ref(
                summary.raw_form_id,
                &source.name,
                &source.masters,
                source.is_light,
            ) {
                Some((owner, low)) => {
                    item_map.insert(
                        (owner.to_ascii_lowercase(), low),
                        Winner {
                            signature: summary.signature.clone(),
                            source_index,
                            offset: summary.offset,
                            raw_form_id: summary.raw_form_id,
                            owner,
                            key_low: low,
                            editor_id: summary.editor_id.clone(),
                            full_name: summary.full_name.clone(),
                        },
                    );
                }
                None => {
                    bump(&mut skipped, "unsupported_formid_owner");
                    push_example(
                        &mut unmatched_examples,
                        &summary.signature,
                        &source.name,
                        summary.raw_form_id & 0x00FF_FFFF,
                        summary.editor_id.as_deref(),
                        summary.full_name.as_deref(),
                        "unsupported_formid_owner",
                    );
                }
            }
        }
    }

    let unique_items = item_map.len();
    let mut candidates: Vec<Candidate> = Vec::new();
    let mut light_owner_warned = false;

    let mut excluded_warned = false;
    for winner in item_map.values() {
        let source = &sources[winner.source_index];
        if plugin_excluded(&source.name, excluded_plugins)
            || plugin_excluded(&winner.owner, excluded_plugins)
        {
            if !excluded_warned {
                warnings.push(format!(
                    "winning item records from excluded plugin(s) are left untouched: {}",
                    excluded_plugins.join(", ")
                ));
                excluded_warned = true;
            }
            skip_winner(
                &mut skipped,
                &mut unmatched_examples,
                winner,
                "excluded_plugin",
                winner.full_name.as_deref(),
            );
            continue;
        }
        if source.is_light {
            skip_winner(
                &mut skipped,
                &mut unmatched_examples,
                winner,
                "light_plugin_source_unsupported",
                winner.full_name.as_deref(),
            );
            continue;
        }
        let owner_light = sources
            .iter()
            .find(|candidate| candidate.name.eq_ignore_ascii_case(&winner.owner))
            .is_some_and(|candidate| candidate.is_light);
        if owner_light {
            if !light_owner_warned {
                warnings.push(
                    "some winning item records are owned by light plugins (ESL); those records are skipped because a regular ESP cannot safely master a light plugin"
                        .to_owned(),
                );
                light_owner_warned = true;
            }
            skip_winner(
                &mut skipped,
                &mut unmatched_examples,
                winner,
                "light_plugin_owner_unsupported",
                winner.full_name.as_deref(),
            );
            continue;
        }

        let raw = match records::read_raw_record(&source.path, winner.offset) {
            Ok(raw) => raw,
            Err(error) => {
                warnings.push(format!(
                    "skipped {} {:#08X} in '{}': {error}",
                    winner.signature, winner.raw_form_id, source.name
                ));
                skip_winner(
                    &mut skipped,
                    &mut unmatched_examples,
                    winner,
                    "read_error",
                    winner.full_name.as_deref(),
                );
                continue;
            }
        };
        let editor_id = raw_field_text(&raw, "EDID").or_else(|| winner.editor_id.clone());
        let full_field = raw
            .fields
            .iter()
            .find(|field| field.signature == "FULL");
        let full_raw = match full_field {
            Some(field) => match localized.resolve(&source.name, source.localized, &field.data) {
                Some(text) => text,
                None => {
                    skip_winner(
                        &mut skipped,
                        &mut unmatched_examples,
                        winner,
                        if source.localized && field.data.len() == 4 {
                            "localized_string_missing"
                        } else {
                            "full_name_not_encodable"
                        },
                        editor_id.as_deref(),
                    );
                    continue;
                }
            },
            None => String::new(),
        };
        if full_raw.trim().is_empty() {
            skip_winner(
                &mut skipped,
                &mut unmatched_examples,
                winner,
                "missing_full_name",
                editor_id.as_deref(),
            );
            continue;
        }
        let base_name = strip_tag_prefixes(&full_raw);
        if base_name.is_empty() {
            skip_winner(
                &mut skipped,
                &mut unmatched_examples,
                winner,
                "empty_name_after_stripping",
                editor_id.as_deref(),
            );
            continue;
        }

        let mut keywords = Vec::new();
        let mut malformed_kwda = false;
        let mut unsupported_kwda = false;
        for field in raw.fields.iter().filter(|field| field.signature == "KWDA") {
            if !field.data.len().is_multiple_of(4) {
                malformed_kwda = true;
            }
            let (chunks, _) = field.data.as_chunks::<4>();
            for chunk in chunks {
                let raw_id = u32::from_le_bytes(*chunk);
                let high = (raw_id >> 24) as usize;
                if high == 0xFE && !source.is_light {
                    unsupported_kwda = true;
                }
                match resolve_keyword(raw_id, source, &keyword_map, &light_keyword_low) {
                    Some(keyword) => keywords.push(keyword),
                    None => unresolved_keywords += 1,
                }
            }
        }
        if malformed_kwda {
            warnings.push(format!(
                "{} {} ({}) has a malformed KWDA array (length not divisible by 4); extra bytes ignored",
                winner.signature,
                winner.owner,
                editor_id.as_deref().unwrap_or("?")
            ));
        }
        if unsupported_kwda {
            skip_winner(
                &mut skipped,
                &mut unmatched_examples,
                winner,
                "unsupported_keyword_formid",
                editor_id.as_deref(),
            );
            continue;
        }

        let edid = editor_id.as_deref().unwrap_or("");
        let chosen = match_user_rules(rules, &winner.signature, edid, &base_name, &keywords)
            .unwrap_or_else(|| builtin_tag(&winner.signature, edid, &base_name, &keywords));
        let tag = match tags.canonical(chosen) {
            Some(canonical) => canonical.to_owned(),
            None => {
                warnings.push(format!(
                    "heuristic produced unknown FIS2 tag '{chosen}' for {} '{}'; using safe fallback '{}'",
                    winner.signature,
                    edid,
                    fallback_tag(&winner.signature)
                ));
                fallback_tag(&winner.signature).to_owned()
            }
        };
        let new_full_text = format!("[{tag}] {base_name}");
        let mut new_full_payload = match records::encode_bethesda_string(&new_full_text) {
            Ok(bytes) => bytes,
            Err(_ch) => {
                unencodable_names += 1;
                skip_winner(
                    &mut skipped,
                    &mut unmatched_examples,
                    winner,
                    "full_name_not_encodable",
                    Some(&base_name),
                );
                continue;
            }
        };
        new_full_payload.push(0);
        let has_inrd = matches!(winner.signature.as_str(), "WEAP" | "ARMO")
            && raw.fields.iter().any(|field| field.signature == "INRD");
        if full_raw.trim() == new_full_text && !has_inrd {
            skip_winner(
                &mut skipped,
                &mut unmatched_examples,
                winner,
                "already_tagged",
                Some(&base_name),
            );
            continue;
        }
        candidates.push(Candidate {
            winner: winner.clone(),
            source_index: winner.source_index,
            raw,
            tag,
            new_full_payload,
            has_inrd,
        });
    }

    if unresolved_keywords > 0 {
        warnings.push(format!(
            "{unresolved_keywords} keyword reference(s) could not be resolved (unknown or light-plugin keyword); heuristics used EDID and FULL name for those records"
        ));
    }
    if unencodable_names > 0 {
        warnings.push(format!(
            "{unencodable_names} record(s) skipped because the FULL name contains characters that cannot be stored in a Windows-1252 plugin string (examples in unmatched_examples)"
        ));
    }

    if candidates.is_empty() {
        warnings.extend(localized.warnings.iter().cloned());
        return Ok(BuiltPlugin {
            bytes: Vec::new(),
            records_scanned,
            item_records_scanned,
            unique_items,
            items_tagged: 0,
            tags: BTreeMap::new(),
            skipped,
            innr_removed: 0,
            warnings,
            unmatched_examples,
            masters: Vec::new(),
        });
    }

    let plan = build_master_plan(sources, &candidates, output_plugin, &mut warnings)?;

    let mut output_by_signature: BTreeMap<String, Vec<OutputRecord>> = BTreeMap::new();
    let mut tag_counts: BTreeMap<String, usize> = BTreeMap::new();
    let mut items_tagged = 0usize;
    let mut innr_removed = 0usize;

    for candidate in &candidates {
        let source_plan = &plan.source_plans[&candidate.source_index];
        let old_high = (candidate.winner.raw_form_id >> 24) as usize;
        let Some(&new_high) = source_plan.slot_map.get(old_high) else {
            skip_winner(
                &mut skipped,
                &mut unmatched_examples,
                &candidate.winner,
                "unsupported_formid_owner",
                candidate.winner.editor_id.as_deref(),
            );
            continue;
        };
        let low = candidate.winner.raw_form_id & 0x00FF_FFFF;
        let written_form_id = ((new_high as u32) << 24) | low;

        let mut output_fields: Vec<OutputField> = Vec::with_capacity(candidate.raw.fields.len());
        let mut full_replaced = false;
        let mut remap_failed: Option<&'static str> = None;
        for field in &candidate.raw.fields {
            if field.signature == "INRD"
                && matches!(candidate.winner.signature.as_str(), "WEAP" | "ARMO")
            {
                continue;
            }
            let Ok(signature) = <[u8; 4]>::try_from(field.signature.as_bytes()) else {
                remap_failed = Some("invalid_subrecord_signature");
                break;
            };
            let mut data = field.data.clone();
            if field.signature == "FULL" && !full_replaced {
                data = candidate.new_full_payload.clone();
                full_replaced = true;
            } else if field.signature == "KWDA" {
                if !data.len().is_multiple_of(4) {
                    remap_failed = Some("malformed_keyword_array");
                    break;
                }
                let (chunks, _) = data.as_chunks_mut::<4>();
                for chunk in chunks {
                    let raw_id = u32::from_le_bytes(*chunk);
                    let high = (raw_id >> 24) as usize;
                    let keyword_low = raw_id & 0x00FF_FFFF;
                    let Some(&mapped) = source_plan.slot_map.get(high) else {
                        remap_failed = Some("unsupported_keyword_formid");
                        break;
                    };
                    let new_id = ((mapped as u32) << 24) | keyword_low;
                    chunk.copy_from_slice(&new_id.to_le_bytes());
                }
                if remap_failed.is_some() {
                    break;
                }
            } else if field.signature == "OBTS" {
                if !remap_obts_form_ids(&mut data, &source_plan.changed) {
                    remap_failed = Some("malformed_object_template");
                    break;
                }
            } else if !matches!(field.signature.as_str(), "EDID" | "FULL")
                && data.len() >= 4
            {
                for changed in &source_plan.changed {
                    let Some(ids) = &changed.form_ids else {
                        continue;
                    };
                    let mut offset = 0usize;
                    while offset + 4 <= data.len() {
                        let value =
                            u32::from_le_bytes(data[offset..offset + 4].try_into().unwrap());
                        if ((value >> 24) as u8) == changed.old_slot
                            && ids.contains(&(value & 0x00FF_FFFF))
                        {
                            let new_value =
                                ((changed.new_slot as u32) << 24) | (value & 0x00FF_FFFF);
                            data[offset..offset + 4].copy_from_slice(&new_value.to_le_bytes());
                        }
                        offset += 4;
                    }
                }
            }
            output_fields.push(OutputField {
                signature,
                data,
            });
        }
        if let Some(reason) = remap_failed {
            skip_winner(
                &mut skipped,
                &mut unmatched_examples,
                &candidate.winner,
                reason,
                candidate.winner.editor_id.as_deref(),
            );
            continue;
        }
        if !full_replaced {
            skip_winner(
                &mut skipped,
                &mut unmatched_examples,
                &candidate.winner,
                "missing_full_name",
                candidate.winner.editor_id.as_deref(),
            );
            continue;
        }
        if candidate.has_inrd {
            innr_removed += 1;
        }
        let signature_bytes = candidate.winner.signature.as_bytes();
        let Ok(signature) = <[u8; 4]>::try_from(signature_bytes) else {
            skip_winner(
                &mut skipped,
                &mut unmatched_examples,
                &candidate.winner,
                "invalid_subrecord_signature",
                candidate.winner.editor_id.as_deref(),
            );
            continue;
        };
        output_by_signature
            .entry(candidate.winner.signature.clone())
            .or_default()
            .push(OutputRecord {
                signature,
                raw_form_id: written_form_id,
                flags: candidate.raw.flags & !FLAG_COMPRESSED,
                form_version: candidate.raw.form_version,
                fields: output_fields,
            });
        *tag_counts.entry(candidate.tag.clone()).or_insert(0) += 1;
        items_tagged += 1;
    }

    if items_tagged == 0 {
        warnings.extend(localized.warnings.iter().cloned());
        return Ok(BuiltPlugin {
            bytes: Vec::new(),
            records_scanned,
            item_records_scanned,
            unique_items,
            items_tagged: 0,
            tags: BTreeMap::new(),
            skipped,
            innr_removed: 0,
            warnings,
            unmatched_examples,
            masters: Vec::new(),
        });
    }

    for records in output_by_signature.values_mut() {
        records.sort_by_key(|record| record.raw_form_id);
    }
    let bytes = encode_output_plugin(&plan.masters, &output_by_signature)?;
    warnings.extend(localized.warnings.iter().cloned());
    Ok(BuiltPlugin {
        bytes,
        records_scanned,
        item_records_scanned,
        unique_items,
        items_tagged,
        tags: tag_counts,
        skipped,
        innr_removed,
        warnings,
        unmatched_examples,
        masters: plan.masters,
    })
}

// ---------------------------------------------------------------------------
// Fallout 4 localized string tables
// ---------------------------------------------------------------------------

struct LocalizedStrings {
    data_dir: PathBuf,
    cache: HashMap<String, Option<HashMap<u32, String>>>,
    warnings: Vec<String>,
}

impl LocalizedStrings {
    fn new(data_dir: &Path) -> Self {
        Self {
            data_dir: data_dir.to_path_buf(),
            cache: HashMap::new(),
            warnings: Vec::new(),
        }
    }

    fn resolve(&mut self, plugin_name: &str, localized: bool, payload: &[u8]) -> Option<String> {
        if localized && payload.len() == 4 {
            let id = u32::from_le_bytes([payload[0], payload[1], payload[2], payload[3]]);
            let table = self.table_for(plugin_name);
            return table.and_then(|table| table.get(&id)).cloned().filter(|value| !value.is_empty());
        }
        let text = field_text(payload);
        if text.trim().is_empty() {
            None
        } else {
            Some(text)
        }
    }

    fn table_for(&mut self, plugin_name: &str) -> Option<&HashMap<u32, String>> {
        let key = plugin_name.to_ascii_lowercase();
        if !self.cache.contains_key(&key) {
            let table = self.load_table(plugin_name);
            self.cache.insert(key.clone(), table);
        }
        self.cache.get(&key).and_then(|value| value.as_ref())
    }

    fn load_table(&mut self, plugin_name: &str) -> Option<HashMap<u32, String>> {
        let stem = Path::new(plugin_name).file_stem()?.to_str()?.to_owned();
        // Fallout 4's English vanilla string tables are stored in the
        // Interface/Startup archives in the Steam install on this machine.
        // Loose language overrides (e.g. a mod-supplied <Plugin>_en.STRINGS)
        // take precedence when the folder exists.
        let file_name = format!("{stem}_en.STRINGS");
        if let Some(strings_dir) = loc_find_ci_path_components(&self.data_dir, &["Strings"])
            && let Some(path) = loc_find_ci_file(&strings_dir, &file_name)
        {
            match std::fs::read(&path) {
                Ok(bytes) => {
                    if let Some(table) = loc_parse_string_table(&bytes) {
                        return Some(table);
                    }
                    self.warnings.push(format!(
                        "could not parse Fallout 4 string table {}",
                        path.display()
                    ));
                }
                Err(error) => self.warnings.push(format!(
                    "could not read Fallout 4 string table {}: {error}",
                    path.display()
                )),
            }
        }
        let target = format!("strings/{file_name}").to_ascii_lowercase();
        let ba2_names: Vec<String> = if stem.eq_ignore_ascii_case("Fallout4") {
            vec!["Fallout4 - Interface.ba2".to_owned()]
        } else {
            vec![
                format!("{stem} - Main.ba2"),
                format!("{stem} - Interface.ba2"),
            ]
        };
        for ba2_name in ba2_names {
            let Some(path) = loc_find_ci_file(&self.data_dir, &ba2_name) else {
                continue;
            };
            if let Some(bytes) = loc_extract_ba2_file(&path, &target)
                && let Some(table) = loc_parse_string_table(&bytes)
            {
                return Some(table);
            }
        }
        None
    }
}

fn loc_decode_text(bytes: &[u8]) -> String {
    // Vanilla English tables are ASCII/CP1252; fall back lossily for UTF-8
    // translations from loose string files.
    String::from_utf8(bytes.to_vec())
        .unwrap_or_else(|_| records::decode_bethesda_string(bytes))
        .trim()
        .to_owned()
}

fn loc_u32_at(bytes: &[u8], offset: usize) -> Option<u32> {
    let slice = bytes.get(offset..offset + 4)?;
    Some(u32::from_le_bytes([slice[0], slice[1], slice[2], slice[3]]))
}

fn loc_parse_string_table(bytes: &[u8]) -> Option<HashMap<u32, String>> {
    if bytes.len() < 8 {
        return None;
    }
    let count = loc_u32_at(bytes, 0)? as usize;
    let data_size = loc_u32_at(bytes, 4)? as usize;
    let table_end = 8usize.checked_add(count.checked_mul(8)?)?;
    if table_end > bytes.len() || table_end.checked_add(data_size)? > bytes.len() {
        return None;
    }
    let data = &bytes[table_end..table_end + data_size];
    let mut out = HashMap::with_capacity(count.min(100_000));
    for index in 0..count {
        let base = 8 + index * 8;
        let id = loc_u32_at(bytes, base)?;
        let offset = loc_u32_at(bytes, base + 4)? as usize;
        if offset >= data.len() {
            continue;
        }
        let end = data[offset..]
            .iter()
            .position(|byte| *byte == 0)
            .map(|pos| offset + pos)
            .unwrap_or(data.len());
        let value = loc_decode_text(&data[offset..end]);
        if !value.is_empty() {
            out.insert(id, value);
        }
    }
    Some(out)
}

fn loc_find_ci_file(dir: &Path, wanted: &str) -> Option<PathBuf> {
    let entries = std::fs::read_dir(dir).ok()?;
    let mut fallback = None;
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if name == wanted {
            return Some(entry.path());
        }
        if fallback.is_none() && name.eq_ignore_ascii_case(wanted) {
            fallback = Some(entry.path());
        }
    }
    fallback
}

fn loc_find_ci_path_components(base: &Path, components: &[&str]) -> Option<PathBuf> {
    let mut current = base.to_path_buf();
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
    Some(current)
}

fn loc_extract_ba2_file(ba2_path: &Path, target_lower: &str) -> Option<Vec<u8>> {
    let mut file = std::fs::File::open(ba2_path).ok()?;
    let mut header = [0u8; 24];
    file.read_exact(&mut header).ok()?;
    if &header[0..4] != b"BTDX" || &header[8..12] != b"GNRL" {
        return None;
    }
    let file_count = loc_u32_at(&header, 12)? as usize;
    let name_table = u64::from_le_bytes([
        header[16], header[17], header[18], header[19], header[20], header[21], header[22],
        header[23],
    ]);
    file.seek(SeekFrom::Start(name_table)).ok()?;
    let mut target_index = None;
    for index in 0..file_count {
        let mut len_bytes = [0u8; 2];
        file.read_exact(&mut len_bytes).ok()?;
        let len = u16::from_le_bytes(len_bytes) as usize;
        let mut name_bytes = vec![0u8; len];
        file.read_exact(&mut name_bytes).ok()?;
        let name = String::from_utf8_lossy(&name_bytes)
            .trim_end_matches('\0')
            .replace('\\', "/")
            .to_ascii_lowercase();
        if name == target_lower {
            target_index = Some(index);
            break;
        }
    }
    let index = target_index?;
    let mut record_offset = 24u64;
    for current in 0..=index {
        file.seek(SeekFrom::Start(record_offset)).ok()?;
        let mut record = [0u8; 16];
        file.read_exact(&mut record).ok()?;
        let chunk_count = record[13] as u64;
        if current == index {
            if chunk_count == 0 {
                return Some(Vec::new());
            }
            let mut chunk = [0u8; 20];
            file.read_exact(&mut chunk).ok()?;
            let offset = u64::from_le_bytes(chunk[0..8].try_into().ok()?);
            let packed = u32::from_le_bytes(chunk[8..12].try_into().ok()?);
            let unpacked = u32::from_le_bytes(chunk[12..16].try_into().ok()?);
            let stored = if packed > 0 { packed } else { unpacked } as usize;
            file.seek(SeekFrom::Start(offset)).ok()?;
            let mut bytes = vec![0u8; stored];
            file.read_exact(&mut bytes).ok()?;
            if packed > 0 {
                for candidate in [&bytes[..], bytes.get(4..).unwrap_or(&[])] {
                    let mut decoder = ZlibDecoder::new(candidate);
                    let mut out = Vec::new();
                    if decoder.read_to_end(&mut out).is_ok() && !out.is_empty() {
                        return Some(out);
                    }
                }
                return None;
            }
            return Some(bytes);
        }
        record_offset = record_offset.checked_add(16 + chunk_count * 20)?;
    }
    None
}

fn fallback_tag(signature: &str) -> &'static str {
    match signature {
        "ALCH" => "Aid",
        "AMMO" => "Ammo",
        "ARMO" => "Armor",
        "BOOK" => "Note",
        "KEYM" => "Key",
        "MISC" => "Other",
        "NOTE" => "Note",
        "WEAP" => "Ranged",
        _ => "Other",
    }
}

fn builtin_tag(signature: &str, editor_id: &str, base_name: &str, keywords: &[String]) -> &'static str {
    let text = combined_text(editor_id, base_name, keywords);
    match signature {
        "ALCH" => heuristic_alch(&text),
        "AMMO" => heuristic_ammo(&text),
        "ARMO" => heuristic_armo(&text),
        "BOOK" => heuristic_book(&text),
        "KEYM" => heuristic_keym(&text),
        "MISC" => heuristic_misc(&text),
        "NOTE" => heuristic_note(&text),
        "WEAP" => heuristic_weap(&text),
        _ => "Other",
    }
}

fn combined_text(editor_id: &str, base_name: &str, keywords: &[String]) -> String {
    let mut text = String::new();
    text.push_str(&editor_id.to_ascii_lowercase());
    text.push(' ');
    text.push_str(&base_name.to_ascii_lowercase());
    for keyword in keywords {
        text.push(' ');
        text.push_str(&keyword.to_ascii_lowercase());
    }
    text
}

fn contains_any(haystack: &str, needles: &[&str]) -> bool {
    needles.iter().any(|needle| haystack.contains(needle))
}

fn heuristic_alch(text: &str) -> &'static str {
    if contains_any(text, &["stimpak", "stim-pak", "stim pak"]) {
        return "Stimpak";
    }
    if contains_any(text, &["radaway", "rad-away", "rad away"]) {
        return "RadAway";
    }
    if contains_any(text, &["radx", "rad-x", "rad x"]) {
        return "RadX";
    }
    if contains_any(
        text,
        &[
            "chem", "drug", "mentat", "psycho", "buffout", "med-x", "medx", "calmex", "fury",
            "overdrive", "x-cell", "addictol", "day tripper", "daddy-o",
        ],
    ) {
        return "Chem";
    }
    if contains_any(text, &["nuka"]) {
        return "Nuka";
    }
    if contains_any(text, &["beer", "ale "]) {
        return "Beer";
    }
    if contains_any(
        text,
        &["liquor", "whiskey", "whisky", "vodka", "rum", "wine", "bourbon", "tequila"],
    ) {
        return "Liquor";
    }
    if contains_any(
        text,
        &[
            "drink", "beverage", "water", "cola", "soda", "juice", "tea", "coffee", "milk",
            "purified",
        ],
    ) {
        return "Drink";
    }
    if contains_any(text, &["irradiated", "mutated", "glowing", "radfood"]) {
        return "RadFood";
    }
    if contains_any(text, &["soup"]) {
        return "Soup";
    }
    if contains_any(text, &["stew"]) {
        return "Stew";
    }
    if contains_any(text, &["steak"]) {
        return "Steak";
    }
    if contains_any(text, &["canned"]) {
        return "Canned";
    }
    if contains_any(text, &["boxed", "cereal", "cracker", "snack"]) {
        return "Boxed";
    }
    if contains_any(text, &["cake", "pie", "donut", "pastry"]) {
        return "Cake";
    }
    if contains_any(text, &["shroom", "mushroom"]) {
        return "Shroom";
    }
    if contains_any(
        text,
        &[
            "vegetable", "carrot", "corn", "melon", "tato", "tomato", "gourd", "pumpkin",
            "potato",
        ],
    ) {
        return "Vegetables";
    }
    if contains_any(
        text,
        &[
            "meat", "mutt", "squirrel", "radroach", "bloatfly", "molerat", "deathclaw", "ribeye",
            "jerky", "bacon", "sausage",
        ],
    ) {
        return "Meat";
    }
    if contains_any(
        text,
        &[
            "food", "meal", "ration", "bread", "cheese", "egg", "fruit", "berry", "noodle",
            "crisp", "instamash", "blamco", "fancy lads", "sugar bombs",
        ],
    ) {
        return "Food";
    }
    "Aid"
}

fn heuristic_ammo(text: &str) -> &'static str {
    if contains_any(text, &["fusion core", "fusioncore", "fusion_core"]) {
        return "FusionCore";
    }
    if contains_any(text, &["cannonball", "cannon ball"]) {
        return "AmmoCannon";
    }
    if contains_any(text, &["missile"]) {
        return "AmmoMissile";
    }
    if contains_any(text, &["shotgun shell", "shell", "12gauge", "12 gauge"]) {
        return "AmmoShells";
    }
    if contains_any(
        text,
        &[
            "laser", "plasma", "gamma", "alien", "fusion cell", "fusioncell", "fusion_cell",
            "2mmec", "2mm ec", "2mm", "energy", "cryo", "pulse", "electron", "microfusion",
        ],
    ) {
        return "AmmoEnergy";
    }
    if contains_any(
        text,
        &[
            "caliber", ".308", ".38", ".44", ".45", "10mm", "5.56", "5mm", "7.62",
        ],
    ) {
        return "AmmoCaliber";
    }
    "Ammo"
}

fn heuristic_weap(text: &str) -> &'static str {
    // Heavy / energy / named weapons.
    if contains_any(text, &["fatman", "fat man"]) {
        return "Fatman";
    }
    if contains_any(text, &["minigun"]) {
        return "Minigun";
    }
    if contains_any(text, &["gatling"]) {
        return "Gatling";
    }
    if contains_any(text, &["junkjet", "junk jet"]) {
        return "JunkJet";
    }
    if contains_any(text, &["broadsider", "cannon"]) {
        return "Cannon";
    }
    if contains_any(text, &["flamer", "flamethrower"]) {
        return "Flamethrower";
    }
    if contains_any(
        text,
        &[
            "rocketlauncher",
            "rocket launcher",
            "missile launcher",
            "missilelauncher",
        ],
    ) {
        return "Rocketlauncher";
    }
    if contains_any(text, &["harpoon"]) {
        return "HarpoonGun";
    }
    if contains_any(text, &["railway"]) {
        return "Railway";
    }
    if contains_any(text, &["gauss"]) {
        return "GaussRifle";
    }
    if contains_any(text, &["laser musket", "lasermusket"]) {
        return "LaserMusket";
    }
    if contains_any(text, &["syringer"]) {
        return "Syringer";
    }
    if contains_any(text, &["cryolator"]) {
        return "Cryo";
    }
    if contains_any(text, &["alien"]) {
        return "AlienGun";
    }
    if contains_any(text, &["gamma"]) {
        return "Gamma";
    }
    if contains_any(text, &["flaregun", "flare gun"]) {
        return "FlareGun";
    }
    if contains_any(text, &["thirstzapper", "thirst zapper"]) {
        return "ThirstZapper";
    }
    if contains_any(text, &["acidsoaker", "acid soaker"]) {
        return "AcidSoaker";
    }

    // Grenades, mines, traps.
    if contains_any(text, &["molotov"]) {
        return "Molotov";
    }
    if contains_any(text, &["pulse grenade", "pulsegrenade"]) {
        return "GrenadePulse";
    }
    if contains_any(text, &["plasma grenade", "plasmagrenade"]) {
        return "GrenadePlasma";
    }
    if contains_any(text, &["cryo grenade", "cryogrenade"]) {
        return "GrenadeCryo";
    }
    if contains_any(text, &["grenade"]) {
        return "Grenade";
    }
    if contains_any(text, &["bottlecap mine", "bottlecapmine"]) {
        return "MineBottlecap";
    }
    if contains_any(text, &["pulse mine", "pulsemine"]) {
        return "MinePulse";
    }
    if contains_any(text, &["plasma mine", "plasmamine"]) {
        return "MinePlasma";
    }
    if contains_any(text, &["cryo mine", "cryomine"]) {
        return "MineCryo";
    }
    if contains_any(text, &["mine"]) {
        return "Mine";
    }
    if contains_any(text, &["trap"]) {
        return "Trap";
    }

    // Unarmed and melee specifics.
    if contains_any(text, &["power fist", "powerfist"]) {
        return "PowerFist";
    }
    if contains_any(text, &["boxing glove", "boxingglove"]) {
        return "BoxingGlove";
    }
    if contains_any(text, &["knuckle"]) {
        return "Knuckles";
    }
    if contains_any(text, &["gauntlet"]) {
        return "Gauntlet";
    }
    if contains_any(text, &["unarmed", "fist"]) {
        return "Unarmed";
    }
    if contains_any(text, &["baseball bat", "baseballbat"]) {
        return "BaseballBat";
    }
    if contains_any(text, &["super sledge", "supersledge", "sledge"]) {
        return "SuperSledge";
    }
    if contains_any(text, &["tire iron", "tireiron"]) {
        return "TireIron";
    }
    if contains_any(text, &["walking cane", "walkingcane"]) {
        return "WalkingCane";
    }
    if contains_any(text, &["pool cue", "poolcue"]) {
        return "PoolCue";
    }
    if contains_any(text, &["rolling pin", "rollingpin"]) {
        return "RollingPin";
    }
    if contains_any(text, &["lead pipe", "leadpipe"]) {
        return "LeadPipe";
    }
    if contains_any(text, &["baton"]) {
        return "Baton";
    }
    if contains_any(text, &["pipe wrench", "pipewrench"]) {
        return "PipeWrench";
    }
    if contains_any(text, &["paddle ball", "paddleball"]) {
        return "PaddleBall";
    }
    if contains_any(text, &["board"]) {
        return "Board";
    }
    if contains_any(text, &["combat knife", "combatknife"]) {
        return "CombatKnife";
    }
    if contains_any(text, &["switchblade", "switch blade"]) {
        return "SwitchBlade";
    }
    if contains_any(text, &["shish"]) {
        return "Shish";
    }
    if contains_any(text, &["sword"]) {
        return "Sword";
    }
    if contains_any(text, &["ripper"]) {
        return "Ripper";
    }
    if contains_any(text, &["machete"]) {
        return "Machete";
    }
    if contains_any(text, &["axe", "hatchet"]) {
        return "Axe";
    }
    if contains_any(text, &["pole hook", "polehook"]) {
        return "PoleHook";
    }

    // Ranged specifics.
    if contains_any(text, &["double barrel", "doublebarrel", "double shotgun", "doubleshotgun"]) {
        return "DoubleShotgun";
    }
    if contains_any(text, &["shotgun"]) {
        return "Shotgun";
    }
    if contains_any(text, &["combat rifle", "combatrifle"]) {
        return "CombatRifle";
    }
    if contains_any(text, &["assault rifle", "assaultrifle"]) {
        return "AssaultRifle";
    }
    if contains_any(text, &["handmade rifle", "handmade"]) {
        return "HandmadeRifle";
    }
    if contains_any(text, &["hunting rifle", "huntingrifle"]) {
        return "HuntingRifle";
    }
    if contains_any(text, &["lever"]) {
        return "Leveraction";
    }
    if contains_any(text, &["pipe rifle", "piperifle"]) {
        return "PipeRifle";
    }
    if contains_any(text, &["pipe revolver", "piperevolver"]) {
        return "PipeRevolver";
    }
    if contains_any(text, &["submachine", "smg", "tommy"]) {
        return "SMB";
    }
    if contains_any(text, &["radium"]) {
        return "RadiumRifle";
    }
    if contains_any(text, &["institute"])
        && contains_any(text, &["pistol", "laser"])
        && !contains_any(text, &["rifle"])
    {
        return "InstitutePistol";
    }
    if contains_any(text, &["institute"]) {
        return "InstituteRifle";
    }
    if contains_any(text, &["laser"]) && contains_any(text, &["pistol"]) {
        return "LaserPistol";
    }
    if contains_any(text, &["laser"]) {
        return "LaserRifle";
    }
    if contains_any(text, &["plasma"]) && contains_any(text, &["pistol"]) {
        return "PlasmaPistol";
    }
    if contains_any(text, &["plasma"]) {
        return "PlasmaRifle";
    }
    if contains_any(text, &[".44", "44 pistol", "44p"]) {
        return "44P";
    }
    if contains_any(text, &["10mm"]) {
        return "10mm";
    }
    if contains_any(text, &["deliverer"]) {
        return "TheDeliverer";
    }
    if contains_any(text, &["musket"]) {
        return "LaserMusket";
    }
    if contains_any(text, &["launcher"]) {
        return "Rocketlauncher";
    }
    if contains_any(text, &["pistol"]) {
        return "Pistol";
    }
    if contains_any(text, &["rifle"]) {
        return "Rifle";
    }
    if contains_any(
        text,
        &[
            "melee", "knife", "sword", "machete", "axe", "sledge", "club", "wrench", "cane",
            "ripper", "pole hook", "paddle ball", "lead pipe", "baton", "rolling pin", "tire iron",
        ],
    ) {
        return "Melee";
    }
    "Ranged"
}

fn heuristic_armo(text: &str) -> &'static str {
    if contains_any(text, &["supermutant", "super mutant"]) {
        return "SuperMutant";
    }
    if contains_any(text, &["nonhuman", "non-human"]) {
        return "NonHuman";
    }
    let power_hint = contains_any(
        text,
        &[
            "powerarmor", "power armor", "power_armor", "powerarm", "pa_raider", "excavator",
            "raider power armor", "power helm", "power helmet", "power torso", "power arm",
            "power leg",
        ],
    ) || (contains_any(text, &["t-45", "t-51", "t-60", "x-01", "t45", "t51", "t60", "x01"])
        && contains_any(text, &["armor", "helm", "torso", "leg", "arm"]));
    if power_hint {
        if contains_any(text, &["powerhelm", "power helm"])
            || (contains_any(text, &["power"]) && contains_any(text, &["helmet", "helm"]))
        {
            return "PowerHelm";
        }
        if contains_any(text, &["powertorso", "power torso"])
            || (contains_any(text, &["power"]) && contains_any(text, &["torso", "chest"]))
        {
            return "PowerTorso";
        }
        if contains_any(text, &["powerarml", "left arm", "arm left"])
            || (contains_any(text, &["power"]) && contains_any(text, &["left arm", "arm_l"]))
        {
            return "PowerArmL";
        }
        if contains_any(text, &["powerarmr", "right arm", "arm right"])
            || (contains_any(text, &["power"]) && contains_any(text, &["right arm", "arm_r"]))
        {
            return "PowerArmR";
        }
        if contains_any(text, &["powerlegl", "left leg", "leg left"])
            || (contains_any(text, &["power"]) && contains_any(text, &["left leg", "leg_l"]))
        {
            return "PowerLegL";
        }
        if contains_any(text, &["powerlegr", "right leg", "leg right"])
            || (contains_any(text, &["power"]) && contains_any(text, &["right leg", "leg_r"]))
        {
            return "PowerLegR";
        }
        if contains_any(text, &["raider"]) {
            return "PA_Raider";
        }
        if contains_any(text, &["t-45", "t45"]) {
            return "T45";
        }
        if contains_any(text, &["t-51", "t51"]) {
            return "T51";
        }
        if contains_any(text, &["t-60", "t60"]) {
            return "T60";
        }
        if contains_any(text, &["x-01", "x01"]) {
            return "X01";
        }
        return "PowerArmor";
    }
    if contains_any(
        text,
        &["vaultsuit", "vault suit", "vault jumpsuit", "vault_jumpsuit"],
    ) || (contains_any(text, &["vault"]) && contains_any(text, &["suit"]))
    {
        return "VaultSuit";
    }
    if contains_any(text, &["gas mask", "gasmask", "gas_mask"]) {
        if contains_any(text, &["full"]) {
            return "FullGasMask";
        }
        return "GasMask";
    }
    if contains_any(text, &["bandana"]) {
        return "Bandana";
    }
    if contains_any(text, &["goggles", "glasses", "eyewear"]) {
        return "Eyes";
    }
    if contains_any(text, &["mask"]) {
        return "Mask";
    }
    if contains_any(text, &["helmet", "helm"]) {
        if contains_any(text, &["full"]) {
            return "FullHelm";
        }
        return "Helm";
    }
    if contains_any(text, &["baseball cap", "cap "]) || text.ends_with("cap") {
        return "Cap";
    }
    if contains_any(text, &["hat", "fedora", "hood", "beanie", "cowboy"]) {
        return "Hat";
    }
    if contains_any(text, &["glove", "gauntlet"]) {
        return "Gloves";
    }
    if contains_any(text, &["ring"]) {
        return "Ring";
    }
    if contains_any(text, &["necklace", "collar", "amulet"]) {
        return "Neck";
    }
    if contains_any(text, &["backpack", "rucksack"]) {
        return "Pack";
    }
    if contains_any(text, &["holster"]) {
        return "Holster";
    }
    if contains_any(text, &["jetpack", "jet pack"]) {
        return "Jetpack";
    }
    if contains_any(text, &["dress"]) {
        return "Dress";
    }
    if contains_any(text, &["underwear"]) {
        return "Underwear";
    }
    if contains_any(text, &["hazmat", "protection suit", "protectionsuit"]) {
        return "ProtectionSuit";
    }
    if contains_any(text, &["raider"]) && contains_any(text, &["armor"]) {
        return "SetRaider";
    }
    if contains_any(text, &["leather"]) && contains_any(text, &["armor"]) {
        return "SetLeather";
    }
    if contains_any(text, &["metal"]) && contains_any(text, &["armor"]) {
        return "SetMetal";
    }
    if contains_any(text, &["marine"]) && contains_any(text, &["armor"]) {
        return "SetMarine";
    }
    if contains_any(text, &["combat"]) && contains_any(text, &["armor"]) {
        return "SetCombat";
    }
    if contains_any(text, &["synth"]) && contains_any(text, &["armor"]) {
        return "SetSynth";
    }
    if contains_any(text, &["robot"]) && contains_any(text, &["armor"]) {
        return "SetRobot";
    }
    if contains_any(text, &["left arm"]) {
        return "ArmL";
    }
    if contains_any(text, &["right arm"]) {
        return "ArmR";
    }
    if contains_any(text, &["left leg"]) {
        return "LegL";
    }
    if contains_any(text, &["right leg"]) {
        return "LegR";
    }
    if contains_any(text, &["torso", "chest", "breastplate"]) {
        return "Torso";
    }
    if contains_any(
        text,
        &[
            "clothes", "clothing", "shirt", "pants", "robe", "uniform", "outfit", "jacket",
            "coat", "suit",
        ],
    ) {
        return "Clothes";
    }
    "Armor"
}

fn heuristic_misc(text: &str) -> &'static str {
    if contains_any(text, &["lockpick", "bobby pin", "bobbypin"]) {
        return "Lockpick";
    }
    if contains_any(
        text,
        &[
            "bottlecap", "bottle cap", "caps", "prewar money", "currency", "money",
        ],
    ) {
        return "Currency";
    }
    if contains_any(text, &["bobblehead"]) {
        return "PerkBobblehead";
    }
    if contains_any(text, &["magazine", "perk mag"]) {
        return "PerkMag";
    }
    if contains_any(text, &["collectible", "figurine", "toy", "trading card"]) {
        return "Collectible";
    }
    if contains_any(text, &["holotape"]) {
        return "Holotape";
    }
    if contains_any(text, &["bottle"]) {
        return "Bottle";
    }
    if contains_any(text, &["trash", "junk"]) {
        return "Trash";
    }
    if contains_any(text, &["valuable", "gold", "silver", "jewel"]) {
        return "Valuable";
    }
    if contains_any(text, &["scrap"]) {
        return "Scrap";
    }
    if contains_any(text, &["resource", "component"])
        || text.starts_with("c_")
        || text.contains(" c_")
    {
        return "Resource";
    }
    if contains_any(
        text,
        &["weapon mod", "armor mod", "mod_", "omod", "mod for"],
    ) {
        return "Mod";
    }
    if contains_any(
        text,
        &["device", "radio", "detector", "transmitter", "pipboy", "pip-boy"],
    ) {
        return "Device";
    }
    if contains_any(text, &["settings"]) {
        return "Settings";
    }
    if contains_any(text, &["note", "journal", "letter", "log "]) {
        return "Note";
    }
    "Other"
}

fn heuristic_book(text: &str) -> &'static str {
    if contains_any(
        text,
        &[
            "magazine",
            "perkmag",
            "perk mag",
            "total hack",
            "guns and bullets",
            "live & love",
            "live and love",
            "massachusetts surgical",
            "tumblers today",
            "u.s. covert",
            "wasteland survival",
            "tales of a junktown",
            "astoundingly awesome",
            "grognak",
            "unstopables",
            "backyard",
            "la coiffe",
        ],
    ) {
        return "PerkMag";
    }
    if contains_any(text, &["holotape"]) {
        return "Holotape";
    }
    "Note"
}

fn heuristic_note(text: &str) -> &'static str {
    if contains_any(text, &["holotape"]) {
        if contains_any(text, &["holotapet"]) {
            return "HolotapeT";
        }
        if contains_any(text, &["holotapev"]) {
            return "HolotapeV";
        }
        if contains_any(text, &["holotapep"]) {
            return "HolotapeP";
        }
        return "Holotape";
    }
    if contains_any(text, &["passcard", "keycard", "key card"]) {
        return "Passcard";
    }
    if contains_any(text, &["password"]) {
        return "Password";
    }
    "Note"
}

fn heuristic_keym(text: &str) -> &'static str {
    if contains_any(text, &["password"]) {
        return "Password";
    }
    if contains_any(text, &["passcard", "keycard", "key card"]) {
        return "Passcard";
    }
    "Key"
}

// ---------------------------------------------------------------------------
// Master plan and FormID remapping
// ---------------------------------------------------------------------------

struct ChangedSlot {
    old_slot: u8,
    new_slot: u8,
    form_ids: Option<HashSet<u32>>,
}

struct SourceSlotPlan {
    slot_map: Vec<usize>,
    changed: Vec<ChangedSlot>,
}

/// Object Template (`OBTS`) records contain 7-byte entries starting at byte
/// 18: a little-endian u32 FormID followed by three metadata bytes. Only the
/// FormID is remapped; a generic 4-byte scan misses unaligned entries and
/// breaks mod-added weapon templates.
fn remap_obts_form_ids(data: &mut [u8], changed: &[ChangedSlot]) -> bool {
    if data.len() < 18 {
        return false;
    }
    let count = u32::from_le_bytes(data[0..4].try_into().unwrap()) as usize;
    let Some(end) = 18usize.checked_add(count.saturating_mul(7)) else {
        return false;
    };
    if end > data.len() {
        return false;
    }
    for change in changed {
        let Some(ids) = &change.form_ids else {
            continue;
        };
        for index in 0..count {
            let offset = 18 + index * 7;
            let value = u32::from_le_bytes(data[offset..offset + 4].try_into().unwrap());
            if ((value >> 24) as u8) == change.old_slot
                && ids.contains(&(value & 0x00FF_FFFF))
            {
                let new_value = ((change.new_slot as u32) << 24) | (value & 0x00FF_FFFF);
                data[offset..offset + 4].copy_from_slice(&new_value.to_le_bytes());
            }
        }
    }
    true
}

struct MasterPlan {
    masters: Vec<String>,
    source_plans: HashMap<usize, SourceSlotPlan>,
}

fn build_master_plan(
    sources: &[ActiveSource],
    candidates: &[Candidate],
    output_plugin: &str,
    warnings: &mut Vec<String>,
) -> Result<MasterPlan, StudioError> {
    let mut used_sources: Vec<usize> = candidates
        .iter()
        .map(|candidate| candidate.source_index)
        .collect::<HashSet<_>>()
        .into_iter()
        .collect();
    used_sources.sort_by_key(|index| sources[*index].order);

    let source_order: HashMap<String, usize> = sources
        .iter()
        .map(|source| (source.name.to_ascii_lowercase(), source.order))
        .collect();

    let mut needed: Vec<(String, Option<usize>)> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    let mut add_needed = |name: &str, needed: &mut Vec<(String, Option<usize>)>| {
        let lower = name.to_ascii_lowercase();
        if seen.insert(lower.clone()) {
            let order = source_order.get(&lower).copied();
            needed.push((name.to_owned(), order));
        }
    };
    for &index in &used_sources {
        let source = &sources[index];
        for master in &source.masters {
            add_needed(master, &mut needed);
        }
        add_needed(&source.name, &mut needed);
    }
    // Sort by active load order; unknown masters keep their first-seen order and
    // are appended after active plugins.
    needed.sort_by_key(|(_, order)| order.unwrap_or(usize::MAX));
    let masters: Vec<String> = needed.into_iter().map(|(name, _)| name).collect();
    if masters.len() > 0xFE {
        return Err(StudioError::Invalid(format!(
            "output plugin would need {} masters (maximum is 254)",
            masters.len()
        )));
    }
    if masters
        .iter()
        .any(|master| master.eq_ignore_ascii_case(output_plugin))
    {
        return Err(StudioError::Invalid(format!(
            "source plugin lists output plugin '{output_plugin}' as a master; choose another output plugin name or disable/remove the old patch first"
        )));
    }
    let master_index: HashMap<String, usize> = masters
        .iter()
        .enumerate()
        .map(|(index, master)| (master.to_ascii_lowercase(), index))
        .collect();

    let mut ids_cache: HashMap<String, Option<HashSet<u32>>> = HashMap::new();
    let load_ids = |owner: &str, ids_cache: &mut HashMap<String, Option<HashSet<u32>>>| -> Option<HashSet<u32>> {
        let key = owner.to_ascii_lowercase();
        if let Some(cached) = ids_cache.get(&key) {
            return cached.clone();
        }
        let path = sources
            .iter()
            .find(|source| source.name.eq_ignore_ascii_case(owner))
            .map(|source| source.path.clone());
        let ids = path.and_then(|path| {
            records::plugin_record_form_ids(&path)
                .ok()
                .map(|ids| ids.into_iter().collect::<HashSet<u32>>())
        });
        ids_cache.insert(key, ids.clone());
        ids
    };

    let mut source_plans = HashMap::new();
    let mut warned_missing_ids: HashSet<String> = HashSet::new();
    for &index in &used_sources {
        let source = &sources[index];
        let self_slot = source.masters.len();
        let mut slot_map = Vec::with_capacity(self_slot + 1);
        for master in &source.masters {
            let slot = master_index
                .get(&master.to_ascii_lowercase())
                .copied()
                .ok_or_else(|| StudioError::Invalid("internal master map mismatch".to_owned()))?;
            slot_map.push(slot);
        }
        let self_output = master_index
            .get(&source.name.to_ascii_lowercase())
            .copied()
            .ok_or_else(|| StudioError::Invalid("internal master map mismatch".to_owned()))?;
        slot_map.push(self_output);

        let mut changed = Vec::new();
        for (old_slot, &new_slot) in slot_map.iter().enumerate() {
            if old_slot == new_slot {
                continue;
            }
            let owner = if old_slot == self_slot {
                source.name.clone()
            } else {
                source.masters[old_slot].clone()
            };
            let form_ids = load_ids(&owner, &mut ids_cache);
            if form_ids.is_none() && warned_missing_ids.insert(owner.to_ascii_lowercase()) {
                warnings.push(format!(
                    "could not read FormIDs of '{owner}' for embedded-reference remapping; only record FormIDs and KWDA arrays are remapped for its shifted master slot"
                ));
            }
            changed.push(ChangedSlot {
                old_slot: u8::try_from(old_slot).map_err(|_| {
                    StudioError::Invalid(format!(
                        "source plugin '{}' has too many master slots",
                        source.name
                    ))
                })?,
                new_slot: u8::try_from(new_slot).map_err(|_| {
                    StudioError::Invalid(format!(
                        "output plugin has too many master slots ({})",
                        masters.len()
                    ))
                })?,
                form_ids,
            });
        }
        source_plans.insert(index, SourceSlotPlan { slot_map, changed });
    }
    Ok(MasterPlan {
        masters,
        source_plans,
    })
}

// ---------------------------------------------------------------------------
// Plugin encoding and validation
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
struct OutputField {
    signature: [u8; 4],
    data: Vec<u8>,
}

#[derive(Debug, Clone)]
struct OutputRecord {
    signature: [u8; 4],
    raw_form_id: u32,
    flags: u32,
    form_version: u16,
    fields: Vec<OutputField>,
}

fn push_header_field(
    out: &mut Vec<u8>,
    signature: &[u8; 4],
    payload: &[u8],
) -> Result<(), StudioError> {
    let len = u16::try_from(payload.len())
        .map_err(|_| StudioError::Invalid("TES4 header field is too large".to_owned()))?;
    out.extend_from_slice(signature);
    out.extend_from_slice(&len.to_le_bytes());
    out.extend_from_slice(payload);
    Ok(())
}

fn push_record_field(out: &mut Vec<u8>, signature: &[u8; 4], data: &[u8]) -> Result<(), StudioError> {
    if data.len() > u16::MAX as usize {
        let real_size = u32::try_from(data.len())
            .map_err(|_| StudioError::Invalid("subrecord exceeds 32-bit size".to_owned()))?;
        out.extend_from_slice(b"XXXX");
        out.extend_from_slice(&4u16.to_le_bytes());
        out.extend_from_slice(&real_size.to_le_bytes());
        out.extend_from_slice(signature);
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(data);
    } else {
        out.extend_from_slice(signature);
        out.extend_from_slice(&(data.len() as u16).to_le_bytes());
        out.extend_from_slice(data);
    }
    Ok(())
}

fn encode_output_plugin(
    masters: &[String],
    records_by_signature: &BTreeMap<String, Vec<OutputRecord>>,
) -> Result<Vec<u8>, StudioError> {
    let group_count = records_by_signature.len();
    let record_count: usize = records_by_signature.values().map(Vec::len).sum();
    let entry_count = u32::try_from(group_count + record_count)
        .map_err(|_| StudioError::Invalid("plugin has too many records".to_owned()))?;

    let mut header_body = Vec::new();
    let mut hedr = [0u8; 12];
    hedr[0..4].copy_from_slice(&1.0f32.to_le_bytes());
    hedr[4..8].copy_from_slice(&entry_count.to_le_bytes());
    hedr[8..12].copy_from_slice(&1u32.to_le_bytes());
    push_header_field(&mut header_body, b"HEDR", &hedr)?;
    let mut author = records::encode_bethesda_string("ModSmith").map_err(|ch| {
        StudioError::Invalid(format!(
            "author string contains character '{ch}' that is not Windows-1252 encodable"
        ))
    })?;
    author.push(0);
    push_header_field(&mut header_body, b"CNAM", &author)?;
    for master in masters {
        if master.contains('\0') {
            return Err(StudioError::Invalid(format!(
                "master name '{master}' contains an interior NUL character"
            )));
        }
        let mut payload = records::encode_bethesda_string(master).map_err(|ch| {
            StudioError::Invalid(format!(
                "master name '{master}' contains character '{ch}' that is not Windows-1252 encodable"
            ))
        })?;
        payload.push(0);
        push_header_field(&mut header_body, b"MAST", &payload)?;
        push_header_field(&mut header_body, b"DATA", &0u64.to_le_bytes())?;
    }

    let header_size = u32::try_from(header_body.len())
        .map_err(|_| StudioError::Invalid("TES4 header body is too large".to_owned()))?;
    let mut out = Vec::new();
    out.extend_from_slice(b"TES4");
    out.extend_from_slice(&header_size.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&131u16.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&header_body);

    for (signature_name, records) in records_by_signature {
        let signature: [u8; 4] = signature_name
            .as_bytes()
            .try_into()
            .map_err(|_| StudioError::Invalid(format!("invalid group signature '{signature_name}'")))?;
        let group_start = out.len();
        out.extend_from_slice(b"GRUP");
        out.extend_from_slice(&0u32.to_le_bytes());
        out.extend_from_slice(&signature);
        out.extend_from_slice(&0i32.to_le_bytes());
        out.extend_from_slice(&[0u8; 8]);
        for record in records {
            let mut body = Vec::new();
            for field in &record.fields {
                push_record_field(&mut body, &field.signature, &field.data)?;
            }
            let data_size = u32::try_from(body.len())
                .map_err(|_| StudioError::Invalid("record data exceeds 32-bit size".to_owned()))?;
            out.extend_from_slice(&record.signature);
            out.extend_from_slice(&data_size.to_le_bytes());
            out.extend_from_slice(&record.flags.to_le_bytes());
            out.extend_from_slice(&record.raw_form_id.to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes()); // timestamp
            out.extend_from_slice(&0u16.to_le_bytes()); // version control
            out.extend_from_slice(&record.form_version.to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes()); // unknown header
            out.extend_from_slice(&body);
        }
        let group_size = u32::try_from(out.len() - group_start)
            .map_err(|_| StudioError::Invalid("GRUP group exceeds 32-bit size".to_owned()))?;
        out[group_start + 4..group_start + 8].copy_from_slice(&group_size.to_le_bytes());
    }
    Ok(out)
}

fn validate_output_plugin(
    path: &Path,
    masters: &[String],
    expected_records: usize,
    expected_tags: &BTreeMap<String, usize>,
) -> Result<(), StudioError> {
    let info = plugin::inspect_plugin(path)?;
    if info.is_master || info.is_light {
        return Err(StudioError::Invalid(
            "generated item sorter plugin unexpectedly has master/light flags".to_owned(),
        ));
    }
    if info.masters != masters {
        return Err(StudioError::Invalid(format!(
            "generated item sorter masters mismatch (expected {:?}, got {:?})",
            masters, info.masters
        )));
    }
    if info.total_records != expected_records {
        return Err(StudioError::Invalid(format!(
            "generated item sorter plugin has {} record(s), expected {}",
            info.total_records, expected_records
        )));
    }
    for signature in info.record_signatures.keys() {
        if !SUPPORTED_SIGNATURES.contains(&signature.as_str()) {
            return Err(StudioError::Invalid(format!(
                "generated item sorter plugin contains unexpected {} record group",
                signature
            )));
        }
    }
    let written = records::read_plugin_records(path).map_err(|error| {
        StudioError::Invalid(format!("generated plugin could not be parsed: {error}"))
    })?;
    if written.len() != expected_records {
        return Err(StudioError::Invalid(format!(
            "generated item sorter plugin reader found {} record(s), expected {}",
            written.len(),
            expected_records
        )));
    }
    let mut seen_ids: HashSet<u32> = HashSet::new();
    let mut tag_counts: BTreeMap<String, usize> = BTreeMap::new();
    for (_, record) in &written {
        if record.compressed {
            return Err(StudioError::Invalid(
                "generated item sorter record is unexpectedly compressed".to_owned(),
            ));
        }
        if (record.raw_form_id >> 24) as usize >= masters.len() {
            return Err(StudioError::Invalid(format!(
                "generated item sorter record {:08X} uses an out-of-range master slot",
                record.raw_form_id
            )));
        }
        if !seen_ids.insert(record.raw_form_id) {
            return Err(StudioError::Invalid(format!(
                "generated item sorter plugin contains duplicate FormID {:08X}",
                record.raw_form_id
            )));
        }
        let full = record
            .fields
            .iter()
            .find(|field| field.signature == "FULL")
            .ok_or_else(|| {
                StudioError::Invalid(format!(
                    "generated {} {:08X} has no FULL subrecord",
                    record.signature, record.raw_form_id
                ))
            })?;
        let text = field_text(&full.data);
        let tag = text
            .strip_prefix('[')
            .and_then(|rest| rest.split_once(']'))
            .map(|(tag, _)| tag.to_owned());
        let Some(tag) = tag else {
            return Err(StudioError::Invalid(format!(
                "generated {} {:08X} FULL '{}' has no leading [Tag]",
                record.signature, record.raw_form_id, text
            )));
        };
        if !text.starts_with(&format!("[{tag}] ")) {
            return Err(StudioError::Invalid(format!(
                "generated {} {:08X} FULL '{}' is not '[Tag] Name'",
                record.signature, record.raw_form_id, text
            )));
        }
        if matches!(record.signature.as_str(), "WEAP" | "ARMO")
            && record.fields.iter().any(|field| field.signature == "INRD")
        {
            return Err(StudioError::Invalid(format!(
                "generated {} {:08X} still contains INRD",
                record.signature, record.raw_form_id
            )));
        }
        *tag_counts.entry(tag).or_insert(0) += 1;
    }
    if &tag_counts != expected_tags {
        return Err(StudioError::Invalid(format!(
            "generated item sorter tag counts mismatch (expected {expected_tags:?}, got {tag_counts:?})"
        )));
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------


// ---------------------------------------------------------------------------
// Own FallUI TagConfiguration XML (no FIS dependency)
// ---------------------------------------------------------------------------

fn xml_escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

fn tag_icon_color(tag: &str) -> (&'static str, &'static str) {
    match tag {
        "Pistol" | "10mm" | "TheDeliverer" | "44P" | "InstitutePistol" | "PipeRevolver"
        | "LaserPistol" | "PlasmaPistol" | "AlienGun" | "FlareGun" | "ThirstZapper"
        | "AcidSoaker" | "Gamma" => ("M8r.Fo4Wpn.Pistol", "lightblue"),
        "Shotgun" | "DoubleShotgun" => ("M8r.WpnShotguns.CombatShotgun", "gray75"),
        "Ranged" | "Cryo" | "Syringer" | "PipeRifle" | "Leveraction" | "Rifle"
        | "InstituteRifle" | "HuntingRifle" | "Railway" | "GaussRifle" | "LaserRifle"
        | "PlasmaRifle" | "RadiumRifle" | "HarpoonGun" | "LaserMusket" | "HandmadeRifle"
        | "CombatRifle" | "AssaultRifle" | "SMB" => ("M8r.Fo4Wpn.AK", "gray87"),
        "Minigun" | "Gatling" | "JunkJet" | "Cannon" | "Flamethrower" | "Rocketlauncher"
        | "Fatman" => ("M8r.WpnHeavy.Minigun", "lightred"),
        "Unarmed" | "BoxingGlove" | "Gauntlet" | "PowerFist" | "Knuckles" | "Melee"
        | "MeleeOneHand" | "MeleeTwoHand" | "BaseballBat" | "SuperSledge" | "TireIron"
        | "WalkingCane" | "PoolCue" | "RollingPin" | "LeadPipe" | "Baton" | "PipeWrench"
        | "Board" | "PaddleBall" | "CombatKnife" | "SwitchBlade" | "Shish" | "Sword"
        | "RevDword" | "Machete" | "Ripper" | "Axe" | "PoleHook" => ("M8r.Fo4Wpn.Fist", "ocher"),
        "Grenade" | "GrenadeCryo" | "GrenadePlasma" | "GrenadePulse" | "Molotov" | "Mine"
        | "MineCryo" | "MinePlasma" | "MinePulse" | "MineBottlecap" | "Trap" => {
            ("M8r.Fo4Wpn.Grenade", "orange")
        }
        "Armor" | "Helm" | "FullHelm" | "FullArmor" | "VaultSuit" | "Holster" | "ArmL"
        | "ArmR" | "LegL" | "LegR" | "Torso" | "SetRaider" | "SetLeather" | "SetMetal"
        | "SetMarine" | "SetCombat" | "SetSynth" | "SetDCGuard" | "SetCustom" | "SetRobot"
        | "ProtectionSuit" => ("M8r.Repo.BulletProofVest", "gray75"),
        "PowerArmor" | "PA_Raider" | "T45" | "T51" | "T60" | "X01" | "PowerHelm"
        | "PowerTorso" | "PowerArmL" | "PowerArmR" | "PowerLegL" | "PowerLegR" | "Jetpack" => {
            ("M8r.Made.PowerHelm", "lightgreen")
        }
        "Clothes" | "Hat" | "Cap" | "Bandana" | "Eyes" | "Mask" | "GasMask" | "FullGasMask"
        | "Neck" | "Ring" | "Gloves" | "Underwear" | "FullOutfit" | "Dress" | "Pack" => {
            ("M8r.Repo.Shirt", "purple")
        }
        "NonHuman" | "Dogs" | "SuperMutant" => ("M8r.Repo.Sack", "gray50"),
        "Food" | "RadFood" | "Soup" | "Stew" | "Steak" | "FoodStick" | "Meat" | "Vegetables"
        | "Leaf" | "Shroom" | "Cake" | "Boxed" | "Canned" => ("M8r.Repo.Sack", "green"),
        "Drink" | "Nuka" | "Liquor" | "Beer" => ("M8r.Fo4Misc.BottleExtract", "blue"),
        "Aid" | "Stimpak" | "MedSyringe" | "MedSyringeGreen" | "MedSyringeOrange"
        | "MedInhalor" | "MedRobot" | "MedPills" | "MedPackRed" | "RadAway" | "RadX" => {
            ("M8r.Made.MedPack", "red")
        }
        "Chem" | "DrugSyringe" | "DrugSyringeRed" | "DrugSyringeOrange" | "DrugSyringePurple"
        | "DrugPills" | "DrugPillsBlue" | "DrugPillsPurple" | "DrugPillsOrange"
        | "DrugInhalor" | "StealthBoy" | "SyringerDart" => ("M8r.Repo.MedPills", "purple"),
        "Key" | "Password" | "Passcard" | "Lockpick" => ("M8r.Repo.Key", "gold"),
        "Note" | "NoteMisc" | "NotePubOcc" => ("M8r.Repo.Paper2", "gray87"),
        "Holotape" | "HolotapeP" | "HolotapeT" | "HolotapeV" | "Game" | "Settings" | "Device" => {
            ("M8r.Made.Holotape", "cyan")
        }
        "AmmoCaliber" => ("M8r.Repo.Bullets", "gold"),
        "AmmoShells" => ("M8r.Fo4Wpn.AmmoShells", "gold"),
        "AmmoEnergy" => ("M8r.Repo.Battery", "gold"),
        "AmmoCannon" => ("M8r.Fo4Wpn.CannonBall", "gold"),
        "AmmoMissile" => ("M8r.Fo4Wpn.Missile", "gold"),
        "FusionCore" => ("M8r.Made.Core", "gold"),
        "Ammo" => ("M8r.Fo4Wpn.Ammo", "gold"),
        "Resource" | "Scrap" | "Currency" => ("M8r.Repo.Ingot", "gold"),
        "Trash" => ("M8r.Repo.Trash", "gray50"),
        "PerkBobblehead" | "PerkMag" | "Collectible" | "Valuable" | "Unique" => {
            ("M8r.Fo4Misc.Star", "gold")
        }
        "Mod" => ("M8r.Repo.Mod", "cyan"),
        _ => ("M8r.Repo.Sack", "gray87"),
    }
}

fn own_fallui_xml() -> (String, String) {
    let mut tags = String::from(
        "<?xml version=\"1.0\"?>\n<TagConfiguration>\n  <config author=\"ModSmith\" title=\"ModSmith Item Sorter\" tagWrapper=\"SQUARE_BRACKET\" subtitleMarker=\"PIPE\" />\n  <uses>\n    <tagCategories path=\"ItemSorter/ModSmith/ModSmith Categories.xml\" translation=\"ItemSorter/ModSmith/Translation/ModSmithCategories_${LANGUAGE_CODE}.txt\" />\n  </uses>\n  <tags iconLibraryFile=\"FallUI_IconLib.swf\">\n",
    );
    for tag in FIS2_TAGS {
        let (icon, color) = tag_icon_color(tag);
        tags.push_str(&format!(
            "    <tag keyword=\"{}\" icon=\"{}\" colorname=\"{}\" />\n",
            xml_escape(tag), icon, color
        ));
    }
    tags.push_str("  </tags>\n</TagConfiguration>\n");

    let groups: [(&str, &str, &str, &str); 31] = [
        ("all", "Pack", "All", ""),
        ("melee", "Unarmed", "Melee", "Unarmed,Melee,MeleeOneHand,MeleeTwoHand,BoxingGlove,Gauntlet,PowerFist,Knuckles,BaseballBat,SuperSledge,TireIron,WalkingCane,PoolCue,RollingPin,LeadPipe,Baton,PipeWrench,Board,PaddleBall,CombatKnife,SwitchBlade,Shish,Sword,RevDword,Machete,Ripper,Axe,PoleHook"),
        ("pistols", "Pistol", "Pistols", "Pistol,10mm,TheDeliverer,44P,InstitutePistol,PipeRevolver,LaserPistol,PlasmaPistol,AlienGun,FlareGun,ThirstZapper,AcidSoaker,Gamma"),
        ("shotguns", "Shotgun", "Shotguns", "Shotgun,DoubleShotgun"),
        ("rifles", "Rifle", "Rifles", "Ranged,Cryo,Syringer,PipeRifle,Leveraction,Rifle,InstituteRifle,HuntingRifle,Railway,GaussRifle,LaserRifle,PlasmaRifle,RadiumRifle,HarpoonGun,LaserMusket,HandmadeRifle,CombatRifle,AssaultRifle,SMB"),
        ("heavies", "Minigun", "Heavy", "Minigun,Gatling,Flamethrower,JunkJet,Cannon,Rocketlauncher,Fatman"),
        ("explosives", "Grenade", "Explosives", "Grenade,GrenadeCryo,GrenadePlasma,GrenadePulse,Molotov,Mine,MineCryo,MinePlasma,MinePulse,MineBottlecap,Trap"),
        ("clothes", "Clothes", "Clothing", "Clothes,Hat,Cap,Bandana,Eyes,Mask,GasMask,FullGasMask,Neck,Ring,Gloves,Underwear,FullOutfit,Dress,ProtectionSuit,Pack"),
        ("armors", "Armor", "Armor", "Armor,Helm,FullHelm,FullArmor,VaultSuit,Holster,ArmL,ArmR,LegL,LegR,Torso,SetRaider,SetLeather,SetMetal,SetMarine,SetCombat,SetSynth,SetDCGuard,SetCustom,SetRobot"),
        ("powerarmors", "PowerArmor", "Power Armor", "PowerArmor,PA_Raider,T45,T51,T60,X01,PowerHelm,PowerTorso,PowerArmL,PowerArmR,PowerLegL,PowerLegR,Jetpack"),
        ("nonhuman", "NonHuman", "Non-human", "NonHuman,SuperMutant"),
        ("meds", "Aid", "Medicine", "Aid,Stimpak,MedSyringe,MedSyringeGreen,MedSyringeOrange,MedInhalor,MedRobot,MedPills,MedPackRed,RadAway,RadX"),
        ("drugs", "Chem", "Drugs", "Chem,DrugSyringe,DrugSyringeRed,DrugSyringeOrange,DrugSyringePurple,DrugPills,DrugPillsBlue,DrugPillsPurple,DrugPillsOrange,DrugInhalor,StealthBoy,SyringerDart"),
        ("foods", "Food", "Food", "Food,RadFood,Soup,Stew,Steak,FoodStick,Meat,Vegetables,Leaf,Shroom,Cake,Boxed,Canned"),
        ("drinks", "Drink", "Drinks", "Drink,Nuka,Liquor,Beer"),
        ("valuables", "Collectible", "Valuables", "Unique,Collectible,Valuable"),
        ("bobbleheads", "PerkBobblehead", "Bobbleheads", "PerkBobblehead"),
        ("mags", "PerkMag", "Magazines", "PerkMag"),
        ("ammo", "Ammo", "Ammo", "Ammo,AmmoCaliber,AmmoShells,AmmoEnergy,AmmoCannon,AmmoMissile,FusionCore"),
        ("keys", "Key", "Keys", "Key,Password,Passcard,Lockpick"),
        ("notes", "Note", "Notes", "Note,NoteMisc,NotePubOcc"),
        ("holos", "Holotape", "Holotapes", "Holotape,HolotapeP,HolotapeT,HolotapeV,Game"),
        ("trash", "Trash", "Trash", "Trash"),
        ("misc_other", "Other", "Misc", "Other,OtherALCH,Mod,Settings,Device"),
        ("junk_bottles", "Bottle", "Bottles", "Bottle"),
        ("junk_currency", "Currency", "Currency", "Currency"),
        ("resources", "Resource", "Resources", "Resource"),
        ("scraps", "Scrap", "Scrap", "Scrap"),
        ("fusioncores", "Ammo", "Fusion cores", "FusionCore"),
        ("ammo_caliber", "AmmoCaliber", "Ammo calibers", "AmmoCaliber"),
        ("ammo_shells", "Ammo", "Shells", "AmmoShells"),
    ];
    let mut cats = String::from(
        "<?xml version=\"1.0\"?>\n<TagCategories>\n  <uses>\n    <mcmIni modName=\"FallUI\" />\n  </uses>\n  <taggroups>\n",
    );
    for (id, icontag, name, tags) in groups {
        if id == "all" {
            cats.push_str(&format!(
                "    <taggroup id=\"all\" icontag=\"Pack\" name=\"«{}»\" />\n",
                xml_escape(name)
            ));
        } else {
            cats.push_str(&format!(
                "    <taggroup id=\"{}\" icontag=\"{}\" name=\"«{}»\" tags=\"{}\" />\n",
                xml_escape(id), xml_escape(icontag), xml_escape(name), xml_escape(tags)
            ));
        }
    }
    cats.push_str(
        "  </taggroups>\n  <pipboy>\n    <tab id=\"pip_weapons\" tab=\"WEAPONS\" src=\"WEAPONS\" taggroups=\"all,melee,pistols,shotguns,rifles,heavies,explosives\" />\n    <tab id=\"pip_apparel\" tab=\"APPAREL\" src=\"APPAREL\" taggroups=\"all,clothes,armors,powerarmors,nonhuman\" />\n    <tab id=\"pip_aid\" tab=\"AID\" src=\"AID\" taggroups=\"all,meds,drugs,foods,drinks\" />\n    <tab id=\"pip_misc\" tab=\"MISC\" src=\"MISC\" taggroups=\"all,valuables,bobbleheads,mags,keys,notes,holos,trash,misc_other\" />\n    <tab id=\"pip_junk\" tab=\"JUNK\" src=\"JUNK\" taggroups=\"all,resources,scraps,junk_bottles,junk_currency,misc_other\" />\n    <tab id=\"pip_ammo\" tab=\"AMMO\" src=\"AMMO\" taggroups=\"all,fusioncores,ammo_caliber,ammo_shells,ammo_energy,ammo_cannon,ammo_missiles,ammo_other\" />\n  </pipboy>\n  <container>\n    <tab id=\"con_all\" src=\"ALL\" icontag=\"Pack\" name=\"Inventory\" />\n    <tab id=\"con_favs\" src=\"FAVS\" icontag=\"Unique\" name=\"Favorites\" />\n    <tab id=\"con_weapons\" src=\"WEAPONS\" icontag=\"Ranged\" name=\"Weapons\" taggroups=\"melee,pistols,shotguns,rifles,heavies,explosives\" />\n    <tab id=\"con_apparel\" src=\"APPAREL\" icontag=\"Clothes\" name=\"Apparel\" taggroups=\"clothes,armors,powerarmors,nonhuman\" />\n    <tab id=\"con_aid\" src=\"AID\" icontag=\"Aid\" name=\"Aid\" taggroups=\"meds,drugs,foods,drinks\" />\n    <tab id=\"con_misc\" src=\"MISC\" icontag=\"Other\" name=\"Misc\" taggroups=\"valuables,bobbleheads,mags,ammo,keys,notes,holos,trash,misc_other\" />\n    <tab id=\"con_junk\" src=\"JUNK\" icontag=\"Scrap\" name=\"Junk\" taggroups=\"resources,scraps,junk_bottles,junk_currency,misc_other\" />\n    <tab id=\"con_mods\" src=\"MODS\" icontag=\"Mod\" name=\"Mods\" />\n    <tab id=\"con_ammo\" src=\"AMMO\" icontag=\"AmmoCaliber\" name=\"Ammo\" taggroups=\"fusioncores,ammo_caliber,ammo_shells,ammo_energy,ammo_cannon,ammo_missiles,ammo_other\" />\n  </container>\n</TagCategories>\n",
    );
    // Add remaining ammo groups via a second pass for readability is unnecessary;
    // append the ammo subgroup definitions before closing taggroups.
    let extra = "    <taggroup id=\"ammo_energy\" icontag=\"AmmoEnergy\" name=\"Energy ammo\" tags=\"AmmoEnergy\" />\n    <taggroup id=\"ammo_cannon\" icontag=\"AmmoCannon\" name=\"Cannon ammo\" tags=\"AmmoCannon\" />\n    <taggroup id=\"ammo_missiles\" icontag=\"AmmoMissile\" name=\"Missiles\" tags=\"AmmoMissile\" />\n    <taggroup id=\"ammo_other\" icontag=\"Ammo\" name=\"Other ammo\" tags=\"Ammo\" />\n";
    cats = cats.replacen("  </taggroups>\n", &format!("{extra}  </taggroups>\n"), 1);
    (tags, cats)
}

fn select_own_fallui_config(data_dir: &Path) -> Result<Option<String>, StudioError> {
    let path = data_dir.join("MCM/Settings/FallUI.ini");
    if !path.is_file() {
        return Ok(None);
    }
    let text = std::fs::read_to_string(&path)?;
    let mut lines: Vec<String> = Vec::new();
    let mut found = false;
    for line in text.lines() {
        let trimmed = line.trim_start();
        if trimmed.starts_with("sItemSorterTagConfig=")
            || trimmed.starts_with(";sItemSorterTagConfig=")
        {
            if !found {
                lines.push(format!("sItemSorterTagConfig={OWN_FALLUI_XML}"));
                found = true;
            }
        } else {
            lines.push(line.to_owned());
        }
    }
    if !found {
        if lines.iter().any(|line| line.trim() == "[ItemSorter]") {
            let mut out = Vec::new();
            for line in lines {
                out.push(line.clone());
                if line.trim() == "[ItemSorter]" {
                    out.push(format!("sItemSorterTagConfig={OWN_FALLUI_XML}"));
                }
            }
            lines = out;
        } else {
            lines.push(format!("[ItemSorter]\nsItemSorterTagConfig={OWN_FALLUI_XML}"));
        }
    }
    let backup = path.with_file_name(format!(
        "FallUI.ini.bak-modsmith-{}",
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0)
    ));
    let _ = std::fs::copy(&path, &backup);
    let mut out = lines.join("\n");
    out.push('\n');
    std::fs::write(&path, out)?;
    Ok(Some(path.display().to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sub(signature: &[u8; 4], payload: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        if payload.len() > u16::MAX as usize {
            out.extend_from_slice(b"XXXX");
            out.extend_from_slice(&4u16.to_le_bytes());
            out.extend_from_slice(&u32::try_from(payload.len()).unwrap().to_le_bytes());
            out.extend_from_slice(signature);
            out.extend_from_slice(&0u16.to_le_bytes());
        } else {
            out.extend_from_slice(signature);
            out.extend_from_slice(&(payload.len() as u16).to_le_bytes());
        }
        out.extend_from_slice(payload);
        out
    }

    fn zstr(value: &str) -> Vec<u8> {
        let mut out = value.as_bytes().to_vec();
        out.push(0);
        out
    }

    fn raw_record(signature: &[u8; 4], form_id: u32, fields: &[([u8; 4], Vec<u8>)]) -> Vec<u8> {
        let mut body = Vec::new();
        for (sig, payload) in fields {
            body.extend_from_slice(&sub(sig, payload));
        }
        let mut out = Vec::new();
        out.extend_from_slice(signature);
        out.extend_from_slice(&(body.len() as u32).to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes());
        out.extend_from_slice(&form_id.to_le_bytes());
        out.extend_from_slice(&[0u8; 4]); // timestamp, version control
        out.extend_from_slice(&131u16.to_le_bytes());
        out.extend_from_slice(&[0u8; 2]);
        out.extend_from_slice(&body);
        out
    }

    fn grup(signature: &[u8; 4], records: &[Vec<u8>]) -> Vec<u8> {
        let mut content = Vec::new();
        for record in records {
            content.extend_from_slice(record);
        }
        let mut out = Vec::new();
        out.extend_from_slice(b"GRUP");
        out.extend_from_slice(&((24 + content.len()) as u32).to_le_bytes());
        out.extend_from_slice(signature);
        out.extend_from_slice(&0i32.to_le_bytes());
        out.extend_from_slice(&[0u8; 8]);
        out.extend_from_slice(&content);
        out
    }

    fn plugin_bytes(masters: &[&str], flags: u32, groups: &[Vec<u8>]) -> Vec<u8> {
        let mut body = Vec::new();
        let mut hedr = [0u8; 12];
        hedr[0..4].copy_from_slice(&1.0f32.to_le_bytes());
        hedr[4..8].copy_from_slice(&0u32.to_le_bytes());
        hedr[8..12].copy_from_slice(&1u32.to_le_bytes());
        body.extend_from_slice(&sub(b"HEDR", &hedr));
        for master in masters {
            body.extend_from_slice(&sub(b"MAST", &zstr(master)));
            body.extend_from_slice(&sub(b"DATA", &0u64.to_le_bytes()));
        }
        let mut out = Vec::new();
        out.extend_from_slice(b"TES4");
        out.extend_from_slice(&(body.len() as u32).to_le_bytes());
        out.extend_from_slice(&flags.to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&131u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&body);
        for group in groups {
            out.extend_from_slice(group);
        }
        out
    }

    fn write_source(dir: &Path, name: &str, bytes: &[u8]) -> ActiveSource {
        let path = dir.join(name);
        std::fs::write(&path, bytes).unwrap();
        let header = records::read_plugin_header(&path).unwrap();
        ActiveSource {
            name: name.to_owned(),
            path,
            order: 0,
            masters: header.masters,
            is_light: header.is_light,
            localized: header.flags & 0x80 != 0,
        }
    }

    #[test]
    fn localized_full_names_resolve_from_string_tables() {
        let dir = tempfile::tempdir().unwrap();
        let strings_dir = dir.path().join("Strings");
        std::fs::create_dir_all(&strings_dir).unwrap();
        // Minimal Fallout 4 .STRINGS table with one id -> "Stimpak".
        let mut bytes = Vec::new();
        bytes.extend_from_slice(&1u32.to_le_bytes());
        let text = b"Stimpak\0";
        bytes.extend_from_slice(&(text.len() as u32).to_le_bytes());
        bytes.extend_from_slice(&0x12345678u32.to_le_bytes());
        bytes.extend_from_slice(&0u32.to_le_bytes());
        bytes.extend_from_slice(text);
        std::fs::write(strings_dir.join("Fallout4_en.STRINGS"), bytes).unwrap();
        let mut resolver = LocalizedStrings::new(dir.path());
        let payload = 0x12345678u32.to_le_bytes();
        assert_eq!(
            resolver.resolve("Fallout4.esm", true, &payload).as_deref(),
            Some("Stimpak")
        );
        // Non-localized literal names keep working.
        assert_eq!(
            resolver.resolve("Mod.esp", false, b"Mod Stimpak\0").as_deref(),
            Some("Mod Stimpak")
        );
    }

    #[test]
    fn strip_tag_prefixes_removes_multiple_existing_tags() {
        assert_eq!(strip_tag_prefixes("[Weapon] 10mm Pistol"), "10mm Pistol");
        assert_eq!(
            strip_tag_prefixes("[Old][Ranged]   Laser Rifle"),
            "Laser Rifle"
        );
        assert_eq!(strip_tag_prefixes("  Plain Name  "), "Plain Name");
        assert_eq!(strip_tag_prefixes("[OnlyTag]"), "[OnlyTag]");
        assert_eq!(strip_tag_prefixes("[A][B]Name"), "Name");
        assert_eq!(strip_tag_prefixes("[] Name"), "[] Name");
    }

    #[test]
    fn rule_matching_and_priority_are_case_insensitive() {
        let mut tags = FisTags::load(None);
        tags.source = "built-in".to_owned();
        let rules = validate_rules(
            vec![
                ItemSortRule {
                    record_types: vec!["weap".to_owned()],
                    edid_contains: vec!["katana".to_owned()],
                    name_contains: vec!["blade".to_owned()],
                    keywords_any: vec!["weaptypemelee".to_owned()],
                    any_contains: Vec::new(),
                    tag: "Sword".to_owned(),
                },
                ItemSortRule {
                    record_types: vec!["ALCH".to_owned()],
                    edid_contains: Vec::new(),
                    name_contains: vec!["special".to_owned()],
                    keywords_any: Vec::new(),
                    any_contains: Vec::new(),
                    tag: "Unique".to_owned(),
                },
                ItemSortRule {
                    record_types: vec!["WEAP".to_owned()],
                    edid_contains: Vec::new(),
                    name_contains: vec!["katana".to_owned()],
                    keywords_any: Vec::new(),
                    any_contains: Vec::new(),
                    tag: "Blade".to_owned(),
                },
            ],
            &tags,
            "test",
        )
        .unwrap_err();
        // "Blade" is not a FIS2 tag; validation rejects it with a clear error.
        assert!(rules.to_string().contains("Blade"));

        let rules = validate_rules(
            vec![
                ItemSortRule {
                    record_types: vec!["weap".to_owned()],
                    edid_contains: vec!["katana".to_owned()],
                    name_contains: vec!["blade".to_owned()],
                    keywords_any: vec!["weaptypemelee".to_owned()],
                    any_contains: Vec::new(),
                    tag: "sword".to_owned(),
                },
                ItemSortRule {
                    record_types: vec!["WEAP".to_owned()],
                    edid_contains: Vec::new(),
                    name_contains: vec!["katana".to_owned()],
                    keywords_any: Vec::new(),
                    any_contains: Vec::new(),
                    tag: "Melee".to_owned(),
                },
            ],
            &tags,
            "test",
        )
        .unwrap();
        assert_eq!(rules[0].tag, "Sword");
        let keywords = vec!["WeapTypeMelee".to_owned()];
        assert_eq!(
            match_user_rules(&rules, "WEAP", "Katana01", "Old World Katana Blade", &keywords),
            Some("Sword")
        );
        // Missing keyword makes the AND rule fail; second rule matches instead.
        assert_eq!(
            match_user_rules(&rules, "WEAP", "Katana01", "Katana", &[]),
            Some("Melee")
        );
        // Wrong record type does not match.
        assert_eq!(
            match_user_rules(&rules, "MISC", "Katana01", "Katana", &keywords),
            None
        );
    }

    #[test]
    fn heuristics_use_fis2_tags() {
        let tags = FisTags::load(None);
        let cases = [
            ("ALCH", "Stimpak", "Stimpak", "Stimpak"),
            ("ALCH", "NukaCola", "Nuka Cola", "Nuka"),
            ("ALCH", "RadAway", "RadAway", "RadAway"),
            ("AMMO", "AmmoFusionCore", "Fusion Core", "FusionCore"),
            ("AMMO", "AmmoLaserCell", "Laser Cell", "AmmoEnergy"),
            ("AMMO", "Ammo10mm", "10mm Round", "AmmoCaliber"),
            ("WEAP", "CombatRifle", "Combat Rifle", "CombatRifle"),
            ("WEAP", "LaserPistol", "Laser Pistol", "LaserPistol"),
            ("WEAP", "SuperSledge", "Super Sledge", "SuperSledge"),
            ("ARMO", "PowerArmor_T45_Helmet", "T-45b Power Helmet", "PowerHelm"),
            ("ARMO", "Armor_VaultSuit", "Vault Suit", "VaultSuit"),
            ("ARMO", "Hat_Fedora", "Fedora", "Hat"),
            ("MISC", "Caps001", "Bottle Caps", "Currency"),
            ("MISC", "Lockpick", "Lockpick", "Lockpick"),
            ("BOOK", "PerkMag_GunsAndBullets", "Guns and Bullets", "PerkMag"),
            ("NOTE", "Holotape_01", "Holotape", "Holotape"),
            ("NOTE", "Passcard_01", "Passcard", "Passcard"),
            ("KEYM", "Key_Test", "Test Key", "Key"),
        ];
        for (signature, edid, name, expected) in cases {
            assert_eq!(builtin_tag(signature, edid, name, &[]), expected);
            assert!(tags.canonical(expected).is_some());
        }
    }

    #[test]
    fn synthetic_sorter_remaps_masters_removes_inrd_and_validates() {
        let dir = tempfile::tempdir().unwrap();

        // Base.esm owns a pistol and a keyword.
        let kwda_base = 0x00000100u32.to_le_bytes().to_vec();
        let inrd = vec![0u8; 4];
        let base = plugin_bytes(
            &[],
            0x1,
            &[
                grup(
                    b"KYWD",
                    &[raw_record(
                        b"KYWD",
                        0x00000100,
                        &[( *b"EDID", zstr("WeapTypePistol") )],
                    )],
                ),
                grup(
                    b"WEAP",
                    &[raw_record(
                        b"WEAP",
                        0x00000200,
                        &[
                            (*b"EDID", zstr("TestPistol")),
                            (*b"FULL", zstr("[Old] Test Pistol")),
                            (*b"KWDA", kwda_base.clone()),
                            (*b"INRD", inrd),
                        ],
                    )],
                ),
            ],
        );
        let other = plugin_bytes(
            &[],
            0x1,
            &[grup(
                b"KYWD",
                &[raw_record(
                    b"KYWD",
                    0x00000300,
                    &[(*b"EDID", zstr("ArmorTypePowerArmor"))],
                )],
            )],
        );
        // Mod.esp masters Other.esm (slot 0) and owns an armor record whose
        // keyword lives in Other.esm and a full name with an existing tag.
        let mod_plugin = plugin_bytes(
            &["Other.esm"],
            0,
            &[grup(
                b"ARMO",
                &[raw_record(
                    b"ARMO",
                    0x01000400,
                    &[
                        (*b"EDID", zstr("TestPowerHelmet")),
                        (*b"FULL", zstr("[Old][Armor] Test Power Helmet")),
                        (*b"KWDA", 0x00000300u32.to_le_bytes().to_vec()),
                        (*b"INRD", vec![1, 2, 3, 4]),
                    ],
                )],
            )],
        );

        let mut sources = vec![
            write_source(dir.path(), "Base.esm", &base),
            write_source(dir.path(), "Other.esm", &other),
            write_source(dir.path(), "Mod.esp", &mod_plugin),
        ];
        for (order, source) in sources.iter_mut().enumerate() {
            source.order = order;
        }
        // Base.esm owns records at slot 0; Mod.esp self slot is 1.
        // Output masters sorted by active order: Base.esm, Other.esm, Mod.esp.
        // Base.esm self slot stays 0; Mod.esp's Other.esm slot 0 -> 1, self 1 -> 2.
        let tags = FisTags::load(None);
        let rules = Vec::new();

        // Mod.esp is active and owns a record; the base WEAP also wins.
        let build = build_sorted_plugin(
            &sources,
            &rules,
            &[],
            &tags,
            DEFAULT_PLUGIN_NAME,
            dir.path(),
        )
        .unwrap();
        assert_eq!(build.items_tagged, 2);
        assert_eq!(build.masters, vec!["Base.esm", "Other.esm", "Mod.esp"]);
        assert_eq!(build.innr_removed, 2);
        assert_eq!(build.tags.get("Pistol"), Some(&1));
        assert_eq!(build.tags.get("PowerHelm"), Some(&1));

        let out_path = dir.path().join(DEFAULT_PLUGIN_NAME);
        std::fs::write(&out_path, &build.bytes).unwrap();
        validate_output_plugin(&out_path, &build.masters, build.items_tagged, &build.tags)
            .unwrap();
        let written = records::read_plugin_records(&out_path).unwrap();
        let armor = written
            .iter()
            .find(|(_, record)| record.signature == "ARMO")
            .unwrap()
            .1
            .clone();
        // Mod.esp self FormID 0x01000400 now maps to output slot 2.
        assert_eq!(armor.raw_form_id, 0x02000400);
        let armor_full = armor
            .fields
            .iter()
            .find(|field| field.signature == "FULL")
            .unwrap();
        assert_eq!(field_text(&armor_full.data), "[PowerHelm] Test Power Helmet");
        assert!(!armor.fields.iter().any(|field| field.signature == "INRD"));
        // Keyword from Other.esm (old slot 0) remapped to output slot 1.
        let armor_kwda = armor
            .fields
            .iter()
            .find(|field| field.signature == "KWDA")
            .unwrap();
        assert_eq!(
            u32::from_le_bytes(armor_kwda.data[0..4].try_into().unwrap()),
            0x01000300
        );

        let weap = written
            .iter()
            .find(|(_, record)| record.signature == "WEAP")
            .unwrap()
            .1
            .clone();
        assert_eq!(weap.raw_form_id, 0x00000200);
        let weap_full = weap
            .fields
            .iter()
            .find(|field| field.signature == "FULL")
            .unwrap();
        assert_eq!(field_text(&weap_full.data), "[Pistol] Test Pistol");

        // Excluded source plugins are left untouched instead of being overridden.
        let excluded = build_sorted_plugin(
            &sources,
            &rules,
            &["Mod.esp".to_owned()],
            &tags,
            DEFAULT_PLUGIN_NAME,
            dir.path(),
        )
        .unwrap();
        assert_eq!(excluded.items_tagged, 1);
        assert_eq!(excluded.skipped.get("excluded_plugin"), Some(&1));
        assert_eq!(excluded.tags.get("Pistol"), Some(&1));
        assert!(!excluded.tags.contains_key("PowerHelm"));

        // Re-running against sources that include an already tagged winner skips it.
        sources.push(write_source(dir.path(), "Tagged.esp", &plugin_bytes(
            &["Base.esm"],
            0,
            &[],
        )));
    }

    #[test]
    fn synthetic_sort_profile_installs_patch_mod() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path().join("store")).unwrap();
        store.create_profile("test", "fo4").unwrap();

        let game_root = dir.path().join("game");
        let data_dir = game_root.join("Data");
        std::fs::create_dir_all(&data_dir).unwrap();
        let base = plugin_bytes(
            &[],
            0x1,
            &[grup(
                b"ALCH",
                &[raw_record(
                    b"ALCH",
                    0x00000200,
                    &[
                        (*b"EDID", zstr("Stimpak")),
                        (*b"FULL", zstr("Stimpak")),
                    ],
                )],
            )],
        );
        std::fs::write(data_dir.join("Fallout4.esm"), base).unwrap();

        let prefix = dir.path().join("prefix");
        let appdata = prefix
            .join("drive_c")
            .join("users")
            .join("steamuser")
            .join("AppData")
            .join("Local")
            .join("Fallout4");
        std::fs::create_dir_all(&appdata).unwrap();
        std::fs::write(appdata.join("Plugins.txt"), "*Fallout4.esm\n").unwrap();

        let options = ItemSortOptions {
            keep_fis: true,
            dry_run: false,
            rules_path: None,
            install_mod: true,
            enable_in_profile: true,
            output_name: Some("Synthetic Sorter".to_owned()),
            game_path: Some(game_root),
            prefix_path: Some(prefix),
        };
        let report = sort_profile(&store, "test", &options).unwrap();
        assert!(report.items_tagged >= 1);
        assert_eq!(report.tags.get("Stimpak"), Some(&1));
        assert_eq!(report.mod_name.as_deref(), Some("Synthetic Sorter"));
        assert!(report.mod_id.is_some());
        assert!(report.enabled);
        assert_eq!(
            report.output_plugin.as_deref(),
            Some(DEFAULT_PLUGIN_NAME)
        );
        let mod_id = report.mod_id.unwrap();
        let record = store.load_mod(&mod_id).unwrap();
        assert_eq!(record.category.as_deref(), Some("PATCHES"));
        let profile = store.load_profile("test").unwrap();
        assert_eq!(profile.mods.last().map(String::as_str), Some(mod_id.as_str()));
    }

    #[test]
    fn own_fallui_xml_has_complete_tags_and_categories() {
        let (tags, cats) = super::own_fallui_xml();
        assert!(tags.starts_with("<?xml version=\"1.0\"?>\n<TagConfiguration>"));
        assert!(tags.ends_with("</TagConfiguration>\n"));
        assert!(cats.starts_with("<?xml version=\"1.0\"?>\n<TagCategories>"));
        assert!(cats.ends_with("</TagCategories>\n"));
        for tag in super::FIS2_TAGS {
            assert!(tags.contains(&format!("keyword=\"{tag}\"")), "missing tag {tag}");
        }
        for required in [
            "tagCategories path=\"ItemSorter/ModSmith/ModSmith Categories.xml\"",
            "id=\"pip_weapons\"",
            "id=\"pip_apparel\"",
            "id=\"pip_ammo\"",
            "id=\"con_weapons\"",
            "name=\"«Holotapes»\"",
        ] {
            assert!(cats.contains(required) || tags.contains(required), "missing {required}");
        }
        let icontags: Vec<&str> = cats
            .split("icontag=\"")
            .skip(1)
            .map(|part| part.split('"').next().unwrap_or(""))
            .collect();
        for icontag in icontags {
            assert!(
                tags.contains(&format!("keyword=\"{icontag}\"")),
                "icontag {icontag} has no tag definition"
            );
        }
    }
    #[test]
    fn obts_remaps_all_seven_byte_entries_and_preserves_tail_bytes() {
        let mut data = vec![0u8; 18 + 2 * 7];
        data[0..4].copy_from_slice(&2u32.to_le_bytes());
        data[18..22].copy_from_slice(&0x01000F9Du32.to_le_bytes());
        data[22..25].copy_from_slice(&[0x00, 0x00, 0x01]);
        data[25..29].copy_from_slice(&0x01000FA1u32.to_le_bytes());
        data[29..32].copy_from_slice(&[0x00, 0x00, 0x01]);
        let ids: HashSet<u32> = [0x000F9D, 0x000FA1].into_iter().collect();
        let changed = vec![ChangedSlot {
            old_slot: 1,
            new_slot: 0x32,
            form_ids: Some(ids),
        }];
        assert!(remap_obts_form_ids(&mut data, &changed));
        assert_eq!(&data[18..22], &0x32000F9Du32.to_le_bytes());
        assert_eq!(&data[22..25], &[0x00, 0x00, 0x01]);
        assert_eq!(&data[25..29], &0x32000FA1u32.to_le_bytes());
        assert_eq!(&data[29..32], &[0x00, 0x00, 0x01]);
        let mut truncated = vec![0u8; 18];
        truncated[0..4].copy_from_slice(&2u32.to_le_bytes());
        assert!(!remap_obts_form_ids(&mut truncated, &changed));
    }

}
