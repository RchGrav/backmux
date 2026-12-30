//! Durable session boundaries separate process leases from verified return experience.
use super::super::{now_ms, store::PersonaStore};
use rusqlite::{params, OptionalExtension};

impl PersonaStore {
    pub(crate) fn ensure_session_schema(&self) -> Result<(), String> {
        let mut stmt = self
            .db
            .prepare("PRAGMA table_info(persona_active_leases)")
            .map_err(|e| e.to_string())?;
        let cols = stmt
            .query_map([], |r| r.get::<_, String>(1))
            .map_err(|e| e.to_string())?
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(|e| e.to_string())?;
        drop(stmt);
        for (name, decl) in [
            ("session_uid", "TEXT NOT NULL DEFAULT ''"),
            ("is_returned_session", "INTEGER NOT NULL DEFAULT 0"),
        ] {
            if !cols.iter().any(|c| c == name) {
                self.db
                    .execute(
                        &format!("ALTER TABLE persona_active_leases ADD COLUMN {name} {decl}"),
                        [],
                    )
                    .map_err(|e| e.to_string())?;
            }
        }
        self.db.execute_batch("CREATE TABLE IF NOT EXISTS persona_sessions(
            session_uid TEXT PRIMARY KEY,persona_root_id TEXT NOT NULL,
            started_ms INTEGER NOT NULL,ended_ms INTEGER,is_returned_session INTEGER NOT NULL DEFAULT 0);
            CREATE INDEX IF NOT EXISTS idx_session_persona ON persona_sessions(persona_root_id,started_ms);
            CREATE INDEX IF NOT EXISTS idx_lease_persona ON persona_active_leases(persona_id);
            CREATE INDEX IF NOT EXISTS idx_lease_session ON persona_active_leases(session_uid);
            CREATE TABLE IF NOT EXISTS persona_session_sequence(singleton INTEGER PRIMARY KEY CHECK(singleton=1),next_seq INTEGER NOT NULL);
            INSERT OR IGNORE INTO persona_session_sequence VALUES(1,0);")
            .map_err(|e|e.to_string())
    }

    pub(crate) fn session_for_bind(
        &self,
        run: &str,
        persona: &str,
        node: &str,
        thread: Option<&str>,
    ) -> Result<(String, bool, i64), String> {
        let existing = self
            .db
            .query_row(
                "SELECT session_uid,is_returned_session,started_ms FROM persona_active_leases
             WHERE run_id=?1 COLLATE NOCASE",
                [run],
                |r| Ok((r.get::<_, String>(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()
            .map_err(|e| e.to_string())?;
        if let Some(s) = existing.filter(|s| !s.0.is_empty()) {
            return Ok(s);
        }
        if let Some(tid) = thread {
            let sibling = self
                .db
                .query_row(
                    "SELECT session_uid,is_returned_session,started_ms FROM persona_active_leases
                 WHERE harness_thread_id=?1 AND persona_id=?2 AND session_uid!='' LIMIT 1",
                    params![tid, persona],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                )
                .optional()
                .map_err(|e| e.to_string())?;
            if let Some(s) = sibling {
                return Ok(s);
            }
        }
        let seq: i64 = self
            .db
            .query_row(
                "UPDATE persona_session_sequence SET next_seq=next_seq+1
            WHERE singleton=1 RETURNING next_seq",
                [],
                |r| r.get(0),
            )
            .map_err(|e| e.to_string())?;
        let uid = format!("{node}:{run}:{seq}");
        let ts = now_ms();
        self.db
            .execute(
                "INSERT INTO persona_sessions(session_uid,persona_root_id,started_ms)
            VALUES(?1,?2,?3)",
                params![uid, persona, ts],
            )
            .map_err(|e| e.to_string())?;
        self.db.execute("UPDATE personas SET current_session_start_ms=?1,is_returned_session=0 WHERE persona_id=?2",
            params![ts,persona]).map_err(|e|e.to_string())?;
        Ok((uid, false, ts))
    }

    pub(crate) fn mark_returned_session(&self, run: &str) -> Result<(), String> {
        let (uid,pid):(String,String)=self.db.query_row(
            "SELECT session_uid,persona_id FROM persona_active_leases WHERE run_id=?1 COLLATE NOCASE",
            [run],|r|Ok((r.get(0)?,r.get(1)?))).map_err(|e|e.to_string())?;
        self.db
            .execute(
                "UPDATE persona_active_leases SET is_returned_session=1 WHERE session_uid=?1",
                [&uid],
            )
            .map_err(|e| e.to_string())?;
        self.db
            .execute(
                "UPDATE persona_sessions SET is_returned_session=1 WHERE session_uid=?1",
                [&uid],
            )
            .map_err(|e| e.to_string())?;
        self.db
            .execute(
                "UPDATE personas SET is_returned_session=1 WHERE persona_id=?1",
                [pid],
            )
            .map_err(|e| e.to_string())?;
        Ok(())
    }

    pub(crate) fn finalize_session_lease(
        &self,
        provisional: &str,
        run: &str,
        pid: Option<i32>,
    ) -> Result<(), String> {
        if self.resolve_active_run(run)?.is_some() {
            return Err("persona_lease_conflict: process already has a persona".into());
        }
        let (old, node): (String, String) = self
            .db
            .query_row(
                "SELECT session_uid,node_id FROM persona_active_leases WHERE run_id=?1",
                [provisional],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .map_err(|e| e.to_string())?;
        let marker = format!(":{provisional}:");
        let uid = if old.contains(&marker) {
            let seq = old.rsplit(':').next().ok_or("invalid session UID")?;
            let uid = format!("{node}:{run}:{seq}");
            self.db
                .execute(
                    "UPDATE persona_sessions SET session_uid=?1 WHERE session_uid=?2",
                    params![uid, old],
                )
                .map_err(|e| e.to_string())?;
            self.db
                .execute(
                    "UPDATE persona_active_leases SET session_uid=?1 WHERE session_uid=?2",
                    params![uid, old],
                )
                .map_err(|e| e.to_string())?;
            uid
        } else {
            old
        };
        self.db
            .execute(
                "UPDATE persona_active_leases SET run_id=?1,pid=?2 WHERE run_id=?3",
                params![run, pid, provisional],
            )
            .map_err(|e| e.to_string())?;
        self.append_session_event("HonorSessionStarted", &uid)
    }

    pub(crate) fn append_session_event(&self, kind: &str, uid: &str) -> Result<(), String> {
        let (persona,start,end,returned):(String,i64,Option<i64>,bool)=self.db.query_row(
            "SELECT persona_root_id,started_ms,ended_ms,is_returned_session FROM persona_sessions WHERE session_uid=?1",
            [uid],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?))).map_err(|e|e.to_string())?;
        let payload =
            serde_json::json!({"session_uid":uid,"persona_root_id":persona,"started_ms":start,
            "ended_ms":end,"is_returned_session":returned})
            .to_string();
        let seq = self.append_event(
            kind,
            &persona,
            None,
            None,
            None,
            0,
            0,
            "session",
            None,
            Some(&payload),
        )?;
        self.seal_honor_event(seq)
    }
}

impl PersonaStore {
    pub(crate) fn apply_honor_session(&self, payload: &serde_json::Value) -> Result<(), String> {
        let uid = payload["session_uid"]
            .as_str()
            .filter(|s| !s.is_empty())
            .ok_or("Missing session UID")?;
        let root = self.review_root(
            payload["persona_root_id"]
                .as_str()
                .ok_or("Missing session persona")?,
        )?;
        let started = payload["started_ms"]
            .as_i64()
            .ok_or("Missing session start")?;
        let ended = payload["ended_ms"].as_i64();
        let returned = payload["is_returned_session"]
            .as_bool()
            .ok_or("Missing returned session flag")?;
        if ended.is_some_and(|end| end < started) {
            return Err("Session end predates its start".into());
        }
        let old:Option<(String,i64,bool)>=self.db.query_row("SELECT persona_root_id,started_ms,is_returned_session FROM persona_sessions WHERE session_uid=?1",[uid],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?))).optional().map_err(|e|e.to_string())?;
        if let Some((old_root, old_start, old_returned)) = old {
            if self.review_root(&old_root)? != root
                || old_start != started
                || old_returned != returned
            {
                return Err("Session UID conflicts with immutable session evidence".into());
            }
        }
        self.db.execute("INSERT INTO persona_sessions VALUES(?1,?2,?3,?4,?5) ON CONFLICT(session_uid) DO UPDATE SET ended_ms=CASE WHEN excluded.ended_ms IS NULL THEN persona_sessions.ended_ms WHEN persona_sessions.ended_ms IS NULL THEN excluded.ended_ms ELSE MAX(excluded.ended_ms,persona_sessions.ended_ms) END",params![uid,root,started,ended,returned]).map_err(|e|e.to_string())?;
        self.reconcile_honor_session(uid)
    }
}
