//! Backmux MCP stdio server (`backmux mcp --session <backmux_id>`).
//!
//! Binds caller identity to the explicit `--session <backmux_id>` argument
//! rather than inherited shell environment variables, serves either the
//! five-tool discovery interface or scoped `--expose` passthrough, and masks all
//! secret values in outputs.

mod actions;
mod admin;
mod agents;
pub mod bridge;
mod bridge_bin;
mod bridge_guard;
mod catalog;
pub mod discovery;
pub mod msg_tool;
mod history;
mod native;
mod operations;
mod peer;
mod records;
pub mod registry;
mod reply;
mod screen;
pub mod upstream;
mod view;
mod workspace;

use std::io::{self, BufRead, BufReader, Write};
use std::path::PathBuf;
use std::sync::Arc;

use serde_json::{json, Value};

use crate::acp::protocol::{JsonRpcRequest, JsonRpcResponse};
use crate::mcp::bridge::CallerSandboxPolicy;
use crate::mcp::discovery::{
    delegate_to, discovery_tools, exposed_tools, handle_describe, handle_exposed_call,
    render_catalog, text_result,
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
    /// Empty = five-tool discovery mode; non-empty = scoped passthrough for listed servers.
    pub expose: Vec<String>,
    pub backmux_bin: String,
    pub verbs: Vec<String>,
    pub control: bool,
    pub sandbox_admin: bool,
    pub store_dir: PathBuf,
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
            verbs: Vec::new(),
            store_dir: Default::default(),
            control: false,
            sandbox_admin: false,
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
    masker: Arc<SecretMasker>,
    operations: operations::Operations,
    agents: agents::Sessions,
    structured: bool,
}

impl McpServer {
    pub fn open(config: McpServerConfig) -> Result<Self, McpError> {
        if config.sandbox_admin && !config.system_selected() {
            return Err(catalog::invalid(
                "Sandbox administration requires the built-in system policy.",
            ));
        }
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
            masker: Arc::new(masker),
            operations: Default::default(),
            agents: Default::default(),
            structured: false,
        })
    }

    /// Runs the newline-delimited JSON-RPC 2.0 server loop on `stdin`/`stdout`.
    pub fn run_stdio(&mut self) -> Result<(), McpError> {
        let stdin = io::stdin();
        let stdout = io::stdout();
        self.run_streams(BufReader::new(stdin.lock()), stdout)
    }

    /// Runs the JSON-RPC 2.0 server loop over arbitrary streams (used by tests).
    pub fn run_streams<R: BufRead, W: Write + Send>(
        &mut self,
        mut reader: R,
        writer: W,
    ) -> Result<(), McpError> {
        let writer = Arc::new(std::sync::Mutex::new(writer));
        std::thread::scope(|scope| {
            let result = (|| {
                loop {
                    let line = match read_bounded_line_recovering(&mut reader, MAX_LINE_BYTES)
                        .map_err(|e| McpError::Io(e.to_string()))?
                    {
                        BoundedLine::Eof => break,
                        BoundedLine::Oversized => {
                            let resp = JsonRpcResponse::err(
                                crate::acp::protocol::JsonRpcId::Null,
                                -32700,
                                format!(
                                    "parse error: JSON-RPC line exceeds {MAX_LINE_BYTES} bytes"
                                ),
                            );
                            write_response(&mut *writer.lock().unwrap(), &resp)?;
                            continue;
                        }
                        BoundedLine::InvalidUtf8 => {
                            let resp = JsonRpcResponse::err(
                                crate::acp::protocol::JsonRpcId::Null,
                                -32700,
                                "parse error: invalid UTF-8 line",
                            );
                            write_response(&mut *writer.lock().unwrap(), &resp)?;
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
                            write_response(&mut *writer.lock().unwrap(), &resp)?;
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
                            write_response(&mut *writer.lock().unwrap(), &resp)?;
                            continue;
                        }
                    };

                    if let Some((op, args)) = self.waiting_reader(&req) {
                        if Arc::strong_count(&writer) > 16 {
                            write_response(
                                &mut *writer.lock().unwrap(),
                                &JsonRpcResponse::err(req.id, -32000, "Too many waiting readers."),
                            )?;
                            continue;
                        }
                        let output = writer.clone();
                        let structured = self.structured;
                        scope.spawn(move || {
                            let resp = match op.read(&args, false) {
                                Ok(reply) => JsonRpcResponse::ok(req.id, reply.result(structured)),
                                Err(e) => JsonRpcResponse::err(req.id, -32602, e.to_string()),
                            };
                            let _ = write_response(&mut *output.lock().unwrap(), &resp);
                        });
                        continue;
                    }
                    let resp = self.handle_request(req);
                    write_response(&mut *writer.lock().unwrap(), &resp)?;
                }
                Ok(())
            })();
            self.operations.close();
            result
        })
    }

    // A waiting reader must leave the connection available for cancellation.
    fn waiting_reader(&self, req: &JsonRpcRequest) -> Option<(operations::Reader, Value)> {
        let p = req.params.as_ref()?;
        let call = &p["arguments"];
        let args = &call["arguments"];
        if !self.config.expose.is_empty()
            || req.method != "tools/call"
            || p["name"] != "backmux_call"
            || call["target"] != "backmux"
            || call["action"] != "operation.read"
            || call
                .as_object()?
                .keys()
                .any(|k| !matches!(k.as_str(), "target" | "action" | "arguments"))
            || args["wait_ms"].as_u64()? == 0
            || !catalog::valid(
                &self.config.action("operation.read").ok()?["inputSchema"],
                args,
            )
        {
            return None;
        }
        Some((self.operations.reader(args).ok()?, args.clone()))
    }

    fn handle_request(&mut self, req: JsonRpcRequest) -> JsonRpcResponse {
        let id = req.id.clone();
        match req.method.as_str() {
            "initialize" => {
                self.structured = req
                    .params
                    .as_ref()
                    .is_some_and(|p| p["protocolVersion"] == "2025-06-18");
                JsonRpcResponse::ok(
                    id,
                    json!({
                        "protocolVersion": if self.structured {"2025-06-18"} else {MCP_PROTOCOL_VERSION},
                        "capabilities": { "tools": {} },
                        "serverInfo": { "name": "backmux-mcp", "version": env!("CARGO_PKG_VERSION") },
                        "instructions": if self.config.expose.is_empty() {
                            format!("{}\n\nUse backmux_catalog for groups and backmux_describe for an action example. Call known actions directly with backmux_call. A process can keep running after its pane detaches.", crate::acp::system_prompt::BACKMUX_SYSTEM_PREFIX.as_str())
                        } else {"Use tools/list to discover the selected upstream tools.".to_owned()}
                    }),
                )
            }
            "ping" => JsonRpcResponse::ok(id, json!({})),
            "tools/list" => {
                let tools_res = if self.config.expose.is_empty() {
                    let mut tools = discovery_tools();
                    if self.config.caller_sandbox.operator {
                        tools.push(view::definition());
                    }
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
                    Err(e) => JsonRpcResponse::err(
                        id,
                        if matches!(e, McpError::InvalidArg(_)) {
                            -32602
                        } else {
                            -32000
                        },
                        self.masker.mask_str(&e.to_string()),
                    ),
                }
            }
            "tools/call" => {
                let params = req.params.unwrap_or(Value::Null);
                let name = params.get("name").and_then(Value::as_str).unwrap_or("");
                let arguments = params
                    .get("arguments")
                    .cloned()
                    .unwrap_or_else(|| json!({}));

                let res = self.dispatch_tool_call(name, arguments);
                match res {
                    Ok(val) => JsonRpcResponse::ok(id, val),
                    Err(e) => JsonRpcResponse::err(
                        id,
                        if matches!(e, McpError::InvalidArg(_)) {
                            -32602
                        } else {
                            -32000
                        },
                        self.masker.mask_str(&e.to_string()),
                    ),
                }
            }
            other => JsonRpcResponse::err(id, -32601, format!("method not found: {other}")),
        }
    }

    fn dispatch_tool_call(&mut self, name: &str, mut arguments: Value) -> Result<Value, McpError> {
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

        if !arguments.is_object() {
            return Err(catalog::invalid("Tool arguments must be an object."));
        }
        match name {
            "backmux_view" if self.config.caller_sandbox.operator => {
                view::call(&self.config, &arguments)
            }
            "backmux_catalog" => {
                if let Some(machine) = arguments.get("machine").filter(|v| *v != "local") {
                    let machine = machine
                        .as_str()
                        .ok_or_else(|| catalog::invalid("Expected a machine name."))?
                        .to_owned();
                    arguments.as_object_mut().unwrap().remove("machine");
                    return native::Runner::new(&self.config, Some(&self.masker))
                        .peer_request(&machine, "backmux_catalog", arguments)
                        .map_err(|r| {
                            catalog::invalid(
                                r.body["error"]["message"]
                                    .as_str()
                                    .unwrap_or("Remote catalog unavailable."),
                            )
                        });
                }
                if let Some(group) = arguments.get("group") {
                    return self.config.group(
                        group
                            .as_str()
                            .ok_or_else(|| catalog::invalid("Expected a group name."))?,
                    );
                }
                let tag = arguments.get("tag").and_then(Value::as_str);
                let mut text = render_catalog(&self.config.session_id, &self.pool, tag);
                text.push_str(&format!("\n{}", self.config.index()));
                if self.config.caller_sandbox.operator {
                    text.push_str("\nTerminal PNG and pointer: backmux_view. The user enables access with /view on.");
                }
                Ok(text_result(&self.masker.mask_str(&text)))
            }
            "backmux_describe" => {
                let target = arguments
                    .get("target")
                    .and_then(Value::as_str)
                    .ok_or_else(|| McpError::InvalidArg("missing 'target'".to_string()))?;
                if let Some(action) = arguments.get("action") {
                    if target != "backmux" {
                        return Err(catalog::invalid("Use action with target backmux."));
                    }
                    return self.config.describe_action(
                        action
                            .as_str()
                            .ok_or_else(|| catalog::invalid("Expected an action name."))?,
                    );
                }
                if target == "backmux_view" && self.config.caller_sandbox.operator {
                    return Ok(text_result(&view::definition().to_string()));
                }
                if target.starts_with("backmux_") {
                    if let Some(schema) = discovery_tools()
                        .into_iter()
                        .find(|tool| tool["name"] == target)
                    {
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
                if arguments.get("action").is_some_and(|v| !v.is_string())
                    || arguments.get("background").is_some_and(|v| !v.is_boolean())
                    || arguments.get("arguments").is_some_and(|v| !v.is_object())
                {
                    return Err(catalog::invalid(
                        "Invalid action, arguments or background value.",
                    ));
                }
                if arguments.as_object().unwrap().keys().any(|k| {
                    !matches!(
                        k.as_str(),
                        "target" | "action" | "args" | "arguments" | "background"
                    )
                }) {
                    return Err(catalog::invalid("Unknown backmux_call field."));
                }
                if target == "backmux" {
                    return self.local_call(&arguments);
                }
                if ["action", "args", "background"]
                    .iter()
                    .any(|k| arguments.get(k).is_some())
                {
                    return Err(catalog::invalid("Use arguments for upstream tools."));
                }
                let (server, tool) = target
                    .split_once('/')
                    .ok_or_else(|| catalog::invalid("Use backmux or server/tool."))?;
                self.pool.call_tool(
                    server,
                    tool,
                    arguments
                        .get("arguments")
                        .cloned()
                        .unwrap_or_else(|| json!({})),
                    self.vault.as_ref(),
                    &self.masker,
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
                let mut options = Vec::new();
                for key in ["host", "cwd"] {
                    if let Some(value) = arguments.get(key) {
                        if !self.config.control
                            || self.config.caller_sandbox.sandboxed
                            || harness.is_none_or(|h| h.trim().is_empty())
                        {
                            return Err(catalog::invalid(
                                "Use host and cwd with --control and a harness.",
                            ));
                        }
                        let value = value
                            .as_str()
                            .filter(|v| !v.is_empty() && !v.starts_with('-'))
                            .ok_or_else(|| catalog::invalid("Invalid host or cwd."))?;
                        options.extend([format!("--{key}"), value.into()]);
                    }
                }
                delegate_to(
                    agent,
                    message,
                    harness,
                    &self.config.backmux_bin,
                    &self.config.session_id,
                    &self.masker,
                    &self.config.caller_sandbox,
                    &options,
                )
            }
            other => Err(McpError::NotFound(format!(
                "Unknown tool {other}. Use tools/list to see available tools."
            ))),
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
mod tests;

/// The receiving compositor validates requests independently of the client.
pub fn valid_workspace_request(name: &str, args: &Value) -> bool {
    catalog::registry().iter().any(|a| {
        a["name"] == name
            && (a["group"] == "workspace" && !name.ends_with(".open")
                || matches!(name, "layout.load" | "layout.save"))
            && catalog::valid(&a["inputSchema"], args)
    })
}
