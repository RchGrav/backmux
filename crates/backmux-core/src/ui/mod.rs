//! Primary-screen interactive interface for Backmux (`backmux interface`).

pub mod agent_cmd;
pub use crate::acp::connection as agent_conn;
pub mod agent_pane;
mod agent_pane_sessions;
mod agent_pane_setup;
pub mod access_picker;
mod agent_access;
pub mod agent_picker;
mod connection;
#[cfg(test)] mod agent_picker_tests;
mod agent_popups;
mod agent_tasks;
mod changes;
mod local_actions;
pub mod commands;
pub mod complete;
pub mod config_picker;
#[cfg(test)] mod config_picker_tests;
mod review;
pub use crate::acp::changes as diff_files;
pub use crate::diff;
pub mod diff_panel;
pub mod diff_view;
mod dispatch;
pub mod exec;
pub mod first_run;
mod first_run_flow;
mod first_run_view;
pub mod format_ui;
pub mod handoff;
pub mod help_topics;
mod hints;
pub mod history;
pub mod input;
pub mod input_edit;
#[cfg(test)]
mod input_tests;
pub mod input_wrap;
mod keys;
pub mod markdown;
mod markdown_inline;
mod markdown_table;
pub mod menu;
mod menu_render;
pub mod permission;
pub mod plan_view;
pub mod print_mode;
mod print_session;
pub mod registry;
mod project_history;
pub mod resume_picker;
pub mod reverse_search;
pub mod screen;
mod selection;
pub mod session;
pub mod target_picker;
pub use crate::acp::config as session_config;
mod session_activity;
mod session_errors;
mod session_events;
mod session_messages;
pub mod session_mgr;
pub mod session_name;
mod session_policy;
mod session_usage;
pub mod session_stream;
#[cfg(test)]
mod session_tests;
pub mod setup;
mod setup_save;
pub mod shortcuts_panel;
pub mod status;
mod suspend;
mod terminal_updates;
mod tool_content;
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
#[cfg(test)]
mod wizard_tests;
pub mod wizard_view;

use std::fmt;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

use crossterm::event::{self, Event, KeyEventKind};
use crossterm::terminal;
use crossterm::tty::IsTty;
use ratatui::text::Line;

use self::agent_pane::AgentPane;
use self::agent_pane_sessions::AgentExitGuard;
use self::commands::TranscriptEntry;
use self::complete::FileComplete;
use self::diff_panel::DiffPanel;
use self::dispatch::{run_in_terminal, submit_input, submit_input_with, toggle_diff};
use self::hints::ExitConfirm;
use self::input::InputState;
use self::menu::CommandMenu;
use self::reverse_search::ReverseSearch;
use self::screen::{
    desired_viewport_height, render_entries, render_inline_chrome, welcome_lines, ChromeView,
    InlinePopup, WelcomeInfo,
};
use self::setup::UiSettings;
use self::shortcuts_panel::ShortcutsPanel;
use self::status::StatusState;
use self::suspend::RawModeGuard;
use self::viewport::InlineTerminal;
use self::wakeup::Wakeup;
use self::wizard_flow::SetupState;
use crate::acp::registry::resolve_home_dir;
use crate::acp::server_sandbox::SandboxSpawnFn;

/// Output format for non-interactive `-p`/`--print` mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum OutputFormat {
    #[default]
    Text,
    Json,
}

/// Configuration passed from the CLI to `run`.
#[derive(Clone)]
pub struct InterfaceConfig {
    pub version: String,
    pub cwd: String,
    pub store_dir: Option<PathBuf>,
    pub skip_permissions: bool,
    pub prefix_label: String,
    pub sandbox_spawn: Option<SandboxSpawnFn>,
    pub continue_recent: bool,
    pub resume_picker: bool,
    pub resume_target: Option<String>,
    pub session_name: Option<String>,
    pub initial_query: Option<String>,
    pub model: Option<String>,
    pub permission_mode: Option<String>,
    pub add_dirs: Vec<String>,
    pub print_mode: bool,
    pub output_format: OutputFormat,
}

impl fmt::Debug for InterfaceConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("InterfaceConfig")
            .field("version", &self.version)
            .field("cwd", &self.cwd)
            .field("store_dir", &self.store_dir)
            .field("skip_permissions", &self.skip_permissions)
            .field("sandbox_spawn", &self.sandbox_spawn.is_some())
            .finish()
    }
}

/// Errors returned by the interface runner.
#[derive(Debug)]
pub enum UiError {
    NotATty,
    Io(io::Error),
    Message(String),
}

impl fmt::Display for UiError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            UiError::NotATty => write!(f, "backmux interface requires a terminal"),
            UiError::Io(e) => write!(f, "terminal I/O error: {e}"),
            UiError::Message(m) => write!(f, "{m}"),
        }
    }
}

impl std::error::Error for UiError {}
impl From<io::Error> for UiError {
    fn from(e: io::Error) -> Self {
        UiError::Io(e)
    }
}

struct UiContext<'a> {
    cwd: &'a Path,
    store_dir: Option<&'a Path>,
    input: &'a mut InputState,
    status: &'a mut StatusState,
    menu: &'a mut CommandMenu,
    complete: &'a mut FileComplete,
    setup: &'a mut SetupState,
    agent: &'a mut AgentPane,
    diff: &'a mut DiffPanel,
    exit_confirm: &'a mut ExitConfirm,
    reverse_search: &'a mut ReverseSearch,
    shortcuts: &'a mut ShortcutsPanel,
    force_redraw: &'a mut bool,
    history: &'a mut Vec<Line<'static>>,
    last_was_sep: &'a mut bool,
    term_width: u16,
    term_height: u16,
}

macro_rules! ui_ctx {
    ($cwd:expr, $sd:expr, $in:expr, $st:expr, $mn:expr, $cp:expr, $su:expr, $ag:expr, $df:expr, $ec:expr, $rs:expr, $sc:expr, $fr:expr, $hi:expr, $ls:expr, $w:expr, $h:expr) => {
        UiContext {
            cwd: &$cwd, store_dir: $sd, input: &mut $in, status: &mut $st, menu: &mut $mn,
            complete: &mut $cp, setup: &mut $su, agent: &mut $ag, diff: &mut $df,
            exit_confirm: &mut $ec, reverse_search: &mut $rs, shortcuts: &mut $sc,
            force_redraw: &mut $fr, history: &mut $hi, last_was_sep: &mut $ls,
            term_width: $w, term_height: $h,
        }
    };
}

struct AuthWrapCleanupGuard(Option<PathBuf>);
impl Drop for AuthWrapCleanupGuard {
    fn drop(&mut self) {
        handoff::cleanup_stale_browser_wraps(self.0.as_deref());
    }
}

/// Runs the Backmux primary-screen interface until `/exit`, `/quit`, or
/// double `Ctrl-C`/`Ctrl-D` on an empty input.
pub fn run(cfg: InterfaceConfig) -> Result<(), UiError> {
    if cfg.print_mode {
        return print_mode::run_print_mode(cfg);
    }
    #[cfg(not(target_os = "linux"))]
    agent_cmd::capture_startup_self_bin();
    if !io::stdin().is_tty() || !io::stdout().is_tty() {
        return Err(UiError::NotATty);
    }
    unsafe { libc::signal(libc::SIGPIPE, libc::SIG_IGN); }

    let _raw_guard = RawModeGuard::enter()?;
    let _wrap_cleanup = AuthWrapCleanupGuard(cfg.store_dir.clone());
    let _ = event::poll(Duration::ZERO);
    let wakeup = Wakeup::new()?;

    let cwd_path = PathBuf::from(&cfg.cwd);
    let mut input = InputState::new();
    if let Some(store) = cfg.store_dir.as_deref() {
        input.set_history(history::load_folder_history(store, &cwd_path));
    }
    let mut status = StatusState::default();
    let mut menu = CommandMenu::new();
    let mut complete = FileComplete::new();
    let mut diff = DiffPanel::default();
    let mut exit_confirm = ExitConfirm::default();
    let mut reverse_search = ReverseSearch::default();
    let mut shortcuts = ShortcutsPanel::default();
    let mut force_redraw = false;
    let mut history: Vec<Line<'static>> = Vec::new();
    let mut last_was_sep = true;

    let settings = resolve_home_dir().map(|h| UiSettings::load(&h)).unwrap_or_default();
    let resuming = cfg.continue_recent || cfg.resume_target.is_some() || cfg.resume_picker;
    let mut setup = SetupState::new(
        &settings, &cwd_path, cfg.store_dir.as_deref(), cfg.prefix_label,
        cfg.sandbox_spawn.clone(), Some(wakeup.sender()), resuming,
    );
    if !settings.agents_off && !resuming && !setup.is_first_run_active() {
        if let Ok(home) = resolve_home_dir() {
            crate::acp::registry::refresh_if_due(home);
        }
    }
    status.agents_off = settings.agents_off;
    menu.set_hide_agent_commands(settings.agents_off);

    let (mut last_w, mut last_h) = terminal::size()?;
    let init_chrome = ChromeView {
        input: &input, status: &status, popup: &InlinePopup::None,
        working: None, term_height: last_h,
    };
    let mut terminal = InlineTerminal::new_stdout(
        desired_viewport_height(&init_chrome, last_w), last_w, last_h,
    )?;

    let mut agent = AgentExitGuard(
        AgentPane::new(cfg.store_dir.clone(), &cwd_path, cfg.skip_permissions)
            .with_wake(wakeup.sender()),
    );
    agent.account_spawner = cfg.sandbox_spawn;
    agent.configure_launch(cfg.session_name, cfg.model, cfg.permission_mode, cfg.add_dirs, cfg.initial_query, resuming);
    if settings.default_policy.is_some() { agent.set_launch_policy(settings.default_policy.clone()); }
    let welcome = WelcomeInfo { version: cfg.version, cwd: cfg.cwd };
    insert_lines(&mut terminal, &mut history, welcome_lines(&welcome))?;
    let startup_entries = if cfg.continue_recent {
        agent.continue_recent()
    } else if let Some(target) = cfg.resume_target.as_deref() {
        agent.resume_by_target(target)
    } else if cfg.resume_picker {
        agent.open_resume_picker()
    } else if !settings.agents_off && !setup.is_first_run_active() {
        // A pane opened with the prefix starts at the prompt. Ask for access
        // when the first prompt needs an agent, before sending anything.
        if std::env::var_os("BACKMUX_PREFIX_KEY").is_some()
            && settings.default_policy.is_none() && !cfg.skip_permissions
            && agent.initial_query.is_none() && settings.default_agent.is_some()
        {
            vec![TranscriptEntry::Notice(
                "Type a prompt to choose agent access, or enter a Backmux command.".into(),
            )]
        } else {
            settings.default_agent.as_deref().map(|id| agent.start_or_ask_access(id)).unwrap_or_default()
        }
    } else {
        Vec::new()
    };
    print_entries(&mut terminal, &mut history, &mut last_was_sep, &startup_entries)?;

    // Draw only after a change: a pane that redraws without an event is never
    // idle to `backmux wait --idle`.
    let mut dirty = true;
    let mut resized = false;
    let mut selection_rows = None;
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
            if let Some((ready, prev)) = setup.take_ready_harness() {
                setup.ask_start_with_previous(ready, prev);
            }
            let mut ctx = ui_ctx!(
                cwd_path, cfg.store_dir.as_deref(), input, status, menu, complete, setup,
                agent, diff, exit_confirm, reverse_search, shortcuts, force_redraw,
                history, last_was_sep, last_w, last_h
            );
            setup_save::apply_completed_save(&mut ctx, &mut terminal)?;
            dirty = true;
        }
        dirty |= agent.pump_changes(&mut diff);
        if let Some(entries) = agent.local.drain() {
            if !entries.is_empty() {
                print_entries(&mut terminal, &mut history, &mut last_was_sep, &entries)?;
            }
            dirty = true;
        }
        agent.set_width(screen::transcript_width(last_w));
        if let Some(printed) = agent.pump() {
            print_session(&mut terminal, &mut history, &mut last_was_sep, &printed)?;
            dirty = true;
        }
        let (cur_w, cur_h) = terminal::size()?;
        if cur_w != last_w || cur_h != last_h || force_redraw {
            last_w = cur_w;
            last_h = cur_h;
            resized = true;
            force_redraw = false;
            dirty = true;
        }
        if input.is_empty() {
            if let Some(restored) = agent.take_restored_input() {
                input.set_text(&restored);
                dirty = true;
            }
        }
        if dirty {
            agent.sync(&mut status, &mut menu);
            status.exit_hint = terminal.reading_hint().or_else(|| exit_confirm.hint().map(str::to_string));
            let working = agent.working_line(cur_w);
            let popup = active_popup(
                &menu, &complete, &setup, &agent, &diff, &reverse_search, &shortcuts, &input,
                cur_w, cur_h,
            );
            let chrome = ChromeView {
                input: &input, status: &status, popup: &popup,
                working: working.as_ref(), term_height: cur_h,
            };
            let want_height = desired_viewport_height(&chrome, cur_w);
            if resized {
                terminal.reflow_stdout(cur_w, cur_h, want_height, &history)?;
                resized = false;
            } else {
                terminal.resize_stdout(want_height, cur_h, &history)?;
            }
            terminal.draw(|frame| render_inline_chrome(frame, &chrome))?;
            selection_rows = match &popup {
                InlinePopup::Selection(panel) => panel.take_rows(),
                _ => None,
            };
            dirty = false;
        }

        if diff.is_open() && agent.diffs().is_none_or(|d| d.is_empty()) {
            diff.close();
        }
        terminal.capture_mouse(
            selection_rows.is_some() || agent.picker().is_some()
                || diff.is_open(),
        )?;

        let timeout_ms = match (agent.next_clock_tick_ms(), exit_confirm.next_expire_ms()) {
            (Some(a), Some(b)) => a.min(b),
            (Some(a), None) | (None, Some(a)) => a,
            (None, None) => -1,
        };
        let ready = wakeup.wait(timeout_ms)?;
        if ready.timed_out || ready.wakeup || ready.interrupted {
            dirty = true;
        }
        if ready.stdin || ready.interrupted {
            while event::poll(Duration::ZERO)? {
                let ev = event::read()?;
                if selection_rows.is_none() && agent.picker().is_none() && !diff.is_open() && !agent.changes.listing() && terminal.scroll_event(&ev, &history)? {
                    dirty = true;
                    continue;
                }
                match ev {
                    Event::Key(key) if key.kind != KeyEventKind::Release => {
                        // A key can change the selector before the next draw.
                        selection_rows = None;
                        dirty = true;
                        let mut ctx = ui_ctx!(
                            cwd_path, cfg.store_dir.as_deref(), input, status, menu, complete,
                            setup, agent, diff, exit_confirm, reverse_search, shortcuts,
                            force_redraw, history, last_was_sep, last_w, last_h
                        );
                        if keys::handle_key_event(key, &mut ctx, &mut terminal)? {
                            break 'main;
                        }
                    }
                    Event::Mouse(mouse) if selection_rows.is_some() => {
                        for code in selection_rows.as_mut().unwrap().keys(mouse) {
                            let mut ctx = ui_ctx!(
                                cwd_path, cfg.store_dir.as_deref(), input, status, menu, complete,
                                setup, agent, diff, exit_confirm, reverse_search, shortcuts,
                                force_redraw, history, last_was_sep, last_w, last_h
                            );
                            keys::handle_key_event(code.into(), &mut ctx, &mut terminal)?;
                            dirty = true;
                        }
                    }
                    Event::Mouse(mouse) if agent.picker().is_some() => {
                        for key in agent.picker().unwrap().mouse(mouse) {
                            let entries=agent.picker_key(key);
                            print_entries(&mut terminal,&mut history,&mut last_was_sep,&entries)?;
                            dirty=true;
                        }
                    }
                    Event::Mouse(mouse) if diff.is_open() => {
                        match agent.diffs() {
                            Some(files) if diff.mouse(mouse, files) => dirty = true,
                            Some(_) => {}
                            None => {
                                diff.close();
                                dirty = true;
                            }
                        }
                    }
                    Event::Paste(text) => {
                        dirty = true;
                        let mut ctx = ui_ctx!(
                            cwd_path, cfg.store_dir.as_deref(), input, status, menu, complete,
                            setup, agent, diff, exit_confirm, reverse_search, shortcuts,
                            force_redraw, history, last_was_sep, last_w, last_h
                        );
                        keys::handle_paste_event(&text, &mut ctx);
                    }
                    Event::Resize(w, h) if w != last_w || h != last_h => {
                        selection_rows = None;
                        dirty = true;
                        last_w = w;
                        last_h = h;
                        resized = true;
                    }
                    _ => {}
                }
            }
        }
    }

    let exit_notice = agent.0.cleanup_on_exit();
    let mut out = io::stdout();
    writeln!(out)?;
    if let Some(msg) = exit_notice {
        writeln!(out, "{msg}")?;
    }
    out.flush()?;
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn active_popup<'a>(
    menu: &'a CommandMenu,
    complete: &'a FileComplete,
    setup: &'a SetupState,
    agent: &'a AgentPane,
    diff: &'a DiffPanel,
    reverse_search: &'a ReverseSearch,
    shortcuts: &'a ShortcutsPanel,
    input: &'a InputState,
    width: u16,
    height: u16,
) -> InlinePopup<'a> {
    let inner_w = screen::transcript_width(width);
    let diffs = agent.diffs().filter(|d| diff.is_open() && !d.is_empty());
    if let Some(wizard) = &setup.wizard {
        InlinePopup::Wizard(wizard)
    } else if let Some(fr) = &setup.first_run {
        InlinePopup::Selection(first_run_view::render_first_run_lines(fr, inner_w))
    } else if let Some(prompt) = agent.install_prompt() {
        InlinePopup::InstallPrompt(prompt)
    } else if let Some(picker) = agent.picker() {
        InlinePopup::AgentPicker(picker)
    } else if let Some(picker) = agent.config_picker() {
        InlinePopup::Selection(picker.panel(inner_w))
    } else if let Some(panel) = agent.selection(inner_w) {
        InlinePopup::Selection(panel)
    } else if agent.changes.listing() {
        InlinePopup::Selection(agent.changes.panel(inner_w,height))
    } else if let Some(diffs) = diffs {
        InlinePopup::Diff(diff, diffs, usize::from(height))
    } else if reverse_search.is_active() {
        InlinePopup::ModalLines(reverse_search.render_lines(input.history(), inner_w))
    } else if shortcuts.is_open() {
        InlinePopup::ModalLines(shortcuts.render_lines(inner_w))
    } else if complete.is_open() {
        InlinePopup::FileComplete(complete)
    } else if menu.is_open() {
        InlinePopup::CommandMenu(menu)
    } else {
        let max_rows = usize::from(height.saturating_sub(4)).max(1);
        let lines = agent.panel_lines(inner_w, max_rows);
        if lines.is_empty() {
            InlinePopup::None
        } else {
            InlinePopup::Lines(lines)
        }
    }
}

fn sync_popups(ctx: &mut UiContext<'_>) {
    if ctx.input.in_history_mode() {
        ctx.menu.close();
        ctx.complete.close();
        return;
    }
    ctx.menu.sync_from_input(ctx.input.lines());
    let (row, col) = ctx.input.cursor();
    ctx.complete.sync_from_input(row, ctx.input.current_line(), col, ctx.cwd);
}

fn print_entries(
    terminal: &mut InlineTerminal,
    history: &mut Vec<Line<'static>>,
    last_was_sep: &mut bool,
    entries: &[TranscriptEntry],
) -> io::Result<()> {
    insert_lines(terminal, history, render_entries(entries, true, last_was_sep))
}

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
