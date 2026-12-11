//! Session discovery, naming, previewing, terminal titles, and broker
//! ownership helpers for `backmux interface` (`-c`, `-r`, `/resume`,
//! `/rename`, and `/exit`).

use std::fs::{self, OpenOptions};
use std::io::{self, BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde_json::{json, Value};

use super::agent_cmd::backmux_output;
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
    /// prompt, else record name, else broker ID.
    pub fn display_title(&self) -> String {
        if let Some(name) = self.explicit_name.as_deref().filter(|s| !s.is_empty()) {
            return name.to_string();
        }
        if let Some(prompt) = self.first_prompt.as_deref().filter(|s| !s.is_empty()) {
            return prompt.to_string();
        }
        if let Some(name) = self.record_name.as_deref().filter(|s| !s.is_empty()) {
            return name.to_string();
        }
        self.broker_id.clone()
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
    let mut out = scan_store_sessions(store, Some(&want_cwd));
    out.sort_by(|a, b| {
        b.last_ts_ms
            .cmp(&a.last_ts_ms)
            .then_with(|| b.broker_id.cmp(&a.broker_id))
    });
    out
}

/// Finds a session by explicit name, record name, full ID, or unique ID prefix.
/// Checks sessions in `cwd` first, then falls back to any session in `store`.
pub fn find_session_target(store: &Path, cwd: &Path, target: &str) -> Result<FolderSession, String> {
    let needle = target.trim();
    if needle.is_empty() {
        return Err("Session name or ID cannot be empty.".to_string());
    }
    let in_folder = list_folder_sessions(store, cwd);
    if let Some(found) = match_session_list(&in_folder, needle)? {
        return Ok(found);
    }
    let all = scan_store_sessions(store, None);
    if let Some(found) = match_session_list(&all, needle)? {
        return Ok(found);
    }
    Err(format!("No session found matching '{needle}'."))
}

fn match_session_list(list: &[FolderSession], needle: &str) -> Result<Option<FolderSession>, String> {
    if let Some(s) = list.iter().find(|s| {
        s.broker_id == needle
            || s.explicit_name.as_deref() == Some(needle)
            || s.record_name.as_deref() == Some(needle)
    }) {
        return Ok(Some(s.clone()));
    }
    let lower = needle.to_ascii_lowercase();
    let ci_exact: Vec<&FolderSession> = list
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
    if ci_exact.len() == 1 {
        return Ok(Some(ci_exact[0].clone()));
    }
    let prefixes: Vec<&FolderSession> = list
        .iter()
        .filter(|s| s.broker_id.starts_with(needle))
        .collect();
    match prefixes.len() {
        1 => Ok(Some(prefixes[0].clone())),
        n if n > 1 => Err(format!("Session target '{needle}' is ambiguous ({n} matches).")),
        _ => Ok(None),
    }
}

fn canonical_or_self(p: &Path) -> PathBuf {
    fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf())
}

fn scan_store_sessions(store: &Path, want_cwd: Option<&Path>) -> Vec<FolderSession> {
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
            let Some(session) = parse_broker_session(store, &rec, want_cwd) else {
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
    want_cwd: Option<&Path>,
) -> Option<FolderSession> {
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
    if let Some(want) = want_cwd {
        if canonical_or_self(Path::new(&cwd)) != want {
            return None;
        }
    }
    let running = broker_socket_path(store, &id)
        .ok()
        .is_some_and(|sock| connect_unix_socket(&sock).is_ok());
    let log_base = store.join("logs").join(format!("{id}.acp"));
    let seg = latest_segment(&log_base).ok().flatten();
    if !running && seg.is_none() {
        return None;
    }
    let (first_prompt, log_ts) = seg
        .map(|n| read_log_summary(&segment_path(&log_base, n)))
        .unwrap_or((None, 0));
    let rec_ts = rec["started_at"]
        .as_u64()
        .or_else(|| rec["created_at"].as_u64())
        .unwrap_or(0)
        .saturating_mul(1000);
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

fn extract_prompt_text(msg: &Value) -> Option<String> {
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
    if parts.is_empty() {
        None
    } else {
        Some(parts.join(" "))
    }
}

fn strip_operator_primer(text: &str) -> &str {
    const END_TAG: &str = "</backmux-operator-context>";
    if let Some(idx) = text.find(END_TAG) {
        text[idx + END_TAG.len()..].trim_start()
    } else {
        text
    }
}

fn compact_one_line(text: &str, max_chars: usize) -> String {
    let mut out = String::new();
    let mut prev_space = false;
    for ch in text.chars() {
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

fn name_file_path(store: &Path, broker_id: &str) -> PathBuf {
    store.join("logs").join(format!("{broker_id}.acp.name"))
}

/// Persists an explicit session name for `broker_id` (mode `0600`).
pub fn save_session_name(store: &Path, broker_id: &str, name: &str) -> io::Result<()> {
    let path = name_file_path(store, broker_id);
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let mut opts = OpenOptions::new();
    opts.create(true).write(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let mut f = opts.open(&path)?;
    f.write_all(name.trim().as_bytes())?;
    f.write_all(b"\n")?;
    Ok(())
}

/// Reads an explicit session name for `broker_id`, if one was set.
pub fn load_session_name(store: &Path, broker_id: &str) -> Option<String> {
    let text = fs::read_to_string(name_file_path(store, broker_id)).ok()?;
    let trimmed = text.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_string())
}

/// Queries the broker's `_backmux/clients` RPC for its registered client count.
pub fn query_broker_client_count(store: &Path, broker_id: &str) -> Option<usize> {
    let sock = broker_socket_path(store, broker_id).ok()?;
    let mut stream = connect_unix_socket(&sock).ok()?;
    let _ = stream.set_read_timeout(Some(Duration::from_secs(1)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(1)));
    let req = json!({"jsonrpc": "2.0", "id": 1, "method": "_backmux/clients", "params": {}});
    stream.write_all(req.to_string().as_bytes()).ok()?;
    stream.write_all(b"\n").ok()?;
    stream.flush().ok()?;
    let mut reader = BufReader::new(stream);
    let mut line = String::new();
    reader.read_line(&mut line).ok()?;
    let val: Value = serde_json::from_str(line.trim()).ok()?;
    val.pointer("/result/clients")
        .and_then(Value::as_u64)
        .map(|n| n as usize)
}

/// Restarts an ended ACP broker record so its event log and agent session resume.
pub fn restart_ended_broker(broker_id: &str, cwd: &Path) -> Result<(), String> {
    backmux_output(&["start", broker_id], cwd).map(|_| ())
}

/// Renames a broker session: updates the Backmux record when valid and saves
/// the explicit session name for `/resume` and terminal title display.
pub fn rename_session(
    store: &Path,
    broker_id: &str,
    new_name: &str,
    cwd: &Path,
) -> Result<(), String> {
    let trimmed = new_name.trim();
    if trimmed.is_empty() {
        return Err("Session name cannot be empty.".to_string());
    }
    if is_valid_record_name(trimmed) {
        backmux_output(&["rename", broker_id, trimmed], cwd)?;
    }
    save_session_name(store, broker_id, trimmed)
        .map_err(|e| format!("cannot save session name: {e}"))
}

fn is_valid_record_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 64
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_' || b == b'.')
}

/// Strips control characters and OSC/CSI escape bytes from a terminal title.
pub fn sanitize_terminal_title(title: &str) -> String {
    title
        .chars()
        .filter(|c| !c.is_control() && *c != '\x1b' && *c != '\x07' && *c != '\u{9c}')
        .take(120)
        .collect::<String>()
        .trim()
        .to_string()
}

/// Writes an OSC 0 terminal title safely when stdout is a terminal.
pub fn write_terminal_title(title: &str) {
    let clean = sanitize_terminal_title(title);
    if clean.is_empty() {
        return;
    }
    let mut out = io::stdout();
    let _ = write!(out, "\x1b]0;{clean}\x07");
    let _ = out.flush();
}
