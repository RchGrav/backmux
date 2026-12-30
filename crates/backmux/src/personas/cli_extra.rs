//! Extended CLI parsers & plain-text formatters for persona reports,
//! `backmux agents resurrect`, and `backmux agents performance` (`#203`, `#205`).
use crate::bmux::operations::Request;
use serde_json::{json, Value};

pub(crate) fn parse_resurrect<'a>(
    mut words: impl Iterator<Item = &'a str>,
) -> Result<Request, String> {
    let mut params = json!({});
    while let Some(w) = words.next() {
        match w {
            "--json" => {}
            "--persona" => {
                if params.get("persona_id").is_some() {
                    return Err("Specify persona to resurrect only once.".into());
                }
                params["persona_id"] =
                    json!(words.next().ok_or("Provide persona for --persona.")?);
            }
            "--run" => {
                params["run_id"] = json!(words.next().ok_or("Provide run ID for --run.")?);
            }
            "--thread" => {
                params["harness_thread_id"] =
                    json!(words.next().ok_or("Provide thread ID for --thread.")?);
            }
            "--issue" => {
                let v = words.next().ok_or("Provide issue number for --issue.")?;
                let n: i64 = v.parse().map_err(|_| "Invalid --issue value.")?;
                params["issue_id"] = json!(n);
            }
            "--project" | "-C" => {
                params["project"] = json!(words.next().ok_or("Provide project for --project.")?);
            }
            other if other.starts_with('-') => {
                return Err(format!("Unknown resurrect option '{other}'."))
            }
            sel => {
                if params.get("persona_id").is_some() {
                    return Err("Specify persona to resurrect only once.".into());
                }
                params["persona_id"] = json!(sel);
            }
        }
    }
    if params.get("persona_id").is_none() {
        return Err(
            "Usage: backmux agents resurrect <persona_name_or_id> [--run <run_id>] [--issue <id>]"
                .into(),
        );
    }
    Ok(Request {
        method: "persona.reincarnate".into(),
        params,
    })
}

pub(crate) fn parse_performance<'a>(
    mut words: impl Iterator<Item = &'a str>,
) -> Result<Request, String> {
    let mut params = json!({ "by": "model" });
    while let Some(w) = words.next() {
        match w {
            "--json" => {}
            "--by" => {
                let v = words
                    .next()
                    .ok_or("Provide 'persona', 'model', 'track', or 'assignment' for --by.")?;
                if !matches!(v, "persona" | "model" | "track" | "assignment") {
                    return Err("Use --by persona|model|track|assignment.".into());
                }
                params["by"] = json!(v);
            }
            "--track" => {
                params["track"] = json!(words.next().ok_or("Provide track for --track.")?);
            }
            "--language" => {
                params["language"] =
                    json!(words.next().ok_or("Provide language for --language.")?);
            }
            "--persona" => {
                params["persona"] = json!(words.next().ok_or("Provide persona for --persona.")?);
                if params["by"] == "model" {
                    params["by"] = json!("persona");
                }
            }
            "--family" => {
                params["task_family"] =
                    json!(words.next().ok_or("Provide family for --family.")?);
            }
            "--role" => {
                params["role"] = json!(words.next().ok_or("Provide role for --role.")?);
            }
            "--issue" => {
                let v = words.next().ok_or("Provide issue number for --issue.")?;
                let n: i64 = v.parse().map_err(|_| "Invalid --issue value.")?;
                params["issue_id"] = json!(n);
            }
            "--min-samples" => {
                let v = words.next().ok_or("Provide count for --min-samples.")?;
                let n: u64 = v.parse().map_err(|_| "Invalid --min-samples value.")?;
                params["min_samples"] = json!(n);
            }
            "--project" | "-C" => {
                params["project"] = json!(words.next().ok_or("Provide project for --project.")?);
            }
            other => return Err(format!("Unknown performance option '{other}'.")),
        }
    }
    Ok(Request {
        method: "persona.performance".into(),
        params,
    })
}

pub(crate) fn format_extra_lines(d: &Value) -> Option<Vec<String>> {
    if d.get("by").is_some()
        && (d.get("task_families").is_some()
            || d.get("personas").is_some()
            || d.get("assignments").is_some())
    {
        return Some(vec![serde_json::to_string_pretty(d).unwrap_or_default()]);
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resurrect_accepts_explicit_persona_flag_and_rejects_duplicates() {
        let request =
            parse_resurrect(["--persona", "amber_sentinel", "--run", "aabbccddeeff"].into_iter())
                .unwrap();
        assert_eq!(request.method, "persona.reincarnate");
        assert_eq!(request.params["persona_id"], "amber_sentinel");
        assert_eq!(request.params["run_id"], "aabbccddeeff");
        assert!(parse_resurrect(["--persona"].into_iter()).is_err());
        assert!(parse_resurrect(["amber_sentinel", "--persona", "other"].into_iter()).is_err());
        assert!(parse_resurrect(["--persona", "amber_sentinel", "other"].into_iter()).is_err());
    }
}
