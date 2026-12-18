//! Public descriptions and browser links. Never used for adapter selection,
//! model routing, authentication or vault lookup.
use super::{
    models_dev::{public_url, safe_text, variable, Catalog},
    providers, saved,
};
use crate::acp::probe_io::CancelPipe;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{collections::BTreeMap, path::Path};

const DIRECTORY: &str =
    "https://raw.githubusercontent.com/foisalislambd/all-ai-provider-list/main/data/providers.json";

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

fn origin(url: &str, id: &str) -> Option<String> {
    if !public_url(url) {
        return None;
    }
    let u = reqwest::Url::parse(url).ok()?;
    let domain = u.domain()?;
    // Only strip a service label when the remaining two-label domain
    // matches the provider ID. Never cut domains to their last two labels.
    let parts = domain.split('.').collect::<Vec<_>>();
    match parts.as_slice() {
        [service, name, tld]
            if matches!(
                *service,
                "api" | "platform" | "docs" | "developer" | "console" | "www"
            ) && *name == id =>
        {
            Some(format!("https://{name}.{tld}"))
        }
        [name, _] if *name == id => Some(format!("https://{domain}")),
        _ => None,
    }
}

impl Directory {
    pub(crate) fn read(store: &Path) -> Self {
        saved::read(&store.join("inference/provider-info.json")).unwrap_or_default()
    }
    fn parse(bytes: &[u8]) -> Option<Self> {
        let data: Vec<Value> = serde_json::from_slice(bytes).ok()?;
        let mut entries = BTreeMap::new();
        for row in data {
            let (Some(id), Some(var)) = (row["slug"].as_str(), row["env_variable"].as_str()) else {
                continue;
            };
            if !providers::valid(id) || !variable(var) {
                continue;
            }
            let website = url(&row["website"]);
            let description = row["notes"]
                .as_str()
                .filter(|s| safe_text(s))
                .map(|s| format!("All AI Provider List · {s}"));
            entries.insert(
                format!("{id}/{var}"),
                Info {
                    description,
                    website,
                    ..Default::default()
                },
            );
        }
        (!entries.is_empty()).then_some(Self {
            entries,
            fetched: providers::now(),
        })
    }
    pub(crate) fn refresh(store: &Path, force: bool, cancel: &CancelPipe) {
        if !force
            && providers::now()
                .checked_sub(Self::read(store).fetched)
                .is_some_and(|s| s < 86400)
        {
            return;
        }
        if let Some(dir) = Catalog::fetch(cancel, DIRECTORY)
            .ok()
            .and_then(|bytes| Self::parse(&bytes))
        {
            let _ = providers::write(&store.join("inference/provider-info.json"), &dir);
        }
    }
    pub(super) fn add(&mut self, id: &str, var: &str, p: &Value) {
        let item = self.entries.entry(format!("{id}/{var}")).or_default();
        item.docs = url(&p["doc"]);
        item.home = url(&p["homepage"]);
        item.description = p["description"]
            .as_str()
            .filter(|s| safe_text(s))
            .map(str::to_owned);
    }
    pub(crate) fn merge(&mut self, other: Self) {
        for (k, value) in other.entries {
            let item = self.entries.entry(k).or_default();
            item.docs = value.docs;
            item.home = value.home;
            if value.description.is_some() {
                item.description = value.description
            }
        }
    }
    pub(crate) fn info(&self, id: &str, var: &str, doc: Option<&str>, base: Option<&str>) -> Info {
        let mut info = self
            .entries
            .get(&format!("{id}/{var}"))
            .cloned()
            .unwrap_or_default();
        info.docs = info
            .docs
            .filter(|s| public_url(s))
            .or_else(|| doc.filter(|s| public_url(s)).map(str::to_owned));
        info.website = info.website.filter(|s| public_url(s));
        info.description = info.description.filter(|s| safe_text(s));
        info.home = info.home.filter(|s| public_url(s)).or_else(|| {
            [info.website.as_deref(), info.docs.as_deref(), base]
                .into_iter()
                .flatten()
                .find_map(|s| origin(s, id))
        });
        if info.home.as_deref() == info.website.as_deref().map(|s| s.trim_end_matches('/')) {
            info.website = None
        }
        // API endpoints are not browser destinations. Reject the service
        // host too, even if an upstream directory labels it a website.
        if let Some(base) = base.and_then(|v| reqwest::Url::parse(v).ok()) {
            for field in [&mut info.home, &mut info.website, &mut info.docs] {
                if field.as_deref().is_some_and(|url| {
                    reqwest::Url::parse(url).is_ok_and(|u| {
                        u.domain() == base.domain()
                            && (u.path() == base.path()
                                || u.domain().is_some_and(|d| d.starts_with("api.")))
                    })
                }) {
                    *field = None
                }
            }
        }
        info
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn directory_matches_both_identity_fields_and_only_offers_safe_links() {
        let dir=Directory::parse(br#"[{"slug":"example","env_variable":"EXAMPLE_API_KEY","website":"https://platform.example.com","notes":"Text generation","api_base_url":"https://wrong.invalid"}]"#).unwrap();
        let i = dir.info(
            "example",
            "EXAMPLE_API_KEY",
            Some("https://docs.example.com/api"),
            None,
        );
        assert_eq!(i.home.as_deref(), Some("https://example.com"));
        assert_eq!(i.website.as_deref(), Some("https://platform.example.com"));
        assert!(i.description.unwrap().contains("Text generation"));
        let other = dir.info(
            "example",
            "OTHER_API_KEY",
            Some("file:///tmp/ignored"),
            None,
        );
        assert!(other.website.is_none() && other.home.is_none() && other.docs.is_none());
        assert!(origin("https://host.example.co.uk", "example").is_none());
        assert!(origin("https://api.somehost.com", "example").is_none());
        let no_site = dir.info(
            "example",
            "OTHER_API_KEY",
            None,
            Some("https://api.shared.example/v1"),
        );
        assert!(no_site.home.is_none() && no_site.website.is_none() && no_site.docs.is_none());
    }
}
