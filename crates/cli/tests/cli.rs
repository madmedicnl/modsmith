use std::fs::File;
use std::io::Write;
use std::path::Path;
use std::process::Command;

use serde_json::Value;

fn bin() -> &'static str {
    env!("CARGO_BIN_EXE_modsmith")
}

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

fn run(store: &Path, args: &[&str]) -> (i32, Value) {
    let output = Command::new(bin())
        .arg("--json")
        .args(args)
        .env("MODSMITH_DATA_DIR", store)
        .env_remove("MODSMITH_FO4_PATH")
        .env_remove("MODSMITH_NEXUS_KEY")
        .output()
        .unwrap();
    let code = output.status.code().unwrap_or(-1);
    let value: Value = serde_json::from_slice(&output.stdout).unwrap_or_else(|e| {
        panic!(
            "invalid JSON from {args:?}: {e}\nstdout: {}\nstderr: {}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        )
    });
    (code, value)
}

#[test]
fn cli_agent_contract_end_to_end() {
    let tmp = tempfile::tempdir().unwrap();
    let store = tmp.path().join("store");
    let game = tmp.path().join("game");
    let data = game.join("Data");
    std::fs::create_dir_all(&data).unwrap();
    std::fs::write(data.join("foreign.txt"), b"original").unwrap();
    let archive = tmp.path().join("mod.zip");
    make_zip(
        &archive,
        &[("Data/meshes/test.nif", b"mesh"), ("Data/foreign.txt", b"mod")],
    );
    let game_s = game.to_str().unwrap();
    let archive_s = archive.to_str().unwrap();
    let store_s = store.to_str().unwrap();

    let (code, v) = run(&store, &["games", "detect", "--game-path", game_s]);
    assert_eq!(code, 0);
    assert_eq!(v["ok"], true);
    assert_eq!(v["schema"], 1);
    assert_eq!(v["data"]["games"].as_array().unwrap().len(), 1);

    let (code, v) = run(&store, &["mods", "add", archive_s, "--name", "Test Mod"]);
    assert_eq!(code, 0);
    assert_eq!(v["data"]["created"], true);
    let mod_id = v["data"]["record"]["id"].as_str().unwrap().to_owned();

    let (code, v) = run(&store, &["mods", "add", archive_s]);
    assert_eq!(code, 0);
    assert_eq!(v["data"]["created"], false);

    let (code, v) = run(&store, &["profiles", "create", "main", "--game", "fo4"]);
    assert_eq!(code, 0);
    assert_eq!(v["data"]["name"], "main");

    let (code, v) = run(&store, &["profiles", "create", "main", "--game", "fo4"]);
    assert_eq!(code, 4);
    assert_eq!(v["ok"], false);
    assert_eq!(v["error"]["code"], "conflict");

    let (code, _) = run(&store, &["profiles", "enable", "main", &mod_id]);
    assert_eq!(code, 0);

    let (code, v) = run(&store, &["deploy", "--profile", "main", "--game-path", game_s]);
    assert_eq!(code, 4, "foreign file conflict must exit 4: {v}");
    assert_eq!(v["error"]["code"], "conflict");
    assert!(!data.join("meshes/test.nif").exists());

    let (code, v) = run(
        &store,
        &[
            "deploy", "--profile", "main", "--game-path", game_s, "--force", "--yes",
        ],
    );
    assert_eq!(code, 0, "{v}");
    assert_eq!(v["data"]["linked"], 2);
    assert!(data.join("meshes/test.nif").is_file());

    let (code, v) = run(&store, &["deploy", "--profile", "main", "--game-path", game_s]);
    assert_eq!(code, 0);
    assert_eq!(v["data"]["unchanged"], 2);
    assert_eq!(v["data"]["backed_up"], 0);

    let (code, v) = run(&store, &["purge", "--profile", "main"]);
    assert_eq!(code, 2);
    assert_eq!(v["error"]["code"], "invalid_input");

    let (code, v) = run(&store, &["purge", "--profile", "main", "--yes"]);
    assert_eq!(code, 0, "{v}");
    assert_eq!(v["data"]["removed"], 2);
    assert_eq!(v["data"]["restored"], 1);
    assert_eq!(std::fs::read(data.join("foreign.txt")).unwrap(), b"original");
    assert!(!data.join("meshes/test.nif").exists());

    let (code, v) = run(&store, &["status", "--game-path", game_s]);
    assert_eq!(code, 0);
    assert_eq!(v["data"]["profiles"].as_array().unwrap().len(), 1);
    assert_eq!(v["data"]["deploys"].as_array().unwrap().len(), 0);

    let (code, v) = run(&store, &["profiles", "enable", "main", "deadbeefdeadbeef"]);
    assert_eq!(code, 3);
    assert_eq!(v["error"]["code"], "not_found");

    // Relative archive paths and missing files behave with stable codes.
    let (code, v) = run(&store, &["mods", "add", "/nonexistent/mod.zip"]);
    assert_eq!(code, 3);
    assert_eq!(v["error"]["code"], "not_found");

    let _ = store_s;
}

#[test]
fn cli_fomod_defaults_and_configure() {
    let tmp = tempfile::tempdir().unwrap();
    let store = tmp.path().join("store");
    let archive = tmp.path().join("fomod.zip");
    make_zip(
        &archive,
        &[
            (
                "fomod/ModuleConfig.xml",
                br#"<config><moduleName>CLI FOMOD</moduleName><installSteps><installStep name="S"><optionalFileGroups><group name="G" type="SelectExactlyOne"><plugins>
                <plugin name="One"><files><file source="one/a.txt" destination="a.txt"/></files></plugin>
                <plugin name="Two"><files><file source="two/a.txt" destination="a.txt"/></files></plugin>
                </plugins></group></optionalFileGroups></installStep></installSteps></config>"#,
            ),
            ("one/a.txt", b"one"),
            ("two/a.txt", b"two"),
        ],
    );
    let archive_s = archive.to_str().unwrap();
    let (code, v) = run(&store, &["mods", "add", archive_s]);
    assert_eq!(code, 0, "{v}");
    assert_eq!(v["data"]["record"]["fomod"]["auto_selected"], true);
    assert_eq!(v["data"]["record"]["fomod"]["selected"][0]["option"], "One");
    let mod_id = v["data"]["record"]["id"].as_str().unwrap().to_owned();

    let (code, v) = run(&store, &["mods", "show", &mod_id]);
    assert_eq!(code, 0);
    assert_eq!(v["data"]["fomod"]["module_name"], "CLI FOMOD");

    let choices_file = tmp.path().join("choices.json");
    std::fs::write(&choices_file, r#"{"S/G": ["Two"]}"#).unwrap();
    let (code, v) = run(
        &store,
        &[
            "mods",
            "configure",
            &mod_id,
            "--fomod-choices",
            choices_file.to_str().unwrap(),
        ],
    );
    assert_eq!(code, 0, "{v}");
    assert_eq!(v["data"]["fomod"]["auto_selected"], false);
    assert_eq!(v["data"]["fomod"]["selected"][0]["option"], "Two");
    assert_eq!(v["data"]["files"][0]["path"], "a.txt");

    // Invalid JSON file is a CLI error before touching the mod.
    let bad_file = tmp.path().join("bad.json");
    std::fs::write(&bad_file, "not json").unwrap();
    let (code, v) = run(
        &store,
        &[
            "mods",
            "configure",
            &mod_id,
            "--fomod-choices",
            bad_file.to_str().unwrap(),
        ],
    );
    assert_eq!(code, 2);
    assert_eq!(v["error"]["code"], "invalid_input");
}

#[test]
fn cli_categories_and_profile_order() {
    let tmp = tempfile::tempdir().unwrap();
    let store = tmp.path().join("store");
    let mut ids = Vec::new();
    for (name, body) in [("A", b"a".as_slice()), ("B", b"b".as_slice()), ("C", b"c".as_slice())] {
        let archive = tmp.path().join(format!("{name}.zip"));
        make_zip(&archive, &[("Data/meshes/x.nif", body)]);
        let (code, v) = run(&store, &["mods", "add", archive.to_str().unwrap()]);
        assert_eq!(code, 0);
        ids.push(v["data"]["record"]["id"].as_str().unwrap().to_owned());
    }
    run(&store, &["profiles", "create", "main", "--game", "fo4"]);
    for id in &ids {
        run(&store, &["profiles", "enable", "main", id]);
    }
    let (code, v) = run(&store, &["mods", "categorize", &ids[0], "visuals"]);
    assert_eq!(code, 0);
    assert_eq!(v["data"]["category"], "VISUALS");
    let (code, v) = run(&store, &["mods", "categorize", &ids[1], "foundation"]);
    assert_eq!(code, 0);
    assert_eq!(v["data"]["category"], "FOUNDATION");
    let (code, v) = run(&store, &["mods", "categorize", &ids[2], "not a category"]);
    assert_eq!(code, 2);
    assert_eq!(v["error"]["code"], "invalid_input");

    let (code, v) = run(&store, &["profiles", "order", "main"]);
    assert_eq!(code, 0);
    let cats: Vec<&str> = v["data"]["order"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["category"].as_str().unwrap())
        .collect();
    // C is uncategorized, B is FOUNDATION, A is VISUALS
    assert_eq!(cats, vec!["UNCATEGORIZED", "FOUNDATION", "VISUALS"]);

    let (code, v) = run(&store, &["mods", "categorize", &ids[2], "--clear"]);
    assert_eq!(code, 0);
    assert!(v["data"]["category"].is_null());
    let (code, v) = run(&store, &["mods", "categorize", &ids[2]]);
    assert_eq!(code, 2);
    assert_eq!(v["error"]["code"], "invalid_input");

    let (code, v) = run(&store, &["mods", "add-category", "My Favorites"]);
    assert_eq!(code, 0);
    assert_eq!(v["data"]["custom"], serde_json::json!(["My Favorites"]));
    let (code, v) = run(&store, &["mods", "categorize", &ids[2], "my favorites"]);
    assert_eq!(code, 0);
    assert_eq!(v["data"]["category"], "My Favorites");
    let (code, v) = run(&store, &["mods", "categories"]);
    assert_eq!(code, 0);
    assert_eq!(v["data"]["custom"], serde_json::json!(["My Favorites"]));
    assert_eq!(v["data"]["categories"][0], "UNCATEGORIZED");
    let (code, v) = run(&store, &["mods", "add-category", "GAMEPLAY"]);
    assert_eq!(code, 2);
    assert_eq!(v["error"]["code"], "invalid_input");
}

#[test]
fn cli_disable_parks_dll_immediately() {
    let tmp = tempfile::tempdir().unwrap();
    let store = tmp.path().join("store");
    let game = tmp.path().join("game");
    let data = game.join("Data");
    std::fs::create_dir_all(&data).unwrap();
    let archive = tmp.path().join("dllmod.zip");
    make_zip(
        &archive,
        &[
            ("Data/F4SE/Plugins/Test.dll", b"dll"),
            ("Data/meshes/a.nif", b"nif"),
        ],
    );
    let (_, v) = run(&store, &["mods", "add", archive.to_str().unwrap()]);
    let mod_id = v["data"]["record"]["id"].as_str().unwrap().to_owned();
    run(&store, &["profiles", "create", "main", "--game", "fo4"]);
    run(&store, &["profiles", "enable", "main", &mod_id]);
    let (code, v) = run(
        &store,
        &["deploy", "--profile", "main", "--game-path", game.to_str().unwrap()],
    );
    assert_eq!(code, 0, "{v}");
    assert!(data.join("F4SE/Plugins/Test.dll").is_file());

    let (code, v) = run(&store, &["profiles", "disable", "main", &mod_id]);
    assert_eq!(code, 0, "{v}");
    assert_eq!(v["data"]["parked_dlls"].as_array().unwrap().len(), 1);
    let parked = v["data"]["parked_dlls"][0]["parked_path"].as_str().unwrap();
    assert!(parked.ends_with("Test.dll.off"));
    assert!(!data.join("F4SE/Plugins/Test.dll").exists());
    assert_eq!(std::fs::read(parked).unwrap(), b"dll");
    assert!(data.join("meshes/a.nif").is_file(), "non-DLL waits for purge/deploy");

    let (code, v) = run(&store, &["purge", "--profile", "main", "--yes"]);
    assert_eq!(code, 0, "{v}");
    assert_eq!(v["data"]["removed"], 1);
    assert!(!data.join("meshes/a.nif").exists());
}

#[test]
fn cli_plugins_sync() {
    let tmp = tempfile::tempdir().unwrap();
    let store = tmp.path().join("store");
    let game = tmp.path().join("game");
    let data = game.join("Data");
    std::fs::create_dir_all(&data).unwrap();
    let prefix = tmp.path().join("pfx");
    let pdir = prefix.join("drive_c/users/steamuser/AppData/Local/Fallout4");
    std::fs::create_dir_all(&pdir).unwrap();
    std::fs::write(pdir.join("Plugins.txt"), "Fallout4.esm\n").unwrap();
    let archive = tmp.path().join("m.zip");
    make_zip(&archive, &[("Data/MyMod.esp", b"esp")]);
    let (_, v) = run(&store, &["mods", "add", archive.to_str().unwrap()]);
    let mod_id = v["data"]["record"]["id"].as_str().unwrap().to_owned();
    run(&store, &["profiles", "create", "main", "--game", "fo4"]);
    run(&store, &["profiles", "enable", "main", &mod_id]);
    let (code, v) = run(
        &store,
        &["deploy", "--profile", "main", "--game-path", game.to_str().unwrap()],
    );
    assert_eq!(code, 0, "{v}");

    let (code, v) = run(
        &store,
        &[
            "plugins",
            "sync",
            "--profile",
            "main",
            "--game-path",
            game.to_str().unwrap(),
            "--prefix-path",
            prefix.to_str().unwrap(),
            "--dry-run",
        ],
    );
    assert_eq!(code, 0, "{v}");
    assert_eq!(v["data"]["written"], false);
    assert_eq!(v["data"]["managed"][0]["name"], "MyMod.esp");
    assert_eq!(std::fs::read_to_string(pdir.join("Plugins.txt")).unwrap(), "Fallout4.esm\n");

    let (code, v) = run(
        &store,
        &[
            "plugins",
            "sync",
            "--profile",
            "main",
            "--game-path",
            game.to_str().unwrap(),
            "--prefix-path",
            prefix.to_str().unwrap(),
        ],
    );
    assert_eq!(code, 0, "{v}");
    assert_eq!(v["data"]["written"], true);
    assert_eq!(
        std::fs::read_to_string(pdir.join("Plugins.txt")).unwrap(),
        "# Managed by ModSmith; unmanaged entries preserved\nFallout4.esm\n*MyMod.esp\n"
    );

    // Wrong game for phase: cp2077 profile is rejected with invalid_input.
    run(&store, &["profiles", "create", "cp", "--game", "cp2077"]);
    let (code, v) = run(&store, &["plugins", "sync", "--profile", "cp"]);
    assert_eq!(code, 2);
    assert_eq!(v["error"]["code"], "invalid_input");
}

#[test]
fn cli_studio_clothing_plugin() {
    let tmp = tempfile::tempdir().unwrap();
    let store = tmp.path().join("store");
    let out = tmp.path().join("MijnOutfit.esl");
    let out_s = out.to_str().unwrap();
    let (code, v) = run(
        &store,
        &[
            "studio",
            "plugin-clothing",
            "--out",
            out_s,
            "--name",
            "Mijn Outfit",
            "--model",
            "Meshes/Armor/MyOutfit/outfit.nif",
            "--first-person-model",
            "Meshes/Armor/MyOutfit/outfit_1st.nif",
            "--component",
            "001223C7:4",
            "--value",
            "60",
            "--weight",
            "1.5",
        ],
    );
    assert_eq!(code, 0, "{v}");
    assert_eq!(v["data"]["full_name"], "Mijn Outfit");
    assert_eq!(v["data"]["is_light"], true);
    assert_eq!(v["data"]["masters"][0], "Fallout4.esm");
    assert_eq!(v["data"]["model_male"], r"Armor\MyOutfit\outfit.nif");
    assert_eq!(
        v["data"]["first_person_male"],
        r"Armor\MyOutfit\outfit_1st.nif"
    );
    assert_eq!(
        v["data"]["first_person_female"],
        r"Armor\MyOutfit\outfit_1st.nif"
    );
    assert_eq!(v["data"]["warnings"].as_array().unwrap().len(), 0);
    assert_eq!(v["data"]["station_form_id"], 0x0010_2158u32);
    assert_eq!(v["data"]["record_signatures"]["ARMO"], 1);
    assert_eq!(v["data"]["record_signatures"]["ARMA"], 1);
    assert_eq!(v["data"]["record_signatures"]["COBJ"], 1);
    assert!(out.is_file());

    let (code, v) = run(&store, &["studio", "plugin-info", "--file", out_s]);
    assert_eq!(code, 0, "{v}");
    assert_eq!(v["data"]["total_records"], 4);
    assert_eq!(v["data"]["record_signatures"]["KYWD"], 1);

    let (code, v) = run(
        &store,
        &["studio", "plugin-records", "--file", out_s, "--sig", "COBJ", "--limit", "1"],
    );
    assert_eq!(code, 0, "{v}");
    let fields = v["data"]["records"][0]["fields"].as_array().unwrap();
    let field_hex = |sig: &str| {
        fields
            .iter()
            .find(|f| f["signature"] == sig)
            .and_then(|f| f["hex"].as_str())
            .unwrap_or("")
            .to_owned()
    };
    assert_eq!(field_hex("CNAM"), "02 08 00 01");
    assert_eq!(field_hex("BNAM"), "58 21 10 00");
    assert_eq!(field_hex("FNAM"), "00 08 00 01");

    let (code, v) = run(
        &store,
        &["studio", "plugin-records", "--file", out_s, "--sig", "ARMA", "--limit", "1"],
    );
    assert_eq!(code, 0, "{v}");
    let arma_fields = v["data"]["records"][0]["fields"].as_array().unwrap();
    let has_sig = |sig: &str| arma_fields.iter().any(|f| f["signature"] == sig);
    assert!(has_sig("MOD4") && has_sig("MO4T") && has_sig("MOD5") && has_sig("MO5T"));
}

#[test]
fn cli_studio_preset_save_and_import() {
    let tmp = tempfile::tempdir().unwrap();
    let store = tmp.path().join("store");
    let bs = tmp.path().join("bodyslide");
    std::fs::create_dir_all(bs.join("SliderSets")).unwrap();
    let bs_s = bs.to_str().unwrap();

    let (code, v) = run(
        &store,
        &[
            "studio",
            "preset-save",
            "--dir",
            bs_s,
            "--name",
            "Essie",
            "--set",
            "CBBE Body",
            "--value",
            "Breasts=80",
            "--small-value",
            "Breasts=60",
        ],
    );
    assert_eq!(code, 0, "{v}");
    assert_eq!(v["data"]["preset"]["name"], "Essie");
    assert_eq!(v["data"]["preset"]["set"], "CBBE Body");
    assert_eq!(v["data"]["preset"]["values"].as_array().unwrap().len(), 2);
    assert_eq!(v["data"]["overwritten"], false);
    let saved = bs.join("SliderPresets/Essie.xml");
    assert!(saved.is_file());

    // Saving again without --yes is a conflict (exit 4).
    let (code, v) = run(
        &store,
        &[
            "studio",
            "preset-save",
            "--dir",
            bs_s,
            "--name",
            "Essie",
            "--value",
            "Breasts=20",
        ],
    );
    assert_eq!(code, 4, "{v}");
    assert_eq!(v["error"]["code"], "conflict");

    let source = tmp.path().join("Weird.xml");
    std::fs::write(
        &source,
        r#"<SliderPresets><Preset name="Weird" set="3BA Body"><SetSlider name="Breasts" size="big" value="70"/><SetSlider name="3BABreasts" size="big" value="100"/></Preset></SliderPresets>"#,
    )
    .unwrap();
    let (code, v) = run(
        &store,
        &[
            "studio",
            "preset-import",
            "--dir",
            bs_s,
            "--file",
            source.to_str().unwrap(),
        ],
    );
    assert_eq!(code, 0, "{v}");
    assert_eq!(v["data"]["presets"][0], "Weird");
    assert!(bs.join("SliderPresets/Weird.xml").is_file());

    let (code, v) = run(&store, &["studio", "presets", "--dir", bs_s]);
    assert_eq!(code, 0, "{v}");
    let names: Vec<&str> = v["data"]["presets"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| p["name"].as_str().unwrap())
        .collect();
    assert!(names.contains(&"Essie") && names.contains(&"Weird"));
}

#[test]
fn cli_play_dry_run_plans_cp2077_modded_launch() {
    let tmp = tempfile::tempdir().unwrap();
    let store = tmp.path().join("store");
    let game = tmp.path().join("Cyberpunk 2077");
    std::fs::create_dir_all(game.join("bin/x64")).unwrap();
    std::fs::write(game.join("REDprelauncher.exe"), b"launcher").unwrap();
    std::fs::create_dir_all(game.join("tools/redmod/bin")).unwrap();
    std::fs::write(game.join("tools/redmod/bin/redMod.exe"), b"redmod").unwrap();
    std::fs::write(game.join("tools/redmod/metadata.json"), b"{}").unwrap();
    let game_s = game.to_str().unwrap();

    let (code, v) = run(&store, &["profiles", "create", "cp", "--game", "cp2077"]);
    assert_eq!(code, 0, "{v}");
    let (code, v) = run(
        &store,
        &["play", "--profile", "cp", "--game-path", game_s, "--dry-run"],
    );
    assert_eq!(code, 0, "{v}");
    assert_eq!(v["data"]["dry_run"], true);
    assert_eq!(v["data"]["launched"], false);
    assert_eq!(v["data"]["deploy"]["dry_run"], true);
    assert_eq!(v["data"]["launch"]["modded"], true);
    assert_eq!(v["data"]["launch"]["steam_args"], serde_json::json!(["-applaunch", "1091500", "-modded"]));
    assert_eq!(v["data"]["launch"]["display"], "steam -applaunch 1091500 -modded");
    assert_eq!(v["data"]["launch"]["fallback_url"], "steam://run/1091500//-modded");

    let plain_game = tmp.path().join("Plain Cyberpunk");
    std::fs::create_dir_all(plain_game.join("bin/x64")).unwrap();
    let (code, v) = run(
        &store,
        &[
            "play",
            "--profile",
            "cp",
            "--game-path",
            plain_game.to_str().unwrap(),
            "--dry-run",
        ],
    );
    assert_eq!(code, 0, "{v}");
    assert_eq!(v["data"]["launch"]["modded"], false);
    assert_eq!(v["data"]["launch"]["steam_args"], serde_json::json!(["-applaunch", "1091500"]));
    assert_eq!(v["data"]["launch"]["fallback_url"], "steam://rungameid/1091500");
}

#[test]
fn cli_collection_tools_list_and_run() {
    use std::os::unix::fs::PermissionsExt;
    let tmp = tempfile::tempdir().unwrap();
    let store = tmp.path().join("store");
    let game = tmp.path().join("Fallout 4");
    std::fs::create_dir_all(game.join("Data")).unwrap();
    std::fs::create_dir_all(game.join("tools")).unwrap();
    std::fs::create_dir_all(game.join("work")).unwrap();
    let script = game.join("tools/hello.sh");
    std::fs::write(
        &script,
        "#!/bin/sh\nprintf '%s|%s|%s\\n' \"$1\" \"$FOO\" \"$PWD\"\n",
    )
    .unwrap();
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
    let failing_script = game.join("tools/fail.sh");
    std::fs::write(&failing_script, "#!/bin/sh\necho nope >&2\nexit 3\n").unwrap();
    std::fs::set_permissions(&failing_script, std::fs::Permissions::from_mode(0o755)).unwrap();
    let (code, v) = run(&store, &["profiles", "create", "main", "--game", "fo4"]);
    assert_eq!(code, 0, "{v}");
    let state_dir = store.join("state/collections");
    std::fs::create_dir_all(&state_dir).unwrap();
    std::fs::write(
        state_dir.join("main.json"),
        serde_json::to_vec(&serde_json::json!({
            "profile": "main",
            "game": "fo4",
            "domain": "fallout4",
            "slug": "tools-test",
            "name": "Tools Collection",
            "revision": 1,
            "revision_id": 1,
            "collection_id": 1,
            "installed_at": 0,
            "manifest": {
                "info": {"name": "Tools Collection", "domainName": "fallout4"},
                "mods": [],
                "tools": [{
                    "name": "Hello Tool",
                    "exe": "tools/hello.sh",
                    "args": ["one"],
                    "cwd": "work",
                    "env": {"FOO": "bar"},
                    "detach": false
                }, {
                    "name": "Missing Tool",
                    "exe": "tools/missing.sh"
                }, {
                    "name": "Fail Tool",
                    "exe": "tools/fail.sh"
                }]
            },
            "collection_tools": ["Hello Tool", "Missing Tool", "Fail Tool"]
        }))
        .unwrap(),
    )
    .unwrap();
    let game_s = game.to_str().unwrap();

    let (code, v) = run(
        &store,
        &["collections", "tools", "--profile", "main", "--game-path", game_s],
    );
    assert_eq!(code, 0, "{v}");
    assert_eq!(v["data"]["tools"].as_array().unwrap().len(), 3);
    assert_eq!(v["data"]["tools"][0]["runner"], "native");
    assert_eq!(v["data"]["tools"][0]["exists"], true);
    assert_eq!(v["data"]["tools"][1]["exists"], false);
    assert_eq!(v["data"]["tools"][2]["exists"], true);

    let (code, v) = run(
        &store,
        &[
            "collections",
            "run-tool",
            "--profile",
            "main",
            "--game-path",
            game_s,
            "Hello Tool",
            "--dry-run",
        ],
    );
    assert_eq!(code, 0, "{v}");
    assert_eq!(v["data"]["dry_run"], true);
    assert_eq!(v["data"]["launched"], false);
    assert_eq!(v["data"]["runner"], "native");
    assert!(v["data"]["display"].as_str().unwrap().contains("tools/hello.sh"));

    let (code, v) = run(
        &store,
        &[
            "collections",
            "run-tool",
            "--profile",
            "main",
            "--game-path",
            game_s,
            "Hello Tool",
        ],
    );
    assert_eq!(code, 2, "must require --yes: {v}");
    assert_eq!(v["error"]["code"], "invalid_input");

    let (code, v) = run(
        &store,
        &[
            "collections",
            "run-tool",
            "--profile",
            "main",
            "--game-path",
            game_s,
            "Hello Tool",
            "--yes",
        ],
    );
    assert_eq!(code, 0, "{v}");
    assert_eq!(v["data"]["launched"], true);
    assert_eq!(v["data"]["success"], true);
    assert_eq!(v["data"]["exit_code"], 0);
    let output = v["data"]["output"].as_str().unwrap();
    assert!(output.contains("one|bar|"), "{output}");
    assert!(output.trim().ends_with("/work"), "{output}");

    let (code, v) = run(
        &store,
        &[
            "collections",
            "run-tool",
            "--profile",
            "main",
            "--game-path",
            game_s,
            "Missing Tool",
            "--yes",
        ],
    );
    assert_eq!(code, 3, "{v}");
    assert_eq!(v["error"]["code"], "not_found");

    let (code, v) = run(
        &store,
        &[
            "collections",
            "run-tool",
            "--profile",
            "main",
            "--game-path",
            game_s,
            "Fail Tool",
            "--yes",
        ],
    );
    assert_eq!(code, 1, "tool exit failure must fail the CLI: {v}");
    assert_eq!(v["ok"], false);
    let message = v["error"]["message"].as_str().unwrap();
    assert!(message.contains("exit 3"), "{message}");
    assert!(message.contains("nope"), "{message}");
}

#[test]
fn cli_games_add_disable_enable_and_detect() {
    let tmp = tempfile::tempdir().unwrap();
    let store = tmp.path().join("store");
    let config = tmp.path().join("config");
    let game = tmp.path().join("Cyberpunk 2077");
    std::fs::create_dir_all(game.join("bin/x64")).unwrap();
    let game_s = game.to_str().unwrap();
    let run_cfg = |args: &[&str]| -> (i32, Value) {
        let output = Command::new(bin())
            .arg("--json")
            .args(args)
            .env("MODSMITH_DATA_DIR", &store)
            .env("MODSMITH_CONFIG_DIR", &config)
            .env_remove("MODSMITH_CP2077_PATH")
            .env_remove("MODSMITH_FO4_PATH")
            .env_remove("MODSMITH_STARFIELD_PATH")
            .output()
            .unwrap();
        let code = output.status.code().unwrap_or(-1);
        let value: Value = serde_json::from_slice(&output.stdout).unwrap_or_else(|e| {
            panic!(
                "invalid JSON from {args:?}: {e}\nstdout: {}\nstderr: {}",
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr)
            )
        });
        (code, value)
    };

    let (code, v) = run_cfg(&["games", "add", "cp2077", "--path", game_s]);
    assert_eq!(code, 0, "{v}");
    assert_eq!(v["data"]["game"], "cp2077");
    let entry = v["data"]["registry"]
        .as_array()
        .unwrap()
        .iter()
        .find(|entry| entry["id"] == "cp2077")
        .unwrap();
    assert_eq!(entry["managed"], true);
    assert_eq!(entry["configured_path"], game_s);
    assert_eq!(entry["install"]["source"], "config");

    let (code, v) = run_cfg(&["games", "detect"]);
    assert_eq!(code, 0, "{v}");
    assert!(v["data"]["games"]
        .as_array()
        .unwrap()
        .iter()
        .any(|game| game["id"] == "cp2077" && game["source"] == "config"));

    let (code, v) = run_cfg(&["profiles", "create", "cp", "--game", "cp2077"]);
    assert_eq!(code, 0, "{v}");
    let (code, v) = run_cfg(&["games", "disable", "cp2077"]);
    assert_eq!(code, 0, "{v}");
    assert_eq!(v["data"]["managed"], false);
    let (code, v) = run_cfg(&["games", "detect"]);
    assert_eq!(code, 0, "{v}");
    assert!(!v["data"]["games"]
        .as_array()
        .unwrap()
        .iter()
        .any(|game| game["id"] == "cp2077"));
    let (code, v) = run_cfg(&["deploy", "--profile", "cp", "--dry-run"]);
    assert_eq!(code, 2, "disabled game deploy must be rejected: {v}");
    assert_eq!(v["error"]["code"], "invalid_input");
    assert!(v["error"]["message"].as_str().unwrap().contains("not managed"));

    let (code, v) = run_cfg(&["games", "enable", "cp2077"]);
    assert_eq!(code, 0, "{v}");
    assert_eq!(v["data"]["managed"], true);
    let (code, v) = run_cfg(&["deploy", "--profile", "cp", "--dry-run"]);
    assert_eq!(code, 0, "{v}");
    assert_eq!(v["data"]["dry_run"], true);

    let (code, v) = run_cfg(&["games", "add", "nope", "--path", game_s]);
    assert_eq!(code, 2, "{v}");
    assert_eq!(v["error"]["code"], "invalid_input");
}

#[test]
fn cli_config_downloads_dir_preference() {
    let tmp = tempfile::tempdir().unwrap();
    let store = tmp.path().join("store");
    let config = tmp.path().join("config");
    let downloads = tmp.path().join("external-downloads");
    std::fs::create_dir_all(&downloads).unwrap();
    let downloads_canonical = std::fs::canonicalize(&downloads).unwrap();
    let missing = tmp.path().join("does-not-exist");
    let run_cfg = |args: &[&str]| -> (i32, Value) {
        let output = Command::new(bin())
            .arg("--json")
            .args(args)
            .env("MODSMITH_DATA_DIR", &store)
            .env("MODSMITH_CONFIG_DIR", &config)
            .env_remove("MODSMITH_FO4_PATH")
            .env_remove("MODSMITH_NEXUS_KEY")
            .output()
            .unwrap();
        let code = output.status.code().unwrap_or(-1);
        let value: Value = serde_json::from_slice(&output.stdout).unwrap_or_else(|e| {
            panic!(
                "invalid JSON from {args:?}: {e}\nstdout: {}\nstderr: {}",
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr)
            )
        });
        (code, value)
    };

    let (code, v) = run_cfg(&[
        "config",
        "set",
        "--downloads-dir",
        downloads_canonical.to_str().unwrap(),
    ]);
    assert_eq!(code, 0, "{v}");
    assert_eq!(
        v["data"]["paths"]["downloads_dir"],
        downloads_canonical.to_str().unwrap()
    );
    assert_eq!(
        v["data"]["effective_downloads_dir"],
        downloads_canonical.to_str().unwrap()
    );

    let (code, v) = run_cfg(&["config", "show"]);
    assert_eq!(code, 0, "{v}");
    assert_eq!(
        v["data"]["paths"]["downloads_dir"],
        downloads_canonical.to_str().unwrap()
    );
    assert_eq!(
        v["data"]["effective_downloads_dir"],
        downloads_canonical.to_str().unwrap()
    );

    let (code, v) = run_cfg(&[
        "config",
        "set",
        "--downloads-dir",
        missing.to_str().unwrap(),
    ]);
    assert_eq!(code, 2, "{v}");
    assert_eq!(v["error"]["code"], "invalid_input");
    assert!(
        v["error"]["message"]
            .as_str()
            .unwrap()
            .contains("downloads directory is not a directory"),
        "{v}"
    );

    let (code, v) = run_cfg(&["config", "set", "--clear-downloads-dir"]);
    assert_eq!(code, 0, "{v}");
    assert!(v["data"]["paths"].get("downloads_dir").is_none() || v["data"]["paths"]["downloads_dir"].is_null());
    assert_eq!(
        v["data"]["effective_downloads_dir"],
        store.join("downloads").display().to_string()
    );
}

fn run_with_fo4(store: &Path, game: &Path, args: &[&str]) -> (i32, Value) {
    let output = Command::new(bin())
        .arg("--json")
        .args(args)
        .env("MODSMITH_DATA_DIR", store)
        .env("MODSMITH_FO4_PATH", game)
        .env_remove("MODSMITH_NEXUS_KEY")
        .output()
        .unwrap();
    let code = output.status.code().unwrap_or(-1);
    let value: Value = serde_json::from_slice(&output.stdout).unwrap_or_else(|e| {
        panic!(
            "invalid JSON from {args:?}: {e}\nstdout: {}\nstderr: {}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        )
    });
    (code, value)
}

fn push_zstring(bytes: &mut Vec<u8>, text: &str) {
    bytes.extend_from_slice(text.as_bytes());
    bytes.push(0);
}

fn push_sub(build: &mut Vec<u8>, sig: &[u8; 4], data: &[u8]) {
    build.extend_from_slice(sig);
    build.extend_from_slice(&(data.len() as u16).to_le_bytes());
    build.extend_from_slice(data);
}

fn push_test_record(
    build: &mut Vec<u8>,
    sig: &[u8; 4],
    fid: u32,
    fields: &[(&[u8; 4], Vec<u8>)],
) {
    let mut data = Vec::new();
    for (fsig, value) in fields {
        push_sub(&mut data, fsig, value);
    }
    build.extend_from_slice(sig);
    build.extend_from_slice(&(data.len() as u32).to_le_bytes());
    build.extend_from_slice(&0u32.to_le_bytes());
    build.extend_from_slice(&fid.to_le_bytes());
    build.extend_from_slice(&[0u8; 8]);
    build.extend_from_slice(&data);
}

type CliTestField<'a> = (&'a [u8; 4], Vec<u8>);
type CliTestRecord<'a> = (&'a [u8; 4], u32, Vec<CliTestField<'a>>);

fn build_test_plugin(masters: &[&str], records: &[CliTestRecord<'_>]) -> Vec<u8> {
    let mut header = Vec::new();
    push_sub(&mut header, b"HEDR", &[0u8; 12]);
    for master in masters {
        let mut value = Vec::new();
        push_zstring(&mut value, master);
        push_sub(&mut header, b"MAST", &value);
    }
    let mut bytes = Vec::new();
    bytes.extend_from_slice(b"TES4");
    bytes.extend_from_slice(&(header.len() as u32).to_le_bytes());
    bytes.extend_from_slice(&[0u8; 16]);
    bytes.extend_from_slice(&header);
    if records.is_empty() {
        return bytes;
    }
    let mut group = Vec::new();
    for (sig, fid, fields) in records {
        push_test_record(&mut group, sig, *fid, fields);
    }
    let mut wrapper = Vec::new();
    wrapper.extend_from_slice(b"GRUP");
    wrapper.extend_from_slice(&((24 + group.len()) as u32).to_le_bytes());
    wrapper.extend_from_slice(&[0u8; 16]);
    wrapper.extend_from_slice(&group);
    bytes.extend_from_slice(&wrapper);
    bytes
}

#[test]
fn cli_menurepair_check_and_apply() {
    let tmp = tempfile::tempdir().unwrap();
    let store = tmp.path().join("store");
    let game = tmp.path().join("game");
    let data = game.join("Data");
    std::fs::create_dir_all(&data).unwrap();
    let mut z = Vec::new();
    push_zstring(&mut z, "WorkshopMenu01Raider");
    let raider = z;
    let mut z = Vec::new();
    push_zstring(&mut z, "WorkshopMenu01CreationClub");
    let creation_club = z;
    let base = build_test_plugin(
        &[],
        &[
            (
                b"FLST",
                0x0000_2002,
                vec![(b"EDID", raider)],
            ),
            (
                b"FLST",
                0x0000_2003,
                vec![(b"EDID", creation_club)],
            ),
            (
                b"FLST",
                0x0010_6DA2,
                vec![
                    (b"EDID", {
                        let mut v = Vec::new();
                        push_zstring(&mut v, "WorkshopMenuMain");
                        v
                    }),
                    (b"FULL", {
                        let mut v = Vec::new();
                        push_zstring(&mut v, "Workshop");
                        v
                    }),
                    (b"LNAM", 0x0000_2002u32.to_le_bytes().to_vec()),
                    (b"LNAM", 0x0000_2003u32.to_le_bytes().to_vec()),
                ],
            ),
        ],
    );
    std::fs::write(data.join("Fallout4.esm"), base).unwrap();
    let old = build_test_plugin(
        &["Fallout4.esm"],
        &[
            (
                b"KYWD",
                0x0100_0800,
                vec![(b"EDID", {
                    let mut v = Vec::new();
                    push_zstring(&mut v, "OldMenu");
                    v
                })],
            ),
            (
                b"FLST",
                0x0010_6DA2,
                vec![
                    (b"EDID", {
                        let mut v = Vec::new();
                        push_zstring(&mut v, "WorkshopMenuMain");
                        v
                    }),
                    (b"FULL", {
                        let mut v = Vec::new();
                        push_zstring(&mut v, "Workshop");
                        v
                    }),
                    (b"LNAM", 0x0000_2002u32.to_le_bytes().to_vec()),
                    (b"LNAM", 0x0100_0800u32.to_le_bytes().to_vec()),
                ],
            ),
        ],
    );
    let archive = tmp.path().join("old.zip");
    make_zip(&archive, &[("Data/Old.esp", &old)]);
    let (code, v) = run_with_fo4(&store, &game, &["mods", "add", archive.to_str().unwrap()]);
    assert_eq!(code, 0, "{v}");
    let mod_id = v["data"]["record"]["id"].as_str().unwrap().to_owned();
    let (code, v) = run_with_fo4(&store, &game, &["profiles", "create", "fo4test", "--game", "fo4"]);
    assert_eq!(code, 0, "{v}");
    let (code, v) = run_with_fo4(&store, &game, &["profiles", "enable", "fo4test", &mod_id]);
    assert_eq!(code, 0, "{v}");

    let (code, v) = run_with_fo4(&store, &game, &["menurepair", "check", "--profile", "fo4test"]);
    assert_eq!(code, 0, "{v}");
    assert_eq!(v["data"]["menus_checked"], 3);
    assert_eq!(v["data"]["menus_with_issues"], 1);
    let main = v["data"]["menus"]
        .as_array()
        .unwrap()
        .iter()
        .find(|menu| menu["key"] == "fallout4.esm:106da2")
        .unwrap();
    assert_eq!(main["needs_repair"], true);
    assert_eq!(main["missing_vanilla"][0]["key"], "fallout4.esm:002003");

    let (code, v) = run_with_fo4(
        &store,
        &game,
        &["menurepair", "apply", "--profile", "fo4test", "--dry-run"],
    );
    assert_eq!(code, 0, "{v}");
    assert_eq!(v["data"]["dry_run"], true);
    assert_eq!(v["data"]["menus_patched"], 1);
    assert_eq!(v["data"]["entries_total"], 3);
    assert!(!store.join("state/menu_repair.json").exists());

    let (code, v) = run_with_fo4(
        &store,
        &game,
        &["menurepair", "apply", "--profile", "fo4test"],
    );
    assert_eq!(code, 0, "{v}");
    assert_eq!(v["data"]["created"], true);
    assert_eq!(v["data"]["enabled"], true);
    let plugin_path = v["data"]["plugin_path"].as_str().unwrap().to_owned();
    let records = modsmith_core::records::read_plugin_records(Path::new(&plugin_path)).unwrap();
    let flst = records
        .iter()
        .find(|(_, record)| record.signature == "FLST")
        .map(|(_, record)| record)
        .unwrap();
    assert_eq!(flst.raw_form_id, 0x0010_6DA2);
    let lnam: Vec<u32> = flst
        .fields
        .iter()
        .filter(|field| field.signature == "LNAM")
        .map(|field| u32::from_le_bytes(field.data[..4].try_into().unwrap()))
        .collect();
    assert_eq!(lnam, vec![0x0000_2002, 0x0000_2003, 0x0100_0800]);

    let (code, v) = run_with_fo4(&store, &game, &["menurepair", "check", "--profile", "fo4test"]);
    assert_eq!(code, 0, "{v}");
    assert_eq!(v["data"]["menus_with_issues"], 0);
}
