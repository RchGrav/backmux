//! SQLite schema and SHA-256 hash-chain helpers for `backmux todo` clustering.
//!
//! Preserves `PRAGMA user_version = 1` on existing persistent databases while
//! adding cluster metadata, certificates, votes, checkout leases, outbox, and
//! fenced-run tables idempotently.
use super::super::{failure, invalid, now, Journal, Result};
use super::certs::VoterEntry;
use crate::peer_mesh::identity::NodeIdentity;
use crate::project::Project;
use rusqlite::{params, OptionalExtension};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::path::Path;

pub(super) const GENESIS_HASH: &str =
    "0000000000000000000000000000000000000000000000000000000000000000";

pub(super) const CLUSTER_SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS todo_cluster_meta(
  singleton INTEGER PRIMARY KEY CHECK(singleton=1),
  cluster_scope TEXT NOT NULL,
  local_node_id TEXT NOT NULL,
  local_alias TEXT NOT NULL,
  master_node_id TEXT NOT NULL,
  master_alias TEXT NOT NULL,
  epoch INTEGER NOT NULL DEFAULT 1,
  demoted_at_epoch INTEGER NOT NULL DEFAULT 0,
  witness_lease_until_ms INTEGER NOT NULL DEFAULT 0,
  voters_json TEXT NOT NULL DEFAULT '[]',
  head_seq INTEGER NOT NULL DEFAULT 0,
  head_hash TEXT NOT NULL,
  updated_ms INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS todo_epoch_certs(
  epoch INTEGER PRIMARY KEY,
  kind TEXT NOT NULL,
  master_node_id TEXT NOT NULL,
  prev_master_node_id TEXT,
  final_seq INTEGER NOT NULL,
  head_hash TEXT NOT NULL,
  cert_json TEXT NOT NULL,
  created_ms INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS todo_votes(
  cluster_scope TEXT NOT NULL,
  epoch INTEGER NOT NULL,
  candidate_node_id TEXT NOT NULL,
  voted_ms INTEGER NOT NULL,
  sig_b64 TEXT NOT NULL,
  PRIMARY KEY(cluster_scope, epoch)
);
CREATE TABLE IF NOT EXISTS todo_checkout_leases(
  issue INTEGER PRIMARY KEY,
  holder_node_id TEXT NOT NULL,
  holder_alias TEXT NOT NULL,
  epoch INTEGER NOT NULL,
  lease_gen INTEGER NOT NULL DEFAULT 1,
  checked_out_ms INTEGER NOT NULL,
  updated_ms INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS todo_outbox(
  seq INTEGER PRIMARY KEY,
  event_id TEXT UNIQUE NOT NULL,
  kind TEXT NOT NULL,
  draft_key TEXT,
  issue INTEGER,
  lease_gen INTEGER,
  payload_json TEXT NOT NULL,
  created_ms INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS todo_fenced_runs(
  seq INTEGER PRIMARY KEY,
  event_id TEXT UNIQUE NOT NULL,
  issue INTEGER NOT NULL,
  holder_node_id TEXT NOT NULL,
  stale_lease_gen INTEGER NOT NULL,
  current_lease_gen INTEGER NOT NULL,
  payload_json TEXT NOT NULL,
  reason TEXT NOT NULL,
  fenced_ms INTEGER NOT NULL
);";

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(super) struct ClusterMeta {
    pub cluster_scope: String,
    pub local_node_id: String,
    pub local_alias: String,
    pub master_node_id: String,
    pub master_alias: String,
    pub epoch: i64,
    pub demoted_at_epoch: i64,
    pub witness_lease_until_ms: i64,
    pub voters: Vec<VoterEntry>,
    pub head_seq: i64,
    pub head_hash: String,
    pub updated_ms: i64,
}

impl ClusterMeta {
    pub(super) fn is_master(&self) -> bool {
        self.local_node_id == self.master_node_id && self.demoted_at_epoch < self.epoch
    }

    pub(super) fn quorum_size(&self) -> usize {
        (self.voters.len() / 2) + 1
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(super) struct ChainEvent {
    pub seq: i64,
    pub origin_store_id: String,
    pub origin_seq: i64,
    pub issue: i64,
    pub action: String,
    pub state: String,
    pub time_ms: i64,
    pub note: String,
    pub event_hash: String,
}

fn has_column(j: &Journal, table: &str, col: &str) -> Result<bool> {
    let sql = format!("PRAGMA table_info({table})");
    let mut q = j.db.prepare(&sql).map_err(failure)?;
    let found = q
        .query_map([], |r| r.get::<_, String>(1))
        .map_err(failure)?
        .filter_map(|r| r.ok())
        .any(|name| name == col);
    Ok(found)
}

fn hex_encode(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        out.push(HEX[(b >> 4) as usize] as char);
        out.push(HEX[(b & 0x0f) as usize] as char);
    }
    out
}

/// Deterministic SHA-256 chain link for a single `issue_events` row.
#[allow(clippy::too_many_arguments)]
pub(super) fn compute_event_hash(
    prev_hash: &str,
    seq: i64,
    origin_store_id: &str,
    origin_seq: i64,
    issue: i64,
    action: &str,
    state: &str,
    time_ms: i64,
    note: &str,
) -> String {
    let mut h = Sha256::new();
    h.update(b"BMTODO-CHAIN-V1\0");
    h.update(prev_hash.as_bytes());
    h.update(b"\0");
    h.update(seq.to_be_bytes());
    h.update(origin_store_id.as_bytes());
    h.update(b"\0");
    h.update(origin_seq.to_be_bytes());
    h.update(issue.to_be_bytes());
    h.update(action.as_bytes());
    h.update(b"\0");
    h.update(state.as_bytes());
    h.update(b"\0");
    h.update(time_ms.to_be_bytes());
    h.update(note.as_bytes());
    hex_encode(&h.finalize())
}

/// Ensure all Phase 3 cluster tables and `issue_events` columns exist.
pub(in crate::api::tasks::issues::todo) fn ensure_schema(j: &Journal) -> Result<()> {
    j.db.execute_batch(CLUSTER_SCHEMA).map_err(failure)?;
    if !has_column(j, "issue_events", "event_id")? {
        j.db.execute("ALTER TABLE issue_events ADD COLUMN event_id TEXT", [])
            .map_err(failure)?;
    }
    if !has_column(j, "issue_events", "event_hash")? {
        j.db.execute("ALTER TABLE issue_events ADD COLUMN event_hash TEXT", [])
            .map_err(failure)?;
    }
    j.db.execute(
        "CREATE UNIQUE INDEX IF NOT EXISTS issue_events_uid
         ON issue_events(event_id) WHERE event_id IS NOT NULL",
        [],
    )
    .map_err(failure)?;
    Ok(())
}

/// Load or initialize `todo_cluster_meta` for this `(store_dir, project)`.
pub(super) fn load_or_init_meta(
    j: &Journal,
    store_dir: &Path,
    project: Option<&Project>,
) -> Result<ClusterMeta> {
    if let Some(meta) = read_meta_opt(j)? {
        return Ok(meta);
    }
    let scope = project
        .map(Project::portable_id)
        .unwrap_or_else(|| "local".to_string());
    let (local_id, local_alias, voters) = if !store_dir.as_os_str().is_empty() && store_dir.is_absolute() {
        if let Ok(id) = NodeIdentity::load_or_create(store_dir) {
            let v = vec![VoterEntry {
                node_id: id.node_id.clone(),
                alias: id.alias.clone(),
                public_key_b64: id.public_key_b64.clone(),
            }];
            (id.node_id, id.alias, v)
        } else {
            let sid = fallback_node_id(j)?;
            (sid, "local".to_string(), Vec::new())
        }
    } else {
        let sid = fallback_node_id(j)?;
        (sid, "local".to_string(), Vec::new())
    };
    let voters_json = serde_json::to_string(&voters).unwrap_or_else(|_| "[]".into());
    let ts = now();
    j.db.execute(
        "INSERT OR IGNORE INTO todo_cluster_meta(
           singleton,cluster_scope,local_node_id,local_alias,master_node_id,master_alias,
           epoch,demoted_at_epoch,witness_lease_until_ms,voters_json,head_seq,head_hash,updated_ms
         ) VALUES(1,?1,?2,?3,?2,?3,1,0,0,?4,0,?5,?6)",
        params![scope, local_id, local_alias, voters_json, GENESIS_HASH, ts],
    )
    .map_err(failure)?;
    let _ = refresh_hash_chain(j)?;
    read_meta_opt(j)?.ok_or_else(|| invalid("cluster meta missing after init"))
}

fn fallback_node_id(j: &Journal) -> Result<String> {
    let sid: Option<String> = j
        .db
        .query_row("SELECT store_id FROM todo_sync_meta WHERE singleton=1", [], |r| r.get(0))
        .optional()
        .map_err(failure)?;
    Ok(sid.unwrap_or_else(|| "local-node".to_string()))
}

pub(super) fn read_meta_opt(j: &Journal) -> Result<Option<ClusterMeta>> {
    let row = j
        .db
        .query_row(
            "SELECT cluster_scope,local_node_id,local_alias,master_node_id,master_alias,
                    epoch,demoted_at_epoch,witness_lease_until_ms,voters_json,
                    head_seq,head_hash,updated_ms
             FROM todo_cluster_meta WHERE singleton=1",
            [],
            |r| {
                let voters_raw: String = r.get(8)?;
                let voters: Vec<VoterEntry> =
                    serde_json::from_str(&voters_raw).unwrap_or_default();
                Ok(ClusterMeta {
                    cluster_scope: r.get(0)?,
                    local_node_id: r.get(1)?,
                    local_alias: r.get(2)?,
                    master_node_id: r.get(3)?,
                    master_alias: r.get(4)?,
                    epoch: r.get(5)?,
                    demoted_at_epoch: r.get(6)?,
                    witness_lease_until_ms: r.get(7)?,
                    voters,
                    head_seq: r.get(9)?,
                    head_hash: r.get(10)?,
                    updated_ms: r.get(11)?,
                })
            },
        )
        .optional()
        .map_err(failure)?;
    Ok(row)
}

pub(super) fn save_meta(j: &Journal, meta: &ClusterMeta) -> Result<()> {
    let voters_json = serde_json::to_string(&meta.voters).map_err(|e| invalid(&e.to_string()))?;
    j.db.execute(
        "UPDATE todo_cluster_meta
         SET cluster_scope=?1,local_node_id=?2,local_alias=?3,
             master_node_id=?4,master_alias=?5,epoch=?6,
             demoted_at_epoch=?7,witness_lease_until_ms=?8,
             voters_json=?9,head_seq=?10,head_hash=?11,updated_ms=?12
         WHERE singleton=1",
        params![
            meta.cluster_scope,
            meta.local_node_id,
            meta.local_alias,
            meta.master_node_id,
            meta.master_alias,
            meta.epoch,
            meta.demoted_at_epoch,
            meta.witness_lease_until_ms,
            voters_json,
            meta.head_seq,
            meta.head_hash,
            now(),
        ],
    )
    .map_err(failure)?;
    Ok(())
}

/// Fill in any NULL `event_hash` rows incrementally and update `head_seq`/`head_hash`.
pub(in crate::api::tasks::issues::todo) fn refresh_hash_chain(j: &Journal) -> Result<(i64, String)> {
    let last_hashed: Option<(i64, String)> = j
        .db
        .query_row(
            "SELECT seq,event_hash FROM issue_events WHERE event_hash IS NOT NULL ORDER BY seq DESC LIMIT 1",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()
        .map_err(failure)?;
    let (mut cur_seq, mut prev_hash) =
        last_hashed.unwrap_or_else(|| (0, GENESIS_HASH.to_string()));
    let mut q = j
        .db
        .prepare(
            "SELECT seq,COALESCE(origin_store_id,''),COALESCE(origin_seq,seq),
                    issue,action,state,time_ms,COALESCE(note,'')
             FROM issue_events
             WHERE seq > ?1 OR event_hash IS NULL
             ORDER BY seq ASC",
        )
        .map_err(failure)?;
    let rows = q
        .query_map([cur_seq], |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, i64>(2)?,
                r.get::<_, i64>(3)?,
                r.get::<_, String>(4)?,
                r.get::<_, String>(5)?,
                r.get::<_, i64>(6)?,
                r.get::<_, String>(7)?,
            ))
        })
        .map_err(failure)?
        .collect::<rusqlite::Result<Vec<_>>>()
        .map_err(failure)?;
    for (seq, orig_sid, orig_seq, issue, action, state, time_ms, note) in rows {
        let hash = compute_event_hash(
            &prev_hash,
            seq,
            &orig_sid,
            orig_seq,
            issue,
            &action,
            &state,
            time_ms,
            &note,
        );
        j.db.execute(
            "UPDATE issue_events SET event_hash=?1 WHERE seq=?2",
            params![hash, seq],
        )
        .map_err(failure)?;
        cur_seq = seq;
        prev_hash = hash;
    }
    let _ = j.db.execute(
        "UPDATE todo_cluster_meta SET head_seq=?1,head_hash=?2,updated_ms=?3 WHERE singleton=1",
        params![cur_seq, prev_hash, now()],
    );
    Ok((cur_seq, prev_hash))
}

/// Export the full ordered event hash chain for `todo master recover --from`.
pub(super) fn export_chain(j: &Journal) -> Result<Vec<ChainEvent>> {
    let _ = refresh_hash_chain(j)?;
    let mut q = j
        .db
        .prepare(
            "SELECT seq,COALESCE(origin_store_id,''),COALESCE(origin_seq,seq),
                    issue,action,state,time_ms,COALESCE(note,''),COALESCE(event_hash,'')
             FROM issue_events ORDER BY seq ASC",
        )
        .map_err(failure)?;
    let rows = q
        .query_map([], |r| {
            Ok(ChainEvent {
                seq: r.get(0)?,
                origin_store_id: r.get(1)?,
                origin_seq: r.get(2)?,
                issue: r.get(3)?,
                action: r.get(4)?,
                state: r.get(5)?,
                time_ms: r.get(6)?,
                note: r.get(7)?,
                event_hash: r.get(8)?,
            })
        })
        .map_err(failure)?
        .collect::<rusqlite::Result<Vec<_>>>()
        .map_err(failure)?;
    Ok(rows)
}

/// Verify an exported `ChainEvent` slice from genesis through head.
pub(super) fn verify_hash_chain(events: &[ChainEvent]) -> std::result::Result<(i64, String), String> {
    let mut prev = GENESIS_HASH.to_string();
    let mut last_seq = 0i64;
    for ev in events {
        if ev.seq <= last_seq {
            return Err(format!("non-monotonic chain seq {} after {last_seq}", ev.seq));
        }
        let expected = compute_event_hash(
            &prev,
            ev.seq,
            &ev.origin_store_id,
            ev.origin_seq,
            ev.issue,
            &ev.action,
            &ev.state,
            ev.time_ms,
            &ev.note,
        );
        if expected != ev.event_hash {
            return Err(format!(
                "hash chain mismatch at seq {}: expected {expected}, got {}",
                ev.seq, ev.event_hash
            ));
        }
        prev = expected;
        last_seq = ev.seq;
    }
    Ok((last_seq, prev))
}
