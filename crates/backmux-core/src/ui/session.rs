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
use std::time::{Duration, Instant};

use serde_json::{json, Value};

use super::commands::TranscriptEntry;
use super::config_picker::PolicyChoice;
use super::registry::HarnessCommand;
use super::session_config::ConfigOptions;
use super::permission::PermKey;
use super::session_stream::{Live, Stream};
use super::status::SessionState;
use super::transcript_view::DetailedTranscript;
use super::turn::Turn;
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
pub(crate) enum Pending {
    Initialize,
    Join,
    NewSession,
    Prompt,
    TakeControl,
    /// `session/set_config_option` for the option with this ID.
    SetConfig(String),
    /// Legacy v1 `session/set_mode` for `(option_id, mode_value)`.
    SetMode(String, String),
    /// `_backmux/set_policy`.
    SetPolicy,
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
    /// Optional policy the interface applies automatically upon holding control.
    pub desired_policy: Option<PolicyChoice>,
}

/// One attached ACP broker session.
#[derive(Debug)]
pub struct Session {
    pub(crate) target: SessionTarget,
    pub(super) protocol: u64,
    pub(crate) session_id: String,
    pub(super) client_id: Option<u64>,
    pub(crate) controlling: bool,
    joined: bool,
    next_id: u64,
    pending: HashMap<u64, Pending>,
    pub(super) prompts_running: usize,
    pub(super) agent_turn: bool,
    pub(super) cancelling: bool,
    pub(super) turn_started_at: Option<Instant>,
    pub(super) queued: VecDeque<String>,
    pub(super) turn: Turn,
    pub(crate) config: ConfigOptions,
    pub(crate) policy: PolicyChoice,
    pub(crate) sandboxed: bool,
    pub(crate) sandbox_fallback: Option<String>,
    pub(crate) sandbox_fallback_shown: bool,
    pub(super) commands: Option<Vec<HarnessCommand>>,
    pub(super) pending_commands: HashMap<String, Vec<HarnessCommand>>,
    pub(super) stream: Stream,
    pub(super) transcript: DetailedTranscript,
}

pub(super) fn blank() -> TranscriptEntry {
    TranscriptEntry::Separator
}

/// A notice and the blank line after it.
fn notice(text: impl Into<String>) -> Effect {
    Effect::Print(vec![TranscriptEntry::Notice(text.into()), blank()])
}

impl Session {
    pub fn new(target: SessionTarget) -> Self {
        let mut turn = Turn::default();
        if !target.cwd.is_empty() {
            turn.set_paths(
                std::path::PathBuf::from(&target.cwd),
                std::env::var_os("HOME").map(std::path::PathBuf::from),
            );
        }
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
            cancelling: false,
            turn_started_at: None,
            queued: VecDeque::new(),
            turn,
            config: ConfigOptions::default(),
            policy: PolicyChoice::Ask,
            sandboxed: false,
            sandbox_fallback: None,
            sandbox_fallback_shown: false,
            commands: None,
            pending_commands: HashMap::new(),
            stream: Stream::default(),
            transcript: DetailedTranscript::default(),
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

    /// True while an `Esc` interrupt is waiting for the agent's prompt response.
    pub fn is_cancelling(&self) -> bool {
        self.cancelling && self.prompts_running > 0
    }

    /// True while a prompt that this pane sent has no response yet.
    pub fn is_running(&self) -> bool {
        self.prompts_running > 0
    }

    /// True while any turn (this pane's or another controller's) is running.
    pub fn is_turn_running(&self) -> bool {
        self.prompts_running > 0 || self.agent_turn
    }

    /// Prompts queued while a v1 turn is running (shown dim in live area until sent).
    pub fn queued(&self) -> &VecDeque<String> {
        &self.queued
    }

    /// Elapsed duration of the active turn, or `None` when idle.
    pub fn turn_elapsed(&self) -> Option<Duration> {
        self.is_turn_running().then(|| self.turn_started_at.map_or(Duration::ZERO, |t| t.elapsed()))
    }

    /// The left side of the status line.
    pub fn state(&self) -> SessionState {
        let controlling = self.controlling;
        if !self.joined {
            SessionState::Connecting
        } else if self.turn.permission_count() > 0 {
            SessionState::WaitingForUser {
                controlling,
                count: self.turn.permission_count(),
            }
        } else if let Some(who) = self.turn.waiting_for().filter(|_| !controlling) {
            SessionState::WaitingForController { who }
        } else if self.cancelling && self.prompts_running > 0 {
            SessionState::Stopping { controlling }
        } else if self.prompts_running > 0 || self.agent_turn {
            SessionState::Running { controlling }
        } else {
            SessionState::Idle { controlling }
        }
    }

    /// The harness's commands, once after each change.
    pub fn take_commands(&mut self) -> Option<Vec<HarnessCommand>> {
        self.commands.take()
    }

    pub fn set_width(&mut self, w: u16) { self.stream.set_width(w); }
    pub fn live(&self) -> Option<Live> {
        self.stream.live()
    }

    /// Tool calls, the plan, and the permission box.
    pub fn turn(&self) -> &Turn {
        &self.turn
    }

    pub fn last_thought(&self) -> &str {
        self.stream.last_thought()
    }

    /// Full chronological session details for the `Ctrl-O` detailed transcript view.
    pub fn detailed_transcript(&self) -> &DetailedTranscript {
        &self.transcript
    }

    /// A key for the permission box: sends the answer once one is chosen.
    pub fn permission_key(&mut self, key: PermKey) -> Vec<Effect> {
        self.turn.key(key)
    }

    pub(crate) fn request(&mut self, method: &str, params: Value, kind: Pending) -> Effect {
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
        if self.is_clearing() || (self.prompts_running > 0 && self.protocol < 2) {
            self.queued.push_back(text.to_string());
            return Vec::new();
        }
        let mut entries = self.stream.close();
        entries.push(user.clone());
        self.transcript.push_user_prompt(text);
        entries.push(blank());
        self.stream.note_blank_emitted();
        vec![Effect::Print(entries), self.send_prompt(text)]
    }

    /// `/clear`: requests a fresh ACP session (`session/new`) with the same agent.
    /// Refuses while a turn is running so in-flight prompts and queues stay intact.
    pub fn clear_session(&mut self) -> Vec<Effect> {
        if !self.joined {
            return vec![notice("The agent is still connecting.")];
        }
        if !self.controlling {
            return vec![notice("This pane is watching. Ctrl-T to take control.")];
        }
        if self.is_clearing() {
            return vec![notice("Already starting a new session…")];
        }
        if self.is_turn_running() {
            return vec![notice("A turn is running; press Esc first.")];
        }
        let params = json!({
            "cwd": self.target.cwd,
            "mcpServers": [],
            "_meta": {"backmux": {"replace": true, "client": {"name": self.target.client_name}}},
        });
        vec![self.request("session/new", params, Pending::NewSession)]
    }

    pub(super) fn send_prompt(&mut self, text: &str) -> Effect {
        if self.prompts_running == 0 && !self.agent_turn {
            self.turn_started_at = Some(Instant::now());
        }
        self.prompts_running += 1;
        let params = json!({"sessionId": self.session_id, "prompt": [{"type": "text", "text": text}]});
        self.request("session/prompt", params, Pending::Prompt)
    }

    /// Esc: `session/cancel` while this pane's turn runs; idempotent when
    /// already cancelling. Marks open tool calls cancelled immediately, prints
    /// `Interrupted.` below the turn, and sets `cancelling` so the status line
    /// shows `stopping` until the agent answers.
    pub fn cancel(&mut self) -> Vec<Effect> {
        if !self.controlling || self.prompts_running == 0 || self.cancelling {
            return Vec::new();
        }
        self.cancelling = true;
        let mut entries = self.stream.end_turn();
        entries.extend(self.turn.cancel_tools());
        let mut out = self.turn.cancel();
        let msg = json!({"jsonrpc": "2.0", "method": "session/cancel", "params": {"sessionId": self.session_id}});
        out.push(Effect::Send(msg));
        entries.push(TranscriptEntry::Notice("Interrupted.".into()));
        entries.push(blank());
        self.stream.note_blank_emitted();
        out.push(Effect::Print(entries));
        out
    }

    /// Ctrl-T: `_backmux/take_control`.
    pub fn take_control(&mut self) -> Vec<Effect> {
        if self.controlling {
            return vec![notice("This pane already controls the session.")];
        }
        vec![self.request("_backmux/take_control", json!({}), Pending::TakeControl)]
    }

    /// The connection to the broker ended.
    pub fn closed(&mut self, why: &str) -> Vec<Effect> {
        self.prompts_running = 0;
        self.agent_turn = false;
        self.cancelling = false;
        self.turn_started_at = None;
        let mut entries = self.stream.end_turn();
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

    /// A request from the agent. A permission request opens the permission
    /// box; other requests name capabilities this client did not offer.
    fn agent_request(&mut self, method: &str, id: Value, msg: &Value) -> Vec<Effect> {
        if method == "session/request_permission" {
            let mut entries = self.stream.close();
            let flushed = self.turn.flush_group();
            if !flushed.is_empty() {
                self.stream.note_tool_printed();
                entries.extend(flushed);
            }
            self.turn.request(id, &msg["params"]);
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
                self.apply_backmux_meta(meta);
                let method = if self.protocol >= 2 { "session/resume" } else { "session/load" };
                let params = json!({
                    "sessionId": self.session_id, "cwd": self.target.cwd, "mcpServers": [],
                    "_meta": self.role_meta(),
                });
                // Quiet startup: no raw broker IDs; emit a single dim ready line when controlling,
                // or a concise watching notice when observing another controller's session.
                let mut out = Vec::new();
                if self.controlling {
                    out.push(Effect::Print(vec![
                        TranscriptEntry::Dim(format!("{} · ready", self.target.harness)),
                        blank(),
                    ]));
                } else {
                    out.push(notice("This pane is watching. Ctrl-T to take control."));
                }
                out.push(self.request(method, params, Pending::Join));
                out
            }
            Pending::Join => {
                self.joined = true;
                self.controlling = meta["role"] == "controller";
                self.apply_backmux_meta(meta);
                self.config.replace_from_result(result);
                if let Some(list) = result.get("availableCommands") {
                    self.set_commands(list);
                }
                let mut out = vec![Effect::Print(self.stream.close())];
                if let Some(fb) = self.take_sandbox_fallback_notice() {
                    out.push(fb);
                }
                out.extend(self.maybe_apply_desired_policy());
                out
            }
            Pending::NewSession => self.on_new_session_reply(result, meta),
            Pending::Prompt => self.turn_ended(result["stopReason"].as_str().unwrap_or("end_turn")),
            Pending::TakeControl => {
                // The broker's controller_changed event, sent first, usually said so.
                let was = std::mem::replace(&mut self.controlling, true);
                let mut out = if was { Vec::new() } else { vec![notice("This pane controls the session.")] };
                out.extend(self.maybe_apply_desired_policy());
                out
            }
            Pending::SetConfig(id) => {
                self.config.replace(result.get("configOptions"));
                let value = self.config.current_name_of(&id);
                vec![notice(format!("{}: {}", self.config.option_name(&id), value.unwrap_or_default()))]
            }
            Pending::SetMode(id, val) => {
                self.config.set_current_by_id(&id, &val);
                let value = self.config.current_name_of(&id);
                vec![notice(format!("{}: {}", self.config.option_name(&id), value.unwrap_or(val)))]
            }
            Pending::SetPolicy => self.on_set_policy_response(result),
        }
    }

    fn on_error(&mut self, kind: Pending, err: &Value) -> Vec<Effect> {
        let code = err["code"].as_i64().unwrap_or(0);
        let message = super::format_ui::sanitize_agent_text(err["message"].as_str().unwrap_or("error"));
        if kind == Pending::Initialize && code == ERR_UNSUPPORTED_PROTOCOL_VERSION {
            if let Some(v) = err["data"]["supported"].as_u64().filter(|v| *v != self.protocol) {
                self.protocol = v;
                return self.start();
            }
        }
        let mut out = Vec::new();
        if kind == Pending::NewSession {
            out.push(notice(format!(
                "Could not start a new session: {message}. The current session continues."
            )));
            self.flush_queued_prompts(&mut out);
            return out;
        }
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

    pub(super) fn is_clearing(&self) -> bool {
        self.pending.values().any(|p| matches!(p, Pending::NewSession))
    }

    pub(super) fn set_commands(&mut self, list: &Value) {
        self.commands = Some(HarnessCommand::parse_list(&self.target.harness, list));
    }
}
