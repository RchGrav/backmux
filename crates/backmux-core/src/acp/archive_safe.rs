//! Safe archive inspection, extraction, and staging-tree verification.
//!
//! Enforces strict path safety (no `..`, leading `/`, backslashes, or Windows
//! drive letters), rejects symlinks, hardlinks, FIFOs, sockets, and device
//! nodes, caps entry count (20,000) and total extracted bytes (1 GiB), and
//! clears setuid/setgid bits (`mode & !0o6000`) using `symlink_metadata`.

use std::fs;
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::Path;
use std::process::{Command, Stdio};

pub const MAX_EXTRACTED_BYTES: u64 = 1024 * 1024 * 1024;
pub const MAX_ARCHIVE_ENTRIES: usize = 20_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ArchiveKind {
    TarGz,
    Zip,
}

pub fn archive_kind(url: &str) -> Result<ArchiveKind, String> {
    let before_frag = url.split('#').next().unwrap_or(url);
    let clean = before_frag
        .split('?')
        .next()
        .unwrap_or(before_frag)
        .to_ascii_lowercase();
    if clean.ends_with(".tar.gz") || clean.ends_with(".tgz") {
        Ok(ArchiveKind::TarGz)
    } else if clean.ends_with(".zip") {
        Ok(ArchiveKind::Zip)
    } else {
        Err(format!("unsupported archive format: {url}"))
    }
}

/// Validates a single archive entry path before extraction.
pub fn validate_entry_path(raw: &str) -> Result<(), String> {
    let name = raw.trim_end_matches('\r');
    if name.is_empty() {
        return Ok(());
    }
    if name.contains('\0') {
        return Err("archive entry contains NUL byte".to_string());
    }
    if name.starts_with('/') {
        return Err(format!("refused absolute path in archive: '{name}'"));
    }
    if name.contains('\\') {
        return Err(format!("refused backslash path in archive: '{name}'"));
    }
    let bytes = name.as_bytes();
    if bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
        return Err(format!("refused drive-letter path in archive: '{name}'"));
    }
    for part in name.split('/') {
        if part == ".." {
            return Err(format!("refused path traversal in archive: '{name}'"));
        }
    }
    Ok(())
}

fn check_tar_listing(archive: &Path) -> Result<(), String> {
    let out = Command::new("tar")
        .arg("-tzvf")
        .arg(archive)
        .stdin(Stdio::null())
        .output()
        .map_err(|e| format!("tar is required to inspect archive: {e}"))?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr);
        return Err(format!("tar listing failed: {}", err.trim()));
    }
    let stdout = String::from_utf8_lossy(&out.stdout);
    let mut count = 0usize;
    let mut total_bytes = 0u64;
    for line in stdout.lines() {
        if line.trim().is_empty() {
            continue;
        }
        count += 1;
        if count > MAX_ARCHIVE_ENTRIES {
            return Err(format!("archive exceeds {MAX_ARCHIVE_ENTRIES} entries"));
        }
        let first = line.as_bytes()[0] as char;
        if !matches!(first, '-' | 'd') {
            return Err(format!(
                "refused non-regular entry (type '{first}') in tar archive"
            ));
        }
        // GNU/BSD tar -tvf columns: perms owner/group size date time name...
        let parts: Vec<&str> = line.split_whitespace().collect();
        if let Some(size_str) = parts.get(2) {
            if let Ok(sz) = size_str.parse::<u64>() {
                total_bytes = total_bytes.saturating_add(sz);
                if total_bytes > MAX_EXTRACTED_BYTES {
                    return Err("archive exceeds 1 GiB extracted size limit".to_string());
                }
            }
        }
    }

    // Also inspect raw entry names via `tar -tzf` so spaces in names are exact.
    let names_out = Command::new("tar")
        .arg("-tzf")
        .arg(archive)
        .stdin(Stdio::null())
        .output()
        .map_err(|e| format!("tar is required to inspect archive names: {e}"))?;
    if !names_out.status.success() {
        return Err("tar name listing failed".to_string());
    }
    for name in String::from_utf8_lossy(&names_out.stdout).lines() {
        validate_entry_path(name)?;
    }
    Ok(())
}

fn check_zip_listing(archive: &Path) -> Result<(), String> {
    let out = Command::new("unzip")
        .arg("-Z1")
        .arg(archive)
        .stdin(Stdio::null())
        .output()
        .map_err(|e| format!("unzip is required to inspect zip archive: {e}"))?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr);
        return Err(format!("unzip listing failed: {}", err.trim()));
    }
    let mut count = 0usize;
    for name in String::from_utf8_lossy(&out.stdout).lines() {
        if name.is_empty() {
            continue;
        }
        count += 1;
        if count > MAX_ARCHIVE_ENTRIES {
            return Err(format!("archive exceeds {MAX_ARCHIVE_ENTRIES} entries"));
        }
        validate_entry_path(name)?;
    }

    let verbose = Command::new("unzip")
        .arg("-Zl")
        .arg(archive)
        .stdin(Stdio::null())
        .output()
        .map_err(|e| format!("unzip is required to inspect zip metadata: {e}"))?;
    if !verbose.status.success() {
        return Err("unzip metadata listing failed".to_string());
    }
    let mut total_bytes = 0u64;
    for line in String::from_utf8_lossy(&verbose.stdout).lines() {
        let trimmed = line.trim_start();
        if trimmed.starts_with('l') {
            return Err("refused symlink entry in zip archive".to_string());
        }
        if matches!(trimmed.as_bytes().first(), Some(b'-' | b'd')) {
            let parts: Vec<&str> = trimmed.split_whitespace().collect();
            if let Some(sz_str) = parts.get(3) {
                if let Ok(sz) = sz_str.parse::<u64>() {
                    total_bytes = total_bytes.saturating_add(sz);
                    if total_bytes > MAX_EXTRACTED_BYTES {
                        return Err("archive exceeds 1 GiB extracted size limit".to_string());
                    }
                }
            }
        }
    }
    Ok(())
}

/// Inspects and extracts `archive` into `dest`, then verifies the extracted
/// tree with `symlink_metadata` and strips setuid/setgid bits.
pub fn extract_and_verify(archive: &Path, kind: ArchiveKind, dest: &Path) -> Result<(), String> {
    match kind {
        ArchiveKind::TarGz => {
            check_tar_listing(archive)?;
            let out = Command::new("tar")
                .arg("--no-same-owner")
                .arg("--no-same-permissions")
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
        }
        ArchiveKind::Zip => {
            check_zip_listing(archive)?;
            let out = Command::new("unzip")
                .arg("-oq")
                .arg(archive)
                .arg("-d")
                .arg(dest)
                .stdin(Stdio::null())
                .output()
                .map_err(|e| format!("unzip is required to extract zip archive: {e}"))?;
            if !out.status.success() {
                let err = String::from_utf8_lossy(&out.stderr);
                return Err(format!("unzip extraction failed: {}", err.trim()));
            }
        }
    }
    let _ = fs::remove_file(archive);
    verify_extracted_tree(dest)
}

/// Recursively walks `root` with `symlink_metadata` (never following symlinks),
/// rejecting symlinks, hardlinks, FIFOs, sockets, and device nodes, enforcing
/// size/entry limits, and clearing setuid/setgid bits (`mode & !0o6000`).
pub fn verify_extracted_tree(root: &Path) -> Result<(), String> {
    let mut entries = 0usize;
    let mut total_bytes = 0u64;
    let mut stack = vec![root.to_path_buf()];

    while let Some(dir) = stack.pop() {
        let rd = fs::read_dir(&dir)
            .map_err(|e| format!("cannot scan extracted dir {}: {e}", dir.display()))?;
        for item in rd {
            let item = item.map_err(|e| format!("cannot read extracted entry: {e}"))?;
            let path = item.path();
            let meta = fs::symlink_metadata(&path)
                .map_err(|e| format!("cannot stat extracted entry {}: {e}", path.display()))?;
            entries += 1;
            if entries > MAX_ARCHIVE_ENTRIES {
                return Err(format!("extracted tree exceeds {MAX_ARCHIVE_ENTRIES} entries"));
            }
            let ft = meta.file_type();
            if ft.is_symlink() {
                return Err(format!("refused symlink in extracted archive: {}", path.display()));
            }
            if !ft.is_file() && !ft.is_dir() {
                return Err(format!("refused special file in extracted archive: {}", path.display()));
            }
            if ft.is_file() && meta.nlink() > 1 {
                return Err(format!("refused hardlink in extracted archive: {}", path.display()));
            }
            let mode = meta.permissions().mode();
            if mode & 0o6000 != 0 {
                fs::set_permissions(&path, fs::Permissions::from_mode(mode & !0o6000))
                    .map_err(|e| format!("cannot clear setuid/setgid bits: {e}"))?;
            }
            if ft.is_file() {
                total_bytes = total_bytes.saturating_add(meta.len());
                if total_bytes > MAX_EXTRACTED_BYTES {
                    return Err("extracted archive exceeds 1 GiB limit".to_string());
                }
            } else {
                stack.push(path);
            }
        }
    }
    Ok(())
}
