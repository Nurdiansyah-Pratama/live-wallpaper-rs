use std::path::PathBuf;

fn main() {
    println!("cargo:rerun-if-changed=ui.manifest");
    if std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc") {
        let manifest = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap()).join("ui.manifest");
        println!("cargo:rustc-link-arg-bin=wallpaper_ui=/MANIFEST:EMBED");
        println!(
            "cargo:rustc-link-arg-bin=wallpaper_ui=/MANIFESTINPUT:{}",
            manifest.display()
        );
    }
}
