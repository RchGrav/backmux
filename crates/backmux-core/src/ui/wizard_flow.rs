//! Connects the first-run offer and the wizard to the interface: key
//! routing, saving the answers, and the replies while agent features are off.

use std::io;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::sync::Arc;
use std::thread;

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

use super::commands::TranscriptEntry;
use super::exec::split_command_args;
use super::screen::entries_to_lines;
use super::setup::{
    default_chat_name, detect_harnesses, is_agent_command, save_setting, setting_in, settings_path,
    unset_setting, UiSettings, AGENT_FEATURES_KEY, CHAT_NAME_KEY, DEFAULT_AGENT_KEY, WIZARD_KEY,
};
use super::viewport::InlineTerminal;
use super::wakeup::WakeSender;
use super::wizard::{Outcome, StartWith, Wizard, WizardAgent, WizardKey};
use super::{insert_lines, run_in_terminal, UiContext};
use crate::acp::registry::{detect_registry_agents, load_registry_env_cancellable, Platform};

const START_KEY: &str = "start";

/// Whether the first-run offer or the wizard is open.
#[derive(Debug, Default)]
pub struct SetupState {
    pub offer: bool,
    pub wizard: Option<Wizard>,
    /// The wizard was opened from the first-run offer: leaving it records
    /// `wizard skipped`, so the offer does not return.
    from_offer: bool,
    pending_registry: Option<(Receiver<Vec<WizardAgent>>, Arc<AtomicBool>)>,
    wake: Option<WakeSender>,
}

impl SetupState {
    /// Offers the wizard when the `wizard` setting is unset.
    pub fn new(settings: &UiSettings) -> Self {
        Self {
            offer: settings.wizard.is_none(),
            ..Self::default()
        }
    }

    pub fn with_wake(mut self, wake: WakeSender) -> Self {
        self.wake = Some(wake);
        self
    }

    /// Opens the wizard immediately and loads the ACP registry on a background thread.
    pub fn open_wizard(&mut self, from_offer: bool) {
        let home = home();
        let settings = UiSettings::load(&home);
        let path = std::env::var("PATH").unwrap_or_default();
        let user = std::env::var("USER").ok();
        self.offer = false;
        self.from_offer = from_offer;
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
                        name: e.agent.display_name().to_string(),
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

    /// Polls the background wizard registry load; returns true when updated.
    pub fn pump(&mut self) -> bool {
        let Some((rx, cancel)) = self.pending_registry.take() else {
            return false;
        };
        match rx.try_recv() {
            Ok(agents) => {
                if let Some(w) = self.wizard.as_mut() {
                    w.set_registry_agents(agents);
                    return true;
                }
                false
            }
            Err(TryRecvError::Empty) => {
                self.pending_registry = Some((rx, cancel));
                false
            }
            Err(TryRecvError::Disconnected) => false,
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

fn home() -> PathBuf {
    std::env::var_os("HOME").map(PathBuf::from).unwrap_or_default()
}

type Term = InlineTerminal;

/// Handles `key` while the offer or the wizard is open. Returns `None` when
/// neither is open or the key goes to the interface (Ctrl keys during the
/// offer), and `Some(())` when the key was used.
pub(super) fn handle_setup_key(
    key: KeyEvent,
    ctx: &mut UiContext<'_>,
    terminal: &mut Term,
) -> io::Result<Option<()>> {
    let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
    let alt = key.modifiers.contains(KeyModifiers::ALT);
    if ctx.setup.offer {
        match key.code {
            _ if ctrl => return Ok(None),
            KeyCode::Enter => ctx.setup.open_wizard(true),
            KeyCode::Esc => {
                ctx.setup.offer = false;
                let msg = match save_setting(WIZARD_KEY, "skipped") {
                    Ok(()) => "Setup skipped. /wizard runs it at any time.".to_string(),
                    Err(e) => format!("Setup skipped, but the choice was not saved: {e}"),
                };
                insert_lines(terminal, ctx.history, entries_to_lines(&[TranscriptEntry::Notice(msg)]))?;
            }
            _ => {}
        }
        return Ok(Some(()));
    }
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
    let mut msg = "Setup closed; your answers were not saved. /wizard runs it again.".to_string();
    if std::mem::take(&mut ctx.setup.from_offer) {
        msg = match save_setting(WIZARD_KEY, "skipped") {
            Ok(()) => "Setup closed; your answers were not saved, and the first-run offer \
                       will not return. /wizard runs it again."
                .to_string(),
            Err(e) => format!("Setup closed; the first-run offer returns next time: {e}"),
        };
    }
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
    let prev = UiSettings::load(&home());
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
    if let Err(e) = crate::acp::policy::ensure_default_policy(&home()) {
        wizard.set_error(format!("Not saved: {e}"));
        return Ok(());
    }
    ctx.setup.cancel_registry_load();
    ctx.setup.wizard = None;
    ctx.setup.from_offer = false;
    set_agent_features(ctx, a.agents);
    let summary = format!(
        "Setup saved: agent features {}, chat name {}, start {}.",
        if a.agents { "on" } else { "off" },
        a.chat_name,
        a.start.value()
    );
    insert_lines(terminal, ctx.history, entries_to_lines(&[TranscriptEntry::Notice(summary)]))?;
    if let Some(addr) = a.connect {
        run_in_terminal(ctx, terminal, format!("/connect {addr}"), "connect", &[addr])?;
    }
    Ok(())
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn agents_off_reply_covers_plain_text_and_agent_commands_only() {
        assert!(agents_off_reply("hello").is_some());
        assert!(agents_off_reply("/mcp ls").is_some());
        assert!(agents_off_reply("/acp").is_some());
        assert!(agents_off_reply("/mcp --help").is_none());
        assert!(agents_off_reply("/list").is_none());
        assert!(agents_off_reply("/wizard").is_none());
        assert!(agents_off_reply("!echo hi").is_none());
        let entries = agents_off_reply("/mcp ls").unwrap();
        assert!(matches!(&entries[1], TranscriptEntry::Notice(m) if m.contains("agent features are off")));
    }

    #[test]
    fn offer_shows_only_while_the_wizard_setting_is_unset() {
        assert!(SetupState::new(&UiSettings::default()).offer);
        let answered = UiSettings { wizard: Some("skipped".into()), ..UiSettings::default() };
        assert!(!SetupState::new(&answered).offer);
    }
}
