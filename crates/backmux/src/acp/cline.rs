//! Cline 3.0.77 accepts the ACP server list but loads tools from its settings
//! file. Give each local broker its own copy for the lifetime of the child.
use std::collections::BTreeMap;
use std::fs::{self, OpenOptions};
use std::io::{self, ErrorKind};
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::PathBuf;

use serde_json::{json, Value};
use tempfile::TempDir;

use super::broker::AcpBrokerConfig;
use super::protocol::{McpNamespace, McpServerConfig};

pub(crate) const SETTINGS_PATH: &str = "CLINE_MCP_SETTINGS_PATH";

pub(crate) fn server_entry(server: &McpServerConfig) -> Value {
    let env: BTreeMap<_, _> = server.env.iter().map(|v| (&v.name, &v.value)).collect();
    json!({"command":server.command, "args":server.args, "env":env, "disabled":false})
}

fn settings_path(config: &AcpBrokerConfig, env: &[(String, String)]) -> io::Result<PathBuf> {
    let path = |key: &str| {
        env.iter()
            .rev()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v.clone())
            .or_else(|| std::env::var(key).ok())
            .filter(|v| !v.trim().is_empty())
            .map(|v| PathBuf::from(v.trim()))
    };
    let source = if let Some(file) = path(SETTINGS_PATH) {
        file
    } else {
        let data = if let Some(data) = path("CLINE_DATA_DIR") {
            data
        } else if let Some(root) = path("CLINE_DIR") {
            root.join("data")
        } else {
            let home = match path("HOME") {
                Some(home) => home,
                None => super::home::resolve_home_dir().map_err(io::Error::other)?,
            };
            home.join(".cline/data")
        };
        data.join("settings/cline_mcp_settings.json")
    };
    Ok(PathBuf::from(config.cwd.as_deref().unwrap_or(".")).join(source))
}

fn private_settings(
    config: &AcpBrokerConfig,
    env: &mut Vec<(String, String)>,
    servers: &[McpServerConfig],
) -> io::Result<TempDir> {
    let mut settings: Value = match fs::read(settings_path(config, env)?) {
        Ok(bytes) => serde_json::from_slice(&bytes)?,
        Err(e) if e.kind() == ErrorKind::NotFound => json!({}),
        Err(e) => return Err(e),
    };
    let invalid = || io::Error::new(ErrorKind::InvalidData, "Invalid Cline MCP settings");
    let entries = settings
        .as_object_mut()
        .ok_or_else(invalid)?
        .entry("mcpServers")
        .or_insert_with(|| json!({}))
        .as_object_mut()
        .ok_or_else(invalid)?;
    for server in servers {
        if entries
            .get(&server.name)
            .is_some_and(|s| s["disabled"] == true)
        {
            continue;
        }
        entries.insert(server.name.clone(), server_entry(server));
    }
    let dir = tempfile::Builder::new()
        .prefix("backmux-cline-")
        .permissions(fs::Permissions::from_mode(0o700))
        .tempdir()?;
    let file = std::path::absolute(dir.path().join("cline_mcp_settings.json"))?;
    let out = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&file)?;
    serde_json::to_writer(out, &settings)?;
    let name = file.to_str().ok_or_else(invalid)?;
    env.retain(|(k, _)| k != SETTINGS_PATH);
    env.push((SETTINGS_PATH.into(), name.into()));
    Ok(dir)
}

pub(super) fn configure(
    config: &AcpBrokerConfig,
    env: &mut Vec<(String, String)>,
) -> Option<TempDir> {
    if config.host.is_some()
        || !super::harnesses::same_harness_or_id(config.harness.as_deref()?, "cline")
        || !matches!(
            config.command.first().map(String::as_str),
            None | Some(super::auth::LOGIN | super::auth::KEY)
        )
    {
        return None;
    }
    let id = config
        .backmux_session_id
        .as_deref()
        .filter(|s| !s.is_empty())?;
    let bin = super::transport::resolve_local_backmux_bin(config.backmux_bin.as_deref())?;
    let servers = McpNamespace::Standard.servers(&bin, id, config.role.as_deref(), true);
    match private_settings(config, env, &servers) {
        Ok(dir) => Some(dir),
        Err(error) => {
            // A settings file can contain private data. Never echo its contents.
            eprintln!(
                "backmux: could not prepare Cline MCP settings ({}). Using Cline's own settings.",
                error.kind()
            );
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::acp::protocol::backmux_mcp_server_config_with_role;

    fn setup(root: &std::path::Path) -> (AcpBrokerConfig, Vec<(String, String)>) {
        let config = AcpBrokerConfig {
            harness: Some("cline".into()),
            cwd: Some(root.to_str().unwrap().to_owned()),
            backmux_session_id: Some("first".into()),
            ..Default::default()
        };
        let env = vec![
            ("HOME".into(), root.to_str().unwrap().to_owned()),
            ("CLINE_DIR".into(), "".into()),
            ("CLINE_DATA_DIR".into(), "".into()),
            (SETTINGS_PATH.into(), "".into()),
        ];
        (config, env)
    }

    #[test]
    fn honors_cline_path_precedence_relative_to_child() {
        let root = tempfile::tempdir().unwrap();
        let (config, mut env) = setup(root.path());
        for (key, value, want) in [
            ("HOME", ".", ".cline/data/settings/cline_mcp_settings.json"),
            (
                "CLINE_DIR",
                "cline",
                "cline/data/settings/cline_mcp_settings.json",
            ),
            (
                "CLINE_DATA_DIR",
                "data",
                "data/settings/cline_mcp_settings.json",
            ),
            (SETTINGS_PATH, " custom.json ", "custom.json"),
        ] {
            env.push((key.into(), value.into()));
            assert_eq!(
                settings_path(&config, &env).unwrap(),
                root.path().join(want)
            );
        }
    }

    #[test]
    fn isolated_copies_keep_other_servers_and_bind_each_session() {
        let root = tempfile::tempdir().unwrap();
        let (config, mut env) = setup(root.path());
        let original = json!({"other":42,"mcpServers":{
            "other":{"command":"existing","disabled":false},
            "backmux":{"command":"old"},
            "bm_docs":{"command":"disabled","disabled":true}
        }});
        let file = root.path().join("custom.json");
        fs::write(&file, original.to_string()).unwrap();
        env.push((SETTINGS_PATH.into(), "custom.json".into()));
        let launch = |id: &str| {
            let server = backmux_mcp_server_config_with_role(
                "/bin with space/backmux",
                id,
                Some("operator"),
            );
            let mut direct = server.clone();
            direct.name = "bm_docs".into();
            let mut child = env.clone();
            let guard = private_settings(&config, &mut child, &[server, direct]).unwrap();
            let path = settings_path(&config, &child).unwrap();
            assert!(path.is_absolute());
            assert_eq!(
                fs::metadata(&path).unwrap().permissions().mode() & 0o777,
                0o600
            );
            let value: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
            assert_eq!(value["other"], 42);
            assert_eq!(
                value["mcpServers"]["other"],
                original["mcpServers"]["other"]
            );
            assert_eq!(
                value["mcpServers"]["bm_docs"],
                original["mcpServers"]["bm_docs"]
            );
            assert_eq!(
                value["mcpServers"]["backmux"],
                json!({
                    "command":"/bin with space/backmux","args":["mcp","--session",id,"--control"],
                    "env":{"BACKMUX_ROLE":"operator"},"disabled":false
                })
            );
            (guard, path)
        };
        let (first, a) = launch("first");
        let (second, b) = launch("second");
        assert_ne!(a, b);
        drop(first);
        assert!(!a.exists() && b.exists());
        drop(second);
        assert!(!b.exists());
        assert_eq!(fs::read_to_string(file).unwrap(), original.to_string());
    }

    #[test]
    fn malformed_settings_never_get_overwritten_or_echoed() {
        let root = tempfile::tempdir().unwrap();
        let (config, mut env) = setup(root.path());
        env.push((SETTINGS_PATH.into(), "custom.json".into()));
        let before = env.clone();
        for text in ["not-json", "[]", r#"{"mcpServers":false}"#] {
            let file = root.path().join("custom.json");
            fs::write(&file, text).unwrap();
            assert!(private_settings(&config, &mut env, &[]).is_err());
            assert_eq!(env, before);
            assert_eq!(fs::read_to_string(file).unwrap(), text);
        }
    }

    #[test]
    fn skips_other_harnesses_remote_routes_and_unbound_commands() {
        let root = tempfile::tempdir().unwrap();
        let (base, mut env) = setup(root.path());
        let before = env.clone();
        for config in [
            AcpBrokerConfig {
                host: Some("remote".into()),
                ..base.clone()
            },
            AcpBrokerConfig {
                harness: Some("other".into()),
                ..base.clone()
            },
            AcpBrokerConfig {
                backmux_session_id: None,
                ..base.clone()
            },
            AcpBrokerConfig {
                command: vec!["@backmux-route".into()],
                ..base.clone()
            },
            AcpBrokerConfig {
                command: vec!["other".into()],
                ..base
            },
        ] {
            assert!(configure(&config, &mut env).is_none());
        }
        assert_eq!(env, before);
    }
}
