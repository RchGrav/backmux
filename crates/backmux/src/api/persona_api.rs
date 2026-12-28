//! Typed `persona.*` API handlers for persistent Agent Personas & Coin economy (#133).
#[cfg(feature = "ai")]
use crate::personas::{perks, store::PersonaStore, AwardKind};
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

#[cfg(feature = "ai")]
fn caller_persona_selector(r: &Runner<'_>, actor: &Value) -> Option<String> {
    if let Ok(env_pid) = std::env::var("BACKMUX_PERSONA_ID") {
        if !env_pid.trim().is_empty() {
            return Some(env_pid.trim().to_string());
        }
    }
    if let Some(proc_id) = actor["process"].as_str().filter(|s| !s.is_empty()) {
        return Some(proc_id.to_string());
    }
    if !r.config.session_id.is_empty() && r.config.session_id != "default" {
        return Some(r.config.session_id.clone());
    }
    actor["name"].as_str().map(str::to_string)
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
                let store = match PersonaStore::open(store_dir, false) {
                    Ok(s) => s,
                    Err(_) => return Ok(Reply::ok(json!({ "leaderboard": [] }))),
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
                let store = PersonaStore::open(store_dir, false).map_err(fail)?;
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
                let target = x["target"]
                    .as_str()
                    .map(str::to_string)
                    .or_else(|| caller_persona_selector(self, &actor))
                    .ok_or_else(|| Reply::fail("invalid_operand", "Specify a persona ID or name.", name))?;
                let p = store
                    .resolve(&target)
                    .map_err(fail)?
                    .ok_or_else(|| Reply::fail("not_found", &format!("Unknown persona '{target}'."), name))?;
                let accs = store.accomplishments_for(&p.persona_id, 20).map_err(fail)?;
                // Strict Comment 551 isolation: ONLY return notes matching caller's current project_id!
                let notes = store
                    .read_project_notes(&p.persona_id, proj_id_opt.as_deref())
                    .map_err(fail)?;
                Ok(Reply::ok(json!({
                    "persona": p,
                    "accomplishments": accs,
                    "project_notes": notes,
                    "current_project_id": proj_id_opt,
                })))
            }
            "persona.note_self" => {
                let actor = self.participant()?;
                let pid = proj_id_opt.ok_or_else(|| {
                    Reply::fail(
                        "invalid_project",
                        "Notes to Future Self must be recorded inside a project directory.",
                        name,
                    )
                })?;
                let target = x["target"]
                    .as_str()
                    .map(str::to_string)
                    .or_else(|| caller_persona_selector(self, &actor))
                    .ok_or_else(|| Reply::fail("caller_unavailable", "Cannot determine caller persona.", name))?;
                let body = x["body"]
                    .as_str()
                    .ok_or_else(|| Reply::fail("invalid_operand", "Provide note body.", name))?;
                let store = PersonaStore::open(store_dir, true).map_err(fail)?;
                let persona = store
                    .resolve(&target)
                    .map_err(fail)?
                    .ok_or_else(|| Reply::fail("not_found", &format!("Unknown persona '{target}'."), name))?;
                let actor_id = actor["id"].as_str().unwrap_or(&persona.persona_id);
                let note = store
                    .record_self_note(&pid, &persona.persona_id, body, actor_id)
                    .map_err(fail)?;
                Ok(Reply::ok(json!({ "note": note })))
            }
            "persona.award" => {
                let actor = self.participant()?;
                let human = actor["kind"] == "account" || self.config.caller.operator;
                let actor_id = actor["id"].as_str().unwrap_or("unknown");
                let actor_pid = caller_persona_selector(self, &actor);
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
                let pid = proj_id_opt.unwrap_or_else(|| "global".into());
                let store = PersonaStore::open(store_dir, true).map_err(fail)?;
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
                    actor_pid.as_deref(),
                    human,
                    bonus,
                )
                .map_err(fail)?;
                Ok(Reply::ok(json!({ "persona": updated, "event_seq": seq })))
            }
            "persona.transfer" => {
                let actor = self.participant()?;
                let human = actor["kind"] == "account" || self.config.caller.operator;
                let actor_id = actor["id"].as_str().unwrap_or("unknown");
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
                    caller_persona_selector(self, &actor).ok_or_else(|| {
                        Reply::fail("caller_unavailable", "Cannot verify caller persona for transfer.", name)
                    })?
                };
                let to = x["to"]
                    .as_str()
                    .ok_or_else(|| Reply::fail("invalid_operand", "Provide recipient persona.", name))?;
                let amount = x["amount"]
                    .as_u64()
                    .ok_or_else(|| Reply::fail("invalid_operand", "Provide transfer amount.", name))?;
                let store = PersonaStore::open(store_dir, true).map_err(fail)?;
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
                let actor_id = actor["id"].as_str().unwrap_or("unknown");
                let target = x["target"]
                    .as_str()
                    .map(str::to_string)
                    .or_else(|| caller_persona_selector(self, &actor))
                    .ok_or_else(|| Reply::fail("caller_unavailable", "Cannot determine caller persona.", name))?;
                let perk = x["perk"].as_str().unwrap_or("");
                let store = PersonaStore::open(store_dir, true).map_err(fail)?;
                match perk {
                    "custom_name" => {
                        let val = x["value"].as_str().ok_or_else(|| {
                            Reply::fail("invalid_operand", "Provide new name.", name)
                        })?;
                        let p = perks::purchase_custom_name(&store, store_dir, &target, val, actor_id)
                            .map_err(fail)?;
                        Ok(Reply::ok(json!({ "persona": p })))
                    }
                    "custom_color" => {
                        let val = x["value"].as_str().ok_or_else(|| {
                            Reply::fail("invalid_operand", "Provide color.", name)
                        })?;
                        let p = perks::purchase_custom_color(&store, store_dir, &target, val, actor_id)
                            .map_err(fail)?;
                        Ok(Reply::ok(json!({ "persona": p })))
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
                            &target,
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
            _ => Err(Reply::fail("unknown_method", "Unknown persona operation.", name)),
        }
    }
}
