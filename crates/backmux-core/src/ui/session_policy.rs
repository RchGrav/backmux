//! Session config option updates (`session/set_config_option`, legacy v1
//! `session/set_mode`) and broker permission policy state (`_backmux/set_policy`,
//! `policy_changed`, `sandboxed`, and `sandboxFallback`).

use std::path::PathBuf;

use serde_json::{json, Value};

use super::commands::TranscriptEntry;
use super::config_picker::PolicyChoice;
use super::session::{Effect, Pending, Session};
use super::session_config::ConfigOptions;
use super::status::StatusPolicy;
use crate::acp::policy::load_policy;

pub(crate) fn parse_policy_meta(meta: &Value) -> PolicyChoice {
    match meta["policyMode"].as_str() {
        Some("allow_all") => PolicyChoice::AllowAll,
        Some("named") => meta["policyName"]
            .as_str()
            .filter(|s| !s.is_empty())
            .map(|s| PolicyChoice::Named(s.to_string()))
            .unwrap_or(PolicyChoice::Ask),
        _ => PolicyChoice::Ask,
    }
}

pub(crate) fn status_policy(choice: &PolicyChoice) -> Option<StatusPolicy> {
    match choice {
        PolicyChoice::Ask => None,
        PolicyChoice::AllowAll => Some(StatusPolicy::AllowAll),
        PolicyChoice::Named(name) => Some(StatusPolicy::Named(name.clone())),
    }
}

fn blank() -> TranscriptEntry {
    TranscriptEntry::Plain(String::new())
}

fn notice(text: impl Into<String>) -> Effect {
    Effect::Print(vec![TranscriptEntry::Notice(text.into()), blank()])
}

impl Session {
    pub fn config_options(&self) -> &ConfigOptions {
        &self.config
    }

    pub fn policy(&self) -> &PolicyChoice {
        &self.policy
    }

    pub fn is_sandboxed(&self) -> bool {
        self.sandboxed
    }

    pub(crate) fn apply_backmux_meta(&mut self, meta: &Value) {
        self.policy = parse_policy_meta(meta);
        if let Some(sb) = meta["sandboxed"].as_bool() {
            self.sandboxed = sb;
        }
        if let Some(fb) = meta["sandboxFallback"].as_str().filter(|s| !s.is_empty()) {
            self.sandbox_fallback = Some(fb.to_string());
        }
    }

    pub(crate) fn take_sandbox_fallback_notice(&mut self) -> Option<Effect> {
        if self.sandbox_fallback_shown {
            return None;
        }
        let msg = self.sandbox_fallback.clone()?;
        self.sandbox_fallback_shown = true;
        let shown = if self.controlling && self.target.desired_policy == Some(PolicyChoice::AllowAll) {
            msg.replace(
                "; running unsandboxed with permissions set to ask.",
                "; running unsandboxed (skipping permissions).",
            )
        } else {
            msg
        };
        Some(notice(shown))
    }

    /// The right side of the status line, from the config options.
    pub fn agent_status(&self) -> super::status::AgentStatus {
        super::status::AgentStatus {
            harness: self.target.harness.clone(),
            model: self.config.current_name("model"),
            thinking: self.config.current_name("thought_level"),
            mode: self.config.current_name("mode"),
            speed: self.config.current_name("speed"),
            machine: self.target.machine.clone(),
        }
    }

    /// Shift-Tab: the next value of the `mode` option.
    pub fn cycle_mode(&mut self) -> Vec<Effect> {
        if !self.controlling {
            return vec![notice("This pane is watching. Ctrl-T to take control.")];
        }
        let Some((id, next)) = self.config.next_value("mode") else {
            return vec![notice("The agent offers no modes.")];
        };
        let legacy = self.config.is_legacy_mode(&id);
        self.set_config_option(&id, &next.value, legacy)
    }

    /// Sets one config option value, using legacy `session/set_mode` for v1
    /// synthesized modes and `session/set_config_option` otherwise.
    pub fn set_config_option(&mut self, id: &str, value: &str, legacy_mode: bool) -> Vec<Effect> {
        if !self.controlling {
            return vec![notice("This pane is watching. Ctrl-T to take control.")];
        }
        if legacy_mode {
            let params = json!({"sessionId": self.session_id, "modeId": value});
            return vec![self.request(
                "session/set_mode",
                params,
                Pending::SetMode(id.to_string(), value.to_string()),
            )];
        }
        let params = json!({"sessionId": self.session_id, "configId": id, "value": value});
        vec![self.request(
            "session/set_config_option",
            params,
            Pending::SetConfig(id.to_string()),
        )]
    }

    /// Sends `_backmux/set_policy` to change the broker's active permission
    /// policy live, keeping `target.desired_policy` synchronized so taking
    /// control back (`Ctrl-T`) never reverts to an older choice.
    pub fn set_policy(&mut self, choice: &PolicyChoice) -> Vec<Effect> {
        self.target.desired_policy = match choice {
            PolicyChoice::AllowAll => Some(PolicyChoice::AllowAll),
            _ => None,
        };
        if !self.controlling {
            return vec![notice("This pane is watching. Ctrl-T to take control.")];
        }
        let params = match choice {
            PolicyChoice::Ask => json!({"mode": "ask"}),
            PolicyChoice::AllowAll => json!({"mode": "allow_all"}),
            PolicyChoice::Named(name) => json!({"mode": "named", "name": name}),
        };
        vec![self.request("_backmux/set_policy", params, Pending::SetPolicy)]
    }

    /// Applies the interface's desired policy if this pane holds control and
    /// the broker is not already on that policy. Never overrides a sandbox
    /// fallback back to a named policy (only explicit `AllowAll` applies).
    pub(crate) fn maybe_apply_desired_policy(&mut self) -> Vec<Effect> {
        if !self.controlling {
            return Vec::new();
        }
        let Some(want) = self.target.desired_policy.clone() else {
            return Vec::new();
        };
        if self.sandbox_fallback.is_some() && want != PolicyChoice::AllowAll {
            return Vec::new();
        }
        if self.policy == want {
            return Vec::new();
        }
        self.set_policy(&want)
    }

    pub(crate) fn on_set_policy_response(&mut self, result: &Value) -> Vec<Effect> {
        if let Some(sb) = result["sandboxed"].as_bool() {
            self.sandboxed = sb;
        }
        let next = match result["mode"].as_str() {
            Some("allow_all") => PolicyChoice::AllowAll,
            Some("named") => result["policyName"]
                .as_str()
                .map(|s| PolicyChoice::Named(s.to_string()))
                .unwrap_or(PolicyChoice::Ask),
            _ => PolicyChoice::Ask,
        };
        self.policy = next;
        Vec::new()
    }

    pub(crate) fn on_policy_changed_event(
        &mut self,
        event: &Value,
        replayed: bool,
    ) -> Vec<TranscriptEntry> {
        if let Some(sb) = event["sandboxed"].as_bool() {
            self.sandboxed = sb;
        }
        let next = match event["mode"].as_str() {
            Some("allow_all") => PolicyChoice::AllowAll,
            Some("named") => event["policyName"]
                .as_str()
                .map(|s| PolicyChoice::Named(s.to_string()))
                .unwrap_or(PolicyChoice::Ask),
            _ => PolicyChoice::Ask,
        };
        self.policy = next.clone();
        if replayed {
            return Vec::new();
        }
        if event["reason"].as_str() == Some("controller_detached") {
            return vec![TranscriptEntry::Notice(format!(
                "Permissions reverted to {} after controller detached.",
                next.label()
            ))];
        }
        let msg = match next {
            PolicyChoice::Ask => "Permissions: ask.".to_string(),
            PolicyChoice::AllowAll if self.sandboxed => "Permissions: allow-all.".to_string(),
            PolicyChoice::AllowAll => {
                "Permissions: allow-all. Warning: this agent is not sandboxed.".to_string()
            }
            PolicyChoice::Named(name) if self.sandboxed => format!("Permissions: policy {name}."),
            PolicyChoice::Named(name) => {
                let home = std::env::var_os("HOME")
                    .map(PathBuf::from)
                    .unwrap_or_default();
                let allows_any = load_policy(&home, &name).is_ok_and(|s| s.allows_any_tool());
                if allows_any {
                    format!(
                        "Permissions: policy {name}. Warning: this agent is not sandboxed; allow rules ask instead and sandbox settings do not apply."
                    )
                } else {
                    format!("Permissions: policy {name}. Note: this agent is not sandboxed.")
                }
            }
        };
        vec![TranscriptEntry::Notice(msg)]
    }
}

#[cfg(test)]
mod tests {
    use serde_json::{json, Value};

    use super::*;
    use crate::ui::session::{Effect, Session, SessionTarget};

    fn sends(effects: &[Effect]) -> Vec<Value> {
        effects
            .iter()
            .filter_map(|e| match e {
                Effect::Send(v) => Some(v.clone()),
                Effect::Print(_) => None,
            })
            .collect()
    }

    fn feed(s: &mut Session, msg: Value) -> Vec<Effect> {
        s.handle_line(&msg.to_string())
    }

    #[test]
    fn set_policy_ask_clears_desired_policy_so_take_control_does_not_revert_to_allow_all() {
        let target = SessionTarget {
            broker_id: "b1".into(),
            harness: "fake".into(),
            machine: None,
            cwd: "/tmp".into(),
            want_control: true,
            client_name: "interface".into(),
            desired_policy: Some(PolicyChoice::AllowAll),
        };
        let mut s = Session::new(target);
        let _ = s.start();
        let _ = feed(&mut s, json!({"jsonrpc": "2.0", "id": 1, "result": {
            "protocolVersion": 2, "_meta": {"backmux": {"role": "controller", "sessionId": "s1", "clientId": 1, "sandboxed": false}}
        }}));
        let on_join = feed(&mut s, json!({"jsonrpc": "2.0", "id": 2, "result": {
            "sessionId": "s1", "_meta": {"backmux": {"role": "controller", "policyMode": "ask", "sandboxed": false}}
        }}));
        assert!(sends(&on_join).iter().any(|m| m["method"] == "_backmux/set_policy" && m["params"]["mode"] == "allow_all"));
        let _ = feed(&mut s, json!({"jsonrpc": "2.0", "id": 3, "result": {"mode": "allow_all", "policyName": "allow-all", "sandboxed": false}}));

        let _ = s.set_policy(&PolicyChoice::Ask);
        let _ = feed(&mut s, json!({"jsonrpc": "2.0", "id": 4, "result": {"mode": "ask", "policyName": null, "sandboxed": false}}));

        let _ = feed(&mut s, json!({"jsonrpc": "2.0", "method": "_backmux/event", "params": {
            "sessionId": "s1", "replayed": false, "event": {"type": "controller_changed", "controller": 9, "controllerName": "bob"}
        }}));
        let _ = s.take_control();
        let after_tc = feed(&mut s, json!({"jsonrpc": "2.0", "id": 5, "result": {"role": "controller", "sessionId": "s1"}}));
        assert!(
            !sends(&after_tc).iter().any(|m| m["method"] == "_backmux/set_policy"),
            "Ctrl-T must not revert ask back to allow_all: {:?}",
            sends(&after_tc)
        );
    }
}
