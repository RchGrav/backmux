//! Key and paste handling for the interface: modal overlays first (diff panel,
//! setup wizard, install prompt, agent/config/resume pickers, reverse history
//! search, shortcuts panel), then non-blocking popups (`@` file completion,
//! `/` command menu), then `Alt+1`..`Alt+9` permission choices, then agent
//! shortcuts, then full readline multi-line input editing.
//!
//! Permission requests never trap or block input focus: typing, `Enter`, and
//! `Esc` stay with the input box, and only `Alt+1`..`Alt+9` answers a request.

use std::io;

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

use super::input_edit::StashOutcome;
use super::permission::PermKey;
use super::suspend;
use super::viewport::InlineTerminal;
use super::wizard_flow::handle_setup_key;
use super::{
    print_entries, print_session, submit_input, submit_input_with, sync_popups, toggle_diff,
    UiContext,
};

fn nav_code(key: KeyEvent) -> KeyCode {
    let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
    let alt = key.modifiers.contains(KeyModifiers::ALT);
    if ctrl && !alt {
        match key.code {
            KeyCode::Char('p') => return KeyCode::Up,
            KeyCode::Char('n') => return KeyCode::Down,
            _ => {}
        }
    }
    key.code
}

// Return to the prompt without applying the highlighted choice. Resume
// filters and folder fields have their own text input.
fn dismiss_for_edit(ctx: &mut UiContext<'_>) {
    if ctx.agent.access_picker().is_some() {
        ctx.agent.access_key(KeyCode::Esc);
    }
    if ctx.agent.picker().is_some() {
        ctx.agent.picker = None;
        ctx.agent.pending_first_run_save = None;
    }
    ctx.agent.config_picker = None;
    ctx.agent.target_picker = None;
}

/// Processes a bracketed paste event (`Event::Paste`).
pub(super) fn handle_paste_event(text: &str, ctx: &mut UiContext<'_>) {
    if ctx.agent.picker.as_mut().is_some_and(|p|p.browser.key_paste(text)) {
        return;
    }
    if ctx.agent.access_picker().is_some_and(|p| p.editing_folder()) {
        ctx.agent.access_paste(text);
        return;
    }
    if ctx.agent.is_transcript_open()
        || ctx.setup.first_run.is_some()
        || ctx.setup.wizard.is_some()
        || ctx.agent.install_prompt().is_some()
        || ctx.agent.resume_picker().is_some()
        || ctx.reverse_search.is_active()
    {
        return;
    }
    ctx.diff.close();
    ctx.agent.changes = Default::default();
    dismiss_for_edit(ctx);
    ctx.shortcuts.close();
    ctx.exit_confirm.clear();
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

    if ctx.agent.picker().is_some_and(|p|p.browser.key_page()) {
        if !alt && !ctrl {
            let entries = ctx.agent.picker_key(key.code);
            print_entries(terminal, ctx.history, ctx.last_was_sep, &entries)?;
        }
        return Ok(false);
    }
    // Ctrl-Space belongs to Backmux's pane prefix; never intercept it here.
    if (ctrl && key.code == KeyCode::Char(' ')) || key.code == KeyCode::Null {
        return Ok(false);
    }

    // Keep the first character when returning to the prompt from review.
    if let KeyCode::Char(c) = key.code {
        if !ctrl && !alt && (ctx.agent.changes.listing()
            || (ctx.diff.is_open() && !"badjkgGwnp".contains(c)))
        {
            ctx.diff.close();
            ctx.agent.changes = Default::default();
        }
    }
    if ctx.agent.changes_key(key) {
        return Ok(false);
    }
    if ctx.diff.is_open() && key.code == KeyCode::Backspace {
        ctx.diff.close();
        ctx.agent.list_changes();
        return Ok(false);
    }
    if ctx.diff.is_open() {
        match ctx.agent.diffs() {
            Some(files) => ctx.diff.key(key, files),
            None => ctx.diff.close(),
        }
        if !ctx.diff.is_open() { ctx.agent.changes.snapshot = None; }
        return Ok(false);
    }

    // The Ctrl-O detailed transcript view takes navigation and close keys while open.
    if ctx.agent.is_transcript_open() {
        let max_rows = usize::from(ctx.term_height.saturating_sub(4)).max(1);
        ctx.agent.transcript_key(key, ctx.term_width, max_rows);
        return Ok(false);
    }

    // First-run setup and `/wizard` take keys while open.
    if handle_setup_key(key, ctx, terminal)?.is_some() {
        return Ok(false);
    }

    // The unverified-install confirmation prompt takes every key while open.
    if ctx.agent.install_prompt().is_some() {
        let entries = ctx.agent.install_prompt_key(key.code);
        print_entries(terminal, ctx.history, ctx.last_was_sep, &entries)?;
        return Ok(false);
    }

    if let Some(picker) = ctx.agent.access_picker() {
        if !picker.editing_folder() && !ctrl && !alt {
            match key.code {
                KeyCode::Tab => {
                    dismiss_for_edit(ctx);
                    return Ok(false);
                }
                KeyCode::Char('j' | 'k' | '?' | 'f' | 'x' | 'd') => {}
                KeyCode::Char(c) if !c.is_control() => dismiss_for_edit(ctx),
                _ => {}
            }
        }
    } else if let KeyCode::Char(c) = key.code {
        let navigation = matches!(c, 'j' | 'k')
            && (ctx.agent.config_picker().is_some() || ctx.agent.target_picker().is_some());
        let browser_key = ctx.agent.picker().is_some_and(|p| p.browser.captures(c));
        if !ctrl && !alt && !c.is_control() && !navigation && !browser_key {
            dismiss_for_edit(ctx);
        }
    }
    // Navigation and confirmation stay with the open selector.
    if ctx.agent.picker().is_some() {
        let entries = ctx.agent.picker_key(nav_code(key));
        print_entries(terminal, ctx.history, ctx.last_was_sep, &entries)?;
        return Ok(false);
    }

    if ctx.agent.config_picker().is_some() {
        ctx.exit_confirm.clear();
        let entries = ctx.agent.config_picker_key(nav_code(key));
        print_entries(terminal, ctx.history, ctx.last_was_sep, &entries)?;
        return Ok(false);
    }

    // Folder entry and access shortcuts stay with the access screen.
    if ctx.agent.access_picker().is_some() {
        ctx.exit_confirm.clear();
        let stop = ctrl && matches!(key.code, KeyCode::Char('c') | KeyCode::Char('d'));
        if (ctrl || alt) && !stop {
            return Ok(false);
        }
        let entries = ctx.agent.access_key(if stop { KeyCode::Esc } else { key.code });
        print_entries(terminal, ctx.history, ctx.last_was_sep, &entries)?;
        return Ok(false);
    }

    if ctx.agent.target_picker().is_some() {
        super::dispatch::handle_target_picker_key(key, ctx, terminal)?;
        return Ok(false);
    }

    // The /resume session picker takes every key while open.
    if ctx.agent.resume_picker().is_some() {
        ctx.exit_confirm.clear();
        let mapped = if ctrl && !alt && matches!(key.code, KeyCode::Char('p' | 'n')) {
            KeyEvent::new(nav_code(key), KeyModifiers::NONE)
        } else {
            key
        };
        let entries = ctx.agent.resume_picker_key(mapped);
        print_entries(terminal, ctx.history, ctx.last_was_sep, &entries)?;
        return Ok(false);
    }

    // Ctrl-R incremental reverse history search takes keys while active.
    if ctx.reverse_search.is_active() {
        return super::dispatch::handle_reverse_search_key(key, ctx, terminal);
    }

    // `?` shortcuts panel closes on `?`, `Esc`, `Ctrl-C`, or closes and falls through.
    if ctx.shortcuts.is_open() && ctx.shortcuts.handle_key(key) {
        return Ok(false);
    }

    // Intercept non-blocking popup navigation/acceptance/dismissal before input
    // or agent keys so Esc/Enter closing a menu never leaks into anything else.
    if ctx.complete.is_open() {
        match nav_code(key) {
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
        match nav_code(key) {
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
                    if item.requires_args
                        && super::target_picker::target_picker_filter(&item.name).is_none()
                    {
                        let hint = format!("Usage: {} {}. See /help {}.", item.slash_name, item.usage, item.name);
                        print_entries(terminal, ctx.history, ctx.last_was_sep,
                            &[super::commands::TranscriptEntry::Notice(hint)])?;
                        ctx.input.set_text(&item.completion_text());
                        ctx.menu.close();
                        sync_popups(ctx);
                        return Ok(false);
                    }
                    ctx.input.set_text(&item.slash_name);
                    return submit_input_with(ctx, terminal, Some(&item));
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
        if let KeyCode::Char(c @ '0'..='9') = key.code {
            let entries = ctx
                .agent
                .permission_key(PermKey::Number(c as usize - '0' as usize));
            print_session(terminal, ctx.history, ctx.last_was_sep, &entries)?;
            return Ok(false);
        }
    }

    if let Some(entries) = agent_key(key, ctx) {
        ctx.exit_confirm.clear();
        print_session(terminal, ctx.history, ctx.last_was_sep, &entries)?;
        return Ok(false);
    }

    handle_input_key(key, ctx, terminal)
}

fn handle_input_key(
    key: KeyEvent,
    ctx: &mut UiContext<'_>,
    terminal: &mut InlineTerminal,
) -> io::Result<bool> {
    let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
    let shift = key.modifiers.contains(KeyModifiers::SHIFT);
    let alt = key.modifiers.contains(KeyModifiers::ALT);
    let inner_width = usize::from(ctx.term_width).saturating_sub(2).max(1);

    match key.code {
        KeyCode::Char('d') if ctrl && !alt => {
            if !ctx.input.is_empty() {
                ctx.exit_confirm.clear();
                ctx.input.delete();
                sync_popups(ctx);
            } else if ctx.exit_confirm.press_ctrl_d() {
                return Ok(true);
            }
            return Ok(false);
        }
        KeyCode::Char('c') if ctrl && !alt => {
            if let Some(entries) = ctx.agent.cancel() {
                ctx.exit_confirm.clear();
                print_session(terminal, ctx.history, ctx.last_was_sep, &entries)?;
            } else if !ctx.input.is_empty() {
                ctx.exit_confirm.clear();
                ctx.input.clear();
                sync_popups(ctx);
            } else if ctx.exit_confirm.press_ctrl_c() {
                return Ok(true);
            }
            return Ok(false);
        }
        KeyCode::Char('s') if ctrl && !alt => {
            match ctx.input.stash_or_restore() {
                StashOutcome::Stashed => {
                    ctx.exit_confirm
                        .set_notice("Prompt stashed · Ctrl-S to restore");
                }
                StashOutcome::Restored => {
                    ctx.exit_confirm.set_notice("Stash restored");
                }
                StashOutcome::NoOp => ctx.exit_confirm.clear(),
            }
            sync_popups(ctx);
            return Ok(false);
        }
        _ => ctx.exit_confirm.clear(),
    }

    match key.code {
        KeyCode::Char('z') if ctrl && !alt => {
            suspend::suspend_and_resume()?;
            *ctx.force_redraw = true;
        }
        KeyCode::Char('l') if ctrl && !alt => {
            *ctx.force_redraw = true;
        }
        KeyCode::Char('r') if ctrl && !alt => {
            ctx.menu.close();
            ctx.complete.close();
            ctx.shortcuts.close();
            ctx.reverse_search.open(ctx.input);
        }
        KeyCode::Char('?') if !ctrl && !alt && ctx.input.is_empty() => {
            ctx.menu.close();
            ctx.complete.close();
            ctx.shortcuts.toggle();
        }
        KeyCode::Char('j') if ctrl && !alt => {
            ctx.input.insert_newline();
            sync_popups(ctx);
        }
        KeyCode::Enter if shift => {
            ctx.input.insert_newline();
            sync_popups(ctx);
        }
        KeyCode::Enter if ctrl && !alt => {
            if ctx.agent.turn_running() {
                let extra = (!ctx.input.is_empty()).then(|| ctx.input.submit()).flatten();
                if extra.is_some() {
                    if let Some(store) = ctx.store_dir {
                        let _ = super::history::save_folder_history(store, ctx.cwd, ctx.input.history());
                    }
                }
                if let Some(entries) = ctx.agent.send_queued_now(extra.as_deref()) {
                    print_session(terminal, ctx.history, ctx.last_was_sep, &entries)?;
                }
                sync_popups(ctx);
            } else {
                return submit_input(ctx, terminal);
            }
        }
        KeyCode::Enter if !alt && !ctrl => {
            if ctx.input.ends_with_backslash_at_cursor() {
                ctx.input.backslash_newline();
                sync_popups(ctx);
            } else {
                return submit_input(ctx, terminal);
            }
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
        KeyCode::Char('a') if ctrl && !alt => {
            ctx.input.move_home();
            sync_popups(ctx);
        }
        KeyCode::Char('e') if ctrl && !alt => {
            ctx.input.move_end();
            sync_popups(ctx);
        }
        KeyCode::Char('k') if ctrl && !alt => {
            ctx.input.kill_to_end();
            sync_popups(ctx);
        }
        KeyCode::Char('u') if ctrl && !alt => {
            ctx.input.kill_to_start();
            sync_popups(ctx);
        }
        KeyCode::Char('w') if ctrl && !alt => {
            ctx.input.kill_word_back();
            sync_popups(ctx);
        }
        KeyCode::Char('y') if ctrl && !alt => {
            ctx.input.yank();
            sync_popups(ctx);
        }
        KeyCode::Char('y') if alt && !ctrl => {
            ctx.input.yank_pop();
            sync_popups(ctx);
        }
        KeyCode::Char('b') if alt && !ctrl => {
            ctx.input.move_word_back();
            sync_popups(ctx);
        }
        KeyCode::Char('f') if alt && !ctrl => {
            ctx.input.move_word_forward();
            sync_popups(ctx);
        }
        KeyCode::Char('d') if alt && !ctrl => {
            ctx.input.kill_word_forward();
            sync_popups(ctx);
        }
        // Terminals send 0x1F for Ctrl-_ / Ctrl-/, which crossterm maps to Ctrl-7;
        // CSI u / modifyOtherKeys sends Ctrl-_ or Ctrl-/.
        KeyCode::Char('_' | '/' | '7') if ctrl && !alt => {
            ctx.input.undo();
            sync_popups(ctx);
        }
        KeyCode::Up | KeyCode::Char('p') if key.code == KeyCode::Up || (ctrl && !alt) => {
            if ctx.input.is_empty() {
                if let Some(queued) = ctx.agent.take_queued_prompts() {
                    ctx.input.set_text(&queued);
                    sync_popups(ctx);
                    return Ok(false);
                }
            }
            ctx.input.move_up_wrapped(inner_width);
            sync_popups(ctx);
        }
        KeyCode::Down | KeyCode::Char('n') if key.code == KeyCode::Down || (ctrl && !alt) => {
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
