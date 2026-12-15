use super::{actions::Reply, native::Runner};
use crate::{events::Notification, vault::mask::mask_json_value};
use serde_json::{json, Value};
use std::{
    io,
    os::fd::{AsFd, BorrowedFd},
    path::Path,
    sync::OnceLock,
    time::Duration,
};

#[derive(Clone, Copy)]
pub enum TerminalSelection {
    All,
    Current,
    Pid(u32),
}

/// A compositor owns its live state. The client passes a single structured
/// request and receives a snapshot from each selected terminal.
pub type WorkspaceExchange =
    fn(&Path, TerminalSelection, &Value, Duration, BorrowedFd<'_>) -> io::Result<Vec<Value>>;
static EXCHANGE: OnceLock<WorkspaceExchange> = OnceLock::new();

pub fn install_workspace_exchange(exchange: WorkspaceExchange) -> Result<(), WorkspaceExchange> {
    EXCHANGE.set(exchange)
}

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

    fn exchange_workspace(&self, name: &str, x: &Value) -> Result<Vec<Value>, Reply> {
        let selection = if name == "terminal.list" {
            TerminalSelection::All
        } else if let Some(handle) = x.get("terminal") {
            TerminalSelection::Pid(pid(handle)?)
        } else {
            TerminalSelection::Current
        };
        let body = json!({"action":name,"arguments":x});
        if let Some(exchange) = EXCHANGE
            .get()
            .filter(|_| self.config.store_dir.is_absolute())
        {
            let wake =
                Notification::new().map_err(|e| Reply::fail("transport", &e.to_string(), name))?;
            if let Some(op) = self.operation {
                let sender = wake.sender();
                op.on_cancel(move || sender.wake());
            }
            match exchange(
                &self.config.store_dir,
                selection,
                &body,
                self.timeout,
                wake.as_fd(),
            ) {
                Ok(mut states) => {
                    if let Some(mask) = self.masker {
                        for state in &mut states {
                            mask_json_value(state, mask);
                        }
                    }
                    return Ok(states);
                }
                // Only lock contention before a mutation may use the blocking
                // command adapter. Its wait can be cancelled as a child process.
                Err(e) if e.raw_os_error() == Some(libc::EBUSY) => (),
                Err(e) => {
                    let code = match e.raw_os_error() {
                        Some(libc::ECANCELED) => "cancelled",
                        Some(libc::ETIMEDOUT) => "timeout",
                        Some(libc::EMSGSIZE) => "invalid_operand",
                        Some(libc::ENOENT) => {
                            return Err(Reply::fail(
                                "terminal_unavailable",
                                "The selected terminal is unavailable.",
                                name,
                            ))
                        }
                        _ if e.kind() == io::ErrorKind::InvalidData => "invalid_result",
                        _ => "command_failed",
                    };
                    let message = self
                        .masker
                        .map_or_else(|| e.to_string(), |m| m.mask_str(&e.to_string()));
                    return Err(Reply::fail(code, &message, name));
                }
            }
        }
        let selector = match selection {
            TerminalSelection::All => "all".into(),
            TerminalSelection::Current => "current".into(),
            TerminalSelection::Pid(pid) => pid.to_string(),
        };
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

    pub(super) fn request(&self, name: &str, x: &Value) -> Result<Vec<Value>, Reply> {
        let states = self.exchange_workspace(name, x)?;
        for state in &states {
            if !state["terminal"].is_string()
                || !["panes", "zones"].iter().all(|key| {
                    state[*key]
                        .as_array()
                        .is_some_and(|items| items.iter().all(Value::is_object))
                })
            {
                return Err(Reply::fail(
                    "invalid_result",
                    "Incomplete workspace snapshot.",
                    name,
                ));
            }
        }
        Ok(states)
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
            let all = self
                .request("terminal.list", &json!({}))
                .map_err(|mut err| {
                    if name == "zone.show" {
                        // The move already reached the selected compositor.
                        err.body["status"] = json!("partial");
                        err.body["data"] = state.clone();
                    }
                    err
                })?;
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
