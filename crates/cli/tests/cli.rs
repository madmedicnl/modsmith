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
