//! Exercise the archive path with a local tarball and the real checksum tool.
use super::*;
use sha2::{Digest, Sha256};
use std::{fs, os::unix::fs::PermissionsExt};

#[test]
fn archive_rechecks_after_lock_and_keeps_the_installed_adapter_on_digest_failure() {
    let home = tempfile::tempdir().unwrap();
    let root = home.path();
    let binary = root.join("opencode");
    fs::write(&binary, "#!/bin/sh\nprintf '%s' \"$*\"\n").unwrap();
    assert!(Command::new("tar")
        .current_dir(root)
        .args(["-czf", "fixture.tar.gz", "opencode"])
        .status()
        .unwrap()
        .success());
    let tar = root.join("fixture.tar.gz");
    let digest = format!("{:x}", Sha256::digest(fs::read(&tar).unwrap()));
    let download = root.join("curl");
    fs::write(
        &download,
        r#"#!/bin/sh
set -eu
while [ "$1" != -o ]; do shift; done
echo call >> "$HOME/calls"
cp "$HOME/fixture.tar.gz" "$2"
"#,
    )
    .unwrap();
    fs::set_permissions(download, fs::Permissions::from_mode(0o700)).unwrap();
    let release = lookup_release(OPENCODE_RELEASES, "opencode", "linux", "x86_64").unwrap();
    let run = |version| {
        let script = archive_install_script("opencode", version, release, "opencode")
            .replace(release.sha256, &digest);
        Command::new("/bin/sh")
            .env("HOME", root)
            .env("PATH", format!("{}:/usr/bin:/bin", root.display()))
            .args(["-c", &script])
            .output()
            .unwrap()
    };
    let first = run("1");
    assert!(first.status.success(), "{first:?}");
    let dir = root.join(".cache/backmux/agents/opencode");
    fs::rename(&dir, dir.with_extension("old")).unwrap();
    let recovered = run("1");
    assert!(recovered.status.success(), "{recovered:?}");
    assert!(recovered.stdout.starts_with(b"BM_REUSED="));
    assert_eq!(fs::read_to_string(root.join("calls")).unwrap(), "call\n");
    fs::write(tar, "damaged").unwrap();
    assert!(!run("2").status.success());
    assert_eq!(fs::read_to_string(dir.join(".version")).unwrap(), "1\n");
    let wrapped = Command::new(dir.join("acp-run"))
        .arg("check")
        .output()
        .unwrap();
    assert_eq!(wrapped.stdout, b"acp check");
}
