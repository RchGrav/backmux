//! One snapshot per chat history or inbox batch. Keep addresses scoped to
//! the machine that advertised the process, even when IDs collide.
use serde_json::{json, Value};
use std::{
    collections::{HashMap, HashSet},
    path::Path,
};

#[derive(Default)]
pub struct ChatAddresses {
    entries: HashMap<String, (String, String)>,
}

fn insert_unique(
    entries: &mut HashMap<String, (String, String)>,
    ambiguous: &mut HashSet<String>,
    lookup: String,
    pair: (String, String),
) {
    if ambiguous.contains(&lookup) {
        return;
    }
    if let Some(existing) = entries.get(&lookup) {
        if existing.0 != pair.0 {
            entries.remove(&lookup);
            ambiguous.insert(lookup);
        }
        return;
    }
    entries.insert(lookup, pair);
}

impl ChatAddresses {
    pub fn load(store: &Path) -> Self {
        let mut book = Self::default();
        let mut ambiguous = HashSet::new();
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
                insert_unique(&mut book.entries, &mut ambiguous, label, pair.clone());
            }
            #[cfg(feature = "http")]
            if let Some(alias) = aliases.get(machine) {
                insert_unique(
                    &mut book.entries,
                    &mut ambiguous,
                    format!("{id}@{alias}"),
                    pair.clone(),
                );
                if row["messaging"] == true {
                    insert_unique(
                        &mut book.entries,
                        &mut ambiguous,
                        format!("{name}@{alias}"),
                        pair,
                    );
                }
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

/// Validate a peer alias or remote sender token (matching `backmux_valid_at_machine`
/// in `src/core/validate.c`): 1..=64 ASCII bytes from `[A-Za-z0-9_.-]`, never
/// starting with `-` or `.`, never ending with `.`, and never containing `..`.
#[cfg_attr(not(feature = "http"), allow(dead_code))]
pub(crate) fn valid_peer_token(s: &str) -> bool {
    let bytes = s.as_bytes();
    if bytes.is_empty()
        || bytes.len() > 64
        || matches!(bytes[0], b'-' | b'.')
        || bytes[bytes.len() - 1] == b'.'
    {
        return false;
    }
    let mut prev_dot = false;
    for &b in bytes {
        if b == b'.' {
            if prev_dot {
                return false;
            }
            prev_dot = true;
        } else if b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-') {
            prev_dot = false;
        } else {
            return false;
        }
    }
    true
}

#[cfg(feature = "http")]
fn resolve_peer_links_from(
    trusted_peers: &[crate::peer_mesh::TrustedPeer],
    config: &str,
    links: &[serde_json::Value],
) -> HashMap<String, String> {
    let mut out = HashMap::new();
    let mut ambiguous = HashSet::new();
    let names = links
        .iter()
        .filter_map(|row| row["machine"].as_str())
        .collect::<HashSet<_>>();
    for peer in trusted_peers {
        let Some(target) = peer.ssh_target.as_deref() else {
            continue;
        };
        if !valid_peer_token(&peer.alias)
            || names.contains(peer.alias.as_str())
            || !peer.capabilities.messaging
        {
            continue;
        }
        let mut matches = names.iter().filter(|name| {
            crate::settings::setting_in(config, &format!("remote.{name}"))
                .is_some_and(|command| command.split_whitespace().eq(["ssh", target]))
        });
        if let (Some(name), None) = (matches.next(), matches.next()) {
            let key = (*name).to_owned();
            if ambiguous.contains(&key) {
                continue;
            }
            if let Some(existing) = out.get(&key) {
                if existing != &peer.alias {
                    out.remove(&key);
                    ambiguous.insert(key);
                }
            } else {
                out.insert(key, peer.alias.clone());
            }
        }
    }
    out
}

// The peer alias and SSH link name need not agree. Never infer a link
// from the sender's claimed ID alone or from a partial host match.
#[cfg(feature = "http")]
fn peer_links(store: &Path, links: &[serde_json::Value]) -> HashMap<String, String> {
    let Ok(roster) = crate::peer_mesh::PeerRoster::load(store) else {
        return HashMap::new();
    };
    let Some(config) = crate::util::sys::resolve_home_dir()
        .ok()
        .and_then(|home| std::fs::read_to_string(crate::settings::settings_path(&home)).ok())
    else {
        return HashMap::new();
    };
    resolve_peer_links_from(&roster.trusted_peers, &config, links)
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn valid_peer_token_aligns_dotted_and_rejects_leading_dash_or_dot_traversal() {
        for good in ["codex", "studio.local", "node-1_a.west.2", "0123456789ab"] {
            assert!(valid_peer_token(good), "expected valid: {good}");
        }
        for bad in ["", "-dash", ".leading", "trailing.", "a..b", "a/b", "a b"] {
            assert!(!valid_peer_token(bad), "expected invalid: {bad}");
        }
        assert!(!valid_peer_token(&"a".repeat(65)));
    }

    #[test]
    fn duplicate_live_names_do_not_silently_overwrite() {
        let tmp = tempfile::tempdir().unwrap();
        let links = tmp.path().join("links");
        std::fs::create_dir_all(&links).unwrap();
        let pid = std::process::id();
        std::fs::write(
            links.join("mac.list"),
            format!(
                "pid {pid}\nmachine abcdef0123456789\n\
                 p aaaa00000001 tty 0 worker codex sh\n\
                 p bbbb00000002 tty 0 worker codex sh\n\
                 p cccc00000003 tty 0 unique codex sh\n"
            ),
        )
        .unwrap();

        let book = ChatAddresses::load(tmp.path());
        // Ambiguous name@machine resolves to None rather than silently picking the last row.
        assert_eq!(book.resolve("worker@mac"), None);
        // Unique IDs and unique names still resolve deterministically.
        assert_eq!(
            book.resolve("aaaa00000001@mac"),
            Some(("aaaa00000001@mac", "worker@mac"))
        );
        assert_eq!(
            book.resolve("bbbb00000002@mac"),
            Some(("bbbb00000002@mac", "worker@mac"))
        );
        assert_eq!(
            book.resolve("unique@mac"),
            Some(("cccc00000003@mac", "unique@mac"))
        );
    }

    #[cfg(feature = "http")]
    #[test]
    fn duplicate_peer_links_matching_same_remote_do_not_silently_overwrite() {
        use crate::peer_mesh::{PeerCapabilities, TrustedPeer};

        let make_peer = |alias: &str, target: &str| TrustedPeer {
            node_id: format!("node-{alias}"),
            alias: alias.into(),
            public_key_b64: String::new(),
            key_epoch: 1,
            wss_url: None,
            ssh_target: Some(target.into()),
            remote_cwd: None,
            tls_trust: Default::default(),
            capabilities: PeerCapabilities {
                messaging: true,
                ..Default::default()
            },
            added_ms: 0,
            last_seen_ms: 0,
        };
        let links = vec![json!({"machine": "mac"}), json!({"machine": "box"})];
        let cfg = "remote.mac ssh studio\nremote.box ssh boxhost\n";

        let peers = vec![
            make_peer("studio.one", "studio"),
            make_peer("studio.two", "studio"),
            make_peer("box.local", "boxhost"),
            make_peer("-bad", "boxhost"),
        ];
        let forward = resolve_peer_links_from(&peers, cfg, &links);
        let reversed: Vec<_> = peers.into_iter().rev().collect();
        let backward = resolve_peer_links_from(&reversed, cfg, &links);

        assert_eq!(forward, backward);
        assert!(!forward.contains_key("mac"));
        assert_eq!(forward.get("box").map(String::as_str), Some("box.local"));
    }
}
