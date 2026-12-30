//! Idle selection and explicit assignment policy.
use super::super::{PersonaAccount, PersonaRoleTier, PersonaStatus};
use super::PersonaStore;
use rusqlite::{params, OptionalExtension};
use std::path::Path;

impl PersonaStore {
    /// Verify that `persona_id` has no active lease on another live process
    /// (after dead-PID / exited-record reclamation). Sibling runs sharing the
    /// exact same non-empty `harness_thread_id` are permitted by Invariant A.
    pub fn verify_no_conflicting_lease(
        &self,
        persona_id: &str,
        current_run_id: &str,
        harness_thread_id: Option<&str>,
    ) -> Result<(), String> {
        let tid = harness_thread_id.map(str::trim).filter(|s| !s.is_empty());
        let conflicting:Option<String>=self.db.query_row(
            "SELECT run_id FROM persona_active_leases WHERE persona_id=?1
             AND run_id!=?2 COLLATE NOCASE AND (?3 IS NULL OR harness_thread_id IS NULL OR harness_thread_id!=?3)
             LIMIT 1",params![persona_id,current_run_id,tid],|r|r.get(0))
             .optional().map_err(|e|e.to_string())?;
        if let Some(existing_run) = conflicting {
            return Err(format!("persona_lease_conflict: persona '{persona_id}' is already active on live process '{existing_run}'."));
        }
        Ok(())
    }

    /// Explicit selection obeys retirement and worker eligibility; upper tiers auto-return.
    #[allow(clippy::too_many_arguments)]
    pub fn resurrect_chosen_persona(
        &self,
        store_dir: &Path,
        selector: &str,
        run_id: &str,
        node_id: &str,
        harness_thread_id: Option<&str>,
        pid: Option<i32>,
        _legacy_charge: bool,
        _actor_id: &str,
    ) -> Result<(PersonaAccount, bool, Option<i64>), String> {
        self.transaction(|| {
            self.reclaim_stale_leases(store_dir, node_id)?;
            let acct = self
                .resolve(selector)?
                .ok_or_else(|| format!("Unknown persona '{selector}'"))?;
            if acct.consolidated_into.is_some() || acct.retired_by_operator {
                return Err("persona_not_available: select another persona".into());
            }
            self.verify_no_conflicting_lease(&acct.persona_id, run_id, harness_thread_id)?;
            let returning = acct.status != PersonaStatus::Active
                && (acct.prev_session_end_ms.is_some() || acct.evaluated_tickets > 0);
            if returning
                && acct.role_tier == PersonaRoleTier::Worker
                && !super::super::lottery::has_return_rating(&acct)
            {
                return Err("persona_not_eligible: select another idle persona".into());
            }
            let already_bound = self.resolve_active_run(run_id)?.is_some();
            self.bind_active_lease_with_pid(
                run_id,
                &acct.persona_id,
                node_id,
                harness_thread_id,
                pid,
            )?;
            if returning {
                self.mark_returned_session(run_id)?;
            }
            let uid: String = self
                .db
                .query_row(
                    "SELECT session_uid FROM persona_active_leases WHERE run_id=?1 COLLATE NOCASE",
                    [run_id],
                    |r| r.get(0),
                )
                .map_err(|e| e.to_string())?;
            if !already_bound {
                self.append_session_event("HonorSessionStarted", &uid)?;
            }
            Ok((self.get_by_id(&acct.persona_id)?.unwrap(), returning, None))
        })
    }

    pub(crate) fn idle_draw_candidates(&self) -> Result<Vec<PersonaAccount>, String> {
        let sql = format!(
            "{} WHERE status IN ('eligible','retired') AND consolidated_into IS NULL
            AND role_tier='worker' AND retired_by_operator=0 AND evaluated_tickets>0
            AND total_coins/evaluated_tickets>=10 ORDER BY persona_id LIMIT 65537",
            super::super::store::personas_select_sql(self.has_v2_cols, self.has_honor_cols)
        );
        let mut stmt = self.db.prepare(&sql).map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map([], Self::row_to_account)
            .map_err(|e| e.to_string())?
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(|e| e.to_string())?;
        Ok(rows)
    }
}

#[cfg(test)]
#[path = "tests_economy_resurrection.rs"]
mod tests;
