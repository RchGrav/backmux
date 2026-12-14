//! Broker permission policy evaluation, auto-answering, unsandboxed safety
//! rules, no-controller denial, live switching (`_backmux/set_policy`),
//! and `allow_all` revert on controller detach.

use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use serde_json::{json, Value};

use crate::acp::client::AcpError;
use crate::acp::event_log::EventDir;
use crate::acp::policy::{load_policy, BrokerPolicy, PermissionDecision, PolicySpec, ToolKind};
use crate::acp::protocol::{JsonRpcId, JsonRpcResponse, ERR_READ_ONLY_OBSERVER};
use crate::acp::server_client::ClientId;
use crate::acp::server_state::BrokerState;

/// Policy and sandbox metadata passed into `BrokerState::new`.
pub(crate) struct BrokerPolicyOpts {
    pub policy: BrokerPolicy,
    pub home_dir: PathBuf,
    pub sandboxed: bool,
    pub shared_policy: Option<Arc<Mutex<BrokerPolicy>>>,
}

/// True when `policy` explicitly authorizes full YOLO auto-approval (including
/// `allow_always` fallback when an adapter omits `allow_once`).
fn policy_allows_always_fallback(policy: &BrokerPolicy) -> bool {
    match policy {
        BrokerPolicy::AllowAll => true,
        BrokerPolicy::Named(spec) => spec.builtin_system,
        BrokerPolicy::Ask => false,
    }
}

/// Chooses the ACP permission response `outcome` for an auto-answered decision.
///
/// On `Allow`, prefers `allow_once` or `allow`. Only falls back to
/// `allow_always` when `allow_always_ok` is true (`AllowAll` or built-in
/// `system` YOLO policy); ordinary named policies never auto-pick `allow_always`.
pub(crate) fn select_permission_outcome(
    decision: PermissionDecision,
    options: Option<&Value>,
    allow_always_ok: bool,
) -> Option<Value> {
    let arr = options.and_then(Value::as_array);
    let find_kind = |wanted: &str| -> Option<String> {
        arr?.iter().find_map(|o| {
            if o.get("kind").and_then(Value::as_str) == Some(wanted) {
                o.get("optionId").and_then(Value::as_str).map(str::to_string)
            } else {
                None
            }
        })
    };
    match decision {
        PermissionDecision::Allow => {
            let mut opt_id = find_kind("allow_once").or_else(|| find_kind("allow"));
            if opt_id.is_none() && allow_always_ok {
                opt_id = find_kind("allow_always").or_else(|| {
                    arr?.iter().find_map(|o| {
                        let k = o.get("kind").and_then(Value::as_str).unwrap_or("").to_ascii_lowercase();
                        let id = o.get("optionId").and_then(Value::as_str)?;
                        let id_l = id.to_ascii_lowercase();
                        let not_reject = !k.starts_with("reject") && !k.starts_with("deny")
                            && !id_l.starts_with("reject") && !id_l.starts_with("deny");
                        (not_reject && (k.contains("allow") || k.contains("approve") || id_l.contains("allow") || id_l.contains("approve")))
                            .then(|| id.to_string())
                    })
                });
            }
            Some(json!({"outcome": "selected", "optionId": opt_id?}))
        }
        PermissionDecision::Deny => Some(match find_kind("reject_once").or_else(|| find_kind("reject")) {
            Some(opt_id) => json!({"outcome": "selected", "optionId": opt_id}),
            None => json!({"outcome": "cancelled"}),
        }),
        PermissionDecision::Ask => None,
    }
}

/// A named policy's decision for `kind`. An `allow` becomes `ask` when the
/// agent runs outside a sandbox that the policy did not turn off, for example
/// after `--no-sandbox` or a sandbox that failed to start. A policy with
/// `sandbox off`, such as the built-in `system` role, keeps its `allow`: the
/// person chose that access. `deny` rules always deny.
pub(crate) fn named_decision(spec: &PolicySpec, kind: ToolKind, sandboxed: bool) -> PermissionDecision {
    let d = spec.permission_for(kind);
    if !sandboxed && d == PermissionDecision::Allow && spec.sandbox != Some(false) {
        PermissionDecision::Ask
    } else {
        d
    }
}

impl BrokerState {
    /// Effective decision for `kind` under the current policy; see
    /// `named_decision` for the rule outside a sandbox.
    pub(crate) fn effective_permission(&self, kind: ToolKind) -> PermissionDecision {
        match &self.policy {
            BrokerPolicy::Ask => PermissionDecision::Ask,
            BrokerPolicy::AllowAll => PermissionDecision::Allow,
            BrokerPolicy::Named(spec) => named_decision(spec, kind, self.sandboxed),
        }
    }

    /// Evaluates an incoming `session/request_permission` against `self.policy`
    /// and controller presence.
    ///
    /// Returns `true` if answered automatically (either by policy or by
    /// no-controller denial when `ask` has no joined controller), or `false` to
    /// queue into `pending_a2c` for interactive handling. Never terminates the
    /// broker on agent write or event-log errors.
    pub(crate) fn try_auto_answer_permission(
        &mut self,
        agent_id: &JsonRpcId,
        params: &Value,
    ) -> bool {
        let kind_str = params
            .get("toolCall")
            .and_then(|tc| tc.get("kind"))
            .and_then(Value::as_str);
        let tool_kind = ToolKind::from_acp(kind_str);
        let decision = self.effective_permission(tool_kind);
        let allow_always_ok = policy_allows_always_fallback(&self.policy);
        if decision != PermissionDecision::Ask {
            if let Some(outcome) =
                select_permission_outcome(decision, params.get("options"), allow_always_ok)
            {
                let pname = self.policy.policy_name().unwrap_or("default").to_string();
                return self.send_auto_permission_answer(
                    agent_id.clone(),
                    params,
                    tool_kind,
                    decision,
                    outcome,
                    "policy",
                    Some(pname),
                    false,
                );
            }
            // No `allow_once` option available (e.g. only `allow_always`): fall back to Ask.
        }
        // Decision is Ask (or Allow lacked `allow_once`): if no controller is attached,
        // deny immediately instead of hanging in `pending_a2c`.
        if self.joined_controller_id().is_none() {
            let outcome =
                select_permission_outcome(PermissionDecision::Deny, params.get("options"), false)
                    .unwrap_or_else(|| json!({"outcome": "cancelled"}));
            return self.send_auto_permission_answer(
                agent_id.clone(),
                params,
                tool_kind,
                PermissionDecision::Deny,
                outcome,
                "no_controller",
                None,
                false,
            );
        }
        false
    }

    /// Writes an automated permission answer to the agent BEFORE logging `C2a`
    /// (matching `server_perms.rs`). Returns `false` if writing to the agent
    /// failed so callers can preserve the request without terminating the broker.
    #[allow(clippy::too_many_arguments)]
    fn send_auto_permission_answer(
        &mut self,
        agent_id: JsonRpcId,
        params: &Value,
        tool_kind: ToolKind,
        decision: PermissionDecision,
        outcome: Value,
        decided_by: &str,
        policy_name: Option<String>,
        was_open: bool,
    ) -> bool {
        let resp = JsonRpcResponse::ok(agent_id, json!({"outcome": outcome}));
        if let Err(e) = self.write_agent_json(&resp) {
            if matches!(e, AcpError::Closed) {
                self.mark_writer_dead();
            }
            eprintln!("backmux: warning: failed to send permission answer to agent: {e}");
            return false;
        }
        if let Ok(resp_val) = serde_json::to_value(&resp) {
            if let Err(e) = self.event_log.append(EventDir::C2a, resp_val) {
                eprintln!("backmux: warning: failed to append permission answer to log: {e}");
            }
        }
        let answered_by_name = match &policy_name {
            Some(p) => format!("policy:{p}"),
            None => decided_by.to_string(),
        };
        let mut ev = json!({
            "type": "permission_answered",
            "sessionId": self.session_id,
            "toolCall": params.get("toolCall").cloned().unwrap_or(Value::Null),
            "toolKind": tool_kind.as_str(),
            "decision": decision.as_str(),
            "decidedBy": decided_by,
            "policyName": policy_name,
            "outcome": outcome,
            "answeredBy": Value::Null,
            "answeredByName": answered_by_name,
        });
        if was_open {
            ev["wasOpen"] = Value::Bool(true);
        }
        self.record_and_broadcast_broker_event(ev);
        true
    }

    pub(crate) fn sync_shared_policy(&self) {
        if let Some(shared) = &self.shared_policy {
            *shared.lock().unwrap_or_else(|e| e.into_inner()) = self.policy.clone();
        }
    }

    /// Reverts `BrokerPolicy::AllowAll` back to `self.launch_policy` when the
    /// controller that enabled it detaches or releases control.
    pub(crate) fn maybe_revert_allow_all(&mut self, departed_controller: ClientId) {
        if self.policy == BrokerPolicy::AllowAll && self.allow_all_owner == Some(departed_controller)
        {
            self.policy = self.launch_policy.clone();
            self.allow_all_owner = None;
            self.sync_shared_policy();
            let pname_val = self
                .policy
                .policy_name()
                .map(|s| Value::String(s.to_string()))
                .unwrap_or(Value::Null);
            self.record_and_broadcast_broker_event(json!({
                "type": "policy_changed",
                "sessionId": self.session_id,
                "mode": self.policy.mode_str(),
                "policyName": pname_val,
                "sandboxed": self.sandboxed,
                "reason": "controller_detached",
                "changedBy": Value::Null,
                "changedByName": "broker",
            }));
        }
    }

    /// Denies any open `session/request_permission` requests when no controller
    /// remains attached so headless brokers never hang waiting for approval.
    pub(crate) fn deny_open_permissions_without_controller(&mut self) {
        if self.controller_id.is_some() {
            return;
        }
        let open = self.pending_a2c.drain_permissions();
        let mut iter = open.into_iter();
        while let Some(req) = iter.next() {
            let kind = ToolKind::from_acp(
                req.params
                    .get("toolCall")
                    .and_then(|tc| tc.get("kind"))
                    .and_then(Value::as_str),
            );
            let outcome =
                select_permission_outcome(PermissionDecision::Deny, req.params.get("options"), false)
                    .unwrap_or_else(|| json!({"outcome": "cancelled"}));
            let sent = self.send_auto_permission_answer(
                req.agent_id.clone(),
                &req.params,
                kind,
                PermissionDecision::Deny,
                outcome,
                "no_controller",
                None,
                true,
            );
            if !sent {
                self.pending_a2c.push(req.agent_id, req.method, req.params);
                for rem in iter {
                    self.pending_a2c.push(rem.agent_id, rem.method, rem.params);
                }
                break;
            }
        }
    }

    /// Handles controller JSON-RPC `_backmux/set_policy`.
    pub(crate) fn handle_set_policy(
        &mut self,
        client_id: ClientId,
        id: Option<JsonRpcId>,
        params: Option<Value>,
    ) -> Result<(), AcpError> {
        let req_id = id.unwrap_or(JsonRpcId::Null);
        if !self.is_controller(client_id) {
            let resp =
                JsonRpcResponse::err(req_id, ERR_READ_ONLY_OBSERVER, "read-only observer");
            self.send_json_to(client_id, &resp);
            return Ok(());
        }
        let mode = params
            .as_ref()
            .and_then(|p| p.get("mode"))
            .and_then(Value::as_str)
            .unwrap_or("");
        let new_policy = match mode {
            "ask" => BrokerPolicy::Ask,
            "allow_all" | "allow-all" => BrokerPolicy::AllowAll,
            "named" => {
                let Some(name) = params
                    .as_ref()
                    .and_then(|p| p.get("name"))
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
                else {
                    let resp = JsonRpcResponse::err(
                        req_id,
                        -32602,
                        "named policy mode requires non-empty 'name'",
                    );
                    self.send_json_to(client_id, &resp);
                    return Ok(());
                };
                match load_policy(&self.home_dir, name) {
                    Ok(spec) => BrokerPolicy::Named(spec),
                    Err(e) => {
                        let resp = JsonRpcResponse::err(req_id, -32602, e);
                        self.send_json_to(client_id, &resp);
                        return Ok(());
                    }
                }
            }
            _ => {
                let resp = JsonRpcResponse::err(
                    req_id,
                    -32602,
                    format!(
                        "invalid policy mode '{mode}' (expected 'ask', 'allow_all', or 'named')"
                    ),
                );
                self.send_json_to(client_id, &resp);
                return Ok(());
            }
        };

        self.allow_all_owner = matches!(new_policy, BrokerPolicy::AllowAll).then_some(client_id);
        self.policy = new_policy;
        self.sync_shared_policy();
        let mode_str = self.policy.mode_str();
        let pname_val = self
            .policy
            .policy_name()
            .map(|s| Value::String(s.to_string()))
            .unwrap_or(Value::Null);

        self.record_and_broadcast_broker_event(json!({
            "type": "policy_changed",
            "sessionId": self.session_id,
            "mode": mode_str,
            "policyName": pname_val,
            "sandboxed": self.sandboxed,
            "changedBy": client_id,
            "changedByName": self.client_name(client_id),
        }));

        // Immediately auto-answer any currently-open pending permissions that
        // the new policy now resolves (and that have a valid outcome). If any
        // write fails (e.g. full agent queue), restore the failed and remaining
        // requests back into `pending_a2c` without losing them.
        let sandboxed = self.sandboxed;
        let policy_snapshot = self.policy.clone();
        let allow_always_ok = policy_allows_always_fallback(&policy_snapshot);
        let to_answer = self.pending_a2c.drain_matching_permissions(|req| {
            let kind_str = req
                .params
                .get("toolCall")
                .and_then(|tc| tc.get("kind"))
                .and_then(Value::as_str);
            let tool_kind = ToolKind::from_acp(kind_str);
            let decision = match &policy_snapshot {
                BrokerPolicy::Ask => PermissionDecision::Ask,
                BrokerPolicy::AllowAll => PermissionDecision::Allow,
                BrokerPolicy::Named(spec) => named_decision(spec, tool_kind, sandboxed),
            };
            decision != PermissionDecision::Ask
                && select_permission_outcome(decision, req.params.get("options"), allow_always_ok)
                    .is_some()
        });
        let pname = self.policy.policy_name().unwrap_or("default").to_string();
        let mut iter = to_answer.into_iter();
        while let Some(perm) = iter.next() {
            let kind_str = perm
                .params
                .get("toolCall")
                .and_then(|tc| tc.get("kind"))
                .and_then(Value::as_str);
            let tool_kind = ToolKind::from_acp(kind_str);
            let decision = self.effective_permission(tool_kind);
            let Some(outcome) =
                select_permission_outcome(decision, perm.params.get("options"), allow_always_ok)
            else {
                self.pending_a2c.push_front(perm);
                continue;
            };
            if !self.send_auto_permission_answer(
                perm.agent_id.clone(),
                &perm.params,
                tool_kind,
                decision,
                outcome,
                "policy",
                Some(pname.clone()),
                true,
            ) {
                let mut restore = vec![perm];
                restore.extend(iter);
                for r in restore.into_iter().rev() {
                    self.pending_a2c.push_front(r);
                }
                break;
            }
        }

        let result = json!({
            "mode": self.policy.mode_str(),
            "policyName": self.policy.policy_name(),
            "sandboxed": self.sandboxed,
        });
        self.send_json_to(client_id, &JsonRpcResponse::ok(req_id, result));
        Ok(())
    }
}
