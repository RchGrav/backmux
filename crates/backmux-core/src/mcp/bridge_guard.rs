//! Scope guards for sandboxed MCP bridge calls (`peek`, `logs`, and delegated
//! child tracking).

use std::process::{Command, Stdio};

use serde_json::Value;

use crate::acp::transport::resolve_backmux_bin;
use crate::mcp::bridge::CallerSandboxPolicy;
use crate::mcp::registry::McpError;

/// Extracts the target record name/ID from `peek` or `logs` CLI arguments.
pub(crate) fn extract_target_arg(sub: &str, args: &[String]) -> Option<String> {
    let value_flags: &[&str] = match sub {
        "peek" => &["--scrollback", "--cols", "--rows", "--format", "-f", "--lines", "-n"],
        "logs" => &["--tail", "-n", "--lines", "--since", "--until", "--offset", "--limit"],
        _ => &[],
    };
    let mut after_sep = false;
    let mut i = 1;
    while i < args.len() {
        let a = args[i].as_str();
        if !after_sep && a == "--" {
            after_sep = true;
            i += 1;
            continue;
        }
        if !after_sep && a.starts_with('-') {
            if a.contains('=') {
                i += 1;
                continue;
            }
            if value_flags.contains(&a) {
                i += 2;
                continue;
            }
            i += 1;
            continue;
        }
        return Some(a.to_string());
    }
    None
}

/// Parses a 12-hex Backmux record ID from `backmux detach` output such as
/// `Started terminal worker (abcdef012345), PID 123.`.
pub(crate) fn parse_started_id(text: &str) -> Option<String> {
    for line in text.lines() {
        let Some(open) = line.find('(') else { continue };
        let rest = &line[open + 1..];
        let Some(close) = rest.find(')') else { continue };
        let cand = &rest[..close];
        if cand.len() == 12 && cand.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Some(cand.to_string());
        }
    }
    None
}

fn inspect_id_and_name(backmux_bin: &str, token: &str) -> Option<(String, Option<String>)> {
    let bin = resolve_backmux_bin(Some(backmux_bin), None).unwrap_or_else(|| backmux_bin.to_string());
    let out = Command::new(bin)
        .args(["inspect", token])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let val: Value = serde_json::from_slice(&out.stdout).ok()?;
    let rec = val.as_array()?.first()?;
    let id = rec.get("id").and_then(Value::as_str)?.to_string();
    let name = rec
        .get("name")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    Some((id, name))
}

/// Enforces that a sandboxed MCP bridge caller may run `peek` or `logs` ONLY on
/// its own broker record or records it delegated in this session.
pub(crate) fn check_bridge_call_scope(
    backmux_bin: &str,
    args: &[String],
    session_id: &str,
    caller_sandbox: &CallerSandboxPolicy,
) -> Result<(), McpError> {
    if !caller_sandbox.sandboxed {
        return Ok(());
    }
    let Some(sub) = args.first().map(String::as_str) else {
        return Ok(());
    };
    if sub != "peek" && sub != "logs" {
        return Ok(());
    }
    let Some(target) = extract_target_arg(sub, args) else {
        return Err(McpError::InvalidArg(format!(
            "backmux_call '{sub}' requires a target record"
        )));
    };

    let mut allowed = caller_sandbox.delegated_snapshot();
    if !session_id.is_empty() && session_id != "default" {
        allowed.push(session_id.to_string());
        if let Some((own_id, own_name)) = inspect_id_and_name(backmux_bin, session_id) {
            allowed.push(own_id);
            if let Some(n) = own_name {
                allowed.push(n);
            }
        }
    }

    if allowed.iter().any(|a| a == &target) {
        return Ok(());
    }
    if let Some((tid, tname)) = inspect_id_and_name(backmux_bin, &target) {
        if allowed.iter().any(|a| a == &tid || tname.as_deref() == Some(a.as_str())) {
            return Ok(());
        }
    }

    Err(McpError::InvalidArg(format!(
        "sandboxed MCP bridge may only run '{sub}' on its own record or records it delegated; target '{target}' is not allowed"
    )))
}

#[cfg(test)]
mod tests {
    use super::{extract_target_arg, parse_started_id};

    #[test]
    fn extracts_target_past_flags_and_parses_started_id() {
        let a = vec![
            "logs".into(),
            "--tail".into(),
            "20".into(),
            "worker1".into(),
        ];
        assert_eq!(extract_target_arg("logs", &a).as_deref(), Some("worker1"));
        let b = vec!["peek".into(), "--json".into(), "--".into(), "pane2".into()];
        assert_eq!(extract_target_arg("peek", &b).as_deref(), Some("pane2"));
        assert_eq!(
            parse_started_id("Started terminal del-w (a1b2c3d4e5f6), PID 42.\n").as_deref(),
            Some("a1b2c3d4e5f6")
        );
    }
}
