//! Primary-screen interactive interface for Backmux (`backmux interface`).

pub mod agent_cmd;
pub mod agent_conn;
pub mod agent_pane;
pub mod agent_picker;
mod agent_popups;
mod agent_tasks;
pub mod commands;
pub mod complete;
pub mod config_picker;
#[cfg(test)]
mod config_picker_tests;
pub mod diff;
pub mod diff_files;
pub mod diff_panel;
pub mod diff_view;
pub mod exec;
pub mod format_ui;
pub mod handoff;
pub mod input;
pub mod input_wrap;
mod keys;
pub mod markdown;
mod markdown_table;
pub mod menu;
mod menu_render;
pub mod permission;
pub mod plan_view;
pub mod registry;
pub mod screen;
pub mod session;
pub mod session_config;
mod session_events;
mod session_policy;
pub mod session_stream;
#[cfg(test)]
mod session_tests;
pub mod setup;
pub mod status;
pub mod tool_render;
pub mod tool_view;
pub mod tools;
pub mod transcript_view;
pub mod turn;
mod viewport;
#[cfg(test)]
mod viewport_tests;
mod wakeup;
pub mod wizard;
pub mod wizard_flow;
pub mod wizard_view;

use std::fmt;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

use crossterm::cursor::Show;
use crossterm::event::{self, DisableBracketedPaste, EnableBracketedPaste, Event, KeyEventKind};
use crossterm::execute;
use crossterm::terminal::{self, disable_raw_mode, enable_raw_mode};
use crossterm::tty::IsTty;
use ratatui::text::Line;

use self::agent_pane::AgentPane;
use self::commands::{handle_submission, CommandAction, TranscriptEntry};
use self::complete::FileComplete;
use self::diff_panel::DiffPanel;
use self::input::InputState;
use self::menu::CommandMenu;
use self::screen::{
    desired_viewport_height, render_entries, render_inline_chrome, welcome_lines, ChromeView,
    InlinePopup, WelcomeInfo,
};
use self::setup::UiSettings;
use self::status::StatusState;
use self::viewport::InlineTerminal;
use self::wakeup::Wakeup;
use self::wizard_flow::{agents_off_reply, SetupState};

/// Configuration passed from the CLI to `run`.
#[derive(Debug, Clone)]
pub struct InterfaceConfig {
    pub version: String,
    pub cwd: String,
    /// The user's store, where ACP broker sockets are.
    pub store_dir: Option<PathBuf>,
    /// True when started with `--dangerously-skip-permissions`.
    pub skip_permissions: bool,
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
        execute!(io::stdout(), EnableBracketedPaste)?;
        Ok(Self)
    }
}

impl Drop for RawModeGuard {
    fn drop(&mut self) {
        let _ = execute!(io::stdout(), DisableBracketedPaste, Show);
        let _ = disable_raw_mode();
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
    history: &'a mut Vec<Line<'static>>,
    last_was_sep: &'a mut bool,
    term_width: u16,
    term_height: u16,
}

/// Runs the Backmux primary-screen interface until `/exit`, `/quit`, or `Ctrl-D`
/// on an empty input.
pub fn run(cfg: InterfaceConfig) -> Result<(), UiError> {
    if !io::stdin().is_tty() || !io::stdout().is_tty() {
        return Err(UiError::NotATty);
    }

    let _raw_guard = RawModeGuard::enter()?;
    let _ = event::poll(Duration::ZERO);
    let wakeup = Wakeup::new()?;

    let mut input = InputState::new();
    let mut status = StatusState::default();
    let mut menu = CommandMenu::new();
    let mut complete = FileComplete::new();
    let mut diff = DiffPanel::default();
    let mut history: Vec<Line<'static>> = Vec::new();
    let mut last_was_sep = true;

    let settings = std::env::var_os("HOME")
        .map(|h| UiSettings::load(Path::new(&h)))
        .unwrap_or_default();
    let mut setup = SetupState::new(&settings).with_wake(wakeup.sender());
    status.agents_off = settings.agents_off;
    menu.set_hide_agent_commands(settings.agents_off);

    let (mut last_w, mut last_h) = terminal::size()?;
    let init_chrome = ChromeView {
        input: &input,
        status: &status,
        popup: &InlinePopup::None,
        working: None,
        term_height: last_h,
    };
    let initial_height = desired_viewport_height(&init_chrome, last_w);
    let mut terminal = InlineTerminal::new_stdout(initial_height, last_w, last_h)?;

    let cwd_path = PathBuf::from(&cfg.cwd);
    let mut agent = AgentPane::new(cfg.store_dir.clone(), &cwd_path, cfg.skip_permissions)
        .with_wake(wakeup.sender());
    let welcome = WelcomeInfo {
        version: cfg.version,
        cwd: cfg.cwd,
    };
    insert_lines(&mut terminal, &mut history, welcome_lines(&welcome))?;
    if !settings.agents_off && !setup.offer {
        if let Some(default_id) = settings.default_agent.as_deref() {
            let entries = agent.auto_start_default(default_id);
            print_entries(&mut terminal, &mut history, &mut last_was_sep, &entries)?;
        }
    }

    // Draw only after a change: a pane that redraws without an event is never
    // idle to `backmux wait --idle`.
    let mut dirty = true;
    let mut resized = false;
    'main: loop {
        if agent.is_transcript_open() {
            let deferred = transcript_view::run_overlay(&mut agent, &wakeup)?;
            if !deferred.is_empty() {
                print_session(&mut terminal, &mut history, &mut last_was_sep, &deferred)?;
            }
            dirty = true;
            continue;
        }
        if setup.pump() {
            dirty = true;
        }
        agent.set_width(last_w);
        if let Some(printed) = agent.pump() {
            print_session(&mut terminal, &mut history, &mut last_was_sep, &printed)?;
            dirty = true;
        }
        let (cur_w, cur_h) = terminal::size()?;
        if cur_w != last_w || cur_h != last_h {
            last_w = cur_w;
            last_h = cur_h;
            resized = true;
            dirty = true;
        }
        if dirty {
            agent.sync(&mut status, &mut menu);
            let working = agent.working_line(cur_w);
            let popup = active_popup(&menu, &complete, &setup, &agent, &diff, cur_w, cur_h);
            let chrome = ChromeView {
                input: &input,
                status: &status,
                popup: &popup,
                working: working.as_ref(),
                term_height: cur_h,
            };
            let want_height = desired_viewport_height(&chrome, cur_w);
            if resized {
                terminal.reflow_stdout(cur_w, cur_h, want_height, &history)?;
                resized = false;
            } else {
                terminal.resize_stdout(want_height, cur_h, &history)?;
            }
            terminal.draw(|frame| render_inline_chrome(frame, &chrome))?;
            dirty = false;
        }

        // Display clock for the active turn's elapsed seconds (time is the event,
        // not a wait). Zero timer wakeups (-1) whenever idle.
        let timeout_ms = agent.next_clock_tick_ms().unwrap_or(-1);
        let ready = wakeup.wait(timeout_ms)?;
        if ready.timed_out || ready.wakeup || ready.interrupted {
            dirty = true;
        }
        if ready.stdin || ready.interrupted {
            while event::poll(Duration::ZERO)? {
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
                            history: &mut history,
                            last_was_sep: &mut last_was_sep,
                            term_width: last_w,
                            term_height: last_h,
                        };
                        if keys::handle_key_event(key, &mut ctx, &mut terminal)? {
                            break 'main;
                        }
                    }
                    Event::Paste(text) => {
                        let mut ctx = UiContext {
                            cwd: &cwd_path,
                            input: &mut input,
                            status: &mut status,
                            menu: &mut menu,
                            complete: &mut complete,
                            setup: &mut setup,
                            agent: &mut agent,
                            diff: &mut diff,
                            history: &mut history,
                            last_was_sep: &mut last_was_sep,
                            term_width: last_w,
                            term_height: last_h,
                        };
                        keys::handle_paste_event(&text, &mut ctx);
                    }
                    Event::Resize(w, h) if w != last_w || h != last_h => {
                        last_w = w;
                        last_h = h;
                        resized = true;
                    }
                    _ => {}
                }
            }
        }
    }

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
    height: u16,
) -> InlinePopup<'a> {
    let diffs = agent.diffs().filter(|d| diff.is_open() && !d.is_empty());
    if let Some(wizard) = &setup.wizard {
        InlinePopup::Wizard(wizard)
    } else if setup.offer {
        InlinePopup::Offer
    } else if let Some(prompt) = agent.install_prompt() {
        InlinePopup::InstallPrompt(prompt)
    } else if let Some(picker) = agent.picker() {
        InlinePopup::AgentPicker(picker)
    } else if let Some(picker) = agent.config_picker() {
        InlinePopup::ConfigPicker(picker)
    } else if let Some(diffs) = diffs {
        InlinePopup::Diff(diff, diffs, diff_view::diff_panel_rows(diffs, width))
    } else if complete.is_open() {
        InlinePopup::FileComplete(complete)
    } else if menu.is_open() {
        InlinePopup::CommandMenu(menu)
    } else {
        let max_rows = usize::from(height.saturating_sub(4)).max(1);
        let lines = agent.panel_lines(width, max_rows);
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

/// Prints transcript entries with a trailing inter-block separator.
fn print_entries(
    terminal: &mut InlineTerminal,
    history: &mut Vec<Line<'static>>,
    last_was_sep: &mut bool,
    entries: &[TranscriptEntry],
) -> io::Result<()> {
    insert_lines(terminal, history, render_entries(entries, true, last_was_sep))
}

/// Prints session entries, deduplicating only explicit inter-block separators.
fn print_session(
    terminal: &mut InlineTerminal,
    history: &mut Vec<Line<'static>>,
    last_was_sep: &mut bool,
    entries: &[TranscriptEntry],
) -> io::Result<()> {
    insert_lines(terminal, history, render_entries(entries, false, last_was_sep))
}

fn insert_lines(
    terminal: &mut InlineTerminal,
    history: &mut Vec<Line<'static>>,
    lines: Vec<Line<'static>>,
) -> io::Result<()> {
    if lines.is_empty() {
        return Ok(());
    }
    history.extend(lines.iter().cloned());
    terminal.append_transcript(&lines, history)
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

/// Echoes `input`, runs `backmux <cmd> <args>` on the real terminal, and
/// restores the bottom-pinned viewport below its output.
fn run_in_terminal(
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
