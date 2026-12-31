//! Build `blood/cabi` (`backmux.cabi`) as a self-contained C11 static library
//! (`libbackmux_blood.a`) and watch embedded Monty recipe scripts & hybrid font pack.
use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

fn locate_blood() -> PathBuf {
    if let Ok(explicit) = env::var("BLOOD") {
        let p = PathBuf::from(explicit);
        if p.is_file() {
            return p;
        }
    }
    if let Ok(home) = env::var("HOME") {
        let candidate = Path::new(&home).join(".blood/bin/blood");
        if candidate.is_file() {
            return candidate;
        }
    }
    PathBuf::from("blood")
}

fn emit_rerun_tree(dir: &Path) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    let mut paths: Vec<PathBuf> = entries.filter_map(|e| e.ok().map(|e| e.path())).collect();
    paths.sort();
    for path in paths {
        let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        if matches!(name, ".git" | "target" | ".blood-cache") {
            continue;
        }
        if path.is_dir() {
            emit_rerun_tree(&path);
        } else if path.extension().and_then(|e| e.to_str()) == Some("blood")
            || name == "package.lock"
            || path.extension().and_then(|e| e.to_str()) == Some("svg")
        {
            println!("cargo:rerun-if-changed={}", path.display());
        }
    }
}

fn main() {
    println!("cargo:rerun-if-changed=../../scripts/recipes");
    println!("cargo:rerun-if-changed=assets/font_pack.zst");
    println!("cargo:rerun-if-env-changed=BLOOD");
    println!("cargo:rerun-if-env-changed=OPT_LEVEL");
    println!("cargo:rerun-if-env-changed=PROFILE");

    let manifest_dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"));
    let blood_dir = manifest_dir
        .join("../../blood")
        .canonicalize()
        .expect("blood workspace directory missing at ../../blood");
    emit_rerun_tree(&blood_dir);

    let out_dir = PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR"));
    let lib_path = out_dir.join("libbackmux_blood.a");
    let hdr_path = out_dir.join("backmux_blood.h");

    let opt_level = env::var("OPT_LEVEL").unwrap_or_default();
    let profile = env::var("PROFILE").unwrap_or_default();
    let use_release = profile == "release" || matches!(opt_level.as_str(), "2" | "3" | "s" | "z");

    let blood = locate_blood();
    let mut cmd = Command::new(&blood);
    cmd.current_dir(&blood_dir)
        .arg("build")
        .arg("backmux.cabi");
    if use_release {
        cmd.arg("--release");
        if matches!(opt_level.as_str(), "s" | "z") {
            cmd.args(["--opt", "z"]);
        }
    } else {
        cmd.arg("--dev");
    }
    cmd.args(["--emit", "staticlib", "--rt-prefix", "bm_blood"])
        .arg("--emit-header")
        .arg(&hdr_path)
        .arg("-o")
        .arg(&lib_path);

    let status = cmd.status().unwrap_or_else(|e| {
        panic!(
            "failed to invoke Blood compiler `{}` in `{}`: {e}",
            blood.display(),
            blood_dir.display()
        )
    });
    assert!(
        status.success(),
        "blood build backmux.cabi failed with status {status}"
    );

    println!("cargo:rustc-link-search=native={}", out_dir.display());
    println!("cargo:rustc-link-lib=static:+whole-archive=backmux_blood");
}
