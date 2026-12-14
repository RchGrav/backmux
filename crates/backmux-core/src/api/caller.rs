use crate::acp::policy::{BrokerPolicy, PermissionDecision, ToolKind};
use std::{
    path::PathBuf,
    sync::{Arc, Mutex},
};

/// The host derives this scope from the broker launch and its live policy.
#[derive(Debug, Clone, Default)]
pub struct CallerSandboxPolicy {
    pub sandboxed: bool,
    pub operator: bool,
    pub launch_policy_name: Option<String>,
    pub live_policy: Option<Arc<Mutex<BrokerPolicy>>>,
    pub cwd: Option<PathBuf>,
    /// Canonical 12-hex record IDs successfully started by this broker through delegation.
    pub delegated_ids: Arc<Mutex<Vec<String>>>,
}

impl CallerSandboxPolicy {
    /// Records a canonical 12-hex ID of a child record started by this broker.
    pub fn record_delegated_id(&self, id: &str) {
        if id.len() != 12 || !id.bytes().all(|b| b.is_ascii_hexdigit()) {
            return;
        }
        let mut list = self.delegated_ids.lock().unwrap_or_else(|e| e.into_inner());
        if !list.iter().any(|x| x == id) {
            list.push(id.to_string());
        }
    }

    pub fn delegated_ids_snapshot(&self) -> Vec<String> {
        self.delegated_ids
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    pub fn delegate_denied(&self) -> bool {
        self.live_policy.as_ref().is_some_and(|p| {
            p.lock()
                .unwrap_or_else(|e| e.into_inner())
                .evaluate(ToolKind::Execute)
                == PermissionDecision::Deny
        })
    }

    pub fn delegate_policy_name(&self) -> Option<String> {
        if let Some(p) = &self.live_policy {
            if let BrokerPolicy::Named(spec) = &*p.lock().unwrap_or_else(|e| e.into_inner()) {
                return Some(spec.name.clone());
            }
        }
        self.launch_policy_name.clone()
    }
}
