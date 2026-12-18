//! Broker discovery by folder and process record. A broker keeps its own
//! name across sessions. Each log segment contributes only its own prompt.
mod identity;
mod names;
pub(crate) use identity::{broker_record, is_acp_or_interface_record, read_broker_record_json};
pub use identity::{live_brokers, running_brokers, BrokerRecord};
pub use names::{
    is_valid_record_alias, load_session_name, sanitize_session_name, save_session_name,
};

use super::{
    event_log::{latest_segment, segment_path, EventDir, EventLog},
    sock::{broker_event_log_path, broker_socket_path, connect_unix_socket},
};
use crate::agent_text::sanitize_agent_text;
use serde_json::Value;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

/// Metadata for one ACP broker session in a folder (running or ended with log).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FolderSession {
    pub broker_id: String,
    pub record_name: Option<String>,
    pub explicit_name: Option<String>,
    pub harness: String,
    pub host: Option<String>,
    pub cwd: String,
    pub running: bool,
    pub first_prompt: Option<String>,
    pub last_ts_ms: u64,
}

impl FolderSession {
    /// Primary label shown in `/resume`: explicit session name, else first
    /// prompt, else record name, else broker ID. Always sanitized for display.
    pub fn display_title(&self) -> String {
        let raw = if let Some(name) = self.explicit_name.as_deref().filter(|s| !s.is_empty()) {
            name
        } else if let Some(prompt) = self.first_prompt.as_deref().filter(|s| !s.is_empty()) {
            prompt
        } else if let Some(name) = self.record_name.as_deref().filter(|s| !s.is_empty()) {
            name
        } else {
            self.broker_id.as_str()
        };
        sanitize_session_name(raw)
    }

    /// True when `query` matches this session's title, names, harness, or ID.
    pub fn matches_filter(&self, query: &str) -> bool {
        let q = query.trim().to_ascii_lowercase();
        if q.is_empty() {
            return true;
        }
        let hay = [
            self.explicit_name.as_deref().unwrap_or(""),
            self.first_prompt.as_deref().unwrap_or(""),
            self.record_name.as_deref().unwrap_or(""),
            self.harness.as_str(),
            self.broker_id.as_str(),
        ];
        hay.iter().any(|s| s.to_ascii_lowercase().contains(&q))
    }
}

/// Lists all ACP broker sessions (running or ended with an event log) whose
/// working directory matches `cwd`, newest first.
pub fn list_folder_sessions(store: &Path, cwd: &Path) -> Vec<FolderSession> {
    let want_cwd = canonical_or_self(cwd);
    let mut out = list_project_sessions(store, |p| canonical_or_self(p) == want_cwd);
    out.sort_by(|a, b| {
        b.last_ts_ms
            .cmp(&a.last_ts_ms)
            .then_with(|| b.broker_id.cmp(&a.broker_id))
    });
    out
}

/// Finds a session in `cwd` by explicit name, record name, full ID, or unique
/// ID prefix. Scoped strictly to `cwd` and refuses ambiguous name matches.
pub fn find_session_target(
    store: &Path,
    cwd: &Path,
    target: &str,
) -> Result<FolderSession, String> {
    let needle = target.trim();
    if needle.is_empty() {
        return Err("Session name or ID cannot be empty.".to_string());
    }
    let in_folder = list_folder_sessions(store, cwd);
    if let Some(s) = in_folder.iter().find(|s| s.broker_id == needle) {
        return Ok(s.clone());
    }
    let exact: Vec<&FolderSession> = in_folder
        .iter()
        .filter(|s| {
            s.explicit_name.as_deref() == Some(needle) || s.record_name.as_deref() == Some(needle)
        })
        .collect();
    match exact.len() {
        1 => return Ok(exact[0].clone()),
        n if n > 1 => {
            return Err(format!(
                "Session name '{needle}' is ambiguous ({n} matches in this folder). Use /resume or pass a session ID."
            ));
        }
        _ => {}
    }
    let lower = needle.to_ascii_lowercase();
    let ci: Vec<&FolderSession> = in_folder
        .iter()
        .filter(|s| {
            s.explicit_name
                .as_deref()
                .is_some_and(|n| n.to_ascii_lowercase() == lower)
                || s.record_name
                    .as_deref()
                    .is_some_and(|n| n.to_ascii_lowercase() == lower)
        })
        .collect();
    match ci.len() {
        1 => return Ok(ci[0].clone()),
        n if n > 1 => {
            return Err(format!(
                "Session name '{needle}' is ambiguous ({n} matches in this folder). Use /resume or pass a session ID."
            ));
        }
        _ => {}
    }
    let prefixes: Vec<&FolderSession> = in_folder
        .iter()
        .filter(|s| s.broker_id.starts_with(needle))
        .collect();
    match prefixes.len() {
        1 => Ok(prefixes[0].clone()),
        n if n > 1 => Err(format!(
            "Session target '{needle}' is ambiguous ({n} matches in this folder). Use /resume to select one."
        )),
        _ => Err(format!("No session found matching '{needle}' in this folder. Use /resume to list sessions or /agent to start one.")),
    }
}

fn canonical_or_self(p: &Path) -> PathBuf {
    fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf())
}

pub(crate) fn list_project_sessions(
    store: &Path,
    matches: impl Fn(&Path) -> bool,
) -> Vec<FolderSession> {
    list_scoped_sessions(store, |dir, _| matches(dir))
}

pub(crate) fn list_scoped_sessions(
    store: &Path,
    matches: impl Fn(&Path, &Value) -> bool,
) -> Vec<FolderSession> {
    let mut seen = std::collections::HashSet::new();
    let mut out = Vec::new();
    for dir in [store.join("runs"), store.to_path_buf()] {
        let Ok(entries) = fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().and_then(|e| e.to_str()) != Some("json") {
                continue;
            }
            if !entry.file_type().is_ok_and(|t| t.is_file()) {
                continue;
            }
            let Ok(text) = fs::read_to_string(&path) else {
                continue;
            };
            let Ok(rec) = serde_json::from_str::<Value>(&text) else {
                continue;
            };
            let Some(session) = parse_broker_session(store, &rec, &matches) else {
                continue;
            };
            if seen.insert(session.broker_id.clone()) {
                out.push(session);
            }
        }
    }
    out
}

fn parse_broker_session(
    store: &Path,
    rec: &Value,
    matches: &impl Fn(&Path, &Value) -> bool,
) -> Option<FolderSession> {
    let BrokerRecord {
        id,
        harness,
        host,
        cwd,
    } = broker_record(rec)?;
    let cwd = cwd?;
    if !matches(Path::new(&cwd), rec) {
        return None;
    }
    let sock_live = broker_socket_path(store, &id)
        .ok()
        .is_some_and(|sock| connect_unix_socket(&sock).is_ok());
    let running = sock_live || record_pid_alive(rec);
    let log_base = broker_event_log_path(store, &id).ok()?;
    let seg = latest_segment(&log_base).ok().flatten();
    if !running && seg.is_none() {
        return None;
    }
    let (first_prompt, log_ts) = seg
        .map(|n| read_log_summary(&segment_path(&log_base, n)))
        .unwrap_or((None, 0));
    let rec_ts = parse_record_ts_ms(&rec["started_at"])
        .or_else(|| parse_record_ts_ms(&rec["created_at"]))
        .unwrap_or(0);
    let last_ts_ms = log_ts.max(rec_ts);
    let record_name = rec["name"]
        .as_str()
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let explicit_name = load_session_name(store, &id);
    Some(FolderSession {
        broker_id: id,
        record_name,
        explicit_name,
        harness,
        host,
        cwd,
        running,
        first_prompt,
        last_ts_ms,
    })
}

fn parse_record_ts_ms(val: &Value) -> Option<u64> {
    if let Some(n) = val.as_u64() {
        return Some(n.saturating_mul(1000));
    }
    parse_rfc3339_ms(val.as_str()?)
}

fn current_boot_id() -> Option<String> {
    if let Some(p) = std::env::var_os("BACKMUX_BOOT_ID_PATH").filter(|s| !s.is_empty()) {
        return fs::read_to_string(p)
            .ok()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
    }
    #[cfg(target_os = "linux")]
    {
        return fs::read_to_string("/proc/sys/kernel/random/boot_id")
            .ok()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
    }
    #[cfg(not(target_os = "linux"))]
    None
}

#[cfg(target_os = "linux")]
fn linux_pid_matches(pid: i32, rec: &Value) -> bool {
    if let Some(rec_ns) = rec["pid_ns"].as_u64().filter(|&n| n != 0) {
        use std::os::unix::fs::MetadataExt;
        if let Ok(md) = fs::metadata("/proc/self/ns/pid") {
            if md.ino() != 0 && md.ino() != rec_ns {
                return false;
            }
        }
    }
    let Ok(stat) = fs::read_to_string(format!("/proc/{pid}/stat")) else {
        return false;
    };
    let Some(rp) = stat.rfind(')') else {
        return false;
    };
    let Some(rest) = stat.get(rp + 2..) else {
        return false;
    };
    let mut toks = rest.split_whitespace();
    let Some(state) = toks.next() else {
        return false;
    };
    if state == "Z" {
        return false;
    }
    if let Some(rec_ticks) = rec["proc_starttime_ticks"].as_u64().filter(|&t| t != 0) {
        let Some(now_ticks) = toks.nth(18).and_then(|s| s.parse::<u64>().ok()) else {
            return false;
        };
        if now_ticks != rec_ticks {
            return false;
        }
    }
    true
}

/// True when `rec`'s `pid` still matches its recorded `boot_id`, `pid_ns`, and
/// `proc_starttime_ticks` (and is not a zombie) so reused PIDs never read as live.
pub(crate) fn record_pid_matches_identity(rec: &Value) -> bool {
    let Some(pid) = rec["pid"]
        .as_i64()
        .filter(|&p| p > 1 && p <= i64::from(i32::MAX))
    else {
        return false;
    };
    if let Some(rec_boot) = rec["boot_id"].as_str().filter(|s| !s.is_empty()) {
        if let Some(now_boot) = current_boot_id() {
            if rec_boot != now_boot {
                return false;
            }
        }
    }
    #[cfg(target_os = "linux")]
    if !linux_pid_matches(pid as i32, rec) {
        return false;
    }
    true
}

fn record_pid_alive(rec: &Value) -> bool {
    if rec.get("exit_code").is_some()
        || rec.get("ended_at").is_some()
        || rec.get("exit_signal").is_some()
        || rec.get("term_signal").is_some()
    {
        return false;
    }
    if let Some(st) = rec["state"].as_str() {
        if st != "running" {
            return false;
        }
    }
    if !record_pid_matches_identity(rec) {
        return false;
    }
    let pid = rec["pid"].as_i64().unwrap();
    #[cfg(unix)]
    unsafe {
        libc::kill(pid as i32, 0) == 0
            || std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM)
    }
    #[cfg(not(unix))]
    {
        let _ = pid;
        false
    }
}

/// Parses an RFC3339 UTC timestamp (`YYYY-MM-DDTHH:MM:SSZ` or fractional) into epoch ms.
pub fn parse_rfc3339_ms(s: &str) -> Option<u64> {
    let b = s.as_bytes();
    if !s.is_ascii()
        || b.len() < 20
        || b[4] != b'-'
        || b[7] != b'-'
        || (b[10] != b'T' && b[10] != b' ')
    {
        return None;
    }
    let y: i64 = s[0..4].parse().ok()?;
    let m: i64 = s[5..7].parse().ok()?;
    let d: i64 = s[8..10].parse().ok()?;
    let hh: i64 = s[11..13].parse().ok()?;
    let mm: i64 = s[14..16].parse().ok()?;
    let ss: i64 = s[17..19].parse().ok()?;
    if !(1..=12).contains(&m) || !(1..=31).contains(&d) || hh > 23 || mm > 59 || ss > 60 {
        return None;
    }
    // Howard Hinnant's civil-from-days inverse (days since 1970-01-01).
    let yr = if m <= 2 { y - 1 } else { y };
    let era = yr.div_euclid(400);
    let yoe = yr.rem_euclid(400);
    let doy = (153 * (m + if m > 2 { -3 } else { 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    let secs = days.checked_mul(86_400)? + hh * 3600 + mm * 60 + ss;
    u64::try_from(secs).ok().map(|v| v.saturating_mul(1000))
}

pub(crate) fn first_prompt(path: &Path) -> Option<String> {
    let mut first = None;
    let _ = EventLog::stream_from(path, 0, |rec| {
        if rec.dir == EventDir::C2a {
            first = extract_prompt_text(&rec.msg).map(|text| compact_one_line(&text, 72));
        }
        first.is_none()
    });
    first
}

fn read_log_summary(path: &Path) -> (Option<String>, u64) {
    let last_ts = EventLog::latest_time(path)
        .filter(|&ts| ts > 0)
        .or_else(|| {
            path.symlink_metadata()
                .ok()?
                .modified()
                .ok()?
                .duration_since(UNIX_EPOCH)
                .ok()
                .map(|d| d.as_millis() as u64)
        })
        .unwrap_or_default();
    (first_prompt(path), last_ts)
}

pub(crate) fn extract_prompt_text(msg: &Value) -> Option<String> {
    if msg.get("method").and_then(Value::as_str) != Some("session/prompt") {
        return None;
    }
    let blocks = msg.pointer("/params/prompt")?.as_array()?;
    let mut parts = Vec::new();
    for b in blocks {
        if b.get("type").and_then(Value::as_str) == Some("text") {
            if let Some(t) = b.get("text").and_then(Value::as_str) {
                let clean = strip_operator_primer(t).trim();
                if !clean.is_empty() {
                    parts.push(clean.to_string());
                }
            }
        }
    }
    (!parts.is_empty()).then(|| parts.join(" "))
}

fn strip_operator_primer(text: &str) -> &str {
    if crate::acp::operator::is_operator_primer(text) {
        return "";
    }
    const END_TAG: &str = "</backmux-operator-context>";
    match text.find(END_TAG) {
        Some(idx) => text[idx + END_TAG.len()..].trim_start(),
        None => text,
    }
}

pub(crate) fn compact_one_line(text: &str, max_chars: usize) -> String {
    let mut out = String::new();
    let mut prev_space = false;
    for ch in sanitize_agent_text(text).chars() {
        if ch.is_control() || ch.is_whitespace() {
            if !prev_space && !out.is_empty() {
                out.push(' ');
                prev_space = true;
            }
        } else {
            out.push(ch);
            prev_space = false;
        }
        if out.chars().count() >= max_chars {
            out.push('…');
            break;
        }
    }
    out.trim().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_empty_session_uses_its_record_name_without_searching_for_missing_segments() {
        let root = tempfile::tempdir().unwrap();
        let id = "123456abcdef";
        let store = root.path();
        let base = broker_event_log_path(store, id).unwrap();
        fs::create_dir(store.join("logs")).unwrap();
        let cwd = store.join("test");
        let record = serde_json::json!({
            "id":id,"name":"example","argv":["backmux","acp","_serve","--cwd",cwd,"--","demo"]
        });
        fs::write(store.join(format!("{id}.json")), record.to_string()).unwrap();
        let event = serde_json::json!({"dir":"c2a","seq":1,"ts_ms":100,
            "msg":{"method":"session/prompt","params":{"prompt":[{"type":"text","text":"old"}]}}});
        fs::write(segment_path(&base, 1), event.to_string()).unwrap();
        assert_eq!(list_folder_sessions(store, &cwd)[0].display_title(), "old");
        fs::write(segment_path(&base, u32::MAX), b"").unwrap();
        let list = list_folder_sessions(store, &cwd);
        assert_eq!(list[0].display_title(), "example");
        assert!(list[0].first_prompt.is_none());
        assert!(save_session_name(store, "../escape", "bad").is_err());
    }

    #[test]
    fn parses_rfc3339_utc_timestamps() {
        assert_eq!(parse_rfc3339_ms("1970-01-01T00:00:00Z"), Some(0));
        assert_eq!(
            parse_rfc3339_ms("2026-12-11T00:00:00Z"),
            Some(1_796_947_200_000)
        );
        assert_eq!(parse_rfc3339_ms("not-a-timestamp"), None);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn record_pid_alive_checks_boot_id_pid_ns_and_starttime_ticks() {
        use std::os::unix::fs::MetadataExt;
        let pid = std::process::id();
        let stat = fs::read_to_string("/proc/self/stat").unwrap();
        let rest = &stat[stat.rfind(')').unwrap() + 2..];
        let ticks: u64 = rest.split_whitespace().nth(19).unwrap().parse().unwrap();
        let boot = current_boot_id().unwrap();
        let pid_ns = fs::metadata("/proc/self/ns/pid").unwrap().ino();

        let live = serde_json::json!({
            "pid": pid, "state": "running", "boot_id": boot, "pid_ns": pid_ns, "proc_starttime_ticks": ticks
        });
        assert!(record_pid_alive(&live));

        let wrong_boot = serde_json::json!({
            "pid": pid, "state": "running", "boot_id": "00000000-0000-0000-0000-000000000000", "proc_starttime_ticks": ticks
        });
        assert!(!record_pid_alive(&wrong_boot));

        let wrong_ticks = serde_json::json!({
            "pid": pid, "state": "running", "boot_id": boot, "proc_starttime_ticks": ticks + 1
        });
        assert!(!record_pid_alive(&wrong_ticks));

        let wrong_ns = serde_json::json!({
            "pid": pid, "state": "running", "boot_id": boot, "pid_ns": u64::MAX - 1, "proc_starttime_ticks": ticks
        });
        assert!(!record_pid_alive(&wrong_ns));
    }
}
