//! Cursor-based, idempotent cross-machine `todo.sync` replication (`BM-65`).
//!
//! Adds backward-compatible `(origin_store_id, origin_seq)` provenance columns
//! to `issue_events`, deduplicates replayed deltas via a unique partial index,
//! maps colliding offline `create` issue IDs via `todo_sync_issue_map`, and
//! exchanges bounded JSON pages over `ssh ... backmux api todo.sync -`.
#[path = "replicate_auth.rs"]
pub(super) mod auth;
use super::{failure, invalid, now, open, Journal, Result, Runner};
use crate::project::Project;
use crate::util::sys::build_ssh_command;
use rand::RngCore;
use rusqlite::{params, OptionalExtension};
use serde_json::{json, Value};
use std::io::{Read, Write};
use std::path::Path;
use std::process::Stdio;
use std::time::Duration;

const MAX_PAGES: usize = 64;
const DEFAULT_LIMIT: u16 = 200;
pub(super) const MAX_LIMIT: u16 = 500;
const MAX_WIRE_BYTES: u64 = 8 * 1024 * 1024;
const SYNC_TIMEOUT: Duration = Duration::from_secs(60);

const META_SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS todo_sync_meta(
  singleton INTEGER PRIMARY KEY CHECK(singleton=1),
  store_id TEXT NOT NULL,
  created_ms INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS todo_sync_cursors(
  peer TEXT PRIMARY KEY,
  peer_store_id TEXT,
  last_pulled_seq INTEGER NOT NULL DEFAULT 0,
  last_pushed_seq INTEGER NOT NULL DEFAULT 0,
  updated_ms INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS todo_sync_issue_map(
  origin_store_id TEXT NOT NULL,
  origin_issue INTEGER NOT NULL,
  local_issue INTEGER NOT NULL,
  PRIMARY KEY(origin_store_id, origin_issue)
);";

fn new_store_id() -> String {
    let mut bytes = [0u8; 16];
    rand::rngs::OsRng.fill_bytes(&mut bytes);
    format!("{:032x}", u128::from_be_bytes(bytes))
}

fn has_column(j: &Journal, table: &str, col: &str) -> Result<bool> {
    let sql = format!("PRAGMA table_info({table})");
    let mut q = j.db.prepare(&sql).map_err(failure)?;
    let found = q
        .query_map([], |r| r.get::<_, String>(1))
        .map_err(failure)?
        .filter_map(|r| r.ok())
        .any(|name| name == col);
    Ok(found)
}

/// Apply backward-compatible `origin_store_id` + `origin_seq` migration and trigger.
pub(super) fn ensure_schema(j: &Journal) -> Result<()> {
    j.db.execute_batch(META_SCHEMA).map_err(failure)?;
    let sid: Option<String> = j
        .db
        .query_row(
            "SELECT store_id FROM todo_sync_meta WHERE singleton=1",
            [],
            |r| r.get(0),
        )
        .optional()
        .map_err(failure)?;
    let store_id = match sid {
        Some(s) => s,
        None => {
            let s = new_store_id();
            j.db.execute(
                "INSERT OR IGNORE INTO todo_sync_meta(singleton,store_id,created_ms) VALUES(1,?1,?2)",
                params![s, now()],
            )
            .map_err(failure)?;
            j.db.query_row(
                "SELECT store_id FROM todo_sync_meta WHERE singleton=1",
                [],
                |r| r.get(0),
            )
            .map_err(failure)?
        }
    };
    if !has_column(j, "todo_sync_meta", "project_id")? {
        j.db.execute("ALTER TABLE todo_sync_meta ADD COLUMN project_id TEXT", [])
            .map_err(failure)?;
    }
    if !has_column(j, "issue_events", "origin_store_id")? {
        j.db.execute("ALTER TABLE issue_events ADD COLUMN origin_store_id TEXT", [])
            .map_err(failure)?;
    }
    if !has_column(j, "issue_events", "origin_seq")? {
        j.db.execute("ALTER TABLE issue_events ADD COLUMN origin_seq INTEGER", [])
            .map_err(failure)?;
    }
    j.db.execute_batch(
        "CREATE UNIQUE INDEX IF NOT EXISTS issue_events_origin
         ON issue_events(origin_store_id, origin_seq)
         WHERE origin_store_id IS NOT NULL AND origin_seq IS NOT NULL;
         CREATE TRIGGER IF NOT EXISTS trg_issue_events_origin
         AFTER INSERT ON issue_events
         WHEN NEW.origin_store_id IS NULL
         BEGIN
           UPDATE issue_events
           SET origin_store_id = (SELECT store_id FROM todo_sync_meta WHERE singleton=1),
               origin_seq = NEW.seq
           WHERE seq = NEW.seq;
         END;",
    )
    .map_err(failure)?;
    j.db.execute(
        "UPDATE issue_events SET origin_store_id=?1, origin_seq=seq WHERE origin_store_id IS NULL",
        [store_id],
    )
    .map_err(failure)?;
    Ok(())
}

pub(super) fn local_store_id(j: &Journal) -> Result<String> {
    j.db.query_row(
        "SELECT store_id FROM todo_sync_meta WHERE singleton=1",
        [],
        |r| r.get(0),
    )
    .map_err(failure)
}

pub(super) use super::replicate_apply::{apply_delta, pull_delta};

fn call_remote_sync(
    store_dir: &Path,
    host: &str,
    remote_cwd: Option<&str>,
    payload: &Value,
) -> Result<Value> {
    call_remote_rpc(store_dir, host, remote_cwd, "todo.sync", payload)
}

fn call_remote_rpc(
    store_dir: &Path,
    host: &str,
    remote_cwd: Option<&str>,
    method: &str,
    payload: &Value,
) -> Result<Value> {
    #[cfg(test)]
    if super::cluster::transport::has_test_rpc_hook() {
        return super::cluster::transport::call_peer_todo(
            store_dir,
            host,
            remote_cwd,
            method,
            payload.clone(),
        )
        .map_err(|e| invalid(&e));
    }
    if !store_dir.as_os_str().is_empty() {
        if let Ok(roster) = crate::peer_mesh::roster::PeerRoster::load(store_dir) {
            if roster.resolve_trusted(host).is_some() {
                return super::cluster::transport::call_peer_todo(
                    store_dir,
                    host,
                    remote_cwd,
                    method,
                    payload.clone(),
                )
                .map_err(|e| invalid(&e));
            }
        }
    }
    if method == "todo.sync" {
        call_remote_sync_ssh(host, remote_cwd, payload)
    } else {
        call_remote_json_arg_ssh(host, remote_cwd, method, payload)
    }
}

fn call_remote_json_arg_ssh(
    host: &str,
    remote_cwd: Option<&str>,
    method: &str,
    payload: &Value,
) -> Result<Value> {
    let encoded = serde_json::to_string(payload).map_err(|_| invalid("Cannot encode RPC JSON."))?;
    let argv = ["backmux".into(), "api".into(), method.into(), encoded];
    let mut cmd = build_ssh_command(host, &argv, remote_cwd).map_err(|e| invalid(&e))?;
    let out = cmd
        .stdin(Stdio::null())
        .output()
        .map_err(|e| invalid(&format!("Cannot invoke ssh {host}: {e}")))?;
    let parsed: Value = serde_json::from_slice(&out.stdout)
        .map_err(|_| invalid(&format!("Invalid {method} response from {host}.")))?;
    if parsed["status"] != "ok" {
        let msg = parsed["error"]["message"].as_str().unwrap_or("remote api failed");
        return Err(invalid(msg));
    }
    Ok(parsed["data"].clone())
}

fn call_remote_sync_ssh(host: &str, remote_cwd: Option<&str>, payload: &Value) -> Result<Value> {
    let argv = ["backmux".into(), "api".into(), "todo.sync".into(), "-".into()];
    let mut cmd = build_ssh_command(host, &argv, remote_cwd).map_err(|e| invalid(&e))?;
    let mut child = cmd
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| invalid(&format!("Cannot invoke ssh {host}: {e}")))?;
    let body = serde_json::to_vec(payload).map_err(|_| invalid("Cannot encode todo.sync payload."))?;
    let mut stdin = child.stdin.take().unwrap();
    let mut stdout = child.stdout.take().unwrap();
    let mut stderr = child.stderr.take().unwrap();
    let (tx, rx) = std::sync::mpsc::sync_channel(1);
    std::thread::Builder::new()
        .name("todo-sync-ssh".into())
        .spawn(move || {
            let run = || -> std::io::Result<(Vec<u8>, Vec<u8>)> {
                stdin.write_all(&body)?;
                drop(stdin);
                let mut out = Vec::new();
                stdout.by_ref().take(MAX_WIRE_BYTES).read_to_end(&mut out)?;
                let mut err = Vec::new();
                stderr.by_ref().take(65536).read_to_end(&mut err)?;
                Ok((out, err))
            };
            let _ = tx.send(run());
        })
        .map_err(|e| invalid(&format!("Cannot spawn ssh worker: {e}")))?;
    let (out, err) = match rx.recv_timeout(SYNC_TIMEOUT) {
        Ok(Ok(pair)) => {
            let _ = child.wait();
            pair
        }
        Ok(Err(e)) => {
            let _ = child.kill();
            let _ = child.wait();
            return Err(invalid(&format!("SSH todo.sync failed on {host}: {e}")));
        }
        Err(_) => {
            let _ = child.kill();
            let _ = child.wait();
            return Err(invalid(&format!("SSH todo.sync timed out on {host}.")));
        }
    };
    let parsed: Value = serde_json::from_slice(&out).map_err(|_| {
        let msg = String::from_utf8_lossy(&err);
        invalid(&format!("Invalid todo.sync response from {host}: {}", msg.trim()))
    })?;
    if parsed["status"] != "ok" {
        let msg = parsed["error"]["message"].as_str().unwrap_or("remote todo.sync failed");
        return Err(invalid(msg));
    }
    Ok(parsed["data"].clone())
}

fn read_status(j: &Journal) -> Result<Value> {
    let store_id = local_store_id(j)?;
    let latest_seq: i64 = j
        .db
        .query_row("SELECT COALESCE(MAX(seq),0) FROM issue_events", [], |r| r.get(0))
        .map_err(failure)?;
    let cursors = j
        .db
        .prepare(
            "SELECT peer,peer_store_id,last_pulled_seq,last_pushed_seq,updated_ms
             FROM todo_sync_cursors ORDER BY peer",
        )
        .map_err(failure)?
        .query_map([], |r| {
            Ok(json!({
                "peer": r.get::<_, String>(0)?,
                "peer_store_id": r.get::<_, Option<String>>(1)?,
                "last_pulled_seq": r.get::<_, i64>(2)?,
                "last_pushed_seq": r.get::<_, i64>(3)?,
                "updated_ms": r.get::<_, i64>(4)?,
            }))
        })
        .map_err(failure)?
        .collect::<rusqlite::Result<Vec<_>>>()
        .map_err(failure)?;
    Ok(json!({
        "mode": "status",
        "store_id": store_id,
        "latest_seq": latest_seq,
        "cursors": cursors,
    }))
}

fn canonical_cursor_key(store_dir: &Path, peer: &str) -> String {
    if !store_dir.as_os_str().is_empty() {
        if let Ok(roster) = crate::peer_mesh::roster::PeerRoster::load(store_dir) {
            if let Some(tp) = roster.resolve_trusted(peer) {
                return tp.node_id.clone();
            }
        }
    }
    peer.to_string()
}

/// Merge any legacy `32-hex` `peer_store_id` or alias cursor rows into the canonical `node_id` row
/// so each peer appears exactly once in `backmux todo sync --status` (#131).
fn merge_legacy_cursor_rows(
    j: &Journal,
    canonical_peer: &str,
    peer_arg: &str,
    peer_sid: Option<&str>,
) -> Result<()> {
    let mut legacy_keys: Vec<String> = Vec::new();
    if peer_arg != canonical_peer {
        legacy_keys.push(peer_arg.to_string());
    }
    if let Some(sid) = peer_sid.filter(|s| !s.is_empty() && *s != canonical_peer) {
        legacy_keys.push(sid.to_string());
    }
    for old_key in legacy_keys {
        let old: Option<(Option<String>, i64, i64)> = j
            .db
            .query_row(
                "SELECT peer_store_id,last_pulled_seq,last_pushed_seq FROM todo_sync_cursors WHERE peer=?1",
                [&old_key],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()
            .map_err(failure)?;
        if let Some((old_sid, old_pul, old_psh)) = old {
            j.db.execute(
                "INSERT INTO todo_sync_cursors(peer,peer_store_id,last_pulled_seq,last_pushed_seq,updated_ms)
                 VALUES(?1,?2,?3,?4,?5)
                 ON CONFLICT(peer) DO UPDATE SET
                   peer_store_id=COALESCE(todo_sync_cursors.peer_store_id,excluded.peer_store_id),
                   last_pulled_seq=MAX(todo_sync_cursors.last_pulled_seq,excluded.last_pulled_seq),
                   last_pushed_seq=MAX(todo_sync_cursors.last_pushed_seq,excluded.last_pushed_seq),
                   updated_ms=excluded.updated_ms",
                params![canonical_peer, old_sid.or_else(|| peer_sid.map(str::to_string)), old_pul, old_psh, now()],
            )
            .map_err(failure)?;
            j.db.execute("DELETE FROM todo_sync_cursors WHERE peer=?1", [&old_key])
                .map_err(failure)?;
        }
    }
    Ok(())
}

/// Push incremental local deltas to a trusted peer over `PeerSessionPool` (used by `auto_replicate`).
pub(super) fn push_delta_to_peer_id(
    store_dir: &Path,
    path: &Path,
    peer_node_id: &str,
    project_id: Option<&str>,
) -> Result<Value> {
    sync_one_peer(store_dir, path, peer_node_id, None, "push", project_id)
}

/// Bidirectionally pull + push incremental deltas with a connected peer session.
pub(super) fn sync_delta_with_peer_id(
    store_dir: &Path,
    path: &Path,
    peer_node_id: &str,
    project_id: Option<&str>,
) -> Result<Value> {
    sync_one_peer(store_dir, path, peer_node_id, None, "sync", project_id)
}

fn sync_one_peer(
    store_dir: &Path,
    path: &Path,
    peer: &str,
    remote_cwd: Option<&str>,
    direction: &str,
    project_id: Option<&str>,
) -> Result<Value> {
    let cursor_key = canonical_cursor_key(store_dir, peer);
    let local_node_key = crate::peer_mesh::identity::NodeIdentity::load_or_create(store_dir)
        .map(|id| id.node_id)
        .ok();
    let (local_sid, mut last_pulled, mut last_pushed, mut peer_sid) = {
        let j = open(path, true)?;
        let sid = local_store_id(&j)?;
        let _ = merge_legacy_cursor_rows(&j, &cursor_key, peer, None);
        let row: Option<(Option<String>, i64, i64)> = j
            .db
            .query_row(
                "SELECT peer_store_id,last_pulled_seq,last_pushed_seq FROM todo_sync_cursors WHERE peer=?1",
                [&cursor_key],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()
            .map_err(failure)?;
        match row {
            Some((ps, pul, psh)) => (sid, pul, psh, ps),
            None => (sid, 0, 0, None),
        }
    };
    let mut pulled_applied = 0u64;
    let mut pulled_skipped = 0u64;
    let mut pushed_applied = 0u64;
    let mut pushed_skipped = 0u64;
    if direction != "push" {
        for _ in 0..MAX_PAGES {
            let page = call_remote_sync(
                store_dir,
                peer,
                remote_cwd,
                &super::auto_replicate::attach_project_id(
                    json!({
                        "mode": "pull",
                        "since_seq": last_pulled,
                        "limit": DEFAULT_LIMIT,
                        "exclude_origin": local_sid,
                    }),
                    project_id,
                ),
            )?;
            auth::authorize_pull(store_dir, &cursor_key, &page)?;
            if let Some(ps) = page["store_id"].as_str() {
                peer_sid = Some(ps.to_owned());
            }
            let next_seq = page["next_seq"].as_i64().unwrap_or(last_pulled);
            let apply_res = {
                let j = open(path, true)?;
                let _ = merge_legacy_cursor_rows(&j, &cursor_key, peer, peer_sid.as_deref());
                apply_delta(
                    &j,
                    &json!({
                        "peer": cursor_key,
                        "peer_store_id": peer_sid,
                        "events": page["events"],
                        "quota": page["quota"],
                        "cursor_seq": next_seq,
                    }),
                )?
            };
            pulled_applied += apply_res["applied"].as_u64().unwrap_or(0);
            pulled_skipped += apply_res["skipped"].as_u64().unwrap_or(0);
            last_pulled = last_pulled.max(next_seq);
            if page["has_more"] != true {
                break;
            }
        }
    }
    if direction != "pull" {
        for _ in 0..MAX_PAGES {
            let page = {
                let j = open(path, true)?;
                pull_delta(&j, last_pushed, DEFAULT_LIMIT, peer_sid.as_deref())?
            };
            let next_seq = page["next_seq"].as_i64().unwrap_or(last_pushed);
            let has_events = page["events"].as_array().is_some_and(|a| !a.is_empty());
            if has_events {
                let remote_peer_key = local_node_key.as_deref().unwrap_or(&local_sid);
                let res = call_remote_sync(
                    store_dir,
                    peer,
                    remote_cwd,
                    &super::auto_replicate::attach_project_id(
                        json!({
                            "mode": "apply",
                            "peer": remote_peer_key,
                            "peer_store_id": local_sid,
                            "events": page["events"],
                            "quota": page["quota"],
                            "cursor_seq": next_seq,
                        }),
                        project_id,
                    ),
                )?;
                if let Some(ps) = res["store_id"].as_str() {
                    peer_sid = Some(ps.to_owned());
                }
                pushed_applied += res["applied"].as_u64().unwrap_or(0);
                pushed_skipped += res["skipped"].as_u64().unwrap_or(0);
            }
            let prev_pushed = last_pushed;
            last_pushed = last_pushed.max(next_seq);
            let cursor_exists: bool = {
                let j = open(path, false)?;
                j.db.query_row(
                    "SELECT EXISTS(SELECT 1 FROM todo_sync_cursors WHERE peer=?1)",
                    [&cursor_key],
                    |r| r.get(0),
                )
                .unwrap_or(false)
            };
            if has_events || last_pushed > prev_pushed || !cursor_exists {
                let j = open(path, true)?;
                let _ = merge_legacy_cursor_rows(&j, &cursor_key, peer, peer_sid.as_deref());
                j.db.execute(
                    "INSERT INTO todo_sync_cursors(peer,peer_store_id,last_pulled_seq,last_pushed_seq,updated_ms)
                     VALUES(?1,?2,?3,?4,?5)
                     ON CONFLICT(peer) DO UPDATE SET
                       peer_store_id=COALESCE(excluded.peer_store_id,todo_sync_cursors.peer_store_id),
                       last_pushed_seq=MAX(todo_sync_cursors.last_pushed_seq,excluded.last_pushed_seq),
                       updated_ms=excluded.updated_ms",
                    params![cursor_key, peer_sid, last_pulled, last_pushed, now()],
                )
                .map_err(failure)?;
            }
            if page["has_more"] != true {
                break;
            }
        }
    }
    let mut out = json!({
        "peer": cursor_key,
        "peer_store_id": peer_sid,
        "last_pulled_seq": last_pulled,
        "last_pushed_seq": last_pushed,
        "pulled_applied": pulled_applied,
        "pulled_skipped": pulled_skipped,
        "pushed_applied": pushed_applied,
        "pushed_skipped": pushed_skipped,
    });
    if let Ok(psync) = crate::personas::sync::sync_with_peer(
        store_dir,
        &cursor_key,
        direction,
        |payload| {
            call_remote_rpc(store_dir, peer, remote_cwd, "persona.sync", &payload)
                .map_err(|r| r.body["error"]["message"].as_str().unwrap_or("persona.sync failed").to_string())
        },
    ) {
        out["persona_sync"] = psync;
    }
    Ok(out)
}

pub(super) fn dispatch(r: &Runner<'_>, path: &Path, project: &Project, x: &Value) -> Result<Value> {
    let mode = x["mode"].as_str().unwrap_or("sync");
    match mode {
        "status" => {
            let j = open(path, true)?;
            let _ = super::auto_replicate::ensure_project_id(&j, &r.config.store_dir, Some(project));
            read_status(&j)
        }
        "pull" => {
            let j = open(path, true)?;
            let _ = super::auto_replicate::ensure_project_id(&j, &r.config.store_dir, Some(project));
            let since = x["since_seq"].as_i64().unwrap_or(0).max(0);
            let limit = x["limit"].as_u64().unwrap_or(u64::from(DEFAULT_LIMIT)) as u16;
            pull_delta(&j, since, limit, x["exclude_origin"].as_str())
        }
        "apply" => {
            r.require_replication_authority("todo.sync")?;
            auth::authorize(x, r.config.caller.authenticated_peer.is_none() || r.config.caller.operator)?;
            let j = open(path, true)?;
            let _ = super::auto_replicate::ensure_project_id(&j, &r.config.store_dir, Some(project));
            let out = apply_delta(&j, x)?;
            let _ = super::cluster::refresh_hash_chain(&j);
            Ok(out)
        }
        "sync" => {
            let direction = x["direction"].as_str().unwrap_or("both");
            let remote_cwd = x["remote_cwd"].as_str().filter(|s| !s.is_empty());
            let Some(peer) = x["peer"].as_str().filter(|s| !s.trim().is_empty()) else {
                return read_status(&open(path, true)?);
            };
            if peer.starts_with('-') || peer.chars().any(char::is_control) {
                return Err(invalid("Invalid peer hostname."));
            }
            let pid = {
                let j = open(path, true)?;
                super::auto_replicate::ensure_project_id(&j, &r.config.store_dir, Some(project)).ok()
            };
            let _ = super::cluster::reconcile_outbox_with_master(&r.config.store_dir, path, Some(project));
            let summary = sync_one_peer(
                &r.config.store_dir,
                path,
                peer,
                remote_cwd,
                direction,
                pid.as_deref(),
            )?;
            let j = open(path, true)?;
            let _ = super::cluster::refresh_hash_chain(&j);
            let sid = local_store_id(&j)?;
            Ok(json!({"mode": "sync", "store_id": sid, "project_id": pid, "peers": [summary]}))
        }
        _ => Err(invalid("Unknown todo.sync mode.")),
    }
}
