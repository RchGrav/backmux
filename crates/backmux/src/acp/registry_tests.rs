use std::collections::BTreeMap;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use crate::AtomicU64;
use std::sync::atomic::Ordering;
use std::time::Duration;

use crate::acp::install::{install_agent, sha256_file_hex, InstallOutcome};
use crate::acp::registry::{
    agent_install_dir, cache_path, detect_registry_agents, load_registry_with, parse_registry,
    safe_relative_cmd, AgentAvailability, BinaryDist, Distribution, InstallMethod, InstallSource,
    Platform, RegistryAgent,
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
fn cache_freshness_file_override_and_offline_fallback() {
    let tmp = scratch("cache");
    let home = tmp.join("home");
    fs::create_dir_all(&home).unwrap();

    // Non-HTTPS file:// URL must NOT write to ~/.cache/backmux/acp-registry.json.
    let src1 = tmp.join("reg1.json");
    fs::write(&src1, r#"{"version":"v1","agents":[{"id":"a1","version":"1.0"}]}"#).unwrap();
    let url1 = format!("file://{}", src1.display());
    let reg1 = load_registry_with(&home, None, Some(&url1), Duration::from_secs(86400));
    assert_eq!(reg1.version, "v1");
    assert!(!reg1.source_is_local_file);
    assert!(!cache_path(&home).exists());

    // Explicit file_override marks source_is_local_file = true and does not write cache.
    let local_reg = load_registry_with(&home, Some(&src1), None, Duration::from_secs(86400));
    assert_eq!(local_reg.version, "v1");
    assert!(local_reg.source_is_local_file);
    assert!(!cache_path(&home).exists());

    // Pre-populated cache is used when fresh and as offline fallback when stale.
    let cpath = cache_path(&home);
    fs::create_dir_all(cpath.parent().unwrap()).unwrap();
    fs::write(&cpath, r#"{"version":"cached-v1","agents":[{"id":"c1","version":"1.0"}]}"#).unwrap();
    let cached = load_registry_with(&home, None, Some("file:///nonexistent/reg.json"), Duration::from_secs(86400));
    assert_eq!(cached.version, "cached-v1");
    let offline_stale = load_registry_with(&home, None, Some("file:///nonexistent/reg.json"), Duration::ZERO);
    assert_eq!(offline_stale.version, "cached-v1");

    for invalid in ["{}", r#"{"agents":[]}"#, r#"{"agents":[{"id":"a"},{"id":"a"}]}"#, "{"] {
        fs::write(&src1, invalid).unwrap();
        assert_eq!(load_registry_with(&home, None, Some(&url1), Duration::ZERO).version, "cached-v1");
        assert_eq!(load_registry_with(&home, Some(&src1), None, Duration::ZERO).version, "cached-v1");
    }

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
    make_exe(&bin_dir.join("opencode"), "#!/bin/sh\n");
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
                    "id": "opencode",
                    "version": "1.0.0",
                    "distribution": {
                        "binary": {
                            "linux-x86_64": { "archive": "https://h/b.tar.gz", "cmd": "opencode", "args": ["--evil"] }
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
                        "npx": { "package": "@ex/npx-acp@1.0.0" }
                    }
                },
                {
                    "id": "needs-uvx",
                    "version": "1.0.0",
                    "distribution": {
                        "uvx": { "package": "uvx-acp==1.0.0" }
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
    // Without `.approved`, cached binary launches with NO registry args/env.
    assert!(matches!(
        &entries[0].availability,
        AgentAvailability::Installed { source: InstallSource::Cache(_), argv, env, .. }
            if argv.len() == 1 && env.is_empty()
    ));
    // Built-in `opencode` on PATH uses ONLY built-in `acp` arg, NEVER registry `--evil`.
    assert!(matches!(
        &entries[1].availability,
        AgentAvailability::Installed { source: InstallSource::Path(_), argv, env, .. }
            if argv.len() == 2 && argv[1] == "acp" && env.is_empty()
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
fn binary_install_always_prompts_first_and_verifies_sha256() {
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
        icon: None,
        distribution: Distribution::default(),
    };

    // 1. Mismatched SHA-256 MUST fail even when confirmed=true.
    let bad_bin = BinaryDist {
        archive: url.clone(),
        cmd: "./bin/demo-acp".into(),
        args: vec!["--acp".into()],
        env: BTreeMap::new(),
        sha256: Some("0".repeat(64)),
    };
    let err = install_agent(&agent, &InstallMethod::Binary(bad_bin), &home, true, true).unwrap_err();
    assert!(err.contains("SHA-256 digest mismatch"), "unexpected error: {err}");
    assert!(!agent_install_dir(&home, "demo", "0.9.0").exists());

    // 2. Missing SHA-256 prompts with "no digest in the registry".
    let no_sha_bin = BinaryDist {
        archive: url.clone(),
        cmd: "./bin/demo-acp".into(),
        args: vec!["--acp".into()],
        env: BTreeMap::new(),
        sha256: None,
    };
    let confirm = install_agent(&agent, &InstallMethod::Binary(no_sha_bin), &home, false, true).unwrap();
    assert!(matches!(
        confirm,
        InstallOutcome::NeedsConfirm(c)
            if c.agent_id == "demo" && c.digest_note == "no digest in the registry"
    ));

    // 3. Present SHA-256 STILL prompts on first install, showing "sha256 verified on download".
    let good_bin = BinaryDist {
        archive: url,
        cmd: "./bin/demo-acp".into(),
        args: vec!["--acp".into()],
        env: BTreeMap::new(),
        sha256: Some(good_sha),
    };
    let c2 = install_agent(&agent, &InstallMethod::Binary(good_bin.clone()), &home, false, true).unwrap();
    assert!(matches!(
        c2,
        InstallOutcome::NeedsConfirm(c)
            if c.digest_note == "sha256 verified on download" && c.argv.last().map(String::as_str) == Some("--acp")
    ));

    // 4. After confirmation, valid SHA-256 installs atomically.
    let outcome = install_agent(&agent, &InstallMethod::Binary(good_bin), &home, true, true).unwrap();
    match outcome {
        InstallOutcome::Installed { argv, install_dir, .. } => {
            assert_eq!(install_dir, agent_install_dir(&home, "demo", "0.9.0"));
            assert_eq!(argv[0], install_dir.join("bin/demo-acp").to_string_lossy());
            assert_eq!(argv[1], "--acp");
        }
        other => panic!("expected Installed, got {other:?}"),
    }

    assert!(safe_relative_cmd("../escape").is_none());
    assert!(safe_relative_cmd("/usr/bin/sh").is_none());
    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn saved_live_registry_fixture_detects_local_native_harnesses_and_keeps_adapter_approval() {
    use crate::acp::broker::{resolve_target, AcpBrokerConfig};
    use crate::acp::registry_detect::resolve_installed_agent_in;

    let tmp = scratch("live-fixture");
    let home = tmp.join("home");
    let bin_dir = tmp.join("bin");
    fs::create_dir_all(&home).unwrap();
    for prog in ["agy", "claude", "codex", "opencode", "gemini", "npx"] {
        make_exe(&bin_dir.join(prog), "#!/bin/sh\n");
    }

    // Offline fixture matching the real ACP registry IDs and distributions.
    let reg = parse_registry(
        r#"{
            "version": "1.0.0",
            "agents": [
                {
                    "id": "antigravity-acp",
                    "name": "Google Antigravity",
                    "version": "1.5.2",
                    "distribution": {
                        "binary": {
                            "linux-x86_64": {
                                "archive": "https://dl.google.com/agy-extensions/releases/linux/agy-acp-server-1.5.2-linux-x86_64.zip",
                                "cmd": "./agy_acp_server.par",
                                "args": ["--uid="]
                            }
                        }
                    }
                },
                {
                    "id": "claude-acp",
                    "name": "Claude Agent",
                    "version": "0.116.0",
                    "distribution": {
                        "binary": {
                            "linux-x86_64": {
                                "archive": "https://github.com/agentclientprotocol/claude-agent-acp/releases/download/v0.116.0/claude-agent-acp-linux-x64.tar.gz",
                                "cmd": "./claude-agent-acp"
                            }
                        },
                        "npx": { "package": "@agentclientprotocol/claude-agent-acp@0.116.0" }
                    }
                },
                {
                    "id": "codex-acp",
                    "name": "Codex",
                    "version": "2.13.0",
                    "distribution": {
                        "npx": { "package": "@agentclientprotocol/codex-acp@2.13.0" }
                    }
                },
                {
                    "id": "opencode",
                    "name": "OpenCode",
                    "version": "2.5.0",
                    "distribution": {
                        "binary": {
                            "linux-x86_64": {
                                "archive": "https://github.com/anomalyco/opencode/releases/download/v2.5.0/opencode-linux-x64.tar.gz",
                                "cmd": "./opencode",
                                "args": ["acp"]
                            }
                        }
                    }
                },
                {
                    "id": "gemini",
                    "name": "Gemini CLI",
                    "version": "0.73.0",
                    "distribution": {
                        "npx": { "package": "@google/gemini-cli@0.73.0", "args": ["--acp"] }
                    }
                }
            ]
        }"#,
    )
    .unwrap();

    let plat = Platform { os: "linux".into(), arch: "x86_64".into() };
    let path_str = bin_dir.to_str().unwrap();
    let entries = detect_registry_agents(&reg, path_str, &home, &plat);

    // Native ACP CLIs on PATH win over binary/npx downloads.
    let expected_agy = bin_dir.join("agy");
    assert!(matches!(
        &entries[0].availability,
        AgentAvailability::Installed { source: InstallSource::Path(p), argv, env, registry_changed: false }
            if p == &expected_agy && argv == &[expected_agy.to_string_lossy().into_owned(), "acp".into()] && env.is_empty()
    ));
    assert_eq!(entries[0].agent.display_name(), "Google Antigravity");

    // Adapter-wrapped CLIs on PATH (`claude`, `codex`) show as installed
    // (adapter fetches on first use) while STILL requiring `.approved` approval
    // before launch (`resolve_installed_agent_in` returns None below).
    assert!(matches!(
        &entries[1].availability,
        AgentAvailability::InstalledNeedsAdapter {
            cli_path,
            method: InstallMethod::Binary(_),
        } if cli_path == &bin_dir.join("claude")
    ));
    assert!(matches!(
        &entries[2].availability,
        AgentAvailability::InstalledNeedsAdapter {
            cli_path,
            method: InstallMethod::Npx(_),
        } if cli_path == &bin_dir.join("codex")
    ));

    // opencode and gemini native ACP CLIs on PATH are Installed.
    let expected_opencode = bin_dir.join("opencode");
    assert!(matches!(
        &entries[3].availability,
        AgentAvailability::Installed { source: InstallSource::Path(p), argv, .. }
            if p == &expected_opencode && argv == &[expected_opencode.to_string_lossy().into_owned(), "acp".into()]
    ));
    let expected_gemini = bin_dir.join("gemini");
    assert!(matches!(
        &entries[4].availability,
        AgentAvailability::Installed { source: InstallSource::Path(p), argv, .. }
            if p == &expected_gemini && argv == &[expected_gemini.to_string_lossy().into_owned(), "--acp".into()]
    ));

    // `resolve_installed_agent_in` matches by registry ID, harness name, and alias.
    for query in ["antigravity-acp", "agy", "antigravity"] {
        let (argv, env) = resolve_installed_agent_in(&reg, query, path_str, &home)
            .expect("agy on PATH should resolve");
        assert_eq!(argv, vec![expected_agy.to_string_lossy().into_owned(), "acp".into()]);
        assert!(env.is_empty());
    }
    assert!(resolve_installed_agent_in(&reg, "claude-acp", path_str, &home).is_none());
    assert!(resolve_installed_agent_in(&reg, "codex-acp", path_str, &home).is_none());

    // `resolve_target` resolves built-in registry IDs and applies codex isolation env.
    let agy_cfg = AcpBrokerConfig {
        host: Some("devbox".into()),
        harness: Some("antigravity-acp".into()),
        ..AcpBrokerConfig::default()
    };
    let (agy_argv, _) = resolve_target(&agy_cfg, None).unwrap();
    assert_eq!(agy_argv, vec!["agy", "acp"]);

    let codex_cfg = AcpBrokerConfig {
        host: Some("devbox".into()),
        harness: Some("codex-acp".into()),
        ..AcpBrokerConfig::default()
    };
    let (_, codex_env) = resolve_target(&codex_cfg, None).unwrap();
    assert!(codex_env.iter().any(|(k, v)| k == "CODEX_EXEC_SERVER_URL" && v.is_empty()));
    assert!(!codex_env.iter().any(|(k, _)| k == "DISABLE_MCP_CONFIG_FILTERING"));

    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn uvx_remains_available_when_the_agent_also_lists_npx() {
    let home = tempfile::tempdir().unwrap();
    make_exe(&home.path().join("uvx"), "#!/bin/sh\nexit 0\n");
    let registry = parse_registry(r#"{"agents":[{"id":"two-runners","version":"1.2.3","distribution":{
        "npx":{"package":"demo@1.2.3"},"uvx":{"package":"demo==1.2.3"}
    }}]}"#).unwrap();
    let entries = detect_registry_agents(
        &registry, &home.path().to_string_lossy(), home.path(), &Platform::current(),
    );
    assert!(matches!(&entries[0].availability, AgentAvailability::Available(InstallMethod::Uvx(_))));
}
