//! Remove registered workspaces after a terminal transition.
use super::*;

#[allow(clippy::too_many_arguments)]
pub(in super::super) fn lifecycle(
    cfg: &Config,
    root: &Path,
    db: &Path,
    path: &Path,
    id: i64,
    phase: &str,
    script: &str,
    ms: u64,
    worker: Option<&str>,
) -> Result<()> {
    let seq = {
        let j = open(db, false)?;
        j.db.execute(
            "INSERT INTO todo_lifecycle(path,phase,started_ms,status) VALUES(?,?,?,'running')",
            params![path.to_str(), phase, now()],
        )
        .map_err(failure)?;
        j.db.last_insert_rowid()
    };
    let run = || -> Result<()> {
        let mut host = Host::open(cfg.clone()).map_err(error)?;
        let plan = if let Some(worker) = worker {
            remote::hook(worker, path, id, script, root)?
        } else {
            json!({
                "mode":"job","argv":["/bin/sh","-lc",script],"cwd":path,
                "env":{"BACKMUX_PROJECT_ROOT":root,"BACKMUX_TODO_ID":id.to_string(),"BACKMUX_TODO_ROLE":"workspace"}
            })
        };
        let data = call(&mut host, "process.launch", plan)?;
        let execution = &data["execution"];
        let mut save = || -> Result<()> {
            open(db, false)?
                .db
                .execute(
                    "UPDATE todo_lifecycle SET execution=? WHERE seq=?",
                    params![execution.to_string(), seq],
                )
                .map_err(failure)?;
            let target = serde_json::from_value(execution.clone()).map_err(error)?;
            if host
                .wait_execution(&target, Duration::from_millis(ms))?
                .exit_code
                != 0
            {
                return Err(error(format!("{phase} hook failed.")));
            }
            Ok(())
        };
        let result = save();
        if result.is_err() {
            terminate(&mut host, execution)?;
        }
        result
    };
    let result = run();
    open(db, false)?
        .db
        .execute(
            "UPDATE todo_lifecycle SET status=?,finished_ms=? WHERE seq=?",
            params![if result.is_ok() { "ok" } else { "failed" }, now(), seq],
        )
        .map_err(failure)?;
    result
}
pub(super) fn discover(c: &Context, flow: &workflow::Flow) -> Result<()> {
    if flow.workspace.local_only || flow.workspace.strategy == workspace::Strategy::GitWorktree {
        return Ok(());
    }
    let terminal = {
        let j = open(c.path, false)?;
        let mut q =
            j.db.prepare("SELECT id,revision,state FROM issues JOIN todo_tickets ON id=issue")
                .map_err(failure)?;
        let rows = q
            .query_map([], |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, i64>(1)?,
                    r.get::<_, String>(2)?,
                ))
            })
            .map_err(failure)?;
        let mut terminal = Vec::new();
        for row in rows {
            let item = row.map_err(failure)?;
            if flow.tracker.terminal(&item.2) && flow.tracker.in_scope(&j, item.0)? {
                terminal.push(item);
            }
        }
        terminal
    };
    let remote_hosts = flow.all_remote_hosts();
    if flow.worker.ssh_hosts.is_empty() {
        for (id, rev, _) in &terminal {
            let path = workspace::location(c.path, c.project, *id, flow);
            if let Err(e) =
                workspace::discover(c.project, c.path, &path, *id, *rev, flow.root.is_some())
            {
                log_issue(c, *id, 0, None, "startup cleanup", &e)
            }
        }
    }
    if !remote_hosts.is_empty() && !terminal.is_empty() {
        let ids = terminal.iter().map(|v| v.0).collect::<Vec<_>>();
        for (host, root) in &remote_hosts {
            if let Err(e) = remote::discover(c, host, root, &ids) {
                for &id in &ids {
                    log_issue(c, id, 0, Some(host), "startup cleanup", &e)
                }
            }
        }
    }
    Ok(())
}
pub(super) fn sweep(c: &Context, cfg: &Config, flow: &workflow::Flow) -> Result<()> {
    if flow.workspace.local_only || flow.workspace.strategy == workspace::Strategy::GitWorktree {
        return Ok(());
    }
    let paths = {
        let j = open(c.path, false)?;
        let mut q =
            j.db.prepare(
                "SELECT w.path,w.issue,w.revision,w.identity,i.state
            FROM todo_workspaces w JOIN issues i ON i.id=w.issue
            WHERE w.status IN ('active','preparing')
              AND NOT EXISTS(SELECT 1 FROM todo_runs r WHERE r.issue=i.id AND r.status='running')",
            )
            .map_err(failure)?;
        let rows = q
            .query_map([], |r| {
                Ok((
                    PathBuf::from(r.get::<_, String>(0)?),
                    r.get::<_, i64>(1)?,
                    r.get::<_, i64>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, String>(4)?,
                ))
            })
            .map_err(failure)?;
        let mut paths = Vec::new();
        for row in rows {
            let item = row.map_err(failure)?;
            if flow.tracker.in_scope(&j, item.1)? {
                paths.push(item);
            }
        }
        paths
    };
    for (path, id, _rev, identity, state) in paths {
        if !flow.tracker.terminal(&state)
            || workspace::retain(&path)
            || path.file_name().and_then(|s| s.to_str()) != Some(format!("BM-{id}").as_str())
            || c.project.root.starts_with(&path)
        {
            continue;
        }
        if !path.try_exists().map_err(error)? {
            workspace::mark(c.path, &path, "removed", None)?;
            continue;
        }
        let same = || workspace::validate(c.path, &path).is_ok_and(|v| v == identity);
        if !same() {
            workspace::mark(
                c.path,
                &path,
                "retained",
                Some("Checkout identity changed."),
            )?;
            continue;
        }
        // Record intent first. A crash cannot trigger a second invocation of an arbitrary hook.
        workspace::mark(
            c.path,
            &path,
            "retained",
            Some("Cleanup interrupted. Inspect the checkout."),
        )?;
        if let Some(script) = &flow.hooks.before_remove {
            if let Err(e) = lifecycle(
                cfg,
                &c.project.root,
                c.path,
                &path,
                id,
                "before_remove",
                script,
                flow.hooks.timeout_ms,
                None,
            ) {
                log_issue(c, id, 0, None, "before_remove", &e);
            }
        }
        if same() && open(c.path, false)?.summary(id)?["state"] == state {
            workspace::remove(c.path, &path, &identity)?;
        } else if same() {
            workspace::mark(c.path, &path, "active", None)?;
        }
    }
    remote::sweep(c, cfg, flow)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs, os::unix::fs::PermissionsExt};

    #[test]
    fn cleanup_respects_campaign_scope_local_only_and_linked_worktree_retention() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        let project_dir = root.join("project");
        fs::create_dir(&project_dir).unwrap();
        let project = Project::resolve(&project_dir).unwrap();
        let tasks = root.join("tasks");
        fs::create_dir(&tasks).unwrap();
        fs::set_permissions(&tasks, fs::Permissions::from_mode(0o700)).unwrap();
        let db = tasks.join(format!("{}.sqlite", project.scope));
        let actor = json!({"id":"test"});
        {
            let j = open(&db, true).unwrap();
            for label in ["campaign", "legacy", "campaign"] {
                j.write_ticket(
                    true,
                    &json!({"title":"Finished", "state":"Done", "labels":[label]}),
                    &actor,
                    true,
                )
                .unwrap();
            }
        }
        let workspaces = root.join("workspaces");
        for id in 1..=3 {
            let path = workspaces.join(format!("BM-{id}"));
            workspace::prepare(&project, &path, &db, id, 0).unwrap();
            workspace::mark(&db, &path, "active", None).unwrap();
            fs::write(path.join("unpublished"), "retain when out of scope").unwrap();
        }
        // Even a damaged linked-worktree pointer must not authorize deletion.
        fs::write(
            workspaces.join("BM-3/.git"),
            "gitdir: /missing/worktrees/three",
        )
        .unwrap();
        let template = format!("---\ntracker:\n  kind: backmux\n  required_labels: [campaign]\nworkspace:\n  root: {}\n  local_only: true\n---\nLocal task\n", workspaces.display());
        fs::write(project_dir.join("WORKFLOW.md"), &template).unwrap();
        let flow = workflow::load(&project_dir, &project_dir, &json!({})).unwrap();
        let args = json!({});
        let context = Context {
            path: &db,
            cwd: project_dir.clone(),
            project: &project,
            actor: &actor,
            owner: "test".into(),
            skills: json!({}),
            args: &args,
        };
        sweep(&context, &Config::default(), &flow).unwrap();
        assert!(workspaces.join("BM-1/unpublished").is_file());
        fs::write(
            project_dir.join("WORKFLOW.md"),
            template.replace("local_only: true", "local_only: false"),
        )
        .unwrap();
        let flow = workflow::load(&project_dir, &project_dir, &json!({})).unwrap();
        sweep(&context, &Config::default(), &flow).unwrap();
        assert!(!workspaces.join("BM-1").exists());
        assert!(workspaces.join("BM-2/unpublished").is_file());
        assert!(workspaces.join("BM-3/unpublished").is_file());
    }
}
