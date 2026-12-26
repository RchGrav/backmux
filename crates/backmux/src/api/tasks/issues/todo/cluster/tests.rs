//! Deterministic 3-node (`wsl`, `mac`, `pi`) cluster tests for `BM-51`.
use crate::api::{CallerScope, Config, Host};
use super::super::open;
use super::certs::{sign_transfer_old, verify_quorum_cert, verify_transfer_cert, VoterEntry};
use super::schema::{export_chain, load_or_init_meta, save_meta, verify_hash_chain};
use super::transport::with_test_rpc_hook;
use crate::peer_mesh::identity::NodeIdentity;
use serde_json::{json, Value};
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::os::unix::fs::DirBuilderExt;
use std::path::PathBuf;
use std::rc::Rc;
use tempfile::TempDir;

struct Node {
    alias: &'static str,
    node_id: String,
    _dir: TempDir,
    store: PathBuf,
    proj: PathBuf,
}

impl Node {
    fn new(alias: &'static str) -> Self {
        let dir = TempDir::new().unwrap();
        let store = dir.path().join("store");
        let proj = dir.path().join("proj");
        std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(store.join("tasks"))
            .unwrap();
        std::fs::create_dir_all(proj.join(".git")).unwrap();
        std::fs::create_dir_all(proj.join(".backmux")).unwrap();
        std::fs::write(
            proj.join(".backmux/project.toml"),
            "id = \"5274b1df-60da-49bb-a27b-03153a7e3652\"\nname = \"Backmux\"\n",
        )
        .unwrap();
        let mut id = NodeIdentity::load_or_create(&store).unwrap();
        id.set_alias(alias).unwrap();
        id.save(&store).unwrap();
        Self {
            alias,
            node_id: id.node_id,
            _dir: dir,
            store,
            proj,
        }
    }

    fn host(&self) -> Host {
        Host::open(Config {
            session_id: format!("test-{}", self.alias),
            store_dir: self.store.clone(),
            control: true,
            verbs: vec!["acp".into(), "manager".into(), "run".into(), "stop".into()],
            caller: CallerScope {
                operator: true,
                local_account: true,
                cwd: Some(self.proj.clone()),
                ..Default::default()
            },
            ..Default::default()
        })
        .unwrap()
    }

    fn call(&self, method: &str, args: Value) -> Value {
        let mut h = self.host();
        let reply = h.call(method, args, None).unwrap();
        reply.body
    }

    fn voter(&self) -> VoterEntry {
        let id = NodeIdentity::load(&self.store).unwrap();
        VoterEntry {
            node_id: id.node_id,
            alias: id.alias,
            public_key_b64: id.public_key_b64,
        }
    }

    fn db_path(&self) -> PathBuf {
        std::fs::read_dir(self.store.join("tasks"))
            .unwrap()
            .flatten()
            .map(|e| e.path())
            .find(|p| p.extension().and_then(|s| s.to_str()) == Some("sqlite"))
            .expect("sqlite db")
    }
}

fn enroll_cluster(nodes: &[&Node]) {
    let voters: Vec<VoterEntry> = nodes.iter().map(|n| n.voter()).collect();
    let master = nodes[0];
    for n in nodes {
        let _ = n.call("todo.master", json!({ "mode": "status" }));
        let j = open(&n.db_path(), true).unwrap();
        let mut meta = load_or_init_meta(&j, &n.store, None).unwrap();
        meta.cluster_scope = "5274b1df-60da-49bb-a27b-03153a7e3652".into();
        meta.master_node_id = master.node_id.clone();
        meta.master_alias = master.alias.to_string();
        meta.epoch = 1;
        meta.demoted_at_epoch = 0;
        meta.voters = voters.clone();
        meta.witness_lease_until_ms = if n.node_id == master.node_id {
            super::super::now() + 60_000
        } else {
            0
        };
        save_meta(&j, &meta).unwrap();
    }
}

fn make_mesh_hook(
    nodes: &[&Node],
    blocked: Rc<RefCell<HashSet<(String, String)>>>,
    from: &str,
) -> impl Fn(&str, &str, Value) -> std::result::Result<Value, String> + 'static {
    let mut map: HashMap<String, (PathBuf, PathBuf)> = HashMap::new();
    for n in nodes {
        map.insert(n.node_id.clone(), (n.store.clone(), n.proj.clone()));
        map.insert(n.alias.to_string(), (n.store.clone(), n.proj.clone()));
    }
    let from_s = from.to_string();
    move |peer: &str, method: &str, params: Value| {
        if blocked.borrow().contains(&(from_s.clone(), peer.to_string())) {
            return Err(format!("partitioned: {from_s} -> {peer}"));
        }
        let Some((store, proj)) = map.get(peer) else {
            return Err(format!("unknown mock peer {peer}"));
        };
        let mut h = Host::open(Config {
            session_id: "peer-rpc".into(),
            store_dir: store.clone(),
            control: false,
            caller: CallerScope {
                operator: true,
                local_account: true,
                cwd: Some(proj.clone()),
                ..Default::default()
            },
            ..Default::default()
        })
        .map_err(|e| format!("{e:?}"))?;
        let r = h.call(method, params, Some(false)).map_err(|e| format!("{e:?}"))?;
        if r.body["status"] != "ok" {
            return Err(r.body["error"]["message"].as_str().unwrap_or("rpc err").to_string());
        }
        Ok(r.body["data"].clone())
    }
}

#[test]
fn planned_handoff_forward_create_and_hash_chain_recovery() {
    let wsl = Node::new("wsl");
    let mac = Node::new("mac");
    let pi = Node::new("pi");
    enroll_cluster(&[&wsl, &mac, &pi]);
    let blocked = Rc::new(RefCell::new(HashSet::new()));

    // 1. Replica `mac` forwards create to master `wsl` -> single canonical BM-1.
    let hook_mac = make_mesh_hook(&[&wsl, &mac, &pi], Rc::clone(&blocked), "mac");
    let created = with_test_rpc_hook(hook_mac, || {
        mac.call("todo.create", json!({ "title": "Single ID ticket", "priority": "high" }))
    });
    assert_eq!(created["status"], "ok", "{created}");
    assert_eq!(created["data"]["issue"]["id"], 1);

    // 2. Planned handoff wsl (e=1) -> mac (e=2).
    let hook_wsl = make_mesh_hook(&[&wsl, &mac, &pi], Rc::clone(&blocked), "wsl");
    let xfer = with_test_rpc_hook(hook_wsl, || {
        wsl.call("todo.master", json!({ "mode": "set", "peer": mac.node_id }))
    });
    assert_eq!(xfer["status"], "ok", "{xfer}");
    assert_eq!(xfer["data"]["epoch"], 2);
    assert_eq!(xfer["data"]["master_node_id"], mac.node_id);

    // Verify old master `wsl` refuses direct local writes without forwarding -> forwards to mac!
    let hook_wsl2 = make_mesh_hook(&[&wsl, &mac, &pi], Rc::clone(&blocked), "wsl");
    let created2 = with_test_rpc_hook(hook_wsl2, || {
        wsl.call("todo.create", json!({ "title": "Second ticket via mac master" }))
    });
    assert_eq!(created2["status"], "ok", "{created2}");
    assert_eq!(created2["data"]["issue"]["id"], 2);

    // 3. `pi` recovers full hash chain from `mac` and verifies every link.
    let hook_pi = make_mesh_hook(&[&wsl, &mac, &pi], Rc::clone(&blocked), "pi");
    let rec = with_test_rpc_hook(hook_pi, || {
        pi.call("todo.master", json!({ "mode": "recover", "peer": mac.node_id }))
    });
    assert_eq!(rec["status"], "ok", "{rec}");
    assert_eq!(rec["data"]["epoch"], 2);
    assert_eq!(rec["data"]["events_verified"], 2);

    // Tampering with an event breaks verify_hash_chain.
    let j = open(&pi.db_path(), true).unwrap();
    let mut chain = export_chain(&j).unwrap();
    verify_hash_chain(&chain).unwrap();
    chain[0].note = "tampered".into();
    assert!(verify_hash_chain(&chain).is_err());

    // Transfer cert rejects epoch jump != 1.
    let id_w = NodeIdentity::load(&wsl.store).unwrap();
    let bad = sign_transfer_old(&id_w, "s", 1, 3, &mac.node_id, 0, "00", 1).unwrap();
    assert!(verify_transfer_cert(&bad, &[wsl.voter(), mac.voter()]).is_err());
}

#[test]
fn partition_quorum_promotion_witness_fence_and_competing_votes() {
    let wsl = Node::new("wsl");
    let mac = Node::new("mac");
    let pi = Node::new("pi");
    enroll_cluster(&[&wsl, &mac, &pi]);
    let blocked = Rc::new(RefCell::new(HashSet::new()));

    // Partition wsl away from {mac, pi}.
    for target in [&mac.node_id, &pi.node_id] {
        blocked.borrow_mut().insert(("wsl".into(), target.clone()));
    }
    blocked.borrow_mut().insert(("mac".into(), wsl.node_id.clone()));
    blocked.borrow_mut().insert(("pi".into(), wsl.node_id.clone()));

    // Expire wsl's witness lease: isolated old master MUST refuse writes!
    {
        let j = open(&wsl.db_path(), true).unwrap();
        let mut meta = load_or_init_meta(&j, &wsl.store, None).unwrap();
        meta.witness_lease_until_ms = 1;
        save_meta(&j, &meta).unwrap();
    }
    let hook_wsl = make_mesh_hook(&[&wsl, &mac, &pi], Rc::clone(&blocked), "wsl");
    let fenced = with_test_rpc_hook(hook_wsl, || {
        wsl.call("todo.create", json!({ "title": "Split brain write" }))
    });
    assert_eq!(fenced["status"], "error");
    assert!(
        fenced["error"]["message"].as_str().unwrap_or("").contains("master_fenced"),
        "expected master_fenced, got {fenced}"
    );

    // `mac` wins 2-of-3 quorum promotion (mac + pi) at epoch 2.
    let hook_mac = make_mesh_hook(&[&wsl, &mac, &pi], Rc::clone(&blocked), "mac");
    let promo = with_test_rpc_hook(hook_mac, || {
        mac.call("todo.master", json!({ "mode": "promote" }))
    });
    assert_eq!(promo["status"], "ok", "{promo}");
    assert_eq!(promo["data"]["epoch"], 2);
    assert_eq!(promo["data"]["master_node_id"], mac.node_id);
    let qc = serde_json::from_value(promo["data"]["certificate"].clone()).unwrap();
    verify_quorum_cert(&qc, &[wsl.voter(), mac.voter(), pi.voter()]).unwrap();

    // Competing promotion by `pi` at epoch 2 (before seeing epoch 2 announcement) fails because pi already voted for mac!
    {
        let j = open(&pi.db_path(), true).unwrap();
        let mut meta = load_or_init_meta(&j, &pi.store, None).unwrap();
        meta.epoch = 1;
        save_meta(&j, &meta).unwrap();
    }
    let hook_pi = make_mesh_hook(&[&wsl, &mac, &pi], Rc::clone(&blocked), "pi");
    let competing = with_test_rpc_hook(hook_pi, || {
        pi.call("todo.master", json!({ "mode": "promote" }))
    });
    assert_eq!(competing["status"], "error", "competing promotion must fail: {competing}");
}

#[test]
fn offline_checkout_lease_pending_checkin_draft_and_stale_write_fencing() {
    let wsl = Node::new("wsl");
    let mac = Node::new("mac");
    let pi = Node::new("pi");
    enroll_cluster(&[&wsl, &mac, &pi]);
    let blocked = Rc::new(RefCell::new(HashSet::new()));

    // Master creates BM-1 and `mac` checks it out (lease_gen = 1).
    let created = wsl.call("todo.create", json!({ "title": "Offline ticket" }));
    assert_eq!(created["status"], "ok");
    let hook_mac_on = make_mesh_hook(&[&wsl, &mac, &pi], Rc::clone(&blocked), "mac");
    let co = with_test_rpc_hook(hook_mac_on, || {
        mac.call("todo.checkout", json!({ "id": 1 }))
    });
    assert_eq!(co["status"], "ok", "{co}");
    assert_eq!(co["data"]["lease_gen"], 1);
    // Sync BM-1 down to mac before disconnect.
    let hook_mac_sync = make_mesh_hook(&[&wsl, &mac, &pi], Rc::clone(&blocked), "mac");
    let synced = with_test_rpc_hook(hook_mac_sync, || {
        mac.call("todo.sync", json!({ "peer": wsl.node_id, "direction": "pull" }))
    });
    assert_eq!(synced["status"], "ok", "{synced}");

    // Disconnect `mac` from `wsl`.
    blocked.borrow_mut().insert(("mac".into(), wsl.node_id.clone()));

    // Offline human create -> DRAFT-* queued in outbox (no colliding local ID).
    let hook_mac_off = make_mesh_hook(&[&wsl, &mac, &pi], Rc::clone(&blocked), "mac");
    let draft = with_test_rpc_hook(hook_mac_off, || {
        mac.call("todo.create", json!({ "title": "Offline draft issue" }))
    });
    assert_eq!(draft["status"], "ok", "{draft}");
    assert_eq!(draft["data"]["draft"], true);
    assert!(draft["data"]["identifier"].as_str().unwrap().starts_with("DRAFT-"));

    // Offline leased update requesting "Done" is capped to "PendingCheckin".
    let hook_mac_off2 = make_mesh_hook(&[&wsl, &mac, &pi], Rc::clone(&blocked), "mac");
    let upd = with_test_rpc_hook(hook_mac_off2, || {
        mac.call("todo.update", json!({ "id": 1, "action": "state", "state": "Done" }))
    });
    assert_eq!(upd["status"], "ok", "{upd}");
    assert_eq!(upd["data"]["state"], "PendingCheckin");
    assert_eq!(upd["data"]["capped_from_state"], "Done");
    assert_eq!(upd["data"]["queued"], true);

    // Master force-unlocks BM-1 (bumping lease_gen -> 2) while mac is offline!
    let ul = wsl.call("todo.unlock", json!({ "id": 1, "force": true }));
    assert_eq!(ul["status"], "ok", "{ul}");
    assert_eq!(ul["data"]["lease_gen"], 2);

    // Reconnect `mac` and reconcile outbox: DRAFT-* becomes BM-2, stale BM-1 update is FENCED!
    blocked.borrow_mut().clear();
    let hook_mac_re = make_mesh_hook(&[&wsl, &mac, &pi], Rc::clone(&blocked), "mac");
    let rec = with_test_rpc_hook(hook_mac_re, || {
        mac.call("todo.master", json!({ "mode": "reconcile" }))
    });
    assert_eq!(rec["status"], "ok", "{rec}");
    assert_eq!(rec["data"]["reconciled"], 1);
    assert_eq!(rec["data"]["fenced"], 1);

    // Live BM-1 on master stays "Todo" (not clobbered!) and has an audit comment.
    let shown = wsl.call("todo.show", json!({ "id": 1 }));
    assert_eq!(shown["data"]["issue"]["state"], "Todo");
    let comments = shown["data"]["comments"].as_array().unwrap();
    assert!(comments.iter().any(|c| c["body"].as_str().unwrap_or("").contains("Fenced stale offline update")));
    // DRAFT-* was assigned canonical BM-2 on master.
    let draft_on_master = wsl.call("todo.show", json!({ "id": 2 }));
    assert_eq!(draft_on_master["data"]["issue"]["title"], "Offline draft issue");
}
