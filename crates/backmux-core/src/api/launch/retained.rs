//! Start a retained program using the record selected by the caller.
use super::*;

/// Matches bm_retained_action in app.h.
#[derive(Clone, Copy, PartialEq, Serialize, Deserialize)]
#[repr(i32)]
pub enum RetainedAction {
    Start = 0,
    Restart = 1,
    Recall = 2,
}

impl RetainedAction {
    pub(super) fn route(self) -> (&'static str, &'static str) {
        match self {
            Self::Start => ("process.start", "start"),
            Self::Restart => ("process.restart", "restart"),
            Self::Recall => ("process.recall", "recall"),
        }
    }
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StartReceipt {
    pub store: StoreRef,
    pub process: ProcessRef,
    pub system_store: bool,
    pub already_running: bool,
    pub foreground: bool,
    /// Older running records can lack an execution ID.
    pub execution: Option<ExecutionRef>,
    pub records_exit: bool,
}

#[derive(Debug, Serialize)]
pub struct RecallResult {
    #[serde(flatten)]
    pub receipt: StartReceipt,
    pub stdout: String,
    pub stderr: String,
    pub cli_status: i32,
    pub truncated: bool,
}

impl Host {
    pub fn start(&mut self, target: &str) -> Result<StartReceipt, Reply> {
        self.refresh_mask()?;
        Runner::new(&self.config, Some(&self.masker))
            .retained(target, RetainedAction::Start)
            .map(|(receipt, _)| receipt)
    }

    pub fn restart(&mut self, target: &str) -> Result<StartReceipt, Reply> {
        self.refresh_mask()?;
        Runner::new(&self.config, Some(&self.masker))
            .retained(target, RetainedAction::Restart)
            .map(|(receipt, _)| receipt)
    }

    /// A foreground program can exit unsuccessfully after publication.
    pub fn recall(&mut self, target: &str) -> Result<RecallResult, Reply> {
        self.refresh_mask()?;
        Runner::new(&self.config, Some(&self.masker)).recall(target)
    }
}

impl Runner<'_> {
    pub(in crate::api) fn retained_action(
        &self,
        target: &str,
        action: RetainedAction,
    ) -> Result<Reply, Reply> {
        if action == RetainedAction::Recall {
            let result = self.recall(target)?;
            let mut data = json!(result);
            data["target"] = json!(result.receipt.process);
            if result.cli_status == 0 && !result.truncated {
                return Ok(Reply::ok(data));
            }
            let mut reply = if result.truncated {
                Reply::fail(
                    "output_limit",
                    "The output exceeded 8 MiB.",
                    "process.recall",
                )
            } else if result.cli_status < 0 && self.operation.is_some_and(|op| op.cancelled()) {
                Reply::new("cancelled", Value::Null)
            } else {
                Reply::fail(
                    "execution_failed",
                    "The recall command returned a nonzero status.",
                    "process.recall",
                )
            };
            if let Some(error) = reply.body.get_mut("error") {
                error["cli_status"] = json!(result.cli_status);
            }
            reply.body["data"] = data;
            return Err(reply);
        }
        let (receipt, output) = self.retained(target, action)?;
        let mut data = json!(receipt);
        data["target"] = json!(receipt.process);
        let stdout = format!("{target}\n");
        data["stdout"] = json!(self
            .masker
            .map_or_else(|| stdout.clone(), |m| m.mask_str(&stdout)));
        data["stderr"] = json!(output.stderr);
        data["cli_status"] = json!(0);
        Ok(Reply::ok(data))
    }

    fn recall(&self, target: &str) -> Result<RecallResult, Reply> {
        let (receipt, output) = self.retained(target, RetainedAction::Recall)?;
        Ok(RecallResult {
            receipt,
            stdout: output.stdout,
            stderr: output.stderr,
            cli_status: output.code,
            truncated: output.truncated,
        })
    }

    fn retained(
        &self,
        target: &str,
        action: RetainedAction,
    ) -> Result<(StartReceipt, Output), Reply> {
        let (record, system) = self.scoped_process(target, action.route().1)?;
        let observed = record.observed;
        self.publish(
            Plan::Retained {
                process: observed.id.clone(),
                store: observed.store.clone(),
                system,
                action,
            },
            move |r: &StartReceipt, _| {
                r.process == observed.id
                    && r.store == observed.store
                    && r.system_store == system
                    && (action == RetainedAction::Start || !r.already_running)
                    && match &r.execution {
                        Some(e) => e.store == r.store && e.process == r.process,
                        None => r.already_running,
                    }
            },
        )
    }
}
