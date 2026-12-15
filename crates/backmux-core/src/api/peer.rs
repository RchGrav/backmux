//! The native registry supplies a command for the owning machine. Keep
//! request data on stdin and retain ownership of the transport process group.
pub(super) mod stream;
mod termination;
use super::{
    native::{Output, Runner},
    Reply,
};
use serde_json::{json, Value};
use std::{process::Command, sync::OnceLock};

pub type PeerResolver = fn(&str) -> Result<Command, i32>;
static PEER: OnceLock<PeerResolver> = OnceLock::new();

pub fn install_peer_resolver(resolver: PeerResolver) -> Result<(), PeerResolver> {
    PEER.set(resolver)
}

impl Runner<'_> {
    fn identify_owner(&self, reply: &mut Reply, machine: &str) {
        let owner = self
            .masker
            .map_or_else(|| machine.to_owned(), |m| m.mask_str(machine));
        let data = &mut reply.body["data"];
        if let Some(target) = data["target"].as_str() {
            data["target"] = json!(format!("{target}@{owner}"));
        }
        data["machine"] = json!(owner);
        if matches!(
            reply.body["next"]["action"].as_str(),
            Some("process.observe" | "wait")
        ) && reply.body["next"]["arguments"].is_object()
        {
            reply.body["next"]["arguments"]["machine"] = json!(owner);
        }
    }

    pub(crate) fn peer_command(&self, machine: &str) -> Result<Option<Command>, Reply> {
        let failed = || {
            Reply::fail(
                "peer_unavailable",
                "Select a registered machine with --control.",
                "peer",
            )
        };
        if !self.config.control
            || self.config.caller_sandbox.sandboxed
            || machine.is_empty()
            || machine.starts_with('-')
            || !self.config.store_dir.is_absolute()
        {
            return Err(failed());
        }
        let resolve = PEER.get().ok_or_else(failed)?;
        let mut command = match resolve(machine) {
            Ok(cmd) => cmd,
            Err(6) => return Ok(None),
            Err(_) => return Err(failed()),
        };
        if let Some(dir) = &self.config.caller_sandbox.cwd {
            command.current_dir(dir);
        }
        command.env("BACKMUX_SESSION_ID", &self.config.session_id);
        Ok(Some(command))
    }

    pub(crate) fn peer_exchange(&self, command: Command, input: &str) -> Result<Output, Reply> {
        let runner = Runner {
            masker: None,
            ..*self
        };
        runner.transport(command, Some(input)).map_err(|e| {
            let msg = e.to_string();
            let detail = self
                .masker
                .map_or_else(|| msg.clone(), |m| m.mask_str(&msg));
            Reply::fail("peer_unavailable", &detail, "peer")
        })
    }
}

/// Machine administration edits a local registration. Other actions with a
/// machine selector run on that owner. Discovery uses this same distinction.
pub(super) fn routes_to_owner(action: &Value) -> bool {
    action["group"] != "remote" && action["inputSchema"]["properties"].get("machine").is_some()
}

impl super::Host {
    pub(super) fn dispatch_owner(
        &mut self,
        action: &Value,
        name: &str,
        args: &Value,
        background: bool,
    ) -> Result<Option<Reply>, super::Error> {
        use super::catalog::invalid;
        let termination = super::launch::Termination::from_action(name);
        let history = matches!(name, "logs.read" | "logs.search" | "message.received");
        let details = matches!(
            name,
            "process.info" | "process.inspect" | "process.top" | "process.stats" | "process.ports"
        );
        let qualified = if history
            || details
            || termination.is_some()
            || action["group"] == "tui"
            || name == "process.observe"
        {
            args["target"]
                .as_str()
                .and_then(|token| token.split_once('@'))
        } else {
            None
        };
        let (machine, target) = match (qualified, args["machine"].as_str()) {
            (Some(_), Some(_)) if action["group"] == "tui" => {
                return Ok(Some(Reply::fail(
                    "invalid_target",
                    "Choose one machine for a screen action.",
                    "resolve",
                )))
            }
            (Some(_), Some(_)) => return Err(invalid("Choose one machine for this action.")),
            (None, Some(machine)) if machine != "local" => (machine, None),
            (Some((target, machine)), None)
                if self.config.control && (!history || !self.config.caller_sandbox.sandboxed) =>
            {
                (machine, Some(target))
            }
            _ => return Ok(None),
        };
        if target.is_some_and(|t| t.is_empty() || t.starts_with('-')) || machine.contains('@') {
            return Err(invalid("Select a process on one machine."));
        }
        let mut runner = Runner::new(&self.config, Some(&self.masker));
        runner.stream_masker = Some(&self.masker);
        let mut request = args.clone();
        request.as_object_mut().unwrap().remove("machine");
        if let Some(token) = target {
            request["target"] = json!(token);
        }
        let execution = if name == "wait" && request["target"].is_object() {
            match runner.bind_exit(&request) {
                Ok(wait) => wait.map(|w| w.wanted),
                Err(r) => return Ok(Some(r)),
            }
        } else if termination.is_some() && args["target"].is_object() {
            match serde_json::from_value::<super::ExecutionRef>(args["target"].clone()) {
                Ok(reference) => Some(reference),
                Err(_) => {
                    return Ok(Some(Reply::fail(
                        "invalid_target",
                        "Use a valid execution reference.",
                        "resolve",
                    )))
                }
            }
        } else {
            None
        };
        let unavailable = |mut reply: Reply| {
            if let Some(reference) = &execution {
                reference.identify(&mut reply);
            }
            runner.identify_owner(&mut reply, machine);
            Ok(Some(reply))
        };
        let command = match runner.peer_command(machine) {
            Ok(Some(command)) => command,
            Ok(None) if target.is_some() && (history || details || termination.is_some()) => {
                return Ok(None)
            }
            Ok(None) => {
                return unavailable(Reply::fail(
                    "peer_unavailable",
                    "A registered machine command is required for remote MCP.",
                    "peer",
                ))
            }
            Err(r) => return unavailable(r),
        };
        let follow = name == "logs.read" && request["follow"] == true;
        let owner = machine.to_owned();
        let operation = name.to_owned();
        let expected = execution.clone();
        let run = move |job: &Runner<'_>| {
            let result = if let Some(action) = termination {
                job.terminate_owner(command, &owner, action, request, expected.as_ref())
            } else if follow {
                job.follow_owner(command, &owner, request)
            } else if operation == "logs.read" {
                job.snapshot_owner(command, request)
            } else if operation == "logs.search" {
                job.search_owner(command, request)
            } else if background && operation == "wait" {
                job.wait_owner(command, &owner, request)
            } else {
                job.owner_action(command, &operation, request)
            };
            let mut reply = result.unwrap_or_else(|error| error);
            if let Some(reference) = expected {
                if termination.is_none()
                    && reply.body["status"] == "ok"
                    && reply.body["data"]["execution"] != json!(reference)
                {
                    reply = Reply::fail(
                        "invalid_output",
                        "The owner did not confirm the requested execution.",
                        "wait",
                    );
                }
                if reply.body["status"] != "ok" {
                    if termination.is_some() {
                        reference.identify(&mut reply);
                    } else {
                        reply.body["data"]["execution"] = json!(reference);
                    }
                }
            }
            if reply.body["status"] == "ok" {
                super::process::render_query(&operation, &mut reply.body["data"]);
            }
            job.identify_owner(&mut reply, &owner);
            Ok(reply)
        };
        if follow || (background && name != "agent.list") {
            let mut reply = self.background(run)?;
            reply.body["data"]["machine"] = json!(self.masker.mask_str(machine));
            if let Some(reference) = execution {
                reply.body["data"]["execution"] = json!(reference);
            }
            return Ok(Some(reply));
        }
        runner.allow_condition_time(args);
        Ok(Some(run(&runner).unwrap_or_else(|r| r)))
    }
}
