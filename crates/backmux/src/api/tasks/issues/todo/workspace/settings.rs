//! Typed workspace provisioning settings. Paths resolve against the workflow.
use super::*;
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Default, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub(in super::super) enum Strategy {
    #[default]
    Directory,
    GitWorktree,
}

#[derive(Clone, Default, Deserialize, Serialize)]
#[serde(default)]
pub(in super::super) struct Settings {
    pub root: Option<String>,
    pub strategy: Strategy,
    pub local_only: bool,
    pub repo: Option<PathBuf>,
    pub integration_ref: Option<String>,
    pub companions: Vec<Companion>,
}

#[derive(Clone, Deserialize, Serialize)]
pub(in super::super) struct Companion {
    pub name: String,
    pub repo: PathBuf,
    pub integration_ref: String,
    /// Relative to the primary worktree; defaults to the companion name.
    pub path: Option<PathBuf>,
}

impl Settings {
    pub(in super::super) fn resolve(&mut self, dir: &Path) -> Result<()> {
        if let Some(repo) = &mut self.repo {
            *repo = dir.join(&*repo).canonicalize().map_err(|_| bad())?;
        }
        for c in &mut self.companions {
            c.repo = dir.join(&c.repo).canonicalize().map_err(|_| bad())?;
        }
        Ok(())
    }

    pub(in super::super) fn validate(
        &self,
        hooks: &workflow::Hooks,
        worker: &workflow::Worker,
        pool: &[pool::PoolEntry],
    ) -> Result<()> {
        if self.local_only && hooks.configured() {
            return Err(invalid(
                "local_only workflows cannot configure shell hooks. Use git-worktree provisioning.",
            ));
        }
        if self.local_only
            && (!worker.ssh_hosts.is_empty()
                || pool.iter().any(|entry| {
                    entry.host.is_some()
                        || entry.remote_repo.is_some()
                        || entry
                            .existing_agent
                            .as_deref()
                            .is_some_and(|s| s.contains('@'))
                }))
        {
            return Err(invalid(
                "local_only workflows require local workers and repositories.",
            ));
        }
        if self.strategy == Strategy::GitWorktree
            && (!worker.ssh_hosts.is_empty()
                || pool.iter().any(|entry| {
                    entry.host.is_some()
                        && entry.effective_runner(pool::RunnerKind::Native)
                            != pool::RunnerKind::Interactive
                }))
        {
            return Err(invalid("git-worktree provisioning requires local workers; remote interactive agents must supply an existing workspace."));
        }
        if self.strategy != Strategy::GitWorktree && !self.companions.is_empty() {
            return Err(invalid(
                "Companion repositories require workspace.strategy: git-worktree.",
            ));
        }
        if self.strategy == Strategy::GitWorktree
            && self.integration_ref.as_deref().is_none_or(str::is_empty)
        {
            return Err(invalid(
                "Set workspace.integration_ref to a local Git integration ref.",
            ));
        }
        let mut names = std::collections::BTreeSet::new();
        let mut paths: Vec<PathBuf> = Vec::new();
        for c in &self.companions {
            if c.name.is_empty()
                || !c
                    .name
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
                || !names.insert(&c.name)
                || c.integration_ref.trim().is_empty()
            {
                return Err(invalid("Companion names must be unique letters, digits, hyphens or underscores, with a local integration_ref."));
            }
            let path = c.path.clone().unwrap_or_else(|| PathBuf::from(&c.name));
            if path.as_os_str().is_empty()
                || path
                    .components()
                    .any(|p| !matches!(p, std::path::Component::Normal(s) if s != ".git"))
                || paths
                    .iter()
                    .any(|p| p.starts_with(&path) || path.starts_with(p))
            {
                return Err(invalid("Companion paths must be distinct, nonoverlapping relative directories outside .git."));
            }
            paths.push(path);
        }
        Ok(())
    }
}
