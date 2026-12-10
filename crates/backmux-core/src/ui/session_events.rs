//! Inbound ACP `session/update` and `_backmux/event` dispatch for `Session`.

use serde_json::Value;

use super::commands::TranscriptEntry;
use super::session::{blank, Effect, Session};
use super::session_stream::{content_text, msg_queued_notice};

impl Session {
    pub(super) fn on_update(&mut self, params: &Value) -> Vec<Effect> {
        let update = &params["update"];
        // A message from backmux msg arrives as a user turn the person did not
        // type, so its text is shown even while this pane's own prompt runs.
        let from_msg = params["_meta"]["backmux"]["msg"].is_object();
        let entries = match update["sessionUpdate"].as_str().unwrap_or("") {
            "user_message_chunk" if self.prompts_running > 0 && !from_msg => Vec::new(),
            "user_message_chunk" => {
                let text = content_text(update);
                self.transcript.append_user_chunk(&text);
                self.stream.user_chunk(&text)
            }
            "agent_message_chunk" => {
                let text = content_text(update);
                self.transcript.append_agent_chunk(&text);
                self.stream.agent_chunk(&text)
            }
            "agent_thought_chunk" => {
                let text = content_text(update);
                self.turn.thought_seen();
                self.transcript.append_thought_chunk(&text);
                self.stream.thought_chunk(&text)
            }
            "tool_call" => {
                let closed = self.stream.close();
                let printed = self.turn.tool_call(update);
                if let Some(id) = update["toolCallId"].as_str() {
                    if let Some(call) = self.turn.tools().get(id) {
                        self.transcript.upsert_tool(call);
                    }
                }
                [closed, printed].concat()
            }
            "tool_call_update" => {
                let printed = self.turn.tool_update(update);
                if let Some(id) = update["toolCallId"].as_str() {
                    if let Some(call) = self.turn.tools().get(id) {
                        self.transcript.upsert_tool(call);
                    }
                }
                printed
            }
            "plan" => self.turn.plan_update(update),
            "replay_complete" => self.stream.close(),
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
            _ => Vec::new(),
        };
        if entries.is_empty() {
            Vec::new()
        } else {
            vec![Effect::Print(entries)]
        }
    }

    pub(super) fn on_event(&mut self, params: &Value) -> Vec<Effect> {
        let event = &params["event"];
        let replayed = params["replayed"].as_bool().unwrap_or(false);
        let mut entries = Vec::new();
        match event["type"].as_str().unwrap_or("") {
            "replay_complete" => entries = self.stream.close(),
            "turn_started" => {
                if !self.is_turn_running() {
                    self.turn_started_at = Some(std::time::Instant::now());
                }
                self.agent_turn = true;
                entries = self.stream.close();
            }
            "turn_ended" => {
                self.agent_turn = false;
                if !self.is_turn_running() {
                    self.turn_started_at = None;
                }
                entries = [self.stream.close(), self.turn.end()].concat();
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
                        format!("Control moved to {name}. This pane is watching. Ctrl-T to take control.")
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
            "session_replaced" => entries.push(TranscriptEntry::Notice(
                "The broker could not resume the agent's earlier session and started a new one.".to_string(),
            )),
            "msg_queued" if !replayed => entries = msg_queued_notice(event),
            _ => {}
        }
        if entries.is_empty() {
            return Vec::new();
        }
        entries.push(blank());
        vec![Effect::Print(entries)]
    }
}
