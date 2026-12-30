//! Typed persona inspection, scoped self-service, and operator governance.
use super::{native::Runner, Reply};
#[cfg(feature = "ai")]
use crate::personas::{
    perk_dispatch::{authenticated_caller_persona, resolve_owned_target},
    perks,
    store::PersonaStore,
};
#[cfg(feature = "ai")]
use serde_json::json;
use serde_json::Value;

#[cfg(feature = "ai")]
fn project_context_for(
    r: &Runner<'_>,
    project_arg: Option<&str>,
) -> Result<(Vec<String>, String, Option<std::path::PathBuf>), Reply> {
    if let Some(sel) = project_arg.map(str::trim).filter(|s| !s.is_empty()) {
        let proj = r.resolve_project_for(Some(sel))?;
        let task_path = r.task_path_for(Some(sel))?;
        let pid =
            crate::personas::resolve_project_note_ids_readonly(&proj.root, &r.config.store_dir);
        let label = proj
            .root
            .file_name()
            .and_then(|s| s.to_str())
            .filter(|s| !s.is_empty())
            .unwrap_or("Project")
            .to_string();
        return Ok((pid, label, Some(task_path)));
    }
    let cwd = r
        .config
        .caller
        .cwd
        .clone()
        .or_else(|| std::env::current_dir().ok());
    let Some(dir) = cwd else {
        return Ok((Vec::new(), "Workspace".into(), None));
    };
    let Some(proj) = crate::project::Project::resolve(&dir) else {
        return Ok((Vec::new(), "Workspace".into(), None));
    };
    let pid = crate::personas::resolve_project_note_ids_readonly(&proj.root, &r.config.store_dir);
    let label = proj
        .root
        .file_name()
        .and_then(|s| s.to_str())
        .filter(|s| !s.is_empty())
        .unwrap_or("Project")
        .to_string();
    let task_path = r.task_path().ok();
    Ok((pid, label, task_path))
}

/// True ONLY when the caller is a trusted human operator (local account, non-ACP human shell
/// without a bound persona lease, or host-authenticated operator MCP session).
#[cfg(feature = "ai")]
pub(super) fn is_persona_operator(r: &Runner<'_>, actor: &Value) -> bool {
    if r.config.caller.authenticated_peer.is_some() {
        return false;
    }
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
            "Agent personas require FEAT_AI=1.",
            name,
        ))
    }

    #[cfg(feature = "ai")]
    pub(super) fn persona(&self, name: &str, x: &Value) -> Result<Reply, Reply> {
        if matches!(
            name,
            "persona.award" | "persona.transfer" | "persona.perk" | "persona.economy"
        ) {
            return Err(Reply::fail(
                "deprecated_action",
                "This action has been retired. Use Todo reviews to record verified work.",
                name,
            ));
        }
        let store_dir = &self.config.store_dir;
        if store_dir.as_os_str().is_empty() {
            return Err(Reply::fail(
                "persona_unavailable",
                "No local Backmux store.",
                name,
            ));
        }
        let fail = |e: String| Reply::fail("persona_error", &e, name);
        let (project_note_ids, proj_label, resolved_task_path) =
            if matches!(name, "persona.dossier" | "persona.note_self") {
                project_context_for(self, x["project"].as_str())?
            } else {
                (Vec::new(), "Workspace".into(), None)
            };
        let proj_id_opt = project_note_ids.first().cloned();
        match name {
            "persona.leaderboard" => {
                let Some(store) = PersonaStore::open_readonly(store_dir).map_err(fail)? else {
                    return Ok(Reply::ok(json!({ "leaderboard": [] })));
                };
                let rows = store
                    .leaderboard(
                        x["all"].as_bool().unwrap_or(false),
                        x["active"].as_bool().unwrap_or(false),
                        x["by"].as_str() == Some("rating"),
                        x["limit"].as_u64().unwrap_or(25) as usize,
                    )
                    .map_err(fail)?;
                Ok(Reply::ok(json!({ "leaderboard": rows })))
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
                                "total_coins": p.total_coins,
                                "evaluated_tickets": p.evaluated_tickets,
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
                    .read_project_notes_for_ids(&p.persona_id, &project_note_ids)
                    .map_err(fail)?;
                let card = crate::personas::HelpPersonaCard {
                    account: p.clone(),
                    run_id: actor["process"].as_str().map(str::to_owned),
                    leaderboard_rank: 0,
                    accomplishments: accs.first().cloned().into_iter().collect(),
                    project_notes: notes.first().cloned().into_iter().collect(),
                    current_project_label: proj_id_opt.as_ref().map(|_| proj_label.clone()),
                };
                let briefing =
                    crate::personas::briefing::format_welcome_briefing(&card, p.reincarnations > 0);
                Ok(Reply::ok(json!({
                    "persona": p,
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
            "persona.set_role" | "persona.retire" | "persona.consolidate" | "persona.whammy" => {
                let actor = self.participant()?;
                if !is_persona_operator(self, &actor) {
                    return Err(Reply::fail(
                        "forbidden",
                        "Only a human operator may govern personas.",
                        name,
                    ));
                }
                let actor_id = actor["id"].as_str().unwrap_or("unknown");
                let required = |key: &str| {
                    x[key]
                        .as_str()
                        .filter(|s| !s.trim().is_empty())
                        .ok_or_else(|| {
                            Reply::fail("invalid_operand", &format!("Provide {key}."), name)
                        })
                };
                let store = PersonaStore::open(store_dir, true).map_err(fail)?;
                let persona = match name {
                    "persona.set_role" => {
                        store.honor_set_role(required("target")?, required("role")?, actor_id)
                    }
                    "persona.retire" => store.honor_retire(
                        required("target")?,
                        x["retired"].as_bool().unwrap_or(true),
                        actor_id,
                    ),
                    "persona.whammy" => {
                        store.honor_whammy(required("target")?, actor_id, required("reason")?)
                    }
                    _ => store.honor_consolidate(
                        required("from")?,
                        required("into")?,
                        x["role"].as_str(),
                        actor_id,
                    ),
                }
                .map_err(fail)?;
                Ok(Reply::ok(json!({"persona": persona})))
            }
            "persona.rename" | "persona.workspace" => {
                let actor = self.participant()?;
                let human = is_persona_operator(self, &actor);
                let store = PersonaStore::open(store_dir, true).map_err(fail)?;
                let persona =
                    resolve_owned_target(&store, &actor, human, x["target"].as_str(), name)?;
                let actor_id = actor["id"].as_str().unwrap_or(&persona.persona_id);
                if name == "persona.rename" {
                    let display_name = x["name"].as_str().ok_or_else(|| {
                        Reply::fail("invalid_operand", "Provide a display name.", name)
                    })?;
                    let renamed = perks::rename_persona(
                        &store,
                        store_dir,
                        &persona.persona_id,
                        display_name,
                        actor_id,
                    )
                    .map_err(fail)?;
                    Ok(Reply::ok(json!({"persona": renamed})))
                } else {
                    let (persona, path, created) = perks::ensure_personal_workspace(
                        &store,
                        store_dir,
                        &persona.persona_id,
                        actor_id,
                    )
                    .map_err(fail)?;
                    Ok(Reply::ok(
                        json!({"persona": persona, "workspace_dir": path.to_string_lossy(), "created": created}),
                    ))
                }
            }
            "persona.reincarnate" => {
                let actor = self.participant()?;
                if !is_persona_operator(self, &actor) {
                    if let Some(iid) = x["issue_id"].as_i64() {
                        let tp = match resolved_task_path {
                            Some(p) => p,
                            None => self.task_path_for(x["project"].as_str())?,
                        };
                        crate::api::tasks::issues::todo::verify_supervisor_return_authority(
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
                self.require_replication_authority(name)?;
                let store = PersonaStore::open(store_dir, true).map_err(fail)?;
                let out = match x["mode"].as_str().unwrap_or("status") {
                    "status" => store.sync_status().map_err(fail)?,
                    "pull" => {
                        if x["persona_sync_version"].as_u64().unwrap_or(0) < 2 {
                            return Err(Reply::fail(
                                "peer_upgrade_required",
                                "Persona synchronization requires an upgraded peer.",
                                name,
                            ));
                        }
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

#[cfg(all(test, feature = "ai"))]
#[path = "tests_persona_honor_surfaces.rs"]
mod tests;
