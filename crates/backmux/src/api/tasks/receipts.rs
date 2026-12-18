//! Capture the selection at submission. No database lock spans a launch,
//! message delivery or wait. A failed journal write never retries an effect.
use super::{
    super::{native::Runner, Reply},
    Journal,
};
use serde_json::{json, Value};
use std::path::PathBuf;

pub(in crate::api) struct Binding {
    path: PathBuf,
    participant: String,
    task: String,
    since: i64,
}

impl Runner<'_> {
    pub(in crate::api) fn task_binding(&self, name: &str) -> Result<Option<Binding>, Reply> {
        if !matches!(
            name,
            "process.launch"
                | "process.start"
                | "process.restart"
                | "process.recall"
                | "record.launch"
                | "record.relaunch"
                | "message.send"
                | "agent.delegate"
                | "agent.start"
        ) || !self.config.store_dir.join("tasks").is_dir()
        {
            return Ok(None);
        }
        let path = self.task_path()?;
        if !path.exists() {
            return Ok(None);
        }
        let participant = self.participant()?["id"].as_str().unwrap().to_owned();
        Ok(Journal::open(&path, false)?
            .current(&participant)?
            .map(|(task, since)| Binding {
                path,
                participant,
                task,
                since,
            }))
    }

    pub(in crate::api) fn with_task(
        &self,
        action: &Value,
        args: &Value,
        binding: Result<Option<Binding>, Reply>,
    ) -> Result<Reply, Reply> {
        let mut reply = self.typed(action, args).unwrap_or_else(|r| r);
        match binding {
            Ok(None) => {}
            Err(error) => reply.body["task_error"] = error.body["error"].clone(),
            Ok(Some(b)) => {
                let name = action["name"].as_str().unwrap();
                reply.body["task"] = json!({"id":b.task,"since":b.since});
                match b.record(name, &reply.body) {
                    Ok(seq) => reply.body["task"]["event"] = json!(seq),
                    Err(error) => reply.body["task_error"] = error.body["error"].clone(),
                }
            }
        }
        Ok(reply)
    }
}

impl Binding {
    fn record(&self, name: &str, body: &Value) -> Result<i64, Reply> {
        let data = &body["data"];
        // Keep stable references only. A launch may have succeeded even
        // when the following delivery failed. Never copy prompts or argv.
        let mut detail = json!({"since":self.since,"status":body["status"]});
        if let Some(code) = body["error"].get("code") {
            detail["error"] = code.clone();
        }
        if let Some(execution) = data.get("execution").filter(|e| e.is_object()) {
            detail["execution"] = execution.clone();
        }
        if let Some(broker) = data.get("broker").filter(|s| s.is_string()) {
            detail["broker"] = broker.clone();
        }
        if let Some(delivery) = data.get("delivery").filter(|d| d.is_object()) {
            let mut receipt = json!({});
            for key in ["status", "process", "store", "id"] {
                if let Some(value) = delivery.get(key) {
                    receipt[key] = value.clone();
                }
            }
            detail["delivery"] = receipt;
        }
        Journal::open(&self.path, false)?.event(&self.task, &self.participant, name, &detail)
    }
}
