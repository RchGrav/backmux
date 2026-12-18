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

    /// Native callers return a launch receipt directly. Capture only the
    /// identity fields, before a caller can discard the receipt or its output.
    /// The typed dispatcher already binds its own requests at submission.
    pub(in crate::api) fn native_launch<T>(
        &self,
        name: &str,
        run: impl FnOnce() -> Result<T, Reply>,
        evidence: impl FnOnce(&T) -> Reply,
    ) -> Result<T, Reply> {
        let binding = self.task_binding(name);
        if matches!(binding, Ok(None)) {
            return run();
        }
        match run() {
            Err(error) => Err(finish(binding, name, error)),
            Ok(receipt) => {
                let result = finish(binding, name, evidence(&receipt));
                if result.body.get("task_error").is_some() {
                    // A published execution must never look like a failed launch.
                    use std::io::Write;
                    let _ = writeln!(
                        std::io::stderr(),
                        "backmux: warning: Backmux could not record the launch in task activity."
                    );
                }
                Ok(receipt)
            }
        }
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

#[test]
fn native_launch_uses_the_original_participant_and_omits_output() {
    let home = tempfile::tempdir().unwrap();
    let config = crate::api::Config {
        store_dir: home.path().to_owned(),
        caller: crate::api::CallerScope {
            cwd: Some(home.path().to_owned()),
            ..Default::default()
        },
        ..Default::default()
    };
    let runner = Runner::new(&config, None);
    let selected = runner
        .task(
            "task.create",
            &json!({"title":"Run a native command","select":true}),
        )
        .unwrap();
    let task = &selected.body["data"]["task"]["id"];
    let started = json!({"execution":{"process":"123456789abc"},"stdout":"private output"});
    let returned = runner
        .native_launch(
            "process.launch",
            || {
                runner.task("task.leave", &json!({"task":task}))?;
                Ok(started.clone())
            },
            |data| Reply::ok(data.clone()),
        )
        .unwrap();
    assert_eq!(returned, started);
    let activity = runner
        .task("task.activity", &json!({"task":task}))
        .unwrap()
        .body;
    let events = activity["data"]["events"].as_array().unwrap();
    assert_eq!(events.len(), 4);
    assert_eq!(events[2]["action"], "task.leave");
    assert_eq!(events[3]["detail"]["since"], events[1]["seq"]);
    assert_eq!(events[3]["detail"]["execution"], started["execution"]);
    assert!(!activity.to_string().contains("private output"));
}
