//! Task and launch context discovery for `access.self` and MCP bootstrap.
//!
//! Reads Backmux task environment variables (`BACKMUX_TODO_*`, `BACKMUX_PARENT`,
//! `BACKMUX_NAME`, `BACKMUX_REGISTRY_ID`) so newly launched agents discover
//! their ticket, role, reply target, and next actions in a single call.
use serde_json::{json, Value};

fn non_empty(get: &impl Fn(&str) -> Option<String>, key: &str) -> Option<String> {
    get(key)
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty() && !s.chars().any(char::is_control))
}

fn sanitize_short(s: &str, max_len: usize) -> String {
    s.chars()
        .filter(|c| !c.is_control())
        .take(max_len)
        .collect()
}

/// Build the structured `task` payload for `access.self` from an env lookup.
/// Returns `Value::Null` when none of `BACKMUX_TODO_ID`, `BACKMUX_PARENT`, or
/// `BACKMUX_REGISTRY_ID` are set.
pub fn json_from(get: impl Fn(&str) -> Option<String>) -> Value {
    let todo_id = non_empty(&get, "BACKMUX_TODO_ID");
    let role = non_empty(&get, "BACKMUX_TODO_ROLE");
    let harness = non_empty(&get, "BACKMUX_TODO_HARNESS");
    let review_target = non_empty(&get, "BACKMUX_TODO_REVIEW_TARGET");
    let prompt_file = non_empty(&get, "BACKMUX_TODO_PROMPT_FILE");
    let quota_file = non_empty(&get, "BACKMUX_TODO_QUOTA_FILE");
    let parent = non_empty(&get, "BACKMUX_PARENT");
    let agent_name = non_empty(&get, "BACKMUX_NAME");
    let registry_id = non_empty(&get, "BACKMUX_REGISTRY_ID");

    if todo_id.is_none() && parent.is_none() && registry_id.is_none() {
        return Value::Null;
    }

    let mut next_actions: Vec<String> = Vec::new();
    if let Some(id_str) = todo_id.as_deref() {
        let short_id = sanitize_short(id_str, 24);
        next_actions.push(format!("todo.show {{\"id\":{short_id}}}"));
        next_actions.push(format!(
            "todo.comment {{\"id\":{short_id},\"text\":\"...\"}}"
        ));
        if role.as_deref() == Some("supervisor_review") {
            next_actions.push(format!(
                "todo.state {{\"id\":{short_id},\"state\":\"Merging\"}} (or \"Human Review\" / \"Rework\")"
            ));
        } else if role.as_deref() == Some("review") {
            next_actions.push(format!(
                "todo.state {{\"id\":{short_id},\"state\":\"Merging\"}} (or \"Supervisor Review\" / \"Rework\")"
            ));
        } else {
            next_actions.push(format!(
                "todo.state {{\"id\":{short_id},\"state\":\"Supervisor Review\"}} (or \"Agent Review\")"
            ));
        }
    }
    if let Some(p) = parent.as_deref() {
        next_actions.push(format!(
            "backmux_msg {{\"target\":\"{p}\",\"text\":\"...\"}}"
        ));
    }

    let todo_val = todo_id
        .as_deref()
        .map(|s| s.parse::<i64>().map(Value::from).unwrap_or_else(|_| json!(s)))
        .unwrap_or(Value::Null);

    json!({
        "todo_id": todo_val,
        "role": role,
        "harness": harness,
        "review_target": review_target,
        "prompt_file": prompt_file,
        "quota_file": quota_file,
        "agent_name": agent_name,
        "parent": parent,
        "registry_id": registry_id,
        "next_actions": next_actions,
    })
}

/// Build `access.self`'s `task` payload from the current process environment.
pub fn json_from_env() -> Value {
    json_from(|k| std::env::var(k).ok())
}

/// Build a compact 1–2 line progressive discovery banner for MCP `initialize`
/// and `backmux_catalog`. Returns `None` when neither `BACKMUX_TODO_ID` nor
/// `BACKMUX_PARENT` is set so standard sessions remain byte-identical.
pub fn mcp_banner_from(get: impl Fn(&str) -> Option<String>) -> Option<String> {
    let todo_id = non_empty(&get, "BACKMUX_TODO_ID");
    let role = non_empty(&get, "BACKMUX_TODO_ROLE");
    let review_target = non_empty(&get, "BACKMUX_TODO_REVIEW_TARGET");
    let parent = non_empty(&get, "BACKMUX_PARENT");

    if todo_id.is_none() && parent.is_none() {
        return None;
    }

    let mut lines = Vec::new();
    if let Some(id_str) = todo_id.as_deref() {
        let short_id = sanitize_short(id_str, 24);
        let role_label = role.as_deref().unwrap_or("implementation");
        if role_label == "supervisor_review" {
            let tgt = review_target.as_deref().unwrap_or("previous");
            lines.push(format!(
                "Active task: BM-{short_id} (role: supervisor_review, target: {tgt}). Use todo.show, todo.comment, and todo.state (Merging/Human Review/Rework)."
            ));
        } else if role_label == "review" {
            let tgt = review_target.as_deref().unwrap_or("previous");
            lines.push(format!(
                "Active task: BM-{short_id} (role: review, target: {tgt}). Use todo.show, todo.comment, and todo.state (Merging/Rework)."
            ));
        } else {
            lines.push(format!(
                "Active task: BM-{short_id} (role: {role_label}). Use todo.show, todo.comment, and todo.state (Supervisor Review/Agent Review)."
            ));
        }
    }
    if let Some(p) = parent.as_deref() {
        lines.push(format!("Parent: {p}. Reply via backmux_msg(target=\"{p}\")."));
    }
    Some(lines.join("\n"))
}

/// Build the MCP task banner from the current process environment.
pub fn mcp_banner_from_env() -> Option<String> {
    mcp_banner_from(|k| std::env::var(k).ok())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    fn lookup(pairs: &[(&str, &str)]) -> impl Fn(&str) -> Option<String> {
        let map: BTreeMap<String, String> = pairs
            .iter()
            .map(|(k, v)| ((*k).to_string(), (*v).to_string()))
            .collect();
        move |k| map.get(k).cloned()
    }

    #[test]
    fn empty_env_returns_null_and_none() {
        assert_eq!(json_from(lookup(&[])), Value::Null);
        assert_eq!(mcp_banner_from(lookup(&[])), None);
    }

    #[test]
    fn implementation_worker_context() {
        let env = lookup(&[
            ("BACKMUX_TODO_ID", "42"),
            ("BACKMUX_TODO_ROLE", "implementation"),
            ("BACKMUX_TODO_HARNESS", "claude"),
            ("BACKMUX_NAME", "todo-42-1"),
        ]);
        let val = json_from(&env);
        assert_eq!(val["todo_id"], 42);
        assert_eq!(val["role"], "implementation");
        assert_eq!(val["harness"], "claude");
        let actions = val["next_actions"].as_array().unwrap();
        assert!(actions.iter().any(|v| v.as_str().unwrap().contains("todo.show")));
        assert!(actions.iter().any(|v| v.as_str().unwrap().contains("Supervisor Review")));
        assert!(actions.iter().any(|v| v.as_str().unwrap().contains("Agent Review")));
        assert!(!actions.iter().any(|v| v.as_str().unwrap().contains("Human Review")));
        let banner = mcp_banner_from(&env).unwrap();
        assert!(banner.contains("BM-42"));
        assert!(banner.contains("role: implementation"));
        assert!(banner.contains("Supervisor Review"));
        assert!(!banner.contains("Human Review"));
        assert!(!banner.contains("Parent:"));
    }

    #[test]
    fn review_worker_context() {
        let env = lookup(&[
            ("BACKMUX_TODO_ID", "99"),
            ("BACKMUX_TODO_ROLE", "review"),
            ("BACKMUX_TODO_REVIEW_TARGET", "codex"),
        ]);
        let val = json_from(&env);
        assert_eq!(val["todo_id"], 99);
        assert_eq!(val["review_target"], "codex");
        let actions = val["next_actions"].as_array().unwrap();
        assert!(actions.iter().any(|v| v.as_str().unwrap().contains("Merging")));
        let banner = mcp_banner_from(&env).unwrap();
        assert!(banner.contains("BM-99"));
        assert!(banner.contains("target: codex"));
        assert!(banner.contains("Merging/Rework"));
    }

    #[test]
    fn supervisor_review_worker_context() {
        let env = lookup(&[
            ("BACKMUX_TODO_ID", "77"),
            ("BACKMUX_TODO_ROLE", "supervisor_review"),
            ("BACKMUX_TODO_REVIEW_TARGET", "claude"),
        ]);
        let val = json_from(&env);
        assert_eq!(val["todo_id"], 77);
        assert_eq!(val["role"], "supervisor_review");
        let actions = val["next_actions"].as_array().unwrap();
        assert!(actions.iter().any(|v| v.as_str().unwrap().contains("Human Review")));
        let banner = mcp_banner_from(&env).unwrap();
        assert!(banner.contains("role: supervisor_review"));
        assert!(banner.contains("Merging/Human Review/Rework"));
    }

    #[test]
    fn delegated_child_with_parent() {
        let env = lookup(&[
            ("BACKMUX_PARENT", "strict_scout"),
            ("BACKMUX_NAME", "helper"),
            ("BACKMUX_REGISTRY_ID", "backmux-registry://native/claude@1"),
        ]);
        let val = json_from(&env);
        assert_eq!(val["todo_id"], Value::Null);
        assert_eq!(val["parent"], "strict_scout");
        assert_eq!(val["registry_id"], "backmux-registry://native/claude@1");
        let actions = val["next_actions"].as_array().unwrap();
        assert_eq!(actions.len(), 1);
        assert!(actions[0].as_str().unwrap().contains("strict_scout"));
        let banner = mcp_banner_from(&env).unwrap();
        assert_eq!(
            banner,
            "Parent: strict_scout. Reply via backmux_msg(target=\"strict_scout\")."
        );
    }
}
