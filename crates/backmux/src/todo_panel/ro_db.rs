//! Persistent read-only SQLite connection used by `TodoWorker` for fast detail
//! (`todo.show` + `todo.runs`) and duplicate lookups. Coordinates with
//! `Journal::open` via shared `flock` on `.sqlite.lock`, validates private
//! directory/file ownership without following symlinks, and masks outputs with
//! the Vault `SecretMasker`.

use crate::vault::mask::{mask_json_value, SecretMasker};
use crate::vault::Vault;
use rusqlite::{params, Connection, OpenFlags, OptionalExtension};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::fs::{self, File, OpenOptions};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::time::Duration;

#[cfg(test)]
#[path = "ro_db_tests.rs"]
mod tests;

type FileStamp = (u64, u64, i64, i64, u64);

pub(super) struct RoDb {
    store_dir: PathBuf,
    project_root: PathBuf,
    project_scope: String,
    db_path: Option<PathBuf>,
    dev_ino: Option<(u64, u64)>,
    conn: Option<Connection>,
    vault_stamp: Option<FileStamp>,
    masker: Option<SecretMasker>,
}

fn dir_identity(path: &Path) -> Option<String> {
    let m = fs::symlink_metadata(path).ok()?;
    let created = m
        .created()
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_nanos())
        .unwrap_or_default();
    Some(format!("{}:{}:{created}", m.dev(), m.ino()))
}

fn workspace_journal(tasks_dir: &Path, cwd: &Path) -> Option<PathBuf> {
    let canon = cwd.canonicalize().ok()?;
    for dir in canon.ancestors() {
        if !dir
            .file_name()
            .and_then(|s| s.to_str())
            .is_some_and(|s| s.starts_with("BM-"))
        {
            continue;
        }
        let pointer = tasks_dir.join(format!(
            "workspace-{:x}",
            Sha256::digest(dir.as_os_str().as_encoded_bytes())
        ));
        let Ok(text) = fs::read_to_string(&pointer) else {
            continue;
        };
        let (scope, key) = text.split_once('\n')?;
        if scope.len() == 64
            && scope.bytes().all(|c| c.is_ascii_hexdigit())
            && dir_identity(dir)? == key
        {
            return Some(tasks_dir.join(format!("{scope}.sqlite")));
        }
    }
    None
}

fn is_private_owned(meta: &fs::Metadata) -> bool {
    meta.uid() == unsafe { libc::geteuid() } && (meta.mode() & 0o077) == 0
}

fn file_stamp(path: &Path) -> Option<FileStamp> {
    let m = fs::symlink_metadata(path).ok()?;
    if !m.is_file() {
        return None;
    }
    Some((m.dev(), m.ino(), m.mtime(), m.mtime_nsec(), m.len()))
}

impl RoDb {
    pub(super) fn new(store_dir: PathBuf, project_root: PathBuf, project_scope: String) -> Self {
        Self {
            store_dir,
            project_root,
            project_scope,
            db_path: None,
            dev_ino: None,
            conn: None,
            vault_stamp: None,
            masker: None,
        }
    }

    pub(super) fn retarget(&mut self, project_root: PathBuf, project_scope: String) {
        self.project_root = project_root;
        self.project_scope = project_scope;
        self.db_path = None;
        self.dev_ino = None;
        self.conn = None;
    }

    fn resolve_path(&self) -> PathBuf {
        let tasks_dir = self.store_dir.join("tasks");
        if let Some(ws) = workspace_journal(&tasks_dir, &self.project_root) {
            return ws;
        }
        tasks_dir.join(format!("{}.sqlite", self.project_scope))
    }

    fn refresh_masker(&mut self) {
        let vault_path = self.store_dir.join("vault");
        let stamp = file_stamp(&vault_path);
        if stamp == self.vault_stamp {
            return;
        }
        self.vault_stamp = stamp;
        self.masker = stamp.and_then(|_| {
            Vault::open(&vault_path)
                .ok()
                .and_then(|v| v.masker().ok())
        });
    }

    fn apply_mask(&self, val: &mut Value) {
        if let Some(masker) = &self.masker {
            mask_json_value(val, masker);
        }
    }

    /// Validates the private directory + database inode (via `lstat`, never
    /// following symlinks), acquires a shared `flock` on `.sqlite.lock` so
    /// concurrent non-WAL `Journal::open` writers wait cleanly instead of
    /// failing with `SQLITE_BUSY`, and returns `(shared_lock_guard, &Connection)`.
    fn acquire_locked(&mut self) -> Option<(File, &Connection)> {
        let raw_path = self.resolve_path();
        let dir = raw_path.parent()?;
        let dir_meta = fs::symlink_metadata(dir).ok()?;
        if !dir_meta.is_dir() || !is_private_owned(&dir_meta) {
            self.close();
            return None;
        }
        let file_name = raw_path.file_name()?;
        let real_path = dir.canonicalize().ok()?.join(file_name);
        let Ok(db_meta) = fs::symlink_metadata(&real_path) else {
            // Database does not exist or was unlinked; drop any stale handle.
            self.close();
            return None;
        };
        if !db_meta.is_file() || !is_private_owned(&db_meta) {
            self.close();
            return None;
        }

        let lock_path = real_path.with_extension("sqlite.lock");
        let lock = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .mode(0o600)
            .open(&lock_path)
            .ok()?;
        let lock_meta = lock.metadata().ok()?;
        if !lock_meta.is_file() || !is_private_owned(&lock_meta) {
            return None;
        }
        lock.lock_shared().ok()?;

        // Re-check inode after acquiring shared lock in case file was replaced.
        let Ok(cur_meta) = fs::symlink_metadata(&real_path) else {
            self.close();
            return None;
        };
        if !cur_meta.is_file() || !is_private_owned(&cur_meta) {
            self.close();
            return None;
        }
        let cur = (cur_meta.dev(), cur_meta.ino());
        if self.conn.is_none()
            || self.dev_ino != Some(cur)
            || self.db_path.as_deref() != Some(real_path.as_path())
        {
            self.close();
            let conn = Connection::open_with_flags(
                &real_path,
                OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NOFOLLOW,
            )
            .ok()?;
            let _ = conn.busy_timeout(Duration::from_millis(200));
            let _ = conn.execute_batch("PRAGMA query_only=ON;");
            self.db_path = Some(real_path);
            self.dev_ino = Some(cur);
            self.conn = Some(conn);
        }
        Some((lock, self.conn.as_ref()?))
    }

    fn close(&mut self) {
        self.conn = None;
        self.dev_ino = None;
        self.db_path = None;
    }

    pub(super) fn load_detail(&mut self, id: i64) -> Option<(Value, Vec<Value>)> {
        self.refresh_masker();
        let (mut show, mut runs) = {
            let (_lock, conn) = self.acquire_locked()?;
            let issue = conn
                .query_row(
                    "SELECT id,title,state,priority,assignee,revision,duplicate_of,updated_ms
                     FROM issues WHERE id=?1",
                    [id],
                    |r| {
                        Ok(json!({
                            "id": r.get::<_, i64>(0)?,
                            "title": r.get::<_, String>(1)?,
                            "state": r.get::<_, String>(2)?,
                            "priority": r.get::<_, String>(3)?,
                            "assignee": r.get::<_, Option<String>>(4)?,
                            "revision": r.get::<_, i64>(5)?,
                            "duplicate_of": r.get::<_, Option<i64>>(6)?,
                            "updated_ms": r.get::<_, i64>(7)?,
                        }))
                    },
                )
                .optional()
                .ok()??;
            type TicketMetaRow = (
                Option<String>,
                Option<String>,
                Option<i64>,
                Option<i64>,
                Option<i64>,
            );
            let (description, supervisor_id, coin_bounty, bounty_pool_remaining, parent_issue): TicketMetaRow = conn
                .query_row(
                    "SELECT description, supervisor_id, coin_bounty, bounty_pool_remaining, parent_issue
                     FROM todo_tickets WHERE issue=?1",
                    [id],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
                )
                .optional()
                .ok()
                .flatten()
                .unwrap_or_else(|| {
                    let desc = conn
                        .query_row(
                            "SELECT description FROM todo_tickets WHERE issue=?1",
                            [id],
                            |r| r.get(0),
                        )
                        .optional()
                        .ok()
                        .flatten();
                    (desc, None, None, None, None)
                });
            let priority_str = issue["priority"].as_str().unwrap_or("normal");
            let effective_bounty = coin_bounty.unwrap_or_else(|| {
                crate::api::tasks::issues::todo::supervisor_gate::default_priority_bounty(priority_str)
            });

            let mut ev_stmt = conn
                .prepare(
                    "SELECT seq,time_ms,action,state,revision,note,actor,task,related,
                            datetime(time_ms / 1000, 'unixepoch')
                     FROM issue_events WHERE issue=?1 ORDER BY seq",
                )
                .ok()?;
            let mut events = Vec::new();
            let mut latest_investigate: Option<String> = None;
            let mut latest_propose: Option<String> = None;
            let mut latest_verify: Option<String> = None;
            let rows = ev_stmt
                .query_map([id], |r| {
                    Ok((
                        r.get::<_, i64>(0)?,
                        r.get::<_, i64>(1)?,
                        r.get::<_, String>(2)?,
                        r.get::<_, String>(3)?,
                        r.get::<_, i64>(4)?,
                        r.get::<_, Option<String>>(5)?,
                        serde_json::from_str::<Value>(&r.get::<_, String>(6)?)
                            .map_err(|_| rusqlite::Error::InvalidQuery)?,
                        r.get::<_, Option<String>>(7)?,
                        r.get::<_, Option<i64>>(8)?,
                        r.get::<_, String>(9)?,
                    ))
                })
                .ok()?;
            for row in rows {
                let (seq, time_ms, action, state, rev, note, actor, task, related, time_utc) = row.ok()?;
                if action == "investigate" {
                    latest_investigate = note.clone();
                } else if action == "propose" {
                    latest_propose = note.clone();
                } else if action == "verify" {
                    latest_verify = note.clone();
                }
                events.push(json!({
                    "seq": seq,
                    "time_ms": time_ms,
                    "action": action,
                    "state": state,
                    "revision": rev,
                    "note": note,
                    "actor": actor,
                    "task": task,
                    "related": related,
                    "time_utc": time_utc,
                }));
            }

            let mut run_stmt = conn
                .prepare(
                    "SELECT r.run,r.issue,r.revision,r.role,r.agent,r.attempt,r.status,
                            r.started_ms,r.finished_ms,r.workspace,r.execution,r.session,
                            r.output,h.host
                     FROM todo_runs r LEFT JOIN todo_hosts h ON h.run=r.run
                     WHERE r.issue=?1 ORDER BY r.run",
                )
                .ok()?;
            let runs: Vec<Value> = run_stmt
                .query_map([id], |r| {
                    let exec_raw: Option<String> = r.get(10)?;
                    let exec = exec_raw
                        .as_deref()
                        .and_then(|s| serde_json::from_str::<Value>(s).ok())
                        .unwrap_or(Value::Null);
                    let run_id: i64 = r.get(0)?;
                    let iss_id: i64 = r.get(1)?;
                    let host: Option<String> = r.get(13)?;
                    Ok(json!({
                        "run": run_id,
                        "id": iss_id,
                        "issue_id": iss_id,
                        "issue_identifier": format!("BM-{iss_id}"),
                        "revision": r.get::<_, i64>(2)?,
                        "role": r.get::<_, String>(3)?,
                        "agent": r.get::<_, String>(4)?,
                        "attempt": r.get::<_, i64>(5)?,
                        "status": r.get::<_, String>(6)?,
                        "started_ms": r.get::<_, i64>(7)?,
                        "finished_ms": r.get::<_, Option<i64>>(8)?,
                        "workspace": r.get::<_, Option<String>>(9)?,
                        "execution": exec,
                        "session": r.get::<_, Option<String>>(11)?,
                        "output": r.get::<_, Option<String>>(12)?,
                        "worker_host": host.unwrap_or_else(|| "local".into()),
                    }))
                })
                .ok()?
                .flatten()
                .collect();

            let mut show = json!({
                "issue": issue,
                "description": description,
                "supervisor_id": supervisor_id,
                "coin_bounty": effective_bounty,
                "bounty_pool_remaining": bounty_pool_remaining,
                "parent_issue": parent_issue,
                "events": events,
                "latest": {
                    "investigate": latest_investigate,
                    "propose": latest_propose,
                    "verify": latest_verify,
                }
            });
            load_ticket_details(conn, id, &mut show).ok()?;
            (show, runs)
        };
        self.apply_mask(&mut show);
        for run in &mut runs {
            self.apply_mask(run);
        }
        Some((show, runs))
    }

    pub(super) fn search_duplicates(&mut self, query: &str) -> Option<Vec<Value>> {
        self.refresh_masker();
        let mut rows: Vec<Value> = {
            let (_lock, conn) = self.acquire_locked()?;
            let mut stmt = conn
                .prepare(
                    "SELECT i.id,i.title,i.state,i.priority FROM issues i
                     WHERE instr(lower(i.title), lower(?1)) > 0
                        OR EXISTS(SELECT 1 FROM issue_events e
                                  WHERE e.issue=i.id AND instr(lower(e.note), lower(?1)) > 0)
                     ORDER BY i.id LIMIT 5",
                )
                .ok()?;
            let out: Vec<Value> = stmt
                .query_map(params![query], |r| {
                    Ok(json!({
                        "id": r.get::<_, i64>(0)?,
                        "title": r.get::<_, String>(1)?,
                        "state": r.get::<_, String>(2)?,
                        "priority": r.get::<_, String>(3)?,
                    }))
                })
                .ok()?
                .flatten()
                .collect();
            out
        };
        for item in &mut rows {
            self.apply_mask(item);
        }
        Some(rows)
    }

    #[cfg(test)]
    pub(super) fn is_connected(&self) -> bool {
        self.conn.is_some()
    }
}

/// Match the comment and link payloads returned by `todo.show` without reopening
/// the journal for writes. A missing schema falls back to the API worker path.
fn load_ticket_details(conn: &Connection, id: i64, show: &mut Value) -> rusqlite::Result<()> {
    let mut comments = conn.prepare(
        "SELECT c.id,c.body,c.resolved,c.workpad,c.updated_ms,e.actor
         FROM todo_comments c JOIN issue_events e ON e.seq=c.id WHERE c.issue=?1 ORDER BY c.id",
    )?;
    show["comments"] = json!(comments.query_map([id], |r| Ok(json!({
        "id": r.get::<_, i64>(0)?, "body": r.get::<_, String>(1)?,
        "resolved": r.get::<_, bool>(2)?, "workpad": r.get::<_, bool>(3)?,
        "updated_ms": r.get::<_, i64>(4)?,
        "actor": serde_json::from_str::<Value>(&r.get::<_, String>(5)?)
            .map_err(|_| rusqlite::Error::InvalidQuery)?,
    })))?.collect::<rusqlite::Result<Vec<_>>>()?);
    let mut attachments = conn.prepare(
        "SELECT url,title FROM todo_attachments WHERE issue=?1 ORDER BY rowid",
    )?;
    show["attachments"] = json!(attachments.query_map([id], |r| Ok(json!({
        "url": r.get::<_, String>(0)?, "title": r.get::<_, Option<String>>(1)?,
    })))?.collect::<rusqlite::Result<Vec<_>>>()?);
    for (key, sql) in [
        ("related", "SELECT rhs FROM todo_relations WHERE lhs=?1 UNION SELECT lhs FROM todo_relations WHERE rhs=?1"),
        ("blocked_by", "SELECT requires FROM issue_dependencies WHERE issue=?1 ORDER BY requires"),
        ("blocks", "SELECT issue FROM issue_dependencies WHERE requires=?1 ORDER BY issue"),
    ] {
        show[key] = json!(conn.prepare(sql)?.query_map([id], |r| r.get::<_, i64>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?);
    }
    Ok(())
}
