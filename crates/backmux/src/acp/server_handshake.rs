//! Initial agent `initialize` + session start/recovery handshake for the
//! durable ACP broker server.
//!
//! On restart, reads the previous `sessionId` from the live log segment and
//! tries `session/resume` when supported, then `session/load` when advertised.
//! On success the broker keeps appending to that segment, and
//! the agent's history-replay `session/update` lines are not logged again,
//! because the segment already holds them. When recovery is unavailable or
//! fails, the broker starts the next segment, calls `session/new` there, and
//! logs `session_replaced`.

use std::io::{BufRead, Write};

use serde_json::{json, Value};

use crate::acp::masking::Output;
use std::sync::Arc;
use crate::acp::client::AcpError;
use crate::acp::event_log::{EventDir, EventLog};
use crate::acp::protocol::{
    McpNamespace, InitializeParams, JsonRpcId,
    JsonRpcRequest, McpServerConfig, SessionNewParams, SessionResumeParams,
    ACP_LEGACY_VERSION, ACP_PROTOCOL_VERSION, ERR_UNSUPPORTED_PROTOCOL_VERSION,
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
    pub state: Option<Value>,
}

struct Requests {
    next: i64,
    state: Option<Value>,
}

fn write_line<W: Write>(writer: &mut W, val: &Value) -> Result<(), AcpError> {
    let line = serde_json::to_string(val).map_err(|e| AcpError::Json(e.to_string()))?;
    writer
        .write_all(line.as_bytes())
        .and_then(|_| writer.write_all(b"\n"))
        .and_then(|_| writer.flush())
        .map_err(|e| AcpError::Io(format!("failed writing to ACP agent: {e}")))
}

/// Recovery skips the adapter's copy of history. Retain its current state
/// separately so the first client sees work that survived a broker restart.
fn wait_for_agent_response<R: BufRead, W: Write>(
    reader: &mut R,
    writer: &mut W,
    requests: &mut Requests,
    expected_id: i64,
    event_log: &mut EventLog,
    masker: &Arc<SecretMasker>,
    log_agent_messages: bool,
) -> Result<Value, AcpError> {
    let mut output = Output::new(masker.clone());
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
        let Ok(msg) = serde_json::from_str::<Value>(trimmed) else {
            continue;
        };
        let (updates, val) = output.prepare(msg);
        if log_agent_messages {
            for pending in updates {
                event_log.append(EventDir::A2c, pending)?;
            }
        }
        if let Some(method) = val.get("method").and_then(Value::as_str) {
            if log_agent_messages {
                event_log.append(EventDir::A2c, val.clone())?;
            }
            if let Some(id) = val.get("id") {
                // No controller can answer until the handshake finishes.
                // An adapter waiting for a reply would deadlock startup.
                let reply = match method {
                    "session/request_permission" => json!({"jsonrpc":"2.0","id":id,
                        "result":{"outcome":{"outcome":"cancelled"}}}),
                    _ => json!({"jsonrpc":"2.0","id":id,"error":{
                        "code":-32601,"message":"Client method unavailable during session setup."}}),
                };
                write_line(writer, &reply)?;
                event_log.append(EventDir::C2a, reply)?;
            } else if method == "session/update"
                && val["params"]["update"]["sessionUpdate"] == "state_update"
            {
                requests.state = Some(val["params"].clone());
            }
            continue;
        }
        let msg = event_log.append(EventDir::A2c, val)?.msg;
        if msg.get("id").and_then(Value::as_i64) != Some(expected_id) {
            continue;
        }
        if let Some(err) = msg.get("error") {
            let code = err.get("code").and_then(Value::as_i64).unwrap_or(-32603);
            let message = super::error::rpc_message(err);
            if code == ERR_UNSUPPORTED_PROTOCOL_VERSION && !super::protocol::retry_v1(err) {
                return Err(AcpError::Protocol(message));
            }
            return Err(AcpError::Rpc { code, message });
        }
        return Ok(msg.get("result").cloned().unwrap_or(Value::Null));
    }
}

fn build_mcp_servers(
    namespace: McpNamespace,
    configured_bin: Option<&str>,
    host: Option<&str>,
    broker_id: &str,
    role: Option<&str>,
) -> Vec<McpServerConfig> {
    match resolve_backmux_bin(configured_bin, host) {
        Some(abs_bin) => namespace.servers(&abs_bin, broker_id, role, host.is_none()),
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
    masker: &Arc<SecretMasker>,
    requests: &mut Requests,
    method: &str,
    params: Value,
) -> Result<Value, AcpError> {
    let log_agent_messages = !matches!(method, "session/resume" | "session/load");
    let id = requests.next;
    requests.next += 1;
    requests.state = None;
    let req = JsonRpcRequest::new(JsonRpcId::Number(id), method, Some(params));
    let val = serde_json::to_value(&req).map_err(|e| AcpError::Json(e.to_string()))?;
    let mut logged = val.clone();
    if let Some(params) = logged["params"].as_object_mut() {
        params.remove("systemPrompt");
        params.remove("headers");
    }
    event_log.append(EventDir::C2a, logged)?;
    write_line(agent_out, &val)?;
    wait_for_agent_response(
        agent_in,
        agent_out,
        requests,
        id,
        event_log,
        masker,
        log_agent_messages,
    )
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn run_initial_handshake<R: BufRead, W: Write>(
    agent_in: &mut R,
    agent_out: &mut W,
    event_log: &mut EventLog,
    masker: &Arc<SecretMasker>,
    configured_bin: Option<&str>,
    host: Option<&str>,
    broker_id: &str,
    cwd: &str,
    custom: Option<&str>,
    role: Option<&str>,
    login: Option<&str>,
    provider: Option<&super::provider_setup::Setup>,
) -> Result<HandshakeResult, AcpError> {
    let prev_session = EventLog::last_session_info(event_log.path())?;
    let mut requests = Requests {
        next: 1,
        state: None,
    };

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
        &mut requests,
        "initialize",
        init_params.wire(),
    ) {
        Ok(res) => res,
        Err(AcpError::Rpc { code, .. }) if code == ERR_UNSUPPORTED_PROTOCOL_VERSION => {
            let retry_params = InitializeParams::new(
                ACP_LEGACY_VERSION,
                "backmux-broker",
                env!("CARGO_PKG_VERSION"),
            );
            send_rpc(
                agent_in,
                agent_out,
                event_log,
                masker,
                &mut requests,
                "initialize",
                retry_params.wire(),
            )?
        }
        Err(e) => return Err(e),
    };
    let support = super::lifecycle::Support::from_init(&init_result).map_err(AcpError::Protocol)?;
    let protocol_version = support.version;
    if let Some(setup) = provider {
        setup.configure(&init_result, |method, params| {
            send_rpc(agent_in, agent_out, event_log, masker, &mut requests, method, params)
        })?;
    }
    let select = |result: &mut Value, input: &mut R, output: &mut W, log: &mut EventLog, req: &mut Requests| {
        if let Some(setup) = provider {
            setup.select(result, |method, params| send_rpc(input, output, log, masker, req, method, params))?;
        }
        Ok::<_, AcpError>(())
    };
    // A login can be connection-scoped. Use the same connection for
    // session/new and never repeat an interactive login on recovery.
    if let Some(id) = login.filter(|_| prev_session.is_none()) {
        let methods = super::auth::parse_auth_methods(&init_result);
        let mut selected = methods.iter().filter(|m| m.id == id);
        if !selected.next().is_some_and(|m| m.kind == "agent") || selected.next().is_some() {
            return Err(AcpError::Protocol(
                "The agent changed its sign-in methods. Open /agent and press p to check again.".into(),
            ));
        }
        send_rpc(
            agent_in, agent_out, event_log, masker, &mut requests,
            super::auth::login_rpc(protocol_version), json!({"methodId": id}),
        )?;
    }

    let mut mcp_servers = if support.stdio {
        build_mcp_servers(support.mcp, configured_bin, host, broker_id, role)
    } else {
        Vec::new()
    };
    if role == Some("symphony") && host.is_some() {
        for server in &mut mcp_servers {
            server.env.push(super::protocol::EnvVar {
                name: "BACKMUX_TODO_WORKSPACE".into(),
                value: cwd.into(),
            });
        }
    }
    let has_backmux_mcp = !mcp_servers.is_empty();
    let supported = super::system_prompt::supported(&init_result);
    if !supported && custom.is_some() {
        eprintln!("backmux: the harness did not advertise ACP system prompt support. Backmux omitted the custom prompt.");
    }
    let system_prompt = super::system_prompt::session(supported && role != Some("symphony"), has_backmux_mcp, custom);

    // Attempt restart recovery if a previous sessionId was recorded.
    if let Some(old_sid) = prev_session {
        for method in support.recovery_methods() {
            let params = SessionResumeParams {
                session_id: old_sid.clone(),
                cwd: cwd.to_string(),
                meta: support.mcp.meta(has_backmux_mcp),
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
                &mut requests,
                method,
                params_val,
            ) {
                Ok(mut res) => {
                    if provider.is_some() {
                        res["sessionId"] = json!(old_sid);
                        select(&mut res, agent_in, agent_out, event_log, &mut requests)?;
                    }
                    return Ok(HandshakeResult {
                        init_result,
                        protocol_version,
                        session_id: old_sid,
                        session_result: res,
                        next_agent_req_id: requests.next,
                        state: requests.state,
                        has_backmux_mcp,
                        mcp_servers,
                        is_new_session: false,
                    });
                }
                // Starting a replacement session cannot fix missing credentials.
                Err(e @ AcpError::Rpc { code: -32000, .. }) => return Err(e),
                Err(AcpError::Rpc { .. }) => continue,
                Err(e) => return Err(e),
            }
        }

        // Fallback: a new agent session gets a new log segment.
        event_log.start_next_segment()?;
        let new_params = SessionNewParams {
            cwd: cwd.to_string(),
            meta: support.mcp.meta(has_backmux_mcp),
            mcp_servers: mcp_servers.clone(),
            system_prompt: system_prompt.clone(),
        };
        let mut session_result = send_rpc(
            agent_in,
            agent_out,
            event_log,
            masker,
            &mut requests,
            "session/new",
            serde_json::to_value(new_params).map_err(|e| AcpError::Json(e.to_string()))?,
        )?;
        select(&mut session_result, agent_in, agent_out, event_log, &mut requests)?;
        let new_sid = session_result
            .get("sessionId")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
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
            next_agent_req_id: requests.next,
            state: requests.state,
            has_backmux_mcp,
            mcp_servers,
            is_new_session: true,
        });
    }

    // Fresh start: create a new session and persist its sessionId.
    let new_params = SessionNewParams {
        cwd: cwd.to_string(),
        meta: support.mcp.meta(has_backmux_mcp),
        mcp_servers: mcp_servers.clone(),
        system_prompt: system_prompt.clone(),
    };
    let mut session_result = send_rpc(
        agent_in,
        agent_out,
        event_log,
        masker,
        &mut requests,
        "session/new",
        serde_json::to_value(new_params).map_err(|e| AcpError::Json(e.to_string()))?,
    )?;
    select(&mut session_result, agent_in, agent_out, event_log, &mut requests)?;
    let session_id = session_result
        .get("sessionId")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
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
        next_agent_req_id: requests.next,
        state: requests.state,
        has_backmux_mcp,
        mcp_servers,
        is_new_session: true,
    })
}

#[cfg(test)]
mod login_tests {
    use super::*;

    fn exchange(init: Value, response: Value, ok: bool) -> Vec<Value> {
        let dir = tempfile::tempdir().unwrap();
        let masker = Arc::new(SecretMasker::from_pairs([("key", "private-value")]).unwrap());
        let mut log = EventLog::open_latest_segment(&dir.path().join("login.acp"), masker.clone()).unwrap();
        let input = format!(
            "{}\n{}\n{}\n",
            json!({"jsonrpc":"2.0","id":1,"result":init}),
            response,
            json!({"jsonrpc":"2.0","id":3,"result":{"sessionId":"session"}})
        );
        let mut out = Vec::new();
        let result = run_initial_handshake(
            &mut input.as_bytes(), &mut out, &mut log, &masker, None, None,
            "abcdef123456", "/tmp", None, None, Some("chosen"), None,
        );
        assert_eq!(result.is_ok(), ok, "{:?}", result.err());
        String::from_utf8(out).unwrap().lines()
            .map(|line| serde_json::from_str(line).unwrap()).collect()
    }

    #[test]
    fn only_the_selected_method_id_precedes_session_creation() {
        for (version, descriptor, rpc) in [
            (1, json!({"id":"chosen","name":"Browser"}), "authenticate"),
            (2, json!({"methodId":"chosen","name":"Browser","type":"agent"}), "auth/login"),
        ] {
            let init = json!({"protocolVersion":version,"capabilities":{"session":{}},
                "authMethods":[{"id":"other"},descriptor]});
            let sent = exchange(init.clone(), json!({"jsonrpc":"2.0","id":2,"result":{}}), true);
            assert_eq!(sent[1]["method"], rpc);
            assert_eq!(sent[1]["params"], json!({"methodId":"chosen"}));
            assert_eq!(sent[2]["method"], "session/new");
            let error = json!({"jsonrpc":"2.0","id":2,"error":{"code":-32000,"message":"Rejected"}});
            assert_eq!(exchange(init, error, false).len(), 2);
        }
    }

    #[test]
    fn changed_terminal_and_ambiguous_methods_never_trigger_login() {
        for methods in [
            json!([{"id":"other"}]),
            json!([{"id":"chosen","type":"terminal"}]),
            json!([{"id":"chosen","type":"_custom"}]),
            json!([{"id":"chosen"},{"id":"chosen"}]),
        ] {
            let init = json!({"protocolVersion":1,"authMethods":methods});
            assert_eq!(exchange(init, Value::Null, false).len(), 1);
        }
    }
}
