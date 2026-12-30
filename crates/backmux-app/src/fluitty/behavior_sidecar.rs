//! Opt-in sparse behavioral sidecar (`<id>.fbeh`) and live multiplexed channel bridge for
//! Backmux recordings (`TIMING.md` §T2, `#189`).
//!
//! Uses ONE byte-for-byte identical `FBEH v1` payload schema shared with `fluitty-scene-api`
//! (`{"kind": "StreamStart" | "ActiveInput" | "Progress" | "Checkpoint", ...}`). Ordinary
//! local effects run `BehaviorAttachment::Detached` and emit 0 behavioral bytes.
#[path = "behavior_sidecar_codec.rs"]
mod codec;
#[path = "behavior_sidecar_json.rs"]
mod json_wire;
pub use codec::{decode_sidecar_chunks, encode_sidecar_chunk};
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

/// Canonical `SourceRevision` wire descriptor matching `fluitty_scene_api::SourceRevision`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct WireSourceRevision {
    pub pane_id: u64,
    pub buffer_epoch: u64,
    pub alt_screen: bool,
    pub commit_seq: u64,
    pub output_seq: u64,
}

/// Unified `FBEH v1` record envelope matching `fluitty_scene_api::BehaviorRecord` byte-for-byte.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SidecarRecord {
    StreamStart {
        session_id: u64,
        timeline_id: u64,
        stream_epoch: u64,
        semantics_version: u32,
        package_digests: BTreeMap<String, String>,
        asset_digests: BTreeMap<String, String>,
        cols: u16,
        rows: u16,
        rng_seed: u64,
    },
    ActiveInput {
        sequence: u64,
        beat: u64,
        offset_ns: u64,
        effective_step: u64,
        payload_json: String,
        source_revision: Option<WireSourceRevision>,
        atomic_group: Option<u64>,
    },
    Progress {
        last_contiguous_seq: u64,
        committed_ns: u64,
        required_sources: Vec<WireSourceRevision>,
    },
    Checkpoint {
        cut_ns: u64,
        cut_tick: u64,
        cut_sequence: u64,
        pre_boundary_input: bool,
        source_refs: Vec<WireSourceRevision>,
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

    pub const fn is_attached(&self) -> bool {
        matches!(self.mode, BehaviorAttachment::Attached)
    }

    pub const fn session_id(&self) -> u64 {
        self.session_id
    }

    pub const fn stream_epoch(&self) -> u64 {
        self.stream_epoch
    }

    pub const fn next_sequence(&self) -> u64 {
        self.next_seq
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
    for (name, expected_digest) in pkgs {
        if available_packages.get(name) != Some(expected_digest) {
            return (
                Vec::new(),
                SidecarPlaybackStatus::MissingPackage {
                    name: name.clone(),
                    expected_digest: expected_digest.clone(),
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
