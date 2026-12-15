//! The owner pins the native snapshot. Reuse the local log decoder and
//! publication limits for the second masking boundary on this host.
use super::{LogReceipt, Reply, Runner};
use crate::api::{peer::stream::invalid, ExecutionRef, ProcessRef, StoreRef};
use serde::Deserialize;
use serde_json::{json, Value};
use std::process::Command;

#[derive(Deserialize, PartialEq)]
struct Identity {
    process: ProcessRef,
    store: StoreRef,
    execution: Option<ExecutionRef>,
}

fn identity(data: &Value) -> Result<Identity, Reply> {
    let id: Identity = serde_json::from_value(data.clone()).map_err(|_| invalid())?;
    if id
        .execution
        .as_ref()
        .is_some_and(|e| e.store != id.store || e.process != id.process)
    {
        return Err(invalid());
    }
    Ok(id)
}

impl Runner<'_> {
    pub(in crate::api) fn follow_owner(
        &self,
        command: Command,
        machine: &str,
        args: Value,
    ) -> Result<Reply, Reply> {
        let (mut owner, started) = self.start_owner(command, "logs.read", args)?;
        let id = identity(&started["data"]).map_err(|_| {
            Reply::fail(
                "unsupported",
                "The owner did not identify the log. Update Backmux on that machine.",
                "logs.read",
            )
        })?;
        let receipt = LogReceipt {
            process: id.process.clone(),
            store: id.store.clone(),
            execution: id.execution.clone(),
            stdout: String::new(),
            stderr: String::new(),
            stdout_bytes: 0,
            stderr_bytes: 0,
            cli_status: 0,
        };
        let mut event = Reply::ok(json!({"phase":"following","machine":machine}));
        receipt.identify(&mut event);
        if let Some(mask) = self.masker {
            crate::vault::mask::mask_json_value(&mut event.body, mask);
        }
        if !self.operation.unwrap().publish(event.body["data"].take())? {
            return Err(invalid());
        }
        let mut bytes = [0u64; 2];
        let result = receipt.capture(self, true, |sink| {
            let body = owner.finish(self, |event| {
                let err = match event["stream"].as_str() {
                    Some("stderr") => true,
                    Some("stdout") => false,
                    _ => return Err(invalid()),
                };
                let text = event["text"].as_str().ok_or_else(invalid)?;
                bytes[usize::from(err)] += text.len() as u64;
                if !sink(err, text.as_bytes()) {
                    return Err(invalid());
                }
                Ok(())
            })?;
            let data = &body["data"];
            if identity(data)? != id
                || data["stdout_bytes"] != bytes[0]
                || data["stderr_bytes"] != bytes[1]
            {
                return Err(invalid());
            }
            Ok(())
        });
        result.map(|data| Reply::ok(json!(data)))
    }
}
