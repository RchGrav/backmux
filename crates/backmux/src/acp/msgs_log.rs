//! `.msgs` history persistence and 128-bit idempotency-key deduplication index.
//!
//! Delivered messages are appended in Backmux's standard format:
//!   `<6-hex-id> <unix_secs> <from_call> <sender_or_dash> <hextext>\n`
//! Followed (for ACP broker messages) by a metadata comment line:
//!   `#key - <32-hex-key> <6-hex-id> [acknowledged|failed]\n`
//! C readers (`acp_msg.c`, `help_reader.c`) parse with `%7s %lld %d %77s`,
//! which cleanly skips `#key - ...` because `-` fails `%lld`.

use std::collections::{HashMap, HashSet};
use std::fs::{self, File, OpenOptions};
use std::io::{BufRead, BufReader, Write};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};

use crate::acp::client::AcpError;
use crate::acp::queue::{msg_dir_for_store, QueuedMsg};
use crate::acp::sock::validate_broker_id;

#[cfg(test)]
static MSGS_READ_COUNTS: std::sync::OnceLock<std::sync::Mutex<HashMap<PathBuf, usize>>> =
    std::sync::OnceLock::new();

#[cfg(test)]
fn record_msgs_read(path: &Path) {
    let m = MSGS_READ_COUNTS.get_or_init(|| std::sync::Mutex::new(HashMap::new()));
    let mut guard = m.lock().unwrap_or_else(|e| e.into_inner());
    *guard.entry(path.to_path_buf()).or_insert(0) += 1;
}

#[cfg(test)]
pub(crate) fn msgs_read_count_for(path: &Path) -> usize {
    let Some(m) = MSGS_READ_COUNTS.get() else {
        return 0;
    };
    *m.lock().unwrap_or_else(|e| e.into_inner()).get(path).unwrap_or(&0)
}

/// In-memory index loaded in a single streaming pass over `<msg_dir>/<id>.msgs`.
#[derive(Debug, Default, Clone)]
pub struct MsgsIndex {
    pub delivered_keys: HashMap<String, String>,
    pub delivered_ids: HashSet<String>,
    pub recent_delivered_count: usize,
}

/// Metadata fingerprint of `.acp.queue` used to distinguish self-writes from
/// external offline writes without spinning `QueueWatcher`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FileStamp {
    pub dev: u64,
    pub ino: u64,
    pub size: u64,
    pub mtime_sec: i64,
    pub mtime_nsec: i64,
}

pub fn file_stamp(path: &Path) -> Option<FileStamp> {
    let m = fs::metadata(path).ok()?;
    Some(FileStamp {
        dev: m.dev(),
        ino: m.ino(),
        size: m.size(),
        mtime_sec: m.mtime(),
        mtime_nsec: m.mtime_nsec(),
    })
}

/// Directory storing `<id>.json` records.
pub fn record_dir_for_store(store_dir: &Path) -> PathBuf {
    if store_dir.join("runs").is_dir() {
        store_dir.join("runs")
    } else {
        store_dir.to_path_buf()
    }
}

pub fn msgs_history_path(store_dir: &Path, broker_id: &str) -> Result<PathBuf, AcpError> {
    validate_broker_id(broker_id)?;
    Ok(msg_dir_for_store(store_dir).join(format!("{broker_id}.msgs")))
}

/// Scans `<msg_dir>/<broker_id>.msgs` in a single streaming pass to populate
/// delivered keys, delivered 6-hex display IDs, and recent (last 60 s) count.
/// Call once at broker startup or at most once per offline CLI invocation.
pub fn load_msgs_index(store_dir: &Path, broker_id: &str, now_secs: u64) -> MsgsIndex {
    let mut idx = MsgsIndex::default();
    let Ok(path) = msgs_history_path(store_dir, broker_id) else {
        return idx;
    };
    let Ok(file) = File::open(&path) else {
        return idx;
    };
    #[cfg(test)]
    record_msgs_read(&path);

    let mut reader = BufReader::new(file);
    let mut buf = Vec::with_capacity(256);
    loop {
        buf.clear();
        match reader.read_until(b'\n', &mut buf) {
            Ok(0) | Err(_) => break,
            Ok(_) => {}
        }
        // Only the leading metadata tokens are needed; skip scanning huge hex payloads.
        let prefix_len = buf.len().min(256);
        let head = String::from_utf8_lossy(&buf[..prefix_len]);
        let mut parts = head.split_whitespace();
        let Some(first) = parts.next() else {
            continue;
        };
        if first == "#key" {
            if parts.next() == Some("-") {
                if let (Some(k), Some(id)) = (parts.next(), parts.next()) {
                    idx.delivered_keys.insert(k.to_string(), id.to_string());
                    if id.len() == 6 && id.bytes().all(|b| b.is_ascii_hexdigit()) {
                        idx.delivered_ids.insert(id.to_string());
                    }
                }
            }
            continue;
        }
        if first.len() == 6 && first.bytes().all(|b| b.is_ascii_hexdigit()) {
            idx.delivered_ids.insert(first.to_string());
        }
        if let Some(ts) = parts.next().and_then(|s| s.parse::<u64>().ok()) {
            if now_secs.saturating_sub(ts) < 60 {
                idx.recent_delivered_count += 1;
            }
        }
    }
    idx
}

/// Returns `requested` when unused in both `used` and `delivered_ids`,
/// otherwise generates a fresh non-colliding 6-hex display ID (zero disk I/O).
pub fn resolve_unique_msg_id_with_set(
    requested: Option<&str>,
    used: &[QueuedMsg],
    delivered_ids: &HashSet<String>,
) -> String {
    if let Some(req) = requested.filter(|s| !s.is_empty()) {
        if !used.iter().any(|m| m.id == req) && !delivered_ids.contains(req) {
            return req.to_string();
        }
    }
    for _ in 0..64 {
        let cand = crate::acp::queue::generate_msg_id(used);
        if !delivered_ids.contains(&cand) {
            return cand;
        }
    }
    crate::acp::queue::generate_msg_id(used)
}

/// Appends one delivered message line (plus optional `#key - <key> <id>` index
/// line) to `<msg_dir>/<broker_id>.msgs`.
#[allow(clippy::too_many_arguments)]
pub fn append_msgs_history(
    store_dir: &Path,
    broker_id: &str,
    msg_id: &str,
    ts_secs: u64,
    from_call: bool,
    sender: Option<&str>,
    text: &str,
    idempotency_key: Option<&str>,
    acknowledged: bool,
) -> Result<(), AcpError> {
    let path = msgs_history_path(store_dir, broker_id)?;
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() && !parent.exists() {
            let _ = fs::create_dir_all(parent);
        }
    }
    let label = sender
        .map(str::trim)
        .filter(|s| !s.is_empty() && !s.chars().any(char::is_whitespace))
        .unwrap_or("-");
    let mut line = format!("{msg_id} {ts_secs} {} {label} ", usize::from(from_call));
    line.reserve(text.len() * 2 + 64);
    const HEX: &[u8; 16] = b"0123456789abcdef";
    for &b in text.as_bytes() {
        line.push(HEX[(b >> 4) as usize] as char);
        line.push(HEX[(b & 0x0f) as usize] as char);
    }
    line.push('\n');
    if let Some(k) = idempotency_key.filter(|k| !k.is_empty()) {
        let outcome = if acknowledged { "acknowledged" } else { "failed" };
        line.push_str(&format!("#key - {k} {msg_id} {outcome}\n"));
    }
    let mut file = OpenOptions::new()
        .create(true)
        .append(true)
        .mode(0o600)
        .open(&path)
        .map_err(|e| AcpError::Io(format!("open {}: {e}", path.display())))?;
    file.write_all(line.as_bytes())
        .map_err(|e| AcpError::Io(format!("write {}: {e}", path.display())))?;
    Ok(())
}
