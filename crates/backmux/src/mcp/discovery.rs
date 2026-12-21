//! Context-efficient MCP tool discovery and scoped passthrough routing.
//!
//! Default discovery mode exposes compact tools (`backmux_catalog`,
//! `backmux_describe`, `backmux_call`, `backmux_msg`, `backmux_delegate`, `screenshot`)
//! modeled on `src/cli/help/tasks/index.txt`. Scoped passthrough mode
//! (`--expose s1,s2`) exposes native `tools/list` schemas for only those
//! registered servers.

use serde_json::{json, Value};

use crate::api::CallerScope;
use crate::mcp::msg_tool;
use crate::mcp::registry::McpError;
use crate::mcp::upstream::{UpstreamPool, DEFAULT_CALL_TIMEOUT};
use crate::vault::mask::SecretMasker;
use crate::vault::Vault;

const BACKMUX_TASKS_CATALOG: &str = "\
Tasks: look drive test assist delegate reply replies job serve check cleanup
Tools: backmux_msg backmux_delegate screenshot
Use backmux_call with target backmux and either action and arguments or args.";

/// Returns the compact discovery tool definitions for `tools/list`.
pub fn discovery_tools() -> Vec<Value> {
    tools_for(&crate::api::Config::default())
}

pub(super) fn tools_for(config: &crate::api::Config) -> Vec<Value> {
    let mut tools = vec![
        json!({
            "name": "backmux_catalog",
            "description": "Search available actions with query or list a group. Omit both for tasks, session identity and registered servers.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "query":{"type":"string","minLength":1,"maxLength":256,"description":"Match all words in the group, name, description or input field names."},
                    "group":{"type":"string"}, "machine":{"type":"string","description":"Registered machine name."},
                    "tag": { "type": "string", "description": "Optional tag filter for MCP servers." }
                }
            }
        }),
        json!({
            "name": "backmux_describe",
            "description": "Select a server by name for its instructions and tools. Get one tool schema with server/tool, or describe a Backmux task or action.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "action":{"type":"string"},
                    "target": { "type": "string", "description": "Task name, server name, '<server>/<tool>', or 'backmux' (default when action is given)." }
                }
            }
        }),
        json!({
            "name": "backmux_call",
            "description": "Run a Backmux action with arguments, a native command with args or an upstream '<server>/<tool>' with arguments. target defaults to 'backmux' when action or args is given.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "target": { "type": "string", "description": "'backmux' (default when action or args is given) or '<server>/<tool>'." },
                    "action":{"type":"string"},
                    "background":{"type":"boolean","description":"Run a command or prompt as a connection-local operation."},
                    "args": { "type": "array", "items": { "type": "string" }, "description": "CLI args for Backmux." },
                    "arguments": { "type": "object", "description": "Arguments for a typed action or an upstream tool." }
                },
                "additionalProperties": false
            }
        }),
        msg_tool::definition(config, "backmux_msg", "message.send"),
        msg_tool::definition(config, "backmux_delegate", "agent.delegate"),
    ];
    if let Ok(spec) = config.describe_action("screenshot") {
        tools.push(json!({"name":"screenshot","description":spec["description"],"inputSchema":spec["inputSchema"]}));
    }
    tools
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
                    obj.insert(
                        "name".to_string(),
                        Value::String(format!("{server}__{orig_name}")),
                    );
                }
            }
            out.push(tool);
        }
    }
    Ok(out)
}

/// Returns the compact discovery instructions for MCP `initialize`,
/// appending a task-scoped banner when `BACKMUX_TODO_ID` or `BACKMUX_PARENT` is set.
pub fn initialize_instructions() -> String {
    let mut text = format!(
        "{}\n\nUse backmux_catalog without arguments for the server index. Select a server with backmux_describe for its instructions and tools. Search actions with query. Start with access.self for project and participant identity. Call known actions directly with backmux_call. A process can keep running after its pane detaches.",
        crate::util::system_prompt::mcp_prefix(&crate::util::system_prompt::BACKMUX_SYSTEM_PREFIX)
    );
    if let Some(banner) = crate::mcp::task_context::mcp_banner_from_env() {
        text.push_str("\n\n");
        text.push_str(&banner);
    }
    text
}

/// Renders the compact `backmux_catalog` text.
pub fn render_catalog(session_id: &str, pool: &UpstreamPool, tag_filter: Option<&str>) -> String {
    let mut out = String::new();
    out.push_str(&format!("Session ID: {session_id}\n"));
    if let Some(banner) = crate::mcp::task_context::mcp_banner_from_env() {
        out.push_str(&banner);
        out.push('\n');
    }
    out.push('\n');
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
            out.push_str(&format!("  {} — {}\n", s.name, s.purpose()));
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
        let mut found = tools
            .into_iter()
            .find(|t| t.get("name").and_then(Value::as_str) == Some(tool_name))
            .ok_or_else(|| McpError::NotFound(format!("{server}/{tool_name}")))?;
        if let Some(text) = pool.instructions(server, vault, masker)? {
            found["serverInstructions"] = json!(text);
        }
        return Ok(text_result(
            &serde_json::to_string_pretty(&found).unwrap_or_default(),
        ));
    }

    if pool.registry().get(target).is_some() {
        let tools = pool.list_tools(target, vault, masker)?;
        let mut payload = json!({ "server": target, "tools": tools });
        if let Some(text) = pool.instructions(target, vault, masker)? {
            payload["instructions"] = json!(text);
        }
        return Ok(text_result(
            &serde_json::to_string_pretty(&payload).unwrap_or_default(),
        ));
    }

    let help = describe_backmux_task(target).ok_or_else(|| {
        McpError::NotFound(format!(
            "Unknown task or MCP server {target}. Use backmux_catalog to list targets."
        ))
    })?;
    Ok(text_result(help))
}

/// Handles `backmux_delegate(agent, message, harness)`.
pub fn handle_delegate(
    agent: &str,
    message: &str,
    harness: Option<&str>,
    backmux_bin: &str,
    session_id: &str,
    masker: &SecretMasker,
    caller: &CallerScope,
) -> Result<Value, McpError> {
    let mut args = json!({"agent":agent,"message":message});
    if let Some(h) = harness {
        args["harness"] = json!(h);
    }
    msg_tool::invoke(
        "agent.delegate",
        &args,
        backmux_bin,
        session_id,
        masker,
        caller,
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

pub fn text_result(text: &str) -> Value {
    json!({
        "content": [{ "type": "text", "text": text }]
    })
}

fn describe_backmux_task(task: &str) -> Option<&'static str> {
    match task {
        "look" | "screenshot" => Some("Call screenshot with the process name or ID in target. Use format=text for text only."),
        "assist" => Some("Use screenshot for a process screen. For a shared terminal, use backmux_view when available."),
        "test" => Some("Use process.launch with mode pty, a name and argv. Wait for output with wait."),
        "backmux_msg" => Some("Use backmux_msg with text and either target or a targets array. Target :user sends to the user's chat; <name>@<machine> reaches a linked machine."),
        "backmux_delegate" => Some("Use backmux_delegate with agent and message. Supply harness to start a new process."),
        "drive" | "send" => Some("Use step with target and events. Add when.match for expected output and observe.format for the screen. Check delivery before repeating input."),
        "list" | "ps" => Some(r#"List processes with backmux_call target=backmux args=["list"] or ["ps"]."#),
        "wait" => Some(r#"Use backmux_call target=backmux args=["wait","<name>","--match","<text>","--timeout","5000"]."#),
        "info" | "inspect" | "ports" | "stats" | "resize" | "help" =>
            Some(r#"Use backmux_call target=backmux args=["help","<command>"] for syntax, then args=["<command>", ...]."#),
        "delegate" => Some("Use backmux_delegate with agent, message and harness to launch a broker and open a pane."),
        "reply" | "msg" => Some("Usage: backmux msg <agent> \"<message>\"\nUse backmux msg --to agent1,agent2 TEXT for several recipients."),
        "replies" | "inbox" => Some("Usage: backmux inbox [--wait]\nRead or wait for unread agent messages."),
        "job" | "run" => Some("Usage: backmux run -d --name <name> <cmd...>\nStart a background job and inspect exit status via backmux wait."),
        "serve" | "server" => Some("Usage: backmux server --name <name> <cmd...>\nStart a long-running service."),
        "check" | "logs" => Some("Usage: backmux logs <name> [--tail N]\nRead recent process output."),
        "cleanup" | "stop" => Some("Usage: backmux stop <name>\nStop a running process."),
        _ => None,
    }
}

#[cfg(test)]
#[path = "discovery_tests.rs"]
mod tests;
