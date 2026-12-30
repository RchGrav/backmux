//! One-time repair of pre-ticket-wide projections; immutable evidence is preserved.
use crate::personas::store::PersonaStore;
use rusqlite::params;
use std::collections::BTreeSet;

impl PersonaStore {
    pub(crate) fn migrate_latest_formal_review(&self) -> Result<(), String> {
        let done:bool=self.db.query_row("SELECT EXISTS(SELECT 1 FROM persona_honor_migrations WHERE migration='latest-formal-review-v1')",[],|r|r.get(0)).map_err(|e|e.to_string())?;
        if done {
            return Ok(());
        }
        let mut q=self.db.prepare("SELECT DISTINCT target_root_id FROM persona_review_candidates UNION SELECT DISTINCT supervisor_id FROM persona_review_candidates WHERE supervisor_id IS NOT NULL").map_err(|e|e.to_string())?;
        let ids = q
            .query_map([], |r| r.get::<_, String>(0))
            .map_err(|e| e.to_string())?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| e.to_string())?;
        for id in ids {
            self.refresh_honor_latest_review(&id)?;
        }
        self.db
            .execute(
                "INSERT INTO persona_honor_migrations VALUES('latest-formal-review-v1')",
                [],
            )
            .map_err(|e| e.to_string())?;
        Ok(())
    }
    pub(crate) fn migrate_ticket_wide_honor(&self) -> Result<(), String> {
        let done:bool=self.db.query_row("SELECT EXISTS(SELECT 1 FROM persona_honor_migrations WHERE migration='ticket-wide-credit-v1')",[],|r|r.get(0)).map_err(|e|e.to_string())?;
        if done {
            return Ok(());
        }
        let mut q=self.db.prepare("SELECT persona_id,origin_ticket_id FROM persona_honor_ticket_stats GROUP BY persona_id,origin_ticket_id HAVING COUNT(*)>1").map_err(|e|e.to_string())?;
        let mut affected = q
            .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))
            .map_err(|e| e.to_string())?
            .collect::<Result<BTreeSet<_>, _>>()
            .map_err(|e| e.to_string())?;
        let mut q=self.db.prepare("SELECT target_root_id,origin_ticket_id FROM persona_reviews WHERE score>=3 GROUP BY target_root_id,origin_ticket_id HAVING COUNT(*)>1").map_err(|e|e.to_string())?;
        let duplicates = q
            .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))
            .map_err(|e| e.to_string())?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| e.to_string())?;
        let mut changed_tickets = BTreeSet::new();
        for (target, ticket) in duplicates {
            let mut q=self.db.prepare("SELECT review_uid,project_id FROM persona_reviews WHERE target_root_id=?1 AND origin_ticket_id=?2 AND score>=3 ORDER BY ts_ms,origin_store_id,origin_seq,review_uid").map_err(|e|e.to_string())?;
            let reviews = q
                .query_map(params![target, ticket], |r| {
                    Ok((r.get::<_, String>(0)?, r.get::<_, Option<String>>(1)?))
                })
                .map_err(|e| e.to_string())?
                .collect::<Result<Vec<_>, _>>()
                .map_err(|e| e.to_string())?;
            let mut participants = BTreeSet::from([target.clone()]);
            let mut projects = BTreeSet::new();
            for (uid, project) in reviews.into_iter().skip(1) {
                self.revoke_superseded_return(&uid)?;
                self.adjust_review_participants(&uid, -1, &mut participants)?;
                self.db
                    .execute("DELETE FROM persona_reviews WHERE review_uid=?1", [&uid])
                    .map_err(|e| e.to_string())?;
                self.db
                    .execute(
                        "INSERT OR IGNORE INTO persona_honor_credit_corrections VALUES(?1)",
                        [uid],
                    )
                    .map_err(|e| e.to_string())?;
                projects.extend(project);
            }
            for participant in participants {
                affected.insert((participant, ticket.clone()));
            }
            for project in projects {
                self.refresh_honor_project(&target, &project)?;
            }
            changed_tickets.insert((target, ticket));
        }
        for (id, ticket) in affected {
            self.refresh_honor_ticket(&id, &ticket, 0)?;
        }
        for (id, ticket) in changed_tickets {
            self.refresh_honor_invalidations(&id, &ticket, 0)?;
            self.refresh_honor_accomplishments(&id, &ticket, 0)?;
            self.reconcile_ticket_completions(&id, &ticket, 0)?;
        }
        // Old ledgers can also have repeated Done qualification within one epoch.
        let mut q=self.db.prepare("SELECT target_root_id,origin_ticket_id FROM persona_honor_completion_candidates GROUP BY target_root_id,origin_ticket_id HAVING COUNT(*)>1").map_err(|e|e.to_string())?;
        let completions = q
            .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))
            .map_err(|e| e.to_string())?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| e.to_string())?;
        for (target, ticket) in completions {
            self.reconcile_ticket_completions(&target, &ticket, 0)?;
        }
        self.db.execute_batch("DROP INDEX IF EXISTS honor_positive_once;
            CREATE UNIQUE INDEX honor_positive_once ON persona_reviews(origin_ticket_id,target_root_id) WHERE score>=3;
            INSERT INTO persona_honor_migrations VALUES('ticket-wide-credit-v1');").map_err(|e|e.to_string())?;
        Ok(())
    }
}
