//! Lossless conversion at the FBEH/engine boundary. The world payload stays opaque.
use super::behavior_sidecar::{SidecarRecord, WireClock, WireSourceRevision};
use fluitty_scene_api::*;

impl From<SourceRevision> for WireSourceRevision {
    fn from(r: SourceRevision) -> Self {
        Self {
            pane_id: r.pane_id,
            buffer_epoch: r.buffer_epoch,
            alt_screen: r.alt_screen,
            commit_seq: r.commit_seq,
            output_seq: r.output_seq,
        }
    }
}

impl From<WireSourceRevision> for SourceRevision {
    fn from(r: WireSourceRevision) -> Self {
        Self {
            pane_id: r.pane_id,
            buffer_epoch: r.buffer_epoch,
            alt_screen: r.alt_screen,
            commit_seq: r.commit_seq,
            output_seq: r.output_seq,
        }
    }
}

impl From<RationalPhaseClock> for WireClock {
    fn from(clock: RationalPhaseClock) -> Self {
        Self {
            rate_num: clock.rate_num(),
            rate_den: clock.rate_den(),
            paused: clock.paused(),
            total_steps: clock.total_steps(),
            elapsed_sim_ns: clock.elapsed_sim_ns(),
            remainder: clock.remainder().to_string(),
        }
    }
}

impl From<CheckpointRecord> for SidecarRecord {
    fn from(cp: CheckpointRecord) -> Self {
        Self::Checkpoint {
            cut_ns: cp.cut_ns,
            cut_tick: cp.cut_tick,
            cut_sequence: cp.cut_sequence,
            pre_boundary_input: cp.boundary_phase == BoundaryCutPhase::PreBoundaryInput,
            source_refs: cp.source_refs.into_iter().map(Into::into).collect(),
            clock_phase: cp.clock_phase.into(),
            rng_state: cp.rng_state,
            simulation_digest: cp.simulation_digest.to_hex(),
            payload_bytes: cp.snapshot_payload,
        }
    }
}

impl SidecarRecord {
    pub(super) fn checkpoint(&self) -> Option<CheckpointRecord> {
        let Self::Checkpoint {
            cut_ns,
            cut_tick,
            cut_sequence,
            pre_boundary_input,
            source_refs,
            clock_phase: c,
            rng_state,
            simulation_digest,
            payload_bytes,
        } = self
        else {
            return None;
        };
        if *cut_ns != c.elapsed_sim_ns || *cut_tick != c.total_steps {
            return None;
        }
        Some(CheckpointRecord {
            cut_ns: *cut_ns,
            cut_tick: *cut_tick,
            cut_sequence: *cut_sequence,
            boundary_phase: if *pre_boundary_input {
                BoundaryCutPhase::PreBoundaryInput
            } else {
                BoundaryCutPhase::PostBoundaryInput
            },
            source_refs: source_refs.iter().copied().map(Into::into).collect(),
            clock_phase: RationalPhaseClock::from_state(
                c.rate_num,
                c.rate_den,
                c.paused,
                c.total_steps,
                c.elapsed_sim_ns,
                c.remainder.parse().ok()?,
            )?,
            rng_state: rng_state.clone(),
            simulation_digest: CanonicalDigest::from_hex(simulation_digest)?,
            snapshot_payload: payload_bytes.clone(),
        })
    }
}
