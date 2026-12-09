//! The interface's attached agent: `/agent`, the connection, the session
//! state machine, and what they show (transcript entries, the status line,
//! the harness's commands in the menu, and the live area above the input:
//! the plan, running tool calls, the text still arriving, and the
//! permission box).

use std::path::{Path, PathBuf};
use std::time::Duration;

use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};

use super::agent_cmd::{first_installed_harness, inspect_broker, plan, running_brokers, start_broker, AgentPlan};
use super::agent_conn::{ConnEvent, Connection};
use super::commands::TranscriptEntry;
use super::diff_files::SessionDiffs;
use super::menu::CommandMenu;
use super::permission::PermKey;
use super::session::{Effect, Session, SessionTarget};
use super::session_stream::Live;
use super::setup::UiSettings;
use super::status::{SessionState, StatusState};
use super::tool_view::turn_lines;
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

/// The agent this pane is attached to, if any.
pub struct AgentPane {
    store: Option<PathBuf>,
    cwd: PathBuf,
    attached: Option<(Session, Connection)>,
    reasoning_open: bool,
}

impl AgentPane {
    pub fn new(store: Option<PathBuf>, cwd: &Path) -> Self {
        Self { store, cwd: cwd.to_path_buf(), attached: None, reasoning_open: false }
    }

    pub fn is_attached(&self) -> bool {
        self.attached.is_some()
    }

    /// `/agent ARGS`: starts a broker or finds one, then attaches to it.
    /// Returns the notices to print.
    pub fn command(&mut self, args: &[String]) -> Vec<TranscriptEntry> {
        let Some(store) = self.store.clone() else {
            return vec![TranscriptEntry::Notice("The Backmux store cannot be found, so no agent can start.".into())];
        };
        let home = std::env::var_os("HOME").map(PathBuf::from).unwrap_or_default();
        let running = if args.is_empty() { running_brokers(&store) } else { Vec::new() };
        let installed = if args.is_empty() && running.is_empty() { first_installed_harness(&home) } else { None };
        let client_name = client_name(UiSettings::load(&home).chat_name.as_deref());
        let result = match plan(args, &running, installed) {
            Err(msg) => Err(msg),
            Ok(AgentPlan::Start { harness, command }) => start_broker(&harness, &command, &self.cwd).map(|id| {
                let (machine, cwd) = (None, self.cwd_text());
                (SessionTarget { broker_id: id, harness, machine, cwd, want_control: true, client_name }, true)
            }),
            Ok(AgentPlan::Attach { target }) => inspect_broker(&target, &self.cwd).map(|rec| {
                let target = SessionTarget {
                    broker_id: rec.id,
                    harness: rec.harness,
                    machine: rec.host,
                    cwd: self.cwd_text(),
                    want_control: false,
                    client_name,
                };
                (target, false)
            }),
        };
        let (target, started) = match result {
            Ok(t) => t,
            Err(msg) => return vec![TranscriptEntry::Notice(msg)],
        };
        let sock = match broker_socket_path(&store, &target.broker_id) {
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

    /// Handles what arrived on the connection. Returns the entries to
    /// print, or `None` when nothing arrived.
    pub fn pump(&mut self) -> Option<Vec<TranscriptEntry>> {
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

    /// Esc: interrupts this pane's running turn. `None` when no turn of this
    /// pane runs, so Esc keeps its other meanings.
    pub fn cancel(&mut self) -> Option<Vec<TranscriptEntry>> {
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

/// Wraps `text` at spaces into rows of at most `width` characters; a word
/// longer than a row is cut.
fn wrap(text: &str, width: usize) -> Vec<String> {
    let mut rows = Vec::new();
    for para in text.split('\n') {
        let mut row = String::new();
        for word in para.split(' ') {
            let mut word = word.to_string();
            loop {
                let len = row.chars().count();
                let wlen = word.chars().count();
                let need = if len == 0 { wlen } else { len + 1 + wlen };
                if need <= width {
                    if len > 0 {
                        row.push(' ');
                    }
                    row.push_str(&word);
                    break;
                }
                if len > 0 {
                    rows.push(std::mem::take(&mut row));
                    continue;
                }
                let head: String = word.chars().take(width).collect();
                word = word.chars().skip(width).collect();
                rows.push(head);
                if word.is_empty() {
                    break;
                }
            }
        }
        rows.push(row);
    }
    rows
}

#[cfg(test)]
mod tests {
    use super::wrap;

    #[test]
    fn wraps_at_spaces_and_cuts_long_words() {
        assert_eq!(wrap("one two three", 7), ["one two", "three"]);
        assert_eq!(wrap("abcdefghij", 4), ["abcd", "efgh", "ij"]);
        assert_eq!(wrap("a\nb", 10), ["a", "b"]);
    }
}
