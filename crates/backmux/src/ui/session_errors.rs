//! Startup/handshake RPC error inspection, disconnect formatting, and
//! harness-specific sign-in hints for `Session`.

use std::collections::HashSet;
use std::fs::File;
use std::io::{BufRead, BufReader};
use std::path::Path;

use serde_json::Value;

use super::commands::TranscriptEntry;
use super::format_ui::sanitize_agent_text;
use super::session::{blank, Effect, Session};
use crate::acp::event_log::{latest_segment, segment_path};
use crate::acp::harnesses::find_harness;
use crate::acp::probe::is_auth_required_rpc;
use crate::acp::sock::broker_event_log_path;

/// Returns a concise sign-in instruction for `harness` (e.g. `agy login`).
pub(super) fn login_hint_for_harness(harness: &str) -> String {
    if let Some(spec) = find_harness(harness) {
        if spec.login_args.is_empty() {
            return format!("Run '{}' to sign in.", spec.name);
        }
        return format!("Run '{} {}' to sign in.", spec.name, spec.login_args.join(" "));
    }
    "Open /agent, select the agent and press p for sign-in and vault keys.".into()
}

/// Extracts an embedded `(code, body)` from `"ACP RPC error (<code>): <body>"`
/// messages emitted by broker startup failures.
fn extract_embedded_rpc(raw: &str) -> (Option<i64>, &str) {
    let trimmed = raw.trim();
    let Some(rest) = trimmed.strip_prefix("ACP RPC error (") else {
        return (None, trimmed);
    };
    let Some((num, tail)) = rest.split_once(')') else {
        return (None, trimmed);
    };
    let Ok(code) = num.trim().parse::<i64>() else {
        return (None, trimmed);
    };
    let body = tail.trim_start_matches(':').trim();
    (Some(code), body)
}

/// Strips raw ACP adapter stderr banners and JSON-RPC request dumps so the
/// user sees one concise diagnostic line instead of multi-line transport noise.
fn clean_diagnostic_summary(raw: &str) -> String {
    let mut text = sanitize_agent_text(raw);
    for marker in [
        "[acp] starting ACP mode",
        "Error handling request {",
        "{\"jsonrpc\"",
        "{ id:",
        "{  id:",
    ] {
        if let Some(idx) = text.find(marker) {
            text.truncate(idx);
        }
    }
    let first_line = text
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or("")
        .trim_end_matches(['.', ':', ';', ' ']);
    let mut out = String::new();
    for ch in first_line.chars() {
        if out.chars().count() >= 160 {
            out.push('…');
            break;
        }
        out.push(ch);
    }
    out
}

/// Operation that produced an agent JSON-RPC error so failures are attributed accurately.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum ErrorContext {
    Startup,
    Prompt,
    SetConfig(String),
    SetPolicy,
    CancelActivity(String),
    TakeControl,
}

/// Formats a broker `startup_failed` message as one concise, harness-specific
/// actionable notice (never dumping raw `session/new` JSON-RPC or stderr).
pub(super) fn format_startup_failed_entries(
    harness: &str,
    routed_provider: Option<&str>,
    raw_message: &str,
) -> Vec<TranscriptEntry> {
    let (embedded_code, body) = extract_embedded_rpc(raw_message);
    format_agent_error_with_context(
        harness,
        routed_provider,
        embedded_code,
        body,
        &ErrorContext::Startup,
    )
}

fn is_http_key_auth_failure(message: &str) -> bool {
    let lower = message.to_ascii_lowercase();
    lower.contains("invalid api key")
        || lower.contains("incorrect api key")
        || lower.contains("invalid_api_key")
        || lower.contains("invalid x-api-key")
        || lower.contains("http 401")
        || lower.contains("status 401")
        || lower.contains("401 unauthorized")
}

/// Formats a startup agent JSON-RPC error as one concise, actionable notice.
#[cfg_attr(not(test), allow(dead_code))]
pub(super) fn format_agent_error_entries(
    harness: &str,
    routed_provider: Option<&str>,
    code: Option<i64>,
    message: &str,
) -> Vec<TranscriptEntry> {
    format_agent_error_with_context(
        harness,
        routed_provider,
        code,
        message,
        &ErrorContext::Startup,
    )
}

/// Formats an agent JSON-RPC error with explicit operation context so unrelated
/// RPC failures are never misattributed to sign-in, startup, or adapter crashes.
pub(super) fn format_agent_error_with_context(
    harness: &str,
    routed_provider: Option<&str>,
    code: Option<i64>,
    message: &str,
    ctx: &ErrorContext,
) -> Vec<TranscriptEntry> {
    let (embedded_code, body) = extract_embedded_rpc(message);
    let code = code.or(embedded_code);
    let clean = clean_diagnostic_summary(body);
    let name = sanitize_agent_text(harness);
    let label = if name.is_empty() { "This agent" } else { name.as_str() };

    let auth_failed = if matches!(ctx, ErrorContext::Startup) {
        is_auth_required_rpc(code, &clean, None) || is_http_key_auth_failure(&clean)
    } else {
        is_auth_required_rpc(None, &clean, None) || is_http_key_auth_failure(&clean)
    };
    if auth_failed {
        let code_tag = code.map_or_else(String::new, |c| format!(" ({c})"));
        let detail = if clean.is_empty() {
            "Authentication required".to_string()
        } else {
            clean.clone()
        };
        let msg = if let Some(provider) = routed_provider {
            let prov = sanitize_agent_text(provider);
            let lower = clean.to_ascii_lowercase();
            if lower.contains("api key")
                || lower.contains("api_key")
                || lower.contains("x-api-key")
                || lower.contains("401")
                || lower.contains("unauthorized")
                || lower.contains("bearer")
            {
                format!(
                    "{prov} rejected the API key for {label} ({detail}{code_tag}). Update the vault key with /secret, or run /agent to adjust provider settings."
                )
            } else if crate::bmux::gateway::harness::verified_proxy(harness) {
                format!(
                    "{label} asked for sign-in despite Backmux's {prov} proxy route ({detail}{code_tag}). Check the {prov} vault key (/secret) or run /agent to review provider settings."
                )
            } else {
                format!(
                    "{label} rejected Backmux's {prov} proxy settings ({detail}{code_tag}). Run /agent to choose a proxy-supported harness or switch to Direct login."
                )
            }
        } else {
            let hint = login_hint_for_harness(harness);
            if find_harness(harness).is_some() {
                return vec![TranscriptEntry::Notice(format!("{label} needs sign-in ({detail}{code_tag}).")),
                    TranscriptEntry::Notice(hint)];
            } else if matches!(ctx,ErrorContext::Startup){
                format!("{label} requested sign-in at startup.")
            } else {
                format!("{label} needs sign-in. {hint}")
            }
        };
        return vec![TranscriptEntry::Notice(msg)];
    }

    if is_adapter_crash_rpc(ctx, code, &clean) {
        let lower = clean.to_ascii_lowercase();
        let why = if lower.contains("stream was destroyed")
            || lower.contains("write after end")
            || lower.contains("broken pipe")
        {
            "adapter stream closed".to_string()
        } else if clean.is_empty() {
            "internal adapter error".to_string()
        } else {
            clean
        };
        return vec![TranscriptEntry::Notice(format!(
            "{label} stopped unexpectedly before replying ({why}). Run /agent to retry or switch harnesses (for example Claude Code, Codex, or OpenCode)."
        ))];
    }

    let detail = if clean.is_empty() {
        if matches!(ctx, ErrorContext::Startup) {
            "startup failed".to_string()
        } else {
            "request failed".to_string()
        }
    } else {
        clean
    };
    let code_tag = code.map_or_else(String::new, |c| format!(" ({c})"));
    let text = match ctx {
        ErrorContext::SetConfig(opt) if code == Some(-32601) => {
            format!("Could not change {opt}: {label} does not support that setting ({detail}{code_tag}).")
        }
        ErrorContext::SetConfig(opt) => format!("Could not change {opt}: {detail}{code_tag}."),
        ErrorContext::SetPolicy => format!("Could not update permission policy: {detail}{code_tag}."),
        ErrorContext::CancelActivity(target) => format!("Could not cancel {target}: {detail}{code_tag}."),
        ErrorContext::TakeControl => format!("Could not take control: {detail}{code_tag}."),
        ErrorContext::Startup | ErrorContext::Prompt => format!("Agent error · {detail}{code_tag}."),
    };
    vec![TranscriptEntry::Notice(text)]
}

fn is_adapter_crash_rpc(ctx: &ErrorContext, code: Option<i64>, message: &str) -> bool {
    let lower = message.to_ascii_lowercase();
    lower.contains("stream was destroyed")
        || lower.contains("broken pipe")
        || lower.contains("write after end")
        || lower.contains("connection reset")
        || lower.contains("adapter exited")
        || (matches!(ctx, ErrorContext::Startup) && code == Some(-32603) && message.is_empty())
}

/// Reads the broker's latest `.acp.<N>` event log segment and returns any
/// startup/handshake JSON-RPC error `(code, message)` for `initialize`,
/// `session/new`, `session/load`, or `session/resume`. Stops once startup
/// succeeded so an old prompt error on a long-running broker is never
/// misattributed to startup.
pub(super) fn last_broker_rpc_error(store: &Path, broker_id: &str) -> Option<(Option<i64>, String)> {
    let base = broker_event_log_path(store, broker_id).ok()?;
    let seg = latest_segment(&base).ok()??;
    let file = File::open(segment_path(&base, seg)).ok()?;
    let mut startup_ids: HashSet<i64> = HashSet::new();
    let mut session_ids: HashSet<i64> = HashSet::new();
    let mut found = None;
    for line in BufReader::new(file).lines().map_while(Result::ok) {
        let Ok(rec) = serde_json::from_str::<Value>(&line) else {
            continue;
        };
        let dir = rec.get("dir").and_then(Value::as_str).unwrap_or("");
        let msg = &rec["msg"];
        if dir == "c2a" {
            let method = msg.get("method").and_then(Value::as_str).unwrap_or("");
            if let Some(id) = msg.get("id").and_then(Value::as_i64) {
                if matches!(method, "initialize" | "session/new" | "session/load" | "session/resume") {
                    startup_ids.insert(id);
                }
                if matches!(method, "session/new" | "session/load" | "session/resume") {
                    session_ids.insert(id);
                }
            }
            continue;
        }
        if dir != "a2c" {
            continue;
        }
        let Some(resp_id) = msg.get("id").and_then(Value::as_i64) else {
            continue;
        };
        if !startup_ids.contains(&resp_id) {
            continue;
        }
        if let Some(err) = msg.get("error") {
            let code = err.get("code").and_then(Value::as_i64);
            found = Some((code, crate::acp::error::rpc_message(err)));
        } else if session_ids.contains(&resp_id) && msg.get("result").is_some() {
            // Startup session succeeded; ignore any later runtime errors.
            return None;
        }
    }
    found
}

impl Session {
    pub(super) fn record_startup_error(&mut self, code: Option<i64>, message: &str) {
        self.startup_error_shown = true;
        let (embedded, body) = extract_embedded_rpc(message);
        self.needs_signin = self.target.machine.is_none() && self.route().is_none()
            && (is_auth_required_rpc(code.or(embedded), body, None) || is_http_key_auth_failure(body));
    }

    // A rejected turn can leave the broker and the ACP session open. A
    // generic -32000 during a turn can also mean the agent is busy.
    pub(super) fn record_prompt_error(&mut self, message: &str, error: &Value) {
        if self.target.machine.is_some() || self.route().is_some() || !self.controlling() {
            return;
        }
        self.needs_signin |= is_auth_required_rpc(None, message, error.get("data"))
            || is_http_key_auth_failure(message)
            || error.pointer("/data/errorKind").and_then(Value::as_str) == Some("authentication_failed");
    }

    /// Some harnesses stream the diagnosis with an explicit error label
    /// before sending the same detail in their final response.
    pub(super) fn streamed_error(&self, message: &str) -> bool {
        use super::transcript_view::DetailItem;
        let Some(DetailItem::AgentMessage(text)) = self.transcript.items().last() else {
            return false;
        };
        text.trim_end().lines().next_back().is_some_and(|line| {
            line.trim_start().strip_prefix("[error] ").is_some_and(|s| s == message)
        })
    }

    /// The connection to the broker ended.
    pub fn closed(&mut self, why: &str) -> Vec<Effect> {
        self.prompts_running = 0;
        self.agent_turn = false;
        self.cancelling = false;
        self.turn_started_at = None;
        if !self.is_joined() && self.startup_error_shown {
            return Vec::new();
        }
        let mut entries = self.stream.end_turn();
        entries.push(TranscriptEntry::Notice(format!(
            "The connection to agent {} ended: {}",
            self.target.broker_id,
            sanitize_agent_text(why)
        )));
        vec![Effect::Print(entries)]
    }

    /// The connection ended during startup and the broker's event log recorded
    /// a JSON-RPC error (e.g. `-32000: Authentication required`).
    pub fn closed_with_error(&mut self, code: Option<i64>, message: &str) -> Vec<Effect> {
        self.prompts_running = 0;
        self.agent_turn = false;
        self.cancelling = false;
        self.turn_started_at = None;
        self.record_startup_error(code, message);
        let mut entries = self.stream.end_turn();
        let routed = self.route().map(|r| r.provider.as_str());
        entries.extend(format_agent_error_entries(
            &self.target.harness,
            routed,
            code,
            message,
        ));
        entries.push(blank());
        vec![Effect::Print(entries)]
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::session::SessionTarget;

    fn mk_session(harness: &str) -> Session {
        Session::new(SessionTarget {
            broker_id: "a1b2c3d4e5f6".into(),
            harness: harness.into(),
            machine: None,
            cwd: "/tmp".into(),
            want_control: true,
            client_name: "tester's interface".into(),
            desired_policy: None,
        })
    }

    #[test]
    fn auth_error_on_initialize_shows_rpc_error_and_login_hint_and_suppresses_generic_close() {
        let mut s = mk_session("antigravity-acp");
        let _ = s.start();
        let effects = s.handle_line(
            r#"{"jsonrpc":"2.0","id":1,"error":{"code":-32000,"message":"Authentication required"}}"#,
        );
        let text: String = effects
            .into_iter()
            .flat_map(|e| match e {
                Effect::Print(v) => v,
                Effect::Send(_) => vec![],
            })
            .map(|e| format!("{e:?}"))
            .collect::<Vec<_>>()
            .join("\n");
        assert!(text.contains("Authentication required (-32000)"), "{text}");
        assert!(text.contains("Run 'agy login' to sign in."), "{text}");
        assert!(s.startup_error_shown());
        assert!(
            s.closed("the broker closed the connection").is_empty(),
            "generic close must not bury startup auth error"
        );
    }

    #[test]
    fn startup_error_event_surfaces_claude_login_hint() {
        let mut s = mk_session("claude-acp");
        let effects = s.handle_line(
            r#"{"jsonrpc":"2.0","method":"_backmux/event","params":{"event":{"type":"startup_error","code":-32000,"message":"Authentication required"}}}"#,
        );
        let text: String = effects
            .into_iter()
            .flat_map(|e| match e {
                Effect::Print(v) => v,
                Effect::Send(_) => vec![],
            })
            .map(|e| format!("{e:?}"))
            .collect::<Vec<_>>()
            .join("\n");
        assert!(text.contains("Authentication required (-32000)"), "{text}");
        assert!(text.contains("Run 'claude auth login' to sign in."), "{text}");
    }

    #[test]
    fn startup_error_strips_ansi_and_osc_escape_sequences() {
        let mut s = mk_session("antigravity-acp");
        let effects = s.handle_line(
            r#"{"jsonrpc":"2.0","method":"_backmux/event","params":{"event":{"type":"startup_error","code":-32000,"message":"\u001b[3;1HINJECTED-ROW3 \u001b]0;TITLE\u0007Authentication required"}}}"#,
        );
        let text: String = effects
            .into_iter()
            .flat_map(|e| match e {
                Effect::Print(v) => v,
                Effect::Send(_) => vec![],
            })
            .map(|e| format!("{e:?}"))
            .collect::<Vec<_>>()
            .join("\n");
        assert!(!text.contains("\x1b"), "escape sequence survived: {text}");
        assert!(!text.contains("TITLE"), "OSC payload survived: {text}");
        assert!(text.contains("INJECTED-ROW3"), "{text}");
    }

    #[test]
    fn last_broker_rpc_error_ignores_post_startup_prompt_errors_and_missing_code() {
        let dir = std::env::temp_dir().join(format!("bm-evlog-err-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let logs = dir.join("logs");
        std::fs::create_dir_all(&logs).unwrap();
        let seg = logs.join("abc123def456.acp.1");
        std::fs::write(
            &seg,
            concat!(
                r#"{"seq":1,"ts_ms":1,"dir":"c2a","msg":{"jsonrpc":"2.0","id":1,"method":"initialize"}}"#, "\n",
                r#"{"seq":2,"ts_ms":2,"dir":"a2c","msg":{"jsonrpc":"2.0","id":1,"result":{"protocolVersion":1}}}"#, "\n",
                r#"{"seq":3,"ts_ms":3,"dir":"c2a","msg":{"jsonrpc":"2.0","id":2,"method":"session/new"}}"#, "\n",
                r#"{"seq":4,"ts_ms":4,"dir":"a2c","msg":{"jsonrpc":"2.0","id":2,"result":{"sessionId":"s1"}}}"#, "\n",
                r#"{"seq":5,"ts_ms":5,"dir":"c2a","msg":{"jsonrpc":"2.0","id":3,"method":"session/prompt"}}"#, "\n",
                r#"{"seq":6,"ts_ms":6,"dir":"a2c","msg":{"jsonrpc":"2.0","id":3,"error":{"message":"late error"}}}"#, "\n",
            ),
        )
        .unwrap();
        assert_eq!(last_broker_rpc_error(&dir, "abc123def456"), None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn adapter_internal_error_and_raw_auth_dump_produce_single_actionable_notice() {
        let entries = format_agent_error_entries(
            "amp-acp",
            None,
            Some(-32603),
            "Internal error: Cannot call write after a stream was destroyed",
        );
        assert_eq!(entries.len(), 1);
        let TranscriptEntry::Notice(ref msg) = entries[0] else {
            panic!("expected notice");
        };
        assert!(msg.contains("amp-acp") && msg.contains("adapter stream closed") && msg.contains("/agent"), "{msg}");
        assert!(!msg.contains("-32603") && !msg.contains("Cannot call write"), "{msg}");

        let raw_cline_dump = concat!(
            "ACP RPC error (-32000): Authentication required: Call authenticate before starting a session: ",
            "[acp] starting ACP mode over stdio…Error handling request {  id: 2,  jsonrpc: \"2.0\",  ",
            "method: \"session/new\",  params: {    cwd: \"/home/rich/backmux\"  }}"
        );
        let routed = format_startup_failed_entries("cline", Some("venice"), raw_cline_dump);
        assert_eq!(routed.len(), 1);
        let TranscriptEntry::Notice(ref rmsg) = routed[0] else {
            panic!("expected notice");
        };
        assert!(rmsg.contains("cline") && rmsg.contains("venice") && rmsg.contains("/agent"), "{rmsg}");
        assert!(!rmsg.contains("session/new") && !rmsg.contains("[acp] starting"), "{rmsg}");

        // Direct startup_failed followed by startup_error must emit only once.
        let mut s = mk_session("cline");
        let first = s.handle_line(&serde_json::json!({
            "jsonrpc": "2.0",
            "method": "_backmux/event",
            "params": {"event": {"type": "startup_failed", "message": raw_cline_dump}}
        }).to_string());
        assert!(!first.is_empty());
        assert!(s.startup_error_shown());
        let dup = s.handle_line(
            r#"{"jsonrpc":"2.0","method":"_backmux/event","params":{"event":{"type":"startup_error","code":-32000,"message":"Authentication required"}}}"#,
        );
        assert!(dup.is_empty(), "duplicate startup_error must be suppressed: {dup:?}");
    }

    #[test]
    fn non_startup_32601_32603_and_32000_are_not_misattributed() {
        let unsupported = format_agent_error_with_context(
            "opencode",
            None,
            Some(-32601),
            "Method not found",
            &ErrorContext::SetConfig("Model".into()),
        );
        let TranscriptEntry::Notice(ref msg) = unsupported[0] else { panic!() };
        assert!(msg.contains("Could not change Model") && msg.contains("does not support"), "{msg}");
        assert!(!msg.contains("stopped unexpectedly"), "{msg}");

        let upstream_429 = format_agent_error_with_context(
            "opencode",
            Some("openrouter"),
            Some(-32603),
            "HTTP 429 rate limit exceeded",
            &ErrorContext::Prompt,
        );
        let TranscriptEntry::Notice(ref msg) = upstream_429[0] else { panic!() };
        assert!(msg.contains("Agent error · HTTP 429"), "{msg}");
        assert!(!msg.contains("stopped unexpectedly"), "{msg}");

        let busy_32000 = format_agent_error_with_context(
            "opencode",
            Some("openrouter"),
            Some(-32000),
            "turn already active",
            &ErrorContext::Prompt,
        );
        let TranscriptEntry::Notice(ref msg) = busy_32000[0] else { panic!() };
        assert!(msg.contains("Agent error · turn already active (-32000)"), "{msg}");
        assert!(!msg.contains("sign-in") && !msg.contains("Authentication"), "{msg}");

        let bad_key = format_agent_error_with_context(
            "opencode",
            Some("openrouter"),
            Some(-32000),
            "HTTP 401 Invalid API key",
            &ErrorContext::Prompt,
        );
        let TranscriptEntry::Notice(ref msg) = bad_key[0] else { panic!() };
        assert!(msg.contains("openrouter rejected the API key") && msg.contains("/secret"), "{msg}");
        assert!(!msg.contains("proxy-verified harness"), "{msg}");

        let empty_prompt_err = format_agent_error_with_context(
            "opencode",
            None,
            Some(-32001),
            "",
            &ErrorContext::Prompt,
        );
        let TranscriptEntry::Notice(ref msg) = empty_prompt_err[0] else { panic!() };
        assert!(msg.contains("request failed") && !msg.contains("startup failed"), "{msg}");
    }
}
