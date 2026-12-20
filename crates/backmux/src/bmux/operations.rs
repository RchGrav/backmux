use super::{
    api::Host,
    evaluation,
    gateway::{self, Route},
    providers::{self, Endpoint, Result},
};
use crate::acp::probe_io::CancelPipe;
use serde_json::{json, Value};
use std::sync::{Arc, Mutex};

pub(super) struct Options<'a> {
    values: std::collections::HashMap<&'a str, &'a str>,
    ids: Vec<&'a str>,
}

impl<'a> Options<'a> {
    pub(super) fn parse(
        args: &'a [String],
        switches: &[&str],
        operands: &[&str],
        allow_ids: bool,
    ) -> Result<Self> {
        let mut values = std::collections::HashMap::new();
        let mut ids = Vec::new();
        let mut iter = args.iter().map(String::as_str);
        while let Some(key) = iter.next() {
            let value = if switches.contains(&key) {
                ""
            } else if operands.contains(&key) {
                iter.next()
                    .filter(|v| !v.starts_with("--") && !v.is_empty())
                    .ok_or_else(|| format!("Provide a value for {key}."))?
            } else if allow_ids && !key.starts_with('-') {
                ids.push(key);
                continue;
            } else {
                return Err(
                    "Unexpected argument. Use --help to check the accepted options.".into(),
                );
            };
            if values.insert(key, value).is_some() {
                return Err(format!("Specify {key} only once."));
            }
        }
        Ok(Self { values, ids })
    }

    fn has(&self, key: &str) -> bool {
        self.values.contains_key(key)
    }
    pub(super) fn value(&self, key: &str) -> Option<String> {
        self.values.get(key).map(|s| s.to_string())
    }
    fn provider(&self) -> String {
        self.value("--provider").unwrap_or_else(|| "venice".into())
    }
}

pub fn cli(args: &[String]) -> Result<i32> {
    let command = args.first().ok_or("Provide a command.")?;
    if command == gateway::harness::RELAY {
        return gateway::harness::relay(&args[1..]);
    }
    let store = providers::store()?;
    if command == "web" {
        return crate::web::run_cli(&args[1..], store);
    }
    if command == "todo" && args.get(1).is_some_and(|x| x == "web" || x == "serve") {
        return crate::web::run_cli(&args[2..], store);
    }
    if command == "acp" && args.get(1).is_some_and(|x| x == "test") {
        return run_tests(&args[2..], &store);
    }
    let request = if command == "api"
        && args.get(1).is_some_and(|s| s == "script.run")
        && args.get(2).is_some_and(|s| s == "-")
    {
        use std::io::Read;
        let mut options = args.to_vec();
        options.remove(2);
        let mut request = parse(&options)?;
        let params = request
            .params
            .as_object_mut()
            .ok_or("Provide a JSON object with script options.")?;
        if params.contains_key("source") {
            return Err("Use either standard input or the source argument.".into());
        }
        let mut source = String::new();
        std::io::stdin()
            .take(65536 * 4 + 1)
            .read_to_string(&mut source)
            .map_err(|e| e.to_string())?;
        params.insert("source".into(), Value::String(source));
        request
    } else {
        parse(args)?
    };
    let output = Host::local_client(store).call(&request.method, request.params)?;
    if matches!(command.as_str(), "issue" | "todo") {
        for line in super::todo::lines(&output) {
            if output["status"] == "ok" {
                println!("{line}");
            } else {
                eprintln!("backmux: {line}");
            }
        }
        if let Some(next) = output["data"]["next"].as_i64() {
            println!("Next page · repeat with --after {next} (or pass --limit 50)");
        }
    } else {
        println!("{}", serde_json::to_string_pretty(&output).unwrap());
    }
    if command == "todo" && request.method == "todo.run" && output["data"]["failed"].as_i64().unwrap_or_default() > 0 {
        return Ok(1);
    }
    if matches!(
        output.get("status").and_then(Value::as_str),
        Some("error" | "timeout" | "cancelled")
    ) {
        return Ok(1);
    }
    Ok(0)
}

/// Parsed once for the CLI and the native command menu. Only local API
/// services are available through this syntax.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Request {
    pub method: String,
    pub params: Value,
}

pub(crate) fn parse(args: &[String]) -> Result<Request> {
    let command = args.first().ok_or("Provide a command.")?;
    let (method, params) = match command.as_str() {
        "todo" => return super::todo::parse(&args[1..]),
        "issue" => return super::issues::parse(&args[1..]),
        "provider" => match args.get(1).map(String::as_str) {
            Some("add") => {
                let id = args
                    .get(2)
                    .filter(|s| !s.starts_with("--"))
                    .ok_or("Provide a provider ID.")?
                    .clone();
                let options = Options::parse(
                    &args[3..],
                    &["--responses", "--messages"],
                    &["--name", "--base-url", "--secret"],
                    false,
                )?;
                let ep = Endpoint {
                    catalog_variable: None,
                    id: id.clone(),
                    name: options.value("--name").unwrap_or(id),
                    base: options.value("--base-url").ok_or("Provide --base-url.")?,
                    credential: options.value("--secret"),
                    responses: options.has("--responses"),
                    messages: options.has("--messages"),
                };
                ("providers.configure", json!({"endpoint":ep}))
            }
            Some("list") | None if args.len() <= 2 => ("providers.list", json!({})),
            _ => return Err("Run backmux help provider for the list and add commands.".into()),
        },
        "models" => {
            let options = Options::parse(
                &args[1..],
                &["--tools", "--refresh"],
                &["--provider", "--search", "--sort"],
                false,
            )?;
            let op = if options.has("--refresh") {
                "models.refresh"
            } else {
                "models.list"
            };
            let params = json!({
                "provider":options.provider(), "tools":options.has("--tools"),
                "search":options.value("--search"), "sort":options.value("--sort")
            });
            (op, params)
        }
        "api" => {
            if args.len() > 3 {
                return Err(
                    "Supply one operation and one JSON object. Run backmux help api.".into(),
                );
            }
            let params: Value = match args.get(2) {
                Some(v) => serde_json::from_str(v).map_err(|_| "Expected a JSON object.")?,
                None => json!({}),
            };
            let method = args.get(1).map(String::as_str).unwrap_or("help");
            let method = crate::api::client_method(method)
                .ok_or("Unknown operation. Run backmux api for the catalog.")?;
            (method, params)
        }
        _ => return Err("Run backmux help all to list commands.".into()),
    };
    Ok(Request {
        method: method.into(),
        params,
    })
}

fn run_tests(args: &[String], store: &std::path::Path) -> Result<i32> {
    let options = Options::parse(
        args,
        &["--offline", "--live", "--all"],
        &["--provider", "--model", "--secret", "--budget"],
        true,
    )?;
    let offline = options.has("--offline");
    if offline == options.has("--live") {
        return Err("Select --offline or --live.".into());
    }
    let all = options.has("--all");
    if all != options.ids.is_empty() {
        return Err("Choose one or more registry IDs or use --all by itself.".into());
    }
    let route = Route {
        provider: options.provider(),
        model: options.value("--model").unwrap_or_else(|| "bmux".into()),
        credential: options.value("--secret"),
        offline,
        budget: options
            .value("--budget")
            .map(|x| x.parse())
            .transpose()
            .map_err(|_| "Invalid budget.")?,
    };
    route.validate()?;
    if !offline && (route.budget.is_none() || !options.has("--model")) {
        return Err("Live tests require --budget USD and --model ID.".into());
    }
    let ids = options.ids;
    let budget = route.budget.map(|v| Arc::new(Mutex::new(v)));
    let cancel = CancelPipe::new().map_err(|e| e.to_string())?;
    let entries = evaluation::entries()?;
    if ids
        .iter()
        .any(|id| !entries.iter().any(|e| e.agent.id == *id))
    {
        return Err("Unknown registry ID.".into());
    }
    let mut count = 0;
    for e in entries
        .iter()
        .filter(|e| all || ids.contains(&e.agent.id.as_str()))
    {
        eprintln!("Testing {}", e.agent.id);
        let result = evaluation::test(store, e, route.clone(), budget.clone(), cancel.clone());
        println!("{result}");
        count += 1;
    }
    if count == 0 {
        return Err("Choose a registry ID or --all.".into());
    }
    Ok(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn session_actions_are_aliases_only_for_existing_methods() {
        let request = |name: &str| parse(&["api".into(), name.to_owned()]);
        for (alias, _) in crate::api::BMUX_CATALOG {
            if alias.starts_with("sessions.") {
                let app = crate::api::Application::new(Default::default());
                let spec = app.describe(alias).unwrap();
                let action = spec["action"].as_str().unwrap();
                assert_eq!(request(action).unwrap().method, *alias);
            }
        }
        for disabled in [
            "agent.start",
            "agent.delegate",
            "agent.install",
            "agent.auth",
            "cli.remote",
            "remote.unknown",
            "process.launch",
            "cli.msg",
            "next",
        ] {
            assert!(request(disabled).is_err(), "{disabled}");
        }
    }

    #[test]
    fn malformed_options_fail_without_contacting_a_provider() {
        let parse = |words: &str| {
            let args = words
                .split_whitespace()
                .map(str::to_string)
                .collect::<Vec<_>>();
            Options::parse(&args, &["--tools"], &["--provider", "--sort"], false)
                .map(|o| (o.provider(), o.has("--tools")))
        };
        assert_eq!(
            parse("--tools --provider example").unwrap(),
            ("example".into(), true)
        );
        for bad in [
            "--provider",
            "--sort --tools",
            "--provider a --provider b",
            "--toools",
            "extra",
        ] {
            assert!(parse(bad).is_err(), "{bad}");
        }
    }
}
