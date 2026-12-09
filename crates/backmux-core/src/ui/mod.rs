//! Primary-screen interactive interface for Backmux (`backmux interface`).

pub mod agent_cmd;
pub mod agent_conn;
pub mod agent_pane;
pub mod agent_picker;
mod agent_tasks;
pub mod commands;
pub mod complete;
pub mod diff;
pub mod diff_files;
pub mod diff_panel;
pub mod diff_view;
pub mod exec;
pub mod handoff;
pub mod input;
mod keys;
pub mod menu;
pub mod permission;
pub mod plan_view;
pub mod registry;
pub mod screen;
pub mod session;
pub mod session_config;
pub mod session_stream;
#[cfg(test)]
mod session_tests;
pub mod setup;
pub mod status;
pub mod tool_view;
pub mod tools;
pub mod turn;
pub mod wizard;
pub mod wizard_flow;
pub mod wizard_view;

use std::fmt;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

use crossterm::cursor::Show;
use crossterm::event::{self, Event, KeyEventKind};
use crossterm::execute;
use crossterm::terminal::{self, disable_raw_mode, enable_raw_mode};
use crossterm::tty::IsTty;
use ratatui::backend::CrosstermBackend;
use ratatui::{Terminal, TerminalOptions, Viewport};

use self::agent_pane::AgentPane;
use self::commands::{handle_submission, CommandAction, TranscriptEntry};
use self::complete::FileComplete;
use self::diff_panel::DiffPanel;
use self::input::InputState;
use self::menu::CommandMenu;
use self::screen::{
    desired_viewport_height, entries_to_lines, render_inline_chrome, render_lines_into_buffer,
    session_lines, welcome_lines, wrapped_row_count, InlinePopup, WelcomeInfo,
};
use self::setup::UiSettings;
use self::status::StatusState;
use self::wizard_flow::{agents_off_reply, SetupState};

/// Configuration passed from the CLI to `run`.
#[derive(Debug, Clone)]
pub struct InterfaceConfig {
    pub version: String,
    pub cwd: String,
    /// The user's store, where ACP broker sockets are.
    pub store_dir: Option<PathBuf>,
}

/// How long the loop waits for a key before it checks the agent's
/// connection again.
const TICK: Duration = Duration::from_millis(40);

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
    agent: &'a mut AgentPane,
    diff: &'a mut DiffPanel,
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
    let mut diff = DiffPanel::default();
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
    let mut agent = AgentPane::new(cfg.store_dir.clone(), &cwd_path);
    let welcome = WelcomeInfo {
        version: cfg.version,
        cwd: cfg.cwd,
    };
    insert_lines(&mut terminal, welcome_lines(&welcome))?;
    if !settings.agents_off && !setup.offer {
        if let Some(default_id) = settings.default_agent.as_deref() {
            let entries = agent.auto_start_default(default_id);
            insert_lines(&mut terminal, entries_to_lines(&entries))?;
        }
    }

    // Draw only after a change: a pane that redraws on every tick is never
    // idle to `backmux wait --idle`.
    let mut dirty = true;
    loop {
        if setup.pump() {
            dirty = true;
        }
        if let Some(printed) = agent.pump() {
            print_session(&mut terminal, &printed)?;
            dirty = true;
        }
        if dirty {
            agent.sync(&mut status, &mut menu);
            let (cur_w, cur_h) = terminal::size()?;
            let popup = active_popup(&menu, &complete, &setup, &agent, &diff, cur_w);
            let want_height = desired_viewport_height(&input, &popup, cur_h);
            if want_height != viewport_height {
                terminal.clear()?;
                viewport_height = want_height;
                terminal = create_inline_terminal(viewport_height)?;
            }
            terminal.draw(|frame| render_inline_chrome(frame, &input, &status, &popup))?;
            dirty = false;
        }

        if !event::poll(TICK)? {
            continue;
        }
        dirty = true;
        match event::read()? {
            Event::Key(key) if key.kind != KeyEventKind::Release => {
                let mut ctx = UiContext {
                    cwd: &cwd_path,
                    input: &mut input,
                    status: &mut status,
                    menu: &mut menu,
                    complete: &mut complete,
                    setup: &mut setup,
                    agent: &mut agent,
                    diff: &mut diff,
                };
                if keys::handle_key_event(key, &mut ctx, &mut terminal)? {
                    break;
                }
            }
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
    agent: &'a AgentPane,
    diff: &'a DiffPanel,
    width: u16,
) -> InlinePopup<'a> {
    let diffs = agent.diffs().filter(|d| diff.is_open() && !d.is_empty() && !agent.permission_open());
    if let Some(wizard) = &setup.wizard {
        InlinePopup::Wizard(wizard)
    } else if setup.offer {
        InlinePopup::Offer
    } else if let Some(prompt) = agent.install_prompt() {
        InlinePopup::InstallPrompt(prompt)
    } else if let Some(picker) = agent.picker() {
        InlinePopup::AgentPicker(picker)
    } else if let Some(diffs) = diffs {
        InlinePopup::Diff(diff, diffs, diff_view::diff_panel_rows(diffs, width))
    } else if complete.is_open() {
        InlinePopup::FileComplete(complete)
    } else if menu.is_open() {
        InlinePopup::CommandMenu(menu)
    } else {
        let lines = agent.panel_lines(width);
        if lines.is_empty() {
            InlinePopup::None
        } else {
            InlinePopup::Lines(lines)
        }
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

/// Prints the agent session's entries as they are, with no blank line
/// added.
fn print_session(
    terminal: &mut Terminal<CrosstermBackend<io::Stdout>>,
    entries: &[TranscriptEntry],
) -> io::Result<()> {
    insert_lines(terminal, session_lines(entries))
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
        let attached = ctx.agent.is_attached().then_some(ctx.status.agent.as_ref()).flatten();
        match handle_submission(&submitted, ctx.cwd, attached) {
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
            CommandAction::Agent { input, args } => {
                let mut entries = vec![TranscriptEntry::UserMessage(input)];
                entries.extend(ctx.agent.command(&args));
                insert_lines(terminal, entries_to_lines(&entries))?;
            }
            CommandAction::Prompt(text) => {
                let entries = ctx.agent.prompt(&text);
                print_session(terminal, &entries)?;
            }
            CommandAction::Diff(input) => {
                let entries = toggle_diff(ctx);
                if !entries.is_empty() {
                    let mut all = vec![TranscriptEntry::UserMessage(input)];
                    all.extend(entries);
                    insert_lines(terminal, entries_to_lines(&all))?;
                }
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
    vec![TranscriptEntry::Notice("No changes in this session yet.".into())]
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
