//! Atomic migration of legacy balances into audit-only history.
use super::store::PersonaStore;
use rusqlite::Connection;

pub(crate) const HONOR_COLUMNS: &[(&str, &str)] = &[
    ("total_coins", "INTEGER NOT NULL DEFAULT 0"),
    ("evaluated_tickets", "INTEGER NOT NULL DEFAULT 0"),
    ("last_review_score", "INTEGER"),
    ("role_tier", "TEXT NOT NULL DEFAULT 'worker'"),
    ("retired_by_operator", "INTEGER NOT NULL DEFAULT 0"),
    ("mark_count_0", "INTEGER NOT NULL DEFAULT 0"),
    ("mark_count_1", "INTEGER NOT NULL DEFAULT 0"),
    ("mark_count_2", "INTEGER NOT NULL DEFAULT 0"),
    ("mark_count_3", "INTEGER NOT NULL DEFAULT 0"),
    ("mark_count_4", "INTEGER NOT NULL DEFAULT 0"),
    ("mark_count_5", "INTEGER NOT NULL DEFAULT 0"),
    ("first_pass_tickets", "INTEGER NOT NULL DEFAULT 0"),
    ("verified_projects_count", "INTEGER NOT NULL DEFAULT 0"),
    ("whammy_count", "INTEGER NOT NULL DEFAULT 0"),
    ("reviews_completed", "INTEGER NOT NULL DEFAULT 0"),
    ("defects_caught", "INTEGER NOT NULL DEFAULT 0"),
    ("escaped_defects", "INTEGER NOT NULL DEFAULT 0"),
    ("prev_session_end_ms", "INTEGER"),
    ("current_session_start_ms", "INTEGER"),
    ("is_returned_session", "INTEGER NOT NULL DEFAULT 0"),
];
pub(crate) fn detect_honor_cols(db: &Connection) -> bool {
    db.prepare("SELECT total_coins FROM personas LIMIT 0")
        .is_ok()
}
impl PersonaStore {
    pub(crate) fn ensure_honor_schema(&mut self) -> Result<(), String> {
        self.transaction(|| {
            let mut q = self.db.prepare("PRAGMA table_info(personas)").map_err(|e|e.to_string())?;
            let columns = q.query_map([], |r|r.get::<_,String>(1)).map_err(|e|e.to_string())?.collect::<rusqlite::Result<Vec<_>>>().map_err(|e|e.to_string())?;
            if !columns.iter().any(|c|c=="total_coins") {
                // Preserve pre-review counters as audit history; launch count is not verified work.
                self.db.execute_batch("CREATE TABLE IF NOT EXISTS persona_legacy_metrics AS SELECT persona_id,reincarnations,completed_tickets,projects_count,coin_balance,lifetime_earned_coins FROM personas;
                    UPDATE personas SET reincarnations=0,completed_tickets=0,projects_count=0;")
                    .map_err(|e|e.to_string())?;
            }
            for (name, def) in HONOR_COLUMNS {
                if !columns.iter().any(|c|c==name) {
                    self.db.execute_batch(&format!("ALTER TABLE personas ADD COLUMN {name} {def};")).map_err(|e|e.to_string())?;
                }
            }
            self.db.execute_batch("
                CREATE INDEX IF NOT EXISTS idx_persona_name_nocase ON personas(display_name COLLATE NOCASE);
                CREATE INDEX IF NOT EXISTS idx_persona_id_nocase ON personas(persona_id COLLATE NOCASE);
                CREATE INDEX IF NOT EXISTS idx_persona_run_nocase ON persona_active_leases(run_id COLLATE NOCASE);
                CREATE INDEX IF NOT EXISTS idx_persona_lease_persona ON persona_active_leases(persona_id);
                CREATE INDEX IF NOT EXISTS idx_persona_acc_event ON persona_accomplishments(event_seq);
                CREATE INDEX IF NOT EXISTS idx_persona_return_candidates ON personas(persona_id)
                  WHERE status IN ('eligible','retired') AND consolidated_into IS NULL AND role_tier='worker' AND retired_by_operator=0 AND evaluated_tickets>0 AND total_coins/evaluated_tickets>=10;
                CREATE TABLE IF NOT EXISTS persona_whammy_markers(persona_root_id TEXT PRIMARY KEY,ts_ms INTEGER NOT NULL,origin_store_id TEXT NOT NULL,origin_seq INTEGER NOT NULL);
                CREATE TABLE IF NOT EXISTS persona_governance_applied(event_uid TEXT PRIMARY KEY);
                CREATE TABLE IF NOT EXISTS persona_governance_markers(persona_root_id TEXT NOT NULL,kind TEXT NOT NULL,ts_ms INTEGER NOT NULL,origin_store_id TEXT NOT NULL,origin_seq INTEGER NOT NULL,PRIMARY KEY(persona_root_id,kind));
                CREATE TABLE IF NOT EXISTS persona_honor_ingested(event_uid TEXT PRIMARY KEY,kind TEXT NOT NULL,ledger_event_seq INTEGER NOT NULL);
                CREATE INDEX IF NOT EXISTS idx_persona_consolidated ON personas(consolidated_into);
            ").map_err(|e|e.to_string())?;
            self.ensure_honor_review_schema()?;
            self.ensure_identity_history_schema()?;
            self.db.pragma_update(None,"user_version",3).map_err(|e|e.to_string())?;
            Ok(())
        })?;
        self.has_honor_cols = true;
        Ok(())
    }
}
