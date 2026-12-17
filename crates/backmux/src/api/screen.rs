use super::{actions::Reply, native::Runner};
use serde_json::Value;

impl Runner<'_> {
    pub fn resolve(&self, token: &str) -> Result<(String, Option<i64>), Reply> {
        if self.local_processes(token).is_some() {
            match self.process(token, "info") {
                Ok(record) => {
                    return Ok((
                        record.observed.id.into(),
                        record.observed.broker_pid.map(i64::from),
                    ))
                }
                Err(e) if e.body["error"]["code"] == "not_found" => {}
                Err(e) => return Err(e),
            }
        }
        self.resolve_external(token)
    }

    pub fn screen(&self, name: &str, x: &Value) -> Result<Reply, Reply> {
        if name == "wait" {
            if let Some(wait) = self.bind_exit(x)? {
                return Ok(self.finish_exit(wait));
            }
        }
        if let Some(plan) = self.local_plan(name, x)? {
            return self.execute_terminal(plan);
        }
        self.external_screen(name, x)
    }
}
