//! SSH and stdio length-prefixed transport for `BMPEER01` peer links.
//!
//! Supports both one-shot SSH-authenticated peer enrollment (`join_over_ssh`)
//! via `ssh <host> backmux api peer.exchange -` and persistent full-duplex
//! encrypted multiplexing (`connect_ssh_mux` / `serve_stdio_peer`) via
//! `ssh <host> backmux peer _stdio`.
use super::handshake::{respond_handshake, InitiatorState, MAX_MUX_PAYLOAD};
use super::identity::{node_id_from_pubkey, verify_domain, NodeIdentity};
use super::mux::{spawn_mux, MuxHandle, MUX_QUEUE_CAP};
use super::relay::serve_incoming_mux;
use super::roster::{PeerCapabilities, PeerRoster, TlsTrustPolicy, TrustedPeer};
use super::{b64_decode_32, b64_decode_64, b64_encode, now_ms};
use crate::util::sys::build_ssh_command;
use serde::{Deserialize, Serialize};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Stdio};
use tokio::sync::mpsc;

pub const SSH_EXCHANGE_DOMAIN: &str = "BMPEER01-SSH-EXCHANGE";
const MAX_FRAME_LEN: usize = MAX_MUX_PAYLOAD + 64 * 1024;
const MAX_EXCHANGE_BYTES: u64 = 512 * 1024;

/// Signed peer enrollment envelope exchanged over authenticated SSH stdio.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SshExchangeCard {
    pub node_id: String,
    pub alias: String,
    pub public_key_b64: String,
    pub key_epoch: u64,
    pub capabilities: PeerCapabilities,
    #[serde(default)]
    pub wss_url: Option<String>,
    #[serde(default)]
    pub lan_ca_pem: Option<String>,
    pub timestamp_ms: i64,
    pub sig_b64: String,
}

fn exchange_payload(c: &SshExchangeCard) -> Vec<u8> {
    serde_json::to_vec(&serde_json::json!({
        "node_id": c.node_id,
        "alias": c.alias,
        "public_key_b64": c.public_key_b64,
        "key_epoch": c.key_epoch,
        "capabilities": c.capabilities,
        "wss_url": c.wss_url,
        "lan_ca_pem": c.lan_ca_pem,
        "timestamp_ms": c.timestamp_ms,
    }))
    .expect("ssh exchange payload serialization")
}

pub fn sign_exchange_card(
    id: &NodeIdentity,
    caps: PeerCapabilities,
    wss_url: Option<String>,
    lan_ca_pem: Option<String>,
) -> Result<SshExchangeCard, String> {
    let mut card = SshExchangeCard {
        node_id: id.node_id.clone(),
        alias: id.alias.clone(),
        public_key_b64: id.public_key_b64.clone(),
        key_epoch: id.key_epoch,
        capabilities: caps,
        wss_url,
        lan_ca_pem,
        timestamp_ms: now_ms(),
        sig_b64: String::new(),
    };
    let sig = id.sign_domain(SSH_EXCHANGE_DOMAIN, &exchange_payload(&card))?;
    card.sig_b64 = b64_encode(&sig);
    Ok(card)
}

pub fn verify_exchange_card(card: &SshExchangeCard) -> Result<(), String> {
    let pubkey = b64_decode_32(&card.public_key_b64)?;
    if node_id_from_pubkey(&pubkey) != card.node_id {
        return Err("exchange card node_id mismatch".into());
    }
    let sig = b64_decode_64(&card.sig_b64)?;
    verify_domain(&pubkey, SSH_EXCHANGE_DOMAIN, &exchange_payload(card), &sig)
}

fn load_lan_ca_pem(store_dir: &Path) -> Option<String> {
    let p = store_dir.join("web").join("lan_ca.crt");
    std::fs::read_to_string(p).ok().filter(|s| s.contains("BEGIN CERTIFICATE"))
}

/// Handle a remote `peer.exchange` call received over SSH operator auth.
pub fn handle_ssh_exchange(
    store_dir: &Path,
    incoming: &SshExchangeCard,
    local_wss_url: Option<String>,
) -> Result<SshExchangeCard, String> {
    verify_exchange_card(incoming)?;
    let now = now_ms();
    let local_id = NodeIdentity::load_or_create(store_dir)?;
    let trusted = TrustedPeer {
        alias: incoming.alias.clone(),
        node_id: incoming.node_id.clone(),
        public_key_b64: incoming.public_key_b64.clone(),
        key_epoch: incoming.key_epoch,
        capabilities: incoming.capabilities,
        ssh_target: None,
        remote_cwd: None,
        wss_url: incoming.wss_url.clone(),
        tls_trust: TlsTrustPolicy::SystemOrLanCa {
            ca_pem: incoming.lan_ca_pem.clone(),
        },
        added_ms: now,
        last_seen_ms: now,
    };
    PeerRoster::with_lock(store_dir, |roster| {
        roster.upsert_trusted(trusted)?;
        Ok(((), true))
    })?;
    sign_exchange_card(
        &local_id,
        PeerCapabilities::full_operator(),
        local_wss_url,
        load_lan_ca_pem(store_dir),
    )
}

/// Perform seamless SSH-bootstrapped mutual Ed25519 enrollment with `ssh_target`.
pub fn join_over_ssh(
    store_dir: &Path,
    ssh_target: &str,
    alias_override: Option<&str>,
    remote_cwd: Option<&str>,
    local_wss_url: Option<String>,
    caps: PeerCapabilities,
) -> Result<TrustedPeer, String> {
    let local_id = NodeIdentity::load_or_create(store_dir)?;
    let ssh_host = ssh_target
        .rsplit('@')
        .next()
        .unwrap_or(ssh_target)
        .trim_matches(['[', ']']);
    let advertised_wss = if matches!(
        ssh_host.to_ascii_lowercase().as_str(),
        "127.0.0.1" | "localhost" | "::1"
    ) {
        local_wss_url
    } else {
        local_wss_url.filter(|u| !super::roster::is_loopback_ws_url(u))
    };
    let req_card = sign_exchange_card(&local_id, caps, advertised_wss, load_lan_ca_pem(store_dir))?;
    let body = serde_json::to_vec(&req_card).map_err(|e| e.to_string())?;
    let argv = [
        "backmux".to_string(),
        "api".to_string(),
        "peer.exchange".to_string(),
        "-".to_string(),
    ];
    let mut cmd = build_ssh_command(ssh_target, &argv, remote_cwd)?;
    let mut child = cmd
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("cannot spawn ssh {ssh_target}: {e}"))?;
    {
        let mut stdin = child.stdin.take().ok_or("missing ssh stdin")?;
        stdin
            .write_all(&body)
            .map_err(|e| format!("ssh stdin write failed: {e}"))?;
    }
    let mut stdout_buf = Vec::new();
    if let Some(stdout) = child.stdout.take() {
        stdout
            .take(MAX_EXCHANGE_BYTES)
            .read_to_end(&mut stdout_buf)
            .map_err(|e| format!("ssh stdout read failed: {e}"))?;
    }
    let mut stderr_buf = Vec::new();
    if let Some(stderr) = child.stderr.take() {
        stderr
            .take(65_536)
            .read_to_end(&mut stderr_buf)
            .map_err(|e| format!("ssh stderr read failed: {e}"))?;
    }
    let status = child.wait().map_err(|e| format!("ssh wait failed: {e}"))?;
    if !status.success() {
        let msg = String::from_utf8_lossy(&stderr_buf);
        return Err(format!("ssh peer.exchange failed on {ssh_target}: {}", msg.trim()));
    }
    let parsed: serde_json::Value = serde_json::from_slice(&stdout_buf).map_err(|_| {
        let msg = String::from_utf8_lossy(&stderr_buf);
        format!("invalid peer.exchange response from {ssh_target}: {}", msg.trim())
    })?;
    if parsed["status"] != "ok" {
        let msg = parsed["error"]["message"]
            .as_str()
            .unwrap_or("remote peer.exchange failed");
        return Err(msg.to_string());
    }
    let reply_card: SshExchangeCard = serde_json::from_value(parsed["data"].clone())
        .map_err(|e| format!("invalid peer.exchange card: {e}"))?;
    verify_exchange_card(&reply_card)?;
    let now = now_ms();
    let trusted = TrustedPeer {
        alias: alias_override.unwrap_or(&reply_card.alias).to_string(),
        node_id: reply_card.node_id,
        public_key_b64: reply_card.public_key_b64,
        key_epoch: reply_card.key_epoch,
        capabilities: reply_card.capabilities,
        ssh_target: Some(ssh_target.to_string()),
        remote_cwd: remote_cwd.map(str::to_string),
        wss_url: reply_card.wss_url,
        tls_trust: TlsTrustPolicy::SystemOrLanCa {
            ca_pem: reply_card.lan_ca_pem,
        },
        added_ms: now,
        last_seen_ms: now,
    };
    PeerRoster::with_lock(store_dir, |roster| {
        roster.upsert_trusted(trusted.clone())?;
        Ok(((), true))
    })?;
    Ok(trusted)
}

pub fn write_lp_frame<W: Write>(w: &mut W, payload: &[u8]) -> Result<(), String> {
    if payload.len() > MAX_FRAME_LEN {
        return Err("frame exceeds maximum length".into());
    }
    w.write_all(&(payload.len() as u32).to_be_bytes())
        .and_then(|_| w.write_all(payload))
        .and_then(|_| w.flush())
        .map_err(|e| format!("stdio frame write failed: {e}"))
}

pub fn read_lp_frame<R: Read>(r: &mut R) -> Result<Option<Vec<u8>>, String> {
    let mut len_buf = [0u8; 4];
    match r.read_exact(&mut len_buf) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::UnexpectedEof => return Ok(None),
        Err(e) => return Err(format!("stdio frame read failed: {e}")),
    }
    let len = u32::from_be_bytes(len_buf) as usize;
    if len == 0 || len > MAX_FRAME_LEN {
        return Err(format!("invalid stdio frame length {len}"));
    }
    let mut out = vec![0u8; len];
    r.read_exact(&mut out)
        .map_err(|e| format!("stdio frame body read failed: {e}"))?;
    Ok(Some(out))
}

/// Bridge blocking `(Read, Write)` streams into bounded async `MuxHandle` channels.
pub fn spawn_lp_mux_client<R, W>(
    store_dir: &Path,
    expected_peer_node_id: &str,
    mut reader: R,
    mut writer: W,
    child: Option<Child>,
) -> Result<(MuxHandle, tokio::task::JoinHandle<()>), String>
where
    R: Read + Send + 'static,
    W: Write + Send + 'static,
{
    let identity = NodeIdentity::load_or_create(store_dir)?;
    let (init, ch_bytes) = InitiatorState::start(&identity, expected_peer_node_id, None)?;
    write_lp_frame(&mut writer, &ch_bytes)?;
    let sh_bytes = read_lp_frame(&mut reader)?
        .ok_or("peer closed stdio stream during handshake")?;
    let (cipher, info) = PeerRoster::with_lock(store_dir, |roster| {
        let (cipher, info) = init.finish(roster, &sh_bytes)?;
        if let Some(p) = roster.resolve_trusted_mut(&info.peer_node_id) {
            p.last_seen_ms = now_ms();
        }
        Ok(((cipher, info), true))
    })?;
    let (net_tx, mut out_rx) = mpsc::channel::<Vec<u8>>(MUX_QUEUE_CAP);
    let (in_tx, net_rx) = mpsc::channel::<Vec<u8>>(MUX_QUEUE_CAP);
    std::thread::Builder::new()
        .name("bmpeer-lp-write".into())
        .spawn(move || {
            let mut w = writer;
            while let Some(pkt) = out_rx.blocking_recv() {
                if write_lp_frame(&mut w, &pkt).is_err() {
                    break;
                }
            }
            drop(w);
            if let Some(mut c) = child {
                let _ = c.wait();
            }
        })
        .map_err(|e| format!("cannot spawn stdio writer thread: {e}"))?;
    std::thread::Builder::new()
        .name("bmpeer-lp-read".into())
        .spawn(move || {
            let mut r = reader;
            while let Ok(Some(pkt)) = read_lp_frame(&mut r) {
                if in_tx.blocking_send(pkt).is_err() {
                    break;
                }
            }
        })
        .map_err(|e| format!("cannot spawn stdio reader thread: {e}"))?;
    let (handle, _in_rx, mux_task) = spawn_mux(cipher, info, false, net_tx, net_rx);
    Ok((handle, mux_task))
}

/// Dial an authenticated `BMPEER01` multiplexed session over SSH (`backmux peer _stdio`).
pub fn connect_ssh_mux(
    store_dir: &Path,
    peer: &TrustedPeer,
) -> Result<(MuxHandle, tokio::task::JoinHandle<()>), String> {
    let target = peer
        .ssh_target
        .as_deref()
        .filter(|s| !s.is_empty())
        .ok_or_else(|| format!("peer '{}' has no ssh_target configured", peer.alias))?;
    let argv = ["backmux".to_string(), "peer".to_string(), "_stdio".to_string()];
    let mut cmd = build_ssh_command(target, &argv, peer.remote_cwd.as_deref())?;
    let mut child = cmd
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("cannot spawn ssh {target}: {e}"))?;
    let stdin = child.stdin.take().ok_or("missing ssh stdin")?;
    let stdout = child.stdout.take().ok_or("missing ssh stdout")?;
    spawn_lp_mux_client(store_dir, &peer.node_id, stdout, stdin, Some(child))
}

/// Serve an incoming `BMPEER01` multiplexed link over stdin/stdout (`backmux peer _stdio`).
pub fn serve_stdio_peer(store_dir: &Path, project_root: Option<PathBuf>) -> Result<i32, String> {
    let mut stdin = std::io::stdin();
    let mut stdout = std::io::stdout();
    let Some(ch_bytes) = read_lp_frame(&mut stdin)? else {
        return Ok(0);
    };
    let identity = NodeIdentity::load_or_create(store_dir)?;
    let (sh_bytes, cipher, info) = PeerRoster::with_lock(store_dir, |roster| {
        let (sh, cipher, info) = respond_handshake(&identity, roster, &ch_bytes, None)?;
        if let Some(p) = roster.resolve_trusted_mut(&info.peer_node_id) {
            p.last_seen_ms = now_ms();
        }
        Ok(((sh, cipher, info), true))
    })?;
    write_lp_frame(&mut stdout, &sh_bytes)?;
    let rt = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .worker_threads(2)
        .build()
        .map_err(|e| format!("cannot start peer runtime: {e}"))?;
    rt.block_on(async move {
        let (net_tx, mut out_rx) = mpsc::channel::<Vec<u8>>(MUX_QUEUE_CAP);
        let (in_tx, net_rx) = mpsc::channel::<Vec<u8>>(MUX_QUEUE_CAP);
        std::thread::Builder::new()
            .name("bmpeer-srv-write".into())
            .spawn(move || {
                let mut w = stdout;
                while let Some(pkt) = out_rx.blocking_recv() {
                    if write_lp_frame(&mut w, &pkt).is_err() {
                        break;
                    }
                }
            })
            .map_err(|e| e.to_string())?;
        std::thread::Builder::new()
            .name("bmpeer-srv-read".into())
            .spawn(move || {
                let mut r = stdin;
                while let Ok(Some(pkt)) = read_lp_frame(&mut r) {
                    if in_tx.blocking_send(pkt).is_err() {
                        break;
                    }
                }
            })
            .map_err(|e| e.to_string())?;
        let (handle, in_rx, mux_task) = spawn_mux(cipher, info, true, net_tx, net_rx);
        serve_incoming_mux(handle, in_rx, store_dir.to_path_buf(), project_root).await;
        let _ = mux_task.await;
        Ok::<i32, String>(0)
    })
}
