//! Operator-agent role and turn-1 startup context primer for ACP brokers.
//!
//! When an ACP broker runs with `--role operator` (such as for `backmux
//! interface`), it exports `BACKMUX_ROLE=operator` to the agent and its
//! `backmux mcp` server, and prepends a compact operator context block to the
//! first `session/prompt` of a new session (whether from a UI client or from
//! `backmux msg`). The primer is sent only to the agent and is never recorded
//! in the user-visible event log or UI transcript.

use serde_json::{json, Value};

use crate::acp::client::AcpError;
use crate::acp::protocol::{backmux_mcp_server_config_with_role, inject_backmux_mcp_server};
use crate::acp::server_pre_init::recipient_label_in;
use crate::acp::server_state::BrokerState;

pub const OPERATOR_ROLE: &str = "operator";

/// Validates an optional `--role` value. Only `"operator"` is supported.
pub fn validate_role(role: Option<&str>) -> Result<(), AcpError> {
    match role {
        None => Ok(()),
        Some(OPERATOR_ROLE) => Ok(()),
        Some(other) => Err(AcpError::Protocol(format!(
            "unknown ACP role '{other}' (supported: {OPERATOR_ROLE})"
        ))),
    }
}

/// Returns `true` when `role` selects the user-facing operator agent role.
pub fn is_operator_role(role: Option<&str>) -> bool {
    role == Some(OPERATOR_ROLE)
}

/// Formats the agent location clause for the operator primer without claiming
/// a local working directory on a remote `--host` broker.
pub fn format_operator_location(host: Option<&str>, cwd: Option<&str>) -> String {
    match (host.filter(|s| !s.is_empty()), cwd.filter(|s| !s.is_empty())) {
        (Some(h), Some(dir)) => format!("host: {h}, cwd: {dir}"),
        (Some(h), None) => format!("host: {h}"),
        (None, Some(dir)) => format!("cwd: {dir}"),
        (None, None) => "cwd: .".to_string(),
    }
}

/// Builds the compact operator context primer for turn 1 of a new session.
pub fn build_operator_primer(self_name: &str, location: &str) -> String {
    format!(
        "[Backmux operator context]\n\
         Role: user-facing operator agent in Backmux (self: {self_name}, {location}). You support the user directly: configure workflows, policies, and secrets, orchestrate development subagents in visible panes (`backmux open`), and solve system tasks.\n\
         Access & permissions: work freely without asking inside your active sandbox or workspace (Backmux commands, MCP tools, messaging, visible panes, and standard tools). If a task needs host or Backmux access outside your sandbox, explain what is needed and ask the user to grant temporary unrestricted access with `/permissions system` (it restarts you between turns and returns to the saved default on next launch).\n\
         Model: every terminal process or service is a named process record; visible panes live in windows and quads of the active terminal; people and agents communicate with backmux msg.\n\
         MCP tools: backmux_catalog (list tasks and servers), backmux_describe (usage and schema), backmux_call (run the 13 allowed read/inspect/message subcommands: list, ps, info, inspect, peek, logs, wait, msg, inbox, help, ports, stats, resize, or <server>/<tool>), backmux_msg (message as this session), backmux_delegate (launch a subagent or assign work).\n\
         Shell CLI (for commands outside backmux_call): open a visible pane for observability and user interaction with `backmux open [--name N] [--cwd DIR] [--] <cmd...>` or `backmux open <target>`; also `swap`, `layout`, `run`, `detach`, `server`, `send`, `end`, `stop`, `acp`, `remote`, `secret`, `manager`.\n\
         Help index: run `backmux help all` (or `backmux_call` with `help` and `all`) to list every command and guide, and `backmux help <topic>` for full details:\n\
         - Panes, layouts, recovery: open | panes | swap | layout\n\
         - Launch, sandbox, policies, secrets: launch | acp | secret\n\
         - Inspect and drive terminals, logs, recordings: agents | peek | send | manager\n\
         - Messaging and linked/remote machines: msg | messaging | remote"
    )
}

/// Returns a clone of a `session/prompt` JSON-RPC message with the operator
/// context text block prepended to `params.prompt`.
pub fn prepend_operator_primer(msg: &Value, self_name: &str, location: &str) -> Value {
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
                "text": build_operator_primer(self_name, location)
            }),
        );
    }
    out
}

/// Rewrites one client-to-agent JSON-RPC line in stdio broker mode: injects
/// `backmux mcp --session <id>` (with `BACKMUX_ROLE` when set) on session setup
/// and prepends the operator primer once on the first `session/prompt` of a new
/// session.
pub(crate) fn rewrite_stdio_client_line(
    line: &str,
    backmux_bin: Option<&str>,
    session_id: Option<&str>,
    role: Option<&str>,
    location: &str,
    primer_pending: &mut bool,
) -> String {
    let stripped = line.trim_end_matches(['\r', '\n']);
    let trimmed = stripped.trim();
    if trimmed.is_empty() {
        return stripped.to_string();
    }
    let Ok(mut val) = serde_json::from_str::<Value>(trimmed) else {
        return stripped.to_string();
    };
    let method = val.get("method").and_then(Value::as_str).unwrap_or("");
    let mut changed = false;
    if matches!(method, "session/new" | "session/load" | "session/resume") {
        *primer_pending = method == "session/new" && is_operator_role(role);
        if let (Some(bin), Some(sid)) = (backmux_bin.filter(|b| !b.is_empty()), session_id) {
            if let Some(params) = val.get_mut("params") {
                let cfg = backmux_mcp_server_config_with_role(bin, sid, role);
                inject_backmux_mcp_server(params, &cfg);
                changed = true;
            }
        }
    } else if method == "session/prompt" && *primer_pending {
        let name = std::env::var("BACKMUX_NAME")
            .ok()
            .filter(|s| !s.trim().is_empty())
            .or_else(|| session_id.map(str::to_string))
            .unwrap_or_else(|| "operator".to_string());
        val = prepend_operator_primer(&val, &name, location);
        *primer_pending = false;
        changed = true;
    }
    if changed {
        serde_json::to_string(&val).unwrap_or_else(|_| trimmed.to_string())
    } else {
        trimmed.to_string()
    }
}

impl BrokerState {
    pub(crate) fn configure_operator(
        &mut self,
        role: Option<String>,
        location: String,
        is_new_session: bool,
    ) {
        self.operator_primer_pending = is_new_session && is_operator_role(role.as_deref());
        self.role = role;
        self.cwd = location;
    }

    pub(crate) fn reset_operator_primer(&mut self) {
        self.operator_primer_pending = is_operator_role(self.role.as_deref());
    }

    pub(crate) fn prepare_agent_forward(&self, method: &str, val: &Value) -> (Value, bool) {
        if method == "session/prompt" && self.operator_primer_pending {
            let name = recipient_label_in(&self.store_dir, &self.broker_id);
            (prepend_operator_primer(val, &name, &self.cwd), true)
        } else {
            (val.clone(), false)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn primer_lists_all_five_mcp_tools_and_shell_vs_call_split() {
        let loc = format_operator_location(None, Some("/work/app"));
        let text = build_operator_primer("op-1", &loc);
        assert!(text.starts_with("[Backmux operator context]\n"));
        assert!(text.contains("(self: op-1, cwd: /work/app)"));
        for tool in [
            "backmux_catalog",
            "backmux_describe",
            "backmux_call",
            "backmux_msg",
            "backmux_delegate",
        ] {
            assert!(text.contains(tool), "missing {tool}");
        }
        assert!(text.contains("backmux open [--name N]"));
        assert!(text.contains("active terminal"));
        assert!(!text.contains("active workspace"));
        assert_eq!(format_operator_location(Some("pi"), None), "host: pi");
        assert_eq!(
            format_operator_location(Some("pi"), Some("/srv")),
            "host: pi, cwd: /srv"
        );
    }

    #[test]
    fn validate_role_accepts_only_operator_or_none() {
        assert!(validate_role(None).is_ok());
        assert!(validate_role(Some("operator")).is_ok());
        assert!(validate_role(Some("worker")).is_err());
        assert!(validate_role(Some("")).is_err());
    }

    #[test]
    fn stdio_rewrite_injects_primer_once_on_new_session_only() {
        let mut pending = true;
        let new_req = r#"{"jsonrpc":"2.0","id":1,"method":"session/new","params":{"cwd":"/tmp","mcpServers":[]}}"#;
        let out_new = rewrite_stdio_client_line(
            new_req,
            Some("/usr/bin/backmux"),
            Some("id1"),
            Some("operator"),
            "cwd: /tmp",
            &mut pending,
        );
        let parsed_new: Value = serde_json::from_str(&out_new).unwrap();
        assert_eq!(
            parsed_new["params"]["mcpServers"][0]["env"][0],
            json!({"name": "BACKMUX_ROLE", "value": "operator"})
        );
        assert!(pending);

        let p1 = r#"{"jsonrpc":"2.0","id":2,"method":"session/prompt","params":{"sessionId":"s1","prompt":[{"type":"text","text":"first"}]}}"#;
        let out_p1 = rewrite_stdio_client_line(p1, None, Some("id1"), Some("operator"), "cwd: /tmp", &mut pending);
        let v1: Value = serde_json::from_str(&out_p1).unwrap();
        assert_eq!(v1["params"]["prompt"].as_array().unwrap().len(), 2);
        assert!(!pending);

        let p2 = r#"{"jsonrpc":"2.0","id":3,"method":"session/prompt","params":{"sessionId":"s1","prompt":[{"type":"text","text":"second"}]}}"#;
        let out_p2 = rewrite_stdio_client_line(p2, None, Some("id1"), Some("operator"), "cwd: /tmp", &mut pending);
        let v2: Value = serde_json::from_str(&out_p2).unwrap();
        assert_eq!(v2["params"]["prompt"].as_array().unwrap().len(), 1);
    }
}
