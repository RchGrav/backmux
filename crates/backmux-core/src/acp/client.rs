//! ACP JSON-RPC 2.0 client over newline-delimited stdio (local child process
//! or remote SSH command).

use std::fmt;
use std::io::{BufRead, Write};

use serde_json::{json, Value};

use crate::acp::protocol::{
    backmux_mcp_server_config, AuthenticateParams, ClientCapabilities, ClientInfo,
    InitializeParams, InitializeResult, JsonRpcId, JsonRpcNotification, JsonRpcRequest,
    JsonRpcResponse, McpServerConfig, RequestPermissionParams, SessionCancelParams,
    SessionCloseParams, SessionNewParams, SessionNewResult, SessionPromptParams,
    SessionPromptResult, SessionResumeParams, SessionSteeringParams, SessionUpdateParams,
    ACP_PROTOCOL_VERSION,
};
use crate::vault::Vault;
use crate::{read_bounded_line, MAX_LINE_BYTES};

#[derive(Debug)]
pub enum AcpError {
    Io(String),
    Json(String),
    Rpc { code: i64, message: String },
    Protocol(String),
    Closed,
}

impl fmt::Display for AcpError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            AcpError::Io(msg) => write!(f, "ACP I/O error: {msg}"),
            AcpError::Json(msg) => write!(f, "ACP JSON error: {msg}"),
            AcpError::Rpc { code, message } => write!(f, "ACP RPC error ({code}): {message}"),
            AcpError::Protocol(msg) => write!(f, "ACP protocol error: {msg}"),
            AcpError::Closed => write!(f, "ACP transport closed"),
        }
    }
}

impl std::error::Error for AcpError {}

/// Policy controlling how `session/request_permission` requests from the agent
/// are answered.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PermissionPolicy {
    /// Delegate to a caller-provided callback (cancels if none provided).
    Ask,
    /// Automatically approve using the first allow option (or first option).
    Auto,
    /// Deny all permission requests (`cancelled`).
    Deny,
}

/// Newline-delimited JSON-RPC 2.0 ACP client.
pub struct AcpClient<R: BufRead, W: Write> {
    reader: R,
    writer: W,
    next_id: i64,
    backmux_bin: String,
    permission_policy: PermissionPolicy,
    steering_supported: bool,
    auth_status_supported: bool,
}

impl<R: BufRead, W: Write> AcpClient<R, W> {
    pub fn new(reader: R, writer: W) -> Self {
        Self {
            reader,
            writer,
            next_id: 1,
            backmux_bin: "backmux".to_string(),
            permission_policy: PermissionPolicy::Ask,
            steering_supported: false,
            auth_status_supported: false,
        }
    }

    pub fn steering_supported(&self) -> bool {
        self.steering_supported
    }

    pub fn auth_status_supported(&self) -> bool {
        self.auth_status_supported
    }

    pub fn with_backmux_bin(mut self, bin: impl Into<String>) -> Self {
        self.backmux_bin = bin.into();
        self
    }

    pub fn set_permission_policy(&mut self, policy: PermissionPolicy) {
        self.permission_policy = policy;
    }

    fn alloc_id(&mut self) -> JsonRpcId {
        let id = self.next_id;
        self.next_id += 1;
        JsonRpcId::Number(id)
    }

    fn write_json<T: serde::Serialize>(&mut self, msg: &T) -> Result<(), AcpError> {
        let line = serde_json::to_string(msg).map_err(|e| AcpError::Json(e.to_string()))?;
        self.writer
            .write_all(line.as_bytes())
            .and_then(|_| self.writer.write_all(b"\n"))
            .and_then(|_| self.writer.flush())
            .map_err(|e| AcpError::Io(e.to_string()))
    }

    fn read_value(&mut self) -> Result<Value, AcpError> {
        loop {
            let Some(line) = read_bounded_line(&mut self.reader, MAX_LINE_BYTES)
                .map_err(|e| AcpError::Io(e.to_string()))?
            else {
                return Err(AcpError::Closed);
            };
            let trimmed = line.trim();
            if trimmed.is_empty() {
                continue;
            }
            return serde_json::from_str(trimmed).map_err(|e| AcpError::Json(e.to_string()));
        }
    }

    /// Sends a request and waits for its matching response, handling any
    /// interleaved notifications or `session/request_permission` requests.
    fn call_with_handlers<F, P>(
        &mut self,
        method: &str,
        params: Option<Value>,
        mut on_update: F,
        mut on_permission: P,
    ) -> Result<Value, AcpError>
    where
        F: FnMut(&SessionUpdateParams),
        P: FnMut(&RequestPermissionParams) -> Option<String>,
    {
        let id = self.alloc_id();
        let req = JsonRpcRequest::new(id.clone(), method, params);
        self.write_json(&req)?;

        loop {
            let val = self.read_value()?;

            // Server-to-client request (has both `method` and `id`).
            if val.get("method").is_some() && val.get("id").is_some() {
                let incoming: JsonRpcRequest =
                    serde_json::from_value(val).map_err(|e| AcpError::Json(e.to_string()))?;
                if incoming.method == "session/request_permission" {
                    let perm_params: RequestPermissionParams = serde_json::from_value(
                        incoming.params.unwrap_or(Value::Null),
                    )
                    .map_err(|e| AcpError::Json(e.to_string()))?;
                    let outcome = self.resolve_permission(&perm_params, &mut on_permission);
                    let resp = JsonRpcResponse::ok(incoming.id, json!({ "outcome": outcome }));
                    self.write_json(&resp)?;
                } else {
                    let resp = JsonRpcResponse::err(
                        incoming.id,
                        -32601,
                        format!("unsupported client method: {}", incoming.method),
                    );
                    self.write_json(&resp)?;
                }
                continue;
            }

            // Notification (has `method`, no `id`).
            if val.get("method").is_some() {
                let notif: JsonRpcNotification =
                    serde_json::from_value(val).map_err(|e| AcpError::Json(e.to_string()))?;
                if notif.method == "session/update" {
                    if let Ok(update) =
                        serde_json::from_value::<SessionUpdateParams>(notif.params.unwrap_or(Value::Null))
                    {
                        on_update(&update);
                    }
                }
                continue;
            }

            // Response to our request.
            let resp: JsonRpcResponse =
                serde_json::from_value(val).map_err(|e| AcpError::Json(e.to_string()))?;
            if resp.id != id {
                continue;
            }
            if let Some(err) = resp.error {
                return Err(AcpError::Rpc {
                    code: err.code,
                    message: err.message,
                });
            }
            return Ok(resp.result.unwrap_or(Value::Null));
        }
    }

    fn resolve_permission<P>(
        &self,
        params: &RequestPermissionParams,
        on_permission: &mut P,
    ) -> Value
    where
        P: FnMut(&RequestPermissionParams) -> Option<String>,
    {
        match self.permission_policy {
            PermissionPolicy::Deny => json!({ "outcome": "cancelled" }),
            PermissionPolicy::Auto => {
                let chosen = params
                    .options
                    .iter()
                    .find(|o| o.kind.starts_with("allow"))
                    .or_else(|| params.options.first());
                match chosen {
                    Some(opt) => json!({ "outcome": "selected", "optionId": opt.option_id }),
                    None => json!({ "outcome": "cancelled" }),
                }
            }
            PermissionPolicy::Ask => match on_permission(params) {
                Some(option_id) => json!({ "outcome": "selected", "optionId": option_id }),
                None => json!({ "outcome": "cancelled" }),
            },
        }
    }

    /// Performs the ACP `initialize` handshake.
    pub fn initialize(
        &mut self,
        client_name: &str,
        client_version: &str,
    ) -> Result<InitializeResult, AcpError> {
        let params = InitializeParams {
            protocol_version: ACP_PROTOCOL_VERSION,
            client_capabilities: ClientCapabilities::default(),
            client_info: Some(ClientInfo {
                name: client_name.to_string(),
                version: client_version.to_string(),
            }),
        };
        let raw = self.call_with_handlers(
            "initialize",
            Some(serde_json::to_value(params).map_err(|e| AcpError::Json(e.to_string()))?),
            |_| {},
            |_| None,
        )?;
        let res: InitializeResult =
            serde_json::from_value(raw).map_err(|e| AcpError::Json(e.to_string()))?;
        self.steering_supported = res.steering_supported();
        self.auth_status_supported = res.auth_status_supported();
        Ok(res)
    }

    /// Sends ACP `authenticate`. If `vault` and `secret_name` are provided and
    /// the secret exists in the vault, returns immediately without forcing
    /// interactive sign-in; otherwise sends the `authenticate` RPC.
    pub fn authenticate(
        &mut self,
        method_id: &str,
        vault: Option<&Vault>,
        secret_name: Option<&str>,
    ) -> Result<Value, AcpError> {
        if let (Some(v), Some(name)) = (vault, secret_name) {
            if v.get(name).is_some() {
                return Ok(json!({ "authenticatedFromVault": true }));
            }
        }
        let params = AuthenticateParams {
            method_id: method_id.to_string(),
        };
        self.call_with_handlers(
            "authenticate",
            Some(serde_json::to_value(params).map_err(|e| AcpError::Json(e.to_string()))?),
            |_| {},
            |_| None,
        )
    }

    /// Creates a new ACP session and automatically injects
    /// `backmux mcp --session <backmux_session_id>` into `mcpServers`.
    pub fn session_new(
        &mut self,
        cwd: &str,
        backmux_session_id: &str,
        mut extra_mcp_servers: Vec<McpServerConfig>,
    ) -> Result<SessionNewResult, AcpError> {
        let bm_cfg = backmux_mcp_server_config(&self.backmux_bin, backmux_session_id);
        if !extra_mcp_servers.iter().any(|s| s.name == bm_cfg.name) {
            extra_mcp_servers.push(bm_cfg);
        }
        let params = SessionNewParams {
            cwd: cwd.to_string(),
            mcp_servers: extra_mcp_servers,
        };
        let raw = self.call_with_handlers(
            "session/new",
            Some(serde_json::to_value(params).map_err(|e| AcpError::Json(e.to_string()))?),
            |_| {},
            |_| None,
        )?;
        serde_json::from_value(raw).map_err(|e| AcpError::Json(e.to_string()))
    }

    /// Sends a text prompt and streams `session/update` notifications until
    /// the agent responds with `SessionPromptResult`.
    pub fn session_prompt<F>(
        &mut self,
        session_id: &str,
        text: &str,
        on_update: F,
    ) -> Result<SessionPromptResult, AcpError>
    where
        F: FnMut(&SessionUpdateParams),
    {
        self.session_prompt_with_permission(session_id, text, on_update, |_| None)
    }

    /// Sends a text prompt with custom handlers for both `session/update` and
    /// `session/request_permission` (used when `PermissionPolicy::Ask` is set).
    pub fn session_prompt_with_permission<F, P>(
        &mut self,
        session_id: &str,
        text: &str,
        on_update: F,
        on_permission: P,
    ) -> Result<SessionPromptResult, AcpError>
    where
        F: FnMut(&SessionUpdateParams),
        P: FnMut(&RequestPermissionParams) -> Option<String>,
    {
        let params = SessionPromptParams {
            session_id: session_id.to_string(),
            prompt: vec![json!({ "type": "text", "text": text })],
        };
        let raw = self.call_with_handlers(
            "session/prompt",
            Some(serde_json::to_value(params).map_err(|e| AcpError::Json(e.to_string()))?),
            on_update,
            on_permission,
        )?;
        serde_json::from_value(raw).map_err(|e| AcpError::Json(e.to_string()))
    }

    /// Sends a `session/cancel` notification for an active session.
    pub fn session_cancel(&mut self, session_id: &str) -> Result<(), AcpError> {
        let params = SessionCancelParams {
            session_id: session_id.to_string(),
        };
        let notif = JsonRpcNotification::new(
            "session/cancel",
            Some(serde_json::to_value(params).map_err(|e| AcpError::Json(e.to_string()))?),
        );
        self.write_json(&notif)
    }

    /// Resumes an existing ACP v2 session without replaying history.
    pub fn session_resume(
        &mut self,
        session_id: &str,
        cwd: &str,
        backmux_session_id: &str,
        mut extra_mcp_servers: Vec<McpServerConfig>,
    ) -> Result<Value, AcpError> {
        let bm_cfg = backmux_mcp_server_config(&self.backmux_bin, backmux_session_id);
        if !extra_mcp_servers.iter().any(|s| s.name == bm_cfg.name) {
            extra_mcp_servers.push(bm_cfg);
        }
        let params = SessionResumeParams {
            session_id: session_id.to_string(),
            cwd: cwd.to_string(),
            mcp_servers: extra_mcp_servers,
        };
        self.call_with_handlers(
            "session/resume",
            Some(serde_json::to_value(params).map_err(|e| AcpError::Json(e.to_string()))?),
            |_| {},
            |_| None,
        )
    }

    /// Cleanly closes an active ACP session (`session/close`).
    pub fn session_close(&mut self, session_id: &str) -> Result<Value, AcpError> {
        let params = SessionCloseParams {
            session_id: session_id.to_string(),
        };
        self.call_with_handlers(
            "session/close",
            Some(serde_json::to_value(params).map_err(|e| AcpError::Json(e.to_string()))?),
            |_| {},
            |_| None,
        )
    }

    /// Sends a mid-turn steering prompt (`_session/steering`) when advertised
    /// in `initialize` `_meta`.
    pub fn session_steering(&mut self, session_id: &str, text: &str) -> Result<Value, AcpError> {
        if !self.steering_supported {
            return Err(AcpError::Protocol(
                "agent did not advertise steering_supported in initialize _meta".to_string(),
            ));
        }
        let params = SessionSteeringParams {
            session_id: session_id.to_string(),
            prompt: vec![json!({ "type": "text", "text": text })],
        };
        self.call_with_handlers(
            "_session/steering",
            Some(serde_json::to_value(params).map_err(|e| AcpError::Json(e.to_string()))?),
            |_| {},
            |_| None,
        )
    }
}

pub use crate::acp::transport::AcpChildClient;
