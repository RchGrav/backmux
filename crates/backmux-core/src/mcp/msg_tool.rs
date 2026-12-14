//! Compatibility adapters for the two compact message tools.
use serde_json::{json, Value};
use std::time::Duration;

use crate::acp::transport::resolve_backmux_bin;
use crate::api::{native::Runner, CallerSandboxPolicy, Config, Reply, DEFAULT_CALL_TIMEOUT};
use crate::mcp::registry::McpError;
use crate::vault::mask::SecretMasker;

pub(super) fn definition(cfg: &Config, tool: &str, action: &str) -> Value {
    let spec = cfg
        .describe_action(action)
        .expect("Message actions are available in every session");
    json!({"name":tool,"description":spec["description"],"inputSchema":spec["inputSchema"]})
}

pub fn backmux_msg_tool_def() -> Value {
    definition(&Config::default(), "backmux_msg", "message.send")
}

pub(super) fn content(reply: Reply) -> Result<Value, McpError> {
    let body = reply.body;
    let data = &body["data"];
    let mut content = Vec::new();
    let mut push = |text: String| content.push(json!({"type":"text","text":text}));
    if let Some(id) = data["broker"].as_str() {
        if data["pane"]["opened"] == true {
            push(format!("Opened an interface pane for broker {id}."));
        } else {
            let detail = data["pane"]["error"]["message"]
                .as_str()
                .unwrap_or("")
                .trim();
            push(format!(
                "Broker {id} started without a pane. Use /resume {id}. {detail}"
            ));
        }
    }
    let failed = body["status"] != "ok";
    if failed {
        let message = body["error"]["message"]
            .as_str()
            .unwrap_or("Message delivery failed.")
            .trim();
        let note = body["next"]["note"].as_str().unwrap_or("");
        let detail = format!("{note} {message}").trim().to_string();
        if body["error"]["code"] == "command_error" {
            return Err(McpError::Io(detail));
        }
        push(detail);
    } else {
        push(data["delivery"].to_string());
    }
    Ok(json!({"content":content,"isError":failed}))
}

pub(super) fn invoke(
    action: &str,
    args: &Value,
    backmux_bin: &str,
    session_id: &str,
    masker: &SecretMasker,
    caller_sandbox: &CallerSandboxPolicy,
    timeout: Duration,
) -> Result<Value, McpError> {
    let config = Config {
        session_id: session_id.to_owned(),
        backmux_bin: resolve_backmux_bin(Some(backmux_bin), None)
            .unwrap_or_else(|| backmux_bin.to_owned()),
        caller_sandbox: caller_sandbox.clone(),
        ..Default::default()
    };
    let mut runner = Runner::new(&config, Some(masker));
    runner.timeout = timeout;
    content(runner.delivery(action, args)?)
}

/// Handles `tools/call` for `backmux_msg`.
pub fn handle_msg(
    arguments: &Value,
    backmux_bin: &str,
    session_id: &str,
    masker: &SecretMasker,
    caller_sandbox: &CallerSandboxPolicy,
) -> Result<Value, McpError> {
    invoke(
        "message.send",
        arguments,
        backmux_bin,
        session_id,
        masker,
        caller_sandbox,
        DEFAULT_CALL_TIMEOUT,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::os::unix::fs::PermissionsExt;

    use rand::rngs::OsRng;
    use rand::RngCore;

    fn make_mock_backmux(tag: &str, body: &str) -> std::path::PathBuf {
        let mut r = [0u8; 8];
        OsRng.fill_bytes(&mut r);
        let dir = std::env::temp_dir().join(format!(
            "bm-mcp-msg-{tag}-{}-{:016x}",
            std::process::id(),
            u64::from_le_bytes(r)
        ));
        fs::create_dir_all(&dir).unwrap();
        let script = dir.join("mock-backmux");
        fs::write(&script, format!("#!/bin/sh\n{body}\n")).unwrap();
        fs::set_permissions(&script, fs::Permissions::from_mode(0o700)).unwrap();
        script
    }

    #[test]
    fn rejects_from_and_as_and_enforces_session_identity() {
        let masker = SecretMasker::from_pairs(std::iter::empty::<(&str, &str)>()).unwrap();
        let none = CallerSandboxPolicy::default();
        assert!(matches!(
            handle_msg(
                &json!({"target": "bob", "text": "hi", "from": "spoof"}),
                "backmux",
                "s1",
                &masker,
                &none
            ),
            Err(McpError::InvalidArg(_))
        ));
        assert!(matches!(
            handle_msg(
                &json!({"target": "bob", "text": "hi", "as": "spoof"}),
                "backmux",
                "s1",
                &masker,
                &none
            ),
            Err(McpError::InvalidArg(_))
        ));
        assert!(matches!(
            handle_msg(
                &json!({"target": "--help", "text": "hi"}),
                "backmux",
                "s1",
                &masker,
                &none
            ),
            Err(McpError::InvalidArg(_))
        ));

        let sent_bin = make_mock_backmux(
            "sent",
            r#"
if [ "$1" != "msg" ] || [ "$2" != "--as" ] || [ "$3" != "a0123456789b" ] || [ "$4" != "peer" ] || [ "$5" != "--stdin" ] || [ "$#" != 5 ] || [ "$BACKMUX_ID" != "$3" ] || [ "$(cat)" != "hello world" ]; then
  echo "bad args: $*" >&2
  exit 2
fi
printf 'a1b2c3\n'
"#,
        );
        let res = handle_msg(
            &json!({"target": "peer", "text": "hello world"}),
            sent_bin.to_str().unwrap(),
            "a0123456789b",
            &masker,
            &none,
        )
        .unwrap();
        assert_eq!(res["isError"], false);
        let parsed: Value =
            serde_json::from_str(res["content"][0]["text"].as_str().unwrap()).unwrap();
        assert_eq!(parsed, json!({"id": "a1b2c3", "status": "sent"}));
        let _ = fs::remove_dir_all(sent_bin.parent().unwrap());

        let queued_bin = make_mock_backmux(
            "queued",
            r#"
printf 'd4e5f6\n'
printf 'backmux: queued for peer (position 3)\n' >&2
"#,
        );
        let res_q = handle_msg(
            &json!({"target": "peer", "text": "later"}),
            queued_bin.to_str().unwrap(),
            "a0123456789b",
            &masker,
            &none,
        )
        .unwrap();
        assert_eq!(res_q["isError"], false);
        let parsed_q: Value =
            serde_json::from_str(res_q["content"][0]["text"].as_str().unwrap()).unwrap();
        assert_eq!(
            parsed_q,
            json!({"id": "d4e5f6", "status": "queued", "position": 3})
        );
        let _ = fs::remove_dir_all(queued_bin.parent().unwrap());

        let full_bin = make_mock_backmux(
            "full",
            r#"
printf 'backmux: peer: message queue full (64 messages)\n' >&2
exit 1
"#,
        );
        let res_f = handle_msg(
            &json!({"target": "peer", "text": "overflow"}),
            full_bin.to_str().unwrap(),
            "a0123456789b",
            &masker,
            &none,
        )
        .unwrap();
        assert_eq!(res_f["isError"], true);
        assert!(res_f["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains("64 messages"));
        let _ = fs::remove_dir_all(full_bin.parent().unwrap());
    }

    #[test]
    fn timeout_returns_promptly_when_grandchild_holds_pipes() {
        let masker = SecretMasker::from_pairs(std::iter::empty::<(&str, &str)>()).unwrap();
        let none = CallerSandboxPolicy::default();
        let hang_bin =
            make_mock_backmux("grandchild-hang", "echo abc123\nsleep 45 &\nexec sleep 100");
        let t0 = std::time::Instant::now();
        let err = invoke(
            "message.send",
            &json!({"target": "bob", "text": "hi"}),
            hang_bin.to_str().unwrap(),
            "default",
            &masker,
            &none,
            Duration::from_millis(500),
        )
        .unwrap_err();
        let elapsed = t0.elapsed();
        let _ = fs::remove_dir_all(hang_bin.parent().unwrap());
        assert!(
            matches!(err, McpError::Io(ref m) if m.contains("timed out")),
            "{err:?}"
        );
        assert!(
            elapsed < Duration::from_secs(2),
            "timeout stretched to {elapsed:?}"
        );
    }
}
