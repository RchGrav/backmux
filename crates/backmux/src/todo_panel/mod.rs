//! Native floating Backmux Todo window state, zero-polling watchers, and rendering.
mod actions;
mod data;
mod input;
#[cfg(test)]
mod multiproject_tests;
mod pointer;
mod projects;
mod proposals;
mod render;
mod render_detail;
mod render_usage;
mod ro_db;
#[cfg(test)]
mod tests;
mod worker;
mod worker_exec;

use crate::api::{self, CallerScope};
use crate::events::DirWatcher;
use crate::project::Project;
use serde_json::Value;
use std::collections::HashMap;
use std::os::fd::RawFd;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};
use worker::TodoWorker;

/// Visual style roles matching `src/console/mux_changes.c` and `mux_todo.c`.
pub const ROLE_NORMAL: u8 = 0;
pub const ROLE_DIM: u8 = 1;
pub const ROLE_ACCENT: u8 = 2;
pub const ROLE_SELECTED: u8 = 3;
pub const ROLE_TAB_ON: u8 = 4;
pub const ROLE_TAB_OFF: u8 = 5;
pub const ROLE_ADDED: u8 = 6;
pub const ROLE_REMOVED: u8 = 7;
pub const ROLE_HUNK: u8 = 8;
pub const ROLE_WARN: u8 = 9;
pub const ROLE_KEY: u8 = 10;
pub const ROLE_OK: u8 = 13;
pub const ROLE_ERR: u8 = 14;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ViewTab {
    Today,
    Review,
    Live,
    Issues,
    History,
    Ops,
}

impl ViewTab {
    pub const ALL: [Self; 6] = [
        Self::Today,
        Self::Review,
        Self::Live,
        Self::Issues,
        Self::History,
        Self::Ops,
    ];
    pub fn next(self) -> Self {
        let i = Self::ALL.iter().position(|t| *t == self).unwrap_or(0);
        Self::ALL[(i + 1) % Self::ALL.len()]
    }
    pub fn prev(self) -> Self {
        let i = Self::ALL.iter().position(|t| *t == self).unwrap_or(0);
        Self::ALL[(i + Self::ALL.len() - 1) % Self::ALL.len()]
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum FocusPane {
    List,
    Detail,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DetailSubTab {
    Overview,
    Changes,
    Activity,
    Replay,
    Usage,
}

impl DetailSubTab {
    pub fn next(self) -> Self {
        match self {
            Self::Overview => Self::Changes,
            Self::Changes => Self::Activity,
            Self::Activity => Self::Replay,
            Self::Replay => Self::Usage,
            Self::Usage => Self::Overview,
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum EditorMode {
    None,
    Feedback {
        issue_id: i64,
        action: String,
        revision: i64,
        is_fix: bool,
    },
    NewIssue {
        field: usize,
    }, // 0=title, 1=note, 2=blockedBy, 3=priority, 4=dest
    Search,
    ReplaySearch {
        target: String,
    },
    ProjectSwitcher {
        selected: usize,
        adding: bool,
        input: String,
    },
}

#[derive(Clone, Debug, Default)]
pub struct TodoBarSummary {
    pub attention_count: usize,
    pub proposal_count: usize,
    pub active_count: usize,
    pub supervisor_active: bool,
    pub open: bool,
}

#[derive(Clone, Debug)]
pub struct TodoSpan {
    pub text: String,
    pub role: u8,
    pub row: u16,
    pub hit: Option<HitTarget>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum HitTarget {
    Tab(ViewTab),
    DetailTab(DetailSubTab),
    Issue(i64),
    Action(&'static str),
    ProjectSwitcher,
    SelectProject(usize),
    ReplayAt {
        event_seq: Option<i64>,
        run: Option<i64>,
        time_ms: Option<i64>,
    },
    Back,
}

#[derive(Clone, Debug)]
pub struct TodoFrame {
    pub title: String,
    pub title_right: String,
    pub spans: Vec<TodoSpan>,
    pub cursor_row: i16,
    pub cursor_col: i16,
    pub cursor_visible: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TodoGeomOp {
    ExpandToggle,
    CompactToggle,
    Nudge { dx: i32, dy: i32, dw: i32, dh: i32 },
}

#[derive(Clone, Debug)]
pub enum TodoAction {
    None,
    Redraw,
    Close,
    Notice(String),
    Geom(TodoGeomOp),
    OpenWeb,
}

pub struct TodoPanel {
    pub(super) store_dir: PathBuf,
    pub(super) project_root: PathBuf,
    pub(super) project_name: String,
    pub(super) project_scope: String,
    pub(super) integration_branch: String,
    pub(super) host: Option<api::Host>,
    pub(super) db_watch: Option<DirWatcher>,
    pub(in crate::todo_panel) worker: TodoWorker,
    pub(super) open: bool,
    pub(super) compact: bool,
    pub(super) expanded: bool,
    pub(super) tab: ViewTab,
    pub(super) detail_tab: DetailSubTab,
    pub(super) focus: FocusPane,
    pub(super) narrow_detail: bool,
    pub(super) show_help: bool,
    pub(super) list_sel: usize,
    pub(super) list_scroll: usize,
    pub(super) detail_scroll: usize,
    pub(super) selected_id: Option<i64>,
    pub(super) baseline_ms: i64,
    pub(super) filter_query: String,
    pub(super) status: Value,
    pub(super) issues: Vec<Value>,
    pub(super) registered_projects: Vec<crate::api::projects::RegisteredProject>,
    pub(super) leaderboard: Vec<Value>,
    pub(super) show_cache: HashMap<i64, Value>,
    pub(super) runs_cache: HashMap<i64, Vec<Value>>,
    pub(super) drafts: HashMap<String, String>,
    pub(super) partial_rework: HashMap<i64, bool>,
    pub(super) editor: EditorMode,
    pub(super) new_title: String,
    pub(super) new_note: String,
    pub(super) new_blocked_by: String,
    pub(super) new_priority: usize, // 0=normal,1=high,2=critical,3=low
    pub(super) new_dest_backlog: bool,
    pub(super) new_dups: Vec<Value>,
    pub(super) replay_query: String,
    pub(super) replay_handle: Option<String>,
    pub(super) replay_text: String,
    pub(super) preview_text: Option<String>,
    pub(super) message: Option<(String, bool)>, // (text, is_error)
    pub(super) pasting: bool,
    pub(super) pending_updates: usize,
    pub(in crate::todo_panel) proposals: proposals::ProposalNotifier,
    pub(super) last_hits: Vec<TodoSpan>,
    pub(super) last_cols: usize,
    pub(super) last_rows: usize,
}

impl TodoPanel {
    pub fn new(store_dir: PathBuf, initial_cwd: Option<PathBuf>) -> Self {
        let project_root = initial_cwd
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or_else(|| std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")));
        let integration_branch = Project::integration_branch(&project_root)
            .ok()
            .flatten()
            .unwrap_or_else(|| "dev".into());
        let project_name = Project::resolve(&project_root)
            .map(|p| p.display_name())
            .unwrap_or_else(|| {
                project_root
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or("project")
                    .to_string()
            });

        let project_scope = Project::resolve(&project_root)
            .map(|p| p.scope)
            .unwrap_or_else(|| project_root.display().to_string());

        let worker = TodoWorker::new(
            store_dir.clone(),
            project_root.clone(),
            project_scope.clone(),
        );
        let mut panel = Self {
            store_dir,
            project_root,
            project_name,
            project_scope,
            integration_branch,
            host: None,
            db_watch: None,
            worker,
            open: false,
            compact: false,
            expanded: false,
            tab: ViewTab::Today,
            detail_tab: DetailSubTab::Overview,
            focus: FocusPane::List,
            narrow_detail: false,
            show_help: false,
            list_sel: 0,
            list_scroll: 0,
            detail_scroll: 0,
            selected_id: None,
            baseline_ms: now_ms().saturating_sub(24 * 3600 * 1000),
            filter_query: String::new(),
            status: Value::Null,
            issues: Vec::new(),
            registered_projects: Vec::new(),
            leaderboard: Vec::new(),
            show_cache: HashMap::new(),
            runs_cache: HashMap::new(),
            drafts: HashMap::new(),
            partial_rework: HashMap::new(),
            editor: EditorMode::None,
            new_title: String::new(),
            new_note: String::new(),
            new_blocked_by: String::new(),
            new_priority: 0,
            new_dest_backlog: false,
            new_dups: Vec::new(),
            replay_query: String::new(),
            replay_handle: None,
            replay_text: String::new(),
            preview_text: None,
            message: None,
            pasting: false,
            pending_updates: 0,
            proposals: proposals::ProposalNotifier::new(),
            last_hits: Vec::new(),
            last_cols: 80,
            last_rows: 22,
        };
        let has_db = std::fs::read_dir(panel.store_dir.join("tasks"))
            .ok()
            .into_iter()
            .flatten()
            .flatten()
            .any(|e| e.path().extension().and_then(|s| s.to_str()) == Some("sqlite"));
        panel.arm_watchers();
        if has_db {
            panel.refresh();
        }
        panel
    }

    pub(super) fn ensure_host(&mut self) -> Result<&mut api::Host, String> {
        if self.host.is_none() {
            let backmux_bin = crate::executable::resolve_installed_self_exe()?
                .display()
                .to_string();
            let cfg = api::Config {
                session_id: "mux-todo".into(),
                store_dir: self.store_dir.clone(),
                vault_path: Some(self.store_dir.join("vault")),
                control: true,
                verbs: vec![
                    "acp".into(),
                    "manager".into(),
                    "run".into(),
                    "stop".into(),
                    "send".into(),
                ],
                backmux_bin,
                caller: CallerScope {
                    operator: true,
                    local_account: true,
                    cwd: Some(self.project_root.clone()),
                    ..Default::default()
                },
                ..Default::default()
            };
            self.host = Some(api::Host::open(cfg).map_err(|e| e.to_string())?);
        }
        Ok(self.host.as_mut().unwrap())
    }

    pub(super) fn arm_watchers(&mut self) {
        let tasks_dir = self.store_dir.join("tasks");
        ensure_private_dir(&tasks_dir);
        // Watch only store/tasks (and project_root for WORKFLOW.md edits); never
        // watch store/logs or store/runs so unrelated process output never wakes TodoPanel.
        let dirs: Vec<&Path> = if self.project_root.is_dir() {
            vec![tasks_dir.as_path(), self.project_root.as_path()]
        } else {
            vec![tasks_dir.as_path()]
        };
        self.db_watch = DirWatcher::database_dirs(&dirs).ok();
    }

    pub fn watch_fds(&self) -> Vec<RawFd> {
        let mut out = Vec::with_capacity(2);
        if let Some(w) = &self.db_watch {
            if w.fd() >= 0 {
                out.push(w.fd());
            }
        }
        let wfd = self.worker.wake_fd();
        if wfd >= 0 {
            out.push(wfd);
        }
        out
    }

    pub fn on_ready(&mut self, _now_ms: i64) -> bool {
        let mut redraw = false;
        for res in self.worker.take_results() {
            if self.apply_worker_result(res) {
                redraw = true;
            }
        }
        let mut db_changed = false;
        if let Some(w) = &mut self.db_watch {
            if w.drain() {
                db_changed = true;
            }
        }
        if db_changed {
            if !matches!(self.editor, EditorMode::None) {
                self.pending_updates += 1;
                redraw = true;
            } else {
                self.refresh();
            }
        }
        redraw
    }

    pub fn due_ms(&self) -> i64 {
        if self.open && self.bar_summary().active_count > 0 {
            1000
        } else {
            -1
        }
    }

    pub fn bar_summary(&self) -> TodoBarSummary {
        let attention_count = self.review_items().len();
        let proposal_count = self.proposals.count();
        let active_count = self.status["running"].as_array().map_or(0, Vec::len);
        let supervisor_active = self.status["supervisor"]["active"] == true;
        TodoBarSummary {
            attention_count,
            proposal_count,
            active_count,
            supervisor_active,
            open: self.open,
        }
    }

    pub fn take_notice(&mut self) -> Option<String> {
        self.proposals.take_notice()
    }

    pub fn open_review(&mut self, active_cwd: Option<&Path>, active_broker: Option<&str>) {
        self.tab = ViewTab::Review;
        self.list_sel = 0;
        self.list_scroll = 0;
        self.detail_scroll = 0;
        self.narrow_detail = false;
        self.focus = FocusPane::List;
        let first_prop = self
            .review_items()
            .into_iter()
            .find(|i| i["state"].as_str() == Some("proposed"))
            .and_then(|i| i["id"].as_i64());
        if let Some(id) = first_prop {
            self.selected_id = Some(id);
        }
        if !self.open {
            self.toggle(active_cwd, active_broker);
        } else {
            self.refresh();
        }
    }

    pub fn is_open(&self) -> bool {
        self.open
    }

    pub fn set_expanded(&mut self, expanded: bool) {
        self.expanded = expanded;
        if expanded {
            self.compact = false;
        }
    }

    pub fn set_compact(&mut self, compact: bool) {
        self.compact = compact;
        if compact {
            self.expanded = false;
        }
    }

    pub fn toggle(&mut self, active_cwd: Option<&Path>, _active_broker: Option<&str>) {
        if self.open {
            self.open = false;
            return;
        }
        if let Some(cwd) = active_cwd {
            if !cwd.as_os_str().is_empty()
                && cwd != self.project_root.as_path()
                && self.issues.is_empty()
            {
                self.project_root = cwd.to_path_buf();
                self.integration_branch = Project::integration_branch(&self.project_root)
                    .ok()
                    .flatten()
                    .unwrap_or_else(|| "dev".into());
                self.project_name = self
                    .project_root
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or("project")
                    .to_string();
                self.project_scope = Project::resolve(&self.project_root)
                    .map(|p| p.scope)
                    .unwrap_or_else(|| self.project_root.display().to_string());
                self.host = None;
                self.worker
                    .retarget(self.project_root.clone(), self.project_scope.clone());
            }
        }
        self.open = true;
        self.arm_watchers();
        self.refresh();
    }

    /// Hide the window without clearing selection, scroll, filters, or unsent drafts.
    pub fn hide(&mut self) {
        self.open = false;
    }

    pub fn is_compact(&self) -> bool {
        self.compact
    }

    pub fn is_expanded(&self) -> bool {
        self.expanded
    }
}

fn ensure_private_dir(path: &Path) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
        let _ = std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(path);
        let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700));
    }
    #[cfg(not(unix))]
    {
        let _ = std::fs::create_dir_all(path);
    }
}

pub(super) fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}
