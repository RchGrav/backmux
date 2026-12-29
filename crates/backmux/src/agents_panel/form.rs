//! New / Edit Agent profile form and inline Harness / Model pickers for the
//! floating Agents toolbar panel.

use std::path::Path;

use crate::agent_registry::{self, harness_label};
use crate::bmux::gateway::{harness, Route};
use crate::bmux::profiles::{self, AgentProfile, ConnectionMode};
use crate::bmux::providers::{self, Endpoint};
use crate::bmux::{Model, Provider};
use crate::util::sys::resolve_home_dir;

#[derive(Debug, Clone)]
pub(super) struct HarnessChoice {
    pub id: String,
    pub display_name: String,
    pub status: String,
    pub proxy_verified: bool,
    pub summary: &'static str,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum FormFocus {
    Fields,
    EditingName,
    EnteringKey { cred_name: String, draft: String },
    PickHarness { query: String, selected: usize },
    PickModel { query: String, selected: usize, custom: bool },
}

#[derive(Debug, Clone)]
pub(super) struct AgentForm {
    pub editing_original: Option<String>,
    pub source: Option<String>,
    pub was_global: bool,
    pub global: bool,
    pub policy: Option<String>,
    pub offline: bool,
    pub budget: Option<f64>,
    pub name: String,
    pub name_touched: bool,
    pub harness_idx: usize,
    pub harnesses: Vec<HarnessChoice>,
    pub providers: Vec<Endpoint>,
    /// `None` = Direct (harness's own login); `Some(i)` = Proxy via `providers[i]`.
    pub provider_idx: Option<usize>,
    /// Preserves a deleted/missing provider ID during Edit so Save cannot silently convert to Direct.
    pub missing_provider: Option<String>,
    pub model: String,
    pub credential: Option<String>,
    pub cwd: Option<String>,
    pub models: Vec<Model>,
    pub keys: Vec<(String, String)>,
    pub locally_saved_keys: Vec<(String, String)>,
    pub keep: bool,
    pub field: usize,
    pub focus: FormFocus,
    pub note: Option<String>,
    pub catalog_loading: bool,
    pub catalog_error: Option<String>,
}

const FALLBACK_HARNESSES: &[&str] = &[
    "claude-acp", "codex-acp", "opencode", "gemini", "goose", "kilo",
    "qwen-code", "pi-acp", "fast-agent", "cline", "amp-acp",
];

pub(super) fn quick_harnesses() -> Vec<HarnessChoice> {
    let mut out: Vec<HarnessChoice> = agent_registry::all_harnesses()
        .iter()
        .filter(|h| !h.is_legacy())
        .map(|h| HarnessChoice {
            id: h.id.to_string(),
            display_name: h.display_name.to_string(),
            status: "checking…".into(),
            proxy_verified: harness::verified_proxy(h.id),
            summary: harness::proxy_summary(h.id),
        })
        .collect();
    if out.is_empty() {
        for &id in FALLBACK_HARNESSES {
            out.push(HarnessChoice {
                id: id.into(),
                display_name: harness_label(id).into(),
                status: "registry".into(),
                proxy_verified: harness::verified_proxy(id),
                summary: harness::proxy_summary(id),
            });
        }
    }
    out.sort_by(|a, b| {
        (!a.proxy_verified)
            .cmp(&!b.proxy_verified)
            .then_with(|| a.display_name.to_lowercase().cmp(&b.display_name.to_lowercase()))
    });
    out
}

pub(super) fn quick_providers(store: &Path) -> Vec<Endpoint> {
    let mut out = vec![
        Endpoint::builtin(Provider::Venice),
        Endpoint::builtin(Provider::OpenRouter),
    ];
    let dir = store.join("inference/providers");
    if let Ok(entries) = std::fs::read_dir(dir) {
        let mut custom = Vec::new();
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().and_then(|s| s.to_str()) != Some("json") {
                continue;
            }
            if let Ok(bytes) = std::fs::read(&path) {
                if let Ok(ep) = serde_json::from_slice::<Endpoint>(&bytes) {
                    if ep.check().is_ok() && !out.iter().any(|old| old.id == ep.id) {
                        custom.push(ep);
                    }
                }
            }
        }
        custom.sort_by(|a, b| a.id.cmp(&b.id));
        out.extend(custom);
    }
    out
}

pub(super) fn load_harnesses(store: &Path) -> Vec<HarnessChoice> {
    let mut out = Vec::new();
    let home = resolve_home_dir().ok();
    if let Some(ref h) = home {
        let reg = agent_registry::load_manifest_cached_only(h);
        for e in agent_registry::detect_installed_agents(&reg) {
            let status = if e.is_installed() { "installed" } else { "available" };
            out.push(HarnessChoice {
                proxy_verified: harness::verified_proxy(&e.agent.id),
                summary: harness::proxy_summary(&e.agent.id),
                display_name: e.agent.name,
                id: e.agent.id,
                status: status.to_string(),
            });
        }
    }
    if out.is_empty() {
        for &id in FALLBACK_HARNESSES {
            out.push(HarnessChoice {
                id: id.into(),
                display_name: harness_label(id).into(),
                status: "registry".into(),
                proxy_verified: harness::verified_proxy(id),
                summary: harness::proxy_summary(id),
            });
        }
    }
    // Sort: proxy-verified + installed first, then installed, then proxy-verified, then alpha.
    out.sort_by(|a, b| {
        let rank = |h: &HarnessChoice| {
            let inst = h.status == "installed" || h.status == "needs adapter";
            match (inst, h.proxy_verified) {
                (true, true) => 0u8,
                (true, false) => 1,
                (false, true) => 2,
                (false, false) => 3,
            }
        };
        rank(a)
            .cmp(&rank(b))
            .then_with(|| a.display_name.to_lowercase().cmp(&b.display_name.to_lowercase()))
    });
    let _ = store;
    out
}

impl AgentForm {
    pub(super) fn new_profile(store: &Path, existing: &[AgentProfile]) -> Self {
        let harnesses = quick_harnesses();
        let providers = quick_providers(store);
        let default_harness = harnesses
            .first()
            .map(|h| h.id.as_str())
            .unwrap_or("claude-acp");
        let name = profiles::generate_name(default_harness, existing);
        Self {
            editing_original: None,
            source: None,
            was_global: false,
            global: false,
            policy: None,
            offline: false,
            budget: None,
            name,
            name_touched: false,
            harness_idx: 0,
            harnesses,
            providers,
            provider_idx: None,
            missing_provider: None,
            model: String::new(),
            credential: None,
            cwd: None,
            models: Vec::new(),
            keys: Vec::new(),
            locally_saved_keys: Vec::new(),
            keep: false,
            field: 0,
            focus: FormFocus::Fields,
            note: None,
            catalog_loading: false,
            catalog_error: None,
        }
    }

    pub(super) fn edit_profile(store: &Path, profile: &AgentProfile) -> Self {
        let mut harnesses = quick_harnesses();
        let harness_idx = match harnesses.iter().position(|h| h.id == profile.harness) {
            Some(i) => i,
            None => {
                harnesses.insert(
                    0,
                    HarnessChoice {
                        id: profile.harness.clone(),
                        display_name: harness_label(&profile.harness).into(),
                        status: "custom".into(),
                        proxy_verified: harness::verified_proxy(&profile.harness),
                        summary: harness::proxy_summary(&profile.harness),
                    },
                );
                0
            }
        };
        let providers = quick_providers(store);
        let mut note = None;
        let mut missing_provider = None;
        let (provider_idx, model, credential, models) = match &profile.connection {
            ConnectionMode::Direct => (None, String::new(), None, Vec::new()),
            ConnectionMode::Proxy(Route { provider, model, credential, .. }) => {
                let idx = providers.iter().position(|p| &p.id == provider);
                if idx.is_none() {
                    missing_provider = Some(provider.clone());
                    note = Some(format!(
                        "Saved provider '{provider}' is no longer configured. Switch Connection explicitly before saving."
                    ));
                }
                let cached = idx
                    .and_then(|i| providers[i].cached(store))
                    .unwrap_or_default();
                (idx, model.clone(), credential.clone(), cached)
            }
        };
        Self {
            editing_original: Some(profile.name.clone()),
            source: None,
            was_global: false,
            global: false,
            policy: profile.policy.clone(),
            offline: matches!(&profile.connection, ConnectionMode::Proxy(route) if route.offline),
            budget: profile.connection.to_route().and_then(|r| r.budget),
            name: profile.name.clone(),
            name_touched: true,
            harness_idx,
            harnesses,
            providers,
            provider_idx,
            missing_provider,
            model,
            credential,
            cwd: profile.cwd.clone(),
            models,
            keys: Vec::new(),
            locally_saved_keys: Vec::new(),
            keep: profile.keep,
            field: 0,
            focus: FormFocus::Fields,
            note,
            catalog_loading: false,
            catalog_error: None,
        }
    }

    pub(super) fn apply_loaded_meta(
        &mut self,
        store: &Path,
        mut harnesses: Vec<HarnessChoice>,
        providers: Vec<Endpoint>,
        mut keys: Vec<(String, String)>,
    ) {
        let cur_harness = self.current_harness().cloned();
        let cur_provider_id = self.current_provider().map(|p| p.id.clone());
        let had_proxy = self.provider_idx.is_some();

        // Capture highlighted harness identity if PickHarness is currently open
        // so re-sorting by installed status keeps selection locked to the same item.
        let open_pick_id = match &self.focus {
            FormFocus::PickHarness { query, selected } => {
                let filtered = self.filtered_harnesses(query);
                filtered
                    .get((*selected).min(filtered.len().saturating_sub(1)))
                    .map(|(_, h)| h.id.clone())
            }
            _ => None,
        };

        if let Some(cur) = cur_harness {
            if let Some(pos) = harnesses.iter().position(|h| h.id == cur.id) {
                self.harness_idx = pos;
            } else {
                harnesses.insert(0, cur);
                self.harness_idx = 0;
            }
        } else {
            self.harness_idx = 0;
        }
        self.harnesses = harnesses;

        if let (FormFocus::PickHarness { query, selected }, Some(target_id)) =
            (&self.focus, open_pick_id)
        {
            let q = query.clone();
            let _ = selected;
            let new_idx = self
                .filtered_harnesses(&q)
                .iter()
                .position(|(_, h)| h.id == target_id)
                .unwrap_or(0);
            if let FormFocus::PickHarness { selected, .. } = &mut self.focus {
                *selected = new_idx;
            }
        }

        self.providers = providers;
        if let Some(pid) = cur_provider_id {
            if let Some(idx) = self.providers.iter().position(|p| p.id == pid) {
                self.provider_idx = Some(idx);
            } else {
                self.provider_idx = None;
                self.missing_provider = Some(pid.clone());
                if self.note.is_none() {
                    self.note = Some(format!(
                        "Saved provider '{pid}' is no longer configured. Switch Connection explicitly before saving."
                    ));
                }
            }
        } else if let Some(missing) = self.missing_provider.clone() {
            if let Some(idx) = self.providers.iter().position(|p| p.id == missing) {
                self.provider_idx = Some(idx);
                self.missing_provider = None;
                let auto_msg = format!(
                    "Saved provider '{missing}' is no longer configured. Switch Connection explicitly before saving."
                );
                if self.note.as_deref() == Some(auto_msg.as_str()) {
                    self.note = None;
                }
                if self.models.is_empty() {
                    self.models = self.providers[idx].cached(store).unwrap_or_default();
                }
            }
        }

        // Remap and clamp `field` when Proxy<->Direct toggles `Model` at index 3.
        let has_proxy = self.provider_idx.is_some();
        if !had_proxy && has_proxy && self.field >= 3 {
            self.field += 1;
        } else if had_proxy && !has_proxy {
            if self.field >= 4 {
                self.field -= 1;
            } else if self.field == 3 {
                self.field = 2;
            }
        }
        self.field = self.field.min(self.field_count().saturating_sub(1));

        // Preserve any Vault keys saved interactively while LoadFormMeta was in flight.
        for saved in &self.locally_saved_keys {
            if !keys.iter().any(|(k, _)| k == &saved.0) {
                keys.push(saved.clone());
            }
        }
        self.keys = keys;
    }

    pub(super) fn current_harness(&self) -> Option<&HarnessChoice> {
        self.harnesses.get(self.harness_idx)
    }

    pub(super) fn current_provider(&self) -> Option<&Endpoint> {
        self.provider_idx.and_then(|i| self.providers.get(i))
    }

    pub(super) fn field_count(&self) -> usize {
        if self.provider_idx.is_some() { 6 } else { 5 }
    }

    pub(super) fn provider_credential_name(&self) -> Option<String> {
        self.credential
            .clone()
            .or_else(|| self.current_provider().and_then(|ep| ep.credential.clone()))
    }

    pub(super) fn save_vault_key(&mut self, store: &Path, cred_name: &str, raw: &str) -> Result<(), String> {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return Err("API key cannot be empty. Paste your key and press Enter, or Esc to cancel.".into());
        }
        let mut vault = crate::vault::Vault::open(store.join("vault"))
            .map_err(|e| format!("Cannot open vault: {e}"))?;
        vault
            .set(cred_name, trimmed)
            .map_err(|e| format!("Cannot save key '{cred_name}': {e}"))?;
        let fresh = providers::credentials(store).unwrap_or_default();
        if let Some(entry) = fresh.iter().find(|(k, _)| k == cred_name).cloned() {
            if !self.locally_saved_keys.iter().any(|(k, _)| k == cred_name) {
                self.locally_saved_keys.push(entry);
            }
        } else if !self.locally_saved_keys.iter().any(|(k, _)| k == cred_name) {
            self.locally_saved_keys
                .push((cred_name.to_string(), "saved".into()));
        }
        self.keys = fresh;
        self.note = Some(format!("Saved encrypted vault key '{cred_name}'."));
        Ok(())
    }

    pub(super) fn key_status(&self) -> String {
        let Some(ep) = self.current_provider() else {
            return "Uses the agent's own sign-in or API key".into();
        };
        let Some(cred) = self.provider_credential_name() else {
            let _ = ep;
            return "No key required".into();
        };
        if self.keys.iter().any(|(k, _)| k == &cred) {
            format!("Vault '{cred}' saved · k update")
        } else {
            format!("MISSING '{cred}' · press k to set key")
        }
    }

    pub(super) fn mechanism_preview(&self) -> String {
        let h = self.current_harness();
        let h_name = h.map_or("harness", |c| c.display_name.as_str());
        let h_id = h.map_or("", |c| c.id.as_str());
        match self.current_provider() {
            None => format!("Uses {h_name}'s own sign-in or API key (no Backmux proxy)."),
            Some(ep) => {
                let m = if self.model.is_empty() { "<pick model>" } else { &self.model };
                format!(
                    "Proxy -> {} ({m}) · {}",
                    ep.name,
                    harness::proxy_summary(h_id)
                )
            }
        }
    }

    pub(super) fn cycle_connection(&mut self, store: &Path, forward: bool, existing: &[AgentProfile]) {
        self.note = None;
        self.missing_provider = None;
        let can_proxy = self.current_harness().is_some_and(|h| h.proxy_verified);
        if !can_proxy {
            self.provider_idx = None;
            let h_id = self.current_harness().map_or("", |h| h.id.as_str());
            self.note = Some(format!(
                "Proxy unavailable: {}. Use agent settings or pick a proxy-verified harness.",
                harness::proxy_summary(h_id)
            ));
            return;
        }
        let total = self.providers.len() + 1;
        let cur = self.provider_idx.map_or(0, |i| i + 1);
        let next = if forward {
            (cur + 1) % total
        } else {
            cur.checked_sub(1).unwrap_or(total - 1)
        };
        self.provider_idx = next.checked_sub(1);
        self.model.clear();
        self.credential = None;
        self.load_provider_models(store);
        self.refresh_auto_name(existing);
    }

    pub(super) fn select_harness(&mut self, idx: usize, store: &Path, existing: &[AgentProfile]) {
        if idx >= self.harnesses.len() {
            return;
        }
        self.harness_idx = idx;
        if !self.harnesses[idx].proxy_verified && self.provider_idx.is_some() {
            self.provider_idx = None;
            self.model.clear();
            self.models.clear();
            self.note = Some(format!(
                "Switched to Direct: {}",
                self.harnesses[idx].summary
            ));
        } else {
            self.note = None;
        }
        self.refresh_auto_name(existing);
        let _ = store;
    }

    pub(super) fn load_provider_models(&mut self, store: &Path) {
        self.catalog_loading = false;
        self.catalog_error = None;
        let Some(ep) = self.current_provider() else {
            self.models.clear();
            self.model.clear();
            return;
        };
        self.models = ep.cached(store).unwrap_or_default();
        if self.model.is_empty() || !self.models.is_empty() && !self.models.iter().any(|m| m.id == self.model) {
            self.model = self.models.first().map(|m| m.id.clone()).unwrap_or_default();
        }
    }

    fn refresh_auto_name(&mut self, existing: &[AgentProfile]) {
        if self.name_touched || self.editing_original.is_some() {
            return;
        }
        let h_id = self.current_harness().map_or("agent", |h| h.id.as_str());
        let seed = match self.current_provider() {
            Some(ep) => format!("{}-{}", h_id.trim_end_matches("-acp"), ep.id),
            None => h_id.to_string(),
        };
        self.name = profiles::generate_name(&seed, existing);
    }

    pub(super) fn filtered_harnesses<'a>(&'a self, query: &str) -> Vec<(usize, &'a HarnessChoice)> {
        let q = query.trim().to_ascii_lowercase();
        self.harnesses
            .iter()
            .enumerate()
            .filter(|(_, h)| {
                q.is_empty()
                    || h.display_name.to_ascii_lowercase().contains(&q)
                    || h.id.to_ascii_lowercase().contains(&q)
            })
            .collect()
    }

    pub(super) fn filtered_models<'a>(&'a self, query: &str) -> Vec<&'a Model> {
        Model::matching(&self.models, query, false, false)
    }

    pub(super) fn to_profile(&self) -> Result<AgentProfile, String> {
        let Some(h) = self.current_harness() else {
            return Err("Select a harness first.".into());
        };
        if let Some(missing) = &self.missing_provider {
            return Err(format!(
                "Saved provider '{missing}' is missing. Press Left/Right on Connection to pick a configured provider or Direct before saving."
            ));
        }
        let connection = match self.current_provider() {
            None => ConnectionMode::Direct,
            Some(ep) => {
                if self.model.trim().is_empty() {
                    return Err(format!("Pick a model for {} first.", ep.name));
                }
                ConnectionMode::Proxy(Route {
                    provider: ep.id.clone(),
                    model: self.model.trim().to_string(),
                    credential: self.credential.clone(),
                    offline: self.offline,
                    budget: self.budget,
                })
            }
        };
        let profile = AgentProfile {
            name: self.name.trim().to_string(),
            harness: h.id.clone(),
            connection,
            cwd: self.cwd.clone(),
            policy: self.policy.clone(),
            keep: self.keep,
        };
        profile.validate()?;
        Ok(profile)
    }
}
