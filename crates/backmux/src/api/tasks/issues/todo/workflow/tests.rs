use super::*;
use std::os::unix::fs::PermissionsExt;

#[test]
fn campaign_scope_intersects_ids_labels_and_recursive_parent() {
    let tmp = tempfile::tempdir().unwrap();
    std::fs::set_permissions(tmp.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    let j = open(&tmp.path().join("scope.sqlite"), true).unwrap();
    let actor = json!({"id":"test"});
    for row in [
        json!({"title":"Campaign", "labels":["campaign"]}),
        json!({"title":"Scoped", "parent":1, "labels":["campaign", "rust"]}),
        json!({"title":"Legacy", "labels":["legacy"]}),
        json!({"title":"Nested", "parent":2, "labels":["campaign", "web"]}),
        json!({"title":"Blocked by label", "parent":1, "labels":["campaign", "rust", "hold"]}),
    ] {
        j.write_ticket(true, &row, &actor, true).unwrap();
    }
    let text = "---\ntracker:\n  kind: backmux\n  include_ids: [2, 4, 5]\n  required_labels: [campaign, 'rust|web', '!hold']\n  parent_id: 1\n---\nTask\n";
    let flow = parse(
        text,
        "test",
        tmp.path(),
        &json!({"tickets":"2,3,4,5", "labels":"campaign"}),
        None,
        true,
    )
    .unwrap();
    let routed = (1..=5)
        .filter(|id| j.route(*id, &flow.tracker).unwrap().is_some())
        .collect::<Vec<_>>();
    assert_eq!(routed, vec![2, 4]);
    let narrower = parse(
        text,
        "test",
        tmp.path(),
        &json!({"tickets":[4], "labels":"web"}),
        None,
        true,
    )
    .unwrap();
    assert!(!narrower.tracker.in_scope(&j, 2).unwrap());
    assert!(narrower.tracker.in_scope(&j, 4).unwrap());
    assert_eq!(j.summary(3).unwrap()["state"], "Todo");
    assert_eq!(
        j.db.query_row("SELECT count(*) FROM todo_runs", [], |r| r.get::<_, i64>(0))
            .unwrap(),
        0
    );
}

#[test]
fn invalid_scope_cannot_silently_dispatch_every_ticket() {
    let tmp = tempfile::tempdir().unwrap();
    let text = "---\ntracker:\n  kind: backmux\n---\nTask\n";
    for args in [
        json!({"tickets":""}),
        json!({"tickets":[]}),
        json!({"tickets":"1,garbage"}),
        json!({"tickets":[0]}),
        json!({"labels":[]}),
        json!({"labels":"campaign|"}),
        json!({"labels":"!"}),
    ] {
        assert!(parse(text, "test", tmp.path(), &args, None, true).is_err());
    }
    for scope in ["include_ids: [0]", "parent_id: -1"] {
        let text = format!("---\ntracker:\n  kind: backmux\n  {scope}\n---\nTask\n");
        assert!(parse(&text, "test", tmp.path(), &json!({}), None, true).is_err());
    }
}
