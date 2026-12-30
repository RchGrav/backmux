//! Canonical review selection and incremental, ticket-local accounting.
use super::store::PersonaStore;
use rusqlite::{params, OptionalExtension};
use serde_json::Value;
use std::collections::BTreeSet;

pub(crate) fn required<'a>(p: &'a Value, key: &str) -> Result<&'a str, String> {
    p[key]
        .as_str()
        .filter(|s| !s.is_empty())
        .ok_or_else(|| format!("missing review {key}"))
}

impl PersonaStore {
    pub(crate) fn review_root(&self, id: &str) -> Result<String, String> {
        let mut root = id.to_owned();
        let mut seen = BTreeSet::new();
        while seen.insert(root.clone()) {
            let next: Option<Option<String>> = self
                .db
                .query_row(
                    "SELECT consolidated_into FROM personas WHERE persona_id=?1",
                    [&root],
                    |r| r.get(0),
                )
                .optional()
                .map_err(|e| e.to_string())?;
            match next {
                Some(Some(next)) if !next.is_empty() => root = next,
                Some(_) => return Ok(root),
                None => return Err(format!("unknown review persona {root}")),
            }
        }
        Err("persona consolidation cycle".into())
    }

    pub(crate) fn apply_review_payload(&self, p: &Value) -> Result<(), String> {
        let uid = required(p, "review_uid")?;
        let ticket = required(p, "origin_ticket_id")?;
        let target = self.review_root(required(p, "target_root_id")?)?;
        let revision = required(p, "submission_rev")?;
        let score = p["score"]
            .as_u64()
            .filter(|n| *n <= 5)
            .ok_or("review score must be between 0 and 5")? as i64;
        let epoch = p["attempt_epoch"]
            .as_u64()
            .filter(|n| *n <= u32::MAX as u64)
            .ok_or("invalid review attempt epoch")? as i64;
        self.validate_honor_invalidation(p, &target, ticket, epoch, revision, score)?;
        let note = p["note"].as_str().unwrap_or("");
        if matches!(score, 0 | 5) && note.chars().filter(|c| !c.is_whitespace()).count() < 20 {
            return Err("review score requires a concrete justification of at least 20 non-whitespace characters".into());
        }
        let ts = p["ts_ms"].as_i64().ok_or("missing review timestamp")?;
        let origin = required(p, "origin_store_id")?;
        let seq = p["origin_seq"]
            .as_i64()
            .filter(|v| *v > 0)
            .ok_or("invalid review origin sequence")?;
        let reviewer = p["reviewer_id"]
            .as_str()
            .map(|s| self.review_root(s))
            .transpose()?;
        let supervisor = p["supervisor_id"]
            .as_str()
            .map(|s| self.review_root(s))
            .transpose()?;
        let json = p.to_string();
        let prior: Option<String> = self
            .db
            .query_row(
                "SELECT payload_json FROM persona_review_candidates WHERE review_uid=?1",
                [uid],
                |r| r.get(0),
            )
            .optional()
            .map_err(|e| e.to_string())?;
        if let Some(prior) = prior {
            if prior != json {
                return Err("review_uid already contains different immutable evidence".into());
            }
            return Ok(());
        }
        self.db.execute("INSERT INTO persona_review_candidates VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14)",
            params![uid,ticket,target,epoch,revision,score,note,ts,origin,seq,reviewer,supervisor,p["project_id"].as_str(),json]).map_err(|e| e.to_string())?;
        self.refresh_inserted_review_revocations(p, &target, ticket, epoch, revision)?;
        let slot = if score >= 3 {
            "score>=3"
        } else {
            "score<3 AND submission_rev=?4"
        };
        let epoch_filter = if score >= 3 {
            "?3 IS NOT NULL"
        } else {
            "attempt_epoch=?3"
        };
        let sql = format!("SELECT review_uid FROM persona_reviews WHERE target_root_id=?1 AND origin_ticket_id=?2 AND {epoch_filter} AND {slot}");
        // Bind the revision in both branches to keep a fixed statement shape.
        let sql = if score >= 3 {
            format!("{sql} AND ?4 IS NOT NULL")
        } else {
            sql
        };
        let old: Option<String> = self
            .db
            .query_row(&sql, params![target, ticket, epoch, revision], |r| r.get(0))
            .optional()
            .map_err(|e| e.to_string())?;
        let candidates = sql.replace("persona_reviews", "persona_review_candidates")
            + " ORDER BY ts_ms,origin_store_id,origin_seq,review_uid LIMIT 1";
        let winner: String = self
            .db
            .query_row(&candidates, params![target, ticket, epoch, revision], |r| {
                r.get(0)
            })
            .map_err(|e| e.to_string())?;
        if old.as_deref() == Some(&winner) {
            self.save_honor_receipt(uid, 0)?;
            self.refresh_honor_latest_review(&target)?;
            if let Some(supervisor) = supervisor {
                self.refresh_honor_latest_review(&supervisor)?;
            }
            self.reconcile_ticket_completions(&target, ticket, epoch)?;
            return Ok(());
        }
        let old_project: Option<String> = old
            .as_ref()
            .map(|id| {
                self.db
                    .query_row(
                        "SELECT project_id FROM persona_reviews WHERE review_uid=?1",
                        [id],
                        |r| r.get::<_, Option<String>>(0),
                    )
                    .map_err(|e| e.to_string())
            })
            .transpose()?
            .flatten();
        let old_coins = old
            .as_ref()
            .map(|id| self.review_coins(id))
            .transpose()?
            .unwrap_or(0);
        let new_coins = self.review_coins_candidate(&winner)?;
        self.save_honor_receipt(uid, new_coins - old_coins)?;
        let mut affected = BTreeSet::from([target.clone()]);
        if let Some(old) = &old {
            if score >= 3 {
                self.db
                    .execute(
                        "INSERT OR IGNORE INTO persona_honor_credit_corrections VALUES(?1)",
                        [old],
                    )
                    .map_err(|e| e.to_string())?;
            }
            self.revoke_superseded_return(old)?;
            self.adjust_review_participants(old, -1, &mut affected)?;
            self.db
                .execute("DELETE FROM persona_reviews WHERE review_uid=?1", [old])
                .map_err(|e| e.to_string())?;
        }
        self.db.execute("INSERT INTO persona_reviews SELECT * FROM persona_review_candidates WHERE review_uid=?1", [&winner]).map_err(|e| e.to_string())?;
        self.adjust_review_participants(&winner, 1, &mut affected)?;
        for id in affected {
            self.refresh_honor_ticket(&id, ticket, epoch)?;
        }
        if let Some(project) = old_project {
            self.refresh_honor_project(&target, &project)?;
        }
        self.qualify_canonical_review(&winner)?;
        self.refresh_honor_accomplishments(&target, ticket, epoch)?;
        self.reconcile_ticket_completions(&target, ticket, epoch)?;
        Ok(())
    }

    pub(crate) fn adjust_review_participants(
        &self,
        uid: &str,
        delta: i64,
        affected: &mut BTreeSet<String>,
    ) -> Result<(), String> {
        let (reviewer, supervisor, score): (Option<String>, Option<String>, i64) = self
            .db
            .query_row(
                "SELECT reviewer_id,supervisor_id,score FROM persona_reviews WHERE review_uid=?1",
                [uid],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .map_err(|e| e.to_string())?;
        if let Some(id) = reviewer {
            self.db.execute("UPDATE personas SET reviews_completed=reviews_completed+?2,defects_caught=defects_caught+?3 WHERE persona_id=?1",params![id,delta,if score<3 {delta} else {0}]).map_err(|e| e.to_string())?;
        }
        if let Some(id) = supervisor {
            affected.insert(id);
        }
        Ok(())
    }

    pub(crate) fn apply_completion_payload(&self, p: &Value) -> Result<(), String> {
        let target = self.review_root(required(p, "target_root_id")?)?;
        let ticket = required(p, "origin_ticket_id")?;
        let epoch = p["attempt_epoch"]
            .as_i64()
            .ok_or("missing completion attempt epoch")?;
        let uid = required(p, "completion_uid")?;
        let previous: Option<String> = self.db.query_row("SELECT payload_json FROM persona_honor_completion_candidates WHERE completion_uid=?1",[uid],|r| r.get(0)).optional().map_err(|e|e.to_string())?;
        let payload = p.to_string();
        if previous.as_ref().is_some_and(|old| *old != payload) {
            return Err("completion_uid contains conflicting evidence".into());
        }
        self.db
            .execute(
                "INSERT OR IGNORE INTO persona_honor_completion_candidates VALUES(?1,?2,?3,?4,?5)",
                params![uid, target, ticket, epoch, payload],
            )
            .map_err(|e| e.to_string())?;
        self.reconcile_ticket_completions(&target, ticket, epoch)
    }

    pub(crate) fn reconcile_ticket_completions(
        &self,
        target: &str,
        ticket: &str,
        _epoch: i64,
    ) -> Result<(), String> {
        let passing:Option<String>=self.db.query_row("SELECT review_uid FROM persona_reviews WHERE target_root_id=?1 AND origin_ticket_id=?2 AND score>=3",params![target,ticket],|r|r.get(0)).optional().map_err(|e|e.to_string())?;
        let Some(review) = passing else { return Ok(()) };
        let mut q=self.db.prepare("SELECT payload_json FROM persona_honor_completion_candidates WHERE target_root_id=?1 AND origin_ticket_id=?2").map_err(|e|e.to_string())?;
        let entries = q
            .query_map(params![target, ticket], |r| r.get::<_, String>(0))
            .map_err(|e| e.to_string())?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| e.to_string())?;
        let mut accepted = false;
        let mut qualification: Option<(i64, String, Value)> = None;
        let mut completion_ids = Vec::new();
        for raw in entries {
            let p: Value = serde_json::from_str(&raw).map_err(|e| e.to_string())?;
            let uid = required(&p, "completion_uid")?.to_owned();
            completion_ids.push(uid.clone());
            let valid:bool=self.db.query_row("SELECT EXISTS(SELECT 1 FROM persona_review_candidates WHERE review_uid=?1 AND target_root_id=?2 AND origin_ticket_id=?3 AND attempt_epoch=?4 AND submission_rev=?5 AND score>=3)",params![p["review_uid"].as_str(),target,ticket,p["attempt_epoch"].as_i64(),p["submission_rev"].as_str()],|r|r.get(0)).map_err(|e|e.to_string())?;
            if !valid {
                continue;
            }
            accepted = true;
            if p["review_uid"].as_str() != Some(review.as_str()) {
                continue;
            }
            let ts = p["completed_ms"].as_i64().unwrap_or(0);
            if qualification
                .as_ref()
                .is_none_or(|(old_ts, old_uid, _)| (ts, uid.as_str()) < (*old_ts, old_uid.as_str()))
            {
                qualification = Some((ts, uid, p));
            }
        }
        if accepted
            && self
                .db
                .execute(
                    "INSERT OR IGNORE INTO persona_honor_completions VALUES(?1,?2,?3)",
                    params![target, ticket, review],
                )
                .map_err(|e| e.to_string())?
                > 0
        {
            self.db
                .execute(
                    "UPDATE personas SET completed_tickets=completed_tickets+1 WHERE persona_id=?1",
                    [target],
                )
                .map_err(|e| e.to_string())?;
        }
        for uid in completion_ids {
            if qualification
                .as_ref()
                .is_none_or(|(_, winner, _)| *winner != uid)
            {
                self.revoke_honor_event_return(&uid)?;
            }
        }
        if let Some((ts, uid, p)) = qualification {
            if let (Some(id), Some(session)) = (
                p["supervisor_id"].as_str(),
                p["supervisor_session_uid"].as_str(),
            ) {
                self.queue_honor_return(&self.review_root(id)?, session, &uid, ts, &review)?;
            }
        }
        Ok(())
    }

    pub(crate) fn qualify_canonical_review(&self, uid: &str) -> Result<(), String> {
        let (json, root, score): (String, String, i64) = self
            .db
            .query_row(
                "SELECT payload_json,target_root_id,score FROM persona_reviews WHERE review_uid=?1",
                [uid],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .map_err(|e| e.to_string())?;
        let p: Value = serde_json::from_str(&json).map_err(|e| e.to_string())?;
        let ts = p["ts_ms"].as_i64().unwrap_or(0);
        if score >= 3 {
            if let Some(session) = p["target_session_uid"].as_str() {
                self.queue_honor_return(&root, session, uid, ts, uid)?;
            }
            if let Some(project) = p["project_id"].as_str().filter(|v| !v.is_empty()) {
                self.refresh_honor_project(&root, project)?;
            }
        }
        if let (Some(id), Some(session), Some(event)) = (
            p["reviewer_id"].as_str(),
            p["reviewer_session_uid"].as_str(),
            p["reviewer_completion_uid"].as_str(),
        ) {
            self.queue_honor_return(&self.review_root(id)?, session, event, ts, uid)?;
        }
        Ok(())
    }

    pub(crate) fn qualify_honor_return(
        &self,
        root: &str,
        session: &str,
        event: &str,
        ts: i64,
    ) -> Result<(), String> {
        let inserted = self.db.execute("INSERT OR IGNORE INTO persona_verified_returns(session_uid,persona_root_id,qualifying_event_uid,committed_ms)
            SELECT session_uid,persona_root_id,?3,?4 FROM persona_sessions WHERE session_uid=?1 AND persona_root_id=?2 AND is_returned_session=1
            AND started_ms<=?4 AND (ended_ms IS NULL OR ended_ms>=?4)",params![session,root,event,ts]).map_err(|e|e.to_string())?;
        if inserted > 0 {
            self.db
                .execute(
                    "UPDATE personas SET reincarnations=reincarnations+1 WHERE persona_id=?1",
                    [root],
                )
                .map_err(|e| e.to_string())?;
        }
        Ok(())
    }
}
