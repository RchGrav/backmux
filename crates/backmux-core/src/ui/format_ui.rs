//! UI display formatting helpers for `backmux msg` headers (R1), clean
//! workspace-relative / `~`-prefixed paths (R2), and `backmux_msg` MCP tool
//! results (R3).

use std::path::{Component, Path, PathBuf};

use serde_json::Value;

/// R1: Parses an agent-facing `backmux msg` header:
/// `[msg from <sender> to <target>...] <body>`.
/// Returns `Some((sender, body))` when present so the UI can display a clean
/// dim `"Message from <sender>"` line followed by the message text.
pub fn parse_backmux_msg(text: &str) -> Option<(&str, &str)> {
    let trimmed = text.trim_start();
    let rest = trimmed.strip_prefix("[msg from ")?;
    let close = rest.find(']')?;
    let header = &rest[..close];
    let sender_end = header
        .find(" to ")
        .or_else(|| header.find(';'))
        .unwrap_or(header.len());
    let sender = header[..sender_end].trim();
    if sender.is_empty() {
        return None;
    }
    let body = rest[close + 1..].trim_start();
    Some((sender, body))
}

/// R2: Formats a file path (with optional `:line` suffix) cleanly for display:
/// - relative to `cwd` when inside `cwd`,
/// - `~/<rest>` when inside `home`,
/// - normalized absolute path otherwise (never a `../../../...` chain).
pub fn format_display_path(raw: &str, cwd: &Path, home: Option<&Path>) -> String {
    let (path_part, line_suffix) = split_line_suffix(raw);
    if path_part.is_empty() {
        return raw.to_string();
    }
    let p = Path::new(path_part);
    let abs = if p.is_absolute() {
        normalize_lexical(p)
    } else if path_part.starts_with("../") || path_part == ".." || path_part.starts_with("./") {
        normalize_lexical(&cwd.join(p))
    } else {
        // Already a clean relative path (e.g. "src/foo.c", "README.md").
        return raw.to_string();
    };

    let cwd_norm = normalize_lexical(cwd);
    let formatted = if let Ok(rel) = abs.strip_prefix(&cwd_norm) {
        let s = rel.to_string_lossy();
        if s.is_empty() {
            ".".to_string()
        } else {
            s.into_owned()
        }
    } else if let Some(h) = home {
        let h_norm = normalize_lexical(h);
        if let Ok(rel) = abs.strip_prefix(&h_norm) {
            let s = rel.to_string_lossy();
            if s.is_empty() {
                "~".to_string()
            } else {
                format!("~/{s}")
            }
        } else {
            abs.to_string_lossy().into_owned()
        }
    } else {
        abs.to_string_lossy().into_owned()
    };

    match line_suffix {
        Some(suf) => format!("{formatted}{suf}"),
        None => formatted,
    }
}

/// R2: Replaces any `../...` or absolute path tokens inside a tool title with
/// their clean display form.
pub fn format_title_paths(title: &str, cwd: &Path, home: Option<&Path>) -> String {
    let mut out = String::with_capacity(title.len());
    let mut first = true;
    for tok in title.split(' ') {
        if !first {
            out.push(' ');
        }
        first = false;
        if tok.starts_with("../") || tok.starts_with('/') {
            out.push_str(&format_display_path(tok, cwd, home));
        } else {
            out.push_str(tok);
        }
    }
    out
}

/// R3: Formats a `backmux_msg` MCP tool's JSON result (`{"status":"sent"}` or
/// `{"status":"queued"}`) as `"Message sent."` or `"Message queued."`.
pub fn format_backmux_msg_result(tool_title: &str, text_lines: &[&str]) -> Option<&'static str> {
    if !tool_title.to_ascii_lowercase().contains("backmux_msg") {
        return None;
    }
    let joined = text_lines.join("\n");
    let val: Value = serde_json::from_str(joined.trim()).ok()?;
    let status = val
        .get("status")
        .and_then(Value::as_str)
        .or_else(|| {
            val.pointer("/content/0/text")
                .and_then(Value::as_str)
                .and_then(|inner| serde_json::from_str::<Value>(inner).ok())
                .and_then(|v| v.get("status").and_then(Value::as_str).map(str::to_string))
                .as_deref()
                .and_then(|s| match s {
                    "sent" => Some("sent"),
                    "queued" => Some("queued"),
                    _ => None,
                })
        })?;
    match status {
        "sent" => Some("Message sent."),
        "queued" => Some("Message queued."),
        _ => None,
    }
}

fn split_line_suffix(raw: &str) -> (&str, Option<&str>) {
    if let Some(colon) = raw.rfind(':') {
        let after = &raw[colon + 1..];
        if !after.is_empty() && after.bytes().all(|b| b.is_ascii_digit()) {
            return (&raw[..colon], Some(&raw[colon..]));
        }
    }
    (raw, None)
}

fn normalize_lexical(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for comp in path.components() {
        match comp {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            other => out.push(other.as_os_str()),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_backmux_msg_header_and_ignores_ordinary_text() {
        let raw = "[msg from curious_blade to trained_kernel; reply with the backmux_msg tool to curious_blade] Reply with exactly: got it";
        assert_eq!(
            parse_backmux_msg(raw),
            Some(("curious_blade", "Reply with exactly: got it"))
        );
        assert_eq!(
            parse_backmux_msg("[msg from alice to bob] hello"),
            Some(("alice", "hello"))
        );
        assert_eq!(parse_backmux_msg("ordinary prompt"), None);
    }

    #[test]
    fn formats_paths_relative_to_cwd_or_home_never_dotdot_chains() {
        let cwd = Path::new("/home/rich/proj/sub");
        let home = Some(Path::new("/home/rich"));
        assert_eq!(
            format_display_path("/home/rich/proj/sub/src/main.rs:42", cwd, home),
            "src/main.rs:42"
        );
        assert_eq!(
            format_display_path("../../../../home/rich/.config/backmux/msg.json", cwd, home),
            "~/.config/backmux/msg.json"
        );
        assert_eq!(
            format_display_path("../../../../etc/hosts", cwd, home),
            "/etc/hosts"
        );
        assert_eq!(
            format_title_paths("Read ../../../../home/rich/.config/backmux/msg.json", cwd, home),
            "Read ~/.config/backmux/msg.json"
        );
    }

    #[test]
    fn formats_backmux_msg_tool_json_status() {
        assert_eq!(
            format_backmux_msg_result("backmux_msg", &[r#"{"status":"sent"}"#]),
            Some("Message sent.")
        );
        assert_eq!(
            format_backmux_msg_result("Call backmux_msg", &[r#"{"status":"queued","pos":2}"#]),
            Some("Message queued.")
        );
        assert_eq!(
            format_backmux_msg_result("Read file", &[r#"{"status":"sent"}"#]),
            None
        );
    }
}
