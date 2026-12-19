//! Append-only masked JSONL event log for durable ACP broker sessions.
//!
//! Each agent session has its own segment, `<store>/logs/<id>.acp.<N>`, with
//! mode `0600`. N starts at 1 and grows by one when the broker has to start a
//! new agent session; sequence numbers continue across segments. Each line is a JSON
//! object: `{"seq":<u64>,"ts_ms":<u64>,"dir":"c2a"|"a2c"|"broker","msg":<Value>}`.
//! All string values and keys in `msg` are masked with `SecretMasker` before
//! hitting disk. On read, a truncated or corrupt final line (from a crash
//! mid-write) is skipped cleanly.

use std::fs::{self, File, OpenOptions};
use std::io::Write;
mod reader;
mod transcript;
pub(crate) use reader::Segment;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::acp::client::AcpError;
use crate::vault::mask::{mask_json_value, SecretMasker};

/// Direction / source of a logged ACP event.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum EventDir {
    #[serde(rename = "c2a")]
    C2a,
    #[serde(rename = "a2c")]
    A2c,
    #[serde(rename = "broker")]
    Broker,
}

/// One line in the append-only ACP event log.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EventRecord {
    pub seq: u64,
    pub ts_ms: u64,
    pub dir: EventDir,
    pub msg: Value,
}

/// Append-only masked event log writer for one segment.
pub struct EventLog {
    path: PathBuf,
    base: PathBuf,
    segment: u32,
    file: File,
    masker: Arc<SecretMasker>,
    last_seq: u64,
    transcript: transcript::Transcript,
}

/// Returns the path of segment `n` of the log at `base`: `<base>.<n>`.
pub fn segment_path(base: &Path, n: u32) -> PathBuf {
    let mut s = base.as_os_str().to_os_string();
    s.push(format!(".{n}"));
    PathBuf::from(s)
}

fn ends_without_newline(path: &Path) -> bool {
    use std::io::{Read, Seek, SeekFrom};
    let Ok(mut f) = open_read(path) else {
        return false;
    };
    let mut last = [0u8; 1];
    f.seek(SeekFrom::End(-1)).is_ok() && f.read_exact(&mut last).is_ok() && last[0] != b'\n'
}

fn visit_segments(base: &Path, mut visit: impl FnMut(u32)) -> Result<(), AcpError> {
    let Some(name) = base.file_name().and_then(|n| n.to_str()) else {
        return Ok(());
    };
    let dir = match base.parent() {
        Some(p) if !p.as_os_str().is_empty() => p,
        _ => Path::new("."),
    };
    let entries = match fs::read_dir(dir) {
        Ok(e) => e,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(e) => {
            return Err(AcpError::Io(format!(
                "failed to list event log directory {}: {e}",
                dir.display()
            )))
        }
    };
    let prefix = format!("{name}.");
    for entry in entries.flatten() {
        let file_name = entry.file_name();
        let Some(n) = file_name
            .to_str()
            .and_then(|f| f.strip_prefix(&prefix))
            .and_then(|rest| rest.parse::<u32>().ok())
            .filter(|&n| n > 0)
        else {
            continue;
        };
        if file_name == std::ffi::OsStr::new(&format!("{prefix}{n}")) {
            visit(n);
        }
    }
    Ok(())
}

/// Return segment numbers in reverse chronological order, including gaps
/// left by removal of individual log files.
pub fn segments(base: &Path) -> Result<Vec<u32>, AcpError> {
    let mut ids = vec![];
    visit_segments(base, |n| ids.push(n))?;
    ids.sort_unstable_by(|a, b| b.cmp(a));
    Ok(ids)
}

pub fn latest_segment(base: &Path) -> Result<Option<u32>, AcpError> {
    let mut best = None;
    visit_segments(base, |n| best = best.max(Some(n)))?;
    Ok(best)
}

fn open_read(path: &Path) -> std::io::Result<File> {
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)?;
    if !file.metadata()?.is_file() {
        return Err(std::io::ErrorKind::InvalidInput.into());
    }
    Ok(file)
}

impl EventRecord {
    pub fn session_marker(&self) -> Option<&str> {
        if self.dir != EventDir::Broker {
            return None;
        }
        let field = match self.msg.get("type")?.as_str()? {
            "session_started" => "sessionId",
            "session_replaced" => "new",
            _ => return None,
        };
        self.msg.get(field)?.as_str().filter(|id| !id.is_empty())
    }
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

impl EventLog {
    /// Opens or creates `<path>` with mode `0600`, recovering the last sequence
    /// number if the log already contains entries.
    pub fn open(path: impl AsRef<Path>, masker: Arc<SecretMasker>) -> Result<Self, AcpError> {
        let path = path.as_ref().to_path_buf();
        Self::open_at(path.clone(), path, 0, masker, 0)
    }

    /// Opens the highest existing segment of the log at `base`, or creates
    /// segment 1.
    pub fn open_latest_segment(
        base: impl AsRef<Path>,
        masker: Arc<SecretMasker>,
    ) -> Result<Self, AcpError> {
        let base = base.as_ref().to_path_buf();
        let n = latest_segment(&base)?.unwrap_or(1);
        Self::open_at(segment_path(&base, n), base, n, masker, 0)
    }

    /// Closes this segment and continues in the next one, for a new agent
    /// session. Sequence numbers continue from this segment's last one.
    pub fn start_next_segment(&mut self) -> Result<(), AcpError> {
        let n = self
            .segment
            .checked_add(1)
            .ok_or_else(|| AcpError::Io("No event log segment numbers remain.".into()))?;
        let next = Self::open_at(
            segment_path(&self.base, n),
            self.base.clone(),
            n,
            Arc::clone(&self.masker),
            self.last_seq,
        )?;
        *self = next;
        Ok(())
    }

    fn open_at(
        path: PathBuf,
        base: PathBuf,
        segment: u32,
        masker: Arc<SecretMasker>,
        seq_floor: u64,
    ) -> Result<Self, AcpError> {
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                fs::create_dir_all(parent).map_err(|e| {
                    AcpError::Io(format!(
                        "failed to create event log directory {}: {e}",
                        parent.display()
                    ))
                })?;
            }
        }

        let mut last_seq = seq_floor;
        Self::stream_from(&path, 0, |r| {
            last_seq = last_seq.max(r.seq);
            true
        })?;
        // A crash mid-write can leave a last line without its newline; end it
        // so the next record starts on a line of its own.
        let unterminated = ends_without_newline(&path);

        let mut opts = OpenOptions::new();
        opts.create(true).append(true);
        opts.mode(0o600)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
        let mut file = opts.open(&path).map_err(|e| {
            AcpError::Io(format!("failed to open event log {}: {e}", path.display()))
        })?;
        if unterminated {
            file.write_all(b"\n").map_err(|e| {
                AcpError::Io(format!("failed to write event log {}: {e}", path.display()))
            })?;
        }

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let perm = fs::Permissions::from_mode(0o600);
            file.set_permissions(perm).map_err(|e| {
                AcpError::Io(format!(
                    "failed to set mode 0600 on event log {}: {e}",
                    path.display()
                ))
            })?;
        }

        Ok(Self {
            path,
            base,
            segment,
            file,
            masker,
            last_seq,
            transcript:Default::default(),
        })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn segment(&self) -> u32 {
        self.segment
    }

    pub fn last_seq(&self) -> u64 {
        self.last_seq
    }

    pub fn mask_str(&self, s: &str) -> String {
        self.masker.mask_str(s)
    }

    /// Masks `msg`, appends a new JSONL record to disk, flushes, and returns
    /// the masked `EventRecord`.
    pub fn append(&mut self, dir: EventDir, mut msg: Value) -> Result<EventRecord, AcpError> {
        if dir == EventDir::A2c {
            super::auth::redact_identity(&mut msg);
            super::system_prompt::remove_echo(&mut msg);
        }
        mask_json_value(&mut msg, &self.masker);
        let seq = self.last_seq.saturating_add(1);
        let record = EventRecord {
            seq,
            ts_ms: now_ms(),
            dir,
            msg,
        };
        let line = serde_json::to_string(&record).map_err(|e| AcpError::Json(e.to_string()))?;
        self.file
            .write_all(line.as_bytes())
            .and_then(|_| self.file.write_all(b"\n"))
            .and_then(|_| self.file.flush())
            .map_err(|e| {
                AcpError::Io(format!(
                    "failed to write event log {}: {e}",
                    self.path.display()
                ))
            })?;
        self.last_seq = seq;
        self.transcript.append(&self.base, &record);
        Ok(record)
    }

    /// Read the time of the last complete event for session lists. Large
    /// events and damaged tails can push that event outside the last block.
    pub(super) fn latest_time(path: &Path) -> Option<u64> {
        use std::os::unix::fs::FileExt;
        let file = open_read(path).ok()?;
        let end = file.metadata().ok()?.len();
        let start = end.saturating_sub(16 * 1024);
        let mut tail = vec![0; (end - start) as usize];
        file.read_exact_at(&mut tail, start).ok()?;
        let mut lines = tail.split(|&b| b == b'\n');
        if start > 0 {
            lines.next();
        }
        if let Some(rec) = lines.rev().find_map(|line| {
            serde_json::from_slice::<EventRecord>(line)
                .ok()
                .filter(|r| r.seq > 0)
        }) {
            return Some(rec.ts_ms);
        }
        let mut time = None;
        if start > 0 {
            Self::stream_from(path, 0, |rec| {
                time = Some(rec.ts_ms);
                true
            })
            .ok()?;
        }
        time
    }

    /// Streams all valid records with `seq > after_seq` directly from disk via
    /// `BufReader`, stopping early if `on_record` returns `false`. Skips a
    /// truncated or corrupt final line from a crash mid-write.
    pub fn stream_from<F>(
        path: impl AsRef<Path>,
        after_seq: u64,
        on_record: F,
    ) -> Result<(), AcpError>
    where
        F: FnMut(EventRecord) -> bool,
    {
        match Segment::open(path.as_ref())? {
            Some(mut segment) => segment.stream(after_seq, on_record),
            None => Ok(()),
        }
    }

    /// Reads all valid records with `seq > after_seq` into a `Vec`.
    /// Skips a truncated or corrupt final line (from a crash mid-write).
    pub fn read_from(path: impl AsRef<Path>, after_seq: u64) -> Result<Vec<EventRecord>, AcpError> {
        let mut records = Vec::new();
        Self::stream_from(path, after_seq, |rec| {
            records.push(rec);
            true
        })?;
        Ok(records)
    }

    /// Returns the most recent agent session ID recorded in the segment at
    /// `path` (`session_started` or `session_replaced`).
    pub fn last_session_info(path: impl AsRef<Path>) -> Result<Option<String>, AcpError> {
        let mut last_sid: Option<String> = None;
        Self::stream_from(path, 0, |rec| {
            if let Some(sid) = rec.session_marker() {
                last_sid = Some(sid.to_owned());
            }
            true
        })?;
        Ok(last_sid)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rand::rngs::OsRng;
    use rand::RngCore;
    use serde_json::json;

    fn temp_log_path(tag: &str) -> PathBuf {
        let mut r = [0u8; 8];
        OsRng.fill_bytes(&mut r);
        std::env::temp_dir()
            .join(format!(
                "backmux-evlog-{tag}-{}-{:016x}",
                std::process::id(),
                u64::from_le_bytes(r)
            ))
            .join("logs")
            .join("test.acp")
    }

    #[test]
    fn session_time_handles_partial_lines_and_large_events() {
        let path = temp_log_path("recent");
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        let event = |n: u64, bytes| {
            json!({
                "seq":n,"ts_ms":n * 10,"dir":"broker","msg":"a".repeat(bytes)
            })
        };
        for bytes in [1, 80_000] {
            let content = format!("{}\n{}\n{{", event(1, 20_000), event(2, bytes));
            fs::write(&path, content).unwrap();
            assert_eq!(EventLog::latest_time(&path), Some(20));
        }
        let _ = fs::remove_dir_all(path.parent().unwrap().parent().unwrap());
    }

    #[test]
    fn account_notifications_omit_personal_fields_from_history() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("events.jsonl");
        let masker = Arc::new(SecretMasker::from_pairs([("token", "private-credential")]).unwrap());
        let mut log = EventLog::open(&path, masker).unwrap();
        let identity = json!({"email":"private-address","organization":"private-org","name":"private-name"});
        for (method, params) in [
            ("auth/status_update", json!({"state":"authenticated","accounts":[
                {"label":"Plan","active":true,"email":"private-address","name":"private-name",
                "organization":"private-org","_meta":identity,"description":"private-credential"}]})),
            ("_auth/status_update", json!({"authStatus":{"kind":"account","label":"Plan","account":identity}})),
        ] {
            let event = log.append(EventDir::A2c,json!({"method":method,"params":params})).unwrap();
            assert!(event.msg.to_string().contains("Plan"));
        }
        assert!(!fs::read_to_string(path).unwrap().contains("private-"));
    }

    #[test]
    fn event_log_mode_0600_masking_and_crash_recovery() {
        let path = temp_log_path("basic");
        let masker =
            Arc::new(SecretMasker::from_pairs([("API_TOKEN", "sk-secret-value-12345")]).unwrap());

        let mut log = EventLog::open(&path, Arc::clone(&masker)).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(&path).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600, "event log must be mode 0600");
        }

        let r1 = log
            .append(
                EventDir::A2c,
                json!({"method": "session/update", "params": {"text": "key=sk-secret-value-12345"}}),
            )
            .unwrap();
        assert_eq!(r1.seq, 1);
        assert_eq!(r1.msg["params"]["text"], "key=[secret:API_TOKEN]");

        let r2 = log
            .append(EventDir::Broker, json!({"type": "controller_changed"}))
            .unwrap();
        assert_eq!(r2.seq, 2);
        drop(log);

        // Verify raw file contains no plaintext secret.
        let raw = fs::read_to_string(&path).unwrap();
        assert!(!raw.contains("sk-secret-value-12345"));
        assert!(raw.contains("[secret:API_TOKEN]"));

        // Simulate crash mid-write: append a truncated JSON line.
        let mut f = OpenOptions::new().append(true).open(&path).unwrap();
        f.write_all(b"{\"seq\":3,\"ts_ms\":123,\"dir\":\"a2c\",\"msg\":{\"trun")
            .unwrap();
        f.write_all(&[0xe2, 0x82]).unwrap();
        drop(f);

        // Reading skips the truncated final line.
        let all = EventLog::read_from(&path, 0).unwrap();
        assert_eq!(all.len(), 2);
        assert_eq!(all[0].seq, 1);
        assert_eq!(all[1].seq, 2);

        let tail = EventLog::read_from(&path, 1).unwrap();
        assert_eq!(tail.len(), 1);
        assert_eq!(tail[0].seq, 2);

        // Reopening continues sequence from 3 (ignoring truncated tail).
        let mut log2 = EventLog::open(&path, masker).unwrap();
        assert_eq!(log2.last_seq(), 2);
        let r3 = log2.append(EventDir::C2a, json!({"id": 1})).unwrap();
        assert_eq!(r3.seq, 3);
        assert_eq!(EventLog::read_from(&path, 2).unwrap(), vec![r3]);

        let _ = fs::remove_dir_all(path.parent().unwrap().parent().unwrap());
    }
}
