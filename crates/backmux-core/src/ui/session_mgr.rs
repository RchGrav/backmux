//! Session discovery and turn previewing for `backmux interface` (`-c`, `-r`,
//! `/resume`, `/continue`). Naming, sanitization, terminal titles, and atomic
//! sole-client shutdown live in `session_name.rs`.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::Value;

use super::agent_cmd::backmux_output;
use super::format_ui::sanitize_agent_text;
pub use super::session_name::{
    is_valid_record_alias, load_session_name, rename_session, request_shutdown_if_sole,
    sanitize_session_name, sanitize_terminal_title, save_session_name, write_terminal_title,
    SoleShutdown,
};
use crate::acp::event_log::{latest_segment, segment_path, EventDir, EventLog};
use crate::acp::sock::{broker_socket_path, connect_unix_socket};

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

pub fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// Formats `ts_ms` relative to `now` for `/resume` rows.
pub fn format_relative_time(ts_ms: u64, now: u64) -> String {
    if ts_ms == 0 || now <= ts_ms {
        return "just now".to_string();
    }
    let secs = (now - ts_ms) / 1000;
    if secs < 60 {
        "just now".to_string()
    } else if secs < 3600 {
        format!("{}m ago", secs / 60)
    } else if secs < 86_400 {
        format!("{}h ago", secs / 3600)
    } else {
        format!("{}d ago", secs / 86_400)
    }
}

/// Lists all ACP broker sessions (running or ended with an event log) whose
/// working directory matches `cwd`, newest first.
pub fn list_folder_sessions(store: &Path, cwd: &Path) -> Vec<FolderSession> {
    let want_cwd = canonical_or_self(cwd);
    let mut out = list_project_sessions(store, |p| canonical_or_self(p)==want_cwd);
    out.sort_by(|a, b| {
        b.last_ts_ms
            .cmp(&a.last_ts_ms)
            .then_with(|| b.broker_id.cmp(&a.broker_id))
    });
    out
}

/// Finds a session in `cwd` by explicit name, record name, full ID, or unique
/// ID prefix. Scoped strictly to `cwd` and refuses ambiguous name matches.
pub fn find_session_target(store: &Path, cwd: &Path, target: &str) -> Result<FolderSession, String> {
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

pub(crate) fn list_project_sessions(store: &Path, matches: impl Fn(&Path)->bool) -> Vec<FolderSession> {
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

fn parse_broker_session(store: &Path, rec: &Value, matches: &impl Fn(&Path)->bool) -> Option<FolderSession> {
    let argv: Vec<&str> = rec["argv"]
        .as_array()?
        .iter()
        .filter_map(Value::as_str)
        .collect();
    let at = argv.windows(2).position(|w| w == ["acp", "_serve"])? + 2;
    let rest = &argv[at..];
    let opts_end = rest.iter().position(|a| *a == "--").unwrap_or(rest.len());
    let flag_val = |flag: &str| {
        rest[..opts_end]
            .windows(2)
            .find(|w| w[0] == flag)
            .map(|w| w[1].to_string())
    };
    let program = rest
        .iter()
        .position(|a| *a == "--")
        .and_then(|i| rest.get(i + 1))
        .map(|p| p.rsplit('/').next().unwrap_or(p).to_string());
    let id = rec["id"].as_str()?.to_string();
    let cwd = flag_val("--cwd")
        .or_else(|| rec["working"].as_str().map(str::to_string))
        .or_else(|| rec["initial_launch"]["cwd"].as_str().map(str::to_string))
        .or_else(|| rec["observed"]["cwd"].as_str().map(str::to_string))?;
    if !matches(Path::new(&cwd)) {
        return None;
    }
    let sock_live = broker_socket_path(store, &id)
        .ok()
        .is_some_and(|sock| connect_unix_socket(&sock).is_ok());
    let running = sock_live || record_pid_alive(rec);
    let log_base = store.join("logs").join(format!("{id}.acp"));
    let seg = latest_segment(&log_base).ok().flatten();
    if !running && seg.is_none() {
        return None;
    }
    let (mut first_prompt, log_ts) = seg
        .map(|n| read_log_summary(&segment_path(&log_base, n)))
        .unwrap_or((None, 0));
    if first_prompt.is_none() {
        if let Some(latest) = seg {
            for n in 1..latest {
                let (p, _) = read_log_summary(&segment_path(&log_base, n));
                if p.is_some() {
                    first_prompt = p;
                    break;
                }
            }
        }
    }
    let rec_ts = parse_record_ts_ms(&rec["started_at"])
        .or_else(|| parse_record_ts_ms(&rec["created_at"]))
        .unwrap_or(0);
    let last_ts_ms = log_ts.max(rec_ts);
    let harness = flag_val("--agent")
        .or(program)
        .unwrap_or_else(|| "agent".to_string());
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
        host: flag_val("--host"),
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

fn record_pid_alive(rec: &Value) -> bool {
    if rec.get("exit_code").is_some() || rec.get("ended_at").is_some() {
        return false;
    }
    if let Some(st) = rec["state"].as_str() {
        if st != "running" {
            return false;
        }
    }
    let Some(pid) = rec["pid"].as_i64().filter(|&p| p > 1 && p <= i64::from(i32::MAX)) else {
        return false;
    };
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
    if !s.is_ascii() || b.len() < 20 || b[4] != b'-' || b[7] != b'-' || (b[10] != b'T' && b[10] != b' ') {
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

fn read_log_summary(path: &Path) -> (Option<String>, u64) {
    let mut first_prompt: Option<String> = None;
    let mut last_ts: u64 = 0;
    let _ = EventLog::stream_from(path, 0, |rec| {
        last_ts = last_ts.max(rec.ts_ms);
        if first_prompt.is_none() && rec.dir == EventDir::C2a {
            if let Some(text) = extract_prompt_text(&rec.msg) {
                first_prompt = Some(compact_one_line(&text, 72));
            }
        }
        true
    });
    if last_ts == 0 {
        if let Ok(md) = fs::metadata(path) {
            if let Ok(modified) = md.modified() {
                if let Ok(d) = modified.duration_since(UNIX_EPOCH) {
                    last_ts = d.as_millis() as u64;
                }
            }
        }
    }
    (first_prompt, last_ts)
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
    const END_TAG: &str = "</backmux-operator-context>";
    match text.find(END_TAG) {
        Some(idx) => text[idx + END_TAG.len()..].trim_start(),
        None => text,
    }
}

fn compact_one_line(text: &str, max_chars: usize) -> String {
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

/// Loads a compact preview of recent turns from `broker_id`'s latest event log.
pub fn load_session_preview(store: &Path, broker_id: &str, max_lines: usize) -> Vec<String> {
    let log_base = store.join("logs").join(format!("{broker_id}.acp"));
    let Some(seg) = latest_segment(&log_base).ok().flatten() else {
        return vec!["(No recorded turns yet)".to_string()];
    };
    let path = segment_path(&log_base, seg);
    let mut turns: Vec<String> = Vec::new();
    let mut cur_agent = String::new();
    let flush_agent = |buf: &mut String, out: &mut Vec<String>| {
        let trimmed = buf.trim();
        if !trimmed.is_empty() {
            out.push(format!("  {}", compact_one_line(trimmed, 96)));
        }
        buf.clear();
    };
    let _ = EventLog::stream_from(&path, 0, |rec| {
        if rec.dir == EventDir::C2a {
            if let Some(prompt) = extract_prompt_text(&rec.msg) {
                flush_agent(&mut cur_agent, &mut turns);
                turns.push(format!("> {}", compact_one_line(&prompt, 96)));
            }
        } else if rec.dir == EventDir::A2c
            && rec.msg.get("method").and_then(Value::as_str) == Some("session/update")
        {
            let update = &rec.msg["params"]["update"];
            if update.get("sessionUpdate").and_then(Value::as_str) == Some("agent_message_chunk") {
                if let Some(t) = update.pointer("/content/text").and_then(Value::as_str) {
                    cur_agent.push_str(t);
                }
            }
        }
        true
    });
    flush_agent(&mut cur_agent, &mut turns);
    if turns.is_empty() {
        return vec!["(No recorded turns yet)".to_string()];
    }
    let start = turns.len().saturating_sub(max_lines.max(1));
    turns[start..].to_vec()
}

/// Restarts an ended ACP broker record so its event log and agent session resume.
pub fn restart_ended_broker(broker_id: &str, cwd: &Path) -> Result<(), String> {
    backmux_output(&["start", broker_id], cwd).map(|_| ())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_rfc3339_utc_timestamps() {
        assert_eq!(parse_rfc3339_ms("1970-01-01T00:00:00Z"), Some(0));
        assert_eq!(parse_rfc3339_ms("2026-12-11T00:00:00Z"), Some(1_796_947_200_000));
        assert_eq!(parse_rfc3339_ms("not-a-timestamp"), None);
    }
}
