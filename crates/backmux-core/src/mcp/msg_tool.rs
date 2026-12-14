//! MCP `backmux_msg` tool: sends a message using the MCP server's bound
//! `--session <broker_id>` identity, never accepting caller-supplied `from`/`as`.

#[cfg(unix)]
use std::os::unix::process::CommandExt;
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::thread;
use std::time::Duration;

use serde_json::{json, Value};

use crate::acp::transport::resolve_backmux_bin;
use crate::mcp::bridge::CallerSandboxPolicy;
use crate::mcp::registry::McpError;
use crate::mcp::upstream::{DEFAULT_CALL_TIMEOUT, MAX_CALL_TIMEOUT};
use crate::vault::mask::SecretMasker;

/// Returns the MCP `tools/list` definition for `backmux_msg`.
pub fn backmux_msg_tool_def() -> Value {
    json!({
        "name": "backmux_msg",
        "description": "Send a message to another Backmux process, ACP agent, or inbox using this session's identity.",
        "inputSchema": {
            "type": "object",
            "properties": {
                "target": {
                    "type": "string",
                    "description": "Use :user for the user's Backmux chat, or supply a process name, Backmux ID, or inbox."
                },
                "text": {
                    "type": "string",
                    "description": "Message text to deliver."
                }
            },
            "required": ["target", "text"],
            "additionalProperties": false
        }
    })
}

/// Parses `backmux msg` stdout (6-hex delivery ID) and stderr (`queued ... (position N...)`)
/// into `{id?, status: "sent" | "queued", position?}`.
pub(crate) fn parse_msg_output(stdout: &str, stderr: &str) -> Value {
    let id = stdout
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .map(str::to_string);
    let position = parse_queued_position(stderr);
    let mut out = if stderr.contains("delivered to inbox") {
        let note = stderr
            .lines()
            .find(|l| l.contains("delivered to inbox"))
            .map(str::trim)
            .unwrap_or("delivered to inbox (target pane is not an agent harness)");
        json!({"status": "inbox", "note": note})
    } else if let Some(pos) = position {
        json!({"status": "queued", "position": pos})
    } else if stderr.contains("queued for ") {
        json!({"status": "queued"})
    } else {
        json!({"status": "sent"})
    };
    if let Some(id_val) = id {
        out["id"] = json!(id_val);
    }
    out
}

fn parse_queued_position(stderr: &str) -> Option<u64> {
    let idx = stderr.find("(position ")?;
    let rest = &stderr[idx + "(position ".len()..];
    let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
    if digits.is_empty() {
        return None;
    }
    digits.parse::<u64>().ok()
}

/// Handles `tools/call` for `backmux_msg`.
pub fn handle_msg(
    arguments: &Value,
    backmux_bin: &str,
    session_id: &str,
    masker: &SecretMasker,
    caller_sandbox: &CallerSandboxPolicy,
) -> Result<Value, McpError> {
    handle_msg_with_timeout(
        arguments,
        backmux_bin,
        session_id,
        masker,
        caller_sandbox,
        DEFAULT_CALL_TIMEOUT.min(MAX_CALL_TIMEOUT),
    )
}

fn handle_msg_with_timeout(
    arguments: &Value,
    backmux_bin: &str,
    session_id: &str,
    masker: &SecretMasker,
    caller_sandbox: &CallerSandboxPolicy,
    timeout: Duration,
) -> Result<Value, McpError> {
    let Some(obj) = arguments.as_object() else {
        return Err(McpError::InvalidArg("arguments must be a JSON object".to_string()));
    };
    if obj.contains_key("from") || obj.contains_key("as") {
        return Err(McpError::InvalidArg(
            "backmux_msg does not accept 'from' or 'as'; sender identity is bound to --session"
                .to_string(),
        ));
    }
    let target = obj
        .get("target")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| McpError::InvalidArg("missing non-empty 'target'".to_string()))?;
    if target.starts_with('-') {
        return Err(McpError::InvalidArg(
            "'target' must not start with '-'".to_string(),
        ));
    }
    if caller_sandbox.sandboxed && !caller_sandbox.operator && target.contains('@') {
        return Err(McpError::InvalidArg(
            "linked remote targets (name@machine) are not allowed via the sandboxed MCP bridge"
                .to_string(),
        ));
    }
    let text = obj
        .get("text")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| McpError::InvalidArg("missing non-empty 'text'".to_string()))?;

    let resolved_bin =
        resolve_backmux_bin(Some(backmux_bin), None).unwrap_or_else(|| backmux_bin.to_string());
    let mut args = vec!["msg".to_string()];
    let bound_session = !session_id.is_empty() && session_id != "default";
    if bound_session {
        args.push("--as".to_string());
        args.push(session_id.to_string());
    }
    args.push(target.to_string());
    args.push("--".to_string());
    args.push(text.to_string());

    let mut cmd = Command::new(&resolved_bin);
    cmd.args(&args)
        .env("BACKMUX_SESSION_ID", session_id)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if bound_session {
        cmd.env("BACKMUX_ID", session_id);
    }
    if caller_sandbox.sandboxed {
        cmd.env("BACKMUX_BRIDGE_SAFE_MSG", "1");
    }
    #[cfg(unix)]
    unsafe {
        cmd.pre_exec(|| {
            if libc::setpgid(0, 0) != 0 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }

    let child = cmd
        .spawn()
        .map_err(|e| McpError::Io(format!("failed to execute {resolved_bin}: {e}")))?;

    let child_pid = child.id();
    let (done_tx, done_rx) = mpsc::sync_channel(1);
    let waiter = thread::spawn(move || {
        let _ = done_tx.send(child.wait_with_output());
    });

    let output = match done_rx.recv_timeout(timeout) {
        Ok(Ok(out)) => {
            let _ = waiter.join();
            out
        }
        Ok(Err(e)) => {
            let _ = waiter.join();
            return Err(McpError::Io(format!("wait failed for {resolved_bin}: {e}")));
        }
        Err(mpsc::RecvTimeoutError::Timeout) => {
            #[cfg(unix)]
            unsafe {
                // Kill the entire process group so grandchildren holding stdout/stderr
                // pipes cannot block teardown past the timeout deadline.
                libc::kill(-(child_pid as libc::pid_t), libc::SIGKILL);
                libc::kill(child_pid as libc::pid_t, libc::SIGKILL);
            }
            // Wait briefly for the waiter thread to finish reaping; if a grandchild
            // escaped process groups (setsid), detach instead of hanging past timeout.
            if done_rx.recv_timeout(Duration::from_millis(200)).is_ok() {
                let _ = waiter.join();
            }
            return Err(McpError::Io(format!(
                "{resolved_bin} msg timed out after {}s",
                timeout.as_secs()
            )));
        }
        Err(mpsc::RecvTimeoutError::Disconnected) => {
            let _ = waiter.join();
            return Err(McpError::Io(format!("wait failed for {resolved_bin}")));
        }
    };

    let status = output.status;
    let stdout_str = String::from_utf8_lossy(&output.stdout).into_owned();
    let stderr_str = String::from_utf8_lossy(&output.stderr).into_owned();

    if !status.success() {
        let mut err_text = stderr_str.trim().to_string();
        if err_text.is_empty() {
            err_text = stdout_str.trim().to_string();
        }
        if err_text.is_empty() {
            err_text = format!("backmux msg exited with status {}", status.code().unwrap_or(1));
        }
        let masked = masker.mask_str(&err_text);
        return Ok(json!({
            "content": [{ "type": "text", "text": masked }],
            "isError": true
        }));
    }

    let result_json = parse_msg_output(&stdout_str, &stderr_str);
    let masked = masker.mask_str(&result_json.to_string());
    Ok(json!({
        "content": [{ "type": "text", "text": masked }],
        "isError": false
    }))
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
            handle_msg(&json!({"target": "bob", "text": "hi", "from": "spoof"}), "backmux", "s1", &masker, &none),
            Err(McpError::InvalidArg(_))
        ));
        assert!(matches!(
            handle_msg(&json!({"target": "bob", "text": "hi", "as": "spoof"}), "backmux", "s1", &masker, &none),
            Err(McpError::InvalidArg(_))
        ));
        assert!(matches!(
            handle_msg(&json!({"target": "--help", "text": "hi"}), "backmux", "s1", &masker, &none),
            Err(McpError::InvalidArg(_))
        ));

        let sent_bin = make_mock_backmux(
            "sent",
            r#"
if [ "$1" != "msg" ] || [ "$2" != "--as" ] || [ "$3" != "a0123456789b" ] || [ "$4" != "peer" ] || [ "$5" != "--" ] || [ "$6" != "hello world" ]; then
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
        let parsed: Value = serde_json::from_str(res["content"][0]["text"].as_str().unwrap()).unwrap();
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
        let parsed_q: Value = serde_json::from_str(res_q["content"][0]["text"].as_str().unwrap()).unwrap();
        assert_eq!(parsed_q, json!({"id": "d4e5f6", "status": "queued", "position": 3}));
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
        assert!(res_f["content"][0]["text"].as_str().unwrap().contains("64 messages"));
        let _ = fs::remove_dir_all(full_bin.parent().unwrap());
    }

    #[test]
    fn timeout_returns_promptly_when_grandchild_holds_pipes() {
        let masker = SecretMasker::from_pairs(std::iter::empty::<(&str, &str)>()).unwrap();
        let none = CallerSandboxPolicy::default();
        let hang_bin = make_mock_backmux(
            "grandchild-hang",
            "echo abc123\nsleep 45 &\nexec sleep 100",
        );
        let t0 = std::time::Instant::now();
        let err = handle_msg_with_timeout(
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
        assert!(matches!(err, McpError::Io(ref m) if m.contains("timed out")), "{err:?}");
        assert!(elapsed < Duration::from_secs(2), "timeout stretched to {elapsed:?}");
    }
}
