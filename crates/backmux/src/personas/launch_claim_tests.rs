use super::super::{PersonaRoleTier, PersonaStatus};
use super::*;
use rusqlite::OptionalExtension;
use tempfile::tempdir;

fn seed(path: &Path, role: PersonaRoleTier, coins: i64, tickets: u64) {
    let store = PersonaStore::open(path, true).unwrap();
    store
        .create_persona("ag_111111111111", "ready_worker", "operator")
        .unwrap();
    store.db.execute("UPDATE personas SET role_tier=?1,total_coins=?2,evaluated_tickets=?3,status='eligible',prev_session_end_ms=1",
        params![role.as_str(),coins,tickets]).unwrap();
}
fn reserve(path: &Path, explicit: Option<&str>) -> Result<PersonaLaunchReservation, String> {
    preclaim_persona_for_launch(path, "node", None, None, explicit, None, None, Some(7))
}
#[test]
fn worker_return_never_spends_or_awards_experience_before_verified_work() {
    let tmp = tempdir().unwrap();
    seed(tmp.path(), PersonaRoleTier::Worker, 20, 1);
    for n in 0..2 {
        let res = reserve(tmp.path(), None).unwrap();
        assert!(res.reincarnated);
        assert_eq!(res.account.total_coins, 20);
        assert_eq!(res.account.reincarnations, 0);
        let run = format!("{n:012x}");
        finalize_persona_launch(tmp.path(), &res, &run, None).unwrap();
        let store = PersonaStore::open(tmp.path(), false).unwrap();
        let uid: String = store
            .db
            .query_row(
                "SELECT session_uid FROM persona_active_leases WHERE run_id=?1",
                [&run],
                |r| r.get(0),
            )
            .unwrap();
        assert!(uid.starts_with(&format!("node:{run}:")));
        store.transaction(|| store.release_lease(&run)).unwrap();
        let acct = store.get_by_id("ag_111111111111").unwrap().unwrap();
        assert_eq!(acct.total_coins, 20);
        assert_eq!(acct.reincarnations, 0);
        assert_eq!(acct.status, PersonaStatus::Eligible);
    }
    let store = PersonaStore::open(tmp.path(), false).unwrap();
    assert_eq!(
        store
            .db
            .query_row(
                "SELECT COUNT(DISTINCT session_uid) FROM persona_sessions",
                [],
                |r| r.get::<_, i64>(0)
            )
            .unwrap(),
        2
    );
}
#[test]
fn sibling_leases_share_one_session_and_last_exit_closes_it() {
    let tmp = tempdir().unwrap();
    let res = reserve(tmp.path(), None).unwrap();
    assert!(!res.reincarnated);
    finalize_persona_launch(tmp.path(), &res, "111111111111", None).unwrap();
    let store = PersonaStore::open(tmp.path(), false).unwrap();
    store
        .db
        .execute(
            "UPDATE persona_active_leases SET harness_thread_id='shared'",
            [],
        )
        .unwrap();
    store
        .transaction(|| {
            store.bind_active_lease_with_pid(
                "222222222222",
                &res.account.persona_id,
                "node",
                Some("shared"),
                None,
            )
        })
        .unwrap();
    assert_eq!(
        store
            .db
            .query_row(
                "SELECT COUNT(DISTINCT session_uid) FROM persona_active_leases",
                [],
                |r| r.get::<_, i64>(0)
            )
            .unwrap(),
        1
    );
    store
        .transaction(|| store.release_lease("111111111111"))
        .unwrap();
    assert!(store
        .db
        .query_row("SELECT ended_ms FROM persona_sessions", [], |r| r
            .get::<_, Option<i64>>(0))
        .unwrap()
        .is_none());
    store
        .transaction(|| store.release_lease("222222222222"))
        .unwrap();
    assert!(store
        .db
        .query_row("SELECT ended_ms FROM persona_sessions", [], |r| r
            .get::<_, Option<i64>>(0))
        .unwrap()
        .is_some());
}
#[test]
fn explicit_upper_tier_auto_return_and_retirement_are_enforced() {
    for role in [PersonaRoleTier::Reviewer, PersonaRoleTier::Supervisor] {
        let tmp = tempdir().unwrap();
        seed(tmp.path(), role, 0, 0);
        let res = reserve(tmp.path(), Some("ready_worker")).unwrap();
        assert!(res.reincarnated);
        assert_eq!(res.account.reincarnations, 0);
        rollback_persona_launch(tmp.path(), res);
        let store = PersonaStore::open(tmp.path(), false).unwrap();
        store
            .db
            .execute("UPDATE personas SET retired_by_operator=1", [])
            .unwrap();
        drop(store);
        assert!(reserve(tmp.path(), Some("ready_worker")).is_err());
    }
    let tmp = tempdir().unwrap();
    seed(tmp.path(), PersonaRoleTier::Worker, 9, 1);
    assert!(reserve(tmp.path(), Some("ready_worker")).is_err());
}
#[test]
fn failed_spawn_rolls_back_only_provisional_session_and_preserves_metrics() {
    let tmp = tempdir().unwrap();
    seed(tmp.path(), PersonaRoleTier::Worker, 20, 1);
    let res = reserve(tmp.path(), None).unwrap();
    let provisional = res.prov_run_id.clone();
    rollback_persona_launch(tmp.path(), res);
    let store = PersonaStore::open(tmp.path(), false).unwrap();
    assert!(store.resolve_active_run(&provisional).unwrap().is_none());
    assert!(store
        .db
        .query_row("SELECT session_uid FROM persona_sessions", [], |r| r
            .get::<_, String>(0))
        .optional()
        .unwrap()
        .is_none());
    let a = store.resolve("ready_worker").unwrap().unwrap();
    assert_eq!(a.total_coins, 20);
    assert_eq!(a.reincarnations, 0);
    assert_eq!(a.status, PersonaStatus::Eligible);
    assert!(!a.is_returned_session);
}
#[test]
fn new_names_are_valid_collision_checked_pairs_while_historical_names_resolve() {
    let tmp = tempdir().unwrap();
    let store = PersonaStore::open(tmp.path(), true).unwrap();
    store
        .create_persona("ag_111111111111", "valid_name", "operator")
        .unwrap();
    store
        .create_persona("ag_222222222222", "historical_123456789", "operator")
        .unwrap();
    let (_, available) = fresh_identity(&store, Some("fresh_name")).unwrap();
    assert_eq!(available, "fresh_name");
    for requested in [
        Some("valid_name"),
        Some("invalid123_name"),
        Some("toolongword_name"),
        None,
    ] {
        let (_, name) = fresh_identity(&store, requested).unwrap();
        assert!(super::super::perks::valid_custom_alias(&name));
        assert_ne!(name, "valid_name");
    }
    assert!(store.resolve("historical_123456789").unwrap().is_some());
}
