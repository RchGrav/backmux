use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use crate::AtomicU64;
use std::sync::atomic::Ordering;

use crate::acp::archive_safe::{
    extract_and_verify, extract_and_verify_with_limits, parse_tar_listing_line,
    parse_zip_listing_line, verify_extracted_tree, ArchiveKind, MAX_EXTRACTED_BYTES,
};

static ARC_SEQ: AtomicU64 = AtomicU64::new(0);

fn scratch(tag: &str) -> PathBuf {
    let seq = ARC_SEQ.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("bm-arcsafe-{tag}-{}-{seq}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn make_zip_via_python(out: &Path, script: &str) {
    let st = Command::new("python3")
        .args(["-c", script])
        .arg(out)
        .status()
        .expect("python3 available for test fixture");
    assert!(st.success(), "python3 test fixture creation failed");
}

#[test]
fn refuses_zip_with_traversal_or_symlink() {
    let tmp = scratch("zipsec");
    let dest = tmp.join("dest");
    fs::create_dir_all(&dest).unwrap();

    let zip_trav = tmp.join("trav.zip");
    make_zip_via_python(
        &zip_trav,
        "import sys, zipfile; \
         zf = zipfile.ZipFile(sys.argv[1], 'w'); \
         zf.writestr('../escape.txt', 'evil'); \
         zf.close()",
    );
    let err = extract_and_verify(&zip_trav, ArchiveKind::Zip, &dest).unwrap_err();
    assert!(err.contains("traversal"), "expected traversal error, got: {err}");

    let zip_sym = tmp.join("sym.zip");
    make_zip_via_python(
        &zip_sym,
        "import sys, zipfile, stat; \
         zf = zipfile.ZipFile(sys.argv[1], 'w'); \
         zi = zipfile.ZipInfo('link'); \
         zi.create_system = 3; \
         zi.external_attr = (stat.S_IFLNK | 0o777) << 16; \
         zf.writestr(zi, '/etc/passwd'); \
         zf.close()",
    );
    let err = extract_and_verify(&zip_sym, ArchiveKind::Zip, &dest).unwrap_err();
    assert!(err.contains("symlink"), "expected symlink error, got: {err}");

    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn refuses_tar_hardlink_and_fifo() {
    let tmp = scratch("tarsec");
    let dest = tmp.join("dest");
    fs::create_dir_all(&dest).unwrap();

    // Tar with hardlink.
    let src_hl = tmp.join("src-hl");
    fs::create_dir_all(&src_hl).unwrap();
    fs::write(src_hl.join("a"), "hello").unwrap();
    fs::hard_link(src_hl.join("a"), src_hl.join("b")).unwrap();
    let tar_hl = tmp.join("hl.tar.gz");
    let st = Command::new("tar")
        .args(["-czf"])
        .arg(&tar_hl)
        .arg("-C")
        .arg(&src_hl)
        .args(["a", "b"])
        .status()
        .unwrap();
    assert!(st.success());
    let err = extract_and_verify(&tar_hl, ArchiveKind::TarGz, &dest).unwrap_err();
    assert!(
        err.contains("non-regular") || err.contains("hardlink"),
        "expected hardlink refusal, got: {err}"
    );

    // Tar with FIFO.
    let src_fifo = tmp.join("src-fifo");
    fs::create_dir_all(&src_fifo).unwrap();
    let fifo = src_fifo.join("pipe");
    let st_mk = Command::new("mkfifo").arg(&fifo).status().unwrap();
    assert!(st_mk.success());
    let tar_fifo = tmp.join("fifo.tar.gz");
    let st_tar = Command::new("tar")
        .args(["-czf"])
        .arg(&tar_fifo)
        .arg("-C")
        .arg(&src_fifo)
        .arg("pipe")
        .status()
        .unwrap();
    assert!(st_tar.success());
    let err = extract_and_verify(&tar_fifo, ArchiveKind::TarGz, &dest).unwrap_err();
    assert!(err.contains("non-regular"), "expected FIFO refusal, got: {err}");

    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn enforces_entry_count_cap_and_clears_setuid_bit() {
    let tmp = scratch("capsuid");
    let src = tmp.join("src");
    fs::create_dir_all(&src).unwrap();
    for i in 0..4 {
        fs::write(src.join(format!("f{i}")), "x").unwrap();
    }
    let tar_many = tmp.join("many.tar.gz");
    let st = Command::new("tar")
        .args(["-czf"])
        .arg(&tar_many)
        .arg("-C")
        .arg(&src)
        .args(["f0", "f1", "f2", "f3"])
        .status()
        .unwrap();
    assert!(st.success());
    let dest = tmp.join("dest");
    fs::create_dir_all(&dest).unwrap();
    let err = extract_and_verify_with_limits(&tar_many, ArchiveKind::TarGz, &dest, MAX_EXTRACTED_BYTES, 2)
        .unwrap_err();
    assert!(err.contains("exceeds 2 entries"), "expected entry cap error, got: {err}");

    // Setuid/setgid cleared by verify_extracted_tree.
    let suid_dir = tmp.join("suid");
    fs::create_dir_all(&suid_dir).unwrap();
    let bin = suid_dir.join("agent");
    fs::write(&bin, "#!/bin/sh\n").unwrap();
    fs::set_permissions(&bin, fs::Permissions::from_mode(0o6755)).unwrap();
    verify_extracted_tree(&suid_dir, MAX_EXTRACTED_BYTES, 100).unwrap();
    let mode = fs::symlink_metadata(&bin).unwrap().permissions().mode() & 0o7777;
    assert_eq!(mode, 0o0755);

    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn parses_gnu_and_bsd_tar_and_refuses_unparsable_sizes() {
    let gnu = "-rwxr-xr-x root/root      1234 2026-01-01 00:00 bin/agent";
    assert_eq!(parse_tar_listing_line(gnu).unwrap(), 1234);

    let bsd = "-rwxr-xr-x  1 root   wheel     5678 Jan  1 00:00 bin/agent";
    assert_eq!(parse_tar_listing_line(bsd).unwrap(), 5678);

    assert!(parse_tar_listing_line("-rwxr-xr-x root/root NOTNUM 2026-01-01 00:00 bin/agent").is_err());
    assert!(parse_tar_listing_line("lrwxrwxrwx root/root 0 2026-01-01 00:00 link -> /etc/passwd").is_err());

    let zip_ok = "-rwxr-xr-x  3.0 unx      4321 tx defN 26-Jan-01 00:00 bin/agent";
    assert_eq!(parse_zip_listing_line(zip_ok).unwrap(), Some(4321));
    assert!(parse_zip_listing_line("-rwxr-xr-x  3.0 unx  NOTNUM tx defN 26-Jan-01 00:00 bin/agent").is_err());
    assert!(parse_zip_listing_line("lrwxrwxrwx  3.0 unx      11 tx stor 26-Jan-01 00:00 link").is_err());
}

#[test]
fn zip_listing_counts_names_that_look_like_the_footer_and_refuses_unknown_lines() {
    // A file name containing "files," or ending in "uncompressed" is still an entry.
    let tricky = "-rw-r--r--  3.0 unx 2000000000 tx defN 26-Jan-01 00:00 big files,x";
    assert_eq!(parse_zip_listing_line(tricky).unwrap(), Some(2_000_000_000));
    let tricky2 = "-rw-r--r--  3.0 unx 99 tx defN 26-Jan-01 00:00 a uncompressed";
    assert_eq!(parse_zip_listing_line(tricky2).unwrap(), Some(99));
    // Header and footer lines are skipped.
    assert_eq!(parse_zip_listing_line("Archive:  agent.zip").unwrap(), None);
    assert_eq!(parse_zip_listing_line("Zip file size: 1234 bytes, number of entries: 2").unwrap(), None);
    assert_eq!(
        parse_zip_listing_line("2 files, 4321 bytes uncompressed, 1200 bytes compressed:  72.2%").unwrap(),
        None
    );
    // Anything else is refused, never skipped.
    // Real `unzip -Zl` output of a zip written without Unix type bits
    // (Python's zipfile): "?" means a regular file and is counted.
    assert_eq!(
        parse_zip_listing_line("?rw-------  2.0 unx       10 b-       10 stor 26-Dec-09 17:47 bin/agent").unwrap(),
        Some(10)
    );
    assert_eq!(
        parse_zip_listing_line("2 files, 10 bytes uncompressed, 10 bytes compressed:  0.0%").unwrap(),
        None
    );
    assert!(parse_zip_listing_line("Xrw-r--r--  3.0 unx 99 tx defN 26-Jan-01 00:00 x").is_err());
    assert!(parse_zip_listing_line("garbage line").is_err());
}
