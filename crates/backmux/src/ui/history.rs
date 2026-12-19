//! Per-folder persistent prompt history for `backmux interface`.
//!
//! History is stored under `<store>/history/<sha256-prefix>.jsonl` (mode
//! `0600` inside a `0700` directory), opened with `O_NOFOLLOW`, bounded to 500
//! entries and 2 MiB, updated atomically under a per-folder lock, and stripped of
//! terminal control-sequence injections on both write and load.

use std::collections::VecDeque;
use std::fs::{self, DirBuilder, OpenOptions};
use std::io::{self, BufRead, BufReader, Read, Write};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};

/// Maximum number of prompt history entries retained per folder.
pub const MAX_HISTORY_ENTRIES: usize = 500;
const MAX_HISTORY_BYTES: usize = 2 * 1024 * 1024;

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

/// Keep the exact JSON representation with each entry. Quotes, escapes and
/// the terminating newline count towards the byte limit.
#[derive(Default)]
struct History {
    entries: VecDeque<(String, Vec<u8>)>,
    bytes: usize,
}

impl History {
    fn push(&mut self, raw: &str) -> io::Result<()> {
        let clean = sanitize_history_entry(raw);
        if clean.trim().is_empty()
            || clean.len() > MAX_HISTORY_BYTES
            || self.entries.back().is_some_and(|(last, _)| last == &clean)
        {
            return Ok(());
        }
        let mut line = serde_json::to_vec(&clean)?;
        line.push(b'\n');
        if line.len() > MAX_HISTORY_BYTES {
            // A single paste must not evict the entire history.
            return Ok(());
        }
        self.bytes += line.len();
        self.entries.push_back((clean, line));
        while self.entries.len() > MAX_HISTORY_ENTRIES || self.bytes > MAX_HISTORY_BYTES {
            self.bytes -= self.entries.pop_front().unwrap().1.len();
        }
        Ok(())
    }
}

fn read_history(path: &Path, recover: bool) -> io::Result<History> {
    let mut history = History::default();
    let file = match OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)
    {
        Ok(file) => file,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(history),
        Err(err) => return Err(err),
    };
    if !file.metadata()?.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "expected a history file",
        ));
    }

    // Older versions wrote files larger than the read limit. Decode whole
    // records, even when a multibyte character straddles the old cutoff.
    let mut reader = BufReader::new(file);
    let mut line = Vec::new();
    loop {
        line.clear();
        let n = (&mut reader)
            .take(MAX_HISTORY_BYTES as u64 + 1)
            .read_until(b'\n', &mut line)?;
        if n == 0 {
            break;
        }
        if n > MAX_HISTORY_BYTES {
            if !line.ends_with(b"\n") {
                reader.skip_until(b'\n')?;
            }
            continue;
        }
        if line.iter().all(u8::is_ascii_whitespace) {
            continue;
        }
        match serde_json::from_slice::<String>(&line) {
            Ok(text) => history.push(&text)?,
            // Recall can display intact entries around a damaged line.
            // Never overwrite that file during a later submission.
            Err(_) if recover => continue,
            Err(err) => return Err(io::Error::new(io::ErrorKind::InvalidData, err)),
        }
    }
    Ok(history)
}

/// Load recent complete prompts from this folder. Missing or inaccessible
/// history does not prevent starting the interface.
pub fn load_folder_history(store_dir: &Path, cwd: &Path) -> Vec<String> {
    if is_symlink(&store_dir.join("history")) {
        return Vec::new();
    }
    read_history(&history_path(store_dir, cwd), true)
        .unwrap_or_default()
        .entries
        .into_iter()
        .map(|(text, _)| text)
        .collect()
}

/// Merge new submissions in order. Callers pass only the submitted prompts,
/// since their local history can predate another window's submissions.
pub fn save_folder_history(store_dir: &Path, cwd: &Path, entries: &[String]) -> io::Result<()> {
    let dir = store_dir.join("history");
    ensure_private_dir(&dir)?;
    let key = folder_key(cwd);
    let target = dir.join(format!("{key}.jsonl"));
    // Atomic replacement changes the history inode. The separate lock file
    // must stay in place across the read, merge and rename.
    let lock = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(dir.join(format!("{key}.lock")))?;
    if !lock.metadata()?.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "expected a history lock file",
        ));
    }
    lock.lock()?;
    let mut history = read_history(&target, false)?;
    for entry in entries {
        history.push(entry)?;
    }
    let mut tmp = tempfile::NamedTempFile::new_in(&dir)?;
    for (_, line) in history.entries {
        tmp.write_all(&line)?;
    }
    tmp.as_file().sync_all()?;
    tmp.persist(target)?;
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
    fs::set_permissions(dir, fs::Permissions::from_mode(0o700))
}

#[cfg(test)]
#[path = "history_tests.rs"]
mod tests;
