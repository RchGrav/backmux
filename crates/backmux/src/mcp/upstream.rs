//! Lazy stdio MCP upstream client pool.
//!
//! Spawns registered upstream MCP servers on first use, injects decrypted
//! vault secrets into the child process environment only, caches `tools/list`,
//! and masks all tool outputs through `SecretMasker`.

use super::stdio::StdioClient;
use crate::mcp::registry::{McpError, McpRegistry, McpServerEntry};
use crate::vault::mask::{mask_json_value, SecretMasker};
use crate::vault::Vault;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::process::{Child, Command, Stdio};
use std::time::Duration;

/// Default per-call timeout for upstream MCP requests (30s).
pub(crate) use crate::api::DEFAULT_CALL_TIMEOUT;

struct UpstreamConn {
    child: Child,
    client: StdioClient,
    cached_tools: Option<Vec<Value>>,
    instructions: Option<String>,
}

impl UpstreamConn {
    fn spawn(entry: &McpServerEntry, vault: Option<&Vault>) -> Result<Self, McpError> {
        let mut cmd = Command::new(&entry.command);
        cmd.args(&entry.args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());

        for (k, v) in &entry.env {
            cmd.env(k, v);
        }

        // Resolve secret_refs into child environment only.
        for (env_var, secret_name) in &entry.secret_refs {
            let Some(v) = vault else {
                return Err(McpError::Upstream(format!(
                    "server '{}' needs a vault credential for {}",
                    entry.name, env_var
                )));
            };
            let Some(val) = v.get(secret_name) else {
                return Err(McpError::Upstream(format!(
                    "server '{}' lacks a vault credential for {}",
                    entry.name, env_var
                )));
            };
            cmd.env(env_var, val);
        }

        let mut child = cmd.spawn().map_err(|e| {
            McpError::Upstream(format!(
                "failed to spawn MCP server '{}' ({}): {e}",
                entry.name, entry.command
            ))
        })?;
        let client = match StdioClient::open(&mut child, None) {
            Ok(client) => client,
            Err(err) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(err);
            }
        };
        let mut conn = Self {
            child,
            client,
            cached_tools: None,
            instructions: None,
        };
        conn.instructions = conn.client.initialize()?["instructions"].as_str().map(str::to_owned);
        Ok(conn)
    }

    fn list_tools(&mut self) -> Result<Vec<Value>, McpError> {
        if let Some(cached) = &self.cached_tools {
            return Ok(cached.clone());
        }
        let res = self
            .client
            .request("tools/list", Some(json!({})), DEFAULT_CALL_TIMEOUT)?;
        let tools = res
            .get("tools")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        self.cached_tools = Some(tools.clone());
        Ok(tools)
    }
}

impl Drop for UpstreamConn {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// Pool of lazily spawned upstream MCP servers.
pub struct UpstreamPool {
    registry: std::sync::Arc<McpRegistry>,
    pub(super) managed_agent: fn() -> bool,
    conns: HashMap<String, UpstreamConn>,
}

impl UpstreamPool {
    pub fn new(registry: McpRegistry) -> Self {
        Self::from_snapshot(std::sync::Arc::new(registry))
    }

    pub(super) fn from_snapshot(registry: std::sync::Arc<McpRegistry>) -> Self {
        Self {
            registry,
            managed_agent: crate::api::managed_agent_caller,
            conns: HashMap::new(),
        }
    }

    pub fn registry(&self) -> &McpRegistry {
        &self.registry
    }

    fn get_or_spawn(
        &mut self,
        server_name: &str,
        vault: Option<&Vault>,
    ) -> Result<&mut UpstreamConn, McpError> {
        if !self.conns.contains_key(server_name) {
            let entry = self
                .registry
                .get(server_name)
                .ok_or_else(|| McpError::NotFound(server_name.to_string()))?
                .clone();
            if !entry.secret_refs.is_empty() && !(self.managed_agent)() {
                return Err(McpError::Upstream(
                    "Only Backmux agents can pass vault credentials to programs.".into(),
                ));
            }
            let conn = UpstreamConn::spawn(&entry, vault)?;
            self.conns.insert(server_name.to_string(), conn);
        }
        self.conns
            .get_mut(server_name)
            .ok_or_else(|| McpError::NotFound(server_name.to_string()))
    }

    pub(super) fn instructions(
        &mut self,
        name: &str,
        vault: Option<&Vault>,
        masker: &SecretMasker,
    ) -> Result<Option<String>, McpError> {
        let conn = self.get_or_spawn(name, vault).map_err(|e| mask_mcp_error(e, masker))?;
        Ok(conn.instructions.as_deref().map(|text| masker.mask_str(text)))
    }

    pub fn list_tools(
        &mut self,
        server_name: &str,
        vault: Option<&Vault>,
        masker: &SecretMasker,
    ) -> Result<Vec<Value>, McpError> {
        let res = self.get_or_spawn(server_name, vault).map_err(|e| mask_mcp_error(e, masker))?.list_tools();
        match res {
            Ok(mut tools) => {
                for tool in &mut tools {
                    mask_json_value(tool, masker);
                }
                Ok(tools)
            }
            Err(e) => {
                if matches!(e, McpError::Io(_)) {
                    self.conns.remove(server_name);
                }
                Err(mask_mcp_error(e, masker))
            }
        }
    }

    pub fn call_tool(
        &mut self,
        server_name: &str,
        tool_name: &str,
        arguments: Value,
        vault: Option<&Vault>,
        masker: &SecretMasker,
    ) -> Result<Value, McpError> {
        self.call_tool_with_timeout(
            server_name,
            tool_name,
            arguments,
            vault,
            masker,
            DEFAULT_CALL_TIMEOUT,
        )
    }

    pub fn call_tool_with_timeout(
        &mut self,
        server_name: &str,
        tool_name: &str,
        arguments: Value,
        vault: Option<&Vault>,
        masker: &SecretMasker,
        timeout: Duration,
    ) -> Result<Value, McpError> {
        let res = self
            .get_or_spawn(server_name, vault).map_err(|e| mask_mcp_error(e, masker))?
            .client
            .call_tool(tool_name, arguments, timeout);
        match res {
            Ok(mut result) => {
                mask_json_value(&mut result, masker);
                Ok(result)
            }
            Err(e) => {
                if matches!(e, McpError::Io(_)) {
                    self.conns.remove(server_name);
                }
                Err(mask_mcp_error(e, masker))
            }
        }
    }
}

fn mask_mcp_error(err: McpError, masker: &SecretMasker) -> McpError {
    match err {
        McpError::Upstream(msg) => McpError::Upstream(masker.mask_str(&msg)),
        McpError::Io(msg) => McpError::Io(masker.mask_str(&msg)),
        McpError::Json(msg) => McpError::Json(masker.mask_str(&msg)),
        other => other,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;
    use std::fs;
    use std::io::Cursor;

    use rand::rngs::OsRng;
    use rand::RngCore;

    use crate::mcp::{McpServer, McpServerConfig};
    use crate::vault::machine_id::with_machine_id_override;

    #[test]
    fn dead_upstream_is_evicted_and_respawned_and_errors_are_masked() {
        let mut r = [0u8; 8];
        OsRng.fill_bytes(&mut r);
        let dir = std::env::temp_dir().join(format!(
            "backmux-mcp-respawn-{}-{:016x}",
            std::process::id(),
            u64::from_le_bytes(r)
        ));
        fs::create_dir_all(&dir).unwrap();
        let vault_path = dir.join("vault.bmv1");
        let reg_path = dir.join("mcp.json");
        let marker = dir.join("crashed_once");

        let crash_script = format!(
            "while IFS= read -r line; do case \"$line\" in \
             *'\"initialize\"'*) printf '{{\"jsonrpc\":\"2.0\",\"id\":1,\"result\":{{\"protocolVersion\":\"2024-11-05\",\"capabilities\":{{\"tools\":{{}}}}}}}}\\n' ;; \
             *'\"tools/call\"'*) id=$(printf '%s' \"$line\" | sed -n 's/.*\"id\":\\([0-9]*\\).*/\\1/p'); \
               if [ ! -f \"{m}\" ]; then : > \"{m}\"; exit 1; fi; \
               case \"$line\" in \
                 *'\"fail_secret\"'*) printf '{{\"jsonrpc\":\"2.0\",\"id\":%s,\"error\":{{\"code\":-32000,\"message\":\"bad key %s\"}}}}\\n' \"$id\" \"$UPSTREAM_SECRET\" ;; \
                 *) printf '{{\"jsonrpc\":\"2.0\",\"id\":%s,\"result\":{{\"%s\":\"ok\"}}}}\\n' \"$id\" \"$UPSTREAM_SECRET\" ;; \
               esac ;; \
             esac; done",
            m = marker.display()
        );

        with_machine_id_override("mcp-respawn-machine", || {
            let mut v = Vault::open(&vault_path).unwrap();
            v.set("api-tok", "tok_crash_secret_777").unwrap();
            drop(v);

            let mut reg = McpRegistry::default();
            let mut secret_refs = BTreeMap::new();
            secret_refs.insert("UPSTREAM_SECRET".to_string(), "api-tok".to_string());
            reg.add(McpServerEntry {
                mode: Default::default(),
                name: "flaky".to_string(),
                command: "sh".to_string(),
                args: vec!["-c".to_string(), crash_script],
                env: BTreeMap::new(),
                secret_refs,
                tags: Vec::new(),
                description: "Flaky MCP".to_string(),
            })
            .unwrap();
            reg.save(&reg_path).unwrap();

            let mut server = McpServer::open(McpServerConfig {
                session_id: "s1".to_string(),
                registry_path: reg_path.clone(),
                vault_path: Some(vault_path.clone()),
                expose: Vec::new(),
                verbs: Vec::new(),
                store_dir: Default::default(),
                control: true,
                backmux_bin: "backmux".to_string(),
                caller: Default::default(),
            })
            .unwrap();

            assert!(matches!(
                server.pool.get_or_spawn("flaky", None),
                Err(McpError::Upstream(message)) if message.contains("Only Backmux agents")
            ));
            server.pool.managed_agent = || true;
            let input = [
                json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"backmux_call","arguments":{"target":"flaky/ping","arguments":{}}}}),
                json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"backmux_call","arguments":{"target":"flaky/ping","arguments":{}}}}),
                json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"backmux_call","arguments":{"target":"flaky/fail_secret","arguments":{}}}}),
            ].iter().map(|v| format!("{v}\n")).collect::<String>();
            let mut out = Vec::new();
            server
                .run_streams(Cursor::new(input.as_bytes()), &mut out)
                .unwrap();
            let resps: Vec<Value> = String::from_utf8(out)
                .unwrap()
                .lines()
                .map(|l| serde_json::from_str(l).unwrap())
                .collect();
            assert_eq!(resps.len(), 3);
            assert!(resps[0].get("error").is_some());
            assert_eq!(resps[1]["result"]["[secret:api-tok]"], "ok");
            let err_msg = resps[2]["error"]["message"].as_str().unwrap();
            assert!(
                err_msg.contains("[secret:api-tok]") && !err_msg.contains("tok_crash_secret_777")
            );
        });

        let _ = fs::remove_dir_all(&dir);
    }
}
