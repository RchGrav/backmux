use super::*;
use crate::bmux::profiles::{upsert_profile, AgentProfile, ConnectionMode};
use std::os::unix::fs::PermissionsExt;

#[test]
fn discovers_fake_cli_cycles_machine_and_injects_mcp() {
    let tmp = tempfile::tempdir().unwrap();
    let bin_dir = tmp.path().join("bin");
    let store = tmp.path().join("store");
    let links = store.join("links");
    std::fs::create_dir_all(&bin_dir).unwrap();
    std::fs::create_dir_all(&links).unwrap();

    let fake_claude = bin_dir.join("claude");
    std::fs::write(&fake_claude, "#!/bin/sh\nexit 0\n").unwrap();
    std::fs::set_permissions(&fake_claude, std::fs::Permissions::from_mode(0o755)).unwrap();

    std::fs::write(
        links.join("linuxbox.list"),
        format!("pid {}\nmachine xyz\n", std::process::id()),
    )
    .unwrap();

    let mut panel = LauncherPanel::new(store.clone(), Some(tmp.path().to_path_buf()));
    panel.path_override = Some(bin_dir.display().to_string());
    panel.show(None);
    assert!(panel.is_open());

    let claude = panel.entries().iter().find(|e| e.id == "claude").unwrap().clone();
    assert!(claude.is_installed());
    assert!(!panel.entries().iter().any(|e| e.id == "interface"));

    // Machine selector starts at local, cycles to linuxbox.
    assert_eq!(panel.selected_machine(), None);
    panel.handle_key(b"\t");
    assert_eq!(panel.selected_machine(), Some("linuxbox"));

    // Payload wraps native CLI in system shell and injects --mcp-config + BACKMUX_REGISTRY_ID.
    let (payload, name) = panel.build_launch_payload(&claude, None, "/bin/backmux").unwrap();
    assert_eq!(name, "claude");
    assert_eq!(payload["mode"], "pty");
    let argv = payload["argv"].as_array().unwrap();
    assert_eq!(argv[0], "/bin/sh");
    assert!(argv.iter().any(|v| v == "--mcp-config"), "{argv:?}");
    assert!(payload["env"]["BACKMUX_MCP_CONFIG"].as_str().is_some());
    let expected_reg_id = format!(
        "backmux-registry://native/claude@{}",
        crate::agent_registry::find_harness("claude").unwrap().version
    );
    assert_eq!(payload["env"]["BACKMUX_REGISTRY_ID"], expected_reg_id);

    // Shortcut 'i' no longer triggers deleted ACP interface fallback.
    assert_eq!(panel.handle_key(b"i"), LauncherAction::None);
    assert!(panel.is_open());
}

#[test]
fn lists_saved_named_profile_and_resolves_deterministic_name() {
    let tmp = tempfile::tempdir().unwrap();
    let bin_dir = tmp.path().join("bin");
    let store = tmp.path().join("store");
    std::fs::create_dir_all(&bin_dir).unwrap();
    std::fs::create_dir_all(&store).unwrap();
    let fake = bin_dir.join("claude");
    std::fs::write(&fake, "#!/bin/sh\nexit 0\n").unwrap();
    std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755)).unwrap();

    upsert_profile(
        &store,
        AgentProfile {
            name: "omega".into(),
            harness: "claude".into(),
            connection: ConnectionMode::Direct,
            cwd: None,
            policy: None,
            keep: false,
        },
    )
    .unwrap();

    let mut panel = LauncherPanel::new(store.clone(), Some(tmp.path().to_path_buf()));
    panel.path_override = Some(bin_dir.display().to_string());
    panel.show(None);
    let omega = panel.entries()[0].clone();
    assert_eq!(omega.id, "omega");
    assert!(omega.is_profile() && omega.is_installed());

    // Idle/ended record is reclaimed as `omega`.
    std::fs::write(
        store.join("000000000001.json"),
        r#"{"id":"000000000001","name":"omega","state":"exited"}"#,
    )
    .unwrap();
    let (_, name1) = panel.build_launch_payload(&omega, None, "/bin/backmux").unwrap();
    assert_eq!(name1, "omega");

    // Running `omega` yields deterministic `omega-2`.
    std::fs::write(
        store.join("000000000002.json"),
        r#"{"id":"000000000002","name":"omega","state":"running"}"#,
    )
    .unwrap();
    let (payload2, name2) = panel.build_launch_payload(&omega, None, "/bin/backmux").unwrap();
    assert_eq!(name2, "omega-2");
    assert_eq!(payload2["env"]["BACKMUX_NAME"], "omega-2");
}

#[test]
fn remote_launch_emits_zero_local_paths() {
    let tmp = tempfile::tempdir().unwrap();
    let store = tmp.path().join("store");
    let store_str = store.display().to_string();
    let panel = LauncherPanel::new(store.clone(), Some(PathBuf::from("/Users/local/proj")));

    for id in ["claude", "codex", "opencode"] {
        let entry = LauncherEntry {
            id: id.into(),
            harness_id: id.into(),
            registry_id: format!("backmux-registry://native/{id}@latest"),
            display_name: id.into(),
            bin: format!("/Users/local/bin/{id}"),
            profile_cwd: Some(PathBuf::from("/Users/local/profile-dir")),
            profile_model: Some("test-model".into()),
            flags: ENTRY_INSTALLED,
        };
        let (payload, _) = panel
            .build_launch_payload(&entry, Some("linuxbox"), "/Users/local/backmux")
            .unwrap();
        assert!(payload.get("cwd").is_none(), "{id}: {payload}");
        assert_eq!(payload["host"], "linuxbox");

        let argv = payload["argv"].as_array().unwrap();
        assert!(!argv.iter().any(|v| v == "--mcp-config"), "{id}: {argv:?}");
        for a in argv {
            let s = a.as_str().unwrap();
            assert!(!s.contains("/Users/"), "{id}: {s}");
            assert!(!s.contains(&store_str), "{id}: {s}");
        }
        if id == "codex" {
            assert!(
                argv.iter().any(|v| v == "mcp_servers.backmux.command=\"backmux\""),
                "{argv:?}"
            );
        }

        let env = payload["env"].as_object().unwrap();
        assert!(!env.contains_key("BACKMUX_MCP_CONFIG"), "{id}: {env:?}");
        assert!(!env.contains_key("OPENCODE_CONFIG"), "{id}: {env:?}");
        assert!(!env.contains_key("BACKMUX_DOTENV_PATH"), "{id}: {env:?}");
        assert_eq!(env["BACKMUX_MCP_BIN"], "backmux");
        assert_eq!(env["BACKMUX_NAME"], id);
        assert!(env["BACKMUX_CONCIERGE_HINT"].as_str().is_some());
        for (k, v) in env {
            let s = v.as_str().unwrap();
            assert!(!s.contains("/Users/"), "{id} env {k}={s}");
            assert!(!s.contains(&store_str), "{id} env {k}={s}");
        }
    }
    assert!(!store.join("mcp-launch").exists());
}

#[test]
fn profile_preserves_cwd_model_and_auto_dotenv_on_local_launch() {
    let tmp = tempfile::tempdir().unwrap();
    let store = tmp.path().join("store");
    let proj = tmp.path().join("proj");
    std::fs::create_dir_all(&store).unwrap();
    std::fs::create_dir_all(&proj).unwrap();
    std::fs::write(proj.join(".env"), "ANTHROPIC_API_KEY=bmv1:anthropic-api-key:...12345\n").unwrap();
    upsert_profile(
        &store,
        AgentProfile {
            name: "omega".into(),
            harness: "claude".into(),
            connection: ConnectionMode::Proxy(crate::bmux::gateway::Route {
                provider: "openrouter".into(),
                model: "claude-sonnet-4-6".into(),
                ..Default::default()
            }),
            cwd: Some(proj.display().to_string()),
            policy: None,
            keep: false,
        },
    )
    .unwrap();
    let mut panel = LauncherPanel::new(store, Some(tmp.path().to_path_buf()));
    panel.show(None);
    let omega = panel.entries()[0].clone();
    let (payload, _) = panel.build_launch_payload(&omega, None, "/bin/backmux").unwrap();
    assert_eq!(payload["cwd"], proj.display().to_string());
    let argv = payload["argv"].as_array().unwrap();
    assert!(argv.windows(2).any(|w| w[0] == "--model" && w[1] == "claude-sonnet-4-6"), "{argv:?}");
    assert_eq!(
        payload["env"]["BACKMUX_DOTENV_PATH"],
        proj.join(".env").display().to_string()
    );
}
