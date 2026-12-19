//! Typed operations shared by the interface and local workflow hosts.
//! Only the host supplies the registry, vault path and authority to spend.
use crate::acp::registry::{AgentAvailability, AgentEntry};
use serde::{Deserialize, Serialize};

pub mod api;
pub mod evaluation;
pub mod gateway;
pub(crate) mod journal;
mod models;
pub(crate) mod models_dev;
pub(crate) mod provider_info;
pub(crate) mod issues;
pub(crate) mod todo;
pub mod operations;
pub mod package;
pub mod profiles;
pub mod providers;
pub(crate) mod saved;
mod test_sandbox;
pub use models::{Model, Provider};

#[derive(Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Availability {
    Installed,
    NeedsAdapter,
    Available,
    Unsupported,
}

#[derive(Debug, Serialize)]
pub struct Agent<'a> {
    pub id: &'a str,
    pub name: &'a str,
    pub registry_version: &'a str,
    pub availability: Availability,
}

/// Return only public metadata. Launch arguments and environment stay with the broker.
pub fn agents<'a>(entries: &'a [AgentEntry], query: &str) -> Vec<Agent<'a>> {
    let query = query.trim().to_lowercase();
    entries
        .iter()
        .filter(|e| matches_agent(e, &query))
        .map(|e| Agent {
            id: &e.agent.id,
            name: e.display_name(),
            registry_version: &e.agent.version,
            availability: match e.availability {
                AgentAvailability::Installed { .. } => Availability::Installed,
                AgentAvailability::InstalledNeedsAdapter { .. } => Availability::NeedsAdapter,
                AgentAvailability::Available(_) => Availability::Available,
                AgentAvailability::Unsupported(_) => Availability::Unsupported,
            },
        })
        .collect()
}

pub(crate) fn matches_agent(e: &AgentEntry, lower_query: &str) -> bool {
    lower_query.is_empty()
        || [e.display_name(), &e.agent.id, &e.agent.name]
            .iter()
            .any(|v| v.to_lowercase().contains(lower_query))
}

/// A workflow receives a snapshot. Reading it never starts a program or contacts a provider.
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

pub struct Snapshot<'a> {
    pub agents: &'a [AgentEntry],
    pub models: &'a [Model],
}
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
