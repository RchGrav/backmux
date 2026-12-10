//! Context-efficient MCP tool discovery and scoped passthrough routing.
//!
//! Default discovery mode exposes 5 compact tools (`backmux_catalog`,
//! `backmux_describe`, `backmux_call`, `backmux_msg`, `backmux_delegate`)
//! modeled on `src/cli/help/tasks/index.txt`. Scoped passthrough mode
//! (`--expose s1,s2`) exposes native `tools/list` schemas for only those
//! registered servers.

use std::io::Read;
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use serde_json::{json, Value};

use crate::mcp::msg_tool::backmux_msg_tool_def;
use crate::mcp::registry::McpError;
use crate::mcp::upstream::{UpstreamPool, DEFAULT_CALL_TIMEOUT, MAX_CALL_TIMEOUT};
use crate::vault::mask::SecretMasker;
use crate::vault::Vault;

const BACKMUX_TASKS_CATALOG: &str = "\
Debugging TUI
  look      Inspect a live screen      backmux peek <name> --json
  drive     Send keys / wait for text  backmux send <name> -k Enter | backmux wait <name> --match '<text>'
  test      Start a terminal app       backmux detach --name <name> <cmd>

Orchestrating Agents
  delegate  Launch a subagent          backmux detach --name <name> <harness>
  reply     Send message / check logs  backmux msg <name> \"...\" | backmux peek <name>
  replies   Wait for one unread reply  backmux inbox --wait

Process Management
  job       Start background job       backmux run -d --name <name> <cmd>
  serve     Start a service            backmux server --name <name> <cmd>
  check     Read recent output         backmux logs <name> --tail 30
  cleanup   Stop a process             backmux stop <name>";

/// Returns the 5 compact discovery tool definitions for `tools/list`.
pub fn discovery_tools() -> Vec<Value> {
    vec![
        json!({
            "name": "backmux_catalog",
            "description": "List Backmux tasks, registered MCP servers (with tags), and your session identity.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "tag": { "type": "string", "description": "Optional tag filter for MCP servers." }
                }
            }
        }),
        json!({
            "name": "backmux_describe",
            "description": "Fetch full usage or JSON schema for a Backmux task, an MCP server, or '<server>/<tool>'.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "target": { "type": "string", "description": "Task name, server name, or '<server>/<tool>'." }
                },
                "required": ["target"]
            }
        }),
        json!({
            "name": "backmux_call",
            "description": "Invoke a Backmux CLI command or an upstream '<server>/<tool>' with secret masking.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "target": { "type": "string", "description": "'backmux' or '<server>/<tool>'." },
                    "args": { "type": "array", "items": { "type": "string" }, "description": "CLI args when target is 'backmux'." },
                    "arguments": { "type": "object", "description": "JSON arguments when target is '<server>/<tool>'." }
                },
                "required": ["target"]
            }
        }),
        backmux_msg_tool_def(),
        json!({
            "name": "backmux_delegate",
            "description": "Send a task to another agent or launch a subagent harness and assign work.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "agent": { "type": "string", "description": "Target agent name." },
                    "message": { "type": "string", "description": "Task or message to deliver." },
                    "harness": { "type": "string", "description": "Optional harness to launch first (claude, codex, opencode, agy, gemini)." }
                },
                "required": ["agent", "message"]
            }
        }),
    ]
}

/// Builds native `tools/list` entries for `--expose server1,server2`.
pub fn exposed_tools(
    expose: &[String],
    pool: &mut UpstreamPool,
    vault: Option<&Vault>,
    masker: &SecretMasker,
) -> Result<Vec<Value>, McpError> {
    let mut out = Vec::new();
    for server in expose {
        let tools = pool.list_tools(server, vault, masker)?;
        for mut tool in tools {
            if let Some(orig_name) = tool.get("name").and_then(Value::as_str).map(str::to_string) {
                if let Some(obj) = tool.as_object_mut() {
                    obj.insert("name".to_string(), Value::String(format!("{server}__{orig_name}")));
                }
            }
            out.push(tool);
        }
    }
    Ok(out)
}

/// Renders the compact `backmux_catalog` text.
pub fn render_catalog(session_id: &str, pool: &UpstreamPool, tag_filter: Option<&str>) -> String {
    let mut out = String::new();
    out.push_str(&format!("Session ID: {session_id}\n\n"));
    out.push_str(BACKMUX_TASKS_CATALOG);
    out.push_str("\n\nRegistered MCP Servers\n");

    let servers: Vec<_> = pool
        .registry()
        .list()
        .into_iter()
        .filter(|s| match tag_filter {
            Some(tag) if !tag.is_empty() => s.tags.iter().any(|t| t.eq_ignore_ascii_case(tag)),
            _ => true,
        })
        .collect();

    if servers.is_empty() {
        out.push_str("  (none)\n");
    } else {
        for s in servers {
            let tags = if s.tags.is_empty() {
                String::new()
            } else {
                format!(" [{}]", s.tags.join(", "))
            };
            let desc = if s.description.is_empty() {
                s.command.as_str()
            } else {
                s.description.as_str()
            };
            out.push_str(&format!("  {:<14} {}{}\n", s.name, desc, tags));
        }
    }
    out.push_str("\nUse backmux_describe(target) for full schemas, or backmux_call(target, ...).");
    out
}

/// Handles `backmux_describe(target)`.
pub fn handle_describe(
    target: &str,
    pool: &mut UpstreamPool,
    vault: Option<&Vault>,
    masker: &SecretMasker,
) -> Result<Value, McpError> {
    if let Some((server, tool_name)) = target.split_once('/') {
        let tools = pool.list_tools(server, vault, masker)?;
        let found = tools
            .into_iter()
            .find(|t| t.get("name").and_then(Value::as_str) == Some(tool_name))
            .ok_or_else(|| McpError::NotFound(format!("{server}/{tool_name}")))?;
        return Ok(text_result(&serde_json::to_string_pretty(&found).unwrap_or_default()));
    }

    if pool.registry().get(target).is_some() {
        let tools = pool.list_tools(target, vault, masker)?;
        let payload = json!({ "server": target, "tools": tools });
        return Ok(text_result(&serde_json::to_string_pretty(&payload).unwrap_or_default()));
    }

    let help = describe_backmux_task(target)
        .ok_or_else(|| McpError::NotFound(format!("unknown task or MCP server: {target}")))?;
    Ok(text_result(help))
}

const ALLOWED_BACKMUX_SUBCOMMANDS: &[&str] = &[
    "list", "ps", "info", "inspect", "peek", "logs", "wait", "msg", "inbox", "help", "ports",
    "stats", "resize",
];

fn validate_backmux_call_args(args: &[String]) -> Result<(), McpError> {
    let Some(sub) = args.first().map(String::as_str) else {
        return Err(McpError::InvalidArg(
            "backmux_call requires a subcommand in args".to_string(),
        ));
    };
    if !ALLOWED_BACKMUX_SUBCOMMANDS.contains(&sub) {
        return Err(McpError::InvalidArg(format!(
            "backmux subcommand '{sub}' is not allowed via backmux_call"
        )));
    }
    for arg in args {
        if arg == "--secret" || arg.starts_with("--secret=") {
            return Err(McpError::InvalidArg(
                "--secret is not allowed via backmux_call".to_string(),
            ));
        }
    }
    Ok(())
}

/// Handles `backmux_call(target, args, arguments)`.
#[allow(clippy::too_many_arguments)]
pub fn handle_call(
    target: &str,
    args: &[String],
    arguments: Value,
    backmux_bin: &str,
    session_id: &str,
    pool: &mut UpstreamPool,
    vault: Option<&Vault>,
    masker: &SecretMasker,
) -> Result<Value, McpError> {
    if let Some((server, tool_name)) = target.split_once('/') {
        return pool.call_tool(server, tool_name, arguments, vault, masker);
    }

    if target == "backmux" {
        validate_backmux_call_args(args)?;
        return run_backmux_cli(backmux_bin, args, session_id, masker, DEFAULT_CALL_TIMEOUT);
    }

    Err(McpError::InvalidArg(format!(
        "target must be 'backmux' or '<server>/<tool>', got '{target}'"
    )))
}

/// Handles `backmux_delegate(agent, message, harness)`.
pub fn handle_delegate(
    agent: &str,
    message: &str,
    harness: Option<&str>,
    backmux_bin: &str,
    session_id: &str,
    masker: &SecretMasker,
) -> Result<Value, McpError> {
    if agent.trim().is_empty() || agent.starts_with('-') {
        return Err(McpError::InvalidArg(
            "agent must be non-empty and must not start with '-'".to_string(),
        ));
    }
    if let Some(h) = harness {
        if !h.trim().is_empty() {
            let spec = crate::acp::harnesses::find_harness(h).ok_or_else(|| {
                McpError::InvalidArg(format!(
                    "unknown harness '{h}' (supported: claude, codex, opencode, agy, gemini)"
                ))
            })?;
            let launch_args = vec![
                "detach".to_string(),
                "--name".to_string(),
                agent.to_string(),
                "--".to_string(),
                spec.name.to_string(),
            ];
            let _ = run_backmux_cli(
                backmux_bin,
                &launch_args,
                session_id,
                masker,
                DEFAULT_CALL_TIMEOUT,
            )?;
        }
    }
    let msg_args = vec![
        "msg".to_string(),
        "--".to_string(),
        agent.to_string(),
        message.to_string(),
    ];
    run_backmux_cli(
        backmux_bin,
        &msg_args,
        session_id,
        masker,
        DEFAULT_CALL_TIMEOUT,
    )
}

/// Handles a direct tool call in scoped `--expose` passthrough mode
/// (`<server>__<tool>`).
pub fn handle_exposed_call(
    tool_full_name: &str,
    arguments: Value,
    expose: &[String],
    pool: &mut UpstreamPool,
    vault: Option<&Vault>,
    masker: &SecretMasker,
) -> Result<Value, McpError> {
    let Some((server, tool)) = tool_full_name.split_once("__") else {
        return Err(McpError::NotFound(tool_full_name.to_string()));
    };
    if !expose.iter().any(|s| s == server) {
        return Err(McpError::NotFound(format!(
            "server '{server}' is not exposed in this session"
        )));
    }
    pool.call_tool(server, tool, arguments, vault, masker)
}

fn run_backmux_cli(
    backmux_bin: &str,
    args: &[String],
    session_id: &str,
    masker: &SecretMasker,
    timeout: Duration,
) -> Result<Value, McpError> {
    let mut child = Command::new(backmux_bin)
        .args(args)
        .env("BACKMUX_SESSION_ID", session_id)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| McpError::Io(format!("failed to execute {backmux_bin}: {e}")))?;

    let mut stdout = child.stdout.take();
    let mut stderr = child.stderr.take();
    let out_t = thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(ref mut s) = stdout {
            let _ = s.read_to_end(&mut buf);
        }
        buf
    });
    let err_t = thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(ref mut s) = stderr {
            let _ = s.read_to_end(&mut buf);
        }
        buf
    });

    let deadline = Instant::now() + timeout.min(MAX_CALL_TIMEOUT);
    let status = loop {
        match child.try_wait() {
            Ok(Some(st)) => break st,
            Ok(None) => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    let _ = out_t.join();
                    let _ = err_t.join();
                    return Err(McpError::Io(format!(
                        "{backmux_bin} timed out after {}s",
                        timeout.min(MAX_CALL_TIMEOUT).as_secs()
                    )));
                }
                thread::sleep(Duration::from_millis(20));
            }
            Err(e) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(McpError::Io(format!("wait failed for {backmux_bin}: {e}")));
            }
        }
    };

    let stdout_bytes = out_t.join().unwrap_or_default();
    let stderr_bytes = err_t.join().unwrap_or_default();
    let mut combined = String::new();
    if !stdout_bytes.is_empty() {
        combined.push_str(&String::from_utf8_lossy(&stdout_bytes));
    }
    if !stderr_bytes.is_empty() {
        if !combined.is_empty() && !combined.ends_with('\n') {
            combined.push('\n');
        }
        combined.push_str(&String::from_utf8_lossy(&stderr_bytes));
    }
    let masked = masker.mask_str(&combined);
    let is_error = !status.success();
    Ok(json!({
        "content": [{ "type": "text", "text": masked }],
        "isError": is_error
    }))
}

pub fn text_result(text: &str) -> Value {
    json!({
        "content": [{ "type": "text", "text": text }]
    })
}

fn describe_backmux_task(task: &str) -> Option<&'static str> {
    match task {
        "look" | "peek" => Some("Usage: backmux peek <name> [--json] [--scrollback N]\nInspect a live terminal screen."),
        "drive" | "send" | "wait" => Some("Usage: backmux send <name> [-k Key | text] | backmux wait <name> [--match '<pattern>']\nDrive a terminal process or wait for output."),
        "delegate" | "detach" => Some("Usage: backmux detach --name <agent> <harness|cmd>\nLaunch a background subagent or terminal app."),
        "reply" | "msg" => Some("Usage: backmux msg <agent> \"<message>\"\nSend a message to another agent or parent."),
        "replies" | "inbox" => Some("Usage: backmux inbox [--wait]\nRead or wait for unread agent messages."),
        "job" | "run" => Some("Usage: backmux run -d --name <name> <cmd...>\nStart a background job and inspect exit status via backmux wait."),
        "serve" | "server" => Some("Usage: backmux server --name <name> <cmd...>\nStart a long-running service."),
        "check" | "logs" => Some("Usage: backmux logs <name> [--tail N]\nRead recent process output."),
        "cleanup" | "stop" => Some("Usage: backmux stop <name>\nStop a running process."),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mcp::registry::McpRegistry;

    #[test]
    fn backmux_call_blocks_disallowed_subcommands_and_secret_flag() {
        let mut pool = UpstreamPool::new(McpRegistry::default());
        let masker = SecretMasker::from_pairs(std::iter::empty::<(&str, &str)>()).unwrap();
        let blocked = [
            vec!["secret", "rm", "demo"],
            vec!["secret", "get", "demo"],
            vec!["call", "--secret", "K=demo", "env"],
            vec!["run", "sh", "-c", "id"],
            vec!["detach", "sh"],
            vec!["send", "pane1", "rm -rf /"],
            vec!["end", "pane1"],
            vec!["stop", "pane1"],
            vec!["peek", "--secret=K=demo", "foo"],
        ];
        for case in blocked {
            let args: Vec<String> = case.iter().map(|s| (*s).to_string()).collect();
            let err = handle_call("backmux", &args, json!({}), "backmux", "s1", &mut pool, None, &masker)
                .unwrap_err();
            assert!(matches!(err, McpError::InvalidArg(_)), "expected InvalidArg for {case:?}, got {err:?}");
        }
        assert!(validate_backmux_call_args(&["peek".to_string(), "pane1".to_string()]).is_ok());
    }

    #[test]
    fn backmux_delegate_rejects_unknown_harness() {
        let masker = SecretMasker::from_pairs(std::iter::empty::<(&str, &str)>()).unwrap();
        let err = handle_delegate("worker1", "hi", Some("sh"), "backmux", "s1", &masker).unwrap_err();
        assert!(matches!(err, McpError::InvalidArg(_)));
        let err2 = handle_delegate("worker1", "hi", Some("-o"), "backmux", "s1", &masker).unwrap_err();
        assert!(matches!(err2, McpError::InvalidArg(_)));
    }
}
