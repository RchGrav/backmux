//! The project event number identifies one delegation even when message
//! IDs repeat. Address deliveries to a process record across executions.
use super::{event_row, failure, Journal, Reply};
use rusqlite::{params, OptionalExtension};
use serde_json::{json, Value};

impl Journal {
    pub(in crate::api::tasks) fn inbox(
        &self,
        participant: &Value,
        args: &Value,
    ) -> Result<Value, Reply> {
        let after = args["after"].as_i64().unwrap_or(0);
        let limit = args["limit"].as_i64().unwrap_or(20);
        let mut query = self
            .db
            .prepare(
                "SELECT seq,time_ms,participant,action,detail,task FROM events
             WHERE seq>?1 AND action='agent.delegate'
               AND json_extract(detail,'$.status')='ok'
               AND json_extract(detail,'$.delivery.store')=?2
               AND json_extract(detail,'$.delivery.process')=?3
               AND json_type(detail,'$.delivery.id')='text'
             ORDER BY seq LIMIT ?4",
            )
            .map_err(failure)?;
        let found = query
            .query_map(
                params![
                    after,
                    participant["store"].as_str(),
                    participant["process"].as_str(),
                    limit + 1
                ],
                |row| Ok((event_row(row)?, row.get::<_, String>(5)?)),
            )
            .map_err(failure)?;
        let mut events = Vec::new();
        let mut next = Value::Null;
        for hit in found {
            let (mut event, task) = hit.map_err(failure)?;
            if events.len() == limit as usize {
                next = events
                    .last()
                    .map(|v: &Value| v["seq"].clone())
                    .unwrap_or_default();
                break;
            }
            event["task"] = self.task(&task)?;
            let response = self.last_response(&task, event["seq"].as_i64().unwrap())?;
            event["revision"] = response.get("seq").unwrap_or(&event["seq"]).clone();
            event["response"] = response;
            events.push(event);
        }
        Ok(json!({"events":events,"next":next,"participant":participant}))
    }

    fn last_response(&self, task: &str, seq: i64) -> Result<Value, Reply> {
        self.db
            .query_row(
                "SELECT seq,time_ms,participant,action,detail FROM events
              WHERE task=?1 AND seq>?2 AND action='task.respond'
              AND json_extract(detail,'$.handoff')=?2 ORDER BY seq DESC LIMIT 1",
                params![task, seq],
                event_row,
            )
            .optional()
            .map(|r| r.unwrap_or_default())
            .map_err(failure)
    }

    pub(in crate::api::tasks) fn respond(
        &self,
        participant: &Value,
        args: &Value,
    ) -> Result<Value, Reply> {
        let task = args["task"].as_str().unwrap();
        let seq = args["handoff"].as_i64().unwrap();
        let actor = participant["id"].as_str().unwrap();
        let matches=self.db.query_row(
            "SELECT EXISTS(SELECT 1 FROM events WHERE seq=?1 AND task=?2 AND action='agent.delegate'
             AND json_extract(detail,'$.status')='ok'
             AND json_extract(detail,'$.delivery.store')=?3
             AND json_extract(detail,'$.delivery.process')=?4
             AND json_type(detail,'$.delivery.id')='text')",
            params![seq,task,participant["store"].as_str(),participant["process"].as_str()],|row|row.get::<_,bool>(0)
        ).map_err(failure)?;
        if !matches {
            return Err(Reply::fail(
                "handoff_missing",
                "Choose a delegation from task.inbox for this process.",
                "task.respond",
            ));
        }
        let last = self.last_response(task, seq)?;
        let status = &args["status"];
        let mut detail = json!({"handoff":seq,"revision":args["revision"],"status":status});
        let info = self.task(task)?;
        if last["participant"] == actor
            && last["detail"]["revision"] == args["revision"]
            && last["detail"]["status"] == *status
        {
            return Ok(json!({"task":info,"handoff":seq,"revision":last["seq"],"status":status}));
        }
        if args["revision"] != last["seq"].as_i64().unwrap_or(seq)
            || matches!(
                last["detail"]["status"].as_str(),
                Some("completed" | "declined")
            )
        {
            return Err(Reply::fail(
                "handoff_changed",
                "Refresh task.inbox. The response changed or this delegation is closed.",
                "task.respond",
            ));
        }
        if status != "declined" {
            let Some((_, since)) = self.current(actor)?.filter(|(id, _)| id == task) else {
                return Err(Reply::fail(
                    "not_selected",
                    "Select this task before reporting progress.",
                    "task.respond",
                ));
            };
            detail["since"] = json!(since);
        }
        let revision = self.event(task, actor, "task.respond", &detail)?;
        Ok(json!({"task":info,"handoff":seq,"revision":revision,"status":status}))
    }
}
