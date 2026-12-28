//! One snapshot per chat history or inbox batch. Keep addresses scoped to
//! the machine that advertised the process, even when IDs collide.
use serde_json::{json, Value};
use std::{collections::HashMap, path::Path};

#[derive(Default)]
pub struct ChatAddresses {
    entries: HashMap<String, (String, String)>,
}

impl ChatAddresses {
    pub fn load(store: &Path) -> Self {
        let mut book = Self::default();
        let links = linked_peers(store);
        #[cfg(feature = "http")]
        let aliases = peer_links(store, &links);
        for row in links {
            let (Some(machine), Some(id), Some(name)) = (
                row["machine"].as_str(),
                row["id"].as_str(),
                row["name"].as_str(),
            ) else {
                continue;
            };
            if !valid(machine)
                || !valid(name)
                || id.len() != 12
                || !id.bytes().all(|b| b.is_ascii_hexdigit())
            {
                continue;
            }
            let key = format!("{id}@{machine}");
            let label = format!("{name}@{machine}");
            let pair = (key.clone(), label.clone());
            book.entries.insert(key, pair.clone());
            if row["messaging"] == true {
                book.entries.insert(label, pair.clone());
            }
            #[cfg(feature = "http")]
            if let Some(alias) = aliases.get(machine) {
                book.entries.insert(format!("{id}@{alias}"), pair);
            }
        }
        book
    }

    pub fn resolve(&self, address: &str) -> Option<(&str, &str)> {
        self.entries
            .get(address)
            .map(|(key, label)| (key.as_str(), label.as_str()))
    }
}

fn valid(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 64
        && !s.starts_with('-')
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
}

// The peer alias and SSH link name need not agree. Never infer a link
// from the sender's claimed ID alone or from a partial host match.
#[cfg(feature = "http")]
fn peer_links(store: &Path, links: &[serde_json::Value]) -> HashMap<String, String> {
    let mut out = HashMap::new();
    let Ok(roster) = crate::peer_mesh::PeerRoster::load(store) else {
        return out;
    };
    let Some(config) = crate::util::sys::resolve_home_dir()
        .ok()
        .and_then(|home| std::fs::read_to_string(crate::settings::settings_path(&home)).ok())
    else {
        return out;
    };
    let names = links
        .iter()
        .filter_map(|row| row["machine"].as_str())
        .collect::<std::collections::HashSet<_>>();
    for peer in roster.trusted_peers {
        let Some(target) = peer.ssh_target else {
            continue;
        };
        if names.contains(peer.alias.as_str()) || !peer.capabilities.messaging {
            continue;
        }
        let mut matches = names.iter().filter(|name| {
            crate::settings::setting_in(&config, &format!("remote.{name}"))
                .is_some_and(|command| command.split_whitespace().eq(["ssh", target.as_str()]))
        });
        if let (Some(name), None) = (matches.next(), matches.next()) {
            out.insert((*name).to_owned(), peer.alias);
        }
    }
    out
}

pub(crate) fn pid_alive(pid: i32) -> bool {
    if pid <= 1 {
        return false;
    }
    let rc = unsafe { libc::kill(pid, 0) };
    rc == 0 || std::io::Error::last_os_error().raw_os_error() != Some(libc::ESRCH)
}

/// Read live linked-machine peers from `<store>/links/*.list`.
pub(crate) fn linked_peers(store: &Path) -> Vec<Value> {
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
