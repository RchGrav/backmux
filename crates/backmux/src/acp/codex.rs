//! Keep the user's Codex home and unrelated MCP servers. The session broker
//! supplies the Backmux tools with its own identity over ACP.
use std::{path::Path, process::Command};

use super::{harnesses::same_harness_or_id, home::resolve_home_dir};

/// Apply a thread override only for an existing Backmux stdio launch.
/// Let Codex handle malformed configuration and explicit server overrides.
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
    let server = parsed.get("mcp_servers")?.get("backmux")?;
    if server.get("enabled").and_then(toml::Value::as_bool) == Some(false)
        || Path::new(server.get("command")?.as_str()?).file_name()? != "backmux"
        || server.get("args")?.as_array()?.first()?.as_str()? != "mcp"
    {
        return None;
    }
    let mut config: serde_json::Value = serde_json::from_str(current.unwrap_or("{}")).ok()?;
    let overrides = config.as_object_mut()?;
    if overrides.keys().any(|k| k.starts_with("mcp_servers.backmux.")) {
        return None;
    }
    let servers = overrides
        .entry("mcp_servers")
        .or_insert_with(|| serde_json::json!({}))
        .as_object_mut()?;
    if servers.contains_key("backmux") {
        return None;
    }
    servers.insert("backmux".into(), serde_json::json!({"enabled":false}));
    Some(config.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    const GLOBAL: &str = "[mcp_servers.backmux]\ncommand = '/bin/backmux'\nargs = ['mcp']\n";

    #[test]
    fn override_only_the_general_backmux_server_in_the_child() {
        let original = r#"{"model":"example","mcp_servers":{"docs":{"enabled":true}}}"#;
        let value = override_config(GLOBAL, Some(original)).unwrap();
        let changed: serde_json::Value = serde_json::from_str(&value).unwrap();
        assert_eq!(changed["model"], "example");
        assert_eq!(changed["mcp_servers"]["docs"]["enabled"], true);
        assert_eq!(changed["mcp_servers"]["backmux"]["enabled"], false);
        assert!(override_config(GLOBAL, Some(&value)).is_none());
    }

    #[test]
    fn leave_disabled_unrelated_or_unreadable_settings_alone() {
        for doc in [
            format!("{GLOBAL}enabled = false"),
            GLOBAL.replace("/bin/backmux", "/bin/another"),
            GLOBAL.replace("mcp'", "help'"),
            "[mcp_servers.backmux]\nurl='http://localhost'".to_string(),
            "bad toml".to_string(),
        ] {
            assert!(override_config(&doc, None).is_none());
        }
        assert!(override_config(GLOBAL, Some("not json")).is_none());
    }
}
