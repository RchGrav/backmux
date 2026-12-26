//! Compact stubs for `api` submodules when optional features are disabled.
#![allow(dead_code)]

#[cfg(not(feature = "ai"))]
pub mod agents {
    use super::super::{native::Runner, Config, Error, Host, Reply};
    use serde_json::Value;
    use std::collections::HashMap;
    pub(in crate::api) type Sessions = HashMap<String, ()>;
    impl Config {
        pub(in crate::api) fn check_harness(&self, _id: &str, _remote: bool) -> Result<(), Error> {
            Err(super::super::catalog::invalid("Agent harnesses are not enabled in this build (FEAT_AI=0)."))
        }
    }
    impl Runner<'_> {
        pub(in crate::api) fn agent_list(&self) -> Result<Reply, Reply> {
            Err(Reply::fail("disabled", "Agents are not enabled in this build (FEAT_AI=0).", "agent.list"))
        }
        pub(in crate::api) fn harnesses(&self, _args: &Value) -> Result<Reply, Reply> {
            Err(Reply::fail("disabled", "Agents are not enabled in this build (FEAT_AI=0).", "agent.harnesses"))
        }
    }
    impl Host {
        pub(in crate::api) fn agent_call(&mut self, name: &str, _x: &Value, _background: bool) -> Result<Reply, Reply> {
            Err(Reply::fail("disabled", "Agents are not enabled in this build (FEAT_AI=0).", name))
        }
    }
}

#[cfg(not(feature = "ai"))]
pub mod tasks {
    use super::super::{native::Runner, Reply};
    use serde_json::Value;
    use std::collections::HashSet;
    pub(in crate::api) struct Binding;
    pub(in crate::api) fn finish(_binding: Result<Option<Binding>, Reply>, _method: &str, reply: Reply) -> Reply {
        reply
    }
    impl Runner<'_> {
        pub(in crate::api) fn task_binding(&self, _name: &str) -> Result<Option<Binding>, Reply> {
            Ok(None)
        }
        pub(in crate::api) fn native_launch<T>(
            &self,
            _name: &str,
            run: impl FnOnce() -> Result<T, Reply>,
            _evidence: impl FnOnce(&T) -> Reply,
        ) -> Result<T, Reply> {
            run()
        }
        pub(in crate::api) fn with_task(
            &self,
            action: &Value,
            args: &Value,
            _binding: Result<Option<Binding>, Reply>,
        ) -> Result<Reply, Reply> {
            Ok(self.typed(action, args).unwrap_or_else(|r| r))
        }
        pub(in crate::api) fn task_sources(&self, _task: &str) -> Result<HashSet<String>, Reply> {
            Err(Reply::fail("disabled", "Tasks are not enabled in this build (FEAT_AI=0).", "history"))
        }
        pub(in crate::api) fn todo(&self, name: &str, _args: &Value) -> Result<Reply, Reply> {
            Err(Reply::fail("disabled", "Todo is not enabled in this build (FEAT_AI=0).", name))
        }
        pub(in crate::api) fn issue(&self, name: &str, _args: &Value) -> Result<Reply, Reply> {
            Err(Reply::fail("disabled", "Issues are not enabled in this build (FEAT_AI=0).", name))
        }
        pub(in crate::api) fn task(&self, name: &str, _args: &Value) -> Result<Reply, Reply> {
            Err(Reply::fail("disabled", "Tasks are not enabled in this build (FEAT_AI=0).", name))
        }
    }
}

#[cfg(not(feature = "ai"))]
pub mod upstreams {
    use super::super::{native::Runner, Reply};
    use serde_json::Value;
    use std::path::Path;
    #[derive(Clone, Debug)]
    pub struct RegistrySnapshot;
    impl RegistrySnapshot {
        pub fn load(_path: &Path) -> Result<Self, String> {
            Ok(Self)
        }
    }
    impl Runner<'_> {
        pub(in crate::api) fn upstream_action(&self, name: &str, _x: &Value) -> Result<Reply, Reply> {
            Err(Reply::fail("disabled", "MCP upstreams are not enabled in this build (FEAT_AI=0).", name))
        }
    }
}

#[cfg(not(feature = "monty"))]
pub mod script {
    use super::super::{native::Runner, Reply};
    use serde_json::Value;
    pub const WORKER: &str = "backmux-script-worker";
    pub type WorkerFn = fn(&str, &Value) -> Result<Value, String>;
    pub fn install_worker(_f: WorkerFn) -> Result<(), WorkerFn> {
        Ok(())
    }
    impl Runner<'_> {
        pub(in crate::api) fn script(&self, name: &str, _args: &Value) -> Result<Reply, Reply> {
            Err(Reply::fail("disabled", "Monty scripting is not enabled in this build (FEAT_MONTY=0).", name))
        }
        pub(in crate::api) fn plan_script(&self, _args: &Value) -> Result<Vec<Value>, Reply> {
            Err(Reply::fail("disabled", "Monty scripting is not enabled in this build (FEAT_MONTY=0).", "script.run"))
        }
        pub(in crate::api) fn run_script(&self, name: &str, _args: &Value, _reqs: Vec<Value>) -> Result<Reply, Reply> {
            Err(Reply::fail("disabled", "Monty scripting is not enabled in this build (FEAT_MONTY=0).", name))
        }
    }
}

#[cfg(not(feature = "web"))]
pub mod web {
    use super::super::{native::Runner, Reply};
    use serde_json::Value;
    impl Runner<'_> {
        pub(in crate::api) fn web(&self, name: &str, _args: &Value) -> Result<Reply, Reply> {
            Err(Reply::fail("disabled", "Web server is not enabled in this build (FEAT_WEB=0).", name))
        }
    }
}

#[cfg(not(feature = "http"))]
pub mod peer_api {
    use super::super::{native::Runner, Reply};
    use serde_json::Value;
    impl Runner<'_> {
        pub(crate) fn try_peer_mesh_message(&self, _target: &str, _text: &str) -> Option<Result<Value, Reply>> {
            None
        }
        pub(in crate::api) fn peer_mesh(&self, name: &str, _args: &Value) -> Result<Reply, Reply> {
            Err(Reply::fail("disabled", "Peer mesh is not enabled in this slim build.", name))
        }
    }
}
