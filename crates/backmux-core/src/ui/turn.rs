//! What the agent's turn shows besides its text: tool calls, the plan, and
//! permission requests. The session state machine (`session.rs`) passes
//! these updates here and sends what this returns.
//!
//! The broker sends `session/request_permission` to the controller only. It
//! also sends every client a `_backmux/event` of type `permission_requested`
//! and one of type `permission_answered`, so a watching pane can show that
//! the session waits for the controller.

use std::collections::VecDeque;

use serde_json::Value;

use super::commands::TranscriptEntry;
use super::permission::{Answer, PermKey, PermissionBox};
use super::plan_view::Plan;
use super::session::Effect;
use super::tools::Tools;

/// The latest item that Ctrl-O opens.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum Newest {
    #[default]
    Reasoning,
    ToolOutput,
}

#[derive(Debug, Default)]
pub struct Turn {
    tools: Tools,
    plan: Plan,
    /// Requests sent to this pane, oldest first; the first is shown.
    boxes: VecDeque<PermissionBox>,
    /// Requests that the broker says are open, for any client.
    open_requests: usize,
    /// The controller's client ID when the last request was made.
    controller: Option<u64>,
    newest: Newest,
}

impl Turn {
    pub fn tools(&self) -> &Tools {
        &self.tools
    }

    pub fn plan(&self) -> &Plan {
        &self.plan
    }

    pub fn tool_call(&mut self, update: &Value) -> Vec<TranscriptEntry> {
        self.note_content(update);
        self.tools.call(update)
    }

    pub fn tool_update(&mut self, update: &Value) -> Vec<TranscriptEntry> {
        self.note_content(update);
        self.tools.update(update)
    }

    /// A `plan` update; the plan is shown live, so nothing is printed.
    pub fn plan_update(&mut self, update: &Value) -> Vec<TranscriptEntry> {
        self.plan.replace(update);
        Vec::new()
    }

    /// Reasoning arrived, so it is the newest item for Ctrl-O.
    pub fn thought_seen(&mut self) {
        self.newest = Newest::Reasoning;
    }

    fn note_content(&mut self, update: &Value) {
        if update["content"].as_array().is_some_and(|c| !c.is_empty()) {
            self.newest = Newest::ToolOutput;
        }
    }

    /// The latest tool output's title and text, when it is newer than the
    /// latest reasoning.
    pub fn newest_output(&self) -> Option<&(String, String)> {
        (self.newest == Newest::ToolOutput).then(|| self.tools.last_output()).flatten()
    }

    /// A `session/request_permission` sent to this pane.
    pub fn request(&mut self, id: Value, params: &Value) {
        let known = params["toolCall"]["toolCallId"].as_str().and_then(|id| self.tools.get(id));
        let b = PermissionBox::new(id, params, known);
        self.boxes.push_back(b);
    }

    /// The box shown above the input, if any.
    pub fn permission_box(&self) -> Option<&PermissionBox> {
        self.boxes.front()
    }

    /// A broker event about permission requests (live or replayed).
    pub fn broker_event(&mut self, event: &Value) {
        match event["type"].as_str() {
            Some("permission_requested") => {
                self.open_requests += 1;
                self.controller = event["controller"].as_u64();
            }
            Some("permission_answered") => self.open_requests = self.open_requests.saturating_sub(1),
            _ => {}
        }
    }

    /// Whom a watching pane waits for: `None` when no request is open.
    pub fn waiting_for(&self) -> Option<String> {
        (self.open_requests > 0).then(|| match self.controller {
            Some(id) => format!("client {id}"),
            None => "the controller".to_string(),
        })
    }

    /// A key for the open box: once the key chooses an answer, the
    /// response to send and a line that records the answer.
    pub fn key(&mut self, key: PermKey) -> Vec<Effect> {
        let Some(answer) = self.boxes.front_mut().and_then(|b| b.key(key)) else {
            return Vec::new();
        };
        self.boxes.pop_front().map(|b| answer_effects(&b, &answer)).unwrap_or_default()
    }

    /// The turn is being cancelled: answers every open box cancelled.
    pub fn cancel(&mut self) -> Vec<Effect> {
        let boxes = std::mem::take(&mut self.boxes);
        boxes.iter().flat_map(|b| answer_effects(b, &Answer::Cancelled)).collect()
    }

    /// This pane lost control: the broker sends the open requests to the
    /// new controller, so this pane's boxes close unanswered.
    pub fn lost_control(&mut self) {
        self.boxes.clear();
    }

    /// The turn ended: prints the tool calls still running and the plan,
    /// and closes any box left open.
    pub fn end(&mut self) -> Vec<TranscriptEntry> {
        self.boxes.clear();
        let mut out = self.tools.flush();
        out.extend(self.plan.take_entries());
        out
    }
}

fn answer_effects(b: &PermissionBox, answer: &Answer) -> Vec<Effect> {
    let text = format!("Permission for {}: {}.", b.tool.title, answer.describe());
    vec![Effect::Send(b.response(answer)), Effect::Print(vec![TranscriptEntry::Dim(text)])]
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn ask(turn: &mut Turn, id: u64) {
        turn.request(json!(id), &json!({"toolCall": {"toolCallId": "t2", "rawInput": {"command": "rm -rf build"}},
            "options": [{"optionId": "ok", "name": "Allow", "kind": "allow_once"},
                        {"optionId": "no", "name": "Reject", "kind": "reject_once"}]}));
    }

    #[test]
    fn a_request_uses_what_the_tool_call_already_said() {
        let mut t = Turn::default();
        t.tool_call(&json!({"toolCallId": "t2", "title": "Remove the build folder", "kind": "execute", "status": "pending"}));
        ask(&mut t, 9);
        let b = t.permission_box().unwrap();
        assert_eq!(b.tool.title, "Remove the build folder");
        assert_eq!(b.tool.subject().as_deref(), Some("rm -rf build"));
        assert!(t.key(PermKey::Number(3)).is_empty());
        let effects = t.key(PermKey::Number(2));
        let Effect::Send(resp) = &effects[0] else { panic!("no response: {effects:?}") };
        assert_eq!(resp["id"], 9);
        assert_eq!(resp["result"]["outcome"]["optionId"], "no");
        let printed = vec![TranscriptEntry::Dim("Permission for Remove the build folder: Reject.".into())];
        assert_eq!(effects[1], Effect::Print(printed));
        assert!(t.permission_box().is_none());
    }

    #[test]
    fn cancel_answers_every_box_cancelled() {
        let mut t = Turn::default();
        ask(&mut t, 1);
        ask(&mut t, 2);
        let effects = t.cancel();
        assert_eq!(effects.len(), 4);
        let Effect::Send(resp) = &effects[2] else { panic!("no response: {effects:?}") };
        assert_eq!(resp["id"], 2);
        assert_eq!(resp["result"]["outcome"]["outcome"], "cancelled");
        assert!(t.permission_box().is_none());
    }

    #[test]
    fn a_watching_pane_counts_open_requests_from_broker_events() {
        let mut t = Turn::default();
        assert_eq!(t.waiting_for(), None);
        t.broker_event(&json!({"type": "permission_requested", "controller": 4}));
        assert_eq!(t.waiting_for().as_deref(), Some("client 4"));
        t.broker_event(&json!({"type": "permission_answered"}));
        assert_eq!(t.waiting_for(), None);
    }

    #[test]
    fn ctrl_o_opens_the_newest_of_reasoning_and_tool_output() {
        let mut t = Turn::default();
        t.tool_call(&json!({"toolCallId": "a", "title": "ls", "status": "completed",
            "content": [{"type": "content", "content": {"type": "text", "text": "x"}}]}));
        assert_eq!(t.newest_output().map(|o| o.1.as_str()), Some("x"));
        t.thought_seen();
        assert!(t.newest_output().is_none());
    }
}
