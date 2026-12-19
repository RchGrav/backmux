//! Attribute updates to announced child sessions. A child's state or prompt
//! never drives the parent session's input queue.
use super::{
    commands::TranscriptEntry,
    format_ui::sanitize_agent_text,
    session::{notice, Effect, Pending, Session},
    tools::Tools,
};
use crate::acp::{
    activity::{Activities, Activity, Kind},
    messages::{Message, Role},
};
use serde_json::Value;
use std::collections::HashMap;

#[derive(Debug, Default)]
pub(super) struct SessionActivity {
    pub active: Activities,
    // Keep the previous list until the user lists activities again. A
    // disappearing entry must never change what a displayed number means.
    listed: Vec<Activity>,
    children: HashMap<String, Child>,
}

#[derive(Debug, Default)]
struct Child {
    status: String,
    tools: Tools,
}

fn one_line(text: &str) -> String {
    sanitize_agent_text(text).replace('\n', " ")
}

fn title(item: &Activity) -> String {
    let label = item
        .title
        .as_deref()
        .filter(|s| !s.is_empty())
        .unwrap_or(&item.id);
    one_line(label)
}

impl Session {
    pub(crate) fn activity_command(&mut self, args: &[String]) -> Vec<Effect> {
        if args.is_empty() {
            self.activity.listed = self.activity.active.iter().cloned().collect();
            if self.activity.listed.is_empty() {
                return vec![notice("The agent has no reported activities.")];
            }
            let mut out = vec![TranscriptEntry::Heading("Agent activity".into())];
            for (i, a) in self.activity.listed.iter().enumerate() {
                let owner = self
                    .activity
                    .active
                    .child(&a.session_id)
                    .map(|c| format!("{} · ", title(c)))
                    .unwrap_or_default();
                let kind = match a.kind {
                    Kind::ToolCall => "Tool",
                    Kind::Terminal => "Terminal",
                    Kind::Subagent => "Subagent",
                };
                let phase = a
                    .state
                    .as_ref()
                    .map(|s| format!(" · {}", one_line(s)))
                    .unwrap_or_default();
                let cancel = if a.cancel && self.controlling {
                    format!(" · /activity cancel {}", i + 1)
                } else {
                    String::new()
                };
                out.push(TranscriptEntry::Plain(format!(
                    "{}  {owner}{kind} · {}{phase}{cancel}",
                    i + 1,
                    title(a)
                )));
            }
            out.push(TranscriptEntry::Separator);
            return vec![Effect::Print(out)];
        }
        if !self.controlling {
            return vec![notice(
                "This pane is read-only. Press Ctrl-T to take control.",
            )];
        }
        let n = match args {
            [verb, number] if verb == "cancel" => {
                number.parse::<usize>().ok().and_then(|n| n.checked_sub(1))
            }
            _ => None,
        };
        let Some(target) = n.and_then(|i| self.activity.listed.get(i)) else {
            return vec![notice("Run /activity to list numbers. Use /activity cancel <number> to stop a listed activity.")];
        };
        let current = self
            .activity
            .active
            .get(target.kind, &target.session_id, &target.id);
        let Some((method, params)) = current
            .filter(|_| target.cancel)
            .and_then(Activity::cancel_message)
        else {
            return vec![notice(
                "This activity cannot be cancelled. Run /activity to update the list.",
            )];
        };
        let name = title(target);
        if method == "session/cancel" {
            return vec![
                Effect::Send(serde_json::json!({"jsonrpc":"2.0","method":method,"params":params})),
                notice(format!("Requested cancellation of {name}.")),
            ];
        }
        vec![self.request(method, params, Pending::CancelActivity(name))]
    }

    pub(super) fn subagent_status(&mut self, id: &str) -> Vec<TranscriptEntry> {
        let Some(a) = self.activity.active.child(id) else {
            return Vec::new();
        };
        let state = a
            .state
            .as_ref()
            .map(|s| format!(" · {}", one_line(s)))
            .unwrap_or_default();
        let label = format!("Subagent · {}{state}", title(a));
        let child = self.activity.children.entry(id.into()).or_default();
        if child.status == label {
            return Vec::new();
        }
        child.status = label.clone();
        self.inline_activity(vec![TranscriptEntry::Dim(label)])
    }

    pub(super) fn child_update(&mut self, sid: &str, u: &Value) -> Vec<Effect> {
        self.activity.active.observe(sid, u);
        let Some(child) = self.activity.active.child(sid) else {
            return Vec::new();
        };
        let prefix = format!("{} · ", title(child));
        let kind = u["sessionUpdate"].as_str().unwrap_or_default();
        let lines = match kind {
            "subagent_update" => self.subagent_status(u["sessionId"].as_str().unwrap_or_default()),
            "state_update" => self.subagent_status(sid),
            "terminal_update" | "terminal_output_chunk" => {
                self.transcript.terminal(sid, &prefix, u)
            }
            "plan_update" | "plan_removed" => {
                self.transcript.plan(sid, &prefix, u);
                Vec::new()
            }
            "tool_call" | "tool_call_update" | "tool_call_content_chunk" => {
                self.turn.note_child_content(sid, u);
                let id = u["toolCallId"].as_str().unwrap_or_default();
                let tools = &mut self.activity.children.entry(sid.into()).or_default().tools;
                if kind == "tool_call" {
                    tools.call(u);
                } else {
                    tools.update(u);
                }
                if let Some(call) = tools.get(id) {
                    let mut line = call.visible_line(None, None);
                    if let Some(label) = &mut line {
                        label.title = format!("{prefix}{}", label.title);
                    }
                    self.transcript.session_tool(sid, call, line);
                }
                Vec::new()
            }
            "notice" => u["message"]
                .as_str()
                .map(|m| vec![TranscriptEntry::Notice(format!("{prefix}{}", one_line(m)))])
                .unwrap_or_default(),
            _ => {
                let Some(msg) = Message::parse(u) else {
                    return Vec::new();
                };
                let subject = match msg.role {
                    Role::User => "Prompt",
                    Role::Agent => "Reply",
                    Role::Thought => "Reasoning",
                    Role::Session => "Message",
                };
                let label = format!("{prefix}{subject}");
                self.transcript.child_message(sid, msg, &label);
                Vec::new()
            }
        };
        if lines.is_empty() {
            Vec::new()
        } else {
            vec![Effect::Print(self.inline_activity(lines))]
        }
    }
}
