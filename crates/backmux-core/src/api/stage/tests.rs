use super::*;
use std::os::unix::fs::symlink;

const ID: &str = "abc123def456";

fn project() -> (tempfile::TempDir, PathBuf, PathBuf) {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().canonicalize().unwrap();
    let store = root.join("store");
    let project = root.join("project");
    fs::create_dir(&store).unwrap();
    fs::create_dir(&project).unwrap();
    fs::create_dir(project.join(".git")).unwrap();
    fs::write(project.join("file"), "original").unwrap();
    (tmp, store, project)
}

#[test]
fn broker_lock_and_source_identity_survive_reopen() {
    let (_tmp, store, root) = project();
    let alias = store.parent().unwrap().join("alias");
    symlink(&root, &alias).unwrap();
    let (dir, lease) = Stage::prepare(&store, ID, &alias).unwrap();
    assert!(Stage::open(&store, ID).is_err());
    assert!(Stage::prepare(&store, ID, &root).is_err());
    drop(lease);
    let (again, lease) = Stage::prepare(&store, ID, &root).unwrap();
    assert_eq!(dir, again);
    drop(lease);
    fs::write(root.join("file"), "external").unwrap();
    assert!(Stage::prepare(&store, ID, &root).is_err());
    let stage = Stage::open(&store, ID).unwrap();
    assert!(stage.lock_source(true).is_err());
    stage.discard().unwrap();
    assert_eq!(fs::read(root.join("file")).unwrap(), b"external");
}

#[test]
fn reject_nested_stores_invalid_ids_and_linked_metadata() {
    let (_tmp, store, root) = project();
    assert!(Stage::prepare(&store, "../other", &root).is_err());
    assert!(Stage::prepare(&store, ID, &store).is_err());
    assert!(Stage::prepare(&store, ID, store.parent().unwrap()).is_err());
    fs::remove_dir(root.join(".git")).unwrap();
    fs::write(root.join(".git"), "gitdir: /elsewhere").unwrap();
    assert!(Stage::prepare(&store, ID, &root).is_err());
    assert!(!store.join("history").exists());
}

#[test]
fn discard_does_not_follow_directory_links() {
    let (_tmp, store, root) = project();
    let (dir, lease) = Stage::prepare(&store, ID, &root).unwrap();
    drop(lease);
    symlink(&root, dir.join("external")).unwrap();
    let before = root.metadata().unwrap().mode();
    let stage = Stage::open(&store, ID).unwrap();
    #[cfg(target_os = "linux")]
    assert!(stage.review().is_err());
    stage.discard().unwrap();
    assert_eq!(root.metadata().unwrap().mode(), before);
    assert!(root.join("file").exists());
}

#[cfg(target_os = "macos")]
#[test]
fn clone_edits_need_a_matching_review() {
    let (_tmp, store, root) = project();
    let (dir, lease) = Stage::prepare(&store, ID, &root).unwrap();
    fs::write(dir.join("view/file"), "private").unwrap();
    assert_eq!(fs::read(root.join("file")).unwrap(), b"original");
    drop(lease);
    let stage = Stage::open(&store, ID).unwrap();
    let _project = stage.lock_source(true).unwrap();
    let info = stage.preview(Path::new("file")).unwrap();
    assert!(stage.prepare_apply("stale").is_err());
    stage
        .prepare_apply(&info.revision)
        .unwrap()
        .apply()
        .unwrap();
    assert_eq!(fs::read(root.join("file")).unwrap(), b"private");
}
