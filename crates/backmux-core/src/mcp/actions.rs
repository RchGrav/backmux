use super::{
    bridge_guard::parse_started_id,
    catalog::{invalid, valid},
    native::{Output, Runner},
    McpError, McpServer,
};
use serde_json::{json, Value};
use std::time::Duration;

pub(super) use super::reply::Reply;

pub(super) fn strings(a: &Value) -> Vec<String> {
    a.as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap().to_string())
        .collect()
}

impl McpServer {
    pub(crate) fn local_call(&mut self, call: &Value) -> Result<Value, McpError> {
        let mut runner = Runner::new(&self.config, Some(&self.masker));
        let background = call["background"].as_bool();
        let args = call.get("arguments").cloned().unwrap_or_else(|| json!({}));
        let action = if let Some(name) = call["action"].as_str() {
            if call.get("args").is_some() {
                return Err(invalid("Use either action or args."));
            }
            let a = self.config.action(name)?;
            if !valid(&a["inputSchema"], &args) {
                return Err(invalid(format!(
                    "Invalid arguments for {name}. Request its schema with backmux_describe."
                )));
            }
            if (a["group"] == "agents" && name != "agent.start") || name == "policy.apply" {
                let reply = self
                    .agent_call(name, &args, background.unwrap_or(true))
                    .unwrap_or_else(|r| r);
                return Ok(reply.result(self.structured));
            }
            if name == "credentials.list" {
                let names = self.vault.as_ref().map(|v| v.list()).unwrap_or_default();
                let mut masked = serde_json::Map::new();
                if let Some(vault) = &self.vault {
                    for &name in &names {
                        if let Some(value) = vault.get(name) {
                            masked.insert(name.to_owned(), Value::String(crate::vault::preview(value).1));
                        }
                    }
                }
                return Ok(Reply::ok(json!({"names":names, "masked":masked})).result(self.structured));
            }
            if name.starts_with("operation.") {
                return Ok(self
                    .operations
                    .reader(&args)?
                    .read(&args, name == "operation.cancel")?
                    .result(self.structured));
            }
            Some(a)
        } else {
            None
        };
        let mut argv = vec![];
        if action.is_none() {
            if call.get("arguments").is_some() {
                return Err(invalid("Use arguments with a typed action."));
            }
            argv = serde_json::from_value(call["args"].clone())
                .map_err(|_| invalid("Provide an array of command arguments."))?;
            self.config.check(&argv)?;
        }
        let name = call["action"].as_str().unwrap_or("");
        let follow = name == "message.monitor"
            || args["follow"] == true
            || matches!(argv.first().map(String::as_str), Some("monitor" | "tail"))
            || argv.first().is_some_and(|v| v == "logs" || v == "inbox")
                && argv
                    .iter()
                    .any(|s| matches!(s.as_str(), "--follow" | "-f" | "--monitor"));
        if follow || background.unwrap_or(name == "agent.auth") {
            let config = self.config.clone();
            let masker = self.masker.clone();
            let operation = self.operations.start(move |op| {
                let mut job = Runner::new(&config, Some(&masker));
                job.operation = Some(op);
                job.stream_masker = Some(&masker);
                job.timeout = Duration::from_secs(86400);
                match action {
                    Some(a) => job.typed(a, &args),
                    None => job
                        .command(&argv, None, "command")
                        .map(|out| Reply::ok(json!({"stdout":out.stdout,"stderr":out.stderr}))),
                }
                .unwrap_or_else(|r| r)
            })?;
            return Ok(operation.result(self.structured));
        }
        if let Some(a) = action {
            if let Some(ms) = args["when"]["timeout_ms"].as_u64() {
                runner.timeout = runner
                    .timeout
                    .max(Duration::from_millis(ms.saturating_add(2000)));
            }
            Ok(runner
                .typed(a, &args)
                .unwrap_or_else(|r| r)
                .result(self.structured))
        } else {
            Ok(runner.run(&argv, None)?.content())
        }
    }
}

impl Runner<'_> {
    pub fn command(
        &self,
        argv: &[String],
        stdin: Option<&str>,
        phase: &str,
    ) -> Result<Output, Reply> {
        self.run(argv, stdin)
            .map_err(|err| {
                let msg = err.to_string();
                let text = self.masker.map_or(msg.clone(), |m| m.mask_str(&msg));
                Reply::fail("command_error", &text, phase)
            })?
            .checked(phase)
    }

    pub(super) fn typed(&self, a: &Value, x: &Value) -> Result<Reply, Reply> {
        let name = a["name"].as_str().unwrap();
        if a["group"] == "history" {
            return self.history(name, x);
        }
        let cfg = self.config;
        let field = |k: &str| x[k].as_str().unwrap_or_default().to_owned();
        let mut args = vec![];
        let mut input = None;
        if matches!(
            a["group"].as_str(),
            Some("workspace" | "tui" | "layout" | "records")
        ) || matches!(name, "process.list" | "process.info")
        {
            if let Some(machine) = x["machine"].as_str().filter(|m| *m != "local") {
                if a["group"] == "tui" && field("target").contains('@') {
                    return Err(Reply::fail(
                        "invalid_target",
                        "Choose one machine for a screen action.",
                        "resolve",
                    ));
                }
                return self.peer_action(machine, name, x.clone());
            }
            if a["group"] == "tui" && cfg.control {
                if let Some((target, owner)) = x["target"].as_str().and_then(|t| t.split_once('@'))
                {
                    let mut args = x.clone();
                    args["target"] = json!(target);
                    return self.peer_action(owner, name, args);
                }
            }
        }
        if a["group"] == "sandbox" {
            return self.administrative(name, x);
        }
        if a["group"] == "tui" {
            return self.screen(name, x);
        }
        for k in ["target", "other", "machine", "harness", "name", "new_name"] {
            if let Some(v) = x[k].as_str() {
                if v.is_empty() || v.starts_with('-') {
                    return Err(Reply::fail("invalid_operand", k, "validate"));
                }
            }
        }
        if super::valid_workspace_request(name, x) {
            return self.workspace(name, x);
        }
        match name {
            "access.self" => {
                let live = cfg
                    .caller_sandbox
                    .live_policy
                    .as_ref()
                    .map(|p| {
                        let p = p.lock().unwrap_or_else(|e| e.into_inner());
                        json!(p.policy_name().unwrap_or_else(|| p.mode_str()))
                    })
                    .unwrap_or_else(|| {
                        if cfg.sandbox_admin && cfg.admin() {
                            json!("system")
                        } else {
                            Value::Null
                        }
                    });
                return Ok(Reply::ok(
                    json!({"broker":cfg.session_id,"machine":"local","mcp_euid":unsafe { libc::geteuid() },"control":cfg.control,"operator":cfg.caller_sandbox.operator,"sandboxed":cfg.caller_sandbox.sandboxed,"launch_policy":if cfg.sandbox_admin{Some("system")}else{cfg.caller_sandbox.launch_policy_name.as_deref()},"live_policy":live,"sandbox_admin":cfg.admin()}),
                ));
            }
            "shell.open" | "interface.open" | "viewer.open" => return self.open_client(name, x),
            "process.create" => {
                args.push("create".into());
                if x["tty"] == true {
                    args.push("-t".into())
                }
                options(&mut args, x, &[("name", "--name"), ("cwd", "-w")]);
            }
            "process.list" => {
                args.extend(["list".into(), "--json".into()]);
                if x["all"] == true {
                    args.push("all".into())
                }
                if let Some(store) = x["store"].as_str() {
                    args.push(
                        match store {
                            "user" => "-u",
                            "system" => "-s",
                            _ => "-a",
                        }
                        .into(),
                    )
                }
                if x.get("name").is_some() {
                    args.push(field("name"))
                }
            }
            "process.info" => args.extend(["info".into(), "--json".into(), field("target")]),
            "process.launch" => {
                match field("mode").as_str() {
                    "pty" => args.push("detach".into()),
                    "service" => {
                        args.push("server".into());
                        if x["track_exit"] == true {
                            args.push("-w".into())
                        }
                    }
                    "pipe" => args.extend(["run".into(), "-di".into()]),
                    _ => args.extend(["run".into(), "-d".into()]),
                }
                if x["track_exit"] == true && x["mode"] != "service"
                    || x.get("host").is_some() && x["mode"] != "pty"
                {
                    return Err(Reply::fail(
                        "invalid_mode",
                        "Use host with pty and track_exit with service.",
                        "validate",
                    ));
                }
                options(
                    &mut args,
                    x,
                    &[
                        ("name", "--name"),
                        ("host", "--host"),
                        ("restart", "--restart"),
                    ],
                );
                if x.get("cols").is_some() {
                    args.extend([
                        "--size".into(),
                        x["cols"].to_string(),
                        x["rows"].to_string(),
                    ])
                }
                if x["rm"] == true {
                    args.push("--rm".into())
                }
                if let Some(env) = x["env"].as_object() {
                    for (k, v) in env {
                        args.extend(["-e".into(), format!("{k}={}", v.as_str().unwrap())])
                    }
                }
                args.push("--".into());
                args.extend(strings(&x["argv"]));
            }
            "process.exec" => {
                args.push("exec".into());
                input = x["stdin"].as_str();
                if input.is_some() {
                    args.push("-i".into())
                }
                if x["detach"] == true {
                    args.push("-d".into())
                }
                options(&mut args, x, &[("cwd", "-w")]);
                args.push(field("target"));
                args.extend(strings(&x["argv"]));
            }
            "agent.start" => {
                args.extend(["acp".into(), "--serve".into()]);
                options(
                    &mut args,
                    x,
                    &[
                        ("name", "--name"),
                        ("host", "--host"),
                        ("cwd", "--cwd"),
                        ("harness", "--agent"),
                        ("system_prompt", "--system-prompt"),
                    ],
                );
                if x["vault"] == true {
                    args.push("--vault".into())
                }
            }
            "agent.install" | "agent.auth" | "remote.check" => {
                let op = match name {
                    "agent.install" => "agent-install",
                    "agent.auth" => "agent-auth",
                    _ => "check",
                };
                args.extend(["remote".into(), op.into(), field("machine")]);
                if x.get("harness").is_some() {
                    args.push(field("harness"))
                }
            }
            "pane.open" => {
                args.push("open".into());
                if x.get("target").is_some() {
                    if x.get("name").is_some() || x.get("cwd").is_some() {
                        return Err(Reply::fail(
                            "invalid_operand",
                            "Use cwd and name with argv.",
                            "validate",
                        ));
                    }
                    args.push(self.resolve(&field("target"))?.0);
                } else {
                    options(&mut args, x, &[("name", "--name"), ("cwd", "--cwd")]);
                    args.push("--".into());
                    args.extend(strings(&x["argv"]));
                }
            }
            "logs.search" | "recording.peek" | "layout.show" => return self.records(name, x),
            _ if name.starts_with("layout.") => {
                args.extend(["layout".into(), name[7..].into()]);
                for k in ["name", "new_name"] {
                    if x.get(k).is_some() {
                        args.push(field(k))
                    }
                }
            }
            _ if a.get("command").is_some() => {
                args = strings(&a["command"]);
                for k in strings(&a["operands"]) {
                    let value = field(&k);
                    if value.starts_with('-') {
                        return Err(Reply::fail("invalid_operand", &k, "validate"));
                    }
                    args.push(value)
                }
            }
            _ => return Err(Reply::fail("unsupported", name, "dispatch")),
        }
        if name == "message.received" {
            args.push("--received".into())
        }
        if name == "logs.read" && x["follow"] == true {
            args.insert(1, "--follow".into());
        }
        if let Some(cmd) = x.get("command") {
            args.push("--".into());
            args.extend(strings(cmd))
        }
        let cwd = if name == "process.launch" {
            x["cwd"].as_str()
        } else {
            None
        };
        let terminal_pid = if name == "pane.open" {
            let mut query = json!({});
            if let Some(t) = x.get("terminal") {
                query["terminal"] = t.clone()
            }
            let selected = self.workspace("pane.list", &query)?;
            Some(super::workspace::pid(&selected.body["data"]["terminal"])?)
        } else {
            None
        };
        let runner = Runner {
            cwd,
            terminal_pid,
            exec_result: name == "process.exec" && !field("target").contains('@'),
            probe: name == "remote.check",
            ..*self
        };
        if let Some(extra) = self.isolation {
            if !cfg.admin() {
                return Err(Reply::fail(
                    "access_denied",
                    "The system policy is no longer active.",
                    name,
                ));
            }
            let offset = if name == "agent.start" { 2 } else { 1 };
            args.splice(offset..offset, extra.iter().cloned());
        }
        cfg.check(&args)
            .map_err(|e| Reply::fail("command_error", &e.to_string(), name))?;
        if matches!(name, "process.launch" | "agent.start") {
            if let Some(refs) = x["credentials"].as_object() {
                let mut options = vec![];
                for (key, value) in refs {
                    let secret = value.as_str().unwrap();
                    if key.is_empty()
                        || key.starts_with("BACKMUX_")
                        || !key.bytes().enumerate().all(|(i, b)| {
                            b == b'_' || b.is_ascii_alphabetic() || i > 0 && b.is_ascii_digit()
                        })
                        || secret.is_empty()
                        || secret.contains('=')
                        || x["env"].get(key).is_some()
                    {
                        return Err(Reply::fail(
                            "invalid_credential",
                            "Use a unique environment variable and vault name.",
                            "validate",
                        ));
                    }
                    options.extend(["--secret".to_string(), format!("{key}={secret}")]);
                }
                let offset = if name == "agent.start" { 2 } else { 1 };
                args.splice(offset..offset, options);
            }
        }
        let out = runner
            .execute(&args, input)
            .map_err(|e| Reply::fail("command_error", &e.to_string(), name))?;
        if name == "process.exec" && out.metadata.is_some() {
            return Ok(Reply::new(
                if x["detach"] == true {
                    "accepted"
                } else {
                    "ok"
                },
                json!({"exit_code":if x["detach"]==true{Value::Null}else{json!(out.code)},"stdout":out.stdout,"stderr":out.stderr,"truncated":out.truncated}),
            ));
        }
        if name == "process.exec" && out.code != 0 {
            let mut r = Reply::fail(
                "execution_failed",
                "The execution command returned a nonzero status.",
                name,
            );
            r.body["data"] = json!({"stdout":out.stdout,"stderr":out.stderr,"cli_status":out.code,"truncated":out.truncated});
            return Err(r);
        }
        if name == "process.exec" && !out.truncated {
            return Ok(Reply::new(
                if x["detach"] == true && out.code == 0 {
                    "accepted"
                } else {
                    "ok"
                },
                json!({"stdout":out.stdout,"stderr":out.stderr,"cli_status":out.code}),
            ));
        }
        let out = out.checked(name)?;
        let data = match name {
            "process.info" | "record.show" | "remote.check" => out.json()?,
            "process.list" | "record.list" => json!({"records":out.json()?}),
            "record.runs" => json!({"runs":out.json()?}),
            "agent.start" | "process.create" | "process.launch" | "pane.open" => {
                let Some(id) =
                    parse_started_id(&out.stdout).or_else(|| parse_started_id(&out.stderr))
                else {
                    return Err(Reply::fail(
                        "unknown_target",
                        "Check the process list before repeating the command.",
                        name,
                    ));
                };
                if name == "agent.start" {
                    json!({"broker":id})
                } else {
                    json!({"target":id,"process":id,"mode":x["mode"]})
                }
            }
            _ => json!({"stdout":out.stdout,"stderr":out.stderr,"cli_status":out.code}),
        };
        Ok(Reply::ok(data))
    }
}

fn options(args: &mut Vec<String>, x: &Value, fields: &[(&str, &str)]) {
    for (key, flag) in fields {
        if let Some(v) = x[*key].as_str() {
            args.extend([flag.to_string(), v.to_string()])
        }
    }
}
