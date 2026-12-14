use super::{actions::Reply, native::Runner};
use serde_json::{json, Value};

pub(super) fn pid(handle: &Value) -> Result<u32, Reply> {
    handle
        .as_str()
        .and_then(|s| s.strip_prefix('T'))
        .and_then(|s| s.split_once('-'))
        .and_then(|(n, _)| n.parse::<u32>().ok())
        .filter(|n| *n > 1 && *n <= i32::MAX as u32)
        .ok_or_else(|| {
            Reply::fail(
                "invalid_terminal",
                "Use a handle from terminal.list.",
                "resolve",
            )
        })
}

impl Runner<'_> {
    pub fn open_client(&self, name: &str, x: &Value) -> Result<Reply, Reply> {
        let mut argv = vec![self.config.backmux_bin.clone()];
        match name {
            "interface.open" => {
                let (id, _) = self.resolve(x["broker"].as_str().unwrap())?;
                argv.extend(["interface".into(), "-r".into(), id]);
            }
            "shell.open" => {
                argv = vec![std::env::var("SHELL")
                    .ok()
                    .filter(|v| v.starts_with('/'))
                    .unwrap_or_else(|| "/bin/sh".into())];
            }
            _ => {
                let target = x["target"].as_str().unwrap();
                match x["viewer"].as_str().unwrap() {
                    "logs" => argv.extend(["logs".into(), "--view".into()]),
                    "play" => argv.extend(["manager".into(), "play".into()]),
                    v => argv.push(v.into()),
                }
                argv.push(target.to_owned());
            }
        }
        let mut args = json!({"argv":argv});
        for key in ["terminal", "cwd"] {
            if let Some(v) = x.get(key) {
                args[key] = v.clone()
            }
        }
        let open = self
            .config
            .action("pane.open")
            .map_err(|e| Reply::fail("unavailable", &e.to_string(), name))?;
        self.typed(open, &args)
    }

    fn request(&self, name: &str, x: &Value) -> Result<Vec<Value>, Reply> {
        let selector = if name == "terminal.list" {
            "all".into()
        } else if let Some(handle) = x.get("terminal") {
            pid(handle)?.to_string()
        } else {
            "current".into()
        };
        let body = json!({"action":name,"arguments":x});
        let args = [
            "mcp".into(),
            "_workspace".into(),
            selector,
            body.to_string(),
        ];
        let out = self
            .execute(&args, None)
            .map_err(|e| Reply::fail("transport", &e.to_string(), name))?;
        if out.code == 10 {
            return Err(Reply::fail("terminal_unavailable", &out.stderr, name));
        }
        let out = out.checked(name)?;
        out.stdout
            .lines()
            .map(|line| {
                serde_json::from_str(line).map_err(|_| {
                    Reply::fail(
                        "invalid_result",
                        "The terminal returned invalid JSON.",
                        name,
                    )
                })
            })
            .collect()
    }

    pub fn workspace(&self, name: &str, x: &Value) -> Result<Reply, Reply> {
        if !self.config.control || self.config.caller_sandbox.sandboxed {
            return Err(Reply::fail(
                "access_denied",
                "This broker has no terminal control.",
                "access",
            ));
        }
        let mut states = self.request(name, x)?;
        if name == "terminal.list" {
            for state in &mut states {
                if let Some(fields) = state.as_object_mut() {
                    fields.remove("panes");
                    fields.remove("zones");
                    fields.remove("view");
                }
            }
            return Ok(Reply::ok(json!({"terminals":states})));
        }
        let mut state = states
            .pop()
            .ok_or_else(|| Reply::fail("terminal_unavailable", "Open a Backmux terminal.", name))?;
        if matches!(name, "zone.show" | "zone.list" | "pane.list") {
            let all = self.request("terminal.list", &json!({}))?;
            let same = all
                .iter()
                .filter(|t| t["map"] == state["map"])
                .collect::<Vec<_>>();
            if name == "pane.list" {
                let panes = state["panes"].as_array_mut().unwrap();
                if let Some(z) = x.get("zone") {
                    panes.retain(|p| p["zone"] == *z)
                }
                for pane in panes {
                    if let Some(holder) = same.iter().find(|t| {
                        t["panes"].as_array().is_some_and(|ps| {
                            ps.iter()
                                .any(|p| p["target"] == pane["target"] && p["connected"] == true)
                        })
                    }) {
                        pane["holder"] = holder["terminal"].clone()
                    }
                }
                state.as_object_mut().unwrap().remove("zones");
            } else {
                for zone in state["zones"].as_array_mut().unwrap() {
                    zone["terminal"] = same
                        .iter()
                        .find(|t| t["zone"] == zone["zone"])
                        .map(|t| t["terminal"].clone())
                        .unwrap_or(Value::Null);
                }
                state["terminals"] = Value::Array(
                    same.iter()
                        .map(|t| json!({"terminal":t["terminal"],"zone":t["zone"]}))
                        .collect(),
                );
                state.as_object_mut().unwrap().remove("panes");
            }
        } else {
            state.as_object_mut().unwrap().remove("zones");
            state.as_object_mut().unwrap().remove("panes");
        }
        if let Some(err) = state.as_object_mut().unwrap().remove("error") {
            let mut failed = Reply::fail("workspace_error", err.as_str().unwrap_or_default(), name);
            if state["homes"].as_array().is_some_and(|h| !h.is_empty()) {
                failed.body["status"] = json!("partial")
            }
            failed.body["data"] = state;
            return Err(failed);
        }
        Ok(Reply::new(
            if name == "pane.detach" {
                "accepted"
            } else {
                "ok"
            },
            state,
        ))
    }
}
