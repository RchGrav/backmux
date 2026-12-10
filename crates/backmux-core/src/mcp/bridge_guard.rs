//! Scope and argument guards for sandboxed MCP bridge calls.
//!
//! Enforces:
//! - File-writing flags (`--image`, `-o`) on `peek` are refused.
//! - Sender spoofing (`--as`) on `backmux_call msg` is refused.
//! - Linked remote targets (`name@machine`) are refused across all bridge calls.
//! - Record-reading/mutating subcommands (`peek`, `logs`, `wait`, `inspect`,
//!   `info`, `msg --received`, `resize`) are scoped strictly by canonical
//!   12-hex record ID to the calling broker's own record and records it
//!   successfully started via `backmux_delegate`.
//! - `inbox` is restricted to the caller's own inbox (no reading another
//!   sender's inbox).
//! - Record ID resolution uses a bounded event-driven wait timeout.

use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::thread;
use std::time::Duration;

use serde_json::Value;

use crate::acp::pid_wait::wait_child_exit;
use crate::acp::transport::resolve_backmux_bin;
use crate::mcp::bridge::CallerSandboxPolicy;
use crate::mcp::registry::McpError;

const INSPECT_TIMEOUT: Duration = Duration::from_secs(3);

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

fn flag_name(arg: &str) -> &str {
    arg.split_once('=').map_or(arg, |(k, _)| k)
}

/// Extracts all positional arguments past known value-taking and optional-value
/// flags for the given subcommand.
pub(crate) fn extract_positionals(sub: &str, args: &[String]) -> Vec<String> {
    let value_flags: &[&str] = match sub {
        // Real option table from src/runtime/screen_cmds.c (`peek_value_flags`) + display flags.
        "peek" => &[
            "--image", "-o", "--scale", "--scrollback", "--cols", "--rows", "--format", "-f",
            "--lines", "-n",
        ],
        "logs" => &[
            "-n", "--tail", "--lines", "--since", "--until", "--offset", "--limit", "--grep",
            "--search",
        ],
        "wait" => &["--timeout", "--match", "--regex", "--since"],
        "inspect" => &["--format", "-f"],
        "info" => &[],
        "resize" => &[],
        "msg" => &["--timeout", "--as"],
        "inbox" => &["--timeout"],
        "stats" => &["--format"],
        _ => &[],
    };
    let optional_numeric_flags: &[&str] = match sub {
        "wait" => &["--idle"],
        _ => &[],
    };
    let mut out = Vec::new();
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
            if optional_numeric_flags.contains(&a) {
                if args
                    .get(i + 1)
                    .is_some_and(|v| !v.is_empty() && v.bytes().all(|b| b.is_ascii_digit()))
                {
                    i += 2;
                } else {
                    i += 1;
                }
                continue;
            }
            if sub == "msg" && a == "--received" {
                if args.get(i + 1).is_some_and(|v| {
                    v.len() == 6 && v.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
                }) {
                    i += 2;
                } else {
                    i += 1;
                }
                continue;
            }
            i += 1;
            continue;
        }
        out.push(a.to_string());
        i += 1;
    }
    out
}

fn inspect_record_id(backmux_bin: &str, token: &str) -> Result<Option<String>, McpError> {
    if token.contains('@') {
        return Err(McpError::InvalidArg(
            "linked remote targets (name@machine) are not allowed via the sandboxed MCP bridge"
                .to_string(),
        ));
    }
    let bin = resolve_backmux_bin(Some(backmux_bin), None).unwrap_or_else(|| backmux_bin.to_string());
    let mut child = Command::new(bin)
        .args(["inspect", token])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| McpError::Io(format!("failed to inspect target '{token}': {e}")))?;

    let mut stdout = child.stdout.take();
    let reader = thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(ref mut s) = stdout {
            let _ = s.read_to_end(&mut buf);
        }
        buf
    });

    let status = match wait_child_exit(&mut child, INSPECT_TIMEOUT) {
        Ok(Some(st)) => st,
        Ok(None) => {
            let _ = child.kill();
            let _ = child.wait();
            let _ = reader.join();
            return Err(McpError::Io(format!(
                "inspect timed out while validating target '{token}'"
            )));
        }
        Err(e) => {
            let _ = child.kill();
            let _ = child.wait();
            let _ = reader.join();
            return Err(McpError::Io(format!("inspect wait failed for '{token}': {e}")));
        }
    };
    let out = reader.join().unwrap_or_default();
    if !status.success() {
        return Ok(None);
    }
    let Ok(val) = serde_json::from_slice::<Value>(&out) else {
        return Ok(None);
    };
    let id = val
        .as_array()
        .and_then(|arr| arr.first())
        .and_then(|rec| rec.get("id"))
        .and_then(Value::as_str)
        .map(str::to_string);
    Ok(id)
}

pub(crate) fn allowed_ids(
    backmux_bin: &str,
    session_id: &str,
    caller: &CallerSandboxPolicy,
) -> Result<Vec<String>, McpError> {
    let mut ids = caller.delegated_ids_snapshot();
    if !session_id.is_empty() && session_id != "default" {
        if session_id.len() == 12 && session_id.bytes().all(|b| b.is_ascii_hexdigit()) {
            if !ids.iter().any(|x| x == session_id) {
                ids.push(session_id.to_string());
            }
        } else if let Some(own_id) = inspect_record_id(backmux_bin, session_id)? {
            if !ids.iter().any(|x| x == &own_id) {
                ids.push(own_id);
            }
        }
    }
    Ok(ids)
}

fn require_allowed_target(
    sub: &str,
    target: &str,
    backmux_bin: &str,
    allowed: &[String],
) -> Result<(), McpError> {
    if target.contains('@') {
        return Err(McpError::InvalidArg(
            "linked remote targets (name@machine) are not allowed via the sandboxed MCP bridge"
                .to_string(),
        ));
    }
    let resolved = inspect_record_id(backmux_bin, target)?;
    if let Some(tid) = resolved {
        if allowed.iter().any(|a| a == &tid) {
            return Ok(());
        }
    }
    Err(McpError::InvalidArg(format!(
        "sandboxed MCP bridge may only run '{sub}' on its own record or records it delegated; target '{target}' is not allowed"
    )))
}

/// Validates and scopes `backmux_call` subcommands when invoked through the
/// host-side MCP bridge of a sandboxed broker.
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

    if sub == "peek" {
        for a in &args[1..] {
            if a == "--" {
                break;
            }
            let f = flag_name(a);
            if f == "--image" || f == "-o" {
                return Err(McpError::InvalidArg(
                    "file-writing options (--image, -o) are not allowed via the sandboxed MCP bridge"
                        .to_string(),
                ));
            }
        }
    }

    if sub == "msg" {
        let mut is_received = false;
        for a in &args[1..] {
            if a == "--" {
                break;
            }
            let f = flag_name(a);
            if f == "--as" {
                return Err(McpError::InvalidArg(
                    "--as is not allowed via the sandboxed MCP bridge".to_string(),
                ));
            }
            if f == "--received" {
                is_received = true;
            }
        }
        let pos = extract_positionals("msg", args);
        if let Some(target) = pos.first() {
            if target.contains('@') {
                return Err(McpError::InvalidArg(
                    "linked remote targets (name@machine) are not allowed via the sandboxed MCP bridge"
                        .to_string(),
                ));
            }
            if is_received {
                let allowed = allowed_ids(backmux_bin, session_id, caller_sandbox)?;
                require_allowed_target("msg --received", target, backmux_bin, &allowed)?;
            }
        }
        return Ok(());
    }

    if sub == "inbox" {
        let pos = extract_positionals("inbox", args);
        if let Some(target) = pos.first() {
            if target != session_id {
                return Err(McpError::InvalidArg(format!(
                    "sandboxed MCP bridge may only read its own inbox; target '{target}' is not allowed"
                )));
            }
        }
        return Ok(());
    }

    // stats --all reports every record, whatever the targets.
    if sub == "stats" && args[1..].iter().take_while(|a| *a != "--").any(|a| a == "-a" || a == "--all") {
        return Err(McpError::InvalidArg(
            "stats --all is not allowed via the sandboxed MCP bridge; name the records".to_string(),
        ));
    }

    let targets: Vec<String> = match sub {
        "peek" | "logs" | "wait" | "inspect" | "info" | "stats" | "ports" => extract_positionals(sub, args),
        "resize" => extract_positionals("resize", args).into_iter().take(1).collect(),
        _ => return Ok(()),
    };

    if targets.is_empty() {
        return Err(McpError::InvalidArg(format!(
            "backmux_call '{sub}' requires a target record"
        )));
    }
    let allowed = allowed_ids(backmux_bin, session_id, caller_sandbox)?;
    for t in &targets {
        require_allowed_target(sub, t, backmux_bin, &allowed)?;
    }
    Ok(())
}

fn path_is_inside_dir(candidate: &Path, dir: &Path) -> bool {
    if candidate.starts_with(dir) {
        return true;
    }
    let c_res = fs::canonicalize(candidate).ok();
    let d_res = fs::canonicalize(dir).ok();
    match (c_res.as_deref(), d_res.as_deref()) {
        (Some(c), Some(d)) => c.starts_with(d) || c.starts_with(dir),
        (Some(c), None) => c.starts_with(dir),
        (None, Some(d)) => candidate.starts_with(d),
        (None, None) => false,
    }
}

fn is_executable_file(p: &Path) -> bool {
    let Ok(md) = fs::metadata(p) else {
        return false;
    };
    if !md.is_file() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        md.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    {
        true
    }
}

fn resolve_safe_bridge_bin_with_fallbacks(
    configured: &str,
    caller_sandbox: &CallerSandboxPolicy,
    fallbacks: &[PathBuf],
) -> Result<String, String> {
    if !caller_sandbox.sandboxed {
        return Ok(configured.to_string());
    }
    let Some(cwd) = caller_sandbox.cwd.as_deref() else {
        return Ok(configured.to_string());
    };
    let resolved = resolve_backmux_bin(Some(configured), None).unwrap_or_else(|| configured.to_string());
    if !path_is_inside_dir(Path::new(&resolved), cwd)
        && !path_is_inside_dir(Path::new(configured), cwd)
    {
        return Ok(resolved);
    }
    for cand in fallbacks {
        if is_executable_file(cand) && !path_is_inside_dir(cand, cwd) {
            return Ok(cand.to_string_lossy().into_owned());
        }
    }
    Err(format!(
        "refusing to run MCP bridge binary '{resolved}' inside agent-writable workspace '{}'",
        cwd.display()
    ))
}

/// Ensures the host-side MCP bridge does not execute a `backmux` binary that
/// sits inside the sandboxed agent's writable workspace (such as `./backmux`).
/// Prefers an installed `backmux` outside the workspace, or refuses.
pub(crate) fn resolve_safe_bridge_bin(
    configured: &str,
    caller_sandbox: &CallerSandboxPolicy,
) -> Result<String, String> {
    let mut fallbacks = vec![
        PathBuf::from("/usr/local/bin/backmux"),
        PathBuf::from("/usr/bin/backmux"),
    ];
    if let Some(home) = std::env::var_os("HOME") {
        fallbacks.push(PathBuf::from(home).join(".local/bin/backmux"));
    }
    if let Some(path_env) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&path_env) {
            fallbacks.push(dir.join("backmux"));
        }
    }
    resolve_safe_bridge_bin_with_fallbacks(configured, caller_sandbox, &fallbacks)
}

#[cfg(test)]
mod tests {
    use super::{
        check_bridge_call_scope, extract_positionals, parse_started_id,
        resolve_safe_bridge_bin_with_fallbacks,
    };
    use crate::mcp::bridge::CallerSandboxPolicy;

    #[test]
    fn extracts_targets_and_blocks_peek_image_and_linked_targets() {
        let a = vec![
            "peek".into(),
            "--scale".into(),
            "2".into(),
            "worker1".into(),
        ];
        assert_eq!(extract_positionals("peek", &a), vec!["worker1"]);
        let b = vec![
            "wait".into(),
            "--idle".into(),
            "300".into(),
            "--match".into(),
            "ok".into(),
            "victim".into(),
        ];
        assert_eq!(extract_positionals("wait", &b), vec!["victim"]);
        assert_eq!(
            parse_started_id("Started terminal del-w (a1b2c3d4e5f6), PID 42.\n").as_deref(),
            Some("a1b2c3d4e5f6")
        );

        let sb = CallerSandboxPolicy {
            sandboxed: true,
            ..CallerSandboxPolicy::default()
        };
        let img = vec![
            "peek".into(),
            "--image".into(),
            "own".into(),
            "victim".into(),
        ];
        assert!(check_bridge_call_scope("backmux", &img, "a1b2c3d4e5f6", &sb).is_err());
        let out_flag = vec!["peek".into(), "-o".into(), "/tmp/p.png".into(), "own".into()];
        assert!(check_bridge_call_scope("backmux", &out_flag, "a1b2c3d4e5f6", &sb).is_err());
        let linked = vec!["msg".into(), "bob@remote".into(), "hi".into()];
        assert!(check_bridge_call_scope("backmux", &linked, "a1b2c3d4e5f6", &sb).is_err());
        let other_inbox = vec!["inbox".into(), "operator".into()];
        assert!(check_bridge_call_scope("backmux", &other_inbox, "a1b2c3d4e5f6", &sb).is_err());
        let spoof = vec!["msg".into(), "--as".into(), "other".into(), "p".into(), "hi".into()];
        assert!(check_bridge_call_scope("backmux", &spoof, "a1b2c3d4e5f6", &sb).is_err());
        let stats = vec!["stats".into(), "--format".into(), "json".into(), "w1".into()];
        assert_eq!(extract_positionals("stats", &stats), vec!["w1"]);
        let stats_all = vec!["stats".into(), "-a".into()];
        assert!(check_bridge_call_scope("backmux", &stats_all, "a1b2c3d4e5f6", &sb).is_err());
        let stats_bare = vec!["stats".into(), "--no-stream".into()];
        assert!(check_bridge_call_scope("backmux", &stats_bare, "a1b2c3d4e5f6", &sb).is_err());

        // Bridge binary inside agent-writable workspace is refused unless an installed fallback exists.
        let base = std::env::temp_dir().join(format!("bm-bridge-bin-{}", std::process::id()));
        let (ws, ext) = (base.join("ws"), base.join("installed"));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&ws).unwrap();
        std::fs::create_dir_all(&ext).unwrap();
        let (ws_bin, ext_bin) = (ws.join("backmux"), ext.join("backmux"));
        for b in [&ws_bin, &ext_bin] {
            std::fs::write(b, "#!/bin/sh\n").unwrap();
            #[cfg(unix)]
            std::fs::set_permissions(b, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
        }
        let sb_ws = CallerSandboxPolicy { sandboxed: true, cwd: Some(ws.clone()), ..Default::default() };
        assert!(resolve_safe_bridge_bin_with_fallbacks(ws_bin.to_str().unwrap(), &sb_ws, &[]).is_err());
        assert_eq!(
            resolve_safe_bridge_bin_with_fallbacks(ws_bin.to_str().unwrap(), &sb_ws, std::slice::from_ref(&ext_bin)).unwrap(),
            ext_bin.to_str().unwrap()
        );
        assert_eq!(
            resolve_safe_bridge_bin_with_fallbacks(ext_bin.to_str().unwrap(), &sb_ws, &[]).unwrap(),
            ext_bin.to_str().unwrap()
        );
        let _ = std::fs::remove_dir_all(&base);
    }
}
