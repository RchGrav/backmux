//! A remote operation and all of its event reads share one owner connection.
//! Only the local operation ID can be used by callers of this host.
#[cfg(not(feature = "ai"))]
use crate::api::{native::Runner, Reply};
#[cfg(not(feature = "ai"))]
use serde_json::Value;
#[cfg(not(feature = "ai"))]
use std::process::Command;

#[cfg(not(feature = "ai"))]
pub(in crate::api) struct OwnerOperation;

#[cfg(not(feature = "ai"))]
pub(in crate::api) fn invalid() -> Reply {
    Reply::fail(
        "invalid_output",
        "The owner returned an invalid operation result.",
        "peer",
    )
}

#[cfg(not(feature = "ai"))]
fn mcp_disabled() -> Reply {
    Reply::fail(
        "disabled",
        "Remote MCP peer forwarding is not enabled in this build (FEAT_AI=0).",
        "peer",
    )
}

#[cfg(not(feature = "ai"))]
impl Runner<'_> {
    pub(crate) fn connection_error(&self, _e: impl ToString) -> Reply {
        mcp_disabled()
    }

    pub(in crate::api) fn owner_log_reply(
        &self,
        _command: Command,
        _action: &str,
        _args: Value,
        _limit: usize,
    ) -> Result<Value, Reply> {
        Err(mcp_disabled())
    }

    pub(in crate::api) fn start_owner(
        &self,
        _command: Command,
        _action: &str,
        _args: Value,
    ) -> Result<(OwnerOperation, Value), Reply> {
        Err(mcp_disabled())
    }

    pub(super) fn owner_failure(&self, _body: Value) -> Reply {
        mcp_disabled()
    }

    pub(in crate::api) fn wait_owner(
        &self,
        _command: Command,
        _machine: &str,
        _args: Value,
    ) -> Result<Reply, Reply> {
        Err(mcp_disabled())
    }

    pub(crate) fn owner_action(
        &self,
        _command: Command,
        _name: &str,
        _args: Value,
    ) -> Result<Reply, Reply> {
        Err(mcp_disabled())
    }
}

#[cfg(not(feature = "ai"))]
impl OwnerOperation {
    pub(in crate::api) fn finish(
        &mut self,
        _runner: &Runner<'_>,
        _publish: impl FnMut(&Value) -> Result<(), Reply>,
    ) -> Result<Value, Reply> {
        Err(mcp_disabled())
    }
}

#[cfg(feature = "ai")]
use crate::{
    api::{
        native::{ChildIo, Runner},
        operations, Reply, DEFAULT_CALL_TIMEOUT, MAX_CALL_TIMEOUT,
    },
    events::Notification,
    mcp::peer::Connection,
    vault::mask::mask_json_value,
};
#[cfg(feature = "ai")]
use serde_json::{json, Value};
#[cfg(feature = "ai")]
use std::{
    os::unix::process::CommandExt,
    process::{Child, Command, Stdio},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

#[cfg(feature = "ai")]
pub(super) struct Transport(Arc<Mutex<Child>>);
#[cfg(feature = "ai")]
impl Drop for Transport {
    fn drop(&mut self) {
        let mut child = self.0.lock().unwrap();
        operations::terminate(&mut child, true);
        let _ = child.wait();
    }
}

#[cfg(feature = "ai")]
pub(in crate::api) struct OwnerOperation {
    client: Connection,
    _transport: Transport,
    id: String,
    cursor: u64,
}

#[cfg(feature = "ai")]
pub(in crate::api) fn invalid() -> Reply {
    Reply::fail(
        "invalid_output",
        "The owner returned an invalid operation result.",
        "peer",
    )
}

#[cfg(feature = "ai")]
impl Runner<'_> {
    pub(crate) fn connection_error(&self, e: impl ToString) -> Reply {
        if self.operation.is_some_and(|op| op.cancelled()) {
            return Reply::new("cancelled", json!({}));
        }
        let text = e.to_string();
        let detail = self
            .masker
            .map_or_else(|| text.clone(), |m| m.mask_str(&text));
        Reply::fail("peer_unavailable", &detail, "peer")
    }

    pub(super) fn connect_owner(
        &self,
        mut command: Command,
    ) -> Result<(Connection, Transport), Reply> {
        let wake = Notification::new().map_err(|e| self.connection_error(e))?;
        if let Some(op) = self.operation {
            let signal = wake.sender();
            op.on_cancel(move || signal.wake());
        }
        command
            .process_group(0)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        let transport = Transport(
            self.spawn_child(&mut command, ChildIo::Transport)
                .map_err(|e| self.connection_error(e))?,
        );
        let client = Connection::open(&mut transport.0.lock().unwrap(), wake)
            .map_err(|e| self.connection_error(e))?;
        Ok((client, transport))
    }

    pub(in crate::api) fn owner_log_reply(
        &self,
        command: Command,
        action: &str,
        args: Value,
        limit: usize,
    ) -> Result<Value, Reply> {
        let (mut client, _transport) = self.connect_owner(command)?;
        client
            .initialize_log_reader(limit)
            .map_err(|e| self.connection_error(e))?;
        let body = client.call(self, action, args, false, self.timeout)?;
        if body["status"] != "ok" {
            return Err(self.owner_failure(body));
        }
        Ok(body)
    }

    pub(in crate::api) fn start_owner(
        &self,
        command: Command,
        action: &str,
        args: Value,
    ) -> Result<(OwnerOperation, Value), Reply> {
        let (mut client, transport) = self.connect_owner(command)?;
        client.initialize().map_err(|e| self.connection_error(e))?;
        let body = client.call(self, action, args, true, DEFAULT_CALL_TIMEOUT)?;
        if body["status"] != "accepted" {
            return Err(self.owner_failure(body));
        }
        let id = body["data"]["id"]
            .as_str()
            .filter(|s| !s.is_empty() && s.len() < 128)
            .ok_or_else(invalid)?
            .to_owned();
        let cursor = cursor(&body)?;
        Ok((
            OwnerOperation {
                client,
                _transport: transport,
                id,
                cursor,
            },
            body,
        ))
    }

    pub(super) fn owner_failure(&self, mut body: Value) -> Reply {
        if !matches!(
            body["status"].as_str(),
            Some("error" | "cancelled" | "timeout")
        ) {
            return invalid();
        }
        if let Some(mask) = self.masker {
            mask_json_value(&mut body, mask);
        }
        Reply { body, image: None }
    }

    pub(in crate::api) fn wait_owner(
        &self,
        command: Command,
        machine: &str,
        args: Value,
    ) -> Result<Reply, Reply> {
        let requested = args["target"].as_object().map(|_| args["target"].clone());
        let (mut owner, accepted) = self.start_owner(command, "wait", args)?;
        let expected = &accepted["data"]["execution"];
        if requested.as_ref().is_some_and(|r| r != expected) {
            return Err(invalid());
        }
        if !expected.is_null() {
            let mut event = json!({"phase":"waiting","execution":expected,"machine":machine});
            if let Some(mask) = self.masker {
                mask_json_value(&mut event, mask);
            }
            if !self.operation.unwrap().publish(event)? {
                return Err(invalid());
            }
        }
        let mut body = owner.finish(self, |_| Ok(())).map_err(|mut error| {
            if !expected.is_null() {
                let mut reference = expected.clone();
                if let Some(mask) = self.masker {
                    mask_json_value(&mut reference, mask);
                }
                error.body["data"]["execution"] = reference;
            }
            error
        })?;
        if !expected.is_null() && body["data"]["execution"] != *expected {
            return Err(invalid());
        }
        if let Some(mask) = self.masker {
            mask_json_value(&mut body, mask);
        }
        Ok(Reply { body, image: None })
    }
}

#[cfg(feature = "ai")]
fn cursor(body: &Value) -> Result<u64, Reply> {
    body["cursor"]
        .as_str()
        .and_then(|s| s.parse().ok())
        .ok_or_else(invalid)
}

#[cfg(feature = "ai")]
impl OwnerOperation {
    pub(in crate::api) fn finish(
        &mut self,
        runner: &Runner<'_>,
        mut publish: impl FnMut(&Value) -> Result<(), Reply>,
    ) -> Result<Value, Reply> {
        // The owner blocks on events. Reserve part of the RPC deadline for transport.
        let wait = MAX_CALL_TIMEOUT - Duration::from_secs(30);
        loop {
            let args = json!({"id":self.id,"cursor":self.cursor.to_string(),"wait_ms":wait.as_millis() as u64,"limit":32});
            let start = Instant::now();
            let page = self
                .client
                .call(runner, "operation.read", args, false, MAX_CALL_TIMEOUT)?;
            if page["status"] != "ok" {
                return Err(runner.owner_failure(page));
            }
            let data = &page["data"];
            let events = data["events"].as_array().ok_or_else(invalid)?;
            let next = cursor(&page)?;
            if data["id"] != self.id
                || next.checked_sub(self.cursor) != Some(events.len() as u64)
                || data["host_closed"] == true
                || !data["has_more"].is_boolean()
                // Do not turn an owner ignoring wait_ms into an idle request loop.
                || (events.is_empty() && start.elapsed() < wait)
            {
                return Err(invalid());
            }
            self.cursor = next;
            for event in events {
                if event["truncated"] == true {
                    return Err(Reply::fail(
                        "output_limit",
                        "The owner reached its operation output limit.",
                        "peer",
                    ));
                }
                if event.get("state").is_none() {
                    publish(event)?;
                }
            }
            if data["has_more"] == true {
                continue;
            }
            if data["state"] == "running" {
                continue;
            }
            let body = &data["result"];
            if body["status"] != "ok" {
                return Err(runner.owner_failure(body.clone()));
            }
            if data["state"] != "completed" || !body["data"].is_object() {
                return Err(invalid());
            }
            return Ok(body.clone());
        }
    }
}
