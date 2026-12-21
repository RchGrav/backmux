//! Unit tests for post-crash Lost session discovery, crash_map.json rotation,
//! slot math, batch recall selection, and sudo re-elevation guidance.
use super::*;
use serde_json::json;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;

fn temp_store(tag: &str) -> PathBuf {
    let p = std::env::temp_dir().join(format!("bm60_rec_{}_{}_{}", tag, std::process::id(), std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
    fs::create_dir_all(p.join("runs")).unwrap();
    p
}

fn write_record(dir: &Path, id: &str, name: &str, sudo: bool, console: bool, cwd: &str, argv: &[&str]) {
    let mut obj = json!({
        "id": id,
        "name": name,
        "boot_id": "boot-1",
        "working": cwd,
        "argv": argv,
        "invoked_via_sudo": sudo,
    });
    if console {
        obj["console_sock"] = json!(format!("/tmp/{id}.sock"));
        obj["size_cols"] = json!(120);
        obj["size_rows"] = json!(40);
    }
    fs::write(dir.join(format!("{id}.json")), obj.to_string()).unwrap();
}

#[test]
fn slot_math_and_labels_match_mux_map() {
    assert_eq!(slot_from_zws(0, 0, 0), 0); // 1A -> (0, 0)
    assert_eq!(slot_from_zws(0, 0, 1), 1); // 1B -> (0, 1)
    assert_eq!(slot_from_zws(0, 0, 2), 18); // 1C -> (1, 0)
    assert_eq!(slot_from_zws(0, 1, 0), 2); // 2A -> (0, 2)
    assert_eq!(slot_from_zws(1, 0, 0), 6); // Z2:1A -> (0, 6)
    assert_eq!(format_slot_label(0, 0, 0), "1A");
    assert_eq!(format_slot_label(0, 0, 1), "1B");
    assert_eq!(format_slot_label(2, 3, 2), "Z3:4C");
    assert_eq!(slot_from_zws(9, 0, 0), -1);
}

#[test]
fn crash_map_rotates_prior_boot_and_sets_0600() {
    let store = temp_store("rotate");
    let mut rec = BmRecovery::new(store.clone(), None);
    rec.set_boot_override("boot-1");
    rec.save_map(vec![
        CrashSlot { id: "a00000000001".into(), name: "alpha".into(), zone: 0, window: 0, subquad: 0, wide: false },
        CrashSlot { id: "b00000000002".into(), name: "beta".into(), zone: 0, window: 0, subquad: 1, wide: true },
    ]);
    let mode = fs::metadata(store.join("crash_map.json")).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode, 0o600);

    // Reboot: saving empty/new boot-2 layout MUST rotate boot-1 slots into prior_slots.
    rec.set_boot_override("boot-2");
    rec.save_map(vec![CrashSlot { id: "c00000000003".into(), name: "fresh".into(), zone: 0, window: 0, subquad: 0, wide: false }]);
    let m = load_crash_map(&store.join("crash_map.json"));
    assert_eq!(m.boot_id, "boot-2");
    assert_eq!(m.prior_boot_id, "boot-1");
    assert_eq!(m.prior_slots.len(), 2);
    assert_eq!(m.prior_slots[1].subquad, 1);
    assert!(m.prior_slots[1].wide);
    let _ = fs::remove_dir_all(store);
}

#[test]
fn scan_sorts_matches_slots_handles_sudo_and_dismiss() {
    let store = temp_store("scan");
    let sys = temp_store("sys");
    let mut rec = BmRecovery::new(store.clone(), Some(sys.clone()));
    rec.set_boot_override("boot-1");
    rec.save_map(vec![
        CrashSlot { id: "111111111111".into(), name: "alpha".into(), zone: 0, window: 0, subquad: 0, wide: false },
        CrashSlot { id: "222222222222".into(), name: "beta".into(), zone: 0, window: 0, subquad: 1, wide: false },
    ]);

    write_record(&store, "111111111111", "alpha", false, true, "/work/a", &["/bin/sh"]);
    write_record(&store, "222222222222", "beta", false, true, "/work/b", &["agy"]);
    write_record(&store, "333333333333", "sudo_svc", true, false, "/etc", &["nginx"]);
    write_record(&sys.join("runs"), "444444444444", "sys_daemon", false, false, "/", &["sshd"]);
    // Exited record must NOT appear as Lost.
    fs::write(
        store.join("555555555555.json"),
        json!({"id": "555555555555", "name": "done", "boot_id": "boot-1", "exit_code": 0}).to_string(),
    )
    .unwrap();

    rec.set_boot_override("boot-2");
    rec.scan();
    assert!(rec.should_auto_open());
    assert_eq!(rec.items.len(), 4);
    assert_eq!(rec.items[0].name, "alpha");
    assert_eq!(rec.items[0].slot_label, "1A");
    assert_ne!(rec.items[0].flags & REC_SELECTED, 0);
    assert_eq!(rec.items[1].name, "beta");
    assert_eq!(rec.items[1].slot_label, "1B");
    assert_ne!(rec.items[2].flags & REC_SUDO, 0);
    assert_eq!(rec.items[2].flags & REC_SELECTED, 0);
    assert_ne!(rec.items[3].flags & REC_SUDO, 0);

    // Recover all user-scoped returns ACT_RECOVER_ALL_USER and surfaces sudo hint ID.
    let (act, sid) = rec.handle_key(b"a");
    assert_eq!(act, ACT_RECOVER_ALL_USER);
    assert!(sid.is_some());

    // Dismiss persists across rescans for boot-2, re-opens on boot-3.
    let (dact, _) = rec.handle_key(b"d");
    assert_eq!(dact, ACT_DISMISS);
    rec.scan();
    assert!(!rec.should_auto_open());
    rec.set_boot_override("boot-3");
    rec.scan();
    assert!(rec.should_auto_open());

    let _ = fs::remove_dir_all(store);
    let _ = fs::remove_dir_all(sys);
}

#[test]
fn enter_on_sudo_only_never_launches_unprivileged() {
    let store = temp_store("sudo_only");
    write_record(&store, "999999999999", "root_job", true, false, "/", &["tail", "-f"]);
    let mut rec = BmRecovery::new(store.clone(), None);
    rec.set_boot_override("boot-2");
    rec.scan();
    assert_eq!(rec.items.len(), 1);
    let (act, sid) = rec.handle_key(b"\r");
    assert_eq!(act, ACT_SUDO_HINT);
    assert_eq!(sid.as_deref(), Some("999999999999"));
    let _ = fs::remove_dir_all(store);
}
