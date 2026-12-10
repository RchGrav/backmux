//! Unit tests for `sandbox::unix_sock` (long socket paths, symlink defense,
//! short `bmpx.*` socket pointer validation, and cleanup).

use std::os::unix::fs::symlink;

use rand::rngs::OsRng;
use rand::RngCore;

use super::*;

#[test]
fn binds_and_connects_over_120_byte_path_and_refuses_symlink() {
    let mut r = [0u8; 8];
    OsRng.fill_bytes(&mut r);
    let base = std::env::temp_dir().join(format!(
        "bm-long-unix-{}-{:016x}",
        std::process::id(),
        u64::from_le_bytes(r)
    ));
    let deep = base
        .join("aaaaaaaaaaaaaaaaaaaaaaaaaaaa")
        .join("bbbbbbbbbbbbbbbbbbbbbbbbbbbb")
        .join("cccccccccccccccccccccccccccc")
        .join("dddddddddddddddddddddddddddd");
    fs::create_dir_all(&deep).unwrap();
    let sock = deep.join("proxy.sock");
    assert!(
        sock.as_os_str().len() > 120,
        "path len={}",
        sock.as_os_str().len()
    );

    let listener = bind_unix_0600(&sock).unwrap();
    let _conn = connect_unix_nofollow(&sock).unwrap();

    let sym = deep.join("sym.sock");
    symlink(&sock, &sym).unwrap();
    assert!(
        connect_unix_nofollow(&sym).is_err(),
        "symlink target must be refused"
    );

    close_and_cleanup_unix_listener(listener);
    let _ = fs::remove_dir_all(&base);
}

#[test]
fn short_sock_pointer_verifies_dir_mode_owner_and_dev_ino() {
    let mut r = [0u8; 8];
    OsRng.fill_bytes(&mut r);
    let dir = std::env::temp_dir().join(format!(
        "bmpx.{}.{:016x}",
        std::process::id(),
        u64::from_le_bytes(r)
    ));
    fs::create_dir_all(&dir).unwrap();
    fs::set_permissions(&dir, fs::Permissions::from_mode(0o700)).unwrap();
    let sock = dir.join("s");
    let _listener = UnixListener::bind(&sock).unwrap();
    let st = lstat_path(&sock).unwrap();

    let payload = format_sock_pointer(&sock, st.st_dev as u64, st.st_ino as u64);
    let (parsed, dev, ino) = parse_sock_pointer(&payload).unwrap();
    assert_eq!(parsed, sock);
    assert_eq!(dev, st.st_dev as u64);
    assert_eq!(ino, st.st_ino as u64);

    verify_short_sock_dir_and_target(&dir, &sock, dev, ino).unwrap();
    assert!(verify_short_sock_dir_and_target(&dir, &sock, dev, ino ^ 1).is_err());
    assert!(verify_short_sock_dir_and_target(&dir, &sock, dev ^ 1, ino).is_err());

    fs::set_permissions(&dir, fs::Permissions::from_mode(0o755)).unwrap();
    assert!(verify_short_sock_dir_and_target(&dir, &sock, dev, ino).is_err());

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn cleanup_short_sock_pointer_leaves_zero_bmpx_dirs() {
    let mut r = [0u8; 8];
    OsRng.fill_bytes(&mut r);
    let root = std::env::temp_dir().join(format!(
        "bm-bmpx-gc-{}-{:016x}",
        std::process::id(),
        u64::from_le_bytes(r)
    ));
    let user_tmp = root.join("utmp");
    let sb_dir = root.join("sb");
    fs::create_dir_all(&user_tmp).unwrap();
    fs::create_dir_all(sb_dir.join("bridge")).unwrap();

    let count_bmpx = || -> usize {
        fs::read_dir(&user_tmp)
            .unwrap()
            .filter_map(|e| e.ok())
            .filter(|e| e.file_name().to_str().is_some_and(|n| n.starts_with("bmpx.")))
            .count()
    };
    assert_eq!(count_bmpx(), 0);

    for (name, ptr) in [
        ("bmpx.proxy1", sb_dir.join("bridge").join("proxy.sock")),
        ("bmpx.ctl001", sb_dir.join("ctl.sock")),
    ] {
        let d = user_tmp.join(name);
        fs::create_dir_all(&d).unwrap();
        fs::set_permissions(&d, fs::Permissions::from_mode(0o700)).unwrap();
        let s = d.join("s");
        let _l = UnixListener::bind(&s).unwrap();
        let st = lstat_path(&s).unwrap();
        fs::write(&ptr, format_sock_pointer(&s, st.st_dev as u64, st.st_ino as u64)).unwrap();
    }
    assert_eq!(count_bmpx(), 2);

    cleanup_short_sock_pointer_file(&sb_dir.join("bridge").join("proxy.sock"));
    cleanup_short_sock_pointer_file(&sb_dir.join("ctl.sock"));
    assert_eq!(
        count_bmpx(),
        0,
        "expected 0 leftover bmpx.* dirs after cleanup"
    );

    let _ = fs::remove_dir_all(&root);
}
