//! M2 local integration and official tunnel-client invocation contract tests.
//! These fixtures do not claim a real OpenAI or ChatGPT connection.
use super::todo_server::{TodoMcpConfig, TodoMcpServer};
use super::tunnel::{
    apply_tunnel_config_patch, store_tunnel_secret, TunnelConfigFile, TunnelDiagCategory,
    TunnelStatusFile, TunnelTargetMode,
};
use super::tunnel_runtime::{apply_health, client_command, observe_mcp};
use crate::api::{self, CallerScope};
use crate::todo_panel::{TodoPanel, ViewTab};
use base64::engine::general_purpose::STANDARD;
use base64::Engine;
use serde_json::{json, Value};
use std::fs;
use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::time::Duration;

fn setup_store_and_proj() -> (tempfile::TempDir, PathBuf, PathBuf) {
    let tmp = tempfile::tempdir().unwrap();
    let store = tmp.path().join("store");
    let proj = tmp.path().join("proj");
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(store.join("tasks"))
        .unwrap();
    fs::create_dir_all(proj.join(".git")).unwrap();
    (tmp, store, proj)
}

fn seed_proposal_with_asset(store: &Path, proj: &Path) -> (i64, i64, String) {
    let mut host = api::Host::open(api::Config {
        session_id: "tunnel-seed".into(),
        store_dir: store.to_path_buf(),
        vault_path: Some(store.join("vault")),
        control: true,
        caller: CallerScope {
            operator: true,
            local_account: true,
            cwd: Some(proj.to_path_buf()),
            ..Default::default()
        },
        ..Default::default()
    })
    .unwrap();
    let holder = host
        .call(
            "todo.create",
            json!({ "title": "Asset holder", "state": "Backlog" }),
            None,
        )
        .unwrap();
    let holder_id = holder.body["data"]["issue"]["id"].as_i64().unwrap();
    let text = "Architecture Evidence: outbound tunnel + Vault 0600 verified.";
    let up1 = host
        .call(
            "todo.upload",
            json!({ "id": holder_id, "name": "evidence.txt", "media_type": "text/plain", "size": text.len() }),
            None,
        )
        .unwrap();
    let asset = up1.body["data"]["asset"].as_str().unwrap().to_string();
    let up2 = host
        .call(
            "todo.upload",
            json!({
                "id": holder_id,
                "asset": asset,
                "offset": 0,
                "content": STANDARD.encode(text.as_bytes()),
            }),
            None,
        )
        .unwrap();
    let asset_url = up2.body["data"]["assetUrl"].as_str().unwrap().to_string();

    let p = host
        .call(
            "issue.create",
            json!({ "title": "Proposal: Outbound Secure Tunnel Connector", "priority": "high" }),
            None,
        )
        .unwrap();
    let prop_id = p.body["data"]["issue"]["id"].as_i64().unwrap();
    let _ = host
        .call(
            "issue.update",
            json!({ "id": prop_id, "action": "investigate", "note": "Inspected outbound tunnel relay." }),
            None,
        )
        .unwrap();
    let _ = host
        .call(
            "issue.update",
            json!({
                "id": prop_id,
                "action": "propose",
                "note": format!("Review evidence at {asset_url}")
            }),
            None,
        )
        .unwrap();
    (prop_id, holder_id, asset_url)
}

fn wait_for_panel(panel: &mut TodoPanel) {
    let wfd = *panel.watch_fds().last().expect("worker wake fd");
    let mut pfd = libc::pollfd {
        fd: wfd,
        events: libc::POLLIN,
        revents: 0,
    };
    assert_eq!(unsafe { libc::poll(&mut pfd, 1, 5000) }, 1);
    assert!(panel.on_ready(0));
}

#[test]
fn private_stdio_proposal_attachment_decision_followup_and_tui_readback() {
    let (_tmp, store, project) = setup_store_and_proj();
    {
        let secret = "runtime-key-not-for-config-or-argv";
        store_tunnel_secret(&store, "openai_mcp_tunnel_token", secret).unwrap();
        let (proposal, holder, asset) = seed_proposal_with_asset(&store, &project);
        let mut cfg = TodoMcpConfig::new(
            store.clone(),
            project.clone(),
            super::todo_server::TodoMcpRole::Operator,
        );
        cfg.client_name = "ChatGPT local fixture".into();
        let mut server = TodoMcpServer::open(cfg).unwrap();
        let requests = [
            json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18","clientInfo":{"name":"ChatGPT local fixture"}}}),
            json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
            json!({"jsonrpc":"2.0","id":2,"method":"tools/list"}),
            json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"todo_read_attachment","arguments":{"id":holder,"url":asset}}}),
            json!({"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"todo_decide","arguments":{"id":proposal,"decision":"approve","revision":1,"note":"Approved in local stdio fixture"}}}),
            json!({"jsonrpc":"2.0","id":5,"method":"tools/call","params":{"name":"todo_create","arguments":{"title":"Tunnel Follow-up","related":proposal,"blockedBy":proposal}}}),
        ];
        let input = requests
            .iter()
            .map(|r| format!("{r}\n"))
            .collect::<String>();
        let mut output = Vec::new();
        let mut status = TunnelStatusFile::default();
        server
            .run_streams_observed(
                input.as_bytes(),
                &mut output,
                |request, response, elapsed| {
                    observe_mcp(&mut status, request, response, elapsed);
                },
            )
            .unwrap();
        let replies: Vec<Value> = String::from_utf8(output)
            .unwrap()
            .lines()
            .map(|s| serde_json::from_str(s).unwrap())
            .collect();
        assert_eq!(replies.len(), 5);
        assert_eq!(replies[1]["result"]["tools"].as_array().unwrap().len(), 11);
        assert!(replies[2]["result"]["structuredContent"]["data"]["text"]
            .as_str()
            .unwrap()
            .contains("outbound tunnel"));
        assert_eq!(
            replies[3]["result"]["structuredContent"]["data"]["issue"]["state"],
            "approved"
        );
        let followup = replies[4]["result"]["structuredContent"]["data"]["issue"]["id"]
            .as_i64()
            .unwrap();
        assert!(status.discovery.completed && status.last_call.completed);
        assert_eq!(
            status.discovery.client_name.as_deref(),
            Some("ChatGPT local fixture")
        );
        assert_eq!(status.last_call.tool.as_deref(), Some("todo_create"));
        assert_eq!(status.last_call.ok, Some(true));
        assert!(
            !status.connected.active,
            "local MCP success is not OpenAI connection proof"
        );
        status.save(&store).unwrap();
        assert!(!fs::read_to_string(TunnelStatusFile::path(&store))
            .unwrap()
            .contains(secret));
        assert_eq!(
            fs::metadata(store.join("vault"))
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o600
        );
        let mut panel = TodoPanel::new(store.clone(), Some(project.clone()));
        panel.toggle(Some(&project), None);
        wait_for_panel(&mut panel);
        panel.tab = ViewTab::Issues;
        panel.selected_id = Some(followup);
        panel.refresh();
        wait_for_panel(&mut panel);
        let shown = panel
            .show_cache
            .get(&followup)
            .expect("followup loaded in TodoPanel");
        assert_eq!(
            shown["events"][0]["actor"]["name"], "ChatGPT local fixture",
            "{shown}"
        );
        assert!(shown["blocked_by"]
            .as_array()
            .unwrap()
            .contains(&json!(proposal)));
        assert!(shown["related"]
            .as_array()
            .unwrap()
            .contains(&json!(proposal)));
    }
}

#[test]
fn official_client_arguments_use_private_stdio_and_environment_credentials() {
    let (_tmp, store, project) = setup_store_and_proj();
    let cfg = TunnelConfigFile {
        tunnel_id: "tunnel_0123456789abcdef0123456789abcdef".into(),
        ..Default::default()
    };
    let command = client_command(
        &cfg,
        &store,
        &project,
        Path::new("/tmp/backmux 'fixture'"),
        "runtime-secret",
    )
    .unwrap();
    let args: Vec<_> = command
        .get_args()
        .map(|s| s.to_string_lossy().into_owned())
        .collect();
    assert_eq!(command.get_program(), "tunnel-client");
    assert_eq!(args[0], "run");
    assert!(args
        .windows(2)
        .any(|p| p == ["--control-plane.base-url", "https://api.openai.com"]));
    assert!(args
        .windows(2)
        .any(|p| p == ["--control-plane.api-key", "env:CONTROL_PLANE_API_KEY"]));
    assert!(args.windows(2).any(|p| p
        == [
            "--mcp.command",
            "'/tmp/backmux '\\''fixture'\\''' mcp tunnel --stdio-target"
        ]));
    assert!(!args.iter().any(|a| a.contains("runtime-secret")));
    assert!(command
        .get_envs()
        .any(|(k, v)| k == "CONTROL_PLANE_API_KEY"
            && v == Some(std::ffi::OsStr::new("runtime-secret"))));
    let http_cfg = TunnelConfigFile {
        target_mode: TunnelTargetMode::Http,
        local_http_url: Some("http://127.0.0.1:8787/mcp/todo".into()),
        ..cfg
    };
    let http = client_command(
        &http_cfg,
        &store,
        &project,
        Path::new("/bin/backmux"),
        "secret",
    )
    .unwrap();
    let args: Vec<_> = http
        .get_args()
        .map(|s| s.to_string_lossy().into_owned())
        .collect();
    assert!(args
        .windows(2)
        .any(|p| p == ["--mcp.server-url", "http://127.0.0.1:8787/mcp/todo"]));
    assert!(!args
        .iter()
        .any(|a| a.contains("extra-headers") || a.contains("operator.token")));
}

#[test]
fn config_rejects_remote_loopback_lookalikes_plaintext_and_invalid_ids() {
    let (_tmp, store, _) = setup_store_and_proj();
    for url in [
        "http://localhost.attacker.test/mcp",
        "http://127.0.0.1.attacker.test/mcp",
        "http://127.0.0.1@attacker.test/mcp",
        "http://[::1]/mcp?token=secret",
    ] {
        assert!(
            apply_tunnel_config_patch(&store, &json!({"local_http_url":url})).is_err(),
            "{url}"
        );
    }
    assert!(
        apply_tunnel_config_patch(&store, &json!({"relay_url":"http://api.openai.com"})).is_err()
    );
    assert!(apply_tunnel_config_patch(&store, &json!({"tunnel_id":"../bad"})).is_err());
    let cfg = apply_tunnel_config_patch(&store, &json!({"tunnel_id":"tunnel_ab12_0123456789abcdef0123456789abcdef", "local_http_url":"http://[::1]:8787/mcp/todo"})).unwrap();
    assert!(cfg.validate().is_ok());
    assert_eq!(
        fs::metadata(TunnelConfigFile::path(&store))
            .unwrap()
            .permissions()
            .mode()
            & 0o777,
        0o600
    );
}

#[test]
fn client_health_separates_connection_discovery_calls_and_permission_failures() {
    let mut status = TunnelStatusFile::default();
    let mut health = json!({"schema_version":1,"ready":true,"components":{
        "control-plane":{"status":"ok","details":{"last_success":"2026-12-29T12:00:00Z","consecutive_failures":0}},
        "mcp":{"status":"unknown","details":{"tools_list":{"ok":false}}}
    }});
    apply_health(&mut status, &health);
    assert!(status.connected.active);
    assert!(!status.discovery.completed);
    assert!(!status.last_call.completed);
    assert_eq!(status.diagnostics.category, TunnelDiagCategory::Healthy);
    health["components"]["mcp"] = json!({"status":"ok","details":{"tools_list":{"ok":true,"complete":true,"tool_names":["todo_list"]}}});
    apply_health(&mut status, &health);
    assert!(status.discovery.completed);
    assert!(!status.last_call.completed);
    health["components"]["control-plane"] =
        json!({"status":"degraded","details":{"http_status":403,"consecutive_failures":1}});
    apply_health(&mut status, &health);
    assert!(!status.connected.active);
    assert_eq!(
        status.diagnostics.category,
        TunnelDiagCategory::ExternalAccountOrWorkspacePermission
    );
    assert_eq!(status.diagnostics.http_status, Some(403));
    health["components"]["control-plane"] = json!({"status":"ok","details":{"last_success":"2026-12-29T12:00:00Z","consecutive_failures":0}});
    health["components"]["mcp"] =
        json!({"status":"degraded","details":{"tools_list":{"ok":false}}});
    apply_health(&mut status, &health);
    assert!(status.connected.active);
    assert_eq!(
        status.diagnostics.category,
        TunnelDiagCategory::LocalBackmuxUnreachable
    );
    assert!(!status.discovery.completed);
    observe_mcp(
        &mut status,
        &json!({"method":"tools/call","id":1,"params":{"name":"todo_update"}}),
        &Some(json!({"error":{"code":-32602}})),
        Duration::ZERO,
    );
    assert_eq!(status.last_call.ok, Some(false));
}

#[test]
fn configured_client_process_starts_and_exits_on_pipe_closure() {
    use std::io::{BufRead, BufReader};
    use std::process::Stdio;
    let (_tmp, store, project) = setup_store_and_proj();
    let fixture = project.join("tunnel-client-fixture");
    // This fixture checks process invocation and lifecycle only, not the OpenAI wire protocol.
    fs::write(&fixture, "#!/bin/sh\n[ \"$CONTROL_PLANE_API_KEY\" = fixture-key ] || exit 91\n[ \"$1\" = run ] || exit 92\nprintf 'READY\\n'\nread -r stop\nexit 0\n").unwrap();
    fs::set_permissions(&fixture, fs::Permissions::from_mode(0o700)).unwrap();
    let cfg = TunnelConfigFile {
        client_path: fixture.display().to_string(),
        tunnel_id: "tunnel_0123456789abcdef0123456789abcdef".into(),
        ..Default::default()
    };
    for _ in 0..2 {
        let mut command = client_command(
            &cfg,
            &store,
            &project,
            Path::new("/bin/backmux"),
            "fixture-key",
        )
        .unwrap();
        let mut child = command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut line = String::new();
        BufReader::new(child.stdout.take().unwrap())
            .read_line(&mut line)
            .unwrap();
        assert_eq!(line, "READY\n");
        assert!(child.try_wait().unwrap().is_none());
        drop(child.stdin.take());
        assert!(child.wait().unwrap().success());
    }
}

#[test]
fn status_never_treats_a_live_pid_without_manager_execution_as_running() {
    let (_tmp, store, _) = setup_store_and_proj();
    let mut status = TunnelStatusFile::default();
    status.running.active = true;
    status.running.pid = Some(std::process::id());
    status.connected.active = true;
    status.diagnostics.category = TunnelDiagCategory::Healthy;
    status.save(&store).unwrap();
    let live = super::tunnel::read_live_tunnel_status(&store);
    assert!(!live.running.active && !live.connected.active);
    assert_eq!(live.diagnostics.category, TunnelDiagCategory::Stopped);
}
