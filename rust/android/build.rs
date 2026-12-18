use std::path::PathBuf;

/// Reads icons/icons.txt (id | name a line; # starts a comment) and writes, into OUT_DIR,
/// app_icons.slint (the names and preview pictures Settings > App icon shows) and
/// app_icons.rs (the ids, in the same order, for src/lib.rs).
fn app_icons(out: &PathBuf) {
    let dir = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap()).join("icons");
    println!("cargo:rerun-if-changed={}", dir.join("icons.txt").display());
    let text = std::fs::read_to_string(dir.join("icons.txt")).expect("icons/icons.txt");
    let mut ids = Vec::new();
    let mut names = Vec::new();
    let mut pictures = Vec::new();
    for line in text.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with('#')) {
        let (id, name) = line.split_once('|').expect("icons.txt: each line is id | name");
        let (id, name) = (id.trim(), name.trim());
        assert!(
            !id.is_empty() && id.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_'),
            "icons.txt: icon id {id:?} must be a-z, 0-9 and _"
        );
        let preview = dir.join(id).join("preview.png");
        assert!(preview.exists(), "icons/{id}/preview.png is missing: run python3 icons/make_icons.py");
        println!("cargo:rerun-if-changed={}", preview.display());
        ids.push(format!("{id:?}"));
        names.push(format!("{name:?}"));
        pictures.push(format!("@image-url({:?})", preview.display().to_string()));
    }
    assert!(!ids.is_empty(), "icons/icons.txt lists no icons");
    let slint = format!(
        "// Made by build.rs from icons/icons.txt.\nexport global AppIcons {{\n    out property <[string]> names: [{}];\n    out property <[image]> pictures: [{}];\n}}\n",
        names.join(", "),
        pictures.join(", ")
    );
    std::fs::write(out.join("app_icons.slint"), slint).unwrap();
    let rust = format!("/// The app icons' ids, as icons/icons.txt lists them; the first is the default.\npub const APP_ICONS: &[&str] = &[{}];\n", ids.join(", "));
    std::fs::write(out.join("app_icons.rs"), rust).unwrap();
}

fn main() {
    let out = PathBuf::from(std::env::var("OUT_DIR").unwrap());
    app_icons(&out);
    let config = slint_build::CompilerConfiguration::new().with_style("material".into()).with_include_paths(vec![out]);
    slint_build::compile_with_config("ui/app.slint", config).expect("Slint build failed");
    // The release workflow sets this to the run number, which is also the release's build-N,
    // so the app can tell when a newer build is out (src/appcheck.rs).
    println!("cargo:rerun-if-env-changed=TRAINPLANNER_BUILD");

    // Slint's Android backend draws with Skia, compiled C++ that expects the NDK's shared
    // C++ runtime. Link it so the library declares the dependency; build-apk.sh puts
    // libc++_shared.so into the APK next to it.
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("android") {
        println!("cargo:rustc-link-lib=c++_shared");
    }
}
