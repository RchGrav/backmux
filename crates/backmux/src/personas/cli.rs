//! CLI parser and human-readable formatting for `backmux agents ...` and
//! persistent persona inspection, notes, and operator governance.
use crate::bmux::operations::Request;
use serde_json::{json, Value};

pub(crate) fn parse_agents_cli(args: &[String]) -> Result<Request, String> {
    let mut words = args.iter().map(String::as_str);
    let sub = words.next().unwrap_or("leaderboard");
    match sub {
        "leaderboard" | "lb" => parse_leaderboard(words),
        "dossier" | "show" => parse_dossier(words),
        "note-self" | "note" => {
            let text = words.collect::<Vec<_>>().join(" ");
            if text.trim().is_empty() {
                return Err("Usage: backmux agents note-self \"<short lesson>\"".into());
            }
            Ok(Request {
                method: "persona.note_self".into(),
                params: json!({ "body": text }),
            })
        }
        "consolidate" => parse_consolidate(words),
        "set-role" | "retire" | "whammy" => parse_governance(sub, words),
        "rename" => parse_rename(words),
        "workspace" | "ws" => parse_workspace(words),
        "resurrect" => super::cli_extra::parse_resurrect(words),
        "performance" | "perf" => super::cli_extra::parse_performance(words),
        "transfer"
        | "gift"
        | "color"
        | "claim-ticket"
        | "claim"
        | "team"
        | "award"
        | "economy"
        | "econ"
        | "propose-independent" => Ok(deprecated_request(sub)),
        other => Err(format!(
            "Unknown agents subcommand '{other}'. Run 'backmux help agents' for usage."
        )),
    }
}

pub(crate) fn parse_leaderboard<'a>(
    mut words: impl Iterator<Item = &'a str>,
) -> Result<Request, String> {
    let mut params = json!({});
    while let Some(w) = words.next() {
        match w {
            "--all" => params["all"] = json!(true),
            "--active" => params["active"] = json!(true),
            "--json" => {}
            "--by" => {
                let v = words
                    .next()
                    .ok_or("Provide 'coins' or 'rating' for --by.")?;
                if !matches!(v, "coins" | "rating") {
                    return Err("Use --by coins or --by rating.".into());
                }
                params["by"] = json!(v);
            }
            "--limit" => {
                let v = words.next().ok_or("Provide a number for --limit.")?;
                let n: u64 = v.parse().map_err(|_| "Invalid --limit value.")?;
                params["limit"] = json!(n);
            }
            other => return Err(format!("Unknown leaderboard option '{other}'.")),
        }
    }
    Ok(Request {
        method: "persona.leaderboard".into(),
        params,
    })
}

pub(crate) fn parse_dossier<'a>(
    mut words: impl Iterator<Item = &'a str>,
) -> Result<Request, String> {
    let mut params = json!({});
    while let Some(w) = words.next() {
        match w {
            "--json" | "--self" => {}
            "--brief" => params["brief"] = json!(true),
            "--search" => {
                let v = words.next().ok_or("Provide keywords for --search.")?;
                params["search"] = json!(v);
            }
            "--project" | "-C" => {
                params["project"] = json!(words.next().ok_or("Provide project for --project.")?);
            }
            other if other.starts_with('-') => {
                return Err(format!("Unknown dossier option '{other}'."))
            }
            target => {
                if params.get("target").is_some() {
                    return Err("Specify target persona only once.".into());
                }
                params["target"] = json!(target);
            }
        }
    }
    Ok(Request {
        method: "persona.dossier".into(),
        params,
    })
}

fn deprecated_request(sub: &str) -> Request {
    let method = match sub {
        "award" => "persona.award",
        "transfer" | "gift" => "persona.transfer",
        "economy" | "econ" => "persona.economy",
        _ => "persona.perk",
    };
    Request {
        method: method.into(),
        params: json!({}),
    }
}

fn parse_governance<'a>(
    sub: &str,
    mut words: impl Iterator<Item = &'a str>,
) -> Result<Request, String> {
    let target = words.next().ok_or("Provide a target persona.")?;
    let mut params = json!({"target": target});
    if sub == "set-role" {
        params["role"] = json!(words
            .next()
            .ok_or("Provide worker, reviewer, or supervisor.")?);
    }
    while let Some(word) = words.next() {
        match word {
            "--json" => {}
            "--restore" if sub == "retire" => params["retired"] = json!(false),
            "--note" if sub == "whammy" => {
                params["reason"] = json!(words.next().ok_or("Provide a reason.")?)
            }
            other => return Err(format!("Unknown {sub} option '{other}'.")),
        }
    }
    Ok(Request {
        method: format!("persona.{}", sub.replace('-', "_")),
        params,
    })
}

fn parse_consolidate<'a>(mut words: impl Iterator<Item = &'a str>) -> Result<Request, String> {
    let mut params = json!({});
    while let Some(w) = words.next() {
        match w {
            "--role" => {
                params["role"] = json!(words.next().ok_or("Provide a role for --role.")?);
            }
            "--into" => {
                let v = words.next().ok_or("Provide target persona for --into.")?;
                params["into"] = json!(v);
            }
            "--json" => {}
            other if other.starts_with('-') => {
                return Err(format!("Unknown consolidate option '{other}'."))
            }
            from => {
                if params.get("from").is_some() {
                    return Err("Specify source persona only once.".into());
                }
                params["from"] = json!(from);
            }
        }
    }
    if params.get("from").is_none() || params.get("into").is_none() {
        return Err("Usage: backmux agents consolidate <from_persona> --into <to_persona>".into());
    }
    Ok(Request {
        method: "persona.consolidate".into(),
        params,
    })
}

fn parse_rename<'a>(mut words: impl Iterator<Item = &'a str>) -> Result<Request, String> {
    let mut target: Option<&str> = None;
    let mut new_name: Option<&str> = None;
    while let Some(w) = words.next() {
        match w {
            "--self" | "--json" => {}
            "--persona" => {
                target = Some(words.next().ok_or("Provide persona for --persona.")?);
            }
            other if other.starts_with('-') => {
                return Err(format!("Unknown rename option '{other}'."))
            }
            name => {
                if new_name.is_some() {
                    return Err("Provide only one new display name.".into());
                }
                new_name = Some(name);
            }
        }
    }
    let name = new_name.ok_or("Usage: backmux agents rename <new_name>")?;
    let mut params = json!({ "name": name });
    if let Some(t) = target {
        params["target"] = json!(t);
    }
    Ok(Request {
        method: "persona.rename".into(),
        params,
    })
}

fn parse_workspace<'a>(mut words: impl Iterator<Item = &'a str>) -> Result<Request, String> {
    let mut params = json!({});
    while let Some(w) = words.next() {
        match w {
            "--self" | "--json" => {}
            "--persona" => {
                params["target"] = json!(words.next().ok_or("Provide persona for --persona.")?);
            }
            other => return Err(format!("Unknown workspace option '{other}'.")),
        }
    }
    Ok(Request {
        method: "persona.workspace".into(),
        params,
    })
}

pub(crate) fn parse_award<'a>(_words: impl Iterator<Item = &'a str>) -> Result<Request, String> {
    Ok(deprecated_request("award"))
}

pub(crate) fn parse_independent<'a>(
    _words: impl Iterator<Item = &'a str>,
) -> Result<Request, String> {
    Ok(deprecated_request("propose-independent"))
}

fn stats(p: &Value) -> String {
    let score = p["last_review_score"]
        .as_u64()
        .map(|s| format!("{s}/5"))
        .unwrap_or_else(|| "—".into());
    let tickets = p["evaluated_tickets"].as_u64().unwrap_or(0);
    let coins = p["total_coins"].as_i64().unwrap_or(0);
    let rating = if tickets == 0 {
        "—".into()
    } else {
        format!("{:.1}", coins as f64 / tickets as f64)
    };
    format!("Score: {score} · Tickets: {tickets} · Rating: {rating} · Total Coins: {coins}")
}

/// Format any `persona.*` API response into concise plain-text lines.
pub(crate) fn format_lines(result: &Value) -> Vec<String> {
    if result["status"] != "ok" {
        return vec![result["error"]["message"]
            .as_str()
            .unwrap_or("persona operation failed")
            .to_string()];
    }
    let d = &result["data"];
    if let Some(extra) = super::cli_extra::format_extra_lines(d) {
        return extra;
    }
    if d["brief"].as_bool() == Some(true) {
        if let Some(briefing) = d["briefing"].as_str() {
            return briefing.lines().map(str::to_string).collect();
        }
    }
    if let Some(rows) = d["leaderboard"].as_array() {
        if rows.is_empty() {
            return vec!["No agent personas recorded yet.".into()];
        }
        return rows
            .iter()
            .enumerate()
            .map(|(i, p)| {
                format!(
                    "{}. {} ({}) · {}",
                    i + 1,
                    p["display_name"].as_str().unwrap_or("?"),
                    p["persona_id"].as_str().unwrap_or("?"),
                    stats(p)
                )
            })
            .collect();
    }
    if let Some(matches) = d["search_matches"].as_array() {
        if matches.is_empty() {
            return vec!["No matching accomplishments found.".into()];
        }
        return matches
            .iter()
            .map(|m| {
                format!(
                    "{} ({})  [{}]  {}",
                    m["display_name"].as_str().unwrap_or("?"),
                    m["persona_id"].as_str().unwrap_or("?"),
                    m["project_label"].as_str().unwrap_or("?"),
                    m["summary"].as_str().unwrap_or(""),
                )
            })
            .collect();
    }
    if let Some(p) = d.get("persona").filter(|v| v.is_object()) {
        let mut out = vec![
            format!(
                "{} ({})",
                p["display_name"].as_str().unwrap_or("?"),
                p["persona_id"].as_str().unwrap_or("?")
            ),
            stats(p),
            format!(
                "Completed: {} · Verified returns: {} · Role: {}",
                p["completed_tickets"].as_u64().unwrap_or(0),
                p["reincarnations"].as_u64().unwrap_or(0),
                p["role_tier"].as_str().unwrap_or("worker")
            ),
        ];
        if let Some(ws) = d["workspace_dir"].as_str() {
            out.push(format!("  Workspace: {ws}"));
        }
        if let Some(cid) = d["claimed_issue_id"].as_i64() {
            out.push(format!("  Claimed assignment: BM-{cid}"));
        }
        if let Some(accs) = d["accomplishments"].as_array().filter(|a| !a.is_empty()) {
            out.push("Accomplishments:".into());
            for a in accs {
                out.push(format!(
                    "  [{}] {}",
                    a["project_label"].as_str().unwrap_or("?"),
                    a["summary"].as_str().unwrap_or(""),
                ));
            }
        }
        if let Some(notes) = d["project_notes"].as_array().filter(|n| !n.is_empty()) {
            out.push("From your previous assignment (this project):".into());
            for n in notes {
                out.push(format!("  \"{}\"", n["body"].as_str().unwrap_or("")));
            }
        }
        return out;
    }
    vec![serde_json::to_string_pretty(d).unwrap_or_default()]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(words: &[&str]) -> Request {
        parse_agents_cli(&words.iter().map(|v| v.to_string()).collect::<Vec<_>>()).unwrap()
    }

    #[test]
    fn honor_commands_route_to_scoped_actions() {
        let rename = parse(&["rename", "--self", "new_name"]);
        assert_eq!(rename.method, "persona.rename");
        assert_eq!(rename.params, json!({"name":"new_name"}));
        assert_eq!(parse(&["workspace"]).method, "persona.workspace");
        assert_eq!(
            parse(&["set-role", "agent", "reviewer"]).params["role"],
            "reviewer"
        );
        assert_eq!(
            parse(&["retire", "agent", "--restore"]).params["retired"],
            false
        );
        assert_eq!(
            parse(&["whammy", "agent", "--note", "Regression"]).params["reason"],
            "Regression"
        );
        assert_eq!(
            parse(&["consolidate", "a", "--into", "b", "--role", "supervisor"]).params["role"],
            "supervisor"
        );
    }

    #[test]
    fn retired_commands_only_reach_deprecation_handlers() {
        for word in [
            "award",
            "transfer",
            "gift",
            "color",
            "claim-ticket",
            "team",
            "propose-independent",
            "economy",
        ] {
            let request = parse(&[word]);
            assert!(matches!(
                request.method.as_str(),
                "persona.award" | "persona.transfer" | "persona.perk" | "persona.economy"
            ));
            assert_eq!(request.params, json!({}));
        }
    }

    #[test]
    fn signed_coins_and_unrated_are_not_rendered_as_balances() {
        assert_eq!(
            stats(&json!({})),
            "Score: — · Tickets: 0 · Rating: — · Total Coins: 0"
        );
        assert_eq!(
            stats(&json!({"last_review_score":1,"evaluated_tickets":1,"total_coins":-4})),
            "Score: 1/5 · Tickets: 1 · Rating: -4.0 · Total Coins: -4"
        );
    }
}
