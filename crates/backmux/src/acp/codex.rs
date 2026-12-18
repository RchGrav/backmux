//! Preserve Codex login, model and permission settings. The session broker
//! supplies the Backmux tools with its own identity over ACP.
use std::process::Command;

use super::{harnesses::same_harness_or_id, home::resolve_home_dir};

/// Use a per-thread override for user-configured MCP servers. Codex may
/// also load project, plugin or managed servers outside the user file.
pub(super) fn configure(cmd: &mut Command, harness: Option<&str>) {
    if !harness.is_some_and(|h| same_harness_or_id(h, "codex")) {
        return;
    }
    let env = |key: &str| {
        cmd.get_envs()
            .find(|(k, _)| *k == key)
            .map(|(_, v)| v.map(ToOwned::to_owned))
            .unwrap_or_else(|| std::env::var_os(key))
    };
    let Some(home) = env("CODEX_HOME")
        .map(std::path::PathBuf::from)
        .or_else(|| resolve_home_dir().ok().map(|h| h.join(".codex")))
    else {
        return;
    };
    if !home.is_absolute() {
        return;
    }
    let Ok(text) = std::fs::read_to_string(home.join("config.toml")) else {
        return;
    };
    let config = env("CODEX_CONFIG");
    if let Some(value) = override_config(&text, config.as_deref().and_then(|c| c.to_str())) {
        cmd.env("CODEX_CONFIG", value);
    }
}

fn override_config(text: &str, current: Option<&str>) -> Option<String> {
    let parsed: toml::Value = toml::from_str(text).ok()?;
    let definitions = parsed.get("mcp_servers")?.as_table()?;
    let mut config: serde_json::Value = serde_json::from_str(current.unwrap_or("{}")).ok()?;
    let overrides = config.as_object_mut()?;
    let servers = overrides
        .entry("mcp_servers")
        .or_insert_with(|| serde_json::json!({}))
        .as_object_mut()?;
    let mut changed = false;
    for (name, definition) in definitions {
        if definition.get("enabled").and_then(toml::Value::as_bool) == Some(false)
            || !name.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
        {
            continue;
        }
        let entry = servers.entry(name).or_insert_with(|| serde_json::json!({})).as_object_mut()?;
        entry.insert("enabled".into(), false.into());
        changed = true;
    }
    changed.then(|| config.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    const GLOBAL: &str = "[mcp_servers.backmux]\ncommand = '/bin/backmux'\nargs = ['mcp']\n";

    #[test]
    fn override_user_mcp_servers_only_in_the_codex_child() {
        let original = r#"{"model":"example","mcp_servers":{"docs":{"enabled":true}}}"#;
        let doc = format!("{GLOBAL}[mcp_servers.docs]\nurl = 'https://example.invalid/'");
        let value = override_config(&doc, Some(original)).unwrap();
        let changed: serde_json::Value = serde_json::from_str(&value).unwrap();
        assert_eq!(changed["model"], "example");
        assert_eq!(changed["mcp_servers"]["docs"]["enabled"], false);
        assert_eq!(changed["mcp_servers"]["backmux"]["enabled"], false);
        assert!(!value.contains("example.invalid") && !value.contains("/bin/backmux"));
    }

    #[test]
    fn leave_disabled_or_unreadable_settings_alone() {
        assert!(override_config(&format!("{GLOBAL}enabled = false"), None).is_none());
        assert!(override_config("bad toml", None).is_none());
        assert!(override_config(GLOBAL, Some("not json")).is_none());
    }
}
