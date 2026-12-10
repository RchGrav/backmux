//! Connects first-run setup and `/wizard` to the interface: key routing,
//! saving answers, and the replies while agent features are off.

use std::io;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::sync::Arc;
use std::thread;

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

use super::commands::TranscriptEntry;
use super::exec::split_command_args;
use super::first_run::FirstRun;
use super::first_run_flow::{
    handle_first_run_key, spawn_discovery, spawn_reprobe, PendingDiscovery, PendingReprobe,
};
use super::format_ui::sanitize_agent_text;
use super::screen::entries_to_lines;
use super::setup::{
    default_chat_name, detect_harnesses, is_agent_command, save_setting, setting_in, settings_path,
    unset_setting, UiSettings, AGENT_FEATURES_KEY, CHAT_NAME_KEY, DEFAULT_AGENT_KEY, WIZARD_KEY,
};
use super::viewport::InlineTerminal;
use super::wakeup::WakeSender;
use super::wizard::{Outcome, StartWith, Wizard, WizardAgent, WizardKey};
use super::{insert_lines, run_in_terminal, UiContext};
use crate::acp::probe::{DiscoveredHarness, SignInState};
use crate::acp::registry::{
    detect_registry_agents, load_registry_env_cancellable, resolve_home_dir, Platform,
};

const START_KEY: &str = "start";

/// Whether the first-run flow or the `/wizard` setup is open.
#[derive(Default)]
pub struct SetupState {
    pub first_run: Option<FirstRun>,
    pub wizard: Option<Wizard>,
    pending_discovery: Option<PendingDiscovery>,
    pub(super) pending_reprobe: Option<PendingReprobe>,
    pending_registry: Option<(Receiver<Vec<WizardAgent>>, Arc<AtomicBool>)>,
    ready_after_reprobe: Option<(DiscoveredHarness, FirstRun)>,
    wake: Option<WakeSender>,
}

impl Drop for SetupState {
    fn drop(&mut self) {
        self.cancel_discovery();
        self.cancel_reprobe();
        self.cancel_registry_load();
    }
}

impl SetupState {
    /// Starts first-run discovery and ACP probing when `wizard` is unset and
    /// agent features are enabled.
    pub fn new(
        settings: &UiSettings,
        cwd: &Path,
        store_dir: Option<&Path>,
        wake: Option<WakeSender>,
    ) -> Self {
        if settings.wizard.is_some() || settings.agents_off {
            return Self {
                first_run: None,
                wizard: None,
                pending_discovery: None,
                pending_reprobe: None,
                pending_registry: None,
                ready_after_reprobe: None,
                wake,
            };
        }
        match spawn_discovery(cwd.to_path_buf(), store_dir.map(Path::to_path_buf), wake.clone()) {
            Ok(pending) => Self {
                first_run: Some(FirstRun::probing()),
                wizard: None,
                pending_discovery: Some(pending),
                pending_reprobe: None,
                pending_registry: None,
                ready_after_reprobe: None,
                wake,
            },
            Err(e) => Self {
                first_run: Some(FirstRun::probe_failed(format!(
                    "Could not start agent discovery: {e}"
                ))),
                wizard: None,
                pending_discovery: None,
                pending_reprobe: None,
                pending_registry: None,
                ready_after_reprobe: None,
                wake,
            },
        }
    }

    pub fn is_first_run_active(&self) -> bool {
        self.first_run.is_some()
    }

    /// Takes a harness whose background post-sign-in re-probe succeeded along
    /// with the screen it came from.
    pub fn take_ready_harness(&mut self) -> Option<(DiscoveredHarness, FirstRun)> {
        self.ready_after_reprobe.take()
    }

    /// Transitions first-run setup to the final `AskStartWith` screen for a
    /// verified harness.
    pub fn ask_start_with_harness(&mut self, harness: DiscoveredHarness) {
        let prev = self.first_run.take().unwrap_or_else(FirstRun::probing);
        self.first_run = Some(FirstRun::ask_start_with(harness, prev));
    }

    /// Transitions first-run setup to `AskStartWith` preserving `previous`.
    pub fn ask_start_with_previous(&mut self, harness: DiscoveredHarness, previous: FirstRun) {
        self.first_run = Some(FirstRun::ask_start_with(harness, previous));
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
        match spawn_reprobe(harness, previous_screen.clone(), argv, cwd, self.wake.clone()) {
            Ok(pending) => {
                self.first_run = Some(FirstRun::reprobing(display_name));
                self.pending_reprobe = Some(pending);
                Ok(())
            }
            Err(e) => Err((Box::new(previous_screen), e)),
        }
    }

    pub(super) fn cancel_reprobe(&mut self) {
        if let Some(p) = self.pending_reprobe.take() {
            p.cancel.cancel();
        }
    }

    pub(super) fn cancel_reprobe_to_screen(&mut self, error: Option<String>) {
        if let Some(p) = self.pending_reprobe.take() {
            p.cancel.cancel();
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

    /// Checks background discovery and wizard registry loads; returns true when updated.
    pub fn pump(&mut self) -> bool {
        let mut updated = false;
        if let Some((rx, cancel)) = self.pending_discovery.take() {
            match rx.try_recv() {
                Ok(report) => {
                    if self.first_run.is_some() {
                        self.first_run = Some(FirstRun::from_report(report));
                        updated = true;
                    }
                }
                Err(TryRecvError::Empty) => {
                    self.pending_discovery = Some((rx, cancel));
                }
                Err(TryRecvError::Disconnected) => {
                    if self.first_run.is_some() {
                        self.first_run = Some(FirstRun::probe_failed(
                            "Agent discovery stopped unexpectedly.".to_string(),
                        ));
                        updated = true;
                    }
                }
            }
        }
        if let Some(p) = self.pending_reprobe.take() {
            match p.rx.try_recv() {
                Ok(SignInState::SignedIn) => {
                    let mut ready = p.harness;
                    ready.sign_in = SignInState::SignedIn;
                    self.first_run = None;
                    self.ready_after_reprobe = Some((ready, p.previous_screen));
                    updated = true;
                }
                Ok(other) => {
                    let mut prev = p.previous_screen;
                    prev.set_error(format_reprobe_failure(&p.harness.display_name, &other));
                    self.first_run = Some(prev);
                    updated = true;
                }
                Err(TryRecvError::Empty) => {
                    self.pending_reprobe = Some(p);
                }
                Err(TryRecvError::Disconnected) => {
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
        updated
    }

    pub(super) fn cancel_discovery(&mut self) {
        if let Some((_, cancel)) = self.pending_discovery.take() {
            cancel.cancel();
        }
    }

    fn cancel_registry_load(&mut self) {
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

/// Saves the answers with `backmux config set`, the chat name first because
/// it is the one most likely to be refused (a taken name), and `wizard done`
/// last. A refusal stays on the summary with the error.
fn save(ctx: &mut UiContext<'_>, terminal: &mut Term) -> io::Result<()> {
    let Some(wizard) = ctx.setup.wizard.as_mut() else {
        return Ok(());
    };
    let a = wizard.answers().clone();
    let home = match resolve_home_dir() {
        Ok(h) => h,
        Err(e) => {
            wizard.set_error(format!("Not saved: {e}"));
            return Ok(());
        }
    };
    let prev = UiSettings::load(&home);
    let mut writes = Vec::new();
    if prev.chat_name.as_deref() != Some(a.chat_name.as_str()) {
        writes.push((CHAT_NAME_KEY, a.chat_name.as_str()));
    }
    writes.push((AGENT_FEATURES_KEY, if a.agents { "on" } else { "off" }));
    if a.agents {
        if let Some(id) = a.default_agent.as_deref() {
            writes.push((DEFAULT_AGENT_KEY, id));
        }
    }
    writes.push((START_KEY, a.start.value()));
    writes.push((WIZARD_KEY, "done"));
    for (key, value) in writes {
        if let Err(e) = save_setting(key, value) {
            wizard.set_error(format!("Not saved: {e}"));
            return Ok(());
        }
    }
    if (!a.agents || a.default_agent.is_none()) && prev.default_agent.is_some() {
        if let Err(e) = unset_setting(DEFAULT_AGENT_KEY) {
            wizard.set_error(format!("Not saved: {e}"));
            return Ok(());
        }
    }
    if let Err(e) = crate::acp::policy::ensure_default_policy(&home) {
        wizard.set_error(format!("Not saved: {e}"));
        return Ok(());
    }
    ctx.setup.cancel_registry_load();
    ctx.setup.wizard = None;
    set_agent_features(ctx, a.agents);
    let summary = if a.agents {
        format!(
            "Setup saved: agent features on, default agent {}, chat name {}, start {}.",
            a.default_agent.as_deref().unwrap_or("none"),
            a.chat_name,
            a.start.value()
        )
    } else {
        format!(
            "Setup saved: agent features off, chat name {}, start {}.",
            a.chat_name,
            a.start.value()
        )
    };
    insert_lines(terminal, ctx.history, entries_to_lines(&[TranscriptEntry::Notice(summary)]))?;
    if let Some(addr) = a.connect {
        run_in_terminal(ctx, terminal, format!("/connect {addr}"), "connect", &[addr])?;
    } else if a.agents && !ctx.agent.is_attached() {
        if let Some(default_id) = a.default_agent.as_deref() {
            let entries = ctx.agent.auto_start_default(default_id);
            insert_lines(terminal, ctx.history, entries_to_lines(&entries))?;
        }
    }
    Ok(())
}

pub(super) fn format_reprobe_failure(display_name: &str, state: &SignInState) -> String {
    let name = sanitize_agent_text(display_name);
    match state {
        SignInState::SignedOut { .. } => {
            format!("{name} is still signed out. Try again or press Esc to skip.")
        }
        SignInState::TimedOut => {
            format!("{name} did not answer in time after sign-in. Try again or press Esc to skip.")
        }
        SignInState::Unknown(reason) => {
            let clean = sanitize_agent_text(reason).trim().to_string();
            if clean.is_empty() {
                format!("Could not verify sign-in for {name}. Try again or press Esc to skip.")
            } else {
                format!("Could not verify sign-in for {name} ({clean}). Try again or press Esc to skip.")
            }
        }
        SignInState::NeedsAdapter => {
            format!("{name} needs its adapter downloaded before sign-in can be checked.")
        }
        SignInState::SignedIn => format!("{name} is signed in."),
    }
}

/// Shows or hides the agent commands and sets the status line.
pub(super) fn set_agent_features(ctx: &mut UiContext<'_>, on: bool) {
    ctx.status.agents_off = !on;
    ctx.menu.set_hide_agent_commands(!on);
}

/// The reply to a submission while agent features are off: plain text and
/// agent-only commands get a notice instead of running. `None` lets the
/// submission run as usual.
pub fn agents_off_reply(input: &str) -> Option<Vec<TranscriptEntry>> {
    let trimmed = input.trim();
    if trimmed.starts_with('!') || trimmed.is_empty() {
        return None;
    }
    let msg = if let Some(rest) = trimmed.strip_prefix('/') {
        let words = split_command_args(rest).ok()?;
        let cmd = words.first()?;
        if !is_agent_command(cmd) || words.iter().any(|w| w == "-h" || w == "--help") {
            return None;
        }
        format!("/{cmd} is an agent command, and agent features are off.")
    } else if let Some(rest) = trimmed.strip_prefix('.') {
        let mut dot_agent_cmd = None;
        if !rest.starts_with(char::is_whitespace) {
            if let Ok(words) = split_command_args(rest) {
                if let Some(cmd) = words.first() {
                    if super::registry::find_backmux_command(cmd).is_some() {
                        if !is_agent_command(cmd) || words.iter().any(|w| w == "-h" || w == "--help")
                        {
                            return None;
                        }
                        dot_agent_cmd = Some(cmd.clone());
                    }
                }
            }
        }
        match dot_agent_cmd {
            Some(cmd) => format!(".{cmd} is an agent command, and agent features are off."),
            None => "Agent features are off. Type / for commands, !<command> for a shell command, or /exit to quit.".to_string(),
        }
    } else {
        "Agent features are off. Type / for commands, !<command> for a shell command, or /exit to quit."
            .to_string()
    };
    Some(vec![
        TranscriptEntry::UserMessage(input.to_string()),
        TranscriptEntry::Notice(msg),
        TranscriptEntry::Notice(
            "To turn them on, run /wizard or /config set agent-features on.".to_string(),
        ),
    ])
}
