use std::fs::File;
use std::io::Write;
use std::path::Path;

use modsmith_core::collections::{
    CollectionFileLoadOrder, CollectionInfo, CollectionLoadOrderEntry, CollectionManifest,
    CollectionState, load_collection_state,
};
use modsmith_core::error::Error;
use modsmith_core::portability::{
    ImportProfileOptions, PORTABLE_PROFILE_KIND, PORTABLE_PROFILE_SCHEMA, export_profile,
    import_profile,
};
use modsmith_core::store::Store;

fn make_zip(path: &Path, entries: &[(&str, &[u8])]) {
    let file = File::create(path).unwrap();
    let mut writer = zip::ZipWriter::new(file);
    let options = zip::write::SimpleFileOptions::default()
        .compression_method(zip::CompressionMethod::Deflated);
    for (name, content) in entries {
        writer.start_file(*name, options).unwrap();
        writer.write_all(content).unwrap();
    }
    writer.finish().unwrap();
}

fn sample_store(root: &Path) -> (Store, String, String, String) {
    let store = Store::open(root).unwrap();
    let tmp = root.join("archives");
    std::fs::create_dir_all(&tmp).unwrap();
    let a = tmp.join("a.zip");
    make_zip(
        &a,
        &[
            ("Data/meshes/a.nif", b"mesh-a"),
            ("Data/textures/a.dds", b"tex-a"),
        ],
    );
    let a_mod = store.add_archive(&a, Some("Deck Mod A")).unwrap().record;
    store.set_category(&a_mod.id, Some("PATCHES")).unwrap();

    let b = tmp.join("b.zip");
    make_zip(
        &b,
        &[
            ("pkg/Data/Scripts/Actor.pex", b"pex"),
            ("pkg/CustomControlMap.txt", b"controls"),
            ("pkg/f4se_loader.exe", b"loader"),
            ("pkg/f4se_readme.txt", b"readme-skipped"),
        ],
    );
    let b_mod = store.add_archive(&b, Some("Deck F4SE")).unwrap().record;
    store.set_category(&b_mod.id, Some("FOUNDATION")).unwrap();

    store.create_profile("fallout4", "fo4").unwrap();
    store.enable_mod("fallout4", &a_mod.id).unwrap();
    store.enable_mod("fallout4", &b_mod.id).unwrap();

    let manifest = CollectionManifest {
        info: CollectionInfo {
            name: "Deck Collection".to_owned(),
            domain_name: "fallout4".to_owned(),
            ..Default::default()
        },
        ..Default::default()
    };
    let state = CollectionState {
        profile: "fallout4".to_owned(),
        game: "fo4".to_owned(),
        domain: "fallout4".to_owned(),
        slug: "decktest".to_owned(),
        name: "Deck Collection".to_owned(),
        revision: 2,
        revision_id: 20,
        collection_id: 10,
        installed_at: 1234,
        manifest,
        ini_tweaks: vec![modsmith_core::ini::IniTweakFile {
            name: "Deck Tweak".to_owned(),
            target_file: "Fallout4Custom.ini".to_owned(),
            content: "[General]\nDeckSetting=1\n".to_owned(),
        }],
        mod_rule_warnings: Vec::new(),
        mod_rule_conflicts: Vec::new(),
        plugin_rule_warnings: Vec::new(),
        mod_order_edges: Vec::new(),
        file_load_orders: vec![CollectionFileLoadOrder {
            id: "test-order".to_owned(),
            entries: vec![CollectionLoadOrderEntry {
                id: "entry".to_owned(),
                name: "entry".to_owned(),
                enabled: true,
                mod_id: None,
                redmod_path: None,
            }],
        }],
        load_order_warnings: vec!["demo warning".to_owned()],
        collection_tools: vec!["Tool A".to_owned()],
    };
    modsmith_core::collections::save_collection_state(&store, &state).unwrap();
    (store, a_mod.id, b_mod.id, "fallout4".to_owned())
}

#[test]
fn export_import_roundtrip_restores_profile_mods_collection_and_ini_tweaks() {
    let tmp = tempfile::tempdir().unwrap();
    let (source, a_id, b_id, _) = sample_store(&tmp.path().join("source"));
    let archive = tmp.path().join("export").join("fallout4-deck.zip");
    let report = export_profile(&source, "fallout4", &archive, false).unwrap();
    assert_eq!(report.profile, "fallout4");
    assert_eq!(report.game, "fo4");
    assert_eq!(report.mods, 2);
    assert_eq!(report.files, 5); // mixed F4SE docs/readme excluded by store import
    assert!(report.bytes > 0);
    assert!(report.collection);
    assert_eq!(report.collection_slug.as_deref(), Some("decktest"));
    assert!(archive.is_file());

    // Exporting again requires explicit overwrite.
    assert!(matches!(
        export_profile(&source, "fallout4", &archive, false),
        Err(Error::Conflict(_))
    ));
    export_profile(&source, "fallout4", &archive, true).unwrap();

    // Preview never touches the destination store.
    let target_root = tmp.path().join("target");
    let target = Store::open(&target_root).unwrap();
    let dry = import_profile(
        &target,
        &archive,
        &ImportProfileOptions {
            dry_run: true,
            ..Default::default()
        },
    )
    .unwrap();
    assert!(dry.dry_run);
    assert_eq!(dry.mods_imported, 2);
    assert!(target.list_profiles().unwrap().is_empty());
    assert!(target.list_mods().unwrap().is_empty());

    // Import with a FO4 prefix so collection INI tweaks are applied locally.
    let prefix = tmp.path().join("prefix");
    let ini_dir = prefix.join("drive_c/users/steamuser/Documents/My Games/Fallout4");
    std::fs::create_dir_all(&ini_dir).unwrap();
    std::fs::write(ini_dir.join("Fallout4Custom.ini"), b"[General]\nOld=1\n").unwrap();
    let imported = import_profile(
        &target,
        &archive,
        &ImportProfileOptions {
            prefix_path: Some(&prefix),
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(imported.profile, "fallout4");
    assert_eq!(imported.game, "fo4");
    assert!(!imported.profile_replaced);
    assert_eq!(imported.mods_imported, 2);
    assert_eq!(imported.mods_reused, 0);
    assert_eq!(imported.mods_overwritten, 0);
    assert_eq!(imported.files, 5);
    assert!(imported.collection_restored);
    assert_eq!(imported.ini_tweaks_applied.len(), 1);
    let ini_text = std::fs::read_to_string(ini_dir.join("Fallout4Custom.ini")).unwrap();
    assert!(ini_text.contains("DeckSetting=1"));

    let profile = target.load_profile("fallout4").unwrap();
    assert_eq!(profile.game, "fo4");
    assert_eq!(profile.mods, vec![a_id.clone(), b_id.clone()]);
    let a = target.load_mod(&a_id).unwrap();
    assert_eq!(a.name, "Deck Mod A");
    assert_eq!(a.category.as_deref(), Some("PATCHES"));
    assert_eq!(
        std::fs::read(target.mod_content_path(&a_id, "meshes/a.nif")).unwrap(),
        b"mesh-a"
    );
    let b = target.load_mod(&b_id).unwrap();
    assert_eq!(b.name, "Deck F4SE");
    assert_eq!(b.category.as_deref(), Some("FOUNDATION"));
    // Mixed-layout files keep their physical source paths for deployment.
    let actor = b.files.iter().find(|f| f.path == "Scripts/Actor.pex").unwrap();
    assert_eq!(actor.source_path.as_deref(), Some("Data/Scripts/Actor.pex"));
    assert_eq!(
        std::fs::read(target.mod_content_path(&b_id, "Data/Scripts/Actor.pex")).unwrap(),
        b"pex"
    );
    assert_eq!(
        std::fs::read(target.mod_content_path(&b_id, "f4se_loader.exe")).unwrap(),
        b"loader"
    );
    let state = load_collection_state(&target, "fallout4").unwrap().unwrap();
    assert_eq!(state.slug, "decktest");
    assert_eq!(state.revision, 2);
    assert_eq!(state.file_load_orders.len(), 1);
    assert_eq!(state.load_order_warnings, vec!["demo warning".to_owned()]);
    assert_eq!(state.collection_tools, vec!["Tool A".to_owned()]);
    assert_eq!(state.ini_tweaks.len(), 1);
}

#[test]
fn import_requires_yes_for_conflicts_and_can_rename_profile() {
    let tmp = tempfile::tempdir().unwrap();
    let (source, a_id, b_id, _) = sample_store(&tmp.path().join("source"));
    let archive = tmp.path().join("fallout4-deck.zip");
    export_profile(&source, "fallout4", &archive, false).unwrap();
    let target = Store::open(tmp.path().join("target")).unwrap();
    let base = ImportProfileOptions {
        dry_run: false,
        apply_ini_tweaks: false,
        ..Default::default()
    };
    import_profile(&target, &archive, &base).unwrap();

    // Identical re-import conflicts on the profile unless --yes is passed.
    assert!(matches!(
        import_profile(&target, &archive, &base),
        Err(Error::Conflict(_))
    ));
    let dry = import_profile(
        &target,
        &archive,
        &ImportProfileOptions {
            dry_run: true,
            ..base
        },
    )
    .unwrap();
    assert!(dry.profile_replaced);
    assert_eq!(dry.mods_reused, 2);
    assert!(dry.warnings.iter().any(|w| w.contains("--yes")));

    // Changing an existing mod's metadata also requires overwrite and is restored.
    target.set_category(&a_id, Some("GAMEPLAY")).unwrap();
    let restored = import_profile(
        &target,
        &archive,
        &ImportProfileOptions {
            overwrite: true,
            ..base
        },
    )
    .unwrap();
    assert!(restored.profile_replaced);
    assert_eq!(restored.mods_overwritten, 1);
    assert_eq!(restored.mods_reused, 1);
    assert_eq!(
        target.load_mod(&a_id).unwrap().category.as_deref(),
        Some("PATCHES")
    );

    // Import under a new profile name; mods are reused and collection state follows.
    let renamed = import_profile(
        &target,
        &archive,
        &ImportProfileOptions {
            name: Some("steamdeck"),
            apply_ini_tweaks: false,
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(renamed.profile, "steamdeck");
    assert_eq!(renamed.mods_reused, 2);
    let profile = target.load_profile("steamdeck").unwrap();
    assert_eq!(profile.mods, vec![a_id, b_id]);
    let state = load_collection_state(&target, "steamdeck").unwrap().unwrap();
    assert_eq!(state.profile, "steamdeck");
    assert!(load_collection_state(&target, "fallout4").unwrap().is_some());
}

#[test]
fn export_archive_has_expected_manifest_and_import_rejects_foreign_archives() {
    let tmp = tempfile::tempdir().unwrap();
    let (source, _, _, _) = sample_store(&tmp.path().join("source"));
    let archive = tmp.path().join("profile.zip");
    export_profile(&source, "fallout4", &archive, false).unwrap();
    let file = File::open(&archive).unwrap();
    let mut zip = zip::ZipArchive::new(file).unwrap();
    let mut names: Vec<String> = (0..zip.len())
        .map(|i| zip.by_index(i).unwrap().name().unwrap().into_owned())
        .collect();
    names.sort();
    assert!(names.iter().any(|n| n == "modsmith-profile.json"));
    assert!(names.iter().any(|n| n.ends_with("/root/meshes/a.nif")));
    assert!(names.iter().all(|n| !n.contains("raw/")));
    let mut entry = zip.by_name("modsmith-profile.json").unwrap();
    let mut text = String::new();
    use std::io::Read;
    entry.read_to_string(&mut text).unwrap();
    let manifest: serde_json::Value = serde_json::from_str(&text).unwrap();
    assert_eq!(manifest["schema"].as_u64(), Some(PORTABLE_PROFILE_SCHEMA as u64));
    assert_eq!(manifest["kind"].as_str(), Some(PORTABLE_PROFILE_KIND));

    let foreign = tmp.path().join("foreign.zip");
    make_zip(&foreign, &[("collection.json", b"{}")]);
    let target = Store::open(tmp.path().join("target")).unwrap();
    assert!(matches!(
        import_profile(&target, &foreign, &ImportProfileOptions::default()),
        Err(Error::Invalid(_))
    ));
}

#[test]
fn export_rejects_modified_store_files() {
    let tmp = tempfile::tempdir().unwrap();
    let (store, a_id, _, _) = sample_store(&tmp.path().join("source"));
    std::fs::write(store.mod_content_path(&a_id, "meshes/a.nif"), b"tampered").unwrap();
    let archive = tmp.path().join("broken.zip");
    let error = export_profile(&store, "fallout4", &archive, false).unwrap_err();
    assert!(matches!(error, Error::Invalid(_)));
    assert!(error.to_string().contains("changed in the store"));
    assert!(!archive.exists());
    let leftovers: Vec<_> = std::fs::read_dir(tmp.path())
        .unwrap()
        .filter_map(|entry| entry.ok())
        .map(|entry| entry.path())
        .filter(|path| {
            path.file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| name.contains(".part-"))
        })
        .collect();
    assert!(leftovers.is_empty());
}
