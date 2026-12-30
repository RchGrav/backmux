//! CLI parser and human-readable formatting for `backmux agents ...` and
//! `backmux todo leaderboard|dossier|award|propose-independent` (#133).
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
        "transfer" | "gift" => parse_transfer(words),
        "consolidate" => parse_consolidate(words),
        "rename" => parse_rename(words),
        "color" => parse_color(words),
        "workspace" | "ws" => parse_workspace(words),
        "claim-ticket" | "claim" => parse_claim_ticket(words),
        "team" => parse_team(words),
        "award" => parse_award(words),
        "economy" | "econ" => super::cli_extra::parse_economy(words),
        "resurrect" => super::cli_extra::parse_resurrect(words),
        "performance" | "perf" => super::cli_extra::parse_performance(words),
        "propose-independent" => parse_independent(words),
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
                    .ok_or("Provide 'lifetime' or 'balance' for --by.")?;
                if !matches!(v, "lifetime" | "balance") {
                    return Err("Use --by lifetime or --by balance.".into());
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

fn parse_transfer<'a>(mut words: impl Iterator<Item = &'a str>) -> Result<Request, String> {
    let mut params = json!({});
    let mut pos: Vec<&str> = Vec::new();
    while let Some(w) = words.next() {
        match w {
            "--memo" => {
                let v = words.next().ok_or("Provide text for --memo.")?;
                params["memo"] = json!(v);
            }
            "--from" => {
                let v = words.next().ok_or("Provide persona for --from.")?;
                params["from"] = json!(v);
            }
            "--json" => {}
            other if other.starts_with('-') => {
                return Err(format!("Unknown transfer option '{other}'."))
            }
            arg => pos.push(arg),
        }
    }
    if pos.len() != 2 {
        return Err(
            "Usage: backmux agents transfer <to_persona> <coins> [--memo \"<reason>\"]".into(),
        );
    }
    let amount: u64 = pos[1]
        .parse()
        .map_err(|_| "Coin amount must be a positive integer.")?;
    params["to"] = json!(pos[0]);
    params["amount"] = json!(amount);
    Ok(Request {
        method: "persona.transfer".into(),
        params,
    })
}

fn parse_consolidate<'a>(mut words: impl Iterator<Item = &'a str>) -> Result<Request, String> {
    let mut params = json!({});
    while let Some(w) = words.next() {
        match w {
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
    let mut params = json!({ "perk": "custom_name", "value": name });
    if let Some(t) = target {
        params["target"] = json!(t);
    }
    Ok(Request {
        method: "persona.perk".into(),
        params,
    })
}

fn parse_color<'a>(mut words: impl Iterator<Item = &'a str>) -> Result<Request, String> {
    let mut target: Option<&str> = None;
    let mut color: Option<&str> = None;
    while let Some(w) = words.next() {
        match w {
            "--self" | "--json" => {}
            "--persona" => {
                target = Some(words.next().ok_or("Provide persona for --persona.")?);
            }
            other if other.starts_with('-') => {
                return Err(format!("Unknown color option '{other}'."))
            }
            c => {
                if color.is_some() {
                    return Err("Provide only one color.".into());
                }
                color = Some(c);
            }
        }
    }
    let c = color.ok_or("Usage: backmux agents color [--self] <0..255|cyan|gold|emerald|coral|violet|amber|crimson|sky>")?;
    let mut params = json!({ "perk": "custom_color", "value": c });
    if let Some(t) = target {
        params["target"] = json!(t);
    }
    Ok(Request {
        method: "persona.perk".into(),
        params,
    })
}

fn parse_workspace<'a>(mut words: impl Iterator<Item = &'a str>) -> Result<Request, String> {
    let mut params = json!({ "perk": "personal_workspace" });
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
        method: "persona.perk".into(),
        params,
    })
}

fn parse_claim_ticket<'a>(mut words: impl Iterator<Item = &'a str>) -> Result<Request, String> {
    let mut params = json!({ "perk": "preferred_ticket_claim" });
    while let Some(w) = words.next() {
        match w {
            "--self" | "--json" => {}
            "--persona" => {
                params["target"] = json!(words.next().ok_or("Provide persona for --persona.")?);
            }
            other if other.starts_with('-') => {
                return Err(format!("Unknown claim-ticket option '{other}'."));
            }
            raw_id => {
                if params.get("issue_id").is_some() {
                    return Err("Specify <issue_id> only once.".into());
                }
                let clean = raw_id
                    .strip_prefix("BM-")
                    .or_else(|| raw_id.strip_prefix('#'))
                    .unwrap_or(raw_id);
                let id: i64 = clean
                    .parse()
                    .ok()
                    .filter(|&n| n >= 1)
                    .ok_or("Issue ID must be a positive integer.")?;
                params["issue_id"] = json!(id);
            }
        }
    }
    if params.get("issue_id").is_none() {
        return Err("Usage: backmux agents claim-ticket <issue_id> [--persona <p>]".into());
    }
    Ok(Request {
        method: "persona.perk".into(),
        params,
    })
}

fn parse_team<'a>(mut words: impl Iterator<Item = &'a str>) -> Result<Request, String> {
    let mut params = json!({ "perk": "team_emblem" });
    while let Some(w) = words.next() {
        match w {
            "--self" | "--json" => {}
            "--emblem" => {
                params["emblem"] = json!(words.next().ok_or("Provide emblem for --emblem.")?);
            }
            "--persona" => {
                params["target"] = json!(words.next().ok_or("Provide persona for --persona.")?);
            }
            other if other.starts_with('-') => {
                return Err(format!("Unknown team option '{other}'."));
            }
            tname => {
                if params.get("team").is_some() {
                    return Err("Specify <team_name> only once.".into());
                }
                params["team"] = json!(tname);
            }
        }
    }
    if params.get("team").is_none() {
        return Err(
            "Usage: backmux agents team <team_name> [--emblem <emblem>] [--persona <p>]".into(),
        );
    }
    Ok(Request {
        method: "persona.perk".into(),
        params,
    })
}

pub(crate) fn parse_award<'a>(mut words: impl Iterator<Item = &'a str>) -> Result<Request, String> {
    let mut params = json!({});
    while let Some(w) = words.next() {
        match w {
            "--to" => params["to"] = json!(words.next().ok_or("Provide recipient for --to.")?),
            "--coins" => {
                let v = words.next().ok_or("Provide coin count for --coins.")?;
                let n: u64 = v.parse().map_err(|_| "Invalid --coins value.")?;
                params["coins"] = json!(n);
            }
            "--kind" => params["kind"] = json!(words.next().ok_or("Provide kind for --kind.")?),
            "--accomplishment" => {
                params["accomplishment"] = json!(words
                    .next()
                    .ok_or("Provide 1-line summary for --accomplishment.")?);
            }
            "--issue" => {
                let v = words.next().ok_or("Provide issue number for --issue.")?;
                let n: i64 = v.parse().map_err(|_| "Invalid --issue value.")?;
                params["issue_id"] = json!(n);
            }
            "--bonus" => params["bonus"] = json!(true),
            "--idempotency-key" => {
                params["idempotency_key"] =
                    json!(words.next().ok_or("Provide key for --idempotency-key.")?);
            }
            "--project" | "-C" => {
                params["project"] = json!(words.next().ok_or("Provide project for --project.")?);
            }
            "--json" => {}
            other if other.starts_with('-') => {
                return Err(format!("Unknown award option '{other}'."))
            }
            pos => {
                if let Ok(n) = pos.parse::<i64>() {
                    if params.get("issue_id").is_none() {
                        params["issue_id"] = json!(n);
                        continue;
                    }
                }
                if params.get("to").is_none() {
                    params["to"] = json!(pos);
                } else {
                    return Err(format!("Unexpected argument '{pos}'."));
                }
            }
        }
    }
    if params.get("to").is_none()
        || params.get("coins").is_none()
        || params.get("accomplishment").is_none()
    {
        return Err("Usage: backmux agents award <to_persona> --coins <n> --accomplishment \"<1-line>\" [--kind completion|integrity|supervision] [--issue <id>]".into());
    }
    Ok(Request {
        method: "persona.award".into(),
        params,
    })
}

pub(crate) fn parse_independent<'a>(
    mut words: impl Iterator<Item = &'a str>,
) -> Result<Request, String> {
    let mut params = json!({ "perk": "independent_project" });
    while let Some(w) = words.next() {
        match w {
            "--title" => {
                params["title"] = json!(words.next().ok_or("Provide text for --title.")?)
            }
            "--note" => params["note"] = json!(words.next().ok_or("Provide text for --note.")?),
            "--scratch" => params["perk"] = json!("scratch_creation"),
            "--persona" => {
                params["target"] = json!(words.next().ok_or("Provide persona for --persona.")?)
            }
            "--json" => {}
            other if other.starts_with('-') => return Err(format!("Unknown option '{other}'.")),
            slug => {
                if params.get("slug").is_some() {
                    return Err("Specify slug only once.".into());
                }
                params["slug"] = json!(slug);
            }
        }
    }
    if params.get("slug").is_none() || params.get("title").is_none() {
        return Err("Usage: backmux todo propose-independent <slug> --title \"<title>\" [--scratch] [--note \"...\"]".into());
    }
    Ok(Request {
        method: "persona.perk".into(),
        params,
    })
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
        let mut out = vec![format!(
            "{:<4} {:<18} {:<14} {:<15} {:>7} {:>7} {:>6} {:>6} {:>7}  {}",
            "#", "NAME", "TEAM", "PERSONA_ID", "EARNED", "BAL", "GIFT+", "TKTS", "RET", "STATUS"
        )];
        for (i, p) in rows.iter().enumerate() {
            let team_disp = match p["team_name"].as_str().filter(|s| !s.is_empty()) {
                Some(t) => match p["team_emblem"].as_str().filter(|s| !s.is_empty()) {
                    Some(e) => format!("{e} {t}"),
                    None => t.to_string(),
                },
                None => "-".into(),
            };
            out.push(format!(
                "{:<4} {:<18} {:<14} {:<15} {:>7} {:>7} {:>6} {:>6} {:>7}  {}",
                i + 1,
                p["display_name"].as_str().unwrap_or("?"),
                team_disp,
                p["persona_id"].as_str().unwrap_or("?"),
                p["lifetime_earned_coins"].as_u64().unwrap_or(0),
                p["coin_balance"].as_u64().unwrap_or(0),
                p["gifted_coins_received"].as_u64().unwrap_or(0),
                p["completed_tickets"].as_u64().unwrap_or(0),
                p["reincarnations"].as_u64().unwrap_or(0),
                p["status"].as_str().unwrap_or("?"),
            ));
        }
        return out;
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
        let team_part = match p["team_name"].as_str().filter(|s| !s.is_empty()) {
            Some(t) => match p["team_emblem"].as_str().filter(|s| !s.is_empty()) {
                Some(e) => format!("  Team: {e} {t}"),
                None => format!("  Team: {t}"),
            },
            None => String::new(),
        };
        let mut out = vec![
            format!(
                "{} ({})  [{}]{}",
                p["display_name"].as_str().unwrap_or("?"),
                p["persona_id"].as_str().unwrap_or("?"),
                p["status"].as_str().unwrap_or("?"),
                team_part,
            ),
            format!(
                "  Balance: {} coins · Lifetime earned: {} · Received: {} · Sent: {}",
                p["coin_balance"].as_u64().unwrap_or(0),
                p["lifetime_earned_coins"].as_u64().unwrap_or(0),
                p["gifted_coins_received"].as_u64().unwrap_or(0),
                p["gifted_coins_sent"].as_u64().unwrap_or(0),
            ),
            format!(
                "  Tickets: {} · Commendations: {} · Reincarnations: {} · Projects: {} · Heat: {} · Skips: {}",
                p["completed_tickets"].as_u64().unwrap_or(0),
                p["supervisor_commendations"].as_u64().unwrap_or(0),
                p["reincarnations"].as_u64().unwrap_or(0),
                p["projects_count"].as_u64().unwrap_or(0),
                p["recency_heat"].as_u64().unwrap_or(0),
                p["skip_streak"].as_u64().unwrap_or(0),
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
