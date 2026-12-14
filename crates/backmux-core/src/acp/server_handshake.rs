//! Initial agent `initialize` + session start/recovery handshake for the
//! durable ACP broker server.
//!
//! On restart, reads the previous `sessionId` from the live log segment and
//! tries `session/resume` (v2) or `session/load` (v1 when `loadSession` is
//! advertised). On success the broker keeps appending to that segment, and
//! the agent's history-replay `session/update` lines are not logged again,
//! because the segment already holds them. When recovery is unavailable or
//! fails, the broker starts the next segment, calls `session/new` there, and
//! logs `session_replaced`.

use std::io::{BufRead, Write};

use serde_json::{json, Value};

use crate::acp::broker::mask_agent_line;
use crate::acp::client::AcpError;
use crate::acp::event_log::{EventDir, EventLog};
use crate::acp::protocol::{
    backmux_mcp_bridge_config, backmux_mcp_server_config_with_role, InitializeParams, JsonRpcId,
    JsonRpcRequest, McpServerConfig, SessionNewParams, SessionResumeParams,
    ACP_MAX_PROTOCOL_VERSION, ACP_PROTOCOL_VERSION, ERR_UNSUPPORTED_PROTOCOL_VERSION,
};
use crate::acp::transport::resolve_backmux_bin;
use crate::vault::mask::SecretMasker;
use crate::{read_bounded_line_recovering, BoundedLine, MAX_LINE_BYTES};

pub(crate) struct HandshakeResult {
    pub init_result: Value,
    pub protocol_version: u32,
    pub session_id: String,
    pub session_result: Value,
    pub next_agent_req_id: i64,
    pub has_backmux_mcp: bool,
    pub mcp_servers: Vec<McpServerConfig>,
    pub is_new_session: bool,
}

fn write_line<W: Write>(writer: &mut W, val: &Value) -> Result<(), AcpError> {
    let line = serde_json::to_string(val).map_err(|e| AcpError::Json(e.to_string()))?;
    writer
        .write_all(line.as_bytes())
        .and_then(|_| writer.write_all(b"\n"))
        .and_then(|_| writer.flush())
        .map_err(|e| AcpError::Io(format!("failed writing to ACP agent: {e}")))
}

/// Waits for the response to `expected_id`. With `log_agent_messages` false,
/// agent notifications and requests are read but not logged (the history
/// that `session/load` and `session/resume` replay).
fn wait_for_agent_response<R: BufRead>(
    reader: &mut R,
    expected_id: i64,
    event_log: &mut EventLog,
    masker: &SecretMasker,
    log_agent_messages: bool,
) -> Result<Value, AcpError> {
    loop {
        let line = match read_bounded_line_recovering(reader, MAX_LINE_BYTES)
            .map_err(|e| AcpError::Io(e.to_string()))?
        {
            BoundedLine::Eof => return Err(AcpError::Closed),
            BoundedLine::Oversized | BoundedLine::InvalidUtf8 => continue,
            BoundedLine::Line(s) => s,
        };
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let masked = mask_agent_line(trimmed, masker);
        let Ok(val) = serde_json::from_str::<Value>(&masked) else {
            continue;
        };
        if val.get("method").is_some() {
            if log_agent_messages {
                event_log.append(EventDir::A2c, val)?;
            }
            continue;
        }
        let msg = event_log.append(EventDir::A2c, val)?.msg;
        if msg.get("id").and_then(Value::as_i64) != Some(expected_id) {
            continue;
        }
        if let Some(err) = msg.get("error") {
            let code = err.get("code").and_then(Value::as_i64).unwrap_or(-32000);
            let message = err
                .get("message")
                .and_then(Value::as_str)
                .unwrap_or("agent error")
                .to_string();
            return Err(AcpError::Rpc { code, message });
        }
        return Ok(msg.get("result").cloned().unwrap_or(Value::Null));
    }
}

fn build_mcp_servers(
    configured_bin: Option<&str>,
    host: Option<&str>,
    broker_id: &str,
    sandboxed: bool,
    mcp_bridge_sock: Option<&str>,
    role: Option<&str>,
) -> Vec<McpServerConfig> {
    match resolve_backmux_bin(configured_bin, host) {
        Some(abs_bin) => match mcp_bridge_sock {
            Some(sock) => vec![backmux_mcp_bridge_config(&abs_bin, sock)],
            None if sandboxed => {
                eprintln!(
                    "backmux: warning: MCP bridge unavailable for sandboxed ACP broker {broker_id}; \
                     refusing --session fallback"
                );
                Vec::new()
            }
            None => vec![backmux_mcp_server_config_with_role(&abs_bin, broker_id, role)],
        },
        None => {
            eprintln!(
                "backmux: warning: could not resolve an absolute path for backmux; \
                 skipping backmux mcp server injection for ACP broker {broker_id}"
            );
            Vec::new()
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn send_rpc<R: BufRead, W: Write>(
    agent_in: &mut R,
    agent_out: &mut W,
    event_log: &mut EventLog,
    masker: &SecretMasker,
    req_id: &mut i64,
    method: &str,
    params: Value,
) -> Result<Value, AcpError> {
    let log_agent_messages = !matches!(method, "session/resume" | "session/load");
    let id = *req_id;
    *req_id += 1;
    let req = JsonRpcRequest::new(JsonRpcId::Number(id), method, Some(params));
    let val = serde_json::to_value(&req).map_err(|e| AcpError::Json(e.to_string()))?;
    let mut logged = val.clone();
    if let Some(params) = logged["params"].as_object_mut() {
        params.remove("systemPrompt");
    }
    event_log.append(EventDir::C2a, logged)?;
    write_line(agent_out, &val)?;
    wait_for_agent_response(agent_in, id, event_log, masker, log_agent_messages)
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn run_initial_handshake<R: BufRead, W: Write>(
    agent_in: &mut R,
    agent_out: &mut W,
    event_log: &mut EventLog,
    masker: &SecretMasker,
    configured_bin: Option<&str>,
    host: Option<&str>,
    broker_id: &str,
    cwd: &str,
    sandboxed: bool,
    mcp_bridge_sock: Option<&str>,
    custom: Option<&str>,
    role: Option<&str>,
    system_binding: bool,
) -> Result<HandshakeResult, AcpError> {
    let prev_session = EventLog::last_session_info(event_log.path())?;
    let mut next_id: i64 = 1;

    let init_params = InitializeParams::new(
        ACP_PROTOCOL_VERSION,
        "backmux-broker",
        env!("CARGO_PKG_VERSION"),
    );
    let init_result = match send_rpc(
        agent_in,
        agent_out,
        event_log,
        masker,
        &mut next_id,
        "initialize",
        serde_json::to_value(init_params).map_err(|e| AcpError::Json(e.to_string()))?,
    ) {
        Ok(res) => res,
        Err(AcpError::Rpc { code, .. }) if code == ERR_UNSUPPORTED_PROTOCOL_VERSION => {
            let retry_params = InitializeParams::new(
                ACP_MAX_PROTOCOL_VERSION,
                "backmux-broker",
                env!("CARGO_PKG_VERSION"),
            );
            send_rpc(
                agent_in,
                agent_out,
                event_log,
                masker,
                &mut next_id,
                "initialize",
                serde_json::to_value(retry_params).map_err(|e| AcpError::Json(e.to_string()))?,
            )?
        }
        Err(e) => return Err(e),
    };
    let protocol_version = init_result
        .get("protocolVersion")
        .and_then(Value::as_u64)
        .unwrap_or(1) as u32;
    let load_session_cap = init_result
        .get("agentCapabilities")
        .and_then(|c| c.get("loadSession"))
        .and_then(Value::as_bool)
        .unwrap_or(false);

    let mut mcp_servers =
        build_mcp_servers(configured_bin, host, broker_id, sandboxed, mcp_bridge_sock, role);
    if system_binding && host.is_none() && !sandboxed && mcp_bridge_sock.is_none() {
        for server in &mut mcp_servers {
            server.args.extend(["--control".into(), "--policy".into(), "system".into()]);
            server.env.push(crate::acp::protocol::EnvVar {
                name: "BACKMUX_MCP_BOUND".into(),
                value: "1".into(),
            });
        }
    }
    let has_backmux_mcp = !mcp_servers.is_empty();
    let supported = super::system_prompt::supported(&init_result);
    if !supported && custom.is_some() {
        eprintln!("backmux: the harness did not advertise ACP system prompt support. Backmux omitted the custom prompt.");
    }
    let system_prompt = super::system_prompt::session(supported, has_backmux_mcp, custom);

    // Attempt restart recovery if a previous sessionId was recorded.
    if let Some(old_sid) = prev_session {
        let recovery_method = if protocol_version >= 2 {
            Some("session/resume")
        } else if load_session_cap {
            Some("session/load")
        } else {
            None
        };

        if let Some(method) = recovery_method {
            let params = SessionResumeParams {
                session_id: old_sid.clone(),
                cwd: cwd.to_string(),
                mcp_servers: mcp_servers.clone(),
                system_prompt: system_prompt.clone(),
            };
            let params_val =
                serde_json::to_value(params).map_err(|e| AcpError::Json(e.to_string()))?;
            match send_rpc(
                agent_in,
                agent_out,
                event_log,
                masker,
                &mut next_id,
                method,
                params_val,
            ) {
                Ok(res) => {
                    return Ok(HandshakeResult {
                        init_result,
                        protocol_version,
                        session_id: old_sid,
                        session_result: res,
                        next_agent_req_id: next_id,
                        has_backmux_mcp,
                        mcp_servers,
                        is_new_session: false,
                    });
                }
                Err(AcpError::Rpc { .. }) => {
                    // Agent could not recover the old session; fall through to session/new.
                }
                Err(e) => return Err(e),
            }
        }

        // Fallback: a new agent session gets a new log segment.
        event_log.start_next_segment()?;
        let new_params = SessionNewParams {
            cwd: cwd.to_string(),
            mcp_servers: mcp_servers.clone(),
            system_prompt: system_prompt.clone(),
        };
        let session_result = send_rpc(
            agent_in,
            agent_out,
            event_log,
            masker,
            &mut next_id,
            "session/new",
            serde_json::to_value(new_params).map_err(|e| AcpError::Json(e.to_string()))?,
        )?;
        let new_sid = session_result
            .get("sessionId")
            .and_then(Value::as_str)
            .ok_or_else(|| {
                AcpError::Protocol("agent session/new response missing sessionId".into())
            })?
            .to_string();
        event_log.append(
            EventDir::Broker,
            json!({"type": "session_replaced", "old": old_sid, "new": new_sid}),
        )?;
        return Ok(HandshakeResult {
            init_result,
            protocol_version,
            session_id: new_sid,
            session_result,
            next_agent_req_id: next_id,
            has_backmux_mcp,
            mcp_servers,
            is_new_session: true,
        });
    }

    // Fresh start: create a new session and persist its sessionId.
    let new_params = SessionNewParams {
        cwd: cwd.to_string(),
        mcp_servers: mcp_servers.clone(),
        system_prompt: system_prompt.clone(),
    };
    let session_result = send_rpc(
        agent_in,
        agent_out,
        event_log,
        masker,
        &mut next_id,
        "session/new",
        serde_json::to_value(new_params).map_err(|e| AcpError::Json(e.to_string()))?,
    )?;
    let session_id = session_result
        .get("sessionId")
        .and_then(Value::as_str)
        .ok_or_else(|| AcpError::Protocol("agent session/new response missing sessionId".into()))?
        .to_string();
    event_log.append(
        EventDir::Broker,
        json!({"type": "session_started", "sessionId": session_id}),
    )?;

    Ok(HandshakeResult {
        init_result,
        protocol_version,
        session_id,
        session_result,
        next_agent_req_id: next_id,
        has_backmux_mcp,
        mcp_servers,
        is_new_session: true,
    })
}
