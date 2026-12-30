//! Local Git worktrees share objects without cloning or network operations.
use super::*;
use std::process::Command;

fn git(repo: &Path, args: &[&str]) -> Result<String> {
    let output = Command::new("git")
        .args([
            "-c",
            "core.hooksPath=/dev/null",
            "-c",
            "protocol.allow=never",
            "-C",
        ])
        .arg(repo)
        .args(args)
        .env("GIT_TERMINAL_PROMPT", "0")
        .output()
        .map_err(|_| invalid("Cannot execute Git for local worktree provisioning."))?;
    if !output.status.success() {
        return Err(invalid(&format!(
            "Local Git worktree operation failed: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        )));
    }
    Ok(String::from_utf8_lossy(&output.stdout).trim().into())
}

fn common(repo: &Path) -> Result<PathBuf> {
    let dir = git(
        repo,
        &["rev-parse", "--path-format=absolute", "--git-common-dir"],
    )?;
    PathBuf::from(dir).canonicalize().map_err(|_| bad())
}

fn local_ref(repo: &Path, reference: &str) -> Result<()> {
    if reference.is_empty() || reference.starts_with('-') || reference.chars().any(char::is_control)
    {
        return Err(invalid("Select a valid local Git integration ref."));
    }
    git(
        repo,
        &[
            "rev-parse",
            "--verify",
            "--end-of-options",
            &format!("{reference}^{{commit}}"),
        ],
    )?;
    Ok(())
}

fn reusable(repo: &Path, path: &Path, branch: &str) -> Result<bool> {
    if !path.exists() {
        return Ok(false);
    }
    identity(path)?;
    if fs::read_dir(path).map_err(|_| bad())?.next().is_none() {
        return Ok(false);
    }
    // Do not adopt an arbitrary checkout, a different repository, or a branch
    // belonging to somebody else merely because it occupies the requested path.
    if common(repo)? != common(path)?
        || git(path, &["symbolic-ref", "--quiet", "--short", "HEAD"])? != branch
        || !path.join(".git").is_file()
    {
        return Err(invalid(
            "Existing workspace is not the expected registered local Git worktree.",
        ));
    }
    Ok(true)
}

fn provision(repo: &Path, path: &Path, reference: &str, branch: &str) -> Result<()> {
    if reusable(repo, path, branch)? {
        return Ok(());
    }
    let target = path.to_str().ok_or_else(bad)?;
    let full = format!("refs/heads/{branch}");
    let exists = git(repo, &["show-ref", "--verify", "--quiet", &full]).is_ok();
    if exists {
        git(repo, &["worktree", "add", "--", target, branch])?;
    } else {
        git(
            repo,
            &["worktree", "add", "-b", branch, "--", target, reference],
        )?;
    }
    if !reusable(repo, path, branch)? {
        return Err(bad());
    }
    Ok(())
}

pub(super) fn prepare(
    project: &Project,
    path: &Path,
    db: &Path,
    id: i64,
    rev: i64,
    settings: &Settings,
) -> Result<bool> {
    let repo = settings.repo.as_deref().unwrap_or(&project.root);
    let reference = settings.integration_ref.as_deref().ok_or_else(bad)?;
    let branch = format!("feature/backmux-{}-{id}", &project.scope[..12]);
    local_ref(repo, reference)?;
    let reused = reusable(repo, path, &branch)?;
    for companion in &settings.companions {
        local_ref(&companion.repo, &companion.integration_ref)?;
    }
    let created = super::prepare(project, path, db, id, rev)?;
    // Retain created worktrees, including a partially provisioned coupled set.
    // A later attempt can resume without deleting unpublished local work.
    mark(
        db,
        path,
        "active",
        Some("Local Git worktree; retained after completion."),
    )?;
    if !reused {
        provision(repo, path, reference, &branch)?;
    }
    for companion in &settings.companions {
        let relative = companion
            .path
            .clone()
            .unwrap_or_else(|| PathBuf::from(&companion.name));
        let target = path.join(relative);
        let branch = format!("{branch}-{}", companion.name);
        reusable(&companion.repo, &target, &branch)?;
        let parent = target.parent().ok_or_else(bad)?;
        let ancestor = parent.ancestors().find(|p| p.exists()).ok_or_else(bad)?;
        if ancestor.canonicalize().map_err(|_| bad())? != ancestor {
            return Err(bad());
        }
        fs::DirBuilder::new()
            .mode(0o700)
            .recursive(true)
            .create(parent)
            .map_err(|_| bad())?;
        identity(parent)?;
        provision(
            &companion.repo,
            &target,
            &companion.integration_ref,
            &branch,
        )?;
        register(project, db, &target, id, rev, "active")?;
    }
    Ok(created)
}
