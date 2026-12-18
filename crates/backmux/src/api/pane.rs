//! Select the terminal before launch. Once a process exists, a failed
//! placement must return its identity and must never repeat the launch.
use super::{
    launch::{BrokerReceipt, LaunchMode, LaunchPlan, RecordAction},
    native::Runner,
    ExecutionId, ExecutionRef, Host, ProcessRef, ProcessState, Reply,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{io, path::Path, sync::OnceLock};

pub type LinkedHolder = fn(&Path, &str) -> io::Result<bool>;
static LINKED: OnceLock<LinkedHolder> = OnceLock::new();

pub fn install_linked_holder(check: LinkedHolder) -> Result<(), LinkedHolder> {
    LINKED.set(check)
}

/// Private compositor request. Programs and launch options stay on the host.
#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct PaneAttachment {
    pub terminal: String,
    pub target: ProcessRef,
    pub execution: ExecutionId,
    #[serde(rename = "other", skip_serializing_if = "Option::is_none")]
    pub origin: Option<ProcessRef>,
}

#[derive(Serialize, Deserialize)]
#[serde(untagged, deny_unknown_fields)]
pub enum PanePlan {
    Existing {
        target: String,
    },
    Program {
        argv: Vec<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        name: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        cwd: Option<String>,
    },
}

#[derive(Serialize)]
pub struct PanePlacement {
    pub terminal: String,
    pub process: ProcessRef,
    pub execution: ExecutionRef,
    pub launched: bool,
    pub opened: bool,
    pub ended: bool,
    pub pane_process: Option<ProcessRef>,
    pub home: Option<String>,
    pub connected: bool,
    pub active: bool,
}

struct Selected {
    terminal: String,
    origin: Option<ProcessRef>,
}

fn fail(code: &str, text: &str) -> Reply {
    Reply::fail(code, text, "pane.open")
}

impl Host {
    pub fn open_pane(
        &mut self,
        terminal: Option<&str>,
        plan: PanePlan,
    ) -> Result<PanePlacement, Reply> {
        let mut args = json!(plan);
        if let Some(handle) = terminal {
            args["terminal"] = json!(handle);
        }
        self.config
            .validate("pane.open", &args)
            .map_err(|e| fail("invalid_argument", &e.to_string()))?;
        self.refresh_mask()?;
        let runner = Runner::new(&self.config, Some(&self.masker));
        let placement = runner.native_launch(
            "pane.open",
            || {
                runner
                    .open_local(terminal, plan)?
                    .ok_or_else(|| fail("unsupported", "This target requires the command adapter."))
            },
            |p| Reply::ok(json!(p)),
        )?;
        self.output_guard().check()?;
        Ok(placement)
    }
}

impl Runner<'_> {
    fn select_pane_terminal(&self, terminal: Option<&str>) -> Result<Option<Selected>, Reply> {
        let Some(check) = LINKED.get() else {
            return Ok(None);
        };
        let origin = std::env::var("BACKMUX_ID")
            .ok()
            .and_then(|s| ProcessRef::try_from(s).ok());
        if let Some(id) = &origin {
            if check(&self.config.store_dir, id.id()).map_err(|_| {
                fail(
                    "terminal_unavailable",
                    "Cannot determine the current terminal.",
                )
            })? {
                return Ok(None);
            }
        }
        let mut args = json!({});
        if let Some(handle) = terminal {
            args["terminal"] = json!(handle);
        }
        let state = self
            .request("pane.list", &args)?
            .pop()
            .ok_or_else(|| fail("terminal_unavailable", "Open a Backmux terminal."))?;
        if state["pane_attach"] != true {
            return Ok(None);
        }
        let handle = state["terminal"].as_str().unwrap();
        if terminal.is_some_and(|t| t != handle) {
            return Err(fail(
                "terminal_unavailable",
                "The selected terminal has closed.",
            ));
        }
        Ok(Some(Selected {
            terminal: handle.to_owned(),
            origin,
        }))
    }

    pub(super) fn pane_action(&self, x: &Value) -> Result<Option<Reply>, Reply> {
        let mut plan = x.clone();
        let map = plan.as_object_mut().unwrap();
        map.remove("terminal");
        map.remove("machine");
        let plan = PanePlan::deserialize(plan)
            .map_err(|_| fail("invalid_operand", "Use cwd and name with argv."))?;
        Ok(self
            .open_local(x["terminal"].as_str(), plan)?
            .map(|placement| {
                let mut data = json!(placement);
                data["target"] = data["process"].clone();
                Reply::ok(data)
            }))
    }

    fn open_local(
        &self,
        terminal: Option<&str>,
        plan: PanePlan,
    ) -> Result<Option<PanePlacement>, Reply> {
        if !self.config.control {
            return Err(fail(
                "access_denied",
                "This broker has no terminal control.",
            ));
        }
        if self.local_processes("").is_none() {
            return Ok(None);
        }
        self.config
            .check(&["open".into()])
            .map_err(|_| fail("access_denied", "This session cannot open panes."))?;
        let Some(selected) = self.select_pane_terminal(terminal)? else {
            return Ok(None);
        };
        let (execution, launched) = match plan {
            PanePlan::Program { argv, name, cwd } => {
                if cwd.as_deref() == Some("")
                    || name
                        .as_deref()
                        .is_some_and(|n| n.is_empty() || n.starts_with('-'))
                {
                    return Err(fail(
                        "invalid_operand",
                        "Check the process name and working directory.",
                    ));
                }
                let mut launch = LaunchPlan::new(LaunchMode::Pty, argv);
                launch.name = name;
                launch.cwd = cwd;
                let receipt = self.launch(launch, None)?;
                if let Some(op) = self.operation {
                    op.update(json!({"phase":"published","execution":receipt.execution,"terminal":selected.terminal}));
                }
                (receipt.execution, true)
            }
            PanePlan::Existing { target } => {
                if self.local_processes(&target).is_none() {
                    return Ok(None);
                }
                let (record, system) = match self.scoped_process(&target, "info") {
                    Err(e) if e.body["error"]["code"] == "not_found" => return Ok(None),
                    r => r?,
                };
                let observed = record.observed;
                if !record.acp && observed.kind != "Terminal" {
                    return Err(fail("no_console", "This process has no terminal to show."));
                }
                if system {
                    return Ok(None);
                }
                if selected.origin.as_ref() == Some(&observed.id) {
                    return Err(fail(
                        "same_process",
                        "This pane already runs the selected process.",
                    ));
                }
                if observed.state != ProcessState::Running || (record.multi && !record.acp) {
                    if !self.config.allows("manager") {
                        return Ok(None);
                    }
                    let receipt = self.launch_record(
                        RecordAction::Launch,
                        observed.id.id(),
                        selected.origin.as_ref().map(ProcessRef::id),
                        None,
                    )?;
                    let execution = receipt.start.execution.ok_or_else(|| {
                        fail(
                            "launch_unknown",
                            "Check the process list before opening another pane.",
                        )
                    })?;
                    (execution, true)
                } else {
                    let Some(execution) = observed.execution else {
                        return Ok(None);
                    };
                    (execution, false)
                }
            }
        };
        self.attach_pane(selected, execution, launched).map(Some)
    }

    // A delegate may request a view only for its just-published broker.
    // Do not expose the terminal inventory or accept a terminal selector.
    pub(super) fn delegated_pane(&self, broker: &BrokerReceipt) -> Result<Option<Value>, Reply> {
        if broker.system_store || self.local_processes("").is_none() {
            return Ok(None);
        }
        let Some(selected) = self.select_pane_terminal(None)? else {
            return Ok(None);
        };
        let placement = self.attach_pane(selected, broker.execution.clone(), false)?;
        Ok(Some(json!(placement)))
    }

    fn attach_pane(
        &self,
        selected: Selected,
        execution: ExecutionRef,
        launched: bool,
    ) -> Result<PanePlacement, Reply> {
        let request = PaneAttachment {
            terminal: selected.terminal.clone(),
            target: execution.process.clone(),
            execution: execution.id.clone(),
            origin: selected.origin,
        };
        let mut placement = PanePlacement {
            terminal: selected.terminal,
            process: execution.process.clone(),
            execution,
            launched,
            opened: false,
            ended: false,
            pane_process: None,
            home: None,
            connected: false,
            active: false,
        };
        let result = self
            .request("pane.attach", &json!(request))
            .and_then(|mut states| {
                let state = states
                    .pop()
                    .ok_or_else(|| fail("terminal_unavailable", "No terminal answered."))?;
                if state["terminal"] != placement.terminal {
                    return Err(fail("invalid_result", "A different terminal answered."));
                }
                placement.ended = state["ended"] == true;
                if launched && placement.ended {
                    return Ok(());
                }
                if let Some(message) = state["error"].as_str() {
                    return Err(fail("placement_failed", message));
                }
                let panes = state["panes"].as_array().unwrap();
                let id = placement.process.id();
                let pane = panes
                    .iter()
                    .find(|p| p["target"] == id)
                    .or_else(|| panes.iter().find(|p| p["broker"] == id))
                    .ok_or_else(|| {
                        fail(
                            "placement_unknown",
                            "Check pane.list before opening another pane.",
                        )
                    })?;
                placement.pane_process = pane["target"]
                    .as_str()
                    .and_then(|s| ProcessRef::try_from(s.to_owned()).ok());
                placement.home = pane["home"].as_str().map(str::to_owned);
                placement.connected = pane["connected"] == true;
                placement.active = pane["active"] == true;
                placement.opened = placement.pane_process.is_some() && placement.home.is_some();
                if !placement.opened {
                    return Err(fail(
                        "placement_unknown",
                        "The terminal did not confirm the pane.",
                    ));
                }
                Ok(())
            });
        if let Err(mut error) = result {
            error.body["data"] = json!(placement);
            error.body["data"]["target"] = json!(placement.process);
            error.body["next"] = if error.body["error"]["code"] == "terminal_unavailable" {
                json!({"action":"terminal.list","arguments":{}})
            } else {
                json!({"action":"pane.list","arguments":{"terminal":placement.terminal}})
            };
            return Err(error);
        }
        Ok(placement)
    }
}
