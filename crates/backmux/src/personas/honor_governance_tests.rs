use crate::personas::{store::PersonaStore, PersonaRoleTier};
use serde_json::{json, Value};
use tempfile::TempDir;
fn fixture() -> (TempDir, PersonaStore) {
    let temp = TempDir::new().unwrap();
    let store = PersonaStore::open(temp.path(), true).unwrap();
    for id in ["a", "b", "c", "untouched"] {
        store.create_persona(id, id, "operator").unwrap();
    }
    (temp, store)
}
fn event(kind: &str, target: &str, other: Option<&str>, ts: i64) -> Value {
    json!({"kind":kind,"persona_id":target,"counterparty_id":other,"ts_ms":ts,"origin_store_id":"test","origin_seq":ts})
}
fn apply(store: &PersonaStore, event: &Value, p: &Value) {
    store
        .transaction(|| store.apply_honor_governance(event, p))
        .unwrap();
}

#[test]
fn concurrent_consolidation_orders_have_identical_canonical_root() {
    let e1 = event("HonorConsolidated", "a", Some("b"), 10);
    let e2 = event("HonorConsolidated", "a", Some("c"), 20);
    for order in [[&e1, &e2], [&e2, &e1]] {
        let (_temp, store) = fixture();
        for ev in order {
            apply(&store, ev, &json!({"role":"worker"}));
        }
        for id in ["a", "b", "c"] {
            assert_eq!(store.review_root(id).unwrap(), "c");
        }
        assert_eq!(store.review_root("untouched").unwrap(), "untouched");
    }
    let inverse = event("HonorConsolidated", "b", Some("a"), 20);
    for order in [[&e1, &inverse], [&inverse, &e1]] {
        let (_temp, store) = fixture();
        for ev in order {
            apply(&store, ev, &json!({"role":"worker"}));
        }
        assert_eq!(store.review_root("a").unwrap(), "b");
        assert_eq!(store.review_root("b").unwrap(), "b");
    }
}

#[test]
fn role_retirement_and_whammy_replay_converges_across_consolidation() {
    let events = [
        (
            event("HonorRoleSet", "a", None, 200),
            json!({"role":"supervisor"}),
        ),
        (
            event("HonorConsolidated", "a", Some("b"), 100),
            json!({"role":"worker"}),
        ),
        (
            event("HonorRetired", "a", None, 50),
            json!({"retired":true}),
        ),
        (
            event("HonorRetired", "b", None, 150),
            json!({"retired":false}),
        ),
        (
            event("SupervisorWhammy", "a", None, 250),
            json!({"reason":"verified regression"}),
        ),
        (
            event("SupervisorWhammy", "b", None, 300),
            json!({"reason":"another regression"}),
        ),
    ];
    for order in [[0, 1, 2, 3, 4, 5], [5, 4, 3, 2, 1, 0], [1, 3, 5, 0, 4, 2]] {
        let (_temp, store) = fixture();
        for i in order {
            apply(&store, &events[i].0, &events[i].1);
        }
        let p = store.resolve_root_account("a").unwrap();
        assert_eq!(p.persona_id, "b");
        assert_eq!(p.role_tier, PersonaRoleTier::Supervisor);
        assert!(!p.retired_by_operator);
        assert_eq!(p.whammy_count, 2);
        assert_eq!(
            store
                .db
                .query_row(
                    "SELECT ts_ms FROM persona_whammy_markers WHERE persona_root_id='b'",
                    [],
                    |r| r.get::<_, i64>(0)
                )
                .unwrap(),
            300
        );
        assert_eq!(p.rating(), None);
    }
}

#[test]
fn consolidation_reorders_existing_review_projection_and_preserves_baseline_identity() {
    for reverse in [false, true] {
        let (_temp, store) = fixture();
        store.transaction(||store.apply_review_payload(&json!({"review_uid":"review:1","origin_ticket_id":"ticket:1","target_root_id":"a","attempt_epoch":0,"submission_rev":"sha","score":4,"note":"Verified all requirements","ts_ms":1,"origin_store_id":"review","origin_seq":1}))).unwrap();
        let early = event("HonorConsolidated", "a", Some("b"), 10);
        let late = event("HonorConsolidated", "a", Some("c"), 20);
        for ev in if reverse {
            [&late, &early]
        } else {
            [&early, &late]
        } {
            apply(&store, ev, &json!({"role":"worker"}));
        }
        assert_eq!(store.get_by_id("c").unwrap().unwrap().total_coins, 10);
        assert_eq!(store.get_by_id("c").unwrap().unwrap().evaluated_tickets, 1);
        for id in ["a", "b"] {
            assert_eq!(store.get_by_id(id).unwrap().unwrap().total_coins, 0);
        }
    }
    let (_temp, store) = fixture();
    store
        .db
        .execute(
            "UPDATE personas SET consolidated_into='b',status='consolidated' WHERE persona_id='a'",
            [],
        )
        .unwrap();
    apply(
        &store,
        &event("HonorRoleSet", "a", None, 20),
        &json!({"role":"reviewer"}),
    );
    assert_eq!(store.review_root("a").unwrap(), "b");
    assert_eq!(
        store.get_by_id("b").unwrap().unwrap().role_tier,
        PersonaRoleTier::Reviewer
    );
}
