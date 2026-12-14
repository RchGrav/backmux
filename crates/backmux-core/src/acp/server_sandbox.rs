//! Sandboxed harness child spawning for `run_acp_server`.
//!
//! Spawns a local ACP harness inside Backmux's C sandbox when enabled by the
//! launch flags or policy. If the sandbox cannot start (e.g., restricted user
//! namespaces, AppArmor, root refusal), `SandboxSpawnFn` returns
//! `SandboxSpawnError::Unavailable` and `spawn_agent_process()` fails closed
//! with an error instead of falling back to unsandboxed execution.

use std::fs::File;
use std::io::{self, Read, Write};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::Arc;
use std::time::Duration;

use crate::acp::agent_writer::AgentStdinWrite;

use crate::acp::broker::{validate_remote_env, write_remote_env_preamble};
use crate::acp::client::AcpError;
use crate::acp::harnesses::find_harness;
use crate::acp::pid_wait::{wait_child_status, wait_pid_status};
use crate::acp::policy::BrokerPolicy;
use crate::acp::server_spawn::AcpServerConfig;
use crate::acp::transport::build_ssh_env_command;

/// Live child spawned inside Backmux's sandbox via the C helper callback.
pub struct SandboxChild {
    pub pid: i32,
    pub stdin: File,
    pub stdout: File,
    pub stderr: File,
    /// Host-side sandbox proxy lifetime fd; kept open until the child exits.
    pub life_fd: Option<File>,
}

/// Failure modes returned by a `SandboxSpawnFn`.
#[derive(Debug, Clone)]
pub enum SandboxSpawnError {
    /// Sandbox could not start (userns/AppArmor/root/etc.); `spawn_agent_process`
    /// fails closed and refuses to start unsandboxed.
    Unavailable(String),
    /// Non-sandbox fatal failure (e.g., missing binary).
    Fatal(String),
}

/// Callback that spawns an ACP harness child inside Backmux's sandbox.
pub type SandboxSpawnFn = Arc<
    dyn Fn(
            &str,                // broker id
            Option<&str>,        // cwd
            Option<&str>,        // policy name
            Option<&str>,        // host MCP bridge dir to mount at /tmp/.backmux-mcp
            &[String],           // argv
            &[(String, String)], // env pairs
        ) -> Result<SandboxChild, SandboxSpawnError>
        + Send
        + Sync,
>;

pub(crate) enum AgentProcess {
    Std(Child),
    Sandboxed {
        pid: i32,
        _life_fd: Option<File>,
    },
}

impl AgentProcess {
    #[cfg(unix)]
    pub(crate) fn terminate(&self) {
        let pid = match self {
            Self::Std(child) => child.id() as libc::pid_t,
            Self::Sandboxed { pid, .. } => *pid as libc::pid_t,
        };
        if pid > 0 {
            unsafe {
                libc::kill(pid, libc::SIGTERM);
            }
        }
    }

    #[cfg(not(unix))]
    pub(crate) fn terminate(&self) {}

    pub(crate) fn wait_status(&mut self, timeout: Duration) -> (Option<i32>, Option<i32>) {
        match self {
            Self::Std(child) => wait_child_status(child, timeout),
            Self::Sandboxed { pid, _life_fd } => {
                let res = wait_pid_status(*pid, timeout);
                // Close proxy lifetime pipe once the sandboxed child has been reaped.
                *_life_fd = None;
                res
            }
        }
    }
}

pub(crate) enum AgentStdin {
    Pipe(ChildStdin),
    File(File),
}

impl Write for AgentStdin {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        match self {
            Self::Pipe(p) => p.write(buf),
            Self::File(f) => f.write(buf),
        }
    }

    fn flush(&mut self) -> io::Result<()> {
        match self {
            Self::Pipe(p) => p.flush(),
            Self::File(f) => f.flush(),
        }
    }
}

impl AgentStdinWrite for AgentStdin {
    fn raw_fd(&self) -> Option<libc::c_int> {
        match self {
            Self::Pipe(p) => p.raw_fd(),
            Self::File(f) => f.raw_fd(),
        }
    }
}

pub(crate) struct SpawnedAgent {
    pub process: AgentProcess,
    pub stdin: AgentStdin,
    pub stdout: Box<dyn Read + Send>,
    pub stderr: Box<dyn Read + Send>,
    pub sandboxed: bool,
    pub effective_policy: BrokerPolicy,
}

pub(crate) fn want_local_sandbox(config: &AcpServerConfig) -> bool {
    let policy_sandbox = match &config.policy {
        BrokerPolicy::Named(spec) => spec.sandbox,
        _ => None,
    };
    crate::acp::policy::policy_wants_local_sandbox(
        config.host.is_some(),
        config.sandbox,
        policy_sandbox,
    )
}

/// Delivers a startup refusal cleanly to any client already queued on
/// `listener`, shuts down the write half, and drains pending client input for
/// a short bounded window so closing the socket never sends `ECONNRESET`.
pub(crate) fn reject_pending_clients(
    listener: &std::os::unix::net::UnixListener,
    error: &AcpError,
) {
    use std::io::{Read, Write};
    use std::net::Shutdown;
    let (code, message) = error.startup_error();
    let _ = listener.set_nonblocking(true);
    for _ in 0..16 {
        let Ok((mut stream, _)) = listener.accept() else {
            break;
        };
        let _ = stream.set_nonblocking(false);
        let _ = stream.set_read_timeout(Some(Duration::from_millis(150)));
        let _ = stream.set_write_timeout(Some(Duration::from_millis(150)));
        let mut req_buf = [0u8; 4096];
        let mut req_id = serde_json::json!(1);
        if let Ok(n) = stream.read(&mut req_buf) {
            if let Ok(text) = std::str::from_utf8(&req_buf[..n]) {
                if let Some(first) = text.lines().next() {
                    if let Ok(val) = serde_json::from_str::<serde_json::Value>(first) {
                        if let Some(id) = val.get("id") {
                            req_id = id.clone();
                        }
                    }
                }
            }
        }
        let line = serde_json::json!({
            "jsonrpc": "2.0",
            "id": req_id,
            "error": { "code": code, "message": message }
        })
        .to_string();
        let _ = stream.write_all(line.as_bytes());
        let _ = stream.write_all(b"\n");
        let _ = stream.flush();
        let _ = stream.shutdown(Shutdown::Write);
        let deadline = std::time::Instant::now() + Duration::from_millis(150);
        let mut sink = [0u8; 1024];
        while std::time::Instant::now() < deadline {
            match stream.read(&mut sink) {
                Ok(0) | Err(_) => break,
                Ok(_) => {}
            }
        }
    }
}

/// Spawns the ACP harness child (sandboxed when enabled; refuses on sandbox
/// unavailability rather than falling back to unsandboxed execution).
pub(crate) fn spawn_agent_process(
    config: &AcpServerConfig,
    argv: &[String],
    env_pairs: &[(String, String)],
    mcp_bridge_dir: Option<&str>,
) -> Result<SpawnedAgent, AcpError> {
    let effective_policy = config.policy.clone();

    if want_local_sandbox(config) {
        if let Some(spawner) = &config.sandbox_spawn {
            let pol_name = config.sandbox_policy_name.as_deref().or(match &config.policy {
                BrokerPolicy::Named(spec) => Some(spec.name.as_str()),
                _ => None,
            });
            match spawner(
                &config.id,
                config.cwd.as_deref(),
                pol_name,
                mcp_bridge_dir,
                argv,
                env_pairs,
            ) {
                Ok(child) => {
                    return Ok(SpawnedAgent {
                        process: AgentProcess::Sandboxed {
                            pid: child.pid,
                            _life_fd: child.life_fd,
                        },
                        stdin: AgentStdin::File(child.stdin),
                        stdout: Box::new(child.stdout),
                        stderr: Box::new(child.stderr),
                        sandboxed: true,
                        effective_policy,
                    });
                }
                Err(SandboxSpawnError::Unavailable(reason)) => {
                    let clean_reason = reason.lines().next().unwrap_or("sandbox unavailable").trim();
                    return Err(AcpError::Protocol(format!(
                        "sandbox could not start ({clean_reason})"
                    )));
                }
                Err(SandboxSpawnError::Fatal(reason)) => {
                    return Err(AcpError::Io(reason));
                }
            }
        }
    }

    let mut cmd = if let Some(host) = &config.host {
        validate_remote_env(env_pairs)?;
        let remote_harness = if config.command.is_empty() {
            config
                .harness
                .as_deref()
                .map(|h| find_harness(h).map_or(h, |s| s.name))
        } else {
            None
        };
        build_ssh_env_command(
            host,
            argv,
            config.cwd.as_deref(),
            env_pairs.len(),
            remote_harness,
        )?
    } else {
        let mut local = Command::new(&argv[0]);
        local.args(&argv[1..]);
        if let Some(dir) = &config.cwd {
            local.current_dir(dir);
        }
        for (k, v) in env_pairs {
            local.env(k, v);
        }
        local
    };

    let mut child = cmd
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| AcpError::Io(format!("failed to spawn ACP target: {e}")))?;

    let mut agent_stdin = child
        .stdin
        .take()
        .ok_or_else(|| AcpError::Io("agent stdin unavailable".to_string()))?;
    if config.host.is_some() && !env_pairs.is_empty() {
        write_remote_env_preamble(&mut agent_stdin, env_pairs)?;
    }
    let agent_stdout = child
        .stdout
        .take()
        .ok_or_else(|| AcpError::Io("agent stdout unavailable".to_string()))?;
    let agent_stderr = child
        .stderr
        .take()
        .ok_or_else(|| AcpError::Io("agent stderr unavailable".to_string()))?;

    Ok(SpawnedAgent {
        process: AgentProcess::Std(child),
        stdin: AgentStdin::Pipe(agent_stdin),
        stdout: Box::new(agent_stdout),
        stderr: Box::new(agent_stderr),
        sandboxed: false,
        effective_policy,
    })
}

#[cfg(test)]
#[test]
fn queued_clients_receive_the_original_startup_error() {
    use std::os::unix::net::{UnixListener, UnixStream};
    let tmp = tempfile::tempdir().unwrap();
    let socket = tmp.path().join("broker");
    let listener = UnixListener::bind(&socket).unwrap();
    for (err, expected) in [
        (AcpError::Protocol("Cannot open the gateway.".into()), -32603),
        (AcpError::Rpc {code: -32000, message: "Authentication required".into()}, -32000),
    ] {
        let mut client = UnixStream::connect(&socket).unwrap();
        client.write_all(b"{\"id\":42}\n").unwrap();
        client.shutdown(std::net::Shutdown::Write).unwrap();
        reject_pending_clients(&listener, &err);
        let reply: serde_json::Value = serde_json::from_reader(client).unwrap();
        assert_eq!(reply["id"], 42);
        assert_eq!(reply["error"]["code"], expected);
    }
}
