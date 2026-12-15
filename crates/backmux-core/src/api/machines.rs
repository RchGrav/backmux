//! Machine registry, fresh connection checks and persistent link requests.
use super::{actions::strings, native::Runner, Host, Reply};
use crate::events::Notification;
use serde::Serialize;
use serde_json::{json, Value};
use std::os::fd::{AsFd, BorrowedFd};
use std::sync::OnceLock;

pub enum MachineAction {
    List,
    Color {
        machine: String,
        color: Option<String>,
    },
    Add {
        machine: String,
        command: Vec<String>,
    },
    Remove(String),
    Unlink(String),
    Check(String),
    Link(String),
    Rename {
        machine: String,
        new_name: String,
    },
}

impl MachineAction {
    fn operation(&self) -> (&'static str, Option<&str>) {
        match self {
            Self::List => ("remote.list", None),
            Self::Color { machine, .. } => ("remote.color", Some(machine)),
            Self::Add { machine, .. } => ("remote.add", Some(machine)),
            Self::Remove(machine) => ("remote.rm", Some(machine)),
            Self::Rename { machine, .. } => ("remote.rename", Some(machine)),
            Self::Check(machine) => ("remote.check", Some(machine)),
            Self::Link(machine) => ("remote.link", Some(machine)),
            Self::Unlink(machine) => ("remote.unlink", Some(machine)),
        }
    }
}

#[derive(Debug, Serialize)]
pub struct CachedProbe {
    pub system: String,
    pub arch: String,
    pub protocol: u32,
    pub installed: bool,
}

#[derive(Debug, Serialize)]
pub struct Machine {
    pub machine: String,
    pub command: String,
    pub color: String,
    pub cached_probe: Option<CachedProbe>,
    pub link_enabled: bool,
    pub link_status: Option<String>,
}

#[derive(Default, Debug, Serialize)]
#[repr(C)]
pub struct MachineRename {
    pub records_updated: u32,
    pub records_failed: u32,
    pub changed: bool,
    pub incoming: bool,
    pub reconnect_pending: bool,
    pub incomplete: bool,
}

#[derive(Debug, Serialize)]
pub struct MachineProbe {
    #[serde(flatten)]
    pub system: CachedProbe,
    pub transport: String,
    pub sign_in: &'static str,
    pub link_enabled: bool,
    pub link_status: Option<String>,
    pub connected: Option<bool>,
}

#[derive(Default, Debug, Serialize)]
pub struct MachineReceipt {
    pub machines: Vec<Machine>,
    pub machine: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub previous_name: Option<String>,
    #[serde(flatten)]
    pub rename: Option<MachineRename>,
    #[serde(flatten)]
    pub probe: Option<MachineProbe>,
    pub color: Option<String>,
    pub stdout: String,
    pub stderr: String,
    pub cli_status: i32,
}

pub type MachineService = fn(
    &MachineAction,
    Option<BorrowedFd<'_>>,
    &dyn Fn() -> bool,
) -> (MachineReceipt, Option<String>);
static SERVICE: OnceLock<MachineService> = OnceLock::new();

pub fn install_machine_service(service: MachineService) -> Result<(), MachineService> {
    SERVICE.set(service)
}

impl Host {
    pub fn machine_registry(&mut self, action: MachineAction) -> Result<MachineReceipt, Reply> {
        self.refresh_mask()?;
        let receipt = Runner::new(&self.config, Some(&self.masker)).machine_registry(action);
        self.output_guard().check()?;
        receipt
    }
}

impl Runner<'_> {
    pub(super) fn machine_action(&self, name: &str, x: &Value) -> Option<Result<Reply, Reply>> {
        if !matches!(name, "remote.check" | "remote.link")
            && (!self.config.store_dir.is_absolute() || SERVICE.get().is_none())
        {
            return None;
        }
        let machine = || x["machine"].as_str().unwrap_or_default().to_owned();
        let action = match name {
            "remote.list" => MachineAction::List,
            "remote.check" => MachineAction::Check(machine()),
            "remote.link" => MachineAction::Link(machine()),
            "remote.color" => MachineAction::Color {
                machine: machine(),
                color: x["color"].as_str().map(str::to_owned),
            },
            "remote.add" => MachineAction::Add {
                machine: machine(),
                command: strings(&x["command"]),
            },
            "remote.rename" => MachineAction::Rename {
                machine: machine(),
                new_name: x["new_name"].as_str().unwrap().to_owned(),
            },
            "remote.rm" => MachineAction::Remove(machine()),
            "remote.unlink" => MachineAction::Unlink(machine()),
            _ => return None,
        };
        Some(self.machine_registry(action).map(|receipt| {
            let mut data = json!(receipt);
            if name == "remote.check" {
                data["linked"] = data["link_enabled"].clone();
            }
            Reply::ok(data)
        }))
    }

    fn machine_registry(&self, action: MachineAction) -> Result<MachineReceipt, Reply> {
        let (phase, machine) = action.operation();
        let op = if phase == "remote.list" {
            "ls"
        } else {
            &phase[7..]
        };
        let mut args = vec!["remote".to_owned(), op.into()];
        if let Some(name) = machine {
            if name.is_empty() || name.starts_with('-') {
                return Err(Reply::fail(
                    "invalid_operand",
                    "Provide a machine name.",
                    phase,
                ));
            }
            args.push(name.into());
        }
        match &action {
            MachineAction::Rename { new_name, .. } => {
                if new_name.is_empty() || new_name.starts_with('-') {
                    return Err(Reply::fail(
                        "invalid_operand",
                        "Provide the new machine name.",
                        phase,
                    ));
                }
                args.push(new_name.clone());
            }
            MachineAction::Add { command, .. } => {
                if command.is_empty() {
                    return Err(Reply::fail(
                        "invalid_command",
                        "Provide a connection command.",
                        phase,
                    ));
                }
                args.push("--".into());
                args.extend_from_slice(command);
            }
            MachineAction::Color {
                color: Some(value), ..
            } => args.push(value.clone()),
            _ => {}
        }
        self.config
            .check(&args)
            .map_err(|e| Reply::fail("access_denied", &e.to_string(), phase))?;
        let apply = SERVICE
            .get()
            .filter(|_| self.config.store_dir.is_absolute())
            .ok_or_else(|| {
                Reply::fail("unavailable", "The machine registry is unavailable.", phase)
            })?;
        let wake = match self.operation {
            Some(op) if matches!(action, MachineAction::Check(_) | MachineAction::Link(_)) => {
                let wake = Notification::new().map_err(|_| {
                    Reply::fail(
                        "unavailable",
                        "Cannot create the connection notification.",
                        phase,
                    )
                })?;
                let sender = wake.sender();
                op.on_cancel(move || sender.wake());
                if op.cancelled() {
                    return Err(Reply::fail(
                        "cancelled",
                        "Connection check cancelled.",
                        phase,
                    ));
                }
                Some(wake)
            }
            _ => None,
        };
        let (mut receipt, error) = apply(&action, wake.as_ref().map(AsFd::as_fd), &|| {
            self.operation.is_none_or(|op| op.admit_effect(phase))
        });
        receipt.machine = machine.map(str::to_owned);
        if let MachineAction::Rename { new_name, .. } = &action {
            if receipt.rename.as_ref().is_some_and(|r| r.changed) {
                receipt.previous_name = receipt.machine.replace(new_name.clone());
            }
        }
        if let Some(masker) = self.masker {
            let mask = |s: &mut String| *s = masker.mask_str(s);
            mask(&mut receipt.stdout);
            mask(&mut receipt.stderr);
            if let Some(name) = &mut receipt.machine {
                mask(name);
            }
            if let Some(old) = &mut receipt.previous_name {
                mask(old);
            }
            if let Some(probe) = &mut receipt.probe {
                mask(&mut probe.system.system);
                mask(&mut probe.system.arch);
                if let Some(status) = &mut probe.link_status {
                    mask(status);
                }
            }
            for row in &mut receipt.machines {
                mask(&mut row.machine);
                mask(&mut row.command);
                if let Some(status) = &mut row.link_status {
                    mask(status);
                }
                if let Some(probe) = &mut row.cached_probe {
                    mask(&mut probe.system);
                    mask(&mut probe.arch);
                }
            }
        }
        if let Some(code) = error {
            let mut reply = Reply::fail(&code, receipt.stderr.trim(), phase);
            reply.body["error"]["cli_status"] = json!(receipt.cli_status);
            reply.body["data"] = json!(receipt);
            return Err(reply);
        }
        Ok(receipt)
    }
}
