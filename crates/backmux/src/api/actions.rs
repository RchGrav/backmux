use super::native::{Output, Runner};
use serde_json::{json, Value};

pub(super) use super::reply::Reply;

fn parse_started_id(text: &str) -> Option<String> {
    for raw in text.lines() {
        let s = raw.trim();
        if s.len() == 12 && s.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Some(s.to_ascii_lowercase());
        }
        for tok in s.split(|c: char| !c.is_ascii_hexdigit()) {
            if tok.len() == 12 {
                return Some(tok.to_ascii_lowercase());
            }
        }
    }
    None
}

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
        if name == "agent.harnesses" {
            return self.harnesses(x);
        }
        if name == "agent.list" {
            return self.agent_list();
        }
        if name == "agent.profiles" {
            #[cfg(feature = "ai")]
            {
                let profiles = crate::bmux::profiles::load_profiles(&self.config.store_dir);
                let home = crate::util::sys::resolve_home_dir()
                    .unwrap_or_else(|_| std::path::PathBuf::from("."));
                let previews = self.vault_previews.unwrap_or(&[]);
                let accounts = crate::agent_registry::discover_access_from_previews(&home, previews);
                let mut data = json!({"profiles": profiles, "accounts": accounts});
                if let Some(masker) = self.masker {
                    crate::vault::mask::mask_json_value(&mut data, masker);
                }
                return Ok(Reply::ok(data));
            }
            #[cfg(not(feature = "ai"))]
            {
                return Err(Reply::fail("disabled", "Agent profiles are not enabled in this build (FEAT_AI=0).", name));
            }
        }
        if name == "console.search" {
            return self.console_search(x);
        }
        if name == "credentials.list" {
            let entries = self.vault_previews.unwrap_or(&[]);
            let names = entries.iter().map(|(n, _)| n).collect::<Vec<_>>();
            let masked = entries
                .iter()
                .map(|(n, v)| (n, v))
                .collect::<std::collections::BTreeMap<_, _>>();
            return Ok(Reply::ok(json!({"names": names, "masked": masked})));
        }
        if name == "logs.read" && x["follow"] != true {
            if let Some(bound) = self.bind_log(&x["target"], name)? {
                return bound.read(self, false).map(|data| Reply::ok(json!(data)));
            }
        }
        if name == "recording.reconstruct" {
            return self.reconstruct(x);
        }
        if name == "request.id" {
            use rand::RngCore;
            let mut bytes = [0u8; 16];
            rand::rngs::OsRng.try_fill_bytes(&mut bytes).map_err(|_| {
                Reply::fail("request_unavailable", "Cannot generate a request ID.", name)
            })?;
            return Ok(Reply::ok(
                json!({"id":format!("{:032x}",u128::from_be_bytes(bytes))}),
            ));
        }
        if name == "request.read" {
            return self.read_request(x);
        }
        if a["group"] == "todo" {
            return self.todo(name, x);
        }
        if a["group"] == "issues" {
            return self.issue(name, x);
        }
        if a["group"] == "tasks" {
            return self.task(name, x);
        }
        if a["group"] == "script" {
            return self.script(name, x);
        }
        if a["group"] == "history" {
            return self.history(name, x);
        }
        if a["group"] == "projects" {
            return self.projects(name, x);
        }
        if a["group"] == "web" {
            return self.web(name, x);
        }
        if a["group"] == "peer" {
            return self.peer_mesh(name, x);
        }
        if a["group"] == "persona" {
            return self.persona(name, x);
        }
        if name == "chat.peers" {
            return self.chat_peers(x);
        }
        if name == "chat.history" {
            return self.chat_history(x);
        }
        let cfg = self.config;
        let field = |k: &str| x[k].as_str().unwrap_or_default().to_owned();
        let mut args = vec![];
        let mut input = None;
        if name.starts_with("policy.") {
            return Err(Reply::fail("removed", "Launch policies were removed in BM-61.", name));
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
        if let Some(action) = super::launch::Termination::from_action(name) {
            if x["target"].is_object() || self.local_processes(&field("target")).is_some() {
                return self.termination_action(action, &x["target"]);
            }
        }
        if let Some(reply) = self.machine_action(name, x) {
            return reply;
        }
        if matches!(name, "inbox.read" | "message.monitor") && self.local_processes("").is_some() {
            return self
                .inbox(name == "message.monitor")
                .map(|receipt| Reply::ok(json!(receipt)));
        }
        if name == "message.received" {
            let target = x["target"].as_str().unwrap();
            if self.local_processes(target).is_some() {
                return self.received(target, x["id"].as_str());
            }
        }
        if name == "message.withdraw" {
            return Err(Reply::fail("removed", "ACP message withdrawal was removed in BM-61.", name));
        }
        if super::valid_workspace_request(name, x) {
            return self.workspace(name, x);
        }
        match name {
            "mcp.list" | "mcp.add" | "mcp.rm" => return self.upstream_action(name, x),
            "config.get" | "config.set" | "config.unset" if self.local_settings() => {
                use super::SettingAction;
                let action = match name {
                    "config.get" => SettingAction::Get,
                    "config.set" => SettingAction::Set(x["value"].as_str().unwrap()),
                    _ => SettingAction::Unset,
                };
                return self.config_action(&field("setting"), action);
            }
            "access.self" => {
                let participant = self.participant()?;
                #[cfg(feature = "ai")]
                let task_ctx = crate::mcp::task_context::json_from_env();
                #[cfg(not(feature = "ai"))]
                let task_ctx = serde_json::Value::Null;
                return Ok(Reply::ok(json!({
                    "broker":cfg.session_id,
                    "participant":participant,
                    "mcp":serde_json::Value::Null,
                    "project":self.history("project.current",&json!({})).ok().map(|r|r.body["data"].clone()),
                    "machine":"local",
                    "mcp_euid":unsafe { libc::geteuid() },
                    "control":cfg.control,
                    "operator":cfg.caller.operator,
                    "console":super::ConsoleProbe::inspect().report(),
                    "task":task_ctx,
                })));
            }
            "shell.open" | "viewer.open" => return self.open_client(name, x),
            "record.launch" | "record.relaunch"
                if self.local_processes(&field("target")).is_some() =>
            {
                use super::launch::RecordAction;
                let action = if name == "record.launch" {
                    RecordAction::Launch
                } else {
                    RecordAction::Relaunch
                };
                let receipt =
                    self.launch_record(action, &field("target"), x["source"].as_str(), None)?;
                let mut data = json!(receipt);
                data["target"] = json!(receipt.start.process);
                return Ok(Reply::ok(data));
            }
            "record.list" | "record.show" | "record.unsave" | "record.protect"
            | "record.unprotect"
                if self.local_processes(&field("target")).is_some() =>
            {
                return self.manager_action(name, x);
            }
            "process.set" | "process.unset" => {
                use super::{LaunchSetting, RecordEdit, RecordFailure};
                let target = field("target");
                let raw = x["setting"].as_str().unwrap_or_default();
                let invalid = || RecordFailure::InvalidSetting.reply(name);
                if x.get("args").is_some() && raw != "args" {
                    return Err(invalid());
                }
                let words = x.get("args").map(strings).unwrap_or_default();
                if self.local_processes(&target).is_some() {
                    let setting = if name == "process.unset" {
                        LaunchSetting::Unset(raw)
                    } else if raw == "args" {
                        LaunchSetting::Arguments(&words)
                    } else {
                        let (key, value) = raw.split_once('=').ok_or_else(invalid)?;
                        LaunchSetting::Set { key, value }
                    };
                    let receipt = self.edit_process(RecordEdit::Setting(setting), &target)?;
                    return Ok(Reply::ok(json!(receipt)));
                }
                if target.starts_with('-') || raw.starts_with('-') {
                    return Err(Reply::fail(
                        "invalid_operand",
                        "target or setting",
                        "validate",
                    ));
                }
                args = vec![a["verb"].as_str().unwrap().into(), target, raw.into()];
                if x.get("args").is_some() {
                    args.push("--".into());
                    args.extend(words);
                }
            }
            "process.save" | "process.rename"
                if self.local_processes(&field("target")).is_some() =>
            {
                let edit = if name == "process.save" {
                    super::RecordEdit::Save
                } else {
                    super::RecordEdit::Rename(x["name"].as_str().unwrap_or_default())
                };
                return Ok(Reply::ok(json!(self.edit_process(edit, &field("target"))?)));
            }
            "process.purge" if self.local_processes("").is_some() => {
                return Ok(Reply::ok(json!(self.purge_processes()?)));
            }
            "process.delete" | "process.remove"
                if self.local_processes(&field("target")).is_some() =>
            {
                let action = if name == "process.delete" {
                    super::Removal::Delete
                } else {
                    super::Removal::Remove
                };
                return Ok(Reply::ok(json!(
                    self.remove_process(action, &field("target"))?
                )));
            }
            "process.start" | "process.restart" | "process.recall"
                if !field("target").contains('@') =>
            {
                use super::launch::RetainedAction;
                let action = match name {
                    "process.start" => RetainedAction::Start,
                    "process.restart" => RetainedAction::Restart,
                    _ => RetainedAction::Recall,
                };
                return self.retained_action(&field("target"), action);
            }
            "process.create" => return self.create_action(x),
            "process.list" => {
                if let Some(result) = self.process_list(x)? {
                    return Ok(result);
                }
                args.extend(["list".into(), "--json".into()]);
                if x["all"] == true || x["name"] == "all" {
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
            "process.top" if self.local_processes(&field("target")).is_some() => {
                return self.top_action(&field("target"));
            }
            "process.stats" => {
                if let Some(result) = self.process_stats(&field("target"))? {
                    return Ok(result);
                }
                args = strings(&a["command"]);
                args.push(field("target"));
            }
            "process.ports" => {
                if let Some(result) = self.process_ports(&field("target"))? {
                    return Ok(result);
                }
                args.extend(["ports".into(), field("target")]);
            }
            "process.info" => return self.process_info(&field("target"), name).map(Reply::ok),
            "process.inspect" => {
                let target = field("target");
                if let Some(data) = self.process_details(&target, "inspect")? {
                    return Ok(Reply::ok(data));
                }
                args.extend(["inspect".into(), target]);
            }
            "process.launch" => return self.launch_action(x, None),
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
            "agent.auth" => {
                args.extend([
                    "remote".into(),
                    "agent-auth".into(),
                    field("machine"),
                    field("harness"),
                ]);
            }
            "pane.open" => {
                if let Some(reply) = self.pane_action(x)? {
                    return Ok(reply);
                }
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
            "recording.screenshot" => return self.recorded_frame(x),
            "logs.search" | "layout.show" => return self.records(name, x),
            "layout.rename" | "layout.rm" | "layout.default" => return self.layout_change(name, x),
            "layout.list" => {
                if let Some(reply) = self.list_layouts()? {
                    return Ok(reply);
                }
                args.extend(["layout".into(), "list".into()]);
            }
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
        if matches!(name, "record.launch" | "record.relaunch") {
            if let Some(source) = x["source"].as_str() {
                if source.starts_with('-') {
                    return Err(Reply::fail("invalid_operand", "source", "validate"));
                }
                args.push(source.to_owned());
            }
        }
        if name == "message.received" {
            args.push("--received".into());
            if x.get("id").is_some() {
                args.push(field("id"))
            }
        }
        if name == "remote.color" && x.get("color").is_some() {
            args.push(field("color"));
        }
        if name == "logs.read" && x["follow"] == true {
            args.insert(1, "--follow".into());
        }
        if let Some(cmd) = x.get("command") {
            args.push("--".into());
            args.extend(strings(cmd))
        }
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
            terminal_pid,
            exec_result: name == "process.exec" && !field("target").contains('@'),
            ..*self
        };
        cfg.check(&args)
            .map_err(|e| Reply::fail("command_error", &e.to_string(), name))?;
        let out = runner
            .execute(&args, input)
            .map_err(|e| Reply::fail("command_error", &e.to_string(), name))?;
        if name == "agent.auth" {
            return runner.login_result(&field("machine"), &field("harness"), out);
        }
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
            let (code, message) = if out.code == 5 {
                let detail = out.stderr.trim();
                (
                    "not_found",
                    if detail.is_empty() {
                        "The selected process was not found."
                    } else {
                        detail
                    },
                )
            } else {
                (
                    "execution_failed",
                    "The execution command returned a nonzero status.",
                )
            };
            let mut r = Reply::fail(code, message, name);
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
        if name == "record.export" && out.code != 0 && out.stderr.contains("File exists.") {
            let mut r = Reply::fail("already_exists", out.stderr.trim(), name);
            r.body["error"]["cli_status"] = json!(out.code);
            return Err(r);
        }
        let out = out.checked(name)?;
        let mut data = match name {
            "process.stats" => {
                json!({"stats":out.json()?,"cpu_percent":null,"rss_bytes":null,"execution":null,"stdout":out.stdout,"stderr":out.stderr,"cli_status":out.code})
            }
            "process.ports" => {
                json!({"ports":out.stdout.lines().collect::<Vec<_>>(),"partial":null,"stdout":out.stdout,"stderr":out.stderr,"cli_status":out.code})
            }
            "process.inspect" => {
                let records = out.json()?;
                let record = records[0].as_object().ok_or_else(|| {
                    Reply::fail("invalid_output", "Expected a process record.", "decode")
                })?;
                json!({"record":record,"stdout":out.stdout,"stderr":out.stderr,"cli_status":out.code})
            }
            "record.show" => out.json()?,
            "process.list" | "record.list" => json!({"records":out.json()?}),
            "pane.open" => {
                let Some(id) =
                    parse_started_id(&out.stdout).or_else(|| parse_started_id(&out.stderr))
                else {
                    return Err(Reply::fail(
                        "unknown_target",
                        "Check the process list before repeating the command.",
                        name,
                    ));
                };
                json!({"target":id,"process":id})
            }
            _ => json!({"stdout":out.stdout,"stderr":out.stderr,"cli_status":out.code}),
        };
        if matches!(name, "process.inspect" | "process.stats") {
            if let Some(mask) = self.masker {
                crate::vault::mask::mask_json_value(&mut data, mask);
            }
            super::process::render_query(name, &mut data);
        }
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
