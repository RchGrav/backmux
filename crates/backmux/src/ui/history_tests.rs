use super::*;
use std::sync::Barrier;
use tempfile::tempdir;

const LIMIT: usize = MAX_HISTORY_BYTES;

#[test]
fn retain_recent_complete_entries_by_encoded_bytes() {
    let tmp = tempdir().unwrap();
    let dir = tmp.path();
    // Each tab uses two bytes on disk. The two newest prompts, including
    // quotes and line terminators, occupy exactly the available space.
    let escaped = "\t".repeat((LIMIT - 12) / 2) + "x";
    save_folder_history(dir, dir, &["old".into(), escaped.clone(), "newer".into()]).unwrap();
    let path = history_path(dir, dir);
    assert_eq!(fs::metadata(path).unwrap().len() as usize, LIMIT);
    let history = load_folder_history(dir, dir);
    assert_eq!(history.len(), 2);
    assert!(history[0] == escaped);
    assert_eq!(history[1], "newer");
}

#[test]
fn oversized_prompt_does_not_displace_other_history() {
    let tmp = tempdir().unwrap();
    let dir = tmp.path();
    let large = "x".repeat(LIMIT);
    save_folder_history(dir, dir, &["keep".into(), large, "newer".into()]).unwrap();
    let bytes = fs::metadata(history_path(dir, dir)).unwrap().len();
    assert!(bytes <= LIMIT as u64, "wrote {bytes} bytes");
    assert_eq!(load_folder_history(dir, dir), ["keep", "newer"]);
}

#[test]
fn recover_legacy_history_across_utf8_boundaries() {
    let tmp = tempdir().unwrap();
    let dir = tmp.path();
    let path = history_path(dir, dir);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    // The former byte limit falls in the middle of a four-byte scalar.
    let bytes = format!("\"{}🐝\"\n\"newest\"\n", "x".repeat(LIMIT - 2));
    fs::write(&path, bytes).unwrap();
    assert_eq!(load_folder_history(dir, dir), ["newest"]);
    save_folder_history(dir, dir, &["next".into()]).unwrap();
    assert_eq!(load_folder_history(dir, dir), ["newest", "next"]);
}

#[test]
fn concurrent_submissions_merge_and_keep_only_adjacent_duplicates_out() {
    let tmp = tempdir().unwrap();
    let dir = tmp.path();
    save_folder_history(dir, dir, &["first".into()]).unwrap();
    let workers = 8;
    let barrier = Barrier::new(workers);
    std::thread::scope(|scope| {
        for n in 0..workers {
            let start = &barrier;
            scope.spawn(move || {
                let s = format!("typed {n}");
                start.wait();
                save_folder_history(dir, dir, &[s.clone(), s]).unwrap();
            });
        }
    });
    let entries = load_folder_history(dir, dir);
    assert_eq!(entries.len(), workers + 1);
    assert_eq!(entries[0], "first");
    for n in 0..workers {
        assert!(entries.contains(&format!("typed {n}")));
    }
    let last = entries.last().unwrap();
    save_folder_history(dir, dir, &[format!("\x1b[31m{last}"), "first".into()]).unwrap();
    let history = load_folder_history(dir, dir);
    assert_eq!(history.len(), workers + 2);
    assert!(history.starts_with(&entries));
    assert_eq!(history.last().unwrap(), "first");
}

#[test]
fn unreadable_history_is_not_replaced_on_submission() {
    let tmp = tempdir().unwrap();
    let dir = tmp.path();
    let path = history_path(dir, dir);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    let bytes = b"\"valid\"\n\"\xff\"\n";
    fs::write(&path, bytes).unwrap();
    assert_eq!(load_folder_history(dir, dir), ["valid"]);
    assert!(save_folder_history(dir, dir, &["next".into()]).is_err());
    assert_eq!(fs::read(&path).unwrap(), bytes);
}

#[test]
fn recover_recent_utf8_record_when_several_valid_lines_exceed_the_limit() {
    let tmp = tempdir().unwrap();
    let dir = tmp.path();
    let path = history_path(dir, dir);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    let first = "x".repeat(LIMIT / 2 - 3);
    let recent = "y".repeat(LIMIT / 2 - 2) + "🐝";
    fs::write(&path, format!("\"{first}\"\n\"{recent}\"\n\"latest\"\n")).unwrap();
    let history = load_folder_history(dir, dir);
    assert_eq!(history.len(), 2);
    assert!(history[0] == recent);
    assert_eq!(history[1], "latest");
    save_folder_history(dir, dir, &["latest".into()]).unwrap();
    assert!(fs::metadata(path).unwrap().len() <= LIMIT as u64);
    assert!(load_folder_history(dir, dir) == history);
}

#[test]
fn lock_is_private_and_refuses_symlinks() {
    let tmp = tempdir().unwrap();
    let dir = tmp.path();
    save_folder_history(dir, dir, &["old".into()]).unwrap();
    let lock = history_path(dir, dir).with_extension("lock");
    assert_eq!(
        fs::metadata(&lock).unwrap().permissions().mode() & 0o777,
        0o600
    );
    fs::remove_file(&lock).unwrap();
    std::os::unix::fs::symlink(history_path(dir, dir), &lock).unwrap();
    assert!(save_folder_history(dir, dir, &["ignored".into()]).is_err());
    assert_eq!(load_folder_history(dir, dir), ["old"]);
}
