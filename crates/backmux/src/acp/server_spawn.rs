//! Harness child-process spawning, vault secret setup, and stderr masking
//! for the durable headless ACP broker server (`backmux acp _serve`).

use std::fmt;
use std::io::{self, BufReader, Read, Write};
use std::net::Shutdown;
use std::os::unix::net::UnixListener;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use crate::acp::broker::{resolve_target, validate_remote_env, write_remote_env_preamble, AcpBrokerConfig};
use crate::acp::client::AcpError;
use crate::acp::event_log::EventLog;
use crate::acp::harnesses::find_harness;
use crate::acp::operator::{format_operator_location, validate_role};
use crate::acp::pid_wait::wait_child_status;
use crate::acp::policy::BrokerPolicy;
use crate::acp::server::BrokerStreamOptions;
use crate::acp::server_client::MAX_CLIENT_QUEUE_BYTES;
use crate::acp::sock::{
    bind_unix_socket, broker_event_log_path, broker_socket_path, lock_broker,
};
use crate::acp::transport::build_ssh_env_command;
use crate::vault::mask::{MaskStream, SecretMasker};
use crate::vault::Vault;

/// Configuration for running the durable headless ACP broker server.
#[derive(Clone)]
pub struct AcpServerConfig {
    pub id: String,
    pub store_dir: PathBuf,
    pub backmux_bin: Option<String>,
    pub host: Option<String>,
    pub cwd: Option<String>,
    pub harness: Option<String>,
    pub role: Option<String>,
    pub command: Vec<String>,
    pub policy: BrokerPolicy,
}

impl fmt::Debug for AcpServerConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AcpServerConfig")
            .field("id", &self.id)
            .field("store_dir", &self.store_dir)
            .field("host", &self.host)
            .field("cwd", &self.cwd)
            .field("harness", &self.harness)
            .field("command", &self.command)
            .field("policy", &self.policy)
            .finish()
    }
}

struct AgentProcess(Child);

impl AgentProcess {
    #[cfg(unix)]
    fn terminate(&self) {
        let pid = self.0.id() as libc::pid_t;
        if pid > 0 {
            unsafe {
                libc::kill(pid, libc::SIGTERM);
            }
        }
    }

    #[cfg(not(unix))]
    fn terminate(&self) {}

    fn wait_status(&mut self, timeout: Duration) -> (Option<i32>, Option<i32>) {
        wait_child_status(&mut self.0, timeout)
    }
}

/// Delivers a startup refusal cleanly to any client already queued on
/// `listener`, shuts down the write half, and drains pending client input for
/// a short bounded window so closing the socket never sends `ECONNRESET`.
pub(crate) fn reject_pending_clients(listener: &UnixListener, error: &AcpError) {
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
        let deadline = Instant::now() + Duration::from_millis(150);
        let mut sink = [0u8; 1024];
        while Instant::now() < deadline {
            match stream.read(&mut sink) {
                Ok(0) | Err(_) => break,
                Ok(_) => {}
            }
        }
    }
}

type SpawnedAgent = (
    AgentProcess,
    std::process::ChildStdin,
    Box<dyn Read + Send>,
    Box<dyn Read + Send>,
);

fn spawn_agent_process(
    config: &AcpServerConfig,
    argv: &[String],
    env_pairs: &[(String, String)],
) -> Result<SpawnedAgent, AcpError> {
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
        if config.role.as_deref() == Some("symphony") {
            let script = super::transport::build_remote_env_script(
                argv, config.cwd.as_deref(), env_pairs.len(), remote_harness,
            );
            super::transport::remote_stream(host, &["sh".into(), "-c".into(), script])?
        } else {
            build_ssh_env_command(
                host, argv, config.cwd.as_deref(), env_pairs.len(), remote_harness,
            )?
        }
    } else {
        let mut local = Command::new(&argv[0]);
        local.args(&argv[1..]);
        if let Some(dir) = &config.cwd {
            local.current_dir(dir);
        }
        if config.command.first().is_some_and(|v| v == super::auth::KEY) {
            super::provider_setup::clear_inherited(&mut local);
        }
        for (k, v) in env_pairs {
            local.env(k, v);
        }
        super::codex::configure(&mut local, config.harness.as_deref());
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

    Ok((
        AgentProcess(child),
        agent_stdin,
        Box::new(agent_stdout),
        Box::new(agent_stderr),
    ))
}

/// Takes the broker lock, binds `<store_dir>/console/<id>.acp.sock`, opens
/// the masked `0600` event log, spawns the harness child (locally or over
/// `--host`), and serves clients until the harness exits.
pub fn run_acp_server(config: &AcpServerConfig, vault: Option<&Vault>) -> Result<Option<i32>, AcpError> {
    run_with_credentials(config, vault, &[], None)
}

pub(crate) fn run_with_credentials(
    config: &AcpServerConfig,
    vault: Option<&Vault>,
    refs: &[&str],
    system_prompt: Option<String>,
) -> Result<Option<i32>, AcpError> {
    validate_role(config.role.as_deref())?;
    let sock_path = broker_socket_path(&config.store_dir, &config.id)?;
    let log_path = broker_event_log_path(&config.store_dir, &config.id)?;

    let mut broker_cfg = AcpBrokerConfig {
        backmux_bin: config.backmux_bin.clone(),
        backmux_session_id: Some(config.id.clone()),
        host: config.host.clone(),
        cwd: config.cwd.clone(),
        harness: config.harness.clone(),
        role: config.role.clone(),
        command: config.command.clone(),
    };
    // Resolve the installed adapter normally. The overrides apply to this child only.
    let codex_config = match config.command.as_slice() {
        [flag, value] if flag == "@backmux-symphony-codex"
            && config.role.as_deref() == Some("symphony")
            && matches!(config.harness.as_deref(), Some("codex-acp" | "codex")) => {
                broker_cfg.command.clear();
                Some(value.clone())
            }
        _ => None,
    };
    let route = if config.command.first().is_some_and(|a| a == "@backmux-route") {
        if config.host.is_some() || config.command.len() != 2 || !refs.is_empty() {
            return Err(AcpError::Protocol(
                "Routed sessions require a local harness without secret overrides.".into(),
            ));
        }
        Some(
            serde_json::from_str::<crate::bmux::gateway::Route>(&config.command[1])
                .map_err(|_| AcpError::Protocol("Invalid model route.".into()))?,
        )
    } else {
        None
    };
    let mut login = None;
    let mut direct_provider = None;
    match config.command.first().map(String::as_str) {
        Some(super::auth::LOGIN | super::auth::KEY) => {
            let invalid = || AcpError::Protocol("Invalid local sign-in selection.".into());
            if config.host.is_some() || config.command.len() != 2 {
                return Err(invalid());
            }
            let choice = &config.command[1];
            if config.command[0] == super::auth::LOGIN {
                if !refs.is_empty() || choice.is_empty() || choice.chars().any(char::is_control) {
                    return Err(invalid());
                }
                login = Some(choice.clone());
            } else {
                if refs.len() != 1 { return Err(invalid()); }
                direct_provider = Some(choice);
            }
        }
        _ => {}
    }
    let (mut argv, mut env_pairs) = if route.is_some() || login.is_some() || direct_provider.is_some() {
        let home = crate::acp::registry::resolve_home_dir().map_err(AcpError::Protocol)?;
        crate::acp::registry::resolve_installed_agent(
            config.harness.as_deref().unwrap_or(""),
            &std::env::var("PATH").unwrap_or_default(),
            &home,
        )
        .ok_or_else(|| AcpError::Protocol("Install the selected ACP adapter first.".into()))?
    } else {
        resolve_target(&broker_cfg, vault)?
    };
    if login.is_some() || direct_provider.is_some() {
        let home = super::registry::resolve_home_dir().map_err(AcpError::Protocol)?;
        super::auth::adapter_path(config.harness.as_deref().unwrap_or(""), &home,&mut env_pairs);
        argv = super::auth::installed_argv(config.harness.as_deref().unwrap_or(""), &home, &argv)
            .ok_or_else(|| AcpError::Protocol("Prepare the installed adapter before signing in.".into()))?;
    }
    if let Some(value) = codex_config {
        env_pairs.retain(|(key, _)| key != "CODEX_CONFIG");
        env_pairs.push(("CODEX_CONFIG".into(), value));
    }
    let mut provider = None;
    for mapping in refs {
        let (key, name) = mapping
            .split_once('=')
            .ok_or_else(|| AcpError::Protocol("Use ENV=NAME for a credential.".into()))?;
        if key.is_empty()
            || key.starts_with("BACKMUX_")
            || !key.bytes().enumerate().all(|(i, b)| {
                b == b'_' || b.is_ascii_alphabetic() || i > 0 && b.is_ascii_digit()
            })
        {
            return Err(AcpError::Protocol("Invalid harness environment variable.".into()));
        }
        let value = vault
            .and_then(|v| v.get(name))
            .ok_or_else(|| AcpError::Protocol(format!("No vault credential for {key}.")))?;
        if let Some(token) = direct_provider {
            provider = Some(super::provider_setup::Setup::resolve(
                &argv,
                config.harness.as_deref().unwrap_or(""), token, key, name, value, &mut env_pairs,
            )?);
            continue;
        }
        env_pairs.retain(|(var, _)| var != key);
        env_pairs.push((key.to_owned(), value.to_owned()));
    }
    if let Some(role) = config.role.as_deref().filter(|s| !s.is_empty()) {
        env_pairs.push(("BACKMUX_ROLE".to_string(), role.to_string()));
        if role == "symphony" && config.host.is_some() {
            if let Some(cwd) = &config.cwd {
                env_pairs.push(("BACKMUX_TODO_WORKSPACE".into(), cwd.clone()));
            }
        }
    }
    let masker = match vault {
        Some(v) => Arc::new(v.masker().map_err(|e| AcpError::Protocol(e.to_string()))?),
        None => Arc::new(
            SecretMasker::from_pairs(std::iter::empty::<(&str, &str)>())
                .map_err(|e| AcpError::Protocol(e.to_string()))?,
        ),
    };
    let _lock = lock_broker(&sock_path, &config.id)?;
    let listener = bind_unix_socket(&sock_path)?;
    let remove_sock = |e: AcpError| {
        reject_pending_clients(&listener, &e);
        let _ = std::fs::remove_file(&sock_path);
        e
    };
    let event_log =
        EventLog::open_latest_segment(&log_path, Arc::clone(&masker)).map_err(remove_sock)?;
    let effective_cwd = match (&config.cwd, &config.host) {
        (Some(dir), _) => dir.clone(),
        (None, Some(host)) => super::transport::remote_directory(host).map_err(remove_sock)?,
        _ => std::env::current_dir()
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_else(|_| "/".to_string()),
    };

    let shared_policy = Arc::new(Mutex::new(config.policy.clone()));
    let gateway = route
        .as_ref()
        .map(|route| {
            crate::bmux::gateway::harness::attach(
                &config.store_dir,
                &config.id,
                config.harness.as_deref().unwrap_or(""),
                config.backmux_bin.as_deref(),
                route.clone(),
                &mut argv,
                &mut env_pairs,
            )
        })
        .transpose()
        .map_err(|e| remove_sock(AcpError::Protocol(e)))?;
    let _cline_settings = super::cline::configure(&broker_cfg, &mut env_pairs);
    let (process, agent_stdin, agent_stdout, agent_stderr) =
        spawn_agent_process(config, &argv, &env_pairs).map_err(remove_sock)?;

    let stderr_masker = Arc::clone(&masker);
    let stderr_tail = Arc::new(Mutex::new(String::new()));
    let stderr_tail_bg = Arc::clone(&stderr_tail);
    let (stderr_done_tx, stderr_done_rx) = mpsc::sync_channel::<()>(1);
    let _stderr_thread = thread::spawn(move || {
        let mut reader = agent_stderr;
        let mut stream = MaskStream::new(stderr_masker);
        let mut err_out = io::stderr();
        let mut buf = [0u8; 8192];
        let record = |chunk: &[u8]| {
            let s = String::from_utf8_lossy(chunk);
            let mut tail = stderr_tail_bg.lock().unwrap_or_else(|e| e.into_inner());
            tail.push_str(&s);
            if tail.len() > 2048 {
                let mut cut = tail.len() - 2048;
                while cut < tail.len() && !tail.is_char_boundary(cut) {
                    cut += 1;
                }
                tail.drain(..cut);
            }
        };
        while let Ok(n) = reader.read(&mut buf) {
            if n == 0 {
                break;
            }
            let masked = stream.push(&buf[..n]);
            if !masked.is_empty() {
                record(&masked);
                let _ = err_out.write_all(&masked);
                let _ = err_out.flush();
            }
        }
        let tail = stream.finish();
        if !tail.is_empty() {
            record(&tail);
            let _ = err_out.write_all(&tail);
            let _ = err_out.flush();
        }
        let _ = stderr_done_tx.try_send(());
    });
    let stderr_done = Arc::new(Mutex::new(Some(stderr_done_rx)));
    let stderr_done_hs = Arc::clone(&stderr_done);
    let stderr_tail_hs = Arc::clone(&stderr_tail);

    let exit_slot = Arc::new(Mutex::new((None, None)));
    let exit_slot_cb = Arc::clone(&exit_slot);
    let proc_slot = Arc::new(Mutex::new(Some(process)));
    let proc_cb = Arc::clone(&proc_slot);
    let proc_hs = Arc::clone(&proc_slot);
    let exit_hs = Arc::clone(&exit_slot);

    let home_dir = crate::acp::registry::resolve_home_dir().unwrap_or_default();

    #[cfg(unix)]
    let (sig_ready_tx, sig_guard) = {
        let (tx, rx) = mpsc::channel();
        let guard = crate::acp::server_signal::ShutdownSignalGuard::install(rx);
        (guard.is_some().then_some(tx), guard)
    };
    #[cfg(not(unix))]
    let sig_ready_tx = None;

    let op_loc = format_operator_location(
        config.host.as_deref(),
        if config.host.is_some() {
            config.cwd.as_deref()
        } else {
            Some(&effective_cwd)
        },
    );
    let opts = BrokerStreamOptions {
        backmux_bin: config.backmux_bin.clone(),
        host: config.host.clone(),
        store_dir: config.store_dir.clone(),
        broker_id: config.id.clone(),
        cwd: effective_cwd,
        role: config.role.clone(),
        operator_location: op_loc,
        system_prompt,
        max_client_queue_bytes: MAX_CLIENT_QUEUE_BYTES,
        ready_tx: sig_ready_tx,
        notify_ready_before_handshake: true,
        on_agent_eof: Some(Box::new(move || {
            let status = proc_cb
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .as_mut()
                .map(|p| p.wait_status(Duration::from_secs(2)))
                .unwrap_or((None, None));
            *exit_slot_cb.lock().unwrap_or_else(|e| e.into_inner()) = status;
            status
        })),
        policy: config.policy.clone(),
        home_dir,
        shared_policy: Some(shared_policy),
        on_handshake_failed: Some(Box::new(move || {
            if let Some(p) = proc_hs.lock().unwrap_or_else(|e| e.into_inner()).as_mut() {
                p.terminate();
                let st = p.wait_status(Duration::from_millis(500));
                *exit_hs.lock().unwrap_or_else(|e| e.into_inner()) = st;
            }
            if let Some(rx) = stderr_done_hs.lock().unwrap_or_else(|e| e.into_inner()).take() {
                let _ = rx.recv_timeout(Duration::from_millis(300));
            }
            let txt = stderr_tail_hs.lock().unwrap_or_else(|e| e.into_inner()).clone();
            (!txt.trim().is_empty()).then_some(txt)
        })),
    };

    let monitor = route.zip(gateway.as_ref()).map(|(route, g)| {
        crate::bmux::gateway::monitor::Monitor::new(route, Arc::clone(&g.stats))
    });
    let res = super::server::run_with_startup(
        BufReader::new(agent_stdout),
        agent_stdin,
        (listener, sock_path),
        event_log,
        masker,
        opts,
        super::server::Startup { gateway: monitor, login, provider },
    );
    #[cfg(unix)]
    drop(sig_guard);

    let mut remaining = proc_slot.lock().unwrap_or_else(|e| e.into_inner());
    let (code, sig) = {
        let recorded = *exit_slot.lock().unwrap_or_else(|e| e.into_inner());
        if recorded.0.is_some() || recorded.1.is_some() {
            recorded
        } else if let Some(p) = remaining.as_mut() {
            p.terminate();
            p.wait_status(Duration::from_secs(2))
        } else {
            (None, None)
        }
    };
    *remaining = None;
    if let Some(rx) = stderr_done.lock().unwrap_or_else(|e| e.into_inner()).take() {
        let _ = rx.recv_timeout(Duration::from_millis(300));
    }
    res?;
    Ok(code.or_else(|| sig.map(|s| 128 + s)))
}

#[cfg(test)]
#[test]
fn queued_clients_receive_the_original_startup_error() {
    use std::os::unix::net::UnixStream;
    let tmp = tempfile::tempdir().unwrap();
    let socket = tmp.path().join("broker");
    let listener = UnixListener::bind(&socket).unwrap();
    for (err, expected) in [
        (AcpError::Protocol("Cannot open the gateway.".into()), -32603),
        (AcpError::Rpc { code: -32000, message: "Authentication required".into() }, -32000),
    ] {
        let mut client = UnixStream::connect(&socket).unwrap();
        client.write_all(b"{\"id\":42}\n").unwrap();
        client.shutdown(Shutdown::Write).unwrap();
        reject_pending_clients(&listener, &err);
        let reply: serde_json::Value = serde_json::from_reader(client).unwrap();
        assert_eq!(reply["id"], 42);
        assert_eq!(reply["error"]["code"], expected);
    }
}
