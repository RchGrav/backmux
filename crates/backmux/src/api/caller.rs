use std::{
    path::PathBuf,
    sync::{Arc, Mutex},
};

/// Host-supplied caller context for an API or MCP session.
#[derive(Debug, Clone, Default)]
pub struct CallerScope {
    pub operator: bool,
    /// Verified transport identity, never accepted from action parameters.
    #[cfg_attr(not(feature = "http"), allow(dead_code))]
    pub(crate) authenticated_peer: Option<String>,
    pub(crate) local_account: bool,
    #[cfg(feature = "ai")]
    pub(crate) reviewer_authorized: bool,
    pub(crate) actor_override: Option<(String, String)>,
    pub(crate) connection: Arc<std::sync::OnceLock<String>>,
    pub cwd: Option<PathBuf>,
    /// Canonical 12-hex record IDs successfully started by this broker through delegation.
    pub delegated_ids: Arc<Mutex<Vec<String>>>,
    /// Test-only authenticated process observation so unit tests can exercise
    /// `Runner::participant()` without mutating the process-wide `ProcessSource`.
    #[cfg(test)]
    pub(crate) test_process: Option<super::ProcessObservation>,
}

impl CallerScope {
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
}

use super::{native::Runner, ProcessObservation, Reply};
use serde_json::{json, Value};

impl Runner<'_> {
    pub(crate) fn participant_from_record(&self, record: ProcessObservation) -> Value {
        let mut id = format!("process:{}:{}", record.store.id(), record.id.id());
        if let Some(execution) = &record.execution {
            id.push(':');
            id.push_str(execution.id.id());
        }
        let name = record
            .name
            .map(|s| self.masker.map_or_else(|| s.clone(), |m| m.mask_str(&s)));
        let out = json!({
            "kind": "process",
            "id": id,
            "process": record.id,
            "execution": record.execution,
            "name": name,
            "store": record.store,
        });
        #[cfg(feature = "ai")]
        if !self.config.store_dir.as_os_str().is_empty() {
            if let Some(pid) = crate::personas::help_read::lookup_active_persona_id(
                &self.config.store_dir,
                record.id.id(),
            ) {
                let mut out = out;
                out["persona_id"] = json!(pid);
                return out;
            }
        }
        out
    }

    /// One selection per managed execution. Outside the process tree the
    /// local CLI uses the account, while each MCP connection stays distinct.
    pub(crate) fn participant(&self) -> Result<Value, Reply> {
        let caller = &self.config.caller;
        #[cfg(test)]
        if let Some(record) = &caller.test_process {
            return Ok(self.participant_from_record(record.clone()));
        }
        if let Some(source) = self.local_processes("") {
            let current = source.caller(&self.config.store_dir).map_err(|_| {
                Reply::fail(
                    "caller_unavailable",
                    "Cannot verify the current Backmux process.",
                    "access",
                )
            })?;
            if let Some(record) = current {
                let p = self.participant_from_record(record);
                let has_persona = p["persona_id"]
                    .as_str()
                    .is_some_and(|s| !s.trim().is_empty());
                if has_persona || caller.actor_override.is_none() {
                    return Ok(p);
                }
            }
        }
        if let Some((id, name)) = &caller.actor_override {
            let clean_name = self
                .masker
                .map_or_else(|| name.clone(), |m| m.mask_str(name));
            return Ok(json!({
                "kind": "account",
                "id": id,
                "name": clean_name,
            }));
        }
        if caller.local_account {
            return Ok(
                json!({"kind":"account","id":format!("account:{}",unsafe{libc::geteuid()})}),
            );
        }
        let id = caller
            .connection
            .get_or_init(|| format!("connection:{:032x}", rand::random::<u128>()));
        Ok(json!({"kind":"connection","id":id}))
    }
}

#[cfg(feature = "ai")]
impl Runner<'_> {
    pub(crate) fn require_replication_authority(&self, action: &str) -> Result<(), Reply> {
        if self.config.caller.authenticated_peer.is_some() {
            return Ok(());
        }
        let actor = self.participant()?;
        if super::persona_api::is_persona_operator(self, &actor) {
            return Ok(());
        }
        Err(Reply::fail(
            "forbidden",
            "Replication ingress requires an authenticated peer or human operator.",
            action,
        ))
    }
}
