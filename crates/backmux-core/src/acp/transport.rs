//! Child-process and SSH stdio transport for ACP agents (`AcpChildClient`).

use std::io::BufReader;
#[cfg(unix)]
use std::os::unix::io::AsRawFd;
use std::path::{Path, PathBuf};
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

/// Fallback absolute path for `backmux` on a remote `--host` when `backmux_bin`
/// is not an absolute path and remote `command -v` probing does not succeed.
pub const DEFAULT_REMOTE_BACKMUX_BIN: &str = "/usr/local/bin/backmux";

fn is_abs_path(p: &str) -> bool {
    p.starts_with('/') || Path::new(p).is_absolute()
}

fn is_executable_file(path: &Path) -> bool {
    let Ok(meta) = std::fs::metadata(path) else {
        return false;
    };
    if !meta.is_file() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        meta.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    {
        true
    }
}

fn find_in_path(name: &str) -> Option<PathBuf> {
    let path_var = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&path_var) {
        let candidate = dir.join(name);
        if is_executable_file(&candidate) {
            return Some(std::fs::canonicalize(&candidate).unwrap_or(candidate));
        }
    }
    None
}

fn current_exe_abs() -> Option<String> {
    let exe = std::env::current_exe().ok()?;
    let resolved = std::fs::canonicalize(&exe).unwrap_or(exe);
    if resolved.is_absolute() {
        Some(resolved.to_string_lossy().into_owned())
    } else {
        None
    }
}

/// Resolves the local `backmux` executable to an absolute path for ACP v2
/// `mcpServers` stdio entries:
/// - Explicit absolute paths are preserved as-is.
/// - `None`, empty string, or bare `"backmux"` resolves to the canonicalized
///   current executable path (falling back to `PATH` lookup, then
///   `DEFAULT_REMOTE_BACKMUX_BIN`).
/// - Any other bare name is resolved via `PATH` (or the current directory if
///   it contains a separator), falling back to the current executable path.
pub fn resolve_local_backmux_bin(configured: Option<&str>) -> String {
    let trimmed = configured.map(str::trim).filter(|s| !s.is_empty());
    if let Some(p) = trimmed {
        if is_abs_path(p) {
            return p.to_string();
        }
        if p != "backmux" {
            if p.contains('/') || p.contains(std::path::MAIN_SEPARATOR) {
                if let Ok(cwd) = std::env::current_dir() {
                    let joined = cwd.join(p);
                    let resolved = std::fs::canonicalize(&joined).unwrap_or(joined);
                    if resolved.is_absolute() {
                        return resolved.to_string_lossy().into_owned();
                    }
                }
            } else if let Some(found) = find_in_path(p) {
                return found.to_string_lossy().into_owned();
            }
        }
    }
    current_exe_abs()
        .or_else(|| find_in_path("backmux").map(|p| p.to_string_lossy().into_owned()))
        .unwrap_or_else(|| DEFAULT_REMOTE_BACKMUX_BIN.to_string())
}

/// Resolves `backmux_bin` to an absolute path on a remote SSH `--host`:
/// - Explicit absolute paths (starting with `/`) are preserved as-is.
/// - Otherwise probes the remote host with
///   `ssh -T -o BatchMode=yes -- <host> "command -v <name>"` and uses the
///   returned absolute path when available.
/// - Falls back to `DEFAULT_REMOTE_BACKMUX_BIN` (`/usr/local/bin/backmux`) if
///   the probe fails or does not return an absolute path.
pub fn resolve_remote_backmux_bin(configured: Option<&str>, host: &str) -> String {
    let trimmed = configured.map(str::trim).filter(|s| !s.is_empty());
    if let Some(p) = trimmed {
        if p.starts_with('/') {
            return p.to_string();
        }
    }
    let name = trimmed.unwrap_or("backmux");
    if !host.is_empty() && !host.starts_with('-') && !name.contains(['\0', '\n', '\r']) {
        let probe_cmd = format!("command -v {}", shell_quote(name));
        if let Ok(out) = Command::new("ssh")
            .args(["-T", "-o", "BatchMode=yes", "--", host, &probe_cmd])
            .stdin(Stdio::null())
            .output()
        {
            if out.status.success() {
                if let Ok(stdout) = String::from_utf8(out.stdout) {
                    if let Some(line) = stdout.lines().map(str::trim).find(|l| l.starts_with('/')) {
                        return line.to_string();
                    }
                }
            }
        }
    }
    DEFAULT_REMOTE_BACKMUX_BIN.to_string()
}

/// Resolves `backmux_bin` to an absolute path for either local execution
/// (`host == None`) or a remote SSH host (`host == Some(h)`).
pub fn resolve_backmux_bin(configured: Option<&str>, host: Option<&str>) -> String {
    match host {
        Some(h) => resolve_remote_backmux_bin(configured, h),
        None => resolve_local_backmux_bin(configured),
    }
}
