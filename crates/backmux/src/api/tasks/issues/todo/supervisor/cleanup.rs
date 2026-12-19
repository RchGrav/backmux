//! Retire only registered terminal workspaces. Git's ordinary worktree check
//! misses ignored files and detached commits, so verify both separately.
use super::*;
use std::{collections::BTreeMap, fs, process::Command};

pub(in super::super) fn lifecycle(
    cfg: &Config,
    db: &Path,
    path: &Path,
    id: i64,
    phase: &str,
    script: &str,
    ms: u64,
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
        let data = call(
            &mut host,
            "process.launch",
            json!({
                "mode":"job","argv":["/bin/sh","-c",script],"cwd":path,
                "env":{"BACKMUX_TODO_ID":id.to_string(),"BACKMUX_TODO_ROLE":"workspace"}
            }),
        )?;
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
fn git(path: &Path) -> Command {
    let mut cmd = Command::new("git");
    cmd.current_dir(path)
        .args(["-c", "core.hooksPath=/dev/null"])
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .env_remove("GIT_INDEX_FILE")
        .env("GIT_TERMINAL_PROMPT", "0");
    cmd
}
fn clean(c: &Context, path: &Path) -> bool {
    let out = |args: &[&str]| {
        git(path)
            .args(args)
            .output()
            .ok()
            .filter(|r| r.status.success())
            .map(|r| r.stdout)
    };
    let Some(head) = out(&["rev-parse", "HEAD"]) else {
        return false;
    };
    let Ok(head) = std::str::from_utf8(&head) else {
        return false;
    };
    if out(&["symbolic-ref", "-q", "HEAD"]).is_some()
        || !git(&c.project.root)
            .args(["merge-base", "--is-ancestor", head.trim(), "HEAD"])
            .output()
            .is_ok_and(|r| r.status.success())
        || out(&["diff", "--quiet", "HEAD", "--"]).is_none()
    {
        return false;
    }
    // No exclusion flags. This includes ignored build artifacts and private files.
    let Some(extra) = out(&["ls-files", "--others", "-z"]) else {
        return false;
    };
    let mut allowed = BTreeMap::new();
    for root in c.skills["roots"].as_array().unwrap() {
        for skill in c.skills["skills"].as_array().unwrap() {
            for (file, content) in skills::files(skill) {
                let rel = format!(
                    "{}/{}/{}",
                    root.as_str().unwrap(),
                    skill["name"].as_str().unwrap(),
                    file
                );
                allowed.insert(rel, content);
            }
        }
    }
    for raw in extra.split(|b| *b == 0).filter(|b| !b.is_empty()) {
        let Ok(rel) = std::str::from_utf8(raw) else {
            return false;
        };
        let Some(expected) = allowed.get(rel) else {
            return false;
        };
        let file = path.join(rel);
        if !file
            .symlink_metadata()
            .is_ok_and(|m| m.is_file() && m.len() == expected.len() as u64)
            || !fs::read(file).is_ok_and(|b| b == expected.as_bytes())
        {
            return false;
        }
    }
    true
}
pub(super) fn sweep(c: &Context, cfg: &Config, flow: &workflow::Flow) -> Result<()> {
    let paths = {
        let j = open(c.path, false)?;
        let mut q=j.db.prepare("SELECT w.path,w.issue,w.revision,w.identity,i.state
            FROM todo_workspaces w JOIN issues i ON i.id=w.issue
            WHERE w.status IN ('active','preparing') AND i.state IN ('closed','duplicate','wont-fix')
              AND NOT EXISTS(SELECT 1 FROM todo_runs r WHERE r.issue=i.id AND r.status='running')").map_err(failure)?;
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
        rows.collect::<rusqlite::Result<Vec<_>>>()
            .map_err(failure)?
    };
    for (path, id, rev, identity, state) in paths {
        if !flow.tracker.terminal(&state)
            || path != workspace::location(c.path, c.project, id, rev, flow)
        {
            continue;
        }
        if !path.try_exists().map_err(error)? {
            workspace::mark(c.path, &path, "removed", None)?;
            continue;
        }
        let same = || workspace::validate(c.project, &path).is_ok_and(|v| v == identity);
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
            if lifecycle(
                cfg,
                c.path,
                &path,
                id,
                "before_remove",
                script,
                flow.hooks.timeout_ms,
            )
            .is_err()
            {
                eprintln!("backmux todo · BM-{id} before_remove failed. Checking checkout safety.");
            }
        }
        let still_terminal =
            same() && clean(c, &path) && open(c.path, false)?.summary(id)?["state"] == state;
        if still_terminal
            && git(&c.project.root)
                .args(["worktree", "remove"])
                .arg(&path)
                .output()
                .is_ok_and(|r| r.status.success())
        {
            workspace::mark(c.path, &path, "removed", None)?;
        } else {
            workspace::mark(
                c.path,
                &path,
                "retained",
                Some("Inspect local changes, ignored files or unmerged history."),
            )?;
        }
    }
    Ok(())
}
