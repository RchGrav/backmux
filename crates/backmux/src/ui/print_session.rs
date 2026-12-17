//! The print client waits on the broker's connection and leaves stdin alone.
use super::agent_conn::{ConnEvent, Connection};
use super::format_ui::sanitize_agent_text;
use super::session_config::ConfigOptions;
use super::{InterfaceConfig, UiError};
use crate::acp::lifecycle::{PromptProgress, Support};
use crate::acp::messages::Answer;
use crate::acp::protocol::{retry_v1, InitializeParams};
use serde_json::{json, Value};

pub(super) struct PrintOutcome {
    pub session_id: String,
    pub broker_id: String,
    pub text: String,
    pub stop_reason: String,
}

struct Client<'a> {
    conn: &'a Connection,
    id: u64,
    protocol: u32,
    session_id: String,
    answer: Answer,
    permission_refused: bool,
}

impl Client<'_> {
    fn recv(&self) -> Result<ConnEvent, UiError> {
        match self.conn.recv() {
            Ok(ConnEvent::Closed(why)) => {
                Err(UiError::Message(format!("Broker connection closed. {why}")))
            }
            Ok(event) => Ok(event),
            Err(_) => Err(UiError::Message("Broker connection closed.".into())),
        }
    }

    fn reply_to_request(&mut self, msg: &Value) {
        let id = &msg["id"];
        // The broker already applied the policy, including explicit allow_all.
        // An unanswered question needs a person at the interactive interface.
        let response = if msg["method"] == "session/request_permission" {
            let desc = sanitize_agent_text(&describe_permission(&msg["params"]));
            self.permission_refused = true;
            eprintln!("backmux: permission request refused in --print mode ({desc}). Use backmux interface to review the request.");
            json!({"jsonrpc":"2.0","id":id,"result":{"outcome":{"outcome":"cancelled"}}})
        } else {
            json!({"jsonrpc":"2.0","id":id,"error":{"code":-32601,"message":"method not found"}})
        };
        self.conn.send(response.to_string());
    }

    fn call(&mut self, method: &str, mut params: Value) -> Result<Value, UiError> {
        let mut progress = PromptProgress::default();
        let prompt = method == "session/prompt";
        loop {
            self.id += 1;
            let id = self.id;
            self.conn
                .send(json!({"jsonrpc":"2.0","id":id,"method":method,"params":params}).to_string());
            loop {
                let ConnEvent::Line(line) = self.recv()? else {
                    continue;
                };
                let Ok(msg) = serde_json::from_str::<Value>(&line) else {
                    continue;
                };
                if let Some(incoming) = msg["method"].as_str() {
                    let p = &msg["params"];
                    if msg.get("id").is_some() {
                        self.reply_to_request(&msg);
                    } else if incoming == "_backmux/event"
                        && matches!(
                            p["event"]["type"].as_str(),
                            Some("startup_failed" | "startup_error")
                        )
                        && p["replayed"] != true
                    {
                        return Err(request_error(&p["event"]));
                    } else if prompt
                        && incoming == "session/update"
                        && p["sessionId"] == self.session_id
                        && p["_meta"]["backmux"]["replayed"] != true
                    {
                        self.answer.update(&p["update"], usize::MAX);
                        if let Some(done) = progress.on_update(&p["update"]) {
                            return Ok(done);
                        }
                    }
                    continue;
                }
                if msg["id"] != id {
                    continue;
                }
                if let Some(err) = msg.get("error") {
                    if method == "initialize" && self.protocol == 2 && retry_v1(err) {
                        self.protocol = 1;
                        let meta = params["_meta"].take();
                        params = init_params(1, meta);
                        break;
                    }
                    return Err(request_error(err));
                }
                if !prompt {
                    return Ok(msg["result"].clone());
                }
                if let Some(done) = progress.on_response(self.protocol, msg["result"].clone()) {
                    return Ok(done);
                }
            }
        }
    }
}

fn init_params(version: u32, meta: Value) -> Value {
    let mut params =
        InitializeParams::new(version, "backmux-interface", env!("CARGO_PKG_VERSION")).wire();
    params["_meta"] = meta;
    params
}

fn request_error(error: &Value) -> UiError {
    UiError::Message(sanitize_agent_text(
        error["message"].as_str().unwrap_or("Agent request failed."),
    ))
}

pub(super) fn drive_print_session(
    conn: &Connection,
    cfg: &InterfaceConfig,
    cname: &str,
    query: &str,
    broker_id: &str,
) -> Result<PrintOutcome, UiError> {
    let mut client = Client {
        conn,
        id: 0,
        protocol: crate::acp::protocol::ACP_PROTOCOL_VERSION,
        session_id: String::new(),
        answer: Answer::default(),
        permission_refused: false,
    };
    if client.recv()? != ConnEvent::Connected {
        return Err(UiError::Message("Unexpected broker handshake.".into()));
    }
    let meta = json!({"backmux":{"role":"controller","owner":true,"client":{"name":cname}}});
    let init = client.call("initialize", init_params(client.protocol, meta.clone()))?;
    client.protocol = Support::from_init(&init).map_err(UiError::Message)?.version;
    client.session_id = init["_meta"]["backmux"]["sessionId"]
        .as_str()
        .filter(|s| !s.is_empty())
        .ok_or_else(|| UiError::Message("The broker returned no session ID.".into()))?
        .to_owned();
    let join = if client.protocol == 2 {
        "session/resume"
    } else {
        "session/load"
    };
    let joined = client.call(
        join,
        json!({"sessionId":client.session_id,"cwd":cfg.cwd,"mcpServers":[],"_meta":meta}),
    )?;
    let mut config = ConfigOptions::default();
    config.replace_from_result(&joined);
    if cfg.skip_permissions {
        client.call("_backmux/set_policy", json!({"mode":"allow_all"}))?;
    }
    for (key, label, want) in [
        ("model", "model", cfg.model.as_deref()),
        ("mode", "permission mode", cfg.permission_mode.as_deref()),
    ] {
        if let Some(want) = want {
            let (method, params) = resolve_option_call(
                &config,
                key,
                label,
                want,
                &client.session_id,
                client.protocol,
            )?;
            let changed = client.call(&method, params)?;
            config.replace(changed.get("configOptions"));
        }
    }
    let result = client.call(
        "session/prompt",
        json!({"sessionId":client.session_id,"prompt":[{"type":"text","text":query}]}),
    )?;
    if client.permission_refused {
        return Err(UiError::Message(
            "The turn required permission in --print mode.".into(),
        ));
    }
    let stop_reason = sanitize_agent_text(result["stopReason"].as_str().unwrap_or("end_turn"));
    if stop_reason == "error" {
        return Err(request_error(&result["error"]));
    }
    if matches!(stop_reason.as_str(), "cancelled" | "refusal" | "refused") {
        return Err(UiError::Message(format!(
            "The agent stopped before completing the prompt ({stop_reason})."
        )));
    }
    Ok(PrintOutcome {
        session_id: client.session_id,
        broker_id: broker_id.to_owned(),
        text: client.answer.text(),
        stop_reason,
    })
}

fn resolve_option_call(
    config: &ConfigOptions,
    category: &str,
    label: &str,
    want: &str,
    session_id: &str,
    protocol: u32,
) -> Result<(String, Value), UiError> {
    if config.find(category).is_none() {
        return Err(UiError::Message(format!(
            "this agent does not offer {label} selection"
        )));
    }
    let Some((opt, val)) = config.match_value(category, want) else {
        return Err(UiError::Message(format!("unknown {label} '{want}'")));
    };
    config
        .request(session_id, protocol, &opt.id, &json!(val.value))
        .map(|(method, params)| (method.to_owned(), params))
        .map_err(UiError::Message)
}

fn describe_permission(params: &Value) -> String {
    let tc = crate::acp::activity::permission_call(params);
    let title = tc.get("title").and_then(Value::as_str).unwrap_or("");
    let kind = tc.get("kind").and_then(Value::as_str).unwrap_or("");
    match (kind.is_empty(), title.is_empty()) {
        (false, false) => format!("{kind}: {title}"),
        (true, false) => title.to_string(),
        (false, true) => kind.to_string(),
        (true, true) => "tool call".to_string(),
    }
}
