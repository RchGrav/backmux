//! Built-in slash commands, submission routing, and key reference.

use std::path::Path;

use super::exec::{run_backmux_cli, run_shell_command, split_command_args};
use super::registry::find_backmux_command;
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
        action: "Send the input (or run/complete menu item)",
    },
    KeyHelpRow {
        key: "Ctrl-J / Shift-Enter",
        action: "New line in the input",
    },
    KeyHelpRow {
        key: "Up / Down",
        action: "Previous/next input or menu item",
    },
    KeyHelpRow {
        key: "/ (at start)",
        action: "Open command menu, filtered as you type",
    },
    KeyHelpRow {
        key: "@",
        action: "Complete a file name from the working folder",
    },
    KeyHelpRow {
        key: "Tab",
        action: "Accept a completion",
    },
    KeyHelpRow {
        key: "Esc",
        action: "Close an open menu or completion popup",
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

/// Built-in command overview shown by `/help`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CommandHelpRow {
    pub name: &'static str,
    pub description: &'static str,
}

pub const COMMAND_HELP_ROWS: &[CommandHelpRow] = &[
    CommandHelpRow {
        name: "/help [topic]",
        description: "Show interface keys or a Backmux help topic",
    },
    CommandHelpRow {
        name: "/<command> [args]",
        description: "Run any Backmux CLI command (type / for the menu)",
    },
    CommandHelpRow {
        name: "/wizard",
        description: "Open the first-run setup wizard",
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
        return handle_slash_command(trimmed, cwd);
    }

    if attached_agent.is_none() {
        return CommandAction::Append(vec![
            TranscriptEntry::UserMessage(input.to_string()),
            TranscriptEntry::Notice(
                "No agent is attached. Type / for commands, !<command> for a shell command, or /exit to quit."
                    .to_string(),
            ),
        ]);
    }

    CommandAction::Append(vec![TranscriptEntry::UserMessage(input.to_string())])
}

fn handle_slash_command(trimmed: &str, cwd: &Path) -> CommandAction {
    let tokens = match split_command_args(trimmed) {
        Ok(t) => t,
        Err(msg) => {
            return CommandAction::Append(vec![
                TranscriptEntry::UserMessage(trimmed.to_string()),
                TranscriptEntry::Notice(format!("Invalid command syntax: {msg}")),
            ]);
        }
    };
    let Some(first) = tokens.first() else {
        return CommandAction::Append(Vec::new());
    };
    let cmd = first.strip_prefix('/').unwrap_or(first.as_str());
    let args = &tokens[1..];

    match cmd {
        "exit" | "quit" => return CommandAction::Exit,
        "help" if args.is_empty() => return CommandAction::Append(build_help_entries()),
        "wizard" => {
            return CommandAction::Append(vec![
                TranscriptEntry::UserMessage(trimmed.to_string()),
                TranscriptEntry::Notice(
                    "The first-run setup wizard is not yet available in this build.".to_string(),
                ),
            ]);
        }
        _ => {}
    }

    if find_backmux_command(cmd).is_none() {
        return CommandAction::Append(vec![
            TranscriptEntry::UserMessage(trimmed.to_string()),
            TranscriptEntry::Notice(format!(
                "Unknown command '/{cmd}'. Type / to browse commands or run /help."
            )),
        ]);
    }

    if let Some(guidance) = interactive_command_guidance(cmd, args) {
        return CommandAction::Append(vec![
            TranscriptEntry::UserMessage(trimmed.to_string()),
            TranscriptEntry::Notice(guidance.to_string()),
        ]);
    }

    CommandAction::Append(run_backmux_cli(trimmed, cmd, args, cwd))
}

fn wants_help(args: &[String]) -> bool {
    args.iter().any(|a| a == "-h" || a == "--help")
}

/// Returns guidance for interactive or indefinitely streaming CLI commands that
/// cannot run cleanly with captured stdio inside the transcript.
fn interactive_command_guidance(cmd: &str, args: &[String]) -> Option<&'static str> {
    if wants_help(args) {
        return None;
    }
    match cmd {
        "shell" => Some(
            "Interactive '/shell' requires a terminal. Run 'backmux shell' directly or press Ctrl-Space c to open a new pane.",
        ),
        "attach" | "console" => Some(
            "Interactive '/attach' requires a terminal. Run 'backmux attach <target>' directly or press Ctrl-Space r in Backmux.",
        ),
        "call" => Some(
            "Interactive '/call' attaches to a terminal. Use /detach <program> to run in the background, or run 'backmux call ...' directly.",
        ),
        "manager" if args.is_empty() => Some(
            "Interactive '/manager' requires a terminal. Use '/manager list' (or another subcommand) here, or press Ctrl-Space r in Backmux.",
        ),
        "tail" => Some(
            "Streaming '/tail' follows output indefinitely. Use '/logs <target>' here, or run 'backmux tail <target>' in a terminal.",
        ),
        "acp" => Some(
            "Command '/acp' speaks JSON-RPC over stdin/stdout for editors. Run 'backmux acp ...' from an editor or terminal.",
        ),
        "mcp" if args.is_empty() || args[0].starts_with('-') => Some(
            "Command '/mcp' without a subcommand serves JSON-RPC over stdin/stdout. Use '/mcp ls', '/mcp add ...', or '/mcp rm <name>' here.",
        ),
        _ => None,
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
        assert!(joined.contains("/ (at start)"));
        assert!(joined.contains("Tab"));
        assert!(joined.contains("/help"));
        assert!(joined.contains("/exit"));
        assert!(joined.contains("!<command>"));
    }

    #[test]
    fn interactive_commands_print_guidance_without_hanging() {
        let cwd = test_cwd();
        for cmd in ["/shell", "/attach foo", "/manager", "/tail foo", "/acp"] {
            let CommandAction::Append(entries) = handle_submission(cmd, &cwd, None) else {
                panic!("expected Append for {cmd}");
            };
            assert!(
                matches!(entries.get(1), Some(TranscriptEntry::Notice(_))),
                "expected guidance notice for {cmd}, got {entries:?}"
            );
        }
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
        assert!(matches!(
            &entries[1],
            TranscriptEntry::Notice(m) if m.contains("No agent is attached")
        ));
    }

    #[test]
    fn unknown_slash_command_reports_error() {
        let cwd = test_cwd();
        let CommandAction::Append(entries) = handle_submission("/bogus", &cwd, None) else {
            panic!("expected Append");
        };
        assert!(matches!(&entries[1], TranscriptEntry::Notice(m) if m.contains("/bogus")));
    }
}
