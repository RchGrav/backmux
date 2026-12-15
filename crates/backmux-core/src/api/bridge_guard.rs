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

use std::io::Read;
use std::path::{Component, Path, PathBuf};
use std::process::{Command, Stdio};
use std::thread;
use std::time::Duration;

use serde_json::Value;

use crate::acp::pid_wait::wait_child_exit;
use crate::acp::transport::resolve_backmux_bin;
use crate::api::CallerSandboxPolicy;
use crate::api::Error;

const INSPECT_TIMEOUT: Duration = Duration::from_secs(3);

/// Parses a 12-hex Backmux record ID from `backmux detach` output such as
/// `Started terminal worker (abcdef012345), PID 123.`.
pub(crate) fn parse_started_id(text: &str) -> Option<String> {
    for line in text.lines() {
        let line = line.trim();
        if line.len() == 12 && line.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Some(line.to_string());
        }
        let Some(open) = line.find('(') else { continue };
        let rest = &line[open + 1..];
        let Some(close) = rest.find(')') else {
            continue;
        };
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
            "--image",
            "-o",
            "--scale",
            "--scrollback",
            "--cols",
            "--rows",
            "--format",
            "-f",
            "--lines",
            "-n",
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

fn inspect_record_id(backmux_bin: &str, token: &str) -> Result<Option<String>, Error> {
    if token.contains('@') {
        return Err(Error::InvalidArg(
            "linked remote targets (name@machine) are not allowed via the sandboxed MCP bridge"
                .to_string(),
        ));
    }
    let bin =
        resolve_backmux_bin(Some(backmux_bin), None).unwrap_or_else(|| backmux_bin.to_string());
    let mut child = Command::new(bin)
        .args(["inspect", token])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| Error::Io(format!("failed to inspect target '{token}': {e}")))?;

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
            return Err(Error::Io(format!(
                "inspect timed out while validating target '{token}'"
            )));
        }
        Err(e) => {
            let _ = child.kill();
            let _ = child.wait();
            let _ = reader.join();
            return Err(Error::Io(format!("inspect wait failed for '{token}': {e}")));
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
) -> Result<Vec<String>, Error> {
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
) -> Result<(), Error> {
    if target.contains('@') {
        return Err(Error::InvalidArg(
            "linked remote targets (name@machine) are not allowed via the sandboxed MCP bridge"
                .to_string(),
        ));
    }
    // Only lowercase full IDs are reserved. Uppercase hex can be a process name.
    let canonical = target.len() == 12
        && target
            .bytes()
            .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'));
    let resolved = if canonical {
        Some(target.to_owned())
    } else {
        inspect_record_id(backmux_bin, target)?
    };
    if resolved.is_some_and(|id| allowed.contains(&id)) {
        return Ok(());
    }
    Err(Error::InvalidArg(format!(
        "sandboxed MCP bridge may only run '{sub}' on its own record or records it delegated; target '{target}' is not allowed"
    )))
}

/// Validates that an operator `peek --image` / `-o` output path stays strictly
/// inside `cwd` without parent traversal or symlink overwrite.
fn validate_operator_output_path(raw: &str, cwd: Option<&Path>) -> Result<(), Error> {
    let Some(base) = cwd.and_then(|d| d.canonicalize().ok()) else {
        return Err(Error::InvalidArg(
            "file-writing options (--image, -o) require a resolved working directory".to_string(),
        ));
    };
    let p = Path::new(raw);
    if raw.is_empty() || p.components().any(|c| matches!(c, Component::ParentDir)) {
        return Err(Error::InvalidArg(
            "peek output path must stay inside the session working directory".to_string(),
        ));
    }
    let joined: PathBuf = if p.is_absolute() {
        p.to_path_buf()
    } else {
        base.join(p)
    };
    let Some(parent) = joined.parent() else {
        return Err(Error::InvalidArg("invalid peek output path".to_string()));
    };
    let Ok(parent_canon) = parent.canonicalize() else {
        return Err(Error::InvalidArg(
            "peek output parent directory does not exist inside working directory".to_string(),
        ));
    };
    if !parent_canon.starts_with(&base) {
        return Err(Error::InvalidArg(
            "peek output path must stay inside the session working directory".to_string(),
        ));
    }
    if let Ok(meta) = std::fs::symlink_metadata(&joined) {
        if meta.file_type().is_symlink() || meta.is_dir() {
            return Err(Error::InvalidArg(
                "peek output path must not be a symlink or directory".to_string(),
            ));
        }
    }
    Ok(())
}

/// Validates and scopes `backmux_call` subcommands when invoked through the
/// host-side MCP bridge of a sandboxed broker.
pub(crate) fn check_bridge_call_scope(
    backmux_bin: &str,
    args: &[String],
    session_id: &str,
    caller_sandbox: &CallerSandboxPolicy,
) -> Result<(), Error> {
    if !caller_sandbox.sandboxed {
        return Ok(());
    }
    let Some(sub) = args.first().map(String::as_str) else {
        return Ok(());
    };

    if sub == "peek" {
        let mut i = 1;
        while i < args.len() {
            let a = args[i].as_str();
            if a == "--" {
                break;
            }
            let f = flag_name(a);
            if f == "--mux" {
                return Err(Error::InvalidArg(
                    "Use backmux_view for terminal access.".into(),
                ));
            }
            if f == "--image" || f == "-o" {
                if !caller_sandbox.operator {
                    return Err(Error::InvalidArg(
                        "file-writing options (--image, -o) are not allowed via the sandboxed MCP bridge"
                            .to_string(),
                    ));
                }
                let out_path = if let Some((_, val)) = a.split_once('=') {
                    val
                } else {
                    i += 1;
                    args.get(i).map(String::as_str).unwrap_or("")
                };
                validate_operator_output_path(out_path, caller_sandbox.cwd.as_deref())?;
            }
            i += 1;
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
                return Err(Error::InvalidArg(
                    "--as is not allowed via the sandboxed MCP bridge".to_string(),
                ));
            }
            if f == "--received" {
                is_received = true;
            }
        }
        let pos = extract_positionals("msg", args);
        if let Some(target) = pos.first() {
            if !caller_sandbox.operator && target.contains('@') {
                return Err(Error::InvalidArg(
                    "linked remote targets (name@machine) are not allowed via the sandboxed MCP bridge"
                        .to_string(),
                ));
            }
            if is_received && !caller_sandbox.operator {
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
                return Err(Error::InvalidArg(format!(
                    "sandboxed MCP bridge may only read its own inbox; target '{target}' is not allowed"
                )));
            }
        }
        return Ok(());
    }

    // stats --all reports every record, whatever the targets.
    if !caller_sandbox.operator
        && sub == "stats"
        && args[1..]
            .iter()
            .take_while(|a| *a != "--")
            .any(|a| a == "-a" || a == "--all")
    {
        return Err(Error::InvalidArg(
            "stats --all is not allowed via the sandboxed MCP bridge; name the records".to_string(),
        ));
    }

    let targets: Vec<String> = match sub {
        "peek" | "logs" | "wait" | "inspect" | "info" | "stats" | "ports" => {
            if caller_sandbox.operator {
                return Ok(());
            }
            extract_positionals(sub, args)
        }
        "resize" => extract_positionals("resize", args)
            .into_iter()
            .take(1)
            .collect(),
        _ => return Ok(()),
    };

    if targets.is_empty() {
        return Err(Error::InvalidArg(format!(
            "backmux_call '{sub}' requires a target record"
        )));
    }
    let allowed = allowed_ids(backmux_bin, session_id, caller_sandbox)?;
    for t in &targets {
        require_allowed_target(sub, t, backmux_bin, &allowed)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{check_bridge_call_scope, extract_positionals, parse_started_id};
    use crate::api::CallerSandboxPolicy;

    #[test]
    fn canonical_ids_need_no_inspect_command() {
        let caller = CallerSandboxPolicy {
            sandboxed: true,
            ..Default::default()
        };
        let check = |target: &str| {
            check_bridge_call_scope(
                "/no/backmux",
                &["info".into(), target.into()],
                "a1b2c3d4e5f6",
                &caller,
            )
        };
        assert!(check("a1b2c3d4e5f6").is_ok());
        assert!(matches!(
            check("0123456789ab"),
            Err(super::Error::InvalidArg(_))
        ));
        caller.record_delegated_id("0123456789ab");
        assert!(check("0123456789ab").is_ok());
        assert!(check("0123456789AB").is_err());
        assert!(check("012345").is_err());
    }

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
        let out_flag = vec![
            "peek".into(),
            "-o".into(),
            "/tmp/p.png".into(),
            "own".into(),
        ];
        assert!(check_bridge_call_scope("backmux", &out_flag, "a1b2c3d4e5f6", &sb).is_err());
        let linked = vec!["msg".into(), "bob@remote".into(), "hi".into()];
        assert!(check_bridge_call_scope("backmux", &linked, "a1b2c3d4e5f6", &sb).is_err());
        let other_inbox = vec!["inbox".into(), "operator".into()];
        assert!(check_bridge_call_scope("backmux", &other_inbox, "a1b2c3d4e5f6", &sb).is_err());
        let spoof = vec![
            "msg".into(),
            "--as".into(),
            "other".into(),
            "p".into(),
            "hi".into(),
        ];
        assert!(check_bridge_call_scope("backmux", &spoof, "a1b2c3d4e5f6", &sb).is_err());
        let stats = vec![
            "stats".into(),
            "--format".into(),
            "json".into(),
            "w1".into(),
        ];
        assert_eq!(extract_positionals("stats", &stats), vec!["w1"]);
        let stats_all = vec!["stats".into(), "-a".into()];
        assert!(check_bridge_call_scope("backmux", &stats_all, "a1b2c3d4e5f6", &sb).is_err());
        let stats_bare = vec!["stats".into(), "--no-stream".into()];
        assert!(check_bridge_call_scope("backmux", &stats_bare, "a1b2c3d4e5f6", &sb).is_err());

        // Operator sessions allow peer inspection, linked remote messages, and cwd-scoped peek --image.
        let tmp = std::env::temp_dir().join(format!("bx-op-guard-{}", std::process::id()));
        std::fs::create_dir_all(&tmp).unwrap();
        let op = CallerSandboxPolicy {
            sandboxed: true,
            operator: true,
            cwd: Some(tmp.clone()),
            ..CallerSandboxPolicy::default()
        };
        assert!(check_bridge_call_scope("backmux", &linked, "a1b2c3d4e5f6", &op).is_ok());
        let ok_img = vec![
            "peek".into(),
            "peer".into(),
            "--image".into(),
            "shot.png".into(),
        ];
        assert!(check_bridge_call_scope("backmux", &ok_img, "a1b2c3d4e5f6", &op).is_ok());
        let esc_img = vec![
            "peek".into(),
            "peer".into(),
            "--image".into(),
            "../outside.png".into(),
        ];
        assert!(check_bridge_call_scope("backmux", &esc_img, "a1b2c3d4e5f6", &op).is_err());
        assert!(check_bridge_call_scope("backmux", &spoof, "a1b2c3d4e5f6", &op).is_err());
        let _ = std::fs::remove_dir_all(&tmp);
    }
}
