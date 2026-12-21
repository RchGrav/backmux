//! A connection keeps one worker for pending reads. A cancellation notification
//! removes the request from this queue. Only operation.cancel stops the work.
use super::{local::render, write_response, McpError};
use crate::{
    util::jsonrpc::{JsonRpcId, JsonRpcResponse},
    api::{Error, EventReader, PendingRead, Reply},
    events::Notification,
};
use serde_json::Value;
use std::{
    io::Write,
    sync::{Arc, Mutex},
    thread::{Builder, Scope, ScopedJoinHandle},
    time::Instant,
};

struct Request {
    id: JsonRpcId,
    structured: bool,
    deadline: Instant,
    reader: EventReader,
}

#[derive(Default)]
struct Pending {
    closed: bool,
    requests: Vec<Request>,
}

struct Shared {
    signal: Notification,
    pending: Mutex<Pending>,
}

pub(super) struct Readers<'scope> {
    shared: Arc<Shared>,
    worker: Option<ScopedJoinHandle<'scope, Result<(), McpError>>>,
}

fn io_error(error: std::io::Error) -> McpError {
    McpError::Io(error.to_string())
}

impl<'scope> Readers<'scope> {
    pub fn start<'env, W: Write + Send + 'scope>(
        scope: &'scope Scope<'scope, 'env>,
        writer: Arc<Mutex<W>>,
    ) -> Result<Self, McpError> {
        let shared = Arc::new(Shared {
            signal: Notification::new().map_err(io_error)?,
            pending: Mutex::default(),
        });
        let inner = shared.clone();
        let worker = Builder::new()
            .name("mcp-reads".into())
            .spawn_scoped(scope, move || inner.run(writer))
            .map_err(io_error)?;
        Ok(Self {
            shared,
            worker: Some(worker),
        })
    }

    pub fn submit(
        &self,
        id: JsonRpcId,
        read: PendingRead,
        structured: bool,
    ) -> Result<(), McpError> {
        let mut pending = self.shared.pending.lock().unwrap();
        if pending.requests.len() >= 16 {
            return Err(McpError::Io("Too many waiting readers.".into()));
        }
        if pending.requests.iter().any(|r| r.id == id) {
            return Err(McpError::InvalidArg(
                "This request ID is already waiting.".into(),
            ));
        }
        let deadline = Instant::now() + read.timeout();
        let reader = read.listen(self.shared.signal.sender())?;
        pending.requests.push(Request {
            id,
            reader,
            structured,
            deadline,
        });
        self.shared.signal.sender().wake();
        Ok(())
    }

    pub fn notification(&self, msg: &Value) {
        if msg["jsonrpc"] != "2.0" || msg["method"] != "notifications/cancelled" {
            return;
        }
        let params = &msg["params"];
        if params
            .get("reason")
            .is_some_and(|reason| !reason.is_string())
        {
            return;
        }
        let id = match &params["requestId"] {
            Value::Number(n) if n.is_i64() => JsonRpcId::Number(n.as_i64().unwrap()),
            Value::String(s) => JsonRpcId::String(s.clone()),
            _ => return,
        };
        let mut pending = self.shared.pending.lock().unwrap();
        if let Some(index) = pending.requests.iter().position(|r| r.id == id) {
            pending.requests.swap_remove(index);
            self.shared.signal.sender().wake();
        }
    }

    fn stop(&self) {
        self.shared.pending.lock().unwrap().closed = true;
        self.shared.signal.sender().wake();
    }

    pub fn finish(mut self) -> Result<(), McpError> {
        self.stop();
        self.worker
            .take()
            .unwrap()
            .join()
            .map_err(|_| McpError::Io("The MCP event reader stopped.".into()))?
    }
}

impl Drop for Readers<'_> {
    fn drop(&mut self) {
        if self.worker.is_some() {
            self.stop();
        }
    }
}

impl Shared {
    fn run<W: Write>(&self, writer: Arc<Mutex<W>>) -> Result<(), McpError> {
        loop {
            self.signal.drain();
            let mut ready = Vec::new();
            let mut pending = self.pending.lock().unwrap();
            let closed = pending.closed;
            let mut i = 0;
            while i < pending.requests.len() {
                let item = &mut pending.requests[i];
                let result = if closed || Instant::now() >= item.deadline {
                    None
                } else {
                    match item.reader.try_read() {
                        Ok(Some(reply)) => Some(Ok(reply)),
                        Err(error) => Some(Err(error)),
                        Ok(None) => {
                            i += 1;
                            continue;
                        }
                    }
                };
                let item = pending.requests.swap_remove(i);
                let result = result.unwrap_or_else(|| item.reader.finish_now());
                ready.push((item.id, item.structured, result));
            }
            let deadline = pending.requests.iter().map(|r| r.deadline).min();
            drop(pending);

            // Encoding images or waiting on the client must not hold the request lock.
            for (id, structured, reply) in ready {
                let response = response(id, structured, reply);
                write_response(&mut *writer.lock().unwrap(), &response)?;
            }
            if closed {
                return Ok(());
            }
            self.signal.wait_until(deadline).map_err(io_error)?;
        }
    }
}

fn response(id: JsonRpcId, structured: bool, reply: Result<Reply, Error>) -> JsonRpcResponse {
    match reply {
        Ok(reply) => JsonRpcResponse::ok(id, render(reply, structured)),
        Err(e) => JsonRpcResponse::err(id, -32602, e.to_string()),
    }
}
