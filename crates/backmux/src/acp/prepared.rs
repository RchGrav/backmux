//! Resolve the approved package inside one adapter cache. Package names,
//! versions and arguments come from the approved launch, never a cache scan.
use super::registry::{is_exact_semver, is_executable, safe_relative_cmd};
use serde_json::Value;
use std::{
    fs,
    path::{Path, PathBuf},
};

fn component(s: &str) -> bool {
    !s.is_empty()
        && !s.starts_with(['.', '-'])
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
}

fn npm_name(s: &str) -> bool {
    match s.strip_prefix('@') {
        Some(scoped) => scoped
            .split_once('/')
            .is_some_and(|(scope, name)| component(scope) && component(name)),
        None => component(s),
    }
}

pub(crate) fn npm_pin(argv: &[String]) -> Result<(&str, &str), String> {
    if !matches!(argv, [runner, yes, sep, ..] if runner == "npx" && yes == "-y" && sep == "--") {
        return Err("Expected an approved npm command.".into());
    }
    argv.get(3)
        .and_then(|pkg| pkg.rsplit_once('@'))
        .filter(|(name, v)| npm_name(name) && is_exact_semver(v))
        .ok_or_else(|| "Expected a pinned npm package.".into())
}

// Backmux may share its cache root. Inside the root an adapter cannot
// substitute another package or a different installation through a link.
fn installations(root: &Path, path: &str) -> Vec<PathBuf> {
    let mut dirs = fs::read_dir(root.join(path))
        .into_iter()
        .flatten()
        .flatten()
        .filter(|d| d.file_type().is_ok_and(|t| t.is_dir()))
        .map(|d| d.path())
        .filter(|p| p.canonicalize().is_ok_and(|d| d == *p))
        .collect::<Vec<_>>();
    dirs.sort_unstable();
    dirs
}

fn npm_bin<'a>(bin: &'a Value, package: &str) -> Option<&'a str> {
    if let Some(path) = bin.as_str() {
        return Some(path);
    }
    let bins = bin.as_object()?;
    if let Some(v) = bins.get(package.rsplit('/').next()?) {
        return v.as_str();
    }
    let first = bins.values().next()?;
    // npm accepts multiple aliases for a single file. With distinct
    // executables, only the package's own command is unambiguous.
    bins.values().all(|v| v == first).then_some(first.as_str()?)
}

fn npm_target(dir: &Path, name: &str, pin: &str) -> Option<PathBuf> {
    let package = dir.join("node_modules").join(name);
    let manifest = package.join("package.json");
    if manifest.canonicalize().ok()? != manifest
        || fs::metadata(&manifest).ok()?.len() > 1024 * 1024
    {
        return None;
    }
    let meta: Value = serde_json::from_slice(&fs::read(manifest).ok()?).ok()?;
    if meta["name"] != name || meta["version"] != pin {
        return None;
    }
    let path = package.join(safe_relative_cmd(npm_bin(&meta["bin"], name)?)?);
    let actual = path.canonicalize().ok()?;
    (actual.starts_with(&package) && is_executable(&actual)).then_some(path)
}

fn uv_metadata(dir: &Path, site: &Path, name: &str, pin: &str) -> bool {
    let info = format!("{}-{pin}.dist-info/METADATA", name.replace('-', "_"));
    let path = site.join(info);
    if !path.canonicalize().is_ok_and(|p| p.starts_with(dir)) {
        return false;
    }
    let Ok(metadata) = fs::read_to_string(path) else {
        return false;
    };
    let field = |k: &str| {
        metadata
            .lines()
            .take_while(|s| !s.is_empty())
            .find_map(|l| l.strip_prefix(k))
    };
    field("Name: ") == Some(name) && field("Version: ") == Some(pin)
}

fn uv_target(dir: &Path, name: &str, pin: &str, extra: Option<(&str, &str)>) -> Option<PathBuf> {
    let exe = dir.join("bin").join(name);
    if !exe.canonicalize().ok()?.starts_with(dir) || !is_executable(&exe) {
        return None;
    }
    let exact = fs::read_dir(dir.join("lib")).ok()?.flatten().any(|py| {
        let site = py.path().join("site-packages");
        uv_metadata(dir, &site, name, pin)
            && extra.is_none_or(|(dep, version)| uv_metadata(dir, &site, dep, version))
    });
    exact.then_some(exe)
}

/// Minion Code 0.1.44 ships here with a versioned launcher that pins the
/// Python ACP library. A second installation with the same Minion version
/// and a newer ACP library cannot start. Keep custom launchers unchanged.
pub(crate) fn minion_launcher(home: &Path, cache: &Path, argv: &[String]) -> Option<PathBuf> {
    let [program] = argv else { return None };
    let dir = super::registry::agent_install_dir(home, "minion-code", "0.1.44");
    let wrapper = dir.join("acp-run");
    if Path::new(program) != wrapper || !is_executable(&wrapper) {
        return None;
    }
    let read = |path: &Path| {
        let m = fs::symlink_metadata(path).ok()?;
        (m.is_file() && m.len() <= 4096).then(|| fs::read_to_string(path).ok())?
    };
    let marker: Value = serde_json::from_str(&read(&dir.join(".approved"))?).ok()?;
    if marker
        != serde_json::json!({
            "package":"minion-code@0.1.44","version":"0.1.44","args":["acp"],"env":{}
        })
    {
        return None;
    }
    let script = read(&wrapper)?;
    let mut lines = script.lines();
    let launch = r#"exec uvx --with agent-client-protocol==0.7.1 -- minion-code@0.1.44 acp "$@""#;
    if lines.next()? != "#!/bin/sh"
        || !lines
            .filter(|s| !s.is_empty() && !s.starts_with('#'))
            .eq([launch])
    {
        return None;
    }
    installations(&cache.canonicalize().ok()?, ".cache/uv/archive-v0")
        .into_iter()
        .filter(|d| is_executable(&d.join("bin/python")))
        .find_map(|d| {
            uv_target(
                &d,
                "minion-code",
                "0.1.44",
                Some(("agent-client-protocol", "0.7.1")),
            )
        })
}

/// Rewrite the program only after resolving the complete command. The
/// compatibility test sees the same cache under a private mount.
pub fn resolve_package(
    id: &str,
    cache: &Path,
    mount: &Path,
    argv: &mut Vec<String>,
) -> Result<(), String> {
    let (root, path, skip) = match argv.first().map(String::as_str) {
        Some("npx") => {
            let (name, pin) = npm_pin(argv)?;
            let missing = "Prepare the pinned npm package before testing offline.";
            let root = cache.canonicalize().map_err(|_| missing)?;
            let target = installations(&root, ".npm/_npx")
                .into_iter()
                .find_map(|d| npm_target(&d, name, pin))
                .ok_or(missing)?;
            (root, target, 4)
        }
        Some("uvx") if matches!(id, "minion-code" | "fast-agent") => {
            let pkg = argv
                .get(2)
                .filter(|_| argv[1] == "--")
                .ok_or("Expected an approved uv command.")?;
            let (name, pin) = pkg
                .split_once("==")
                .or_else(|| pkg.rsplit_once('@'))
                .filter(|(name, pin)| component(name) && is_exact_semver(pin))
                .ok_or("Expected a pinned uv package.")?;
            let missing = "Prepare the pinned uv package before testing offline.";
            let root = cache.canonicalize().map_err(|_| missing)?;
            let target = installations(&root, ".cache/uv/archive-v0")
                .into_iter()
                .find_map(|d| uv_target(&d, name, pin, None))
                .ok_or(missing)?;
            (root, target, 3)
        }
        Some(_) => return Ok(()),
        None => return Err("The registry entry has no command.".into()),
    };
    let relative = path
        .strip_prefix(root)
        .map_err(|_| "The adapter is outside its cache.")?;
    let target = mount
        .join(relative)
        .into_os_string()
        .into_string()
        .map_err(|_| "The adapter path must use UTF-8.")?;
    argv.splice(..skip, [target]);
    Ok(())
}

#[cfg(test)]
mod tests;
