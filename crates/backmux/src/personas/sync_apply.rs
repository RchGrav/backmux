//! Idempotent delta replay (`apply_delta`) for cross-machine `PersonaStore`
//! replication (`persona.sync`, #160).
use super::lottery::consolidate_heat;
use super::store::PersonaStore;
use super::{now_ms, PersonaAccount, MAX_PROJECT_NOTES_RING, REENTRY_COST};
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
                format!("agent_{}", &tail[..tail.len().min(6)])
            });
        let created_ms = snap
            .and_then(|s| s["created_ms"].as_i64())
            .unwrap_or(ts_ms);
        self.db
            .execute(
                "INSERT INTO personas(persona_id,display_name,status,created_ms,updated_ms)
                 VALUES(?1,?2,'retired',?3,?4)",
                params![persona_id, dname, created_ms, ts_ms],
            )
            .map_err(|e| e.to_string())?;
        Ok(self.get_by_id(persona_id)?.unwrap())
    }

    fn recompute_local_status(&self, persona_id: &str) -> Result<(), String> {
        let Some(p) = self.get_by_id(persona_id)? else {
            return Ok(());
        };
        if p.consolidated_into.is_some() {
            return Ok(());
        }
        let active_leases: i64 = self
            .db
            .query_row(
                "SELECT COUNT(*) FROM persona_active_leases WHERE persona_id=?1",
                [persona_id],
                |r| r.get(0),
            )
            .unwrap_or(0);
        let next_st = if active_leases > 0 {
            "active"
        } else if p.coin_balance >= REENTRY_COST {
            "eligible"
        } else {
            "retired"
        };
        self.db
            .execute(
                "UPDATE personas SET status=?1 WHERE persona_id=?2 AND status!='consolidated'",
                params![next_st, persona_id],
            )
            .map_err(|e| e.to_string())?;
        Ok(())
    }

    /// Idempotently apply a replicated `persona_events` batch and advance `persona_sync_cursors`.
    pub fn apply_delta(&self, x: &Value) -> Result<Value, String> {
        let store_id = self.local_store_id()?;
        let peer = x["peer"].as_str().filter(|s| !s.is_empty()).unwrap_or("peer");
        let peer_store_id = x["peer_store_id"].as_str();
        let events = x["events"]
            .as_array()
            .ok_or_else(|| "Provide an events array for persona.sync apply.".to_string())?;
        let cursor_seq = x["cursor_seq"].as_i64().unwrap_or(0);
        let mut applied = 0u64;
        let mut skipped = 0u64;

        self.transaction(|| {
            if let Some(teams) = x["teams"].as_array() {
                for t in teams {
                    if let (Some(name), Some(emblem), Some(founder)) = (
                        t["team_name"].as_str().filter(|s| !s.is_empty()),
                        t["emblem"].as_str().filter(|s| !s.is_empty()),
                        t["founder_persona_id"].as_str().filter(|s| !s.is_empty()),
                    ) {
                        let cms = t["created_ms"].as_i64().unwrap_or_else(now_ms);
                        let ums = t["updated_ms"].as_i64().unwrap_or(cms);
                        self.db
                            .execute(
                                "INSERT INTO persona_teams(team_name,emblem,founder_persona_id,created_ms,updated_ms)
                                 VALUES(?1,?2,?3,?4,?5)
                                 ON CONFLICT(team_name) DO UPDATE SET
                                   emblem=excluded.emblem, updated_ms=excluded.updated_ms
                                 WHERE excluded.updated_ms >= persona_teams.updated_ms",
                                params![name, emblem, founder, cms, ums],
                            )
                            .map_err(|e| e.to_string())?;
                    }
                }
            }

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
                let local_seq = self.db.last_insert_rowid();

                let p = self.ensure_base_persona(
                    pid,
                    (kind == "PersonaCreated").then_some(memo).flatten(),
                    ev.get("account_snapshot"),
                    ts_ms,
                )?;
                self.apply_single_event_effect(
                    local_seq, &p, kind, ts_ms, amount, delta_heat, cp_id, proj_id, issue_id,
                    actor_id, memo, payload_str, ev,
                )?;
                self.recompute_local_status(pid)?;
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

    #[allow(clippy::too_many_arguments)]
    fn apply_single_event_effect(
        &self,
        local_seq: i64,
        p: &PersonaAccount,
        kind: &str,
        ts_ms: i64,
        amount: i64,
        delta_heat: i64,
        cp_id: Option<&str>,
        proj_id: Option<&str>,
        issue_id: Option<i64>,
        actor_id: &str,
        memo: Option<&str>,
        payload_str: Option<&str>,
        ev: &Value,
    ) -> Result<(), String> {
        let pid = &p.persona_id;
        match kind {
            "PersonaCreated" => {}
            "TicketCoinAward" | "IntegrityInvestigationAward" => {
                let add = amount.max(0) as u64;
                let acc_snap = ev.get("accomplishment_snapshot");
                let award_kind = acc_snap
                    .and_then(|a| a["award_kind"].as_str())
                    .unwrap_or(if kind == "IntegrityInvestigationAward" {
                        "investigation_or_integrity"
                    } else {
                        "ticket_completion"
                    });
                let next_bal = p.coin_balance.saturating_add(add);
                let next_life = p.lifetime_earned_coins.saturating_add(add);
                let next_tkts = p.completed_tickets + u64::from(award_kind == "ticket_completion");
                let next_comm = p.supervisor_commendations
                    + u64::from(award_kind == "investigation_or_integrity");
                let eff_proj = proj_id
                    .or_else(|| acc_snap.and_then(|a| a["project_id"].as_str()))
                    .unwrap_or("global");
                self.db
                    .execute(
                        "INSERT OR IGNORE INTO persona_projects(persona_id,project_id) VALUES(?1,?2)",
                        params![pid, eff_proj],
                    )
                    .map_err(|e| e.to_string())?;
                let proj_cnt: i64 = self
                    .db
                    .query_row(
                        "SELECT COUNT(*) FROM persona_projects WHERE persona_id=?1",
                        [pid],
                        |r| r.get(0),
                    )
                    .unwrap_or(1);
                self.db
                    .execute(
                        "UPDATE personas
                         SET coin_balance=?1, lifetime_earned_coins=?2, completed_tickets=?3,
                             supervisor_commendations=?4, projects_count=?5, updated_ms=MAX(updated_ms,?6)
                         WHERE persona_id=?7",
                        params![
                            next_bal as i64,
                            next_life as i64,
                            next_tkts as i64,
                            next_comm as i64,
                            proj_cnt,
                            ts_ms,
                            pid
                        ],
                    )
                    .map_err(|e| e.to_string())?;
                let earned_by = acc_snap
                    .and_then(|a| a["earned_by_persona_id"].as_str())
                    .unwrap_or(pid);
                let plabel = acc_snap
                    .and_then(|a| a["project_label"].as_str())
                    .unwrap_or("Project");
                let sup_id = acc_snap
                    .and_then(|a| a["supervisor_id"].as_str())
                    .unwrap_or(actor_id);
                let summary = acc_snap
                    .and_then(|a| a["summary"].as_str())
                    .or(memo)
                    .unwrap_or("Verified accomplishment");
                let cms = acc_snap
                    .and_then(|a| a["created_ms"].as_i64())
                    .unwrap_or(ts_ms);
                self.db
                    .execute(
                        "INSERT INTO persona_accomplishments(event_seq,persona_id,earned_by_persona_id,project_id,project_label,issue_id,award_kind,supervisor_id,summary,created_ms)
                         VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10)",
                        params![
                            local_seq,
                            pid,
                            earned_by,
                            eff_proj,
                            plabel,
                            issue_id,
                            award_kind,
                            sup_id,
                            summary,
                            cms
                        ],
                    )
                    .map_err(|e| e.to_string())?;
            }
            "PeerGiftTransfer" => {
                let amt = amount.unsigned_abs();
                let next_from = p.coin_balance.saturating_sub(amt);
                let next_sent = p.gifted_coins_sent.saturating_add(amt);
                self.db
                    .execute(
                        "UPDATE personas SET coin_balance=?1, gifted_coins_sent=?2, updated_ms=MAX(updated_ms,?3) WHERE persona_id=?4",
                        params![next_from as i64, next_sent as i64, ts_ms, pid],
                    )
                    .map_err(|e| e.to_string())?;
                if let Some(to_id) = cp_id {
                    let to_p =
                        self.ensure_base_persona(to_id, None, ev.get("counterparty_snapshot"), ts_ms)?;
                    let next_to = to_p.coin_balance.saturating_add(amt);
                    let next_recv = to_p.gifted_coins_received.saturating_add(amt);
                    let next_heat = to_p.recency_heat.saturating_add(delta_heat.max(0) as u32);
                    self.db
                        .execute(
                            "UPDATE personas SET coin_balance=?1, gifted_coins_received=?2, recency_heat=?3, updated_ms=MAX(updated_ms,?4) WHERE persona_id=?5",
                            params![next_to as i64, next_recv as i64, next_heat as i64, ts_ms, to_id],
                        )
                        .map_err(|e| e.to_string())?;
                    self.recompute_local_status(to_id)?;
                }
            }
            "PersonaConsolidated" => {
                let moved = amount.max(0) as u64;
                if let Some(to_id) = cp_id {
                    let to_p =
                        self.ensure_base_persona(to_id, None, ev.get("counterparty_snapshot"), ts_ms)?;
                    let merged_h = consolidate_heat(p.recency_heat, to_p.recency_heat);
                    self.db
                        .execute(
                            "UPDATE personas SET coin_balance=0, status='consolidated', consolidated_into=?1, updated_ms=MAX(updated_ms,?2) WHERE persona_id=?3",
                            params![to_id, ts_ms, pid],
                        )
                        .map_err(|e| e.to_string())?;
                    self.db
                        .execute(
                            "UPDATE personas SET coin_balance=?1, recency_heat=?2, updated_ms=MAX(updated_ms,?3) WHERE persona_id=?4",
                            params![
                                to_p.coin_balance.saturating_add(moved) as i64,
                                merged_h as i64,
                                ts_ms,
                                to_id
                            ],
                        )
                        .map_err(|e| e.to_string())?;
                    self.db
                        .execute(
                            "UPDATE persona_accomplishments SET persona_id=?1 WHERE persona_id=?2",
                            params![to_id, pid],
                        )
                        .map_err(|e| e.to_string())?;
                    self.recompute_local_status(to_id)?;
                }
            }
            "ProjectReentryDebit" => {
                let debit = amount.unsigned_abs();
                self.db
                    .execute(
                        "UPDATE personas
                         SET coin_balance=?1, reincarnations=reincarnations+1,
                             recency_heat=?2, skip_streak=0, updated_ms=MAX(updated_ms,?3)
                         WHERE persona_id=?4",
                        params![
                            p.coin_balance.saturating_sub(debit) as i64,
                            p.recency_heat.saturating_add(delta_heat.max(0) as u32) as i64,
                            ts_ms,
                            pid
                        ],
                    )
                    .map_err(|e| e.to_string())?;
            }
            "DrawSkipDecay" => {
                let decay = delta_heat.unsigned_abs() as u32;
                self.db
                    .execute(
                        "UPDATE personas
                         SET recency_heat=?1, skip_streak=skip_streak+1, updated_ms=MAX(updated_ms,?2)
                         WHERE persona_id=?3",
                        params![p.recency_heat.saturating_sub(decay) as i64, ts_ms, pid],
                    )
                    .map_err(|e| e.to_string())?;
            }
            "AliasChanged" => {
                let debit = amount.unsigned_abs();
                let next_name = memo.filter(|s| !s.is_empty()).unwrap_or(&p.display_name);
                self.db
                    .execute(
                        "UPDATE personas SET display_name=?1, is_custom_name=1, coin_balance=?2, updated_ms=MAX(updated_ms,?3) WHERE persona_id=?4",
                        params![
                            next_name,
                            p.coin_balance.saturating_sub(debit) as i64,
                            ts_ms,
                            pid
                        ],
                    )
                    .map_err(|e| e.to_string())?;
            }
            "PerkPurchaseDebit" => {
                let debit = amount.unsigned_abs();
                let next_bal = p.coin_balance.saturating_sub(debit);
                self.db
                    .execute(
                        "UPDATE personas SET coin_balance=?1, updated_ms=MAX(updated_ms,?2) WHERE persona_id=?3",
                        params![next_bal as i64, ts_ms, pid],
                    )
                    .map_err(|e| e.to_string())?;
                let payload: Value = payload_str
                    .and_then(|s| serde_json::from_str(s).ok())
                    .unwrap_or(Value::Null);
                if let Some(color_s) = memo.and_then(|m| m.strip_prefix("custom_color:")) {
                    if let Ok(c) = color_s.parse::<u8>() {
                        let _ = self.db.execute(
                            "UPDATE personas SET custom_color=?1 WHERE persona_id=?2",
                            params![i64::from(c), pid],
                        );
                    }
                } else if memo == Some("personal_workspace")
                    || payload["perk"] == "personal_workspace"
                {
                    let _ = self.db.execute(
                        "UPDATE personas SET has_personal_workspace=1 WHERE persona_id=?1",
                        [pid],
                    );
                } else if payload["perk"] == "team_emblem"
                    || memo.is_some_and(|m| m.starts_with("team_emblem:"))
                {
                    let team = payload["team"]
                        .as_str()
                        .or_else(|| memo?.strip_prefix("team_emblem:")?.split(':').next());
                    let emblem = payload["emblem"]
                        .as_str()
                        .or_else(|| memo?.strip_prefix("team_emblem:")?.split(':').nth(1));
                    if let (Some(t), Some(e)) = (team, emblem) {
                        let founder = payload["founder_persona_id"].as_str().unwrap_or(pid);
                        let _ = self.db.execute(
                            "INSERT INTO persona_teams(team_name,emblem,founder_persona_id,created_ms,updated_ms)
                             VALUES(?1,?2,?3,?4,?4)
                             ON CONFLICT(team_name) DO UPDATE SET emblem=excluded.emblem, updated_ms=excluded.updated_ms",
                            params![t, e, founder, ts_ms],
                        );
                        let _ = self.db.execute(
                            "UPDATE personas SET team_name=?1, team_emblem=?2 WHERE persona_id=?3",
                            params![t, e, pid],
                        );
                    }
                }
            }
            "SelfNoteRecorded" => {
                if let (Some(pr_id), Some(body)) = (proj_id, memo.filter(|s| !s.trim().is_empty()))
                {
                    self.db
                        .execute(
                            "INSERT INTO persona_project_notes(project_id,persona_id,body,created_ms)
                             VALUES(?1,?2,?3,?4)",
                            params![pr_id, pid, body, ts_ms],
                        )
                        .map_err(|e| e.to_string())?;
                    self.db
                        .execute(
                            "DELETE FROM persona_project_notes
                             WHERE project_id=?1 AND persona_id=?2
                               AND id NOT IN (
                                 SELECT id FROM persona_project_notes
                                 WHERE project_id=?1 AND persona_id=?2
                                 ORDER BY id DESC LIMIT ?3
                               )",
                            params![pr_id, pid, MAX_PROJECT_NOTES_RING as i64],
                        )
                        .map_err(|e| e.to_string())?;
                }
            }
            _ => {}
        }
        Ok(())
    }
}
