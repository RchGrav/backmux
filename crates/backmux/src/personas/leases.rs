//! Active persona lease management, multi-sibling `CODEX_THREAD_ID` locking,
//! and dead-PID stale lease reclamation (#133).
use super::store::{ledger_path, PersonaStore};
use super::{now_ms, PersonaAccount};
use rusqlite::{params, OptionalExtension};
use std::path::Path;
#[path = "lease_policy.rs"]
mod policy;
#[path = "lease_sessions.rs"]
mod sessions;

pub(crate) const LEASE_MIGRATION_SQL: &str = "
DROP INDEX IF EXISTS one_persona_per_thread;
DROP INDEX IF EXISTS idx_leases_thread;
CREATE INDEX IF NOT EXISTS idx_leases_thread_lookup ON persona_active_leases(harness_thread_id);
CREATE INDEX IF NOT EXISTS idx_leases_node ON persona_active_leases(node_id);
CREATE TRIGGER IF NOT EXISTS trg_one_persona_per_thread_ins
BEFORE INSERT ON persona_active_leases
WHEN NEW.harness_thread_id IS NOT NULL AND NEW.harness_thread_id != ''
BEGIN
  SELECT RAISE(ABORT, 'one_persona_per_thread: harness_thread_id already leased to another persona')
  WHERE EXISTS (
    SELECT 1 FROM persona_active_leases
    WHERE harness_thread_id = NEW.harness_thread_id
      AND persona_id != NEW.persona_id
  );
END;
CREATE TRIGGER IF NOT EXISTS trg_one_persona_per_thread_upd
BEFORE UPDATE OF persona_id, harness_thread_id ON persona_active_leases
WHEN NEW.harness_thread_id IS NOT NULL AND NEW.harness_thread_id != ''
BEGIN
  SELECT RAISE(ABORT, 'one_persona_per_thread: harness_thread_id already leased to another persona')
  WHERE EXISTS (
    SELECT 1 FROM persona_active_leases
    WHERE harness_thread_id = NEW.harness_thread_id
      AND persona_id != NEW.persona_id
      AND run_id != NEW.run_id
  );
END;
";

fn is_pid_alive(pid: i32) -> bool {
    if pid <= 0 {
        return false;
    }
    if unsafe { libc::kill(pid, 0) } == 0 {
        return true;
    }
    std::io::Error::last_os_error().raw_os_error() != Some(libc::ESRCH)
}

fn record_indicates_dead(store_dir: &Path, run_id: &str) -> bool {
    if run_id.len() != 12 || !run_id.bytes().all(|b| b.is_ascii_hexdigit()) {
        return false;
    }
    let path = store_dir
        .join("records")
        .join(format!("{}.json", run_id.to_ascii_lowercase()));
    let Ok(raw) = std::fs::read_to_string(path) else {
        return false;
    };
    let Ok(v) = serde_json::from_str::<serde_json::Value>(&raw) else {
        return false;
    };
    if let Some(st) = v["state"].as_str() {
        if matches!(
            st.to_ascii_lowercase().as_str(),
            "exited" | "failed" | "lost" | "stopped"
        ) {
            return true;
        }
    }
    if v.get("exit_code").is_some_and(|x| !x.is_null())
        || v.get("term_signal").is_some_and(|x| !x.is_null())
    {
        return true;
    }
    if let Some(pid) = v["pid"].as_i64().and_then(|p| i32::try_from(p).ok()) {
        if pid > 0 && !is_pid_alive(pid) {
            return true;
        }
    }
    false
}

impl PersonaStore {
    pub(crate) fn ensure_lease_schema(&self) -> Result<(), String> {
        let mut stmt = self
            .db
            .prepare("PRAGMA table_info(persona_active_leases)")
            .map_err(|e| e.to_string())?;
        let has_pid = stmt
            .query_map([], |r| r.get::<_, String>(1))
            .map_err(|e| e.to_string())?
            .filter_map(|r| r.ok())
            .any(|name| name == "pid");
        drop(stmt);
        if !has_pid {
            self.db
                .execute(
                    "ALTER TABLE persona_active_leases ADD COLUMN pid INTEGER",
                    [],
                )
                .map_err(|e| e.to_string())?;
        }
        self.ensure_session_schema()?;
        self.db
            .execute_batch(LEASE_MIGRATION_SQL)
            .map_err(|e| e.to_string())
    }

    /// Resolve strictly via active `run_id` lease (never decorative `display_name`).
    pub fn resolve_active_run(&self, run_id: &str) -> Result<Option<PersonaAccount>, String> {
        let rid = run_id.trim();
        if rid.is_empty() {
            return Ok(None);
        }
        let pid: Option<String> = self
            .db
            .query_row(
                if self.has_honor_cols { "SELECT persona_id FROM persona_active_leases WHERE run_id=?1 COLLATE NOCASE" } else { "SELECT persona_id FROM persona_active_leases WHERE run_id=?1" },
                [rid],
                |r| r.get(0),
            )
            .optional()
            .map_err(|e| e.to_string())?;
        match pid {
            Some(p) => self.get_by_id(&p),
            None => Ok(None),
        }
    }

    /// Bind an active `(run_id, harness_thread_id, pid) -> persona_id` lease.
    /// Multiple concurrent sibling `run_id`s may share one `(harness_thread_id, persona_id)`.
    pub fn bind_active_lease(
        &self,
        run_id: &str,
        persona_id: &str,
        node_id: &str,
        harness_thread_id: Option<&str>,
    ) -> Result<(), String> {
        self.bind_active_lease_with_pid(run_id, persona_id, node_id, harness_thread_id, None)
    }

    /// Bind an active lease recording the owning process PID for dead-PID reclamation.
    pub fn bind_active_lease_with_pid(
        &self,
        run_id: &str,
        persona_id: &str,
        node_id: &str,
        harness_thread_id: Option<&str>,
        pid: Option<i32>,
    ) -> Result<(), String> {
        let tid = harness_thread_id.map(str::trim).filter(|s| !s.is_empty());
        let pid_val = pid.filter(|&p| p > 0).map(i64::from);
        if let Some(t) = tid {
            if let Some(existing) = self.lookup_lease_by_thread(t)? {
                if existing != persona_id {
                    return Err(format!(
                        "one_persona_per_thread: harness_thread_id '{t}' is already leased to '{existing}'"
                    ));
                }
            }
        }
        if let Some(existing) = self.resolve_active_run(run_id)? {
            if existing.persona_id != persona_id {
                return Err(
                    "persona_lease_conflict: run already belongs to another persona".into(),
                );
            }
        }
        let session = self.session_for_bind(run_id, persona_id, node_id, tid)?;
        self.db
            .execute(
                "INSERT INTO persona_active_leases(run_id,persona_id,node_id,harness_thread_id,started_ms,pid,session_uid,is_returned_session)
                 VALUES(?1,?2,?3,?4,?5,?6,?7,?8)
                 ON CONFLICT(run_id) DO UPDATE SET
                   persona_id=excluded.persona_id,
                   node_id=excluded.node_id,
                   harness_thread_id=COALESCE(excluded.harness_thread_id, persona_active_leases.harness_thread_id),
                   pid=COALESCE(excluded.pid, persona_active_leases.pid)",
                params![run_id, persona_id, node_id, tid, session.2, pid_val, session.0,session.1],
            )
            .map_err(|e| format!("cannot bind persona lease: {e}"))?;
        self.db
            .execute(
                "UPDATE personas SET status='active', updated_ms=?1 WHERE persona_id=?2 AND status!='consolidated'",
                params![now_ms(), persona_id],
            )
            .map_err(|e| e.to_string())?;
        Ok(())
    }

    /// Look up existing persona leased to a shared `harness_thread_id` (`CODEX_THREAD_ID`, Invariant A).
    pub fn lookup_lease_by_thread(
        &self,
        harness_thread_id: &str,
    ) -> Result<Option<String>, String> {
        let tid = harness_thread_id.trim();
        if tid.is_empty() {
            return Ok(None);
        }
        self.db
            .query_row(
                "SELECT persona_id FROM persona_active_leases WHERE harness_thread_id=?1 LIMIT 1",
                [tid],
                |r| r.get::<_, String>(0),
            )
            .optional()
            .map_err(|e| e.to_string())
    }

    /// Release one lease. Only the final sibling ends its shared session.
    pub fn release_lease(&self, run_id: &str) -> Result<(), String> {
        let record: Option<(String,String)> = self.db.query_row(
            "SELECT persona_id,session_uid FROM persona_active_leases WHERE run_id=?1 COLLATE NOCASE",
            [run_id.trim()], |r| Ok((r.get(0)?,r.get(1)?)),
        ).optional().map_err(|e| e.to_string())?;
        let Some((persona_id, session_uid)) = record else {
            return Ok(());
        };
        self.db
            .execute(
                "DELETE FROM persona_active_leases WHERE run_id=?1 COLLATE NOCASE",
                [run_id.trim()],
            )
            .map_err(|e| e.to_string())?;
        let active: bool = self
            .db
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM persona_active_leases WHERE persona_id=?1)",
                [&persona_id],
                |r| r.get(0),
            )
            .map_err(|e| e.to_string())?;
        if !active {
            let ts = now_ms();
            self.db.execute("UPDATE persona_sessions SET ended_ms=?1 WHERE session_uid=?2 AND ended_ms IS NULL",
                params![ts,session_uid]).map_err(|e| e.to_string())?;
            if !session_uid.is_empty() {
                self.append_session_event("HonorSessionEnded", &session_uid)?;
            }
            if let Some(account) = self.get_by_id(&persona_id)? {
                let state = if account.consolidated_into.is_some() {
                    "consolidated"
                } else if !account.retired_by_operator
                    && (account.role_tier != super::PersonaRoleTier::Worker
                        || super::lottery::has_return_rating(&account))
                {
                    "eligible"
                } else {
                    "retired"
                };
                self.db
                    .execute(
                        "UPDATE personas SET status=?1,updated_ms=?2,prev_session_end_ms=?2,
                    is_returned_session=0 WHERE persona_id=?3",
                        params![state, ts, persona_id],
                    )
                    .map_err(|e| e.to_string())?;
            }
        }
        Ok(())
    }

    /// Reclaim stale leases on `local_node_id` whose recorded PID is dead (`ESRCH`)
    /// or whose process record JSON indicates exit/failure.
    pub fn reclaim_stale_leases(
        &self,
        store_dir: &Path,
        local_node_id: &str,
    ) -> Result<usize, String> {
        let mut stmt = self
            .db
            .prepare("SELECT run_id, pid FROM persona_active_leases WHERE node_id=?1")
            .map_err(|e| e.to_string())?;
        let rows: Vec<(String, Option<i64>)> = stmt
            .query_map([local_node_id], |r| Ok((r.get(0)?, r.get(1)?)))
            .map_err(|e| e.to_string())?
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(|e| e.to_string())?;
        drop(stmt);
        let mut reclaimed = 0usize;
        for (run_id, pid_opt) in rows {
            let dead_pid = pid_opt
                .and_then(|p| i32::try_from(p).ok())
                .is_some_and(|p| p > 0 && !is_pid_alive(p));
            if dead_pid || record_indicates_dead(store_dir, &run_id) {
                self.release_lease(&run_id)?;
                reclaimed += 1;
            }
        }
        Ok(reclaimed)
    }
}

/// Best-effort lease release on process stop/exit/removal.
/// Strictly no-op if the persona ledger does not exist (never creates files).
pub fn release_lease_if_present(store_dir: &Path, run_id: &str) {
    if store_dir.as_os_str().is_empty() || run_id.trim().is_empty() {
        return;
    }
    if !ledger_path(store_dir).is_file() {
        return;
    }
    if let Ok(store) = PersonaStore::open(store_dir, false) {
        let _ = store.transaction(|| store.release_lease(run_id));
    }
}

/// Best-effort stale dead-PID lease reclamation (used on purge/sweep).
/// Strictly no-op if the persona ledger does not exist (never creates files).
pub fn reclaim_stale_leases_if_present(store_dir: &Path) {
    if store_dir.as_os_str().is_empty() || !ledger_path(store_dir).is_file() {
        return;
    }
    let node_id = crate::peer_mesh::identity::NodeIdentity::load_or_create(store_dir)
        .map(|n| n.node_id)
        .unwrap_or_else(|_| "local".into());
    if let Ok(store) = PersonaStore::open(store_dir, false) {
        let _ = store.transaction(|| store.reclaim_stale_leases(store_dir, &node_id));
    }
}
