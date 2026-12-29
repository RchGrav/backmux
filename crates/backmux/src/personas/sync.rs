//! Cursor-bounded delta export and peer replication driver for `PersonaStore`
//! (`persona.sync`, #160 / #133). Idempotent replay lives in `sync_apply.rs`.
use super::store::PersonaStore;
use super::now_ms;
use rand::RngCore;
use rusqlite::{params, OptionalExtension};
use serde_json::{json, Value};
use std::path::Path;

const MAX_SYNC_PAGES: usize = 64;
pub const DEFAULT_SYNC_LIMIT: u16 = 200;
pub const MAX_SYNC_LIMIT: u16 = 500;

const SYNC_META_SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS persona_sync_meta(
  singleton INTEGER PRIMARY KEY CHECK(singleton=1),
  store_id TEXT NOT NULL,
  created_ms INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS persona_sync_cursors(
  peer TEXT PRIMARY KEY,
  peer_store_id TEXT,
  last_pulled_seq INTEGER NOT NULL DEFAULT 0,
  last_pushed_seq INTEGER NOT NULL DEFAULT 0,
  updated_ms INTEGER NOT NULL
);
";

fn new_store_id() -> String {
    let mut bytes = [0u8; 16];
    rand::rngs::OsRng.fill_bytes(&mut bytes);
    format!("{:032x}", u128::from_be_bytes(bytes))
}

impl PersonaStore {
    pub(crate) fn ensure_sync_schema(&self) -> Result<(), String> {
        self.db
            .execute_batch(SYNC_META_SCHEMA)
            .map_err(|e| e.to_string())?;
        let sid: Option<String> = self
            .db
            .query_row(
                "SELECT store_id FROM persona_sync_meta WHERE singleton=1",
                [],
                |r| r.get(0),
            )
            .optional()
            .map_err(|e| e.to_string())?;
        let store_id = match sid {
            Some(s) => s,
            None => {
                let s = new_store_id();
                self.db
                    .execute(
                        "INSERT OR IGNORE INTO persona_sync_meta(singleton,store_id,created_ms) VALUES(1,?1,?2)",
                        params![s, now_ms()],
                    )
                    .map_err(|e| e.to_string())?;
                self.db
                    .query_row(
                        "SELECT store_id FROM persona_sync_meta WHERE singleton=1",
                        [],
                        |r| r.get(0),
                    )
                    .map_err(|e| e.to_string())?
            }
        };

        let mut stmt = self
            .db
            .prepare("PRAGMA table_info(persona_events)")
            .map_err(|e| e.to_string())?;
        let cols: Vec<String> = stmt
            .query_map([], |r| r.get::<_, String>(1))
            .map_err(|e| e.to_string())?
            .filter_map(Result::ok)
            .collect();
        drop(stmt);
        if !cols.iter().any(|c| c == "origin_store_id") {
            self.db
                .execute("ALTER TABLE persona_events ADD COLUMN origin_store_id TEXT", [])
                .map_err(|e| e.to_string())?;
        }
        if !cols.iter().any(|c| c == "origin_seq") {
            self.db
                .execute("ALTER TABLE persona_events ADD COLUMN origin_seq INTEGER", [])
                .map_err(|e| e.to_string())?;
        }
        self.db
            .execute_batch(
                "CREATE UNIQUE INDEX IF NOT EXISTS persona_events_origin
                 ON persona_events(origin_store_id, origin_seq)
                 WHERE origin_store_id IS NOT NULL AND origin_seq IS NOT NULL;
                 CREATE TRIGGER IF NOT EXISTS trg_persona_events_origin
                 AFTER INSERT ON persona_events
                 WHEN NEW.origin_store_id IS NULL
                 BEGIN
                   UPDATE persona_events
                   SET origin_store_id = (SELECT store_id FROM persona_sync_meta WHERE singleton=1),
                       origin_seq = NEW.seq
                   WHERE seq = NEW.seq;
                 END;",
            )
            .map_err(|e| e.to_string())?;
        self.db
            .execute(
                "UPDATE persona_events SET origin_store_id=?1, origin_seq=seq WHERE origin_store_id IS NULL",
                [store_id],
            )
            .map_err(|e| e.to_string())?;
        Ok(())
    }

    pub fn local_store_id(&self) -> Result<String, String> {
        self.db
            .query_row(
                "SELECT store_id FROM persona_sync_meta WHERE singleton=1",
                [],
                |r| r.get(0),
            )
            .map_err(|e| e.to_string())
    }

    pub fn sync_status(&self) -> Result<Value, String> {
        let store_id = self.local_store_id()?;
        let latest_seq: i64 = self
            .db
            .query_row("SELECT COALESCE(MAX(seq),0) FROM persona_events", [], |r| {
                r.get(0)
            })
            .map_err(|e| e.to_string())?;
        let cursors = self
            .db
            .prepare(
                "SELECT peer,peer_store_id,last_pulled_seq,last_pushed_seq,updated_ms
                 FROM persona_sync_cursors ORDER BY peer",
            )
            .map_err(|e| e.to_string())?
            .query_map([], |r| {
                Ok(json!({
                    "peer": r.get::<_, String>(0)?,
                    "peer_store_id": r.get::<_, Option<String>>(1)?,
                    "last_pulled_seq": r.get::<_, i64>(2)?,
                    "last_pushed_seq": r.get::<_, i64>(3)?,
                    "updated_ms": r.get::<_, i64>(4)?,
                }))
            })
            .map_err(|e| e.to_string())?
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(|e| e.to_string())?;
        Ok(json!({
            "mode": "status",
            "store_id": store_id,
            "latest_seq": latest_seq,
            "cursors": cursors,
        }))
    }

    /// Export a cursor-bounded delta of `persona_events` since `since_seq`.
    pub fn pull_delta(
        &self,
        since_seq: i64,
        limit: u16,
        exclude_origin: Option<&str>,
    ) -> Result<Value, String> {
        let store_id = self.local_store_id()?;
        let lim = i64::from(limit.clamp(1, MAX_SYNC_LIMIT));
        let mut q = self
            .db
            .prepare(
                "SELECT seq,tx_id,ts_ms,kind,persona_id,counterparty_id,project_id,issue_id,
                        amount,delta_heat,actor_id,memo,payload_json,
                        COALESCE(origin_store_id, ?1), COALESCE(origin_seq, seq)
                 FROM persona_events
                 WHERE seq > ?2 AND (?3 IS NULL OR COALESCE(origin_store_id, ?1) != ?3)
                 ORDER BY seq ASC LIMIT ?4",
            )
            .map_err(|e| e.to_string())?;
        let mut raw_rows = q
            .query_map(params![store_id, since_seq, exclude_origin, lim + 1], |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, i64>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, String>(4)?,
                    r.get::<_, Option<String>>(5)?,
                    r.get::<_, Option<String>>(6)?,
                    r.get::<_, Option<i64>>(7)?,
                    r.get::<_, i64>(8)?,
                    r.get::<_, i64>(9)?,
                    r.get::<_, String>(10)?,
                    r.get::<_, Option<String>>(11)?,
                    r.get::<_, Option<String>>(12)?,
                    r.get::<_, String>(13)?,
                    r.get::<_, i64>(14)?,
                ))
            })
            .map_err(|e| e.to_string())?
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(|e| e.to_string())?;
        let has_more = raw_rows.len() as i64 > lim;
        if has_more {
            raw_rows.truncate(lim as usize);
        }
        let next_seq = raw_rows.last().map_or(since_seq, |r| r.0);
        let mut events = Vec::with_capacity(raw_rows.len());
        for (
            seq,
            tx_id,
            ts_ms,
            kind,
            persona_id,
            counterparty_id,
            project_id,
            issue_id,
            amount,
            delta_heat,
            actor_id,
            memo,
            payload_json,
            orig_sid,
            orig_seq,
        ) in raw_rows
        {
            let acct_snap = self.get_by_id(&persona_id)?;
            let cp_snap = match counterparty_id.as_deref() {
                Some(cp) => self.get_by_id(cp)?,
                None => None,
            };
            let acc_snap: Option<Value> = self
                .db
                .query_row(
                    "SELECT persona_id,earned_by_persona_id,project_id,project_label,issue_id,
                            award_kind,supervisor_id,summary,created_ms
                     FROM persona_accomplishments WHERE event_seq=?1 LIMIT 1",
                    [seq],
                    |r| {
                        Ok(json!({
                            "persona_id": r.get::<_, String>(0)?,
                            "earned_by_persona_id": r.get::<_, String>(1)?,
                            "project_id": r.get::<_, String>(2)?,
                            "project_label": r.get::<_, String>(3)?,
                            "issue_id": r.get::<_, Option<i64>>(4)?,
                            "award_kind": r.get::<_, String>(5)?,
                            "supervisor_id": r.get::<_, String>(6)?,
                            "summary": r.get::<_, String>(7)?,
                            "created_ms": r.get::<_, i64>(8)?,
                        }))
                    },
                )
                .optional()
                .map_err(|e| e.to_string())?;

            let mut ev = json!({
                "seq": seq,
                "tx_id": tx_id,
                "origin_store_id": orig_sid,
                "origin_seq": orig_seq,
                "ts_ms": ts_ms,
                "kind": kind,
                "persona_id": persona_id,
                "counterparty_id": counterparty_id,
                "project_id": project_id,
                "issue_id": issue_id,
                "amount": amount,
                "delta_heat": delta_heat,
                "actor_id": actor_id,
                "memo": memo,
                "payload_json": payload_json,
            });
            if let Some(a) = acct_snap {
                ev["account_snapshot"] = json!(a);
            }
            if let Some(cp) = cp_snap {
                ev["counterparty_snapshot"] = json!(cp);
            }
            if let Some(acc) = acc_snap {
                ev["accomplishment_snapshot"] = acc;
            }
            events.push(ev);
        }

        let teams = self
            .db
            .prepare(
                "SELECT team_name,emblem,founder_persona_id,created_ms,updated_ms
                 FROM persona_teams ORDER BY team_name",
            )
            .map_err(|e| e.to_string())?
            .query_map([], |r| {
                Ok(json!({
                    "team_name": r.get::<_, String>(0)?,
                    "emblem": r.get::<_, String>(1)?,
                    "founder_persona_id": r.get::<_, String>(2)?,
                    "created_ms": r.get::<_, i64>(3)?,
                    "updated_ms": r.get::<_, i64>(4)?,
                }))
            })
            .map_err(|e| e.to_string())?
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(|e| e.to_string())?;

        Ok(json!({
            "mode": "pull",
            "store_id": store_id,
            "since_seq": since_seq,
            "next_seq": next_seq,
            "has_more": has_more,
            "events": events,
            "teams": teams,
        }))
    }
}

/// Bidirectionally or directionally sync `PersonaStore` with a remote peer via `call_remote`.
pub fn sync_with_peer(
    store_dir: &Path,
    cursor_key: &str,
    direction: &str,
    mut call_remote: impl FnMut(Value) -> Result<Value, String>,
) -> Result<Value, String> {
    if store_dir.as_os_str().is_empty() {
        return Err("No local Backmux store for persona.sync.".into());
    }
    let local_node_key = crate::peer_mesh::identity::NodeIdentity::load_or_create(store_dir)
        .map(|id| id.node_id)
        .ok();
    let (local_sid, mut last_pulled, mut last_pushed, mut peer_sid) = {
        let store = PersonaStore::open(store_dir, true)?;
        let sid = store.local_store_id()?;
        let row: Option<(Option<String>, i64, i64)> = store
            .db
            .query_row(
                "SELECT peer_store_id,last_pulled_seq,last_pushed_seq FROM persona_sync_cursors WHERE peer=?1",
                [cursor_key],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()
            .map_err(|e| e.to_string())?;
        match row {
            Some((ps, pul, psh)) => (sid, pul, psh, ps),
            None => (sid, 0, 0, None),
        }
    };

    let mut pulled_applied = 0u64;
    let mut pulled_skipped = 0u64;
    let mut pushed_applied = 0u64;
    let mut pushed_skipped = 0u64;

    if direction != "push" {
        for _ in 0..MAX_SYNC_PAGES {
            let page = call_remote(json!({
                "mode": "pull",
                "since_seq": last_pulled,
                "limit": DEFAULT_SYNC_LIMIT,
                "exclude_origin": local_sid,
            }))?;
            if let Some(ps) = page["store_id"].as_str() {
                peer_sid = Some(ps.to_owned());
            }
            let next_seq = page["next_seq"].as_i64().unwrap_or(last_pulled);
            let res = {
                let store = PersonaStore::open(store_dir, true)?;
                store.apply_delta(&json!({
                    "peer": cursor_key,
                    "peer_store_id": peer_sid,
                    "events": page["events"],
                    "teams": page["teams"],
                    "cursor_seq": next_seq,
                }))?
            };
            pulled_applied += res["applied"].as_u64().unwrap_or(0);
            pulled_skipped += res["skipped"].as_u64().unwrap_or(0);
            last_pulled = last_pulled.max(next_seq);
            if page["has_more"] != true {
                break;
            }
        }
    }

    if direction != "pull" {
        for _ in 0..MAX_SYNC_PAGES {
            let page = {
                let store = PersonaStore::open(store_dir, true)?;
                store.pull_delta(last_pushed, DEFAULT_SYNC_LIMIT, peer_sid.as_deref())?
            };
            let next_seq = page["next_seq"].as_i64().unwrap_or(last_pushed);
            let has_events = page["events"].as_array().is_some_and(|a| !a.is_empty());
            if has_events {
                let remote_peer_key = local_node_key.as_deref().unwrap_or(&local_sid);
                let res = call_remote(json!({
                    "mode": "apply",
                    "peer": remote_peer_key,
                    "peer_store_id": local_sid,
                    "events": page["events"],
                    "teams": page["teams"],
                    "cursor_seq": next_seq,
                }))?;
                if let Some(ps) = res["store_id"].as_str() {
                    peer_sid = Some(ps.to_owned());
                }
                pushed_applied += res["applied"].as_u64().unwrap_or(0);
                pushed_skipped += res["skipped"].as_u64().unwrap_or(0);
            }
            last_pushed = last_pushed.max(next_seq);
            {
                let store = PersonaStore::open(store_dir, true)?;
                store
                    .db
                    .execute(
                        "INSERT INTO persona_sync_cursors(peer,peer_store_id,last_pulled_seq,last_pushed_seq,updated_ms)
                         VALUES(?1,?2,?3,?4,?5)
                         ON CONFLICT(peer) DO UPDATE SET
                           peer_store_id=COALESCE(excluded.peer_store_id,persona_sync_cursors.peer_store_id),
                           last_pushed_seq=MAX(persona_sync_cursors.last_pushed_seq,excluded.last_pushed_seq),
                           updated_ms=excluded.updated_ms",
                        params![cursor_key, peer_sid, last_pulled, last_pushed, now_ms()],
                    )
                    .map_err(|e| e.to_string())?;
            }
            if page["has_more"] != true {
                break;
            }
        }
    }

    Ok(json!({
        "peer": cursor_key,
        "peer_store_id": peer_sid,
        "last_pulled_seq": last_pulled,
        "last_pushed_seq": last_pushed,
        "pulled_applied": pulled_applied,
        "pulled_skipped": pulled_skipped,
        "pushed_applied": pushed_applied,
        "pushed_skipped": pushed_skipped,
    }))
}
