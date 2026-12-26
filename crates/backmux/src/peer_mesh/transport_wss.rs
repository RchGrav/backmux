//! HTTPS join, `/ws/peer` async WebSocket transport, and `WSS <-> SSH` failover.
pub use super::tls::extract_der_spki_sha256;

use super::handshake::{InitiatorState, MAX_MUX_PAYLOAD};
use super::identity::{node_id_from_pubkey, verify_domain, NodeIdentity};
use super::mux::{spawn_mux, MuxHandle, MUX_QUEUE_CAP};
use super::roster::{
    ApprovedJoinCard, InviteBundle, PeerCapabilities, PeerRoster, TlsTrustPolicy, TrustedPeer,
};
use super::tls::{http_json_call, open_stream, parse_peer_url};
use super::transport_ssh::connect_ssh_mux;
use super::{b64_decode_32, b64_encode, hex_encode, now_ms};
use base64::Engine;
use ring::rand::{SecureRandom, SystemRandom};
use serde::{Deserialize, Serialize};
use std::path::Path;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::sync::mpsc;

pub const HTTPS_JOIN_DOMAIN: &str = "BMPEER01-HTTPS-JOIN";

/// Transport selection mode for `connect_peer`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PeerDialMode {
    Auto,
    Wss,
    Ssh,
}

impl PeerDialMode {
    pub fn parse(raw: Option<&str>) -> Result<Self, String> {
        match raw.unwrap_or("auto").trim().to_ascii_lowercase().as_str() {
            "" | "auto" => Ok(Self::Auto),
            "wss" | "https" | "ws" => Ok(Self::Wss),
            "ssh" => Ok(Self::Ssh),
            other => Err(format!("invalid transport mode '{other}' (use auto|wss|ssh)")),
        }
    }
}

/// Signed request sent to `POST /api/peer/join`.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct HttpsJoinRequest {
    pub node_id: String,
    pub alias: String,
    pub public_key_b64: String,
    pub key_epoch: u64,
    pub requested_capabilities: PeerCapabilities,
    #[serde(default)]
    pub wss_url: Option<String>,
    #[serde(default)]
    pub invite_token: Option<String>,
    pub timestamp_ms: i64,
    pub sig_b64: String,
}

pub fn https_join_payload(req: &HttpsJoinRequest) -> Vec<u8> {
    serde_json::to_vec(&serde_json::json!({
        "node_id": req.node_id,
        "alias": req.alias,
        "public_key_b64": req.public_key_b64,
        "key_epoch": req.key_epoch,
        "requested_capabilities": req.requested_capabilities,
        "wss_url": req.wss_url,
        "timestamp_ms": req.timestamp_ms,
    }))
    .expect("https join payload serialization")
}

pub fn sign_https_join(
    id: &NodeIdentity,
    caps: PeerCapabilities,
    wss_url: Option<String>,
    invite_token: Option<String>,
) -> Result<HttpsJoinRequest, String> {
    let mut req = HttpsJoinRequest {
        node_id: id.node_id.clone(),
        alias: id.alias.clone(),
        public_key_b64: id.public_key_b64.clone(),
        key_epoch: id.key_epoch,
        requested_capabilities: caps,
        wss_url,
        invite_token,
        timestamp_ms: now_ms(),
        sig_b64: String::new(),
    };
    let sig = id.sign_domain(HTTPS_JOIN_DOMAIN, &https_join_payload(&req))?;
    req.sig_b64 = b64_encode(&sig);
    Ok(req)
}

pub fn verify_https_join(req: &HttpsJoinRequest) -> Result<(), String> {
    let pubkey = b64_decode_32(&req.public_key_b64)?;
    if node_id_from_pubkey(&pubkey) != req.node_id {
        return Err("join request node_id does not match public key".into());
    }
    let sig = super::b64_decode_64(&req.sig_b64)?;
    verify_domain(&pubkey, HTTPS_JOIN_DOMAIN, &https_join_payload(req), &sig)
}

fn card_to_trusted(
    card: ApprovedJoinCard,
    wss_url: String,
    spki: Option<[u8; 32]>,
    fallback_ca: Option<String>,
) -> TrustedPeer {
    let now = now_ms();
    let tls_trust = if let Some(ca) = card.lan_ca_pem.or(fallback_ca) {
        TlsTrustPolicy::SystemOrLanCa { ca_pem: Some(ca) }
    } else if let Some(pin) = card.tls_spki_sha256.or_else(|| spki.map(|d| hex_encode(&d))) {
        TlsTrustPolicy::PinnedSpki { spki_sha256: pin }
    } else {
        TlsTrustPolicy::default()
    };
    let ws = wss_url
        .replacen("https://", "wss://", 1)
        .replacen("http://", "ws://", 1);
    let ws_base = ws.trim_end_matches('/');
    let ws_full = if ws_base.ends_with("/ws/peer") {
        ws_base.to_string()
    } else {
        format!("{ws_base}/ws/peer")
    };
    TrustedPeer {
        alias: card.alias,
        node_id: card.node_id,
        public_key_b64: card.public_key_b64,
        key_epoch: card.key_epoch,
        capabilities: card.capabilities,
        ssh_target: None,
        remote_cwd: None,
        wss_url: Some(ws_full),
        tls_trust,
        added_ms: now,
        last_seen_ms: now,
    }
}

/// Enroll with a peer via `bmjoin1:...` invite bundle, explicit HTTPS+token, or `--tofu`.
pub async fn join_over_https(
    store_dir: &Path,
    url_or_invite: &str,
    token_opt: Option<&str>,
    ca_pem: Option<String>,
    tofu: bool,
    local_wss_url: Option<String>,
    caps: PeerCapabilities,
) -> Result<serde_json::Value, String> {
    let (target_url, token, trust, expected_server_id) =
        if url_or_invite.trim().starts_with(super::roster::INVITE_PREFIX) {
            let bundle = InviteBundle::decode(url_or_invite)?;
            let tr = if let Some(pin) = bundle.tls_spki_sha256 {
                TlsTrustPolicy::PinnedSpki { spki_sha256: pin }
            } else {
                TlsTrustPolicy::SystemOrLanCa {
                    ca_pem: bundle.lan_ca_pem.or(ca_pem),
                }
            };
            (bundle.url, Some(bundle.token), tr, Some(bundle.server_node_id))
        } else {
            (
                url_or_invite.trim().to_string(),
                token_opt.map(str::to_string),
                TlsTrustPolicy::SystemOrLanCa { ca_pem },
                None,
            )
        };
    let id = NodeIdentity::load_or_create(store_dir)?;
    let advertised_wss = if super::roster::is_loopback_ws_url(&target_url) {
        local_wss_url
    } else {
        local_wss_url.filter(|u| !super::roster::is_loopback_ws_url(u))
    };
    let req = sign_https_join(&id, caps, advertised_wss, token)?;
    let body = serde_json::to_vec(&req).map_err(|e| e.to_string())?;
    let (status, resp_body, spki) =
        http_json_call(&target_url, "POST", "/api/peer/join", Some(&body), &trust, tofu).await?;
    let val: serde_json::Value = serde_json::from_slice(&resp_body)
        .map_err(|e| format!("invalid join JSON (HTTP {status}): {e}"))?;
    if status == 200 && val["status"] == "approved" {
        let card: ApprovedJoinCard = serde_json::from_value(val["server_card"].clone())
            .map_err(|e| format!("invalid server_card: {e}"))?;
        if let Some(exp) = expected_server_id {
            if card.node_id != exp {
                return Err("server_card node_id does not match invite bundle".into());
            }
        }
        let fallback_ca = match &trust {
            TlsTrustPolicy::SystemOrLanCa { ca_pem } => ca_pem.clone(),
            _ => None,
        };
        let trusted = card_to_trusted(card, target_url, spki, fallback_ca);
        PeerRoster::with_lock(store_dir, |roster| {
            roster.upsert_trusted(trusted.clone())?;
            Ok(((), true))
        })?;
        return Ok(serde_json::json!({ "status": "approved", "peer": trusted }));
    }
    if status == 202 && val["status"] == "pending_approval" {
        return Ok(val);
    }
    let msg = val["error"].as_str().unwrap_or("join rejected");
    Err(format!("HTTPS join failed (HTTP {status}): {msg}"))
}

/// Claim a previously submitted `--tofu` join after the remote operator approved it.
pub async fn claim_approved_join(
    store_dir: &Path,
    url: &str,
    request_id: &str,
    ca_pem: Option<String>,
    expected_spki: Option<String>,
) -> Result<serde_json::Value, String> {
    let trust = match expected_spki {
        Some(pin) => TlsTrustPolicy::PinnedSpki { spki_sha256: pin },
        None => TlsTrustPolicy::SystemOrLanCa { ca_pem },
    };
    let path = format!("/api/peer/join/{}", request_id.trim());
    let (status, resp_body, spki) = http_json_call(url, "GET", &path, None, &trust, false).await?;
    let val: serde_json::Value = serde_json::from_slice(&resp_body).map_err(|e| e.to_string())?;
    if status == 200 && val["status"] == "approved" {
        let card: ApprovedJoinCard = serde_json::from_value(val["server_card"].clone())
            .map_err(|e| format!("invalid server_card: {e}"))?;
        let fallback_ca = match &trust {
            TlsTrustPolicy::SystemOrLanCa { ca_pem } => ca_pem.clone(),
            _ => None,
        };
        let trusted = card_to_trusted(card, url.to_string(), spki, fallback_ca);
        PeerRoster::with_lock(store_dir, |roster| {
            roster.upsert_trusted(trusted.clone())?;
            Ok(((), true))
        })?;
        return Ok(serde_json::json!({ "status": "approved", "peer": trusted }));
    }
    Ok(val)
}

async fn ws_client_send<W: AsyncWrite + Unpin>(
    w: &mut W,
    opcode: u8,
    payload: &[u8],
) -> Result<(), String> {
    let mut mask = [0u8; 4];
    SystemRandom::new().fill(&mut mask).map_err(|_| "CSPRNG failed")?;
    let mut hdr = Vec::with_capacity(14 + payload.len());
    hdr.push(0x80 | (opcode & 0x0f));
    let len = payload.len();
    if len < 126 {
        hdr.push(0x80 | len as u8);
    } else if len <= u16::MAX as usize {
        hdr.push(0x80 | 126);
        hdr.extend_from_slice(&(len as u16).to_be_bytes());
    } else {
        hdr.push(0x80 | 127);
        hdr.extend_from_slice(&(len as u64).to_be_bytes());
    }
    hdr.extend_from_slice(&mask);
    for (i, &b) in payload.iter().enumerate() {
        hdr.push(b ^ mask[i & 3]);
    }
    w.write_all(&hdr).await.map_err(|e| e.to_string())?;
    w.flush().await.map_err(|e| e.to_string())
}

async fn ws_client_recv<R: AsyncRead + Unpin>(
    r: &mut R,
    rx_buf: &mut Vec<u8>,
) -> Result<Option<Vec<u8>>, String> {
    let mut tmp = [0u8; 8192];
    loop {
        if rx_buf.len() >= 2 {
            let op = rx_buf[0] & 0x0f;
            let masked = (rx_buf[1] & 0x80) != 0;
            let mut len = u64::from(rx_buf[1] & 0x7f);
            let mut pos = 2usize;
            let need_hdr = if len == 126 { 4 } else if len == 127 { 10 } else { 2 };
            if rx_buf.len() >= need_hdr {
                if len == 126 {
                    len = u64::from(u16::from_be_bytes([rx_buf[2], rx_buf[3]]));
                    pos = 4;
                } else if len == 127 {
                    len = u64::from_be_bytes(rx_buf[2..10].try_into().unwrap());
                    pos = 10;
                }
                let len = usize::try_from(len).map_err(|_| "WS frame too large")?;
                if len > MAX_MUX_PAYLOAD + 65_536 {
                    return Err("WS frame exceeds max peer payload".into());
                }
                let mlen = if masked { 4 } else { 0 };
                if rx_buf.len() >= pos + mlen + len {
                    let mask = if masked {
                        [rx_buf[pos], rx_buf[pos + 1], rx_buf[pos + 2], rx_buf[pos + 3]]
                    } else {
                        [0; 4]
                    };
                    pos += mlen;
                    let mut data = rx_buf[pos..pos + len].to_vec();
                    if masked {
                        for (i, b) in data.iter_mut().enumerate() {
                            *b ^= mask[i & 3];
                        }
                    }
                    rx_buf.drain(..pos + len);
                    match op {
                        0x8 => return Ok(None),
                        0x2 => return Ok(Some(data)),
                        _ => continue,
                    }
                }
            }
        }
        let n = r.read(&mut tmp).await.map_err(|e| e.to_string())?;
        if n == 0 {
            return Ok(None);
        }
        rx_buf.extend_from_slice(&tmp[..n]);
    }
}

/// Dial an authenticated `BMPEER01` multiplexed session over `wss://.../ws/peer`.
pub async fn connect_wss_mux(
    store_dir: &Path,
    peer: &TrustedPeer,
) -> Result<(MuxHandle, tokio::task::JoinHandle<()>), String> {
    let url_raw = peer
        .wss_url
        .as_deref()
        .filter(|s| !s.is_empty())
        .ok_or_else(|| format!("peer '{}' has no wss_url configured", peer.alias))?;
    let url = parse_peer_url(url_raw, "/ws/peer")?;
    let (mut io, spki) = open_stream(&url, &peer.tls_trust, false).await?;
    let mut key_raw = [0u8; 16];
    SystemRandom::new().fill(&mut key_raw).map_err(|_| "CSPRNG failed")?;
    let ws_key = base64::engine::general_purpose::STANDARD.encode(key_raw);
    let expected_accept = th::pinot::web_http::ws_accept_key(&ws_key);
    let req = format!(
        "GET {} HTTP/1.1\r\nHost: {}:{}\r\nUpgrade: websocket\r\nConnection: Upgrade\r\n\
         Sec-WebSocket-Key: {ws_key}\r\nSec-WebSocket-Version: 13\r\n\r\n",
        url.path, url.host, url.port
    );
    io.write_all(req.as_bytes()).await.map_err(|e| e.to_string())?;
    io.flush().await.map_err(|e| e.to_string())?;
    let mut head = Vec::new();
    let mut tmp = [0u8; 2048];
    let split = loop {
        let n = io.read(&mut tmp).await.map_err(|e| e.to_string())?;
        if n == 0 {
            return Err("WS upgrade EOF".into());
        }
        head.extend_from_slice(&tmp[..n]);
        if let Some(p) = head.windows(4).position(|w| w == b"\r\n\r\n") {
            break p + 4;
        }
        if head.len() > 16384 {
            return Err("WS upgrade header too large".into());
        }
    };
    let hdr_text = String::from_utf8_lossy(&head[..split]);
    if !hdr_text.lines().next().unwrap_or("").contains(" 101") {
        return Err(format!("unexpected WS status: {}", hdr_text.lines().next().unwrap_or("")));
    }
    let got_accept = hdr_text.lines().find_map(|l| {
        let (k, v) = l.split_once(':')?;
        k.trim().eq_ignore_ascii_case("sec-websocket-accept").then(|| v.trim())
    });
    if got_accept != Some(expected_accept.as_str()) {
        return Err("invalid Sec-WebSocket-Accept".into());
    }
    let mut rx_buf = head[split..].to_vec();
    let (mut r, mut w) = tokio::io::split(io);
    let identity = NodeIdentity::load_or_create(store_dir)?;
    let (init, ch_bytes) = InitiatorState::start(&identity, &peer.node_id, spki)?;
    ws_client_send(&mut w, 0x2, &ch_bytes).await?;
    let sh_bytes = ws_client_recv(&mut r, &mut rx_buf)
        .await?
        .ok_or("peer closed WebSocket during handshake")?;
    let (cipher, info) = PeerRoster::with_lock(store_dir, |roster| {
        let (cipher, info) = init.finish(roster, &sh_bytes)?;
        if let Some(p) = roster.resolve_trusted_mut(&info.peer_node_id) {
            p.last_seen_ms = now_ms();
        }
        Ok(((cipher, info), true))
    })?;
    let (net_tx, mut out_rx) = mpsc::channel::<Vec<u8>>(MUX_QUEUE_CAP);
    let (in_tx, net_rx) = mpsc::channel::<Vec<u8>>(MUX_QUEUE_CAP);
    tokio::spawn(async move {
        while let Some(pkt) = out_rx.recv().await {
            if ws_client_send(&mut w, 0x2, &pkt).await.is_err() {
                break;
            }
        }
        let _ = ws_client_send(&mut w, 0x8, &[]).await;
    });
    tokio::spawn(async move {
        while let Ok(Some(pkt)) = ws_client_recv(&mut r, &mut rx_buf).await {
            if in_tx.send(pkt).await.is_err() {
                break;
            }
        }
    });
    let (handle, _in_rx, mux_task) = spawn_mux(cipher, info, false, net_tx, net_rx);
    Ok((handle, mux_task))
}

/// Connect to a trusted peer with automatic `WSS <-> SSH` failover in `Auto` mode.
pub async fn connect_peer(
    store_dir: &Path,
    peer_id_or_alias: &str,
    mode: PeerDialMode,
) -> Result<(MuxHandle, &'static str, tokio::task::JoinHandle<()>), String> {
    let peer = PeerRoster::load(store_dir)?
        .resolve_trusted(peer_id_or_alias)
        .cloned()
        .ok_or_else(|| format!("unknown or untrusted peer '{peer_id_or_alias}'"))?;
    match mode {
        PeerDialMode::Wss => {
            let (h, t) = connect_wss_mux(store_dir, &peer).await?;
            Ok((h, "wss", t))
        }
        PeerDialMode::Ssh => {
            let store = store_dir.to_path_buf();
            let (h, t) = tokio::task::spawn_blocking(move || connect_ssh_mux(&store, &peer))
                .await
                .map_err(|e| format!("ssh connect task failed: {e}"))??;
            Ok((h, "ssh", t))
        }
        PeerDialMode::Auto => {
            let mut wss_err = None;
            if peer.wss_url.is_some() {
                match connect_wss_mux(store_dir, &peer).await {
                    Ok((h, t)) => return Ok((h, "wss", t)),
                    Err(e) => wss_err = Some(e),
                }
            }
            if peer.ssh_target.is_some() {
                let store = store_dir.to_path_buf();
                let peer_ssh = peer.clone();
                match tokio::task::spawn_blocking(move || connect_ssh_mux(&store, &peer_ssh))
                    .await
                    .map_err(|e| format!("ssh connect task failed: {e}"))?
                {
                    Ok((h, t)) => return Ok((h, "ssh", t)),
                    Err(ssh_err) => {
                        return Err(match wss_err {
                            Some(we) => format!("all transports failed (wss: {we}; ssh: {ssh_err})"),
                            None => ssh_err,
                        });
                    }
                }
            }
            Err(wss_err.unwrap_or_else(|| {
                format!("peer '{}' has no wss_url or ssh_target", peer.alias)
            }))
        }
    }
}
