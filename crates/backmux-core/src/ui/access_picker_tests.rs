use super::*;

fn scratch_home() -> PathBuf {
    let dir = std::env::temp_dir().join(format!("bx-access-{}-{}", std::process::id(), rand_suffix()));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn rand_suffix() -> u64 {
    use crate::AtomicU64;
    use std::sync::atomic::Ordering;
    static N: AtomicU64 = AtomicU64::new(0);
    N.fetch_add(1, Ordering::Relaxed)
}

fn policy(home: &Path, name: &str, text: &str) {
    use std::io::Write;
    use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
    let dir = home.join(".config/backmux/policies");
    std::fs::DirBuilder::new().recursive(true).mode(0o700).create(&dir).unwrap();
    std::fs::OpenOptions::new().write(true).create(true).truncate(true).mode(0o600)
        .open(dir.join(name)).unwrap().write_all(text.as_bytes()).unwrap();
}

fn picker(home: &Path) -> AccessPicker {
    AccessPicker::new("claude", "Claude Code", Path::new("/work"), load_roles(home), Vec::new())
}

#[test]
fn builtin_roles_come_first_in_order() {
    let home = scratch_home();
    let names: Vec<String> = load_roles(&home).into_iter().map(|r| r.name).collect();
    assert_eq!(names, ["default", "open-network", "system"]);
    let _ = std::fs::remove_dir_all(&home);
}

#[test]
fn a_policy_file_is_listed_after_the_builtin_roles() {
    let home = scratch_home();
    policy(&home, "review.txt", "sandbox on\npermission edit deny\n");
    let roles = load_roles(&home);
    let review = roles.iter().find(|r| r.name == "review").expect("review role");
    assert!(review.cannot.iter().any(|c| c.contains("edit")), "{:?}", review.cannot);
    assert_eq!(roles.last().unwrap().name, "review");
    let _ = std::fs::remove_dir_all(&home);
}

#[test]
fn enter_starts_the_selected_role_and_esc_cancels() {
    let home = scratch_home();
    let mut p = picker(&home);
    assert_eq!(
        p.handle_key(KeyCode::Enter, &home),
        AccessAction::Start {
            policy: "default".into(),
            folders: vec![],
            save_default: false,
        }
    );
    p.handle_key(KeyCode::Down, &home);
    p.handle_key(KeyCode::Down, &home);
    p.handle_key(KeyCode::Down, &home);
    assert_eq!(p.selected().unwrap().name, "system");
    assert_eq!(
        p.handle_key(KeyCode::Char('d'), &home),
        AccessAction::Start {
            policy: "system".into(),
            folders: vec![],
            save_default: true,
        }
    );
    assert_eq!(p.handle_key(KeyCode::Esc, &home), AccessAction::Cancel);
    let _ = std::fs::remove_dir_all(&home);
}

#[test]
fn f_adds_an_existing_folder_and_x_removes_it() {
    let home = scratch_home();
    let extra = home.join("extra");
    std::fs::create_dir_all(&extra).unwrap();
    let mut p = picker(&home);
    p.handle_key(KeyCode::Char('f'), &home);
    for c in "~/extra".chars() {
        p.handle_key(KeyCode::Char(c), &home);
    }
    p.handle_key(KeyCode::Enter, &home);
    let want = extra.canonicalize().unwrap().to_string_lossy().into_owned();
    assert!(matches!(p.handle_key(KeyCode::Enter, &home), AccessAction::Start { folders, .. } if folders == vec![want.clone()]));
    // At a narrow width the added folder keeps the end of its path.
    let shown: Vec<String> = p.render_lines(30).iter().map(ToString::to_string).collect();
    let added = shown.iter().find(|l| l.contains("(added)")).expect("added folder line");
    assert!(added.ends_with("/extra (added)") && added.chars().count() <= 30, "{added:?}");
    p.handle_key(KeyCode::Char('x'), &home);
    assert!(matches!(p.handle_key(KeyCode::Enter, &home), AccessAction::Start { folders, .. } if folders.is_empty()));
    let _ = std::fs::remove_dir_all(&home);
}

#[test]
fn a_missing_folder_is_refused_and_typing_continues() {
    let home = scratch_home();
    let mut p = picker(&home);
    p.handle_key(KeyCode::Char('f'), &home);
    for c in "/no/such/folder".chars() {
        p.handle_key(KeyCode::Char(c), &home);
    }
    assert_eq!(p.handle_key(KeyCode::Enter, &home), AccessAction::Stay);
    let text: String = p.render_lines(80).iter().map(|l| l.to_string() + "\n").collect();
    assert!(text.contains("Add folder: /no/such/folder"), "{text}");
    assert!(text.contains("/no/such/folder:"), "{text}");
    p.handle_key(KeyCode::Esc, &home);
    assert!(matches!(p.handle_key(KeyCode::Enter, &home), AccessAction::Start { folders, .. } if folders.is_empty()));
    let _ = std::fs::remove_dir_all(&home);
}

#[test]
fn the_screen_fits_80_columns_and_help_lists_limits() {
    let home = scratch_home();
    let mut p = picker(&home);
    let lines = p.render_lines(80);
    let text: String = lines.iter().map(|l| l.to_string() + "\n").collect();
    for want in ["Agent access for Claude Code", "default", "open-network", "system", "? Role details"] {
        assert!(text.contains(want), "missing {want}: {text}");
    }
    assert!(lines.iter().all(|l| l.width() <= 80));
    p.handle_key(KeyCode::Char('?'), &home);
    let help: String = p.render_lines(80).iter().map(|l| l.to_string() + "\n").collect();
    assert!(help.contains("cannot: reach sites that are not on the allow list"), "{help}");
    let _ = std::fs::remove_dir_all(&home);
}

#[test]
fn the_role_shows_the_launch_policy_even_when_it_overrides_a_builtin() {
    let home = tempfile::tempdir().unwrap();
    policy(home.path(), "default.txt", "permission edit deny\n");
    policy(home.path(), "system.txt", "sandbox on\nnetwork default\n");

    let role = load_role(home.path(), "default").unwrap();
    assert!(!role.sandboxed);
    assert!(role.label.contains("No sandbox"), "{role:?}");
    assert!(role.cannot.iter().any(|s| s.contains("edit")));
    let system = load_role(home.path(), "system").unwrap();
    assert!(system.sandboxed);
    assert!(system.label.contains("Sandbox"), "{system:?}");

    policy(home.path(), "default.txt", "sandbox unknown\n");
    assert!(load_role(home.path(), "default").is_err());
}
