//! Typed `persona.*` API handlers for persistent Agent Personas & Coin economy (#133).
#[cfg(feature = "ai")]
use crate::personas::{perks, store::PersonaStore, AwardKind, PersonaAccount};
use super::{native::Runner, Reply};
#[cfg(feature = "ai")]
use serde_json::json;
use serde_json::Value;

#[cfg(feature = "ai")]
fn current_project_id_and_label(r: &Runner<'_>) -> (Option<String>, String) {
    let cwd = r
        .config
        .caller
        .cwd
        .clone()
        .or_else(|| std::env::current_dir().ok());
    let Some(dir) = cwd else {
        return (None, "Workspace".into());
    };
    let Some(proj) = crate::project::Project::resolve(&dir) else {
        return (None, "Workspace".into());
    };
    let pid = crate::api::tasks::issues::todo::auto_replicate::derive_project_id(&proj.root);
    let label = proj
        .root
        .file_name()
        .and_then(|s| s.to_str())
        .filter(|s| !s.is_empty())
        .unwrap_or("Project")
        .to_string();
    (Some(pid), label)
}

/// True ONLY when the caller is a trusted human operator (local account, non-ACP human shell
/// without a bound persona lease, or host-authenticated operator MCP session).
#[cfg(feature = "ai")]
pub(super) fn is_persona_operator(r: &Runner<'_>, actor: &Value) -> bool {
    if actor["persona_id"]
        .as_str()
        .is_some_and(|s| !s.trim().is_empty())
    {
        return false;
    }
    if r.local_processes("").is_some_and(|s| s.agent_origin()) {
        return false;
    }
    if r.config.caller.operator {
        return actor["kind"] != "process";
    }
    if !r.config.caller.local_account {
        return false;
    }
    match actor["kind"].as_str() {
        Some("account") => true,
        Some("process") => r
            .local_processes("")
            .and_then(|source| {
                let id = actor["process"].as_str()?;
                source.read(&r.config.store_dir, id).ok()
            })
            .is_some_and(|record| !record.acp),
        _ => false,
    }
}

/// Resolve the caller's authenticated persona strictly from the verified `Host` actor
/// (`actor["persona_id"]` or bound `actor["process"]` active lease).
/// NEVER trusts `BACKMUX_PERSONA_ID` env var, session_id, or decorative display names.
#[cfg(feature = "ai")]
fn authenticated_caller_persona(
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

/// Resolve the target persona for self-scoped mutations (`persona.note_self`, `persona.perk`).
/// Non-human callers may ONLY mutate their own authenticated bound persona.
#[cfg(feature = "ai")]
fn resolve_owned_target(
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
            .ok_or_else(|| {
                Reply::fail("invalid_operand", "Specify a target persona.", action)
            });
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

impl Runner<'_> {
    #[cfg(not(feature = "ai"))]
    pub(super) fn persona(&self, name: &str, _x: &Value) -> Result<Reply, Reply> {
        Err(Reply::fail(
            "disabled",
            "Agent personas and coin economy require FEAT_AI=1.",
            name,
        ))
    }

    #[cfg(feature = "ai")]
    pub(super) fn persona(&self, name: &str, x: &Value) -> Result<Reply, Reply> {
        let store_dir = &self.config.store_dir;
        if store_dir.as_os_str().is_empty() {
            return Err(Reply::fail(
                "persona_unavailable",
                "No local Backmux store.",
                name,
            ));
        }
        let fail = |e: String| Reply::fail("persona_error", &e, name);
        let (proj_id_opt, proj_label) = current_project_id_and_label(self);
        match name {
            "persona.leaderboard" => {
                let Some(store) = PersonaStore::open_readonly(store_dir).map_err(fail)? else {
                    return Ok(Reply::ok(json!({ "leaderboard": [] })));
                };
                let all = x["all"].as_bool().unwrap_or(false);
                let active = x["active"].as_bool().unwrap_or(false);
                let by_bal = x["by"].as_str() == Some("balance");
                let limit = x["limit"].as_u64().unwrap_or(25) as usize;
                let rows = store
                    .leaderboard(all, active, by_bal, limit)
                    .map_err(fail)?;
                Ok(Reply::ok(json!({ "leaderboard": rows })))
            }
            "persona.dossier" => {
                let Some(store) = PersonaStore::open_readonly(store_dir).map_err(fail)? else {
                    if x["search"]
                        .as_str()
                        .is_some_and(|s| !s.trim().is_empty())
                    {
                        return Ok(Reply::ok(json!({ "search_matches": [] })));
                    }
                    return Err(Reply::fail("not_found", "No agent personas recorded yet.", name));
                };
                if let Some(kw) = x["search"].as_str().filter(|s| !s.trim().is_empty()) {
                    let hits = store.search_accomplishments(kw, 50).map_err(fail)?;
                    let rows: Vec<Value> = hits
                        .into_iter()
                        .map(|(p, a)| {
                            json!({
                                "persona_id": p.persona_id,
                                "display_name": p.display_name,
                                "coin_balance": p.coin_balance,
                                "lifetime_earned_coins": p.lifetime_earned_coins,
                                "project_label": a.project_label,
                                "summary": a.summary,
                                "award_kind": a.award_kind,
                                "issue_id": a.issue_id,
                            })
                        })
                        .collect();
                    return Ok(Reply::ok(json!({ "search_matches": rows })));
                }
                let actor = self.participant().unwrap_or_else(|_| json!({}));
                let p = if let Some(sel) = x["target"].as_str().filter(|s| !s.trim().is_empty()) {
                    store.resolve(sel).map_err(fail)?.ok_or_else(|| {
                        Reply::fail("not_found", &format!("Unknown persona '{sel}'."), name)
                    })?
                } else {
                    authenticated_caller_persona(&store, &actor)
                        .map_err(fail)?
                        .ok_or_else(|| {
                            Reply::fail("invalid_operand", "Specify a persona ID or name.", name)
                        })?
                };
                let accs = store.accomplishments_for(&p.persona_id, 20).map_err(fail)?;
                // Strict Comment 551 isolation: ONLY return notes matching caller's current project_id!
                let notes = store
                    .read_project_notes(&p.persona_id, proj_id_opt.as_deref())
                    .map_err(fail)?;
                let card = crate::personas::briefing::build_persona_card(
                    &store,
                    p.clone(),
                    actor["process"].as_str(),
                    proj_id_opt.as_deref(),
                    proj_id_opt.as_ref().map(|_| proj_label.as_str()),
                );
                let briefing = crate::personas::briefing::format_welcome_briefing(
                    &card,
                    p.reincarnations > 0,
                );
                Ok(Reply::ok(json!({
                    "persona": p,
                    "leaderboard_rank": card.leaderboard_rank,
                    "accomplishments": accs,
                    "project_notes": notes,
                    "current_project_id": proj_id_opt,
                    "brief": x["brief"].as_bool().unwrap_or(false),
                    "briefing": briefing,
                })))
            }
            "persona.note_self" => {
                let actor = self.participant()?;
                let human = is_persona_operator(self, &actor);
                let pid = proj_id_opt.ok_or_else(|| {
                    Reply::fail(
                        "invalid_project",
                        "Notes to Future Self must be recorded inside a project directory.",
                        name,
                    )
                })?;
                let body = x["body"]
                    .as_str()
                    .ok_or_else(|| Reply::fail("invalid_operand", "Provide note body.", name))?;
                let store = PersonaStore::open(store_dir, true).map_err(fail)?;
                let persona =
                    resolve_owned_target(&store, &actor, human, x["target"].as_str(), name)?;
                let actor_id = actor["id"].as_str().unwrap_or(&persona.persona_id);
                let note = store
                    .record_self_note(&pid, &persona.persona_id, body, actor_id)
                    .map_err(fail)?;
                Ok(Reply::ok(json!({ "note": note })))
            }
            "persona.award" => {
                let actor = self.participant()?;
                let human = is_persona_operator(self, &actor);
                let actor_id = actor["id"].as_str().unwrap_or("unknown");
                let to = x["to"]
                    .as_str()
                    .ok_or_else(|| Reply::fail("invalid_operand", "Provide recipient persona (--to).", name))?;
                let coins = x["coins"]
                    .as_u64()
                    .ok_or_else(|| Reply::fail("invalid_operand", "Provide coin amount (--coins).", name))?;
                let kind = AwardKind::parse(x["kind"].as_str().unwrap_or("completion")).map_err(fail)?;
                let acc = x["accomplishment"]
                    .as_str()
                    .ok_or_else(|| Reply::fail("invalid_operand", "Provide --accomplishment.", name))?;
                let issue_id = x["issue_id"].as_i64();
                let bonus = x["bonus"].as_bool().unwrap_or(false) && human;
                if !human {
                    let iid = issue_id.ok_or_else(|| {
                        Reply::fail(
                            "forbidden",
                            "Only a human operator or the bound ticket supervisor (--issue <id>) may mint coin awards.",
                            name,
                        )
                    })?;
                    let task_path = self.task_path()?;
                    crate::api::tasks::issues::todo::verify_supervisor_award_authority(
                        &task_path,
                        iid,
                        &actor,
                    )?;
                }
                let pid = proj_id_opt.unwrap_or_else(|| "global".into());
                let store = PersonaStore::open(store_dir, true).map_err(fail)?;
                let caller_pid = authenticated_caller_persona(&store, &actor)
                    .map_err(fail)?
                    .map(|p| p.persona_id);
                let (updated, seq) = perks::award_verified_coins(
                    &store,
                    to,
                    coins,
                    kind,
                    &pid,
                    &proj_label,
                    issue_id,
                    acc,
                    actor_id,
                    caller_pid.as_deref(),
                    human,
                    bonus,
                )
                .map_err(fail)?;
                Ok(Reply::ok(json!({ "persona": updated, "event_seq": seq })))
            }
            "persona.transfer" => {
                let actor = self.participant()?;
                let human = is_persona_operator(self, &actor);
                let actor_id = actor["id"].as_str().unwrap_or("unknown");
                let store = PersonaStore::open(store_dir, true).map_err(fail)?;
                let from = if let Some(f) = x["from"].as_str() {
                    if !human {
                        return Err(Reply::fail(
                            "forbidden",
                            "Only a human operator may specify --from on coin transfers.",
                            name,
                        ));
                    }
                    f.to_string()
                } else {
                    authenticated_caller_persona(&store, &actor)
                        .map_err(fail)?
                        .ok_or_else(|| {
                            Reply::fail(
                                "caller_unavailable",
                                "Cannot verify caller persona for transfer.",
                                name,
                            )
                        })?
                        .persona_id
                };
                let to = x["to"]
                    .as_str()
                    .ok_or_else(|| Reply::fail("invalid_operand", "Provide recipient persona.", name))?;
                let amount = x["amount"]
                    .as_u64()
                    .ok_or_else(|| Reply::fail("invalid_operand", "Provide transfer amount.", name))?;
                let (from_p, to_p, delta_h) = perks::transfer_coins(
                    &store,
                    &from,
                    to,
                    amount,
                    x["memo"].as_str(),
                    actor_id,
                )
                .map_err(fail)?;
                Ok(Reply::ok(json!({
                    "from": from_p,
                    "to": to_p,
                    "amount": amount,
                    "delta_heat": delta_h,
                })))
            }
            "persona.consolidate" => {
                let actor = self.participant()?;
                if !is_persona_operator(self, &actor) {
                    return Err(Reply::fail(
                        "forbidden",
                        "Only a human operator may consolidate personas.",
                        name,
                    ));
                }
                let actor_id = actor["id"].as_str().unwrap_or("unknown");
                let from = x["from"]
                    .as_str()
                    .ok_or_else(|| Reply::fail("invalid_operand", "Provide source persona.", name))?;
                let into = x["into"]
                    .as_str()
                    .ok_or_else(|| Reply::fail("invalid_operand", "Provide target persona (--into).", name))?;
                let store = PersonaStore::open(store_dir, true).map_err(fail)?;
                let (from_p, into_p) =
                    perks::consolidate_persona(&store, from, into, actor_id).map_err(fail)?;
                Ok(Reply::ok(json!({ "from": from_p, "persona": into_p })))
            }
            "persona.perk" => {
                let actor = self.participant()?;
                let human = is_persona_operator(self, &actor);
                let actor_id = actor["id"].as_str().unwrap_or("unknown");
                let perk = x["perk"].as_str().unwrap_or("");
                let store = PersonaStore::open(store_dir, true).map_err(fail)?;
                let target_p =
                    resolve_owned_target(&store, &actor, human, x["target"].as_str(), name)?;
                let target = &target_p.persona_id;
                match perk {
                    "custom_name" => {
                        let val = x["value"].as_str().ok_or_else(|| {
                            Reply::fail("invalid_operand", "Provide new name.", name)
                        })?;
                        let p = perks::purchase_custom_name(&store, store_dir, target, val, actor_id)
                            .map_err(fail)?;
                        Ok(Reply::ok(json!({ "persona": p })))
                    }
                    "custom_color" => {
                        let val = x["value"].as_str().ok_or_else(|| {
                            Reply::fail("invalid_operand", "Provide color.", name)
                        })?;
                        let p = perks::purchase_custom_color(&store, store_dir, target, val, actor_id)
                            .map_err(fail)?;
                        Ok(Reply::ok(json!({ "persona": p })))
                    }
                    "personal_workspace" => {
                        let (p, dir, purchased) = perks::purchase_or_get_personal_workspace(
                            &store, store_dir, target, actor_id,
                        )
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
                        // Release PersonaStore's exclusive flock before invoking `self.todo(...)`,
                        // whose `participant()` lookup opens `PersonaStore::open_readonly`.
                        drop(store);
                        let issue_id = x["issue_id"]
                            .as_i64()
                            .filter(|&n| n >= 1)
                            .ok_or_else(|| {
                                Reply::fail("invalid_operand", "Provide issue_id >= 1.", name)
                            })?;
                        let show = self.todo("todo.show", &json!({ "id": issue_id }))?;
                        crate::personas::perks_extra::validate_claimable_ticket_snapshot(
                            &show.body["data"],
                            issue_id,
                            &target_snap,
                        )
                        .map_err(|(code, msg)| Reply::fail(code, &msg, name))?;
                        let (prev_p, updated_p, ev_seq) = {
                            let s = PersonaStore::open(store_dir, true).map_err(fail)?;
                            perks::debit_preferred_ticket_claim(
                                &s,
                                &target_id,
                                proj_id_opt.as_deref(),
                                issue_id,
                                actor_id,
                            )
                            .map_err(fail)?
                        };
                        let assigned = match self.todo(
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
                        let team = x["team"].as_str().ok_or_else(|| {
                            Reply::fail("invalid_operand", "Provide team name.", name)
                        })?;
                        let (p, team_rec, established) = perks::purchase_team_emblem(
                            &store,
                            target,
                            team,
                            x["emblem"].as_str(),
                            actor_id,
                        )
                        .map_err(fail)?;
                        Ok(Reply::ok(json!({
                            "persona": p,
                            "team": team_rec,
                            "established": established,
                        })))
                    }
                    "independent_project" | "scratch_creation" => {
                        let slug = x["slug"].as_str().ok_or_else(|| {
                            Reply::fail("invalid_operand", "Provide project slug.", name)
                        })?;
                        let title = x["title"].as_str().ok_or_else(|| {
                            Reply::fail("invalid_operand", "Provide project title.", name)
                        })?;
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
            "persona.reincarnate" => {
                let actor = self.participant()?;
                if !is_persona_operator(self, &actor) {
                    return Err(Reply::fail(
                        "forbidden",
                        "Only a human operator or launcher may invoke persona.reincarnate.",
                        name,
                    ));
                }
                let run_id = x["run_id"]
                    .as_str()
                    .filter(|s| !s.is_empty())
                    .unwrap_or("cli");
                let node_id = crate::peer_mesh::identity::NodeIdentity::load_or_create(store_dir)
                    .map(|n| n.node_id)
                    .unwrap_or_else(|_| "local".into());
                let (p, reincarnated) = perks::claim_or_reincarnate_on_launch(
                    store_dir,
                    run_id,
                    &node_id,
                    x["name"].as_str(),
                    x["harness_thread_id"].as_str(),
                    x["persona_id"].as_str(),
                    x["seed"].as_u64(),
                )
                .map_err(fail)?;
                Ok(Reply::ok(json!({
                    "persona": p,
                    "reincarnated": reincarnated,
                })))
            }
            "persona.sync" => {
                let actor = self.participant()?;
                if !is_persona_operator(self, &actor) {
                    return Err(Reply::fail(
                        "forbidden",
                        "Only a human operator or authenticated peer session may invoke persona.sync.",
                        name,
                    ));
                }
                let store = PersonaStore::open(store_dir, true).map_err(fail)?;
                let mode = x["mode"].as_str().unwrap_or("status");
                let out = match mode {
                    "status" => store.sync_status().map_err(fail)?,
                    "pull" => {
                        let since = x["since_seq"].as_i64().unwrap_or(0).max(0);
                        let limit = x["limit"]
                            .as_u64()
                            .unwrap_or(u64::from(crate::personas::sync::DEFAULT_SYNC_LIMIT))
                            as u16;
                        store
                            .pull_delta(since, limit, x["exclude_origin"].as_str())
                            .map_err(fail)?
                    }
                    "apply" => store.apply_delta(x).map_err(fail)?,
                    other => {
                        return Err(Reply::fail(
                            "invalid_operand",
                            &format!("Unknown persona.sync mode '{other}'."),
                            name,
                        ))
                    }
                };
                Ok(Reply::ok(out))
            }
            _ => Err(Reply::fail("unknown_method", "Unknown persona operation.", name)),
        }
    }
}
