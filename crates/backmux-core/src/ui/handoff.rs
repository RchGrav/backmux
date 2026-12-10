//! Hands the real terminal to a Backmux command that needs it (`/attach`,
//! `/shell`, `/manager`, and the others `registry::needs_terminal` names),
//! then takes the terminal back.
//!
//! The interface enables raw mode and bracketed paste (never mouse capture
//! or keyboard enhancement); handoff disables bracketed paste and raw mode so
//! the child command receives a clean terminal.

use std::io::{self, Write};
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::Command;

use crossterm::cursor::{self, Show};
use crossterm::event::{DisableBracketedPaste, EnableBracketedPaste};
use crossterm::execute;
use crossterm::terminal::{disable_raw_mode, enable_raw_mode};
use ratatui::backend::CrosstermBackend;
use ratatui::Terminal;

use super::commands::TranscriptEntry;
use super::exec::append_exit_status;

/// Clears the inline viewport, runs `backmux <cmd> <args>` with the real
/// terminal as its stdin, stdout, and stderr, and waits for it. Returns the
/// transcript entries to print after it: a notice for a nonzero exit status
/// or a failure to start.
///
/// The caller must create a new inline viewport afterwards: the old one's
/// position no longer matches the screen.
pub fn run_on_terminal(
    terminal: &mut Terminal<CrosstermBackend<io::Stdout>>,
    cmd: &str,
    args: &[String],
    cwd: &Path,
) -> io::Result<Vec<TranscriptEntry>> {
    // Clear from the viewport's top row down and leave the cursor there, so
    // the command's output starts where the input rules were.
    terminal.clear()?;
    execute!(io::stdout(), DisableBracketedPaste, Show)?;
    disable_raw_mode()?;

    let mut entries = Vec::new();
    match std::env::current_exe() {
        Ok(exe) => {
            let mut command = Command::new(exe);
            command.arg(cmd).args(args).current_dir(cwd);
            let _ignored = KeyboardSignalsIgnored::new();
            match spawn_with_default_signals(&mut command).and_then(|mut c| c.wait()) {
                Ok(status) => append_exit_status(&mut entries, status),
                Err(e) => entries.push(TranscriptEntry::Notice(format!(
                    "Failed to run backmux {cmd}: {e}"
                ))),
            }
        }
        Err(e) => entries.push(TranscriptEntry::Notice(format!(
            "Failed to resolve backmux executable: {e}"
        ))),
    }

    enable_raw_mode()?;
    execute!(io::stdout(), EnableBracketedPaste)?;
    start_on_fresh_line()?;
    Ok(entries)
}

/// Spawns `command` with SIGINT and SIGQUIT at their default actions. The
/// interface ignores both while the command runs, and an ignored signal
/// stays ignored across exec, so the child restores them before exec.
fn spawn_with_default_signals(command: &mut Command) -> io::Result<std::process::Child> {
    // SAFETY: the closure runs in the child between fork and exec and calls
    // only signal(2), which is async-signal-safe.
    unsafe {
        command.pre_exec(|| {
            libc::signal(libc::SIGINT, libc::SIG_DFL);
            libc::signal(libc::SIGQUIT, libc::SIG_DFL);
            Ok(())
        });
    }
    command.spawn()
}

/// Ignores SIGINT and SIGQUIT in the interface while a command owns the
/// terminal. Out of raw mode, Ctrl-C and Ctrl-\ signal the whole foreground
/// process group; the command must get them and the interface must survive.
/// Restores the previous actions on drop.
struct KeyboardSignalsIgnored {
    saved: [(libc::c_int, libc::sigaction); 2],
}

impl KeyboardSignalsIgnored {
    fn new() -> Self {
        let mut saved = [libc::SIGINT, libc::SIGQUIT].map(|sig| {
            // SAFETY: sigaction is plain data; all-zero is a valid value.
            (sig, unsafe { std::mem::zeroed::<libc::sigaction>() })
        });
        for (sig, old) in &mut saved {
            // SAFETY: `ignore` and `old` are valid sigaction structs.
            unsafe {
                let mut ignore: libc::sigaction = std::mem::zeroed();
                ignore.sa_sigaction = libc::SIG_IGN;
                libc::sigemptyset(&mut ignore.sa_mask);
                libc::sigaction(*sig, &ignore, old);
            }
        }
        Self { saved }
    }
}

impl Drop for KeyboardSignalsIgnored {
    fn drop(&mut self) {
        for (sig, old) in &self.saved {
            // SAFETY: `old` holds the action that sigaction returned earlier.
            unsafe {
                libc::sigaction(*sig, old, std::ptr::null_mut());
            }
        }
    }
}

/// Moves the cursor to the start of the next line when the command left it
/// mid-line, so the new viewport does not draw over the command's last line.
fn start_on_fresh_line() -> io::Result<()> {
    let mut out = io::stdout();
    if cursor::position().map_or(true, |(col, _)| col != 0) {
        write!(out, "\r\n")?;
    }
    out.flush()
}
