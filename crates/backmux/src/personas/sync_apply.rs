//! Idempotent delta replay (`apply_delta`) for cross-machine `PersonaStore`
//! replication (`persona.sync` v2). Legacy currency records are audit-only.
use super::store::PersonaStore;
use super::sync::provenance::{self, Verifier};
use super::{now_ms, PersonaAccount, MAX_PROJECT_NOTES_RING};
use rusqlite::params;
use serde_json::{json, Value};

fn new_sync_tx_id(origin_store_id: &str, origin_seq: i64) -> String {
    format!("sync:{origin_store_id}:{origin_seq}")
}

impl PersonaStore {
    fn ensure_base_persona(
        &self,
        persona_id: &str,
        fallback_name: Option<&str>,
        snap: Option<&Value>,
        ts_ms: i64,
    ) -> Result<PersonaAccount, String> {
        if let Some(existing) = self.get_by_id(persona_id)? {
            return Ok(existing);
        }
        let dname = fallback_name
            .filter(|s| !s.trim().is_empty())
            .or_else(|| {
                snap.and_then(|s| s["display_name"].as_str())
                    .filter(|s| !s.is_empty())
            })
            .map(str::to_string)
            .unwrap_or_else(|| {
                let tail = persona_id.strip_prefix("ag_").unwrap_or(persona_id);
                format!("agent_{}", tail.chars().take(6).collect::<String>())
            });
        let created_ms = snap.and_then(|s| s["created_ms"].as_i64()).unwrap_or(ts_ms);
        self.db
            .execute(
                "INSERT INTO personas(persona_id,display_name,status,created_ms,updated_ms)
                 VALUES(?1,?2,'retired',?3,?4)",
                params![persona_id, dname, created_ms, ts_ms],
            )
            .map_err(|e| e.to_string())?;
        Ok(self.get_by_id(persona_id)?.unwrap())
    }

    /// Idempotently apply a replicated `persona_events` batch and advance `persona_sync_cursors`.
    pub fn apply_delta(&self, x: &Value) -> Result<Value, String> {
        let store_id = self.local_store_id()?;
        let peer = x["peer"]
            .as_str()
            .filter(|s| !s.is_empty())
            .unwrap_or("peer");
        let peer_store_id = x["peer_store_id"].as_str();
        let events = x["events"]
            .as_array()
            .ok_or_else(|| "Provide an events array for persona.sync apply.".to_string())?;
        if events.len() > usize::from(super::sync::MAX_SYNC_LIMIT) {
            return Err("persona.sync apply batch exceeds maximum page size".into());
        }
        // Load the enrolled-key snapshot once per affected batch, never per event.
        let verifier = if events.iter().any(requires_proof) {
            Some(Verifier::load(self)?)
        } else {
            None
        };
        let cursor_seq = x["cursor_seq"].as_i64().unwrap_or(0);
        if cursor_seq < 0 {
            return Err("Invalid negative sync cursor".into());
        }
        let mut applied = 0u64;
        let mut skipped = 0u64;

        self.transaction(|| {
            for ev in events {
                let orig_sid = ev["origin_store_id"]
                    .as_str()
                    .filter(|s| !s.is_empty())
                    .ok_or_else(|| "Event missing origin_store_id.".to_string())?;
                let orig_seq = ev["origin_seq"]
                    .as_i64()
                    .filter(|&n| n >= 1)
                    .ok_or_else(|| "Event missing valid origin_seq.".to_string())?;
                let dup: bool = self
                    .db
                    .query_row(
                        "SELECT EXISTS(SELECT 1 FROM persona_events WHERE origin_store_id=?1 AND origin_seq=?2)",
                        params![orig_sid, orig_seq],
                        |r| r.get(0),
                    )
                    .map_err(|e| e.to_string())?;
                if dup {
                    skipped += 1;
                    continue;
                }

                let pid = ev["persona_id"]
                    .as_str()
                    .filter(|s| !s.is_empty())
                    .ok_or_else(|| "Event missing persona_id.".to_string())?;
                let kind = ev["kind"].as_str().unwrap_or("");
                if !known_event(kind) {
                    return Err(format!("unsupported_persona_event: {kind}; upgrade before retrying"));
                }
                if requires_proof(ev) {
                    verifier.as_ref().ok_or("missing honor verifier")?.verify(ev)?;
                }
                let ts_ms = ev["ts_ms"].as_i64().unwrap_or_else(now_ms);
                let amount = ev["amount"].as_i64().unwrap_or(0);
                let delta_heat = ev["delta_heat"].as_i64().unwrap_or(0);
                let cp_id = ev["counterparty_id"].as_str().filter(|s| !s.is_empty());
                let proj_id = ev["project_id"].as_str().filter(|s| !s.is_empty());
                let issue_id = ev["issue_id"].as_i64();
                let actor_id = ev["actor_id"].as_str().unwrap_or("sync");
                let memo = ev["memo"].as_str();
                let payload_str = ev["payload_json"].as_str();
                let tx_id = ev["tx_id"]
                    .as_str()
                    .filter(|s| !s.is_empty())
                    .map(str::to_string)
                    .unwrap_or_else(|| new_sync_tx_id(orig_sid, orig_seq));
                let tx_exists: bool = self
                    .db
                    .query_row(
                        "SELECT EXISTS(SELECT 1 FROM persona_events WHERE tx_id=?1)",
                        [&tx_id],
                        |r| r.get(0),
                    )
                    .map_err(|e| e.to_string())?;
                let final_tx = if tx_exists {
                    new_sync_tx_id(orig_sid, orig_seq)
                } else {
                    tx_id
                };

                self.db
                    .execute(
                        "INSERT INTO persona_events(tx_id,ts_ms,kind,persona_id,counterparty_id,project_id,issue_id,
                                                    amount,delta_heat,actor_id,memo,payload_json,origin_store_id,origin_seq)
                         VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14)",
                        params![
                            final_tx,
                            ts_ms,
                            kind,
                            pid,
                            cp_id,
                            proj_id,
                            issue_id,
                            amount,
                            delta_heat,
                            actor_id,
                            memo,
                            payload_str,
                            orig_sid,
                            orig_seq
                        ],
                    )
                    .map_err(|e| e.to_string())?;

                self.ensure_base_persona(
                    pid,
                    (kind == "PersonaCreated").then_some(memo).flatten(),
                    ev.get("account_snapshot"), ts_ms,
                )?;
                if let Some(counterparty) = cp_id {
                    self.ensure_base_persona(counterparty, None, ev.get("counterparty_snapshot"), ts_ms)?;
                }
                if kind == "PersonaCreated" {
                    if let Some(name)=memo.filter(|s| !s.is_empty()) {
                        self.db.execute("INSERT OR IGNORE INTO persona_identity_history VALUES(?1,?2,'name')",params![name,pid]).map_err(|e|e.to_string())?;
                    }
                }
                if requires_proof(ev) {
                    self.save_event_provenance(ev, &ev["provenance"])?;
                    self.apply_honor_event(ev)?;
                } else if kind == "SelfNoteRecorded" {
                    self.apply_synced_note(pid, proj_id, memo, ts_ms)?;
                }
                // Legacy currency/perk/session events remain in the immutable audit
                // log. Their snapshots and amounts cannot affect honor projections.
                applied += 1;
            }

            self.db
                .execute(
                    "INSERT INTO persona_sync_cursors(peer,peer_store_id,last_pulled_seq,last_pushed_seq,updated_ms)
                     VALUES(?1,?2,?3,0,?4)
                     ON CONFLICT(peer) DO UPDATE SET
                       peer_store_id=COALESCE(excluded.peer_store_id,persona_sync_cursors.peer_store_id),
                       last_pulled_seq=MAX(persona_sync_cursors.last_pulled_seq,excluded.last_pulled_seq),
                       updated_ms=excluded.updated_ms",
                    params![peer, peer_store_id, cursor_seq, now_ms()],
                )
                .map_err(|e| e.to_string())?;
            Ok(())
        })?;

        Ok(json!({
            "mode": "apply",
            "store_id": store_id,
            "peer": peer,
            "peer_store_id": peer_store_id,
            "applied": applied,
            "skipped": skipped,
            "cursor_seq": cursor_seq,
        }))
    }

    fn apply_synced_note(
        &self,
        pid: &str,
        project: Option<&str>,
        memo: Option<&str>,
        ts_ms: i64,
    ) -> Result<(), String> {
        if let (Some(project), Some(body)) = (project, memo.filter(|s| !s.trim().is_empty())) {
            self.db.execute(
                "INSERT INTO persona_project_notes(project_id,persona_id,body,created_ms) VALUES(?1,?2,?3,?4)",
                params![project, pid, body, ts_ms],
            ).map_err(|e| e.to_string())?;
            self.db.execute(
                "DELETE FROM persona_project_notes WHERE project_id=?1 AND persona_id=?2
                   AND id NOT IN (SELECT id FROM persona_project_notes WHERE project_id=?1 AND persona_id=?2
                                  ORDER BY id DESC LIMIT ?3)",
                params![project, pid, MAX_PROJECT_NOTES_RING as i64],
            ).map_err(|e| e.to_string())?;
        }
        Ok(())
    }
}

fn known_event(kind: &str) -> bool {
    provenance::is_honor(kind)
        || matches!(
            kind,
            "PersonaCreated"
                | "SelfNoteRecorded"
                | "TicketCoinAward"
                | "IntegrityInvestigationAward"
                | "PeerGiftTransfer"
                | "PersonaConsolidated"
                | "ProjectReentryDebit"
                | "DrawSkipDecay"
                | "AliasChanged"
                | "PerkPurchaseDebit"
                | "SupervisorResurrectionDebit"
                | "SupervisorChosenResurrection"
        )
}

fn requires_proof(ev: &Value) -> bool {
    provenance::is_honor(ev["kind"].as_str().unwrap_or(""))
        || (ev["kind"] == "AliasChanged" && !ev["provenance"].is_null())
}
