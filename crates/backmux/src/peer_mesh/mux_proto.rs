//! Protocol frame, channel, and wire-envelope types for `BMPEER01` multiplexing.
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::sync::mpsc;

pub const MUX_QUEUE_CAP: usize = 64;
pub(super) const TUNNEL_FLAG_OPEN: u8 = 1;
pub(super) const TUNNEL_FLAG_DATA: u8 = 2;
pub(super) const TUNNEL_FLAG_CLOSE: u8 = 3;
pub(super) const CONTROL_FLAG_MSG: u8 = 0;
pub(super) const MSG_FLAG_REQUEST: u8 = 0;
pub(super) const MSG_FLAG_RESPONSE: u8 = 1;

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
pub(super) enum ControlMsg {
    Ping { ts_ms: i64 },
    Pong { ts_ms: i64 },
    Close,
}

#[derive(Serialize, Deserialize)]
pub(super) struct RpcRequest {
    pub(super) method: String,
    #[serde(default)]
    pub(super) params: Value,
}

#[derive(Serialize, Deserialize)]
pub(super) struct MsgRequest {
    pub(super) target: String,
    pub(super) sender: String,
    pub(super) text: String,
    #[serde(flatten, default)]
    pub(super) meta: MsgEnvelopeMeta,
}

#[derive(Serialize, Deserialize)]
pub(super) struct ShellRequest {
    pub(super) command: Vec<String>,
    #[serde(default)]
    pub(super) cwd: Option<String>,
    #[serde(default)]
    pub(super) stdin_b64: Option<String>,
}

#[derive(Serialize, Deserialize)]
pub(super) struct EnvelopeResponse {
    pub(super) ok: bool,
    #[serde(default)]
    pub(super) data: Value,
    #[serde(default)]
    pub(super) error: Option<String>,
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
