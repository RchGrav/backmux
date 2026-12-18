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
    session: Option<String>,
}

fn placement(name: &str) -> bool {
    matches!(
        name,
        "pane.open" | "shell.open" | "interface.open" | "viewer.open"
    )
}

impl Runner<'_> {
    pub(in crate::api) fn task_binding(&self, name: &str) -> Result<Option<Binding>, Reply> {
        let supported = placement(name)
            || matches!(
                name,
                "process.launch"
                    | "step"
                    | "process.start"
                    | "process.restart"
                    | "process.recall"
                    | "record.launch"
                    | "record.relaunch"
                    | "message.send"
                    | "agent.delegate"
                    | "agent.start"
                    | "agent.prompt"
                    | "agent.steer"
            );
        if !supported || !self.config.store_dir.join("tasks").is_dir() {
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
                session: None,
            }))
    }

    pub(in crate::api) fn with_task(
        &self,
        action: &Value,
        args: &Value,
        binding: Result<Option<Binding>, Reply>,
    ) -> Result<Reply, Reply> {
        let reply = self.typed(action, args).unwrap_or_else(|r| r);
        Ok(finish(binding, action["name"].as_str().unwrap(), reply))
    }

    pub(in crate::api) fn bind_turn(
        &self,
        name: &str,
        broker: &str,
        session: &Value,
    ) -> Result<Option<Binding>, Reply> {
        let mut binding = self.task_binding(name)?;
        if let Some(active) = binding.as_mut() {
            active.session = super::super::agent_history::current_source(
                &self.config.store_dir,
                broker,
                session,
            );
        }
        Ok(binding)
    }
}

pub(in crate::api) fn finish(
    binding: Result<Option<Binding>, Reply>,
    name: &str,
    mut reply: Reply,
) -> Reply {
    // A view of a running process can belong to a different task. Attribute
    // only a confirmed launch, including one followed by a placement error.
    if placement(name) && reply.body["data"]["launched"] != true {
        return reply;
    }
    match binding {
        Ok(None) => {}
        Err(error) => reply.body["task_error"] = error.body["error"].clone(),
        Ok(Some(b)) => {
            reply.body["task"] = json!({"id":b.task,"since":b.since});
            match b.record(name, &reply.body) {
                Ok(seq) => reply.body["task"]["event"] = json!(seq),
                Err(error) => reply.body["task_error"] = error.body["error"].clone(),
            }
        }
    }
    reply
}

impl Binding {
    fn record(&self, name: &str, body: &Value) -> Result<i64, Reply> {
        let data = &body["data"];
        // Keep stable references only. A launch may have succeeded even
        // when the following delivery failed. Never copy prompts or argv.
        let mut detail = json!({"since":self.since,"status":body["status"]});
        if placement(name) {
            detail["opened"] = data["opened"].clone();
        }
        if let Some(source) = &self.session {
            detail["session"] = json!(source);
        }
        if let Some(code) = body["error"].get("code") {
            detail["error"] = code.clone();
        }
        if let Some(execution) = data.get("execution").filter(|e| e.is_object()) {
            detail["execution"] = execution.clone();
        }
        if let Some(broker) = data.get("broker").filter(|s| s.is_string()) {
            detail["broker"] = broker.clone();
        }
        super::super::collaboration::delivery_evidence(data, &mut detail);
        Journal::open(&self.path, false)?.event(&self.task, &self.participant, name, &detail)
    }
}
