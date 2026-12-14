//! Built-in slash commands, submission routing, and key reference.

use std::path::Path;

use super::exec::{run_backmux_cli, run_shell_command, split_command_args};
use super::help_topics::build_topic_help;
use super::registry::{find_backmux_command, needs_terminal, HarnessCommand};
use super::status::AgentStatus;
use super::target_picker::target_picker_filter;

/// One row in the `/help` key reference table.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KeyHelpRow {
    pub key: &'static str,
    pub action: &'static str,
}

/// Key bindings shown by `/help` (mirrors `docs/backmux-interface-plan.md`, section 2).
pub const KEY_HELP_ROWS: &[KeyHelpRow] = &[
    KeyHelpRow {
        key: "PgUp / PgDn",
        action: "Read earlier or later output. End or Esc returns to the prompt.",
    },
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
        action: "Open command menu, filtered by name prefix",
    },
    KeyHelpRow {
        key: ". (at start)",
        action: "Open Backmux-only command menu, filtered by prefix",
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
        action: "Interrupt the turn, close a panel, or step back",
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
        action: "Open or close the full detailed transcript",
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
        key: "Alt+1 to Alt+9",
        action: "Choose a permission option. Alt+0 dismisses the request when shown.",
    },
    KeyHelpRow {
        key: "Ctrl-T",
        action: "Take control of the agent (when watching)",
    },
    KeyHelpRow {
        key: "Ctrl-C",
        action: "Interrupt turn, clear input, or press twice to exit",
    },
    KeyHelpRow {
        key: "Ctrl-D",
        action: "Delete forward, or press twice on empty input to exit",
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
        name: "/agent [opts] [id]",
        description: "Browse, install, set default, start, or attach agent",
    },
    CommandHelpRow {
        name: "/history [phrase]",
        description: "Search project messages across agent harnesses",
    },
    CommandHelpRow {
        name: "/resume [name|id]",
        description: "Resume a session in this folder (alias: /continue)",
    },
    CommandHelpRow {
        name: "/rename [name]",
        description: "Show or change the current session name",
    },
    CommandHelpRow {
        name: "/provider [list|add]",
        description: "Configure model providers",
    },
    CommandHelpRow {
        name: "/models [options]",
        description: "List provider models",
    },
    CommandHelpRow {
        name: "/bmux [operation|next]",
        description: "Run a local API operation or read the next page",
    },
    CommandHelpRow {
        name: "/model [<name|value>]",
        description: "Show or switch the session model",
    },
    CommandHelpRow {
        name: "/mode [<name|value>]",
        description: "Show or switch the session mode",
    },
    CommandHelpRow {
        name: "/activity [cancel <number>]",
        description: "List or cancel agent activities",
    },
    CommandHelpRow {
        name: "/options [opt [val]]",
        description: "Browse or change session config options",
    },
    CommandHelpRow {
        name: "/permissions [mode]",
        description: "Switch permission mode or policy for attached agent",
    },
    CommandHelpRow {
        name: "/view on|off",
        description: "Allow or stop terminal viewing and pointer control",
    },
    CommandHelpRow {
        name: "/changes",
        description: "Review file changes by agent in this folder",
    },
    CommandHelpRow {
        name: "/diff",
        description: "Show the files the agent changed in this session",
    },
    CommandHelpRow {
        name: "/clear",
        description: "Start a new session (aliases: /new, /reset)",
    },
    CommandHelpRow {
        name: "/<command> [args]",
        description: "Run the selected command. Check the source in the menu.",
    },
    CommandHelpRow {
        name: ".<command> [args]",
        description: "Run a Backmux command (skips agent commands)",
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
    /// Pre-styled line (rendered Markdown, inline diff, etc.).
    Styled(ratatui::text::Line<'static>),
    /// Dimmed text, such as folded reasoning.
    Dim(String),
    /// A tool call's line: status mark, verb, title, location.
    Tool(super::tools::ToolLine),
    /// An inter-block blank separator line (deduplicated at block boundaries,
    /// unlike `Plain("")` or `Styled` content lines which are always preserved).
    Separator,
}

/// Result of handling one submitted line from the input box.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CommandAction {
    Exit,
    Append(Vec<TranscriptEntry>),
    Application { input: String, args: Vec<String> },
    /// Runs `backmux <cmd> <args>` on the real terminal; `input` is the
    /// submitted line, echoed into the transcript first.
    RunInTerminal {
        input: String,
        cmd: String,
        args: Vec<String>,
    },
    /// Opens `/wizard` (first-run setup questions); holds the submitted line to echo.
    Wizard(String),
    /// `/agent ARGS`: start or attach an agent; `input` is echoed first.
    Agent { input: String, args: Vec<String> },
    /// `/model`, `/mode`, `/options`, `/permissions`: session config & policy.
    Model { input: String, args: Vec<String> },
    Context(String),
    Mode { input: String, args: Vec<String> },
    Activity { input: String, args: Vec<String> },
    Options { input: String, args: Vec<String> },
    Permissions { input: String, args: Vec<String> },
    /// Sends this text to the attached agent as a prompt.
    Prompt(String),
    /// `/diff`: opens or closes the diff panel; holds the submitted line.
    Diff(String),
    Changes,
    View(Vec<String>),
    /// `/clear` (aliases `/new`, `/reset`): starts a fresh ACP session.
    Clear(String),
    /// `/resume` (alias `/continue`): open resume picker or resume a session.
    Resume { input: String, args: Vec<String> },
    History { input: String, query: String },
    /// `/rename [name]`: rename the current session.
    Rename { input: String, args: Vec<String> },
    /// Bare `<target>` command (e.g. `/attach`, `/peek`, `/logs`): open inline target picker.
    PickTarget { input: String, cmd: String },
}

/// Handles one submitted input string in the current session context.
pub fn handle_submission(
    input: &str,
    cwd: &Path,
    attached_agent: Option<&AgentStatus>,
    harness_commands: &[HarnessCommand],
    force_backmux: bool,
    term_width: u16,
) -> CommandAction {
    let trimmed = input.trim();
    if let Some(rest) = trimmed.strip_prefix('!') {
        return CommandAction::Append(run_shell_command(trimmed, rest.trim(), cwd, term_width));
    }

    if let Some(rest) = trimmed.strip_prefix('.') {
        // ". ps" (dot followed by space) is always plain text, never a command.
        if !rest.starts_with(char::is_whitespace) {
            let mut parts = rest.split_whitespace();
            let first_word = parts.next().unwrap_or("");
            let has_args = parts.next().is_some();
            if !first_word.is_empty() && find_backmux_command(first_word).is_some() {
                let zero_arg_only = matches!(
                    first_word,
                    "exit" | "quit" | "clear" | "new" | "reset" | "diff" | "wizard" | "context"
                );
                if !(zero_arg_only && has_args) {
                    let as_slash = format!("/{rest}");
                    return handle_slash_command(&as_slash, trimmed, cwd, term_width, true);
                }
            }
        }
    }

    if let Some(rest) = trimmed.strip_prefix('/') {
        let first_word = rest.split_whitespace().next().unwrap_or("");
        if !force_backmux
            && !matches!(first_word, "help" | "agent" | "view" | "changes")
            && attached_agent.is_some()
            && harness_commands.iter().any(|c| c.name == first_word)
        {
            return CommandAction::Prompt(trimmed.to_string());
        }
        return handle_slash_command(trimmed, trimmed, cwd, term_width, false);
    }

    if trimmed.eq_ignore_ascii_case("help") {
        return CommandAction::Append(build_help_entries());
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

fn handle_slash_command(
    parse_text: &str,
    echo_text: &str,
    cwd: &Path,
    term_width: u16,
    from_dot: bool,
) -> CommandAction {
    let tokens = match split_command_args(parse_text) {
        Ok(t) => t,
        Err(msg) => {
            return CommandAction::Append(vec![
                TranscriptEntry::UserMessage(echo_text.to_string()),
                TranscriptEntry::Notice(format!("Invalid command syntax: {msg}")),
            ]);
        }
    };
    let Some(first) = tokens.first() else {
        return CommandAction::Append(Vec::new());
    };
    let cmd = first.strip_prefix('/').unwrap_or(first.as_str());
    let args = &tokens[1..];

    if args == ["--help"] || args == ["-h"] {
        return CommandAction::Append(build_topic_help(echo_text, &[cmd.to_owned()], cwd, term_width));
    }
    match cmd {
        "exit" | "quit" if args.is_empty() => return CommandAction::Exit,
        "exit" | "quit" | "clear" | "new" | "reset" | "diff" | "changes" | "wizard" | "context" if !args.is_empty() => {
            return CommandAction::Append(vec![TranscriptEntry::Notice(format!(
                "Use /{cmd} without arguments. See /help {cmd}."
            ))]);
        }
        "help" if args.is_empty() => return CommandAction::Append(build_help_entries()),
        "help" => return CommandAction::Append(build_topic_help(echo_text, args, cwd, term_width)),
        "provider" | "models" | "bmux" => {
            let mut args = tokens;
            args[0].remove(0);
            return CommandAction::Application { input: echo_text.into(), args };
        }
        "wizard" if args.is_empty() => return CommandAction::Wizard(echo_text.to_string()),
        "view" => return CommandAction::View(args.to_vec()),
        "changes" if args.is_empty() => return CommandAction::Changes,
        "context" => return CommandAction::Context(echo_text.into()),
        "diff" => return CommandAction::Diff(echo_text.to_string()),
        "clear" | "new" | "reset" if args.is_empty() => return CommandAction::Clear(echo_text.to_string()),
        "history" => return CommandAction::History {input:echo_text.to_string(),query:args.join(" ")},
        "resume" | "continue" => {
            return CommandAction::Resume {
                input: echo_text.to_string(),
                args: args.to_vec(),
            }
        }
        "rename" if !from_dot || args.len() <= 1 => {
            return CommandAction::Rename {
                input: echo_text.to_string(),
                args: args.to_vec(),
            }
        }
        "agent" => {
            return CommandAction::Agent {
                input: echo_text.to_string(),
                args: args.to_vec(),
            }
        }
        "model" => {
            return CommandAction::Model {
                input: echo_text.to_string(),
                args: args.to_vec(),
            }
        }
        "mode" => {
            return CommandAction::Mode {
                input: echo_text.to_string(),
                args: args.to_vec(),
            }
        }
        "activity" => return CommandAction::Activity { input:echo_text.to_string(), args:args.to_vec() },
        "options" => {
            return CommandAction::Options {
                input: echo_text.to_string(),
                args: args.to_vec(),
            }
        }
        "permissions" => {
            return CommandAction::Permissions {
                input: echo_text.to_string(),
                args: args.to_vec(),
            }
        }
        _ => {}
    }

    if find_backmux_command(cmd).is_none() {
        return CommandAction::Append(vec![
            TranscriptEntry::UserMessage(echo_text.to_string()),
            TranscriptEntry::Notice(super::help_topics::unknown_command(cmd)),
        ]);
    }

    if let Some(guidance) = protocol_command_guidance(cmd, args) {
        return CommandAction::Append(vec![
            TranscriptEntry::UserMessage(echo_text.to_string()),
            TranscriptEntry::Notice(guidance.to_string()),
        ]);
    }

    if args.is_empty() && target_picker_filter(cmd).is_some() {
        return CommandAction::PickTarget {
            input: echo_text.to_string(),
            cmd: cmd.to_string(),
        };
    }

    if needs_terminal(cmd, args) {
        return CommandAction::RunInTerminal {
            input: echo_text.to_string(),
            cmd: cmd.to_string(),
            args: args.to_vec(),
        };
    }

    CommandAction::Append(run_backmux_cli(echo_text, cmd, args, cwd, term_width))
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

/// Keep the main index readable in a split pane.
fn help_row(key: &str, action: &str, width: usize) -> TranscriptEntry {
    use ratatui::{style::{Color, Modifier, Style}, text::{Line, Span}};
    let key_style = Style::new().fg(Color::Cyan).add_modifier(Modifier::BOLD);
    TranscriptEntry::Styled(Line::from(vec![
        Span::styled(format!("  {key:<width$}"), key_style),
        Span::raw(action.to_owned()),
    ]))
}

pub fn build_help_entries() -> Vec<TranscriptEntry> {
    use ratatui::{
        style::{Color, Modifier, Style},
        text::{Line, Span},
    };
    use TranscriptEntry::{Heading, Separator, Styled};
    let mut out = vec![Heading("Interface help".into())];
    for (key, action) in [
        ("PgUp / PgDn", "Scroll output. End or Esc returns to live output."),
        ("/agent", "Choose an agent or test a connection"),
        ("/resume · /history", "Reopen or search project agent sessions"),
        ("/model · /mode", "Choose a model or operating mode"),
        ("/permissions", "Switch permission mode or policy"),
        ("/changes", "Review changed files by agent"),
        ("/clear · /options", "Start a new session or set agent options"),
        ("/wizard", "Change first-run setup"),
        ("/exit", "Leave the interface"),
    ] {
        out.push(help_row(key, action, 21));
    }
    out.extend([Separator, Heading("Input".into())]);
    for (key, action) in [
        ("Enter / Tab", "Send input / Accept a completion"),
        ("Ctrl-J / Shift-Enter", "Insert a line"),
        ("Esc / Esc Esc", "Cancel / Clear input"),
        ("/ (at start)", "List agent and Backmux commands"),
        (". (at start)", "List Backmux commands"),
        ("!<command>", "Run a shell command"),
    ] {
        out.push(help_row(key, action, 23));
    }
    let cmd_st = Style::new().fg(Color::Cyan).add_modifier(Modifier::BOLD);
    let sep_st = Style::new().fg(Color::DarkGray);
    out.push(Styled(Line::from(vec![
        Span::styled("  More help:  ", sep_st),
        Span::styled("/help keys", cmd_st),
        Span::styled("  ·  ", sep_st),
        Span::styled("/help commands", cmd_st),
        Span::styled("  ·  ", sep_st),
        Span::styled("/help cli", cmd_st),
    ])));
    out
}

pub(super) fn key_reference() -> Vec<TranscriptEntry> {
    let mut out = vec![TranscriptEntry::Heading("Keys".into())];
    out.extend(KEY_HELP_ROWS.iter().map(|row| help_row(row.key, row.action, 23)));
    out
}

pub(super) fn command_reference() -> Vec<TranscriptEntry> {
    let mut out = vec![TranscriptEntry::Heading("Interface commands".into())];
    out.extend(COMMAND_HELP_ROWS.iter().map(|row| help_row(row.name, row.description, 23)));
    out
}

#[cfg(test)]
#[path = "commands_tests.rs"]
mod tests;
