//! Human views of the same project operations exposed to JSON clients.
use super::{issues, operations::Request, providers::Result};
use crate::agent_text::sanitize_agent_text;
use serde_json::{json, Value};
#[path = "todo_review.rs"]
mod review;

pub(super) fn parse(args: &[String]) -> Result<Request> {
    let mut words = args.iter().map(String::as_str);
    let op = words.next().unwrap_or("status");
    let mut params = json!({});
    let number = |s: &str| {
        s.parse::<i64>()
            .map(Value::from)
            .map_err(|_| format!("Expected a number, got {s}."))
    };
    match op {
        "review" | "reopen" | "review-assign" => return review::parse(op, words),
        "bind-run" => {
            while let Some(k) = words.next() {
                if k == "--persistent" {
                    params["persistent"] = json!(true);
                    continue;
                }
                let (key, value) = if let Some(key) = k.strip_prefix("--") {
                    (
                        key.replace('-', "_"),
                        words
                            .next()
                            .ok_or_else(|| format!("Provide a value for {k}."))?,
                    )
                } else {
                    ("id".into(), k)
                };
                if params.get(&key).is_some() {
                    return Err(format!("Specify {key} only once."));
                }
                params[&key] = match key.as_str() {
                    "id" | "run" | "start_ns" | "end_ns" | "started_ms" | "finished_ms"
                    | "wall_ms" | "input_tokens" | "cache_read_tokens" | "output_tokens"
                    | "total_tokens" | "loc_added" | "loc_removed" | "findings_count" => {
                        number(value)?
                    }
                    "proc_id" | "host" | "workspace" | "persona" | "persona_id"
                    | "persona_name" | "provider" | "model" | "reasoning_effort" | "harness"
                    | "review_outcome" | "reviewer" | "external_key" | "recording_missing"
                    | "status" | "track" | "language" => json!(value),
                    _ => return Err(format!("Unknown bind-run option {k}.")),
                };
            }
            return Ok(Request {
                method: "todo.bind_run".into(),
                params,
            });
        }
        "projects" => return issues::parse_projects_subcommand(words),
        "leaderboard" | "lb" => return crate::personas::cli::parse_leaderboard(words),
        "dossier" => return crate::personas::cli::parse_dossier(words),
        "award" => return crate::personas::cli::parse_award(words),
        "propose-independent" => return crate::personas::cli::parse_independent(words),
        "state" | "edit-comment" | "resolve-comment" | "remove-comment" | "attach" | "related"
        | "supervisor" => {
            params["action"] = json!(op);
            params["id"] = number(words.next().ok_or("Supply the issue number.")?)?;
            let value = words
                .next()
                .ok_or("Supply the new state, supervisor, comment id, URL or related issue.")?;
            match op {
                "state" => {
                    let canon =
                        crate::api::tasks::issues::todo::state_norm::normalize_todo_state(value)
                            .unwrap_or(value);
                    params["state"] = json!(canon);
                }
                "supervisor" => params["supervisor"] = json!(value),
                "related" => params["related"] = number(value)?,
                "attach" => params["url"] = json!(value),
                _ => params["comment_id"] = number(value)?,
            }
            let mut rest_words: Vec<&str> = Vec::new();
            let mut iter = words;
            while let Some(w) = iter.next() {
                if w == "--accomplishment" {
                    let v = iter
                        .next()
                        .ok_or("Provide a 1-line summary for --accomplishment.")?;
                    params["accomplishment"] = json!(v);
                } else if w == "--unscored" {
                    params["unscored"] = json!(true);
                } else if matches!(w, "--score" | "--submission-rev") {
                    let value = iter.next().ok_or("Supply a review option value.")?;
                    if w == "--score" {
                        params["review_score"] = number(value)?;
                    } else {
                        params["submission_rev"] = json!(value);
                    }
                } else if w == "--note" {
                    rest_words.push(iter.next().ok_or("Supply a review note.")?);
                } else {
                    rest_words.push(w);
                }
            }
            let note = rest_words.join(" ");
            if !note.is_empty() {
                params["note"] = json!(note);
            }
            return Ok(Request {
                method: "todo.update".into(),
                params,
            });
        }
        "master" => {
            let sub = words.next().unwrap_or("status");
            params["mode"] = json!(sub);
            match sub {
                "status" | "reconcile" => {}
                "set" => {
                    let peer = words.next().ok_or("Specify target peer for master set.")?;
                    params["peer"] = json!(peer);
                }
                "promote" => {
                    for k in words {
                        if k == "--force-detach" {
                            params["force_detach"] = json!(true);
                        } else {
                            return Err(format!("Unknown option {k}."));
                        }
                    }
                }
                "recover" => {
                    while let Some(k) = words.next() {
                        if k == "--from" {
                            let peer = words.next().ok_or("Provide a peer for --from.")?;
                            params["peer"] = json!(peer);
                        } else if !k.starts_with('-') && params.get("peer").is_none() {
                            params["peer"] = json!(k);
                        } else {
                            return Err(format!("Unknown option {k}."));
                        }
                    }
                    if params.get("peer").is_none() {
                        return Err("Specify --from <peer> for master recover.".into());
                    }
                }
                "voters" => {
                    let list: Vec<&str> = words.filter(|s| !s.starts_with('-')).collect();
                    if !list.is_empty() {
                        params["peers"] = json!(list);
                    }
                }
                other => return Err(format!("Unknown master subcommand {other}.")),
            }
        }
        "checkout" | "unlock" => {
            let mut id_set = false;
            for k in words {
                if k == "--force" {
                    params["force"] = json!(true);
                } else if k.starts_with('-') {
                    return Err(format!("Unknown option {k}."));
                } else if !id_set {
                    params["id"] = number(k)?;
                    id_set = true;
                } else {
                    return Err("Specify issue id only once.".into());
                }
            }
            if !id_set {
                return Err(format!("Supply issue id for todo {op}."));
            }
        }
        "sync" => {
            while let Some(k) = words.next() {
                match k {
                    "--pull" => params["direction"] = json!("pull"),
                    "--push" => params["direction"] = json!("push"),
                    "--status" => params["mode"] = json!("status"),
                    "--remote-cwd" => {
                        let v = words.next().ok_or("Provide a value for --remote-cwd.")?;
                        params["remote_cwd"] = json!(v);
                    }
                    other if other.starts_with('-') => {
                        return Err(format!("Unknown option {other}."))
                    }
                    peer => {
                        if params.get("peer").is_some() {
                            return Err("Specify peer only once.".into());
                        }
                        params["peer"] = json!(peer);
                    }
                }
            }
        }
        "export" | "import" => {
            while let Some(k) = words.next() {
                if op == "import" && k == "--replace" {
                    params["replace"] = json!(true);
                } else if k == "--file" {
                    let v = words.next().ok_or("Provide a value for --file.")?;
                    if params.get("file").is_some() {
                        return Err("Specify file only once.".into());
                    }
                    params["file"] = json!(v);
                } else if k.starts_with('-') {
                    return Err(format!("Unknown option {k}."));
                } else {
                    if params.get("file").is_some() {
                        return Err("Specify file only once.".into());
                    }
                    params["file"] = json!(k);
                }
            }
        }
        "init" | "skills" | "deploy" | "run" | "preview" | "status" | "runs" | "stop" => {
            while let Some(k) = words.next() {
                let key = if let Some(opt) = k.strip_prefix("--") {
                    opt.replace('-', "_")
                } else if op == "run" || (matches!(op, "preview" | "deploy") && k.ends_with(".md"))
                {
                    "workflow".into()
                } else {
                    "id".into()
                };
                if params.get(&key).is_some() {
                    return Err(format!("Specify {key} only once."));
                }
                let value = if k == "--hooks" {
                    json!(true)
                } else if k.starts_with("--") {
                    let v = words
                        .next()
                        .ok_or_else(|| format!("Provide a value for {k}."))?;
                    match key.as_str() {
                        "harness" | "skills_dir" | "workflow" | "tickets" | "labels" => json!(v),
                        "command" => serde_json::from_str(v)
                            .map_err(|_| "Pass a JSON array of ACP arguments.")?,
                        _ => number(v)?,
                    }
                } else {
                    if key == "workflow" {
                        json!(k)
                    } else {
                        number(k)?
                    }
                };
                params[key] = value;
            }
        }
        _ => {
            let supervised = std::env::var("BACKMUX_SUPERVISOR_ID")
                .ok()
                .is_some_and(|s| !s.trim().is_empty());
            if let Some(hint) = crate::api::tasks::issues::todo::state_norm::shorthand_verb_hint(
                op,
                args.get(1).map(String::as_str),
                supervised,
            ) {
                return Err(hint);
            }
            let mut req = issues::parse(args)?;
            req.method = req.method.replacen("issue.", "todo.", 1);
            if let Some(st) = req.params["state"].as_str() {
                let norm = if req.method == "todo.list" {
                    crate::api::tasks::issues::todo::state_norm::normalize_list_state(st)
                } else {
                    crate::api::tasks::issues::todo::state_norm::normalize_todo_state(st)
                        .unwrap_or(st)
                        .to_string()
                };
                req.params["state"] = json!(norm);
            }
            return Ok(req);
        }
    }
    Ok(Request {
        method: format!("todo.{op}"),
        params,
    })
}

pub(crate) fn lines(result: &Value) -> Vec<String> {
    let d = &result["data"];
    if result["status"] != "ok" {
        return issues::lines(result);
    }
    let mut out = Vec::new();
    let text = |v: &Value| v.as_str().unwrap_or_default().to_owned();
    if let Some(proj_lines) = issues::format_project_lines(d) {
        return proj_lines.iter().map(|v| sanitize_agent_text(v)).collect();
    }
    if let Some(mode) = d["mode"].as_str() {
        match mode {
            "exported" | "imported" => {
                let (verb, prep) = if mode == "exported" {
                    ("Exported", "to")
                } else {
                    ("Imported", "from")
                };
                out.push(format!(
                    "{verb} {} issues ({} events) {prep} {}",
                    d["issues"],
                    d["events"],
                    text(&d["file"])
                ));
            }
            "status" => {
                if d.get("master_node_id").is_some() {
                    out.push(format!(
                        "Todo master: {} (epoch {}, quorum {}, self={}, head_seq={})",
                        text(&d["master_alias"]),
                        d["epoch"],
                        d["quorum_size"],
                        if d["is_master"] == true {
                            "master"
                        } else {
                            "replica"
                        },
                        d["head_seq"],
                    ));
                    if let Some(n) = d["outbox_pending"].as_i64().filter(|&n| n > 0) {
                        out.push(format!("  outbox pending: {n}"));
                    }
                    if let Some(n) = d["fenced_runs"].as_i64().filter(|&n| n > 0) {
                        out.push(format!("  fenced runs: {n}"));
                    }
                } else {
                    out.push(format!(
                        "Sync store {} · latest seq {}",
                        text(&d["store_id"]),
                        d["latest_seq"]
                    ));
                    for c in d["cursors"].as_array().into_iter().flatten() {
                        out.push(format!(
                            "  {}  pulled={}  pushed={}",
                            text(&c["peer"]),
                            c["last_pulled_seq"],
                            c["last_pushed_seq"]
                        ));
                    }
                }
            }
            "set" | "promote" => {
                out.push(format!(
                    "Todo master is now {} (epoch {})",
                    text(&d["master_alias"]),
                    d["epoch"]
                ));
            }
            "recover" => {
                out.push(format!(
                    "Recovered from {} · epoch {} · verified {} events (head_seq={})",
                    text(&d["from_peer"]),
                    d["epoch"],
                    d["events_verified"],
                    d["head_seq"]
                ));
            }
            "sync" => {
                for p in d["peers"].as_array().into_iter().flatten() {
                    out.push(format!(
                        "Synced {} · pulled +{} ({} skipped) · pushed +{} ({} skipped)",
                        text(&p["peer"]),
                        p["pulled_applied"],
                        p["pulled_skipped"],
                        p["pushed_applied"],
                        p["pushed_skipped"],
                    ));
                }
            }
            "apply" => {
                out.push(format!(
                    "Applied {} events ({} skipped) from {}",
                    d["applied"],
                    d["skipped"],
                    text(&d["peer"])
                ));
            }
            _ => out.push(format!(
                "todo.sync {mode}: {} events",
                d["events"].as_array().map_or(0, Vec::len)
            )),
        }
    } else if d.get("attempt_id").is_some() && d.get("run").is_some() {
        out.push(format!(
            "#{}  run {}  attempt {}  {}",
            d["issue_id"],
            d["run"],
            d["attempt_id"],
            text(&d["session"])
        ));
    } else if let Some(created) = d["created"].as_str() {
        out.push(format!("Created {created}"));
    } else if let Some(skills) = d["skills"].as_array() {
        if let Some(root) = d["workspace"].as_str() {
            out.push(format!("Deployed to {root}"));
        }
        for root in d["roots"].as_array().unwrap() {
            out.push(text(root));
            for skill in skills {
                out.push(format!("  {}/SKILL.md", text(&skill["name"])));
            }
        }
    } else if let Some(counts) = d["counts"].as_object() {
        let mut merged = std::collections::BTreeMap::<&str, i64>::new();
        for (s, n) in counts {
            *merged.entry(display_state(s)).or_insert(0) += n.as_i64().unwrap_or(0);
        }
        out.push(format!(
            "Project work   ·   {}",
            merged
                .iter()
                .map(|(s, n)| format!("{n} {s}"))
                .collect::<Vec<_>>()
                .join("   ")
        ));
        if d["supervisor"]["active"] == true {
            out.push(format!(
                "Supervisor {}   ·   {} active",
                text(&d["supervisor"]["id"]),
                d["supervisor"]["running"]
            ));
        } else {
            out.push("Supervisor inactive · backmux todo run starts eligible work.".into());
        }
        if let Some(msg) = d["supervisor"]["workflow_error"].as_str() {
            out.push(format!("Workflow error · {msg}"));
        }
        if d["supervisor"]["recovery_needed"] == true {
            out.push(
                "Interrupted work · inspect runs and restart the supervisor to recover.".into(),
            );
        }
        for row in d["issues"].as_array().unwrap() {
            let mut line = format!(
                "#{}  {:8}  {:16}  {:15}  {}",
                row["id"],
                text(&row["priority"]),
                display_state(&text(&row["state"])),
                text(&row["next_action"]),
                text(&row["title"])
            );
            if let Some(owner) = row["assignee"].as_str() {
                line.push_str(&format!("  · {owner}"));
            }
            out.push(line);
            if let Some(proposal) = row["proposal"].as_str() {
                out.push(format!("  Proposal {} · {proposal}", row["revision"]));
                out.push(format!(
                    "  Review history · backmux issue show {}",
                    row["id"]
                ));
                out.push(format!(
                    "  Approve · backmux issue approve {} {}",
                    row["id"], row["revision"]
                ));
            }
        }
        if d["issues"] == json!([]) {
            out.push("No open work on this page.".into())
        }
        if d["after"].as_i64().unwrap_or(0) == 0 {
            out.push(format!(
                "Recent activity   ·   {} events",
                d["change_count"]
            ));
            for change in d["changes"].as_array().unwrap() {
                out.push(format!(
                    "{} UTC  #{}  {}  {}",
                    text(&change["time_utc"]),
                    change["id"],
                    text(&change["action"]),
                    text(&change["note"])
                        .lines()
                        .next()
                        .unwrap_or("")
                        .chars()
                        .take(110)
                        .collect::<String>()
                ));
            }
        }
    } else if let Some(runs) = d["runs"].as_array() {
        for run in runs {
            out.push(format!(
                "#{}  run {}  {}  {}  {}  {}",
                run["id"],
                run["run"],
                text(&run["role"]),
                text(&run["agent"]),
                text(&run["status"]),
                text(&run["workspace"])
            ));
            if let Some(steps) = run["steps"].as_array() {
                for step in steps {
                    if step["phase"] != "turn" {
                        out.push(format!(
                            "  {} · {} · {}",
                            text(&step["phase"]),
                            text(&step["status"]),
                            text(&step["execution"]["process"])
                        ));
                    }
                }
            }
            if let Some(msg) = run["output"].as_str() {
                out.extend(msg.lines().map(str::to_owned));
            }
        }
        if runs.is_empty() {
            out.push("No attempts recorded.".into())
        }
    } else if let Some(prompt) = d["prompt"].as_str() {
        out.push(format!("Workflow   ·   {}", text(&d["workflow"])));
        for key in ["after_create", "before_run", "after_run", "before_remove"] {
            if let Some(script) = d["hooks"][key].as_str() {
                out.push(format!("Hook · {key}"));
                out.extend(script.lines().map(str::to_owned));
            }
        }
        out.extend(prompt.lines().map(str::to_owned));
    } else if d.get("stop_requested").is_some() {
        out.push("Stop requested.".into())
    } else if let Some(id) = d["supervisor"].as_str() {
        out.push(format!("Supervisor {id}   ·   {} attempts   ·   {} handed off   ·   {} failed   ·   {} stopped   ·   {} blocked   ·   {} continuations",d["attempts"],d["handoff"],d["failed"],d["stopped"],d["blocked"],d["continuation"]));
        out.push("Run backmux todo runs to inspect results.".into());
    } else {
        out = issues::lines(result);
        for comment in d["comments"].as_array().into_iter().flatten() {
            out.push(format!(
                "Comment {}{}  {}",
                comment["id"],
                if comment["resolved"] == true {
                    " (resolved)"
                } else {
                    ""
                },
                text(&comment["body"])
            ));
        }
        for link in d["attachments"].as_array().into_iter().flatten() {
            out.push(format!("{}  {}", text(&link["title"]), text(&link["url"])));
        }
        if let Some(id) = d["comment_id"].as_i64() {
            out.push(format!("Comment {id}"));
        }
    }
    out.iter().map(|v| sanitize_agent_text(v)).collect()
}

fn display_state(s: &str) -> &str {
    match s {
        "closed" | "Closed" => "Done",
        other => other,
    }
}

#[cfg(test)]
#[path = "todo_tests.rs"]
mod tests;
