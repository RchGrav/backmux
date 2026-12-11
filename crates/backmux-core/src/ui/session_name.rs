//! Session naming, sanitization, terminal titles, and atomic sole-client
//! broker shutdown helpers for `backmux interface`.

use std::fs::{self, OpenOptions};
use std::io::{self, BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::{json, Value};

use super::agent_cmd::backmux_output;
use super::format_ui::sanitize_agent_text;
use crate::acp::sock::{broker_socket_path, connect_unix_socket};

/// Outcome of an atomic `_backmux/shutdown_if_sole` request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SoleShutdown {
    /// Broker confirmed no other registered client and shut down cleanly.
    ShutDown,
    /// Another registered client is attached; broker stays running.
    KeptForOthers(usize),
    /// Could not verify client count (timeout, unsupported RPC, or I/O error);
    /// fail-safe: broker was left running.
    Failed(String),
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
    // Reject full 12-hex Backmux IDs (first char 'a'..'f', 12 lowercase hex digits).
    if bytes.len() == 12
        && (b'a'..=b'f').contains(&bytes[0])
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

/// Sanitizes and persists an explicit session name for `broker_id` using
/// `O_NOFOLLOW` and `fchmod(..., 0o600)`.
pub fn save_session_name(store: &Path, broker_id: &str, name: &str) -> io::Result<String> {
    let clean = sanitize_agent_text(name).trim().to_string();
    if clean.is_empty() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "session name cannot be empty",
        ));
    }
    let path = name_file_path(store, broker_id);
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let mut opts = OpenOptions::new();
    opts.create(true).write(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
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
    let text = fs::read_to_string(name_file_path(store, broker_id)).ok()?;
    let clean = sanitize_agent_text(&text).trim().to_string();
    (!clean.is_empty()).then_some(clean)
}

/// Renames a session: always saves the sanitized display name in `.acp.name`,
/// and updates the Backmux record alias when valid and unused.
pub fn rename_session(
    store: &Path,
    broker_id: &str,
    new_name: &str,
    cwd: &Path,
) -> Result<(String, Option<String>), String> {
    let clean = sanitize_agent_text(new_name).trim().to_string();
    if clean.is_empty() {
        return Err("Session name cannot be empty.".to_string());
    }
    save_session_name(store, broker_id, &clean)
        .map_err(|e| format!("cannot save session name: {e}"))?;
    let mut note = None;
    if is_valid_record_alias(&clean) {
        if let Err(e) = backmux_output(&["rename", broker_id, &clean], cwd) {
            note = Some(format!("record alias unchanged: {e}"));
        }
    }
    Ok((clean, note))
}

/// Atomically asks the broker to shut down only if no registered client other
/// than `self_client_id` is connected. Fail-safe: never kills on RPC error.
pub fn request_shutdown_if_sole(
    store: &Path,
    broker_id: &str,
    self_client_id: Option<u64>,
    cwd: &Path,
) -> SoleShutdown {
    let sock = match broker_socket_path(store, broker_id) {
        Ok(p) => p,
        Err(e) => return SoleShutdown::Failed(e.to_string()),
    };
    let mut stream = match connect_unix_socket(&sock) {
        Ok(s) => s,
        Err(_) => return SoleShutdown::ShutDown,
    };
    let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(2)));
    let req = json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "_backmux/shutdown_if_sole",
        "params": {"selfClientId": self_client_id},
    });
    if stream
        .write_all(req.to_string().as_bytes())
        .and_then(|_| stream.write_all(b"\n"))
        .and_then(|_| stream.flush())
        .is_err()
    {
        return SoleShutdown::Failed("could not send shutdown check to broker".into());
    }
    let mut reader = BufReader::new(stream);
    let mut line = String::new();
    if reader.read_line(&mut line).is_err() || line.trim().is_empty() {
        return SoleShutdown::Failed("broker did not reply to shutdown check".into());
    }
    let Ok(val) = serde_json::from_str::<Value>(line.trim()) else {
        return SoleShutdown::Failed("invalid shutdown reply from broker".into());
    };
    if let Some(err) = val.get("error") {
        let msg = err
            .get("message")
            .and_then(Value::as_str)
            .unwrap_or("broker rejected shutdown check");
        return SoleShutdown::Failed(msg.to_string());
    }
    let Some(shutdown) = val.pointer("/result/shutdown").and_then(Value::as_bool) else {
        return SoleShutdown::Failed("broker reply missing shutdown field".into());
    };
    if shutdown {
        drop(reader);
        // Wait for broker exit via pidfd/kqueue (zero polling) so the record
        // is already marked exited when the caller returns.
        let _ = backmux_output(&["wait", broker_id, "--exit", "--timeout", "5000"], cwd);
        SoleShutdown::ShutDown
    } else {
        let others = val
            .pointer("/result/otherClients")
            .and_then(Value::as_u64)
            .unwrap_or(1) as usize;
        SoleShutdown::KeptForOthers(others)
    }
}

/// Strips control characters and OSC/CSI escape bytes from a terminal title.
pub fn sanitize_terminal_title(title: &str) -> String {
    sanitize_agent_text(title)
        .chars()
        .filter(|c| !c.is_control() && *c != '\x1b' && *c != '\x07' && *c != '\u{9c}')
        .take(120)
        .collect::<String>()
        .trim()
        .to_string()
}

/// Writes an OSC 0 terminal title safely.
pub fn write_terminal_title(title: &str) {
    let clean = sanitize_terminal_title(title);
    if clean.is_empty() {
        return;
    }
    let mut out = io::stdout();
    let _ = write!(out, "\x1b]0;{clean}\x07");
    let _ = out.flush();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn alias_validation_matches_backmux_valid_alias() {
        assert!(is_valid_record_alias("my-session_1"));
        assert!(!is_valid_record_alias(""));
        assert!(!is_valid_record_alias("-flag"));
        assert!(!is_valid_record_alias("v1.2"));
        assert!(!is_valid_record_alias("fix auth"));
        assert!(!is_valid_record_alias("a1b2c3d4e5f6"));
        assert!(is_valid_record_alias("123456789012"));
    }

    #[test]
    fn terminal_title_strips_csi_and_osc_escapes() {
        let dirty = "hello\x1b]0;pwned\x07\x1b[31m world\n";
        assert_eq!(sanitize_terminal_title(dirty), "hello world");
    }
}
