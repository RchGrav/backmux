//! The project event number identifies one delegation even when message
//! IDs repeat. Address deliveries to a process record across executions.
use super::{event_row, failure, Journal, Reply};
use rusqlite::params;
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
            events.push(event);
        }
        Ok(json!({"events":events,"next":next,"participant":participant}))
    }
}
