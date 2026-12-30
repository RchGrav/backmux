//! SQLite work stays constant as unrelated review evidence grows.
use super::*;
use crate::api::tasks::issues::todo::honor_tests::{call, fixture, journal_path, ticket};
use rusqlite::StatementStatus;

fn measure(j: &Journal, sql: &str, args: Vec<rusqlite::types::Value>, count: i64) -> i32 {
    let mut explain = j.db.prepare(&format!("EXPLAIN QUERY PLAN {sql}")).unwrap();
    let plan = explain
        .query_map(rusqlite::params_from_iter(&args), |r| r.get::<_, String>(3))
        .unwrap()
        .collect::<rusqlite::Result<Vec<_>>>()
        .unwrap();
    let mut q = j.db.prepare(sql).unwrap();
    {
        let mut rows = q.query(rusqlite::params_from_iter(&args)).unwrap();
        let _ = rows.next().unwrap();
    }
    assert_eq!(q.get_status(StatementStatus::FullscanStep), 0, "{plan:?}");
    assert_eq!(q.get_status(StatementStatus::Sort), 0, "{plan:?}");
    let steps = q.get_status(StatementStatus::VmStep);
    eprintln!("history={count} steps={steps} plan={plan:?}");
    steps
}

fn revocation_args(id: i64, pass: &Value) -> Vec<rusqlite::types::Value> {
    vec![
        pass["review_uid"].as_str().unwrap().to_owned().into(),
        id.into(),
        0.into(),
        "ag_123456789abc".to_owned().into(),
        "current".to_owned().into(),
        pass["origin_ticket_id"].as_str().unwrap().to_owned().into(),
    ]
}

#[test]
fn delivery_queries_do_not_traverse_unrelated_review_history() {
    let (_tmp, store, mut host) = fixture();
    let id = ticket(&mut host);
    let review = call(
        &mut host,
        "todo.review",
        json!({"id":id,"review_score":4,
        "submission_rev":"current","note":"Verified current delivery"}),
    );
    assert_eq!(review["status"], "ok", "{review}");
    let pass = &review["data"]["review"];
    let j = open(&journal_path(&store), false).unwrap();
    let mut steps = Vec::new();
    for count in [100, 10_000] {
        j.db.execute("WITH RECURSIVE n(i) AS (VALUES(1) UNION ALL SELECT i+1 FROM n WHERE i<?2)
            INSERT OR IGNORE INTO todo_honor_reviews
            SELECT 'unrelated:'||i,?1,'unrelated-ticket',99,'ag_123456789abc','historical',4,i,'old',i,'{}' FROM n",
            params![id,count]).unwrap();
        let total = measure(
            &j,
            &latest_query(),
            vec![id.into(), 0.into(), "ag_123456789abc".to_owned().into()],
            count,
        ) + measure(
            &j,
            &revision_query(),
            vec![
                id.into(),
                0.into(),
                "ag_123456789abc".to_owned().into(),
                "current".to_owned().into(),
            ],
            count,
        ) + measure(&j, &revocation_query(), revocation_args(id, pass), count);
        steps.push(total);
    }
    assert_eq!(
        steps[0], steps[1],
        "Current delivery work must not grow with unrelated attempt history"
    );
    assert!(steps[1] < 200, "Unexpected delivery probe work: {steps:?}");
}

#[test]
fn revocation_lookup_ignores_same_ticket_noncausal_failure_volume() {
    let (_tmp, store, mut host) = fixture();
    let id = ticket(&mut host);
    let r = call(
        &mut host,
        "todo.review",
        json!({"id":id,"review_score":4,
        "submission_rev":"current","note":"Verified current delivery"}),
    );
    assert_eq!(r["status"], "ok", "{r}");
    let pass = &r["data"]["review"];
    let causal = call(
        &mut host,
        "todo.review",
        json!({"id":id,"review_score":1,
        "submission_rev":"current","invalidates_review_uid":pass["review_uid"],
        "note":"Confirmed causal defect in this exact artifact"}),
    );
    assert_eq!(causal["status"], "ok", "{causal}");
    let j = open(&journal_path(&store), false).unwrap();
    let mut costs = Vec::new();
    for count in [100, 10_000] {
        j.db.execute(
            "WITH RECURSIVE n(i) AS (VALUES(1) UNION ALL SELECT i+1 FROM n WHERE i<?2)
            INSERT OR IGNORE INTO todo_honor_reviews
            SELECT 'noncausal:'||i,?1,?3,0,'ag_123456789abc','current',2,i,'old',i,'{}' FROM n",
            params![id, count, pass["origin_ticket_id"].as_str()],
        )
        .unwrap();
        j.db.execute("INSERT OR IGNORE INTO todo_honor_outbox
            SELECT review_uid,'review',payload,1 FROM todo_honor_reviews WHERE review_uid GLOB 'noncausal:*'",[]).unwrap();
        costs.push(measure(
            &j,
            &revocation_query(),
            revocation_args(id, pass),
            count,
        ));
        let candidate: String =
            j.db.query_row(
                &revocation_query(),
                rusqlite::params_from_iter(revocation_args(id, pass)),
                |r| r.get(0),
            )
            .unwrap();
        let candidate: Value = serde_json::from_str(&candidate).unwrap();
        assert_eq!(candidate["invalidates_review_uid"], pass["review_uid"]);
        assert_eq!(candidate["invalidation_authority"], "operator");
    }
    assert_eq!(
        costs[0], costs[1],
        "Noncausal failures must never be traversed for a revocation lookup"
    );
    assert!(costs[1] < 100, "Unexpected revocation work: {costs:?}");
}
