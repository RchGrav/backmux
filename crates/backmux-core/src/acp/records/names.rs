//! Persistent broker display names and process record aliases.
use crate::{acp::sock::validate_broker_id, agent_text::sanitize_agent_text};
use std::fs::{self, OpenOptions};
use std::io::{self, Read, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

fn is_bidi_control(c: char) -> bool {
    matches!(
        c,
        '\u{061C}' | '\u{200E}'..='\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}'
    )
}

/// Strips ANSI escapes, control chars, and Unicode bidi override/isolate
/// controls so session names are safe in UI, files, and OSC 0. Newlines and
/// carriage returns become spaces (collapsed) so `"foo\nbar"` becomes `"foo bar"`.
pub fn sanitize_session_name(raw: &str) -> String {
    let mut out = String::new();
    let mut prev_space = false;
    for c in sanitize_agent_text(raw).chars() {
        if c == '\n' || c == '\r' {
            if !prev_space && !out.is_empty() {
                out.push(' ');
                prev_space = true;
            }
            continue;
        }
        if c.is_control() || is_bidi_control(c) || c == '\x1b' || c == '\x07' || c == '\u{9c}' {
            continue;
        }
        if c == ' ' {
            if !prev_space && !out.is_empty() {
                out.push(' ');
                prev_space = true;
            }
        } else {
            out.push(c);
            prev_space = false;
        }
    }
    out.trim().to_string()
}

/// Exact Rust equivalent of C `backmux_valid_alias` (`src/core/validate.c`).
pub fn is_valid_record_alias(name: &str) -> bool {
    let bytes = name.as_bytes();
    if bytes.is_empty() || bytes.len() > 64 || bytes[0] == b'-' {
        return false;
    }
    if !bytes
        .iter()
        .all(|b| b.is_ascii_alphanumeric() || *b == b'_' || *b == b'-')
    {
        return false;
    }
    // Reject all 12-char lowercase hex strings (matching `backmux_valid_id`).
    if bytes.len() == 12
        && bytes
            .iter()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(b))
    {
        return false;
    }
    true
}

fn name_file_path(store: &Path, broker_id: &str) -> PathBuf {
    store.join("logs").join(format!("{broker_id}.acp.name"))
}

fn ensure_safe_logs_dir(store: &Path) -> io::Result<PathBuf> {
    let logs = store.join("logs");
    match fs::symlink_metadata(&logs) {
        Ok(md) => {
            if md.file_type().is_symlink() || !md.file_type().is_dir() {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "refusing symlink or non-directory logs path",
                ));
            }
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            fs::create_dir_all(&logs)?;
            let md = fs::symlink_metadata(&logs)?;
            if md.file_type().is_symlink() || !md.file_type().is_dir() {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "refusing symlink or non-directory logs path",
                ));
            }
        }
        Err(e) => return Err(e),
    }
    Ok(logs)
}

/// Sanitizes and persists an explicit session name for `broker_id` using
/// symlink checks on `<store>/logs`, `O_NOFOLLOW`, and `fchmod(..., 0o600)`.
pub fn save_session_name(store: &Path, broker_id: &str, name: &str) -> io::Result<String> {
    let clean = sanitize_session_name(name);
    if clean.is_empty() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "session name cannot be empty",
        ));
    }
    validate_broker_id(broker_id)
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidInput, e.to_string()))?;
    ensure_safe_logs_dir(store)?;
    let path = name_file_path(store, broker_id);
    let mut opts = OpenOptions::new();
    opts.create(true).write(true).truncate(true);
    #[cfg(unix)]
    {
        opts.mode(0o600).custom_flags(libc::O_NOFOLLOW);
    }
    let mut f = opts.open(&path)?;
    #[cfg(unix)]
    {
        use std::os::unix::io::AsRawFd;
        if unsafe { libc::fchmod(f.as_raw_fd(), 0o600) } != 0 {
            return Err(io::Error::last_os_error());
        }
    }
    f.write_all(clean.as_bytes())?;
    f.write_all(b"\n")?;
    f.flush()?;
    Ok(clean)
}

/// Reads and sanitizes an explicit session name for `broker_id`, if set.
pub fn load_session_name(store: &Path, broker_id: &str) -> Option<String> {
    validate_broker_id(broker_id).ok()?;
    if !store.join("logs").symlink_metadata().ok()?.is_dir() {
        return None;
    }
    let mut file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(name_file_path(store, broker_id))
        .ok()?;
    if !file.metadata().ok()?.is_file() {
        return None;
    }
    let mut text = String::new();
    file.read_to_string(&mut text).ok()?;
    let clean = sanitize_session_name(&text);
    (!clean.is_empty() && !crate::acp::operator::is_operator_primer(&clean)).then_some(clean)
}
