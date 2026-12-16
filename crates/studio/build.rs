use std::path::PathBuf;

fn main() {
    let manifest_dir = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap());
    let nifly_dir = manifest_dir.join("../../vendor/nifly");
    let nifly_src = nifly_dir.join("src");
    let nifly_include = nifly_dir.join("include");
    let nifly_external = nifly_dir.join("external");

    let mut sources: Vec<PathBuf> = std::fs::read_dir(&nifly_src)
        .expect("vendor/nifly/src missing: run `git submodule update --init`")
        .filter_map(|entry| entry.ok().map(|e| e.path()))
        .filter(|path| path.extension().is_some_and(|ext| ext == "cpp"))
        .collect();
    sources.sort();
    sources.push(manifest_dir.join("cpp/nif_shim.cpp"));
    for source in &sources {
        println!("cargo:rerun-if-changed={}", source.display());
    }

    cc::Build::new()
        .cpp(true)
        .std("c++17")
        .include(&nifly_include)
        .include(&nifly_external)
        .include(manifest_dir.join("cpp"))
        .files(&sources)
        .warnings(false)
        .compile("nifly_shim");
}
