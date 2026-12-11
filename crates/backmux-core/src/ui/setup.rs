//! User settings the interface reads and first-run setup writes, and the
//! check for installed agent harnesses.
//!
//! Reads parse `~/.config/backmux/config` directly (one `name value` line per
//! setting; the last line for a name wins, as `src/store/settings.c` reads
//! it). Writes run `backmux config set`, so the wizard saves with the same
//! checks as the command line, including the chat-name rename.

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// Setting that records that first-run setup was answered: `done` after
/// saving, `skipped` after the person declines.
pub const WIZARD_KEY: &str = "wizard";
/// Setting that turns the agent features on or off (`on` unless set `off`).
/// `agents` already holds the list of extra terminal chat harness program names.
pub const AGENT_FEATURES_KEY: &str = "agent-features";
pub const DEFAULT_AGENT_KEY: &str = "default-agent";
pub const DEFAULT_POLICY_KEY: &str = "default-policy";
pub const CHAT_NAME_KEY: &str = "chat-name";

/// Harness programs the wizard looks for, in the order it lists them.
pub const HARNESS_PROGRAMS: &[&str] = &[
    "claude",
    "codex",
    "gemini",
    "agy",
    "opencode",
    "copilot",
    "cursor-agent",
    "goose",
    "aider",
];

/// Longest chat name `backmux config set chat-name` accepts (`ALIAS_MAX_LEN`).
pub const CHAT_NAME_MAX: usize = 64;

/// Settings the interface needs when it starts.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct UiSettings {
    pub wizard: Option<String>,
    pub agents_off: bool,
    pub default_agent: Option<String>,
    pub default_policy: Option<String>,
    pub chat_name: Option<String>,
}

impl UiSettings {
    /// Reads the settings of the user whose home is `home`.
    pub fn load(home: &Path) -> Self {
        let text = std::fs::read_to_string(settings_path(home)).unwrap_or_default();
        Self {
            wizard: setting_in(&text, WIZARD_KEY),
            agents_off: setting_in(&text, AGENT_FEATURES_KEY).as_deref() == Some("off"),
            default_agent: setting_in(&text, DEFAULT_AGENT_KEY)
                .filter(|s| !s.is_empty() && !s.eq_ignore_ascii_case("none")),
            default_policy: setting_in(&text, DEFAULT_POLICY_KEY).filter(|s| !s.is_empty()),
            chat_name: setting_in(&text, CHAT_NAME_KEY),
        }
    }
}

/// `<home>/.config/backmux/config`.
pub fn settings_path(home: &Path) -> PathBuf {
    home.join(".config/backmux/config")
}

/// The value of setting `name` in the config text, or `None` when unset.
pub fn setting_in(text: &str, name: &str) -> Option<String> {
    let mut found = None;
    for line in text.lines() {
        let line = line.trim_start_matches([' ', '\t']);
        if line.starts_with('#') {
            continue;
        }
        let end = line.find([' ', '\t']).unwrap_or(line.len());
        if &line[..end] == name {
            found = Some(line[end..].trim_matches([' ', '\t', '\r']).to_string());
        }
    }
    found
}

/// Saves one setting with `backmux config set NAME VALUE`. On failure,
/// returns the command's error text.
pub fn save_setting(name: &str, value: &str) -> Result<(), String> {
    let exe = super::agent_cmd::resolve_unchanged_self_exe()?;
    let out = Command::new(exe)
        .args(["config", "set", name, value])
        .stdin(Stdio::null())
        .output()
        .map_err(|e| format!("cannot run backmux config: {e}"))?;
    if out.status.success() {
        return Ok(());
    }
    let err = String::from_utf8_lossy(&out.stderr);
    let first = err.lines().next().unwrap_or("").trim();
    let first = first.strip_prefix("backmux: error: ").unwrap_or(first);
    Err(if first.is_empty() {
        format!("backmux config set {name} failed ({})", out.status)
    } else {
        first.to_string()
    })
}

/// Removes one setting with `backmux config unset NAME`.
pub fn unset_setting(name: &str) -> Result<(), String> {
    let exe = super::agent_cmd::resolve_unchanged_self_exe()?;
    let out = Command::new(exe)
        .args(["config", "unset", name])
        .stdin(Stdio::null())
        .output()
        .map_err(|e| format!("cannot run backmux config: {e}"))?;
    if out.status.success() {
        return Ok(());
    }
    let err = String::from_utf8_lossy(&out.stderr);
    let first = err.lines().next().unwrap_or("").trim();
    let first = first.strip_prefix("backmux: error: ").unwrap_or(first);
    Err(if first.is_empty() {
        format!("backmux config unset {name} failed ({})", out.status)
    } else {
        first.to_string()
    })
}

/// Checks whether `id` is a valid ACP registry agent ID (`[a-z0-9][a-z0-9-]*`, 1..=64).
pub fn is_valid_agent_id(id: &str) -> bool {
    let bytes = id.as_bytes();
    !bytes.is_empty()
        && bytes.len() <= 64
        && (bytes[0].is_ascii_lowercase() || bytes[0].is_ascii_digit())
        && bytes
            .iter()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || *b == b'-')
}

/// Where a harness program was found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Found {
    /// A program of that name in a `PATH` directory.
    Path(PathBuf),
    /// An install under `~/.cache/backmux/agents/<name>/`.
    Cache(PathBuf),
}

/// One harness the wizard looked for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Harness {
    pub name: &'static str,
    pub found: Option<Found>,
}

/// Looks for each harness program on `path_var` (a `PATH` value) and under
/// `<home>/.cache/backmux/agents/`. Starts no program and reads no
/// credential file: a found harness is installed, not known to be signed in.
pub fn detect_harnesses(path_var: &str, home: &Path) -> Vec<Harness> {
    let cache = home.join(".cache/backmux/agents");
    HARNESS_PROGRAMS
        .iter()
        .map(|&name| {
            let on_path = path_var
                .split(':')
                .filter(|d| !d.is_empty())
                .map(|d| Path::new(d).join(name))
                .find(|p| is_executable(p))
                .map(Found::Path);
            let in_cache = || {
                let dir = cache.join(name);
                [
                    dir.join("acp-run"),
                    dir.join("node_modules/.bin").join(name),
                    dir.join(name),
                ]
                .into_iter()
                .find(|p| is_executable(p))
                .map(Found::Cache)
            };
            Harness {
                name,
                found: on_path.or_else(in_cache),
            }
        })
        .collect()
}

fn is_executable(p: &Path) -> bool {
    std::fs::metadata(p).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
}

/// Checks a chat name as `backmux_valid_alias` does: 1-64 letters, digits,
/// underscores, or hyphens, not starting with `-`, and not a full Backmux ID
/// (12 lowercase hex digits). `backmux config set` checks it again on save
/// and also refuses a name that is taken.
pub fn chat_name_error(name: &str) -> Option<String> {
    let is_id = name.len() == 12 && name.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'));
    let ok = !name.is_empty()
        && name.len() <= CHAT_NAME_MAX
        && !name.starts_with('-')
        && !is_id
        && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-');
    (!ok).then(|| {
        format!(
            "A chat name is 1-{CHAT_NAME_MAX} letters, digits, underscores, or hyphens. \
             It cannot start with - or be a full Backmux ID."
        )
    })
}

/// The chat name the wizard proposes: the saved one, else `$USER` when it is
/// a valid chat name, else empty.
pub fn default_chat_name(saved: Option<&str>, user: Option<&str>) -> String {
    saved
        .or(user)
        .filter(|n| chat_name_error(n).is_none())
        .unwrap_or_default()
        .to_string()
}

/// Commands that exist only for agents: hidden from the menu, and answered
/// with a notice, while agent features are off.
pub fn is_agent_command(name: &str) -> bool {
    matches!(
        name,
        "mcp"
            | "acp"
            | "agent"
            | "diff"
            | "clear"
            | "new"
            | "reset"
            | "resume"
            | "continue"
            | "model"
            | "mode"
            | "options"
            | "permissions"
    )
}

/// The reply to a submission while agent features are off: plain text and
/// agent-only commands get a notice instead of running. `None` lets the
/// submission run as usual.
pub fn agents_off_reply(input: &str) -> Option<Vec<super::commands::TranscriptEntry>> {
    let trimmed = input.trim();
    if trimmed.starts_with('!') || trimmed.is_empty() {
        return None;
    }
    let msg = if let Some(rest) = trimmed.strip_prefix('/') {
        let words = super::exec::split_command_args(rest).ok()?;
        let cmd = words.first()?;
        if !is_agent_command(cmd) || words.iter().any(|w| w == "-h" || w == "--help") {
            return None;
        }
        format!("/{cmd} is an agent command, and agent features are off.")
    } else if let Some(rest) = trimmed.strip_prefix('.') {
        let mut dot_agent_cmd = None;
        if !rest.starts_with(char::is_whitespace) {
            if let Ok(words) = super::exec::split_command_args(rest) {
                if let Some(cmd) = words.first() {
                    if super::registry::find_backmux_command(cmd).is_some() {
                        if !is_agent_command(cmd)
                            || words.iter().any(|w| w == "-h" || w == "--help")
                        {
                            return None;
                        }
                        dot_agent_cmd = Some(cmd.clone());
                    }
                }
            }
        }
        match dot_agent_cmd {
            Some(cmd) => format!(".{cmd} is an agent command, and agent features are off."),
            None => "Agent features are off. Type / for commands, !<command> for a shell command, or /exit to quit.".to_string(),
        }
    } else {
        "Agent features are off. Type / for commands, !<command> for a shell command, or /exit to quit."
            .to_string()
    };
    Some(vec![
        super::commands::TranscriptEntry::UserMessage(input.to_string()),
        super::commands::TranscriptEntry::Notice(msg),
        super::commands::TranscriptEntry::Notice(
            "To turn them on, run /wizard or /config set agent-features on.".to_string(),
        ),
    ])
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn scratch(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("bm-setup-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn make_exe(p: &Path) {
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(p, "#!/bin/sh\n").unwrap();
        fs::set_permissions(p, fs::Permissions::from_mode(0o755)).unwrap();
    }

    #[test]
    fn setting_in_reads_last_line_and_skips_comments() {
        let text = "# wizard no\nchat-name  alice \nwizard skipped\nwizard done\nagent-features\toff\n";
        assert_eq!(setting_in(text, "wizard").as_deref(), Some("done"));
        assert_eq!(setting_in(text, "chat-name").as_deref(), Some("alice"));
        assert_eq!(setting_in(text, "agent-features").as_deref(), Some("off"));
        assert_eq!(setting_in(text, "agents"), None);
    }

    #[test]
    fn detects_path_and_cache_installs_only_when_executable() {
        let home = scratch("detect");
        let bin = home.join("bin");
        make_exe(&bin.join("claude"));
        fs::write(bin.join("codex"), "not executable").unwrap();
        make_exe(&home.join(".cache/backmux/agents/gemini/node_modules/.bin/gemini"));
        make_exe(&home.join(".cache/backmux/agents/agy/acp-run"));
        let path = format!("::{}:/nonexistent", bin.display());
        let found: Vec<_> = detect_harnesses(&path, &home)
            .into_iter()
            .filter(|h| h.found.is_some())
            .collect();
        let names: Vec<_> = found.iter().map(|h| h.name).collect();
        assert_eq!(names, ["claude", "gemini", "agy"]);
        assert_eq!(found[0].found, Some(Found::Path(bin.join("claude"))));
        assert!(matches!(found[1].found, Some(Found::Cache(_))));
        let _ = fs::remove_dir_all(&home);
    }

    #[test]
    fn chat_names_follow_the_alias_rules() {
        assert!(chat_name_error("alice").is_none());
        assert!(chat_name_error("a_b-9").is_none());
        assert!(chat_name_error("").is_some());
        assert!(chat_name_error("-x").is_some());
        assert!(chat_name_error("two words").is_some());
        assert!(chat_name_error("a1b2c3d4e5f6").is_some());
        assert!(chat_name_error(&"x".repeat(65)).is_some());
        assert_eq!(default_chat_name(Some("bob"), Some("alice")), "bob");
        assert_eq!(default_chat_name(None, Some("alice")), "alice");
        assert_eq!(default_chat_name(None, Some("bad name")), "");
        assert_eq!(default_chat_name(None, None), "");
    }

    #[test]
    fn default_agent_none_resolves_to_none() {
        for raw in ["none", "NONE", "None", ""] {
            let home = scratch(&format!("none-{raw}"));
            let cfg = settings_path(&home);
            fs::create_dir_all(cfg.parent().unwrap()).unwrap();
            fs::write(&cfg, format!("wizard done\ndefault-agent {raw}\n")).unwrap();
            let loaded = UiSettings::load(&home);
            assert_eq!(loaded.default_agent, None, "raw value {raw:?} should resolve to None");
            let _ = fs::remove_dir_all(&home);
        }
        let home = scratch("real-agent");
        let cfg = settings_path(&home);
        fs::create_dir_all(cfg.parent().unwrap()).unwrap();
        fs::write(&cfg, "default-agent claude-acp\n").unwrap();
        assert_eq!(UiSettings::load(&home).default_agent.as_deref(), Some("claude-acp"));
        let _ = fs::remove_dir_all(&home);
    }
}
