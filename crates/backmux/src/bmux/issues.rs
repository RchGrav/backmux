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
}
