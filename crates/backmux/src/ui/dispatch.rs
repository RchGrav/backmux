//! Input submission dispatch, diff panel toggling, and terminal command
//! handoff for `backmux interface`.

use std::io;

use crossterm::terminal;

use super::commands::{handle_submission, CommandAction, TranscriptEntry};
use super::handoff;
use super::history;
use super::setup::UiSettings;
use super::viewport::InlineTerminal;
use super::wizard_flow::agents_off_reply;
use super::{print_entries, print_session, UiContext};
use crate::acp::registry::resolve_home_dir;

/// Enter and Ctrl-Enter share one persistence path. A storage failure
/// leaves the prompt available in this window and does not block submission.
pub(super) fn submit_prompt(ctx: &mut UiContext<'_>) -> Option<String> {
    let submitted = ctx.input.submit()?;
    if let Some(store) = ctx.store_dir {
        if history::save_folder_history(store, ctx.cwd, std::slice::from_ref(&submitted)).is_err() {
            ctx.exit_confirm.set_notice("Could not save prompt history");
        }
    }
    Some(submitted)
}

pub(super) fn submit_input(
    ctx: &mut UiContext<'_>,
    terminal: &mut InlineTerminal,
) -> io::Result<bool> {
    submit_input_with(ctx, terminal, None)
}

pub(super) fn submit_input_with(
    ctx: &mut UiContext<'_>,
    terminal: &mut InlineTerminal,
    selected: Option<&super::menu::MenuItem>,
) -> io::Result<bool> {
    let force_backmux = selected.is_some_and(|item| !item.is_harness);
    ctx.menu.close();
    ctx.complete.close();
    if let Some(submitted) = submit_prompt(ctx) {
        let trimmed = submitted.trim();
        if trimmed.eq_ignore_ascii_case("help") {
            return show_help(ctx, terminal, super::commands::build_help_entries());
        }
        if let Some(entries) = ctx
            .status
            .agents_off
            .then(|| agents_off_reply(&submitted))
            .flatten()
        {
            print_entries(terminal, ctx.history, ctx.last_was_sep, &entries)?;
            return Ok(false);
        }
        let is_plain = !force_backmux
            && !trimmed.starts_with('/')
            && !trimmed.starts_with('!')
            && !trimmed.starts_with('.');
        if !ctx.agent.is_attached() && is_plain {
            if let Ok(home) = resolve_home_dir() {
                if let Some(default_id) = UiSettings::load(&home).default_agent {
                    let entries = ctx.agent.prompt_with_default(&default_id, submitted.trim_end());
                    print_session(terminal, ctx.history, ctx.last_was_sep, &entries)?;
                    if let Some(restored) = ctx.agent.take_restored_input() {
                        if ctx.input.is_empty() {
                            ctx.input.set_text(&restored);
                        }
                    }
                    return Ok(false);
                }
            }
        }
        let attached = ctx
            .agent
            .is_attached()
            .then_some(ctx.status.agent.as_ref())
            .flatten();
        let action = if selected.is_some_and(|item| item.is_harness) {
            CommandAction::Prompt(submitted.clone())
        } else {
            handle_submission(
                &submitted,
                ctx.cwd,
                attached,
                ctx.menu.harness_commands(),
                force_backmux,
                super::screen::transcript_width(ctx.term_width),
            )
        };
        match action {
            CommandAction::Exit => return Ok(true),
            CommandAction::Append(entries) => {
                if matches!(trimmed.split_whitespace().next(), Some("/help" | ".help")) {
                    return show_help(ctx, terminal, entries);
                }
                print_entries(terminal, ctx.history, ctx.last_was_sep, &entries)?;
            }
            CommandAction::Application { input, args } => {
                let mut entries = vec![TranscriptEntry::UserMessage(input)];
                if let Err(message) = ctx.agent.run_application(args) {
                    entries.push(TranscriptEntry::Notice(message));
                }
                print_entries(terminal, ctx.history, ctx.last_was_sep, &entries)?;
            }
            CommandAction::RunInTerminal { input, cmd, args } => {
                run_in_terminal(ctx, terminal, input, &cmd, &args)?;
            }
            CommandAction::Wizard(input) => {
                print_entries(
                    terminal,
                    ctx.history,
                    ctx.last_was_sep,
                    &[TranscriptEntry::UserMessage(input)],
                )?;
                ctx.setup.open_wizard();
            }
            CommandAction::Agent { input, args } => {
                let mut entries = vec![TranscriptEntry::UserMessage(input)];
                entries.extend(ctx.agent.command(&args));
                print_entries(terminal, ctx.history, ctx.last_was_sep, &entries)?;
                if let Some(restored) = ctx.agent.take_restored_input() {
                    if ctx.input.is_empty() {
                        ctx.input.set_text(&restored);
                    }
                }
            }
            CommandAction::Context(input) => {
                let mut entries = vec![TranscriptEntry::UserMessage(input)];
                if let Some((session, _)) = &ctx.agent.attached {
                    entries.extend(session.usage.describe().lines().map(|s| TranscriptEntry::Plain(s.into())));
                    let harness = super::format_ui::sanitize_agent_text(session.display_name());
                    if let Some(route) = session.route() {
                        let kind = if route.offline { "Proxy (offline simulation)" } else { "Proxy via Backmux gateway" };
                        entries.push(TranscriptEntry::Plain(format!(
                            "{kind} · {harness} · {} · {}", route.provider, route.model
                        )));
                        let key_info = if route.offline {
                            "offline simulation (no upstream key)".to_string()
                        } else {
                            let resolved = ctx
                                .agent
                                .store
                                .as_deref()
                                .and_then(|s| crate::bmux::providers::Endpoint::get(s, &route.provider).ok())
                                .map(|ep| route.credential_for(&ep).map(str::to_owned));
                            match resolved {
                                Some(Some(name)) => format!("key in vault '{name}'"),
                                Some(None) => "keyless endpoint".to_string(),
                                None => match route.credential.as_deref() {
                                    Some(name) => format!("key in vault '{name}'"),
                                    None => "endpoint credential".to_string(),
                                },
                            }
                        };
                        entries.push(TranscriptEntry::Dim(format!(
                            "Mechanism: {} · Broker {} ({key_info})",
                            crate::bmux::gateway::harness::method(&session.target.harness),
                            session.target.broker_id
                        )));
                        entries.extend(session.gateway_usage().into_iter().map(TranscriptEntry::Plain));
                        entries.push(TranscriptEntry::Dim("Usage history · /agent list, then u".into()));
                    } else {
                        entries.push(TranscriptEntry::Plain(format!(
                            "Agent settings (own sign-in or API key, no Backmux proxy) · {harness}"
                        )));
                    }
                } else {
                    entries.push(TranscriptEntry::Notice("No agent is attached. Use /agent to choose one.".into()));
                }
                print_entries(terminal, ctx.history, ctx.last_was_sep, &entries)?;
            }
            CommandAction::Model { input, args } => {
                let mut entries = vec![TranscriptEntry::UserMessage(input)];
                entries.extend(ctx.agent.category_option_command("model", "model", &args));
                print_entries(terminal, ctx.history, ctx.last_was_sep, &entries)?;
            }
            CommandAction::Mode { input, args } => {
                let mut entries = vec![TranscriptEntry::UserMessage(input)];
                entries.extend(ctx.agent.category_option_command("mode", "mode", &args));
                print_entries(terminal, ctx.history, ctx.last_was_sep, &entries)?;
            }
            CommandAction::Activity { input, args } => {
                let mut entries = vec![TranscriptEntry::UserMessage(input)];
                entries.extend(ctx.agent.with_session(|s|s.activity_command(&args)));
                print_entries(terminal, ctx.history, ctx.last_was_sep, &entries)?;
            }
            CommandAction::Options { input, args } => {
                let mut entries = vec![TranscriptEntry::UserMessage(input)];
                entries.extend(ctx.agent.options_command(&args));
                print_entries(terminal, ctx.history, ctx.last_was_sep, &entries)?;
            }
            CommandAction::Permissions { input, args } => {
                let mut entries = vec![TranscriptEntry::UserMessage(input)];
                entries.extend(ctx.agent.permissions_command(&args));
                print_entries(terminal, ctx.history, ctx.last_was_sep, &entries)?;
            }
            CommandAction::Prompt(text) => {
                let entries = ctx.agent.prompt(&text);
                print_session(terminal, ctx.history, ctx.last_was_sep, &entries)?;
                if let Some(restored) = ctx.agent.take_restored_input() {
                    if ctx.input.is_empty() {
                        ctx.input.set_text(&restored);
                    }
                }
            }
            CommandAction::View(args) => {
                let target = match args.first().map(String::as_str).filter(|_| args.len() == 1) {
                    Some("on") => ctx.agent.attached.as_ref().filter(|(s, _)| s.controlling())
                        .map(|(s, _)| s.broker_id().to_string()),
                    Some("off") => Some("off".to_string()),
                    _ => None,
                };
                let entries = if let Some(id) = target {
                    super::exec::run_backmux_cli(trimmed, "send",
                        &["--mux".into(), "--share".into(), id], ctx.cwd, super::screen::transcript_width(ctx.term_width))
                } else {
                    super::help_topics::build_topic_help(trimmed, &["view".into()], ctx.cwd, super::screen::transcript_width(ctx.term_width))
                };
                print_entries(terminal, ctx.history, ctx.last_was_sep, &entries)?;
            }
            CommandAction::Changes => ctx.agent.list_changes(),
            CommandAction::Diff(input) => {
                let entries = toggle_diff(ctx);
                if !entries.is_empty() {
                    let mut all = vec![TranscriptEntry::UserMessage(input)];
                    all.extend(entries);
                    print_entries(terminal, ctx.history, ctx.last_was_sep, &all)?;
                }
            }
            CommandAction::Clear(input) => {
                let mut entries = vec![TranscriptEntry::UserMessage(input)];
                entries.extend(ctx.agent.clear_session());
                print_entries(terminal, ctx.history, ctx.last_was_sep, &entries)?;
            }
            CommandAction::History {input,query} => {
                let mut entries=vec![TranscriptEntry::UserMessage(input)];
                entries.extend(ctx.agent.history_task(Some(query),None,None));
                print_entries(terminal,ctx.history,ctx.last_was_sep,&entries)?;
            }
            CommandAction::Resume { input, args } => {
                let mut entries = vec![TranscriptEntry::UserMessage(input)];
                entries.extend(ctx.agent.resume_command(&args));
                print_entries(terminal, ctx.history, ctx.last_was_sep, &entries)?;
            }
            CommandAction::Rename { input, args } => {
                let mut entries = vec![TranscriptEntry::UserMessage(input)];
                entries.extend(ctx.agent.rename_command(&args));
                print_entries(terminal, ctx.history, ctx.last_was_sep, &entries)?;
            }
            CommandAction::PickTarget { input, cmd } => {
                let mut entries = vec![TranscriptEntry::UserMessage(input)];
                entries.extend(ctx.agent.open_target_picker(&cmd));
                print_entries(terminal, ctx.history, ctx.last_was_sep, &entries)?;
            }
        }
    }
    Ok(false)
}

/// Ctrl-G or `/diff`: opens or closes the diff panel. Returns the notice to
/// print when the session changed no file.
pub(super) fn toggle_diff(ctx: &mut UiContext<'_>) -> Vec<TranscriptEntry> {
    if ctx.diff.is_open() {
        ctx.diff.close();
        return Vec::new();
    }
    let opened = ctx.agent.diffs().is_some_and(|d| ctx.diff.open(d));
    if opened {
        ctx.menu.close();
        ctx.complete.close();
        return Vec::new();
    }
    vec![TranscriptEntry::Notice(
        "No changes in this session yet. Use /changes to review other agents.".into(),
    )]
}

/// Echoes `input`, runs `backmux <cmd> <args>` on the real terminal, and
/// restores the bottom-pinned viewport below its output.
pub(super) fn run_in_terminal(
    ctx: &mut UiContext<'_>,
    terminal: &mut InlineTerminal,
    input: String,
    cmd: &str,
    args: &[String],
) -> io::Result<()> {
    print_entries(
        terminal,
        ctx.history,
        ctx.last_was_sep,
        &[TranscriptEntry::UserMessage(input)],
    )?;
    let height = terminal.get_frame().area().height;
    terminal.capture_mouse(false)?;
    let entries = handoff::run_on_terminal(terminal.inner_mut(), cmd, args, ctx.cwd)?;
    let (term_w, term_h) = terminal::size()?;
    terminal.replace_stdout(height, term_w, term_h)?;
    print_entries(terminal, ctx.history, ctx.last_was_sep, &entries)
}

pub(super) fn handle_target_picker_key(
    key: crossterm::event::KeyEvent,
    ctx: &mut UiContext<'_>,
    terminal: &mut InlineTerminal,
) -> io::Result<()> {
    use crossterm::event::{KeyCode, KeyModifiers};
    ctx.exit_confirm.clear();
    let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
    let alt = key.modifiers.contains(KeyModifiers::ALT);
    let stop = ctrl && matches!(key.code, KeyCode::Char('c') | KeyCode::Char('d'));
    if (ctrl || alt) && !stop {
        return Ok(());
    }
    if let super::target_picker::TargetAction::Run { cmd, target, needs_tty } =
        ctx.agent.target_picker_key(if stop { KeyCode::Esc } else { key.code })
    {
        let echo = format!("/{cmd} {target}");
        let args = vec![target];
        if needs_tty {
            run_in_terminal(ctx, terminal, echo, &cmd, &args)?;
        } else {
            let entries = super::exec::run_backmux_cli(&echo, &cmd, &args, ctx.cwd, super::screen::transcript_width(ctx.term_width));
            print_entries(terminal, ctx.history, ctx.last_was_sep, &entries)?;
        }
    }
    Ok(())
}

pub(super) fn handle_reverse_search_key(
    key: crossterm::event::KeyEvent,
    ctx: &mut UiContext<'_>,
    terminal: &mut InlineTerminal,
) -> io::Result<bool> {
    use super::reverse_search::SearchAction;
    ctx.exit_confirm.clear();
    match ctx.reverse_search.handle_key(key, ctx.input.history()) {
        SearchAction::Stay => {}
        SearchAction::AcceptAndRun(Some(text)) => {
            ctx.input.set_text(&text);
            return submit_input(ctx, terminal);
        }
        SearchAction::AcceptAndRun(None) => {}
        SearchAction::AcceptToInput(Some(text)) => {
            ctx.input.set_text(&text);
            super::sync_popups(ctx);
        }
        SearchAction::AcceptToInput(None) => {}
        SearchAction::Cancel { saved_text, saved_cursor: (r, c) } => {
            ctx.input.restore_text_and_cursor(&saved_text, r, c);
            super::sync_popups(ctx);
        }
    }
    Ok(false)
}

fn show_help(
    ctx: &mut UiContext<'_>,
    terminal: &mut InlineTerminal,
    entries: Vec<TranscriptEntry>,
) -> io::Result<bool> {
    let first = ctx.history.len();
    ctx.history.extend(super::screen::render_entries(&entries, true, ctx.last_was_sep));
    terminal.show_help(ctx.history, first)?;
    Ok(false)
}
