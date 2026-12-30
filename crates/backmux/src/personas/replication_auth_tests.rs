//! Replication ingress never accepts action JSON as caller authority.
use crate::api::{CallerScope, Config, Host};
use crate::personas::store::PersonaStore;
use crate::personas::tests_economy_complete::{init_git_project, make_agent_host};
use serde_json::json;

#[test]
fn local_agent_cannot_mint_through_replication_or_forwarded_operator_claims() {
    let temp = tempfile::TempDir::new().unwrap();
    let store = temp.path().join("store");
    let project = temp.path().join("project");
    init_git_project(&project, "replication-auth");
    {
        let ledger = PersonaStore::open(&store, true).unwrap();
        ledger
            .create_persona("ag_111111111111", "worker_one", "operator")
            .unwrap();
        ledger
            .bind_active_lease("1111aaaa1111", "ag_111111111111", "node", None)
            .unwrap();
    }
    let mut host = make_agent_host(&store, &project, "1111aaaa1111", "worker_one");
    for (method, args) in [
        (
            "todo.cluster_rpc",
            json!({"op":"forward_mutation","payload":{"human":true,"actor":{"kind":"account","id":"operator"},"args":{"action":"review","review_score":5}}}),
        ),
        (
            "todo.sync",
            json!({"mode":"apply","events":[],"peer":"operator","cursor_seq":100}),
        ),
    ] {
        let reply = host.call(method, args, Some(false)).unwrap();
        assert_eq!(reply.body["error"]["code"], "forbidden", "{reply:?}");
    }
}

#[test]
fn authenticated_member_replication_does_not_grant_operator_governance() {
    let temp = tempfile::TempDir::new().unwrap();
    let store = temp.path().join("store");
    let project = temp.path().join("project");
    init_git_project(&project, "peer-scope");
    let mut config = Config {
        store_dir: store,
        caller: CallerScope {
            authenticated_peer: Some("verified-node".into()),
            cwd: Some(project),
            ..Default::default()
        },
        ..Default::default()
    };
    for operator in [false, true] {
        config.caller.operator = operator;
        let mut host = Host::open(config.clone()).unwrap();
        let status = host
            .call("persona.sync", json!({"mode":"status"}), Some(false))
            .unwrap();
        assert_eq!(status.body["status"], "ok", "{status:?}");
        let denied = host
            .call(
                "persona.set_role",
                json!({"target":"worker_one","role":"supervisor"}),
                Some(false),
            )
            .unwrap();
        assert_eq!(denied.body["error"]["code"], "forbidden", "{denied:?}");
        if !operator {
            for action in ["reopen", "review-assign"] {
                let reply = host.call("todo.sync", json!({"mode":"apply", "events":[{"action":action}]}), Some(false)).unwrap();
                assert_eq!(reply.body["error"]["code"], "forbidden", "{reply:?}");
            }
            let reply = host
                .call(
                    "todo.cluster_rpc",
                    json!({"op":"forward_mutation","payload":{
                "origin_node_id":"verified-node","human":true,"actor":{"id":"operator"}}}),
                    Some(false),
                )
                .unwrap();
            assert_eq!(reply.body["error"]["code"], "forbidden", "{reply:?}");
        }
        let reply = host
            .call(
                "todo.cluster_rpc",
                json!({"op":"forward_mutation","payload":{
            "origin_node_id":"spoofed-node","human":false}}),
                Some(false),
            )
            .unwrap();
        assert_eq!(reply.body["error"]["code"], "forbidden", "{reply:?}");
    }
}
