//! Artifact acceptance is independent of the once-per-ticket positive coin credit.
use crate::personas::store::PersonaStore;
use rusqlite::{params, OptionalExtension};
use serde_json::Value;

impl PersonaStore {
    pub(crate) fn honor_review_accepted(&self, uid: &str) -> Result<bool, String> {
        let candidate:Option<(String,String,i64,String,i64)>=self.db.query_row("SELECT target_root_id,origin_ticket_id,attempt_epoch,submission_rev,score FROM persona_review_candidates WHERE review_uid=?1",[uid],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?,r.get(4)?))).optional().map_err(|e|e.to_string())?;
        let Some((root, ticket, epoch, revision, score)) = candidate else {
            return Ok(false);
        };
        if score < 3 {
            return Ok(false);
        }
        let accepted:String=self.db.query_row("SELECT review_uid FROM persona_review_candidates WHERE target_root_id=?1 AND origin_ticket_id=?2 AND attempt_epoch=?3 AND submission_rev=?4 AND score>=3 ORDER BY ts_ms,origin_store_id,origin_seq,review_uid LIMIT 1",params![root,ticket,epoch,revision],|r|r.get(0)).map_err(|e|e.to_string())?;
        if accepted != uid {
            return Ok(false);
        }
        let failed:Option<String>=self.db.query_row("SELECT payload_json FROM persona_reviews WHERE target_root_id=?1 AND origin_ticket_id=?2 AND attempt_epoch=?3 AND submission_rev=?4 AND score<3",params![root,ticket,epoch,revision],|r|r.get(0)).optional().map_err(|e|e.to_string())?;
        let invalidated = failed
            .map(|raw| {
                serde_json::from_str::<Value>(&raw)
                    .map(|p| p["invalidates_review_uid"].as_str() == Some(uid))
            })
            .transpose()
            .map_err(|e| e.to_string())?
            .unwrap_or(false);
        Ok(!invalidated)
    }

    pub(crate) fn revoke_honor_event_return(&self, uid: &str) -> Result<(), String> {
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
        self.db
            .execute(
                "DELETE FROM persona_honor_session_events WHERE event_uid=?1",
                [uid],
            )
            .map_err(|e| e.to_string())?;
        Ok(())
    }
}
