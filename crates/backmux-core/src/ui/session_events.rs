//! Inbound ACP `session/update` and `_backmux/event` dispatch for `Session`.

use serde_json::Value;

use super::commands::TranscriptEntry;
use super::session::{blank, notice, Effect, Pending, Session};
use super::session_errors::format_agent_error_entries;
use super::session_stream::{content_text, msg_queued_notice};
use crate::acp::protocol::{ERR_READ_ONLY_OBSERVER, ERR_UNSUPPORTED_PROTOCOL_VERSION};

impl Session {
    pub(super) fn on_update(&mut self, params: &Value) -> Vec<Effect> {
        let update = &params["update"];
        let update_kind = update["sessionUpdate"].as_str().unwrap_or("");
        if let Some(sid) = params["sessionId"].as_str() {
            if !self.session_id.is_empty() && sid != self.session_id {
                if update_kind == "available_commands_update" {
                    let cmds = super::registry::HarnessCommand::parse_list(
                        &self.target.harness,
                        &update["availableCommands"],
                    );
                    self.pending_commands.insert(sid.to_string(), cmds);
                }
                return Vec::new();
            }
        }
        // A message from backmux msg arrives as a user turn the person did not
        // type, so its text is shown even while this pane's own prompt runs.
        let from_msg = params["_meta"]["backmux"]["msg"].is_object();
        let entries = match update_kind {
            "user_message_chunk" if self.prompts_running > 0 && !from_msg => Vec::new(),
            "user_message_chunk" => {
                let text = self.stream.sanitize_user(&content_text(update));
                self.transcript.append_user_chunk(&text, from_msg);
                let mut out = self.flush_tool_group();
                out.extend(self.stream.user_chunk(&text, from_msg));
                out
            }
            "agent_message_chunk" => {
                let text = self.stream.sanitize_agent(&content_text(update));
                self.transcript.append_agent_chunk(&text);
                let mut out = self.flush_tool_group();
                out.extend(self.stream.agent_chunk(&text));
                out
            }
            "agent_thought_chunk" => {
                let text = self.stream.sanitize_thought(&content_text(update));
                self.turn.thought_seen();
                self.transcript.append_thought_chunk(&text);
                let mut out = self.flush_tool_group();
                out.extend(self.stream.thought_chunk(&text));
                out
            }
            "tool_call" => {
                let mut out = self.stream.close();
                let printed = self.turn.tool_call(update);
                if !printed.is_empty() {
                    self.stream.note_tool_printed();
                    out.extend(printed);
                }
                self.record_tool_in_transcript(update);
                out
            }
            "tool_call_update" => {
                let printed = self.turn.tool_update(update);
                if !printed.is_empty() {
                    self.stream.note_tool_printed();
                }
                self.record_tool_in_transcript(update);
                printed
            }
            "plan" => self.turn.plan_update(update),
            "replay_complete" => {
                let mut out = self.stream.end_turn();
                out.extend(self.flush_tool_group());
                out
            }
            "available_commands_update" => {
                self.set_commands(&update["availableCommands"]);
                Vec::new()
            }
            "config_option_update" => {
                self.config.replace(update.get("configOptions"));
                Vec::new()
            }
            "current_mode_update" => {
                if let Some(mode) = update["currentModeId"].as_str() {
                    self.config.set_current("mode", mode);
                }
                Vec::new()
            }
            "current_model_update" => {
                if let Some(model) = update["currentModelId"]
                    .as_str()
                    .or_else(|| update["modelId"].as_str())
                {
                    self.config.set_current("model", model);
                }
                Vec::new()
            }
            "session_info_update" => {
                if let Some(raw) = update["title"].as_str().filter(|s| !s.trim().is_empty()) {
                    let clean = super::session_name::sanitize_session_name(raw);
                    if !clean.is_empty() {
                        self.reported_title = Some(clean);
                    }
                }
                Vec::new()
            }
            "usage_update" => {
                if let (Some(used), Some(size)) = (
                    update["used"].as_u64(),
                    update["size"].as_u64().filter(|&s| s > 0),
                ) {
                    let pct = ((used.saturating_mul(100)) / size).min(999);
                    self.usage_badge = Some(format!("{pct}% ctx"));
                }
                Vec::new()
            }
            "compaction_update" => {
                let replayed = params["_meta"]["backmux"]["replayed"]
                    .as_bool()
                    .unwrap_or(false);
                let status = update["status"].as_str().unwrap_or("completed");
                if !replayed && status == "completed" {
                    let mut out = self.stream.close();
                    out.extend(self.flush_tool_group());
                    out.push(TranscriptEntry::Dim("Context compacted.".to_string()));
                    out.push(blank());
                    self.stream.note_blank_emitted();
                    out
                } else {
                    Vec::new()
                }
            }
            _ => Vec::new(),
        };
        if entries.is_empty() {
            Vec::new()
        } else {
            vec![Effect::Print(entries)]
        }
    }

    pub(super) fn turn_ended(&mut self, stop_reason: &str) -> Vec<Effect> {
        self.prompts_running = self.prompts_running.saturating_sub(1);
        let was_cancelling = std::mem::replace(&mut self.cancelling, false);
        if !self.is_turn_running() {
            self.turn_started_at = None;
        }
        let mut entries = self.stream.end_turn();
        let flushed = self.turn.end();
        if !flushed.is_empty() {
            self.stream.note_tool_printed();
            entries.extend(flushed);
        }
        match stop_reason {
            "end_turn" | "error" => {}
            "cancelled" if was_cancelling => {}
            "cancelled" => {
                entries.push(TranscriptEntry::Notice("Interrupted.".to_string()));
                self.stream.note_tool_printed();
            }
            other => {
                let clean = super::format_ui::sanitize_agent_text(other);
                entries.push(TranscriptEntry::Notice(format!("The turn ended: {clean}.")));
                self.stream.note_tool_printed();
            }
        }
        if self.stream.needs_trailing_blank() {
            entries.push(blank());
            self.stream.note_blank_emitted();
        }
        let mut out = if entries.is_empty() {
            Vec::new()
        } else {
            vec![Effect::Print(entries)]
        };
        if self.prompts_running == 0 {
            if let Some(next) = self.queued.pop_front() {
                self.transcript.push_user_prompt(&next);
                out.push(Effect::Print(vec![
                    TranscriptEntry::UserMessage(next.clone()),
                    blank(),
                ]));
                self.stream.note_blank_emitted();
                out.push(self.send_prompt(&next));
            }
        }
        out
    }

    fn flush_tool_group(&mut self) -> Vec<TranscriptEntry> {
        let flushed = self.turn.flush_group();
        if !flushed.is_empty() {
            self.stream.note_tool_printed();
        }
        flushed
    }

    fn record_tool_in_transcript(&mut self, update: &Value) {
        if let Some(id) = update["toolCallId"].as_str() {
            if let Some(call) = self.turn.tools().get(id) {
                let line = call.line_for(self.turn.tools().cwd(), self.turn.tools().home());
                self.transcript.upsert_tool_with_line(call, line);
            }
        }
    }

    pub(super) fn on_event(&mut self, params: &Value) -> Vec<Effect> {
        let event = &params["event"];
        let replayed = params["replayed"].as_bool().unwrap_or(false);
        let mut entries = Vec::new();
        match event["type"].as_str().unwrap_or("") {
            "replay_complete" => entries = self.stream.end_turn(),
            "turn_started" => {
                if !self.is_turn_running() {
                    self.turn_started_at = Some(std::time::Instant::now());
                }
                self.agent_turn = true;
                entries = self.stream.close();
                entries.extend(self.flush_tool_group());
            }
            "turn_ended" => {
                self.agent_turn = false;
                if !self.is_turn_running() {
                    self.turn_started_at = None;
                }
                entries = self.stream.end_turn();
                let flushed = self.turn.end();
                if !flushed.is_empty() {
                    self.stream.note_tool_printed();
                    entries.extend(flushed);
                }
                if (!self.controlling || replayed)
                    && event["error"].as_str().is_some_and(|e| !e.is_empty())
                {
                    let err_msg = event["error"].as_str().unwrap_or_default();
                    entries.extend(format_agent_error_entries(&self.target.harness, None, err_msg));
                }
                if self.stream.needs_trailing_blank() {
                    entries.push(blank());
                    self.stream.note_blank_emitted();
                }
                return if entries.is_empty() {
                    Vec::new()
                } else {
                    vec![Effect::Print(entries)]
                };
            }
            "controller_changed" if !replayed => {
                let now = event["controller"].as_u64();
                let name = event["controllerName"]
                    .as_str()
                    .map_or_else(|| format!("client {}", now.unwrap_or(0)), str::to_string);
                let was = self.controlling;
                self.controlling = now.is_some() && now == self.client_id;
                if was && !self.controlling {
                    self.turn.lost_control();
                }
                let text = match now {
                    _ if self.controlling && !was => "This pane controls the session.".to_string(),
                    _ if self.controlling => String::new(),
                    Some(_) if was => {
                        format!("Control moved to {name}. This pane is watching. Press Ctrl-T to take control.")
                    }
                    Some(_) => format!("Control moved to {name}."),
                    None => "No client controls the session.".to_string(),
                };
                if !text.is_empty() {
                    entries = self.stream.close();
                    entries.push(TranscriptEntry::Notice(text));
                }
            }
            "agent_exited" if !replayed => {
                entries = self.stream.close();
                if event["code"].as_i64() == Some(0) {
                    self.clean_exit = true;
                }
                let code = event["code"]
                    .as_i64()
                    .map_or_else(|| "unknown".to_string(), |c| c.to_string());
                entries.push(TranscriptEntry::Notice(format!(
                    "The agent exited (exit status {code})."
                )));
            }
            "permission_requested" | "permission_answered" => {
                entries = self.turn.broker_event(event, replayed, self.client_id)
            }
            "policy_changed" => entries = self.on_policy_changed_event(event, replayed),
            "startup_failed" => {
                if let Some(msg) = event["message"].as_str().filter(|s| !s.is_empty()) {
                    let clean = super::format_ui::sanitize_agent_text(msg);
                    entries.push(TranscriptEntry::Notice(format!("Agent failed to start: {clean}")));
                }
            }
            "session_replaced" => {
                if let Some(new_sid) = event["new"].as_str().or_else(|| event["sessionId"].as_str()) {
                    self.session_id = new_sid.to_string();
                }
                if let Some(cmds) = self.pending_commands.remove(&self.session_id) {
                    self.commands = Some(cmds);
                }
                if event["reason"].as_str() == Some("clear") {
                    self.agent_turn = false;
                    self.cancelling = false;
                    self.turn_started_at = None;
                    self.turn.reset();
                    self.stream.reset();
                    self.transcript.clear();
                    if !replayed && !self.controlling {
                        entries.push(TranscriptEntry::Notice("A new session started.".to_string()));
                    }
                } else {
                    entries.push(TranscriptEntry::Notice(
                        "The broker could not resume the agent's earlier session and started a new one.".to_string(),
                    ));
                }
            }
            "msg_queued" if !replayed => entries = msg_queued_notice(event),
            "startup_error" => {
                self.startup_error_shown = true;
                let code = event["code"].as_i64();
                let message = event["message"].as_str().unwrap_or("startup failed");
                entries = self.stream.close();
                entries.extend(format_agent_error_entries(&self.target.harness, code, message));
            }
            _ => {}
        }
        if entries.is_empty() {
            return Vec::new();
        }
        if !matches!(entries.last(), Some(TranscriptEntry::Separator)) {
            entries.push(blank());
        }
        self.stream.note_blank_emitted();
        vec![Effect::Print(entries)]
    }

    /// Handles the agent's `session/new` reply for `/clear`: switches to the
    /// new session ID, resets turn/stream/transcript state, and dispatches any
    /// prompt queued while `/clear` was pending.
    pub(super) fn on_new_session_reply(&mut self, result: &Value, meta: &Value) -> Vec<Effect> {
        if let Some(sid) = result["sessionId"]
            .as_str()
            .or_else(|| meta["sessionId"].as_str())
        {
            self.session_id = sid.to_string();
        }
        self.prompts_running = 0;
        self.agent_turn = false;
        self.cancelling = false;
        self.turn_started_at = None;
        self.turn.reset();
        self.stream.reset();
        self.transcript.clear();
        self.usage_badge = None;
        self.config.replace_from_result(result);
        if let Some(list) = result.get("availableCommands") {
            self.set_commands(list);
            self.pending_commands.remove(&self.session_id);
        } else if let Some(cmds) = self.pending_commands.remove(&self.session_id) {
            self.commands = Some(cmds);
        }
        let mut out = vec![Effect::Print(vec![
            TranscriptEntry::Notice(format!("Started a new session with {}.", self.target.harness)),
            blank(),
        ])];
        self.flush_queued_prompts(&mut out);
        out
    }

    /// Dispatches queued prompts to the current `session_id` (one at a time on
    /// v1, or all in FIFO order on v2).
    pub(super) fn flush_queued_prompts(&mut self, out: &mut Vec<Effect>) {
        if self.prompts_running > 0 && self.protocol < 2 {
            return;
        }
        while let Some(next) = self.queued.pop_front() {
            self.transcript.push_user_prompt(&next);
            self.stream.note_blank_emitted();
            out.push(Effect::Print(vec![
                TranscriptEntry::UserMessage(next.clone()),
                blank(),
            ]));
            out.push(self.send_prompt(&next));
            if self.protocol < 2 {
                break;
            }
        }
    }

    pub(super) fn on_error(&mut self, kind: Pending, err: &Value) -> Vec<Effect> {
        let code = err.get("code").and_then(Value::as_i64);
        let message = super::format_ui::sanitize_agent_text(err["message"].as_str().unwrap_or("error"));
        if kind == Pending::Initialize && code == Some(ERR_UNSUPPORTED_PROTOCOL_VERSION) {
            if let Some(v) = err["data"]["supported"].as_u64().filter(|v| *v != self.protocol) {
                self.protocol = v;
                return self.start();
            }
        }
        let mut out = Vec::new();
        if kind == Pending::NewSession {
            out.push(notice(format!(
                "Could not start a new session: {message}. The current session continues."
            )));
            self.flush_queued_prompts(&mut out);
            return out;
        }
        if kind == Pending::Prompt {
            out.extend(self.turn_ended("error"));
        }
        if code == Some(ERR_READ_ONLY_OBSERVER) {
            self.controlling = false;
            out.push(notice("This pane is watching, so the broker refused the request. Press Ctrl-T to take control."));
        } else {
            if matches!(kind, Pending::Initialize | Pending::Join) {
                self.startup_error_shown = true;
            }
            let mut entries = format_agent_error_entries(&self.target.harness, code, &message);
            entries.push(blank());
            out.push(Effect::Print(entries));
        }
        out
    }
}
