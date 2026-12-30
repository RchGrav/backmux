//! Supervisor Review approval gate, schema migration, canonical supervisor binding,
//! subtask inheritance and structured escalation checks (#129).
use super::{failure, Journal, Reply, Result};
use rusqlite::{params, OptionalExtension};
use serde_json::Value;

pub(super) use super::supervisor_identity::{
    actor_canonical_tokens, caller_matches_assignee, caller_matches_supervisor,
};
/// Required structured fields when a bound Supervisor escalates to `Human Review`.
const REQUIRED_ESCALATION_FIELDS: &[&str] = &[
    "decision question",
    "options & risks",
    "supervisor recommendation",
    "independently verified evidence",
];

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

/// Idempotently add supervision, bounty-pool, and assignee-history schema to the Todo journal.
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
    j.db.execute_batch(
        "CREATE TABLE IF NOT EXISTS todo_assignee_history(
           id INTEGER PRIMARY KEY AUTOINCREMENT,
           issue INTEGER NOT NULL REFERENCES issues(id),
           assignee TEXT NOT NULL,
           assigned_by TEXT NOT NULL,
           ts_ms INTEGER NOT NULL
         );
         CREATE INDEX IF NOT EXISTS idx_assignee_hist_issue ON todo_assignee_history(issue, id);",
    )
    .map_err(failure)?;
    Ok(())
}

/// Persist an assignee token into `todo_assignee_history` (idempotent per issue/assignee pair).
pub(super) fn record_assignee_history(
    j: &Journal,
    issue_id: i64,
    assignee: &str,
    assigned_by: &str,
) -> Result<()> {
    let clean = assignee.trim();
    if clean.is_empty() {
        return Ok(());
    }
    let _ = j.db.execute(
        "INSERT INTO todo_assignee_history(issue,assignee,assigned_by,ts_ms)
         SELECT ?1,?2,?3,?4
         WHERE NOT EXISTS(
           SELECT 1 FROM todo_assignee_history WHERE issue=?1 AND lower(assignee)=lower(?2)
         )",
        params![issue_id, clean, assigned_by, super::now()],
    );
    Ok(())
}

/// Enforce supervisor conflict-of-interest checks and preserve assignee history on `todo assign`.
pub(super) fn enforce_assign(
    j: &Journal,
    id: i64,
    new_assignee: &str,
    actor: &Value,
    human: bool,
) -> Result<()> {
    let actor_id = actor["id"].as_str().unwrap_or("unknown");
    // Always preserve the outgoing assignee in history before any overwrite so a
    // supervisor who was previously assigned cannot reassign away and self-approve.
    if let Ok(cur) = j.summary(id) {
        if let Some(prev) = cur["assignee"]
            .as_str()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            record_assignee_history(j, id, prev, actor_id)?;
        }
    }
    let target = new_assignee.trim();
    if !target.is_empty() {
        record_assignee_history(j, id, target, actor_id)?;
    }
    if human {
        return Ok(());
    }
    let Some(sup_id) = ticket_supervisor_id(j, id)? else {
        return Ok(());
    };
    let is_supervisor = caller_matches_supervisor(&sup_id, actor);
    if !is_supervisor {
        if let Ok(cur) = j.summary(id) {
            let st = cur["state"].as_str().unwrap_or("");
            if matches!(
                st,
                "Supervisor Review" | "Human Review" | "Merging" | "Done" | "Closed"
            ) {
                return Err(Reply::fail(
                    "supervised_ticket_requires_supervisor_review",
                    &format!(
                        "Ticket #{id} is supervised by {sup_id} and currently in '{st}'; workers cannot reassign it."
                    ),
                    "todo",
                ));
            }
        }
        return Ok(());
    }
    // Bound supervisor cannot assign a supervised ticket to themselves or reassign away to wash conflict.
    if !target.is_empty()
        && (target.eq_ignore_ascii_case(&sup_id)
            || actor_canonical_tokens(actor)
                .iter()
                .any(|t| t.eq_ignore_ascii_case(target)))
    {
        return Err(Reply::fail(
            "self_approval_forbidden",
            &format!("Supervisor {sup_id} cannot assign supervised ticket #{id} to themselves."),
            "todo",
        ));
    }
    Ok(())
}

/// Verify that a non-human caller selecting a returning persona is the bound
/// supervisor of `<id>` and has no conflict of interest as an assignee/implementer.
pub(super) fn verify_supervisor_return_authority(
    j: &Journal,
    issue_id: i64,
    actor: &Value,
) -> Result<()> {
    let Some(sup_id) = ticket_supervisor_id(j, issue_id)? else {
        return Err(Reply::fail(
            "forbidden",
            &format!(
                "Ticket #{issue_id} has no bound supervisor; only a human operator may select a returning persona for it."
            ),
            "persona.reincarnate",
        ));
    };
    if !caller_matches_supervisor(&sup_id, actor) {
        return Err(Reply::fail(
            "forbidden",
            &format!(
                "Only a human operator or ticket #{issue_id}'s bound supervisor ({sup_id}) may select a returning persona."
            ),
            "persona.reincarnate",
        ));
    }
    if caller_matches_assignee(j, issue_id, actor) {
        return Err(Reply::fail(
            "supervisor_assignment_conflict",
            &format!(
                "Supervisor {sup_id} cannot select a returning persona for ticket #{issue_id} where they were an assignee or implementer."
            ),
            "persona.reincarnate",
        ));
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

/// Metadata persisted on `todo_tickets` for supervision.
#[derive(Default)]
pub(super) struct TicketMeta {
    pub supervisor_id: Option<String>,
    pub parent_issue: Option<i64>,
}

/// Return supervision metadata for a ticket.
pub(super) fn ticket_meta(j: &Journal, id: i64) -> Result<TicketMeta> {
    j.db.query_row(
        "SELECT supervisor_id, parent_issue
         FROM todo_tickets WHERE issue=?1",
        [id],
        |r| {
            Ok(TicketMeta {
                supervisor_id: r.get(0)?,
                parent_issue: r.get(1)?,
            })
        },
    )
    .optional()
    .map_err(failure)
    .map(Option::unwrap_or_default)
}

/// Inherit `supervisor_id` from an explicit `parent` or `related` ticket when not specified.
/// Non-human callers may NEVER clear OR override an inherited `supervisor_id`.
pub(super) fn resolve_inherited_supervisor(
    j: &Journal,
    explicit: Option<&str>,
    parent_issue: Option<i64>,
    related_issue: Option<i64>,
    human: bool,
) -> Result<Option<String>> {
    let inherited = if let Some(pid) = parent_issue {
        ticket_supervisor_id(j, pid)?
    } else {
        None
    }
    .or(if let Some(rid) = related_issue {
        ticket_supervisor_id(j, rid)?
    } else {
        None
    });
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
        if !human {
            if let Some(ref inh) = inherited {
                if !inh.eq_ignore_ascii_case(trimmed) {
                    return Err(Reply::fail(
                        "supervisor_override_forbidden",
                        &format!(
                            "Subtask inherits supervisor_id '{inh}' from parent/related ticket; non-human callers cannot override it to '{trimmed}'."
                        ),
                        "todo",
                    ));
                }
            }
        }
        return Ok(Some(trimmed.to_string()));
    }
    Ok(inherited)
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
            if let Ok(Some(latest)) =
                j.db.query_row(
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
#[path = "supervisor_gate_tests.rs"]
mod tests;
