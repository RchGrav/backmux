//! Key handling for the interface: the permission box first, then the diff
//! panel, then popups, then the agent's keys (Esc, Shift-Tab, Ctrl-G,
//! Ctrl-O, Ctrl-T), then editing the input.

use std::io;

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::backend::CrosstermBackend;
use ratatui::Terminal;

use super::permission::PermKey;
use super::screen::entries_to_lines;
use super::wizard_flow::handle_setup_key;
use super::{insert_lines, print_session, submit_input, sync_popups, UiContext};

/// Processes a single key event. Returns `Ok(true)` when the interface should exit.
pub(super) fn handle_key_event(
    key: KeyEvent,
    ctx: &mut UiContext<'_>,
    terminal: &mut Terminal<CrosstermBackend<io::Stdout>>,
) -> io::Result<bool> {
    let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
    let shift = key.modifiers.contains(KeyModifiers::SHIFT);
    let alt = key.modifiers.contains(KeyModifiers::ALT);

    // Ctrl-Space belongs to Backmux's pane prefix; never intercept it here.
    if (ctrl && key.code == KeyCode::Char(' ')) || key.code == KeyCode::Null {
        return Ok(false);
    }

    // An open permission box takes every key; the input keeps its text.
    if ctx.agent.permission_open() {
        let entries = match key.code {
            KeyCode::Up => ctx.agent.permission_key(PermKey::Up),
            KeyCode::Down => ctx.agent.permission_key(PermKey::Down),
            KeyCode::Enter => ctx.agent.permission_key(PermKey::Enter),
            KeyCode::Esc => ctx.agent.permission_key(PermKey::Esc),
            KeyCode::Char(c @ '1'..='9') if !ctrl && !alt => {
                ctx.agent.permission_key(PermKey::Number(c as usize - '0' as usize))
            }
            _ => Vec::new(),
        };
        print_session(terminal, &entries)?;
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

    // The first-run offer and the wizard take the keys while they are open.
    if handle_setup_key(key, ctx, terminal)?.is_some() {
        return Ok(false);
    }

    // The unverified-install confirmation prompt takes every key while open.
    if ctx.agent.install_prompt().is_some() {
        let entries = ctx.agent.install_prompt_key(key.code);
        insert_lines(terminal, entries_to_lines(&entries))?;
        return Ok(false);
    }

    // The /agent registry selector takes every key while open.
    if ctx.agent.picker().is_some() {
        let entries = ctx.agent.picker_key(key.code);
        insert_lines(terminal, entries_to_lines(&entries))?;
        return Ok(false);
    }

    // Intercept popup navigation/acceptance/dismissal before normal input keys.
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
            KeyCode::Esc if !alt => {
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
                    return submit_input(ctx, terminal);
                }
            }
            KeyCode::Esc if !alt => {
                ctx.menu.dismiss();
                ctx.input.reset_esc();
                return Ok(false);
            }
            _ => {}
        }
    }

    if let Some(entries) = agent_key(key, ctx) {
        print_session(terminal, &entries)?;
        return Ok(false);
    }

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
            ctx.input.move_up();
            sync_popups(ctx);
        }
        KeyCode::Down => {
            ctx.input.move_down();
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
fn agent_key(key: KeyEvent, ctx: &mut UiContext<'_>) -> Option<Vec<super::commands::TranscriptEntry>> {
    let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
    let alt = key.modifiers.contains(KeyModifiers::ALT);
    match key.code {
        KeyCode::Esc if !alt => {
            if ctx.agent.close_panel() {
                return Some(Vec::new());
            }
            ctx.agent.cancel()
        }
        KeyCode::Char('g') if ctrl => Some(super::toggle_diff(ctx)),
        KeyCode::Char('o') if ctrl && ctx.agent.is_attached() => Some(ctx.agent.toggle_reasoning()),
        KeyCode::Char('t') if ctrl && ctx.agent.is_attached() => Some(ctx.agent.take_control()),
        KeyCode::BackTab if ctx.agent.is_attached() => Some(ctx.agent.cycle_mode()),
        _ => None,
    }
}
