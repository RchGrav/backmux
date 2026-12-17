//! Unit tests for `crate::acp::policy`.

use std::fs;
use std::os::unix::fs::{symlink, PermissionsExt};
use std::path::PathBuf;
use std::sync::atomic::Ordering;
use crate::AtomicU64;

use crate::acp::policy::{
    default_policy, ensure_default_policy, list_policy_names, load_policy, parse_policy_text,
    policies_dir, validate_policy_name, BrokerPolicy, PermissionDecision, ToolKind,
    ALL_TOOL_KINDS,
};

static COUNTER: AtomicU64 = AtomicU64::new(1);

fn temp_home(tag: &str) -> PathBuf {
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("bm-policy-{tag}-{}-{n}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn validates_policy_names() {
    assert!(validate_policy_name("default"));
    assert!(validate_policy_name("a"));
    assert!(validate_policy_name("0pol_test-1"));
    assert!(validate_policy_name(&"a".repeat(64)));
    assert!(!validate_policy_name(&"a".repeat(65)));
    assert!(!validate_policy_name(""));
    assert!(!validate_policy_name("-bad"));
    assert!(!validate_policy_name("_bad"));
    assert!(!validate_policy_name("BadCase"));
    assert!(!validate_policy_name("../evil"));
    assert!(!validate_policy_name("a/b"));
    assert!(!validate_policy_name("a.txt"));
}

#[test]
fn parses_full_policy_and_evaluates_permissions() {
    let text = "\
# comment
skip_permissions off # inline comment
permission default deny
permission read allow
permission edit ask
permission execute allow
";
    let spec = parse_policy_text("strict", text).unwrap();
    assert_eq!(spec.skip_permissions, Some(false));
    assert_eq!(spec.permission_for(ToolKind::Read), PermissionDecision::Allow);
    assert_eq!(spec.permission_for(ToolKind::Edit), PermissionDecision::Ask);
    assert_eq!(spec.permission_for(ToolKind::Execute), PermissionDecision::Allow);
    assert_eq!(spec.permission_for(ToolKind::Delete), PermissionDecision::Deny);
    assert_eq!(spec.permission_for(ToolKind::Other), PermissionDecision::Deny);

    let bp = BrokerPolicy::Named(spec);
    assert_eq!(bp.mode_str(), "named");
    assert_eq!(bp.policy_name(), Some("strict"));
    assert_eq!(bp.evaluate(ToolKind::Fetch), PermissionDecision::Deny);
}

#[test]
fn fails_closed_on_unknown_keys_kinds_and_duplicates() {
    assert!(parse_policy_text("p", "bogus on\n").unwrap_err().contains("line 1"));
    assert!(parse_policy_text("p", "sandbox on\n").unwrap_err().contains("line 1"));
    assert!(parse_policy_text("p", "network default\n").unwrap_err().contains("line 1"));
    assert!(parse_policy_text("p", "permission bogus allow\n").unwrap_err().contains("line 1"));
    assert!(parse_policy_text("p", "permission read maybe\n").unwrap_err().contains("line 1"));
    assert!(parse_policy_text("p", "skip_permissions maybe\n").unwrap_err().contains("line 1"));
    assert!(parse_policy_text("p", "skip_permissions on extra\n").unwrap_err().contains("line 1"));
    assert!(parse_policy_text("p", "permission read allow extra\n").unwrap_err().contains("line 1"));
    assert!(
        parse_policy_text("p", "skip_permissions on\nskip_permissions off\n")
            .unwrap_err()
            .contains("duplicate 'skip_permissions'")
    );
    assert!(
        parse_policy_text("p", "permission read allow\npermission read deny\n")
            .unwrap_err()
            .contains("duplicate 'permission read'")
    );
    assert!(
        parse_policy_text("p", "permission default ask\npermission default deny\n")
            .unwrap_err()
            .contains("duplicate 'permission default'")
    );
}

#[test]
fn default_policy_fallback_ensure_no_overwrite_and_list() {
    let home = temp_home("default");

    // Missing default falls back to compiled-in default.
    let d = load_policy(&home, "default").unwrap();
    assert_eq!(d, default_policy());
    for k in ALL_TOOL_KINDS {
        assert_eq!(d.permission_for(k), PermissionDecision::Allow);
    }

    // Missing named policy errors.
    assert!(load_policy(&home, "nonexistent").is_err());

    // ensure_default_policy creates 0700 dir and 0600 default.txt.
    assert!(ensure_default_policy(&home).unwrap());
    let dir = policies_dir(&home);
    assert_eq!(fs::metadata(&dir).unwrap().permissions().mode() & 0o777, 0o700);
    let path = dir.join("default.txt");
    assert_eq!(fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600);

    // Editing default.txt is preserved by ensure_default_policy.
    fs::write(&path, "skip_permissions off\npermission execute deny\n").unwrap();
    assert!(!ensure_default_policy(&home).unwrap());
    let loaded = load_policy(&home, "default").unwrap();
    assert_eq!(loaded.permission_for(ToolKind::Execute), PermissionDecision::Deny);
    assert_eq!(loaded.permission_for(ToolKind::Read), PermissionDecision::Ask);

    // Listing sorts valid names and always includes the built-in policies.
    fs::write(dir.join("zebra.txt"), "skip_permissions off\n").unwrap();
    fs::write(dir.join("alpha.txt"), "skip_permissions on\n").unwrap();
    fs::write(dir.join("BadName.txt"), "skip_permissions on\n").unwrap();
    assert_eq!(
        list_policy_names(&home),
        vec!["alpha", "ask", "default", "system", "zebra"]
    );

    let _ = fs::remove_dir_all(&home);
}

#[test]
fn rejects_symlink_policy_file() {
    let home = temp_home("symlink");
    let dir = policies_dir(&home);
    fs::create_dir_all(&dir).unwrap();
    fs::set_permissions(&dir, fs::Permissions::from_mode(0o700)).unwrap();
    let target = home.join("real.txt");
    fs::write(&target, "skip_permissions on\n").unwrap();
    symlink(&target, dir.join("linkpol.txt")).unwrap();

    let err = load_policy(&home, "linkpol").unwrap_err();
    assert!(err.contains("symlink"), "expected symlink error, got: {err}");
    assert!(!list_policy_names(&home).contains(&"linkpol".to_string()));

    let _ = fs::remove_dir_all(&home);
}

#[test]
fn rejects_group_or_world_writable_policy_dir_and_file() {
    let home = temp_home("perms");
    let dir = policies_dir(&home);
    fs::create_dir_all(&dir).unwrap();
    let path = dir.join("open.txt");
    fs::write(&path, "skip_permissions on\n").unwrap();

    // Group-writable policy file is refused.
    fs::set_permissions(&dir, fs::Permissions::from_mode(0o700)).unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o620)).unwrap();
    let err = load_policy(&home, "open").unwrap_err();
    assert!(err.contains("group- or world-writable"), "got: {err}");

    // World-writable policy file is refused.
    fs::set_permissions(&path, fs::Permissions::from_mode(0o602)).unwrap();
    assert!(load_policy(&home, "open").unwrap_err().contains("group- or world-writable"));

    // 0600 file in 0700 dir loads cleanly.
    fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
    assert!(load_policy(&home, "open").is_ok());

    // Group-writable policies directory is refused even with 0600 file.
    fs::set_permissions(&dir, fs::Permissions::from_mode(0o720)).unwrap();
    let derr = load_policy(&home, "open").unwrap_err();
    assert!(derr.contains("group- or world-writable"), "got: {derr}");

    let _ = fs::remove_dir_all(&home);
}

#[test]
fn rejects_fifo_policy_without_blocking() {
    let home = temp_home("fifo");
    let dir = policies_dir(&home);
    fs::create_dir_all(&dir).unwrap();
    fs::set_permissions(&dir, fs::Permissions::from_mode(0o700)).unwrap();
    let fifo = dir.join("pipepol.txt");
    let cpath = std::ffi::CString::new(fifo.to_str().unwrap()).unwrap();
    assert_eq!(unsafe { libc::mkfifo(cpath.as_ptr(), 0o600) }, 0);
    let err = load_policy(&home, "pipepol").unwrap_err();
    assert!(err.contains("regular file"), "{err}");
    let _ = fs::remove_dir_all(&home);
}
