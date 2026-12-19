//! Keep the native command client's broker attachments together. Provider
//! requests and broker replies must never block the terminal event loop.
mod history;
mod logs;
mod machines;
mod sessions;
mod tasks;

use super::{
    agent_pane::AgentPane,
    commands::TranscriptEntry as Entry,
    format_ui::{price, sanitize_agent_text as clean},
    wakeup::WakeSender,
};
use crate::{
    api::{Application, OperationHandle},
    bmux::operations::{parse, Request},
};
use serde_json::Value;
use std::sync::mpsc::{channel, Receiver, Sender, TryRecvError};

// Enqueued updates own the cancellation guard until the UI receives them.
// Closing the interface before it reads an update must also cancel the job.
struct Running(OperationHandle);

impl Drop for Running {
    fn drop(&mut self) {
        self.0.cancel();
    }
}

enum Update {
    Running(Running),
    Finished(Vec<Entry>, Option<Request>),
}

struct Job {
    request: Request,
    verb: String,
    updates: Sender<Update>,
    wake: Option<WakeSender>,
}

impl Job {
    fn send(&self, update: Update) {
        if self.updates.send(update).is_err() {
            return;
        }
        if let Some(w) = &self.wake {
            w.wake();
        }
    }

    fn execute(&mut self, app: &mut Application) -> Result<Value, String> {
        let method = self.request.method.as_str();
        let params = self.request.params.clone();
        if !matches!(
            method,
            "compatibility.test"
                | "sessions.prompt"
                | "sessions.steer"
                | "history.list"
                | "history.search"
                | "logs.search"
                | "logs.read"
                | "wait"
                | "request.submit"
                | "request.read"
                | "task.inbox"
                | "task.activity"
                | "script.run"
                | "script.resume"
                | "history.read"
                | "history.context"
                | "remote.check"
                | "remote.link"
        ) {
            return app.call(method, params);
        }
        let mut reply = app.client_dispatch(method, params, true)?;
        if reply.body["status"] == "accepted" {
            if let Some(id) = reply.body["data"]["id"].as_str() {
                let op = app.actions()?.operation(id).map_err(|e| e.to_string())?;
                self.send(Update::Running(Running(op.clone())));
                reply = op.wait().map_err(|e| e.to_string())?;
            }
        }
        if method == "compatibility.test" && reply.body["status"] == "ok" {
            return Ok(reply.body["data"].take());
        }
        Ok(reply.body)
    }

    fn run(mut self, app: &mut Application) {
        let mut next = None;
        let entries = match self.execute(app) {
            Ok(value) => {
                let method = &self.request.method;
                let mut entries = display(&self.verb, method, &value);
                next = history::continuation(&self.request, &value)
                    .or_else(|| logs::continuation(&self.request, &value))
                    .or_else(|| tasks::continuation(&self.request, &value))
                    .or_else(|| sessions::continuation(method, &value));
                if next.is_some() {
                    entries.push(Entry::Dim("Next page · /api next".into()));
                }
                entries
            }
            Err(detail) => vec![Entry::Notice(clean(&format!(
                "{} failed. {detail}",
                self.verb
            )))],
        };
        self.send(Update::Finished(entries, next));
    }
}

#[derive(Default)]
pub(super) struct Client {
    worker: Option<Sender<Job>>,
    pending: Option<Receiver<Update>>,
    operation: Option<Running>,
    next: Option<Request>,
    pub(super) status: Option<String>,
}

impl Client {
    pub(super) fn cancel(&mut self) -> Option<Vec<Entry>> {
        drop(self.operation.take()?);
        self.status = Some("Cancelling /api…".into());
        Some(vec![Entry::Dim("Cancellation requested for /api.".into())])
    }

    pub(super) fn drain(&mut self) -> Option<Vec<Entry>> {
        let mut dirty = false;
        let rx = self.pending.as_ref()?;
        loop {
            match rx.try_recv() {
                Ok(Update::Running(operation)) => {
                    self.operation = Some(operation);
                    self.status = Some("Running /api · Esc Cancel".into());
                    dirty = true;
                }
                Ok(Update::Finished(done, next)) => {
                    self.next = next;
                    self.operation = None;
                    self.status = None;
                    self.pending = None;
                    return Some(done);
                }
                Err(TryRecvError::Empty) => return dirty.then(Vec::new),
                Err(TryRecvError::Disconnected) => {
                    *self = Self::default();
                    return Some(vec![Entry::Notice(
                        "The local API client stopped. Check the operation before retrying.".into(),
                    )]);
                }
            }
        }
    }
}

impl AgentPane {
    pub(super) fn run_application(&mut self, args: Vec<String>) -> Result<(), String> {
        if self.local.pending.is_some() {
            return Err("Wait for the previous local API request to finish.".into());
        }
        let request = if args == ["api", "next"] {
            self.local
                .next
                .take()
                .ok_or("No next page.")?
        } else {
            parse(&args).map_err(|e| clean(&e))?
        };
        let Some(store) = self.store.clone() else {
            return Err("The Backmux state directory is unavailable.".into());
        };
        if self.local.worker.is_none() {
            let (tx, rx) = channel::<Job>();
            let worker = std::thread::Builder::new()
                .name("backmux-api".into())
                .spawn(move || {
                    let mut app = Application::local_client(store);
                    while let Ok(job) = rx.recv() {
                        job.run(&mut app);
                    }
                });
            if let Err(e) = worker {
                return Err(format!("Cannot start the local API client. {e}"));
            }
            self.local.worker = Some(tx);
        }
        let (tx, rx) = channel();
        let label = clean(&request.method);
        let job = Job {
            request,
            verb: args[0].clone(),
            updates: tx,
            wake: self.wake.clone(),
        };
        if self.local.worker.as_ref().unwrap().send(job).is_err() {
            self.local.worker = None;
            return Err("The local API client stopped. Submit the command again.".into());
        }
        self.local.pending = Some(rx);
        self.local.status = Some(format!("Running {label}…"));
        Ok(())
    }
}

fn text(v: &Value) -> String {
    clean(v.as_str().unwrap_or("—")).replace('\n', " ")
}

fn type_hint(field: &Value) -> String {
    if let Some(values) = field["enum"].as_array() {
        return values
            .iter()
            .filter_map(Value::as_str)
            .collect::<Vec<_>>()
            .join(" or ");
    }
    if let Some(options) = field["anyOf"].as_array().or_else(|| field["oneOf"].as_array()) {
        return options
            .iter()
            .map(type_hint)
            .collect::<Vec<_>>()
            .join(" or ");
    }
    if let Some(fields) = field["properties"].as_object() {
        let keys = fields
            .keys()
            .map(String::as_str)
            .collect::<Vec<_>>()
            .join(", ");
        return format!("object ({keys})");
    }
    field["type"].as_str().unwrap_or("value").to_owned()
}

fn display(verb: &str, method: &str, value: &Value) -> Vec<Entry> {
    let mut out = vec![];
    match verb {
        "models" => {
            if let Some(warning) = value["warning"].as_str() {
                out.push(Entry::Notice(clean(warning)));
            }
            let rows = value["models"]
                .as_array()
                .map(Vec::as_slice)
                .unwrap_or_default();
            if rows.is_empty() {
                out.push(Entry::Notice(
                    "No matching models. Check the provider and filters.".into(),
                ));
                return out;
            }
            out.push(Entry::Heading(format!(
                "Models · {} · Input / output per million tokens",
                text(&rows[0]["provider_id"])
            )));
            for m in rows.iter().take(20) {
                let tools = match m["tools"].as_bool() {
                    Some(true) => "tools",
                    Some(false) => "no tools",
                    None => "tools unknown",
                };
                out.push(Entry::Plain(format!(
                    "{} · {tools} · {} / {}",
                    text(&m["id"]),
                    price(m["input_usd_per_million"].as_f64()),
                    price(m["output_usd_per_million"].as_f64())
                )));
            }
            if rows.len() > 20 {
                out.push(Entry::Dim(format!(
                    "Showing 20 of {} models. Add --search <text> or --tools to narrow the list.",
                    rows.len()
                )));
            }
        }
        "provider" => {
            let (heading, rows) = match value.as_array() {
                Some(list) => ("Providers", list.as_slice()),
                None => ("Saved provider", std::slice::from_ref(value)),
            };
            out.push(Entry::Heading(heading.into()));
            for ep in rows {
                let key = ep["credential"]
                    .as_str()
                    .map(|_| format!(" · Vault name {}", text(&ep["credential"])))
                    .unwrap_or_default();
                out.push(Entry::Plain(format!(
                    "{} · {}{key}",
                    text(&ep["id"]),
                    text(&ep["base"])
                )));
            }
            out.push(Entry::Dim(
                "List models with /models --provider <id>.".into(),
            ));
        }
        _ if matches!(method, "remote.list" | "remote.check" | "remote.link") => {
            return machines::display(method, value)
        }
        _ if matches!(method, "task.list" | "task.activity" | "task.inbox")
            && value["status"]=="ok" => {
            tasks::display(&mut out,method,&value["data"]);
        }
        _ if method.starts_with("issue.") || method.starts_with("todo.") => {
            out.extend(crate::bmux::todo::lines(value).into_iter().map(Entry::Plain));
        }
        _ if method == "logs.search" && value["status"] == "ok" => {
            logs::display(&mut out, &value["data"]);
        }
        _ if method.starts_with("history.") && value["status"] == "ok" => {
            history::display(&mut out, method, &value["data"]);
        }
        _ if method == "sessions.events" && value["status"] == "ok" => {
            sessions::events(&mut out, value);
        }
        _ if method == "help" && value.is_object() => {
            let name = text(&value["name"]);
            out.push(Entry::Heading(name.clone()));
            out.push(Entry::Plain(text(&value["description"])));
            let schema = &value["inputSchema"];
            if let Some(props) = schema["properties"].as_object() {
                for required in [true, false] {
                    for (key, field) in props {
                        let needs = schema["required"]
                            .as_array()
                            .is_some_and(|keys| keys.iter().any(|k| k == key));
                        if needs == required {
                            let usage = if required { "Required" } else { "Optional" };
                            let mut line = format!("{usage} · {key} · {}", type_hint(field));
                            if field["description"].is_string() {
                                line.push_str(&format!(" · {}", text(&field["description"])));
                            }
                            out.push(Entry::Plain(line));
                        }
                    }
                }
            }
            if let Some(action) = value["action"].as_str() {
                out.push(Entry::Dim(format!("Shared action · {action}")));
            } else {
                out.push(Entry::Dim(format!("Returns {}", text(&value["returns"]))));
            }
            out.push(Entry::Plain(format!("/api {name} '{}'", value["example"])));
        }
        _ if method == "help" => {
            out.push(Entry::Heading("Local API operations".into()));
            if value.as_array().is_some_and(Vec::is_empty) {
                out.push(Entry::Plain("No available operations match this query.".into()));
            }
            for row in value.as_array().into_iter().flatten() {
                out.push(Entry::Plain(format!(
                    "{} · {}",
                    text(&row[0]),
                    text(&row[1])
                )));
            }
            out.push(Entry::Dim(
                r#"Inspect a method with /api help '{"method":"sessions.changes"}'."#
                    .into(),
            ));
        }
        _ => {
            out.push(Entry::Heading(clean(method)));
            let body = serde_json::to_string_pretty(value).unwrap_or_default();
            let mut lines = body.lines().take(201);
            for line in lines.by_ref().take(200) {
                out.push(Entry::Plain(clean(line)));
            }
            if lines.next().is_some() {
                out.push(Entry::Dim(
                    "Showing the first 200 lines of the result.".into(),
                ));
            }
        }
    }
    out
}
