//! Resolve once, then send a store and execution identity to the native worker.
use super::*;
use crate::api::{process::error, ExecutionId, ProcessObservation};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[repr(i32)]
#[serde(rename_all = "lowercase")]
pub enum Termination {
    End,
    Stop,
    Kill,
}

impl Termination {
    pub(in crate::api) fn from_action(name: &str) -> Option<Self> {
        [Self::End, Self::Stop, Self::Kill]
            .into_iter()
            .find(|action| action.route().0 == name)
    }

    pub(in crate::api) fn route(self) -> (&'static str, &'static str) {
        match self {
            Self::End => ("process.end", "end"),
            Self::Stop => ("process.stop", "stop"),
            Self::Kill => ("process.kill", "kill"),
        }
    }
}

#[derive(Deserialize, Serialize)]
#[serde(untagged)]
pub enum TerminationTarget {
    Process(String),
    Execution(ExecutionRef),
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct TerminationRequest {
    pub action: Termination,
    pub store: StoreRef,
    pub process: ProcessRef,
    pub system_store: bool,
    pub execution_id: Option<ExecutionId>,
}

#[derive(Serialize, Deserialize)]
pub struct TerminationResult {
    pub request: TerminationRequest,
    pub inactive: bool,
    pub status: i32,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct TerminationReceipt {
    pub action: Termination,
    pub store: StoreRef,
    pub process: ProcessRef,
    pub execution: Option<ExecutionRef>,
    pub system_store: bool,
    pub already_inactive: bool,
    pub stdout: String,
    pub stderr: String,
    pub cli_status: i32,
}

impl Host {
    pub fn terminate(
        &mut self,
        action: Termination,
        target: TerminationTarget,
    ) -> Result<TerminationReceipt, Reply> {
        self.refresh_mask()?;
        Runner::new(&self.config, Some(&self.masker)).terminate(action, target)
    }
}

pub(in crate::api) struct BoundTermination {
    action: Termination,
    target: TerminationTarget,
    record: ProcessObservation,
    system_store: bool,
}

impl BoundTermination {
    pub(in crate::api) fn process(&self) -> &ProcessRef {
        &self.record.id
    }

    pub(in crate::api) fn execution(&self) -> Option<&ExecutionRef> {
        self.record.execution.as_ref()
    }
}

impl Runner<'_> {
    pub(in crate::api) fn bind_termination(
        &self,
        action: Termination,
        target: &Value,
    ) -> Result<Option<BoundTermination>, Reply> {
        if let Some(s) = target.as_str() {
            if self.local_processes(s).is_none() {
                return Ok(None);
            }
        }
        let target = TerminationTarget::deserialize(target).map_err(|_| {
            Reply::fail(
                "invalid_target",
                "Use a process name, ID or execution reference.",
                "resolve",
            )
        })?;
        let (record, system_store) =
            self.termination_record(action, &target)
                .map_err(|mut error| {
                    if let TerminationTarget::Execution(wanted) = &target {
                        wanted.identify(&mut error);
                    }
                    error
                })?;
        Ok(Some(BoundTermination {
            action,
            target,
            record,
            system_store,
        }))
    }

    pub(in crate::api) fn finish_termination(&self, bound: BoundTermination) -> Result<Reply, Reply> {
        let receipt = self.execute_termination(bound)?;
        let mut data = json!(receipt);
        data["target"] = json!(receipt.process);
        Ok(Reply::ok(data))
    }

    pub(in crate::api) fn termination_action(
        &self,
        action: Termination,
        target: &Value,
    ) -> Result<Reply, Reply> {
        let target = TerminationTarget::deserialize(target).map_err(|_| {
            Reply::fail(
                "invalid_target",
                "Use a process name, ID or execution reference.",
                "resolve",
            )
        })?;
        let receipt = self.terminate(action, target)?;
        let mut data = json!(receipt);
        data["target"] = json!(receipt.process);
        Ok(Reply::ok(data))
    }

    fn termination_record(
        &self,
        action: Termination,
        target: &TerminationTarget,
    ) -> Result<(ProcessObservation, bool), Reply> {
        let (phase, verb) = action.route();
        self.config.action(phase).map_err(|_| {
            Reply::fail(
                "access_denied",
                "This session cannot manage the process.",
                phase,
            )
        })?;
        let wanted = match target {
            TerminationTarget::Process(name) => {
                let (record, system) = self.scoped_process(name, verb)?;
                return Ok((record.observed, system));
            }
            TerminationTarget::Execution(wanted) => wanted,
        };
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
            err.body["error"]["cli_status"] = json!(5);
            return Err(err);
        }
        let record = source
            .read(&dir, wanted.process.id())
            .map_err(error)?
            .observed;
        if record.execution.as_ref() != Some(wanted) {
            return Err(changed(phase, wanted));
        }
        Ok((record, system))
    }

    fn terminate(
        &self,
        action: Termination,
        target: TerminationTarget,
    ) -> Result<TerminationReceipt, Reply> {
        let (record, system_store) =
            self.termination_record(action, &target)
                .map_err(|mut error| {
                    if let TerminationTarget::Execution(wanted) = &target {
                        wanted.identify(&mut error);
                    }
                    error
                })?;
        self.execute_termination(BoundTermination {
            action,
            target,
            record,
            system_store,
        })
    }

    fn execute_termination(&self, bound: BoundTermination) -> Result<TerminationReceipt, Reply> {
        let BoundTermination {
            action,
            target,
            record,
            system_store,
        } = bound;
        let (phase, _) = action.route();
        let request = TerminationRequest {
            action,
            system_store,
            store: record.store.clone(),
            process: record.id.clone(),
            execution_id: record.execution.as_ref().map(|e| e.id.clone()),
        };
        let (result, output) = self
            .publish(
                Plan::Terminate(request.clone()),
                move |r: &TerminationResult, _| r.request == request,
            )
            .map_err(|mut error| {
                error.body["data"] =
                    json!({"process":record.id,"store":record.store,"execution":record.execution});
                if error.body["error"]["code"] == "termination_unknown"
                    || error.body["error"]["code"] == "reader_failed"
                {
                    error.body["next"] =
                        json!({"action":"process.observe","arguments":{"target":record.id}});
                }
                error
            })?;
        let mut receipt = TerminationReceipt {
            action,
            system_store,
            process: record.id,
            store: record.store,
            execution: record.execution,
            already_inactive: result.inactive,
            stdout: String::new(),
            stderr: output.stderr,
            cli_status: result.status,
        };
        if result.status != 0 {
            if result.status == 12 {
                if let Some(wanted) = &receipt.execution {
                    return Err(changed(phase, wanted));
                }
            }
            let (code, message) = match result.status {
                1 if result.inactive => ("not_running", "The process is not running."),
                2 => (
                    "identity_unconfirmed",
                    "Cannot verify the process identity.",
                ),
                3 => ("signal_failed", "Cannot signal the selected process."),
                4 => (
                    "exit_unconfirmed",
                    "The process exit could not be confirmed.",
                ),
                5 => ("not_found", "The process record is unavailable."),
                12 => (
                    "run_changed",
                    "The selected execution changed before signal delivery.",
                ),
                _ => ("termination_failed", "The termination request failed."),
            };
            let mut err = Reply::fail(code, message, phase);
            err.body["error"]["cli_status"] = json!(result.status);
            err.body["data"] = json!(receipt);
            return Err(err);
        }
        if action == Termination::End {
            let label = record.name.as_deref().unwrap_or(receipt.process.id());
            receipt.stderr.push_str(&if result.inactive {
                format!("backmux: {label} already exited\n")
            } else {
                format!("Stopped {label}.\n")
            });
        } else {
            let label = match target {
                TerminationTarget::Process(s) => s,
                TerminationTarget::Execution(e) => e.process.id().into(),
            };
            receipt.stdout = format!("{label}\n");
        }
        if let Some(masker) = self.masker {
            receipt.stdout = masker.mask_str(&receipt.stdout);
            receipt.stderr = masker.mask_str(&receipt.stderr);
        }
        Ok(receipt)
    }
}

fn changed(phase: &str, wanted: &ExecutionRef) -> Reply {
    let mut err = Reply::fail(
        "run_changed",
        "The selected execution changed before signal delivery.",
        phase,
    );
    err.body["error"]["cli_status"] = json!(12);
    wanted.identify(&mut err);
    err.body["next"] = json!({"action":"wait","arguments":{"target":wanted}});
    err
}
