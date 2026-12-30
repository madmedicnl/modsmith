use std::path::Path;

use modsmith_core::config;
use modsmith_core::download;
use modsmith_core::store::Store;

#[test]
fn custom_downloads_dir_is_persisted_and_used() {
    let tmp = tempfile::tempdir().unwrap();
    let data = tmp.path().join("data");
    let config_dir = tmp.path().join("config");
    let custom = tmp.path().join("external-downloads");
    std::fs::create_dir_all(&custom).unwrap();

    // SAFETY: this integration test binary contains only this test, so no
    // concurrent thread in this process reads or writes the environment.
    unsafe {
        std::env::set_var("MODSMITH_DATA_DIR", &data);
        std::env::set_var("MODSMITH_CONFIG_DIR", &config_dir);
    }

    let custom_canonical = std::fs::canonicalize(&custom).unwrap();
    let saved = config::set_downloads_dir(Some(&custom)).unwrap();
    assert_eq!(
        saved.configured_downloads_dir().as_deref(),
        Some(custom_canonical.as_path())
    );

    let store = Store::open_default().unwrap();
    assert_eq!(store.downloads_dir(), custom_canonical);
    let archive = store.downloads_dir().join("fallout4").join("123").join("probe.zip");
    std::fs::create_dir_all(archive.parent().unwrap()).unwrap();
    std::fs::write(&archive, b"probe").unwrap();

    let entries = download::list_downloads(&store).unwrap();
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].relative_path, "fallout4/123/probe.zip");
    assert_eq!(entries[0].path, archive.display().to_string());

    download::delete_download_file(&store, &archive).unwrap();
    assert!(!archive.exists());
    assert!(!store.downloads_dir().join("fallout4").exists());
    assert!(data.join("downloads").exists());

    let cleared = config::set_downloads_dir(None).unwrap();
    assert_eq!(cleared.configured_downloads_dir(), None);
    assert_eq!(store.downloads_dir(), data.join("downloads"));

    let missing = tmp.path().join("missing-downloads");
    let error = config::set_downloads_dir(Some(&missing)).unwrap_err();
    assert!(error.to_string().contains("not a directory"));

    // A configured directory that disappears is an explicit error, not
    // silently recreated on the main filesystem.
    config::set_downloads_dir(Some(&custom)).unwrap();
    std::fs::remove_dir_all(&custom).unwrap();
    let error = store.ensure_downloads_dir().unwrap_err();
    assert!(
        error
            .to_string()
            .contains("downloads directory is not available"),
        "{error}"
    );
    assert!(!Path::new(&custom).exists());
}
