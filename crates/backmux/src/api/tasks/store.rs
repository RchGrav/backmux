//! One private database per local history scope. A selection interval runs
//! from a task.select event to its paired task.leave event. Sequence numbers
//! order transitions even when the wall clock moves backwards.
mod handoffs;
use super::super::Reply;
use rusqlite::{params, Connection, OpenFlags, OptionalExtension};
use serde_json::{json, Value};
use std::{
    fs::{self, File, OpenOptions},
    os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt},
    path::Path,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

const INIT: &str = "
CREATE TABLE IF NOT EXISTS tasks (
  seq INTEGER PRIMARY KEY, id TEXT UNIQUE NOT NULL, title TEXT NOT NULL,
  created_ms INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS events (
  seq INTEGER PRIMARY KEY, task TEXT NOT NULL REFERENCES tasks(id),
  participant TEXT NOT NULL, time_ms INTEGER NOT NULL,
  action TEXT NOT NULL, detail TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS by_task ON events(task,seq);
CREATE TABLE IF NOT EXISTS selected (
  participant TEXT PRIMARY KEY, task TEXT NOT NULL REFERENCES tasks(id),
  since INTEGER NOT NULL REFERENCES events(seq)
);";

fn failure(_: impl std::fmt::Debug) -> Reply {
    Reply::fail(
        "task_store",
        "Cannot access the private project task database.",
        "task",
    )
}

pub(super) fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as i64
}

pub(super) struct Journal {
    pub(super) db: Connection,
    _lock: Option<File>,
}

impl Journal {
    pub fn open(path: &Path, create: bool) -> Result<Self, Reply> {
        if !create && !path.try_exists().map_err(failure)? {
            let db = Connection::open_in_memory().map_err(failure)?;
            db.execute_batch(INIT).map_err(failure)?;
            return Ok(Self { db, _lock: None });
        }
        let dir = path.parent().ok_or_else(|| failure(()))?;
        if create {
            fs::DirBuilder::new()
                .recursive(true)
                .mode(0o700)
                .create(dir)
                .map_err(failure)?;
        }
        let meta = dir.symlink_metadata().map_err(failure)?;
        if !meta.is_dir() || meta.uid() != unsafe { libc::geteuid() } || meta.mode() & 0o077 != 0 {
            return Err(failure(()));
        }
        // Resolve OS ancestor symlinks (e.g., macOS /var -> /private/var) after
        // verifying `dir` itself is a real private directory, without following
        // the database or lock filename.
        let file_name = path.file_name().ok_or_else(|| failure(()))?;
        let real_path = dir.canonicalize().map_err(failure)?.join(file_name);
        // On BSD/macOS (XNU), flock(2) and SQLite's fcntl(2) byte-range locks
        // share the same vnode lock table, so holding flock on the .sqlite file
        // itself blocks SQLite's own write locks with SQLITE_BUSY. Hold flock on
        // a private sibling .sqlite.lock file and drop the pre-check handle
        // before SQLite opens the database file.
        let lock_path = real_path.with_extension("sqlite.lock");
        let lock = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .mode(0o600)
            .open(&lock_path)
            .map_err(failure)?;
        let lock_meta = lock.metadata().map_err(failure)?;
        if !lock_meta.is_file()
            || lock_meta.uid() != unsafe { libc::geteuid() }
            || lock_meta.mode() & 0o077 != 0
        {
            return Err(failure(()));
        }
        // No SQLite busy retries. Block on the file lock outside transactions.
        lock.lock().map_err(failure)?;
        let db_file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(create)
            .truncate(false)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .mode(0o600)
            .open(&real_path)
            .map_err(failure)?;
        let meta = db_file.metadata().map_err(failure)?;
        if !meta.is_file() || meta.uid() != unsafe { libc::geteuid() } || meta.mode() & 0o077 != 0 {
            return Err(failure(()));
        }
        let empty = meta.len() == 0;
        drop(db_file);
        let db = Connection::open_with_flags(
            &real_path,
            OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NOFOLLOW,
        )
        .map_err(failure)?;
        db.busy_timeout(Duration::ZERO).map_err(failure)?;
        db.execute_batch("PRAGMA foreign_keys=ON; PRAGMA trusted_schema=OFF;")
            .map_err(failure)?;
        if create || empty {
            db.execute_batch(INIT).map_err(failure)?;
        }
        Ok(Self {
            db,
            _lock: Some(lock),
        })
    }

    pub(super) fn is_persistent(&self) -> bool {
        self._lock.is_some()
    }

    pub fn transaction<T>(&self, body: impl FnOnce() -> Result<T, Reply>) -> Result<T, Reply> {
        let tx = self.db.unchecked_transaction().map_err(failure)?;
        let data = body()?;
        tx.commit().map_err(failure)?;
        Ok(data)
    }

    pub fn create(&self, title: &str) -> Result<Value, Reply> {
        let id = format!("{:032x}", rand::random::<u128>());
        self.db
            .execute(
                "INSERT INTO tasks(id,title,created_ms) VALUES(?1,?2,?3)",
                params![id, title, now()],
            )
            .map_err(failure)?;
        self.task(&id)
    }

    pub fn task(&self, id: &str) -> Result<Value, Reply> {
        self.db
            .query_row(
                "SELECT seq,id,title,created_ms FROM tasks WHERE id=?1",
                [id],
                task_row,
            )
            .optional()
            .map_err(failure)?
            .ok_or_else(|| Reply::fail("task_not_found", "No such task in this project.", "task"))
    }

    pub fn current(&self, participant: &str) -> Result<Option<(String, i64)>, Reply> {
        self.db
            .query_row(
                "SELECT task,since FROM selected WHERE participant=?1",
                [participant],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()
            .map_err(failure)
    }

    pub fn event(
        &self,
        task: &str,
        actor: &str,
        action: &str,
        detail: &Value,
    ) -> Result<i64, Reply> {
        self.db
            .execute(
                "INSERT INTO events(task,participant,time_ms,action,detail) VALUES(?1,?2,?3,?4,?5)",
                params![task, actor, now(), action, detail.to_string()],
            )
            .map_err(failure)?;
        Ok(self.db.last_insert_rowid())
    }

    pub fn select(&self, participant: &Value, task: &str, leave: bool) -> Result<(), Reply> {
        let actor = participant["id"].as_str().unwrap();
        let current = self.current(actor)?;
        let same = current.as_ref().is_some_and(|(id, _)| id == task);
        if leave && !same {
            return Err(Reply::fail(
                "task_changed",
                "The selected task has changed. Check task.current.",
                "task.leave",
            ));
        }
        if same && !leave {
            return Ok(());
        }
        if let Some((id, since)) = current {
            self.event(&id, actor, "task.leave", &json!({"since":since}))?;
            self.db
                .execute("DELETE FROM selected WHERE participant=?1", [actor])
                .map_err(failure)?;
        }
        if !leave {
            let since = self.event(task, actor, "task.select", participant)?;
            self.db
                .execute(
                    "INSERT INTO selected(participant,task,since) VALUES(?1,?2,?3)",
                    params![actor, task, since],
                )
                .map_err(failure)?;
        }
        Ok(())
    }

    pub fn sources(&self, task: &str) -> Result<Vec<String>, Reply> {
        self.task(task)?;
        let mut query = self
            .db
            .prepare(
                "SELECT DISTINCT json_extract(detail,'$.session') FROM events
             WHERE task=?1 AND json_type(detail,'$.session')='text'",
            )
            .map_err(failure)?;
        let mut result = query
            .query_map([task], |r| r.get::<_, String>(0))
            .map_err(failure)?
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(failure)?;
        // A process can have multiple executions and several conversations.
        // These IDs identify related sources, never a per-line author.
        let mut query = self
            .db
            .prepare(
                "SELECT DISTINCT json_extract(detail,'$.execution.process')
            FROM events WHERE task=?1 AND json_type(detail,'$.execution.process')='text'",
            )
            .map_err(failure)?;
        for row in query
            .query_map([task], |r| r.get::<_, String>(0))
            .map_err(failure)?
        {
            result.push(format!("process:{}", row.map_err(failure)?));
        }
        Ok(result)
    }

    pub fn page(&self, task: Option<&str>, args: &Value) -> Result<Value, Reply> {
        let cursor = args["after"].as_i64().unwrap_or(0);
        let limit = args["limit"].as_i64().unwrap_or(20);
        let handoff = args["handoff"].as_i64();
        if let Some(seq) = handoff {
            let valid = self
                .db
                .query_row(
                    "SELECT EXISTS(SELECT 1 FROM events WHERE seq=?1 AND task=?2
                  AND action='agent.delegate' AND json_extract(detail,'$.status')='ok'
                  AND json_type(detail,'$.delivery.id')='text'
                  AND json_type(detail,'$.delivery.store')='text'
                  AND json_type(detail,'$.delivery.process')='text')",
                    params![seq, task],
                    |row| row.get::<_, bool>(0),
                )
                .map_err(failure)?;
            if !valid {
                return Err(Reply::fail(
                    "handoff_missing",
                    "Choose a delegation with a process receipt in this task.",
                    "task.activity",
                ));
            }
        }
        let (field, query, decode): (_, _, fn(&rusqlite::Row<'_>) -> rusqlite::Result<Value>) =
            if task.is_some() {
                ("events","SELECT seq,time_ms,participant,action,detail FROM events WHERE task=?3 AND seq>?1
                    AND (?4 IS NULL OR (action='task.respond' AND json_extract(detail,'$.handoff')=?4))
                    ORDER BY seq LIMIT ?2",event_row)
            } else {
                ("tasks","SELECT seq,id,title,created_ms FROM tasks WHERE seq>?1 AND ?3 IS NULL AND ?4 IS NULL ORDER BY seq LIMIT ?2",task_row)
            };
        let mut statement = self.db.prepare(query).map_err(failure)?;
        let mut rows = statement
            .query_map(params![cursor, limit + 1, task, handoff], decode)
            .map_err(failure)?
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(failure)?;
        let more = rows.len() > limit as usize;
        rows.truncate(limit as usize);
        if let Some(task) = task {
            self.correlate(task, &mut rows)?;
        }
        let next = more.then(|| rows.last().unwrap()["seq"].clone());
        Ok(json!({(field):rows,"next":next}))
    }
}

fn task_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<Value> {
    Ok(
        json!({"seq":row.get::<_,i64>(0)?,"id":row.get::<_,String>(1)?,"title":row.get::<_,String>(2)?,"created_ms":row.get::<_,i64>(3)?}),
    )
}
fn event_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<Value> {
    let text = row.get::<_, String>(4)?;
    let detail = serde_json::from_str::<Value>(&text).map_err(|_| rusqlite::Error::InvalidQuery)?;
    Ok(
        json!({"seq":row.get::<_,i64>(0)?,"time_ms":row.get::<_,i64>(1)?,"participant":row.get::<_,String>(2)?,"action":row.get::<_,String>(3)?,"detail":detail}),
    )
}
