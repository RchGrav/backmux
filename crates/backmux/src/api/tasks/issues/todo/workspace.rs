//! Registered workspace ownership is independent of its name or provisioning strategy.
use super::*;
mod git_worktree;
mod settings;
pub(super) use settings::{Settings, Strategy};
#[cfg(test)]
mod tests;
use std::{
    fs,
    io::Write,
    os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt},
};

pub(super) fn location(_: &Path, _: &Project, id: i64, flow: &workflow::Flow) -> PathBuf {
    flow.root
        .clone()
        .unwrap_or_else(|| {
            let tmp = std::env::temp_dir();
            tmp.canonicalize()
                .unwrap_or(tmp)
                .join("symphony_workspaces")
        })
        .join(format!("BM-{id}"))
}
fn bad() -> Reply {
    invalid("Check the workspace path, ownership and project registration.")
}
fn identity(path: &Path) -> Result<String> {
    if path.canonicalize().map_err(|_| bad())? != path {
        return Err(bad());
    }
    let m = path.symlink_metadata().map_err(|_| bad())?;
    if !m.is_dir() || m.uid() != unsafe { libc::geteuid() } {
        return Err(bad());
    }
    let created = m
        .created()
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_nanos())
        .unwrap_or_default();
    Ok(format!("{}:{}:{created}", m.dev(), m.ino()))
}

// The binding lives in the private store, outside the checkout. A clone
// or copy of a project's tracked files cannot grant access to its journal.
fn binding(tasks: &Path, path: &Path) -> PathBuf {
    use sha2::{Digest, Sha256};
    tasks.join(format!(
        "workspace-{:x}",
        Sha256::digest(path.as_os_str().as_encoded_bytes())
    ))
}
pub(in crate::api::tasks) fn journal(tasks: &Path, cwd: &Path) -> Option<PathBuf> {
    for dir in cwd.canonicalize().ok()?.ancestors() {
        let pointer = binding(tasks, dir);
        let Ok(text) = fs::read_to_string(&pointer) else {
            continue;
        };
        let (scope, key) = text.split_once('\n')?;
        if scope.len() == 64
            && scope.bytes().all(|c| c.is_ascii_hexdigit())
            && identity(dir).ok()? == key
        {
            return Some(tasks.join(format!("{scope}.sqlite")));
        }
    }
    None
}
pub(super) fn validate(db: &Path, path: &Path) -> Result<String> {
    let key = identity(path)?;
    if journal(db.parent().unwrap(), path).as_deref() != Some(db) {
        return Err(bad());
    }
    Ok(key)
}

pub(super) fn prepare(
    project: &Project,
    path: &Path,
    db: &Path,
    id: i64,
    rev: i64,
) -> Result<bool> {
    let parent = path.parent().ok_or_else(bad)?;
    if !path.is_absolute()
        || project.root.starts_with(path)
        || parent.components().any(|c| c.as_os_str() == ".git")
    {
        return Err(bad());
    }
    let existing = parent.ancestors().find(|p| p.exists()).ok_or_else(bad)?;
    if existing.canonicalize().map_err(|_| bad())? != existing {
        return Err(bad());
    }
    fs::DirBuilder::new()
        .mode(0o700)
        .recursive(true)
        .create(parent)
        .map_err(|_| bad())?;
    identity(parent)?;
    if parent.metadata().map_err(|_| bad())?.mode() & 0o022 != 0 {
        return Err(bad());
    }
    if path.try_exists().map_err(|_| bad())? {
        let key = identity(path)?;
        let old: Option<(String, String)> = open(db, false)?
            .db
            .query_row(
                "SELECT status,identity FROM todo_workspaces WHERE path=? AND issue=?",
                params![path.to_str(), id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()
            .map_err(failure)?;
        if let Some((status, prior)) = old {
            if prior != key || validate(db, path)? != key {
                return Err(bad());
            }
            match status.as_str() {
                "preparing" => remove(db, path, &key)?,
                "active" => return Ok(false),
                _ => return Err(bad()),
            }
        } else {
            register(project, db, path, id, rev, "active")?;
            return Ok(false);
        }
    }
    fs::DirBuilder::new()
        .mode(0o700)
        .create(path)
        .map_err(|_| bad())?;
    register(project, db, path, id, rev, "preparing")?;
    Ok(true)
}

// Registration can be reconstructed from the checkout. Never overwrite
// another project's binding, even if the ticket numbers happen to match.
fn register(
    project: &Project,
    db: &Path,
    path: &Path,
    id: i64,
    rev: i64,
    status: &str,
) -> Result<()> {
    let key = identity(path)?;
    let pointer = binding(db.parent().unwrap(), path);
    match fs::File::options()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW)
        .open(&pointer)
    {
        Ok(mut file) => write!(file, "{}\n{key}", project.scope).map_err(|_| bad())?,
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
            if validate(db, path)? != key {
                return Err(bad());
            }
        }
        Err(_) => return Err(bad()),
    }
    open(db, false)?
        .db
        .execute(
            "INSERT OR REPLACE INTO todo_workspaces VALUES(?,?,?,?,?,?,NULL)",
            params![path.to_str(), id, rev, key, status, now()],
        )
        .map_err(failure)?;
    Ok(())
}

pub(super) fn discover(
    project: &Project,
    db: &Path,
    path: &Path,
    id: i64,
    rev: i64,
    explicit: bool,
) -> Result<()> {
    if !path.try_exists().map_err(|_| bad())? {
        return Ok(());
    }
    let parent = path.parent().ok_or_else(bad)?;
    identity(parent)?;
    if project.root.starts_with(path)
        || parent.components().any(|c| c.as_os_str() == ".git")
        || parent.metadata().map_err(|_| bad())?.mode() & 0o022 != 0
    {
        return Err(bad());
    }
    if !explicit && validate(db, path).is_err() {
        return Ok(());
    }
    let known: bool = open(db, false)?
        .db
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM todo_workspaces WHERE path=?)",
            [path.to_str()],
            |r| r.get(0),
        )
        .map_err(failure)?;
    if !known {
        register(project, db, path, id, rev, "active")?
    }
    Ok(())
}
pub(super) fn remove(db: &Path, path: &Path, key: &str) -> Result<()> {
    if validate(db, path)? != key {
        return Err(bad());
    }
    fs::remove_dir_all(path).map_err(|_| bad())?;
    fs::remove_file(binding(db.parent().unwrap(), path)).map_err(|_| bad())?;
    mark(db, path, "removed", None)
}
pub(super) fn failed_creation(db: &Path, path: &Path) -> Result<()> {
    let key: Option<String> = open(db, false)?
        .db
        .query_row(
            "SELECT identity FROM todo_workspaces WHERE path=? AND status='preparing'",
            [path.to_str()],
            |r| r.get(0),
        )
        .optional()
        .map_err(failure)?;
    if let Some(key) = key {
        remove(db, path, &key)?;
    }
    Ok(())
}
pub(super) fn mark(db: &Path, path: &Path, status: &str, detail: Option<&str>) -> Result<()> {
    open(db, false)?
        .db
        .execute(
            "UPDATE todo_workspaces SET status=?,changed_ms=?,detail=? WHERE path=?",
            params![status, now(), detail, path.to_str()],
        )
        .map_err(failure)?;
    Ok(())
}

/// Prepare using the workflow strategy. Local Git worktrees are retained and
/// never cloned, fetched, pushed, or handed to a cleanup hook by provisioning.
pub(super) fn prepare_for_flow(
    project: &Project,
    path: &Path,
    db: &Path,
    id: i64,
    rev: i64,
    flow: &workflow::Flow,
) -> Result<bool> {
    match flow.workspace.strategy {
        Strategy::Directory => prepare(project, path, db, id, rev),
        Strategy::GitWorktree => git_worktree::prepare(project, path, db, id, rev, &flow.workspace),
    }
}

/// Linked Git worktrees may contain unpublished commits and coupled worktrees.
/// Automatic cleanup must preserve them regardless of the active workflow.
pub(super) fn retain(path: &Path) -> bool {
    path.join(".git").is_file()
}
