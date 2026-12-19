//! Process observations use the store selected by the host. Only the
//! active caller supplies authority. A saved reference contributes identity.
use super::{native::Runner, Error, ExecutionRef, Host, ProcessRef, Reply, StoreRef};
use crate::vault::mask::mask_json_value;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    borrow::Cow,
    io,
    os::fd::BorrowedFd,
    path::{Path, PathBuf},
    sync::OnceLock,
    time::Duration,
};

mod tree;
pub use tree::{ProcessRow, ProcessRows, ProcessTree, TreeFailure};
mod stats;
pub use stats::{ResourceSample, ResourceSampler};
mod wait;
pub use wait::ExecutionExit;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ProcessState {
    Created,
    Running,
    Exited,
    Failed,
    Lost,
    Unknown,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProcessObservation {
    pub id: ProcessRef,
    pub store: StoreRef,
    pub name: Option<String>,
    pub state: ProcessState,
    #[serde(rename = "type")]
    pub kind: String,
    pub execution: Option<ExecutionRef>,
    pub start_ns: Option<String>,
    pub pid: Option<i32>,
    pub broker_pid: Option<i32>,
    pub exit_code: Option<u8>,
    pub term_signal: Option<u8>,
    pub records_exit: bool,
    pub auto_remove: bool,
    pub console: bool,
}

/// The native adapter copies an observation and the private evidence used
/// by a wait from one record. Neither the watch PID nor the history is a grant.
pub struct ProcessRecord {
    pub acp: bool,
    pub multi: bool,
    pub observed: ProcessObservation,
    pub watch_pid: i32,
    pub recent: String,
}

pub trait ProcessWatch {
    fn wait(&mut self, timeout: Duration) -> io::Result<()>;
}

/// Matches bm_process_view in app.h.
#[repr(i32)]
#[derive(Clone, Copy)]
pub enum ProcessView {
    Observe = 0,
    Info = 1,
    Inspect = 2,
    InspectMasked = 3,
}

#[repr(i32)]
#[derive(Clone, Copy)]
pub enum ProcessScope {
    Default = 0,
    User,
    System,
    Both,
}

#[derive(Serialize)]
pub struct ProcessSummary {
    pub id: String,
    pub name: Option<String>,
    pub r#type: Option<String>,
    pub user: Option<String>,
    pub shell: Option<String>,
    pub command: Option<String>,
    pub argv: Option<Vec<String>>,
    pub pid: Option<i32>,
    pub state: String,
    pub saved: Option<bool>,
}

/// Native bindings for a host-selected store. A watch listens for record
/// changes, process exit and the caller's cancellation descriptor.
pub trait ProcessSource: Sync + super::RecordSource {
    /// Use the same boot identity as the process record writer.
    fn boot_id(&self) -> Option<String> {
        platform_boot_id()
    }

    /// True when the application recognizes an agent in the caller's ancestry.
    fn agent_origin(&self) -> bool {
        false
    }

    /// Check live ancestry without relying on an MCP session or caller-supplied ID.
    fn managed_agent(&self) -> bool {
        false
    }

    /// Resolve the current host through process ancestry, without a caller-supplied ID.
    fn caller(&self, _dir: &Path) -> io::Result<Option<ProcessObservation>> {
        Ok(None)
    }

    /// Only the privileged application adapter can select the system store.
    fn system_directory(&self) -> Option<PathBuf> {
        None
    }
    /// A missing filter permits every visible ID. An empty filter permits none.
    fn list(
        &self,
        dir: &Path,
        scope: ProcessScope,
        all: bool,
        name: Option<&str>,
        allowed: Option<&[String]>,
    ) -> io::Result<Vec<ProcessSummary>>;
    fn read(&self, dir: &Path, target: &str) -> io::Result<ProcessRecord>;
    fn edit(
        &self,
        dir: &Path,
        system: bool,
        action: super::RecordEdit<'_>,
        target: &str,
        admit: &dyn Fn() -> bool,
    ) -> Result<super::EditedRecord, super::RecordFailure>;
    fn purge(
        &self,
        dir: &Path,
        admit: &dyn Fn() -> bool,
    ) -> Result<(super::PurgeCounts, i32, String), super::RecordFailure>;
    fn remove(
        &self,
        dir: &Path,
        system: bool,
        action: super::Removal,
        target: &str,
        admit: &dyn Fn() -> bool,
    ) -> Result<super::RemovedRecord, super::RecordFailure>;
    fn message_route(
        &self,
        dir: &Path,
        session: Option<&str>,
        target: &str,
    ) -> io::Result<super::MessageRoute>;
    fn read_inbox(
        &self,
        dir: &Path,
        cancel: Option<BorrowedFd<'_>>,
        sink: &mut super::InboxSink<'_>,
    ) -> Result<(), super::InboxFailure>;
    fn message_inbox(&self, dir: &Path, name: &str, from: &str, text: &str) -> io::Result<()>;
    fn message_wire(
        &self,
        route: &super::MessageRoute,
        safe: bool,
        text: &str,
    ) -> io::Result<Vec<u8>>;
    fn messages(
        &self,
        dir: &Path,
        user_dir: &Path,
        target: &ProcessObservation,
        id: Option<&str>,
        sink: &mut super::MessageSink<'_>,
    ) -> io::Result<()>;
    fn terminal(
        &self,
        dir: &Path,
        target: &ProcessObservation,
    ) -> io::Result<Box<dyn super::terminal::Endpoint>>;
    fn sampler(
        &self,
        dir: &Path,
        target: &str,
    ) -> io::Result<(ProcessRecord, Box<dyn ResourceSampler>)>;
    fn ports(&self, dir: &Path, target: &str) -> io::Result<(ProcessRecord, Vec<String>, bool)>;
    fn details(&self, dir: &Path, target: &str, view: ProcessView) -> io::Result<Value>;
    /// Sources with native snapshots return the identity from the same read as the details.
    fn details_with_identity(
        &self,
        dir: &Path,
        target: &str,
        view: ProcessView,
    ) -> io::Result<(Option<ProcessObservation>, Value)> {
        self.details(dir, target, view).map(|data| (None, data))
    }
    /// Release the name of an exited --rm process if it still has this execution.
    fn settle(&self, dir: &Path, execution: &ExecutionRef);
    fn removed(&self, dir: &Path, wanted: &ExecutionRef) -> io::Result<Option<super::Completion>>;
    fn store_id(&self, dir: &Path) -> io::Result<StoreRef>;
    fn watch<'a>(
        &self,
        dir: &Path,
        pid: i32,
        cancel: BorrowedFd<'a>,
    ) -> io::Result<Box<dyn ProcessWatch + 'a>>;
}

fn platform_boot_id() -> Option<String> {
    #[cfg(target_os = "linux")]
    {
        std::fs::read_to_string("/proc/sys/kernel/random/boot_id")
            .ok()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
    }
    #[cfg(not(target_os = "linux"))]
    None
}

pub(crate) fn current_boot_id() -> Option<String> {
    SOURCE
        .get()
        .map_or_else(platform_boot_id, |source| source.boot_id())
}

static SOURCE: OnceLock<&'static dyn ProcessSource> = OnceLock::new();
pub(crate) fn managed_agent_caller() -> bool {
    SOURCE.get().is_some_and(|source| source.managed_agent())
}

pub fn install_process_source(
    source: &'static dyn ProcessSource,
) -> Result<(), &'static dyn ProcessSource> {
    SOURCE.set(source)
}

fn unavailable() -> Reply {
    Reply::fail(
        "unavailable",
        "This host has no local process store.",
        "resolve",
    )
}

pub(super) fn error(err: io::Error) -> Reply {
    let (code, msg) = match err.kind() {
        io::ErrorKind::NotFound => (
            "not_found",
            "The process record is missing. Check its ID and store.",
        ),
        io::ErrorKind::AlreadyExists => (
            "ambiguous",
            "Several process records match. Use a full process ID.",
        ),
        io::ErrorKind::InvalidInput => ("invalid_target", "Use a local process name or ID."),
        _ => (
            "observation_failed",
            "Cannot read the process record or the store identity.",
        ),
    };
    Reply::fail(code, msg, "resolve")
}

fn query_error(err: io::Error) -> Reply {
    let mut reply = error(err);
    let status = match reply.body["error"]["code"].as_str() {
        Some("not_found") => 5,
        Some("ambiguous") => 6,
        _ => 3,
    };
    reply.body["error"]["cli_status"] = serde_json::json!(status);
    reply
}

fn denied(_: Error) -> Reply {
    Reply::fail(
        "access_denied",
        "This session cannot access that process.",
        "resolve",
    )
}

impl Host {
    /// Resolve once and copy the current state. Older records and processes
    /// that have never started have no durable execution reference.
    pub fn observe_process(&mut self, target: &str) -> Result<ProcessObservation, Reply> {
        self.refresh_mask()?;
        let runner = Runner::new(&self.config, Some(&self.masker));
        let result = runner.process(target, "info")?.observed;
        self.output_guard().check()?;
        Ok(result)
    }
}

impl Runner<'_> {
    pub(super) fn local_processes(&self, target: &str) -> Option<&'static dyn ProcessSource> {
        if !self.config.store_dir.is_absolute()
            || target.contains('@')
            || (target.starts_with("system:") && !self.system_allowed())
        {
            return None;
        }
        SOURCE.get().copied()
    }

    pub(super) fn system_allowed(&self) -> bool {
        self.config.system_processes
    }

    fn lookup<T>(
        &self,
        source: &dyn ProcessSource,
        target: &str,
        read: impl Fn(&Path) -> io::Result<T>,
    ) -> io::Result<T> {
        self.lookup_scoped(source, target, read)
            .map(|(value, _)| value)
    }

    fn lookup_scoped<T>(
        &self,
        source: &dyn ProcessSource,
        target: &str,
        read: impl Fn(&Path) -> io::Result<T>,
    ) -> io::Result<(T, bool)> {
        if self.system_allowed() && !target.starts_with("user:") {
            if let Some(system) = source.system_directory() {
                match read(&system) {
                    Err(e)
                        if e.kind() == io::ErrorKind::NotFound
                            && !target.starts_with("system:") => {}
                    other => return other.map(|value| (value, true)),
                }
            }
        }
        read(&self.config.store_dir).map(|value| (value, false))
    }

    // A reference selects only among stores the host already has permission
    // to inspect. Never use a path supplied by a client.
    pub(super) fn process_scope(
        &self,
        source: &dyn ProcessSource,
        store: &StoreRef,
    ) -> Result<(Cow<'_, Path>, bool), Reply> {
        if self.system_allowed() {
            if let Some(system) = source.system_directory() {
                if &source.store_id(&system).map_err(error)? == store {
                    return Ok((Cow::Owned(system), true));
                }
            }
        }
        Ok((Cow::Borrowed(&self.config.store_dir), false))
    }

    pub(super) fn process_directory(
        &self,
        source: &dyn ProcessSource,
        store: &StoreRef,
    ) -> Result<Cow<'_, Path>, Reply> {
        self.process_scope(source, store)
            .map(|(directory, _)| directory)
    }

    pub(super) fn authorize_process(&self, verb: &str, token: &str) -> Result<(), Reply> {
        if token.is_empty() || token.starts_with('-') || token.contains('\0') {
            return Err(Reply::fail(
                "invalid_target",
                "Provide a process name or ID.",
                "resolve",
            ));
        }
        self.config
            .check(&[verb.into(), token.into()])
            .map_err(denied)
    }

    /// Resolve through the reference's store. The caller checks the
    /// execution ID before using the current record for its operation.
    pub(super) fn execution_record(
        &self,
        verb: &str,
        phase: &str,
        wanted: &ExecutionRef,
    ) -> Result<(ProcessObservation, bool), Reply> {
        self.authorize_process(verb, wanted.process.id())?;
        let source = self
            .local_processes(wanted.process.id())
            .ok_or_else(|| Reply::fail("unavailable", "No local process source.", phase))?;
        let (dir, system) = self.process_scope(source, &wanted.store)?;
        if source.store_id(&dir).map_err(error)? != wanted.store {
            let mut err = Reply::fail(
                "store_changed",
                "The execution belongs to a different process store.",
                phase,
            );
            err.body["error"]["cli_status"] = serde_json::json!(5);
            return Err(err);
        }
        let record = source
            .read(&dir, wanted.process.id())
            .map_err(error)?
            .observed;
        Ok((record, system))
    }

    pub(super) fn process(&self, target: &str, verb: &str) -> Result<ProcessRecord, Reply> {
        self.scoped_process(target, verb).map(|(record, _)| record)
    }

    /// Return the selected store scope with the record so a worker never
    /// needs to resolve the caller's name or prefix a second time.
    pub(super) fn scoped_process(
        &self,
        target: &str,
        verb: &str,
    ) -> Result<(ProcessRecord, bool), Reply> {
        let source = self.local_processes(target).ok_or_else(unavailable)?;
        self.authorize_process(verb, target)?;
        let (mut record, system) = self
            .lookup_scoped(source, target, |dir| source.read(dir, target))
            .map_err(error)?;
        if let (Some(masker), Some(name)) = (self.masker, &mut record.observed.name) {
            *name = masker.mask_str(name);
        }
        Ok((record, system))
    }

    pub(super) fn process_ports(&self, target: &str) -> Result<Option<Reply>, Reply> {
        let Some(source) = self.local_processes(target) else {
            return Ok(None);
        };
        self.authorize_process("ports", target)?;
        let (record, mut ports, partial) =
            match self.lookup(source, target, |dir| source.ports(dir, target)) {
                Ok(result) => result,
                Err(e) if e.kind() == io::ErrorKind::Unsupported => {
                    return Err(Reply::fail(
                        "unavailable",
                        "This host cannot list ports for this process.",
                        "process.ports",
                    ))
                }
                Err(e) if e.kind() == io::ErrorKind::PermissionDenied => {
                    return Err(Reply::fail(
                        "access_denied",
                        "Cannot read the process socket descriptors.",
                        "process.ports",
                    ))
                }
                Err(e) if e.raw_os_error() == Some(libc::EIO) => {
                    return Err(Reply::fail(
                        "observation_failed",
                        "Cannot determine the listening ports for this process.",
                        "process.ports",
                    ))
                }
                Err(e) => return Err(query_error(e)),
            };
        if let Some(mask) = self.masker {
            for port in &mut ports {
                *port = mask.mask_str(port);
            }
        }
        let mut stdout = ports.join("\n");
        if !ports.is_empty() {
            stdout.push('\n');
        }
        Ok(Some(Reply::ok(
            serde_json::json!({"process":record.observed.id,"store":record.observed.store,
                "execution":record.observed.execution,"ports":ports,"partial":partial,"stdout":stdout,"stderr":"","cli_status":0}),
        )))
    }

    pub(super) fn process_list(&self, x: &Value) -> Result<Option<Reply>, Reply> {
        let Some(source) = self.local_processes("") else {
            return Ok(None);
        };
        self.config.check(&["list".into()]).map_err(denied)?;
        let user_only = !self.system_allowed() && unsafe { libc::geteuid() } == 0;
        let scope = match x["store"].as_str() {
            Some("system" | "both") if user_only => {
                return Err(Reply::fail(
                    "access_denied",
                    "This host only lists the user store.",
                    "resolve",
                ))
            }
            _ if user_only => ProcessScope::User,
            Some("user") => ProcessScope::User,
            Some("system") => ProcessScope::System,
            Some("both") => ProcessScope::Both,
            _ => ProcessScope::Default,
        };
        let records = source
            .list(
                &self.config.store_dir,
                scope,
                x["all"] == true,
                x["name"].as_str(),
                None,
            )
            .map_err(error)?;
        let mut data = serde_json::json!({"records":records});
        if let Some(mask) = self.masker {
            mask_json_value(&mut data, mask);
        }
        Ok(Some(Reply::ok(data)))
    }

    pub(super) fn process_info(&self, target: &str, phase: &str) -> Result<Value, Reply> {
        match self.process_details(target, "info")? {
            Some(data) => Ok(data),
            None => self.external_process_info(target, phase),
        }
    }

    pub(super) fn external_process_info(&self, target: &str, phase: &str) -> Result<Value, Reply> {
        self.command(
            &["info".into(), "--json".into(), target.into()],
            None,
            phase,
        )?
        .json()
    }

    pub(super) fn process_details(&self, target: &str, verb: &str) -> Result<Option<Value>, Reply> {
        let Some(source) = self.local_processes(target) else {
            return Ok(None);
        };
        self.authorize_process(verb, target)?;
        let view = match verb {
            "inspect" => ProcessView::Inspect,
            _ => ProcessView::Info,
        };
        let (observed, mut data) = self
            .lookup(source, target, |dir| {
                source.details_with_identity(dir, target, view)
            })
            .map_err(query_error)?;
        if let Some(mask) = self.masker {
            mask_json_value(&mut data, mask);
        }
        if verb == "inspect" {
            data = serde_json::json!({"record":data,"stderr":"","cli_status":0});
            render_query("process.inspect", &mut data);
        }
        if let Some(record) = observed {
            // The info renderer already uses store for the user/system selection.
            let store_key = if verb == "inspect" {
                "store"
            } else {
                "store_id"
            };
            data[store_key] = serde_json::json!(record.store);
            data["process"] = serde_json::json!(record.id);
            data["execution"] = serde_json::json!(record.execution);
        }
        Ok(Some(data))
    }
}

// Render compatibility JSON only after the last mask. A quoted value can
// match in the decoded record and disappear from a scan of serialized JSON.
pub(super) fn render_query(action: &str, data: &mut Value) {
    let stdout = match action {
        "process.inspect" => format!("[\n{}\n]\n", data["record"]),
        "process.stats" => format!("{}\n", data["stats"]),
        _ => return,
    };
    data["stdout"] = Value::String(stdout);
}
