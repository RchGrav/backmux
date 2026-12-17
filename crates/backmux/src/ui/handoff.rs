//! Hands the real terminal to a Backmux command that needs it (`/attach`,
//! `/shell`, `/manager`, and the others `registry::needs_terminal` names),
//! then takes the terminal back.
//!
//! The interface enables raw mode and bracketed paste (never mouse capture
//! or keyboard enhancement); handoff disables bracketed paste and raw mode so
//! the child command receives a clean terminal.

use std::fs;
use std::io::{self, Write};
use std::os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use crate::AtomicU64;
use std::sync::atomic::Ordering;

use crossterm::cursor::{self, Show};
use crossterm::event::{DisableBracketedPaste, EnableBracketedPaste};
use crossterm::execute;
use crossterm::terminal::{disable_raw_mode, enable_raw_mode};
use ratatui::backend::CrosstermBackend;
use ratatui::Terminal;

use super::commands::TranscriptEntry;
use super::exec::append_exit_status;
use super::format_ui::sanitize_agent_text;

static WRAP_SEQ: AtomicU64 = AtomicU64::new(0);

/// Scratch directory holding `xdg-open` / `open` wrappers that route browser
/// sign-in URLs through `backmux _open-url` (working on WSL, macOS, and Linux).
struct BrowserWrapGuard {
    dir: PathBuf,
    pid_dir: PathBuf,
    browser_bin: PathBuf,
    wrapped_path: String,
}

impl BrowserWrapGuard {
    fn create(store_dir: Option<&Path>) -> Option<Self> {
        // The wrapper runs under a shell. Name this interface explicitly.
        #[cfg(target_os = "linux")]
        let exe = PathBuf::from(format!("/proc/{}/exe", std::process::id()));
        #[cfg(not(target_os = "linux"))]
        let exe = super::agent_cmd::resolve_unchanged_self_exe().ok()?;
        let orig_path = std::env::var("PATH").unwrap_or_default();
        cleanup_stale_browser_wraps(store_dir);
        Self::create_with(&exe, &orig_path, store_dir)
    }

    fn create_with(exe: &Path, orig_path: &str, store_dir: Option<&Path>) -> Option<Self> {
        let seq = WRAP_SEQ.fetch_add(1, Ordering::Relaxed);
        let pid = std::process::id();
        // Per-interface folder `<store>/auth-wrap/<pid>/<seq>` so concurrent
        // interfaces never race on removing a shared parent directory.
        let pid_dir = if let Some(store) = store_dir {
            let root = store.join("auth-wrap");
            let _ = fs::DirBuilder::new().mode(0o700).recursive(true).create(&root);
            root.join(pid.to_string())
        } else {
            std::env::temp_dir().join(format!("backmux-auth-wrap-{pid}"))
        };
        let _ = fs::DirBuilder::new().mode(0o700).recursive(true).create(&pid_dir);
        let dir = pid_dir.join(seq.to_string());
        fs::DirBuilder::new().mode(0o700).create(&dir).ok()?;
        let q_path = sh_single_quote(orig_path);
        let q_exe = sh_single_quote(&exe.to_string_lossy());
        // Unset BROWSER before invoking `_open-url` so native-Linux `xdg-open`
        // cannot recurse back into this shim via `$BROWSER`.
        let script = format!(
            "#!/bin/sh\nunset BROWSER\nPATH={q_path}\nexport PATH\nexec {q_exe} _open-url \"$1\"\n"
        );
        for name in ["xdg-open", "open"] {
            let p = dir.join(name);
            if fs::write(&p, &script).is_err()
                || fs::set_permissions(&p, fs::Permissions::from_mode(0o755)).is_err()
            {
                let _ = fs::remove_dir_all(&dir);
                let _ = fs::remove_dir(&pid_dir);
                return None;
            }
        }
        let wrapped_path = if orig_path.is_empty() {
            dir.to_string_lossy().into_owned()
        } else {
            format!("{}:{orig_path}", dir.display())
        };
        let browser_bin = dir.join("xdg-open");
        Some(Self {
            dir,
            pid_dir,
            browser_bin,
            wrapped_path,
        })
    }
}

impl Drop for BrowserWrapGuard {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
        // Remove only this process's per-interface folder if empty; never remove
        // the shared `auth-wrap` root while another interface may be creating in it.
        let _ = fs::remove_dir(&self.pid_dir);
    }
}

/// Removes stale browser-shim directories left behind by crashed processes
/// (dead PID, owned by the current effective UID) and this process's empty
/// per-interface folder. Never removes the shared `auth-wrap` root directory.
pub fn cleanup_stale_browser_wraps(store_dir: Option<&Path>) {
    let pid = std::process::id();
    if let Some(store) = store_dir {
        let root = store.join("auth-wrap");
        let _ = fs::remove_dir(root.join(pid.to_string()));
        sweep_wrap_parent(&root, "");
    }
    let tmp = std::env::temp_dir();
    let _ = fs::remove_dir(tmp.join(format!("backmux-auth-wrap-{pid}")));
    sweep_wrap_parent(&tmp, "backmux-auth-wrap-");
}

fn sweep_wrap_parent(parent: &Path, prefix: &str) {
    let Ok(entries) = fs::read_dir(parent) else {
        return;
    };
    let me = unsafe { libc::geteuid() };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(name_str) = name.to_str() else {
            continue;
        };
        let Some(rest) = name_str.strip_prefix(prefix) else {
            continue;
        };
        let pid_str = rest.split_once('-').map_or(rest, |(p, _)| p);
        let Ok(pid) = pid_str.parse::<libc::pid_t>() else {
            continue;
        };
        if pid <= 0 {
            continue;
        }
        // Only clean up directories whose owner process no longer exists.
        let alive = unsafe { libc::kill(pid, 0) == 0 }
            || io::Error::last_os_error().raw_os_error() != Some(libc::ESRCH);
        if alive {
            continue;
        }
        let path = entry.path();
        let Ok(meta) = fs::symlink_metadata(&path) else {
            continue;
        };
        if meta.is_dir() && meta.uid() == me {
            let _ = fs::remove_dir_all(&path);
        }
    }
}

fn sanitize_header(header: &str) -> String {
    sanitize_agent_text(header).replace('\n', " ")
}

fn sh_single_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}

/// Clears the inline viewport, runs `program` with `args` and `env` on the
/// real terminal, and waits for it. Returns `(exit_code, transcript_entries)`.
pub fn run_program_on_terminal(
    terminal: &mut Terminal<CrosstermBackend<io::Stdout>>,
    program: &Path,
    args: &[String],
    env: &[(String, String)],
    cwd: &Path,
) -> io::Result<(Option<i32>, Vec<TranscriptEntry>)> {
    run_program_inner(terminal, program, args, env, cwd, None, false, true, None)
}

/// Runs a local harness sign-in command on the real terminal with a temporary
/// `xdg-open`/`open`/`BROWSER` wrapper routing browser URLs through
/// `backmux _open-url` (supporting WSL `rundll32`, macOS `open`, and Linux
/// `xdg-open`). Prints sanitized `header` to the terminal before launching and
/// avoids cluttering the transcript on nonzero exit/Ctrl-C.
#[allow(clippy::too_many_arguments)]
pub fn run_signin_on_terminal(
    terminal: &mut Terminal<CrosstermBackend<io::Stdout>>,
    program: &Path,
    args: &[String],
    env: &[(String, String)],
    cwd: &Path,
    store_dir: Option<&Path>,
    header: &str,
) -> io::Result<(Option<i32>, Vec<TranscriptEntry>)> {
    run_program_inner(terminal, program, args, env, cwd, store_dir, true, false, Some(header))
}

#[allow(clippy::too_many_arguments)]
fn run_program_inner(
    terminal: &mut Terminal<CrosstermBackend<io::Stdout>>,
    program: &Path,
    args: &[String],
    env: &[(String, String)],
    cwd: &Path,
    store_dir: Option<&Path>,
    wrap_browser: bool,
    record_exit: bool,
    header: Option<&str>,
) -> io::Result<(Option<i32>, Vec<TranscriptEntry>)> {
    terminal.clear()?;
    execute!(io::stdout(), DisableBracketedPaste, Show)?;
    disable_raw_mode()?;

    if let Some(h) = header {
        let clean = sanitize_header(h);
        let mut out = io::stdout();
        let _ = writeln!(out, "{clean}");
        let _ = out.flush();
    }

    let _wrap = wrap_browser
        .then(|| BrowserWrapGuard::create(store_dir))
        .flatten();
    let mut entries = Vec::new();
    let mut exit_code = None;
    let mut command = Command::new(program);
    command.args(args).current_dir(cwd);
    if let Some(w) = &_wrap {
        command.env("PATH", &w.wrapped_path);
        command.env("BROWSER", &w.browser_bin);
    }
    for (k, v) in env {
        command.env(k, v);
    }
    let _ignored = KeyboardSignalsIgnored::new();
    match spawn_with_default_signals(&mut command).and_then(|mut c| c.wait()) {
        Ok(status) => {
            exit_code = status.code();
            if record_exit {
                append_exit_status(&mut entries, status);
            }
        }
        Err(e) => entries.push(TranscriptEntry::Notice(format!(
            "Failed to run {}: {e}",
            program.display()
        ))),
    }

    enable_raw_mode()?;
    execute!(io::stdout(), EnableBracketedPaste)?;
    start_on_fresh_line()?;
    Ok((exit_code, entries))
}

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
    let exe = match super::agent_cmd::resolve_unchanged_self_exe() {
        Ok(exe) => exe,
        Err(e) => return Ok(vec![TranscriptEntry::Notice(e)]),
    };
    let mut full = Vec::with_capacity(1 + args.len());
    full.push(cmd.to_string());
    full.extend(args.iter().cloned());
    let (_, entries) = run_program_on_terminal(terminal, &exe, &full, &[], cwd)?;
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn browser_shim_unsets_browser_and_restores_path_to_prevent_recursion() {
        let tmp = std::env::temp_dir().join(format!("bm-shim-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);
        let store = tmp.join("store");
        let bin = tmp.join("orig-bin");
        fs::create_dir_all(&store).unwrap();
        fs::create_dir_all(&bin).unwrap();

        let log = tmp.join("invoked.txt");
        let fake_bm = tmp.join("fake-backmux");
        fs::write(
            &fake_bm,
            format!(
                "#!/bin/sh\nprintf 'ARGS=%s|%s\\nBROWSER=%s\\nPATH=%s\\n' \"$1\" \"$2\" \"${{BROWSER:-<unset>}}\" \"$PATH\" > {}\n",
                sh_single_quote(&log.to_string_lossy())
            ),
        )
        .unwrap();
        fs::set_permissions(&fake_bm, fs::Permissions::from_mode(0o755)).unwrap();

        let orig_path = format!("{}:/usr/bin:/bin", bin.display());
        let guard = BrowserWrapGuard::create_with(&fake_bm, &orig_path, Some(&store)).unwrap();
        let shim_dir = guard.dir.clone();
        assert!(shim_dir.exists());

        let status = Command::new(&guard.browser_bin)
            .arg("https://example.test/auth?a=1&b=2")
            .env("PATH", &guard.wrapped_path)
            .env("BROWSER", &guard.browser_bin)
            .status()
            .unwrap();
        assert!(status.success());

        let out = fs::read_to_string(&log).unwrap();
        assert!(out.contains("ARGS=_open-url|https://example.test/auth?a=1&b=2"), "{out}");
        assert!(out.contains("BROWSER=<unset>"), "shim must unset BROWSER: {out}");
        assert!(out.contains(&format!("PATH={orig_path}")), "shim must restore PATH: {out}");

        drop(guard);
        assert!(!shim_dir.exists(), "Drop must remove shim dir");
        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn cleanup_stale_browser_wraps_removes_dead_pid_dirs_and_keeps_live_ones() {
        let tmp = std::env::temp_dir().join(format!("bm-sweep-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);
        let store = tmp.join("store");
        let root = store.join("auth-wrap");
        // Spawn and reap a child to get a guaranteed-dead PID.
        let mut child = Command::new("/bin/sh").args(["-c", "exit 0"]).spawn().unwrap();
        let dead_pid = child.id();
        let _ = child.wait();
        let dead_dir = root.join(format!("{dead_pid}")).join("0");
        let live_dir = root.join(format!("{}", std::process::id())).join("0");
        fs::create_dir_all(&dead_dir).unwrap();
        fs::create_dir_all(&live_dir).unwrap();
        fs::write(dead_dir.join("xdg-open"), "#!/bin/sh\n").unwrap();

        cleanup_stale_browser_wraps(Some(&store));
        assert!(!root.join(format!("{dead_pid}")).exists(), "stale dead-PID shim dir must be swept");
        assert!(live_dir.exists(), "live-PID shim dir must be kept");
        assert!(root.exists(), "shared auth-wrap root must stay intact for concurrent interfaces");

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn sanitize_header_strips_ansi_osc_and_newlines() {
        assert_eq!(
            sanitize_header("Signing in \x1b[31m\x1b]0;TITLE\x07to\nAgent"),
            "Signing in to Agent"
        );
    }
}
