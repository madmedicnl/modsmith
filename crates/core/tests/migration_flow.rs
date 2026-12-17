use std::fs;
use std::path::Path;

use modsmith_core::collections::load_collection_state;
use modsmith_core::error::Error;
use modsmith_core::migration::{
    ManagerImportOptions, import_mo2_profile, import_vortex_profile,
};
use modsmith_core::store::Store;

fn write_file(path: &Path, content: &[u8]) {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).unwrap();
    }
    fs::write(path, content).unwrap();
}

fn sample_mo2_instance(root: &Path) {
    write_file(
        &root.join("categories.dat"),
        b"5|Clothing|0\n9|Gameplay|0\n45|Home/Settlement|43\n",
    );
    write_file(
        &root.join("nexuscatmap.dat"),
        b"-1|Clothing|9\n-1|Crafting - Home/Settlement|45\n-1|Armour|5\n",
    );
    let mods = root.join("mods");
    // Alpha: standard Data-layout mod with Nexus metadata.
    write_file(&mods.join("Alpha/Textures/alpha.dds"), b"alpha-tex");
    write_file(&mods.join("Alpha/alpha.esp"), b"alpha-esp");
    write_file(
        &mods.join("Alpha/meta.ini"),
        b"[General]\ngameName=Fallout4\nmodid=123\ninstallationFile=alpha.zip\ncategory=\"-1,\"\nnexusCategory=45\n\n[installedFiles]\nsize=1\n1\\modid=123\n1\\fileid=456\n",
    );
    // Beta: mixed Data + game-root via RootBuilder root/, plus excluded fomod/meta.
    write_file(&mods.join("Beta/Data/Meshes/beta.nif"), b"beta-nif");
    write_file(&mods.join("Beta/beta.esp"), b"beta-esp");
    write_file(&mods.join("Beta/root/f4se_loader.exe"), b"loader");
    write_file(&mods.join("Beta/root/Plugins/loader.dll"), b"loader-dll");
    write_file(&mods.join("Beta/fomod/ModuleConfig.xml"), b"<config/>");
    write_file(
        &mods.join("Beta/meta.ini"),
        b"[General]\ngameName=Fallout4\ncategory=\"9,\"\nnexusCategory=9\n",
    );
    // Gamma: disabled mod with MO2 category only (fallback when Nexus is absent).
    write_file(&mods.join("Gamma/Meshes/gamma.nif"), b"gamma-nif");
    write_file(
        &mods.join("Gamma/meta.ini"),
        b"[General]\ngameName=Fallout4\ncategory=\"5,\"\n",
    );

    let profile = root.join("profiles/Default");
    write_file(
        &profile.join("modlist.txt"),
        b"# MO2\n+Alpha\n-Gamma\n+Beta\n+MissingMod\n*Unmanaged: Something\n*Creation Club: ccTest\n*DLC: Automatron\n",
    );
    write_file(&profile.join("plugins.txt"), b"*Alpha.esp\nBeta.esp\n");
    write_file(&profile.join("loadorder.txt"), b"Alpha.esp\nBeta.esp\n");
    write_file(
        &profile.join("fallout4custom.ini"),
        b"[General]\nMO2ImportTest=1\n",
    );
}

#[test]
fn mo2_profile_import_restores_order_mods_plugins_and_ini_tweaks() {
    let tmp = tempfile::tempdir().unwrap();
    let instance = tmp.path().join("mo2-fallout4");
    sample_mo2_instance(&instance);
    let store = Store::open(tmp.path().join("store")).unwrap();

    let dry = import_mo2_profile(
        &store,
        &instance,
        &ManagerImportOptions {
            dry_run: true,
            ..Default::default()
        },
    )
    .unwrap();
    assert!(dry.dry_run);
    assert_eq!(dry.source, "mo2");
    assert_eq!(dry.game, "fo4");
    assert_eq!(dry.source_profile, "Default");
    assert_eq!(dry.profile, "Default");
    assert_eq!(dry.mods_total, 3);
    assert_eq!(dry.mods_enabled, 2);
    assert_eq!(dry.mods_skipped_missing, 1);
    assert_eq!(dry.plugins_ordered, 2);
    assert_eq!(dry.plugins_enabled, 1);
    assert!(dry.warnings.iter().any(|w| w.contains("MissingMod")));
    assert!(dry.warnings.iter().any(|w| w.contains("unmanaged")));
    assert_eq!(dry.categories_assigned, 3);
    assert_eq!(dry.categories_uncategorized, 0);
    assert!(dry.category_aliases.iter().any(|a| {
        a.source == "nexus"
            && a.alias == "Crafting - Home/Settlement"
            && a.target == "WORLD CHANGES"
            && a.mods == 1
    }));
    // Nexus category takes precedence over the differently numbered MO2 internal category.
    assert!(dry.category_aliases.iter().any(|a| {
        a.source == "nexus" && a.alias == "Clothing" && a.target == "OUTFITS & APPEARANCE"
    }));
    assert!(dry.category_aliases.iter().any(|a| {
        a.source == "mo2" && a.alias == "Clothing" && a.target == "OUTFITS & APPEARANCE"
    }));
    assert_eq!(dry.category_assignments.len(), 3);
    assert!(store.list_profiles().unwrap().is_empty());
    assert!(store.list_mods().unwrap().is_empty());

    let prefix = tmp.path().join("prefix");
    let ini_dir = prefix.join("drive_c/users/steamuser/Documents/My Games/Fallout4");
    fs::create_dir_all(&ini_dir).unwrap();
    fs::write(ini_dir.join("Fallout4Custom.ini"), b"[General]\nOld=1\n").unwrap();
    let report = import_mo2_profile(
        &store,
        &instance,
        &ManagerImportOptions {
            prefix_path: Some(&prefix),
            ..Default::default()
        },
    )
    .unwrap();
    assert!(!report.dry_run);
    assert_eq!(report.mods_imported, 3); // Alpha, Beta and disabled Gamma in store
    assert_eq!(report.mods_enabled, 2);
    assert_eq!(report.ini_tweaks_applied.len(), 1);
    let ini_text = fs::read_to_string(ini_dir.join("Fallout4Custom.ini")).unwrap();
    assert!(ini_text.contains("MO2ImportTest=1"));

    let profile = store.load_profile("Default").unwrap();
    assert_eq!(profile.game, "fo4");
    assert_eq!(profile.mods.len(), 2);
    // MO2 top = highest priority; ModSmith profile.mods is low→high, so Beta
    // (lower in MO2) comes before Alpha (higher in MO2).
    let names: Vec<String> = profile
        .mods
        .iter()
        .map(|id| store.load_mod(id).unwrap().name)
        .collect();
    assert_eq!(names, vec!["Beta".to_owned(), "Alpha".to_owned()]);

    let alpha_id = profile
        .mods
        .iter()
        .find(|id| store.load_mod(id).unwrap().name == "Alpha")
        .unwrap();
    let alpha = store.load_mod(alpha_id).unwrap();
    assert_eq!(alpha.game.as_deref(), Some("fo4"));
    assert_eq!(alpha.category.as_deref(), Some("WORLD CHANGES"));
    assert_eq!(alpha.nexus_category.as_deref(), Some("Crafting - Home/Settlement"));
    let nexus = alpha.nexus.as_ref().unwrap();
    assert_eq!(nexus.mod_id, 123);
    assert_eq!(nexus.file_id, 456);
    assert_eq!(nexus.file_name.as_deref(), Some("alpha.zip"));
    assert!(alpha.files.iter().all(|f| !f.path.eq_ignore_ascii_case("meta.ini")));
    assert_eq!(
        fs::read(store.mod_content_path(alpha_id, "Textures/alpha.dds")).unwrap(),
        b"alpha-tex"
    );

    let beta_id = profile
        .mods
        .iter()
        .find(|id| store.load_mod(id).unwrap().name == "Beta")
        .unwrap();
    let beta = store.load_mod(beta_id).unwrap();
    assert_eq!(beta.category.as_deref(), Some("OUTFITS & APPEARANCE"));
    assert_eq!(beta.nexus_category.as_deref(), Some("Clothing"));
    assert!(beta.files.iter().all(|f| !f.path.to_ascii_lowercase().contains("fomod")));
    assert!(beta.files.iter().all(|f| f.path != "meta.ini"));
    let mesh = beta.files.iter().find(|f| f.path == "Meshes/beta.nif").unwrap();
    assert_eq!(mesh.root.as_deref(), Some("data"));
    assert_eq!(mesh.source_path.as_deref(), Some("Data/Meshes/beta.nif"));
    let loader = beta.files.iter().find(|f| f.path == "f4se_loader.exe").unwrap();
    assert_eq!(loader.root.as_deref(), Some("game"));
    let plugin_dll = beta.files.iter().find(|f| f.path == "Plugins/loader.dll").unwrap();
    assert_eq!(plugin_dll.root.as_deref(), Some("game"));
    assert_eq!(beta.files.iter().filter(|f| f.path == "beta.esp").count(), 1);
    assert!(beta.source.starts_with("mo2:"));

    // Disabled Gamma is copied into the store but not enabled in the profile.
    let all_mods = store.list_mods().unwrap();
    assert_eq!(all_mods.len(), 3);
    let gamma = all_mods.iter().find(|m| m.name == "Gamma").unwrap();
    assert_eq!(gamma.category.as_deref(), Some("OUTFITS & APPEARANCE"));
    assert!(!profile.mods.contains(&gamma.id));

    let state = load_collection_state(&store, "Default").unwrap().unwrap();
    assert_eq!(state.slug, "mo2-import");
    let plugin_names: Vec<(&str, bool)> = state
        .manifest
        .plugins
        .iter()
        .map(|p| (p.name.as_str(), p.enabled))
        .collect();
    assert_eq!(
        plugin_names,
        vec![("Alpha.esp", true), ("Beta.esp", false)]
    );
    assert_eq!(state.ini_tweaks.len(), 1);

    // Existing profile requires --yes; --enabled-only skips disabled mods.
    assert!(matches!(
        import_mo2_profile(&store, &instance, &ManagerImportOptions::default()),
        Err(Error::Conflict(_))
    ));
    let enabled_only = import_mo2_profile(
        &store,
        &instance,
        &ManagerImportOptions {
            name: Some("mo2enabled"),
            include_disabled: false,
            apply_ini_tweaks: false,
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(enabled_only.mods_total, 2);
    assert_eq!(enabled_only.mods_skipped_disabled, 1);
    assert_eq!(enabled_only.mods_reused, 2);
    assert_eq!(store.load_profile("mo2enabled").unwrap().mods.len(), 2);
}

#[test]
fn mo2_cp2077_import_derives_archive_load_order_from_priority() {
    let tmp = tempfile::tempdir().unwrap();
    let instance = tmp.path().join("mo2-cyberpunk2077");
    write_file(
        &instance.join("mods/HighPriority/archive/pc/mod/high.archive"),
        b"high",
    );
    write_file(
        &instance.join("mods/LowPriority/archive/pc/mod/low.archive"),
        b"low",
    );
    write_file(
        &instance.join("profiles/Default/modlist.txt"),
        b"+HighPriority\n+LowPriority\n-CTA Cached\n",
    );
    write_file(
        &instance.join("mods/CTA Cached/archive/pc/mod/cta.archive"),
        b"cta",
    );
    let store = Store::open(tmp.path().join("store")).unwrap();
    let report = import_mo2_profile(
        &store,
        &instance,
        &ManagerImportOptions {
            include_disabled: false,
            apply_ini_tweaks: false,
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(report.game, "cp2077");
    assert_eq!(report.mods_imported, 2);
    assert_eq!(report.file_load_orders, vec!["cyberpunk2077-archive".to_owned()]);
    let profile = store.load_profile("Default").unwrap();
    // MO2 top priority HighPriority is last in ModSmith (wins same-file deploy).
    let names: Vec<String> = profile
        .mods
        .iter()
        .map(|id| store.load_mod(id).unwrap().name)
        .collect();
    assert_eq!(names, vec!["LowPriority".to_owned(), "HighPriority".to_owned()]);
    let state = load_collection_state(&store, "Default").unwrap().unwrap();
    let order = &state.file_load_orders[0];
    assert_eq!(order.id, "cyberpunk2077-archive");
    // CP2077 archive modlist order: first-listed wins, so high priority first.
    let archives: Vec<&str> = order.entries.iter().map(|e| e.id.as_str()).collect();
    assert_eq!(archives, vec!["high.archive", "low.archive"]);
}

fn vortex_fixture(root: &Path) -> (std::path::PathBuf, std::path::PathBuf) {
    let staging = root.join("vortex-staging");
    write_file(
        &staging.join("ModA/archive/pc/mod/a.archive"),
        b"archive-a",
    );
    write_file(&staging.join("ModA/r6/scripts/a.reds"), b"reds-a");
    write_file(&staging.join("ModA/meta.ini"), b"[General]\n");
    write_file(
        &staging.join("ModB/archive/pc/mod/b.archive"),
        b"archive-b",
    );
    write_file(
        &staging.join("ModC/archive/pc/mod/c.archive"),
        b"archive-c",
    );
    let state_path = root.join("state.json");
    let state = serde_json::json!({
        "settings": {"mods": {"installPath": {"cyberpunk2077": staging.display().to_string()}}},
        "persistent": {
            "profiles": {
                "profA": {
                    "id": "profA",
                    "gameId": "cyberpunk2077",
                    "name": "Default",
                    "modState": {
                        "modA": {"enabled": true},
                        "modB": {"enabled": true},
                        "modC": {"enabled": false}
                    }
                }
            },
            "mods": {
                "cyberpunk2077": {
                    "modA": {
                        "id": "modA",
                        "name": "Vortex A",
                        "type": "mod",
                        "state": "installed",
                        "installationPath": "ModA",
                        "attributes": {"modId": 111, "fileId": 222, "fileName": "a.zip"}
                    },
                    "modB": {
                        "id": "modB",
                        "name": "Vortex B",
                        "type": "mod",
                        "state": "installed",
                        "installationPath": "ModB",
                        "attributes": {}
                    },
                    "modC": {
                        "id": "modC",
                        "name": "Vortex C",
                        "type": "mod",
                        "state": "installed",
                        "installationPath": "ModC",
                        "attributes": {}
                    },
                    "collectionStub": {
                        "id": "collectionStub",
                        "name": "Collection",
                        "type": "collection",
                        "installationPath": "collectionStub"
                    }
                }
            },
            "loadOrder": {
                "profA": [
                    {"id": "b.archive", "name": "b.archive", "enabled": true, "modId": "modB"},
                    {"id": "a.archive", "name": "a.archive", "enabled": true, "modId": "modA"}
                ]
            }
        }
    });
    fs::write(&state_path, serde_json::to_vec_pretty(&state).unwrap()).unwrap();
    (state_path, staging)
}

#[test]
fn vortex_json_state_import_restores_mods_and_cp2077_archive_order() {
    let tmp = tempfile::tempdir().unwrap();
    let (state_path, staging) = vortex_fixture(tmp.path());
    let store = Store::open(tmp.path().join("store")).unwrap();
    let dry = import_vortex_profile(
        &store,
        &state_path,
        &ManagerImportOptions {
            dry_run: true,
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(dry.source, "vortex");
    assert_eq!(dry.game, "cp2077");
    assert_eq!(dry.source_profile, "Default");
    assert_eq!(dry.mods_total, 3);
    assert_eq!(dry.mods_enabled, 2);
    assert_eq!(dry.file_load_orders, vec!["cyberpunk2077-archive".to_owned()]);
    assert!(dry.warnings.iter().any(|w| w.contains("collection")));
    assert!(store.list_profiles().unwrap().is_empty());

    let report = import_vortex_profile(
        &store,
        &state_path,
        &ManagerImportOptions {
            apply_ini_tweaks: false,
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(report.mods_imported, 3);
    assert_eq!(report.mods_enabled, 2);
    let profile = store.load_profile("Default").unwrap();
    let names: Vec<String> = profile
        .mods
        .iter()
        .map(|id| store.load_mod(id).unwrap().name)
        .collect();
    assert_eq!(names, vec!["Vortex A".to_owned(), "Vortex B".to_owned()]);
    let a_id = profile.mods[0].clone();
    let a = store.load_mod(&a_id).unwrap();
    assert_eq!(a.nexus.as_ref().unwrap().mod_id, 111);
    assert_eq!(a.nexus.as_ref().unwrap().file_id, 222);
    assert_eq!(
        fs::read(store.mod_content_path(&a_id, "archive/pc/mod/a.archive")).unwrap(),
        b"archive-a"
    );
    assert!(a.files.iter().all(|f| f.path != "meta.ini"));
    let state = load_collection_state(&store, "Default").unwrap().unwrap();
    let order = &state.file_load_orders[0];
    let entries: Vec<&str> = order.entries.iter().map(|e| e.id.as_str()).collect();
    assert_eq!(entries, vec!["b.archive", "a.archive"]);
    assert_eq!(state.slug, "vortex-import");
    // Staging directory is never touched and can also be passed explicitly.
    assert!(staging.join("ModA/archive/pc/mod/a.archive").is_file());
    let renamed = import_vortex_profile(
        &store,
        &state_path,
        &ManagerImportOptions {
            name: Some("vortexcopy"),
            staging: Some(&staging),
            apply_ini_tweaks: false,
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(renamed.mods_reused, 3);
    assert_eq!(store.load_profile("vortexcopy").unwrap().mods.len(), 2);
}

#[test]
fn vortex_fo4_state_import_restores_plugin_order_and_ini_tweaks() {
    let tmp = tempfile::tempdir().unwrap();
    let staging = tmp.path().join("staging");
    write_file(&staging.join("PluginMod/Alpha.esp"), b"alpha");
    write_file(&staging.join("PluginMod/Beta.esp"), b"beta");
    write_file(
        &staging.join("PluginMod/INI Tweaks/Req [Fallout4Custom].ini"),
        b"[General]\nVortexTweak=1\n",
    );
    let state = serde_json::json!({
        "settings": {"mods": {"installPath": {"fallout4": staging.display().to_string()}}},
        "loadOrder": {
            "beta.esp": {"name": "Beta.esp", "enabled": false, "loadOrder": 1},
            "alpha.esp": {"name": "Alpha.esp", "enabled": true, "loadOrder": 0}
        },
        "persistent": {
            "profiles": {
                "fo4prof": {
                    "id": "fo4prof",
                    "gameId": "fallout4",
                    "name": "My Fallout",
                    "modState": {"pluginmod": {"enabled": true}}
                }
            },
            "mods": {
                "fallout4": {
                    "pluginmod": {
                        "id": "pluginmod",
                        "name": "Plugin Mod",
                        "type": "mod",
                        "state": "installed",
                        "installationPath": "PluginMod",
                        "enabledINITweaks": ["Req [Fallout4Custom].ini"],
                        "attributes": {}
                    }
                }
            }
        }
    });
    let state_path = tmp.path().join("vortex-fo4.json");
    fs::write(&state_path, serde_json::to_vec_pretty(&state).unwrap()).unwrap();
    let store = Store::open(tmp.path().join("store")).unwrap();
    let prefix = tmp.path().join("prefix");
    let ini_dir = prefix.join("drive_c/users/steamuser/Documents/My Games/Fallout4");
    fs::create_dir_all(&ini_dir).unwrap();
    let report = import_vortex_profile(
        &store,
        &state_path,
        &ManagerImportOptions {
            prefix_path: Some(&prefix),
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(report.game, "fo4");
    assert_eq!(report.profile, "My_Fallout");
    assert_eq!(report.plugins_ordered, 2);
    assert_eq!(report.plugins_enabled, 1);
    assert_eq!(report.ini_tweaks_applied.len(), 1);
    let ini_text = fs::read_to_string(ini_dir.join("Fallout4Custom.ini")).unwrap();
    assert!(ini_text.contains("VortexTweak=1"));
    let state = load_collection_state(&store, "My_Fallout").unwrap().unwrap();
    let plugin_names: Vec<(&str, bool)> = state
        .manifest
        .plugins
        .iter()
        .map(|p| (p.name.as_str(), p.enabled))
        .collect();
    assert_eq!(
        plugin_names,
        vec![("Alpha.esp", true), ("Beta.esp", false)]
    );
    let profile = store.load_profile("My_Fallout").unwrap();
    let record = store.load_mod(&profile.mods[0]).unwrap();
    assert_eq!(record.name, "Plugin Mod");
    assert_eq!(
        fs::read(store.mod_content_path(&record.id, "Alpha.esp")).unwrap(),
        b"alpha"
    );
}
