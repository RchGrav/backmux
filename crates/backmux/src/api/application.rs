//! Local application services share a caller's action host. Only a trusted
//! local application can manage installations, routes and billable tests.
#[cfg(feature = "ai")]
use crate::bmux::{
    gateway::Route,
    journal,
    providers::{Endpoint, Result},
    saved::Connection,
};
#[cfg(not(feature = "ai"))]
type Result<T> = std::result::Result<T, String>;
use crate::{
    api::{self, Reply},
    util::sys::resolve_home_dir,
};
#[cfg(feature = "ai")]
use crate::{
    agent_registry::{self, DetectedAgent},
    util::cancel::CancelPipe,
};
#[cfg(feature = "ai")]
use serde_json::{json, Value};
#[cfg(not(feature = "ai"))]
use serde_json::Value;
use std::path::PathBuf;

use super::{services, BMUX_CATALOG};

pub struct Application {
    config: api::Config,
    actions: Option<api::Host>,
}
impl Application {
    pub fn new(store: PathBuf) -> Self {
        Self::with_local_commands(store, &[])
    }

    pub(crate) fn local_client(store: PathBuf) -> Self {
        let mut app =
            Self::with_local_commands(store, &["remote", "run", "detach", "server", "send", "stop"]);
        app.config.caller.local_account = true;
        app
    }

    #[cfg(test)]
    pub(crate) fn with_cwd(mut self, cwd: PathBuf) -> Self {
        self.config.caller.cwd = Some(cwd);
        self
    }

    /// The embedding application supplies additional local command verbs.
    /// Never derive this trusted set from a request or restored script.
    pub fn with_local_commands(store: PathBuf, commands: &[&str]) -> Self {
        let mut verbs = vec!["acp".into(), "manager".into()];
        for &verb in commands {
            if !verbs.iter().any(|v| v == verb) {
                verbs.push(verb.to_owned());
            }
        }
        Self {
            config: api::Config {
                control: true,
                verbs,
                store_dir: store,
                ..Default::default()
            },
            actions: None,
        }
    }

    /// Describe a method without opening a vault or starting a process.
    pub fn describe(&self, method: &str) -> Result<Value> {
        if services::is_service(method) {
            services::describe(&self.config, method)
        } else if method.starts_with("cli.") {
            return Err("Use a typed action name.".into());
        } else {
            self.config.describe_action(method)
        }
        .map_err(|e| e.to_string())
    }

    /// The trusted method catalog includes local services and the selected actions.
    pub fn catalog(&self) -> Result<Vec<Value>> {
        let mut methods: Vec<_> = self.config.actions().collect();
        for (name, _) in BMUX_CATALOG {
            methods.push(self.describe(name)?);
        }
        Ok(methods)
    }

    /// Open a stable newest-first view for local history navigation.
    #[cfg(feature = "ai")]
    pub fn usage_history(&self) -> Result<api::InferenceHistory> {
        api::InferenceHistory::open(&self.config.store_dir, journal::USAGE)
    }

    #[cfg(feature = "ai")]
    pub fn compatibility_history(&self) -> Result<api::InferenceHistory> {
        api::InferenceHistory::open(&self.config.store_dir, journal::COMPATIBILITY)
    }

    /// Share attachments and operation handles with the typed action API.
    pub fn actions(&mut self) -> Result<&mut api::Host> {
        if self.actions.is_none() {
            let mut config = self.config.clone();
            if !config.store_dir.as_os_str().is_empty() {
                config.vault_path = Some(config.store_dir.join("vault"));
            }
            config.backmux_bin = std::env::current_exe()
                .map_err(|e| e.to_string())?
                .display()
                .to_string();
            self.actions = Some(api::Host::open(config).map_err(|e| e.to_string())?);
        }
        Ok(self.actions.as_mut().unwrap())
    }

    /// Run a local service or a catalog action. The legacy session names
    /// share the action host's client, operation IDs and event cursors.
    pub fn dispatch(
        &mut self,
        method: &str,
        args: Value,
        background: Option<bool>,
    ) -> Result<Reply> {
        if method.starts_with("sessions.") {
            let action = services::session_action(method).map_err(|e| e.to_string())?;
            return self.dispatch(&action, args, background);
        }
        if !services::is_service(method) {
            return self
                .actions()?
                .call(method, args, background)
                .map_err(|e| e.to_string());
        }
        services::verify(method, &args).map_err(|e| e.to_string())?;
        if method == "connections.create" {
            return Err("ACP broker connections were removed in BM-61. Launch native CLIs directly.".into());
        }
        if method == "compatibility.test" {
            return Err("ACP compatibility testing was removed in BM-61.".into());
        }
        if background == Some(true) {
            return Err("This local service requires a foreground call.".into());
        }
        self.service(method, args).map(Reply::ok)
    }

    /// Apply the local client's catalog before either a foreground command
    /// or a cancellable interface operation enters the trusted host.
    pub(crate) fn client_dispatch(&mut self, method: &str, args: Value, background: bool) -> Result<Reply> {
        let method = services::client_method(method)
            .ok_or("Unknown operation. Run backmux api for the catalog.")?;
        if !services::is_service(method) {
            let spec = services::describe(&self.config, method).map_err(|e| e.to_string())?;
            super::validation::verify(method, &spec["inputSchema"], &args)
                .map_err(|e| e.to_string())?;
        }
        self.dispatch(method, args, Some(background))
    }

    /// Preserve the command output for existing local API clients.
    pub fn call(&mut self, method: &str, args: Value) -> Result<Value> {
        let mut reply = self.client_dispatch(method, args, false)?;
        if method.starts_with("sessions.") || !services::is_service(method) {
            Ok(reply.body)
        } else if reply.body["status"] == "error" {
            Err(reply.body["error"]["message"]
                .as_str()
                .unwrap_or("The operation failed.")
                .to_owned())
        } else {
            Ok(reply.body["data"].take())
        }
    }

    fn service(&self, method: &str, args: Value) -> Result<Value> {
        if !args.is_object() {
            return Err("Expected a JSON object.".into());
        }
        if method == "help" {
            return match args["method"].as_str() {
                Some(name) => services::describe(&self.config, name).map_err(|e| e.to_string()),
                None => Ok(services::list(&self.config, &args)),
            };
        }
        #[cfg(not(feature = "ai"))]
        {
            let _ = (self, method, resolve_home_dir);
            Err(format!("{method} is not enabled in this build (FEAT_AI=0)."))
        }
        #[cfg(feature = "ai")]
        {
        let store = &self.config.store_dir;
        let field = |k: &str| args[k].as_str().ok_or_else(|| format!("Provide {k}."));
        let confirmed = || {
            if args["confirmed"] == true {
                Ok(())
            } else {
                Err("Review the operation and set confirmed to true.")
            }
        };
        let endpoint = || {
            let id=field("provider")?;
            Endpoint::get(store,id).or_else(|e|{
                let cancel=CancelPipe::new_or_unarmed();
                crate::bmux::models_dev::Catalog::refresh(store,false,&cancel).map_err(|_|e)?;
                Endpoint::get(store,id)
            })
        };
        let agent = || registry_entry(&args);
        let search = args["search"].as_str().unwrap_or("");
        Ok(match method {
            "help" => match args["method"].as_str() {
                Some(name) => services::describe(&self.config, name).map_err(|e| e.to_string())?,
                None => services::list(&self.config, &args),
            },
            "agents.list" => {
                let home = resolve_home_dir()?;
                let manifest = agent_registry::load_manifest_cached_only(&home);
                let detected = agent_registry::detect_installed_agents(&manifest);
                json!(crate::bmux::agents(&detected, search))
            }
            "agents.inspect" => {
                let e = agent()?;
                let id = &e.agent.id;
                json!({
                    "agent": crate::bmux::agents(std::slice::from_ref(&e), "")[0],
                    "method": crate::bmux::gateway::harness::method(id),
                    "description": e.agent.description,
                    "provider_fallbacks": [],
                    "proxy_verified": crate::bmux::gateway::harness::verified_proxy(id)
                })
            }
            "agents.install" => {
                return Err("ACP adapter installation was removed in BM-61. Install native agent CLIs directly.".into());
            }
            "agents.prepare" => {
                return Err("ACP package preparation was removed in BM-61.".into());
            }
            "providers.list" => {
                let cancel=CancelPipe::new_or_unarmed();
                use crate::bmux::models_dev::Catalog;
                let result=Catalog::refresh(store,args["refresh"]==true,&cancel);
                let list=Endpoint::list(store);
                if args["details"]==true {
                    json!({"source":"https://models.dev/api.json","summary":Catalog::read(store).summary(),
                        "warning":result.err(),"providers":list.iter().map(|ep|json!({
                            "endpoint":ep,"variable":ep.catalog_variable,"source":if ep.catalog_variable.is_some(){"models.dev"}
                                else if matches!(ep.id.as_str(),"venice"|"openrouter"){"builtin"}else{"custom"}
                        })).collect::<Vec<_>>()})
                } else {json!(list)}
            },
            "providers.inspect" => json!(endpoint()?),
            "providers.configure" => {
                let ep: Endpoint = serde_json::from_value(args["endpoint"].clone())
                    .map_err(|_| "Invalid endpoint.")?;
                ep.configure(store)?;
                json!(ep)
            }
            "providers.test"
            | "models.list"
            | "models.inspect"
            | "models.refresh" => {
                let ep = endpoint()?;
                if !args["sort"].is_null() && args["sort"] != "price" {
                    return Err("Use price to sort by the lowest known input price.".into());
                }
                if method.ends_with("inspect") {
                    field("model")?;
                }
                if method.ends_with("test") {
                    confirmed()?;
                    if ep.catalog_variable.is_some() && args["base"]!=ep.base {
                        return Err("Confirm the provider base URL from providers.inspect.".into());
                    }
                    field("model")?;
                }
                let (rows, warning) = ep.catalog(store, method.ends_with("refresh"))?;
                if method.ends_with("inspect") || method.ends_with("test") {
                    let id = field("model")?;
                    let m = rows.iter().find(|m| m.id == id).ok_or("Unknown model.")?;
                    if method.ends_with("test") {
                        ep.approve_destination(store)?;
                        m.check_endpoint(store,&ep)?;
                        json!({"reply":"OK"})
                    } else {
                        json!(m)
                    }
                } else {
                    let rows = crate::bmux::Model::matching(
                        &rows,
                        search,
                        args["tools"] == true,
                        args["sort"] == "price",
                    );
                    json!({"models":rows,"warning":warning})
                }
            }
            "compatibility.list" => journal::list(store, journal::COMPATIBILITY, &args)?,
            "connections.list" => Value::Array(
                Connection::list(store)?
                    .iter()
                    .map(Connection::report)
                    .collect(),
            ),
            "connections.inspect" => Connection::get(store, field("broker")?)?.report(),
            "usage.list" => journal::list(store, journal::USAGE, &args)?,
            "usage.summary" => journal::summary(store)?,
            _ => return Err("Unknown operation. Run backmux api for the catalog.".into()),
        })
        }
    }
}

#[cfg(feature = "ai")]
#[allow(dead_code)]
fn route_input(args: &Value) -> Result<(DetectedAgent, Route)> {
    let route: Route =
        serde_json::from_value(args["route"].clone()).map_err(|_| "Invalid route.")?;
    route.validate()?;
    if !route.offline && args["confirmed"] != true {
        return Err("Review the operation and set confirmed to true.".into());
    }
    Ok((registry_entry(args)?, route))
}

#[cfg(feature = "ai")]
fn registry_entry(args: &Value) -> Result<DetectedAgent> {
    let id = args["id"].as_str().ok_or("Provide id.")?;
    let home = resolve_home_dir()?;
    let manifest = agent_registry::load_manifest_cached_only(&home);
    let entry = agent_registry::detect_installed_agents(&manifest)
        .into_iter()
        .find(|e| e.agent.id == id)
        .ok_or_else(|| format!("Unknown agent {id}."))?;
    Ok(entry)
}
