//! Per-folder persistent prompt history for `backmux interface`.
//!
//! History is stored under `<store>/history/<sha256-prefix>.jsonl` (mode
//! `0600` inside a `0700` directory), opened with `O_NOFOLLOW`, bounded to 500
//! entries, updated atomically via temp file + `rename`, and stripped of
//! terminal control-sequence injections on both write and load.

use std::fs::{self, DirBuilder, OpenOptions};
use std::io::{self, Read, Write};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use crate::AtomicU64;
use std::sync::atomic::Ordering;

use sha2::{Digest, Sha256};

/// Maximum number of prompt history entries retained per folder.
pub const MAX_HISTORY_ENTRIES: usize = 500;
const MAX_HISTORY_BYTES: u64 = 2 * 1024 * 1024;

static TMP_SEQ: AtomicU64 = AtomicU64::new(0);

/// Strips ANSI CSI/OSC escape sequences and C0/C1 control characters (keeping
/// `\n` and `\t`) so persisted history can never inject terminal controls.
pub fn sanitize_history_entry(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut chars = raw.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\x1b' {
            match chars.peek().copied() {
                Some('[') => {
                    chars.next();
                    // CSI: parameter/intermediate bytes 0x20..=0x3F, final byte 0x40..=0x7E.
                    for ch in chars.by_ref() {
                        if ('@'..='~').contains(&ch) {
                            break;
                        }
                    }
                }
                Some(']') => {
                    chars.next();
                    // OSC: terminated by BEL (\x07) or ST (\x1b\\).
                    while let Some(ch) = chars.next() {
                        if ch == '\x07' {
                            break;
                        }
                        if ch == '\x1b' && chars.peek() == Some(&'\\') {
                            chars.next();
                            break;
                        }
                    }
                }
                Some(next) if ('@'..='_').contains(&next) => {
                    chars.next();
                }
                _ => {}
            }
            continue;
        }
        let code = c as u32;
        if c == '\n' || c == '\t' {
            out.push(c);
        } else if code < 0x20 || code == 0x7f || (0x80..=0x9f).contains(&code) {
            continue;
        } else {
            out.push(c);
        }
    }
    out
}

/// Computes the stable per-folder history key (32 hex chars of SHA-256 of the
/// canonicalized folder path).
pub fn folder_key(cwd: &Path) -> String {
    let canonical = fs::canonicalize(cwd).unwrap_or_else(|_| cwd.to_path_buf());
    let mut hasher = Sha256::new();
    hasher.update(canonical.as_os_str().as_encoded_bytes());
    let digest = hasher.finalize();
    let mut hex = String::with_capacity(32);
    for b in &digest[..16] {
        use std::fmt::Write as _;
        let _ = write!(hex, "{b:02x}");
    }
    hex
}

/// Returns the history file path for `cwd` inside `store_dir`.
pub fn history_path(store_dir: &Path, cwd: &Path) -> PathBuf {
    store_dir
        .join("history")
        .join(format!("{}.jsonl", folder_key(cwd)))
}

/// Loads up to `MAX_HISTORY_ENTRIES` sanitized prompt history entries for `cwd`.
/// Returns an empty list if the file is missing, is a symlink, or cannot be read.
pub fn load_folder_history(store_dir: &Path, cwd: &Path) -> Vec<String> {
    let dir = store_dir.join("history");
    if is_symlink(&dir) {
        return Vec::new();
    }
    let path = history_path(store_dir, cwd);
    let Ok(file) = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW)
        .open(&path)
    else {
        return Vec::new();
    };
    let Ok(meta) = file.metadata() else {
        return Vec::new();
    };
    if !meta.is_file() {
        return Vec::new();
    }
    let mut buf = String::new();
    if file.take(MAX_HISTORY_BYTES).read_to_string(&mut buf).is_err() {
        return Vec::new();
    }
    let mut entries: Vec<String> = Vec::new();
    for line in buf.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let Ok(raw) = serde_json::from_str::<String>(trimmed) else {
            continue;
        };
        let clean = sanitize_history_entry(&raw);
        if clean.trim().is_empty() {
            continue;
        }
        if entries.last().map(String::as_str) != Some(clean.as_str()) {
            entries.push(clean);
        }
    }
    if entries.len() > MAX_HISTORY_ENTRIES {
        let drain = entries.len() - MAX_HISTORY_ENTRIES;
        entries.drain(..drain);
    }
    entries
}

/// Atomically persists `entries` (sanitized, bounded to `MAX_HISTORY_ENTRIES`)
/// for `cwd` under `store_dir/history/` with mode `0600` and `O_NOFOLLOW`.
pub fn save_folder_history(store_dir: &Path, cwd: &Path, entries: &[String]) -> io::Result<()> {
    let dir = store_dir.join("history");
    ensure_private_dir(&dir)?;

    let key = folder_key(cwd);
    let target = dir.join(format!("{key}.jsonl"));
    if is_symlink(&target) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "refusing to overwrite symlinked history file",
        ));
    }

    let mut clean: Vec<String> = Vec::with_capacity(entries.len().min(MAX_HISTORY_ENTRIES));
    for raw in entries {
        let s = sanitize_history_entry(raw);
        if s.trim().is_empty() {
            continue;
        }
        if clean.last().map(String::as_str) != Some(s.as_str()) {
            clean.push(s);
        }
    }
    if clean.len() > MAX_HISTORY_ENTRIES {
        let drain = clean.len() - MAX_HISTORY_ENTRIES;
        clean.drain(..drain);
    }

    let seq = TMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let pid = std::process::id();
    let tmp = dir.join(format!(".{key}.{pid}.{seq}.tmp"));
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW)
        .open(&tmp)?;
    let write_res = (|| -> io::Result<()> {
        for entry in &clean {
            let encoded = serde_json::to_string(entry)
                .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
            file.write_all(encoded.as_bytes())?;
            file.write_all(b"\n")?;
        }
        file.sync_all()?;
        Ok(())
    })();
    if let Err(err) = write_res {
        let _ = fs::remove_file(&tmp);
        return Err(err);
    }
    drop(file);
    if let Err(err) = fs::rename(&tmp, &target) {
        let _ = fs::remove_file(&tmp);
        return Err(err);
    }
    Ok(())
}

fn is_symlink(path: &Path) -> bool {
    fs::symlink_metadata(path)
        .map(|m| m.file_type().is_symlink())
        .unwrap_or(false)
}

fn ensure_private_dir(dir: &Path) -> io::Result<()> {
    if is_symlink(dir) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "refusing to use symlinked history directory",
        ));
    }
    if !dir.exists() {
        DirBuilder::new().mode(0o700).recursive(true).create(dir)?;
    }
    let meta = fs::symlink_metadata(dir)?;
    if !meta.is_dir() || meta.file_type().is_symlink() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "history path is not a directory",
        ));
    }
    let _ = fs::set_permissions(dir, fs::Permissions::from_mode(0o700));
    Ok(())
}
