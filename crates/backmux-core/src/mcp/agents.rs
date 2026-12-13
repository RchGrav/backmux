//! ACP attachments live as long as this MCP connection or until release.
//! Each response goes to the request that owns its ID. A prompt can receive
//! updates while the MCP client steers or cancels the turn.
use super::{actions::Reply, native::Runner, operations::Operation, McpServer};
use crate::{
    acp::{
        event_log::{self, EventLog},
        protocol::InitializeResult,
        queue, sock,
    },
    ui::{
        agent_cmd::running_brokers,
        agent_conn::{ConnEvent, Connection},
        diff_files::SessionDiffs,
    },
    vault::mask::{mask_json_value, SecretMasker},
};
use serde_json::{json, Value};
use std::{
    collections::HashMap,
    path::Path,
    sync::{
        mpsc::{self, Receiver, Sender},
        Arc, Mutex,
    },
    time::Duration,
};

type Result<T> = std::result::Result<T, Reply>;
const DEADLINE: Duration = Duration::from_secs(30);
pub(super) type Sessions = HashMap<String, Session>;
type Pending = Arc<Mutex<HashMap<u64, (bool, Sender<Value>)>>>;

pub(super) struct Session {
    _connection: Connection,
    writer: Sender<String>,
    pending: Pending,
    next: u64,
    init: Value,
    joined: Value,
}

fn failed(msg: impl ToString) -> Reply {
    Reply::fail("acp_error", &msg.to_string(), "acp")
}

fn wait(rx: Receiver<Value>, op: Option<&Operation>) -> Result<Value> {
    loop {
        let msg = rx
            .recv_timeout(if op.is_some() {
                Duration::from_secs(86400)
            } else {
                DEADLINE
            })
            .map_err(failed)?;
        if let Some(error) = msg.get("error") {
            return Err(failed(error));
        }
        if let Some(result) = msg.get("result") {
            return Ok(result.clone());
        }
        if let Some(op) = op {
            op.update(msg)
        }
    }
}

impl Session {
    fn connect(path: &Path, masker: Arc<SecretMasker>, observe: bool) -> Result<Self> {
        let mut conn = Connection::open(path.to_owned(), DEADLINE);
        match conn.recv_timeout(DEADLINE).map_err(failed)? {
            ConnEvent::Connected => {}
            ConnEvent::Closed(e) => return Err(failed(e)),
            _ => return Err(failed("Unexpected broker handshake.")),
        }
        let (events, writer) = conn.split_events();
        let pending: Pending = Default::default();
        let dispatch = pending.clone();
        std::thread::spawn(move || {
            while let Ok(ConnEvent::Line(line)) = events.recv() {
                let Ok(mut msg) = serde_json::from_str::<Value>(&line) else {
                    continue;
                };
                mask_json_value(&mut msg, &masker);
                let mut requests = dispatch.lock().unwrap();
                if msg.get("method").is_none() {
                    if let Some((_, tx)) = msg["id"].as_u64().and_then(|id| requests.remove(&id)) {
                        let _ = tx.send(msg);
                    }
                } else {
                    for (prompt, tx) in requests.values() {
                        if *prompt {
                            let _ = tx.send(msg.clone());
                        }
                    }
                }
            }
            dispatch.lock().unwrap().clear();
        });
        let mut client = Self {
            _connection: conn,
            writer,
            pending,
            next: 1,
            init: Value::Null,
            joined: Value::Null,
        };
        let mut meta = json!({"client":{"name":"Backmux MCP"}});
        if observe {
            meta["role"] = json!("observer")
        }
        client.init = client.call("initialize", json!({"_meta":{"backmux":meta}}))?;
        Ok(client)
    }

    fn request(&mut self, method: &str, params: Value) -> Result<Receiver<Value>> {
        let id = self.next;
        self.next += 1;
        let (tx, rx) = mpsc::channel();
        self.pending
            .lock()
            .unwrap()
            .insert(id, (method == "session/prompt", tx));
        self.writer
            .send(json!({"jsonrpc":"2.0","method":method,"id":id,"params":params}).to_string())
            .map_err(failed)?;
        Ok(rx)
    }
    fn call(&mut self, method: &str, params: Value) -> Result<Value> {
        wait(self.request(method, params)?, None)
    }
    fn join(&mut self, requested: Option<&str>, cwd: &Value) -> Result<()> {
        let method = if self.init["protocolVersion"].as_u64().unwrap_or(1) >= 2 {
            "session/resume"
        } else {
            "session/load"
        };
        let session = requested
            .map(|s| json!(s))
            .unwrap_or_else(|| self.init["_meta"]["backmux"]["sessionId"].clone());
        self.joined = self.call(
            method,
            json!({"sessionId":session,"cwd":cwd,"mcpServers":[],"replayFrom":u64::MAX}),
        )?;
        Ok(())
    }
}

fn history(store: &Path, id: &str, options: &Value, changes: bool) -> Result<Reply> {
    let path = sock::broker_event_log_path(store, id).map_err(failed)?;
    let latest = event_log::latest_segment(&path)
        .map_err(failed)?
        .unwrap_or(1);
    let (segment, mut seq) = if let Some(cursor) = options["cursor"].as_str() {
        let (s, n) = cursor
            .split_once(':')
            .ok_or_else(|| failed("Invalid event cursor."))?;
        (
            s.parse::<u32>().map_err(failed)?,
            n.parse::<u64>().map_err(failed)?,
        )
    } else {
        (latest, 0)
    };
    if segment == 0 || segment > latest {
        return Err(failed("Unknown event segment."));
    }
    let mut events = Vec::new();
    let mut diffs = SessionDiffs::default();
    let limit = options["limit"].as_u64().unwrap_or(50).min(500) as usize;
    EventLog::stream_from(event_log::segment_path(&path, segment), seq, |r| {
        seq = r.seq;
        if changes {
            diffs.note(&r.msg["params"]["update"]);
            true
        } else {
            events.push(r);
            events.len() < limit
        }
    })
    .map_err(failed)?;
    if changes {
        let files = diffs
            .files()
            .iter()
            .map(|f| {
                let mut item = json!({"path":f.path,"added":f.diff.added,"removed":f.diff.removed});
                if options["diff"] == true {
                    let mut text = String::new();
                    for h in &f.diff.hunks {
                        text.push_str(&format!("{}\n", h.header()));
                        for line in &h.lines {
                            text.push(match (line.old, line.new) {
                                (None, _) => '+',
                                (_, None) => '-',
                                _ => ' ',
                            });
                            text.push_str(&line.text);
                            text.push('\n');
                        }
                    }
                    item["diff"] = json!(text);
                }
                item
            })
            .collect::<Vec<_>>();
        return Ok(Reply::ok(json!({"broker":id,"files":files})));
    }
    let mut reply = Reply::ok(json!({"broker":id,"events":events}));
    reply.body["cursor"] = json!(format!("{segment}:{seq}"));
    Ok(reply)
}

impl McpServer {
    pub(super) fn agent_call(&mut self, name: &str, x: &Value, background: bool) -> Result<Reply> {
        let store = &self.config.store_dir;
        if store.as_os_str().is_empty() {
            return Err(failed("No local broker store."));
        }
        if name == "agent.list" {
            if let Some(machine) = x["machine"].as_str().filter(|m| *m != "local") {
                return Runner::new(&self.config, Some(&self.masker)).peer_action(
                    machine,
                    name,
                    x.clone(),
                );
            }
            return Ok(Reply::ok(json!({"brokers":running_brokers(store)})));
        }
        let broker = x["broker"].as_str().unwrap();
        if broker.starts_with('-') || broker.contains('@') {
            return Err(failed("Select a local ACP broker."));
        }
        let runner = Runner::new(&self.config, Some(&self.masker));
        let info = runner
            .command(
                &["info".into(), "--json".into(), broker.into()],
                None,
                "resolve",
            )?
            .json()?;
        let id = info["id"]
            .as_str()
            .ok_or_else(|| failed("Missing broker ID."))?;
        if matches!(name, "agent.events" | "agent.changes") {
            let mut result = history(store, id, x, name == "agent.changes")?;
            mask_json_value(&mut result.body, &self.masker);
            return Ok(result);
        }
        if name == "agent.release" {
            let released = self.agents.remove(id).is_some();
            return Ok(Reply::ok(json!({"broker":id,"released":released})));
        }
        let path = sock::broker_socket_path(store, id).map_err(failed)?;
        let cwd = &info["working"];
        if matches!(name, "agent.status" | "agent.options") {
            let mut observer = Session::connect(&path, self.masker.clone(), true)?;
            let meta = &observer.init["_meta"]["backmux"];
            if name == "agent.status" {
                return Ok(Reply::ok(
                    json!({"broker":id,"host":info["host"],"session":meta["sessionId"],"controller":meta["controllerId"],
                "active_turns":meta["activeTurns"],"mcp":{"configured":meta["mcpConfigured"],"connected":null},"access":meta,"queue_depth":queue::read_queued_msgs(store,id).ok().map(|v|v.len()),"capabilities":observer.init["agentCapabilities"]}),
                ));
            }
            observer.join(None, cwd)?;
            return Ok(Reply::ok(observer.joined));
        }
        if !self.agents.contains_key(id) {
            let mut client = Session::connect(&path, self.masker.clone(), false)?;
            client.join(x["session"].as_str(), cwd)?;
            self.agents.insert(id.into(), client);
        } else if name == "agent.resume" {
            self.agents
                .get_mut(id)
                .unwrap()
                .join(x["session"].as_str(), cwd)?
        }
        let client = self.agents.get_mut(id).unwrap();
        let sid = client.joined["sessionId"].clone();
        let cancel = json!({"jsonrpc":"2.0","method":"session/cancel","params":{"sessionId":sid}})
            .to_string();
        let result = match name {
            "policy.apply" => {
                if !self.config.admin() {
                    return Err(failed("Sandbox administration is unavailable."));
                }
                client.call(
                    "_backmux/set_policy",
                    json!({"mode":x["mode"],"name":x["name"]}),
                )?
            }
            "agent.attach" => client.call("_backmux/take_control", json!({}))?,
            "agent.resume" => client.joined.clone(),
            "agent.cancel" => {
                client.writer.send(cancel).map_err(failed)?;
                return Ok(Reply::new("accepted", json!({"broker":id,"session":sid})));
            }
            "agent.close" => client.call("session/close", json!({"sessionId":sid}))?,
            "agent.clear" => {
                let r = client.call(
                    "session/new",
                    json!({"cwd":cwd,"mcpServers":[],"_meta":{"backmux":{"replace":true}}}),
                )?;
                client.joined = r.clone();
                client.init["_meta"]["backmux"]["sessionId"] = r["sessionId"].clone();
                r
            }
            "agent.configure" => {
                let (method, params) = match x["key"].as_str().unwrap() {
                    "mode" if client.joined["modes"].is_object() => (
                        "session/set_mode",
                        json!({"sessionId":sid,"modeId":x["value"]}),
                    ),
                    "model" if client.joined["models"].is_object() => (
                        "session/set_model",
                        json!({"sessionId":sid,"modelId":x["value"]}),
                    ),
                    _ => (
                        "session/set_config_option",
                        json!({"sessionId":sid,"configId":x["key"],"value":x["value"]}),
                    ),
                };
                client.call(method, params)?
            }
            "agent.prompt" | "agent.steer" => {
                let params = json!({"sessionId":sid,"prompt":[{"type":"text","text":x["text"]}]});
                if name == "agent.steer" {
                    let init: InitializeResult =
                        serde_json::from_value(client.init.clone()).map_err(failed)?;
                    if !init.steering_supported() {
                        return Err(failed("The harness did not advertise steering."));
                    }
                    client.call("_session/steering", params)?
                } else {
                    if client
                        .pending
                        .lock()
                        .unwrap()
                        .values()
                        .any(|(prompt, _)| *prompt)
                    {
                        return Err(failed("A prompt is already active on this connection."));
                    }
                    if background {
                        self.operations.capacity().map_err(failed)?;
                    }
                    let prompt_id = client.next;
                    let pending = client.pending.clone();
                    let rx = client.request("session/prompt", params)?;
                    if background {
                        let writer = client.writer.clone();
                        let owner = id.to_owned();
                        return self
                            .operations
                            .start(move |op| {
                                op.on_cancel(move || {
                                    let requests = pending.lock().unwrap();
                                    if requests.contains_key(&prompt_id) {
                                        let _ = writer.send(cancel);
                                    }
                                });
                                match wait(rx, Some(op)) {
                                    Ok(result) => Reply::ok(
                                        json!({"broker":owner,"session":sid,"result":result}),
                                    ),
                                    Err(r) => r,
                                }
                            })
                            .map_err(failed);
                    }
                    wait(rx, None)?
                }
            }
            _ => return Err(failed("Unknown ACP operation.")),
        };
        let current = client.joined["sessionId"].clone();
        if name == "agent.close" {
            self.agents.remove(id);
        }
        Ok(Reply::ok(
            json!({"broker":id,"session":current,"result":result}),
        ))
    }
}

pub(super) fn system_active(store: &Path, id: &str) -> bool {
    let Ok(path) = sock::broker_socket_path(store, id) else {
        return false;
    };
    let Ok(masker) = SecretMasker::from_pairs(std::iter::empty::<(&str, &str)>()) else {
        return false;
    };
    Session::connect(&path, Arc::new(masker), true)
        .is_ok_and(|s| s.init["_meta"]["backmux"]["builtinSystem"] == true)
}
