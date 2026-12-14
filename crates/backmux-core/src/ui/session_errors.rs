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
    "Sign in to this agent from a shell, then run /agent again.".to_string()
}

/// Formats an agent JSON-RPC error (sanitized) plus a sign-in hint when auth is required.
pub(super) fn format_agent_error_entries(
    harness: &str,
    code: Option<i64>,
    message: &str,
) -> Vec<TranscriptEntry> {
    let clean = sanitize_agent_text(message);
    let message = clean.trim_end_matches('.');
    let text = match code {
        Some(c) => format!("Agent error · {message} ({c})."),
        None => format!("Agent error · {message}."),
    };
    let mut entries = vec![TranscriptEntry::Notice(text)];
    if is_auth_required_rpc(code, &clean, None) {
        entries.push(TranscriptEntry::Notice(login_hint_for_harness(harness)));
    }
    entries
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
        self.startup_error_shown = true;
        let mut entries = self.stream.end_turn();
        entries.extend(format_agent_error_entries(&self.target.harness, code, message));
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
}
