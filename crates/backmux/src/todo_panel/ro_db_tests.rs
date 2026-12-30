//! The TUI read-only detail path must retain the Todo API's authors and links.
use super::RoDb;
use crate::api::{self, CallerScope};
use crate::project::Project;
use crate::vault::Vault;
use serde_json::{json, Value};
use std::fs;

fn call(host: &mut api::Host, tool: &str, args: Value) -> Value {
    let reply = host.call(tool, args, None).unwrap();
    assert_eq!(reply.body["status"], "ok", "{tool}: {}", reply.body);
    reply.body["data"].clone()
}

#[test]
fn readonly_details_preserve_api_authors_comments_attachments_and_links() {
    let dir = tempfile::tempdir().unwrap();
    let store = dir.path().join("store");
    let project = dir.path().join("project");
    fs::create_dir_all(project.join(".git")).unwrap();
    let mut host = api::Host::open(api::Config {
        store_dir: store.clone(),
        session_id: "tui-parity-client".into(),
        caller: CallerScope {
            operator: true, local_account: true, cwd: Some(project.clone()),
            ..Default::default()
        },
        ..Default::default()
    }).unwrap();
    let source = call(&mut host, "todo.create", json!({"title":"Proposal", "note":"Review this proposal"}))["issue"]["id"].as_i64().unwrap();
    let followup = call(&mut host, "todo.create", json!({"title":"Follow-up", "related":source}))["issue"]["id"].as_i64().unwrap();
    let secret = "test-detail-secret-0123456789";
    call(&mut host, "todo.update", json!({"id":source, "action":"comment", "note":format!("Decision: accepted {secret}")}));
    call(&mut host, "todo.update", json!({"id":source, "action":"attach", "url":"https://example.test/proposal", "note":"Proposal attachment"}));
    call(&mut host, "todo.update", json!({"id":followup, "action":"block", "related":source}));
    let scope = Project::resolve(&project).unwrap().scope;
    let mut ro = RoDb::new(store.clone(), project, scope);
    for id in [source, followup] {
        let expected = call(&mut host, "todo.show", json!({"id":id, "limit":50}));
        let (actual, _) = ro.load_detail(id).expect("read-only detail path must succeed");
        assert!(ro.is_connected());
        for field in ["events", "comments", "attachments", "related", "blocked_by", "blocks", "latest"] {
            assert_eq!(actual[field], expected[field], "{field} parity for ticket {id}");
        }
    }
    let (actual, _) = ro.load_detail(source).unwrap();
    assert_eq!(actual["related"], json!([followup]));
    assert_eq!(actual["blocks"], json!([followup]));
    assert!(actual["comments"][0]["actor"]["id"].is_string());
    assert_eq!(actual["attachments"][0]["title"], "Proposal attachment");
    let mut vault = Vault::open(store.join("vault")).unwrap();
    vault.set("detail-test", secret).unwrap();
    let (masked, _) = ro.load_detail(source).unwrap();
    assert!(!masked.to_string().contains(secret), "new detail fields must be masked");
}
