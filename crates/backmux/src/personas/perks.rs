//! Autonomy coin perks (`custom_name`, `custom_color`, `independent_project`)
//! and managed-harness launch reincarnation hook (#133).
use super::lottery::{select_reincarnation, select_reincarnation_with_rng};
use super::store::PersonaStore;
use super::{
    new_persona_id, now_ms, PersonaAccount, PersonaStatus, PERK_CUSTOM_COLOR_COST,
    PERK_CUSTOM_NAME_COST, PERK_INDEPENDENT_PROJECT_COST, PERK_SCRATCH_CREATION_COST, REENTRY_COST,
};
use rusqlite::{params, OptionalExtension};
use serde_json::{json, Value};
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::{Path, PathBuf};

pub use super::awards::{
    award_verified_coins, award_verified_coins_with_key, consolidate_persona, transfer_coins,
};
pub use super::perks_extra::{
    debit_preferred_ticket_claim, existing_personal_workspace, finalize_persona_launch,
    is_default_harness_launch_name, personal_workspace_dir, preclaim_persona_for_launch,
    purchase_or_get_personal_workspace, purchase_team_emblem, rollback_persona_launch,
    rollback_preferred_ticket_claim, PersonaLaunchReservation,
};

fn valid_custom_alias(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 31
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
        && !matches!(
            name.to_ascii_lowercase().as_str(),
            "all" | "help" | "todo" | "agents" | "web" | "peer" | "list" | "open" | "rename"
        )
}

/// Purchase a custom decorative display name (`15` coins; preserves `persona_id` and `lifetime_earned_coins`).
pub fn purchase_custom_name(
    store: &PersonaStore,
    store_dir: &Path,
    persona_selector: &str,
    new_name: &str,
    actor_id: &str,
) -> Result<PersonaAccount, String> {
    let clean = new_name.trim();
    if !valid_custom_alias(clean) {
        return Err(format!(
            "Invalid custom name '{clean}' (use 1..31 ASCII letters, digits, '_' or '-')."
        ));
    }
    let updated = store.transaction(|| {
        let p = store
            .resolve(persona_selector)?
            .ok_or_else(|| format!("Unknown persona '{persona_selector}'."))?;
        if p.coin_balance < PERK_CUSTOM_NAME_COST {
            return Err(format!(
                "Custom name costs {} coins; '{}' has {}.",
                PERK_CUSTOM_NAME_COST, p.display_name, p.coin_balance
            ));
        }
        let taken: i64 = store
            .db
            .query_row(
                "SELECT COUNT(*) FROM personas WHERE lower(display_name)=lower(?1) AND persona_id!=?2 AND status!='consolidated'",
                params![clean, p.persona_id],
                |r| r.get(0),
            )
            .map_err(|e| e.to_string())?;
        if taken > 0 {
            return Err(format!("Display name '{clean}' is already taken."));
        }
        let next_bal = p.coin_balance - PERK_CUSTOM_NAME_COST;
        let next_status = match &p.status {
            PersonaStatus::Active => "active",
            _ if next_bal >= REENTRY_COST => "eligible",
            _ => "retired",
        };
        store
            .db
            .execute(
                "UPDATE personas SET display_name=?1, is_custom_name=1, coin_balance=?2, status=?3, updated_ms=?4 WHERE persona_id=?5",
                params![clean, next_bal as i64, next_status, now_ms(), p.persona_id],
            )
            .map_err(|e| e.to_string())?;
        store.append_event(
            "AliasChanged",
            &p.persona_id,
            None,
            None,
            None,
            -(PERK_CUSTOM_NAME_COST as i64),
            0,
            actor_id,
            Some(clean),
            None,
        )?;
        Ok(store.get_by_id(&p.persona_id)?.unwrap())
    })?;
    #[cfg(feature = "http")]
    if !store_dir.as_os_str().is_empty() {
        if let Ok(nid) = crate::peer_mesh::identity::NodeIdentity::load_or_create(store_dir) {
            let run_id: Option<String> = store
                .db
                .query_row(
                    "SELECT run_id FROM persona_active_leases WHERE persona_id=?1 LIMIT 1",
                    [&updated.persona_id],
                    |r| r.get(0),
                )
                .optional()
                .ok()
                .flatten();
            let rid = run_id.as_deref().unwrap_or(&updated.persona_id);
            let _ = crate::peer_mesh::aliases::record_alias_update(
                store_dir,
                &nid.node_id,
                rid,
                Some(&updated.persona_id),
                &updated.display_name,
            );
            crate::peer_mesh::session_pool::broadcast_alias_updated(
                &nid.node_id,
                rid,
                Some(&updated.persona_id),
                &updated.display_name,
            );
        }
    }
    Ok(updated)
}

pub fn parse_color_256(raw: &str) -> Result<u8, String> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "cyan" => Ok(51),
        "gold" => Ok(220),
        "emerald" => Ok(42),
        "coral" => Ok(209),
        "violet" => Ok(141),
        "amber" => Ok(214),
        "crimson" => Ok(197),
        "sky" => Ok(39),
        other => other.parse::<u8>().map_err(|_| {
            format!(
                "Invalid color '{other}' (use 0..255 or cyan|gold|emerald|coral|violet|amber|crimson|sky)."
            )
        }),
    }
}

/// Purchase a custom ANSI 256-color badge (`10` coins) and export `<store>/personas/colors.tsv`.
pub fn purchase_custom_color(
    store: &PersonaStore,
    store_dir: &Path,
    persona_selector: &str,
    color_raw: &str,
    actor_id: &str,
) -> Result<PersonaAccount, String> {
    let color = parse_color_256(color_raw)?;
    let updated = store.transaction(|| {
        let p = store
            .resolve(persona_selector)?
            .ok_or_else(|| format!("Unknown persona '{persona_selector}'."))?;
        if p.coin_balance < PERK_CUSTOM_COLOR_COST {
            return Err(format!(
                "Custom color costs {} coins; '{}' has {}.",
                PERK_CUSTOM_COLOR_COST, p.display_name, p.coin_balance
            ));
        }
        let next_bal = p.coin_balance - PERK_CUSTOM_COLOR_COST;
        let next_status = match &p.status {
            PersonaStatus::Active => "active",
            _ if next_bal >= REENTRY_COST => "eligible",
            _ => "retired",
        };
        store
            .db
            .execute(
                "UPDATE personas SET custom_color=?1, coin_balance=?2, status=?3, updated_ms=?4 WHERE persona_id=?5",
                params![
                    i64::from(color),
                    next_bal as i64,
                    next_status,
                    now_ms(),
                    p.persona_id
                ],
            )
            .map_err(|e| e.to_string())?;
        store.append_event(
            "PerkPurchaseDebit",
            &p.persona_id,
            None,
            None,
            None,
            -(PERK_CUSTOM_COLOR_COST as i64),
            0,
            actor_id,
            Some(&format!("custom_color:{color}")),
            None,
        )?;
        Ok(store.get_by_id(&p.persona_id)?.unwrap())
    })?;
    let _ = sync_colors_tsv(store, store_dir);
    Ok(updated)
}

fn sync_colors_tsv(store: &PersonaStore, store_dir: &Path) -> Result<(), String> {
    let mut q = store
        .db
        .prepare("SELECT persona_id, display_name, custom_color FROM personas WHERE custom_color IS NOT NULL AND status!='consolidated'")
        .map_err(|e| e.to_string())?;
    let mut body = String::new();
    let rows = q
        .query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, i64>(2)?,
            ))
        })
        .map_err(|e| e.to_string())?;
    for row in rows.flatten() {
        body.push_str(&format!("{}\t{}\t{}\n", row.0, row.1, row.2));
    }
    let path = store_dir.join("personas").join("colors.tsv");
    let mut f = OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
        .open(path)
        .map_err(|e| e.to_string())?;
    f.write_all(body.as_bytes()).map_err(|e| e.to_string())
}

/// Provision a sandboxed independent project/scratch creation (`50` or `25` coins).
#[allow(clippy::too_many_arguments)]
pub fn propose_independent_project(
    store: &PersonaStore,
    store_dir: &Path,
    persona_selector: &str,
    slug: &str,
    title: &str,
    scratch: bool,
    note: Option<&str>,
    actor_id: &str,
) -> Result<(PersonaAccount, PathBuf, Value), String> {
    let clean_slug = slug.trim();
    if clean_slug.is_empty()
        || clean_slug.len() > 48
        || !clean_slug
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
    {
        return Err("Slug must be 1..48 ASCII letters, digits, '-' or '_'.".into());
    }
    let clean_title = crate::agent_text::sanitize_agent_text(title)
        .replace(['\r', '\n'], " ")
        .trim()
        .to_string();
    if clean_title.is_empty() {
        return Err("Provide a non-empty --title for the independent project.".into());
    }
    let cost = if scratch {
        PERK_SCRATCH_CREATION_COST
    } else {
        PERK_INDEPENDENT_PROJECT_COST
    };
    let updated = store.transaction(|| {
        let p = store
            .resolve(persona_selector)?
            .ok_or_else(|| format!("Unknown persona '{persona_selector}'."))?;
        if p.coin_balance < cost {
            return Err(format!(
                "Independent {} costs {} coins; '{}' has {}.",
                if scratch {
                    "scratch creation"
                } else {
                    "project"
                },
                cost,
                p.display_name,
                p.coin_balance
            ));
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
                "UPDATE personas SET coin_balance=?1, status=?2, updated_ms=?3 WHERE persona_id=?4",
                params![next_bal as i64, next_status, now_ms(), p.persona_id],
            )
            .map_err(|e| e.to_string())?;
        store.append_event(
            "PerkPurchaseDebit",
            &p.persona_id,
            None,
            None,
            None,
            -(cost as i64),
            0,
            actor_id,
            Some(&format!("independent:{clean_slug}:{clean_title}")),
            Some(
                &json!({
                    "perk": if scratch { "scratch_creation" } else { "independent_project" }
                })
                .to_string(),
            ),
        )?;
        Ok(store.get_by_id(&p.persona_id)?.unwrap())
    })?;
    let dir = store_dir
        .join("creations")
        .join(&updated.persona_id)
        .join(clean_slug);
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(&dir)
        .map_err(|e| format!("cannot create sandbox dir: {e}"))?;
    let manifest = json!({
        "persona_id": updated.persona_id,
        "display_name": updated.display_name,
        "slug": clean_slug,
        "title": clean_title,
        "kind": if scratch { "scratch_creation" } else { "independent_project" },
        "budget_coins": cost,
        "max_turns": if scratch { 20 } else { 40 },
        "max_cpu_secs": if scratch { 300 } else { 600 },
        "allow_git_push": false,
        "allow_vault_secrets": false,
        "protected_branches": ["main", "dev"],
        "note": note,
        "created_ms": now_ms(),
    });
    let mut f = OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
        .open(dir.join("MANIFEST.json"))
        .map_err(|e| e.to_string())?;
    f.write_all(serde_json::to_string_pretty(&manifest).unwrap().as_bytes())
        .map_err(|e| e.to_string())?;
    Ok((updated, dir, manifest))
}

/// Launch-time reincarnation hook (#133 §4 + Addendum 2 Invariant A).
pub fn claim_or_reincarnate_on_launch(
    store_dir: &Path,
    run_id: &str,
    node_id: &str,
    requested_name: Option<&str>,
    harness_thread_id: Option<&str>,
    explicit_persona: Option<&str>,
    deterministic_seed: Option<u64>,
) -> Result<(PersonaAccount, bool), String> {
    claim_or_reincarnate_on_launch_with_pid(
        store_dir,
        run_id,
        node_id,
        requested_name,
        harness_thread_id,
        explicit_persona,
        None,
        deterministic_seed,
    )
}

/// Launch-time reincarnation hook recording the owning process PID for dead-PID lease reclamation.
#[allow(clippy::too_many_arguments)]
pub fn claim_or_reincarnate_on_launch_with_pid(
    store_dir: &Path,
    run_id: &str,
    node_id: &str,
    requested_name: Option<&str>,
    harness_thread_id: Option<&str>,
    explicit_persona: Option<&str>,
    pid: Option<i32>,
    deterministic_seed: Option<u64>,
) -> Result<(PersonaAccount, bool), String> {
    let store = PersonaStore::open(store_dir, true)?;
    if let Some(exp) = explicit_persona.map(str::trim).filter(|s| !s.is_empty()) {
        let (updated, reinc, _) = store.resurrect_chosen_persona(
            store_dir,
            exp,
            run_id,
            node_id,
            harness_thread_id,
            pid,
            true,
            node_id,
        )?;
        return Ok((updated, reinc));
    }
    store.transaction(|| {
        // Reclaim dead-PID / exited-record leases before inspecting thread locks or eligibility.
        let _ = store.reclaim_stale_leases(store_dir, node_id);
        if let Some(tid) = harness_thread_id.map(str::trim).filter(|s| !s.is_empty()) {
            if let Some(existing_pid) = store.lookup_lease_by_thread(tid)? {
                if let Some(acct) = store.get_by_id(&existing_pid)? {
                    store.bind_active_lease_with_pid(
                        run_id,
                        &acct.persona_id,
                        node_id,
                        Some(tid),
                        pid,
                    )?;
                    return Ok((store.get_by_id(&acct.persona_id)?.unwrap(), false));
                }
            }
        }
        let all = store.list_all()?;
        let next_seq: i64 = store
            .db
            .query_row("SELECT COALESCE(MAX(seq),0)+1 FROM persona_events", [], |r| r.get(0))
            .unwrap_or(1);
        let draw_opt = match deterministic_seed {
            Some(seed) => select_reincarnation(&all, seed, next_seq as u64),
            None => select_reincarnation_with_rng(
                &all,
                || {
                    use rand::RngCore;
                    let mut buf = [0u8; 16];
                    rand::rngs::OsRng.fill_bytes(&mut buf);
                    u128::from_le_bytes(buf)
                },
                next_seq as u64,
            ),
        };
        if let Some(draw) = draw_opt {
            let ts = now_ms();
            for p in &draw.updated_accounts {
                store
                    .db
                    .execute(
                        "UPDATE personas
                         SET coin_balance=?1, reincarnations=?2, recency_heat=?3, skip_streak=?4,
                             last_selected_seq=?5, status=?6, updated_ms=?7
                         WHERE persona_id=?8",
                        params![
                            p.coin_balance as i64,
                            p.reincarnations as i64,
                            p.recency_heat as i64,
                            p.skip_streak as i64,
                            p.last_selected_seq as i64,
                            p.status.as_db_str(),
                            ts,
                            p.persona_id
                        ],
                    )
                    .map_err(|e| e.to_string())?;
                if p.persona_id == draw.winner_persona_id {
                    store.append_event(
                        "ProjectReentryDebit",
                        &p.persona_id,
                        None,
                        None,
                        None,
                        -(REENTRY_COST as i64),
                        10,
                        node_id,
                        Some(if draw.forced_by_ceiling {
                            "skip_ceiling"
                        } else {
                            "weighted_draw"
                        }),
                        None,
                    )?;
                } else {
                    store.append_event(
                        "DrawSkipDecay",
                        &p.persona_id,
                        None,
                        None,
                        None,
                        0,
                        -5,
                        node_id,
                        None,
                        None,
                    )?;
                }
            }
            store.bind_active_lease_with_pid(
                run_id,
                &draw.winner_persona_id,
                node_id,
                harness_thread_id,
                pid,
            )?;
            let winner = store.get_by_id(&draw.winner_persona_id)?.unwrap();
            return Ok((winner, true));
        }
        let pid_str = new_persona_id();
        let dname = requested_name
            .map(str::trim)
            .filter(|s| !s.is_empty() && !super::perks_extra::is_default_harness_launch_name(s))
            .and_then(|n| {
                let taken: i64 = store
                    .db
                    .query_row(
                        "SELECT COUNT(*) FROM personas WHERE lower(display_name)=lower(?1) AND status!='consolidated'",
                        [n],
                        |r| r.get(0),
                    )
                    .unwrap_or(0);
                (taken == 0).then(|| n.to_string())
            })
            .unwrap_or_else(|| format!("agent_{}", &pid_str[3..9]));
        let created = store.create_persona(&pid_str, &dname, node_id)?;
        store.bind_active_lease_with_pid(run_id, &created.persona_id, node_id, harness_thread_id, pid)?;
        Ok((store.get_by_id(&created.persona_id)?.unwrap(), false))
    })
}
