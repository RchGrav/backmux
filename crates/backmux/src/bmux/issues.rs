//! The command line and slash command submit the same typed issue requests.
use super::{operations::Request, providers::Result};
use crate::agent_text::sanitize_agent_text;
use serde_json::{json, Value};

fn number(value: Option<&String>, label: &str) -> Result<Value> {
    value
        .and_then(|s| s.parse::<i64>().ok())
        .filter(|n| *n > 0)
        .map(Value::from)
        .ok_or_else(|| format!("Provide a positive {label} number."))
}

pub(super) fn parse(args: &[String]) -> Result<Request> {
    let mut words = args.iter();
    let action = words.next().map(String::as_str).unwrap_or("list");
    let mut params = json!({});
    let method = match action {
        "list" | "show" | "create" => {
            if action == "create" {
                params["title"] = json!(words.next().ok_or("Provide an issue title.")?);
            }
            if action == "show" {
                params["id"] = number(words.next(), "issue")?;
            }
            while let Some(key) = words.next() {
                let field = key
                    .strip_prefix("--")
                    .ok_or("Use backmux help issue for the options.")?;
                if params.get(field).is_some() {
                    return Err(format!("Specify {key} only once."));
                }
                let val = words
                    .next()
                    .ok_or_else(|| format!("Provide a value for {key}."))?;
                params[field] = match (action, field) {
                    ("create", "state") => json!(val),
                    ("create", "related" | "blockedBy" | "parent" | "coins") => number(Some(val), field)?,
                    ("create", "labels") => json!(val.split(',').collect::<Vec<_>>()),
                    ("list" | "show", "limit" | "after") => number(Some(val), field)?,
                    ("list", "query" | "priority" | "state" | "assignee")
                    | ("create", "priority" | "note" | "supervisor") => json!(val),
                    _ => return Err("Use backmux help issue for the options.".into()),
                };
            }
            format!("issue.{action}")
        }
        "search" => {
            let rest = words.as_slice();
            let n = rest
                .iter()
                .take_while(|word| !word.starts_with("--"))
                .count();
            let query = rest[..n].join(" ");
            if query.trim().is_empty() {
                return Err("Provide search words.".into());
            }
            let options =
                super::operations::Options::parse(&rest[n..], &[], &["--after", "--limit"], false)?;
            params = json!({"query":query,"state":"all"});
            for field in ["after", "limit"] {
                if let Some(value) = options.value(&format!("--{field}")) {
                    params[field] = number(Some(&value), field)?;
                }
            }
            "issue.list".into()
        }
        _ => {
            params["id"] = number(words.next(), "issue")?;
            params["action"] = json!(action);
            match action {
                "approve" | "needs-info" | "revise" | "reject" => {
                    params["revision"] = number(words.next(), "revision")?
                }
                "block" | "unblock" | "duplicate" => {
                    params["related"] = number(words.next(), "related issue")?
                }
                "labels" => {
                    params["labels"] = json!(words.by_ref().collect::<Vec<_>>());
                }
                "priority" => {
                    params["priority"] = json!(words.next().ok_or("Provide a priority.")?);
                    if words.len() != 0 {
                        return Err("Choose one priority.".into());
                    }
                }
                _ => {}
            }
            if words.len() != 0 {
                params["note"] = json!(words.cloned().collect::<Vec<_>>().join(" "));
            }
            "issue.update".into()
        }
    };
    Ok(Request { method, params })
}

fn text(v: &Value) -> &str {
    v.as_str().unwrap_or("")
}

fn summary(issue: &Value) -> String {
    let mut line = format!(
        "#{}  {}  {}  {}",
        issue["id"],
        text(&issue["priority"]),
        text(&issue["state"]),
        text(&issue["title"])
    );
    if issue["revision"].as_i64().unwrap_or_default() > 0 {
        line.push_str(&format!("  · revision {}", issue["revision"]));
    }
    if let Some(owner) = issue["assignee"].as_str() {
        line.push_str(&format!("  · {owner}"));
    }
    if let Some(labels) = issue["labels"].as_array().filter(|v| !v.is_empty()) {
        line.push_str(&format!(
            "  · {}",
            labels.iter().map(text).collect::<Vec<_>>().join(", ")
        ));
    }
    if let Some(id) = issue["duplicate_of"].as_i64() {
        line.push_str(&format!("  · duplicate of #{id}"));
    }
    line
}

pub(crate) fn lines(result: &Value) -> Vec<String> {
    let data = &result["data"];
    let mut lines = Vec::new();
    if result["status"] != "ok" {
        lines.push(text(&result["error"]["message"]).to_owned());
    } else if let Some(issues) = data["issues"].as_array() {
        if issues.is_empty() {
            lines.push("No matching issues in this project.".into());
        }
        lines.extend(issues.iter().map(summary));
    } else {
        lines.push(summary(&data["issue"]));
        for (key, label) in [("blocked_by", "Depends on"), ("blocks", "Required by")] {
            if let Some(ids) = data[key].as_array().filter(|v| !v.is_empty()) {
                let labels = ids.iter().map(|id| format!("#{id}")).collect::<Vec<_>>();
                lines.push(format!("{label} {}", labels.join(", ")));
            }
        }
        if let Some(events) = data["events"].as_array() {
            if data["issue"]["state"] == "proposed" {
                lines.push(format!(
                    "Pending proposal {}  {}",
                    data["issue"]["revision"],
                    text(&data["latest"]["propose"])
                ));
            }
            lines.push("History".into());
            for event in events {
                let actor = &event["actor"];
                let who = actor["name"].as_str().unwrap_or_else(|| text(&actor["id"]));
                let link = event["related"]
                    .as_i64()
                    .map(|n| format!(" #{n}"))
                    .unwrap_or_default();
                lines.push(format!(
                    "{}  {} UTC  {}  {}{}  {}  rev {}  {}",
                    event["seq"],
                    text(&event["time_utc"]),
                    who,
                    text(&event["action"]),
                    link,
                    text(&event["state"]),
                    event["revision"],
                    text(&event["note"])
                ));
            }
        }
    }
    lines.iter().map(|line| sanitize_agent_text(line)).collect()
}

/// Strip `--project <dir|name>`, `--project=<dir|name>`, or `-C <dir|name>`
/// from `todo` / `issue` argument slices. Leading project flags before the
/// subcommand work on every verb; structured verbs also accept trailing flags.
pub(crate) fn extract_project_flag(args: &[String]) -> Result<(Option<String>, Vec<String>)> {
    let mut project: Option<String> = None;
    let mut rest = Vec::with_capacity(args.len());
    let mut idx = 0usize;
    let mut saw_subcommand = false;
    let mut allow_trailing = true;

    let set_project = |slot: &mut Option<String>, val: &str| -> Result<()> {
        let trimmed = val.trim();
        if trimmed.is_empty() {
            return Err("Provide a directory or registered name for --project.".into());
        }
        if slot.is_some() {
            return Err("Specify --project only once.".into());
        }
        *slot = Some(trimmed.to_owned());
        Ok(())
    };

    while idx < args.len() {
        let tok = args[idx].as_str();
        if tok == "--" {
            rest.extend_from_slice(&args[idx..]);
            break;
        }
        if (!saw_subcommand || allow_trailing) && matches!(tok, "--project" | "-C") {
            let val = args
                .get(idx + 1)
                .ok_or_else(|| format!("Provide a value for {tok}."))?;
            set_project(&mut project, val)?;
            idx += 2;
            continue;
        }
        if (!saw_subcommand || allow_trailing) && tok.starts_with("--project=") {
            set_project(&mut project, &tok["--project=".len()..])?;
            idx += 1;
            continue;
        }
        if !saw_subcommand && !tok.starts_with('-') {
            saw_subcommand = true;
            allow_trailing = matches!(
                tok,
                "list" | "status" | "show" | "create" | "runs" | "preview" | "skills"
                    | "deploy" | "run" | "stop" | "init" | "projects" | "export" | "import"
                    | "sync" | "master" | "checkout" | "unlock" | "leaderboard" | "lb"
                    | "dossier" | "award" | "propose-independent" | "web" | "serve" | "share"
                    | "priority" | "block" | "unblock" | "duplicate" | "related"
            );
        }
        rest.push(args[idx].clone());
        idx += 1;
    }
    Ok((project, rest))
}

pub(super) fn parse_projects_subcommand<'a>(
    mut words: impl Iterator<Item = &'a str>,
) -> Result<Request> {
    match words.next() {
        None | Some("list") => {
            for extra in words {
                if extra != "--json" {
                    return Err(format!(
                        "Unexpected argument '{extra}'. Usage: backmux todo projects [add <dir>]"
                    ));
                }
            }
            Ok(Request {
                method: "project.list".into(),
                params: json!({}),
            })
        }
        Some("add") => {
            let mut path_val: Option<&str> = None;
            for w in words {
                if w == "--json" {
                    continue;
                }
                if w.starts_with('-') || path_val.is_some() {
                    return Err("Usage: backmux todo projects add <dir>".into());
                }
                path_val = Some(w);
            }
            let dir = path_val.ok_or("Provide a directory path: backmux todo projects add <dir>.")?;
            Ok(Request {
                method: "project.add".into(),
                params: json!({ "path": dir }),
            })
        }
        Some("current") => Ok(Request {
            method: "project.current".into(),
            params: json!({}),
        }),
        Some(other) => Err(format!(
            "Unknown projects subcommand '{other}'. Usage: backmux todo projects [add <dir>]"
        )),
    }
}

pub(super) fn format_project_lines(d: &Value) -> Option<Vec<String>> {
    let mut out = Vec::new();
    if let Some(projects) = d["projects"].as_array() {
        if projects.is_empty() {
            out.push("No projects registered.".into());
        } else {
            for p in projects {
                let mark = if p["active"] == true { "*" } else { " " };
                out.push(format!(
                    "{mark} {:<18}  {:>3} open / {:<3} total  {}  [{}]",
                    text(&p["name"]),
                    p["open_count"].as_i64().unwrap_or(0),
                    p["ticket_count"].as_i64().unwrap_or(0),
                    text(&p["root"]),
                    text(&p["project_id"]),
                ));
            }
        }
        return Some(out);
    }
    if d["project"].is_object() && d["project"].get("project_id").is_some() {
        let p = &d["project"];
        out.push(format!(
            "Registered project {} at {} ({})",
            text(&p["name"]),
            text(&p["root"]),
            text(&p["project_id"]),
        ));
        return Some(out);
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    fn request(s: &str) -> Result<Request> {
        parse(&s.split_whitespace().map(str::to_owned).collect::<Vec<_>>())
    }
    #[test]
    fn maps_revisions_and_pagination_to_the_same_api() {
        assert_eq!(
            request("approve 8 3").unwrap().params,
            json!({"action":"approve","id":8,"revision":3})
        );
        assert!(request("approve 8").is_err());
        assert!(request("show 8 --priority low").is_err());
        assert_eq!(
            request("list --after 8 --state proposed").unwrap().params,
            json!({"after":8,"state":"proposed"})
        );
        assert_eq!(request("block 2 8").unwrap().params["related"], 8);
        assert_eq!(
            request("search hidden cursor --after 5").unwrap().params,
            json!({"state":"all","query":"hidden cursor","after":5})
        );
    }

    #[cfg(feature = "ai")]
    #[test]
    fn todo_and_issue_cli_extract_project_flag_and_execute_isolated() {
        use crate::bmux::api::Host;
        use crate::bmux::operations::parse as parse_cli;
        use std::os::unix::fs::DirBuilderExt;

        let argv = |words: &[&str]| words.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>();
        let (sel1, rest1) =
            extract_project_flag(&argv(&["--project", "/tmp/fluitty", "list", "--state", "all"]))
                .unwrap();
        assert_eq!(sel1.as_deref(), Some("/tmp/fluitty"));
        assert_eq!(rest1, argv(&["list", "--state", "all"]));

        let (sel2, rest2) =
            extract_project_flag(&argv(&["create", "Title", "-C", "fluitty", "--priority", "high"]))
                .unwrap();
        assert_eq!(sel2.as_deref(), Some("fluitty"));
        assert_eq!(rest2, argv(&["create", "Title", "--priority", "high"]));

        let p_list = parse_cli(&argv(&["todo", "projects"])).unwrap();
        assert_eq!(p_list.method, "project.list");
        let p_add = parse_cli(&argv(&["todo", "projects", "add", "/tmp/repo"])).unwrap();
        assert_eq!(p_add.method, "project.add");
        assert_eq!(p_add.params["path"], "/tmp/repo");

        let dir = tempfile::tempdir().unwrap();
        let store = dir.path().join("store");
        let proj_a = dir.path().join("repo_a");
        let proj_b = dir.path().join("repo_b");
        std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(store.join("tasks"))
            .unwrap();
        std::fs::create_dir_all(proj_a.join(".git")).unwrap();
        std::fs::create_dir_all(proj_b.join(".git")).unwrap();

        let dir_b_resolved =
            crate::api::projects::resolve_cli_project(&store, Some(&proj_a), &proj_b.to_string_lossy())
                .unwrap();
        let req_create_b =
            parse_cli(&argv(&["todo", "--project", &proj_b.to_string_lossy(), "create", "Only in B"]))
                .unwrap();
        let out_b = Host::local_client(store.clone())
            .with_cwd(dir_b_resolved)
            .call(&req_create_b.method, req_create_b.params)
            .unwrap();
        assert_eq!(out_b["status"], "ok");

        let by_name = crate::api::projects::resolve_cli_project(&store, Some(&proj_a), "repo_b").unwrap();
        assert_eq!(by_name, proj_b.canonicalize().unwrap());

        let out_a = Host::local_client(store)
            .with_cwd(proj_a)
            .call("todo.list", json!({ "state": "all" }))
            .unwrap();
        assert_eq!(out_a["data"]["issues"].as_array().unwrap().len(), 0);
    }
}
