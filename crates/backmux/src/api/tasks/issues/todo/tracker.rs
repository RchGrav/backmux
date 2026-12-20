//! Map project issues to the Backmux Todo record used by preview,
//! agent prompts and the API. Keep the numeric local ID in native_ref.
use super::*;
pub(super) fn issue_url(id: i64) -> String {
    format!("backmux todo show {id}")
}

impl Journal {
    pub(super) fn normalized(&self, id: i64, tracker: &workflow::Tracker) -> Result<Value> {
        let item = self.issue_show(&json!({"id":id,"limit":1}))?;
        let mut issue = item["issue"].clone();
        issue["description"] = self
            .db
            .query_row(
                "SELECT description FROM todo_tickets WHERE issue=?",
                [id],
                |r| r.get::<_, Option<String>>(0),
            )
            .optional()
            .map_err(failure)?
            .map_or_else(|| item["events"][0]["note"].clone(), |d| json!(d));
        // The first event is the report. Findings and proposals live in later
        // events, sometimes beyond the first history page. Include them on
        // manual previews as well as after enrollment, including old checkouts.
        let revision = issue["revision"].as_i64().unwrap();
        if revision > 0 || item["latest"]["investigate"].is_string() {
            let mut text = issue["description"].as_str().unwrap_or_default().to_owned();
            if let Some(note) = item["latest"]["investigate"].as_str() {
                text.push_str(&format!("\nInvestigation: {note}"));
            }
            if let Some(note) = item["latest"]["propose"].as_str() {
                text.push_str(&format!("\nProposal (revision {revision}): {note}"));
            }
            let previous: Option<String> = self.db.query_row(
                "SELECT output FROM todo_runs WHERE issue=? AND revision=? AND output IS NOT NULL ORDER BY run DESC LIMIT 1",
                params![id, revision], |r| r.get(0),
            ).optional().map_err(failure)?;
            if let Some(report) = previous {
                text.push_str(&format!("\nPrevious report: {report}"));
            }
            issue["description"] = json!(text);
        }
        issue["identifier"] = json!(format!("BM-{id}"));
        issue["labels"] = json!(self.labels(id)?);
        issue["dispatchable"] =
            json!(tracker.dispatchable(self, id, issue["state"].as_str().unwrap())?);
        issue["native_ref"] = json!({"id":id,"revision":issue["revision"]});
        issue["branch_name"] = Value::Null;
        issue["created_at"] = json!(self.db.query_row("SELECT strftime('%Y-%m-%dT%H:%M:%fZ',time_ms/1000.0,'unixepoch') FROM issue_events WHERE issue=? ORDER BY seq LIMIT 1",[id],|r|r.get::<_,String>(0)).map_err(failure)?);
        issue["updated_at"] = json!(self
            .db
            .query_row(
                "SELECT strftime('%Y-%m-%dT%H:%M:%fZ',updated_ms/1000.0,'unixepoch') FROM issues WHERE id=?",
                [id],
                |r| r.get::<_, String>(0)
            )
            .map_err(failure)?);
        issue["url"] = json!(issue_url(id));
        let mut blockers = vec![];
        for dep in item["blocked_by"].as_array().unwrap() {
            let other = self.summary(dep.as_i64().unwrap())?;
            blockers
                .push(json!({"id":dep.to_string(),"identifier":format!("BM-{dep}"),"state":other["state"]}));
        }
        issue["blocked_by"] = json!(blockers);
        issue["id"] = json!(id.to_string());
        issue["assignee_id"] = issue["assignee"].clone();
        issue["priority"] = match issue["priority"].as_str() {
            Some("critical") => json!(1),
            Some("high") => json!(2),
            Some("normal") => json!(3),
            Some("low") => json!(4),
            _ => Value::Null,
        };
        Ok(issue)
    }
}
