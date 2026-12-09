//! Safe archive inspection, extraction, and staging-tree verification.
//!
//! Enforces strict path safety (no `..`, leading `/`, backslashes, or Windows
//! drive letters), rejects symlinks, hardlinks, FIFOs, sockets, and device
//! nodes, checks archive and extracted sizes strictly (1 GiB / 20,000 entries),
//! and clears setuid/setgid bits (`mode & !0o6000`) using `symlink_metadata`.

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

/// Parses one line of `tar -tzvf` (supporting both GNU `perms owner/group size ...`
/// and BSD/macOS `perms links owner group size ...`), returning the entry size.
/// Rejects non-regular/non-dir types and any unparsable size.
pub fn parse_tar_listing_line(line: &str) -> Result<u64, String> {
    let first = line
        .as_bytes()
        .first()
        .copied()
        .ok_or_else(|| "empty tar listing line".to_string())? as char;
    if !matches!(first, '-' | 'd') {
        return Err(format!(
            "refused non-regular entry (type '{first}') in tar archive"
        ));
    }
    let parts: Vec<&str> = line.split_whitespace().collect();
    if parts.len() < 6 {
        return Err(format!("unparsable tar listing line: '{line}'"));
    }
    let size_token = if parts[1].contains('/') {
        // GNU tar: perms owner/group size date time path...
        parts.get(2)
    } else if parts[1].bytes().all(|b| b.is_ascii_digit()) {
        // BSD/macOS tar: perms links owner group size mon day time path...
        parts.get(4)
    } else {
        None
    };
    let sz_str = size_token.ok_or_else(|| format!("unparsable tar listing size: '{line}'"))?;
    sz_str
        .parse::<u64>()
        .map_err(|_| format!("unparsable tar listing size '{sz_str}' in '{line}'"))
}

/// Parses one line of `unzip -Zl`. Returns `Ok(Some(size))` for file/dir entries,
/// `Ok(None)` for header/footer lines, and `Err` for symlinks or unparsable sizes.
pub fn parse_zip_listing_line(line: &str) -> Result<Option<u64>, String> {
    let trimmed = line.trim_start();
    if trimmed.is_empty() || trimmed.starts_with("Archive:") || trimmed.starts_with("Zip file size:") {
        return Ok(None);
    }
    let mode = trimmed.split_whitespace().next().unwrap_or("");
    let first = mode.chars().next().unwrap_or(' ');
    let is_mode = mode.len() >= 7
        && "-?dlpcbs".contains(first)
        && mode.chars().skip(1).all(|c| "rwxsStTah-".contains(c));
    if !is_mode {
        // The footer: "<n> file(s), <bytes> bytes uncompressed, ...". Any
        // other line is unexpected and refused rather than skipped, so an
        // entry can never escape the size cap.
        let mut words = trimmed.split_whitespace();
        let count_ok = words.next().is_some_and(|w| w.bytes().all(|b| b.is_ascii_digit()));
        let unit_ok = matches!(words.next(), Some("file,") | Some("files,"));
        if count_ok && unit_ok && trimmed.contains(" bytes uncompressed") {
            return Ok(None);
        }
        return Err(format!("unexpected zip listing line '{line}'"));
    }
    if first == 'l' {
        return Err("refused symlink entry in zip archive".to_string());
    }
    if matches!(first, 'p' | 'c' | 'b' | 's') {
        return Err(format!("refused special entry (type '{first}') in zip archive"));
    }
    let parts: Vec<&str> = trimmed.split_whitespace().collect();
    let sz_str = parts
        .get(3)
        .ok_or_else(|| format!("unparsable zip listing size in '{line}'"))?;
    let sz = sz_str
        .parse::<u64>()
        .map_err(|_| format!("unparsable zip listing size '{sz_str}' in '{line}'"))?;
    Ok(Some(sz))
}

fn check_tar_listing(archive: &Path, max_bytes: u64, max_entries: usize) -> Result<(), String> {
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
    let mut count = 0usize;
    let mut total_bytes = 0u64;
    for line in String::from_utf8_lossy(&out.stdout).lines() {
        if line.trim().is_empty() {
            continue;
        }
        count += 1;
        if count > max_entries {
            return Err(format!("archive exceeds {max_entries} entries"));
        }
        let sz = parse_tar_listing_line(line)?;
        total_bytes = total_bytes.saturating_add(sz);
        if total_bytes > max_bytes {
            return Err("archive exceeds extracted size limit".to_string());
        }
    }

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

fn check_zip_listing(archive: &Path, max_bytes: u64, max_entries: usize) -> Result<(), String> {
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
        if count > max_entries {
            return Err(format!("archive exceeds {max_entries} entries"));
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
        if let Some(sz) = parse_zip_listing_line(line)? {
            total_bytes = total_bytes.saturating_add(sz);
            if total_bytes > max_bytes {
                return Err("archive exceeds extracted size limit".to_string());
            }
        }
    }
    Ok(())
}

/// Inspects and extracts `archive` into `dest` with default 1 GiB / 20,000-entry limits.
pub fn extract_and_verify(archive: &Path, kind: ArchiveKind, dest: &Path) -> Result<(), String> {
    extract_and_verify_with_limits(archive, kind, dest, MAX_EXTRACTED_BYTES, MAX_ARCHIVE_ENTRIES)
}

/// Inspects and extracts `archive` into `dest` enforcing explicit size and entry caps.
pub fn extract_and_verify_with_limits(
    archive: &Path,
    kind: ArchiveKind,
    dest: &Path,
    max_bytes: u64,
    max_entries: usize,
) -> Result<(), String> {
    let arc_meta = fs::metadata(archive)
        .map_err(|e| format!("cannot stat archive {}: {e}", archive.display()))?;
    if arc_meta.len() > max_bytes {
        return Err("archive file exceeds size limit".to_string());
    }

    match kind {
        ArchiveKind::TarGz => {
            check_tar_listing(archive, max_bytes, max_entries)?;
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
            check_zip_listing(archive, max_bytes, max_entries)?;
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
    verify_extracted_tree(dest, max_bytes, max_entries)
}

/// Recursively walks `root` with `symlink_metadata` (never following symlinks),
/// rejecting symlinks, hardlinks, FIFOs, sockets, and device nodes, enforcing
/// size/entry limits, and clearing setuid/setgid bits (`mode & !0o6000`).
pub fn verify_extracted_tree(root: &Path, max_bytes: u64, max_entries: usize) -> Result<(), String> {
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
            if entries > max_entries {
                return Err(format!("extracted tree exceeds {max_entries} entries"));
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
                if total_bytes > max_bytes {
                    return Err("extracted archive exceeds size limit".to_string());
                }
            } else {
                stack.push(path);
            }
        }
    }
    Ok(())
}
