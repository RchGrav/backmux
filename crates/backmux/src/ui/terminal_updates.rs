//! Display-only ACP terminals never receive input. Decode each base64 unit
//! separately and carry incomplete UTF-8 and escape sequences across units.
use super::{
    commands::TranscriptEntry,
    format_ui::{sanitize_agent_text, AgentTextSanitizer},
    input_wrap::wrap_styled_lines,
    tool_activity::{self, Activity},
    transcript_view::{DetailItem, DetailedTranscript},
};
use base64::prelude::*;
use ratatui::text::Line;
use serde_json::Value;
use std::collections::{BTreeSet, HashMap};

// Limit retained display text. The raw stream remains in the broker log.
const RETAIN: usize = 2 * 1024 * 1024;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TerminalOutput {
    label: String,
    command: Option<String>,
    activity: Option<Activity>,
    successful: bool,
    cwd: Option<String>,
    size: Option<(u16, u16)>,
    exit: Option<String>,
    metadata: Value,
    text: String,
    decoder: crate::utf8::Decoder,
    sanitizer: AgentTextSanitizer,
    truncated: bool,
    invalid: bool,
}

impl TerminalOutput {
    fn decode(&mut self, encoded: &Value) {
        let Some(bytes) = encoded
            .as_str()
            .and_then(|s| BASE64_STANDARD.decode(s).ok())
        else {
            self.invalid = true;
            return;
        };
        let text = self.decoder.push(bytes, false);
        self.text.push_str(&self.sanitizer.push(&text));
        if self.text.len() > RETAIN {
            let mut cut = self.text.len() - RETAIN * 7 / 8;
            while !self.text.is_char_boundary(cut) {
                cut += 1;
            }
            self.text.drain(..cut);
            self.truncated = true;
        }
    }

    fn apply(&mut self, u: &Value) {
        if u["sessionUpdate"] == "terminal_output_chunk" {
            self.decode(&u["data"]);
            return;
        }
        if let Some(v) = u.get("command") {
            self.command = v.as_str().map(sanitize_agent_text);
            if let Some(cmd) = &self.command {
                self.activity = tool_activity::script(cmd, 0);
            }
        }
        if let Some(v) = u.get("cwd") {
            self.cwd = v.as_str().map(sanitize_agent_text);
        }
        if let Some(v) = u.get("size") {
            let cells = |n: &Value| {
                n.as_u64()
                    .and_then(|n| u16::try_from(n).ok())
                    .filter(|n| *n > 0)
            };
            self.size = cells(&v["cols"]).zip(cells(&v["rows"]));
        }
        if let Some(v) = u.get("_meta") {
            crate::acp::activity::patch_meta(&mut self.metadata, v);
        }
        if let Some(out) = u.get("output") {
            self.text.clear();
            self.sanitizer.reset();
            self.decoder = Default::default();
            self.truncated = false;
            self.invalid = false;
            if !out.is_null() {
                self.decode(&out["data"]);
            }
        }
        if let Some(status) = u.get("exitStatus") {
            self.successful = status["exitCode"] == 0 && status["signal"].is_null();
            self.exit = status.as_object().map(|_| {
                let mut details = Vec::new();
                if let Some(code) = status["exitCode"].as_i64() {
                    details.push(format!("exit {code}"));
                }
                if let Some(signal) = status["signal"].as_str() {
                    details.push(sanitize_agent_text(signal));
                }
                if details.is_empty() {
                    "exited".into()
                } else {
                    details.join(" · ")
                }
            });
        }
    }

    pub(super) fn hidden(&self) -> bool {
        self.activity == Some(Activity::Internal) && (self.exit.is_none() || self.successful)
    }

    fn heading(&self) -> String {
        let mut label = self.label.clone();
        if let Some(action) = &self.activity {
            label.push_str(" · ");
            label.push_str(action.label(self.successful));
        } else if let Some(cmd) = &self.command {
            label.push_str(&format!(" · {cmd}"));
        }
        if let Some(exit) = &self.exit {
            label.push_str(&format!(" · {exit}"));
        }
        label
    }

    fn tail(&self, cols: u16) -> Vec<String> {
        if self.activity.is_some() {
            return Vec::new();
        }
        let (w, h) = self.size.unwrap_or((cols, 3));
        let count = usize::from(h.min(3));
        let limit = usize::from(w.min(cols).max(1)) * 4;
        let mut tail: Vec<_> = self
            .text
            .lines()
            .rev()
            .take(count)
            .map(|s| {
                let mut i = s.len().saturating_sub(limit);
                while !s.is_char_boundary(i) {
                    i += 1;
                }
                let s = &s[i..];
                super::tool_view::truncate_to_width(s, usize::from(w.min(cols)))
            })
            .collect();
        tail.reverse();
        tail
    }

    pub(super) fn lines(&self, width: u16) -> Vec<Line<'static>> {
        if self.activity.is_some() {
            return wrap_styled_lines(&[Line::from(self.heading())], width);
        }
        let mut title = self.heading();
        if let Some((w, h)) = self.size {
            title.push_str(&format!(" · {w}×{h}"));
        }
        let mut header = vec![Line::from(title)];
        if let Some(cwd) = &self.cwd {
            header.push(Line::from(cwd.clone()));
        }
        if self.invalid {
            header.push(Line::from("The agent sent invalid terminal data."));
        }
        if self.truncated {
            header.push(Line::from("Earlier output is in the broker log."));
        }
        let mut rows = wrap_styled_lines(&header, width);
        let columns = self.size.map_or(width, |(w, _)| w.min(width));
        for line in self.text.lines() {
            rows.extend(wrap_styled_lines(&[Line::from(line.to_owned())], columns));
        }
        rows
    }
}

#[derive(Clone, Debug, Default)]
pub(super) struct Terminals {
    positions: HashMap<(String, String), usize>,
    live: BTreeSet<usize>,
}

impl DetailedTranscript {
    pub(super) fn terminal(&mut self, sid: &str, prefix: &str, u: &Value) -> Vec<TranscriptEntry> {
        let Some(id) = u["terminalId"].as_str() else {
            return Vec::new();
        };
        let i = *self
            .terminals
            .positions
            .entry((sid.into(), id.into()))
            .or_insert_with(|| {
                let i = self.items.len();
                let label = format!("{prefix}Terminal {}", sanitize_agent_text(id));
                self.items
                    .push(DetailItem::Terminal(Box::new(TerminalOutput {
                        label,
                        ..Default::default()
                    })));
                i
            });
        let DetailItem::Terminal(output) = &mut self.items[i] else {
            unreachable!()
        };
        let previous = output.exit.clone();
        let invalid = output.invalid;
        output.apply(u);
        let mut entries = Vec::new();
        if output.invalid && !invalid {
            entries.push(TranscriptEntry::Notice(format!(
                "{} received invalid data.",
                output.label
            )));
        }
        if output.hidden() {
            self.terminals.live.remove(&i);
        } else if output.exit.is_some() {
            self.terminals.live.remove(&i);
            if output.exit != previous {
                entries.push(TranscriptEntry::Dim(output.heading()));
                for line in output.tail(120) {
                    entries.push(TranscriptEntry::Plain(format!("  {line}")));
                }
            }
        } else {
            self.terminals.live.insert(i);
        }
        entries
    }

    pub(super) fn live_terminal(&self, width: u16) -> Vec<Line<'static>> {
        let Some(i) = self.terminals.live.last() else {
            return Vec::new();
        };
        let DetailItem::Terminal(output) = &self.items[*i] else {
            unreachable!()
        };
        let mut rows = vec![Line::from(output.heading())];
        rows.extend(output.tail(width).into_iter().map(Line::from));
        wrap_styled_lines(&rows, width)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn backmux_terminal_updates_preserve_exit_without_showing_output() {
        let mut dt = DetailedTranscript::default();
        for (id, cmd) in [
            ("h", "backmux help run"),
            ("r", "backmux run -d -- example"),
        ] {
            dt.terminal(
                "s",
                "",
                &json!({"terminalId":id, "command":cmd,
                "output":{"data":BASE64_STANDARD.encode("internal output")}}),
            );
            let live = dt.live_terminal(80);
            assert_eq!(live.is_empty(), id == "h");
            assert!(!format!("{live:?}").contains("internal output"));
            let result = dt.terminal(
                "s",
                "",
                &json!({"terminalId":id,"exitStatus":{"exitCode":0}}),
            );
            assert_eq!(result.is_empty(), id == "h");
        }
        let text = format!("{:?}", dt.render_lines(100));
        assert!(text.contains("Started a background process") && text.contains("exit 0"));
        assert!(!text.contains("internal output") && !text.contains("example"));
        assert!(!text.contains("Terminal h"));
    }

    #[test]
    fn split_sequences_replacements_exit_and_late_data() {
        let mut dt = DetailedTranscript::default();
        let apply = |dt: &mut DetailedTranscript, mut u: Value| {
            u["terminalId"] = json!("box");
            dt.terminal("s", "", &u)
        };
        let chunk = |bytes: &[u8]| json!({"sessionUpdate":"terminal_output_chunk","data":BASE64_STANDARD.encode(bytes)});
        apply(&mut dt, chunk(b"old\x1b]0;hidden"));
        apply(
            &mut dt,
            json!({"command":"make","size":{"cols":6,"rows":5},"output":{"data":"TmV3IA=="}}),
        );
        apply(&mut dt, chunk(b"\xe2\x9c"));
        apply(&mut dt, chunk(b"\x93\x1b["));
        apply(&mut dt, chunk(b"31m!\x1b[0m\r\n"));
        assert_eq!(dt.live_terminal(28)[1].to_string(), "New ✓!");
        let end = apply(&mut dt, json!({"exitStatus":{"exitCode":0}}));
        assert!(format!("{end:?}").contains("exit 0"));
        assert!(dt.live_terminal(28).is_empty());
        apply(&mut dt, chunk(b"late"));
        let printed = format!("{:?}", dt.render_lines(50));
        assert!(printed.contains("late") && printed.contains("6×5") && !printed.contains("hidden"));
        apply(
            &mut dt,
            json!({"command":null,"size":null,"exitStatus":null,"output":null}),
        );
        assert_eq!(dt.live_terminal(28).len(), 1);
        let invalid = apply(&mut dt, json!({"output":{"data":"!"}}));
        assert!(format!("{invalid:?}").contains("invalid data"));
    }
}
