//! Server-side peer channel dispatcher and client-side localhost callback relay.
//!
//! Enforces `PeerCapabilities` on every incoming `Rpc`, `Msg`, and `Shell`
//! request. `Tunnel` connects strictly to `127.0.0.1:<port>` (never arbitrary
//! remote hosts) so OAuth callbacks and localhost HTTP tools relay safely.
use super::aliases::{record_alias_update, resolve_local_target, ResolvedLocalTarget};
use super::identity::NodeIdentity;
use super::mux::{IncomingMuxRequest, MsgEnvelopeMeta, MuxChannel, MuxHandle, ShellOutput, TunnelEvent};
use base64::Engine;
use serde_json::{json, Value};
use std::io::{Read, Write};
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{mpsc, watch};

const MAX_SHELL_OUTPUT: u64 = 1024 * 1024;
const TUNNEL_BUF_SIZE: usize = 32 * 1024;

/// Serve incoming multiplexed requests for an authenticated peer session until close.
pub async fn serve_incoming_mux(
    handle: MuxHandle,
    mut rx: mpsc::Receiver<IncomingMuxRequest>,
    store_dir: PathBuf,
    project_root: Option<PathBuf>,
) {
    let mut shutdown_rx = handle.shutdown_rx();
    loop {
        tokio::select! {
            _ = shutdown_rx.changed() => {
                if *shutdown_rx.borrow() {
                    break;
                }
            }
            maybe_req = rx.recv() => {
                let Some(req) = maybe_req else { break; };
                let h = handle.clone();
                let store = store_dir.clone();
                let proj = project_root.clone();
                tokio::spawn(async move {
                    dispatch_request(h, req, store, proj).await;
                });
            }
        }
    }
}

async fn dispatch_request(
    handle: MuxHandle,
    req: IncomingMuxRequest,
    store_dir: PathBuf,
    project_root: Option<PathBuf>,
) {
    let caps = handle.granted_capabilities();
    match req {
        IncomingMuxRequest::Rpc { stream_id, method, params } => {
            let res = if method == "peer.info" {
                tokio::task::spawn_blocking(move || {
                    let id = NodeIdentity::load_or_create(&store_dir)?;
                    Ok(json!({
                        "node_id": id.node_id,
                        "alias": id.alias,
                        "key_epoch": id.key_epoch,
                    }))
                })
                .await
                .unwrap_or_else(|e| Err(format!("peer.info worker failed: {e}")))
            } else if method == "peer.alias_updated" {
                if !caps.messaging {
                    Err("capability_denied: messaging not granted".into())
                } else {
                    let peer_node = handle.peer_node_id().to_string();
                    tokio::task::spawn_blocking(move || {
                        let run_id = params["run_id"].as_str().unwrap_or("");
                        let display_name = params["display_name"].as_str().unwrap_or("");
                        let persona_id = params["persona_id"].as_str();
                        if run_id.is_empty() || display_name.is_empty() {
                            return Err("peer.alias_updated requires run_id and display_name".into());
                        }
                        // Always bind alias updates strictly to the authenticated peer_node_id;
                        // never trust caller-supplied params["node_id"].
                        let entry = record_alias_update(
                            &store_dir,
                            &peer_node,
                            run_id,
                            persona_id,
                            display_name,
                        )?;
                        serde_json::to_value(entry).map_err(|e| e.to_string())
                    })
                    .await
                    .unwrap_or_else(|e| Err(format!("peer.alias_updated worker failed: {e}")))
                }
            } else if method == "todo.sync" || method == "persona.sync" || method.starts_with("todo.") {
                if !caps.todo_sync {
                    Err("capability_denied: todo_sync not granted".into())
                } else {
                    let peer_node = handle.peer_node_id().to_string();
                    tokio::task::spawn_blocking(move || {
                        run_local_api(&store_dir, project_root.as_deref(), &method, params, &peer_node, caps.shell_control)
                    })
                    .await
                    .unwrap_or_else(|e| Err(format!("rpc worker failed: {e}")))
                }
            } else {
                Err(format!("unsupported peer rpc method '{method}'"))
            };
            let _ = handle.send_response(MuxChannel::Rpc, stream_id, res).await;
        }
        IncomingMuxRequest::Msg {
            stream_id,
            target,
            sender,
            text,
            meta,
        } => {
            let res = if !caps.messaging {
                Err("capability_denied: messaging not granted".into())
            } else {
                let peer_node = handle.peer_node_id().to_string();
                tokio::task::spawn_blocking(move || {
                    let roster = super::PeerRoster::load(&store_dir)?;
                    let peer = roster
                        .trusted_peers
                        .iter()
                        .find(|p| p.node_id == peer_node && p.capabilities.messaging)
                        .ok_or("Peer is no longer authorized for messaging.")?;
                    deliver_local_msg(
                        &store_dir,
                        project_root.as_deref(),
                        &target,
                        &sender,
                        &peer.alias,
                        &peer_node,
                        &meta,
                        &text,
                    )
                })
                .await
                .unwrap_or_else(|e| Err(format!("msg worker failed: {e}")))
            };
            let _ = handle.send_response(MuxChannel::Msg, stream_id, res).await;
        }
        IncomingMuxRequest::Shell { stream_id, command, cwd, stdin_b64 } => {
            let res = if !caps.shell_control {
                Err("capability_denied: shell_control not granted".into())
            } else {
                tokio::task::spawn_blocking(move || run_shell_command(&command, cwd.as_deref(), stdin_b64.as_deref()))
                    .await
                    .unwrap_or_else(|e| Err(format!("shell worker failed: {e}")))
                    .and_then(|out| serde_json::to_value(out).map_err(|e| e.to_string()))
            };
            let _ = handle.send_response(MuxChannel::Shell, stream_id, res).await;
        }
        IncomingMuxRequest::TunnelOpen { stream_id, port, rx } => {
            if port == 0 {
                handle.send_tunnel_close(stream_id).await;
                return;
            }
            let Ok(tcp) = TcpStream::connect(("127.0.0.1", port)).await else {
                handle.send_tunnel_close(stream_id).await;
                return;
            };
            bridge_tcp_and_tunnel(tcp, handle, stream_id, rx).await;
        }
    }
}

#[cfg(feature = "api-core")]
fn run_local_api(
    store_dir: &Path,
    project_root: Option<&Path>,
    method: &str,
    mut params: Value,
    peer_node: &str,
    peer_operator: bool,
) -> Result<Value, String> {
    let override_cwd = params
        .as_object_mut()
        .and_then(|m| m.remove("_remote_cwd"))
        .and_then(|v| v.as_str().filter(|s| !s.trim().is_empty()).map(PathBuf::from));
    #[cfg(feature = "ai")]
    let project_id_cwd = params
        .get("project_id")
        .and_then(Value::as_str)
        .and_then(|pid| crate::api::tasks::issues::todo::auto_replicate::lookup_project_root(store_dir, pid));
    #[cfg(not(feature = "ai"))]
    let project_id_cwd: Option<PathBuf> = None;
    let mut cfg = crate::api::Config {
        store_dir: store_dir.to_path_buf(),
        session_id: "peer-mesh".to_string(),
        control: false,
        ..crate::api::Config::default()
    };
    cfg.caller.authenticated_peer = Some(peer_node.to_owned());
    cfg.caller.operator = peer_operator;
    cfg.caller.cwd = override_cwd
        .or(project_id_cwd)
        .or_else(|| project_root.map(Path::to_path_buf));
    let mut host = crate::api::Host::open(cfg).map_err(|e| format!("{e:?}"))?;
    let reply = host.call(method, params, Some(false)).map_err(|e| format!("{e:?}"))?;
    if reply.body["status"] != "ok" {
        let msg = reply.body["error"]["message"]
            .as_str()
            .unwrap_or("remote api action failed");
        return Err(msg.to_string());
    }
    Ok(reply.body["data"].clone())
}

#[cfg(not(feature = "api-core"))]
fn run_local_api(
    _store_dir: &Path,
    _project_root: Option<&Path>,
    _method: &str,
    _params: Value,
    _peer_node: &str,
    _peer_operator: bool,
) -> Result<Value, String> {
    Err("api-core is disabled in this build".into())
}

#[allow(clippy::too_many_arguments)]
fn deliver_local_msg(
    store_dir: &Path,
    project_root: Option<&Path>,
    target: &str,
    sender: &str,
    peer_alias: &str,
    peer_node_id: &str,
    meta: &MsgEnvelopeMeta,
    text: &str,
) -> Result<Value, String> {
    let clean_target = target.trim();
    let sender = if sender.is_empty() { "peer" } else { sender };
    let valid = |s: &str| !s.is_empty() && s.len() <= 64 && !s.starts_with('-')
        && s.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'));
    if !crate::chat_addresses::valid_peer_token(sender)
        || !crate::chat_addresses::valid_peer_token(peer_alias)
    {
        return Err("Invalid peer sender address.".into());
    }
    if let (Some(run_id), Some(dname)) = (
        meta.sender_run_id.as_deref().filter(|s| !s.is_empty()),
        meta.sender_display_name.as_deref().filter(|s| !s.is_empty()),
    ) {
        // Always record sender alias strictly under the authenticated peer_node_id,
        // never trusting caller-supplied meta.sender_node_id.
        let _ = record_alias_update(
            store_dir,
            peer_node_id,
            run_id,
            meta.sender_persona_id.as_deref(),
            dname,
        );
    }
    let sender_label = meta
        .sender_display_name
        .as_deref()
        .filter(|s| !s.trim().is_empty() && crate::chat_addresses::valid_peer_token(s.trim()))
        .or_else(|| {
            let s = sender.trim();
            (!s.is_empty() && s != "peer-mesh").then_some(s)
        })
        .unwrap_or("peer");
    if !valid(clean_target) && clean_target != ":user" {
        return Err("Peer messages require a local process or inbox.".into());
    }
    let from = format!("{sender_label}@{peer_alias}");
    // These reserved channels explicitly request a history entry. A named
    // recipient must acknowledge delivery through the native message path.
    if matches!(clean_target, "chat" | "console" | "inbox") {
        append_peer_chat_log(store_dir, &from, clean_target, text)?;
        return Ok(json!({
            "delivered": true,
            "target": clean_target,
            "from": from,
            "sender_node_id": peer_node_id,
            "sender_run_id": meta.sender_run_id,
            "sender_persona_id": meta.sender_persona_id,
            "sender_display_name": sender_label,
            "channel": "chat_log",
        }));
    }
    let local_node_id = NodeIdentity::load_or_create(store_dir)
        .map(|id| id.node_id)
        .unwrap_or_default();
    let resolved = (clean_target != ":user")
        .then(|| resolve_local_target(store_dir, &local_node_id, clean_target))
        .flatten();
    let (delivery_target, target_display_name) = match &resolved {
        Some(ResolvedLocalTarget::LiveProcess { run_id, display_name }) => {
            (run_id.as_str(), display_name.clone())
        }
        _ => (clean_target, None),
    };
    #[cfg(feature = "api-core")]
    {
        let mut cfg = crate::api::Config {
            store_dir: store_dir.to_owned(),
            control: false,
            ..Default::default()
        };
        cfg.caller.cwd = project_root.map(Path::to_path_buf);
        let mut host = crate::api::Host::open(cfg).map_err(|e| e.to_string())?;
        match host.receive_peer_message(delivery_target, text, &from) {
            Ok(receipt) => Ok(json!({
                "delivered": true,
                "target": delivery_target,
                "target_display_name": target_display_name,
                "from": from,
                "sender_node_id": peer_node_id,
                "sender_run_id": meta.sender_run_id,
                "sender_persona_id": meta.sender_persona_id,
                "sender_display_name": sender_label,
                "channel": "api",
                "receipt": {"delivery": receipt},
            })),
            Err(r) => {
                if let Some(ResolvedLocalTarget::OperatorInbox { inbox_name }) = resolved {
                    append_peer_chat_log(store_dir, &from, &inbox_name, text)?;
                    return Ok(json!({
                        "delivered": true,
                        "target": inbox_name,
                        "from": from,
                        "sender_node_id": peer_node_id,
                        "sender_run_id": meta.sender_run_id,
                        "sender_persona_id": meta.sender_persona_id,
                        "sender_display_name": sender_label,
                        "channel": "chat_log",
                    }));
                }
                let msg = r.body["error"]["message"].as_str().unwrap_or("Delivery failed.");
                if resolved.is_none() {
                    Err(format!("target_not_found: {msg}"))
                } else {
                    Err(msg.to_owned())
                }
            }
        }
    }
    #[cfg(not(feature = "api-core"))]
    {
        let _ = (project_root, delivery_target, target_display_name, resolved);
        Err("This build cannot deliver to a named message recipient.".into())
    }
}

fn append_peer_chat_log(store_dir: &Path, from: &str, target: &str, text: &str) -> Result<(), String> {
    use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
    let dir = store_dir.join("chat");
    std::fs::create_dir_all(&dir).map_err(|e| format!("cannot create chat dir: {e}"))?;
    let _ = std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700));
    let stem: String = target
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-'))
        .take(64)
        .collect();
    let file_name = if stem.is_empty() { "peer" } else { &stem };
    let path = dir.join(format!("{file_name}.log"));
    let ts = super::now_ms() / 1000;
    let line = format!(
        "{ts} < {} {}\n",
        from.replace([' ', '\n', '\r'], "_"),
        super::hex_encode(text.as_bytes())
    );
    let mut f = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
        .open(path)
        .map_err(|e| format!("cannot append chat log: {e}"))?;
    f.write_all(line.as_bytes())
        .map_err(|e| format!("cannot write chat log: {e}"))
}

fn run_shell_command(
    command: &[String],
    cwd: Option<&str>,
    stdin_b64: Option<&str>,
) -> Result<ShellOutput, String> {
    let Some(prog) = command.first() else {
        return Err("shell command must not be empty".into());
    };
    let mut cmd = Command::new(prog);
    cmd.args(&command[1..])
        .stdin(if stdin_b64.is_some() { Stdio::piped() } else { Stdio::null() })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if let Some(dir) = cwd {
        if !dir.trim().is_empty() {
            cmd.current_dir(dir);
        }
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        cmd.process_group(0);
    }
    let mut child = cmd
        .spawn()
        .map_err(|e| format!("failed to spawn '{prog}': {e}"))?;
    if let (Some(b64), Some(mut stdin)) = (stdin_b64, child.stdin.take()) {
        if let Ok(bytes) = base64::engine::general_purpose::STANDARD.decode(b64.trim()) {
            let _ = stdin.write_all(&bytes);
        }
        drop(stdin);
    }
    let mut out_bytes = Vec::new();
    let mut err_bytes = Vec::new();
    if let Some(stdout) = child.stdout.take() {
        stdout
            .take(MAX_SHELL_OUTPUT + 1)
            .read_to_end(&mut out_bytes)
            .map_err(|e| e.to_string())?;
    }
    if let Some(stderr) = child.stderr.take() {
        stderr
            .take(MAX_SHELL_OUTPUT + 1)
            .read_to_end(&mut err_bytes)
            .map_err(|e| e.to_string())?;
    }
    let status = child.wait().map_err(|e| e.to_string())?;
    let truncated = out_bytes.len() as u64 > MAX_SHELL_OUTPUT || err_bytes.len() as u64 > MAX_SHELL_OUTPUT;
    out_bytes.truncate(MAX_SHELL_OUTPUT as usize);
    err_bytes.truncate(MAX_SHELL_OUTPUT as usize);
    Ok(ShellOutput {
        exit_code: status.code().unwrap_or(-1),
        stdout: String::from_utf8_lossy(&out_bytes).into_owned(),
        stderr: String::from_utf8_lossy(&err_bytes).into_owned(),
        truncated,
    })
}

async fn bridge_tcp_and_tunnel(
    tcp: TcpStream,
    handle: MuxHandle,
    stream_id: u32,
    mut rx: mpsc::Receiver<TunnelEvent>,
) {
    let (mut tcp_r, mut tcp_w) = tcp.into_split();
    let mut shutdown_rx = handle.shutdown_rx();
    let mut buf = vec![0u8; TUNNEL_BUF_SIZE];
    loop {
        tokio::select! {
            _ = shutdown_rx.changed() => {
                if *shutdown_rx.borrow() {
                    break;
                }
            }
            read_res = tcp_r.read(&mut buf) => {
                match read_res {
                    Ok(0) | Err(_) => break,
                    Ok(n) => {
                        if handle.send_tunnel_data(stream_id, buf[..n].to_vec()).await.is_err() {
                            break;
                        }
                    }
                }
            }
            maybe_ev = rx.recv() => {
                match maybe_ev {
                    Some(TunnelEvent::Data(data)) => {
                        if tcp_w.write_all(&data).await.is_err() {
                            break;
                        }
                    }
                    Some(TunnelEvent::Close) | None => break,
                }
            }
        }
    }
    let _ = tcp_w.shutdown().await;
    handle.send_tunnel_close(stream_id).await;
}

/// Active client-side loopback TCP / HTTP callback relay bound on `127.0.0.1`.
pub struct PortRelayHandle {
    local_addr: SocketAddr,
    shutdown_tx: watch::Sender<bool>,
    task: tokio::task::JoinHandle<()>,
}

impl PortRelayHandle {
    /// Bind `127.0.0.1:<local_port>` (passing `0` allocates an ephemeral callback port)
    /// and forward every accepted TCP connection across `mux` to `127.0.0.1:<remote_port>`.
    pub async fn bind_loopback(
        mux: MuxHandle,
        local_port: u16,
        remote_port: u16,
    ) -> Result<Self, String> {
        if remote_port == 0 {
            return Err("remote port must be non-zero".into());
        }
        let listener = TcpListener::bind(("127.0.0.1", local_port))
            .await
            .map_err(|e| format!("cannot bind 127.0.0.1:{local_port}: {e}"))?;
        let local_addr = listener.local_addr().map_err(|e| e.to_string())?;
        let (shutdown_tx, mut shutdown_rx) = watch::channel(false);
        let mut mux_shutdown = mux.shutdown_rx();
        let task = tokio::spawn(async move {
            loop {
                tokio::select! {
                    _ = shutdown_rx.changed() => {
                        if *shutdown_rx.borrow() {
                            break;
                        }
                    }
                    _ = mux_shutdown.changed() => {
                        if *mux_shutdown.borrow() {
                            break;
                        }
                    }
                    accepted = listener.accept() => {
                        let Ok((tcp, _)) = accepted else { break; };
                        let m = mux.clone();
                        tokio::spawn(async move {
                            let Ok((stream_id, rx)) = m.open_tunnel(remote_port).await else {
                                return;
                            };
                            bridge_tcp_and_tunnel(tcp, m, stream_id, rx).await;
                        });
                    }
                }
            }
        });
        Ok(Self {
            local_addr,
            shutdown_tx,
            task,
        })
    }

    pub fn local_addr(&self) -> SocketAddr {
        self.local_addr
    }

    pub async fn stop(self) {
        let _ = self.shutdown_tx.send(true);
        let _ = self.task.await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn deliver_local_msg_accepts_dotted_alias_and_rejects_leading_dash_or_traversal() {
        let tmp = tempfile::tempdir().unwrap();
        let meta = MsgEnvelopeMeta::default();
        let ok = deliver_local_msg(tmp.path(), None, "inbox", "codex", "studio.local", "node-1", &meta, "hi").unwrap();
        assert_eq!(ok["delivered"], true);
        assert_eq!(ok["from"], "codex@studio.local");

        for (sender, alias) in [
            ("-bad", "studio.local"),
            ("codex", "-studio"),
            ("codex", ".studio"),
            ("codex", "studio."),
            ("codex", "studio..local"),
        ] {
            let err = deliver_local_msg(tmp.path(), None, "inbox", sender, alias, "node-1", &meta, "hi").unwrap_err();
            assert!(
                err.contains("Invalid peer sender address"),
                "expected rejection for {sender}@{alias}, got: {err}"
            );
        }
    }
}
