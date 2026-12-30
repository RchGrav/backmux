use crate::personas::store::PersonaStore;
use rusqlite::{params, StatementStatus};
use serde_json::{json, Value};
use tempfile::TempDir;

fn fixture() -> (TempDir, PersonaStore) {
    let dir = TempDir::new().unwrap();
    let store = PersonaStore::open(dir.path(), true).unwrap();
    for id in ["builder", "reviewer", "supervisor", "other"] {
        store.create_persona(id, id, "operator").unwrap();
    }
    (dir, store)
}
fn review(uid: &str, score: i64, revision: &str, ts: i64) -> Value {
    json!({"review_uid":uid,"origin_ticket_id":"test:1","target_root_id":"builder","attempt_epoch":0,"submission_rev":revision,"score":score,"note":"Verified complete isolated regression coverage","ts_ms":ts,"origin_store_id":"test","origin_seq":ts,"reviewer_id":"reviewer","supervisor_id":"supervisor"})
}
fn causal(uid: &str, pass: &str, ts: i64) -> Value {
    let mut p = review(uid, 1, "buggy", ts);
    p["invalidates_review_uid"] = json!(pass);
    p["invalidation_authority"] = json!("operator");
    p
}
fn apply(store: &PersonaStore, p: &Value) {
    store.transaction(|| store.apply_review_payload(p)).unwrap();
}
fn assert_revoked_without_extra_coins(store: &PersonaStore) {
    assert!(!store.honor_review_accepted("pass").unwrap());
    let p = store.get_by_id("builder").unwrap().unwrap();
    assert_eq!((p.total_coins, p.evaluated_tickets), (8, 1));
    assert_eq!(
        store
            .get_by_id("reviewer")
            .unwrap()
            .unwrap()
            .escaped_defects,
        1
    );
    assert_eq!(
        store
            .db
            .query_row("SELECT score FROM persona_reviews WHERE score<3", [], |r| r
                .get::<_, i64>(0))
            .unwrap(),
        2
    );
}

#[test]
fn noncredit_causal_fact_revokes_and_repair_accepts_without_reminting() {
    let (_dir, store) = fixture();
    apply(&store, &review("pass", 4, "buggy", 100));
    apply(&store, &review("noncausal", 2, "buggy", 200));
    let invalidation = causal("causal", "pass", 300);
    apply(&store, &invalidation);
    apply(&store, &invalidation);
    assert_revoked_without_extra_coins(&store);
    assert_eq!(
        store.review_receipt(&invalidation).unwrap()["canonical"],
        false
    );
    let repaired = review("repair", 3, "fixed", 400);
    apply(&store, &repaired);
    assert!(store.honor_review_accepted("repair").unwrap());
    assert_revoked_without_extra_coins(&store);
    assert_eq!(
        store
            .get_by_id("builder")
            .unwrap()
            .unwrap()
            .last_review_score,
        Some(3)
    );
}

#[test]
fn causal_facts_survive_every_import_order_and_late_noncausal_winner() {
    let p = review("pass", 4, "buggy", 100);
    let n = review("noncausal", 2, "buggy", 200);
    let c = causal("causal", "pass", 300);
    for order in [
        [&p, &n, &c],
        [&p, &c, &n],
        [&n, &p, &c],
        [&n, &c, &p],
        [&c, &p, &n],
        [&c, &n, &p],
    ] {
        let (_dir, store) = fixture();
        for p in order {
            apply(&store, p);
        }
        assert_revoked_without_extra_coins(&store);
        apply(&store, &n);
        assert_revoked_without_extra_coins(&store);
    }
}

#[test]
fn operator_pass_without_reviewer_is_still_revoked() {
    let (_dir, store) = fixture();
    let mut p = review("pass", 4, "buggy", 100);
    p["reviewer_id"] = Value::Null;
    apply(&store, &p);
    apply(&store, &review("noncausal", 2, "buggy", 200));
    apply(&store, &causal("causal", "pass", 300));
    assert!(!store.honor_review_accepted("pass").unwrap());
    assert_eq!(
        store
            .db
            .query_row(
                "SELECT COUNT(*) FROM persona_honor_invalidations",
                [],
                |r| r.get::<_, i64>(0)
            )
            .unwrap(),
        0
    );
    assert_eq!(store.get_by_id("builder").unwrap().unwrap().total_coins, 8);
}

#[test]
fn referenced_formal_pass_keeps_escape_evidence_after_another_positive_wins() {
    let (_dir, store) = fixture();
    apply(&store, &review("superseded", 4, "buggy", 150));
    apply(&store, &causal("causal-old", "superseded", 200));
    assert_eq!(
        store
            .get_by_id("reviewer")
            .unwrap()
            .unwrap()
            .escaped_defects,
        1
    );
    apply(&store, &review("earliest", 4, "buggy", 100));
    assert!(!store.honor_review_accepted("superseded").unwrap());
    assert!(store.honor_review_accepted("earliest").unwrap());
    assert!(store
        .honor_review_revocation("superseded")
        .unwrap()
        .is_some());
    assert_eq!(
        store
            .get_by_id("reviewer")
            .unwrap()
            .unwrap()
            .escaped_defects,
        1
    );
    apply(&store, &causal("causal-exact", "earliest", 250));
    assert!(!store.honor_review_accepted("earliest").unwrap());
    assert_eq!(
        store
            .get_by_id("reviewer")
            .unwrap()
            .unwrap()
            .escaped_defects,
        2
    );
    assert_eq!(
        store
            .db
            .query_row(
                "SELECT COUNT(*) FROM persona_honor_revocation_facts",
                [],
                |r| r.get::<_, i64>(0)
            )
            .unwrap(),
        2
    );
}

#[test]
fn exact_scope_and_bound_supervisor_authority_are_required() {
    let (_dir, store) = fixture();
    apply(&store, &review("pass", 4, "buggy", 100));
    for (field, value) in [
        ("target_root_id", json!("other")),
        ("origin_ticket_id", json!("test:2")),
        ("attempt_epoch", json!(1)),
        ("submission_rev", json!("other")),
        ("score", json!(3)),
        ("invalidation_authority", json!("reviewer")),
    ] {
        let mut p = causal("bad", "pass", 200);
        p[field] = value;
        assert!(
            store
                .transaction(|| store.apply_review_payload(&p))
                .is_err(),
            "accepted bad {field}"
        );
    }
    let mut p = causal("bad-supervisor", "pass", 201);
    p["invalidation_authority"] = json!("supervisor");
    assert!(store
        .transaction(|| store.apply_review_payload(&p))
        .is_err());
    p["reviewer_id"] = json!("supervisor");
    apply(&store, &p);
    assert!(!store.honor_review_accepted("pass").unwrap());
    assert_eq!(
        store
            .db
            .query_row(
                "SELECT COUNT(*) FROM persona_honor_revocation_facts",
                [],
                |r| r.get::<_, i64>(0)
            )
            .unwrap(),
        1
    );
}

#[test]
fn unresolved_reference_does_not_revoke_a_different_artifact_when_it_arrives() {
    let (_dir, store) = fixture();
    apply(&store, &causal("pending", "future", 200));
    apply(&store, &review("future", 4, "different", 100));
    assert!(store.honor_review_accepted("future").unwrap());
    assert_eq!(
        store
            .get_by_id("reviewer")
            .unwrap()
            .unwrap()
            .escaped_defects,
        0
    );
}

#[test]
fn consolidation_preserves_exact_causal_fact_and_reviewer_integrity() {
    for earlier_other in [false, true] {
        let (_dir, store) = fixture();
        apply(&store, &review("pass", 4, "buggy", 100));
        apply(&store, &review("noncausal", 2, "buggy", 200));
        apply(&store, &causal("causal", "pass", 300));
        if earlier_other {
            let mut p = review("other-pass", 4, "buggy", 50);
            p["target_root_id"] = json!("other");
            apply(&store, &p);
        }
        store.transaction(||{store.db.execute("UPDATE personas SET consolidated_into='other',status='consolidated' WHERE persona_id='builder'",[]).map_err(|e|e.to_string())?;store.replay_consolidated_roots("builder","other")}).unwrap();
        assert!(!store.honor_review_accepted("pass").unwrap());
        assert_eq!(
            store
                .get_by_id("reviewer")
                .unwrap()
                .unwrap()
                .escaped_defects,
            1
        );
        assert_eq!(store.get_by_id("other").unwrap().unwrap().total_coins, 8);
        if earlier_other {
            assert!(store.honor_review_accepted("other-pass").unwrap());
        }
    }
}

#[test]
fn migration_recovers_hidden_causal_evidence_once_without_changing_coin_history() {
    let (dir, store) = fixture();
    apply(&store, &review("pass", 4, "buggy", 100));
    apply(&store, &review("noncausal", 2, "buggy", 200));
    apply(&store, &causal("causal", "pass", 300));
    let unrelated = store.get_by_id("other").unwrap().unwrap();
    store.db.execute_batch("DELETE FROM persona_honor_revocation_facts;DELETE FROM persona_honor_invalidations;UPDATE personas SET escaped_defects=0 WHERE persona_id='reviewer';DELETE FROM persona_honor_migrations WHERE migration='independent-causal-revocations-v1';").unwrap();
    drop(store);
    let store = PersonaStore::open(dir.path(), true).unwrap();
    assert_revoked_without_extra_coins(&store);
    assert_eq!(store.get_by_id("other").unwrap().unwrap(), unrelated);
    let changes = store.db.total_changes();
    store.migrate_honor_revocations().unwrap();
    assert_eq!(store.db.total_changes(), changes);
    drop(store);
    let store = PersonaStore::open(dir.path(), true).unwrap();
    assert_revoked_without_extra_coins(&store);
}

#[test]
fn revocation_reference_probe_is_bounded_with_unrelated_history_growth() {
    let (_dir, store) = fixture();
    apply(&store, &review("pass", 4, "buggy", 100));
    apply(&store, &causal("causal", "pass", 300));
    let mut costs = Vec::new();
    for rows in [100, 10_000] {
        store
            .db
            .execute(
                "DELETE FROM persona_honor_revocation_facts WHERE failed_review_uid<>'causal'",
                [],
            )
            .unwrap();
        store.db.execute("WITH RECURSIVE n(v) AS(VALUES(1) UNION ALL SELECT v+1 FROM n WHERE v<?1) INSERT INTO persona_honor_revocation_facts SELECT 'unrelated-'||v,'other-pass-'||v,'builder','other-ticket-'||v,0,'other','operator' FROM n",[rows]).unwrap();
        let mut q = store.db.prepare(super::REVOCATION_SQL).unwrap();
        let winner: String = q.query_row(params!["pass"], |r| r.get(0)).unwrap();
        assert_eq!(winner, "causal");
        assert_eq!(q.get_status(StatementStatus::FullscanStep), 0);
        costs.push(q.get_status(StatementStatus::VmStep));
    }
    assert!(
        costs[1] <= costs[0] + 10,
        "100 facts: {}; 10,000 facts: {}",
        costs[0],
        costs[1]
    );
}

#[cfg(feature = "http")]
#[test]
fn signed_reordered_causal_candidates_revoke_independently_of_coin_winner() {
    use crate::peer_mesh::{
        identity::NodeIdentity,
        roster::{PeerCapabilities, PeerRoster, TrustedPeer},
    };
    let (source, src) = fixture();
    let initial = src.pull_delta(0, 4, None).unwrap()["events"]
        .as_array()
        .unwrap()
        .clone();
    let mut events = Vec::new();
    for mut p in [
        review("pass", 4, "buggy", 100),
        review("noncausal", 2, "buggy", 200),
        causal("causal", "pass", 300),
    ] {
        let seq = src
            .append_event(
                "HonorReview",
                "builder",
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
        p["origin_store_id"] = json!(src.local_store_id().unwrap());
        p["origin_seq"] = json!(seq);
        src.db
            .execute(
                "UPDATE persona_events SET ts_ms=?1,payload_json=?2 WHERE seq=?3",
                params![p["ts_ms"].as_i64(), p.to_string(), seq],
            )
            .unwrap();
        src.seal_honor_event(seq).unwrap();
        events.push(src.pull_delta(seq - 1, 1, None).unwrap()["events"][0].clone());
    }
    let identity = NodeIdentity::load(source.path()).unwrap();
    for order in [[0, 1, 2], [2, 0, 1]] {
        let dst = TempDir::new().unwrap();
        let mut roster = PeerRoster::default();
        roster
            .upsert_trusted(TrustedPeer {
                alias: "source".into(),
                node_id: identity.node_id.clone(),
                public_key_b64: identity.public_key_b64.clone(),
                key_epoch: identity.key_epoch,
                capabilities: PeerCapabilities::full_operator(),
                ssh_target: None,
                remote_cwd: None,
                wss_url: None,
                tls_trust: Default::default(),
                added_ms: 1,
                last_seen_ms: 1,
            })
            .unwrap();
        roster.save(dst.path()).unwrap();
        let store = PersonaStore::open(dst.path(), true).unwrap();
        store
            .apply_delta(&json!({"peer":"source","events":initial,"cursor_seq":4}))
            .unwrap();
        for i in order {
            store
                .apply_delta(&json!({"peer":"source","events":[events[i]],"cursor_seq":7}))
                .unwrap();
        }
        assert_revoked_without_extra_coins(&store);
        assert_eq!(
            store
                .apply_delta(&json!({"peer":"source","events":events,"cursor_seq":7}))
                .unwrap()["skipped"],
            3
        );
    }
}

#[test]
fn multiple_causal_observations_converge_to_one_escape_for_the_same_formal_pass() {
    for reverse in [false, true] {
        let (_dir, store) = fixture();
        apply(&store, &review("pass", 4, "buggy", 100));
        let a = causal("a-causal", "pass", 300);
        let z = causal("z-causal", "pass", 200);
        for p in if reverse { [&a, &z] } else { [&z, &a] } {
            apply(&store, p);
        }
        assert_eq!(
            store
                .get_by_id("reviewer")
                .unwrap()
                .unwrap()
                .escaped_defects,
            1
        );
        assert_eq!(store.db.query_row("SELECT failed_review_uid FROM persona_honor_invalidations WHERE invalidated_review_uid='pass'",[],|r|r.get::<_,String>(0)).unwrap(),"a-causal");
    }
}
