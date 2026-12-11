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
    /// Could not verify client count or confirm exit; fail-safe: broker left running.
    Failed(String),
}

fn is_bidi_control(c: char) -> bool {
    matches!(
        c,
        '\u{061C}' | '\u{200E}'..='\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}'
    )
}

/// Strips ANSI escapes, control chars (including `\n`/`\r`), and Unicode bidi
/// override/isolate controls so session names are safe in UI, files, and OSC 0.
pub fn sanitize_session_name(raw: &str) -> String {
    sanitize_agent_text(raw)
        .chars()
        .filter(|&c| !c.is_control() && !is_bidi_control(c) && c != '\x1b' && c != '\x07' && c != '\u{9c}')
        .collect::<String>()
        .trim()
        .to_string()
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
    let _ = ensure_safe_logs_dir(store)?;
    let path = name_file_path(store, broker_id);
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
    let clean = sanitize_session_name(&text);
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
    let clean = sanitize_session_name(new_name);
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
        Err(e) => {
            if !sock.exists()
                || matches!(
                    super::agent_conn_rec::read_broker_record_state(&sock),
                    super::agent_conn_rec::BrokerRecState::Exited(_)
                )
            {
                return SoleShutdown::ShutDown;
            }
            return SoleShutdown::Failed(format!("cannot reach broker socket: {e}"));
        }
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
        // is already marked exited when the caller returns. Note: `backmux
        // server` without `-w` returns exit 1 with "has ended" once stopped.
        if let Err(e) = backmux_output(&["wait", broker_id, "--exit", "--timeout", "5000"], cwd) {
            let exited = !sock.exists()
                || e.contains("has ended")
                || matches!(
                    super::agent_conn_rec::read_broker_record_state(&sock),
                    super::agent_conn_rec::BrokerRecState::Exited(_)
                );
            if !exited {
                return SoleShutdown::Failed(format!("broker did not finish exiting: {e}"));
            }
        }
        SoleShutdown::ShutDown
    } else {
        let others = val
            .pointer("/result/otherClients")
            .and_then(Value::as_u64)
            .unwrap_or(1) as usize;
        SoleShutdown::KeptForOthers(others)
    }
}

/// Strips control characters, bidi controls, and OSC/CSI escapes from a terminal title.
pub fn sanitize_terminal_title(title: &str) -> String {
    sanitize_session_name(title).chars().take(120).collect()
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
        assert!(!is_valid_record_alias("123456789012"));
        assert!(is_valid_record_alias("12345678901g"));
    }

    #[test]
    fn terminal_title_and_name_strip_csi_osc_and_bidi() {
        let dirty = "hello\x1b]0;pwned\x07\x1b[31m\u{202E} world\r\n";
        assert_eq!(sanitize_terminal_title(dirty), "hello world");
        assert_eq!(sanitize_session_name(dirty), "hello world");
    }
}
