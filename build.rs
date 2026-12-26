use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

fn find_rc() -> Option<PathBuf> {
    if let Some(rc) = env::var_os("RC") {
        let p = PathBuf::from(rc);
        if p.is_file() {
            return Some(p);
        }
    }
    let kits = Path::new(r"C:\Program Files (x86)\Windows Kits\10\bin");
    if let Ok(entries) = fs::read_dir(kits) {
        let mut versions: Vec<PathBuf> = entries
            .filter_map(|e| e.ok().map(|e| e.path()))
            .filter(|p| p.is_dir())
            .collect();
        versions.sort();
        versions.reverse();
        for v in versions {
            for arch in ["x64", "x86"] {
                let candidate = v.join(arch).join("rc.exe");
                if candidate.is_file() {
                    return Some(candidate);
                }
            }
        }
    }
    for name in ["llvm-rc.exe", "rc.exe"] {
        if Command::new(name).arg("/?").output().is_ok() {
            return Some(PathBuf::from(name));
        }
    }
    None
}

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=assets/app.ico");
    println!("cargo:rerun-if-changed=app.manifest");

    let manifest_dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR").unwrap());
    let out_dir = PathBuf::from(env::var("OUT_DIR").unwrap());

    // 把 ico 复制到 ASCII 的 OUT_DIR 再交给 rc/llvm-rc，规避中文工程路径。
    let ico = out_dir.join("brightctl.ico");
    fs::copy(manifest_dir.join("assets/app.ico"), &ico)
        .expect("copy assets/app.ico to OUT_DIR failed");
    let rc_file = out_dir.join("brightctl.rc");
    fs::write(&rc_file, "1 ICON \"brightctl.ico\"\n").expect("write brightctl.rc failed");
    let res_file = out_dir.join("brightctl.res");

    if let Some(rc) = find_rc() {
        let status = Command::new(&rc)
            .current_dir(&out_dir)
            .arg("/nologo")
            .arg("/fo")
            .arg(&res_file)
            .arg(&rc_file)
            .status();
        match status {
            Ok(s) if s.success() => {
                println!("cargo:rustc-link-arg-bins={}", res_file.display());
            }
            Ok(s) => println!(
                "cargo:warning=rc failed ({s}); building without embedded icon resource"
            ),
            Err(e) => println!(
                "cargo:warning=could not launch {}: {e}; building without embedded icon resource",
                rc.display()
            ),
        }
    } else {
        println!("cargo:warning=no rc.exe / llvm-rc.exe found; building without embedded icon resource");
    }

    // PerMonitorV2 + Common Controls v6 + asInvoker。
    println!("cargo:rustc-link-arg-bins=/MANIFEST:EMBED");
    println!("cargo:rustc-link-arg-bins=/MANIFESTUAC:level='asInvoker' uiAccess='false'");
    println!(
        "cargo:rustc-link-arg-bins=/MANIFESTINPUT:{}",
        manifest_dir.join("app.manifest").display()
    );
}