//! Campaign scope and dispatch eligibility, shared by preview and supervision.
use super::*;

#[derive(Clone, Deserialize, serde::Serialize)]
#[serde(default)]
pub(in super::super) struct Tracker {
    pub(super) kind: String,
    pub(super) provider: BTreeMap<String, Value>,
    pub(super) required_labels: Vec<String>,
    include_ids: Vec<i64>,
    #[serde(alias = "epic_id", alias = "parent")]
    parent_id: Option<i64>,
    #[serde(skip)]
    cli_ids: Option<Vec<i64>>,
    pub(super) active_states: Vec<String>,
    pub terminal_states: Vec<String>,
}
impl Default for Tracker {
    fn default() -> Self {
        Self {
            kind: "backmux".into(),
            provider: BTreeMap::new(),
            required_labels: vec![],
            include_ids: vec![],
            parent_id: None,
            cli_ids: None,
            active_states: ["todo", "in progress", "agent review", "merging", "rework"]
                .map(String::from)
                .to_vec(),
            terminal_states: ["done", "closed", "duplicate", "cancelled", "canceled"]
                .map(String::from)
                .to_vec(),
        }
    }
}
// Before the supervisor claims an approved revision it remains a manual
// issue. Apply the same workflow routes and capacity limits as a new ticket.
pub(in super::super) fn queue_state(state: &str) -> &str {
    if state == "approved" {
        "Todo"
    } else {
        state
    }
}

impl Tracker {
    pub fn terminal(&self, state: &str) -> bool {
        self.terminal_states
            .iter()
            .any(|s| s.eq_ignore_ascii_case(state.trim()))
    }
    pub fn dispatchable(&self, j: &Journal, id: i64, state: &str) -> Result<bool> {
        if !self.in_scope(j, id)? {
            return Ok(false);
        }
        if state != "approved" && !j.ticket(id)? {
            return Ok(false);
        }
        if let Some(assignee) = self.provider.get("assignee").and_then(Value::as_str) {
            if j.summary(id)?["assignee"] != assignee {
                return Ok(false);
            }
        }
        if queue_state(state).eq_ignore_ascii_case("Todo") {
            // Follow a manual duplicate to its original. A manual issue can
            // close as wont-fix, which is not a native ticket state.
            let mut stmt =
                j.db.prepare(
                    "WITH RECURSIVE deps(id) AS (
                    SELECT requires FROM issue_dependencies WHERE issue=?
                    UNION SELECT duplicate_of FROM issues i JOIN deps ON i.id=deps.id
                          WHERE duplicate_of IS NOT NULL
                 ) SELECT i.state,t.issue IS NOT NULL FROM deps d JOIN issues i ON d.id=i.id
                   LEFT JOIN todo_tickets t ON i.id=t.issue",
                )
                .map_err(failure)?;
            let mut rows = stmt.query([id]).map_err(failure)?;
            while let Some(row) = rows.next().map_err(failure)? {
                let dep: String = row.get(0).map_err(failure)?;
                let ticket: bool = row.get(1).map_err(failure)?;
                let closed = if ticket {
                    self.terminal(&dep)
                } else {
                    matches!(dep.as_str(), "closed" | "duplicate" | "wont-fix")
                };
                if !closed {
                    return Ok(false);
                }
            }
        }
        Ok(true)
    }
    pub fn active(&self, state: &str) -> bool {
        self.active_states
            .iter()
            .any(|s| s.eq_ignore_ascii_case(state.trim()))
            && !self.terminal(state)
    }
    pub fn routes(&self, j: &Journal, id: i64, state: &str) -> Result<bool> {
        Ok(self.active(queue_state(state)) && self.dispatchable(j, id, state)?)
    }
    pub fn in_scope(&self, j: &Journal, id: i64) -> Result<bool> {
        if (!self.include_ids.is_empty() && !self.include_ids.contains(&id))
            || self.cli_ids.as_ref().is_some_and(|ids| !ids.contains(&id))
        {
            return Ok(false);
        }
        if let Some(parent) = self.parent_id {
            let in_tree: bool =
                j.db.query_row(
                    "WITH RECURSIVE family(id) AS (SELECT ?1 UNION SELECT t.issue
                 FROM todo_tickets t JOIN family f ON t.parent_issue=f.id)
                 SELECT EXISTS(SELECT 1 FROM family WHERE id=?2)",
                    params![parent, id],
                    |r| r.get(0),
                )
                .map_err(failure)?;
            if !in_tree {
                return Ok(false);
            }
        }
        if self.required_labels.is_empty() {
            return Ok(true);
        }
        let labels = j.labels(id)?;
        Ok(self.required_labels.iter().all(|clause| {
            clause.split('|').any(|term| {
                term.strip_prefix('!').map_or_else(
                    || labels.iter().any(|label| label.eq_ignore_ascii_case(term)),
                    |excluded| {
                        !labels
                            .iter()
                            .any(|label| label.eq_ignore_ascii_case(excluded))
                    },
                )
            })
        }))
    }
    pub(super) fn apply_scope(&mut self, x: &Value) -> Result<()> {
        if self.include_ids.iter().any(|id| *id <= 0) || self.parent_id.is_some_and(|id| id <= 0) {
            return Err(invalid(
                "Tracker ticket and parent IDs must be positive integers.",
            ));
        }
        if let Some(value) = x.get("tickets").or_else(|| x.get("include_ids")) {
            let values = if let Some(text) = value.as_str() {
                text.split(',').map(|s| json!(s.trim())).collect::<Vec<_>>()
            } else {
                value
                    .as_array()
                    .cloned()
                    .ok_or_else(|| invalid("Use a ticket ID array or comma-separated IDs."))?
            };
            let mut ids = Vec::new();
            for v in values {
                let id = v
                    .as_i64()
                    .or_else(|| {
                        v.as_str()?
                            .strip_prefix("BM-")
                            .unwrap_or(v.as_str()?)
                            .parse()
                            .ok()
                    })
                    .filter(|id| *id > 0)
                    .ok_or_else(|| invalid("Use positive ticket IDs."))?;
                ids.push(id);
            }
            if ids.is_empty() {
                return Err(invalid("Select at least one ticket ID."));
            }
            self.cli_ids = Some(ids);
        }
        if let Some(value) = x.get("labels") {
            let extra = if let Some(text) = value.as_str() {
                text.split(',').map(str::to_owned).collect::<Vec<_>>()
            } else {
                value
                    .as_array()
                    .ok_or_else(|| invalid("Use a labels array or comma-separated expressions."))?
                    .iter()
                    .map(|v| {
                        v.as_str()
                            .map(str::to_owned)
                            .ok_or_else(|| invalid("Labels must be strings."))
                    })
                    .collect::<Result<Vec<_>>>()?
            };
            if extra.is_empty() {
                return Err(invalid("Select at least one label expression."));
            }
            self.required_labels.extend(extra);
        }
        for clause in &mut self.required_labels {
            *clause = clause
                .split('|')
                .map(|s| s.trim().to_lowercase())
                .collect::<Vec<_>>()
                .join("|");
            if clause
                .split('|')
                .any(|term| term.is_empty() || term == "!" || term.chars().any(char::is_control))
            {
                return Err(invalid("Label expressions require nonempty labels, optionally prefixed by ! or separated by |."));
            }
        }
        Ok(())
    }
    pub(super) fn scope_json(&self) -> Value {
        json!({"include_ids":self.include_ids,"tickets":self.cli_ids,
            "required_labels":self.required_labels,"parent_id":self.parent_id})
    }
}
