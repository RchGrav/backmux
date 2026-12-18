//! Find proxy providers without sending user credentials to the catalog.
use super::*;
use crate::{acp::provider_keys, bmux::models_dev::Catalog};

impl Browser {
    pub(super) fn browse_proxies(
        &mut self,
        entry: &AgentEntry,
        force: bool,
        wake: Option<WakeSender>,
    ) {
        if !harness::verified_proxy(&entry.agent.id) {
            self.note = "This agent has no verified proxy configuration.".into();
            return;
        }
        self.load_info(force, wake.clone());
        self.page = Page::Providers;
        self.proxy_only = true;
        self.client = entry.agent.id.clone();
        self.provider_filter.clear();
        self.index = 0;
        self.refresh_keys();
        self.note = "Loading proxy providers from Models.dev…   Esc Cancel".into();
        let cancel = CancelPipe::new_or_unarmed();
        self.cancel = Some(cancel.clone());
        let store = self.store.clone();
        self.spawn(wake, move || {
            let result = Catalog::refresh(&store, force, &cancel);
            Reply::Providers(
                Endpoint::list(&store),
                Catalog::read(&store).summary(),
                result.err(),
            )
        });
    }

    pub(super) fn update_providers(&mut self, list: Vec<Endpoint>) {
        let id = self.providers.get(self.provider).map(|p| &p.id);
        self.provider = list.iter().position(|p| Some(&p.id) == id).unwrap_or(0);
        self.providers = list;
        self.models.clear();
    }

    pub(super) fn has_proxy_key(&self, ep: &Endpoint) -> bool {
        ep.credential.as_ref().is_some_and(|name| {
            self.keys
                .iter()
                .any(|(k, _)| k == name && ep.accepts(k) && !self.invalid_keys.contains(k))
        })
    }

    pub(super) fn proxy_indices(&self) -> Vec<usize> {
        if (!self.client.is_empty() && !harness::verified_proxy(&self.client))
            || self.pending.is_some()
            || (self.account.is_some() && !harness::verified_proxy(&self.client))
        {
            return vec![];
        }
        let q = self.provider_filter.to_ascii_lowercase();
        let mut indices: Vec<_> = self
            .providers
            .iter()
            .enumerate()
            .filter(|(_, p)| {
                q.is_empty()
                    || p.id.contains(&q)
                    || p.name.to_ascii_lowercase().contains(&q)
                    || p.catalog_variable
                        .as_ref()
                        .is_some_and(|v| v.to_ascii_lowercase().contains(&q))
            })
            .map(|(i, _)| i)
            .collect();
        if self.proxy_only {
            indices.sort_by_key(|&i| {
                (
                    !self.has_proxy_key(&self.providers[i]),
                    self.providers[i].name.to_lowercase(),
                )
            });
        }
        indices
    }
}

pub(super) fn about(ep: &Endpoint) -> String {
    let known = ep
        .catalog_variable
        .as_deref()
        .and_then(provider_keys::by_name)
        .or_else(|| provider_keys::by_name(&ep.id));
    if let Some(key) = known {
        return format!(
            "Backmux sends model requests to {} through its chat API.",
            key.label
        );
    }
    format!(
        "Backmux sends model requests to {} through its chat API.",
        crate::ui::format_ui::sanitize_agent_text(&ep.name)
    )
}
