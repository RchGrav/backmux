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

mod record;
pub use record::{RecordAction, RecordLaunchReceipt, RecordSelection};
mod retained;
pub use retained::{RecallResult, RetainedAction, StartReceipt};
mod termination;
pub use termination::{
    Termination, TerminationReceipt, TerminationRequest, TerminationResult, TerminationTarget,
};
mod worker;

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

    pub(super) fn validate(&self) -> Result<(), Reply> {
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
    Terminate(TerminationRequest),
    Record {
        selection: RecordSelection,
        action: RecordAction,
        cwd: Option<String>,
    },
    Retained {
        process: ProcessRef,
        store: StoreRef,
        system: bool,
        action: RetainedAction,
    },
    Create(CreatePlan),
    Launch {
        plan: Box<LaunchPlan>,
        policy: Option<String>,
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
            Plan::Terminate(TerminationRequest {
                store,
                system_store: system,
                ..
            })
            | Plan::Record {
                selection: RecordSelection { store, system, .. },
                ..
            }
            | Plan::Retained { store, system, .. } => {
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
            Plan::Launch { plan, .. } => {
                plan.validate()?;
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
        let runner = Runner::new(&self.config, Some(&self.masker));
        runner.native_launch(
            ACTION,
            || runner.launch(plan, None),
            |r| Reply::ok(json!(r)),
        )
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
        policy: Option<String>,
    ) -> Result<Reply, Reply> {
        let plan = LaunchPlan::deserialize(args)
            .map_err(|_| invalid("Check the process launch arguments."))?;
        let receipt = self.launch(plan, policy)?;
        let mut data = json!(receipt);
        data["target"] = json!(receipt.execution.process);
        data["process"] = json!(receipt.execution.process);
        Ok(Reply::ok(data))
    }

    pub(super) fn launch(
        &self,
        plan: LaunchPlan,
        policy: Option<String>,
    ) -> Result<LaunchReceipt, Reply> {
        #[cfg(feature = "ai")]
        let mut plan = plan;
        let mode = plan.mode;
        #[cfg(feature = "ai")]
        let reservation = if plan.validate().is_ok() {
            self.prepare_persona_launch_plan(&mut plan)?
        } else {
            None
        };
        match self.publish(
            Plan::Launch {
                plan: Box::new(plan),
                policy,
            },
            move |r: &LaunchReceipt, req| {
                r.mode == mode
                    && if r.system_store {
                        req.allow_system
                    } else {
                        req.store == r.execution.store
                    }
            },
        ) {
            Ok((receipt, _)) => {
                #[cfg(feature = "ai")]
                if let Some(res) = reservation {
                    self.finalize_persona_after_launch(&receipt, res);
                }
                Ok(receipt)
            }
            Err(err) => {
                #[cfg(feature = "ai")]
                if let Some(res) = reservation {
                    self.rollback_persona_after_failed_launch(res);
                }
                Err(err)
            }
        }
    }

    #[cfg(feature = "ai")]
    pub(crate) fn extract_persona_launch_meta(
        &self,
        plan: &LaunchPlan,
    ) -> Option<PersonaLaunchMeta> {
        if self.config.store_dir.as_os_str().is_empty() {
            return None;
        }
        if !crate::personas::launch_claim::detect_persona_harness_launch(&plan.argv, &plan.env) {
            return None;
        }
        let argv_env = crate::personas::launch_claim::extract_inline_env_from_argv(&plan.argv);
        let lookup_env = |key: &str| -> Option<String> {
            plan.env
                .get(key)
                .cloned()
                .or_else(|| argv_env.get(key).cloned())
                .filter(|s| !s.trim().is_empty())
        };
        let thread_id = lookup_env("CODEX_THREAD_ID")
            .or_else(|| lookup_env("CLAUDE_SESSION_ID"))
            .or_else(|| lookup_env("BACKMUX_HARNESS_THREAD_ID"));
        let allow_explicit = self.participant().ok().is_some_and(|actor| {
            if super::persona_api::is_persona_operator(self, &actor) {
                return true;
            }
            let Some(issue) = lookup_env("BACKMUX_TODO_ID")
                .and_then(|id| id.parse::<i64>().ok())
                .filter(|id| *id > 0)
            else {
                return false;
            };
            let project = lookup_env("BACKMUX_PROJECT_ROOT");
            self.task_path_for(project.as_deref())
                .ok()
                .is_some_and(|path| {
                    super::tasks::issues::todo::verify_supervisor_return_authority(
                        &path, issue, &actor,
                    )
                    .is_ok()
                })
        });
        let explicit_persona = if allow_explicit {
            lookup_env("BACKMUX_PERSONA_ID")
        } else {
            None
        };
        Some(PersonaLaunchMeta {
            requested_name: plan.name.clone(),
            thread_id,
            explicit_persona,
        })
    }

    #[cfg(feature = "ai")]
    pub(crate) fn prepare_persona_launch_plan(
        &self,
        plan: &mut LaunchPlan,
    ) -> Result<Option<crate::personas::perks::PersonaLaunchReservation>, Reply> {
        let Some(meta) = self.extract_persona_launch_meta(plan) else {
            return Ok(None);
        };
        let node_id =
            crate::peer_mesh::identity::NodeIdentity::load_or_create(&self.config.store_dir)
                .map(|n| n.node_id)
                .unwrap_or_else(|_| "local".into());
        let proj_cwd = plan
            .cwd
            .as_deref()
            .map(std::path::PathBuf::from)
            .or_else(|| self.config.caller.cwd.clone())
            .or_else(|| std::env::current_dir().ok());
        let project_note_ids = proj_cwd
            .as_deref()
            .map(|cwd| {
                crate::personas::resolve_project_note_ids_readonly(cwd, &self.config.store_dir)
            })
            .unwrap_or_default();
        let proj_label = proj_cwd
            .as_deref()
            .and_then(crate::project::Project::resolve)
            .and_then(|p| {
                p.root
                    .file_name()
                    .and_then(|s| s.to_str())
                    .map(str::to_string)
            });

        let res = crate::personas::launch_claim::preclaim_persona_for_launch_with_note_ids(
            &self.config.store_dir,
            &node_id,
            meta.requested_name.as_deref(),
            meta.thread_id.as_deref(),
            meta.explicit_persona.as_deref(),
            &project_note_ids,
            proj_label.as_deref(),
            None,
        );
        let res = match res {
            Ok(res) => res,
            Err(message) if meta.explicit_persona.is_some() => {
                return Err(Reply::fail(
                    "persona_launch_failed",
                    &message,
                    "process.launch",
                ));
            }
            Err(_) => return Ok(None),
        };

        plan.env
            .insert("BACKMUX_PERSONA_ID".into(), res.account.persona_id.clone());
        if let Some(ref bf) = res.briefing_file {
            plan.env.insert(
                "BACKMUX_PERSONA_BRIEFING".into(),
                bf.to_string_lossy().into_owned(),
            );
        }
        if let Some(ref ws) = res.workspace_dir {
            plan.env.insert(
                "BACKMUX_PERSONA_WORKSPACE".into(),
                ws.to_string_lossy().into_owned(),
            );
        }
        if plan
            .name
            .as_deref()
            .is_none_or(crate::personas::perks::is_default_harness_launch_name)
        {
            // A persona survives its executions. Retained process records still
            // own their names, so only a fresh persona lends its name to a run.
            // Existing personas let the core allocate a fresh process alias.
            plan.name = res.created_new.then(|| res.account.display_name.clone());
            plan.env.remove("BACKMUX_NAME");
        }
        Ok(Some(res))
    }

    #[cfg(feature = "ai")]
    pub(crate) fn finalize_persona_after_launch(
        &self,
        receipt: &LaunchReceipt,
        res: crate::personas::perks::PersonaLaunchReservation,
    ) {
        let run_id = receipt.run_id.id();
        let pid = (receipt.pid > 0).then_some(receipt.pid);
        if crate::personas::perks::finalize_persona_launch(
            &self.config.store_dir,
            &res,
            run_id,
            pid,
        )
        .is_ok()
        {
            #[cfg(feature = "http")]
            {
                let _ = crate::peer_mesh::aliases::record_alias_update(
                    &self.config.store_dir,
                    &res.node_id,
                    run_id,
                    Some(&res.account.persona_id),
                    &res.account.display_name,
                );
            }
        }
    }

    #[cfg(feature = "ai")]
    pub(crate) fn rollback_persona_after_failed_launch(
        &self,
        res: crate::personas::perks::PersonaLaunchReservation,
    ) {
        crate::personas::perks::rollback_persona_launch(&self.config.store_dir, res);
    }
}

#[cfg(feature = "ai")]
pub(crate) struct PersonaLaunchMeta {
    pub(crate) requested_name: Option<String>,
    pub(crate) thread_id: Option<String>,
    pub(crate) explicit_persona: Option<String>,
}

#[cfg(all(test, feature = "ai"))]
#[path = "tests_persona_launch.rs"]
mod persona_launch_tests;
