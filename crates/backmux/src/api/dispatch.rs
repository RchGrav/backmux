//! One dispatch path for validated calls and independently waiting readers.
#[cfg(feature = "ai")]
use super::native::Output;
use super::{
    catalog::invalid,
    native::Runner,
    operations, recording, Error, Host, Reply,
};
use crate::events::{Notification, WakeSender};
use serde_json::{json, Value};
use std::{
    os::fd::{AsFd, BorrowedFd},
    sync::Arc,
    task::Waker,
    time::Duration,
};

/// A validated event read that can wait without borrowing the host.
pub struct PendingRead(Wait);
enum Wait {
    Operation(operations::PendingRead),
    Search(Box<recording::Read>),
    Failed(Reply),
}
impl PendingRead {
    pub fn wait(self) -> Result<Reply, Error> {
        match self.0 {
            Wait::Operation(read) => read.wait(),
            Wait::Search(read) => Ok(read.wait()),
            Wait::Failed(reply) => Ok(reply),
        }
    }
}
/// A single consumer of operation events or one search generation.
/// Register the borrowed descriptor for readability. On a wake, call
/// `try_read` until it returns None. The reader advances its own cursor.
/// Dropping it never cancels the underlying work.
pub struct Subscription {
    signal: Notification,
    reader: EventReader,
}

impl AsFd for Subscription {
    fn as_fd(&self) -> BorrowedFd<'_> {
        self.signal.as_fd()
    }
}

impl Subscription {
    pub fn is_finished(&self) -> bool {
        self.reader.is_finished()
    }

    pub fn try_read(&mut self) -> Result<Option<Reply>, Error> {
        self.signal.drain();
        self.reader.try_read()
    }
}

/// An event reader registered with the caller's notification pipe.
/// Drain that pipe once before checking all readers that use it.
pub struct EventReader {
    active: Option<(Wait, Arc<Waker>)>,
}

impl EventReader {
    pub fn is_finished(&self) -> bool {
        self.active.is_none()
    }

    /// End a pending read at the caller's deadline. Return available
    /// progress even when a request for the complete result timed out.
    pub fn finish_now(self) -> Result<Reply, Error> {
        match self.active.map(|(read, _)| read) {
            Some(Wait::Operation(read)) => read.read(Duration::ZERO),
            Some(Wait::Search(read)) => Ok(read.snapshot()),
            Some(Wait::Failed(reply)) => Ok(reply),
            None => Err(invalid("The event reader has finished.")),
        }
    }

    /// A wake can cover several changes or a page that has already been read.
    /// A terminal result can still have unread operation events.
    pub fn try_read(&mut self) -> Result<Option<Reply>, Error> {
        let Some((read, listener)) = self.active.as_mut() else {
            return Ok(None);
        };
        let (reply, finished) = match read {
            Wait::Operation(read) => {
                let reply = match read.next() {
                    Ok(Some(r)) => r,
                    Ok(None) => return Ok(None),
                    Err(e) => {
                        self.active = None;
                        return Err(e);
                    }
                };
                let data = &reply.body["data"];
                let more = data["has_more"] == true;
                if more {
                    listener.wake_by_ref();
                }
                let done = reply.body["status"] != "ok" || !more && data["state"] != "running";
                (reply, done)
            }
            Wait::Search(read) => {
                let Some(reply) = read.next() else {
                    return Ok(None);
                };
                let done = reply.body["status"] != "ok" || reply.body["data"]["done"] == true;
                (reply, done)
            }
            Wait::Failed(reply) => (reply.clone(), true),
        };
        if finished {
            self.active = None;
        }
        Ok(Some(reply))
    }
}

impl Host {
    /// Follow operation.read or recording.search.read without a helper thread.
    /// This uses the same arguments and authorization as a blocking read.
    /// The caller's event loop supplies its own deadline in place of wait_ms.
    pub fn subscribe(&self, action: &str, args: Value) -> Result<Subscription, Error> {
        let pending = self.prepare_read(action, args)?;
        let signal = Notification::new().map_err(|e| Error::Io(e.to_string()))?;
        let reader = pending.listen(signal.sender())?;
        Ok(Subscription { signal, reader })
    }
}

impl PendingRead {
    pub fn timeout(&self) -> Duration {
        match &self.0 {
            Wait::Operation(read) => read.timeout(),
            Wait::Search(read) => read.timeout(),
            Wait::Failed(_) => Duration::ZERO,
        }
    }

    /// Several readers can wake the same event loop. Registration checks
    /// current readiness so a completion before listen cannot be missed.
    pub fn listen(self, sender: WakeSender) -> Result<EventReader, Error> {
        let read = self.0;
        let listener = Arc::new(Waker::from(Arc::new(sender)));
        match &read {
            Wait::Operation(read) => read.listen(&listener)?,
            Wait::Search(read) => read.listen(&listener),
            Wait::Failed(_) => listener.wake_by_ref(),
        }
        Ok(EventReader {
            active: Some((read, listener)),
        })
    }
}

impl Host {
    /// Prepare a read before releasing the host for editing or cancellation.
    pub fn prepare_read(&self, action: &str, args: Value) -> Result<PendingRead, Error> {
        self.config.validate(action, &args)?;
        Ok(PendingRead(match action {
            "operation.read" => Wait::Operation(self.operations.prepare(args, false)?),
            "recording.search.read" => self
                .searches
                .prepare(self, &args)
                .map_or_else(Wait::Failed, |read| Wait::Search(Box::new(read))),
            _ => return Err(invalid("Select operation.read or recording.search.read.")),
        }))
    }
}
impl Host {
    /// Validate against the caller's catalog. A long-lived stream always runs
    /// in the background. Agents and authentication also default to background.
    pub fn call(
        &mut self,
        name: &str,
        args: Value,
        background: Option<bool>,
    ) -> Result<Reply, Error> {
        let action = self.config.validate(name, &args)?;
        // Readers check the revision captured at creation. Cleanup must
        // remain possible while another process replaces the vault.
        if name.starts_with("operation.") {
            return self
                .operations
                .prepare(args, name == "operation.cancel")?
                .wait();
        }
        if matches!(
            name,
            "agent.cancel" | "agent.release" | "recording.search.close"
        ) {
            return self.dispatch(action, name, args, background);
        }
        if let Err(reply) = self.refresh_mask() {
            return Ok(reply);
        }
        let result = self.dispatch(action, name, args, background)?;
        if result.body["status"] == "accepted" {
            return Ok(result);
        }
        Ok(match self.output_guard().check() {
            Ok(()) => result,
            Err(hidden) => hidden,
        })
    }

    fn dispatch(
        &mut self,
        action: &'static Value,
        name: &str,
        args: Value,
        background: Option<bool>,
    ) -> Result<Reply, Error> {
        if name == "script.run" && args.get("requests").is_some() && background == Some(true) {
            // Capture the task and terminal execution before acknowledging
            // the script, even when its first call waits on another event.
            let previews = self.vault_previews();
            let mut runner = Runner::new(&self.config, Some(&self.masker));
            runner.vault_previews = previews.as_deref().map(Vec::as_slice);
            let requests = match runner.plan_script(&args) {
                Ok(plans) => plans,
                Err(reply) => return Ok(reply),
            };
            return self.background(move |job| job.run_script("script.run", &args, requests));
        }
        if name == "request.submit" {
            let mut runner = Runner::new(&self.config, Some(&self.masker));
            runner.stream_masker = Some(&self.masker);
            let plan = match runner.plan_request(&args) {
                Ok(plan) => plan,
                Err(reply) => return Ok(reply),
            };
            if background == Some(true) {
                return self.background(move |job| job.submit(plan));
            }
            return Ok(runner.submit(plan).unwrap_or_else(|r| r));
        }
        if name.starts_with("recording.search.") {
            if name == "recording.search.read" {
                return self
                    .searches
                    .prepare(self, &args)
                    .map_or_else(Ok, |read| Ok(read.wait()));
            }
            return Ok(self.search_action(name, &args).unwrap_or_else(|r| r));
        }
        if super::peer::routes_to_owner(action) {
            if let Some(reply) =
                self.dispatch_owner(action, name, &args, background == Some(true))?
            {
                return Ok(reply);
            }
        }
        if matches!(name, "agent.list" | "agent.harnesses" | "agent.profiles" | "credentials.list") {
            let previews = self.vault_previews();
            let mut runner = Runner::new(&self.config, Some(&self.masker));
            runner.vault_previews = previews.as_deref().map(Vec::as_slice);
            return Ok(runner.typed(action, &args).unwrap_or_else(|r| r));
        }
        if action["group"] == "agents" || name == "policy.apply" {
            return Ok(self
                .agent_call(name, &args, background.unwrap_or(true))
                .unwrap_or_else(|r| r));
        }
        if name == "logs.read" && (args["follow"] == true || background == Some(true)) {
            let mut runner = Runner::new(&self.config, Some(&self.masker));
            runner.stream_masker = Some(&self.masker);
            match runner.bind_log(&args["target"], name) {
                Err(err) => return Ok(err),
                Ok(Some(bound)) => {
                    let follow = args["follow"] == true;
                    let identity = bound.receipt.clone();
                    let mut reply = self.background(move |job| {
                        bound.read(job, follow).map(|data| Reply::ok(json!(data)))
                    })?;
                    identity.identify(&mut reply);
                    return Ok(reply);
                }
                Ok(None) => {}
            }
        }
        if name == "wait" && background == Some(true) {
            // Bind the launch before accepting the operation. A rename or
            // recall can happen before the worker begins to run.
            let runner = Runner::new(&self.config, Some(&self.masker));
            match runner.bind_exit(&args) {
                Ok(Some(wait)) => {
                    let execution = wait.wanted.clone();
                    let mut reply = self.background(move |job| Ok(job.finish_exit(wait)))?;
                    reply.body["data"]["execution"] = json!(execution);
                    return Ok(reply);
                }
                Ok(None) => {}
                Err(err) => return Ok(err),
            }
        }
        if let Some(term) = super::launch::Termination::from_action(name) {
            let is_local = args
                .get("machine")
                .and_then(Value::as_str)
                .is_none_or(|m| m == "local");
            if background == Some(true) && is_local {
                // Bind local process/execution before accepting background termination so
                // a name reassignment after acceptance cannot affect a replacement.
                let runner = Runner::new(&self.config, Some(&self.masker));
                match runner.bind_termination(term, &args["target"]) {
                    Ok(Some(bound)) => {
                        let process = bound.process().clone();
                        let execution = bound.execution().cloned();
                        let mut reply =
                            self.background(move |job| job.finish_termination(bound))?;
                        reply.body["data"]["process"] = json!(process);
                        if let Some(exec) = execution {
                            reply.body["data"]["execution"] = json!(exec);
                        }
                        return Ok(reply);
                    }
                    Ok(None) => {}
                    Err(err) => return Ok(err),
                }
            }
        }
        if action["group"] == "tui" && background == Some(true) && args["target"].is_string() {
            let runner = Runner::new(&self.config, Some(&self.masker));
            match runner.local_plan(name, &args) {
                Ok(Some(plan)) => {
                    let binding = runner.task_binding(name);
                    let method = action["name"].as_str().unwrap();
                    return self.background(move |job| {
                        let reply = job.execute_terminal(plan).unwrap_or_else(|r| r);
                        Ok(super::tasks::finish(binding, method, reply))
                    });
                }
                Ok(None) => {}
                Err(err) => return Ok(err),
            }
        }
        let binding = Runner::new(&self.config, Some(&self.masker)).task_binding(name);
        if name == "message.monitor"
            || args["follow"] == true
            || background.unwrap_or(name == "agent.auth")
        {
            return self.background(move |job| job.with_task(action, &args, binding));
        }
        let previews = self.vault_previews();
        let mut runner = Runner::new(&self.config, Some(&self.masker));
        runner.stream_masker = Some(&self.masker);
        runner.vault_previews = previews.as_deref().map(Vec::as_slice);
        runner.allow_condition_time(&args);
        Ok(runner
            .with_task(action, &args, binding)
            .unwrap_or_else(|r| r))
    }

    fn vault_previews(&self) -> Option<Arc<Vec<(String, String)>>> {
        self.vault.as_ref().map(|v| Arc::new(v.previews()))
    }

    pub(super) fn background(
        &mut self,
        run: impl FnOnce(&Runner<'_>) -> Result<Reply, Reply> + Send + 'static,
    ) -> Result<Reply, Error> {
        let config = self.config.clone();
        let masker = self.masker.clone();
        let vault_previews = self.vault_previews();
        let timeout = self.background_timeout.unwrap_or(Duration::from_secs(86400));
        self.start_operation(move |op| {
            let mut job = Runner::new(&config, Some(&masker));
            job.operation = Some(op);
            job.stream_masker = Some(&masker);
            job.vault_previews = vault_previews.as_deref().map(Vec::as_slice);
            job.timeout = timeout;
            run(&job).unwrap_or_else(|r| r)
        })
    }

    /// Run the restricted command forms for callers using the legacy argument list.
    #[cfg(feature = "ai")]
    pub(crate) fn command(
        &mut self,
        argv: Vec<String>,
        background: bool,
    ) -> Result<CommandResult, Error> {
        self.config.check(&argv)?;
        self.refresh_output()?;
        let follow = matches!(argv[0].as_str(), "monitor" | "tail")
            || matches!(argv[0].as_str(), "logs" | "inbox")
                && argv
                    .iter()
                    .any(|s| matches!(s.as_str(), "--follow" | "-f" | "--monitor"));
        if follow || background {
            return self
                .background(move |job| {
                    job.command(&argv, None, "command")
                        .map(|out| Reply::ok(json!({"stdout":out.stdout,"stderr":out.stderr})))
                })
                .map(CommandResult::Operation);
        }
        let output = Runner::new(&self.config, Some(&self.masker)).execute(&argv, None);
        self.check_output()?;
        output.map(CommandResult::Output)
    }
}

#[cfg(feature = "ai")]
pub(crate) enum CommandResult {
    Operation(Reply),
    Output(Output),
}
