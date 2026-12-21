//! Host-owned event streams. Cancellation addresses the active command or
//! the registered service callback. A managed process can outlive its launch.
use super::{actions::Reply, catalog::invalid, masking::OutputGuard, native::ChildIo, Error};
use serde_json::{json, Value};
use std::{
    process::{Child, Command},
    sync::{Arc, Condvar, Mutex, Weak},
    task::Waker,
    time::Duration,
};

#[derive(Default)]
struct State {
    cancelled: bool,
    effect_admitted: bool,
    child: Option<(Arc<Mutex<Child>>, ChildIo)>,
    result: Option<Reply>,
    updates: Vec<Value>,
    update_bytes: usize,
    closing: bool,
    listeners: Vec<Weak<Waker>>,
    cancel: Option<Box<dyn FnOnce() + Send>>,
}

impl State {
    // Only the API's nonblocking pipe wakers can register here.
    fn signal(&mut self) {
        self.listeners.retain(|weak| match weak.upgrade() {
            Some(w) => {
                w.wake_by_ref();
                true
            }
            None => false,
        });
    }

    fn count(&self) -> usize {
        1 + self.updates.len() + usize::from(self.result.is_some())
    }
}

#[derive(Default)]
pub(super) struct Operation {
    output: OutputGuard,
    state: Mutex<State>,
    changed: Condvar,
}

pub(super) fn terminate(child: &mut Child, owns_group: bool) {
    // Private message helpers and deployment transports own their groups. A launch can
    // leave a managed process running. Never signal a reaped child's PID.
    #[cfg(unix)]
    if owns_group && matches!(child.try_wait(), Ok(None)) {
        unsafe {
            libc::kill(-(child.id() as libc::pid_t), libc::SIGKILL);
        }
    }
    let _ = child.kill();
}

impl Operation {
    pub(super) fn cancelled(&self) -> bool {
        let state = self.state.lock().unwrap();
        state.cancelled || state.closing
    }

    // Once a launcher or sender accepts a request, preserve its final
    // receipt or error even if cancellation arrives during publication.
    pub(super) fn admit_effect(&self, phase: &str) -> bool {
        let mut state = self.state.lock().unwrap();
        if state.cancelled || state.closing {
            return false;
        }
        state.effect_admitted = true;
        drop(state);
        self.update(json!({"phase":phase}));
        true
    }

    // The owner connection now has sole responsibility for reaping its child.
    // Cancellation and handoff must be ordered under the same lock.
    #[cfg(feature = "ai")]
    pub(super) fn admit_transport(&self, event: Value) -> bool {
        let mut state = self.state.lock().unwrap();
        if state.cancelled || state.closing || !matches!(state.child, Some((_, ChildIo::Transport)))
        {
            return false;
        }
        state.effect_admitted = true;
        state.child = None;
        state.cancel = None;
        drop(state);
        self.update(event);
        true
    }

    pub(super) fn spawn(
        &self,
        cmd: &mut Command,
        mode: ChildIo,
    ) -> Result<Arc<Mutex<Child>>, Error> {
        let mut state = self.state.lock().unwrap();
        if state.cancelled {
            return Err(Error::Io("Operation cancelled.".into()));
        }
        let child = Arc::new(Mutex::new(
            cmd.spawn().map_err(|e| Error::Io(e.to_string()))?,
        ));
        state.child = Some((child.clone(), mode));
        Ok(child)
    }

    pub fn update(&self, value: Value) {
        self.record_update(value, false);
    }

    // A reader may advance a persistent cursor only after accepting the row.
    pub(super) fn publish(&self, value: Value) -> Result<bool, Reply> {
        self.output.check()?;
        Ok(self.record_update(value, true))
    }

    fn record_update(&self, value: Value, require_delivery: bool) -> bool {
        let mut state = self.state.lock().unwrap();
        const LIMIT: usize = 8 * 1024 * 1024;
        if state.result.is_some()
            || state.closing
            || state.update_bytes > LIMIT
            || (require_delivery && state.cancelled)
        {
            return false;
        }
        state.update_bytes += value.to_string().len();
        if state.update_bytes > LIMIT {
            state.updates.push(json!({"truncated":true}));
        } else {
            state.updates.push(value);
        }
        state.signal();
        self.changed.notify_all();
        state.update_bytes <= LIMIT
    }

    pub fn on_cancel(&self, callback: impl FnOnce() + Send + 'static) {
        let mut state = self.state.lock().unwrap();
        if state.cancelled {
            drop(state);
            callback();
        } else if state.result.is_none() {
            state.cancel = Some(Box::new(callback))
        }
    }

    fn cancel(&self) {
        // The callback can wake a producer that publishes a final update.
        // Do not hold the event lock while calling the service or child.
        let (callback, child) = {
            let mut state = self.state.lock().unwrap();
            if state.result.is_some() || state.cancelled {
                return;
            }
            state.cancelled = true;
            (state.cancel.take(), state.child.take())
        };
        if let Some(cancel) = callback {
            cancel();
        }
        if let Some((child, mode)) = child {
            if mode == ChildIo::Login {
                super::native::cancel_login(child);
            } else {
                terminate(&mut child.lock().unwrap(), mode.owns_group());
            }
        }
    }

    fn finish(&self, mut reply: Reply) {
        let mut state = self.state.lock().unwrap();
        state.child = None;
        state.cancel = None;
        if state.cancelled
            && !state.effect_admitted
            && !matches!(
                reply.body["status"].as_str(),
                Some("ok" | "accepted" | "queued")
            )
        {
            reply.body["status"] = json!("cancelled");
        }
        state.result = Some(reply);
        state.signal();
        self.changed.notify_all();
    }
}

#[derive(Default)]
pub(super) struct Operations {
    entries: std::collections::BTreeMap<u64, Arc<Operation>>,
    ids: super::HandleIds,
}

/// A local consumer may wait or request cancellation without holding the
/// host. No lookup on another connection can grant access to the operation.
#[derive(Clone)]
pub struct OperationHandle(Arc<Operation>);

impl OperationHandle {
    pub fn cancel(&self) {
        self.0.cancel();
    }

    /// Block for the final result or until the owner closes its host.
    pub fn wait(&self) -> Result<Reply, Error> {
        let state = self.0.state.lock().unwrap();
        let state = self
            .0
            .changed
            .wait_while(state, |s| !s.closing && s.result.is_none())
            .unwrap();
        let reply = state.result.clone();
        drop(state);
        if let Err(hidden) = self.0.output.check() {
            return Ok(hidden);
        }
        reply.ok_or_else(|| Error::Io("The operation host closed.".into()))
    }
}

impl super::Host {
    pub(super) fn start_operation(
        &mut self,
        run: impl FnOnce(&Arc<Operation>) -> Reply + Send + 'static,
    ) -> Result<Reply, Error> {
        self.operations.start(self.output_guard(), run)
    }

    pub fn operation(&self, id: &str) -> Result<OperationHandle, Error> {
        let args = json!({"id":id});
        self.config.validate("operation.read", &args)?;
        self.config.validate("operation.cancel", &args)?;
        Ok(OperationHandle(self.operations.prepare(args, false)?.op))
    }
}

/// One validated read. The reader retains the operation even after eviction.
pub struct PendingRead {
    op: Arc<Operation>,
    args: Value,
    cancel: bool,
}

fn continue_read(reply: &mut Reply, previous: &Value) {
    let data = &reply.body["data"];
    if data["state"] != "running" && data["has_more"] != true {
        return;
    }
    let mut args = json!({
        "id": data["id"],
        "cursor": reply.body["cursor"],
        "wait_ms": previous["wait_ms"].as_u64().unwrap_or(30_000)
    });
    if let Some(limit) = previous.get("limit") {
        args["limit"] = limit.clone();
    }
    reply.body["next"] = json!({"action":"operation.read","arguments":args});
}

impl Operations {
    pub(super) fn start(
        &mut self,
        output: OutputGuard,
        run: impl FnOnce(&Arc<Operation>) -> Reply + Send + 'static,
    ) -> Result<Reply, Error> {
        self.capacity()?;
        if self.entries.len() >= 64 {
            if let Some(id) = self
                .entries
                .iter()
                .find(|(_, op)| op.state.lock().unwrap().result.is_some())
                .map(|(id, _)| *id)
            {
                self.entries.remove(&id);
            }
        }
        let op = Arc::new(Operation {
            output,
            ..Default::default()
        });
        let worker = op.clone();
        std::thread::Builder::new()
            .spawn(move || {
                let reply = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| run(&worker)))
                    .unwrap_or_else(|_| {
                        Reply::fail(
                            "worker_failed",
                            "The operation stopped unexpectedly.",
                            "operation",
                        )
                    });
                worker.finish(reply);
            })
            .map_err(|e| Error::Io(e.to_string()))?;
        let id = self.ids.issue();
        self.entries.insert(id, op);
        let mut reply = Reply::new(
            "accepted",
            json!({"id":format!("O{id}"),"state":"running","events":[]}),
        );
        // The acceptance already reports the initial running state.
        reply.body["cursor"] = json!("1");
        continue_read(&mut reply, &Value::Null);
        Ok(reply)
    }

    pub fn capacity(&self) -> Result<(), Error> {
        if self
            .entries
            .values()
            .filter(|op| op.state.lock().unwrap().result.is_none())
            .count()
            >= 16
        {
            return Err(invalid("The broker already has 16 active operations."));
        }
        Ok(())
    }
    pub fn prepare(&self, args: Value, cancel: bool) -> Result<PendingRead, Error> {
        args["id"]
            .as_str()
            .and_then(|s| s.strip_prefix('O'))
            .and_then(|s| s.parse::<u64>().ok())
            .and_then(|id| self.entries.get(&id))
            .cloned()
            .map(|op| PendingRead { op, args, cancel })
            .ok_or_else(|| invalid("Unknown operation ID. Use an ID returned on this connection."))
    }
    pub fn close(&mut self) {
        for op in std::mem::take(&mut self.entries).into_values() {
            let mut state = op.state.lock().unwrap();
            state.closing = true;
            state.signal();
            drop(state);
            op.changed.notify_all();
            op.cancel();
        }
    }
}
impl PendingRead {
    fn cursor(&self) -> Result<usize, Error> {
        self.args["cursor"]
            .as_str()
            .unwrap_or("0")
            .parse()
            .map_err(|_| invalid("Invalid operation cursor."))
    }

    pub(super) fn listen(&self, listener: &Arc<Waker>) -> Result<(), Error> {
        let cursor = self.cursor()?;
        let mut state = self.op.state.lock().unwrap();
        if cursor > state.count() {
            return Err(invalid("The cursor exceeds the event count."));
        }
        state.listeners.retain(|w| w.strong_count() > 0);
        state.listeners.push(Arc::downgrade(listener));
        if cursor < state.count() || state.result.is_some() || state.closing {
            listener.wake_by_ref();
        }
        Ok(())
    }

    pub(super) fn next(&mut self) -> Result<Option<Reply>, Error> {
        let cursor = self.cursor()?;
        {
            let state = self.op.state.lock().unwrap();
            if cursor == state.count() && state.result.is_none() {
                if state.closing {
                    return Err(Error::Io("The operation host closed.".into()));
                }
                return Ok(None);
            }
        }
        let reply = self.read(Duration::ZERO)?;
        self.args["cursor"] = reply.body["cursor"].clone();
        Ok(Some(reply))
    }

    pub(super) fn timeout(&self) -> Duration {
        Duration::from_millis(self.args["wait_ms"].as_u64().unwrap_or(0).min(600000))
    }

    pub fn wait(self) -> Result<Reply, Error> {
        self.read(self.timeout())
    }

    pub(super) fn read(&self, wait: Duration) -> Result<Reply, Error> {
        let args = &self.args;
        let cancel = self.cancel;
        let id = &args["id"];
        let op = &self.op;
        let cursor = self.cursor()?;
        if cancel {
            op.cancel()
        }
        let limit = args["limit"].as_u64().unwrap_or(50);
        let mut state = op.state.lock().unwrap();
        if cursor > state.count() {
            return Err(invalid("The cursor exceeds the event count."));
        }
        if cursor == 1 + state.updates.len() && state.result.is_none() && !wait.is_zero() {
            state = op
                .changed
                .wait_timeout_while(state, wait, |s| {
                    !s.closing && s.result.is_none() && cursor == 1 + s.updates.len()
                })
                .unwrap()
                .0;
        }
        let end = state.count().min(cursor.saturating_add(limit as usize));
        let mut events = vec![];
        if cursor == 0 {
            events.push(json!({"state":"running"}));
        }
        events.extend_from_slice(
            &state.updates[cursor.saturating_sub(1).min(state.updates.len())
                ..end.saturating_sub(1).min(state.updates.len())],
        );
        let mut data = json!({"id":id,"state":"running"});
        if cancel || state.cancelled {
            data["cancel_requested"] = json!(state.cancelled);
        }
        let mut image = None;
        if let Some(reply) = &state.result {
            let done = match reply.body["status"].as_str() {
                Some("ok" | "accepted" | "queued") => "completed",
                Some("cancelled") => "cancelled",
                _ => "failed",
            };
            data["state"] = json!(done);
            if end > 1 + state.updates.len() && end > cursor {
                events.push(json!({"state":done}));
            }
            data["result"] = reply.body.clone();
            image = reply.image.clone();
        }
        data["has_more"] = json!(end < state.count());
        let closing = state.closing;
        if closing {
            data["host_closed"] = json!(true);
        }
        drop(state);
        if let Err(mut hidden) = op.output.check() {
            // Account for the request independently of access to past output.
            let mut status = json!({"id":id,"state":data["state"]});
            if let Some(requested) = data.get("cancel_requested") {
                status["cancel_requested"] = requested.clone();
            }
            if cancel {
                status["output_error"] = hidden.body["error"].take();
                return Ok(Reply::ok(status));
            }
            hidden.body["data"] = status;
            return Ok(hidden);
        }
        data["events"] = Value::Array(events);
        let mut reply = Reply::new("ok", data);
        reply.body["cursor"] = json!(end.to_string());
        if !closing {
            continue_read(&mut reply, args);
        }
        reply.image = image;
        Ok(reply)
    }
}

impl Drop for Operations {
    fn drop(&mut self) {
        self.close();
    }
}

#[cfg(test)]
mod tests;
