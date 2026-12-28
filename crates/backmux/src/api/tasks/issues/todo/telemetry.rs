//! Post-review harness performance telemetry persisted in the Todo SQLite journal.
use super::*;
use std::process::Command;
use std::sync::{
    mpsc::{self, SyncSender},
    OnceLock,
};
use std::thread::JoinHandle;

pub(super) const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS todo_telemetry(
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  issue INTEGER NOT NULL REFERENCES issues(id),
  run INTEGER REFERENCES todo_runs(run),
  harness TEXT NOT NULL,
  reviewer TEXT,
  outcome TEXT NOT NULL,
  rework_count INTEGER NOT NULL DEFAULT 0,
  findings_count INTEGER NOT NULL DEFAULT 0,
  loc_added INTEGER NOT NULL DEFAULT 0,
  loc_removed INTEGER NOT NULL DEFAULT 0,
  recorded_ms INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS todo_telemetry_harness ON todo_telemetry(harness, recorded_ms);";

const DIFF_LOC_QUEUE_CAP: usize = 32;

struct DiffLocJob {
    db_path: PathBuf,
    row_id: i64,
    workspace: String,
}

struct DiffLocWorker {
    tx: Option<SyncSender<DiffLocJob>>,
    handle: Option<JoinHandle<()>>,
}

impl DiffLocWorker {
    fn spawn() -> Self {
        let (tx, rx) = mpsc::sync_channel::<DiffLocJob>(DIFF_LOC_QUEUE_CAP);
        let handle = std::thread::Builder::new()
            .name("backmux-telemetry-diff".into())
            .spawn(move || {
                while let Ok(job) = rx.recv() {
                    let (added, removed) = diff_loc(Some(&job.workspace));
                    if added == 0 && removed == 0 {
                        continue;
                    }
                    if let Ok(journal) = open(&job.db_path, false) {
                        let _ = journal.db.execute(
                            "UPDATE todo_telemetry SET loc_added=?1, loc_removed=?2 WHERE id=?3",
                            params![added, removed, job.row_id],
                        );
                    }
                }
            })
            .ok();
        Self {
            tx: Some(tx),
            handle,
        }
    }

    fn enqueue(&self, job: DiffLocJob) {
        if let Some(tx) = &self.tx {
            let _ = tx.try_send(job);
        }
    }
}

impl Drop for DiffLocWorker {
    fn drop(&mut self) {
        self.tx.take();
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

fn diff_loc_worker() -> &'static DiffLocWorker {
    static WORKER: OnceLock<DiffLocWorker> = OnceLock::new();
    WORKER.get_or_init(DiffLocWorker::spawn)
}

fn diff_loc(workspace: Option<&str>) -> (i64, i64) {
    let Some(ws) = workspace.filter(|s| !s.is_empty()) else {
        return (0, 0);
    };
    let path = Path::new(ws);
    if !path.is_dir() {
        return (0, 0);
    }
    let Ok(out) = Command::new("git")
        .args(["diff", "--numstat", "HEAD"])
        .current_dir(path)
        .output()
    else {
        return (0, 0);
    };
    if !out.status.success() {
        return (0, 0);
    }
    let mut added = 0i64;
    let mut removed = 0i64;
    for line in String::from_utf8_lossy(&out.stdout).lines() {
        let mut parts = line.split_whitespace();
        let a = parts.next().and_then(|s| s.parse::<i64>().ok()).unwrap_or(0);
        let d = parts.next().and_then(|s| s.parse::<i64>().ok()).unwrap_or(0);
        added = added.saturating_add(a);
        removed = removed.saturating_add(d);
    }
    (added, removed)
}

/// Record a review decision when an issue transitions out of `Agent Review`,
/// `Supervisor Review`, or `Human Review` into `Merging`, `Done`, or `Rework`.
pub(super) fn record_transition(
    j: &Journal,
    issue_id: i64,
    from_state: &str,
    to_state: &str,
    actor: &Value,
    note: &str,
) {
    if !matches!(from_state, "Agent Review" | "Supervisor Review" | "Human Review") {
        return;
    }
    if !matches!(to_state, "Merging" | "Done" | "Rework") {
        return;
    }
    let Ok(summary) = j.summary(issue_id) else {
        return;
    };
    let rev = summary["revision"].as_i64().unwrap_or(0);
    let impl_row: Option<(i64, String, Option<String>)> = j
        .db
        .query_row(
            "SELECT run, agent, workspace FROM todo_runs
             WHERE issue=?1 AND revision=?2 AND role='implementation'
             ORDER BY run DESC LIMIT 1",
            params![issue_id, rev],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()
        .ok()
        .flatten();
    let (run_id, harness, workspace) = match impl_row {
        Some((r, h, w)) => (Some(r), h, w),
        None => (None, "unknown".into(), None),
    };
    let prior_reworks: i64 = j
        .db
        .query_row(
            "SELECT count(*) FROM issue_events WHERE issue=?1 AND state='Rework' AND action='state'",
            [issue_id],
            |r| r.get(0),
        )
        .unwrap_or(0);
    let (outcome, rework_inc, findings) = if to_state == "Rework" {
        let f = note
            .lines()
            .filter(|l| {
                let t = l.trim();
                t.starts_with("- ") || t.starts_with("* ")
            })
            .count()
            .max(1) as i64;
        ("rework", 1i64, f)
    } else if prior_reworks == 0 {
        ("approved_first_pass", 0i64, 0i64)
    } else {
        ("approved_after_rework", 0i64, 0i64)
    };
    let reviewer = actor["harness"]
        .as_str()
        .or_else(|| actor["id"].as_str())
        .map(String::from);
    let inserted = j.db.execute(
        "INSERT INTO todo_telemetry(issue,run,harness,reviewer,outcome,rework_count,findings_count,loc_added,loc_removed,recorded_ms)
         VALUES(?1,?2,?3,?4,?5,?6,?7,0,0,?8)",
        params![
            issue_id,
            run_id,
            harness,
            reviewer,
            outcome,
            rework_inc,
            findings,
            now()
        ],
    );
    if inserted.is_ok() && j.is_persistent() {
        let row_id = j.db.last_insert_rowid();
        if let Some(ws) = workspace.filter(|s| !s.is_empty() && Path::new(s).is_dir()) {
            if let Some(db_path) = j.db.path().filter(|p| !p.is_empty()) {
                diff_loc_worker().enqueue(DiffLocJob {
                    db_path: PathBuf::from(db_path),
                    row_id,
                    workspace: ws,
                });
            }
        }
    }
}

/// Aggregate per-harness performance metrics for `todo.status`.
pub(super) fn summarize(j: &Journal) -> Result<Value> {
    let mut stmt = j
        .db
        .prepare(
            "SELECT harness,
                    count(*),
                    coalesce(sum(outcome='approved_first_pass'),0),
                    coalesce(sum(rework_count),0),
                    coalesce(sum(findings_count),0),
                    coalesce(sum(loc_added),0),
                    coalesce(sum(loc_removed),0)
             FROM todo_telemetry GROUP BY harness ORDER BY harness",
        )
        .map_err(failure)?;
    let rows = stmt
        .query_map([], |r| {
            let total: i64 = r.get(1)?;
            let first_pass: i64 = r.get(2)?;
            let loc_added: i64 = r.get(5)?;
            let loc_removed: i64 = r.get(6)?;
            let rate = if total > 0 {
                (first_pass as f64) / (total as f64)
            } else {
                0.0
            };
            Ok(json!({
                "harness": r.get::<_, String>(0)?,
                "reviews": total,
                "first_pass_approvals": first_pass,
                "first_pass_rate": rate,
                "rework_count": r.get::<_, i64>(3)?,
                "findings_caught": r.get::<_, i64>(4)?,
                "loc_added": loc_added,
                "loc_removed": loc_removed,
                "net_loc": loc_added - loc_removed,
            }))
        })
        .map_err(failure)?
        .collect::<rusqlite::Result<Vec<_>>>()
        .map_err(failure)?;
    Ok(json!(rows))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tracks_first_pass_and_rework_outcomes() {
        let j = open(Path::new("/missing-backmux-test/telemetry"), false).unwrap();
        let actor = json!({"id": "reviewer-a"});
        let id = j
            .write_ticket(
                true,
                &json!({"title": "Fix race", "state": "Agent Review"}),
                &actor,
                true,
            )
            .unwrap()["issue"]["id"]
            .as_i64()
            .unwrap();
        j.db.execute(
            "INSERT INTO todo_runs(issue,revision,owner,role,agent,attempt,status,started_ms)
             VALUES(?1,0,'o','implementation','claude-worker',0,'handoff',1)",
            [id],
        )
        .unwrap();
        record_transition(&j, id, "Agent Review", "Merging", &actor, "looks good");
        record_transition(
            &j,
            id,
            "Agent Review",
            "Rework",
            &actor,
            "- missing test\n- edge case",
        );
        let stats = summarize(&j).unwrap();
        let row = &stats[0];
        assert_eq!(row["harness"], "claude-worker");
        assert_eq!(row["reviews"], 2);
        assert_eq!(row["first_pass_approvals"], 1);
        assert_eq!(row["rework_count"], 1);
        assert_eq!(row["findings_caught"], 2);
    }

    #[test]
    fn records_supervisor_review_transitions() {
        let j = open(Path::new("/missing-backmux-test/telemetry_sup"), false).unwrap();
        let actor = json!({"id": "orchestrator-a"});
        let id = j
            .write_ticket(
                true,
                &json!({"title": "Check arch", "state": "Supervisor Review"}),
                &actor,
                true,
            )
            .unwrap()["issue"]["id"]
            .as_i64()
            .unwrap();
        j.db.execute(
            "INSERT INTO todo_runs(issue,revision,owner,role,agent,attempt,status,started_ms)
             VALUES(?1,0,'o','implementation','codex-worker',0,'handoff',1)",
            [id],
        )
        .unwrap();
        record_transition(&j, id, "Supervisor Review", "Merging", &actor, "approved");
        record_transition(
            &j,
            id,
            "Supervisor Review",
            "Rework",
            &actor,
            "- update doc",
        );
        let stats = summarize(&j).unwrap();
        let row = &stats[0];
        assert_eq!(row["harness"], "codex-worker");
        assert_eq!(row["reviews"], 2);
        assert_eq!(row["first_pass_approvals"], 1);
        assert_eq!(row["rework_count"], 1);
        assert_eq!(row["findings_caught"], 1);
    }

    #[test]
    fn diff_loc_worker_populates_counts_off_transition_path_and_joins_on_drop() {
        use std::os::unix::fs::DirBuilderExt;
        let dir = tempfile::tempdir().unwrap();
        let tasks_dir = dir.path().join("tasks");
        std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(&tasks_dir)
            .unwrap();
        let db_path = tasks_dir.join("test_scope.sqlite");
        let repo = dir.path().join("repo");
        std::fs::create_dir_all(&repo).unwrap();
        let run_git = |args: &[&str]| {
            let out = Command::new("git")
                .args(args)
                .current_dir(&repo)
                .env("GIT_AUTHOR_NAME", "t")
                .env("GIT_AUTHOR_EMAIL", "t@t")
                .env("GIT_COMMITTER_NAME", "t")
                .env("GIT_COMMITTER_EMAIL", "t@t")
                .output()
                .unwrap();
            assert!(out.status.success(), "git {args:?} failed");
        };
        run_git(&["init"]);
        std::fs::write(repo.join("f.txt"), "one\ntwo\n").unwrap();
        run_git(&["add", "f.txt"]);
        run_git(&["commit", "-m", "init"]);
        std::fs::write(repo.join("f.txt"), "one\nthree\nfour\n").unwrap();

        let actor = json!({"id": "reviewer-b"});
        let row_id = {
            let j = open(&db_path, true).unwrap();
            let id = j
                .write_ticket(
                    true,
                    &json!({"title": "Async diff", "state": "Agent Review"}),
                    &actor,
                    true,
                )
                .unwrap()["issue"]["id"]
                .as_i64()
                .unwrap();
            j.db.execute(
                "INSERT INTO todo_runs(issue,revision,owner,role,agent,attempt,status,started_ms,workspace)
                 VALUES(?1,0,'o','implementation','codex-worker',0,'handoff',1,?2)",
                params![id, repo.to_string_lossy().as_ref()],
            )
            .unwrap();
            j.db.execute(
                "INSERT INTO todo_telemetry(issue,run,harness,reviewer,outcome,rework_count,findings_count,loc_added,loc_removed,recorded_ms)
                 VALUES(?1,1,'codex-worker','reviewer-b','approved_first_pass',0,0,0,0,1)",
                [id],
            )
            .unwrap();
            j.db.last_insert_rowid()
        };

        {
            let worker = DiffLocWorker::spawn();
            worker.enqueue(DiffLocJob {
                db_path: db_path.clone(),
                row_id,
                workspace: repo.to_string_lossy().into_owned(),
            });
            // Drop cleanly joins the worker after processing the queued job.
        }

        let j = open(&db_path, false).unwrap();
        let (added, removed): (i64, i64) = j
            .db
            .query_row(
                "SELECT loc_added, loc_removed FROM todo_telemetry WHERE id=?1",
                [row_id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!(added, 2);
        assert_eq!(removed, 1);
    }
}
