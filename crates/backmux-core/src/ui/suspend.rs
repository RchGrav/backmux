//! `Ctrl-Z` suspend and `fg` (`SIGCONT`) resume for `backmux interface`.
//!
//! Leaves raw mode and bracketed paste cleanly before raising `SIGTSTP`, then
//! restores raw mode and bracketed paste when resumed by `SIGCONT` so the main
//! loop can re-read terminal dimensions and redraw cleanly.

use std::io::{self, Write};

use crossterm::cursor::Show;
use crossterm::event::{
    DisableBracketedPaste, DisableMouseCapture, EnableBracketedPaste,
};
use crossterm::execute;
use crossterm::terminal::{disable_raw_mode, enable_raw_mode};

/// RAII guard that enters raw mode + bracketed paste and restores on drop.
pub(super) struct RawModeGuard;

impl RawModeGuard {
    pub(super) fn enter() -> io::Result<Self> {
        enable_raw_mode()?;
        execute!(io::stdout(), EnableBracketedPaste)?;
        Ok(Self)
    }
}

impl Drop for RawModeGuard {
    fn drop(&mut self) {
        let _ = execute!(io::stdout(), DisableMouseCapture, DisableBracketedPaste, Show);
        let _ = disable_raw_mode();
    }
}

/// Suspends the interface with `SIGTSTP` and restores raw mode + bracketed
/// paste upon `SIGCONT` (`fg`).
pub(super) fn suspend_and_resume() -> io::Result<()> {
    let mut out = io::stdout();
    let _ = execute!(out, DisableMouseCapture, DisableBracketedPaste, Show);
    let _ = disable_raw_mode();
    let _ = out.write_all(b"\r\n");
    let _ = out.flush();

    // SAFETY: Setting `SIGTSTP` to `SIG_DFL` and raising it stops this process
    // until the job-control shell sends `SIGCONT` (`fg`).
    unsafe {
        libc::signal(libc::SIGTSTP, libc::SIG_DFL);
        libc::raise(libc::SIGTSTP);
    }

    enable_raw_mode()?;
    execute!(io::stdout(), EnableBracketedPaste)?;
    Ok(())
}
