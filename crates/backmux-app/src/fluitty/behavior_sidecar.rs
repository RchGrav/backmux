//! Opt-in sparse behavioral sidecar (`<id>.fbeh`) and live multiplexed channel bridge for
//! Backmux recordings (`TIMING.md` §T2, `#189`).
//!
//! Uses ONE lossless `FBEH v1` payload schema shared byte-for-byte with `fluitty-scene-api`
//! (`{"kind": "StreamStart" | "ActiveInput" | "Progress" | "Checkpoint", ...}`). Ordinary
//! local effects run `BehaviorAttachment::Detached` and emit 0 behavioral bytes.
#[path = "behavior_sidecar_codec.rs"]
mod codec;
#[path = "behavior_sidecar_json.rs"]
mod json_wire;
#[cfg(all(test, feature = "web"))]
pub(crate) use codec::DECODED;
pub use codec::{decode_sidecar_chunks, encode_sidecar_chunk};
use std::collections::{BTreeMap, VecDeque};
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

pub const SIDECAR_MAGIC: [u8; 4] = *b"FBEH";
pub const SIDECAR_VERSION: u16 = 1;
// FBEH framing and checkpoint compatibility evolve independently.
pub const SIDECAR_SEMANTICS_VERSION: u32 = fluitty_scene_api::ENGINE_SEMANTICS_VERSION;
pub const SIDECAR_BEAT_NS: u64 = 62_500_000;
const MAX_QUEUED_LIVE_PACKETS: usize = 64;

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

/// Lossless `RationalPhaseClock` wire state matching `fluitty_scene_api::RationalPhaseClock`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WireClock {
    pub rate_num: u64,
    pub rate_den: u64,
    pub paused: bool,
    pub total_steps: u64,
    pub elapsed_sim_ns: u64,
    pub remainder: String,
}

impl Default for WireClock {
    fn default() -> Self {
        Self {
            rate_num: 240,
            rate_den: 1,
            paused: false,
            total_steps: 0,
            elapsed_sim_ns: 0,
            remainder: "0".into(),
        }
    }
}

/// Lossless `TimeDomainSpec` wire descriptor matching `fluitty_scene_api::TimeDomainSpec`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WireTimeDomain {
    pub domain_id: u32,
    pub name: String,
    pub clock: WireClock,
}

/// Lossless `WorldDimensions` wire descriptor matching `fluitty_scene_api::WorldDimensions`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WireWorldDims {
    pub cols: u16,
    pub rows: u16,
    pub row_start: u16,
    pub row_end: u16,
    pub col_start: u16,
    pub col_end: u16,
    pub cell_px_w: u16,
    pub cell_px_h: u16,
    pub units: String,
}

impl WireWorldDims {
    pub fn terminal_default(cols: u16, rows: u16) -> Self {
        Self {
            cols,
            rows,
            row_start: 0,
            row_end: rows,
            col_start: 0,
            col_end: cols,
            cell_px_w: 8,
            cell_px_h: 16,
            units: "terminal-cells-and-2x4-subpixels".into(),
        }
    }
}

/// Lossless `ArithmeticPolicy` wire descriptor matching `fluitty_scene_api::ArithmeticPolicy`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WireArithmeticPolicy {
    pub float_format: String,
    pub rounding_mode: String,
    pub fma_contraction: bool,
    pub int_overflow: String,
    pub transcendentals: String,
    pub worker_merge_order: String,
}

impl Default for WireArithmeticPolicy {
    fn default() -> Self {
        Self {
            float_format: "ieee754-binary32-binary64".into(),
            rounding_mode: "round-ties-to-even".into(),
            fma_contraction: false,
            int_overflow: "checked-u128-time-saturating-counters".into(),
            transcendentals: "canonical-libm-or-fixed-poly".into(),
            worker_merge_order: "canonical-id-sorted".into(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WirePackageDigest {
    pub name: String,
    pub schema_version: u32,
    pub digest_hex: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WireAssetDigest {
    pub asset_id: String,
    pub kind: String,
    pub version: u32,
    pub digest_hex: String,
}

/// Unified lossless `FBEH v1` record envelope matching `fluitty_scene_api::BehaviorRecord`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SidecarRecord {
    StreamStart {
        session_id: u64,
        timeline_id: u64,
        stream_epoch: u64,
        semantics_version: u32,
        package_digests: Vec<WirePackageDigest>,
        asset_digests: Vec<WireAssetDigest>,
        world_dims: WireWorldDims,
        arithmetic_policy: WireArithmeticPolicy,
        time_domains: Vec<WireTimeDomain>,
        rng_algorithm: String,
        rng_seed: u64,
        rng_streams: BTreeMap<String, [u64; 4]>,
    },
    ActiveInput {
        sequence: u64,
        beat: u64,
        offset_ns: u64,
        precision: String,
        target_json: String,
        effective_step: u64,
        phase_remainder: String,
        payload_json: String,
        source_revision: Option<WireSourceRevision>,
        atomic_group: Option<u64>,
    },
    Progress {
        /// Optional on engine-only FBEH v1 streams. The host verifies exact replay cuts.
        simulation_digest: Option<String>,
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
        clock_phase: WireClock,
        rng_state: BTreeMap<String, [u64; 4]>,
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

    /// Convenience builder for a default 240 Hz `StreamStart` record.
    pub fn stream_start_default(
        session_id: u64,
        timeline_id: u64,
        stream_epoch: u64,
        cols: u16,
        rows: u16,
        rng_seed: u64,
        pkgs: BTreeMap<String, String>,
    ) -> Self {
        Self::StreamStart {
            session_id,
            timeline_id,
            stream_epoch,
            semantics_version: SIDECAR_SEMANTICS_VERSION,
            package_digests: pkgs
                .into_iter()
                .map(|(name, digest_hex)| WirePackageDigest {
                    name,
                    schema_version: 1,
                    digest_hex,
                })
                .collect(),
            asset_digests: Vec::new(),
            world_dims: WireWorldDims::terminal_default(cols, rows),
            arithmetic_policy: WireArithmeticPolicy::default(),
            time_domains: vec![WireTimeDomain {
                domain_id: 0,
                name: "primary".into(),
                clock: WireClock::default(),
            }],
            rng_algorithm: "xoshiro256ss-splitmix64-v1".into(),
            rng_seed,
            rng_streams: BTreeMap::new(),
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

/// Opt-in sidecar recorder attached to a recording archive path and live multiplexed packet queue.
pub struct SidecarRecorder {
    mode: BehaviorAttachment,
    sidecar_path: Option<PathBuf>,
    session_id: u64,
    stream_epoch: u64,
    channel_id: u16,
    next_seq: u64,
    bytes_written: u64,
    pending: Vec<OrderedSidecarRecord>,
    queued_packets: VecDeque<MultiplexPacket>,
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
            queued_packets: VecDeque::new(),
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
    pub fn queued_packet_count(&self) -> usize {
        self.queued_packets.len()
    }
    pub fn pending_record_count(&self) -> usize {
        self.pending.len()
    }
    pub fn peek_packet_len(&self) -> Option<usize> {
        self.queued_packets.front().map(|p| p.body.len())
    }
    pub fn drain_packet(&mut self) -> Option<MultiplexPacket> {
        self.queued_packets.pop_front()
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

    /// Flush buffered records to `<id>.fbeh`, enqueue the live `MultiplexPacket` (bounded),
    /// and return a clone. Returns `Ok(None)` when detached, suppressed, or idle (0 bytes).
    /// Under live queue backpressure (`queued_packets.len() >= MAX_QUEUED_LIVE_PACKETS`),
    /// returns an explicit `Err` BEFORE mutating `pending`, disk, or `queued_packets` so
    /// committed live packets are never silently evicted or lost.
    pub fn flush(&mut self) -> Result<Option<MultiplexPacket>, String> {
        if self.mode != BehaviorAttachment::Attached || self.pending.is_empty() {
            self.pending.clear();
            return Ok(None);
        }
        if self.queued_packets.len() >= MAX_QUEUED_LIVE_PACKETS {
            return Err(format!(
                "live behavior packet queue full ({MAX_QUEUED_LIVE_PACKETS}): backpressure, drain queued packets before flushing"
            ));
        }
        let batch = std::mem::take(&mut self.pending);
        let bytes = encode_sidecar_chunk(self.session_id, self.stream_epoch, &batch)?;
        if let Some(path) = &self.sidecar_path {
            // Checkpoints can include source glyphs from the terminal.
            let mut f = OpenOptions::new()
                .mode(0o600)
                .create(true)
                .append(true)
                .open(path)
                .map_err(|e| format!("open sidecar {}: {e}", path.display()))?;
            f.write_all(&bytes)
                .map_err(|e| format!("write sidecar {}: {e}", path.display()))?;
        }
        self.bytes_written = self.bytes_written.saturating_add(bytes.len() as u64);
        let pkt = MultiplexPacket {
            channel_id: self.channel_id,
            session_id: self.session_id,
            stream_epoch: self.stream_epoch,
            body: bytes,
        };
        self.queued_packets.push_back(pkt.clone());
        Ok(Some(pkt))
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
    for pkg in pkgs {
        if available_packages.get(&pkg.name) != Some(&pkg.digest_hex) {
            return (
                Vec::new(),
                SidecarPlaybackStatus::MissingPackage {
                    name: pkg.name.clone(),
                    expected_digest: pkg.digest_hex.clone(),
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
