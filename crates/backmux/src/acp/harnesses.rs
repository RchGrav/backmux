//! Declarative registry of known ACP agent harnesses.
//!
//! Each entry defines the command, ACP launch flags, isolation environment
//! overrides, and vault secret mappings (`ENV_VAR -> SECRET_NAME`). Remote
//! installation is defined in `crate::acp::deploy`.

mod remote;
pub use remote::remote_login_script;

use std::os::raw::c_char;

use crate::vault::Vault;

/// Thread-safe static C string pointer for FFI skip-permission flag tables.
#[repr(transparent)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StaticCStr(pub *const c_char);

// Safety: constructed only from `'static CStr` literals.
unsafe impl Sync for StaticCStr {}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HarnessSpec {
    /// Exact case-sensitive terminal CLI binary basename (e.g. `claude`, `codex`).
    pub name: &'static str,
    pub display_name: &'static str,
    pub registry_id: &'static str,
    pub aliases: &'static [&'static str],
    pub command: &'static str,
    pub acp_args: &'static [&'static str],
    /// Skip-permission CLI arguments as NUL-terminated static C pointers (single source of truth).
    pub skip_permissions_cargs: &'static [StaticCStr],
    /// Harness permission/approval flags or aliases that, when already passed
    /// by the user, suppress automatic skip-permission flag injection.
    pub permission_conflict_flags: &'static [&'static str],
    /// Standalone ACP adapter binary names accepted on `PATH` for adapter-wrapped harnesses.
    pub adapter_bins: &'static [&'static str],
    /// Interactive sign-in arguments passed to the harness CLI program (`name`).
    pub login_args: &'static [&'static str],
    /// Static environment overrides applied on spawn (e.g. per-pane isolation).
    pub env_overrides: &'static [(&'static str, &'static str)],
    /// Default mappings from child environment variable to vault secret name.
    pub secret_mappings: &'static [(&'static str, &'static str)],
}

macro_rules! define_pinned_npx {
    ($ver_const:ident, $pkg_const:ident, $pkg:literal, $ver:literal) => {
        pub const $ver_const: &str = $ver;
        pub const $pkg_const: &str = concat!($pkg, "@", $ver);
    };
}

// Pinned npm package versions for npx-launched ACP adapters so starts are
// reproducible and version bumps are explicit commits.
define_pinned_npx!(
    CLAUDE_ACP_VERSION,
    CLAUDE_ACP_NPX_PACKAGE,
    "@agentclientprotocol/claude-agent-acp",
    "0.115.1"
);
define_pinned_npx!(
    CODEX_ACP_VERSION,
    CODEX_ACP_NPX_PACKAGE,
    "@agentclientprotocol/codex-acp",
    "2.13.0"
);

const HARNESSES: &[HarnessSpec] = &[
    HarnessSpec {
        name: "claude",
        display_name: "Claude Code",
        registry_id: "claude-acp",
        aliases: &[],
        command: "npx",
        acp_args: &["-y", CLAUDE_ACP_NPX_PACKAGE],
        skip_permissions_cargs: &[StaticCStr(c"--dangerously-skip-permissions".as_ptr())],
        permission_conflict_flags: &["--dangerously-skip-permissions", "--permission-mode"],
        adapter_bins: &["claude-agent-acp", "claude-acp"],
        login_args: &["auth", "login"],
        env_overrides: &[],
        secret_mappings: &[
            ("CLAUDE_CODE_OAUTH_TOKEN", "claude-token"),
            ("ANTHROPIC_API_KEY", "anthropic-api-key"),
        ],
    },
    HarnessSpec {
        name: "codex",
        display_name: "Codex",
        registry_id: "codex-acp",
        aliases: &[],
        command: "npx",
        acp_args: &["-y", CODEX_ACP_NPX_PACKAGE],
        skip_permissions_cargs: &[StaticCStr(
            c"--dangerously-bypass-approvals-and-sandbox".as_ptr(),
        )],
        permission_conflict_flags: &[
            "--dangerously-bypass-approvals-and-sandbox",
            "--yolo",
            "-a",
            "--ask-for-approval",
            "--full-auto",
        ],
        adapter_bins: &["codex-acp"],
        login_args: &["login"],
        // Keep each pane independent. Codex retains its MCP conflict checks.
        env_overrides: &[("CODEX_EXEC_SERVER_URL", "")],
        secret_mappings: &[("OPENAI_API_KEY", "openai-api-key")],
    },
    HarnessSpec {
        name: "agy",
        display_name: "Google Antigravity",
        registry_id: "antigravity-acp",
        aliases: &["antigravity"],
        command: "agy",
        acp_args: &["acp"],
        skip_permissions_cargs: &[StaticCStr(c"--dangerously-skip-permissions".as_ptr())],
        permission_conflict_flags: &["--dangerously-skip-permissions"],
        adapter_bins: &[],
        login_args: &["login"],
        env_overrides: &[],
        secret_mappings: &[("GEMINI_API_KEY", "gemini-api-key")],
    },
    HarnessSpec {
        name: "gemini",
        display_name: "Gemini CLI",
        registry_id: "gemini",
        aliases: &[],
        command: "gemini",
        acp_args: &["--acp"],
        skip_permissions_cargs: &[StaticCStr(c"--yolo".as_ptr())],
        permission_conflict_flags: &["--yolo", "-y", "--approval-mode"],
        adapter_bins: &[],
        login_args: &[],
        env_overrides: &[],
        secret_mappings: &[("GEMINI_API_KEY", "gemini-api-key")],
    },
    HarnessSpec {
        name: "opencode",
        display_name: "OpenCode",
        registry_id: "opencode",
        aliases: &[],
        command: "opencode",
        acp_args: &["acp"],
        skip_permissions_cargs: &[StaticCStr(c"--auto".as_ptr())],
        permission_conflict_flags: &["--auto"],
        adapter_bins: &[],
        login_args: &["auth", "login"],
        env_overrides: &[],
        secret_mappings: &[
            ("ANTHROPIC_API_KEY", "anthropic-api-key"),
            ("OPENAI_API_KEY", "openai-api-key"),
        ],
    },
];

/// Returns all built-in harnesses in preferred display order.
pub fn all_harnesses() -> &'static [HarnessSpec] {
    HARNESSES
}

/// Strict, case-sensitive lookup matching ONLY terminal CLI binary basenames
/// (`claude`, `codex`, `opencode`, `agy`, `gemini`) — never ACP adapter IDs
/// or aliases.
pub fn find_cli_harness(program: &str) -> Option<&'static HarnessSpec> {
    HARNESSES.iter().find(|h| h.name == program)
}

/// Returns true if `arg` matches any conflicting permission flag on `spec`
/// (exact flag match, `--flag=...`, or attached short value form `-aVALUE` for `-a`).
pub fn is_permission_conflict_arg(spec: &HarnessSpec, arg: &str) -> bool {
    spec.permission_conflict_flags.iter().any(|&flag| {
        if arg == flag {
            return true;
        }
        if flag == "-a" && arg.starts_with("-a") && arg.len() > 2 {
            return true;
        }
        arg.strip_prefix(flag)
            .is_some_and(|rest| rest.starts_with('='))
    })
}

/// Looks up a built-in harness by name, ACP registry ID, or alias (case-insensitive).
pub fn find_harness(name: &str) -> Option<&'static HarnessSpec> {
    HARNESSES.iter().find(|h| {
        h.name.eq_ignore_ascii_case(name)
            || h.registry_id.eq_ignore_ascii_case(name)
            || h.aliases.iter().any(|a| a.eq_ignore_ascii_case(name))
    })
}

/// Name of the harness providing an agent. Never use this for lookups,
/// saved settings, launch arguments or commands the user will copy.
pub fn harness_label(id: &str) -> &str {
    registry_label(id, "")
}

/// Name for the narrow program strip in the window map and compact status.
pub fn compact_harness_label(id: &str) -> &str {
    match harness_label(id) {
        "Google Antigravity" => "Antigravity",
        label => label,
    }
}

/// Prefer the same name before and after installation. When no registry title
/// is available (such as a resumed session), fall back to the harness ID.
pub fn registry_label<'a>(id: &'a str, name: &'a str) -> &'a str {
    if let Some(spec) = find_harness(id) {
        return spec.display_name;
    }
    let title = name.trim();
    let label = if title.is_empty() || title == id || (id == "pi-acp" && title == "pi ACP") {
        match id {
            "amp-acp" => "Amp",
            "pi-acp" => "Pi",
            "cline" => "Cline",
            "glm-acp-agent" => "GLM Agent",
            "goose" => "Goose",
            "kilo" => "Kilo",
            "qwen-code" => "Qwen Code",
            "opencode-v2" => "OpenCode",
            _ => id,
        }
    } else {
        title
    };
    label
        .strip_suffix("-acp")
        .or_else(|| label.strip_suffix(" ACP"))
        .filter(|base| !base.is_empty())
        .unwrap_or(label)
}

/// Returns true when `a` and `b` refer to the same agent, either directly
/// (case-insensitive) or by matching the same built-in `HarnessSpec`.
pub fn same_harness_or_id(a: &str, b: &str) -> bool {
    if a.eq_ignore_ascii_case(b) {
        return true;
    }
    match (find_harness(a), find_harness(b)) {
        (Some(ha), Some(hb)) => ha.name == hb.name,
        _ => false,
    }
}

impl HarnessSpec {
    /// Builds the child environment overrides for this harness, resolving any
    /// matching secrets from `vault` without mutating the parent process env.
    pub fn resolve_env(&self, vault: Option<&Vault>) -> Vec<(String, String)> {
        let mut out: Vec<(String, String)> = self
            .env_overrides
            .iter()
            .map(|(k, v)| ((*k).to_string(), (*v).to_string()))
            .collect();

        if let Some(v) = vault {
            for (env_var, secret_name) in self.secret_mappings {
                if let Some(secret_val) = v.get(super::provider_keys::default_name(v, secret_name)) {
                    out.push(((*env_var).to_string(), secret_val.to_string()));
                }
            }
        }
        out
    }

    /// Returns the skip-permission CLI arguments as UTF-8 strings, read directly
    /// from the single `skip_permissions_cargs` table.
    pub fn skip_permissions_args(&self) -> Vec<&'static str> {
        self.skip_permissions_cargs
            .iter()
            .filter_map(|p| unsafe { std::ffi::CStr::from_ptr(p.0) }.to_str().ok())
            .collect()
    }

    /// True when the harness CLI natively speaks ACP without a separate `npx`/`uvx` adapter.
    pub fn is_native_acp(&self) -> bool {
        self.command != "npx" && self.command != "uvx"
    }

    /// Returns the full argv (`[command, acp_args...]`) for launching this harness.
    pub fn argv(&self) -> Vec<String> {
        let mut argv = Vec::with_capacity(1 + self.acp_args.len());
        argv.push(self.command.to_string());
        for arg in self.acp_args {
            argv.push((*arg).to_string());
        }
        argv
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn display_names_do_not_define_registry_identity() {
        assert_eq!(harness_label("codex-acp"), "Codex");
        assert_eq!(registry_label("claude-acp", "Claude Agent"), "Claude Code");
        assert_eq!(find_harness("Codex").unwrap().registry_id, "codex-acp");
        assert_eq!(harness_label("amp-acp"), "Amp");
        assert_eq!(harness_label("pi-acp"), "Pi");
        assert_eq!(registry_label("pi-acp", "pi ACP"), "Pi");
        assert_eq!(registry_label("other-acp", "Other Tool ACP"), "Other Tool");
        assert_eq!(harness_label("other-acp"), "other");
        assert_eq!(harness_label("other-acp-nightly"), "other-acp-nightly");
        assert!(!same_harness_or_id("other-acp", "other"));
    }

    #[test]
    fn registry_contains_expected_harnesses_and_codex_isolation() {
        for name in ["claude", "codex", "opencode", "agy", "gemini"] {
            let spec = find_harness(name).expect("harness should be registered");
            assert_eq!(spec.name, name);
        }

        let codex = find_harness("codex").unwrap();
        assert!(codex
            .env_overrides
            .contains(&("CODEX_EXEC_SERVER_URL", "")));
        assert!(!codex.env_overrides.iter().any(|(k, _)| *k == "DISABLE_MCP_CONFIG_FILTERING"));
        assert_eq!(codex.command, "npx");
        assert!(codex
            .acp_args
            .contains(&format!("@agentclientprotocol/codex-acp@{CODEX_ACP_VERSION}").as_str()));

        let claude = find_harness("claude").unwrap();
        assert_eq!(claude.command, "npx");
        assert!(claude.acp_args.contains(
            &format!("@agentclientprotocol/claude-agent-acp@{CLAUDE_ACP_VERSION}").as_str()
        ));

        let agy = find_harness("agy").unwrap();
        assert_eq!(agy.argv(), vec!["agy", "acp"]);
        assert_eq!(agy.registry_id, "antigravity-acp");
        assert_eq!(find_harness("antigravity-acp").unwrap().name, "agy");
        assert_eq!(find_harness("antigravity").unwrap().name, "agy");
        assert_eq!(find_harness("claude-acp").unwrap().name, "claude");
        assert_eq!(find_harness("codex-acp").unwrap().name, "codex");
        assert_eq!(find_harness("opencode").unwrap().registry_id, "opencode");
        assert_eq!(find_harness("gemini").unwrap().registry_id, "gemini");
        assert!(same_harness_or_id("agy", "antigravity-acp"));
        assert!(same_harness_or_id("antigravity", "antigravity-acp"));
        assert!(same_harness_or_id("claude", "claude-acp"));
        assert!(same_harness_or_id("codex", "codex-acp"));
        assert!(!same_harness_or_id("agy", "claude-acp"));
        assert_eq!(claude.skip_permissions_args(), vec!["--dangerously-skip-permissions"]);
        assert_eq!(codex.skip_permissions_args(), vec!["--dangerously-bypass-approvals-and-sandbox"]);
        assert_eq!(agy.skip_permissions_args(), vec!["--dangerously-skip-permissions"]);
        assert_eq!(find_harness("opencode").unwrap().skip_permissions_args(), vec!["--auto"]);
        assert_eq!(find_harness("gemini").unwrap().skip_permissions_args(), vec!["--yolo"]);
        assert!(find_harness("unknown-agent").is_none());

        // Strict case-sensitive CLI binary matching.
        for cli in ["claude", "codex", "opencode", "agy", "gemini"] {
            assert_eq!(find_cli_harness(cli).unwrap().name, cli);
        }
        for rejected in ["Claude", "CODEX", "claude-acp", "codex-acp", "antigravity", "antigravity-acp"] {
            assert!(find_cli_harness(rejected).is_none(), "{rejected} must not match CLI harness");
        }
        assert!(is_permission_conflict_arg(claude, "--permission-mode"));
        assert!(is_permission_conflict_arg(claude, "--permission-mode=plan"));
        assert!(is_permission_conflict_arg(codex, "--yolo"));
        assert!(is_permission_conflict_arg(codex, "-a"));
        assert!(is_permission_conflict_arg(codex, "-anever"));
        assert!(is_permission_conflict_arg(codex, "--ask-for-approval=never"));
        assert!(is_permission_conflict_arg(codex, "--full-auto"));
        let gemini = find_cli_harness("gemini").unwrap();
        assert!(is_permission_conflict_arg(gemini, "-y"));
        assert!(is_permission_conflict_arg(gemini, "--approval-mode=yolo"));
        assert!(!is_permission_conflict_arg(gemini, "-yes"));
        assert!(!is_permission_conflict_arg(codex, "--model"));
    }
}
