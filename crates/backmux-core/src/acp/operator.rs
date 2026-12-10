//! Operator-agent role and turn-1 startup context primer for ACP brokers.
//!
//! When an ACP broker runs for `backmux interface` (`--role operator`), it
//! exports `BACKMUX_ROLE=operator` to the agent and its `backmux mcp` server,
//! and prepends a compact ~160-token context block to the first `session/prompt`
//! sent to the agent in a new session. The primer is sent only to the agent and
//! is never recorded in the user-visible event log or UI transcript.

use serde_json::{json, Value};

use crate::acp::server_state::BrokerState;

pub const OPERATOR_ROLE: &str = "operator";

impl BrokerState {
    pub(crate) fn configure_operator(
        &mut self,
        role: Option<String>,
        cwd: String,
        is_new_session: bool,
    ) {
        self.operator_primer_pending = is_new_session && is_operator_role(role.as_deref());
        self.role = role;
        self.cwd = cwd;
    }

    pub(crate) fn prepare_agent_forward(&self, method: &str, val: &Value) -> (Value, bool) {
        if method == "session/prompt" && self.operator_primer_pending {
            let name = resolve_self_name(&self.broker_id);
            (prepend_operator_primer(val, &name, &self.cwd), true)
        } else {
            (val.clone(), false)
        }
    }
}

/// Returns `true` when `role` selects the user-facing operator agent role.
pub fn is_operator_role(role: Option<&str>) -> bool {
    role == Some(OPERATOR_ROLE)
}

/// Resolves the agent's Backmux name from `BACKMUX_NAME`, falling back to `broker_id`.
pub fn resolve_self_name(broker_id: &str) -> String {
    std::env::var("BACKMUX_NAME")
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| broker_id.to_string())
}

/// Builds the compact (~160-token) operator context primer for turn 1.
pub fn build_operator_primer(self_name: &str, cwd: &str) -> String {
    format!(
        "[Backmux operator context]\n\
         Role: user-facing operator agent in Backmux (self: {self_name}, cwd: {cwd}).\n\
         Model: every terminal or service is a named Backmux record; visible panes live in windows/quads on the active workspace; people and agents talk via backmux msg.\n\
         MCP tools: backmux_catalog (list tasks/servers), backmux_describe (usage/schema), backmux_call (run Backmux/MCP), backmux_msg (message panes/people).\n\
         Open a visible pane: backmux open [--name N] <cmd...> (or backmux open <record>).\n\
         1-shot help map:\n\
         - Panes, layouts, recovery: backmux help open | panes | swap | layout\n\
         - Launch, sandbox, policies, secrets: backmux help launch | acp | secret\n\
         - Inspect/drive terminals, logs, recordings: backmux help agents | peek | send | manager\n\
         - Messaging & linked/remote machines: backmux help msg | remote"
    )
}

/// Returns a clone of a `session/prompt` JSON-RPC message with the operator
/// context text block prepended to `params.prompt`.
pub fn prepend_operator_primer(msg: &Value, self_name: &str, cwd: &str) -> Value {
    let mut out = msg.clone();
    if let Some(arr) = out
        .get_mut("params")
        .and_then(|p| p.get_mut("prompt"))
        .and_then(Value::as_array_mut)
    {
        arr.insert(
            0,
            json!({
                "type": "text",
                "text": build_operator_primer(self_name, cwd)
            }),
        );
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn primer_contains_identity_cwd_and_help_map() {
        let text = build_operator_primer("op-1", "/work/app");
        assert!(text.starts_with("[Backmux operator context]\n"));
        assert!(text.contains("(self: op-1, cwd: /work/app)"));
        assert!(text.contains("backmux open [--name N] <cmd...>"));
        assert!(text.contains("backmux help open | panes | swap | layout"));
        assert!(text.contains("backmux help msg | remote"));
    }

    #[test]
    fn prepend_leaves_original_message_untouched() {
        let orig = json!({
            "jsonrpc": "2.0",
            "id": 3,
            "method": "session/prompt",
            "params": {
                "sessionId": "s1",
                "prompt": [{"type": "text", "text": "hello"}]
            }
        });
        let sent = prepend_operator_primer(&orig, "op-1", "/tmp");
        assert_eq!(orig["params"]["prompt"].as_array().unwrap().len(), 1);
        let blocks = sent["params"]["prompt"].as_array().unwrap();
        assert_eq!(blocks.len(), 2);
        assert!(blocks[0]["text"]
            .as_str()
            .unwrap()
            .starts_with("[Backmux operator context]\n"));
        assert_eq!(blocks[1]["text"], "hello");
    }
}
