//! Integration tests for `#130` (canonical IDs vs decorative aliases + live routing)
//! and `#131` (asymmetric-firewall bidirectional `PeerSessionPool` + event-driven Todo replication).
use super::aliases::{record_alias_update, resolve_local_target, AliasDirectory, ResolvedLocalTarget};
use super::handshake::{respond_handshake, InitiatorState};
use super::identity::NodeIdentity;
use super::mux::{spawn_mux, MsgEnvelopeMeta, MUX_QUEUE_CAP};
use super::relay::serve_incoming_mux;
use super::roster::{PeerCapabilities, PeerRoster, TlsTrustPolicy, TrustedPeer};
use super::session_pool;
use serde_json::json;
use std::time::Duration;
use tempfile::TempDir;
use tokio::sync::mpsc;

fn make_trusted(id: &NodeIdentity) -> TrustedPeer {
    TrustedPeer {
        alias: id.alias.clone(),
        node_id: id.node_id.clone(),
        public_key_b64: id.public_key_b64.clone(),
        key_epoch: id.key_epoch,
        capabilities: PeerCapabilities::full_operator(),
        ssh_target: None,
        remote_cwd: None,
        wss_url: None, // Intentionally unreachable reverse TCP to simulate asymmetric firewall!
        tls_trust: TlsTrustPolicy::default(),
        added_ms: 1,
        last_seen_ms: 1,
    }
}

#[tokio::test]
async fn rename_tombstones_resolve_canonical_id_and_reject_unknown_targets_without_silent_drop() {
    let tmp_a = TempDir::new().unwrap();
    let tmp_b = TempDir::new().unwrap();
    let id_a = NodeIdentity::load_or_create(tmp_a.path()).unwrap();
    let id_b = NodeIdentity::load_or_create(tmp_b.path()).unwrap();

    // Node B has an agent run renamed twice: alpha_one -> custom_beta -> final_gamma
    let rec_dir = tmp_b.path().join("records");
    std::fs::create_dir_all(&rec_dir).unwrap();
    std::fs::write(
        rec_dir.join("abcdef012345.json"),
        r#"{"id":"abcdef012345","name":"final_gamma"}"#,
    )
    .unwrap();
    for name in ["alpha_one", "custom_beta", "final_gamma"] {
        record_alias_update(
            tmp_b.path(),
            &id_b.node_id,
            "abcdef012345",
            Some("ag_777777777777"),
            name,
        )
        .unwrap();
    }

    for sel in [
        "alpha_one",
        "custom_beta",
        "final_gamma",
        "ag_777777777777",
        "abcdef012345",
    ] {
        let got = resolve_local_target(tmp_b.path(), &id_b.node_id, sel).unwrap();
        assert_eq!(
            got,
            ResolvedLocalTarget::LiveProcess {
                run_id: "abcdef012345".into(),
                display_name: Some("final_gamma".into()),
            },
            "selector '{sel}' failed to resolve to canonical run_id"
        );
    }
    assert!(resolve_local_target(tmp_b.path(), &id_b.node_id, "nonexistent_ghost").is_none());
    assert_eq!(
        resolve_local_target(tmp_b.path(), &id_b.node_id, "inbox").unwrap(),
        ResolvedLocalTarget::OperatorInbox {
            inbox_name: "inbox".into()
        }
    );

    let mut r_a = PeerRoster::default();
    r_a.upsert_trusted(make_trusted(&id_b)).unwrap();
    r_a.save(tmp_a.path()).unwrap();
    let mut r_b = PeerRoster::default();
    r_b.upsert_trusted(make_trusted(&id_a)).unwrap();
    r_b.save(tmp_b.path()).unwrap();

    let (init, ch) = InitiatorState::start(&id_b, &id_a.node_id, None).unwrap();
    let (sh, c_a, info_a) = respond_handshake(&id_a, &mut r_a, &ch, None).unwrap();
    let (c_b, info_b) = init.finish(&mut r_b, &sh).unwrap();

    let (a_to_b_tx, a_to_b_rx) = mpsc::channel::<Vec<u8>>(MUX_QUEUE_CAP);
    let (b_to_a_tx, b_to_a_rx) = mpsc::channel::<Vec<u8>>(MUX_QUEUE_CAP);
    let (mux_a, rx_a, task_a) = spawn_mux(c_a, info_a, true, a_to_b_tx, b_to_a_rx);
    let (mux_b, rx_b, task_b) = spawn_mux(c_b, info_b, false, b_to_a_tx, a_to_b_rx);

    let srv_a = tokio::spawn(serve_incoming_mux(
        mux_a.clone(),
        rx_a,
        tmp_a.path().to_path_buf(),
        None,
    ));
    let srv_b = tokio::spawn(serve_incoming_mux(
        mux_b.clone(),
        rx_b,
        tmp_b.path().to_path_buf(),
        None,
    ));

    // Register ONLY Node A's inbound handle in PeerSessionPool (B dialed A; A cannot dial B!)
    session_pool::register_session(mux_a.clone());

    let ack = session_pool::call_rpc(
        tmp_a.path(),
        &id_b.node_id,
        "peer.alias_updated",
        json!({
            "node_id": id_a.node_id,
            "run_id": "112233445566",
            "persona_id": "ag_1234567890ab",
            "display_name": "renamed_sender"
        }),
        Duration::from_secs(5),
    )
    .await
    .unwrap();
    assert_eq!(ack["display_name"], "renamed_sender");
    let remote_dir = AliasDirectory::load(tmp_b.path());
    assert_eq!(
        remote_dir
            .find_for_node(&id_a.node_id, "112233445566")
            .unwrap()
            .display_name,
        "renamed_sender"
    );

    let (transport, receipt) = session_pool::send_msg(
        tmp_a.path(),
        &id_b.node_id,
        "inbox",
        "renamed_sender",
        "Hello across asymmetric LAN",
        MsgEnvelopeMeta {
            sender_node_id: Some(id_a.node_id.clone()),
            sender_run_id: Some("112233445566".into()),
            sender_persona_id: Some("ag_1234567890ab".into()),
            sender_display_name: Some("renamed_sender".into()),
        },
        Duration::from_secs(5),
    )
    .await
    .unwrap();
    assert_eq!(transport, "pooled_cord");
    assert_eq!(receipt["delivered"], true);
    assert_eq!(receipt["sender_display_name"], "renamed_sender");
    assert_eq!(receipt["sender_persona_id"], "ag_1234567890ab");

    let err = session_pool::send_msg(
        tmp_a.path(),
        &id_b.node_id,
        "nonexistent_ghost",
        "renamed_sender",
        "should fail",
        MsgEnvelopeMeta::default(),
        Duration::from_secs(5),
    )
    .await
    .unwrap_err();
    assert!(
        err.contains("target_not_found"),
        "expected target_not_found error, got: {err}"
    );

    session_pool::clear_session(&id_b.node_id);
    mux_a.shutdown();
    mux_b.shutdown();
    let _ = srv_a.await;
    let _ = srv_b.await;
    let _ = task_a.await;
    let _ = task_b.await;
}

#[cfg(feature = "ai")]
#[tokio::test]
async fn asymmetric_firewall_replicates_todo_commits_by_project_id_and_merges_legacy_cursors() {
    use std::process::Command;
    use tokio::sync::watch;

    let tmp_a = TempDir::new().unwrap();
    let tmp_b = TempDir::new().unwrap();
    let proj_a = tmp_a.path().join("users_mac_checkout");
    let proj_b = tmp_b.path().join("home_linux_checkout");
    std::fs::create_dir_all(&proj_a).unwrap();

    // Seed an identical initial Git commit cloned to two completely different paths (zero --remote-cwd!)
    let git = |dir: &std::path::Path, args: &[&str]| {
        let st = Command::new("git")
            .args(args)
            .current_dir(dir)
            .env("GIT_AUTHOR_NAME", "test")
            .env("GIT_AUTHOR_EMAIL", "test@example.com")
            .env("GIT_COMMITTER_NAME", "test")
            .env("GIT_COMMITTER_EMAIL", "test@example.com")
            .status()
            .unwrap();
        assert!(st.success(), "git {args:?} failed");
    };
    git(&proj_a, &["init", "-q"]);
    std::fs::write(proj_a.join("README.md"), "hello\n").unwrap();
    git(&proj_a, &["add", "README.md"]);
    git(&proj_a, &["commit", "-q", "-m", "init"]);
    let st = Command::new("git")
        .args([
            "clone",
            "-q",
            proj_a.to_str().unwrap(),
            proj_b.to_str().unwrap(),
        ])
        .status()
        .unwrap();
    assert!(st.success());

    let store_a = tmp_a.path().join("store_a");
    let store_b = tmp_b.path().join("store_b");
    std::fs::create_dir_all(&store_a).unwrap();
    std::fs::create_dir_all(&store_b).unwrap();
    let id_a = NodeIdentity::load_or_create(&store_a).unwrap();
    let id_b = NodeIdentity::load_or_create(&store_b).unwrap();

    let mut r_a = PeerRoster::default();
    r_a.upsert_trusted(make_trusted(&id_b)).unwrap();
    r_a.save(&store_a).unwrap();
    let mut r_b = PeerRoster::default();
    r_b.upsert_trusted(make_trusted(&id_a)).unwrap();
    r_b.save(&store_b).unwrap();

    // Register both differing checkout paths under the same canonical project_id
    let pid_a = crate::api::tasks::issues::todo::auto_replicate::derive_project_id(&proj_a);
    let pid_b = crate::api::tasks::issues::todo::auto_replicate::derive_project_id(&proj_b);
    assert_eq!(pid_a, pid_b);
    crate::api::tasks::issues::todo::auto_replicate::register_project_root(&store_a, &pid_a, &proj_a);
    crate::api::tasks::issues::todo::auto_replicate::register_project_root(&store_b, &pid_b, &proj_b);

    // Initialize Node A & Node B hosts
    let make_host = |store: &std::path::Path, cwd: &std::path::Path| {
        let mut cfg = crate::api::Config {
            store_dir: store.to_path_buf(),
            session_id: "test".into(),
            control: true,
            ..crate::api::Config::default()
        };
        cfg.caller.operator = true;
        cfg.caller.local_account = true;
        cfg.caller.cwd = Some(cwd.to_path_buf());
        crate::api::Host::open(cfg).unwrap()
    };

    // Create an initial ticket on Node A so its DB exists, and seed a legacy 32-hex cursor row
    let mut host_a = make_host(&store_a, &proj_a);
    host_a
        .call("todo.create", json!({"title":"Asymmetric LAN ticket","priority":"high"}), Some(false))
        .unwrap();
    let mut host_b = make_host(&store_b, &proj_b);
    let _ = host_b.call("todo.sync", json!({"mode":"status"}), Some(false)).unwrap();

    let proj_a_meta = crate::project::Project::resolve(&proj_a).unwrap();
    let jpath_a = store_a.join("tasks").join(format!("{}.sqlite", proj_a_meta.scope));
    // Insert a legacy 32-hex cursor row on Node A that matches Node B's store_id
    let status_b = host_b.call("todo.sync", json!({"mode":"status"}), Some(false)).unwrap();
    let sid_b = status_b.body["data"]["store_id"].as_str().unwrap().to_string();
    {
        let db = rusqlite::Connection::open(&jpath_a).unwrap();
        db.execute(
            "INSERT OR REPLACE INTO todo_sync_cursors(peer,peer_store_id,last_pulled_seq,last_pushed_seq,updated_ms)
             VALUES(?1,?1,0,0,1)",
            [&sid_b],
        )
        .unwrap();
    }

    // Establish asymmetric cord: B dials A; ONLY A registers inbound handle in PeerSessionPool
    let (init, ch) = InitiatorState::start(&id_b, &id_a.node_id, None).unwrap();
    let (sh, c_a, info_a) = respond_handshake(&id_a, &mut r_a, &ch, None).unwrap();
    let (c_b, info_b) = init.finish(&mut r_b, &sh).unwrap();
    let (a_to_b_tx, a_to_b_rx) = mpsc::channel::<Vec<u8>>(MUX_QUEUE_CAP);
    let (b_to_a_tx, b_to_a_rx) = mpsc::channel::<Vec<u8>>(MUX_QUEUE_CAP);
    let (mux_a, rx_a, task_a) = spawn_mux(c_a, info_a, true, a_to_b_tx, b_to_a_rx);
    let (mux_b, rx_b, task_b) = spawn_mux(c_b, info_b, false, b_to_a_tx, a_to_b_rx);

    let srv_a = tokio::spawn(serve_incoming_mux(mux_a.clone(), rx_a, store_a.clone(), None));
    // Note: Node B's server has project_root = None, proving project_id auto-matching works with zero --remote-cwd!
    let srv_b = tokio::spawn(serve_incoming_mux(mux_b.clone(), rx_b, store_b.clone(), None));

    let (sd_tx, sd_rx) = watch::channel(false);
    let rep_actor = crate::api::tasks::issues::todo::auto_replicate::spawn_replication_actor(
        store_a.clone(),
        jpath_a.clone(),
        proj_a.clone(),
        sd_rx,
    );
    session_pool::register_session(mux_a.clone());
    crate::api::tasks::issues::todo::auto_replicate::notify_local_commit();

    // Wait boundedly (< 2s) for event-driven replication + cursor merge to complete
    let mut replicated = false;
    for _ in 0..80 {
        let list_b = host_b.call("todo.list", json!({}), Some(false)).unwrap();
        let has_ticket = list_b.body["data"]["issues"]
            .as_array()
            .is_some_and(|a| a.iter().any(|i| i["title"] == "Asymmetric LAN ticket"));
        let status_a = host_a.call("todo.sync", json!({"mode":"status"}), Some(false)).unwrap();
        let cursor_done = status_a.body["data"]["cursors"]
            .as_array()
            .is_some_and(|c| {
                c.len() == 1
                    && c[0]["peer"].as_str() == Some(id_b.node_id.as_str())
                    && c[0]["last_pushed_seq"].as_i64().unwrap_or(0) >= 1
            });
        if has_ticket && cursor_done {
            replicated = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    assert!(replicated, "Node A commit failed to replicate automatically to Node B over inbound cord");

    // Verify Node A's legacy 32-hex cursor merged into ONE canonical 64-hex node_id row with pushed >= 1
    let status_a = host_a.call("todo.sync", json!({"mode":"status"}), Some(false)).unwrap();
    let cursors = status_a.body["data"]["cursors"].as_array().unwrap();
    assert_eq!(cursors.len(), 1, "expected merged single cursor row, got: {cursors:?}");
    assert_eq!(cursors[0]["peer"].as_str().unwrap(), id_b.node_id);
    assert!(cursors[0]["last_pushed_seq"].as_i64().unwrap() >= 1);

    let _ = sd_tx.send(true);
    let _ = rep_actor.await;
    session_pool::clear_session(&id_b.node_id);
    mux_a.shutdown();
    mux_b.shutdown();
    let _ = srv_a.await;
    let _ = srv_b.await;
    let _ = task_a.await;
    let _ = task_b.await;
}
