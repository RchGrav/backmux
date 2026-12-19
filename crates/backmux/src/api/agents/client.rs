use super::{
    failed,
    router::{self, Packet, Request, Router, Turn},
    Result,
};
use crate::{
    acp::connection::{ConnEvent, Connection},
    acp::lifecycle::Support,
    api::{operations::Operation, Reply},
    vault::mask::SecretMasker,
};
use serde_json::{json, Value};
use std::{
    path::Path,
    sync::{
        mpsc::{self, Receiver, Sender},
        Arc, Mutex,
    },
    time::Duration,
};

const DEADLINE: Duration = Duration::from_secs(30);

pub(in crate::api) struct Session {
    deadline: Duration,
    _connection: Connection,
    writer: Sender<String>,
    route: Arc<Mutex<Router>>,
    next: u64,
    pub init: Value,
    pub joined: Value,
    pub support: Support,
}

pub(super) struct Ticket {
    writer: Sender<String>,
    route: Arc<Mutex<Router>>,
    id: u64,
    deadline: Duration,
    rx: Receiver<Packet>,
}

fn cancel(sid: &Value) -> String {
    json!({"jsonrpc":"2.0","method":"session/cancel","params":{"sessionId":sid}}).to_string()
}
fn withdraw(id: u64) -> String {
    json!({"jsonrpc":"2.0","method":"$/cancel_request","params":{"requestId":id}}).to_string()
}

impl Drop for Ticket {
    fn drop(&mut self) {
        let mut state = self.route.lock().unwrap();
        if state.pending.remove(&self.id).is_some() && !state.closed {
            let _ = self.writer.send(withdraw(self.id));
        }
    }
}

impl Ticket {
    pub fn wait(&self, op: Option<(&Arc<Operation>, Option<Duration>)>) -> Result<Value> {
        if let Some((op, _)) = op {
            let (writer, router, id) = (self.writer.clone(), self.route.clone(), self.id);
            let weak = Arc::downgrade(op);
            op.on_cancel(move || {
                let sent = {
                    let state = router.lock().unwrap();
                    state.controller
                        && state.pending.get(&id).is_some_and(|r| {
                            let line = match &r.turn {
                                Some(t) if t.session == state.session => cancel(&t.session),
                                Some(_) => return false,
                                None => withdraw(id),
                            };
                            writer.send(line).is_ok()
                        })
                };
                if let Some(op) = weak.upgrade() {
                    router::report_cancel(&op, sent);
                }
            });
        }
        let timeout = op.map_or(Some(self.deadline), |(_, timeout)| timeout);
        loop {
            let packet = match timeout {
                Some(limit) => self.rx.recv_timeout(limit),
                None => self
                    .rx
                    .recv()
                    .map_err(|_| mpsc::RecvTimeoutError::Disconnected),
            };
            match packet.map_err(|e| match e {
                mpsc::RecvTimeoutError::Timeout => Reply::fail(
                    "timeout",
                    "The broker did not respond before the deadline.",
                    "acp",
                ),
                _ => failed("The broker connection closed."),
            })? {
                Packet::Done(result) => return result,
                Packet::Update(msg) => {
                    if let Some((op, _)) = op {
                        op.update(msg)
                    }
                }
            }
        }
    }
}

impl Session {
    pub fn connect(path: &Path, masker: Arc<SecretMasker>, observe: bool) -> Result<Self> {
        Self::connect_with_timeout(path, masker, observe, DEADLINE)
    }

    pub fn connect_with_timeout(
        path: &Path,
        masker: Arc<SecretMasker>,
        observe: bool,
        deadline: Duration,
    ) -> Result<Self> {
        let mut conn = Connection::open(path.to_owned(), deadline);
        match conn.recv_timeout(deadline).map_err(failed)? {
            ConnEvent::Connected => {}
            ConnEvent::Closed(e) => return Err(failed(e)),
            _ => return Err(failed("Unexpected broker handshake.")),
        }
        let (events, writer) = conn.split_events();
        let route: Arc<Mutex<Router>> = Default::default();
        route.lock().unwrap().output = crate::acp::masking::Output::new(masker);
        let dispatch = route.clone();
        let send = writer.clone();
        std::thread::Builder::new()
            .name("acp-replies".into())
            .spawn(move || {
                while let Ok(event) = events.recv() {
                    match event {
                        ConnEvent::Line(line) => {
                            if let Ok(msg) = serde_json::from_str(&line) {
                                dispatch.lock().unwrap().receive(msg, &send);
                            }
                        }
                        ConnEvent::Closed(reason) => {
                            let mut router = dispatch.lock().unwrap();
                            let reason = router.output.masker().mask_str(&reason);
                            router.disconnect(&reason);
                            return;
                        }
                        ConnEvent::Connected => {}
                    }
                }
                dispatch
                    .lock()
                    .unwrap()
                    .disconnect("The broker connection closed.");
            })
            .map_err(failed)?;
        let mut client = Self {
            deadline,
            _connection: conn,
            writer,
            route,
            next: 1,
            init: Value::Null,
            joined: Value::Null,
            support: Default::default(),
        };
        let mut meta = json!({"client":{"name":"Backmux API"}});
        if observe {
            meta["role"] = json!("observer");
        }
        use crate::acp::protocol::{InitializeParams, ACP_PROTOCOL_VERSION};
        let mut init = InitializeParams::new(
            ACP_PROTOCOL_VERSION,
            "backmux-api",
            env!("CARGO_PKG_VERSION"),
        )
        .wire();
        init["_meta"] = json!({"backmux":meta});
        client.init = client.call("initialize", init)?;
        client.support = Support::from_init(&client.init).map_err(failed)?;
        Ok(client)
    }

    pub(in crate::api) fn set_masker(&self, masker: Arc<SecretMasker>) {
        self.route.lock().unwrap().output = crate::acp::masking::Output::new(masker);
    }

    pub fn closed(&self) -> bool {
        self.route.lock().unwrap().closed
    }
    pub fn session(&self) -> Value {
        self.route.lock().unwrap().session.clone()
    }
    pub fn busy(&self) -> bool {
        let state = self.route.lock().unwrap();
        state.busy || state.has_turn()
    }

    pub(super) fn request(&mut self, method: &str, params: Value, turn: bool) -> Result<Ticket> {
        let id = self.next;
        self.next += 1;
        let (tx, rx) = mpsc::channel();
        let mut state = self.route.lock().unwrap();
        if state.closed {
            return Err(failed("The broker connection closed."));
        }
        if turn && state.has_turn() {
            return Err(failed("This client already has an active prompt."));
        }
        if method == "session/prompt" && !state.controller {
            return Err(router::read_only());
        }
        let ticket = Ticket {
            deadline: self.deadline,
            writer: self.writer.clone(),
            route: self.route.clone(),
            id,
            rx,
        };
        let turn =
            turn.then(|| Box::new(Turn::new(params["sessionId"].clone(), self.support.version)));
        state.pending.insert(
            id,
            Request {
                tx,
                method: method.to_owned(),
                turn,
            },
        );
        drop(state);
        self.writer
            .send(json!({"jsonrpc":"2.0","method":method,"id":id,"params":params}).to_string())
            .map_err(failed)?;
        Ok(ticket)
    }
    pub fn call(&mut self, method: &str, params: Value) -> Result<Value> {
        self.request(method, params, false)?.wait(None)
    }
    pub fn join(&mut self, requested: Option<&str>, cwd: &Value) -> Result<()> {
        let method = if self.support.version == 2 {
            "session/resume"
        } else {
            "session/load"
        };
        let session = requested
            .map(|s| json!(s))
            .unwrap_or_else(|| self.session());
        let mut params = json!({"sessionId":session,"cwd":cwd,"mcpServers":[]});
        if self.support.version == 1 {
            params["replayFrom"] = json!(u64::MAX);
        }
        self.joined = self.call(method, params)?;
        Ok(())
    }
    pub fn cancel_activity(&mut self, target: &Value) -> Result<()> {
        let kind = serde_json::from_value(target["kind"].clone()).map_err(failed)?;
        let sid = target["sessionId"].as_str().unwrap_or("");
        let id = target["id"].as_str().unwrap_or("");
        let (method, params) = {
            let state = self.route.lock().unwrap();
            if !state.controller {
                return Err(router::read_only());
            }
            state.activities.get(kind,sid,id).and_then(|a|a.cancel_message())
                .ok_or_else(||Reply::fail("not_cancellable",
                    "This activity cannot be cancelled. Check agent.status for available actions.", "acp"))?
        };
        if method == "session/cancel" {
            self.writer
                .send(json!({"jsonrpc":"2.0","method":method,"params":params}).to_string())
                .map_err(failed)?;
        } else {
            self.call(method, params)?;
        }
        Ok(())
    }

    pub fn configure(&mut self, key: &str, value: &Value) -> Result<Value> {
        let (method, params) = {
            let state = self.route.lock().unwrap();
            if !state.controller {
                return Err(router::read_only());
            }
            state
                .config
                .request(
                    state.session.as_str().unwrap_or_default(),
                    self.support.version,
                    key,
                    value,
                )
                .map_err(|msg| Reply::fail("invalid_option", &msg, "acp"))?
        };
        self.call(method, params)
    }

    pub fn discover(&mut self, args: &Value) -> Result<Value> {
        if !self.support.list {
            return Err(Reply::fail("unsupported",
                "The harness does not advertise session/list. Use agent.history for this broker's saved sessions.", "acp"));
        }
        if !self.route.lock().unwrap().controller {
            return Err(router::read_only());
        }
        let mut params = json!({});
        if let Some(cwd) = args["cwd"].as_str() {
            if !Path::new(cwd).is_absolute() {
                return Err(failed("The working directory must be an absolute path."));
            }
            params["cwd"] = json!(cwd);
        }
        if let Some(cursor) = args.get("cursor") {
            params["cursor"] = cursor.clone();
        }
        let page = self.call("session/list", params)?;
        crate::acp::lifecycle::session_page(&page).map_err(failed)?;
        Ok(page)
    }

    pub fn cancel(&self) -> Result<()> {
        let state = self.route.lock().unwrap();
        if !state.controller {
            return Err(router::read_only());
        }
        if !state.has_turn() && !state.busy {
            return Err(Reply::fail(
                "idle",
                "The session has no active turn.",
                "acp",
            ));
        }
        self.writer.send(cancel(&state.session)).map_err(failed)
    }
}
