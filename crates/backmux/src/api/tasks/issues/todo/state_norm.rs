//! Pure state normalization and actionable CLI subcommand hints for `backmux todo` (#132).
use super::tickets::STATES;

/// Normalize ASCII case, spaces, hyphens, and underscores into an exact canonical
/// `tickets::STATES` string so SQLite, Web UI filters, and LAN replication stay uniform.
pub(crate) fn normalize_todo_state(raw: &str) -> Option<&'static str> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    if let Some(exact) = STATES.iter().copied().find(|s| s.eq_ignore_ascii_case(trimmed)) {
        return Some(exact);
    }
    let key = compact_key(trimmed);
    STATES
        .iter()
        .copied()
        .find(|s| compact_key(s) == key)
}

fn compact_key(s: &str) -> String {
    s.chars()
        .filter(|c| !matches!(c, ' ' | '-' | '_' | '\t'))
        .map(|c| c.to_ascii_lowercase())
        .collect()
}

/// Normalize filter states accepted by `todo.list` (including `open`, `all`, and proposal states).
pub(crate) fn normalize_list_state(raw: &str) -> String {
    let trimmed = raw.trim();
    if let Some(canon) = normalize_todo_state(trimmed) {
        return canon.to_string();
    }
    match compact_key(trimmed).as_str() {
        "open" => "open".into(),
        "all" => "all".into(),
        "proposed" => "proposed".into(),
        "approved" => "approved".into(),
        "rejected" => "rejected".into(),
        _ => trimmed.to_string(),
    }
}

/// Detect common shorthand verbs (`backmux todo done 42`, `backmux todo start 42`, etc.)
/// and return an actionable `Did you mean:` hint tailored to caller supervision status.
pub(crate) fn shorthand_verb_hint(
    verb: &str,
    id_arg: Option<&str>,
    supervised: bool,
) -> Option<String> {
    let id = id_arg
        .filter(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()))
        .unwrap_or("<id>");
    let low = verb.trim().to_ascii_lowercase();
    match low.as_str() {
        "done" | "complete" | "finish" | "close" => {
            if supervised {
                Some(format!(
                    "Unknown todo subcommand '{verb}'. Did you mean: backmux todo state {id} \"Supervisor Review\"? (Supervised tickets require Supervisor sign-off before \"Done\".)"
                ))
            } else {
                Some(format!(
                    "Unknown todo subcommand '{verb}'. Did you mean: backmux todo state {id} \"Done\"?"
                ))
            }
        }
        "start" | "begin" | "claim" | "work" | "in-progress" | "in_progress" => Some(format!(
            "Unknown todo subcommand '{verb}'. Did you mean: backmux todo state {id} \"In Progress\"?"
        )),
        "review" | "handoff" | "submit" | "supervisor-review" | "supervisor_review" => {
            Some(format!(
                "Unknown todo subcommand '{verb}'. Did you mean: backmux todo state {id} \"Supervisor Review\"?"
            ))
        }
        "rework" => Some(format!(
            "Unknown todo subcommand '{verb}'. Did you mean: backmux todo state {id} \"Rework\"?"
        )),
        _ => None,
    }
}

/// Build an actionable error message when a state string cannot be normalized.
pub(crate) fn invalid_state_message(bad: &str, is_worker_under_supervisor: bool) -> String {
    let allowed = if is_worker_under_supervisor {
        "Backlog, Todo, In Progress, Agent Review, Supervisor Review, PendingCheckin"
    } else {
        "Backlog, Todo, In Progress, Agent Review, Supervisor Review, Human Review, Rework, PendingCheckin, Merging, Done, Closed, Cancelled, Duplicate"
    };
    let suggestion = match compact_key(bad).as_str() {
        "wip" | "progress" | "working" | "active" => Some("In Progress"),
        "complete" | "completed" | "finished" => {
            Some(if is_worker_under_supervisor {
                "Supervisor Review"
            } else {
                "Done"
            })
        }
        "review" | "supreview" | "supervisor" => Some("Supervisor Review"),
        "human" | "approval" => {
            Some(if is_worker_under_supervisor {
                "Supervisor Review"
            } else {
                "Human Review"
            })
        }
        _ => None,
    };
    if let Some(canon) = suggestion {
        format!(
            "Unknown workflow state '{bad}'. Did you mean \"{canon}\"? Valid states for your role: {allowed}."
        )
    } else {
        format!("Unknown workflow state '{bad}'. Valid states for your role: {allowed}.")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_case_hyphens_underscores_and_exact_states() {
        assert_eq!(normalize_todo_state("done"), Some("Done"));
        assert_eq!(normalize_todo_state("DONE"), Some("Done"));
        assert_eq!(normalize_todo_state("in-progress"), Some("In Progress"));
        assert_eq!(normalize_todo_state("in_progress"), Some("In Progress"));
        assert_eq!(normalize_todo_state("In Progress"), Some("In Progress"));
        assert_eq!(
            normalize_todo_state("supervisor-review"),
            Some("Supervisor Review")
        );
        assert_eq!(
            normalize_todo_state("supervisor_review"),
            Some("Supervisor Review")
        );
        assert_eq!(normalize_todo_state("agent-review"), Some("Agent Review"));
        assert_eq!(normalize_todo_state("human_review"), Some("Human Review"));
        assert_eq!(
            normalize_todo_state("pending-checkin"),
            Some("PendingCheckin")
        );
        assert_eq!(normalize_todo_state("rework"), Some("Rework"));
        assert_eq!(normalize_todo_state("backlog"), Some("Backlog"));
        assert_eq!(normalize_todo_state("todo"), Some("Todo"));
        assert_eq!(normalize_todo_state("bogus"), None);
    }

    #[test]
    fn emits_role_aware_shorthand_hints() {
        let h_done = shorthand_verb_hint("done", Some("42"), false).unwrap();
        assert!(h_done.contains("backmux todo state 42 \"Done\""));

        let h_done_sup = shorthand_verb_hint("done", Some("42"), true).unwrap();
        assert!(h_done_sup.contains("backmux todo state 42 \"Supervisor Review\""));

        let h_start = shorthand_verb_hint("start", Some("7"), false).unwrap();
        assert!(h_start.contains("backmux todo state 7 \"In Progress\""));

        let h_review = shorthand_verb_hint("review", None, true).unwrap();
        assert!(h_review.contains("backmux todo state <id> \"Supervisor Review\""));
    }
}
