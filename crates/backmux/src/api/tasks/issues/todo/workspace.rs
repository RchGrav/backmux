//! Reuse a linked checkout for the same project, issue and approved revision.
//! Never discard a worktree. It can contain the only copy of an agent's edits.
use super::*;
use std::{
    fs,
    os::unix::fs::{DirBuilderExt, MetadataExt},
    process::Command,
};
pub(super) fn location(db: &Path, project: &Project, id: i64, rev: i64) -> PathBuf {
    let base = db.parent().unwrap().parent().unwrap().join("todo");
    base.join(format!("{}-{id}-r{rev}", project.scope))
}
pub(super) fn prepare(project: &Project, path: &Path) -> Result<bool> {
    let parent = path.parent().unwrap();
    let bad = || {
        invalid("Cannot prepare a private linked Git worktree. Check the project, permissions and workspace path.")
    };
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
        || path.starts_with(&project.root)
    {
        return Err(bad());
    }
    let created = !path.try_exists().map_err(|_| bad())?;
    if created {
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
                "--detach",
                "--quiet",
            ])
            .arg(path)
            .arg("HEAD")
            .output()
            .map_err(|_| bad())?;
        if !output.status.success() {
            return Err(bad());
        }
    }
    if path.canonicalize().map_err(|_| bad())? != path
        || !path
            .join(".git")
            .symlink_metadata()
            .is_ok_and(|m| m.is_file())
        || !Project::resolve(path).is_some_and(|p| p.scope == project.scope && p.root == path)
    {
        return Err(bad());
    }
    Ok(created)
}
