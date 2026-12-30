//! One project journal for manual issue work and supervised ACP attempts.
mod activity;
mod assets;
mod attempt_loc;
pub(crate) mod attribution;
mod attribution_family;
mod attribution_hooks;
mod attribution_queries;
pub(crate) mod auto_replicate;
mod binding;
mod binding_accounting;
mod binding_measurements;
#[cfg(test)]
mod binding_tests;
pub(crate) mod burn;
mod burn_ingest;
mod burn_rollup;
mod cluster;
mod perf_api;
mod pool;
mod queue;
mod quota_pools;
mod replay;
mod replicate;
mod replicate_apply;
#[cfg(test)]
mod replicate_tests;
mod review_lane;
pub(crate) mod routing;
mod routing_demands;
mod skills;
mod snapshot;
pub(crate) mod state_norm;
mod supervisor;
pub(crate) mod supervisor_gate;
pub(crate) mod supervisor_identity;
mod sync;
mod telemetry;
#[cfg(test)]
mod tests_attribution_edges;
#[cfg(test)]
mod tests_issue_186_and_tracks;
#[cfg(test)]
mod tests_p1_p3_and_186;
#[cfg(test)]
mod tests_p2_counter_edges;
#[cfg(test)]
mod tests_p2_p3_burn_routing;
#[cfg(test)]
mod tests_p3_routing;
#[cfg(test)]
mod tests_routing_selection;
mod tickets;
mod tracker;
mod views;
mod workflow;
pub(in crate::api::tasks) mod workspace;
use super::{failure, invalid, now, Journal, Reply, Runner, SCHEMA};
use crate::{project::Project, vault::mask::mask_json_value};
use rusqlite::{params, OptionalExtension};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
type Result<T> = std::result::Result<T, Reply>;

const TABLES: &str = "
CREATE TABLE IF NOT EXISTS todo_hosts(run INTEGER PRIMARY KEY,host TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS todo_remote(issue INTEGER NOT NULL,host TEXT NOT NULL,root TEXT NOT NULL,path TEXT NOT NULL,identity TEXT NOT NULL,status TEXT NOT NULL,PRIMARY KEY(issue,host,root));
CREATE TABLE IF NOT EXISTS todo_control(
 singleton INTEGER PRIMARY KEY CHECK(singleton=1), owner TEXT, stop INTEGER NOT NULL DEFAULT 0);
CREATE TABLE IF NOT EXISTS todo_runs(
 run INTEGER PRIMARY KEY, issue INTEGER NOT NULL REFERENCES issues(id), revision INTEGER NOT NULL,
 owner TEXT NOT NULL, role TEXT NOT NULL, agent TEXT NOT NULL, attempt INTEGER NOT NULL,
 status TEXT NOT NULL, started_ms INTEGER NOT NULL, finished_ms INTEGER, due_ms INTEGER,
 workspace TEXT, execution TEXT, session TEXT, output TEXT, prompt TEXT,
 task TEXT REFERENCES tasks(id));
CREATE TABLE IF NOT EXISTS todo_workspaces(
 path TEXT PRIMARY KEY, issue INTEGER NOT NULL REFERENCES issues(id), revision INTEGER NOT NULL,
 identity TEXT NOT NULL, status TEXT NOT NULL, changed_ms INTEGER NOT NULL, detail TEXT);
CREATE TABLE IF NOT EXISTS todo_lifecycle(
 seq INTEGER PRIMARY KEY, path TEXT NOT NULL, phase TEXT NOT NULL, started_ms INTEGER NOT NULL,
 finished_ms INTEGER, execution TEXT, status TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS todo_usage(
 run INTEGER PRIMARY KEY REFERENCES todo_runs(run), input INTEGER, output INTEGER, total INTEGER,
 used INTEGER, capacity INTEGER, limits TEXT, changed_ms INTEGER);
CREATE TABLE IF NOT EXISTS todo_requeues(run INTEGER PRIMARY KEY REFERENCES todo_runs(run), attempt INTEGER NOT NULL);
CREATE TABLE IF NOT EXISTS todo_waits(run INTEGER PRIMARY KEY REFERENCES todo_runs(run), error TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS todo_steps(
 step INTEGER PRIMARY KEY, run INTEGER NOT NULL REFERENCES todo_runs(run),
 phase TEXT NOT NULL, status TEXT NOT NULL, started_ms INTEGER NOT NULL, finished_ms INTEGER,
 execution TEXT, prompt TEXT, output TEXT);
CREATE INDEX IF NOT EXISTS step_history ON todo_steps(run,step);
CREATE TABLE IF NOT EXISTS todo_settings(singleton INTEGER PRIMARY KEY,owner TEXT, tracker TEXT);
CREATE TABLE IF NOT EXISTS todo_errors(owner TEXT PRIMARY KEY,message TEXT);
CREATE INDEX IF NOT EXISTS todo_history ON todo_runs(issue,revision,run);
CREATE UNIQUE INDEX IF NOT EXISTS one_active ON todo_runs(issue) WHERE status='running';";

const TODO_SCHEMA_VERSION: i64 = 3;

fn open(path: &Path, create: bool) -> Result<Journal> {
    let j = Journal::open(path, create)?;
    if j.is_persistent() {
        let ready: bool = j
            .db
            .query_row(
                "SELECT (SELECT user_version FROM pragma_user_version)=?1 AND EXISTS(SELECT 1 FROM sqlite_master WHERE type='trigger' AND name='trg_issue_events_origin') AND EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='todo_cluster_meta') AND EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='todo_assignee_history') AND EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='todo_attempts') AND EXISTS(SELECT 1 FROM pragma_table_info('todo_attempts') WHERE name='track') AND EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='todo_counter_state') AND EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='todo_bindings') AND EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='todo_ticket_routing') AND EXISTS(SELECT 1 FROM pragma_table_info('todo_tickets') WHERE name='supervisor_id') AND EXISTS(SELECT 1 FROM pragma_table_info('todo_sync_meta') WHERE name='project_id')",
                [TODO_SCHEMA_VERSION],
                |r| r.get(0),
            )
            .unwrap_or(false);
        if ready {
            return Ok(j);
        }
    }
    j.db.execute_batch(SCHEMA).map_err(failure)?;
    j.db.execute_batch(tickets::SCHEMA).map_err(failure)?;
    supervisor_gate::ensure_schema(&j)?;
    j.db.execute_batch(assets::SCHEMA).map_err(failure)?;
    j.db.execute_batch(TABLES).map_err(failure)?;
    j.db.execute_batch(pool::SCHEMA).map_err(failure)?;
    j.db.execute_batch(telemetry::SCHEMA).map_err(failure)?;
    binding::ensure_schema(&j)?;
    attribution::ensure_schema(&j)?;
    j.db.execute_batch(burn::SCHEMA).map_err(failure)?;
    j.db.execute_batch(routing::SCHEMA).map_err(failure)?;
    replicate::ensure_schema(&j)?;
    cluster::ensure_schema(&j)?;
    if j.is_persistent() {
        j.db.pragma_update(None, "user_version", TODO_SCHEMA_VERSION)
            .map_err(failure)?;
    }
    Ok(j)
}
fn project_for(r: &Runner<'_>, project_arg: Option<&str>) -> Result<Project> {
    if project_arg
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .is_some()
    {
        return r.resolve_project_for(project_arg);
    }
    project(r)
}
fn project(r: &Runner<'_>) -> Result<Project> {
    r.config
        .caller
        .cwd
        .clone()
        .or_else(|| std::env::current_dir().ok())
        .and_then(|p| Project::resolve(&p))
        .ok_or_else(|| invalid("Cannot identify this project."))
}
fn lock_path(db: &Path) -> PathBuf {
    db.with_extension("supervisor")
}
fn lock(db: &Path) -> Result<std::fs::File> {
    use std::os::unix::fs::OpenOptionsExt;
    let f = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(lock_path(db))
        .map_err(|_| invalid("Cannot open the supervisor lock."))?;
    f.try_lock()
        .map_err(|_| Reply::fail("todo_busy", "Another supervisor owns this project.", "todo"))?;
    Ok(f)
}
pub(in crate::api) fn verify_supervisor_award_authority(
    path: &Path,
    issue_id: i64,
    actor: &Value,
) -> Result<()> {
    let j = open(path, false)?;
    supervisor_gate::verify_supervisor_award_authority(&j, issue_id, actor)
}

#[allow(clippy::too_many_arguments)]
pub(in crate::api) fn record_award_in_todo_journal(
    path: &Path,
    tx_key: &str,
    issue_id: i64,
    persona_id: &str,
    persona_name: Option<&str>,
    coins: u64,
    award_kind: &str,
    reason: &str,
    supervisor_id: Option<&str>,
    event_seq: Option<i64>,
) -> Result<bool> {
    if !path.is_file() {
        return Ok(false);
    }
    let j = open(path, false)?;
    j.transaction(|| {
        attribution::link_coin_award_idempotent(
            &j,
            tx_key,
            issue_id,
            persona_id,
            persona_name,
            coins,
            award_kind,
            reason,
            supervisor_id,
            event_seq,
        )
    })
}

pub(in crate::api) fn open_bounty_summary(path: &Path) -> Result<(i64, i64)> {
    if !path.is_file() {
        return Ok((0, 0));
    }
    let j = open(path, false)?;
    j.db.query_row(
        "SELECT COUNT(*), COALESCE(SUM(COALESCE(t.coin_bounty, CASE lower(i.priority) WHEN 'low' THEN 5 WHEN 'high' THEN 20 WHEN 'critical' THEN 30 ELSE 10 END)), 0)
         FROM issues i JOIN todo_tickets t ON i.id = t.issue
         WHERE lower(i.state) NOT IN ('done','closed','duplicate','cancelled','canceled')",
        [],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )
    .map_err(failure)
}

/// Ensure a registered project's isolated Todo SQLite journal (`<store>/tasks/<scope>.sqlite`)
/// opens cleanly with the current Todo schema and persisted `project_id`.
pub(in crate::api) fn ensure_project_journal(store_dir: &Path, proj: &Project) -> Result<()> {
    let db_path = store_dir
        .join("tasks")
        .join(format!("{}.sqlite", proj.scope));
    let j = open(&db_path, true)?;
    let _ = auto_replicate::ensure_project_id(&j, store_dir, Some(proj))?;
    Ok(())
}

impl Runner<'_> {
    // A relay identifies the live run on its private channel. Never accept
    // actor identity or operator authority from the request payload.
    fn todo_mutation(
        &self,
        path: &Path,
        name: &str,
        x: &Value,
        relay: Option<i64>,
    ) -> Result<Value> {
        let mut args = x.clone();
        if let Some(mask) = self.masker {
            mask_json_value(&mut args, mask);
        }
        if let Some(raw_sup) = args["supervisor"].as_str().map(str::to_owned) {
            let norm = supervisor_identity::normalize_supervisor_selector(
                &self.config.store_dir,
                self.local_processes(""),
                &raw_sup,
            );
            args["supervisor"] = json!(norm);
        }
        // Registry resolution reads ticket counts, so resolve before locking a journal.
        let proj = project_for(self, x["project"].as_str()).ok();
        let j = open(path, relay.is_none())?;
        let (actor, human) = if let Some(run) = relay {
            let execution: String =
                j.db.query_row(
                    "SELECT execution FROM todo_runs WHERE run=? AND status='running'",
                    [run],
                    |r| r.get(0),
                )
                .map_err(failure)?;
            let target: Value =
                serde_json::from_str(&execution).map_err(|_| invalid("Invalid execution."))?;
            let mut worker_actor = json!({
                "id": format!("worker:{run}"),
                "kind": "process",
                "process": target["process"],
                "execution": target,
            });
            #[cfg(feature = "ai")]
            if let Some(proc_id) = target["process"].as_str() {
                if let Some(pid) = crate::personas::help_read::lookup_active_persona_id(
                    &self.config.store_dir,
                    proc_id,
                ) {
                    worker_actor["persona_id"] = json!(pid);
                }
            }
            (worker_actor, false)
        } else {
            let actor = self.participant()?;
            let human = self.issue_reviewer(&actor);
            (actor, human)
        };
        if relay.is_none() && self.operation.is_none_or(|op| op.admit_effect(name)) {
            drop(j);
            let mut res = cluster::route_todo_mutation(
                &self.config.store_dir,
                path,
                proj.as_ref(),
                name == "todo.create",
                &args,
                &actor,
                human,
            )?;
            if let Ok(j2) = open(path, false) {
                supervisor_gate::maybe_award_on_done(
                    &self.config.store_dir,
                    proj.as_ref(),
                    &j2,
                    &args,
                    &actor,
                    human,
                    &mut res,
                );
            }
            auto_replicate::notify_local_commit();
            return Ok(res);
        }
        let mut out = j.transaction(|| {
            if self.operation.is_some_and(|op| !op.admit_effect(name)) {
                return Err(Reply::fail("cancelled", "Ticket update cancelled.", name));
            }
            let out = j.write_ticket(name == "todo.create", &args, &actor, human)?;
            let _ = cluster::refresh_hash_chain(&j);
            Ok(out)
        })?;
        supervisor_gate::maybe_award_on_done(
            &self.config.store_dir,
            proj.as_ref(),
            &j,
            &args,
            &actor,
            human,
            &mut out,
        );
        auto_replicate::notify_local_commit();
        Ok(out)
    }
    fn tracker(&self, j: &Journal) -> Result<workflow::Tracker> {
        let saved: Option<String> =
            j.db.query_row(
                "SELECT tracker FROM todo_settings JOIN todo_control USING(owner)",
                [],
                |r| r.get(0),
            )
            .optional()
            .map_err(failure)?;
        if let Some(text) = saved {
            return serde_json::from_str(&text).map_err(|_| invalid("Invalid stored JSON."));
        }
        let p = project(self)?;
        Ok(workflow::load_tracker(&p.root, &workflow::cwd(self, &p)).unwrap_or_default())
    }
    pub(crate) fn todo(&self, name: &str, x: &Value) -> Result<Reply> {
        if let Ok(workspace) = std::env::var("BACKMUX_TODO_WORKSPACE") {
            return supervisor::forward(&workspace, name, x);
        }
        let action = name.strip_prefix("todo.").unwrap_or_default();
        let proj_sel = x["project"].as_str();
        let path = self.task_path_for(proj_sel)?;
        let mut data = match action {
            "list" => {
                let j = open(&path, false)?;
                let tracker = self.tracker(&j)?;
                let mut args = x.clone();
                if let Some(st) = args["state"].as_str() {
                    args["state"] = json!(state_norm::normalize_list_state(st));
                }
                if let Some(mask) = self.masker {
                    mask_json_value(&mut args, mask);
                }
                j.issue_list(&args, Some(&tracker.terminal_states))?
            }
            "asset" => open(&path, false)?.asset(x)?,
            "upload" => {
                self.participant()?;
                let j = open(&path, true)?;
                j.transaction(|| {
                    if self.operation.is_some_and(|op| !op.admit_effect(name)) {
                        return Err(Reply::fail("cancelled", "Upload cancelled.", name));
                    }
                    j.upload(x)
                })?
            }
            "create" | "update" => self.todo_mutation(&path, name, x, None)?,
            "show" => {
                let j = open(&path, false)?;
                let mut data = j.issue_show(x)?;
                j.details(x["id"].as_i64().unwrap(), &mut data)?;
                let id = x["id"].as_i64().unwrap();
                let tracker = self.tracker(&j)?;
                let state = data["issue"]["state"].as_str().unwrap().to_owned();
                data["normalized"] = j.normalized(id, &tracker)?;
                data["eligible"] = json!(tracker.routes(&j, id, &state)?);
                data
            }
            "skills" => skills::plan(self, x)?,
            "status" => {
                let j = open(&path, false)?;
                j.dashboard(x, &path, &self.tracker(&j)?)?
            }
            "runs" => open(&path, false)?.runs(x)?,
            "bind_run" => binding::handle(self, &path, x)?,
            "attribute" => perf_api::handle_attribute(self, &path, x)?,
            "performance" => perf_api::handle_performance(
                self,
                &path,
                project_for(self, proj_sel).ok().as_ref(),
                x,
            )?,
            "observe_usage" => perf_api::handle_observe_usage(self, &path, x)?,
            "burn" => {
                perf_api::handle_burn(self, &path, project_for(self, proj_sel).ok().as_ref(), x)?
            }
            "route" => {
                perf_api::handle_route(self, &path, project_for(self, proj_sel).ok().as_ref(), x)?
            }
            "replay" => replay::resolve(self, &open(&path, false)?, x)?,
            "export" => {
                let p = project_for(self, proj_sel)?;
                let j = open(&path, false)?;
                sync::export(self, &j, &p, x)?
            }
            "import" => {
                let actor = self.participant()?;
                if !self.issue_reviewer(&actor) {
                    return Err(Reply::fail(
                        "review_required",
                        "Only a local user can import project tickets.",
                        name,
                    ));
                }
                if self.operation.is_some_and(|op| !op.admit_effect(name)) {
                    return Err(Reply::fail("cancelled", "Ticket import cancelled.", name));
                }
                let p = project_for(self, proj_sel)?;
                let j = open(&path, true)?;
                sync::import(&j, &p, x)?
            }
            "sync" => {
                let p = project_for(self, proj_sel)?;
                replicate::dispatch(self, &path, &p, x)?
            }
            "master" => {
                let p = project_for(self, proj_sel)?;
                cluster::master_dispatch(self, &path, &p, x)?
            }
            "checkout" => {
                let p = project_for(self, proj_sel)?;
                cluster::checkout_dispatch(self, &path, &p, x)?
            }
            "unlock" => {
                let p = project_for(self, proj_sel)?;
                cluster::unlock_dispatch(self, &path, &p, x)?
            }
            "cluster_rpc" => {
                let p = project_for(self, proj_sel)?;
                cluster::cluster_rpc_dispatch(self, &path, &p, x)?
            }
            "preview" => {
                let p = project_for(self, proj_sel)?;
                if x["workflow"].as_str().is_some_and(|s| {
                    s != "builtin" && (!s.starts_with("WORKFLOW") || s.contains('/'))
                }) && !self.issue_reviewer(&self.participant()?)
                {
                    return Err(invalid("Use a project WORKFLOW file."));
                }
                let flow = workflow::load(&p.root, &workflow::cwd(self, &p), x)?;
                let j = open(&path, false)?;
                let id = x["id"].as_i64().unwrap();
                flow.render(&j, id, x["attempt"].as_i64().unwrap_or(0))?
            }
            "init" | "deploy" | "run" | "stop" => {
                let actor = self.participant()?;
                if !self.issue_reviewer(&actor) {
                    return Err(Reply::fail(
                        "review_required",
                        "Only a local user can control the supervisor.",
                        name,
                    ));
                }
                if self.operation.is_some_and(|op| !op.admit_effect(name)) {
                    return Err(Reply::fail(
                        "cancelled",
                        "Supervisor action cancelled.",
                        name,
                    ));
                }
                if action == "init" {
                    workflow::init(&workflow::cwd(self, &project(self)?))?
                } else if action == "deploy" {
                    skills::prepare(self, &path, x)?
                } else if action == "run" {
                    supervisor::run(self, &path, &project(self)?, &actor, x)?
                } else {
                    let j = open(&path, true)?;
                    j.transaction(|| {
                        let changed = j
                            .db
                            .execute("UPDATE todo_control SET stop=1 WHERE owner IS NOT NULL", [])
                            .map_err(failure)?;
                        if changed == 0 {
                            return Err(invalid("No supervisor is running."));
                        }
                        Ok(json!({"stop_requested":true}))
                    })?
                }
            }
            _ => return Err(invalid("Unknown todo operation.")),
        };
        if let Some(mask) = self.masker {
            mask_json_value(&mut data, mask);
        }
        Ok(Reply::ok(data))
    }
}
