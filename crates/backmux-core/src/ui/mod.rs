//! Primary-screen interactive interface for Backmux (`backmux interface`).

pub mod commands;
pub mod input;
pub mod screen;
pub mod status;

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

use self::commands::{handle_submission, CommandAction};
use self::input::InputState;
use self::screen::{
    desired_viewport_height, entries_to_lines, render_inline_chrome, render_lines_into_buffer,
    welcome_lines, wrapped_row_count, WelcomeInfo,
};
use self::status::StatusState;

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

/// Runs the Backmux primary-screen interface until `/exit`, `/quit`, or `Ctrl-D`
/// on an empty input.
pub fn run(cfg: InterfaceConfig) -> Result<(), UiError> {
    if !io::stdin().is_tty() || !io::stdout().is_tty() {
        return Err(UiError::NotATty);
    }

    let _raw_guard = RawModeGuard::enter()?;

    let mut input = InputState::new();
    let status = StatusState::default();
    let (_, term_h) = terminal::size()?;
    let mut viewport_height = desired_viewport_height(&input, term_h);

    let mut terminal = create_inline_terminal(viewport_height)?;

    let cwd_path = PathBuf::from(&cfg.cwd);
    let welcome = WelcomeInfo {
        version: cfg.version,
        cwd: cfg.cwd,
    };
    insert_lines(&mut terminal, welcome_lines(&welcome))?;

    loop {
        let (_, cur_h) = terminal::size()?;
        let want_height = desired_viewport_height(&input, cur_h);
        if want_height != viewport_height {
            terminal.clear()?;
            viewport_height = want_height;
            terminal = create_inline_terminal(viewport_height)?;
        }

        terminal.draw(|frame| render_inline_chrome(frame, &input, &status))?;

        match event::read()? {
            Event::Key(key) if key.kind != KeyEventKind::Release => {
                if handle_key_event(key, &cwd_path, &mut input, &status, &mut terminal)? {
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

/// Processes a single key event. Returns `Ok(true)` when the interface should exit.
fn handle_key_event(
    key: KeyEvent,
    cwd: &Path,
    input: &mut InputState,
    status: &StatusState,
    terminal: &mut Terminal<CrosstermBackend<io::Stdout>>,
) -> io::Result<bool> {
    let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
    let shift = key.modifiers.contains(KeyModifiers::SHIFT);
    let alt = key.modifiers.contains(KeyModifiers::ALT);

    // Ctrl-Space belongs to Backmux's pane prefix; never intercept it here.
    if (ctrl && key.code == KeyCode::Char(' ')) || key.code == KeyCode::Null {
        return Ok(false);
    }

    match key.code {
        KeyCode::Char('d') if ctrl => {
            if input.is_empty() {
                return Ok(true);
            }
        }
        KeyCode::Char('c') if ctrl => {
            if input.is_empty() {
                return Ok(true);
            }
            input.clear();
        }
        KeyCode::Char('j') if ctrl => {
            input.insert_newline();
        }
        KeyCode::Enter if shift => {
            input.insert_newline();
        }
        KeyCode::Enter if !alt && !ctrl => {
            if let Some(submitted) = input.submit() {
                match handle_submission(&submitted, cwd, status.agent.as_ref()) {
                    CommandAction::Exit => return Ok(true),
                    CommandAction::Append(entries) => {
                        let lines = entries_to_lines(&entries);
                        insert_lines(terminal, lines)?;
                    }
                }
            }
        }
        KeyCode::Esc => {
            if alt {
                // Back-to-back ESC bytes (`\x1b\x1b`) in one read are parsed by crossterm as Alt+Esc.
                if !input.is_empty() {
                    input.clear();
                }
            } else {
                input.press_esc();
            }
        }
        KeyCode::Backspace => input.backspace(),
        KeyCode::Delete => input.delete(),
        KeyCode::Left => input.move_left(),
        KeyCode::Right => input.move_right(),
        KeyCode::Home => input.move_home(),
        KeyCode::End => input.move_end(),
        KeyCode::Char('a') if ctrl => input.move_home(),
        KeyCode::Char('e') if ctrl => input.move_end(),
        KeyCode::Char('u') if ctrl => input.clear(),
        KeyCode::Up => input.move_up(),
        KeyCode::Down => input.move_down(),
        KeyCode::Char(c) if !ctrl && !alt => {
            input.insert_char(c);
        }
        _ => {}
    }
    Ok(false)
}
