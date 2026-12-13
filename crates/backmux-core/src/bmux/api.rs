//! Host-scoped operations. Keep the host alive for related broker requests.
use super::{
    evaluation,
    gateway::Route,
    providers::{self, Endpoint, Result},
};
use crate::{
    acp::{
        install::{install_agent, InstallOutcome},
        probe_io::CancelPipe,
        registry::*,
    },
    mcp::{McpServer, McpServerConfig},
    ui::agent_cmd,
};
use serde_json::{json, Value};
use std::path::PathBuf;

pub const CATALOG:&[(&str,&str)]=&[
 ("bmux.agents.list","Filter the local registry with search."),
 ("bmux.agents.inspect","Inspect an agent by id."),
 ("bmux.agents.install","Install id. Set confirmed only after reviewing the registry package."),
 ("bmux.agents.prepare","Cache dependencies for an approved package by id."),
 ("bmux.providers.list","List provider definitions."),
 ("bmux.providers.inspect","Look up a provider by provider ID."),
 ("bmux.providers.configure","Save endpoint with a vault reference."),
 ("bmux.providers.test","Check a built-in provider and model with a paid request. Requires confirmed."),
 ("bmux.models.list","List models by provider, search and tools."),
 ("bmux.models.refresh","Request a fresh catalog for provider."),
 ("bmux.models.inspect","Look up model by provider and model ID."),
 ("bmux.credentials.list","Confirm vault names and masked keys with the user. Only the final five characters can be visible."),
 ("bmux.connections.list","List saved route records, including stopped brokers."),
 ("bmux.connections.inspect","Read a route record by broker ID."),
 ("bmux.connections.create","Start a sandboxed broker with id, route and optional directory. Live routes require confirmed."),
 ("bmux.compatibility.list","Read compatibility results, newest first."),
 ("bmux.compatibility.test","Test id with route. Live tests require confirmed and route.budget in USD."),
 ("bmux.sessions.list","List running brokers."),
 ("bmux.sessions.inspect","Inspect broker capabilities."),
 ("bmux.sessions.attach","Join broker."),
 ("bmux.sessions.load","Load session on broker."),
 ("bmux.sessions.prompt","Submit text to broker. May spend provider credit."),
 ("bmux.sessions.events","Read events by broker and optional cursor."),
 ("bmux.sessions.cancel","Cancel the current turn on broker."),
 ("bmux.sessions.close","Close the session on broker."),
 ("bmux.usage.list","Read recorded usage."),
 ("bmux.usage.summary","Sum recorded live tokens and known USD amounts."),
];
pub struct Host {
    store: PathBuf,
    server: Option<McpServer>,
}
impl Host {
    pub fn new(store: PathBuf) -> Self {
        Self {
            store,
            server: None,
        }
    }
    pub fn call(&mut self, method: &str, args: Value) -> Result<Value> {
        let store = &self.store;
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
        let endpoint = || Endpoint::get(store, field("provider")?);
        let agent = || {
            let id = field("id")?;
            evaluation::entries()?
                .into_iter()
                .find(|a| a.agent.id == id)
                .ok_or_else(|| format!("Unknown agent {id}."))
        };
        let search = args["search"].as_str().unwrap_or("");
        Ok(match method {
            "bmux.help" => json!(CATALOG),
            "bmux.agents.list" => json!(super::agents(&evaluation::entries()?, search)),
            "bmux.agents.inspect" => {
                let e = agent()?;
                json!({"agent":super::agents(std::slice::from_ref(&e),"")[0],"method":super::gateway::harness::method(&e.agent.id),"description":e.agent.description})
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
                super::package::prepare(&agent()?)?;
                json!({"prepared":true})
            }
            "bmux.providers.list" => json!(Endpoint::list(store)),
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
                let (mut rows, warning) = ep.catalog(store, method.ends_with("refresh"))?;
                if method.ends_with("inspect") || method.ends_with("test") {
                    let id = field("model")?;
                    let m = rows.iter().find(|m| m.id == id).ok_or("Unknown model.")?;
                    if method.ends_with("test") {
                        confirmed()?;
                        if !matches!(ep.id.as_str(), "venice" | "openrouter") {
                            return Err("Use a compatibility test for custom endpoints.".into());
                        }
                        m.check(store)?;
                        json!({"reply":"OK"})
                    } else {
                        json!(m)
                    }
                } else {
                    let q = search.to_lowercase();
                    rows.retain(|m| {
                        (args["tools"] != true || m.tools == Some(true))
                            && (m.id.to_lowercase().contains(&q)
                                || m.name.to_lowercase().contains(&q))
                    });
                    if args["sort"] == "price" {
                        rows.sort_by(|a, b| {
                            a.input_usd_per_million
                                .unwrap_or(f64::MAX)
                                .total_cmp(&b.input_usd_per_million.unwrap_or(f64::MAX))
                        })
                    }
                    json!({"models":rows,"warning":warning})
                }
            }
            "bmux.credentials.list" => json!(providers::credentials(store)?),
            "bmux.compatibility.list" => json!(providers::records(store, "compatibility.jsonl")),
            "bmux.connections.list" | "bmux.connections.inspect" => {
                let records: Vec<Value> = std::fs::read_dir(store.join("inference/connections"))
                    .into_iter()
                    .flatten()
                    .flatten()
                    .filter_map(|f| serde_json::from_slice(&std::fs::read(f.path()).ok()?).ok())
                    .collect();
                if method.ends_with("inspect") {
                    let id = field("broker")?;
                    records
                        .into_iter()
                        .find(|v| v["session"] == id)
                        .ok_or("Unknown connection.")?
                } else {
                    json!(records)
                }
            }
            "bmux.connections.create" | "bmux.compatibility.test" => {
                let route: Route =
                    serde_json::from_value(args["route"].clone()).map_err(|_| "Invalid route.")?;
                route.validate()?;
                if !route.offline {
                    confirmed()?
                }
                let e = agent()?;
                if method.ends_with("test") {
                    evaluation::test(
                        store,
                        &e,
                        route,
                        None,
                        CancelPipe::new().map_err(|e| e.to_string())?,
                    )
                } else {
                    let dir = PathBuf::from(args["directory"].as_str().unwrap_or("."))
                        .canonicalize()
                        .map_err(|e| e.to_string())?;
                    let (broker, _) = agent_cmd::start_broker(
                        &e.agent.id,
                        &route.command(),
                        &dir,
                        Some("default"),
                        Some(true),
                        None,
                        &[],
                    )?;
                    json!({"broker":broker})
                }
            }
            "bmux.usage.list" => json!(providers::records(store, "usage.jsonl")),
            "bmux.usage.summary" => {
                let mut input = 0;
                let mut output = 0;
                let mut known = 0.;
                let mut missing = 0;
                for v in providers::records(store, "usage.jsonl")
                    .iter()
                    .filter(|v| v["offline"] == false)
                {
                    input += v["input"].as_u64().unwrap_or_default();
                    output += v["output"].as_u64().unwrap_or_default();
                    if let Some(c) = v["usd"].as_f64() {
                        known += c
                    } else {
                        missing += 1
                    }
                }
                json!({"input":input,"output":output,"known_usd":known,"unpriced":missing})
            }
            _ if method.starts_with("bmux.sessions.")
                && CATALOG.iter().any(|(m, _)| *m == method) =>
            {
                let action = match method.trim_start_matches("bmux.sessions.") {
                    "inspect" => "status",
                    "load" => "resume",
                    s => s,
                };
                if self.server.is_none() {
                    let cfg = McpServerConfig {
                        control: true,
                        verbs: vec!["acp".into()],
                        store_dir: store.clone(),
                        backmux_bin: std::env::current_exe()
                            .map_err(|e| e.to_string())?
                            .display()
                            .to_string(),
                        ..Default::default()
                    };
                    self.server = Some(McpServer::open(cfg).map_err(|e| e.to_string())?);
                }
                let v=self.server.as_mut().unwrap().local_call(&json!({"action":format!("agent.{action}"),"arguments":args,"background":false})).map_err(|e|e.to_string())?;
                serde_json::from_str(v["content"][0]["text"].as_str().unwrap_or("")).unwrap_or(v)
            }
            _ => return Err("Unknown operation. Run backmux bmux for the catalog.".into()),
        })
    }
}
