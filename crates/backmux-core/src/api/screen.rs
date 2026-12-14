use super::{actions::Reply, native::Runner};
use serde_json::{json, Value};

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
        let info = self
            .command(
                &["info".into(), "--json".into(), token.into()],
                None,
                "resolve",
            )?
            .json()?;
        let mut id = info["id"]
            .as_str()
            .filter(|s| s.len() == 12 && s.bytes().all(|c| c.is_ascii_hexdigit()))
            .ok_or_else(|| {
                Reply::fail(
                    "missing_id",
                    "The process record has no canonical ID.",
                    "resolve",
                )
            })?
            .to_string();
        if let Some((_, owner)) = token.rsplit_once('@') {
            id.push('@');
            id.push_str(owner)
        }
        Ok((id, info["broker_pid"].as_i64().filter(|p| *p > 1)))
    }

    pub fn screen(&self, name: &str, x: &Value) -> Result<Reply, Reply> {
        if name == "wait" {
            if let Some(wait) = self.bind_exit(x)? {
                return Ok(self.finish_exit(wait));
            }
        }
        let target = x["target"].as_str().unwrap();
        if target.is_empty() || target.starts_with('-') {
            return Err(Reply::fail(
                "invalid_target",
                "Provide a process name or ID.",
                "resolve",
            ));
        }
        let (id, broker_pid) = if name == "step" {
            self.resolve(target)?
        } else {
            (target.into(), None)
        };
        let run = Runner {
            broker_pid,
            wait_result: true,
            ..*self
        };
        if name == "peek" {
            return run.observe(&id, x);
        }
        if name == "resize" {
            run.command(
                &[
                    "resize".into(),
                    id.clone(),
                    x["cols"].to_string(),
                    x["rows"].to_string(),
                ],
                None,
                "resize",
            )?;
            return Ok(Reply::ok(
                json!({"target":id,"cols":x["cols"],"rows":x["rows"]}),
            ));
        }
        let mut reply = Reply::ok(json!({"target":id}));
        let mut before = None;
        if let Some(events) = x["events"].as_array() {
            let mut argv = vec!["send".into(), id.clone(), "--seq".into()];
            for e in events {
                if let Some(action) = e["mouse"].as_str() {
                    argv.extend([
                        "--mouse".into(),
                        format!(
                            "{action},{},{},{}",
                            e["col"],
                            e["row"],
                            e["button"].as_u64().unwrap_or(1)
                        ),
                    ]);
                } else {
                    let (k, v) = e.as_object().unwrap().iter().next().unwrap();
                    if k == "paste" && v == "-" {
                        return Err(Reply::fail(
                            "invalid_paste",
                            "The native paste command reserves - for standard input.",
                            "validate",
                        ));
                    }
                    argv.extend([format!("--{k}"), v.as_str().unwrap().into()]);
                }
            }
            let out = run
                .run(&argv, None)
                .map_err(|e| Reply::fail("unknown_delivery", &e.to_string(), "send"))?;
            before = out.stdout.trim().parse::<u64>().ok();
            if let Err(mut failure) = out.checked("send") {
                let mouse = failure.body["error"]["cli_status"] == 9;
                let mixed = events.iter().any(|e| e.get("mouse").is_none());
                failure.body["data"] = json!({"target":id,"before_seq":before,"delivery":if mouse && mixed{"partial"}else if mouse{"undelivered"}else{"unknown"}});
                if mouse && mixed {
                    failure.body["status"] = json!("partial")
                }
                return Err(failure);
            }
            reply.body["data"]["delivery"] = json!("sent");
            reply.body["data"]["before_seq"] = json!(before);
            if before.is_none() {
                let mut failed = Reply::fail(
                    "missing_counter",
                    "Input was sent. The pre-input counter is unavailable.",
                    "send",
                );
                failed.body["data"] = reply.body["data"].take();
                return Err(failed);
            }
        }
        if name == "wait" || x.get("when").is_some() {
            let when = &x["when"];
            let mut argv = vec!["wait".into(), id.clone()];
            for (k, flag) in [
                ("match", "--match"),
                ("regex", "--regex"),
                ("idle_ms", "--idle"),
                ("timeout_ms", "--timeout"),
            ] {
                if let Some(v) = when.get(k) {
                    argv.extend([
                        flag.into(),
                        v.as_str()
                            .map(String::from)
                            .unwrap_or_else(|| v.to_string()),
                    ]);
                }
            }
            if when["exit"] == true {
                argv.push("--exit".into())
            }
            let screen = ["idle_ms", "match", "regex"]
                .iter()
                .any(|k| when.get(k).is_some());
            if screen {
                if let Some(n) = before.or_else(|| when["since"].as_u64()) {
                    argv.extend(["--since".into(), n.to_string()])
                }
            }
            let result = run
                .run(&argv, None)
                .map_err(|e| Reply::fail("wait_failed", &e.to_string(), "wait"))
                .and_then(|out| {
                    if !screen && out.code == 0 {
                        reply.body["data"]["condition"] = json!("exit");
                        reply.body["data"]["exit_code"] =
                            json!(out.stdout.trim().parse::<i32>().ok());
                    } else {
                        for word in out.stdout.split_whitespace() {
                            if let Some((k, v)) = word.split_once('=') {
                                match k {
                                    "reason" => reply.body["data"]["condition"] = json!(v),
                                    "seq" => {
                                        reply.body["data"]["after_seq"] =
                                            json!(v.parse::<u64>().ok())
                                    }
                                    "exit_code" => {
                                        reply.body["data"]["exit_code"] =
                                            json!(v.parse::<i32>().ok())
                                    }
                                    _ => {}
                                }
                            }
                        }
                    }
                    out.checked("wait")
                });
            if let Err(mut fail) = result {
                fail.body["data"] = reply.body["data"].take();
                reply = fail;
            }
        }
        if let Some(options) = x.get("observe") {
            match run.observe(&id, options) {
                Ok(frame) => {
                    reply.body["data"]
                        .as_object_mut()
                        .unwrap()
                        .extend(frame.body["data"].as_object().unwrap().clone());
                    reply.image = frame.image;
                }
                Err(mut err) if reply.body["status"] == "ok" => {
                    err.body["data"] = reply.body["data"].take();
                    err.body["status"] = json!("partial");
                    return Err(err);
                }
                Err(err) => reply.body["data"]["observation_error"] = err.body["error"].clone(),
            }
        }
        Ok(reply)
    }

    fn observe(&self, id: &str, x: &Value) -> Result<Reply, Reply> {
        let format = x["format"].as_str().unwrap_or("json");
        let mut args = vec!["peek".into(), id.into()];
        if x["last_alt"] == true {
            args.push("--last-alt".into())
        }
        if format == "json" {
            args.push("--json".into());
        }
        if format == "png" {
            args.extend(["--image".into(), "-".into()]);
            for flag in ["no_footer", "no_ruler", "no_mouse_marker", "cursor_ring"] {
                if x[flag] == true {
                    args.push(format!("--{}", flag.replace('_', "-")))
                }
            }
            if let Some(n) = x.get("scale") {
                args.extend(["--scale".into(), n.to_string()])
            }
        } else if format == "ruler" {
            args.push("--ruler".into())
        }
        let remote = id.contains('@');
        let frame = format != "json" && !remote;
        let reader = Runner { frame, ..*self };
        let mut data = if remote && format != "json" {
            let mut inspect = vec!["peek".into(), id.into(), "--json".into()];
            if x["last_alt"] == true {
                inspect.push("--last-alt".into())
            }
            self.command(&inspect, None, "observe")?.json()?
        } else {
            Value::Null
        };
        let out = reader.command(&args, None, "observe")?;
        if format == "json" {
            data = out.json()?
        }
        if let Some(metadata) = out.metadata {
            data = serde_json::from_str(&metadata).map_err(|_| {
                Reply::fail(
                    "invalid_output",
                    "The frame metadata is invalid.",
                    "observe",
                )
            })?;
        }
        if !data.is_object() {
            return Err(Reply::fail(
                "invalid_output",
                "The screen result is invalid.",
                "observe",
            ));
        }
        let owner = id
            .rsplit_once('@')
            .map(|(_, m)| format!("@{m}"))
            .unwrap_or_default();
        let process = data["process"].as_str().unwrap_or(id);
        data["target"] = json!(format!("{process}{owner}"));
        data["format"] = json!(format);
        data["space"] = json!("process");
        if format != "json" {
            data.as_object_mut().unwrap().remove("lines");
            if format != "png" {
                data["text"] = json!(out.stdout)
            } else if out.image.is_none() {
                return Err(Reply::fail(
                    "invalid_image",
                    "The command returned no PNG image.",
                    "observe",
                ));
            }
        }
        let mut reply = Reply::ok(data);
        reply.image = out.image;
        Ok(reply)
    }
}
