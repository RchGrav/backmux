//! Causal reviewer defects count once per exact, canonically accepted submission.
use super::store::PersonaStore;
use rusqlite::{params, OptionalExtension};
use serde_json::Value;
use std::collections::BTreeMap;

impl PersonaStore {
    pub(crate) fn validate_honor_invalidation(
        &self,
        p: &Value,
        target: &str,
        ticket: &str,
        epoch: i64,
        revision: &str,
        score: i64,
    ) -> Result<(), String> {
        let Some(uid) = p["invalidates_review_uid"].as_str() else {
            return Ok(());
        };
        if score >= 3
            || !matches!(
                p["invalidation_authority"].as_str(),
                Some("operator" | "supervisor")
            )
        {
            return Err("Review invalidation requires a failed mark and operator or bound supervisor authority".into());
        }
        let prior:Option<(String,String,i64,String,i64)>=self.db.query_row("SELECT target_root_id,origin_ticket_id,attempt_epoch,submission_rev,score FROM persona_review_candidates WHERE review_uid=?1",[uid],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?,r.get(4)?))).optional().map_err(|e|e.to_string())?;
        if let Some((root, prior_ticket, prior_epoch, prior_revision, prior_score)) = prior {
            if root != target
                || prior_ticket != ticket
                || prior_epoch != epoch
                || prior_revision != revision
                || prior_score < 3
            {
                return Err("Review invalidation must reference the same passing ticket attempt and submission".into());
            }
        }
        Ok(())
    }

    pub(crate) fn refresh_honor_invalidations(
        &self,
        target: &str,
        ticket: &str,
        _epoch: i64,
    ) -> Result<(), String> {
        let mut q=self.db.prepare("SELECT review_uid,payload_json,submission_rev,attempt_epoch FROM persona_reviews WHERE target_root_id=?1 AND origin_ticket_id=?2 AND score<3").map_err(|e|e.to_string())?;
        let failures = q
            .query_map(params![target, ticket], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, i64>(3)?,
                ))
            })
            .map_err(|e| e.to_string())?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| e.to_string())?;
        let mut wanted = BTreeMap::new();
        for (failed_uid, payload, revision, epoch) in failures {
            let p: Value = serde_json::from_str(&payload).map_err(|e| e.to_string())?;
            let Some(uid) = p["invalidates_review_uid"].as_str() else {
                continue;
            };
            let reviewer:Option<String>=self.db.query_row("SELECT reviewer_id FROM persona_reviews WHERE review_uid=?1 AND target_root_id=?2 AND origin_ticket_id=?3 AND attempt_epoch=?4 AND submission_rev=?5 AND score>=3",params![uid,target,ticket,epoch,revision],|r|r.get(0)).optional().map_err(|e|e.to_string())?.flatten();
            if let Some(reviewer) = reviewer {
                wanted
                    .entry(uid.to_owned())
                    .or_insert((reviewer, failed_uid, epoch));
            }
        }
        let mut q=self.db.prepare("SELECT invalidated_review_uid,reviewer_id FROM persona_honor_invalidations WHERE target_root_id=?1 AND origin_ticket_id=?2 ").map_err(|e|e.to_string())?;
        let old = q
            .query_map(params![target, ticket], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
            })
            .map_err(|e| e.to_string())?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| e.to_string())?;
        for (uid, reviewer) in old {
            if wanted.get(&uid).is_some_and(|(id, _, _)| *id == reviewer) {
                wanted.remove(&uid);
                continue;
            }
            self.db
                .execute(
                    "DELETE FROM persona_honor_invalidations WHERE invalidated_review_uid=?1",
                    [uid],
                )
                .map_err(|e| e.to_string())?;
            self.db
                .execute(
                    "UPDATE personas SET escaped_defects=escaped_defects-1 WHERE persona_id=?1",
                    [reviewer],
                )
                .map_err(|e| e.to_string())?;
        }
        for (uid, (reviewer, failed_uid, epoch)) in wanted {
            self.db
                .execute(
                    "INSERT INTO persona_honor_invalidations VALUES(?1,?2,?3,?4,?5,?6)",
                    params![uid, reviewer, failed_uid, target, ticket, epoch],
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
}
