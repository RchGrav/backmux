//! History replay is restricted to roots affected by an explicit consolidation.
use super::store::PersonaStore;
use rusqlite::params;
use std::collections::BTreeSet;

impl PersonaStore {
    pub(crate) fn reproject_supervisor(&self, root: &str) -> Result<(), String> {
        self.refresh_honor_persona(root)
    }

    pub(crate) fn replay_consolidated_roots(&self, from: &str, into: &str) -> Result<(), String> {
        let mut participants = BTreeSet::from([from.to_owned(), into.to_owned()]);
        let mut stmt = self.db.prepare("SELECT reviewer_id,supervisor_id FROM persona_reviews WHERE target_root_id IN (?1,?2)").map_err(|e|e.to_string())?;
        let rows = stmt
            .query_map(params![from, into], |r| {
                Ok((
                    r.get::<_, Option<String>>(0)?,
                    r.get::<_, Option<String>>(1)?,
                ))
            })
            .map_err(|e| e.to_string())?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| e.to_string())?;
        for (reviewer, supervisor) in rows {
            participants.extend(reviewer);
            participants.extend(supervisor);
        }
        let mut old_passes=self.db.prepare("SELECT review_uid FROM persona_reviews WHERE target_root_id IN (?1,?2) AND score>=3").map_err(|e|e.to_string())?;
        let old_passes = old_passes
            .query_map(params![from, into], |r| r.get::<_, String>(0))
            .map_err(|e| e.to_string())?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| e.to_string())?;
        self.db
            .execute(
                "DELETE FROM persona_reviews WHERE target_root_id IN (?1,?2)",
                params![from, into],
            )
            .map_err(|e| e.to_string())?;
        for table in ["persona_review_candidates", "persona_reviews"] {
            for column in ["target_root_id", "reviewer_id", "supervisor_id"] {
                self.db
                    .execute(
                        &format!("UPDATE {table} SET {column}=?2 WHERE {column}=?1"),
                        params![from, into],
                    )
                    .map_err(|e| e.to_string())?;
            }
        }
        let mut stmt = self.db.prepare("SELECT review_uid,origin_ticket_id,attempt_epoch,submission_rev,score FROM persona_review_candidates WHERE target_root_id=?1 ORDER BY ts_ms,origin_store_id,origin_seq,review_uid").map_err(|e|e.to_string())?;
        let rows = stmt
            .query_map([into], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, i64>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, i64>(4)?,
                ))
            })
            .map_err(|e| e.to_string())?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| e.to_string())?;
        let mut slots = BTreeSet::new();
        for (uid, ticket, epoch, revision, score) in rows {
            let slot = (
                ticket,
                if score >= 3 { 0 } else { epoch },
                score >= 3,
                if score >= 3 { String::new() } else { revision },
            );
            if slots.insert(slot) {
                self.db.execute("INSERT INTO persona_reviews SELECT * FROM persona_review_candidates WHERE review_uid=?1",[uid]).map_err(|e|e.to_string())?;
            }
        }
        for uid in old_passes {
            let retained: bool = self
                .db
                .query_row(
                    "SELECT EXISTS(SELECT 1 FROM persona_reviews WHERE review_uid=?1)",
                    [&uid],
                    |r| r.get(0),
                )
                .map_err(|e| e.to_string())?;
            if !retained {
                self.revoke_superseded_return(&uid)?;
                self.db
                    .execute(
                        "INSERT OR IGNORE INTO persona_honor_credit_corrections VALUES(?1)",
                        [uid],
                    )
                    .map_err(|e| e.to_string())?;
            }
        }
        for table in ["persona_honor_completions", "persona_honor_projects"] {
            let other = if table == "persona_honor_completions" {
                "origin_ticket_id,review_uid"
            } else {
                "project_id"
            };
            self.db.execute(&format!("INSERT OR IGNORE INTO {table} SELECT ?2,{other} FROM {table} WHERE persona_root_id=?1"),params![from,into]).map_err(|e|e.to_string())?;
            self.db
                .execute(
                    &format!("DELETE FROM {table} WHERE persona_root_id=?1"),
                    [from],
                )
                .map_err(|e| e.to_string())?;
        }
        self.db.execute("UPDATE persona_honor_completion_candidates SET target_root_id=?2 WHERE target_root_id=?1",params![from,into]).map_err(|e|e.to_string())?;
        self.db
            .execute(
                "UPDATE persona_verified_returns SET persona_root_id=?2 WHERE persona_root_id=?1",
                params![from, into],
            )
            .map_err(|e| e.to_string())?;
        self.db
            .execute(
                "UPDATE persona_sessions SET persona_root_id=?2 WHERE persona_root_id=?1",
                params![from, into],
            )
            .map_err(|e| e.to_string())?;
        // Keep historical earning identity while moving the current owner's view.
        self.db
            .execute(
                "UPDATE persona_accomplishments SET persona_id=?2 WHERE persona_id=?1",
                params![from, into],
            )
            .map_err(|e| e.to_string())?;
        self.db.execute("UPDATE persona_honor_accomplishments SET target_root_id=?2 WHERE target_root_id=?1",params![from,into]).map_err(|e|e.to_string())?;
        let mut q=self.db.prepare("SELECT origin_ticket_id,0 FROM persona_honor_accomplishments WHERE target_root_id=?1 UNION SELECT origin_ticket_id,0 FROM persona_reviews WHERE target_root_id=?1").map_err(|e|e.to_string())?;
        let keys = q
            .query_map([into], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?))
            })
            .map_err(|e| e.to_string())?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| e.to_string())?;
        self.db.execute("UPDATE persona_honor_revocation_facts SET target_root_id=?2 WHERE target_root_id=?1",params![from,into]).map_err(|e|e.to_string())?;
        self.db
            .execute(
                "UPDATE persona_honor_invalidations SET target_root_id=?2 WHERE target_root_id=?1",
                params![from, into],
            )
            .map_err(|e| e.to_string())?;
        self.db
            .execute(
                "UPDATE persona_honor_invalidations SET reviewer_id=?2 WHERE reviewer_id=?1",
                params![from, into],
            )
            .map_err(|e| e.to_string())?;
        for (ticket, epoch) in keys {
            self.refresh_honor_accomplishments(into, &ticket, epoch)?;
            self.refresh_honor_invalidations(into, &ticket, epoch)?;
            self.reconcile_ticket_completions(into, &ticket, epoch)?;
        }
        self.db.execute("UPDATE persona_honor_session_events SET persona_root_id=?2 WHERE persona_root_id=?1",params![from,into]).map_err(|e|e.to_string())?;
        self.db.execute("DELETE FROM persona_verified_returns WHERE persona_root_id=?1 AND qualifying_event_uid IN (SELECT e.event_uid FROM persona_honor_session_events e WHERE e.persona_root_id=?1 AND NOT EXISTS(SELECT 1 FROM persona_reviews r WHERE r.review_uid=e.review_uid))",[into]).map_err(|e|e.to_string())?;
        self.db
            .execute(
                "DELETE FROM persona_honor_projects WHERE persona_root_id=?1",
                [into],
            )
            .map_err(|e| e.to_string())?;
        self.db.execute("INSERT OR IGNORE INTO persona_honor_projects SELECT target_root_id,project_id FROM persona_reviews WHERE target_root_id=?1 AND score>=3 AND project_id IS NOT NULL AND project_id!=''",[into]).map_err(|e|e.to_string())?;
        for id in participants {
            self.refresh_honor_persona(&id)?;
            self.db.execute("UPDATE personas SET reviews_completed=(SELECT COUNT(*) FROM persona_reviews WHERE reviewer_id=?1),defects_caught=(SELECT COUNT(*) FROM persona_reviews WHERE reviewer_id=?1 AND score<3),escaped_defects=(SELECT COUNT(*) FROM persona_honor_invalidations WHERE reviewer_id=?1) WHERE persona_id=?1",[&id]).map_err(|e|e.to_string())?;
        }
        for id in [from, into] {
            self.db.execute("UPDATE personas SET completed_tickets=(SELECT COUNT(*) FROM persona_honor_completions WHERE persona_root_id=?1),verified_projects_count=(SELECT COUNT(*) FROM persona_honor_projects WHERE persona_root_id=?1),reincarnations=(SELECT COUNT(*) FROM persona_verified_returns WHERE persona_root_id=?1) WHERE persona_id=?1",[id]).map_err(|e|e.to_string())?;
        }
        Ok(())
    }
}
