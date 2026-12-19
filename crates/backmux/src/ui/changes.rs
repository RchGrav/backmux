//! Read file changes from existing broker logs without attaching or restarting a session.

use std::path::Path;
use std::sync::mpsc::{self, Receiver, TryRecvError};

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::text::Line;

use super::agent_pane::AgentPane;
use super::diff_files::SessionDiffs;
use super::diff_panel::DiffPanel;
use super::format_ui::sanitize_agent_text;
use super::session_mgr::list_folder_sessions;
use crate::api::agent_history::{selections, Selection};

struct Row {
    title: String,
    selection: Selection,
}

enum Loaded {
    Sessions(Vec<Row>, usize),
    Files(SessionDiffs),
    Error(String),
}

#[derive(Default)]
pub(super) struct Changes {
    listing: bool,
    sessions: Vec<Row>,
    selected: usize,
    pending: Option<Receiver<Loaded>>,
    note: String,
    pub(super) snapshot: Option<SessionDiffs>,
}

fn list_changes(store: &Path, cwd: &Path) -> Loaded {
    let mut rows = Vec::new();
    let mut skipped = 0;
    for session in list_folder_sessions(store, cwd) {
        let Ok(history) = selections(store, &session.broker_id) else {
            skipped += 1;
            continue;
        };
        for (i, selection) in history.into_iter().enumerate() {
            let state = match i {
                0 if session.running => "running",
                0 => "ended",
                _ => "earlier",
            };
            let title = if i == 0 {
                session.display_title().to_owned()
            } else {
                selection
                    .reference
                    .as_ref()
                    .map(|r| sanitize_agent_text(&r.session_id))
                    .unwrap_or_default()
            };
            let harness = sanitize_agent_text(crate::acp::harnesses::harness_label(&session.harness));
            rows.push(Row {
                title: format!(
                    "{harness} · {state} · {} · Log {} · {title}",
                    session.broker_id, selection.segment
                ),
                selection,
            });
        }
    }
    Loaded::Sessions(rows, skipped)
}

impl Changes {
    pub(super) fn listing(&self) -> bool {
        self.listing
    }

    pub(super) fn panel(&self, width: u16, height: u16) -> super::selection::Selection {
        let mut lines = vec![super::format_ui::styled_key_hints(
            match width {
                49.. => "Changes · Up/Down Select · Enter Open · Esc Close",
                32.. => "Changes · Enter Open · Esc Close",
                22.. => "Enter Open · Esc Close",
                _ => "Changes · Esc",
            },
            " · ",
        )];
        if !self.note.is_empty() {
            lines.push(Line::from(self.note.clone()));
        }
        let rows = usize::from(height.saturating_sub(8)).max(1);
        let top = self.selected.saturating_sub(rows - 1);
        let start = lines.len();
        for (index, s) in self.sessions.iter().enumerate().skip(top).take(rows) {
            let marker = if self.selected == index { "▸" } else { " " };
            lines.push(Line::from(format!("{marker} {}", s.title)));
        }
        let end = lines.len();
        super::selection::Selection::single_rows(lines, start..end, self.selected - top, 0)
    }
}

impl AgentPane {
    pub(super) fn list_changes(&mut self) {
        self.changes.listing = true;
        self.changes.snapshot = None;
        self.load_changes(None);
    }

    fn load_changes(&mut self, selected: Option<Selection>) {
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
            let loaded = match selected {
                None => list_changes(&store, &cwd),
                Some(session) => match session.changes(&store) {
                    Ok(files) => Loaded::Files(files),
                    Err(_) => Loaded::Error(
                        "Cannot read the selected log. Press Esc and reopen /changes.".into(),
                    ),
                },
            };
            let _ = tx.send(loaded);
            if let Some(w) = wake {
                w.wake();
            }
        });
    }

    pub(super) fn pump_changes(&mut self, panel: &mut DiffPanel) -> bool {
        let Some(rx) = &self.changes.pending else {
            return false;
        };
        let result = match rx.try_recv() {
            Err(TryRecvError::Empty) => return false,
            Err(_) => Loaded::Error("Could not read session records. Press Esc to return.".into()),
            Ok(loaded) => loaded,
        };
        let changes = &mut self.changes;
        changes.pending = None;
        changes.note.clear();
        match result {
            Loaded::Sessions(sessions, skipped) => {
                changes.sessions = sessions;
                changes.selected = changes
                    .selected
                    .min(changes.sessions.len().saturating_sub(1));
                if skipped > 0 {
                    changes.note = format!("Unreadable session histories · {skipped}");
                } else if changes.sessions.is_empty() {
                    changes.note =
                        "No recorded sessions in this folder. Press Esc, then use /agent.".into();
                }
            }
            Loaded::Files(files) => {
                if panel.open(&files) {
                    changes.snapshot = Some(files);
                    changes.listing = false;
                } else {
                    changes.note = "No file changes reported. Select another session.".into();
                }
            }
            Loaded::Error(message) => changes.note = message,
        }
        true
    }

    pub(super) fn changes_key(&mut self, key: KeyEvent) -> bool {
        if !self.changes.listing {
            return false;
        }
        let changes = &mut self.changes;
        match key.code {
            KeyCode::Esc | KeyCode::Backspace => *changes = Changes::default(),
            KeyCode::Char('c' | 'g') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                *changes = Changes::default()
            }
            _ if changes.pending.is_some() => {}
            KeyCode::Up => changes.selected = changes.selected.saturating_sub(1),
            KeyCode::Down => {
                changes.selected =
                    (changes.selected + 1).min(changes.sessions.len().saturating_sub(1))
            }
            KeyCode::Enter => {
                if let Some(session) = changes.sessions.get(changes.selected) {
                    let selected = session.selection.clone();
                    self.load_changes(Some(selected));
                }
            }
            _ => {}
        }
        true
    }
}
