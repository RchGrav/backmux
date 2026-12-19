//! Off-UI-thread config persistence for first-run setup and `/wizard`.
//!
//! Runs settings updates and default-policy creation on a worker
//! thread and wakes the interface via `WakeSender` when finished, keeping key
//! handling responsive and ensuring writes finish cleanly on exit.

use std::io;
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::thread::{self, JoinHandle};

use super::commands::TranscriptEntry;
use super::screen::entries_to_lines;
use super::setup::{
    default_chat_name, is_valid_agent_id, save_setting, unset_setting, UiSettings,
    AGENT_FEATURES_KEY, CHAT_NAME_KEY, DEFAULT_AGENT_KEY, DEFAULT_POLICY_KEY, WIZARD_KEY,
};
use super::viewport::InlineTerminal;
use super::wakeup::WakeSender;
use super::wizard::Answers;
use super::wizard_flow::set_agent_features;
use super::{insert_lines, run_in_terminal, UiContext};
use crate::acp::registry::resolve_home_dir;

const START_KEY: &str = "start";

/// Result delivered to the UI thread when a background setup save finishes.
pub(super) enum SaveOutcome {
    Skip(Result<(), String>),
    NoAgents(Result<Option<String>, String>),
    Wizard(Result<Answers, String>),
}

/// Active background config save owned by `SetupState`.
pub(super) struct PendingSave {
    rx: Receiver<SaveOutcome>,
    handle: Option<JoinHandle<()>>,
}

impl PendingSave {
    pub(super) fn try_take(&mut self) -> Option<SaveOutcome> {
        match self.rx.try_recv() {
            Ok(outcome) => {
                if let Some(h) = self.handle.take() {
                    let _ = h.join();
                }
                Some(outcome)
            }
            Err(TryRecvError::Empty) => None,
            Err(TryRecvError::Disconnected) => {
                if let Some(h) = self.handle.take() {
                    let _ = h.join();
                }
                Some(SaveOutcome::Skip(Err(
                    "settings save stopped unexpectedly".to_string(),
                )))
            }
        }
    }

    pub(super) fn join(mut self) {
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
    }
}

fn spawn_save(
    wake: Option<WakeSender>,
    work: impl FnOnce() -> SaveOutcome + Send + 'static,
) -> PendingSave {
    let (tx, rx) = mpsc::channel();
    let handle = thread::spawn(move || {
        let outcome = work();
        let _ = tx.send(outcome);
        if let Some(w) = wake {
            w.wake();
        }
    });
    PendingSave {
        rx,
        handle: Some(handle),
    }
}

pub(super) fn spawn_skip_save(wake: Option<WakeSender>) -> PendingSave {
    spawn_save(wake, || SaveOutcome::Skip(save_setting(WIZARD_KEY, "skipped")))
}

pub(super) fn spawn_no_agents_save(wake: Option<WakeSender>) -> PendingSave {
    spawn_save(wake, || {
        SaveOutcome::NoAgents(save_first_run_defaults(None, None, false, false))
    })
}

pub(super) fn spawn_wizard_save(answers: Answers, wake: Option<WakeSender>) -> PendingSave {
    spawn_save(wake, move || SaveOutcome::Wizard(save_wizard_answers(answers)))
}

/// Saves first-run defaults through the configuration service.
///
/// `start` stays `shell` unless `agents_on && start_with_interface` was chosen.
/// A `chat-name` refusal (for example, name already taken) is non-fatal and
/// returned as `Ok(Some(warning))` so `agent-features`, `default-agent`,
/// `start`, and `wizard done` still save cleanly.
pub(super) fn save_first_run_defaults(
    default_agent: Option<&str>,
    default_policy: Option<&str>,
    agents_on: bool,
    start_with_interface: bool,
) -> Result<Option<String>, String> {
    let home = resolve_home_dir()?;
    let prev = UiSettings::load(&home);
    let mut chat_warning = None;
    if prev.chat_name.is_none() {
        let user = std::env::var("USER").ok();
        let proposed = default_chat_name(None, user.as_deref());
        if !proposed.is_empty() {
            if let Err(e) = save_setting(CHAT_NAME_KEY, &proposed) {
                chat_warning = Some(e);
            }
        }
    }
    save_setting(AGENT_FEATURES_KEY, if agents_on { "on" } else { "off" })?;
    if agents_on {
        if let Some(id) =
            default_agent.filter(|id| is_valid_agent_id(id) && !id.eq_ignore_ascii_case("none"))
        {
            save_setting(DEFAULT_AGENT_KEY, id)?;
        }
        if let Some(pol) = default_policy.filter(|p| !p.is_empty()) {
            save_setting(DEFAULT_POLICY_KEY, pol)?;
        }
    }
    let start_val = if agents_on && start_with_interface {
        "interface"
    } else {
        "shell"
    };
    save_setting(START_KEY, start_val)?;
    save_setting(WIZARD_KEY, "done")?;
    crate::acp::policy::ensure_default_policy(&home)?;
    Ok(chat_warning)
}

/// Saves `/wizard` answers through the configuration service, the chat name first
/// because it is the one most likely to be refused (a taken name), and
/// `wizard done` last.
fn save_wizard_answers(a: Answers) -> Result<Answers, String> {
    let home = resolve_home_dir()?;
    let prev = UiSettings::load(&home);
    let mut writes = Vec::new();
    if prev.chat_name.as_deref() != Some(a.chat_name.as_str()) {
        writes.push((CHAT_NAME_KEY, a.chat_name.as_str()));
    }
    writes.push((AGENT_FEATURES_KEY, if a.agents { "on" } else { "off" }));
    if a.agents {
        if let Some(id) = a.default_agent.as_deref().filter(|id| !id.eq_ignore_ascii_case("none")) {
            writes.push((DEFAULT_AGENT_KEY, id));
        }
    }
    writes.push((START_KEY, a.start.value()));
    writes.push((WIZARD_KEY, "done"));
    for (key, value) in writes {
        save_setting(key, value)?;
    }
    if (!a.agents || a.default_agent.is_none()) && prev.default_agent.is_some() {
        unset_setting(DEFAULT_AGENT_KEY)?;
    }
    crate::acp::policy::ensure_default_policy(&home)?;
    Ok(a)
}

/// Applies the result of a completed background setup or `/wizard` save.
pub(super) fn apply_completed_save(
    ctx: &mut UiContext<'_>,
    terminal: &mut InlineTerminal,
) -> io::Result<()> {
    let Some(outcome) = ctx.setup.take_completed_save() else {
        return Ok(());
    };
    match outcome {
        SaveOutcome::Skip(res) => {
            let msg = match res {
                Ok(()) => "Setup skipped. /wizard runs it at any time.".to_string(),
                Err(e) => format!("Setup skipped, but the choice could not be saved: {e}"),
            };
            insert_lines(
                terminal,
                ctx.history,
                entries_to_lines(&[TranscriptEntry::Notice(msg)]),
            )?;
        }
        SaveOutcome::NoAgents(Ok(chat_warn)) => {
            ctx.setup.cancel_discovery();
            ctx.setup.cancel_reprobe();
            ctx.setup.first_run = None;
            set_agent_features(ctx, false);
            let msg = match chat_warn {
                Some(w) => format!(
                    "Saved defaults (no agents, start shell; chat name not changed: {w}). /wizard changes these settings."
                ),
                None => "Saved defaults (no agents, start shell). /wizard changes these settings."
                    .to_string(),
            };
            insert_lines(
                terminal,
                ctx.history,
                entries_to_lines(&[TranscriptEntry::Notice(msg)]),
            )?;
        }
        SaveOutcome::NoAgents(Err(e)) => {
            if let Some(fr) = ctx.setup.first_run.as_mut() {
                let e = e.trim_start_matches("cannot save settings: ");
                fr.set_error(format!("Could not save settings: {e}"));
            }
        }
        SaveOutcome::Wizard(Ok(a)) => {
            ctx.setup.cancel_registry_load();
            ctx.setup.wizard = None;
            set_agent_features(ctx, a.agents);
            let summary = if a.agents {
                format!(
                    "Setup saved: agent features on, default agent {}, chat name {}, start {}.",
                    a.default_agent.as_deref().map(crate::acp::harnesses::harness_label).unwrap_or("none"),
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
            insert_lines(
                terminal,
                ctx.history,
                entries_to_lines(&[TranscriptEntry::Notice(summary)]),
            )?;
            if let Some(addr) = a.connect {
                run_in_terminal(ctx, terminal, format!("/connect {addr}"), "connect", &[addr])?;
            } else if a.agents && !ctx.agent.is_attached() {
                if let Some(default_id) = a.default_agent.as_deref() {
                    let entries = ctx.agent.start_or_ask_access(default_id);
                    insert_lines(terminal, ctx.history, entries_to_lines(&entries))?;
                }
            }
        }
        SaveOutcome::Wizard(Err(e)) => {
            if let Some(wizard) = ctx.setup.wizard.as_mut() {
                wizard.set_error(format!("Not saved: {e}"));
            }
        }
    }
    Ok(())
}
