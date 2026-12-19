//! Dispatch one broker stream in wire order. A v2 prompt stays registered
//! through both acknowledgement and the end of its foreground interval.
use super::{failed, Result};
use crate::{
    acp::masking::Output,
    acp::{error::rpc_message, lifecycle::PromptProgress, messages::Answer},
    api::{operations::Operation, Reply},
    vault::mask::SecretMasker,
};
use serde_json::{json, Value};
use std::{collections::HashMap, sync::mpsc::Sender};

#[derive(Default)]
pub(super) struct Router {
    pub output: Output,
    pub pending: HashMap<u64, Request>,
    pub session: Value,
    pub activities: crate::acp::activity::Activities,
    pub config: crate::acp::config::ConfigOptions,
    pub controller: bool,
    pub busy: bool,
    pub closed: bool,
    client: Option<u64>,
}

pub(super) struct Request {
    pub method: String,
    pub tx: Sender<Packet>,
    pub turn: Option<Box<Turn>>,
}

pub(super) enum Packet {
    Update(Value),
    Done(Result<Value>),
}

pub(super) struct Turn {
    pub session: Value,
    version: u32,
    progress: PromptProgress,
    message_id: Option<Value>,
    refused: bool,
    answer: Answer,
}

fn rpc_failure(error: &Value) -> Reply {
    let mut reply = failed(rpc_message(error));
    if let Some(code) = error["code"].as_i64() {
        reply.body["error"]["rpc_code"] = json!(code);
    }
    reply
}

impl Turn {
    pub fn new(session: Value, version: u32) -> Self {
        Self {
            session,
            version,
            progress: Default::default(),
            message_id: None,
            refused: false,
            answer: Default::default(),
        }
    }

    // Message replacement and concatenation can join fragments that
    // never appeared together in a single wire update.
    fn answer_data(&self, masker: &SecretMasker) -> Value {
        let transcript = self.answer.text();
        let mut start = transcript.len() - self.answer.last_message().len();
        let mut data = json!({"truncated":self.answer.truncated});
        if start > 0 {
            if !masker.is_empty() {
                // When a match spans two messages, include the entire replacement
                // in the final report. Its length can differ from the original.
                if let Some((left, _)) = masker
                    .match_ranges(transcript.as_bytes())
                    .into_iter()
                    .find(|&(left, right)| left < start && start < right)
                {
                    start = left;
                }
                start = masker.mask_str(&transcript[..start]).len();
            }
            data["final_message_start"] = json!(start);
        }
        data["text"] = Value::String(masker.mask_owned(transcript));
        data
    }

    fn finish(&self, result: Value, masker: &SecretMasker) -> Result<Value> {
        let mut data = self.answer_data(masker);
        data["result"] = result;
        if let Some(id) = &self.message_id {
            data["messageId"] = id.clone();
        }
        if self.refused {
            let mut reply=Reply::fail("permission_required",
                "The agent requested permission. Open the native interface to review the action and retry the prompt.", "acp");
            reply.body["data"] = data;
            return Err(reply);
        }
        match data["result"]["stopReason"].as_str() {
            Some("cancelled") => Err(Reply::new("cancelled", data)),
            Some("error") => {
                let mut reply = rpc_failure(&data["result"]["error"]);
                reply.body["data"] = data;
                Err(reply)
            }
            _ => Ok(data),
        }
    }
}

pub(super) fn read_only() -> Reply {
    Reply::fail(
        "read_only",
        "Another client controls this session. Use agent.attach to take control.",
        "acp",
    )
}

impl Router {
    pub fn has_turn(&self) -> bool {
        self.pending.values().any(|p| p.turn.is_some())
    }

    pub fn disconnect(&mut self, why: &str) {
        self.closed = true;
        for (_, r) in self.pending.drain() {
            let _ = r.tx.send(Packet::Done(Err(failed(why))));
        }
    }

    pub fn receive(&mut self, msg: Value, writer: &Sender<String>) {
        let method = msg["method"].as_str();
        if let (Some(method), Some(id)) = (method, msg.get("id")) {
            // The broker has already applied its permission policy. This
            // consumer has no interactive approval prompt.
            let permission = method == "session/request_permission";
            let response = if permission {
                for turn in self.pending.values_mut().filter_map(|r| r.turn.as_mut()) {
                    turn.refused = true;
                }
                json!({"jsonrpc":"2.0","id":id,"result":{"outcome":{"outcome":"cancelled"}}})
            } else {
                json!({"jsonrpc":"2.0","id":id,"error":{"code":-32601,"message":"Method not supported by this client."}})
            };
            let _ = writer.send(response.to_string());
        }
        if msg["params"]["_meta"]["backmux"]["replayed"] == true
            || msg["params"]["replayed"] == true
        {
            return;
        }
        for msg in self.output.messages(msg) {
            if let Some(method) = msg["method"].as_str() {
                self.notification(method, &msg);
            } else if let Some(id) = msg["id"].as_u64() {
                self.answer(id, msg);
            }
        }
    }

    fn answer(&mut self, id: u64, msg: Value) {
        let Some(mut request) = self.pending.remove(&id) else {
            return;
        };
        let result = msg["result"].clone();
        let done = if let Some(error) = msg.get("error") {
            let mut reply = match error["code"].as_i64() {
                Some(-32800) => Reply::new("cancelled", json!({"reason":rpc_message(error)})),
                Some(-31001) => read_only(),
                _ => rpc_failure(error),
            };
            if let Some(turn) = request.turn {
                let answer = turn.answer_data(self.output.masker());
                reply.body["data"]["text"] = answer["text"].clone();
                reply.body["data"]["truncated"] = answer["truncated"].clone();
            }
            Err(reply)
        } else if let Some(turn) = &mut request.turn {
            turn.message_id = result.get("messageId").cloned();
            let Some(value) = turn.progress.on_response(turn.version, result) else {
                let _ = request.tx.send(Packet::Update(msg));
                self.pending.insert(id, request);
                return;
            };
            turn.finish(value, self.output.masker())
        } else {
            let meta = &result["_meta"]["backmux"];
            if matches!(
                request.method.as_str(),
                "initialize" | "session/resume" | "session/load"
            ) {
                self.activities.restore(&meta["activities"]);
            }
            match request.method.as_str() {
                "initialize" => {
                    self.client = meta["clientId"].as_u64();
                    self.controller = meta["role"] == "controller";
                    self.session = meta["sessionId"].clone();
                    self.busy = meta["activeTurns"].as_u64().unwrap_or(0) > 0;
                }
                "session/set_config_option" => self.config.replace(result.get("configOptions")),
                "session/resume" | "session/load" | "session/new" => {
                    self.config.replace_from_result(&result);
                    if let Some(session) = result.get("sessionId") {
                        self.session = session.clone();
                    }
                    if let Some(role) = meta["role"].as_str() {
                        self.controller = role == "controller";
                    }
                }
                "_backmux/take_control" => self.controller = result["role"] == "controller",
                _ => {}
            }
            Ok(result)
        };
        let _ = request.tx.send(Packet::Done(done));
    }

    fn notification(&mut self, method: &str, msg: &Value) {
        let params = &msg["params"];
        if method == "_backmux/event" {
            let event = &params["event"];
            match event["type"].as_str() {
                Some("controller_changed") => {
                    self.controller =
                        self.client.is_some() && self.client == event["controller"].as_u64()
                }
                Some("session_replaced") => {
                    self.session = event["new"].clone();
                    self.activities = Default::default();
                    self.config = Default::default();
                    self.busy = false;
                }
                Some("turn_started") => self.busy = true,
                Some("turn_ended") => self.busy = false,
                _ => {}
            }
        }
        let update = &params["update"];
        let sid = params["sessionId"].as_str().unwrap_or("");
        let child = self.activities.child(sid).is_some();
        if method == "session/update" && (params["sessionId"] == self.session || child) {
            self.activities.observe(sid, update);
            if !child {
                self.config.apply(update);
            }
        }
        if method == "session/update"
            && params["sessionId"] == self.session
            && update["sessionUpdate"] == "state_update"
        {
            self.busy = update["state"] != "idle";
        }
        self.pending.retain(|_, request| {
            let Some(turn) = &mut request.turn else {
                return true;
            };
            if method == "session/update" && params["sessionId"] != turn.session && !child {
                return true;
            }
            if request.tx.send(Packet::Update(msg.clone())).is_err() {
                return false;
            }
            if method == "session/update" && !child {
                turn.answer.update(update, 8 * 1024 * 1024);
                if turn.version == 2 {
                    if let Some(done) = turn.progress.on_update(update) {
                        let _ = request
                            .tx
                            .send(Packet::Done(turn.finish(done, self.output.masker())));
                        return false;
                    }
                }
            }
            true
        });
    }
}

pub(super) fn report_cancel(op: &Operation, sent: bool) {
    if sent {
        op.update(json!({"phase":"cancel_requested"}));
    } else {
        op.update(json!({"phase":"cancel_not_sent","message":"The request ended or another client took control."}));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;

    #[test]
    fn prompt_preserves_progress_and_identifies_the_fragmented_report() {
        let router = Router::default();
        let mut turn = Turn::new(json!("s"), 1);
        for (id, text) in [("1", "Working…"), ("2", "TODO_BLO"), ("2", "CKED help")] {
            turn.answer.update(
                &json!({"sessionUpdate":"agent_message_chunk","messageId":id,"content":{"text":text}}),
                1024,
            );
        }
        let data = turn.answer_data(router.output.masker());
        assert_eq!(data["text"], "Working…TODO_BLOCKED help");
        assert_eq!(data["final_message_start"], "Working…".len());
    }

    #[test]
    fn masked_report_keeps_a_replacement_spanning_the_message_boundary() {
        let masker = SecretMasker::from_pairs([("A", "abcdefgh"), ("B", "12345678")]).unwrap();
        let mut turn = Turn::new(json!("s"), 1);
        for (id, text) in [("1", "abcdefgh … 1234"), ("2", "5678 done")] {
            turn.answer.update(
                &json!({"sessionUpdate":"agent_message_chunk","messageId":id,"content":{"text":text}}),
                1024,
            );
        }
        let data = turn.answer_data(&masker);
        assert_eq!(data["text"], "[secret:A] … [secret:B] done");
        assert_eq!(data["final_message_start"], "[secret:A] … ".len());
    }

    #[test]
    fn provider_error_preserves_partial_answer_without_serializing_rpc_data() {
        let mut router = Router::default();
        let mut turn = Turn::new(json!("s"), 1);
        turn.answer.update(
            &json!({"sessionUpdate":"agent_message_chunk","content":{"text":"partial"}}),
            128,
        );
        let (tx, rx) = mpsc::channel();
        router.pending.insert(
            1,
            Request {
                method: "session/prompt".into(),
                tx,
                turn: Some(Box::new(turn)),
            },
        );
        router.answer(
            1,
            json!({"error":{"code":-32603,"message":"Internal error",
            "data":{"details":"\u{1b}[31mProvider returned HTTP 429.","trace":"private"}}}),
        );
        let Packet::Done(Err(reply)) = rx.recv().unwrap() else {
            panic!()
        };
        assert_eq!(reply.body["error"]["code"], "acp_error");
        assert_eq!(
            reply.body["error"]["message"],
            "Provider returned HTTP 429."
        );
        assert_eq!(reply.body["error"]["rpc_code"], -32603);
        assert_eq!(reply.body["data"]["text"], "partial");
        assert_eq!(reply.body["data"]["truncated"], false);
        assert!(!reply.body.to_string().contains("private"));
    }
}
