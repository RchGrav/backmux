//! Registry of Backmux slash commands and harness command descriptors.

/// Origin group for a command shown in the `/` or `.` command menu.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CommandGroup {
    Harness(String),
    Interface,
    Backmux,
}

/// True for the interface's own built-in commands (listed before Backmux CLI commands).
pub fn is_interface_command(name: &str) -> bool {
    matches!(
        name,
        "help"
            | "agent"
            | "model"
            | "context"
            | "mode"
            | "permissions"
            | "activity"
            | "options"
            | "history"
            | "resume"
            | "continue"
            | "rename"
            | "view"
            | "changes"
            | "diff"
            | "clear"
            | "new"
            | "reset"
            | "wizard"
            | "exit"
            | "quit"
    )
}

/// Static definition of a Backmux built-in or CLI-backed slash command.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SlashCommand {
    /// Command name without the leading `/` (for example `"list"`).
    pub name: &'static str,
    /// Short one-line description shown in the command menu.
    pub description: &'static str,
    /// Compact argument hint shown beside the command name.
    pub usage: &'static str,
    /// True when Enter on the menu item should complete `/<name> ` instead of
    /// running immediately with no arguments.
    pub requires_args: bool,
    /// True when the CLI command needs the terminal: it reads keys or a
    /// password from it, draws on it, or runs until Ctrl-C. The interface
    /// suspends itself and runs such a command on the real terminal instead
    /// of capturing its output into the transcript.
    pub interactive: bool,
}

/// Dynamic slash command advertised by an attached ACP harness.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HarnessCommand {
    /// Harness name used as the prefix (for example `"claude"`).
    pub harness: String,
    /// Command name without the leading `/` (for example `"review"`).
    pub name: String,
    /// Short description provided by the harness.
    pub description: String,
    /// Optional argument hint provided by the harness.
    pub usage: String,
}

impl HarnessCommand {
    /// The commands of an ACP `availableCommands` list, for `harness`.
    pub fn parse_list(harness: &str, list: &serde_json::Value) -> Vec<Self> {
        let items = list.as_array().into_iter().flatten();
        items
            .filter_map(|c| {
                let raw_name = c.get("name")?.as_str()?;
                let name = super::format_ui::sanitize_agent_text(raw_name);
                if name.is_empty() {
                    return None;
                }
                Some(Self {
                    harness: harness.to_string(),
                    name,
                    description: super::format_ui::sanitize_agent_text(
                        c["description"].as_str().unwrap_or_default(),
                    ),
                    usage: super::format_ui::sanitize_agent_text(
                        c["input"]["hint"].as_str().unwrap_or_default(),
                    ),
                })
            })
            .collect()
    }

    /// Returns the plain slash command name (`/<name>`).
    pub fn slash_name(&self) -> String {
        format!("/{}", self.name)
    }
}

const fn cmd(
    name: &'static str,
    description: &'static str,
    usage: &'static str,
    requires_args: bool,
) -> SlashCommand {
    SlashCommand {
        name,
        description,
        usage,
        requires_args,
        interactive: false,
    }
}

/// Like `cmd`, for a command that runs on the real terminal.
const fn tty(
    name: &'static str,
    description: &'static str,
    usage: &'static str,
    requires_args: bool,
) -> SlashCommand {
    SlashCommand {
        interactive: true,
        ..cmd(name, description, usage, requires_args)
    }
}

/// Built-in interface commands plus every user-facing Backmux CLI command
/// (excluding `interface` itself and internal plumbing subcommands).
pub const BACKMUX_COMMANDS: &[SlashCommand] = &[
    // Interface built-ins
    cmd("help", "Show keys, commands, or a help topic", "[topic]", false),
    cmd("agent", "Choose an agent, attach to a session or test a provider", "[--policy <name>] [harness|id]", false),
    cmd("history", "Search project messages across harnesses", "[phrase]", false),
    cmd("resume", "Reconnect or continue project work", "[--agent <harness>] [name|id]", false),
    cmd("continue", "Resume an earlier session (alias for /resume)", "[name|id]", false),
    cmd("model", "Show or switch the agent's model setting", "[name|value]", false),
    cmd("context", "Show context usage and session cost reported by the agent", "", false),
    cmd("mode", "Show or switch the session mode", "[name|value]", false),
    cmd("activity", "List or cancel agent activities", "[cancel <number>]", false),
    cmd("options", "Browse or change session config options", "[option [value]]", false),
    cmd("permissions", "Switch permission mode or policy for the attached agent", "[ask|allow-all|<policy>]", false),
    cmd("view", "Share the terminal and pointer with the attached agent", "on|off", false),
    cmd("changes", "Review file changes by agent in this folder", "", false),
    cmd("diff", "Show the files the agent changed in this session", "", false),
    cmd("clear", "Start a new session with the attached agent", "", false),
    cmd("new", "Start a new session (alias for /clear)", "", false),
    cmd("reset", "Start a new session (alias for /clear)", "", false),
    cmd("wizard", "Set up Backmux: agents, chat name, remote", "", false),
    cmd("exit", "Leave the interface", "", false),
    cmd("quit", "Leave the interface (alias for /exit)", "", false),
    // Watch and inspect
    cmd("list", "List processes", "[all] [name]", false),
    cmd("ps", "List managed processes", "[options]", false),
    cmd("info", "Show a process's details", "<target>", true),
    cmd("inspect", "Inspect managed processes", "<target>...", true),
    cmd("logs", "Print a process's output", "[options] <target>", true),
    cmd("top", "Show a managed process tree", "<target> [ps options]", true),
    cmd("stats", "Show process resource use", "[options] [target...]", false),
    cmd("ports", "Show listening ports", "<target>", true),
    tty("tail", "Follow new output", "<target>", true),
    cmd("exec", "Execute in a managed shell", "<target> <program> [args...]", true),
    // Launch
    tty("shell", "Start your shell, panes, chat", "[options] [shell]", false),
    tty("call", "Start a program, attached", "[options] <program> [args...]", true),
    cmd("detach", "Start a program, detached", "[options] <program> [args...]", true),
    cmd("server", "Start a program, no terminal", "[options] <program> [args...]", true),
    cmd("run", "Run a managed host program", "[options] <program> [args...]", true),
    cmd("create", "Create a managed process record", "[options] <program> [args...]", true),
    cmd("start", "Start a retained process", "[options] <target>...", true),
    cmd("restart", "Restart a managed process", "[options] <target>...", true),
    // Drive
    tty("attach", "Attach to a running process", "<target>", true),
    tty("console", "Attach to a running process (alias for /attach)", "<target>", true),
    cmd("screenshot", "Read a process's screen", "<target> [options]", true),
    cmd("send", "Send text, keys, mouse input", "<target> [text/options]", true),
    cmd("wait", "Wait for text, quiet, or exit", "<target> [options]", true),
    cmd("resize", "Change a terminal's size", "<target> <cols> <rows>", true),
    // Stop and remove
    cmd("end", "End: HUP or TERM, then KILL", "<target>...", true),
    cmd("stop", "Stop a managed process", "[options] <target>...", true),
    cmd("kill", "Signal a managed process", "<target>...", true),
    cmd("purge", "Remove ended records", "[all|lost]", false),
    cmd("prune", "Remove ended records (alias for /purge)", "[all|lost]", false),
    cmd("drop", "Remove ended records (alias for /purge)", "[all|lost]", false),
    cmd("delete", "Remove a record, even saved", "<target>", true),
    cmd("rm", "Docker-style removal", "[options] <target>...", true),
    // Retention and settings
    tty("recall", "Restart an ended process", "<target>", true),
    cmd("save", "Save a process for reuse", "<target>", true),
    cmd("rename", "Rename the current session (or a process via .rename)", "[name]", false),
    cmd("set", "Change a process setting", "<target> <setting>[=<value>]", true),
    cmd("unset", "Clear a process setting", "<target> <setting>", true),
    cmd("config", "Change your defaults", "get|set|unset <setting> [value]", false),
    cmd("remote", "Configure remote machines", "ls | add | rm | link | unlink", true),
    tty("connect", "Sign in to a new machine", "[user@]<address>", true),
    tty("vault", "Manage encrypted credentials", "create|update|list|delete [name]", true),
    // Message
    cmd("msg", "Message a process or person", "<target> <text>...", true),
    cmd("inbox", "Read replies sent to you", "[name] [options]", false),
    tty("monitor", "Follow replies as they come", "[name] [--timeout ms]", false),
    // Panes
    cmd("open", "Open a command or record in a new pane", "[--name <name>] [--cwd <dir>] <cmd...> | <target>", true),
    cmd("swap", "Exchange two panes' places", "<target>,<target>", true),
    cmd("layout", "Save and load pane layouts", "list | save | load | rm | rename", true),
    tty("manager", "Manage sessions and recordings", "[list | show <target> | ...]", false),
    // Agents and MCP
    cmd("mcp", "Manage MCP servers for new agents", "ls | mode | add | rm | harness", false),
    cmd("acp", "Run, attach to or test an ACP agent", "[options] [command...]", true),
    cmd("provider", "Configure model providers", "[list | add <id> --base-url <url>]", false),
    cmd("models", "List provider models", "[--provider <id>] [--tools] [--search <text>]", false),
    cmd("todo", "Review work and run ACP agents", "[<action> [<args>...]]", false),
    cmd("issue", "Track project issues", "[<action> [<args>...]]", false),
    cmd("api", "Run a local API operation or read the next page", "[<operation> [<json>]|next]", false),
    tty("web", "Serve the Backmux Todo HTTPS and WebSocket interface", "[options]", false),
];

/// Looks up a Backmux slash command by name (with or without leading `/`).
pub fn find_backmux_command(name: &str) -> Option<&'static SlashCommand> {
    let bare = name.strip_prefix('/').unwrap_or(name);
    BACKMUX_COMMANDS.iter().find(|cmd| cmd.name == bare)
}

/// Returns true when `/<cmd> <args>` must run on the real terminal: the
/// registry marks the command interactive, or its options attach it to the
/// terminal (`run -i` or `-t` without `-d`, `start -a` or `-i`, `logs -f` or
/// `--view`, `inbox --wait` or `--monitor`). A `-h` or `--help` request
/// prints a help page, so it never needs the terminal.
pub fn needs_terminal(cmd: &str, args: &[String]) -> bool {
    if args.iter().any(|a| a == "-h" || a == "--help") {
        return false;
    }
    if find_backmux_command(cmd).is_some_and(|c| c.interactive) {
        return true;
    }
    match cmd {
        "run" => {
            let opts = run_options(args);
            let has = |short: char, long: &str| has_flag(&opts, short, long);
            !has('d', "--detach") && (has('i', "--interactive") || has('t', "--tty"))
        }
        "start" => has_flag(args, 'a', "--attach") || has_flag(args, 'i', "--interactive"),
        "logs" => has_flag(args, 'f', "--follow") || args.iter().any(|a| a == "--view"),
        "inbox" => args.iter().any(|a| a == "--wait" || a == "--monitor"),
        _ => false,
    }
}

/// Options of `run` that take a value in the next word.
const RUN_VALUE_OPTIONS: &[&str] = &[
    "-w", "--workdir", "-e", "--env", "--env-file", "--secret", "--name", "--host",
    "--restart", "--detach-keys", "--policy", "-v", "--volume", "-p", "--publish",
];

/// Returns the option words of a `run` command line, which end at the
/// program operand; the program's own arguments follow it.
fn run_options(args: &[String]) -> Vec<String> {
    let mut opts = Vec::new();
    let mut words = args.iter();
    while let Some(word) = words.next() {
        if word == "--" || !word.starts_with('-') {
            break;
        }
        opts.push(word.clone());
        if RUN_VALUE_OPTIONS.contains(&word.as_str()) {
            words.next();
        }
    }
    opts
}

/// True when `words` hold `long` or a short-option cluster with `short`
/// (`-it` holds both `i` and `t`).
fn has_flag(words: &[String], short: char, long: &str) -> bool {
    words.iter().any(|w| {
        w == long
            || (w.starts_with('-') && !w.starts_with("--") && w[1..].contains(short))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;
    use std::path::Path;

    fn words(line: &str) -> Vec<String> {
        line.split_whitespace().map(String::from).collect()
    }

    #[test]
    fn needs_terminal_follows_registry_and_options() {
        assert!(needs_terminal("attach", &words("ui3")));
        assert!(needs_terminal("console", &words("ui3")));
        assert!(needs_terminal("shell", &[]));
        assert!(needs_terminal("manager", &[]));
        assert!(!needs_terminal("attach", &words("--help")));
        assert!(!needs_terminal("list", &[]));
        assert!(!needs_terminal("top", &words("ui3")));
        assert!(!needs_terminal("exec", &words("sh1 ls")));
        assert!(needs_terminal("run", &words("-it bash")));
        assert!(needs_terminal("run", &words("--name x -t bash")));
        assert!(!needs_terminal("run", &words("-dt bash")));
        assert!(!needs_terminal("run", &words("python -i")));
        assert!(!needs_terminal("run", &words("--name -t echo")));
        assert!(needs_terminal("start", &words("-a web")));
        assert!(!needs_terminal("start", &words("web")));
        assert!(needs_terminal("logs", &words("-f web")));
        assert!(needs_terminal("logs", &words("--view web")));
        assert!(!needs_terminal("logs", &words("-n 5 web")));
        assert!(needs_terminal("inbox", &words("--monitor")));
        assert!(!needs_terminal("inbox", &[]));
    }

    #[test]
    fn registry_lists_wizard_as_an_interface_command() {
        let w = find_backmux_command("/wizard").expect("wizard in the registry");
        assert!(!w.requires_args && !w.interactive);
    }

    const EXCLUDED_CLI_COMMANDS: &[&str] = &["interface"];

    fn repo_root() -> &'static Path {
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .and_then(Path::parent)
            .expect("CARGO_MANIFEST_DIR should be crates/backmux")
    }

    fn parse_specs_commands(src: &str) -> BTreeSet<String> {
        let mut cmds = BTreeSet::new();
        let mut in_table = false;
        for line in src.lines() {
            if line.contains("command_specs[]") {
                in_table = true;
                continue;
            }
            if !in_table {
                continue;
            }
            let trimmed = line.trim();
            if trimmed == "};" {
                break;
            }
            if let Some(rest) = trimmed.strip_prefix("{\"") {
                if let Some(end) = rest.find('"') {
                    let name = &rest[..end];
                    if !name.is_empty() && !name.starts_with('_') {
                        cmds.insert(name.to_string());
                    }
                }
            }
        }
        cmds
    }

    fn parse_index_commands(src: &str) -> BTreeSet<String> {
        let mut cmds = BTreeSet::new();
        let mut in_commands = false;
        for line in src.lines() {
            if line.starts_with("COMMANDS") {
                in_commands = true;
                continue;
            }
            if line.starts_with("GUIDES") {
                break;
            }
            if !in_commands {
                continue;
            }
            if line.starts_with("  ") && !line.starts_with("   ") {
                if let Some(word) = line[2..].split_whitespace().next() {
                    if word.chars().all(|c| c.is_ascii_lowercase() || c == '-') {
                        cmds.insert(word.to_string());
                    }
                }
            }
            if line.len() > 44 {
                let right = &line[44..];
                if !right.starts_with(' ') {
                    if let Some(word) = right.split_whitespace().next() {
                        if word.chars().all(|c| c.is_ascii_lowercase() || c == '-') {
                            cmds.insert(word.to_string());
                        }
                    }
                }
            }
        }
        cmds
    }

    #[test]
    fn registry_has_no_duplicate_names() {
        let mut seen = BTreeSet::new();
        for cmd in BACKMUX_COMMANDS {
            assert!(
                seen.insert(cmd.name),
                "duplicate slash command in BACKMUX_COMMANDS: {}",
                cmd.name
            );
        }
    }

    /// Design section 1.1 item 3 parity test: every user-facing CLI command in
    /// `src/cli/specs.c` and `src/cli/help/index.txt` must have a slash command
    /// in `BACKMUX_COMMANDS`.
    #[test]
    fn every_user_facing_cli_command_has_a_slash_command() {
        let root = repo_root();
        let specs_src = std::fs::read_to_string(root.join("src/cli/specs.c"))
            .expect("failed to read src/cli/specs.c");
        let index_src = std::fs::read_to_string(root.join("src/cli/help/index.txt"))
            .expect("failed to read src/cli/help/index.txt");

        let specs_cmds = parse_specs_commands(&specs_src);
        let index_cmds = parse_index_commands(&index_src);
        assert!(
            specs_cmds.len() >= 44,
            "expected at least 44 commands in specs.c, parsed {}",
            specs_cmds.len()
        );
        assert!(
            index_cmds.len() >= 44,
            "expected at least 44 commands in index.txt, parsed {}",
            index_cmds.len()
        );

        let registered: BTreeSet<&str> = BACKMUX_COMMANDS.iter().map(|c| c.name).collect();
        let excluded: BTreeSet<&str> = EXCLUDED_CLI_COMMANDS.iter().copied().collect();

        let mut missing = Vec::new();
        for cmd in specs_cmds.union(&index_cmds) {
            if excluded.contains(cmd.as_str()) {
                continue;
            }
            if !registered.contains(cmd.as_str()) {
                missing.push(cmd.clone());
            }
        }

        assert!(
            missing.is_empty(),
            "CLI commands missing from UI BACKMUX_COMMANDS registry: {missing:?}"
        );
    }
}
