use std::path::{Path, PathBuf};

use clap::{Parser, Subcommand};
use modsmith_core::collections;
use modsmith_core::deploy::{self, DeployOptions};
use modsmith_core::error::Error as CoreError;
use modsmith_core::games;
use modsmith_core::bethesda_ini;
use modsmith_core::launch;
use modsmith_core::menu_repair as menu_repair_core;
use modsmith_core::menus;
use modsmith_core::nexus::{NexusClient, NexusError, UserValidation};
use modsmith_core::nxm;
use modsmith_core::plugins;
use modsmith_core::precombines;
use modsmith_core::settlements;
use modsmith_core::store::Store;
use modsmith_studio::itemsort;
use modsmith_studio::settlement_helper;
use modsmith_studio::settlement_patch;
use modsmith_studio::weights::{self, VertexSelection};
use modsmith_studio::{assets, materials, menu, menu_repair, morph, plugin, precombine_build, render, slider};

const SCHEMA_VERSION: u32 = 1;

#[derive(Parser)]
#[command(
    name = "modsmith",
    version,
    about = "Linux-native mod manager and 3D studio"
)]
struct Cli {
    /// Emit a single machine-readable JSON envelope on stdout
    #[arg(long, global = true)]
    json: bool,
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
#[allow(clippy::large_enum_variant)]
enum Command {
    /// Nexus Mods account and API checks
    Nexus {
        #[command(subcommand)]
        command: NexusCommand,
    },
    /// Game installation detection
    Games {
        #[command(subcommand)]
        command: GamesCommand,
    },
    /// Persistent game paths, launch command and downloads folder preference
    Config {
        #[command(subcommand)]
        command: ConfigCommand,
    },
    /// Manage mods in the content-addressed store
    Mods {
        #[command(subcommand)]
        command: ModsCommand,
    },
    /// MenuMaker: custom Fallout 4 workshop menus from cataloged COBJ items
    #[command(name = "menumaker")]
    MenuMaker {
        #[command(subcommand)]
        command: MenuMakerCommand,
    },
    /// MenuRepair: compare Fallout 4 workshop menu lists and build repair patches
    #[command(name = "menurepair")]
    MenuRepair {
        #[command(subcommand)]
        command: MenuRepairCommand,
    },
    /// Read/edit Bethesda game INI files (Fallout, Skyrim, Starfield, Oblivion, ...)
    #[command(name = "ini")]
    Ini {
        #[command(subcommand)]
        command: IniCommand,
    },
    /// Precombines Baker integration: status/settings, Offline Baker and precombine impact audit
    Precombines {
        #[command(subcommand)]
        command: PrecombinesCommand,
    },
    /// Fallout 4 settlements: list, precombine/previs audit, discover bat and CELL override patches
    Settlements {
        #[command(subcommand)]
        command: SettlementsCommand,
    },
    /// Manage profiles
    Profiles {
        #[command(subcommand)]
        command: ProfilesCommand,
    },
    /// Deploy a profile's enabled mods into the game directory
    Deploy {
        #[arg(long)]
        profile: String,
        /// Override the game install directory (or its Data directory)
        #[arg(long)]
        game_path: Option<PathBuf>,
        /// Show the plan without touching any files
        #[arg(long)]
        dry_run: bool,
        /// Allow overwriting or replacing files not managed by this deploy
        #[arg(long)]
        force: bool,
        /// Confirm destructive actions
        #[arg(long)]
        yes: bool,
    },
    /// Deploy, sync plugins (Fallout 4) and launch a profile via Steam
    Play {
        #[arg(long)]
        profile: String,
        /// Override the game install directory (or its Data directory)
        #[arg(long)]
        game_path: Option<PathBuf>,
        /// Override the Proton prefix directory for Fallout 4 plugins.txt
        #[arg(long)]
        prefix_path: Option<PathBuf>,
        /// Show the deploy/plugin/launch plan without writing or starting anything
        #[arg(long)]
        dry_run: bool,
    },
    /// Remove all files deployed by a profile and restore backups
    Purge {
        #[arg(long)]
        profile: String,
        /// Show the plan without touching any files
        #[arg(long)]
        dry_run: bool,
        /// Confirm removing deployed files
        #[arg(long)]
        yes: bool,
    },
    /// Inspect games, profiles and active deploys
    Status {
        /// Override the game install directory (or its Data directory)
        #[arg(long)]
        game_path: Option<PathBuf>,
    },
    /// Nexus collections (inspect and install)
    Collections {
        #[command(subcommand)]
        command: CollectionsCommand,
    },
    /// Handle nxm:// links from Nexus Mods
    Nxm {
        #[command(subcommand)]
        command: NxmCommand,
    },
    /// Manage generated load order files (Bethesda plugins.txt)
    Plugins {
        #[command(subcommand)]
        command: PluginsCommand,
    },
    /// Native Fallout 4 Item Sorter: FIS2 [Tag] patch generator
    #[command(name = "itemsort")]
    Itemsort {
        #[command(subcommand)]
        command: ItemsortCommand,
    },
    /// Native BodySlide/Outfit Studio core (Wayland/wgpu, no X11)
    Studio {
        #[command(subcommand)]
        command: StudioCommand,
    },
}

#[derive(Subcommand)]
#[allow(clippy::large_enum_variant)]
enum StudioCommand {
    /// List BodySlide slider sets under a BodySlide directory
    Slidersets {
        /// BodySlide data directory (contains SliderSets/ and ShapeData/)
        #[arg(long)]
        dir: PathBuf,
    },
    /// Show sliders and data references of one slider set
    Show {
        #[arg(long)]
        dir: PathBuf,
        #[arg(long)]
        set: String,
        /// Only show sliders whose name contains this text
        #[arg(long)]
        filter: Option<String>,
    },
    /// List slider presets from SliderPresets/
    Presets {
        #[arg(long)]
        dir: PathBuf,
        #[arg(long)]
        set: Option<String>,
    },
    /// Save a slider preset (from an existing preset, defaults, and/or explicit values)
    PresetSave {
        #[arg(long)]
        dir: PathBuf,
        #[arg(long)]
        name: String,
        /// Slider set name stored in the preset (default: base preset's set or first set)
        #[arg(long)]
        set: Option<String>,
        /// Existing preset to start from (slider values copied)
        #[arg(long)]
        base_preset: Option<String>,
        /// Start from all slider defaults of --set
        #[arg(long)]
        defaults: bool,
        /// Slider value Name=Percent (big weights; repeatable)
        #[arg(long = "value")]
        values: Vec<String>,
        /// Small-weight slider value Name=Percent (repeatable)
        #[arg(long = "small-value")]
        small_values: Vec<String>,
        /// Overwrite an existing preset file
        #[arg(long)]
        yes: bool,
    },
    /// Import a preset XML file (e.g. from a mod or old install) into SliderPresets/
    PresetImport {
        #[arg(long)]
        dir: PathBuf,
        #[arg(long)]
        file: PathBuf,
        /// Overwrite an existing preset file with the same name
        #[arg(long)]
        yes: bool,
    },
    /// Inspect a Bethesda plugin (ESP/ESM/ESL): flags, masters, record counts
    PluginInfo {
        #[arg(long)]
        file: PathBuf,
    },
    /// Dump raw subrecords of plugin records with a signature (ARMO/ARMA/COBJ/...)
    PluginRecords {
        #[arg(long)]
        file: PathBuf,
        #[arg(long)]
        sig: String,
        #[arg(long, default_value_t = 3)]
        limit: usize,
    },
    /// Write a minimal Fallout 4 light-master carrier ESL
    PluginCarrier {
        #[arg(long)]
        out: PathBuf,
        #[arg(long)]
        author: Option<String>,
        #[arg(long)]
        description: Option<String>,
    },
    /// Generate a Fallout 4 plugin with a craftable clothing item (ARMO+ARMA+COBJ at chemistry station)
    PluginClothing {
        /// Output plugin path; .esl writes a light master, .esp a regular plugin
        #[arg(long)]
        out: PathBuf,
        /// Display name shown in-game for the crafted clothing item
        #[arg(long)]
        name: String,
        /// Male/third-person NIF path relative to Data/Meshes (leading Meshes/ is stripped)
        #[arg(long)]
        model: String,
        /// Female NIF path relative to Data/Meshes (defaults to --model)
        #[arg(long)]
        model_female: Option<String>,
        /// Optional first-person NIF path relative to Data/Meshes (ARMA MOD4; used for both genders unless female flag is given)
        #[arg(long)]
        first_person_model: Option<String>,
        /// Optional separate female first-person NIF path (ARMA MOD5)
        #[arg(long)]
        first_person_female_model: Option<String>,
        /// Base editor ID (default ModSmith_<sanitized name>)
        #[arg(long)]
        editor_id: Option<String>,
        /// Item value in caps
        #[arg(long, default_value_t = 50)]
        value: u32,
        /// Item weight
        #[arg(long, default_value_t = 1.0)]
        weight: f32,
        /// ARMO slot mask (BOD2) in hex
        #[arg(long, default_value = "7c8")]
        slot_mask: String,
        /// Recipe ingredient <hex-formid>:<count>, repeatable (default 001223C7:4 = 4 cloth)
        #[arg(long = "component")]
        components: Vec<String>,
        /// Recipe category display name shown at the chemistry station
        #[arg(long, default_value = "Clothing")]
        category: String,
        #[arg(long)]
        author: Option<String>,
        #[arg(long)]
        description: Option<String>,
    },
    /// Show skinning bones and weight coverage of a NIF's shapes
    WeightsInfo {
        #[arg(long)]
        nif: PathBuf,
        #[arg(long)]
        shape: Option<String>,
    },
    /// Paint/set/add/subtract bone weights on a FO4 NIF (non-interactive brush)
    WeightsPaint {
        #[arg(long)]
        nif: PathBuf,
        #[arg(long)]
        out: PathBuf,
        #[arg(long)]
        shape: String,
        #[arg(long)]
        bone: String,
        /// Vertex indices / ranges, e.g. "0,1,10-20"
        #[arg(long)]
        vertices: Option<String>,
        /// Sphere selector center "x,y,z" in model space (with --radius)
        #[arg(long)]
        center: Option<String>,
        #[arg(long)]
        radius: Option<f32>,
        #[arg(long, default_value_t = 1.0)]
        weight: f32,
        /// set (default), add, or subtract
        #[arg(long, default_value = "set")]
        mode: String,
        /// Smoothing iterations on the target bone weight
        #[arg(long, default_value_t = 0)]
        smooth: usize,
    },
    /// Conform an outfit set to a body set (derive missing slider data from the body)
    Conform {
        #[arg(long)]
        dir: PathBuf,
        #[arg(long)]
        set: String,
        #[arg(long)]
        body_set: String,
        /// Body project directory (defaults to --dir)
        #[arg(long)]
        body_dir: Option<PathBuf>,
        /// Save the updated project into this directory (copy of the source project)
        #[arg(long)]
        out_dir: Option<PathBuf>,
        /// Modify the source project in place
        #[arg(long)]
        in_place: bool,
        /// Number of nearest reference-body vertices to average
        #[arg(long, default_value_t = 10)]
        max_results: usize,
        /// Laplacian smoothing iterations on the generated offsets
        #[arg(long, default_value_t = 0)]
        smooth: usize,
    },
    /// Convert a body preset/sliders to another body set (CBBE Physics, 3BBB, ...)
    Convert {
        /// Source BodySlide project directory
        #[arg(long)]
        dir: PathBuf,
        /// Source slider set (e.g. "CBBE Body")
        #[arg(long)]
        set: String,
        /// Source preset name (blank = source slider defaults)
        #[arg(long)]
        preset: Option<String>,
        /// Additional source preset XML file (repeatable)
        #[arg(long = "preset-file")]
        preset_files: Vec<PathBuf>,
        /// Override source slider value Name=Percent (repeatable)
        #[arg(long = "value")]
        values: Vec<String>,
        /// Target BodySlide project directory (default: --dir)
        #[arg(long)]
        target_dir: Option<PathBuf>,
        /// Target body slider set (e.g. "CBBE Body Physics" or "3BBB")
        #[arg(long)]
        target_set: String,
        /// Explicit slider mapping Source=Target (repeatable)
        #[arg(long = "map")]
        maps: Vec<String>,
        /// body = build converted target body; outfit = conform source outfit to target body
        #[arg(long, default_value = "body")]
        mode: String,
        /// Body mode: output converted NIF path
        #[arg(long)]
        out: Option<PathBuf>,
        /// Body mode: install converted body as a store mod under the target set OutputPath
        #[arg(long)]
        install_mod: Option<String>,
        /// Enable the installed mod in this profile (implies --install-mod)
        #[arg(long)]
        profile: Option<String>,
        /// Search directory for textures referenced by the installed mod (repeatable)
        #[arg(long = "asset-dir")]
        asset_dirs: Vec<PathBuf>,
        /// FO4 BA2 archive to search for textures (repeatable)
        #[arg(long = "asset-ba2")]
        asset_ba2s: Vec<PathBuf>,
        /// Outfit mode: copy the conformed project to this directory
        #[arg(long)]
        out_dir: Option<PathBuf>,
        /// Outfit mode: modify the source project in place
        #[arg(long)]
        in_place: bool,
        /// Outfit mode: nearest reference-body vertices to average
        #[arg(long, default_value_t = 10)]
        max_results: usize,
        /// Outfit mode: smoothing iterations on generated offsets
        #[arg(long, default_value_t = 0)]
        smooth: usize,
        /// Show the slider mapping/plan only; do not build or write files
        #[arg(long)]
        dry_run: bool,
    },
    /// Create or append a static Studio project from a clothing NIF (e.g. from another mod)
    ImportClothing {
        /// Output project directory (SliderSets/, ShapeData/, SliderPresets/)
        #[arg(long)]
        out_dir: PathBuf,
        /// Project/slider set name (default: "New Outfit" when creating)
        #[arg(long)]
        name: Option<String>,
        /// Clothing/outfit NIF to import
        #[arg(long)]
        nif: PathBuf,
        /// Append shapes to an existing project set instead of creating a new project
        #[arg(long)]
        append: bool,
    },
    /// Create a standalone mashup slider set from shapes of multiple slider sets
    Mashup {
        /// Name of the new slider set / mod
        #[arg(long)]
        name: String,
        /// Output directory for the standalone project (SliderSets/, ShapeData/, SliderPresets/)
        #[arg(long)]
        out_dir: PathBuf,
        /// Source part: "<BodySlide-dir>::<set-name>::<shape1,shape2>" (shapes optional = all)
        #[arg(long = "part", required = true)]
        parts: Vec<String>,
        #[arg(long)]
        output_path: Option<String>,
        #[arg(long)]
        output_file: Option<String>,
    },
    /// Build a morphed NIF from a slider set (BodySlide build)
    Build {
        #[arg(long)]
        dir: PathBuf,
        #[arg(long)]
        set: String,
        #[arg(long)]
        preset: Option<String>,
        /// Additional preset XML file (e.g. from a mod archive; repeatable)
        #[arg(long = "preset-file")]
        preset_files: Vec<PathBuf>,
        #[arg(long = "value")]
        values: Vec<String>,
        /// Output NIF path (optional when --install-mod is used)
        #[arg(long)]
        out: Option<PathBuf>,
        /// Also package the built NIF as a store mod (Data/<OutputPath>/<OutputFile>.nif)
        #[arg(long)]
        install_mod: Option<String>,
        /// Enable the generated mod in this profile (implies --install-mod)
        #[arg(long)]
        profile: Option<String>,
        /// Copy bone weights from this painted NIF (studio-gui S / weights-paint) into the build
        #[arg(long)]
        weights_nif: Option<PathBuf>,
        /// Also include a Fallout 4 carrier ESL with this base name (Data/<name>.esl) in the mod
        #[arg(long)]
        carrier_esl: Option<String>,
        /// Make the built item craftable at the Fallout 4 chemistry station under this name (adds ARMO+ARMA+COBJ plugin)
        #[arg(long)]
        craft_name: Option<String>,
        /// Plugin file name for --craft-name (e.g. MyOutfit.esl or MyOutfit.esp; default <craft name>.esl)
        #[arg(long)]
        craft_plugin: Option<String>,
        /// Recipe ingredient <hex-formid>:<count> for --craft-name (repeatable; default 001223C7:4 cloth)
        #[arg(long = "craft-component")]
        craft_components: Vec<String>,
        /// Base editor ID for generated clothing records
        #[arg(long)]
        craft_editor_id: Option<String>,
        /// Item value in caps for --craft-name
        #[arg(long, default_value_t = 50)]
        craft_value: u32,
        /// Item weight for --craft-name
        #[arg(long, default_value_t = 1.0)]
        craft_weight: f32,
        /// Recipe category display name at the chemistry station
        #[arg(long, default_value = "Clothing")]
        craft_category: String,
        /// Optional first-person NIF copied into the mod for --craft-name (ARMA MOD4; also used for female unless female flag given)
        #[arg(long)]
        first_person_nif: Option<PathBuf>,
        /// Optional separate female first-person NIF for --craft-name (ARMA MOD5)
        #[arg(long)]
        first_person_female_nif: Option<PathBuf>,
        /// Copy --first-person-nif as-is instead of applying the preset morph to it
        #[arg(long)]
        first_person_raw: bool,
        /// Search directory for textures referenced by the built NIF (repeatable)
        #[arg(long = "asset-dir")]
        asset_dirs: Vec<PathBuf>,
        /// FO4 BA2 archive to search for referenced textures (repeatable)
        #[arg(long = "asset-ba2")]
        asset_ba2s: Vec<PathBuf>,
        #[arg(long)]
        screenshot: Option<PathBuf>,
        #[arg(long, default_value_t = 800)]
        width: u32,
        #[arg(long, default_value_t = 600)]
        height: u32,
    },
    /// Mass-build all (or selected) slider sets with one preset, like BodySlide batch build
    #[command(alias = "build-all")]
    Batch {
        #[arg(long)]
        dir: PathBuf,
        #[arg(long)]
        preset: Option<String>,
        /// Additional preset XML file (e.g. from a mod archive; repeatable)
        #[arg(long = "preset-file")]
        preset_files: Vec<PathBuf>,
        #[arg(long = "value")]
        values: Vec<String>,
        /// Only build sets whose name contains this text
        #[arg(long)]
        filter: Option<String>,
        /// Build only this set name (exact, case-insensitive; repeatable)
        #[arg(long = "set")]
        sets: Vec<String>,
        /// Exclude this set name (exact, case-insensitive; repeatable)
        #[arg(long = "exclude")]
        excludes: Vec<String>,
        /// Build into this directory with Data-relative layout (Meshes/...)
        #[arg(long)]
        out_dir: Option<PathBuf>,
        /// Package all built files as a store mod
        #[arg(long)]
        install_mod: Option<String>,
        /// Enable the installed batch mod in this profile (implies --install-mod)
        #[arg(long)]
        profile: Option<String>,
        /// Duplicate OutputPath/OutputFile policy: first (default: build one winner per conflicting output), skip, last, error
        #[arg(long, default_value = "first")]
        on_conflict: String,
        /// Allow installing/enabling a partial batch that omits slider sets (normally refused so no outfits are skipped)
        #[arg(long)]
        allow_partial: bool,
        /// Optional first-person source NIF; for each built set a morphed `<OutputFile>_1st.nif` is written next to it
        #[arg(long)]
        first_person_nif: Option<PathBuf>,
        /// Copy --first-person-nif raw for every set instead of morphed with that set's preset
        #[arg(long)]
        first_person_raw: bool,
    },
    /// Scan, inspect and apply Fallout 4 material swaps (BGSM/BGEM)
    Materials {
        #[command(subcommand)]
        command: MaterialsCommand,
    },
    /// Apply slider morphs and optionally render an offscreen preview PNG
    Morph {
        #[arg(long)]
        dir: PathBuf,
        #[arg(long)]
        set: String,
        #[arg(long)]
        preset: Option<String>,
        /// Slider value in percent, e.g. --value Breasts=40 (repeatable)
        #[arg(long = "value")]
        values: Vec<String>,
        /// Write a rendered preview PNG (wgpu; works without DISPLAY/XWayland)
        #[arg(long)]
        screenshot: Option<PathBuf>,
        #[arg(long, default_value_t = 800)]
        width: u32,
        #[arg(long, default_value_t = 600)]
        height: u32,
    },
}

#[derive(Subcommand)]
#[allow(clippy::large_enum_variant)]
enum MaterialsCommand {
    /// Scan material roots for BGSM/BGEM files
    Scan {
        /// Data/mod root containing Materials/ (repeatable; default: FO4 mods + game Data)
        #[arg(long = "root")]
        roots: Vec<PathBuf>,
        /// Only list materials whose name/path/source/texture matches this text
        #[arg(long)]
        filter: Option<String>,
        /// Override Fallout 4 install/Data directory for default roots
        #[arg(long)]
        game_path: Option<PathBuf>,
    },
    /// Inspect material slots (shape, material path, texture paths) of a NIF
    Inspect {
        #[arg(long)]
        nif: PathBuf,
    },
    /// Apply a static material swap to a NIF and/or build a store mod zip
    Apply {
        #[arg(long)]
        nif: PathBuf,
        /// Swap rule: "<selector>=<replacement>" where selector is "*", a shape
        /// name or a material path; without "=" the replacement applies to all shapes.
        #[arg(long = "replace")]
        replaces: Vec<String>,
        /// Extra material search roots (repeatable)
        #[arg(long = "root")]
        roots: Vec<PathBuf>,
        /// FO4 BA2 archive used to resolve replacement textures (repeatable)
        #[arg(long = "ba2")]
        ba2s: Vec<PathBuf>,
        /// Write the modified NIF to this path (requires --yes to overwrite)
        #[arg(long)]
        out: Option<PathBuf>,
        /// Data-relative mesh path for --install-mod (e.g. Meshes/Armor/Coat.nif)
        #[arg(long)]
        mesh_path: Option<String>,
        /// Package the swapped NIF + materials + textures as a store mod
        #[arg(long)]
        install_mod: Option<String>,
        /// Also swap sibling NIFs in the same folder that share a replaced material (e.g. _1st.nif)
        #[arg(long)]
        include_siblings: bool,
        /// Enable the installed mod in this profile (implies --install-mod)
        #[arg(long)]
        profile: Option<String>,
        /// Load-order category for the installed mod
        #[arg(long, default_value = "OUTFITS & APPEARANCE")]
        category: String,
        /// Do not bundle textures referenced by the replacement material
        #[arg(long)]
        no_bundle_textures: bool,
        /// Build a dynamic Armor Workbench skin mod (MSWP + OMOD plugin + craftable item) instead of rewriting the NIF
        #[arg(long)]
        workbench: bool,
        /// Display name of the craftable workbench-skin item (default: --install-mod name)
        #[arg(long)]
        workbench_item: Option<String>,
        /// Workbench modification display name (default: replacement material name)
        #[arg(long)]
        workbench_skin: Option<String>,
        /// Armor Workbench attach-point / category label (default: Appearance)
        #[arg(long)]
        workbench_label: Option<String>,
        /// Plugin file name for --workbench (e.g. MySkin.esl or MySkin.esp; default ModSmith_<item>.esl)
        #[arg(long)]
        workbench_plugin: Option<String>,
        /// Armor Workbench recipe ingredient <hex-formid>:<count> (repeatable; default free)
        #[arg(long = "workbench-component")]
        workbench_components: Vec<String>,
        /// Override an existing ARMO instead of creating a new craftable item:
        /// <plugin-path-or-name>[:<0xFormID|editor-id>] (omitted selector = the plugin's only ARMO)
        #[arg(long = "workbench-existing-armor")]
        workbench_existing_armor: Option<String>,
        /// First-person mesh path for a new craftable workbench item (ARMA MOD4; default auto-detected sibling 1st-person NIF)
        #[arg(long = "workbench-first-person")]
        workbench_first_person: Option<String>,
        /// Separate female first-person mesh path for a new craftable workbench item (ARMA MOD5)
        #[arg(long = "workbench-first-person-female")]
        workbench_first_person_female: Option<String>,
        /// Do not auto-detect sibling first-person NIFs for a new craftable workbench item
        #[arg(long)]
        no_auto_first_person: bool,
        /// Override Fallout 4 install/Data directory for default roots
        #[arg(long)]
        game_path: Option<PathBuf>,
        /// Show the swap plan without writing output/mod
        #[arg(long)]
        dry_run: bool,
        /// Confirm overwriting an existing --out file
        #[arg(long)]
        yes: bool,
    },
}

#[derive(Subcommand)]
enum PluginsCommand {
    /// Rewrite Plugins.txt for a deployed Fallout 4 or Starfield profile in category load order
    Sync {
        #[arg(long)]
        profile: String,
        /// Override the game install directory (or its Data directory)
        #[arg(long)]
        game_path: Option<PathBuf>,
        /// Override the Proton prefix directory (contains drive_c)
        #[arg(long)]
        prefix_path: Option<PathBuf>,
        /// Show the planned plugins.txt without writing it
        #[arg(long)]
        dry_run: bool,
        /// Sort managed plugins with the Fallout 4 LOOT masterlist before writing
        #[arg(long)]
        loot: bool,
        /// Explicit LOOT masterlist YAML (implies --loot)
        #[arg(long)]
        loot_masterlist: Option<PathBuf>,
        /// Explicit LOOT userlist YAML (implies --loot; overrides masterlist rules)
        #[arg(long)]
        loot_userlist: Option<PathBuf>,
    },
    /// Browse every record of one active non-base Fallout 4 plugin (read-only)
    Records {
        #[arg(long)]
        profile: String,
        #[arg(long)]
        plugin: String,
        #[arg(long)]
        game_path: Option<PathBuf>,
        #[arg(long)]
        prefix_path: Option<PathBuf>,
        #[arg(long)]
        loot: bool,
        #[arg(long)]
        loot_masterlist: Option<PathBuf>,
        #[arg(long)]
        loot_userlist: Option<PathBuf>,
        /// Filter by signature, FormID, EDID, FULL or record offset (case-insensitive)
        #[arg(long)]
        filter: Option<String>,
        /// Maximum records to return (0 = all)
        #[arg(long, default_value_t = 200)]
        limit: usize,
    },
    /// Clean ITM + UDR records of one active Fallout 4 mod plugin (dry-run or write output / install PATCHES mod)
    Clean {
        #[arg(long)]
        profile: String,
        #[arg(long)]
        plugin: String,
        #[arg(long)]
        game_path: Option<PathBuf>,
        #[arg(long)]
        prefix_path: Option<PathBuf>,
        #[arg(long)]
        loot: bool,
        #[arg(long)]
        loot_masterlist: Option<PathBuf>,
        #[arg(long)]
        loot_userlist: Option<PathBuf>,
        /// Write the cleaned plugin to this path
        #[arg(long)]
        out: Option<PathBuf>,
        /// Package the cleaned plugin as store mod `Cleaned <plugin>` in PATCHES, enabled last
        #[arg(long)]
        install_mod: bool,
        /// Only report counts; write/install nothing
        #[arg(long)]
        dry_run: bool,
        /// Delete deleted NAVM records too (dangerous: affects navmesh/NAVI; requires --yes)
        #[arg(long)]
        delete_deleted_navmeshes: bool,
        /// Confirm deleting deleted NAVM records
        #[arg(long)]
        yes: bool,
    },
    /// Remove provably-unused trailing masters from one active mod plugin
    CleanMasters {
        #[arg(long)]
        profile: String,
        #[arg(long)]
        plugin: String,
        #[arg(long)]
        game_path: Option<PathBuf>,
        #[arg(long)]
        prefix_path: Option<PathBuf>,
        #[arg(long)]
        loot: bool,
        #[arg(long)]
        loot_masterlist: Option<PathBuf>,
        #[arg(long)]
        loot_userlist: Option<PathBuf>,
        #[arg(long)]
        out: Option<PathBuf>,
        #[arg(long)]
        install_mod: bool,
        #[arg(long)]
        dry_run: bool,
    },
    /// Create or append a single-record override (with optional field/flag edits) from a conflict
    Override {
        #[arg(long)]
        profile: String,
        /// Conflict key as shown by `plugins conflicts` (owner:XXXXXX)
        #[arg(long, long = "key")]
        record_key: String,
        /// Source provider plugin to copy (default: winning/last provider)
        #[arg(long)]
        source_plugin: Option<String>,
        /// Set/replace a field spec SIG:HEXBYTES, SIG:hex:BYTES or SIG:text:TEXT (repeatable)
        #[arg(long = "set")]
        field_sets: Vec<String>,
        /// Remove all subrecords with this 4-byte signature (repeatable)
        #[arg(long = "delete")]
        field_deletes: Vec<String>,
        /// Record flags override (hex, e.g. 0x00000000; default source flags)
        #[arg(long)]
        flags: Option<String>,
        /// New plugin filename for --out/--install-mod (default <owner>_Override.esp)
        #[arg(long)]
        plugin_name: Option<String>,
        /// Write a new plugin file to this path
        #[arg(long)]
        out: Option<PathBuf>,
        /// Package as a new `Override <plugin>` store mod in PATCHES, enabled last
        #[arg(long)]
        install_mod: bool,
        /// Append/replace into the store base mod with this plugin filename (e.g. SlocumJoePatch.esp)
        #[arg(long)]
        base_plugin: Option<String>,
        #[arg(long)]
        game_path: Option<PathBuf>,
        #[arg(long)]
        prefix_path: Option<PathBuf>,
        #[arg(long)]
        loot: bool,
        #[arg(long)]
        loot_masterlist: Option<PathBuf>,
        #[arg(long)]
        loot_userlist: Option<PathBuf>,
    },
    /// Create a new record (allocated FormID) inside the store base mod for a plugin file
    NewRecord {
        #[arg(long)]
        profile: String,
        /// Active base plugin filename in a store mod `Base <plugin>`
        #[arg(long)]
        base_plugin: String,
        /// 4-byte record signature (e.g. KYWD)
        #[arg(long)]
        signature: String,
        /// Optional Editor ID (written as EDID zstring)
        #[arg(long)]
        editor_id: Option<String>,
        /// Additional field specs SIG:HEXBYTES / SIG:hex:BYTES / SIG:text:TEXT (repeatable)
        #[arg(long = "set")]
        field_sets: Vec<String>,
        #[arg(long)]
        flags: Option<String>,
    },
    /// List records provided by at least two active Fallout 4 plugins (read-only)
    Conflicts {
        #[arg(long)]
        profile: String,
        /// Override the game install directory (or its Data directory)
        #[arg(long)]
        game_path: Option<PathBuf>,
        /// Override the Proton prefix directory (contains drive_c)
        #[arg(long)]
        prefix_path: Option<PathBuf>,
        /// Apply LOOT masterlist/userlist order before resolving conflicts
        #[arg(long)]
        loot: bool,
        /// Explicit LOOT masterlist YAML (implies --loot)
        #[arg(long)]
        loot_masterlist: Option<PathBuf>,
        /// Explicit LOOT userlist YAML (implies --loot)
        #[arg(long)]
        loot_userlist: Option<PathBuf>,
        /// Filter by FormID, editor ID, name, signature or plugin name (case-insensitive)
        #[arg(long)]
        filter: Option<String>,
        /// Maximum number of conflicts returned in JSON/human output (0 = all)
        #[arg(long, default_value_t = 100)]
        limit: usize,
    },
}

#[derive(Subcommand)]
enum ItemsortCommand {
    /// Build (and by default install) a Fallout 4 FIS2 [Tag] item sorter patch for a profile.
    ///
    /// Scans the active load order (last provider wins per canonical FormID),
    /// tags ALCH/AMMO/ARMO/BOOK/KEYM/MISC/NOTE/WEAP records in FULL with a
    /// FIS2 [Tag] prefix, removes INRD from tagged WEAP/ARMO records, and
    /// writes one uncompressed ESP. Unless --dry-run is given, the plugin is
    /// installed as a store mod in PATCHES (default name "ModSmith Item Sorter").
    ///
    /// User rules JSON (optional; --rules <file>, otherwise
    /// <store>/state/itemsort_rules.json or ~/.local/share/modsmith/itemsort_rules.json):
    ///   {"rules":[{"record_types":["WEAP"],"edid_contains":["katana"],
    ///              "name_contains":["katana"],"keywords_any":["WeaponTypeMelee"],
    ///              "any_contains":["katana","wakizashi"],"tag":"Sword"}]}
    /// All specified fields are AND; arrays are OR; edid/name/keyword matches
    /// are case-insensitive substrings; any_contains matches EDID, FULL name or
    /// resolved keyword EDIDs. Rules run before built-in heuristics
    /// and first match wins. tag must be a known FIS2 tag (see `itemsort tags`).
    ///
    /// Limitations: INRD is removed but INNR records/subrecords are not
    /// rewritten; heuristics are approximate; light-plugin (ESL) winners are
    /// skipped; no in-game test. This command does not deploy automatically.
    Build {
        #[arg(long)]
        profile: String,
        /// Analyze and validate in a temporary directory; do not install or modify the profile
        #[arg(long)]
        dry_run: bool,
        /// Optional user rules JSON file
        #[arg(long)]
        rules: Option<PathBuf>,
        /// Install as a PATCHES store mod; optional value sets the display name (default ModSmith Item Sorter)
        #[arg(long, num_args = 0..=1, default_missing_value = "ModSmith Item Sorter", value_name = "NAME")]
        install_mod: Option<String>,
        /// Build and validate only; do not install a store mod (unless --dry-run)
        #[arg(long)]
        no_install: bool,
        /// Enable the installed patch mod last in the profile
        #[arg(long)]
        enable: bool,
        /// Keep the existing FallUI item sorter config instead of generating and selecting ModSmith's own
        #[arg(long)]
        keep_fis: bool,
        /// Override the Fallout 4 install directory (or its Data directory)
        #[arg(long)]
        game_path: Option<PathBuf>,
        /// Override the Proton/Wine prefix directory (contains drive_c)
        #[arg(long)]
        prefix_path: Option<PathBuf>,
    },
    /// List supported FIS2 tag names (built-in plus installed FIS XML if found)
    Tags {
        /// Override the Fallout 4 install directory (or its Data directory)
        #[arg(long)]
        game_path: Option<PathBuf>,
    },
}

#[derive(Subcommand)]
enum CollectionsCommand {
    /// Show collection revision metadata and pinned mod files
    Inspect {
        slug: String,
        #[arg(long)]
        revision: Option<u32>,
        #[arg(long)]
        domain: Option<String>,
    },
    /// Download and install all mods of a collection into a profile
    Install {
        slug: String,
        #[arg(long)]
        profile: String,
        #[arg(long)]
        revision: Option<u32>,
        /// Also install optional mods (phase 666 entries)
        #[arg(long)]
        include_optional: bool,
        /// Override the Proton prefix directory for INI tweaks (FO4)
        #[arg(long)]
        prefix_path: Option<PathBuf>,
        /// Show the plan without downloading
        #[arg(long)]
        dry_run: bool,
    },
    /// Re-apply stored collection modRules (before/after/conflicts) to a profile
    Rules {
        #[arg(long)]
        profile: String,
        /// Show the ordering plan without saving the profile
        #[arg(long)]
        dry_run: bool,
    },
    /// List executable tools defined by the installed collection
    Tools {
        #[arg(long)]
        profile: String,
        /// Override the game install directory (or its Data directory)
        #[arg(long)]
        game_path: Option<PathBuf>,
    },
    /// Explicitly run one executable tool defined by the installed collection
    RunTool {
        #[arg(long)]
        profile: String,
        /// Tool name from the collection `tools` array (case-insensitive)
        tool: String,
        /// Override the game install directory (or its Data directory)
        #[arg(long)]
        game_path: Option<PathBuf>,
        /// Override the Proton/Wine prefix directory (contains drive_c)
        #[arg(long)]
        prefix_path: Option<PathBuf>,
        /// Show the resolved command without starting it
        #[arg(long)]
        dry_run: bool,
        /// Confirm executing an external program
        #[arg(long)]
        yes: bool,
        /// Wait for the tool to exit even if its definition says detach
        #[arg(long, conflicts_with = "detach")]
        wait: bool,
        /// Start detached even if the tool definition does not request it
        #[arg(long, conflicts_with = "wait")]
        detach: bool,
    },
}

#[derive(Subcommand)]
enum NxmCommand {
    /// Download/import a mod or install a collection from an nxm:// link
    Handle {
        url: String,
        /// Enable the mod in, or install the collection into, this profile
        #[arg(long)]
        profile: Option<String>,
    },
}

#[derive(Subcommand)]
enum NexusCommand {
    /// Validate the configured API key against the Nexus API
    Status,
    /// List the files of a Nexus mod (game accepts domain or internal id)
    Files { game: String, mod_id: u64 },
}

#[derive(Subcommand)]
enum ConfigCommand {
    /// Show configured game paths and environment overrides
    Show,
    /// Update persisted paths and downloads folder preference (stored in <config>/game_paths.json)
    Set {
        /// Fallout 4 install directory or its Data directory (empty flag leaves unchanged)
        #[arg(long)]
        fo4_game_path: Option<PathBuf>,
        /// Proton/Wine prefix directory containing drive_c
        #[arg(long)]
        fo4_prefix_path: Option<PathBuf>,
        /// Custom launch command (run through sh -c); empty = Steam launch
        #[arg(long)]
        fo4_launch_command: Option<String>,
        /// Custom downloads directory for Nexus/collection archives
        #[arg(long)]
        downloads_dir: Option<PathBuf>,
        /// Remove the configured Fallout 4 install path (back to auto-detect)
        #[arg(long)]
        clear_fo4_game_path: bool,
        /// Remove the configured prefix path
        #[arg(long)]
        clear_fo4_prefix_path: bool,
        /// Remove the custom launch command
        #[arg(long)]
        clear_fo4_launch_command: bool,
        /// Restore the default downloads directory (<data>/downloads)
        #[arg(long)]
        clear_downloads_dir: bool,
    },
}

#[derive(Subcommand)]
enum GamesCommand {
    /// Detect supported game installations (managed games only)
    Detect {
        /// Override the game install directory (or its Data directory)
        #[arg(long)]
        game_path: Option<PathBuf>,
    },
    /// Manually add a supported game installation and enable managing it
    Add {
        /// Game id: fo4, cp2077 or starfield (aliases accepted)
        game: String,
        /// Install directory (or Data directory for Fallout 4/Starfield)
        #[arg(long)]
        path: PathBuf,
        /// Optional Proton/Wine prefix containing drive_c
        #[arg(long)]
        prefix_path: Option<PathBuf>,
    },
    /// Enable managing a supported game (auto-detect/deploy/launch)
    Enable { game: String },
    /// Stop managing a game (skip automatic detection until re-enabled)
    Disable { game: String },
    /// Show or apply recommended Linux Steam launch options (FO4/F4SE, CP2077, Starfield/SFSE)
    LaunchOptions {
        /// Game id: fo4, cp2077 or starfield; omit to list all presets and current values
        game: Option<String>,
        /// Apply the recommended options (or clear with --reset) to localconfig.vdf; requires Steam closed
        #[arg(long)]
        apply: bool,
        /// Clear the game's LaunchOptions instead of applying the recommended value
        #[arg(long)]
        reset: bool,
        /// Explicit Steam root containing userdata/ (default auto-detect)
        #[arg(long)]
        steam_root: Option<PathBuf>,
    },
    /// Check external prerequisites (Fallout 4 F4SE, CP2077 REDmod DLC, Starfield SFSE)
    Prerequisites,
}

#[derive(Subcommand)]
enum ModsCommand {
    /// Import an archive (zip, 7z, rar) into the store
    Add {
        archive: PathBuf,
        /// Display name for the mod (defaults to the archive file stem)
        #[arg(long)]
        name: Option<String>,
        /// JSON file with FOMOD choices (defaults are used when omitted or invalid)
        #[arg(long)]
        fomod_choices: Option<PathBuf>,
        /// Game this mod belongs to: fo4, cp2077 or starfield
        #[arg(long)]
        game: Option<String>,
        /// Data folder inside the archive (e.g. "MyMod/Data" or "" for the archive root)
        #[arg(long)]
        data_root: Option<String>,
    },
    /// Inspect an archive and list candidate Data folders
    Roots { archive: PathBuf },
    /// List mods in the store
    List,
    /// Show one mod's stored metadata, including FOMOD options and selections
    Show { mod_id: String },
    /// Re-run FOMOD selection for a mod and rebuild its files
    Configure {
        mod_id: String,
        /// JSON file with FOMOD choices (defaults are used when omitted)
        #[arg(long)]
        fomod_choices: Option<PathBuf>,
    },
    /// Set (or clear with --clear) the load-order category of a mod
    Categorize {
        mod_id: String,
        /// Built-in category or a custom category added with `mods add-category`
        category: Option<String>,
        #[arg(long)]
        clear: bool,
    },
    /// Change the display title of a mod in the mod list
    Rename { mod_id: String, name: String },
    /// Add a custom load-order category (use its name with `mods categorize`)
    AddCategory { name: String },
    /// List built-in and custom load-order categories
    Categories,
    /// Merge non-plugin assets (loose files + extracted BA2 contents) from selected mods into a new PATCHES mod
    MergeAssets {
        /// New store mod title
        #[arg(long)]
        name: String,
        /// Source mod id or exact title (repeatable; later mods override earlier paths)
        #[arg(long = "mod", required = true)]
        mods: Vec<String>,
        /// Profile to enable the merged mod last in (optional)
        #[arg(long)]
        profile: Option<String>,
        /// Enable the merged mod last in --profile
        #[arg(long)]
        enable: bool,
        /// Show what would be merged without adding a store mod
        #[arg(long)]
        dry_run: bool,
    },
}

#[derive(Subcommand)]
enum MenuMakerCommand {
    /// List cataloged workshop menu items (COBJ recipes) in a Fallout 4 profile
    Items {
        /// Fallout 4 profile (defaults to the last MenuMaker profile / first FO4 profile)
        #[arg(long)]
        profile: Option<String>,
        /// Filter on item name, editor ID, FormID key, workbench, source mod or menu path
        #[arg(long)]
        filter: Option<String>,
        /// Maximum items to return (0 = all) [default: 200]
        #[arg(long, default_value_t = 200)]
        limit: usize,
    },
    /// List custom menus and their configured items
    Menus,
    /// Create a custom workshop menu and rebuild the generated plugin
    Create {
        #[arg(long)]
        name: String,
        #[arg(long)]
        profile: Option<String>,
        /// Do not enable the generated MenuMaker mod in the profile
        #[arg(long)]
        no_enable: bool,
    },
    /// Add cataloged items to a custom menu and rebuild the generated plugin
    Add {
        /// Custom menu name, id or editor ID
        menu: String,
        /// Catalog key (plugin:formid), editor ID or exact item name (repeatable)
        #[arg(long = "item", required = true)]
        items: Vec<String>,
        #[arg(long)]
        profile: Option<String>,
    },
    /// Remove items from a custom menu and rebuild the generated plugin
    Remove {
        menu: String,
        #[arg(long = "item", required = true)]
        items: Vec<String>,
        #[arg(long)]
        profile: Option<String>,
    },
    /// Delete a custom menu and rebuild the generated plugin
    Delete {
        menu: String,
        #[arg(long)]
        profile: Option<String>,
    },
    /// Check for orphan/inactive menu items and rebuild (prunes removed mods)
    Check {
        #[arg(long)]
        profile: Option<String>,
    },
    /// Rebuild the generated MenuMaker plugin from saved state
    Rebuild {
        #[arg(long)]
        profile: Option<String>,
    },
    /// Render a textured front-view preview PNG for one catalog item
    Preview {
        #[arg(long)]
        item: String,
        #[arg(long)]
        out: PathBuf,
        #[arg(long)]
        profile: Option<String>,
        #[arg(long, default_value_t = 512)]
        width: u32,
        #[arg(long, default_value_t = 384)]
        height: u32,
    },
}

#[derive(Subcommand)]
enum MenuRepairCommand {
    /// Compare all vanilla WorkshopMenu* FLST lists against the active load order
    Check {
        /// Fallout 4 profile (defaults to the first FO4 profile)
        #[arg(long)]
        profile: Option<String>,
        /// Also show vanilla menus that need no repair in human output
        #[arg(long)]
        all: bool,
    },
    /// Generate/update the MenuRepair patch plugin and enable it last
    Apply {
        /// Fallout 4 profile (defaults to the first FO4 profile)
        #[arg(long)]
        profile: Option<String>,
        /// Display name for the generated patch mod when first created
        #[arg(long)]
        name: Option<String>,
        /// Repair only the given menu (key, editor ID or name; repeatable)
        #[arg(long = "menu")]
        menus: Vec<String>,
        /// Show what would be patched without writing a mod or changing the profile
        #[arg(long)]
        dry_run: bool,
        /// Create/update the patch plugin but do not enable it in the profile
        #[arg(long)]
        no_enable: bool,
    },
}

#[derive(Subcommand)]
enum PrecombinesCommand {
    /// Show Precombines Baker detection, settings, cache location, conflicts and deployment state
    Status {
        #[arg(long)]
        profile: String,
        /// Override the Fallout 4 install directory (or its Data directory)
        #[arg(long)]
        game_path: Option<PathBuf>,
        /// Override the Proton/Wine prefix directory (contains drive_c)
        #[arg(long)]
        prefix_path: Option<PathBuf>,
    },
    /// Show or change Precombines Baker INI settings
    Config {
        #[arg(long)]
        profile: String,
        #[arg(long)]
        game_path: Option<PathBuf>,
        #[arg(long)]
        prefix_path: Option<PathBuf>,
        #[command(subcommand)]
        command: PrecombinesConfigCommand,
    },
    /// Run RuntimeBakerOffline.exe through Proton for the active deployed profile
    Offline {
        #[arg(long)]
        profile: String,
        #[arg(long)]
        game_path: Option<PathBuf>,
        #[arg(long)]
        prefix_path: Option<PathBuf>,
        /// Show the Proton command without starting it
        #[arg(long)]
        dry_run: bool,
        /// Confirm launching the external Offline Baker executable
        #[arg(long)]
        yes: bool,
        /// Wait for RuntimeBakerOffline.exe to exit and report its output
        #[arg(long)]
        wait: bool,
        /// Extra arguments passed to RuntimeBakerOffline.exe (after --)
        #[arg(last = true)]
        args: Vec<String>,
    },
    /// Probe CELL XCRI/RVIS precombine/previs data and expected assets for specific cells (read-only)
    Probe {
        #[arg(long)]
        profile: String,
        /// Cell Editor ID, FormID/key (e.g. Gluttonydiner, Fallout4.esm:00DAA6 or 0000DD60); repeatable
        #[arg(long = "cell", required = true)]
        cells: Vec<String>,
        #[arg(long)]
        game_path: Option<PathBuf>,
        #[arg(long)]
        prefix_path: Option<PathBuf>,
    },
    /// Build a read-only base-cell precombine eligibility/model plan and compare it with base XCRI (step 3b research)
    Plan {
        #[arg(long)]
        profile: String,
        /// Cell Editor ID or FormID/key (e.g. Gluttonydiner or 0000DD60); repeatable
        #[arg(long = "cell", required = true)]
        cells: Vec<String>,
        /// Categories to leave uncombined as optional scrap candidates (comma-separated or repeatable): debris, foliage, props, vehicles, structures, workshop_objects, or all-except-terrain. Terrain and unknown stay protected.
        #[arg(long = "scrap-opt-in", value_delimiter = ',')]
        scrap_opt_in: Vec<String>,
        #[arg(long)]
        game_path: Option<PathBuf>,
    },
    /// Build an own inline visual precombine test mod for base cells (step 3b)
    Build {
        #[arg(long)]
        profile: String,
        /// Cell Editor ID or FormID/key (e.g. Gluttonydiner); repeatable
        #[arg(long = "cell", required = true)]
        cells: Vec<String>,
        /// Store mod name for the generated PATCHES mod
        #[arg(long, default_value = "Precombine Builder Test")]
        name: String,
        #[arg(long)]
        dry_run: bool,
        /// Enable the generated mod last in this profile after building
        #[arg(long)]
        enable_in: Option<String>,
        #[arg(long)]
        game_path: Option<PathBuf>,
    },
    /// Audit active Fallout 4 plugins for cell/reference changes that can invalidate precombines
    Audit {
        #[arg(long)]
        profile: String,
        #[arg(long)]
        game_path: Option<PathBuf>,
        #[arg(long)]
        prefix_path: Option<PathBuf>,
        /// Maximum affected cells returned in JSON/human output (0 = all)
        #[arg(long, default_value_t = 200)]
        limit: usize,
    },
}

#[derive(Subcommand)]
enum SettlementsCommand {
    /// List detected Fallout 4 settlement workbenches, map markers and cells (read-only)
    List {
        #[arg(long)]
        profile: String,
        /// Override the Fallout 4 install directory (or its Data directory)
        #[arg(long)]
        game_path: Option<PathBuf>,
        /// Override the Proton/Wine prefix directory (contains drive_c)
        #[arg(long)]
        prefix_path: Option<PathBuf>,
    },
    /// Audit settlement CELL overrides and global/mod precombine/previs INI settings (read-only)
    Audit {
        #[arg(long)]
        profile: String,
        /// Override the Fallout 4 install directory (or its Data directory)
        #[arg(long)]
        game_path: Option<PathBuf>,
        /// Override the Proton/Wine prefix directory (contains drive_c)
        #[arg(long)]
        prefix_path: Option<PathBuf>,
        /// Maximum risk cells shown in human output (0 = all; JSON always contains the full report)
        #[arg(long, default_value_t = 200)]
        limit: usize,
    },
    /// Write a console .bat into the Fallout 4 game root that reveals a settlement map marker
    Discover {
        #[arg(long)]
        profile: String,
        /// Settlement key, editor ID or display name (case-insensitive; substring only if unique)
        settlement: String,
        /// Allow the revealed marker to fast-travel (AddToMap flag 1)
        #[arg(long)]
        fast_travel: bool,
        /// Print the would-be path and content without writing the .bat
        #[arg(long)]
        dry_run: bool,
        /// Override the Fallout 4 install directory (or its Data directory)
        #[arg(long)]
        game_path: Option<PathBuf>,
        /// Override the Proton/Wine prefix directory (contains drive_c)
        #[arg(long)]
        prefix_path: Option<PathBuf>,
    },
    /// Build a scoped CELL override patch: strip selected settlement cells and restore non-selected cells missing precombine/previs fields
    Patch {
        #[arg(long)]
        profile: String,
        /// Settlement key, editor ID or display name (case-insensitive; substring only if unique); repeatable
        #[arg(long = "settlement", required = true)]
        settlements: Vec<String>,
        /// Comma-separated CELL subrecord signatures to strip from selected cells (default: VISI,RVIS,PCMB,XPRI,XCRI); non-selected cells restore these same fields unless --no-restore-others
        #[arg(long = "delete-fields", value_delimiter = ',', conflicts_with = "mode")]
        delete_fields: Vec<String>,
        /// Field preset: all (VISI,RVIS,PCMB,XPRI,XCRI) or previs (VISI,RVIS); restore mirrors the preset unless --no-restore-others
        #[arg(long, value_parser = ["all", "previs"])]
        mode: Option<String>,
        /// Strip only the selected settlements and do not restore non-selected cells missing those fields
        #[arg(long, visible_alias = "strip-only")]
        no_restore_others: bool,
        /// Store mod name for the generated PATCHES mod
        #[arg(long)]
        name: Option<String>,
        /// Output plugin filename when packaging as a store mod (default ModSmith_SettlementCellPatch.esp)
        #[arg(long)]
        plugin_name: Option<String>,
        /// Report what would be written without writing the plugin, mod or profile
        #[arg(long)]
        dry_run: bool,
        /// Enable the generated patch mod last in the profile
        #[arg(long)]
        enable: bool,
        /// Write the plugin to this path instead of packaging a store mod
        #[arg(long)]
        out: Option<PathBuf>,
        /// Override the Fallout 4 install directory (or its Data directory)
        #[arg(long)]
        game_path: Option<PathBuf>,
        /// Override the Proton/Wine prefix directory (contains drive_c)
        #[arg(long)]
        prefix_path: Option<PathBuf>,
    },
    /// Optional in-game MCM helper mod for revealing and toggling settlement map markers without console commands
    Helper {
        #[command(subcommand)]
        command: SettlementsHelperCommand,
    },
}

#[derive(Subcommand)]
enum SettlementsHelperCommand {
    /// Show whether the optional helper mod is installed, enabled, and how many markers its MCM menu lists
    Status {
        #[arg(long)]
        profile: String,
    },
    /// Install or update the optional helper mod and regenerate its MCM settlement list
    Install {
        #[arg(long)]
        profile: String,
        /// Override the Fallout 4 install directory (or its Data directory)
        #[arg(long)]
        game_path: Option<PathBuf>,
        /// Override the Proton/Wine prefix directory (contains drive_c)
        #[arg(long)]
        prefix_path: Option<PathBuf>,
        /// Build the config and report counts without writing/importing the helper mod
        #[arg(long)]
        dry_run: bool,
        /// Install/update only; do not enable the helper mod in the profile
        #[arg(long)]
        no_enable: bool,
    },
    /// Disable the helper mod in a profile (store files remain; run Deploy afterwards)
    Disable {
        #[arg(long)]
        profile: String,
    },
}

#[derive(Subcommand)]
enum PrecombinesConfigCommand {
    /// Show effective settings (plugin INI overridden by MCM Settings when present)
    Show,
    /// Change one setting (see status/list; updates plugin INI and MCM override when used)
    Set {
        /// Setting name/key, e.g. enabled, bake-mode, previs-quality, cache-location
        setting: String,
        value: String,
        #[arg(long)]
        dry_run: bool,
        /// Confirm editing RuntimeBaker.ini (a backup is created)
        #[arg(long)]
        yes: bool,
    },
}

#[derive(Subcommand)]
enum IniCommand {
    /// Detect INI folders and list INI files for all supported Bethesda games
    Games,
    /// Print the sections/keys of an INI file
    Show {
        /// Game id (fo4, starfield, skyrimse, skyrimle, fallout3, falloutnv, oblivion, morrowind)
        #[arg(long)]
        game: Option<String>,
        /// Plain INI filename inside the game's INI folder (e.g. Fallout4Custom.ini)
        #[arg(long)]
        file: Option<String>,
        /// Explicit INI file path (alternative to --game/--file)
        #[arg(long)]
        path: Option<PathBuf>,
        /// Filter entries on section, key and value (AND terms, case-insensitive)
        #[arg(long)]
        filter: Option<String>,
    },
    /// Set/add one INI key (creates *.modsmith.bak before writing)
    Set {
        #[arg(long)]
        game: Option<String>,
        #[arg(long)]
        file: Option<String>,
        #[arg(long)]
        path: Option<PathBuf>,
        #[arg(long)]
        section: String,
        #[arg(long)]
        key: String,
        #[arg(long)]
        value: String,
        #[arg(long)]
        dry_run: bool,
        /// Create the INI file if it does not exist
        #[arg(long)]
        create: bool,
    },
    /// Remove one INI key (creates *.modsmith.bak before writing)
    Remove {
        #[arg(long)]
        game: Option<String>,
        #[arg(long)]
        file: Option<String>,
        #[arg(long)]
        path: Option<PathBuf>,
        #[arg(long)]
        section: String,
        #[arg(long)]
        key: String,
        #[arg(long)]
        dry_run: bool,
    },
    /// Restore an INI file from its *.modsmith.bak backup
    Restore {
        #[arg(long)]
        game: Option<String>,
        #[arg(long)]
        file: Option<String>,
        #[arg(long)]
        path: Option<PathBuf>,
        #[arg(long)]
        dry_run: bool,
    },
    /// List built-in starter INI presets (optional --game filter)
    Presets {
        #[arg(long)]
        game: Option<String>,
    },
    /// Preview/apply a built-in INI preset (backups + single atomic write per file)
    ApplyPreset {
        #[arg(long)]
        game: String,
        /// Preset id (modding-ready, performance, balanced, quality) or exact name
        #[arg(long)]
        preset: String,
        #[arg(long)]
        dry_run: bool,
    },
    /// Set (or clear with --clear) a manual INI folder for a game
    SetDir {
        game: String,
        dir: Option<PathBuf>,
        #[arg(long)]
        clear: bool,
    },
}

#[derive(Subcommand)]
enum ProfilesCommand {
    /// Create a profile
    Create {
        name: String,
        #[arg(long)]
        game: String,
    },
    /// List profiles
    List,
    /// Enable a mod in a profile (appended last = highest deploy priority)
    Enable { profile: String, mod_id: String },
    /// Disable a mod in a profile
    Disable { profile: String, mod_id: String },
    /// Show the effective deploy order of a profile's mods
    Order { profile: String },
    /// Export a complete profile (mods + profile + collection state) as a self-contained archive
    Export {
        profile: String,
        /// Destination archive path (e.g. /mnt/Deck/fallout4-modsmith.zip)
        #[arg(long)]
        out: PathBuf,
        /// Overwrite an existing output archive
        #[arg(long)]
        yes: bool,
    },
    /// Import a self-contained ModSmith profile archive (e.g. exported on a PC, restored on a Steam Deck)
    Import {
        archive: PathBuf,
        /// Import under a different profile name (default: name stored in the archive)
        #[arg(long)]
        name: Option<String>,
        /// Replace an existing profile and/or overwrite differing existing mods
        #[arg(long)]
        yes: bool,
        /// Show what would be imported without writing to the store
        #[arg(long)]
        dry_run: bool,
        /// Do not re-apply the collection's Fallout 4 INI tweaks on this machine
        #[arg(long)]
        skip_ini_tweaks: bool,
        /// Override the Proton/Wine prefix directory for INI tweaks (FO4)
        #[arg(long)]
        prefix_path: Option<PathBuf>,
    },
    /// Import a complete Mod Organizer 2 profile (mods/, profiles/<name>, plugins/loadorder, INI files)
    #[command(name = "import-mo2")]
    ImportMo2 {
        /// MO2 instance directory (contains mods/ and profiles/) or a profile directory (modlist.txt)
        instance: PathBuf,
        /// MO2 profile folder name (default: Default)
        #[arg(long)]
        mo2_profile: Option<String>,
        /// Target ModSmith profile name (default: sanitized MO2 profile name)
        #[arg(long)]
        name: Option<String>,
        /// Game override (fo4, cp2077, starfield); detected from the MO2 instance when omitted
        #[arg(long)]
        game: Option<String>,
        /// Only import enabled mods (default imports disabled mods into the store too)
        #[arg(long)]
        enabled_only: bool,
        /// Show the import plan without copying files or writing a profile
        #[arg(long)]
        dry_run: bool,
        /// Replace an existing target profile and/or differing existing mods
        #[arg(long)]
        yes: bool,
        /// Do not apply the profile's Fallout 4 INI files on this machine
        #[arg(long)]
        skip_ini_tweaks: bool,
        /// Override the Proton/Wine prefix directory for INI tweaks (FO4)
        #[arg(long)]
        prefix_path: Option<PathBuf>,
    },
    /// Import a Wabbajack (.wabbajack) modlist profile into ModSmith (Nexus archives)
    #[command(name = "import-wabbajack")]
    ImportWabbajack {
        /// Wabbajack modlist file (.wabbajack)
        wabbajack: PathBuf,
        /// Wabbajack/MO2 profile folder inside the list (default: selected profile in ModOrganizer.ini)
        #[arg(long, alias = "wabbajack-profile")]
        source_profile: Option<String>,
        /// Target ModSmith profile name (default: sanitized Wabbajack list name)
        #[arg(long)]
        name: Option<String>,
        /// Game override (fo4, cp2077, starfield); the list's GameType is used when omitted
        #[arg(long)]
        game: Option<String>,
        /// Only import enabled mods (default imports disabled mods into the store too)
        #[arg(long)]
        enabled_only: bool,
        /// Show the import plan without downloading archives or writing to the store
        #[arg(long)]
        dry_run: bool,
        /// Replace an existing target profile and rebuild existing imported mods
        #[arg(long)]
        yes: bool,
        /// Only update an existing profile's stored MOD settings and mod order
        #[arg(long)]
        settings_only: bool,
    },
    /// Import a Vortex profile from live state.v2 (DuckDB/level_pivot LevelDB) or a JSON state export
    #[command(name = "import-vortex")]
    ImportVortex {
        /// Vortex state.v2 directory, userData directory containing it, or a state.json / state backup JSON
        state: PathBuf,
        /// Vortex profile name or id (default: the only/default profile)
        #[arg(long)]
        vortex_profile: Option<String>,
        /// Vortex staging/mods folder (default: settings.mods.installPath from the state)
        #[arg(long)]
        staging: Option<PathBuf>,
        /// Target ModSmith profile name (default: sanitized Vortex profile name)
        #[arg(long)]
        name: Option<String>,
        /// Game override (fo4, cp2077, starfield); detected from the Vortex profile when omitted
        #[arg(long)]
        game: Option<String>,
        /// Only import enabled mods (default imports disabled mods into the store too)
        #[arg(long)]
        enabled_only: bool,
        /// Show the import plan without copying files or writing a profile
        #[arg(long)]
        dry_run: bool,
        /// Replace an existing target profile and/or differing existing mods
        #[arg(long)]
        yes: bool,
        /// Do not apply imported Fallout 4 INI tweaks on this machine
        #[arg(long)]
        skip_ini_tweaks: bool,
        /// Override the Proton/Wine prefix directory for INI tweaks (FO4)
        #[arg(long)]
        prefix_path: Option<PathBuf>,
    },
}

enum AppError {
    Core(CoreError),
    Nexus(NexusError),
}

impl From<CoreError> for AppError {
    fn from(error: CoreError) -> Self {
        AppError::Core(error)
    }
}

impl From<NexusError> for AppError {
    fn from(error: NexusError) -> Self {
        AppError::Nexus(error)
    }
}

impl AppError {
    fn code(&self) -> &'static str {
        match self {
            AppError::Core(error) => error.code(),
            AppError::Nexus(NexusError::MissingKey(_) | NexusError::KeyFile { .. }) => "config",
            AppError::Nexus(NexusError::Http { status: 404, .. }) => "not_found",
            AppError::Nexus(_) => "error",
        }
    }

    fn exit_code(&self) -> i32 {
        match self {
            AppError::Core(error) => error.exit_code(),
            AppError::Nexus(NexusError::MissingKey(_) | NexusError::KeyFile { .. }) => 2,
            AppError::Nexus(NexusError::Http { status: 404, .. }) => 3,
            AppError::Nexus(_) => 1,
        }
    }
}

struct Output {
    data: serde_json::Value,
    human: String,
}

fn read_choices_file(
    path: Option<&std::path::Path>,
) -> Result<Option<serde_json::Value>, AppError> {
    let Some(path) = path else {
        return Ok(None);
    };
    let data = std::fs::read(path).map_err(CoreError::from)?;
    let value: serde_json::Value = serde_json::from_slice(&data)
        .map_err(|e| CoreError::Invalid(format!("invalid FOMOD choices JSON: {e}")))?;
    Ok(Some(value))
}

fn fomod_notice_text(mod_id: &str, fomod: &modsmith_core::fomod::FomodApplied) -> String {
    if fomod.auto_selected {
        let reason = fomod
            .reason
            .as_deref()
            .map(|r| format!(" ({r})"))
            .unwrap_or_default();
        format!(
            "FOMOD '{}' installed with default options{reason}. If this mod has no in-game settings menu, reconfigure with: modsmith mods configure {mod_id} --fomod-choices <file.json>",
            fomod.module_name
        )
    } else {
        format!(
            "FOMOD '{}' configured with supplied choices",
            fomod.module_name
        )
    }
}

type StudioValueMaps = (
    std::collections::BTreeMap<String, f32>,
    std::collections::BTreeMap<String, f32>,
    Option<String>,
    Vec<String>,
);

fn wabbajack_import_human(report: &modsmith_core::wabbajack::WabbajackImportReport) -> String {
    let mut human = format!(
        "{} {} {} ({} / {}): {} profile '{}' -> ModSmith profile '{}'\n",
        if report.dry_run { "would import" } else { "imported" },
        report.name,
        report.version,
        report.game_type,
        report.game,
        if report.dry_run { "selected" } else { "from" },
        report.source_profile.as_deref().unwrap_or("?"),
        report.target_profile,
    );
    human.push_str(&format!(
        "mods: {} importable of {} folder(s) ({} metadata-only skipped); profile enables {} ({} empty/separator), importing {} ({} new, {} reused)\n",
        report.importable_mods,
        report.mod_folders,
        report.skipped_empty_mods,
        report.enabled_mods,
        report.enabled_empty_mods,
        report.imported_mods,
        report.created_mods,
        report.reused_mods,
    ));
    human.push_str(&format!(
        "files: {} directive(s) under mods, {} deployable ({} inline, {} patched); {} non-mod directive(s) ignored\n",
        report.directives_in_mods,
        report.deploy_files,
        report.inline_files,
        report.patched_files,
        report.ignored_non_mod_directives,
    ));
    human.push_str(&format!(
        "archives: {} required of {} total, {} Nexus, {:.2} GB download ({} cached)",
        report.archives_required,
        report.archives_total,
        report.archives_nexus,
        report.archive_bytes as f64 / 1_000_000_000.0,
        report.cached_archives,
    ));
    if report.downloaded_archives > 0 || report.downloaded_bytes > 0 {
        human.push_str(&format!(
            "; downloaded {} archive(s), {:.2} GB",
            report.downloaded_archives,
            report.downloaded_bytes as f64 / 1_000_000_000.0
        ));
    }
    if !report.archives_unsupported.is_empty() {
        human.push_str(&format!(
            "\nunsupported archives: {}",
            report.archives_unsupported.join("; ")
        ));
    }
    if !report.profiles.is_empty() {
        let names: Vec<String> = report
            .profiles
            .iter()
            .map(|profile| {
                format!(
                    "{} ({} enabled, {} disabled)",
                    profile.name, profile.enabled_mods, profile.disabled_mods
                )
            })
            .collect();
        human.push_str(&format!("\nprofiles: {}", names.join(" | ")));
    }
    if !report.profile_files.is_empty() {
        human.push_str(&format!(
            "\nprofile settings: {}",
            report.profile_files.join(", ")
        ));
    }
    for warning in &report.warnings {
        human.push_str(&format!("\n  warning: {warning}"));
    }
    human
}

fn manager_import_human(report: &modsmith_core::migration::ManagerImportReport) -> String {
    let mut human = format!(
        "{} profile '{}' -> ModSmith profile '{}' ({}): {} mod(s) available ({} enabled), {} new, {} reused, {} overwritten, {} missing, {} disabled skipped; {} file(s), {:.1} MB",
        if report.dry_run {
            "would import"
        } else {
            "imported"
        },
        report.source_profile,
        report.profile,
        report.game,
        report.mods_total,
        report.mods_enabled,
        report.mods_imported,
        report.mods_reused,
        report.mods_overwritten,
        report.mods_skipped_missing,
        report.mods_skipped_disabled,
        report.files,
        report.bytes as f64 / (1024.0 * 1024.0)
    );
    if report.profile_replaced {
        human.push_str(" [profile replaced]");
    }
    if report.plugins_ordered > 0 {
        human.push_str(&format!(
            "; plugins: {} ordered, {} enabled",
            report.plugins_ordered, report.plugins_enabled
        ));
    }
    for order in &report.file_load_orders {
        human.push_str(&format!("; file load order '{order}'"));
    }
    if !report.ini_tweaks_applied.is_empty() {
        let targets: Vec<String> = report
            .ini_tweaks_applied
            .iter()
            .map(|applied| format!("{} ({} key(s))", applied.target_file, applied.keys_set))
            .collect();
        human.push_str(&format!(
            "; {} INI tweak file(s) applied: {}",
            report.ini_tweaks_applied.len(),
            targets.join(", ")
        ));
    }
    human.push_str(&format!(
        "\ncategories: {} assigned, {} uncategorized",
        report.categories_assigned, report.categories_uncategorized
    ));
    for alias in &report.category_aliases {
        let examples = if alias.examples.is_empty() {
            String::new()
        } else {
            format!("; e.g. {}", alias.examples.join(", "))
        };
        human.push_str(&format!(
            "\n  {:<5} {} -> {} ({} mod{}{})",
            alias.source,
            if alias.alias.is_empty() {
                "(none)"
            } else {
                &alias.alias
            },
            alias.target,
            alias.mods,
            if alias.mods == 1 { "" } else { "s" },
            examples
        ));
    }
    for warning in &report.warnings {
        human.push_str(&format!("\n  warning: {warning}"));
    }
    human
}

fn normalize_craft_plugin_name(raw: &str) -> Result<String, AppError> {
    let base = raw.trim();
    if base.is_empty() || base.contains('/') || base.contains('\\') || base.contains("..") {
        return Err(CoreError::Invalid(format!(
            "invalid --craft-plugin '{raw}' (expected a file name such as MyOutfit.esl or MyOutfit.esp)"
        ))
        .into());
    }
    let name = if base.to_ascii_lowercase().ends_with(".esl")
        || base.to_ascii_lowercase().ends_with(".esp")
    {
        base.to_owned()
    } else {
        format!("{base}.esl")
    };
    if name.len() > 80 {
        return Err(CoreError::Invalid(format!(
            "plugin file name '{name}' is too long (max 80 characters)"
        ))
        .into());
    }
    Ok(name)
}

fn default_craft_plugin_name(display_name: &str) -> String {
    let mut base = String::new();
    for ch in display_name.chars() {
        if ch.is_ascii_alphanumeric() || matches!(ch, '-' | '.' | '_') {
            base.push(ch);
        } else if !base.ends_with('_') {
            base.push('_');
        }
    }
    let base = base.trim_matches(|c| c == '.' || c == '_');
    let base = if base.is_empty() {
        "CraftedClothing"
    } else {
        base
    };
    let base: String = base.chars().take(60).collect();
    format!("{base}.esl")
}

fn collect_studio_values(
    dir: &std::path::Path,
    set: &modsmith_studio::slider::SliderSet,
    preset: Option<&str>,
    preset_files: &[PathBuf],
    values: &[String],
) -> Result<StudioValueMaps, AppError> {
    let mut big: std::collections::BTreeMap<String, f32> = std::collections::BTreeMap::new();
    let mut small: std::collections::BTreeMap<String, f32> = std::collections::BTreeMap::new();
    let mut preset_used = None;
    let mut warnings = Vec::new();
    if let Some(preset_name) = preset {
        let all_presets = slider::load_presets_with_files(dir, preset_files)
            .map_err(|e| CoreError::Other(e.to_string()))?;
        let found_preset = all_presets
            .iter()
            .find(|p| p.name.eq_ignore_ascii_case(preset_name))
            .ok_or_else(|| CoreError::NotFound(format!("preset '{preset_name}' not found")))?;
        if !found_preset.set.is_empty() && !found_preset.set.eq_ignore_ascii_case(&set.name) {
            warnings.push(format!(
                "preset '{}' was saved for set '{}'; applied matching sliders to '{}'",
                found_preset.name, found_preset.set, set.name
            ));
        }
        let mut missing: Vec<String> = found_preset
            .values
            .iter()
            .map(|(name, _, _)| name.clone())
            .filter(|name| set.slider(name).is_none())
            .collect();
        missing.sort_by_key(|name| name.to_ascii_lowercase());
        missing.dedup_by(|a, b| a.eq_ignore_ascii_case(b));
        if !missing.is_empty() {
            warnings.push(format!(
                "preset '{}': {} slider(s) not present in this set were ignored: {}",
                found_preset.name,
                missing.len(),
                missing.join(", ")
            ));
        }
        for (name, value, size) in &found_preset.values {
            if size.eq_ignore_ascii_case("small") {
                small.insert(name.clone(), *value);
            } else {
                big.insert(name.clone(), *value);
            }
        }
        preset_used = Some(found_preset.name.clone());
    } else if !preset_files.is_empty() {
        // Validate extra preset files even when no preset is selected.
        let _ = slider::load_presets_with_files(dir, preset_files)
            .map_err(|e| CoreError::Other(e.to_string()))?;
    }
    for pair in values {
        let Some((name, value)) = pair.split_once('=') else {
            return Err(CoreError::Invalid(format!(
                "invalid --value '{pair}' (expected Name=Percent)"
            ))
            .into());
        };
        let value: f32 = value
            .parse()
            .map_err(|_| CoreError::Invalid(format!("invalid slider value '{value}'")))?;
        big.insert(name.trim().to_owned(), value);
    }
    Ok((big, small, preset_used, warnings))
}

struct ConformOutcome {
    report: modsmith_studio::morph::ConformReport,
    project_dir: PathBuf,
    osd_path: Option<String>,
}

#[allow(clippy::too_many_arguments)]
fn run_conform_project(
    dir: &std::path::Path,
    set: &str,
    body_dir: &std::path::Path,
    body_set: &str,
    out_dir: Option<&std::path::Path>,
    max_results: usize,
    smooth: usize,
    dry_run: bool,
) -> Result<ConformOutcome, AppError> {
    let sets = slider::load_slider_sets(dir).map_err(|e| CoreError::Other(e.to_string()))?;
    let found = sets
        .values()
        .find(|s| s.name.eq_ignore_ascii_case(set))
        .ok_or_else(|| CoreError::NotFound(format!("slider set '{set}' not found")))?;
    let body_sets =
        slider::load_slider_sets(body_dir).map_err(|e| CoreError::Other(e.to_string()))?;
    let body_found = body_sets
        .values()
        .find(|s| s.name.eq_ignore_ascii_case(body_set))
        .ok_or_else(|| CoreError::NotFound(format!("body set '{body_set}' not found")))?;
    let (new_set, report, osd) =
        morph::conform_set(dir, found, body_dir, body_found, max_results, smooth)
            .map_err(|e| CoreError::Other(e.to_string()))?;
    let target_root = match out_dir {
        Some(dest) => {
            if !dry_run {
                copy_project_tree(dir, dest)?;
            }
            dest.to_path_buf()
        }
        None => dir.to_path_buf(),
    };
    if dry_run {
        return Ok(ConformOutcome {
            report,
            project_dir: target_root,
            osd_path: None,
        });
    }
    let mut osd_path_str = None;
    if !osd.data.is_empty() {
        let shape_dir = target_root
            .join("ShapeData")
            .join(if new_set.data_folder.is_empty() {
                "."
            } else {
                new_set.data_folder.as_str()
            });
        let osd_path = shape_dir.join(&report.osd_file);
        osd.write(&osd_path)
            .map_err(|e| CoreError::Other(e.to_string()))?;
        osd_path_str = Some(osd_path.display().to_string());
        let rel_osp = slider::find_slider_set_file(dir, &found.name)
            .and_then(|p| p.strip_prefix(dir).ok().map(|r| r.to_path_buf()))
            .ok_or_else(|| CoreError::Other("cannot locate source OSP file".to_owned()))?;
        let target_osp = target_root.join(&rel_osp);
        let text = modsmith_studio::read_text_lossy(&target_osp)
            .map_err(|e| CoreError::Other(e.to_string()))?;
        let mut all_sets =
            slider::parse_slider_sets(&text).map_err(|e| CoreError::Other(e.to_string()))?;
        for candidate in &mut all_sets {
            if candidate.name.eq_ignore_ascii_case(&found.name) {
                *candidate = new_set.clone();
            }
        }
        slider::write_slider_set_file(&target_osp, &all_sets)
            .map_err(|e| CoreError::Other(e.to_string()))?;
    }
    Ok(ConformOutcome {
        report,
        project_dir: target_root,
        osd_path: osd_path_str,
    })
}

fn small_sibling_path(big: &std::path::Path) -> PathBuf {
    let stem = big.file_stem().and_then(|s| s.to_str()).unwrap_or("output");
    let small_stem = if let Some(prefix) = stem.strip_suffix("_1") {
        format!("{prefix}_0")
    } else {
        format!("{stem}_0")
    };
    let name = format!("{small_stem}.nif");
    match big.parent() {
        Some(parent) => parent.join(name),
        None => PathBuf::from(name),
    }
}

fn tri_data_relative_path(output_path: &str, output_file: &str) -> String {
    let base = output_file
        .trim_end_matches(".nif")
        .trim_end_matches(".NIF");
    let normalized = output_path.trim_matches('/').replace('\\', "/");
    let lower = normalized.to_ascii_lowercase();
    let rel_dir = if let Some(rest) = lower.strip_prefix("meshes/") {
        normalized[normalized.len() - rest.len()..].to_owned()
    } else if lower == "meshes" {
        String::new()
    } else {
        normalized
    };
    let rel = if rel_dir.is_empty() {
        format!("{base}.tri")
    } else {
        format!("{rel_dir}/{base}.tri")
    };
    rel.replace('/', "\\")
}

fn collect_files_recursive(root: &std::path::Path, dir: &std::path::Path, out: &mut Vec<String>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            collect_files_recursive(root, &path, out);
        } else if path.is_file()
            && let Ok(rel) = path.strip_prefix(root)
        {
            out.push(
                rel.components()
                    .map(|c| c.as_os_str().to_string_lossy())
                    .collect::<Vec<_>>()
                    .join("/"),
            );
        }
    }
}

fn copy_project_tree(src: &std::path::Path, dest: &std::path::Path) -> Result<(), AppError> {
    fn copy_dir(from: &std::path::Path, to: &std::path::Path) -> std::io::Result<()> {
        std::fs::create_dir_all(to)?;
        for entry in std::fs::read_dir(from)? {
            let entry = entry?;
            let path = entry.path();
            let dest_path = to.join(entry.file_name());
            if path.is_dir() {
                copy_dir(&path, &dest_path)?;
            } else if path.is_file() {
                std::fs::copy(&path, &dest_path)?;
            }
        }
        Ok(())
    }
    for sub in [
        "SliderSets",
        "ShapeData",
        "SliderPresets",
        "SliderGroups",
        "SliderCategories",
    ] {
        let from = src.join(sub);
        if from.is_dir() {
            copy_dir(&from, &dest.join(sub)).map_err(CoreError::from)?;
        }
    }
    Ok(())
}

fn main() {
    let cli = Cli::parse();
    match run(&cli) {
        Ok(output) => {
            if cli.json {
                println!(
                    "{}",
                    serde_json::json!({"schema": SCHEMA_VERSION, "ok": true, "data": output.data})
                );
            } else if !output.human.is_empty() {
                println!("{}", output.human);
            }
        }
        Err(error) => {
            let message = match &error {
                AppError::Core(e) => e.to_string(),
                AppError::Nexus(e) => e.to_string(),
            };
            if cli.json {
                println!(
                    "{}",
                    serde_json::json!({
                        "schema": SCHEMA_VERSION,
                        "ok": false,
                        "error": {"code": error.code(), "message": message}
                    })
                );
            } else {
                eprintln!("error: {message}");
            }
            std::process::exit(error.exit_code());
        }
    }
}

fn collect_material_roots(
    explicit: &[PathBuf],
    game_path: Option<&Path>,
) -> Vec<materials::MaterialRoot> {
    if !explicit.is_empty() {
        return explicit
            .iter()
            .map(|root| materials::MaterialRoot {
                label: root
                    .file_name()
                    .map(|name| name.to_string_lossy().into_owned())
                    .filter(|name| !name.is_empty())
                    .unwrap_or_else(|| root.display().to_string()),
                path: root.clone(),
            })
            .collect();
    }
    let mut roots = Vec::new();
    if let Ok(store) = Store::open_default()
        && let Ok(mods) = store.list_mods()
    {
        for record in mods {
            let is_fo4 = record
                .game
                .as_deref()
                .and_then(modsmith_core::store::canonical_game)
                .is_none_or(|game| game == "fo4");
            if !is_fo4 {
                continue;
            }
            let root = store.mod_root(&record.id);
            if root.is_dir() {
                roots.push(materials::MaterialRoot {
                    label: record.name.clone(),
                    path: root,
                });
            }
        }
    }
    if let Ok(Some(fo4)) = games::detect_fo4(game_path) {
        roots.push(materials::MaterialRoot {
            label: "Fallout 4 Data".to_owned(),
            path: PathBuf::from(fo4.data_dir),
        });
    }
    roots
}

fn material_asset_resolver(
    roots: &[materials::MaterialRoot],
    nif: Option<&Path>,
    local_entries: &[materials::MaterialEntry],
    ba2s: &[PathBuf],
) -> Result<assets::AssetResolver, CoreError> {
    let mut dirs: Vec<PathBuf> = roots.iter().map(|root| root.path.clone()).collect();
    for entry in local_entries {
        let root = PathBuf::from(&entry.root_path);
        if !dirs.contains(&root) {
            dirs.push(root);
        }
    }
    if let Some(nif) = nif {
        let mut ancestor = nif.parent().map(Path::to_path_buf);
        for _ in 0..4 {
            let Some(dir) = ancestor else {
                break;
            };
            if !dirs.contains(&dir) {
                dirs.push(dir.clone());
            }
            ancestor = dir.parent().map(Path::to_path_buf);
        }
    }
    assets::AssetResolver::new(&dirs, ba2s).map_err(|error| CoreError::Other(error.to_string()))
}

fn resolve_armor_override_arg(
    raw: &str,
    game_path: Option<&Path>,
) -> Result<plugin::ArmorOverrideSpec, CoreError> {
    let raw = raw.trim();
    if raw.is_empty() {
        return Err(CoreError::Invalid(
            "--workbench-existing-armor requires <plugin>[:<FormID|editor-id>]".to_owned(),
        ));
    }
    let (path_text, selector) = match raw.rsplit_once(':') {
        Some((path, selector)) if !path.trim().is_empty() && !selector.trim().is_empty() => {
            (path.trim(), Some(selector.trim()))
        }
        _ => (raw, None),
    };
    let expand_home = |text: &str| -> PathBuf {
        if let Some(rest) = text.strip_prefix("~/")
            && let Ok(home) = std::env::var("HOME")
        {
            return PathBuf::from(home).join(rest);
        }
        PathBuf::from(text)
    };
    let mut plugin_path = expand_home(path_text);
    if !plugin_path.is_file() {
        let mut candidates: Vec<PathBuf> = Vec::new();
        if let Ok(Some(install)) = games::detect_fo4(game_path) {
            candidates.push(Path::new(&install.data_dir).join(&plugin_path));
        }
        if let Ok(store) = Store::open_default()
            && let Ok(mods) = store.list_mods()
        {
            for record in mods {
                for file in &record.files {
                    let physical = file.source_path.as_deref().unwrap_or(&file.path);
                    let basename = physical.rsplit('/').next().unwrap_or(physical);
                    if basename.eq_ignore_ascii_case(path_text)
                        || Path::new(&plugin_path)
                            .file_name()
                            .and_then(|name| name.to_str())
                            .is_some_and(|wanted| basename.eq_ignore_ascii_case(wanted))
                    {
                        candidates.push(store.mod_content_path(&record.id, physical));
                    }
                }
            }
        }
        if let Some(found) = candidates.into_iter().find(|candidate| candidate.is_file()) {
            plugin_path = found;
        }
    }
    if !plugin_path.is_file() {
        return Err(CoreError::NotFound(format!(
            "existing armor plugin not found: {path_text} (pass a path, a filename in Fallout 4/Data, or a file installed in the store)"
        )));
    }
    let form_id = match selector {
        None => None,
        Some(text) => {
            let hex_text = text.strip_prefix("0x").or_else(|| text.strip_prefix("0X"));
            if let Some(hex_text) = hex_text {
                let id = u32::from_str_radix(hex_text, 16).map_err(|_| {
                    CoreError::Invalid(format!(
                        "invalid ARMO FormID '{text}' (expected hex like 0x01000802)"
                    ))
                })?;
                Some(id)
            } else if text.chars().all(|ch| ch.is_ascii_digit()) && text.len() <= 8 {
                let id = u32::from_str_radix(text, 16)
                    .map_err(|_| CoreError::Invalid(format!("invalid ARMO FormID '{text}'")))?;
                Some(id)
            } else if text.len() == 8 && text.chars().all(|ch| ch.is_ascii_hexdigit()) {
                let id = u32::from_str_radix(text, 16)
                    .map_err(|_| CoreError::Invalid(format!("invalid ARMO FormID '{text}'")))?;
                Some(id)
            } else {
                return Ok(plugin::ArmorOverrideSpec {
                    source_plugin: plugin_path,
                    form_id: None,
                    editor_id: Some(text.to_owned()),
                });
            }
        }
    };
    Ok(plugin::ArmorOverrideSpec {
        source_plugin: plugin_path,
        form_id,
        editor_id: None,
    })
}

fn parse_replace_rule(rule: &str) -> Result<(String, String), CoreError> {
    let trimmed = rule.trim();
    if trimmed.is_empty() {
        return Err(CoreError::Invalid("empty --replace rule".to_owned()));
    }
    let (select, replacement) = match trimmed.split_once('=') {
        Some((select, replacement)) => {
            let select = select.trim();
            (
                if select.is_empty() { "*" } else { select }.to_owned(),
                replacement.trim().to_owned(),
            )
        }
        None => ("*".to_owned(), trimmed.to_owned()),
    };
    if replacement.is_empty() {
        return Err(CoreError::Invalid(format!(
            "missing replacement material in --replace '{rule}'"
        )));
    }
    Ok((select, replacement))
}

fn derive_mesh_path(nif: &Path) -> Option<String> {
    let components: Vec<String> = nif
        .components()
        .filter_map(|component| match component {
            std::path::Component::Normal(value) => Some(value.to_string_lossy().into_owned()),
            _ => None,
        })
        .collect();
    let index = components
        .iter()
        .rposition(|component| component.eq_ignore_ascii_case("meshes"))?;
    let mut parts = components[index..].to_vec();
    if let Some(first) = parts.first_mut() {
        *first = "Meshes".to_owned();
    }
    Some(parts.join("/"))
}

fn json_output<T: serde::Serialize>(value: &T) -> Result<Output, AppError> {
    let data = serde_json::to_value(value)
        .map_err(|e| CoreError::Other(format!("cannot serialize output: {e}")))?;
    let human = serde_json::to_string_pretty(&data).unwrap_or_default();
    Ok(Output { data, human })
}

fn parse_cli_override_field_spec(input: &str) -> Result<(String, Vec<u8>), CoreError> {
    let trimmed = input.trim();
    let Some((sig_raw, rest_raw)) = trimmed.split_once(':') else {
        return Err(CoreError::Invalid(format!(
            "invalid --set '{input}': expected SIG:HEXBYTES, SIG:hex:BYTES or SIG:text:TEXT"
        )));
    };
    let sig = sig_raw.trim();
    if sig.len() != 4 || !sig.is_ascii() || !sig.bytes().all(|byte| (0x20..=0x7E).contains(&byte)) {
        return Err(CoreError::Invalid(format!(
            "invalid subrecord signature '{}'",
            sig
        )));
    }
    if sig.eq_ignore_ascii_case("XXXX") {
        return Err(CoreError::Invalid(
            "XXXX overflow subrecords are not supported".to_owned(),
        ));
    }
    let rest = rest_raw.trim_start();
    let data = if let Some(text) = rest.strip_prefix("text:") {
        if !text.is_ascii() || text.bytes().any(|byte| !(0x20..=0x7E).contains(&byte)) {
            return Err(CoreError::Invalid(
                "text value must contain printable ASCII characters only".to_owned(),
            ));
        }
        let mut data = text.as_bytes().to_vec();
        data.push(0);
        data
    } else {
        let hex = rest.strip_prefix("hex:").unwrap_or(rest);
        let cleaned: String = hex.chars().filter(|ch| !ch.is_whitespace()).collect();
        if !cleaned.len().is_multiple_of(2) {
            return Err(CoreError::Invalid(
                "hex value must have an even number of digits".to_owned(),
            ));
        }
        let mut data = Vec::with_capacity(cleaned.len() / 2);
        for index in (0..cleaned.len()).step_by(2) {
            let byte = u8::from_str_radix(&cleaned[index..index + 2], 16).map_err(|_| {
                CoreError::Invalid("hex value contains non-hexadecimal characters".to_owned())
            })?;
            data.push(byte);
        }
        data
    };
    Ok((sig.to_owned(), data))
}

fn default_override_plugin_name(owner: &str) -> String {
    let stem = owner
        .rsplit_once('.')
        .map(|(name, _)| name)
        .unwrap_or(owner);
    let clean: String = stem
        .chars()
        .map(|ch| {
            if ch.is_ascii_alphanumeric() || ch == '_' || ch == '-' {
                ch
            } else {
                '_'
            }
        })
        .collect();
    let mut name = format!("{}_Override.esp", clean.trim_matches('_'));
    if name.len() > 80 {
        name.truncate(71);
        name.push_str("_Override.esp");
    }
    if name.starts_with('_') {
        name = format!("Record{name}");
    }
    name
}

fn clean_cli_plugin_name(name: &str) -> Result<&str, CoreError> {
    let trimmed = name.trim();
    let lower = trimmed.to_ascii_lowercase();
    if trimmed.is_empty()
        || trimmed.len() > 120
        || trimmed.starts_with('.')
        || !(lower.ends_with(".esp") || lower.ends_with(".esl"))
        || trimmed.contains('/')
        || trimmed.contains('\\')
        || trimmed.chars().any(char::is_control)
    {
        return Err(CoreError::Invalid(format!(
            "plugin filename must be a plain name ending in .esp or .esl (got '{name}')"
        )));
    }
    Ok(trimmed)
}

fn resolve_ini_cli_target(
    game: &Option<String>,
    file: &Option<String>,
    path: &Option<PathBuf>,
) -> Result<(PathBuf, Option<String>), CoreError> {
    if let Some(path) = path {
        if game.is_some() || file.is_some() {
            return Err(CoreError::Invalid(
                "use either --path or --game/--file, not both".to_owned(),
            ));
        }
        return Ok((path.clone(), None));
    }
    let Some(game) = game.as_deref() else {
        return Err(CoreError::Invalid(
            "specify --game <game> --file <name>, or --path <file.ini>".to_owned(),
        ));
    };
    let Some(file) = file.as_deref() else {
        return Err(CoreError::Invalid(
            "specify --file <name.ini> together with --game".to_owned(),
        ));
    };
    let (_location, path) = bethesda_ini::resolve_game_ini_path(game, file)?;
    Ok((path, Some(game.to_ascii_lowercase())))
}

fn studio_error_to_core(error: modsmith_studio::StudioError) -> CoreError {
    match error {
        modsmith_studio::StudioError::Invalid(message) => CoreError::Invalid(message),
        other => CoreError::Other(other.to_string()),
    }
}

fn cli_temp_dir(tag: &str) -> PathBuf {
    std::env::temp_dir().join(format!(
        "modsmith-cli-{tag}-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|duration| duration.as_nanos())
            .unwrap_or(0)
    ))
}

fn fo4_game_root_from_data(data_dir: &Path) -> PathBuf {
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

fn confidence_label(confidence: settlements::Confidence) -> &'static str {
    match confidence {
        settlements::Confidence::Low => "low",
        settlements::Confidence::Medium => "medium",
        settlements::Confidence::High => "high",
    }
}

fn plugin_origin_label(origin: settlements::PluginOrigin) -> &'static str {
    match origin {
        settlements::PluginOrigin::Vanilla => "vanilla",
        settlements::PluginOrigin::Dlc => "dlc",
        settlements::PluginOrigin::Mod => "mod",
    }
}

fn risk_label(risk: settlements::RiskLevel) -> &'static str {
    match risk {
        settlements::RiskLevel::Low => "low",
        settlements::RiskLevel::Medium => "medium",
        settlements::RiskLevel::High => "high",
    }
}

fn settlement_label(settlement: &settlements::SettlementInfo) -> String {
    match settlement.editor_id.as_deref() {
        Some(editor_id) => format!(
            "{} [{}] (editor ID {})",
            settlement.display_name, settlement.key, editor_id
        ),
        None => format!("{} [{}]", settlement.display_name, settlement.key),
    }
}

fn settlement_cell_label(cell: &settlements::SettlementCellInfo) -> String {
    let suffix = cell
        .editor_id
        .as_deref()
        .or(cell.full_name.as_deref())
        .map(|value| format!(" ({value})"))
        .unwrap_or_default();
    format!("{}{}", cell.cell_key, suffix)
}

fn resolve_settlement<'a>(
    report: &'a settlements::SettlementListReport,
    selector: &str,
) -> Result<&'a settlements::SettlementInfo, CoreError> {
    let trimmed = selector.trim();
    if trimmed.is_empty() {
        return Err(CoreError::Invalid(
            "settlement selector is empty".to_owned(),
        ));
    }
    let exact: Vec<&settlements::SettlementInfo> = report
        .settlements
        .iter()
        .filter(|settlement| {
            settlement.key.eq_ignore_ascii_case(trimmed)
                || settlement
                    .editor_id
                    .as_deref()
                    .is_some_and(|value| value.eq_ignore_ascii_case(trimmed))
                || settlement.display_name.eq_ignore_ascii_case(trimmed)
        })
        .collect();
    if exact.len() == 1 {
        return Ok(exact[0]);
    }
    if exact.len() > 1 {
        let mut labels: Vec<String> = exact
            .iter()
            .take(10)
            .map(|settlement| {
                format!("{} [{}]", settlement.display_name, settlement.key)
            })
            .collect();
        if exact.len() > 10 {
            labels.push(format!("... and {} more", exact.len() - 10));
        }
        return Err(CoreError::Invalid(format!(
            "settlement selector '{selector}' matches {} settlements exactly: {}; use a canonical key",
            exact.len(),
            labels.join(", ")
        )));
    }
    let needle = trimmed.to_ascii_lowercase();
    let partial: Vec<&settlements::SettlementInfo> = report
        .settlements
        .iter()
        .filter(|settlement| {
            let fields = [
                Some(settlement.key.as_str()),
                settlement.editor_id.as_deref(),
                Some(settlement.display_name.as_str()),
                settlement.location_name.as_deref(),
                settlement.marker_name.as_deref(),
            ];
            fields
                .into_iter()
                .flatten()
                .any(|value| value.to_ascii_lowercase().contains(&needle))
        })
        .collect();
    if partial.len() == 1 {
        return Ok(partial[0]);
    }
    if partial.len() > 1 {
        let mut labels: Vec<String> = partial
            .iter()
            .take(10)
            .map(|settlement| {
                format!("{} [{}]", settlement.display_name, settlement.key)
            })
            .collect();
        if partial.len() > 10 {
            labels.push(format!("... and {} more", partial.len() - 10));
        }
        return Err(CoreError::Invalid(format!(
            "settlement selector '{selector}' matches {} settlements (substring match must be unique): {}",
            partial.len(),
            labels.join(", ")
        )));
    }
    Err(CoreError::NotFound(format!(
        "settlement '{selector}' not found in profile '{}' ({} settlement(s) scanned)",
        report.profile,
        report.settlements.len()
    )))
}

fn validate_patch_plugin_name(name: &str) -> Result<String, CoreError> {
    let trimmed = name.trim();
    let lower = trimmed.to_ascii_lowercase();
    if trimmed.is_empty()
        || trimmed.len() > 120
        || trimmed.starts_with('.')
        || !lower.ends_with(".esp")
        || trimmed.contains('/')
        || trimmed.contains('\\')
        || trimmed.chars().any(char::is_control)
    {
        return Err(CoreError::Invalid(format!(
            "--plugin-name must be a plain .esp filename (got '{name}')"
        )));
    }
    Ok(trimmed.to_owned())
}

fn run(cli: &Cli) -> Result<Output, AppError> {
    match &cli.command {
        Command::Nexus { command } => match command {
            NexusCommand::Status => {
                let client = NexusClient::from_config()?;
                let user: UserValidation = client.validate_user()?;
                let name = user.name.as_deref().unwrap_or("(no name)").to_owned();
                Ok(Output {
                    data: serde_json::to_value(&user).map_err(CoreError::from)?,
                    human: format!(
                        "user: {name} (id {})\npremium: {}\nsupporter: {}",
                        user.user_id, user.is_premium, user.is_supporter
                    ),
                })
            }
            NexusCommand::Files { game, mod_id } => {
                let domain = games::nexus_domain(game).unwrap_or(game.as_str());
                let client = NexusClient::from_config()?;
                let files = client.mod_files(domain, *mod_id)?;
                let human = files
                    .iter()
                    .map(|f| {
                        format!(
                            "{}  {}  [{}]",
                            f.file_id,
                            f.file_name,
                            f.category_name.as_deref().unwrap_or("?")
                        )
                    })
                    .collect::<Vec<_>>()
                    .join("\n");
                Ok(Output {
                    data: serde_json::to_value(&files).map_err(CoreError::from)?,
                    human,
                })
            }
        },
        Command::Games { command } => match command {
            GamesCommand::Detect { game_path } => {
                let list = games::detect_all(game_path.as_deref())?;
                let human = if list.is_empty() {
                    "no managed supported games detected".to_owned()
                } else {
                    list.iter()
                        .map(|g| format!("{}: {} ({})", g.name, g.install_dir, g.source))
                        .collect::<Vec<_>>()
                        .join("\n")
                };
                Ok(Output {
                    data: serde_json::json!({ "games": list }),
                    human,
                })
            }
            GamesCommand::Add {
                game,
                path,
                prefix_path,
            } => {
                let id = games::canonical_game(game).ok_or_else(|| {
                    CoreError::Invalid(format!(
                        "unknown game '{game}' (known: fo4, cp2077, starfield)"
                    ))
                })?;
                modsmith_core::config::set_game_install_dir(id, Some(path))?;
                if let Some(prefix) = prefix_path {
                    modsmith_core::config::set_game_prefix_dir(id, Some(prefix))?;
                }
                modsmith_core::config::set_game_managed(id, true)?;
                let registry = games::game_registry()?;
                let entry = registry.iter().find(|entry| entry.id == id);
                let human = match entry {
                    Some(entry) => format!(
                        "managed game '{}' ({}) added: {} [{}]",
                        entry.name,
                        entry.id,
                        entry
                            .install
                            .as_ref()
                            .map(|install| install.install_dir.as_str())
                            .or(entry.configured_path.as_deref())
                            .unwrap_or("(not found)"),
                        entry
                            .install
                            .as_ref()
                            .map(|install| install.source.as_str())
                            .unwrap_or("missing")
                    ),
                    None => format!("managed game '{id}' added"),
                };
                let mut out = json_output(&serde_json::json!({
                    "game": id,
                    "registry": registry,
                }))?;
                out.human = human;
                Ok(out)
            }
            GamesCommand::Enable { game } => {
                let id = games::canonical_game(game).ok_or_else(|| {
                    CoreError::Invalid(format!(
                        "unknown game '{game}' (known: fo4, cp2077, starfield)"
                    ))
                })?;
                modsmith_core::config::set_game_managed(id, true)?;
                let registry = games::game_registry()?;
                let mut out = json_output(&serde_json::json!({
                    "game": id,
                    "managed": true,
                    "registry": registry,
                }))?;
                out.human = format!("game '{}' ({}) is now managed", games::display_name(id), id);
                Ok(out)
            }
            GamesCommand::Disable { game } => {
                let id = games::canonical_game(game).ok_or_else(|| {
                    CoreError::Invalid(format!(
                        "unknown game '{game}' (known: fo4, cp2077, starfield)"
                    ))
                })?;
                modsmith_core::config::set_game_managed(id, false)?;
                let registry = games::game_registry()?;
                let mut out = json_output(&serde_json::json!({
                    "game": id,
                    "managed": false,
                    "registry": registry,
                }))?;
                out.human = format!(
                    "game '{}' ({}) is no longer managed (profiles remain, auto-detection/deploy is disabled)",
                    games::display_name(id),
                    id
                );
                Ok(out)
            }
            GamesCommand::LaunchOptions {
                game,
                apply,
                reset,
                steam_root,
            } => {
                if game.is_none() {
                    if *apply || *reset {
                        return Err(CoreError::Invalid(
                            "games launch-options --apply/--reset requires a game (fo4, cp2077 or starfield)"
                                .to_owned(),
                        )
                        .into());
                    }
                    let presets = modsmith_core::steam_launch::all_presets();
                    let files =
                        modsmith_core::steam_launch::find_localconfig_files(steam_root.as_deref());
                    let running = modsmith_core::steam_launch::steam_running();
                    let mut human = String::new();
                    for preset in &presets {
                        if !human.is_empty() {
                            human.push('\n');
                        }
                        human.push_str(&format!(
                            "{} ({}):\n  {}\n  {}",
                            preset.name, preset.app_id, preset.launch_options, preset.notes
                        ));
                    }
                    if files.is_empty() {
                        human.push_str("\nSteam localconfig.vdf: not found");
                    } else {
                        human.push_str("\nlocalconfig.vdf:");
                        for file in &files {
                            human.push_str(&format!("\n  {}", file.display()));
                        }
                    }
                    if running {
                        human.push_str(
                            "\nSteam is running; close Steam completely before using --apply.",
                        );
                    }
                    let mut out = json_output(&serde_json::json!({
                        "presets": presets,
                        "localconfigs": files.iter().map(|p| p.display().to_string()).collect::<Vec<_>>(),
                        "steam_running": running,
                    }))?;
                    out.human = human;
                    return Ok(out);
                }
                let report = modsmith_core::steam_launch::steam_launch_options(
                    game.as_deref(),
                    steam_root.as_deref(),
                    *apply,
                    *reset,
                )?;
                let mut human = format!(
                    "{} Steam launch options for {} ({}): {}",
                    if report.applied {
                        "applied"
                    } else if report.apply_requested {
                        "unchanged"
                    } else {
                        "preview:"
                    },
                    report.name,
                    report.app_id,
                    if report.options_to_write.is_empty() {
                        "(empty / reset)"
                    } else {
                        report.options_to_write.as_str()
                    }
                );
                human.push_str(&format!("\n  {}", report.notes));
                for file in &report.localconfigs {
                    human.push_str(&format!(
                        "\n  {}: {}{}",
                        file.path,
                        if file.applied {
                            "updated"
                        } else if file.changed {
                            "would change"
                        } else {
                            "unchanged"
                        },
                        file.backup_path
                            .as_deref()
                            .map(|path| format!(" (backup: {path})"))
                            .unwrap_or_default()
                    ));
                    if let Some(current) = &file.current {
                        human.push_str(&format!("\n    previous: {current:?}"));
                    }
                }
                if report.apply_requested && !report.applied && report.steam_running {
                    human.push_str("\n  Steam is running; close Steam completely and retry.");
                }
                let mut out = json_output(&report)?;
                out.human = human;
                Ok(out)
            }
            GamesCommand::Prerequisites => {
                let statuses = modsmith_core::prerequisites::check_prerequisites()?;
                let mut human = String::new();
                for (index, status) in statuses.iter().enumerate() {
                    if index > 0 {
                        human.push('\n');
                    }
                    let state = if !status.game_detected {
                        "NOT DETECTED"
                    } else if status.installed {
                        "OK"
                    } else {
                        "MISSING"
                    };
                    human.push_str(&format!(
                        "[{state}] {} - {} (required for {})",
                        status.game_name, status.tool, status.required_for
                    ));
                    if let Some(path) = &status.checked_path {
                        human.push_str(&format!("\n  checked: {path}"));
                    }
                    human.push_str(&format!("\n  {}", status.hint));
                }
                let ok = statuses.iter().all(|status| status.installed);
                let mut out = json_output(&serde_json::json!({
                    "all_installed": ok,
                    "prerequisites": statuses,
                }))?;
                out.human = human;
                Ok(out)
            }
        },
        Command::Config { command } => match command {
            ConfigCommand::Show => {
                let paths = modsmith_core::config::load_game_paths();
                let config_path = modsmith_core::config::game_paths_path()
                    .map(|path| path.display().to_string())
                    .unwrap_or_default();
                let mut human = format!("config file: {config_path}");
                if let Some(path) = &paths.fo4_game_path {
                    human.push_str(&format!("\nFallout 4 install path: {path}"));
                } else {
                    human.push_str("\nFallout 4 install path: (auto-detect)");
                }
                if let Some(path) = &paths.fo4_prefix_path {
                    human.push_str(&format!("\nProton/Wine prefix: {path}"));
                } else {
                    human.push_str("\nProton/Wine prefix: (auto-detect)");
                }
                if let Some(command) = &paths.fo4_launch_command {
                    human.push_str(&format!("\nFallout 4 launch command: {command}"));
                } else {
                    human.push_str("\nFallout 4 launch command: (Steam default)");
                }
                if let Some(path) = paths.configured_downloads_dir() {
                    human.push_str(&format!("\nDownloads directory: {}", path.display()));
                } else if let Some(dir) = modsmith_core::config::data_dir() {
                    human.push_str(&format!(
                        "\nDownloads directory: {} (default)",
                        dir.join("downloads").display()
                    ));
                } else {
                    human.push_str("\nDownloads directory: (default)");
                }
                if let Ok(Some(install)) = games::detect_fo4(None) {
                    human.push_str(&format!(
                        "\ndetected: {} (data: {}, prefix: {}, source: {})",
                        install.install_dir,
                        install.data_dir,
                        install.prefix_dir.as_deref().unwrap_or("(none)"),
                        install.source
                    ));
                }
                if let Ok(registry) = games::game_registry() {
                    for entry in &registry {
                        human.push_str(&format!(
                            "\nmanaged games: {} ({}): managed={} path={} detected={}",
                            entry.name,
                            entry.id,
                            entry.managed,
                            entry.configured_path.as_deref().unwrap_or("(auto)"),
                            entry
                                .install
                                .as_ref()
                                .map(|install| format!(
                                    "{} ({})",
                                    install.install_dir, install.source
                                ))
                                .unwrap_or_else(|| "(not detected)".to_owned())
                        ));
                    }
                }
                let mut out = json_output(&serde_json::json!({
                    "config_path": config_path,
                    "paths": paths,
                    "effective_downloads_dir": paths
                        .configured_downloads_dir()
                        .or_else(|| modsmith_core::config::data_dir().map(|dir| dir.join("downloads")))
                        .map(|path| path.display().to_string()),
                    "env": {
                        "MODSMITH_FO4_PATH": std::env::var("MODSMITH_FO4_PATH").ok(),
                        "MODSMITH_FO4_PREFIX": std::env::var("MODSMITH_FO4_PREFIX").ok(),
                    }
                }))?;
                out.human = human;
                Ok(out)
            }
            ConfigCommand::Set {
                fo4_game_path,
                fo4_prefix_path,
                fo4_launch_command,
                downloads_dir,
                clear_fo4_game_path,
                clear_fo4_prefix_path,
                clear_fo4_launch_command,
                clear_downloads_dir,
            } => {
                let mut paths = modsmith_core::config::load_game_paths();
                if *clear_fo4_game_path {
                    paths.fo4_game_path = None;
                }
                if *clear_fo4_prefix_path {
                    paths.fo4_prefix_path = None;
                }
                if *clear_fo4_launch_command {
                    paths.fo4_launch_command = None;
                }
                if *clear_downloads_dir {
                    paths.downloads_dir = None;
                }
                if let Some(path) = downloads_dir {
                    if !path.is_dir() {
                        return Err(CoreError::Invalid(format!(
                            "downloads directory is not a directory: {}",
                            path.display()
                        ))
                        .into());
                    }
                    let absolute = std::fs::canonicalize(path).map_err(CoreError::from)?;
                    paths.downloads_dir = Some(absolute.display().to_string());
                }
                if let Some(path) = fo4_game_path {
                    if !path.is_dir() {
                        return Err(CoreError::Invalid(format!(
                            "Fallout 4 game path is not a directory: {}",
                            path.display()
                        ))
                        .into());
                    }
                    let absolute = std::fs::canonicalize(path).map_err(CoreError::from)?;
                    paths.fo4_game_path = Some(absolute.display().to_string());
                    paths.game_mut("fo4").managed = true;
                }
                if let Some(path) = fo4_prefix_path {
                    if !path.is_dir() {
                        return Err(CoreError::Invalid(format!(
                            "Proton/Wine prefix is not a directory: {}",
                            path.display()
                        ))
                        .into());
                    }
                    let absolute = std::fs::canonicalize(path).map_err(CoreError::from)?;
                    paths.fo4_prefix_path = Some(absolute.display().to_string());
                }
                if let Some(command) = fo4_launch_command {
                    let trimmed = command.trim().to_owned();
                    paths.fo4_launch_command = (!trimmed.is_empty()).then_some(trimmed);
                }
                modsmith_core::config::save_game_paths(&paths)?;
                let config_path = modsmith_core::config::game_paths_path()
                    .map(|path| path.display().to_string())
                    .unwrap_or_default();
                let downloads_effective = paths
                    .configured_downloads_dir()
                    .or_else(|| modsmith_core::config::data_dir().map(|dir| dir.join("downloads")));
                let human = format!(
                    "saved game paths to {config_path}: game={} prefix={} launch_command={} downloads={}",
                    paths.fo4_game_path.as_deref().unwrap_or("(auto)"),
                    paths.fo4_prefix_path.as_deref().unwrap_or("(auto)"),
                    paths
                        .fo4_launch_command
                        .as_deref()
                        .unwrap_or("(Steam default)"),
                    downloads_effective
                        .as_ref()
                        .map(|path| path.display().to_string())
                        .unwrap_or_else(|| "(default)".to_owned())
                );
                let mut out = json_output(&serde_json::json!({
                    "config_path": config_path,
                    "paths": paths,
                    "effective_downloads_dir": downloads_effective
                        .map(|path| path.display().to_string()),
                }))?;
                out.human = human;
                Ok(out)
            }
        },
        Command::Mods { command } => {
            let store = Store::open_default()?;
            match command {
                ModsCommand::Add {
                    archive,
                    name,
                    fomod_choices,
                    game,
                    data_root,
                } => {
                    let choices = read_choices_file(fomod_choices.as_deref())?;
                    let outcome = store.add_archive_with_data_root(
                        archive,
                        name.as_deref(),
                        None,
                        choices.as_ref(),
                        data_root.as_deref(),
                    )?;
                    if let Some(game) = game.as_deref() {
                        store.set_mod_game(&outcome.record.id, game)?;
                    }
                    let mut human = format!(
                        "{} mod {} '{}' ({} files)",
                        if outcome.created { "added" } else { "existing" },
                        outcome.record.id,
                        outcome.record.name,
                        outcome.record.files.len()
                    );
                    if let Some(fomod) = &outcome.record.fomod {
                        human.push('\n');
                        human.push_str(&fomod_notice_text(&outcome.record.id, fomod));
                    }
                    let mut out = json_output(&outcome)?;
                    out.human = human;
                    Ok(out)
                }
                ModsCommand::Roots { archive } => {
                    let report = modsmith_core::store::inspect_archive_layout(archive)?;
                    let human = report
                        .candidates
                        .iter()
                        .map(|candidate| {
                            format!(
                                "{}{}  {} file(s)  score {}  [{}]{}",
                                if candidate.recommended { "* " } else { "  " },
                                if candidate.path.is_empty() {
                                    "(archive root)".to_owned()
                                } else {
                                    candidate.path.clone()
                                },
                                candidate.files,
                                candidate.score,
                                candidate.indicators.join(", "),
                                if candidate.has_fomod { "  +fomod" } else { "" }
                            )
                        })
                        .collect::<Vec<_>>()
                        .join("\n");
                    let mut out = json_output(&report)?;
                    out.human = format!(
                        "{} candidate(s) in {} ({}){}:\n{}",
                        report.candidates.len(),
                        report.archive,
                        report.archive_kind,
                        if report.needs_choice {
                            " - multiple unrelated roots, choose with --data-root"
                        } else {
                            ""
                        },
                        human
                    );
                    Ok(out)
                }
                ModsCommand::Show { mod_id } => {
                    let record = store.load_mod(mod_id)?;
                    json_output(&record)
                }
                ModsCommand::Categorize {
                    mod_id,
                    category,
                    clear,
                } => {
                    let value = if *clear { None } else { category.as_deref() };
                    if value.is_none() && !*clear {
                        return Err(CoreError::Invalid(
                            "provide a category or pass --clear".to_owned(),
                        )
                        .into());
                    }
                    let record = store.set_category(mod_id, value)?;
                    json_output(&record)
                }
                ModsCommand::Rename { mod_id, name } => {
                    let record = store.rename_mod(mod_id, name)?;
                    json_output(&record)
                }
                ModsCommand::AddCategory { name } => {
                    let categories = store.add_custom_category(name)?;
                    let stored = categories
                        .iter()
                        .find(|category| category.eq_ignore_ascii_case(name.trim()))
                        .cloned()
                        .unwrap_or_else(|| name.trim().to_owned());
                    let data = serde_json::json!({
                        "name": stored,
                        "custom": categories,
                    });
                    let mut out = json_output(&data)?;
                    out.human = format!("custom category '{stored}' is available");
                    Ok(out)
                }
                ModsCommand::Categories => {
                    let custom = store.list_custom_categories()?;
                    let mut categories = vec![modsmith_core::loadorder::UNCATEGORIZED.to_owned()];
                    categories.extend(
                        modsmith_core::loadorder::DEFAULT_CATEGORIES
                            .iter()
                            .map(|category| (*category).to_owned()),
                    );
                    categories.extend(custom.iter().cloned());
                    let data = serde_json::json!({
                        "uncategorized": modsmith_core::loadorder::UNCATEGORIZED,
                        "built_in": modsmith_core::loadorder::DEFAULT_CATEGORIES,
                        "custom": custom,
                        "categories": categories,
                    });
                    let mut out = json_output(&data)?;
                    out.human = categories.join("\n");
                    Ok(out)
                }
                ModsCommand::MergeAssets {
                    name,
                    mods,
                    profile,
                    enable,
                    dry_run,
                } => {
                    if *enable && profile.is_none() {
                        return Err(
                            CoreError::Invalid("--enable requires --profile".to_owned()).into()
                        );
                    }
                    let report = assets::merge_mod_assets(
                        &store,
                        name,
                        mods,
                        if *enable { profile.as_deref() } else { None },
                        *dry_run,
                    )
                    .map_err(|error| CoreError::Invalid(error.to_string()))?;
                    let mut human = if report.dry_run {
                        format!(
                            "dry-run merge '{}': {} output file(s) ({} loose copied, {} BA2 archive(s)/{} entry(ies) extracted, {} overridden, {} plugin(s) skipped) from {} source(s)",
                            report.name,
                            report.output_files,
                            report.copied_loose_files,
                            report.extracted_ba2_archives,
                            report.extracted_ba2_files,
                            report.overridden_files,
                            report.skipped_plugin_files,
                            report.sources.len()
                        )
                    } else {
                        format!(
                            "created merged mod {} '{}' in PATCHES: {} output file(s) ({} loose copied, {} BA2 archive(s)/{} entry(ies) extracted, {} overridden, {} plugin(s) skipped){}",
                            report.mod_id.as_deref().unwrap_or("?"),
                            report.mod_name.as_deref().unwrap_or(&report.name),
                            report.output_files,
                            report.copied_loose_files,
                            report.extracted_ba2_archives,
                            report.extracted_ba2_files,
                            report.overridden_files,
                            report.skipped_plugin_files,
                            if let Some(profile) = &report.enabled_in {
                                format!(", enabled last in '{profile}'")
                            } else {
                                String::new()
                            }
                        )
                    };
                    if report.skipped_game_root_files > 0 {
                        human.push_str(&format!(
                            "\nskipped {} game-root file(s) (asset merge covers Data assets)",
                            report.skipped_game_root_files
                        ));
                    }
                    for warning in &report.warnings {
                        human.push_str(&format!("\nwarning: {warning}"));
                    }
                    let mut out = json_output(&report)?;
                    out.human = human;
                    Ok(out)
                }
                ModsCommand::Configure {
                    mod_id,
                    fomod_choices,
                } => {
                    let choices = read_choices_file(fomod_choices.as_deref())?;
                    let record = store.configure_fomod(mod_id, choices.as_ref())?;
                    let mut human = format!(
                        "configured mod {} '{}' ({} files)",
                        record.id,
                        record.name,
                        record.files.len()
                    );
                    if let Some(fomod) = &record.fomod {
                        human.push('\n');
                        human.push_str(&fomod_notice_text(&record.id, fomod));
                    }
                    let mut out = json_output(&record)?;
                    out.human = human;
                    Ok(out)
                }
                ModsCommand::List => {
                    let mods = store.list_mods()?;
                    let human = if mods.is_empty() {
                        "no mods in store".to_owned()
                    } else {
                        mods.iter()
                            .map(|m| {
                                format!(
                                    "{}  {}  [{}]  ({} files)",
                                    m.id,
                                    m.name,
                                    m.category.as_deref().unwrap_or("UNCATEGORIZED"),
                                    m.files.len()
                                )
                            })
                            .collect::<Vec<_>>()
                            .join("\n")
                    };
                    Ok(Output {
                        data: serde_json::json!({ "mods": mods }),
                        human,
                    })
                }
            }
        }
        Command::MenuMaker { command } => {
            let store = Store::open_default()?;
            match command {
                MenuMakerCommand::Items {
                    profile,
                    filter,
                    limit,
                } => {
                    let state = menus::load_state(&store)?;
                    let profile_name = menu::resolve_profile(&store, &state, profile.as_deref())
                        .map_err(|error| CoreError::Invalid(error.to_string()))?;
                    let catalog = menus::catalog_for_profile(&store, &profile_name)?;
                    let terms: Vec<String> = filter
                        .as_deref()
                        .unwrap_or("")
                        .split_whitespace()
                        .map(str::to_ascii_lowercase)
                        .collect();
                    let matching: Vec<&menus::MenuItemCatalogEntry> = catalog
                        .items
                        .iter()
                        .filter(|item| {
                            if terms.is_empty() {
                                return true;
                            }
                            let haystack = format!(
                                "{} {} {} {} {} {:08X} {} {}",
                                item.name,
                                item.editor_id.as_deref().unwrap_or(""),
                                item.key,
                                item.source_mod_name,
                                item.source_plugin,
                                item.source_form_id,
                                item.workbench_name.as_deref().unwrap_or(""),
                                item.existing_menus.join(" ")
                            )
                            .to_ascii_lowercase();
                            terms.iter().all(|term| haystack.contains(term))
                        })
                        .collect();
                    let total_matching = matching.len();
                    let limit = if *limit == 0 { total_matching } else { *limit };
                    let selected: Vec<&menus::MenuItemCatalogEntry> =
                        matching.into_iter().take(limit).collect();
                    let mut lines = Vec::new();
                    for item in &selected {
                        lines.push(format!(
                            "{}  {}  [{}]  source={} ({})  {}{}",
                            item.key,
                            item.name,
                            item.workbench_name
                                .as_deref()
                                .or(item.workbench_editor_id.as_deref())
                                .unwrap_or("?"),
                            item.source_mod_name,
                            item.source_plugin,
                            item.existing_menus
                                .first()
                                .map(|path| format!("menu={path}"))
                                .unwrap_or_else(|| "no existing menu".to_owned()),
                            if item.model_path.is_some() {
                                "  [model]"
                            } else {
                                ""
                            }
                        ));
                    }
                    if lines.is_empty() {
                        lines.push("no workshop menu items matched".to_owned());
                    }
                    let data = serde_json::json!({
                        "profile": profile_name,
                        "plugins_scanned": catalog.plugins_scanned,
                        "total_items": catalog.items.len(),
                        "matching_items": total_matching,
                        "shown": selected.len(),
                        "items": selected,
                        "warnings": catalog.warnings,
                    });
                    Ok(Output {
                        data,
                        human: format!(
                            "{} workshop menu item(s) in '{}' ({} matching, showing {}){}{}",
                            catalog.items.len(),
                            profile_name,
                            total_matching,
                            selected.len(),
                            if catalog.warnings.is_empty() {
                                ""
                            } else {
                                "\nwarnings:\n"
                            },
                            catalog.warnings.join("\n")
                        ) + "\n"
                            + &lines.join("\n"),
                    })
                }
                MenuMakerCommand::Menus => {
                    let state = menus::load_state(&store)?;
                    let human = if state.menus.is_empty() {
                        "no custom menus yet (use `menumaker create --name <name> --profile <profile>`)".to_owned()
                    } else {
                        state
                            .menus
                            .iter()
                            .map(|menu| {
                                let items = if menu.items.is_empty() {
                                    "(no items)".to_owned()
                                } else {
                                    menu.items
                                        .iter()
                                        .map(|item| format!("{} [{}]", item.name, item.key))
                                        .collect::<Vec<_>>()
                                        .join(", ")
                                };
                                format!(
                                    "{}  {}  {}  [{}]  {} item(s): {}",
                                    menu.id,
                                    menu.name,
                                    menu.editor_id,
                                    menu.id,
                                    menu.items.len(),
                                    items
                                )
                            })
                            .collect::<Vec<_>>()
                            .join("\n")
                    };
                    Ok(Output {
                        data: serde_json::json!({
                            "state_path": menus::state_path(&store).display().to_string(),
                            "plugin_name": state.plugin_name,
                            "mod_id": state.mod_id,
                            "plugin_dirty": state.plugin_dirty,
                            "profile": state.profile,
                            "enabled_in_profile": state.enabled_in_profile,
                            "menus": state.menus,
                        }),
                        human,
                    })
                }
                MenuMakerCommand::Create {
                    name,
                    profile,
                    no_enable,
                } => {
                    let (created, report) = menu::create_menu_and_rebuild(
                        &store,
                        name,
                        profile.as_deref(),
                        !*no_enable,
                    )
                    .map_err(|error| CoreError::Invalid(error.to_string()))?;
                    let human = format!(
                        "created custom menu '{}' ({}) with {} item(s); generated {} '{}' ({} bytes, {} master(s)){}{}",
                        created.name,
                        created.id,
                        created.items.len(),
                        report.plugin_path.as_deref().unwrap_or("?"),
                        report.mod_name,
                        report.bytes,
                        report.masters.len(),
                        if report.enabled_in.is_some() {
                            format!("; enabled last in '{}'", report.profile)
                        } else {
                            String::new()
                        },
                        if report.warnings.is_empty() {
                            String::new()
                        } else {
                            format!("\nwarnings:\n{}", report.warnings.join("\n"))
                        }
                    );
                    Ok(Output {
                        data: serde_json::json!({ "menu": created, "build": report }),
                        human,
                    })
                }
                MenuMakerCommand::Add {
                    menu,
                    items,
                    profile,
                } => {
                    let state = menus::load_state(&store)?;
                    let profile_name = menu::resolve_profile(&store, &state, profile.as_deref())
                        .map_err(|error| CoreError::Invalid(error.to_string()))?;
                    let catalog = menus::catalog_for_profile(&store, &profile_name)?;
                    let mut added = Vec::new();
                    let mut already = Vec::new();
                    for reference in items {
                        let Some(entry) = menus::find_catalog_item(&catalog, reference) else {
                            return Err(CoreError::NotFound(format!(
                                "catalog item '{reference}' not found in profile '{profile_name}'"
                            ))
                            .into());
                        };
                        if menu::add_item_to_menu(&store, menu, entry)
                            .map_err(|error| CoreError::Invalid(error.to_string()))?
                        {
                            added.push(entry.key.clone());
                        } else {
                            already.push(entry.key.clone());
                        }
                    }
                    let report = menu::rebuild_menu_plugin(&store, Some(&profile_name), false)
                        .map_err(|error| CoreError::Invalid(error.to_string()))?;
                    let mut human = format!(
                        "added {} item(s) to menu '{}'{}; generated {} ({} active item(s), {} inactive)",
                        added.len(),
                        menu,
                        if already.is_empty() {
                            String::new()
                        } else {
                            format!(" ({} already present)", already.len())
                        },
                        report.plugin_path.as_deref().unwrap_or("?"),
                        report.active_items,
                        report.inactive_items
                    );
                    if !report.warnings.is_empty() {
                        human.push_str(&format!("\nwarnings:\n{}", report.warnings.join("\n")));
                    }
                    for note in &report.inactive {
                        human.push_str(&format!("\ninactive: {note}"));
                    }
                    Ok(Output {
                        data: serde_json::json!({
                            "menu": menu,
                            "added": added,
                            "already_present": already,
                            "build": report,
                        }),
                        human,
                    })
                }
                MenuMakerCommand::Remove {
                    menu,
                    items,
                    profile,
                } => {
                    let mut removed = Vec::new();
                    let mut missing = Vec::new();
                    for reference in items {
                        match menu::remove_item_from_menu(&store, menu, reference)
                            .map_err(|error| CoreError::Invalid(error.to_string()))?
                        {
                            Some(item) => removed.push(item),
                            None => missing.push(reference.clone()),
                        }
                    }
                    let report = menu::rebuild_menu_plugin(&store, profile.as_deref(), false)
                        .map_err(|error| CoreError::Invalid(error.to_string()))?;
                    let human = format!(
                        "removed {} item(s) from menu '{}'{}; generated {} ({} active item(s))",
                        removed.len(),
                        menu,
                        if missing.is_empty() {
                            String::new()
                        } else {
                            format!(" ({} not found: {})", missing.len(), missing.join(", "))
                        },
                        report.plugin_path.as_deref().unwrap_or("?"),
                        report.active_items
                    );
                    Ok(Output {
                        data: serde_json::json!({
                            "menu": menu,
                            "removed": removed,
                            "not_found": missing,
                            "build": report,
                        }),
                        human,
                    })
                }
                MenuMakerCommand::Delete { menu, profile } => {
                    let removed = menu::delete_menu(&store, menu)
                        .map_err(|error| CoreError::Invalid(error.to_string()))?;
                    let mut state = menus::load_state(&store)?;
                    let removed_mod = if state.menus.is_empty() {
                        menu::remove_generated_mod_if_unused(&store, &mut state)
                            .map_err(|error| CoreError::Invalid(error.to_string()))?
                    } else {
                        false
                    };
                    let report = if removed_mod {
                        None
                    } else {
                        Some(
                            menu::rebuild_menu_plugin(&store, profile.as_deref(), false)
                                .map_err(|error| CoreError::Invalid(error.to_string()))?,
                        )
                    };
                    let human = format!(
                        "deleted menu '{}' ({} item(s)){}",
                        removed.name,
                        removed.items.len(),
                        if removed_mod {
                            "; removed unused generated MenuMaker mod".to_owned()
                        } else {
                            format!(
                                "; generated {} now has {} active item(s)",
                                report
                                    .as_ref()
                                    .and_then(|report| report.plugin_path.as_deref())
                                    .unwrap_or("?"),
                                report
                                    .as_ref()
                                    .map(|report| report.active_items)
                                    .unwrap_or(0)
                            )
                        }
                    );
                    Ok(Output {
                        data: serde_json::json!({
                            "deleted": removed,
                            "generated_mod_removed": removed_mod,
                            "build": report,
                        }),
                        human,
                    })
                }
                MenuMakerCommand::Check { profile } => {
                    let report = menu::rebuild_menu_plugin(&store, profile.as_deref(), false)
                        .map_err(|error| CoreError::Invalid(error.to_string()))?;
                    let human = format!(
                        "check profile '{}': {} orphan item(s) pruned, {} active item(s), {} inactive{}",
                        report.profile,
                        report.pruned_orphans.len(),
                        report.active_items,
                        report.inactive_items,
                        if report.pruned_orphans.is_empty() {
                            String::new()
                        } else {
                            format!("\npruned:\n{}", report.pruned_orphans.join("\n"))
                        }
                    );
                    Ok(Output {
                        data: serde_json::to_value(&report)
                            .map_err(|error| CoreError::Other(error.to_string()))?,
                        human,
                    })
                }
                MenuMakerCommand::Rebuild { profile } => {
                    let report = menu::rebuild_menu_plugin(&store, profile.as_deref(), false)
                        .map_err(|error| CoreError::Invalid(error.to_string()))?;
                    let human = format!(
                        "rebuilt {} for profile '{}' ({} menu(s), {} active item(s), {} inactive, {} master(s), {} bytes){}",
                        report.plugin_path.as_deref().unwrap_or("?"),
                        report.profile,
                        report.menus,
                        report.active_items,
                        report.inactive_items,
                        report.masters.len(),
                        report.bytes,
                        if report.warnings.is_empty() {
                            String::new()
                        } else {
                            format!("\nwarnings:\n{}", report.warnings.join("\n"))
                        }
                    );
                    Ok(Output {
                        data: serde_json::to_value(&report)
                            .map_err(|error| CoreError::Other(error.to_string()))?,
                        human,
                    })
                }
                MenuMakerCommand::Preview {
                    item,
                    out,
                    profile,
                    width,
                    height,
                } => {
                    let state = menus::load_state(&store)?;
                    let profile_name = menu::resolve_profile(&store, &state, profile.as_deref())
                        .map_err(|error| CoreError::Invalid(error.to_string()))?;
                    let catalog = menus::catalog_for_profile(&store, &profile_name)?;
                    let Some(entry) = menus::find_catalog_item(&catalog, item) else {
                        return Err(CoreError::NotFound(format!(
                            "catalog item '{item}' not found in profile '{profile_name}'"
                        ))
                        .into());
                    };
                    let model_path = entry.model_path.clone();
                    let Some(model) = menu::load_item_catalog_preview(&store, &profile_name, entry)
                        .map_err(|error| CoreError::Other(error.to_string()))?
                    else {
                        return Err(CoreError::NotFound(format!(
                            "model '{}' for item '{}' was not found in game Data or BA2 archives",
                            model_path.as_deref().unwrap_or("(none)"),
                            entry.name
                        ))
                        .into());
                    };
                    let mesh_count = model.meshes.len();
                    let textured_count = model
                        .meshes
                        .iter()
                        .filter(|mesh| mesh.texture.is_some())
                        .count();
                    let rel = model.rel;
                    if let Some(parent) = out.parent() {
                        std::fs::create_dir_all(parent).map_err(CoreError::from)?;
                    }
                    render::render_textured_meshes_to_png(
                        &model.meshes,
                        *width,
                        *height,
                        render::CameraView::Front,
                        out,
                    )
                    .map_err(|error| CoreError::Other(error.to_string()))?;
                    let data = serde_json::json!({
                        "item": entry.key,
                        "name": entry.name,
                        "model_path": model_path,
                        "resolved_asset": rel,
                        "meshes": mesh_count,
                        "textured_meshes": textured_count,
                        "view": "front",
                        "out": out.display().to_string(),
                        "width": width,
                        "height": height,
                    });
                    Ok(Output {
                        human: format!(
                            "rendered preview for {} '{}' ({} mesh(es), {} textured, {}x{}) to {}",
                            entry.key,
                            entry.name,
                            mesh_count,
                            textured_count,
                            width,
                            height,
                            out.display()
                        ),
                        data,
                    })
                }
            }
        }
        Command::MenuRepair { command } => {
            let store = Store::open_default()?;
            match command {
                MenuRepairCommand::Check { profile, all } => {
                    let profile_name =
                        menu_repair_core::resolve_profile(&store, profile.as_deref())?;
                    let report = menu_repair_core::scan_profile(&store, &profile_name)?;
                    let mut lines = vec![format!(
                        "MenuRepair '{}': {} vanilla WorkshopMenu* list(s) checked across {} plugin(s); {} need repair ({} issue(s)){}",
                        report.profile,
                        report.menus_checked,
                        report.plugins_scanned,
                        report.menus_with_issues,
                        report.issues_total,
                        if report.full_replacements == 0 {
                            String::new()
                        } else {
                            format!(
                                "; {} deliberate full replacement(s) left intact",
                                report.full_replacements
                            )
                        }
                    )];
                    for menu in &report.menus {
                        if !*all && !menu.needs_repair {
                            continue;
                        }
                        lines.push(format!(
                            "{}{}  winner={}{}  {}/{} vanilla entries  merged={} entries{}",
                            menu.editor_id.as_deref().unwrap_or(&menu.key),
                            menu.full_name
                                .as_deref()
                                .map(|name| format!(" ({name})"))
                                .unwrap_or_default(),
                            menu.winner_plugin,
                            if menu.winner_mod_name.trim().is_empty()
                                || menu.winner_mod_name == "Fallout 4"
                            {
                                String::new()
                            } else {
                                format!(" [{}]", menu.winner_mod_name)
                            },
                            menu.providers
                                .last()
                                .map(|provider| provider.entry_count)
                                .unwrap_or(0),
                            menu.base_entry_count,
                            menu.merged_entries.len(),
                            if menu.needs_repair {
                                "  [needs repair]"
                            } else if menu.full_replacement {
                                "  [full replacement]"
                            } else {
                                ""
                            }
                        ));
                        for provider in &menu.providers {
                            if provider.missing_vanilla.is_empty()
                                && provider.added.is_empty()
                                && provider.duplicates.is_empty()
                            {
                                continue;
                            }
                            let mut details = Vec::new();
                            if !provider.missing_vanilla.is_empty() {
                                details.push(format!(
                                    "missing vanilla: {}",
                                    provider
                                        .missing_vanilla
                                        .iter()
                                        .map(|entry| entry.label.as_str())
                                        .collect::<Vec<_>>()
                                        .join(", ")
                                ));
                            }
                            if !provider.added.is_empty() {
                                details.push(format!(
                                    "adds: {}",
                                    provider
                                        .added
                                        .iter()
                                        .map(|entry| entry.label.as_str())
                                        .collect::<Vec<_>>()
                                        .join(", ")
                                ));
                            }
                            if !provider.duplicates.is_empty() {
                                details.push(format!(
                                    "duplicates: {}",
                                    provider
                                        .duplicates
                                        .iter()
                                        .map(|duplicate| format!(
                                            "{} x{}",
                                            duplicate.entry.label, duplicate.count
                                        ))
                                        .collect::<Vec<_>>()
                                        .join(", ")
                                ));
                            }
                            lines.push(format!(
                                "  {} [{}] ({} entries): {}",
                                provider.plugin,
                                provider.mod_name,
                                provider.entry_count,
                                details.join("; ")
                            ));
                        }
                        if !menu.missing_vanilla.is_empty() {
                            lines.push(format!(
                                "  -> winner misses vanilla: {}",
                                menu.missing_vanilla
                                    .iter()
                                    .map(|entry| entry.label.as_str())
                                    .collect::<Vec<_>>()
                                    .join(", ")
                            ));
                        }
                        if !menu.dropped_additions.is_empty() {
                            lines.push(format!(
                                "  -> dropped additions: {}",
                                menu.dropped_additions
                                    .iter()
                                    .map(|entry| entry.label.as_str())
                                    .collect::<Vec<_>>()
                                    .join(", ")
                            ));
                        }
                        if !menu.duplicates.is_empty() {
                            lines.push(format!(
                                "  -> duplicates in winner: {}",
                                menu.duplicates
                                    .iter()
                                    .map(|duplicate| format!(
                                        "{} x{}",
                                        duplicate.entry.label, duplicate.count
                                    ))
                                    .collect::<Vec<_>>()
                                    .join(", ")
                            ));
                        }
                    }
                    for warning in &report.warnings {
                        lines.push(format!("warning: {warning}"));
                    }
                    let mut out = json_output(&report)?;
                    out.human = lines.join("\n");
                    Ok(out)
                }
                MenuRepairCommand::Apply {
                    profile,
                    name,
                    menus: menu_selectors,
                    dry_run,
                    no_enable,
                } => {
                    let options = menu_repair::MenuRepairApplyOptions {
                        profile: profile.clone(),
                        mod_name: name.clone(),
                        menus: menu_selectors.clone(),
                        dry_run: *dry_run,
                        enable: !*no_enable,
                    };
                    let report = menu_repair::apply_menu_repair(&store, &options)
                        .map_err(|error| CoreError::Invalid(error.to_string()))?;
                    let human = if report.menus_patched == 0 {
                        format!(
                            "MenuRepair '{}': no workshop menu repairs needed{}",
                            report.profile,
                            if report.warnings.is_empty() {
                                String::new()
                            } else {
                                format!("\nwarnings:\n{}", report.warnings.join("\n"))
                            }
                        )
                    } else {
                        let mut lines = vec![if report.dry_run {
                            format!(
                                "MenuRepair dry-run for '{}': would patch {} menu(s), {} entries, fixing {} issue(s) with {} plugin ({} bytes, masters: {})",
                                report.profile,
                                report.menus_patched,
                                report.entries_total,
                                report.issues_fixed,
                                report.plugin_name,
                                report.bytes,
                                report.masters.join(", ")
                            )
                        } else {
                            format!(
                                "{} {} '{}' ({}): patched {} menu(s), {} entries, fixed {} issue(s){}{}",
                                if report.created { "created" } else { "updated" },
                                report.mod_name,
                                report.plugin_name,
                                report
                                    .mod_id
                                    .as_deref()
                                    .unwrap_or("?"),
                                report.menus_patched,
                                report.entries_total,
                                report.issues_fixed,
                                if report.enabled {
                                    format!(", enabled last in '{}'", report.profile)
                                } else {
                                    String::new()
                                },
                                report
                                    .plugin_path
                                    .as_deref()
                                    .map(|path| format!("\nplugin: {path}"))
                                    .unwrap_or_default()
                            )
                        }];
                        for change in &report.changes {
                            let mut parts = Vec::new();
                            if !change.missing_vanilla_restored.is_empty() {
                                parts.push(format!(
                                    "restore vanilla: {}",
                                    change
                                        .missing_vanilla_restored
                                        .iter()
                                        .map(|entry| entry.label.as_str())
                                        .collect::<Vec<_>>()
                                        .join(", ")
                                ));
                            }
                            if !change.dropped_additions_restored.is_empty() {
                                parts.push(format!(
                                    "restore additions: {}",
                                    change
                                        .dropped_additions_restored
                                        .iter()
                                        .map(|entry| entry.label.as_str())
                                        .collect::<Vec<_>>()
                                        .join(", ")
                                ));
                            }
                            if !change.duplicates_removed.is_empty() {
                                parts.push(format!(
                                    "remove duplicates: {}",
                                    change
                                        .duplicates_removed
                                        .iter()
                                        .map(|duplicate| format!(
                                            "{} x{}",
                                            duplicate.entry.label, duplicate.count
                                        ))
                                        .collect::<Vec<_>>()
                                        .join(", ")
                                ));
                            }
                            lines.push(format!(
                                "  {} ({}): {} -> {} merged entries",
                                change.editor_id.as_deref().unwrap_or(&change.key),
                                change.key,
                                if parts.is_empty() {
                                    "rebuild".to_owned()
                                } else {
                                    parts.join("; ")
                                },
                                change.merged_entry_count
                            ));
                        }
                        if !report.dry_run && !report.enabled {
                            lines.push(
                                "patch mod was not enabled; enable it last in the profile before deploy/play"
                                    .to_owned(),
                            );
                        }
                        if report.enabled && !report.dry_run {
                            lines.push(
                                "run `modsmith deploy --profile <profile>` followed by `modsmith plugins sync --profile <profile>` (or `modsmith play`) to apply the patch"
                                    .to_owned(),
                            );
                        }
                        for warning in &report.warnings {
                            lines.push(format!("warning: {warning}"));
                        }
                        lines.join("\n")
                    };
                    let mut out = json_output(&report)?;
                    out.human = human;
                    Ok(out)
                }
            }
        }
        Command::Itemsort { command } => match command {
                ItemsortCommand::Tags { game_path } => {
                    let list =
                        itemsort::supported_tags(game_path.as_deref()).map_err(studio_error_to_core)?;
                    let mut human = format!(
                        "{} FIS2 tag(s) available (source: {})",
                        list.count, list.source
                    );
                    if !list.tags.is_empty() {
                        human.push('\n');
                        human.push_str(&list.tags.join(", "));
                    }
                    for warning in &list.warnings {
                        human.push_str(&format!("\nwarning: {warning}"));
                    }
                    let mut out = json_output(&list)?;
                    out.human = human;
                    Ok(out)
                }
                ItemsortCommand::Build {
                    profile,
                    dry_run,
                    rules,
                    install_mod,
                    no_install,
                    enable,
                    keep_fis,
                    game_path,
                    prefix_path,
                } => {
                    let store = Store::open_default()?;
                    let options = itemsort::ItemSortOptions {
                        keep_fis: *keep_fis,
                        dry_run: *dry_run,
                        rules_path: rules.clone(),
                        install_mod: !*dry_run && !*no_install,
                        enable_in_profile: *enable,
                        output_name: install_mod.clone(),
                        game_path: game_path.clone(),
                        prefix_path: prefix_path.clone(),
                    };
                    let report = itemsort::sort_profile(&store, profile, &options)
                        .map_err(studio_error_to_core)?;
                    let skipped_total: usize = report.skipped.values().sum();
                    let mut human = format!(
                        "{}item sorter for profile '{}': {} record(s) scanned, {} item record(s), {} unique item(s); {} tagged, {} skipped; masters: {}",
                        if report.dry_run { "(dry-run) " } else { "" },
                        report.profile,
                        report.records_scanned,
                        report.item_records_scanned,
                        report.unique_items,
                        report.items_tagged,
                        skipped_total,
                        if report.masters.is_empty() {
                            "none".to_owned()
                        } else {
                            report.masters.join(", ")
                        }
                    );
                    if !report.tags.is_empty() {
                        let tags = report
                            .tags
                            .iter()
                            .map(|(tag, count)| format!("{tag}={count}"))
                            .collect::<Vec<_>>()
                            .join(", ");
                        human.push_str(&format!("\ntags: {tags}"));
                    }
                    if !report.skipped.is_empty() {
                        let skipped = report
                            .skipped
                            .iter()
                            .map(|(reason, count)| format!("{reason}={count}"))
                            .collect::<Vec<_>>()
                            .join(", ");
                        human.push_str(&format!("\nskipped: {skipped}"));
                    }
                    if report.innr_removed > 0 {
                        human.push_str(&format!(
                            "\nINRD removed from {} WEAP/ARMO record(s) (INNR records are not rewritten)",
                            report.innr_removed
                        ));
                    }
                    if let Some(source) = &report.rules_source {
                        human.push_str(&format!("\nrules: {source}"));
                    }
                    human.push_str(&format!("\nFIS2 tags source: {}", report.fis_tags_source));
                    for warning in &report.warnings {
                        human.push_str(&format!("\nwarning: {warning}"));
                    }
                    for example in report.unmatched_examples.iter().take(20) {
                        human.push_str(&format!(
                            "\n  skipped {} {} {} [{}]",
                            example.signature,
                            example.key,
                            example.editor_id.as_deref().unwrap_or("-"),
                            example.reason
                        ));
                    }
                    if report.unmatched_examples.len() > 20 {
                        human.push_str(&format!(
                            "\n  ... {} more skipped example(s) in JSON report",
                            report.unmatched_examples.len() - 20
                        ));
                    }
                    if let Some(plugin_name) = &report.output_plugin {
                        if report.dry_run {
                            human.push_str(&format!(
                                "\nwould package Data/{plugin_name} ({} byte(s)) as store mod '{}' in PATCHES{}; no files written (dry-run)",
                                report.output_bytes,
                                report.mod_name.as_deref().unwrap_or(itemsort::DEFAULT_MOD_NAME),
                                if *enable { ", enabled last" } else { "" }
                            ));
                        } else if let (Some(mod_id), Some(mod_name)) = (&report.mod_id, &report.mod_name) {
                            human.push_str(&format!(
                                "\nwrote Data/{plugin_name} ({} byte(s)); installed store mod {} ({}) in PATCHES{}",
                                report.output_bytes,
                                mod_id,
                                mod_name,
                                if report.enabled {
                                    format!(", enabled last in profile '{}'", report.profile)
                                } else {
                                    "; not enabled (pass --enable)".to_owned()
                                }
                            ));
                            human.push_str("\nrun `modsmith deploy --profile <profile>` and `modsmith plugins sync --profile <profile>` (or `modsmith play`) to apply the patch");
                        } else {
                            human.push_str(&format!(
                                "\nwrote Data/{plugin_name} ({} byte(s)); not installed (--no-install)",
                                report.output_bytes
                            ));
                        }
                    } else if report.items_tagged == 0 {
                        human.push_str("\nno plugin written");
                    }
                    let mut out = json_output(&report)?;
                    out.human = human;
                    Ok(out)
                }
        }
        Command::Settlements { command } => {
            let store = Store::open_default()?;
            match command {
                SettlementsCommand::List {
                    profile,
                    game_path,
                    prefix_path,
                } => {
                    let report = settlements::list_settlements(
                        &store,
                        profile,
                        game_path.as_deref(),
                        prefix_path.as_deref(),
                    )?;
                    let mut human = format!(
                        "profile '{}' ({}): {} settlement(s); {} plugin(s) in load order ({} scanned); workbench REFRs {} unique / {} occurrences; map markers {} / {}; workshop locations {}",
                        report.profile,
                        report.game,
                        report.settlements.len(),
                        report.plugins_in_load_order,
                        report.plugins_scanned,
                        report.workbench_refs_found,
                        report.workbench_ref_occurrences,
                        report.map_markers_found,
                        report.map_marker_occurrences,
                        report.workshop_locations_found
                    );
                    for settlement in &report.settlements {
                        let workbench = settlement.workbench_ref_id.as_deref().unwrap_or("-");
                        let marker = match (
                            settlement.marker_ref_id.as_deref(),
                            settlement.marker_name.as_deref(),
                        ) {
                            (Some(id), Some(name)) => format!("{id} ({name})"),
                            (Some(id), None) => id.to_owned(),
                            (None, Some(name)) => format!("- ({name})"),
                            (None, None) => "-".to_owned(),
                        };
                        let cell = settlement
                            .cell
                            .as_ref()
                            .map(settlement_cell_label)
                            .unwrap_or_else(|| "-".to_owned());
                        human.push_str(&format!(
                            "\n  {} [{}]  source={} ({})  workbench={}  marker={}  cell={}  cells={}  confidence={}",
                            settlement.display_name,
                            settlement.key,
                            settlement.source_plugin,
                            plugin_origin_label(settlement.source_origin),
                            workbench,
                            marker,
                            cell,
                            settlement.cells.len().max(1),
                            confidence_label(settlement.confidence)
                        ));
                    }
                    if report.settlements.is_empty() {
                        human.push_str("\n  (no settlements found)");
                    }
                    for warning in &report.warnings {
                        human.push_str(&format!("\nwarning: {warning}"));
                    }
                    for note in &report.notes {
                        human.push_str(&format!("\nnote: {note}"));
                    }
                    let mut output = json_output(&report)?;
                    output.human = human;
                    Ok(output)
                }
                SettlementsCommand::Audit {
                    profile,
                    game_path,
                    prefix_path,
                    limit,
                } => {
                    let report = settlements::audit(
                        &store,
                        profile,
                        game_path.as_deref(),
                        prefix_path.as_deref(),
                    )?;
                    let high = report
                        .cells
                        .iter()
                        .filter(|cell| cell.risk == settlements::RiskLevel::High)
                        .count();
                    let medium = report
                        .cells
                        .iter()
                        .filter(|cell| cell.risk == settlements::RiskLevel::Medium)
                        .count();
                    let low = report
                        .cells
                        .iter()
                        .filter(|cell| cell.risk == settlements::RiskLevel::Low)
                        .count();
                    let affected_settlements = report
                        .settlements
                        .iter()
                        .filter(|settlement| settlement.cell_affected)
                        .count();
                    let mut human = format!(
                        "settlements audit '{}' ({}): {} plugin(s) in load order, {} scanned; {} CELL(s) with removed precombine/previs fields ({} high, {} medium, {} low risk); {} settlement(s) ({} affected)",
                        report.profile,
                        report.game,
                        report.plugins_in_load_order,
                        report.plugins_scanned,
                        report.cells.len(),
                        high,
                        medium,
                        low,
                        report.settlements.len(),
                        affected_settlements
                    );
                    human.push_str(&format!(
                        "\n  data: {}  game root: {}  prefix: {}",
                        report.data_dir,
                        report.game_root,
                        report.prefix_dir.as_deref().unwrap_or("(not found)")
                    ));

                    human.push_str("\nglobal INI findings:");
                    for file in &report.global_precombine.files {
                        human.push_str(&format!(
                            "\n  {}: {}",
                            file.name,
                            if file.exists {
                                file.path.as_deref().unwrap_or("(exists)")
                            } else {
                                "(missing)"
                            }
                        ));
                        for setting in &file.relevant_settings {
                            human.push_str(&format!(
                                "\n    [{}] {}={}{}",
                                setting.section,
                                setting.key,
                                setting.value,
                                if setting.disables_precombines {
                                    " (disables precombines)"
                                } else {
                                    ""
                                }
                            ));
                        }
                        for warning in &file.warnings {
                            human.push_str(&format!("\n    warning: {warning}"));
                        }
                    }
                    if report.global_precombine.files.is_empty() {
                        human.push_str("\n  (no global INI locations checked)");
                    }
                    if report.global_precombine.disabled_settings.is_empty() {
                        human.push_str("\n  disabled precombine/previs settings: none");
                    } else {
                        human.push_str(&format!(
                            "\n  disabled precombine/previs settings ({}):",
                            report.global_precombine.disabled_settings.len()
                        ));
                        for setting in &report.global_precombine.disabled_settings {
                            human.push_str(&format!(
                                "\n    {} [{}] {}={}",
                                setting.file, setting.section, setting.key, setting.value
                            ));
                        }
                    }
                    human.push_str(&format!(
                        "\nmod INIs: {} scanned, {} finding(s)",
                        report.global_precombine.mod_inis_scanned,
                        report.global_precombine.mod_ini_findings.len()
                    ));
                    for finding in &report.global_precombine.mod_ini_findings {
                        human.push_str(&format!(
                            "\n  {} [{}] {}={} (disables precombines: {})",
                            finding.path,
                            finding.section,
                            finding.key,
                            finding.value,
                            finding.disables_precombines
                        ));
                    }

                    if report.plugin_cell_audits.is_empty() {
                        human.push_str("\nplugins with CELL overrides/removals: none");
                    } else {
                        human.push_str("\nplugins with CELL overrides/removals:");
                        for plugin in &report.plugin_cell_audits {
                            human.push_str(&format!(
                                "\n  {} (order {}): {} cell record(s), {} override(s); removed VISI={} RVIS={} PCMB={} XPRI={} XCRI={}{}",
                                plugin.plugin,
                                plugin.order,
                                plugin.cell_records,
                                plugin.cell_overrides,
                                plugin.removed_fields.visi,
                                plugin.removed_fields.rvis,
                                plugin.removed_fields.pcmb,
                                plugin.removed_fields.xpri,
                                plugin.removed_fields.xcri,
                                if plugin.removes_precombine_fields {
                                    " [removes precombine fields]"
                                } else {
                                    ""
                                }
                            ));
                        }
                    }

                    let limit_value = *limit;
                    let shown = if limit_value == 0 {
                        report.cells.len()
                    } else {
                        limit_value.min(report.cells.len())
                    };
                    human.push_str(&format!(
                        "\nrisk cells ({} total, showing {}):",
                        report.cells.len(),
                        shown
                    ));
                    for cell in report.cells.iter().take(shown) {
                        let name = cell
                            .full_name
                            .as_deref()
                            .or(cell.editor_id.as_deref())
                            .map(|value| format!(" ({value})"))
                            .unwrap_or_default();
                        human.push_str(&format!(
                            "\n  {} {} [risk={} score={}] winning={} override(s)={} missing=[{}] removed=[{}]{}",
                            cell.cell_key,
                            if cell.interior { "interior" } else { "exterior" },
                            risk_label(cell.risk),
                            cell.risk_score,
                            cell.winning_plugin,
                            cell.override_count,
                            cell.winning_fields_missing.join(","),
                            cell.removed_fields.join(","),
                            name
                        ));
                        if !cell.risk_reasons.is_empty() {
                            human.push_str(&format!(
                                "\n    reasons: {}",
                                cell.risk_reasons.join("; ")
                            ));
                        }
                    }
                    if shown < report.cells.len() {
                        human.push_str(&format!(
                            "\n  ... {} more cell(s); use --limit N (0 = all)",
                            report.cells.len() - shown
                        ));
                    }

                    human.push_str(&format!(
                        "\nsettlement status ({}):",
                        report.settlements.len()
                    ));
                    for settlement in &report.settlements {
                        let status = if settlement.cell_affected {
                            "affected"
                        } else if settlement.cell_key.is_none() {
                            "no cell"
                        } else {
                            "ok"
                        };
                        human.push_str(&format!(
                            "\n  {} [{}] cell={} cells={} audited={} affected={} status={} winning_cell={} precombines={} previs={} risk={} removed=[{}]",
                            settlement.display_name,
                            settlement.key,
                            settlement.cell_key.as_deref().unwrap_or("-"),
                            settlement.cell_count,
                            settlement.audited_cell_count,
                            settlement.affected_cell_count,
                            status,
                            settlement.winning_cell_plugin.as_deref().unwrap_or("-"),
                            settlement
                                .winning_cell_has_precombines
                                .map(|value| value.to_string())
                                .unwrap_or_else(|| "-".to_owned()),
                            settlement
                                .winning_cell_has_previs
                                .map(|value| value.to_string())
                                .unwrap_or_else(|| "-".to_owned()),
                            settlement
                                .cell_risk
                                .map(risk_label)
                                .unwrap_or("-"),
                            settlement.cell_removed_fields.join(",")
                        ));
                    }
                    for warning in &report.warnings {
                        human.push_str(&format!("\nwarning: {warning}"));
                    }
                    for note in &report.notes {
                        human.push_str(&format!("\nnote: {note}"));
                    }
                    let mut output = json_output(&report)?;
                    output.human = human;
                    Ok(output)
                }
                SettlementsCommand::Discover {
                    profile,
                    settlement: selector,
                    fast_travel,
                    dry_run,
                    game_path,
                    prefix_path,
                } => {
                    let report = settlements::list_settlements(
                        &store,
                        profile,
                        game_path.as_deref(),
                        prefix_path.as_deref(),
                    )?;
                    let settlement = resolve_settlement(&report, selector)?;
                    let install = games::detect_fo4(game_path.as_deref())?
                        .ok_or_else(|| CoreError::NotFound("Fallout 4 install not found".to_owned()))?;
                    let data_dir = PathBuf::from(&install.data_dir);
                    let game_root = fo4_game_root_from_data(&data_dir);
                    let (path, content) = if *dry_run {
                        let temp_dir = cli_temp_dir("settlements-discover");
                        std::fs::create_dir_all(&temp_dir).map_err(CoreError::from)?;
                        let computed: Result<(PathBuf, String), CoreError> = (|| {
                            let written =
                                settlements::write_discover_bat(&temp_dir, settlement, *fast_travel)?;
                            let content = std::fs::read_to_string(&written)?;
                            let file_name = written
                                .file_name()
                                .map(PathBuf::from)
                                .unwrap_or_default();
                            Ok((game_root.join(file_name), content))
                        })();
                        let _ = std::fs::remove_dir_all(&temp_dir);
                        computed?
                    } else {
                        let written =
                            settlements::write_discover_bat(&data_dir, settlement, *fast_travel)?;
                        let content = std::fs::read_to_string(&written).unwrap_or_default();
                        (written, content)
                    };
                    let human = if *dry_run {
                        format!(
                            "settlement: {}\nwould write {} (dry-run)\n{}",
                            settlement_label(settlement),
                            path.display(),
                            content.trim_end()
                        )
                    } else {
                        format!(
                            "settlement: {}\nwrote {}\n{}",
                            settlement_label(settlement),
                            path.display(),
                            content.trim_end()
                        )
                    };
                    let data = serde_json::json!({
                        "profile": report.profile,
                        "settlement": settlement,
                        "fast_travel": fast_travel,
                        "dry_run": dry_run,
                        "path": path.display().to_string(),
                        "content": content,
                        "written": !*dry_run,
                    });
                    let mut output = json_output(&data)?;
                    output.human = human;
                    Ok(output)
                }
                SettlementsCommand::Helper { command } => match command {
                    SettlementsHelperCommand::Status { profile } => {
                        let status = settlement_helper::status(&store, profile)?;
                        let mut human = format!(
                            "settlement helper for profile '{}': installed={} enabled={} marker(s)={} MCM detected={} MCM enabled={}",
                            status.profile,
                            status.installed,
                            status.enabled_in_profile,
                            status.marker_count
                                .map(|value| value.to_string())
                                .unwrap_or_else(|| "-".to_owned()),
                            status.mcm_detected,
                            status.mcm_enabled
                        );
                        if let Some(id) = &status.mod_id {
                            human.push_str(&format!("\n  mod: {} ({})", id, status.mod_name.as_deref().unwrap_or(settlement_helper::HELPER_MOD_NAME)));
                        }
                        if let Some(path) = &status.config_path {
                            human.push_str(&format!("\n  config: {path}"));
                        }
                        for warning in &status.warnings {
                            human.push_str(&format!("\nwarning: {warning}"));
                        }
                        let mut output = json_output(&status)?;
                        output.human = human;
                        Ok(output)
                    }
                    SettlementsHelperCommand::Install {
                        profile,
                        game_path,
                        prefix_path,
                        dry_run,
                        no_enable,
                    } => {
                        let report = settlement_helper::install(
                            &store,
                            profile,
                            !*no_enable,
                            *dry_run,
                            game_path.as_deref(),
                            prefix_path.as_deref(),
                        )?;
                        let mut human = if *dry_run {
                            format!(
                                "(dry-run) optional helper mod '{}' for profile '{}': {} settlement(s), {} marker(s), {} page(s), config {} bytes; would {}",
                                report.mod_name,
                                report.profile,
                                report.settlement_count,
                                report.marker_count,
                                report.pages,
                                report.config_bytes,
                                if !*no_enable { "install and enable last" } else { "install only" }
                            )
                        } else {
                            format!(
                                "{} helper mod '{}' in profile '{}': mod_id={} {}{} | {} settlement(s), {} marker(s), {} page(s), config {} bytes{}",
                                if report.updated_existing { "updated" } else { "installed" },
                                report.mod_name,
                                report.profile,
                                report.mod_id.as_deref().unwrap_or("-"),
                                if report.updated_existing { "(existing)" } else { "(new)" },
                                if report.enabled { ", enabled last" } else { ", not enabled" },
                                report.settlement_count,
                                report.marker_count,
                                report.pages,
                                report.config_bytes,
                                if report.deploy_required { " | run Deploy + Sync Plugins before launching the game" } else { "" }
                            )
                        };
                        if !report.skipped_without_marker.is_empty() {
                            human.push_str(&format!(
                                "\n  skipped {} settlement(s) without a map marker",
                                report.skipped_without_marker.len()
                            ));
                        }
                        if !report.skipped_disabled_workbenches.is_empty() {
                            human.push_str(&format!(
                                "\n  skipped {} initially disabled/template workbench settlement(s)",
                                report.skipped_disabled_workbenches.len()
                            ));
                        }
                        for warning in &report.warnings {
                            human.push_str(&format!("\nwarning: {warning}"));
                        }
                        let mut output = json_output(&report)?;
                        output.human = human;
                        Ok(output)
                    }
                    SettlementsHelperCommand::Disable { profile } => {
                        let status = settlement_helper::disable(&store, profile)?;
                        let mut human = format!(
                            "helper mod in profile '{}': disabled={} (run Deploy afterwards to remove its files)",
                            status.profile,
                            !status.enabled_in_profile
                        );
                        if let Some(id) = &status.mod_id {
                            human.push_str(&format!("\n  mod: {id} ({})", status.mod_name.as_deref().unwrap_or(settlement_helper::HELPER_MOD_NAME)));
                        }
                        for warning in &status.warnings {
                            human.push_str(&format!("\nwarning: {warning}"));
                        }
                        let mut output = json_output(&status)?;
                        output.human = human;
                        Ok(output)
                    }
                },
                SettlementsCommand::Patch {
                    profile,
                    settlements: selectors,
                    delete_fields,
                    mode,
                    no_restore_others,
                    name,
                    plugin_name,
                    dry_run,
                    enable,
                    out: out_arg,
                    game_path,
                    prefix_path,
                } => {
                    if *enable && out_arg.is_some() {
                        return Err(CoreError::Invalid(
                            "--enable only applies when packaging a store mod; omit --out".to_owned(),
                        )
                        .into());
                    }
                    let fields: Vec<String> = if !delete_fields.is_empty() {
                        delete_fields
                            .iter()
                            .map(|field| field.trim().to_ascii_uppercase())
                            .filter(|field| !field.is_empty())
                            .collect()
                    } else {
                        match mode.as_deref().unwrap_or("all") {
                            "all" => ["VISI", "RVIS", "PCMB", "XPRI", "XCRI"]
                                .into_iter()
                                .map(str::to_owned)
                                .collect(),
                            "previs" => ["VISI", "RVIS"]
                                .into_iter()
                                .map(str::to_owned)
                                .collect(),
                            other => {
                                return Err(CoreError::Invalid(format!(
                                    "unknown --mode '{other}' (expected all or previs)"
                                ))
                                .into());
                            }
                        }
                    };
                    let restore_fields: Vec<String> = if *no_restore_others {
                        Vec::new()
                    } else {
                        fields.clone()
                    };
                    if fields.is_empty() {
                        return Err(CoreError::Invalid(
                            "--delete-fields requires at least one 4-character signature".to_owned(),
                        )
                        .into());
                    }
                    for field in &fields {
                        if field.len() != 4
                            || !field
                                .bytes()
                                .all(|byte| (0x20..=0x7E).contains(&byte))
                        {
                            return Err(CoreError::Invalid(format!(
                                "delete field signature '{field}' must be exactly 4 printable ASCII characters"
                            ))
                            .into());
                        }
                    }
                    let plugin_file = validate_patch_plugin_name(
                        plugin_name
                            .as_deref()
                            .unwrap_or("ModSmith_SettlementCellPatch.esp"),
                    )?;
                    let mod_name = name
                        .as_deref()
                        .map(str::trim)
                        .filter(|value| !value.is_empty())
                        .unwrap_or("Settlement Cell Patch")
                        .to_owned();

                    let list = settlements::list_settlements(
                        &store,
                        profile,
                        game_path.as_deref(),
                        prefix_path.as_deref(),
                    )?;
                    let mut selected: Vec<&settlements::SettlementInfo> = Vec::new();
                    let mut seen_settlements: std::collections::HashSet<String> =
                        std::collections::HashSet::new();
                    for selector in selectors {
                        let settlement = resolve_settlement(&list, selector)?;
                        if seen_settlements.insert(settlement.key.to_ascii_lowercase()) {
                            selected.push(settlement);
                        }
                    }
                    let mut cells: Vec<String> = Vec::new();
                    let mut seen_cells: std::collections::HashSet<String> =
                        std::collections::HashSet::new();
                    for settlement in &selected {
                        let mut collected = false;
                        for cell in settlement.cell.iter().chain(settlement.cells.iter()) {
                            if seen_cells.insert(cell.cell_key.to_ascii_lowercase()) {
                                cells.push(cell.cell_key.clone());
                            }
                            collected = true;
                        }
                        if !collected {
                            return Err(CoreError::Invalid(format!(
                                "settlement {} has no CELL record; cannot build a cell override patch",
                                settlement_label(settlement)
                            ))
                            .into());
                        }
                    }
                    if cells.is_empty() {
                        return Err(CoreError::Invalid(
                            "no cells collected from the selected settlements".to_owned(),
                        )
                        .into());
                    }
                    let mut cells_to_restore: Vec<String> = Vec::new();
                    if !*no_restore_others {
                        let audit = settlements::audit(
                            &store,
                            profile,
                            game_path.as_deref(),
                            prefix_path.as_deref(),
                        )?;
                        let strip_keys: std::collections::HashSet<String> = cells
                            .iter()
                            .map(|cell| cell.to_ascii_lowercase())
                            .collect();
                        let mut seen_restore: std::collections::HashSet<String> =
                            std::collections::HashSet::new();
                        for cell in &audit.cells {
                            let key_lower = cell.cell_key.to_ascii_lowercase();
                            if strip_keys.contains(&key_lower) {
                                continue;
                            }
                            let misses_restore_field = cell.winning_fields_missing.iter().any(
                                |missing| {
                                    restore_fields.iter().any(|field| {
                                        field.eq_ignore_ascii_case(missing.trim())
                                    })
                                },
                            );
                            if misses_restore_field && seen_restore.insert(key_lower) {
                                cells_to_restore
                                    .push(cell.cell_key.trim().to_ascii_uppercase());
                            }
                        }
                    }

                    let temp_dir = cli_temp_dir("settlements-patch");
                    let result = (|| -> Result<(serde_json::Value, String), AppError> {
                        std::fs::create_dir_all(&temp_dir).map_err(CoreError::from)?;
                        let write_path = if let Some(out_path) = out_arg {
                            if !*dry_run
                                && let Some(parent) = out_path.parent()
                                && !parent.as_os_str().is_empty()
                            {
                                std::fs::create_dir_all(parent).map_err(CoreError::from)?;
                            }
                            out_path.clone()
                        } else {
                            temp_dir.join(&plugin_file)
                        };
                        let actual_write_path = if *dry_run {
                            temp_dir.join(&plugin_file)
                        } else {
                            write_path.clone()
                        };
                        let mut report = settlement_patch::write_cell_field_restore_patch_plugin(
                            profile,
                            &store,
                            &cells,
                            &cells_to_restore,
                            &fields,
                            &restore_fields,
                            &actual_write_path,
                            Some("ModSmith"),
                            game_path.as_deref(),
                        )
                        .map_err(studio_error_to_core)?;
                        let mut installed = serde_json::Value::Null;
                        let mut mod_id: Option<String> = None;
                        let mut wrote_out: Option<String> = None;
                        let mut enabled = false;
                        if *dry_run {
                            if let Some(out_path) = out_arg {
                                report.path = out_path.display().to_string();
                            } else {
                                report.path = format!("Data/{plugin_file}");
                            }
                        } else if let Some(out_path) = out_arg {
                            wrote_out = Some(out_path.display().to_string());
                        } else {
                            report.path = format!("Data/{plugin_file}");
                            let zip_path = temp_dir.join("settlements-patch.zip");
                            let file = std::fs::File::create(&zip_path).map_err(CoreError::from)?;
                            let mut writer = zip::ZipWriter::new(file);
                            let options = zip::write::SimpleFileOptions::default()
                                .compression_method(zip::CompressionMethod::Deflated);
                            writer
                                .start_file(format!("Data/{plugin_file}"), options)
                                .map_err(|error| {
                                    CoreError::Other(format!("zip error: {error}"))
                                })?;
                            let mut source = std::fs::File::open(&actual_write_path)
                                .map_err(CoreError::from)?;
                            std::io::copy(&mut source, &mut writer).map_err(CoreError::from)?;
                            writer.finish().map_err(|error| {
                                CoreError::Other(format!("zip finish error: {error}"))
                            })?;
                            let outcome = store.add_archive(&zip_path, Some(&mod_name))?;
                            let record = store.set_category(&outcome.record.id, Some("PATCHES"))?;
                            if *enable {
                                store.enable_mod_last(profile, &record.id)?;
                                enabled = true;
                            }
                            mod_id = Some(record.id.clone());
                            installed = serde_json::json!({
                                "mod_id": record.id,
                                "mod_name": record.name,
                                "category": record.category,
                                "plugin": format!("Data/{plugin_file}"),
                                "enabled_last_in": if enabled { Some(profile.clone()) } else { None },
                            });
                        }
                        let restore_summary = if *no_restore_others {
                            "restore others disabled (--no-restore-others)".to_owned()
                        } else {
                            format!(
                                "restore {} cell(s) with [{}]",
                                cells_to_restore.len(),
                                restore_fields.join(", ")
                            )
                        };
                        let mut human = format!(
                            "{}settlement patch for profile '{}': {} settlement(s), strip {} cell(s) with [{}], {}",
                            if *dry_run { "(dry-run) " } else { "" },
                            profile,
                            selected.len(),
                            cells.len(),
                            fields.join(", "),
                            restore_summary
                        );
                        for settlement in &selected {
                            human.push_str(&format!(
                                "\n  settlement: {}",
                                settlement_label(settlement)
                            ));
                        }
                        human.push_str(&format!("\n  strip cells: {}", cells.join(", ")));
                        if !cells_to_restore.is_empty() {
                            human.push_str(&format!(
                                "\n  restore cells ({}): {}",
                                cells_to_restore.len(),
                                cells_to_restore.join(", ")
                            ));
                        }
                        human.push_str(&format!(
                            "\n  plugin: {} ({} bytes, {} master(s): {})",
                            report.path,
                            report.bytes,
                            report.masters.len(),
                            report.masters.join(", ")
                        ));
                        human.push_str(&format!(
                            "\n  totals: {} cell(s), {} field(s) deleted, {} field(s) restored",
                            report.total_cells,
                            report.total_fields_deleted,
                            report.total_fields_restored
                        ));
                        for cell in &report.cells {
                            if cell.action == "restore" {
                                human.push_str(&format!(
                                    "\n  cell {} from {} [restore]: restored [{}]{}",
                                    cell.key,
                                    cell.source_plugin,
                                    cell.restored_fields.join(", "),
                                    if cell.unavailable_fields.is_empty() {
                                        String::new()
                                    } else {
                                        format!(
                                            "; unavailable [{}]",
                                            cell.unavailable_fields.join(", ")
                                        )
                                    }
                                ));
                            } else {
                                human.push_str(&format!(
                                    "\n  cell {} from {} [strip]: deleted [{}]{}",
                                    cell.key,
                                    cell.source_plugin,
                                    cell.deleted_fields.join(", "),
                                    if cell.absent_fields.is_empty() {
                                        String::new()
                                    } else {
                                        format!("; absent [{}]", cell.absent_fields.join(", "))
                                    }
                                ));
                            }
                        }
                        for warning in &report.warnings {
                            human.push_str(&format!("\nwarning: {warning}"));
                        }
                        if let Some(out_path) = &wrote_out {
                            human.push_str(&format!("\nwrote {out_path}"));
                        } else if *dry_run {
                            human.push_str("\nno files written (dry-run)");
                        }
                        if let Some(id) = &mod_id {
                            human.push_str(&format!(
                                "\ninstalled store mod {} ({}) in PATCHES{}",
                                id,
                                mod_name,
                                if enabled {
                                    format!(", enabled last in profile '{}'", profile)
                                } else {
                                    "; not enabled (pass --enable)".to_owned()
                                }
                            ));
                            human.push_str("\nrun `modsmith deploy --profile <profile>` and `modsmith plugins sync --profile <profile>` (or `modsmith play`) to apply the patch");
                        } else if *dry_run && out_arg.is_none() {
                            human.push_str(&format!(
                                "\nwould package Data/{} as store mod '{}' in PATCHES{}",
                                plugin_file,
                                mod_name,
                                if *enable { ", enabled last" } else { "" }
                            ));
                        }
                        let data = serde_json::json!({
                            "profile": profile,
                            "dry_run": dry_run,
                            "settlements": &selected,
                            "cells": &cells,
                            "restore_cells": &cells_to_restore,
                            "delete_fields": &fields,
                            "restore_fields": &restore_fields,
                            "restore_others": !*no_restore_others,
                            "report": &report,
                            "out": wrote_out,
                            "installed": installed,
                            "mod_id": mod_id,
                            "would_install": if *dry_run && out_arg.is_none() {
                                serde_json::json!({
                                    "mod_name": mod_name,
                                    "category": "PATCHES",
                                    "plugin": format!("Data/{plugin_file}"),
                                    "enable": enable,
                                })
                            } else {
                                serde_json::Value::Null
                            },
                        });
                        Ok((data, human))
                    })();
                    let _ = std::fs::remove_dir_all(&temp_dir);
                    let (data, human) = result?;
                    let mut output = json_output(&data)?;
                    output.human = human;
                    Ok(output)
                }
            }
        }
        Command::Precombines { command } => {
            let store = Store::open_default()?;
            match command {
            PrecombinesCommand::Status {
                profile,
                game_path,
                prefix_path,
            } => {
                let report = precombines::status_report(
                    &store,
                    profile,
                    game_path.as_deref(),
                    prefix_path.as_deref(),
                )?;
                let mut human = String::new();
                human.push_str(&format!(
                    "profile '{}' ({}) - Precombines Baker {}{}",
                    report.profile,
                    report.game,
                    report
                        .paths
                        .version
                        .as_deref()
                        .map(|version| format!("v{version}"))
                        .unwrap_or_else(|| "(not installed)".to_owned()),
                    if report.paths.installed {
                        if report.paths.complete {
                            " [installed]"
                        } else {
                            " [incomplete]"
                        }
                    } else {
                        " [not found]"
                    }
                ));
                human.push_str(&format!("\n  data dir: {}", report.paths.data_dir));
                human.push_str(&format!(
                    "\n  DLL: {}",
                    report.paths.dll.as_deref().unwrap_or("(missing)")
                ));
                human.push_str(&format!(
                    "\n  Offline Baker: {}",
                    report.paths.offline_exe.as_deref().unwrap_or("(missing)")
                ));
                human.push_str(&format!(
                    "\n  INI: {}",
                    report.paths.ini.as_deref().unwrap_or("(missing)")
                ));
                human.push_str(&format!(
                    "\n  F4SE loader: {}",
                    report.paths.f4se_loader.as_deref().unwrap_or("(missing)")
                ));
                human.push_str(&format!(
                    "\n  cache: {} ({})",
                    report.paths.cache_dir,
                    if report.paths.cache_exists {
                        "exists"
                    } else {
                        "not found"
                    }
                ));
                human.push_str(&format!(
                    "\n  deployment: {}",
                    if report.deployment_current {
                        "current"
                    } else {
                        "not current (deploy before Offline Baker)"
                    }
                ));
                human.push_str("\nsettings (effective):");
                for spec in precombines::SETTING_SPECS {
                    let value = report
                        .settings
                        .value_for(spec.name)
                        .unwrap_or_default();
                    human.push_str(&format!(
                        "\n  [{}.{}] {}={}  ({})",
                        spec.section, spec.key, spec.key, value, spec.label
                    ));
                }
                if !report.warnings.is_empty() {
                    human.push_str("\nwarnings:");
                    for warning in &report.warnings {
                        human.push_str(&format!("\n  warning: {warning}"));
                    }
                }
                if !report.notes.is_empty() {
                    human.push_str("\nnotes:");
                    for note in &report.notes {
                        human.push_str(&format!("\n  - {note}"));
                    }
                }
                let mut out = json_output(&report)?;
                out.human = human;
                Ok(out)
            }
            PrecombinesCommand::Config {
                profile,
                game_path,
                prefix_path,
                command,
            } => match command {
                PrecombinesConfigCommand::Show => {
                    let report = precombines::status_report(
                        &store,
                        profile,
                        game_path.as_deref(),
                        prefix_path.as_deref(),
                    )?;
                    let mut human = format!(
                        "Precombines Baker effective settings for '{}' ({}):",
                        report.profile,
                        report.paths.ini.as_deref().unwrap_or("INI missing")
                    );
                    for spec in precombines::SETTING_SPECS {
                        let value = report
                            .settings
                            .value_for(spec.name)
                            .unwrap_or_default();
                        human.push_str(&format!(
                            "\n  [{}.{}] {}={}  ({})",
                            spec.section, spec.key, spec.key, value, spec.label
                        ));
                    }
                    if !report.mcm_overrides_ini.is_empty() {
                        human.push_str(&format!(
                            "\nMCM overrides: {}",
                            report.mcm_overrides_ini.join(", ")
                        ));
                    }
                    let mut out = json_output(&serde_json::json!({
                        "profile": report.profile,
                        "ini": report.paths.ini,
                        "mcm_settings": report.paths.mcm_settings,
                        "settings": report.settings,
                        "mcm_overrides_ini": report.mcm_overrides_ini,
                    }))?;
                    out.human = human;
                    Ok(out)
                }
                PrecombinesConfigCommand::Set {
                    setting,
                    value,
                    dry_run,
                    yes,
                } => {
                    let report = precombines::set_setting(
                        &store,
                        profile,
                        setting,
                        value,
                        game_path.as_deref(),
                        prefix_path.as_deref(),
                        *dry_run,
                        *yes,
                    )?;
                    let mut human = format!(
                        "{} [{}.{}] {}: {} -> {} ({})",
                        if *dry_run {
                            "would set"
                        } else if report.changed {
                            "set"
                        } else {
                            "unchanged"
                        },
                        report.section,
                        report.key,
                        report.key,
                        report.previous.as_deref().unwrap_or("(missing)"),
                        report.value,
                        report.plugin_ini
                    );
                    if let Some(mcm) = &report.mcm_settings {
                        human.push_str(&format!("; MCM override also updated: {mcm}"));
                    }
                    if let Some(backup) = &report.backup {
                        human.push_str(&format!("; backup: {backup}"));
                    }
                    if *dry_run {
                        human.push_str("\nrun again with --yes to write");
                    }
                    let mut out = json_output(&report)?;
                    out.human = human;
                    Ok(out)
                }
            },
            PrecombinesCommand::Offline {
                profile,
                game_path,
                prefix_path,
                dry_run,
                yes,
                wait,
                args,
            } => {
                let report = precombines::run_offline_baker(
                    &store,
                    profile,
                    precombines::OfflineBakerOptions {
                        game_path: game_path.clone(),
                        prefix_path: prefix_path.clone(),
                        proton_script: None,
                        dry_run: *dry_run,
                        yes: *yes,
                        wait: *wait,
                        args: args.to_vec(),
                    },
                )?;
                let mut human = format!(
                    "Precombines Baker Offline Baker for '{}' ({})",
                    report.profile, report.exe
                );
                human.push_str(&format!("\n  command: {}", report.display));
                human.push_str(&format!(
                    "\n  deployment: {}",
                    if report.deployment_current {
                        "current"
                    } else {
                        "not current"
                    }
                ));
                if report.dry_run {
                    human.push_str("\n  dry run; pass --yes to start");
                } else if report.launched {
                    if report.detached {
                        human.push_str("\n  started in the background");
                    } else {
                        human.push_str(&format!(
                            "\n  finished with exit code {}",
                            report
                                .exit_code
                                .map(|code| code.to_string())
                                .unwrap_or_else(|| "(none)".to_owned())
                        ));
                    }
                    if !report.output.trim().is_empty() {
                        human.push_str(&format!("\n  output:\n{}", report.output));
                    }
                }
                for warning in &report.warnings {
                    human.push_str(&format!("\nwarning: {warning}"));
                }
                let mut out = json_output(&report)?;
                out.human = human;
                Ok(out)
            }
            PrecombinesCommand::Probe {
                profile,
                cells,
                game_path,
                prefix_path,
            } => {
                let report = precombines::probe_precombine_cells(
                    &store,
                    profile,
                    cells,
                    game_path.as_deref(),
                    prefix_path.as_deref(),
                )?;
                let mut human = format!(
                    "precombines probe '{}': {} cell(s), {} base archive(s) scanned",
                    report.profile,
                    report.cells.len(),
                    report.archives_scanned
                );
                for cell in &report.cells {
                    let name = cell
                        .full_name
                        .as_deref()
                        .or(cell.editor_id.as_deref())
                        .map(|name| format!(" ({name})"))
                        .unwrap_or_default();
                    let xcri_text = match cell
                        .winning_record
                        .as_ref()
                        .and_then(|record| record.xcri.as_ref())
                    {
                        Some(xcri) => format!(
                            "XCRI {} mesh(es) / {} reference pair(s)",
                            xcri.mesh_count, xcri.pair_count
                        ),
                        None => "no winning XCRI".to_owned(),
                    };
                    human.push_str(&format!(
                        "\n  {}{}: winner {} (order {}, ITM={}): {}; OC files {}/{} found",
                        cell.key,
                        name,
                        cell.winning_plugin,
                        cell.winning_order,
                        cell.winning_itm,
                        xcri_text,
                        cell.oc_found,
                        cell.oc_expected
                    ));
                    if let Some(base) = &cell.base_record {
                        let base_xcri = base
                            .xcri
                            .as_ref()
                            .map(|xcri| format!("{} mesh / {} pairs", xcri.mesh_count, xcri.pair_count))
                            .unwrap_or_else(|| "no XCRI".to_owned());
                        human.push_str(&format!("\n    base Fallout4.esm: {base_xcri}"));
                    }
                    if let Some(physics) = &cell.physics {
                        human.push_str(&format!(
                            "\n    physics: {} ({})",
                            if physics.found { "found" } else { "missing" },
                            physics.source.as_deref().unwrap_or("-")
                        ));
                    }
                    if let Some(previs) = &cell.previs {
                        human.push_str(&format!(
                            "\n    previs: {} ({})",
                            previs.path,
                            if previs.found {
                                previs.source.as_deref().unwrap_or("found").to_owned()
                            } else {
                                "missing".to_owned()
                            }
                        ));
                    }
                    if !cell.oc_missing.is_empty() {
                        human.push_str(&format!(
                            "\n    missing OC ({}): {}",
                            cell.oc_missing.len(),
                            cell.oc_missing
                                .iter()
                                .take(3)
                                .cloned()
                                .collect::<Vec<_>>()
                                .join(", ")
                        ));
                    }
                    for warning in &cell.warnings {
                        human.push_str(&format!("\n    warning: {warning}"));
                    }
                }
                for warning in &report.warnings {
                    human.push_str(&format!("\nwarning: {warning}"));
                }
                let mut out = json_output(&report)?;
                out.human = human;
                Ok(out)
            }
            PrecombinesCommand::Plan {
                profile,
                cells,
                scrap_opt_in,
                game_path,
            } => {
                let report = precombines::plan_base_precombine_cells(
                    &store,
                    profile,
                    cells,
                    game_path.as_deref(),
                    scrap_opt_in,
                )?;
                let mut human = format!(
                    "precombines plan '{}': {} cell(s) from Fallout4.esm (read-only base planner)",
                    report.profile,
                    report.cells.len()
                );
                if !report.effective_scrap_categories.is_empty() {
                    human.push_str(&format!(
                        "\n  scrap opt-in categories: {}; protected: {}",
                        report.effective_scrap_categories.join(", "),
                        report.protected_scrap_categories.join(", ")
                    ));
                }
                for cell in &report.cells {
                    let name = cell
                        .full_name
                        .as_deref()
                        .or(cell.editor_id.as_deref())
                        .map(|name| format!(" ({name})"))
                        .unwrap_or_default();
                    human.push_str(&format!(
                        "\n  {}{} grid={}: {} refs, {} eligible; base XCRI {} mesh / {} pairs; eligible in base XCRI {}, extra {}, base pair not eligible {}; models missing {}",
                        cell.key,
                        name,
                        cell.grid
                            .map(|(x, y)| format!("({x},{y})"))
                            .unwrap_or_else(|| "(none)".to_owned()),
                        cell.refs_seen,
                        cell.eligible,
                        cell.base_xcri_meshes
                            .map(|value| value.to_string())
                            .unwrap_or_else(|| "-".to_owned()),
                        cell.base_xcri_pairs
                            .map(|value| value.to_string())
                            .unwrap_or_else(|| "-".to_owned()),
                        cell.eligible_in_base_xcri,
                        cell.eligible_not_in_base_xcri,
                        cell.base_xcri_not_eligible,
                        cell.model_missing
                    ));
                    if !cell.exclusion_counts.is_empty() {
                        let top: Vec<String> = cell
                            .exclusion_counts
                            .iter()
                            .take(6)
                            .map(|(reason, count)| format!("{reason}={count}"))
                            .collect();
                        human.push_str(&format!("\n    exclusions: {}", top.join(", ")));
                    }
                    if !cell.eligible_by_scrap_category.is_empty() {
                        let categories: Vec<String> = cell
                            .eligible_by_scrap_category
                            .iter()
                            .map(|(category, count)| format!("{category}={count}"))
                            .collect();
                        human.push_str(&format!(
                            "\n    eligible categories: {}; protected unknown={}",
                            categories.join(", "),
                            cell.protected_unknown_candidates
                        ));
                    }
                    if cell.leave_uncombined > 0 {
                        let selected: Vec<String> = cell
                            .leave_uncombined_by_scrap_category
                            .iter()
                            .map(|(category, count)| format!("{category}={count}"))
                            .collect();
                        human.push_str(&format!(
                            "\n    opt-in scrap candidates left uncombined: {} ({})",
                            cell.leave_uncombined,
                            selected.join(", ")
                        ));
                    }
                    if !cell.eligible_not_in_base_sample.is_empty() {
                        human.push_str(&format!(
                            "\n    extra eligible samples: {}",
                            cell.eligible_not_in_base_sample.join(", ")
                        ));
                    }
                }
                for warning in &report.warnings {
                    human.push_str(&format!("\nwarning: {warning}"));
                }
                let mut out = json_output(&report)?;
                out.human = human;
                Ok(out)
            }
            PrecombinesCommand::Build {
                profile,
                cells,
                name,
                dry_run,
                enable_in,
                game_path,
            } => {
                let report = precombine_build::build_inline_precombine_mod(
                    &store,
                    profile,
                    cells,
                    &[],
                    name,
                    *dry_run,
                    enable_in.as_deref(),
                    game_path.as_deref(),
                )
                .map_err(|error| CoreError::Other(error.to_string()))?;
                let mut human = format!(
                    "precombines build '{}': {} file(s), {} shape(s), {} skipped shape(s){}",
                    report.name,
                    report.files_written,
                    report.total_shapes,
                    report.total_skipped_shapes,
                    if report.dry_run { " (dry run)" } else { "" }
                );
                if let Some(id) = &report.mod_id {
                    human.push_str(&format!(" -> PATCHES mod {id}"));
                }
                if let Some(enabled) = &report.enabled_in {
                    human.push_str(&format!(" (enabled last in {enabled})"));
                }
                for cell in &report.cells {
                    human.push_str(&format!(
                        "\n  {} {}: {} hash file(s), {} extra eligible ref(s) left standalone, winner {}",
                        cell.key,
                        cell.editor_id.as_deref().unwrap_or(""),
                        cell.hashes.len(),
                        cell.skipped_extra_refs,
                        cell.active_winning_plugin.as_deref().unwrap_or("unknown")
                    ));
                    for warning in &cell.warnings {
                        human.push_str(&format!("\n    warning: {warning}"));
                    }
                }
                for warning in &report.warnings {
                    human.push_str(&format!("\nwarning: {warning}"));
                }
                let mut out = json_output(&report)?;
                out.human = human;
                Ok(out)
            }
            PrecombinesCommand::Audit {
                profile,
                game_path,
                prefix_path,
                limit,
            } => {
                let report = precombines::audit_profile(
                    &store,
                    profile,
                    game_path.as_deref(),
                    prefix_path.as_deref(),
                    *limit,
                )?;
                let mut human = format!(
                    "precombines audit '{}': {} affected cell(s): {} changed ref(s), {} added, {} deleted, {} cell record override(s) (scanned {} mod plugin(s), {} records)",
                    report.profile,
                    report.cells_affected,
                    report.changed_refs,
                    report.added_refs,
                    report.deleted_refs,
                    report.cell_record_overrides,
                    report.mod_plugins_scanned,
                    report.records_scanned
                );
                if !report.plugins.is_empty() {
                    human.push_str("\nplugins:");
                    for plugin in &report.plugins {
                        human.push_str(&format!(
                            "\n  {} (order {}): {} changed, {} added, {} deleted, {} cell overrides, {} cell(s)",
                            plugin.plugin,
                            plugin.order,
                            plugin.changed_refs,
                            plugin.added_refs,
                            plugin.deleted_refs,
                            plugin.cell_record_overrides,
                            plugin.cells_affected
                        ));
                    }
                }
                if !report.cells.is_empty() {
                    human.push_str(&format!(
                        "\ncells ({} shown{}):",
                        report.cells.len(),
                        if report.cells_truncated {
                            " of affected"
                        } else {
                            ""
                        }
                    ));
                    for cell in &report.cells {
                        let name = cell
                            .full_name
                            .as_deref()
                            .or(cell.editor_id.as_deref())
                            .map(|name| format!(" ({name})"))
                            .unwrap_or_default();
                        human.push_str(&format!(
                            "\n  {}{} [{}]{}: {} changed, {} added, {} deleted, {} cell override(s)",
                            cell.cell_key,
                            name,
                            if cell.interior { "interior" } else { "exterior" },
                            cell.worldspace_key
                                .as_deref()
                                .map(|world| format!(" world={world}"))
                                .unwrap_or_default(),
                            cell.changed_refs,
                            cell.added_refs,
                            cell.deleted_refs,
                            cell.cell_record_overrides
                        ));
                        if !cell.plugins.is_empty() {
                            human.push_str(&format!("\n    plugins: {}", cell.plugins.join(", ")));
                        }
                        for example in &cell.examples {
                            human.push_str(&format!(
                                "\n    {} {} ({}) by {}",
                                example.change, example.signature, example.form_key, example.plugin
                            ));
                        }
                    }
                }
                if !report.warnings.is_empty() {
                    human.push_str("\nwarnings:");
                    for warning in &report.warnings {
                        human.push_str(&format!("\n  warning: {warning}"));
                    }
                }
                let mut out = json_output(&report)?;
                out.human = human;
                Ok(out)
            }
            }
        }
        Command::Ini { command } => match command {
            IniCommand::Games => {
                let games = bethesda_ini::detect_games();
                let lines: Vec<String> = games
                    .iter()
                    .map(|location| {
                        let files = if location.files.is_empty() {
                            "(no INI files found)".to_owned()
                        } else {
                            location
                                .files
                                .iter()
                                .map(|file| format!("{} ({} B)", file.name, file.size))
                                .collect::<Vec<_>>()
                                .join(", ")
                        };
                        format!(
                            "{}  {}  [{}]  {}\n  files: {}",
                            location.game,
                            location.name,
                            location.source,
                            location
                                .ini_dir
                                .as_deref()
                                .unwrap_or("(folder not found; use `ini set-dir <game> <dir>`)"),
                            files
                        )
                    })
                    .collect();
                Ok(Output {
                    data: serde_json::json!({ "games": games }),
                    human: lines.join("\n"),
                })
            }
            IniCommand::Show {
                game,
                file,
                path,
                filter,
            } => {
                let (path, game_id) = resolve_ini_cli_target(game, file, path)?;
                let mut document = bethesda_ini::read_document(&path, game_id.as_deref())?;
                let terms: Vec<String> = filter
                    .as_deref()
                    .unwrap_or("")
                    .split_whitespace()
                    .map(str::to_ascii_lowercase)
                    .collect();
                let total_entries = document.entries.len();
                if !terms.is_empty() {
                    document.entries.retain(|entry| {
                        let haystack = format!(
                            "{} {} {}",
                            entry.section, entry.key, entry.value
                        )
                        .to_ascii_lowercase();
                        terms.iter().all(|term| haystack.contains(term))
                    });
                }
                let mut lines = Vec::new();
                lines.push(format!(
                    "{} ({}; {}; {}/{} entries{}){}",
                    document.path,
                    document.encoding,
                    document.line_ending,
                    document.entries.len(),
                    total_entries,
                    if terms.is_empty() {
                        String::new()
                    } else {
                        " shown".to_owned()
                    },
                    if document.warnings.is_empty() {
                        String::new()
                    } else {
                        format!("; {} warning(s)", document.warnings.len())
                    }
                ));
                let mut current_section = String::new();
                for entry in &document.entries {
                    if entry.section != current_section {
                        if !current_section.is_empty() {
                            lines.push(String::new());
                        }
                        lines.push(format!("[{}]", entry.section));
                        current_section = entry.section.clone();
                    }
                    lines.push(format!("{}={}", entry.key, entry.value));
                }
                for warning in &document.warnings {
                    lines.push(format!("warning: {warning}"));
                }
                Ok(Output {
                    data: serde_json::json!({
                        "document": document,
                        "filter": filter,
                        "total_entries": total_entries,
                    }),
                    human: lines.join("\n"),
                })
            }
            IniCommand::Set {
                game,
                file,
                path,
                section,
                key,
                value,
                dry_run,
                create,
            } => {
                let (path, _game_id) = resolve_ini_cli_target(game, file, path)?;
                let report = bethesda_ini::edit_value(
                    &path,
                    section,
                    key,
                    Some(value.as_str()),
                    *dry_run,
                    *create,
                )?;
                let human = format!(
                    "{} [{}] {} = {} ({} -> {}{}){}{}",
                    if report.dry_run {
                        "would "
                    } else {
                        ""
                    },
                    section,
                    key,
                    value,
                    report.old_value.as_deref().unwrap_or("(absent)"),
                    value,
                    if report.action == "add" { " [added]" } else { "" },
                    report
                        .backup_path
                        .as_ref()
                        .map(|backup| format!("; backup: {backup}"))
                        .unwrap_or_default(),
                    if report.changed { "" } else { " (unchanged)" }
                );
                Ok(Output {
                    data: serde_json::to_value(&report)
                        .map_err(|error| CoreError::Other(error.to_string()))?,
                    human,
                })
            }
            IniCommand::Remove {
                game,
                file,
                path,
                section,
                key,
                dry_run,
            } => {
                let (path, _game_id) = resolve_ini_cli_target(game, file, path)?;
                let report =
                    bethesda_ini::edit_value(&path, section, key, None, *dry_run, false)?;
                let human = if report.old_value.is_some() {
                    format!(
                        "{}remove [{}] {} (was '{}', {} line(s)){}{}",
                        if report.dry_run { "would " } else { "" },
                        section,
                        key,
                        report.old_value.as_deref().unwrap_or(""),
                        report.removed_lines,
                        report
                            .backup_path
                            .as_ref()
                            .map(|backup| format!("; backup: {backup}"))
                            .unwrap_or_default(),
                        if report.changed { "" } else { " (unchanged)" }
                    )
                } else {
                    format!("[{}] {} not present (unchanged)", section, key)
                };
                Ok(Output {
                    data: serde_json::to_value(&report)
                        .map_err(|error| CoreError::Other(error.to_string()))?,
                    human,
                })
            }
            IniCommand::Restore {
                game,
                file,
                path,
                dry_run,
            } => {
                let (path, _game_id) = resolve_ini_cli_target(game, file, path)?;
                let report = bethesda_ini::restore_backup(&path, *dry_run)?;
                let human = format!(
                    "{} INI {} from {}{}",
                    if report.dry_run { "would restore" } else { "restored" },
                    report.path,
                    report.backup_path.as_deref().unwrap_or("backup"),
                    if report.dry_run { " (dry-run)" } else { "" }
                );
                Ok(Output {
                    data: serde_json::to_value(&report)
                        .map_err(|error| CoreError::Other(error.to_string()))?,
                    human,
                })
            }
            IniCommand::Presets { game } => {
                let game_ids: Vec<String> = if let Some(game) = game.as_deref() {
                    let Some(canonical) = bethesda_ini::canonical_game_id(game) else {
                        return Err(CoreError::Invalid(format!(
                            "unknown Bethesda INI game '{game}'"
                        ))
                        .into());
                    };
                    vec![canonical.to_owned()]
                } else {
                    bethesda_ini::games().into_iter().map(|game| game.id).collect()
                };
                let mut presets = Vec::new();
                let mut lines = Vec::new();
                for game in game_ids {
                    for preset in bethesda_ini::presets_for_game(&game) {
                        lines.push(format!(
                            "{} / {}  {} - {}{}",
                            game,
                            preset.id,
                            preset.name,
                            preset.description,
                            if preset
                                .files
                                .iter()
                                .any(|file| file.create_missing)
                            {
                                " (may create its target INI)"
                            } else {
                                ""
                            }
                        ));
                        presets.push(preset);
                    }
                }
                if lines.is_empty() {
                    lines.push("no built-in presets for this game".to_owned());
                }
                Ok(Output {
                    data: serde_json::json!({ "presets": presets }),
                    human: lines.join("\n"),
                })
            }
            IniCommand::ApplyPreset {
                game,
                preset,
                dry_run,
            } => {
                let report = bethesda_ini::apply_preset(game, preset, *dry_run)?;
                let mut lines = vec![format!(
                    "{} preset '{}' ({}) for {}{}",
                    if report.dry_run { "preview" } else { "applied" },
                    report.preset,
                    report.preset_name,
                    report.game,
                    if report.changed { "" } else { " (no changes)" }
                )];
                for file in &report.files {
                    let status = if file.created {
                        if report.dry_run {
                            "would create"
                        } else {
                            "created"
                        }
                    } else if file.changed {
                        if report.dry_run {
                            "would edit"
                        } else {
                            "edited"
                        }
                    } else {
                        "unchanged"
                    };
                    lines.push(format!("  {status} {} ({})", file.file, file.path));
                    for edit in &file.edits {
                        lines.push(format!(
                            "    {}[{}] {}={} (was {}){}",
                            if report.dry_run { "would set " } else if edit.changed { "set " } else { "" },
                            edit.section,
                            edit.key,
                            edit.new_value,
                            edit.old_value.as_deref().unwrap_or("(absent)"),
                            if edit.changed { "" } else { " [unchanged]" }
                        ));
                    }
                    if let Some(backup) = &file.backup_path {
                        lines.push(format!("    backup: {backup}"));
                    }
                }
                for warning in &report.warnings {
                    lines.push(format!("  warning: {warning}"));
                }
                Ok(Output {
                    data: serde_json::to_value(&report)
                        .map_err(|error| CoreError::Other(error.to_string()))?,
                    human: lines.join("\n"),
                })
            }
            IniCommand::SetDir { game, dir, clear } => {
                let Some(canonical) = bethesda_ini::canonical_game_id(game) else {
                    return Err(CoreError::Invalid(format!(
                        "unknown Bethesda INI game '{game}'"
                    ))
                    .into());
                };
                if *clear {
                    if dir.is_some() {
                        return Err(CoreError::Invalid(
                            "--clear cannot be combined with a directory".to_owned(),
                        )
                        .into());
                    }
                    modsmith_core::config::set_game_ini_dir(canonical, None)?;
                } else {
                    let Some(dir) = dir else {
                        return Err(CoreError::Invalid(
                            "specify a directory, or --clear".to_owned(),
                        )
                        .into());
                    };
                    modsmith_core::config::set_game_ini_dir(canonical, Some(dir))?;
                }
                let location = bethesda_ini::locate_game(canonical)?;
                let human = match (&location.ini_dir, location.source.as_str()) {
                    (Some(dir), "config") => {
                        format!("INI folder for {canonical}: {dir} (manual)")
                    }
                    (Some(dir), source) => {
                        format!("INI folder for {canonical}: {dir} (source: {source})")
                    }
                    (None, _) => format!("cleared manual INI folder for {canonical}; not found automatically"),
                };
                Ok(Output {
                    data: serde_json::json!({ "location": location }),
                    human,
                })
            }
        },
        Command::Profiles { command } => {
            let store = Store::open_default()?;
            match command {
                ProfilesCommand::Create { name, game } => {
                    let profile = store.create_profile(name, game)?;
                    let human = format!("created profile '{}' for {}", profile.name, profile.game);
                    let mut out = json_output(&profile)?;
                    out.human = human;
                    Ok(out)
                }
                ProfilesCommand::List => {
                    let profiles = store.list_profiles()?;
                    let human = if profiles.is_empty() {
                        "no profiles".to_owned()
                    } else {
                        profiles
                            .iter()
                            .map(|p| format!("{}  {}  ({} mods)", p.name, p.game, p.mods.len()))
                            .collect::<Vec<_>>()
                            .join("\n")
                    };
                    Ok(Output {
                        data: serde_json::json!({ "profiles": profiles }),
                        human,
                    })
                }
                ProfilesCommand::Enable { profile, mod_id } => {
                    let updated = store.enable_mod(profile, mod_id)?;
                    json_output(&updated)
                }
                ProfilesCommand::Disable { profile, mod_id } => {
                    let updated = store.disable_mod(profile, mod_id)?;
                    let parked = deploy::deactivate_mod_dlls(&store, profile, mod_id)?;
                    let mut data = serde_json::to_value(&updated).map_err(CoreError::from)?;
                    data["parked_dlls"] = serde_json::to_value(&parked).map_err(CoreError::from)?;
                    let human = if parked.is_empty() {
                        format!("disabled mod {mod_id} in profile '{profile}'")
                    } else {
                        let mut text = format!(
                            "disabled mod {mod_id} in profile '{profile}'; parked {} DLL(s) as .off:",
                            parked.len()
                        );
                        for item in &parked {
                            text.push_str(&format!("\n  {} -> {}", item.target, item.parked_path));
                        }
                        text
                    };
                    Ok(Output { data, human })
                }
                ProfilesCommand::Order { profile } => {
                    let profile = store.load_profile(profile)?;
                    let mut records = std::collections::BTreeMap::new();
                    for mod_id in &profile.mods {
                        records.insert(mod_id.clone(), store.load_mod(mod_id)?);
                    }
                    let mod_order_edges =
                        modsmith_core::collections::load_mod_order_edges(&store, &profile.name)?;
                    let cp2077 = profile.game.eq_ignore_ascii_case("cp2077");
                    let ordered = modsmith_core::loadorder::sort_mod_ids_with_edges(
                        &profile.mods,
                        |id| {
                            if cp2077 {
                                None
                            } else {
                                records.get(id).and_then(|r| r.category.clone())
                            }
                        },
                        &mod_order_edges,
                    );
                    let entries: Vec<modsmith_core::loadorder::LoadOrderEntry> = ordered
                        .iter()
                        .enumerate()
                        .map(|(index, id)| {
                            let record = &records[id];
                            modsmith_core::loadorder::LoadOrderEntry {
                                position: index + 1,
                                mod_id: id.clone(),
                                name: record.name.clone(),
                                category: modsmith_core::loadorder::category_label_for_game(
                                    record.category.as_deref(),
                                    &profile.game,
                                )
                                .to_owned(),
                                rank: modsmith_core::loadorder::category_rank_for_game(
                                    record.category.as_deref(),
                                    &profile.game,
                                ),
                            }
                        })
                        .collect();
                    let human = entries
                        .iter()
                        .map(|e| {
                            format!(
                                "{:>3}  {:<21}  {}  {}",
                                e.position, e.category, e.mod_id, e.name
                            )
                        })
                        .collect::<Vec<_>>()
                        .join("\n");
                    Ok(Output {
                        data: serde_json::json!({
                            "profile": profile.name,
                            "game": profile.game,
                            "order": entries,
                        }),
                        human,
                    })
                }
                ProfilesCommand::Export { profile, out, yes } => {
                    let report =
                        modsmith_core::portability::export_profile(&store, profile, out, *yes)?;
                    let mut human = format!(
                        "exported profile '{}' ({}) to {}: {} mod(s), {} file(s), {:.1} MB{}",
                        report.profile,
                        report.game,
                        report.archive,
                        report.mods,
                        report.files,
                        report.bytes as f64 / (1024.0 * 1024.0),
                        if report.collection {
                            format!(
                                ", collection '{}' ({})",
                                report.collection_name.as_deref().unwrap_or("?"),
                                report.collection_slug.as_deref().unwrap_or("?")
                            )
                        } else {
                            String::new()
                        }
                    );
                    for warning in &report.warnings {
                        human.push_str(&format!("\n  warning: {warning}"));
                    }
                    let mut output = json_output(&report)?;
                    output.human = human;
                    Ok(output)
                }
                ProfilesCommand::Import {
                    archive,
                    name,
                    yes,
                    dry_run,
                    skip_ini_tweaks,
                    prefix_path,
                } => {
                    let report = modsmith_core::portability::import_profile(
                        &store,
                        archive,
                        &modsmith_core::portability::ImportProfileOptions {
                            name: name.as_deref(),
                            overwrite: *yes,
                            dry_run: *dry_run,
                            apply_ini_tweaks: !*skip_ini_tweaks,
                            prefix_path: prefix_path.as_deref(),
                        },
                    )?;
                    let verb = if report.dry_run {
                        if *yes {
                            "would import"
                        } else {
                            "would import (without --yes; conflicts will block)"
                        }
                    } else {
                        "imported"
                    };
                    let mut human = format!(
                        "{} profile '{}' ({}) from {}: {} mod(s) total ({} new, {} reused, {} overwritten), {} file(s), {:.1} MB{}",
                        verb,
                        report.profile,
                        report.game,
                        report.archive,
                        report.mods_total,
                        report.mods_imported,
                        report.mods_reused,
                        report.mods_overwritten,
                        report.files,
                        report.bytes as f64 / (1024.0 * 1024.0),
                        if report.profile_replaced {
                            " [profile replaced]"
                        } else {
                            ""
                        }
                    );
                    if report.collection_restored {
                        human.push_str(&format!(
                            "; collection '{}' ({}) restored",
                            report.collection_name.as_deref().unwrap_or("?"),
                            report.collection_slug.as_deref().unwrap_or("?")
                        ));
                    }
                    if !report.ini_tweaks_applied.is_empty() {
                        let targets: Vec<String> = report
                            .ini_tweaks_applied
                            .iter()
                            .map(|applied| {
                                format!("{} ({} key(s))", applied.target_file, applied.keys_set)
                            })
                            .collect();
                        human.push_str(&format!(
                            "; {} collection INI tweak file(s) applied: {}",
                            report.ini_tweaks_applied.len(),
                            targets.join(", ")
                        ));
                    }
                    for warning in &report.warnings {
                        human.push_str(&format!("\n  warning: {warning}"));
                    }
                    if !report.dry_run {
                        human.push_str(&format!(
                            "\nnext: modsmith deploy --profile {} (and plugins sync for Fallout 4)",
                            report.profile
                        ));
                    }
                    let mut output = json_output(&report)?;
                    output.human = human;
                    Ok(output)
                }
                ProfilesCommand::ImportMo2 {
                    instance,
                    mo2_profile,
                    name,
                    game,
                    enabled_only,
                    dry_run,
                    yes,
                    skip_ini_tweaks,
                    prefix_path,
                } => {
                    let report = modsmith_core::migration::import_mo2_profile(
                        &store,
                        instance,
                        &modsmith_core::migration::ManagerImportOptions {
                            game: game.as_deref(),
                            name: name.as_deref(),
                            source_profile: mo2_profile.as_deref(),
                            overwrite: *yes,
                            dry_run: *dry_run,
                            include_disabled: !*enabled_only,
                            apply_ini_tweaks: !*skip_ini_tweaks,
                            prefix_path: prefix_path.as_deref(),
                            staging: None,
                        },
                    )?;
                    let mut human = manager_import_human(&report);
                    if !report.dry_run {
                        human.push_str(&format!(
                            "\nnext: modsmith deploy --profile {} (and plugins sync for Fallout 4)",
                            report.profile
                        ));
                    }
                    let mut output = json_output(&report)?;
                    output.human = human;
                    Ok(output)
                }
                ProfilesCommand::ImportWabbajack {
                    wabbajack,
                    source_profile,
                    name,
                    game,
                    enabled_only,
                    dry_run,
                    yes,
                    settings_only,
                } => {
                    let report = modsmith_core::wabbajack::import_wabbajack_profile(
                        &store,
                        wabbajack,
                        &modsmith_core::wabbajack::WabbajackImportOptions {
                            name: name.as_deref(),
                            source_profile: source_profile.as_deref(),
                            game: game.as_deref(),
                            include_disabled: !*enabled_only,
                            dry_run: *dry_run,
                            overwrite: *yes,
                            settings_only: *settings_only,
                            progress: None,
                        },
                    )?;
                    let mut human = wabbajack_import_human(&report);
                    if !report.dry_run {
                        human.push_str(&format!(
                            "\nnext: modsmith deploy --profile {}",
                            report.target_profile
                        ));
                    }
                    let mut output = json_output(&report)?;
                    output.human = human;
                    Ok(output)
                }
                ProfilesCommand::ImportVortex {
                    state,
                    vortex_profile,
                    staging,
                    name,
                    game,
                    enabled_only,
                    dry_run,
                    yes,
                    skip_ini_tweaks,
                    prefix_path,
                } => {
                    let report = modsmith_core::migration::import_vortex_profile(
                        &store,
                        state,
                        &modsmith_core::migration::ManagerImportOptions {
                            game: game.as_deref(),
                            name: name.as_deref(),
                            source_profile: vortex_profile.as_deref(),
                            overwrite: *yes,
                            dry_run: *dry_run,
                            include_disabled: !*enabled_only,
                            apply_ini_tweaks: !*skip_ini_tweaks,
                            prefix_path: prefix_path.as_deref(),
                            staging: staging.as_deref(),
                        },
                    )?;
                    let mut human = manager_import_human(&report);
                    if !report.dry_run {
                        human.push_str(&format!(
                            "\nnext: modsmith deploy --profile {} (and plugins sync for Fallout 4)",
                            report.profile
                        ));
                    }
                    let mut output = json_output(&report)?;
                    output.human = human;
                    Ok(output)
                }
            }
        }
        Command::Deploy {
            profile,
            game_path,
            dry_run,
            force,
            yes,
        } => {
            let store = Store::open_default()?;
            let report = deploy::deploy(
                &store,
                profile,
                DeployOptions {
                    game_path: game_path.as_deref(),
                    dry_run: *dry_run,
                    force: *force,
                    yes: *yes,
                },
            )?;
            json_output(&report)
        }
        Command::Play {
            profile,
            game_path,
            prefix_path,
            dry_run,
        } => {
            let store = Store::open_default()?;
            let report = launch::play(
                &store,
                profile,
                launch::PlayOptions {
                    game_path: game_path.clone(),
                    prefix_path: prefix_path.clone(),
                    dry_run: *dry_run,
                },
            )?;
            let mut human = if report.deploy.up_to_date {
                format!(
                    "{} profile '{}' ({}): deployment up to date ({} file(s))",
                    if report.dry_run { "dry-run" } else { "launched" },
                    report.profile,
                    report.game,
                    report.deploy.unchanged,
                )
            } else {
                format!(
                    "{} profile '{}' ({}): {} hardlink(s), {} copy(ies), {} unchanged, {} removed",
                    if report.dry_run {
                        "dry-run"
                    } else {
                        "deployed and launched"
                    },
                    report.profile,
                    report.game,
                    report.deploy.linked,
                    report.deploy.copied,
                    report.deploy.unchanged,
                    report.deploy.removed,
                )
            };
            if let Some(sync) = &report.plugins_sync {
                human.push_str(&format!(
                    "\nplugins.txt {}: {} managed plugin(s), {} preserved line(s)",
                    if report.dry_run { "plan" } else { "written" },
                    sync.managed.len(),
                    sync.preserved.len(),
                ));
            }
            if let Some(redmod) = &report.deploy.redmod_deploy {
                if redmod.success && redmod.attempted {
                    human.push_str("\nREDmod deploy: done");
                } else if redmod.success {
                    for warning in &redmod.warnings {
                        human.push_str(&format!("\nREDmod: {warning}"));
                    }
                } else {
                    human.push_str(&format!(
                        "\nREDmod deploy FAILED: {}",
                        redmod.warnings.join("; ")
                    ));
                }
            }
            human.push_str(&format!(
                "\nlaunch: {} ({})",
                report.launch.display,
                if report.launched {
                    "started"
                } else if report.dry_run {
                    "not started (dry-run)"
                } else {
                    "not started"
                }
            ));
            for warning in &report.deploy.load_order_warnings {
                human.push_str(&format!("\nwarning: {warning}"));
            }
            let mut out = json_output(&report)?;
            out.human = human;
            Ok(out)
        }
        Command::Purge {
            profile,
            dry_run,
            yes,
        } => {
            let store = Store::open_default()?;
            let report = deploy::purge(&store, profile, *dry_run, *yes)?;
            json_output(&report)
        }
        Command::Collections { command } => {
            let store = Store::open_default()?;
            match command {
                CollectionsCommand::Inspect {
                    slug,
                    revision,
                    domain,
                } => {
                    let client = NexusClient::from_config()?;
                    let info = collections::inspect_collection(
                        &client,
                        slug,
                        domain.as_deref(),
                        *revision,
                    )?;
                    let human = format!(
                        "{} ({}): revision {} of collection {} ({} mods)",
                        info.collection.name,
                        info.collection.slug,
                        info.revision_number,
                        info.collection_id,
                        info.mod_count
                    );
                    let mut out = json_output(&info)?;
                    out.human = human;
                    Ok(out)
                }
                CollectionsCommand::Install {
                    slug,
                    profile,
                    revision,
                    include_optional,
                    prefix_path,
                    dry_run,
                } => {
                    let client = NexusClient::from_config()?;
                    let report = collections::install_collection(
                        &store,
                        &client,
                        slug,
                        *revision,
                        profile,
                        *dry_run,
                        *include_optional,
                        prefix_path.as_deref(),
                    )?;
                    let mut human = format!(
                        "{} revision {}: {} installed, {} reused, {} skipped (optional), {} skipped (unsupported), {} errors",
                        report.name,
                        report.revision,
                        report.mods_installed,
                        report.mods_reused,
                        report.mods_skipped_optional,
                        report.mods_skipped_unsupported,
                        report.errors.len()
                    );
                    if !report.fomod_defaulted.is_empty() {
                        human.push_str(&format!(
                            "\n{} FOMOD mod(s) installed with default options; reconfigure if the mod has no in-game settings menu:",
                            report.fomod_defaulted.len()
                        ));
                        for notice in &report.fomod_defaulted {
                            human.push_str(&format!(
                                "\n  {} {} ({})",
                                notice.mod_id, notice.name, notice.hint
                            ));
                        }
                    }
                    if !report.mod_rules_applied.is_empty()
                        || !report.mod_rule_conflicts.is_empty()
                        || !report.mod_rule_warnings.is_empty()
                    {
                        human.push_str(&format!(
                            "\ncollection modRules: {} applied, {} conflict(s), {} warning(s)",
                            report.mod_rules_applied.len(),
                            report.mod_rule_conflicts.len(),
                            report.mod_rule_warnings.len()
                        ));
                        for warning in &report.mod_rule_warnings {
                            human.push_str(&format!("\n  warning: {warning}"));
                        }
                    }
                    if !report.file_load_orders.is_empty() {
                        for order in &report.file_load_orders {
                            human.push_str(&format!(
                                "\ncollection file load order '{}': {} entries{}",
                                order.id,
                                order.entries.len(),
                                if order.id == "cyberpunk2077-archive" {
                                    " (written to archive/pc/mod/modlist.txt on deploy)"
                                } else {
                                    " (stored, not applied automatically)"
                                }
                            ));
                        }
                    }
                    if !report.collection_tools.is_empty() {
                        human.push_str(&format!(
                            "\ncollection tools ({}; run explicitly with modsmith collections run-tool): {}",
                            report.collection_tools.len(),
                            report.collection_tools.join(", ")
                        ));
                    }
                    for warning in &report.load_order_warnings {
                        human.push_str(&format!("\n  load-order warning: {warning}"));
                    }
                    let mut out = json_output(&report)?;
                    out.human = human;
                    Ok(out)
                }
                CollectionsCommand::Rules { profile, dry_run } => {
                    let mut state = collections::load_collection_state(&store, profile)?
                        .ok_or_else(|| {
                            CoreError::NotFound(format!(
                                "no installed collection state for profile '{profile}'"
                            ))
                        })?;
                    let report = collections::apply_collection_mod_rules(
                        &store, profile, &mut state, *dry_run,
                    )?;
                    let human = format!(
                        "{}collection modRules for profile '{}': {} applied, {} conflict(s), {} warning(s){}{}",
                        if *dry_run { "(dry-run) " } else { "" },
                        profile,
                        report.applied.len(),
                        report.conflicts.len(),
                        report.warnings.len(),
                        if report.reordered {
                            ", mod order updated"
                        } else {
                            ""
                        },
                        if report.warnings.is_empty() {
                            String::new()
                        } else {
                            format!(" | {}", report.warnings.join(" | "))
                        }
                    );
                    let mut out = json_output(&report)?;
                    out.human = human;
                    Ok(out)
                }
                CollectionsCommand::Tools { profile, game_path } => {
                    let store = Store::open_default()?;
                    let report =
                        collections::list_collection_tools(&store, profile, game_path.as_deref())?;
                    let mut human = format!(
                        "collection '{}' ({} r{}): {} tool(s){}",
                        report.name,
                        report.slug,
                        report.revision,
                        report.tools.len(),
                        report
                            .game_root
                            .as_deref()
                            .map(|root| format!(", game root {root}"))
                            .unwrap_or_default()
                    );
                    for tool in &report.tools {
                        human.push_str(&format!(
                            "\n  {}{} [{}] {}  ({})",
                            tool.name,
                            if tool.exists { "" } else { " (missing)" },
                            tool.runner,
                            tool.resolved_exe,
                            tool.args.join(" ")
                        ));
                        if !tool.cwd.is_empty() {
                            human.push_str(&format!("  cwd={}", tool.resolved_cwd));
                        }
                        if tool.detach {
                            human.push_str("  detach");
                        }
                        if let Some(on_start) = &tool.on_start {
                            human.push_str(&format!("  onStart={on_start}"));
                        }
                    }
                    for warning in &report.warnings {
                        human.push_str(&format!("\nwarning: {warning}"));
                    }
                    let mut out = json_output(&report)?;
                    out.human = human;
                    Ok(out)
                }
                CollectionsCommand::RunTool {
                    profile,
                    tool,
                    game_path,
                    prefix_path,
                    dry_run,
                    yes,
                    wait,
                    detach,
                } => {
                    let store = Store::open_default()?;
                    let report = collections::run_collection_tool(
                        &store,
                        profile,
                        tool,
                        collections::CollectionToolRunOptions {
                            game_path: game_path.clone(),
                            prefix_path: prefix_path.clone(),
                            dry_run: *dry_run,
                            yes: *yes,
                            wait: if *wait {
                                Some(true)
                            } else if *detach {
                                Some(false)
                            } else {
                                None
                            },
                            proton_script: None,
                        },
                    )?;
                    if report.launched && !report.success {
                        let mut detail = format!(
                            "collection tool '{}' failed (exit {})",
                            report.name,
                            report
                                .exit_code
                                .map(|code| code.to_string())
                                .unwrap_or_else(|| "signal".to_owned())
                        );
                        if !report.output.trim().is_empty() {
                            detail.push_str(": ");
                            let output = report.output.trim();
                            if output.chars().count() > 4000 {
                                detail.extend(output.chars().skip(output.chars().count() - 4000));
                            } else {
                                detail.push_str(output);
                            }
                        }
                        return Err(CoreError::Other(detail).into());
                    }
                    let mut human = if report.dry_run {
                        format!(
                            "(dry-run) would run collection tool '{}' [{}]: {}",
                            report.name, report.runner, report.display
                        )
                    } else if report.detached {
                        format!(
                            "started collection tool '{}' detached (pid {}) [{}]: {}",
                            report.name,
                            report
                                .pid
                                .map(|pid| pid.to_string())
                                .unwrap_or_else(|| "?".to_owned()),
                            report.runner,
                            report.display
                        )
                    } else {
                        format!(
                            "collection tool '{}' {} (exit {}) [{}]: {}",
                            report.name,
                            if report.success {
                                "succeeded"
                            } else {
                                "failed"
                            },
                            report
                                .exit_code
                                .map(|code| code.to_string())
                                .unwrap_or_else(|| "signal".to_owned()),
                            report.runner,
                            report.display
                        )
                    };
                    if !report.output.is_empty() {
                        human.push('\n');
                        human.push_str(&report.output);
                    }
                    let mut out = json_output(&report)?;
                    out.human = human;
                    Ok(out)
                }
            }
        }
        Command::Studio { command } => match command {
            StudioCommand::Slidersets { dir } => {
                let sets =
                    slider::load_slider_sets(dir).map_err(|e| CoreError::Other(e.to_string()))?;
                let list: Vec<serde_json::Value> = sets
                    .values()
                    .map(|set| {
                        serde_json::json!({
                            "name": set.name,
                            "data_folder": set.data_folder,
                            "source_file": set.source_file,
                            "sliders": set.sliders.len(),
                            "shapes": set.shapes.iter().map(|s| s.name.clone()).collect::<Vec<_>>(),
                        })
                    })
                    .collect();
                let human = list
                    .iter()
                    .map(|v| {
                        format!(
                            "{}  ({} sliders, shapes: {})",
                            v["name"].as_str().unwrap_or(""),
                            v["sliders"],
                            v["shapes"]
                                .as_array()
                                .map(|a| a
                                    .iter()
                                    .filter_map(|x| x.as_str())
                                    .collect::<Vec<_>>()
                                    .join(", "))
                                .unwrap_or_default()
                        )
                    })
                    .collect::<Vec<_>>()
                    .join("\n");
                Ok(Output {
                    data: serde_json::json!({ "sets": list }),
                    human,
                })
            }
            StudioCommand::Show { dir, set, filter } => {
                let sets =
                    slider::load_slider_sets(dir).map_err(|e| CoreError::Other(e.to_string()))?;
                let found = sets
                    .values()
                    .find(|s| s.name.eq_ignore_ascii_case(set))
                    .ok_or_else(|| CoreError::NotFound(format!("slider set '{set}' not found")))?;
                let mut data = serde_json::to_value(found).map_err(CoreError::from)?;
                if let Some(filter) = filter {
                    let filter_lower = filter.to_ascii_lowercase();
                    let filtered: Vec<_> = found
                        .sliders
                        .iter()
                        .filter(|s| s.name.to_ascii_lowercase().contains(&filter_lower))
                        .cloned()
                        .collect();
                    data["sliders"] = serde_json::to_value(&filtered).map_err(CoreError::from)?;
                }
                let human = found
                    .sliders
                    .iter()
                    .filter(|s| {
                        filter.as_deref().is_none_or(|f| {
                            s.name
                                .to_ascii_lowercase()
                                .contains(&f.to_ascii_lowercase())
                        })
                    })
                    .map(|s| {
                        format!(
                            "{}  default={} invert={} zap={} hidden={} data_targets={}",
                            s.name,
                            s.default_value,
                            s.invert,
                            s.zap,
                            s.hidden,
                            s.data
                                .iter()
                                .map(|d| d.target.as_str())
                                .collect::<Vec<_>>()
                                .join(",")
                        )
                    })
                    .collect::<Vec<_>>()
                    .join("\n");
                Ok(Output { data, human })
            }
            StudioCommand::Presets { dir, set } => {
                let presets: Vec<_> = slider::load_presets(dir)
                    .into_iter()
                    .filter(|p| {
                        set.as_deref().is_none_or(|name| {
                            p.name.eq_ignore_ascii_case(name) || p.set.eq_ignore_ascii_case(name)
                        })
                    })
                    .collect();
                let human = presets
                    .iter()
                    .map(|p| format!("{}  (set: {}, {} values)", p.name, p.set, p.values.len()))
                    .collect::<Vec<_>>()
                    .join("\n");
                Ok(Output {
                    data: serde_json::json!({ "presets": presets }),
                    human,
                })
            }
            StudioCommand::PresetSave {
                dir,
                name,
                set,
                base_preset,
                defaults,
                values,
                small_values,
                yes,
            } => {
                let trimmed_name = name.trim();
                if trimmed_name.is_empty() {
                    return Err(CoreError::Invalid("preset name is empty".to_owned()).into());
                }
                let sets =
                    slider::load_slider_sets(dir).map_err(|e| CoreError::Other(e.to_string()))?;
                let presets = slider::load_presets(dir);
                let base = match base_preset {
                    Some(base_name) => Some(
                        presets
                            .iter()
                            .find(|p| p.name.eq_ignore_ascii_case(base_name))
                            .cloned()
                            .ok_or_else(|| {
                                CoreError::NotFound(format!("preset '{base_name}' not found"))
                            })?,
                    ),
                    None => None,
                };
                let set_name = set
                    .clone()
                    .or_else(|| base.as_ref().map(|p| p.set.clone()))
                    .filter(|s| !s.trim().is_empty())
                    .or_else(|| sets.keys().next().cloned())
                    .unwrap_or_default();
                let mut entries: Vec<(String, f32, String)> =
                    base.as_ref().map(|p| p.values.clone()).unwrap_or_default();
                if *defaults {
                    let target_set = sets
                        .values()
                        .find(|s| s.name.eq_ignore_ascii_case(&set_name))
                        .ok_or_else(|| {
                            CoreError::NotFound(format!(
                                "slider set '{set_name}' not found for --defaults"
                            ))
                        })?;
                    for slider in &target_set.sliders {
                        let big = slider.big_value.unwrap_or(slider.default_value);
                        if !entries.iter().any(|(n, _, size)| {
                            n.eq_ignore_ascii_case(&slider.name) && size == "big"
                        }) {
                            entries.push((slider.name.clone(), big, "big".to_owned()));
                        }
                        if target_set.gen_weights
                            && let Some(small) = slider.small_value
                            && !entries.iter().any(|(n, _, size)| {
                                n.eq_ignore_ascii_case(&slider.name) && size == "small"
                            })
                        {
                            entries.push((slider.name.clone(), small, "small".to_owned()));
                        }
                    }
                }
                let parse_pairs = |raw_values: &[String],
                                   size: &str|
                 -> Result<Vec<(String, f32, String)>, AppError> {
                    let mut parsed = Vec::new();
                    for pair in raw_values {
                        let Some((slider_name, value_text)) = pair.split_once('=') else {
                            return Err(CoreError::Invalid(format!(
                                "invalid value '{pair}' (expected Name=Percent)"
                            ))
                            .into());
                        };
                        let value: f32 = value_text.trim().parse().map_err(|_| {
                            CoreError::Invalid(format!("invalid slider value '{value_text}'"))
                        })?;
                        parsed.push((slider_name.trim().to_owned(), value, size.to_owned()));
                    }
                    Ok(parsed)
                };
                let mut overrides = parse_pairs(values, "big")?;
                overrides.extend(parse_pairs(small_values, "small")?);
                for (slider_name, value, size) in overrides {
                    if slider_name.is_empty() {
                        return Err(CoreError::Invalid("slider name is empty".to_owned()).into());
                    }
                    if let Some(existing) = entries.iter_mut().find(|(n, _, s)| {
                        n.eq_ignore_ascii_case(&slider_name) && s.eq_ignore_ascii_case(&size)
                    }) {
                        existing.1 = value;
                    } else {
                        entries.push((slider_name, value, size));
                    }
                }
                if entries.is_empty() {
                    return Err(CoreError::Invalid(
                        "nothing to save: provide --base-preset, --defaults and/or --value"
                            .to_owned(),
                    )
                    .into());
                }
                let path = slider::preset_save_path(dir, trimmed_name);
                let overwritten = path.exists();
                if overwritten && !yes {
                    return Err(CoreError::Conflict(format!(
                        "preset file {} already exists (use --yes to overwrite)",
                        path.display()
                    ))
                    .into());
                }
                let preset = slider::Preset {
                    name: trimmed_name.to_owned(),
                    set: set_name,
                    values: entries,
                };
                slider::write_presets_file(&path, std::slice::from_ref(&preset))
                    .map_err(|e| CoreError::Other(e.to_string()))?;
                let human = format!(
                    "saved preset '{}' ({} value(s), set '{}') to {}{}",
                    preset.name,
                    preset.values.len(),
                    preset.set,
                    path.display(),
                    if overwritten { " (overwritten)" } else { "" }
                );
                let mut output = json_output(&serde_json::json!({
                    "preset": preset,
                    "path": path.display().to_string(),
                    "overwritten": overwritten,
                }))?;
                output.human = human;
                Ok(output)
            }
            StudioCommand::PresetImport { dir, file, yes } => {
                let text = std::fs::read_to_string(file).map_err(CoreError::from)?;
                let presets =
                    slider::parse_presets(&text).map_err(|e| CoreError::Invalid(e.to_string()))?;
                if presets.is_empty() {
                    return Err(CoreError::Invalid(format!(
                        "preset file {} contains no <Preset> entries",
                        file.display()
                    ))
                    .into());
                }
                let file_name = file
                    .file_name()
                    .ok_or_else(|| CoreError::Invalid("preset file has no name".to_owned()))?;
                let dest_dir = dir.join("SliderPresets");
                let dest = dest_dir.join(file_name);
                let same_file = file
                    .canonicalize()
                    .ok()
                    .zip(dest.canonicalize().ok())
                    .is_some_and(|(a, b)| a == b);
                if same_file {
                    return Err(CoreError::Invalid(format!(
                        "preset file {} is already in SliderPresets",
                        file.display()
                    ))
                    .into());
                }
                let overwritten = dest.exists();
                if overwritten && !yes {
                    return Err(CoreError::Conflict(format!(
                        "preset file {} already exists (use --yes to overwrite)",
                        dest.display()
                    ))
                    .into());
                }
                std::fs::write(&dest, text.as_bytes()).map_err(CoreError::from)?;
                let names: Vec<String> = presets.iter().map(|p| p.name.clone()).collect();
                let human = format!(
                    "imported {} preset(s) into {}: {}{}",
                    presets.len(),
                    dest.display(),
                    names.join(", "),
                    if overwritten { " (overwritten)" } else { "" }
                );
                let mut output = json_output(&serde_json::json!({
                    "path": dest.display().to_string(),
                    "presets": names,
                    "overwritten": overwritten,
                }))?;
                output.human = human;
                Ok(output)
            }
            StudioCommand::PluginRecords { file, sig, limit } => {
                let records = plugin::dump_plugin_records(file, sig, *limit)
                    .map_err(|e| CoreError::Other(e.to_string()))?;
                let human = records
                    .iter()
                    .map(|r| {
                        format!(
                            "{} {:08X}: {}",
                            r.signature,
                            r.form_id,
                            r.fields
                                .iter()
                                .map(|f| format!("{}({})", f.signature, f.size))
                                .collect::<Vec<_>>()
                                .join(" ")
                        )
                    })
                    .collect::<Vec<_>>()
                    .join("\n");
                let mut out = json_output(&serde_json::json!({ "records": records }))?;
                out.human = human;
                Ok(out)
            }
            StudioCommand::PluginInfo { file } => {
                let info =
                    plugin::inspect_plugin(file).map_err(|e| CoreError::Other(e.to_string()))?;
                let human = format!(
                    "{}: master={} light={} records={} masters={:?} signatures={:?}",
                    info.path,
                    info.is_master,
                    info.is_light,
                    info.total_records,
                    info.masters,
                    info.record_signatures
                );
                let mut out = json_output(&info)?;
                out.human = human;
                Ok(out)
            }
            StudioCommand::PluginClothing {
                out,
                name,
                model,
                model_female,
                first_person_model,
                first_person_female_model,
                editor_id,
                value,
                weight,
                slot_mask,
                components,
                category,
                author,
                description,
            } => {
                let extension = out
                    .extension()
                    .and_then(|e| e.to_str())
                    .map(|e| e.to_ascii_lowercase());
                let light = match extension.as_deref() {
                    Some("esl") => true,
                    Some("esp") => false,
                    _ => {
                        return Err(CoreError::Invalid(
                            "output plugin path must end in .esl (light master) or .esp".to_owned(),
                        )
                        .into());
                    }
                };
                let slot_text = slot_mask
                    .trim()
                    .trim_start_matches("0x")
                    .trim_start_matches("0X");
                let slot_mask_value = u32::from_str_radix(slot_text, 16).map_err(|_| {
                    CoreError::Invalid(format!(
                        "invalid slot mask '{slot_mask}' (expected hex, e.g. 7c8)"
                    ))
                })?;
                let parsed_components = components
                    .iter()
                    .map(|raw| {
                        plugin::parse_recipe_component(raw)
                            .map_err(|e| CoreError::Invalid(e.to_string()))
                    })
                    .collect::<Result<Vec<_>, _>>()?;
                let mut spec = plugin::ClothingPluginSpec::new(name, model);
                spec.model_female = model_female.clone();
                spec.first_person_male = first_person_model.clone();
                spec.first_person_female = first_person_female_model.clone();
                spec.editor_id = editor_id.clone();
                spec.value = *value;
                spec.weight = *weight;
                spec.slot_mask = slot_mask_value;
                spec.components = parsed_components;
                spec.category_name = category.clone();
                spec.light = light;
                spec.author = author.clone();
                spec.description = description.clone();
                let report = plugin::write_clothing_plugin(out, &spec)
                    .map_err(|e| CoreError::Other(e.to_string()))?;
                let human = format!(
                    "wrote {} clothing plugin for '{}': ARMO {:08X}, ARMA {:08X}, COBJ {:08X} at {} ({}) — {} bytes",
                    if report.is_light { "light ESL" } else { "ESP" },
                    report.full_name,
                    report.armor_form_id,
                    report.armor_addon_form_id,
                    report.recipe_form_id,
                    report.station,
                    report.station_form_id,
                    report.bytes
                );
                let human = if report.warnings.is_empty() {
                    human
                } else {
                    format!("{human} ({})", report.warnings.join("; "))
                };
                let mut output = json_output(&report)?;
                output.human = human;
                Ok(output)
            }
            StudioCommand::PluginCarrier {
                out,
                author,
                description,
            } => {
                let report =
                    plugin::write_carrier_esl(out, author.as_deref(), description.as_deref())
                        .map_err(|e| CoreError::Other(e.to_string()))?;
                let human = format!(
                    "wrote carrier ESL {} ({} bytes, master={}, light={})",
                    report.path, report.bytes, report.is_master, report.is_light
                );
                let mut output = json_output(&report)?;
                output.human = human;
                Ok(output)
            }
            StudioCommand::WeightsInfo { nif, shape } => {
                let report = weights::weights_info(nif, shape.as_deref())
                    .map_err(|e| CoreError::Other(e.to_string()))?;
                let human = report
                    .shapes
                    .iter()
                    .map(|s| {
                        format!(
                            "{}: {} vertices, {} bones, weighted {}/{}, unweighted {}",
                            s.shape,
                            s.vertices,
                            s.bones.len(),
                            s.weighted_vertices,
                            s.vertices,
                            s.unweighted_vertices
                        )
                    })
                    .collect::<Vec<_>>()
                    .join("\n");
                let mut out = json_output(&report)?;
                out.human = human;
                Ok(out)
            }
            StudioCommand::WeightsPaint {
                nif,
                out,
                shape,
                bone,
                vertices,
                center,
                radius,
                weight,
                mode,
                smooth,
            } => {
                let selection = if let Some(spec) = vertices {
                    let mut indices = Vec::new();
                    for part in spec.split(',') {
                        let part = part.trim();
                        if part.is_empty() {
                            continue;
                        }
                        if let Some((a, b)) = part.split_once('-') {
                            let a: u16 = a.trim().parse().map_err(|_| {
                                CoreError::Invalid(format!("invalid vertex '{part}'"))
                            })?;
                            let b: u16 = b.trim().parse().map_err(|_| {
                                CoreError::Invalid(format!("invalid vertex '{part}'"))
                            })?;
                            for i in a..=b {
                                indices.push(i);
                            }
                        } else {
                            indices.push(part.parse().map_err(|_| {
                                CoreError::Invalid(format!("invalid vertex '{part}'"))
                            })?);
                        }
                    }
                    VertexSelection::Indices(indices)
                } else if let (Some(center_spec), Some(radius)) = (center, radius) {
                    let parts: Vec<f32> = center_spec
                        .split(',')
                        .map(|v| v.trim().parse::<f32>())
                        .collect::<Result<_, _>>()
                        .map_err(|_| {
                            CoreError::Invalid(format!("invalid center '{center_spec}'"))
                        })?;
                    if parts.len() != 3 {
                        return Err(CoreError::Invalid("--center expects x,y,z".to_owned()).into());
                    }
                    VertexSelection::Sphere {
                        center: [parts[0], parts[1], parts[2]],
                        radius: *radius,
                    }
                } else {
                    return Err(CoreError::Invalid(
                        "pass --vertices or --center with --radius".to_owned(),
                    )
                    .into());
                };
                let report = weights::paint_weights(
                    nif, out, shape, bone, &selection, *weight, mode, *smooth,
                )
                .map_err(|e| CoreError::Other(e.to_string()))?;
                let human = format!(
                    "painted '{}' on {}: {} bone, {} vertices selected/updated, weighted {}/{}, output {}",
                    report.shape,
                    report.nif,
                    report.bone,
                    report.updated_vertices,
                    report.weighted_vertices_after,
                    report.weighted_vertices_after + report.unweighted_vertices_after,
                    report.output
                );
                let mut out = json_output(&report)?;
                out.human = human;
                Ok(out)
            }
            StudioCommand::Conform {
                dir,
                set,
                body_set,
                body_dir,
                out_dir,
                in_place,
                max_results,
                smooth,
            } => {
                if out_dir.is_none() && !*in_place {
                    return Err(CoreError::Invalid(
                        "pass --out-dir <dir> (copy) or --in-place".to_owned(),
                    )
                    .into());
                }
                let body_dir = body_dir.clone().unwrap_or_else(|| dir.clone());
                let outcome = run_conform_project(
                    dir,
                    set,
                    &body_dir,
                    body_set,
                    out_dir.as_deref(),
                    *max_results,
                    *smooth,
                    false,
                )?;
                let human = format!(
                    "conformed '{}' to body '{}': {} slider data record(s), {} new OSD file(s){}",
                    outcome.report.set,
                    outcome.report.body_set,
                    outcome.report.osd_data_records,
                    usize::from(outcome.osd_path.is_some()),
                    outcome
                        .osd_path
                        .as_ref()
                        .map(|p| format!(" ({p})"))
                        .unwrap_or_default()
                );
                let mut out = json_output(&serde_json::json!({
                    "report": outcome.report,
                    "project_dir": outcome.project_dir.display().to_string(),
                    "osd_path": outcome.osd_path,
                }))?;
                out.human = human;
                Ok(out)
            }
            StudioCommand::Convert {
                dir,
                set,
                preset,
                preset_files,
                values,
                target_dir,
                target_set,
                maps,
                mode,
                out,
                install_mod,
                profile,
                asset_dirs,
                asset_ba2s,
                out_dir,
                in_place,
                max_results,
                smooth,
                dry_run,
            } => {
                let mode_lower = mode.to_ascii_lowercase();
                if !matches!(mode_lower.as_str(), "body" | "outfit") {
                    return Err(CoreError::Invalid(format!(
                        "invalid --mode '{mode}' (use body or outfit)"
                    ))
                    .into());
                }
                if mode_lower == "outfit" {
                    if out.is_some() || install_mod.is_some() || profile.is_some() {
                        return Err(CoreError::Invalid(
                            "outfit mode uses --out-dir <dir> or --in-place; use --mode body for --out/--install-mod".to_owned(),
                        )
                        .into());
                    }
                    if !dry_run && out_dir.is_none() && !*in_place {
                        return Err(CoreError::Invalid(
                            "pass --out-dir <dir> (copy) or --in-place for outfit conversion"
                                .to_owned(),
                        )
                        .into());
                    }
                    let body_dir = target_dir.clone().unwrap_or_else(|| dir.clone());
                    let outcome = run_conform_project(
                        dir,
                        set,
                        &body_dir,
                        target_set,
                        out_dir.as_deref(),
                        *max_results,
                        *smooth,
                        *dry_run,
                    )?;
                    let human = format!(
                        "{}conformed outfit '{}' to target body '{}': {} slider data record(s){}",
                        if *dry_run { "(dry-run) " } else { "" },
                        outcome.report.set,
                        outcome.report.body_set,
                        outcome.report.osd_data_records,
                        outcome
                            .osd_path
                            .as_ref()
                            .map(|p| format!(" ({p})"))
                            .unwrap_or_default()
                    );
                    let mut output = json_output(&serde_json::json!({
                        "mode": "outfit",
                        "dry_run": dry_run,
                        "report": outcome.report,
                        "project_dir": outcome.project_dir.display().to_string(),
                        "osd_path": outcome.osd_path,
                    }))?;
                    output.human = human;
                    return Ok(output);
                }
                let sets =
                    slider::load_slider_sets(dir).map_err(|e| CoreError::Other(e.to_string()))?;
                let found = sets
                    .values()
                    .find(|s| s.name.eq_ignore_ascii_case(set))
                    .ok_or_else(|| CoreError::NotFound(format!("slider set '{set}' not found")))?;
                let (source_big, source_small, preset_used, preset_warnings) =
                    collect_studio_values(dir, found, preset.as_deref(), preset_files, values)?;
                let target_root = target_dir.clone().unwrap_or_else(|| dir.clone());
                let target_sets = slider::load_slider_sets(&target_root)
                    .map_err(|e| CoreError::Other(e.to_string()))?;
                let target_found = target_sets
                    .values()
                    .find(|s| s.name.eq_ignore_ascii_case(target_set))
                    .ok_or_else(|| {
                        CoreError::NotFound(format!(
                            "target slider set '{target_set}' not found in {}",
                            target_root.display()
                        ))
                    })?;
                let aliases = modsmith_studio::convert::parse_aliases(maps)
                    .map_err(|e| CoreError::Other(e.to_string()))?;
                let mut plan = modsmith_studio::convert::plan_conversion(
                    found,
                    &source_big,
                    &source_small,
                    target_found,
                    &aliases,
                )
                .map_err(|e| CoreError::Other(e.to_string()))?;
                plan.warnings.extend(preset_warnings);
                let mod_name = install_mod
                    .clone()
                    .or_else(|| profile.as_ref().map(|_| "Studio Converted Body".to_owned()));
                if *dry_run {
                    let mut human = plan.describe();
                    for warning in &plan.warnings {
                        human.push_str(&format!("\n  warning: {warning}"));
                    }
                    human.push_str("\n(dry-run; nothing written)");
                    let mut output = json_output(&serde_json::json!({
                        "mode": "body",
                        "dry_run": true,
                        "plan": plan,
                        "preset": preset_used,
                        "target_dir": target_root.display().to_string(),
                    }))?;
                    output.human = human;
                    return Ok(output);
                }
                if out.is_none() && mod_name.is_none() {
                    return Err(CoreError::Invalid(
                        "provide --out <file.nif> and/or --install-mod <name> (or --dry-run to show the mapping plan)".to_owned(),
                    )
                    .into());
                }
                let mut output_report = serde_json::Value::Null;
                let mut installed_json = serde_json::Value::Null;
                let mut extra_warnings: Vec<String> = Vec::new();
                let mut human_extra = String::new();
                if let Some(out_path) = out {
                    let report = modsmith_studio::convert::write_converted_nif(
                        &target_root,
                        target_found,
                        &plan,
                        out_path,
                    )
                    .map_err(|e| CoreError::Other(e.to_string()))?;
                    for warning in &report.warnings {
                        if !plan.warnings.contains(warning) {
                            extra_warnings.push(warning.clone());
                        }
                    }
                    human_extra.push_str(&format!(
                        ", wrote {} file(s) to {}",
                        report.written_files.len(),
                        out_path.display()
                    ));
                    output_report = serde_json::to_value(&report).map_err(CoreError::from)?;
                }
                if let Some(name) = mod_name {
                    let temp_dir = std::env::temp_dir().join(format!(
                        "modsmith-studio-convert-{}-{}",
                        std::process::id(),
                        std::time::SystemTime::now()
                            .duration_since(std::time::UNIX_EPOCH)
                            .map(|d| d.as_nanos())
                            .unwrap_or(0)
                    ));
                    let staged_root = temp_dir.join("staged");
                    let mod_result = (|| -> Result<(serde_json::Value, String), AppError> {
                        std::fs::create_dir_all(&staged_root).map_err(CoreError::from)?;
                        let report = modsmith_studio::convert::write_converted_data_files(
                            &target_root,
                            target_found,
                            &plan,
                            &staged_root,
                        )
                        .map_err(|e| CoreError::Other(e.to_string()))?;
                        for warning in &report.warnings {
                            if !plan.warnings.contains(warning) {
                                extra_warnings.push(warning.clone());
                            }
                        }
                        let mut assets_json = serde_json::Value::Null;
                        if !asset_dirs.is_empty() || !asset_ba2s.is_empty() {
                            let big_path = PathBuf::from(&report.big_nif);
                            let bundle = assets::bundle_nif_textures(
                                &big_path,
                                &staged_root,
                                asset_dirs,
                                asset_ba2s,
                            )
                            .map_err(|e| CoreError::Other(e.to_string()))?;
                            assets_json = serde_json::to_value(&bundle).map_err(CoreError::from)?;
                        }
                        let mut files = Vec::new();
                        collect_files_recursive(&staged_root, &staged_root, &mut files);
                        files.sort();
                        let zip_path = temp_dir.join("converted.zip");
                        let file = std::fs::File::create(&zip_path).map_err(CoreError::from)?;
                        let mut writer = zip::ZipWriter::new(file);
                        let options = zip::write::SimpleFileOptions::default()
                            .compression_method(zip::CompressionMethod::Deflated);
                        for rel in &files {
                            writer
                                .start_file(format!("Data/{rel}"), options)
                                .map_err(|e| CoreError::Other(format!("zip entry: {e}")))?;
                            let mut source = std::fs::File::open(staged_root.join(rel))
                                .map_err(CoreError::from)?;
                            std::io::copy(&mut source, &mut writer).map_err(CoreError::from)?;
                        }
                        writer
                            .finish()
                            .map_err(|e| CoreError::Other(format!("finish zip: {e}")))?;
                        let store = Store::open_default()?;
                        let outcome = store.add_archive(&zip_path, Some(&name))?;
                        let record =
                            store.set_category(&outcome.record.id, Some("OUTFITS & APPEARANCE"))?;
                        let mut enabled_in = None;
                        if let Some(profile_name) = profile {
                            let prof = store.load_profile(profile_name)?;
                            if !matches!(prof.game.as_str(), "fo4" | "cp2077") {
                                return Err(CoreError::Invalid(format!(
                                    "profile '{profile_name}' has an unsupported game"
                                ))
                                .into());
                            }
                            store.enable_mod(profile_name, &record.id)?;
                            enabled_in = Some(profile_name.clone());
                        }
                        let json = serde_json::json!({
                            "id": record.id,
                            "name": record.name,
                            "category": record.category,
                            "created": outcome.created,
                            "enabled_in": enabled_in,
                            "files": record.files.iter().map(|f| f.path.clone()).collect::<Vec<_>>(),
                            "data_files": report.data_files,
                            "shapes": report.shapes,
                            "assets": assets_json,
                        });
                        let note = format!(
                            ", installed mod {} '{}'{}",
                            record.id,
                            record.name,
                            enabled_in
                                .as_ref()
                                .map(|p| format!(" and enabled in profile '{p}'"))
                                .unwrap_or_default()
                        );
                        Ok((json, note))
                    })();
                    let _ = std::fs::remove_dir_all(&temp_dir);
                    let (json, note) = mod_result?;
                    installed_json = json;
                    human_extra.push_str(&note);
                }
                let mut human = plan.describe();
                for warning in plan.warnings.iter().chain(extra_warnings.iter()) {
                    human.push_str(&format!("\n  warning: {warning}"));
                }
                human.push_str(&human_extra);
                let mut output = json_output(&serde_json::json!({
                    "mode": "body",
                    "dry_run": false,
                    "plan": plan,
                    "preset": preset_used,
                    "target_dir": target_root.display().to_string(),
                    "output_report": output_report,
                    "installed_mod": installed_json,
                }))?;
                output.human = human;
                Ok(output)
            }
            StudioCommand::ImportClothing {
                out_dir,
                name,
                nif,
                append,
            } => {
                let report = if *append {
                    let set_name = name.as_deref().ok_or_else(|| {
                        CoreError::Invalid(
                            "--append requires --name of the existing project set".to_owned(),
                        )
                    })?;
                    modsmith_studio::import::append_nif_to_project(out_dir, set_name, nif)
                } else {
                    modsmith_studio::import::create_static_project(
                        out_dir,
                        name.as_deref().unwrap_or("New Outfit"),
                        nif,
                    )
                }
                .map_err(|error| CoreError::Other(error.to_string()))?;
                let human = format!(
                    "{} {} clothing shape(s) -> {}, {} total shape(s) in set '{}'",
                    if report.appended {
                        "appended"
                    } else {
                        "imported"
                    },
                    report.shapes_added,
                    report.project_dir,
                    report.shapes_total,
                    report.set_name
                );
                let mut out = json_output(&report)?;
                out.human = human;
                Ok(out)
            }
            StudioCommand::Mashup {
                name,
                out_dir,
                parts,
                output_path,
                output_file,
            } => {
                let mut specs = Vec::new();
                for raw in parts {
                    let mut iter = raw.splitn(3, "::");
                    let dir = iter.next().unwrap_or("");
                    let set_name = iter.next().ok_or_else(|| {
                        CoreError::Invalid(format!(
                            "invalid --part '{raw}' (expected <dir>::<set>::<shape1,shape2>)"
                        ))
                    })?;
                    let shapes_part = iter.next().unwrap_or("");
                    let shapes: Vec<String> =
                        if shapes_part.trim().is_empty() || shapes_part.trim() == "*" {
                            Vec::new()
                        } else {
                            shapes_part
                                .split(',')
                                .map(|s| s.trim().to_owned())
                                .filter(|s| !s.is_empty())
                                .collect()
                        };
                    specs.push(modsmith_studio::mashup::MashupPartSpec {
                        source_dir: PathBuf::from(dir),
                        set_name: set_name.trim().to_owned(),
                        shapes,
                    });
                }
                let report = modsmith_studio::mashup::create_mashup(
                    out_dir,
                    name,
                    &specs,
                    output_path.as_deref(),
                    output_file.as_deref(),
                )
                .map_err(|e| CoreError::Other(e.to_string()))?;
                let human = format!(
                    "created mashup '{}' in {}: {} shape(s), {} slider(s), {} OSD file(s) copied{}",
                    report.name,
                    report.project_dir,
                    report.shapes.len(),
                    report.sliders,
                    report.osd_files_copied,
                    if report.warnings.is_empty() {
                        String::new()
                    } else {
                        format!(", {} warning(s)", report.warnings.len())
                    }
                );
                let mut out = json_output(&report)?;
                out.human = human;
                Ok(out)
            }
            StudioCommand::Build {
                dir,
                set,
                preset,
                preset_files,
                values,
                out,
                install_mod,
                profile,
                weights_nif,
                carrier_esl,
                craft_name,
                craft_plugin,
                craft_components,
                craft_editor_id,
                craft_value,
                craft_weight,
                craft_category,
                first_person_nif,
                first_person_female_nif,
                first_person_raw,
                asset_dirs,
                asset_ba2s,
                screenshot,
                width,
                height,
            } => {
                let sets =
                    slider::load_slider_sets(dir).map_err(|e| CoreError::Other(e.to_string()))?;
                let found = sets
                    .values()
                    .find(|s| s.name.eq_ignore_ascii_case(set))
                    .ok_or_else(|| CoreError::NotFound(format!("slider set '{set}' not found")))?;
                let (explicit, small_explicit, preset_used, preset_warnings) =
                    collect_studio_values(dir, found, preset.as_deref(), preset_files, values)?;
                let mut session = morph::MorphSession::load(dir, found)
                    .map_err(|e| CoreError::Other(e.to_string()))?;
                for (index, slider) in found.sliders.iter().enumerate() {
                    if let Some(value) = explicit
                        .iter()
                        .find(|(name, _)| name.eq_ignore_ascii_case(&slider.name))
                        .map(|(_, v)| *v)
                    {
                        session.set_value(index, value);
                    }
                    if found.gen_weights
                        && let Some(value) = small_explicit
                            .iter()
                            .find(|(name, _)| name.eq_ignore_ascii_case(&slider.name))
                            .map(|(_, v)| *v)
                    {
                        session.set_small_value(index, value);
                    }
                }
                let zaps_big = session.zapped_indices(false);
                let zaps_small = if found.gen_weights {
                    session.zapped_indices(true)
                } else {
                    std::collections::BTreeMap::new()
                };
                let meshes_big = session.morphed_meshes();
                let mut report = session.report(&meshes_big);
                report.warnings.extend(preset_warnings);
                let preset_map = explicit.clone();
                for slider in &mut report.sliders {
                    slider.preset_value = preset_map
                        .iter()
                        .find(|(name, _)| name.eq_ignore_ascii_case(&slider.name))
                        .map(|(_, v)| *v);
                }
                let (meshes_small, report_small) = if found.gen_weights {
                    let ms = session.morphed_meshes_small();
                    let rs = session.report_small(&ms);
                    (Some(ms), Some(rs))
                } else {
                    (None, None)
                };
                let variant_names: Vec<(bool, String)> = if found.gen_weights {
                    vec![
                        (false, morph::output_nif_name_variant(found, false)),
                        (true, morph::output_nif_name_variant(found, true)),
                    ]
                } else {
                    vec![(false, morph::output_nif_name(found))]
                };
                let meshes_for = |small: bool| -> &Vec<modsmith_studio::nif::Mesh> {
                    if small {
                        meshes_small.as_ref().expect("small meshes")
                    } else {
                        &meshes_big
                    }
                };
                let mod_name = install_mod
                    .clone()
                    .or_else(|| profile.as_ref().map(|_| "Studio Build".to_owned()));
                if out.is_none() && mod_name.is_none() {
                    return Err(CoreError::Invalid(
                        "provide --out <file.nif> and/or --install-mod <name>".to_owned(),
                    )
                    .into());
                }
                if craft_name.is_some() && mod_name.is_none() {
                    return Err(CoreError::Invalid(
                        "--craft-name requires --install-mod <name> (or --profile)".to_owned(),
                    )
                    .into());
                }
                if (first_person_nif.is_some() || first_person_female_nif.is_some())
                    && craft_name.is_none()
                {
                    return Err(CoreError::Invalid(
                        "--first-person-nif/--first-person-female-nif require --craft-name"
                            .to_owned(),
                    )
                    .into());
                }
                if first_person_female_nif.is_some() && first_person_nif.is_none() {
                    return Err(CoreError::Invalid(
                        "--first-person-female-nif requires --first-person-nif".to_owned(),
                    )
                    .into());
                }
                let mut installed_json = serde_json::Value::Null;
                let mut craft_json = serde_json::Value::Null;
                let mut first_person_json = serde_json::Value::Null;
                let mut human_extra = String::new();
                let mut written_outputs: Vec<String> = Vec::new();
                let mut tri_output: Option<String> = None;
                let mut assets_json = serde_json::Value::Null;
                let mut weights_json = serde_json::Value::Null;
                let apply_weights = |path: &std::path::Path| -> Result<Option<weights::WeightCopyReport>, AppError> {
                    if let Some(painted) = weights_nif {
                        let tmp = path.with_extension("weights_tmp.nif");
                        let report = weights::apply_weights_from_nif(painted, path, &tmp)
                            .map_err(|e| CoreError::Other(e.to_string()))?;
                        std::fs::rename(&tmp, path).map_err(CoreError::from)?;
                        Ok(Some(report))
                    } else {
                        Ok(None)
                    }
                };
                let tri_meta = if found.prevent_morph_file {
                    None
                } else {
                    Some(tri_data_relative_path(
                        &found.output_path,
                        &found.output_file,
                    ))
                };
                if let Some(out_path) = out {
                    morph::write_morphed_nif(
                        dir,
                        found,
                        meshes_for(false),
                        out_path,
                        tri_meta.as_deref(),
                        &zaps_big,
                    )
                    .map_err(|e| CoreError::Other(e.to_string()))?;
                    if let Some(report) = apply_weights(out_path)? {
                        weights_json = serde_json::to_value(&report).map_err(CoreError::from)?;
                    }
                    written_outputs.push(out_path.display().to_string());
                    if found.gen_weights {
                        let small_path = small_sibling_path(out_path);
                        morph::write_morphed_nif(
                            dir,
                            found,
                            meshes_for(true),
                            &small_path,
                            tri_meta.as_deref(),
                            &zaps_small,
                        )
                        .map_err(|e| CoreError::Other(e.to_string()))?;
                        if let Some(report) = apply_weights(&small_path)? {
                            weights_json =
                                serde_json::to_value(&report).map_err(CoreError::from)?;
                        }
                        written_outputs.push(small_path.display().to_string());
                    }
                    if !found.prevent_morph_file {
                        let tri_path = match out_path.file_stem().and_then(|s| s.to_str()) {
                            Some(stem) if stem.ends_with("_1") => {
                                let parent = out_path
                                    .parent()
                                    .unwrap_or_else(|| std::path::Path::new(""));
                                parent.join(format!("{}.tri", &stem[..stem.len() - 2]))
                            }
                            _ => out_path.with_extension("tri"),
                        };
                        session
                            .tri_file_with_zaps(&zaps_big)
                            .write(&tri_path)
                            .map_err(|e| CoreError::Other(e.to_string()))?;
                        written_outputs.push(tri_path.display().to_string());
                        tri_output = Some(tri_path.display().to_string());
                    }
                }
                if let Some(name) = mod_name {
                    let temp_dir = std::env::temp_dir()
                        .join(format!("modsmith-studio-build-{}", std::process::id()));
                    std::fs::create_dir_all(&temp_dir).map_err(CoreError::from)?;
                    for (small, filename) in &variant_names {
                        let built = temp_dir.join(filename);
                        morph::write_morphed_nif(
                            dir,
                            found,
                            meshes_for(*small),
                            &built,
                            tri_meta.as_deref(),
                            if *small { &zaps_small } else { &zaps_big },
                        )
                        .map_err(|e| CoreError::Other(e.to_string()))?;
                        if let Some(report) = apply_weights(&built)? {
                            weights_json =
                                serde_json::to_value(&report).map_err(CoreError::from)?;
                        }
                    }
                    let tri_filename = format!(
                        "{}.tri",
                        found
                            .output_file
                            .trim_end_matches(".nif")
                            .trim_end_matches(".NIF")
                    );
                    let temp_tri = if found.prevent_morph_file {
                        None
                    } else {
                        let p = temp_dir.join(&tri_filename);
                        session
                            .tri_file_with_zaps(&zaps_big)
                            .write(&p)
                            .map_err(|e| CoreError::Other(e.to_string()))?;
                        Some(p)
                    };
                    let output_path = found.output_path.trim_matches('/');
                    let mut asset_report = if asset_dirs.is_empty() && asset_ba2s.is_empty() {
                        None
                    } else {
                        let built_big = temp_dir.join(&variant_names[0].1);
                        let assets_root = temp_dir.join("assets_data");
                        Some(
                            assets::bundle_nif_textures(
                                &built_big,
                                &assets_root,
                                asset_dirs,
                                asset_ba2s,
                            )
                            .map_err(|e| CoreError::Other(e.to_string()))?,
                        )
                    };
                    let carrier_entry = if let Some(base) = carrier_esl {
                        let safe = base.trim_end_matches(".esl");
                        let esl_path = temp_dir.join(format!("{safe}.esl"));
                        plugin::write_carrier_esl(&esl_path, None, None)
                            .map_err(|e| CoreError::Other(e.to_string()))?;
                        Some((safe.to_owned(), esl_path))
                    } else {
                        None
                    };
                    let craft_entry = if let Some(craft_display) = craft_name.as_deref() {
                        let filename = match craft_plugin.as_deref() {
                            Some(base) => normalize_craft_plugin_name(base)?,
                            None => default_craft_plugin_name(craft_display),
                        };
                        if let Some((safe, _)) = &carrier_entry
                            && format!("{safe}.esl").eq_ignore_ascii_case(&filename)
                        {
                            return Err(CoreError::Invalid(format!(
                                "carrier ESL and crafted clothing plugin both target '{filename}'"
                            ))
                            .into());
                        }
                        let normalized_output_path = output_path.replace('\\', "/");
                        let normalized_output_path = normalized_output_path.trim_matches('/');
                        let mesh_dir_relative = if normalized_output_path
                            .get(..7)
                            .is_some_and(|head| head.eq_ignore_ascii_case("meshes/"))
                        {
                            normalized_output_path[7..].trim_matches('/').to_owned()
                        } else {
                            return Err(CoreError::Invalid(format!(
                                "--craft-name requires the slider set's OutputPath to be under Meshes/ (got '{output_path}')"
                            ))
                            .into());
                        };
                        let mesh_relative = if mesh_dir_relative.is_empty() {
                            variant_names[0].1.clone()
                        } else {
                            format!("{mesh_dir_relative}/{}", variant_names[0].1)
                        };
                        let parsed_components = craft_components
                            .iter()
                            .map(|raw| {
                                plugin::parse_recipe_component(raw)
                                    .map_err(|e| CoreError::Invalid(e.to_string()))
                            })
                            .collect::<Result<Vec<_>, _>>()?;
                        let mut spec =
                            plugin::ClothingPluginSpec::new(craft_display, mesh_relative);
                        spec.editor_id = craft_editor_id.clone();
                        spec.value = *craft_value;
                        spec.weight = *craft_weight;
                        spec.category_name = craft_category.clone();
                        spec.components = parsed_components;
                        spec.light = filename.to_ascii_lowercase().ends_with(".esl");
                        spec.author = Some("ModSmith".to_owned());
                        spec.description =
                            Some("Craftable clothing generated by ModSmith Studio".to_owned());
                        let mut extra_files: Vec<(String, PathBuf)> = Vec::new();
                        let mut fp_reports: Vec<morph::FirstPersonMorphReport> = Vec::new();
                        if let Some(male_fp) = first_person_nif.as_ref() {
                            if !male_fp.is_file() {
                                return Err(CoreError::NotFound(format!(
                                    "first-person NIF not found: {}",
                                    male_fp.display()
                                ))
                                .into());
                            }
                            let base_stem = found
                                .output_file
                                .trim_end_matches(".nif")
                                .trim_end_matches(".NIF");
                            let male_name = format!("{base_stem}_1st.nif");
                            let relative_dir = if mesh_dir_relative.is_empty() {
                                "Meshes".to_owned()
                            } else {
                                format!("Meshes/{mesh_dir_relative}")
                            };
                            let model_dir = if mesh_dir_relative.is_empty() {
                                String::new()
                            } else {
                                format!("{mesh_dir_relative}/")
                            };
                            let staged_male = temp_dir.join(format!("fp_male_{male_name}"));
                            if *first_person_raw {
                                std::fs::copy(male_fp, &staged_male).map_err(CoreError::from)?;
                            } else {
                                let mut fp_report = morph::morph_first_person_nif(
                                    &session,
                                    false,
                                    male_fp,
                                    &staged_male,
                                )
                                .map_err(|e| CoreError::Other(e.to_string()))?;
                                fp_report.output = format!("Data/{relative_dir}/{male_name}");
                                fp_reports.push(fp_report);
                            }
                            extra_files.push((format!("{relative_dir}/{male_name}"), staged_male));
                            spec.first_person_male = Some(format!("{model_dir}{male_name}"));
                            if let Some(female_fp) = first_person_female_nif.as_ref() {
                                if !female_fp.is_file() {
                                    return Err(CoreError::NotFound(format!(
                                        "female first-person NIF not found: {}",
                                        female_fp.display()
                                    ))
                                    .into());
                                }
                                let female_name = format!("{base_stem}_1st_f.nif");
                                let staged_female =
                                    temp_dir.join(format!("fp_female_{female_name}"));
                                if *first_person_raw {
                                    std::fs::copy(female_fp, &staged_female)
                                        .map_err(CoreError::from)?;
                                } else {
                                    let mut fp_report = morph::morph_first_person_nif(
                                        &session,
                                        false,
                                        female_fp,
                                        &staged_female,
                                    )
                                    .map_err(|e| CoreError::Other(e.to_string()))?;
                                    fp_report.output = format!("Data/{relative_dir}/{female_name}");
                                    fp_reports.push(fp_report);
                                }
                                extra_files
                                    .push((format!("{relative_dir}/{female_name}"), staged_female));
                                spec.first_person_female =
                                    Some(format!("{model_dir}{female_name}"));
                            }
                        }
                        let plugin_path = temp_dir.join(&filename);
                        let mut report = plugin::write_clothing_plugin(&plugin_path, &spec)
                            .map_err(|e| CoreError::Other(e.to_string()))?;
                        report.path = format!("Data/{filename}");
                        Some((filename, plugin_path, report, extra_files, fp_reports))
                    } else {
                        None
                    };
                    if let Some(report) = asset_report.as_mut()
                        && let Some((_, _, _, extra_files, _)) = craft_entry.as_ref()
                    {
                        let assets_root = temp_dir.join("assets_data");
                        for (_, source_path) in extra_files {
                            let is_nif = source_path
                                .extension()
                                .and_then(|e| e.to_str())
                                .is_some_and(|e| e.eq_ignore_ascii_case("nif"));
                            if !is_nif {
                                continue;
                            }
                            let extra = assets::bundle_nif_textures(
                                source_path,
                                &assets_root,
                                asset_dirs,
                                asset_ba2s,
                            )
                            .map_err(|e| CoreError::Other(e.to_string()))?;
                            report.referenced += extra.referenced;
                            for file in extra.copied {
                                if !report
                                    .copied
                                    .iter()
                                    .any(|existing| existing.eq_ignore_ascii_case(&file))
                                {
                                    report.copied.push(file);
                                }
                            }
                            for file in extra.copied_from_ba2 {
                                if !report
                                    .copied_from_ba2
                                    .iter()
                                    .any(|existing| existing.eq_ignore_ascii_case(&file))
                                {
                                    report.copied_from_ba2.push(file);
                                }
                            }
                            for file in extra.missing {
                                if !report
                                    .missing
                                    .iter()
                                    .any(|existing| existing.eq_ignore_ascii_case(&file))
                                {
                                    report.missing.push(file);
                                }
                            }
                        }
                        report.copied.sort();
                        report.copied_from_ba2.sort();
                        report.missing.sort();
                    }
                    if let Some(report) = &asset_report {
                        assets_json = serde_json::json!({
                            "referenced": report.referenced,
                            "copied": report.copied,
                            "copied_from_ba2": report.copied_from_ba2,
                            "missing": report.missing,
                        });
                    }
                    let zip_path = temp_dir.join("studio-build.zip");
                    {
                        let file = std::fs::File::create(&zip_path).map_err(CoreError::from)?;
                        let mut writer = zip::ZipWriter::new(file);
                        let options = zip::write::SimpleFileOptions::default()
                            .compression_method(zip::CompressionMethod::Deflated);
                        for (_, filename) in &variant_names {
                            let entry = if output_path.is_empty() {
                                format!("Data/{filename}")
                            } else {
                                format!("Data/{output_path}/{filename}")
                            };
                            writer
                                .start_file(entry, options)
                                .map_err(|e| CoreError::Other(format!("zip entry: {e}")))?;
                            let built = temp_dir.join(filename);
                            let mut source =
                                std::fs::File::open(&built).map_err(CoreError::from)?;
                            std::io::copy(&mut source, &mut writer).map_err(CoreError::from)?;
                        }
                        if let Some(tri_path) = &temp_tri {
                            let entry = if output_path.is_empty() {
                                format!("Data/{tri_filename}")
                            } else {
                                format!("Data/{output_path}/{tri_filename}")
                            };
                            writer
                                .start_file(entry, options)
                                .map_err(|e| CoreError::Other(format!("zip entry: {e}")))?;
                            let mut source =
                                std::fs::File::open(tri_path).map_err(CoreError::from)?;
                            std::io::copy(&mut source, &mut writer).map_err(CoreError::from)?;
                        }
                        if asset_report.is_some() {
                            let assets_root = temp_dir.join("assets_data");
                            let mut asset_files = Vec::new();
                            collect_files_recursive(&assets_root, &assets_root, &mut asset_files);
                            for rel in asset_files {
                                writer
                                    .start_file(format!("Data/{rel}"), options)
                                    .map_err(|e| CoreError::Other(format!("zip entry: {e}")))?;
                                let mut source = std::fs::File::open(assets_root.join(&rel))
                                    .map_err(CoreError::from)?;
                                std::io::copy(&mut source, &mut writer).map_err(CoreError::from)?;
                            }
                        }
                        if let Some((safe, esl_path)) = &carrier_entry {
                            writer
                                .start_file(format!("Data/{safe}.esl"), options)
                                .map_err(|e| CoreError::Other(format!("zip entry: {e}")))?;
                            let mut source =
                                std::fs::File::open(esl_path).map_err(CoreError::from)?;
                            std::io::copy(&mut source, &mut writer).map_err(CoreError::from)?;
                        }
                        if let Some((filename, plugin_path, _, extra_files, _)) = &craft_entry {
                            writer
                                .start_file(format!("Data/{filename}"), options)
                                .map_err(|e| CoreError::Other(format!("zip entry: {e}")))?;
                            let mut source =
                                std::fs::File::open(plugin_path).map_err(CoreError::from)?;
                            std::io::copy(&mut source, &mut writer).map_err(CoreError::from)?;
                            for (entry_rel, source_path) in extra_files {
                                writer
                                    .start_file(format!("Data/{entry_rel}"), options)
                                    .map_err(|e| CoreError::Other(format!("zip entry: {e}")))?;
                                let mut source =
                                    std::fs::File::open(source_path).map_err(CoreError::from)?;
                                std::io::copy(&mut source, &mut writer).map_err(CoreError::from)?;
                            }
                        }
                        writer
                            .finish()
                            .map_err(|e| CoreError::Other(format!("finish zip: {e}")))?;
                    }
                    let store = Store::open_default()?;
                    let outcome = store.add_archive(&zip_path, Some(&name))?;
                    let record =
                        store.set_category(&outcome.record.id, Some("OUTFITS & APPEARANCE"))?;
                    let mut enabled_in = None;
                    if let Some(profile_name) = profile {
                        let prof = store.load_profile(profile_name)?;
                        if !matches!(prof.game.as_str(), "fo4" | "cp2077") {
                            return Err(CoreError::Invalid(format!(
                                "profile '{profile_name}' has an unsupported game"
                            ))
                            .into());
                        }
                        if craft_entry.is_some() && prof.game != "fo4" {
                            return Err(CoreError::Invalid(format!(
                                "--craft-name is only supported for Fallout 4 profiles (profile '{profile_name}' is '{}')",
                                prof.game
                            ))
                            .into());
                        }
                        store.enable_mod(profile_name, &record.id)?;
                        enabled_in = Some(profile_name.clone());
                    }
                    if let Some((filename, _, report, _, fp_reports)) = &craft_entry {
                        craft_json = serde_json::to_value(report).map_err(CoreError::from)?;
                        first_person_json =
                            serde_json::to_value(fp_reports).map_err(CoreError::from)?;
                        let fp_note = if report.first_person_male.is_some() {
                            if *first_person_raw {
                                ", first-person NIF copied".to_owned()
                            } else {
                                match fp_reports.first() {
                                    Some(fp) if fp.morphed => format!(
                                        ", first-person NIF morphed from preset (max {:.2})",
                                        fp.max_displacement
                                    ),
                                    Some(_) => ", first-person NIF kept as-is".to_owned(),
                                    None => ", first-person NIF included".to_owned(),
                                }
                            }
                        } else {
                            ", warning: no first-person NIF".to_owned()
                        };
                        human_extra = format!(
                            ", installed mod {} '{}'{} and {} plugin {} (craftable '{}' at {:08X}){}",
                            record.id,
                            record.name,
                            enabled_in
                                .as_ref()
                                .map(|p| format!(" and enabled in profile '{p}'"))
                                .unwrap_or_default(),
                            if report.is_light { "light ESL" } else { "ESP" },
                            filename,
                            report.full_name,
                            report.station_form_id,
                            fp_note
                        );
                    } else {
                        human_extra = format!(
                            ", installed mod {} '{}'{}",
                            record.id,
                            record.name,
                            enabled_in
                                .as_ref()
                                .map(|p| format!(" and enabled in profile '{p}'"))
                                .unwrap_or_default()
                        );
                    }
                    let _ = std::fs::remove_dir_all(&temp_dir);
                    installed_json = serde_json::json!({
                        "id": record.id,
                        "name": record.name,
                        "category": record.category,
                        "created": outcome.created,
                        "enabled_in": enabled_in,
                        "files": record.files.iter().map(|f| f.path.clone()).collect::<Vec<_>>(),
                    });
                }
                let screenshot_str = if let Some(path) = screenshot {
                    render::render_meshes_to_png(&meshes_big, *width, *height, path)
                        .map_err(|e| CoreError::Other(format!("render failed: {e}")))?;
                    Some(path.display().to_string())
                } else {
                    None
                };
                let human = format!(
                    "built '{}' ({} shape(s), {} slider(s) set){}{}",
                    report.set,
                    report.shapes.len(),
                    report
                        .sliders
                        .iter()
                        .filter(|s| s.effective_percent != 0.0)
                        .count(),
                    human_extra,
                    screenshot_str
                        .as_ref()
                        .map(|p| format!(", screenshot {p}"))
                        .unwrap_or_default()
                );
                let mut output = json_output(&serde_json::json!({
                    "report": report,
                    "report_small": report_small,
                    "preset": preset_used,
                    "outputs": written_outputs,
                    "tri": tri_output,
                    "output": out.as_ref().map(|p| p.display().to_string()),
                    "installed_mod": installed_json,
                    "assets": assets_json,
                    "weights": weights_json,
                    "carrier_esl": carrier_esl.as_ref().map(|b| format!("Data/{}.esl", b.trim_end_matches(".esl"))),
                    "craft": craft_json,
                    "first_person": first_person_json,
                    "screenshot": screenshot_str,
                }))?;
                output.human = human;
                Ok(output)
            }
            StudioCommand::Batch {
                dir,
                preset,
                preset_files,
                values,
                filter,
                sets,
                excludes,
                out_dir,
                install_mod,
                profile,
                on_conflict,
                allow_partial,
                first_person_nif,
                first_person_raw,
            } => {
                let mod_name = install_mod
                    .clone()
                    .or_else(|| profile.as_ref().map(|_| "Studio Batch".to_owned()));
                if out_dir.is_none() && mod_name.is_none() {
                    return Err(CoreError::Invalid(
                        "provide --out-dir and/or --install-mod <name>".to_owned(),
                    )
                    .into());
                }
                if let Some(preset_name) = preset
                    && !slider::load_presets_with_files(dir, preset_files)
                        .map_err(|e| CoreError::Other(e.to_string()))?
                        .iter()
                        .any(|p| p.name.eq_ignore_ascii_case(preset_name))
                {
                    return Err(CoreError::NotFound(format!(
                        "preset '{preset_name}' not found in {}",
                        dir.display()
                    ))
                    .into());
                }
                let nonce = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.as_nanos())
                    .unwrap_or(0);
                let staging_temp = std::env::temp_dir().join(format!(
                    "modsmith-studio-batch-{}-{nonce}",
                    std::process::id()
                ));
                let build_root = match out_dir {
                    Some(path) => path.clone(),
                    None => staging_temp.join("out"),
                };
                let require_complete = mod_name.is_some() && !*allow_partial;
                let report = modsmith_studio::batch::batch_build(
                    dir,
                    preset.as_deref(),
                    preset_files,
                    values,
                    filter.as_deref(),
                    sets,
                    excludes,
                    on_conflict,
                    &build_root,
                    first_person_nif.as_deref(),
                    *first_person_raw,
                    require_complete,
                )
                .map_err(|e| CoreError::Other(e.to_string()))?;
                let mut installed_json = serde_json::Value::Null;
                if let Some(name) = mod_name {
                    std::fs::create_dir_all(&staging_temp).map_err(CoreError::from)?;
                    let zip_path = staging_temp.join("batch.zip");
                    {
                        let file = std::fs::File::create(&zip_path).map_err(CoreError::from)?;
                        let mut writer = zip::ZipWriter::new(file);
                        let options = zip::write::SimpleFileOptions::default()
                            .compression_method(zip::CompressionMethod::Deflated);
                        for rel in &report.files {
                            writer
                                .start_file(format!("Data/{rel}"), options)
                                .map_err(|e| CoreError::Other(format!("zip entry: {e}")))?;
                            let source_path = build_root.join(rel);
                            let mut source =
                                std::fs::File::open(&source_path).map_err(CoreError::from)?;
                            std::io::copy(&mut source, &mut writer).map_err(CoreError::from)?;
                        }
                        writer
                            .finish()
                            .map_err(|e| CoreError::Other(format!("finish zip: {e}")))?;
                    }
                    let store = Store::open_default()?;
                    let outcome = store.add_archive(&zip_path, Some(&name))?;
                    let record =
                        store.set_category(&outcome.record.id, Some("OUTFITS & APPEARANCE"))?;
                    let mut enabled_in = None;
                    if let Some(profile_name) = profile {
                        let prof = store.load_profile(profile_name)?;
                        if !matches!(prof.game.as_str(), "fo4" | "cp2077") {
                            return Err(CoreError::Invalid(format!(
                                "profile '{profile_name}' has an unsupported game"
                            ))
                            .into());
                        }
                        store.enable_mod_last(profile_name, &record.id)?;
                        enabled_in = Some(profile_name.clone());
                    }
                    installed_json = serde_json::json!({
                        "id": record.id,
                        "name": record.name,
                        "category": record.category,
                        "created": outcome.created,
                        "enabled_in": enabled_in,
                        "files": record.files.iter().map(|f| f.path.clone()).collect::<Vec<_>>(),
                    });
                }
                if staging_temp.exists() {
                    let _ = std::fs::remove_dir_all(&staging_temp);
                }
                let human = format!(
                    "batch built {}/{} set(s) from {} with preset {}: {} file(s), {} skipped, {} failed, {} conflict group(s){}",
                    report.built,
                    report.selected,
                    report.dir,
                    report.preset.as_deref().unwrap_or("(defaults)"),
                    report.files.len(),
                    report.skipped,
                    report.failed,
                    report.conflicts.len(),
                    if installed_json.is_null() {
                        String::new()
                    } else {
                        format!(
                            ", installed mod {} '{}'",
                            installed_json["id"].as_str().unwrap_or(""),
                            installed_json["name"].as_str().unwrap_or("")
                        )
                    }
                );
                let mut output = json_output(&serde_json::json!({
                    "report": report,
                    "installed_mod": installed_json,
                    "output_dir": out_dir.as_ref().map(|p| p.display().to_string()),
                }))?;
                output.human = human;
                Ok(output)
            }
            StudioCommand::Materials { command } => match command {
                MaterialsCommand::Scan {
                    roots,
                    filter,
                    game_path,
                } => {
                    let material_roots = collect_material_roots(roots, game_path.as_deref());
                    let entries = materials::scan_materials(&material_roots);
                    let filtered: Vec<materials::MaterialEntry> =
                        materials::filter_materials(&entries, filter.as_deref().unwrap_or(""))
                            .into_iter()
                            .cloned()
                            .collect();
                    let human = format!(
                        "{} material(s) in {} root(s){}",
                        filtered.len(),
                        material_roots.len(),
                        filter
                            .as_deref()
                            .filter(|text| !text.trim().is_empty())
                            .map(|text| format!(" matching '{text}'"))
                            .unwrap_or_default()
                    );
                    let mut output = json_output(&serde_json::json!({
                        "roots": material_roots,
                        "total": entries.len(),
                        "materials": filtered,
                    }))?;
                    output.human = human;
                    Ok(output)
                }
                MaterialsCommand::Inspect { nif } => {
                    let slots = materials::inspect_nif_materials(nif)
                        .map_err(|error| CoreError::Other(error.to_string()))?;
                    let human = if slots.is_empty() {
                        format!("{}: no shapes", nif.display())
                    } else {
                        slots
                            .iter()
                            .map(|slot| {
                                format!(
                                    "{}  material={}  textures={}",
                                    slot.shape,
                                    slot.normalized_material.as_deref().unwrap_or(
                                        if slot.material.is_empty() {
                                            "(none)"
                                        } else {
                                            slot.material.as_str()
                                        }
                                    ),
                                    slot.texture_paths.len()
                                )
                            })
                            .collect::<Vec<_>>()
                            .join("\n")
                    };
                    let mut output = json_output(&serde_json::json!({
                        "nif": nif.display().to_string(),
                        "slots": slots,
                    }))?;
                    output.human = human;
                    Ok(output)
                }
                MaterialsCommand::Apply {
                    nif,
                    replaces,
                    roots,
                    ba2s,
                    out,
                    mesh_path,
                    install_mod,
                    include_siblings,
                    profile,
                    category,
                    no_bundle_textures,
                    workbench,
                    workbench_item,
                    workbench_skin,
                    workbench_label,
                    workbench_plugin,
                    workbench_components,
                    workbench_existing_armor,
                    workbench_first_person,
                    workbench_first_person_female,
                    no_auto_first_person,
                    game_path,
                    dry_run,
                    yes,
                } => {
                    if replaces.is_empty() {
                        return Err(CoreError::Invalid(
                            "provide at least one --replace rule".to_owned(),
                        )
                        .into());
                    }
                    if profile.is_some() && install_mod.is_none() {
                        return Err(CoreError::Invalid(
                            "--profile requires --install-mod".to_owned(),
                        )
                        .into());
                    }
                    if out.is_none() && install_mod.is_none() {
                        return Err(CoreError::Invalid(
                            "provide --out <file.nif> and/or --install-mod <name>".to_owned(),
                        )
                        .into());
                    }
                    if *workbench {
                        if install_mod.is_none() {
                            return Err(CoreError::Invalid(
                                "--workbench requires --install-mod <name>".to_owned(),
                            )
                            .into());
                        }
                        if out.is_some() {
                            return Err(CoreError::Invalid(
                                "--workbench does not rewrite a NIF; use static mode or drop --out"
                                    .to_owned(),
                            )
                            .into());
                        }
                    } else if workbench_item.is_some()
                        || workbench_skin.is_some()
                        || workbench_label.is_some()
                        || workbench_plugin.is_some()
                        || !workbench_components.is_empty()
                        || workbench_existing_armor.is_some()
                        || workbench_first_person.is_some()
                        || workbench_first_person_female.is_some()
                        || *no_auto_first_person
                    {
                        return Err(CoreError::Invalid(
                            "--workbench-item/--workbench-skin/--workbench-label/--workbench-plugin/--workbench-component/--workbench-existing-armor/--workbench-first-person require --workbench"
                                .to_owned(),
                        )
                        .into());
                    }
                    if let Some(out_path) = out
                        && out_path.exists()
                        && !dry_run
                        && !yes
                    {
                        return Err(CoreError::Invalid(format!(
                            "output {} already exists (pass --yes to overwrite)",
                            out_path.display()
                        ))
                        .into());
                    }
                    let material_roots = collect_material_roots(roots, game_path.as_deref());
                    let library = materials::scan_materials(&material_roots);
                    let mut assignments = Vec::new();
                    let mut used_entries: Vec<materials::MaterialEntry> = Vec::new();
                    for rule in replaces {
                        let (select, replacement_spec) = parse_replace_rule(rule)?;
                        let entry = materials::resolve_material(&library, &replacement_spec)
                            .map_err(|error| CoreError::Invalid(error.to_string()))?;
                        if !used_entries.iter().any(|existing| {
                            existing.data_path.eq_ignore_ascii_case(&entry.data_path)
                        }) {
                            used_entries.push(entry.clone());
                        }
                        assignments.push(materials::MaterialAssignment {
                            select,
                            replacement: entry.data_path.clone(),
                        });
                    }
                    let resolver =
                        material_asset_resolver(&material_roots, Some(nif), &used_entries, ba2s)?;
                    let mut output_nif = None;
                    let mut swap_report = None;
                    if let Some(out_path) = out {
                        if *dry_run {
                            let temp = std::env::temp_dir().join(format!(
                                "modsmith-material-dry-{}-{}.nif",
                                std::process::id(),
                                std::time::SystemTime::now()
                                    .duration_since(std::time::UNIX_EPOCH)
                                    .map(|d| d.as_nanos())
                                    .unwrap_or(0)
                            ));
                            let mut report = materials::write_swapped_nif(nif, &temp, &assignments)
                                .map_err(|error| CoreError::Other(error.to_string()))?;
                            let _ = std::fs::remove_file(&temp);
                            report.output = out_path.display().to_string();
                            swap_report = Some(report);
                        } else {
                            let report = materials::write_swapped_nif(nif, out_path, &assignments)
                                .map_err(|error| CoreError::Other(error.to_string()))?;
                            swap_report = Some(report);
                            output_nif = Some(out_path.display().to_string());
                        }
                    }
                    let mut built_zip_report: Option<serde_json::Value> = None;
                    let mut workbench_build_report: Option<materials::WorkbenchSwapBuildReport> =
                        None;
                    let mut installed_json = serde_json::Value::Null;
                    if let Some(name) = install_mod {
                        let mesh_path = match mesh_path {
                            Some(path) => path.clone(),
                            None => derive_mesh_path(nif).ok_or_else(|| {
                                CoreError::Invalid(
                                    "--mesh-path is required when the NIF path is not under a Meshes/ folder"
                                        .to_owned(),
                                )
                            })?,
                        };
                        let nonce = std::time::SystemTime::now()
                            .duration_since(std::time::UNIX_EPOCH)
                            .map(|d| d.as_nanos())
                            .unwrap_or(0);
                        let temp_dir = std::env::temp_dir().join(format!(
                            "modsmith-material-cli-{}-{nonce}",
                            std::process::id()
                        ));
                        std::fs::create_dir_all(&temp_dir).map_err(CoreError::from)?;
                        let zip_path = temp_dir.join("material-swap.zip");
                        let mut targets = vec![materials::MaterialSwapTarget {
                            source_nif: nif.clone(),
                            mesh_path: mesh_path.clone(),
                        }];
                        if *include_siblings {
                            let slots = materials::inspect_nif_materials(nif)
                                .map_err(|error| CoreError::Other(error.to_string()))?;
                            let material_paths: Vec<String> = slots
                                .iter()
                                .filter_map(|slot| slot.normalized_material.clone())
                                .collect();
                            targets.extend(materials::find_material_sibling_nifs(
                                nif,
                                &mesh_path,
                                &material_paths,
                            ));
                        }
                        if *workbench {
                            let item_name = workbench_item.clone().unwrap_or_else(|| name.clone());
                            let skin_name = workbench_skin.clone().unwrap_or_else(|| {
                                used_entries
                                    .first()
                                    .map(|entry| entry.name.clone())
                                    .unwrap_or_else(|| "Workbench Skin".to_owned())
                            });
                            let mut spec =
                                materials::WorkbenchSwapSpec::new(item_name.clone(), skin_name);
                            spec.attach_point_label = workbench_label
                                .clone()
                                .unwrap_or_else(|| "Appearance".to_owned());
                            spec.plugin_filename = workbench_plugin.clone();
                            spec.light = workbench_plugin
                                .as_deref()
                                .map(|file| !file.to_ascii_lowercase().ends_with(".esp"))
                                .unwrap_or(true);
                            spec.components = workbench_components
                                .iter()
                                .map(|raw| plugin::parse_recipe_component(raw))
                                .collect::<Result<Vec<_>, _>>()
                                .map_err(|error| CoreError::Invalid(error.to_string()))?;
                            spec.author = Some("ModSmith".to_owned());
                            spec.description = Some(format!(
                                "Dynamic Workbench material-swap skin for {item_name}"
                            ));
                            spec.first_person_male = workbench_first_person.clone();
                            spec.first_person_female = workbench_first_person_female.clone();
                            spec.auto_first_person = !*no_auto_first_person;
                            if let Some(raw) = workbench_existing_armor {
                                spec.armor_override =
                                    Some(resolve_armor_override_arg(raw, game_path.as_deref())?);
                            }
                            let report = materials::build_material_swap_workbench_zip(
                                &zip_path,
                                nif,
                                &mesh_path,
                                &assignments,
                                &used_entries,
                                &resolver,
                                !*no_bundle_textures,
                                &spec,
                            )
                            .map_err(|error| CoreError::Other(error.to_string()))?;
                            built_zip_report =
                                Some(serde_json::to_value(&report).map_err(CoreError::from)?);
                            workbench_build_report = Some(report);
                        } else {
                            let report = materials::build_material_swap_zip_multi(
                                &zip_path,
                                &targets,
                                &assignments,
                                &used_entries,
                                &resolver,
                                !*no_bundle_textures,
                            )
                            .map_err(|error| CoreError::Other(error.to_string()))?;
                            if swap_report.is_none() {
                                swap_report = Some(report.swap.clone());
                            }
                            built_zip_report =
                                Some(serde_json::to_value(&report).map_err(CoreError::from)?);
                        }
                        if *dry_run {
                            // Report already captured above.
                        } else {
                            let store = Store::open_default()?;
                            if let Some(profile_name) = profile {
                                let prof = store.load_profile(profile_name)?;
                                if prof.game != "fo4" {
                                    let _ = std::fs::remove_dir_all(&temp_dir);
                                    return Err(CoreError::Invalid(format!(
                                        "material swaps are Fallout 4 only (profile '{profile_name}' is '{}')",
                                        prof.game
                                    ))
                                    .into());
                                }
                            }
                            let outcome = store.add_archive(&zip_path, Some(name))?;
                            let record = store.set_category(&outcome.record.id, Some(category))?;
                            let mut enabled_in = None;
                            if let Some(profile_name) = profile {
                                store.enable_mod(profile_name, &record.id)?;
                                enabled_in = Some(profile_name.clone());
                            }
                            installed_json = serde_json::json!({
                                "id": record.id,
                                "name": record.name,
                                "category": record.category,
                                "created": outcome.created,
                                "enabled_in": enabled_in,
                                "files": record.files.iter().map(|file| file.path.clone()).collect::<Vec<_>>(),
                            });
                        }
                        let _ = std::fs::remove_dir_all(&temp_dir);
                    }
                    if swap_report.is_none()
                        && let Some(out_path) = out
                    {
                        let _ = out_path;
                    }
                    let workbench_note = workbench_build_report.as_ref().map(|report| {
                        let skin = report
                            .plugin
                            .workbench_skin
                            .as_ref()
                            .map(|skin| {
                                let target = report
                                    .armor_override
                                    .as_ref()
                                    .map(|armor| {
                                        format!(
                                            "existing ARMO {:08X}{} in {}",
                                            armor.form_id,
                                            armor
                                                .editor_id
                                                .as_deref()
                                                .map(|id| format!(" ({id})"))
                                                .unwrap_or_default(),
                                            armor.source_plugin
                                        )
                                    })
                                    .unwrap_or_else(|| {
                                        format!("new craftable item '{}'", report.plugin.full_name)
                                    });
                                let first_person = report
                                    .first_person_male
                                    .as_deref()
                                    .map(|path| format!(", first-person '{}'", path))
                                    .unwrap_or_default();
                                format!(
                                    "{target}, slot '{}', skin '{}', {} substitution(s){first_person}",
                                    skin.attach_point_label,
                                    skin.skin_name,
                                    skin.substitutions.len()
                                )
                            })
                            .unwrap_or_default();
                        format!(
                            "workbench skin plugin {} ({skin})",
                            report.plugin_file
                        )
                    });
                    let swap_note = if let Some(note) = workbench_note {
                        note
                    } else {
                        swap_report
                            .as_ref()
                            .map(|report| {
                                format!(
                                    "{} shape(s) swapped{}",
                                    report.swapped.len(),
                                    if report.unmatched.is_empty() {
                                        String::new()
                                    } else {
                                        format!(
                                            ", unmatched selectors: {}",
                                            report.unmatched.join(", ")
                                        )
                                    }
                                )
                            })
                            .unwrap_or_else(|| "no swap performed".to_owned())
                    };
                    let human = format!(
                        "{}material swap: {}{}{}",
                        if *dry_run { "(dry-run) " } else { "" },
                        swap_note,
                        if output_nif.is_some() {
                            format!(", NIF -> {}", output_nif.as_deref().unwrap_or(""))
                        } else {
                            String::new()
                        },
                        if installed_json.is_null() {
                            String::new()
                        } else {
                            format!(
                                ", installed mod {} '{}'",
                                installed_json["id"].as_str().unwrap_or(""),
                                installed_json["name"].as_str().unwrap_or("")
                            )
                        }
                    );
                    let mut output = json_output(&serde_json::json!({
                        "dry_run": dry_run,
                        "nif": nif.display().to_string(),
                        "swap": swap_report,
                        "output_nif": output_nif,
                        "mod_build": built_zip_report,
                        "workbench": workbench,
                        "installed_mod": installed_json,
                        "library_size": library.len(),
                    }))?;
                    output.human = human;
                    Ok(output)
                }
            },
            StudioCommand::Morph {
                dir,
                set,
                preset,
                values,
                screenshot,
                width,
                height,
            } => {
                let sets =
                    slider::load_slider_sets(dir).map_err(|e| CoreError::Other(e.to_string()))?;
                let found = sets
                    .values()
                    .find(|s| s.name.eq_ignore_ascii_case(set))
                    .ok_or_else(|| CoreError::NotFound(format!("slider set '{set}' not found")))?;
                let mut explicit: std::collections::BTreeMap<String, f32> =
                    std::collections::BTreeMap::new();
                let mut preset_used: Option<String> = None;
                if let Some(preset_name) = preset {
                    let all_presets = slider::load_presets(dir);
                    let found_preset = all_presets
                        .iter()
                        .find(|p| p.name.eq_ignore_ascii_case(preset_name))
                        .ok_or_else(|| {
                            CoreError::NotFound(format!("preset '{preset_name}' not found"))
                        })?;
                    let preset_map: std::collections::BTreeMap<String, f32> = found_preset
                        .values
                        .iter()
                        .filter(|(_, _, size)| !size.eq_ignore_ascii_case("small"))
                        .map(|(name, value, _)| (name.clone(), *value))
                        .collect();
                    explicit.extend(preset_map);
                    preset_used = Some(found_preset.name.clone());
                }
                for pair in values {
                    let Some((name, value)) = pair.split_once('=') else {
                        return Err(CoreError::Invalid(format!(
                            "invalid --value '{pair}' (expected Name=Percent)"
                        ))
                        .into());
                    };
                    let value: f32 = value.parse().map_err(|_| {
                        CoreError::Invalid(format!("invalid slider value '{value}'"))
                    })?;
                    explicit.insert(name.trim().to_owned(), value);
                }
                let preset_values = explicit.clone();
                let result = morph::build_morphed(dir, found, &explicit, &preset_values)
                    .map_err(|e| CoreError::Other(e.to_string()))?;
                let screenshot_str = if let Some(path) = screenshot {
                    render::render_meshes_to_png(&result.meshes, *width, *height, path)
                        .map_err(|e| CoreError::Other(format!("render failed: {e}")))?;
                    Some(path.display().to_string())
                } else {
                    None
                };
                let human = format!(
                    "morphed '{}': {} shape(s), {} slider(s), max displacement {:.4}{}",
                    result.report.set,
                    result.report.shapes.len(),
                    result.report.sliders.len(),
                    result
                        .report
                        .shapes
                        .iter()
                        .map(|s| s.max_displacement)
                        .fold(0.0f32, f32::max),
                    screenshot_str
                        .as_ref()
                        .map(|p| format!(", screenshot {p}"))
                        .unwrap_or_default()
                );
                let mut out = json_output(&serde_json::json!({
                    "report": result.report,
                    "preset": preset_used,
                    "screenshot": screenshot_str,
                }))?;
                out.human = human;
                Ok(out)
            }
        },
        Command::Plugins { command } => {
            let store = Store::open_default()?;
            match command {
                PluginsCommand::Sync {
                    profile,
                    game_path,
                    prefix_path,
                    dry_run,
                    loot,
                    loot_masterlist,
                    loot_userlist,
                } => {
                    let loot_enabled =
                        *loot || loot_masterlist.is_some() || loot_userlist.is_some();
                    let report = plugins::sync_plugins_with_options(
                        &store,
                        profile,
                        game_path.as_deref(),
                        prefix_path.as_deref(),
                        *dry_run,
                        &plugins::PluginsSyncOptions {
                            loot: loot_enabled,
                            loot_masterlist: loot_masterlist.clone(),
                            loot_userlist: loot_userlist.clone(),
                        },
                    )?;
                    let rule_note = if report.plugin_rules_applied > 0
                        || !report.plugin_rule_warnings.is_empty()
                    {
                        format!(
                            ", {} plugin rule(s) applied{}",
                            report.plugin_rules_applied,
                            if report.plugin_rule_warnings.is_empty() {
                                String::new()
                            } else {
                                format!(
                                    ", {} warning(s): {}",
                                    report.plugin_rule_warnings.len(),
                                    report.plugin_rule_warnings.join(" | ")
                                )
                            }
                        )
                    } else {
                        String::new()
                    };
                    let loot_note = match &report.loot {
                        Some(loot) if loot.applied => format!(
                            ", LOOT applied ({} plugin(s) moved, {} constraint(s), {} warning(s)){}",
                            loot.plugins_moved,
                            loot.constraints_applied,
                            loot.warnings.len(),
                            loot.warnings
                                .first()
                                .map(|warning| format!(": {warning}"))
                                .unwrap_or_default()
                        ),
                        Some(loot) if !loot.warnings.is_empty() => {
                            format!(", LOOT skipped: {}", loot.warnings.join(" | "))
                        }
                        _ => String::new(),
                    };
                    let human = format!(
                        "{}plugins.txt {}: {} managed plugin(s), {} preserved line(s){}{}{}",
                        if report.dry_run { "(dry-run) " } else { "" },
                        report.plugins_txt,
                        report.managed.len(),
                        report.preserved.len(),
                        rule_note,
                        loot_note,
                        if report.dry_run { "" } else { " written" }
                    );
                    let mut out = json_output(&report)?;
                    out.human = human;
                    Ok(out)
                }
                PluginsCommand::Records {
                    profile,
                    plugin: plugin_name,
                    game_path,
                    prefix_path,
                    loot,
                    loot_masterlist,
                    loot_userlist,
                    filter,
                    limit,
                } => {
                    let loot_enabled =
                        *loot || loot_masterlist.is_some() || loot_userlist.is_some();
                    let index = modsmith_core::records::index_profile_plugins(
                        &store,
                        profile,
                        game_path.as_deref(),
                        prefix_path.as_deref(),
                        &plugins::PluginsSyncOptions {
                            loot: loot_enabled,
                            loot_masterlist: loot_masterlist.clone(),
                            loot_userlist: loot_userlist.clone(),
                        },
                        |_| {},
                    )?;
                    let plugin = index
                        .plugins
                        .iter()
                        .find(|candidate| candidate.name.eq_ignore_ascii_case(plugin_name))
                        .cloned()
                        .ok_or_else(|| {
                            CoreError::NotFound(format!(
                                "active plugin '{plugin_name}' not found in profile '{profile}'"
                            ))
                        })?;
                    if plugin.base_game {
                        return Err(CoreError::Invalid(format!(
                            "record browser refuses official base plugin '{}' (choose a mod plugin)",
                            plugin.name
                        ))
                        .into());
                    }
                    let all_records =
                        modsmith_core::records::list_plugin_records(Path::new(&plugin.path))?;
                    let needle = filter
                        .as_deref()
                        .map(str::trim)
                        .filter(|value| !value.is_empty())
                        .map(str::to_ascii_lowercase);
                    let matching: Vec<&modsmith_core::records::PluginRecordSummary> = all_records
                        .iter()
                        .filter(|record| {
                            let Some(needle) = &needle else {
                                return true;
                            };
                            record.signature.to_ascii_lowercase().contains(needle)
                                || record.editor_id.as_deref().is_some_and(|value| {
                                    value.to_ascii_lowercase().contains(needle)
                                })
                                || record.full_name.as_deref().is_some_and(|value| {
                                    value.to_ascii_lowercase().contains(needle)
                                })
                                || format!("{:08X}", record.raw_form_id)
                                    .to_ascii_lowercase()
                                    .contains(needle)
                                || format!("{:06X}", record.raw_form_id & 0x00FF_FFFF)
                                    .to_ascii_lowercase()
                                    .contains(needle)
                                || record.offset.to_string().contains(needle)
                        })
                        .collect();
                    let total_matching = matching.len();
                    let shown: Vec<&modsmith_core::records::PluginRecordSummary> = if *limit == 0 {
                        matching
                    } else {
                        matching.into_iter().take(*limit).collect()
                    };
                    let human_filter = filter
                        .as_deref()
                        .map(|value| format!(", {total_matching} matching '{value}'"))
                        .unwrap_or_default();
                    let mut human = format!(
                        "'{}' ({} record(s){})",
                        plugin.name,
                        all_records.len(),
                        human_filter
                    );
                    for record in &shown {
                        human.push_str(&format!(
                            "\n{} {:08X} {} @{}",
                            record.signature,
                            record.raw_form_id,
                            record
                                .editor_id
                                .as_deref()
                                .or(record.full_name.as_deref())
                                .unwrap_or(""),
                            record.offset
                        ));
                    }
                    if shown.len() < total_matching {
                        human.push_str(&format!(
                            "\n... {} more record(s); use --filter/--limit",
                            total_matching - shown.len()
                        ));
                    }
                    let data = serde_json::json!({
                        "profile": profile,
                        "plugin": plugin,
                        "total_records": all_records.len(),
                        "matching_records": total_matching,
                        "records": shown,
                        "warnings": index.warnings,
                    });
                    let mut out = json_output(&data)?;
                    out.human = human;
                    Ok(out)
                }
                PluginsCommand::Clean {
                    profile,
                    plugin: plugin_name,
                    game_path,
                    prefix_path,
                    loot,
                    loot_masterlist,
                    loot_userlist,
                    out,
                    install_mod,
                    dry_run,
                    delete_deleted_navmeshes,
                    yes,
                } => {
                    if *delete_deleted_navmeshes && !*yes {
                        return Err(CoreError::Invalid(
                            "--delete-deleted-navmeshes requires --yes: deleting NAVM records affects navmesh/NAVI links and requires manual undo/Creation Kit repair".to_owned(),
                        )
                        .into());
                    }
                    let loot_enabled =
                        *loot || loot_masterlist.is_some() || loot_userlist.is_some();
                    let index = modsmith_core::records::index_profile_plugins(
                        &store,
                        profile,
                        game_path.as_deref(),
                        prefix_path.as_deref(),
                        &plugins::PluginsSyncOptions {
                            loot: loot_enabled,
                            loot_masterlist: loot_masterlist.clone(),
                            loot_userlist: loot_userlist.clone(),
                        },
                        |_| {},
                    )?;
                    let plugin = index
                        .plugins
                        .iter()
                        .find(|candidate| candidate.name.eq_ignore_ascii_case(plugin_name))
                        .cloned()
                        .ok_or_else(|| {
                            CoreError::NotFound(format!(
                                "active plugin '{plugin_name}' not found in profile '{profile}'"
                            ))
                        })?;
                    if plugin.base_game {
                        return Err(CoreError::Invalid(format!(
                            "refusing to clean official base plugin '{}'",
                            plugin.name
                        ))
                        .into());
                    }
                    let mut itm_offsets: std::collections::HashSet<u64> = index
                        .conflicts
                        .iter()
                        .flat_map(|conflict| conflict.providers.iter())
                        .filter(|provider| provider.plugin_order == plugin.order && provider.itm)
                        .map(|provider| provider.offset)
                        .collect();
                    let udr_offsets: std::collections::HashSet<u64> = index
                        .udr_offsets
                        .get(&plugin.order)
                        .into_iter()
                        .flatten()
                        .copied()
                        .collect();
                    let deleted_navmesh_offsets: std::collections::HashSet<u64> =
                        if *delete_deleted_navmeshes {
                            index
                                .deleted_navmesh_offsets
                                .get(&plugin.order)
                                .into_iter()
                                .flatten()
                                .copied()
                                .collect()
                        } else {
                            std::collections::HashSet::new()
                        };
                    let navm_removed = deleted_navmesh_offsets.len();
                    itm_offsets.extend(deleted_navmesh_offsets.iter().copied());
                    if itm_offsets.is_empty() && udr_offsets.is_empty() {
                        return Err(CoreError::Invalid(format!(
                            "no ITM, UDR or selected deleted NAVM records found for '{}'; nothing to clean",
                            plugin.name
                        ))
                        .into());
                    }
                    if !*dry_run && out.is_none() && !*install_mod {
                        return Err(CoreError::Invalid(
                            "specify --out <path>, --install-mod, or --dry-run".to_owned(),
                        )
                        .into());
                    }
                    let temp_dir = std::env::temp_dir().join(format!(
                        "modsmith-cli-clean-{}-{}",
                        std::process::id(),
                        std::time::SystemTime::now()
                            .duration_since(std::time::UNIX_EPOCH)
                            .map(|duration| duration.as_nanos())
                            .unwrap_or(0)
                    ));
                    let result = (|| -> Result<(serde_json::Value, String), CoreError> {
                        std::fs::create_dir_all(&temp_dir)?;
                        let cleaned = temp_dir.join(&plugin.name);
                        let report = modsmith_core::records::clean_plugin_records(
                            Path::new(&plugin.path),
                            &cleaned,
                            &itm_offsets,
                            &udr_offsets,
                        )?;
                        let mut installed = serde_json::Value::Null;
                        let mut wrote_out = None;
                        if !*dry_run {
                            if let Some(out_path) = out {
                                if let Some(parent) = out_path.parent()
                                    && !parent.as_os_str().is_empty()
                                {
                                    std::fs::create_dir_all(parent).map_err(CoreError::from)?;
                                }
                                std::fs::copy(&cleaned, out_path)?;
                                wrote_out = Some(out_path.display().to_string());
                            }
                            if *install_mod {
                                let zip_path = temp_dir.join("cleaned.zip");
                                let file = std::fs::File::create(&zip_path)?;
                                let mut writer = zip::ZipWriter::new(file);
                                let options = zip::write::SimpleFileOptions::default()
                                    .compression_method(zip::CompressionMethod::Deflated);
                                writer
                                    .start_file(format!("Data/{}", plugin.name), options)
                                    .map_err(|error| {
                                        CoreError::Other(format!("zip error: {error}"))
                                    })?;
                                let mut source = std::fs::File::open(&cleaned)?;
                                std::io::copy(&mut source, &mut writer)?;
                                writer.finish().map_err(|error| {
                                    CoreError::Other(format!("zip finish error: {error}"))
                                })?;
                                let outcome = store.add_archive(
                                    &zip_path,
                                    Some(&format!("Cleaned {}", plugin.name)),
                                )?;
                                let record =
                                    store.set_category(&outcome.record.id, Some("PATCHES"))?;
                                let _ = store.enable_mod_last(profile, &record.id)?;
                                installed = serde_json::json!({
                                    "mod_id": record.id,
                                    "mod_name": record.name,
                                    "category": record.category,
                                    "enabled_last_in": profile,
                                });
                            }
                        }
                        let navm_warning = if navm_removed > 0 {
                            format!(
                                "; deleted {} deleted NAVM record(s) (navmesh-affecting: manual undo/CK/NAVI repair may be required; source untouched)",
                                navm_removed
                            )
                        } else if plugin.deleted_navmesh_count > 0 {
                            format!(
                                "; warning: {} deleted NAVM record(s) left untouched (manual CK/NAVI repair required; use --delete-deleted-navmeshes --yes to remove them)",
                                plugin.deleted_navmesh_count
                            )
                        } else {
                            String::new()
                        };
                        let itm_removed = report.removed_records.saturating_sub(navm_removed);
                        let human = format!(
                            "{}: {} ITM removed, {} UDR fixed, {} group(s) pruned, {} -> {} byte(s){}{}{}",
                            plugin.name,
                            itm_removed,
                            report.udr_fixed,
                            report.removed_groups,
                            report.bytes_before,
                            report.bytes_after,
                            wrote_out
                                .as_deref()
                                .map(|path| format!("; wrote {path}"))
                                .unwrap_or_default(),
                            navm_warning,
                            if *dry_run { " (dry-run)" } else { "" }
                        );
                        Ok((
                            serde_json::json!({
                                "profile": profile,
                                "report": report,
                                "deleted_navmesh_count": plugin.deleted_navmesh_count,
                                "removed_deleted_navmeshes": navm_removed,
                                "out": wrote_out,
                                "installed": installed,
                                "dry_run": dry_run,
                            }),
                            human,
                        ))
                    })();
                    let _ = std::fs::remove_dir_all(&temp_dir);
                    let (data, human) = result?;
                    let mut out = json_output(&data)?;
                    out.human = human;
                    Ok(out)
                }
                PluginsCommand::CleanMasters {
                    profile,
                    plugin: plugin_name,
                    game_path,
                    prefix_path,
                    loot,
                    loot_masterlist,
                    loot_userlist,
                    out,
                    install_mod,
                    dry_run,
                } => {
                    let loot_enabled =
                        *loot || loot_masterlist.is_some() || loot_userlist.is_some();
                    let index = modsmith_core::records::index_profile_plugins(
                        &store,
                        profile,
                        game_path.as_deref(),
                        prefix_path.as_deref(),
                        &plugins::PluginsSyncOptions {
                            loot: loot_enabled,
                            loot_masterlist: loot_masterlist.clone(),
                            loot_userlist: loot_userlist.clone(),
                        },
                        |_| {},
                    )?;
                    let plugin = index
                        .plugins
                        .iter()
                        .find(|candidate| candidate.name.eq_ignore_ascii_case(plugin_name))
                        .cloned()
                        .ok_or_else(|| {
                            CoreError::NotFound(format!(
                                "active plugin '{plugin_name}' not found in profile '{profile}'"
                            ))
                        })?;
                    if plugin.base_game {
                        return Err(CoreError::Invalid(format!(
                            "refusing to clean masters of official base plugin '{}'",
                            plugin.name
                        ))
                        .into());
                    }
                    if !*dry_run && out.is_none() && !*install_mod {
                        return Err(CoreError::Invalid(
                            "specify --out <path>, --install-mod, or --dry-run".to_owned(),
                        )
                        .into());
                    }
                    let mut master_paths: std::collections::BTreeMap<String, PathBuf> = index
                        .plugins
                        .iter()
                        .map(|entry| (entry.name.clone(), PathBuf::from(&entry.path)))
                        .collect();
                    if let Some(parent) = Path::new(&plugin.path).parent() {
                        for master in &plugin.masters {
                            let candidate = parent.join(master);
                            if candidate.is_file() {
                                master_paths.insert(master.clone(), candidate);
                            }
                        }
                    }
                    let temp_dir = std::env::temp_dir().join(format!(
                        "modsmith-cli-clean-masters-{}-{}",
                        std::process::id(),
                        std::time::SystemTime::now()
                            .duration_since(std::time::UNIX_EPOCH)
                            .map(|duration| duration.as_nanos())
                            .unwrap_or(0)
                    ));
                    let result = (|| -> Result<(serde_json::Value, String), CoreError> {
                        std::fs::create_dir_all(&temp_dir)?;
                        let cleaned = temp_dir.join(&plugin.name);
                        let report = plugin::clean_plugin_masters_full(
                            Path::new(&plugin.path),
                            &cleaned,
                            &master_paths,
                        )
                        .map_err(|error| CoreError::Other(error.to_string()))?;
                        let mut installed = serde_json::Value::Null;
                        let mut wrote_out = None;
                        if !*dry_run {
                            if let Some(out_path) = out {
                                if let Some(parent) = out_path.parent()
                                    && !parent.as_os_str().is_empty()
                                {
                                    std::fs::create_dir_all(parent).map_err(CoreError::from)?;
                                }
                                std::fs::copy(&cleaned, out_path)?;
                                wrote_out = Some(out_path.display().to_string());
                            }
                            if *install_mod {
                                let zip_path = temp_dir.join("clean-masters.zip");
                                let file = std::fs::File::create(&zip_path)?;
                                let mut writer = zip::ZipWriter::new(file);
                                let options = zip::write::SimpleFileOptions::default()
                                    .compression_method(zip::CompressionMethod::Deflated);
                                writer
                                    .start_file(format!("Data/{}", plugin.name), options)
                                    .map_err(|error| {
                                        CoreError::Other(format!("zip error: {error}"))
                                    })?;
                                let mut source = std::fs::File::open(&cleaned)?;
                                std::io::copy(&mut source, &mut writer)?;
                                writer.finish().map_err(|error| {
                                    CoreError::Other(format!("zip finish error: {error}"))
                                })?;
                                let outcome = store.add_archive(
                                    &zip_path,
                                    Some(&format!("Clean Masters {}", plugin.name)),
                                )?;
                                let record =
                                    store.set_category(&outcome.record.id, Some("PATCHES"))?;
                                let _ = store.enable_mod_last(profile, &record.id)?;
                                installed = serde_json::json!({
                                    "mod_id": record.id,
                                    "mod_name": record.name,
                                    "category": record.category,
                                    "enabled_last_in": profile,
                                });
                            }
                        }
                        let human = format!(
                            "{}: removed {} trailing master(s) [{}], {} remaining{}{}{}",
                            plugin.name,
                            report.removed_masters.len(),
                            report.removed_masters.join(", "),
                            report.remaining_masters.len(),
                            if report.skipped_unused_masters.is_empty() {
                                String::new()
                            } else {
                                format!(
                                    "; non-trailing unused left in place: {}",
                                    report.skipped_unused_masters.join(", ")
                                )
                            },
                            wrote_out
                                .as_deref()
                                .map(|path| format!("; wrote {path}"))
                                .unwrap_or_default(),
                            if *dry_run { " (dry-run)" } else { "" }
                        );
                        Ok((
                            serde_json::json!({
                                "profile": profile,
                                "report": report,
                                "out": wrote_out,
                                "installed": installed,
                                "dry_run": dry_run,
                            }),
                            human,
                        ))
                    })();
                    let _ = std::fs::remove_dir_all(&temp_dir);
                    let (data, human) = result?;
                    let mut out = json_output(&data)?;
                    out.human = human;
                    Ok(out)
                }
                PluginsCommand::Override {
                    profile,
                    record_key,
                    source_plugin,
                    field_sets,
                    field_deletes,
                    flags,
                    plugin_name,
                    out,
                    install_mod,
                    base_plugin,
                    game_path,
                    prefix_path,
                    loot,
                    loot_masterlist,
                    loot_userlist,
                } => {
                    if out.is_none() && !*install_mod && base_plugin.is_none() {
                        return Err(CoreError::Invalid(
                            "specify --out <path>, --install-mod, or --base-plugin <filename>"
                                .to_owned(),
                        )
                        .into());
                    }
                    let loot_enabled =
                        *loot || loot_masterlist.is_some() || loot_userlist.is_some();
                    let index = modsmith_core::records::index_profile_plugins(
                        &store,
                        profile,
                        game_path.as_deref(),
                        prefix_path.as_deref(),
                        &plugins::PluginsSyncOptions {
                            loot: loot_enabled,
                            loot_masterlist: loot_masterlist.clone(),
                            loot_userlist: loot_userlist.clone(),
                        },
                        |_| {},
                    )?;
                    let conflict = index
                        .conflicts
                        .iter()
                        .find(|conflict| conflict.key.eq_ignore_ascii_case(record_key))
                        .ok_or_else(|| {
                            CoreError::NotFound(format!("conflict record '{record_key}' not found"))
                        })?;
                    let provider = if let Some(source) = source_plugin {
                        conflict
                            .providers
                            .iter()
                            .find(|provider| provider.plugin_name.eq_ignore_ascii_case(source))
                            .ok_or_else(|| {
                                CoreError::NotFound(format!(
                                    "source plugin '{source}' does not provide record '{}'",
                                    conflict.key
                                ))
                            })?
                    } else {
                        conflict.providers.last().ok_or_else(|| {
                            CoreError::NotFound("conflict has no providers".to_owned())
                        })?
                    };
                    let source_info = index
                        .plugins
                        .iter()
                        .find(|plugin| plugin.order == provider.plugin_order)
                        .ok_or_else(|| {
                            CoreError::NotFound("source plugin not found in index".to_owned())
                        })?;
                    let source_path = PathBuf::from(&source_info.path);
                    let raw =
                        modsmith_core::records::read_raw_record(&source_path, provider.offset)?;
                    let mut field_values: Vec<plugin::OverrideField> = raw
                        .fields
                        .iter()
                        .map(|field| plugin::OverrideField {
                            signature: field.signature.clone(),
                            data: field.data.clone(),
                        })
                        .collect();
                    for spec in field_sets {
                        let (signature, data) = parse_cli_override_field_spec(spec)?;
                        if let Some(existing) = field_values
                            .iter_mut()
                            .find(|field| field.signature == signature)
                        {
                            existing.data = data;
                        } else {
                            field_values.push(plugin::OverrideField { signature, data });
                        }
                    }
                    for signature in field_deletes {
                        let trimmed = signature.trim();
                        if trimmed.len() != 4
                            || !trimmed.is_ascii()
                            || !trimmed.bytes().all(|byte| (0x20..=0x7E).contains(&byte))
                        {
                            return Err(CoreError::Invalid(format!(
                                "invalid --delete signature '{signature}'"
                            ))
                            .into());
                        }
                        field_values.retain(|field| field.signature != trimmed);
                    }
                    let flag_value = if let Some(raw_flags) = flags {
                        let trimmed = raw_flags
                            .trim()
                            .trim_start_matches("0x")
                            .trim_start_matches("0X");
                        u32::from_str_radix(trimmed, 16).map_err(|_| {
                            CoreError::Invalid(format!(
                                "invalid --flags '{raw_flags}' (expected hex)"
                            ))
                        })?
                    } else {
                        raw.flags
                    };
                    let owner = conflict.key.split(':').next().unwrap_or("Record");
                    let plugin_name = if let Some(name) = plugin_name {
                        clean_cli_plugin_name(name)?.to_owned()
                    } else {
                        default_override_plugin_name(owner)
                    };
                    let temp_dir = std::env::temp_dir().join(format!(
                        "modsmith-cli-override-{}-{}",
                        std::process::id(),
                        std::time::SystemTime::now()
                            .duration_since(std::time::UNIX_EPOCH)
                            .map(|duration| duration.as_nanos())
                            .unwrap_or(0)
                    ));
                    let result = (|| -> Result<(serde_json::Value, String), CoreError> {
                        std::fs::create_dir_all(&temp_dir)?;
                        let plugin_temp = temp_dir.join(&plugin_name);
                        let report = plugin::write_record_override_plugin(
                            &source_path,
                            provider.offset,
                            &plugin_temp,
                            flag_value,
                            &field_values,
                            Some("ModSmith CLI"),
                        )
                        .map_err(|error| CoreError::Other(error.to_string()))?;
                        let mut wrote_out = None;
                        if let Some(out_path) = out {
                            if let Some(parent) = out_path.parent()
                                && !parent.as_os_str().is_empty()
                            {
                                std::fs::create_dir_all(parent).map_err(CoreError::from)?;
                            }
                            std::fs::copy(&plugin_temp, out_path)?;
                            wrote_out = Some(out_path.display().to_string());
                        }
                        let mut installed = serde_json::Value::Null;
                        if *install_mod {
                            let zip_path = temp_dir.join("override.zip");
                            let file = std::fs::File::create(&zip_path)?;
                            let mut writer = zip::ZipWriter::new(file);
                            let options = zip::write::SimpleFileOptions::default()
                                .compression_method(zip::CompressionMethod::Deflated);
                            writer
                                .start_file(format!("Data/{plugin_name}"), options)
                                .map_err(|error| CoreError::Other(format!("zip error: {error}")))?;
                            let mut source = std::fs::File::open(&plugin_temp)?;
                            std::io::copy(&mut source, &mut writer)?;
                            writer.finish().map_err(|error| {
                                CoreError::Other(format!("zip finish error: {error}"))
                            })?;
                            let outcome = store
                                .add_archive(&zip_path, Some(&format!("Override {plugin_name}")))?;
                            let record = store.set_category(&outcome.record.id, Some("PATCHES"))?;
                            let _ = store.enable_mod_last(profile, &record.id)?;
                            installed = serde_json::json!({
                                "mod_id": record.id,
                                "mod_name": record.name,
                                "category": record.category,
                                "enabled_last_in": profile,
                            });
                        }
                        let mut base_report = serde_json::Value::Null;
                        if let Some(base_plugin_name) = base_plugin {
                            let base_plugin_name = clean_cli_plugin_name(base_plugin_name)?;
                            let base_record = store
                                .list_mods()?
                                .into_iter()
                                .find(|record| {
                                    record
                                        .name
                                        .eq_ignore_ascii_case(&format!("Base {base_plugin_name}"))
                                        && record.files.iter().any(|file| {
                                            file.path.eq_ignore_ascii_case(base_plugin_name)
                                        })
                                })
                                .ok_or_else(|| {
                                    CoreError::NotFound(format!(
                                        "base mod 'Base {base_plugin_name}' with Data/{base_plugin_name} not found"
                                    ))
                                })?;
                            let base_path =
                                store.mod_content_path(&base_record.id, base_plugin_name);
                            if !base_path.is_file() {
                                return Err(CoreError::NotFound(format!(
                                    "base plugin file {} not found",
                                    base_path.display()
                                )));
                            }
                            let working = temp_dir.join(format!("base-{base_plugin_name}"));
                            std::fs::copy(&base_path, &working)?;
                            let appended = plugin::append_record_override_plugin(
                                &working,
                                &source_path,
                                provider.offset,
                                flag_value,
                                &field_values,
                                Some("ModSmith CLI"),
                            )
                            .map_err(|error| CoreError::Other(error.to_string()))?;
                            let bytes = std::fs::read(&working)?;
                            let updated =
                                store.write_mod_file(&base_record.id, base_plugin_name, &bytes)?;
                            base_report = serde_json::json!({
                                "mod_id": updated.id,
                                "mod_name": updated.name,
                                "plugin": base_plugin_name,
                                "replaced": appended.replaced,
                                "total_records": appended.total_records,
                                "bytes": appended.bytes,
                            });
                        }
                        let human = format!(
                            "override record {} from '{}' ({} field(s), flags 0x{:08X}){}{}{}",
                            conflict.key,
                            provider.plugin_name,
                            report.field_count,
                            flag_value,
                            wrote_out
                                .as_deref()
                                .map(|path| format!("; wrote {path}"))
                                .unwrap_or_default(),
                            if *install_mod {
                                format!("; installed store mod {}", installed["mod_id"])
                            } else {
                                String::new()
                            },
                            if base_plugin.is_some() {
                                format!(
                                    "; updated base mod {} ({} record(s))",
                                    base_report["mod_id"], base_report["total_records"]
                                )
                            } else {
                                String::new()
                            }
                        );
                        Ok((
                            serde_json::json!({
                                "profile": profile,
                                "conflict_key": conflict.key,
                                "source_plugin": provider.plugin_name,
                                "plugin_name": plugin_name,
                                "flags": flag_value,
                                "field_count": field_values.len(),
                                "report": report,
                                "out": wrote_out,
                                "installed": installed,
                                "base": base_report,
                            }),
                            human,
                        ))
                    })();
                    let _ = std::fs::remove_dir_all(&temp_dir);
                    let (data, human) = result?;
                    let mut out = json_output(&data)?;
                    out.human = human;
                    Ok(out)
                }
                PluginsCommand::NewRecord {
                    profile,
                    base_plugin,
                    signature,
                    editor_id,
                    field_sets,
                    flags,
                } => {
                    let base_plugin_name = clean_cli_plugin_name(base_plugin)?;
                    let mut fields: Vec<plugin::OverrideField> = Vec::new();
                    for spec in field_sets {
                        let (field_signature, data) = parse_cli_override_field_spec(spec)?;
                        fields.push(plugin::OverrideField {
                            signature: field_signature,
                            data,
                        });
                    }
                    let flag_value = if let Some(raw_flags) = flags {
                        let trimmed = raw_flags
                            .trim()
                            .trim_start_matches("0x")
                            .trim_start_matches("0X");
                        u32::from_str_radix(trimmed, 16).map_err(|_| {
                            CoreError::Invalid(format!(
                                "invalid --flags '{raw_flags}' (expected hex)"
                            ))
                        })?
                    } else {
                        0
                    };
                    let base_record = store
                        .list_mods()?
                        .into_iter()
                        .find(|record| {
                            record
                                .name
                                .eq_ignore_ascii_case(&format!("Base {base_plugin_name}"))
                                && record.files.iter().any(|file| {
                                    file.path.eq_ignore_ascii_case(base_plugin_name)
                                })
                        })
                        .ok_or_else(|| {
                            CoreError::NotFound(format!(
                                "base mod 'Base {base_plugin_name}' with Data/{base_plugin_name} not found"
                            ))
                        })?;
                    let temp_dir = std::env::temp_dir().join(format!(
                        "modsmith-cli-new-record-{}-{}",
                        std::process::id(),
                        std::time::SystemTime::now()
                            .duration_since(std::time::UNIX_EPOCH)
                            .map(|duration| duration.as_nanos())
                            .unwrap_or(0)
                    ));
                    let result = (|| -> Result<(serde_json::Value, String), CoreError> {
                        std::fs::create_dir_all(&temp_dir)?;
                        let base_path = store.mod_content_path(&base_record.id, base_plugin_name);
                        if !base_path.is_file() {
                            return Err(CoreError::NotFound(format!(
                                "base plugin file {} not found",
                                base_path.display()
                            )));
                        }
                        let working = temp_dir.join(base_plugin_name);
                        std::fs::copy(&base_path, &working)?;
                        let report = plugin::write_new_record_to_plugin(
                            &working,
                            signature,
                            editor_id.as_deref(),
                            flag_value,
                            &fields,
                            Some("ModSmith CLI"),
                        )
                        .map_err(|error| CoreError::Other(error.to_string()))?;
                        let bytes = std::fs::read(&working)?;
                        let updated =
                            store.write_mod_file(&base_record.id, base_plugin_name, &bytes)?;
                        let human = format!(
                            "created new record {} {:08X} '{}' in base mod {} '{}' ({} record(s) total); run Deploy + Sync Plugins",
                            report.signature,
                            report.form_id,
                            editor_id.as_deref().unwrap_or("-"),
                            updated.id,
                            updated.name,
                            report.total_records
                        );
                        Ok((
                            serde_json::json!({
                                "profile": profile,
                                "base_mod_id": updated.id,
                                "base_mod_name": updated.name,
                                "base_plugin": base_plugin_name,
                                "signature": report.signature,
                                "form_id": report.form_id,
                                "field_count": report.field_count,
                                "total_records": report.total_records,
                                "report": report,
                            }),
                            human,
                        ))
                    })();
                    let _ = std::fs::remove_dir_all(&temp_dir);
                    let (data, human) = result?;
                    let mut out = json_output(&data)?;
                    out.human = human;
                    Ok(out)
                }
                PluginsCommand::Conflicts {
                    profile,
                    game_path,
                    prefix_path,
                    loot,
                    loot_masterlist,
                    loot_userlist,
                    filter,
                    limit,
                } => {
                    let loot_enabled =
                        *loot || loot_masterlist.is_some() || loot_userlist.is_some();
                    let index = modsmith_core::records::index_profile_plugins(
                        &store,
                        profile,
                        game_path.as_deref(),
                        prefix_path.as_deref(),
                        &plugins::PluginsSyncOptions {
                            loot: loot_enabled,
                            loot_masterlist: loot_masterlist.clone(),
                            loot_userlist: loot_userlist.clone(),
                        },
                        |_| {},
                    )?;
                    let needle = filter
                        .as_deref()
                        .map(|value| value.trim().to_ascii_lowercase())
                        .filter(|value| !value.is_empty());
                    let matches: Vec<&modsmith_core::records::ConflictRecord> = index
                        .conflicts
                        .iter()
                        .filter(|conflict| {
                            let Some(needle) = &needle else {
                                return true;
                            };
                            conflict.key.to_ascii_lowercase().contains(needle)
                                || conflict.signature.to_ascii_lowercase().contains(needle)
                                || conflict.editor_id.as_deref().is_some_and(|value| {
                                    value.to_ascii_lowercase().contains(needle)
                                })
                                || conflict.full_name.as_deref().is_some_and(|value| {
                                    value.to_ascii_lowercase().contains(needle)
                                })
                                || conflict.providers.iter().any(|provider| {
                                    provider.plugin_name.to_ascii_lowercase().contains(needle)
                                })
                        })
                        .collect();
                    let total_matches = matches.len();
                    let shown: Vec<&modsmith_core::records::ConflictRecord> = if *limit == 0 {
                        matches
                    } else {
                        matches.into_iter().take(*limit).collect()
                    };
                    let mut human = format!(
                        "{} active plugin(s), {} record(s) scanned, {} conflict(s){}",
                        index.plugins.len(),
                        index.scanned_records,
                        total_matches,
                        filter
                            .as_deref()
                            .map(|value| format!(" matching '{value}'"))
                            .unwrap_or_default()
                    );
                    for conflict in &shown {
                        let label = conflict
                            .editor_id
                            .as_deref()
                            .or(conflict.full_name.as_deref())
                            .unwrap_or("(no name)");
                        let winner = conflict
                            .providers
                            .last()
                            .map(|provider| provider.plugin_name.as_str())
                            .unwrap_or("?");
                        human.push_str(&format!(
                            "\n{} {} {}  [{} provider(s), winner: {}]",
                            conflict.signature,
                            conflict.key,
                            label,
                            conflict.providers.len(),
                            winner
                        ));
                    }
                    if shown.len() < total_matches {
                        human.push_str(&format!(
                            "\n... {} more conflict(s); use --filter/--limit",
                            total_matches - shown.len()
                        ));
                    }
                    let data = serde_json::json!({
                        "profile": index.profile,
                        "plugins": index.plugins,
                        "scanned_records": index.scanned_records,
                        "total_conflicts": index.conflicts.len(),
                        "matching_conflicts": total_matches,
                        "conflicts": shown,
                        "warnings": index.warnings,
                    });
                    let mut out = json_output(&data)?;
                    out.human = human;
                    Ok(out)
                }
            }
        }
        Command::Nxm { command } => match command {
            NxmCommand::Handle { url, profile } => {
                let store = Store::open_default()?;
                let value = nxm::handle_nxm(&store, url, profile.as_deref())?;
                let human = serde_json::to_string_pretty(&value).unwrap_or_default();
                Ok(Output { data: value, human })
            }
        },
        Command::Status { game_path } => {
            let store = Store::open_default()?;
            let games = games::detect_all(game_path.as_deref())?;
            let profiles = store.list_profiles()?;
            let manifests = deploy::list_manifests(&store)?;
            let human = format!(
                "games: {}\nprofiles: {}\ndeploys: {}",
                games.len(),
                profiles.len(),
                manifests.len()
            );
            Ok(Output {
                data: serde_json::json!({
                    "games": games,
                    "profiles": profiles,
                    "deploys": manifests,
                }),
                human,
            })
        }
    }
}
