//! Saved upstream registrations and the snapshot used by a running broker.
pub mod registry;

use super::{actions::strings, native::Runner, Host, Reply};
use crate::vault::mask::mask_json_value;
use registry::{McpError, McpRegistry, McpServerEntry};
use serde::Serialize;
use serde_json::{json, Value};
use std::{fmt, path::PathBuf, sync::Arc};

#[derive(Clone)]
pub struct RegistrySnapshot {
    path: PathBuf,
    loaded: Arc<McpRegistry>,
}

impl RegistrySnapshot {
    pub fn new(path: PathBuf, loaded: Arc<McpRegistry>) -> Self {
        Self { path, loaded }
    }
}

impl fmt::Debug for RegistrySnapshot {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RegistrySnapshot")
            .field("path", &self.path)
            .finish_non_exhaustive()
    }
}

pub enum UpstreamAction {
    List,
    Add {
        name: String,
        command: Vec<String>,
        tags: Vec<String>,
        description: String,
    },
    Remove(String),
}

#[derive(Debug, Serialize)]
pub struct Registration {
    pub mode: registry::ServerMode,
    pub name: String,
    pub command: Vec<String>,
    pub tags: Vec<String>,
    pub description: String,
    pub env_names: Vec<String>,
    pub credential_names: Vec<String>,
}

#[derive(Debug, Serialize)]
pub struct UpstreamReceipt {
    pub name: Option<String>,
    pub servers: Vec<Registration>,
    pub changed: bool,
    pub restart_required: Option<bool>,
    pub loaded_names: Option<Vec<String>>,
    pub stdout: String,
    pub stderr: String,
    pub cli_status: i32,
}

impl Host {
    pub fn upstream_registry(&mut self, action: UpstreamAction) -> Result<UpstreamReceipt, Reply> {
        self.refresh_mask()?;
        Runner::new(&self.config, Some(&self.masker)).upstream_registry(action)
    }
}

impl Runner<'_> {
    pub(super) fn upstream_action(&self, name: &str, x: &Value) -> Result<Reply, Reply> {
        let action = match name {
            "mcp.add" => UpstreamAction::Add {
                name: x["name"].as_str().unwrap().into(),
                command: strings(&x["command"]),
                tags: x.get("tags").map(strings).unwrap_or_default(),
                description: x["description"].as_str().unwrap_or_default().into(),
            },
            "mcp.rm" => UpstreamAction::Remove(x["name"].as_str().unwrap().into()),
            "mcp.list" => UpstreamAction::List,
            _ => return Err(Reply::fail("unsupported", name, "dispatch")),
        };
        self.upstream_registry(action)
            .map(|receipt| Reply::ok(json!(receipt)))
    }

    fn upstream_registry(&self, action: UpstreamAction) -> Result<UpstreamReceipt, Reply> {
        let (phase, name) = match &action {
            UpstreamAction::List => ("mcp.list", None),
            UpstreamAction::Add { name, .. } => ("mcp.add", Some(name.clone())),
            UpstreamAction::Remove(name) => ("mcp.rm", Some(name.clone())),
        };
        let verb = if phase == "mcp.list" {
            "ls"
        } else {
            &phase[4..]
        };
        let mut args = vec!["mcp".to_owned(), verb.into()];
        if let Some(name) = &name {
            if name.is_empty() || name.starts_with('-') || name.contains('\0') {
                return Err(Reply::fail(
                    "invalid_operand",
                    "Provide a server name.",
                    phase,
                ));
            }
            args.push(name.clone());
        }
        if let UpstreamAction::Add {
            command,
            tags,
            description,
            ..
        } = &action
        {
            if command.is_empty() || command.iter().any(|word| word.contains('\0')) {
                return Err(Reply::fail(
                    "invalid_command",
                    "Provide a command without null characters.",
                    phase,
                ));
            }
            args.extend(tags.iter().cloned());
            args.push(description.clone());
            args.push("--".into());
            args.extend_from_slice(command);
        }
        self.config
            .check(&args)
            .map_err(|e| Reply::fail("access_denied", &e.to_string(), phase))?;
        let snapshot = self.config.upstream_registry.as_ref();
        let path = snapshot
            .map(|r| r.path.clone())
            .unwrap_or_else(McpRegistry::default_path);
        let mask = |s: &str| self.masker.map_or_else(|| s.to_owned(), |m| m.mask_str(s));
        let failure = |error: McpError| {
            let code = match error {
                McpError::Json(_) => "invalid_registry",
                McpError::NotFound(_) => "not_found",
                McpError::InvalidArg(_) => "invalid_registration",
                _ => "registry_io",
            };
            let message = mask(&error.to_string());
            let mut reply = Reply::fail(code, &message, phase);
            reply.body["error"]["cli_status"] = json!(1);
            reply.body["data"] =
                json!({"stdout":"","stderr":format!("backmux: {message}\n"),"cli_status":1});
            reply
        };
        let mut stdout = String::new();
        let mut servers = Vec::new();
        let (saved, changed) = if matches!(action, UpstreamAction::List) {
            let (saved, raw) = McpRegistry::snapshot(&path).map_err(failure)?;
            stdout = raw;
            // A credential can contain quotes or newlines. Mask decoded strings
            // before serializing the compatibility JSON.
            if let Some(masker) = self.masker.filter(|m| !m.is_empty() && !stdout.is_empty()) {
                let mut json: Value = serde_json::from_str(&stdout).map_err(|_| {
                    failure(McpError::Json("Cannot decode the saved registry.".into()))
                })?;
                mask_json_value(&mut json, masker);
                stdout = json.to_string();
            }
            for (key, entry) in &saved.servers {
                servers.push(Registration {
                    mode: entry.mode,
                    name: mask(key),
                    command: std::iter::once(&entry.command)
                        .chain(&entry.args)
                        .map(|v| mask(v))
                        .collect(),
                    tags: entry.tags.iter().map(|v| mask(v)).collect(),
                    description: mask(&entry.description),
                    env_names: entry.env.keys().map(|v| mask(v)).collect(),
                    credential_names: entry.secret_refs.keys().map(|v| mask(v)).collect(),
                });
            }
            (saved, false)
        } else {
            if self.operation.is_some_and(|op| !op.admit_effect(phase)) {
                return Err(Reply::fail(
                    "cancelled",
                    "Registry update cancelled.",
                    phase,
                ));
            }
            match action {
                UpstreamAction::Remove(key) => McpRegistry::unregister(&path, &key),
                UpstreamAction::Add {
                    name,
                    command,
                    tags,
                    description,
                } => {
                    let mut words = command.into_iter();
                    McpRegistry::register(
                        &path,
                        McpServerEntry {
                            mode: Default::default(),
                            name,
                            command: words.next().unwrap_or_default(),
                            args: words.collect(),
                            tags: registry::parse_tags(&tags.join(",")),
                            description,
                            env: Default::default(),
                            secret_refs: Default::default(),
                        },
                    )
                }
                UpstreamAction::List => unreachable!(),
            }
            .map_err(failure)?
        };
        Ok(UpstreamReceipt {
            name: name.as_deref().map(mask),
            servers,
            changed,
            restart_required: snapshot.map(|r| *r.loaded != saved),
            loaded_names: snapshot.map(|r| r.loaded.servers.keys().map(|key| mask(key)).collect()),
            stdout,
            stderr: String::new(),
            cli_status: 0,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::Config;

    #[test]
    fn typed_host_uses_the_configured_registry_without_an_executable() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("custom.json");
        let config = Config {
            upstream_registry: Some(RegistrySnapshot::new(path.clone(), Arc::default())),
            backmux_bin: dir.path().join("missing").display().to_string(),
            verbs: vec!["mcp".into()],
            control: true,
            ..Default::default()
        };
        let mut host = Host::open(config.clone()).unwrap();
        let result = host
            .upstream_registry(UpstreamAction::Add {
                name: "demo".into(),
                command: vec!["server".into(), "one two".into()],
                tags: vec!["dev".into()],
                description: String::new(),
            })
            .unwrap();
        assert_eq!(result.restart_required, Some(true));
        assert_eq!(
            McpRegistry::load(&path).unwrap().get("demo").unwrap().args,
            ["one two"]
        );
        let listed = host.call("mcp.list", json!({}), Some(false)).unwrap();
        assert_eq!(
            listed.body["data"]["servers"][0]["command"],
            json!(["server", "one two"])
        );
        let mut denied = Host::open(Config {
            control: false,
            ..config
        })
        .unwrap();
        let error = denied
            .upstream_registry(UpstreamAction::Remove("demo".into()))
            .unwrap_err();
        assert_eq!(error.body["error"]["code"], "access_denied");
        let result = host
            .upstream_registry(UpstreamAction::Remove("demo".into()))
            .unwrap();
        assert_eq!(result.restart_required, Some(false));
    }
}
