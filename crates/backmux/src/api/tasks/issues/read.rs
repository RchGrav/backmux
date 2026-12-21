use super::{failure, Journal, Reply};
use rusqlite::{params, OptionalExtension, Row};
use serde_json::{json, Value};

const FIELDS: &str =
    "i.id,i.title,i.state,i.priority,i.assignee,i.revision,i.duplicate_of,i.updated_ms";
fn summary(row: &Row<'_>) -> rusqlite::Result<Value> {
    Ok(
        json!({"id":row.get::<_,i64>(0)?,"title":row.get::<_,String>(1)?,
        "state":row.get::<_,String>(2)?,"priority":row.get::<_,String>(3)?,
        "assignee":row.get::<_,Option<String>>(4)?,"revision":row.get::<_,i64>(5)?,
        "duplicate_of":row.get::<_,Option<i64>>(6)?,"updated_ms":row.get::<_,i64>(7)?}),
    )
}

fn event(row: &Row<'_>) -> rusqlite::Result<Value> {
    let actor: Value = serde_json::from_str(&row.get::<_, String>(2)?)
        .map_err(|_| rusqlite::Error::InvalidQuery)?;
    Ok(
        json!({"seq":row.get::<_,i64>(0)?,"time_ms":row.get::<_,i64>(1)?,"actor":actor,
        "time_utc":row.get::<_,String>(9)?,
        "task":row.get::<_,Option<String>>(3)?,"action":row.get::<_,String>(4)?,
        "state":row.get::<_,String>(5)?,"revision":row.get::<_,i64>(6)?,
        "note":row.get::<_,String>(7)?,"related":row.get::<_,Option<i64>>(8)?}),
    )
}

fn page(
    rows: rusqlite::MappedRows<'_, impl FnMut(&Row<'_>) -> rusqlite::Result<Value>>,
    limit: i64,
    field: &str,
    key: &str,
) -> Result<Value, Reply> {
    let mut entries = rows
        .collect::<rusqlite::Result<Vec<_>>>()
        .map_err(failure)?;
    let more = entries.len() > limit as usize;
    entries.truncate(limit as usize);
    let next = more.then(|| entries.last().unwrap()[key].clone());
    Ok(json!({(field):entries,"next":next}))
}

impl Journal {
    pub(super) fn summary(&self, id: i64) -> Result<Value, Reply> {
        let mut item = self
            .db
            .query_row(
                &format!("SELECT {FIELDS} FROM issues i WHERE i.id=?1"),
                [id],
                summary,
            )
            .optional()
            .map_err(failure)?
            .ok_or_else(|| {
                Reply::fail("issue_not_found", "No such issue in this project.", "issue")
            })?;
        item["labels"] = json!(self.labels(id)?);
        Ok(item)
    }

    pub(super) fn issue_list(
        &self,
        args: &Value,
        terminal: Option<&[String]>,
    ) -> Result<Value, Reply> {
        let limit = args["limit"].as_i64().unwrap_or(25);
        let state = args["state"].as_str().unwrap_or("open");
        // The manual issue store can exist before the first Todo action.
        let open = if terminal.is_some() {
            "CASE WHEN EXISTS(SELECT 1 FROM todo_tickets WHERE issue=i.id)
             THEN lower(trim(i.state)) NOT IN (SELECT value FROM json_each(?7))
             ELSE i.state NOT IN ('closed','duplicate','wont-fix') END"
        } else {
            "i.state NOT IN ('closed','duplicate','wont-fix','Closed','Duplicate','Cancelled','Canceled','Done')"
        };
        let sql=format!("SELECT {FIELDS} FROM issues i WHERE i.id>?1
            AND (?2='all' OR (?2='open' AND {open}) OR lower(i.state)=lower(?2)
                 OR (lower(?2) IN ('cancelled','canceled') AND lower(i.state) IN ('cancelled','canceled'))
                 OR (lower(?2) IN ('done','closed') AND lower(i.state) IN ('done','closed')))
            AND (?3 IS NULL OR i.priority=?3)
            AND (?4 IS NULL OR instr(lower(i.title),lower(?4))>0 OR EXISTS(
                SELECT 1 FROM issue_events e WHERE e.issue=i.id AND instr(lower(e.note),lower(?4))>0))
            AND (?5 IS NULL OR i.assignee=?5)
            ORDER BY i.id LIMIT ?6");
        let mut query = self.db.prepare(&sql).map_err(failure)?;
        let after = args["after"].as_i64().unwrap_or(0);
        let priority = args["priority"].as_str();
        let query_text = args["query"].as_str();
        let assignee = args["assignee"].as_str();
        let states = json!(terminal).to_string();
        let values = params![
            after,
            state,
            priority,
            query_text,
            assignee,
            limit + 1,
            states
        ];
        let rows = query
            .query_map(&values[..query.parameter_count()], summary)
            .map_err(failure)?;
        let mut out = page(rows, limit, "issues", "id")?;
        for row in out["issues"].as_array_mut().unwrap() {
            row["labels"] = json!(self.labels(row["id"].as_i64().unwrap())?);
        }
        Ok(out)
    }

    pub(super) fn latest_note(&self, id: i64, action: &str) -> Result<Value, Reply> {
        let note = self.db.query_row(
            "SELECT note FROM issue_events WHERE issue=?1 AND action=?2 ORDER BY seq DESC LIMIT 1",
            params![id, action], |r| r.get::<_, String>(0),
        ).optional().map_err(failure)?;
        Ok(json!(note))
    }

    pub(super) fn issue_show(&self, args: &Value) -> Result<Value, Reply> {
        let id = args["id"].as_i64().unwrap();
        let item = self.summary(id)?;
        let limit = args["limit"].as_i64().unwrap_or(25);
        let mut query = self
            .db
            .prepare(
                "SELECT seq,time_ms,actor,task,action,state,revision,note,related,
                        datetime(time_ms / 1000, 'unixepoch')
                FROM issue_events WHERE issue=?1 AND seq>?2 ORDER BY seq LIMIT ?3",
            )
            .map_err(failure)?;
        let rows = query
            .query_map(
                params![id, args["after"].as_i64().unwrap_or(0), limit + 1],
                event,
            )
            .map_err(failure)?;
        let mut out = page(rows, limit, "events", "seq")?;
        out["issue"] = item;
        for action in ["investigate", "propose", "verify"] {
            out["latest"][action] = self.latest_note(id, action)?;
        }
        for (key, sql) in [
            (
                "blocked_by",
                "SELECT requires FROM issue_dependencies WHERE issue=?1 ORDER BY requires",
            ),
            (
                "blocks",
                "SELECT issue FROM issue_dependencies WHERE requires=?1 ORDER BY issue",
            ),
        ] {
            let list = self
                .db
                .prepare(sql)
                .map_err(failure)?
                .query_map([id], |r| r.get::<_, i64>(0))
                .map_err(failure)?
                .collect::<rusqlite::Result<Vec<_>>>()
                .map_err(failure)?;
            out[key] = json!(list);
        }
        Ok(out)
    }
}
