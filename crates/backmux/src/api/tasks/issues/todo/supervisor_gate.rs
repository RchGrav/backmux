//! Supervisor Review approval gate, schema migration, canonical supervisor binding,
//! subtask inheritance, anti-splitting bounty pool, and structured escalation checks (#129).
use super::{failure, invalid, Journal, Reply, Result};
use rusqlite::{params, OptionalExtension};
use serde_json::Value;

/// Required structured fields when a bound Supervisor escalates to `Human Review`.
const REQUIRED_ESCALATION_FIELDS: &[&str] = &[
    "decision question",
    "options & risks",
    "supervisor recommendation",
    "independently verified evidence",
];

/// Default coin bounty by priority when no human override is stored.
pub(crate) fn default_priority_bounty(priority: &str) -> i64 {
    match priority.trim().to_ascii_lowercase().as_str() {
        "low" => 5,
        "high" => 20,
        "critical" | "urgent" => 30,
        _ => 10,
    }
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

/// Idempotently add supervision and bounty-pool columns to `todo_tickets`.
pub(super) fn ensure_schema(j: &Journal) -> Result<()> {
    for (col, ty) in [
        ("supervisor_id", "TEXT"),
        ("coin_bounty", "INTEGER"),
        ("bounty_pool_remaining", "INTEGER"),
        ("parent_issue", "INTEGER"),
    ] {
        if !has_column(j, "todo_tickets", col)? {
            j.db.execute(
                &format!("ALTER TABLE todo_tickets ADD COLUMN {col} {ty}"),
                [],
            )
            .map_err(failure)?;
        }
    }
    Ok(())
}

/// Return the bound canonical `supervisor_id` for a ticket, if any.
pub(super) fn ticket_supervisor_id(j: &Journal, id: i64) -> Result<Option<String>> {
    j.db.query_row(
        "SELECT supervisor_id FROM todo_tickets WHERE issue=?1",
        [id],
        |r| r.get::<_, Option<String>>(0),
    )
    .optional()
    .map_err(failure)
    .map(|opt| opt.flatten().filter(|s| !s.trim().is_empty()))
}

/// Metadata persisted on `todo_tickets` for supervision and coin bounties.
#[derive(Default)]
pub(super) struct TicketMeta {
    pub supervisor_id: Option<String>,
    pub coin_bounty: Option<i64>,
    pub bounty_pool_remaining: Option<i64>,
    pub parent_issue: Option<i64>,
}

/// Return supervision and bounty metadata for a ticket.
pub(super) fn ticket_meta(j: &Journal, id: i64) -> Result<TicketMeta> {
    j.db.query_row(
        "SELECT supervisor_id, coin_bounty, bounty_pool_remaining, parent_issue
         FROM todo_tickets WHERE issue=?1",
        [id],
        |r| {
            Ok(TicketMeta {
                supervisor_id: r.get(0)?,
                coin_bounty: r.get(1)?,
                bounty_pool_remaining: r.get(2)?,
                parent_issue: r.get(3)?,
            })
        },
    )
    .optional()
    .map_err(failure)
    .map(Option::unwrap_or_default)
}

/// Automatically mint verified completion coins when a ticket transitions to `Done`
/// with a non-empty `--accomplishment` summary and a resolved assignee persona.
pub(super) fn maybe_award_on_done(
    store_dir: &std::path::Path,
    project: Option<&crate::project::Project>,
    j: &Journal,
    args: &Value,
    actor: &Value,
    human: bool,
    out: &mut Value,
) {
    if store_dir.as_os_str().is_empty() || args["action"] != "state" {
        return;
    }
    let Some(acc) = args["accomplishment"].as_str().filter(|s| !s.trim().is_empty()) else {
        return;
    };
    if out["issue"]["state"].as_str() != Some("Done") {
        return;
    }
    let Some(issue_id) = out["issue"]["id"].as_i64() else {
        return;
    };
    let Some(assignee) = out["issue"]["assignee"]
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    else {
        return;
    };
    let meta = ticket_meta(j, issue_id).unwrap_or_default();
    let priority = out["issue"]["priority"].as_str().unwrap_or("normal");
    let coins = meta
        .coin_bounty
        .unwrap_or_else(|| default_priority_bounty(priority))
        .max(0) as u64;
    if coins == 0 {
        return;
    }
    let Ok(pstore) = crate::personas::store::PersonaStore::open(store_dir, true) else {
        return;
    };
    let pid = project
        .map(|p| super::auto_replicate::derive_project_id(&p.root))
        .unwrap_or_else(|| "global".into());
    let plabel = project
        .and_then(|p| p.root.file_name().and_then(|s| s.to_str()))
        .unwrap_or("Project");
    let actor_id = actor["id"].as_str().unwrap_or("unknown");
    let actor_pid = actor["persona_id"].as_str();
    if let Ok((persona, seq)) = crate::personas::awards::award_verified_coins(
        &pstore,
        assignee,
        coins,
        crate::personas::AwardKind::TicketCompletion,
        &pid,
        plabel,
        Some(issue_id),
        acc,
        actor_id,
        actor_pid,
        human,
        false,
    ) {
        out["coin_award"] = serde_json::json!({
            "persona_id": persona.persona_id,
            "display_name": persona.display_name,
            "coins": coins,
            "event_seq": seq,
        });
    }
}

/// Inherit `supervisor_id` from an explicit `parent` or `related` ticket when not specified.
pub(super) fn resolve_inherited_supervisor(
    j: &Journal,
    explicit: Option<&str>,
    parent_issue: Option<i64>,
    related_issue: Option<i64>,
    human: bool,
) -> Result<Option<String>> {
    if let Some(raw) = explicit {
        let trimmed = raw.trim();
        if trimmed.eq_ignore_ascii_case("none") || trimmed.is_empty() {
            if human {
                return Ok(None);
            }
            return Err(Reply::fail(
                "supervisor_override_forbidden",
                "Only a human operator can clear an inherited supervisor_id.",
                "todo",
            ));
        }
        return Ok(Some(trimmed.to_string()));
    }
    if let Some(pid) = parent_issue {
        if let Some(sup) = ticket_supervisor_id(j, pid)? {
            return Ok(Some(sup));
        }
    }
    if let Some(rid) = related_issue {
        if let Some(sup) = ticket_supervisor_id(j, rid)? {
            return Ok(Some(sup));
        }
    }
    Ok(None)
}

/// Compute initial `(coin_bounty, bounty_pool_remaining)` enforcing anti-splitting rules:
/// - Workers cannot set custom `--coins` on tickets they create (only human operators can).
/// - Agent-split subtasks draw from the parent's remaining bounty pool rather than inflating supply.
pub(super) fn allocate_bounty_on_create(
    j: &Journal,
    priority: &str,
    requested_coins: Option<i64>,
    parent_issue: Option<i64>,
    human: bool,
) -> Result<(i64, i64)> {
    if requested_coins.is_some() && !human {
        return Err(Reply::fail(
            "self_certified_minting_forbidden",
            "Only a human operator may override coin_bounty on ticket creation.",
            "todo",
        ));
    }
    if let Some(coins) = requested_coins {
        if !(0..=10_000).contains(&coins) {
            return Err(invalid("coin_bounty must be between 0 and 10000."));
        }
        return Ok((coins, coins));
    }
    let default_bounty = default_priority_bounty(priority);
    if !human {
        if let Some(pid) = parent_issue {
            let parent_rem: Option<i64> = j
                .db
                .query_row(
                    "SELECT COALESCE(bounty_pool_remaining, coin_bounty, 0)
                     FROM todo_tickets WHERE issue=?1",
                    [pid],
                    |r| r.get(0),
                )
                .optional()
                .map_err(failure)?;
            if let Some(rem) = parent_rem {
                let draw = default_bounty.min(rem.max(0));
                let left = (rem - draw).max(0);
                j.db.execute(
                    "UPDATE todo_tickets SET bounty_pool_remaining=?1 WHERE issue=?2",
                    params![left, pid],
                )
                .map_err(failure)?;
                return Ok((draw, draw));
            }
        }
    }
    Ok((default_bounty, default_bounty))
}

/// Extract all canonical identifier tokens associated with an actor JSON payload.
pub(super) fn actor_canonical_tokens(actor: &Value) -> Vec<String> {
    let mut out = Vec::new();
    for key in ["persona_id", "process", "run_id", "id"] {
        if let Some(s) = actor[key].as_str().map(str::trim).filter(|s| !s.is_empty()) {
            out.push(s.to_string());
            if let Some(stripped) = s.strip_prefix("process:") {
                for seg in stripped.split(':') {
                    if seg.len() == 12 && seg.bytes().all(|b| b.is_ascii_hexdigit()) {
                        out.push(seg.to_ascii_lowercase());
                    }
                }
            }
        }
    }
    out
}

fn caller_matches_supervisor(sup_id: &str, actor: &Value) -> bool {
    let sup = sup_id.trim();
    if sup.is_empty() {
        return false;
    }
    actor_canonical_tokens(actor)
        .iter()
        .any(|tok| tok.eq_ignore_ascii_case(sup))
}

fn caller_matches_assignee(j: &Journal, id: i64, actor: &Value) -> bool {
    let tokens = actor_canonical_tokens(actor);
    let actor_name = actor["name"].as_str().map(str::trim).unwrap_or("");
    if let Ok(summary) = j.summary(id) {
        if let Some(assignee) = summary["assignee"].as_str().map(str::trim) {
            if !assignee.is_empty()
                && (tokens.iter().any(|t| t.eq_ignore_ascii_case(assignee))
                    || (!actor_name.is_empty() && actor_name.eq_ignore_ascii_case(assignee)))
            {
                return true;
            }
        }
    }
    if let Ok(Some(last_impl)) = j
        .db
        .query_row(
            "SELECT agent FROM todo_runs WHERE issue=?1 AND role='implementation' ORDER BY run DESC LIMIT 1",
            [id],
            |r| r.get::<_, String>(0),
        )
        .optional()
    {
        if tokens.iter().any(|t| t.eq_ignore_ascii_case(&last_impl))
            || (!actor_name.is_empty() && actor_name.eq_ignore_ascii_case(&last_impl))
        {
            return true;
        }
    }
    false
}

fn has_structured_escalation(note: &str) -> Vec<&'static str> {
    let lower = note.to_ascii_lowercase();
    REQUIRED_ESCALATION_FIELDS
        .iter()
        .copied()
        .filter(|field| !lower.contains(field))
        .collect()
}

/// Enforce `#129` role-scoped state transitions on supervised tickets.
pub(super) fn enforce_transition(
    j: &Journal,
    id: i64,
    prev_state: &str,
    target_state: &str,
    note: &str,
    actor: &Value,
    human: bool,
) -> Result<()> {
    if human {
        return Ok(());
    }
    let Some(sup_id) = ticket_supervisor_id(j, id)? else {
        return Ok(());
    };
    let is_supervisor = caller_matches_supervisor(&sup_id, actor);
    let restricted_from_workers = matches!(
        target_state,
        "Human Review" | "Merging" | "Done" | "Closed" | "Cancelled" | "Canceled" | "Duplicate"
    );

    if !is_supervisor {
        if restricted_from_workers {
            return Err(Reply::fail(
                "supervised_ticket_requires_supervisor_review",
                &format!(
                    "Ticket #{id} is supervised by {sup_id}. Workers cannot transition directly to '{target_state}'. Hand off with: backmux todo state {id} \"Supervisor Review\""
                ),
                "todo",
            ));
        }
        return Ok(());
    }

    // Bound supervisor cannot self-approve a ticket they implemented or are assigned to.
    if matches!(target_state, "Merging" | "Done" | "Closed")
        && caller_matches_assignee(j, id, actor)
    {
        return Err(Reply::fail(
            "self_approval_forbidden",
            &format!(
                "Supervisor {sup_id} cannot self-approve ticket #{id} while also being its assignee or implementer."
            ),
            "todo",
        ));
    }

    // Supervisor escalation to Human Review requires all 4 structured fields.
    if target_state == "Human Review" {
        let mut combined = note.to_string();
        if prev_state == "Supervisor Review" && combined.trim().is_empty() {
            if let Ok(Some(latest)) = j
                .db
                .query_row(
                    "SELECT body FROM todo_comments WHERE issue=?1 ORDER BY id DESC LIMIT 1",
                    [id],
                    |r| r.get::<_, String>(0),
                )
                .optional()
            {
                combined = latest;
            }
        }
        let missing = has_structured_escalation(&combined);
        if !missing.is_empty() {
            return Err(Reply::fail(
                "escalation_context_required",
                &format!(
                    "Escalating ticket #{id} to Human Review requires structured fields ({}). Missing: {}",
                    "Decision Question, Options & Risks, Supervisor Recommendation, Independently Verified Evidence",
                    missing.join(", ")
                ),
                "todo",
            ));
        }
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::tasks::issues::todo::open;
    use serde_json::json;
    use std::path::Path;

    #[test]
    fn supervisor_gate_blocks_worker_bypass_and_self_approval_and_requires_structured_escalation() {
        let j = open(Path::new("/missing-backmux-test/sup_gate"), false).unwrap();
        let sup = json!({"id":"process:s1:aaaaaaaaaaaa","process":"aaaaaaaaaaaa","persona_id":"ag_111111111111","name":"sup_lead"});
        let worker = json!({"id":"process:s1:bbbbbbbbbbbb","process":"bbbbbbbbbbbb","persona_id":"ag_222222222222","name":"worker_one"});
        let human_actor = json!({"id":"account:501","kind":"account"});

        // Create supervised parent epic
        let epic = j
            .write_ticket(
                true,
                &json!({"title":"Parent Epic","priority":"high","supervisor":"ag_111111111111"}),
                &human_actor,
                true,
            )
            .unwrap()["issue"]["id"]
            .as_i64()
            .unwrap();

        // Worker-created subtask inherits supervisor_id and draws from parent bounty pool
        let sub = j
            .write_ticket(
                true,
                &json!({"title":"Subtask","priority":"normal","parent":epic}),
                &worker,
                false,
            )
            .unwrap()["issue"]["id"]
            .as_i64()
            .unwrap();
        assert_eq!(ticket_supervisor_id(&j, sub).unwrap().as_deref(), Some("ag_111111111111"));
        // Worker cannot override --coins on creation
        assert!(j
            .write_ticket(
                true,
                &json!({"title":"Inflated","coins":500,"parent":epic}),
                &worker,
                false
            )
            .is_err());

        // Worker can move to in-progress (normalized!) and supervisor-review
        j.write_ticket(false, &json!({"id":sub,"action":"state","state":"in-progress"}), &worker, false).unwrap();
        assert_eq!(j.summary(sub).unwrap()["state"], "In Progress");

        // Worker cannot bypass supervisor into Human Review, Merging, or Done
        for forbidden in ["Human Review", "Merging", "Done", "done"] {
            let err = j
                .write_ticket(false, &json!({"id":sub,"action":"state","state":forbidden}), &worker, false)
                .unwrap_err();
            assert_eq!(err.body["error"]["code"], "supervised_ticket_requires_supervisor_review");
        }

        // Worker -> Supervisor Review succeeds
        j.write_ticket(false, &json!({"id":sub,"action":"state","state":"supervisor_review"}), &worker, false).unwrap();
        assert_eq!(j.summary(sub).unwrap()["state"], "Supervisor Review");

        // Bound supervisor escalating without 4 structured fields is rejected
        let esc_err = j
            .write_ticket(false, &json!({"id":sub,"action":"state","state":"Human Review","note":"looks good"}), &sup, false)
            .unwrap_err();
        assert_eq!(esc_err.body["error"]["code"], "escalation_context_required");

        // Bound supervisor escalating with all 4 structured fields succeeds
        let good_note = "Decision Question: Ship v1?\nOptions & Risks: A vs B\nSupervisor Recommendation: Ship A\nIndependently Verified Evidence: 56/56 tests pass";
        j.write_ticket(false, &json!({"id":sub,"action":"state","state":"Human Review","note":good_note}), &sup, false).unwrap();
        assert_eq!(j.summary(sub).unwrap()["state"], "Human Review");

        // Bound supervisor self-approval rejected if supervisor is also assignee
        let self_t = j
            .write_ticket(true, &json!({"title":"Self Ticket","supervisor":"ag_111111111111"}), &human_actor, true)
            .unwrap()["issue"]["id"]
            .as_i64()
            .unwrap();
        j.db.execute("UPDATE issues SET assignee='ag_111111111111' WHERE id=?1", [self_t]).unwrap();
        let sa_err = j
            .write_ticket(false, &json!({"id":self_t,"action":"state","state":"Done"}), &sup, false)
            .unwrap_err();
        assert_eq!(sa_err.body["error"]["code"], "self_approval_forbidden");

        // Human operator override always succeeds
        j.write_ticket(false, &json!({"id":self_t,"action":"state","state":"Done"}), &human_actor, true).unwrap();
        assert_eq!(j.summary(self_t).unwrap()["state"], "Done");
    }
}
