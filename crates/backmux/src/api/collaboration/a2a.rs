//! Structured Agent-to-Agent (A2A) discovery, messaging, and unified history.
//!
//! Builds on Backmux's existing process inventory, linked-machine `.list`
//! files, event-driven delivery (`message.send`), and `<store>/chat/` logs so
//! local and remote `@<machine>` agents plus the browser **Chat & Agents** UI
//! share one structured thread/task bus without raw PTY collision (`BM-43`).
use crate::api::{
    native::Runner,
    process::ProcessScope,
    Reply,
};
use serde_json::{json, Value};
use std::io::Write;
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

static MSG_SEQ: AtomicU64 = AtomicU64::new(0);

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

fn chat_dir(store: &Path) -> PathBuf {
    store.join("chat")
}

fn a2a_log_path(store: &Path) -> PathBuf {
    chat_dir(store).join("a2a.jsonl")
}

fn pid_alive(pid: i32) -> bool {
    if pid <= 1 {
        return false;
    }
    // SAFETY: signal 0 checks process existence without delivering a signal.
    let rc = unsafe { libc::kill(pid, 0) };
    rc == 0 || std::io::Error::last_os_error().raw_os_error() != Some(libc::ESRCH)
}

/// Read live linked-machine names and agent rows from `<store>/links/*.list`.
pub fn linked_agents(store: &Path) -> Vec<Value> {
    let dir = store.join("links");
    let Ok(entries) = std::fs::read_dir(&dir) else {
        return Vec::new();
    };
    let mut cards = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        let Some(fname) = path.file_name().and_then(|s| s.to_str()) else {
            continue;
        };
        let Some(machine) = fname.strip_suffix(".list") else {
            continue;
        };
        let Ok(text) = std::fs::read_to_string(&path) else {
            continue;
        };
        let mut lines = text.lines();
        let Some(first) = lines.next() else {
            continue;
        };
        let keeper: i32 = first
            .strip_prefix("pid ")
            .and_then(|s| s.trim().parse().ok())
            .unwrap_or(0);
        if !pid_alive(keeper) {
            continue;
        }
        for line in lines {
            let Some(rest) = line.strip_prefix("p ") else {
                continue;
            };
            let mut parts = rest.splitn(6, ' ');
            let (Some(id), Some(kind), Some(_saved), Some(name_raw), Some(agent_raw)) = (
                parts.next(),
                parts.next(),
                parts.next(),
                parts.next(),
                parts.next(),
            ) else {
                continue;
            };
            let cmd = parts.next().unwrap_or("");
            let name = if name_raw == "-" { id } else { name_raw };
            let harness = if agent_raw == "-" { "" } else { agent_raw };
            let is_agent = kind == "acp" || !harness.is_empty();
            let status = if kind == "end" { "ended" } else { "running" };
            cards.push(json!({
                "id": id,
                "name": name,
                "address": format!("{name}@{machine}"),
                "machine": machine,
                "local": false,
                "harness": (!harness.is_empty()).then_some(harness),
                "kind": kind,
                "cwd": Value::Null,
                "status": status,
                "command": cmd,
                "capabilities": {
                    "mcp": is_agent,
                    "a2a": true,
                    "messaging": kind != "end",
                },
            }));
        }
    }
    cards
}

/// Discover live linked-machine aliases (unique machine names with live keeper PID).
pub fn linked_machines(store: &Path) -> Vec<String> {
    let dir = store.join("links");
    let Ok(entries) = std::fs::read_dir(&dir) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        let Some(machine) = path
            .file_name()
            .and_then(|s| s.to_str())
            .and_then(|s| s.strip_suffix(".list"))
        else {
            continue;
        };
        let Ok(text) = std::fs::read_to_string(&path) else {
            continue;
        };
        let keeper: i32 = text
            .lines()
            .next()
            .and_then(|l| l.strip_prefix("pid "))
            .and_then(|s| s.trim().parse().ok())
            .unwrap_or(0);
        if pid_alive(keeper) {
            out.push(machine.to_string());
        }
    }
    out.sort();
    out.dedup();
    out
}

fn append_a2a_entry(store: &Path, entry: &Value) -> Result<(), String> {
    let dir = chat_dir(store);
    std::fs::create_dir_all(&dir)
        .map_err(|e| format!("Cannot create chat dir {}: {e}", dir.display()))?;
    let _ = std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700));
    let path = a2a_log_path(store);
    let mut f = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .mode(0o600)
        .open(&path)
        .map_err(|e| format!("Cannot open {}: {e}", path.display()))?;
    let mut line = serde_json::to_vec(entry).map_err(|e| format!("JSON encode error: {e}"))?;
    line.push(b'\n');
    f.write_all(&line)
        .map_err(|e| format!("Cannot append A2A entry: {e}"))?;
    let _ = f.flush();
    Ok(())
}

fn read_chat_logs(store: &Path) -> Vec<Value> {
    let dir = chat_dir(store);
    let Ok(entries) = std::fs::read_dir(&dir) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        let Some(fname) = path.file_name().and_then(|s| s.to_str()) else {
            continue;
        };
        let Some(peer) = fname.strip_suffix(".log") else {
            continue;
        };
        let Ok(raw) = std::fs::read_to_string(&path) else {
            continue;
        };
        for line in raw.lines() {
            // chat_log.c format: "<ts> <dir> <peer> <text>"
            let mut parts = line.splitn(4, ' ');
            let (Some(ts_s), Some(dir_flag), Some(from), Some(text)) =
                (parts.next(), parts.next(), parts.next(), parts.next())
            else {
                continue;
            };
            let ts_ms = ts_s.parse::<i64>().map(|s| s * 1000).unwrap_or(0);
            let mine = dir_flag == ">";
            out.push(json!({
                "id": format!("log-{peer}-{ts_ms}-{}", text.len()),
                "source": "chat_log",
                "ts_ms": ts_ms,
                "from": if mine { ":user" } else { from },
                "to": [if mine { peer } else { ":user" }],
                "intent": "message",
                "text": text,
                "thread_id": Value::Null,
                "task_id": Value::Null,
            }));
        }
    }
    out
}

impl Runner<'_> {
    pub(in crate::api) fn a2a(&self, name: &str, args: &Value) -> Result<Reply, Reply> {
        let store = &self.config.store_dir;
        if store.as_os_str().is_empty() {
            return Err(Reply::fail("a2a_unavailable", "No local Backmux store.", name));
        }
        match name {
            "a2a.agents" => self.a2a_agents(store, args),
            "a2a.send" => self.a2a_send(store, args),
            "a2a.history" => self.a2a_history(store, args),
            _ => Err(Reply::fail("unknown_action", "Unknown A2A action.", name)),
        }
    }

    fn a2a_agents(&self, store: &Path, args: &Value) -> Result<Reply, Reply> {
        let machine_filter = args["host"].as_str().map(str::to_ascii_lowercase);
        let harness_filter = args["harness"].as_str().map(str::to_ascii_lowercase);
        let query = args["query"].as_str().map(str::to_ascii_lowercase);

        let mut cards = Vec::new();
        if let Some(source) = self.local_processes("") {
            if let Ok(local) = source.list(store, ProcessScope::User, false, None, None) {
                for row in local {
                    if row.state != "running" {
                        continue;
                    }
                    let name = row.name.clone().unwrap_or_else(|| row.id.clone());
                    let mcp_marker = store.join("mcp").join(format!("{}.pid", row.id)).exists();
                    let is_acp = row.command.as_deref().is_some_and(|c| c.contains("acp _serve"));
                    let harness = row.argv.as_ref().and_then(|a| {
                        a.first().and_then(|bin| {
                            let base = Path::new(bin).file_name()?.to_str()?;
                            matches!(base, "claude" | "codex" | "gemini" | "agy" | "opencode" | "cline")
                                .then(|| base.to_string())
                        })
                    });
                    cards.push(json!({
                        "id": row.id,
                        "name": name,
                        "address": name,
                        "machine": "local",
                        "local": true,
                        "harness": harness,
                        "kind": if is_acp { "acp" } else { "pty" },
                        "cwd": Value::Null,
                        "status": "running",
                        "command": row.command.unwrap_or_default(),
                        "capabilities": {
                            "mcp": mcp_marker || is_acp,
                            "a2a": true,
                            "messaging": true,
                        },
                    }));
                }
            }
        }
        cards.extend(linked_agents(store));

        cards.retain(|c| {
            if let Some(m) = &machine_filter {
                if c["machine"].as_str().unwrap_or("").to_ascii_lowercase() != *m {
                    return false;
                }
            }
            if let Some(h) = &harness_filter {
                if c["harness"].as_str().unwrap_or("").to_ascii_lowercase() != *h {
                    return false;
                }
            }
            if let Some(q) = &query {
                let hay = format!(
                    "{} {} {} {}",
                    c["name"].as_str().unwrap_or(""),
                    c["address"].as_str().unwrap_or(""),
                    c["machine"].as_str().unwrap_or(""),
                    c["command"].as_str().unwrap_or("")
                )
                .to_ascii_lowercase();
                if !hay.contains(q) {
                    return false;
                }
            }
            true
        });

        let machines = linked_machines(store);
        Ok(Reply::ok(json!({
            "agents": cards,
            "machines": machines,
            "count": cards.len(),
        })))
    }

    fn a2a_send(&self, store: &Path, args: &Value) -> Result<Reply, Reply> {
        let text = args["text"]
            .as_str()
            .filter(|s| !s.trim().is_empty())
            .ok_or_else(|| Reply::fail("invalid_argument", "Provide nonblank text.", "a2a.send"))?;
        let mut to = Vec::new();
        if let Some(t) = args["target"].as_str().filter(|s| !s.trim().is_empty()) {
            to.push(t.trim().to_string());
        } else if let Some(arr) = args["targets"].as_array() {
            for item in arr {
                if let Some(s) = item.as_str().filter(|s| !s.trim().is_empty()) {
                    to.push(s.trim().to_string());
                }
            }
        }
        if to.is_empty() {
            return Err(Reply::fail(
                "invalid_argument",
                "Provide target or targets.",
                "a2a.send",
            ));
        }

        let thread_id = args["thread_id"].as_str().filter(|s| !s.is_empty());
        let task_id = args["task_id"].as_str().filter(|s| !s.is_empty());
        let intent = args["intent"].as_str().unwrap_or("message");
        let sender = if !matches!(self.config.session_id.as_str(), "" | "default") {
            self.config.session_id.as_str()
        } else if self.config.caller.operator {
            ":user"
        } else {
            "outside"
        };

        let mut msg_args = json!({ "text": text });
        if to.len() == 1 {
            msg_args["target"] = json!(to[0]);
        } else {
            msg_args["targets"] = json!(to);
        }
        if let Some(tid) = thread_id {
            msg_args["channel"] = json!(tid.chars().take(64).collect::<String>());
        }

        let delivery = match self.collaborate("message.send", &msg_args) {
            Ok(reply) => reply.body["data"].clone(),
            Err(err) => {
                // Allow browser/user notes to `:user` even if no terminal chat inbox is attached.
                if to.len() == 1 && to[0] == ":user" {
                    json!({ "delivery": { "status": "recorded", "reason": err.body["error"]["message"] } })
                } else {
                    return Err(err);
                }
            }
        };

        let ts_ms = now_ms();
        let id = format!(
            "a2a-{ts_ms}-{}-{}",
            std::process::id(),
            MSG_SEQ.fetch_add(1, Ordering::Relaxed)
        );
        let entry = json!({
            "id": id,
            "source": "a2a",
            "ts_ms": ts_ms,
            "from": sender,
            "to": to,
            "intent": intent,
            "text": text,
            "thread_id": thread_id,
            "task_id": task_id,
            "metadata": args.get("metadata").cloned().unwrap_or(Value::Null),
            "delivery": delivery,
        });
        append_a2a_entry(store, &entry)
            .map_err(|e| Reply::fail("a2a_storage", &e, "a2a.send"))?;

        Ok(Reply::ok(json!({
            "id": id,
            "entry": entry,
            "delivery": delivery,
        })))
    }

    fn a2a_history(&self, store: &Path, args: &Value) -> Result<Reply, Reply> {
        let agent = args["agent"].as_str().map(str::to_ascii_lowercase);
        let machine = args["host"].as_str().map(str::to_ascii_lowercase);
        let thread = args["thread_id"].as_str();
        let task = args["task_id"].as_str();
        let after_ms = args["after_ms"].as_i64().unwrap_or(0);
        let limit = args["limit"].as_u64().unwrap_or(50).clamp(1, 200) as usize;

        let mut items = Vec::new();
        if let Ok(raw) = std::fs::read_to_string(a2a_log_path(store)) {
            for line in raw.lines() {
                if let Ok(v) = serde_json::from_str::<Value>(line) {
                    items.push(v);
                }
            }
        }
        items.extend(read_chat_logs(store));

        items.retain(|v| {
            if v["ts_ms"].as_i64().unwrap_or(0) < after_ms {
                return false;
            }
            if let Some(t) = thread {
                if v["thread_id"].as_str() != Some(t) {
                    return false;
                }
            }
            if let Some(tk) = task {
                if v["task_id"].as_str() != Some(tk) {
                    return false;
                }
            }
            if let Some(a) = &agent {
                let from_match = v["from"].as_str().unwrap_or("").to_ascii_lowercase().contains(a);
                let to_match = v["to"].as_array().is_some_and(|arr| {
                    arr.iter().any(|x| x.as_str().unwrap_or("").to_ascii_lowercase().contains(a))
                });
                if !from_match && !to_match {
                    return false;
                }
            }
            if let Some(m) = &machine {
                let suffix = format!("@{m}");
                let hit = v["from"].as_str().unwrap_or("").to_ascii_lowercase().ends_with(&suffix)
                    || v["to"].as_array().is_some_and(|arr| {
                        arr.iter().any(|x| x.as_str().unwrap_or("").to_ascii_lowercase().ends_with(&suffix))
                    });
                if !hit {
                    return false;
                }
            }
            true
        });

        items.sort_by_key(|v| v["ts_ms"].as_i64().unwrap_or(0));
        if items.len() > limit {
            items = items.split_off(items.len() - limit);
        }
        Ok(Reply::ok(json!({
            "messages": items,
            "count": items.len(),
        })))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn discovers_linked_agent_cards_and_persists_a2a_history() {
        let tmp = tempfile::tempdir().unwrap();
        let links = tmp.path().join("links");
        std::fs::create_dir_all(&links).unwrap();
        let pid = std::process::id();
        std::fs::write(
            links.join("linuxbox.list"),
            format!(
                "pid {pid}\nmachine abc123\np 0123456789ab acp 0 rustic_hatch codex codex acp\np deadbeef0001 end 0 old - sh\n"
            ),
        )
        .unwrap();
        let cards = linked_agents(tmp.path());
        assert_eq!(cards.len(), 2);
        assert_eq!(cards[0]["address"], "rustic_hatch@linuxbox");
        assert_eq!(cards[0]["harness"], "codex");
        assert_eq!(cards[0]["capabilities"]["mcp"], true);
        assert_eq!(cards[1]["status"], "ended");
        assert_eq!(linked_machines(tmp.path()), vec!["linuxbox".to_string()]);

        let entry = json!({
            "id": "a2a-1",
            "source": "a2a",
            "ts_ms": 1700000000000i64,
            "from": "strict_scout",
            "to": ["rustic_hatch@linuxbox"],
            "intent": "handoff",
            "text": "Wave 5A check",
            "thread_id": "wave5a",
            "task_id": "BM-29",
        });
        append_a2a_entry(tmp.path(), &entry).unwrap();
        let mode = std::fs::metadata(a2a_log_path(tmp.path()))
            .unwrap()
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(mode, 0o600);
        let raw = std::fs::read_to_string(a2a_log_path(tmp.path())).unwrap();
        assert!(raw.contains("rustic_hatch@linuxbox"));
        assert!(raw.contains("Wave 5A check"));
    }
}
