//! Connects first-run setup and `/wizard` to the interface: key routing,
//! saving answers, and the replies while agent features are off.

use std::io;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::sync::Arc;
use std::thread::{self, JoinHandle};

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

use super::commands::TranscriptEntry;
use super::first_run::FirstRun;
use super::first_run_flow::{
    format_reprobe_failure, handle_first_run_key, spawn_discovery, spawn_reprobe,
    PendingDiscovery, PendingReprobe,
};
use super::format_ui::sanitize_agent_text;
use super::screen::entries_to_lines;
pub use super::setup::agents_off_reply;
use super::setup::{default_chat_name, detect_harnesses, setting_in, settings_path, UiSettings};
use super::setup_save::{
    spawn_no_agents_save, spawn_skip_save, spawn_wizard_save, PendingSave, SaveOutcome,
};
use super::viewport::InlineTerminal;
use super::wakeup::WakeSender;
use super::wizard::{Outcome, StartWith, Wizard, WizardAgent, WizardKey};
use super::{insert_lines, UiContext};
use crate::acp::probe::{DiscoveredHarness, SignInState};
use crate::acp::registry::{
    detect_registry_agents, load_registry_env_cancellable, resolve_home_dir, Platform,
};
use crate::acp::server_sandbox::SandboxSpawnFn;

const START_KEY: &str = "start";

/// Whether the first-run flow or the `/wizard` setup is open.
#[derive(Default)]
pub struct SetupState {
    pub first_run: Option<FirstRun>,
    pub wizard: Option<Wizard>,
    prefix_label: String,
    sandbox_spawn: Option<SandboxSpawnFn>,
    pending_discovery: Option<PendingDiscovery>,
    pub(super) pending_reprobe: Option<PendingReprobe>,
    pending_registry: Option<(Receiver<Vec<WizardAgent>>, Arc<AtomicBool>)>,
    pending_save: Option<PendingSave>,
    completed_save: Option<SaveOutcome>,
    ready_after_reprobe: Option<(DiscoveredHarness, FirstRun)>,
    draining_handles: Vec<JoinHandle<()>>,
    wake: Option<WakeSender>,
}

impl Drop for SetupState {
    fn drop(&mut self) {
        self.cancel_discovery();
        self.cancel_reprobe();
        self.cancel_registry_load();
        if let Some(save) = self.pending_save.take() {
            save.join();
        }
        for handle in self.draining_handles.drain(..) {
            let _ = handle.join();
        }
    }
}

impl SetupState {
    /// An explicit resume opens the session without prompting for a default agent.
    pub fn new(
        settings: &UiSettings,
        cwd: &Path,
        store_dir: Option<&Path>,
        prefix_label: String,
        sandbox_spawn: Option<SandboxSpawnFn>,
        wake: Option<WakeSender>,
        resuming: bool,
    ) -> Self {
        let prefix = if prefix_label.is_empty() {
            "Ctrl-Space".to_string()
        } else {
            prefix_label
        };
        let mut state = Self::default();
        state.prefix_label = prefix.clone();
        state.sandbox_spawn = sandbox_spawn.clone();
        state.wake = wake.clone();
        if resuming || settings.wizard.is_some()
            || settings.agents_off
            || settings
                .default_agent
                .as_deref()
                .is_some_and(|a| !a.is_empty() && !a.eq_ignore_ascii_case("none"))
        {
            return state;
        }
        match spawn_discovery(
            cwd.to_path_buf(),
            store_dir.map(Path::to_path_buf),
            sandbox_spawn,
            wake,
        ) {
            Ok(pending) => {
                state.first_run = Some(FirstRun::probing().with_prefix_label(prefix));
                state.pending_discovery = Some(pending);
            }
            Err(e) => {
                state.first_run = Some(
                    FirstRun::probe_failed(format!("Could not start agent discovery: {e}"))
                        .with_prefix_label(prefix),
                );
            }
        }
        state
    }

    pub fn is_first_run_active(&self) -> bool {
        self.first_run.is_some()
    }

    pub(super) fn is_save_pending(&self) -> bool {
        self.pending_save.is_some()
    }

    pub(super) fn start_skip_save(&mut self) {
        if let Some(prev) = self.pending_save.take() {
            prev.join();
        }
        self.pending_save = Some(spawn_skip_save(self.wake.clone()));
    }

    pub(super) fn start_no_agents_save(&mut self) {
        if let Some(prev) = self.pending_save.take() {
            prev.join();
        }
        self.pending_save = Some(spawn_no_agents_save(self.wake.clone()));
    }

    /// Takes a harness whose background post-sign-in re-probe succeeded along
    /// with the screen it came from.
    pub fn take_ready_harness(&mut self) -> Option<(DiscoveredHarness, FirstRun)> {
        self.ready_after_reprobe.take()
    }

    /// Transitions first-run setup to the final `AskStartWith` screen for a
    /// verified harness.
    pub fn ask_start_with_harness(&mut self, harness: DiscoveredHarness) {
        let prev = self
            .first_run
            .take()
            .unwrap_or_else(|| FirstRun::probing().with_prefix_label(self.prefix_label.clone()));
        self.first_run = Some(
            FirstRun::ask_start_with(harness, prev).with_prefix_label(self.prefix_label.clone()),
        );
    }

    /// Transitions first-run setup to `AskStartWith` preserving `previous`.
    pub fn ask_start_with_previous(&mut self, harness: DiscoveredHarness, previous: FirstRun) {
        self.first_run = Some(
            FirstRun::ask_start_with(harness, previous)
                .with_prefix_label(self.prefix_label.clone()),
        );
    }

    pub(super) fn start_reprobe(
        &mut self,
        harness: DiscoveredHarness,
        previous_screen: FirstRun,
        argv: Vec<String>,
        cwd: std::path::PathBuf,
    ) -> Result<(), (Box<FirstRun>, io::Error)> {
        self.cancel_reprobe();
        let display_name = harness.display_name.clone();
        match spawn_reprobe(
            harness,
            previous_screen.clone(),
            argv,
            cwd,
            self.sandbox_spawn.clone(),
            self.wake.clone(),
        ) {
            Ok(pending) => {
                self.first_run = Some(
                    FirstRun::reprobing(display_name).with_prefix_label(self.prefix_label.clone()),
                );
                self.pending_reprobe = Some(pending);
                Ok(())
            }
            Err(e) => Err((Box::new(previous_screen), e)),
        }
    }

    pub(super) fn cancel_reprobe(&mut self) {
        if let Some(mut p) = self.pending_reprobe.take() {
            p.cancel.cancel();
            if let Some(h) = p.handle.take() {
                self.draining_handles.push(h);
            }
        }
    }

    pub(super) fn cancel_reprobe_to_screen(&mut self, error: Option<String>) {
        if let Some(mut p) = self.pending_reprobe.take() {
            p.cancel.cancel();
            if let Some(h) = p.handle.take() {
                self.draining_handles.push(h);
            }
            let mut prev = p.previous_screen;
            prev.clear_transient_input();
            if let Some(msg) = error {
                prev.set_error(msg);
            }
            self.first_run = Some(prev);
        }
    }

    /// Opens `/wizard` immediately and loads the ACP registry on a background thread.
    pub fn open_wizard(&mut self) {
        let Ok(home) = resolve_home_dir() else {
            return;
        };
        let settings = UiSettings::load(&home);
        let path = std::env::var("PATH").unwrap_or_default();
        let user = std::env::var("USER").ok();
        self.cancel_discovery();
        self.cancel_reprobe();
        self.first_run = None;
        let start = saved_start(&home);
        self.wizard = Some(
            Wizard::new(
                detect_harnesses(&path, &home),
                default_chat_name(settings.chat_name.as_deref(), user.as_deref()),
            )
            .with_saved(!settings.agents_off, start)
            .with_default_agent(settings.default_agent),
        );
        self.cancel_registry_load();
        let cancel = Arc::new(AtomicBool::new(false));
        let flag = Arc::clone(&cancel);
        let (tx, rx) = mpsc::channel();
        let wake = self.wake.clone();
        thread::spawn(move || {
            let reg = load_registry_env_cancellable(&home, &flag);
            if flag.load(Ordering::Relaxed) {
                return;
            }
            let reg_agents: Vec<WizardAgent> =
                detect_registry_agents(&reg, &path, &home, &Platform::current())
                    .into_iter()
                    .filter(|e| e.is_installed() || e.is_available())
                    .map(|e| WizardAgent {
                        installed: e.is_installed(),
                        needs_adapter: e.needs_adapter(),
                        name: e.display_name().to_string(),
                        id: e.agent.id,
                    })
                    .collect();
            let _ = tx.send(reg_agents);
            if let Some(w) = wake {
                w.wake();
            }
        });
        self.pending_registry = Some((rx, cancel));
    }

    /// Checks background discovery, saves, and wizard registry loads; returns true when updated.
    pub fn pump(&mut self) -> bool {
        let mut updated = false;
        self.draining_handles.retain(|h| !h.is_finished());
        if let Some(mut d) = self.pending_discovery.take() {
            match d.rx.try_recv() {
                Ok(report) => {
                    if let Some(h) = d.handle.take() {
                        let _ = h.join();
                    }
                    if self.first_run.is_some() {
                        self.first_run = Some(
                            FirstRun::from_report(report)
                                .with_prefix_label(self.prefix_label.clone()),
                        );
                        updated = true;
                    }
                }
                Err(TryRecvError::Empty) => {
                    self.pending_discovery = Some(d);
                }
                Err(TryRecvError::Disconnected) => {
                    if let Some(h) = d.handle.take() {
                        let _ = h.join();
                    }
                    if self.first_run.is_some() {
                        self.first_run = Some(
                            FirstRun::probe_failed(
                                "Agent discovery stopped unexpectedly.".to_string(),
                            )
                            .with_prefix_label(self.prefix_label.clone()),
                        );
                        updated = true;
                    }
                }
            }
        }
        if let Some(mut p) = self.pending_reprobe.take() {
            match p.rx.try_recv() {
                Ok(state @ (SignInState::SignedIn | SignInState::SessionReady | SignInState::NotRequired)) => {
                    if let Some(h) = p.handle.take() {
                        let _ = h.join();
                    }
                    let mut ready = p.harness;
                    ready.sign_in = state;
                    self.first_run = None;
                    self.ready_after_reprobe = Some((ready, p.previous_screen));
                    updated = true;
                }
                Ok(other) => {
                    if let Some(h) = p.handle.take() {
                        let _ = h.join();
                    }
                    let mut prev = p.previous_screen;
                    prev.set_error(format_reprobe_failure(&p.harness.display_name, &other));
                    self.first_run = Some(prev);
                    updated = true;
                }
                Err(TryRecvError::Empty) => {
                    self.pending_reprobe = Some(p);
                }
                Err(TryRecvError::Disconnected) => {
                    if let Some(h) = p.handle.take() {
                        let _ = h.join();
                    }
                    let mut prev = p.previous_screen;
                    prev.set_error(format!(
                        "Sign-in check for {} stopped unexpectedly. Try again or press Esc to skip.",
                        sanitize_agent_text(&p.harness.display_name)
                    ));
                    self.first_run = Some(prev);
                    updated = true;
                }
            }
        }
        if let Some((rx, cancel)) = self.pending_registry.take() {
            match rx.try_recv() {
                Ok(agents) => {
                    if let Some(w) = self.wizard.as_mut() {
                        w.set_registry_agents(agents);
                        updated = true;
                    }
                }
                Err(TryRecvError::Empty) => {
                    self.pending_registry = Some((rx, cancel));
                }
                Err(TryRecvError::Disconnected) => {}
            }
        }
        if let Some(mut save) = self.pending_save.take() {
            if let Some(outcome) = save.try_take() {
                self.completed_save = Some(outcome);
                updated = true;
            } else {
                self.pending_save = Some(save);
            }
        }
        updated
    }

    pub(super) fn take_completed_save(&mut self) -> Option<SaveOutcome> {
        self.completed_save.take()
    }

    pub(super) fn cancel_discovery(&mut self) {
        if let Some(mut d) = self.pending_discovery.take() {
            d.cancel.cancel();
            if let Some(h) = d.handle.take() {
                self.draining_handles.push(h);
            }
        }
    }

    pub(super) fn cancel_registry_load(&mut self) {
        if let Some((_, cancel)) = self.pending_registry.take() {
            cancel.store(true, Ordering::Relaxed);
        }
    }
}

fn saved_start(home: &std::path::Path) -> StartWith {
    let text = std::fs::read_to_string(settings_path(home)).unwrap_or_default();
    if setting_in(&text, START_KEY).as_deref() == Some("interface") {
        StartWith::Interface
    } else {
        StartWith::Shell
    }
}

type Term = InlineTerminal;

/// Handles `key` while first-run setup or `/wizard` is open. Returns `None`
/// when neither is open or the key passes through to the interface, and
/// `Some(())` when the key was handled.
pub(super) fn handle_setup_key(
    key: KeyEvent,
    ctx: &mut UiContext<'_>,
    terminal: &mut Term,
) -> io::Result<Option<()>> {
    if ctx.setup.first_run.is_some() {
        return handle_first_run_key(key, ctx, terminal);
    }
    if ctx.setup.is_save_pending() && ctx.setup.wizard.is_some() {
        return Ok(Some(()));
    }
    let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
    let alt = key.modifiers.contains(KeyModifiers::ALT);
    let Some(wizard) = ctx.setup.wizard.as_mut() else {
        return Ok(None);
    };
    let wkey = match key.code {
        KeyCode::Char('c') if ctrl => {
            return leave(ctx, terminal).map(Some);
        }
        KeyCode::Up => WizardKey::Up,
        KeyCode::Down => WizardKey::Down,
        KeyCode::Enter => WizardKey::Enter,
        KeyCode::Esc => WizardKey::Esc,
        KeyCode::Backspace => WizardKey::Backspace,
        KeyCode::Char(c) if !ctrl && !alt => WizardKey::Char(c),
        _ => return Ok(Some(())),
    };
    match wizard.handle_key(wkey) {
        Outcome::Stay => {}
        Outcome::Leave => leave(ctx, terminal)?,
        Outcome::Save => save(ctx, terminal)?,
    }
    Ok(Some(()))
}

fn leave(ctx: &mut UiContext<'_>, terminal: &mut Term) -> io::Result<()> {
    ctx.setup.cancel_registry_load();
    ctx.setup.wizard = None;
    let msg = "Setup closed; your answers were not saved. /wizard runs it again.".to_string();
    insert_lines(terminal, ctx.history, entries_to_lines(&[TranscriptEntry::Notice(msg)]))
}

/// Starts saving `/wizard` answers on a background thread.
fn save(ctx: &mut UiContext<'_>, _terminal: &mut Term) -> io::Result<()> {
    let Some(wizard) = ctx.setup.wizard.as_ref() else {
        return Ok(());
    };
    let a = wizard.answers().clone();
    ctx.setup.pending_save = Some(spawn_wizard_save(a, ctx.setup.wake.clone()));
    Ok(())
}

/// Shows or hides the agent commands and sets the status line.
pub(super) fn set_agent_features(ctx: &mut UiContext<'_>, on: bool) {
    ctx.status.agents_off = !on;
    ctx.menu.set_hide_agent_commands(!on);
}
