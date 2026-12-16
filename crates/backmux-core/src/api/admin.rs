//! Resolve the assignment from the host launch and policy origin. A role,
//! session ID or tool parameter cannot select the built-in system policy.
use super::{actions::Reply, native::Runner, Config};
use crate::acp::{
    home::resolve_home_dir,
    policy::{self, ALL_TOOL_KINDS},
    policy_store,
};
use serde_json::{json, Value};

impl Config {
    pub fn admin(&self) -> bool {
        self.system_selected()
            && (self.caller_sandbox.launch_policy_name.is_none()
                || super::agents::system_active(&self.store_dir, &self.session_id))
    }

    pub fn system_selected(&self) -> bool {
        self.sandbox_admin
            && self.control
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
            json!({"name":name,"origin":origin(name),"skip_permissions":p.skip_permissions,"permissions":rules})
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
                "The session has no policy administration assignment.",
            ));
        }
        if name.starts_with("policy.") {
            return policies(name, x);
        }
        Err(error("Unknown administration command."))
    }
}
