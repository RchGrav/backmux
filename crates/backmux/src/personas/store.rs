//! XNU-safe SQLite ledger for persistent Agent Personas, global accomplishments,
//! active harness-thread leases, and strictly project-scoped self-notes (#133).
use super::help_read::{read_accomplishments, read_project_notes_conn, row_to_acc};
use super::{
    now_ms, AccomplishmentRecord, PersonaAccount, PersonaStatus, SelfNoteRecord,
    MAX_PROJECT_NOTES_RING, REENTRY_COST,
};
pub use super::help_read::read_only_help_card;
use rusqlite::{params, Connection, OpenFlags, OptionalExtension};
use std::fs::{self, File, OpenOptions};
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::time::Duration;

const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS personas(
  persona_id TEXT PRIMARY KEY,
  display_name TEXT NOT NULL,
  is_custom_name INTEGER NOT NULL DEFAULT 0,
  custom_color INTEGER,
  status TEXT NOT NULL,
  consolidated_into TEXT,
  coin_balance INTEGER NOT NULL DEFAULT 0,
  lifetime_earned_coins INTEGER NOT NULL DEFAULT 0,
  gifted_coins_received INTEGER NOT NULL DEFAULT 0,
  gifted_coins_sent INTEGER NOT NULL DEFAULT 0,
  reincarnations INTEGER NOT NULL DEFAULT 0,
  projects_count INTEGER NOT NULL DEFAULT 0,
  completed_tickets INTEGER NOT NULL DEFAULT 0,
  supervisor_commendations INTEGER NOT NULL DEFAULT 0,
  recency_heat INTEGER NOT NULL DEFAULT 0,
  skip_streak INTEGER NOT NULL DEFAULT 0,
  last_selected_seq INTEGER NOT NULL DEFAULT 0,
  created_ms INTEGER NOT NULL,
  updated_ms INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS persona_events(
  seq INTEGER PRIMARY KEY AUTOINCREMENT,
  tx_id TEXT NOT NULL UNIQUE,
  ts_ms INTEGER NOT NULL,
  kind TEXT NOT NULL,
  persona_id TEXT NOT NULL,
  counterparty_id TEXT,
  project_id TEXT,
  issue_id INTEGER,
  amount INTEGER NOT NULL DEFAULT 0,
  delta_heat INTEGER NOT NULL DEFAULT 0,
  actor_id TEXT NOT NULL,
  memo TEXT,
  payload_json TEXT
);
CREATE TABLE IF NOT EXISTS persona_accomplishments(
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  event_seq INTEGER NOT NULL REFERENCES persona_events(seq),
  persona_id TEXT NOT NULL,
  earned_by_persona_id TEXT NOT NULL,
  project_id TEXT NOT NULL,
  project_label TEXT NOT NULL,
  issue_id INTEGER,
  award_kind TEXT NOT NULL,
  supervisor_id TEXT NOT NULL,
  summary TEXT NOT NULL,
  created_ms INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_acc_persona ON persona_accomplishments(persona_id, id DESC);
CREATE TABLE IF NOT EXISTS persona_projects(
  persona_id TEXT NOT NULL,
  project_id TEXT NOT NULL,
  PRIMARY KEY(persona_id, project_id)
);
CREATE TABLE IF NOT EXISTS persona_project_notes(
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  project_id TEXT NOT NULL,
  persona_id TEXT NOT NULL,
  body TEXT NOT NULL,
  created_ms INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_notes_proj_persona ON persona_project_notes(project_id, persona_id, id DESC);
CREATE TABLE IF NOT EXISTS persona_active_leases(
  run_id TEXT PRIMARY KEY,
  persona_id TEXT NOT NULL,
  node_id TEXT NOT NULL,
  harness_thread_id TEXT,
  started_ms INTEGER NOT NULL
);
CREATE UNIQUE INDEX IF NOT EXISTS one_persona_per_thread
  ON persona_active_leases(harness_thread_id)
  WHERE harness_thread_id IS NOT NULL AND harness_thread_id != '';
";

pub struct PersonaStore {
    pub(crate) db: Connection,
    _lock: Option<File>,
}

pub fn ledger_path(store_dir: &Path) -> PathBuf {
    store_dir.join("personas").join("ledger.sqlite")
}

fn new_tx_id() -> String {
    use rand::RngCore;
    let mut b = [0u8; 12];
    rand::rngs::OsRng.fill_bytes(&mut b);
    let mut s = String::with_capacity(24);
    for x in b {
        s.push_str(&format!("{x:02x}"));
    }
    s
}

impl PersonaStore {
    /// Open or create `<store_dir>/personas/ledger.sqlite` using an XNU-safe sibling `.sqlite.lock`.
    pub fn open(store_dir: &Path, create: bool) -> Result<Self, String> {
        let dir = store_dir.join("personas");
        if create {
            fs::DirBuilder::new()
                .recursive(true)
                .mode(0o700)
                .create(&dir)
                .map_err(|e| format!("cannot create personas dir: {e}"))?;
        }
        let dir_meta = dir
            .symlink_metadata()
            .map_err(|e| format!("personas store unavailable: {e}"))?;
        if !dir_meta.is_dir()
            || dir_meta.uid() != unsafe { libc::geteuid() }
            || (dir_meta.mode() & 0o077) != 0
        {
            return Err("personas store directory has unsafe ownership or permissions".into());
        }
        let real_dir = dir.canonicalize().map_err(|e| e.to_string())?;
        let db_path = real_dir.join("ledger.sqlite");
        let lock_path = real_dir.join("ledger.sqlite.lock");
        let lock = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(&lock_path)
            .map_err(|e| format!("cannot open persona lock: {e}"))?;
        lock.lock()
            .map_err(|e| format!("cannot acquire persona lock: {e}"))?;

        let db_file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(create)
            .truncate(false)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(&db_path)
            .map_err(|e| format!("cannot open persona ledger: {e}"))?;
        let empty = db_file.metadata().map_err(|e| e.to_string())?.len() == 0;
        drop(db_file);

        let db = Connection::open_with_flags(
            &db_path,
            OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NOFOLLOW,
        )
        .map_err(|e| format!("sqlite open failed: {e}"))?;
        db.busy_timeout(Duration::ZERO).map_err(|e| e.to_string())?;
        db.execute_batch("PRAGMA foreign_keys=ON; PRAGMA trusted_schema=OFF;")
            .map_err(|e| e.to_string())?;
        if create || empty {
            db.execute_batch(SCHEMA).map_err(|e| e.to_string())?;
        }
        Ok(Self {
            db,
            _lock: Some(lock),
        })
    }

    pub fn transaction<T>(&self, f: impl FnOnce() -> Result<T, String>) -> Result<T, String> {
        let tx = self.db.unchecked_transaction().map_err(|e| e.to_string())?;
        let out = f()?;
        tx.commit().map_err(|e| e.to_string())?;
        Ok(out)
    }

    pub(crate) fn row_to_account(r: &rusqlite::Row<'_>) -> rusqlite::Result<PersonaAccount> {
        let status_s: String = r.get(4)?;
        let cons: Option<String> = r.get(5)?;
        let color_opt: Option<i64> = r.get(3)?;
        Ok(PersonaAccount {
            persona_id: r.get(0)?,
            display_name: r.get(1)?,
            is_custom_name: r.get::<_, i64>(2)? != 0,
            custom_color: color_opt.and_then(|c| u8::try_from(c).ok()),
            status: PersonaStatus::from_db(&status_s, cons.clone()),
            consolidated_into: cons,
            coin_balance: r.get::<_, i64>(6)?.max(0) as u64,
            lifetime_earned_coins: r.get::<_, i64>(7)?.max(0) as u64,
            gifted_coins_received: r.get::<_, i64>(8)?.max(0) as u64,
            gifted_coins_sent: r.get::<_, i64>(9)?.max(0) as u64,
            reincarnations: r.get::<_, i64>(10)?.max(0) as u64,
            projects_count: r.get::<_, i64>(11)?.max(0) as u64,
            completed_tickets: r.get::<_, i64>(12)?.max(0) as u64,
            supervisor_commendations: r.get::<_, i64>(13)?.max(0) as u64,
            recency_heat: r.get::<_, i64>(14)?.max(0) as u32,
            skip_streak: r.get::<_, i64>(15)?.max(0) as u32,
            last_selected_seq: r.get::<_, i64>(16)?.max(0) as u64,
            created_ms: r.get(17)?,
            updated_ms: r.get(18)?,
        })
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn append_event(
        &self,
        kind: &str,
        persona_id: &str,
        counterparty_id: Option<&str>,
        project_id: Option<&str>,
        issue_id: Option<i64>,
        amount: i64,
        delta_heat: i64,
        actor_id: &str,
        memo: Option<&str>,
        payload_json: Option<&str>,
    ) -> Result<i64, String> {
        self.db
            .execute(
                "INSERT INTO persona_events(tx_id,ts_ms,kind,persona_id,counterparty_id,project_id,issue_id,amount,delta_heat,actor_id,memo,payload_json)
                 VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12)",
                params![
                    new_tx_id(),
                    now_ms(),
                    kind,
                    persona_id,
                    counterparty_id,
                    project_id,
                    issue_id,
                    amount,
                    delta_heat,
                    actor_id,
                    memo,
                    payload_json
                ],
            )
            .map_err(|e| format!("failed to append persona event: {e}"))?;
        Ok(self.db.last_insert_rowid())
    }

    pub fn create_persona(
        &self,
        persona_id: &str,
        display_name: &str,
        actor_id: &str,
    ) -> Result<PersonaAccount, String> {
        let ts = now_ms();
        self.db
            .execute(
                "INSERT INTO personas(persona_id,display_name,status,created_ms,updated_ms)
                 VALUES(?1,?2,'retired',?3,?3)",
                params![persona_id, display_name, ts],
            )
            .map_err(|e| format!("cannot create persona: {e}"))?;
        self.append_event(
            "PersonaCreated",
            persona_id,
            None,
            None,
            None,
            0,
            0,
            actor_id,
            Some(display_name),
            None,
        )?;
        self.get_by_id(persona_id)?
            .ok_or_else(|| "created persona vanished".into())
    }

    pub fn get_by_id(&self, persona_id: &str) -> Result<Option<PersonaAccount>, String> {
        self.db
            .query_row(
                "SELECT persona_id,display_name,is_custom_name,custom_color,status,consolidated_into,
                        coin_balance,lifetime_earned_coins,gifted_coins_received,gifted_coins_sent,
                        reincarnations,projects_count,completed_tickets,supervisor_commendations,
                        recency_heat,skip_streak,last_selected_seq,created_ms,updated_ms
                 FROM personas WHERE persona_id=?1",
                [persona_id],
                Self::row_to_account,
            )
            .optional()
            .map_err(|e| e.to_string())
    }

    /// Resolve by exact `persona_id`, active `run_id` lease, or case-insensitive `display_name`.
    pub fn resolve(&self, selector: &str) -> Result<Option<PersonaAccount>, String> {
        let sel = selector.trim();
        if sel.is_empty() {
            return Ok(None);
        }
        if let Some(p) = self.get_by_id(sel)? {
            return Ok(Some(p));
        }
        if let Some(pid) = self
            .db
            .query_row(
                "SELECT persona_id FROM persona_active_leases WHERE lower(run_id)=lower(?1)",
                [sel],
                |r| r.get::<_, String>(0),
            )
            .optional()
            .map_err(|e| e.to_string())?
        {
            return self.get_by_id(&pid);
        }
        self.db
            .query_row(
                "SELECT persona_id,display_name,is_custom_name,custom_color,status,consolidated_into,
                        coin_balance,lifetime_earned_coins,gifted_coins_received,gifted_coins_sent,
                        reincarnations,projects_count,completed_tickets,supervisor_commendations,
                        recency_heat,skip_streak,last_selected_seq,created_ms,updated_ms
                 FROM personas WHERE lower(display_name)=lower(?1)
                 ORDER BY CASE WHEN status='consolidated' THEN 1 ELSE 0 END, updated_ms DESC LIMIT 1",
                [sel],
                Self::row_to_account,
            )
            .optional()
            .map_err(|e| e.to_string())
    }

    pub fn list_all(&self) -> Result<Vec<PersonaAccount>, String> {
        let mut q = self
            .db
            .prepare(
                "SELECT persona_id,display_name,is_custom_name,custom_color,status,consolidated_into,
                        coin_balance,lifetime_earned_coins,gifted_coins_received,gifted_coins_sent,
                        reincarnations,projects_count,completed_tickets,supervisor_commendations,
                        recency_heat,skip_streak,last_selected_seq,created_ms,updated_ms
                 FROM personas ORDER BY lifetime_earned_coins DESC, coin_balance DESC, persona_id ASC",
            )
            .map_err(|e| e.to_string())?;
        let rows = q
            .query_map([], Self::row_to_account)
            .map_err(|e| e.to_string())?
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(|e| e.to_string())?;
        Ok(rows)
    }

    pub fn leaderboard(
        &self,
        include_all: bool,
        active_only: bool,
        sort_by_balance: bool,
        limit: usize,
    ) -> Result<Vec<PersonaAccount>, String> {
        let order = if sort_by_balance {
            "coin_balance DESC, lifetime_earned_coins DESC, persona_id ASC"
        } else {
            "lifetime_earned_coins DESC, coin_balance DESC, persona_id ASC"
        };
        let filter = if active_only {
            "WHERE status IN ('active','eligible')"
        } else if include_all {
            ""
        } else {
            "WHERE status != 'consolidated'"
        };
        let sql = format!(
            "SELECT persona_id,display_name,is_custom_name,custom_color,status,consolidated_into,
                    coin_balance,lifetime_earned_coins,gifted_coins_received,gifted_coins_sent,
                    reincarnations,projects_count,completed_tickets,supervisor_commendations,
                    recency_heat,skip_streak,last_selected_seq,created_ms,updated_ms
             FROM personas {filter} ORDER BY {order} LIMIT ?1"
        );
        let mut q = self.db.prepare(&sql).map_err(|e| e.to_string())?;
        let rows = q
            .query_map([limit.clamp(1, 200) as i64], Self::row_to_account)
            .map_err(|e| e.to_string())?
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(|e| e.to_string())?;
        Ok(rows)
    }

    pub fn accomplishments_for(
        &self,
        persona_id: &str,
        limit: usize,
    ) -> Result<Vec<AccomplishmentRecord>, String> {
        read_accomplishments(&self.db, persona_id, limit)
    }

    pub fn search_accomplishments(
        &self,
        keywords: &str,
        limit: usize,
    ) -> Result<Vec<(PersonaAccount, AccomplishmentRecord)>, String> {
        let pat = format!("%{}%", keywords.trim().to_ascii_lowercase());
        let mut q = self
            .db
            .prepare(
                "SELECT id,persona_id,earned_by_persona_id,project_id,project_label,issue_id,award_kind,supervisor_id,summary,created_ms
                 FROM persona_accomplishments
                 WHERE lower(summary) LIKE ?1 OR lower(project_label) LIKE ?1
                 ORDER BY id DESC LIMIT ?2",
            )
            .map_err(|e| e.to_string())?;
        let accs = q
            .query_map(params![pat, limit.clamp(1, 100) as i64], row_to_acc)
            .map_err(|e| e.to_string())?
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(|e| e.to_string())?;
        let mut out = Vec::new();
        for a in accs {
            if let Some(p) = self.get_by_id(&a.persona_id)? {
                out.push((p, a));
            }
        }
        Ok(out)
    }

    /// Record a strictly project-scoped "Note to Future Self" (bounded ring of latest 3 per project).
    pub fn record_self_note(
        &self,
        project_id: &str,
        persona_id: &str,
        raw_body: &str,
        actor_id: &str,
    ) -> Result<SelfNoteRecord, String> {
        if project_id.trim().is_empty() {
            return Err("Notes to Future Self require an active project_id.".into());
        }
        let body = crate::agent_text::sanitize_agent_text(raw_body)
            .replace(['\r', '\n'], " ")
            .trim()
            .chars()
            .take(super::MAX_SELF_NOTE_CHARS)
            .collect::<String>();
        if body.is_empty() {
            return Err("Self-note text must not be empty.".into());
        }
        let ts = now_ms();
        self.transaction(|| {
            if self.get_by_id(persona_id)?.is_none() {
                return Err(format!("Unknown persona '{persona_id}'."));
            }
            self.db
                .execute(
                    "INSERT INTO persona_project_notes(project_id,persona_id,body,created_ms) VALUES(?1,?2,?3,?4)",
                    params![project_id, persona_id, body, ts],
                )
                .map_err(|e| e.to_string())?;
            let id = self.db.last_insert_rowid();
            self.db
                .execute(
                    "DELETE FROM persona_project_notes
                     WHERE project_id=?1 AND persona_id=?2
                       AND id NOT IN (
                         SELECT id FROM persona_project_notes
                         WHERE project_id=?1 AND persona_id=?2
                         ORDER BY id DESC LIMIT ?3
                       )",
                    params![project_id, persona_id, MAX_PROJECT_NOTES_RING as i64],
                )
                .map_err(|e| e.to_string())?;
            self.append_event(
                "SelfNoteRecorded",
                persona_id,
                None,
                Some(project_id),
                None,
                0,
                0,
                actor_id,
                Some(&body),
                None,
            )?;
            Ok(SelfNoteRecord {
                id,
                project_id: project_id.to_string(),
                persona_id: persona_id.to_string(),
                body,
                created_ms: ts,
            })
        })
    }

    /// Read self-notes filtered strictly to `caller_current_project_id` (empty if `None`).
    pub fn read_project_notes(
        &self,
        persona_id: &str,
        caller_current_project_id: Option<&str>,
    ) -> Result<Vec<SelfNoteRecord>, String> {
        read_project_notes_conn(&self.db, persona_id, caller_current_project_id)
    }

    /// Bind an active `(run_id, harness_thread_id) -> persona_id` lease.
    pub fn bind_active_lease(
        &self,
        run_id: &str,
        persona_id: &str,
        node_id: &str,
        harness_thread_id: Option<&str>,
    ) -> Result<(), String> {
        let tid = harness_thread_id.map(str::trim).filter(|s| !s.is_empty());
        self.db
            .execute(
                "INSERT INTO persona_active_leases(run_id,persona_id,node_id,harness_thread_id,started_ms)
                 VALUES(?1,?2,?3,?4,?5)
                 ON CONFLICT(run_id) DO UPDATE SET
                   persona_id=excluded.persona_id,
                   node_id=excluded.node_id,
                   harness_thread_id=COALESCE(excluded.harness_thread_id, persona_active_leases.harness_thread_id)",
                params![run_id, persona_id, node_id, tid, now_ms()],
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
    pub fn lookup_lease_by_thread(&self, harness_thread_id: &str) -> Result<Option<String>, String> {
        let tid = harness_thread_id.trim();
        if tid.is_empty() {
            return Ok(None);
        }
        self.db
            .query_row(
                "SELECT persona_id FROM persona_active_leases WHERE harness_thread_id=?1",
                [tid],
                |r| r.get::<_, String>(0),
            )
            .optional()
            .map_err(|e| e.to_string())
    }

    /// Release an active `run_id` lease, transitioning `Active -> Eligible` (>=10 coins) or `Retired`.
    pub fn release_lease(&self, run_id: &str) -> Result<(), String> {
        let pid: Option<String> = self
            .db
            .query_row(
                "SELECT persona_id FROM persona_active_leases WHERE run_id=?1",
                [run_id],
                |r| r.get(0),
            )
            .optional()
            .map_err(|e| e.to_string())?;
        self.db
            .execute("DELETE FROM persona_active_leases WHERE run_id=?1", [run_id])
            .map_err(|e| e.to_string())?;
        if let Some(persona_id) = pid {
            let still_active: i64 = self
                .db
                .query_row(
                    "SELECT COUNT(*) FROM persona_active_leases WHERE persona_id=?1",
                    [&persona_id],
                    |r| r.get(0),
                )
                .map_err(|e| e.to_string())?;
            if still_active == 0 {
                self.db
                    .execute(
                        "UPDATE personas
                         SET status=CASE WHEN status='consolidated' THEN 'consolidated'
                                         WHEN coin_balance>=?1 THEN 'eligible'
                                         ELSE 'retired' END,
                             updated_ms=?2
                         WHERE persona_id=?3",
                        params![REENTRY_COST as i64, now_ms(), persona_id],
                    )
                    .map_err(|e| e.to_string())?;
            }
        }
        Ok(())
    }
}
