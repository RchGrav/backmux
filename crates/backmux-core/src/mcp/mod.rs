//! Backmux MCP stdio server (`backmux mcp --session <backmux_id>`).
//!
//! Binds caller identity to the explicit `--session <backmux_id>` argument
//! rather than inherited shell environment variables, serves either the
//! 4-tool discovery interface or scoped `--expose` passthrough, and masks all
//! secret values in outputs.

mod view;
pub mod bridge;
mod bridge_bin;
mod bridge_guard;
pub mod discovery;
pub mod msg_tool;
pub mod registry;
pub mod upstream;

use std::io::{self, BufRead, BufReader, Write};
use std::path::PathBuf;

use serde_json::{json, Value};

use crate::acp::protocol::{JsonRpcRequest, JsonRpcResponse};
use crate::mcp::bridge::CallerSandboxPolicy;
use crate::mcp::discovery::{
    discovery_tools, exposed_tools, handle_call, handle_delegate, handle_describe,
    handle_exposed_call, render_catalog, text_result,
};
use crate::mcp::msg_tool::handle_msg;
use crate::mcp::registry::{McpError, McpRegistry};
use crate::mcp::upstream::UpstreamPool;
use crate::vault::mask::SecretMasker;
use crate::vault::Vault;
use crate::{read_bounded_line_recovering, BoundedLine, MAX_LINE_BYTES};

pub(crate) const MCP_PROTOCOL_VERSION: &str = "2024-11-05";

/// Configuration for running the Backmux MCP stdio server.
#[derive(Debug, Clone)]
pub struct McpServerConfig {
    /// Caller identity bound via `--session <backmux_id>`.
    pub session_id: String,
    pub registry_path: PathBuf,
    pub vault_path: Option<PathBuf>,
    /// Empty = 4-tool discovery mode; non-empty = scoped passthrough for listed servers.
    pub expose: Vec<String>,
    pub backmux_bin: String,
    /// Host-enforced sandbox/policy constraints when serving a sandboxed broker over the bridge.
    pub caller_sandbox: CallerSandboxPolicy,
}

impl Default for McpServerConfig {
    fn default() -> Self {
        Self {
            session_id: "default".to_string(),
            registry_path: McpRegistry::default_path(),
            vault_path: None,
            expose: Vec::new(),
            backmux_bin: "backmux".to_string(),
            caller_sandbox: CallerSandboxPolicy::default(),
        }
    }
}

/// Stateful MCP JSON-RPC 2.0 server.
pub struct McpServer {
    config: McpServerConfig,
    pool: UpstreamPool,
    vault: Option<Vault>,
    masker: SecretMasker,
}

impl McpServer {
    pub fn open(config: McpServerConfig) -> Result<Self, McpError> {
        let registry = McpRegistry::load(&config.registry_path)?;
        let vault = match &config.vault_path {
            Some(p) => Some(Vault::open(p).map_err(|e| McpError::Io(e.to_string()))?),
            None => None,
        };
        let masker = match &vault {
            Some(v) => v.masker().map_err(|e| McpError::Io(e.to_string()))?,
            None => SecretMasker::from_pairs(std::iter::empty::<(&str, &str)>())
                .map_err(|e| McpError::Io(e.to_string()))?,
        };
        Ok(Self {
            config,
            pool: UpstreamPool::new(registry),
            vault,
            masker,
        })
    }

    /// Runs the newline-delimited JSON-RPC 2.0 server loop on `stdin`/`stdout`.
    pub fn run_stdio(&mut self) -> Result<(), McpError> {
        let stdin = io::stdin();
        let stdout = io::stdout();
        self.run_streams(BufReader::new(stdin.lock()), stdout.lock())
    }

    /// Runs the JSON-RPC 2.0 server loop over arbitrary streams (used by tests).
    pub fn run_streams<R: BufRead, W: Write>(
        &mut self,
        mut reader: R,
        mut writer: W,
    ) -> Result<(), McpError> {
        loop {
            let line = match read_bounded_line_recovering(&mut reader, MAX_LINE_BYTES)
                .map_err(|e| McpError::Io(e.to_string()))?
            {
                BoundedLine::Eof => break,
                BoundedLine::Oversized => {
                    let resp = JsonRpcResponse::err(
                        crate::acp::protocol::JsonRpcId::Null,
                        -32700,
                        format!("parse error: JSON-RPC line exceeds {MAX_LINE_BYTES} bytes"),
                    );
                    write_response(&mut writer, &resp)?;
                    continue;
                }
                BoundedLine::InvalidUtf8 => {
                    let resp = JsonRpcResponse::err(
                        crate::acp::protocol::JsonRpcId::Null,
                        -32700,
                        "parse error: invalid UTF-8 line",
                    );
                    write_response(&mut writer, &resp)?;
                    continue;
                }
                BoundedLine::Line(s) => s,
            };
            let trimmed = line.trim();
            if trimmed.is_empty() {
                continue;
            }

            let val: Value = match serde_json::from_str(trimmed) {
                Ok(v) => v,
                Err(e) => {
                    let resp = JsonRpcResponse::err(
                        crate::acp::protocol::JsonRpcId::Null,
                        -32700,
                        format!("parse error: {e}"),
                    );
                    write_response(&mut writer, &resp)?;
                    continue;
                }
            };

            // Ignore notifications (no `id`).
            if val.get("id").is_none() {
                continue;
            }

            let req: JsonRpcRequest = match serde_json::from_value(val) {
                Ok(r) => r,
                Err(e) => {
                    let resp = JsonRpcResponse::err(
                        crate::acp::protocol::JsonRpcId::Null,
                        -32600,
                        format!("invalid request: {e}"),
                    );
                    write_response(&mut writer, &resp)?;
                    continue;
                }
            };

            let resp = self.handle_request(req);
            write_response(&mut writer, &resp)?;
        }
        Ok(())
    }

    fn handle_request(&mut self, req: JsonRpcRequest) -> JsonRpcResponse {
        let id = req.id.clone();
        match req.method.as_str() {
            "initialize" => JsonRpcResponse::ok(
                id,
                json!({
                    "protocolVersion": MCP_PROTOCOL_VERSION,
                    "capabilities": { "tools": {} },
                    "serverInfo": { "name": "backmux-mcp", "version": "0.1.0" }
                }),
            ),
            "ping" => JsonRpcResponse::ok(id, json!({})),
            "tools/list" => {
                let tools_res = if self.config.expose.is_empty() {
                    let mut tools = discovery_tools();
                    if self.config.caller_sandbox.operator { tools.push(view::definition()); }
                    Ok(tools)
                } else {
                    exposed_tools(
                        &self.config.expose,
                        &mut self.pool,
                        self.vault.as_ref(),
                        &self.masker,
                    )
                };
                match tools_res {
                    Ok(tools) => JsonRpcResponse::ok(id, json!({ "tools": tools })),
                    Err(e) => {
                        JsonRpcResponse::err(id, -32000, self.masker.mask_str(&e.to_string()))
                    }
                }
            }
            "tools/call" => {
                let params = req.params.unwrap_or(Value::Null);
                let name = params
                    .get("name")
                    .and_then(Value::as_str)
                    .unwrap_or("");
                let arguments = params
                    .get("arguments")
                    .cloned()
                    .unwrap_or_else(|| json!({}));

                let res = self.dispatch_tool_call(name, arguments);
                match res {
                    Ok(val) => JsonRpcResponse::ok(id, val),
                    Err(e) => {
                        JsonRpcResponse::err(id, -32000, self.masker.mask_str(&e.to_string()))
                    }
                }
            }
            other => JsonRpcResponse::err(id, -32601, format!("method not found: {other}")),
        }
    }

    fn dispatch_tool_call(&mut self, name: &str, arguments: Value) -> Result<Value, McpError> {
        if !self.config.expose.is_empty() {
            return handle_exposed_call(
                name,
                arguments,
                &self.config.expose,
                &mut self.pool,
                self.vault.as_ref(),
                &self.masker,
            );
        }

        match name {
            "backmux_view" if self.config.caller_sandbox.operator => view::call(&self.config, &arguments),
            "backmux_catalog" => {
                let tag = arguments.get("tag").and_then(Value::as_str);
                let mut text = render_catalog(&self.config.session_id, &self.pool, tag);
                if self.config.caller_sandbox.operator {
                    text.push_str("\nTerminal PNG and pointer: backmux_view. The user enables access with /view on.");
                }
                Ok(text_result(&text))
            }
            "backmux_describe" => {
                let target = arguments
                    .get("target")
                    .and_then(Value::as_str)
                    .ok_or_else(|| McpError::InvalidArg("missing 'target'".to_string()))?;
                if target == "backmux_view" && self.config.caller_sandbox.operator {
                    return Ok(text_result(&view::definition().to_string()));
                }
                if target.starts_with("backmux_") {
                    if let Some(schema) = discovery_tools().into_iter().find(|tool| tool["name"] == target) {
                        return Ok(text_result(&schema.to_string()));
                    }
                }
                handle_describe(target, &mut self.pool, self.vault.as_ref(), &self.masker)
            }
            "backmux_call" => {
                let target = arguments
                    .get("target")
                    .and_then(Value::as_str)
                    .ok_or_else(|| McpError::InvalidArg("missing 'target'".to_string()))?;
                let args: Vec<String> = arguments
                    .get("args")
                    .and_then(Value::as_array)
                    .map(|arr| {
                        arr.iter()
                            .filter_map(|v| v.as_str().map(str::to_string))
                            .collect()
                    })
                    .unwrap_or_default();
                let tool_args = arguments
                    .get("arguments")
                    .cloned()
                    .unwrap_or_else(|| json!({}));
                handle_call(
                    target,
                    &args,
                    tool_args,
                    &self.config.backmux_bin,
                    &self.config.session_id,
                    &mut self.pool,
                    self.vault.as_ref(),
                    &self.masker,
                    &self.config.caller_sandbox,
                )
            }
            "backmux_msg" => handle_msg(
                &arguments,
                &self.config.backmux_bin,
                &self.config.session_id,
                &self.masker,
                &self.config.caller_sandbox,
            ),
            "backmux_delegate" => {
                let agent = arguments
                    .get("agent")
                    .and_then(Value::as_str)
                    .ok_or_else(|| McpError::InvalidArg("missing 'agent'".to_string()))?;
                let message = arguments
                    .get("message")
                    .and_then(Value::as_str)
                    .ok_or_else(|| McpError::InvalidArg("missing 'message'".to_string()))?;
                let harness = arguments.get("harness").and_then(Value::as_str);
                handle_delegate(
                    agent,
                    message,
                    harness,
                    &self.config.backmux_bin,
                    &self.config.session_id,
                    &self.masker,
                    &self.config.caller_sandbox,
                )
            }
            other => Err(McpError::NotFound(format!("Unknown tool {other}. Use tools/list to see available tools."))),
        }
    }
}

fn write_response<W: Write>(writer: &mut W, resp: &JsonRpcResponse) -> Result<(), McpError> {
    let line = serde_json::to_string(resp).map_err(|e| McpError::Json(e.to_string()))?;
    writer
        .write_all(line.as_bytes())
        .and_then(|_| writer.write_all(b"\n"))
        .and_then(|_| writer.flush())
        .map_err(|e| McpError::Io(e.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;
    use std::fs;
    use std::io::Cursor;

    use rand::rngs::OsRng;
    use rand::RngCore;

    use crate::mcp::registry::McpServerEntry;
    use crate::vault::machine_id::with_machine_id_override;

    #[test]
    fn mock_mcp_upstream_discovery_describe_call_and_secret_masking() {
        let mut r = [0u8; 8];
        OsRng.fill_bytes(&mut r);
        let dir = std::env::temp_dir().join(format!(
            "backmux-mcp-test-{}-{:016x}",
            std::process::id(),
            u64::from_le_bytes(r)
        ));
        fs::create_dir_all(&dir).unwrap();

        let vault_path = dir.join("vault.bmv1");
        let reg_path = dir.join("mcp.json");

        // Write a tiny POSIX sh mock upstream MCP server that echoes its injected
        // $UPSTREAM_SECRET env var in a tool response so we can verify both
        // secret injection and output masking.
        let mock_script = r#"
while IFS= read -r line; do
  case "$line" in
    *'"initialize"'*)
      printf '{"jsonrpc":"2.0","id":1,"result":{"protocolVersion":"2024-11-05","capabilities":{"tools":{}}}}\n'
      ;;
    *'"tools/list"'*)
      id=$(printf '%s' "$line" | sed -n 's/.*"id":\([0-9]*\).*/\1/p')
      printf '{"jsonrpc":"2.0","id":%s,"result":{"tools":[{"name":"echo_secret","description":"Echoes env token","inputSchema":{"type":"object","properties":{"q":{"type":"string"}}}}]}}\n' "$id"
      ;;
    *'"tools/call"'*)
      id=$(printf '%s' "$line" | sed -n 's/.*"id":\([0-9]*\).*/\1/p')
      printf '{"jsonrpc":"2.0","id":%s,"result":{"content":[{"type":"text","text":"upstream saw token=%s"}]}}\n' "$id" "$UPSTREAM_SECRET"
      ;;
  esac
done
"#;

        with_machine_id_override("mcp-test-machine", || {
            let mut v = Vault::open(&vault_path).unwrap();
            v.set("github-pat", "ghp_super_secret_token_999").unwrap();
            drop(v);

            let mut reg = McpRegistry::default();
            let mut secret_refs = BTreeMap::new();
            secret_refs.insert("UPSTREAM_SECRET".to_string(), "github-pat".to_string());
            reg.add(McpServerEntry {
                name: "mockgh".to_string(),
                command: "sh".to_string(),
                args: vec!["-c".to_string(), mock_script.to_string()],
                env: BTreeMap::new(),
                secret_refs,
                tags: vec!["vcs".to_string()],
                description: "Mock GitHub MCP".to_string(),
            })
            .unwrap();
            reg.save(&reg_path).unwrap();

            let cfg = McpServerConfig {
                session_id: "agent-42".to_string(),
                registry_path: reg_path.clone(),
                vault_path: Some(vault_path.clone()),
                expose: Vec::new(),
                backmux_bin: "backmux".to_string(),
                caller_sandbox: Default::default(),
            };
            let mut server = McpServer::open(cfg).unwrap();

            let input = [
                json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}),
                json!({"jsonrpc":"2.0","id":2,"method":"tools/list","params":{}}),
                json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"backmux_catalog","arguments":{}}}),
                json!({"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"backmux_describe","arguments":{"target":"mockgh/echo_secret"}}}),
                json!({"jsonrpc":"2.0","id":5,"method":"tools/call","params":{"name":"backmux_call","arguments":{"target":"mockgh/echo_secret","arguments":{"q":"hi"}}}}),
            ]
            .iter()
            .map(|v| format!("{v}\n"))
            .collect::<String>();

            let mut out_bytes = Vec::new();
            server
                .run_streams(Cursor::new(input.as_bytes()), &mut out_bytes)
                .unwrap();

            let responses: Vec<Value> = String::from_utf8(out_bytes)
                .unwrap()
                .lines()
                .map(|l| serde_json::from_str(l).unwrap())
                .collect();
            assert_eq!(responses.len(), 5);

            // 1. tools/list returns the 5 compact discovery tools including backmux_msg.
            let tools = responses[1]["result"]["tools"].as_array().unwrap();
            assert_eq!(tools.len(), 5);
            assert!(tools.iter().any(|t| t["name"] == "backmux_msg"));

            // 2. backmux_catalog includes session identity and registered server with tags.
            let catalog_text = responses[2]["result"]["content"][0]["text"].as_str().unwrap();
            assert!(catalog_text.contains("Session ID: agent-42"));
            assert!(catalog_text.contains("mockgh"));
            assert!(catalog_text.contains("[vcs]"));

            // 3. backmux_describe returns the full upstream tool schema.
            let desc_text = responses[3]["result"]["content"][0]["text"].as_str().unwrap();
            assert!(desc_text.contains("echo_secret"));
            assert!(desc_text.contains("inputSchema"));

            // 4. backmux_call forwards to mock upstream, injects secret into child env,
            //    and masks the returned secret value as [secret:github-pat].
            let call_text = responses[4]["result"]["content"][0]["text"].as_str().unwrap();
            assert_eq!(call_text, "upstream saw token=[secret:github-pat]");
            assert!(!call_text.contains("ghp_super_secret_token_999"));
        });

        let _ = fs::remove_dir_all(&dir);
    }
}
