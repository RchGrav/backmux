//! Authenticated caller persona resolution and `persona.perk` API dispatch
//! separated from `api/persona_api.rs` so each module stays focused and < 500 lines.
use super::{perks, store::PersonaStore, PersonaAccount};
use crate::api::{native::Runner, Reply};
use serde_json::{json, Value};

/// Resolve the caller's authenticated persona strictly from the verified `Host` actor
/// (`actor["persona_id"]` or bound `actor["process"]` active lease).
pub(crate) fn authenticated_caller_persona(
    store: &PersonaStore,
    actor: &Value,
) -> Result<Option<PersonaAccount>, String> {
    if let Some(pid) = actor["persona_id"]
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        if let Some(p) = store.get_by_id(pid)? {
            return Ok(Some(p));
        }
    }
    if let Some(run_id) = actor["process"]
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        if let Some(p) = store.resolve_active_run(run_id)? {
            return Ok(Some(p));
        }
    }
    Ok(None)
}

pub(crate) fn resolve_owned_target(
    store: &PersonaStore,
    actor: &Value,
    human: bool,
    requested: Option<&str>,
    action: &str,
) -> Result<PersonaAccount, Reply> {
    let fail = |e: String| Reply::fail("persona_error", &e, action);
    if human {
        if let Some(sel) = requested.map(str::trim).filter(|s| !s.is_empty()) {
            return store.resolve(sel).map_err(fail)?.ok_or_else(|| {
                Reply::fail("not_found", &format!("Unknown persona '{sel}'."), action)
            });
        }
        return authenticated_caller_persona(store, actor)
            .map_err(fail)?
            .ok_or_else(|| Reply::fail("invalid_operand", "Specify a target persona.", action));
    }
    let caller_p = authenticated_caller_persona(store, actor)
        .map_err(fail)?
        .ok_or_else(|| {
            Reply::fail(
                "caller_unavailable",
                "Cannot verify caller persona from an active Backmux process lease.",
                action,
            )
        })?;
    if let Some(sel) = requested.map(str::trim).filter(|s| !s.is_empty()) {
        let resolved = store.resolve(sel).map_err(fail)?.ok_or_else(|| {
            Reply::fail("not_found", &format!("Unknown persona '{sel}'."), action)
        })?;
        if resolved.persona_id != caller_p.persona_id {
            return Err(Reply::fail(
                "forbidden",
                "Agents may only act on their own bound persona.",
                action,
            ));
        }
    }
    Ok(caller_p)
}

pub(crate) fn dispatch_perk(
    r: &Runner<'_>,
    store: PersonaStore,
    target_p: PersonaAccount,
    proj_id_opt: Option<&str>,
    actor_id: &str,
    x: &Value,
    name: &str,
) -> Result<Reply, Reply> {
    let store_dir = &r.config.store_dir;
    let fail = |e: String| Reply::fail("persona_error", &e, name);
    let target = &target_p.persona_id;
    match x["perk"].as_str().unwrap_or("") {
        "custom_name" => {
            let val = x["value"]
                .as_str()
                .ok_or_else(|| Reply::fail("invalid_operand", "Provide new name.", name))?;
            let p = perks::purchase_custom_name(&store, store_dir, target, val, actor_id)
                .map_err(fail)?;
            Ok(Reply::ok(json!({ "persona": p })))
        }
        "custom_color" => {
            let val = x["value"]
                .as_str()
                .ok_or_else(|| Reply::fail("invalid_operand", "Provide color.", name))?;
            let p = perks::purchase_custom_color(&store, store_dir, target, val, actor_id)
                .map_err(fail)?;
            Ok(Reply::ok(json!({ "persona": p })))
        }
        "personal_workspace" => {
            let (p, dir, purchased) =
                perks::purchase_or_get_personal_workspace(&store, store_dir, target, actor_id)
                    .map_err(fail)?;
            Ok(Reply::ok(json!({
                "persona": p,
                "workspace_dir": dir.to_string_lossy(),
                "purchased": purchased,
            })))
        }
        "preferred_ticket_claim" => {
            let target_id = target.to_string();
            let target_snap = target_p.clone();
            drop(store);
            let issue_id = x["issue_id"]
                .as_i64()
                .filter(|&n| n >= 1)
                .ok_or_else(|| Reply::fail("invalid_operand", "Provide issue_id >= 1.", name))?;
            let show = r.todo("todo.show", &json!({ "id": issue_id }))?;
            super::perks_extra::validate_claimable_ticket_snapshot(
                &show.body["data"],
                issue_id,
                &target_snap,
            )
            .map_err(|(code, msg)| Reply::fail(code, &msg, name))?;
            let (prev_p, updated_p, ev_seq) = {
                let s = PersonaStore::open(store_dir, true).map_err(fail)?;
                perks::debit_preferred_ticket_claim(&s, &target_id, proj_id_opt, issue_id, actor_id)
                    .map_err(fail)?
            };
            let assigned = match r.todo(
                "todo.update",
                &json!({
                    "id": issue_id,
                    "action": "assign",
                    "note": updated_p.display_name,
                }),
            ) {
                Ok(reply) => reply,
                Err(err) => {
                    if let Ok(s) = PersonaStore::open(store_dir, false) {
                        perks::rollback_preferred_ticket_claim(&s, &prev_p, ev_seq);
                    }
                    return Err(err);
                }
            };
            Ok(Reply::ok(json!({
                "persona": updated_p,
                "claimed_issue_id": issue_id,
                "issue": assigned.body["data"]["issue"],
            })))
        }
        "team_emblem" => {
            let team = x["team"]
                .as_str()
                .ok_or_else(|| Reply::fail("invalid_operand", "Provide team name.", name))?;
            let (p, team_rec, established) =
                perks::purchase_team_emblem(&store, target, team, x["emblem"].as_str(), actor_id)
                    .map_err(fail)?;
            Ok(Reply::ok(json!({
                "persona": p,
                "team": team_rec,
                "established": established,
            })))
        }
        "independent_project" | "scratch_creation" => {
            let perk = x["perk"].as_str().unwrap_or("");
            let slug = x["slug"]
                .as_str()
                .ok_or_else(|| Reply::fail("invalid_operand", "Provide project slug.", name))?;
            let title = x["title"]
                .as_str()
                .ok_or_else(|| Reply::fail("invalid_operand", "Provide project title.", name))?;
            let (p, dir, manifest) = perks::propose_independent_project(
                &store,
                store_dir,
                target,
                slug,
                title,
                perk == "scratch_creation",
                x["note"].as_str(),
                actor_id,
            )
            .map_err(fail)?;
            Ok(Reply::ok(json!({
                "persona": p,
                "workspace_dir": dir.to_string_lossy(),
                "manifest": manifest,
            })))
        }
        other => Err(Reply::fail(
            "invalid_operand",
            &format!("Unknown perk '{other}'."),
            name,
        )),
    }
}
