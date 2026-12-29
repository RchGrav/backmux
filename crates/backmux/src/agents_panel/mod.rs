//! Floating Agents toolbar panel: combines named agent profile management
//! and multi-angle activated-account discovery (`Agents` tab) with the
//! file-changes inbox (`Changes` tab).

mod form;
mod global;
mod input;
mod leaderboard;
mod live;
pub(crate) mod matrix;
mod render;
mod render_form;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_races;
mod worker;

use std::os::unix::fs::MetadataExt;
use std::os::unix::io::RawFd;
use std::path::{Path, PathBuf};

use crate::agent_registry::harness_label;
use crate::bmux::gateway::harness;
use crate::bmux::profiles::{self, AgentProfile};
use crate::changes_inbox::{BarSummary, ChangesInbox, EditLaunch, InboxAction};
use crate::settings::settings_path;
use crate::util::sys::resolve_home_dir;

use self::form::AgentForm;
use self::live::LiveBrokerRow;
use self::matrix::{AgentsView, MatrixRow};
use self::worker::{AgentsJob, AgentsResult, AgentsWorker, WatchMux};

type PathStamp = Option<(u64, u64, i64, i64, u64)>;

#[derive(Debug, Clone, PartialEq, Eq)]
struct ConfigStamp {
    agents_json: PathStamp,
    providers_dir: PathStamp,
    vault: PathStamp,
    settings: PathStamp,
}

impl ConfigStamp {
    fn stat(path: &Path) -> PathStamp {
        let m = std::fs::symlink_metadata(path).ok()?;
        Some((m.dev(), m.ino(), m.mtime(), m.mtime_nsec(), m.len()))
    }

    fn capture(store: &Path) -> Self {
        let settings = resolve_home_dir()
            .ok()
            .and_then(|h| Self::stat(&settings_path(&h)));
        Self {
            agents_json: Self::stat(&store.join("inference/agents.json")),
            providers_dir: Self::stat(&store.join("inference/providers")),
            vault: Self::stat(&store.join("vault")),
            settings,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PanelTab {
    Agents,
    Changes,
}

enum AgentsMode {
    List,
    Form(Box<AgentForm>),
    Rename { old: String, draft: String },
}

pub struct AgentsPanel {
    watch_mux: WatchMux,
    store: PathBuf,
    changes: ChangesInbox,
    open: bool,
    tab: PanelTab,
    view: AgentsView,
    profiles: Vec<AgentProfile>,
    live: Vec<LiveBrokerRow>,
    matrix_rows: Vec<MatrixRow>,
    pub(super) leaderboard_rows: Vec<crate::personas::PersonaAccount>,
    pub(super) matrix_loading: bool,
    global: Option<String>,
    selected: usize,
    mode: AgentsMode,
    notice: Option<String>,
    last_render_cols: Option<usize>,
    worker: AgentsWorker,
    last_config_stamp: ConfigStamp,
    #[cfg(test)]
    refresh_agents_count: usize,
}

impl AgentsPanel {
    pub fn new(store: PathBuf) -> Self {
        let changes = ChangesInbox::new(store.clone());
        let worker = AgentsWorker::new(store.clone());
        let watch_mux = WatchMux::new(changes.watch_fd(), worker.wake_fd());
        let last_config_stamp = ConfigStamp::capture(&store);
        let mut me = Self {
            changes,
            store,
            open: false,
            tab: PanelTab::Agents,
            view: AgentsView::Profiles,
            profiles: Vec::new(),
            live: Vec::new(),
            matrix_rows: Vec::new(),
            leaderboard_rows: Vec::new(),
            matrix_loading: false,
            global: None,
            selected: 0,
            mode: AgentsMode::List,
            notice: None,
            last_render_cols: None,
            worker,
            watch_mux,
            last_config_stamp,
            #[cfg(test)]
            refresh_agents_count: 0,
        };
        me.refresh_agents();
        me
    }

    pub fn watch_fd(&self) -> RawFd {
        self.watch_mux.fd()
    }

    pub fn on_watch_ready(&mut self) -> bool {
        let worker_hit = self.poll_worker();
        let (fs_fired, changes_dirty) = self.changes.poll_watch();
        self.watch_mux.drain();
        let mut agents_dirty = false;
        if fs_fired {
            let next_stamp = ConfigStamp::capture(&self.store);
            if next_stamp != self.last_config_stamp {
                self.last_config_stamp = next_stamp;
                if self.open && self.tab == PanelTab::Agents {
                    self.refresh_agents();
                    agents_dirty = true;
                }
            }
        }
        worker_hit || changes_dirty || agents_dirty
    }

    pub(super) fn start_catalog_fetch(&mut self, force: bool) {
        let AgentsMode::Form(form) = &mut self.mode else {
            return;
        };
        let Some(ep) = form.current_provider().cloned() else {
            return;
        };
        form.catalog_loading = true;
        form.catalog_error = None;
        self.worker.submit(AgentsJob::CatalogFetch {
            endpoint: ep,
            force,
        });
        self.watch_mux.drain();
    }

    pub(super) fn start_form_meta_load(&mut self) {
        self.worker.submit(AgentsJob::LoadFormMeta);
        self.watch_mux.drain();
    }

    pub(super) fn start_custom_recipe(&mut self) {
        self.notice = Some("Running custom recipe…".into());
        self.worker.submit(AgentsJob::CustomRecipe {
            cwd: std::env::current_dir().ok(),
        });
        self.watch_mux.drain();
    }

    pub(super) fn poll_worker(&mut self) -> bool {
        let results = self.worker.take_results();
        self.watch_mux.drain();
        if results.is_empty() {
            return false;
        }
        for res in results {
            match res {
                AgentsResult::CatalogFetch {
                    provider_id,
                    outcome,
                } => {
                    if let AgentsMode::Form(form) = &mut self.mode {
                        if form
                            .current_provider()
                            .is_some_and(|ep| ep.id == provider_id)
                        {
                            form.catalog_loading = false;
                            match outcome {
                                Ok((rows, warn)) => {
                                    form.models = rows;
                                    form.catalog_error = warn;
                                    if form.model.is_empty() && !form.models.is_empty() {
                                        form.model = form.models[0].id.clone();
                                    }
                                    if let form::FormFocus::PickModel {
                                        query,
                                        selected,
                                        custom,
                                    } = &mut form.focus
                                    {
                                        if !form.models.is_empty() && query.is_empty() {
                                            *custom = false;
                                            *selected = form
                                                .models
                                                .iter()
                                                .position(|m| m.id == form.model)
                                                .unwrap_or(0);
                                        }
                                    }
                                }
                                Err(err) => form.catalog_error = Some(err),
                            }
                        }
                    }
                }
                AgentsResult::Matrix { view, rows } => {
                    self.matrix_loading = false;
                    if self.view == view {
                        self.matrix_rows = rows;
                        let len = self.list_len();
                        if len == 0 {
                            self.selected = 0;
                        } else if self.selected >= len {
                            self.selected = len - 1;
                        }
                    }
                }
                AgentsResult::Leaderboard { rows } => {
                    self.matrix_loading = false;
                    if self.view == AgentsView::Leaderboard {
                        self.leaderboard_rows = rows;
                        let len = self.list_len();
                        if len == 0 {
                            self.selected = 0;
                        } else if self.selected >= len {
                            self.selected = len - 1;
                        }
                    }
                }
                AgentsResult::CustomRecipe { notice } => {
                    self.notice = Some(notice);
                }
                AgentsResult::FormMeta {
                    harnesses,
                    providers,
                    keys,
                } => {
                    if let AgentsMode::Form(form) = &mut self.mode {
                        form.apply_loaded_meta(&self.store, harnesses, providers, keys);
                    }
                }
            }
        }
        true
    }

    pub fn bar_summary(&self) -> BarSummary {
        let mut s = self.changes.bar_summary();
        s.open = self.open;
        s.total_agents = self.list_len();
        s
    }

    pub fn toggle(&mut self, active_broker: Option<&str>, open_agents: bool) {
        let target_tab = if open_agents {
            PanelTab::Agents
        } else {
            PanelTab::Changes
        };
        if self.open && self.tab == target_tab {
            self.hide();
            return;
        }
        self.open = true;
        self.tab = target_tab;
        self.mode = AgentsMode::List;
        self.notice = None;
        self.refresh_agents();
        if target_tab == PanelTab::Changes {
            if !self.changes.is_open() {
                self.changes.toggle(active_broker);
            }
        } else if self.changes.is_open() {
            self.changes.close();
        }
    }

    pub fn hide(&mut self) {
        self.open = false;
        self.mode = AgentsMode::List;
        self.notice = None;
        self.matrix_loading = false;
        self.worker.cancel_all();
        self.watch_mux.drain();
        self.changes.close();
    }

    fn refresh_agents(&mut self) {
        #[cfg(test)]
        {
            self.refresh_agents_count += 1;
        }
        self.profiles = profiles::load_profiles(&self.store);
        self.global = global::configured();
        self.live.clear();
        self.refresh_matrix();
        let len = self.list_len();
        if len == 0 {
            self.selected = 0;
        } else if self.selected >= len {
            self.selected = len - 1;
        }
    }

    pub(super) fn refresh_matrix(&mut self) {
        if self.view == AgentsView::Profiles {
            self.matrix_rows.clear();
            self.matrix_loading = false;
            return;
        }
        self.matrix_loading = true;
        if self.view == AgentsView::Leaderboard {
            self.worker.submit(AgentsJob::RefreshLeaderboard);
        } else {
            self.worker.submit(AgentsJob::RefreshMatrix {
                view: self.view,
                cwd: std::env::current_dir().ok(),
            });
        }
        self.watch_mux.drain();
    }

    fn list_len(&self) -> usize {
        if self.view == AgentsView::Leaderboard {
            return self.leaderboard_rows.len();
        }
        if self.view != AgentsView::Profiles {
            return self.matrix_rows.len();
        }
        self.profiles.len() + self.live.len() + usize::from(self.registry_default().is_some())
    }

    fn selected_mechanism(&self) -> String {
        if let Some(p) = self.profiles.get(self.selected) {
            match &p.connection {
                profiles::ConnectionMode::Direct => {
                    format!("Agent settings: runs {} with its own sign-in or API key (no proxy).", harness_label(&p.harness))
                }
                profiles::ConnectionMode::Proxy(_) => {
                    let short_via = harness::proxy_summary(&p.harness)
                        .split("routes via ")
                        .nth(1)
                        .map(|s| format!("via {s}"))
                        .unwrap_or_else(|| harness::proxy_summary(&p.harness).to_string());
                    format!("{} · {short_via}", p.connection.summary())
                }
            }
        } else if let Some(live) = self.live.get(self.selected.saturating_sub(self.profiles.len())) {
            format!("Running · {} · e Edit and save a profile", live.profile.connection.summary())
        } else if self.registry_default().is_some() {
            "This harness starts in new interfaces. Press e to save a profile or g to clear the global agent.".into()
        } else {
            "Define reusable agents with their own settings or Backmux Proxy (Venice / OpenRouter).".into()
        }
    }

    fn switch_tab(&mut self, to: PanelTab) {
        self.tab = to;
        self.mode = AgentsMode::List;
        self.notice = None;
        self.matrix_loading = false;
        self.worker.cancel_all();
        self.watch_mux.drain();
        if to == PanelTab::Changes {
            if !self.changes.is_open() {
                self.changes.toggle(None);
            }
        } else {
            self.changes.close();
            self.refresh_agents();
        }
    }

    fn launch_selected(&mut self) -> InboxAction {
        if self.view == AgentsView::Leaderboard {
            self.notice = Some(self.selected_leaderboard_summary());
            return InboxAction::Redraw;
        }
        if self.view != AgentsView::Profiles {
            let Some(row) = self.matrix_rows.get(self.selected).cloned() else {
                self.notice = Some("No activated accounts or Vault keys match this view.".into());
                return InboxAction::Redraw;
            };
            let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
            let pane_name = profiles::resolve_deterministic_launch_name(&self.store, &row.harness_id);
            let argv = matrix::build_native_shell_argv(&self.store, &cwd, &row.harness_id, &pane_name, Some(&row.model));
            self.hide();
            return InboxAction::OpenEditor(EditLaunch { cwd, pane_name, argv });
        }
        if let Some(p) = self.profiles.get(self.selected).cloned() {
            let cwd = p
                .cwd
                .as_deref()
                .map(PathBuf::from)
                .unwrap_or_else(|| std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")));
            let pane_name = profiles::resolve_deterministic_launch_name(&self.store, &p.name);
            let model = p.connection.to_route().map(|r| r.model);
            let argv = matrix::build_native_shell_argv(
                &self.store,
                &cwd,
                &p.harness,
                &pane_name,
                model.as_deref(),
            );
            self.hide();
            return InboxAction::OpenEditor(EditLaunch { cwd, pane_name, argv });
        }
        if let Some(live) = self.live.get(self.selected.saturating_sub(self.profiles.len())).cloned() {
            let cwd = live.profile.cwd.map(PathBuf::from).unwrap_or_else(|| PathBuf::from("."));
            let argv = matrix::build_native_shell_argv(
                &self.store,
                &cwd,
                &live.profile.harness,
                &live.profile.name,
                None,
            );
            self.hide();
            return InboxAction::OpenEditor(EditLaunch {
                cwd,
                pane_name: live.profile.name,
                argv,
            });
        }
        if self.registry_default().is_some() {
            return self.edit_selected(false);
        }
        self.notice = Some("Press n to define a new agent first.".into());
        InboxAction::Redraw
    }

    fn commit_form(&mut self, launch: bool) -> InboxAction {
        let AgentsMode::Form(form) = &mut self.mode else {
            return InboxAction::None;
        };
        let profile = match form.to_profile() {
            Ok(p) => p,
            Err(e) => {
                form.note = Some(e);
                return InboxAction::Redraw;
            }
        };
        let editing_original = form.editing_original.clone();
        let change = form.global_change(&profile.name);
        if change.is_some() && self.global != global::configured() {
            form.note = Some("The global agent changed. Reopen Agents before saving.".into());
            return InboxAction::Redraw;
        }
        match profiles::save_profile_edit(&self.store, editing_original.as_deref(), profile.clone()) {
            Ok(list) => {
                if let Some(next) = change {
                    if let Err(error) = self.set_global(next.as_deref()) {
                        self.profile_write_failed(error, list);
                        return InboxAction::Redraw;
                    }
                } else {
                    self.notice = Some(format!("Saved profile '{}'.", profile.name));
                }
                self.profiles = list;
                self.changes.refresh();
                let _ = self.changes.poll_watch();
                self.watch_mux.drain();
                self.last_config_stamp = ConfigStamp::capture(&self.store);
                self.selected = self
                    .profiles
                    .iter()
                    .position(|p| p.name.eq_ignore_ascii_case(&profile.name))
                    .unwrap_or(0);
                self.mode = AgentsMode::List;
                if launch {
                    return self.launch_selected();
                }
                InboxAction::Redraw
            }
            Err(e) => {
                form.note = Some(e);
                InboxAction::Redraw
            }
        }
    }
}
