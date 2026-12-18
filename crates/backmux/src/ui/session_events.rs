//! Inbound ACP `session/update` and `_backmux/event` dispatch for `Session`.

use serde_json::Value;

use super::commands::TranscriptEntry;
use super::session::{blank, notice, Effect, Pending, Session};
use super::session_errors::{
    format_agent_error_with_context, format_startup_failed_entries, ErrorContext,
};
use super::session_stream::msg_queued_notice;
use crate::acp::error::rpc_message;
use crate::acp::protocol::{retry_v1, ERR_READ_ONLY_OBSERVER};

impl Session {
    pub(super) fn on_update(&mut self, params: &Value) -> Vec<Effect> {
        let update = &params["update"];
        let update_kind = update["sessionUpdate"].as_str().unwrap_or("");
        if let Some(sid) = params["sessionId"].as_str() {
            if !self.session_id.is_empty() && sid != self.session_id {
                if self.activity.active.child(sid).is_some() {
                    return self.child_update(sid,update);
                }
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
        self.activity.active.observe(&self.session_id,update);
        if let Some(msg) = crate::acp::messages::Message::parse(update) {
            let entries = self.receive_message(msg, params);
            return if entries.is_empty() { Vec::new() } else { vec![Effect::Print(entries)] };
        }
        let entries = match update_kind {
            "subagent_update" => self.subagent_status(update["sessionId"].as_str().unwrap_or_default()),
            "terminal_update" | "terminal_output_chunk" => {
                let lines=self.transcript.terminal(&self.session_id,"",update);
                self.inline_activity(lines)
            }
            "tool_call" => {
                let mut out = self.stream.close();
                if update["status"] == "failed" && update["title"].as_str().is_some_and(|title| {
                    title == "mcp__backmux__startup" || title == "mcp__backmux_session__startup"
                        || title == format!("mcp__backmux_session_{}__startup", self.broker_id())
                }) {
                    out.push(TranscriptEntry::Notice(format!(
                        "{} connected over ACP. Backmux tools are unavailable because the MCP server did not start. Open /agent to start a new session.",
                        self.display_name()
                    )));
                }
                let printed = self.turn.tool_call(update);
                if !printed.is_empty() {
                    self.stream.note_tool_printed();
                    out.extend(printed);
                }
                self.record_tool_in_transcript(update);
                out
            }
            "tool_call_update" | "tool_call_content_chunk" => {
                let id = update["toolCallId"].as_str().unwrap_or_default();
                let mut out = if self.turn.tools().get(id).is_none() {
                    self.stream.close()
                } else { Vec::new() };
                let printed = self.turn.tool_update(update);
                if !printed.is_empty() {
                    out.extend(self.stream.close());
                    self.stream.note_tool_printed();
                    out.extend(printed);
                }
                self.record_tool_in_transcript(update);
                out
            }
            "state_update" if self.protocol == 2 && params["_meta"]["backmux"]["replayed"] != true => {
                use crate::acp::lifecycle::Transition;
                match self.foreground.apply(update) {
                    Transition::Started => self.start_turn(),
                    Transition::Ended => return self.finish_foreground(update, false),
                    Transition::Unchanged => {}
                }
                Vec::new()
            }
            "plan" | "plan_update" | "plan_removed" => {
                self.transcript.plan(&self.session_id,"",update);
                self.turn.plan_update(update)
            }
            "replay_complete" => {
                let mut out = self.stream.end_turn();
                out.extend(self.flush_tool_group());
                out
            }
            "available_commands_update" => {
                self.set_commands(&update["availableCommands"]);
                Vec::new()
            }
            "config_option_update" | "current_mode_update" | "current_model_update" => {
                self.config.apply(update);
                Vec::new()
            }
            "session_info_update" => {
                if let Some(raw) = update["title"].as_str().filter(|s| !s.trim().is_empty()) {
                    let clean = super::session_name::sanitize_session_name(raw);
                    if !clean.is_empty() && !crate::acp::operator::is_operator_primer(&clean) {
                        self.reported_title = Some(clean);
                    }
                }
                Vec::new()
            }
            "usage_update" => {
                self.usage.update(update);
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

    pub(super) fn inline_activity(&mut self, entries:Vec<TranscriptEntry>)->Vec<TranscriptEntry>{
        if entries.is_empty(){return entries;}
        let mut out=self.stream.close();
        out.extend(self.flush_tool_group());
        self.stream.note_tool_printed();
        out.extend(entries);
        out
    }

    fn start_turn(&mut self) {
        if !self.is_turn_running() {
            self.turn_started_at = Some(std::time::Instant::now());
        }
        self.agent_turn = true;
    }

    pub(super) fn prompt_answered(&mut self, result: &Value) -> Vec<Effect> {
        self.prompts_running = self.prompts_running.saturating_sub(1);
        if self.protocol == 2 && (result["messageId"].is_string() || self.foreground.busy()) {
            if !self.is_turn_running() {
                self.turn_started_at = None;
            }
            return self.resolve_echo(result["messageId"].as_str());
        }
        self.finish_foreground(result, false)
    }

    fn finish_foreground(&mut self, event: &Value, replayed: bool) -> Vec<Effect> {
        self.agent_turn = false;
        let mut out = self.turn_ended(event["stopReason"].as_str().unwrap_or("end_turn"));
        let error = &event["error"];
        if !error.is_null() {
            let message = rpc_message(error);
            if !replayed {
                self.record_prompt_error(&message, error);
            }
            if !self.streamed_error(&message) {
                let code = error["code"].as_i64().or_else(|| event["code"].as_i64());
                let routed = self.route().map(|r| r.provider.as_str());
                let mut entries = format_agent_error_with_context(
                    &self.target.harness,
                    routed,
                    code,
                    &message,
                    &ErrorContext::Prompt,
                );
                entries.push(blank());
                out.push(Effect::Print(entries));
            }
        } else if event["stopReason"] == "error" {
            out.push(notice("The agent stopped with an error."));
        }
        if !self.is_turn_running() {
            self.flush_queued_prompts(&mut out);
        }
        out
    }

    fn turn_ended(&mut self, stop_reason: &str) -> Vec<Effect> {
        let was_cancelling = std::mem::replace(&mut self.cancelling, false);
        if !self.is_turn_running() {
            self.turn_started_at = None;
        }
        let mut entries = self.stream.end_turn();
        if stop_reason == "cancelled" && !self.standard_v2 {
            entries.extend(self.turn.cancel_tools());
        }
        let flushed = self.turn.end(self.standard_v2);
        if !flushed.is_empty() {
            self.stream.note_tool_printed();
            entries.extend(flushed);
        }
        match stop_reason {
            "end_turn" if was_cancelling => {
                entries.push(TranscriptEntry::Notice("The agent finished after the interrupt request.".into()));
                self.stream.note_tool_printed();
            }
            "end_turn" | "error" => {}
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
        if entries.is_empty() {
            Vec::new()
        } else {
            vec![Effect::Print(entries)]
        }
    }

    pub(super) fn flush_tool_group(&mut self) -> Vec<TranscriptEntry> {
        let flushed = self.turn.flush_group();
        if !flushed.is_empty() {
            self.stream.note_tool_printed();
        }
        flushed
    }

    pub(super) fn record_tool_in_transcript(&mut self, update: &Value) {
        if let Some(id) = update["toolCallId"].as_str() {
            if let Some(call) = self.turn.tools().get(id) {
                let line = call.line_for(self.turn.tools().cwd(), self.turn.tools().home());
                if update["sessionUpdate"] == "tool_call" {
                    self.transcript.start_tool(id);
                }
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
                self.start_turn();
                entries = self.stream.close();
                entries.extend(self.flush_tool_group());
            }
            "turn_ended" => {
                if !replayed {
                    self.update_gateway(event);
                }
                // The broker sends this event before the v1 prompt reply and
                // after the v2 idle snapshot. Finalize each turn only once.
                let active = std::mem::take(&mut self.agent_turn);
                if !replayed && (!active || self.prompts_running > 0) {
                    return Vec::new();
                }
                return self.finish_foreground(event, replayed);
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
                        format!("Control moved to {name}. This pane is read-only. Press Ctrl-T to take control.")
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
            "startup_failed" if !self.startup_error_shown => {
                if let Some(msg) = event["message"].as_str().filter(|s| !s.is_empty()) {
                    self.record_startup_error(None, msg);
                    entries = self.stream.close();
                    let routed = self.route().map(|r| r.provider.as_str());
                    entries.extend(format_startup_failed_entries(
                        &self.target.harness,
                        routed,
                        msg,
                    ));
                }
            }
            "session_replaced" => {
                self.foreground = Default::default();
                self.activity = Default::default();
                self.usage = Default::default();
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
            "startup_error" if !self.startup_error_shown => {
                let code = event["code"].as_i64();
                let message = event["message"].as_str().unwrap_or("startup failed");
                self.record_startup_error(code, message);
                entries = self.stream.close();
                let routed = self.route().map(|r| r.provider.as_str());
                entries.extend(format_agent_error_with_context(
                    &self.target.harness,
                    routed,
                    code,
                    message,
                    &ErrorContext::Startup,
                ));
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
        let previous = self.session_id.clone();
        if let Some(sid) = result["sessionId"]
            .as_str()
            .or_else(|| meta["sessionId"].as_str())
        {
            self.session_id = sid.to_string();
        }
        // A preceding session_replaced event may already have reset this
        // pane and delivered updates for the new session.
        if previous != self.session_id {
            self.prompts_running = 0;
            self.agent_turn = false;
            self.foreground = Default::default();
            self.activity = Default::default();
            self.cancelling = false;
            self.turn_started_at = None;
            self.turn.reset();
            self.stream.reset();
            self.transcript.clear();
            self.usage = Default::default();
        }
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
        if !self.controlling || self.is_clearing() || (self.is_turn_running() && self.protocol < 2) {
            return;
        }
        while let Some(next) = self.queued.pop_front() {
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
        let message = rpc_message(err);
        if kind == Pending::Initialize && self.protocol == 2 && retry_v1(err) {
            self.protocol = 1;
            return self.start();
        }
        let mut out = Vec::new();
        if code == Some(ERR_READ_ONLY_OBSERVER) {
            self.controlling = false;
        }
        if kind == Pending::NewSession {
            out.push(notice(format!(
                "Could not start a new session: {message}. The current session continues."
            )));
            self.flush_queued_prompts(&mut out);
            return out;
        }
        if kind == Pending::Prompt {
            self.prompts_running = self.prompts_running.saturating_sub(1);
            out.extend(self.resolve_echo(None));
            self.record_prompt_error(&message, err);
            if code == Some(-32800) && !self.is_turn_running() {
                out.extend(self.turn_ended("cancelled"));
                self.flush_queued_prompts(&mut out);
                return out;
            }
            if !self.is_turn_running() {
                out.extend(self.turn_ended("error"));
            }
        }
        if matches!(
            kind,
            Pending::SetConfig(_) | Pending::SetMode(_, _) | Pending::SetModel(_, _) | Pending::SetPolicy
        ) {
            self.setup_rpc_failed = true;
        }
        let ctx = match &kind {
            Pending::Initialize | Pending::Join => ErrorContext::Startup,
            Pending::Prompt => ErrorContext::Prompt,
            Pending::SetConfig(id) | Pending::SetMode(id, _) | Pending::SetModel(id, _) => {
                ErrorContext::SetConfig(self.config.option_name(id))
            }
            Pending::SetPolicy => ErrorContext::SetPolicy,
            Pending::CancelActivity(name) => ErrorContext::CancelActivity(name.clone()),
            Pending::TakeControl => ErrorContext::TakeControl,
            Pending::NewSession => ErrorContext::Prompt,
        };
        if code == Some(ERR_READ_ONLY_OBSERVER) {
            out.push(notice("This pane is read-only, so the broker refused the request. Press Ctrl-T to take control."));
        } else if kind != Pending::Prompt || !self.streamed_error(&message) {
            if matches!(kind, Pending::Initialize | Pending::Join) {
                if self.startup_error_shown {
                    return out;
                }
                self.record_startup_error(code, &message);
            }
            let routed = self.route().map(|r| r.provider.as_str());
            let mut entries = format_agent_error_with_context(
                &self.target.harness,
                routed,
                code,
                &message,
                &ctx,
            );
            entries.push(blank());
            out.push(Effect::Print(entries));
        }
        if kind == Pending::Prompt && !self.is_turn_running() {
            self.flush_queued_prompts(&mut out);
        }
        out
    }
}
