//! Causal acceptance revocations are independent of coin-winning failed rounds.
use super::store::PersonaStore;
use rusqlite::{params, OptionalExtension};
use serde_json::Value;

const REVOCATION_SQL: &str = "SELECT f.failed_review_uid FROM persona_honor_revocation_facts f JOIN persona_review_candidates p ON p.review_uid=f.invalidates_review_uid WHERE f.invalidates_review_uid=?1 AND f.target_root_id=p.target_root_id AND f.origin_ticket_id=p.origin_ticket_id AND f.attempt_epoch=p.attempt_epoch AND f.submission_rev=p.submission_rev AND p.score>=3 ORDER BY f.failed_review_uid LIMIT 1";

impl PersonaStore {
    pub(crate) fn invalidation_authority(
        &self,
        p: &Value,
        score: i64,
    ) -> Result<Option<&'static str>, String> {
        if p["invalidates_review_uid"].is_null() {
            return Ok(None);
        }
        p["invalidates_review_uid"]
            .as_str()
            .filter(|s| !s.trim().is_empty())
            .ok_or("Provide an exact passing review UID to invalidate")?;
        if score >= 3 {
            return Err("Review invalidation requires a failed mark".into());
        }
        match p["invalidation_authority"].as_str() {
            Some("operator") => Ok(Some("operator")),
            Some("supervisor") => {
                let marker = p["reviewer_id"]
                    .as_str()
                    .ok_or("A bound supervisor must originate this invalidation")?;
                let supervisor = p["supervisor_id"]
                    .as_str()
                    .ok_or("Missing bound supervisor for invalidation")?;
                if self.review_root(marker)? != self.review_root(supervisor)? {
                    return Err("Invalidation marker is not the bound supervisor".into());
                }
                Ok(Some("supervisor"))
            }
            _ => Err("Review invalidation requires operator or bound supervisor authority".into()),
        }
    }

    pub(crate) fn validate_honor_invalidation(
        &self,
        p: &Value,
        target: &str,
        ticket: &str,
        epoch: i64,
        revision: &str,
        score: i64,
    ) -> Result<(), String> {
        if self.invalidation_authority(p, score)?.is_none() {
            return Ok(());
        }
        let uid = p["invalidates_review_uid"].as_str().unwrap();
        let prior:Option<(String,String,i64,String,i64)>=self.db.query_row("SELECT target_root_id,origin_ticket_id,attempt_epoch,submission_rev,score FROM persona_review_candidates WHERE review_uid=?1",[uid],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?,r.get(4)?))).optional().map_err(|e|e.to_string())?;
        if let Some((root, old_ticket, old_epoch, old_revision, old_score)) = prior {
            if root != target
                || old_ticket != ticket
                || old_epoch != epoch
                || old_revision != revision
                || old_score < 3
            {
                return Err("Review invalidation must reference the same passing ticket attempt and submission".into());
            }
        }
        Ok(())
    }

    pub(crate) fn retain_honor_revocation(
        &self,
        p: &Value,
        target: &str,
        ticket: &str,
        epoch: i64,
        revision: &str,
    ) -> Result<(), String> {
        let score = p["score"].as_i64().ok_or("Missing revocation score")?;
        let Some(authority) = self.invalidation_authority(p, score)? else {
            return Ok(());
        };
        self.db
            .execute(
                "INSERT OR IGNORE INTO persona_honor_revocation_facts VALUES(?1,?2,?3,?4,?5,?6,?7)",
                params![
                    p["review_uid"].as_str(),
                    p["invalidates_review_uid"].as_str(),
                    target,
                    ticket,
                    epoch,
                    revision,
                    authority
                ],
            )
            .map_err(|e| e.to_string())?;
        Ok(())
    }

    /// Refresh only the exact causal reference or a newly arrived referenced pass.
    pub(crate) fn refresh_inserted_review_revocations(
        &self,
        p: &Value,
        target: &str,
        ticket: &str,
        epoch: i64,
        revision: &str,
    ) -> Result<(), String> {
        self.retain_honor_revocation(p, target, ticket, epoch, revision)?;
        if let Some(uid) = p["invalidates_review_uid"].as_str() {
            self.refresh_honor_invalidated_review(uid)?;
        }
        if p["score"].as_u64().is_some_and(|n| n >= 3) {
            let uid = p["review_uid"].as_str().ok_or("Missing review UID")?;
            self.refresh_honor_invalidated_review(uid)?;
        }
        Ok(())
    }

    pub(crate) fn honor_review_revocation(&self, uid: &str) -> Result<Option<String>, String> {
        self.db
            .query_row(REVOCATION_SQL, [uid], |r| r.get(0))
            .optional()
            .map_err(|e| e.to_string())
    }

    fn refresh_honor_invalidated_review(&self, uid: &str) -> Result<(), String> {
        let candidate:Option<(String,String,i64,String,Option<String>)>=self.db.query_row("SELECT target_root_id,origin_ticket_id,attempt_epoch,submission_rev,reviewer_id FROM persona_review_candidates WHERE review_uid=?1 AND score>=3",[uid],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?,r.get(4)?))).optional().map_err(|e|e.to_string())?;
        let mut wanted = None;
        if let Some((root, ticket, epoch, _revision, Some(reviewer))) = candidate {
            if let Some(failed) = self.honor_review_revocation(uid)? {
                wanted = Some((reviewer, failed, root, ticket, epoch));
            }
        }
        let old:Option<String>=self.db.query_row("SELECT reviewer_id FROM persona_honor_invalidations WHERE invalidated_review_uid=?1",[uid],|r|r.get(0)).optional().map_err(|e|e.to_string())?;
        if let (Some(old), Some((reviewer, failed, root, ticket, epoch))) = (&old, &wanted) {
            if old == reviewer {
                self.db.execute("UPDATE persona_honor_invalidations SET failed_review_uid=?2,target_root_id=?3,origin_ticket_id=?4,attempt_epoch=?5 WHERE invalidated_review_uid=?1 AND (failed_review_uid IS NOT ?2 OR target_root_id IS NOT ?3 OR origin_ticket_id IS NOT ?4 OR attempt_epoch IS NOT ?5)",params![uid,failed,root,ticket,epoch]).map_err(|e|e.to_string())?;
                return Ok(());
            }
        }
        if old.is_none() && wanted.is_none() {
            return Ok(());
        }
        if let Some(old) = old {
            self.db
                .execute(
                    "DELETE FROM persona_honor_invalidations WHERE invalidated_review_uid=?1",
                    [uid],
                )
                .map_err(|e| e.to_string())?;
            self.db
                .execute(
                    "UPDATE personas SET escaped_defects=escaped_defects-1 WHERE persona_id=?1",
                    [old],
                )
                .map_err(|e| e.to_string())?;
        }
        if let Some((reviewer, failed, root, ticket, epoch)) = wanted {
            self.db
                .execute(
                    "INSERT INTO persona_honor_invalidations VALUES(?1,?2,?3,?4,?5,?6)",
                    params![uid, reviewer, failed, root, ticket, epoch],
                )
                .map_err(|e| e.to_string())?;
            self.db
                .execute(
                    "UPDATE personas SET escaped_defects=escaped_defects+1 WHERE persona_id=?1",
                    [reviewer],
                )
                .map_err(|e| e.to_string())?;
        }
        Ok(())
    }

    /// Consolidation and migrations revisit only references in the affected ticket.
    pub(crate) fn refresh_honor_invalidations(
        &self,
        target: &str,
        ticket: &str,
        _epoch: i64,
    ) -> Result<(), String> {
        let mut q=self.db.prepare("SELECT invalidates_review_uid FROM persona_honor_revocation_facts WHERE target_root_id=?1 AND origin_ticket_id=?2 UNION SELECT invalidated_review_uid FROM persona_honor_invalidations WHERE target_root_id=?1 AND origin_ticket_id=?2").map_err(|e|e.to_string())?;
        let ids = q
            .query_map(params![target, ticket], |r| r.get::<_, String>(0))
            .map_err(|e| e.to_string())?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| e.to_string())?;
        for uid in ids {
            self.refresh_honor_invalidated_review(&uid)?;
        }
        Ok(())
    }

    pub(crate) fn migrate_honor_revocations(&self) -> Result<(), String> {
        let done:bool=self.db.query_row("SELECT EXISTS(SELECT 1 FROM persona_honor_migrations WHERE migration='independent-causal-revocations-v1')",[],|r|r.get(0)).map_err(|e|e.to_string())?;
        if done {
            return Ok(());
        }
        // Scan legacy failed evidence once; normal writes and reads use reference indexes.
        let mut q=self.db.prepare("SELECT target_root_id,origin_ticket_id,attempt_epoch,submission_rev,payload_json FROM persona_review_candidates WHERE score<3").map_err(|e|e.to_string())?;
        let rows = q
            .query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, i64>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, String>(4)?,
                ))
            })
            .map_err(|e| e.to_string())?;
        for row in rows {
            let (root, ticket, epoch, revision, raw) = row.map_err(|e| e.to_string())?;
            let p: Value = serde_json::from_str(&raw).map_err(|e| e.to_string())?;
            if self
                .invalidation_authority(&p, p["score"].as_i64().unwrap_or(5))
                .is_ok()
            {
                self.retain_honor_revocation(&p, &root, &ticket, epoch, &revision)?;
            }
        }
        let mut q=self.db.prepare("SELECT invalidates_review_uid FROM persona_honor_revocation_facts UNION SELECT invalidated_review_uid FROM persona_honor_invalidations").map_err(|e|e.to_string())?;
        let ids = q
            .query_map([], |r| r.get::<_, String>(0))
            .map_err(|e| e.to_string())?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| e.to_string())?;
        for uid in ids {
            self.refresh_honor_invalidated_review(&uid)?;
        }
        self.db
            .execute(
                "INSERT INTO persona_honor_migrations VALUES('independent-causal-revocations-v1')",
                [],
            )
            .map_err(|e| e.to_string())?;
        Ok(())
    }
}

#[cfg(test)]
#[path = "honor_revocation_tests.rs"]
mod tests;
