//! ACP JSON-RPC 2.0 client over newline-delimited stdio (local child process
//! or remote SSH command).

use std::io::{BufRead, Write};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde_json::{json, Value};

use super::lifecycle::{PromptProgress, Support};
use crate::acp::protocol::{
    AuthenticateParams, InitializeParams, InitializeResult, JsonRpcId,
    JsonRpcNotification, JsonRpcRequest, JsonRpcResponse, McpServerConfig,
    RequestPermissionParams, SessionCancelParams, SessionCloseParams, SessionNewParams,
    SessionNewResult, SessionPromptParams, SessionPromptResult, SessionResumeParams,
    SessionSteeringParams, SessionUpdateParams, ACP_LEGACY_VERSION, ACP_PROTOCOL_VERSION,
    ERR_UNSUPPORTED_PROTOCOL_VERSION,
};
pub use crate::acp::error::AcpError;
use crate::vault::Vault;
use crate::{read_bounded_line, MAX_LINE_BYTES};

/// Policy controlling how `session/request_permission` requests from the agent
/// are answered.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PermissionPolicy {
    /// Delegate to a caller-provided callback (cancels if none provided).
    Ask,
    /// Automatically approve strictly using an `allow_once` option; never
    /// auto-selects `allow_always` or any `reject*` option.
    Auto,
    /// Deny all permission requests (`cancelled`).
    Deny,
}

/// Thread-safe handle allowing concurrent `session/cancel` notifications while
/// `session_prompt` is blocked reading updates.
pub struct CancelHandle<W: Write> {
    writer: Arc<Mutex<W>>,
}

impl<W: Write> Clone for CancelHandle<W> {
    fn clone(&self) -> Self {
        Self {
            writer: Arc::clone(&self.writer),
        }
    }
}

impl<W: Write> CancelHandle<W> {
    pub fn cancel(&self, session_id: &str) -> Result<(), AcpError> {
        let params = SessionCancelParams {
            session_id: session_id.to_string(),
        };
        let notif = JsonRpcNotification::new(
            "session/cancel",
            Some(serde_json::to_value(params).map_err(|e| AcpError::Json(e.to_string()))?),
        );
        let line = serde_json::to_string(&notif).map_err(|e| AcpError::Json(e.to_string()))?;
        let mut guard = self.writer.lock().unwrap_or_else(|e| e.into_inner());
        guard
            .write_all(line.as_bytes())
            .and_then(|_| guard.write_all(b"\n"))
            .and_then(|_| guard.flush())
            .map_err(|e| AcpError::Io(e.to_string()))
    }
}

/// Newline-delimited JSON-RPC 2.0 ACP client.
pub struct AcpClient<R: BufRead, W: Write> {
    reader: R,
    writer: Arc<Mutex<W>>,
    next_id: i64,
    backmux_bin: String,
    pub(super) remote: bool,
    permission_policy: PermissionPolicy,
    support: Support,
    steering_supported: bool,
    system_prompt_supported: bool,
    project_primers: std::collections::HashSet<String>,
    auth_status_supported: bool,
    auth_method_ids: Vec<String>,
    read_timeout: Option<Duration>,
    read_fd: Option<i32>,
}

impl<R: BufRead, W: Write> AcpClient<R, W> {
    pub fn new(reader: R, writer: W) -> Self {
        Self {
            reader,
            writer: Arc::new(Mutex::new(writer)),
            next_id: 1,
            backmux_bin: "backmux".to_string(),
            remote: false,
            permission_policy: PermissionPolicy::Ask,
            support: Support::default(),
            steering_supported: false,
            system_prompt_supported: false,
            project_primers: Default::default(),
            auth_status_supported: false,
            auth_method_ids: Vec::new(),
            read_timeout: None,
            read_fd: None,
        }
    }

    pub fn cancel_handle(&self) -> CancelHandle<W> {
        CancelHandle { writer: Arc::clone(&self.writer) }
    }
    pub fn set_read_timeout(&mut self, timeout: Option<Duration>) { self.read_timeout = timeout; }
    pub fn set_read_fd(&mut self, fd: i32) { self.read_fd = Some(fd); }
    pub fn steering_supported(&self) -> bool { self.steering_supported }
    pub fn auth_status_supported(&self) -> bool { self.auth_status_supported }
    pub fn with_backmux_bin(mut self, bin: impl Into<String>) -> Self {
        self.backmux_bin = bin.into();
        self
    }
    pub fn set_permission_policy(&mut self, policy: PermissionPolicy) { self.permission_policy = policy; }

    fn alloc_id(&mut self) -> JsonRpcId {
        let id = self.next_id;
        self.next_id += 1;
        JsonRpcId::Number(id)
    }

    fn write_json<T: serde::Serialize>(&mut self, msg: &T) -> Result<(), AcpError> {
        let line = serde_json::to_string(msg).map_err(|e| AcpError::Json(e.to_string()))?;
        let mut guard = self.writer.lock().unwrap_or_else(|e| e.into_inner());
        guard
            .write_all(line.as_bytes())
            .and_then(|_| guard.write_all(b"\n"))
            .and_then(|_| guard.flush())
            .map_err(|e| AcpError::Io(e.to_string()))
    }

    fn wait_read_fd(&self, deadline: Option<Instant>, method: &str) -> Result<(), AcpError> {
        #[cfg(unix)]
        if let (Some(fd), Some(dl)) = (self.read_fd, deadline) {
            loop {
                let now = Instant::now();
                if now >= dl {
                    return Err(AcpError::Io(format!("ACP request '{method}' timed out")));
                }
                let rem_ms = (dl - now).as_millis().min(i32::MAX as u128) as i32;
                let mut pfd = libc::pollfd { fd, events: libc::POLLIN, revents: 0 };
                let rc = unsafe { libc::poll(&mut pfd, 1, rem_ms) };
                if rc > 0 { return Ok(()); }
                if rc == 0 { return Err(AcpError::Io(format!("ACP request '{method}' timed out"))); }
                if std::io::Error::last_os_error().kind() != std::io::ErrorKind::Interrupted {
                    return Err(AcpError::Io("poll failed on ACP stdout".to_string()));
                }
            }
        }
        #[cfg(not(unix))]
        let _ = (deadline, method);
        Ok(())
    }

    fn read_value(&mut self, deadline: Option<Instant>, method: &str) -> Result<Value, AcpError> {
        loop {
            self.wait_read_fd(deadline, method)?;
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
        expected_session_id: Option<&str>,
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
        let deadline = self.read_timeout.map(|d| Instant::now() + d);
        let mut progress = PromptProgress::default();
        let wait_for_idle = self.support.version == 2 && method == "session/prompt" && expected_session_id.is_some();

        loop {
            if let Some(dl) = deadline {
                if Instant::now() >= dl {
                    return Err(AcpError::Io(format!("ACP request '{method}' timed out")));
                }
            }
            let val = self.read_value(deadline, method)?;

            // Server-to-client request (has both `method` and `id`).
            if val.get("method").is_some() && val.get("id").is_some() {
                let incoming: JsonRpcRequest =
                    serde_json::from_value(val).map_err(|e| AcpError::Json(e.to_string()))?;
                if incoming.method == "session/request_permission" {
                    let perm_params: RequestPermissionParams =
                        match serde_json::from_value(incoming.params.unwrap_or(Value::Null)) {
                            Ok(p) => p,
                            Err(e) => {
                                let resp = JsonRpcResponse::err(
                                    incoming.id,
                                    -32602,
                                    format!("invalid permission params: {e}"),
                                );
                                self.write_json(&resp)?;
                                continue;
                            }
                        };
                    if let Some(expected) = expected_session_id {
                        if perm_params.session_id != expected {
                            let resp = JsonRpcResponse::err(
                                incoming.id,
                                -32602,
                                format!(
                                    "permission sessionId '{}' does not match active session '{expected}'",
                                    perm_params.session_id
                                ),
                            );
                            self.write_json(&resp)?;
                            continue;
                        }
                    }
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
                    if let Ok(update) = serde_json::from_value::<SessionUpdateParams>(
                        notif.params.unwrap_or(Value::Null),
                    ) {
                        if expected_session_id.is_some_and(|sid| sid != update.session_id) {
                            continue;
                        }
                        on_update(&update);
                        if wait_for_idle {
                            if let Some(done) = progress.on_update(&update.update) {
                                return Ok(done);
                            }
                        }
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
                if method == "initialize" && err.code == ERR_UNSUPPORTED_PROTOCOL_VERSION
                    && !super::protocol::retry_v1(&json!({"code":err.code,"data":err.data})) {
                    return Err(AcpError::Protocol(err.message));
                }
                return Err(AcpError::Rpc {
                    code: err.code,
                    message: super::error::diagnostic(Some(&err.message), err.data.as_ref()),
                });
            }
            let result = resp.result.unwrap_or(Value::Null);
            if !wait_for_idle {
                return Ok(result);
            }
            if let Some(done) = progress.on_response(self.support.version, result) {
                return Ok(done);
            }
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
                    .find(|o| o.kind == "allow_once" || o.kind == "allow");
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
        let params = InitializeParams::new(ACP_PROTOCOL_VERSION, client_name, client_version);
        let raw = match self.call_with_handlers(
            "initialize",
            Some(params.wire()),
            None,
            |_| {},
            |_| None,
        ) {
            Ok(res) => res,
            Err(AcpError::Rpc { code, .. }) if code == ERR_UNSUPPORTED_PROTOCOL_VERSION => {
                let retry =
                    InitializeParams::new(ACP_LEGACY_VERSION, client_name, client_version);
                self.call_with_handlers(
                    "initialize",
                    Some(retry.wire()),
                    None,
                    |_| {},
                    |_| None,
                )?
            }
            Err(e) => return Err(e),
        };
        let support = Support::from_init(&raw).map_err(AcpError::Protocol)?;
        let methods = super::auth::parse_auth_methods(&raw);
        self.system_prompt_supported = super::system_prompt::supported(&raw);
        let res: InitializeResult =
            serde_json::from_value(raw).map_err(|e| AcpError::Json(e.to_string()))?;
        self.support = support;
        self.steering_supported = support.version == 2 || res.steering_supported();
        self.auth_status_supported = res.auth_status_supported();
        self.auth_method_ids = methods.into_iter()
            .filter(|m| m.kind == "agent").map(|m| m.id).collect();
        Ok(res)
    }

    /// Asks the adapter to perform an advertised agent sign-in. Credentials
    /// belong to the launch environment. The RPC carries only the method ID.
    pub fn authenticate(
        &mut self,
        method_id: &str,
        _vault: Option<&Vault>,
        _secret_name: Option<&str>,
    ) -> Result<Value, AcpError> {
        if !self.auth_method_ids.iter().any(|m| m == method_id) {
            return Err(AcpError::Protocol(format!(
                "The agent did not advertise '{method_id}' for protocol sign-in."
            )));
        }
        let method = super::auth::login_rpc(self.support.version);
        self.call_simple(method, &AuthenticateParams { method_id: method_id.to_string() }, None)
    }

    fn call_simple<T: serde::Serialize>(
        &mut self,
        method: &str,
        params: &T,
        session_id: Option<&str>,
    ) -> Result<Value, AcpError> {
        let v = serde_json::to_value(params).map_err(|e| AcpError::Json(e.to_string()))?;
        self.call_with_handlers(method, Some(v), session_id, |_| {}, |_| None)
    }

    /// Creates a new ACP session and automatically injects
    /// `backmux mcp --session <backmux_session_id>` into `mcpServers`.
    pub fn session_new(
        &mut self,
        cwd: &str,
        backmux_session_id: &str,
        mut extra_mcp_servers: Vec<McpServerConfig>,
    ) -> Result<SessionNewResult, AcpError> {
        if self.support.stdio {
            let cfg = self.support.mcp.servers(&self.backmux_bin, backmux_session_id, None, !self.remote);
            for server in cfg {
                if !extra_mcp_servers.iter().any(|s| s.name == server.name) {
                    extra_mcp_servers.push(server);
                }
            }
        }
        let params = SessionNewParams {
            cwd: cwd.to_string(),
            meta: self.support.mcp.meta(self.support.stdio),
            mcp_servers: extra_mcp_servers,
            system_prompt: super::system_prompt::session(self.system_prompt_supported, self.support.stdio, None),
        };
        let raw = self.call_simple("session/new", &params, None)?;
        let session: SessionNewResult = serde_json::from_value(raw).map_err(|e| AcpError::Json(e.to_string()))?;
        if !self.system_prompt_supported {
            self.project_primers.insert(session.session_id.clone());
        }
        Ok(session)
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
        let mut params = SessionPromptParams {
            session_id: session_id.to_string(),
            prompt: vec![json!({ "type": "text", "text": text })],
        };
        if self.project_primers.contains(session_id) {
            params.prompt.push(super::system_prompt::fallback());
        }
        let v = serde_json::to_value(params).map_err(|e| AcpError::Json(e.to_string()))?;
        let raw = self.call_with_handlers("session/prompt", Some(v), Some(session_id), on_update, on_permission)?;
        self.project_primers.remove(session_id);
        serde_json::from_value(raw).map_err(|e| AcpError::Json(e.to_string()))
    }

    /// Sends a `session/cancel` notification for an active session.
    pub fn session_cancel(&mut self, session_id: &str) -> Result<(), AcpError> {
        self.cancel_handle().cancel(session_id)
    }

    /// Resumes an existing session without replaying history.
    pub fn session_resume(
        &mut self,
        session_id: &str,
        cwd: &str,
        backmux_session_id: &str,
        mut extra_mcp_servers: Vec<McpServerConfig>,
    ) -> Result<Value, AcpError> {
        if self.support.stdio {
            let cfg = self.support.mcp.servers(&self.backmux_bin, backmux_session_id, None, !self.remote);
            for server in cfg {
                if !extra_mcp_servers.iter().any(|s| s.name == server.name) {
                    extra_mcp_servers.push(server);
                }
            }
        }
        if !self.support.resume {
            return Err(AcpError::Protocol("The agent does not support session/resume.".into()));
        }
        let params = SessionResumeParams {
            session_id: session_id.to_string(),
            cwd: cwd.to_string(),
            meta: self.support.mcp.meta(self.support.stdio),
            mcp_servers: extra_mcp_servers,
            system_prompt: super::system_prompt::session(self.system_prompt_supported, self.support.stdio, None),
        };
        let reply = self.call_simple("session/resume", &params, Some(session_id))?;
        if !self.system_prompt_supported {
            self.project_primers.insert(session_id.to_owned());
        }
        Ok(reply)
    }

    /// Cleanly closes an active ACP session (`session/close`).
    pub fn session_close(&mut self, session_id: &str) -> Result<Value, AcpError> {
        if !self.support.close {
            return Err(AcpError::Protocol("The agent does not support session/close.".into()));
        }
        let params = SessionCloseParams { session_id: session_id.to_string() };
        let reply = self.call_simple("session/close", &params, Some(session_id))?;
        self.project_primers.remove(session_id);
        Ok(reply)
    }

    /// Sends a v2 mid-turn prompt or the adapter's advertised v1 extension.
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
        if self.support.version == 2 {
            return self.call_simple("session/prompt", &params, None);
        }
        self.call_simple("_session/steering", &params, Some(session_id))
    }
}

pub use crate::acp::transport::AcpChildClient;
