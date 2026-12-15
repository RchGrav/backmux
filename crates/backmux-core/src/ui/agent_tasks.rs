//! Background threads for non-blocking ACP registry load, archive install,
//! and default-agent startup in `backmux interface`, with real cancellation.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::sync::Arc;
use std::thread;

use super::agent_cmd::{
    backmux_output, handle_default_cmd, plan, resolve_launch_policy_and_sandbox, start_broker,
    AgentPlan,
};
use super::session_mgr::save_session_name;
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

pub enum StartOutcome {
    Started {
        target: SessionTarget,
        started: bool,
        registry_changed: bool,
        alias_note: Option<String>,
    },
    NeedsInstall(PickerAction),
}

pub type PendingStartResult = Result<StartOutcome, String>;

pub struct LoadedRegistry {
    pub entries: Vec<AgentEntry>,
    pub allow_local_archive: bool,
    pub default_agent: Option<String>,
}

pub enum PendingTask {
    History {
        rx: Receiver<Result<super::project_history::ResultPage,String>>,
        cancel: Arc<crate::acp::probe::CancelPipe>,
    },
    Start {
        agent_id: String,
        rx: Receiver<PendingStartResult>,
        cancel: Arc<AtomicBool>,
        handle: Option<thread::JoinHandle<()>>,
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
    History(Result<super::project_history::ResultPage,String>),
    Pending(PendingTask),
    Start(PendingStartResult),
    RegistryCommand { args: Vec<String>, loaded: LoadedRegistry },
    Install { agent_id: String, result: Result<InstallOutcome, String> },
    Disconnected(&'static str),
}

impl PendingTask {
    #[allow(clippy::too_many_arguments)]
    pub fn spawn_start(
        store: PathBuf,
        home: PathBuf,
        cwd: PathBuf,
        agent_id: String,
        client_name: String,
        desired_policy: Option<PolicyChoice>,
        session_name: Option<String>,
        add_dirs: Vec<String>,
        launch_policy: Option<String>,
        wake: Option<WakeSender>,
    ) -> Self {
        let cancel = Arc::new(AtomicBool::new(false));
        let flag = Arc::clone(&cancel);
        let (tx, rx) = mpsc::channel();
        let bg_id = agent_id.clone();
        let handle = thread::spawn(move || {
            let _ = tx.send(resolve_default_start(
                &store,
                &home,
                &cwd,
                &bg_id,
                client_name,
                desired_policy,
                session_name.as_deref(),
                &add_dirs,
                launch_policy.as_deref(),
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
            handle: Some(handle),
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
            Self::History { cancel, .. } => {
                cancel.cancel();
                "History search cancelled."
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

    /// Cancels the task and, for an in-flight broker start, waits for the
    /// thread to finish so any broker it just spawned is ended before exit.
    pub fn cancel_and_join_on_exit(self) {
        match self {
            Self::Start { cancel, handle, .. } => {
                cancel.store(true, Ordering::Relaxed);
                if let Some(h) = handle {
                    let _ = h.join();
                }
            }
            other => {
                let _ = other.cancel_and_notice();
            }
        }
    }

    pub fn poll(self) -> TaskFinished {
        match self {
            Self::Start {
                agent_id,
                rx,
                cancel,
                handle,
            } => match rx.try_recv() {
                Ok(res) => TaskFinished::Start(res),
                Err(TryRecvError::Empty) => TaskFinished::Pending(Self::Start {
                    agent_id,
                    rx,
                    cancel,
                    handle,
                }),
                Err(TryRecvError::Disconnected) => {
                    TaskFinished::Disconnected("Agent startup ended.")
                }
            },
            Self::History { rx, cancel } => match rx.try_recv() {
                Ok(page) => TaskFinished::History(page),
                Err(TryRecvError::Empty) => TaskFinished::Pending(Self::History { rx, cancel }),
                Err(TryRecvError::Disconnected) => TaskFinished::Disconnected("History search failed."),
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
    OpenPicker(Box<AgentPicker>),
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
        Ok(AgentPlan::Picker) => RegistryResolution::OpenPicker(Box::new(AgentPicker::new(
            loaded.entries,
            loaded.default_agent,
            loaded.allow_local_archive,
        ))),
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
                        AgentAvailability::InstalledNeedsAdapter { method, .. } => {
                            let act = match prepare_install_action(
                                &entry.agent,
                                &method,
                                home,
                                loaded.allow_local_archive,
                            ) {
                                PickerAction::Prompt(prompt) => {
                                    PickerAction::InstallBackground(prompt)
                                }
                                other => other,
                            };
                            RegistryResolution::PickerAction(act)
                        }
                        AgentAvailability::Available(method) => RegistryResolution::PickerAction(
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

/// Starts a fresh ACP broker for `agent_id` in `cwd` with controller role.
/// Opening the interface never auto-attaches to an already-running broker.
/// Honors `cancel` so a cancelled startup never leaves a broker running.
/// Returns `(target, started, registry_changed)`.
#[allow(clippy::too_many_arguments)]
pub(super) fn resolve_default_start(
    store: &Path,
    home: &Path,
    cwd: &Path,
    agent_id: &str,
    client_name: String,
    desired_policy: Option<PolicyChoice>,
    session_name: Option<&str>,
    add_dirs: &[String],
    launch_policy: Option<&str>,
    cancel: &AtomicBool,
) -> PendingStartResult {
    if cancel.load(Ordering::Relaxed) {
        return Err("Agent startup cancelled.".to_string());
    }
    let cwd_str = cwd.to_string_lossy().into_owned();
    let path_var = std::env::var("PATH").unwrap_or_default();
    let reg = load_registry_env_cancellable(home, cancel);
    let entries = detect_registry_agents(&reg, &path_var, home, &Platform::current());
    let entry = entries
        .iter()
        .find(|e| e.agent.id.eq_ignore_ascii_case(agent_id))
        .or_else(|| entries.iter().find(|e| same_harness_or_id(&e.agent.id, agent_id)));
    if let Some(e) = entry {
        if let AgentAvailability::InstalledNeedsAdapter { method, .. } = &e.availability {
            let allow_local = std::env::var_os("BACKMUX_ALLOW_LOCAL_ARCHIVE").is_some();
            return Ok(StartOutcome::NeedsInstall(prepare_install_action(
                &e.agent,
                method,
                home,
                allow_local,
            )));
        }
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
    let (launch_pol, sb_mode) = resolve_launch_policy_and_sandbox(launch_policy, false);
    let (receipt, alias_note) = start_broker(crate::acp::launch::OperatorBroker {
        store, cwd, harness: agent_id, command: &[], policy: launch_pol.as_deref(),
        sandbox: sb_mode, session_name, add_dirs,
    })?;
    let started = receipt.broker.id().to_owned();
    if cancel.load(Ordering::Relaxed) {
        let _ = backmux_output(&["end", &started], cwd);
        let _ = backmux_output(&["wait", &started, "--exit", "--timeout", "5000"], cwd);
        return Err("Agent startup cancelled.".to_string());
    }
    if let Some(name) = session_name.filter(|s| !s.trim().is_empty()) {
        let _ = save_session_name(store, &started, name);
    }
    Ok(StartOutcome::Started {
        target: SessionTarget {
            broker_id: started,
            harness: agent_id.to_string(),
            machine: None,
            cwd: cwd_str,
            want_control: true,
            client_name,
            desired_policy,
        },
        started: true,
        registry_changed: changed,
        alias_note,
    })
}
