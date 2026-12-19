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
        let mut args = flow.bindings(c.args)?;
        args["host"] = json!(host);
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
        Ok(Some((claim, state, host, wake)))
    }
}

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
}
