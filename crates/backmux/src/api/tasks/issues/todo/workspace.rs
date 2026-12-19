//! Reuse a linked checkout for the same project and issue.
//! Only a checkout created and registered here can be retired by the supervisor.
use super::*;
use std::{
    fs,
    os::unix::fs::{DirBuilderExt, MetadataExt},
    process::Command,
};
pub(super) fn location(db: &Path, project: &Project, id: i64, flow: &workflow::Flow) -> PathBuf {
    let base = db
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .join("todo")
        .join(&project.scope);
    flow.root.as_ref().unwrap_or(&base).join(format!("BM-{id}"))
}
pub(super) fn prepare(
    project: &Project,
    path: &Path,
    db: &Path,
    id: i64,
    rev: i64,
) -> Result<bool> {
    let parent = path.parent().unwrap();
    let bad = || {
        invalid("Cannot prepare a private linked Git worktree. Check the project, permissions and workspace path.")
    };
    if parent == project.root || parent.components().any(|c| c.as_os_str() == ".git") {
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
    let meta = parent.symlink_metadata().map_err(|_| bad())?;
    if !meta.is_dir()
        || meta.uid() != unsafe { libc::geteuid() }
        || meta.mode() & 0o077 != 0
        || parent.canonicalize().map_err(|_| bad())? != parent
    {
        return Err(bad());
    }
    if path.try_exists().map_err(|_| bad())? {
        let identity = validate(project, path)?;
        let status:Option<String>=open(db,false)?.db.query_row(
            "SELECT status FROM todo_workspaces WHERE path=? AND issue=? AND revision=? AND identity=?",
            params![path.to_str(),id,rev,identity],|r|r.get(0)).optional().map_err(failure)?;
        match status.as_deref() {
            Some("preparing") => discard_partial(project, path, db)?,
            Some("active" | "retained") => return Ok(false),
            _ => {
                return Err(invalid(
                    "Checkout was replaced. Inspect it before moving it aside.",
                ))
            }
        }
    }
    let output = Command::new("git")
        .current_dir(&project.root)
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .env_remove("GIT_INDEX_FILE")
        .env("GIT_TERMINAL_PROMPT", "0")
        .args([
            "-c",
            "core.hooksPath=/dev/null",
            "worktree",
            "add",
            "--quiet",
            "-b",
        ])
        .arg(format!("symphony/BM-{id}-{:08x}", rand::random::<u32>()))
        .arg(path)
        .arg("HEAD")
        .output()
        .map_err(|_| bad())?;
    if !output.status.success() {
        return Err(bad());
    }
    let identity = validate(project, path)?;
    open(db, false)?
        .db
        .execute(
            "INSERT OR REPLACE INTO todo_workspaces VALUES(?,?,?,?,'preparing',?,NULL)",
            params![path.to_str(), id, rev, identity, now()],
        )
        .map_err(failure)?;
    Ok(true)
}

// A failed after_create must never turn a retry into a launch in a partially
// initialized checkout. Keep files and local commits reachable for inspection.
fn discard_partial(project: &Project, path: &Path, db: &Path) -> Result<()> {
    let retained = path.with_extension(format!("failed-{:016x}", rand::random::<u64>()));
    let moved = Command::new("git")
        .current_dir(&project.root)
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .env_remove("GIT_INDEX_FILE")
        .args(["-c", "core.hooksPath=/dev/null", "worktree", "move"])
        .arg(path)
        .arg(&retained)
        .output()
        .is_ok_and(|r| r.status.success());
    if !moved {
        return Err(invalid("Cannot relocate a partially initialized checkout. Inspect the failed after_create hook."));
    }
    open(db,false)?.db.execute("UPDATE todo_workspaces SET path=?,status='retained',changed_ms=?,detail='Incomplete after_create' WHERE path=?",
        params![retained.to_str(),now(),path.to_str()]).map_err(failure)?;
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
pub(super) fn validate(project: &Project, path: &Path) -> Result<String> {
    let bad = || invalid("Expected a linked worktree inside the private workspace root.");
    if path.canonicalize().map_err(|_| bad())? != path
        || !path
            .join(".git")
            .symlink_metadata()
            .is_ok_and(|m| m.is_file())
        || !Project::resolve(path).is_some_and(|p| p.scope == project.scope && p.root == path)
    {
        return Err(bad());
    }
    let meta = path.symlink_metadata().map_err(|_| bad())?;
    if meta.uid() != unsafe { libc::geteuid() } {
        return Err(bad());
    }
    Ok(format!("{}:{}", meta.dev(), meta.ino()))
}
