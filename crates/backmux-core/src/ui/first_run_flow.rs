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
use std::thread::{self, JoinHandle};

use crossterm::event::{KeyEvent, KeyModifiers};
use crossterm::terminal;

use super::agent_cmd::resolve_launch_policy_and_sandbox;
use super::agent_pane_setup::PendingFirstRunSave;
use super::first_run::{FirstRun, FirstRunAction, FirstRunChoice};
use super::format_ui::sanitize_agent_text;
use super::handoff::run_signin_on_terminal;
use super::screen::entries_to_lines;
use super::setup::is_valid_agent_id;
use super::viewport::InlineTerminal;
use super::wakeup::WakeSender;
use super::{insert_lines, UiContext};
use crate::acp::harnesses::{find_harness, same_harness_or_id};
use crate::acp::probe::{
    default_sandbox_setup_cmd, discover_and_probe_sandboxed, probe_acp_command_with_sandbox,
    probe_timeout, sandbox_unavailable_hint, CancelPipe, DiscoveredHarness, DiscoveryReport,
    ProbeSandbox, SignInState,
};
use crate::acp::registry::{resolve_home_dir, validate_registry_env, AgentAvailability};
use crate::acp::registry_detect::find_on_path;
use crate::acp::server_sandbox::SandboxSpawnFn;

/// Background local harness discovery and parallel ACP sign-in probing.
pub struct PendingDiscovery {
    pub rx: Receiver<DiscoveryReport>,
    pub cancel: Arc<CancelPipe>,
    pub handle: Option<JoinHandle<()>>,
}

/// Non-blocking post-sign-in ACP verification running on a background thread.
pub struct PendingReprobe {
    pub harness: DiscoveredHarness,
    pub previous_screen: FirstRun,
    pub rx: Receiver<SignInState>,
    pub cancel: Arc<CancelPipe>,
    pub handle: Option<JoinHandle<()>>,
}

pub(super) fn build_probe_sandbox(home: &Path, spawner: Option<SandboxSpawnFn>) -> ProbeSandbox {
    let (policy_name, sandbox_mode) = resolve_launch_policy_and_sandbox(None, false);
    ProbeSandbox {
        home: home.to_path_buf(),
        policy_name,
        sandbox_mode,
        spawner,
        setup_cmd: default_sandbox_setup_cmd(),
    }
}

/// Spawns parallel local harness discovery and ACP sign-in probing on a
/// background thread, cancellable immediately via `CancelPipe`.
pub(super) fn spawn_discovery(
    cwd: PathBuf,
    store_dir: Option<PathBuf>,
    sandbox_spawn: Option<SandboxSpawnFn>,
    wake: Option<WakeSender>,
) -> io::Result<PendingDiscovery> {
    let home = resolve_home_dir().map_err(|e| io::Error::new(io::ErrorKind::InvalidInput, e))?;
    let sandbox = Some(build_probe_sandbox(&home, sandbox_spawn));
    let cancel = CancelPipe::new()?;
    let cancel_bg = Arc::clone(&cancel);
    let path_var = std::env::var("PATH").unwrap_or_default();
    let (tx, rx) = mpsc::channel();
    let handle = thread::spawn(move || {
        let report = discover_and_probe_sandboxed(
            &home,
            &path_var,
            &cwd,
            store_dir.as_deref(),
            sandbox,
            &cancel_bg,
        );
        if !cancel_bg.is_cancelled() {
            let _ = tx.send(report);
            if let Some(w) = wake {
                w.wake();
            }
        }
    });
    Ok(PendingDiscovery {
        rx,
        cancel,
        handle: Some(handle),
    })
}

/// Spawns a non-blocking, cancellable post-sign-in ACP re-probe honoring
/// `BACKMUX_ACP_PROBE_TIMEOUT_MS` and waking the UI via `WakeSender`.
pub(super) fn spawn_reprobe(
    harness: DiscoveredHarness,
    previous_screen: FirstRun,
    argv: Vec<String>,
    cwd: PathBuf,
    sandbox_spawn: Option<SandboxSpawnFn>,
    wake: Option<WakeSender>,
) -> io::Result<PendingReprobe> {
    let home = resolve_home_dir().map_err(|e| io::Error::new(io::ErrorKind::InvalidInput, e))?;
    let sandbox = build_probe_sandbox(&home, sandbox_spawn);
    let cancel = CancelPipe::new()?;
    let cancel_bg = Arc::clone(&cancel);
    let env = harness.probe_env.clone();
    let timeout = probe_timeout();
    let (tx, rx) = mpsc::channel();
    let handle = thread::spawn(move || {
        let state =
            probe_acp_command_with_sandbox(&argv, &env, &cwd, timeout, &cancel_bg, Some(&sandbox));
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
        handle: Some(handle),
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
    if ctx.setup.is_save_pending() {
        return Ok(Some(()));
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
        FirstRunAction::BrowseRegistry => {
            ctx.setup.cancel_discovery();
            ctx.setup.cancel_reprobe();
            ctx.setup.first_run = None;
            let entries = ctx.agent.command(&[]);
            insert_lines(terminal, ctx.history, entries_to_lines(&entries))?;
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
            ctx.setup.start_skip_save();
        }
        FirstRunAction::NoAgents => {
            ctx.setup.start_no_agents_save();
        }
        FirstRunAction::ConfirmStart {
            choice,
            default_policy,
            start_with_interface,
        } => match choice {
            FirstRunChoice::StartHarness(h) => {
                finish_start_harness(ctx, terminal, *h, default_policy, start_with_interface)?;
            }
            FirstRunChoice::InstallPopular { id, display_name } => {
                handle_install_popular(ctx, terminal, &id, &display_name, default_policy, start_with_interface)?;
            }
        },
        FirstRunAction::SignInHarness(h) => {
            run_sign_in(ctx, terminal, *h)?;
        }
    }
    Ok(Some(()))
}

fn pending_save_for(
    id: &str,
    harness_name: &str,
    display_name: &str,
    default_policy: String,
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
        default_policy: Some(default_policy),
        display_name: display_name.to_string(),
        start_with_interface,
    }
}

/// Starts `h` on `ctx.agent` and prints its startup notice.
pub(super) fn finish_start_harness(
    ctx: &mut UiContext<'_>,
    terminal: &mut InlineTerminal,
    h: DiscoveredHarness,
    default_policy: String,
    start_with_interface: bool,
) -> io::Result<()> {
    ctx.setup.cancel_discovery();
    ctx.setup.cancel_reprobe();
    ctx.setup.first_run = None;
    ctx.agent.set_launch_policy(Some(default_policy.clone()));
    let save = pending_save_for(&h.id, &h.harness_name, &h.display_name, default_policy, start_with_interface);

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

/// Resolves the terminal sign-in command per `docs/acp-interface.md` §8.1–8.2:
/// - For an ACP `terminal` authMethod, reruns the adapter's WHOLE `adapter_argv`
///   with the method's `args` appended after it (preserving interpreter/package
///   args like `node adapter.js` or `python -m ...`, and NEVER passing adapter
///   auth args to an unrelated CLI binary).
/// - Otherwise uses the built-in harness's own CLI program (`cli_path`, or
///   resolved on `PATH`) with its known `login_args`.
pub(super) fn resolve_login_command(h: &DiscoveredHarness) -> Option<LoginCommand> {
    if let SignInState::SignedOut { auth_methods } = &h.sign_in {
        for m in auth_methods {
            if m.kind == "terminal" {
                let env_map: BTreeMap<String, String> = m.env.iter().cloned().collect();
                if validate_registry_env(&env_map).is_ok() {
                    if let Some(argv) = h.adapter_argv.as_ref().filter(|a| !a.is_empty()) {
                        let prog = PathBuf::from(&argv[0]);
                        let mut args = argv[1..].to_vec();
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
            find_on_path(&path_var, spec.name)
        });
        if let Some(cli) = cli {
            let args: Vec<String> = spec.login_args.iter().map(|s| (*s).to_string()).collect();
            return Some((cli, args, Vec::new()));
        }
    }
    None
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
    terminal.capture_mouse(false)?;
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
    ready.sign_in = SignInState::NeedsAdapter;
    ctx.setup.ask_start_with_harness(ready);
    Ok(())
}

fn handle_install_popular(
    ctx: &mut UiContext<'_>,
    terminal: &mut InlineTerminal,
    id: &str,
    display_name: &str,
    default_policy: String,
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

    ctx.agent.set_launch_policy(Some(default_policy.clone()));
    let save = pending_save_for(id, id, display_name, default_policy.clone(), start_with_interface);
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
            let save = pending_save_for(&entry.agent.id, id, display_name, default_policy, start_with_interface);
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
            let save = pending_save_for(&entry.agent.id, id, display_name, default_policy, start_with_interface);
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
        SignInState::NotChecked => format!("Backmux did not check sign-in for {name}."),
        SignInState::NeedsAdapter => {
            format!("{name} needs its adapter downloaded before sign-in can be checked.")
        }
        SignInState::SandboxUnavailable { reason, setup_cmd } => {
            format!(
                "{} ({name}). Press Esc to skip.",
                sanitize_agent_text(&sandbox_unavailable_hint(reason, setup_cmd))
            )
        }
        SignInState::SandboxFailed(reason) => {
            let clean = sanitize_agent_text(reason).trim().to_string();
            if clean.is_empty() {
                format!("Sandbox failed for {name}. Press Esc to skip.")
            } else {
                format!("Sandbox failed for {name}: {clean}. Press Esc to skip.")
            }
        }
        SignInState::SignedIn => format!("{name} is signed in."),
        SignInState::NotRequired => format!("{name} does not require sign-in."),
        SignInState::SessionReady => format!("{name} opened a session without confirming sign-in."),
    }
}
