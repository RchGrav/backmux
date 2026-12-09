//! Child-process and SSH stdio transport for ACP agents (`AcpChildClient`).

use std::io::BufReader;
#[cfg(unix)]
use std::os::unix::io::AsRawFd;
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};

use crate::acp::client::{AcpClient, AcpError};

/// Owned child-process ACP client (local or remote over SSH).
pub struct AcpChildClient {
    child: Child,
    pub client: AcpClient<BufReader<ChildStdout>, ChildStdin>,
}

impl AcpChildClient {
    pub fn spawn_local(
        program: &str,
        args: &[String],
        cwd: Option<&str>,
        env: &[(String, String)],
    ) -> Result<Self, AcpError> {
        let mut cmd = Command::new(program);
        cmd.args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit());
        if let Some(dir) = cwd {
            cmd.current_dir(dir);
        }
        for (k, v) in env {
            cmd.env(k, v);
        }
        Self::from_command(cmd)
    }

    pub fn spawn_ssh(
        host: &str,
        remote_argv: &[String],
        cwd: Option<&str>,
    ) -> Result<Self, AcpError> {
        let mut cmd = build_ssh_command(host, remote_argv, cwd)?;
        cmd.stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit());
        Self::from_command(cmd)
    }

    fn from_command(mut cmd: Command) -> Result<Self, AcpError> {
        let mut child = cmd
            .spawn()
            .map_err(|e| AcpError::Io(format!("failed to spawn ACP agent: {e}")))?;
        let stdin = child
            .stdin
            .take()
            .ok_or_else(|| AcpError::Io("child stdin unavailable".to_string()))?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| AcpError::Io("child stdout unavailable".to_string()))?;
        #[cfg(unix)]
        let stdout_fd = stdout.as_raw_fd();
        let mut client = AcpClient::new(BufReader::new(stdout), stdin);
        #[cfg(unix)]
        client.set_read_fd(stdout_fd);
        Ok(Self { child, client })
    }
}

impl Drop for AcpChildClient {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// Builds a safe `ssh -T -- <host> <remote_cmd>` command, rejecting hosts that
/// start with `-` to prevent SSH option injection.
pub(crate) fn build_ssh_command(
    host: &str,
    remote_argv: &[String],
    cwd: Option<&str>,
) -> Result<Command, AcpError> {
    build_ssh_env_command(host, remote_argv, cwd, 0, None)
}

/// Builds a remote POSIX shell script that optionally reads `env_count`
/// `KEY=VAL` lines from stdin and exports them before `exec`ing `remote_argv`,
/// so secret values are never placed on the remote command line or in `argv`.
/// When `harness` is `Some(name)`, prefers the deployed user-space wrapper at
/// `$HOME/.cache/backmux/agents/<name>/acp-run` if executable, falling back to
/// `remote_argv`.
pub(crate) fn build_remote_env_script(
    remote_argv: &[String],
    cwd: Option<&str>,
    env_count: usize,
    harness: Option<&str>,
) -> String {
    let mut script = String::new();
    if env_count > 0 {
        script.push_str(&format!(
            "i=0; while [ \"$i\" -lt {env_count} ]; do IFS= read -r _bm_kv || exit 1; \
             _bm_k=${{_bm_kv%%=*}}; _bm_v=${{_bm_kv#*=}}; export \"$_bm_k=$_bm_v\"; \
             i=$((i+1)); done; "
        ));
    }
    if let Some(dir) = cwd {
        script.push_str(&format!("cd {} && ", shell_quote(dir)));
    }
    let quoted: Vec<String> = remote_argv.iter().map(|a| shell_quote(a)).collect();
    let fallback = quoted.join(" ");
    if let Some(name) = harness {
        let safe_name = name.to_ascii_lowercase();
        script.push_str(&format!(
            "if [ -x \"$HOME/.cache/backmux/agents/{safe_name}/acp-run\" ]; then \
             exec \"$HOME/.cache/backmux/agents/{safe_name}/acp-run\"; \
             else exec {fallback}; fi"
        ));
    } else {
        if env_count > 0 {
            script.push_str("exec ");
        }
        script.push_str(&fallback);
    }
    script
}

/// Builds `ssh -T -- <host> <script>` with optional stdin env handoff.
pub(crate) fn build_ssh_env_command(
    host: &str,
    remote_argv: &[String],
    cwd: Option<&str>,
    env_count: usize,
    harness: Option<&str>,
) -> Result<Command, AcpError> {
    if host.is_empty() || host.starts_with('-') {
        return Err(AcpError::Protocol(format!(
            "invalid SSH host '{host}': must be non-empty and must not start with '-'"
        )));
    }
    let mut cmd = Command::new("ssh");
    cmd.arg("-T").arg("--").arg(host);
    cmd.arg(build_remote_env_script(remote_argv, cwd, env_count, harness));
    Ok(cmd)
}

pub(crate) fn shell_quote(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('\'');
    for ch in s.chars() {
        if ch == '\'' {
            out.push_str("'\\''");
        } else {
            out.push(ch);
        }
    }
    out.push('\'');
    out
}
