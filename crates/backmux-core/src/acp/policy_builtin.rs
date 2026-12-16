//! Built-in policies offered as roles when an agent starts: `default`, `ask`,
//! and `system`. A policy file with the same name in
//! `~/.config/backmux/policies/` replaces the built-in one.

use super::policy::{default_policy, PermissionDecision, PolicySpec};

/// Built-in role names, in the order the access screen lists them.
pub const BUILTIN_POLICY_NAMES: [&str; 3] = ["default", "ask", "system"];

/// What a built-in role gives its agent, for the access screen and its help.
pub struct RoleSummary {
    pub name: &'static str,
    pub label: &'static str,
    pub can: &'static [&'static str],
    pub cannot: &'static [&'static str],
}

pub const BUILTIN_ROLES: [RoleSummary; 3] = [
    RoleSummary {
        name: "default",
        label: "Auto-approve tools · runs as your user",
        can: &[
            "read and change files, run commands, and reach sites as your user",
            "work without permission prompts",
        ],
        cannot: &[
            "manage Backmux policies",
            "do what your user account cannot (it gets no root rights of its own)",
        ],
    },
    RoleSummary {
        name: "ask",
        label: "Ask before tool calls · runs as your user",
        can: &[
            "request approval in the interface before each tool call",
            "run approved operations as your user",
        ],
        cannot: &[
            "run unapproved tool calls without an attached controller",
            "manage Backmux policies",
        ],
    },
    RoleSummary {
        name: "system",
        label: "System administration · full access as your user",
        can: &[
            "read and change any file you can, run any program, reach any site",
            "manage Backmux policies through control MCP",
            "work without permission prompts",
        ],
        cannot: &["do what your user account cannot (it gets no root rights of its own)"],
    },
];

/// Returns the built-in policy named `name`, or `None` for other names.
pub fn builtin_policy(name: &str) -> Option<PolicySpec> {
    let mut spec = default_policy();
    match name {
        "default" => {}
        "ask" => {
            spec.skip_permissions = Some(false);
            spec.default_permission = PermissionDecision::Ask;
            spec.permissions = [None; 9];
        }
        "system" => {
            spec.builtin_system = true;
        }
        _ => return None,
    }
    spec.name = name.to_string();
    Some(spec)
}

/// Returns the summary of a built-in role.
pub fn builtin_role(name: &str) -> Option<&'static RoleSummary> {
    BUILTIN_ROLES.iter().find(|r| r.name == name)
}

#[cfg(test)]
#[path = "policy_builtin_tests.rs"]
mod tests;
