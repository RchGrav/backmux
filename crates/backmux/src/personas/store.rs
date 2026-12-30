//! XNU-safe SQLite ledger for persistent Agent Personas, global accomplishments,
//! active harness-thread leases, and strictly project-scoped self-notes (#133).
pub use super::help_read::read_only_help_card;
pub use super::leases::{reclaim_stale_leases_if_present, release_lease_if_present};
use super::{now_ms, PersonaAccount, PersonaStatus};
use rusqlite::{
    params, Connection, OpenFlags, OptionalExtension, Transaction, TransactionBehavior,
};
use std::fs::{self, File, OpenOptions};
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::time::Duration;

const BUSY_TIMEOUT: Duration = Duration::from_millis(5000);

const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS personas(
  persona_id TEXT PRIMARY KEY,
  display_name TEXT NOT NULL,
  is_custom_name INTEGER NOT NULL DEFAULT 0,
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
  updated_ms INTEGER NOT NULL,
  has_personal_workspace INTEGER NOT NULL DEFAULT 0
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
  started_ms INTEGER NOT NULL,
  pid INTEGER
);
";

pub struct PersonaStore {
    pub(crate) db: Connection,
    pub(crate) has_v2_cols: bool,
    pub(crate) has_honor_cols: bool,
    _lock: Option<File>,
}

pub(crate) fn detect_v2_cols(db: &Connection) -> bool {
    let Ok(mut stmt) = db.prepare("PRAGMA table_info(personas)") else {
        return false;
    };
    let cols: Vec<String> = stmt
        .query_map([], |r| r.get::<_, String>(1))
        .ok()
        .into_iter()
        .flatten()
        .filter_map(Result::ok)
        .collect();
    cols.iter().any(|c| c == "has_personal_workspace")

}

pub(crate) fn personas_select_sql(has_v2_cols: bool, has_honor_cols: bool) -> String {
    let legacy = if has_v2_cols {
        "SELECT persona_id,display_name,is_custom_name,NULL,status,consolidated_into,
                0,0,0,0,
                reincarnations,projects_count,completed_tickets,0,
                recency_heat,skip_streak,last_selected_seq,created_ms,updated_ms,
                has_personal_workspace,NULL,NULL
         FROM personas"
    } else {
        "SELECT persona_id,display_name,is_custom_name,NULL,status,consolidated_into,
                0,0,0,0,
                reincarnations,projects_count,completed_tickets,0,
                recency_heat,skip_streak,last_selected_seq,created_ms,updated_ms,
                0,NULL,NULL
         FROM personas"
    };
    let extra = super::honor_schema::HONOR_COLUMNS
        .iter()
        .map(|(name, def)| {
            if has_honor_cols {
                (*name).to_owned()
            } else if *name == "role_tier" {
                "'worker'".into()
            } else if def.contains("DEFAULT 0") {
                "0".into()
            } else {
                "NULL".into()
            }
        })
        .collect::<Vec<_>>()
        .join(",");
    let legacy=if has_honor_cols {legacy.to_owned()} else {
        legacy.replace("reincarnations,projects_count,completed_tickets", "0,0,0")
    };
    legacy.replace(
        "\n         FROM personas",
        &format!(",{extra} FROM personas"),
    )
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

fn validate_personas_dir(dir: &Path) -> Result<PathBuf, String> {
    let dir_meta = dir
        .symlink_metadata()
        .map_err(|e| format!("personas store unavailable: {e}"))?;
    if !dir_meta.is_dir()
        || dir_meta.uid() != unsafe { libc::geteuid() }
        || (dir_meta.mode() & 0o077) != 0
    {
        return Err("personas store directory has unsafe ownership or permissions".into());
    }
    dir.canonicalize().map_err(|e| e.to_string())
}

impl PersonaStore {
    /// Open or create `<store_dir>/personas/ledger.sqlite` for writing with
    /// WAL mode, 5s `busy_timeout`, `BEGIN IMMEDIATE`, and an XNU-safe exclusive `.sqlite.lock`.
    pub fn open(store_dir: &Path, create: bool) -> Result<Self, String> {
        let dir = store_dir.join("personas");
        if create {
            fs::DirBuilder::new()
                .recursive(true)
                .mode(0o700)
                .create(&dir)
                .map_err(|e| format!("cannot create personas dir: {e}"))?;
        }
        let real_dir = validate_personas_dir(&dir)?;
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
        db.busy_timeout(BUSY_TIMEOUT).map_err(|e| e.to_string())?;
        db.execute_batch(
            "PRAGMA journal_mode=WAL; PRAGMA synchronous=NORMAL; PRAGMA foreign_keys=ON; PRAGMA trusted_schema=OFF;",
        )
        .map_err(|e| e.to_string())?;
        if create || empty {
            db.execute_batch(SCHEMA).map_err(|e| e.to_string())?;
        }
        let mut store = Self {
            db,
            has_v2_cols: false,
            has_honor_cols: false,
            _lock: Some(lock),
        };
        store.ensure_lease_schema()?;
        store.ensure_v2_schema()?;
        store.ensure_sync_schema()?;
        store.ensure_honor_schema()?;
        Ok(store)
    }

    fn ensure_v2_schema(&mut self) -> Result<(), String> {
        let mut stmt = self
            .db
            .prepare("PRAGMA table_info(personas)")
            .map_err(|e| e.to_string())?;
        let cols: Vec<String> = stmt
            .query_map([], |r| r.get::<_, String>(1))
            .map_err(|e| e.to_string())?
            .filter_map(Result::ok)
            .collect();
        drop(stmt);
        if !cols.iter().any(|c| c == "has_personal_workspace") {
            self.db.execute("ALTER TABLE personas ADD COLUMN has_personal_workspace INTEGER NOT NULL DEFAULT 0", [])
                .map_err(|e| e.to_string())?;
        }
        self.has_v2_cols = true;
        Ok(())
    }

    /// Open `<store_dir>/personas/ledger.sqlite` strictly read-only.
    /// NEVER creates directories, `.sqlite.lock`, or database files when absent,
    /// and NEVER acquires an exclusive write lock.
    pub fn open_readonly(store_dir: &Path) -> Result<Option<Self>, String> {
        let dir = store_dir.join("personas");
        if dir.symlink_metadata().is_err() {
            return Ok(None);
        }
        let real_dir = validate_personas_dir(&dir)?;
        let db_path = real_dir.join("ledger.sqlite");
        let Ok(meta) = db_path.symlink_metadata() else {
            return Ok(None);
        };
        if !meta.is_file() || meta.len() == 0 {
            return Ok(None);
        }
        let db = Connection::open_with_flags(
            &db_path,
            OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NOFOLLOW,
        )
        .map_err(|e| format!("sqlite read-only open failed: {e}"))?;
        db.busy_timeout(BUSY_TIMEOUT).map_err(|e| e.to_string())?;
        let _ = db.execute_batch("PRAGMA query_only=ON; PRAGMA trusted_schema=OFF;");
        let has_v2_cols = detect_v2_cols(&db);
        let has_honor_cols = super::honor_schema::detect_honor_cols(&db);
        Ok(Some(Self {
            db,
            has_v2_cols,
            has_honor_cols,
            _lock: None,
        }))
    }

    /// Run an atomic `BEGIN IMMEDIATE` write transaction so readers never provoke `SQLITE_BUSY` upgrades.
    pub fn transaction<T>(&self, f: impl FnOnce() -> Result<T, String>) -> Result<T, String> {
        let tx = Transaction::new_unchecked(&self.db, TransactionBehavior::Immediate)
            .map_err(|e| e.to_string())?;
        let out = f()?;
        tx.commit().map_err(|e| e.to_string())?;
        Ok(out)
    }

    pub(crate) fn row_to_account(r: &rusqlite::Row<'_>) -> rusqlite::Result<PersonaAccount> {
        let status_s: String = r.get(4)?;
        let cons: Option<String> = r.get(5)?;
        Ok(PersonaAccount {
            persona_id: r.get(0)?,
            display_name: r.get(1)?,
            is_custom_name: r.get::<_, i64>(2)? != 0,
            status: PersonaStatus::from_db(&status_s, cons.clone()),
            consolidated_into: cons,
            reincarnations: r.get::<_, i64>(10)?.max(0) as u64,
            projects_count: r.get::<_, i64>(11)?.max(0) as u64,
            completed_tickets: r.get::<_, i64>(12)?.max(0) as u64,
            recency_heat: r.get::<_, i64>(14)?.max(0) as u32,
            skip_streak: r.get::<_, i64>(15)?.max(0) as u32,
            last_selected_seq: r.get::<_, i64>(16)?.max(0) as u64,
            created_ms: r.get(17)?,
            updated_ms: r.get(18)?,
            has_personal_workspace: r.get::<_, i64>(19).unwrap_or(0) != 0,
            total_coins: r.get(22)?,
            evaluated_tickets: r.get::<_, i64>(23)?.max(0) as u64,
            last_review_score: r.get(24)?,
            role_tier: super::PersonaRoleTier::parse(&r.get::<_, String>(25)?).unwrap_or_default(),
            retired_by_operator: r.get::<_, i64>(26)? != 0,
            mark_counts: [
                r.get(27)?,
                r.get(28)?,
                r.get(29)?,
                r.get(30)?,
                r.get(31)?,
                r.get(32)?,
            ],
            first_pass_tickets: r.get(33)?,
            verified_projects_count: r.get(34)?,
            whammy_count: r.get(35)?,
            reviews_completed: r.get(36)?,
            defects_caught: r.get(37)?,
            escaped_defects: r.get(38)?,
            prev_session_end_ms: r.get(39)?,
            current_session_start_ms: r.get(40)?,
            is_returned_session: r.get::<_, i64>(41)? != 0,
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
        let sql = format!(
            "{} WHERE persona_id=?1{}",
            personas_select_sql(self.has_v2_cols, self.has_honor_cols),
            if self.has_honor_cols {" COLLATE NOCASE"} else {""}
        );
        self.db
            .query_row(&sql, [persona_id], Self::row_to_account)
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
        if let Some(p) = self.resolve_active_run(sel)? {
            return Ok(Some(p));
        }
        let sql = format!(
            "{} WHERE display_name=?1 COLLATE NOCASE
             ORDER BY CASE WHEN status='consolidated' THEN 1 ELSE 0 END, updated_ms DESC LIMIT 1",
            personas_select_sql(self.has_v2_cols, self.has_honor_cols)
        );
        let current = self
            .db
            .query_row(&sql, [sel], Self::row_to_account)
            .optional()
            .map_err(|e| e.to_string())?;
        if current.is_some() {
            return Ok(current);
        }
        match self.historical_persona_id(sel)? {
            Some(id) => self.get_by_id(&id),
            None => Ok(None),
        }
    }

    pub fn list_all(&self) -> Result<Vec<PersonaAccount>, String> {
        let sql = format!(
            "{} ORDER BY {}",
            personas_select_sql(self.has_v2_cols, self.has_honor_cols),
            if self.has_honor_cols {"total_coins DESC, persona_id ASC"} else {"persona_id ASC"}
        );
        let mut q = self.db.prepare(&sql).map_err(|e| e.to_string())?;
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
        let order = if !self.has_honor_cols {
            "persona_id ASC"
        } else if sort_by_balance {
            "CASE WHEN evaluated_tickets=0 THEN NULL ELSE CAST(total_coins AS REAL)/evaluated_tickets END DESC, total_coins DESC, persona_id ASC"
        } else {
            "total_coins DESC, persona_id ASC"
        };
        let filter = if active_only {
            "WHERE status IN ('active','eligible')"
        } else if include_all {
            ""
        } else {
            "WHERE status != 'consolidated'"
        };
        let sql = format!(
            "{} {filter} ORDER BY {order} LIMIT ?1",
            personas_select_sql(self.has_v2_cols, self.has_honor_cols)
        );
        let mut q = self.db.prepare(&sql).map_err(|e| e.to_string())?;
        let rows = q
            .query_map([limit.clamp(1, 200) as i64], Self::row_to_account)
            .map_err(|e| e.to_string())?
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(|e| e.to_string())?;
        Ok(rows)
    }
}
