use std::{
    path::PathBuf,
    sync::{Arc, Mutex},
};

/// Host-supplied caller context for an API or MCP session.
#[derive(Debug, Clone, Default)]
pub struct CallerScope {
    pub operator: bool,
    pub(crate) local_account: bool,
    pub(crate) connection: Arc<std::sync::OnceLock<String>>,
    pub cwd: Option<PathBuf>,
    /// Canonical 12-hex record IDs successfully started by this broker through delegation.
    pub delegated_ids: Arc<Mutex<Vec<String>>>,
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

use super::{native::Runner, Reply};
use serde_json::{json, Value};

impl Runner<'_> {
    /// One selection per managed execution. Outside the process tree the
    /// local CLI uses the account, while each MCP connection stays distinct.
    pub(super) fn participant(&self) -> Result<Value, Reply> {
        let caller = &self.config.caller;
        if let Some(source) = self.local_processes("") {
            let current = source.caller(&self.config.store_dir).map_err(|_| {
                Reply::fail(
                    "caller_unavailable",
                    "Cannot verify the current Backmux process.",
                    "access",
                )
            })?;
            if let Some(record) = current {
                let mut id = format!("process:{}:{}", record.store.id(), record.id.id());
                if let Some(execution) = &record.execution {
                    id.push(':');
                    id.push_str(execution.id.id());
                }
                let name = record
                    .name
                    .map(|s| self.masker.map_or_else(|| s.clone(), |m| m.mask_str(&s)));
                return Ok(json!({"kind":"process","id":id,"process":record.id,
                    "execution":record.execution,"name":name,"store":record.store}));
            }
        }
        if caller.local_account && std::env::var_os("BACKMUX_ID").is_none() {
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
