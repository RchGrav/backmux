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
    let id: Identity = Identity::deserialize(data).map_err(|_| invalid())?;
    if id
        .execution
        .as_ref()
        .is_some_and(|e| e.store != id.store || e.process != id.process)
    {
        return Err(invalid());
    }
    Ok(id)
}

impl Identity {
    fn receipt(&self) -> LogReceipt {
        LogReceipt {
            process: self.process.clone(),
            store: self.store.clone(),
            execution: self.execution.clone(),
            stdout: String::new(),
            stderr: String::new(),
            stdout_bytes: 0,
            stderr_bytes: 0,
            cli_status: 0,
        }
    }
}

impl Runner<'_> {
    pub(in crate::api) fn snapshot_owner(
        &self,
        command: Command,
        args: Value,
    ) -> Result<Reply, Reply> {
        let body = self.owner_log_reply(command, "logs.read", args, 2 * super::LIMIT)?;
        let data = &body["data"];
        let receipt = identity(data)?.receipt();
        let result = receipt.capture(self, false, |sink| {
            for channel in ["stdout", "stderr"] {
                let text = data[channel].as_str().ok_or_else(invalid)?;
                if data[format!("{channel}_bytes")] != text.len() as u64 {
                    return Err(invalid());
                }
                for chunk in text.as_bytes().chunks(16384) {
                    if !sink(channel == "stderr", chunk) {
                        return Ok(());
                    }
                }
            }
            Ok(())
        })?;
        Ok(Reply::ok(json!(result)))
    }

    pub(in crate::api) fn search_owner(
        &self,
        command: Command,
        args: Value,
    ) -> Result<Reply, Reply> {
        let mut body = self.owner_log_reply(command, super::ACTION, args, super::LIMIT)?;
        // Offsets belong to the owner's text even when a local mask changes its length.
        if let Some(mask) = self.masker {
            crate::vault::mask::mask_json_value(&mut body, mask);
        }
        let mut remaining = super::LIMIT;
        for line in body["data"]["lines"].as_array().ok_or_else(invalid)? {
            let text = line["text"].as_str().ok_or_else(invalid)?;
            remaining = remaining.checked_sub(text.len()).ok_or_else(|| {
                Reply::fail(
                    "output_limit",
                    "The masked log page exceeds 8 MiB. Request fewer lines.",
                    super::ACTION,
                )
            })?;
        }
        Ok(Reply { body, image: None })
    }

    pub(in crate::api) fn follow_owner(
        &self,
        command: Command,
        machine: &str,
        args: Value,
    ) -> Result<Reply, Reply> {
        let expected = args["target"].as_object().map(|_| args["target"].clone());
        let (mut owner, started) = self.start_owner(command, "logs.read", args)?;
        let id = identity(&started["data"]).map_err(|_| {
            Reply::fail(
                "unsupported",
                "The owner did not identify the log. Update Backmux on that machine.",
                "logs.read",
            )
        })?;
        if expected.is_some_and(|wanted| started["data"]["execution"] != wanted) {
            return Err(invalid());
        }
        let receipt = id.receipt();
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
