//! Per-attempt source deltas include commits made during the attempt while
//! excluding preexisting edits. Git I/O must run outside journal transactions.
use serde::{Deserialize, Serialize};
use std::{path::Path, process::Command};

#[derive(Clone, Debug, Deserialize, Serialize)]
pub(super) struct Baseline {
    pub head: String,
    pub tree: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Delta {
    pub added: i64,
    pub removed: i64,
}

fn git(workspace: &Path, args: &[&str], index: Option<&Path>) -> Option<Vec<u8>> {
    let mut command = Command::new("git");
    command
        .args([
            "-c",
            "core.hooksPath=/dev/null",
            "-c",
            "protocol.allow=never",
            "-C",
        ])
        .arg(workspace)
        .args(args)
        .env("GIT_OPTIONAL_LOCKS", "0")
        .env("GIT_TERMINAL_PROMPT", "0");
    if let Some(index) = index {
        command.env("GIT_INDEX_FILE", index);
    } else {
        command.env_remove("GIT_INDEX_FILE");
    }
    let output = command.output().ok()?;
    output.status.success().then_some(output.stdout)
}

fn oid(bytes: Vec<u8>) -> Option<String> {
    let text = String::from_utf8(bytes).ok()?.trim().to_owned();
    ((text.len() == 40 || text.len() == 64) && text.bytes().all(|b| b.is_ascii_hexdigit()))
        .then_some(text)
}

/// Capture a working-tree snapshot without changing the user's index or refs.
/// The immutable tree is an ordinary local Git object, not a commit or stash.
/// Ignored files and companion/submodule contents are outside this repository's
/// LOC metric. Binary changes have no line count. Sparse worktrees are unknown.
pub(super) fn capture(workspace: &Path) -> Option<Baseline> {
    if !workspace.is_absolute() || !workspace.is_dir() {
        return None;
    }
    if git(
        workspace,
        &["config", "--bool", "core.sparseCheckout"],
        None,
    )
    .is_some_and(|v| v == b"true\n")
    {
        return None;
    }
    let head = oid(git(workspace, &["rev-parse", "--verify", "HEAD"], None)?)?;
    let temporary = tempfile::tempdir().ok()?;
    let index = temporary.path().join("attempt-index");
    git(workspace, &["read-tree", &head], Some(&index))?;
    git(workspace, &["add", "--all", "--", "."], Some(&index))?;
    let tree = oid(git(workspace, &["write-tree"], Some(&index))?)?;
    Some(Baseline { head, tree })
}

/// None means unavailable, including a missing baseline object. Zero is a
/// measured empty delta and must not be replaced with a guessed session total.
pub(super) fn measure(workspace: &Path, baseline: &Baseline) -> Option<Delta> {
    let current = capture(workspace)?;
    // Validate persisted metadata before passing it as a revision argument.
    let tree = oid(baseline.tree.as_bytes().to_vec())?;
    let raw = git(
        workspace,
        &[
            "diff",
            "--no-ext-diff",
            "--no-textconv",
            "--no-renames",
            "--ignore-submodules=all",
            "--numstat",
            "-z",
            &tree,
            &current.tree,
            "--",
        ],
        None,
    )?;
    let mut delta = Delta {
        added: 0,
        removed: 0,
    };
    for record in raw.split(|byte| *byte == 0).filter(|row| !row.is_empty()) {
        let mut columns = record.splitn(3, |byte| *byte == b'\t');
        let added = columns.next()?;
        let removed = columns.next()?;
        columns.next()?;
        if added == b"-" && removed == b"-" {
            continue;
        }
        let added: i64 = std::str::from_utf8(added).ok()?.parse().ok()?;
        let removed: i64 = std::str::from_utf8(removed).ok()?.parse().ok()?;
        if added < 0 || removed < 0 {
            return None;
        }
        delta.added = delta.added.checked_add(added)?;
        delta.removed = delta.removed.checked_add(removed)?;
    }
    Some(delta)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn run(repo: &Path, args: &[&str]) -> Vec<u8> {
        git(repo, args, None).unwrap_or_else(|| panic!("Git failed: {args:?}"))
    }

    #[test]
    fn snapshots_count_committed_and_dirty_changes_without_attributing_prior_dirt() {
        let temporary = tempfile::tempdir().unwrap();
        let repo = temporary.path().canonicalize().unwrap();
        run(&repo, &["init", "--initial-branch=dev"]);
        run(&repo, &["config", "user.name", "LOC test"]);
        run(&repo, &["config", "user.email", "test@example.invalid"]);
        fs::write(repo.join("source"), "alpha\n").unwrap();
        run(&repo, &["add", "source"]);
        run(&repo, &["commit", "-m", "initial"]);
        fs::write(repo.join("source"), "alpha\nprior\n").unwrap();
        fs::write(repo.join("existing-untracked"), "earlier\n").unwrap();
        let status = run(&repo, &["status", "--porcelain", "-z"]);
        let index = fs::read(repo.join(".git/index")).unwrap();
        let baseline = capture(&repo).unwrap();
        assert_eq!(run(&repo, &["status", "--porcelain", "-z"]), status);
        assert_eq!(fs::read(repo.join(".git/index")).unwrap(), index);
        assert_eq!(
            measure(&repo, &baseline),
            Some(Delta {
                added: 0,
                removed: 0
            })
        );

        fs::write(repo.join("source"), "alpha\nprior\ncommitted\n").unwrap();
        run(&repo, &["add", "--all"]);
        run(&repo, &["commit", "-m", "during attempt"]);
        fs::write(repo.join("source"), "prior\ncommitted\ndirty\n").unwrap();
        fs::write(repo.join("new-untracked\nfilename"), "new\n").unwrap();
        fs::write(repo.join("staged"), "staged\n").unwrap();
        run(&repo, &["add", "staged"]);
        let final_index = fs::read(repo.join(".git/index")).unwrap();
        assert_ne!(
            oid(run(&repo, &["rev-parse", "HEAD"])).unwrap(),
            baseline.head
        );
        assert_eq!(
            measure(&repo, &baseline),
            Some(Delta {
                added: 4,
                removed: 1
            })
        );
        assert_eq!(fs::read(repo.join(".git/index")).unwrap(), final_index);
        let next = capture(&repo).unwrap();
        assert_eq!(
            measure(&repo, &next),
            Some(Delta {
                added: 0,
                removed: 0
            })
        );
    }

    #[test]
    fn missing_git_or_baseline_is_unknown_not_zero() {
        let temporary = tempfile::tempdir().unwrap();
        assert!(capture(temporary.path()).is_none());
        assert!(capture(Path::new("relative")).is_none());
        let invalid = Baseline {
            head: "unknown".into(),
            tree: "--help".into(),
        };
        assert!(measure(temporary.path(), &invalid).is_none());
    }
}
