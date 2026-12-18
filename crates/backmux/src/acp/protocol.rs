//! JSON-RPC 2.0 and Agent Client Protocol (ACP) message types.

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

pub const JSONRPC_VERSION: &str = "2.0";
pub const ACP_PROTOCOL_VERSION: u32 = ACP_MAX_PROTOCOL_VERSION;
pub const ACP_LEGACY_VERSION: u32 = 1;
pub const ACP_MAX_PROTOCOL_VERSION: u32 = 2;

/// Backmux ACP broker error codes.
pub const ERR_READ_ONLY_OBSERVER: i64 = -31001;
pub const ERR_SESSION_ALREADY_ACTIVE: i64 = -31002;
pub const ERR_MSG_QUEUE_FULL: i64 = -32002;
pub const ERR_MSG_RATE_LIMIT: i64 = -32003;
pub const ERR_UNSUPPORTED_PROTOCOL_VERSION: i64 = -32022;

/// Older Backmux brokers reported one number instead of a list.
pub(crate) fn retry_v1(error: &Value) -> bool {
    let supported = &error["data"]["supported"];
    error["code"] == ERR_UNSUPPORTED_PROTOCOL_VERSION
        && (supported.is_null()
            || supported == 1
            || supported.as_array().is_some_and(|versions| versions.iter().any(|v| v == 1)))
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(untagged)]
pub enum JsonRpcId {
    Null,
    Number(i64),
    String(String),
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct JsonRpcRequest {
    pub jsonrpc: String,
    pub id: JsonRpcId,
    pub method: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub params: Option<Value>,
}

impl JsonRpcRequest {
    pub fn new(id: JsonRpcId, method: impl Into<String>, params: Option<Value>) -> Self {
        Self {
            jsonrpc: JSONRPC_VERSION.to_string(),
            id,
            method: method.into(),
            params,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct JsonRpcNotification {
    pub jsonrpc: String,
    pub method: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub params: Option<Value>,
}

impl JsonRpcNotification {
    pub fn new(method: impl Into<String>, params: Option<Value>) -> Self {
        Self {
            jsonrpc: JSONRPC_VERSION.to_string(),
            method: method.into(),
            params,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct JsonRpcError {
    pub code: i64,
    pub message: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub data: Option<Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct JsonRpcResponse {
    pub jsonrpc: String,
    pub id: JsonRpcId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub result: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<JsonRpcError>,
}

impl JsonRpcResponse {
    pub fn ok(id: JsonRpcId, result: Value) -> Self {
        Self {
            jsonrpc: JSONRPC_VERSION.to_string(),
            id,
            result: Some(result),
            error: None,
        }
    }

    pub fn err(id: JsonRpcId, code: i64, message: impl Into<String>) -> Self {
        Self {
            jsonrpc: JSONRPC_VERSION.to_string(),
            id,
            result: None,
            error: Some(JsonRpcError {
                code,
                message: message.into(),
                data: None,
            }),
        }
    }

    pub fn err_with_data(
        id: JsonRpcId,
        code: i64,
        message: impl Into<String>,
        data: Value,
    ) -> Self {
        Self {
            jsonrpc: JSONRPC_VERSION.to_string(),
            id,
            result: None,
            error: Some(JsonRpcError {
                code,
                message: message.into(),
                data: Some(data),
            }),
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ClientCapabilities {
    #[serde(default)]
    pub fs: FsCapabilities,
    #[serde(default)]
    pub terminal: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FsCapabilities {
    #[serde(default)]
    pub read_text_file: bool,
    #[serde(default)]
    pub write_text_file: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ClientInfo {
    pub name: String,
    pub version: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InitializeParams {
    pub protocol_version: u32,
    pub client_capabilities: ClientCapabilities,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub client_info: Option<ClientInfo>,
}

impl InitializeParams {
    /// Use `wire` to encode the fields for the requested protocol version.
    pub fn new(protocol_version: u32, client_name: &str, client_version: &str) -> Self {
        Self {
            protocol_version,
            client_capabilities: ClientCapabilities::default(),
            client_info: Some(ClientInfo {
                name: client_name.to_string(),
                version: client_version.to_string(),
            }),
        }
    }

    /// Serialize the negotiated dialect without granting file or terminal access.
    pub fn wire(self) -> Value {
        if self.protocol_version == 2 {
            json!({"protocolVersion": 2, "info": self.client_info, "capabilities": {}})
        } else {
            let mut params = json!(self);
            params["clientCapabilities"]["session"]["configOptions"]["boolean"] = json!({});
            params
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InitializeResult {
    #[serde(default)]
    pub protocol_version: u32,
    #[serde(default, alias = "capabilities")]
    pub agent_capabilities: Value,
    #[serde(default)]
    pub auth_methods: Vec<Value>,
    #[serde(rename = "_meta", default)]
    pub meta: Option<Value>,
}

pub(crate) fn steering_extension(meta: &Value, caps: &Value) -> bool {
    [meta, &caps["_meta"]].iter().any(|m| {
        ["steering_supported","steeringSupported","steering","_session/steering"]
            .iter().any(|&key|m[key]==true)
    })
}

impl InitializeResult {
    fn meta_bool(&self, snake: &str, camel: &str) -> bool {
        self.meta
            .as_ref()
            .and_then(|m| m.get(snake).or_else(|| m.get(camel)))
            .and_then(Value::as_bool)
            .unwrap_or(false)
    }

    pub fn steering_supported(&self) -> bool {
        steering_extension(self.meta.as_ref().unwrap_or(&Value::Null), &self.agent_capabilities)
    }

    pub fn auth_status_supported(&self) -> bool {
        let status = &self.agent_capabilities["auth"]["status"];
        status.is_object() || status == true || self.meta_bool("auth_status_supported", "authStatusSupported")
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AuthenticateParams {
    pub method_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EnvVar {
    pub name: String,
    pub value: String,
}

fn default_stdio_type() -> String {
    "stdio".to_string()
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct McpServerConfig {
    #[serde(rename = "type", default = "default_stdio_type")]
    pub transport_type: String,
    pub name: String,
    pub command: String,
    #[serde(default)]
    pub args: Vec<String>,
    #[serde(default)]
    pub env: Vec<EnvVar>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionNewParams {
    pub cwd: String,
    #[serde(default)]
    pub mcp_servers: Vec<McpServerConfig>,
    #[serde(default, rename = "_meta", skip_serializing_if = "Option::is_none")]
    pub meta: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub system_prompt: Option<Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionNewResult {
    pub session_id: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionPromptParams {
    pub session_id: String,
    pub prompt: Vec<Value>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionPromptResult {
    #[serde(default)]
    pub stop_reason: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionResumeParams {
    pub session_id: String,
    pub cwd: String,
    #[serde(default)]
    pub mcp_servers: Vec<McpServerConfig>,
    #[serde(default, rename = "_meta", skip_serializing_if = "Option::is_none")]
    pub meta: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub system_prompt: Option<Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionCloseParams {
    pub session_id: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionSteeringParams {
    pub session_id: String,
    pub prompt: Vec<Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionCancelParams {
    pub session_id: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UsageInfo {
    #[serde(default)]
    pub used: Option<u64>,
    #[serde(default)]
    pub size: Option<u64>,
    #[serde(default)]
    pub cost: Option<Value>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum ParsedSessionUpdate {
    CompactionUpdate { status: Option<String>, raw: Value },
    CompactionSummaryChunk { text: String },
    Usage(UsageInfo),
    Other(Value),
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionUpdateParams {
    pub session_id: String,
    pub update: Value,
}

impl SessionUpdateParams {
    pub fn parse_update(&self) -> ParsedSessionUpdate {
        let kind = self
            .update
            .get("sessionUpdate")
            .or_else(|| self.update.get("type"))
            .and_then(Value::as_str)
            .unwrap_or("");
        match kind {
            "compaction_update" => ParsedSessionUpdate::CompactionUpdate {
                status: self
                    .update
                    .get("status")
                    .and_then(Value::as_str)
                    .map(str::to_string),
                raw: self.update.clone(),
            },
            "compaction_summary_chunk" => {
                let text = self
                    .update
                    .get("text")
                    .or_else(|| self.update.get("content").and_then(|c| c.get("text")))
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
                ParsedSessionUpdate::CompactionSummaryChunk { text }
            }
            "usage" | "usage_update" => {
                let info = serde_json::from_value::<UsageInfo>(self.update.clone())
                    .unwrap_or(UsageInfo {
                        used: None,
                        size: None,
                        cost: None,
                    });
                ParsedSessionUpdate::Usage(info)
            }
            _ => ParsedSessionUpdate::Other(self.update.clone()),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PermissionOption {
    pub option_id: String,
    pub name: String,
    pub kind: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RequestPermissionParams {
    pub session_id: String,
    #[serde(default)]
    pub tool_call: Value,
    #[serde(default)]
    pub options: Vec<PermissionOption>,
}

/// Codex merges MCP entries with the user's configuration by name. The
/// adapter skips even disabled entries, so give each broker its own name.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) enum McpNamespace {
    #[default]
    Standard,
    Codex,
    Claude,
}

impl McpNamespace {
    pub fn from_init(result: &Value) -> Self {
        let name = result["info"]["name"].as_str().or_else(|| result["agentInfo"]["name"].as_str());
        match name {
            Some("@agentclientprotocol/codex-acp" | "codex-acp") => Self::Codex,
            Some("@agentclientprotocol/claude-agent-acp") => Self::Claude,
            _ => Self::Standard,
        }
    }

    pub fn meta(self, attached: bool) -> Option<Value> {
        (attached && matches!(self, Self::Claude)).then(|| {
            json!({"claudeCode":{"options":{"strictMcpConfig":true}}})
        })
    }

    pub fn servers(self, bin: &str, id: &str, role: Option<&str>, local: bool) -> Vec<McpServerConfig> {
        use crate::mcp::registry::{McpRegistry, ServerMode};
        let base = self.server(bin, id, role);
        let mut servers = vec![base.clone()];
        // A remote Backmux resolves registrations on that machine. Never
        // send local server names, commands or vault bindings over SSH.
        if local {
            let Ok(registry) = McpRegistry::load(McpRegistry::default_path()) else {
                return servers;
            };
            for (name, entry) in registry.servers {
                if entry.mode != ServerMode::Direct || name != entry.name || !McpRegistry::direct_name(&name) {
                    continue;
                }
                // Expose one upstream per connection so an unhealthy server
                // cannot prevent startup of the broker or other direct tools.
                let mut direct = base.clone();
                direct.name = format!("bm_{name}");
                if matches!(self, Self::Codex) && base.name.ends_with(id) {
                    direct.name.push_str(&format!("_{id}"));
                }
                direct.args.extend(["--expose".into(), name]);
                servers.push(direct);
            }
        }
        servers
    }

    fn server(self, bin: &str, id: &str, role: Option<&str>) -> McpServerConfig {
        let mut server = backmux_mcp_server_config_with_role(bin, id, role);
        if matches!(self, Self::Codex) {
            server.name = if id.len() == 12 && id.bytes().all(|b| b.is_ascii_hexdigit()) {
                format!("backmux_session_{id}")
            } else {
                "backmux_session".into()
            };
        }
        server
    }
}

/// Builds the ACP `mcpServers` entry that binds an agent session to Backmux's
/// MCP server with explicit `--session <backmux_id>` identity.
pub fn backmux_mcp_server_config(backmux_bin: &str, backmux_session_id: &str) -> McpServerConfig {
    backmux_mcp_server_config_with_role(backmux_bin, backmux_session_id, None)
}

/// Builds the ACP `mcpServers` entry with an optional `BACKMUX_ROLE` env var.
pub fn backmux_mcp_server_config_with_role(
    backmux_bin: &str,
    backmux_session_id: &str,
    role: Option<&str>,
) -> McpServerConfig {
    let mut env = Vec::new();
    if let Some(r) = role.filter(|s| !s.is_empty()) {
        env.push(EnvVar {
            name: "BACKMUX_ROLE".to_string(),
            value: r.to_string(),
        });
    }
    McpServerConfig {
        transport_type: default_stdio_type(),
        name: "backmux".to_string(),
        command: backmux_bin.to_string(),
        args: vec![
            "mcp".to_string(),
            "--session".to_string(),
            backmux_session_id.to_string(),
            "--control".to_string(),
        ],
        env,
    }
}

/// Ensures `params["mcpServers"]` contains the Backmux MCP server entry.
pub fn inject_backmux_mcp_server(params: &mut Value, cfg: &McpServerConfig) {
    let Some(obj) = params.as_object_mut() else {
        return;
    };
    let entry = obj
        .entry("mcpServers".to_string())
        .or_insert_with(|| json!([]));
    let Some(arr) = entry.as_array_mut() else {
        return;
    };
    let already_present = arr
        .iter()
        .any(|item| item.get("name").and_then(Value::as_str) == Some(cfg.name.as_str()));
    if !already_present {
        if let Ok(val) = serde_json::to_value(cfg) {
            arr.push(val);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn initialize_params_use_v1_schema_fields() {
        let params = InitializeParams::new(ACP_LEGACY_VERSION, "backmux-broker", "0.1.0");
        let val = params.wire();
        assert_eq!(val["protocolVersion"], ACP_LEGACY_VERSION);
        assert_eq!(val["clientCapabilities"]["session"]["configOptions"]["boolean"], json!({}));
        assert!(val.get("info").is_none());
        assert!(val.get("capabilities").is_none());
        assert_eq!(val["clientInfo"]["name"], "backmux-broker");
        assert_eq!(val["clientInfo"]["version"], "0.1.0");
        assert_eq!(val["clientCapabilities"]["fs"]["readTextFile"], false);
        assert_eq!(val["clientCapabilities"]["fs"]["writeTextFile"], false);
        assert_eq!(val["clientCapabilities"]["terminal"], false);
    }
}
