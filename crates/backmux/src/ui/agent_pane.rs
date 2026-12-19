//! The interface's attached agent: connection pumping, session state machine,
//! prompt submission, and live display panels (plan, running tool calls, text
//! still arriving, Ctrl-O detailed transcript, and permission box).
//!
//! `/agent` command routing, registry picker/install handling, and first-run
//! save-on-success live in `agent_pane_setup.rs`.

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::thread;

use ratatui::text::Line;

use super::agent_conn::{ConnEvent, Connection};
use super::agent_pane_setup::PendingFirstRunSave;
use super::access_picker::AccessPicker;
use super::agent_picker::{AgentPicker, InstallPrompt};
use super::agent_tasks::{PendingTask, StartOutcome, TaskFinished};
use super::commands::TranscriptEntry;
use super::config_picker::ConfigPicker;
use super::diff_files::SessionDiffs;
use super::menu::CommandMenu;
use super::permission::{PermKey, PermissionBox};
use super::resume_picker::ResumePicker;
use super::session::{Effect, Session};
use super::session_errors::last_broker_rpc_error;
use super::status::{SessionState, StatusState};
use super::tool_view::working_status_line;
use super::transcript_view::TranscriptView;
use super::wakeup::WakeSender;
use crate::acp::install::InstallOutcome;

/// The name this pane gives the broker: "<chat name>'s interface", or
/// "interface" when the `chat-name` setting is unset.
pub(super) fn client_name(chat_name: Option<&str>) -> String {
    match chat_name.filter(|n| !n.is_empty()) {
        Some(name) => format!("{name}'s interface"),
        None => "interface".to_string(),
    }
}

/// The agent this pane is attached to, if any.
pub struct AgentPane {
    pub(super) local: super::local_actions::Client,
    pub(super) changes: super::changes::Changes,
    pub(crate) store: Option<PathBuf>,
    pub(crate) cwd: PathBuf,
    pub(crate) attached: Option<(Session, Connection)>,
    pub(crate) pending: Option<PendingTask>,
    pub(super) terminal_login: Option<super::connection::TerminalLogin>,
    pub(crate) picker: Option<AgentPicker>,
    pub(crate) install_prompt: Option<InstallPrompt>,
    pub(crate) config_picker: Option<ConfigPicker>,
    pub(crate) resume_picker: Option<ResumePicker>,
    pub(crate) target_picker: Option<super::target_picker::TargetPicker>,
    /// The access screen, open before the default agent starts.
    pub(crate) access: Option<(AccessPicker, super::agent_access::AccessThen)>,
    /// The policy (role) chosen on the access screen for the next start.
    pub(crate) launch_policy: Option<String>,
    /// Broker ID started or restarted by THIS interface (eligible for `/exit` cleanup).
    pub(crate) owned_broker: Option<String>,
    /// Explicit session name set via `-n`/`--name` or `/rename`.
    pub(crate) session_name: Option<String>,
    pub(crate) launch_name: Option<String>,
    pub(crate) launch_model: Option<String>,
    pub(crate) launch_permission_mode: Option<String>,
    pub(crate) add_dirs: Vec<String>,
    pub(super) source_prompt: Option<String>,
    pub(crate) initial_query: Option<String>,
    /// Interface-wide `--dangerously-skip-permissions` flag (never mutated by `/permissions`).
    pub(crate) skip_permissions: bool,
    pub(crate) deferred_prompts: VecDeque<String>,
    pub(crate) restored_input: Option<String>,
    pub(crate) pending_first_run_save: Option<PendingFirstRunSave>,
    pub(crate) pending_save_rx: Option<Receiver<TranscriptEntry>>,
    pub(crate) transcript_view: TranscriptView,
    pub(crate) wake: Option<WakeSender>,
}

impl AgentPane {
    pub fn new(store: Option<PathBuf>, cwd: &Path, skip_permissions: bool) -> Self {
        Self {
            local: Default::default(),
            changes: Default::default(),
            store,
            cwd: cwd.to_path_buf(),
            attached: None,
            pending: None,
            terminal_login: None,
            picker: None,
            install_prompt: None,
            config_picker: None,
            resume_picker: None,
            target_picker: None,
            access: None,
            launch_policy: None,
            owned_broker: None,
            session_name: None,
            launch_name: None,
            launch_model: None,
            launch_permission_mode: None,
            add_dirs: Vec::new(),
            source_prompt: None,
            initial_query: None,
            skip_permissions,
            deferred_prompts: VecDeque::new(),
            restored_input: None,
            pending_first_run_save: None,
            pending_save_rx: None,
            transcript_view: TranscriptView::default(),
            wake: None,
        }
    }

    pub fn with_wake(mut self, wake: WakeSender) -> Self {
        self.wake = Some(wake);
        self
    }

    pub fn set_width(&mut self, w: u16) {
        if let Some((s, _)) = &mut self.attached {
            s.set_width(w);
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

    /// Returns any prompt text restored to the input box (for example, when a
    /// queued prompt could not be sent because the pane joined as a watcher or
    /// startup failed).
    pub fn take_restored_input(&mut self) -> Option<String> {
        self.restored_input.take()
    }

    /// Handles pending background tasks and what arrived on the connection.
    pub fn pump(&mut self) -> Option<Vec<TranscriptEntry>> {
        // One wake can cover several ready channels. Drain independent
        // completions before polling the connection, even during a save.
        let mut changed = self.picker.as_mut().is_some_and(|p| p.browser.pump());
        changed |= self.resume_picker.as_mut().is_some_and(ResumePicker::pump);
        let mut out = Vec::new();
        if let Some(rx) = self.pending_save_rx.take() {
            match rx.try_recv() {
                Ok(entry) => {
                    changed = true;
                    out.extend([entry, TranscriptEntry::Plain(String::new())]);
                }
                Err(TryRecvError::Empty) => self.pending_save_rx = Some(rx),
                Err(TryRecvError::Disconnected) => {}
            }
        }
        if let Some(entries) = self.pump_task() {
            changed = true;
            out.extend(entries);
        }
        if let Some(entries) = self.pump_connection() {
            changed = true;
            out.extend(entries);
        }
        changed.then_some(out)
    }

    fn pump_task(&mut self) -> Option<Vec<TranscriptEntry>> {
        if let Some(task) = self.pending.take() {
            match task.poll() {
                TaskFinished::History(page) => return Some(self.history_ready(page)),
                TaskFinished::Pending(t) => self.pending = Some(t),
                TaskFinished::Disconnected(msg) => {
                    self.pending_first_run_save = None;
                    let mut out = vec![TranscriptEntry::Notice(msg.into())];
                    if let Some(note) = self.clear_deferred_prompts(
                        "Queued prompt could not be sent and was restored to the input.",
                    ) {
                        out.push(note);
                    }
                    if let Some(note) = self.restore_initial_query(
                        "Initial query could not be sent and was restored to the input.",
                    ) {
                        out.push(note);
                    }
                    return Some(out);
                }
                TaskFinished::Start(Ok(StartOutcome::Started {
                    target,
                    started,
                    registry_changed,
                    alias_note,
                })) => {
                    let mut entries = Vec::new();
                    if registry_changed {
                        entries.push(TranscriptEntry::Notice(
                            "registry changed; /agent to review".into(),
                        ));
                    }
                    if let Some(note) = alias_note {
                        entries.push(TranscriptEntry::Notice(note));
                    }
                    if let Some(note) = self.release_owned_broker() {
                        entries.push(TranscriptEntry::Notice(note));
                    }
                    self.session_name = if started {
                        self.launch_name.take()
                    } else {
                        self.store.as_deref().and_then(|store| super::session_mgr::load_session_name(store, &target.broker_id))
                    };
                    self.owned_broker = started.then(|| target.broker_id.clone());
                    if let Some(store) = self.store.clone() {
                        entries.extend(self.connect_target(&store, target));
                    }
                    return Some(entries);
                }
                TaskFinished::Start(Ok(StartOutcome::NeedsInstall(act))) => {
                    return Some(self.finish_picker_action(act));
                }
                TaskFinished::Start(Err(msg)) => {
                    self.pending_first_run_save = None;
                    let mut out = vec![TranscriptEntry::Notice(msg)];
                    if let Some(note) = self.clear_deferred_prompts(
                        "Queued prompt could not be sent and was restored to the input.",
                    ) {
                        out.push(note);
                    }
                    if let Some(note) = self.restore_initial_query(
                        "Initial query could not be sent and was restored to the input.",
                    ) {
                        out.push(note);
                    }
                    return Some(out);
                }
                TaskFinished::RegistryCommand { args, loaded } => {
                    return Some(self.complete_registry_command(&args, loaded));
                }
                TaskFinished::Install { agent_id, result } => {
                    if !matches!(result, Ok(InstallOutcome::Installed { .. })) {
                        self.source_prompt = None;
                    }
                    let out = match result {
                        Ok(InstallOutcome::Installed { install_dir, .. }) => {
                            let mut v = vec![TranscriptEntry::Notice(format!(
                                "Installed {} into {}.", crate::acp::harnesses::harness_label(&agent_id),
                                install_dir.display()
                            ))];
                            v.extend(self.launch_broker(&agent_id, &[], None));
                            v
                        }
                        Ok(InstallOutcome::NeedsConfirm(_)) => {
                            self.pending_first_run_save = None;
                            vec![TranscriptEntry::Notice(
                                "Installation requires confirmation.".into(),
                            )]
                        }
                        Err(e) => {
                            self.pending_first_run_save = None;
                            vec![TranscriptEntry::Notice(format!("Install failed: {e}"))]
                        }
                    };
                    return Some(out);
                }
            }
        }
        None
    }

    fn pump_connection(&mut self) -> Option<Vec<TranscriptEntry>> {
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
                    let rpc_err = (!session.is_joined() && !session.startup_error_shown())
                        .then(|| {
                            self.store
                                .as_deref()
                                .and_then(|s| last_broker_rpc_error(s, session.broker_id()))
                        })
                        .flatten();
                    match rpc_err {
                        Some((code, msg)) => effects.extend(session.closed_with_error(code, &msg)),
                        None => {
                            let detail = if session.saw_clean_exit() {
                                None
                            } else {
                                self.store.as_deref().and_then(|st| {
                                    super::agent_popups::read_broker_failure_detail(
                                        st,
                                        session.broker_id(),
                                    )
                                })
                            };
                            let msg = match detail {
                                Some(d) if !why.contains(&d) => format!("{why}: {d}"),
                                _ => why,
                            };
                            effects.extend(session.closed(&msg));
                        }
                    }
                    ended = true;
                    break;
                }
            }
        }
        let mut extra_notices = Vec::new();
        if !ended && session.is_joined() {
            if let Some(title) = session.take_reported_title() {
                if self.session_name.is_none() {
                    super::session_mgr::write_terminal_title(&title);
                    if let Some(store) = self.store.as_deref() {
                        if super::session_mgr::load_session_name(store, session.broker_id())
                            .is_none()
                        {
                            let _ = super::session_mgr::save_session_name(
                                store,
                                session.broker_id(),
                                &title,
                            );
                        }
                    }
                }
            }
            if let Some(save) = self.pending_first_run_save.take() {
                let (tx, rx) = mpsc::channel();
                let wake = self.wake.clone();
                thread::spawn(move || {
                    let entry = save.commit();
                    let _ = tx.send(entry);
                    if let Some(w) = wake {
                        w.wake();
                    }
                });
                self.pending_save_rx = Some(rx);
            }
        }
        if !ended && session.is_joined() && !self.deferred_prompts.is_empty() {
            if session.controlling() {
                let queued: Vec<String> = self.deferred_prompts.drain(..).collect();
                for text in queued {
                    effects.extend(session.prompt_deferred(&text));
                }
            } else {
                let restored = self.deferred_prompts.drain(..).collect::<Vec<_>>().join("\n");
                self.restored_input = Some(restored);
                extra_notices.push(TranscriptEntry::Notice(
                    "This pane is read-only, so your prompt was not sent and was restored to the input. Press Ctrl-T to take control, then Enter to send."
                        .into(),
                ));
                extra_notices.push(TranscriptEntry::Plain(String::new()));
            }
        }
        let sign_in = ((ended || session.is_joined()) && session.needs_signin
            && self.owned_broker.as_deref() == Some(session.broker_id()))
            .then(|| {
                session.needs_signin = false;
                (session.harness().to_owned(), session.is_joined())
            });
        let mut out = self.apply(effects);
        if !ended {
            let on_join = self.apply_on_join_actions();
            out.extend(self.apply(on_join));
        }
        out.extend(extra_notices);
        if ended {
            self.attached = None;
            self.sync_pane_broker_marker();
            self.pending_first_run_save = None;
            self.transcript_view.close();
            if let Some(note) = self.clear_deferred_prompts(
                "Connection closed before the queued prompt was sent; text restored to the input.",
            ) {
                out.push(note);
            }
            if let Some(note) = self.restore_initial_query(
                "Connection closed before the initial query was sent; text restored to the input.",
            ) {
                out.push(note);
            }
        }
        if let Some((id, rejected)) = sign_in {
            self.offer_signin(&id, rejected);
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

    pub(crate) fn with_session(&mut self, act: impl FnOnce(&mut Session) -> Vec<Effect>) -> Vec<TranscriptEntry> {
        let effects = match self.attached.as_mut() {
            Some((session, _)) => act(session),
            None => {
                return vec![TranscriptEntry::Notice(
                    "No agent is attached. Run /agent to start one.".into(),
                )]
            }
        };
        self.apply(effects)
    }

    pub fn prompt(&mut self, text: &str) -> Vec<TranscriptEntry> {
        if let Some((session, _)) = &self.attached {
            if !session.is_joined() || !session.controlling() {
                self.restored_input = Some(text.to_string());
            }
        }
        self.with_session(|s| s.prompt(text))
    }

    pub fn take_control(&mut self) -> Vec<TranscriptEntry> {
        self.with_session(Session::take_control)
    }

    pub fn cycle_mode(&mut self) -> Vec<TranscriptEntry> {
        self.with_session(Session::cycle_mode)
    }

    pub fn clear_session(&mut self) -> Vec<TranscriptEntry> {
        self.transcript_view.close();
        self.with_session(Session::clear_session)
    }

    /// Pulls any queued prompts back out of the active session for editing.
    pub fn take_queued_prompts(&mut self) -> Option<String> {
        self.attached.as_mut().and_then(|(s, _)| s.take_queued())
    }

    /// `Ctrl-Enter`: interrupts a running v1 turn (or steers on v2) so queued
    /// prompts send immediately.
    pub fn send_queued_now(&mut self, extra: Option<&str>) -> Option<Vec<TranscriptEntry>> {
        let has_work = self.attached.as_ref().is_some_and(|(s, _)| {
            s.controlling()
                && s.is_joined()
                && (!s.queued().is_empty() || extra.is_some_and(|t| !t.trim().is_empty()))
        });
        has_work.then(|| self.with_session(|s| s.send_queued_now(extra)))
    }

    /// Esc: cancels pending background startup/registry/install or interrupts a running turn.
    pub fn cancel(&mut self) -> Option<Vec<TranscriptEntry>> {
        if let Some(task) = self.pending.take() {
            self.pending_first_run_save = None;
            let mut out = vec![TranscriptEntry::Notice(task.cancel_and_notice().into())];
            if let Some(note) = self.clear_deferred_prompts(
                "Queued prompt cancelled and restored to the input.",
            ) {
                out.push(note);
            }
            return Some(out);
        }
        if self
            .attached
            .as_ref()
            .is_some_and(|(s, _)| s.state() == SessionState::Connecting)
        {
            let mut out = Vec::new();
            if let Some(note) = self.release_owned_broker() {
                out.push(TranscriptEntry::Notice(note));
            }
            self.attached = None;
            self.sync_pane_broker_marker();
            self.transcript_view.close();
            out.push(TranscriptEntry::Notice("Agent startup cancelled.".into()));
            if let Some(note) = self.clear_deferred_prompts(
                "Queued prompt cancelled and restored to the input.",
            ) {
                out.push(note);
            }
            return Some(out);
        }
        let running = self
            .attached
            .as_ref()
            .is_some_and(|(s, _)| s.is_turn_running() && s.controlling());
        running.then(|| self.with_session(Session::cancel)).or_else(|| self.local.cancel())
    }

    /// The files that the session changed, when an agent is attached.
    pub fn diffs(&self) -> Option<&SessionDiffs> {
        self.changes.snapshot.as_ref().or_else(|| self.attached.as_ref().map(|(s, _)| s.turn().diffs()))
    }

    /// True while a permission box waits for this pane's answer.
    pub fn permission_open(&self) -> bool {
        self.permission_box().is_some()
    }

    /// The open permission request box, if any.
    pub fn permission_box(&self) -> Option<&PermissionBox> {
        self.attached.as_ref().and_then(|(s, _)| s.turn().permission_box())
    }

    pub fn is_transcript_open(&self) -> bool {
        self.transcript_view.is_open()
    }

    pub fn turn_running(&self) -> bool {
        self.attached.as_ref().is_some_and(|(s, _)| s.is_turn_running())
    }

    pub fn working_line(&self, width: u16) -> Option<Line<'static>> {
        self.attached.as_ref().and_then(|(s, _)| working_status_line(s, width))
    }

    pub fn permission_key(&mut self, key: PermKey) -> Vec<TranscriptEntry> {
        self.with_session(|s| s.permission_key(key))
    }

    pub fn close_panel(&mut self) -> bool {
        self.transcript_view.close()
    }

    /// Milliseconds until the next whole-second display clock tick while a turn
    /// or permission prompt is active; `None` when idle (zero timer wakeups).
    pub fn next_clock_tick_ms(&self) -> Option<i32> {
        let session = &self.attached.as_ref()?.0;
        let elapsed = session.turn().permission_elapsed().or_else(|| session.turn_elapsed())?;
        Some(1000u128.saturating_sub(elapsed.as_millis() % 1000).clamp(1, 1000) as i32)
    }

    /// Copies the session's state into the status line and its commands into
    /// the menu.
    pub fn sync(&mut self, status: &mut StatusState, menu: &mut CommandMenu) {
        status.api_status.clone_from(&self.local.status);
        status.policy = self.active_status_policy();
        if matches!(self.pending, Some(PendingTask::History { .. })) {
            status.api_status = Some("Reading history · Esc Cancel".into());
        } else if self.pending.is_some() {
            status.session = SessionState::Connecting;
            status.agent = None;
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
}
