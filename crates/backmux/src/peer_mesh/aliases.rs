//! Canonical cross-LAN alias directory separating immutable Backmux IDs
//! (`node_id`, `run_id`, `persona_id`) from mutable decorative display names (#130).
use super::now_ms;
use serde::{Deserialize, Serialize};
use std::fs::OpenOptions;
use std::io::Write;
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};

const MAX_TOMBSTONES_PER_ENTRY: usize = 16;

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct AliasTombstone {
    pub name: String,
    pub retired_ms: i64,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct AliasEntry {
    pub node_id: String,
    pub run_id: String,
    #[serde(default)]
    pub persona_id: Option<String>,
    pub display_name: String,
    #[serde(default)]
    pub previous_aliases: Vec<AliasTombstone>,
    pub updated_ms: i64,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct AliasDirectory {
    #[serde(default)]
    pub entries: Vec<AliasEntry>,
}

/// Resolution outcome for an incoming peer message `target_selector`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ResolvedLocalTarget {
    /// Live local process record resolved to its canonical 12-hex `run_id`.
    LiveProcess {
        run_id: String,
        display_name: Option<String>,
    },
    /// Live operator chat/inbox target.
    OperatorInbox {
        inbox_name: String,
    },
}

fn dir_path(store_dir: &Path) -> PathBuf {
    store_dir.join("peers").join("aliases.json")
}

fn lock_path(store_dir: &Path) -> PathBuf {
    store_dir.join("peers").join("aliases.json.lock")
}

impl AliasDirectory {
    pub fn load(store_dir: &Path) -> Self {
        let p = dir_path(store_dir);
        let Ok(raw) = std::fs::read_to_string(&p) else {
            return Self::default();
        };
        serde_json::from_str(&raw).unwrap_or_default()
    }

    pub fn save_atomic(&self, store_dir: &Path) -> Result<(), String> {
        let peers_dir = store_dir.join("peers");
        std::fs::create_dir_all(&peers_dir)
            .map_err(|e| format!("cannot create peers dir: {e}"))?;
        let _ = std::fs::set_permissions(&peers_dir, std::fs::Permissions::from_mode(0o700));
        let path = dir_path(store_dir);
        let tmp = peers_dir.join(format!(
            ".aliases.{}.{}.tmp",
            std::process::id(),
            now_ms()
        ));
        let bytes = serde_json::to_vec_pretty(self).map_err(|e| e.to_string())?;
        let mut f = OpenOptions::new()
            .create_new(true)
            .write(true)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
            .open(&tmp)
            .map_err(|e| format!("cannot write aliases temp file: {e}"))?;
        f.write_all(&bytes).map_err(|e| e.to_string())?;
        f.sync_all().map_err(|e| e.to_string())?;
        drop(f);
        std::fs::rename(&tmp, &path).map_err(|e| {
            let _ = std::fs::remove_file(&tmp);
            format!("cannot commit aliases.json: {e}")
        })
    }

    /// Record or update a canonical `(node_id, run_id, persona_id) -> display_name` mapping,
    /// preserving prior names as tombstones so in-flight replies still resolve.
    pub fn upsert(
        &mut self,
        node_id: &str,
        run_id: &str,
        persona_id: Option<&str>,
        new_display_name: &str,
    ) -> AliasEntry {
        let now = now_ms();
        let norm_run = run_id.trim().to_ascii_lowercase();
        let norm_name = new_display_name.trim().to_string();
        if let Some(existing) = self.entries.iter_mut().find(|e| {
            e.node_id == node_id
                && (e.run_id.eq_ignore_ascii_case(&norm_run)
                    || (persona_id.is_some() && e.persona_id.as_deref() == persona_id))
        }) {
            if !existing.display_name.is_empty()
                && !existing.display_name.eq_ignore_ascii_case(&norm_name)
                && !existing
                    .previous_aliases
                    .iter()
                    .any(|t| t.name.eq_ignore_ascii_case(&existing.display_name))
            {
                existing.previous_aliases.push(AliasTombstone {
                    name: existing.display_name.clone(),
                    retired_ms: now,
                });
                if existing.previous_aliases.len() > MAX_TOMBSTONES_PER_ENTRY {
                    let drop_n = existing.previous_aliases.len() - MAX_TOMBSTONES_PER_ENTRY;
                    existing.previous_aliases.drain(0..drop_n);
                }
            }
            if !norm_run.is_empty() {
                existing.run_id = norm_run;
            }
            if let Some(pid) = persona_id.filter(|s| !s.trim().is_empty()) {
                existing.persona_id = Some(pid.to_string());
            }
            existing.display_name = norm_name;
            existing.updated_ms = now;
            return existing.clone();
        }
        let entry = AliasEntry {
            node_id: node_id.to_string(),
            run_id: norm_run,
            persona_id: persona_id
                .filter(|s| !s.trim().is_empty())
                .map(str::to_string),
            display_name: norm_name,
            previous_aliases: Vec::new(),
            updated_ms: now,
        };
        self.entries.push(entry.clone());
        entry
    }

    /// Resolve a selector (run_id, persona_id, current name, or historical tombstone) for `node_id`.
    pub fn find_for_node(&self, node_id: &str, selector: &str) -> Option<&AliasEntry> {
        let sel = selector.trim();
        if sel.is_empty() {
            return None;
        }
        let matching = |e: &&AliasEntry| e.node_id == node_id || node_id.is_empty();
        // 1. Canonical run_id or persona_id
        if let Some(e) = self.entries.iter().filter(matching).find(|e| {
            e.run_id.eq_ignore_ascii_case(sel)
                || e.persona_id
                    .as_deref()
                    .is_some_and(|p| p.eq_ignore_ascii_case(sel))
        }) {
            return Some(e);
        }
        // 2. Current decorative name
        if let Some(e) = self
            .entries
            .iter()
            .filter(matching)
            .find(|e| e.display_name.eq_ignore_ascii_case(sel))
        {
            return Some(e);
        }
        // 3. Historical tombstone (newest updated entry wins)
        self.entries
            .iter()
            .filter(matching)
            .filter(|e| {
                e.previous_aliases
                    .iter()
                    .any(|t| t.name.eq_ignore_ascii_case(sel))
            })
            .max_by_key(|e| e.updated_ms)
    }
}

/// Atomically record an alias change under an exclusive lock file.
pub fn record_alias_update(
    store_dir: &Path,
    node_id: &str,
    run_id: &str,
    persona_id: Option<&str>,
    new_display_name: &str,
) -> Result<AliasEntry, String> {
    let peers_dir = store_dir.join("peers");
    std::fs::create_dir_all(&peers_dir).map_err(|e| e.to_string())?;
    let lock = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
        .open(lock_path(store_dir))
        .map_err(|e| format!("cannot open aliases lock: {e}"))?;
    lock.lock().map_err(|e| format!("cannot lock aliases: {e}"))?;
    let mut dir = AliasDirectory::load(store_dir);
    let entry = dir.upsert(node_id, run_id, persona_id, new_display_name);
    dir.save_atomic(store_dir)?;
    Ok(entry)
}

fn is_hex_run_id(s: &str) -> bool {
    s.len() == 12 && s.bytes().all(|b| b.is_ascii_hexdigit())
}

fn parse_record_file(path: &Path) -> Option<(String, Option<String>)> {
    let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or("");
    let raw = std::fs::read_to_string(path).ok()?;
    let val = serde_json::from_str::<serde_json::Value>(&raw).ok()?;
    let id = val["id"].as_str().unwrap_or(stem);
    if !is_hex_run_id(id) {
        return None;
    }
    let name = val["name"]
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    Some((id.to_ascii_lowercase(), name))
}

/// Inspect `<store>/*.json`, `<store>/records/*.json`, and `<store>/runs/*.json`
/// (read-only) to find a matching run by 12-hex ID or current decorative name.
pub(crate) fn lookup_local_record(
    store_dir: &Path,
    selector: &str,
) -> Option<(String, Option<String>)> {
    let sel = selector.trim();
    if sel.is_empty() || store_dir.as_os_str().is_empty() {
        return None;
    }
    let candidate_dirs = [
        store_dir.to_path_buf(),
        store_dir.join("records"),
        store_dir.join("runs"),
    ];
    if is_hex_run_id(sel) {
        let low = sel.to_ascii_lowercase();
        for dir in &candidate_dirs {
            let p = dir.join(format!("{low}.json"));
            if let Some((id, name)) = parse_record_file(&p) {
                if id.eq_ignore_ascii_case(&low) {
                    return Some((id, name));
                }
            }
        }
    }
    for dir in &candidate_dirs {
        let Ok(entries) = std::fs::read_dir(dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let p = entry.path();
            if p.extension().and_then(|s| s.to_str()) != Some("json") {
                continue;
            }
            let Some((id, name)) = parse_record_file(&p) else {
                continue;
            };
            if id.eq_ignore_ascii_case(sel)
                || name
                    .as_deref()
                    .is_some_and(|n| n.eq_ignore_ascii_case(sel))
            {
                return Some((id, name));
            }
        }
    }
    None
}

/// Resolve canonical `(sender_label, MsgEnvelopeMeta)` for an outbound peer-mesh message,
/// consulting `participant`, the local process record `<store>/<id>.json`, any active
/// persona lease (`PersonaAccount.display_name`), and `AliasDirectory` before falling back
/// to the raw 12-hex `run_id`.
pub fn resolve_local_sender_meta(
    store_dir: &Path,
    local_node_id: Option<&str>,
    session_id: &str,
    participant: Option<&serde_json::Value>,
) -> (Option<String>, super::mux::MsgEnvelopeMeta) {
    let sess = session_id.trim();
    let generic_session =
        sess.is_empty() || matches!(sess, "default" | "peer-mesh" | "web-operator");

    let mut run_id = participant
        .and_then(|p| p["process"].as_str())
        .filter(|s| !s.trim().is_empty())
        .map(|s| s.trim().to_ascii_lowercase());

    let mut record_name = None;
    if let Some(ref rid) = run_id {
        if let Some((_, name)) = lookup_local_record(store_dir, rid) {
            record_name = name;
        }
    } else if !generic_session {
        if let Some((rid, name)) = lookup_local_record(store_dir, sess) {
            run_id = Some(rid);
            record_name = name;
        } else if is_hex_run_id(sess) {
            run_id = Some(sess.to_ascii_lowercase());
        }
    }

    #[cfg(feature = "ai")]
    let persona_card = (!store_dir.as_os_str().is_empty()).then(|| {
        let env_pid = std::env::var("BACKMUX_PERSONA_ID").ok();
        crate::personas::help_read::read_only_help_card(
            store_dir,
            run_id.as_deref(),
            env_pid.as_deref(),
            None,
        )
    }).flatten();

    let persona_id = participant
        .and_then(|p| p["persona_id"].as_str())
        .filter(|s| !s.trim().is_empty())
        .map(str::to_string)
        .or_else(|| {
            #[cfg(feature = "ai")]
            {
                persona_card.as_ref().map(|c| c.account.persona_id.clone())
            }
            #[cfg(not(feature = "ai"))]
            {
                None
            }
        });

    let persona_name: Option<String> = {
        #[cfg(feature = "ai")]
        {
            persona_card
                .as_ref()
                .map(|c| c.account.display_name.trim().to_string())
                .filter(|s| !s.is_empty())
        }
        #[cfg(not(feature = "ai"))]
        {
            None
        }
    };

    let alias_name = (!store_dir.as_os_str().is_empty())
        .then(|| {
            let key = run_id.as_deref().or((!generic_session).then_some(sess))?;
            let dir = AliasDirectory::load(store_dir);
            dir.find_for_node(local_node_id.unwrap_or(""), key)
                .map(|e| e.display_name.trim().to_string())
                .filter(|s| !s.is_empty() && !is_hex_run_id(s))
        })
        .flatten();

    let display_name = participant
        .and_then(|p| p["name"].as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .or(record_name)
        .or(persona_name)
        .or(alias_name)
        .or_else(|| {
            std::env::var("BACKMUX_NAME")
                .ok()
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
        })
        .or_else(|| {
            (!generic_session && !is_hex_run_id(sess) && crate::chat_addresses::valid_peer_token(sess))
                .then(|| sess.to_string())
        });

    let sender = display_name
        .clone()
        .filter(|s| crate::chat_addresses::valid_peer_token(s))
        .or_else(|| run_id.clone())
        .or_else(|| {
            (!generic_session && crate::chat_addresses::valid_peer_token(sess))
                .then(|| sess.to_string())
        });

    let meta = super::mux::MsgEnvelopeMeta {
        sender_node_id: local_node_id.map(str::to_string),
        sender_run_id: run_id,
        sender_persona_id: persona_id,
        sender_display_name: display_name,
    };
    (sender, meta)
}

fn operator_inbox_exists(store_dir: &Path, selector: &str) -> Option<String> {
    let low = selector.trim().to_ascii_lowercase();
    if matches!(low.as_str(), "chat" | "console" | "inbox" | "operator") {
        return Some(low);
    }
    let inbox_dir = store_dir.join("inboxes");
    if let Ok(rd) = std::fs::read_dir(inbox_dir) {
        for e in rd.flatten() {
            if let Some(stem) = e.path().file_stem().and_then(|s| s.to_str()) {
                if stem.eq_ignore_ascii_case(selector.trim()) {
                    return Some(stem.to_string());
                }
            }
        }
    }
    None
}

/// Resolve an incoming peer message `target_selector` to a canonical local process or live operator inbox.
/// Never invents a fake target for unknown/dead names.
pub fn resolve_local_target(
    store_dir: &Path,
    local_node_id: &str,
    selector: &str,
) -> Option<ResolvedLocalTarget> {
    let sel = selector.trim();
    if sel.is_empty() {
        return None;
    }
    if let Some(inbox_name) = operator_inbox_exists(store_dir, sel) {
        return Some(ResolvedLocalTarget::OperatorInbox { inbox_name });
    }
    // Check live records directly (run_id or current decorative name)
    if let Some((run_id, display_name)) = lookup_local_record(store_dir, sel) {
        return Some(ResolvedLocalTarget::LiveProcess {
            run_id,
            display_name,
        });
    }
    // Check local alias directory (including historical rename tombstones and persona_id)
    let dir = AliasDirectory::load(store_dir);
    if let Some(entry) = dir.find_for_node(local_node_id, sel) {
        if let Some((run_id, display_name)) = lookup_local_record(store_dir, &entry.run_id) {
            return Some(ResolvedLocalTarget::LiveProcess {
                run_id,
                display_name: display_name.or_else(|| Some(entry.display_name.clone())),
            });
        }
        if is_hex_run_id(&entry.run_id) {
            return Some(ResolvedLocalTarget::LiveProcess {
                run_id: entry.run_id.clone(),
                display_name: Some(entry.display_name.clone()),
            });
        }
    }
    // Direct 12-hex run_id fallback (record may be in system store or transient)
    if is_hex_run_id(sel) {
        return Some(ResolvedLocalTarget::LiveProcess {
            run_id: sel.to_ascii_lowercase(),
            display_name: None,
        });
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn resolve_local_sender_meta_prefers_process_record_name_over_hex_session_id() {
        let tmp = tempfile::tempdir().unwrap();
        let run_id = "d33946cab78e";
        // User-store layout writes `<store>/<id>.json` directly in `store_dir`.
        std::fs::write(
            tmp.path().join(format!("{run_id}.json")),
            serde_json::to_vec(&json!({
                "id": run_id,
                "name": "square_earth",
            }))
            .unwrap(),
        )
        .unwrap();

        let conn_participant = json!({
            "kind": "connection",
            "id": "connection:0123456789abcdef0123456789abcdef",
        });
        let (sender, meta) = resolve_local_sender_meta(
            tmp.path(),
            Some("node-richardacstudio"),
            run_id,
            Some(&conn_participant),
        );
        assert_eq!(sender.as_deref(), Some("square_earth"));
        assert_eq!(meta.sender_run_id.as_deref(), Some(run_id));
        assert_eq!(meta.sender_display_name.as_deref(), Some("square_earth"));
        assert_eq!(
            meta.sender_node_id.as_deref(),
            Some("node-richardacstudio")
        );

        // Also verify `resolve_local_target` finds top-level user-store `<id>.json` by name.
        assert_eq!(
            resolve_local_target(tmp.path(), "node-richardacstudio", "square_earth"),
            Some(ResolvedLocalTarget::LiveProcess {
                run_id: run_id.to_string(),
                display_name: Some("square_earth".to_string()),
            })
        );
    }

    #[test]
    fn resolve_local_sender_meta_falls_back_to_alias_directory_when_record_unnamed() {
        let tmp = tempfile::tempdir().unwrap();
        let run_id = "a1b2c3d4e5f6";
        std::fs::write(
            tmp.path().join(format!("{run_id}.json")),
            serde_json::to_vec(&json!({ "id": run_id })).unwrap(),
        )
        .unwrap();
        record_alias_update(
            tmp.path(),
            "node-studio",
            run_id,
            Some("persona-qf"),
            "quartz_forge",
        )
        .unwrap();

        let (sender, meta) =
            resolve_local_sender_meta(tmp.path(), Some("node-studio"), run_id, None);
        assert_eq!(sender.as_deref(), Some("quartz_forge"));
        assert_eq!(meta.sender_run_id.as_deref(), Some(run_id));
        assert_eq!(meta.sender_display_name.as_deref(), Some("quartz_forge"));
    }
}
