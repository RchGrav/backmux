//! Native agent discovery. Legacy ACP broker sessions were removed in BM-61.
mod harnesses;
pub(super) mod peers;
use super::{native::Runner, Host, Reply};
use serde_json::{json, Value};
use std::collections::HashMap;

type Result<T> = std::result::Result<T, Reply>;
pub(super) type Sessions = HashMap<String, ()>;

pub(super) fn failed(msg: impl ToString) -> Reply {
    Reply::fail("agent_error", &msg.to_string(), "agent")
}

impl Runner<'_> {
    pub(super) fn agent_list(&self) -> Result<Reply> {
        let store = &self.config.store_dir;
        if store.as_os_str().is_empty() {
            return Err(failed("No local store."));
        }
        let peers = peers::collect_peers(store, self);
        let mut data = json!({"brokers": [], "peers": peers});
        if let Some(mask) = self.masker {
            crate::vault::mask::mask_json_value(&mut data, mask);
        }
        Ok(Reply::ok(data))
    }
}

impl Host {
    pub(super) fn agent_call(&mut self, name: &str, _x: &Value, _background: bool) -> Result<Reply> {
        Err(Reply::fail(
            "removed",
            &format!("{name} used legacy ACP brokers, which were removed in BM-61. Launch native agent CLIs via process.launch or Ctrl-Space /."),
            name,
        ))
    }
}
