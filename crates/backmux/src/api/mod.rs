//! Process, recording, workspace and agent operations for one caller.
//!
//! Keep a host for the lifetime of a connection or local application session.
//! Operation and investigation handles belong to that host. Durable references
//! identify stored records independently of the transport and the caller.

mod actions;
#[cfg(feature = "ai")]
mod agents;
#[cfg(any(not(feature = "ai"), not(feature = "monty"), not(feature = "web"), not(feature = "http")))]
mod disabled;
#[cfg(not(feature = "ai"))]
use disabled::agents;
mod application;
mod caller;
pub(crate) mod catalog;
mod collaboration;
mod console;
mod console_search;
mod dispatch;
mod execution;
mod history;
#[cfg(feature = "monty")]
pub mod script;
#[cfg(not(feature = "monty"))]
pub use disabled::script;
pub mod launch;
mod layout;
mod logs;
mod machines;
mod masking;
pub(crate) mod native;
mod operations;
mod pane;
mod peer;
#[cfg(feature = "http")]
mod peer_api;
#[cfg(not(feature = "http"))]
#[allow(unused_imports)]
use disabled::peer_api;
mod persona_api;
mod private;
#[cfg(feature = "ai")]
pub(crate) use process::managed_agent_caller;
mod process;
pub(crate) mod projects;
mod requests;
mod purge;
mod record_edit;
mod record_failure;
mod recording;
mod records;
mod references;
mod removal;
mod reply;
mod retention;
mod screen;
mod services;
pub(crate) mod settings;
#[cfg(feature = "web")]
mod web;
#[cfg(feature = "ai")]
pub(crate) mod tasks;
#[cfg(not(feature = "ai"))]
use disabled::tasks;
pub mod terminal;
#[cfg(feature = "ai")]
pub mod upstreams;
#[cfg(not(feature = "ai"))]
pub use disabled::upstreams;
mod validation;
mod workspace;

use crate::vault::{mask::SecretMasker, Vault};
use serde_json::Value;
use std::{fmt, path::PathBuf, sync::Arc, time::Duration};

#[cfg(feature = "ai")]
pub use crate::bmux::journal::{HistoryCursor, HistoryPage, InferenceHistory};
pub use application::Application;
pub use caller::CallerScope;
pub use catalog::{install_command_help, CommandHelp};
pub use collaboration::chat_log::linked_machines;
pub use collaboration::audience::{addressed_text, message_channel};
pub use collaboration::delivery::{DeliveryStatus, MessageReceipt, MessageRoute};
pub use collaboration::inbox::{InboxFailure, InboxMessage, InboxReceipt, InboxSink};
pub use collaboration::received::{
    MessageContent, MessageHistory, MessageSink, MessageStatus, ReceivedMessage,
};
pub use console::ConsoleProbe;
#[cfg(feature = "ai")]
pub(crate) use dispatch::CommandResult;
pub use dispatch::{EventReader, PendingRead, Subscription};
pub use execution::{Completion, ExecutionId, ExecutionRef, StoreRef};
pub use layout::{install_layout_editor, LayoutEdit, LayoutEditor, LayoutFailure, LayoutReceipt};
pub use logs::{install_log_reader, LogReader, LogReceipt, LogSink, LogSnapshot};
pub use machines::{
    install_machine_service, CachedProbe, Machine, MachineAction, MachineProbe, MachineReceipt,
    MachineRename, MachineService,
};
pub use operations::OperationHandle;
pub use pane::{install_linked_holder, LinkedHolder, PaneAttachment, PanePlacement, PanePlan};
pub use peer::{install_peer_resolver, PeerResolver};
pub use process::{
    install_process_source, ExecutionExit, ProcessObservation, ProcessRecord, ProcessRow,
    ProcessRows, ProcessScope, ProcessSource, ProcessState, ProcessSummary, ProcessTree,
    ProcessView, ProcessWatch, ResourceSample, ResourceSampler, TreeFailure,
};
pub use purge::{PurgeCounts, PurgeReceipt};
pub use record_edit::{EditedRecord, LaunchSetting, RecordEdit, RecordEditReceipt};
pub use record_failure::RecordFailure;
pub use recording::{
    install_renderer, RecordedRun, RecordedRuns, RecordingView, RenderFormat, Renderer,
    ScreenHandle, SearchBookmark, ViewLease, ViewRequest,
};
pub use records::{
    install_layout_list, install_layout_reader, LayoutEntry, LayoutList, LayoutReader,
};
pub use references::{OccurrenceRef, ProcessRef, ProcessTarget, RunRef, SessionRef};
pub use removal::{Removal, RemovalReceipt, RemovedRecord};
pub use reply::Reply;
pub use retention::{
    RecordSource, RecordSummary, RetentionChange, RetentionItem, RetentionReceipt, RetentionUpdate,
};
pub use services::BMUX_CATALOG;
pub(crate) use services::client_method;
pub use settings::{
    install_settings_service, SettingAction, SettingOutcome, SettingReceipt, SettingsService,
};
pub use workspace::{install_workspace_exchange, TerminalSelection, WorkspaceExchange};
pub(crate) const DEFAULT_CALL_TIMEOUT: Duration = Duration::from_secs(30);
pub(crate) const MAX_CALL_TIMEOUT: Duration = Duration::from_secs(600);

/// Trusted launch configuration. A request cannot change its own scope.
#[derive(Clone, Debug)]
pub struct Config {
    pub session_id: String,
    pub store_dir: PathBuf,
    /// Permit the native root-managed store when the application also has root access.
    pub system_processes: bool,
    pub vault_path: Option<PathBuf>,
    pub upstream_registry: Option<upstreams::RegistrySnapshot>,
    pub backmux_bin: String,
    pub verbs: Vec<String>,
    pub control: bool,
    pub caller: CallerScope,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            session_id: "default".into(),
            store_dir: Default::default(),
            system_processes: false,
            vault_path: None,
            upstream_registry: None,
            backmux_bin: "backmux".into(),
            verbs: vec![],
            control: true,
            caller: Default::default(),
        }
    }
}

/// An invalid request or failure to establish the host service. Once an
/// action runs, the result describes its status and any partial effects.
#[derive(Debug)]
pub enum Error {
    InvalidArg(String),
    Io(String),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidArg(s) => f.write_str(s),
            Self::Io(s) => write!(f, "I/O error: {s}"),
        }
    }
}
impl std::error::Error for Error {}

// A fresh sequence keeps a handle from a previous connection from naming
// the first operation or search on this one. The host still owns all access.
struct HandleIds(u64);

impl Default for HandleIds {
    fn default() -> Self {
        Self(rand::random::<u64>() >> 1)
    }
}

impl HandleIds {
    fn issue(&mut self) -> u64 {
        self.0 += 1;
        self.0
    }
}

pub struct Host {
    background_timeout: Option<Duration>,
    pub(crate) config: Config,
    pub(crate) vault: Option<Vault>,
    pub(crate) masker: Arc<SecretMasker>,
    vault_revision: masking::VaultRevision,
    operations: operations::Operations,
    agents: agents::Sessions,
    searches: recording::Searches,
    lifetime: Arc<()>,
}

impl Host {
    pub fn open(config: Config) -> Result<Self, Error> {
        let mut host = Self {
            background_timeout: Some(Duration::from_secs(86400)),
            config,
            vault: None,
            vault_revision: Default::default(),
            masker: Arc::default(),
            operations: Default::default(),
            agents: Default::default(),
            searches: Default::default(),
            lifetime: Arc::new(()),
        };
        if host.config.vault_path.is_some() {
            host.refresh_output()?;
        }
        Ok(host)
    }

    pub fn config(&self) -> &Config {
        &self.config
    }

    /// Release outstanding readers and cancel active work at end of input.
    pub fn close(&mut self) {
        self.lifetime = Arc::new(());
        self.operations.close();
        self.agents = Default::default();
        self.searches.close();
    }
}

/// The receiving compositor validates requests independently of the client.
pub fn valid_workspace_request(name: &str, args: &Value) -> bool {
    catalog::registry().iter().any(|a| {
        a["name"] == name
            && (a["group"] == "workspace" && !name.ends_with(".open")
                || matches!(name, "layout.load" | "layout.save"))
            && catalog::valid(&a["inputSchema"], args)
    })
}

#[cfg(test)]
mod tests;
