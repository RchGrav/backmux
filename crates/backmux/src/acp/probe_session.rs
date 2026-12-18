//! Stdio requests for short-lived clients. The caller owns the adapter process.
//! Only disposable test environments can grant a one-time tool request.

use super::{
    lifecycle::{PromptProgress, Support},
    probe::is_auth_required_error,
    probe_io::{read_message, set_nonblock, write_rpc, CancelPipe, ReadErr},
    protocol::{retry_v1, InitializeParams},
};
use serde_json::{json, Value};
use std::{
    fs::File,
    os::fd::AsRawFd,
    sync::Arc,
    time::{Duration, Instant},
};

#[derive(PartialEq)]
pub(crate) enum Scope {
    History,
    Provider,
    IsolatedTest,
}

pub(crate) struct Session {
    input: File,
    output: File,
    buffer: Vec<u8>,
    id: u64,
    cancel: Arc<CancelPipe>,
    scope: Scope,
    pub support: Support,
}

impl Session {
    pub fn new(input: File, output: File, cancel: Arc<CancelPipe>, scope: Scope) -> Self {
        set_nonblock(input.as_raw_fd());
        set_nonblock(output.as_raw_fd());
        Self {
            input,
            output,
            cancel,
            scope,
            buffer: vec![],
            id: 0,
            support: Support::default(),
        }
    }

    pub fn initialize(&mut self, timeout: u64) -> Result<Value, String> {
        let name = match self.scope {
            Scope::History => "backmux-history",
            Scope::Provider => "backmux-provider-check",
            Scope::IsolatedTest => "backmux-evaluation",
        };
        let deadline = Instant::now() + Duration::from_secs(timeout);
        let mut version = super::protocol::ACP_PROTOCOL_VERSION;
        loop {
            let params = InitializeParams::new(version, name, env!("CARGO_PKG_VERSION")).wire();
            let reply = self.exchange("initialize", params, deadline, None, |_| {})?;
            if version == 2 && retry_v1(&reply["error"]) {
                version = 1;
                continue;
            }
            let result = decode("initialize", reply)?;
            self.support = Support::from_init(&result)?;
            return Ok(result);
        }
    }

    pub fn call(
        &mut self,
        method: &str,
        params: Value,
        timeout: u64,
        observe: impl FnMut(&Value),
    ) -> Result<Value, String> {
        let deadline = Instant::now() + Duration::from_secs(timeout);
        decode(
            method,
            self.exchange(method, params, deadline, None, observe)?,
        )
    }

    pub fn prompt(
        &mut self,
        sid: &str,
        text: &str,
        timeout: u64,
        cancel_on_arrival: Option<&CancelPipe>,
        observe: impl FnMut(&Value),
    ) -> Result<Value, String> {
        let deadline = Instant::now() + Duration::from_secs(timeout);
        let method = "session/prompt";
        let params = json!({"sessionId":sid,"prompt":[{"type":"text","text":text}]});
        decode(
            method,
            self.exchange(method, params, deadline, cancel_on_arrival, observe)?,
        )
    }

    /// A prompt acknowledgement and the final foreground update can arrive
    /// in either order. A child session can never complete its parent's turn.
    fn exchange(
        &mut self,
        method: &str,
        params: Value,
        deadline: Instant,
        mut signal: Option<&CancelPipe>,
        mut observe: impl FnMut(&Value),
    ) -> Result<Value, String> {
        if self.cancel.is_cancelled() {
            return Err("Cancelled.".into());
        }
        self.id += 1;
        write_rpc(
            &mut self.input,
            &json!({"jsonrpc":"2.0","id":self.id,"method":method,"params":params}),
        )?;
        let sid = params["sessionId"].as_str();
        let mut progress = PromptProgress::default();
        loop {
            let incoming = read_message(
                self.output.as_raw_fd(),
                &mut self.buffer,
                deadline,
                &self.cancel,
                signal,
            )
            .map_err(|e| {
                format!(
                    "{method} · {}",
                    match e {
                        ReadErr::Cancelled => "cancelled",
                        ReadErr::Timeout => "timeout",
                        ReadErr::Eof => "adapter exited",
                        ReadErr::Io(ref reason) if reason == "oversized ACP line" =>
                            "response too large",
                        ReadErr::Io(_) => "transport error",
                    }
                )
            })?;
            let Some(mut msg) = incoming else {
                signal = None;
                write_rpc(
                    &mut self.input,
                    &json!({"jsonrpc":"2.0","method":"session/cancel","params":{"sessionId":sid}}),
                )?;
                continue;
            };
            if msg.get("method").is_none() {
                if msg["id"].as_u64() != Some(self.id) {
                    continue;
                }
                if method != "session/prompt"
                    || msg.get("error").is_some()
                    || msg.get("result").is_none()
                {
                    return Ok(msg);
                }
                if let Some(result) =
                    progress.on_response(self.support.version, msg["result"].take())
                {
                    return Ok(json!({"result":result}));
                }
                continue;
            }
            if let Some(id) = msg.get("id") {
                let reply = if msg["method"] == "session/request_permission" {
                    let outcome = self.permission(&msg["params"]);
                    json!({"jsonrpc":"2.0","id":id,"result":{"outcome":outcome}})
                } else {
                    json!({"jsonrpc":"2.0","id":id,"error":{"code":-32601,"message":"Unsupported client method."}})
                };
                write_rpc(&mut self.input, &reply)?;
                continue;
            }
            if msg["method"] == "session/update"
                && sid.is_some()
                && msg["params"]["sessionId"].as_str() == sid
            {
                let update = &msg["params"]["update"];
                observe(update);
                if method == "session/prompt" {
                    if let Some(result) = progress.on_update(update) {
                        return Ok(json!({"result":result}));
                    }
                }
            }
        }
    }

    fn permission(&self, params: &Value) -> Value {
        if self.scope == Scope::IsolatedTest {
            if let Some(opt) = params["options"]
                .as_array()
                .into_iter()
                .flatten()
                .find(|o| o["kind"] == "allow_once" && o["optionId"].is_string())
            {
                return json!({"outcome":"selected","optionId":opt["optionId"]});
            }
        }
        json!({"outcome":"cancelled"})
    }
}

// Provider errors may contain credentials or fragments of a prompt. Persist
// only the method, error category and integer code in compatibility reports.
fn decode(method: &str, mut msg: Value) -> Result<Value, String> {
    if let Some(e) = msg.get("error") {
        let code = e["code"].as_i64().unwrap_or_default();
        let reason = if is_auth_required_error(e) {
            "authentication requested"
        } else {
            match code {
                -32601 => "method not found",
                -32602 => "invalid parameters",
                -32603 if method == "session/prompt" => prompt_error(&e["data"]["details"]),
                -32022 => "unsupported protocol version",
                -32002 => "resource not found",
                -32800 => "request cancelled",
                _ => "adapter error",
            }
        };
        return Err(format!("{method} · {reason} ({code})"));
    }
    msg.get_mut("result")
        .map(Value::take)
        .ok_or_else(|| format!("{method} · missing result"))
}

// Only exact matches can select a fixed label. Never include the original
// provider text in the log, even if it begins with a recognized message.
fn prompt_error(details: &Value) -> &'static str {
    match details.as_str() {
        Some("Incomplete model stream: received a model frame after terminal completion.") => {
            "adapter received another model choice after completion"
        }
        Some("Incomplete model stream: received multiple model choices for one completion.") => {
            "adapter received multiple model choices"
        }
        Some("Incomplete model stream: no supported terminal reason.") => {
            "adapter received no supported finish reason"
        }
        Some("Inconsistent model stream: stop with tool-call fragments.") => {
            "adapter received an incomplete tool call"
        }
        _ => "adapter error",
    }
}

#[cfg(test)]
mod error_tests {
    use super::*;

    #[test]
    fn only_exact_prompt_errors_select_stream_diagnostics() {
        let call = |method: &str, code: i32, details: &str| {
            let msg = json!({"error":{"code":code,"message":"private","data":{"details":details}}});
            decode(method, msg).unwrap_err()
        };
        let known = "Incomplete model stream: received a model frame after terminal completion.";
        assert_eq!(
            call("session/prompt", -32603, known),
            "session/prompt · adapter received another model choice after completion (-32603)"
        );
        assert_eq!(
            call("session/prompt", -32603, &format!("{known} private")),
            "session/prompt · adapter error (-32603)"
        );
        assert_eq!(call("session/new", -32603, known), "session/new · adapter error (-32603)");
        assert_eq!(call("session/prompt", -32602, known), "session/prompt · invalid parameters (-32602)");
    }
}
