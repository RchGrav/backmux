//! #133/#160 compatibility boundaries replaced by #225 non-spendable honor.
//! The assertion-by-assertion migration is recorded in docs/honor-sync-test-migration.md.
use super::cli::parse_agents_cli;
use super::store::PersonaStore;
use super::tests_economy_complete::{init_git_project, make_agent_host, make_human_host};
use crate::peer_mesh::{
    identity::NodeIdentity,
    roster::{PeerCapabilities, PeerRoster, TrustedPeer},
};
use serde_json::{json, Value};
use std::path::Path;
use tempfile::TempDir;

#[test]
fn retired_perks_cannot_spend_or_assign_and_retained_identity_tools_are_free() {
    let tmp = TempDir::new().unwrap();
    let store_dir = tmp.path().join("store");
    let project = tmp.path().join("project");
    init_git_project(&project, "honor-retired-perks");
    {
        let store = PersonaStore::open(&store_dir, true).unwrap();
        store
            .create_persona("ag_111111111111", "starter_one", "account:501")
            .unwrap();
        store
            .create_persona("ag_222222222222", "teammate_two", "account:501")
            .unwrap();
        store
            .bind_active_lease("1111aaaa1111", "ag_111111111111", "local", None)
            .unwrap();
    }
    let mut agent = make_agent_host(&store_dir, &project, "1111aaaa1111", "starter_one");
    for (method, params) in [
        ("persona.award", json!({"target":"starter_one","coins":200})),
        (
            "persona.transfer",
            json!({"from":"starter_one","to":"teammate_two","coins":15}),
        ),
        ("persona.perk", json!({"perk":"custom_color","color":220})),
        (
            "persona.perk",
            json!({"perk":"team_emblem","team":"sentinel_corps","emblem":"🛡"}),
        ),
        (
            "persona.perk",
            json!({"perk":"preferred_ticket_claim","issue":1}),
        ),
        (
            "persona.perk",
            json!({"perk":"independent_project","project":"prototype"}),
        ),
        (
            "persona.perk",
            json!({"perk":"scratch_creation","project":"benchmark"}),
        ),
        ("persona.economy", json!({})),
    ] {
        let out = agent.call(method, params, Some(false)).unwrap();
        assert_eq!(out.body["error"]["code"], "deprecated_action", "{out:?}");
    }
    for verb in [
        "color",
        "team",
        "gift",
        "transfer",
        "claim-ticket",
        "propose-independent",
        "award",
    ] {
        let request = parse_agents_cli(&[verb.into()]).unwrap();
        let rejected = agent
            .call(&request.method, request.params, Some(false))
            .unwrap();
        assert_eq!(
            rejected.body["error"]["code"], "deprecated_action",
            "retired CLI {verb}: {rejected:?}"
        );
    }
    let rename = parse_agents_cli(&["rename".into(), "iron_falcon".into()]).unwrap();
    let renamed = agent
        .call(&rename.method, rename.params, Some(false))
        .unwrap();
    assert_eq!(renamed.body["status"], "ok", "{renamed:?}");
    assert_eq!(
        renamed.body["data"]["persona"]["display_name"],
        "iron_falcon"
    );
    assert_eq!(renamed.body["data"]["persona"]["total_coins"], 0);
    let workspace = parse_agents_cli(&["workspace".into(), "--self".into()]).unwrap();
    let first = agent
        .call(&workspace.method, workspace.params.clone(), Some(false))
        .unwrap();
    assert_eq!(first.body["status"], "ok", "{first:?}");
    assert_eq!(first.body["data"]["created"], true);
    assert_eq!(first.body["data"]["persona"]["total_coins"], 0);
    let path = Path::new(first.body["data"]["workspace_dir"].as_str().unwrap());
    assert!(path.join("README.md").is_file());
    assert!(path.ends_with("workspaces/ag_111111111111"));
    let second = agent
        .call(&workspace.method, workspace.params, Some(false))
        .unwrap();
    assert_eq!(second.body["data"]["created"], false);
    assert_eq!(second.body["data"]["persona"]["total_coins"], 0);
    let store = PersonaStore::open_readonly(&store_dir).unwrap().unwrap();
    for id in ["ag_111111111111", "ag_222222222222"] {
        let account = store.get_by_id(id).unwrap().unwrap();
        assert_eq!(account.total_coins, 0);
        assert_eq!(account.evaluated_tickets, 0);
        assert_eq!(account.completed_tickets, 0);
    }
}

fn enroll(dir: &Path, other: &Path) {
    let own = NodeIdentity::load_or_create(other).unwrap();
    let mut roster = PeerRoster::default();
    roster
        .upsert_trusted(TrustedPeer {
            alias: "sync-peer".into(),
            node_id: own.node_id,
            public_key_b64: own.public_key_b64,
            key_epoch: own.key_epoch,
            capabilities: PeerCapabilities::full_operator(),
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

/// Construct genuine signed journal events, with the same transaction boundary as
/// formal review ingestion. Coins are derived solely by the review projector.
fn reviewed(store: &PersonaStore, persona: &str, ticket: &str, score: u8, revision: &str, ts: i64) {
    store.transaction(|| {
        let mut payload=json!({"review_uid":format!("{ticket}:{revision}:{ts}"),
            "origin_ticket_id":ticket,"target_root_id":persona,"attempt_epoch":0,
            "submission_rev":revision,"score":score,"note":"Verified concrete regression coverage and implementation evidence",
            "project_id":"git:proj_x","project_label":"ProjX","issue_id":1});
        let seq=store.append_event("HonorReview",persona,None,Some("git:proj_x"),Some(1),0,0,
            "account:operator",None,Some(&payload.to_string()))?;
        payload["ts_ms"]=json!(ts);
        payload["origin_store_id"]=json!(store.local_store_id()?);
        payload["origin_seq"]=json!(seq);
        store.db.execute("UPDATE persona_events SET ts_ms=?1,payload_json=?2 WHERE seq=?3",
            rusqlite::params![ts,payload.to_string(),seq]).map_err(|e|e.to_string())?;
        store.seal_honor_event(seq)?;
        let event=store.pull_delta(seq-1,1,None)?["events"][0].clone();
        store.apply_honor_event(&event)
    }).unwrap();
}

#[test]
fn signed_cross_store_reviews_converge_idempotently_without_leaking_diaries() {
    let tmp = TempDir::new().unwrap();
    let a = tmp.path().join("store-a");
    let b = tmp.path().join("store-b");
    let project = tmp.path().join("project");
    init_git_project(&project, "honor-signed-sync");
    {
        let sa = PersonaStore::open(&a, true).unwrap();
        let sb = PersonaStore::open(&b, true).unwrap();
        sa.create_persona("ag_111111111111", "regal_fleet", "account:501")
            .unwrap();
        sb.create_persona("ag_222222222222", "pi_ranger", "account:501")
            .unwrap();
        sa.bind_active_lease("aaaa11112222", "ag_111111111111", "node_a", None)
            .unwrap();
        reviewed(&sa, "ag_111111111111", "origin:1", 4, "rev-first", 100);
        reviewed(&sb, "ag_222222222222", "origin:2", 4, "rev-second", 101);
        sa.record_self_note(
            "git:proj_x",
            "ag_111111111111",
            "Private project X evidence.",
            "ag_111111111111",
        )
        .unwrap();
    }
    enroll(&a, &b);
    enroll(&b, &a);
    let mut untrusted = make_agent_host(&a, &project, "aaaa11112222", "regal_fleet");
    let denied = untrusted
        .call("persona.sync", json!({"mode":"status"}), Some(false))
        .unwrap();
    assert_eq!(denied.body["error"]["code"], "forbidden");
    let call_b = |payload: Value| -> Result<Value, String> {
        let mut host = make_human_host(&b, &project);
        let reply = host
            .call("persona.sync", payload, Some(false))
            .map_err(|e| e.to_string())?;
        assert_eq!(reply.body["status"], "ok", "{reply:?}");
        Ok(reply.body["data"].clone())
    };
    let first = super::sync::sync_with_peer(&a, "node_b", "both", call_b).unwrap();
    assert!(first["pulled_applied"].as_u64().unwrap() >= 2);
    assert!(first["pushed_applied"].as_u64().unwrap() >= 3);
    {
        let sa = PersonaStore::open(&a, false).unwrap();
        let sb = PersonaStore::open(&b, false).unwrap();
        reviewed(&sb, "ag_111111111111", "origin:3", 1, "failed-rev", 200);
        reviewed(&sa, "ag_111111111111", "origin:3", 5, "passed-rev", 300);
        // A second positive SHA on the same attempt must never add another sample.
        reviewed(&sb, "ag_111111111111", "origin:1", 5, "rebased-first", 400);
    }
    super::sync::sync_with_peer(&a, "node_b", "both", call_b).unwrap();
    let repeat = super::sync::sync_with_peer(&a, "node_b", "both", call_b).unwrap();
    assert_eq!(repeat["pulled_applied"], 0);
    assert_eq!(repeat["pushed_applied"], 0);
    for dir in [&a, &b] {
        let store = PersonaStore::open_readonly(dir).unwrap().unwrap();
        let main = store.get_by_id("ag_111111111111").unwrap().unwrap();
        assert_eq!(main.total_coins, 32); // +10, -4, +26; duplicate +26 discarded.
        assert_eq!(main.evaluated_tickets, 2);
        assert_eq!(
            main.completed_tickets, 0,
            "reviewing alone does not accept Done"
        );
        assert_eq!(main.mark_counts, [0, 1, 0, 0, 1, 1]);
        assert!(store
            .read_project_notes(&main.persona_id, Some("git:proj_y"))
            .unwrap()
            .is_empty());
        assert_eq!(
            store
                .read_project_notes(&main.persona_id, Some("git:proj_x"))
                .unwrap()
                .len(),
            1
        );
        let other = store.get_by_id("ag_222222222222").unwrap().unwrap();
        assert_eq!(other.total_coins, 10);
        assert_eq!(other.evaluated_tickets, 1);
    }
}
