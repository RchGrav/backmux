use std::collections::BTreeMap;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use crate::acp::install::{install_agent, sha256_file_hex, InstallOutcome};
use crate::acp::registry::{
    agent_install_dir, cache_path, detect_registry_agents, host_from_url, load_registry_with,
    parse_registry, safe_relative_cmd, AgentAvailability, BinaryDist, Distribution, InstallMethod,
    InstallSource, PackageDist, Platform, RegistryAgent,
};

static TMP_SEQ: AtomicU64 = AtomicU64::new(0);

fn scratch(tag: &str) -> PathBuf {
    let seq = TMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("bm-reg-{tag}-{}-{seq}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn make_exe(path: &Path, body: &str) {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).unwrap();
    }
    fs::write(path, body).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
}

fn make_tar_gz(dir: &Path, archive_name: &str, rel_bin: &str) -> PathBuf {
    let src = dir.join("tar-src");
    let _ = fs::remove_dir_all(&src);
    make_exe(&src.join(rel_bin), "#!/bin/sh\necho ok\n");
    let out = dir.join(archive_name);
    let st = Command::new("tar")
        .arg("-czf")
        .arg(&out)
        .arg("-C")
        .arg(&src)
        .arg(".")
        .status()
        .expect("tar available");
    assert!(st.success(), "tar -czf failed");
    out
}

fn make_zip(dir: &Path, archive_name: &str, rel_bin: &str) -> PathBuf {
    let src = dir.join("zip-src");
    let _ = fs::remove_dir_all(&src);
    make_exe(&src.join(rel_bin), "#!/bin/sh\necho zip-ok\n");
    let out = dir.join(archive_name);
    let st = Command::new("python3")
        .args([
            "-c",
            "import sys, zipfile, os; \
             zf = zipfile.ZipFile(sys.argv[1], 'w'); \
             zf.write(sys.argv[2], sys.argv[3]); \
             zf.close()",
        ])
        .arg(&out)
        .arg(src.join(rel_bin))
        .arg(rel_bin)
        .status()
        .expect("python3 available");
    assert!(st.success(), "python3 zipfile creation failed");
    out
}

#[test]
fn parses_binary_npx_and_uvx_distributions() {
    let raw = r#"{
        "version": "1.0.0",
        "agents": [
            {
                "id": "alpha",
                "name": "Alpha Agent",
                "version": "2.1.0",
                "description": "Binary agent",
                "distribution": {
                    "binary": {
                        "linux-x86_64": {
                            "archive": "https://downloads.example.com/alpha.tar.gz",
                            "cmd": "./bin/alpha-acp",
                            "args": ["--acp"],
                            "env": { "ALPHA_MODE": "1" },
                            "sha256": "deadbeef"
                        }
                    }
                }
            },
            {
                "id": "beta",
                "name": "Beta",
                "version": "0.5.0",
                "distribution": {
                    "npx": {
                        "package": "@example/beta-acp@0.5.0",
                        "args": ["--stdio"],
                        "env": { "BETA": "yes" }
                    }
                }
            },
            {
                "id": "gamma",
                "name": "Gamma",
                "version": "1.0.0",
                "distribution": {
                    "uvx": {
                        "package": "gamma-acp==1.0.0",
                        "args": ["serve"]
                    }
                }
            }
        ]
    }"#;

    let reg = parse_registry(raw).unwrap();
    assert_eq!(reg.version, "1.0.0");
    assert_eq!(reg.agents.len(), 3);
    let bin = reg.agents[0].distribution.binary.get("linux-x86_64").unwrap();
    assert_eq!(bin.cmd, "./bin/alpha-acp");
    assert_eq!(bin.args, vec!["--acp"]);
    assert_eq!(bin.env.get("ALPHA_MODE").map(String::as_str), Some("1"));
    assert_eq!(bin.sha256.as_deref(), Some("deadbeef"));

    let npx = reg.agents[1].distribution.npx.as_ref().unwrap();
    assert_eq!(npx.package, "@example/beta-acp@0.5.0");
    assert_eq!(npx.args, vec!["--stdio"]);

    let uvx = reg.agents[2].distribution.uvx.as_ref().unwrap();
    assert_eq!(uvx.package, "gamma-acp==1.0.0");
    assert_eq!(uvx.args, vec!["serve"]);
}

#[test]
fn cache_freshness_file_url_and_offline_fallback() {
    let tmp = scratch("cache");
    let home = tmp.join("home");
    fs::create_dir_all(&home).unwrap();

    let src1 = tmp.join("reg1.json");
    fs::write(&src1, r#"{"version":"v1","agents":[{"id":"a1","version":"1.0"}]}"#).unwrap();
    let url1 = format!("file://{}", src1.display());

    // Fetch from file:// URL writes 0600 cache.
    let reg1 = load_registry_with(&home, None, Some(&url1), Duration::from_secs(86400));
    assert_eq!(reg1.version, "v1");
    let cpath = cache_path(&home);
    assert!(cpath.is_file());
    let mode = fs::metadata(&cpath).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode, 0o600);

    // Fresh cache is used without refetching even if URL points to a different file.
    let src2 = tmp.join("reg2.json");
    fs::write(&src2, r#"{"version":"v2","agents":[{"id":"a2","version":"2.0"}]}"#).unwrap();
    let url2 = format!("file://{}", src2.display());
    let cached = load_registry_with(&home, None, Some(&url2), Duration::from_secs(86400));
    assert_eq!(cached.version, "v1");

    // Stale cache (ttl=0) refetches from URL.
    let refreshed = load_registry_with(&home, None, Some(&url2), Duration::ZERO);
    assert_eq!(refreshed.version, "v2");

    // Offline (broken URL) falls back to stale cache.
    let offline = load_registry_with(&home, None, Some("file:///nonexistent/reg.json"), Duration::ZERO);
    assert_eq!(offline.version, "v2");

    // Neither cache nor network falls back to built-in minimal registry.
    let empty_home = tmp.join("empty-home");
    let fallback = load_registry_with(
        &empty_home,
        None,
        Some("file:///nonexistent/reg.json"),
        Duration::from_secs(86400),
    );
    assert_eq!(fallback.version, "fallback");
    assert!(fallback.agents.iter().any(|a| a.id == "claude"));

    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn detects_installed_available_and_unsupported_agents() {
    let tmp = scratch("detect");
    let home = tmp.join("home");
    let bin_dir = tmp.join("bin");
    make_exe(&bin_dir.join("path-acp"), "#!/bin/sh\n");
    make_exe(&bin_dir.join("npx"), "#!/bin/sh\n");
    make_exe(
        &agent_install_dir(&home, "cached-agent", "1.2.3").join("bin/cached-acp"),
        "#!/bin/sh\n",
    );

    let reg = parse_registry(
        r#"{
            "version": "1",
            "agents": [
                {
                    "id": "cached-agent",
                    "version": "1.2.3",
                    "distribution": {
                        "binary": {
                            "linux-x86_64": { "archive": "https://h/a.tar.gz", "cmd": "./bin/cached-acp", "args": ["--acp"] }
                        }
                    }
                },
                {
                    "id": "path-agent",
                    "version": "1.0.0",
                    "distribution": {
                        "binary": {
                            "linux-x86_64": { "archive": "https://h/b.tar.gz", "cmd": "path-acp" }
                        }
                    }
                },
                {
                    "id": "avail-bin",
                    "version": "1.0.0",
                    "distribution": {
                        "binary": {
                            "linux-x86_64": { "archive": "https://h/c.tar.gz", "cmd": "avail-acp" }
                        }
                    }
                },
                {
                    "id": "avail-npx",
                    "version": "1.0.0",
                    "distribution": {
                        "npx": { "package": "@ex/npx-acp" }
                    }
                },
                {
                    "id": "needs-uvx",
                    "version": "1.0.0",
                    "distribution": {
                        "uvx": { "package": "uvx-acp" }
                    }
                },
                {
                    "id": "mac-only",
                    "version": "1.0.0",
                    "distribution": {
                        "binary": {
                            "darwin-aarch64": { "archive": "https://h/mac.zip", "cmd": "mac-acp" }
                        }
                    }
                }
            ]
        }"#,
    )
    .unwrap();

    let platform = Platform {
        os: "linux".into(),
        arch: "x86_64".into(),
    };
    let entries = detect_registry_agents(&reg, bin_dir.to_str().unwrap(), &home, &platform);
    assert!(matches!(
        &entries[0].availability,
        AgentAvailability::Installed { source: InstallSource::Cache(_), argv, .. }
            if argv.len() == 2 && argv[1] == "--acp"
    ));
    assert!(matches!(
        &entries[1].availability,
        AgentAvailability::Installed { source: InstallSource::Path(_), .. }
    ));
    assert!(matches!(
        &entries[2].availability,
        AgentAvailability::Available(InstallMethod::Binary(_))
    ));
    assert!(matches!(
        &entries[3].availability,
        AgentAvailability::Available(InstallMethod::Npx(_))
    ));
    assert!(matches!(
        &entries[4].availability,
        AgentAvailability::Unsupported(r) if r.contains("uvx")
    ));
    assert!(matches!(
        &entries[5].availability,
        AgentAvailability::Unsupported(r) if r.contains("linux-x86_64")
    ));

    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn binary_install_verifies_sha256_refuses_mismatch_and_prompts_when_missing() {
    let tmp = scratch("install");
    let home = tmp.join("home");
    fs::create_dir_all(&home).unwrap();

    let tgz = make_tar_gz(&tmp, "demo.tar.gz", "bin/demo-acp");
    let good_sha = sha256_file_hex(&tgz).unwrap();
    let url = format!("file://{}", tgz.display());

    let agent = RegistryAgent {
        id: "demo".into(),
        name: "Demo Agent".into(),
        version: "0.9.0".into(),
        description: String::new(),
        distribution: Distribution::default(),
    };

    // 1. Mismatched SHA-256 MUST fail even if allow_unverified=true.
    let bad_bin = BinaryDist {
        archive: url.clone(),
        cmd: "./bin/demo-acp".into(),
        args: vec!["--acp".into()],
        env: BTreeMap::new(),
        sha256: Some("0".repeat(64)),
    };
    let err = install_agent(&agent, &InstallMethod::Binary(bad_bin), &home, true).unwrap_err();
    assert!(err.contains("SHA-256 digest mismatch"), "unexpected error: {err}");
    assert!(!agent_install_dir(&home, "demo", "0.9.0").exists());

    // 2. Missing SHA-256 requires confirmation when allow_unverified=false.
    let no_sha_bin = BinaryDist {
        archive: url.clone(),
        cmd: "./bin/demo-acp".into(),
        args: vec!["--acp".into()],
        env: BTreeMap::new(),
        sha256: None,
    };
    let confirm = install_agent(&agent, &InstallMethod::Binary(no_sha_bin.clone()), &home, false).unwrap();
    assert!(matches!(
        confirm,
        InstallOutcome::NeedsConfirm(c) if c.agent_id == "demo" && c.reason.contains("No SHA-256")
    ));

    // 3. Valid SHA-256 succeeds without confirmation and installs atomically.
    let good_bin = BinaryDist {
        archive: url,
        cmd: "./bin/demo-acp".into(),
        args: vec!["--acp".into()],
        env: BTreeMap::new(),
        sha256: Some(good_sha),
    };
    let outcome = install_agent(&agent, &InstallMethod::Binary(good_bin), &home, false).unwrap();
    match outcome {
        InstallOutcome::Installed { argv, install_dir, .. } => {
            assert_eq!(install_dir, agent_install_dir(&home, "demo", "0.9.0"));
            assert_eq!(argv[0], install_dir.join("bin/demo-acp").to_string_lossy());
            assert_eq!(argv[1], "--acp");
        }
        other => panic!("expected Installed, got {other:?}"),
    }

    // 4. Zip archive installs cleanly after confirmation when sha256 is absent.
    let zip = make_zip(&tmp, "zipdemo.zip", "zip-acp");
    let zip_agent = RegistryAgent {
        id: "zipdemo".into(),
        name: "Zip Demo".into(),
        version: "1.0.0".into(),
        description: String::new(),
        distribution: Distribution::default(),
    };
    let zip_bin = BinaryDist {
        archive: format!("file://{}", zip.display()),
        cmd: "zip-acp".into(),
        args: Vec::new(),
        env: BTreeMap::new(),
        sha256: None,
    };
    let z_out = install_agent(&zip_agent, &InstallMethod::Binary(zip_bin), &home, true).unwrap();
    assert!(matches!(z_out, InstallOutcome::Installed { .. }));

    // 5. npx requires confirmation once, then writes .approved.
    let npx_pkg = PackageDist {
        package: "@ex/demo@1.0.0".into(),
        args: vec!["--acp".into()],
        env: BTreeMap::new(),
    };
    let n1 = install_agent(&agent, &InstallMethod::Npx(npx_pkg.clone()), &home, false).unwrap();
    assert!(matches!(n1, InstallOutcome::NeedsConfirm(c) if c.source_detail.contains("@ex/demo@1.0.0")));
    let n2 = install_agent(&agent, &InstallMethod::Npx(npx_pkg), &home, true).unwrap();
    assert!(matches!(n2, InstallOutcome::Installed { argv, .. } if argv == ["npx", "-y", "@ex/demo@1.0.0", "--acp"]));

    // 6. Path traversal in cmd is rejected, and host extraction works.
    assert!(safe_relative_cmd("../escape").is_none());
    assert!(safe_relative_cmd("/usr/bin/sh").is_none());
    assert_eq!(host_from_url("https://cdn.example.com/a/b.tar.gz"), "cdn.example.com");
    assert_eq!(host_from_url("file:///tmp/a.tar.gz"), "local file");

    let _ = fs::remove_dir_all(&tmp);
}
