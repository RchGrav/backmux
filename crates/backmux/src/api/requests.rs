//! A durable request ID covers one attempted effect. Publish the marker
//! before dispatch, then publish a small receipt. A crash between the two
//! leaves an unknown outcome and can never cause automatic resubmission.
use super::{
    native::Runner,
    private::{file, persist},
    tasks,
    terminal::transaction::Plan,
    Reply,
};
use crate::events::{DirWatcher, Notification};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File},
    io::{self, Read},
    os::unix::fs::{DirBuilderExt, MetadataExt},
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

pub(super) struct Request {
    id: String,
    action: &'static Value,
    args: Value,
    terminal: Option<Plan>,
    binding: Result<Option<tasks::Binding>, Reply>,
}

fn failed(code: &str, message: &str) -> Reply {
    Reply::fail(code, message, "request")
}
fn unavailable(_: impl std::fmt::Debug) -> Reply {
    failed(
        "request_unavailable",
        "Cannot access the private request store.",
    )
}
fn missing() -> Reply {
    failed(
        "request_missing",
        "No request is available for this ID in the current project and caller scope.",
    )
}
fn identifier(x: &Value) -> Result<&str, Reply> {
    x["id"]
        .as_str()
        .filter(|s| s.len() == 32 && s.bytes().all(|b| matches!(b,b'0'..=b'9'|b'a'..=b'f')))
        .ok_or_else(|| {
            failed(
                "invalid_request",
                "Use 32 lowercase hexadecimal digits for the request ID.",
            )
        })
}

fn read(path: &Path) -> Result<Option<Value>, Reply> {
    match file(path) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(unavailable(e)),
        Ok(f) => serde_json::from_reader(f.take(65536))
            .map(Some)
            .map_err(unavailable),
    }
}

impl super::Config {
    pub(super) fn request_arguments(&self, names: &Value) -> Value {
        let mut specs = json!({});
        for name in names.as_array().unwrap().iter().filter_map(Value::as_str) {
            let Ok(mut description) = self.describe_action(name) else {
                continue;
            };
            let schema = &mut description["inputSchema"];
            let fields = schema["properties"].as_object_mut().unwrap();
            fields.remove("host");
            fields.remove("machine");
            if name == "step" {
                fields.get_mut("observe").unwrap()["properties"]["format"]["enum"] =
                    json!(["text", "json", "ruler"]);
            }
            if name == "process.launch" {
                fields.get_mut("mode").unwrap()["enum"]
                    .as_array_mut()
                    .unwrap()
                    .retain(|mode| match mode.as_str() {
                        Some("pty") => self.allows("detach"),
                        Some("service") => self.allows("server"),
                        _ => true,
                    });
            }
            specs[name] = schema.take();
        }
        specs
    }
}

impl Runner<'_> {
    fn request_store(&self) -> Result<(PathBuf, String), Reply> {
        let config = self.config;
        let cwd = config
            .caller
            .cwd
            .clone()
            .or_else(|| std::env::current_dir().ok())
            .ok_or_else(missing)?;
        let project = crate::project::Project::resolve(&cwd).ok_or_else(missing)?;
        let participant = self.participant()?;
        // The connection ID changes on reconnect. Bind managed callers to
        // the observed execution and outside clients to their host scope.
        let process = (participant["kind"] == "process").then_some(&participant["id"]);
        let scope = json!([
            project.scope,
            config.session_id,
            config.caller.local_account,
            process,
            config.control,
            config.caller.operator,
            config.system_processes,
            config.verbs
        ]);
        let hash = format!("{:x}", Sha256::digest(scope.to_string().as_bytes()));
        let root = config.store_dir.join("requests");
        if !root.is_absolute() {
            return Err(missing());
        }
        fs::DirBuilder::new()
            .mode(0o700)
            .recursive(true)
            .create(&root)
            .map_err(unavailable)?;
        let meta = root.symlink_metadata().map_err(unavailable)?;
        if !meta.is_dir() || meta.uid() != unsafe { libc::geteuid() } || meta.mode() & 0o077 != 0 {
            return Err(missing());
        }
        Ok((root, hash))
    }

    pub(super) fn plan_request(&self, x: &Value) -> Result<Request, Reply> {
        let id = identifier(x)?.to_owned();
        let name = x["method"].as_str().unwrap();
        let args = &x["arguments"];
        let action = self
            .config
            .validate(name, args)
            .map_err(|e| failed("invalid_request", &e.to_string()))?;
        if name == "todo.run" && args["watch"].as_bool().unwrap_or(args["id"].is_null() && args["all"]!=true) {
            return Err(failed(
                "invalid_request",
                "Start a persistent Todo supervisor directly.",
            ));
        }
        if name == "process.launch" {
            let plan: super::launch::LaunchPlan = serde_json::from_value(args.clone())
                .map_err(|_| failed("invalid_request", "Check the launch arguments."))?;
            plan.validate()?;
            let verb = match plan.mode {
                super::launch::LaunchMode::Pty => "detach",
                super::launch::LaunchMode::Service => "server",
                _ => "run",
            };
            if !self.config.allows(verb) {
                return Err(failed("access_denied", "This launch mode is unavailable."));
            }
        }
        let target = args["target"]
            .as_str()
            .or_else(|| args["agent"].as_str())
            .unwrap_or("")
            .trim();
        let nonlocal = ["targets", "cc"]
            .iter()
            .filter_map(|key| args[key].as_array())
            .flatten()
            .filter_map(Value::as_str)
            .any(|target| self.local_processes(target.trim()).is_none());
        if nonlocal
            || args.get("machine").is_some()
            || args.get("host").is_some()
            || target.contains('@')
            || self.local_processes(target).is_none()
            || args["observe"]["format"] == "png"
        {
            return Err(failed(
                "invalid_request",
                "Use a native local operation without PNG capture.",
            ));
        }
        let terminal = if name == "step" {
            let plan = self.local_plan(name, args)?.ok_or_else(|| {
                failed(
                    "invalid_request",
                    "Use a local terminal with an execution reference.",
                )
            })?;
            if plan.target.execution.is_none() || json!(plan.target.execution) != x["execution"] {
                return Err(failed(
                    "run_changed",
                    "Supply the current execution from process.observe.",
                ));
            }
            Some(plan)
        } else {
            if x.get("execution").is_some() {
                return Err(failed("invalid_request", "Only step accepts execution."));
            }
            None
        };
        Ok(Request {
            id,
            action,
            args: args.clone(),
            terminal,
            binding: self.task_binding(name),
        })
    }

    pub(super) fn submit(&self, request: Request) -> Result<Reply, Reply> {
        let Request {
            id,
            action,
            args,
            terminal,
            binding,
        } = request;
        let name = action["name"].as_str().unwrap();
        let (root, scope) = self.request_store()?;
        let intent = json!({"scope":scope,"method":name});
        if self.operation.is_some_and(|op| op.cancelled()) {
            return Err(failed("cancelled", "Request cancelled before submission."));
        }
        File::open(&self.config.store_dir)
            .and_then(|dir| dir.sync_all())
            .map_err(unavailable)?;
        if let Err(e) = persist(&root, &id, intent.to_string().as_bytes()) {
            if e.kind() != io::ErrorKind::AlreadyExists {
                return Err(unavailable(e));
            }
            let mut reply = failed(
                "already_submitted",
                "This ID is reserved. Check request.read before taking further action.",
            );
            reply.body["next"] = json!({"action":"request.read","arguments":{"id":id}});
            return Err(reply);
        }
        let mut runner = Runner { ..*self };
        runner.allow_condition_time(&args);
        let result = match terminal {
            Some(plan) => runner.execute_terminal(plan),
            None => runner.typed(action, &args),
        };
        let mut reply = tasks::finish(binding, name, result.unwrap_or_else(|r| r));
        let evidence = receipt(&reply.body);
        let state = if persist(
            &root,
            &format!("{id}.result"),
            evidence.to_string().as_bytes(),
        )
        .is_ok()
        {
            "finished"
        } else {
            reply.body["request_error"] = unavailable(()).body["error"].take();
            "unknown"
        };
        reply.body["request"] = json!({"id":id,"state":state,"method":name});
        Ok(reply)
    }

    pub(super) fn read_request(&self, x: &Value) -> Result<Reply, Reply> {
        let id = identifier(x)?;
        let (root, scope) = self.request_store()?;
        let ms = x["wait_ms"].as_u64().unwrap_or(0);
        let deadline = Instant::now() + Duration::from_millis(ms);
        let mut watch = if ms > 0 {
            let directory = DirWatcher::database(&root).map_err(unavailable)?;
            let cancel = Notification::new().map_err(unavailable)?;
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
                return Err(failed("cancelled", "Request read cancelled."));
            }
            let mut outcome = Err(missing());
            if let Some(marker) = read(&root.join(id))? {
                let method = marker["method"].as_str().ok_or_else(missing)?;
                if marker["scope"] != scope || self.config.action(method).is_err() {
                    return Err(missing());
                }
                let mut data = json!({"id":id,"method":method,"state":"unknown"});
                if let Some(result) = read(&root.join(format!("{id}.result")))? {
                    data["state"] = json!("finished");
                    data["result"] = result;
                    if let Some(mask) = self.masker {
                        crate::vault::mask::mask_json_value(&mut data, mask);
                    }
                    return Ok(Reply::ok(data));
                }
                outcome = Ok(Reply::ok(data));
            }
            let Some((directory, cancel)) = &mut watch else {
                return outcome;
            };
            if Instant::now() >= deadline {
                return outcome;
            }
            cancel
                .wait_with(Some(directory), Some(deadline))
                .map_err(unavailable)?;
            directory.drain();
        }
    }
}

fn receipt(body: &Value) -> Value {
    let mut result = json!({"status":body["status"],"data":{}});
    if let Some(task) = body.get("task") {
        result["task"] = task.clone();
    }
    if let Some(err) = body.get("error") {
        result["error"] = json!({"code":err["code"],"phase":err["phase"]});
    }
    let data = &body["data"];
    for key in [
        "execution",
        "process",
        "target",
        "run_id",
        "mode",
        "broker",
        "records_exit",
        "auto_remove",
        "before_seq",
        "after_seq",
        "condition",
        "exit_code",
        "mouse_clamped",
    ] {
        if let Some(value) = data.get(key) {
            result["data"][key] = value.clone();
        }
    }
    if let Some(id) = data["issue"]["id"].as_i64() {
        result["data"]["issue"] = json!({"id":id,"revision":data["issue"]["revision"]});
        result["data"]["event"] = data["event"].clone();
    }
    for key in [
        "supervisor",
        "attempts",
        "handoff",
        "failed",
        "stopped",
        "queued",
        "stop_requested",
        "workspace",
        "revision",
        "roots",
    ] {
        if let Some(value) = data.get(key) {
            result["data"][key] = value.clone();
        }
    }
    super::collaboration::delivery_evidence(data, &mut result["data"]);
    result
}
