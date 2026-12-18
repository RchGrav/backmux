//! Block on the SQLite journal directory or cancellation. A committing
//! writer holds the database lock until the transaction is visible.
use super::{
    super::{native::Runner, Reply},
    Journal,
};
use crate::events::{DirWatcher, Notification};
use serde_json::Value;
use std::{
    path::Path,
    time::{Duration, Instant},
};

impl Runner<'_> {
    pub(super) fn activity(&self, path: &Path, name: &str, args: &Value) -> Result<Value, Reply> {
        let ms = args["wait_ms"].as_u64().unwrap_or(0);
        let inbox = name == "task.inbox";
        let recipient = if inbox {
            Some(self.recipient(name)?)
        } else {
            None
        };
        // The first delegation can create the first task. Establish the
        // private database directory before watching for its first event.
        if inbox && ms > 0 && !path.exists() {
            drop(Journal::open(path, true)?);
        }
        let deadline = Instant::now() + Duration::from_millis(ms);
        let failed = |_| {
            Reply::fail(
                "watch_failed",
                "Cannot watch the project task database.",
                name,
            )
        };
        let mut watch = if ms > 0 && path.exists() {
            let directory = DirWatcher::database(path.parent().unwrap()).map_err(failed)?;
            let cancel = Notification::new().map_err(failed)?;
            if let Some(op) = self.operation {
                let sender = cancel.sender();
                op.on_cancel(move || sender.wake());
            }
            Some((directory, cancel))
        } else {
            None
        };
        loop {
            if self.operation.is_some_and(|op| op.cancelled()) {
                return Err(Reply::fail(
                    "cancelled",
                    "Task activity read cancelled.",
                    name,
                ));
            }
            let db = Journal::open(path, false)?;
            let page = if let Some(actor) = &recipient {
                db.inbox(actor, args)?
            } else {
                let id = args["task"].as_str().unwrap();
                let info = db.task(id)?;
                let mut page = db.page(Some(id), args)?;
                page["task"] = info;
                page
            };
            drop(db);
            let Some((directory, cancel)) = &mut watch else {
                return Ok(page);
            };
            if !page["events"].as_array().unwrap().is_empty() || Instant::now() >= deadline {
                return Ok(page);
            }
            cancel
                .wait_with(Some(directory), Some(deadline))
                .map_err(failed)?;
            directory.drain();
        }
    }
}
