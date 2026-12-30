//! Dedicated Backmux Todo MCP server (`backmux mcp --todo` & `/mcp/todo`) (#201).
//!
//! Serves the scoped Todo & Project MCP toolset over both `stdio` and Streamable
//! HTTP, completely isolated from the full terminal/process broker (`McpServer`).
use super::registry::McpError;
use super::todo_tools::tool_definitions;
use super::MCP_PROTOCOL_VERSION;
use crate::api::{self, CallerScope, Reply};
use crate::project::Project;
use crate::util::jsonrpc::{JsonRpcId, JsonRpcRequest, JsonRpcResponse};
use crate::{read_bounded_line_recovering, BoundedLine, MAX_LINE_BYTES};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::io::{self, BufRead, BufReader, Write};
use std::path::{Path, PathBuf};

const MAX_PROJECT_HOSTS: usize = 16;

/// Role and OAuth scope ceiling granted to a Todo MCP client session.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TodoMcpRole {
    /// Full Todo operator + human reviewer (`todo:read todo:write todo:decide`).
    Operator,
    /// Contributor / agent (`todo:read todo:write`, cannot approve proposals or merges).
    Worker,
    /// Strictly read-only (`todo:read`).
    Viewer,
}

impl TodoMcpRole {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Operator => "operator",
            Self::Worker => "worker",
            Self::Viewer => "viewer",
        }
    }

    pub fn parse(raw: &str) -> Result<Self, String> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "" | "operator" | "reviewer" => Ok(Self::Operator),
            "worker" | "contributor" | "agent" => Ok(Self::Worker),
            "viewer" | "readonly" | "read-only" => Ok(Self::Viewer),
            other => Err(format!(
                "Unknown Todo MCP role '{other}' (expected operator, worker, or viewer)."
            )),
        }
    }

    pub fn from_scopes(scopes: &str) -> Self {
        let mut has_write = false;
        let mut has_decide = false;
        for tok in scopes.split_whitespace() {
            match tok {
                "todo:decide" => {
                    has_write = true;
                    has_decide = true;
                }
                "todo:write" => has_write = true,
                _ => {}
            }
        }
        if has_decide {
            Self::Operator
        } else if has_write {
            Self::Worker
        } else {
            Self::Viewer
        }
    }

    pub fn default_scope_str(self) -> &'static str {
        match self {
            Self::Operator => "todo:read todo:write todo:decide",
            Self::Worker => "todo:read todo:write",
            Self::Viewer => "todo:read",
        }
    }

    pub fn can_write(self) -> bool {
        matches!(self, Self::Operator | Self::Worker)
    }

    pub fn can_decide(self) -> bool {
        matches!(self, Self::Operator)
    }
}

/// Configuration for opening a `TodoMcpServer` over stdio, HTTP, or outbound tunnel.
#[derive(Clone, Debug)]
pub struct TodoMcpConfig {
    pub session_id: String,
    pub store_dir: PathBuf,
    pub vault_path: Option<PathBuf>,
    pub project_root: PathBuf,
    pub backmux_bin: String,
    pub role: TodoMcpRole,
    pub client_name: String,
    /// When true (e.g. bound to an OAuth `client_name`), `initialize` keeps this display name.
    pub lock_client_name: bool,
}

impl TodoMcpConfig {
    pub fn new(store_dir: PathBuf, project_root: PathBuf, role: TodoMcpRole) -> Self {
        let vault_path = (!store_dir.as_os_str().is_empty()).then(|| store_dir.join("vault"));
        Self {
            session_id: "todo-mcp".into(),
            store_dir,
            vault_path,
            project_root,
            backmux_bin: crate::util::sys::resolve_backmux_bin(),
            role,
            client_name: "mcp-todo".into(),
            lock_client_name: false,
        }
    }
}

/// Dedicated JSON-RPC 2.0 MCP server exposing ONLY Backmux Todo & Project tools.
pub struct TodoMcpServer {
    cfg: TodoMcpConfig,
    default_root: PathBuf,
    hosts: HashMap<PathBuf, api::Host>,
    structured: bool,
    negotiated_version: String,
}

fn sanitize_client_label(raw: &str) -> Option<String> {
    let clean: String = raw
        .trim()
        .chars()
        .filter(|c| !c.is_control())
        .take(64)
        .collect();
    (!clean.is_empty()).then_some(clean)
}

impl TodoMcpServer {
    pub fn open(mut cfg: TodoMcpConfig) -> Result<Self, McpError> {
        // Never allow an inner supervised Todo worker process or forced-agent test harness
        // to escalate into human reviewer authority via stdio flags.
        let in_todo_worker = std::env::var("BACKMUX_TODO_ID")
            .ok()
            .is_some_and(|s| !s.trim().is_empty());
        let forced_agent =
            std::env::var("BACKMUX_TEST_HELP_READER").as_deref() == Ok("agent");
        if (in_todo_worker || forced_agent) && cfg.role == TodoMcpRole::Operator {
            cfg.role = TodoMcpRole::Worker;
        }
        let resolved_proj = Project::resolve(&cfg.project_root);
        if let Some(proj) = &resolved_proj {
            if !cfg.store_dir.as_os_str().is_empty() && cfg.store_dir.exists() {
                let _ = crate::api::projects::register_project_in_index(&cfg.store_dir, proj);
            }
        }
        let default_root = resolved_proj
            .map(|p| p.root)
            .or_else(|| cfg.project_root.canonicalize().ok())
            .unwrap_or_else(|| cfg.project_root.clone());

        let mut server = Self {
            cfg,
            default_root: default_root.clone(),
            hosts: HashMap::new(),
            structured: false,
            negotiated_version: MCP_PROTOCOL_VERSION.to_string(),
        };
        // Eagerly open the default project Host to validate store + vault access upfront.
        let _ = server.host_for(&default_root)?;
        Ok(server)
    }

    pub fn role(&self) -> TodoMcpRole {
        self.cfg.role
    }

    pub(super) fn actor_id(&self) -> String {
        let slug: String = self
            .cfg
            .client_name
            .chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.') {
                    c.to_ascii_lowercase()
                } else {
                    '_'
                }
            })
            .take(32)
            .collect();
        let slug = slug.trim_matches('_');
        let tag = if slug.is_empty() { "client" } else { slug };
        format!("mcp-todo:{tag}:{}", self.cfg.session_id)
    }

    pub(super) fn actor_summary(&self) -> Value {
        json!({
            "id": self.actor_id(),
            "name": self.mask_text(&self.cfg.client_name),
            "role": self.cfg.role.as_str(),
            "scopes": self.cfg.role.default_scope_str(),
        })
    }

    fn build_host_for(&self, project_root: &Path) -> Result<api::Host, McpError> {
        let api_cfg = api::Config {
            session_id: self.cfg.session_id.clone(),
            store_dir: self.cfg.store_dir.clone(),
            vault_path: self.cfg.vault_path.clone(),
            backmux_bin: self.cfg.backmux_bin.clone(),
            // Scoped strictly: zero shell/pane/process launch verbs!
            verbs: Vec::new(),
            control: false,
            caller: CallerScope {
                operator: self.cfg.role == TodoMcpRole::Operator,
                local_account: self.cfg.role.can_write(),
                reviewer_authorized: self.cfg.role.can_decide(),
                actor_override: Some((self.actor_id(), self.cfg.client_name.clone())),
                cwd: Some(project_root.to_path_buf()),
                ..Default::default()
            },
            ..Default::default()
        };
        api::Host::open(api_cfg).map_err(McpError::from)
    }

    pub(super) fn host_for(&mut self, project_root: &Path) -> Result<&mut api::Host, McpError> {
        let key = project_root.to_path_buf();
        if !self.hosts.contains_key(&key) {
            if self.hosts.len() >= MAX_PROJECT_HOSTS {
                if let Some(evict) = self.hosts.keys().next().cloned() {
                    if let Some(mut old) = self.hosts.remove(&evict) {
                        old.close();
                    }
                }
            }
            let h = self.build_host_for(&key)?;
            self.hosts.insert(key.clone(), h);
        }
        Ok(self.hosts.get_mut(&key).unwrap())
    }

    pub(super) fn resolve_project_root(
        &self,
        selector: Option<&str>,
    ) -> Result<PathBuf, McpError> {
        let Some(sel) = selector.map(str::trim).filter(|s| !s.is_empty()) else {
            return Ok(self.default_root.clone());
        };
        crate::api::projects::resolve_registered_project_strict(
            &self.cfg.store_dir,
            Some(&self.default_root),
            sel,
        )
        .map(|p| p.root)
        .map_err(McpError::InvalidArg)
    }

    pub(super) fn project_metadata(&mut self, target_root: &Path) -> Result<Value, McpError> {
        let reply = self.call_host(target_root, "project.current", json!({}))?;
        if reply.body["status"] == "ok" {
            Ok(reply.body["data"].clone())
        } else {
            let msg = reply.body["error"]["message"]
                .as_str()
                .unwrap_or("Cannot resolve project context.");
            Err(McpError::InvalidArg(msg.to_string()))
        }
    }

    pub(super) fn call_host(
        &mut self,
        target_root: &Path,
        action: &str,
        args: Value,
    ) -> Result<Reply, McpError> {
        let host = self.host_for(target_root)?;
        host.call(action, args, Some(false)).map_err(McpError::from)
    }

    pub(super) fn mask_text(&self, text: &str) -> String {
        self.hosts.values().fold(text.to_owned(), |value, host| host.masker.mask_str(&value))
    }

    pub(super) fn error_payload(&self, code: &str, message: &str) -> Value {
        json!({
            "status": "error",
            "error": {
                "code": code,
                "message": self.mask_text(message),
            }
        })
    }

    pub(super) fn format_mcp_tool_result(&self, body: Value) -> Value {
        let is_error = !matches!(
            body["status"].as_str(),
            Some("ok" | "accepted" | "queued")
        );
        let text = serde_json::to_string(&body).unwrap_or_else(|_| "{}".into());
        let mut out = json!({
            "content": [{ "type": "text", "text": text }],
            "isError": is_error,
        });
        if self.structured {
            out["structuredContent"] = body;
        }
        out
    }

    fn instructions(&mut self) -> String {
        let proj = self
            .project_metadata(&self.default_root.clone())
            .unwrap_or_else(|_| json!({}));
        let name = proj["display_name"]
            .as_str()
            .or_else(|| proj["name"].as_str())
            .unwrap_or("project");
        let pid = proj["project_id"].as_str().unwrap_or("unknown");
        format!(
            "Backmux Todo MCP service (project: {name} [{pid}], role: {}, scopes: {}). \
             This endpoint exposes ONLY project Todo, proposal review, attachment evidence, \
             follow-up linking, and supervisor usage tools — completely separate from the full \
             Backmux terminal/process broker. Use todo_find or todo_status to locate proposals \
             and tickets, todo_show and todo_read_attachment to inspect evidence, todo_decide \
             (with exact revision) to record proposal/review decisions, todo_answer to comment, \
             and todo_create (with related or blockedBy) to file linked follow-ups.",
            self.cfg.role.as_str(),
            self.cfg.role.default_scope_str()
        )
    }

    /// Run newline-delimited JSON-RPC 2.0 loop over `stdin`/`stdout`.
    pub fn run_stdio(&mut self) -> Result<(), McpError> {
        let stdin = io::stdin();
        let stdout = io::stdout();
        self.run_streams(BufReader::new(stdin.lock()), stdout)
    }

    /// Run newline-delimited JSON-RPC 2.0 loop over arbitrary streams.
    pub fn run_streams<R: BufRead, W: Write>(&mut self, reader: R, writer: W) -> Result<(), McpError> {
        self.run_streams_observed(reader, writer, |_, _, _| {})
    }

    /// Observe completed requests without changing stdio framing or dispatch.
    pub fn run_streams_observed<R: BufRead, W: Write, F>(
        &mut self, mut reader: R, mut writer: W, mut observer: F,
    ) -> Result<(), McpError>
    where F: FnMut(&Value, &Option<Value>, std::time::Duration) {

        loop {
            let line = match read_bounded_line_recovering(&mut reader, MAX_LINE_BYTES)
                .map_err(|e| McpError::Io(e.to_string()))?
            {
                BoundedLine::Eof => break,
                BoundedLine::Oversized => {
                    let resp = JsonRpcResponse::err(
                        JsonRpcId::Null,
                        -32700,
                        format!("parse error: JSON-RPC line exceeds {MAX_LINE_BYTES} bytes"),
                    );
                    write_json_line(&mut writer, &resp)?;
                    continue;
                }
                BoundedLine::InvalidUtf8 => {
                    let resp = JsonRpcResponse::err(
                        JsonRpcId::Null,
                        -32700,
                        "parse error: invalid UTF-8 line",
                    );
                    write_json_line(&mut writer, &resp)?;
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
                    let resp = JsonRpcResponse::err(JsonRpcId::Null, -32700, format!("parse error: {e}"));
                    write_json_line(&mut writer, &resp)?;
                    continue;
                }
            };
            let started = std::time::Instant::now();
            let reply = self.handle_json_rpc_value(val.clone());
            observer(&val, &reply, started.elapsed());
            if let Some(reply) = reply {
                let mut bw = io::BufWriter::new(&mut writer);
                serde_json::to_writer(&mut bw, &reply).map_err(|e| McpError::Json(e.to_string()))?;
                bw.write_all(b"\n")
                    .and_then(|()| bw.flush())
                    .map_err(|e| McpError::Io(e.to_string()))?;
            }
        }
        self.close_all();
        Ok(())
    }

    /// Handle one JSON-RPC 2.0 frame (`None` for notifications such as `notifications/initialized`).
    pub fn handle_json_rpc_value(&mut self, val: Value) -> Option<Value> {
        if !val.is_object() || val["jsonrpc"] != "2.0"
            || !val["method"].is_string()
            || val.get("params").is_some_and(|p| !p.is_object() && !p.is_array())
        {
            return serde_json::to_value(JsonRpcResponse::err(
                JsonRpcId::Null, -32600, "invalid JSON-RPC 2.0 request",
            )).ok();
        }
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
                let requested_ver = req
                    .params
                    .as_ref()
                    .and_then(|p| p["protocolVersion"].as_str())
                    .unwrap_or(MCP_PROTOCOL_VERSION);
                self.negotiated_version = match requested_ver {
                    "2024-11-05" | "2025-03-26" | "2025-06-18" => requested_ver.to_string(),
                    _ => "2025-06-18".to_string(),
                };
                self.structured = self.negotiated_version == "2025-06-18";
                if !self.cfg.lock_client_name {
                    if let Some(cname) = req
                        .params
                        .as_ref()
                        .and_then(|p| p["clientInfo"]["name"].as_str())
                        .and_then(sanitize_client_label)
                    {
                        if cname != self.cfg.client_name {
                            self.cfg.client_name = cname;
                            // Reset cached hosts so participant actor_override picks up the client name.
                            self.close_all();
                            let _ = self.host_for(&self.default_root.clone());
                        }
                    }
                }
                let instructions = self.instructions();
                JsonRpcResponse::ok(
                    id,
                    json!({
                        "protocolVersion": self.negotiated_version,
                        "capabilities": { "tools": { "listChanged": false } },
                        "serverInfo": {
                            "name": "backmux-todo-mcp",
                            "version": env!("CARGO_PKG_VERSION")
                        },
                        "instructions": instructions,
                    }),
                )
            }
            "ping" => JsonRpcResponse::ok(id, json!({})),
            "tools/list" => {
                let tools = tool_definitions(self.cfg.role);
                JsonRpcResponse::ok(id, json!({ "tools": tools }))
            }
            "tools/call" => {
                let params = req.params.unwrap_or(Value::Null);
                let name = params.get("name").and_then(Value::as_str).unwrap_or("");
                let arguments = params.get("arguments").cloned().unwrap_or_else(|| json!({}));
                match self.execute_todo_tool(name, &arguments) {
                    Ok(val) => JsonRpcResponse::ok(id, val),
                    Err(e) => {
                        let code = match &e {
                            McpError::InvalidArg(_) => -32602,
                            McpError::NotFound(_) => -32601,
                            _ => -32000,
                        };
                        JsonRpcResponse::err(id, code, self.mask_text(&e.to_string()))
                    }
                }
            }
            other => JsonRpcResponse::err(id, -32601, format!("method not found: {other}")),
        }
    }

    pub fn close_all(&mut self) {
        for (_, mut h) in self.hosts.drain() {
            h.close();
        }
    }
}

impl Drop for TodoMcpServer {
    fn drop(&mut self) {
        self.close_all();
    }
}

fn write_json_line<W: Write>(writer: &mut W, resp: &JsonRpcResponse) -> Result<(), McpError> {
    let mut bw = io::BufWriter::new(writer);
    serde_json::to_writer(&mut bw, resp).map_err(|e| McpError::Json(e.to_string()))?;
    bw.write_all(b"\n")
        .and_then(|()| bw.flush())
        .map_err(|e| McpError::Io(e.to_string()))
}
