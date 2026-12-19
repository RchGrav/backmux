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
        let mut remote = Self::from_command(cmd)?;
        remote.client.remote = true;
        Ok(remote)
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

/// A long-lived protocol stream uses the remote shim's detached holder.
/// Each invocation has its own spool. The relay retains that ID across
/// transport reconnects and replays only unacknowledged bytes.
pub(crate) fn remote_stream(host: &str, argv: &[String]) -> Result<Command, AcpError> {
    if host.is_empty() || host.starts_with('-') || host.chars().any(char::is_control) {
        return Err(AcpError::Protocol("Invalid remote machine.".into()));
    }
    let id = format!("{:032x}", rand::random::<u128>());
    let mut cmd = Command::new(std::env::current_exe().map_err(|e| AcpError::Io(e.to_string()))?);
    cmd.args(["remote", "relay", "--stream", &id, host, "--"]).args(argv);
    Ok(cmd)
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

/// Use the same saved transport for the harness and remote probes. Each
/// script is a single argument, even when the transport includes options.
fn transport_for(host: &str, saved: Option<&str>) -> Result<Command, AcpError> {
    if host.is_empty() || host.starts_with('-') || host.contains(['\0', '\n', '\r']) {
        return Err(AcpError::Protocol(format!("invalid SSH host '{host}'")));
    }
    if let Some(line) = saved {
        let words = shlex::split(line).filter(|w| !w.is_empty() && !w[0].is_empty())
            .ok_or_else(|| AcpError::Protocol(format!("Invalid transport for {host}. Use backmux remote add {host} -- ssh HOST.")))?;
        let mut cmd = Command::new(&words[0]);
        if Path::new(&words[0]).file_name().is_some_and(|n| n == "ssh") {
            cmd.args(["-T", "-o", "BatchMode=yes"]);
        }
        cmd.args(&words[1..]);
        return Ok(cmd);
    }
    let mut cmd = Command::new("ssh");
    cmd.args(["-T", "-o", "BatchMode=yes", "--", host]);
    Ok(cmd)
}

fn remote_command(host: &str) -> Result<Command, AcpError> {
    let home = super::home::resolve_home_dir().map_err(AcpError::Io)?;
    let settings = match std::fs::read_to_string(crate::settings::settings_path(&home)) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(e) => return Err(AcpError::Io(format!("Cannot read remote settings: {e}"))),
    };
    let saved = crate::settings::setting_in(&settings, &format!("remote.{host}"));
    transport_for(host, saved.as_deref())
}

pub(super) fn remote_directory(host: &str) -> Result<String, AcpError> {
    let output = remote_command(host)?.arg("pwd -P").stdin(Stdio::null()).output()
        .map_err(|e| AcpError::Io(format!("Cannot start the transport for {host}: {e}")))?;
    if output.status.success() {
        let text = String::from_utf8_lossy(&output.stdout);
        if let Some(path) = text.lines().rev().find(|s| s.starts_with('/')) {
            return Ok(path.to_owned());
        }
    }
    Err(AcpError::Io(format!("Cannot determine the working directory on {host}. Check the connection or specify --cwd /path.")))
}

/// Launch the remote command with optional stdin environment handoff.
pub(crate) fn build_ssh_env_command(
    host: &str,
    remote_argv: &[String],
    cwd: Option<&str>,
    env_count: usize,
    harness: Option<&str>,
) -> Result<Command, AcpError> {
    let mut cmd = remote_command(host)?;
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

/// Checks whether `p` is an absolute path (POSIX `/` or platform-native).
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
///   current executable path, falling back to `PATH` lookup for `"backmux"`.
/// - Any other bare name is resolved via `PATH` (or the current directory if
///   it contains a separator).
/// - Returns `None` if no absolute path can be resolved (never guesses a path).
pub fn resolve_local_backmux_bin(configured: Option<&str>) -> Option<String> {
    let trimmed = configured.map(str::trim).filter(|s| !s.is_empty());
    if let Some(p) = trimmed {
        if is_abs_path(p) {
            return Some(p.to_string());
        }
        if p != "backmux" {
            if p.contains('/') || p.contains(std::path::MAIN_SEPARATOR) {
                let cwd = std::env::current_dir().ok()?;
                let joined = cwd.join(p);
                let resolved = std::fs::canonicalize(&joined).unwrap_or(joined);
                return resolved
                    .is_absolute()
                    .then(|| resolved.to_string_lossy().into_owned());
            }
            return find_in_path(p).map(|found| found.to_string_lossy().into_owned());
        }
    }
    current_exe_abs().or_else(|| find_in_path("backmux").map(|p| p.to_string_lossy().into_owned()))
}

fn is_plain_cmd_token(s: &str) -> bool {
    !s.is_empty()
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-' | b'+'))
}

/// Builds a login-safe POSIX command for probing a remote host's `PATH`
/// (including `$HOME/.local/bin` and `/usr/local/bin`) even when the remote
/// login shell is non-POSIX such as `fish` or `csh`.
pub fn build_remote_probe_command(name: &str) -> String {
    let arg = if is_plain_cmd_token(name) {
        name.to_string()
    } else {
        shell_quote(name)
    };
    let inner = format!("PATH=\"$HOME/.local/bin:/usr/local/bin:$PATH\" command -v -- {arg}");
    format!("sh -c {} || sh -lc {}", shell_quote(&inner), shell_quote(&inner))
}

/// Resolves `backmux_bin` to an absolute path on a remote SSH `--host`:
/// - Explicit absolute paths (starting with `/`) are preserved as-is.
/// - Probe through the saved transport or SSH. Check the original PATH
///   before a login shell can replace it.
pub fn resolve_remote_backmux_bin(configured: Option<&str>, host: &str) -> Option<String> {
    let trimmed = configured.map(str::trim).filter(|s| !s.is_empty());
    if let Some(p) = trimmed {
        if p.starts_with('/') {
            return Some(p.to_string());
        }
    }
    let name = trimmed.unwrap_or("backmux");
    if host.is_empty() || host.starts_with('-') || name.contains(['\0', '\n', '\r']) {
        return None;
    }
    let probe_cmd = build_remote_probe_command(name);
    let out = remote_command(host).ok()?
        .arg(probe_cmd)
        .stdin(Stdio::null())
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let stdout = String::from_utf8(out.stdout).ok()?;
    stdout
        .lines()
        .map(str::trim)
        .find(|l| l.starts_with('/'))
        .map(str::to_string)
}

/// Resolves `backmux_bin` to an absolute path for either local execution
/// (`host == None`) or a remote SSH host (`host == Some(h)`).
pub fn resolve_backmux_bin(configured: Option<&str>, host: Option<&str>) -> Option<String> {
    match host {
        Some(h) => resolve_remote_backmux_bin(configured, h),
        None => resolve_local_backmux_bin(configured),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn named_transport_preserves_argument_boundaries() {
        let cmd = transport_for("dev", Some("boat ssh 'box name' --")).unwrap();
        assert_eq!(cmd.get_program(), "boat");
        assert_eq!(cmd.get_args().collect::<Vec<_>>(), ["ssh", "box name", "--"]);
        assert!(transport_for("dev", Some("ssh 'broken")).is_err());
        let ssh = transport_for("dev", Some("ssh -p 2222 user@machine")).unwrap();
        assert_eq!(ssh.get_args().collect::<Vec<_>>(),
                   ["-T", "-o", "BatchMode=yes", "-p", "2222", "user@machine"]);
    }

    #[test]
    fn resolves_local_and_remote_backmux_bin_without_guessing() {
        let from_none = resolve_local_backmux_bin(None).unwrap();
        let from_bare = resolve_local_backmux_bin(Some("backmux")).unwrap();
        assert!(Path::new(&from_none).is_absolute());
        assert_eq!(from_none, from_bare);

        let explicit = "/opt/custom/bin/backmux";
        assert_eq!(resolve_local_backmux_bin(Some(explicit)).as_deref(), Some(explicit));
        assert_eq!(
            resolve_backmux_bin(Some(explicit), Some("devbox")).as_deref(),
            Some(explicit)
        );

        assert_eq!(resolve_local_backmux_bin(Some("nonexistent_backmux_bin_xyz_999")), None);
        assert_eq!(resolve_backmux_bin(None, Some("-invalid-host")), None);

        let sh_path = resolve_local_backmux_bin(Some("sh")).unwrap();
        assert!(Path::new(&sh_path).is_absolute());

        assert_eq!(
            build_remote_probe_command("backmux"),
            "sh -c 'PATH=\"$HOME/.local/bin:/usr/local/bin:$PATH\" command -v -- backmux' || sh -lc 'PATH=\"$HOME/.local/bin:/usr/local/bin:$PATH\" command -v -- backmux'"
        );
    }
}
