//! Floating Agents toolbar panel: combines named agent profile management
//! and multi-angle activated-account discovery (`Agents` tab) with the
//! file-changes inbox (`Changes` tab).

mod form;
mod global;
mod input;
mod live;
mod matrix;
mod render;
mod render_form;

use std::os::unix::io::{AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, TryRecvError};

use crate::agent_registry::harness_label;
use crate::bmux::gateway::harness;
use crate::bmux::profiles::{self, AgentProfile};
use crate::changes_inbox::{BarSummary, ChangesInbox, EditLaunch, InboxAction};
use crate::util::sys::resolve_home_dir;
use crate::vault::Vault;

use self::form::AgentForm;
use self::live::LiveBrokerRow;
use self::matrix::{AgentsView, MatrixRow};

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

type CatalogFetchResult = Result<(Vec<crate::bmux::Model>, Option<String>), String>;

struct CatalogFetch {
    provider_id: String,
    rx: Receiver<CatalogFetchResult>,
    wake_rx: OwnedFd,
}

pub struct AgentsPanel {
    store: PathBuf,
    changes: ChangesInbox,
    open: bool,
    tab: PanelTab,
    view: AgentsView,
    profiles: Vec<AgentProfile>,
    live: Vec<LiveBrokerRow>,
    matrix_rows: Vec<MatrixRow>,
    global: Option<String>,
    selected: usize,
    mode: AgentsMode,
    notice: Option<String>,
    last_render_cols: Option<usize>,
    catalog_fetch: Option<CatalogFetch>,
}

impl AgentsPanel {
    pub fn new(store: PathBuf) -> Self {
        let mut me = Self {
            changes: ChangesInbox::new(store.clone()),
            store,
            open: false,
            tab: PanelTab::Agents,
            view: AgentsView::Profiles,
            profiles: Vec::new(),
            live: Vec::new(),
            matrix_rows: Vec::new(),
            global: None,
            selected: 0,
            mode: AgentsMode::List,
            notice: None,
            last_render_cols: None,
            catalog_fetch: None,
        };
        me.refresh_agents();
        me
    }

    pub fn watch_fd(&self) -> RawFd {
        if let Some(job) = &self.catalog_fetch {
            return job.wake_rx.as_raw_fd();
        }
        self.changes.watch_fd()
    }

    pub fn on_watch_ready(&mut self) -> bool {
        let cat = self.poll_catalog_fetch();
        let changed = self.changes.on_watch_ready();
        if changed && self.open && self.tab == PanelTab::Agents {
            self.refresh_agents();
            return true;
        }
        cat || changed
    }

    pub(super) fn start_catalog_fetch(&mut self, force: bool) {
        let AgentsMode::Form(form) = &mut self.mode else {
            return;
        };
        let Some(ep) = form.current_provider().cloned() else {
            return;
        };
        let mut fds = [-1; 2];
        if unsafe { libc::pipe(fds.as_mut_ptr()) } != 0 {
            form.catalog_error = Some("cannot create wake pipe".into());
            return;
        }
        let (wake_rx, wake_tx) = unsafe {
            for fd in fds {
                let flags = libc::fcntl(fd, libc::F_GETFL);
                if flags >= 0 {
                    let _ = libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK);
                }
                let _ = libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC);
            }
            (OwnedFd::from_raw_fd(fds[0]), OwnedFd::from_raw_fd(fds[1]))
        };
        form.catalog_loading = true;
        form.catalog_error = None;
        let store = self.store.clone();
        let pid = ep.id.clone();
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let res = ep.catalog(&store, force);
            let _ = tx.send(res);
            let byte = [1u8; 1];
            let _ = unsafe { libc::write(wake_tx.as_raw_fd(), byte.as_ptr().cast(), 1) };
        });
        self.catalog_fetch = Some(CatalogFetch {
            provider_id: pid,
            rx,
            wake_rx,
        });
    }

    pub(super) fn poll_catalog_fetch(&mut self) -> bool {
        let Some(job) = &self.catalog_fetch else {
            return false;
        };
        let mut drain = [0u8; 32];
        unsafe {
            while libc::read(job.wake_rx.as_raw_fd(), drain.as_mut_ptr().cast(), drain.len()) > 0 {}
        }
        match job.rx.try_recv() {
            Ok(res) => {
                let job = self.catalog_fetch.take().unwrap();
                if let AgentsMode::Form(form) = &mut self.mode {
                    if form
                        .current_provider()
                        .is_some_and(|ep| ep.id == job.provider_id)
                    {
                        form.catalog_loading = false;
                        match res {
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
                true
            }
            Err(TryRecvError::Disconnected) => {
                self.catalog_fetch = None;
                if let AgentsMode::Form(form) = &mut self.mode {
                    form.catalog_loading = false;
                }
                true
            }
            Err(TryRecvError::Empty) => false,
        }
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
        self.catalog_fetch = None;
        self.changes.close();
    }

    fn refresh_agents(&mut self) {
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
            return;
        }
        let home = resolve_home_dir().unwrap_or_else(|_| PathBuf::from("."));
        let vault = Vault::open(self.store.join("vault")).ok();
        let cwd = std::env::current_dir().ok();
        self.matrix_rows = matrix::build_matrix_for_panel(
            &self.store,
            cwd.as_deref(),
            &home,
            vault.as_ref(),
            self.view,
        );
    }

    fn list_len(&self) -> usize {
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
        self.catalog_fetch = None;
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reopening_model_picker_preserves_the_selected_model_on_enter() {
        let dir = tempfile::tempdir().unwrap();
        let mut panel = AgentsPanel::new(dir.path().to_owned());
        panel.toggle(None, true);
        panel.handle_key(b"n", 24, None);
        let AgentsMode::Form(f) = &mut panel.mode else { panic!() };
        f.provider_idx = Some(0);
        f.field = 3;
        f.models = ["first", "saved", "last"].into_iter().map(|id| {
            serde_json::from_value(serde_json::json!({
                "provider": "venice", "provider_id": "venice", "id": id, "name": id
            })).unwrap()
        }).collect();
        f.model = "saved".into();
        panel.handle_key(b"\r", 24, None);
        panel.handle_key(b"\r", 24, None);
        let AgentsMode::Form(f) = &panel.mode else { panic!() };
        assert_eq!(f.model, "saved");
        panel.handle_key(b"\r", 24, None);
        panel.handle_key(b"\x1b[B", 24, None);
        panel.handle_key(b"\r", 24, None);
        let AgentsMode::Form(f) = &panel.mode else { panic!() };
        assert_eq!(f.model, "last");
    }

    #[test]
    fn agents_panel_creates_saves_and_launches_profile() {
        let dir = tempfile::tempdir().unwrap();
        let mut panel = AgentsPanel::new(dir.path().to_path_buf());
        panel.toggle(None, true);
        assert!(panel.bar_summary().open);
        assert_eq!(panel.tab, PanelTab::Agents);

        panel.handle_key(b"n", 24, None);
        panel.handle_key(b"s", 24, None);
        assert_eq!(panel.profiles.len(), 1);

        let act = panel.handle_key(b"\r", 24, None);
        match act {
            InboxAction::OpenEditor(launch) => {
                assert!(!launch.argv.iter().any(|a| a == "interface"), "{:?}", launch.argv);
                assert!(launch.argv.first().is_some_and(|a| a == "/bin/sh"), "{:?}", launch.argv);
                assert!(!launch.pane_name.is_empty());
            }
            other => panic!("expected OpenEditor launch, got {other:?}"),
        }
    }

    #[test]
    fn tab_switches_between_agents_and_changes() {
        let dir = tempfile::tempdir().unwrap();
        let mut panel = AgentsPanel::new(dir.path().to_path_buf());
        panel.toggle(None, true);
        assert_eq!(panel.tab, PanelTab::Agents);
        panel.handle_key(b"\t", 24, None);
        assert_eq!(panel.tab, PanelTab::Changes);
        panel.handle_key(b"\t", 24, None);
        assert_eq!(panel.tab, PanelTab::Agents);
    }

    #[test]
    fn editing_profile_with_missing_provider_refuses_silent_direct_downgrade() {
        let dir = tempfile::tempdir().unwrap();
        let saved = AgentProfile {
            name: "custom-coder".into(),
            harness: "opencode".into(),
            connection: profiles::ConnectionMode::Proxy(crate::bmux::gateway::Route {
                provider: "deleted-provider".into(),
                model: "m1".into(),
                ..Default::default()
            }),
            cwd: Some("/tmp".into()),
            policy: None,
            keep: false,
        };
        profiles::upsert_profile(dir.path(), saved).unwrap();
        let mut panel = AgentsPanel::new(dir.path().to_path_buf());
        panel.toggle(None, true);
        panel.handle_key(b"e", 24, None);
        // Pressing 's' must refuse silent downgrade to Direct while missing_provider is unresolved.
        panel.handle_key(b"s", 24, None);
        assert!(matches!(panel.mode, AgentsMode::Form(_)));
        let stored = profiles::find_profile(dir.path(), "custom-coder").unwrap();
        assert!(matches!(stored.connection, profiles::ConnectionMode::Proxy(_)));
    }

    #[test]
    fn in_panel_api_key_entry_masks_input_saves_vault_and_wraps_mechanism() {
        let dir = tempfile::tempdir().unwrap();
        let mut panel = AgentsPanel::new(dir.path().to_path_buf());
        panel.toggle(None, true);
        panel.handle_key(b"n", 24, None);
        // Move to Connection field (index 2) and switch to Venice proxy.
        panel.handle_key(b"\x1b[B", 24, None);
        panel.handle_key(b"\x1b[B", 24, None);
        panel.handle_key(b"\x1b[C", 24, None);

        // Mechanism line wraps within 80 columns.
        let before = panel.render(22, 80);
        for row in &before.rows {
            let text: String = row.iter().map(|s| s.text.as_str()).collect();
            if text.contains("Mechanism:") {
                assert!(text.chars().count() <= 80, "mechanism overflowed: {text}");
            }
        }

        // Narrow 60-col, 48-col, and 44-col (48x28 floating body) rendering must stay unclipped.
        for cols in [60usize, 48, 44] {
            let narrow = panel.render(22, cols);
            let last = narrow
                .rows
                .last()
                .unwrap()
                .iter()
                .map(|s| s.text.as_str())
                .collect::<String>();
            assert!(
                last.contains("Save only") && last.contains("Cancel") && last.chars().count() <= cols,
                "narrow footer overflow at {cols}: {last}"
            );
            for row in &narrow.rows {
                let text: String = row.iter().map(|s| s.text.as_str()).collect();
                if text.contains("Connection:") || text.contains("Action:") {
                    assert!(text.chars().count() <= cols, "row overflow at {cols}: {text}");
                }
            }
        }

        // Press 'k' to open masked API key entry and paste a 40-byte synthetic key.
        let synthetic = "sk-demo-secret-value-0123456789-98765abc";
        assert_eq!(synthetic.len(), 40);
        panel.handle_key(b"k", 24, None);
        panel.handle_key(format!("\x1b[200~{synthetic}\x1b[201~").as_bytes(), 24, None);
        let during = panel.render(22, 80);
        let joined: String = during
            .rows
            .iter()
            .map(|r| r.iter().map(|s| s.text.as_str()).collect::<String>())
            .collect::<Vec<_>>()
            .join("\n");
        assert!(!joined.contains(synthetic), "key leaked in render: {joined}");
        assert!(!joined.contains("5abc"), "key tail leaked in render: {joined}");
        assert!(joined.contains(&"*".repeat(40)), "expected 40 masked stars: {joined}");

        // Save key into vault, verify persistence, and confirm 44-col form + harness picker stay unclipped.
        panel.handle_key(b"\r", 24, None);
        let vault = crate::vault::Vault::open(dir.path().join("vault")).unwrap();
        assert_eq!(vault.get("venice"), Some(synthetic));

        let saved_narrow = panel.render(22, 44);
        for row in &saved_narrow.rows {
            let text: String = row.iter().map(|s| s.text.as_str()).collect();
            assert!(!text.contains("5abc"), "saved form leaked key tail: {text}");
            assert!(text.chars().count() <= 44, "saved form overflow at 44 cols: {text}");
        }

        // Open harness picker (field 1) and verify 44-col summary hint fits cleanly.
        panel.handle_key(b"\x1b[A", 24, None);
        panel.handle_key(b"\r", 24, None);
        let picker_narrow = panel.render(22, 44);
        for row in &picker_narrow.rows {
            let text: String = row.iter().map(|s| s.text.as_str()).collect();
            assert!(text.chars().count() <= 44, "harness picker overflow at 44 cols: {text}");
        }
    }
}
