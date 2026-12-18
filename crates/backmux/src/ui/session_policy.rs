//! Session config option updates (`session/set_config_option`, legacy v1
//! `session/set_mode`) and broker permission policy state (`_backmux/set_policy`
//! and `policy_changed`).

use serde_json::{json, Value};

use super::commands::TranscriptEntry;
use super::config_picker::PolicyChoice;
use super::session::{Effect, Pending, Session};
use super::session_config::ConfigOptions;
use super::status::StatusPolicy;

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

    pub(crate) fn has_pending_setup_rpcs(&self) -> bool {
        self.pending.values().any(|p| {
            matches!(
                p,
                Pending::SetConfig(_)
                    | Pending::SetMode(_, _)
                    | Pending::SetModel(_, _)
                    | Pending::SetPolicy
            )
        })
    }

    pub(crate) fn take_setup_rpc_failed(&mut self) -> bool {
        std::mem::take(&mut self.setup_rpc_failed)
    }

    pub(crate) fn clear_setup_rpc_failed(&mut self) {
        self.setup_rpc_failed = false;
    }

    pub(crate) fn apply_backmux_meta(&mut self, meta: &Value) {
        self.activity.active.restore(&meta["activities"]);
        self.update_gateway(meta);
        self.policy = parse_policy_meta(meta);
    }

    /// The right side of the status line, from the config options.
    pub fn agent_status(&self) -> super::status::AgentStatus {
        let provider = match self.route() {
            Some(r) if r.offline => Some("proxy:offline".into()),
            Some(r) => Some(format!("proxy:{}", r.provider)),
            None => Some(self.key_provider.as_ref().map_or_else(||"direct".into(),|p|format!("direct · {p}"))),
        };
        super::status::AgentStatus {
            harness: self.target.harness.clone(),
            provider,
            model: self.route().map(|r| r.model.clone()).or_else(|| self.config.current_name("model")),
            context: self.usage.percent(),
            thinking: self.config.current_name("thought_level"),
            mode: self.config.current_name("mode"),
            speed: self.config.current_name("speed"),
            machine: self.target.machine.clone(),
        }
    }

    /// Shift-Tab: the next value of the `mode` option.
    pub fn cycle_mode(&mut self) -> Vec<Effect> {
        if !self.controlling {
            return vec![notice("This pane is read-only. Press Ctrl-T to take control.")];
        }
        let Some((id, next)) = self.config.next_value("mode") else {
            return vec![notice("The agent offers no modes.")];
        };
        self.set_config_option(&id, &next.value)
    }

    /// Sets one config option value, using legacy `session/set_mode` or
    /// `session/set_model` for synthesized options and
    /// `session/set_config_option` otherwise.
    pub fn set_config_option(&mut self, id: &str, value: &str) -> Vec<Effect> {
        if !self.controlling {
            return vec![notice("This pane is read-only. Press Ctrl-T to take control.")];
        }
        let request = self.config.request(&self.session_id, self.protocol as u32, id, &json!(value));
        let (method, params) = match request {
            Ok(r)=>r,
            Err(message)=>return vec![notice(message)],
        };
        let kind=match method {
            "session/set_mode"=>Pending::SetMode(id.into(),value.into()),
            "session/set_model"=>Pending::SetModel(id.into(),value.into()),
            _=>Pending::SetConfig(id.into()),
        };
        vec![self.request(method, params, kind)]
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
            return vec![notice("This pane is read-only. Press Ctrl-T to take control.")];
        }
        let params = match choice {
            PolicyChoice::Ask => json!({"mode": "ask"}),
            PolicyChoice::AllowAll => json!({"mode": "allow_all"}),
            PolicyChoice::Named(name) => json!({"mode": "named", "name": name}),
        };
        vec![self.request("_backmux/set_policy", params, Pending::SetPolicy)]
    }

    /// Applies the interface's desired policy if this pane holds control and
    /// the broker is not already on that policy.
    pub(crate) fn maybe_apply_desired_policy(&mut self) -> Vec<Effect> {
        if !self.controlling {
            return Vec::new();
        }
        let Some(want) = self.target.desired_policy.clone() else {
            return Vec::new();
        };
        if self.policy == want {
            return Vec::new();
        }
        self.set_policy(&want)
    }

    pub(crate) fn on_set_policy_response(&mut self, result: &Value) -> Vec<Effect> {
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
            PolicyChoice::AllowAll => "Permissions: allow-all.".to_string(),
            PolicyChoice::Named(name) => format!("Permissions: policy {name}."),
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
            "protocolVersion": 2, "_meta": {"backmux": {"role": "controller", "sessionId": "s1", "clientId": 1}}
        }}));
        let on_join = feed(&mut s, json!({"jsonrpc": "2.0", "id": 2, "result": {
            "sessionId": "s1", "_meta": {"backmux": {"role": "controller", "policyMode": "ask"}}
        }}));
        assert!(sends(&on_join).iter().any(|m| m["method"] == "_backmux/set_policy" && m["params"]["mode"] == "allow_all"));
        let _ = feed(&mut s, json!({"jsonrpc": "2.0", "id": 3, "result": {"mode": "allow_all", "policyName": "allow-all"}}));

        let _ = s.set_policy(&PolicyChoice::Ask);
        let _ = feed(&mut s, json!({"jsonrpc": "2.0", "id": 4, "result": {"mode": "ask", "policyName": null}}));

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

    #[test]
    fn setup_rpc_tracking_and_failed_flag() {
        let target = SessionTarget {
            broker_id: "b2".into(),
            harness: "fake".into(),
            machine: None,
            cwd: "/tmp".into(),
            want_control: true,
            client_name: "interface".into(),
            desired_policy: None,
        };
        let mut s = Session::new(target);
        let _ = s.start();
        let _ = feed(&mut s, json!({"jsonrpc": "2.0", "id": 1, "result": {
            "protocolVersion": 2, "_meta": {"backmux": {"role": "controller", "sessionId": "s1", "clientId": 1}}
        }}));
        let _ = feed(&mut s, json!({"jsonrpc": "2.0", "id": 2, "result": {
            "sessionId": "s1",
            "configOptions": [{"id": "model", "name": "Model", "category": "model", "currentValue": "sonnet",
                "options": [{"value": "sonnet", "name": "sonnet"}, {"value": "opus", "name": "opus"}]}],
            "_meta": {"backmux": {"role": "controller", "policyMode": "ask"}}
        }}));
        assert!(!s.has_pending_setup_rpcs());
        let sent = sends(&s.set_config_option("model", "opus"));
        let rpc_id = sent[0]["id"].as_u64().unwrap();
        assert!(s.has_pending_setup_rpcs());

        let err_effects = feed(&mut s, json!({
            "jsonrpc": "2.0", "id": rpc_id, "error": {"code": -32601, "message": "Method not found"}
        }));
        assert!(!s.has_pending_setup_rpcs());
        assert!(s.take_setup_rpc_failed());
        assert!(!s.take_setup_rpc_failed());
        let txt = format!("{err_effects:?}");
        assert!(txt.contains("does not support that setting"), "{txt}");
        assert!(!txt.contains("stopped unexpectedly"), "{txt}");
    }
}
