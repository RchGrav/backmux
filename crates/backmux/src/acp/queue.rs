//! Durable on-disk message queue and `.msgs` history for ACP brokers.
//!
//! Pending messages for broker `<id>` are stored as JSONL in
//! `<msg_dir>/<id>.acp.queue` (mode `0600`), serialized by an advisory `flock`
//! on `<msg_dir>/<id>.acp.queue.lock` (mode `0600`). Every rewrite writes to a
//! temp file, calls `sync_all()`, atomically renames over `.acp.queue`, and
//! fsyncs the parent directory. Unparseable lines are never dropped; they are
//! preserved on rewrite and logged to stderr.

use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::os::unix::io::AsRawFd;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use rand::rngs::OsRng;
use rand::RngCore;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::acp::client::AcpError;
use crate::acp::msg_client::validate_prompt_line_size;
pub use crate::acp::msgs_log::{
    file_stamp, msgs_history_path, record_dir_for_store, FileStamp,
};
use crate::acp::msgs_log::{load_msgs_index, resolve_unique_msg_id_with_set};
use crate::acp::sock::validate_broker_id;

/// Maximum queued messages per ACP broker record.
pub const MAX_QUEUE_LEN: usize = 64;
/// Maximum serialized byte size of one broker's durable queue (4 MiB).
pub const MAX_QUEUE_BYTES: usize = 4 * 1024 * 1024;
/// Per-receiver message rate limit matching `BROKER_MSG_RATE` in `src/console/broker.c`.
pub const BROKER_MSG_RATE: usize = 20;
/// Sliding rate-limit window (60 seconds).
pub const BROKER_MSG_WINDOW_MS: u64 = 60_000;

/// Delivery state of one deliverable entry in `.acp.queue`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MsgState {
    #[default]
    Pending,
    Sending,
    Acknowledged,
    Failed,
}

/// One queued message waiting for an ACP broker to forward as `session/prompt`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct QueuedMsg {
    pub id: String,
    #[serde(rename = "idempotencyKey", default, skip_serializing_if = "String::is_empty")]
    pub idempotency_key: String,
    #[serde(default)]
    pub state: MsgState,
    pub ts_ms: u64,
    pub text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from: Option<String>,
    #[serde(rename = "fromId", default, skip_serializing_if = "Option::is_none")]
    pub from_id: Option<String>,
    #[serde(default)]
    pub operator: bool,
    #[serde(default = "default_reply")]
    pub reply: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub payload: Option<Value>,
}

fn default_reply() -> bool {
    true
}

impl QueuedMsg {
    pub fn new(
        text: String,
        from: Option<String>,
        from_id: Option<String>,
        operator: bool,
        reply: bool,
        payload: Option<Value>,
    ) -> Self {
        Self {
            id: String::new(),
            idempotency_key: String::new(),
            state: MsgState::Pending,
            ts_ms: now_ms(),
            text,
            from,
            from_id,
            operator,
            reply,
            payload: payload.filter(|v| !v.is_null()),
        }
    }

    /// Returns the entry's 128-bit idempotency key (falling back to `id` only
    /// for legacy entries written without one).
    pub fn effective_idempotency_key(&self) -> &str {
        if self.idempotency_key.is_empty() {
            &self.id
        } else {
            &self.idempotency_key
        }
    }
}

/// Parsed snapshot of `.acp.queue`, retaining any unparseable raw lines untouched.
#[derive(Debug, Default)]
pub struct QueueSnapshot {
    pub entries: Vec<QueuedMsg>,
    /// Final outcomes awaiting a durable history append. Never dispatch or withdraw these.
    pub receipts: Vec<QueuedMsg>,
    pub preserved_bad_lines: Vec<Vec<u8>>,
    pub malformed_count: usize,
    pub total_bytes: usize,
}

#[derive(Debug)]
pub enum QueueError {
    Full,
    FullBytes,
    TooLarge,
    RateLimit,
    AlreadyDelivered(String),
    Io(String),
    Json(String),
}

impl std::fmt::Display for QueueError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            QueueError::Full => write!(f, "message queue full ({MAX_QUEUE_LEN} messages)"),
            QueueError::FullBytes => write!(f, "message queue full (4 MiB limit)"),
            QueueError::TooLarge => {
                write!(f, "message too large (serialized prompt exceeds 4 MiB limit)")
            }
            QueueError::RateLimit => {
                write!(f, "rate limit: {BROKER_MSG_RATE} messages a minute to one process")
            }
            QueueError::AlreadyDelivered(id) => write!(f, "message already delivered ({id})"),
            QueueError::Io(s) => write!(f, "{s}"),
            QueueError::Json(s) => write!(f, "{s}"),
        }
    }
}

/// Finds an existing entry matching `idempotency_key` ONLY (never by 6-hex `id`).
pub fn find_duplicate_key_pos(entries: &[QueuedMsg], key: &str) -> Option<usize> {
    if key.is_empty() {
        return None;
    }
    entries
        .iter()
        .position(|e| !e.idempotency_key.is_empty() && e.idempotency_key == key)
}

/// Directory storing `<id>.msgs`, `<id>.acp.queue`, and `<id>.acp.queue.lock`.
pub fn msg_dir_for_store(store_dir: &Path) -> PathBuf {
    if store_dir.join("runs").is_dir() && store_dir.join("logs").is_dir() {
        store_dir.join("logs")
    } else {
        store_dir.to_path_buf()
    }
}

pub fn queue_path(store_dir: &Path, broker_id: &str) -> Result<PathBuf, AcpError> {
    validate_broker_id(broker_id)?;
    Ok(msg_dir_for_store(store_dir).join(format!("{broker_id}.acp.queue")))
}

pub fn queue_lock_path(store_dir: &Path, broker_id: &str) -> Result<PathBuf, AcpError> {
    validate_broker_id(broker_id)?;
    Ok(msg_dir_for_store(store_dir).join(format!("{broker_id}.acp.queue.lock")))
}

pub fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// Generates a 6-lowercase-hex-digit display ID avoiding collisions with `used`.
pub fn generate_msg_id(used: &[QueuedMsg]) -> String {
    for _ in 0..32 {
        let mut b = [0u8; 3];
        OsRng.fill_bytes(&mut b);
        let id = format!("{:02x}{:02x}{:02x}", b[0], b[1], b[2]);
        if !used.iter().any(|m| m.id == id) {
            return id;
        }
    }
    let mut b = [0u8; 3];
    OsRng.fill_bytes(&mut b);
    format!("{:02x}{:02x}{:02x}", b[0], b[1], b[2])
}

/// Generates a random 128-bit lowercase hex idempotency key (32 hex characters).
pub fn generate_idempotency_key() -> String {
    let mut b = [0u8; 16];
    OsRng.fill_bytes(&mut b);
    format!("{:032x}", u128::from_be_bytes(b))
}

fn fsync_dir(dir: &Path) {
    if let Ok(d) = File::open(dir) {
        let _ = d.sync_all();
    }
}

/// Advisory `flock` guard on `<msg_dir>/<id>.acp.queue.lock`.
pub struct QueueLock {
    _file: File,
    pub path: PathBuf,
}

impl QueueLock {
    fn open(store_dir: &Path, broker_id: &str, op: libc::c_int) -> Result<Self, QueueError> {
        let qpath = queue_path(store_dir, broker_id).map_err(|e| QueueError::Io(e.to_string()))?;
        let lpath =
            queue_lock_path(store_dir, broker_id).map_err(|e| QueueError::Io(e.to_string()))?;
        if let Some(parent) = lpath.parent() {
            if !parent.as_os_str().is_empty() && !parent.exists() {
                fs::create_dir_all(parent)
                    .map_err(|e| QueueError::Io(format!("create queue dir: {e}")))?;
                let _ = fs::set_permissions(parent, fs::Permissions::from_mode(0o700));
            }
        }
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .mode(0o600)
            .open(&lpath)
            .map_err(|e| QueueError::Io(format!("open {}: {e}", lpath.display())))?;
        loop {
            if unsafe { libc::flock(file.as_raw_fd(), op) } == 0 {
                return Ok(Self { _file: file, path: qpath });
            }
            let err = io::Error::last_os_error();
            if err.kind() == io::ErrorKind::Interrupted {
                continue;
            }
            return Err(QueueError::Io(format!("flock {}: {err}", lpath.display())));
        }
    }

    pub fn exclusive(store_dir: &Path, broker_id: &str) -> Result<Self, QueueError> {
        Self::open(store_dir, broker_id, libc::LOCK_EX)
    }

    pub fn shared(store_dir: &Path, broker_id: &str) -> Result<Self, QueueError> {
        Self::open(store_dir, broker_id, libc::LOCK_SH)
    }

    pub fn read_snapshot(&self) -> Result<QueueSnapshot, QueueError> {
        Self::read_published(&self.path)
    }

    // Writers replace the whole file by rename. History readers can inspect
    // the last published version even while a sender holds the write lock.
    fn read_published(path: &Path) -> Result<QueueSnapshot, QueueError> {
        let raw = match fs::read(path) {
            Ok(b) => b,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(QueueSnapshot::default()),
            Err(e) => return Err(QueueError::Io(format!("read {}: {e}", path.display()))),
        };
        let mut snap = QueueSnapshot::default();
        for slice in raw.split(|&b| b == b'\n') {
            let line = slice.strip_suffix(b"\r").unwrap_or(slice);
            if line.iter().all(|b| b.is_ascii_whitespace()) {
                continue;
            }
            snap.total_bytes = snap.total_bytes.saturating_add(line.len() + 1);
            match std::str::from_utf8(line)
                .ok()
                .and_then(|s| serde_json::from_str::<QueuedMsg>(s.trim()).ok())
            {
                Some(item) if matches!(item.state, MsgState::Acknowledged | MsgState::Failed) => {
                    snap.receipts.push(item);
                }
                Some(item) => snap.entries.push(item),
                None => {
                    snap.malformed_count += 1;
                    snap.preserved_bad_lines.push(line.to_vec());
                }
            }
        }
        Ok(snap)
    }

    /// Atomically writes `snap` (temp file + `sync_all` + `rename` + dir `fsync`).
    /// Returns the resulting file's `FileStamp` (`None` when removed).
    pub fn write_snapshot(&self, snap: &QueueSnapshot) -> Result<Option<FileStamp>, QueueError> {
        let parent = self.path.parent().unwrap_or_else(|| Path::new("."));
        if snap.entries.is_empty() && snap.receipts.is_empty() && snap.preserved_bad_lines.is_empty() {
            match fs::remove_file(&self.path) {
                Ok(()) => {
                    fsync_dir(parent);
                    return Ok(None);
                }
                Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
                Err(e) => {
                    return Err(QueueError::Io(format!("remove {}: {e}", self.path.display())))
                }
            }
        }
        let mut r = [0u8; 8];
        OsRng.fill_bytes(&mut r);
        let tmp = parent.join(format!(
            ".acp-queue.{}.{:016x}.tmp",
            std::process::id(),
            u64::from_le_bytes(r)
        ));
        let write_res = (|| -> Result<Option<FileStamp>, QueueError> {
            let mut f = OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(&tmp)
                .map_err(|e| QueueError::Io(format!("create {}: {e}", tmp.display())))?;
            for item in snap.entries.iter().chain(&snap.receipts) {
                let s = serde_json::to_string(item).map_err(|e| QueueError::Json(e.to_string()))?;
                f.write_all(s.as_bytes())
                    .and_then(|_| f.write_all(b"\n"))
                    .map_err(|e| QueueError::Io(format!("write {}: {e}", tmp.display())))?;
            }
            for bad in &snap.preserved_bad_lines {
                f.write_all(bad)
                    .and_then(|_| f.write_all(b"\n"))
                    .map_err(|e| QueueError::Io(format!("write {}: {e}", tmp.display())))?;
            }
            f.sync_all()
                .map_err(|e| QueueError::Io(format!("fsync {}: {e}", tmp.display())))?;
            drop(f);
            fs::rename(&tmp, &self.path).map_err(|e| {
                QueueError::Io(format!("rename {} -> {}: {e}", tmp.display(), self.path.display()))
            })?;
            fsync_dir(parent);
            Ok(file_stamp(&self.path))
        })();
        if write_res.is_err() {
            let _ = fs::remove_file(&tmp);
        }
        write_res
    }
}

fn enqueue_inner(
    store_dir: &Path,
    broker_id: &str,
    mut entry: QueuedMsg,
    enforce_rate: bool,
) -> Result<(QueuedMsg, usize), QueueError> {
    let lock = QueueLock::exclusive(store_dir, broker_id)?;
    let mut snap = lock.read_snapshot()?;
    if let Some(i) = find_duplicate_key_pos(&snap.entries, &entry.idempotency_key) {
        return Ok((snap.entries[i].clone(), i + 1));
    }
    let now = now_ms();
    if let Some(i) = find_duplicate_key_pos(&snap.receipts, &entry.idempotency_key) {
        return Err(QueueError::AlreadyDelivered(snap.receipts[i].id.clone()));
    }
    // Load `.msgs` at most once per offline invocation for dedup, unique ID, and rate check.
    let idx = load_msgs_index(store_dir, broker_id, now / 1000);
    if !entry.idempotency_key.is_empty() {
        if let Some(prev_id) = idx.delivered_keys.get(&entry.idempotency_key) {
            return Err(QueueError::AlreadyDelivered(prev_id.clone()));
        }
    }
    if snap.entries.len() >= MAX_QUEUE_LEN {
        return Err(QueueError::Full);
    }
    let req_id = if entry.id.is_empty() { None } else { Some(entry.id.as_str()) };
    entry.id = resolve_unique_msg_id_with_set(req_id, &snap, &idx.delivered_ids)
        .ok_or_else(|| QueueError::Io("no message IDs available".into()))?;
    if entry.idempotency_key.is_empty() {
        entry.idempotency_key = generate_idempotency_key();
    }
    validate_prompt_line_size(&entry, broker_id)?;
    let serialized = serde_json::to_string(&entry).map_err(|e| QueueError::Json(e.to_string()))?;
    if snap.total_bytes.saturating_add(serialized.len() + 1) > MAX_QUEUE_BYTES {
        return Err(QueueError::FullBytes);
    }
    if enforce_rate {
        let queued_recent = snap
            .entries
            .iter()
            .chain(&snap.receipts)
            .filter(|e| now.saturating_sub(e.ts_ms) < BROKER_MSG_WINDOW_MS)
            .count();
        if queued_recent.saturating_add(idx.recent_delivered_count) >= BROKER_MSG_RATE {
            return Err(QueueError::RateLimit);
        }
    }
    snap.entries.push(entry.clone());
    let pos = snap.entries.len();
    let _ = lock.write_snapshot(&snap)?;
    Ok((entry, pos))
}

/// Appends one message to `<msg_dir>/<broker_id>.acp.queue` under `flock`,
/// deduplicating strictly by `idempotencyKey` and enforcing queue/prompt caps.
pub fn enqueue_msg(
    store_dir: &Path,
    broker_id: &str,
    entry: QueuedMsg,
) -> Result<(QueuedMsg, usize), QueueError> {
    enqueue_inner(store_dir, broker_id, entry, false)
}

/// Offline CLI enqueue: enforces deduplication, queue/prompt caps, and the
/// 20-messages-per-minute per-receiver rate limit.
pub fn enqueue_msg_offline(
    store_dir: &Path,
    broker_id: &str,
    entry: QueuedMsg,
) -> Result<(QueuedMsg, usize), QueueError> {
    enqueue_inner(store_dir, broker_id, entry, true)
}

/// Flips matching `Sending` entries back to `Pending` in one atomic rewrite.
pub fn reset_msgs_to_pending(
    store_dir: &Path,
    broker_id: &str,
    ids: &[String],
) -> Result<Option<Option<FileStamp>>, QueueError> {
    if ids.is_empty() {
        return Ok(None);
    }
    let lock = QueueLock::exclusive(store_dir, broker_id)?;
    let mut snap = lock.read_snapshot()?;
    let mut changed = false;
    for e in &mut snap.entries {
        if e.state == MsgState::Sending && ids.iter().any(|id| id == &e.id) {
            e.state = MsgState::Pending;
            changed = true;
        }
    }
    if changed {
        return Ok(Some(lock.write_snapshot(&snap)?));
    }
    Ok(None)
}

/// Removes the entry matching `msg_id` from `.acp.queue` under `flock`.
pub fn remove_queued_msg(
    store_dir: &Path,
    broker_id: &str,
    msg_id: &str,
) -> Result<Option<Option<FileStamp>>, QueueError> {
    let lock = QueueLock::exclusive(store_dir, broker_id)?;
    let mut snap = lock.read_snapshot()?;
    let before = snap.entries.len();
    snap.entries.retain(|e| e.id != msg_id);
    if snap.entries.len() != before {
        return Ok(Some(lock.write_snapshot(&snap)?));
    }
    Ok(None)
}

/// Marks the entry matching `msg_id` as `state` under `flock`.
pub fn set_queued_msg_state(
    store_dir: &Path,
    broker_id: &str,
    msg_id: &str,
    state: MsgState,
) -> Result<Option<Option<FileStamp>>, QueueError> {
    let lock = QueueLock::exclusive(store_dir, broker_id)?;
    let mut snap = lock.read_snapshot()?;
    if let Some(i) = snap.entries.iter().position(|e| e.id == msg_id) {
        snap.entries[i].state = state;
        return Ok(Some(lock.write_snapshot(&snap)?));
    }
    Ok(None)
}

pub(crate) fn published_messages(store: &Path, id: &str) -> Result<Vec<QueuedMsg>, QueueError> {
    let path = queue_path(store, id).map_err(|e| QueueError::Io(e.to_string()))?;
    let mut snap = QueueLock::read_published(&path)?;
    snap.entries.extend(snap.receipts);
    Ok(snap.entries)
}

/// Reads all currently queued entries for `broker_id` under a shared `flock`.
pub fn read_queued_msgs(store_dir: &Path, broker_id: &str) -> Result<Vec<QueuedMsg>, QueueError> {
    let qpath = queue_path(store_dir, broker_id).map_err(|e| QueueError::Io(e.to_string()))?;
    if !qpath.exists() {
        return Ok(Vec::new());
    }
    let lock = QueueLock::shared(store_dir, broker_id)?;
    Ok(lock.read_snapshot()?.entries)
}

/// Outcome of attempting to withdraw a single queued message by display ID.
#[derive(Debug, Clone, PartialEq)]
pub enum WithdrawOutcome {
    Withdrawn(QueuedMsg),
    AlreadySending(QueuedMsg),
    NotQueued,
}

/// Atomically withdraws one `Pending` message matching `msg_id` from
/// `.acp.queue` under `flock`. A message already marked `Sending` is preserved
/// and returned as `AlreadySending` so callers know delivery has started.
/// Returns the outcome and the remaining queued count.
pub fn withdraw_queued_msg(
    store_dir: &Path,
    broker_id: &str,
    msg_id: &str,
) -> Result<(WithdrawOutcome, usize), QueueError> {
    let lock = QueueLock::exclusive(store_dir, broker_id)?;
    let mut snap = lock.read_snapshot()?;
    let Some(pos) = snap.entries.iter().position(|e| e.id == msg_id) else {
        let remaining = snap.entries.len();
        return Ok((WithdrawOutcome::NotQueued, remaining));
    };
    if snap.entries[pos].state == MsgState::Sending {
        let entry = snap.entries[pos].clone();
        let remaining = snap.entries.len();
        return Ok((WithdrawOutcome::AlreadySending(entry), remaining));
    }
    let removed = snap.entries.remove(pos);
    let remaining = snap.entries.len();
    let _ = lock.write_snapshot(&snap)?;
    Ok((WithdrawOutcome::Withdrawn(removed), remaining))
}

/// Keep the record during purge until queued messages and receipts are saved.
pub fn has_pending_queued_msgs(store_dir: &Path, broker_id: &str) -> Result<bool, QueueError> {
    let qpath = queue_path(store_dir, broker_id).map_err(|e| QueueError::Io(e.to_string()))?;
    if !qpath.exists() {
        return Ok(false);
    }
    let lock = QueueLock::shared(store_dir, broker_id)?;
    let snap = lock.read_snapshot()?;
    Ok(!snap.entries.is_empty() || !snap.receipts.is_empty() || !snap.preserved_bad_lines.is_empty())
}

#[cfg(test)]
mod withdraw_tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn withdraw_removes_pending_preserves_sending_and_reports_missing() {
        let dir = tempdir().unwrap();
        let store = dir.path();
        let broker = "a1b2c3d4e5f6";
        let (m1, _) = enqueue_msg(store, broker, QueuedMsg::new("first".into(), None, None, false, true, None)).unwrap();
        let (m2, _) = enqueue_msg(store, broker, QueuedMsg::new("second".into(), None, None, false, true, None)).unwrap();
        set_queued_msg_state(store, broker, &m1.id, MsgState::Sending).unwrap();

        let (out1, rem1) = withdraw_queued_msg(store, broker, &m1.id).unwrap();
        assert!(matches!(out1, WithdrawOutcome::AlreadySending(ref e) if e.id == m1.id));
        assert_eq!(rem1, 2);

        let (out2, rem2) = withdraw_queued_msg(store, broker, &m2.id).unwrap();
        assert!(matches!(out2, WithdrawOutcome::Withdrawn(ref e) if e.id == m2.id));
        assert_eq!(rem2, 1);

        let (out3, rem3) = withdraw_queued_msg(store, broker, &m2.id).unwrap();
        assert_eq!(out3, WithdrawOutcome::NotQueued);
        assert_eq!(rem3, 1);

        let left = read_queued_msgs(store, broker).unwrap();
        assert_eq!(left.len(), 1);
        assert_eq!(left[0].id, m1.id);
    }
}
