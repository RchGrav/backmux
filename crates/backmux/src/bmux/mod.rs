//! Typed operations shared by local workflow hosts and the Agents Menu.
//! Only the host supplies the registry, vault path and authority to spend.
use crate::agent_registry::DetectedAgent;
#[cfg(feature = "ai")]
use serde::{Deserialize, Serialize};
#[cfg(not(feature = "ai"))]
use serde::Serialize;

pub mod api;
#[cfg(feature = "ai")]
pub mod gateway;
#[cfg(feature = "ai")]
pub(crate) mod journal;
#[cfg(feature = "ai")]
mod models;
#[cfg(feature = "ai")]
pub(crate) mod models_dev;
#[cfg(feature = "ai")]
pub(crate) mod provider_info;
#[cfg(feature = "ai")]
pub(crate) mod issues;
#[cfg(feature = "ai")]
pub(crate) mod todo;
#[cfg(feature = "ai")]
mod todo_share;
pub mod operations;
#[cfg(feature = "ai")]
pub mod profiles;
#[cfg(feature = "ai")]
pub mod providers;
#[cfg(feature = "ai")]
pub(crate) mod saved;
#[cfg(feature = "ai")]
pub use models::{Model, Provider};

#[derive(Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Availability {
    Installed,
    Available,
}

#[derive(Debug, Serialize)]
pub struct Agent<'a> {
    pub id: &'a str,
    pub registry_id: &'a str,
    pub name: &'a str,
    pub registry_version: &'a str,
    pub bin: &'a str,
    pub availability: Availability,
}

/// Return only public metadata. Launch arguments and environment stay with the host.
pub fn agents<'a>(entries: &'a [DetectedAgent], query: &str) -> Vec<Agent<'a>> {
    let query = query.trim().to_lowercase();
    entries
        .iter()
        .filter(|e| matches_agent(e, &query))
        .map(|e| Agent {
            id: &e.agent.id,
            registry_id: &e.agent.registry_id,
            name: &e.agent.name,
            registry_version: &e.agent.version,
            bin: &e.agent.bin,
            availability: if e.is_installed() {
                Availability::Installed
            } else {
                Availability::Available
            },
        })
        .collect()
}

pub(crate) fn matches_agent(e: &DetectedAgent, lower_query: &str) -> bool {
    lower_query.is_empty()
        || [e.agent.name.as_str(), e.agent.id.as_str(), e.agent.bin.as_str()]
            .iter()
            .any(|v| v.to_lowercase().contains(lower_query))
}

#[cfg(feature = "ai")]
#[derive(Debug, Deserialize)]
#[serde(tag = "method", deny_unknown_fields)]
pub enum Query {
    #[serde(rename = "agents.list")]
    Agents {
        #[serde(default)]
        search: String,
    },
    #[serde(rename = "models.list")]
    Models {
        provider: Provider,
        #[serde(default)]
        search: String,
        #[serde(default)]
        tools: bool,
    },
}

#[cfg(feature = "ai")]
pub struct Snapshot<'a> {
    pub agents: &'a [DetectedAgent],
    pub models: &'a [Model],
}
#[cfg(feature = "ai")]
impl Snapshot<'_> {
    pub fn query(&self, request: Query) -> serde_json::Result<serde_json::Value> {
        match request {
            Query::Agents { search } => serde_json::to_value(agents(self.agents, &search)),
            Query::Models {
                provider,
                search,
                tools,
            } => serde_json::to_value(provider.filter(self.models, &search, tools)),
        }
    }
}
