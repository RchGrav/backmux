//! Built-in slash commands, `!` shell commands, key reference, and submission handling.

use std::path::Path;
use std::process::{Command, Stdio};

use super::status::AgentStatus;

/// One row in the `/help` key reference table.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KeyHelpRow {
    pub key: &'static str,
    pub action: &'static str,
}

/// Key bindings shown by `/help` (mirrors `docs/backmux-interface-plan.md`, section 2).
pub const KEY_HELP_ROWS: &[KeyHelpRow] = &[
    KeyHelpRow {
        key: "Enter",
        action: "Send the input",
    },
    KeyHelpRow {
        key: "Ctrl-J / Shift-Enter",
        action: "New line in the input",
    },
    KeyHelpRow {
        key: "Up / Down",
        action: "Previous or next input",
    },
    KeyHelpRow {
        key: "Esc Esc",
        action: "Clear non-empty input",
    },
    KeyHelpRow {
        key: "Ctrl-D (empty input)",
        action: "Exit the interface",
    },
];

/// Built-in commands available in the interface shell.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CommandHelpRow {
    pub name: &'static str,
    pub description: &'static str,
}

pub const COMMAND_HELP_ROWS: &[CommandHelpRow] = &[
    CommandHelpRow {
        name: "/help",
        description: "Show keys and available commands",
    },
    CommandHelpRow {
        name: "/exit",
        description: "Leave the interface (alias: /quit)",
    },
    CommandHelpRow {
        name: "!<command>",
        description: "Run a shell command in the working directory",
    },
];

/// Styled kind of a transcript entry printed above the input rules.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TranscriptEntry {
    UserMessage(String),
    Notice(String),
    Heading(String),
    Plain(String),
}

/// Result of handling one submitted line from the input box.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CommandAction {
    Exit,
    Append(Vec<TranscriptEntry>),
}

/// Handles one submitted input string in the current session context.
pub fn handle_submission(
    input: &str,
    cwd: &Path,
    attached_agent: Option<&AgentStatus>,
) -> CommandAction {
    let trimmed = input.trim();
    if let Some(rest) = trimmed.strip_prefix('!') {
        return CommandAction::Append(run_shell_command(trimmed, rest.trim(), cwd));
    }

    if trimmed.starts_with('/') {
        let cmd = trimmed.split_whitespace().next().unwrap_or("");
        return match cmd {
            "/exit" | "/quit" => CommandAction::Exit,
            "/help" => CommandAction::Append(build_help_entries()),
            other => CommandAction::Append(vec![
                TranscriptEntry::UserMessage(trimmed.to_string()),
                TranscriptEntry::Notice(format!(
                    "Unknown command '{other}'. Run /help to list available commands."
                )),
            ]),
        };
    }

    if attached_agent.is_none() {
        return CommandAction::Append(vec![
            TranscriptEntry::UserMessage(input.to_string()),
            TranscriptEntry::Notice(
                "No agent is attached. Run /help for available commands, !<command> for a shell command, or /exit to quit."
                    .to_string(),
            ),
        ]);
    }

    CommandAction::Append(vec![TranscriptEntry::UserMessage(input.to_string())])
}

/// Runs a `!CMD` shell command via `$SHELL -c` (or `/bin/sh -c`) in `cwd`
/// and returns transcript entries with its output and any nonzero exit status.
pub fn run_shell_command(raw_input: &str, cmd: &str, cwd: &Path) -> Vec<TranscriptEntry> {
    let mut entries = vec![TranscriptEntry::UserMessage(raw_input.to_string())];
    if cmd.is_empty() {
        entries.push(TranscriptEntry::Notice(
            "Usage: !<command> to run a shell command.".to_string(),
        ));
        return entries;
    }

    let shell = std::env::var("SHELL")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| "/bin/sh".to_string());

    let output = match Command::new(&shell)
        .arg("-c")
        .arg(cmd)
        .current_dir(cwd)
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

    if !output.status.success() {
        let msg = match output.status.code() {
            Some(code) => format!("exit status {code}"),
            None => format!("command terminated ({})", output.status),
        };
        entries.push(TranscriptEntry::Notice(msg));
    }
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

/// Builds the `/help` transcript block containing the key table and commands.
pub fn build_help_entries() -> Vec<TranscriptEntry> {
    let mut out = Vec::new();
    out.push(TranscriptEntry::Heading("Keys".to_string()));
    for row in KEY_HELP_ROWS {
        out.push(TranscriptEntry::Plain(format!(
            "  {:<22} {}",
            row.key, row.action
        )));
    }
    out.push(TranscriptEntry::Heading("Commands".to_string()));
    for row in COMMAND_HELP_ROWS {
        out.push(TranscriptEntry::Plain(format!(
            "  {:<22} {}",
            row.name, row.description
        )));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn test_cwd() -> PathBuf {
        std::env::temp_dir()
    }

    #[test]
    fn exit_and_quit_return_exit() {
        let cwd = test_cwd();
        assert_eq!(handle_submission("/exit", &cwd, None), CommandAction::Exit);
        assert_eq!(handle_submission("/quit", &cwd, None), CommandAction::Exit);
        assert_eq!(
            handle_submission("  /exit  ", &cwd, None),
            CommandAction::Exit
        );
    }

    #[test]
    fn help_lists_keys_and_commands() {
        let cwd = test_cwd();
        let CommandAction::Append(entries) = handle_submission("/help", &cwd, None) else {
            panic!("expected Append for /help");
        };
        let joined: String = entries
            .iter()
            .map(|e| match e {
                TranscriptEntry::Heading(s)
                | TranscriptEntry::Plain(s)
                | TranscriptEntry::Notice(s)
                | TranscriptEntry::UserMessage(s) => s.as_str(),
            })
            .collect::<Vec<_>>()
            .join("\n");
        assert!(joined.contains("Enter"));
        assert!(joined.contains("Ctrl-J"));
        assert!(joined.contains("Esc Esc"));
        assert!(joined.contains("/help"));
        assert!(joined.contains("/exit"));
        assert!(joined.contains("!<command>"));
    }

    #[test]
    fn plain_text_without_agent_returns_notice() {
        let cwd = test_cwd();
        let CommandAction::Append(entries) = handle_submission("hello world", &cwd, None) else {
            panic!("expected Append for plain text");
        };
        assert_eq!(
            entries[0],
            TranscriptEntry::UserMessage("hello world".to_string())
        );
        match &entries[1] {
            TranscriptEntry::Notice(msg) => {
                assert!(msg.contains("No agent is attached"));
                assert!(msg.contains("/help"));
            }
            other => panic!("expected Notice, got {other:?}"),
        }
    }

    #[test]
    fn unknown_slash_command_reports_error() {
        let cwd = test_cwd();
        let CommandAction::Append(entries) = handle_submission("/bogus", &cwd, None) else {
            panic!("expected Append");
        };
        assert!(matches!(&entries[1], TranscriptEntry::Notice(m) if m.contains("/bogus")));
    }

    #[test]
    fn bang_runs_shell_command_and_captures_stdout() {
        let cwd = test_cwd();
        let CommandAction::Append(entries) = handle_submission("!echo hi-from-bang", &cwd, None)
        else {
            panic!("expected Append");
        };
        assert_eq!(
            entries[0],
            TranscriptEntry::UserMessage("!echo hi-from-bang".to_string())
        );
        assert!(entries.contains(&TranscriptEntry::Plain("hi-from-bang".to_string())));
        assert!(!entries
            .iter()
            .any(|e| matches!(e, TranscriptEntry::Notice(m) if m.contains("exit status"))));
    }

    #[test]
    fn bang_reports_stderr_and_nonzero_exit_status() {
        let cwd = test_cwd();
        let CommandAction::Append(entries) =
            handle_submission("!echo boom >&2; exit 7", &cwd, None)
        else {
            panic!("expected Append");
        };
        assert!(entries.contains(&TranscriptEntry::Plain("boom".to_string())));
        assert!(entries
            .iter()
            .any(|e| matches!(e, TranscriptEntry::Notice(m) if m.contains("exit status 7"))));
    }

    #[test]
    fn bare_bang_prints_usage_notice() {
        let cwd = test_cwd();
        let CommandAction::Append(entries) = handle_submission("!   ", &cwd, None) else {
            panic!("expected Append");
        };
        assert!(matches!(&entries[1], TranscriptEntry::Notice(m) if m.contains("Usage: !<command>")));
    }
}
