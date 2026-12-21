//! Pin a remote shutdown to one execution before submitting it to the owner.
#[cfg(not(feature = "ai"))]
use crate::api::{launch::Termination, native::Runner, ExecutionRef, Reply};
#[cfg(not(feature = "ai"))]
use serde_json::Value;
#[cfg(not(feature = "ai"))]
use std::process::Command;

#[cfg(not(feature = "ai"))]
impl Runner<'_> {
    pub(super) fn terminate_owner(
        &self,
        _command: Command,
        _machine: &str,
        _action: Termination,
        _args: Value,
        _expected: Option<&ExecutionRef>,
    ) -> Result<Reply, Reply> {
        Err(Reply::fail(
            "disabled",
            "Remote MCP peer forwarding is not enabled in this build (FEAT_AI=0).",
            "peer",
        ))
    }
}

#[cfg(feature = "ai")]
use super::stream::invalid;
#[cfg(feature = "ai")]
use crate::{
    api::{
        launch::{Termination, TerminationReceipt},
        native::Runner,
        ExecutionRef, Reply, DEFAULT_CALL_TIMEOUT,
    },
    vault::mask::mask_json_value,
};
#[cfg(feature = "ai")]
use serde::Deserialize;
#[cfg(feature = "ai")]
use serde_json::{json, Value};
#[cfg(feature = "ai")]
use std::process::Command;

#[cfg(feature = "ai")]
impl Runner<'_> {
    pub(super) fn terminate_owner(
        &self,
        command: Command,
        machine: &str,
        action: Termination,
        args: Value,
        expected: Option<&ExecutionRef>,
    ) -> Result<Reply, Reply> {
        let (mut client, _transport) = self.connect_owner(command)?;
        client.initialize().map_err(|e| self.connection_error(e))?;
        let (phase, _) = action.route();
        let wanted = if let Some(reference) = expected {
            reference.clone()
        } else {
            let observed =
                client.call(self, "process.observe", args, false, DEFAULT_CALL_TIMEOUT)?;
            if observed["status"] != "ok" {
                return Err(self.owner_failure(observed));
            }
            let data = &observed["data"];
            if data["execution"].is_null() {
                return Err(Reply::fail(
                    "unsupported",
                    "The owner did not identify an execution. Inspect the record on that machine.",
                    phase,
                ));
            }
            let reference = ExecutionRef::deserialize(&data["execution"]).map_err(|_| invalid())?;
            if data["store"] != reference.store.id() || data["id"] != reference.process.id() {
                return Err(invalid());
            }
            reference
        };
        let mut event = json!({"phase":"terminating","machine":machine,"execution":wanted});
        if let Some(mask) = self.masker {
            mask_json_value(&mut event, mask);
        }
        if self.operation.is_some_and(|op| !op.admit_transport(event)) {
            return Err(Reply::new("cancelled", json!({"execution":wanted})));
        }

        // Once submission starts, loss of the acknowledgement cannot establish
        // whether the owner delivered the signal. Never resend the request.
        let unknown = || {
            let mut error = Reply::fail(
                "termination_unknown",
                "The owner did not confirm the outcome. Check this execution before retrying.",
                phase,
            );
            wanted.identify(&mut error);
            error.body["next"] = json!({"action":"wait","arguments":{"target":wanted}});
            error
        };
        let result = client.call(
            self,
            phase,
            json!({"target":wanted}),
            false,
            DEFAULT_CALL_TIMEOUT,
        );
        let mut reply = match result {
            Ok(body)
                if body["status"] == "ok"
                    && TerminationReceipt::deserialize(&body["data"]).is_ok_and(|receipt| {
                        receipt.action == action
                            && receipt.cli_status == 0
                            && receipt.execution.as_ref() == Some(&wanted)
                            && receipt.store == wanted.store
                            && receipt.process == wanted.process
                    }) =>
            {
                Reply { body, image: None }
            }
            Ok(body)
                if body["status"] == "error"
                    && body["error"]["code"].is_string()
                    && (body["data"]["execution"].is_null()
                        || body["data"]["execution"] == json!(wanted)) =>
            {
                let mut error = Reply { body, image: None };
                wanted.identify(&mut error);
                error
            }
            _ => unknown(),
        };
        if let Some(mask) = self.masker {
            mask_json_value(&mut reply.body, mask);
        }
        Ok(reply)
    }
}
