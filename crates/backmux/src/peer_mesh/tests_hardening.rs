//! Hardening regression tests for `#46.5` (alias poisoning & capability check),
//! `#46.6` (cross-process OS `DirWatcher` wake & `Notify::enable()`), and
//! `#46.8` (non-blocking `broadcast_alias_updated` on `current_thread` runtime).
use super::aliases::{record_alias_update, resolve_local_target, AliasDirectory, ResolvedLocalTarget};
use super::handshake::{respond_handshake, InitiatorState};
use super::identity::NodeIdentity;
use super::mux::{spawn_mux, MsgEnvelopeMeta, MUX_QUEUE_CAP};
use super::relay::serve_incoming_mux;
use super::roster::{PeerCapabilities, PeerRoster, TlsTrustPolicy, TrustedPeer};
use super::session_pool;
use serde_json::json;
use std::time::{Duration, Instant};
use tempfile::TempDir;
use tokio::sync::mpsc;

fn make_peer(id: &NodeIdentity, caps: PeerCapabilities) -> TrustedPeer {
    TrustedPeer {
        alias: id.alias.clone(),
        node_id: id.node_id.clone(),
        public_key_b64: id.public_key_b64.clone(),
        key_epoch: id.key_epoch,
        capabilities: caps,
        ssh_target: None,
        remote_cwd: None,
        wss_url: None,
        tls_trust: TlsTrustPolicy::default(),
        added_ms: 1,
        last_seen_ms: 1,
    }
}

#[tokio::test]
async fn relay_blocks_alias_poisoning_and_enforces_messaging_capability() {
    let tmp_a = TempDir::new().unwrap();
    let tmp_b = TempDir::new().unwrap();
    let id_a = NodeIdentity::load_or_create(tmp_a.path()).unwrap();
    let id_b = NodeIdentity::load_or_create(tmp_b.path()).unwrap();

    // Legitimate local process on Node B
    let rec_dir = tmp_b.path().join("records");
    std::fs::create_dir_all(&rec_dir).unwrap();
    std::fs::write(
        rec_dir.join("111111111111.json"),
        r#"{"id":"111111111111","name":"legit_worker"}"#,
    )
    .unwrap();
    record_alias_update(
        tmp_b.path(),
        &id_b.node_id,
        "111111111111",
        Some("ag_111111111111"),
        "legit_worker",
    )
    .unwrap();

    // Case 1: Peer A HAS messaging capability, tries to poison Node B's own local_node_id!
    let mut r_a = PeerRoster::default();
    r_a.upsert_trusted(make_peer(&id_b, PeerCapabilities::default_member()))
        .unwrap();
    r_a.save(tmp_a.path()).unwrap();
    let mut r_b = PeerRoster::default();
    r_b.upsert_trusted(make_peer(&id_a, PeerCapabilities::default_member()))
        .unwrap();
    r_b.save(tmp_b.path()).unwrap();

    let (init, ch) = InitiatorState::start(&id_a, &id_b.node_id, None).unwrap();
    let (sh, c_b, info_b) = respond_handshake(&id_b, &mut r_b, &ch, None).unwrap();
    let (c_a, info_a) = init.finish(&mut r_a, &sh).unwrap();
    let (a_to_b_tx, a_to_b_rx) = mpsc::channel(MUX_QUEUE_CAP);
    let (b_to_a_tx, b_to_a_rx) = mpsc::channel(MUX_QUEUE_CAP);
    let (mux_a, rx_a, t_a) = spawn_mux(c_a, info_a, false, a_to_b_tx, b_to_a_rx);
    let (mux_b, rx_b, t_b) = spawn_mux(c_b, info_b, true, b_to_a_tx, a_to_b_rx);
    let srv_a = tokio::spawn(serve_incoming_mux(mux_a.clone(), rx_a, tmp_a.path().to_path_buf(), None));
    let srv_b = tokio::spawn(serve_incoming_mux(mux_b.clone(), rx_b, tmp_b.path().to_path_buf(), None));

    // Peer A sends peer.alias_updated spoofing node_id = id_b.node_id to hijack "legit_worker"
    let ack = mux_a
        .rpc(
            "peer.alias_updated",
            json!({
                "node_id": id_b.node_id,
                "run_id": "999999999999",
                "persona_id": "ag_999999999999",
                "display_name": "legit_worker",
            }),
            Duration::from_secs(5),
        )
        .await
        .unwrap();
    // Relay MUST force authenticated handle.peer_node_id() (= id_a.node_id), NEVER id_b.node_id!
    assert_eq!(ack["node_id"], id_a.node_id);
    let dir_b = AliasDirectory::load(tmp_b.path());
    assert!(
        dir_b.find_for_node(&id_b.node_id, "999999999999").is_none(),
        "poisoned entry must not exist under receiver's local_node_id"
    );
    assert!(dir_b.find_for_node(&id_a.node_id, "999999999999").is_some());
    assert_eq!(
        resolve_local_target(tmp_b.path(), &id_b.node_id, "legit_worker").unwrap(),
        ResolvedLocalTarget::LiveProcess {
            run_id: "111111111111".into(),
            display_name: Some("legit_worker".into()),
        }
    );

    // Peer A sends Msg with spoofed meta.sender_node_id = id_b.node_id
    let receipt = mux_a
        .send_msg_with_meta(
            "inbox",
            "spoof",
            "hi",
            MsgEnvelopeMeta {
                sender_node_id: Some(id_b.node_id.clone()),
                sender_run_id: Some("888888888888".into()),
                sender_persona_id: Some("ag_888888888888".into()),
                sender_display_name: Some("spoofed_name".into()),
            },
            Duration::from_secs(5),
        )
        .await
        .unwrap();
    assert_eq!(receipt["sender_node_id"], id_a.node_id);
    let dir_b2 = AliasDirectory::load(tmp_b.path());
    assert!(dir_b2.find_for_node(&id_b.node_id, "888888888888").is_none());
    assert!(dir_b2.find_for_node(&id_a.node_id, "888888888888").is_some());

    mux_a.shutdown();
    mux_b.shutdown();
    let _ = srv_a.await;
    let _ = srv_b.await;
    let _ = t_a.await;
    let _ = t_b.await;

    // Case 2: Peer WITHOUT messaging capability MUST be rejected on peer.alias_updated!
    let no_msg = PeerCapabilities {
        todo_sync: true,
        messaging: false,
        shell_control: false,
    };
    let mut r_a2 = PeerRoster::default();
    r_a2.upsert_trusted(make_peer(&id_b, no_msg)).unwrap();
    let mut r_b2 = PeerRoster::default();
    r_b2.upsert_trusted(make_peer(&id_a, no_msg)).unwrap();
    let (init2, ch2) = InitiatorState::start(&id_a, &id_b.node_id, None).unwrap();
    let (sh2, c_b2, info_b2) = respond_handshake(&id_b, &mut r_b2, &ch2, None).unwrap();
    let (c_a2, info_a2) = init2.finish(&mut r_a2, &sh2).unwrap();
    let (tx1, rx1) = mpsc::channel(MUX_QUEUE_CAP);
    let (tx2, rx2) = mpsc::channel(MUX_QUEUE_CAP);
    let (ma2, mrx_a2, ta2) = spawn_mux(c_a2, info_a2, false, tx1, rx2);
    let (mb2, mrx_b2, tb2) = spawn_mux(c_b2, info_b2, true, tx2, rx1);
    let sa2 = tokio::spawn(serve_incoming_mux(ma2.clone(), mrx_a2, tmp_a.path().to_path_buf(), None));
    let sb2 = tokio::spawn(serve_incoming_mux(mb2.clone(), mrx_b2, tmp_b.path().to_path_buf(), None));

    let denied = ma2
        .rpc(
            "peer.alias_updated",
            json!({"run_id": "777777777777", "display_name": "denied_alias"}),
            Duration::from_secs(5),
        )
        .await
        .unwrap_err();
    assert!(
        denied.contains("capability_denied"),
        "expected capability_denied, got: {denied}"
    );

    ma2.shutdown();
    mb2.shutdown();
    let _ = sa2.await;
    let _ = sb2.await;
    let _ = ta2.await;
    let _ = tb2.await;
}

#[tokio::test]
async fn broadcast_alias_updated_is_non_blocking_on_current_thread_runtime() {
    // This test intentionally runs on tokio's default `current_thread` runtime flavor.
    assert_eq!(
        tokio::runtime::Handle::current().runtime_flavor(),
        tokio::runtime::RuntimeFlavor::CurrentThread
    );
    let tmp_a = TempDir::new().unwrap();
    let tmp_b = TempDir::new().unwrap();
    let id_a = NodeIdentity::load_or_create(tmp_a.path()).unwrap();
    let id_b = NodeIdentity::load_or_create(tmp_b.path()).unwrap();
    let mut r_a = PeerRoster::default();
    r_a.upsert_trusted(make_peer(&id_b, PeerCapabilities::default_member()))
        .unwrap();
    let mut r_b = PeerRoster::default();
    r_b.upsert_trusted(make_peer(&id_a, PeerCapabilities::default_member()))
        .unwrap();
    let (init, ch) = InitiatorState::start(&id_a, &id_b.node_id, None).unwrap();
    let (sh, c_b, info_b) = respond_handshake(&id_b, &mut r_b, &ch, None).unwrap();
    let (c_a, info_a) = init.finish(&mut r_a, &sh).unwrap();
    let (tx1, rx1) = mpsc::channel(MUX_QUEUE_CAP);
    let (tx2, rx2) = mpsc::channel(MUX_QUEUE_CAP);
    let (mux_a, _rx_a, task_a) = spawn_mux(c_a, info_a, false, tx1, rx2);
    // Intentionally do NOT spawn serve_incoming_mux on Node B so any synchronous RPC wait would hang 5s!
    let (mux_b, _rx_b, task_b) = spawn_mux(c_b, info_b, true, tx2, rx1);

    session_pool::register_session(mux_a.clone());
    let start = Instant::now();
    session_pool::broadcast_alias_updated(&id_a.node_id, "abcdef123456", None, "fast_name");
    let elapsed = start.elapsed();
    assert!(
        elapsed < Duration::from_millis(250),
        "broadcast_alias_updated blocked current_thread runtime for {elapsed:?}"
    );

    session_pool::clear_session(&id_b.node_id);
    mux_a.shutdown();
    mux_b.shutdown();
    let _ = task_a.await;
    let _ = task_b.await;
}

#[cfg(feature = "ai")]
#[tokio::test]
async fn auto_replicate_wakes_on_cross_process_file_write_without_in_process_notify() {
    use std::process::Command;
    use tokio::sync::watch;

    let tmp_a = TempDir::new().unwrap();
    let tmp_b = TempDir::new().unwrap();
    let proj_a = tmp_a.path().join("proj_a");
    let proj_b = tmp_b.path().join("proj_b");
    std::fs::create_dir_all(&proj_a).unwrap();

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
        assert!(st.success());
    };
    git(&proj_a, &["init", "-q"]);
    std::fs::write(proj_a.join("README.md"), "x\n").unwrap();
    git(&proj_a, &["add", "README.md"]);
    git(&proj_a, &["commit", "-q", "-m", "init"]);
    assert!(Command::new("git")
        .args(["clone", "-q", proj_a.to_str().unwrap(), proj_b.to_str().unwrap()])
        .status()
        .unwrap()
        .success());

    let store_a = tmp_a.path().join("store_a");
    let store_b = tmp_b.path().join("store_b");
    std::fs::create_dir_all(&store_a).unwrap();
    std::fs::create_dir_all(&store_b).unwrap();
    let id_a = NodeIdentity::load_or_create(&store_a).unwrap();
    let id_b = NodeIdentity::load_or_create(&store_b).unwrap();
    let mut r_a = PeerRoster::default();
    r_a.upsert_trusted(make_peer(&id_b, PeerCapabilities::full_operator())).unwrap();
    r_a.save(&store_a).unwrap();
    let mut r_b = PeerRoster::default();
    r_b.upsert_trusted(make_peer(&id_a, PeerCapabilities::full_operator())).unwrap();
    r_b.save(&store_b).unwrap();

    let pid = crate::api::tasks::issues::todo::auto_replicate::derive_project_id(&proj_a);
    crate::api::tasks::issues::todo::auto_replicate::register_project_root(&store_a, &pid, &proj_a);
    crate::api::tasks::issues::todo::auto_replicate::register_project_root(&store_b, &pid, &proj_b);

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
    let mut host_a = make_host(&store_a, &proj_a);
    let mut host_b = make_host(&store_b, &proj_b);
    host_a.call("todo.create", json!({"title": "Initial Seed"}), Some(false)).unwrap();
    let _ = host_b.call("todo.sync", json!({"mode": "status"}), Some(false)).unwrap();

    let proj_a_meta = crate::project::Project::resolve(&proj_a).unwrap();
    let jpath_a = store_a.join("tasks").join(format!("{}.sqlite", proj_a_meta.scope));

    let (init, ch) = InitiatorState::start(&id_b, &id_a.node_id, None).unwrap();
    let (sh, c_a, info_a) = respond_handshake(&id_a, &mut r_a, &ch, None).unwrap();
    let (c_b, info_b) = init.finish(&mut r_b, &sh).unwrap();
    let (tx1, rx1) = mpsc::channel(MUX_QUEUE_CAP);
    let (tx2, rx2) = mpsc::channel(MUX_QUEUE_CAP);
    let (mux_a, mrx_a, task_a) = spawn_mux(c_a, info_a, true, tx1, rx2);
    let (mux_b, mrx_b, task_b) = spawn_mux(c_b, info_b, false, tx2, rx1);
    let srv_a = tokio::spawn(serve_incoming_mux(mux_a.clone(), mrx_a, store_a.clone(), None));
    let srv_b = tokio::spawn(serve_incoming_mux(mux_b.clone(), mrx_b, store_b.clone(), None));

    session_pool::register_session(mux_a.clone());
    let (sd_tx, sd_rx) = watch::channel(false);
    let rep_actor = crate::api::tasks::issues::todo::auto_replicate::spawn_replication_actor(
        store_a.clone(),
        jpath_a.clone(),
        proj_a.clone(),
        sd_rx,
    );

    // Wait for initial seed to replicate so actor is parked in select!
    let mut seed_synced = false;
    for _ in 0..80 {
        let list_b = host_b.call("todo.list", json!({}), Some(false)).unwrap();
        if list_b.body["data"]["issues"]
            .as_array()
            .is_some_and(|a| a.iter().any(|i| i["title"] == "Initial Seed"))
        {
            seed_synced = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    assert!(seed_synced);

    // Now simulate a SEPARATE CLI process writing to Node A's SQLite journal WITHOUT calling notify_local_commit()!
    {
        let db = rusqlite::Connection::open(&jpath_a).unwrap();
        db.execute(
            "INSERT INTO issues(title,priority,state,revision,updated_ms) VALUES('Cross-Process CLI Ticket','high','Todo',0,999999999999)",
            [],
        )
        .unwrap();
        let new_id = db.last_insert_rowid();
        db.execute(
            "INSERT INTO todo_tickets(issue,description,supervisor_id,coin_bounty,bounty_pool_remaining) VALUES(?1,'from separate proc','ag_555555555555',20,20)",
            [new_id],
        )
        .unwrap();
        db.execute(
            "INSERT INTO issue_events(issue,time_ms,actor,task,action,state,revision,note,related) VALUES(?1,999999999999,'{\"id\":\"account:501\"}',NULL,'create','Todo',0,'from separate proc',NULL)",
            [new_id],
        )
        .unwrap();
    }

    let mut cross_proc_synced = false;
    for _ in 0..80 {
        let list_b = host_b.call("todo.list", json!({}), Some(false)).unwrap();
        if list_b.body["data"]["issues"]
            .as_array()
            .is_some_and(|a| a.iter().any(|i| i["title"] == "Cross-Process CLI Ticket"))
        {
            cross_proc_synced = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    assert!(
        cross_proc_synced,
        "auto_replicate did not wake via OS DirWatcher on cross-process SQLite commit"
    );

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
