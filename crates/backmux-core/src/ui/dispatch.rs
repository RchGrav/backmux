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

pub(super) fn submit_input(
    ctx: &mut UiContext<'_>,
    terminal: &mut InlineTerminal,
) -> io::Result<bool> {
    submit_input_with(ctx, terminal, false)
}

pub(super) fn submit_input_with(
    ctx: &mut UiContext<'_>,
    terminal: &mut InlineTerminal,
    force_backmux: bool,
) -> io::Result<bool> {
    ctx.menu.close();
    ctx.complete.close();
    if let Some(submitted) = ctx.input.submit() {
        if let Some(store) = ctx.store_dir {
            let _ = history::save_folder_history(store, ctx.cwd, ctx.input.history());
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
        let trimmed = submitted.trim();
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
        match handle_submission(
            &submitted,
            ctx.cwd,
            attached,
            ctx.menu.harness_commands(),
            force_backmux,
            ctx.term_width,
        ) {
            CommandAction::Exit => return Ok(true),
            CommandAction::Append(entries) => {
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
        "No changes in this session yet.".into(),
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
            let entries = super::exec::run_backmux_cli(&echo, &cmd, &args, ctx.cwd, ctx.term_width);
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
