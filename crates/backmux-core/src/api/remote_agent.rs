//! Keep one saved transport for both stages of an installation. The remote
//! command can change while the probe runs.
use super::{
    native::{Output, Runner},
    Reply,
};
use crate::acp::{
    deploy::{self, DeployState, Stage},
    harnesses::find_harness,
};
use serde_json::json;
use std::{
    process::Child,
    sync::{Arc, Mutex, OnceLock},
    time::{Duration, Instant},
};

pub type TransportResolver = fn(&str) -> Result<Vec<String>, i32>;
static TRANSPORT: OnceLock<TransportResolver> = OnceLock::new();

pub fn install_transport_resolver(resolver: TransportResolver) -> Result<(), TransportResolver> {
    TRANSPORT.set(resolver)
}

impl Runner<'_> {
    pub(super) fn install_remote(&self, machine: &str, harness: &str) -> Result<Reply, Reply> {
        let phase = "agent.install";
        self.config
            .check(&[
                "remote".into(),
                "agent-install".into(),
                machine.into(),
                harness.into(),
            ])
            .map_err(|e| Reply::fail("access_denied", &e.to_string(), phase))?;
        let mask = |s: &str| self.masker.map_or_else(|| s.to_owned(), |m| m.mask_str(s));
        let mut data =
            json!({"machine":mask(machine),"harness":mask(harness),"state":"not_started"});
        let failure = |code: &str, detail: &str, status: i32, data| {
            let mut reply = Reply::fail(code, &mask(detail), phase);
            reply.body["error"]["cli_status"] = json!(status);
            reply.body["data"] = data;
            reply
        };
        let resolve = TRANSPORT
            .get()
            .filter(|_| self.config.store_dir.is_absolute())
            .ok_or_else(|| {
                Reply::fail("unavailable", "The machine registry is unavailable.", phase)
            })?;
        let words = resolve(machine).map_err(|status| {
            if status == 6 {
                failure(
                    "not_found",
                    &format!("backmux: error: no remote machine is named {machine}"),
                    status,
                    data.clone(),
                )
            } else {
                failure(
                    "read_failed",
                    &format!("backmux: error: cannot read the command of {machine}"),
                    status,
                    data.clone(),
                )
            }
        })?;
        let spec = find_harness(harness).ok_or_else(|| {
            failure(
                "unknown_harness",
                &format!("Unknown harness {harness}."),
                1,
                data.clone(),
            )
        })?;
        data["harness"] = json!(spec.name);
        data["version"] = json!(deploy::pinned_version(spec.name));
        let deadline = Instant::now() + self.timeout;
        let mut code = "probe_failed";
        let result = deploy::install_with(spec.name, |stage, script| {
            let mut command = deploy::script_command(&words, script)?;
            if let Some(dir) = &self.config.caller_sandbox.cwd {
                command.current_dir(dir);
            }
            let timeout = deadline.saturating_duration_since(Instant::now());
            if timeout.is_zero() {
                code = "timeout";
                return Err("The deployment deadline expired.".into());
            }
            if self.operation.is_some_and(|op| op.cancelled()) {
                code = "cancelled";
                return Err("Installation cancelled.".into());
            }
            let event = if stage == Stage::Install {
                // Loss of the transport cannot establish whether the remote
                // installer has already published the new adapter.
                data["state"] = json!("unknown");
                code = "install_failed";
                "installing"
            } else {
                "probing"
            };
            if let Some(op) = self.operation {
                op.update(json!({"phase":event}));
            }
            // Parse the protocol before masking fields. A mask matching
            // a marker must never change the decision to install.
            let runner = Runner {
                timeout,
                masker: None,
                ..*self
            };
            let output = runner.transport(command, None).map_err(|e| {
                if self.operation.is_some_and(|op| op.cancelled()) {
                    code = "cancelled";
                } else if Instant::now() >= deadline {
                    code = "timeout";
                }
                e.to_string()
            })?;
            if output.truncated {
                code = "output_limit";
                return Err("The transport output exceeded 8 MiB.".into());
            }
            if output.code != 0 {
                if self.operation.is_some_and(|op| op.cancelled()) {
                    code = "cancelled";
                    return Err("Installation cancelled.".into());
                }
                return Err(deploy::failure_detail(
                    &output.stdout,
                    &output.stderr,
                    output.code,
                ));
            }
            Ok(output.stdout)
        })
        .map_err(|err| {
            failure(
                code,
                &format!("backmux: error: {machine}: {err}"),
                1,
                data.clone(),
            )
        })?;
        let (state, message) = match result.state {
            DeployState::AlreadyInstalled => {
                ("already_installed", format!("{harness} already installed"))
            }
            DeployState::Installed => ("installed", format!("installed {harness}")),
        };
        let text = format!(
            "{machine}: {message} ({} {}): {}\n",
            result.os, result.arch, result.acp_path
        );
        data["state"] = json!(state);
        data["system"] = json!(mask(&result.os));
        data["arch"] = json!(mask(&result.arch));
        data["acp_path"] = json!(mask(&result.acp_path));
        data["stdout"] = json!(mask(&text));
        data["stderr"] = json!("");
        data["cli_status"] = json!(0);
        Ok(Reply::ok(data))
    }

    pub(super) fn login_result(
        &self,
        machine: &str,
        harness: &str,
        out: Output,
    ) -> Result<Reply, Reply> {
        let mask = |s: &str| self.masker.map_or_else(|| s.to_owned(), |m| m.mask_str(s));
        let exited = out.code >= 0 && out.metadata.as_deref() == Some("login_exit");
        let data = json!({
            "machine":mask(machine),"harness":mask(harness),"cli_status":out.code,
            "exit_code":exited.then_some(out.code),"stdout":out.stdout,"stderr":out.stderr
        });
        if out.code == 0 && exited && !out.truncated {
            return Ok(Reply::ok(data));
        }
        let cancelled = self.operation.is_some_and(|op| op.cancelled());
        let (code, message) = if cancelled {
            let message = if exited {
                format!(
                    "Sign-in cancelled. The login command exited with status {}.",
                    out.code
                )
            } else {
                "Sign-in cancelled. The remote exit status is unknown.".into()
            };
            ("cancelled", message)
        } else if out.truncated {
            ("output_limit", "The sign-in output exceeded 8 MiB.".into())
        } else if exited {
            (
                "login_failed",
                format!("The login command exited with status {}.", out.code),
            )
        } else if out.code == 6 {
            ("not_found", out.stderr)
        } else if !out.stderr.is_empty() {
            ("login_error", out.stderr)
        } else {
            (
                "login_error",
                "The remote login did not report its exit status.".into(),
            )
        };
        let mut reply = Reply::fail(code, &message, "agent.auth");
        reply.body["data"] = data;
        reply.body["error"]["cli_status"] = json!(out.code);
        Err(reply)
    }
}

// The login helper forwards SIGTERM over the shim and collects the remote
// exit. Keep operation.cancel nonblocking while the helper finishes.
pub(super) fn cancel_login(child: Arc<Mutex<Child>>) {
    let Some(pid) = request_stop(&child) else {
        return;
    };
    let helper = child.clone();
    if std::thread::Builder::new()
        .name("login-cancel".into())
        .spawn(move || await_stop(&helper, pid))
        .is_err()
    {
        let _ = child.lock().unwrap().kill();
    }
}

pub(super) fn stop_login(child: &Mutex<Child>) {
    if let Some(pid) = request_stop(child) {
        await_stop(child, pid);
    }
}

fn request_stop(child: &Mutex<Child>) -> Option<u32> {
    let mut helper = child.lock().unwrap();
    if !matches!(helper.try_wait(), Ok(None)) {
        return None;
    }
    // The same lock guards every reap, so the PID still belongs to this helper.
    unsafe {
        libc::kill(helper.id() as libc::pid_t, libc::SIGTERM);
    }
    Some(helper.id())
}

fn await_stop(child: &Mutex<Child>, pid: u32) {
    let ended = crate::acp::pid_wait::wait_for_exit(pid, Duration::from_secs(5), |_| {
        child.lock().unwrap().try_wait()
    });
    if !matches!(ended, Ok(Some(_))) {
        let _ = child.lock().unwrap().kill();
    }
}
