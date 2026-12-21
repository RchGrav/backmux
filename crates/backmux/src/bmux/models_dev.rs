//! Public Models.dev metadata. A catalog can describe proxy targets and text
//! models. It has no authority to launch an adapter or release a vault key.
use super::{
    models::valid_model_id,
    providers::{self, Endpoint, Result},
    saved, Model, Provider,
};
use crate::util::cancel::CancelPipe;
use crate::util::pid_wait::wait_child_cancellable;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::{Duration, Instant},
};

const URL: &str = "https://models.dev/api.json";
const TTL: u64 = 86400;
const LIMIT: usize = 24 * 1024 * 1024;

#[derive(Serialize, Deserialize)]
struct Entry {
    name: String,
    base: String,
    variable: String,
    models: Vec<Model>,
}

#[derive(Default, Serialize, Deserialize)]
pub(crate) struct Catalog {
    fetched: u64,
    #[serde(default)]
    listed: usize,
    #[serde(default)]
    pub(crate) info: super::provider_info::Directory,
    entries: BTreeMap<String, Entry>,
}

pub(crate) fn variable(s: &str) -> bool {
    s.len() <= 96
        && s.ends_with("_API_KEY")
        && s.as_bytes().first().is_some_and(u8::is_ascii_uppercase)
        && s.bytes()
            .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'_')
        && !s.starts_with("BACKMUX_")
}

pub(crate) fn safe_text(s: &str) -> bool {
    !s.trim().is_empty()
        && s.len() <= 180
        && !s
            .chars()
            .any(|c| c.is_control() || matches!(c,'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}'))
}

pub(crate) fn public_url(base: &str) -> bool {
    let Ok(u) = reqwest::Url::parse(base) else {
        return false;
    };
    u.scheme() == "https"
        && u.username().is_empty()
        && u.password().is_none()
        && u.port().is_none()
        && u.query().is_none()
        && u.fragment().is_none()
        && u.domain().is_some_and(|d| {
            d.contains('.') && !d.ends_with(".local") && !d.ends_with(".localhost")
        })
        && base.len() <= 180
        && base
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b":/-._".contains(&c))
}

fn text_model(id: &str, mid: &str, m: &Value) -> Option<Model> {
    let has = |key: &str, kind: &str| {
        m["modalities"][key]
            .as_array()
            .is_some_and(|a| a.iter().any(|v| v == kind))
    };
    if !valid_model_id(mid)
        || m["id"] != mid
        || m["status"] == "deprecated"
        || !has("input", "text")
        || !has("output", "text")
    {
        return None;
    }
    let price = |k: &str| m["cost"][k].as_f64().filter(|n| n.is_finite() && *n >= 0.);
    Some(Model {
        provider: Provider::Compatible,
        provider_id: id.into(),
        id: mid.into(),
        name: m["name"]
            .as_str()
            .filter(|s| safe_text(s))
            .unwrap_or(mid)
            .into(),
        context: m["limit"]["context"].as_u64(),
        max_output: m["limit"]["output"].as_u64(),
        tools: m["tool_call"].as_bool(),
        vision: Some(has("input", "image")),
        reasoning: m["reasoning"].as_bool(),
        streaming: None,
        input_usd_per_million: price("input"),
        output_usd_per_million: price("output"),
    })
}

fn entry(id: &str, p: &Value) -> Option<Entry> {
    if !providers::valid(id) || p["id"] != id || matches!(id, "openrouter" | "venice" | "offline") {
        return None;
    }
    let name = p["name"].as_str().filter(|s| safe_text(s))?;
    let env = p["env"].as_array()?;
    let key = match env.as_slice() {
        [v] => v.as_str()?,
        _ if id == "google" && env.iter().any(|v| v == "GEMINI_API_KEY") => "GEMINI_API_KEY",
        _ => return None,
    };
    if !variable(key) || crate::util::provider_keys::catalog_name(id, key).is_none() {
        return None;
    }
    // Native SDK entries can omit the API URL. Only use a documented
    // bearer-authenticated Chat Completions endpoint in that case.
    let base = if p["npm"] == "@ai-sdk/openai-compatible" {
        p["api"].as_str()?.trim_end_matches('/')
    } else {
        let k = crate::util::provider_keys::KEYS
            .iter()
            .find(|k| k.provider == id && k.variable == key)?;
        let ("openai", url) = crate::util::provider_keys::endpoint(*k)? else {
            return None;
        };
        url.trim_end_matches('/')
    };
    if !public_url(base) {
        return None;
    }
    let models: Vec<_> = p["models"]
        .as_object()?
        .iter()
        .filter_map(|(mid, m)| text_model(id, mid, m))
        .collect();
    if models.is_empty() {
        return None;
    }
    Some(Entry {
        name: name.into(),
        base: base.into(),
        variable: key.into(),
        models,
    })
}

impl Catalog {
    fn file(store: &Path) -> PathBuf {
        store.join("inference/models-dev.json")
    }
    pub fn read(store: &Path) -> Self {
        saved::read(&Self::file(store)).unwrap_or_default()
    }
    fn parse(bytes: &[u8]) -> Result<Self> {
        if bytes.len() > LIMIT {
            return Err("Catalog exceeds the size limit.".into());
        }
        let v: Value = serde_json::from_slice(bytes).map_err(|_| "Invalid Models.dev response.")?;
        let entries: BTreeMap<_, _> = v
            .as_object()
            .ok_or("Invalid provider catalog.")?
            .iter()
            .filter_map(|(id, p)| Some((id.clone(), entry(id, p)?)))
            .collect();
        if entries.is_empty() {
            return Err("No compatible text providers in the response.".into());
        }
        let mut info = super::provider_info::Directory::default();
        for (id, p) in v.as_object().unwrap() {
            if !providers::valid(id) || p["id"] != *id {
                continue;
            }
            for var in p["env"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .filter(|v| variable(v))
            {
                info.add(id, var, p)
            }
        }
        Ok(Self {
            info,
            fetched: providers::now(),
            listed: v.as_object().unwrap().len(),
            entries,
        })
    }
    pub(crate) fn summary(&self) -> String {
        if self.entries.is_empty() {
            return "Models.dev unavailable · Built-in and custom endpoints only".into();
        }
        let age = providers::now().checked_sub(self.fetched);
        let age = match age {
            Some(t) if t < 3600 => format!("{} min", t / 60),
            Some(t) => format!("{} h", t / 3600),
            None => "unknown age".into(),
        };
        format!(
            "Models.dev · {} listed · {} compatible · {}{}",
            self.listed,
            self.entries.len(),
            age,
            if self.fresh() { "" } else { " · stale" }
        )
    }

    fn fresh(&self) -> bool {
        !self.entries.is_empty()
            && providers::now()
                .checked_sub(self.fetched)
                .is_some_and(|v| v < TTL)
    }
    pub fn refresh(store: &Path, force: bool, cancel: &CancelPipe) -> Result<usize> {
        Self::refresh_with(store, force, cancel, |c| Self::fetch(c, URL))
    }
    fn refresh_with(
        store: &Path,
        force: bool,
        cancel: &CancelPipe,
        fetch: impl FnOnce(&CancelPipe) -> Result<Vec<u8>>,
    ) -> Result<usize> {
        let old = Self::read(store);
        if !force && old.fresh() {
            return Ok(old.entries.len());
        }
        if cancel.is_cancelled() {
            return Err("Cancelled.".into());
        }
        let bytes = fetch(cancel)?;
        let catalog = Self::parse(&bytes)?;
        if cancel.is_cancelled() {
            return Err("Cancelled.".into());
        }
        providers::write(&Self::file(store), &catalog)?;
        Ok(catalog.entries.len())
    }
    pub(super) fn fetch(cancel: &CancelPipe, url: &str) -> Result<Vec<u8>> {
        // Ignore curl configuration, user credentials and redirects. Neither
        // a vault key nor a configured adapter is needed for discovery.
        let child = Command::new("curl")
            .env_clear()
            .args([
                "-q",
                "--proto",
                "=https",
                "--max-time",
                "8",
                "--max-filesize",
                &LIMIT.to_string(),
                "-fsS",
                "--",
                url,
            ])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|_| "Cannot start the Models.dev download.")?;
        let (status, bytes, _) = wait_child_cancellable(
            child,
            cancel,
            Instant::now() + Duration::from_secs(10),
            "Models.dev",
        )?;
        if !status.success() || cancel.is_cancelled() {
            return Err("Models.dev unavailable. Using saved providers.".into());
        }
        Ok(bytes)
    }
    pub fn endpoints(&self) -> impl Iterator<Item = Endpoint> + '_ {
        self.entries.iter().filter_map(|(id, e)| {
            if !providers::valid(id)
                || !safe_text(&e.name)
                || !variable(&e.variable)
                || !public_url(&e.base)
                || matches!(id.as_str(), "venice" | "openrouter" | "offline")
            {
                return None;
            }
            Some(Endpoint {
                id: id.clone(),
                name: e.name.clone(),
                base: e.base.clone(),
                credential: Some(crate::util::provider_keys::catalog_name(id, &e.variable)?),
                catalog_variable: Some(e.variable.clone()),
                responses: false,
                messages: false,
            })
        })
    }
    pub fn rows(mut self, ep: &Endpoint) -> Option<Vec<Model>> {
        let mut item = self.entries.remove(&ep.id)?;
        if ep.base != item.base || ep.catalog_variable.as_ref() != Some(&item.variable) {
            return None;
        }
        item.models
            .retain(|m| m.provider_id == ep.id && valid_model_id(&m.id) && safe_text(&m.name));
        (!item.models.is_empty()).then_some(item.models)
    }
    pub fn current(store: &Path) -> bool {
        Self::read(store).fresh()
    }
}

impl Endpoint {
    fn pin(&self, store: &Path) -> PathBuf {
        store
            .join("inference/approved-providers")
            .join(format!("{}.json", self.id))
    }
    pub(crate) fn approve_destination(&self, store: &Path) -> Result<()> {
        if let Some(var) = &self.catalog_variable {
            self.check()?;
            providers::write(&self.pin(store), &(&self.base, var))?;
        }
        Ok(())
    }
    pub(crate) fn check_destination(&self, store: &Path) -> Result<()> {
        if let Some(var) = &self.catalog_variable {
            if !saved::read::<(String, String)>(&self.pin(store))
                .is_ok_and(|(url, v)| url == self.base && v == *var)
            {
                return Err("Review the provider URL and key in /agent before connecting.".into());
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    fn fixture(id: &str) -> Value {
        json!({"id":id,"name":"Example","env":[format!("{}_API_KEY",id.to_ascii_uppercase())],
           "api":"https://api.example.org/v1","npm":"@ai-sdk/openai-compatible",
           "models":{"text":{"id":"text","name":"Example text","cost":{"input":1.25},
                "modalities":{"input":["text"],"output":["text"]},"tool_call":true},
                "image":{"id":"image","modalities":{"input":["text"],"output":["image"]}}}})
    }

    #[test]
    fn metadata_requires_a_supported_protocol_safe_key_and_text_model() {
        let p = fixture("example");
        let e = entry("example", &p).unwrap();
        assert_eq!(e.models.len(), 1);
        assert_eq!(e.models[0].tools, Some(true));
        assert_eq!(e.models[0].input_usd_per_million, Some(1.25));
        for (field, bad) in [
            ("api", json!("http://example.org")),
            ("api", json!("https://localhost")),
            ("api", json!("https://user@example.org")),
            ("api", json!("https://127.0.0.1")),
            ("api", json!("https://example.org/?q=1")),
            ("name", json!("unsafe\ntext")),
            ("npm", json!("@unknown/custom-auth")),
            ("env", json!(["OPENROUTER_API_KEY"])),
            ("env", json!(["PATH"])),
            ("env", json!(["EXAMPLE_API_KEY", "ORG"])),
            ("models", json!([])),
            ("id", json!("other")),
        ] {
            let mut changed = p.clone();
            changed[field] = bad;
            assert!(entry("example", &changed).is_none(), "{field}");
        }
        let mut p = fixture("deepseek");
        p["env"] = json!(["OTHER_API_KEY"]);
        assert!(entry("deepseek", &p).is_none());
    }

    #[test]
    fn cache_refresh_keeps_last_good_data_on_failure_and_replaces_removed_entries() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let cancel = CancelPipe::new_or_unarmed();
        let refresh = |data: Value| {
            Catalog::refresh_with(root, true, &cancel, |_| Ok(data.to_string().into_bytes()))
        };
        assert_eq!(refresh(json!({"example":fixture("example")})).unwrap(), 1);
        assert_eq!(
            Catalog::refresh_with(root, false, &cancel, |_| panic!("fresh cache fetched")).unwrap(),
            1
        );
        let mut cat = Catalog::read(root);
        cat.fetched = providers::now() - TTL;
        providers::write(&Catalog::file(root), &cat).unwrap();
        assert!(Catalog::read(root).summary().contains("stale"));
        assert!(Catalog::refresh_with(root, false, &cancel, |_| Err("offline".into())).is_err());
        assert!(refresh(json!({"version":2,"providers":[]})).is_err());
        assert!(Catalog::refresh_with(root, true, &cancel, |_| Ok(b"broken".to_vec())).is_err());
        assert!(Endpoint::get(root, "example").is_ok());
        refresh(json!({"new":fixture("new")})).unwrap();
        assert!(Endpoint::get(root, "example").is_err());
        assert!(Endpoint::get(root, "new").is_ok());
        cancel.cancel();
        assert!(Catalog::refresh_with(root, true, &cancel, |_| panic!()).is_err());
    }

    #[test]
    fn changed_catalog_destination_cannot_receive_an_approved_key() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let mut vault = crate::vault::Vault::open(root.join("vault")).unwrap();
        vault.set("EXAMPLE_API_KEY", "test-value-only").unwrap();
        let install = |p: Value| {
            let cat = Catalog::parse(json!({"example":p}).to_string().as_bytes()).unwrap();
            providers::write(&Catalog::file(root), &cat).unwrap();
            Endpoint::get(root, "example").unwrap()
        };
        let mut p = fixture("example");
        let ep = install(p.clone());
        assert!(ep.key(root).is_err());
        ep.approve_destination(root).unwrap();
        assert!(ep.key(root).unwrap().is_some());
        p["api"] = json!("https://changed.example.org/v1");
        let changed = install(p);
        assert!(changed.key(root).is_err());
        assert!(ep.cached(root).is_none());
    }

    #[test]
    fn atypical_variable_cannot_reuse_an_unrelated_credential() {
        let dir = tempfile::tempdir().unwrap();
        let mut p = fixture("example");
        p["env"] = json!(["UNRELATED_API_KEY"]);
        let cat = Catalog::parse(json!({"example":p}).to_string().as_bytes()).unwrap();
        let ep = cat.endpoints().next().unwrap();
        let root = dir.path();
        let mut vault = crate::vault::Vault::open(root.join("vault")).unwrap();
        vault
            .set("UNRELATED_API_KEY", "example-placeholder")
            .unwrap();
        ep.approve_destination(root).unwrap();
        assert!(!ep.accepts("UNRELATED_API_KEY"));
        assert!(ep.key(root).is_err());
    }

    #[test]
    #[ignore = "downloads the current public Models.dev catalog"]
    fn current_catalog_roundtrips_every_route_through_an_isolated_vault() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let count = Catalog::refresh(root, true, &CancelPipe::new_or_unarmed()).unwrap();
        let mut vault = crate::vault::Vault::open(root.join("vault")).unwrap();
        let list = Endpoint::list(root);
        assert_eq!(list.len(), count + 2);
        for (i, ep) in list.iter().enumerate() {
            let name = ep.credential.as_deref().unwrap();
            assert!(ep.accepts(name));
            let value = format!("synthetic-value-{i:05}");
            vault.set(name, &value).unwrap();
            if ep.catalog_variable.is_some() {
                assert!(ep.key(root).is_err());
                ep.approve_destination(root).unwrap();
            }
        }
        for (i, ep) in Endpoint::list(root).iter().enumerate() {
            assert!(ep
                .key(root)
                .unwrap()
                .is_some_and(|v| v.as_str() == format!("synthetic-value-{i:05}")));
        }
        println!(
            "{} · {} routes verified with isolated credentials",
            Catalog::read(root).summary(),
            list.len()
        );
    }
}
