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

/// Inspect `<store>/records/*.json` (read-only) to find a matching run by ID or current name.
fn lookup_local_record(store_dir: &Path, selector: &str) -> Option<(String, Option<String>)> {
    let rec_dir = store_dir.join("records");
    let entries = std::fs::read_dir(&rec_dir).ok()?;
    for entry in entries.flatten() {
        let p = entry.path();
        if p.extension().and_then(|s| s.to_str()) != Some("json") {
            continue;
        }
        let stem = p.file_stem().and_then(|s| s.to_str()).unwrap_or("");
        let Ok(raw) = std::fs::read_to_string(&p) else {
            continue;
        };
        let Ok(val) = serde_json::from_str::<serde_json::Value>(&raw) else {
            continue;
        };
        let id = val["id"].as_str().unwrap_or(stem);
        let name = val["name"].as_str().map(str::to_string);
        if id.eq_ignore_ascii_case(selector)
            || name
                .as_deref()
                .is_some_and(|n| n.eq_ignore_ascii_case(selector))
        {
            return Some((id.to_ascii_lowercase(), name));
        }
    }
    None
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
