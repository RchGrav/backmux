//! Persona macro-economy telemetry (issuance, circulating balances, sinks,
//! reward/bounty price schedules, empirical calibration indicators) and
//! explicit supervisor-chosen persona resurrection (#203 / #205).
//!
//! Invariants:
//! - Historical awards and accomplishments are strictly immutable.
//! - Coins, billed tokens, and provider quota percentages are never equated via
//!   hardcoded exchange rates, nor are perk/bounty prices auto-mutated.
use super::store::PersonaStore;
use super::{
    now_ms, PersonaAccount, PersonaStatus, PERK_CHOOSE_ASSIGNMENT_COST, PERK_CUSTOM_COLOR_COST,
    PERK_CUSTOM_NAME_COST, PERK_ESTABLISH_TEAM_COST, PERK_INDEPENDENT_PROJECT_COST,
    PERK_PERSONAL_WORKSPACE_COST, PERK_SCRATCH_CREATION_COST, PERK_TEAM_EMBLEM_COST, REENTRY_COST,
};
use rusqlite::{params, OptionalExtension};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::path::Path;

const DAY_MS: i64 = 86_400_000;

fn classify_sink_kind(kind: &str, reason: Option<&str>, meta: &Value) -> Option<&'static str> {
    match kind {
        "ProjectReentryDebit" | "SupervisorResurrectionDebit" => Some("reentry_resurrection"),
        "AliasChanged" => Some("custom_name"),
        "PerkPurchaseDebit" => {
            let r = reason.unwrap_or("");
            if r.starts_with("custom_color:") {
                Some("custom_color")
            } else if r.starts_with("personal_workspace") {
                Some("personal_workspace")
            } else if r.starts_with("preferred_ticket_claim:") {
                Some("preferred_ticket_claim")
            } else if r.starts_with("team_establish:") {
                Some("team_establish")
            } else if r.starts_with("team_emblem:") {
                Some(if meta["established"] == true {
                    "team_establish"
                } else {
                    "team_emblem"
                })
            } else if r.starts_with("independent:") {
                Some(match meta["perk"].as_str() {
                    Some("scratch_creation") => "scratch_creation",
                    Some("independent_project") => "independent_project",
                    _ => "independent_or_scratch_project",
                })
            } else {
                Some("other_perk")
            }
        }
        _ => None,
    }
}

/// Current prices are available before the first ledger transaction.
pub(crate) fn prices_and_earning_opportunities(
    live_balances: &[u64],
    sinks: &BTreeMap<&str, (u64, u64)>,
    open_project_bounty: Option<(i64, i64)>,
) -> Value {
    let affordable = |price: u64| live_balances.iter().filter(|&&b| b >= price).count();
    let sink_stat = |key: &str| sinks.get(key).copied().unwrap_or((0, 0));
    let schedule = [
        (
            "reentry_resurrection",
            REENTRY_COST,
            sink_stat("reentry_resurrection"),
        ),
        (
            "custom_color",
            PERK_CUSTOM_COLOR_COST,
            sink_stat("custom_color"),
        ),
        (
            "team_emblem",
            PERK_TEAM_EMBLEM_COST,
            sink_stat("team_emblem"),
        ),
        (
            "custom_name",
            PERK_CUSTOM_NAME_COST,
            sink_stat("custom_name"),
        ),
        (
            "preferred_ticket_claim",
            PERK_CHOOSE_ASSIGNMENT_COST,
            sink_stat("preferred_ticket_claim"),
        ),
        (
            "personal_workspace",
            PERK_PERSONAL_WORKSPACE_COST,
            sink_stat("personal_workspace"),
        ),
        (
            "scratch_creation",
            PERK_SCRATCH_CREATION_COST,
            sink_stat("scratch_creation"),
        ),
        (
            "team_establish",
            PERK_ESTABLISH_TEAM_COST,
            sink_stat("team_establish"),
        ),
        (
            "independent_project",
            PERK_INDEPENDENT_PROJECT_COST,
            sink_stat("independent_project"),
        ),
    ]
    .into_iter()
    .map(|(id, price, (coins_spent, count))| {
        json!({
            "reward": id,
            "price_coins": price,
            "purchases_observed": count,
            "coins_spent": coins_spent,
            "affordable_by_personas": affordable(price),
        })
    })
    .collect::<Vec<_>>();

    let (open_tickets, open_bounty_pool) = open_project_bounty.unwrap_or((0, 0));
    json!({
        "reward_prices": schedule,
        "default_priority_bounties": {
            "low": 5,
            "normal": 10,
            "high": 20,
            "critical": 30,
        },
        "current_project_open_bounties": {
            "open_tickets": open_tickets,
            "available_bounty_coins": open_bounty_pool,
        },
    })
}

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
        let mut stmt = self
            .db
            .prepare(
                "SELECT run_id, harness_thread_id FROM persona_active_leases WHERE persona_id=?1",
            )
            .map_err(|e| e.to_string())?;
        let rows: Vec<(String, Option<String>)> = stmt
            .query_map([persona_id], |r| Ok((r.get(0)?, r.get(1)?)))
            .map_err(|e| e.to_string())?
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(|e| e.to_string())?;
        for (existing_run, existing_tid) in rows {
            if existing_run.eq_ignore_ascii_case(current_run_id) {
                continue;
            }
            if let (Some(want_t), Some(have_t)) = (tid, existing_tid.as_deref()) {
                if !have_t.trim().is_empty() && want_t == have_t.trim() {
                    continue;
                }
            }
            return Err(format!(
                "persona_lease_conflict: persona '{persona_id}' is already active on live process '{existing_run}'."
            ));
        }
        Ok(())
    }

    /// Explicitly resurrect a supervisor-chosen persona onto `run_id`, verifying
    /// it exists, is not consolidated into another persona, and holds no conflicting
    /// active lease on another live process.
    ///
    /// When `charge_reentry_if_funded` is true and the idle persona holds
    /// `>= REENTRY_COST` coins, debits `REENTRY_COST` (`10` coins) as a standard
    /// resurrection sink while preserving 100% of `lifetime_earned_coins` and
    /// historical awards; `0`-coin retired personas can still be explicitly
    /// resurrected by a supervisor without negative balance.
    #[allow(clippy::too_many_arguments)]
    pub fn resurrect_chosen_persona(
        &self,
        store_dir: &Path,
        selector: &str,
        run_id: &str,
        node_id: &str,
        harness_thread_id: Option<&str>,
        pid: Option<i32>,
        charge_reentry_if_funded: bool,
        actor_id: &str,
    ) -> Result<(PersonaAccount, bool, Option<i64>), String> {
        let sel = selector.trim();
        if sel.is_empty() {
            return Err("Provide a persona ID or display name to resurrect.".into());
        }
        self.transaction(|| {
            let _ = self.reclaim_stale_leases(store_dir, node_id);
            let acct = self
                .resolve(sel)?
                .ok_or_else(|| format!("Unknown persona '{sel}'."))?;
            if let Some(ref into) = acct.consolidated_into {
                return Err(format!(
                    "Persona '{}' is consolidated into '{into}'; select '{into}' instead.",
                    acct.persona_id
                ));
            }
            self.verify_no_conflicting_lease(&acct.persona_id, run_id, harness_thread_id)?;
            if let Some(existing) = self.resolve_active_run(run_id)? {
                if existing.persona_id != acct.persona_id {
                    return Err(format!(
                        "persona_lease_conflict: run '{run_id}' is already leased to '{}'.",
                        existing.persona_id
                    ));
                }
            }

            let already_on_same_run: bool = self
                .db
                .query_row(
                    "SELECT EXISTS(SELECT 1 FROM persona_active_leases WHERE persona_id=?1 AND lower(run_id)=lower(?2))",
                    params![acct.persona_id, run_id],
                    |r| r.get(0),
                )
                .unwrap_or(false);

            let mut ev_seq = None;
            let was_idle = acct.status != PersonaStatus::Active && !already_on_same_run;
            if was_idle {
                let debit = if charge_reentry_if_funded && acct.coin_balance >= REENTRY_COST {
                    REENTRY_COST
                } else {
                    0
                };
                let next_bal = acct.coin_balance.saturating_sub(debit);
                let next_reinc = acct.reincarnations.saturating_add(1);
                let next_heat = acct.recency_heat.saturating_add(10);
                let next_seq: i64 = self
                    .db
                    .query_row(
                        "SELECT COALESCE(MAX(seq),0)+1 FROM persona_events",
                        [],
                        |r| r.get(0),
                    )
                    .unwrap_or(1);
                self.db
                    .execute(
                        "UPDATE personas
                         SET coin_balance=?1, reincarnations=?2, recency_heat=?3,
                             skip_streak=0, last_selected_seq=?4, status='active', updated_ms=?5
                         WHERE persona_id=?6",
                        params![
                            next_bal as i64,
                            next_reinc as i64,
                            next_heat as i64,
                            next_seq,
                            now_ms(),
                            acct.persona_id
                        ],
                    )
                    .map_err(|e| e.to_string())?;
                let kind = if debit > 0 {
                    "SupervisorResurrectionDebit"
                } else {
                    "SupervisorChosenResurrection"
                };
                ev_seq = Some(self.append_event(
                    kind,
                    &acct.persona_id,
                    None,
                    None,
                    None,
                    -(debit as i64),
                    10,
                    actor_id,
                    Some("supervisor_chosen"),
                    None,
                )?);
            }

            self.bind_active_lease_with_pid(
                run_id,
                &acct.persona_id,
                node_id,
                harness_thread_id,
                pid,
            )?;
            let updated = self.get_by_id(&acct.persona_id)?.unwrap();
            let reincarnated = was_idle
                || updated.reincarnations > 0
                || updated.lifetime_earned_coins > 0
                || updated.completed_tickets > 0;
            Ok((updated, reincarnated, ev_seq))
        })
    }

    /// Compute the empirical macro-economy snapshot across issuance, circulating
    /// balances, spending/sinks, and reward/bounty schedules.
    pub fn economy_report(&self, open_project_bounty: Option<(i64, i64)>) -> Result<Value, String> {
        let now = now_ms();
        let all = self.list_all()?;
        let mut active_cnt = 0u64;
        let mut active_bal = 0u64;
        let mut eligible_cnt = 0u64;
        let mut eligible_bal = 0u64;
        let mut retired_cnt = 0u64;
        let mut retired_bal = 0u64;
        let mut consolidated_cnt = 0u64;
        let mut live_balances: Vec<u64> = Vec::new();

        for p in &all {
            match p.status {
                PersonaStatus::ConsolidatedInto(_) => consolidated_cnt += 1,
                PersonaStatus::Active => {
                    active_cnt += 1;
                    active_bal = active_bal.saturating_add(p.coin_balance);
                    live_balances.push(p.coin_balance);
                }
                PersonaStatus::Eligible => {
                    eligible_cnt += 1;
                    eligible_bal = eligible_bal.saturating_add(p.coin_balance);
                    live_balances.push(p.coin_balance);
                }
                PersonaStatus::Retired => {
                    retired_cnt += 1;
                    retired_bal = retired_bal.saturating_add(p.coin_balance);
                    live_balances.push(p.coin_balance);
                }
            }
        }
        live_balances.sort_unstable();
        let circulating = active_bal
            .saturating_add(eligible_bal)
            .saturating_add(retired_bal);
        let live_n = live_balances.len();
        let non_zero = live_balances.iter().filter(|&&b| b > 0).count();
        let mean_bal = if live_n > 0 {
            (circulating as f64) / (live_n as f64)
        } else {
            0.0
        };
        let median_bal = if live_n == 0 {
            0.0
        } else if live_n % 2 == 1 {
            live_balances[live_n / 2] as f64
        } else {
            (live_balances[live_n / 2 - 1] + live_balances[live_n / 2]) as f64 / 2.0
        };
        let max_bal = live_balances.last().copied().unwrap_or(0);
        let top_share_pct = if circulating > 0 {
            (max_bal as f64) * 100.0 / (circulating as f64)
        } else {
            0.0
        };

        // Issuance from accomplishments + positive mint events.
        let mut by_award: BTreeMap<String, (u64, u64)> = BTreeMap::new();
        let mut total_minted = 0u64;
        let mut total_award_events = 0u64;
        let mut minted_24h = 0u64;
        let mut minted_7d = 0u64;
        let mut sinks: BTreeMap<&'static str, (u64, u64)> = BTreeMap::new();
        let mut total_sunk = 0u64;
        let mut transfer_count = 0u64;
        let mut transfer_coins = 0u64;

        let mut stmt = self
            .db
            .prepare(
                "SELECT e.kind, e.amount, e.memo, e.ts_ms, a.award_kind, e.payload_json
                 FROM persona_events e
                 LEFT JOIN persona_accomplishments a ON a.event_seq = e.seq
                 ORDER BY e.seq ASC",
            )
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, i64>(1)?,
                    r.get::<_, Option<String>>(2)?,
                    r.get::<_, i64>(3)?,
                    r.get::<_, Option<String>>(4)?,
                    r.get::<_, Option<String>>(5)?,
                ))
            })
            .map_err(|e| e.to_string())?;

        for row in rows {
            let (kind, delta, reason, ts_ms, award_kind, meta_json) =
                row.map_err(|e| e.to_string())?;
            let meta: Value = meta_json
                .as_deref()
                .and_then(|s| serde_json::from_str(s).ok())
                .unwrap_or(Value::Null);
            if matches!(
                kind.as_str(),
                "TicketCoinAward" | "IntegrityInvestigationAward"
            ) && delta > 0
            {
                let c = delta as u64;
                total_minted = total_minted.saturating_add(c);
                total_award_events += 1;
                if now.saturating_sub(ts_ms) <= DAY_MS {
                    minted_24h = minted_24h.saturating_add(c);
                }
                if now.saturating_sub(ts_ms) <= 7 * DAY_MS {
                    minted_7d = minted_7d.saturating_add(c);
                }
                let ak = award_kind.unwrap_or_else(|| {
                    if kind == "IntegrityInvestigationAward" {
                        "investigation_or_integrity".into()
                    } else {
                        "ticket_completion".into()
                    }
                });
                let entry = by_award.entry(ak).or_insert((0, 0));
                entry.0 = entry.0.saturating_add(c);
                entry.1 += 1;
            } else if kind == "PeerGiftTransfer" && delta > 0 {
                transfer_count += 1;
                transfer_coins = transfer_coins.saturating_add(delta as u64);
            } else if delta < 0 {
                if let Some(sk) = classify_sink_kind(&kind, reason.as_deref(), &meta) {
                    let spent = delta.unsigned_abs();
                    total_sunk = total_sunk.saturating_add(spent);
                    let entry = sinks.entry(sk).or_insert((0, 0));
                    entry.0 = entry.0.saturating_add(spent);
                    entry.1 += 1;
                }
            }
        }

        let prices = prices_and_earning_opportunities(&live_balances, &sinks, open_project_bounty);

        let award_map: serde_json::Map<String, Value> = by_award
            .into_iter()
            .map(|(k, (coins, cnt))| (k, json!({ "coins": coins, "awards": cnt })))
            .collect();
        let sink_map: serde_json::Map<String, Value> = sinks
            .into_iter()
            .map(|(k, (coins, cnt))| (k.to_string(), json!({ "coins_spent": coins, "count": cnt })))
            .collect();
        let sink_ratio = (total_minted > 0).then(|| (total_sunk as f64) / (total_minted as f64));

        let accomplishments_count: i64 = self
            .db
            .query_row("SELECT COUNT(*) FROM persona_accomplishments", [], |r| {
                r.get(0)
            })
            .optional()
            .ok()
            .flatten()
            .unwrap_or(0);

        Ok(json!({
            "issuance": {
                "total_minted_coins": total_minted,
                "total_award_events": total_award_events,
                "accomplishments_recorded": accomplishments_count,
                "minted_last_24h": minted_24h,
                "minted_last_7d": minted_7d,
                "coins_per_day_7d": (minted_7d as f64) / 7.0,
                "by_award_kind": award_map,
            },
            "balances": {
                "circulating_supply": circulating,
                "by_status": {
                    "active": { "count": active_cnt, "coins": active_bal },
                    "eligible": { "count": eligible_cnt, "coins": eligible_bal },
                    "retired": { "count": retired_cnt, "coins": retired_bal },
                    "consolidated": { "count": consolidated_cnt },
                },
                "distribution": {
                    "live_personas": live_n,
                    "funded_personas": non_zero,
                    "mean_balance": mean_bal,
                    "median_balance": median_bal,
                    "max_balance": max_bal,
                    "top_holder_share_pct": top_share_pct,
                },
            },
            "spending_and_sinks": {
                "total_coins_sunk": total_sunk,
                "sink_to_issuance_ratio": sink_ratio,
                "by_sink": sink_map,
                "voluntary_transfers": {
                    "count": transfer_count,
                    "coins_transferred": transfer_coins,
                },
            },
            "prices_and_earning_opportunities": prices,
            "calibration_policy": {
                "historical_awards_immutable": true,
                "cross_unit_exchange_rate": Value::Null,
                "automatic_price_adjustment": false,
            },
        }))
    }
}

#[cfg(test)]
#[path = "tests_economy_resurrection.rs"]
mod tests;
