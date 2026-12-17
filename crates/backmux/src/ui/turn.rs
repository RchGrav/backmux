//! What the agent's turn shows besides its text: tool calls, the plan, and
//! permission requests. The session state machine (`session.rs`) passes
//! these updates here and sends what this returns.
//!
//! The broker sends `session/request_permission` to the controller only. It
//! also sends every client a `_backmux/event` of type `permission_requested`
//! and one of type `permission_answered`, so a watching pane can show that
//! the session waits for the controller.

use std::collections::VecDeque;
use std::time::{Duration, Instant};

use serde_json::Value;

use super::commands::TranscriptEntry;
use super::diff_files::SessionDiffs;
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
    /// When the front permission request opened (for `"Waiting for permission · <t>"`).
    perm_opened_at: Option<Instant>,
    /// Requests that the broker says are open, for any client.
    open_requests: usize,
    /// The controller's name when the last request was made.
    controller: Option<String>,
    newest: Newest,
    /// Every file that the session's diffs changed, for the diff panel.
    diffs: SessionDiffs,
}

impl Turn {
    pub fn tools(&self) -> &Tools {
        &self.tools
    }

    pub fn plan(&self) -> &Plan {
        &self.plan
    }

    pub fn diffs(&self) -> &SessionDiffs {
        &self.diffs
    }

    /// Configures the working directory and home directory used to shorten tool paths.
    pub fn set_paths(&mut self, cwd: std::path::PathBuf, home: Option<std::path::PathBuf>) {
        self.tools.set_paths(cwd, home);
    }

    /// Commits any pending consecutive completed `read`/`search` tool group.
    pub fn flush_group(&mut self) -> Vec<TranscriptEntry> {
        self.tools.flush_group()
    }

    /// Marks every currently running tool call as cancelled and commits it once.
    pub fn cancel_tools(&mut self) -> Vec<TranscriptEntry> {
        self.tools.cancel_running()
    }

    /// Resets turn state for a fresh session while preserving configured paths.
    pub fn reset(&mut self) {
        let cwd = self.tools.cwd().map(std::path::Path::to_path_buf);
        let home = self.tools.home().map(std::path::Path::to_path_buf);
        *self = Self::default();
        if let Some(c) = cwd {
            self.tools.set_paths(c, home);
        }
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

    pub(super) fn note_child_content(&mut self,sid:&str,update:&Value){
        self.diffs.note_in(sid,update);
    }

    fn note_content(&mut self, update: &Value) {
        self.diffs.note(update);
        if update["sessionUpdate"] == "tool_call_content_chunk" || update["content"].as_array().is_some_and(|c| !c.is_empty()) {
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
        self.request_for(id, params, None, false);
    }

    pub(super) fn request_for(&mut self,id:Value,params:&Value,origin:Option<String>,allow_dismiss:bool) {
        let call=crate::acp::activity::permission_call(params);
        let known = call["toolCallId"].as_str().filter(|_| origin.is_none()).and_then(|id| self.tools.get(id));
        let mut b = PermissionBox::new(id, params, known);
        b.allow_dismiss=allow_dismiss;
        b.origin=origin;
        if self.boxes.is_empty() {
            self.perm_opened_at = Some(Instant::now());
        }
        self.boxes.push_back(b);
    }

    /// Elapsed duration since the active permission request opened.
    pub fn permission_elapsed(&self) -> Option<Duration> {
        (!self.boxes.is_empty()).then(|| self.perm_opened_at.map_or(Duration::ZERO, |t| t.elapsed()))
    }

    /// The box shown above the input, if any.
    pub fn permission_box(&self) -> Option<&PermissionBox> {
        self.boxes.front()
    }

    /// Number of open permission requests queued for this pane.
    pub fn permission_count(&self) -> usize {
        self.boxes.len()
    }

    /// A broker event about permission requests (live or replayed). A live
    /// answer by another client (not `me`) prints who answered and how.
    /// Policy-decided answers leave `open_requests` untouched unless `wasOpen`
    /// is true (a pending request resolved by a live policy switch); denies
    /// print a brief notice and allows stay quiet.
    pub fn broker_event(&mut self, event: &Value, replayed: bool, me: Option<u64>) -> Vec<TranscriptEntry> {
        if event["type"] == "permission_requested" {
            self.open_requests += 1;
            self.controller = event["controllerName"]
                .as_str()
                .map(super::format_ui::sanitize_agent_text);
            return Vec::new();
        }
        if event["decidedBy"].as_str() == Some("no_controller") {
            if !replayed {
                let title = event["toolCall"]["title"]
                    .as_str()
                    .or_else(|| event["toolKind"].as_str())
                    .unwrap_or("tool call");
                let title=super::format_ui::sanitize_agent_text(title);
                return vec![TranscriptEntry::Notice(format!(
                    "Denied {title} (no controller attached)."
                ))];
            }
            return Vec::new();
        }
        if event["decidedBy"].as_str() == Some("policy") {
            if event["wasOpen"].as_bool() == Some(true) {
                self.open_requests = self.open_requests.saturating_sub(1);
                if let Some(id) = event["toolCall"]["toolCallId"].as_str() {
                    if let Some(pos) = self.boxes.iter().position(|b| !b.allow_dismiss && b.tool.id == id) {
                        self.boxes.remove(pos);
                    }
                }
            }
            if !replayed && event["decision"].as_str() == Some("deny") {
                let pname = event["policyName"].as_str().unwrap_or("default");
                let title = event["toolCall"]["title"]
                    .as_str()
                    .or_else(|| event["toolKind"].as_str())
                    .unwrap_or("tool call");
                let pname=super::format_ui::sanitize_agent_text(pname);
                let title=super::format_ui::sanitize_agent_text(title);
                return vec![TranscriptEntry::Notice(format!("Policy {pname} denied {title}."))];
            }
            return Vec::new();
        }
        self.open_requests = self.open_requests.saturating_sub(1);
        let by = event["answeredBy"].as_u64();
        if replayed || by.is_none() || by == me {
            return Vec::new();
        }
        let name = event["answeredByName"].as_str().map_or_else(
            || format!("client {}", by.unwrap_or(0)),
            super::format_ui::sanitize_agent_text,
        );
        let outcome = &event["outcome"];
        let raw_how = outcome["optionId"]
            .as_str()
            .or(outcome["outcome"].as_str())
            .unwrap_or("answered");
        let how = super::format_ui::sanitize_agent_text(raw_how);
        vec![TranscriptEntry::Notice(format!("{name} answered a permission request: {how}."))]
    }

    /// Whom a watching pane waits for: `None` when no request is open.
    pub fn waiting_for(&self) -> Option<String> {
        (self.open_requests > 0).then(|| self.controller.clone().unwrap_or_else(|| "the controller".to_string()))
    }

    /// A key for the open box: once the key chooses an answer, the
    /// response to send and a line that records the answer.
    pub fn key(&mut self, key: PermKey) -> Vec<Effect> {
        let Some(answer) = self.boxes.front_mut().and_then(|b| b.key(key)) else {
            return Vec::new();
        };
        let popped = self.boxes.pop_front();
        self.perm_opened_at = (!self.boxes.is_empty()).then(Instant::now);
        popped.map(|b| answer_effects(&b, &answer)).unwrap_or_default()
    }

    pub fn dismiss(&mut self, request_id: &Value) {
        if let Some(i) = self.boxes.iter().position(|p| p.request_id == *request_id) {
            self.boxes.remove(i);
            if i == 0 {
                self.perm_opened_at = (!self.boxes.is_empty()).then(Instant::now);
            }
        }
    }

    /// A v1 cancellation applies to every pending permission.
    pub fn cancel(&mut self) -> Vec<Effect> {
        self.perm_opened_at = None;
        let boxes = std::mem::take(&mut self.boxes);
        boxes.iter().flat_map(|b| answer_effects(b, &Answer::Cancelled)).collect()
    }

    /// This pane lost control: the broker sends the open requests to the
    /// new controller, so this pane's boxes close unanswered.
    pub fn lost_control(&mut self) {
        self.perm_opened_at = None;
        self.boxes.clear();
    }

    /// A v2 background request can outlive the foreground turn.
    pub fn end(&mut self, keep_requests: bool) -> Vec<TranscriptEntry> {
        if !keep_requests {
            self.lost_control();
        }
        let mut out = if keep_requests { self.tools.flush_group() } else { self.tools.flush() };
        out.extend(self.plan.take_entries());
        out
    }
}

fn answer_effects(b: &PermissionBox, answer: &Answer) -> Vec<Effect> {
    vec![Effect::Send(b.response(answer))]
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
        assert_eq!(effects.len(), 1);
        let Effect::Send(resp) = &effects[0] else { panic!("no response: {effects:?}") };
        assert_eq!(resp["id"], 9);
        assert_eq!(resp["result"]["outcome"]["optionId"], "no");
        assert!(t.permission_box().is_none());
    }

    #[test]
    fn cancel_answers_every_box_cancelled() {
        let mut t = Turn::default();
        ask(&mut t, 1);
        ask(&mut t, 2);
        let effects = t.cancel();
        assert_eq!(effects.len(), 2);
        let Effect::Send(resp) = &effects[1] else { panic!("no response: {effects:?}") };
        assert_eq!(resp["id"], 2);
        assert_eq!(resp["result"]["outcome"]["outcome"], "cancelled");
        assert!(t.permission_box().is_none());
    }

    #[test]
    fn a_watching_pane_counts_open_requests_from_broker_events() {
        let mut t = Turn::default();
        assert_eq!(t.waiting_for(), None);
        let asked = json!({"type": "permission_requested", "controller": 4, "controllerName": "rich's interface"});
        assert!(t.broker_event(&asked, false, Some(5)).is_empty());
        assert_eq!(t.waiting_for().as_deref(), Some("rich's interface"));
        let answered = json!({"type": "permission_answered", "answeredBy": 4, "answeredByName": "rich's interface",
            "outcome": {"outcome": "selected", "optionId": "reject"}});
        let shown = t.broker_event(&answered, false, Some(5));
        assert_eq!(shown, vec![TranscriptEntry::Notice("rich's interface answered a permission request: reject.".into())]);
        assert_eq!(t.waiting_for(), None);
        assert!(t.broker_event(&asked, true, Some(5)).is_empty());
        assert!(t.broker_event(&answered, true, Some(5)).is_empty(), "a replayed answer prints nothing");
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

    #[test]
    fn policy_broker_events_preserve_open_count_and_notify_only_on_deny() {
        let mut t = Turn::default();
        let asked = json!({"type": "permission_requested", "controller": 1, "controllerName": "alice"});
        t.broker_event(&asked, false, Some(2));
        assert_eq!(t.waiting_for().as_deref(), Some("alice"));

        let allow = json!({
            "type": "permission_answered",
            "decidedBy": "policy",
            "policyName": "default",
            "decision": "allow",
            "toolCall": {"title": "Read file"},
        });
        assert!(t.broker_event(&allow, false, Some(2)).is_empty());
        assert_eq!(t.waiting_for().as_deref(), Some("alice"), "policy allow must not decrement open_requests");

        let deny = json!({
            "type": "permission_answered",
            "decidedBy": "policy",
            "policyName": "strict",
            "decision": "deny",
            "toolCall": {"title": "Run shell"},
        });
        assert_eq!(
            t.broker_event(&deny, false, Some(2)),
            vec![TranscriptEntry::Notice("Policy strict denied Run shell.".into())]
        );
        assert_eq!(t.waiting_for().as_deref(), Some("alice"));
        assert!(t.broker_event(&deny, true, Some(2)).is_empty(), "replayed deny prints nothing");
    }

    #[test]
    fn policy_was_open_closes_only_matching_tool_call_id() {
        let mut t = Turn::default();
        t.request(
            json!(1),
            &json!({
                "toolCall": {"toolCallId": "tc-keep", "title": "Keep me"},
                "options": [{"optionId": "ok", "name": "Allow", "kind": "allow_once"}]
            }),
        );
        t.request(
            json!(2),
            &json!({
                "toolCall": {"toolCallId": "tc-close", "title": "Close me"},
                "options": [{"optionId": "ok", "name": "Allow", "kind": "allow_once"}]
            }),
        );
        // Unmatched toolCallId must NOT close tc-keep.
        let unmatched = json!({
            "type": "permission_answered", "decidedBy": "policy", "wasOpen": true,
            "decision": "allow", "toolCall": {"toolCallId": "tc-other", "title": "Other"},
        });
        t.broker_event(&unmatched, false, Some(1));
        assert_eq!(t.permission_count(), 2);
        assert_eq!(t.permission_box().unwrap().tool.id, "tc-keep");

        // Matching toolCallId closes only tc-close, preserving tc-keep.
        let matched = json!({
            "type": "permission_answered", "decidedBy": "policy", "wasOpen": true,
            "decision": "allow", "toolCall": {"toolCallId": "tc-close", "title": "Close me"},
        });
        t.broker_event(&matched, false, Some(1));
        assert_eq!(t.permission_count(), 1);
        assert_eq!(t.permission_box().unwrap().tool.id, "tc-keep");
    }
}
