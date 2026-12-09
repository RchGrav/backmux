//! MCP server registry backed by `~/.config/backmux/mcp.json`.
//!
//! Stores server commands, arguments, tags, plain environment variables, and
//! secret references (`ENV_VAR -> SECRET_NAME`). Secret values are never
//! written to `mcp.json`.

use std::collections::BTreeMap;
use std::fmt;
use std::fs;
use std::io;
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

/// One registered upstream stdio MCP server.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct McpServerEntry {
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

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct McpRegistry {
    #[serde(default)]
    pub servers: BTreeMap<String, McpServerEntry>,
}

impl McpRegistry {
    /// Returns `~/.config/backmux/mcp.json` (honoring `XDG_CONFIG_HOME`).
    pub fn default_path() -> PathBuf {
        if let Ok(xdg) = std::env::var("XDG_CONFIG_HOME") {
            if !xdg.trim().is_empty() {
                return PathBuf::from(xdg).join("backmux").join("mcp.json");
            }
        }
        if let Ok(home) = std::env::var("HOME") {
            if !home.trim().is_empty() {
                return PathBuf::from(home)
                    .join(".config")
                    .join("backmux")
                    .join("mcp.json");
            }
        }
        PathBuf::from(".config/backmux/mcp.json")
    }

    /// Loads the registry from `path`, returning an empty registry if the file
    /// does not exist.
    pub fn load(path: impl AsRef<Path>) -> Result<Self, McpError> {
        let path = path.as_ref();
        match fs::read_to_string(path) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(Self::default()),
            Err(e) => Err(McpError::Io(format!(
                "failed to read {}: {e}",
                path.display()
            ))),
            Ok(raw) => serde_json::from_str(&raw)
                .map_err(|e| McpError::Json(format!("invalid {}: {e}", path.display()))),
        }
    }

    /// Atomically writes the registry to `path`.
    pub fn save(&self, path: impl AsRef<Path>) -> Result<(), McpError> {
        let path = path.as_ref();
        let parent = path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."));
        fs::create_dir_all(parent).map_err(|e| {
            McpError::Io(format!(
                "failed to create directory {}: {e}",
                parent.display()
            ))
        })?;

        let serialized = serde_json::to_string_pretty(self)
            .map_err(|e| McpError::Json(format!("failed to serialize registry: {e}")))?;

        let mut r = [0u8; 8];
        OsRng.fill_bytes(&mut r);
        let tmp = parent.join(format!(
            ".mcp.json.tmp.{}.{:016x}",
            std::process::id(),
            u64::from_le_bytes(r)
        ));

        let res = (|| -> io::Result<()> {
            fs::write(&tmp, serialized.as_bytes())?;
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
        if entry.name.trim().is_empty() {
            return Err(McpError::InvalidArg("server name must not be empty".to_string()));
        }
        if entry.name.contains('/')
            || entry.name.contains("__")
            || entry.name.chars().any(char::is_whitespace)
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
        self.servers.insert(entry.name.clone(), entry);
        Ok(())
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
            name: "github".to_string(),
            command: "npx".to_string(),
            args: vec!["-y".to_string(), "@modelcontextprotocol/server-github".to_string()],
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
        assert_eq!(gh.secret_refs.get("GITHUB_TOKEN").map(String::as_str), Some("github-pat"));
        assert_eq!(gh.tags, vec!["vcs", "issues"]);

        let mut reg2 = reloaded;
        reg2.remove("github").unwrap();
        assert!(reg2.list().is_empty());

        let _ = fs::remove_dir_all(&dir);
    }
}
