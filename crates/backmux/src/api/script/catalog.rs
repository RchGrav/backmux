//! Project the caller's application catalog into Monty. Dispatch checks
//! the same narrowed schemas shown by discovery, including on resume.
use super::super::{validation, Config, Reply};
use serde_json::{json, Value};
use std::collections::BTreeMap;

pub(super) struct Catalog(BTreeMap<String, Value>);

fn denied() -> Reply {
    Reply::fail(
        "access_denied",
        "This operation is unavailable to the script. See script.catalog.",
        "script",
    )
}

impl Catalog {
    pub fn new(config: &Config, grant: &Value, ids: &[String]) -> Result<Self, Reply> {
        let mut specs = BTreeMap::new();
        let participant = std::cell::OnceCell::new();
        for action in super::super::catalog::registry()
            .iter()
            .filter(|a| a["monty"] == true)
        {
            let name = action["name"].as_str().unwrap();
            if grant
                .as_array()
                .is_some_and(|list| !list.iter().any(|v| v == name))
            {
                continue;
            }
            let Ok(mut spec) = config.json_action(name) else {
                continue;
            };
            let fields = spec["inputSchema"]["properties"].as_object_mut().unwrap();
            fields.remove("machine");
            if let Some(source) = fields.get_mut("source") {
                source["enum"] = json!(["local", "recording", "conversation"]);
                source["description"] =
                    json!("Search local recordings and saved conversations by default.");
            }
            if let Some(session) = fields.get_mut("session") {
                session["description"]=json!("Use a local session ID from history.list or history.search. ACP adapters are unavailable.");
            }
            if matches!(name, "message.received" | "task.inbox") {
                let actor =
                    participant.get_or_init(|| super::Runner::new(config, None).participant().ok());
                let Some(actor) = actor.as_ref().filter(|v| v["kind"] == "process") else {
                    continue;
                };
                if name == "message.received" {
                    fields.get_mut("target").unwrap()["enum"] = json!([actor["process"]]);
                    spec["example"] = json!({"target":actor["process"]});
                    spec["description"] =
                        json!("Read message history for this managed process across executions.");
                }
            } else if name == "screenshot" {
                spec["description"] = json!("Read the local process screen as text or JSON.");
            }
            specs.insert(name.into(), spec);
        }
        if !ids.is_empty() {
            if grant
                .as_array()
                .is_some_and(|list| !list.iter().any(|m| m == "request.submit"))
            {
                return Err(denied());
            }
            specs.insert(
                "request.submit".into(),
                json!({
                    "name":"request.submit","group":"requests",
                    "description":"Invoke a request supplied by the caller. Each ID can run once.",
                    "inputSchema":{"type":"object","properties":{"id":{"type":"string","enum":ids}},
                      "required":["id"],"additionalProperties":false},
                    "example":{"id":ids[0]},"returns":"The selected operation's data."
                }),
            );
        }
        if grant.as_array().is_some_and(|list| {
            list.iter()
                .any(|v| !specs.contains_key(v.as_str().unwrap()))
        }) {
            return Err(denied());
        }
        let names = specs.keys().cloned().collect::<Vec<String>>();
        for spec in specs.values_mut() {
            if let Some(links) = spec.get_mut("resultLinks").and_then(Value::as_array_mut) {
                links.retain_mut(|link| {
                    link.as_object_mut().unwrap().remove("optionalArguments");
                    names.iter().any(|n| link["action"] == *n)
                });
                if links.is_empty() {
                    spec.as_object_mut().unwrap().remove("resultLinks");
                }
            }
        }
        Ok(Self(specs))
    }

    /// Remove spent grants from both dispatch and discovery. Once empty,
    /// the remaining method set can be reopened as a read-only catalog.
    pub fn spent(&mut self, id: &str) {
        let spec = self.0.get_mut("request.submit").unwrap();
        let ids = spec["inputSchema"]["properties"]["id"]["enum"]
            .as_array_mut()
            .unwrap();
        ids.retain(|item| item != id);
        if let Some(next) = ids.first().cloned() {
            spec["example"]["id"] = next;
        } else {
            self.0.remove("request.submit");
        }
    }

    pub fn methods(&self) -> Vec<String> {
        self.0.keys().cloned().collect()
    }

    pub fn describe(&self, config: &Config, args: &Value) -> Result<Reply, Reply> {
        let (actions, recipes) = if let Some(name) = args["method"].as_str() {
            (vec![self.0.get(name).ok_or_else(denied)?], None)
        } else {
            let query = super::super::catalog::Query::new(args);
            let acts = self.0.values().filter(|spec| query.matches(spec)).collect();
            let list = if args["method"].is_null() {
                Some(super::recipes::list(config))
            } else {
                None
            };
            (acts, list)
        };
        let mut body = json!({"actions":actions,"max_calls":super::MAX_CALLS});
        if let Some(list) = recipes {
            body["recipes"] = json!(list);
        }
        Ok(Reply::ok(body))
    }

    pub fn validate(
        &self,
        config: &Config,
        method: &str,
        args: &Value,
    ) -> Result<&'static Value, Reply> {
        let spec = self.0.get(method).ok_or_else(denied)?;
        if args["target"].as_str().is_some_and(|s| s.contains('@'))
            || args["session"]
                .as_str()
                .is_some_and(|s| s.starts_with("acp:"))
        {
            return Err(denied());
        }
        let invalid =
            |e: super::super::Error| Reply::fail("invalid_arguments", &e.to_string(), method);
        validation::verify(method, &spec["inputSchema"], args).map_err(invalid)?;
        if method == "request.submit" {
            // The parent validated the full request before creating the
            // binding. Monty can only select its ID.
            return config.action(method).map_err(invalid);
        }
        config.validate(method, args).map_err(invalid)
    }
}
