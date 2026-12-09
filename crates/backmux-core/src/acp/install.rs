//! On-demand local installation for ACP registry agents.
//!
//! Installs binary archives (`.tar.gz`, `.tgz`, `.zip`) into
//! `~/.cache/backmux/agents/<id>/<version>/` via a staged temporary directory
//! and atomic rename. Always refuses a mismatched SHA-256 digest; requires
//! explicit user confirmation when `sha256` is absent or for first-time
//! `npx`/`uvx` execution.

use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};

use sha2::{Digest, Sha256};

use crate::acp::registry::{
    agent_install_dir, env_vec, host_from_url, package_argv, safe_relative_cmd, BinaryDist,
    InstallMethod, PackageDist, RegistryAgent,
};

static STAGE_SEQ: AtomicU64 = AtomicU64::new(0);

/// Confirmation prompt details shown before installing an unverified agent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstallConfirm {
    pub agent_id: String,
    pub agent_name: String,
    pub version: String,
    pub method_label: String,
    pub source_detail: String,
    pub reason: String,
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

fn safe_path_segment(seg: &str) -> bool {
    !seg.is_empty()
        && seg != "."
        && seg != ".."
        && !seg.contains('/')
        && !seg.contains('\\')
        && !seg.contains('\0')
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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ArchiveKind {
    TarGz,
    Zip,
}

fn archive_kind(url: &str) -> Result<ArchiveKind, String> {
    let clean = url.split('?').next().unwrap_or(url).to_ascii_lowercase();
    if clean.ends_with(".tar.gz") || clean.ends_with(".tgz") {
        Ok(ArchiveKind::TarGz)
    } else if clean.ends_with(".zip") {
        Ok(ArchiveKind::Zip)
    } else {
        Err(format!("unsupported archive format: {url}"))
    }
}

fn fetch_archive(url: &str, dest: &Path) -> Result<(), String> {
    if let Some(local) = url.strip_prefix("file://") {
        fs::copy(local, dest).map_err(|e| format!("cannot copy archive {local}: {e}"))?;
        return Ok(());
    }
    if url.starts_with('/') {
        fs::copy(url, dest).map_err(|e| format!("cannot copy archive {url}: {e}"))?;
        return Ok(());
    }
    let enforce_https = url.starts_with("https://");
    let mut curl = Command::new("curl");
    if enforce_https {
        curl.args(["--proto", "=https", "--tlsv1.2"]);
    }
    curl.args(["-fsSL", url, "-o"])
        .arg(dest)
        .stdin(Stdio::null());
    if let Ok(out) = curl.output() {
        if out.status.success() {
            return Ok(());
        }
    }
    let mut wget = Command::new("wget");
    if enforce_https {
        wget.args(["--https-only", "--secure-protocol=TLSv1_2"]);
    }
    wget.args(["-qO"])
        .arg(dest)
        .arg(url)
        .stdin(Stdio::null());
    let out = wget
        .output()
        .map_err(|e| format!("curl or wget is required to download archive: {e}"))?;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr);
        let detail = stderr.trim();
        return Err(if detail.is_empty() {
            format!("archive download failed ({})", out.status)
        } else {
            format!("archive download failed: {detail}")
        });
    }
    Ok(())
}

fn extract_archive(archive: &Path, kind: ArchiveKind, dest: &Path) -> Result<(), String> {
    match kind {
        ArchiveKind::TarGz => {
            let out = Command::new("tar")
                .arg("-xzf")
                .arg(archive)
                .arg("-C")
                .arg(dest)
                .stdin(Stdio::null())
                .output()
                .map_err(|e| format!("tar is required to extract archive: {e}"))?;
            if !out.status.success() {
                let err = String::from_utf8_lossy(&out.stderr);
                return Err(format!("tar extraction failed: {}", err.trim()));
            }
            Ok(())
        }
        ArchiveKind::Zip => {
            if let Ok(out) = Command::new("unzip")
                .arg("-oq")
                .arg(archive)
                .arg("-d")
                .arg(dest)
                .stdin(Stdio::null())
                .output()
            {
                if out.status.success() {
                    return Ok(());
                }
            }
            let out = Command::new("python3")
                .args(["-m", "zipfile", "-e"])
                .arg(archive)
                .arg(dest)
                .stdin(Stdio::null())
                .output()
                .map_err(|e| format!("unzip or python3 is required to extract zip: {e}"))?;
            if !out.status.success() {
                let err = String::from_utf8_lossy(&out.stderr);
                return Err(format!("zip extraction failed: {}", err.trim()));
            }
            Ok(())
        }
    }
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
    allow_unverified: bool,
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
    let expected_sha = bin
        .sha256
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());

    if expected_sha.is_none() && !allow_unverified {
        return Ok(InstallOutcome::NeedsConfirm(InstallConfirm {
            agent_id: agent.id.clone(),
            agent_name: agent.display_name().to_string(),
            version: ver.to_string(),
            method_label: "binary archive".to_string(),
            source_detail: host_from_url(&bin.archive),
            reason: "No SHA-256 digest is listed in the ACP registry.".to_string(),
        }));
    }

    let kind = archive_kind(&bin.archive)?;
    let dest_dir = agent_install_dir(home, &agent.id, ver);
    let parent = dest_dir
        .parent()
        .ok_or_else(|| "invalid install directory".to_string())?;
    fs::create_dir_all(parent).map_err(|e| format!("cannot create agents cache dir: {e}"))?;

    let seq = STAGE_SEQ.fetch_add(1, Ordering::Relaxed);
    let stage_dir = parent.join(format!(".tmp-{ver}-{}-{seq}", std::process::id()));
    fs::create_dir_all(&stage_dir).map_err(|e| format!("cannot create staging dir: {e}"))?;
    let _guard = StageGuard(stage_dir.clone());

    let archive_path = stage_dir.join("archive.pkg");
    fetch_archive(&bin.archive, &archive_path)?;

    if let Some(expected) = expected_sha {
        let actual = sha256_file_hex(&archive_path)?;
        if actual != expected.to_ascii_lowercase() {
            return Err(format!(
                "SHA-256 digest mismatch for {} (expected {}, got {actual})",
                agent.id,
                expected.to_ascii_lowercase()
            ));
        }
    }

    extract_archive(&archive_path, kind, &stage_dir)?;
    let _ = fs::remove_file(&archive_path);

    let staged_bin = stage_dir.join(&rel_cmd);
    if !staged_bin.is_file() {
        return Err(format!(
            "binary '{}' missing from archive for {}",
            bin.cmd, agent.id
        ));
    }
    fs::set_permissions(&staged_bin, fs::Permissions::from_mode(0o755))
        .map_err(|e| format!("cannot mark binary executable: {e}"))?;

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

    let final_bin = dest_dir.join(&rel_cmd);
    let mut argv = vec![final_bin.to_string_lossy().into_owned()];
    argv.extend(bin.args.iter().cloned());
    Ok(InstallOutcome::Installed {
        argv,
        env: env_vec(&bin.env),
        install_dir: dest_dir,
    })
}

fn install_package(
    agent: &RegistryAgent,
    runner: &str,
    pkg: &PackageDist,
    home: &Path,
    allow_unverified: bool,
) -> Result<InstallOutcome, String> {
    let ver = if agent.version.is_empty() {
        "latest"
    } else {
        agent.version.as_str()
    };
    if !safe_path_segment(&agent.id) || !safe_path_segment(ver) {
        return Err(format!("invalid agent id or version: {}/{ver}", agent.id));
    }
    let dest_dir = agent_install_dir(home, &agent.id, ver);
    let marker = dest_dir.join(".approved");
    if !marker.is_file() && !allow_unverified {
        return Ok(InstallOutcome::NeedsConfirm(InstallConfirm {
            agent_id: agent.id.clone(),
            agent_name: agent.display_name().to_string(),
            version: ver.to_string(),
            method_label: format!("{runner} package"),
            source_detail: format!("{runner} {}", pkg.package),
            reason: "No SHA-256 digest is listed in the ACP registry.".to_string(),
        }));
    }
    fs::create_dir_all(&dest_dir).map_err(|e| format!("cannot create agent cache dir: {e}"))?;
    let mut f = fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(&marker)
        .map_err(|e| format!("cannot write approval marker: {e}"))?;
    writeln!(f, "{runner} {}", pkg.package)
        .and_then(|_| f.sync_all())
        .map_err(|e: io::Error| format!("cannot save approval marker: {e}"))?;

    Ok(InstallOutcome::Installed {
        argv: package_argv(runner, pkg),
        env: env_vec(&pkg.env),
        install_dir: dest_dir,
    })
}

/// Installs `agent` locally using `method` into `~/.cache/backmux/agents/<id>/<version>/`.
pub fn install_agent(
    agent: &RegistryAgent,
    method: &InstallMethod,
    home: &Path,
    allow_unverified: bool,
) -> Result<InstallOutcome, String> {
    match method {
        InstallMethod::Binary(bin) => install_binary(agent, bin, home, allow_unverified),
        InstallMethod::Npx(pkg) => install_package(agent, "npx", pkg, home, allow_unverified),
        InstallMethod::Uvx(pkg) => install_package(agent, "uvx", pkg, home, allow_unverified),
    }
}
