//! Populate an approved package cache without mounting the user's home.
use super::{
    gateway::harness,
    providers::{self, Result},
};
use crate::acp::registry::*;
use std::{
    path::Path,
    process::{Command, Stdio},
};

pub fn prepare(entry: &AgentEntry) -> Result<()> {
    let AgentAvailability::Installed { argv, .. } = &entry.availability else {
        return Err("Install this adapter first.".into());
    };
    let id = &entry.agent.id;
    let cache = resolve_home_dir()?.join(".cache/backmux/eval").join(id);
    if harness::resolve_package(id, &cache, &cache, &mut argv.clone()).is_ok() {
        return Ok(());
    }
    let path = std::env::var("PATH").unwrap_or_default();
    let mut cmd = Command::new("bwrap");
    providers::dir(&cache)?;
    cmd.env_clear()
        .env("HOME", "/work")
        .env("PATH", "/node/bin:/tools:/usr/bin:/bin")
        .env("LANG", "C.UTF-8")
        .args([
            "--die-with-parent",
            "--unshare-all",
            "--share-net",
            "--new-session",
            "--ro-bind",
            "/usr",
            "/usr",
            "--symlink",
            "usr/lib",
            "/lib",
            "--symlink",
            "usr/lib64",
            "/lib64",
            "--symlink",
            "usr/bin",
            "/bin",
            "--dev",
            "/dev",
            "--proc",
            "/proc",
            "--tmpfs",
            "/tmp",
            "--bind",
        ])
        .arg(&cache)
        .args(["/work", "--chdir", "/work"]);
    for file in [
        "/etc/ssl",
        "/etc/passwd",
        "/etc/group",
        "/etc/hosts",
        "/etc/resolv.conf",
    ] {
        cmd.args(["--ro-bind", file, file]);
    }
    match argv.first().map(String::as_str) {
        Some("npx") => {
            let node = find_on_path(&path, "node")
                .and_then(|p| p.canonicalize().ok())
                .ok_or("Install Node.js.")?;
            let dir = node
                .parent()
                .and_then(Path::parent)
                .filter(|d| d.join("bin/npm").exists() && *d != Path::new("/"))
                .ok_or("Install npm with Node.js.")?;
            let pkg = argv
                .get(3)
                .filter(|s| !s.starts_with('-'))
                .ok_or("Missing approved package.")?;
            cmd.arg("--ro-bind")
                .arg(dir)
                .args([
                    "/node",
                    "--",
                    "npm",
                    "install",
                    "--no-audit",
                    "--no-fund",
                    "--prefix",
                ])
                .arg(format!("/work/.npm/_npx/{}", entry.agent.version))
                .arg("--")
                .arg(pkg);
        }
        Some("uvx") => {
            let tool = find_on_path(&path, "uvx").ok_or("Install uvx.")?;
            cmd.arg("--ro-bind")
                .arg(tool)
                .args(["/tools/uvx", "--"])
                .args(argv)
                .arg("--help");
        }
        _ => return Err("No package installer for this adapter.".into()),
    }
    let status = cmd
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map_err(|e| e.to_string())?;
    if !status.success() {
        return Err(
            "Package preparation failed. Check network access and the package version.".into(),
        );
    }
    harness::resolve_package(id, &cache, &cache, &mut argv.clone())
}
