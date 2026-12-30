use super::api::Host;
#[cfg(feature = "ai")]
use super::{
    gateway::{self, Route},
    providers::{self, Endpoint, Result},
};
#[cfg(not(feature = "ai"))]
type Result<T> = std::result::Result<T, String>;
#[cfg(feature = "ai")]
use crate::util::cancel::CancelPipe;
use serde_json::{json, Value};

#[cfg(any(feature = "ai", test))]
pub(super) struct Options<'a> {
    values: std::collections::HashMap<&'a str, &'a str>,
    ids: Vec<&'a str>,
}

#[cfg(any(feature = "ai", test))]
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
    #[allow(dead_code)]
    pub(super) fn value(&self, key: &str) -> Option<String> {
        self.values.get(key).map(|s| s.to_string())
    }
    #[allow(dead_code)]
    fn provider(&self) -> String {
        self.value("--provider").unwrap_or_else(|| "venice".into())
    }
}

pub fn cli(args: &[String]) -> Result<i32> {
    let command = args.first().ok_or("Provide a command.")?;
    #[cfg(feature = "ai")]
    if command == gateway::harness::RELAY {
        return gateway::harness::relay(&args[1..]);
    }
    #[cfg(feature = "ai")]
    let store = providers::store()?;
    #[cfg(not(feature = "ai"))]
    let store = {
        let base = std::env::var_os("XDG_STATE_HOME")
            .filter(|v| !v.is_empty())
            .map(std::path::PathBuf::from)
            .or_else(|| crate::util::sys::resolve_home_dir().ok().map(|h| h.join(".local/state")))
            .ok_or_else(|| "Cannot determine XDG_STATE_HOME.".to_string())?;
        Ok::<_, String>(base.join("backmux"))
    }?;

    #[cfg(feature = "ai")]
    let (project_sel, effective_args) = if matches!(command.as_str(), "todo" | "issue") {
        let (sel, tail) = super::issues::extract_project_flag(&args[1..])?;
        let mut rebuilt = Vec::with_capacity(1 + tail.len());
        rebuilt.push(command.clone());
        rebuilt.extend(tail);
        (sel, rebuilt)
    } else {
        (None, args.to_vec())
    };
    #[cfg(not(feature = "ai"))]
    let (project_sel, effective_args): (Option<String>, Vec<String>) = (None, args.to_vec());
    let args = effective_args.as_slice();
    let target_cwd = match project_sel.as_deref() {
        Some(sel) => Some(crate::api::projects::resolve_cli_project(
            &store,
            std::env::current_dir().ok().as_deref(),
            sel,
        )?),
        None => None,
    };

    #[cfg(feature = "ai")]
    if command == "todo" && args.get(1).is_some_and(|x| x == "share") {
        let mut client_host = Host::local_client(store.clone());
        let mut srv_host = Host::new(store);
        if let Some(ref cwd) = target_cwd {
            client_host = client_host.with_cwd(cwd.clone());
            srv_host = srv_host.with_cwd(cwd.clone());
        }
        return super::todo_share::run(client_host, srv_host, &args[2..]);
    }
    if command == "web" {
        #[cfg(feature = "web")]
        return crate::web::run_cli_with_default(&args[1..], store, false);
        #[cfg(not(feature = "web"))]
        return Err("Web server is not enabled in this build (FEAT_WEB=0).".into());
    }
    if command == "peer" {
        #[cfg(feature = "http")]
        return crate::peer_mesh::cli::run_cli(&args[1..], &store);
        #[cfg(not(feature = "http"))]
        return Err("Peer mesh is not enabled in this slim build.".into());
    }
    if command == "todo" && args.get(1).is_some_and(|x| x == "web" || x == "serve") {
        #[cfg(feature = "web")]
        {
            let mut web_args = args[2..].to_vec();
            if let Some(ref cwd) = target_cwd {
                if !web_args.iter().any(|a| a == "--project-root") {
                    web_args.push("--project-root".into());
                    web_args.push(cwd.to_string_lossy().into_owned());
                }
            }
            return crate::web::run_cli_with_default(&web_args, store, true);
        }
        #[cfg(not(feature = "web"))]
        return Err("Web server is not enabled in this build (FEAT_WEB=0).".into());
    }
    if command == "acp" && args.get(1).is_some_and(|x| x == "test") {
        #[cfg(feature = "ai")]
        return run_tests(&args[2..], &store);
        #[cfg(not(feature = "ai"))]
        return Err("ACP compatibility testing was removed in BM-61.".into());
    }
    let request = if command == "api"
        && args.get(1).is_some_and(|s| {
            matches!(
                s.as_str(),
                "script.run" | "todo.sync" | "todo.cluster_rpc" | "todo.master" | "peer.exchange"
            )
        })
        && args.get(2).is_some_and(|s| s == "-")
    {
        use std::io::Read;
        let is_json_stdin = matches!(
            args[1].as_str(),
            "todo.sync" | "todo.cluster_rpc" | "todo.master" | "peer.exchange"
        );
        let mut options = args.to_vec();
        options.remove(2);
        let mut request = parse(&options)?;
        let params = request
            .params
            .as_object_mut()
            .ok_or("Provide a JSON object with options.")?;
        if is_json_stdin {
            let mut raw = Vec::new();
            std::io::stdin()
                .take(8 * 1024 * 1024 + 1)
                .read_to_end(&mut raw)
                .map_err(|e| e.to_string())?;
            if raw.len() > 8 * 1024 * 1024 {
                return Err("JSON payload exceeds 8 MiB limit.".into());
            }
            let body: Value = serde_json::from_slice(&raw)
                .map_err(|_| "Expected a JSON object on standard input.")?;
            let obj = body
                .as_object()
                .ok_or("Expected a JSON object on standard input.")?;
            for (k, v) in obj {
                params.insert(k.clone(), v.clone());
            }
        } else {
            if params.contains_key("source") {
                return Err("Use either standard input or the source argument.".into());
            }
            let mut source = String::new();
            std::io::stdin()
                .take(65536 * 4 + 1)
                .read_to_string(&mut source)
                .map_err(|e| e.to_string())?;
            params.insert("source".into(), Value::String(source));
        }
        request
    } else {
        parse(args)?
    };
    let mut host = Host::local_client(store);
    if let Some(cwd) = target_cwd {
        host = host.with_cwd(cwd);
    }
    let output = host.call(&request.method, request.params)?;
    let wants_json = args.iter().any(|a| a == "--json");
    if command == "console" && request.method == "console.search" && !wants_json {
        if output["status"] == "ok" {
            let matches = output["data"]["matches"].as_array().cloned().unwrap_or_default();
            if matches.is_empty() {
                println!("No console search matches.");
            } else {
                for m in &matches {
                    let sid = m["session_id"].as_str().unwrap_or("?");
                    let who = m["handle"].as_str().unwrap_or(sid);
                    let kind = m["source_kind"].as_str().unwrap_or("?");
                    let line_no = m["line_no"].as_u64().unwrap_or(0);
                    let snip = m["snippet"].as_str().unwrap_or("");
                    println!("{who} ({kind}:{line_no})  {snip}");
                }
            }
            if let Some(next) = output["data"]["next"].as_u64() {
                println!("Next page · repeat with --offset {next}");
            }
        } else {
            let msg = output["error"]["message"].as_str().unwrap_or("search failed");
            eprintln!("backmux: {msg}");
        }
    } else if matches!(command.as_str(), "agents" | "todo")
        && request.method.starts_with("persona.")
        && !wants_json
    {
        #[cfg(feature = "ai")]
        for line in crate::personas::cli::format_lines(&output) {
            if output["status"] == "ok" {
                println!("{line}");
            } else {
                eprintln!("backmux: {line}");
            }
        }
    } else if matches!(command.as_str(), "issue" | "todo")
        && !(request.method.starts_with("project.") && wants_json)
    {
        #[cfg(feature = "ai")]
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
        #[cfg(feature = "ai")]
        "agents" => return crate::personas::cli::parse_agents_cli(&args[1..]),
        #[cfg(not(feature = "ai"))]
        "agents" => return Err("Agent personas are not enabled in this build (FEAT_AI=0).".into()),
        #[cfg(feature = "ai")]
        "todo" => {
            let (_, tail) = super::issues::extract_project_flag(&args[1..])?;
            return super::todo::parse(&tail);
        }
        #[cfg(not(feature = "ai"))]
        "todo" => return Err("Todo is not enabled in this build (FEAT_AI=0).".into()),
        #[cfg(feature = "ai")]
        "issue" => {
            let (_, tail) = super::issues::extract_project_flag(&args[1..])?;
            return super::issues::parse(&tail);
        }
        #[cfg(not(feature = "ai"))]
        "issue" => return Err("Issues are not enabled in this build (FEAT_AI=0).".into()),
        #[cfg(feature = "ai")]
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
        #[cfg(not(feature = "ai"))]
        "provider" => return Err("Providers are not enabled in this build (FEAT_AI=0).".into()),
        #[cfg(feature = "ai")]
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
        #[cfg(not(feature = "ai"))]
        "models" => return Err("Models are not enabled in this build (FEAT_AI=0).".into()),
        "console" if args.get(1).is_some_and(|s| s == "search") => {
            #[cfg(feature = "ai")]
            {
                let options = Options::parse(
                    &args[2..],
                    &["--reindex", "--json"],
                    &["--limit", "--offset", "--session", "--handle", "--harness", "--source"],
                    true,
                )?;
                let query = options.ids.join(" ");
                if query.trim().is_empty() {
                    return Err("Usage: backmux console search <query> [--source all|logical|spatial|log] [--session ID] [--handle NAME] [--harness NAME] [--limit N] [--offset N] [--reindex] [--json]".into());
                }
                let mut params = serde_json::Map::new();
                params.insert("query".into(), Value::String(query));
                if let Some(v) = options.value("--session") { params.insert("session".into(), Value::String(v)); }
                if let Some(v) = options.value("--handle") { params.insert("handle".into(), Value::String(v)); }
                if let Some(v) = options.value("--harness") { params.insert("harness".into(), Value::String(v)); }
                if let Some(v) = options.value("--source") { params.insert("source".into(), Value::String(v)); }
                if let Some(v) = options.value("--limit") {
                    let n: u64 = v.parse().map_err(|_| "Invalid --limit value.")?;
                    params.insert("limit".into(), json!(n));
                }
                if let Some(v) = options.value("--offset") {
                    let n: u64 = v.parse().map_err(|_| "Invalid --offset value.")?;
                    params.insert("offset".into(), json!(n));
                }
                if options.has("--reindex") {
                    params.insert("reindex".into(), json!(true));
                }
                ("console.search", Value::Object(params))
            }
            #[cfg(not(feature = "ai"))]
            return Err("Console FTS5 search is not enabled in this build (FEAT_AI=0).".into());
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

#[cfg(feature = "ai")]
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
    let _ = (all, options, store, route, CancelPipe::new);
    Err("ACP compatibility testing was removed in BM-61.".into())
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

    #[cfg(feature = "ai")]
    #[test]
    fn console_search_parses_flags_and_query_words() {
        let argv = |words: &[&str]| words.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>();
        let req = parse(&argv(&[
            "console", "search", "build", "failed", "--source", "logical",
            "--handle", "alpha", "--limit", "5", "--offset", "10", "--reindex", "--json",
        ]))
        .unwrap();
        assert_eq!(req.method, "console.search");
        assert_eq!(req.params["query"], "build failed");
        assert_eq!(req.params["source"], "logical");
        assert_eq!(req.params["handle"], "alpha");
        assert_eq!(req.params["limit"], 5);
        assert_eq!(req.params["offset"], 10);
        assert_eq!(req.params["reindex"], true);
        assert!(parse(&argv(&["console", "search"])).is_err());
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
        let ids = vec!["sample".to_owned()];
        assert_eq!(Options::parse(&ids, &[], &[], true).unwrap().ids, ["sample"]);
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
