use std::path::PathBuf;

include!("build_icons.rs");

fn main() {
    let out = PathBuf::from(std::env::var("OUT_DIR").unwrap());
    app_icons(&PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap()).join("icons"), &out);
    // The debug info lets src/access.rs walk the elements for TalkBack.
    let config = slint_build::CompilerConfiguration::new().with_style("material".into()).with_include_paths(vec![out]).with_debug_info(true);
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
