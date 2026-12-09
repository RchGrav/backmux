//! Initial agent `initialize` + `session/new` handshake and binary resolution
//! for the durable ACP broker server.

use std::io::{BufRead, Write};
use std::path::Path;

use serde_json::Value;

use crate::acp::broker::mask_agent_line;
use crate::acp::client::AcpError;
use crate::acp::event_log::{EventDir, EventLog};
use crate::acp::protocol::{
    backmux_mcp_server_config, ClientCapabilities, ClientInfo, InitializeParams, JsonRpcId,
    JsonRpcRequest, SessionNewParams, ACP_MAX_PROTOCOL_VERSION,
};
use crate::vault::mask::SecretMasker;
use crate::{read_bounded_line_recovering, BoundedLine, MAX_LINE_BYTES};

pub(crate) struct HandshakeResult {
    pub init_result: Value,
    pub protocol_version: u32,
    pub session_id: String,
    pub session_result: Value,
    pub next_agent_req_id: i64,
}

/// Resolves `bin` to an absolute path (required by ACP v2 stdio `mcpServers`).
pub fn resolve_absolute_bin(bin: &str) -> String {
    let p = Path::new(bin);
    if p.is_absolute() {
        return bin.to_string();
    }
    if let Ok(exe) = std::env::current_exe() {
        if exe.is_absolute() {
            return exe.to_string_lossy().into_owned();
        }
    }
    if let Ok(path_var) = std::env::var("PATH") {
        for dir in std::env::split_paths(&path_var) {
            let candidate = dir.join(bin);
            if candidate.is_file() {
                return candidate.to_string_lossy().into_owned();
            }
        }
    }
    bin.to_string()
}

fn write_line<W: Write>(writer: &mut W, val: &Value) -> Result<(), AcpError> {
    let line = serde_json::to_string(val).map_err(|e| AcpError::Json(e.to_string()))?;
    writer
        .write_all(line.as_bytes())
        .and_then(|_| writer.write_all(b"\n"))
        .and_then(|_| writer.flush())
        .map_err(|e| AcpError::Io(format!("failed writing to ACP agent: {e}")))
}

fn wait_for_agent_response<R: BufRead>(
    reader: &mut R,
    expected_id: i64,
    event_log: &mut EventLog,
    masker: &SecretMasker,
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
        let rec = event_log.append(EventDir::A2c, val)?;
        let msg = rec.msg;
        if msg.get("method").is_some() {
            continue;
        }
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

pub(crate) fn run_initial_handshake<R: BufRead, W: Write>(
    agent_in: &mut R,
    agent_out: &mut W,
    event_log: &mut EventLog,
    masker: &SecretMasker,
    backmux_bin: &str,
    broker_id: &str,
    cwd: &str,
) -> Result<HandshakeResult, AcpError> {
    let init_params = InitializeParams {
        protocol_version: ACP_MAX_PROTOCOL_VERSION,
        client_capabilities: ClientCapabilities::default(),
        client_info: Some(ClientInfo {
            name: "backmux-broker".to_string(),
            version: env!("CARGO_PKG_VERSION").to_string(),
        }),
    };
    let init_req = JsonRpcRequest::new(
        JsonRpcId::Number(1),
        "initialize",
        Some(serde_json::to_value(init_params).map_err(|e| AcpError::Json(e.to_string()))?),
    );
    let init_val = serde_json::to_value(&init_req).map_err(|e| AcpError::Json(e.to_string()))?;
    event_log.append(EventDir::C2a, init_val.clone())?;
    write_line(agent_out, &init_val)?;

    let init_result = wait_for_agent_response(agent_in, 1, event_log, masker)?;
    let protocol_version = init_result
        .get("protocolVersion")
        .and_then(Value::as_u64)
        .unwrap_or(1) as u32;

    let abs_bin = resolve_absolute_bin(backmux_bin);
    let mcp_cfg = backmux_mcp_server_config(&abs_bin, broker_id);
    let new_params = SessionNewParams {
        cwd: cwd.to_string(),
        mcp_servers: vec![mcp_cfg],
    };
    let new_req = JsonRpcRequest::new(
        JsonRpcId::Number(2),
        "session/new",
        Some(serde_json::to_value(new_params).map_err(|e| AcpError::Json(e.to_string()))?),
    );
    let new_val = serde_json::to_value(&new_req).map_err(|e| AcpError::Json(e.to_string()))?;
    event_log.append(EventDir::C2a, new_val.clone())?;
    write_line(agent_out, &new_val)?;

    let session_result = wait_for_agent_response(agent_in, 2, event_log, masker)?;
    let session_id = session_result
        .get("sessionId")
        .and_then(Value::as_str)
        .ok_or_else(|| AcpError::Protocol("agent session/new response missing sessionId".into()))?
        .to_string();

    Ok(HandshakeResult {
        init_result,
        protocol_version,
        session_id,
        session_result,
        next_agent_req_id: 3,
    })
}
