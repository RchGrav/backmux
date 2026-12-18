//! Passive discovery. A registry match alone grants no launch authority.
use super::super::{catalog::invalid, native::Runner, Config, Error, Reply};
use crate::acp::{
    harnesses::{all_harnesses, find_harness},
    registry::safe_path_segment,
};
use crate::bmux::{agents, evaluation::entries, Agent, Availability};
use serde_json::{json, Value};

fn local_adapter(entry: &Agent<'_>) -> bool {
    entry.availability == Availability::Installed
        && safe_path_segment(entry.id)
        && !entry.id.starts_with('-')
        && find_harness(entry.id).is_none()
}

impl Config {
    // A host that permits messaging alone still gets the original built-in
    // harnesses. Registry extensions require local broker launch access.
    fn registry_launch(&self) -> bool {
        self.control && self.action("agent.start").is_ok()
    }

    pub(in crate::api) fn check_harness(&self, id: &str, remote: bool) -> Result<(), Error> {
        if find_harness(id).is_some() {
            return Ok(());
        }
        if remote || !self.registry_launch() {
            return Err(invalid("Select a built-in harness for this destination."));
        }
        let available = entries().map_err(invalid)?;
        if !agents(&available, "")
            .iter()
            .any(|e| e.id == id && local_adapter(e))
        {
            return Err(invalid(
                "Select a built-in harness or an installed local ID from agent.harnesses.",
            ));
        }
        Ok(())
    }
}

impl Runner<'_> {
    pub(in crate::api) fn harnesses(&self, args: &Value) -> Result<Reply, Reply> {
        let entries = entries().map_err(super::failed)?;
        let registry = agents(&entries, args["search"].as_str().unwrap_or_default());
        let builtins: Vec<Value> = all_harnesses()
            .iter()
            .map(|h| json!({"name":h.name,"id":h.registry_id,"aliases":h.aliases}))
            .collect();
        let mut local = Vec::new();
        if self.config.registry_launch() {
            local.extend(
                registry
                    .iter()
                    .filter(|item| local_adapter(item))
                    .map(|item| item.id),
            );
        }
        let mut data = json!({"registry":registry,"builtins":builtins,"local":local});
        if let Some(mask) = self.masker {
            crate::vault::mask::mask_json_value(&mut data, mask);
        }
        Ok(Reply::ok(data))
    }
}

#[test]
fn messaging_alone_never_grants_registry_extensions() {
    let config = Config::default();
    assert!(config.check_harness("codex-acp", false).is_ok());
    assert!(!config.registry_launch());
    let launch = Config {
        verbs: vec!["acp".into()],
        ..config
    };
    assert!(launch.registry_launch());
    assert!(launch.check_harness("fixture-acp", true).is_err());
    assert!(!Config {
        control: false,
        ..launch
    }
    .registry_launch());
}
