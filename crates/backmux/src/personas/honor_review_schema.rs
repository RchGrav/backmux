//! Indexed immutable review evidence and canonical projections.
use super::store::PersonaStore;

impl PersonaStore {
    pub(crate) fn ensure_honor_review_schema(&self) -> Result<(), String> {
        self.db.execute_batch(SCHEMA).map_err(|e| e.to_string())?;
        self.migrate_honor_revocations()?;
        self.migrate_ticket_wide_honor()?;
        self.migrate_latest_formal_review()
    }
}

const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS persona_review_candidates(
 review_uid TEXT PRIMARY KEY,origin_ticket_id TEXT NOT NULL,target_root_id TEXT NOT NULL,
 attempt_epoch INTEGER NOT NULL,submission_rev TEXT NOT NULL,score INTEGER NOT NULL CHECK(score BETWEEN 0 AND 5),
 note TEXT NOT NULL,ts_ms INTEGER NOT NULL,origin_store_id TEXT NOT NULL,origin_seq INTEGER NOT NULL,
 reviewer_id TEXT,supervisor_id TEXT,project_id TEXT,payload_json TEXT NOT NULL);
CREATE INDEX IF NOT EXISTS honor_candidates_slot ON persona_review_candidates
 (target_root_id,origin_ticket_id,attempt_epoch,score,submission_rev,ts_ms,origin_store_id,origin_seq);
CREATE INDEX IF NOT EXISTS honor_candidates_positive_ticket ON persona_review_candidates(target_root_id,origin_ticket_id,ts_ms,origin_store_id,origin_seq,review_uid) WHERE score>=3;
CREATE INDEX IF NOT EXISTS honor_candidates_acceptance ON persona_review_candidates(target_root_id,origin_ticket_id,attempt_epoch,submission_rev,ts_ms,origin_store_id,origin_seq,review_uid) WHERE score>=3;
CREATE INDEX IF NOT EXISTS honor_candidates_recent_target ON persona_review_candidates(target_root_id,ts_ms DESC,origin_store_id DESC,origin_seq DESC,review_uid DESC);
CREATE INDEX IF NOT EXISTS honor_candidates_recent_supervisor ON persona_review_candidates(supervisor_id,ts_ms DESC,origin_store_id DESC,origin_seq DESC,review_uid DESC);
CREATE INDEX IF NOT EXISTS honor_candidates_reviewer ON persona_review_candidates(reviewer_id);
CREATE INDEX IF NOT EXISTS honor_candidates_supervisor ON persona_review_candidates(supervisor_id);
CREATE TABLE IF NOT EXISTS persona_reviews(
 review_uid TEXT PRIMARY KEY,origin_ticket_id TEXT NOT NULL,target_root_id TEXT NOT NULL,
 attempt_epoch INTEGER NOT NULL,submission_rev TEXT NOT NULL,score INTEGER NOT NULL CHECK(score BETWEEN 0 AND 5),
 note TEXT NOT NULL,ts_ms INTEGER NOT NULL,origin_store_id TEXT NOT NULL,origin_seq INTEGER NOT NULL,
 reviewer_id TEXT,supervisor_id TEXT,project_id TEXT,payload_json TEXT NOT NULL);

CREATE UNIQUE INDEX IF NOT EXISTS honor_negative_once ON persona_reviews
 (origin_ticket_id,target_root_id,attempt_epoch,submission_rev) WHERE score < 3;
CREATE INDEX IF NOT EXISTS honor_reviews_target ON persona_reviews(target_root_id,origin_ticket_id,attempt_epoch);
CREATE INDEX IF NOT EXISTS honor_reviews_project ON persona_reviews(target_root_id,project_id,score);
CREATE INDEX IF NOT EXISTS honor_reviews_recent ON persona_reviews(target_root_id,ts_ms DESC,origin_store_id DESC,origin_seq DESC);
CREATE INDEX IF NOT EXISTS honor_reviews_supervisor ON persona_reviews(supervisor_id,origin_ticket_id,attempt_epoch);
CREATE INDEX IF NOT EXISTS honor_reviews_supervisor_recent ON persona_reviews(supervisor_id,ts_ms DESC,origin_store_id DESC,origin_seq DESC);
CREATE INDEX IF NOT EXISTS honor_reviews_reviewer ON persona_reviews(reviewer_id);
CREATE TABLE IF NOT EXISTS persona_honor_ticket_stats(
 persona_id TEXT NOT NULL,origin_ticket_id TEXT NOT NULL,attempt_epoch INTEGER NOT NULL,
 coins INTEGER NOT NULL,reviewed INTEGER NOT NULL,first_pass INTEGER NOT NULL,
 c0 INTEGER NOT NULL,c1 INTEGER NOT NULL,c2 INTEGER NOT NULL,c3 INTEGER NOT NULL,c4 INTEGER NOT NULL,c5 INTEGER NOT NULL,
 PRIMARY KEY(persona_id,origin_ticket_id,attempt_epoch));
CREATE TABLE IF NOT EXISTS persona_honor_completions(
 persona_root_id TEXT NOT NULL,origin_ticket_id TEXT NOT NULL,review_uid TEXT NOT NULL,
 PRIMARY KEY(persona_root_id,origin_ticket_id));
CREATE TABLE IF NOT EXISTS persona_honor_completion_candidates(
 completion_uid TEXT PRIMARY KEY,target_root_id TEXT NOT NULL,origin_ticket_id TEXT NOT NULL,
 attempt_epoch INTEGER NOT NULL,payload_json TEXT NOT NULL);
CREATE INDEX IF NOT EXISTS honor_completion_ticket ON persona_honor_completion_candidates(target_root_id,origin_ticket_id,attempt_epoch);
CREATE TABLE IF NOT EXISTS persona_honor_projects(
 persona_root_id TEXT NOT NULL,project_id TEXT NOT NULL,PRIMARY KEY(persona_root_id,project_id));
CREATE TABLE IF NOT EXISTS persona_verified_returns(
 session_uid TEXT PRIMARY KEY,persona_root_id TEXT NOT NULL,qualifying_event_uid TEXT NOT NULL UNIQUE,committed_ms INTEGER NOT NULL);
CREATE TABLE IF NOT EXISTS persona_honor_revocation_facts(
 failed_review_uid TEXT PRIMARY KEY,invalidates_review_uid TEXT NOT NULL,target_root_id TEXT NOT NULL,
 origin_ticket_id TEXT NOT NULL,attempt_epoch INTEGER NOT NULL,submission_rev TEXT NOT NULL,
 authority TEXT NOT NULL CHECK(authority IN ('operator','supervisor')));
CREATE INDEX IF NOT EXISTS honor_revocation_reference ON persona_honor_revocation_facts(invalidates_review_uid,target_root_id,origin_ticket_id,attempt_epoch,submission_rev,failed_review_uid);
CREATE INDEX IF NOT EXISTS honor_revocation_ticket ON persona_honor_revocation_facts(target_root_id,origin_ticket_id,invalidates_review_uid);
CREATE TABLE IF NOT EXISTS persona_honor_invalidations(invalidated_review_uid TEXT PRIMARY KEY,reviewer_id TEXT NOT NULL,failed_review_uid TEXT NOT NULL,target_root_id TEXT NOT NULL,origin_ticket_id TEXT NOT NULL,attempt_epoch INTEGER NOT NULL);
CREATE INDEX IF NOT EXISTS honor_invalidation_reviewer ON persona_honor_invalidations(reviewer_id);
CREATE INDEX IF NOT EXISTS honor_invalidation_ticket ON persona_honor_invalidations(target_root_id,origin_ticket_id,attempt_epoch);
CREATE TABLE IF NOT EXISTS persona_honor_migrations(migration TEXT PRIMARY KEY);
CREATE TABLE IF NOT EXISTS persona_honor_credit_corrections(review_uid TEXT PRIMARY KEY);
CREATE TABLE IF NOT EXISTS persona_honor_review_receipts(review_uid TEXT PRIMARY KEY,delta_coins INTEGER NOT NULL);
CREATE TABLE IF NOT EXISTS persona_honor_session_events(session_uid TEXT NOT NULL,event_uid TEXT NOT NULL,persona_root_id TEXT NOT NULL,ts_ms INTEGER NOT NULL,review_uid TEXT,PRIMARY KEY(session_uid,event_uid));
CREATE INDEX IF NOT EXISTS honor_session_events_review ON persona_honor_session_events(review_uid);
CREATE INDEX IF NOT EXISTS honor_session_events_event ON persona_honor_session_events(event_uid);
CREATE INDEX IF NOT EXISTS honor_session_events_persona ON persona_honor_session_events(persona_root_id);
CREATE TABLE IF NOT EXISTS persona_honor_accomplishments(review_uid TEXT PRIMARY KEY,accomplishment_id INTEGER NOT NULL,target_root_id TEXT NOT NULL,origin_ticket_id TEXT NOT NULL,attempt_epoch INTEGER NOT NULL);
CREATE INDEX IF NOT EXISTS honor_accomplishment_ticket ON persona_honor_accomplishments(target_root_id,origin_ticket_id,attempt_epoch);
CREATE INDEX IF NOT EXISTS honor_returns_persona ON persona_verified_returns(persona_root_id);
";

#[path = "honor_ticket_migration.rs"]
mod ticket_migration;

#[cfg(test)]
#[path = "honor_ticket_tests.rs"]
mod ticket_tests;
