//! Deterministic end-to-end tests for M1 (`backmux mcp --todo` stdio & roles) (#201).
use super::todo_server::{TodoMcpConfig, TodoMcpRole, TodoMcpServer};
use crate::api::{self, CallerScope};
use crate::todo_panel::{TodoPanel, ViewTab};
use crate::vault::machine_id::with_machine_id_override;
use crate::vault::Vault;
use base64::prelude::*;
use serde_json::{json, Value};
use std::fs;
use std::io::{self, BufRead, BufReader, Write};
use std::os::unix::fs::DirBuilderExt;
use std::path::{Path, PathBuf};

fn wait_for_panel_worker(panel: &mut TodoPanel) {
    let wfd = *panel.watch_fds().last().expect("worker wake fd");
    let mut pfd = libc::pollfd {
        fd: wfd,
        events: libc::POLLIN,
        revents: 0,
    };
    let rc = unsafe { libc::poll(&mut pfd, 1, 5000) };
    assert_eq!(rc, 1, "expected wake pipe readiness on TodoPanel worker");
    assert!(panel.on_ready(0), "expected on_ready to apply worker result");
}

fn setup_two_projects() -> (tempfile::TempDir, PathBuf, PathBuf, PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let store = dir.path().join("store");
    let proj_a = dir.path().join("alpha-repo");
    let proj_b = dir.path().join("beta-repo");
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(store.join("tasks"))
        .unwrap();
    fs::create_dir_all(proj_a.join(".git")).unwrap();
    fs::create_dir_all(proj_b.join(".git")).unwrap();
    (dir, store, proj_a, proj_b)
}

fn open_local_host(store: &Path, proj: &Path) -> api::Host {
    api::Host::open(api::Config {
        session_id: "seed-host".into(),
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
    .unwrap()
}

/// Separate stdio JSON-RPC client talking to `TodoMcpServer` over real OS pipes.
struct PipeMcpClient {
    tx: io::PipeWriter,
    rx: BufReader<io::PipeReader>,
    next_id: i64,
}

impl PipeMcpClient {
    fn spawn(
        mut server: TodoMcpServer,
        machine_override: Option<&'static str>,
    ) -> (Self, std::thread::JoinHandle<()>) {
        let (srv_rx, cli_tx) = io::pipe().unwrap();
        let (cli_rx, srv_tx) = io::pipe().unwrap();
        let handle = std::thread::spawn(move || {
            if let Some(mid) = machine_override {
                with_machine_id_override(mid, || {
                    server.run_streams(BufReader::new(srv_rx), srv_tx).unwrap();
                });
            } else {
                server.run_streams(BufReader::new(srv_rx), srv_tx).unwrap();
            }
        });
        (
            Self {
                tx: cli_tx,
                rx: BufReader::new(cli_rx),
                next_id: 1,
            },
            handle,
        )
    }

    fn request(&mut self, method: &str, params: Value) -> Value {
        let id = self.next_id;
        self.next_id += 1;
        let frame = json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": method,
            "params": params,
        });
        writeln!(self.tx, "{frame}").unwrap();
        self.tx.flush().unwrap();
        let mut line = String::new();
        let n = self.rx.read_line(&mut line).unwrap();
        assert!(n > 0, "unexpected EOF waiting for {method}");
        let resp: Value = serde_json::from_str(line.trim()).unwrap();
        assert_eq!(resp["id"], id);
        resp
    }

    fn call_tool(&mut self, name: &str, arguments: Value) -> Value {
        let resp = self.request(
            "tools/call",
            json!({ "name": name, "arguments": arguments }),
        );
        assert!(resp.get("error").is_none(), "JSON-RPC error on {name}: {resp}");
        let text = resp["result"]["content"][0]["text"]
            .as_str()
            .expect("tool content text");
        serde_json::from_str(text).expect("valid JSON tool payload")
    }
}

#[test]
fn stdio_todo_mcp_e2e_proposal_attachment_decision_followup_and_tui_readback() {
    {
        let (_tmp, store, proj_a, proj_b) = setup_two_projects();
        let secret_val = "sk_live_top_secret_canary_987654";
        {
            let mut v = Vault::open(store.join("vault")).unwrap();
            v.set("canary_key", secret_val).unwrap();
        }

        let mut host_a = open_local_host(&store, &proj_a);
        // Register second project B and create an unrelated ticket in B to verify project isolation.
        let add_b = host_a
            .call("project.add", json!({ "path": proj_b.display().to_string() }), None)
            .unwrap();
        assert_eq!(add_b.body["status"], "ok");
        let mut host_b = open_local_host(&store, &proj_b);
        let b_ticket = host_b
            .call("todo.create", json!({ "title": "Beta-only ticket", "state": "Todo" }), None)
            .unwrap();
        assert_eq!(b_ticket.body["status"], "ok");

        // Seed an auxiliary design-evidence ticket with a journal media/text asset AND a proposal
        // referencing that `backmux://todo/...` asset + external design doc attachment.
        let ev_ticket = host_a
            .call("todo.create", json!({ "title": "Design evidence holder", "state": "Backlog" }), None)
            .unwrap();
        let ev_id = ev_ticket.body["data"]["issue"]["id"].as_i64().unwrap();
        let attachment_body = format!(
            "Proposal Design Spec v1: enable scoped /mcp/todo endpoint. Canary={secret_val}"
        );
        let start_up = host_a
            .call(
                "todo.upload",
                json!({
                    "id": ev_id,
                    "name": "proposal-spec.md",
                    "media_type": "text/markdown",
                    "size": attachment_body.len()
                }),
                None,
            )
            .unwrap();
        assert_eq!(start_up.body["status"], "ok", "{}", start_up.body);
        let asset_key = start_up.body["data"]["asset"].as_str().unwrap().to_string();
        let finish_up = host_a
            .call(
                "todo.upload",
                json!({
                    "id": ev_id,
                    "asset": asset_key,
                    "offset": 0,
                    "content": BASE64_STANDARD.encode(attachment_body.as_bytes()),
                }),
                None,
            )
            .unwrap();
        assert_eq!(finish_up.body["data"]["complete"], true);
        let asset_url = finish_up.body["data"]["assetUrl"].as_str().unwrap().to_string();

        // Create a real proposal in `proposed` state with an external link attachment too.
        let prop_create = host_a
            .call(
                "issue.create",
                json!({
                    "title": "Proposal: Expose Todo MCP for ChatGPT Review",
                    "priority": "high",
                    "labels": ["mcp", "architecture"],
                    "note": "Initial problem statement for remote proposal review."
                }),
                None,
            )
            .unwrap();
        let prop_id = prop_create.body["data"]["issue"]["id"].as_i64().unwrap();
        let inv_step = host_a
            .call(
                "issue.update",
                json!({
                    "id": prop_id,
                    "action": "investigate",
                    "note": "Verified existing MCP stdio & Streamable HTTP boundary."
                }),
                None,
            )
            .unwrap();
        assert_eq!(inv_step.body["status"], "ok");
        let prop_step = host_a
            .call(
                "issue.update",
                json!({
                    "id": prop_id,
                    "action": "propose",
                    "note": format!("Proposed design: see {asset_url} for full architecture.")
                }),
                None,
            )
            .unwrap();
        assert_eq!(prop_step.body["status"], "ok");
        let _ = host_a
            .call(
                "todo.update",
                json!({
                    "id": prop_id,
                    "action": "attach",
                    "url": "https://platform.openai.com/docs/mcp",
                    "note": "MCP Reference"
                }),
                None,
            )
            .unwrap();

        // Launch separate stdio MCP client connected to TodoMcpServer.
        let cfg = TodoMcpConfig::new(store.clone(), proj_a.clone(), TodoMcpRole::Operator);
        let server = TodoMcpServer::open(cfg).unwrap();
        let (mut client, srv_join) = PipeMcpClient::spawn(server, None);

        let init = client.request(
            "initialize",
            json!({
                "protocolVersion": "2025-06-18",
                "clientInfo": { "name": "ChatGPT", "version": "1.0" }
            }),
        );
        assert_eq!(init["result"]["serverInfo"]["name"], "backmux-todo-mcp");

        // Verify tools/list isolation from full broker + accurate MCP annotations.
        let list = client.request("tools/list", json!({}));
        let tools = list["result"]["tools"].as_array().unwrap();
        let names: Vec<&str> = tools.iter().filter_map(|t| t["name"].as_str()).collect();
        assert!(names.contains(&"todo_find") && names.contains(&"todo_decide"));
        assert!(names.contains(&"todo_read_attachment") && names.contains(&"todo_create"));
        for forbidden in ["backmux_call", "backmux_catalog", "screenshot", "backmux_delegate", "backmux_view"] {
            assert!(!names.contains(&forbidden), "full-broker tool leaked into --todo: {forbidden}");
        }
        let find_tool = tools.iter().find(|t| t["name"] == "todo_find").unwrap();
        assert_eq!(find_tool["annotations"]["readOnlyHint"], true);
        assert_eq!(find_tool["annotations"]["destructiveHint"], false);
        assert_eq!(find_tool["annotations"]["idempotentHint"], true);
        let decide_tool = tools.iter().find(|t| t["name"] == "todo_decide").unwrap();
        assert_eq!(decide_tool["annotations"]["readOnlyHint"], false);

        // 1. Find the proposal.
        let found = client.call_tool("todo_find", json!({ "state": "proposed", "label": "mcp" }));
        assert_eq!(found["status"], "ok");
        let alpha_project_id = found["data"]["project_id"].as_str().unwrap().to_string();
        assert!(!alpha_project_id.is_empty());
        let issues = found["data"]["issues"].as_array().unwrap();
        assert_eq!(issues.len(), 1);
        assert_eq!(issues[0]["id"], prop_id);

        // 2. Inspect proposal details and read both external attachment & journal asset attachment.
        let shown = client.call_tool("todo_show", json!({ "id": prop_id }));
        assert_eq!(shown["status"], "ok");
        let prop_rev = shown["data"]["issue"]["revision"].as_i64().unwrap();
        assert_eq!(shown["data"]["attachments"][0]["url"], "https://platform.openai.com/docs/mcp");

        let ext_att = client.call_tool("todo_read_attachment", json!({ "id": prop_id }));
        assert_eq!(ext_att["status"], "ok");
        assert_eq!(ext_att["data"]["kind"], "external_link");

        let asset_att = client.call_tool(
            "todo_read_attachment",
            json!({ "id": ev_id, "url": asset_url }),
        );
        assert_eq!(asset_att["status"], "ok", "{asset_att}");
        assert_eq!(asset_att["data"]["kind"], "journal_asset");
        let decoded_text = asset_att["data"]["text"].as_str().unwrap();
        assert!(decoded_text.contains("Proposal Design Spec v1"));
        assert!(!decoded_text.contains(secret_val), "Vault secret leaked in attachment: {decoded_text}");
        let decoded_bytes = BASE64_STANDARD.decode(asset_att["data"]["content"].as_str().unwrap()).unwrap();
        assert!(!String::from_utf8_lossy(&decoded_bytes).contains(secret_val), "Vault secret leaked in base64 content");

        // 3. Post comment + approve proposal decision.
        let ans = client.call_tool(
            "todo_answer",
            json!({ "id": prop_id, "body": "Design attachment verified from ChatGPT." }),
        );
        assert_eq!(ans["status"], "ok");
        assert!(ans["data"]["event"].as_i64().unwrap() > 0);
        let decided = client.call_tool(
            "todo_decide",
            json!({
                "id": prop_id,
                "decision": "approve",
                "revision": prop_rev,
                "note": "Approved for immediate implementation."
            }),
        );
        assert_eq!(decided["status"], "ok", "{decided}");
        assert_eq!(decided["data"]["issue"]["state"], "approved");

        // 4. Create a follow-up ticket linked via `related` and `blockedBy`.
        let followup = client.call_tool(
            "todo_create",
            json!({
                "title": "Follow-up: Add tunnel health telemetry",
                "note": "Created from approved proposal.",
                "priority": "high",
                "related": prop_id,
                "blockedBy": prop_id
            }),
        );
        assert_eq!(followup["status"], "ok", "{followup}");
        let followup_id = followup["data"]["issue"]["id"].as_i64().unwrap();

        // 5. Verify multi-project isolation + unregistered traversal rejection + supervisor usage.
        let beta_find = client.call_tool("todo_find", json!({ "project": "beta-repo" }));
        assert_eq!(beta_find["status"], "ok");
        assert_ne!(beta_find["data"]["project_id"], alpha_project_id);
        assert_eq!(beta_find["data"]["issues"].as_array().unwrap().len(), 1);
        assert_eq!(beta_find["data"]["issues"][0]["title"], "Beta-only ticket");

        let bad_proj = client.request(
            "tools/call",
            json!({ "name": "todo_find", "arguments": { "project": "/etc" } }),
        );
        assert!(bad_proj.get("error").is_some(), "unregistered path must be rejected: {bad_proj}");

        let sup = client.call_tool("todo_supervisor_usage", json!({}));
        assert_eq!(sup["status"], "ok");

        drop(client);
        srv_join.join().unwrap();

        // 6. Read back in TUI TodoPanel and verify exact actor ("ChatGPT"), project, state, and links!
        let mut panel = TodoPanel::new(store.clone(), Some(proj_a.clone()));
        panel.toggle(Some(&proj_a), None);
        wait_for_panel_worker(&mut panel);
        panel.tab = ViewTab::Issues;
        panel.selected_id = Some(prop_id);
        panel.refresh();
        wait_for_panel_worker(&mut panel);

        let prop_view = panel.show_cache.get(&prop_id).expect("proposal loaded in TUI TodoPanel");
        assert_eq!(prop_view["issue"]["state"], "approved");
        assert!(
            prop_view["related"].as_array().unwrap().contains(&json!(followup_id)),
            "TUI must show related follow-up link: {prop_view}"
        );
        assert!(
            prop_view["blocks"].as_array().unwrap().contains(&json!(followup_id)),
            "TUI must show blocks follow-up link: {prop_view}"
        );
        assert_eq!(prop_view["comments"][0]["actor"]["name"], "ChatGPT");
        let approve_ev = prop_view["events"]
            .as_array()
            .unwrap()
            .iter()
            .find(|e| e["action"] == "approve")
            .expect("approve event recorded");
        assert_eq!(approve_ev["actor"]["name"], "ChatGPT");

        panel.selected_id = Some(followup_id);
        panel.refresh();
        wait_for_panel_worker(&mut panel);
        let follow_view = panel.show_cache.get(&followup_id).expect("follow-up loaded in TUI");
        assert!(follow_view["related"].as_array().unwrap().contains(&json!(prop_id)));
        assert!(follow_view["blocked_by"].as_array().unwrap().contains(&json!(prop_id)));
        assert_eq!(follow_view["events"][0]["actor"]["name"], "ChatGPT");
    }
}

#[test]
fn todo_mcp_roles_viewer_and_worker_enforce_restrictions() {
    let (_tmp, store, proj_a, _) = setup_two_projects();
    let mut seed = open_local_host(&store, &proj_a);
    let p = seed
        .call("issue.create", json!({ "title": "Role gate proposal" }), None)
        .unwrap();
    let pid = p.body["data"]["issue"]["id"].as_i64().unwrap();
    let _ = seed
        .call(
            "issue.update",
            json!({ "id": pid, "action": "investigate", "note": "Findings" }),
            None,
        )
        .unwrap();
    let _ = seed
        .call(
            "issue.update",
            json!({ "id": pid, "action": "propose", "note": "Design" }),
            None,
        )
        .unwrap();

    // Viewer: read-only tools in tools/list, write calls return isError=true forbidden.
    let viewer_srv =
        TodoMcpServer::open(TodoMcpConfig::new(store.clone(), proj_a.clone(), TodoMcpRole::Viewer))
            .unwrap();
    let (mut viewer, vj) = PipeMcpClient::spawn(viewer_srv, None);
    let _ = viewer.request("initialize", json!({}));
    let vtools = viewer.request("tools/list", json!({}));
    let vnames: Vec<&str> = vtools["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|t| t["name"].as_str())
        .collect();
    assert!(!vnames.contains(&"todo_create") && !vnames.contains(&"todo_decide"));
    let vcreate = viewer.call_tool("todo_create", json!({ "title": "Should fail" }));
    assert_eq!(vcreate["status"], "error");
    assert_eq!(vcreate["error"]["code"], "forbidden");
    drop(viewer);
    vj.join().unwrap();

    // Worker: can create/comment, cannot decide on proposals.
    let worker_srv =
        TodoMcpServer::open(TodoMcpConfig::new(store, proj_a, TodoMcpRole::Worker)).unwrap();
    let (mut worker, wj) = PipeMcpClient::spawn(worker_srv, None);
    let _ = worker.request("initialize", json!({ "clientInfo": { "name": "WorkerBot" } }));
    let wtools = worker.request("tools/list", json!({}));
    let wnames: Vec<&str> = wtools["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|t| t["name"].as_str())
        .collect();
    assert!(wnames.contains(&"todo_create") && !wnames.contains(&"todo_decide"));
    let wdecide = worker.call_tool(
        "todo_decide",
        json!({ "id": pid, "decision": "approve", "revision": 1 }),
    );
    assert_eq!(wdecide["status"], "error");
    assert_eq!(wdecide["error"]["code"], "review_required");
    let wcreate = worker.call_tool("todo_create", json!({ "title": "Worker follow-up" }));
    assert_eq!(wcreate["status"], "ok");
    let denied_merge = worker.call_tool("todo_update", json!({
        "id": wcreate["data"]["issue"]["id"], "action":"state", "state":"Merging"
    }));
    assert_eq!(denied_merge["status"], "error");
    drop(worker);
    wj.join().unwrap();
}
