//! Argument splitting and subprocess execution for slash commands and `!CMD`.

use std::path::Path;
use std::process::{Command, ExitStatus, Stdio};

use super::commands::TranscriptEntry;

/// Splits shell-like quoted words safely without invoking a shell.
///
/// Supports single quotes (`'...'`), double quotes (`"..."` with `\"`, `\\`,
/// `\n`, `\t`), and backslash escapes outside quotes.
pub fn split_command_args(input: &str) -> Result<Vec<String>, String> {
    let mut words = Vec::new();
    let mut current = String::new();
    let mut in_word = false;
    let mut chars = input.chars().peekable();

    while let Some(c) = chars.next() {
        match c {
            c if c.is_whitespace() => {
                if in_word {
                    words.push(std::mem::take(&mut current));
                    in_word = false;
                }
            }
            '\'' => {
                in_word = true;
                let mut closed = false;
                for next in chars.by_ref() {
                    if next == '\'' {
                        closed = true;
                        break;
                    }
                    current.push(next);
                }
                if !closed {
                    return Err("unterminated single quote".to_string());
                }
            }
            '"' => {
                in_word = true;
                let mut closed = false;
                while let Some(next) = chars.next() {
                    if next == '"' {
                        closed = true;
                        break;
                    }
                    if next == '\\' {
                        match chars.next() {
                            Some('"') => current.push('"'),
                            Some('\\') => current.push('\\'),
                            Some('n') => current.push('\n'),
                            Some('t') => current.push('\t'),
                            Some(other) => {
                                current.push('\\');
                                current.push(other);
                            }
                            None => return Err("unterminated escape in double quote".to_string()),
                        }
                    } else {
                        current.push(next);
                    }
                }
                if !closed {
                    return Err("unterminated double quote".to_string());
                }
            }
            '\\' => {
                in_word = true;
                match chars.next() {
                    Some(escaped) => current.push(escaped),
                    None => return Err("trailing backslash".to_string()),
                }
            }
            other => {
                in_word = true;
                current.push(other);
            }
        }
    }
    if in_word {
        words.push(current);
    }
    Ok(words)
}

/// Resolves the shell executable for `!CMD`: uses `$SHELL` when set and
/// non-empty, falling back to `/bin/sh` (never preferring `bash` over `$SHELL`).
pub fn resolve_user_shell(env_shell: Option<&str>) -> String {
    env_shell
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(String::from)
        .unwrap_or_else(|| "/bin/sh".to_string())
}

/// Runs a Backmux CLI subcommand directly via `current_exe()` without a shell.
#[cfg(not(test))]
pub fn run_backmux_cli(
    raw_input: &str,
    cmd: &str,
    args: &[String],
    cwd: &Path,
    term_width: u16,
) -> Vec<TranscriptEntry> {
    let mut entries = vec![TranscriptEntry::UserMessage(raw_input.to_string())];
    let exe = match std::env::current_exe() {
        Ok(p) => p,
        Err(e) => {
            entries.push(TranscriptEntry::Notice(format!(
                "Failed to resolve backmux executable: {e}"
            )));
            return entries;
        }
    };

    let output = match Command::new(&exe)
        .arg(cmd)
        .args(args)
        .current_dir(cwd)
        .env("COLUMNS", term_width.max(40).to_string())
        .stdin(Stdio::null())
        .output()
    {
        Ok(out) => out,
        Err(e) => {
            entries.push(TranscriptEntry::Notice(format!(
                "Failed to run backmux {cmd}: {e}"
            )));
            return entries;
        }
    };

    append_output_lines(&mut entries, &output.stdout);
    append_output_lines(&mut entries, &output.stderr);
    append_exit_status(&mut entries, output.status);
    entries
}

/// Unit-test stub so tests never recursively execute `current_exe()` (the Rust
/// test harness binary) when submitting a Backmux command.
#[cfg(test)]
pub fn run_backmux_cli(
    raw_input: &str,
    cmd: &str,
    args: &[String],
    _cwd: &Path,
    _term_width: u16,
) -> Vec<TranscriptEntry> {
    let suffix = if args.is_empty() {
        String::new()
    } else {
        format!(" {}", args.join(" "))
    };
    vec![
        TranscriptEntry::UserMessage(raw_input.to_string()),
        TranscriptEntry::Plain(format!("[stub backmux {cmd}{suffix}]")),
    ]
}

/// Runs a `!CMD` shell command via `$SHELL -c` (or `/bin/sh -c`) in `cwd`
/// and returns transcript entries with its output and any nonzero exit status.
pub fn run_shell_command(
    raw_input: &str,
    cmd: &str,
    cwd: &Path,
    term_width: u16,
) -> Vec<TranscriptEntry> {
    let mut entries = vec![TranscriptEntry::UserMessage(raw_input.to_string())];
    if cmd.is_empty() {
        entries.push(TranscriptEntry::Notice(
            "Usage: !<command> to run a shell command.".to_string(),
        ));
        return entries;
    }

    let env_shell = std::env::var("SHELL").ok();
    let shell = resolve_user_shell(env_shell.as_deref());

    let output = match Command::new(&shell)
        .arg("-c")
        .arg(cmd)
        .current_dir(cwd)
        .env("COLUMNS", term_width.max(40).to_string())
        .stdin(Stdio::null())
        .output()
    {
        Ok(out) => out,
        Err(e) => {
            entries.push(TranscriptEntry::Notice(format!(
                "Failed to run shell '{shell}': {e}"
            )));
            return entries;
        }
    };

    append_output_lines(&mut entries, &output.stdout);
    append_output_lines(&mut entries, &output.stderr);
    append_exit_status(&mut entries, output.status);
    entries
}

fn append_output_lines(entries: &mut Vec<TranscriptEntry>, bytes: &[u8]) {
    if bytes.is_empty() {
        return;
    }
    let text = String::from_utf8_lossy(bytes);
    for line in text.lines() {
        entries.push(TranscriptEntry::Plain(line.to_string()));
    }
}

pub(super) fn append_exit_status(entries: &mut Vec<TranscriptEntry>, status: ExitStatus) {
    if !status.success() {
        let msg = match status.code() {
            Some(code) => format!("exit status {code}"),
            None => format!("command terminated ({status})"),
        };
        entries.push(TranscriptEntry::Notice(msg));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn split_command_args_handles_quotes_and_escapes() {
        assert_eq!(
            split_command_args("/send target 'hello world' --text \"a \\\"b\\\"\"").unwrap(),
            vec!["/send", "target", "hello world", "--text", "a \"b\""]
        );
        assert_eq!(
            split_command_args(r"/msg worker hello\ there").unwrap(),
            vec!["/msg", "worker", "hello there"]
        );
        assert!(split_command_args("/send target 'unclosed").is_err());
        assert!(split_command_args("/send target \"unclosed").is_err());
        assert!(split_command_args("/send target \\").is_err());
    }

    #[test]
    fn resolve_user_shell_prefers_shell_env_then_bin_sh() {
        assert_eq!(resolve_user_shell(Some("/bin/zsh")), "/bin/zsh");
        assert_eq!(resolve_user_shell(Some("/usr/bin/fish")), "/usr/bin/fish");
        assert_eq!(resolve_user_shell(Some("  ")), "/bin/sh");
        assert_eq!(resolve_user_shell(Some("")), "/bin/sh");
        assert_eq!(resolve_user_shell(None), "/bin/sh");
    }

    #[test]
    fn run_shell_command_captures_stdout_stderr_and_exit_status() {
        let cwd = std::env::temp_dir();
        let entries = run_shell_command("!echo hi-from-bang", "echo hi-from-bang", &cwd, 80);
        assert!(entries.contains(&TranscriptEntry::Plain("hi-from-bang".to_string())));

        let err_entries = run_shell_command(
            "!echo boom >&2; exit 7",
            "echo boom >&2; exit 7",
            &cwd,
            80,
        );
        assert!(err_entries.contains(&TranscriptEntry::Plain("boom".to_string())));
        assert!(err_entries
            .iter()
            .any(|e| matches!(e, TranscriptEntry::Notice(m) if m.contains("exit status 7"))));
    }
}
