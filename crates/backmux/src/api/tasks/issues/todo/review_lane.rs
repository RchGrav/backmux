//! Two-tier review lane routing: confirmed defects and approved subtasks flow
//! autonomously through `Agent Review`, while architectural/epic/flagged items
//! escalate to `Human Review` and pause for a human decision.
use super::*;
use serde::{Deserialize, Serialize};

fn default_true() -> bool {
    true
}

fn default_escalation_state() -> String {
    "Human Review".into()
}

fn default_human_labels() -> Vec<String> {
    ["architecture", "epic", "breaking", "human-review", "security"]
        .into_iter()
        .map(String::from)
        .collect()
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub(super) struct ReviewConfig {
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default = "default_true")]
    pub require_distinct_reviewer: bool,
    #[serde(default = "default_human_labels")]
    pub human_review_labels: Vec<String>,
    #[serde(default = "default_escalation_state")]
    pub escalation_state: String,
}

impl Default for ReviewConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            require_distinct_reviewer: true,
            human_review_labels: default_human_labels(),
            escalation_state: default_escalation_state(),
        }
    }
}

impl ReviewConfig {
    pub(super) fn normalized_escalation_state(&self) -> Result<&'static str> {
        let s = self.escalation_state.trim();
        if s.eq_ignore_ascii_case("human review") {
            Ok("Human Review")
        } else if s.eq_ignore_ascii_case("supervisor review") {
            Ok("Supervisor Review")
        } else {
            Err(Reply::fail(
                "workflow_parse_error",
                "review.escalation_state must be 'Human Review' or 'Supervisor Review'.",
                "workflow",
            ))
        }
    }
}

/// Return true when an issue carries a human-review label or epic/arch title tag.
pub(super) fn requires_human_review(j: &Journal, id: i64, cfg: &ReviewConfig) -> Result<bool> {
    if !cfg.enabled {
        return Ok(true);
    }
    let summary = j.summary(id)?;
    let title = summary["title"]
        .as_str()
        .unwrap_or("")
        .trim_start()
        .to_ascii_lowercase();
    if title.starts_with("[epic]") || title.starts_with("[arch]") || title.starts_with("[architecture]") {
        return Ok(true);
    }
    let labels = j.labels(id)?;
    Ok(labels.iter().any(|lbl| {
        cfg.human_review_labels
            .iter()
            .any(|flag| flag.eq_ignore_ascii_case(lbl.trim()))
    }))
}

/// Return the harness/agent name that last ran `role='implementation'` on `(issue, rev)`.
pub(super) fn last_implementer(j: &Journal, id: i64, rev: i64) -> Result<Option<String>> {
    j.db.query_row(
        "SELECT agent FROM todo_runs
         WHERE issue=?1 AND revision=?2 AND role='implementation'
         ORDER BY run DESC LIMIT 1",
        params![id, rev],
        |r| r.get::<_, String>(0),
    )
    .optional()
    .map_err(failure)
}

/// Transition a ticket to an escalation review state with an audit note.
pub(super) fn escalate_to_state(
    j: &Journal,
    id: i64,
    state: &str,
    note: &str,
    actor: &Value,
) -> Result<()> {
    j.transaction(|| {
        j.write_ticket(
            false,
            &json!({
                "id": id,
                "action": "state",
                "state": state,
                "note": note,
            }),
            actor,
            false,
        )
    })?;
    Ok(())
}

/// If a ticket in `Agent Review` requires escalation, move it to
/// `"Supervisor Review"` whenever a `supervisor_id` is bound on the ticket
/// (or `BACKMUX_SUPERVISOR_ID` is set), otherwise `cfg.escalation_state`.
pub(super) fn escalate_if_flagged(
    j: &Journal,
    id: i64,
    cfg: &ReviewConfig,
    actor: &Value,
) -> Result<bool> {
    if !requires_human_review(j, id, cfg)? {
        return Ok(false);
    }
    let has_supervisor = supervisor_gate::ticket_supervisor_id(j, id)?.is_some()
        || std::env::var("BACKMUX_SUPERVISOR_ID")
            .ok()
            .is_some_and(|s| !s.trim().is_empty());
    let target = if has_supervisor {
        "Supervisor Review"
    } else {
        cfg.normalized_escalation_state()?
    };
    escalate_to_state(
        j,
        id,
        target,
        &format!("Escalated to {target} (flagged architectural/epic ticket)."),
        actor,
    )?;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn escalates_flagged_items_and_keeps_defects_autonomous() {
        let j = open(Path::new("/missing-backmux-test/review_lane"), false).unwrap();
        let actor = json!({"id": "tester"});
        let defect = j
            .write_ticket(
                true,
                &json!({"title": "Fix nil check", "labels": ["bug"], "state": "Agent Review"}),
                &actor,
                true,
            )
            .unwrap()["issue"]["id"]
            .as_i64()
            .unwrap();
        let arch = j
            .write_ticket(
                true,
                &json!({"title": "Redesign IPC", "labels": ["architecture"], "state": "Agent Review"}),
                &actor,
                true,
            )
            .unwrap()["issue"]["id"]
            .as_i64()
            .unwrap();
        let epic = j
            .write_ticket(
                true,
                &json!({"title": "[EPIC] Rewrite scheduler", "state": "Agent Review"}),
                &actor,
                true,
            )
            .unwrap()["issue"]["id"]
            .as_i64()
            .unwrap();
        let cfg = ReviewConfig::default();
        assert!(!escalate_if_flagged(&j, defect, &cfg, &actor).unwrap());
        assert_eq!(j.summary(defect).unwrap()["state"], "Agent Review");
        assert!(escalate_if_flagged(&j, arch, &cfg, &actor).unwrap());
        assert_eq!(j.summary(arch).unwrap()["state"], "Human Review");
        assert!(escalate_if_flagged(&j, epic, &cfg, &actor).unwrap());
        assert_eq!(j.summary(epic).unwrap()["state"], "Human Review");
    }

    #[test]
    fn escalation_state_supports_supervisor_review_and_rejects_invalid() {
        let j = open(Path::new("/missing-backmux-test/review_lane_sup"), false).unwrap();
        let actor = json!({"id": "tester"});
        let epic = j
            .write_ticket(
                true,
                &json!({"title": "[EPIC] Split scheduler", "state": "Agent Review"}),
                &actor,
                true,
            )
            .unwrap()["issue"]["id"]
            .as_i64()
            .unwrap();
        let arch = j
            .write_ticket(
                true,
                &json!({"title": "New wire envelope", "labels": ["architecture"], "state": "Agent Review"}),
                &actor,
                true,
            )
            .unwrap()["issue"]["id"]
            .as_i64()
            .unwrap();
        let cfg = ReviewConfig {
            escalation_state: "supervisor review".into(),
            ..ReviewConfig::default()
        };
        assert_eq!(cfg.normalized_escalation_state().unwrap(), "Supervisor Review");
        assert!(escalate_if_flagged(&j, epic, &cfg, &actor).unwrap());
        assert_eq!(j.summary(epic).unwrap()["state"], "Supervisor Review");
        assert!(escalate_if_flagged(&j, arch, &cfg, &actor).unwrap());
        assert_eq!(j.summary(arch).unwrap()["state"], "Supervisor Review");

        let bad = ReviewConfig {
            escalation_state: "Merging".into(),
            ..ReviewConfig::default()
        };
        assert!(bad.normalized_escalation_state().is_err());
    }
}
