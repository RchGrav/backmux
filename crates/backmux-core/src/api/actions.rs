use super::{
    bridge_guard::parse_started_id,
    native::{Output, Runner},
};
use serde_json::{json, Value};

pub(super) use super::reply::Reply;

pub(super) fn strings(a: &Value) -> Vec<String> {
    a.as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap().to_string())
        .collect()
}

impl Runner<'_> {
    pub fn command(
        &self,
        argv: &[String],
        stdin: Option<&str>,
        phase: &str,
    ) -> Result<Output, Reply> {
        self.command_result(self.run(argv, stdin), phase)
    }

    pub(super) fn command_result(
        &self,
        output: Result<Output, super::Error>,
        phase: &str,
    ) -> Result<Output, Reply> {
        output
            .map_err(|err| {
                let msg = err.to_string();
                let text = self.masker.map_or(msg.clone(), |m| m.mask_str(&msg));
                Reply::fail("command_error", &text, phase)
            })?
            .checked(phase)
    }

    pub(super) fn typed(&self, a: &Value, x: &Value) -> Result<Reply, Reply> {
        let name = a["name"].as_str().unwrap();
        if matches!(name, "message.send" | "agent.delegate") {
            return self.collaborate(name, x);
        }
        if name == "recording.reconstruct" {
            return self.reconstruct(x);
        }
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
        ) || matches!(name, "process.list" | "process.info" | "process.observe")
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
                return Ok(Reply::ok(json!({
                    "broker":cfg.session_id,
                    "machine":"local",
                    "mcp_euid":unsafe { libc::geteuid() },
                    "control":cfg.control,
                    "operator":cfg.caller_sandbox.operator,
                    "sandboxed":cfg.caller_sandbox.sandboxed,
                    "launch_policy":if cfg.sandbox_admin {
                        Some("system")
                    } else {
                        cfg.caller_sandbox.launch_policy_name.as_deref()
                    },
                    "live_policy":live,
                    "sandbox_admin":cfg.admin(),
                    "console":super::ConsoleProbe::inspect().report(),
                })));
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
            "process.observe" => {
                return Ok(Reply::ok(json!(
                    self.process(&field("target"), "info")?.observed
                )))
            }
            "process.info" => {
                if let Some(result) = self.process_info(&field("target"))? {
                    return Ok(result);
                }
                args.extend(["info".into(), "--json".into(), field("target")]);
            }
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
            "record.runs" => return self.recorded_runs(x),
            "recording.peek" => return self.recorded_frame(x),
            "logs.search" | "layout.show" => return self.records(name, x),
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
            args.push("--received".into());
            if x.get("id").is_some() {
                args.push(field("id"))
            }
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
