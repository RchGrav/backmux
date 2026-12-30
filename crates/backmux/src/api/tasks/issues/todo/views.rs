//! Read-only dashboard and run-history views over the Todo SQLite journal.
use super::{failure, lock, lock_path, now, workflow, Journal, Result};
use rusqlite::{params, OptionalExtension};
use serde_json::{json, Value};
use std::path::Path;

fn page(mut rows: Vec<Value>, x: &Value, key: &str, field: &str) -> Value {
    let limit = x["limit"].as_u64().unwrap_or(25) as usize;
    let more = rows.len() > limit;
    rows.truncate(limit);
    let next = more.then(|| rows.last().unwrap()[key].clone());
    json!({(field):rows,"next":next})
}

impl Journal {
    pub(super) fn runs(&self, x: &Value) -> Result<Value> {
        let mut stmt = self
            .db
            .prepare("SELECT run,issue,revision,owner,role,agent,attempt,status,started_ms,finished_ms,due_ms,workspace,execution,session,output,prompt,task FROM todo_runs WHERE run>?1 AND (?2 IS NULL OR issue=?2) ORDER BY run LIMIT ?3")
            .map_err(failure)?;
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
        let mut steps = self
            .db
            .prepare("SELECT phase,status,started_ms,finished_ms,execution,prompt,output FROM todo_steps WHERE run=? ORDER BY step")
            .map_err(failure)?;
        for row in &mut rows {
            let events = steps
                .query_map([row["run"].as_i64()], |r| {
                    Ok(json!({
                        "issue_id":row["id"],"issue_identifier":format!("BM-{}",row["id"]),"session_id":row["session"],
                        "phase":r.get::<_,String>(0)?,"status":r.get::<_,String>(1)?,
                        "started_ms":r.get::<_,i64>(2)?,"finished_ms":r.get::<_,Option<i64>>(3)?,
                        "execution":serde_json::from_str::<Value>(&r.get::<_,String>(4)?).map_err(|_|rusqlite::Error::InvalidQuery)?,
                        "prompt":r.get::<_,Option<String>>(5)?,"output":r.get::<_,Option<String>>(6)?
                    }))
                })
                .map_err(failure)?
                .collect::<rusqlite::Result<Vec<_>>>()
                .map_err(failure)?;
            row["worker_host"] = self.worker_host(row["run"].as_i64().unwrap())?;
            row["issue_id"] = row["id"].clone();
            row["issue_identifier"] = json!(format!("BM-{}", row["id"]));
            row["session_id"] = row["session"].clone();
            row["steps"] = json!(events);
            let run_num = row["run"].as_i64().unwrap();
            row["tokens"] = self.usage(run_num)?;
            row["binding"] = super::binding::details(self, run_num)?;
            if let Ok(Some((
                pid,
                prov,
                rmod,
                mver,
                eff,
                fam,
                comp,
                rat,
                esc,
                ov,
            ))) = self
                .db
                .query_row(
                    "SELECT persona_id,provider,resolved_model,model_version,reasoning_effort,
                            task_family,complexity,selection_rationale,escalated_from,operator_override
                     FROM todo_attempts WHERE run=?1 LIMIT 1",
                    [run_num],
                    |r| {
                        Ok((
                            r.get::<_, Option<String>>(0)?,
                            r.get::<_, Option<String>>(1)?,
                            r.get::<_, Option<String>>(2)?,
                            r.get::<_, Option<String>>(3)?,
                            r.get::<_, Option<String>>(4)?,
                            r.get::<_, Option<String>>(5)?,
                            r.get::<_, Option<String>>(6)?,
                            r.get::<_, Option<String>>(7)?,
                            r.get::<_, Option<String>>(8)?,
                            r.get::<_, i64>(9)? != 0,
                        ))
                    },
                )
                .optional()
            {
                row["persona_id"] = json!(pid);
                row["provider"] = json!(prov);
                row["resolved_model"] = json!(rmod);
                row["model_version"] = json!(mver);
                row["reasoning_effort"] = json!(eff);
                row["task_family"] = json!(fam);
                row["complexity"] = json!(comp);
                row["selection_rationale"] = json!(rat);
                row["escalated_from"] = json!(esc);
                row["operator_override"] = json!(ov);
            }
        }
        Ok(page(rows, x, "run", "runs"))
    }

    pub(super) fn dashboard(
        &self,
        x: &Value,
        path: &Path,
        tracker: &workflow::Tracker,
    ) -> Result<Value> {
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
        let mut q = self
            .db
            .prepare("SELECT id FROM issues i LEFT JOIN todo_tickets t ON i.id=t.issue
 WHERE CASE WHEN t.issue IS NULL THEN i.state NOT IN ('closed','duplicate','wont-fix','rejected')
 ELSE lower(trim(i.state))!='rejected' AND lower(trim(i.state)) NOT IN (SELECT value FROM json_each(?3)) END
 ORDER BY CASE priority WHEN 'critical' THEN 0 WHEN 'high' THEN 1 WHEN 'normal' THEN 2 ELSE 3 END,id LIMIT ?1 OFFSET ?2")
            .map_err(failure)?;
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
