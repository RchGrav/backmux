//! Map project-native data to the same Symphony record used by preview,
//! agent prompts and the API. Keep the numeric local ID in native_ref.
use super::*;
impl Journal {
    pub(super) fn normalized(&self, id: i64) -> Result<Value> {
        let item = self.issue_show(&json!({"id":id,"limit":1}))?;
        let mut issue = item["issue"].clone();
        let previous:Option<String>=self.db.query_row("SELECT output FROM todo_runs WHERE issue=? AND revision=? AND output IS NOT NULL ORDER BY run DESC LIMIT 1",
 params![id,issue["revision"].as_i64()],|r|r.get(0)).optional().map_err(failure)?;
        let description = format!(
            "{}\nInvestigation: {}\nProposal (revision {}): {}\nPrevious report: {}",
            item["events"][0]["note"].as_str().unwrap_or(""),
            item["latest"]["investigate"].as_str().unwrap_or(""),
            issue["revision"],
            item["latest"]["propose"].as_str().unwrap_or(""),
            previous.as_deref().unwrap_or("None")
        );
        issue["description"] = json!(description);
        issue["identifier"] = json!(format!("BM-{id}"));
        issue["labels"] = json!(self.labels(id)?);
        issue["dispatchable"] = json!(
            matches!(issue["state"].as_str(), Some("approved" | "in-progress"))
                && !self.blocked(id)?
        );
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
        issue["url"] = json!(format!("backmux todo show {id}"));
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
