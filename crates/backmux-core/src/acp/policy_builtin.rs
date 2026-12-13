//! Built-in policies offered as roles when an agent starts: `default`,
//! `open-network`, and `system`. A policy file with the same name in
//! `~/.config/backmux/policies/` replaces the built-in one.

use super::policy::{default_policy, PermissionDecision, PolicySpec};

/// Built-in role names, in the order the access screen lists them.
pub const BUILTIN_POLICY_NAMES: [&str; 3] = ["default", "open-network", "system"];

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
        label: "this folder and the allow-listed sites, in a sandbox",
        can: &[
            "read, change, and run anything in this folder and the added folders",
            "reach the sites on the default allow list (backmux network inspect default)",
            "work without permission prompts",
        ],
        cannot: &[
            "see the rest of your home folder, other folders, or the Backmux store",
            "reach sites that are not on the allow list",
        ],
    },
    RoleSummary {
        name: "open-network",
        label: "this folder and any site, in a sandbox",
        can: &[
            "read, change, and run anything in this folder and the added folders",
            "reach any site",
            "work without permission prompts",
        ],
        cannot: &["see the rest of your home folder, other folders, or the Backmux store"],
    },
    RoleSummary {
        name: "system",
        label: "your whole machine, as you, no sandbox",
        can: &[
            "read and change any file you can, run any program, reach any site",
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
        "open-network" => spec.network = Some("host".to_string()),
        "system" => {
            spec.builtin_system = true;
            spec.sandbox = Some(false);
            spec.network = None;
        }
        _ => return None,
    }
    spec.name = name.to_string();
    spec.default_permission = PermissionDecision::Allow;
    Some(spec)
}

/// Returns the summary of a built-in role.
pub fn builtin_role(name: &str) -> Option<&'static RoleSummary> {
    BUILTIN_ROLES.iter().find(|r| r.name == name)
}

#[cfg(test)]
#[path = "policy_builtin_tests.rs"]
mod tests;
