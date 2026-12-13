//! Resolve the assignment from the host launch and policy origin. A role,
//! session ID or tool parameter cannot select the built-in system policy.
use super::{
    actions::{strings, Reply},
    native::Runner,
    McpServerConfig,
};
use crate::acp::{
    home::resolve_home_dir,
    policy::{self, ALL_TOOL_KINDS},
    policy_store,
};
use serde_json::{json, Value};

impl McpServerConfig {
    pub fn admin(&self) -> bool {
        self.system_selected()
            && (self.caller_sandbox.launch_policy_name.is_none()
                || super::agents::system_active(&self.store_dir, &self.session_id))
    }

    pub fn system_selected(&self) -> bool {
        self.sandbox_admin
            && self.control
            && !self.caller_sandbox.sandboxed
            && resolve_home_dir()
                .and_then(|h| policy::load_policy(&h, "system"))
                .is_ok_and(|spec| spec.builtin_system)
    }
}

fn error(msg: impl ToString) -> Reply {
    Reply::fail("policy_error", &msg.to_string(), "policy")
}

fn policies(action: &str, x: &Value) -> Result<Reply, Reply> {
    let home = resolve_home_dir().map_err(error)?;
    let name = x["name"].as_str().unwrap_or("");
    let origin = |name: &str| -> Value {
        if policy::policy_file_path(&home, name).is_ok_and(|p| p.is_file()) {
            json!("file")
        } else if crate::acp::policy_builtin::builtin_policy(name).is_some() {
            json!("builtin")
        } else {
            Value::Null
        }
    };
    let data = match action {
        "policy.list" => {
            let list = policy::list_policy_names(&home)
                .into_iter()
                .map(|n| json!({"name":n,"origin":origin(&n)}))
                .collect::<Vec<_>>();
            json!({"policies":list})
        }
        "policy.show" => {
            let p = policy::load_policy(&home, name).map_err(error)?;
            let mut rules = json!({});
            for kind in ALL_TOOL_KINDS {
                rules[kind.as_str()] = json!(p.permission_for(kind).as_str())
            }
            json!({"name":name,"origin":origin(name),"sandbox":p.sandbox,"network":p.network,"read_only":p.read_only,"volumes":p.volumes,"tmpfs":p.tmpfs,"ports":p.ports,"exclude_sections":p.exclude_sections,"skip_permissions":p.skip_permissions,"permissions":rules})
        }
        "policy.save" | "policy.rm" => {
            policy_store::write_override(&home, name, x["text"].as_str()).map_err(error)?;
            json!({"name":name,"origin":origin(name),"on_next_launch":true})
        }
        _ => return Err(error("Unknown policy operation.")),
    };
    Ok(Reply::ok(data))
}

impl Runner<'_> {
    pub fn administrative(&self, name: &str, x: &Value) -> Result<Reply, Reply> {
        if !self.config.admin() {
            return Err(error(
                "The session has no sandbox administration assignment.",
            ));
        }
        if name.starts_with("policy.") {
            return policies(name, x);
        }
        let mut args = vec![];
        if name == "sandbox.launch" {
            let agent = x["kind"] == "agent";
            let nested = self
                .config
                .action(if agent {
                    "agent.start"
                } else {
                    "process.launch"
                })
                .map_err(error)?;
            if let Some(p) = x["policy"].as_str() {
                args.extend(["--policy".into(), p.into()])
            }
            if x["sandbox"] == true || (x["policy"].is_null() && x["sandbox"].is_null()) {
                args.push("--sandbox".into())
            } else if x["sandbox"] == false {
                if !agent {
                    return Err(error("Use process.launch to launch without isolation."));
                }
                args.push("--no-sandbox".into())
            }
            if agent
                && ["network", "volume", "read_only", "tmpfs", "port"]
                    .iter()
                    .any(|k| x.get(k).is_some())
            {
                return Err(error(
                    "Use a named policy for ACP network and filesystem settings.",
                ));
            }
            if let Some(net) = x["network"].as_str() {
                args.extend(["--network".into(), net.into()])
            }
            if x["read_only"] == true {
                args.push("--read-only".into())
            }
            for (key, flag) in [
                ("volume", "--volume"),
                ("tmpfs", "--tmpfs"),
                ("port", "--publish"),
            ] {
                if let Some(items) = x.get(key) {
                    for v in strings(items) {
                        args.extend([flag.into(), v])
                    }
                }
            }
            let launch = Runner {
                isolation: Some(&args),
                ..*self
            };
            return launch.typed(nested, &x["launch"]);
        }
        if name == "sandbox.inspect" {
            let t = x["target"].as_str().unwrap();
            if t.starts_with('-') || t.contains('@') {
                return Err(error("Select a local process record."));
            }
            let info = self
                .command(&["info".into(), "--json".into(), t.into()], None, name)?
                .json()?;
            return Ok(Reply::ok(
                json!({"target":info["id"],"cwd":info["working"],"policy":info["policy"],"requested":info["sandbox"],"platform":std::env::consts::OS,"actual":null}),
            ));
        }
        if name == "sandbox.setup" {
            args.extend(["sandbox".into(), "setup".into()]);
            if x["print"] == true {
                args.push("--print".into())
            }
            if let Some(bin) = x["bin"].as_str() {
                args.extend(["--bin".into(), bin.into()])
            }
        } else if let Some(op) = name.strip_prefix("network.") {
            args.extend(["network".into(), op.into()]);
            if let Some(words) = x.get("args") {
                args.extend(strings(words))
            }
            for key in ["name", "target"] {
                if let Some(v) = x[key].as_str() {
                    if v.starts_with('-') || v.contains('@') {
                        return Err(error("Use a local network and target."));
                    }
                    args.push(v.into())
                }
            }
        } else {
            return Err(error("Unknown administration command."));
        }
        let out = self.command(&args, None, name)?;
        Ok(Reply::ok(
            json!({"stdout":out.stdout,"stderr":out.stderr,"cli_status":out.code}),
        ))
    }
}
