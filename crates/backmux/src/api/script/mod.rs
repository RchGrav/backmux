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

#[derive(Serialize, Deserialize)]
pub enum Frame {
    Start {
        source: String,
        inputs: Value,
        methods: Vec<String>,
    },
    Call {
        method: String,
        args: Value,
    },
    Return(Value),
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
use self::catalog::Catalog;
use super::{native::Runner, Reply};
use crate::vault::mask::mask_json_value;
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

impl Runner<'_> {
    pub(super) fn script(&self, name: &str, args: &Value) -> Result<Reply, Reply> {
        let catalog = Catalog::new(self.config, &args["allow"])?;
        if name == "script.catalog" {
            return catalog.describe(args);
        }
        let mut worker = Interpreter::start()?;
        let mut calls = Vec::new();
        let mut next = Frame::Start {
            source: args["source"].as_str().unwrap().into(),
            inputs: args.get("inputs").cloned().unwrap_or_else(|| json!({})),
            methods: catalog.methods(),
        };
        let revision = self.config.vault_revision()?;
        let result = loop {
            let reply = worker.exchange(self, next)?;
            revision.check(self.config)?;
            match reply {
                Frame::Done { value, stdout } => {
                    break Ok(Reply::ok(
                        json!({"value":value,"stdout":stdout,"calls":calls}),
                    ))
                }
                Frame::Failed(message) => {
                    break Err(Reply::fail("script_error", &message, "script"))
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
                        catalog.describe(&args)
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
                    calls.push(method);
                    next = Frame::Return(reply.body["data"].take());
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
