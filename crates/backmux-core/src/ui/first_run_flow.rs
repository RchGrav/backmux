//! Connects the first-run discovery and quick-start flow to the interface:
//! background parallel ACP probing (offline/cached only), saving defaults only
//! after a start/join succeeds, sign-in terminal handoff with browser wrapper
//! and non-blocking cancellable post-login re-probe, and launching/installing
//! the chosen agent.

use std::collections::BTreeMap;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver};
use std::sync::Arc;
use std::thread;

use crossterm::event::{KeyEvent, KeyModifiers};
use crossterm::terminal;

use super::agent_pane_setup::PendingFirstRunSave;
use super::commands::TranscriptEntry;
use super::first_run::{FirstRun, FirstRunAction, FirstRunChoice};
use super::format_ui::sanitize_agent_text;
use super::handoff::run_signin_on_terminal;
use super::screen::entries_to_lines;
use super::setup::{
    default_chat_name, is_valid_agent_id, save_setting, UiSettings, AGENT_FEATURES_KEY,
    CHAT_NAME_KEY, DEFAULT_AGENT_KEY, WIZARD_KEY,
};
use super::viewport::InlineTerminal;
use super::wakeup::WakeSender;
use super::wizard_flow::set_agent_features;
use super::{insert_lines, UiContext};
use crate::acp::harnesses::{find_harness, same_harness_or_id};
use crate::acp::probe::{
    discover_and_probe, probe_acp_command, probe_timeout, CancelPipe, DiscoveredHarness,
    DiscoveryReport, SignInState,
};
use crate::acp::registry::{resolve_home_dir, validate_registry_env, AgentAvailability};
use crate::acp::registry_detect::find_on_path;

const START_KEY: &str = "start";

pub type PendingDiscovery = (Receiver<DiscoveryReport>, Arc<CancelPipe>);

/// Non-blocking post-sign-in ACP verification running on a background thread.
pub struct PendingReprobe {
    pub harness: DiscoveredHarness,
    pub previous_screen: FirstRun,
    pub rx: Receiver<SignInState>,
    pub cancel: Arc<CancelPipe>,
}

/// Spawns parallel local harness discovery and ACP sign-in probing on a
/// background thread, cancellable immediately via `CancelPipe`.
pub(super) fn spawn_discovery(
    cwd: PathBuf,
    store_dir: Option<PathBuf>,
    wake: Option<WakeSender>,
) -> io::Result<PendingDiscovery> {
    let home = resolve_home_dir().map_err(|e| io::Error::new(io::ErrorKind::InvalidInput, e))?;
    let cancel = CancelPipe::new()?;
    let cancel_bg = Arc::clone(&cancel);
    let path_var = std::env::var("PATH").unwrap_or_default();
    let (tx, rx) = mpsc::channel();
    thread::spawn(move || {
        let report = discover_and_probe(&home, &path_var, &cwd, store_dir.as_deref(), &cancel_bg);
        if !cancel_bg.is_cancelled() {
            let _ = tx.send(report);
            if let Some(w) = wake {
                w.wake();
            }
        }
    });
    Ok((rx, cancel))
}

/// Spawns a non-blocking, cancellable post-sign-in ACP re-probe honoring
/// `BACKMUX_ACP_PROBE_TIMEOUT_MS` and waking the UI via `WakeSender`.
pub(super) fn spawn_reprobe(
    harness: DiscoveredHarness,
    previous_screen: FirstRun,
    argv: Vec<String>,
    cwd: PathBuf,
    wake: Option<WakeSender>,
) -> io::Result<PendingReprobe> {
    let cancel = CancelPipe::new()?;
    let cancel_bg = Arc::clone(&cancel);
    let env = harness.probe_env.clone();
    let timeout = probe_timeout();
    let (tx, rx) = mpsc::channel();
    thread::spawn(move || {
        let state = probe_acp_command(&argv, &env, &cwd, timeout, &cancel_bg);
        if !cancel_bg.is_cancelled() {
            let _ = tx.send(state);
            if let Some(w) = wake {
                w.wake();
            }
        }
    });
    Ok(PendingReprobe {
        harness,
        previous_screen,
        rx,
        cancel,
    })
}

/// Handles a key while `ctx.setup.first_run` is open. Returns `Ok(None)` when
/// Ctrl keys should fall through to the interface (e.g. Ctrl-C / Ctrl-D).
pub(super) fn handle_first_run_key(
    key: KeyEvent,
    ctx: &mut UiContext<'_>,
    terminal: &mut InlineTerminal,
) -> io::Result<Option<()>> {
    if key.modifiers.contains(KeyModifiers::CONTROL) {
        return Ok(None);
    }
    let Some(fr) = ctx.setup.first_run.as_mut() else {
        return Ok(None);
    };
    let action = fr.handle_key(key.code);
    match action {
        FirstRunAction::Stay => {}
        FirstRunAction::OpenWizard => {
            ctx.setup.open_wizard();
        }
        FirstRunAction::CancelReprobe => {
            ctx.setup.cancel_reprobe_to_screen(Some(
                "Sign-in check cancelled. Press Enter to try again or Esc to skip.".to_string(),
            ));
        }
        FirstRunAction::Skip => {
            ctx.setup.cancel_discovery();
            ctx.setup.cancel_reprobe();
            ctx.setup.first_run = None;
            let msg = match save_setting(WIZARD_KEY, "skipped") {
                Ok(()) => "Setup skipped. /wizard runs it at any time.".to_string(),
                Err(e) => format!("Setup skipped, but the choice could not be saved: {e}"),
            };
            insert_lines(terminal, ctx.history, entries_to_lines(&[TranscriptEntry::Notice(msg)]))?;
        }
        FirstRunAction::NoAgents => match save_first_run_defaults(None, false, false) {
            Ok(chat_warn) => {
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
                insert_lines(terminal, ctx.history, entries_to_lines(&[TranscriptEntry::Notice(msg)]))?;
            }
            Err(e) => {
                if let Some(fr) = ctx.setup.first_run.as_mut() {
                    fr.set_error(format!("Could not save settings: {e}"));
                }
            }
        },
        FirstRunAction::ConfirmStart {
            choice,
            start_with_interface,
        } => match choice {
            FirstRunChoice::StartHarness(h) => {
                finish_start_harness(ctx, terminal, *h, start_with_interface)?;
            }
            FirstRunChoice::InstallPopular { id, display_name } => {
                handle_install_popular(ctx, terminal, &id, &display_name, start_with_interface)?;
            }
        },
        FirstRunAction::SignInHarness(h) => {
            run_sign_in(ctx, terminal, *h)?;
        }
    }
    Ok(Some(()))
}

/// Saves first-run defaults via `backmux config set`.
///
/// `start` stays `shell` unless `agents_on && start_with_interface` was chosen.
/// A `chat-name` refusal (for example, name already taken) is non-fatal and
/// returned as `Ok(Some(warning))` so `agent-features`, `default-agent`,
/// `start`, and `wizard done` still save cleanly.
pub(super) fn save_first_run_defaults(
    default_agent: Option<&str>,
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
        if let Some(id) = default_agent.filter(|id| is_valid_agent_id(id)) {
            save_setting(DEFAULT_AGENT_KEY, id)?;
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

fn pending_save_for(
    id: &str,
    harness_name: &str,
    display_name: &str,
    start_with_interface: bool,
) -> PendingFirstRunSave {
    let default_agent = if is_valid_agent_id(id) {
        Some(id.to_string())
    } else if is_valid_agent_id(harness_name) {
        Some(harness_name.to_string())
    } else {
        None
    };
    PendingFirstRunSave {
        default_agent,
        display_name: display_name.to_string(),
        start_with_interface,
    }
}

/// Starts `h` on `ctx.agent` and prints its startup notice.
pub(super) fn finish_start_harness(
    ctx: &mut UiContext<'_>,
    terminal: &mut InlineTerminal,
    h: DiscoveredHarness,
    start_with_interface: bool,
) -> io::Result<()> {
    ctx.setup.cancel_discovery();
    ctx.setup.cancel_reprobe();
    ctx.setup.first_run = None;
    let save = pending_save_for(&h.id, &h.harness_name, &h.display_name, start_with_interface);

    let entries = if let Some((reg_agent, method)) = h.adapter_install {
        ctx.agent
            .install_adapter_on_first_use(&reg_agent, &method, h.allow_local_archive, Some(save))
    } else if h.sign_in == SignInState::NeedsAdapter {
        ctx.agent.start_from_first_run_registry(&h.id, save)
    } else {
        ctx.agent.start_from_first_run(&h.id, save)
    };
    insert_lines(terminal, ctx.history, entries_to_lines(&entries))
}

type LoginCommand = (PathBuf, Vec<String>, Vec<(String, String)>);

fn is_package_runner_bin(prog: &Path) -> bool {
    prog.file_name()
        .and_then(|n| n.to_str())
        .is_some_and(|b| b == "npx" || b == "uvx")
}

/// Resolves the terminal sign-in command per `docs/acp-interface.md` §8.1–8.2:
/// - For an ACP `terminal` authMethod, reruns the adapter's own executable
///   (preserving the package args for `npx`/`uvx` runners, and NEVER passing
///   adapter auth args to an unrelated CLI binary).
/// - Otherwise uses the built-in harness's own CLI program (`cli_path`, or
///   resolved on `PATH`) with its known `login_args`.
fn resolve_login_command(h: &DiscoveredHarness) -> Option<LoginCommand> {
    if let SignInState::SignedOut { auth_methods } = &h.sign_in {
        for m in auth_methods {
            if m.kind == "terminal" {
                let env_map: BTreeMap<String, String> = m.env.iter().cloned().collect();
                if validate_registry_env(&env_map).is_ok() {
                    if let Some(argv) = h.adapter_argv.as_ref().filter(|a| !a.is_empty()) {
                        let prog = PathBuf::from(&argv[0]);
                        let mut args = if is_package_runner_bin(&prog) {
                            argv[1..].to_vec()
                        } else {
                            Vec::new()
                        };
                        args.extend(m.args.iter().cloned());
                        return Some((prog, args, m.env.clone()));
                    }
                }
            }
        }
    }
    if let Some(spec) = find_harness(&h.harness_name) {
        let cli = h.cli_path.clone().or_else(|| {
            let path_var = std::env::var("PATH").unwrap_or_default();
            find_on_path(spec.name, &path_var)
        });
        if let Some(cli) = cli {
            let args: Vec<String> = spec.login_args.iter().map(|s| (*s).to_string()).collect();
            return Some((cli, args, Vec::new()));
        }
    }
    None
}

/// Returns a concise, sanitized label naming the harness's sign-in command
/// (e.g. `"agy login"`, `"claude auth login"`) for the sign-in screen.
pub(super) fn login_command_label(h: &DiscoveredHarness) -> Option<String> {
    let (prog, args, _) = resolve_login_command(h)?;
    let bin = prog
        .file_name()
        .and_then(|n| n.to_str())
        .map(str::to_string)
        .unwrap_or_else(|| prog.display().to_string());
    let mut parts = vec![sanitize_agent_text(&bin)];
    for arg in &args {
        parts.push(sanitize_agent_text(arg));
    }
    Some(parts.join(" ").replace('\n', " "))
}

/// Formats the terminal header shown before launching sign-in, masking all env
/// values and sanitizing all fields so untrusted adapter strings never inject
/// escape sequences or leak secrets to the terminal.
pub(super) fn format_login_header(
    display_name: &str,
    prog: &Path,
    args: &[String],
    env: &[(String, String)],
) -> String {
    let name = sanitize_agent_text(display_name).replace('\n', " ");
    let mut cmd_str = sanitize_agent_text(&prog.display().to_string()).replace('\n', " ");
    if !args.is_empty() {
        let clean_args: Vec<String> = args
            .iter()
            .map(|a| sanitize_agent_text(a).replace('\n', " "))
            .collect();
        cmd_str.push(' ');
        cmd_str.push_str(&clean_args.join(" "));
    }
    if env.is_empty() {
        format!("Signing in to {name}: {cmd_str}")
    } else {
        let env_str: Vec<String> = env
            .iter()
            .map(|(k, _)| format!("{}=[masked]", sanitize_agent_text(k).replace('\n', " ")))
            .collect();
        format!("Signing in to {name}: {} {cmd_str}", env_str.join(" "))
    }
}

fn run_sign_in(
    ctx: &mut UiContext<'_>,
    terminal: &mut InlineTerminal,
    h: DiscoveredHarness,
) -> io::Result<()> {
    let Some((prog, args, env)) = resolve_login_command(&h) else {
        if let Some(fr) = ctx.setup.first_run.as_mut() {
            fr.set_error(format!(
                "No sign-in command found for {}. Sign in from a shell, then run /agent.",
                h.display_name
            ));
        }
        return Ok(());
    };

    let header = format_login_header(&h.display_name, &prog, &args, &env);
    let height = terminal.get_frame().area().height;
    let (exit_code, handoff_entries) = run_signin_on_terminal(
        terminal.inner_mut(),
        &prog,
        &args,
        &env,
        ctx.cwd,
        ctx.store_dir,
        &header,
    )?;
    let (term_w, term_h) = terminal::size()?;
    terminal.replace_stdout(height, term_w, term_h)?;
    if !handoff_entries.is_empty() {
        insert_lines(terminal, ctx.history, entries_to_lines(&handoff_entries))?;
    }

    if exit_code != Some(0) {
        if let Some(fr) = ctx.setup.first_run.as_mut() {
            let detail = match exit_code {
                Some(c) => format!("exit status {c}"),
                None => "interrupted".to_string(),
            };
            fr.set_error(format!(
                "Sign-in for {} did not complete ({detail}). Try again or press Esc to skip.",
                h.display_name
            ));
        }
        return Ok(());
    }

    // Re-probe over ACP on a background thread (non-blocking, cancellable with Esc).
    if let Some(argv) = h.adapter_argv.clone() {
        if let Some(prev) = ctx.setup.first_run.take() {
            match ctx.setup.start_reprobe(h, prev, argv, ctx.cwd.to_path_buf()) {
                Ok(()) => return Ok(()),
                Err((prev_screen, e)) => {
                    let mut restored = *prev_screen;
                    restored.set_error(format!("Could not verify sign-in: {e}"));
                    ctx.setup.first_run = Some(restored);
                    return Ok(());
                }
            }
        }
    }

    let mut ready = h;
    ready.sign_in = SignInState::SignedIn;
    ctx.setup.ask_start_with_harness(ready);
    Ok(())
}

fn handle_install_popular(
    ctx: &mut UiContext<'_>,
    terminal: &mut InlineTerminal,
    id: &str,
    display_name: &str,
    start_with_interface: bool,
) -> io::Result<()> {
    let found = ctx.setup.first_run.as_ref().and_then(|fr| {
        let entry = fr
            .registry_entries()
            .iter()
            .find(|e| e.agent.id.eq_ignore_ascii_case(id))
            .or_else(|| {
                fr.registry_entries()
                    .iter()
                    .find(|e| same_harness_or_id(&e.agent.id, id))
            })?
            .clone();
        Some((entry, fr.allow_local_archive()))
    });

    let save = pending_save_for(id, id, display_name, start_with_interface);
    let Some((entry, allow_local)) = found else {
        ctx.setup.cancel_discovery();
        ctx.setup.cancel_reprobe();
        ctx.setup.first_run = None;
        let entries = ctx.agent.start_from_first_run_registry(id, save);
        return insert_lines(terminal, ctx.history, entries_to_lines(&entries));
    };

    match entry.availability {
        AgentAvailability::Available(method)
        | AgentAvailability::InstalledNeedsAdapter { method, .. } => {
            ctx.setup.cancel_discovery();
            ctx.setup.cancel_reprobe();
            ctx.setup.first_run = None;
            let save = pending_save_for(&entry.agent.id, id, display_name, start_with_interface);
            let entries = ctx.agent.install_adapter_on_first_use(
                &entry.agent,
                &method,
                allow_local,
                Some(save),
            );
            insert_lines(terminal, ctx.history, entries_to_lines(&entries))
        }
        AgentAvailability::Installed { .. } => {
            ctx.setup.cancel_discovery();
            ctx.setup.cancel_reprobe();
            ctx.setup.first_run = None;
            let save = pending_save_for(&entry.agent.id, id, display_name, start_with_interface);
            let entries = ctx.agent.start_from_first_run(&entry.agent.id, save);
            insert_lines(terminal, ctx.history, entries_to_lines(&entries))
        }
        AgentAvailability::Unsupported(why) => {
            if let Some(fr) = ctx.setup.first_run.as_mut() {
                fr.set_error(format!("{display_name} cannot be installed here: {why}."));
            }
            Ok(())
        }
    }
}
