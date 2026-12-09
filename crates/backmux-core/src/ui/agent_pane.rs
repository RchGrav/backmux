//! The interface's attached agent: `/agent`, the connection, the session
//! state machine, and what they show (transcript entries, the status line,
//! the harness's commands in the menu, and the live area above the input:
//! the plan, running tool calls, the text still arriving, and the
//! permission box).

use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::thread;
use std::time::Duration;

use crossterm::event::KeyCode;
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};

use super::agent_cmd::{
    handle_default_cmd, inspect_broker, plan, resolve_default_start, running_brokers, start_broker,
    AgentPlan,
};
use super::agent_conn::{ConnEvent, Connection};
use super::agent_picker::{run_install_action, AgentPicker, InstallPrompt, PickerAction};
use super::commands::TranscriptEntry;
use super::diff_files::SessionDiffs;
use super::menu::CommandMenu;
use super::permission::PermKey;
use super::session::{Effect, Session, SessionTarget};
use super::session_stream::Live;
use super::setup::UiSettings;
use super::status::{SessionState, StatusState};
use super::tool_view::{turn_lines, wrap};
use crate::acp::registry::{detect_registry_agents, load_registry, AgentAvailability, Platform};
use crate::acp::sock::broker_socket_path;

/// How long the interface tries to reach a broker's socket.
const CONNECT_WAIT: Duration = Duration::from_secs(15);
/// Most rows the Ctrl-O panel takes.
const PANEL_ROWS: usize = 12;

/// The name this pane gives the broker: "<chat name>'s interface", or
/// "interface" when the `chat-name` setting is unset.
fn client_name(chat_name: Option<&str>) -> String {
    match chat_name.filter(|n| !n.is_empty()) {
        Some(name) => format!("{name}'s interface"),
        None => "interface".to_string(),
    }
}

type PendingStartResult = Result<(SessionTarget, bool), String>;

/// The agent this pane is attached to, if any.
pub struct AgentPane {
    store: Option<PathBuf>,
    cwd: PathBuf,
    attached: Option<(Session, Connection)>,
    pending_start: Option<(String, Receiver<PendingStartResult>)>,
    picker: Option<AgentPicker>,
    install_prompt: Option<InstallPrompt>,
    reasoning_open: bool,
}

impl AgentPane {
    pub fn new(store: Option<PathBuf>, cwd: &Path) -> Self {
        Self {
            store,
            cwd: cwd.to_path_buf(),
            attached: None,
            pending_start: None,
            picker: None,
            install_prompt: None,
            reasoning_open: false,
        }
    }

    pub fn is_attached(&self) -> bool {
        self.attached.is_some()
    }

    pub fn picker(&self) -> Option<&AgentPicker> {
        self.picker.as_ref()
    }

    pub fn install_prompt(&self) -> Option<&InstallPrompt> {
        self.install_prompt.as_ref()
    }

    /// Starts or attaches to `default_agent` in the background on interface open.
    /// Pressing Esc cancels startup and leaves the interface idle.
    pub fn auto_start_default(&mut self, default_agent: &str) -> Vec<TranscriptEntry> {
        let Some(store) = self.store.clone() else {
            return Vec::new();
        };
        let home = std::env::var_os("HOME").map(PathBuf::from).unwrap_or_default();
        let cname = client_name(UiSettings::load(&home).chat_name.as_deref());
        let agent_id = default_agent.to_string();
        let cwd = self.cwd.clone();
        let (tx, rx) = mpsc::channel();
        thread::spawn(move || {
            let _ = tx.send(resolve_default_start(&store, &home, &cwd, &agent_id, cname));
        });
        self.pending_start = Some((default_agent.to_string(), rx));
        vec![TranscriptEntry::Notice(format!(
            "Starting default agent {default_agent}… (Esc to cancel)"
        ))]
    }

    /// `/agent ARGS`: opens the registry selector, manages `default-agent`,
    /// starts a broker, or attaches to a running one.
    pub fn command(&mut self, args: &[String]) -> Vec<TranscriptEntry> {
        let home = std::env::var_os("HOME").map(PathBuf::from).unwrap_or_default();
        let settings = UiSettings::load(&home);
        let reg = load_registry(&home);
        let reg_ids: Vec<String> = reg.agents.iter().map(|a| a.id.clone()).collect();
        let running = if args.is_empty() {
            self.store.as_deref().map(running_brokers).unwrap_or_default()
        } else {
            Vec::new()
        };
        match plan(args, &running, &reg_ids) {
            Err(msg) => vec![TranscriptEntry::Notice(msg)],
            Ok(AgentPlan::Default { value }) => handle_default_cmd(value.as_deref(), &settings),
            Ok(AgentPlan::Picker) => {
                let path_var = std::env::var("PATH").unwrap_or_default();
                let entries = detect_registry_agents(&reg, &path_var, &home, &Platform::current());
                self.picker = Some(AgentPicker::new(entries, settings.default_agent));
                Vec::new()
            }
            Ok(AgentPlan::Start { harness, command }) => {
                if command.is_empty() {
                    let path_var = std::env::var("PATH").unwrap_or_default();
                    let entries = detect_registry_agents(&reg, &path_var, &home, &Platform::current());
                    if let Some(entry) = entries.into_iter().find(|e| e.agent.id.eq_ignore_ascii_case(&harness)) {
                        match entry.availability {
                            AgentAvailability::Available(method) => {
                                let act = run_install_action(&entry.agent, &method, &home, false);
                                return self.finish_picker_action(act);
                            }
                            AgentAvailability::Unsupported(why) => {
                                return vec![TranscriptEntry::Notice(format!(
                                    "{harness} cannot be installed here: {why}."
                                ))];
                            }
                            AgentAvailability::Installed { .. } => {}
                        }
                    }
                }
                self.launch_broker(&harness, &command)
            }
            Ok(AgentPlan::Attach { target }) => self.attach_broker(&target),
        }
    }

    /// Handles a key while the `/agent` registry selector is open.
    pub fn picker_key(&mut self, code: KeyCode) -> Vec<TranscriptEntry> {
        let Some(picker) = self.picker.as_mut() else {
            return Vec::new();
        };
        let home = std::env::var_os("HOME").map(PathBuf::from).unwrap_or_default();
        let act = picker.handle_key(code, &home);
        if !matches!(act, PickerAction::Stay) {
            self.picker = None;
        }
        self.finish_picker_action(act)
    }

    /// Handles a key while the unverified-install confirmation prompt is open.
    pub fn install_prompt_key(&mut self, code: KeyCode) -> Vec<TranscriptEntry> {
        let Some(prompt) = self.install_prompt.as_ref() else {
            return Vec::new();
        };
        let home = std::env::var_os("HOME").map(PathBuf::from).unwrap_or_default();
        let act = prompt.handle_key(code, &home);
        if !matches!(act, PickerAction::Stay) {
            self.install_prompt = None;
        }
        self.finish_picker_action(act)
    }

    fn finish_picker_action(&mut self, act: PickerAction) -> Vec<TranscriptEntry> {
        match act {
            PickerAction::Stay | PickerAction::Close => Vec::new(),
            PickerAction::Notice(msg) => vec![TranscriptEntry::Notice(msg)],
            PickerAction::Prompt(prompt) => {
                self.install_prompt = Some(*prompt);
                Vec::new()
            }
            PickerAction::Start { harness, notice } => {
                let mut out: Vec<TranscriptEntry> =
                    notice.into_iter().map(TranscriptEntry::Notice).collect();
                out.extend(self.launch_broker(&harness, &[]));
                out
            }
        }
    }

    fn launch_broker(&mut self, harness: &str, command: &[String]) -> Vec<TranscriptEntry> {
        let Some(store) = self.store.clone() else {
            return vec![TranscriptEntry::Notice("The Backmux store cannot be found, so no agent can start.".into())];
        };
        let home = std::env::var_os("HOME").map(PathBuf::from).unwrap_or_default();
        let cname = client_name(UiSettings::load(&home).chat_name.as_deref());
        let id = match start_broker(harness, command, &self.cwd) {
            Ok(id) => id,
            Err(msg) => return vec![TranscriptEntry::Notice(msg)],
        };
        let target = SessionTarget {
            broker_id: id,
            harness: harness.to_string(),
            machine: None,
            cwd: self.cwd_text(),
            want_control: true,
            client_name: cname,
        };
        self.connect_target(&store, target, true)
    }

    fn attach_broker(&mut self, target_name: &str) -> Vec<TranscriptEntry> {
        let Some(store) = self.store.clone() else {
            return vec![TranscriptEntry::Notice("The Backmux store cannot be found, so no agent can start.".into())];
        };
        let home = std::env::var_os("HOME").map(PathBuf::from).unwrap_or_default();
        let cname = client_name(UiSettings::load(&home).chat_name.as_deref());
        let rec = match inspect_broker(target_name, &self.cwd) {
            Ok(r) => r,
            Err(msg) => return vec![TranscriptEntry::Notice(msg)],
        };
        let target = SessionTarget {
            broker_id: rec.id,
            harness: rec.harness,
            machine: rec.host,
            cwd: self.cwd_text(),
            want_control: false,
            client_name: cname,
        };
        self.connect_target(&store, target, false)
    }

    fn connect_target(&mut self, store: &Path, target: SessionTarget, started: bool) -> Vec<TranscriptEntry> {
        let sock = match broker_socket_path(store, &target.broker_id) {
            Ok(p) => p,
            Err(e) => return vec![TranscriptEntry::Notice(e.to_string())],
        };
        let text = if started {
            format!("Starting {} as agent {}.", target.harness, target.broker_id)
        } else {
            format!("Attaching to agent {}.", target.broker_id)
        };
        self.reasoning_open = false;
        self.attached = Some((Session::new(target), Connection::open(sock, CONNECT_WAIT)));
        vec![TranscriptEntry::Notice(text)]
    }

    fn cwd_text(&self) -> String {
        self.cwd.to_string_lossy().into_owned()
    }

    /// Handles pending startup and what arrived on the connection. Returns the
    /// entries to print, or `None` when nothing arrived.
    pub fn pump(&mut self) -> Option<Vec<TranscriptEntry>> {
        if let Some((_, rx)) = &self.pending_start {
            match rx.try_recv() {
                Ok(Ok((target, started))) => {
                    self.pending_start = None;
                    let entries = if let Some(store) = self.store.clone() {
                        self.connect_target(&store, target, started)
                    } else {
                        Vec::new()
                    };
                    return Some(entries);
                }
                Ok(Err(msg)) => {
                    self.pending_start = None;
                    return Some(vec![TranscriptEntry::Notice(msg)]);
                }
                Err(TryRecvError::Disconnected) => {
                    self.pending_start = None;
                    return Some(vec![TranscriptEntry::Notice("Agent startup ended.".into())]);
                }
                Err(TryRecvError::Empty) => {}
            }
        }
        let (session, conn) = self.attached.as_mut()?;
        let events = conn.poll();
        if events.is_empty() {
            return None;
        }
        let mut effects = Vec::new();
        let mut ended = false;
        for ev in events {
            match ev {
                ConnEvent::Connected => effects.extend(session.start()),
                ConnEvent::Line(line) => effects.extend(session.handle_line(&line)),
                ConnEvent::Closed(why) => {
                    effects.extend(session.closed(&why));
                    ended = true;
                    break;
                }
            }
        }
        let out = self.apply(effects);
        if ended {
            self.attached = None;
            self.reasoning_open = false;
        }
        Some(out)
    }

    fn apply(&mut self, effects: Vec<Effect>) -> Vec<TranscriptEntry> {
        let mut out = Vec::new();
        for effect in effects {
            match effect {
                Effect::Send(msg) => {
                    if let Some((_, conn)) = &self.attached {
                        conn.send(msg.to_string());
                    }
                }
                Effect::Print(entries) => out.extend(entries),
            }
        }
        out
    }

    fn with_session(&mut self, act: impl FnOnce(&mut Session) -> Vec<Effect>) -> Vec<TranscriptEntry> {
        let effects = match self.attached.as_mut() {
            Some((session, _)) => act(session),
            None => return vec![TranscriptEntry::Notice("No agent is attached. Run /agent to start one.".into())],
        };
        self.apply(effects)
    }

    pub fn prompt(&mut self, text: &str) -> Vec<TranscriptEntry> {
        self.with_session(|s| s.prompt(text))
    }

    pub fn take_control(&mut self) -> Vec<TranscriptEntry> {
        self.with_session(Session::take_control)
    }

    pub fn cycle_mode(&mut self) -> Vec<TranscriptEntry> {
        self.with_session(Session::cycle_mode)
    }

    /// Esc: cancels pending agent startup or interrupts this pane's running turn.
    pub fn cancel(&mut self) -> Option<Vec<TranscriptEntry>> {
        if self.pending_start.take().is_some() {
            return Some(vec![TranscriptEntry::Notice("Agent startup cancelled.".into())]);
        }
        if self.attached.as_ref().is_some_and(|(s, _)| s.state() == SessionState::Connecting) {
            self.attached = None;
            self.reasoning_open = false;
            return Some(vec![TranscriptEntry::Notice("Agent startup cancelled.".into())]);
        }
        let running = self.attached.as_ref().is_some_and(|(s, _)| s.is_running() && s.controlling());
        running.then(|| self.with_session(Session::cancel))
    }

    /// The files that the session changed, when an agent is attached.
    pub fn diffs(&self) -> Option<&SessionDiffs> {
        self.attached.as_ref().map(|(s, _)| s.turn().diffs())
    }

    /// True while a permission box waits for this pane's answer.
    pub fn permission_open(&self) -> bool {
        self.attached.as_ref().is_some_and(|(s, _)| s.turn().permission_box().is_some())
    }

    /// A key for the permission box.
    pub fn permission_key(&mut self, key: PermKey) -> Vec<TranscriptEntry> {
        self.with_session(|s| s.permission_key(key))
    }

    /// Ctrl-O: opens or closes the panel with the newest of the latest tool
    /// output and the latest reasoning.
    pub fn toggle_reasoning(&mut self) -> Vec<TranscriptEntry> {
        if self.reasoning_open {
            self.reasoning_open = false;
            return Vec::new();
        }
        if self.attached.as_ref().and_then(|(s, _)| fold(s)).is_none() {
            return vec![TranscriptEntry::Notice("No tool output or reasoning to show.".into())];
        }
        self.reasoning_open = true;
        Vec::new()
    }

    /// Esc: closes the Ctrl-O panel; false when it was not open.
    pub fn close_panel(&mut self) -> bool {
        std::mem::replace(&mut self.reasoning_open, false)
    }

    /// Copies the session's state into the status line and its commands into
    /// the menu.
    pub fn sync(&mut self, status: &mut StatusState, menu: &mut CommandMenu) {
        if self.pending_start.is_some() {
            status.session = SessionState::Connecting;
            return;
        }
        match self.attached.as_mut() {
            Some((session, _)) => {
                status.session = session.state();
                status.agent = Some(session.agent_status());
                if let Some(commands) = session.take_commands() {
                    menu.set_harness_commands(commands);
                }
            }
            None if status.agent.is_some() || status.session != SessionState::IdleNoAgent => {
                status.session = SessionState::IdleNoAgent;
                status.agent = None;
                menu.set_harness_commands(Vec::new());
            }
            None => {}
        }
    }

    /// The rows above the input: the Ctrl-O panel when open; else the plan,
    /// the running tool calls, the text still arriving, and the permission
    /// box. Each row fits `width`.
    pub fn panel_lines(&self, width: u16) -> Vec<Line<'static>> {
        let Some((session, _)) = &self.attached else {
            return Vec::new();
        };
        let dim = Style::default().fg(Color::DarkGray);
        let cols = usize::from(width.max(10));
        if let Some((heading, text)) = fold(session).filter(|_| self.reasoning_open) {
            let mut rows = vec![Line::from(Span::styled(
                format!("{heading} · Ctrl-O or Esc to close"),
                dim.add_modifier(Modifier::BOLD),
            ))];
            let body = wrap(&text, cols);
            let skip = body.len().saturating_sub(PANEL_ROWS - 1);
            rows.extend(body.into_iter().skip(skip).map(|r| Line::from(Span::styled(r, dim))));
            return rows;
        }
        let mut rows = turn_lines(session.turn(), cols);
        match session.live() {
            Some(Live::Agent(text)) => rows.extend(wrap(&text, cols).into_iter().map(Line::from)),
            Some(Live::Thought(folded)) => {
                let row: String = folded.chars().take(cols).collect();
                rows.push(Line::from(Span::styled(row, dim)));
            }
            None => {}
        }
        if let Some(b) = session.turn().permission_box() {
            rows.extend(b.lines(width));
        }
        rows
    }
}

/// What Ctrl-O opens: the newest of the latest tool output and the latest
/// reasoning, as a heading and the text.
fn fold(session: &Session) -> Option<(String, String)> {
    if let Some((title, text)) = session.turn().newest_output() {
        return Some((format!("Output of {title}"), text.clone()));
    }
    let thought = session.last_thought();
    (!thought.is_empty()).then(|| ("Reasoning".to_string(), thought.to_string()))
}
