//! Local application services share a caller's action host. Only a trusted
//! local application can manage installations, routes and billable tests.
use crate::bmux::{
    evaluation,
    gateway::Route,
    journal,
    providers::{self, Endpoint, Result},
    saved::Connection,
};
use crate::{
    acp::{
        install::{install_agent, InstallOutcome},
        probe_io::CancelPipe,
        registry::*,
    },
    api::{
        self,
        launch::{BrokerLaunch, BrokerPlan},
        native::Runner,
        Reply,
    },
};
use serde_json::{json, Value};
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
            Self::with_local_commands(store, &["remote", "run", "detach", "server", "send"]);
        app.config.caller.local_account = true;
        app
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
        if method.starts_with("bmux.") {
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
    pub fn usage_history(&self) -> Result<api::InferenceHistory> {
        api::InferenceHistory::open(&self.config.store_dir, journal::USAGE)
    }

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
        if method.starts_with("bmux.sessions.") {
            let action = services::session_action(method).map_err(|e| e.to_string())?;
            return self.dispatch(&action, args, background);
        }
        if !method.starts_with("bmux.") {
            return self
                .actions()?
                .call(method, args, background)
                .map_err(|e| e.to_string());
        }
        services::verify(method, &args).map_err(|e| e.to_string())?;
        if method == "bmux.connections.create" {
            let (entry, route) = route_input(&args)?;
            let dir = PathBuf::from(args["directory"].as_str().unwrap_or("."))
                .canonicalize()
                .map_err(|e| e.to_string())?;
            let launch = BrokerLaunch {
                plan: BrokerPlan {
                    harness: Some(entry.agent.id.clone()),
                    command: route.command(),
                    ..Default::default()
                },
                policy: Some("default".into()),
                operator: true,
                ..Default::default()
            };
            let host = self.actions()?;
            host.refresh_output().map_err(|e| e.to_string())?;
            let binding = Runner::new(&host.config, Some(&host.masker)).task_binding("agent.start");
            let run = move |runner: &Runner<'_>| {
                let reply = runner.operator_broker(&dir, launch)
                    .map(|r| Reply::ok(json!(r)))
                    .unwrap_or_else(|r| r);
                Ok(super::tasks::finish(binding, "agent.start", reply))
            };
            if background == Some(true) {
                return host.background(run).map_err(|e| e.to_string());
            }
            return Ok(run(&Runner::new(&host.config, Some(&host.masker))).unwrap_or_else(|r| r));
        }
        if method == "bmux.compatibility.test" {
            let (entry, route) = route_input(&args)?;
            let cancel = CancelPipe::new().map_err(|e| e.to_string())?;
            if background != Some(true) {
                return Ok(Reply::ok(evaluation::test(
                    &self.config.store_dir,
                    &entry,
                    route,
                    None,
                    cancel,
                )));
            }
            let store = self.config.store_dir.clone();
            let host = self.actions()?;
            host.refresh_output().map_err(|e| e.to_string())?;
            return host
                .start_operation(move |op| {
                    let stop = cancel.clone();
                    op.on_cancel(move || stop.cancel());
                    let report = evaluation::test(&store, &entry, route, None, cancel.clone());
                    if cancel.is_cancelled() {
                        Reply::new("cancelled", report)
                    } else {
                        Reply::ok(report)
                    }
                })
                .map_err(|e| e.to_string());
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
            .ok_or("Unknown operation. Run backmux bmux for the catalog.")?;
        if !method.starts_with("bmux.") {
            let spec = services::describe(&self.config, method).map_err(|e| e.to_string())?;
            super::validation::verify(method, &spec["inputSchema"], &args)
                .map_err(|e| e.to_string())?;
        }
        self.dispatch(method, args, Some(background))
    }

    /// Preserve the command output for existing bmux clients.
    pub fn call(&mut self, method: &str, args: Value) -> Result<Value> {
        let mut reply = self.client_dispatch(method, args, false)?;
        if method.starts_with("bmux.sessions.") || !method.starts_with("bmux.") {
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
        let store = &self.config.store_dir;
        if !args.is_object() {
            return Err("Expected a JSON object.".into());
        }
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
                let cancel=crate::acp::probe_io::CancelPipe::new_or_unarmed();
                crate::bmux::models_dev::Catalog::refresh(store,false,&cancel).map_err(|_|e)?;
                Endpoint::get(store,id)
            })
        };
        let agent = || registry_entry(&args);
        let search = args["search"].as_str().unwrap_or("");
        Ok(match method {
            "bmux.help" => match args["method"].as_str() {
                Some(name) => services::describe(&self.config, name).map_err(|e| e.to_string())?,
                None => services::list(&self.config, &args),
            },
            "bmux.agents.list" => json!(crate::bmux::agents(&evaluation::entries()?, search)),
            "bmux.agents.inspect" => {
                let e = agent()?;
                // Inspection is metadata-only. Live discovery requires the
                // selected installed adapter and runs in the local picker.
                let id = &e.agent.id;
                let installed=match &e.availability{
                    crate::acp::registry::AgentAvailability::Installed{argv,..}=>crate::acp::auth::installed_argv(id,&crate::acp::registry::resolve_home_dir()?,argv),
                    _=>None,
                };
                let providers = installed.map(|argv|crate::acp::provider_setup::fallback(id,&argv)).unwrap_or_default()
                    .into_iter()
                    .map(|b| json!({
                        "id": b.key.provider, "name": b.key.label,
                        "vault_variable": b.key.variable, "variable": b.variable(id),
                        "setting": b.setting(id), "description": b.key.description()
                    }))
                    .collect::<Vec<_>>();
                json!({
                    "agent": crate::bmux::agents(std::slice::from_ref(&e), "")[0],
                    "method": crate::bmux::gateway::harness::method(id),
                    "description": e.agent.description,
                    "provider_fallbacks": providers,
                    "proxy_verified": crate::bmux::gateway::harness::verified_proxy(id)
                })
            }
            "bmux.agents.install" => {
                let e = agent()?;
                let method = match &e.availability {
                    AgentAvailability::Installed { .. } => return Ok(json!({"installed":true})),
                    AgentAvailability::Available(m)
                    | AgentAvailability::InstalledNeedsAdapter { method: m, .. } => m,
                    _ => return Err("Unsupported adapter.".into()),
                };
                let state = install_agent(
                    &e.agent,
                    method,
                    &resolve_home_dir()?,
                    args["confirmed"] == true,
                    false,
                )?;
                json!({"installed":matches!(state,InstallOutcome::Installed{..}),"confirmation_required":matches!(state,InstallOutcome::NeedsConfirm(_))})
            }
            "bmux.agents.prepare" => {
                crate::bmux::package::prepare(&agent()?)?;
                json!({"prepared":true})
            }
            "bmux.providers.list" => {
                let cancel=crate::acp::probe_io::CancelPipe::new_or_unarmed();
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
            "bmux.providers.inspect" => json!(endpoint()?),
            "bmux.providers.configure" => {
                let ep: Endpoint = serde_json::from_value(args["endpoint"].clone())
                    .map_err(|_| "Invalid endpoint.")?;
                ep.configure(store)?;
                json!(ep)
            }
            "bmux.providers.test"
            | "bmux.models.list"
            | "bmux.models.inspect"
            | "bmux.models.refresh" => {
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
                        return Err("Confirm the provider base URL from bmux.providers.inspect.".into());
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
            "bmux.credentials.list" => json!(providers::credentials(store)?),
            "bmux.compatibility.list" => journal::list(store, journal::COMPATIBILITY, &args)?,
            "bmux.connections.list" => Value::Array(
                Connection::list(store)?
                    .iter()
                    .map(Connection::report)
                    .collect(),
            ),
            "bmux.connections.inspect" => Connection::get(store, field("broker")?)?.report(),
            "bmux.usage.list" => journal::list(store, journal::USAGE, &args)?,
            "bmux.usage.summary" => journal::summary(store)?,
            _ => return Err("Unknown operation. Run backmux bmux for the catalog.".into()),
        })
    }
}

fn route_input(args: &Value) -> Result<(AgentEntry, Route)> {
    let route: Route =
        serde_json::from_value(args["route"].clone()).map_err(|_| "Invalid route.")?;
    route.validate()?;
    if !route.offline && args["confirmed"] != true {
        return Err("Review the operation and set confirmed to true.".into());
    }
    Ok((registry_entry(args)?, route))
}

fn registry_entry(args: &Value) -> Result<AgentEntry> {
    let id = args["id"].as_str().ok_or("Provide id.")?;
    let entry = evaluation::entries()?
        .into_iter()
        .find(|e| e.agent.id == id)
        .ok_or_else(|| format!("Unknown agent {id}."))?;
    Ok(entry)
}
