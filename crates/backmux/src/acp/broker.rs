//! ACP stdio broker (`backmux acp`).
//!
//! Accepts an external ACP client on stdio (Zed, VS Code, or another agent),
//! routes to a local harness, explicit command, or `--host <name> [--cwd <dir>]`,
//! auto-injects `backmux mcp --session <id>` into `session/new` and `session/load`,
//! and masks all secret values in forwarded agent output.

use std::io::{self, BufRead, BufReader, Read, Write};
#[cfg(unix)]
use std::os::unix::process::ExitStatusExt;
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use serde_json::Value;

use crate::acp::client::AcpError;
use crate::acp::harnesses::find_harness;
use crate::acp::operator::{format_operator_location, is_operator_role, rewrite_stdio_client_line, validate_role};
use crate::acp::protocol::{JsonRpcId, JsonRpcResponse};
use crate::acp::transport::build_ssh_env_command;
pub use crate::acp::transport::{
    build_remote_probe_command, resolve_backmux_bin, resolve_local_backmux_bin,
    resolve_remote_backmux_bin,
};
use crate::vault::mask::{mask_json_value, MaskStream, SecretMasker};
use crate::vault::Vault;
use crate::{read_bounded_line_recovering, BoundedLine, MAX_LINE_BYTES};

/// Configuration for running the ACP stdio broker.
#[derive(Debug, Clone, Default)]
pub struct AcpBrokerConfig {
    /// Optional path to the `backmux` executable for injected `mcpServers`.
    /// When `None` or non-absolute, resolves to the current executable locally
    /// or to a remote absolute path on `--host`.
    pub backmux_bin: Option<String>,
    pub backmux_session_id: Option<String>,
    /// Optional remote SSH host (`--host <name>`).
    pub host: Option<String>,
    /// Optional working directory (`--cwd <dir>`).
    pub cwd: Option<String>,
    /// Optional harness name (`claude`, `codex`, `opencode`, `agy`, `gemini`).
    pub harness: Option<String>,
    /// Optional agent role (`operator`).
    pub role: Option<String>,
    /// Explicit command argv (`-- <cmd> [args...]`); takes precedence over `harness`.
    pub command: Vec<String>,
}

/// Transforms a client-to-agent JSON-RPC line, injecting the Backmux MCP
/// server entry on `session/new` and `session/load`.
pub fn rewrite_client_line(
    line: &str,
    backmux_bin: Option<&str>,
    session_id: Option<&str>,
) -> String {
    let mut pending = false;
    rewrite_stdio_client_line(line, backmux_bin, session_id, None, "", &mut pending, &mut Default::default())
}

/// Masks all secret values in an agent-to-client line. Parses JSON-RPC lines
/// and masks string values/keys structurally to preserve valid JSON; falls back
/// to raw string masking only when the line is not valid JSON.
pub fn mask_agent_line(line: &str, masker: &SecretMasker) -> String {
    if let Ok(mut val) = serde_json::from_str::<Value>(line) {
        mask_json_value(&mut val, masker);
        if let Ok(out) = serde_json::to_string(&val) {
            return out;
        }
    }
    masker.mask_str(line)
}

fn write_response<W: Write>(out: &Mutex<W>, line: &str) -> Result<(), AcpError> {
    let mut out = out.lock().unwrap_or_else(|e| e.into_inner());
    writeln!(out, "{line}").and_then(|_| out.flush()).map_err(|e| AcpError::Io(e.to_string()))
}

/// Runs the bidirectional JSON-RPC line proxy over arbitrary streams.
#[allow(clippy::too_many_arguments)]
pub fn run_proxy_streams_ex<CR, CW, AR, AW>(
    client_in: CR,
    client_out: CW,
    agent_in: AR,
    mut agent_out: AW,
    backmux_bin: Option<String>,
    session_id: Option<String>,
    role: Option<String>,
    location: String,
    remote: bool,
    masker: Arc<SecretMasker>,
) -> Result<(), AcpError>
where
    CR: BufRead + Send + 'static,
    CW: Write + Send + 'static,
    AR: BufRead + Send + 'static,
    AW: Write + Send + 'static,
{
    let client_out = Arc::new(Mutex::new(client_out));
    let negotiation = Arc::new(Mutex::new(super::system_prompt::Negotiation::default()));
    negotiation.lock().unwrap_or_else(|e| e.into_inner()).remote = remote;
    let requests = Arc::clone(&negotiation);
    let client_out_c2a = Arc::clone(&client_out);
    let c2a = thread::spawn(move || -> Result<(), AcpError> {
        let mut reader = client_in;
        let mut primer_pending = is_operator_role(role.as_deref());
        loop {
            let line = match read_bounded_line_recovering(&mut reader, MAX_LINE_BYTES)
                .map_err(|e| AcpError::Io(e.to_string()))?
            {
                BoundedLine::Eof => break,
                BoundedLine::Oversized | BoundedLine::InvalidUtf8 => {
                    let resp = JsonRpcResponse::err(
                        JsonRpcId::Null,
                        -32700,
                        "parse error: oversized or invalid UTF-8 JSON-RPC line",
                    );
                    if let Ok(s) = serde_json::to_string(&resp) {
                        let mut out = client_out_c2a.lock().unwrap_or_else(|e| e.into_inner());
                        let _ = out.write_all(s.as_bytes()).and_then(|_| out.write_all(b"\n")).and_then(|_| out.flush());
                    }
                    continue;
                }
                BoundedLine::Line(s) => s,
            };
            let rewritten = rewrite_stdio_client_line(
                &line,
                backmux_bin.as_deref(),
                session_id.as_deref(),
                role.as_deref(),
                &location,
                &mut primer_pending,
                &mut requests.lock().unwrap_or_else(|e| e.into_inner()),
            );
            agent_out
                .write_all(rewritten.as_bytes())
                .and_then(|_| agent_out.write_all(b"\n"))
                .and_then(|_| agent_out.flush())
                .map_err(|e| AcpError::Io(e.to_string()))?;
        }
        Ok(())
    });

    let a2c = thread::spawn(move || -> Result<(), AcpError> {
        let mut reader = agent_in;
        let mut output = super::masking::Output::new(masker);
        loop {
            let line = match read_bounded_line_recovering(&mut reader, MAX_LINE_BYTES)
                .map_err(|e| AcpError::Io(e.to_string()))?
            {
                BoundedLine::Eof => break,
                BoundedLine::Oversized | BoundedLine::InvalidUtf8 => continue,
                BoundedLine::Line(s) => s,
            };
            let trimmed = line.trim_end_matches(['\r', '\n']);
            negotiation.lock().unwrap_or_else(|e| e.into_inner()).response(trimmed);
            for line in output.lines(trimmed) {
                write_response(&client_out, &line)?;
            }
        }
        for tail in output.finish() {
            write_response(&client_out, &tail.to_string())?;
        }
        Ok(())
    });

    // Wait on agent-to-client first so exiting agents terminate the broker
    // promptly instead of blocking forever on client stdin.
    let r2 = a2c
        .join()
        .map_err(|_| AcpError::Protocol("agent-to-client proxy thread panicked".to_string()))?;
    if c2a.is_finished() {
        let r1 = c2a
            .join()
            .map_err(|_| AcpError::Protocol("client-to-agent proxy thread panicked".to_string()))?;
        r2.and(r1)
    } else {
        r2
    }
}

/// Resolves the command and environment from `config` and `vault`, spawns the
/// target ACP agent (locally or via SSH), proxies stdin/stdout/stderr, and
/// returns the child's exit status (or `128 + sig` when signaled).
pub fn run_stdio_broker(config: &AcpBrokerConfig, vault: Option<&Vault>) -> Result<i32, AcpError> {
    validate_role(config.role.as_deref())?;
    let (argv, mut env_pairs) = resolve_target(config, vault)?;
    if let Some(role) = config.role.as_deref().filter(|s| !s.is_empty()) { env_pairs.push(("BACKMUX_ROLE".to_string(), role.to_string())); }
    let masker = match vault {
        Some(v) => Arc::new(
            v.masker()
                .map_err(|e| AcpError::Protocol(e.to_string()))?,
        ),
        None => Arc::new(
            SecretMasker::from_pairs(std::iter::empty::<(&str, &str)>())
                .map_err(|e| AcpError::Protocol(e.to_string()))?,
        ),
    };

    let _cline_settings = super::cline::configure(config, &mut env_pairs);
    let mut cmd = if let Some(host) = &config.host {
        validate_remote_env(&env_pairs)?;
        let remote_harness = if config.command.is_empty() {
            config.harness.as_deref().map(|h| find_harness(h).map_or(h, |s| s.name))
        } else {
            None
        };
        build_ssh_env_command(
            host,
            &argv,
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
        for (k, v) in &env_pairs {
            local.env(k, v);
        }
        if config.backmux_session_id.is_some() {
            super::codex::configure(&mut local, config.harness.as_deref());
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
        write_remote_env_preamble(&mut agent_stdin, &env_pairs)?;
    }
    let agent_stdout = child
        .stdout
        .take()
        .ok_or_else(|| AcpError::Io("agent stdout unavailable".to_string()))?;
    let agent_stderr = child
        .stderr
        .take()
        .ok_or_else(|| AcpError::Io("agent stderr unavailable".to_string()))?;

    let stderr_masker = Arc::clone(&masker);
    let stderr_thread = thread::spawn(move || {
        let mut reader = agent_stderr;
        let mut stream = MaskStream::new(stderr_masker);
        let mut err_out = io::stderr();
        let mut buf = [0u8; 8192];
        while let Ok(n) = reader.read(&mut buf) {
            if n == 0 {
                break;
            }
            let masked = stream.push(&buf[..n]);
            if !masked.is_empty() {
                let _ = err_out.write_all(&masked);
                let _ = err_out.flush();
            }
        }
        let tail = stream.finish();
        if !tail.is_empty() {
            let _ = err_out.write_all(&tail);
            let _ = err_out.flush();
        }
    });

    let resolved_backmux_bin = if config.backmux_session_id.is_some() {
        let resolved = resolve_backmux_bin(config.backmux_bin.as_deref(), config.host.as_deref());
        if resolved.is_none() {
            if let Some(host) = &config.host {
                eprintln!(
                    "backmux: warning: backmux was not found on {host}; the agent gets no Backmux MCP tools there"
                );
            } else {
                eprintln!(
                    "backmux: warning: backmux executable path could not be resolved; the agent gets no Backmux MCP tools"
                );
            }
        }
        resolved
    } else {
        None
    };

    let eff_cwd = config.cwd.clone().or_else(|| std::env::current_dir().ok().map(|p| p.to_string_lossy().into_owned()));
    let location = format_operator_location(config.host.as_deref(), if config.host.is_some() { config.cwd.as_deref() } else { eff_cwd.as_deref() });
    let res = run_proxy_streams_ex(
        BufReader::new(io::stdin()),
        io::stdout(),
        BufReader::new(agent_stdout),
        agent_stdin,
        resolved_backmux_bin,
        config.backmux_session_id.clone(),
        config.role.clone(),
        location,
        config.host.is_some(),
        masker,
    );

    let exit_code = wait_or_kill_child(&mut child, Duration::from_secs(2));
    let _ = stderr_thread.join();
    res?;
    exit_code
}

pub(crate) fn validate_remote_env(env_pairs: &[(String, String)]) -> Result<(), AcpError> {
    for (k, v) in env_pairs {
        let mut bytes = k.bytes();
        let valid_key = bytes
            .next()
            .is_some_and(|b| b.is_ascii_alphabetic() || b == b'_')
            && bytes.all(|b| b.is_ascii_alphanumeric() || b == b'_');
        if !valid_key {
            return Err(AcpError::Protocol(format!(
                "invalid remote environment variable name: '{k}'"
            )));
        }
        if v.bytes().any(|b| matches!(b, b'\n' | b'\r' | b'\0')) {
            return Err(AcpError::Protocol(format!(
                "remote environment variable '{k}' contains forbidden newline or NUL byte"
            )));
        }
    }
    Ok(())
}

pub(crate) fn write_remote_env_preamble<W: Write>(
    writer: &mut W,
    env_pairs: &[(String, String)],
) -> Result<(), AcpError> {
    for (k, v) in env_pairs {
        writer
            .write_all(k.as_bytes())
            .and_then(|_| writer.write_all(b"="))
            .and_then(|_| writer.write_all(v.as_bytes()))
            .and_then(|_| writer.write_all(b"\n"))
            .map_err(|e| AcpError::Io(format!("failed to send remote env over stdin: {e}")))?;
    }
    writer
        .flush()
        .map_err(|e| AcpError::Io(format!("failed to flush remote env over stdin: {e}")))
}

fn exit_status_code(status: std::process::ExitStatus) -> i32 {
    if let Some(code) = status.code() {
        return code;
    }
    #[cfg(unix)]
    if let Some(sig) = status.signal() {
        return 128 + sig;
    }
    1
}

pub(crate) fn wait_or_kill_child(child: &mut Child, timeout: Duration) -> Result<i32, AcpError> {
    match crate::acp::pid_wait::wait_child_exit(child, timeout) {
        Ok(Some(st)) => Ok(exit_status_code(st)),
        Ok(None) => {
            let _ = child.kill();
            match child.wait() {
                Ok(st) => Ok(exit_status_code(st)),
                Err(_) => Ok(128 + 9),
            }
        }
        Err(e) => Err(AcpError::Io(format!("failed to wait on ACP target: {e}"))),
    }
}

type ResolvedTarget = (Vec<String>, Vec<(String, String)>);

pub(crate) fn resolve_target(
    config: &AcpBrokerConfig,
    vault: Option<&Vault>,
) -> Result<ResolvedTarget, AcpError> {
    if !config.command.is_empty() {
        let env_pairs = config
            .harness
            .as_deref()
            .and_then(find_harness)
            .map(|h| h.resolve_env(vault))
            .unwrap_or_default();
        return Ok((config.command.clone(), env_pairs));
    }
    if let Some(name) = &config.harness {
        let path_var = std::env::var("PATH").unwrap_or_default();
        if config.host.is_none() {
            if let Ok(home) = crate::acp::registry::resolve_home_dir() {
                if let Some((argv, mut env)) =
                    crate::acp::registry::resolve_installed_agent(name, &path_var, &home)
                {
                    if let Some(spec) = find_harness(name) {
                        env.extend(spec.resolve_env(vault));
                    }
                    return Ok((argv, env));
                }
                if find_harness(name).is_none() {
                    let cached = crate::acp::registry::load_registry_cached_only(&home);
                    if cached.agents.iter().any(|a| a.id.eq_ignore_ascii_case(name)) {
                        return Err(AcpError::Protocol(format!(
                            "ACP adapter '{name}' is not installed; install it via /agent in backmux interface"
                        )));
                    }
                    return Err(AcpError::Protocol(format!("unknown ACP harness: {name}")));
                }
            }
        }
        let spec = find_harness(name)
            .ok_or_else(|| AcpError::Protocol(format!("unknown ACP harness: {name}")))?;
        let argv = spec.argv();
        if config.host.is_none()
            && argv
                .first()
                .is_none_or(|c| crate::acp::registry::find_on_path(&path_var, c).is_none())
        {
            return Err(AcpError::Protocol(format!(
                "ACP adapter for '{}' is not installed on PATH; install it via /agent in backmux interface or pass -- <command>",
                spec.name
            )));
        }
        return Ok((argv, spec.resolve_env(vault)));
    }
    Err(AcpError::Protocol(
        "ACP broker requires either a harness name or an explicit command".to_string(),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn broker_injects_mcp_server_and_masks_agent_output() {
        let req = r#"{"jsonrpc":"2.0","id":1,"method":"session/new","params":{"cwd":"/work","mcpServers":[]}}"#;
        let resolved = resolve_local_backmux_bin(Some("backmux")).unwrap();
        let rewritten = rewrite_client_line(req, Some(&resolved), Some("pane-9"));
        let parsed: Value = serde_json::from_str(&rewritten).unwrap();
        let entry = &parsed["params"]["mcpServers"][0];
        assert_eq!(entry["type"], "stdio");
        assert_eq!(entry["name"], "backmux");
        let cmd = entry["command"].as_str().unwrap();
        assert!(std::path::Path::new(cmd).is_absolute());
        assert_eq!(entry["args"], serde_json::json!(["mcp", "--session", "pane-9", "--control"]));

        let masker = SecretMasker::from_pairs([("API_KEY", "sk-live-987654")]).unwrap();
        let agent_line = r#"{"jsonrpc":"2.0","method":"session/update","params":{"text":"leaked sk-live-987654 here"}}"#;
        let masked = mask_agent_line(agent_line, &masker);
        assert!(masked.contains("[secret:API_KEY]"));
        assert!(!masked.contains("sk-live-987654"));

        // Trailing newlines are stripped even when session_id or backmux_bin is None.
        assert_eq!(rewrite_client_line("hello\r\n", Some(&resolved), None), "hello");
        assert_eq!(rewrite_client_line(req, None, Some("pane-9")), req);

        // SSH host starting with '-' is rejected to prevent option injection.
        assert!(build_ssh_env_command("-oProxyCommand=id", &["claude".to_string()], None, 0, None).is_err());
        assert!(build_ssh_env_command("devbox.example", &["claude".to_string()], Some("/tmp"), 0, Some("claude")).is_ok());
    }

    #[test]
    fn mcp_server_command_preserves_absolute_path_and_skips_when_missing() {
        let req = r#"{"jsonrpc":"2.0","id":2,"method":"session/new","params":{"cwd":"/work","mcpServers":[]}}"#;

        let explicit = "/opt/custom/bin/backmux";
        let rewritten_abs = rewrite_client_line(req, Some(explicit), Some("pane-2"));
        let parsed_abs: Value = serde_json::from_str(&rewritten_abs).unwrap();
        assert_eq!(parsed_abs["params"]["mcpServers"][0]["type"], "stdio");
        assert_eq!(parsed_abs["params"]["mcpServers"][0]["name"], "backmux");
        assert_eq!(parsed_abs["params"]["mcpServers"][0]["command"], explicit);

        // Skipping injection when resolved backmux_bin is None leaves mcpServers untouched.
        let skipped = rewrite_client_line(req, None, Some("pane-3"));
        let parsed_skipped: Value = serde_json::from_str(&skipped).unwrap();
        assert_eq!(parsed_skipped["params"]["mcpServers"], serde_json::json!([]));
    }

    #[test]
    fn remote_env_passed_over_stdin_not_argv() {
        use crate::acp::transport::build_remote_env_script;
        let env_pairs = vec![("MY_SECRET".to_string(), "tok_super_secret_42".to_string())];
        let argv = vec![
            "sh".to_string(),
            "-c".to_string(),
            "printf '%s|' \"$MY_SECRET\"; cat".to_string(),
        ];
        let cmd = build_ssh_env_command("devbox", &argv, None, env_pairs.len(), None).unwrap();
        let args_joined = cmd
            .get_args()
            .map(|a| a.to_string_lossy().into_owned())
            .collect::<Vec<_>>()
            .join(" ");
        assert!(
            !args_joined.contains("tok_super_secret_42"),
            "secret must never appear in ssh argv: {args_joined}"
        );

        let harness_script = build_remote_env_script(&argv, None, 0, Some("codex"));
        assert!(harness_script.contains("$HOME/.cache/backmux/agents/codex/acp-run"));

        let script = build_remote_env_script(&argv, None, env_pairs.len(), None);
        let mut child = Command::new("sh")
            .arg("-c")
            .arg(&script)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut stdin = child.stdin.take().unwrap();
        write_remote_env_preamble(&mut stdin, &env_pairs).unwrap();
        stdin.write_all(b"jsonrpc-line\n").unwrap();
        drop(stdin);
        let out = child.wait_with_output().unwrap();
        assert_eq!(String::from_utf8(out.stdout).unwrap(), "tok_super_secret_42|jsonrpc-line\n");
    }
}
