//! ACP context occupancy is a gauge, not a lifetime token counter. Persist
//! absolute session counters per attempt, never sum repeated notifications.
use super::*;
pub(super) fn observe(path: &Path, run: i64, events: &Value) -> Result<()> {
    for event in events.as_array().into_iter().flatten() {
        let update = &event["params"]["update"];
        let Some(kind) = update["sessionUpdate"].as_str() else {
            continue;
        };
        if !matches!(
            kind,
            "usage" | "usage_update" | "rate_limits" | "rate_limit_update"
        ) {
            continue;
        }
        // Some adapters wrap lifetime counters. Never accumulate last_token_usage.
        let absolute = update
            .get("total_token_usage")
            .or_else(|| update.get("totalTokenUsage"))
            .or_else(|| update.pointer("/tokenUsage/total"))
            .unwrap_or(update);
        let value = |snake: &str, camel: &str| {
            absolute
                .get(snake)
                .or_else(|| absolute.get(camel))
                .and_then(Value::as_i64)
                .filter(|v| *v >= 0)
        };
        let input = value("input_tokens", "inputTokens");
        let output = value("output_tokens", "outputTokens");
        let cached = value("cached_tokens", "cachedTokens")
            .or_else(|| value("cache_read_input_tokens", "cacheReadInputTokens"));
        let reasoning = value("reasoning_tokens", "reasoningTokens");
        let reported_total = value("total_tokens", "totalTokens");
        let total = burn::effective_cumulative_total(input, output, reported_total);
        let lim_obj = update
            .get("rateLimits")
            .or_else(|| update.get("rate_limits"))
            .or_else(|| kind.starts_with("rate_limit").then_some(update))
            .filter(|v| v.is_object());
        let limits = lim_obj.map(Value::to_string);
        let j = open(path, false)?;
        let session_matches =
            j.db.query_row(
                "SELECT EXISTS(SELECT 1 FROM todo_runs WHERE run=?1 AND session=?2)",
                params![run, event["params"]["sessionId"].as_str()],
                |r| r.get::<_, bool>(0),
            )
            .unwrap_or(false);
        if !session_matches {
            continue;
        }
        {
            let sdir = path.parent().and_then(|p| p.parent());
            let rem_pct = lim_obj.and_then(|l| {
                l.get("remaining_pct")
                    .or_else(|| l.get("remainingPct"))
                    .or_else(|| l.get("remaining_percent"))
                    .and_then(Value::as_f64)
            });
            let rem_units = lim_obj.and_then(|l| l["remaining"].as_i64());
            let lim_units = lim_obj.and_then(|l| {
                l.get("limit")
                    .or_else(|| l.get("quota_limit"))
                    .and_then(Value::as_i64)
            });
            let reset_ms = lim_obj.and_then(|l| {
                l.get("reset_at_ms")
                    .or_else(|| l.get("resetAtMs"))
                    .and_then(Value::as_i64)
            });
            burn::ingest_observation(
                &j,
                sdir,
                &burn::UsageObservation {
                    run: Some(run),
                    session_id: event["params"]["sessionId"].as_str().map(str::to_string),
                    counter_id: update["counterId"]
                        .as_str()
                        .or_else(|| update["counter_id"].as_str())
                        .map(str::to_string),
                    provider: update["provider"].as_str().map(str::to_string),
                    model: update["model"]
                        .as_str()
                        .or_else(|| update["modelId"].as_str())
                        .map(str::to_string),
                    model_version: update["modelVersion"]
                        .as_str()
                        .or_else(|| update["model_version"].as_str())
                        .map(str::to_string),
                    reasoning_effort: update["reasoningEffort"]
                        .as_str()
                        .or_else(|| update["reasoning_effort"].as_str())
                        .map(str::to_string),
                    input_tokens: input,
                    output_tokens: output,
                    cached_tokens: cached,
                    reasoning_tokens: reasoning,
                    total_tokens: reported_total,
                    context_used: update["used"].as_i64(),
                    context_size: update["size"].as_i64(),
                    remaining_pct: rem_pct,
                    remaining_units: rem_units,
                    limit_units: lim_units,
                    reset_at_ms: reset_ms,
                    ..Default::default()
                },
            )?;
        }
        if let Some(ref lim_str) = limits {
            if let Ok(lim_val) = serde_json::from_str::<Value>(lim_str) {
                let remaining = lim_val["remaining"].as_i64();
                let ctx_headroom = match (update["size"].as_i64(), update["used"].as_i64()) {
                    (Some(cap), Some(used)) => Some(cap.saturating_sub(used)),
                    _ => None,
                };
                if remaining.is_some() || ctx_headroom.is_some() {
                    if let Ok(agent_name) =
                        j.db.query_row("SELECT agent FROM todo_runs WHERE run=?", [run], |r| {
                            r.get::<_, String>(0)
                        })
                    {
                        let _ = pool::record_quota(
                            &j,
                            &agent_name,
                            &pool::QuotaRow {
                                remaining,
                                context_headroom: ctx_headroom,
                                exhausted: remaining == Some(0),
                                ..Default::default()
                            },
                        );
                    }
                }
            }
        }
        j.db.execute(
            "INSERT INTO todo_usage(run,input,output,total,used,capacity,limits,changed_ms)
            SELECT ?1,?2,?3,?4,?5,?6,?7,?8 FROM todo_runs WHERE run=?1 AND session=?9
            ON CONFLICT(run) DO UPDATE SET
            input=coalesce(max(input,excluded.input),input,excluded.input),
            output=coalesce(max(output,excluded.output),output,excluded.output),
            total=coalesce(max(total,excluded.total),total,excluded.total),
            used=coalesce(excluded.used,used),capacity=coalesce(excluded.capacity,capacity),
            limits=coalesce(excluded.limits,limits),changed_ms=CASE WHEN excluded.limits IS NULL THEN changed_ms ELSE excluded.changed_ms END",
            params![
                run,
                input,
                output,
                total,
                update["used"].as_i64(),
                update["size"].as_i64(),
                limits,
                now(),
                event["params"]["sessionId"].as_str()
            ],
        )
        .map_err(failure)?;
    }
    Ok(())
}
impl Journal {
    pub(super) fn usage(&self, run: i64) -> Result<Value> {
        self.db.query_row("SELECT input,output,total,used,capacity,cache_read FROM todo_usage WHERE run=?",[run],|r|Ok(json!({
            "input_tokens":r.get::<_,Option<i64>>(0)?,"output_tokens":r.get::<_,Option<i64>>(1)?,
            "cache_read_tokens":r.get::<_,Option<i64>>(5)?,"total_tokens":r.get::<_,Option<i64>>(2)?,"context_used":r.get::<_,Option<i64>>(3)?,"context_size":r.get::<_,Option<i64>>(4)?
        }))).optional().map_err(failure).map(Option::unwrap_or_default)
    }
    pub(super) fn snapshot(&self, mut data: Value) -> Result<Value> {
        let mut running = vec![];
        let mut retrying = vec![];
        let mut q=self.db.prepare("SELECT r.run,r.issue,r.role,r.attempt,r.session,r.started_ms,r.due_ms,
            coalesce(w.error,CASE WHEN r.status='retry' THEN r.output END),i.state,r.status,
            (SELECT count(*) FROM todo_steps WHERE run=r.run AND phase='turn'),(SELECT attempt FROM todo_requeues WHERE run=r.run)
            FROM todo_runs r JOIN issues i ON i.id=r.issue LEFT JOIN todo_waits w ON w.run=r.run
            WHERE r.owner=(SELECT owner FROM todo_control) AND (r.status='running' OR (r.due_ms IS NOT NULL AND i.revision=r.revision))
            ORDER BY r.due_ms,r.run").map_err(failure)?;
        let rows=q.query_map([],|r|{
            let id=r.get::<_,i64>(1)?;
            let due=r.get::<_,Option<i64>>(6)?;
            let attempt=r.get::<_,i64>(3)?;
            let status=r.get::<_,String>(9)?;
            let next=if due==Some(0){0}else if due.is_none(){attempt}else{r.get::<_,Option<i64>>(11)?.unwrap_or(if status=="continuation"{1}else{attempt+1})};
            Ok(json!({"run":r.get::<_,i64>(0)?,"issue_id":id,"issue_identifier":format!("BM-{id}"),"issue_url":tracker::issue_url(id),
                "role":r.get::<_,String>(2)?,"attempt":next,"session_id":r.get::<_,Option<String>>(4)?,
                "started_ms":r.get::<_,i64>(5)?,"due_at_ms":due,"error":r.get::<_,Option<String>>(7)?,
                "state":r.get::<_,String>(8)?,"status":status,"turn_count":r.get::<_,i64>(10)?}))
        }).map_err(failure)?;
        for row in rows {
            let mut row = row.map_err(failure)?;
            row["worker_host"] = self.worker_host(row["run"].as_i64().unwrap())?;
            if row["due_at_ms"].is_null() {
                row["tokens"] = self.usage(row["run"].as_i64().unwrap())?;
                running.push(row);
            } else {
                retrying.push(row);
            }
        }
        let mut totals=self.db.query_row("SELECT coalesce(sum(u.input),0),coalesce(sum(u.output),0),coalesce(sum(u.total),0),
            coalesce(sum(max(0,coalesce(r.finished_ms,?)-r.started_ms)),0)/1000.0 FROM todo_runs r LEFT JOIN todo_usage u ON u.run=r.run WHERE r.owner=(SELECT owner FROM todo_settings)",
            [now()],|r|Ok(json!({"input_tokens":r.get::<_,i64>(0)?,"output_tokens":r.get::<_,i64>(1)?,
                "total_tokens":r.get::<_,i64>(2)?,"seconds_running":r.get::<_,f64>(3)?}))).map_err(failure)?;
        let open_subtasks: i64 = self
            .db
            .query_row(
                "SELECT count(*) FROM issues i JOIN todo_tickets t ON i.id=t.issue
                 WHERE lower(i.state) NOT IN ('done','closed','duplicate','cancelled','canceled')",
                [],
                |r| r.get(0),
            )
            .unwrap_or(0);
        let ctx_headroom: Option<i64> = self
            .db
            .query_row(
                "SELECT capacity - used FROM todo_usage
                 WHERE capacity IS NOT NULL AND used IS NOT NULL
                 ORDER BY changed_ms DESC, run DESC LIMIT 1",
                [],
                |r| r.get(0),
            )
            .optional()
            .unwrap_or(None);
        totals["remaining_subtasks"] = json!(open_subtasks);
        if let Some(h) = ctx_headroom {
            totals["context_headroom"] = json!(h);
        }
        data["harness_stats"] = telemetry::summarize(self).unwrap_or_else(|_| json!([]));
        data["pool_quota"] = pool::pool_summary(self).unwrap_or_else(|_| json!([]));
        if let Ok(burn_rep) = burn_rollup::compute_burn_report(self, &[], None, None) {
            let has_burn_data = burn_rep["billed_usage"]["total_tokens"]
                .as_i64()
                .unwrap_or(0)
                > 0
                || burn_rep["quota_pools"]
                    .as_array()
                    .is_some_and(|a| !a.is_empty())
                || burn_rep["context_occupancy"]
                    .as_array()
                    .is_some_and(|a| !a.is_empty())
                || burn_rep["reporter_coverage"]["active_runs_total"]
                    .as_i64()
                    .unwrap_or(0)
                    > 0;
            data["burn"] = if has_burn_data {
                burn_rep
            } else {
                json!({
                    "window_sec": burn_rollup::DEFAULT_WINDOW_SEC,
                    "billed_usage": { "team_tokens_per_min": 0.0, "total_tokens": 0 },
                    "quota_pools": [],
                    "context_occupancy": [],
                    "reporter_coverage": { "active_runs_total": 0, "active_runs_reporting": 0, "coverage_complete": true }
                })
            };
        }
        let limits:Option<String>=self.db.query_row("SELECT limits FROM todo_usage u JOIN todo_runs r USING(run) WHERE r.owner=(SELECT owner FROM todo_settings) AND limits IS NOT NULL ORDER BY changed_ms DESC,run DESC LIMIT 1",[],|r|r.get(0)).optional().map_err(failure)?;
        data["rate_limits"] = limits
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default();
        let mut blocked=self.db.prepare("SELECT issue,run,session,output,finished_ms FROM todo_runs r WHERE status='blocked' AND owner=(SELECT owner FROM todo_control) AND NOT EXISTS (SELECT 1 FROM todo_runs n WHERE n.issue=r.issue AND n.run>r.run)").map_err(failure)?;
        data["blocked"]=json!(blocked.query_map([],|r|{
            let id=r.get::<_,i64>(0)?;
            Ok(json!({"issue_id":id,"issue_identifier":format!("BM-{id}"),"issue_url":tracker::issue_url(id),"run":r.get::<_,i64>(1)?,"session_id":r.get::<_,Option<String>>(2)?,"reason":r.get::<_,String>(3)?,"blocked_at_ms":r.get::<_,i64>(4)?}))
        }).map_err(failure)?.collect::<rusqlite::Result<Vec<_>>>().map_err(failure)?);
        data["running"] = json!(running);
        data["retrying"] = json!(retrying);
        data["agent_totals"] = totals;
        data["generated_ms"] = json!(now());
        let mut q=self.db.prepare("SELECT path,issue,revision,status,detail,changed_ms FROM todo_workspaces ORDER BY changed_ms DESC LIMIT 25").map_err(failure)?;
        let spaces=q.query_map([],|r|Ok(json!({"path":r.get::<_,String>(0)?,"id":r.get::<_,i64>(1)?,"revision":r.get::<_,i64>(2)?,
            "status":r.get::<_,String>(3)?,"detail":r.get::<_,Option<String>>(4)?,"changed_ms":r.get::<_,i64>(5)?}))).map_err(failure)?.collect::<rusqlite::Result<Vec<_>>>().map_err(failure)?;
        let mut spaces = spaces;
        let mut remote = self
            .db
            .prepare("SELECT issue,host,path,status FROM todo_remote ORDER BY rowid DESC LIMIT 25")
            .map_err(failure)?;
        for row in remote.query_map([],|r|Ok(json!({"id":r.get::<_,i64>(0)?,"worker_host":r.get::<_,String>(1)?,"path":r.get::<_,String>(2)?,"status":r.get::<_,String>(3)?}))).map_err(failure)?{
            spaces.push(row.map_err(failure)?);
        }
        data["workspaces"] = json!(spaces);
        let mut q=self.db.prepare("SELECT path,phase,status,started_ms,finished_ms,execution FROM todo_lifecycle ORDER BY seq DESC LIMIT 25").map_err(failure)?;
        let hooks=q.query_map([],|r|Ok(json!({"workspace":r.get::<_,String>(0)?,"phase":r.get::<_,String>(1)?,
            "status":r.get::<_,String>(2)?,"started_ms":r.get::<_,i64>(3)?,"finished_ms":r.get::<_,Option<i64>>(4)?,
            "execution":r.get::<_,Option<String>>(5)?.and_then(|v|serde_json::from_str::<Value>(&v).ok())}))).map_err(failure)?.collect::<rusqlite::Result<Vec<_>>>().map_err(failure)?;
        let mut hooks = hooks;
        for hook in &mut hooks {
            let identifier = hook["workspace"]
                .as_str()
                .and_then(|p| Path::new(p).file_name())
                .and_then(|s| s.to_str());
            let id = identifier
                .and_then(|s| s.strip_prefix("BM-"))
                .and_then(|s| s.parse::<i64>().ok());
            hook["issue_identifier"] = json!(identifier);
            hook["issue_id"] = json!(id);
            hook["session_id"] = Value::Null;
        }
        data["lifecycle"] = json!(hooks);
        Ok(data)
    }
}
