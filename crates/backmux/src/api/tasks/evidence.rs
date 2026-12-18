//! Narrow history only after the project catalog has checked membership.
use super::{
    super::{native::Runner, OccurrenceRef, Reply},
    Journal,
};
use serde_json::{json, Value};
use std::collections::HashSet;

impl Runner<'_> {
    pub(in crate::api) fn task_sources(&self, task: &str) -> Result<HashSet<String>, Reply> {
        let db = Journal::open(&self.task_path()?, false)?;
        Ok(db.sources(task)?.into_iter().collect())
    }

    pub(super) fn link(&self, x: &Value, actor: &str) -> Result<Reply, Reply> {
        let task = x["task"].as_str().unwrap();
        let session = x["session"].as_str().unwrap();
        let invalid = || {
            Reply::fail("invalid_source","Use a local history session in this project and an occurrence from that recording.","task.link")
        };
        let path = self.task_path()?;
        Journal::open(&path, false)?.task(task)?;
        let page = self.history("history.list", &json!({"source":"local","session":session}))?;
        if page.body["data"]["sessions"][0]["id"] != session {
            return Err(invalid());
        }
        let mut detail = json!({"session":session});
        if let Some(occurrence) = x["occurrence"].as_str() {
            let reference = occurrence.parse::<OccurrenceRef>().map_err(|_| invalid())?;
            if Some(reference.recording.process.id()) != session.strip_prefix("terminal:") {
                return Err(invalid());
            }
            self.reconstruct(&json!({"occurrence":occurrence}))?;
            detail["occurrence"] = json!(reference);
        }
        let db = Journal::open(&path, false)?;
        db.task(task)?;
        if self
            .operation
            .is_some_and(|op| !op.admit_effect("task.link"))
        {
            return Err(Reply::fail("cancelled", "Link cancelled.", "task.link"));
        }
        let seq = db.event(task, actor, "task.link", &detail)?;
        Ok(Reply::ok(json!({"task":task,"event":seq,"source":detail})))
    }
}
