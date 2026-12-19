use super::*;
use crate::api::{CallerScope, Config};
use std::path::Path;

fn config(store: &Path, project: &Path, user: bool) -> Config {
    Config {
        store_dir: store.into(),
        caller: CallerScope {
            cwd: Some(project.into()),
            local_account: user,
            ..Default::default()
        },
        ..Default::default()
    }
}

fn call(r: &Runner<'_>, name: &str, x: Value) -> Value {
    r.config.validate(name, &x).unwrap();
    r.issue(name, &x).unwrap().body["data"].clone()
}

fn update(r: &Runner<'_>, action: &str, note: &str) -> Value {
    call(
        r,
        "issue.update",
        json!({"id":1,"action":action,"note":note}),
    )["issue"]
        .clone()
}

#[test]
fn review_belongs_to_one_proposal_and_failed_checks_keep_the_issue_open() {
    let dir = tempfile::tempdir().unwrap();
    let user = config(dir.path(), dir.path(), true);
    let agent = config(dir.path(), dir.path(), false);
    let a = Runner::new(&agent, None);
    let u = Runner::new(&user, None);
    let selected = a
        .task(
            "task.create",
            &json!({"title":"Test the broker","select":true}),
        )
        .unwrap();
    let task = &selected.body["data"]["task"]["id"];
    let recorded = call(
        &a,
        "issue.create",
        json!({"title":"Missing tools","priority":"high"}),
    );
    assert_eq!(recorded["issue"]["state"], "recorded");
    assert!(a
        .issue("issue.update", &json!({"id":1,"action":"start"}))
        .is_err());
    update(&a, "investigate", "No server connected.");
    update(&a, "propose", "Change startup.");
    let approval = json!({"id":1,"action":"approve","revision":1});
    assert_eq!(
        a.issue("issue.update", &approval).unwrap_err().body["error"]["code"],
        "review_required"
    );
    call(
        &u,
        "issue.update",
        json!({"id":1,"action":"needs-info","revision":1,"note":"Which type?"}),
    );
    assert!(a
        .issue(
            "issue.update",
            &json!({"id":1,"action":"propose","note":"Try again."})
        )
        .is_err());
    update(&a, "investigate", "Local launch.");
    update(&a, "propose", "Pass settings.");
    assert_eq!(
        u.issue("issue.update", &approval).unwrap_err().body["error"]["code"],
        "revision_changed"
    );
    call(
        &u,
        "issue.update",
        json!({"id":1,"action":"reject","revision":2,"note":"Avoid global edits."}),
    );
    assert_eq!(
        call(&u, "issue.list", json!({}))["issues"][0]["state"],
        "rejected"
    );
    update(&a, "propose", "Send private settings.");
    call(
        &u,
        "issue.update",
        json!({"id":1,"action":"approve","revision":3}),
    );
    update(&a, "start", "Begin tests.");
    assert!(a
        .issue(
            "issue.update",
            &json!({"id":1,"action":"close","note":"Done."})
        )
        .is_err());
    update(&a, "verify", "Fixture passed.");
    update(&a, "fail", "Real adapter failed.");
    update(&a, "verify", "Real adapter passed.");
    update(&a, "close", "Verified in build 12.");
    assert_eq!(call(&u, "issue.list", json!({}))["issues"], json!([]));
    let first = call(&u, "issue.show", json!({"id":1,"limit":3}));
    assert_eq!(first["events"][0]["task"], *task);
    assert_eq!(first["events"][0]["actor"]["kind"], "connection");
    assert_eq!(first["events"][2]["note"], "Change startup.");
    assert_eq!(first["latest"]["propose"], "Send private settings.");
    let next = call(&u, "issue.show", json!({"id":1,"after":first["next"]}));
    assert_eq!(next["events"][0]["actor"]["kind"], "account");
    assert_eq!(next["events"][0]["action"], "needs-info");
    update(&a, "reopen", "New failure.");
    assert_eq!(
        call(
            &u,
            "issue.list",
            json!({"query":"startup","priority":"high"})
        )["issues"][0]["id"],
        1
    );
}

#[test]
fn dependencies_and_duplicates_cannot_form_cycles_or_hide_open_prerequisites() {
    let dir = tempfile::tempdir().unwrap();
    let cfg = config(dir.path(), dir.path(), true);
    let r = Runner::new(&cfg, None);
    for title in ["Blocked", "Duplicate", "Cause"] {
        call(&r, "issue.create", json!({"title":title}));
    }
    call(
        &r,
        "issue.update",
        json!({"id":1,"action":"block","related":2}),
    );
    call(
        &r,
        "issue.update",
        json!({"id":2,"action":"duplicate","related":3}),
    );
    assert!(r
        .issue(
            "issue.update",
            &json!({"id":3,"action":"block","related":1})
        )
        .is_err());
    update(&r, "investigate", "Evidence.");
    update(&r, "propose", "Fix.");
    call(
        &r,
        "issue.update",
        json!({"id":1,"action":"approve","revision":1}),
    );
    assert!(r
        .issue("issue.update", &json!({"id":1,"action":"start"}))
        .is_err());
    assert_eq!(
        call(&r, "issue.show", json!({"id":1}))["blocked_by"],
        json!([2])
    );
    assert_eq!(
        call(&r, "issue.show", json!({"id":2}))["blocks"],
        json!([1])
    );
    call(
        &r,
        "issue.update",
        json!({"id":3,"action":"wont-fix","note":"Optional."}),
    );
    update(&r, "start", "Ready.");
    update(&r, "assign", "lead");
    assert_eq!(
        call(&r, "issue.list", json!({"assignee":"lead"}))["issues"][0]["title"],
        "Blocked"
    );
}

#[test]
fn concurrent_actors_share_one_history_while_unrelated_folders_stay_separate() {
    let dir = tempfile::tempdir().unwrap();
    let unrelated = tempfile::tempdir().unwrap();
    let cfg = config(dir.path(), dir.path(), false);
    let r = Runner::new(&cfg, None);
    call(&r, "issue.create", json!({"title":"Concurrent writes"}));
    std::thread::scope(|scope| {
        for i in 0..8 {
            let p = dir.path();
            scope.spawn(move || {
                let cfg = config(p, p, false);
                update(&Runner::new(&cfg, None), "comment", &format!("Comment {i}"));
            });
        }
    });
    let history = call(&r, "issue.show", json!({"id":1}));
    let actors: std::collections::BTreeSet<_> = history["events"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["actor"]["id"].as_str().unwrap())
        .collect();
    assert_eq!(actors.len(), 9);
    let other = config(dir.path(), unrelated.path(), true);
    assert_eq!(
        call(&Runner::new(&other, None), "issue.list", json!({}))["issues"],
        json!([])
    );
}
