//! Primary-screen interactive interface for Backmux (`backmux interface`).

pub mod commands;
pub mod complete;
pub mod exec;
pub mod handoff;
pub mod input;
pub mod menu;
pub mod registry;
pub mod screen;
pub mod setup;
pub mod status;
pub mod wizard;
pub mod wizard_flow;
pub mod wizard_view;

use std::fmt;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use crossterm::cursor::Show;
use crossterm::event::{self, Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use crossterm::execute;
use crossterm::terminal::{self, disable_raw_mode, enable_raw_mode};
use crossterm::tty::IsTty;
use ratatui::backend::CrosstermBackend;
use ratatui::{Terminal, TerminalOptions, Viewport};

use self::commands::{handle_submission, CommandAction, TranscriptEntry};
use self::complete::FileComplete;
use self::input::InputState;
use self::menu::CommandMenu;
use self::screen::{
    desired_viewport_height, entries_to_lines, render_inline_chrome, render_lines_into_buffer,
    welcome_lines, wrapped_row_count, InlinePopup, WelcomeInfo,
};
use self::setup::UiSettings;
use self::status::StatusState;
use self::wizard_flow::{agents_off_reply, handle_setup_key, SetupState};

/// Configuration passed from the CLI to `run`.
#[derive(Debug, Clone)]
pub struct InterfaceConfig {
    pub version: String,
    pub cwd: String,
}

/// Errors returned by the interface runner.
#[derive(Debug)]
pub enum UiError {
    NotATty,
    Io(io::Error),
}

impl fmt::Display for UiError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            UiError::NotATty => write!(f, "backmux interface requires a terminal"),
            UiError::Io(e) => write!(f, "terminal I/O error: {e}"),
        }
    }
}

impl std::error::Error for UiError {}

impl From<io::Error> for UiError {
    fn from(e: io::Error) -> Self {
        UiError::Io(e)
    }
}

struct RawModeGuard;

impl RawModeGuard {
    fn enter() -> io::Result<Self> {
        enable_raw_mode()?;
        Ok(Self)
    }
}

impl Drop for RawModeGuard {
    fn drop(&mut self) {
        let _ = disable_raw_mode();
        let _ = execute!(io::stdout(), Show);
    }
}

struct UiContext<'a> {
    cwd: &'a Path,
    input: &'a mut InputState,
    status: &'a mut StatusState,
    menu: &'a mut CommandMenu,
    complete: &'a mut FileComplete,
    setup: &'a mut SetupState,
}

/// Runs the Backmux primary-screen interface until `/exit`, `/quit`, or `Ctrl-D`
/// on an empty input.
pub fn run(cfg: InterfaceConfig) -> Result<(), UiError> {
    if !io::stdin().is_tty() || !io::stdout().is_tty() {
        return Err(UiError::NotATty);
    }

    let _raw_guard = RawModeGuard::enter()?;

    let mut input = InputState::new();
    let mut status = StatusState::default();
    let mut menu = CommandMenu::new();
    let mut complete = FileComplete::new();
    let settings = std::env::var_os("HOME")
        .map(|h| UiSettings::load(Path::new(&h)))
        .unwrap_or_default();
    let mut setup = SetupState::new(&settings);
    status.agents_off = settings.agents_off;
    menu.set_hide_agent_commands(settings.agents_off);
    let (_, term_h) = terminal::size()?;
    let mut viewport_height = desired_viewport_height(&input, &InlinePopup::None, term_h);

    let mut terminal = create_inline_terminal(viewport_height)?;

    let cwd_path = PathBuf::from(&cfg.cwd);
    let welcome = WelcomeInfo {
        version: cfg.version,
        cwd: cfg.cwd,
    };
    insert_lines(&mut terminal, welcome_lines(&welcome))?;

    loop {
        let (_, cur_h) = terminal::size()?;
        let popup = active_popup(&menu, &complete, &setup);
        let want_height = desired_viewport_height(&input, &popup, cur_h);
        if want_height != viewport_height {
            terminal.clear()?;
            viewport_height = want_height;
            terminal = create_inline_terminal(viewport_height)?;
        }

        terminal.draw(|frame| render_inline_chrome(frame, &input, &status, &popup))?;

        match event::read()? {
            Event::Key(key) if key.kind != KeyEventKind::Release => {
                let mut ctx = UiContext {
                    cwd: &cwd_path,
                    input: &mut input,
                    status: &mut status,
                    menu: &mut menu,
                    complete: &mut complete,
                    setup: &mut setup,
                };
                if handle_key_event(key, &mut ctx, &mut terminal)? {
                    break;
                }
            }
            Event::Resize(_, _) => {}
            _ => {}
        }
    }

    // Move cursor below the inline viewport so the shell prompt starts on a fresh line.
    let mut out = io::stdout();
    writeln!(out)?;
    out.flush()?;
    Ok(())
}

fn active_popup<'a>(
    menu: &'a CommandMenu,
    complete: &'a FileComplete,
    setup: &'a SetupState,
) -> InlinePopup<'a> {
    if let Some(wizard) = &setup.wizard {
        InlinePopup::Wizard(wizard)
    } else if setup.offer {
        InlinePopup::Offer
    } else if complete.is_open() {
        InlinePopup::FileComplete(complete)
    } else if menu.is_open() {
        InlinePopup::CommandMenu(menu)
    } else {
        InlinePopup::None
    }
}

fn sync_popups(ctx: &mut UiContext<'_>) {
    ctx.menu.sync_from_input(ctx.input.lines());
    let (row, col) = ctx.input.cursor();
    ctx.complete
        .sync_from_input(row, ctx.input.current_line(), col, ctx.cwd);
}

fn create_inline_terminal(
    height: u16,
) -> io::Result<Terminal<CrosstermBackend<io::Stdout>>> {
    let backend = CrosstermBackend::new(io::stdout());
    Terminal::with_options(
        backend,
        TerminalOptions {
            viewport: Viewport::Inline(height),
        },
    )
}

fn insert_lines(
    terminal: &mut Terminal<CrosstermBackend<io::Stdout>>,
    lines: Vec<ratatui::text::Line<'static>>,
) -> io::Result<()> {
    if lines.is_empty() {
        return Ok(());
    }
    let width = terminal.size()?.width;
    let rows = wrapped_row_count(&lines, width);
    terminal.insert_before(rows, |buf| {
        render_lines_into_buffer(lines, buf);
    })?;
    Ok(())
}

fn submit_input(
    ctx: &mut UiContext<'_>,
    terminal: &mut Terminal<CrosstermBackend<io::Stdout>>,
) -> io::Result<bool> {
    ctx.menu.close();
    ctx.complete.close();
    if let Some(submitted) = ctx.input.submit() {
        if let Some(entries) = ctx.status.agents_off.then(|| agents_off_reply(&submitted)).flatten() {
            insert_lines(terminal, entries_to_lines(&entries))?;
            return Ok(false);
        }
        match handle_submission(&submitted, ctx.cwd, ctx.status.agent.as_ref()) {
            CommandAction::Exit => return Ok(true),
            CommandAction::Append(entries) => {
                let lines = entries_to_lines(&entries);
                insert_lines(terminal, lines)?;
            }
            CommandAction::RunInTerminal { input, cmd, args } => {
                run_in_terminal(ctx, terminal, input, &cmd, &args)?;
            }
            CommandAction::Wizard(input) => {
                insert_lines(terminal, entries_to_lines(&[TranscriptEntry::UserMessage(input)]))?;
                ctx.setup.open_wizard(false);
            }
        }
    }
    Ok(false)
}

/// Echoes `input`, runs `backmux <cmd> <args>` on the real terminal, and
/// draws a new inline viewport below its output.
fn run_in_terminal(
    ctx: &mut UiContext<'_>,
    terminal: &mut Terminal<CrosstermBackend<io::Stdout>>,
    input: String,
    cmd: &str,
    args: &[String],
) -> io::Result<()> {
    insert_lines(terminal, entries_to_lines(&[TranscriptEntry::UserMessage(input)]))?;
    let height = terminal.get_frame().area().height;
    let entries = handoff::run_on_terminal(terminal, cmd, args, ctx.cwd)?;
    *terminal = create_inline_terminal(height)?;
    insert_lines(terminal, entries_to_lines(&entries))
}

/// Processes a single key event. Returns `Ok(true)` when the interface should exit.
fn handle_key_event(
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

    // The first-run offer and the wizard take the keys while they are open.
    if handle_setup_key(key, ctx, terminal)?.is_some() {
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
            KeyCode::Enter if !alt && !ctrl && !shift => {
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
