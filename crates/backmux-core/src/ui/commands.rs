//! Built-in slash commands, key reference table, and submission handling.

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
pub fn handle_submission(input: &str, attached_agent: Option<&AgentStatus>) -> CommandAction {
    let trimmed = input.trim();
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
                "No agent is attached. Run /help for available commands or /exit to quit."
                    .to_string(),
            ),
        ]);
    }

    CommandAction::Append(vec![TranscriptEntry::UserMessage(input.to_string())])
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

    #[test]
    fn exit_and_quit_return_exit() {
        assert_eq!(handle_submission("/exit", None), CommandAction::Exit);
        assert_eq!(handle_submission("/quit", None), CommandAction::Exit);
        assert_eq!(handle_submission("  /exit  ", None), CommandAction::Exit);
    }

    #[test]
    fn help_lists_keys_and_commands() {
        let CommandAction::Append(entries) = handle_submission("/help", None) else {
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
    }

    #[test]
    fn plain_text_without_agent_returns_notice() {
        let CommandAction::Append(entries) = handle_submission("hello world", None) else {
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
        let CommandAction::Append(entries) = handle_submission("/bogus", None) else {
            panic!("expected Append");
        };
        assert!(matches!(&entries[1], TranscriptEntry::Notice(m) if m.contains("/bogus")));
    }
}
