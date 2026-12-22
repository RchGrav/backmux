//! Native Backmux chat peer discovery and conversation log reader.
//!
//! Replaces the redundant A2A layer with direct views over Backmux's native
//! process inventory (`process.list`), linked-machine `.list` files,
//! `<store>/chat/*.log`, and `<store>/links/chat-*.log` (`store/chat_log.c`:
//! `UNIXTIME DIR PEER HEXTEXT`).
use crate::api::{native::Runner, process::ProcessScope, Reply};
use serde_json::{json, Value};
use std::io::Write;
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

fn now_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

fn chat_dir(store: &Path) -> PathBuf {
    store.join("chat")
}

fn ensure_private_dir(dir: &Path) {
    let _ = std::fs::create_dir_all(dir);
    let _ = std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700));
}

fn pid_alive(pid: i32) -> bool {
    if pid <= 1 {
        return false;
    }
    let rc = unsafe { libc::kill(pid, 0) };
    rc == 0 || std::io::Error::last_os_error().raw_os_error() != Some(libc::ESRCH)
}

fn hex_encode(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        out.push(HEX[(b >> 4) as usize] as char);
        out.push(HEX[(b & 0x0f) as usize] as char);
    }
    out
}

fn hex_decode_lossy(raw: &str) -> String {
    if raw.is_empty() || !raw.len().is_multiple_of(2) || !raw.bytes().all(|b| b.is_ascii_hexdigit()) {
        return raw.to_owned();
    }
    let mut out = Vec::with_capacity(raw.len() / 2);
    let bytes = raw.as_bytes();
    for i in (0..bytes.len()).step_by(2) {
        let hi = hex_nibble(bytes[i]).unwrap_or(0);
        let lo = hex_nibble(bytes[i + 1]).unwrap_or(0);
        out.push((hi << 4) | lo);
    }
    String::from_utf8(out).unwrap_or_else(|_| raw.to_owned())
}

fn hex_nibble(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

/// Append one line in `store/chat_log.c` format (`UNIXTIME DIR PEER HEXTEXT`).
pub(super) fn append_chat_log(
    store: &Path,
    owner: &str,
    mine: bool,
    peer: &str,
    text: &str,
) -> std::io::Result<()> {
    let dir = chat_dir(store);
    ensure_private_dir(&dir);
    let stem: String = owner
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-'))
        .take(64)
        .collect();
    let file_name = if stem.is_empty() { "web" } else { &stem };
    let path = dir.join(format!("{file_name}.log"));
    let line = format!(
        "{} {} {} {}\n",
        now_secs(),
        if mine { '>' } else { '<' },
        peer.replace([' ', '\n', '\r'], "_"),
        hex_encode(text.as_bytes())
    );
    let mut f = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
        .open(path)?;
    f.write_all(line.as_bytes())
}

/// Read live linked-machine names from `<store>/links/*.list`.
pub fn linked_machines(store: &Path) -> Vec<String> {
    let Ok(entries) = std::fs::read_dir(store.join("links")) else {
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

/// Read live linked-machine peers from `<store>/links/*.list`.
pub fn linked_peers(store: &Path) -> Vec<Value> {
    let Ok(entries) = std::fs::read_dir(store.join("links")) else {
        return Vec::new();
    };
    let mut peers = Vec::new();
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
        let mut lines = text.lines();
        let keeper: i32 = lines
            .next()
            .and_then(|l| l.strip_prefix("pid "))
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
            // The link protocol publishes tty, run, and ended. Only live kinds
            // may become message targets, even with older or unknown senders.
            let running = matches!(kind, "tty" | "run" | "acp");
            let cmd = parts.next().unwrap_or("");
            let name = if name_raw == "-" { id } else { name_raw };
            let harness = if agent_raw == "-" { "" } else { agent_raw };
            peers.push(json!({
                "id": id,
                "name": name,
                "address": format!("{name}@{machine}"),
                "machine": machine,
                "local": false,
                "harness": (!harness.is_empty()).then_some(harness),
                "kind": kind,
                "cwd": Value::Null,
                "status": if running { "running" } else { "ended" },
                "command": cmd,
                "messaging": running,
            }));
        }
    }
    peers
}

fn read_log_file(path: &Path, owner: &str, machine: Option<&str>, out: &mut Vec<Value>) {
    let Ok(raw) = std::fs::read_to_string(path) else {
        return;
    };
    for (idx, line) in raw.lines().enumerate() {
        let mut parts = line.splitn(4, ' ');
        let (Some(ts_s), Some(dir_flag), Some(peer_raw), Some(payload)) =
            (parts.next(), parts.next(), parts.next(), parts.next())
        else {
            continue;
        };
        let ts_ms = ts_s.parse::<i64>().map(|s| s * 1000).unwrap_or(0);
        let text = hex_decode_lossy(payload);
        let peer = if let Some(m) = machine {
            if peer_raw.contains('@') {
                peer_raw.to_owned()
            } else {
                format!("{peer_raw}@{m}")
            }
        } else {
            peer_raw.to_owned()
        };
        let mine = dir_flag == ">";
        out.push(json!({
            "id": format!("{owner}-{ts_ms}-{idx}"),
            "source": if machine.is_some() { "link_chat_log" } else { "chat_log" },
            "ts_ms": ts_ms,
            "from": if mine { ":user" } else { &peer },
            "to": [if mine { &peer } else { ":user" }],
            "peer": peer,
            "text": text,
        }));
    }
}

fn read_all_chat_logs(store: &Path) -> Vec<Value> {
    let mut out = Vec::new();
    if let Ok(entries) = std::fs::read_dir(chat_dir(store)) {
        for entry in entries.flatten() {
            let path = entry.path();
            let Some(stem) = path
                .file_name()
                .and_then(|s| s.to_str())
                .and_then(|s| s.strip_suffix(".log"))
            else {
                continue;
            };
            read_log_file(&path, stem, None, &mut out);
        }
    }
    if let Ok(entries) = std::fs::read_dir(store.join("links")) {
        for entry in entries.flatten() {
            let path = entry.path();
            let Some(fname) = path.file_name().and_then(|s| s.to_str()) else {
                continue;
            };
            let Some(id) = fname.strip_prefix("chat-").and_then(|s| s.strip_suffix(".log")) else {
                continue;
            };
            read_log_file(&path, id, Some(id), &mut out);
        }
    }
    out
}

impl Runner<'_> {
    pub(in crate::api) fn chat_peers(&self, args: &Value) -> Result<Reply, Reply> {
        let store = &self.config.store_dir;
        if store.as_os_str().is_empty() {
            return Err(Reply::fail("chat_unavailable", "No local Backmux store.", "chat.peers"));
        }
        let host_filter = args["host"].as_str().map(str::to_ascii_lowercase);
        let harness_filter = args["harness"].as_str().map(str::to_ascii_lowercase);
        let query = args["query"].as_str().map(str::to_ascii_lowercase);

        let mut peers = if args["agents_only"].as_bool().unwrap_or(false) {
            #[cfg(feature = "ai")]
            { crate::api::agents::peers::collect_peers(store, self) }
            #[cfg(not(feature = "ai"))]
            { Vec::new() }
        } else {
            let mut peers = Vec::new();
            if let Some(source) = self.local_processes("") {
                if let Ok(rows) = source.list(store, ProcessScope::User, false, None, None) {
                    for p in rows {
                        let name = p
                            .name
                            .as_deref()
                            .filter(|s| !s.is_empty())
                            .unwrap_or(&p.id);
                        let running = matches!(
                            p.state.as_str(),
                            "running" | "starting" | "stopping"
                        );
                        peers.push(json!({
                            "id": p.id,
                            "name": name,
                            "address": name,
                            "machine": "local",
                            "local": true,
                            "harness": p.r#type.as_deref().unwrap_or(""),
                            "kind": p.r#type.as_deref().unwrap_or(""),
                            "cwd": "",
                            "status": if running { "running" } else { "ended" },
                            "messaging": running,
                        }));
                    }
                }
            }
            peers.extend(linked_peers(store));
            peers
        };
        peers.retain(|v| {
            if let Some(h) = &host_filter {
                if v["machine"].as_str().unwrap_or("").to_ascii_lowercase() != *h {
                    return false;
                }
            }
            if let Some(hr) = &harness_filter {
                if v["harness"].as_str().unwrap_or("").to_ascii_lowercase() != *hr {
                    return false;
                }
            }
            if let Some(q) = &query {
                let hit = ["address", "name", "harness", "cwd", "machine"]
                    .iter()
                    .any(|k| v[*k].as_str().unwrap_or("").to_ascii_lowercase().contains(q));
                if !hit {
                    return false;
                }
            }
            true
        });
        let machines = linked_machines(store);
        Ok(Reply::ok(json!({
            "peers": peers,
            "machines": machines,
            "count": peers.len(),
        })))
    }

    pub(in crate::api) fn chat_history(&self, args: &Value) -> Result<Reply, Reply> {
        let store = &self.config.store_dir;
        if store.as_os_str().is_empty() {
            return Err(Reply::fail("chat_unavailable", "No local Backmux store.", "chat.history"));
        }
        let peer_filter = args["peer"].as_str().map(str::to_ascii_lowercase);
        let host_filter = args["host"].as_str().map(str::to_ascii_lowercase);
        let after_ms = args["after_ms"].as_i64().unwrap_or(0);
        let limit = args["limit"].as_u64().unwrap_or(50).clamp(1, 200) as usize;

        let mut items = read_all_chat_logs(store);
        items.retain(|v| {
            if v["ts_ms"].as_i64().unwrap_or(0) < after_ms {
                return false;
            }
            if let Some(p) = &peer_filter {
                let from_m = v["from"].as_str().unwrap_or("").to_ascii_lowercase().contains(p);
                let to_m = v["to"].as_array().is_some_and(|arr| {
                    arr.iter().any(|x| x.as_str().unwrap_or("").to_ascii_lowercase().contains(p))
                });
                if !from_m && !to_m {
                    return false;
                }
            }
            if let Some(m) = &host_filter {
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
    fn reads_linked_peers_and_decodes_hex_chat_log() {
        let tmp = tempfile::tempdir().unwrap();
        let links = tmp.path().join("links");
        std::fs::create_dir_all(&links).unwrap();
        std::fs::write(
            links.join("linuxbox.list"),
            format!("pid {}\nmachine abc\np 112233445566 tty 0 builder codex codex\n", std::process::id()),
        )
        .unwrap();
        let peers = linked_peers(tmp.path());
        assert_eq!(peers.len(), 1);
        assert_eq!(peers[0]["address"], "builder@linuxbox");
        assert_eq!(linked_machines(tmp.path()), vec!["linuxbox"]);

        append_chat_log(tmp.path(), "user", true, "builder@linuxbox", "hello native").unwrap();
        let logs = read_all_chat_logs(tmp.path());
        assert_eq!(logs.len(), 1);
        assert_eq!(logs[0]["text"], "hello native");
        assert_eq!(logs[0]["from"], ":user");
        assert_eq!(logs[0]["to"][0], "builder@linuxbox");
    }
}
