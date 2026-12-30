//! Backmux MCP stdio server (`backmux mcp --session <backmux_id>`).
//!
//! Binds caller identity to the explicit `--session <backmux_id>` argument
//! rather than inherited shell environment variables, serves either the
//! five-tool discovery interface or scoped `--expose` passthrough, and masks all
//! secret values in outputs.

pub mod discovery;
pub mod inject;
mod local;
pub mod msg_tool;
pub(crate) mod peer;
mod readers;
mod stdio;
pub mod task_context;
#[cfg(feature = "ai")]
mod todo_attachments;
#[cfg(feature = "ai")]
pub(crate) mod todo_schema;
#[cfg(feature = "ai")]
pub(crate) mod todo_server;
#[cfg(feature = "ai")]
pub(crate) mod todo_tools;
mod tool_calls;
#[cfg(feature = "ai")]
pub(crate) mod tunnel;
#[cfg(feature = "ai")]
pub(crate) mod tunnel_runtime;
#[cfg(feature = "ai")]
mod tunnel_service;
pub use crate::api::upstreams::registry;
pub mod upstream;
mod view;

use std::io::{self, BufRead, BufReader, Write};
use std::path::PathBuf;
use std::sync::Arc;

use serde_json::{json, Value};

use crate::api::{self, native, CallerScope, PendingRead};
use crate::mcp::discovery::{
    exposed_tools, handle_describe, handle_exposed_call, render_catalog, text_result, tools_for,
};
use crate::mcp::registry::{McpError, McpRegistry, ServerMode};
use crate::mcp::upstream::UpstreamPool;
use crate::util::jsonrpc::{JsonRpcId, JsonRpcRequest, JsonRpcResponse};
use crate::{read_bounded_line_recovering, BoundedLine, MAX_LINE_BYTES};
use local::invalid;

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
    pub store_dir: PathBuf,
    /// Host-supplied caller context.
    pub caller: CallerScope,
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
            control: true,
            backmux_bin: "backmux".to_string(),
            caller: CallerScope::default(),
        }
    }
}

/// Stateful MCP JSON-RPC 2.0 server.
pub struct McpServer {
    host: api::Host,
    expose: Vec<String>,
    pool: UpstreamPool,
    structured: bool,
    mcp_marker: Option<(PathBuf, u32)>,
}

impl Drop for McpServer {
    fn drop(&mut self) {
        if let Some((path, pid)) = self.mcp_marker.take() {
            let expected = pid.to_string();
            if std::fs::read_to_string(&path).is_ok_and(|s| s.trim() == expected) {
                let _ = std::fs::remove_file(path);
            }
        }
    }
}

impl McpServer {
    pub fn open(config: McpServerConfig) -> Result<Self, McpError> {
        Self::open_with_stores(config, false)
    }

    #[cfg(test)]
    pub(crate) fn config_allows_for_test(&self, verb: &str) -> bool {
        self.host.config.check(&[verb.to_string()]).is_ok()
    }

    pub(crate) fn open_with_stores(
        config: McpServerConfig,
        system_processes: bool,
    ) -> Result<Self, McpError> {
        let registry = Arc::new(McpRegistry::load(&config.registry_path)?);
        // Keep the full snapshot for management. Only routed entries can be
        // discovered or invoked, including by callers that already know a name.
        let mut active = (*registry).clone();
        active.servers.retain(|name, entry| {
            name == &entry.name
                && if config.expose.is_empty() {
                    entry.mode == ServerMode::Brokered
                } else {
                    entry.mode != ServerMode::Disabled && config.expose.contains(name)
                }
        });
        let mcp_marker = if config.expose.is_empty() {
            local::write_mcp_marker(&config.store_dir, &config.session_id)
        } else {
            None
        };
        let host = api::Host::open(api::Config {
            upstream_registry: Some(api::upstreams::RegistrySnapshot::new(
                config.registry_path,
                registry.clone(),
            )),
            session_id: config.session_id,
            store_dir: config.store_dir,
            system_processes,
            vault_path: config.vault_path,
            backmux_bin: config.backmux_bin,
            verbs: config.verbs,
            control: config.control,
            caller: config.caller,
        })?;
        Ok(Self {
            host,
            expose: config.expose,
            pool: UpstreamPool::new(active),
            structured: false,
            mcp_marker,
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
        // An inherited name or --session alone cannot establish the caller's broker.
        let writer = Arc::new(std::sync::Mutex::new(writer));
        std::thread::scope(|scope| {
            let mut readers: Option<readers::Readers> = None;
            let result = (|| {
                loop {
                    let line = match read_bounded_line_recovering(&mut reader, MAX_LINE_BYTES)
                        .map_err(|e| McpError::Io(e.to_string()))?
                    {
                        BoundedLine::Eof => break,
                        BoundedLine::Oversized => {
                            let resp = JsonRpcResponse::err(
                                JsonRpcId::Null,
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
                                JsonRpcId::Null,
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
                                JsonRpcId::Null,
                                -32700,
                                format!("parse error: {e}"),
                            );
                            write_response(&mut *writer.lock().unwrap(), &resp)?;
                            continue;
                        }
                    };

                    if val.get("id").is_none() {
                        if let Some(group) = &readers {
                            group.notification(&val);
                        }
                        continue;
                    }

                    let req: JsonRpcRequest = match serde_json::from_value(val) {
                        Ok(r) => r,
                        Err(e) => {
                            let resp = JsonRpcResponse::err(
                                JsonRpcId::Null,
                                -32600,
                                format!("invalid request: {e}"),
                            );
                            write_response(&mut *writer.lock().unwrap(), &resp)?;
                            continue;
                        }
                    };

                    if let Some(op) = self.waiting_reader(&req) {
                        let group = match &readers {
                            Some(group) => group,
                            None => readers.insert(readers::Readers::start(scope, writer.clone())?),
                        };
                        if let Err(e) = group.submit(req.id.clone(), op, self.structured) {
                            let code = if matches!(e, McpError::InvalidArg(_)) {
                                -32602
                            } else {
                                -32000
                            };
                            let resp = JsonRpcResponse::err(
                                req.id,
                                code,
                                self.host.masker.mask_str(&e.to_string()),
                            );
                            write_response(&mut *writer.lock().unwrap(), &resp)?;
                        }
                        continue;
                    }
                    let resp = self.handle_request(req);
                    write_response(&mut *writer.lock().unwrap(), &resp)?;
                }
                Ok(())
            })();
            let flushed = readers.map_or(Ok(()), readers::Readers::finish);
            self.host.close();
            result.and(flushed)
        })
    }

    // A waiting reader must leave the connection available for cancellation.
    fn waiting_reader(&self, req: &JsonRpcRequest) -> Option<PendingRead> {
        let p = req.params.as_ref()?;
        let call = &p["arguments"];
        let args = &call["arguments"];
        let target_is_backmux = call["target"] == "backmux"
            || (call.get("target").is_none() && call.get("action").is_some());
        if !self.expose.is_empty()
            || req.method != "tools/call"
            || p["name"] != "backmux_call"
            || !target_is_backmux
            || !matches!(
                call["action"].as_str()?,
                "operation.read" | "recording.search.read"
            )
            || call
                .as_object()?
                .keys()
                .any(|k| !matches!(k.as_str(), "target" | "action" | "arguments" | "background"))
            || call.get("background").is_some_and(|v| !v.is_boolean())
            || args["wait_ms"].as_u64()? == 0
        {
            return None;
        }
        self.host
            .prepare_read(call["action"].as_str()?, args.clone())
            .ok()
    }

    fn direct_instructions(&mut self) -> Result<String, McpError> {
        self.host.refresh_output()?;
        let mut messages = Vec::new();
        for name in &self.expose {
            if let Some(text) =
                self.pool
                    .instructions(name, self.host.vault.as_ref(), &self.host.masker)?
            {
                messages.push(format!("{name} (tool prefix {name}__):\n{text}"));
            }
        }
        self.host.check_output()?;
        Ok(messages.join("\n\n"))
    }

    /// Handle one JSON-RPC 2.0 value for HTTP transport (`None` for notifications).
    pub fn handle_json_rpc_value(&mut self, val: Value) -> Option<Value> {
        val.get("id")?;
        let req: JsonRpcRequest = match serde_json::from_value(val) {
            Ok(r) => r,
            Err(e) => {
                return serde_json::to_value(JsonRpcResponse::err(
                    JsonRpcId::Null,
                    -32600,
                    format!("invalid request: {e}"),
                ))
                .ok()
            }
        };
        serde_json::to_value(self.handle_request(req)).ok()
    }

    fn handle_request(&mut self, req: JsonRpcRequest) -> JsonRpcResponse {
        let id = req.id.clone();
        match req.method.as_str() {
            "initialize" => {
                self.structured = req
                    .params
                    .as_ref()
                    .is_some_and(|p| p["protocolVersion"] == "2025-06-18");
                let instructions = if self.expose.is_empty() {
                    crate::mcp::discovery::initialize_instructions()
                } else {
                    match self.direct_instructions() {
                        Ok(text) => text,
                        Err(e) => {
                            return JsonRpcResponse::err(
                                id,
                                -32000,
                                self.host.masker.mask_str(&e.to_string()),
                            )
                        }
                    }
                };
                JsonRpcResponse::ok(
                    id,
                    json!({
                        "protocolVersion": if self.structured {"2025-06-18"} else {MCP_PROTOCOL_VERSION},
                        "capabilities": { "tools": {} },
                        "serverInfo": { "name": "backmux-mcp", "version": env!("CARGO_PKG_VERSION") },
                        "instructions": instructions
                    }),
                )
            }
            "ping" => JsonRpcResponse::ok(id, json!({})),
            "tools/list" => {
                let tools_res = if self.expose.is_empty() {
                    let mut tools = tools_for(&self.host.config);
                    if self.host.config.caller.operator {
                        tools.push(view::definition());
                    }
                    Ok(tools)
                } else {
                    self.host
                        .refresh_output()
                        .map_err(McpError::from)
                        .and_then(|()| {
                            let tools = exposed_tools(
                                &self.expose,
                                &mut self.pool,
                                self.host.vault.as_ref(),
                                &self.host.masker,
                            );
                            self.host.check_output()?;
                            tools
                        })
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
                        self.host.masker.mask_str(&e.to_string()),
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
                        self.host.masker.mask_str(&e.to_string()),
                    ),
                }
            }
            other => JsonRpcResponse::err(id, -32601, format!("method not found: {other}")),
        }
    }
}

fn write_response<W: Write>(writer: &mut W, resp: &JsonRpcResponse) -> Result<(), McpError> {
    let mut writer = std::io::BufWriter::new(writer);
    serde_json::to_writer(&mut writer, resp).map_err(|e| {
        if e.is_io() {
            McpError::Io(e.to_string())
        } else {
            McpError::Json(e.to_string())
        }
    })?;
    writer
        .write_all(b"\n")
        .and_then(|_| writer.flush())
        .map_err(|e| McpError::Io(e.to_string()))
}

#[cfg(test)]
mod tests;
#[cfg(all(test, feature = "ai"))]
mod todo_mcp_edge_tests;
#[cfg(all(test, feature = "ai"))]
mod todo_mcp_tests;
#[cfg(all(test, feature = "ai"))]
mod tunnel_tests;

pub use crate::api::valid_workspace_request;
