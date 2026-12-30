//! Opt-in sparse behavioral sidecar (`<id>.fbeh`) and live multiplexed channel bridge for
//! Backmux recordings (`TIMING.md` §T2, `#189`).
//!
//! Ordinary local effects run `BehaviorAttachment::Detached` and emit 0 behavioral bytes.
//! Behavioral records live strictly outside PTY bytes, VT opcodes, and `<id>.pinot` cells so
//! legacy Pinot players ignore the sidecar cleanly and terminal search/copy remain identical.
#[path = "behavior_sidecar_codec.rs"]
mod codec;
pub use codec::{decode_sidecar_chunks, encode_sidecar_chunk};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};

pub const SIDECAR_MAGIC: [u8; 4] = *b"FBEH";
pub const SIDECAR_VERSION: u16 = 1;
pub const SIDECAR_SEMANTICS_VERSION: u32 = 1;
pub const SIDECAR_BEAT_NS: u64 = 62_500_000;

/// Opt-in behavioral attachment policy for a Backmux recording/console session (`§T2`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum BehaviorAttachment {
    /// Ordinary local effects: 0 behavioral bytes recorded or transmitted.
    #[default]
    Detached,
    /// Opt-in sparse sidecar (`<id>.fbeh`) and/or live multiplexed channel attached.
    Attached,
    /// Effects presentation suppressed; 0 behavioral bytes recorded; terminal capture unchanged.
    Suppressed,
}

/// Durable identity key surviving physical file splits, reconnects, and retransmits (`§T2`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct SidecarKey {
    pub session_id: u64,
    pub stream_epoch: u64,
    pub sequence: u64,
}

/// Minimal Backmux sidecar record envelope matching FluiTTY's 4 §T2 record tags.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SidecarRecord {
    StreamStart {
        timeline_id: u64,
        semantics_version: u32,
        package_digests: BTreeMap<String, String>,
        asset_digests: BTreeMap<String, String>,
        cols: u16,
        rows: u16,
        rng_seed: u64,
    },
    ActiveInput {
        effective_step: u64,
        kind: String,
        payload_json: String,
        source_revision: Option<u64>,
        atomic_group: Option<u64>,
    },
    Progress {
        last_contiguous_seq: u64,
        committed_ns: u64,
        required_terminal_beat: u64,
    },
    Checkpoint {
        cut_ns: u64,
        cut_tick: u64,
        pre_boundary_input: bool,
        simulation_digest: String,
        payload_bytes: Vec<u8>,
    },
}

impl SidecarRecord {
    pub const fn tag(&self) -> u8 {
        match self {
            Self::StreamStart { .. } => 0,
            Self::ActiveInput { .. } => 1,
            Self::Progress { .. } => 2,
            Self::Checkpoint { .. } => 3,
        }
    }

    pub(crate) fn to_json_bytes(&self) -> Result<Vec<u8>, String> {
        let v = match self {
            Self::StreamStart {
                timeline_id,
                semantics_version,
                package_digests,
                asset_digests,
                cols,
                rows,
                rng_seed,
            } => json!({
                "kind": "StreamStart",
                "timeline_id": timeline_id,
                "semantics_version": semantics_version,
                "package_digests": package_digests,
                "asset_digests": asset_digests,
                "cols": cols,
                "rows": rows,
                "rng_seed": rng_seed,
            }),
            Self::ActiveInput {
                effective_step,
                kind,
                payload_json,
                source_revision,
                atomic_group,
            } => json!({
                "kind": "ActiveInput",
                "effective_step": effective_step,
                "input_kind": kind,
                "payload_json": payload_json,
                "source_revision": source_revision,
                "atomic_group": atomic_group,
            }),
            Self::Progress {
                last_contiguous_seq,
                committed_ns,
                required_terminal_beat,
            } => json!({
                "kind": "Progress",
                "last_contiguous_seq": last_contiguous_seq,
                "committed_ns": committed_ns,
                "required_terminal_beat": required_terminal_beat,
            }),
            Self::Checkpoint {
                cut_ns,
                cut_tick,
                pre_boundary_input,
                simulation_digest,
                payload_bytes,
            } => json!({
                "kind": "Checkpoint",
                "cut_ns": cut_ns,
                "cut_tick": cut_tick,
                "pre_boundary_input": pre_boundary_input,
                "simulation_digest": simulation_digest,
                "payload_bytes": payload_bytes,
            }),
        };
        serde_json::to_vec(&v).map_err(|e| e.to_string())
    }

    pub(crate) fn from_json_bytes(raw: &[u8]) -> Result<Self, String> {
        let v: Value = serde_json::from_slice(raw).map_err(|e| e.to_string())?;
        let obj = v
            .as_object()
            .ok_or_else(|| "expected JSON object".to_string())?;
        let kind = obj
            .get("kind")
            .and_then(Value::as_str)
            .ok_or_else(|| "missing record kind".to_string())?;
        let req_u64 = |k: &str| {
            obj.get(k)
                .and_then(Value::as_u64)
                .ok_or_else(|| format!("missing u64 {k}"))
        };
        let map_str = |k: &str| -> BTreeMap<String, String> {
            obj.get(k)
                .and_then(Value::as_object)
                .map(|m| {
                    m.iter()
                        .filter_map(|(mk, mv)| mv.as_str().map(|s| (mk.clone(), s.to_string())))
                        .collect()
                })
                .unwrap_or_default()
        };
        match kind {
            "StreamStart" => Ok(Self::StreamStart {
                timeline_id: req_u64("timeline_id")?,
                semantics_version: req_u64("semantics_version")? as u32,
                package_digests: map_str("package_digests"),
                asset_digests: map_str("asset_digests"),
                cols: req_u64("cols")? as u16,
                rows: req_u64("rows")? as u16,
                rng_seed: req_u64("rng_seed")?,
            }),
            "ActiveInput" => Ok(Self::ActiveInput {
                effective_step: req_u64("effective_step")?,
                kind: obj
                    .get("input_kind")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_string(),
                payload_json: obj
                    .get("payload_json")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_string(),
                source_revision: obj.get("source_revision").and_then(Value::as_u64),
                atomic_group: obj.get("atomic_group").and_then(Value::as_u64),
            }),
            "Progress" => Ok(Self::Progress {
                last_contiguous_seq: req_u64("last_contiguous_seq")?,
                committed_ns: req_u64("committed_ns")?,
                required_terminal_beat: req_u64("required_terminal_beat")?,
            }),
            "Checkpoint" => Ok(Self::Checkpoint {
                cut_ns: req_u64("cut_ns")?,
                cut_tick: req_u64("cut_tick")?,
                pre_boundary_input: obj
                    .get("pre_boundary_input")
                    .and_then(Value::as_bool)
                    .unwrap_or(false),
                simulation_digest: obj
                    .get("simulation_digest")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_string(),
                payload_bytes: obj
                    .get("payload_bytes")
                    .and_then(Value::as_array)
                    .map(|a| {
                        a.iter()
                            .filter_map(|x| x.as_u64().map(|n| n as u8))
                            .collect()
                    })
                    .unwrap_or_default(),
            }),
            other => Err(format!("unknown record kind {other}")),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OrderedSidecarRecord {
    pub key: SidecarKey,
    pub beat: u64,
    pub offset_ns: u64,
    pub record: SidecarRecord,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MultiplexPacket {
    pub channel_id: u16,
    pub session_id: u64,
    pub stream_epoch: u64,
    pub body: Vec<u8>,
}

/// Explicit playback status so missing/incompatible behavior never blocks terminal replay (`§T2`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SidecarPlaybackStatus {
    Active {
        record_count: usize,
    },
    Disabled,
    MissingTrack {
        path: PathBuf,
    },
    MissingPackage {
        name: String,
        expected_digest: String,
    },
    IncompatibleSemantics {
        found: u32,
        supported: u32,
    },
    CorruptTrack {
        reason: String,
    },
}

impl SidecarPlaybackStatus {
    pub const fn terminal_playback_continues(&self) -> bool {
        true
    }
}

/// Resolve the sibling `<id>.fbeh` behavioral sidecar path outside `<id>.pinot`.
pub fn sidecar_path_for_pinot(pinot_path: &Path) -> PathBuf {
    pinot_path.with_extension("fbeh")
}

/// Opt-in sidecar recorder attached to a recording archive path.
pub struct SidecarRecorder {
    mode: BehaviorAttachment,
    sidecar_path: Option<PathBuf>,
    session_id: u64,
    stream_epoch: u64,
    channel_id: u16,
    next_seq: u64,
    bytes_written: u64,
    pending: Vec<OrderedSidecarRecord>,
}

impl SidecarRecorder {
    pub fn new(
        mode: BehaviorAttachment,
        pinot_path: Option<&Path>,
        session_id: u64,
        stream_epoch: u64,
        channel_id: u16,
    ) -> Self {
        let sidecar_path = if mode == BehaviorAttachment::Attached {
            pinot_path.map(sidecar_path_for_pinot)
        } else {
            None
        };
        Self {
            mode,
            sidecar_path,
            session_id,
            stream_epoch,
            channel_id,
            next_seq: 1,
            bytes_written: 0,
            pending: Vec::new(),
        }
    }

    pub fn bytes_written(&self) -> u64 {
        self.bytes_written
    }

    pub fn record(&mut self, elapsed_ns: u64, record: SidecarRecord) -> Option<u64> {
        if self.mode != BehaviorAttachment::Attached {
            return None;
        }
        let seq = self.next_seq;
        self.next_seq = self.next_seq.saturating_add(1);
        let beat = elapsed_ns / SIDECAR_BEAT_NS;
        let offset_ns = elapsed_ns % SIDECAR_BEAT_NS;
        self.pending.push(OrderedSidecarRecord {
            key: SidecarKey {
                session_id: self.session_id,
                stream_epoch: self.stream_epoch,
                sequence: seq,
            },
            beat,
            offset_ns,
            record,
        });
        Some(seq)
    }

    /// Flush buffered records to `<id>.fbeh` (and return an identical multiplexed packet).
    /// Returns `Ok(None)` when detached, suppressed, or idle (0 behavioral bytes).
    pub fn flush(&mut self) -> Result<Option<MultiplexPacket>, String> {
        if self.mode != BehaviorAttachment::Attached || self.pending.is_empty() {
            self.pending.clear();
            return Ok(None);
        }
        let batch = std::mem::take(&mut self.pending);
        let bytes = encode_sidecar_chunk(self.session_id, self.stream_epoch, &batch)?;
        if let Some(path) = &self.sidecar_path {
            let mut f = OpenOptions::new()
                .create(true)
                .append(true)
                .open(path)
                .map_err(|e| format!("open sidecar {}: {e}", path.display()))?;
            f.write_all(&bytes)
                .map_err(|e| format!("write sidecar {}: {e}", path.display()))?;
        }
        self.bytes_written = self.bytes_written.saturating_add(bytes.len() as u64);
        Ok(Some(MultiplexPacket {
            channel_id: self.channel_id,
            session_id: self.session_id,
            stream_epoch: self.stream_epoch,
            body: bytes,
        }))
    }
}

/// Inspect & validate an optional `<id>.fbeh` sidecar for playback (`TIMING.md` §T2).
/// Never fails terminal playback: missing, disabled, corrupt, or incompatible behavioral
/// state returns an explicit `SidecarPlaybackStatus` while terminal replay continues.
pub fn open_sidecar_for_playback(
    pinot_path: &Path,
    behavior_enabled: bool,
    available_packages: &BTreeMap<String, String>,
) -> (Vec<OrderedSidecarRecord>, SidecarPlaybackStatus) {
    if !behavior_enabled {
        return (Vec::new(), SidecarPlaybackStatus::Disabled);
    }
    let path = sidecar_path_for_pinot(pinot_path);
    let Ok(bytes) = fs::read(&path) else {
        return (Vec::new(), SidecarPlaybackStatus::MissingTrack { path });
    };
    let records = match decode_sidecar_chunks(&bytes) {
        Ok(r) => r,
        Err(reason) => return (Vec::new(), SidecarPlaybackStatus::CorruptTrack { reason }),
    };
    let Some((ver, pkgs)) = records.iter().find_map(|r| match &r.record {
        SidecarRecord::StreamStart {
            semantics_version,
            package_digests,
            ..
        } => Some((*semantics_version, package_digests)),
        _ => None,
    }) else {
        return (
            Vec::new(),
            SidecarPlaybackStatus::CorruptTrack {
                reason: "missing StreamStart record".into(),
            },
        );
    };
    if ver != SIDECAR_SEMANTICS_VERSION {
        return (
            Vec::new(),
            SidecarPlaybackStatus::IncompatibleSemantics {
                found: ver,
                supported: SIDECAR_SEMANTICS_VERSION,
            },
        );
    }
    for (name, digest) in pkgs {
        if available_packages.get(name) != Some(digest) {
            return (
                Vec::new(),
                SidecarPlaybackStatus::MissingPackage {
                    name: name.clone(),
                    expected_digest: digest.clone(),
                },
            );
        }
    }
    let count = records.len();
    (
        records,
        SidecarPlaybackStatus::Active {
            record_count: count,
        },
    )
}

#[cfg(test)]
#[path = "behavior_sidecar_tests.rs"]
mod tests;
