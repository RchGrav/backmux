//! Passive native agent harness discovery.
use super::super::{catalog::invalid, native::Runner, Config, Error, Reply};
use crate::agent_registry::{self, all_harnesses, find_harness, safe_path_segment};
use crate::bmux::{agents, Availability};
use crate::util::sys::resolve_home_dir;
use serde_json::{json, Value};

fn local_native(id: &str, avail: &Availability) -> bool {
    *avail == Availability::Installed
        && safe_path_segment(id)
        && !id.starts_with('-')
        && find_harness(id).is_none()
}

impl Config {
    fn registry_launch(&self) -> bool {
        self.control
    }

    pub(in crate::api) fn check_harness(&self, id: &str, remote: bool) -> Result<(), Error> {
        if find_harness(id).is_some() {
            return Ok(());
        }
        if remote || !self.registry_launch() {
            return Err(invalid("Select a built-in harness for this destination."));
        }
        let home = resolve_home_dir().map_err(invalid)?;
        let manifest = agent_registry::load_manifest_cached_only(&home);
        let detected = agent_registry::detect_installed_agents(&manifest);
        let list = agents(&detected, "");
        if !list.iter().any(|e| e.id == id && local_native(e.id, &e.availability)) {
            return Err(invalid(
                "Select a built-in harness or an installed local ID from agent.harnesses.",
            ));
        }
        Ok(())
    }
}

impl Runner<'_> {
    pub(in crate::api) fn harnesses(&self, args: &Value) -> Result<Reply, Reply> {
        let home = resolve_home_dir().map_err(super::failed)?;
        let manifest = agent_registry::load_manifest_cached_only(&home);
        let detected = agent_registry::detect_installed_agents(&manifest);
        let registry = agents(&detected, args["search"].as_str().unwrap_or_default());
        let builtins: Vec<Value> = all_harnesses()
            .iter()
            .map(|h| json!({"name":h.id,"id":h.id,"bin":h.bin,"aliases":h.aliases,"models":h.default_models}))
            .collect();
        let mut local = Vec::new();
        if self.config.registry_launch() {
            local.extend(
                registry
                    .iter()
                    .filter(|item| local_native(item.id, &item.availability))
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
    let restricted = Config {
        control: false,
        ..config
    };
    assert!(!restricted.registry_launch());
    assert!(restricted.check_harness("fixture-acp", false).is_err());
    let launch = Config {
        control: true,
        ..restricted
    };
    assert!(launch.registry_launch());
    assert!(launch.check_harness("fixture-acp", true).is_err());
}
