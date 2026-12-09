//! Built-in slash commands, submission routing, and key reference.

use std::path::Path;

use super::exec::{run_backmux_cli, run_shell_command, split_command_args};
use super::registry::{find_backmux_command, needs_terminal};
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
        action: "Interrupt the turn; close a menu or panel; previous wizard step",
    },
    KeyHelpRow {
        key: "Esc Esc",
        action: "Clear non-empty input",
    },
    KeyHelpRow {
        key: "Shift-Tab",
        action: "Next value of the agent's mode",
    },
    KeyHelpRow {
        key: "Ctrl-O",
        action: "Open or close the latest tool output or reasoning",
    },
    KeyHelpRow {
        key: "Ctrl-G",
        action: "Open or close the diff panel",
    },
    KeyHelpRow {
        key: "Up / Down, j / k",
        action: "Diff panel: select a file, or scroll the diff",
    },
    KeyHelpRow {
        key: "Tab (diff panel)",
        action: "Diff panel: move between the file list and the diff",
    },
    KeyHelpRow {
        key: "PgUp / PgDn, n / p",
        action: "Diff panel: scroll a page; next or previous hunk",
    },
    KeyHelpRow {
        key: "1-9, Up / Down, Enter",
        action: "Permission request: choose an option",
    },
    KeyHelpRow {
        key: "Esc (permission box)",
        action: "Permission request: reject once",
    },
    KeyHelpRow {
        key: "Ctrl-T",
        action: "Take control of the agent (when watching)",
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
        name: "/agent [harness | id]",
        description: "Start an agent, or attach to a running one",
    },
    CommandHelpRow {
        name: "/diff",
        description: "Show the files the agent changed in this session",
    },
    CommandHelpRow {
        name: "/<harness>:<command>",
        description: "Run the attached agent's own command",
    },
    CommandHelpRow {
        name: "/<command> [args]",
        description: "Run any Backmux CLI command (type / for the menu)",
    },
    CommandHelpRow {
        name: "/wizard",
        description: "Set up Backmux: agents, chat name, remote machine",
    },
    CommandHelpRow {
        name: "/exit",
        description: "Leave the interface (alias: /quit)",
    },
    CommandHelpRow {
        name: "!<command>",
        description: "Run a command with $SHELL in the working directory",
    },
];

/// Styled kind of a transcript entry printed above the input rules.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TranscriptEntry {
    UserMessage(String),
    Notice(String),
    Heading(String),
    Plain(String),
    /// One line of the agent's message text.
    Agent(String),
    /// Dimmed text, such as folded reasoning.
    Dim(String),
    /// A tool call's line: status mark, verb, title, location.
    Tool(super::tools::ToolLine),
}

/// Result of handling one submitted line from the input box.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CommandAction {
    Exit,
    Append(Vec<TranscriptEntry>),
    /// Runs `backmux <cmd> <args>` on the real terminal; `input` is the
    /// submitted line, echoed into the transcript first.
    RunInTerminal {
        input: String,
        cmd: String,
        args: Vec<String>,
    },
    /// Opens the first-run wizard; holds the submitted line to echo.
    Wizard(String),
    /// `/agent ARGS`: start or attach an agent; `input` is echoed first.
    Agent { input: String, args: Vec<String> },
    /// Sends this text to the attached agent as a prompt.
    Prompt(String),
    /// `/diff`: opens or closes the diff panel; holds the submitted line.
    Diff(String),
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

    if let Some(agent) = attached_agent {
        if let Some(rest) = trimmed.strip_prefix(&format!("/{}:", agent.harness)) {
            return CommandAction::Prompt(format!("/{rest}"));
        }
    }

    if trimmed.starts_with('/') {
        return handle_slash_command(trimmed, cwd);
    }

    if attached_agent.is_none() {
        return CommandAction::Append(vec![
            TranscriptEntry::UserMessage(input.to_string()),
            TranscriptEntry::Notice(
                "No agent is attached. Run /agent to start one, type / for commands, !<command> for a shell command, or /exit to quit."
                    .to_string(),
            ),
        ]);
    }

    CommandAction::Prompt(input.trim_end().to_string())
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
        "wizard" if args.is_empty() => return CommandAction::Wizard(trimmed.to_string()),
        "diff" => return CommandAction::Diff(trimmed.to_string()),
        "agent" => {
            return CommandAction::Agent {
                input: trimmed.to_string(),
                args: args.to_vec(),
            }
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

    if let Some(guidance) = protocol_command_guidance(cmd, args) {
        return CommandAction::Append(vec![
            TranscriptEntry::UserMessage(trimmed.to_string()),
            TranscriptEntry::Notice(guidance.to_string()),
        ]);
    }

    if needs_terminal(cmd, args) {
        return CommandAction::RunInTerminal {
            input: trimmed.to_string(),
            cmd: cmd.to_string(),
            args: args.to_vec(),
        };
    }

    CommandAction::Append(run_backmux_cli(trimmed, cmd, args, cwd))
}

fn wants_help(args: &[String]) -> bool {
    args.iter().any(|a| a == "-h" || a == "--help")
}

/// Returns guidance for a command that speaks JSON-RPC on stdin and stdout
/// for an editor or agent, which neither the transcript nor a person can use.
fn protocol_command_guidance(cmd: &str, args: &[String]) -> Option<&'static str> {
    if wants_help(args) {
        return None;
    }
    match cmd {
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
                | TranscriptEntry::UserMessage(s)
                | TranscriptEntry::Agent(s)
                | TranscriptEntry::Dim(s) => s.as_str(),
                TranscriptEntry::Tool(t) => t.title.as_str(),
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
    fn protocol_commands_print_guidance_without_hanging() {
        let cwd = test_cwd();
        for cmd in ["/acp", "/mcp"] {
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
    fn terminal_commands_run_on_the_terminal() {
        let cwd = test_cwd();
        for line in ["/shell", "/attach foo", "/console foo", "/manager", "/tail foo"] {
            assert!(
                matches!(
                    handle_submission(line, &cwd, None),
                    CommandAction::RunInTerminal { .. }
                ),
                "expected RunInTerminal for {line}"
            );
        }
        assert_eq!(
            handle_submission("/attach 'my pane'", &cwd, None),
            CommandAction::RunInTerminal {
                input: "/attach 'my pane'".to_string(),
                cmd: "attach".to_string(),
                args: vec!["my pane".to_string()],
            }
        );
    }

    #[test]
    fn wizard_opens_the_wizard_and_help_lists_it() {
        let cwd = test_cwd();
        assert_eq!(
            handle_submission(" /wizard ", &cwd, None),
            CommandAction::Wizard("/wizard".to_string())
        );
        let CommandAction::Append(help) = handle_submission("/help", &cwd, None) else {
            panic!("expected Append for /help");
        };
        assert!(help.iter().any(|e| matches!(e, TranscriptEntry::Plain(s) if s.contains("/wizard"))));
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
    fn agent_commands_and_prompts_route_to_the_agent() {
        let cwd = test_cwd();
        assert_eq!(
            handle_submission("/agent claude", &cwd, None),
            CommandAction::Agent { input: "/agent claude".into(), args: vec!["claude".into()] }
        );
        let fake = AgentStatus { harness: "fake".into(), model: None, thinking: None, machine: None };
        assert_eq!(handle_submission("hi there ", &cwd, Some(&fake)), CommandAction::Prompt("hi there".into()));
        assert_eq!(
            handle_submission("/fake:review src", &cwd, Some(&fake)),
            CommandAction::Prompt("/review src".into())
        );
        assert!(matches!(handle_submission("/list", &cwd, Some(&fake)), CommandAction::Append(_)));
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
