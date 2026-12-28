//! Persistent read-only SQLite connection used by `TodoWorker` for fast,
//! lock-free detail (`todo.show` + `todo.runs`) and duplicate lookups without
//! reopening the database on every Up/Down scroll.

use rusqlite::{params, Connection, OpenFlags, OptionalExtension};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::time::Duration;

pub(super) struct RoDb {
    path: PathBuf,
    dev_ino: Option<(u64, u64)>,
    conn: Option<Connection>,
}

impl RoDb {
    pub(super) fn new(store_dir: &Path, project_scope: &str) -> Self {
        let path = store_dir
            .join("tasks")
            .join(format!("{project_scope}.sqlite"));
        Self {
            path,
            dev_ino: None,
            conn: None,
        }
    }

    fn connection(&mut self) -> Option<&Connection> {
        use std::os::unix::fs::MetadataExt;
        let meta = std::fs::metadata(&self.path).ok()?;
        let cur = (meta.dev(), meta.ino());
        if self.conn.is_none() || self.dev_ino != Some(cur) {
            self.conn = None;
            let conn = Connection::open_with_flags(
                &self.path,
                OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NOFOLLOW,
            )
            .ok()?;
            let _ = conn.busy_timeout(Duration::from_millis(200));
            let _ = conn.execute_batch("PRAGMA query_only=ON;");
            self.conn = Some(conn);
            self.dev_ino = Some(cur);
        }
        self.conn.as_ref()
    }

    pub(super) fn load_detail(&mut self, id: i64) -> Option<(Value, Vec<Value>)> {
        let conn = self.connection()?;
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
        let description: Option<String> = conn
            .query_row(
                "SELECT description FROM todo_tickets WHERE issue=?1",
                [id],
                |r| r.get(0),
            )
            .optional()
            .ok()
            .flatten();

        let mut ev_stmt = conn
            .prepare(
                "SELECT seq,time_ms,action,state,revision,note
                 FROM issue_events WHERE issue=?1 ORDER BY seq",
            )
            .ok()?;
        let mut events = Vec::new();
        let mut latest_investigate: Option<String> = None;
        let mut latest_propose: Option<String> = None;
        let rows = ev_stmt
            .query_map([id], |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, i64>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, i64>(4)?,
                    r.get::<_, Option<String>>(5)?,
                ))
            })
            .ok()?;
        for row in rows.flatten() {
            let (seq, time_ms, action, state, rev, note) = row;
            if action == "investigate" {
                latest_investigate = note.clone();
            } else if action == "propose" {
                latest_propose = note.clone();
            }
            events.push(json!({
                "seq": seq,
                "time_ms": time_ms,
                "action": action,
                "state": state,
                "revision": rev,
                "note": note,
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

        let show = json!({
            "issue": issue,
            "description": description,
            "events": events,
            "latest": {
                "investigate": latest_investigate,
                "propose": latest_propose,
            }
        });
        Some((show, runs))
    }

    pub(super) fn search_duplicates(&mut self, query: &str) -> Option<Vec<Value>> {
        let conn = self.connection()?;
        let escaped = query
            .to_ascii_lowercase()
            .replace('\\', "\\\\")
            .replace('%', "\\%")
            .replace('_', "\\_");
        let pattern = format!("%{escaped}%");
        let mut stmt = conn
            .prepare(
                "SELECT id,title,state,priority FROM issues
                 WHERE lower(title) LIKE ?1 ESCAPE '\\'
                 ORDER BY id DESC LIMIT 5",
            )
            .ok()?;
        let rows = stmt
            .query_map(params![pattern], |r| {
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
        Some(rows)
    }
}
