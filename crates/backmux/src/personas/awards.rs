//! Verified coin minting, voluntary transfers with proportional heat carry,
//! and first-class persona consolidation (#133 + Addendum 2).
use super::lottery::{consolidate_heat, transfer_heat_carry};
use super::store::PersonaStore;
use super::{
    now_ms, AwardKind, PersonaAccount, PersonaStatus, MAX_ACCOMPLISHMENT_CHARS, REENTRY_COST,
};
use rusqlite::{params, OptionalExtension};

fn valid_seedable_award_alias(raw: &str) -> bool {
    if raw.is_empty() || raw.len() > 31 {
        return false;
    }
    let lower = raw.to_ascii_lowercase();
    if lower.starts_with("persona_")
        || (raw.len() == 12 && raw.bytes().all(|b| b.is_ascii_hexdigit()))
        || matches!(
            lower.as_str(),
            "all" | "help" | "todo" | "agents" | "web" | "peer" | "list" | "open" | "rename"
        )
    {
        return false;
    }
    raw.bytes().any(|b| b.is_ascii_alphabetic())
        && raw
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
}

/// Award verified coins + mandatory 1-line Supervisor accomplishment ("7-of-80 letters" guardrails).
#[allow(clippy::too_many_arguments)]
pub fn award_verified_coins(
    store: &PersonaStore,
    recipient_selector: &str,
    coins: u64,
    kind: AwardKind,
    project_id: &str,
    project_label: &str,
    issue_id: Option<i64>,
    accomplishment_raw: &str,
    actor_id: &str,
    actor_persona_id: Option<&str>,
    human: bool,
    allow_bonus_duplicate: bool,
) -> Result<(PersonaAccount, i64), String> {
    award_verified_coins_with_key(
        store,
        recipient_selector,
        coins,
        kind,
        project_id,
        project_label,
        issue_id,
        accomplishment_raw,
        actor_id,
        actor_persona_id,
        human,
        allow_bonus_duplicate,
        None,
    )
}

/// A replay with the same idempotency key and award payload returns its original
/// receipt without minting again. Conflicting payloads and duplicate non-bonus
/// issue awards without a key are rejected.
#[allow(clippy::too_many_arguments)]
pub fn award_verified_coins_with_key(
    store: &PersonaStore,
    recipient_selector: &str,
    coins: u64,
    kind: AwardKind,
    project_id: &str,
    project_label: &str,
    issue_id: Option<i64>,
    accomplishment_raw: &str,
    actor_id: &str,
    actor_persona_id: Option<&str>,
    human: bool,
    allow_bonus_duplicate: bool,
    idempotency_key: Option<&str>,
) -> Result<(PersonaAccount, i64), String> {
    if coins == 0 || coins > 10_000 {
        return Err("Coin award must be between 1 and 10000.".into());
    }
    let summary = crate::agent_text::sanitize_agent_text(accomplishment_raw)
        .replace(['\r', '\n'], " ")
        .trim()
        .chars()
        .take(MAX_ACCOMPLISHMENT_CHARS)
        .collect::<String>();
    if summary.is_empty() {
        return Err(
            "A non-empty single-line Supervisor accomplishment (--accomplishment) is required to mint coins."
                .into(),
        );
    }
    store.transaction(|| {
        let sel = recipient_selector.trim();
        // Invariant 1: Zero self-certified minting across BOTH resolved persona_id AND run_id.
        // Check actor tokens BEFORE resolving/seeding so an agent can never seed a persona for itself.
        let mut actor_tokens: Vec<&str> = Vec::new();
        if !human {
            if let Some(ap) = actor_persona_id.map(str::trim).filter(|s| !s.is_empty()) {
                actor_tokens.push(ap);
            }
            let aid = actor_id.trim();
            if !aid.is_empty() {
                actor_tokens.push(aid);
                if let Some(rest) = aid.strip_prefix("process:") {
                    for seg in rest.split(':') {
                        if seg.len() == 12 && seg.bytes().all(|b| b.is_ascii_hexdigit()) {
                            actor_tokens.push(seg);
                        }
                    }
                }
            }
            for &tok in &actor_tokens {
                if tok.eq_ignore_ascii_case(sel) {
                    return Err(
                        "self_certified_minting_forbidden: agents cannot mint coins for themselves."
                            .into(),
                    );
                }
            }
        }
        let recipient = match store.resolve(sel)? {
            Some(p) => p,
            None if valid_seedable_award_alias(sel) => {
                store.create_persona(&super::new_persona_id(), sel, actor_id)?
            }
            None => return Err(format!("Unknown persona '{recipient_selector}'.")),
        };
        if recipient.consolidated_into.is_some() {
            return Err(format!(
                "Persona '{}' is consolidated into '{}'; award the active canonical persona instead.",
                recipient.persona_id,
                recipient.consolidated_into.as_deref().unwrap_or("")
            ));
        }
        if !human {
            for tok in actor_tokens {
                if tok.eq_ignore_ascii_case(&recipient.persona_id)
                    || tok.eq_ignore_ascii_case(&recipient.display_name)
                {
                    return Err(
                        "self_certified_minting_forbidden: agents cannot mint coins for themselves."
                            .into(),
                    );
                }
                if let Some(leased) = store.resolve_active_run(tok)? {
                    if leased.persona_id.eq_ignore_ascii_case(&recipient.persona_id) {
                        return Err(
                            "self_certified_minting_forbidden: agents cannot mint coins for themselves."
                                .into(),
                        );
                    }
                }
            }
        }
        // Idempotency check: replayed `idempotency_key` returns existing receipt without double-awarding.
        let clean_idem = idempotency_key.map(str::trim).filter(|s| !s.is_empty());
        if let Some(ikey) = clean_idem {
            let meta_tag = format!("{{\"idempotency_key\":{}}}", serde_json::json!(ikey));
            let receipt = store.db.query_row(
                "SELECT e.seq, e.project_id, e.issue_id, e.amount, a.award_kind, a.summary
                 FROM persona_events e JOIN persona_accomplishments a ON a.event_seq=e.seq
                 WHERE e.persona_id=?1 AND e.payload_json=?2 LIMIT 1",
                params![recipient.persona_id, meta_tag],
                |r| Ok((r.get::<_, i64>(0)?, r.get::<_, Option<String>>(1)?,
                    r.get::<_, Option<i64>>(2)?, r.get::<_, i64>(3)?,
                    r.get::<_, String>(4)?, r.get::<_, String>(5)?)),
            ).optional().map_err(|e| e.to_string())?;
            if let Some((seq, project, issue, amount, award_kind, accomplishment)) = receipt {
                if project.as_deref() != Some(project_id) || issue != issue_id
                    || amount != coins as i64 || award_kind != kind.as_str()
                    || accomplishment != summary
                {
                    return Err("idempotency_conflict: award key already belongs to a different award.".into());
                }
                return Ok((recipient, seq));
            }
        }
        // Prevent double-minting TicketCompletion for the same (project_id, issue_id),
        // and prevent duplicate replay of identical non-bonus awards on the same issue + persona + kind.
        if !allow_bonus_duplicate {
            if let Some(iid) = issue_id {
                if kind == AwardKind::TicketCompletion {
                    let exists: i64 = store
                        .db
                        .query_row(
                            "SELECT COUNT(*) FROM persona_accomplishments
                             WHERE project_id=?1 AND issue_id=?2 AND award_kind='ticket_completion'",
                            params![project_id, iid],
                            |r| r.get(0),
                        )
                        .map_err(|e| e.to_string())?;
                    if exists > 0 {
                        return Err(format!(
                            "Ticket #{iid} already minted a TicketCompletion award in this project."
                        ));
                    }
                } else {
                    let dup: i64 = store
                        .db
                        .query_row(
                            "SELECT COUNT(*) FROM persona_accomplishments
                             WHERE project_id=?1 AND issue_id=?2 AND persona_id=?3 AND award_kind=?4 AND summary=?5",
                            params![project_id, iid, recipient.persona_id, kind.as_str(), summary],
                            |r| r.get(0),
                        )
                        .map_err(|e| e.to_string())?;
                    if dup > 0 {
                        return Err(format!(
                            "Duplicate replay blocked: persona '{}' already received this {} award on ticket #{iid}.",
                            recipient.display_name,
                            kind.as_str()
                        ));
                    }
                }
            }
        }
        let ts = now_ms();
        let next_balance = recipient.coin_balance.saturating_add(coins);
        let next_lifetime = recipient.lifetime_earned_coins.saturating_add(coins);
        let next_tickets = recipient.completed_tickets
            + u64::from(kind == AwardKind::TicketCompletion);
        let next_comm = recipient.supervisor_commendations
            + u64::from(kind == AwardKind::InvestigationOrIntegrity);
        let next_status = match &recipient.status {
            PersonaStatus::Active => "active",
            PersonaStatus::ConsolidatedInto(_) => "consolidated",
            _ if next_balance >= REENTRY_COST => "eligible",
            _ => "retired",
        };
        store
            .db
            .execute(
                "INSERT OR IGNORE INTO persona_projects(persona_id,project_id) VALUES(?1,?2)",
                params![recipient.persona_id, project_id],
            )
            .map_err(|e| e.to_string())?;
        let proj_count: i64 = store
            .db
            .query_row(
                "SELECT COUNT(*) FROM persona_projects WHERE persona_id=?1",
                [&recipient.persona_id],
                |r| r.get(0),
            )
            .map_err(|e| e.to_string())?;
        store
            .db
            .execute(
                "UPDATE personas
                 SET coin_balance=?1, lifetime_earned_coins=?2, completed_tickets=?3,
                     supervisor_commendations=?4, projects_count=?5, status=?6, updated_ms=?7
                 WHERE persona_id=?8",
                params![
                    next_balance as i64,
                    next_lifetime as i64,
                    next_tickets as i64,
                    next_comm as i64,
                    proj_count,
                    next_status,
                    ts,
                    recipient.persona_id
                ],
            )
            .map_err(|e| e.to_string())?;
        let ev_kind = match kind {
            AwardKind::InvestigationOrIntegrity => "IntegrityInvestigationAward",
            _ => "TicketCoinAward",
        };
        let meta_json = clean_idem
            .map(|ikey| format!("{{\"idempotency_key\":{}}}", serde_json::json!(ikey)));
        let seq = store.append_event(
            ev_kind,
            &recipient.persona_id,
            None,
            Some(project_id),
            issue_id,
            coins as i64,
            0,
            actor_id,
            Some(&summary),
            meta_json.as_deref(),
        )?;
        store
            .db
            .execute(
                "INSERT INTO persona_accomplishments(event_seq,persona_id,earned_by_persona_id,project_id,project_label,issue_id,award_kind,supervisor_id,summary,created_ms)
                 VALUES(?1,?2,?2,?3,?4,?5,?6,?7,?8,?9)",
                params![
                    seq,
                    recipient.persona_id,
                    project_id,
                    project_label,
                    issue_id,
                    kind.as_str(),
                    actor_id,
                    summary,
                    ts
                ],
            )
            .map_err(|e| e.to_string())?;
        let updated = store
            .get_by_id(&recipient.persona_id)?
            .ok_or_else(|| "persona disappeared".to_string())?;
        Ok((updated, seq))
    })
}

/// Voluntary transfer / gift of spendable coins with Addendum 2 proportional heat carry.
pub fn transfer_coins(
    store: &PersonaStore,
    from_selector: &str,
    to_selector: &str,
    amount: u64,
    memo: Option<&str>,
    actor_id: &str,
) -> Result<(PersonaAccount, PersonaAccount, u32), String> {
    if amount == 0 {
        return Err("Transfer amount must be positive.".into());
    }
    store.transaction(|| {
        let from = store
            .resolve(from_selector)?
            .ok_or_else(|| format!("Unknown sender persona '{from_selector}'."))?;
        let to = store
            .resolve(to_selector)?
            .ok_or_else(|| format!("Unknown recipient persona '{to_selector}'."))?;
        if from.persona_id == to.persona_id {
            return Err("Cannot transfer or gift coins to yourself.".into());
        }
        if to.consolidated_into.is_some() {
            return Err("Cannot transfer coins into a consolidated persona.".into());
        }
        if from.coin_balance < amount {
            return Err(format!(
                "Insufficient spendable balance: {} has {} coins, need {}.",
                from.display_name, from.coin_balance, amount
            ));
        }
        let delta_h = transfer_heat_carry(from.recency_heat, amount, from.coin_balance);
        let from_bal = from.coin_balance - amount;
        let from_sent = from.gifted_coins_sent.saturating_add(amount);
        let to_bal = to.coin_balance.saturating_add(amount);
        let to_recv = to.gifted_coins_received.saturating_add(amount);
        let to_heat = to.recency_heat.saturating_add(delta_h);
        let ts = now_ms();

        let from_status = match &from.status {
            PersonaStatus::Active => "active",
            PersonaStatus::ConsolidatedInto(_) => "consolidated",
            _ if from_bal >= REENTRY_COST => "eligible",
            _ => "retired",
        };
        let to_status = match &to.status {
            PersonaStatus::Active => "active",
            PersonaStatus::ConsolidatedInto(_) => "consolidated",
            _ if to_bal >= REENTRY_COST => "eligible",
            _ => "retired",
        };
        store
            .db
            .execute(
                "UPDATE personas SET coin_balance=?1, gifted_coins_sent=?2, status=?3, updated_ms=?4 WHERE persona_id=?5",
                params![from_bal as i64, from_sent as i64, from_status, ts, from.persona_id],
            )
            .map_err(|e| e.to_string())?;
        store
            .db
            .execute(
                "UPDATE personas SET coin_balance=?1, gifted_coins_received=?2, recency_heat=?3, status=?4, updated_ms=?5 WHERE persona_id=?6",
                params![to_bal as i64, to_recv as i64, to_heat as i64, to_status, ts, to.persona_id],
            )
            .map_err(|e| e.to_string())?;
        let clean_memo = memo.map(|m| {
            crate::agent_text::sanitize_agent_text(m)
                .replace(['\r', '\n'], " ")
                .chars()
                .take(160)
                .collect::<String>()
        });
        store.append_event(
            "PeerGiftTransfer",
            &from.persona_id,
            Some(&to.persona_id),
            None,
            None,
            amount as i64,
            delta_h as i64,
            actor_id,
            clean_memo.as_deref(),
            None,
        )?;
        let f_out = store.get_by_id(&from.persona_id)?.unwrap();
        let t_out = store.get_by_id(&to.persona_id)?.unwrap();
        Ok((f_out, t_out, delta_h))
    })
}

/// First-class persona consolidation (Addendum 2): permanently transitions `from` into
/// `ConsolidatedInto(to)`, transfers balance, links accomplishments preserving `earned_by_persona_id`,
/// removes `from` from future lottery draws, and merges `H_target = max(H_to, H_from)`.
pub fn consolidate_persona(
    store: &PersonaStore,
    from_selector: &str,
    into_selector: &str,
    actor_id: &str,
) -> Result<(PersonaAccount, PersonaAccount), String> {
    store.transaction(|| {
        let from = store
            .resolve(from_selector)?
            .ok_or_else(|| format!("Unknown source persona '{from_selector}'."))?;
        let to = store
            .resolve(into_selector)?
            .ok_or_else(|| format!("Unknown target persona '{into_selector}'."))?;
        if from.persona_id == to.persona_id {
            return Err("Cannot consolidate a persona into itself.".into());
        }
        if from.consolidated_into.is_some() {
            return Err(format!("Persona '{}' is already consolidated.", from.persona_id));
        }
        if to.consolidated_into.is_some() {
            return Err(format!(
                "Target persona '{}' is consolidated; consolidate into its canonical target instead.",
                to.persona_id
            ));
        }
        let ts = now_ms();
        let moved = from.coin_balance;
        let to_bal = to.coin_balance.saturating_add(moved);
        let merged_heat = consolidate_heat(from.recency_heat, to.recency_heat);
        let to_status = match &to.status {
            PersonaStatus::Active => "active",
            _ if to_bal >= REENTRY_COST => "eligible",
            _ => "retired",
        };
        store
            .db
            .execute(
                "UPDATE personas SET coin_balance=0, status='consolidated', consolidated_into=?1, updated_ms=?2 WHERE persona_id=?3",
                params![to.persona_id, ts, from.persona_id],
            )
            .map_err(|e| e.to_string())?;
        store
            .db
            .execute(
                "UPDATE personas SET coin_balance=?1, recency_heat=?2, status=?3, updated_ms=?4 WHERE persona_id=?5",
                params![to_bal as i64, merged_heat as i64, to_status, ts, to.persona_id],
            )
            .map_err(|e| e.to_string())?;
        store
            .db
            .execute(
                "UPDATE persona_accomplishments SET persona_id=?1 WHERE persona_id=?2",
                params![to.persona_id, from.persona_id],
            )
            .map_err(|e| e.to_string())?;
        store
            .db
            .execute(
                "DELETE FROM persona_active_leases WHERE persona_id=?1",
                [&from.persona_id],
            )
            .map_err(|e| e.to_string())?;
        store.append_event(
            "PersonaConsolidated",
            &from.persona_id,
            Some(&to.persona_id),
            None,
            None,
            moved as i64,
            (merged_heat as i64) - (to.recency_heat as i64),
            actor_id,
            None,
            None,
        )?;
        Ok((
            store.get_by_id(&from.persona_id)?.unwrap(),
            store.get_by_id(&to.persona_id)?.unwrap(),
        ))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn award_auto_seeds_valid_worker_alias_and_rejects_invalid_or_self() {
        let dir = tempfile::tempdir().unwrap();
        let store = PersonaStore::open(dir.path(), true).unwrap();

        // Unknown explicit persona_id or raw 12-hex process ID must NOT auto-seed.
        assert!(award_verified_coins(
            &store,
            "persona_deadbeefcafe0000",
            20,
            AwardKind::TicketCompletion,
            "proj1",
            "Backmux",
            Some(1),
            "Completed task.",
            "process:d33946cab78e",
            None,
            false,
            false,
        )
        .is_err());
        assert!(award_verified_coins(
            &store,
            "a1b2c3d4e5f6",
            20,
            AwardKind::TicketCompletion,
            "proj1",
            "Backmux",
            Some(1),
            "Completed task.",
            "process:d33946cab78e",
            None,
            false,
            false,
        )
        .is_err());

        // Self-minting attempt on an unseeded alias must be rejected without seeding.
        assert!(award_verified_coins(
            &store,
            "self_worker",
            20,
            AwardKind::TicketCompletion,
            "proj1",
            "Backmux",
            Some(1),
            "Self award.",
            "self_worker",
            None,
            false,
            false,
        )
        .is_err());
        assert!(store.resolve("self_worker").unwrap().is_none());

        // Verified Supervisor award to a valid worker alias auto-seeds and promotes to Eligible.
        let (seeded, _) = award_verified_coins(
            &store,
            "cobalt_compass",
            30,
            AwardKind::TicketCompletion,
            "proj1",
            "Backmux",
            Some(159),
            "Implemented multi-project Todo switching.",
            "process:d33946cab78e",
            None,
            false,
            false,
        )
        .expect("verified supervisor award to named worker must auto-seed");
        assert_eq!(seeded.display_name, "cobalt_compass");
        assert_eq!(seeded.coin_balance, 30);
        assert_eq!(seeded.lifetime_earned_coins, 30);
        assert_eq!(seeded.completed_tickets, 1);
        assert_eq!(seeded.status, PersonaStatus::Eligible);
    }
}
