//! Provider definitions contain vault references only. Catalogs never cache headers.
use super::{Model, Provider};
use crate::vault::Vault;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    fs,
    io::Write,
    os::unix::fs::{DirBuilderExt, OpenOptionsExt},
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
    let home = crate::acp::registry::resolve_home_dir()?;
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
pub fn append(store: &Path, name: &str, v: &impl Serialize) -> Result<()> {
    let d = store.join("inference");
    dir(&d)?;
    let mut file = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .mode(0o600)
        .open(d.join(name))
        .map_err(|e| e.to_string())?;
    let mut line = serde_json::to_vec(v).map_err(|e| e.to_string())?;
    line.push(b'\n');
    file.write_all(&line).map_err(|e| e.to_string())
}
pub fn records(store: &Path, name: &str) -> Vec<Value> {
    fs::read_to_string(store.join("inference").join(name))
        .unwrap_or_default()
        .lines()
        .rev()
        .filter_map(|l| serde_json::from_str(l).ok())
        .collect()
}
pub fn credentials(store: &Path) -> Result<Vec<(String, String)>> {
    let v = Vault::open(store.join("vault")).map_err(|_| "Cannot open the vault.")?;
    Ok(v.list()
        .into_iter()
        .filter_map(|n| Some((n.to_owned(), crate::vault::preview(v.get(n)?).1)))
        .collect())
}

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(deny_unknown_fields)]
pub struct Endpoint {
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
    pub fn list(store: &Path) -> Vec<Self> {
        let mut out = vec![
            Self::builtin(Provider::Venice),
            Self::builtin(Provider::OpenRouter),
        ];
        for f in fs::read_dir(store.join("inference/providers"))
            .into_iter()
            .flatten()
            .flatten()
        {
            if f.path().extension().and_then(|x| x.to_str()) != Some("json") {
                continue;
            }
            if let Some(e) = fs::read(f.path())
                .ok()
                .and_then(|b| serde_json::from_slice::<Self>(&b).ok())
                .filter(|e| e.check().is_ok())
            {
                out.push(e)
            }
        }
        out
    }
    pub fn get(store: &Path, id: &str) -> Result<Self> {
        Self::list(store)
            .into_iter()
            .find(|p| p.id == id)
            .ok_or_else(|| format!("Unknown provider {id}."))
    }
    pub(super) fn key(&self, store: &Path) -> Result<Option<zeroize::Zeroizing<String>>> {
        let Some(name) = self.credential.as_deref() else {
            return Ok(None);
        };
        let v = Vault::open(store.join("vault")).map_err(|_| "Cannot open the vault.")?;
        Ok(Some(zeroize::Zeroizing::new(
            v.get(name)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| format!("Set the {name} vault credential first."))?
                .to_owned(),
        )))
    }
    fn download(&self, store: &Path) -> Result<Vec<Model>> {
        let mut req =
            super::models::http().get(format!("{}/models", self.base.trim_end_matches('/')));
        if !matches!(self.id.as_str(), "venice" | "openrouter") {
            if let Some(key) = self.key(store)? {
                req = req.header("Authorization", format!("Bearer {}", key.as_str()))
            }
        }
        let mut response = req.call().map_err(super::models::failure)?;
        if !response.status().is_success() {
            return Err("Unexpected catalog response.".into());
        }
        let value: Value = response
            .body_mut()
            .with_config()
            .limit(8 * 1024 * 1024)
            .read_json()
            .map_err(|_| "Invalid model catalog.")?;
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
        let path = store
            .join("inference/catalogs")
            .join(format!("{}.json", self.id));
        fs::read(&path)
            .ok()
            .and_then(|b| serde_json::from_slice::<(String, Vec<Model>)>(&b).ok())
            .filter(|(base, m)| base == &self.base && !m.is_empty())
            .map(|(_, rows)| rows)
    }
    pub fn catalog(&self, store: &Path, force: bool) -> Result<(Vec<Model>, Option<String>)> {
        self.check()?;
        let path = store
            .join("inference/catalogs")
            .join(format!("{}.json", self.id));
        let saved = self.cached(store);
        if !force
            && fs::metadata(&path)
                .and_then(|m| m.modified())
                .ok()
                .and_then(|t| t.elapsed().ok())
                .is_some_and(|a| a < Duration::from_secs(86400))
        {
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
