//! The interface's ACP client for one broker session, as a state machine:
//! each call takes a line from the broker or an action of the person and
//! returns the JSON-RPC messages to send and the transcript entries to print.
//! It does no I/O; `agent_conn` carries the lines.
//!
//! Joining (docs/acp-interface.md, section 4): `initialize`, which the broker
//! answers from its cache with this client's role and the broker's session
//! ID in `_meta.backmux`; then `session/resume` (ACP v2) or `session/load`
//! (v1) with that session ID. The broker replays the session's log, sends a
//! `_backmux/event` of type `replay_complete`, and answers the join; live
//! updates follow. A controller's prompt and its response pass through the
//! broker; an observer's are refused with -31001.

use std::collections::{HashMap, VecDeque};

use serde_json::{json, Value};

use super::commands::TranscriptEntry;
use super::registry::HarnessCommand;
use super::session_config::ConfigOptions;
use super::session_stream::{content_text, Live, Stream};
use super::status::{AgentStatus, SessionState};
use crate::acp::protocol::{ERR_READ_ONLY_OBSERVER, ERR_UNSUPPORTED_PROTOCOL_VERSION};

/// What a call asks the caller to do.
#[derive(Debug, Clone, PartialEq)]
pub enum Effect {
    /// Send this JSON-RPC message to the broker.
    Send(Value),
    /// Print these entries in the transcript.
    Print(Vec<TranscriptEntry>),
}

/// The request an outstanding ID belongs to.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Pending {
    Initialize,
    Join,
    Prompt,
    TakeControl,
    /// `session/set_config_option` for the option with this ID.
    SetConfig(String),
}

/// Where the session is attached and how this pane joins it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionTarget {
    /// The broker's record ID.
    pub broker_id: String,
    /// The harness name: the status line's first item and the prefix of
    /// the harness's commands.
    pub harness: String,
    /// The machine the harness runs on, when it is not this one.
    pub machine: Option<String>,
    /// The folder named in `session/resume` or `session/load`.
    pub cwd: String,
    /// Ask for control when joining (`_meta.backmux.role`).
    pub want_control: bool,
    /// The name other clients' notices use (`_meta.backmux.client.name`).
    pub client_name: String,
}

/// One attached ACP broker session.
#[derive(Debug)]
pub struct Session {
    target: SessionTarget,
    protocol: u64,
    session_id: String,
    client_id: Option<u64>,
    controlling: bool,
    joined: bool,
    next_id: u64,
    pending: HashMap<u64, Pending>,
    prompts_running: usize,
    agent_turn: bool,
    queued: VecDeque<String>,
    waiting_permission: bool,
    config: ConfigOptions,
    commands: Option<Vec<HarnessCommand>>,
    stream: Stream,
}

fn blank() -> TranscriptEntry {
    TranscriptEntry::Plain(String::new())
}

/// A notice and the blank line after it.
fn notice(text: impl Into<String>) -> Effect {
    Effect::Print(vec![TranscriptEntry::Notice(text.into()), blank()])
}

impl Session {
    pub fn new(target: SessionTarget) -> Self {
        Self {
            target,
            protocol: 2,
            session_id: String::new(),
            client_id: None,
            controlling: false,
            joined: false,
            next_id: 1,
            pending: HashMap::new(),
            prompts_running: 0,
            agent_turn: false,
            queued: VecDeque::new(),
            waiting_permission: false,
            config: ConfigOptions::default(),
            commands: None,
            stream: Stream::default(),
        }
    }

    pub fn broker_id(&self) -> &str {
        &self.target.broker_id
    }

    pub fn harness(&self) -> &str {
        &self.target.harness
    }

    pub fn controlling(&self) -> bool {
        self.controlling
    }

    /// True while a prompt that this pane sent has no response yet.
    pub fn is_running(&self) -> bool {
        self.prompts_running > 0
    }

    /// The left side of the status line.
    pub fn state(&self) -> SessionState {
        let controlling = self.controlling;
        if !self.joined {
            SessionState::Connecting
        } else if self.waiting_permission {
            SessionState::WaitingForUser { controlling }
        } else if self.prompts_running > 0 || self.agent_turn {
            SessionState::Running { controlling }
        } else {
            SessionState::Idle { controlling }
        }
    }

    /// The right side of the status line, from the config options.
    pub fn agent_status(&self) -> AgentStatus {
        AgentStatus {
            harness: self.target.harness.clone(),
            model: self.config.current_name("model"),
            thinking: self.config.current_name("thought_level"),
            machine: self.target.machine.clone(),
        }
    }

    /// The harness's commands, once after each change.
    pub fn take_commands(&mut self) -> Option<Vec<HarnessCommand>> {
        self.commands.take()
    }

    pub fn live(&self) -> Option<Live> {
        self.stream.live()
    }

    pub fn last_thought(&self) -> &str {
        self.stream.last_thought()
    }

    fn request(&mut self, method: &str, params: Value, kind: Pending) -> Effect {
        let id = self.next_id;
        self.next_id += 1;
        self.pending.insert(id, kind);
        Effect::Send(json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}))
    }

    /// `_meta.backmux`: the role asked for (none means the broker's choice)
    /// and the client's name.
    fn role_meta(&self) -> Value {
        let role = self.target.want_control.then_some("controller");
        json!({"backmux": {"role": role, "client": {"name": self.target.client_name}}})
    }

    /// The first message: `initialize`.
    pub fn start(&mut self) -> Vec<Effect> {
        let params = json!({
            "protocolVersion": self.protocol,
            "clientCapabilities": {"fs": {"readTextFile": false, "writeTextFile": false}, "terminal": false},
            "clientInfo": {"name": "backmux-interface", "version": env!("CARGO_PKG_VERSION")},
            "_meta": self.role_meta(),
        });
        vec![self.request("initialize", params, Pending::Initialize)]
    }

    /// Sends `text` as the next prompt, or queues it while a v1 agent's turn
    /// runs. An observer sends nothing.
    pub fn prompt(&mut self, text: &str) -> Vec<Effect> {
        let user = TranscriptEntry::UserMessage(text.to_string());
        let refused = |why: &str| {
            let entries = vec![user.clone(), TranscriptEntry::Notice(why.to_string()), blank()];
            vec![Effect::Print(entries)]
        };
        if !self.joined {
            return refused("The agent is still connecting; the message was not sent.");
        }
        if !self.controlling {
            return refused("This pane is watching, so the message was not sent. Ctrl-T to take control.");
        }
        let mut entries = self.stream.close();
        entries.push(user.clone());
        if self.prompts_running > 0 && self.protocol < 2 {
            self.queued.push_back(text.to_string());
            entries.push(TranscriptEntry::Notice(
                "The agent is busy. The message is queued and is sent when the turn ends.".to_string(),
            ));
            entries.push(blank());
            return vec![Effect::Print(entries)];
        }
        entries.push(blank());
        vec![Effect::Print(entries), self.send_prompt(text)]
    }

    fn send_prompt(&mut self, text: &str) -> Effect {
        self.prompts_running += 1;
        let params = json!({"sessionId": self.session_id, "prompt": [{"type": "text", "text": text}]});
        self.request("session/prompt", params, Pending::Prompt)
    }

    /// Esc: `session/cancel` while this pane's turn runs.
    pub fn cancel(&mut self) -> Vec<Effect> {
        if !self.controlling || self.prompts_running == 0 {
            return Vec::new();
        }
        let msg = json!({"jsonrpc": "2.0", "method": "session/cancel", "params": {"sessionId": self.session_id}});
        vec![Effect::Send(msg), notice("Interrupt sent.")]
    }

    /// Ctrl-T: `_backmux/take_control`.
    pub fn take_control(&mut self) -> Vec<Effect> {
        if self.controlling {
            return vec![notice("This pane already controls the session.")];
        }
        vec![self.request("_backmux/take_control", json!({}), Pending::TakeControl)]
    }

    /// Shift-Tab: the next value of the `mode` option.
    pub fn cycle_mode(&mut self) -> Vec<Effect> {
        if !self.controlling {
            return vec![notice("This pane is watching. Ctrl-T to take control.")];
        }
        let Some((id, next)) = self.config.next_value("mode") else {
            return vec![notice("The agent offers no modes.")];
        };
        let params = json!({"sessionId": self.session_id, "configId": id, "value": next.value});
        vec![self.request("session/set_config_option", params, Pending::SetConfig(id))]
    }

    /// The connection to the broker ended.
    pub fn closed(&mut self, why: &str) -> Vec<Effect> {
        let mut entries = self.stream.close();
        entries.push(TranscriptEntry::Notice(format!(
            "The connection to agent {} ended: {why}",
            self.target.broker_id
        )));
        vec![Effect::Print(entries)]
    }

    /// One line from the broker.
    pub fn handle_line(&mut self, line: &str) -> Vec<Effect> {
        let Ok(msg) = serde_json::from_str::<Value>(line.trim()) else {
            return Vec::new();
        };
        match (msg.get("method").and_then(Value::as_str), msg.get("id")) {
            (Some(method), Some(id)) => self.agent_request(method, id.clone(), &msg),
            (Some("session/update"), None) => self.on_update(&msg["params"]),
            (Some("_backmux/event"), None) => self.on_event(&msg["params"]),
            (Some(_), None) => Vec::new(),
            (None, Some(id)) => match id.as_u64().and_then(|n| self.pending.remove(&n).map(|k| (n, k))) {
                Some((_, kind)) => self.on_response(kind, &msg),
                None => Vec::new(),
            },
            (None, None) => Vec::new(),
        }
    }

    /// A request from the agent. Permission requests wait for the controller
    /// (answering them comes with the tool interface); other requests name
    /// capabilities this client did not offer.
    fn agent_request(&mut self, method: &str, id: Value, msg: &Value) -> Vec<Effect> {
        if method == "session/request_permission" {
            self.waiting_permission = true;
            let title = msg["params"]["toolCall"]["title"].as_str().unwrap_or("a tool call");
            let mut entries = self.stream.close();
            entries.push(TranscriptEntry::Notice(format!(
                "The agent asks for permission: {title}. This interface cannot answer permission requests yet. Esc cancels the turn."
            )));
            entries.push(blank());
            return vec![Effect::Print(entries)];
        }
        let err = json!({"jsonrpc": "2.0", "id": id, "error": {"code": -32601, "message": "method not found"}});
        vec![Effect::Send(err)]
    }

    fn on_response(&mut self, kind: Pending, msg: &Value) -> Vec<Effect> {
        if let Some(err) = msg.get("error") {
            return self.on_error(kind, err);
        }
        let result = &msg["result"];
        let meta = &result["_meta"]["backmux"];
        match kind {
            Pending::Initialize => {
                self.protocol = result["protocolVersion"].as_u64().unwrap_or(1);
                self.session_id = meta["sessionId"].as_str().unwrap_or_default().to_string();
                self.client_id = meta["clientId"].as_u64();
                self.controlling = meta["role"] == "controller";
                let method = if self.protocol >= 2 { "session/resume" } else { "session/load" };
                let params = json!({
                    "sessionId": self.session_id, "cwd": self.target.cwd, "mcpServers": [],
                    "_meta": self.role_meta(),
                });
                // Said before the replay, which comes before the join's response.
                let role = if self.controlling { "controls it" } else { "is watching. Ctrl-T to take control" };
                vec![
                    notice(format!("Attached to {} (agent {}). This pane {role}.", self.target.harness, self.target.broker_id)),
                    self.request(method, params, Pending::Join),
                ]
            }
            Pending::Join => {
                self.joined = true;
                self.controlling = meta["role"] == "controller";
                self.config.replace(result.get("configOptions"));
                if let Some(list) = result.get("availableCommands") {
                    self.set_commands(list);
                }
                vec![Effect::Print(self.stream.close())]
            }
            Pending::Prompt => self.turn_ended(result["stopReason"].as_str().unwrap_or("end_turn")),
            Pending::TakeControl => {
                // The broker's controller_changed event, sent first, usually said so.
                let was = std::mem::replace(&mut self.controlling, true);
                if was {
                    Vec::new()
                } else {
                    vec![notice("This pane controls the session.")]
                }
            }
            Pending::SetConfig(id) => {
                self.config.replace(result.get("configOptions"));
                let value = self.config.current_name_of(&id);
                vec![notice(format!("{}: {}", self.config.option_name(&id), value.unwrap_or_default()))]
            }
        }
    }

    fn on_error(&mut self, kind: Pending, err: &Value) -> Vec<Effect> {
        let code = err["code"].as_i64().unwrap_or(0);
        let message = err["message"].as_str().unwrap_or("error");
        if kind == Pending::Initialize && code == ERR_UNSUPPORTED_PROTOCOL_VERSION {
            if let Some(v) = err["data"]["supported"].as_u64().filter(|v| *v != self.protocol) {
                self.protocol = v;
                return self.start();
            }
        }
        let mut out = Vec::new();
        if kind == Pending::Prompt {
            out.extend(self.turn_ended("error"));
        }
        if code == ERR_READ_ONLY_OBSERVER {
            self.controlling = false;
            out.push(notice("This pane is watching, so the broker refused the request. Ctrl-T to take control."));
        } else {
            out.push(notice(format!("The agent returned an error: {message} ({code}).")));
        }
        out
    }

    fn turn_ended(&mut self, stop_reason: &str) -> Vec<Effect> {
        self.prompts_running = self.prompts_running.saturating_sub(1);
        self.waiting_permission = false;
        let mut entries = self.stream.close();
        if !matches!(stop_reason, "end_turn" | "error") {
            entries.push(TranscriptEntry::Notice(format!("The turn ended: {stop_reason}.")));
        }
        entries.push(blank());
        let mut out = vec![Effect::Print(entries)];
        if self.prompts_running == 0 {
            if let Some(next) = self.queued.pop_front() {
                out.push(Effect::Print(vec![
                    TranscriptEntry::Notice("Sending the queued message.".to_string()),
                    TranscriptEntry::UserMessage(next.clone()),
                    blank(),
                ]));
                out.push(self.send_prompt(&next));
            }
        }
        out
    }

    fn set_commands(&mut self, list: &Value) {
        let harness = self.target.harness.clone();
        let commands = list
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|c| {
                Some(HarnessCommand {
                    harness: harness.clone(),
                    name: c.get("name")?.as_str()?.to_string(),
                    description: c["description"].as_str().unwrap_or_default().to_string(),
                    usage: c["input"]["hint"].as_str().unwrap_or_default().to_string(),
                })
            })
            .collect();
        self.commands = Some(commands);
    }

    fn on_update(&mut self, params: &Value) -> Vec<Effect> {
        let update = &params["update"];
        let entries = match update["sessionUpdate"].as_str().unwrap_or("") {
            "user_message_chunk" if self.prompts_running > 0 => Vec::new(),
            "user_message_chunk" => self.stream.user_chunk(&content_text(update)),
            "agent_message_chunk" => self.stream.agent_chunk(&content_text(update)),
            "agent_thought_chunk" => self.stream.thought_chunk(&content_text(update)),
            "tool_call" => self.stream.tool_call(update),
            "tool_call_update" => self.stream.tool_update(update),
            "plan" => self.stream.plan(update),
            "replay_complete" => self.stream.close(),
            "available_commands_update" => {
                self.set_commands(&update["availableCommands"]);
                Vec::new()
            }
            "config_option_update" => {
                self.config.replace(update.get("configOptions"));
                Vec::new()
            }
            "current_mode_update" => {
                if let Some(mode) = update["currentModeId"].as_str() {
                    self.config.set_current("mode", mode);
                }
                Vec::new()
            }
            _ => Vec::new(),
        };
        if entries.is_empty() {
            Vec::new()
        } else {
            vec![Effect::Print(entries)]
        }
    }

    fn on_event(&mut self, params: &Value) -> Vec<Effect> {
        let event = &params["event"];
        let replayed = params["replayed"].as_bool().unwrap_or(false);
        let mut entries = Vec::new();
        match event["type"].as_str().unwrap_or("") {
            "replay_complete" => entries = self.stream.close(),
            "turn_started" | "turn_ended" => self.agent_turn = event["type"] == "turn_started",
            "controller_changed" if !replayed => {
                let now = event["controller"].as_u64();
                let name = event["controllerName"].as_str().map_or_else(|| format!("client {}", now.unwrap_or(0)), str::to_string);
                let was = self.controlling;
                self.controlling = now.is_some() && now == self.client_id;
                let text = match now {
                    _ if self.controlling && !was => "This pane controls the session.".to_string(),
                    _ if self.controlling => String::new(),
                    Some(_) if was => format!("Control moved to {name}. This pane is watching. Ctrl-T to take control."),
                    Some(_) => format!("Control moved to {name}."),
                    None => "No client controls the session.".to_string(),
                };
                if !text.is_empty() {
                    entries = self.stream.close();
                    entries.push(TranscriptEntry::Notice(text));
                }
            }
            "agent_exited" if !replayed => {
                entries = self.stream.close();
                let code = event["code"].as_i64().map_or_else(|| "unknown".to_string(), |c| c.to_string());
                entries.push(TranscriptEntry::Notice(format!("The agent exited (exit status {code}).")));
            }
            "permission_answered" if !replayed => {
                self.waiting_permission = false;
                let by = event["answeredBy"].as_u64();
                if by.is_some() && by != self.client_id {
                    let outcome = event["outcome"]["optionId"].as_str().or(event["outcome"]["outcome"].as_str());
                    entries.push(TranscriptEntry::Notice(format!(
                        "Client {} answered a permission request: {}.",
                        by.unwrap_or_default(),
                        outcome.unwrap_or("answered")
                    )));
                }
            }
            "session_replaced" => entries.push(TranscriptEntry::Notice(
                "The broker could not resume the agent's earlier session and started a new one.".to_string(),
            )),
            _ => {}
        }
        if entries.is_empty() {
            return Vec::new();
        }
        entries.push(blank());
        vec![Effect::Print(entries)]
    }
}
