//! Create, launch or restart a process. Native setup changes signal state,
//! descriptor ownership and credentials. Only the one-shot worker performs it.
use super::{
    native::{ChildIo, Output, Runner},
    ExecutionRef, Host, ProcessRef, Reply, StoreRef,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    collections::BTreeMap,
    io,
    path::Path,
    process::{Command, Stdio},
    sync::{Arc, Mutex, OnceLock},
};

mod retained;
pub use retained::StartReceipt;

const CREATE: &str = "process.create";
const ACTION: &str = "process.launch";
pub const MAX_REQUEST: usize = 8 * 1024 * 1024;
pub const WORKER: &str = "backmux-launch-worker-v1";
pub type Worker = fn() -> io::Result<Command>;
static START: OnceLock<Worker> = OnceLock::new();

/// The executable supplies its own isolated entry point. Request data never
/// selects a worker program, a command name or a store directory.
pub fn install_worker(start: Worker) -> Result<(), Worker> {
    START.set(start)
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LaunchMode {
    Pty,
    Pipe,
    Job,
    Service,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LaunchPlan {
    pub mode: LaunchMode,
    pub argv: Vec<String>,
    pub name: Option<String>,
    pub cwd: Option<String>,
    pub host: Option<String>,
    pub restart: Option<String>,
    pub cols: Option<u16>,
    pub rows: Option<u16>,
    #[serde(default)]
    pub env: BTreeMap<String, String>,
    /// Environment keys mapped to vault names. Values stay in the vault.
    #[serde(default)]
    pub credentials: BTreeMap<String, String>,
    #[serde(default)]
    pub track_exit: bool,
    #[serde(default)]
    pub rm: bool,
}

impl LaunchPlan {
    pub fn new(mode: LaunchMode, argv: Vec<String>) -> Self {
        Self {
            mode,
            argv,
            name: None,
            cwd: None,
            host: None,
            restart: None,
            cols: None,
            rows: None,
            env: BTreeMap::new(),
            credentials: BTreeMap::new(),
            track_exit: false,
            rm: false,
        }
    }

    fn validate(&self) -> Result<(), Reply> {
        if self.argv.first().is_none_or(String::is_empty) {
            return Err(invalid("Provide a program name or path."));
        }
        if (self.track_exit && self.mode != LaunchMode::Service)
            || (self.host.is_some() && self.mode != LaunchMode::Pty)
        {
            return Err(Reply::fail(
                "invalid_mode",
                "Use host with pty and track_exit with service.",
                "validate",
            ));
        }
        match (self.cols, self.rows) {
            (None, None) => (),
            (Some(1..=1000), Some(1..=1000)) if self.mode == LaunchMode::Pty => (),
            _ => {
                let mut error = Reply::fail(
                    "command_failed",
                    "Use cols and rows from 1 to 1000 with pty.",
                    ACTION,
                );
                error.body["error"]["cli_status"] =
                    json!(if matches!(self.mode, LaunchMode::Pipe | LaunchMode::Job) {
                        125
                    } else {
                        1
                    });
                return Err(error);
            }
        }
        if self
            .env
            .keys()
            .any(|key| key.is_empty() || key.len() >= 256 || key.contains('='))
        {
            return Err(invalid(
                "Use environment keys of 1 to 255 bytes without '='.",
            ));
        }
        for (key, secret) in &self.credentials {
            credential(key, secret, self.env.contains_key(key))?;
        }
        Ok(())
    }
}

pub(super) fn credential(key: &str, secret: &str, duplicate: bool) -> Result<(), Reply> {
    if key.is_empty()
        || key.len() >= 256
        || key.starts_with("BACKMUX_")
        || !key
            .bytes()
            .enumerate()
            .all(|(i, b)| b == b'_' || b.is_ascii_alphabetic() || i > 0 && b.is_ascii_digit())
        || secret.is_empty()
        || secret.contains(['=', '\0'])
        || duplicate
    {
        return Err(Reply::fail(
            "invalid_credential",
            "Use a unique environment variable and vault name.",
            "validate",
        ));
    }
    Ok(())
}

#[derive(Default, Serialize, Deserialize)]
pub struct Isolation {
    pub policy: Option<String>,
    pub sandbox: Option<bool>,
    pub network: Option<String>,
    #[serde(default)]
    pub read_only: bool,
    #[serde(default)]
    pub volume: Vec<String>,
    #[serde(default)]
    pub tmpfs: Vec<String>,
    #[serde(default)]
    pub port: Vec<String>,
}

impl Isolation {
    pub(super) fn from_action(args: &Value) -> Result<Self, Reply> {
        Self::deserialize(args).map_err(|_| invalid("Check the sandbox settings."))
    }

    pub fn enabled(&self) -> bool {
        self.sandbox.unwrap_or(self.policy.is_none())
    }
}

/// Reserve a process identity without creating an execution.
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CreatePlan {
    pub command: Vec<String>,
    pub name: Option<String>,
    pub cwd: Option<String>,
    #[serde(default)]
    pub tty: bool,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CreateReceipt {
    pub store: StoreRef,
    pub process: ProcessRef,
    pub system_store: bool,
}

#[derive(Serialize, Deserialize)]
pub enum Plan {
    Retained {
        process: ProcessRef,
        store: StoreRef,
        system: bool,
        restart: bool,
    },
    Create(CreatePlan),
    Launch {
        plan: Box<LaunchPlan>,
        isolation: Option<Isolation>,
    },
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Request {
    pub store: StoreRef,
    pub allow_system: bool,
    pub plan: Plan,
}

impl Request {
    pub fn validate(&self) -> Result<(), Reply> {
        match &self.plan {
            Plan::Retained { store, system, .. } => {
                let allowed = if *system {
                    self.allow_system
                } else {
                    *store == self.store
                };
                if !allowed {
                    return Err(invalid("The process belongs to an unavailable store."));
                }
            }
            Plan::Create(p) => {
                if p.command.first().is_none_or(String::is_empty)
                    || p.name
                        .as_ref()
                        .is_some_and(|n| n.is_empty() || n.starts_with('-'))
                    || p.cwd.as_ref().is_some_and(String::is_empty)
                {
                    return Err(Reply::fail(
                        "invalid_operand",
                        "Check the program name, record name and working directory.",
                        CREATE,
                    ));
                }
            }
            Plan::Launch { plan, isolation } => {
                plan.validate()?;
                if isolation.as_ref().is_some_and(|i| i.sandbox == Some(false)) {
                    return Err(invalid("Use process.launch to launch without isolation."));
                }
            }
        }
        Ok(())
    }
}

/// Evidence at publication. A short program can finish before the caller
/// receives this value. Wait on execution, even if the record has a name.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LaunchReceipt {
    pub execution: ExecutionRef,
    pub mode: LaunchMode,
    pub run_id: ProcessRef,
    pub pid: i32,
    pub broker_pid: Option<i32>,
    pub start_ns: String,
    pub records_exit: bool,
    pub auto_remove: bool,
    pub console: bool,
    pub split_output: bool,
    pub system_store: bool,
}

fn invalid(message: &str) -> Reply {
    Reply::fail("invalid_launch", message, "validate")
}

fn unknown(action: &str) -> Reply {
    let mut error = Reply::fail(
        "launch_unknown",
        "Backmux could not confirm publication. Check the process list before trying again.",
        action,
    );
    error.body["next"] = json!({"action":"process.list","arguments":{"all":true}});
    error
}

impl Host {
    pub fn create(&mut self, plan: CreatePlan) -> Result<CreateReceipt, Reply> {
        self.refresh_mask()?;
        Runner::new(&self.config, Some(&self.masker)).create(plan)
    }

    pub fn launch(&mut self, plan: LaunchPlan) -> Result<LaunchReceipt, Reply> {
        self.refresh_mask()?;
        Runner::new(&self.config, Some(&self.masker)).launch(plan, None)
    }
}

impl Runner<'_> {
    pub(super) fn create_action(&self, args: &Value) -> Result<Reply, Reply> {
        let plan = CreatePlan::deserialize(args).map_err(|_| {
            Reply::fail(
                "invalid_operand",
                "Check the process creation arguments.",
                CREATE,
            )
        })?;
        let receipt = self.create(plan)?;
        let mut data = json!(receipt);
        data["target"] = json!(receipt.process);
        data["mode"] = Value::Null;
        data["state"] = json!("created");
        data["execution"] = Value::Null;
        Ok(Reply::ok(data))
    }

    fn create(&self, plan: CreatePlan) -> Result<CreateReceipt, Reply> {
        self.publish(Plan::Create(plan), |r: &CreateReceipt, req| {
            if r.system_store {
                req.allow_system
            } else {
                req.store == r.store
            }
        })
        .map(|(receipt, _)| receipt)
    }

    pub(super) fn launch_action(
        &self,
        args: &Value,
        isolation: Option<Isolation>,
    ) -> Result<Reply, Reply> {
        let plan = LaunchPlan::deserialize(args)
            .map_err(|_| invalid("Check the process launch arguments."))?;
        let receipt = self.launch(plan, isolation)?;
        let mut data = json!(receipt);
        data["target"] = json!(receipt.execution.process);
        data["process"] = json!(receipt.execution.process);
        Ok(Reply::ok(data))
    }

    fn launch(
        &self,
        plan: LaunchPlan,
        isolation: Option<Isolation>,
    ) -> Result<LaunchReceipt, Reply> {
        let mode = plan.mode;
        self.publish(
            Plan::Launch {
                plan: Box::new(plan),
                isolation,
            },
            |r: &LaunchReceipt, req| {
                r.mode == mode
                    && if r.system_store {
                        req.allow_system
                    } else {
                        req.store == r.execution.store
                    }
            },
        )
        .map(|(receipt, _)| receipt)
    }

    fn publish<R: serde::de::DeserializeOwned>(
        &self,
        plan: Plan,
        verify: impl FnOnce(&R, &Request) -> bool,
    ) -> Result<(R, String), Reply> {
        let cfg = self.config;
        let (action, verb, admin) = match &plan {
            Plan::Retained { restart: true, .. } => ("process.restart", "restart", false),
            Plan::Retained { restart: false, .. } => ("process.start", "start", false),
            Plan::Create(_) => (CREATE, "create", false),
            Plan::Launch { plan, isolation } => {
                let verb = match plan.mode {
                    LaunchMode::Pty => "detach",
                    LaunchMode::Pipe | LaunchMode::Job => "run",
                    LaunchMode::Service => "server",
                };
                (ACTION, verb, isolation.is_some())
            }
        };
        let denied = || {
            Reply::fail(
                "access_denied",
                "This session cannot perform that process operation.",
                action,
            )
        };
        cfg.action(action).map_err(|_| denied())?;
        cfg.check(&[verb.into()]).map_err(|_| denied())?;
        if admin && !cfg.admin() {
            return Err(denied());
        }
        let unknown = || unknown(action);
        let unavailable = || {
            Reply::fail(
                "unavailable",
                "The local launch service is unavailable.",
                action,
            )
        };
        let worker = START.get().ok_or_else(unavailable)?;
        let source = self.local_processes("").ok_or_else(unavailable)?;
        let store = source.store_id(&cfg.store_dir).map_err(|_| unavailable())?;
        let request = Request {
            store,
            allow_system: cfg.system_processes && !cfg.caller_sandbox.sandboxed,
            plan,
        };
        request.validate()?;
        let bytes =
            serde_json::to_vec(&request).map_err(|_| invalid("Check the launch arguments."))?;
        if bytes.len() > MAX_REQUEST {
            return Err(invalid("The launch request exceeds 8 MiB."));
        }
        let mut cmd = worker().map_err(|_| unavailable())?;
        cmd.env("BACKMUX_SESSION_ID", &cfg.session_id)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let cwd = match &request.plan {
            // Creation shares the CLI workdir check inside the worker.
            Plan::Create(_) | Plan::Retained { .. } => None,
            Plan::Launch { plan, .. } => plan.cwd.as_deref(),
        };
        if let Some(dir) = cwd.map(Path::new).or(cfg.caller_sandbox.cwd.as_deref()) {
            cmd.current_dir(dir);
        }
        if self.operation.is_some_and(|op| {
            !op.admit_launch(if action == CREATE {
                "creating"
            } else {
                "launching"
            })
        }) {
            return Err(Reply::fail("cancelled", "Cancelled before launch.", action));
        }
        // Once admitted, allow the worker to commit or roll back. Killing it
        // between fork and publication could strand an unrecorded process.
        let child = cmd.spawn().map_err(|error| {
            let mut reply = Reply::fail(
                "command_error",
                "Cannot start the launch worker. Check the working directory and its permissions.",
                "prepare",
            );
            reply.body["error"]["errno"] = json!(error.raw_os_error());
            reply
        })?;
        let worker = Runner {
            operation: None,
            ..*self
        };
        let (code, out, err) = worker
            .communicate(Arc::new(Mutex::new(child)), Some(bytes), ChildIo::Capture)
            .map_err(|_| unknown())?;
        let message = String::from_utf8_lossy(&err);
        let stderr = self
            .masker
            .map_or_else(|| message.to_string(), |m| m.mask_str(&message));
        if out.is_empty() && code > 0 {
            Output {
                code,
                stdout: String::new(),
                stderr: stderr.clone(),
                truncated: err.len() > MAX_REQUEST,
                image: None,
                metadata: None,
            }
            .checked(action)?;
        }
        let receipt = serde_json::from_slice(&out).map_err(|_| unknown())?;
        if !verify(&receipt, &request) {
            return Err(unknown());
        }
        Ok((receipt, stderr))
    }
}
