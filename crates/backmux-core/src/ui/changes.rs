//! Read file changes from existing broker logs without attaching or restarting a session.

use std::path::Path;
use std::sync::mpsc::{self, Receiver, TryRecvError};

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::text::Line;

use super::agent_pane::AgentPane;
use super::diff_files::SessionDiffs;
use super::diff_panel::DiffPanel;
use super::format_ui::sanitize_agent_text;
use super::session_mgr::{list_folder_sessions, FolderSession};
use crate::acp::event_log::{latest_segment, segment_path, EventDir, EventLog};

enum Loaded {
    Sessions(Vec<FolderSession>),
    Files(SessionDiffs),
    Error(String),
}

#[derive(Default)]
pub(super) struct Changes {
    listing: bool,
    sessions: Vec<FolderSession>,
    selected: usize,
    pending: Option<Receiver<Loaded>>,
    note: String,
    pub(super) snapshot: Option<SessionDiffs>,
}

fn load_files(store: &Path, id: &str) -> Loaded {
    let base = store.join("logs").join(format!("{id}.acp"));
    let Ok(Some(segment)) = latest_segment(&base) else {
        return Loaded::Error("No session log available. Select another agent.".into());
    };
    let mut files = SessionDiffs::default();
    let result = EventLog::stream_from(segment_path(&base, segment), 0, |event| {
        if event.dir == EventDir::A2c && event.msg["method"] == "session/update" {
            let update = &event.msg["params"]["update"];
            if matches!(update["sessionUpdate"].as_str(), Some("tool_call" | "tool_call_update")) {
                files.note(update);
            }
        }
        true
    });
    if result.is_err() {
        Loaded::Error("Could not read this session log. Select another agent.".into())
    } else {
        Loaded::Files(files)
    }
}

impl Changes {
    pub(super) fn listing(&self) -> bool {
        self.listing
    }

    pub(super) fn lines(&self, height: u16) -> Vec<Line<'static>> {
        let mut lines = vec![super::format_ui::styled_key_hints(
            "Changes · Up/Down Select · Enter Open · Esc Close",
            " · ",
        )];
        if !self.note.is_empty() {
            lines.push(Line::from(self.note.clone()));
        }
        let rows = usize::from(height.saturating_sub(8)).max(1);
        let top = self.selected.saturating_sub(rows - 1);
        for (index, s) in self.sessions.iter().enumerate().skip(top).take(rows) {
            let marker = if self.selected == index { "▸" } else { " " };
            let state = if s.running { "running" } else { "ended" };
            lines.push(Line::from(format!(
                "{marker} {} · {state} · {} · {}",
                sanitize_agent_text(&s.harness), s.broker_id, s.display_title()
            )));
        }
        lines
    }
}

impl AgentPane {
    pub(super) fn list_changes(&mut self) {
        self.changes.listing = true;
        self.changes.snapshot = None;
        self.load_changes(None);
    }

    fn load_changes(&mut self, id: Option<String>) {
        let Some(store) = self.store.clone() else {
            self.changes.note = "Session store unavailable. Press Esc to return.".into();
            return;
        };
        let cwd = self.cwd.clone();
        let wake = self.wake.clone();
        let (tx, rx) = mpsc::channel();
        self.changes.pending = Some(rx);
        self.changes.note = "Reading session records…".into();
        std::thread::spawn(move || {
            let loaded = match id {
                None => Loaded::Sessions(list_folder_sessions(&store, &cwd)),
                Some(id) => load_files(&store, &id),
            };
            let _ = tx.send(loaded);
            if let Some(w) = wake { w.wake(); }
        });
    }

    pub(super) fn pump_changes(&mut self, panel: &mut DiffPanel) -> bool {
        let Some(rx) = &self.changes.pending else { return false };
        let result = match rx.try_recv() {
            Err(TryRecvError::Empty) => return false,
            Err(_) => Loaded::Error("Could not read session records. Press Esc to return.".into()),
            Ok(loaded) => loaded,
        };
        let changes = &mut self.changes;
        changes.pending = None;
        changes.note.clear();
        match result {
            Loaded::Sessions(sessions) => {
                changes.sessions = sessions;
                changes.selected = changes.selected.min(changes.sessions.len().saturating_sub(1));
                if changes.sessions.is_empty() {
                    changes.note = "No sessions in this folder. Press Esc, then use /agent.".into();
                }
            }
            Loaded::Files(files) => {
                if panel.open(&files) {
                    changes.snapshot = Some(files);
                    changes.listing = false;
                } else {
                    changes.note = "No file changes reported. Select another agent.".into();
                }
            }
            Loaded::Error(message) => changes.note = message,
        }
        true
    }

    pub(super) fn changes_key(&mut self, key: KeyEvent, panel: &mut DiffPanel) -> bool {
        if !self.changes.listing { return false; }
        let changes = &mut self.changes;
        match key.code {
            KeyCode::Esc | KeyCode::Backspace => *changes = Changes::default(),
            KeyCode::Char('c' | 'g') if key.modifiers.contains(KeyModifiers::CONTROL) =>
                *changes = Changes::default(),
            _ if changes.pending.is_some() => {}
            KeyCode::Up => changes.selected = changes.selected.saturating_sub(1),
            KeyCode::Down => changes.selected = (changes.selected + 1).min(changes.sessions.len().saturating_sub(1)),
            KeyCode::Enter => {
                if let Some(session) = changes.sessions.get(changes.selected) {
                    let id = session.broker_id.clone();
                    if let Some((s, _)) = self.attached.as_ref().filter(|(s, _)| s.broker_id() == id) {
                        if panel.open(s.turn().diffs()) {
                            changes.listing = false;
                        } else {
                            changes.note = "No file changes reported. Select another agent.".into();
                        }
                    } else {
                        self.load_changes(Some(id));
                    }
                }
            }
            _ => {}
        }
        true
    }
}
