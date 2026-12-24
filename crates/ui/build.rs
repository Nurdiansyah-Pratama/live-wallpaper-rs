use std::path::{Path, PathBuf};
use std::process::Command;

fn find_rc_exe() -> Option<PathBuf> {
    if Command::new("rc.exe").arg("/?").output().is_ok() {
        return Some(PathBuf::from("rc.exe"));
    }
    let kits_bin = Path::new(r"C:\Program Files (x86)\Windows Kits\10\bin");
    let mut versions: Vec<PathBuf> = std::fs::read_dir(kits_bin)
        .ok()?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.join(r"x64\rc.exe").exists())
        .collect();
    versions.sort();
    versions.pop().map(|v| v.join(r"x64\rc.exe"))
}

fn main() {
    println!("cargo:rerun-if-changed=ui.manifest");
    println!("cargo:rerun-if-changed=app.rc");
    println!("cargo:rerun-if-changed=../../assets/live-wallpaper.ico");

    if std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc") {
        let manifest_dir = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap());
        let manifest = manifest_dir.join("ui.manifest");
        println!("cargo:rustc-link-arg-bin=wallpaper_ui=/MANIFEST:EMBED");
        println!(
            "cargo:rustc-link-arg-bin=wallpaper_ui=/MANIFESTINPUT:{}",
            manifest.display()
        );

        if let Some(rc) = find_rc_exe() {
            let out_dir = PathBuf::from(std::env::var("OUT_DIR").unwrap());
            let res_path = out_dir.join("app.res");
            let rc_path = manifest_dir.join("app.rc");
            let status = Command::new(rc)
                .args(["/nologo", "/fo"])
                .arg(&res_path)
                .arg(&rc_path)
                .status();
            if matches!(status, Ok(s) if s.success()) && res_path.exists() {
                println!("cargo:rustc-link-arg-bin=wallpaper_ui={}", res_path.display());
            }
        }
    }
}
