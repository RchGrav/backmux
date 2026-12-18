//! Resolve once before publishing the operation. The snapshot owns the
//! descriptors even if the process changes its name during a follow.
use super::{LogSnapshot, MaskStream, ProcessRef, Reply, Runner, SecretMasker, LIMIT, READER};
use crate::{
    api::{ExecutionRef, Host, ProcessTarget, StoreRef},
    events::Notification,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{io, os::fd::AsFd, sync::Arc};

const ACTION: &str = "logs.read";

#[derive(Clone, Debug, Serialize)]
pub struct LogReceipt {
    pub process: ProcessRef,
    pub store: StoreRef,
    pub execution: Option<ExecutionRef>,
    pub stdout: String,
    pub stderr: String,
    pub cli_status: i32,
    pub stdout_bytes: u64,
    pub stderr_bytes: u64,
}

impl LogReceipt {
    pub(in crate::api) fn identify(&self, reply: &mut Reply) {
        let data = &mut reply.body["data"];
        data["process"] = json!(self.process);
        data["store"] = json!(self.store);
        data["execution"] = json!(self.execution);
    }
}

pub(in crate::api) struct BoundLog {
    pub(in crate::api) receipt: LogReceipt,
    pub(super) snapshot: Box<dyn LogSnapshot>,
}

fn failure(e: io::Error, phase: &str) -> Reply {
    let (code, message, status) = match e.raw_os_error() {
        Some(libc::ESTALE) => (
            "run_changed",
            "The execution changed. Use process.observe to check the current execution.",
            11,
        ),
        Some(libc::ENOENT | libc::ENODATA) => ("no_log", "This process has no retained log.", 5),
        Some(libc::EACCES | libc::ELOOP | libc::EPERM) => (
            "access_denied",
            "Backmux cannot open this log. Check file ownership and symbolic links.",
            1,
        ),
        _ => (
            "log_read",
            "Cannot read the process log or its output index.",
            1,
        ),
    };
    let mut r = Reply::fail(code, message, phase);
    r.body["error"]["cli_status"] = json!(status);
    r
}

impl Host {
    pub fn read_logs(&mut self, target: &str) -> Result<LogReceipt, Reply> {
        self.read_log_target(&ProcessTarget::Process(target.into()))
    }

    pub fn read_execution_logs(&mut self, target: &ExecutionRef) -> Result<LogReceipt, Reply> {
        self.read_log_target(&ProcessTarget::Execution(target.clone()))
    }

    pub fn read_log_target(&mut self, target: &ProcessTarget) -> Result<LogReceipt, Reply> {
        self.refresh_mask()?;
        let mut runner = Runner::new(&self.config, Some(&self.masker));
        runner.stream_masker = Some(&self.masker);
        let bound = runner
            .bind_log_target(target, ACTION)?
            .ok_or_else(|| Reply::fail("unsupported", "Use a local log target.", ACTION))?;
        let result = bound.read(&runner, false);
        self.output_guard().check()?;
        result
    }
}

impl Runner<'_> {
    pub(in crate::api) fn bind_log(
        &self,
        target: &Value,
        phase: &str,
    ) -> Result<Option<BoundLog>, Reply> {
        let selected = ProcessTarget::deserialize(target).map_err(|_| {
            Reply::fail(
                "invalid_target",
                "Use a process name, ID or execution reference.",
                phase,
            )
        })?;
        self.bind_log_target(&selected, phase)
    }

    fn bind_log_target(
        &self,
        target: &ProcessTarget,
        phase: &str,
    ) -> Result<Option<BoundLog>, Reply> {
        let token = match target {
            ProcessTarget::Process(token) => token,
            ProcessTarget::Execution(wanted) => {
                return self
                    .execution_log(wanted, phase)
                    .map(Some)
                    .map_err(|mut error| {
                        wanted.identify(&mut error);
                        error
                    });
            }
        };
        if self.local_processes(token).is_none() || READER.get().is_none() {
            return Ok(None);
        }
        let observed = self
            .process(token, "logs")
            .map_err(|mut r| {
                match r.body["error"]["code"].as_str() {
                    Some("not_found") => r.body["error"]["cli_status"] = json!(5),
                    Some("ambiguous") => r.body["error"]["cli_status"] = json!(6),
                    _ => {}
                }
                r
            })?
            .observed;
        self.open_log(observed, phase).map(Some)
    }

    fn execution_log(&self, wanted: &ExecutionRef, phase: &str) -> Result<BoundLog, Reply> {
        let (observed, _) = self.execution_record("logs", phase, wanted)?;
        if observed.execution.as_ref() != Some(wanted) {
            return Err(failure(io::Error::from_raw_os_error(libc::ESTALE), phase));
        }
        let mut bound = self.open_log(observed, phase)?;
        bound
            .snapshot
            .select_execution()
            .map_err(|e| failure(e, phase))?;
        Ok(bound)
    }

    fn open_log(
        &self,
        observed: crate::api::ProcessObservation,
        phase: &str,
    ) -> Result<BoundLog, Reply> {
        let (Some(source), Some(open)) = (self.local_processes(observed.id.id()), READER.get())
        else {
            return Err(Reply::fail(
                "unsupported",
                "Cannot open this execution log.",
                phase,
            ));
        };
        let directory = self.process_directory(source, &observed.store)?;
        let Some(snapshot) = open(&directory, &observed.id).map_err(|e| failure(e, phase))? else {
            return Err(failure(io::Error::from_raw_os_error(libc::ENOENT), phase));
        };
        let execution = observed.execution.as_ref().map_or("", |x| x.id.id());
        if snapshot.identity() != Some((observed.store.id(), execution)) {
            return Err(failure(io::Error::from_raw_os_error(libc::ESTALE), phase));
        }
        Ok(BoundLog {
            snapshot,
            receipt: LogReceipt {
                process: observed.id,
                store: observed.store,
                execution: observed.execution,
                stdout: String::new(),
                stderr: String::new(),
                stdout_bytes: 0,
                stderr_bytes: 0,
                cli_status: 0,
            },
        })
    }
}

struct Channel {
    mask: MaskStream,
    utf8: crate::utf8::Decoder,
}
impl Channel {
    fn new(mask: &Arc<SecretMasker>) -> Self {
        Self {
            mask: MaskStream::new(mask.clone()),
            utf8: Default::default(),
        }
    }
    fn decode(&mut self, bytes: Option<&[u8]>) -> String {
        let masked = match bytes {
            Some(chunk) => self.mask.push(chunk),
            None => self.mask.finish(),
        };
        self.utf8.push(masked, bytes.is_none())
    }
}

impl BoundLog {
    pub(in crate::api) fn read(
        mut self,
        runner: &Runner<'_>,
        follow: bool,
    ) -> Result<LogReceipt, Reply> {
        self.receipt.capture(runner, follow, |sink| {
            if follow {
                let wake = Notification::new().map_err(|e| failure(e, ACTION))?;
                let signal = wake.sender();
                runner.operation.unwrap().on_cancel(move || signal.wake());
                self.snapshot.follow(wake.as_fd(), sink)
            } else {
                self.snapshot.visit(sink)
            }
            .map_err(|e| failure(e, ACTION))
        })
    }
}

impl LogReceipt {
    pub(super) fn capture(
        mut self,
        runner: &Runner<'_>,
        follow: bool,
        visit: impl FnOnce(&mut super::LogSink<'_>) -> Result<(), Reply>,
    ) -> Result<Self, Reply> {
        let mask = runner
            .stream_masker
            .ok_or_else(|| Reply::fail("mask_unavailable", "Cannot mask the log.", ACTION))?;
        let mut channels = [Channel::new(mask), Channel::new(mask)];
        let stream = if follow {
            let op = runner.operation.ok_or_else(|| {
                Reply::fail(
                    "operation_required",
                    "Use an operation to follow a log.",
                    ACTION,
                )
            })?;
            Some(op)
        } else {
            None
        };
        let receipt = &mut self;
        let mut push = |err: bool, bytes: Option<&[u8]>| -> Result<(), Reply> {
            if runner.operation.is_some_and(|op| op.cancelled()) {
                return Err(Reply::new("cancelled", json!({})));
            }
            let text = channels[usize::from(err)].decode(bytes);
            if text.is_empty() {
                return Ok(());
            }
            let (channel, buffer, count) = if err {
                ("stderr", &mut receipt.stderr, &mut receipt.stderr_bytes)
            } else {
                ("stdout", &mut receipt.stdout, &mut receipt.stdout_bytes)
            };
            let length = text.len();
            if let Some(op) = stream {
                if !op.publish(json!({"stream":channel,"text":text}))? {
                    return Err(Reply::fail(
                        "output_limit",
                        "The log stream reached the operation output limit.",
                        ACTION,
                    ));
                }
            } else {
                if buffer.len() + length > LIMIT {
                    return Err(Reply::fail(
                        "output_limit",
                        "The log exceeds 8 MiB per stream. Use logs.search to read pages.",
                        ACTION,
                    ));
                }
                buffer.push_str(&text);
            }
            *count += length as u64;
            Ok(())
        };
        let mut status = Ok(());
        let mut sink = |err, bytes: &[u8]| {
            status = push(err, Some(bytes));
            status.is_ok()
        };
        let result = visit(&mut sink);
        let result = status
            .and(result)
            .and_then(|_| push(false, None))
            .and_then(|_| push(true, None));
        if let Err(mut error) = result {
            if runner.operation.is_some_and(|op| op.cancelled()) {
                error = Reply::new("cancelled", json!({}));
            }
            receipt.identify(&mut error);
            error.body["data"]["stdout_bytes"] = json!(receipt.stdout_bytes);
            error.body["data"]["stderr_bytes"] = json!(receipt.stderr_bytes);
            return Err(error);
        }
        Ok(self)
    }
}
