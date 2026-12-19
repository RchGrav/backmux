//! Floating ACP changes inbox controller: context-aware bar toggle, navigation
//! across `Agents -> Files -> File (Diff | Before | After)`, substring + Dice
//! 0.45 similarity filtering, and external editor launch actions.

use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};

use crate::ui::diff::LineKind;

use super::model::{
    is_similar_excluded, resolve_editor_command, scan_store_changes, similar_profile, AgentChanges,
    LogCacheEntry, TrackedFile,
};
use crate::events::DirWatcher;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum CellRole {
    Normal = 0,
    Dim = 1,
    Accent = 2,
    Selected = 3,
    TabActive = 4,
    TabIdle = 5,
    Added = 6,
    Removed = 7,
    Hunk = 8,
    Unread = 9,
    FooterKey = 10,
    SelAdded = 11,
    SelRemoved = 12,
    StatAdd = 13,
    StatDel = 14,
    SelStatAdd = 15,
    SelStatDel = 16,
}

#[derive(Debug, Clone)]
pub struct InboxSpan {
    pub role: CellRole,
    pub text: String,
}

#[derive(Debug, Clone)]
pub struct RenderedInbox {
    pub title: String,
    pub rows: Vec<Vec<InboxSpan>>,
}

#[derive(Debug, Clone, Copy, Default)]
pub struct BarSummary {
    pub open: bool,
    pub total_agents: usize,
    pub total_files: usize,
    pub unread_agents: usize,
}

#[derive(Debug, Clone)]
pub struct EditLaunch {
    pub cwd: PathBuf,
    pub pane_name: String,
    pub argv: Vec<String>,
}

#[derive(Debug, Clone)]
pub enum InboxAction {
    None,
    Redraw,
    Close,
    Notice(String),
    OpenEditor(EditLaunch),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileMode {
    Diff,
    Before,
    After,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum InboxView {
    Agents,
    Files { broker_id: String },
    File {
        broker_id: String,
        path: String,
        mode: FileMode,
    },
}

#[derive(Debug, Clone)]
pub(super) struct VisibleRow {
    pub role: CellRole,
    pub line_no: usize,
    pub raw_text: String,
    pub display: String,
    pub is_hunk: bool,
}

pub struct ChangesInbox {
    store: PathBuf,
    watcher: DirWatcher,
    cache: HashMap<String, LogCacheEntry>,
    pub(super) agents: Vec<AgentChanges>,
    pub(super) seen_rev: HashMap<String, u64>,
    open: bool,
    pub(super) view: InboxView,
    pub(super) selected: usize,
    pub(super) scroll: usize,
    pub(super) path_page: usize,
    pub(super) filter_editing: bool,
    pub(super) filter_query: String,
    pub(super) exclusions: Vec<Vec<u32>>,
}

impl ChangesInbox {
    pub fn new(store: PathBuf) -> Self {
        let mut me = Self {
            store,
            watcher: DirWatcher::new(),
            cache: HashMap::new(),
            agents: Vec::new(),
            seen_rev: HashMap::new(),
            open: false,
            view: InboxView::Agents,
            selected: 0,
            scroll: 0,
            path_page: 0,
            filter_editing: false,
            filter_query: String::new(),
            exclusions: Vec::new(),
        };
        me.refresh();
        // Baseline existing changes on attach as seen so old history doesn't flash unread;
        // any new edit during this compositor session lights the unread indicator.
        for ag in &me.agents {
            me.seen_rev.insert(ag.broker_id.clone(), ag.revision);
        }
        me
    }

    pub fn watch_fd(&self) -> i32 {
        self.watcher.fd()
    }

    pub fn is_open(&self) -> bool {
        self.open
    }

    pub fn close(&mut self) {
        self.open = false;
        self.filter_editing = false;
    }

    pub fn on_watch_ready(&mut self) -> bool {
        if !self.watcher.drain() {
            return false;
        }
        let prev: Vec<(String, u64)> = self
            .agents
            .iter()
            .map(|a| (a.broker_id.clone(), a.revision))
            .collect();
        self.refresh();
        let next: Vec<(String, u64)> = self
            .agents
            .iter()
            .map(|a| (a.broker_id.clone(), a.revision))
            .collect();
        if self.open {
            self.mark_current_agent_seen();
        }
        self.open || prev != next
    }

    pub fn refresh(&mut self) {
        let mut dirs = BTreeSet::new();
        dirs.insert(self.store.clone());
        let runs = self.store.join("runs");
        if runs.is_dir() {
            dirs.insert(runs);
        }
        let logs = self.store.join("logs");
        if logs.is_dir() {
            dirs.insert(logs);
        }
        // Arm store watches before scanning so no write between scan and poll is missed.
        let _ = self.watcher.sync_dirs(&dirs);
        self.agents = scan_store_changes(&self.store, &mut self.cache, &mut dirs);
        if !self.watcher.sync_dirs(&dirs).is_empty() {
            // Re-scan once after arming newly discovered workspace directories.
            self.agents = scan_store_changes(&self.store, &mut self.cache, &mut dirs);
        }
    }

    pub fn bar_summary(&self) -> BarSummary {
        let total_agents = self.agents.len();
        let total_files = self.agents.iter().map(|a| a.files.len()).sum();
        let unread_agents = self
            .agents
            .iter()
            .filter(|a| self.seen_rev.get(&a.broker_id).copied() != Some(a.revision))
            .count();
        BarSummary {
            open: self.open,
            total_agents,
            total_files,
            unread_agents,
        }
    }

    pub fn toggle(&mut self, active_broker: Option<&str>) {
        if self.open {
            self.close();
            return;
        }
        self.refresh();
        self.open = true;
        self.path_page = 0;
        self.filter_editing = false;
        self.selected = 0;
        self.scroll = 0;
        if let Some(bid) = active_broker.filter(|s| !s.is_empty()) {
            if self.agents.iter().any(|a| a.broker_id == bid) {
                self.view = InboxView::Files {
                    broker_id: bid.to_string(),
                };
                self.mark_current_agent_seen();
                return;
            }
        }
        self.view = InboxView::Agents;
    }

    pub(super) fn mark_current_agent_seen(&mut self) {
        let bid = match &self.view {
            InboxView::Agents => return,
            InboxView::Files { broker_id } | InboxView::File { broker_id, .. } => broker_id.clone(),
        };
        if let Some(ag) = self.agents.iter().find(|a| a.broker_id == bid) {
            self.seen_rev.insert(bid, ag.revision);
        }
    }

    pub(super) fn current_agent(&self) -> Option<&AgentChanges> {
        match &self.view {
            InboxView::Agents => self.agents.get(self.selected),
            InboxView::Files { broker_id } | InboxView::File { broker_id, .. } => {
                self.agents.iter().find(|a| &a.broker_id == broker_id)
            }
        }
    }

    pub(super) fn current_file(&self) -> Option<(&AgentChanges, &TrackedFile)> {
        let ag = self.current_agent()?;
        match &self.view {
            InboxView::Agents => None,
            InboxView::Files { .. } => ag.files.get(self.selected).map(|f| (ag, f)),
            InboxView::File { path, .. } => ag
                .files
                .iter()
                .find(|f| &f.display_path == path)
                .map(|f| (ag, f)),
        }
    }

    pub(super) fn visible_file_rows(&self, file: &TrackedFile, mode: FileMode) -> Vec<VisibleRow> {
        let q = self.filter_query.trim().to_ascii_lowercase();
        let mut rows = Vec::new();
        match mode {
            FileMode::Diff => {
                for hunk in &file.diff.hunks {
                    let hdr = hunk.header();
                    if q.is_empty() || hdr.to_ascii_lowercase().contains(&q) {
                        rows.push(VisibleRow {
                            role: CellRole::Hunk,
                            line_no: hunk.new_start.max(1),
                            raw_text: String::new(),
                            display: format!("  {hdr}"),
                            is_hunk: true,
                        });
                    }
                    for dl in &hunk.lines {
                        if !q.is_empty() && !dl.text.to_ascii_lowercase().contains(&q) {
                            continue;
                        }
                        if is_similar_excluded(&self.exclusions, &dl.text) {
                            continue;
                        }
                        let (role, sign, lno) = match dl.kind {
                            LineKind::Added => (CellRole::Added, '+', dl.new.unwrap_or(1)),
                            LineKind::Removed => (CellRole::Removed, '-', dl.old.unwrap_or(1)),
                            LineKind::Context => (CellRole::Normal, ' ', dl.new.or(dl.old).unwrap_or(1)),
                        };
                        let n_old = dl.old.map_or_else(|| "    ".into(), |n| format!("{n:>4}"));
                        let n_new = dl.new.map_or_else(|| "    ".into(), |n| format!("{n:>4}"));
                        rows.push(VisibleRow {
                            role,
                            line_no: lno.max(1),
                            raw_text: dl.text.clone(),
                            display: format!(" {n_old} {n_new} {sign} {}", dl.text),
                            is_hunk: false,
                        });
                    }
                }
            }
            FileMode::Before | FileMode::After => {
                let src = if mode == FileMode::Before {
                    file.old.as_deref().unwrap_or("")
                } else {
                    &file.live_after
                };
                for (idx, line) in src.lines().enumerate() {
                    if !q.is_empty() && !line.to_ascii_lowercase().contains(&q) {
                        continue;
                    }
                    if is_similar_excluded(&self.exclusions, line) {
                        continue;
                    }
                    let lno = idx + 1;
                    rows.push(VisibleRow {
                        role: CellRole::Normal,
                        line_no: lno,
                        raw_text: line.to_string(),
                        display: format!(" {lno:>5} │ {line}"),
                        is_hunk: false,
                    });
                }
            }
        }
        rows
    }

    pub(super) fn launch_editor_for_current(&mut self, home: Option<&Path>) -> InboxAction {
        let Some((ag, file)) = self.current_file() else {
            return InboxAction::None;
        };
        let line = match &self.view {
            InboxView::File { mode, .. } => {
                let rows = self.visible_file_rows(file, *mode);
                rows.get(self.selected)
                    .map_or_else(|| file.first_changed_line(), |r| r.line_no)
            }
            _ => file.first_changed_line(),
        };
        let abs = file.abs_path.clone();
        let cwd = ag.cwd.clone();
        let base_name = abs
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("edit");
        let sanitized: String = base_name
            .chars()
            .map(|c| if c.is_ascii_alphanumeric() || c == '_' || c == '-' { c } else { '_' })
            .take(20)
            .collect();
        let pane_name = if sanitized.is_empty() {
            "edit".to_string()
        } else {
            format!("edit_{sanitized}")
        };
        match resolve_editor_command(home, line, &abs) {
            Ok(argv) => {
                self.close();
                InboxAction::OpenEditor(EditLaunch {
                    cwd,
                    pane_name,
                    argv,
                })
            }
            Err(msg) => InboxAction::Notice(msg),
        }
    }

    pub(super) fn toggle_similar_on_selected(&mut self) {
        let InboxView::File { mode, .. } = self.view else {
            return;
        };
        let Some((_, file)) = self.current_file() else {
            return;
        };
        let rows = self.visible_file_rows(file, mode);
        let Some(row) = rows.get(self.selected) else {
            return;
        };
        if row.raw_text.trim().is_empty() {
            return;
        }
        let prof = similar_profile(&row.raw_text);
        if !prof.is_empty() && !self.exclusions.contains(&prof) {
            self.exclusions.push(prof);
        }
    }
}
