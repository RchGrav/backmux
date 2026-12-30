//! Real scheduling and accounting integration without dispatching live messages.
use super::*;
use crate::api::tasks::issues::todo::attribution_queries;
use std::{fs, os::unix::fs::PermissionsExt, process::Command};

fn git(repo: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .args(["-c", "core.hooksPath=/dev/null", "-C"])
        .arg(repo)
        .args(args)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).unwrap().trim().into()
}

#[test]
fn scoped_claims_bind_two_attempts_to_one_persistent_agent_in_local_worktrees() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().canonicalize().unwrap();
    fs::set_permissions(&root, fs::Permissions::from_mode(0o700)).unwrap();
    let repo = root.join("project");
    fs::create_dir(&repo).unwrap();
    git(&repo, &["init", "--initial-branch=dev"]);
    git(&repo, &["config", "user.name", "Interactive Test"]);
    git(&repo, &["config", "user.email", "test@example.invalid"]);
    fs::write(repo.join("source.txt"), "unchanged\n").unwrap();
    git(&repo, &["add", "source.txt"]);
    git(&repo, &["commit", "-m", "initial"]);
    git(
        &repo,
        &[
            "remote",
            "add",
            "origin",
            "https://invalid.invalid/no-network",
        ],
    );
    let original_head = git(&repo, &["rev-parse", "HEAD"]);
    let project = Project::resolve(&repo).unwrap();
    let tasks = root.join("tasks");
    fs::create_dir(&tasks).unwrap();
    fs::set_permissions(&tasks, fs::Permissions::from_mode(0o700)).unwrap();
    let path = tasks.join(format!("{}.sqlite", project.scope));
    let actor = json!({"id":"test"});
    let untouched = {
        let j = open(&path, true).unwrap();
        for (title, labels) in [
            ("Fix protocol state race", vec!["backmux-next"]),
            ("Fix concurrent scheduling", vec!["backmux-next"]),
            ("Legacy Todo", vec!["legacy"]),
            ("Other campaign work", vec!["backmux-next"]),
        ] {
            j.write_ticket(true, &json!({"title":title,"labels":labels}), &actor, true)
                .unwrap();
        }
        j.db.execute("INSERT INTO todo_control VALUES(1,'owner',0)", [])
            .unwrap();
        [j.summary(3).unwrap(), j.summary(4).unwrap()]
    };
    fs::write(repo.join("WORKFLOW.md"), format!(
        "---\ntracker:\n  kind: backmux\n  include_ids: [1, 2, 3]\n  required_labels: [backmux-next]\nworkspace:\n  root: {}\n  strategy: git-worktree\n  integration_ref: dev\n  local_only: true\npool:\n  - name: codex-persistent\n    existing_agent: amber_sentinel\n    provider: openai\n    model: gpt-6-astra\n    reasoning_effort: high\n    max_concurrent: 8\n---\nImplement the selected task locally.\n",
        root.join("worktrees").display()
    )).unwrap();
    let args = json!({"tickets":[1,2,3,4],"labels":"!legacy"});
    let flow = workflow::load(&repo, &repo, &args).unwrap();
    let c = Context {
        path: &path,
        cwd: repo.clone(),
        project: &project,
        actor: &actor,
        owner: "owner".into(),
        skills: json!({}),
        args: &args,
    };
    let mut schedule = Schedule::default();
    assert_eq!(schedule.candidates(&c, &flow.tracker, true), vec![1, 2]);
    for id in [3, 4] {
        assert!(schedule.claim(&c, &flow, &[], id).unwrap().is_none());
    }
    let mut runs = Vec::new();
    let mut next_start_ns = 0;
    for id in [1, 2] {
        let (claim, state, host, _) = schedule.claim(&c, &flow, &[], id).unwrap().unwrap();
        assert_eq!(state, "todo");
        assert!(host.is_none());
        assert_eq!(claim.plan["runner"], "interactive");
        assert_eq!(claim.plan["existing_agent"], "amber_sentinel");
        assert_eq!(claim.plan["target_model"], "gpt-6-astra");
        assert_eq!(claim.plan["reasoning_effort"], "high");
        assert!(workspace::prepare_for_flow(
            &project,
            &claim.workspace,
            &path,
            id,
            claim.revision,
            &flow
        )
        .unwrap());
        assert_eq!(git(&claim.workspace, &["rev-parse", "HEAD"]), original_head);
        assert!(claim.workspace.join(".git").is_file());
        let j = open(&path, false).unwrap();
        let claimed = attribution_queries::query_performance(
            &j,
            None,
            None,
            &json!({"by":"assignment","issue_id":id}),
        )
        .unwrap();
        let assignment = &claimed["assignments"][0];
        for field in ["provider", "resolved_model", "reasoning_effort"] {
            assert_eq!(assignment["missing_observations"][field], 1, "{claimed}");
        }
        let targets = &assignment["attempts"][0]["metrics"];
        assert_eq!(targets["target_provider"], "openai");
        assert_eq!(targets["target_model"], "gpt-6-astra");
        assert_eq!(targets["target_effort"], "high");
        let claimed_ms: i64 =
            j.db.query_row(
                "SELECT started_ms FROM todo_runs WHERE run=?",
                [claim.run],
                |r| r.get(0),
            )
            .unwrap();
        // Claims seed their usage counters at claimed_ms. Simulate subsequent
        // observations after that baseline and after the prior agent attempt.
        let start = ((claimed_ms + 1) * 1_000_000).max(next_start_ns);
        let end = start + 500_000_000;
        next_start_ns = end + 1;
        j.transaction(|| {
            binding::bind(
                &j,
                None,
                &json!({
                    "id":id,"run":claim.run,"proc_id":"0123456789ab","persistent":true,
                    "start_ns":start,"started_ms":start/1_000_000,"workspace":claim.workspace
                }),
            )?;
            j.write_ticket(
                false,
                &json!({"id":id,"action":"assign","note":"amber_sentinel"}),
                &actor,
                false,
            )?;
            j.write_ticket(
                false,
                &json!({"id":id,"action":"state","state":"In Progress"}),
                &actor,
                false,
            )?;
            Ok(())
        })
        .unwrap();
        assert!(
            super::super::super::interactive::phase(&j, &claim, "In Progress")
                .unwrap()
                .is_none()
        );
        j.write_ticket(
            false,
            &json!({"id":id,"action":"comment","note":"Still implementing"}),
            &actor,
            false,
        )
        .unwrap();
        assert!(
            super::super::super::interactive::phase(&j, &claim, "In Progress")
                .unwrap()
                .is_none()
        );
        j.transaction(|| {
            binding::bind(
                &j,
                None,
                &json!({
                    "id":id,"run":claim.run,"end_ns":end,
                    "input_tokens":id*100,"cache_read_tokens":id*10,"output_tokens":id*20,
                    "review_outcome":if id==1 {"pass"} else {"rework"},"findings_count":id-1,
                    "loc_added":id*3,"loc_removed":id
                }),
            )?;
            j.write_ticket(
                false,
                &json!({"id":id,"action":"state","state":"Supervisor Review"}),
                &actor,
                false,
            )?;
            binding::finish(&j, claim.run, end + 100_000_000)?;
            j.complete(claim.run, "handoff", "Test handoff", None, &actor)
        })
        .unwrap();
        assert!(
            super::super::super::interactive::phase(&j, &claim, "In Progress")
                .unwrap()
                .is_some()
        );
        let interval: (String, i64, i64) = j.db.query_row(
            "SELECT r.session,b.start_ns,b.end_ns FROM todo_runs r JOIN todo_bindings b USING(run) WHERE r.run=?",
            [claim.run], |r| Ok((r.get(0)?,r.get(1)?,r.get(2)?))
        ).unwrap();
        assert_eq!(
            interval,
            (format!("recording:0123456789ab@{start}..{end}"), start, end)
        );
        assert_eq!(j.summary(id).unwrap()["assignee"], "amber_sentinel");
        let report = attribution_queries::query_performance(
            &j,
            None,
            None,
            &json!({"by":"assignment","issue_id":id}),
        )
        .unwrap();
        for field in ["provider", "resolved_model", "reasoning_effort"] {
            assert_eq!(
                report["assignments"][0]["missing_observations"][field], 1,
                "{report}"
            );
        }
        // An explicit later runtime report fills observations, without rewriting routing intent.
        j.transaction(|| {
            binding::bind(
                &j,
                None,
                &json!({"run":claim.run,
            "provider":"google","model":"gemini-observed","reasoning_effort":"medium"}),
            )
        })
        .unwrap();
        j.transaction(|| {
            binding::bind(
                &j,
                None,
                &json!({"run":claim.run,
            "input_tokens":id*100,"cache_read_tokens":id*10,"output_tokens":id*20}),
            )
        })
        .unwrap();
        let report = attribution_queries::query_performance(
            &j,
            None,
            None,
            &json!({"by":"assignment","issue_id":id}),
        )
        .unwrap();
        let measured = &report["assignments"][0]["attempts"][0];
        assert_eq!(measured["provider"], "google");
        assert_eq!(measured["resolved_model"], "gemini-observed");
        assert_eq!(measured["reasoning_effort"], "medium");
        for field in ["target_provider", "target_model", "target_effort"] {
            assert_eq!(measured["metrics"][field], targets[field]);
        }
        runs.push(claim.run);
    }
    let j = open(&path, false).unwrap();
    assert_ne!(runs[0], runs[1]);
    assert_eq!(j.summary(3).unwrap(), untouched[0]);
    assert_eq!(j.summary(4).unwrap(), untouched[1]);
    let count: i64 =
        j.db.query_row(
            "SELECT count(*) FROM todo_runs WHERE issue IN (3,4)",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(count, 0);
    for (index, run) in runs.iter().enumerate() {
        let n = index as i64 + 1;
        let tokens: (i64, i64, i64) =
            j.db.query_row(
                "SELECT input,cache_read,output FROM todo_usage WHERE run=?",
                [run],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .unwrap();
        assert_eq!(tokens, (n * 100, n * 10, n * 20));
    }
    assert_eq!(git(&repo, &["branch", "--show-current"]), "dev");
    assert_eq!(git(&repo, &["rev-parse", "HEAD"]), original_head);
    assert_eq!(
        fs::read_to_string(repo.join("source.txt")).unwrap(),
        "unchanged\n"
    );
}
