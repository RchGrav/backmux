//! Extended autonomy coin perks (`personal_workspace`, `preferred_ticket_claim`,
//! and `team_emblem`) (#160 / #133).
pub use super::launch_claim::{
    detect_persona_harness_launch, finalize_persona_launch, preclaim_persona_for_launch,
    rollback_persona_launch, PersonaLaunchReservation,
};
use super::store::PersonaStore;
use super::{
    now_ms, PersonaAccount, PersonaStatus, TeamRecord, PERK_CHOOSE_ASSIGNMENT_COST,
    PERK_ESTABLISH_TEAM_COST, PERK_PERSONAL_WORKSPACE_COST, PERK_TEAM_EMBLEM_COST, REENTRY_COST,
};
use rusqlite::{params, OptionalExtension};
use serde_json::{json, Value};
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::{Path, PathBuf};

/// True if `name` is empty or matches a built-in harness name (with optional `-<N>` suffix).
pub fn is_default_harness_launch_name(name: &str) -> bool {
    let trimmed = name.trim();
    if trimmed.is_empty() {
        return true;
    }
    let stem = match trimmed.rsplit_once('-') {
        Some((base, suffix))
            if !base.is_empty()
                && !suffix.is_empty()
                && suffix.bytes().all(|b| b.is_ascii_digit()) =>
        {
            base
        }
        _ => trimmed,
    };
    crate::agent_registry::find_harness(stem).is_some()
}

/// Canonical directory for a persona's persistent private workspace (`<store_dir>/workspaces/<persona_id>`).
pub fn personal_workspace_dir(store_dir: &Path, persona_id: &str) -> PathBuf {
    store_dir.join("workspaces").join(persona_id)
}

fn ensure_workspace_files(ws_dir: &Path, account: &PersonaAccount) -> Result<(), String> {
    if let Some(parent) = ws_dir.parent() {
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(parent)
            .map_err(|e| format!("cannot create workspaces root: {e}"))?;
    }
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(ws_dir)
        .map_err(|e| format!("cannot create personal workspace: {e}"))?;
    let readme = ws_dir.join("README.md");
    if !readme.exists() {
        let content = format!(
            "# Personal Workspace — {} ({})\n\nPersistent private continuity directory across reincarnations.\nKeep scratch scripts, checklists, and cross-session notes here.\n",
            account.display_name, account.persona_id
        );
        let mut f = OpenOptions::new()
            .create_new(true)
            .write(true)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
            .open(&readme)
            .map_err(|e| format!("cannot initialize workspace README.md: {e}"))?;
        f.write_all(content.as_bytes())
            .map_err(|e| format!("cannot write workspace README.md: {e}"))?;
    }
    Ok(())
}

/// Resolve an already-purchased personal workspace directory (ensuring it exists on disk if `has_personal_workspace` synced).
pub fn existing_personal_workspace(store_dir: &Path, account: &PersonaAccount) -> Option<PathBuf> {
    if store_dir.as_os_str().is_empty() {
        return None;
    }
    let ws = personal_workspace_dir(store_dir, &account.persona_id);
    if ws.is_dir() {
        return Some(ws);
    }
    if account.has_personal_workspace && ensure_workspace_files(&ws, account).is_ok() {
        return Some(ws);
    }
    None
}

/// Purchase a persistent private workspace (`20` coins) or perform an idempotent `0`-coin lookup once owned.
pub fn purchase_or_get_personal_workspace(
    store: &PersonaStore,
    store_dir: &Path,
    persona_selector: &str,
    actor_id: &str,
) -> Result<(PersonaAccount, PathBuf, bool), String> {
    let initial = store
        .resolve(persona_selector)?
        .ok_or_else(|| format!("Unknown persona '{persona_selector}'."))?;
    if initial.consolidated_into.is_some() {
        return Err("Consolidated personas cannot purchase perks.".into());
    }
    let ws_dir = personal_workspace_dir(store_dir, &initial.persona_id);
    if initial.has_personal_workspace || ws_dir.is_dir() {
        ensure_workspace_files(&ws_dir, &initial)?;
        let acct = if !initial.has_personal_workspace {
            store.transaction(|| {
                store
                    .db
                    .execute(
                        "UPDATE personas SET has_personal_workspace=1, updated_ms=?1 WHERE persona_id=?2",
                        params![now_ms(), initial.persona_id],
                    )
                    .map_err(|e| e.to_string())?;
                Ok(store.get_by_id(&initial.persona_id)?.unwrap())
            })?
        } else {
            initial
        };
        return Ok((acct, ws_dir, false));
    }

    let updated = store.transaction(|| {
        let p = store
            .resolve(persona_selector)?
            .ok_or_else(|| format!("Unknown persona '{persona_selector}'."))?;
        if p.has_personal_workspace {
            return Ok(p);
        }
        if p.coin_balance < PERK_PERSONAL_WORKSPACE_COST {
            return Err(format!(
                "Personal workspace costs {} coins; '{}' has {}.",
                PERK_PERSONAL_WORKSPACE_COST, p.display_name, p.coin_balance
            ));
        }
        let next_bal = p.coin_balance - PERK_PERSONAL_WORKSPACE_COST;
        let next_status = match &p.status {
            PersonaStatus::Active => "active",
            _ if next_bal >= REENTRY_COST => "eligible",
            _ => "retired",
        };
        store
            .db
            .execute(
                "UPDATE personas SET has_personal_workspace=1, coin_balance=?1, status=?2, updated_ms=?3 WHERE persona_id=?4",
                params![next_bal as i64, next_status, now_ms(), p.persona_id],
            )
            .map_err(|e| e.to_string())?;
        let payload = json!({ "perk": "personal_workspace" }).to_string();
        store.append_event(
            "PerkPurchaseDebit",
            &p.persona_id,
            None,
            None,
            None,
            -(PERK_PERSONAL_WORKSPACE_COST as i64),
            0,
            actor_id,
            Some("personal_workspace"),
            Some(&payload),
        )?;
        Ok(store.get_by_id(&p.persona_id)?.unwrap())
    })?;
    ensure_workspace_files(&ws_dir, &updated)?;
    Ok((updated, ws_dir, true))
}

/// Validate a `todo.show` data snapshot for `preferred_ticket_claim`: open `Todo`, unassigned
/// (or already assigned to `target_p`), and unblocked.
pub fn validate_claimable_ticket_snapshot(
    show_data: &Value,
    issue_id: i64,
    target_p: &PersonaAccount,
) -> Result<(), (&'static str, String)> {
    let issue = &show_data["issue"];
    let state = issue["state"].as_str().unwrap_or("");
    if !state.eq_ignore_ascii_case("Todo") {
        return Err((
            "invalid_state",
            format!("Ticket #{issue_id} is in state '{state}'; only open 'Todo' tickets can be claimed."),
        ));
    }
    if let Some(cur) = issue["assignee"].as_str().map(str::trim).filter(|s| !s.is_empty()) {
        if !cur.eq_ignore_ascii_case(&target_p.display_name)
            && !cur.eq_ignore_ascii_case(&target_p.persona_id)
        {
            return Err((
                "already_assigned",
                format!("Ticket #{issue_id} is already assigned to '{cur}'."),
            ));
        }
    }
    let blocked = show_data["normalized"]["blocked_by"]
        .as_array()
        .is_some_and(|arr| {
            arr.iter().any(|b| {
                let bs = b["state"].as_str().unwrap_or("");
                !matches!(
                    bs.to_ascii_lowercase().as_str(),
                    "done" | "closed" | "duplicate" | "cancelled" | "canceled" | "wont-fix"
                )
            })
        });
    if blocked {
        return Err((
            "ticket_blocked",
            format!("Ticket #{issue_id} is blocked by open dependencies and cannot be claimed yet."),
        ));
    }
    Ok(())
}

/// Debit `15` coins for `preferred_ticket_claim`.
pub fn debit_preferred_ticket_claim(
    store: &PersonaStore,
    persona_selector: &str,
    project_id: Option<&str>,
    issue_id: i64,
    actor_id: &str,
) -> Result<(PersonaAccount, PersonaAccount, i64), String> {
    store.transaction(|| {
        let prev = store
            .resolve(persona_selector)?
            .ok_or_else(|| format!("Unknown persona '{persona_selector}'."))?;
        if prev.consolidated_into.is_some() {
            return Err("Consolidated personas cannot claim tickets.".into());
        }
        if prev.coin_balance < PERK_CHOOSE_ASSIGNMENT_COST {
            return Err(format!(
                "Preferred ticket claim costs {} coins; '{}' has {}.",
                PERK_CHOOSE_ASSIGNMENT_COST, prev.display_name, prev.coin_balance
            ));
        }
        let next_bal = prev.coin_balance - PERK_CHOOSE_ASSIGNMENT_COST;
        let next_status = match &prev.status {
            PersonaStatus::Active => "active",
            _ if next_bal >= REENTRY_COST => "eligible",
            _ => "retired",
        };
        store
            .db
            .execute(
                "UPDATE personas SET coin_balance=?1, status=?2, updated_ms=?3 WHERE persona_id=?4",
                params![next_bal as i64, next_status, now_ms(), prev.persona_id],
            )
            .map_err(|e| e.to_string())?;
        let payload = json!({ "perk": "preferred_ticket_claim", "issue_id": issue_id }).to_string();
        let seq = store.append_event(
            "PerkPurchaseDebit",
            &prev.persona_id,
            None,
            project_id,
            Some(issue_id),
            -(PERK_CHOOSE_ASSIGNMENT_COST as i64),
            0,
            actor_id,
            Some(&format!("preferred_ticket_claim:#{issue_id}")),
            Some(&payload),
        )?;
        let updated = store.get_by_id(&prev.persona_id)?.unwrap();
        Ok((prev, updated, seq))
    })
}

/// Roll back a `preferred_ticket_claim` debit if the underlying Todo journal assignment fails.
pub fn rollback_preferred_ticket_claim(
    store: &PersonaStore,
    prev: &PersonaAccount,
    event_seq: i64,
) {
    let _ = store.transaction(|| {
        store
            .db
            .execute("DELETE FROM persona_events WHERE seq=?1", [event_seq])
            .map_err(|e| e.to_string())?;
        store
            .db
            .execute(
                "UPDATE personas SET coin_balance=?1, status=?2, updated_ms=?3 WHERE persona_id=?4",
                params![
                    prev.coin_balance as i64,
                    prev.status.as_db_str(),
                    prev.updated_ms,
                    prev.persona_id
                ],
            )
            .map_err(|e| e.to_string())?;
        Ok(())
    });
}

fn valid_team_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 31
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
}

/// Establish a new team (`30` coins) or join/update an existing team's emblem (`10` coins).
pub fn purchase_team_emblem(
    store: &PersonaStore,
    persona_selector: &str,
    team_raw: &str,
    emblem_raw: Option<&str>,
    actor_id: &str,
) -> Result<(PersonaAccount, TeamRecord, bool), String> {
    let clean_team = team_raw.trim();
    if !valid_team_name(clean_team) {
        return Err(format!(
            "Invalid team name '{clean_team}' (use 1..31 ASCII letters, digits, '_' or '-')."
        ));
    }
    let provided_emblem = emblem_raw
        .map(|e| {
            crate::agent_text::sanitize_agent_text(e)
                .replace(['\r', '\n', '\t'], "")
                .trim()
                .chars()
                .take(12)
                .collect::<String>()
        })
        .filter(|s| !s.is_empty());

    store.transaction(|| {
        let p = store
            .resolve(persona_selector)?
            .ok_or_else(|| format!("Unknown persona '{persona_selector}'."))?;
        if p.consolidated_into.is_some() {
            return Err("Consolidated personas cannot establish or join teams.".into());
        }
        let existing: Option<TeamRecord> = store
            .db
            .query_row(
                "SELECT team_name, emblem, founder_persona_id, created_ms, updated_ms
                 FROM persona_teams WHERE lower(team_name)=lower(?1)",
                [clean_team],
                |r| {
                    Ok(TeamRecord {
                        team_name: r.get(0)?,
                        emblem: r.get(1)?,
                        founder_persona_id: r.get(2)?,
                        created_ms: r.get(3)?,
                        updated_ms: r.get(4)?,
                    })
                },
            )
            .optional()
            .map_err(|e| e.to_string())?;

        let ts = now_ms();
        let (cost, canonical_team, emblem, established, founder_id, created_ms) = match existing {
            None => {
                let emb = provided_emblem.clone().unwrap_or_else(|| "★".into());
                (
                    PERK_ESTABLISH_TEAM_COST,
                    clean_team.to_string(),
                    emb,
                    true,
                    p.persona_id.clone(),
                    ts,
                )
            }
            Some(t) => {
                let emb = provided_emblem.clone().unwrap_or_else(|| t.emblem.clone());
                (
                    PERK_TEAM_EMBLEM_COST,
                    t.team_name,
                    emb,
                    false,
                    t.founder_persona_id,
                    t.created_ms,
                )
            }
        };

        if p.coin_balance < cost {
            return Err(format!(
                "{} team '{}' costs {} coins; '{}' has {}.",
                if established { "Establishing" } else { "Joining/updating" },
                canonical_team,
                cost,
                p.display_name,
                p.coin_balance
            ));
        }

        if established {
            store
                .db
                .execute(
                    "INSERT INTO persona_teams(team_name,emblem,founder_persona_id,created_ms,updated_ms)
                     VALUES(?1,?2,?3,?4,?4)",
                    params![canonical_team, emblem, founder_id, ts],
                )
                .map_err(|e| e.to_string())?;
        } else if provided_emblem.is_some() {
            store
                .db
                .execute(
                    "UPDATE persona_teams SET emblem=?1, updated_ms=?2 WHERE team_name=?3",
                    params![emblem, ts, canonical_team],
                )
                .map_err(|e| e.to_string())?;
        }

        let next_bal = p.coin_balance - cost;
        let next_status = match &p.status {
            PersonaStatus::Active => "active",
            _ if next_bal >= REENTRY_COST => "eligible",
            _ => "retired",
        };
        store
            .db
            .execute(
                "UPDATE personas SET team_name=?1, team_emblem=?2, coin_balance=?3, status=?4, updated_ms=?5 WHERE persona_id=?6",
                params![
                    canonical_team,
                    emblem,
                    next_bal as i64,
                    next_status,
                    ts,
                    p.persona_id
                ],
            )
            .map_err(|e| e.to_string())?;
        let payload = json!({
            "perk": "team_emblem",
            "team": canonical_team,
            "emblem": emblem,
            "founder_persona_id": founder_id,
            "established": established,
        })
        .to_string();
        store.append_event(
            "PerkPurchaseDebit",
            &p.persona_id,
            None,
            None,
            None,
            -(cost as i64),
            0,
            actor_id,
            Some(&format!("team_emblem:{canonical_team}:{emblem}")),
            Some(&payload),
        )?;
        let updated = store.get_by_id(&p.persona_id)?.unwrap();
        let team_rec = TeamRecord {
            team_name: canonical_team,
            emblem,
            founder_persona_id: founder_id,
            created_ms,
            updated_ms: ts,
        };
        Ok((updated, team_rec, established))
    })
}
