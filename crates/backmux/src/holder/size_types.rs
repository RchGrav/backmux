//! Wire & JSON schema types for FluiTTY 1.0 RC2 §6 unified session-broker
//! resize authority (`SizeState`, `SetResolution`, `ProposeSize`, `SizeResult`,
//! `SizeCommitted`).

use serde::{Deserialize, Serialize};

pub const CONSOLE_VIEW_ID: &str = "console";

/// Handshake capability bit enabling `TAG_DN_SIZE_MSG` frames on `<id>.pinot.sock`.
pub const CAPS_WANT_SIZE_MSG: u8 = 1 << 5;
/// Downstream `PNSTRM02` extension tag carrying JSON `SizeStreamMsg`.
pub const TAG_DN_SIZE_MSG: u8 = 0x09;
/// Upstream `PNSTRM02` extension tag carrying JSON `SizeControlCmd`.
pub const TAG_UP_SIZE_CTRL: u8 = 0x49;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "mode", rename_all = "snake_case")]
pub enum SizePolicy {
    Fixed { cols: u16, rows: u16 },
    Fit { controller: Option<String> },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SizeState {
    pub generation: u64,
    pub policy: SizePolicy,
    pub control_epoch: u64,
    pub size_revision: u64,
    pub committed_cols: u16,
    pub committed_rows: u16,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pixel_width: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pixel_height: Option<u32>,
    pub source_seq: u64,
}

impl SizeState {
    pub fn is_controller(&self, view_id: &str) -> bool {
        matches!(&self.policy, SizePolicy::Fit { controller: Some(c) } if c == view_id)
    }

    pub fn is_fixed(&self) -> bool {
        matches!(self.policy, SizePolicy::Fixed { .. })
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "mode", rename_all = "snake_case")]
pub enum SetResolutionTarget {
    Fixed {
        cols: u16,
        rows: u16,
        #[serde(default)]
        pixel_width: Option<u32>,
        #[serde(default)]
        pixel_height: Option<u32>,
    },
    Fit {
        #[serde(default)]
        view_id: String,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SetResolution {
    #[serde(default)]
    pub session_generation: Option<u64>,
    pub request_id: u64,
    pub target: SetResolutionTarget,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProposeSize {
    #[serde(default)]
    pub session_generation: Option<u64>,
    #[serde(default)]
    pub view_id: String,
    pub epoch: u64,
    pub request_id: u64,
    pub cols: u16,
    pub rows: u16,
    #[serde(default)]
    pub pixel_width: Option<u32>,
    #[serde(default)]
    pub pixel_height: Option<u32>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SizeResultStatus {
    Applied,
    Unchanged,
    Superseded,
    Stale,
    Observer,
    Failed,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SizeResult {
    pub view_id: String,
    pub request_id: u64,
    pub status: SizeResultStatus,
    pub control_epoch: u64,
    pub effective_cols: u16,
    pub effective_rows: u16,
    pub size_revision: u64,
    pub is_pty: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub diagnostic: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SizeCommitted {
    pub generation: u64,
    pub size_revision: u64,
    pub control_epoch: u64,
    pub cols: u16,
    pub rows: u16,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pixel_width: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pixel_height: Option<u32>,
    pub source_seq: u64,
    pub is_pty: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum SizeControlCmd {
    BindView {
        view_id: String,
        #[serde(default)]
        claim_fit: bool,
    },
    SetResolution(SetResolution),
    ProposeSize(ProposeSize),
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum SizeStreamMsg {
    ViewBound { view_id: String },
    SizeState(SizeState),
    SizeResult(SizeResult),
    SizeCommitted(SizeCommitted),
}

impl SizeStreamMsg {
    pub fn encode_wire_packet(&self) -> Vec<u8> {
        let payload = serde_json::to_vec(self).unwrap_or_default();
        encode_ext_packet(TAG_DN_SIZE_MSG, &payload)
    }
}

impl SizeControlCmd {
    pub fn encode_wire_packet(&self) -> Vec<u8> {
        let payload = serde_json::to_vec(self).unwrap_or_default();
        encode_ext_packet(TAG_UP_SIZE_CTRL, &payload)
    }
}

pub fn encode_ext_packet(tag_byte: u8, payload: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(payload.len() + 10);
    out.push(tag_byte);
    let mut n = payload.len() as u64;
    loop {
        let mut b = (n & 0x7f) as u8;
        n >>= 7;
        if n != 0 {
            b |= 0x80;
        }
        out.push(b);
        if n == 0 {
            break;
        }
    }
    out.extend_from_slice(payload);
    out
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PendingResizeTicket {
    pub ticket_id: u64,
    pub view_id: String,
    pub request_id: u64,
    pub control_epoch: u64,
    pub cols: u16,
    pub rows: u16,
    pub pixel_width: Option<u32>,
    pub pixel_height: Option<u32>,
    pub by_agent: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AuthorityStep {
    pub superseded: Option<SizeResult>,
    pub immediate_result: Option<SizeResult>,
    pub broadcast_state: Option<SizeState>,
    pub pending_ticket: Option<PendingResizeTicket>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TicketCompletion {
    pub result: SizeResult,
    pub state: SizeState,
    pub committed: Option<SizeCommitted>,
}
