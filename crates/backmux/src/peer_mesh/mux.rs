//! Bounded async duplex multiplexer over any `BMPEER01`-authenticated packet link.
//!
//! All queues are bounded (`mpsc::channel(64)`), shutdown is driven by a
//! `watch::channel(false)`, and zero polling loops or `unbounded_channel`s exist.
use super::handshake::{SessionCipher, SessionInfo};
use super::now_ms;
use super::roster::PeerCapabilities;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::{mpsc, oneshot, watch, Mutex};

pub const MUX_QUEUE_CAP: usize = 64;
const TUNNEL_FLAG_OPEN: u8 = 1;
const TUNNEL_FLAG_DATA: u8 = 2;
const TUNNEL_FLAG_CLOSE: u8 = 3;
const CONTROL_FLAG_MSG: u8 = 0;
const MSG_FLAG_REQUEST: u8 = 0;
const MSG_FLAG_RESPONSE: u8 = 1;

/// Logical channels carried inside one encrypted `BMPEER01` session.
#[repr(u8)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MuxChannel {
    Control = 0,
    Rpc = 1,
    Msg = 2,
    Shell = 3,
    Tunnel = 4,
}

impl MuxChannel {
    pub fn from_u8(v: u8) -> Option<Self> {
        match v {
            0 => Some(Self::Control),
            1 => Some(Self::Rpc),
            2 => Some(Self::Msg),
            3 => Some(Self::Shell),
            4 => Some(Self::Tunnel),
            _ => None,
        }
    }
}

/// One decoded frame moving across the multiplexed peer session.
#[derive(Clone, Debug)]
pub struct MuxFrame {
    pub channel: MuxChannel,
    pub flags: u8,
    pub stream_id: u32,
    pub payload: Vec<u8>,
}

/// Events delivered to an active remote-side or local-side loopback tunnel.
#[derive(Clone, Debug)]
pub enum TunnelEvent {
    Data(Vec<u8>),
    Close,
}

/// Optional canonical sender identity metadata carried on `MuxChannel::Msg` (#130).
/// Backward-compatible via `#[serde(default)]`.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct MsgEnvelopeMeta {
    #[serde(default)]
    pub sender_node_id: Option<String>,
    #[serde(default)]
    pub sender_run_id: Option<String>,
    #[serde(default)]
    pub sender_persona_id: Option<String>,
    #[serde(default)]
    pub sender_display_name: Option<String>,
}

/// Incoming request routed to `relay::serve_incoming_mux`.
#[derive(Debug)]
pub enum IncomingMuxRequest {
    Rpc {
        stream_id: u32,
        method: String,
        params: Value,
    },
    Msg {
        stream_id: u32,
        target: String,
        sender: String,
        text: String,
        meta: MsgEnvelopeMeta,
    },
    Shell {
        stream_id: u32,
        command: Vec<String>,
        cwd: Option<String>,
        stdin_b64: Option<String>,
    },
    TunnelOpen {
        stream_id: u32,
        port: u16,
        rx: mpsc::Receiver<TunnelEvent>,
    },
}

/// Result of a scoped `Shell` execution request.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ShellOutput {
    pub exit_code: i32,
    pub stdout: String,
    pub stderr: String,
    #[serde(default)]
    pub truncated: bool,
}

#[derive(Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum ControlMsg {
    Ping { ts_ms: i64 },
    Pong { ts_ms: i64 },
    Close,
}

#[derive(Serialize, Deserialize)]
struct RpcRequest {
    method: String,
    #[serde(default)]
    params: Value,
}

#[derive(Serialize, Deserialize)]
struct MsgRequest {
    target: String,
    sender: String,
    text: String,
    #[serde(flatten, default)]
    meta: MsgEnvelopeMeta,
}

#[derive(Serialize, Deserialize)]
struct ShellRequest {
    command: Vec<String>,
    #[serde(default)]
    cwd: Option<String>,
    #[serde(default)]
    stdin_b64: Option<String>,
}

#[derive(Serialize, Deserialize)]
struct EnvelopeResponse {
    ok: bool,
    #[serde(default)]
    data: Value,
    #[serde(default)]
    error: Option<String>,
}

type PendingMap = HashMap<u32, oneshot::Sender<Result<Value, String>>>;
type TunnelMap = HashMap<u32, mpsc::Sender<TunnelEvent>>;

struct MuxShared {
    pending: Mutex<PendingMap>,
    tunnels: Mutex<TunnelMap>,
    tx: mpsc::Sender<MuxFrame>,
    next_stream_id: AtomicU32,
    shutdown_tx: watch::Sender<bool>,
    info: SessionInfo,
}

/// Cheaply cloneable handle to an active encrypted peer session.
#[derive(Clone)]
pub struct MuxHandle {
    shared: Arc<MuxShared>,
}

/// Split duplex channel pair and background pump handles for `spawn_mux`.
pub type SplitPacketTransport = (
    mpsc::Sender<Vec<u8>>,
    mpsc::Receiver<Vec<u8>>,
    Vec<tokio::task::JoinHandle<()>>,
);

/// Split packet-level duplex driver fed into `spawn_mux`.
pub trait PacketTransport: Send + 'static {
    fn split_channels(self) -> SplitPacketTransport;
}

/// Spawn the encrypted `BMPEER01` mux actor over bounded packet channels.
///
/// Returns `(handle, incoming_requests_rx, mux_task_handle)`.
/// If `is_server` is true, stream IDs use even numbers; clients use odd numbers.
pub fn spawn_mux(
    cipher: SessionCipher,
    info: SessionInfo,
    is_server: bool,
    net_tx: mpsc::Sender<Vec<u8>>,
    mut net_rx: mpsc::Receiver<Vec<u8>>,
) -> (MuxHandle, mpsc::Receiver<IncomingMuxRequest>, tokio::task::JoinHandle<()>) {
    let (out_tx, mut out_rx) = mpsc::channel::<MuxFrame>(MUX_QUEUE_CAP);
    let (in_tx, in_rx) = mpsc::channel::<IncomingMuxRequest>(MUX_QUEUE_CAP);
    let (shutdown_tx, mut shutdown_rx) = watch::channel(false);
    let start_id = if is_server { 2 } else { 1 };
    let shared = Arc::new(MuxShared {
        pending: Mutex::new(HashMap::new()),
        tunnels: Mutex::new(HashMap::new()),
        tx: out_tx,
        next_stream_id: AtomicU32::new(start_id),
        shutdown_tx,
        info,
    });
    let actor_shared = Arc::clone(&shared);
    let task = tokio::spawn(async move {
        let mut cipher = cipher;
        loop {
            tokio::select! {
                _ = shutdown_rx.changed() => {
                    if *shutdown_rx.borrow() {
                        break;
                    }
                }
                maybe_out = out_rx.recv() => {
                    let Some(frame) = maybe_out else { break; };
                    let Ok(pkt) = cipher.seal(frame.channel as u8, frame.flags, frame.stream_id, &frame.payload) else {
                        break;
                    };
                    if net_tx.send(pkt).await.is_err() {
                        break;
                    }
                }
                maybe_pkt = net_rx.recv() => {
                    let Some(pkt) = maybe_pkt else { break; };
                    let Ok((ch_u8, flags, stream_id, payload)) = cipher.open(&pkt) else {
                        break;
                    };
                    let Some(channel) = MuxChannel::from_u8(ch_u8) else {
                        break;
                    };
                    if handle_incoming_frame(&actor_shared, &in_tx, channel, flags, stream_id, payload).await.is_err() {
                        break;
                    }
                }
            }
        }
        // Wake all pending RPCs and tunnels immediately on disconnect.
        let mut pend = actor_shared.pending.lock().await;
        for (_, tx) in pend.drain() {
            let _ = tx.send(Err("peer link closed".into()));
        }
        drop(pend);
        let mut tuns = actor_shared.tunnels.lock().await;
        for (_, tx) in tuns.drain() {
            let _ = tx.try_send(TunnelEvent::Close);
        }
        let _ = actor_shared.shutdown_tx.send(true);
    });
    (MuxHandle { shared }, in_rx, task)
}

async fn handle_incoming_frame(
    shared: &Arc<MuxShared>,
    in_tx: &mpsc::Sender<IncomingMuxRequest>,
    channel: MuxChannel,
    flags: u8,
    stream_id: u32,
    payload: Vec<u8>,
) -> Result<(), ()> {
    match channel {
        MuxChannel::Control => {
            let Ok(msg) = serde_json::from_slice::<ControlMsg>(&payload) else {
                return Err(());
            };
            match msg {
                ControlMsg::Ping { ts_ms } => {
                    let pong = serde_json::to_vec(&ControlMsg::Pong { ts_ms }).map_err(|_| ())?;
                    let _ = shared
                        .tx
                        .send(MuxFrame {
                            channel: MuxChannel::Control,
                            flags: CONTROL_FLAG_MSG,
                            stream_id,
                            payload: pong,
                        })
                        .await;
                }
                ControlMsg::Pong { ts_ms } => {
                    if let Some(tx) = shared.pending.lock().await.remove(&stream_id) {
                        let rtt = (now_ms() - ts_ms).max(0) as u64;
                        let _ = tx.send(Ok(json!({ "rtt_ms": rtt, "ts_ms": ts_ms })));
                    }
                }
                ControlMsg::Close => return Err(()),
            }
        }
        MuxChannel::Rpc => {
            if flags == MSG_FLAG_RESPONSE {
                resolve_response(shared, stream_id, &payload).await;
            } else {
                let req: RpcRequest = serde_json::from_slice(&payload).map_err(|_| ())?;
                in_tx
                    .send(IncomingMuxRequest::Rpc {
                        stream_id,
                        method: req.method,
                        params: req.params,
                    })
                    .await
                    .map_err(|_| ())?;
            }
        }
        MuxChannel::Msg => {
            if flags == MSG_FLAG_RESPONSE {
                resolve_response(shared, stream_id, &payload).await;
            } else {
                let req: MsgRequest = serde_json::from_slice(&payload).map_err(|_| ())?;
                in_tx
                    .send(IncomingMuxRequest::Msg {
                        stream_id,
                        target: req.target,
                        sender: req.sender,
                        text: req.text,
                        meta: req.meta,
                    })
                    .await
                    .map_err(|_| ())?;
            }
        }
        MuxChannel::Shell => {
            if flags == MSG_FLAG_RESPONSE {
                resolve_response(shared, stream_id, &payload).await;
            } else {
                let req: ShellRequest = serde_json::from_slice(&payload).map_err(|_| ())?;
                in_tx
                    .send(IncomingMuxRequest::Shell {
                        stream_id,
                        command: req.command,
                        cwd: req.cwd,
                        stdin_b64: req.stdin_b64,
                    })
                    .await
                    .map_err(|_| ())?;
            }
        }
        MuxChannel::Tunnel => match flags {
            TUNNEL_FLAG_OPEN => {
                if payload.len() != 2 {
                    return Err(());
                }
                let port = u16::from_be_bytes([payload[0], payload[1]]);
                let (tun_tx, tun_rx) = mpsc::channel(MUX_QUEUE_CAP);
                shared.tunnels.lock().await.insert(stream_id, tun_tx);
                in_tx
                    .send(IncomingMuxRequest::TunnelOpen {
                        stream_id,
                        port,
                        rx: tun_rx,
                    })
                    .await
                    .map_err(|_| ())?;
            }
            TUNNEL_FLAG_DATA => {
                let tx = shared.tunnels.lock().await.get(&stream_id).cloned();
                if let Some(tx) = tx {
                    let _ = tx.send(TunnelEvent::Data(payload)).await;
                }
            }
            TUNNEL_FLAG_CLOSE => {
                if let Some(tx) = shared.tunnels.lock().await.remove(&stream_id) {
                    let _ = tx.send(TunnelEvent::Close).await;
                }
            }
            _ => return Err(()),
        },
    }
    Ok(())
}

async fn resolve_response(shared: &Arc<MuxShared>, stream_id: u32, payload: &[u8]) {
    let parsed = serde_json::from_slice::<EnvelopeResponse>(payload)
        .map_err(|e| format!("invalid peer response: {e}"))
        .and_then(|env| {
            if env.ok {
                Ok(env.data)
            } else {
                Err(env.error.unwrap_or_else(|| "remote peer error".into()))
            }
        });
    if let Some(tx) = shared.pending.lock().await.remove(&stream_id) {
        let _ = tx.send(parsed);
    }
}

impl MuxHandle {
    pub fn peer_node_id(&self) -> &str {
        &self.shared.info.peer_node_id
    }

    pub fn peer_alias(&self) -> &str {
        &self.shared.info.peer_alias
    }

    pub fn granted_capabilities(&self) -> PeerCapabilities {
        self.shared.info.granted_capabilities
    }

    pub fn rotation_applied(&self) -> bool {
        self.shared.info.rotation_applied
    }

    pub fn shutdown_rx(&self) -> watch::Receiver<bool> {
        self.shared.shutdown_tx.subscribe()
    }

    pub fn is_closed(&self) -> bool {
        *self.shared.shutdown_tx.borrow() || self.shared.tx.is_closed()
    }

    pub fn shutdown(&self) {
        let _ = self.shared.shutdown_tx.send(true);
    }

    fn alloc_stream_id(&self) -> u32 {
        self.shared.next_stream_id.fetch_add(2, Ordering::Relaxed)
    }

    pub(crate) async fn send_response(
        &self,
        channel: MuxChannel,
        stream_id: u32,
        result: Result<Value, String>,
    ) -> Result<(), String> {
        let env = match result {
            Ok(data) => EnvelopeResponse { ok: true, data, error: None },
            Err(error) => EnvelopeResponse { ok: false, data: Value::Null, error: Some(error) },
        };
        let payload = serde_json::to_vec(&env).map_err(|e| e.to_string())?;
        self.shared
            .tx
            .send(MuxFrame { channel, flags: MSG_FLAG_RESPONSE, stream_id, payload })
            .await
            .map_err(|_| "peer link closed".to_string())
    }

    pub(crate) async fn send_tunnel_data(&self, stream_id: u32, data: Vec<u8>) -> Result<(), String> {
        self.shared
            .tx
            .send(MuxFrame { channel: MuxChannel::Tunnel, flags: TUNNEL_FLAG_DATA, stream_id, payload: data })
            .await
            .map_err(|_| "peer link closed".to_string())
    }

    pub(crate) async fn send_tunnel_close(&self, stream_id: u32) {
        self.shared.tunnels.lock().await.remove(&stream_id);
        let _ = self
            .shared
            .tx
            .send(MuxFrame { channel: MuxChannel::Tunnel, flags: TUNNEL_FLAG_CLOSE, stream_id, payload: Vec::new() })
            .await;
    }

    async fn request(
        &self,
        channel: MuxChannel,
        payload: Vec<u8>,
        timeout: Duration,
    ) -> Result<Value, String> {
        let stream_id = self.alloc_stream_id();
        let (tx, rx) = oneshot::channel();
        self.shared.pending.lock().await.insert(stream_id, tx);
        if self
            .shared
            .tx
            .send(MuxFrame { channel, flags: MSG_FLAG_REQUEST, stream_id, payload })
            .await
            .is_err()
        {
            self.shared.pending.lock().await.remove(&stream_id);
            return Err("peer link closed".into());
        }
        match tokio::time::timeout(timeout, rx).await {
            Ok(Ok(res)) => res,
            Ok(Err(_)) => Err("peer link closed".into()),
            Err(_) => {
                self.shared.pending.lock().await.remove(&stream_id);
                Err("peer request timed out".into())
            }
        }
    }

    pub async fn ping(&self, timeout: Duration) -> Result<u64, String> {
        let payload = serde_json::to_vec(&ControlMsg::Ping { ts_ms: now_ms() })
            .map_err(|e| e.to_string())?;
        let val = self.request(MuxChannel::Control, payload, timeout).await?;
        Ok(val["rtt_ms"].as_u64().unwrap_or(0))
    }

    pub async fn rpc(&self, method: &str, params: Value, timeout: Duration) -> Result<Value, String> {
        let payload = serde_json::to_vec(&RpcRequest {
            method: method.to_string(),
            params,
        })
        .map_err(|e| e.to_string())?;
        self.request(MuxChannel::Rpc, payload, timeout).await
    }

    pub async fn send_msg(
        &self,
        target: &str,
        sender: &str,
        text: &str,
        timeout: Duration,
    ) -> Result<Value, String> {
        self.send_msg_with_meta(target, sender, text, MsgEnvelopeMeta::default(), timeout)
            .await
    }

    pub async fn send_msg_with_meta(
        &self,
        target: &str,
        sender: &str,
        text: &str,
        meta: MsgEnvelopeMeta,
        timeout: Duration,
    ) -> Result<Value, String> {
        let payload = serde_json::to_vec(&MsgRequest {
            target: target.to_string(),
            sender: sender.to_string(),
            text: text.to_string(),
            meta,
        })
        .map_err(|e| e.to_string())?;
        self.request(MuxChannel::Msg, payload, timeout).await
    }

    pub async fn exec_shell(
        &self,
        command: &[String],
        cwd: Option<&str>,
        stdin: Option<&[u8]>,
        timeout: Duration,
    ) -> Result<ShellOutput, String> {
        let payload = serde_json::to_vec(&ShellRequest {
            command: command.to_vec(),
            cwd: cwd.map(str::to_string),
            stdin_b64: stdin.map(super::b64_encode),
        })
        .map_err(|e| e.to_string())?;
        let val = self.request(MuxChannel::Shell, payload, timeout).await?;
        serde_json::from_value(val).map_err(|e| format!("invalid shell output: {e}"))
    }

    /// Open a bidirectional loopback TCP/HTTP callback tunnel to `remote_loopback_port`.
    pub async fn open_tunnel(
        &self,
        remote_loopback_port: u16,
    ) -> Result<(u32, mpsc::Receiver<TunnelEvent>), String> {
        if remote_loopback_port == 0 {
            return Err("remote tunnel port must be non-zero".into());
        }
        let stream_id = self.alloc_stream_id();
        let (tun_tx, tun_rx) = mpsc::channel(MUX_QUEUE_CAP);
        self.shared.tunnels.lock().await.insert(stream_id, tun_tx);
        if self
            .shared
            .tx
            .send(MuxFrame {
                channel: MuxChannel::Tunnel,
                flags: TUNNEL_FLAG_OPEN,
                stream_id,
                payload: remote_loopback_port.to_be_bytes().to_vec(),
            })
            .await
            .is_err()
        {
            self.shared.tunnels.lock().await.remove(&stream_id);
            return Err("peer link closed".into());
        }
        Ok((stream_id, tun_rx))
    }
}
