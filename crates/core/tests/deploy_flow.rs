use std::fs::File;
use std::io::Write;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

use modsmith_core::deploy::{
    DeployOptions, OperationProgress, deploy, deploy_with_progress, load_manifest, purge,
    purge_with_progress,
};
use modsmith_core::error::Error;
use modsmith_core::games::detect_fo4;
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

struct Fixture {
    _tmp: tempfile::TempDir,
    store: Store,
    game: PathBuf,
    data: PathBuf,
}

fn fixture() -> Fixture {
    let tmp = tempfile::tempdir().unwrap();
    let store = Store::open(tmp.path().join("store")).unwrap();
    let game = tmp.path().join("game");
    let data = game.join("Data");
    std::fs::create_dir_all(&data).unwrap();
    std::fs::write(data.join("foreign.txt"), b"original").unwrap();
    std::fs::write(data.join("user.txt"), b"untouched").unwrap();
    Fixture {
        _tmp: tmp,
        store,
        game,
        data,
    }
}

fn opts(game: &Path) -> DeployOptions<'_> {
    DeployOptions {
        game_path: Some(game),
        ..Default::default()
    }
}

#[test]
fn add_archive_is_idempotent_and_normalises_data_folder() {
    let f = fixture();
    let archive = f.game.join("mod1.zip");
    make_zip(
        &archive,
        &[
            ("Wrapper/Data/meshes/test.nif", b"mesh-v1"),
            ("Wrapper/Data/textures/t.dds", b"tex"),
            ("__MACOSX/._junk", b"junk"),
        ],
    );
    let first = f.store.add_archive(&archive, Some("Mod One")).unwrap();
    assert!(first.created);
    assert_eq!(first.record.name, "Mod One");
    assert_eq!(first.record.id.len(), 16);
    let paths: Vec<&str> = first
        .record
        .files
        .iter()
        .map(|file| file.path.as_str())
        .collect();
    assert_eq!(paths, vec!["meshes/test.nif", "textures/t.dds"]);

    let second = f.store.add_archive(&archive, None).unwrap();
    assert!(!second.created);
    assert_eq!(second.record.id, first.record.id);
    assert_eq!(f.store.list_mods().unwrap().len(), 1);
}

#[test]
fn deploy_purge_roundtrip_with_hardlinks_and_backups() {
    let f = fixture();
    let archive = f.game.join("mod1.zip");
    make_zip(
        &archive,
        &[
            ("Data/meshes/test.nif", b"mesh-v1"),
            ("Data/textures/t.dds", b"tex"),
        ],
    );
    let mod1 = f.store.add_archive(&archive, Some("Mod One")).unwrap().record;
    let profile = f.store.create_profile("main", "fo4").unwrap();
    assert_eq!(profile.mods.len(), 0);
    f.store.enable_mod("main", &mod1.id).unwrap();

    let dry = deploy(
        &f.store,
        "main",
        DeployOptions {
            dry_run: true,
            ..opts(&f.game)
        },
    )
    .unwrap();
    assert!(dry.dry_run);
    assert_eq!(dry.files, 2);
    assert_eq!(dry.linked, 2);
    assert!(!f.data.join("meshes/test.nif").exists());

    let report = deploy(&f.store, "main", opts(&f.game)).unwrap();
    assert_eq!(report.linked, 2);
    assert_eq!(report.files, 2);
    let deployed = f.data.join("meshes/test.nif");
    assert_eq!(std::fs::read(&deployed).unwrap(), b"mesh-v1");
    let store_file = f.store.mod_content_path(&mod1.id, "meshes/test.nif");
    assert_eq!(
        std::fs::metadata(&deployed).unwrap().ino(),
        std::fs::metadata(&store_file).unwrap().ino(),
        "same-filesystem deploy should be a hardlink"
    );

    let again = deploy(&f.store, "main", opts(&f.game)).unwrap();
    assert_eq!(again.unchanged, 2);
    assert_eq!(again.linked, 0);

    // A second mod overrides test.nif and adds extra.nif.
    let archive2 = f.game.join("mod2.zip");
    make_zip(
        &archive2,
        &[
            ("Data/meshes/test.nif", b"mesh-v2"),
            ("Data/meshes/extra.nif", b"extra"),
        ],
    );
    let mod2 = f.store.add_archive(&archive2, Some("Mod Two")).unwrap().record;
    f.store.enable_mod("main", &mod2.id).unwrap();
    let report = deploy(&f.store, "main", opts(&f.game)).unwrap();
    assert_eq!(report.files, 3);
    assert_eq!(report.linked, 2);
    assert_eq!(report.unchanged, 1);
    assert_eq!(std::fs::read(&deployed).unwrap(), b"mesh-v2");
    assert_eq!(std::fs::read(f.data.join("meshes/extra.nif")).unwrap(), b"extra");

    // Conflict: mod overwrites a file that was already in the game dir.
    let archive3 = f.game.join("mod3.zip");
    make_zip(&archive3, &[("Data/foreign.txt", b"modded")]);
    let mod3 = f.store.add_archive(&archive3, Some("Mod Three")).unwrap().record;
    f.store.enable_mod("main", &mod3.id).unwrap();
    let err = deploy(&f.store, "main", opts(&f.game)).unwrap_err();
    assert!(matches!(err, Error::Conflict(_)), "got {err:?}");
    assert_eq!(err.exit_code(), 4);
    assert_eq!(std::fs::read(f.data.join("foreign.txt")).unwrap(), b"original");

    let err = deploy(
        &f.store,
        "main",
        DeployOptions {
            force: true,
            ..opts(&f.game)
        },
    )
    .unwrap_err();
    assert!(matches!(err, Error::Conflict(_)));

    let report = deploy(
        &f.store,
        "main",
        DeployOptions {
            force: true,
            yes: true,
            ..opts(&f.game)
        },
    )
    .unwrap();
    assert_eq!(report.backed_up, 1);
    assert_eq!(std::fs::read(f.data.join("foreign.txt")).unwrap(), b"modded");

    // Dry-run purge changes nothing.
    let dry = purge(&f.store, "main", true, false).unwrap();
    assert_eq!(dry.removed, 4);
    assert_eq!(dry.restored, 1);
    assert!(f.data.join("foreign.txt").exists());

    let err = purge(&f.store, "main", false, false).unwrap_err();
    assert!(matches!(err, Error::Invalid(_)));
    assert_eq!(err.exit_code(), 2);

    let report = purge(&f.store, "main", false, true).unwrap();
    assert_eq!(report.removed, 4);
    assert_eq!(report.restored, 1);
    assert_eq!(std::fs::read(f.data.join("foreign.txt")).unwrap(), b"original");
    assert!(!f.data.join("meshes/test.nif").exists());
    assert!(!f.data.join("meshes/extra.nif").exists());
    assert_eq!(std::fs::read(f.data.join("user.txt")).unwrap(), b"untouched");
    assert!(load_manifest(&f.store, "main").unwrap().is_none());

    // Purge again is a no-op.
    let report = purge(&f.store, "main", false, true).unwrap();
    assert_eq!(report.removed, 0);
}

#[test]
fn deploy_and_purge_emit_progress() {
    let f = fixture();
    let archive = f.game.join("mod1.zip");
    make_zip(
        &archive,
        &[
            ("Data/meshes/test.nif", b"mesh-v1"),
            ("Data/textures/t.dds", b"tex"),
        ],
    );
    let mod1 = f.store.add_archive(&archive, Some("Mod One")).unwrap().record;
    f.store.create_profile("main", "fo4").unwrap();
    f.store.enable_mod("main", &mod1.id).unwrap();

    let mut events: Vec<OperationProgress> = Vec::new();
    deploy_with_progress(&f.store, "main", opts(&f.game), &mut |progress| {
        events.push(progress)
    })
    .unwrap();
    assert!(events.iter().any(|p| p.phase == "preparing profile"));
    assert!(
        events
            .iter()
            .any(|p| p.phase == "checking existing files" && p.done == 2 && p.total == 2)
    );
    assert!(
        events
            .iter()
            .any(|p| p.phase == "applying files" && p.done == 2 && p.total == 2)
    );

    let mut events: Vec<OperationProgress> = Vec::new();
    purge_with_progress(&f.store, "main", false, true, &mut |progress| {
        events.push(progress)
    })
    .unwrap();
    assert!(
        events
            .iter()
            .any(|p| p.phase == "purging deployed files" && p.done == 2 && p.total == 2)
    );
}

#[test]
fn modified_deployed_file_is_not_deleted() {
    let f = fixture();
    let archive = f.game.join("mod1.zip");
    make_zip(&archive, &[("Data/meshes/test.nif", b"mesh-v1")]);
    let mod1 = f.store.add_archive(&archive, None).unwrap().record;
    f.store.create_profile("main", "fo4").unwrap();
    f.store.enable_mod("main", &mod1.id).unwrap();
    deploy(&f.store, "main", opts(&f.game)).unwrap();

    // Replace the hardlink with a modified copy, as a user edit would do.
    let deployed = f.data.join("meshes/test.nif");
    std::fs::remove_file(&deployed).unwrap();
    std::fs::write(&deployed, b"user edit").unwrap();

    let report = purge(&f.store, "main", false, true).unwrap();
    assert_eq!(report.removed, 0);
    assert_eq!(report.skipped_modified, vec!["meshes/test.nif"]);
    assert_eq!(std::fs::read(&deployed).unwrap(), b"user edit");
    let manifest = load_manifest(&f.store, "main").unwrap().unwrap();
    assert_eq!(manifest.entries.len(), 1);
}

#[test]
fn disabling_a_mod_removes_its_files_on_next_deploy() {
    let f = fixture();
    let archive1 = f.game.join("mod1.zip");
    make_zip(&archive1, &[("Data/meshes/test.nif", b"mesh-v1")]);
    let mod1 = f.store.add_archive(&archive1, None).unwrap().record;
    let archive2 = f.game.join("mod2.zip");
    make_zip(&archive2, &[("Data/meshes/extra.nif", b"extra")]);
    let mod2 = f.store.add_archive(&archive2, None).unwrap().record;
    f.store.create_profile("main", "fo4").unwrap();
    f.store.enable_mod("main", &mod1.id).unwrap();
    f.store.enable_mod("main", &mod2.id).unwrap();
    deploy(&f.store, "main", opts(&f.game)).unwrap();
    assert!(f.data.join("meshes/extra.nif").exists());

    f.store.disable_mod("main", &mod2.id).unwrap();
    let report = deploy(&f.store, "main", opts(&f.game)).unwrap();
    assert_eq!(report.removed, 1);
    assert!(!f.data.join("meshes/extra.nif").exists());
    assert!(f.data.join("meshes/test.nif").exists());
}

#[test]
fn detection_accepts_install_or_data_dir_override() {
    let f = fixture();
    let from_install = detect_fo4(Some(&f.game)).unwrap().unwrap();
    assert_eq!(from_install.id, "fo4");
    assert_eq!(
        std::fs::canonicalize(&from_install.data_dir).unwrap(),
        std::fs::canonicalize(&f.data).unwrap()
    );
    let from_data = detect_fo4(Some(&f.data)).unwrap().unwrap();
    assert_eq!(
        std::fs::canonicalize(&from_data.data_dir).unwrap(),
        std::fs::canonicalize(&f.data).unwrap()
    );
    assert!(matches!(
        detect_fo4(Some(&f.game.join("nope"))),
        Err(Error::NotFound(_))
    ));
}

#[test]
fn starfield_mods_deploy_to_data_and_purge() {
    let f = fixture();
    let archive = f.game.join("sfmod.zip");
    make_zip(
        &archive,
        &[
            ("Data/Textures/StarfieldTest.dds", b"sf-tex"),
            ("Data/StarfieldTest.esm", b"sf-plugin"),
        ],
    );
    let mod1 = f.store.add_archive(&archive, Some("Starfield Mod")).unwrap().record;
    f.store.create_profile("sf", "starfield").unwrap();
    f.store.enable_mod("sf", &mod1.id).unwrap();
    let report = deploy(&f.store, "sf", opts(&f.game)).unwrap();
    assert_eq!(report.game, "starfield");
    assert_eq!(report.linked, 2);
    assert_eq!(
        std::fs::read(f.data.join("Textures/StarfieldTest.dds")).unwrap(),
        b"sf-tex"
    );
    assert_eq!(
        std::fs::read(f.data.join("StarfieldTest.esm")).unwrap(),
        b"sf-plugin"
    );
    let purge_report = purge(&f.store, "sf", false, true).unwrap();
    assert_eq!(purge_report.removed, 2);
    assert!(!f.data.join("Textures/StarfieldTest.dds").exists());
    assert!(!f.data.join("StarfieldTest.esm").exists());
    assert!(load_manifest(&f.store, "sf").unwrap().is_none());
}

#[test]
fn starfield_plugins_sync_writes_localappdata_and_skips_user_downloaded_content() {
    let f = fixture();
    let prefix = f.game.join("pfx");
    let plugins_dir = prefix.join("drive_c/users/steamuser/AppData/Local/Starfield");
    std::fs::create_dir_all(&plugins_dir).unwrap();
    let plugins_txt = plugins_dir.join("Plugins.txt");
    std::fs::write(&plugins_txt, "# user comment\n*OldMod.esp\n").unwrap();

    let archive = f.game.join("sf-plugins.zip");
    make_zip(
        &archive,
        &[
            ("Data/SFMod.esp", b"esp"),
            ("Data/SFMod.esl", b"esl"),
            ("Data/SFMod - Main.ba2", b"ba2"),
        ],
    );
    let record = f.store.add_archive(&archive, Some("Starfield Plugins")).unwrap().record;
    f.store.create_profile("sf", "starfield").unwrap();
    f.store.enable_mod("sf", &record.id).unwrap();
    deploy(&f.store, "sf", opts(&f.game)).unwrap();

    let dry = modsmith_core::plugins::sync_plugins(
        &f.store,
        "sf",
        Some(&f.game),
        Some(&prefix),
        true,
    )
    .unwrap();
    assert_eq!(dry.game, "starfield");
    assert_eq!(dry.plugins_txt, plugins_txt.display().to_string());
    assert!(!dry.written);
    assert_eq!(
        std::fs::read_to_string(&plugins_txt).unwrap(),
        "# user comment\n*OldMod.esp\n"
    );

    let report = modsmith_core::plugins::sync_plugins(
        &f.store,
        "sf",
        Some(&f.game),
        Some(&prefix),
        false,
    )
    .unwrap();
    assert!(report.written);
    assert_eq!(
        report
            .managed
            .iter()
            .map(|plugin| plugin.name.as_str())
            .collect::<Vec<_>>(),
        vec!["SFMod.esl", "SFMod.esp"]
    );
    assert_eq!(report.preserved, vec!["OldMod.esp"]);
    assert!(report.user_content_path.is_none());
    assert!(report.cc_plugins.is_empty());
    let text = std::fs::read_to_string(&plugins_txt).unwrap();
    assert!(text.starts_with("# Managed by ModSmith; unmanaged entries preserved\n"));
    assert!(text.contains("# user comment\n"));
    assert!(text.contains("*OldMod.esp\n"));
    assert!(text.contains("*SFMod.esl\n*SFMod.esp\n"));
    assert!(report.backup_path.as_deref().is_some_and(|path| Path::new(path).is_file()));
    assert!(!prefix
        .join("drive_c/users/steamuser/AppData/Local/Fallout4/UserDownloadedContent.txt")
        .exists());
    assert!(!plugins_dir.join("UserDownloadedContent.txt").exists());

    // Starfield collections store plugin order/enabled flags in `loadOrder`.
    let state: modsmith_core::collections::CollectionState = serde_json::from_value(serde_json::json!({
        "profile": "sf",
        "game": "starfield",
        "domain": "starfield",
        "slug": "test",
        "name": "Test Collection",
        "revision": 1,
        "revision_id": 1,
        "collection_id": 1,
        "installed_at": 0,
        "manifest": {
            "loadOrder": [
                {"id": "Starfield.esm", "name": "Starfield.esm", "enabled": true},
                {"id": "SFMod.esp", "name": "SFMod.esp", "enabled": true},
                {"id": "SFMod.esl", "name": "SFMod.esl", "enabled": true}
            ]
        }
    }))
    .unwrap();
    modsmith_core::collections::save_collection_state(&f.store, &state).unwrap();
    let report = modsmith_core::plugins::sync_plugins(
        &f.store,
        "sf",
        Some(&f.game),
        Some(&prefix),
        false,
    )
    .unwrap();
    assert_eq!(
        report
            .managed
            .iter()
            .map(|plugin| plugin.name.as_str())
            .collect::<Vec<_>>(),
        vec!["SFMod.esp", "SFMod.esl"]
    );
    let text = std::fs::read_to_string(&plugins_txt).unwrap();
    assert!(text.contains("*SFMod.esp\n*SFMod.esl\n"));
}

#[test]
fn cp2077_mods_deploy_to_game_root_and_keep_archive_folder() {
    let tmp = tempfile::tempdir().unwrap();
    let store = Store::open(tmp.path().join("store")).unwrap();
    let game = tmp.path().join("Cyberpunk 2077");
    std::fs::create_dir_all(game.join("bin/x64")).unwrap();
    std::fs::write(game.join("bin/x64/Cyberpunk2077.exe"), b"exe").unwrap();
    let archive = tmp.path().join("cpmod.zip");
    make_zip(
        &archive,
        &[
            ("archive/pc/mod/test.archive", b"archive"),
            ("r6/scripts/test.reds", b"script"),
        ],
    );
    let mod1 = store.add_archive(&archive, Some("CP Mod")).unwrap().record;
    let paths: Vec<&str> = mod1.files.iter().map(|f| f.path.as_str()).collect();
    assert_eq!(paths, vec!["archive/pc/mod/test.archive", "r6/scripts/test.reds"]);

    store.create_profile("cp", "cp2077").unwrap();
    store.enable_mod("cp", &mod1.id).unwrap();
    let report = deploy(
        &store,
        "cp",
        DeployOptions {
            game_path: Some(&game),
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(report.game, "cp2077");
    assert_eq!(report.linked, 2);
    assert_eq!(
        std::fs::read(game.join("archive/pc/mod/test.archive")).unwrap(),
        b"archive"
    );
    assert_eq!(
        std::fs::read(game.join("r6/scripts/test.reds")).unwrap(),
        b"script"
    );
    let purge_report = purge(&store, "cp", false, true).unwrap();
    assert_eq!(purge_report.removed, 2);
    assert!(!game.join("archive/pc/mod/test.archive").exists());
    assert!(game.join("bin/x64/Cyberpunk2077.exe").exists());
}

#[test]
fn cp2077_mod_with_wrapper_folder_is_normalised() {
    let tmp = tempfile::tempdir().unwrap();
    let store = Store::open(tmp.path().join("store")).unwrap();
    let archive = tmp.path().join("wrapped.zip");
    make_zip(
        &archive,
        &[("MyCoolMod/archive/pc/mod/cool.archive", b"x")],
    );
    let record = store.add_archive(&archive, None).unwrap().record;
    let paths: Vec<&str> = record.files.iter().map(|f| f.path.as_str()).collect();
    assert_eq!(paths, vec!["archive/pc/mod/cool.archive"]);
}

const FOMOD_XML: &str = r#"<config>
  <moduleName>Demo FOMOD</moduleName>
  <installSteps>
    <installStep name="Main">
      <optionalFileGroups>
        <group name="Choice" type="SelectExactlyOne">
          <plugins>
            <plugin name="Alpha">
              <files><file source="alpha/data.bin" destination="data.bin"/></files>
              <conditionFlags><flag name="pick">alpha</flag></conditionFlags>
            </plugin>
            <plugin name="Beta">
              <files><file source="beta/data.bin" destination="data.bin"/></files>
              <conditionFlags><flag name="pick">beta</flag></conditionFlags>
            </plugin>
          </plugins>
        </group>
      </optionalFileGroups>
    </installStep>
  </installSteps>
  <conditionalFileInstalls><patterns>
    <pattern>
      <dependencies><flagDependency flag="pick" value="beta"/></dependencies>
      <files><file source="extra/beta.txt" destination="extra/beta.txt"/></files>
    </pattern>
  </patterns></conditionalFileInstalls>
</config>"#;

fn make_fomod_zip(path: &Path) {
    make_zip(
        path,
        &[
            ("fomod/ModuleConfig.xml", FOMOD_XML.as_bytes()),
            ("alpha/data.bin", b"alpha"),
            ("beta/data.bin", b"beta"),
            ("extra/beta.txt", b"beta extra"),
        ],
    );
}

#[test]
fn fomod_defaults_install_and_configure_rebuilds() {
    let f = fixture();
    let archive = f.game.join("fomod.zip");
    make_fomod_zip(&archive);
    let outcome = f.store.add_archive(&archive, Some("Fomod Mod")).unwrap();
    let record = outcome.record.clone();
    let fomod = record.fomod.as_ref().expect("fomod metadata");
    assert_eq!(fomod.module_name, "Demo FOMOD");
    assert!(fomod.auto_selected);
    assert_eq!(fomod.selected[0].option, "Alpha");
    let paths: Vec<&str> = record.files.iter().map(|file| file.path.as_str()).collect();
    assert_eq!(paths, vec!["data.bin"]);
    assert_eq!(
        std::fs::read(f.store.mod_content_path(&record.id, "data.bin")).unwrap(),
        b"alpha"
    );

    // Reconfigure explicitly to Beta: file content switches and conditional file appears.
    let choices = serde_json::json!({"Main/Choice": ["Beta"]});
    let updated = f.store.configure_fomod(&record.id, Some(&choices)).unwrap();
    assert!(!updated.fomod.as_ref().unwrap().auto_selected);
    let paths: Vec<&str> = updated.files.iter().map(|file| file.path.as_str()).collect();
    assert_eq!(paths, vec!["data.bin", "extra/beta.txt"]);
    assert_eq!(
        std::fs::read(f.store.mod_content_path(&record.id, "data.bin")).unwrap(),
        b"beta"
    );

    // Invalid option falls back to default with a recorded reason.
    let bad = serde_json::json!({"Main/Choice": ["Gamma"]});
    let updated = f.store.configure_fomod(&record.id, Some(&bad)).unwrap();
    let fomod = updated.fomod.as_ref().unwrap();
    assert!(fomod.auto_selected);
    assert!(fomod.reason.as_deref().unwrap_or("").contains("Gamma"));
    assert!(fomod.selected.iter().any(|c| c.option == "Alpha"));
    assert_eq!(
        std::fs::read(f.store.mod_content_path(&record.id, "data.bin")).unwrap(),
        b"alpha"
    );

    // Deploy uses the currently configured tree.
    f.store.create_profile("main", "fo4").unwrap();
    f.store.enable_mod("main", &record.id).unwrap();
    let report = deploy(&f.store, "main", opts(&f.game)).unwrap();
    assert_eq!(report.files, 1);
    assert_eq!(std::fs::read(f.data.join("data.bin")).unwrap(), b"alpha");
}

#[test]
fn fomod_collection_style_choices_apply_on_import() {
    let f = fixture();
    let archive = f.game.join("fomod2.zip");
    make_fomod_zip(&archive);
    let choices = serde_json::json!({
        "type": "fomod",
        "options": [{"name": "Main", "groups": [
            {"name": "Choice", "choices": [{"name": "Beta", "idx": 1}]}
        ]}]
    });
    let outcome = f
        .store
        .add_archive_full(&archive, Some("Fomod Mod"), None, Some(&choices))
        .unwrap();
    let record = outcome.record;
    let fomod = record.fomod.as_ref().unwrap();
    assert!(!fomod.auto_selected);
    assert_eq!(fomod.selected[0].option, "Beta");
    assert_eq!(
        std::fs::read(f.store.mod_content_path(&record.id, "data.bin")).unwrap(),
        b"beta"
    );
    assert!(f.store.mod_content_path(&record.id, "extra/beta.txt").is_file());
}

#[test]
fn unparseable_fomod_installs_tree_and_reports_reason() {
    let f = fixture();
    let archive = f.game.join("broken.zip");
    make_zip(
        &archive,
        &[
            ("fomod/ModuleConfig.xml", b"<config><broken"),
            ("meshes/a.nif", b"mesh"),
        ],
    );
    let record = f.store.add_archive(&archive, None).unwrap().record;
    let fomod = record.fomod.as_ref().unwrap();
    assert!(fomod.auto_selected);
    assert!(fomod.reason.as_deref().unwrap_or("").contains("could not be parsed"));
    assert!(f.store.mod_content_path(&record.id, "meshes/a.nif").is_file());
}

#[test]
fn default_category_order_controls_which_mod_wins_conflicts() {
    let f = fixture();
    let mut ids = Vec::new();
    for (name, category, content) in [
        ("UI", Some("UI / HUD"), b"ui".as_slice()),
        ("Foundation", Some("FOUNDATION"), b"foundation".as_slice()),
        ("Overwrite", Some("OVERWRITE"), b"overwrite".as_slice()),
        ("Uncat", None, b"uncat".as_slice()),
        ("Gameplay", Some("GAMEPLAY"), b"gameplay".as_slice()),
    ] {
        let archive = f.game.join(format!("{name}.zip"));
        make_zip(&archive, &[("Data/meshes/shared.nif", content)]);
        let record = f.store.add_archive(&archive, Some(name)).unwrap().record;
        if let Some(cat) = category {
            let updated = f.store.set_category(&record.id, Some(cat)).unwrap();
            assert_eq!(updated.category.as_deref(), Some(cat));
        }
        ids.push(record.id);
    }
    f.store.create_profile("main", "fo4").unwrap();
    for id in &ids {
        f.store.enable_mod("main", id).unwrap(); // order: UI, Foundation, Overwrite, Uncat, Gameplay
    }
    let report = deploy(&f.store, "main", opts(&f.game)).unwrap();
    let order: Vec<(&str, &str)> = report
        .load_order
        .iter()
        .map(|e| (e.name.as_str(), e.category.as_str()))
        .collect();
    assert_eq!(
        order,
        vec![
            ("Uncat", "UNCATEGORIZED"),
            ("Foundation", "FOUNDATION"),
            ("UI", "UI / HUD"),
            ("Gameplay", "GAMEPLAY"),
            ("Overwrite", "OVERWRITE"),
        ]
    );
    assert_eq!(std::fs::read(f.data.join("meshes/shared.nif")).unwrap(), b"overwrite");

    // Disabling OVERWRITE makes GAMEPLAY the winner, even though UI was enabled first.
    f.store.disable_mod("main", &ids[2]).unwrap();
    let report = deploy(&f.store, "main", opts(&f.game)).unwrap();
    assert_eq!(std::fs::read(f.data.join("meshes/shared.nif")).unwrap(), b"gameplay");
    assert_eq!(report.load_order.last().unwrap().name, "Gameplay");

    // Recategorising GAMEPLAY to PATCHES still beats UI/HUD.
    f.store.set_category(&ids[4], Some("PATCHES")).unwrap();
    let report = deploy(&f.store, "main", opts(&f.game)).unwrap();
    assert_eq!(report.load_order.last().unwrap().category, "PATCHES");
    assert_eq!(std::fs::read(f.data.join("meshes/shared.nif")).unwrap(), b"gameplay");
}

#[test]
fn disabling_a_mod_parks_deployed_dlls_with_off_extension() {
    let f = fixture();
    let archive = f.game.join("dllmod.zip");
    make_zip(
        &archive,
        &[
            ("Data/F4SE/Plugins/Test.dll", b"dll-bytes"),
            ("Data/meshes/body.nif", b"mesh"),
        ],
    );
    let record = f.store.add_archive(&archive, Some("DLL Mod")).unwrap().record;
    f.store.create_profile("main", "fo4").unwrap();
    f.store.enable_mod("main", &record.id).unwrap();
    deploy(&f.store, "main", opts(&f.game)).unwrap();
    let deployed_dll = f.data.join("F4SE/Plugins/Test.dll");
    assert!(deployed_dll.is_file());

    // A mod without DLLs stays untouched when another mod is disabled.
    let archive2 = f.game.join("other.zip");
    make_zip(&archive2, &[("Data/meshes/other.nif", b"other")]);
    let other = f.store.add_archive(&archive2, Some("Other")).unwrap().record;
    f.store.enable_mod("main", &other.id).unwrap();
    deploy(&f.store, "main", opts(&f.game)).unwrap();
    assert!(f.data.join("meshes/other.nif").is_file());

    // Disabling the DLL mod immediately deactivates its DLL, before any redeploy.
    f.store.disable_mod("main", &record.id).unwrap();
    let parked = modsmith_core::deploy::deactivate_mod_dlls(&f.store, "main", &record.id).unwrap();
    assert_eq!(parked.len(), 1);
    assert_eq!(parked[0].target, "F4SE/Plugins/Test.dll");
    assert!(parked[0].parked_path.ends_with("Test.dll.off"));
    assert!(!deployed_dll.exists(), "active DLL must be gone from the game dir");
    assert_eq!(std::fs::read(&parked[0].parked_path).unwrap(), b"dll-bytes");
    assert!(f.data.join("meshes/other.nif").is_file(), "others stay deployed");
    // Manifest no longer tracks the parked DLL; the unrelated mod stays tracked.
    let manifest = load_manifest(&f.store, "main").unwrap().unwrap();
    assert!(manifest.entries.iter().all(|e| e.target != "F4SE/Plugins/Test.dll"));
    assert!(manifest.entries.iter().any(|e| e.target == "meshes/other.nif"));

    // Re-enabling and deploying restores an active DLL.
    f.store.enable_mod("main", &record.id).unwrap();
    deploy(&f.store, "main", opts(&f.game)).unwrap();
    assert_eq!(std::fs::read(&deployed_dll).unwrap(), b"dll-bytes");
}

#[test]
fn deploy_stale_removal_and_purge_park_dlls_instead_of_leaving_them_active() {
    let f = fixture();
    let archive = f.game.join("dll.zip");
    make_zip(
        &archive,
        &[
            ("Data/F4SE/Plugins/Plugin.DLL", b"upper-dll"),
            ("Data/meshes/a.nif", b"a"),
        ],
    );
    let record = f.store.add_archive(&archive, None).unwrap().record;
    f.store.create_profile("main", "fo4").unwrap();
    f.store.enable_mod("main", &record.id).unwrap();
    deploy(&f.store, "main", opts(&f.game)).unwrap();
    assert!(f.data.join("F4SE/Plugins/Plugin.DLL").is_file());

    // Disable without calling deactivate_mod_dlls; the next deploy must park the DLL.
    f.store.disable_mod("main", &record.id).unwrap();
    let report = deploy(&f.store, "main", opts(&f.game)).unwrap();
    assert_eq!(report.parked_dlls.len(), 1);
    assert_eq!(report.parked_dlls[0].target, "F4SE/Plugins/Plugin.DLL");
    assert!(report.parked_dlls[0].parked_path.ends_with(".DLL.off"));
    assert!(!f.data.join("F4SE/Plugins/Plugin.DLL").exists());
    assert!(!f.data.join("meshes/a.nif").exists());
    assert_eq!(std::fs::read(&report.parked_dlls[0].parked_path).unwrap(), b"upper-dll");

    // Deploy again with the mod enabled, then purge: DLL is parked, not left active.
    f.store.enable_mod("main", &record.id).unwrap();
    deploy(&f.store, "main", opts(&f.game)).unwrap();
    let dry = purge(&f.store, "main", true, false).unwrap();
    assert_eq!(dry.parked_dlls.len(), 1);
    assert_eq!(dry.removed, 1);
    assert!(f.data.join("F4SE/Plugins/Plugin.DLL").is_file());
    let report = purge(&f.store, "main", false, true).unwrap();
    assert_eq!(report.parked_dlls.len(), 1);
    assert_eq!(report.removed, 1);
    assert!(!f.data.join("F4SE/Plugins/Plugin.DLL").exists());
    assert!(!f.data.join("meshes/a.nif").exists());
    assert_eq!(std::fs::read(&report.parked_dlls[0].parked_path).unwrap(), b"upper-dll");
}

#[test]
fn plugins_sync_orders_managed_plugins_by_category_and_preserves_others() {
    let f = fixture();
    // Fake Proton prefix with an existing plugins.txt.
    let prefix = f.game.join("pfx");
    let plugins_dir = prefix.join("drive_c/users/steamuser/AppData/Local/Fallout4");
    std::fs::create_dir_all(&plugins_dir).unwrap();
    let plugins_txt = plugins_dir.join("Plugins.txt");
    std::fs::write(
        &plugins_txt,
        "# user comment\nFallout4.esm\n*DLCRobot.esm\n*GameplayA.esp\nUnmanagedOld.esp\n",
    )
    .unwrap();

    // Enabled in order: Gameplay, Foundation.
    let a = f.game.join("gameplay.zip");
    make_zip(
        &a,
        &[("Data/zzz.esp", b"z"), ("Data/GameplayA.esp", b"g"), ("Data/meshes/notaplugin.esp.nif", b"x")],
    );
    let gameplay = f.store.add_archive(&a, Some("Gameplay Mod")).unwrap().record;
    f.store.set_category(&gameplay.id, Some("GAMEPLAY")).unwrap();

    let b = f.game.join("foundation.zip");
    make_zip(&b, &[("Data/Foundation.esp", b"f"), ("Data/eslfix.esl", b"e")]);
    let foundation = f.store.add_archive(&b, Some("Foundation Mod")).unwrap().record;
    f.store.set_category(&foundation.id, Some("FOUNDATION")).unwrap();

    f.store.create_profile("main", "fo4").unwrap();
    f.store.enable_mod("main", &gameplay.id).unwrap();
    f.store.enable_mod("main", &foundation.id).unwrap();
    deploy(&f.store, "main", opts(&f.game)).unwrap();

    let dry = modsmith_core::plugins::sync_plugins(&f.store, "main", Some(&f.game), Some(&prefix), true).unwrap();
    assert!(dry.dry_run);
    assert!(!dry.written);
    // Dry run must not touch the file.
    assert_eq!(
        std::fs::read_to_string(&plugins_txt).unwrap(),
        "# user comment\nFallout4.esm\n*DLCRobot.esm\n*GameplayA.esp\nUnmanagedOld.esp\n"
    );
    let managed_names: Vec<&str> = dry.managed.iter().map(|p| p.name.as_str()).collect();
    assert_eq!(
        managed_names,
        vec!["eslfix.esl", "Foundation.esp", "GameplayA.esp", "zzz.esp"]
    );

    let report = modsmith_core::plugins::sync_plugins(&f.store, "main", Some(&f.game), Some(&prefix), false).unwrap();
    assert!(report.written);
    assert_eq!(report.preserved, vec!["Fallout4.esm", "DLCRobot.esm", "UnmanagedOld.esp"]);
    let text = std::fs::read_to_string(&plugins_txt).unwrap();
    assert!(text.starts_with("# Managed by ModSmith; unmanaged entries preserved\n"));
    let lines: Vec<&str> = text.lines().skip(1).collect();
    assert_eq!(
        lines,
        vec![
            "# user comment",
            "Fallout4.esm",
            "*DLCRobot.esm",
            "UnmanagedOld.esp",
            "*eslfix.esl",
            "*Foundation.esp",
            "*GameplayA.esp",
            "*zzz.esp",
        ]
    );
    let backup = report.backup_path.as_ref().expect("backup written");
    assert!(std::fs::read_to_string(backup).unwrap().contains("*GameplayA.esp"));

    // Disable gameplay, redeploy, sync: its plugins disappear, foundation remains.
    f.store.disable_mod("main", &gameplay.id).unwrap();
    deploy(&f.store, "main", opts(&f.game)).unwrap();
    let report = modsmith_core::plugins::sync_plugins(&f.store, "main", Some(&f.game), Some(&prefix), false).unwrap();
    let managed_names: Vec<&str> = report.managed.iter().map(|p| p.name.as_str()).collect();
    assert_eq!(managed_names, vec!["eslfix.esl", "Foundation.esp"]);
    let text = std::fs::read_to_string(&plugins_txt).unwrap();
    assert!(!text.contains("GameplayA.esp"));
    assert!(!text.contains("zzz.esp"));
    assert!(text.contains("*Foundation.esp"));
}

#[test]
fn game_root_mod_deploys_next_to_executable_and_purges() {
    let f = fixture();
    let archive = f.game.join("preloader.zip");
    make_zip(&archive, &[("xSE PluginPreloader.xml", b"<xml/>")]);
    let record = f.store.add_archive(&archive, Some("PluginPreloader config")).unwrap().record;
    let updated = f.store.set_deploy_root(&record.id, Some("game")).unwrap();
    assert_eq!(updated.deploy_root.as_deref(), Some("game"));
    f.store.create_profile("main", "fo4").unwrap();
    f.store.enable_mod("main", &record.id).unwrap();
    let report = deploy(&f.store, "main", opts(&f.game)).unwrap();
    assert_eq!(report.files, 1);
    assert_eq!(report.linked, 1);
    let root_file = f.game.join("xSE PluginPreloader.xml");
    assert_eq!(std::fs::read(&root_file).unwrap(), b"<xml/>");
    assert!(!f.data.join("xSE PluginPreloader.xml").exists());
    let manifest = load_manifest(&f.store, "main").unwrap().unwrap();
    assert_eq!(manifest.entries[0].root, "game");
    let again = deploy(&f.store, "main", opts(&f.game)).unwrap();
    assert_eq!(again.unchanged, 1);
    let purge_report = purge(&f.store, "main", false, true).unwrap();
    assert_eq!(purge_report.removed, 1);
    assert!(!root_file.exists());
    assert_eq!(std::fs::read(f.data.join("foreign.txt")).unwrap(), b"original");
}

#[test]
fn plugins_sync_honours_collection_plugin_order_and_enabled_flags() {
    let f = fixture();
    let prefix = f.game.join("pfx");
    let plugins_dir = prefix.join("drive_c/users/steamuser/AppData/Local/Fallout4");
    std::fs::create_dir_all(&plugins_dir).unwrap();

    let a = f.game.join("a.zip");
    make_zip(&a, &[("Data/Alpha.esp", b"a")]);
    let alpha = f.store.add_archive(&a, Some("Alpha")).unwrap().record;
    f.store.set_category(&alpha.id, Some("GAMEPLAY")).unwrap();
    let b = f.game.join("b.zip");
    make_zip(&b, &[("Data/Beta.esp", b"b"), ("Data/BetaOff.esp", b"o")]);
    let beta = f.store.add_archive(&b, Some("Beta")).unwrap().record;
    f.store.set_category(&beta.id, Some("FOUNDATION")).unwrap();
    f.store.create_profile("main", "fo4").unwrap();
    f.store.enable_mod("main", &alpha.id).unwrap();
    f.store.enable_mod("main", &beta.id).unwrap();
    deploy(&f.store, "main", opts(&f.game)).unwrap();

    let manifest = modsmith_core::collections::CollectionManifest {
        plugins: vec![
            modsmith_core::collections::CollectionPlugin { name: "Alpha.esp".to_owned(), enabled: true },
            modsmith_core::collections::CollectionPlugin { name: "BetaOff.esp".to_owned(), enabled: false },
            modsmith_core::collections::CollectionPlugin { name: "Beta.esp".to_owned(), enabled: true },
        ],
        ..Default::default()
    };
    let state = modsmith_core::collections::CollectionState {
        profile: "main".to_owned(),
        game: "fo4".to_owned(),
        domain: "fallout4".to_owned(),
        slug: "test".to_owned(),
        name: "Test".to_owned(),
        revision: 1,
        revision_id: 1,
        collection_id: 1,
        installed_at: 0,
        manifest,
        ini_tweaks: Vec::new(),
        mod_rule_warnings: Vec::new(),
        mod_rule_conflicts: Vec::new(),
        plugin_rule_warnings: Vec::new(),
        mod_order_edges: Vec::new(),
        file_load_orders: Vec::new(),
        load_order_warnings: Vec::new(),
        collection_tools: Vec::new(),
    };
    let state_path = modsmith_core::collections::state_path(&f.store, "main");
    std::fs::write(&state_path, serde_json::to_vec(&state).unwrap()).unwrap();

    let report = modsmith_core::plugins::sync_plugins(&f.store, "main", Some(&f.game), Some(&prefix), true).unwrap();
    assert_eq!(report.final_lines, vec!["*Alpha.esp", "BetaOff.esp", "*Beta.esp"]);
    assert!(report.managed.iter().find(|p| p.name == "BetaOff.esp").is_some_and(|p| !p.enabled));
}

#[test]
fn mixed_data_archive_splits_data_and_game_root_files() {
    let f = fixture();
    let archive = f.game.join("f4se.zip");
    make_zip(
        &archive,
        &[
            ("f4se_0_7_9/Data/Scripts/Actor.pex", b"pex"),
            ("f4se_0_7_9/Data/F4SE/Plugins/extra.dll", b"plugin"),
            ("f4se_0_7_9/CustomControlMap.txt", b"controls"),
            ("f4se_0_7_9/f4se_loader.exe", b"loader"),
            ("f4se_0_7_9/f4se_1_11_240.dll", b"f4se-dll"),
            ("f4se_0_7_9/f4se_readme.txt", b"docs"),
            ("f4se_0_7_9/src/f4se.tar.gz", b"src"),
        ],
    );
    let record = f.store.add_archive(&archive, Some("F4SE-like")).unwrap().record;
    let find = |path: &str| record.files.iter().find(|file| file.path == path);
    let actor = find("Scripts/Actor.pex").expect("data file stripped of Data/");
    assert_eq!(actor.root.as_deref(), Some("data"));
    assert_eq!(actor.source_path.as_deref(), Some("Data/Scripts/Actor.pex"));
    assert_eq!(find("CustomControlMap.txt").unwrap().root.as_deref(), Some("data"));
    assert_eq!(find("f4se_loader.exe").unwrap().root.as_deref(), Some("game"));
    assert_eq!(find("f4se_1_11_240.dll").unwrap().root.as_deref(), Some("game"));
    assert!(find("f4se_readme.txt").is_none());
    assert!(record.files.iter().all(|file| !file.path.starts_with("src/")));

    f.store.create_profile("main", "fo4").unwrap();
    f.store.enable_mod("main", &record.id).unwrap();
    let report = deploy(&f.store, "main", opts(&f.game)).unwrap();
    assert_eq!(report.files, 5);
    assert_eq!(std::fs::read(f.data.join("Scripts/Actor.pex")).unwrap(), b"pex");
    assert_eq!(std::fs::read(f.data.join("CustomControlMap.txt")).unwrap(), b"controls");
    assert_eq!(std::fs::read(f.game.join("f4se_loader.exe")).unwrap(), b"loader");
    assert_eq!(std::fs::read(f.game.join("f4se_1_11_240.dll")).unwrap(), b"f4se-dll");
    assert!(f.data.join("F4SE/Plugins/extra.dll").is_file());
    let purge_report = purge(&f.store, "main", false, true).unwrap();
    // Non-DLLs are removed (3); the two DLLs are parked as .off instead.
    assert_eq!(purge_report.removed, 3);
    assert_eq!(purge_report.parked_dlls.len(), 2);
    assert!(!f.game.join("f4se_loader.exe").exists());
    assert!(!f.data.join("Scripts/Actor.pex").exists());
    assert!(!f.game.join("f4se_1_11_240.dll").exists());
    assert!(!f.data.join("F4SE/Plugins/extra.dll").exists());
    assert!(purge_report.parked_dlls.iter().all(|p| std::path::Path::new(&p.parked_path).is_file()));
}

#[test]
fn root_level_dll_and_xml_deploy_to_game_root_automatically() {
    let f = fixture();
    let archive = f.game.join("preloader_mod.zip");
    make_zip(
        &archive,
        &[
            ("WinHTTP.dll", b"dll"),
            ("xSE PluginPreloader.xml", b"<xml/>"),
        ],
    );
    let record = f.store.add_archive(&archive, Some("Preloader")).unwrap().record;
    assert!(record.files.iter().all(|file| file.root.as_deref() == Some("game")));
    f.store.create_profile("main", "fo4").unwrap();
    f.store.enable_mod("main", &record.id).unwrap();
    deploy(&f.store, "main", opts(&f.game)).unwrap();
    assert_eq!(std::fs::read(f.game.join("WinHTTP.dll")).unwrap(), b"dll");
    assert_eq!(std::fs::read(f.game.join("xSE PluginPreloader.xml")).unwrap(), b"<xml/>");
    assert!(!f.data.join("WinHTTP.dll").exists());
}

#[test]
fn directory_names_merge_case_insensitively_on_linux() {
    let f = fixture();
    let a = f.game.join("upper.zip");
    make_zip(
        &a,
        &[
            ("Data/Scripts/Upper.pex", b"upper"),
            ("Data/Meshes/Upper.nif", b"um"),
            ("Data/Interface/Top.swf", b"top"),
        ],
    );
    let b = f.game.join("lower.zip");
    make_zip(
        &b,
        &[
            ("Data/scripts/lower.pex", b"lower"),
            ("Data/meshes/lower.nif", b"lm"),
            ("Data/interface/lower.swf", b"low"),
        ],
    );
    let upper = f.store.add_archive(&a, Some("Upper")).unwrap().record;
    let lower = f.store.add_archive(&b, Some("Lower")).unwrap().record;
    f.store.create_profile("main", "fo4").unwrap();
    f.store.enable_mod("main", &upper.id).unwrap();
    f.store.enable_mod("main", &lower.id).unwrap();
    deploy(&f.store, "main", opts(&f.game)).unwrap();

    // Both mods' files live together under the first-created casing; no split dirs.
    assert!(f.data.join("Scripts/Upper.pex").is_file());
    assert!(f.data.join("Scripts/lower.pex").is_file());
    assert!(f.data.join("Meshes/Upper.nif").is_file());
    assert!(f.data.join("Meshes/lower.nif").is_file());
    assert!(f.data.join("Interface/Top.swf").is_file());
    assert!(f.data.join("Interface/lower.swf").is_file());
    let dirs: Vec<String> = std::fs::read_dir(&f.data)
        .unwrap()
        .flatten()
        .filter(|e| e.path().is_dir())
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    assert!(!dirs.iter().any(|d| d == "scripts" || d == "meshes" || d == "interface"), "split dirs: {dirs:?}");

    let report = purge(&f.store, "main", false, true).unwrap();
    assert_eq!(report.removed, 6);
    assert!(!f.data.join("Scripts/lower.pex").exists());
    assert!(!f.data.join("Interface/lower.swf").exists());
}

#[test]
fn cp2077_game_root_folders_are_deployed_lowercase() {
    let tmp = tempfile::tempdir().unwrap();
    let store = Store::open(tmp.path().join("store")).unwrap();
    let game = tmp.path().join("Cyberpunk 2077");
    std::fs::create_dir_all(game.join("archive/pc")).unwrap();
    std::fs::create_dir_all(game.join("bin/x64")).unwrap();
    std::fs::write(game.join("bin/x64/Cyberpunk2077.exe"), b"exe").unwrap();
    let archive = tmp.path().join("cp_case.zip");
    make_zip(
        &archive,
        &[
            ("Framework/Archive/PC/Mod/Test.archive", b"a"),
            ("Framework/Bin/x64/Plugins/red4ext/Test.dll", b"d"),
            ("Framework/R6/Scripts/test.reds", b"s"),
        ],
    );
    let record = store.add_archive(&archive, Some("CP Case Test")).unwrap().record;
    assert_eq!(record.files.len(), 3);
    store.create_profile("cp", "cp2077").unwrap();
    store.enable_mod("cp", &record.id).unwrap();
    let report = deploy(
        &store,
        "cp",
        DeployOptions {
            game_path: Some(&game),
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(report.files, 3);
    assert!(game.join("archive/pc/mod/Test.archive").is_file());
    assert!(game.join("r6/scripts/test.reds").is_file());
    assert!(!game.join("Archive").exists());
    assert!(!game.join("R6").exists());
    let manifest = load_manifest(&store, "cp").unwrap().unwrap();
    assert!(manifest.entries.iter().all(|e| !e.target.chars().any(char::is_uppercase) || e.target.contains("Test")));
    purge(&store, "cp", false, true).unwrap();
    assert!(!game.join("archive/pc/mod/Test.archive").exists());
}

#[test]
fn plugins_sync_manages_cc_content_in_user_downloaded_content() {
    let f = fixture();
    let prefix = f.game.join("pfx");
    let appdata = prefix.join("drive_c/users/steamuser/AppData/Local/Fallout4");
    std::fs::create_dir_all(&appdata).unwrap();
    std::fs::write(
        appdata.join("UserDownloadedContent.txt"),
        "# This file is used by Fallout4 to keep track of your downloaded content.\n# Please do not modify this file.\n*DLCRobot.esm\n*ccOldMissing.esl\n*ccBGSFO4001-Test.esl\n",
    )
    .unwrap();

    let cc = f.game.join("cc.zip");
    make_zip(
        &cc,
        &[
            ("Data/ccBGSFO4001-Test.esl", b"cc"),
            ("Data/ccBGSFO4001-Test - main.ba2", b"ba2"),
            ("Data/ccBGSFO4002-Helper.esm", b"helper"),
        ],
    );
    let cc_mod = f.store.add_archive(&cc, Some("Creation Club Content")).unwrap().record;
    let normal = f.game.join("normal.zip");
    make_zip(&normal, &[("Data/Normal.esp", b"esp"), ("Data/cclub - NotCc.esl", b"notcc")]);
    let normal_mod = f.store.add_archive(&normal, Some("Normal Mod")).unwrap().record;
    f.store.create_profile("main", "fo4").unwrap();
    f.store.enable_mod("main", &normal_mod.id).unwrap();
    f.store.enable_mod("main", &cc_mod.id).unwrap();
    deploy(&f.store, "main", opts(&f.game)).unwrap();

    let report = modsmith_core::plugins::sync_plugins(&f.store, "main", Some(&f.game), Some(&prefix), false).unwrap();
    let plugins_txt = std::fs::read_to_string(&report.plugins_txt).unwrap();
    assert!(plugins_txt.contains("*Normal.esp"));
    assert!(!plugins_txt.contains("ccBGSFO4001-Test.esl"), "CC plugins must not be in Plugins.txt");
    assert!(plugins_txt.contains("*cclub - NotCc.esl"), "cc-prefixed normal mod stays in Plugins.txt");
    assert_eq!(report.cc_plugins.len(), 2);
    assert!(report.user_content_written);
    let udc = std::fs::read_to_string(appdata.join("UserDownloadedContent.txt")).unwrap();
    assert!(udc.contains("*DLCRobot.esm"));
    assert!(udc.contains("*ccBGSFO4001-Test.esl"));
    assert!(udc.contains("*ccBGSFO4002-Helper.esm"));
    assert!(udc.contains("*cclub - NotCc.esl"));
    assert!(udc.contains("*Normal.esp"));
    assert!(!udc.contains("ccOldMissing.esl"));
    assert!(appdata.join("UserDownloadedContent.txt.modsmith.bak").is_file());

    // Disable the CC mod, redeploy (files removed), sync: CC lines disappear.
    f.store.disable_mod("main", &cc_mod.id).unwrap();
    deploy(&f.store, "main", opts(&f.game)).unwrap();
    let report = modsmith_core::plugins::sync_plugins(&f.store, "main", Some(&f.game), Some(&prefix), false).unwrap();
    let udc = std::fs::read_to_string(appdata.join("UserDownloadedContent.txt")).unwrap();
    assert!(!udc.contains("ccBGSFO4001-Test.esl"));
    assert!(!udc.contains("ccBGSFO4002-Helper.esm"));
    assert!(udc.contains("*cclub - NotCc.esl"));
    assert!(udc.contains("*DLCRobot.esm"));
    assert!(udc.contains("*Normal.esp"));
    assert!(report.cc_plugins.is_empty());
}

#[test]
fn locally_modified_tracked_file_does_not_block_redeploy_when_mod_unchanged() {
    let f = fixture();
    let archive = f.game.join("mod.zip");
    make_zip(
        &archive,
        &[
            ("Data/F4SE/Plugins/State.mem", b""),
            ("Data/Mod.esp", b"esp"),
        ],
    );
    let record = f.store.add_archive(&archive, Some("State Mod")).unwrap().record;
    f.store.create_profile("main", "fo4").unwrap();
    f.store.enable_mod("main", &record.id).unwrap();
    deploy(&f.store, "main", opts(&f.game)).unwrap();
    // Game writes runtime state into the deployed .mem file.
    let mem = f.data.join("F4SE/Plugins/State.mem");
    std::fs::remove_file(&mem).unwrap();
    std::fs::write(&mem, b"runtime state").unwrap();

    // Same mod content: deploy succeeds, file stays untouched.
    let report = deploy(&f.store, "main", opts(&f.game)).unwrap();
    assert_eq!(report.unchanged, 2);
    assert_eq!(std::fs::read(&mem).unwrap(), b"runtime state");

    // Mod update changes the file: conflict without --force --yes.
    let archive2 = f.game.join("mod2.zip");
    make_zip(&archive2, &[("Data/F4SE/Plugins/State.mem", b"new store content")]);
    let record2 = f.store.add_archive(&archive2, Some("State Mod v2")).unwrap().record;
    let profile = f.store.load_profile("main").unwrap();
    for id in profile.mods {
        f.store.disable_mod("main", &id).unwrap();
    }
    f.store.enable_mod("main", &record2.id).unwrap();
    let err = deploy(&f.store, "main", opts(&f.game)).unwrap_err();
    assert!(matches!(err, Error::Conflict(_)), "got {err:?}");
    assert_eq!(std::fs::read(&mem).unwrap(), b"runtime state");
}

#[test]
fn cp2077_collection_archive_load_order_writes_and_restores_modlist() {
    let tmp = tempfile::tempdir().unwrap();
    let store = Store::open(tmp.path().join("store")).unwrap();
    let game = tmp.path().join("Cyberpunk 2077");
    std::fs::create_dir_all(game.join("archive/pc/mod")).unwrap();
    std::fs::create_dir_all(game.join("bin/x64")).unwrap();
    std::fs::write(game.join("bin/x64/Cyberpunk2077.exe"), b"exe").unwrap();
    let archive = tmp.path().join("cpmod.zip");
    make_zip(
        &archive,
        &[
            ("archive/pc/mod/b.archive", b"b"),
            ("archive/pc/mod/a.archive", b"a"),
            ("archive/pc/mod/c.archive", b"c"),
        ],
    );
    let record = store.add_archive(&archive, Some("CP Order")).unwrap().record;
    store.create_profile("cp", "cp2077").unwrap();
    store.enable_mod("cp", &record.id).unwrap();
    let original_modlist = game.join("archive/pc/mod/modlist.txt");
    std::fs::write(&original_modlist, b"old.archive\n").unwrap();

    let manifest = modsmith_core::collections::CollectionManifest {
        fb_load_orders: vec![serde_json::json!({
            "id": "cyberpunk2077-archive",
            "entries": [
                {"id": "c.archive", "name": "c.archive", "enabled": true},
                {"id": "b.archive", "name": "b.archive", "enabled": false},
                {"id": "missing.archive", "name": "missing.archive", "enabled": true}
            ]
        })],
        ..Default::default()
    };
    let state = modsmith_core::collections::CollectionState {
        profile: "cp".to_owned(),
        game: "cp2077".to_owned(),
        domain: "cyberpunk2077".to_owned(),
        slug: "test".to_owned(),
        name: "Test".to_owned(),
        revision: 1,
        revision_id: 1,
        collection_id: 1,
        installed_at: 0,
        manifest,
        ini_tweaks: Vec::new(),
        mod_rule_warnings: Vec::new(),
        mod_rule_conflicts: Vec::new(),
        plugin_rule_warnings: Vec::new(),
        mod_order_edges: Vec::new(),
        file_load_orders: vec![modsmith_core::collections::CollectionFileLoadOrder {
            id: "cyberpunk2077-archive".to_owned(),
            entries: vec![
                modsmith_core::collections::CollectionLoadOrderEntry {
                    id: "c.archive".to_owned(),
                    name: "c.archive".to_owned(),
                    enabled: true,
                    mod_id: None,
                    redmod_path: None,
                },
                modsmith_core::collections::CollectionLoadOrderEntry {
                    id: "b.archive".to_owned(),
                    name: "b.archive".to_owned(),
                    enabled: false,
                    mod_id: None,
                    redmod_path: None,
                },
                modsmith_core::collections::CollectionLoadOrderEntry {
                    id: "missing.archive".to_owned(),
                    name: "missing.archive".to_owned(),
                    enabled: true,
                    mod_id: None,
                    redmod_path: None,
                },
            ],
        }],
        load_order_warnings: Vec::new(),
        collection_tools: Vec::new(),
    };
    let state_path = modsmith_core::collections::state_path(&store, "cp");
    std::fs::write(&state_path, serde_json::to_vec(&state).unwrap()).unwrap();

    let dry = deploy(
        &store,
        "cp",
        DeployOptions {
            game_path: Some(&game),
            dry_run: true,
            ..Default::default()
        },
    )
    .unwrap();
    assert!(dry.dry_run);
    assert_eq!(
        std::fs::read(&original_modlist).unwrap(),
        b"old.archive\n"
    );
    let action = dry
        .generated_files
        .iter()
        .find(|file| file.target == "archive/pc/mod/modlist.txt")
        .unwrap();
    assert_eq!(action.action, "write+backup");
    assert!(action.backup.is_some());
    assert!(dry.load_order_warnings.iter().any(|w| w.contains("missing.archive") || w.contains("not deployed")));

    let report = deploy(
        &store,
        "cp",
        DeployOptions {
            game_path: Some(&game),
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(report.files, 3);
    // Listed enabled archive first, disabled archive skipped, unlisted archives
    // appended in ASCII order (a, b), and the original modlist backed up.
    assert_eq!(
        std::fs::read_to_string(&original_modlist).unwrap(),
        "c.archive\na.archive\nb.archive\n"
    );
    let manifest = load_manifest(&store, "cp").unwrap().unwrap();
    assert_eq!(manifest.generated_files.len(), 1);
    let backup_rel = manifest.generated_files[0].backup.clone().unwrap();
    assert_eq!(
        std::fs::read(store.root().join(&backup_rel)).unwrap(),
        b"old.archive\n"
    );
    let second = deploy(
        &store,
        "cp",
        DeployOptions {
            game_path: Some(&game),
            ..Default::default()
        },
    )
    .unwrap();
    let action = second
        .generated_files
        .iter()
        .find(|file| file.target == "archive/pc/mod/modlist.txt")
        .unwrap();
    assert_eq!(action.action, "unchanged");

    purge(&store, "cp", false, true).unwrap();
    assert_eq!(
        std::fs::read(&original_modlist).unwrap(),
        b"old.archive\n"
    );
    assert!(!game.join("archive/pc/mod/a.archive").exists());
    assert!(load_manifest(&store, "cp").unwrap().is_none());
}

#[test]
fn cp2077_without_collection_order_leaves_modlist_alone() {
    let tmp = tempfile::tempdir().unwrap();
    let store = Store::open(tmp.path().join("store")).unwrap();
    let game = tmp.path().join("Cyberpunk 2077");
    std::fs::create_dir_all(game.join("bin/x64")).unwrap();
    std::fs::write(game.join("bin/x64/Cyberpunk2077.exe"), b"exe").unwrap();
    let archive = tmp.path().join("cpmod.zip");
    make_zip(&archive, &[("archive/pc/mod/test.archive", b"archive")]);
    let record = store.add_archive(&archive, None).unwrap().record;
    store.create_profile("cp", "cp2077").unwrap();
    store.enable_mod("cp", &record.id).unwrap();
    deploy(
        &store,
        "cp",
        DeployOptions {
            game_path: Some(&game),
            ..Default::default()
        },
    )
    .unwrap();
    assert!(!game.join("archive/pc/mod/modlist.txt").exists());
}

#[test]
fn cp2077_collection_redmod_order_writes_v2077_modlist_and_restores_on_purge() {
    let tmp = tempfile::tempdir().unwrap();
    let store = Store::open(tmp.path().join("store")).unwrap();
    let game = tmp.path().join("Cyberpunk 2077");
    std::fs::create_dir_all(game.join("bin/x64")).unwrap();
    std::fs::write(game.join("bin/x64/Cyberpunk2077.exe"), b"exe").unwrap();
    let archive = tmp.path().join("redmods.zip");
    make_zip(
        &archive,
        &[
            ("mods/RedBeta/info.json", b"beta"),
            ("mods/RedAlpha/info.json", b"alpha"),
            ("mods/RedCore/info.json", b"core"),
        ],
    );
    let record = store.add_archive(&archive, Some("REDmods")).unwrap().record;
    store.create_profile("cp", "cp2077").unwrap();
    store.enable_mod("cp", &record.id).unwrap();
    let original = game.join("V2077/modlist.txt");
    std::fs::create_dir_all(original.parent().unwrap()).unwrap();
    std::fs::write(&original, b"old-redmod").unwrap();

    let state = modsmith_core::collections::CollectionState {
        profile: "cp".to_owned(),
        game: "cp2077".to_owned(),
        domain: "cyberpunk2077".to_owned(),
        slug: "redmod-test".to_owned(),
        name: "REDmod Test".to_owned(),
        revision: 1,
        revision_id: 1,
        collection_id: 1,
        installed_at: 0,
        manifest: modsmith_core::collections::CollectionManifest::default(),
        ini_tweaks: Vec::new(),
        mod_rule_warnings: Vec::new(),
        mod_rule_conflicts: Vec::new(),
        plugin_rule_warnings: Vec::new(),
        mod_order_edges: Vec::new(),
        file_load_orders: vec![modsmith_core::collections::CollectionFileLoadOrder {
            id: "cyberpunk2077-redmod".to_owned(),
            entries: vec![
                modsmith_core::collections::CollectionLoadOrderEntry {
                    id: "some-vortex-id".to_owned(),
                    name: "RedBeta display".to_owned(),
                    enabled: true,
                    mod_id: None,
                    redmod_path: Some(r"mods\RedBeta".to_owned()),
                },
                modsmith_core::collections::CollectionLoadOrderEntry {
                    id: "RedAlpha".to_owned(),
                    name: "RedAlpha".to_owned(),
                    enabled: false,
                    mod_id: None,
                    redmod_path: Some("mods/RedAlpha".to_owned()),
                },
                modsmith_core::collections::CollectionLoadOrderEntry {
                    id: "MissingRed".to_owned(),
                    name: "MissingRed".to_owned(),
                    enabled: true,
                    mod_id: None,
                    redmod_path: None,
                },
            ],
        }],
        load_order_warnings: Vec::new(),
        collection_tools: Vec::new(),
    };
    let state_path = modsmith_core::collections::state_path(&store, "cp");
    std::fs::write(&state_path, serde_json::to_vec(&state).unwrap()).unwrap();

    let dry = deploy(
        &store,
        "cp",
        DeployOptions {
            game_path: Some(&game),
            dry_run: true,
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(std::fs::read(&original).unwrap(), b"old-redmod");
    let action = dry
        .generated_files
        .iter()
        .find(|file| file.target == "V2077/modlist.txt")
        .unwrap();
    assert_eq!(action.action, "write+backup");
    assert!(dry.load_order_warnings.iter().any(|w| w.contains("REDmod")));

    let report = deploy(
        &store,
        "cp",
        DeployOptions {
            game_path: Some(&game),
            ..Default::default()
        },
    )
    .unwrap();
    assert!(report.files >= 3);
    // Listed enabled REDmod first, then unlisted deployed REDmods ASCII;
    // disabled and missing entries are omitted. Four-way CRLF lines.
    assert_eq!(
        std::fs::read(&original).unwrap(),
        b"RedBeta\r\nRedAlpha\r\nRedCore"
    );
    let manifest = load_manifest(&store, "cp").unwrap().unwrap();
    let backup_rel = manifest
        .generated_files
        .iter()
        .find(|file| file.target == "V2077/modlist.txt")
        .unwrap()
        .backup
        .clone()
        .unwrap();
    assert_eq!(std::fs::read(store.root().join(backup_rel)).unwrap(), b"old-redmod");

    // Reordering the same set of REDmods clears the compiled cache first.
    let cache_dir = game.join("r6/cache/modded");
    std::fs::create_dir_all(&cache_dir).unwrap();
    std::fs::write(cache_dir.join("mods.json"), b"stale-order").unwrap();
    let mut reordered = state;
    reordered.file_load_orders[0].entries = vec![
        modsmith_core::collections::CollectionLoadOrderEntry {
            id: "RedCore".to_owned(),
            name: "RedCore".to_owned(),
            enabled: true,
            mod_id: None,
            redmod_path: Some("mods/RedCore".to_owned()),
        },
        modsmith_core::collections::CollectionLoadOrderEntry {
            id: "RedBeta".to_owned(),
            name: "RedBeta".to_owned(),
            enabled: true,
            mod_id: None,
            redmod_path: Some(r"mods\RedBeta".to_owned()),
        },
    ];
    std::fs::write(&state_path, serde_json::to_vec(&reordered).unwrap()).unwrap();
    let reordered_report = deploy(
        &store,
        "cp",
        DeployOptions {
            game_path: Some(&game),
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(
        std::fs::read(&original).unwrap(),
        b"RedCore\r\nRedBeta\r\nRedAlpha"
    );
    assert!(!cache_dir.exists());
    assert!(reordered_report
        .generated_files
        .iter()
        .any(|file| file.target == "r6/cache/modded" && file.action == "reset"));

    std::fs::create_dir_all(&cache_dir).unwrap();
    std::fs::write(cache_dir.join("mods.json"), b"stale-purge").unwrap();
    let purge_report = purge(&store, "cp", false, true).unwrap();
    assert_eq!(std::fs::read(&original).unwrap(), b"old-redmod");
    assert!(!game.join("mods/RedBeta/info.json").exists());
    assert!(!cache_dir.exists());
    assert!(purge_report
        .generated_files
        .iter()
        .any(|file| file.target == "r6/cache/modded" && file.action == "remove"));
}

#[test]
fn cp2077_redmod_deploy_runs_fake_proton_and_reports_status() {
    use std::os::unix::fs::PermissionsExt;
    let tmp = tempfile::tempdir().unwrap();
    let game = tmp.path().join("Cyberpunk 2077");
    std::fs::create_dir_all(game.join("tools/redmod/bin")).unwrap();
    std::fs::write(game.join("tools/redmod/bin/redMod.exe"), b"fake-exe").unwrap();
    std::fs::write(game.join("tools/redmod/metadata.json"), b"{}").unwrap();
    std::fs::create_dir_all(game.join("V2077")).unwrap();
    std::fs::write(game.join("V2077/modlist.txt"), b"RedModA").unwrap();
    let compat = tmp.path().join("steamapps/compatdata/1091500");
    std::fs::create_dir_all(compat.join("pfx")).unwrap();
    let fake_proton = tmp.path().join("fake-proton.sh");
    std::fs::write(
        &fake_proton,
        b"#!/bin/sh\necho \"fake-proton:$@\"\n",
    )
    .unwrap();
    std::fs::set_permissions(&fake_proton, std::fs::Permissions::from_mode(0o755)).unwrap();
    let report =
        modsmith_core::deploy::run_cp2077_redmod_deploy(&game, Some(&compat), Some(&fake_proton));
    assert!(report.attempted);
    assert!(report.success);
    assert!(report.tool_installed);
    assert_eq!(report.exit_code, Some(0));
    assert!(report.output.contains("deploy -reportProgress -root"));
    assert!(report.output.contains("Z:\\"));
    assert!(report.output.contains("-modlist=Z:\\"));
    assert!(report.modlist.as_deref().unwrap().ends_with("V2077/modlist.txt"));

    let failing = tmp.path().join("fail-proton.sh");
    std::fs::write(
        &failing,
        b"#!/bin/sh\necho boom >&2\nexit 7\n",
    )
    .unwrap();
    std::fs::set_permissions(&failing, std::fs::Permissions::from_mode(0o755)).unwrap();
    let failed =
        modsmith_core::deploy::run_cp2077_redmod_deploy(&game, Some(&compat), Some(&failing));
    assert!(failed.attempted);
    assert!(!failed.success);
    assert_eq!(failed.exit_code, Some(7));
    assert!(failed.warnings.iter().any(|w| w.contains("boom")));

    // redMod.exe can exit 0 while reporting an error in REDmodLog.txt.
    std::fs::write(
        game.join("tools/redmod/bin/REDmodLog.txt"),
        "[REDMod][Error] simulated compile failure\n",
    )
    .unwrap();
    let log_failed =
        modsmith_core::deploy::run_cp2077_redmod_deploy(&game, Some(&compat), Some(&fake_proton));
    assert!(log_failed.attempted);
    assert!(!log_failed.success);
    assert_eq!(log_failed.exit_code, Some(0));
    assert!(log_failed.output.contains("simulated compile failure"));
    assert!(log_failed.warnings.iter().any(|w| w.contains("simulated compile failure")));
    let _ = std::fs::remove_file(game.join("tools/redmod/bin/REDmodLog.txt"));

    let missing = tmp.path().join("empty-game");
    std::fs::create_dir_all(&missing).unwrap();
    let skipped = modsmith_core::deploy::run_cp2077_redmod_deploy(
        &missing,
        Some(&compat),
        Some(&fake_proton),
    );
    assert!(!skipped.attempted);
    assert!(!skipped.tool_installed);
    assert!(skipped.success);
    assert!(skipped.warnings.iter().any(|w| w.contains("not installed")));
}

fn minimal_tes4(masters: &[&str]) -> Vec<u8> {
    let mut data = Vec::new();
    let mut add_sub = |kind: &[u8; 4], payload: &[u8]| {
        data.extend_from_slice(kind);
        data.extend_from_slice(&(payload.len() as u16).to_le_bytes());
        data.extend_from_slice(payload);
    };
    add_sub(b"HEDR", &[0u8; 12]);
    for master in masters {
        let mut payload = master.as_bytes().to_vec();
        payload.push(0);
        add_sub(b"MAST", &payload);
    }
    let mut bytes = Vec::new();
    bytes.extend_from_slice(b"TES4");
    bytes.extend_from_slice(&(data.len() as u32).to_le_bytes());
    bytes.extend_from_slice(&[0u8; 16]);
    bytes.extend_from_slice(&data);
    bytes
}

#[test]
fn plugins_sync_applies_loot_masterlist_and_userlist() {
    let f = fixture();
    let prefix = f.game.join("pfx");
    let plugins_dir = prefix.join("drive_c/users/steamuser/AppData/Local/Fallout4");
    std::fs::create_dir_all(&plugins_dir).unwrap();
    f.store.create_profile("main", "fo4").unwrap();
    for plugin in ["Zeta.esp", "Alpha.esp", "Beta.esp"] {
        let archive = f.game.join(format!("{plugin}.zip"));
        let entry = format!("Data/{plugin}");
        let bytes = minimal_tes4(&["Fallout4.esm"]);
        make_zip(&archive, &[(entry.as_str(), bytes.as_slice())]);
        let record = f.store.add_archive(&archive, Some(plugin)).unwrap().record;
        f.store.set_category(&record.id, Some("GAMEPLAY")).unwrap();
        f.store.enable_mod("main", &record.id).unwrap();
    }
    deploy(&f.store, "main", opts(&f.game)).unwrap();

    let masterlist = f.game.join("masterlist.yaml");
    std::fs::write(
        &masterlist,
        "groups:\n  - name: Early\n  - name: default\n    after: [Early]\n  - name: Late\n    after: [default]\nplugins:\n  - name: Zeta.esp\n    group: Late\n  - name: Alpha.esp\n    group: Early\n",
    )
    .unwrap();
    let userlist = f.game.join("userlist.yaml");
    std::fs::write(
        &userlist,
        "plugins:\n  - name: Beta.esp\n    group: Late\n",
    )
    .unwrap();
    let report = modsmith_core::plugins::sync_plugins_with_options(
        &f.store,
        "main",
        Some(&f.game),
        Some(&prefix),
        false,
        &modsmith_core::plugins::PluginsSyncOptions {
            loot: true,
            loot_masterlist: Some(masterlist.clone()),
            loot_userlist: Some(userlist.clone()),
        },
    )
    .unwrap();
    let names: Vec<&str> = report.managed.iter().map(|p| p.name.as_str()).collect();
    assert_eq!(names, vec!["Alpha.esp", "Zeta.esp", "Beta.esp"]);
    let loot = report.loot.expect("loot report");
    assert!(loot.applied);
    assert_eq!(loot.masterlist.as_deref(), Some(masterlist.to_string_lossy().as_ref()));
    assert_eq!(loot.userlist.as_deref(), Some(userlist.to_string_lossy().as_ref()));
    assert!(loot.plugins_moved > 0);
    assert!(loot.constraints_applied > 0);
    let text = std::fs::read_to_string(plugins_dir.join("Plugins.txt")).unwrap();
    let alpha = text.find("*Alpha.esp").unwrap();
    let zeta = text.find("*Zeta.esp").unwrap();
    let beta = text.find("*Beta.esp").unwrap();
    assert!(alpha < zeta && zeta < beta);
}

fn minimal_plugin_with_record(signature: &[u8; 4], form_id: u32, editor: &str, full: &str) -> Vec<u8> {
    let mut subrecords = Vec::new();
    let mut add_sub = |kind: &[u8; 4], payload: &[u8]| {
        subrecords.extend_from_slice(kind);
        subrecords.extend_from_slice(&(payload.len() as u16).to_le_bytes());
        subrecords.extend_from_slice(payload);
    };
    add_sub(b"HEDR", &[0u8; 12]);
    add_sub(b"MAST", b"Fallout4.esm\0");
    let mut fields = Vec::new();
    let mut add_field = |kind: &[u8; 4], value: &str| {
        fields.extend_from_slice(kind);
        let mut payload = value.as_bytes().to_vec();
        payload.push(0);
        fields.extend_from_slice(&(payload.len() as u16).to_le_bytes());
        fields.extend_from_slice(&payload);
    };
    add_field(b"EDID", editor);
    add_field(b"FULL", full);
    let mut record = Vec::new();
    record.extend_from_slice(signature);
    record.extend_from_slice(&(fields.len() as u32).to_le_bytes());
    record.extend_from_slice(&0u32.to_le_bytes());
    record.extend_from_slice(&form_id.to_le_bytes());
    record.extend_from_slice(&[0u8; 8]);
    record.extend_from_slice(&fields);
    let mut bytes = Vec::new();
    bytes.extend_from_slice(b"TES4");
    bytes.extend_from_slice(&(subrecords.len() as u32).to_le_bytes());
    bytes.extend_from_slice(&[0u8; 16]);
    bytes.extend_from_slice(&subrecords);
    bytes.extend_from_slice(b"GRUP");
    bytes.extend_from_slice(&((24 + record.len()) as u32).to_le_bytes());
    bytes.extend_from_slice(&[0u8; 16]);
    bytes.extend_from_slice(&record);
    bytes
}

#[test]
fn records_index_reports_overridden_records_and_detail() {
    let f = fixture();
    let prefix = f.game.join("pfx");
    std::fs::create_dir_all(prefix.join("drive_c/users/steamuser/AppData/Local/Fallout4")).unwrap();
    f.store.create_profile("main", "fo4").unwrap();
    for (name, editor, full) in [
        ("A.esp", "OverrideA", "Override A"),
        ("B.esp", "OverrideB", "Override B"),
        ("C.esp", "OverrideA", "Override A"),
    ] {
        let archive = f.game.join(format!("{name}.zip"));
        let plugin = minimal_plugin_with_record(b"ARMO", 0x00123456, editor, full);
        let entry = format!("Data/{name}");
        make_zip(&archive, &[(entry.as_str(), plugin.as_slice())]);
        let record = f.store.add_archive(&archive, Some(name)).unwrap().record;
        f.store.enable_mod("main", &record.id).unwrap();
    }
    deploy(&f.store, "main", opts(&f.game)).unwrap();
    let index = modsmith_core::records::index_profile_plugins(
        &f.store,
        "main",
        Some(&f.game),
        Some(&prefix),
        &modsmith_core::plugins::PluginsSyncOptions::default(),
        |_| {},
    )
    .unwrap();
    assert!(index.scanned_records >= 2);
    let conflict = index
        .conflicts
        .iter()
        .find(|conflict| conflict.key.eq_ignore_ascii_case("Fallout4.esm:123456") && conflict.signature == "ARMO")
        .expect("overridden ARMO conflict");
    let providers: Vec<&str> = conflict
        .providers
        .iter()
        .map(|provider| provider.plugin_name.as_str())
        .collect();
    assert_eq!(providers, vec!["A.esp", "B.esp", "C.esp"]);
    assert!(!conflict.providers[1].itm, "B differs from the master record");
    assert!(conflict.providers[2].itm, "C is identical to the master record (ITM)");
    let winner = conflict.providers.last().unwrap();
    let detail = modsmith_core::records::read_record_detail(
        &f.data.join(&winner.plugin_name),
        winner.offset,
    )
    .unwrap();
    assert_eq!(detail.signature, "ARMO");
    assert!(detail.fields.iter().any(|field| field.signature == "EDID" && field.preview == "OverrideA"));
}
