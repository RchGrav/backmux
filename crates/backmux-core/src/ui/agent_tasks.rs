//! Background threads for non-blocking ACP registry load, archive install,
//! and default-agent startup in `backmux interface`.

use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::thread;

use super::agent_cmd::resolve_default_start;
use super::agent_picker::InstallPrompt;
use super::session::SessionTarget;
use crate::acp::install::{install_agent, InstallOutcome};
use crate::acp::registry::{detect_registry_agents, load_registry, AgentEntry, Platform};

pub type PendingStartResult = Result<(SessionTarget, bool), String>;

pub struct LoadedRegistry {
    pub entries: Vec<AgentEntry>,
    pub allow_local_archive: bool,
    pub default_agent: Option<String>,
}

pub enum PendingTask {
    Start(Receiver<PendingStartResult>),
    RegistryCommand {
        args: Vec<String>,
        rx: Receiver<LoadedRegistry>,
    },
    Install {
        agent_id: String,
        rx: Receiver<Result<InstallOutcome, String>>,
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
    ) -> Self {
        let (tx, rx) = mpsc::channel();
        thread::spawn(move || {
            let _ = tx.send(resolve_default_start(&store, &home, &cwd, &agent_id, client_name));
        });
        Self::Start(rx)
    }

    pub fn spawn_registry(home: PathBuf, args: Vec<String>, default_agent: Option<String>) -> Self {
        let (tx, rx) = mpsc::channel();
        thread::spawn(move || {
            let path_var = std::env::var("PATH").unwrap_or_default();
            let reg = load_registry(&home);
            let allow_local_archive = reg.source_is_local_file;
            let entries = detect_registry_agents(&reg, &path_var, &home, &Platform::current());
            let _ = tx.send(LoadedRegistry {
                entries,
                allow_local_archive,
                default_agent,
            });
        });
        Self::RegistryCommand { args, rx }
    }

    pub fn spawn_install(home: PathBuf, prompt: InstallPrompt) -> Self {
        let agent_id = prompt.agent.id.clone();
        let (tx, rx) = mpsc::channel();
        thread::spawn(move || {
            let res = install_agent(
                &prompt.agent,
                &prompt.method,
                &home,
                true,
                prompt.allow_local_archive,
            );
            let _ = tx.send(res);
        });
        Self::Install { agent_id, rx }
    }

    pub fn cancel_notice(&self) -> &'static str {
        match self {
            Self::Start(_) => "Agent startup cancelled.",
            Self::RegistryCommand { .. } => "Agent registry load cancelled.",
            Self::Install { .. } => "Installation cancelled.",
        }
    }

    pub fn poll(self) -> TaskFinished {
        match self {
            Self::Start(rx) => match rx.try_recv() {
                Ok(res) => TaskFinished::Start(res),
                Err(TryRecvError::Empty) => TaskFinished::Pending(Self::Start(rx)),
                Err(TryRecvError::Disconnected) => TaskFinished::Disconnected("Agent startup ended."),
            },
            Self::RegistryCommand { args, rx } => match rx.try_recv() {
                Ok(loaded) => TaskFinished::RegistryCommand { args, loaded },
                Err(TryRecvError::Empty) => {
                    TaskFinished::Pending(Self::RegistryCommand { args, rx })
                }
                Err(TryRecvError::Disconnected) => {
                    TaskFinished::Disconnected("ACP registry load failed.")
                }
            },
            Self::Install { agent_id, rx } => match rx.try_recv() {
                Ok(result) => TaskFinished::Install { agent_id, result },
                Err(TryRecvError::Empty) => TaskFinished::Pending(Self::Install { agent_id, rx }),
                Err(TryRecvError::Disconnected) => {
                    TaskFinished::Disconnected("Installation ended.")
                }
            },
        }
    }
}
