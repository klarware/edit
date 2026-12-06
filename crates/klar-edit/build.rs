use std::env;
use std::fs;
use std::path::PathBuf;
use std::process::Command;

fn main() {
    println!("cargo:rerun-if-changed=assets/klar-edit.ico");

    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }

    let manifest_dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR").unwrap());
    let out_dir = PathBuf::from(env::var("OUT_DIR").unwrap());
    let ico_path = manifest_dir.join("assets").join("klar-edit.ico");
    let ico_str = ico_path.to_string_lossy().replace('\\', "/");

    let rc_path = out_dir.join("klar-edit.rc");
    fs::write(&rc_path, format!("1 ICON \"{ico_str}\"\n")).expect("write .rc file");

    let target_env = env::var("CARGO_CFG_TARGET_ENV").unwrap_or_default();
    if target_env == "msvc" {
        let res_path = out_dir.join("klar-edit.res");
        let status = Command::new("rc.exe")
            .args(["/nologo", "/fo"])
            .arg(&res_path)
            .arg(&rc_path)
            .status()
            .expect("failed to run rc.exe (Windows SDK Resource Compiler)");
        assert!(status.success(), "rc.exe failed to compile icon resource");
        println!("cargo:rustc-link-arg={}", res_path.display());
    } else {
        let obj_path = out_dir.join("klar-edit-icon.o");
        let windres = if env::var("CARGO_CFG_TARGET_ARCH").as_deref() == Ok("x86") {
            "i686-w64-mingw32-windres"
        } else {
            "x86_64-w64-mingw32-windres"
        };
        let status = Command::new(windres)
            .arg(&rc_path)
            .arg("-O")
            .arg("coff")
            .arg("-o")
            .arg(&obj_path)
            .status()
            .or_else(|_| {
                Command::new("windres")
                    .arg(&rc_path)
                    .arg("-O")
                    .arg("coff")
                    .arg("-o")
                    .arg(&obj_path)
                    .status()
            })
            .expect("failed to run windres to embed Windows icon");
        assert!(status.success(), "windres failed to compile icon resource");
        println!("cargo:rustc-link-arg={}", obj_path.display());
    }
}
