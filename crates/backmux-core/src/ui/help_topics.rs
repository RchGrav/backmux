//! Contextual interface `/help <topic>` rendering.
//!
//! Interface-only slash commands (`/agent`, `/permissions`, `/wizard`, etc.)
//! render dedicated prompt help with `Related:` links. Shared Backmux commands
//! reuse the single-source CLI help text, reformatting `backmux <cmd>` into
//! `/<cmd>`, prepending bare-picker guidance where supported, and appending
//! `Related:` links when needed. `/help cli [topic]` shows raw CLI help.

use std::path::Path;

use super::commands::TranscriptEntry;
use super::exec::run_backmux_cli;
use super::target_picker::target_picker_filter;

struct InterfaceTopic {
    name: &'static str,
    summary: &'static str,
    usage: &'static str,
    details: &'static [&'static str],
    related: &'static str,
}

const INTERFACE_TOPICS: &[InterfaceTopic] = &[
    InterfaceTopic {
        name: "agent",
        summary: "Start an agent, browse the registry, or attach to a running one.",
        usage: "/agent [--policy <name>] [--no-sandbox] [harness|id]",
        details: &[
            "Run /agent by itself to browse installed and registry agents interactively.",
            "Run /agent <name> (for example /agent claude or /agent codex) to start or attach directly.",
        ],
        related: "/permissions, /resume, /model, /mode, /wizard",
    },
    InterfaceTopic {
        name: "permissions",
        summary: "Switch the attached agent's permission mode or sandbox policy.",
        usage: "/permissions [ask|allow-all|<policy>]",
        details: &[
            "Run /permissions by itself to pick a mode or policy interactively.",
            "Switching between sandboxed (default) and unrestricted (system) restarts the agent between turns and keeps your saved default posture unchanged.",
        ],
        related: "/agent, /wizard, /mode, /options",
    },
    InterfaceTopic {
        name: "resume",
        summary: "Resume a previous agent session in this folder.",
        usage: "/resume [name|id]   (alias: /continue)",
        details: &[
            "Run /resume by itself to pick from saved sessions in this folder.",
            "Pass a session name or Backmux ID to reconnect directly.",
        ],
        related: "/agent, /clear, /rename, /list",
    },
    InterfaceTopic {
        name: "wizard",
        summary: "Run full Backmux setup (agents, chat name, remote machine, start mode).",
        usage: "/wizard",
        details: &[
            "Saves your preferences with backmux config set and can disable agent mode for terminal-multiplexer-only use.",
        ],
        related: "/agent, /permissions, /help",
    },
    InterfaceTopic {
        name: "diff",
        summary: "Show files changed by the attached agent in this session.",
        usage: "/diff   (shortcut: Ctrl-G)",
        details: &[
            "Opens the inline diff panel above the input. Use Up/Down to pick a file and Tab to scroll its diff.",
        ],
        related: "/agent, /clear, /help",
    },
    InterfaceTopic {
        name: "model",
        summary: "Show or switch the attached agent's model.",
        usage: "/model [name|value]",
        details: &["Run /model by itself to pick from the models the attached agent advertises."],
        related: "/mode, /options, /agent",
    },
    InterfaceTopic {
        name: "mode",
        summary: "Show or switch the attached agent's mode.",
        usage: "/mode [name|value]   (shortcut: Shift-Tab)",
        details: &["Run /mode by itself to pick from the modes the attached agent advertises."],
        related: "/model, /options, /permissions",
    },
    InterfaceTopic {
        name: "options",
        summary: "Browse or change session config options offered by the attached agent.",
        usage: "/options [option [value]]",
        details: &["Run /options by itself to pick and change an option interactively."],
        related: "/model, /mode, /permissions",
    },
    InterfaceTopic {
        name: "clear",
        summary: "Start a fresh conversation with the attached agent.",
        usage: "/clear   (aliases: /new, /reset)",
        details: &["Replaces the active session with a new one in a fresh log segment."],
        related: "/resume, /agent, /diff",
    },
    InterfaceTopic {
        name: "rename",
        summary: "Rename the current agent session.",
        usage: "/rename <name>",
        details: &["Updates the session's human-readable name used by /resume and /list."],
        related: "/resume, /list, /agent",
    },
    InterfaceTopic {
        name: "exit",
        summary: "Leave backmux interface.",
        usage: "/exit   (alias: /quit)",
        details: &["Closes the interface. A broker started by this interface ends when you are the last client."],
        related: "/agent, /resume, /shell",
    },
    InterfaceTopic {
        name: "help",
        summary: "Show interface keys, slash commands, or help for any command.",
        usage: "/help [command | cli [topic]]",
        details: &[
            "Run /help by itself for keys and common slash commands.",
            "Run /help <command> for contextual interface help (for example /help attach or /help permissions).",
            "Run /help cli [topic] for the full command-line reference.",
        ],
        related: "/agent, /permissions, /wizard, /list",
    },
];

fn canonical_interface_topic(raw: &str) -> &str {
    match raw {
        "continue" => "resume",
        "new" | "reset" => "clear",
        "quit" => "exit",
        other => other,
    }
}

fn related_for_shared(cmd: &str) -> &'static str {
    match cmd {
        "attach" | "console" => "/list, /ps, /open, /agent, /resume",
        "list" | "ps" => "/attach, /peek, /logs, /info, /end, /open",
        "peek" => "/list, /logs, /send, /attach, /wait",
        "logs" | "tail" => "/list, /peek, /info, /attach",
        "info" | "inspect" | "top" | "ports" | "stats" => "/list, /ps, /logs, /peek, /end",
        "end" | "stop" | "kill" => "/list, /start, /restart, /purge",
        "start" | "restart" | "create" => "/list all, /attach, /logs, /end",
        "open" | "swap" | "layout" => "/list, /shell, /attach, /agent",
        "send" | "msg" | "inbox" => "/list, /peek, /wait, /attach",
        "shell" | "call" | "detach" | "run" | "server" => "/list, /attach, /open, /end",
        "secret" => "/run, /detach, /permissions, /agent",
        "remote" | "connect" => "/list, /attach, /shell, /wizard",
        _ => "/help, /list, /agent, /permissions",
    }
}

/// Rewrites `backmux <cmd>` command references to `/<cmd>` for the interface prompt.
pub fn reformat_for_interface(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    let mut rest = line;
    while let Some(pos) = rest.find("backmux ") {
        let before_ok = pos == 0
            || !rest[..pos]
                .chars()
                .next_back()
                .is_some_and(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-' || c == '/');
        let after = &rest[pos + "backmux ".len()..];
        let next_is_cmd = after
            .chars()
            .next()
            .is_some_and(|c| c.is_ascii_lowercase());
        if before_ok && next_is_cmd {
            out.push_str(&rest[..pos]);
            out.push('/');
            rest = after;
        } else {
            out.push_str(&rest[..pos + "backmux ".len()]);
            rest = after;
        }
    }
    out.push_str(rest);
    out
}

pub fn build_topic_help(
    echo_text: &str,
    args: &[String],
    cwd: &Path,
    term_width: u16,
) -> Vec<TranscriptEntry> {
    if args.first().map(String::as_str) == Some("cli") {
        return run_backmux_cli(echo_text, "help", &args[1..], cwd, term_width);
    }
    let raw = args.first().map(String::as_str).unwrap_or("");
    let topic = canonical_interface_topic(raw.trim_start_matches('/'));
    if let Some(t) = INTERFACE_TOPICS.iter().find(|it| it.name == topic) {
        let mut out = vec![
            TranscriptEntry::UserMessage(echo_text.to_string()),
            TranscriptEntry::Heading(format!("/{} — {}", t.name, t.summary)),
            TranscriptEntry::Plain(format!("  Usage:   {}", t.usage)),
        ];
        for line in t.details {
            out.push(TranscriptEntry::Plain(format!("  {line}")));
        }
        out.push(TranscriptEntry::Plain(format!("  Related: {}", t.related)));
        return out;
    }

    let mut cli_entries = run_backmux_cli(echo_text, "help", &[topic.to_string()], cwd, term_width);
    let mut out = Vec::with_capacity(cli_entries.len() + 3);
    let mut saw_related = false;
    let mut inserted_tip = false;
    for entry in cli_entries.drain(..) {
        match entry {
            TranscriptEntry::UserMessage(m) => {
                out.push(TranscriptEntry::UserMessage(m));
                if !inserted_tip && target_picker_filter(topic).is_some() {
                    out.push(TranscriptEntry::Notice(format!(
                        "In this prompt: run /{topic} by itself to pick a process interactively, or /{topic} <target>."
                    )));
                    inserted_tip = true;
                }
            }
            TranscriptEntry::Plain(s) => {
                let r = reformat_for_interface(&s);
                if r.trim_start().starts_with("Related:") || r.trim_start().starts_with("See also") {
                    saw_related = true;
                }
                out.push(TranscriptEntry::Plain(r));
            }
            TranscriptEntry::Heading(s) => out.push(TranscriptEntry::Heading(reformat_for_interface(&s))),
            other => out.push(other),
        }
    }
    if !saw_related {
        out.push(TranscriptEntry::Plain(format!(
            "Related: {}   (/help cli {topic} for command-line reference)",
            related_for_shared(topic)
        )));
    }
    out
}
