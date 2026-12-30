//! Canonical receipts and bounded evidence used by Todo and help.
use super::{honor_projection::required, store::PersonaStore};
use rusqlite::{params, OptionalExtension};
use serde_json::{json, Value};

type AccomplishmentEvidence = (String, String, String, String, i64, i64, String);

impl PersonaStore {
    pub(crate) fn refresh_honor_project(&self, root: &str, project: &str) -> Result<(), String> {
        let exists:bool=self.db.query_row("SELECT EXISTS(SELECT 1 FROM persona_reviews WHERE target_root_id=?1 AND project_id=?2 AND score>=3)",params![root,project],|r|r.get(0)).map_err(|e|e.to_string())?;
        let delta = if exists {
            self.db
                .execute(
                    "INSERT OR IGNORE INTO persona_honor_projects VALUES(?1,?2)",
                    params![root, project],
                )
                .map_err(|e| e.to_string())? as i64
        } else {
            -(self
                .db
                .execute(
                    "DELETE FROM persona_honor_projects WHERE persona_root_id=?1 AND project_id=?2",
                    params![root, project],
                )
                .map_err(|e| e.to_string())? as i64)
        };
        self.db.execute("UPDATE personas SET verified_projects_count=verified_projects_count+?2 WHERE persona_id=?1",params![root,delta]).map_err(|e|e.to_string())?;
        Ok(())
    }
    pub(crate) fn queue_honor_return(
        &self,
        root: &str,
        session: &str,
        event: &str,
        ts: i64,
        review_uid: &str,
    ) -> Result<(), String> {
        self.db
            .execute(
                "INSERT OR IGNORE INTO persona_honor_session_events VALUES(?1,?2,?3,?4,?5)",
                params![session, event, root, ts, review_uid],
            )
            .map_err(|e| e.to_string())?;
        self.qualify_honor_return(root, session, event, ts)
    }
    pub(crate) fn reconcile_honor_session(&self, session: &str) -> Result<(), String> {
        let mut stmt=self.db.prepare("SELECT e.persona_root_id,e.event_uid,e.ts_ms FROM persona_honor_session_events e JOIN persona_reviews r ON r.review_uid=e.review_uid WHERE e.session_uid=?1").map_err(|e|e.to_string())?;
        let rows = stmt
            .query_map([session], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, i64>(2)?,
                ))
            })
            .map_err(|e| e.to_string())?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| e.to_string())?;
        for (root, event, ts) in rows {
            self.qualify_honor_return(&self.review_root(&root)?, session, &event, ts)?;
        }
        Ok(())
    }
    pub(crate) fn save_honor_receipt(&self, uid: &str, delta: i64) -> Result<(), String> {
        self.db
            .execute(
                "INSERT OR IGNORE INTO persona_honor_review_receipts VALUES(?1,?2)",
                params![uid, delta],
            )
            .map_err(|e| e.to_string())?;
        Ok(())
    }
    pub(crate) fn review_coins(&self, uid: &str) -> Result<i64, String> {
        let score: usize = self
            .db
            .query_row(
                "SELECT score FROM persona_reviews WHERE review_uid=?1",
                [uid],
                |r| r.get(0),
            )
            .map_err(|e| e.to_string())?;
        Ok([-5, -4, -2, 2, 10, 26][score])
    }
    pub(crate) fn review_coins_candidate(&self, uid: &str) -> Result<i64, String> {
        let score: usize = self
            .db
            .query_row(
                "SELECT score FROM persona_review_candidates WHERE review_uid=?1",
                [uid],
                |r| r.get(0),
            )
            .map_err(|e| e.to_string())?;
        Ok([-5, -4, -2, 2, 10, 26][score])
    }
    pub(crate) fn review_receipt(&self, p: &Value) -> Result<Value, String> {
        let uid = required(p, "review_uid")?;
        let root = self.review_root(required(p, "target_root_id")?)?;
        let ticket = required(p, "origin_ticket_id")?;
        let epoch = p["attempt_epoch"].as_i64().ok_or("missing attempt epoch")?;
        let score = p["score"].as_i64().ok_or("missing score")?;
        let rev = required(p, "submission_rev")?;
        let clause = if score >= 3 {
            "score>=3 AND ?4 IS NOT NULL"
        } else {
            "score<3 AND submission_rev=?4"
        };
        let winner:String=self.db.query_row(&format!("SELECT review_uid FROM persona_reviews WHERE target_root_id=?1 AND origin_ticket_id=?2 AND attempt_epoch=?3 AND {clause}"),params![root,ticket,epoch,rev],|r|r.get(0)).map_err(|e|e.to_string())?;
        let mut stmt=self.db.prepare(&format!("SELECT review_uid FROM persona_review_candidates WHERE target_root_id=?1 AND origin_ticket_id=?2 AND attempt_epoch=?3 AND {clause} AND review_uid<>?5 ORDER BY review_uid")).map_err(|e|e.to_string())?;
        let superseded = stmt
            .query_map(params![root, ticket, epoch, rev, winner], |r| {
                r.get::<_, String>(0)
            })
            .map_err(|e| e.to_string())?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| e.to_string())?;
        let delta: i64 = self
            .db
            .query_row(
                "SELECT delta_coins FROM persona_honor_review_receipts WHERE review_uid=?1",
                [uid],
                |r| r.get(0),
            )
            .optional()
            .map_err(|e| e.to_string())?
            .unwrap_or(0);
        let canonical = winner == uid;
        Ok(
            json!({"canonical":canonical,"canonical_coins":if canonical {self.review_coins(uid)?} else {0},"delta_coins":delta,"canonical_review_uid":winner,"superseded_review_uids":superseded}),
        )
    }

    pub(crate) fn revoke_superseded_return(&self, review_uid: &str) -> Result<(), String> {
        let payload: String = self
            .db
            .query_row(
                "SELECT payload_json FROM persona_reviews WHERE review_uid=?1",
                [review_uid],
                |r| r.get(0),
            )
            .map_err(|e| e.to_string())?;
        let p: Value = serde_json::from_str(&payload).map_err(|e| e.to_string())?;
        for uid in [Some(review_uid), p["reviewer_completion_uid"].as_str()]
            .into_iter()
            .flatten()
        {
            let root:Option<String>=self.db.query_row("SELECT persona_root_id FROM persona_verified_returns WHERE qualifying_event_uid=?1",[uid],|r|r.get(0)).optional().map_err(|e|e.to_string())?;
            if let Some(root) = root {
                self.db
                    .execute(
                        "DELETE FROM persona_verified_returns WHERE qualifying_event_uid=?1",
                        [uid],
                    )
                    .map_err(|e| e.to_string())?;
                self.db
                    .execute(
                        "UPDATE personas SET reincarnations=reincarnations-1 WHERE persona_id=?1",
                        [root],
                    )
                    .map_err(|e| e.to_string())?;
            }
        }
        Ok(())
    }

    pub(crate) fn refresh_honor_accomplishments(
        &self,
        target: &str,
        ticket: &str,
        epoch: i64,
    ) -> Result<(), String> {
        self.db.execute("DELETE FROM persona_accomplishments WHERE id IN (SELECT accomplishment_id FROM persona_honor_accomplishments WHERE target_root_id=?1 AND origin_ticket_id=?2 AND attempt_epoch=?3)",params![target,ticket,epoch]).map_err(|e|e.to_string())?;
        self.db.execute("DELETE FROM persona_honor_accomplishments WHERE target_root_id=?1 AND origin_ticket_id=?2 AND attempt_epoch=?3",params![target,ticket,epoch]).map_err(|e|e.to_string())?;
        let entry:Option<AccomplishmentEvidence>=self.db.query_row("SELECT r.review_uid,COALESCE(r.project_id,''),r.note,COALESCE(r.supervisor_id,''),r.ts_ms,i.ledger_event_seq,r.payload_json FROM persona_reviews r JOIN persona_honor_ingested i ON i.event_uid=r.review_uid WHERE r.target_root_id=?1 AND r.origin_ticket_id=?2 AND r.attempt_epoch=?3 AND r.score>=3 AND i.ledger_event_seq IS NOT NULL",params![target,ticket,epoch],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?,r.get(4)?,r.get(5)?,r.get(6)?))).optional().map_err(|e|e.to_string())?;
        if let Some((uid, project, note, supervisor, ts, seq, payload)) = entry {
            let evidence: Value = serde_json::from_str(&payload).map_err(|e| e.to_string())?;
            let earned_by = evidence["target_root_id"].as_str().unwrap_or(target);
            let issue = ticket
                .rsplit(':')
                .next()
                .and_then(|s| s.parse::<i64>().ok());
            self.db.execute("INSERT INTO persona_accomplishments(event_seq,persona_id,earned_by_persona_id,project_id,project_label,issue_id,award_kind,supervisor_id,summary,created_ms) VALUES(?1,?2,?8,?3,?3,?4,'ticket_completion',?5,?6,?7)",params![seq,target,project,issue,supervisor,note,ts,earned_by]).map_err(|e|e.to_string())?;
            self.db
                .execute(
                    "INSERT INTO persona_honor_accomplishments VALUES(?1,?2,?3,?4,?5)",
                    params![uid, self.db.last_insert_rowid(), target, ticket, epoch],
                )
                .map_err(|e| e.to_string())?;
        }
        Ok(())
    }
}
