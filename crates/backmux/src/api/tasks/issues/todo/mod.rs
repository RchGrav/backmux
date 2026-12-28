//! One project journal for manual issue work and supervised ACP attempts.
mod activity;
mod assets;
pub(crate) mod auto_replicate;
mod cluster;
mod pool;
mod queue;
mod replay;
mod replicate;
mod replicate_apply;
#[cfg(test)]
mod replicate_tests;
mod review_lane;
mod skills;
mod snapshot;
pub(crate) mod state_norm;
mod supervisor;
mod supervisor_gate;
mod sync;
mod telemetry;
mod tickets;
mod tracker;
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

const TODO_SCHEMA_VERSION: i64 = 1;

fn open(path: &Path, create: bool) -> Result<Journal> {
    let j = Journal::open(path, create)?;
    if j.is_persistent() {
        let ready: bool = j
            .db
            .query_row(
                "SELECT (SELECT user_version FROM pragma_user_version)=?1 AND EXISTS(SELECT 1 FROM sqlite_master WHERE type='trigger' AND name='trg_issue_events_origin') AND EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='todo_cluster_meta') AND EXISTS(SELECT 1 FROM pragma_table_info('todo_tickets') WHERE name='supervisor_id') AND EXISTS(SELECT 1 FROM pragma_table_info('todo_sync_meta') WHERE name='project_id')",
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
    replicate::ensure_schema(&j)?;
    cluster::ensure_schema(&j)?;
    if j.is_persistent() {
        j.db.pragma_update(None, "user_version", TODO_SCHEMA_VERSION)
            .map_err(failure)?;
    }
    Ok(j)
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
            (
                json!({"id":format!("worker:{run}"),"kind":"process","process":target["process"],"execution":target}),
                false,
            )
        } else {
            let actor = self.participant()?;
            let human = self.issue_reviewer(&actor);
            (actor, human)
        };
        if relay.is_none() && self.operation.is_none_or(|op| op.admit_effect(name)) {
            let proj = project(self).ok();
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
        let proj = project(self).ok();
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
        Ok(
            workflow::load_tracker(&p.root, &workflow::cwd(self, &p))
                .unwrap_or_default(),
        )
    }
    pub(in crate::api) fn todo(&self, name: &str, x: &Value) -> Result<Reply> {
        if let Ok(workspace) = std::env::var("BACKMUX_TODO_WORKSPACE") {
            return supervisor::forward(&workspace, name, x);
        }
        let action = name.strip_prefix("todo.").unwrap_or_default();
        let path = self.task_path()?;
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
            "replay" => replay::resolve(self, &open(&path, false)?, x)?,
            "export" => {
                let p = project(self)?;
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
                    return Err(Reply::fail(
                        "cancelled",
                        "Ticket import cancelled.",
                        name,
                    ));
                }
                let p = project(self)?;
                let j = open(&path, true)?;
                sync::import(&j, &p, x)?
            }
            "sync" => {
                let p = project(self)?;
                replicate::dispatch(self, &path, &p, x)?
            }
            "master" => {
                let p = project(self)?;
                cluster::master_dispatch(self, &path, &p, x)?
            }
            "checkout" => {
                let p = project(self)?;
                cluster::checkout_dispatch(self, &path, &p, x)?
            }
            "unlock" => {
                let p = project(self)?;
                cluster::unlock_dispatch(self, &path, &p, x)?
            }
            "cluster_rpc" => {
                let p = project(self)?;
                cluster::cluster_rpc_dispatch(self, &path, &p, x)?
            }
            "preview" => {
                let p = project(self)?;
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

fn page(mut rows: Vec<Value>, x: &Value, key: &str, field: &str) -> Value {
    let limit = x["limit"].as_u64().unwrap_or(25) as usize;
    let more = rows.len() > limit;
    rows.truncate(limit);
    let next = more.then(|| rows.last().unwrap()[key].clone());
    json!({(field):rows,"next":next})
}

impl Journal {
    fn runs(&self, x: &Value) -> Result<Value> {
        let mut stmt=self.db.prepare("SELECT run,issue,revision,owner,role,agent,attempt,status,started_ms,finished_ms,due_ms,workspace,execution,session,output,prompt,task FROM todo_runs WHERE run>?1 AND (?2 IS NULL OR issue=?2) ORDER BY run LIMIT ?3").map_err(failure)?;
        let rows = stmt
            .query_map(
                params![
                    x["after"].as_i64().unwrap_or(0),
                    x["id"].as_i64(),
                    x["limit"].as_i64().unwrap_or(25) + 1
                ],
                |row| {
                    let mut obj = Value::Object(Default::default());
                    for (idx, key) in [
                        "run",
                        "id",
                        "revision",
                        "supervisor",
                        "role",
                        "agent",
                        "attempt",
                        "status",
                        "started_ms",
                        "finished_ms",
                        "due_ms",
                        "workspace",
                        "execution",
                        "session",
                        "output",
                        "prompt",
                        "task",
                    ]
                    .iter()
                    .enumerate()
                    {
                        obj[*key] = match row.get_ref(idx)? {
                            rusqlite::types::ValueRef::Integer(i) => json!(i),
                            rusqlite::types::ValueRef::Text(_) if *key == "execution" => {
                                serde_json::from_str(&row.get::<_, String>(idx)?)
                                    .map_err(|_| rusqlite::Error::InvalidQuery)?
                            }
                            _ => json!(row.get::<_, Option<String>>(idx)?),
                        };
                    }
                    Ok(obj)
                },
            )
            .map_err(failure)?
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(failure)?;
        let mut rows = rows;
        let mut steps=self.db.prepare("SELECT phase,status,started_ms,finished_ms,execution,prompt,output FROM todo_steps WHERE run=? ORDER BY step").map_err(failure)?;
        for row in &mut rows {
            let events=steps.query_map([row["run"].as_i64()],|r|Ok(json!({
                "issue_id":row["id"],"issue_identifier":format!("BM-{}",row["id"]),"session_id":row["session"],
                "phase":r.get::<_,String>(0)?,"status":r.get::<_,String>(1)?,
                "started_ms":r.get::<_,i64>(2)?,"finished_ms":r.get::<_,Option<i64>>(3)?,
                "execution":serde_json::from_str::<Value>(&r.get::<_,String>(4)?).map_err(|_|rusqlite::Error::InvalidQuery)?,
                "prompt":r.get::<_,Option<String>>(5)?,"output":r.get::<_,Option<String>>(6)?
            }))).map_err(failure)?.collect::<rusqlite::Result<Vec<_>>>().map_err(failure)?;
            row["worker_host"] = self.worker_host(row["run"].as_i64().unwrap())?;
            row["issue_id"] = row["id"].clone();
            row["issue_identifier"] = json!(format!("BM-{}", row["id"]));
            row["session_id"] = row["session"].clone();
            row["steps"] = json!(events);
            row["tokens"] = self.usage(row["run"].as_i64().unwrap())?;
        }
        Ok(page(rows, x, "run", "runs"))
    }
    fn dashboard(&self, x: &Value, path: &Path, tracker: &workflow::Tracker) -> Result<Value> {
        let since = x["since_ms"].as_i64().unwrap_or_else(|| now() - 86_400_000);
        let mut counts = json!({});
        let mut stmt = self
            .db
            .prepare("SELECT state,count(*) FROM issues GROUP BY state")
            .map_err(failure)?;
        for row in stmt
            .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)))
            .map_err(failure)?
        {
            let (key, count) = row.map_err(failure)?;
            counts[key] = json!(count);
        }
        let mut q=self.db.prepare("SELECT id FROM issues i LEFT JOIN todo_tickets t ON i.id=t.issue
 WHERE CASE WHEN t.issue IS NULL THEN i.state NOT IN ('closed','duplicate','wont-fix','rejected')
 ELSE lower(trim(i.state))!='rejected' AND lower(trim(i.state)) NOT IN (SELECT value FROM json_each(?3)) END
 ORDER BY CASE priority WHEN 'critical' THEN 0 WHEN 'high' THEN 1 WHEN 'normal' THEN 2 ELSE 3 END,id LIMIT ?1 OFFSET ?2").map_err(failure)?;
        let after = x["after"].as_i64().unwrap_or(0);
        let limit = x["limit"].as_i64().unwrap_or(25);
        let mut work = vec![];
        for row in q
            .query_map(
                params![limit + 1, after, json!(tracker.terminal_states).to_string()],
                |r| r.get::<_, i64>(0),
            )
            .map_err(failure)?
        {
            let id = row.map_err(failure)?;
            let mut item = self.summary(id)?;
            let last = self.last(id, item["revision"].as_i64().unwrap())?;
            let ticket = self.ticket(id)?;
            let blocked = if ticket || item["state"] == "approved" {
                !tracker.dispatchable(self, id, item["state"].as_str().unwrap())?
            } else {
                self.blocked(id)?
            };
            let state = item["state"].as_str().unwrap();
            let eligible = tracker.routes(self, id, state)?;
            let current: bool = self
                .db
                .query_row(
                    "SELECT EXISTS(SELECT 1 FROM todo_control WHERE owner=?)",
                    [last["owner"].as_str()],
                    |r| r.get(0),
                )
                .map_err(failure)?;
            let next = match state {
                _ if ticket && current && last["status"] == "running" => "running",
                _ if eligible && current && last["status"] == "blocked" => "blocked",
                _ if eligible && current && last["due_ms"].is_number() => "retry",
                _ if eligible => "ready",
                "Backlog" => "backlog",
                "Agent Review" => "agent_review",
                "Supervisor Review" => "supervisor_review",
                "Human Review" => "review",
                "Todo" if blocked => "blocked",
                _ if ticket => "inactive",
                "proposed" => "decide",
                "verified" => "resolve",
                "deferred" => "deferred",
                "approved" | "in-progress" if blocked => "blocked",
                "approved" => "inactive",
                "in-progress" if last["due_ms"] == 0 => "queued",
                "in-progress" => last["status"].as_str().unwrap_or("manual"),
                "investigated" | "revision-requested" => "propose",
                _ => "investigate",
            };
            if state == "proposed" {
                item["proposal"] = self.latest_note(id, "propose")?;
            }
            item["eligible"] = json!(eligible);
            item["next_action"] = json!(next);
            item["last_run"] = last;
            item["blocked"] = json!(blocked);
            work.push(item);
        }
        let more = work.len() > limit as usize;
        work.truncate(limit as usize);
        let changes = if after == 0 {
            let mut q = self
                .db
                .prepare("SELECT issue,seq,action,substr(note,1,256),datetime(time_ms/1000,'unixepoch'),time_ms,state FROM issue_events WHERE time_ms>=?1 ORDER BY seq DESC LIMIT 12")
                .map_err(failure)?;
            let rows = q
                .query_map([since], |r| {
                    let raw_note = r.get::<_, String>(3)?;
                    let first = raw_note
                        .lines()
                        .map(str::trim)
                        .find(|l| !l.is_empty())
                        .unwrap_or("");
                    let mut note: String = first.chars().take(60).collect();
                    if first.chars().count() > 60 {
                        note.push('…');
                    }
                    Ok(json!({"id":r.get::<_,i64>(0)?,"seq":r.get::<_,i64>(1)?,"action":r.get::<_,String>(2)?,"note":note,"time_utc":r.get::<_,String>(4)?,"time_ms":r.get::<_,i64>(5)?,"state":r.get::<_,String>(6)?}))
                })
                .map_err(failure)?
                .collect::<rusqlite::Result<Vec<_>>>()
                .map_err(failure)?;
            rows
        } else {
            vec![]
        };
        let n: i64 = self
            .db
            .query_row(
                "SELECT count(*) FROM issue_events WHERE time_ms>=?1",
                [since],
                |r| r.get(0),
            )
            .map_err(failure)?;
        let owner: Option<String> = self
            .db
            .query_row("SELECT owner FROM todo_control", [], |r| r.get(0))
            .optional()
            .map_err(failure)?
            .flatten();
        let running: i64 = self
            .db
            .query_row(
                "SELECT count(*) FROM todo_runs WHERE status='running'",
                [],
                |r| r.get(0),
            )
            .map_err(failure)?;
        let workflow_error: Option<String> = self
            .db
            .query_row(
                "SELECT message FROM todo_errors WHERE owner=?",
                [&owner],
                |r| r.get(0),
            )
            .optional()
            .map_err(failure)?;
        let active = owner.is_some() && lock_path(path).exists() && lock(path).is_err();
        self.snapshot(
            json!({"counts":counts,"issues":work,"after":after,"next":more.then_some(after.saturating_add(limit)),
 "since_ms":since,"changes":changes,"change_count":n,
 "supervisor":{"workflow_error":workflow_error,"active":active,"id":owner,"running":running,"recovery_needed":!active&&running>0}}),
        )
    }
}
