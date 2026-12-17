use std::{
    path::PathBuf,
    sync::{Arc, Mutex},
};

/// Host-supplied caller context for an API or MCP session.
#[derive(Debug, Clone, Default)]
pub struct CallerScope {
    pub operator: bool,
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
