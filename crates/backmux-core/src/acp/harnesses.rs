//! Declarative registry of known ACP agent harnesses.
//!
//! Each entry defines the command, ACP launch flags, isolation environment
//! overrides, vault secret mappings (`ENV_VAR -> SECRET_NAME`), and user-space
//! remote installation command.

use crate::vault::Vault;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HarnessSpec {
    pub name: &'static str,
    pub command: &'static str,
    pub acp_args: &'static [&'static str],
    /// Static environment overrides applied on spawn (e.g. per-pane isolation).
    pub env_overrides: &'static [(&'static str, &'static str)],
    /// Default mappings from child environment variable to vault secret name.
    pub secret_mappings: &'static [(&'static str, &'static str)],
    /// User-space install command for remote hosts (no root required).
    pub remote_install_cmd: &'static str,
}

const HARNESSES: &[HarnessSpec] = &[
    HarnessSpec {
        name: "claude",
        command: "npx",
        acp_args: &["-y", "@agentclientprotocol/claude-agent-acp"],
        env_overrides: &[],
        secret_mappings: &[
            ("CLAUDE_CODE_OAUTH_TOKEN", "claude-token"),
            ("ANTHROPIC_API_KEY", "anthropic-api-key"),
        ],
        remote_install_cmd: "npm install --prefix ~/.local -g @agentclientprotocol/claude-agent-acp",
    },
    HarnessSpec {
        name: "codex",
        command: "npx",
        acp_args: &["-y", "@agentclientprotocol/codex-acp"],
        // Disable shared exec server and MCP config filtering so each pane
        // runs isolated and retains Backmux's injected mcpServers.
        env_overrides: &[
            ("CODEX_EXEC_SERVER_URL", ""),
            ("DISABLE_MCP_CONFIG_FILTERING", "1"),
        ],
        secret_mappings: &[("OPENAI_API_KEY", "openai-api-key")],
        remote_install_cmd: "npm install --prefix ~/.local -g @agentclientprotocol/codex-acp",
    },
    HarnessSpec {
        name: "opencode",
        command: "opencode",
        acp_args: &["acp"],
        env_overrides: &[],
        secret_mappings: &[
            ("ANTHROPIC_API_KEY", "anthropic-api-key"),
            ("OPENAI_API_KEY", "openai-api-key"),
        ],
        remote_install_cmd: "curl -fsSL https://opencode.ai/install | bash",
    },
    HarnessSpec {
        name: "agy",
        command: "agy",
        acp_args: &["acp"],
        env_overrides: &[],
        secret_mappings: &[("GEMINI_API_KEY", "gemini-api-key")],
        remote_install_cmd: "npm install --prefix ~/.local -g @google/antigravity",
    },
    HarnessSpec {
        name: "gemini",
        command: "gemini",
        acp_args: &["--experimental-acp"],
        env_overrides: &[],
        secret_mappings: &[("GEMINI_API_KEY", "gemini-api-key")],
        remote_install_cmd: "npm install --prefix ~/.local -g @google/gemini-cli",
    },
];

/// Looks up a built-in harness by name (case-insensitive).
pub fn find_harness(name: &str) -> Option<&'static HarnessSpec> {
    HARNESSES
        .iter()
        .find(|h| h.name.eq_ignore_ascii_case(name))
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
                if let Some(secret_val) = v.get(secret_name) {
                    out.push(((*env_var).to_string(), secret_val.to_string()));
                }
            }
        }
        out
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
    fn registry_contains_expected_harnesses_and_codex_isolation() {
        for name in ["claude", "codex", "opencode", "agy", "gemini"] {
            let spec = find_harness(name).expect("harness should be registered");
            assert_eq!(spec.name, name);
            assert!(!spec.remote_install_cmd.is_empty());
        }

        let codex = find_harness("codex").unwrap();
        assert!(codex
            .env_overrides
            .contains(&("CODEX_EXEC_SERVER_URL", "")));
        assert!(codex
            .env_overrides
            .contains(&("DISABLE_MCP_CONFIG_FILTERING", "1")));
        assert_eq!(codex.command, "npx");
        assert!(codex.acp_args.contains(&"@agentclientprotocol/codex-acp"));

        let claude = find_harness("claude").unwrap();
        assert_eq!(claude.command, "npx");
        assert!(claude.acp_args.contains(&"@agentclientprotocol/claude-agent-acp"));

        let agy = find_harness("agy").unwrap();
        assert_eq!(agy.argv(), vec!["agy", "acp"]);
        assert!(find_harness("unknown-agent").is_none());
    }
}
