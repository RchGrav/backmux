use super::{
    api::Host,
    evaluation,
    gateway::{self, Route},
    providers::{self, Endpoint, Result},
};
use crate::acp::probe_io::CancelPipe;
use serde_json::{json, Value};
use std::sync::{Arc, Mutex};

const HELP: &str = "backmux provider list
backmux provider add ID --base-url URL [--secret NAME] [--responses] [--messages]
backmux models [--provider ID] [--tools] [--search TEXT] [--sort price] [--refresh]
backmux acp test ID...|--all --offline
backmux acp test ID...|--all --live --provider ID --model ID --budget USD [--secret NAME]
backmux bmux [OPERATION [JSON]]
Live tests can spend provider credit. Output uses JSON, one object per adapter for tests.";

fn flag(args: &[String], k: &str) -> Option<String> {
    args.windows(2).find(|a| a[0] == k).map(|a| a[1].clone())
}
fn has(args: &[String], k: &str) -> bool {
    args.iter().any(|s| s == k)
}

pub fn cli(args: &[String]) -> Result<i32> {
    let command = args.first().ok_or(HELP)?;
    if command == gateway::harness::RELAY {
        return gateway::harness::relay(&args[1..]);
    }
    if has(args, "--help") {
        println!("{HELP}");
        return Ok(0);
    }
    let store = providers::store()?;
    let provider = flag(args, "--provider").unwrap_or_else(|| "venice".into());
    let mut host = Host::new(store.clone());
    let output = match command.as_str() {
        "provider" => match args.get(1).map(String::as_str) {
            Some("add") => {
                let id = args.get(2).ok_or("Provide an ID.")?.clone();
                let ep = Endpoint {
                    id: id.clone(),
                    name: flag(args, "--name").unwrap_or(id),
                    base: flag(args, "--base-url").ok_or("Provide --base-url.")?,
                    credential: flag(args, "--secret"),
                    responses: has(args, "--responses"),
                    messages: has(args, "--messages"),
                };
                host.call("bmux.providers.configure", json!({"endpoint":ep}))?
            }
            Some("list") | None => host.call("bmux.providers.list", json!({}))?,
            _ => return Err(HELP.into()),
        },
        "models" => {
            let op = if has(args, "--refresh") {
                "bmux.models.refresh"
            } else {
                "bmux.models.list"
            };
            let params = json!({"provider":provider,"tools":has(args,"--tools"),"search":flag(args,"--search"),"sort":flag(args,"--sort")});
            host.call(op, params)?
        }
        "acp" => return run_tests(args.get(2..).ok_or(HELP)?, provider),
        "bmux" => {
            let params: Value = match args.get(2) {
                Some(v) => serde_json::from_str(v).map_err(|_| "Expected a JSON object.")?,
                None => json!({}),
            };
            host.call(
                args.get(1).map(String::as_str).unwrap_or("bmux.help"),
                params,
            )?
        }
        _ => return Err(HELP.into()),
    };
    println!("{}", serde_json::to_string_pretty(&output).unwrap());
    Ok(0)
}

fn run_tests(args: &[String], provider: String) -> Result<i32> {
    let offline = has(args, "--offline");
    if offline == has(args, "--live") {
        return Err("Select --offline or --live.".into());
    }
    let route = Route {
        provider,
        model: flag(args, "--model").unwrap_or_else(|| "bmux".into()),
        credential: flag(args, "--secret"),
        offline,
        budget: flag(args, "--budget")
            .map(|x| x.parse())
            .transpose()
            .map_err(|_| "Invalid budget.")?,
    };
    route.validate()?;
    if !offline && (route.budget.is_none() || flag(args, "--model").is_none()) {
        return Err("Live tests require --budget USD and --model ID.".into());
    }
    let mut ids = vec![];
    let mut iter = args.iter();
    while let Some(x) = iter.next() {
        match x.as_str() {
            "--provider" | "--model" | "--secret" | "--budget" => {
                iter.next()
                    .filter(|v| !v.starts_with("--"))
                    .ok_or("Missing option value.")?;
            }
            "--offline" | "--live" | "--all" => {}
            x if x.starts_with('-') => return Err("Unknown test option.".into()),
            x => ids.push(x),
        }
    }
    let budget = route.budget.map(|v| Arc::new(Mutex::new(v)));
    let cancel = CancelPipe::new().map_err(|e| e.to_string())?;
    let entries = evaluation::entries()?;
    if ids
        .iter()
        .any(|id| !entries.iter().any(|e| e.agent.id == *id))
    {
        return Err("Unknown registry ID.".into());
    }
    let store = providers::store()?;
    let mut count = 0;
    for e in entries
        .iter()
        .filter(|e| has(args, "--all") || ids.contains(&e.agent.id.as_str()))
    {
        eprintln!("Testing {}", e.agent.id);
        let result = evaluation::test(&store, e, route.clone(), budget.clone(), cancel.clone());
        println!("{result}");
        count += 1;
    }
    if count == 0 {
        return Err("Choose a registry ID or --all.".into());
    }
    Ok(0)
}
