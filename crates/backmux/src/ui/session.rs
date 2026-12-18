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
use super::permission::PermKey;
use super::registry::HarnessCommand;
use super::session_config::ConfigOptions;
pub use super::session_stream::{Effect, SessionTarget};
use super::session_stream::{Live, Stream};
use super::status::SessionState;
use super::transcript_view::DetailedTranscript;
use super::turn::Turn;
use crate::acp::harnesses::find_harness;
use crate::acp::registry::resolve_home_dir;

/// The request an outstanding ID belongs to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Pending {
    Initialize,
    Join,
    NewSession,
    Prompt,
    TakeControl,
    CancelActivity(String),
    /// `session/set_config_option` for the option with this ID.
    SetConfig(String),
    /// Legacy v1 `session/set_mode` for `(option_id, mode_value)`.
    SetMode(String, String),
    /// Legacy `session/set_model` for `(option_id, model_value)`.
    SetModel(String, String),
    /// `_backmux/set_policy`.
    SetPolicy,
}

/// One attached ACP broker session.
#[derive(Debug)]
pub struct Session {
    pub(crate) target: SessionTarget,
    pub(super) legacy_route: Option<crate::bmux::gateway::Route>,
    pub(super) gateway: Option<crate::bmux::gateway::monitor::Snapshot>,
    pub(super) protocol: u64,
    pub(super) standard_v2: bool,
    pub(crate) session_id: String,
    pub(super) client_id: Option<u64>,
    pub(crate) controlling: bool,
    joined: bool,
    pub(super) clean_exit: bool,
    pub(super) startup_error_shown: bool,
    pub(super) needs_signin: bool,
    pub(super) key_provider: Option<String>,
    next_id: u64,
    pub(super) pending: HashMap<u64, Pending>,
    pub(super) setup_rpc_failed: bool,
    pub(super) prompts_running: usize,
    pub(super) agent_turn: bool,
    pub(super) activity: super::session_activity::SessionActivity,
    pub(super) foreground: crate::acp::lifecycle::Foreground,
    pub(super) cancelling: bool,
    pub(super) turn_started_at: Option<Instant>,
    pub(super) queued: VecDeque<String>,
    pub(super) turn: Turn,
    pub(crate) config: ConfigOptions,
    pub(crate) policy: PolicyChoice,
    pub(super) commands: Option<Vec<HarnessCommand>>,
    pub(super) pending_commands: HashMap<String, Vec<HarnessCommand>>,
    pub(super) reported_title: Option<String>,
    pub(super) usage: super::session_usage::SessionUsage,
    pub(super) stream: Stream,
    pub(super) transcript: DetailedTranscript,
}

pub(super) fn blank() -> TranscriptEntry {
    TranscriptEntry::Separator
}

/// A notice and the blank line after it.
pub(super) fn notice(text: impl Into<String>) -> Effect {
    Effect::Print(vec![TranscriptEntry::Notice(text.into()), blank()])
}

impl Session {
    pub fn new(target: SessionTarget) -> Self {
        let mut turn = Turn::default();
        if !target.cwd.is_empty() {
            turn.set_paths(
                std::path::PathBuf::from(&target.cwd),
                resolve_home_dir().ok(),
            );
        }
        Self {
            legacy_route: None,
            gateway: None,
            target,
            protocol: crate::acp::protocol::ACP_PROTOCOL_VERSION.into(),
            standard_v2: false,
            session_id: String::new(),
            client_id: None,
            controlling: false,
            joined: false,
            clean_exit: false,
            startup_error_shown: false,
            needs_signin: false,
            key_provider: None,
            next_id: 1,
            pending: HashMap::new(),
            setup_rpc_failed: false,
            prompts_running: 0,
            agent_turn: false,
            activity: Default::default(),
            foreground: Default::default(),
            cancelling: false,
            turn_started_at: None,
            queued: VecDeque::new(),
            turn,
            config: ConfigOptions::default(),
            policy: PolicyChoice::Ask,
            commands: None,
            pending_commands: HashMap::new(),
            reported_title: None,
            usage: Default::default(),
            stream: Stream::default(),
            transcript: DetailedTranscript::default(),
        }
    }

    pub fn broker_id(&self) -> &str {
        &self.target.broker_id
    }

    pub fn client_id(&self) -> Option<u64> {
        self.client_id
    }

    pub fn saw_clean_exit(&self) -> bool {
        self.clean_exit
    }

    pub fn harness(&self) -> &str {
        &self.target.harness
    }

    pub(super) fn display_name(&self) -> &str {
        find_harness(self.harness()).map_or(self.harness(), |s| s.display_name)
    }

    fn ready_banner(&self) -> String {
        let mut parts = vec![self.display_name().to_string(), "ACP connected".into()];
        let conn = match self.route() {
            Some(r) if r.offline => "proxy: offline simulation".to_string(),
            Some(r) => format!("proxy: {}", r.provider),
            None => self.key_provider.as_ref().map_or_else(||"direct (harness login)".into(),|p|format!("direct · {p}")),
        };
        parts.push(conn);
        if let Some(model) = self
            .route()
            .map(|r| r.model.clone())
            .or_else(|| self.config.current_name("model"))
            .filter(|m| !m.is_empty())
        {
            parts.push(model);
        }
        if self.route().is_none() && self.key_provider.is_none() {
            parts.push("sign-in unverified".into());
        }
        parts.join(" · ")
    }

    pub fn controlling(&self) -> bool {
        self.controlling
    }

    /// True until the agent finishes the interrupted turn.
    pub fn is_cancelling(&self) -> bool {
        self.cancelling && self.is_turn_running()
    }

    /// True once the broker has answered `session/resume` or `session/load`.
    pub fn is_joined(&self) -> bool {
        self.joined
    }

    /// True once a startup/handshake error was already printed for this session.
    pub fn startup_error_shown(&self) -> bool {
        self.startup_error_shown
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

    /// Removes all queued prompts and joins them with `\n` so the user can edit
    /// them back in the input box (`Up` on empty input).
    pub fn take_queued(&mut self) -> Option<String> {
        if self.queued.is_empty() {
            return None;
        }
        let items: Vec<String> = self.queued.drain(..).collect();
        Some(items.join("\n"))
    }

    /// `Ctrl-Enter`: sends queued prompts immediately (steering on v2, or
    /// cancelling the active v1 turn so the queued prompt dispatches next).
    pub fn send_queued_now(&mut self, extra: Option<&str>) -> Vec<Effect> {
        if !self.joined || !self.controlling {
            return Vec::new();
        }
        if let Some(text) = extra.filter(|s| !s.trim().is_empty()) {
            self.queued.push_back(text.to_string());
        }
        if self.queued.is_empty() {
            return Vec::new();
        }
        if self.is_turn_running() {
            if self.protocol >= 2 && !self.is_clearing() {
                let mut out = Vec::new();
                self.flush_queued_prompts(&mut out);
                return out;
            }
            return self.cancel();
        }
        let mut out = Vec::new();
        self.flush_queued_prompts(&mut out);
        out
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
        } else if self.cancelling && self.is_turn_running() {
            SessionState::Stopping { controlling }
        } else if self.foreground.state() == Some("requires_action") {
            SessionState::RequiresAction { controlling }
        } else if self.foreground.busy() && self.foreground.state() != Some("running") {
            SessionState::Unknown { controlling }
        } else if self.is_turn_running() {
            SessionState::Running { controlling }
        } else if self.foreground.background_count() > 0 {
            SessionState::Background { controlling, count: self.foreground.background_count() }
        } else {
            SessionState::Idle { controlling }
        }
    }

    /// The harness's commands, once after each change.
    pub fn take_commands(&mut self) -> Option<Vec<HarnessCommand>> {
        self.commands.take()
    }

    /// Any session title reported via ACP `session_info_update`, once after each change.
    pub fn take_reported_title(&mut self) -> Option<String> {
        self.reported_title.take()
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
        json!({"backmux": {"role": role, "owner": self.target.want_control, "client": {"name": self.target.client_name}}})
    }

    /// The first message: `initialize`.
    pub fn start(&mut self) -> Vec<Effect> {
        let mut params = crate::acp::protocol::InitializeParams::new(
            self.protocol as u32, "backmux-interface", env!("CARGO_PKG_VERSION"),
        ).wire();
        params["_meta"] = self.role_meta();
        vec![self.request("initialize", params, Pending::Initialize)]
    }

    /// Sends `text` as the next prompt, or queues it while a v1 agent's turn
    /// runs. An observer keeps its text in the input box and sends nothing.
    pub fn prompt(&mut self, text: &str) -> Vec<Effect> {
        if !self.joined {
            return vec![notice("The agent is still connecting; the message was not sent.")];
        }
        if !self.controlling {
            return vec![notice(
                "This pane is read-only, so nothing was sent. Press Ctrl-T to take control.",
            )];
        }
        if self.is_clearing() || (self.is_turn_running() && self.protocol < 2) {
            self.queued.push_back(text.to_string());
            return Vec::new();
        }
        let mut entries = self.stream.close();
        entries.push(TranscriptEntry::UserMessage(text.to_string()));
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
            return vec![notice("This pane is read-only. Press Ctrl-T to take control.")];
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

    /// Sends a prompt that was already echoed when auto-starting the default
    /// agent. The caller checks `is_joined()` and `controlling()` first so
    /// observer panes can restore the prompt instead of dropping it.
    pub fn prompt_deferred(&mut self, text: &str) -> Vec<Effect> {
        if !self.joined || !self.controlling {
            return Vec::new();
        }
        if self.is_clearing() || (self.is_turn_running() && self.protocol < 2) {
            self.queued.push_back(text.to_string());
            return Vec::new();
        }
        vec![self.send_prompt(text)]
    }

    pub(super) fn send_prompt(&mut self, text: &str) -> Effect {
        if !self.is_turn_running() {
            self.turn_started_at = Some(Instant::now());
        }
        if !self.standard_v2 {
            self.transcript.push_user_prompt(text);
        }
        self.prompts_running += 1;
        let params = json!({"sessionId": self.session_id, "prompt": [{"type": "text", "text": text}]});
        self.request("session/prompt", params, Pending::Prompt)
    }

    /// Esc asks the agent to stop foreground work. A v2 agent reports
    /// which pending requests and tool calls belong to that work.
    pub fn cancel(&mut self) -> Vec<Effect> {
        if !self.controlling || !self.is_turn_running() || self.cancelling {
            return Vec::new();
        }
        self.cancelling = true;
        // A final message or tool result can still arrive. Keep the stream
        // intact until the harness reports how the turn ended.
        let mut out = if self.standard_v2 { Vec::new() } else { self.turn.cancel() };
        let msg = json!({"jsonrpc": "2.0", "method": "session/cancel", "params": {"sessionId": self.session_id}});
        out.push(Effect::Send(msg));
        out
    }

    /// Ctrl-T: `_backmux/take_control`.
    pub fn take_control(&mut self) -> Vec<Effect> {
        if self.controlling {
            return vec![notice("This pane already controls the session.")];
        }
        vec![self.request("_backmux/take_control", json!({}), Pending::TakeControl)]
    }

    /// One line from the broker.
    pub fn handle_line(&mut self, line: &str) -> Vec<Effect> {
        let Ok(msg) = serde_json::from_str::<Value>(line.trim()) else {
            return Vec::new();
        };
        match (msg.get("method").and_then(Value::as_str), msg.get("id")) {
            (Some(method), Some(id)) => self.agent_request(method, id.clone(), &msg),
            (Some("$/cancel_request"), None) => {
                self.turn.dismiss(&msg["params"]["requestId"]);
                Vec::new()
            }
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
            let params = &msg["params"];
            let child = params["sessionId"].as_str().filter(|s|*s != self.session_id);
            if child.is_none() && params["subject"]["type"] == "tool_call" {
                let mut call=crate::acp::activity::permission_call(params);
                if call.is_object() {
                    call["sessionUpdate"]=json!("tool_call_update");
                    entries.extend(self.turn.tool_update(&call));
                    self.record_tool_in_transcript(&call);
                }
            }
            let origin=child.map(|sid|format!("Session {}", super::format_ui::sanitize_agent_text(sid)));
            self.turn.request_for(id, params, origin, self.standard_v2);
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
                match crate::acp::lifecycle::Support::from_init(result) {
                    Ok(support) => self.protocol = support.version.into(),
                    Err(message) => return self.on_error(kind, &json!({"message": message})),
                }
                self.standard_v2 = self.protocol == 2 && result["info"].is_object();
                self.session_id = meta["sessionId"].as_str().unwrap_or_default().to_string();
                self.client_id = meta["clientId"].as_u64();
                self.controlling = meta["role"] == "controller";
                self.apply_backmux_meta(meta);
                let method = if self.protocol >= 2 { "session/resume" } else { "session/load" };
                let mut params = json!({
                    "sessionId": self.session_id, "cwd": self.target.cwd, "mcpServers": [],
                    "_meta": self.role_meta(),
                });
                if self.protocol == 2 {
                    params["replayFrom"] = json!({"type":"start"});
                }
                let mut out = Vec::new();
                if !self.controlling {
                    let display = self.display_name();
                    out.push(notice(format!(
                        "Opened {display} in a read-only pane (another pane currently controls it). Press Ctrl-T to take control here, or /agent for the menu."
                    )));
                }
                out.push(self.request(method, params, Pending::Join));
                out
            }
            Pending::Join => {
                self.joined = true;
                // Only older brokers require the saved connection record.
                if meta.get("gateway").is_none() && self.gateway.is_none() {
                    self.legacy_route = crate::bmux::gateway::broker_route(self.broker_id());
                }
                self.controlling = meta["role"] == "controller";
                self.apply_backmux_meta(meta);
                self.config.replace_from_result(result);
                if let Some(list) = result.get("availableCommands") {
                    self.set_commands(list);
                }
                let mut out = vec![Effect::Print(self.stream.close())];
                if self.controlling && !self.is_turn_running() {
                    out.push(Effect::Print(vec![
                        TranscriptEntry::Dim(self.ready_banner()),
                        blank(),
                    ]));
                }
                out.extend(self.maybe_apply_desired_policy());
                out
            }
            Pending::NewSession => self.on_new_session_reply(result, meta),
            Pending::Prompt => self.prompt_answered(result),
            Pending::CancelActivity(name) => vec![notice(format!("The agent accepted the cancellation request for {name}."))],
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
            Pending::SetMode(id, val) | Pending::SetModel(id, val) => {
                self.config.set_current_by_id(&id, &val);
                let value = self.config.current_name_of(&id);
                vec![notice(format!("{}: {}", self.config.option_name(&id), value.unwrap_or(val)))]
            }
            Pending::SetPolicy => self.on_set_policy_response(result),
        }
    }

    pub(super) fn is_clearing(&self) -> bool {
        self.pending.values().any(|p| matches!(p, Pending::NewSession))
    }

    pub(super) fn set_commands(&mut self, list: &Value) {
        self.commands = Some(HarnessCommand::parse_list(&self.target.harness, list));
    }
}
