//! v2 transport tests: downgrade refusal, audit-only legacy events, and provenance.
use super::{provenance::Verifier, sync_with_peer};
use crate::peer_mesh::{
    identity::NodeIdentity,
    roster::{PeerCapabilities, PeerRoster, TrustedPeer},
};
use crate::personas::store::PersonaStore;
use serde_json::{json, Value};
use std::path::Path;

fn incoming(kind: &str, seq: i64) -> Value {
    json!({"origin_store_id":"foreign-store", "origin_seq":seq, "seq":seq,
        "tx_id":format!("foreign-{seq}"), "ts_ms":100, "kind":kind,
        "persona_id":"ag_fixture", "counterparty_id":null, "project_id":"project-a",
        "issue_id":1, "amount":99999, "delta_heat":100,
        "actor_id":"account:operator", "memo":"sync fixture", "payload_json":null})
}
fn apply(store: &PersonaStore, events: Vec<Value>, cursor: i64) -> Result<Value, String> {
    store.apply_delta(&json!({"peer":"foreign", "events":events, "cursor_seq":cursor}))
}
fn enroll(dir: &Path, own: &NodeIdentity, operator: bool) {
    let mut roster = PeerRoster::default();
    roster
        .upsert_trusted(TrustedPeer {
            alias: "fixture-peer".into(),
            node_id: own.node_id.clone(),
            public_key_b64: own.public_key_b64.clone(),
            key_epoch: own.key_epoch,
            capabilities: if operator {
                PeerCapabilities::full_operator()
            } else {
                PeerCapabilities::default_member()
            },
            ssh_target: None,
            remote_cwd: None,
            wss_url: None,
            tls_trust: Default::default(),
            added_ms: 1,
            last_seen_ms: 1,
        })
        .unwrap();
    roster.save(dir).unwrap();
}
fn signed_event(store: &PersonaStore, kind: &str) -> Value {
    store
        .create_persona("ag_fixture", "fixture", "account:operator")
        .unwrap();
    let seq = store
        .append_event(
            kind,
            "ag_fixture",
            None,
            None,
            None,
            0,
            0,
            "account:operator",
            Some("role assignment"),
            Some("{\"role\":\"reviewer\"}"),
        )
        .unwrap();
    store.seal_honor_event(seq).unwrap();
    store.pull_delta(seq - 1, 1, None).unwrap()["events"][0].clone()
}

#[test]
fn old_peer_is_rejected_before_export_or_local_cursor_creation() {
    let tmp = tempfile::TempDir::new().unwrap();
    let absent = tmp.path().join("not-created");
    for status in [json!({}), json!({"persona_sync_version":1})] {
        let mut calls = 0;
        let error = sync_with_peer(&absent, "old-node", "both", |request| {
            calls += 1;
            assert_eq!(request["mode"], "status");
            Ok(status.clone())
        })
        .unwrap_err();
        assert!(error.starts_with("peer_upgrade_required"));
        assert_eq!(calls, 1);
        assert!(!absent.exists());
    }
}

#[test]
fn unknown_event_rolls_back_batch_and_cursor() {
    let tmp = tempfile::TempDir::new().unwrap();
    let store = PersonaStore::open(tmp.path(), true).unwrap();
    let error = apply(
        &store,
        vec![
            incoming("PersonaCreated", 1),
            incoming("FutureHonorKind", 2),
        ],
        2,
    )
    .unwrap_err();
    assert!(error.starts_with("unsupported_persona_event"));
    assert!(store.get_by_id("ag_fixture").unwrap().is_none());
    assert_eq!(store.sync_status().unwrap()["latest_seq"], 0);
    assert!(store.sync_status().unwrap()["cursors"]
        .as_array()
        .unwrap()
        .is_empty());
}

#[test]
fn legacy_currency_perks_and_reentry_remain_inert_audit_records() {
    let tmp = tempfile::TempDir::new().unwrap();
    let store = PersonaStore::open(tmp.path(), true).unwrap();
    let kinds = [
        "PersonaCreated",
        "TicketCoinAward",
        "IntegrityInvestigationAward",
        "PeerGiftTransfer",
        "PerkPurchaseDebit",
        "AliasChanged",
        "ProjectReentryDebit",
        "DrawSkipDecay",
        "PersonaConsolidated",
    ];
    let events = kinds
        .iter()
        .enumerate()
        .map(|(i, kind)| incoming(kind, i as i64 + 1))
        .collect::<Vec<_>>();
    assert_eq!(apply(&store, events.clone(), 9).unwrap()["applied"], 9);
    assert_eq!(apply(&store, events, 9).unwrap()["skipped"], 9);
    let values:(i64,i64,i64,i64)=store.db.query_row(
        "SELECT coin_balance,reincarnations,completed_tickets,recency_heat FROM personas WHERE persona_id='ag_fixture'",
        [],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?))).unwrap();
    assert_eq!(values, (0, 0, 0, 0));
    assert_eq!(store.sync_status().unwrap()["latest_seq"], 9);
}

#[test]
fn excluded_origin_still_uses_bounded_export_pages() {
    let tmp = tempfile::TempDir::new().unwrap();
    let store = PersonaStore::open(tmp.path(), true).unwrap();
    for offset in [0, 500] {
        apply(
            &store,
            (1..=500)
                .map(|i| incoming("PersonaCreated", offset + i))
                .collect(),
            offset + 500,
        )
        .unwrap();
    }
    let page = store.pull_delta(0, 5, Some("foreign-store")).unwrap();
    assert_eq!(page["next_seq"], 5);
    assert_eq!(page["has_more"], true);
    assert!(page["events"].as_array().unwrap().is_empty());
}

#[test]
fn governance_requires_enrolled_operator_signature_and_binds_payload() {
    let source = tempfile::TempDir::new().unwrap();
    let target = tempfile::TempDir::new().unwrap();
    let src = PersonaStore::open(source.path(), true).unwrap();
    let dst = PersonaStore::open(target.path(), true).unwrap();
    let ev = signed_event(&src, "HonorRoleSet");
    let identity = NodeIdentity::load(source.path()).unwrap();
    assert!(Verifier::load(&dst).unwrap().verify(&ev).is_err());
    enroll(target.path(), &identity, false);
    let error = Verifier::load(&dst).unwrap().verify(&ev).unwrap_err();
    assert!(error.contains("operator-enrolled"));
    enroll(target.path(), &identity, true);
    let verifier = Verifier::load(&dst).unwrap();
    verifier.verify(&ev).unwrap();
    for field in [
        "persona_id",
        "kind",
        "origin_store_id",
        "actor_id",
        "payload_json",
    ] {
        let mut altered = ev.clone();
        altered[field] = json!("tampered");
        assert!(
            verifier.verify(&altered).is_err(),
            "unsigned change to {field}"
        );
    }
    let mut altered = ev.clone();
    altered["origin_seq"] = json!(999);
    assert!(verifier.verify(&altered).is_err());
}

#[test]
fn self_asserted_operator_and_peer_fields_cannot_authorize_governance() {
    let tmp = tempfile::TempDir::new().unwrap();
    let store = PersonaStore::open(tmp.path(), true).unwrap();
    let mut event = incoming("HonorRoleSet", 1);
    event["payload_json"] = json!("{\"role\":\"supervisor\",\"operator\":true}");
    event["provenance"] = json!({"node_id":"claimed-node","key_epoch":1,"signature":"forged"});
    let error = apply(&store, vec![event], 1).unwrap_err();
    assert!(error.contains("not an enrolled peer"));
    assert_eq!(store.sync_status().unwrap()["latest_seq"], 0);
    assert!(store.sync_status().unwrap()["cursors"]
        .as_array()
        .unwrap()
        .is_empty());
}

#[test]
fn signed_review_transport_accepts_member_but_not_unknown_origin() {
    let source = tempfile::TempDir::new().unwrap();
    let target = tempfile::TempDir::new().unwrap();
    let src = PersonaStore::open(source.path(), true).unwrap();
    let dst = PersonaStore::open(target.path(), true).unwrap();
    let ev = signed_event(&src, "HonorReview");
    assert!(Verifier::load(&dst).unwrap().verify(&ev).is_err());
    let identity = NodeIdentity::load(source.path()).unwrap();
    enroll(target.path(), &identity, false);
    Verifier::load(&dst).unwrap().verify(&ev).unwrap();
}

fn sealed_fixture(
    store: &PersonaStore,
    kind: &str,
    target: &str,
    ts: i64,
    mut payload: Value,
) -> Value {
    let seq = store
        .append_event(
            kind,
            target,
            None,
            None,
            None,
            0,
            0,
            "account:operator",
            None,
            Some("{}"),
        )
        .unwrap();
    payload["ts_ms"] = json!(ts);
    payload["origin_store_id"] = json!(store.local_store_id().unwrap());
    payload["origin_seq"] = json!(seq);
    store
        .db
        .execute(
            "UPDATE persona_events SET ts_ms=?1,payload_json=?2 WHERE seq=?3",
            rusqlite::params![ts, payload.to_string(), seq],
        )
        .unwrap();
    store.seal_honor_event(seq).unwrap();
    store.pull_delta(seq - 1, 1, None).unwrap()["events"][0].clone()
}

#[test]
fn signed_whammy_and_review_permutations_converge_on_both_sides_of_marker() {
    let source = tempfile::TempDir::new().unwrap();
    let a = tempfile::TempDir::new().unwrap();
    let b = tempfile::TempDir::new().unwrap();
    let src = PersonaStore::open(source.path(), true).unwrap();
    src.create_persona("builder", "builder", "operator")
        .unwrap();
    src.create_persona("supervisor", "supervisor", "operator")
        .unwrap();
    src.honor_set_role("supervisor", "supervisor", "operator")
        .unwrap();
    let initial = src.pull_delta(0, 100, None).unwrap();
    let review = |uid: &str, score: u8| {
        json!({"review_uid":uid,"origin_ticket_id":format!("origin:{uid}"),
        "target_root_id":"builder","supervisor_id":"supervisor","attempt_epoch":0,
        "submission_rev":uid,"score":score,"note":"Verified regression tests and implementation evidence"})
    };
    let old = sealed_fixture(&src, "HonorReview", "builder", 100, review("old", 5));
    let reset1 = sealed_fixture(
        &src,
        "SupervisorWhammy",
        "supervisor",
        150,
        json!({"reason":"Earlier confirmed escape"}),
    );
    let reset2 = sealed_fixture(
        &src,
        "SupervisorWhammy",
        "supervisor",
        200,
        json!({"reason":"Later confirmed escape"}),
    );
    let new = sealed_fixture(&src, "HonorReview", "builder", 300, review("new", 4));
    let own = NodeIdentity::load(source.path()).unwrap();
    for (dir, order) in [
        (
            a.path(),
            vec![old.clone(), reset1.clone(), reset2.clone(), new.clone()],
        ),
        (b.path(), vec![new, reset2, old, reset1]),
    ] {
        enroll(dir, &own, true);
        let store = PersonaStore::open(dir, true).unwrap();
        apply(&store, initial["events"].as_array().unwrap().clone(), 3).unwrap();
        for (i, event) in order.iter().enumerate() {
            apply(&store, vec![event.clone()], i as i64 + 4).unwrap();
        }
        assert_eq!(apply(&store, order, 7).unwrap()["skipped"], 4);
        let sup = store.get_by_id("supervisor").unwrap().unwrap();
        assert_eq!(
            (sup.total_coins, sup.evaluated_tickets, sup.whammy_count),
            (10, 1, 2)
        );
        let worker = store.get_by_id("builder").unwrap().unwrap();
        assert_eq!((worker.total_coins, worker.evaluated_tickets), (36, 2));
    }
}

#[test]
fn readonly_legacy_schema_reports_unrated_without_schema_or_file_mutation() {
    let tmp = tempfile::TempDir::new().unwrap();
    let dir = tmp.path().join("personas");
    use std::os::unix::fs::DirBuilderExt;
    std::fs::DirBuilder::new().mode(0o700).create(&dir).unwrap();
    let path = dir.join("ledger.sqlite");
    let db = rusqlite::Connection::open(&path).unwrap();
    db.execute_batch("CREATE TABLE personas(persona_id TEXT PRIMARY KEY,display_name TEXT,
        is_custom_name INTEGER DEFAULT 0,custom_color INTEGER,status TEXT,consolidated_into TEXT,
        coin_balance INTEGER DEFAULT 0,lifetime_earned_coins INTEGER DEFAULT 0,
        gifted_coins_received INTEGER DEFAULT 0,gifted_coins_sent INTEGER DEFAULT 0,
        reincarnations INTEGER DEFAULT 0,projects_count INTEGER DEFAULT 0,completed_tickets INTEGER DEFAULT 0,
        supervisor_commendations INTEGER DEFAULT 0,recency_heat INTEGER DEFAULT 0,
        skip_streak INTEGER DEFAULT 0,last_selected_seq INTEGER DEFAULT 0,created_ms INTEGER DEFAULT 0,
        updated_ms INTEGER DEFAULT 0);
        INSERT INTO personas(persona_id,display_name,status,coin_balance,reincarnations,completed_tickets) VALUES('legacy','legacy','eligible',999,90,80);").unwrap();
    drop(db);
    let before = std::fs::read(&path).unwrap();
    let store = PersonaStore::open_readonly(tmp.path()).unwrap().unwrap();
    let account = store.get_by_id("legacy").unwrap().unwrap();
    assert_eq!(
        (
            account.total_coins,
            account.evaluated_tickets,
            account.last_review_score
        ),
        (0, 0, None)
    );
    assert_eq!((account.reincarnations,account.completed_tickets),(0,0));
    assert_eq!(store.leaderboard(true,false,true,10).unwrap().len(),1);
    assert_eq!(store.list_all().unwrap().len(),1);
    drop(store);
    assert_eq!(std::fs::read(&path).unwrap(), before);
    assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1);
}
