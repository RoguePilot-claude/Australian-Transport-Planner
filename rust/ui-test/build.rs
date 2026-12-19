// Compiles the Android app's UI for the computer, with the debug information Slint's testing
// backend needs to find elements by type.
use std::path::PathBuf;

include!("../android/build_icons.rs");

fn main() {
    let out = PathBuf::from(std::env::var("OUT_DIR").unwrap());
    let android = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap()).join("../android");
    app_icons(&android.join("icons"), &out);
    let config = slint_build::CompilerConfiguration::new()
        .with_style("material".into())
        .with_include_paths(vec![out])
        .with_debug_info(true);
    slint_build::compile_with_config(android.join("ui/app.slint"), config)
        .expect("Slint build failed");
}
