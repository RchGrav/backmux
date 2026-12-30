//! SQLite work stays constant as unrelated prior attempts grow.
use super::*;
use crate::api::tasks::issues::todo::honor_tests::{call, fixture, journal_path, ticket};
use rusqlite::StatementStatus;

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
    let j = open(&journal_path(&store), false).unwrap();
    let mut steps = Vec::new();
    for count in [100, 10_000] {
        j.db.execute("WITH RECURSIVE n(i) AS (VALUES(1) UNION ALL SELECT i+1 FROM n WHERE i<?2)
            INSERT OR IGNORE INTO todo_honor_reviews
            SELECT 'unrelated:'||i,?1,'unrelated-ticket',99,'ag_123456789abc','historical',4,i,'old',i,'{}' FROM n",
            params![id,count]).unwrap();
        let mut total = 0;
        for (sql, revision) in [
            (latest_query(), false),
            (revision_query(true), true),
            (revision_query(false), true),
        ] {
            let args: Vec<rusqlite::types::Value> = if revision {
                vec![
                    id.into(),
                    0.into(),
                    "ag_123456789abc".to_owned().into(),
                    "current".to_owned().into(),
                ]
            } else {
                vec![id.into(), 0.into(), "ag_123456789abc".to_owned().into()]
            };
            let mut explain = j.db.prepare(&format!("EXPLAIN QUERY PLAN {sql}")).unwrap();
            let plan = explain
                .query_map(rusqlite::params_from_iter(args), |r| r.get::<_, String>(3))
                .unwrap()
                .collect::<rusqlite::Result<Vec<_>>>()
                .unwrap();
            let mut q = j.db.prepare(&sql).unwrap();
            if revision {
                let _ = q
                    .query_row(params![id, 0, "ag_123456789abc", "current"], evidence)
                    .optional()
                    .unwrap();
            } else {
                let _ = q
                    .query_row(params![id, 0, "ag_123456789abc"], evidence)
                    .optional()
                    .unwrap();
            }
            assert_eq!(q.get_status(StatementStatus::FullscanStep), 0);
            eprintln!(
                "history={count} steps={} plan={plan:?}",
                q.get_status(StatementStatus::VmStep)
            );
            assert_eq!(q.get_status(StatementStatus::Sort), 0, "{plan:?}");
            total += q.get_status(StatementStatus::VmStep);
        }
        steps.push(total);
    }
    assert_eq!(
        steps[0], steps[1],
        "Current delivery work must not grow with unrelated attempt history"
    );
    assert!(steps[1] < 200, "Unexpected delivery probe work: {steps:?}");
}
