//! Provider definitions contain vault references only. Catalogs never cache headers.
use super::{models_dev::Catalog, Model, Provider};
use crate::vault::Vault;
use serde::{Deserialize, Serialize};
use std::{
    fs,
    os::unix::fs::DirBuilderExt,
    path::{Path, PathBuf},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

pub type Result<T> = std::result::Result<T, String>;
pub fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}
pub fn store() -> Result<PathBuf> {
    let home = crate::util::sys::resolve_home_dir()?;
    Ok(std::env::var_os("XDG_STATE_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .unwrap_or(home.join(".local/state"))
        .join("backmux"))
}
pub fn dir(path: &Path) -> Result<()> {
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(path)
        .map_err(|e| e.to_string())
}
pub fn write(path: &Path, v: &impl Serialize) -> Result<()> {
    let parent = path.parent().ok_or("Missing directory")?;
    dir(parent)?;
    let mut tmp = tempfile::NamedTempFile::new_in(parent).map_err(|e| e.to_string())?;
    serde_json::to_writer(tmp.as_file_mut(), v).map_err(|e| e.to_string())?;
    tmp.persist(path).map_err(|e| e.to_string())?;
    Ok(())
}
pub use super::journal::{append, records};

pub fn credentials(store: &Path) -> Result<Vec<(String, String)>> {
    let v = Vault::open(store.join("vault")).map_err(|_| "Cannot open the vault.")?;
    Ok(v.previews())
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Endpoint {
    #[serde(skip)]
    pub(crate) catalog_variable: Option<String>,
    pub id: String,
    pub name: String,
    pub base: String,
    #[serde(default)]
    pub credential: Option<String>,
    #[serde(default)]
    pub responses: bool,
    #[serde(default)]
    pub messages: bool,
}
pub fn valid(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 96
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_".contains(&b))
}
impl Endpoint {
    pub fn builtin(p: Provider) -> Self {
        Self {
            catalog_variable: None,
            id: p.secret().into(),
            name: p.name().into(),
            base: p.base().into(),
            credential: Some(p.secret().into()),
            responses: true,
            messages: p == Provider::OpenRouter,
        }
    }
    pub fn check(&self) -> Result<()> {
        let u = reqwest::Url::parse(&self.base).map_err(|_| "Invalid provider URL.")?;
        if !valid(&self.id)
            || self.name.chars().any(char::is_control)
            || self.name.is_empty()
            || self.credential.as_deref().is_some_and(|n| !valid(n))
            || !u.username().is_empty()
            || u.password().is_some()
            || u.query().is_some()
            || u.fragment().is_some()
            || !(u.scheme() == "https"
                || u.scheme() == "http"
                    && matches!(u.host_str(), Some("localhost" | "127.0.0.1" | "[::1]")))
        {
            return Err("Use a provider ID, a vault name and HTTPS or loopback HTTP. Omit URL credentials and query parameters.".into());
        }
        Ok(())
    }
    pub fn configure(&self, store: &Path) -> Result<()> {
        self.check()?;
        if matches!(self.id.as_str(), "venice" | "openrouter" | "offline") {
            return Err("Reserved provider ID. Choose a different name.".into());
        }
        write(
            &store
                .join("inference/providers")
                .join(format!("{}.json", self.id)),
            self,
        )
    }
    fn builtin_for(p: Provider, vault: Option<&Vault>) -> Self {
        let mut ep = Self::builtin(p);
        if let Some(v) = vault {
            ep.credential = Some(crate::util::provider_keys::default_name(v, p.secret()).into());
        }
        ep
    }
    fn existing_vault(store: &Path) -> Option<Vault> {
        let path = store.join("vault");
        path.exists().then(|| Vault::open(path).ok()).flatten()
    }
    pub fn list(store: &Path) -> Vec<Self> {
        let vault = Self::existing_vault(store);
        let mut out = vec![
            Self::builtin_for(Provider::Venice, vault.as_ref()),
            Self::builtin_for(Provider::OpenRouter, vault.as_ref()),
        ];
        if let Ok(ids) = super::saved::ids(&store.join("inference/providers")) {
            out.extend(ids.filter_map(|id| Self::custom(store, &id).ok()));
        }
        let catalog = Catalog::read(store);
        for ep in catalog.endpoints() {
            if !out.iter().any(|old| old.id == ep.id) {
                out.push(ep.match_saved(vault.as_ref()))
            }
        }
        out[2..].sort_by(|a, b| a.id.cmp(&b.id));
        out
    }
    fn match_saved(mut self, vault: Option<&Vault>) -> Self {
        if let (Some(vault), Some(var)) = (vault, &self.catalog_variable) {
            if let Some(k) = crate::util::provider_keys::by_name(var) {
                if vault.get(var).is_none() && vault.get(k.legacy).is_some() {
                    self.credential = Some(k.legacy.to_owned())
                }
            }
        }
        self
    }
    pub fn get(store: &Path, id: &str) -> Result<Self> {
        match id {
            "venice" => Ok(Self::builtin_for(
                Provider::Venice,
                Self::existing_vault(store).as_ref(),
            )),
            "openrouter" => Ok(Self::builtin_for(
                Provider::OpenRouter,
                Self::existing_vault(store).as_ref(),
            )),
            _ if valid(id)
                && !store
                    .join("inference/providers")
                    .join(format!("{id}.json"))
                    .exists() =>
            {
                Catalog::read(store)
                    .endpoints()
                    .find(|e| e.id == id)
                    .map(|ep| ep.match_saved(Self::existing_vault(store).as_ref()))
                    .ok_or_else(|| format!("Unknown provider {id}."))
            }
            _ => Self::custom(store, id),
        }
    }
    fn custom(store: &Path, id: &str) -> Result<Self> {
        if !valid(id) || matches!(id, "venice" | "openrouter" | "offline") {
            return Err("Invalid custom provider ID.".into());
        }
        let path = store.join("inference/providers").join(format!("{id}.json"));
        let endpoint: Self = super::saved::read(&path).map_err(|e| match e.kind() {
            std::io::ErrorKind::NotFound => format!("Unknown provider {id}."),
            _ => format!("Cannot read the saved provider {id}."),
        })?;
        if endpoint.id != id {
            return Err("The saved provider ID does not match the file name.".into());
        }
        endpoint.check()?;
        Ok(endpoint)
    }
    pub(crate) fn accepts(&self, name: &str) -> bool {
        if let Some(var) = &self.catalog_variable {
            return crate::util::provider_keys::catalog_name(&self.id, var).as_deref() == Some(name)
                || crate::util::provider_keys::by_name(name)
                    .is_some_and(|k| k.variable == var && k.provider == self.id);
        }
        match self.id.as_str() {
            "openrouter" | "venice" => {
                crate::util::provider_keys::by_name(name).is_some_and(|k| k.provider == self.id)
            }
            _ => crate::util::provider_keys::by_name(name).is_none(),
        }
    }
    pub(super) fn key(&self, store: &Path) -> Result<Option<zeroize::Zeroizing<String>>> {
        let Some(name) = self.credential.as_deref() else {
            return Ok(None);
        };
        self.check_destination(store)?;
        let v = Vault::open(store.join("vault")).map_err(|_| "Cannot open the vault.")?;
        if !self.accepts(name) {
            return Err("Choose a credential for this endpoint.".into());
        }
        let value = v
            .get(name)
            .filter(|s| !s.is_empty())
            .ok_or("Set the provider credential first.")?;
        if let Some(key) = crate::util::provider_keys::by_name(name) {
            crate::util::provider_keys::check_prefix(key, value)?;
        } else if self.catalog_variable.is_some()
            && crate::util::provider_keys::prefix(value).is_some()
        {
            return Err("The key prefix suggests another provider.".into());
        }
        Ok(Some(zeroize::Zeroizing::new(value.to_owned())))
    }
    fn download(&self, store: &Path) -> Result<Vec<Model>> {
        let url = format!("{}/models", self.base.trim_end_matches('/'));
        let auth = if !matches!(self.id.as_str(), "venice" | "openrouter") {
            self.key(store)?.map(|k| format!("Bearer {}", k.as_str()))
        } else {
            None
        };
        let hdrs: Vec<(&str, &str)> = auth
            .as_deref()
            .map(|v| vec![("Authorization", v)])
            .unwrap_or_default();
        let opts = crate::http_client::RequestOpts {
            timeout: std::time::Duration::from_secs(20),
            max_bytes: 8 * 1024 * 1024,
            ..Default::default()
        };
        let value = crate::http_client::get_json(&url, &hdrs, &[], &opts).map_err(|e| match e {
            crate::http_client::HttpError::Decode(_) => "Invalid model catalog.".into(),
            other => super::models::failure(other),
        })?;
        let mut rows = match self.id.as_str() {
            "venice" => Provider::Venice.parse(&value)?,
            "openrouter" => Provider::OpenRouter.parse(&value)?,
            _ => Provider::Compatible.parse(&value)?,
        };
        for m in &mut rows {
            m.provider_id = self.id.clone()
        }
        Ok(rows)
    }
    pub fn cached(&self, store: &Path) -> Option<Vec<Model>> {
        if self.catalog_variable.is_some() {
            return Catalog::read(store).rows(self);
        }
        let path = store
            .join("inference/catalogs")
            .join(format!("{}.json", self.id));
        super::saved::read::<(String, Vec<Model>)>(&path)
            .ok()
            .filter(|(base, _)| base == &self.base)
            .map(|(_, mut rows)| {
                rows.retain(|m| {
                    m.provider_id == self.id
                        && super::models::valid_model_id(&m.id)
                        && !m.name.chars().any(char::is_control)
                });
                rows
            })
            .filter(|rows| !rows.is_empty())
    }
    pub(crate) fn current(&self, store: &Path) -> bool {
        if self.catalog_variable.is_some() {
            return Catalog::current(store);
        }
        let path = store
            .join("inference/catalogs")
            .join(format!("{}.json", self.id));
        fs::metadata(path)
            .and_then(|m| m.modified())
            .ok()
            .and_then(|t| t.elapsed().ok())
            .is_some_and(|a| a < Duration::from_secs(86400))
    }

    pub fn catalog(&self, store: &Path, force: bool) -> Result<(Vec<Model>, Option<String>)> {
        self.check()?;
        if self.catalog_variable.is_some() {
            let warning = if force || !self.current(store) {
                Catalog::refresh(
                    store,
                    force,
                    &crate::util::cancel::CancelPipe::new_or_unarmed(),
                )
                .err()
            } else {
                None
            };
            let rows = self
                .cached(store)
                .ok_or("Provider changed. Reopen the provider list.")?;
            return Ok((rows, warning));
        }
        let path = store
            .join("inference/catalogs")
            .join(format!("{}.json", self.id));
        let saved = self.cached(store);
        if !force && self.current(store) {
            if let Some(rows) = saved {
                return Ok((rows, None));
            }
        }
        match self.download(store) {
            Ok(rows) => {
                let warning = write(&path, &(&self.base, &rows)).err();
                Ok((rows, warning))
            }
            Err(e) => saved
                .map(|rows| (rows, Some(format!("Cached catalog · {e}"))))
                .ok_or(e),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn cached_models_must_belong_to_the_endpoint_and_have_routable_ids() {
        let root = tempfile::tempdir().unwrap();
        let ep = Endpoint::builtin(Provider::Venice);
        let good = Provider::Venice
            .parse(&json!({"data":[{"type":"text","id":"vendor/model:free"}]}))
            .unwrap()
            .pop()
            .unwrap();
        let mut old = good.clone();
        old.id = "invalid|id".into();
        let mut wrong = good.clone();
        wrong.provider_id = "other".into();
        let file = root.path().join("inference/catalogs/venice.json");
        write(&file, &(&ep.base, [old, wrong, good])).unwrap();
        let saved = ep.cached(root.path()).unwrap();
        assert_eq!(saved.len(), 1);
        assert_eq!(saved[0].id, "vendor/model:free");
    }
}
