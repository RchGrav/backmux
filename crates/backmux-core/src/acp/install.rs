//! On-demand local installation for ACP registry agents.
//!
//! Installs binary archives (`.tar.gz`, `.tgz`, `.zip`) into
//! `~/.cache/backmux/agents/<id>/<version>/` via a staged temporary directory
//! and atomic rename. Always refuses a mismatched SHA-256 digest and writes a
//! pinned `.approved` record for both binary and package installs. Binary
//! entries without a SHA-256 digest and `npx`/`uvx` packages require explicit
//! confirmation showing host, digest status, argv, and env before install.

use std::fs::{self, DirBuilder, File};
use std::io::{self, ErrorKind, Read, Write};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use crate::AtomicU64;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use sha2::{Digest, Sha256};

use crate::acp::archive_safe::{archive_kind, extract_and_verify, MAX_EXTRACTED_BYTES};
use crate::acp::registry::{
    agent_install_dir, env_vec, is_pinned_package, package_argv, parse_https_host,
    safe_path_segment, safe_relative_cmd, validate_archive_url, validate_registry_env,
    wait_child_cancellable, ApprovedBinary, ApprovedMarker, BinaryDist, InstallMethod,
    PackageDist, RegistryAgent,
};

pub const UNPINNED_PACKAGE_ERR: &str =
    "this registry entry is not pinned to a version; Backmux runs pinned packages only";

static STAGE_SEQ: AtomicU64 = AtomicU64::new(0);

/// Confirmation prompt details shown before installing an agent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstallConfirm {
    pub agent_id: String,
    pub agent_name: String,
    pub version: String,
    pub method_label: String,
    pub source_detail: String,
    pub digest_note: String,
    /// True when the registry provides a SHA-256 digest verified on download.
    pub has_sha256: bool,
    pub argv: Vec<String>,
    pub env: Vec<(String, String)>,
}

/// Result of attempting to install a registry agent locally.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InstallOutcome {
    Installed {
        argv: Vec<String>,
        env: Vec<(String, String)>,
        install_dir: PathBuf,
    },
    NeedsConfirm(InstallConfirm),
}

/// Computes lowercase hex SHA-256 of the file at `path`.
pub fn sha256_file_hex(path: &Path) -> Result<String, String> {
    let mut file = File::open(path).map_err(|e| format!("cannot open archive for digest: {e}"))?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 16_384];
    loop {
        let n = file
            .read(&mut buf)
            .map_err(|e| format!("cannot read archive for digest: {e}"))?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    let digest = hasher.finalize();
    let mut hex = String::with_capacity(64);
    for b in digest {
        use std::fmt::Write as _;
        let _ = write!(&mut hex, "{b:02x}");
    }
    Ok(hex)
}

fn ensure_private_dir(dir: &Path) -> Result<(), String> {
    DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(dir)
        .map_err(|e| format!("cannot create dir {}: {e}", dir.display()))?;
    let _ = fs::set_permissions(dir, fs::Permissions::from_mode(0o700));
    Ok(())
}

fn write_private_json<T: serde::Serialize>(dir: &Path, name: &str, value: &T) -> Result<(), String> {
    let seq = STAGE_SEQ.fetch_add(1, Ordering::Relaxed);
    let tmp = dir.join(format!("{name}.tmp.{}.{seq}", std::process::id()));
    let payload = serde_json::to_string_pretty(value)
        .map_err(|e| format!("cannot encode {name}: {e}"))?;
    let mut f = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&tmp)
        .map_err(|e| format!("cannot write {name}: {e}"))?;
    let _ = fs::set_permissions(&tmp, fs::Permissions::from_mode(0o600));
    f.write_all(payload.as_bytes())
        .and_then(|_| f.sync_all())
        .map_err(|e: io::Error| {
            let _ = fs::remove_file(&tmp);
            format!("cannot save {name}: {e}")
        })?;
    fs::rename(&tmp, dir.join(name)).map_err(|e| {
        let _ = fs::remove_file(&tmp);
        format!("cannot install {name}: {e}")
    })
}

fn package_registry_host(runner: &str) -> String {
    let env_url = match runner {
        "npx" => std::env::var("npm_config_registry").ok(),
        "uvx" => std::env::var("UV_INDEX_URL")
            .or_else(|_| std::env::var("PIP_INDEX_URL"))
            .ok(),
        _ => None,
    };
    if let Some(u) = env_url.filter(|s| !s.is_empty()) {
        if let Ok(h) = parse_https_host(&u) {
            return h;
        }
    }
    match runner {
        "npx" => "registry.npmjs.org".to_string(),
        "uvx" => "pypi.org".to_string(),
        _ => runner.to_string(),
    }
}

/// Downloads `url` to `dest`. Falls back to `wget` ONLY when spawning `curl`
/// fails with `ErrorKind::NotFound` (never when `curl` exits nonzero).
pub fn fetch_archive(
    url: &str,
    dest: &Path,
    allow_local: bool,
    cancel: &AtomicBool,
) -> Result<(), String> {
    fetch_archive_with_bins(url, dest, allow_local, cancel, Path::new("curl"), Path::new("wget"))
}

pub(crate) fn fetch_archive_with_bins(
    url: &str,
    dest: &Path,
    allow_local: bool,
    cancel: &AtomicBool,
    curl_bin: &Path,
    wget_bin: &Path,
) -> Result<(), String> {
    if cancel.load(Ordering::Relaxed) {
        return Err("download cancelled".to_string());
    }
    validate_archive_url(url, allow_local)?;
    if allow_local {
        if let Some(local) = url.strip_prefix("file://") {
            let meta = fs::metadata(local)
                .map_err(|e| format!("cannot stat local archive {local}: {e}"))?;
            if meta.len() > MAX_EXTRACTED_BYTES {
                return Err("archive exceeds 1 GiB size limit".to_string());
            }
            fs::copy(local, dest).map_err(|e| format!("cannot copy archive {local}: {e}"))?;
            return Ok(());
        }
        if url.starts_with('/') {
            let meta =
                fs::metadata(url).map_err(|e| format!("cannot stat local archive {url}: {e}"))?;
            if meta.len() > MAX_EXTRACTED_BYTES {
                return Err("archive exceeds 1 GiB size limit".to_string());
            }
            fs::copy(url, dest).map_err(|e| format!("cannot copy archive {url}: {e}"))?;
            return Ok(());
        }
    }

    let deadline = Instant::now() + Duration::from_secs(300);
    let max_size = MAX_EXTRACTED_BYTES.to_string();
    let mut curl = Command::new(curl_bin);
    curl.args([
        "--proto",
        "=https",
        "--proto-redir",
        "=https",
        "--tlsv1.2",
        "--max-time",
        "300",
        "--max-filesize",
        &max_size,
        "-fsSL",
        "-o",
    ])
    .arg(dest)
    .arg("--")
    .arg(url)
    .stdin(Stdio::null())
    .stdout(Stdio::piped())
    .stderr(Stdio::piped());

    match curl.spawn() {
        Ok(child) => {
            let (status, _, stderr) =
                wait_child_cancellable(child, cancel, deadline, "archive download")?;
            if status.success() {
                return Ok(());
            }
            let detail = String::from_utf8_lossy(&stderr).trim().to_string();
            return Err(if detail.is_empty() {
                format!("curl archive download failed ({status})")
            } else {
                format!("curl archive download failed: {detail}")
            });
        }
        Err(e) if e.kind() == ErrorKind::NotFound => {}
        Err(e) => return Err(format!("cannot run curl: {e}")),
    }

    let mut wget = Command::new(wget_bin);
    wget.args([
        "--https-only",
        "--secure-protocol=TLSv1_2",
        "--timeout=300",
        "-qO",
    ])
    .arg(dest)
    .arg("--")
    .arg(url)
    .stdin(Stdio::null())
    .stdout(Stdio::piped())
    .stderr(Stdio::piped());
    let child = wget
        .spawn()
        .map_err(|e| format!("curl or wget is required to download archive: {e}"))?;
    let (status, _, stderr) =
        wait_child_cancellable(child, cancel, deadline, "archive download")?;
    if !status.success() {
        let detail = String::from_utf8_lossy(&stderr).trim().to_string();
        return Err(if detail.is_empty() {
            format!("wget archive download failed ({status})")
        } else {
            format!("wget archive download failed: {detail}")
        });
    }
    Ok(())
}

struct StageGuard(PathBuf);

impl Drop for StageGuard {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn install_binary(
    agent: &RegistryAgent,
    bin: &BinaryDist,
    home: &Path,
    confirmed: bool,
    allow_local_archive: bool,
    cancel: &AtomicBool,
) -> Result<InstallOutcome, String> {
    let ver = if agent.version.is_empty() {
        "latest"
    } else {
        agent.version.as_str()
    };
    if !safe_path_segment(&agent.id) || !safe_path_segment(ver) {
        return Err(format!("invalid agent id or version: {}/{ver}", agent.id));
    }
    let rel_cmd = safe_relative_cmd(&bin.cmd)
        .ok_or_else(|| format!("invalid binary command path in registry: {}", bin.cmd))?;
    validate_registry_env(&bin.env)?;
    let host = validate_archive_url(&bin.archive, allow_local_archive)?;
    let kind = archive_kind(&bin.archive)?;

    let expected_sha = bin
        .sha256
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let dest_dir = agent_install_dir(home, &agent.id, ver);
    let final_bin = dest_dir.join(&rel_cmd);
    let mut planned_argv = vec![final_bin.to_string_lossy().into_owned()];
    planned_argv.extend(bin.args.iter().cloned());
    let planned_env = env_vec(&bin.env);

    if !confirmed {
        let digest_note = if expected_sha.is_some() {
            "sha256 verified on download".to_string()
        } else {
            "no digest in the registry".to_string()
        };
        return Ok(InstallOutcome::NeedsConfirm(InstallConfirm {
            agent_id: agent.id.clone(),
            agent_name: agent.display_name().to_string(),
            version: ver.to_string(),
            method_label: "binary archive".to_string(),
            source_detail: host,
            digest_note,
            has_sha256: expected_sha.is_some(),
            argv: planned_argv,
            env: planned_env,
        }));
    }

    let parent = dest_dir
        .parent()
        .ok_or_else(|| "invalid install directory".to_string())?;
    ensure_private_dir(parent)?;

    let seq = STAGE_SEQ.fetch_add(1, Ordering::Relaxed);
    let stage_dir = parent.join(format!(".tmp-{ver}-{}-{seq}", std::process::id()));
    ensure_private_dir(&stage_dir)?;
    let _guard = StageGuard(stage_dir.clone());

    let archive_path = stage_dir.join("archive.pkg");
    fetch_archive(&bin.archive, &archive_path, allow_local_archive, cancel)?;
    if cancel.load(Ordering::Relaxed) {
        return Err("installation cancelled".to_string());
    }

    let verified_sha = if let Some(expected) = expected_sha {
        let actual = sha256_file_hex(&archive_path)?;
        if actual != expected.to_ascii_lowercase() {
            return Err(format!(
                "SHA-256 digest mismatch for {} (expected {}, got {actual})",
                agent.id,
                expected.to_ascii_lowercase()
            ));
        }
        Some(actual)
    } else {
        None
    };

    extract_and_verify(&archive_path, kind, &stage_dir)?;

    let staged_bin = stage_dir.join(&rel_cmd);
    let bin_meta = fs::symlink_metadata(&staged_bin)
        .map_err(|_| format!("binary '{}' missing from archive for {}", bin.cmd, agent.id))?;
    if !bin_meta.file_type().is_file() {
        return Err(format!(
            "binary '{}' in archive for {} is not a regular file",
            bin.cmd, agent.id
        ));
    }
    fs::set_permissions(&staged_bin, fs::Permissions::from_mode(0o755))
        .map_err(|e| format!("cannot mark binary executable: {e}"))?;

    // Pin the exact approved argv, env, host, and sha256 in `<install_dir>/.approved`.
    let approved = ApprovedBinary {
        argv: planned_argv.clone(),
        env: bin.env.clone(),
        host,
        sha256: verified_sha,
    };
    write_private_json(&stage_dir, ".approved", &approved)?;

    if cancel.load(Ordering::Relaxed) {
        return Err("installation cancelled".to_string());
    }

    // Atomic swap into `<home>/.cache/backmux/agents/<id>/<version>/`.
    let old_dir = parent.join(format!(".old-{ver}-{}-{seq}", std::process::id()));
    let _ = fs::remove_dir_all(&old_dir);
    let had_old = dest_dir.exists();
    if had_old {
        fs::rename(&dest_dir, &old_dir)
            .map_err(|e| format!("cannot move previous install aside: {e}"))?;
    }
    if let Err(e) = fs::rename(&stage_dir, &dest_dir) {
        if had_old {
            let _ = fs::rename(&old_dir, &dest_dir);
        }
        return Err(format!("cannot move staged install into place: {e}"));
    }
    let _ = fs::remove_dir_all(&old_dir);

    Ok(InstallOutcome::Installed {
        argv: planned_argv,
        env: planned_env,
        install_dir: dest_dir,
    })
}

fn install_package(
    agent: &RegistryAgent,
    runner: &str,
    pkg: &PackageDist,
    home: &Path,
    confirmed: bool,
) -> Result<InstallOutcome, String> {
    let ver = if agent.version.is_empty() {
        "latest"
    } else {
        agent.version.as_str()
    };
    if !safe_path_segment(&agent.id) || !safe_path_segment(ver) {
        return Err(format!("invalid agent id or version: {}/{ver}", agent.id));
    }
    validate_registry_env(&pkg.env)?;
    let argv = package_argv(runner, pkg)?;
    if !is_pinned_package(ver, &pkg.package) {
        return Err(UNPINNED_PACKAGE_ERR.to_string());
    }
    let env = env_vec(&pkg.env);
    let reg_host = package_registry_host(runner);
    let dest_dir = agent_install_dir(home, &agent.id, ver);

    if !confirmed {
        return Ok(InstallOutcome::NeedsConfirm(InstallConfirm {
            agent_id: agent.id.clone(),
            agent_name: agent.display_name().to_string(),
            version: ver.to_string(),
            method_label: format!("{runner} package"),
            source_detail: format!("{runner} {} ({reg_host})", pkg.package),
            digest_note: "no digest in the registry".to_string(),
            has_sha256: false,
            argv,
            env,
        }));
    }

    ensure_private_dir(&dest_dir)?;
    let record = ApprovedMarker {
        package: pkg.package.clone(),
        version: ver.to_string(),
        args: pkg.args.clone(),
        env: pkg.env.clone(),
    };
    write_private_json(&dest_dir, ".approved", &record)?;

    Ok(InstallOutcome::Installed {
        argv,
        env,
        install_dir: dest_dir,
    })
}

/// Installs `agent` locally, honoring `cancel` during download/staging.
pub fn install_agent_cancellable(
    agent: &RegistryAgent,
    method: &InstallMethod,
    home: &Path,
    confirmed: bool,
    allow_local_archive: bool,
    cancel: &AtomicBool,
) -> Result<InstallOutcome, String> {
    match method {
        InstallMethod::Binary(bin) => {
            install_binary(agent, bin, home, confirmed, allow_local_archive, cancel)
        }
        InstallMethod::Npx(pkg) => install_package(agent, "npx", pkg, home, confirmed),
        InstallMethod::Uvx(pkg) => install_package(agent, "uvx", pkg, home, confirmed),
    }
}

/// Installs `agent` locally using `method` into `~/.cache/backmux/agents/<id>/<version>/`.
pub fn install_agent(
    agent: &RegistryAgent,
    method: &InstallMethod,
    home: &Path,
    confirmed: bool,
    allow_local_archive: bool,
) -> Result<InstallOutcome, String> {
    let cancel = AtomicBool::new(false);
    install_agent_cancellable(agent, method, home, confirmed, allow_local_archive, &cancel)
}
