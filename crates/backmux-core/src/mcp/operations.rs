//! Operations belong to one serving broker. Cancellation targets only its
//! current CLI child. A managed program can outlive that command.
use super::{actions::Reply, catalog::invalid, McpError};
use serde_json::{json, Value};
use std::{
    process::{Child, Command},
    sync::{Arc, Condvar, Mutex},
    time::Duration,
};

#[derive(Default)]
struct State {
    cancelled: bool,
    child: Option<Arc<Mutex<Child>>>,
    result: Option<Reply>,
    updates: Vec<Value>,
    update_bytes: usize,
    closing: bool,
    cancel: Option<Box<dyn FnOnce() + Send>>,
}

#[derive(Default)]
pub(super) struct Operation {
    state: Mutex<State>,
    changed: Condvar,
}

impl Operation {
    pub fn spawn(&self, cmd: &mut Command) -> Result<Arc<Mutex<Child>>, McpError> {
        let mut state = self.state.lock().unwrap();
        if state.cancelled {
            return Err(McpError::Io("Operation cancelled.".into()));
        }
        let child = Arc::new(Mutex::new(
            cmd.spawn().map_err(|e| McpError::Io(e.to_string()))?,
        ));
        state.child = Some(child.clone());
        Ok(child)
    }

    pub fn update(&self, value: Value) {
        let mut state = self.state.lock().unwrap();
        const LIMIT: usize = 8 * 1024 * 1024;
        if state.update_bytes > LIMIT {
            return;
        }
        state.update_bytes += value.to_string().len();
        if state.update_bytes > LIMIT {
            state.updates.push(json!({"truncated":true}));
        } else {
            state.updates.push(value);
        }
        self.changed.notify_all();
    }

    pub fn on_cancel(&self, callback: impl FnOnce() + Send + 'static) {
        let mut state = self.state.lock().unwrap();
        if state.cancelled {
            callback()
        } else {
            state.cancel = Some(Box::new(callback))
        }
    }

    fn cancel(&self) {
        let mut state = self.state.lock().unwrap();
        if state.result.is_none() {
            state.cancelled = true;
            if let Some(cancel) = state.cancel.take() {
                cancel()
            }
            if let Some(c) = &state.child {
                let _ = c.lock().unwrap().kill();
            }
        }
    }

    fn finish(&self, mut reply: Reply) {
        let mut state = self.state.lock().unwrap();
        state.child = None;
        state.cancel = None;
        if state.cancelled && reply.body["status"] != "ok" {
            reply.body["status"] = json!("cancelled");
        }
        state.result = Some(reply);
        self.changed.notify_all();
    }
}

#[derive(Default)]
pub(super) struct Operations {
    entries: std::collections::BTreeMap<usize, Arc<Operation>>,
    next: usize,
}

pub(super) struct Reader(Arc<Operation>);

impl Operations {
    pub fn start(
        &mut self,
        run: impl FnOnce(&Arc<Operation>) -> Reply + Send + 'static,
    ) -> Result<Reply, McpError> {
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
        let op = Arc::new(Operation::default());
        let worker = op.clone();
        std::thread::Builder::new()
            .spawn(move || worker.finish(run(&worker)))
            .map_err(|e| McpError::Io(e.to_string()))?;
        self.next += 1;
        self.entries.insert(self.next, op);
        Ok(Reply::new(
            "accepted",
            json!({"id":format!("O{}",self.next),"state":"running","events":[]}),
        ))
    }

    pub fn capacity(&self) -> Result<(), McpError> {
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
    pub fn reader(&self, args: &Value) -> Result<Reader, McpError> {
        args["id"]
            .as_str()
            .and_then(|s| s.strip_prefix('O'))
            .and_then(|s| s.parse::<usize>().ok())
            .and_then(|id| self.entries.get(&id))
            .cloned()
            .map(Reader)
            .ok_or_else(|| invalid("Unknown operation ID."))
    }
    pub fn close(&self) {
        for op in self.entries.values() {
            op.state.lock().unwrap().closing = true;
            op.changed.notify_all();
            op.cancel();
        }
    }
}
impl Reader {
    pub fn read(&self, args: &Value, cancel: bool) -> Result<Reply, McpError> {
        let id = &args["id"];
        let op = &self.0;
        let cursor = args["cursor"]
            .as_str()
            .unwrap_or("0")
            .parse::<usize>()
            .map_err(|_| invalid("Invalid operation cursor."))?;
        if cancel {
            op.cancel()
        }
        let limit = args["limit"].as_u64().unwrap_or(50);
        let wait = Duration::from_millis(args["wait_ms"].as_u64().unwrap_or(0).min(600000));
        let mut state = op.state.lock().unwrap();
        if cursor > 1 + state.updates.len() + usize::from(state.result.is_some()) {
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
        let end = (1 + state.updates.len() + usize::from(state.result.is_some()))
            .min(cursor.saturating_add(limit as usize));
        let mut events = vec![];
        if cursor == 0 {
            events.push(json!({"state":"running"}));
        }
        events.extend_from_slice(
            &state.updates[cursor.saturating_sub(1).min(state.updates.len())
                ..end.saturating_sub(1).min(state.updates.len())],
        );
        let mut data = json!({"id":id,"state":"running"});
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
        data["events"] = Value::Array(events);
        let mut reply = Reply::new("ok", data);
        reply.body["cursor"] = json!(end.to_string());
        reply.image = image;
        Ok(reply)
    }
}

impl Drop for Operations {
    fn drop(&mut self) {
        for op in self.entries.values() {
            op.cancel()
        }
    }
}
