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
        usage: "/agent [--policy <name>] [harness|id]",
        details: &[
            "Use /agent or /agent list to choose an agent. Enter uses the agent's own sign-in or API key.",
            "Press p for providers and sign-in. Press / to find a provider or variable.",
            "Press Enter to add or review a key, k to replace it or i to review masked keys.",
            "Press t to check one saved key or T to check the listed keys with this agent.",
            "Ready means the agent opened an ACP session. Provider requests can still fail.",
            "Press g for proxy providers. Press / to find a provider, k to save a key or Enter to browse models.",
            "Select a site or documentation link to open it in your browser. Press r in Proxy providers to refresh.",
            "Press c to review a saved choice or open the model list. Press ? for controls.",
            "In connection review, t tests offline. The live test and live sessions can spend provider credit.",
            "Use /agent <id> to attach to a running session.",
            "Use /agent codex-acp to start Codex. Use /resume to select a session.",
            "Switching agents can stop a session this interface started if you are its last client.",
            "Use /agent default <id> to change the default. Use /agent default none to clear it.",
        ],
        related: "/permissions, /resume, /model, /mode, /wizard",
    },
    InterfaceTopic {
        name: "permissions",
        summary: "Switch the attached agent's permission mode or policy.",
        usage: "/permissions [ask|allow-all|<policy>]",
        details: &[
            "Run /permissions to select a mode or policy.",
            "Use Alt+1 through Alt+9 to answer a permission request. If the dialog shows Alt+0, that shortcut dismisses the request.",
            "Changes apply immediately to the attached broker session and keep your saved default policy unchanged.",
        ],
        related: "/agent, /wizard, /mode, /options",
    },
    InterfaceTopic {
        name: "history",
        summary: "Search local conversations and recordings.",
        usage: "/history [phrase]",
        details: &[
            "Search saved messages and recorded output with a case-insensitive phrase.",
            "Use /api history.search for individual matches and message offsets.",
        ],
        related: "/resume, /agent",
    },
    InterfaceTopic {
        name: "resume",
        summary: "Resume a previous agent session in this folder.",
        usage: "/resume [name|id]   (alias: /continue)",
        details: &[
            "Run /resume to select a Backmux session or a project conversation.",
            "Rows marked continue start a fresh session with recent messages and a reference to the original.",
            "Use /resume --agent <harness> <source:id> to continue with another harness.",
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
        name: "view",
        summary: "Share the whole terminal with the attached operator agent.",
        usage: "/view on | /view off",
        details: &[
            "Use /agent to attach and Ctrl-T to take control before enabling access.",
            "The agent can see every visible pane and overlay, including secrets, and can click, drag or scroll.",
            "Access lasts until you revoke it, replace it or close the terminal. Prefix V also revokes access.",
        ],
        related: "/agent, /permissions",
    },
    InterfaceTopic {
        name: "changes",
        summary: "Review changes by agent in this folder.",
        usage: "/changes",
        details: &[
            "Select a session with Up or Down. Enter opens its reported changes without switching agents.",
            "Backspace returns to the session list. Esc closes the panel.",
        ],
        related: "/diff, /resume",
    },
    InterfaceTopic {
        name: "diff",
        summary: "Show files changed by the attached agent in this session.",
        usage: "/diff   (shortcut: Ctrl-G)",
        details: &[
            "Use Up or Down to select a file. Tab moves between the list and file.",
            "Press b for the earlier text, a for the latest text or d for the diff.",
            "Backspace lists sessions in this folder. Esc closes the panel.",
        ],
        related: "/agent, /clear, /help",
    },
    InterfaceTopic {
        name: "models",
        summary: "List models from a provider catalog.",
        usage: "/models [--provider <id>] [--search <text>] [--tools] [--sort price] [--refresh]",
        details: &[
            "Use /provider to find an ID. The default provider is venice.",
            "Use --tools to require advertised tool support. Use --sort price for the lowest known input price first.",
            "Use --refresh to request a new catalog. Check the warning if Backmux uses saved results.",
            "The list shows up to 20 matches. Use --search to narrow it by name or ID.",
            "Use /agent list to select a provider model. Use /model to change the agent setting.",
        ],
        related: "/provider, /agent, /model, /help cli models",
    },
    InterfaceTopic {
        name: "provider",
        summary: "List or configure model providers.",
        usage: "/provider [list | add <id> --base-url <url> [--secret <name>]]",
        details: &[
            "The add command replaces any saved provider with the same ID.",
            "Use HTTPS or loopback HTTP. Include the API version prefix in the URL.",
            "Run /vault create openrouter or /vault create venice. Paste the key at the masked prompt.",
            "For a custom provider, pass the saved key's name to --secret.",
            "Example  /provider add local --base-url http://127.0.0.1:11434/v1",
            "List the models with /models --provider local.",
        ],
        related: "/models, /vault, /agent, /help cli provider",
    },
    InterfaceTopic {
        name: "todo",
        summary: "Review project work and supervise ACP agents.",
        usage: "/todo [<action> [<args>...]]",
        details: &["/todo                  Show priorities and recent progress.",
                   "/todo preview 3        Inspect the prompt for issue 3.",
                   "/todo runs 3           Review attempts and evidence."],
        related: "/issue, /help cli todo",
    },
    InterfaceTopic {
        name: "issue",
        summary: "Track project issues.",
        usage: "/issue [<action> [<args>...]]",
        details: &[
            "/issue list --state proposed   List proposals awaiting review.",
            "/issue show 3                  Read the proposal and history.",
            "/issue approve 3 2             Approve revision 2 of issue 3.",
            "Use /help cli issue for the workflow and all actions.",
        ],
        related: "/history, /help cli issue",
    },
    InterfaceTopic {
        name: "api",
        summary: "Run a local API operation.",
        usage: "/api [<operation> ['<json>']]",
        details: &[
            "Use /api to list operations. Some change saved state or spend provider credit.",
            r#"Find operations  /api help '{"query":"handoff wait_ms"}'"#,
            r#"Show arguments  /api help '{"method":"sessions.changes"}'"#,
            r#"Read events  /api agent.events '{"broker":"reviewer","limit":10}'"#,
            "Use /api next when a session list or event summary offers another page.",
            "Example  /api usage.summary",
            r#"Example  /api providers.inspect '{"provider":"venice"}'"#,
            "Commands share one API client until you exit. The visible agent session has its own client.",
            "Attaching through /api can transfer control away from that session.",
            "Use Esc to request cancellation when prompted. An active agent turn takes precedence.",
        ],
        related: "/agent, /models, /provider, /help cli api",
    },
    InterfaceTopic {
        name: "model",
        summary: "Show or switch the attached agent's model.",
        usage: "/model [name|value]",
        details: &[
            "Use /model to select a model the attached agent advertises.",
            "For routed sessions, choose the provider model in /agent list. Changing the agent setting leaves the route unchanged.",
        ],
        related: "/mode, /options, /agent, /context",
    },
    InterfaceTopic {
        name: "activity",
        summary: "List the tools, terminals and subagents reported by the attached agent.",
        usage: "/activity [cancel <number>]",
        details: &[
            "Run /activity to list the available actions.",
            "If you control the session, use the displayed cancellation command to request a stop.",
            "An accepted cancellation request does not confirm that the activity stopped.",
            "Press Ctrl-O to inspect tool output and subagent messages.",
        ],
        related: "/agent, /context, /permissions",
    },
    InterfaceTopic {
        name: "context",
        summary: "Check the active connection, model and reported usage.",
        usage: ".context",
        details: &[
            "The percentage shows how much of the agent's context window is in use.",
            "An agent can supply its own /context. Use .context for the Backmux report.",
            "For gateway usage, open /agent list and press u.",
        ],
        related: "/agent, /model",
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
        details: &[
            "Click a setting to open its choices. You can also select it with Up or Down and press Enter.",
            "Select a value and press Enter to apply it. Press Esc to return to the list.",
        ],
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
        "list" | "ps" => "/attach, /screenshot, /logs, /info, /end, /open",
        "screenshot" => "/list, /logs, /send, /attach, /wait",
        "logs" | "tail" => "/list, /screenshot, /info, /attach",
        "info" | "inspect" | "top" | "ports" | "stats" => "/list, /ps, /logs, /screenshot, /end",
        "end" | "stop" | "kill" => "/list, /start, /restart, /purge",
        "start" | "restart" | "create" => "/list all, /attach, /logs, /end",
        "open" | "swap" | "layout" => "/list, /shell, /attach, /agent",
        "send" | "msg" | "inbox" => "/list, /screenshot, /wait, /attach",
        "shell" | "call" | "detach" | "run" | "server" => "/list, /attach, /open, /end",
        "vault" => "/run, /detach, /permissions, /agent",
        "remote" | "connect" => "/list, /attach, /shell, /wizard",
        _ => "/help, /list, /agent, /permissions",
    }
}

/// Rewrites `backmux <cmd>` command references to `/<cmd>` for the interface prompt
/// when `<cmd>` is a registered Backmux slash command.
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
        let cmd_end = after
            .find(|c: char| !c.is_ascii_lowercase() && !c.is_ascii_digit() && c != '-')
            .unwrap_or(after.len());
        let cmd_word = &after[..cmd_end];
        let rest_after_cmd = after[cmd_end..].trim_start();
        let protocol_stdio = cmd_word == "acp"
            || (cmd_word == "mcp"
                && (rest_after_cmd.is_empty() || rest_after_cmd.starts_with('-')));
        let known_cmd = !cmd_word.is_empty()
            && !protocol_stdio
            && super::registry::BACKMUX_COMMANDS
                .iter()
                .any(|c| c.name == cmd_word);
        if before_ok && known_cmd {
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
    if args.len() > 1 {
        return run_backmux_cli(echo_text, "help", args, cwd, term_width);
    }
    let raw = args.first().map(String::as_str).unwrap_or("");
    let topic = canonical_interface_topic(raw.trim_start_matches('/'));
    match topic {
        "keys" | "scroll" | "scrollback" => return super::commands::key_reference(),
        "commands" => return super::commands::command_reference(),
        "interface" | "harness" => return super::commands::build_help_entries(),
        _ => {}
    }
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

    if super::registry::find_backmux_command(topic).is_none() {
        if topic.len() <= 40 && INTERFACE_TOPICS.iter().any(|it| distance(topic.as_bytes(), it.name.as_bytes()) <= 2) {
            return vec![TranscriptEntry::Notice(unknown_command(topic))];
        }
        return run_backmux_cli(echo_text, "help", &[topic.to_string()], cwd, term_width);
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

/// Suggest a correction without executing a guessed command.
pub(super) fn unknown_command(cmd: &str) -> String {
    let name = cmd.to_ascii_lowercase();
    let suggested = match name.as_str() {
        "agents" | "switch" | "harness" => Some("agent"),
        "session" | "sessions" => Some("resume"),
        "files" => Some("changes"),
        "scroll" | "scrollback" => return "Use PgUp to read earlier output. End or Esc returns to the prompt.".into(),
        _ if name.len() <= 40 => super::registry::BACKMUX_COMMANDS.iter()
            .map(|c| (distance(name.as_bytes(), c.name.as_bytes()), c.name))
            .min().filter(|(d, _)| *d <= if name.len() >= 5 { 2 } else { 1 })
            .map(|(_, n)| n),
        _ => None,
    };
    match suggested {
        Some(n) => format!("Unknown command '/{cmd}'. Did you mean /{n}? See /help {n}."),
        None => format!("Unknown command '/{cmd}'. Use /help commands for interface commands or /help cli for command-line help."),
    }
}

fn distance(a: &[u8], b: &[u8]) -> usize {
    let mut row: Vec<_> = (0..=b.len()).collect();
    for (i, x) in a.iter().enumerate() {
        let mut previous = row[0];
        row[0] = i + 1;
        for (j, y) in b.iter().enumerate() {
            let next = (row[j].min(row[j + 1]) + 1).min(previous + usize::from(x != y));
            previous = std::mem::replace(&mut row[j + 1], next);
        }
    }
    row[b.len()]
}
