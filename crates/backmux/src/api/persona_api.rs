//! Typed `persona.*` API handlers for persistent Agent Personas, Coin economy,
//! supervisor-chosen resurrection, macro-economy telemetry, and cross-project
//! attribution queries (`#133`, `#160`, `#186`, `#203`, `#205`).
use super::{native::Runner, Reply};
#[cfg(feature = "ai")]
use crate::personas::{
    perk_dispatch::{authenticated_caller_persona, dispatch_perk, resolve_owned_target},
    perks,
    store::PersonaStore,
    AwardKind,
};
#[cfg(feature = "ai")]
use serde_json::json;
use serde_json::Value;

#[cfg(feature = "ai")]
fn project_context_for(
    r: &Runner<'_>,
    project_arg: Option<&str>,
) -> Result<(Option<String>, String, Option<std::path::PathBuf>), Reply> {
    if let Some(sel) = project_arg.map(str::trim).filter(|s| !s.is_empty()) {
        let proj = r.resolve_project_for(Some(sel))?;
        let task_path = r.task_path_for(Some(sel))?;
        let pid = crate::api::tasks::issues::todo::auto_replicate::derive_project_id(&proj.root);
        let label = proj
            .root
            .file_name()
            .and_then(|s| s.to_str())
            .filter(|s| !s.is_empty())
            .unwrap_or("Project")
            .to_string();
        return Ok((Some(pid), label, Some(task_path)));
    }
    let cwd = r
        .config
        .caller
        .cwd
        .clone()
        .or_else(|| std::env::current_dir().ok());
    let Some(dir) = cwd else {
        return Ok((None, "Workspace".into(), None));
    };
    let Some(proj) = crate::project::Project::resolve(&dir) else {
        return Ok((None, "Workspace".into(), None));
    };
    let pid = crate::api::tasks::issues::todo::auto_replicate::derive_project_id(&proj.root);
    let label = proj
        .root
        .file_name()
        .and_then(|s| s.to_str())
        .filter(|s| !s.is_empty())
        .unwrap_or("Project")
        .to_string();
    let task_path = r.task_path().ok();
    Ok((Some(pid), label, task_path))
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
        let (proj_id_opt, proj_label, resolved_task_path) =
            project_context_for(self, x["project"].as_str())?;
        match name {
            "persona.leaderboard" => {
                let Some(store) = PersonaStore::open_readonly(store_dir).map_err(fail)? else {
                    return Ok(Reply::ok(json!({ "leaderboard": [] })));
                };
                let rows = store
                    .leaderboard(
                        x["all"].as_bool().unwrap_or(false),
                        x["active"].as_bool().unwrap_or(false),
                        x["by"].as_str() == Some("balance"),
                        x["limit"].as_u64().unwrap_or(25) as usize,
                    )
                    .map_err(fail)?;
                Ok(Reply::ok(json!({ "leaderboard": rows })))
            }
            "persona.economy" => {
                let open_bounty = resolved_task_path
                    .as_deref()
                    .and_then(|tp| crate::api::tasks::issues::todo::open_bounty_summary(tp).ok());
                let Some(store) = PersonaStore::open_readonly(store_dir).map_err(fail)? else {
                    return Ok(Reply::ok(json!({
                        "issuance": { "total_minted_coins": 0, "total_award_events": 0, "minted_last_24h": 0, "minted_last_7d": 0, "coins_per_day_7d": 0.0, "by_award_kind": {} },
                        "balances": { "circulating_supply": 0, "by_status": { "active": {"count":0,"coins":0}, "eligible": {"count":0,"coins":0}, "retired": {"count":0,"coins":0}, "consolidated": {"count":0} } },
                        "spending_and_sinks": { "total_coins_sunk": 0, "sink_to_issuance_ratio": Value::Null, "by_sink": {}, "voluntary_transfers": {"count":0,"coins_transferred":0} },
                        "prices_and_earning_opportunities": crate::personas::economy::prices_and_earning_opportunities(&[], &Default::default(), open_bounty),
                        "calibration_policy": { "historical_awards_immutable": true, "cross_unit_exchange_rate": Value::Null, "automatic_price_adjustment": false },
                    })));
                };
                Ok(Reply::ok(store.economy_report(open_bounty).map_err(fail)?))
            }
            "persona.performance" => self.todo("todo.performance", x),
            "persona.dossier" => {
                let Some(store) = PersonaStore::open_readonly(store_dir).map_err(fail)? else {
                    if x["search"].as_str().is_some_and(|s| !s.trim().is_empty()) {
                        return Ok(Reply::ok(json!({ "search_matches": [] })));
                    }
                    return Err(Reply::fail(
                        "not_found",
                        "No agent personas recorded yet.",
                        name,
                    ));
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
                let briefing =
                    crate::personas::briefing::format_welcome_briefing(&card, p.reincarnations > 0);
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
                let to = x["to"].as_str().ok_or_else(|| {
                    Reply::fail("invalid_operand", "Provide recipient persona (--to).", name)
                })?;
                let coins = x["coins"].as_u64().ok_or_else(|| {
                    Reply::fail("invalid_operand", "Provide coin amount (--coins).", name)
                })?;
                let kind =
                    AwardKind::parse(x["kind"].as_str().unwrap_or("completion")).map_err(fail)?;
                let acc = x["accomplishment"].as_str().ok_or_else(|| {
                    Reply::fail("invalid_operand", "Provide --accomplishment.", name)
                })?;
                let issue_id = x["issue_id"].as_i64();
                let bonus = x["bonus"].as_bool().unwrap_or(false) && human;
                let task_path_opt = match resolved_task_path {
                    Some(p) => Some(p),
                    None if issue_id.is_some() => Some(self.task_path_for(x["project"].as_str())?),
                    None => None,
                };
                if !human {
                    let iid = issue_id.ok_or_else(|| {
                        Reply::fail(
                            "forbidden",
                            "Only a human operator or the bound ticket supervisor (--issue <id>) may mint coin awards.",
                            name,
                        )
                    })?;
                    let tp = task_path_opt.as_ref().ok_or_else(|| {
                        Reply::fail("invalid_project", "Cannot resolve project journal.", name)
                    })?;
                    crate::api::tasks::issues::todo::verify_supervisor_award_authority(
                        tp, iid, &actor,
                    )?;
                }
                let pid = proj_id_opt.unwrap_or_else(|| "global".into());
                let (updated, seq, store_id) = {
                    let store = PersonaStore::open(store_dir, true).map_err(fail)?;
                    let caller_pid = authenticated_caller_persona(&store, &actor)
                        .map_err(fail)?
                        .map(|p| p.persona_id);
                    let (upd, s) = perks::award_verified_coins_with_key(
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
                        x["idempotency_key"].as_str(),
                    )
                    .map_err(fail)?;
                    let sid = store.local_store_id().unwrap_or_else(|_| "local".into());
                    (upd, s, sid)
                };
                if let (Some(iid), Some(ref tp)) = (issue_id, task_path_opt) {
                    let tx_key = format!("{store_id}:{seq}");
                    let _ = crate::api::tasks::issues::todo::record_award_in_todo_journal(
                        tp,
                        &tx_key,
                        iid,
                        &updated.persona_id,
                        Some(&updated.display_name),
                        coins,
                        kind.as_str(),
                        acc,
                        Some(actor_id),
                        Some(seq),
                    );
                }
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
                let to = x["to"].as_str().ok_or_else(|| {
                    Reply::fail("invalid_operand", "Provide recipient persona.", name)
                })?;
                let amount = x["amount"].as_u64().ok_or_else(|| {
                    Reply::fail("invalid_operand", "Provide transfer amount.", name)
                })?;
                let (from_p, to_p, delta_h) =
                    perks::transfer_coins(&store, &from, to, amount, x["memo"].as_str(), actor_id)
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
                let from = x["from"].as_str().ok_or_else(|| {
                    Reply::fail("invalid_operand", "Provide source persona.", name)
                })?;
                let into = x["into"].as_str().ok_or_else(|| {
                    Reply::fail("invalid_operand", "Provide target persona (--into).", name)
                })?;
                let store = PersonaStore::open(store_dir, true).map_err(fail)?;
                let (from_p, into_p) =
                    perks::consolidate_persona(&store, from, into, actor_id).map_err(fail)?;
                Ok(Reply::ok(json!({ "from": from_p, "persona": into_p })))
            }
            "persona.perk" => {
                let actor = self.participant()?;
                let human = is_persona_operator(self, &actor);
                let actor_id = actor["id"].as_str().unwrap_or("unknown").to_string();
                let store = PersonaStore::open(store_dir, true).map_err(fail)?;
                let target_p =
                    resolve_owned_target(&store, &actor, human, x["target"].as_str(), name)?;
                dispatch_perk(
                    self,
                    store,
                    target_p,
                    proj_id_opt.as_deref(),
                    &actor_id,
                    x,
                    name,
                )
            }
            "persona.reincarnate" => {
                let actor = self.participant()?;
                if !is_persona_operator(self, &actor) {
                    if let Some(iid) = x["issue_id"].as_i64() {
                        let tp = match resolved_task_path {
                            Some(p) => p,
                            None => self.task_path_for(x["project"].as_str())?,
                        };
                        crate::api::tasks::issues::todo::verify_supervisor_award_authority(
                            &tp, iid, &actor,
                        )?;
                    } else {
                        return Err(Reply::fail(
                            "forbidden",
                            "Only a human operator, launcher, or bound ticket supervisor (--issue <id>) may invoke persona.reincarnate.",
                            name,
                        ));
                    }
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
                    "selection_mode": if x["persona_id"].as_str().is_some_and(|s| !s.trim().is_empty()) {
                        "supervisor_chosen"
                    } else {
                        "weighted_lottery"
                    },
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
                let out = match x["mode"].as_str().unwrap_or("status") {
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
            _ => Err(Reply::fail(
                "unknown_method",
                "Unknown persona operation.",
                name,
            )),
        }
    }
}
