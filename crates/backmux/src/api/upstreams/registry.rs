//! MCP server registry backed by `~/.config/backmux/mcp.json`.
//!
//! Stores server commands, arguments, tags, plain environment variables, and
//! secret references (`ENV_VAR -> SECRET_NAME`). Plain arguments and environment
//! values are stored verbatim. The registry never resolves vault references.

use std::collections::BTreeMap;
use std::fmt;
use std::fs;
use std::io::{self, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

use rand::rngs::OsRng;
use rand::RngCore;
use serde::{Deserialize, Serialize};

#[derive(Debug)]
pub enum McpError {
    InvalidArg(String),
    Io(String),
    Json(String),
    NotFound(String),
    Upstream(String),
}

impl fmt::Display for McpError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            McpError::InvalidArg(msg) => write!(f, "invalid argument: {msg}"),
            McpError::Io(msg) => write!(f, "MCP I/O error: {msg}"),
            McpError::Json(msg) => write!(f, "MCP JSON error: {msg}"),
            McpError::NotFound(name) => write!(f, "MCP server not found: {name}"),
            McpError::Upstream(msg) => write!(f, "MCP upstream error: {msg}"),
        }
    }
}

impl std::error::Error for McpError {}

/// How the agent learns about a registered server.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ServerMode {
    Direct,
    #[default]
    Brokered,
    Disabled,
}

impl ServerMode {
    pub fn label(self) -> &'static str {
        match self {
            Self::Direct => "direct",
            Self::Brokered => "brokered",
            Self::Disabled => "disabled",
        }
    }
}

/// One registered upstream stdio MCP server.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct McpServerEntry {
    #[serde(default)]
    pub mode: ServerMode,
    pub name: String,
    pub command: String,
    #[serde(default)]
    pub args: Vec<String>,
    #[serde(default)]
    pub env: BTreeMap<String, String>,
    /// Maps child environment variable name to vault secret name (`ENV=SECRET_NAME`).
    #[serde(default)]
    pub secret_refs: BTreeMap<String, String>,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default)]
    pub description: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct McpRegistry {
    #[serde(default)]
    pub servers: BTreeMap<String, McpServerEntry>,
}

pub(crate) fn parse_tags(csv: &str) -> Vec<String> {
    csv.split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .collect()
}

fn registry_dir(path: &Path) -> Result<&Path, McpError> {
    if path.as_os_str().is_empty() {
        return Err(McpError::Io("cannot resolve the MCP registry path".into()));
    }
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(parent)
        .map_err(|e| McpError::Io(format!("failed to create {}: {e}", parent.display())))?;
    Ok(parent)
}

impl McpServerEntry {
    pub fn purpose(&self) -> String {
        let text = self.description.split_whitespace().collect::<Vec<_>>().join(" ");
        if text.is_empty() {
            "No purpose supplied".into()
        } else if text.chars().count() > 120 {
            text.chars().take(119).chain(['…']).collect()
        } else {
            text
        }
    }
}

impl McpRegistry {
    /// Returns `~/.config/backmux/mcp.json` (honoring an absolute `XDG_CONFIG_HOME`).
    pub fn default_path() -> PathBuf {
        if let Some(xdg) = std::env::var_os("XDG_CONFIG_HOME").filter(|v| !v.is_empty()) {
            let p = PathBuf::from(xdg);
            if p.is_absolute() {
                return p.join("backmux").join("mcp.json");
            }
        }
        match crate::acp::registry::resolve_home_dir() {
            Ok(home) => home.join(".config").join("backmux").join("mcp.json"),
            Err(_) => PathBuf::new(),
        }
    }

    /// Loads the registry from `path`, returning an empty registry if the file
    /// does not exist.
    pub fn load(path: impl AsRef<Path>) -> Result<Self, McpError> {
        Self::snapshot(path.as_ref()).map(|(registry, _)| registry)
    }

    pub(crate) fn raw(path: &Path) -> Result<Option<Vec<u8>>, McpError> {
        if path.as_os_str().is_empty() {
            return Err(McpError::Io("cannot resolve the MCP registry path".into()));
        }
        match fs::read(path) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(McpError::Io(format!(
                "failed to read {}: {e}",
                path.display()
            ))),
            Ok(bytes) => Ok(Some(bytes)),
        }
    }

    pub(super) fn snapshot(path: &Path) -> Result<(Self, String), McpError> {
        let Some(raw) = Self::raw(path)? else {
            return Ok((Self::default(), String::new()));
        };
        let raw = String::from_utf8(raw)
            .map_err(|e| McpError::Json(format!("invalid {}: {e}", path.display())))?;
        let registry = serde_json::from_str(&raw)
            .map_err(|e| McpError::Json(format!("invalid {}: {e}", path.display())))?;
        Ok((registry, raw))
    }

    pub fn register(path: &Path, entry: McpServerEntry) -> Result<(Self, bool), McpError> {
        Self::edit(path, |registry| {
            let mut entry = entry;
            // Updating a command must never reactivate a disabled registration.
            if let Some(old) = registry.get(&entry.name) {
                entry.mode = old.mode;
            }
            registry.replace(entry)
        })
    }

    pub fn set_mode(path: &Path, name: &str, mode: &str) -> Result<(), McpError> {
        let mode = match mode {
            "direct" => ServerMode::Direct,
            "brokered" => ServerMode::Brokered,
            "disabled" => ServerMode::Disabled,
            _ => return Err(McpError::InvalidArg("Choose direct, brokered or disabled.".into())),
        };
        if mode == ServerMode::Direct && !Self::direct_name(name) {
            return Err(McpError::InvalidArg(
                "For direct access, use 1 to 40 letters, digits, underscores or hyphens.".into(),
            ));
        }
        Self::edit(path, |registry| {
            let entry = registry.servers.get_mut(name)
                .ok_or_else(|| McpError::NotFound(name.into()))?;
            let changed = entry.mode != mode;
            entry.mode = mode;
            Ok(changed)
        }).map(|_| ())
    }

    pub(crate) fn direct_name(name: &str) -> bool {
        (1..=40).contains(&name.len()) && !name.contains("__")
            && name.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
    }

    pub fn unregister(path: &Path, name: &str) -> Result<(Self, bool), McpError> {
        Self::edit(path, |registry| {
            registry.remove(name)?;
            Ok(true)
        })
    }

    /// Keep the directory locked across the read and replacement. The registry
    /// inode changes on each save. The callback must not start another edit.
    fn edit(
        path: &Path,
        change: impl FnOnce(&mut Self) -> Result<bool, McpError>,
    ) -> Result<(Self, bool), McpError> {
        let parent = registry_dir(path)?;
        let lock = fs::File::open(parent)
            .map_err(|e| McpError::Io(format!("cannot open {}: {e}", parent.display())))?;
        lock.lock()
            .map_err(|e| McpError::Io(format!("cannot lock {}: {e}", parent.display())))?;
        let mut registry = Self::load(path)?;
        let changed = change(&mut registry)?;
        if changed {
            registry.save(path)?;
        }
        Ok((registry, changed))
    }

    /// Atomically writes the registry to `path`.
    pub fn save(&self, path: impl AsRef<Path>) -> Result<(), McpError> {
        let path = path.as_ref();
        let parent = registry_dir(path)?;
        let serialized = serde_json::to_string_pretty(self)
            .map_err(|e| McpError::Json(format!("failed to serialize registry: {e}")))?;

        let mut r = [0u8; 8];
        OsRng.fill_bytes(&mut r);
        let tmp = parent.join(format!(
            ".mcp.json.tmp.{}.{:016x}",
            std::process::id(),
            u64::from_le_bytes(r)
        ));

        let mut file = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&tmp)
            .map_err(|e| McpError::Io(format!("failed to create {}: {e}", tmp.display())))?;
        let res = (|| -> io::Result<()> {
            file.write_all(serialized.as_bytes())?;
            file.sync_all()?;
            drop(file);
            fs::rename(&tmp, path)?;
            Ok(())
        })();
        if let Err(e) = res {
            let _ = fs::remove_file(&tmp);
            return Err(McpError::Io(format!(
                "failed to write {}: {e}",
                path.display()
            )));
        }
        Ok(())
    }

    pub fn add(&mut self, entry: McpServerEntry) -> Result<(), McpError> {
        self.replace(entry).map(|_| ())
    }

    fn replace(&mut self, entry: McpServerEntry) -> Result<bool, McpError> {
        if entry.name.trim().is_empty() {
            return Err(McpError::InvalidArg(
                "server name must not be empty".to_string(),
            ));
        }
        if entry.name.contains('/')
            || entry.name.contains("__")
            || entry.name.chars().any(|c| c.is_whitespace() || c.is_control())
        {
            return Err(McpError::InvalidArg(
                "server name must not contain '/', '__', or whitespace".to_string(),
            ));
        }
        if entry.command.trim().is_empty() {
            return Err(McpError::InvalidArg(
                "server command must not be empty".to_string(),
            ));
        }
        if entry
            .secret_refs
            .iter()
            .any(|(key, name)| key.trim().is_empty() || name.trim().is_empty())
        {
            return Err(McpError::InvalidArg(
                "provide both names in --secret ENV=SECRET".into(),
            ));
        }
        if self.get(&entry.name) == Some(&entry) {
            return Ok(false);
        }
        self.servers.insert(entry.name.clone(), entry);
        Ok(true)
    }

    pub fn remove(&mut self, name: &str) -> Result<(), McpError> {
        self.servers
            .remove(name)
            .map(|_| ())
            .ok_or_else(|| McpError::NotFound(name.to_string()))
    }

    pub fn get(&self, name: &str) -> Option<&McpServerEntry> {
        self.servers.get(name)
    }

    pub fn list(&self) -> Vec<&McpServerEntry> {
        self.servers.values().collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn registry_crud_and_secret_refs_persistence() {
        let mut r = [0u8; 8];
        OsRng.fill_bytes(&mut r);
        let dir = std::env::temp_dir().join(format!(
            "backmux-mcp-reg-{}-{:016x}",
            std::process::id(),
            u64::from_le_bytes(r)
        ));
        let path = dir.join("mcp.json");

        let mut reg = McpRegistry::load(&path).unwrap();
        assert!(reg.list().is_empty());

        let mut secret_refs = BTreeMap::new();
        secret_refs.insert("GITHUB_TOKEN".to_string(), "github-pat".to_string());
        reg.add(McpServerEntry {
            mode: Default::default(),
            name: "github".to_string(),
            command: "npx".to_string(),
            args: vec![
                "-y".to_string(),
                "@modelcontextprotocol/server-github".to_string(),
            ],
            env: BTreeMap::new(),
            secret_refs,
            tags: vec!["vcs".to_string(), "issues".to_string()],
            description: "GitHub repositories and issues".to_string(),
        })
        .unwrap();
        reg.save(&path).unwrap();

        let reloaded = McpRegistry::load(&path).unwrap();
        assert_eq!(reloaded.list().len(), 1);
        let gh = reloaded.get("github").unwrap();
        assert_eq!(
            gh.secret_refs.get("GITHUB_TOKEN").map(String::as_str),
            Some("github-pat")
        );
        assert_eq!(gh.tags, vec!["vcs", "issues"]);

        let mut reg2 = reloaded;
        reg2.remove("github").unwrap();
        assert!(reg2.list().is_empty());

        let _ = fs::remove_dir_all(&dir);
    }
}
