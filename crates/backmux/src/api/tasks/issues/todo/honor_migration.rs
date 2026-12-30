//! One-time repair of delivered legacy per-attempt awards after ticket credit migration.
use super::*;
use crate::personas::store::PersonaStore;

/// Called only while upgrading the Todo schema, before committing its version.
/// Visit this journal's positive credits once in bounded batches; probe the ledger's
/// correction primary key for each. No unrelated project evidence is traversed.
pub(super) fn repair_legacy_credit(j: &Journal) -> Result<()> {
    let mut after = String::new();
    let mut ledger = None;
    loop {
        let credits = {
            let mut stmt =
                j.db.prepare(
                    "SELECT tx_key FROM todo_attempt_coins WHERE award_kind='formal_review'
                 AND coins>0 AND tx_key>?1 ORDER BY tx_key LIMIT 128",
                )
                .map_err(failure)?;
            let rows = stmt
                .query_map([&after], |r| r.get::<_, String>(0))
                .map_err(failure)?;
            rows.collect::<rusqlite::Result<Vec<_>>>()
                .map_err(failure)?
        };
        if credits.is_empty() {
            return Ok(());
        }
        if ledger.is_none() {
            let store = honor_store::store_dir(j)
                .ok_or_else(|| invalid("Legacy review credit requires its persona store."))?;
            // The ledger's atomic schema upgrade records removed duplicate awards.
            ledger = Some(PersonaStore::open(store, false).map_err(|e| invalid(&e))?);
        }
        let mut probe = ledger
            .as_ref()
            .unwrap()
            .db
            .prepare(
                "SELECT EXISTS(SELECT 1 FROM persona_honor_credit_corrections WHERE review_uid=?1)",
            )
            .map_err(failure)?;
        j.transaction(|| {
            for uid in &credits {
                let corrected: bool = probe.query_row([uid], |r| r.get(0)).map_err(failure)?;
                if corrected {
                    honor_accounting::remove_credit(j, uid)?;
                }
            }
            Ok(())
        })?;
        after = credits.last().unwrap().clone();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::DirBuilderExt;

    fn credit(j: &Journal, uid: &str, issue: i64, coins: i64, kind: &str) {
        j.db.execute(
            "INSERT INTO todo_attempt_coins(tx_key,issue,persona_id,role,coins,award_kind,reason,recorded_ms)
             VALUES(?1,?2,'ag_migration','implementer',?3,?4,'migration fixture',1)",
            params![uid, issue, coins, kind],
        ).unwrap();
        j.db.execute(
            "INSERT INTO todo_telemetry(issue,harness,outcome,recorded_ms) VALUES(?1,'fixture','approved_first_pass',1)",
            [issue],
        ).unwrap();
        j.db.execute(
            "INSERT INTO todo_honor_telemetry VALUES(?1,?2)",
            params![uid, j.db.last_insert_rowid()],
        )
        .unwrap();
    }

    #[test]
    fn upgrade_repairs_only_duplicate_positive_credit_in_bounded_batches_once() {
        let temp = tempfile::tempdir().unwrap();
        let store = temp.path().join("store");
        let path = store.join("tasks/project.sqlite");
        std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(path.parent().unwrap())
            .unwrap();
        let ledger = PersonaStore::open(&store, true).unwrap();
        let j = open(&path, true).unwrap();
        let made = j
            .transaction(|| {
                j.write_ticket(
                    true,
                    &json!({"title":"Retained review migration"}),
                    &json!({"kind":"account","id":"operator"}),
                    true,
                )
            })
            .unwrap();
        let issue = made["issue"]["id"].as_i64().unwrap();
        for n in 0..130 {
            let uid = format!("duplicate-{n:03}");
            credit(&j, &uid, issue, 10, "formal_review");
            ledger
                .db
                .execute(
                    "INSERT INTO persona_honor_credit_corrections VALUES(?1)",
                    [&uid],
                )
                .unwrap();
        }
        credit(&j, "original", issue, 10, "formal_review");
        credit(&j, "negative", issue, -2, "formal_review");
        credit(&j, "legacy", issue, 7, "legacy_award");
        for uid in ["negative", "legacy"] {
            ledger
                .db
                .execute(
                    "INSERT INTO persona_honor_credit_corrections VALUES(?1)",
                    [uid],
                )
                .unwrap();
        }
        j.db.execute("INSERT INTO todo_honor_reviews VALUES('duplicate-000',?1,'origin:1',1,'ag_migration','rev',4,1,'origin',1,'{}')", [issue]).unwrap();
        j.db.pragma_update(None, "user_version", 4).unwrap();
        drop(j);
        drop(ledger);

        let upgraded = open(&path, false).unwrap();
        let totals: (i64, i64) = upgraded
            .db
            .query_row(
                "SELECT COUNT(*),SUM(coins) FROM todo_attempt_coins",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!(totals, (3, 15));
        for table in ["todo_telemetry", "todo_honor_telemetry"] {
            let count: i64 = upgraded
                .db
                .query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |r| r.get(0))
                .unwrap();
            assert_eq!(count, 3, "{table}");
        }
        let evidence: i64 = upgraded
            .db
            .query_row(
                "SELECT COUNT(*) FROM todo_honor_reviews WHERE review_uid='duplicate-000'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(evidence, 1, "migration must preserve review evidence");
        let version: i64 = upgraded
            .db
            .pragma_query_value(None, "user_version", |r| r.get(0))
            .unwrap();
        assert_eq!(version, 6);
        credit(&upgraded, "after-upgrade", issue, 10, "formal_review");
        upgraded.db.pragma_update(None, "user_version", 5).unwrap();
        drop(upgraded);
        let ledger = PersonaStore::open(&store, false).unwrap();
        ledger
            .db
            .execute(
                "INSERT INTO persona_honor_credit_corrections VALUES('after-upgrade')",
                [],
            )
            .unwrap();
        drop(ledger);
        let reopened = open(&path, false).unwrap();
        let retained: bool = reopened
            .db
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM todo_attempt_coins WHERE tx_key='after-upgrade')",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert!(
            retained,
            "the index-only 5→6 upgrade must not rerun the historical credit migration"
        );
    }
}
