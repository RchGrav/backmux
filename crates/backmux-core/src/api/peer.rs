//! The native registry supplies a command for the owning machine. Keep
//! request data on stdin and retain ownership of the transport process group.
use super::{
    native::{Output, Runner},
    Reply,
};
use std::{process::Command, sync::OnceLock};

pub type PeerResolver = fn(&str) -> Result<Command, i32>;
static PEER: OnceLock<PeerResolver> = OnceLock::new();

pub fn install_peer_resolver(resolver: PeerResolver) -> Result<(), PeerResolver> {
    PEER.set(resolver)
}

impl Runner<'_> {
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

impl super::Host {
    /// A one-shot owner connection cannot retain a follow handle. Keep the
    /// existing live stream and reverse-link paths for qualified targets.
    pub(super) fn owner_read(
        &mut self,
        name: &str,
        args: &serde_json::Value,
        background: bool,
    ) -> Result<Option<Reply>, super::Error> {
        let target = args["target"].as_str().unwrap();
        let selected = args["machine"].as_str();
        let (target, machine, explicit) = match (target.split_once('@'), selected) {
            (Some(_), Some(_)) => {
                return Err(super::catalog::invalid("Choose one machine for this read."))
            }
            (None, Some(machine)) if machine != "local" => (target, machine, true),
            (Some((target, machine)), None)
                if self.config.control && !self.config.caller_sandbox.sandboxed =>
            {
                (target, machine, false)
            }
            _ => return Ok(None),
        };
        if target.is_empty() || target.starts_with('-') || target.contains('@') {
            return Err(super::catalog::invalid("Select a process on one machine."));
        }
        if args["follow"] == true {
            if explicit {
                return Err(super::catalog::invalid(
                    "Use target@machine without the machine field to follow a remote log.",
                ));
            }
            return Ok(None);
        }
        let runner = Runner::new(&self.config, Some(&self.masker));
        let command = match runner.peer_command(machine) {
            Ok(Some(command)) => command,
            Ok(None) if !explicit => return Ok(None),
            Ok(None) => {
                return Ok(Some(Reply::fail(
                    "peer_unavailable",
                    "A registered machine command is required for remote MCP.",
                    "peer",
                )))
            }
            Err(r) => return Ok(Some(r)),
        };
        let mut request = args.clone();
        request["target"] = serde_json::json!(target);
        if background {
            let machine = machine.to_owned();
            let name = name.to_owned();
            return self
                .background(move |job| job.owner_action(command, &machine, &name, request))
                .map(Some);
        }
        Ok(Some(
            runner
                .owner_action(command, machine, name, request)
                .unwrap_or_else(|r| r),
        ))
    }
}
