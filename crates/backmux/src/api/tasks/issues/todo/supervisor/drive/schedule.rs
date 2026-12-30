//! Only the supervisor owns claims. Journal rows mirror decisions for the API.
//! A new supervisor always starts with an empty schedule.
use super::*;
use std::collections::BTreeMap;

struct Retry {
    run: i64,
    attempt: i64,
    host: Option<String>,
    due: i64,
    deadline: Instant,
}
impl Retry {
    fn defer(&mut self, limits: &Limits) {
        self.attempt = self.attempt.saturating_add(1);
        let delay = limits.backoff(self.attempt);
        self.due = now().saturating_add(delay);
        self.deadline = Instant::now() + Duration::from_millis(delay as u64);
    }
    fn record(&self, j: &Journal, reason: &str) -> Result<()> {
        j.transaction(|| {
            j.db.execute(
                "UPDATE todo_runs SET due_ms=? WHERE run=?",
                params![self.due, self.run],
            )
            .map_err(failure)?;
            j.db.execute(
                "INSERT OR REPLACE INTO todo_waits VALUES(?,?)",
                params![self.run, reason],
            )
            .map_err(failure)?;
            j.db.execute(
                "INSERT OR REPLACE INTO todo_requeues VALUES(?,?)",
                params![self.run, self.attempt],
            )
            .map_err(failure)?;
            Ok(())
        })
    }
}
#[derive(Default)]
pub(super) struct Schedule {
    waiting: BTreeMap<i64, Retry>,
    blocked: BTreeMap<i64, i64>,
}
type Start = (Claim, String, Option<String>, Notification);

impl Schedule {
    pub(super) fn next(&self) -> Option<Instant> {
        self.waiting.values().map(|r| r.deadline).min()
    }
    pub(super) fn finish(
        &mut self,
        c: &Context,
        limits: &Limits,
        w: Worker,
        result: Result<Exit>,
    ) -> Result<()> {
        let (status, msg, attempt, delay) = match result {
            Ok(Exit::Cancelled) => (
                "stopped",
                "Supervisor stopped or issue eligibility changed.".into(),
                0,
                None,
            ),
            Ok(Exit::Blocked(msg)) => {
                self.blocked.insert(w.id, w.run);
                ("blocked", msg, 0, None)
            }
            Ok(Exit::Finished(msg)) => ("continuation", msg, 1, Some(1000)),
            Err(e) => {
                log_issue(c, w.id, w.run, w.host.as_deref(), "worker", &e);
                let msg = e.body["error"]["message"]
                    .as_str()
                    .unwrap_or("Worker failed.")
                    .to_owned();
                let n = w.attempt.saturating_add(1);
                ("retry", msg, n, Some(limits.backoff(n)))
            }
        };
        let due = delay.map(|d| now().saturating_add(d));
        c.update(w.run, status, &msg, due)?;
        if let (Some(due), Some(delay)) = (due, delay) {
            self.waiting.insert(
                w.id,
                Retry {
                    run: w.run,
                    host: w.host.clone(),
                    attempt,
                    due,
                    deadline: Instant::now() + Duration::from_millis(delay as u64),
                },
            );
        }
        Ok(())
    }
    fn ready(&self, time: Instant) -> Vec<i64> {
        let mut due: Vec<_> = self
            .waiting
            .iter()
            .filter(|(_, r)| r.deadline <= time)
            .map(|(&id, r)| (r.deadline, id))
            .collect();
        due.sort_unstable();
        due.into_iter().map(|(_, id)| id).collect()
    }
    pub(super) fn candidates(
        &self,
        c: &Context,
        tracker: &workflow::Tracker,
        fresh: bool,
    ) -> Vec<i64> {
        let mut ids = self.ready(Instant::now());
        if fresh {
            ids.extend(self.blocked.keys().copied());
            match open(c.path, false).and_then(|j| j.candidates(tracker)) {
                Ok(rows) => {
                    ids.extend(rows.into_iter().filter(|id| {
                        !self.waiting.contains_key(id) && !self.blocked.contains_key(id)
                    }))
                }
                Err(e) => log(&e),
            }
        }
        ids
    }
    pub(super) fn failed(&mut self, c: &Context, limits: &Limits, id: i64, e: &Reply) {
        if let Some(r) = self.waiting.get_mut(&id) {
            log_issue(c, id, r.run, r.host.as_deref(), "retry refresh", e);
            r.defer(limits);
            if let Err(e) = open(c.path, false).and_then(|j| r.record(&j, "retry refresh failed")) {
                log_issue(c, id, r.run, r.host.as_deref(), "record retry", &e);
            }
        } else {
            log_issue(c, id, 0, None, "dispatch", e);
        }
    }
    pub(super) fn claim(
        &mut self,
        c: &Context,
        flow: &workflow::Flow,
        active: &[Worker],
        id: i64,
    ) -> Result<Option<Start>> {
        if active.len() >= flow.limits.max_concurrent_agents as usize
            && !self.waiting.contains_key(&id)
            && !self.blocked.contains_key(&id)
        {
            return Ok(None);
        }
        let j = open(c.path, false)?;
        if c.stopped(&j)? {
            return Ok(None);
        }
        let Some(state) = j.route(id, &flow.tracker)? else {
            if let Some(r) = self.waiting.get(&id) {
                j.db.execute("UPDATE todo_runs SET due_ms=NULL,status=CASE WHEN status='continuation' THEN 'handoff' ELSE status END WHERE run=?",[r.run]).map_err(failure)?;
                self.waiting.remove(&id);
            }
            if let Some(run) = self.blocked.get(&id) {
                j.db.execute("UPDATE todo_runs SET status='released' WHERE run=?", [run])
                    .map_err(failure)?;
                self.blocked.remove(&id);
            }
            return Ok(None);
        };
        if self.blocked.contains_key(&id) {
            return Ok(None);
        }
        let retry = self.waiting.get_mut(&id);
        let previous = retry.as_ref().and_then(|r| r.host.as_ref());
        let pool = &flow.worker;
        let host = pool
            .ssh_hosts
            .iter()
            .map(|h| {
                (
                    h,
                    active.iter().filter(|w| w.host.as_ref() == Some(h)).count(),
                )
            })
            .filter(|(_, n)| {
                pool.max_concurrent_agents_per_host
                    .is_none_or(|cap| *n < cap)
            })
            .min_by_key(|(h, n)| (Some(*h) != previous, *n))
            .map(|(h, _)| h.clone());
        let cap = flow
            .limits
            .max_concurrent_agents_by_state
            .get(&state)
            .and_then(Value::as_i64)
            .unwrap_or(flow.limits.max_concurrent_agents);
        if active.len() >= flow.limits.max_concurrent_agents as usize
            || active.iter().filter(|w| w.state == state).count() >= cap as usize
            || (!pool.ssh_hosts.is_empty() && host.is_none())
        {
            if let Some(r) = retry {
                r.defer(&flow.limits);
                if let Err(e) = r.record(&j, "no available orchestrator slots") {
                    drop(j);
                    log_issue(c, id, r.run, r.host.as_deref(), "record retry", &e);
                }
            }
            return Ok(None);
        }
        let is_agent_review = state == "agent review";
        let is_supervisor_review = state == "supervisor review";
        let is_review = is_agent_review || is_supervisor_review;
        if is_agent_review && review_lane::escalate_if_flagged(&j, id, &flow.review, c.actor)? {
            self.waiting.remove(&id);
            return Ok(None);
        }
        let exclude = if is_review {
            let rev = j.summary(id)?["revision"].as_i64().unwrap_or(0);
            review_lane::last_implementer(&j, id, rev)?
        } else {
            None
        };
        if is_agent_review && escalate_if_no_reviewer(&j, id, flow, exclude.as_deref(), c.actor)? {
            self.waiting.remove(&id);
            return Ok(None);
        }
        if is_supervisor_review
            && !pool::has_configured_role(
                &flow.pool,
                pool::HarnessRole::Orchestrator,
                exclude.as_deref(),
                flow.review.require_distinct_reviewer,
            )
        {
            self.waiting.remove(&id);
            return Ok(None);
        }
        let (mut args, effective_host) = if !flow.pool.is_empty() {
            let mut active_counts: BTreeMap<String, usize> = BTreeMap::new();
            let mut host_counts: BTreeMap<String, usize> = BTreeMap::new();
            for w in active {
                if !w.agent.is_empty() {
                    *active_counts.entry(w.agent.clone()).or_default() += 1;
                }
                if let Some(h) = &w.host {
                    *host_counts.entry(h.clone()).or_default() += 1;
                }
            }
            let remaining_subtasks: i64 = j
                .db
                .query_row(
                    "SELECT count(*) FROM issues i JOIN todo_tickets t ON i.id=t.issue
                     WHERE lower(i.state) NOT IN ('done','closed','duplicate','cancelled','canceled')",
                    [],
                    |r| r.get(0),
                )
                .unwrap_or(1);
            let wanted_role = if is_supervisor_review {
                pool::HarnessRole::Orchestrator
            } else if is_agent_review {
                pool::HarnessRole::Reviewer
            } else {
                pool::HarnessRole::Worker
            };
            let sdir = c.path.parent().and_then(|p| p.parent());
            let Some(routed) = routing::select_for_assignment(
                &flow.pool,
                &j,
                sdir,
                id,
                wanted_role,
                &active_counts,
                &host_counts,
                flow.worker.max_concurrent_agents_per_host,
                exclude.as_deref(),
                remaining_subtasks,
                flow.review.require_distinct_reviewer,
                None,
            ) else {
                if let Some(r) = retry {
                    r.defer(&flow.limits);
                    if let Err(e) = r.record(&j, "no available harness capacity") {
                        drop(j);
                        log_issue(c, id, r.run, r.host.as_deref(), "record retry", &e);
                    }
                }
                return Ok(None);
            };
            let entry = &routed.chosen_entry;
            let chosen_host = entry.host.clone().or_else(|| host.clone());
            let mut a = c.args.clone();
            a["agent_name"] = json!(entry.name);
            a["runner"] = json!(entry.effective_runner(flow.runner));
            if entry.effective_runner(flow.runner) == pool::RunnerKind::Interactive {
                a["existing_agent"] = json!(entry.existing_agent.as_deref().unwrap_or(&entry.name));
            }
            if let Some(ws) = &entry.workspace {
                a["workspace"] = json!(ws);
            }
            a["provider"] = json!(routed.provider);
            a["target_model"] = json!(routed.target_model);
            a["reasoning_effort"] = json!(routed.reasoning_effort);
            a["quota_pool"] = json!(routed.quota_pool);
            a["persona_id"] = json!(routed.persona_id.or(routed.persona_name));
            a["task_family"] = json!(routed.demands.task_family);
            a["complexity"] = json!(routed.demands.complexity);
            a["selection_rationale"] = json!(routed.rationale);
            a["escalated_from"] = json!(routed.demands.escalated_from);
            a["operator_override"] = json!(routed.operator_override);
            if let Some(h) = &entry.harness {
                a["harness"] = json!(h);
            } else {
                a.as_object_mut().map(|m| m.remove("harness"));
            }
            if let Some(cmd) = &entry.command {
                a["command"] = json!(cmd);
            } else {
                a.as_object_mut().map(|m| m.remove("command"));
            }
            if let Some(rr) = &entry.remote_root {
                a["remote_root"] = json!(rr);
            } else if chosen_host.is_some() {
                a["remote_root"] = json!(flow.remote_root);
            }
            if let Some(repo) = &entry.remote_repo {
                a["remote_repo"] = json!(repo);
            }
            if !entry.env.is_empty() {
                a["env"] = json!(entry.env);
            }
            if is_review {
                a["role"] = json!(if is_supervisor_review {
                    "supervisor_review"
                } else {
                    "review"
                });
                if let Some(ex) = exclude {
                    a["review_target"] = json!(ex);
                }
            }
            (a, chosen_host)
        } else {
            let mut a = flow.bindings(c.args)?;
            a["runner"] = json!(flow.runner);
            if is_review {
                a["role"] = json!(if is_supervisor_review {
                    "supervisor_review"
                } else {
                    "review"
                });
            }
            (a, host)
        };
        args["host"] = json!(effective_host);
        let wake = Notification::new().map_err(error)?;
        let claim = j.transaction(|| {
            let n = if let Some(r) = retry {
                j.db.execute("UPDATE todo_runs SET due_ms=NULL WHERE run=?", [r.run])
                    .map_err(failure)?;
                r.attempt
            } else {
                0
            };
            j.claim(id, n, c, flow, &args)
        })?;
        self.waiting.remove(&id);
        Ok(Some((claim, state, effective_host, wake)))
    }
}

fn escalate_if_no_reviewer(
    j: &Journal,
    id: i64,
    flow: &workflow::Flow,
    exclude: Option<&str>,
    actor: &Value,
) -> Result<bool> {
    if pool::has_configured_reviewer(&flow.pool, exclude, flow.review.require_distinct_reviewer) {
        return Ok(false);
    }
    let target = flow.review.normalized_escalation_state()?;
    review_lane::escalate_to_state(
        j,
        id,
        target,
        &format!("Escalated to {target} (no distinct reviewer harness configured)."),
        actor,
    )?;
    Ok(true)
}

#[cfg(test)]
#[path = "../interactive_tests.rs"]
mod interactive_tests;

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn priority_and_independent_retry_deadlines() {
        let root = Path::new("/missing-backmux-test");
        let j = open(&root.join("journal"), false).unwrap();
        let actor = json!({"id":"tester"});
        for priority in ["low", "critical", "high"] {
            j.write_ticket(
                true,
                &json!({"title":"Test","priority":priority}),
                &actor,
                true,
            )
            .unwrap();
        }
        assert_eq!(
            j.candidates(&workflow::Tracker::default()).unwrap(),
            vec![2, 3, 1]
        );
        let flow = workflow::load(root, root, &json!({"workflow":"builtin"})).unwrap();
        j.db.execute("INSERT INTO todo_control VALUES(1,'owner',0)", [])
            .unwrap();
        j.db.execute("INSERT INTO todo_runs(issue,revision,owner,role,agent,attempt,status,started_ms,due_ms)
            VALUES(2,0,'owner','implementation','test',0,'continuation',1,1)",[]).unwrap();
        let mut schedule = Schedule::default();
        assert!(schedule.next().is_none());
        let instant = Instant::now();
        for id in [2, 3] {
            schedule.waiting.insert(
                id,
                Retry {
                    run: id - 1,
                    attempt: 1,
                    due: id,
                    deadline: instant,
                    host: None,
                },
            );
        }
        let start = now();
        let r = schedule.waiting.get_mut(&2).unwrap();
        r.defer(&flow.limits);
        r.record(&j, "no available orchestrator slots").unwrap();
        assert!(r.due >= start + 20000 && r.due <= now() + 20000);
        let data = j.snapshot(json!({})).unwrap();
        let entry = &data["retrying"][0];
        assert_eq!(entry["attempt"], 2);
        assert_eq!(entry["error"], "no available orchestrator slots");
        assert_eq!(entry["issue_identifier"], "BM-2");
        assert_eq!(entry["due_at_ms"], r.due);
        assert_eq!(flow.limits.backoff(999), 300_000);
        j.db.execute("UPDATE todo_runs SET due_ms=1", []).unwrap();
        assert_eq!(schedule.ready(instant), vec![3]);
        assert_eq!(schedule.next(), Some(instant));
    }

    #[test]
    fn escalates_when_no_distinct_reviewer_is_configured() {
        let root = Path::new("/missing-backmux-test");
        let j = open(&root.join("no-reviewer"), false).unwrap();
        let actor = json!({"id": "tester"});
        let flow = workflow::load(root, root, &json!({"workflow": "builtin"})).unwrap();
        // Default single-harness flow has an empty pool and require_distinct_reviewer = true.
        assert!(flow.pool.is_empty());
        assert!(flow.review.require_distinct_reviewer);

        let solo_id = j
            .write_ticket(
                true,
                &json!({"title": "Fix parse bug", "labels": ["bug"], "state": "Agent Review"}),
                &actor,
                true,
            )
            .unwrap()["issue"]["id"]
            .as_i64()
            .unwrap();
        assert!(escalate_if_no_reviewer(&j, solo_id, &flow, Some("codex"), &actor).unwrap());
        assert_eq!(j.summary(solo_id).unwrap()["state"], "Human Review");

        // Single worker-only pool also escalates instead of stalling in Agent Review.
        let mut worker_pool_flow = flow;
        worker_pool_flow.pool = vec![pool::PoolEntry {
            name: "worker-only".into(),
            roles: vec![pool::HarnessRole::Worker],
            ..Default::default()
        }];
        let worker_id = j
            .write_ticket(
                true,
                &json!({"title": "Fix clamp bug", "labels": ["bug"], "state": "Agent Review"}),
                &actor,
                true,
            )
            .unwrap()["issue"]["id"]
            .as_i64()
            .unwrap();
        assert!(escalate_if_no_reviewer(
            &j,
            worker_id,
            &worker_pool_flow,
            Some("worker-only"),
            &actor
        )
        .unwrap());
        assert_eq!(j.summary(worker_id).unwrap()["state"], "Human Review");
    }

    #[test]
    fn supervisor_review_escalation_orchestrator_routing_and_pause_when_inactive() {
        let root = Path::new("/missing-backmux-test");
        let wf_dir = std::env::temp_dir().join(format!("bm_sup_rev_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&wf_dir);
        let tasks_dir = wf_dir.join("tasks");
        std::fs::create_dir_all(&tasks_dir).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(&tasks_dir, std::fs::Permissions::from_mode(0o700));
        }
        let path = tasks_dir.join("journal.sqlite");
        let j = open(&path, true).unwrap();
        let actor = json!({"id": "tester"});

        // Default workflow omits 'supervisor review' from active_states -> pauses cleanly.
        let mut flow = workflow::load(root, root, &json!({"workflow": "builtin"})).unwrap();
        flow.review.escalation_state = "Supervisor Review".into();
        let id = j
            .write_ticket(
                true,
                &json!({"title": "Check framing", "state": "Agent Review"}),
                &actor,
                true,
            )
            .unwrap()["issue"]["id"]
            .as_i64()
            .unwrap();
        assert!(escalate_if_no_reviewer(&j, id, &flow, Some("impl-a"), &actor).unwrap());
        assert_eq!(j.summary(id).unwrap()["state"], "Supervisor Review");
        assert_eq!(j.route(id, &flow.tracker).unwrap(), None);

        // Opting 'supervisor review' into active_states routes to Orchestrator excluding last_implementer.
        j.db.execute("INSERT INTO todo_control VALUES(1,'owner',0)", [])
            .unwrap();
        j.db.execute(
            "INSERT INTO todo_runs(issue,revision,owner,role,agent,attempt,status,started_ms)
             VALUES(?1,0,'owner','implementation','orch-a',0,'handoff',1)",
            [id],
        )
        .unwrap();
        let active_wf = "---\ntracker:\n  kind: backmux\n  active_states:\n    - todo\n    - supervisor review\nreview:\n  escalation_state: Supervisor Review\n  require_distinct_reviewer: true\npool:\n  - name: orch-a\n    harness: codex\n    roles: [worker, orchestrator]\n  - name: orch-b\n    harness: claude\n    roles: [orchestrator]\n---\nReview prompt.\n";
        std::fs::write(wf_dir.join("WORKFLOW.md"), active_wf).unwrap();
        let active_flow = workflow::load(&wf_dir, &wf_dir, &json!({})).unwrap();
        assert_eq!(
            j.route(id, &active_flow.tracker).unwrap().as_deref(),
            Some("supervisor review")
        );
        // Release the test journal's sidecar flock before Schedule::claim opens it.
        drop(j);
        let proj = Project::resolve(&wf_dir).unwrap();
        let empty = json!({});
        let ctx = Context {
            path: &path,
            cwd: wf_dir.clone(),
            project: &proj,
            owner: "owner".into(),
            actor: &actor,
            args: &empty,
            skills: json!({}),
        };
        let mut sched = Schedule::default();
        let claim = sched.claim(&ctx, &active_flow, &[], id).unwrap();
        let (claimed, claimed_state, _, _) = claim.expect("expected orchestrator claim");
        assert_eq!(claimed_state, "supervisor review");
        assert_eq!(claimed.role, "supervisor_review");
        assert_eq!(claimed.plan["agent_name"], "orch-b");
        assert_eq!(claimed.plan["review_target"], "orch-a");

        // When only last_implementer is an Orchestrator, pause cleanly without self-review.
        let mut self_only = active_flow;
        self_only.pool.retain(|e| e.name == "orch-a");
        {
            let j2 = open(&path, false).unwrap();
            j2.db
                .execute("UPDATE todo_runs SET status='handoff' WHERE issue=?1", [id])
                .unwrap();
        }
        assert!(sched.claim(&ctx, &self_only, &[], id).unwrap().is_none());
        let _ = std::fs::remove_dir_all(&wf_dir);
    }
}
