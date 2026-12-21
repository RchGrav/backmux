//! API / MCP handlers for `web.status`, `web.control`, and `web.open`.
use super::native::Runner;
use super::reply::Reply;
use crate::web::manage;
use crate::web::state::WebConfigFile;
use serde_json::Value;

impl Runner<'_> {
    pub(super) fn web(&self, name: &str, args: &Value) -> Result<Reply, Reply> {
        let store = &self.config.store_dir;
        if store.as_os_str().is_empty() {
            return Err(Reply::fail("web_unavailable", "No local Backmux store.", name));
        }
        let fallback_cwd = if self.config.caller.cwd.is_none() {
            std::env::current_dir().ok()
        } else {
            None
        };
        let proj_root = self.config.caller.cwd.as_deref().or(fallback_cwd.as_deref());
        match name {
            "web.status" => Ok(Reply::ok(manage::read_status_snapshot(store, proj_root))),
            "web.open" => {
                let start = args["start"].as_bool().unwrap_or(true);
                let launch = args["launch"].as_bool().unwrap_or(true);
                manage::open_authenticated(store, proj_root, start, launch)
                    .map(Reply::ok)
                    .map_err(|e| Reply::fail("web_error", &e, name))
            }
            "web.control" => {
                let action = args["action"]
                    .as_str()
                    .ok_or_else(|| Reply::fail("invalid_operand", "Provide action.", name))?;
                match action {
                    "configure" => {
                        let mut cfg = WebConfigFile::load(store);
                        manage::apply_config_patch(&mut cfg, args)
                            .map_err(|e| Reply::fail("invalid_config", &e, name))?;
                        cfg.save(store)
                            .map_err(|e| Reply::fail("web_error", &e, name))?;
                        Ok(Reply::ok(manage::read_status_snapshot(store, proj_root)))
                    }
                    "start" => {
                        let mut cfg = WebConfigFile::load(store);
                        let has_patch = args.as_object().is_some_and(|m| m.len() > 1);
                        let override_cfg = if has_patch {
                            manage::apply_config_patch(&mut cfg, args)
                                .map_err(|e| Reply::fail("invalid_config", &e, name))?;
                            Some(cfg)
                        } else {
                            None
                        };
                        manage::start_service(store, proj_root, override_cfg)
                            .map(|_| Reply::ok(manage::read_status_snapshot(store, proj_root)))
                            .map_err(|e| Reply::fail("web_error", &e, name))
                    }
                    "stop" => manage::stop_service(store)
                        .map(|_| Reply::ok(manage::read_status_snapshot(store, proj_root)))
                        .map_err(|e| Reply::fail("web_error", &e, name)),
                    "restart" => {
                        let _ = manage::stop_service(store);
                        manage::start_service(store, proj_root, None)
                            .map(|_| Reply::ok(manage::read_status_snapshot(store, proj_root)))
                            .map_err(|e| Reply::fail("web_error", &e, name))
                    }
                    "renew" => manage::trigger_renew(store)
                        .map(Reply::ok)
                        .map_err(|e| Reply::fail("web_error", &e, name)),
                    other => Err(Reply::fail(
                        "invalid_operand",
                        &format!("Unknown web.control action '{other}'."),
                        name,
                    )),
                }
            }
            _ => Err(Reply::fail("unsupported", name, "dispatch")),
        }
    }
}
