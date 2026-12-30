//! Canonical supervisor identity normalization and verified process-name
//! matching for `#186` (preserving `#129` anti-self-approval invariants).
use super::Journal;
use serde_json::Value;
use std::fs;
use std::path::Path;

fn is_12_hex(s: &str) -> bool {
    s.len() == 12 && s.bytes().all(|b| b.is_ascii_hexdigit())
}

/// Inspect `<store_dir>` (and `<store_dir>/records`) for a local process record
/// whose display `name` matches `want_name` (case-insensitive), preferring
/// live/running records over ended ones. Returns its canonical 12-hex ID.
fn lookup_local_process_id_by_name(
    store_dir: &Path,
    local_procs: Option<&dyn crate::api::ProcessSource>,
    want_name: &str,
) -> Option<String> {
    let want = want_name.trim();
    if want.is_empty() || store_dir.as_os_str().is_empty() {
        return None;
    }
    if let Some(source) = local_procs {
        if let Ok(rec) = source.read(store_dir, want) {
            let id = rec.observed.id.id();
            if is_12_hex(id) {
                return Some(id.to_ascii_lowercase());
            }
        }
    }
    let mut best_live: Option<(u64, String)> = None;
    let mut best_any: Option<(u64, String)> = None;
    for dir in [store_dir.to_path_buf(), store_dir.join("records")] {
        let Ok(entries) = fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().and_then(|s| s.to_str()) != Some("json") {
                continue;
            }
            let Some(stem) = path.file_stem().and_then(|s| s.to_str()) else {
                continue;
            };
            if !is_12_hex(stem) {
                continue;
            }
            let Ok(raw) = fs::read_to_string(&path) else {
                continue;
            };
            let Ok(v) = serde_json::from_str::<Value>(&raw) else {
                continue;
            };
            let Some(rec_name) = v["name"].as_str().map(str::trim) else {
                continue;
            };
            if !rec_name.eq_ignore_ascii_case(want) {
                continue;
            }
            let mtime = entry
                .metadata()
                .ok()
                .and_then(|m| m.modified().ok())
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map(|d| d.as_millis() as u64)
                .unwrap_or(0);
            let cid = stem.to_ascii_lowercase();
            let running = v["state"]
                .as_str()
                .is_none_or(|st| st.eq_ignore_ascii_case("running"))
                && v.get("exit_code").is_none_or(Value::is_null)
                && v.get("term_signal").is_none_or(Value::is_null);
            if running && best_live.as_ref().is_none_or(|(t, _)| mtime >= *t) {
                best_live = Some((mtime, cid.clone()));
            }
            if best_any.as_ref().is_none_or(|(t, _)| mtime >= *t) {
                best_any = Some((mtime, cid));
            }
        }
    }
    best_live.or(best_any).map(|(_, id)| id)
}

/// Normalize `--supervisor <name_or_id>` on ticket creation or supervisor update
/// to a canonical `persona_id` (if a persona or active lease matches) or canonical
/// 12-hex process record ID (for pre-persona supervisor panes like `square_earth` ->
/// `d33946cab78e`), falling back to the trimmed string only when neither resolves.
pub(crate) fn normalize_supervisor_selector(
    store_dir: &Path,
    local_procs: Option<&dyn crate::api::ProcessSource>,
    raw: &str,
) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("none") {
        return trimmed.to_string();
    }
    #[cfg(feature = "ai")]
    if !store_dir.as_os_str().is_empty() {
        if let Ok(Some(pstore)) = crate::personas::store::PersonaStore::open_readonly(store_dir) {
            if let Ok(Some(acct)) = pstore.resolve(trimmed) {
                let canonical = acct
                    .consolidated_into
                    .unwrap_or_else(|| acct.persona_id.clone());
                return canonical;
            }
            if let Ok(Some(acct)) = pstore.resolve_active_run(trimmed) {
                return acct.persona_id;
            }
        }
    }
    if is_12_hex(trimmed) {
        return trimmed.to_ascii_lowercase();
    }
    if let Some(proc_id) = lookup_local_process_id_by_name(store_dir, local_procs, trimmed) {
        #[cfg(feature = "ai")]
        if !store_dir.as_os_str().is_empty() {
            if let Ok(Some(pstore)) = crate::personas::store::PersonaStore::open_readonly(store_dir)
            {
                if let Ok(Some(acct)) = pstore.resolve_active_run(&proc_id) {
                    return acct.persona_id;
                }
            }
        }
        return proc_id;
    }
    trimmed.to_string()
}

/// Extract all canonical identifier tokens associated with an actor JSON payload.
pub(crate) fn actor_canonical_tokens(actor: &Value) -> Vec<String> {
    let mut out = Vec::new();
    for key in ["persona_id", "process", "run_id", "id"] {
        if let Some(s) = actor[key].as_str().map(str::trim).filter(|s| !s.is_empty()) {
            out.push(s.to_string());
            if let Some(stripped) = s.strip_prefix("process:") {
                for seg in stripped.split(':') {
                    if is_12_hex(seg) {
                        out.push(seg.to_ascii_lowercase());
                    }
                }
            }
        }
    }
    out
}

/// True ONLY when `actor` comes from an authenticated `Runner::participant_from_record`
/// `ProcessObservation` (with a verified 12-hex `process` ID, never a worker relay or
/// unauthenticated external connection).
fn is_verified_host_process_actor(actor: &Value) -> bool {
    if actor["kind"].as_str() != Some("process") {
        return false;
    }
    let actor_id = actor["id"].as_str().unwrap_or("");
    if actor_id.starts_with("worker:") || !actor_id.starts_with("process:") {
        return false;
    }
    let proc_id = actor["process"]
        .as_str()
        .or_else(|| actor["process"]["id"].as_str())
        .unwrap_or("");
    is_12_hex(proc_id)
}

/// Match `sup_id` against `actor`'s canonical IDs (`persona_id`, 12-hex `process`, `id`)
/// AND, for legacy name-bound rows (e.g. `supervisor_id = "square_earth"` on `#179-#185`),
/// against a verified `ProcessObservation` `actor["name"]`.
pub(crate) fn caller_matches_supervisor(sup_id: &str, actor: &Value) -> bool {
    let sup = sup_id.trim();
    if sup.is_empty() {
        return false;
    }
    if actor_canonical_tokens(actor)
        .iter()
        .any(|tok| tok.eq_ignore_ascii_case(sup))
    {
        return true;
    }
    if is_verified_host_process_actor(actor) {
        if let Some(name) = actor["name"]
            .as_str()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            if name.eq_ignore_ascii_case(sup) {
                return true;
            }
        }
    }
    false
}

/// True if `actor` has ever been an assignee or implementer on ticket `id`
/// (preventing self-approval or self-certified coin minting).
pub(super) fn caller_matches_assignee(j: &Journal, id: i64, actor: &Value) -> bool {
    let tokens = actor_canonical_tokens(actor);
    let actor_name = actor["name"].as_str().map(str::trim).unwrap_or("");
    let matches_str = |cand: &str| {
        let c = cand.trim();
        !c.is_empty()
            && (tokens.iter().any(|t| t.eq_ignore_ascii_case(c))
                || (!actor_name.is_empty() && actor_name.eq_ignore_ascii_case(c)))
    };
    if let Ok(summary) = j.summary(id) {
        if let Some(assignee) = summary["assignee"].as_str() {
            if matches_str(assignee) {
                return true;
            }
        }
    }
    for query in [
        "SELECT agent FROM todo_runs WHERE issue=?1 AND role='implementation'",
        "SELECT assignee FROM todo_assignee_history WHERE issue=?1",
        "SELECT note FROM issue_events WHERE issue=?1 AND action IN ('assign','start') AND note IS NOT NULL",
        "SELECT COALESCE(persona_id,'') FROM todo_attempts WHERE issue=?1 AND role='implementer'",
        "SELECT COALESCE(persona_name,'') FROM todo_attempts WHERE issue=?1 AND role='implementer'",
    ] {
        if let Ok(mut stmt) = j.db.prepare(query) {
            if let Ok(rows) = stmt.query_map([id], |r| r.get::<_, String>(0)) {
                if rows.flatten().any(|a| matches_str(&a)) {
                    return true;
                }
            }
        }
    }
    false
}
