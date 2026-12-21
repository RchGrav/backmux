//! The interpreter has no application handles. Only the parent resolves
//! method names, validates arguments and dispatches application operations.
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    io::{self, Read, Write},
    process::Command,
    sync::OnceLock,
};

pub const WORKER: &str = "backmux-script-worker-v1";
pub const MAX_CALLS: usize = 64;
const MAX_FRAME: usize = 4 * 1024 * 1024;
type Worker = fn() -> io::Result<Command>;
static START: OnceLock<Worker> = OnceLock::new();

pub fn install_worker(start: Worker) -> Result<(), Worker> {
    START.set(start)
}

use base64::prelude::*;

#[derive(Serialize, Deserialize)]
pub struct Snapshot(String);

impl Snapshot {
    pub fn encode(dump: &[u8]) -> Self {
        Self(BASE64_STANDARD.encode(dump))
    }
    pub fn decode(&self) -> Result<Vec<u8>, String> {
        BASE64_STANDARD.decode(&self.0).map_err(|e| e.to_string())
    }
}

#[derive(Serialize, Deserialize)]
pub enum Frame {
    Start {
        source: String,
        inputs: Value,
        methods: Vec<String>,
        pause_before: Option<String>,
    },
    Restore {
        snapshot: Snapshot,
        stdout: String,
        method: String,
        call_id: u32,
    },
    Paused {
        method: String,
        args: Value,
        snapshot: Snapshot,
        stdout: String,
        call_id: u32,
    },
    Call {
        method: String,
        args: Value,
    },
    Return(Value),
    ReturnAndPauseBefore {
        value: Value,
        method: String,
    },
    Done {
        value: Value,
        stdout: String,
    },
    Failed(String),
}

impl Frame {
    pub fn send(&self, mut out: impl Write) -> io::Result<()> {
        let bytes = serde_json::to_vec(self)?;
        if bytes.len() > MAX_FRAME {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "The script message exceeds 4 MiB.",
            ));
        }
        out.write_all(&(bytes.len() as u32).to_be_bytes())?;
        out.write_all(&bytes)?;
        out.flush()
    }

    pub fn read(mut input: impl Read) -> io::Result<Self> {
        let mut size = [0; 4];
        input.read_exact(&mut size)?;
        let len = u32::from_be_bytes(size) as usize;
        if len > MAX_FRAME {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "The script message exceeds 4 MiB.",
            ));
        }
        let mut bytes = vec![0; len];
        input.read_exact(&mut bytes)?;
        Ok(serde_json::from_slice(&bytes)?)
    }
}

mod catalog;
mod checkpoint;
mod recipes;
use self::catalog::Catalog;
use super::{native::Runner, Reply};
use crate::vault::mask::mask_json_value;
use checkpoint::{Saved, Store};
use serde_json::json;
use std::{
    process::{Child, ChildStdin, ChildStdout, Stdio},
    sync::{Arc, Mutex},
};

struct Interpreter {
    child: Arc<Mutex<Child>>,
    input: ChildStdin,
    output: ChildStdout,
}

impl Drop for Interpreter {
    fn drop(&mut self) {
        let mut child = self.child.lock().unwrap();
        let _ = child.kill();
        let _ = child.wait();
    }
}

fn failure(error: io::Error) -> Reply {
    let msg = if matches!(
        error.kind(),
        io::ErrorKind::UnexpectedEof | io::ErrorKind::BrokenPipe
    ) {
        "The Monty worker exited before returning a result. Check the script resource limits."
            .to_owned()
    } else {
        error.to_string()
    };
    Reply::fail("script_worker", &msg, "script")
}

impl Interpreter {
    fn start() -> Result<Self, Reply> {
        let start = START.get().ok_or_else(|| {
            Reply::fail(
                "script_unavailable",
                "This application has no Monty interpreter.",
                "script",
            )
        })?;
        let mut child = start()
            .map_err(failure)?
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(failure)?;
        Ok(Self {
            input: child.stdin.take().unwrap(),
            output: child.stdout.take().unwrap(),
            child: Arc::new(Mutex::new(child)),
        })
    }

    fn exchange(&mut self, runner: &Runner<'_>, frame: Frame) -> Result<Frame, Reply> {
        if let Some(op) = runner.operation {
            let child = self.child.clone();
            op.on_cancel(move || {
                let _ = child.lock().unwrap().kill();
            });
        }
        frame.send(&mut self.input).map_err(failure)?;
        Frame::read(&mut self.output).map_err(failure)
    }
}

type Requests = std::collections::BTreeMap<String, super::requests::Request>;

impl Runner<'_> {
    pub(super) fn plan_script(&self, args: &Value) -> Result<Requests, Reply> {
        let mut requests = Requests::new();
        if let Some(items) = args["requests"].as_array() {
            for item in items {
                self.config
                    .validate("request.submit", item)
                    .map_err(|e| Reply::fail("invalid_request", &e.to_string(), "script"))?;
                let request = self.plan_request(item)?;
                let id = item["id"].as_str().unwrap().to_owned();
                if requests.insert(id, request).is_some() {
                    return Err(Reply::fail(
                        "invalid_request",
                        "Use distinct request IDs.",
                        "script",
                    ));
                }
            }
        }

        Ok(requests)
    }

    pub(super) fn script(&self, name: &str, args: &Value) -> Result<Reply, Reply> {
        let requests = self.plan_script(args)?;
        self.run_script(name, args, requests)
    }

    pub(super) fn run_script(
        &self,
        name: &str,
        args: &Value,
        mut requests: Requests,
    ) -> Result<Reply, Reply> {
        let revision = self.config.vault_revision()?;
        let after = args["pause_after_requests"].as_str();
        let mut pause = args["pause_before"].as_str();
        let mut original_store = None;
        let mut recipe_meta: Option<(String, &'static str)> = None;
        let (mut catalog, mut calls, mut next) = match name {
            "script.catalog" => {
                return Catalog::new(self.config, &Value::Null, &[])?.describe(self.config, args)
            }
            "script.discard" => {
                Store::open(self.config)?.discard(args["checkpoint"].as_str().unwrap())?;
                return Ok(Reply::ok(json!({"discarded":true})));
            }
            "script.resume" => {
                let saved = Store::open(self.config)?.load(args["checkpoint"].as_str().unwrap())?;
                let catalog = Catalog::new(self.config, &json!(saved.methods), &[])?;
                (
                    catalog,
                    saved.calls,
                    Frame::Restore {
                        snapshot: saved.snapshot,
                        stdout: saved.stdout,
                        method: saved.method,
                        call_id: saved.call_id,
                    },
                )
            }
            "script.run" => {
                let ids = requests.keys().cloned().collect::<Vec<_>>();
                let catalog = Catalog::new(self.config, &args["allow"], &ids)?;

                if let Some(method) = after {
                    if requests.is_empty()
                        || requests.len() >= MAX_CALLS
                        || !catalog.methods().iter().any(|m| m == method)
                    {
                        return Err(Reply::fail("invalid_checkpoint",
                            "Allow the pending read and leave one call available after the requests.", "script"));
                    }
                    original_store = Some(Store::open(self.config)?);
                }
                if pause.is_some() || after.is_some() {
                    if let Some(mask) = self.masker {
                        let mut masked = args.clone();
                        mask_json_value(&mut masked, mask);
                        if masked != *args {
                            return Err(Reply::fail("sensitive_checkpoint", "Remove vault credentials from the source and inputs before saving a checkpoint.", "script"));
                        }
                    }
                }
                let source = if let Some(recipe_name) = args["recipe"].as_str() {
                    let (src, tier) = recipes::resolve(self.config, recipe_name)?;
                    recipe_meta = Some((recipe_name.to_owned(), tier));
                    src
                } else {
                    args["source"].as_str().unwrap().into()
                };
                let start = Frame::Start {
                    source,
                    inputs: args.get("inputs").cloned().unwrap_or_else(|| json!({})),
                    methods: catalog.methods(),
                    pause_before: pause.map(str::to_owned),
                };
                (catalog, vec![], start)
            }
            _ => {
                return Err(Reply::fail(
                    "script_unavailable",
                    "Unknown script operation.",
                    "script",
                ))
            }
        };
        let mut worker = Interpreter::start()?;
        let result = loop {
            let reply = worker.exchange(self, next)?;
            revision.check(self.config)?;
            match reply {
                Frame::Done { value, stdout } => {
                    let mut body = json!({"value":value,"stdout":stdout,"calls":calls});
                    if let Some((rname, tier)) = &recipe_meta {
                        body["recipe"] = json!(rname);
                        body["recipe_tier"] = json!(tier);
                    }
                    break Ok(Reply::ok(body));
                }
                Frame::Failed(message) => {
                    break Err(Reply::fail("script_error", &message, "script"))
                }
                Frame::Paused {
                    method,
                    args,
                    snapshot,
                    stdout,
                    call_id,
                } => {
                    catalog.validate(self.config, &method, &args)?;
                    if !requests.is_empty()
                        || pause != Some(method.as_str())
                        || calls.len() >= MAX_CALLS
                        || !(matches!(
                            method.as_str(),
                            "recording.reconstruct"
                                | "request.read"
                                | "task.activity"
                                | "task.inbox"
                        ) || method == "wait" && args["target"].is_object())
                    {
                        return Err(Reply::fail(
                            "invalid_checkpoint",
                            "Pause before a task or request read, reconstruction or execution wait.",
                            "script",
                        ));
                    }
                    let store = Store::open(self.config)?;
                    revision.check(self.config)?;
                    if original_store
                        .as_ref()
                        .is_some_and(|original| original != &store)
                    {
                        return Err(Reply::fail(
                            "checkpoint_denied",
                            "The caller or project changed during the script. Check request.read.",
                            "script",
                        ));
                    }
                    let saved = Saved {
                        methods: catalog.methods(),
                        calls,
                        snapshot,
                        stdout,
                        method,
                        call_id,
                    };
                    let checkpoint = store.save(&saved)?;
                    break Ok(Reply::ok(
                        json!({"checkpoint":checkpoint,"pending":saved.method,"call_id":call_id,"calls":saved.calls}),
                    ));
                }
                Frame::Call { method, args } => {
                    if calls.len() >= MAX_CALLS {
                        break Err(Reply::fail(
                            "script_limit",
                            "The script reached the application call limit.",
                            "script",
                        ));
                    }
                    let action = catalog.validate(self.config, &method, &args)?;
                    if let Some(op) = self.operation {
                        if op.cancelled() {
                            break Err(Reply::fail("cancelled", "Script cancelled.", "script"));
                        }
                        op.update(json!({"method":method,"call":calls.len()+1}));
                    }
                    let mut runner = Runner { ..*self };
                    runner.allow_condition_time(&args);
                    let mut reply = if method == "script.catalog" {
                        catalog.describe(self.config, &args)
                    } else if method == "message.received" {
                        let actor = runner.participant()?;
                        if actor["process"] != args["target"] {
                            return Err(Reply::fail(
                                "access_denied",
                                "The receiving process changed.",
                                &method,
                            ));
                        }
                        runner
                            .received(args["target"].as_str().unwrap(), args["id"].as_str())
                            .and_then(|reply| {
                                if reply.body["data"]["store"] != actor["store"]
                                    || reply.body["data"]["process"] != actor["process"]
                                {
                                    return Err(Reply::fail(
                                        "access_denied",
                                        "The receiving process changed.",
                                        &method,
                                    ));
                                }
                                Ok(reply)
                            })
                    } else if method == "request.submit" {
                        let id = args["id"].as_str().unwrap();
                        let request = requests.remove(id).ok_or_else(|| {
                            Reply::fail(
                                "already_submitted",
                                "The script already used this request ID. Check request.read.",
                                "script",
                            )
                        })?;
                        runner.submit(request)
                    } else {
                        runner.typed(action, &args)
                    }
                    .unwrap_or_else(|r| r);
                    revision.check(self.config)?;
                    if let Some(mask) = self.masker {
                        mask_json_value(&mut reply.body, mask);
                    }
                    if reply.body["status"] != "ok" {
                        reply.body["script"] = json!({"method":method,"call":calls.len()+1});
                        break Err(reply);
                    }
                    let mut pause_on_return = None;
                    if method == "request.submit" {
                        catalog.spent(args["id"].as_str().unwrap());
                        if requests.is_empty() {
                            pause = after;
                            pause_on_return = after;
                        }
                    }
                    calls.push(method);
                    let value = reply.body["data"].take();
                    next = match pause_on_return {
                        Some(read) => Frame::ReturnAndPauseBefore {
                            value,
                            method: read.to_owned(),
                        },
                        None => Frame::Return(value),
                    };
                }
                _ => {
                    break Err(Reply::fail(
                        "script_worker",
                        "Unexpected interpreter response.",
                        "script",
                    ))
                }
            }
        };
        let mut reply = result.unwrap_or_else(|r| r);
        if let Some(mask) = self.masker {
            mask_json_value(&mut reply.body, mask);
        }
        Ok(reply)
    }
}
