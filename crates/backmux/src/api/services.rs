//! Only a trusted local application exposes installation and inference services.
//! Each session alias delegates to the matching action's schema and handler.
use super::{catalog, validation, Config, Error};
use serde_json::{json, Value};
use std::{collections::HashMap, sync::OnceLock};

pub const BMUX_CATALOG: &[(&str, &str)] = &[
    (
        "bmux.help",
        "List or search methods, or describe one method and its arguments.",
    ),
    (
        "bmux.agents.list",
        "Filter the local registry with search.",
    ),
    (
        "bmux.agents.inspect",
        "Inspect an agent, its direct provider mappings and proxy support without starting it.",
    ),
    (
        "bmux.agents.install",
        "Install an agent by registry ID. Review the package before setting confirmed.",
    ),
    (
        "bmux.agents.prepare",
        "Cache dependencies for an installed adapter by registry ID.",
    ),
    (
        "bmux.providers.list",
        "List provider definitions.",
    ),
    (
        "bmux.providers.inspect",
        "Look up a provider by provider ID.",
    ),
    (
        "bmux.providers.configure",
        "Save endpoint with a vault reference.",
    ),
    (
        "bmux.providers.test",
        "Send a paid test to a provider. Confirm the base URL for Models.dev providers.",
    ),
    (
        "bmux.models.list",
        "List models by provider, search and tools.",
    ),
    (
        "bmux.models.refresh",
        "Request a fresh catalog for provider.",
    ),
    (
        "bmux.models.inspect",
        "Look up model by provider and model ID.",
    ),
    (
        "bmux.credentials.list",
        "Confirm vault names and masked keys with the user. Only the final five characters can be visible.",
    ),
    (
        "bmux.connections.list",
        "List saved route records, including stopped brokers.",
    ),
    (
        "bmux.connections.inspect",
        "Read a route record by broker ID.",
    ),
    (
        "bmux.connections.create",
        "Start a broker with id, route and optional directory. Live routes require confirmed.",
    ),
    (
        "bmux.compatibility.list",
        "Read compatibility results, newest first. Accepts offset and limit.",
    ),
    (
        "bmux.compatibility.test",
        "Test an adapter with a route. Live tests require confirmed and route.budget in US dollars.",
    ),
    (
        "bmux.sessions.list",
        "List running brokers.",
    ),
    (
        "bmux.sessions.inspect",
        "Inspect broker capabilities.",
    ),
    (
        "bmux.sessions.attach",
        "Join a broker and take control.",
    ),
    (
        "bmux.sessions.load",
        "Rejoin the current broker session by its session ID.",
    ),
    (
        "bmux.sessions.release",
        "Release this client attachment.",
    ),
    (
        "bmux.sessions.history",
        "List recorded sessions for a broker.",
    ),
    (
        "bmux.sessions.discover",
        "List the sessions reported by the harness.",
    ),
    (
        "bmux.sessions.changes",
        "List file changes for a broker or saved reference. Set diff for text hunks.",
    ),
    (
        "bmux.sessions.options",
        "Read the current session options.",
    ),
    (
        "bmux.sessions.configure",
        "Change a session option.",
    ),
    (
        "bmux.sessions.steer",
        "Send a steering message during a turn.",
    ),
    (
        "bmux.sessions.clear",
        "Start a new conversation on this broker.",
    ),
    (
        "bmux.sessions.prompt",
        "Submit text to broker. May spend provider credit.",
    ),
    (
        "bmux.sessions.events",
        "Read events by broker and optional cursor.",
    ),
    (
        "bmux.sessions.cancel",
        "Request cancellation of foreground work or one activity.",
    ),
    (
        "bmux.sessions.close",
        "Close the session on broker.",
    ),
    (
        "bmux.usage.list",
        "Read usage, newest first. Accepts offset and limit.",
    ),
    (
        "bmux.usage.summary",
        "Sum recorded live tokens and known USD amounts.",
    ),
];

pub(super) fn session_action(name: &str) -> Result<String, Error> {
    let Some(alias) = name.strip_prefix("bmux.sessions.") else {
        return Err(unknown());
    };
    if !BMUX_CATALOG.iter().any(|(method, _)| *method == name) {
        return Err(unknown());
    }
    let suffix = match alias {
        "inspect" => "status",
        "load" => "resume",
        s => s,
    };
    Ok(format!("agent.{suffix}"))
}

/// Resolve only the session actions already available to the bmux client.
/// In particular, a continuation must never grant extra launch commands.
pub(crate) fn session_method(action: &str) -> Option<&'static str> {
    static BY_ACTION: OnceLock<HashMap<String, &'static str>> = OnceLock::new();
    BY_ACTION
        .get_or_init(|| {
            BMUX_CATALOG
                .iter()
                .filter_map(|&(name, _)| session_action(name).ok().map(|action| (action, name)))
                .collect()
        })
        .get(action)
        .copied()
}

// A command verb can enable several unrelated actions, including installation.
// Only explicitly marked actions can run through the local command client.
pub(super) fn client_actions() -> impl Iterator<Item = &'static str> {
    catalog::registry()
        .iter()
        .filter(|a| a["bmux"] == true)
        .map(|a| a["name"].as_str().unwrap())
}

fn client_action(name: &str) -> bool {
    client_actions().any(|candidate| candidate == name)
}

pub(crate) fn client_method(name: &str) -> Option<&str> {
    let method = session_method(name).unwrap_or(name);
    (BMUX_CATALOG.iter().any(|&(n, _)| n == method) || client_action(method)).then_some(method)
}

fn unknown() -> Error {
    catalog::invalid("Unknown operation. Run backmux bmux for the catalog.")
}

fn service(name: &str) -> Result<&'static Value, Error> {
    static CATALOG: OnceLock<HashMap<&'static str, Value>> = OnceLock::new();
    CATALOG
        .get_or_init(|| {
            BMUX_CATALOG
                .iter()
                .filter(|(m, _)| !m.starts_with("bmux.sessions."))
                .map(|&(name, description)| {
                    let (input, example, returns) = definition(name);
                    let group = name.split('.').nth(1).unwrap();
                    (
                        name,
                        json!({
                            "name":name,"group":group,"description":description,
                            "inputSchema":input,"example":example,"returns":returns,
                            "background":matches!(name, "bmux.compatibility.test" | "bmux.connections.create")
                        }),
                    )
                })
                .collect()
        })
        .get(name)
        .ok_or_else(unknown)
}

pub(super) fn verify(name: &str, args: &Value) -> Result<(), Error> {
    validation::verify(name, &service(name)?["inputSchema"], args)
}

pub(super) fn describe(config: &Config, name: &str) -> Result<Value, Error> {
    let mut spec = definition_for(config, name)?;
    if let Some(links) = spec.get_mut("resultLinks").and_then(Value::as_array_mut) {
        links.retain(|l| client_method(l["action"].as_str().unwrap()).is_some());
        if links.is_empty() {
            spec.as_object_mut().unwrap().remove("resultLinks");
        }
    }
    Ok(spec)
}

pub(super) fn list(config: &Config, args: &Value) -> Value {
    let query = catalog::Query::new(args);
    let mut rows = Vec::new();
    for &(name, description) in BMUX_CATALOG {
        if let Ok(mut spec) = describe(config, name) {
            // Session aliases have a short listing and a canonical description.
            if name.starts_with("bmux.sessions.") && args.get("query").is_some() {
                spec["description"] = json!(format!(
                    "{} {description}",
                    spec["description"].as_str().unwrap()
                ));
            }
            if query.matches(&spec) {
                rows.push(json!([name, description]));
            }
        }
    }
    for name in client_actions() {
        if let Ok(spec) = describe(config, name) {
            if query.matches(&spec) {
                rows.push(json!([name, spec["description"]]));
            }
        }
    }
    Value::Array(rows)
}

fn definition_for(config: &Config, name: &str) -> Result<Value, Error> {
    if client_action(name) {
        return config.json_action(name);
    }
    let name = session_method(name).unwrap_or(name);
    if name.starts_with("bmux.sessions.") {
        let action = session_action(name)?;
        let mut description = config.describe_action(&action)?;
        description["action"] = json!(action);
        description["name"] = json!(name);
        description["group"] = json!("sessions");
        return Ok(description);
    }
    let mut spec = service(name)?.clone();
    if name == "bmux.connections.create" {
        spec["resultLinks"] = json!([
            {"action":"bmux.sessions.attach","lifetime":"process","arguments":{"broker":"data.broker"}},
            {"action":"bmux.connections.inspect","lifetime":"process","arguments":{"broker":"data.broker"}}
        ]);
    }
    Ok(spec)
}

fn object(required: &[&str], properties: Value) -> Value {
    json!({"type":"object","properties":properties,"required":required,"additionalProperties":false})
}

// Optional fields in a serialized Endpoint or Route can contain an explicit null.
fn nullable(schema: Value) -> Value {
    json!({"anyOf":[schema,{"type":"null"}]})
}

fn definition(method: &str) -> (Value, Value, &'static str) {
    let text = json!({"type":"string","minLength":1});
    let identifier = json!({"type":"string","minLength":1,"maxLength":96});
    let model = json!({"type":"string","minLength":1,"maxLength":256});
    let flag = json!({"type":"boolean"});
    let count = json!({"type":"integer","minimum":0});
    let key = nullable(json!({"type":"string","minLength":1,"maxLength":96,
        "description":"Name of a vault credential."}));
    let confirmed =
        json!({"type":"boolean","description":"Set true only after reviewing the operation."});
    let agent = json!({"id":"codex-acp"});
    let provider = json!({"provider":"venice"});
    let empty = |returns| (object(&[], json!({})), json!({}), returns);
    match method {
        "bmux.help" => (
            {
                let mut schema = object(
                    &[],
                    json!({"method":text,"query":{"type":"string","minLength":1,"maxLength":256,"description":"Match all words in the group, name, description or input field names."}}),
                );
                schema["not"] = json!({"required":["method","query"]});
                schema
            },
            json!({"method":"bmux.sessions.changes"}),
            "catalog or method description",
        ),
        "bmux.agents.list" => (
            object(&[], json!({"search":{"type":"string"}})),
            json!({"search":"codex"}),
            "registry entries",
        ),
        "bmux.agents.inspect" | "bmux.agents.prepare" => (
            object(&["id"], json!({"id":text})),
            agent,
            if method.ends_with(".inspect") {
                "adapter"
            } else {
                "preparation status"
            },
        ),
        "bmux.agents.install" => (
            object(&["id"], json!({"id":text,"confirmed":confirmed})),
            agent,
            "installation status",
        ),
        "bmux.providers.list" => (object(&[],json!({"refresh":{"type":"boolean"},"details":{"type":"boolean"}})),json!({}),"providers"),
        "bmux.providers.inspect" => (
            object(&["provider"], json!({"provider":identifier})),
            provider,
            "provider",
        ),
        "bmux.providers.configure" => {
            let endpoint = object(
                &["id", "name", "base"],
                json!({
                    "id":identifier,"name":text,"base":{"type":"string","description":"HTTPS or loopback HTTP base URL."},
                    "credential":key,"messages":flag,"responses":flag
                }),
            );
            (
                object(&["endpoint"], json!({"endpoint":endpoint})),
                json!({"endpoint":{"id":"local","name":"Local","base":"http://127.0.0.1:8000/v1"}}),
                "saved provider",
            )
        }
        "bmux.providers.test" => (
            object(
                &["provider", "model", "confirmed"],
                json!({
                    "provider":text,"base":{"type":"string"},"model":model,"confirmed":confirmed
                }),
            ),
            json!({"provider":"venice","model":"MODEL","confirmed":false}),
            "test reply",
        ),
        "bmux.models.list" | "bmux.models.refresh" => (
            object(
                &["provider"],
                json!({
                    "provider":identifier,"tools":flag,"search":nullable(json!({"type":"string"})),
                    "sort":{"enum":["price",null]}
                }),
            ),
            json!({"provider":"venice","tools":true,"sort":"price"}),
            "models and optional warning",
        ),
        "bmux.models.inspect" => (
            object(
                &["provider", "model"],
                json!({"provider":identifier,"model":model}),
            ),
            json!({"provider":"venice","model":"MODEL"}),
            "model",
        ),
        "bmux.credentials.list" => empty("vault names and masked previews"),
        "bmux.connections.list" => empty("saved connections"),
        "bmux.connections.inspect" => (
            object(&["broker"], json!({"broker":text})),
            json!({"broker":"0123456789ab"}),
            "saved connection",
        ),
        "bmux.connections.create" | "bmux.compatibility.test" => {
            let route = object(
                &["provider", "model"],
                json!({
                    "provider":identifier,"model":model,"credential":key,
                    "offline":{"type":"boolean","description":"Use simulated inference. The default is live inference."},
                    "budget":nullable(json!({"type":"number","description":"Positive US dollar limit. Required for a live test."}))
                }),
            );
            let mut props = json!({"id":text,"route":route,"confirmed":confirmed});
            let returns = if method.ends_with(".create") {
                props["directory"] = text;
                "Broker process ID, execution reference, pid, system_store and records_exit. Attach to obtain the ACP session ID."
            } else {
                "compatibility report"
            };
            (
                object(&["id", "route"], props),
                json!({"id":"codex-acp","route":{
                    "provider":"venice","model":"offline-test","offline":true
                }}),
                returns,
            )
        }
        "bmux.compatibility.list" | "bmux.usage.list" => (
            object(&[], json!({"offset":count,"limit":count})),
            json!({"limit":20}),
            "newest records first",
        ),
        "bmux.usage.summary" => empty("live usage totals"),
        _ => unreachable!("a local service must declare its arguments"),
    }
}
