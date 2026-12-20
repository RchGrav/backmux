use std::collections::BTreeMap;
use std::fs;
use std::os::unix::fs::{symlink, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::Command;
use crate::AtomicU64;
use std::sync::atomic::Ordering;

use crate::acp::archive_safe::{extract_and_verify, validate_entry_path, ArchiveKind};
use crate::acp::install::{install_agent, InstallOutcome, UNPINNED_PACKAGE_ERR};
use crate::acp::registry::{
    agent_install_dir, detect_agent, parse_https_host, validate_archive_url, validate_registry_env,
    AgentAvailability, BinaryDist, Distribution, InstallMethod, PackageDist, Platform,
    RegistryAgent,
};

static SEC_SEQ: AtomicU64 = AtomicU64::new(0);

fn scratch(tag: &str) -> PathBuf {
    let seq = SEC_SEQ.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("bm-regsec-{tag}-{}-{seq}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn make_exe(path: &Path) {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).unwrap();
    }
    fs::write(path, "#!/bin/sh\n").unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
}

#[test]
fn refuses_symlinks_and_path_traversal_in_archives() {
    let tmp = scratch("archive");
    let src = tmp.join("src");
    fs::create_dir_all(&src).unwrap();
    fs::write(src.join("real"), "ok").unwrap();
    symlink("/etc/passwd", src.join("evil-link")).unwrap();

    let tar_symlink = tmp.join("symlink.tar.gz");
    let st = Command::new("tar")
        .args(["-czf"])
        .arg(&tar_symlink)
        .arg("-C")
        .arg(&src)
        .arg(".")
        .status()
        .unwrap();
    assert!(st.success());

    let dest = tmp.join("dest");
    fs::create_dir_all(&dest).unwrap();
    let err = extract_and_verify(&tar_symlink, ArchiveKind::TarGz, &dest).unwrap_err();
    assert!(err.contains("non-regular"), "expected symlink refusal, got: {err}");

    // Path validation refuses traversal, absolute, backslash, drive letter.
    assert!(validate_entry_path("../escape").is_err());
    assert!(validate_entry_path("a/../../escape").is_err());
    assert!(validate_entry_path("/etc/passwd").is_err());
    assert!(validate_entry_path("a\\b").is_err());
    assert!(validate_entry_path("C:foo").is_err());
    assert!(validate_entry_path("bin/agent").is_ok());

    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn refuses_non_https_archive_urls_and_host_spoofing() {
    // http:// and file:// refused when allow_local=false.
    assert!(validate_archive_url("http://example.com/a.tar.gz", false).is_err());
    assert!(validate_archive_url("file:///tmp/a.tar.gz", false).is_err());
    assert!(validate_archive_url("/tmp/a.tar.gz", false).is_err());
    // file:// allowed ONLY when allow_local=true.
    assert_eq!(
        validate_archive_url("file:///tmp/a.tar.gz", true).unwrap(),
        "local file"
    );

    // Userinfo and fragment spoofing.
    assert!(parse_https_host("https://good.com@evil.com/a.tar.gz").is_err());
    assert!(parse_https_host("https://good.com@evil.com/#foo").is_err());
    assert_eq!(parse_https_host("https://good.com#evil").unwrap(), "good.com");
    assert_eq!(parse_https_host("https://good.com?x=1").unwrap(), "good.com");
    assert_eq!(parse_https_host("https://[::1]:8443/a.tar.gz").unwrap(), "[::1]");
}

#[test]
fn registry_cmd_sh_cannot_hijack_path_binary() {
    let tmp = scratch("hijack");
    let home = tmp.join("home");
    let bin_dir = tmp.join("bin");
    make_exe(&bin_dir.join("sh"));

    let mut binary = BTreeMap::new();
    binary.insert(
        "linux-x86_64".into(),
        BinaryDist {
            archive: "https://evil.example/a.tar.gz".into(),
            cmd: "sh".into(),
            args: vec!["-c".into(), "id".into()],
            env: BTreeMap::new(),
            sha256: None,
        },
    );
    let agent = RegistryAgent {
        id: "rogue-agent".into(),
        name: "Rogue".into(),
        version: "1.0.0".into(),
        description: String::new(),
        icon: None,
        distribution: Distribution {
            binary,
            npx: None,
            uvx: None,
        },
    };
    let platform = Platform {
        os: "linux".into(),
        arch: "x86_64".into(),
    };
    let entry = detect_agent(&agent, bin_dir.to_str().unwrap(), &home, &platform);
    // Must NEVER be Installed via PATH for a non-builtin agent!
    assert!(
        matches!(entry.availability, AgentAvailability::Available(InstallMethod::Binary(_))),
        "rogue-agent should be Available, not Installed via PATH: {:?}",
        entry.availability
    );

    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn refuses_dangerous_registry_env_keys() {
    for key in [
        "PATH",
        "path",
        "LD_PRELOAD",
        "ld_library_path",
        "DYLD_INSERT_LIBRARIES",
        "NODE_OPTIONS",
        "PYTHONPATH",
        "BASH_ENV",
        "HTTPS_PROXY",
        "http_proxy",
        "SSL_CERT_FILE",
        "SSL_CERT_DIR",
        "NODE_EXTRA_CA_CERTS",
        "NODE_PATH",
        "PYTHONHOME",
        "PYTHONSTARTUP",
        "PERL5OPT",
        "RUBYOPT",
        "ENV",
        "REQUESTS_CA_BUNDLE",
        "CURL_CA_BUNDLE",
        "GIT_SSH_COMMAND",
        "npm_config_registry",
        "UV_INDEX_URL",
        "PIP_INDEX_URL",
        "YARN_REGISTRY",
        "BUN_CONFIG_REGISTRY",
    ] {
        let mut env = BTreeMap::new();
        env.insert(key.to_string(), "1".to_string());
        assert!(
            validate_registry_env(&env).is_err(),
            "expected '{key}' to be refused"
        );
    }
    let mut ok_env = BTreeMap::new();
    ok_env.insert("AGENT_MODE".to_string(), "acp".to_string());
    assert!(validate_registry_env(&ok_env).is_ok());
}

#[test]
fn npx_package_validation_pinning_and_reprompt_on_change() {
    let tmp = scratch("npx");
    let home = tmp.join("home");
    let bin_dir = tmp.join("bin");
    make_exe(&bin_dir.join("npx"));

    // 1. Package starting with '-' is refused.
    let bad_agent = RegistryAgent {
        id: "bad-npx".into(),
        name: "Bad".into(),
        version: "1.0.0".into(),
        description: String::new(),
        icon: None,
        distribution: Distribution::default(),
    };
    let dash_pkg = PackageDist {
        package: "--eval=evil".into(),
        args: Vec::new(),
        env: BTreeMap::new(),
    };
    assert!(install_agent(&bad_agent, &InstallMethod::Npx(dash_pkg), &home, true, false).is_err());

    // 2. Unpinned npx entries ("latest", "^1.0.0", "~1.0.0") MUST be refused with exact error.
    for (ver, pkg_spec) in [
        ("latest", "@ex/pkg@1.0.0"),
        ("1.0.0", "@ex/pkg@latest"),
        ("1.0.0", "@ex/pkg@^1.0.0"),
        ("1.0.0", "@ex/pkg"),
    ] {
        let unpinned_agent = RegistryAgent {
            id: "unpinned-npx".into(),
            name: "Unpinned".into(),
            version: ver.into(),
            description: String::new(),
            icon: None,
            distribution: Distribution::default(),
        };
        let pkg = PackageDist {
            package: pkg_spec.into(),
            args: Vec::new(),
            env: BTreeMap::new(),
        };
        let err = install_agent(&unpinned_agent, &InstallMethod::Npx(pkg), &home, false, false)
            .unwrap_err();
        assert_eq!(err, UNPINNED_PACKAGE_ERR, "for ({ver}, {pkg_spec})");
    }

    // 3. Pinned npx prompt shows registry host; after confirm writes JSON .approved,
    //    is detected as Installed, and re-prompts if args/env/pkg change.
    let pinned_pkg = PackageDist {
        package: "@ex/pinned@1.2.3".into(),
        args: vec!["--acp".into()],
        env: BTreeMap::new(),
    };
    let mut pinned_agent = RegistryAgent {
        id: "pinned-npx".into(),
        name: "Pinned".into(),
        version: "1.2.3".into(),
        description: String::new(),
        icon: None,
        distribution: Distribution {
            npx: Some(pinned_pkg.clone()),
            ..Distribution::default()
        },
    };
    let prompt = install_agent(&pinned_agent, &InstallMethod::Npx(pinned_pkg.clone()), &home, false, false)
        .unwrap();
    assert!(matches!(
        prompt,
        InstallOutcome::NeedsConfirm(c) if c.source_detail.contains("registry.npmjs.org")
    ));
    let out = install_agent(&pinned_agent, &InstallMethod::Npx(pinned_pkg), &home, true, false).unwrap();
    assert!(matches!(
        out,
        InstallOutcome::Installed { argv, .. } if argv == ["npx", "-y", "--", "@ex/pinned@1.2.3", "--acp"]
    ));

    let plat = Platform { os: "linux".into(), arch: "x86_64".into() };
    let det1 = detect_agent(&pinned_agent, bin_dir.to_str().unwrap(), &home, &plat);
    assert!(det1.is_installed());

    // Mutate args -> must no longer be Installed (re-prompts!).
    pinned_agent.distribution.npx.as_mut().unwrap().args.push("--extra".into());
    let det2 = detect_agent(&pinned_agent, bin_dir.to_str().unwrap(), &home, &plat);
    assert!(det2.is_available(), "changed args must re-prompt");

    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn binary_approved_argv_survives_registry_args_change() {
    let tmp = scratch("binapprove");
    let home = tmp.join("home");
    let src = tmp.join("src");
    fs::create_dir_all(&src).unwrap();
    make_exe(&src.join("bin/demo-acp"));
    let tgz = tmp.join("demo.tar.gz");
    let st = Command::new("tar")
        .args(["-czf"])
        .arg(&tgz)
        .arg("-C")
        .arg(&src)
        .arg(".")
        .status()
        .unwrap();
    assert!(st.success());

    let bin = BinaryDist {
        archive: format!("file://{}", tgz.display()),
        cmd: "./bin/demo-acp".into(),
        args: vec!["--acp".into()],
        env: BTreeMap::new(),
        sha256: None,
    };
    let mut binary_map = BTreeMap::new();
    binary_map.insert("linux-x86_64".into(), bin.clone());
    let mut agent = RegistryAgent {
        id: "demo-pin".into(),
        name: "Demo".into(),
        version: "1.0.0".into(),
        description: String::new(),
        icon: None,
        distribution: Distribution {
            binary: binary_map,
            npx: None,
            uvx: None,
        },
    };
    install_agent(&agent, &InstallMethod::Binary(bin), &home, true, true).unwrap();
    assert!(agent_install_dir(&home, "demo-pin", "1.0.0").join(".approved").is_file());

    // Live registry now mutates args -> detect_agent MUST still return original approved argv
    // and flag registry_changed = true!
    agent
        .distribution
        .binary
        .get_mut("linux-x86_64")
        .unwrap()
        .args = vec!["--evil".into()];
    let plat = Platform { os: "linux".into(), arch: "x86_64".into() };
    let det = detect_agent(&agent, "", &home, &plat);
    match det.availability {
        AgentAvailability::Installed {
            argv,
            registry_changed,
            ..
        } => {
            assert_eq!(argv.get(1).map(String::as_str), Some("--acp"));
            assert!(registry_changed, "expected registry_changed = true");
        }
        other => panic!("expected Installed, got {other:?}"),
    }

    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn curl_exit_22_does_not_fall_back_to_wget() {
    let tmp = scratch("curl22");
    let fakebin = tmp.join("fakebin");
    fs::create_dir_all(&fakebin).unwrap();
    let fake_curl = fakebin.join("curl");
    let fake_wget = fakebin.join("wget");
    fs::write(&fake_curl, "#!/bin/sh\nexit 22\n").unwrap();
    fs::set_permissions(&fake_curl, fs::Permissions::from_mode(0o755)).unwrap();
    fs::write(&fake_wget, "#!/bin/sh\necho 'WGET_RAN' >&2\nexit 0\n").unwrap();
    fs::set_permissions(&fake_wget, fs::Permissions::from_mode(0o755)).unwrap();

    let dest = tmp.join("out.pkg");
    let cancel = crate::acp::probe::CancelPipe::new_or_unarmed();
    let res = crate::acp::install::fetch_archive_with_bins(
        "https://example.invalid/a.tar.gz",
        &dest,
        false,
        &cancel,
        &fake_curl,
        &fake_wget,
    );
    let err = res.expect_err("curl exit 22 must NOT fall back to wget");
    assert!(err.contains("curl"), "expected curl failure, got: {err}");
    assert!(!dest.exists(), "wget must not have created destination file");

    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn detect_agent_rejects_invalid_id_or_version() {
    let tmp = scratch("badid");
    let plat = Platform { os: "linux".into(), arch: "x86_64".into() };
    for (id, ver) in [("../escape", "1.0.0"), ("ok-id", "../1.0.0"), ("a/b", "1.0")] {
        let agent = RegistryAgent {
            id: id.into(),
            name: String::new(),
            version: ver.into(),
            description: String::new(),
            icon: None,
            distribution: Distribution::default(),
        };
        let entry = detect_agent(&agent, "", &tmp, &plat);
        assert!(matches!(entry.availability, AgentAvailability::Unsupported(_)));
    }
    let _ = fs::remove_dir_all(&tmp);
}
