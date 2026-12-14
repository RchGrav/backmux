//! UI display formatting helpers:
//! - ANSI/control-character sanitization for all untrusted agent text,
//! - parsing broker-tagged `backmux msg` headers into sender + body,
//! - formatting file paths relative to `cwd` or `$HOME` (never `../../../` chains),
//! - formatting `backmux_msg` MCP tool JSON responses concisely.

use std::path::{Component, Path, PathBuf};

use serde_json::Value;

const MAX_ESC_STRING_LEN: usize = 4096;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum SanState {
    #[default]
    Normal,
    AfterEsc,
    InCsiParams,
    InCsiInter,
    InOsc { len: usize, saw_esc: bool },
    InString { len: usize, saw_esc: bool },
    SkipOne,
}

/// Stateful streaming sanitizer for untrusted agent text.
///
/// Strips ANSI/VT escape sequences (including sequences split across chunks and
/// C1 introducers such as `U+009B` / `U+009D`), bounds unterminated OSC/DCS
/// strings at newline or 4096 chars, drops C0/C1 controls except `\n`, and
/// expands `\t` to 4 spaces.
#[derive(Debug, Clone, Default)]
pub struct AgentTextSanitizer {
    state: SanState,
}

impl AgentTextSanitizer {
    /// Resets parser state between turns or sessions.
    pub fn reset(&mut self) {
        self.state = SanState::Normal;
    }

    fn push_normal(&mut self, ch: char, out: &mut String) {
        match ch {
            '\x1b' => self.state = SanState::AfterEsc,
            '\u{009B}' => self.state = SanState::InCsiParams,
            '\u{009D}' => self.state = SanState::InOsc { len: 0, saw_esc: false },
            '\u{0090}' | '\u{0098}' | '\u{009E}' | '\u{009F}' => {
                self.state = SanState::InString { len: 0, saw_esc: false };
            }
            '\t' => out.push_str("    "),
            '\n' => out.push('\n'),
            '\r' => {}
            c if c.is_control() => {}
            c => out.push(c),
        }
    }

    /// Sanitizes the next chunk, preserving escape-sequence state across calls.
    pub fn push(&mut self, s: &str) -> String {
        let mut out = String::with_capacity(s.len());
        for ch in s.chars() {
            match self.state {
                SanState::Normal => self.push_normal(ch, &mut out),
                SanState::AfterEsc => match ch {
                    '[' => self.state = SanState::InCsiParams,
                    ']' => self.state = SanState::InOsc { len: 0, saw_esc: false },
                    'P' | 'X' | '^' | '_' => {
                        self.state = SanState::InString { len: 0, saw_esc: false };
                    }
                    '(' | ')' | '*' | '+' => self.state = SanState::SkipOne,
                    '\n' => {
                        self.state = SanState::Normal;
                        out.push('\n');
                    }
                    _ => self.state = SanState::Normal,
                },
                SanState::SkipOne => {
                    self.state = SanState::Normal;
                    if ch == '\n' {
                        out.push('\n');
                    }
                }
                SanState::InCsiParams => {
                    if ('0'..='?').contains(&ch) {
                        // ECMA-48 CSI parameter byte (0x30..=0x3F).
                    } else if (' '..='/').contains(&ch) {
                        self.state = SanState::InCsiInter;
                    } else if ('@'..='~').contains(&ch) {
                        self.state = SanState::Normal;
                    } else {
                        // Invalid/non-CSI char aborts CSI and is emitted normally.
                        self.state = SanState::Normal;
                        self.push_normal(ch, &mut out);
                    }
                }
                SanState::InCsiInter => {
                    if (' '..='/').contains(&ch) {
                        // ECMA-48 CSI intermediate byte (0x20..=0x2F).
                    } else if ('@'..='~').contains(&ch) {
                        self.state = SanState::Normal;
                    } else {
                        self.state = SanState::Normal;
                        self.push_normal(ch, &mut out);
                    }
                }
                SanState::InOsc { len, saw_esc } => {
                    if saw_esc {
                        self.state = SanState::Normal;
                        if ch == '\n' {
                            out.push('\n');
                        }
                    } else if ch == '\x07' || ch == '\u{009C}' {
                        self.state = SanState::Normal;
                    } else if ch == '\x1b' {
                        self.state = SanState::InOsc { len: len + 1, saw_esc: true };
                    } else if ch == '\n' {
                        self.state = SanState::Normal;
                        out.push('\n');
                    } else if len + 1 >= MAX_ESC_STRING_LEN {
                        self.state = SanState::Normal;
                    } else {
                        self.state = SanState::InOsc { len: len + 1, saw_esc: false };
                    }
                }
                SanState::InString { len, saw_esc } => {
                    if saw_esc {
                        self.state = SanState::Normal;
                        if ch == '\n' {
                            out.push('\n');
                        }
                    } else if ch == '\u{009C}' {
                        self.state = SanState::Normal;
                    } else if ch == '\x1b' {
                        self.state = SanState::InString { len: len + 1, saw_esc: true };
                    } else if ch == '\n' {
                        self.state = SanState::Normal;
                        out.push('\n');
                    } else if len + 1 >= MAX_ESC_STRING_LEN {
                        self.state = SanState::Normal;
                    } else {
                        self.state = SanState::InString { len: len + 1, saw_esc: false };
                    }
                }
            }
        }
        out
    }
}

/// Strips ANSI/VT escape sequences (CSI, OSC, DCS, C1 introducers, 2-byte ESC)
/// and C0/C1 control characters (except `\n`), expanding `\t` to 4 spaces.
/// Applied at every boundary where agent-supplied text enters the terminal UI.
pub fn sanitize_agent_text(s: &str) -> String {
    AgentTextSanitizer::default().push(s)
}

/// Parses a broker-delivered `backmux msg` header:
/// `[msg from <sender> to <target>...] <body>`.
/// Callers must only invoke this for updates carrying `_meta.backmux.msg` so
/// user-typed text starting with `"[msg from ..."` is never misclassified.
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

/// Formats a file path (with optional `:line` suffix) cleanly for display:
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

/// Replaces `../...` or absolute path tokens inside file-oriented tool titles
/// (`read`, `edit`, `delete`, `move`) with their clean display form. Never
/// rewrites `execute` or `search` titles so shell/grep patterns stay verbatim.
pub fn format_title_paths(kind: &str, title: &str, cwd: &Path, home: Option<&Path>) -> String {
    if !matches!(kind, "read" | "edit" | "delete" | "move") {
        return title.to_string();
    }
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

/// Formats a `backmux_msg` MCP tool's JSON result (`{"status":"sent"}` or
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

/// Styles a `sep`-delimited key-hint bar (`"Enter Start · Esc Close"`) with
/// bold Cyan trigger keys and soft Gray action labels.
pub fn styled_key_hints(text: &str, sep: &str) -> ratatui::text::Line<'static> {
    use ratatui::{
        style::{Color, Modifier, Style},
        text::{Line, Span},
    };
    let key_st = Style::new().fg(Color::Cyan).add_modifier(Modifier::BOLD);
    let act_st = Style::new().fg(Color::Gray);
    let sep_st = Style::new().fg(Color::DarkGray);
    let mut spans = Vec::new();
    for (idx, part) in text.split(sep).enumerate() {
        let part = part.trim();
        if part.is_empty() {
            continue;
        }
        if !spans.is_empty() || idx > 0 {
            spans.push(Span::styled(sep.to_string(), sep_st));
        }
        // Handle multi-key prefixes like "Up/Down or j/k move" or "Enter start".
        let split_at = if let Some(rest) = part.strip_prefix("Up/Down or j/k ") {
            Some(("Up/Down or j/k", rest))
        } else {
            part.split_once(' ')
        };
        if let Some((key, action)) = split_at {
            spans.push(Span::styled(key.to_string(), key_st));
            spans.push(Span::styled(format!(" {action}"), act_st));
        } else {
            spans.push(Span::styled(part.to_string(), act_st));
        }
    }
    Line::from(spans)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sanitizes_osc_csi_and_control_bytes() {
        let evil = "ok\x1b]0;PWNED\x07 \x1b[31mred\x1b[0m\tcol\r\nnext\x08!";
        let clean = sanitize_agent_text(evil);
        assert_eq!(clean, "ok red    col\nnext!");
        assert!(!clean.contains('\x1b') && !clean.contains('\x07') && !clean.contains('\x08'));
    }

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
    fn formats_file_tool_paths_but_leaves_execute_commands_verbatim() {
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
            format_title_paths("read", "Read ../../../../home/rich/.config/backmux/msg.json", cwd, home),
            "Read ~/.config/backmux/msg.json"
        );
        assert_eq!(
            format_title_paths("execute", "cd /tmp && rm -rf /work/build", cwd, home),
            "cd /tmp && rm -rf /work/build"
        );
        assert_eq!(
            format_title_paths("execute", "grep -rn /TODO/ src", cwd, home),
            "grep -rn /TODO/ src"
        );
        assert_eq!(
            format_title_paths("search", "grep -rn /TODO/ src", cwd, home),
            "grep -rn /TODO/ src"
        );
    }

    #[test]
    fn stateful_sanitizer_handles_split_chunks_c1_ecma48_csi_and_unterminated_osc() {
        let mut san = AgentTextSanitizer::default();
        assert_eq!(san.push("hi \x1b["), "hi ");
        assert_eq!(san.push("1mRED"), "RED");
        assert_eq!(san.push("\u{009B}31mCLEAN"), "CLEAN");
        assert_eq!(san.push("\x1b]0;PWNED\nkept"), "\nkept");
        // Non-ASCII byte inside CSI aborts CSI and is emitted normally (ECMA-48).
        assert_eq!(sanitize_agent_text("x\x1b[中文中文 rest"), "x中文中文 rest");
    }

    #[test]
    fn all_agent_text_surfaces_strip_esc_bel_and_c1_csi() {
        use serde_json::json;
        let poison = "\x1b]0;PWNED\x07\x1b[31m\u{009B}32mok";
        let check = |s: &str| {
            assert!(!s.contains('\x1b') && !s.contains('\x07') && !s.contains('\u{009B}'), "leaked control in {s:?}");
            assert!(s.contains("ok"), "lost text in {s:?}");
        };

        // 1. Plan entries
        let mut plan = super::super::plan_view::Plan::default();
        plan.replace(&json!({"entries": [{"content": poison, "status": "in_progress"}]}));
        check(&plan.entries()[0].content);

        // 2. Tool rawInput.command
        let tc = super::super::tools::ToolCall::from_update(&json!({
            "toolCallId": "t1", "kind": "execute", "rawInput": {"command": poison}
        }));
        check(tc.subject().as_deref().unwrap());

        // 3. Permission option names
        let pb = super::super::permission::PermissionBox::new(
            json!(1),
            &json!({"toolCall": {"title": poison}, "options": [{"optionId": "a", "name": poison, "kind": "allow_once"}]}),
            None,
        );
        check(&pb.options[0].name);

        // 4. Harness command names, descriptions, hints
        let cmds = super::super::registry::HarnessCommand::parse_list(
            "fake",
            &json!([{"name": poison, "description": poison, "input": {"hint": poison}}]),
        );
        check(&cmds[0].name);
        check(&cmds[0].description);
        check(&cmds[0].usage);

        // 5. Diff panel paths and lines
        let mut diffs = super::super::diff_files::SessionDiffs::default();
        diffs.note(&json!({"content": [{"type": "diff", "path": poison, "oldText": "a\n", "newText": format!("{poison}\n")}]}));
        check(&diffs.files()[0].path);
        let rendered_diff: String = super::super::diff_view::diff_lines(&diffs.files()[0].diff)
            .iter()
            .map(ToString::to_string)
            .collect();
        check(&rendered_diff);

        // 6. Session config option names and values
        let mut cfg = super::super::session_config::ConfigOptions::default();
        cfg.replace(Some(&json!([{"id": "m", "name": poison, "category": "model", "currentValue": "v", "options": [{"value": "v", "name": poison}]}])));
        check(&cfg.option_name("m"));
        check(cfg.current_name("model").as_deref().unwrap());
        check(cfg.current_name_of("m").as_deref().unwrap());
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
