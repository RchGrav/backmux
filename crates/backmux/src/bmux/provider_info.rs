//! Public descriptions and browser links. Never used for adapter selection,
//! model routing, authentication or vault lookup.
use super::models_dev::{public_url, safe_text};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;

#[derive(Default, Debug, Serialize, Deserialize, Clone)]
pub(crate) struct Info {
    pub description: Option<String>,
    pub website: Option<String>,
    pub docs: Option<String>,
    pub home: Option<String>,
}
#[derive(Default, Debug, Serialize, Deserialize)]
pub(crate) struct Directory {
    fetched: u64,
    entries: BTreeMap<String, Info>,
}

fn url(v: &Value) -> Option<String> {
    v.as_str().filter(|s| public_url(s)).map(str::to_owned)
}

impl Directory {
    pub(super) fn add(&mut self, id: &str, var: &str, p: &Value) {
        let item = self.entries.entry(format!("{id}/{var}")).or_default();
        item.docs = url(&p["doc"]);
        item.home = url(&p["homepage"]);
        item.description = p["description"]
            .as_str()
            .filter(|s| safe_text(s))
            .map(str::to_owned);
    }
}
