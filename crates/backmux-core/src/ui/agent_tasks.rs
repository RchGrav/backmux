//! Background threads for non-blocking ACP registry load, archive install,
//! and default-agent startup in `backmux interface`, with real cancellation.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::sync::Arc;
use std::thread;

use super::agent_cmd::{
    backmux_output, handle_default_cmd, inspect_broker, plan, resolve_launch_policy_and_sandbox,
    running_brokers, start_broker, AgentPlan, BrokerRecord,
};
use super::agent_picker::{prepare_install_action, AgentPicker, InstallPrompt, PickerAction};
use super::commands::TranscriptEntry;
use super::config_picker::PolicyChoice;
use super::session::SessionTarget;
use super::setup::UiSettings;
use super::wakeup::WakeSender;
use crate::acp::harnesses::{find_harness, same_harness_or_id};
use crate::acp::install::{install_agent_cancellable, InstallOutcome};
use crate::acp::registry::{
    detect_registry_agents, load_registry_env_cancellable, AgentAvailability, AgentEntry, Platform,
};

pub type PendingStartResult = Result<(SessionTarget, bool, bool), String>;

pub struct LoadedRegistry {
    pub entries: Vec<AgentEntry>,
    pub allow_local_archive: bool,
    pub default_agent: Option<String>,
}

pub enum PendingTask {
    Start {
        agent_id: String,
        rx: Receiver<PendingStartResult>,
        cancel: Arc<AtomicBool>,
    },
    RegistryCommand {
        args: Vec<String>,
        rx: Receiver<LoadedRegistry>,
        cancel: Arc<AtomicBool>,
    },
    Install {
        agent_id: String,
        rx: Receiver<Result<InstallOutcome, String>>,
        cancel: Arc<AtomicBool>,
    },
}

pub enum TaskFinished {
    Pending(PendingTask),
    Start(PendingStartResult),
    RegistryCommand { args: Vec<String>, loaded: LoadedRegistry },
    Install { agent_id: String, result: Result<InstallOutcome, String> },
    Disconnected(&'static str),
}

impl PendingTask {
    pub fn spawn_start(
        store: PathBuf,
        home: PathBuf,
        cwd: PathBuf,
        agent_id: String,
        client_name: String,
        desired_policy: Option<PolicyChoice>,
        wake: Option<WakeSender>,
    ) -> Self {
        let cancel = Arc::new(AtomicBool::new(false));
        let flag = Arc::clone(&cancel);
        let (tx, rx) = mpsc::channel();
        let bg_id = agent_id.clone();
        thread::spawn(move || {
            let _ = tx.send(resolve_default_start(
                &store,
                &home,
                &cwd,
                &bg_id,
                client_name,
                desired_policy,
                &flag,
            ));
            if let Some(w) = wake {
                w.wake();
            }
        });
        Self::Start {
            agent_id,
            rx,
            cancel,
        }
    }

    /// True when this pending task is starting `agent_id`.
    pub fn is_starting_agent(&self, id: &str) -> bool {
        match self {
            Self::Start { agent_id, .. } => same_harness_or_id(agent_id, id),
            _ => false,
        }
    }

    pub fn spawn_registry(
        home: PathBuf,
        args: Vec<String>,
        default_agent: Option<String>,
        wake: Option<WakeSender>,
    ) -> Self {
        let cancel = Arc::new(AtomicBool::new(false));
        let flag = Arc::clone(&cancel);
        let (tx, rx) = mpsc::channel();
        thread::spawn(move || {
            let path_var = std::env::var("PATH").unwrap_or_default();
            let reg = load_registry_env_cancellable(&home, &flag);
            if flag.load(Ordering::Relaxed) {
                return;
            }
            let allow_local_archive = reg.source_is_local_file;
            let entries = detect_registry_agents(&reg, &path_var, &home, &Platform::current());
            let _ = tx.send(LoadedRegistry {
                entries,
                allow_local_archive,
                default_agent,
            });
            if let Some(w) = wake {
                w.wake();
            }
        });
        Self::RegistryCommand { args, rx, cancel }
    }

    pub fn spawn_install(home: PathBuf, prompt: InstallPrompt, wake: Option<WakeSender>) -> Self {
        let agent_id = prompt.agent.id.clone();
        let cancel = Arc::new(AtomicBool::new(false));
        let flag = Arc::clone(&cancel);
        let (tx, rx) = mpsc::channel();
        thread::spawn(move || {
            let res = install_agent_cancellable(
                &prompt.agent,
                &prompt.method,
                &home,
                true,
                prompt.allow_local_archive,
                &flag,
            );
            let _ = tx.send(res);
            if let Some(w) = wake {
                w.wake();
            }
        });
        Self::Install {
            agent_id,
            rx,
            cancel,
        }
    }

    /// Signals the background thread to cancel (killing any active download
    /// child and cleaning up staging dirs) and returns the UI notice.
    pub fn cancel_and_notice(self) -> &'static str {
        match self {
            Self::Start { cancel, .. } => {
                cancel.store(true, Ordering::Relaxed);
                "Agent startup cancelled."
            }
            Self::RegistryCommand { cancel, .. } => {
                cancel.store(true, Ordering::Relaxed);
                "Agent registry load cancelled."
            }
            Self::Install { cancel, .. } => {
                cancel.store(true, Ordering::Relaxed);
                "Installation cancelled."
            }
        }
    }

    pub fn poll(self) -> TaskFinished {
        match self {
            Self::Start {
                agent_id,
                rx,
                cancel,
            } => match rx.try_recv() {
                Ok(res) => TaskFinished::Start(res),
                Err(TryRecvError::Empty) => TaskFinished::Pending(Self::Start {
                    agent_id,
                    rx,
                    cancel,
                }),
                Err(TryRecvError::Disconnected) => {
                    TaskFinished::Disconnected("Agent startup ended.")
                }
            },
            Self::RegistryCommand { args, rx, cancel } => match rx.try_recv() {
                Ok(loaded) => TaskFinished::RegistryCommand { args, loaded },
                Err(TryRecvError::Empty) => {
                    TaskFinished::Pending(Self::RegistryCommand { args, rx, cancel })
                }
                Err(TryRecvError::Disconnected) => {
                    TaskFinished::Disconnected("ACP registry load failed.")
                }
            },
            Self::Install {
                agent_id,
                rx,
                cancel,
            } => match rx.try_recv() {
                Ok(result) => TaskFinished::Install { agent_id, result },
                Err(TryRecvError::Empty) => TaskFinished::Pending(Self::Install {
                    agent_id,
                    rx,
                    cancel,
                }),
                Err(TryRecvError::Disconnected) => {
                    TaskFinished::Disconnected("Installation ended.")
                }
            },
        }
    }
}

/// Resolution of a completed `/agent` registry background load.
pub enum RegistryResolution {
    Entries(Vec<TranscriptEntry>),
    OpenPicker(AgentPicker),
    PickerAction(PickerAction),
    Launch {
        harness: String,
        command: Vec<String>,
        policy: Option<String>,
        no_sandbox: bool,
        notice: Option<String>,
    },
    Attach(String),
}

/// Turns a completed `/agent` registry fetch into the action `AgentPane` executes.
pub fn resolve_registry_command(
    args: &[String],
    mut loaded: LoadedRegistry,
    home: &std::path::Path,
) -> RegistryResolution {
    let reg_ids: Vec<String> = loaded.entries.iter().map(|e| e.agent.id.clone()).collect();
    match plan(args, &[], &reg_ids) {
        Err(msg) => RegistryResolution::Entries(vec![TranscriptEntry::Notice(msg)]),
        Ok(AgentPlan::Default { value }) => {
            RegistryResolution::Entries(handle_default_cmd(value.as_deref(), &UiSettings::load(home)))
        }
        Ok(AgentPlan::Picker) => RegistryResolution::OpenPicker(AgentPicker::new(
            loaded.entries,
            loaded.default_agent,
            loaded.allow_local_archive,
        )),
        Ok(AgentPlan::Start {
            harness,
            command,
            policy,
            no_sandbox,
        }) => {
            if command.is_empty() {
                let pos = loaded
                    .entries
                    .iter()
                    .position(|e| e.agent.id.eq_ignore_ascii_case(&harness))
                    .or_else(|| {
                        loaded
                            .entries
                            .iter()
                            .position(|e| same_harness_or_id(&e.agent.id, &harness))
                    });
                if let Some(entry) = pos.map(|i| loaded.entries.swap_remove(i)) {
                    return match entry.availability {
                        AgentAvailability::InstalledNeedsAdapter { method, .. }
                        | AgentAvailability::Available(method) => RegistryResolution::PickerAction(
                            prepare_install_action(&entry.agent, &method, home, loaded.allow_local_archive),
                        ),
                        AgentAvailability::Unsupported(why) => {
                            RegistryResolution::Entries(vec![TranscriptEntry::Notice(format!(
                                "{} cannot be installed here: {why}.",
                                entry.agent.display_name()
                            ))])
                        }
                        AgentAvailability::Installed { registry_changed, .. } => {
                            RegistryResolution::Launch {
                                harness,
                                command,
                                policy,
                                no_sandbox,
                                notice: registry_changed
                                    .then(|| "registry changed; /agent to review".to_string()),
                            }
                        }
                    };
                }
            }
            RegistryResolution::Launch {
                harness,
                command,
                policy,
                no_sandbox,
                notice: None,
            }
        }
        Ok(AgentPlan::Attach { target }) => RegistryResolution::Attach(target),
    }
}

/// Resolves auto-start/auto-attach for `default_agent` in `cwd`: attaches as
/// an observer (`want_control: false`) to a matching running broker in `cwd`
/// if one exists (never stealing control from another pane), otherwise starts
/// a new one with control. Honors `cancel` so a cancelled startup never starts
/// a broker. Returns `(target, started, registry_changed)`.
#[allow(clippy::too_many_arguments)]
pub(super) fn resolve_default_start(
    store: &Path,
    home: &Path,
    cwd: &Path,
    agent_id: &str,
    client_name: String,
    desired_policy: Option<PolicyChoice>,
    cancel: &AtomicBool,
) -> Result<(SessionTarget, bool, bool), String> {
    if cancel.load(Ordering::Relaxed) {
        return Err("Agent startup cancelled.".to_string());
    }
    let cwd_str = cwd.to_string_lossy().into_owned();
    if let Some(rec) = find_running_broker_for_agent(store, agent_id, cwd) {
        return Ok((
            SessionTarget {
                broker_id: rec.id,
                harness: rec.harness,
                machine: rec.host,
                cwd: cwd_str,
                want_control: false,
                client_name,
                desired_policy,
            },
            false,
            false,
        ));
    }
    if cancel.load(Ordering::Relaxed) {
        return Err("Agent startup cancelled.".to_string());
    }
    let path_var = std::env::var("PATH").unwrap_or_default();
    let reg = load_registry_env_cancellable(home, cancel);
    let entries = detect_registry_agents(&reg, &path_var, home, &Platform::current());
    let entry = entries
        .iter()
        .find(|e| e.agent.id.eq_ignore_ascii_case(agent_id))
        .or_else(|| entries.iter().find(|e| same_harness_or_id(&e.agent.id, agent_id)));
    if entry.is_some_and(|e| e.needs_adapter()) {
        return Err(format!(
            "Default agent '{agent_id}' needs its ACP adapter installed. Run /agent to install it."
        ));
    }
    let installed = match entry {
        Some(e) => e.is_runnable(),
        None => find_harness(agent_id).is_some(),
    };
    let changed = entry.is_some_and(|e| e.registry_changed());
    if !installed {
        return Err(format!(
            "Default agent '{agent_id}' is not installed. Run /agent to install it."
        ));
    }
    if cancel.load(Ordering::Relaxed) {
        return Err("Agent startup cancelled.".to_string());
    }
    let (launch_pol, sb_mode) = resolve_launch_policy_and_sandbox(None, false);
    let started = start_broker(agent_id, &[], cwd, launch_pol.as_deref(), sb_mode)?;
    if cancel.load(Ordering::Relaxed) {
        let _ = backmux_output(&["end", &started], cwd);
        return Err("Agent startup cancelled.".to_string());
    }
    Ok(started).map(|id| {
        (
            SessionTarget {
                broker_id: id,
                harness: agent_id.to_string(),
                machine: None,
                cwd: cwd_str,
                want_control: true,
                client_name,
                desired_policy,
            },
            true,
            changed,
        )
    })
}

/// Finds a running broker for `harness` in `cwd`, if any.
fn find_running_broker_for_agent(
    store: &Path,
    harness: &str,
    cwd: &Path,
) -> Option<BrokerRecord> {
    let want_cwd = std::fs::canonicalize(cwd).unwrap_or_else(|_| cwd.to_path_buf());
    for id in running_brokers(store) {
        let Ok(rec) = inspect_broker(&id, cwd) else {
            continue;
        };
        if !same_harness_or_id(&rec.harness, harness) {
            continue;
        }
        if let Some(ref rec_cwd) = rec.cwd {
            let got =
                std::fs::canonicalize(rec_cwd).unwrap_or_else(|_| Path::new(rec_cwd).to_path_buf());
            if got == want_cwd {
                return Some(rec);
            }
        }
    }
    None
}
