use super::*;
use std::{os::unix::fs::PermissionsExt, process::Command};

fn git(repo: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .arg("-C")
        .arg(repo)
        .args(args)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).unwrap().trim().into()
}

fn repository(path: &Path) {
    fs::create_dir(path).unwrap();
    git(path, &["init", "--initial-branch=dev"]);
    git(path, &["config", "user.name", "Workspace Test"]);
    git(path, &["config", "user.email", "test@example.invalid"]);
    fs::write(path.join("source.txt"), "source\n").unwrap();
    git(path, &["add", "source.txt"]);
    git(path, &["commit", "-m", "initial"]);
    // Invalid origin proves provisioning has no network dependency.
    git(
        path,
        &[
            "remote",
            "add",
            "origin",
            "https://invalid.invalid/no-network",
        ],
    );
}

#[test]
fn local_worktrees_couple_repositories_reuse_changes_and_register_arbitrary_paths() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().canonicalize().unwrap();
    fs::set_permissions(&root, fs::Permissions::from_mode(0o700)).unwrap();
    let repo = root.join("primary");
    let companion = root.join("companion");
    repository(&repo);
    repository(&companion);
    let project = Project::resolve(&repo).unwrap();
    let tasks = root.join("tasks");
    fs::create_dir(&tasks).unwrap();
    fs::set_permissions(&tasks, fs::Permissions::from_mode(0o700)).unwrap();
    let db = tasks.join(format!("{}.sqlite", project.scope));
    {
        let j = open(&db, true).unwrap();
        j.write_ticket(
            true,
            &json!({"title":"Coupled local change"}),
            &json!({"id":"test"}),
            true,
        )
        .unwrap();
    }
    fs::write(repo.join("WORKFLOW.md"), format!(
        "---\ntracker:\n  kind: backmux\nworkspace:\n  strategy: git-worktree\n  local_only: true\n  integration_ref: dev\n  companions:\n    - name: libth\n      repo: {}\n      integration_ref: dev\n      path: crates/libth\n---\nImplement locally.\n", companion.display()
    )).unwrap();
    let flow = workflow::load(&repo, &repo, &json!({})).unwrap();
    let path = root.join("arbitrary-ticket-checkout");
    assert!(prepare_for_flow(&project, &path, &db, 1, 0, &flow).unwrap());
    assert_eq!(
        fs::read_to_string(path.join("source.txt")).unwrap(),
        "source\n"
    );
    assert_eq!(
        fs::read_to_string(path.join("crates/libth/source.txt")).unwrap(),
        "source\n"
    );
    assert_eq!(journal(&tasks, &path), Some(db.clone()));
    assert_eq!(
        journal(&tasks, &path.join("crates/libth")),
        Some(db.clone())
    );
    fs::write(path.join("source.txt"), "unpublished\n").unwrap();
    let key = validate(&db, &path).unwrap();
    assert!(!prepare_for_flow(&project, &path, &db, 1, 1, &flow).unwrap());
    assert_eq!(validate(&db, &path).unwrap(), key);
    assert_eq!(
        fs::read_to_string(path.join("source.txt")).unwrap(),
        "unpublished\n"
    );
    assert!(retain(&path));
    assert_eq!(git(&repo, &["branch", "--show-current"]), "dev");
    assert_eq!(git(&companion, &["branch", "--show-current"]), "dev");
    assert!(
        flow.render_issue(json!({"title":"local"}), 0).unwrap()["prompt"]
            .as_str()
            .unwrap()
            .starts_with("Local-only task:")
    );
}

#[test]
fn worktree_provisioning_rejects_unrelated_existing_checkout() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().canonicalize().unwrap();
    let repo = root.join("primary");
    let other = root.join("other");
    repository(&repo);
    repository(&other);
    let project = Project::resolve(&repo).unwrap();
    let settings: Settings =
        serde_json::from_value(json!({"strategy":"git-worktree","integration_ref":"dev"})).unwrap();
    assert!(git_worktree::prepare(
        &project,
        &other,
        &root.join("unused.sqlite"),
        1,
        0,
        &settings
    )
    .is_err());
    assert_eq!(git(&other, &["branch", "--show-current"]), "dev");
    assert!(!root.join("unused.sqlite").exists());
}

#[test]
fn local_only_rejects_hooks_remote_workers_and_unsafe_companions() {
    let worker = workflow::Worker::default();
    let hooks = workflow::Hooks::default();
    let local: Settings = serde_json::from_value(json!({"local_only":true})).unwrap();
    assert!(local
        .validate(
            &workflow::Hooks {
                after_create: Some("git clone example".into()),
                ..Default::default()
            },
            &worker,
            &[]
        )
        .is_err());
    assert!(local
        .validate(
            &hooks,
            &workflow::Worker {
                ssh_hosts: vec!["remote".into()],
                ..Default::default()
            },
            &[]
        )
        .is_err());
    for path in ["../outside", "/outside", ".git/config", "crates/../outside"] {
        let settings: Settings = serde_json::from_value(json!({"strategy":"git-worktree", "integration_ref":"dev", "companions":[{"name":"libth","repo":"/tmp","integration_ref":"dev","path":path}]})).unwrap();
        assert!(settings.validate(&hooks, &worker, &[]).is_err());
    }
}
