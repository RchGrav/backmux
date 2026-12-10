//! Key and paste handling for the interface: modal overlays first (diff panel,
//! setup wizard, install prompt, agent picker), then non-blocking popups
//! (`@` file completion, `/` command menu), then `Alt+1`..`Alt+9` permission
//! choices, then agent shortcuts, then wrapped multi-line input editing.
//!
//! Permission requests never trap or block input focus: typing, `Enter`, and
//! `Esc` stay with the input box, and only `Alt+1`..`Alt+9` answers a request.

use std::io;

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

use super::commands::{handle_submission, CommandAction, TranscriptEntry};
use super::permission::PermKey;
use super::viewport::InlineTerminal;
use super::wizard_flow::{agents_off_reply, handle_setup_key};
use super::{print_entries, print_session, run_in_terminal, sync_popups, UiContext};

/// Processes a bracketed paste event (`Event::Paste`).
pub(super) fn handle_paste_event(text: &str, ctx: &mut UiContext<'_>) {
    if ctx.diff.is_open()
        || ctx.agent.is_transcript_open()
        || ctx.setup.offer
        || ctx.setup.wizard.is_some()
        || ctx.agent.install_prompt().is_some()
        || ctx.agent.picker().is_some()
        || ctx.agent.config_picker().is_some()
    {
        return;
    }
    ctx.input.insert_str(text);
    sync_popups(ctx);
}

/// Processes a single key event. Returns `Ok(true)` when the interface should exit.
pub(super) fn handle_key_event(
    key: KeyEvent,
    ctx: &mut UiContext<'_>,
    terminal: &mut InlineTerminal,
) -> io::Result<bool> {
    let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
    let shift = key.modifiers.contains(KeyModifiers::SHIFT);
    let alt = key.modifiers.contains(KeyModifiers::ALT);

    // Ctrl-Space belongs to Backmux's pane prefix; never intercept it here.
    if (ctrl && key.code == KeyCode::Char(' ')) || key.code == KeyCode::Null {
        return Ok(false);
    }

    // The diff panel takes every key while it is open.
    if ctx.diff.is_open() {
        match ctx.agent.diffs() {
            Some(files) => ctx.diff.key(key, files),
            None => ctx.diff.close(),
        }
        return Ok(false);
    }

    // The Ctrl-O detailed transcript view takes navigation and close keys while open.
    if ctx.agent.is_transcript_open() {
        let max_rows = usize::from(ctx.term_height.saturating_sub(4)).max(1);
        ctx.agent.transcript_key(key, ctx.term_width, max_rows);
        return Ok(false);
    }

    // The first-run offer and the wizard take keys while they are open.
    if handle_setup_key(key, ctx, terminal)?.is_some() {
        return Ok(false);
    }

    // The unverified-install confirmation prompt takes every key while open.
    if ctx.agent.install_prompt().is_some() {
        let entries = ctx.agent.install_prompt_key(key.code);
        print_entries(terminal, ctx.history, ctx.last_was_sep, &entries)?;
        return Ok(false);
    }

    // The /agent registry selector takes every key while open.
    if ctx.agent.picker().is_some() {
        let entries = ctx.agent.picker_key(key.code);
        print_entries(terminal, ctx.history, ctx.last_was_sep, &entries)?;
        return Ok(false);
    }

    // The /model, /mode, /options, or /permissions picker takes every key while open.
    if ctx.agent.config_picker().is_some() {
        let entries = ctx.agent.config_picker_key(key.code);
        print_entries(terminal, ctx.history, ctx.last_was_sep, &entries)?;
        return Ok(false);
    }

    // Intercept non-blocking popup navigation/acceptance/dismissal before input
    // or agent keys so Esc/Enter closing a menu never leaks into anything else.
    if ctx.complete.is_open() {
        match key.code {
            KeyCode::Up => {
                ctx.complete.select_prev();
                return Ok(false);
            }
            KeyCode::Down => {
                ctx.complete.select_next();
                return Ok(false);
            }
            KeyCode::Tab => {
                if let Some((start, end, path)) = ctx.complete.accept_selection() {
                    ctx.input.replace_range_on_current_line(start, end, &path);
                    ctx.complete.close();
                    sync_popups(ctx);
                }
                return Ok(false);
            }
            KeyCode::Enter if !alt && !ctrl && !shift => {
                if let Some((start, end, path)) = ctx.complete.accept_selection() {
                    ctx.input.replace_range_on_current_line(start, end, &path);
                    ctx.complete.close();
                    sync_popups(ctx);
                    return Ok(false);
                }
            }
            KeyCode::Esc => {
                ctx.complete.dismiss(ctx.input.cursor().0);
                ctx.input.reset_esc();
                return Ok(false);
            }
            _ => {}
        }
    } else if ctx.menu.is_open() {
        match key.code {
            KeyCode::Up => {
                ctx.menu.select_prev();
                return Ok(false);
            }
            KeyCode::Down => {
                ctx.menu.select_next();
                return Ok(false);
            }
            KeyCode::Tab => {
                if let Some(item) = ctx.menu.selected_item().cloned() {
                    ctx.input.set_text(&item.completion_text());
                    ctx.menu.dismiss();
                    sync_popups(ctx);
                }
                return Ok(false);
            }
            KeyCode::Enter if !alt && !ctrl && !shift && ctx.menu.enter_takes_selection() => {
                if let Some(item) = ctx.menu.selected_item().cloned() {
                    if item.requires_args {
                        ctx.input.set_text(&item.completion_text());
                        ctx.menu.close();
                        sync_popups(ctx);
                        return Ok(false);
                    }
                    ctx.input.set_text(&item.slash_name);
                    return submit_input_with(ctx, terminal, !item.is_harness);
                }
            }
            KeyCode::Esc => {
                ctx.menu.dismiss();
                ctx.input.reset_esc();
                return Ok(false);
            }
            _ => {}
        }
    }

    // Alt+1 through Alt+9 answer an open permission request without blocking
    // the input box. Plain digits, Enter, and Esc never answer a permission.
    if alt && !ctrl && ctx.agent.permission_open() {
        if let KeyCode::Char(c @ '1'..='9') = key.code {
            let entries = ctx
                .agent
                .permission_key(PermKey::Number(c as usize - '0' as usize));
            print_session(terminal, ctx.history, ctx.last_was_sep, &entries)?;
            return Ok(false);
        }
    }

    if let Some(entries) = agent_key(key, ctx) {
        print_session(terminal, ctx.history, ctx.last_was_sep, &entries)?;
        return Ok(false);
    }

    let inner_width = usize::from(ctx.term_width).saturating_sub(2).max(1);
    match key.code {
        KeyCode::Char('d') if ctrl => {
            if ctx.input.is_empty() {
                return Ok(true);
            }
        }
        KeyCode::Char('c') if ctrl => {
            if ctx.input.is_empty() {
                return Ok(true);
            }
            ctx.input.clear();
            sync_popups(ctx);
        }
        KeyCode::Char('j') if ctrl => {
            ctx.input.insert_newline();
            sync_popups(ctx);
        }
        KeyCode::Enter if shift => {
            ctx.input.insert_newline();
            sync_popups(ctx);
        }
        KeyCode::Enter if !alt && !ctrl => {
            return submit_input(ctx, terminal);
        }
        KeyCode::Esc => {
            if alt {
                // Back-to-back ESC bytes (`\x1b\x1b`) in one read are parsed by crossterm as Alt+Esc.
                if !ctx.input.is_empty() {
                    ctx.input.clear();
                    sync_popups(ctx);
                }
            } else if ctx.input.press_esc() {
                sync_popups(ctx);
            }
        }
        KeyCode::Backspace => {
            ctx.input.backspace();
            sync_popups(ctx);
        }
        KeyCode::Delete => {
            ctx.input.delete();
            sync_popups(ctx);
        }
        KeyCode::Left => {
            ctx.input.move_left();
            sync_popups(ctx);
        }
        KeyCode::Right => {
            ctx.input.move_right();
            sync_popups(ctx);
        }
        KeyCode::Home => {
            ctx.input.move_home();
            sync_popups(ctx);
        }
        KeyCode::End => {
            ctx.input.move_end();
            sync_popups(ctx);
        }
        KeyCode::Char('a') if ctrl => {
            ctx.input.move_home();
            sync_popups(ctx);
        }
        KeyCode::Char('e') if ctrl => {
            ctx.input.move_end();
            sync_popups(ctx);
        }
        KeyCode::Char('u') if ctrl => {
            ctx.input.clear();
            sync_popups(ctx);
        }
        KeyCode::Up => {
            ctx.input.move_up_wrapped(inner_width);
            sync_popups(ctx);
        }
        KeyCode::Down => {
            ctx.input.move_down_wrapped(inner_width);
            sync_popups(ctx);
        }
        KeyCode::Char(c) if !ctrl && !alt => {
            ctx.input.insert_char(c);
            sync_popups(ctx);
        }
        _ => {}
    }
    Ok(false)
}

/// The agent's keys. `None` when the key is not one of them here, so it
/// keeps its input-editing meaning.
fn agent_key(
    key: KeyEvent,
    ctx: &mut UiContext<'_>,
) -> Option<Vec<super::commands::TranscriptEntry>> {
    let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
    let alt = key.modifiers.contains(KeyModifiers::ALT);
    match key.code {
        KeyCode::Esc => {
            if ctx.agent.close_panel() {
                return Some(Vec::new());
            }
            // Esc never answers or cancels an open permission request.
            if alt || ctx.agent.permission_open() {
                return None;
            }
            ctx.agent.cancel()
        }
        KeyCode::Char('g') if ctrl => Some(toggle_diff(ctx)),
        KeyCode::Char('o') if ctrl && ctx.agent.is_attached() => Some(ctx.agent.toggle_transcript()),
        KeyCode::Char('t') if ctrl && ctx.agent.is_attached() => Some(ctx.agent.take_control()),
        KeyCode::BackTab if ctx.agent.is_attached() => Some(ctx.agent.cycle_mode()),
        _ => None,
    }
}

fn submit_input(ctx: &mut UiContext<'_>, terminal: &mut InlineTerminal) -> io::Result<bool> {
    submit_input_with(ctx, terminal, false)
}

fn submit_input_with(
    ctx: &mut UiContext<'_>,
    terminal: &mut InlineTerminal,
    force_backmux: bool,
) -> io::Result<bool> {
    ctx.menu.close();
    ctx.complete.close();
    if let Some(submitted) = ctx.input.submit() {
        if let Some(entries) = ctx
            .status
            .agents_off
            .then(|| agents_off_reply(&submitted))
            .flatten()
        {
            print_entries(terminal, ctx.history, ctx.last_was_sep, &entries)?;
            return Ok(false);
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
                ctx.setup.open_wizard(false);
            }
            CommandAction::Agent { input, args } => {
                let mut entries = vec![TranscriptEntry::UserMessage(input)];
                entries.extend(ctx.agent.command(&args));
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
        }
    }
    Ok(false)
}

/// Ctrl-G or `/diff`: opens or closes the diff panel. Returns the notice to
/// print when the session changed no file.
fn toggle_diff(ctx: &mut UiContext<'_>) -> Vec<TranscriptEntry> {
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
