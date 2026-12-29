use super::{error, unavailable, ProcessRecord, ProcessSource, ProcessState};
use crate::api::{native::Runner, Completion, ExecutionRef, Host, Reply, MAX_CALL_TIMEOUT};
use crate::events::Notification;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    os::fd::AsFd,
    time::{Duration, Instant},
};

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct ExecutionExit {
    pub execution: ExecutionRef,
    pub exit_code: u8,
    pub term_signal: Option<u8>,
    pub historical: bool,
}

fn failure(code: &str, message: &str, status: u8) -> Reply {
    let mut reply = Reply::fail(code, message, "wait");
    reply.body["error"]["cli_status"] = json!(status);
    reply
}

fn no_exit() -> Reply {
    failure(
        "exit_unavailable",
        "The execution ended without a recorded exit status.",
        1,
    )
}

fn outcome(wanted: &ExecutionRef, record: &ProcessRecord) -> Result<Option<ExecutionExit>, Reply> {
    let current = &record.observed;
    if current.store != wanted.store {
        return Err(wrong_store());
    }
    if current.id != wanted.process {
        return Err(failure(
            "not_found",
            "The observed record has a different process ID.",
            5,
        ));
    }
    let historical = current.execution.as_ref() != Some(wanted);
    let result = if historical {
        match wanted.id.previous(&record.recent) {
            Some(Some(exit)) => exit,
            Some(None) => return Err(no_exit()),
            None => {
                return Err(failure(
                    "run_changed",
                    "The requested execution is no longer available in this process record.",
                    11,
                ))
            }
        }
    } else if let Some(code) = current
        .exit_code
        .or_else(|| current.term_signal.and_then(|s| 128u8.checked_add(s)))
    {
        Completion {
            code,
            signal: current.term_signal,
        }
    } else {
        match current.state {
            ProcessState::Lost => {
                return Err(failure(
                    "lost",
                    "Backmux lost contact with this execution. Its exit status is unknown.",
                    1,
                ))
            }
            ProcessState::Failed => {
                return Err(failure("launch_failed", "The program failed to start.", 1))
            }
            ProcessState::Created => {
                return Err(failure("not_started", "The process has not started.", 1))
            }
            ProcessState::Exited if !current.records_exit => return Err(no_exit()),
            _ => return Ok(None),
        }
    };
    Ok(Some(ExecutionExit {
        execution: wanted.clone(),
        exit_code: result.code,
        term_signal: result.signal,
        historical,
    }))
}

pub(in crate::api) struct ExitWait {
    pub(in crate::api) wanted: ExecutionRef,
    first: Option<ProcessRecord>,
    timeout_ms: Option<u64>,
}

enum Observed {
    Current(ProcessRecord),
    Removed(ExecutionExit),
}

fn observe(
    source: &dyn ProcessSource,
    directory: &std::path::Path,
    wanted: &ExecutionRef,
) -> Result<Observed, Reply> {
    match source.read(directory, wanted.process.id()) {
        Ok(record) => Ok(Observed::Current(record)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            let note = source
                .removed(directory, wanted)
                .map_err(error)?
                .ok_or_else(|| {
                    failure(
                        "not_found",
                        "The process record and a matching exit note are unavailable.",
                        5,
                    )
                })?;
            if source.store_id(directory).map_err(error)? != wanted.store {
                return Err(wrong_store());
            }
            Ok(Observed::Removed(ExecutionExit {
                execution: wanted.clone(),
                exit_code: note.code,
                term_signal: note.signal,
                historical: true,
            }))
        }
        Err(e) => Err(error(e)),
    }
}

fn wrong_store() -> Reply {
    failure(
        "store_changed",
        "The execution belongs to a different process store.",
        5,
    )
}

impl Host {
    /// Recheck access in this host before waiting on a saved execution.
    /// A timeout never stops the program. A zero duration only reads state.
    pub fn wait_execution(
        &mut self,
        wanted: &ExecutionRef,
        timeout: Duration,
    ) -> Result<ExecutionExit, Reply> {
        self.refresh_mask()?;
        let runner = Runner::new(&self.config, Some(&self.masker));
        let exit = runner.wait_execution(wanted, timeout, None)?;
        self.output_guard().check()?;
        Ok(exit)
    }
}

impl Runner<'_> {
    /// The current run can finish or be recalled between the first read
    /// and watch registration. Observe again before the first blocking wait.
    pub(in crate::api) fn wait_execution(
        &self,
        wanted: &ExecutionRef,
        timeout: Duration,
        first: Option<ProcessRecord>,
    ) -> Result<ExecutionExit, Reply> {
        let target = wanted.process.id();
        let source = self.local_processes(target).ok_or_else(unavailable)?;
        self.authorize_process("wait", target)?;
        let selected = self.process_directory(source, &wanted.store)?;
        let directory = selected.as_ref();
        if first.is_none() && source.store_id(directory).map_err(error)? != wanted.store {
            return Err(wrong_store());
        }
        let deadline = Instant::now()
            .checked_add(timeout)
            .ok_or_else(|| failure("invalid_operand", "The requested timeout is too long.", 2))?;
        let mut observed = match first {
            Some(record) => record,
            None => match observe(source, directory, wanted)? {
                Observed::Current(record) => record,
                Observed::Removed(done) => {
                    #[cfg(feature = "ai")]
                    crate::personas::store::release_lease_if_present(
                        directory,
                        done.execution.process.id(),
                    );
                    return Ok(done);
                }
            },
        };
        let check = |record: &ProcessRecord| {
            let done = outcome(wanted, record)?;
            if let Some(exit) = &done {
                if !exit.historical {
                    #[cfg(feature = "ai")]
                    crate::personas::store::release_lease_if_present(
                        directory,
                        exit.execution.process.id(),
                    );
                    if record.observed.auto_remove {
                        source.settle(directory, wanted);
                    }
                }
            }
            Ok::<_, Reply>(done)
        };
        if let Some(done) = check(&observed)? {
            return Ok(done);
        }
        let watch_error = |_| failure("watch_failed", "Cannot watch the process record.", 1);
        let cancel = Notification::new().map_err(watch_error)?;
        if let Some(op) = self.operation {
            let signal = cancel.sender();
            op.on_cancel(move || signal.wake());
        }
        let mut watch = None;
        let mut stamp_deadline = None;
        loop {
            if self.operation.is_some_and(|op| op.cancelled()) {
                return Err(Reply::fail("cancelled", "The wait was cancelled.", "wait"));
            }
            if watch.as_ref().map(|(pid, _)| *pid) != Some(observed.watch_pid) {
                let armed = source
                    .watch(directory, observed.watch_pid, cancel.as_fd())
                    .map_err(watch_error)?;
                watch = Some((observed.watch_pid, armed));
            }
            observed = match observe(source, directory, wanted)? {
                Observed::Current(record) => record,
                Observed::Removed(done) => {
                    #[cfg(feature = "ai")]
                    crate::personas::store::release_lease_if_present(
                        directory,
                        done.execution.process.id(),
                    );
                    return Ok(done);
                }
            };
            if let Some(done) = check(&observed)? {
                return Ok(done);
            }
            let now = Instant::now();
            let until = if observed.observed.state == ProcessState::Exited {
                // The waiter or console can publish its exit stamp after the OS reports exit.
                let stamp = *stamp_deadline.get_or_insert_with(|| now + Duration::from_secs(2));
                if now >= stamp {
                    return Err(no_exit());
                }
                deadline.min(stamp)
            } else {
                stamp_deadline = None;
                deadline
            };
            if now >= until {
                return Err(failure("timeout", "The wait timed out.", 7));
            }
            // A restart supervisor can change its child within this execution.
            // Arm the new PID and recheck the record before blocking.
            if let Some((pid, armed)) = &mut watch {
                if *pid == observed.watch_pid {
                    armed.wait(until - now).map_err(watch_error)?;
                }
            }
        }
    }

    pub(in crate::api) fn bind_exit(&self, x: &Value) -> Result<Option<ExitWait>, Reply> {
        if x["machine"].as_str().is_some_and(|m| m != "local") {
            return Ok(None);
        }
        let when = &x["when"];
        let screen = ["idle_ms", "match", "regex"]
            .iter()
            .any(|key| when.get(key).is_some());
        if screen {
            if x["target"].is_object() {
                return Err(failure(
                    "invalid_operand",
                    "Use an execution reference with an exit wait.",
                    2,
                ));
            }
            return Ok(None);
        }
        let (wanted, first) = if let Some(token) = x["target"].as_str() {
            if self.local_processes(token).is_none() {
                return Ok(None);
            }
            let record = match self.process(token, "wait") {
                Ok(record) => record,
                // Search short-lived removal receipts and system records in the command adapter.
                Err(err) if err.body["error"]["code"] == "not_found" => return Ok(None),
                Err(err) => return Err(err),
            };
            let Some(wanted) = record.observed.execution.clone() else {
                return Ok(None);
            };
            (wanted, Some(record))
        } else {
            let reference = serde_json::from_value(x["target"].clone()).map_err(|_| {
                failure(
                    "invalid_target",
                    "Use an execution reference from process.launch or process.observe.",
                    2,
                )
            })?;
            (reference, None)
        };
        Ok(Some(ExitWait {
            wanted,
            first,
            timeout_ms: when["timeout_ms"].as_u64(),
        }))
    }

    pub(in crate::api) fn finish_exit(&self, wait: ExitWait) -> Reply {
        let ExitWait {
            wanted,
            first,
            timeout_ms,
        } = wait;
        let maximum = if self.operation.is_some() {
            self.timeout
        } else {
            self.timeout.min(MAX_CALL_TIMEOUT)
        };
        let timeout = timeout_ms
            .filter(|n| *n != 0)
            .map(Duration::from_millis)
            .unwrap_or(maximum)
            .min(maximum);
        let mut reply = match self.wait_execution(&wanted, timeout, first) {
            Ok(done) => Reply::ok(
                json!({"condition":"exit","exit_code":done.exit_code,"term_signal":done.term_signal,"historical":done.historical}),
            ),
            Err(err) => err,
        };
        reply.body["data"]["target"] = json!(wanted.process);
        reply.body["data"]["execution"] = json!(wanted);
        reply
    }
}

#[cfg(test)]
mod tests;
