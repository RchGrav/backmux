//! T3 (#190): Backmux Pinot5 + `.fbeh` behavioral live sync, reconnect by `(epoch, sequence)`,
//! checkpoint seek, reverse replay across irreversible cuts, and JS-safe browser rational
//! clock parity across the 4-minute (`3,840`-beat) boundary (`TIMING.md` §T3).
use super::behavior_sidecar::{
    decode_sidecar_chunks, MultiplexPacket, OrderedSidecarRecord, SidecarKey, SidecarRecord,
    SIDECAR_BEAT_NS,
};
use std::collections::{BTreeMap, VecDeque};

/// Live sync status between Backmux's Pinot5 terminal stream and `.fbeh` behavioral channel.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LiveSyncStatus {
    Synced {
        presentable_ns: u64,
    },
    Lagging {
        terminal_ns: u64,
        behavior_ns: u64,
        withhold_fx: bool,
    },
    GapDetected {
        stream_epoch: u64,
        missing_start: u64,
        missing_end: u64,
        withhold_fx: bool,
    },
}

impl LiveSyncStatus {
    /// Live terminal input & Pinot5 presentation remain responsive regardless of FX lag (`§T3`).
    pub const fn terminal_responsive(&self) -> bool {
        true
    }
}

/// Reconnect resume request keyed by `(session_id, stream_epoch, last_contiguous_seq)`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ResumeRequest {
    pub session_id: u64,
    pub stream_epoch: u64,
    pub last_contiguous_seq: u64,
    pub missing_ranges: Vec<(u64, u64)>,
}

/// Reconstructed seek/reverse cut connecting a Pinot5 terminal beat to a behavioral checkpoint.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReconstructedCut {
    pub target_ns: u64,
    pub terminal_beat: u64,
    pub checkpoint_cut_ns: u64,
    pub checkpoint_digest: String,
    pub suffix_sequences: Vec<u64>,
    pub cache_hit: bool,
}

/// Backmux T3 stream synchronizer managing Pinot5 + behavioral sidecar/channel cuts (`§T3`).
pub struct LiveBehaviorSync {
    session_id: u64,
    stream_epoch: u64,
    max_queue: usize,
    max_recent_cache: usize,
    terminal_ns: u64,
    known_silent_ns: u64,
    last_contiguous_seq: u64,
    records: BTreeMap<SidecarKey, OrderedSidecarRecord>,
    recent_checkpoints: VecDeque<OrderedSidecarRecord>,
    duplicate_drops: u64,
    clock_offset_ns: i64,
    jitter_ns: u64,
    pacing_samples: u64,
}

impl LiveBehaviorSync {
    pub fn new(
        session_id: u64,
        stream_epoch: u64,
        max_queue: usize,
        max_recent_cache: usize,
    ) -> Self {
        Self {
            session_id,
            stream_epoch,
            max_queue: max_queue.max(16),
            max_recent_cache: max_recent_cache.max(1),
            terminal_ns: 0,
            known_silent_ns: 0,
            last_contiguous_seq: 0,
            records: BTreeMap::new(),
            recent_checkpoints: VecDeque::new(),
            duplicate_drops: 0,
            clock_offset_ns: 0,
            jitter_ns: 0,
            pacing_samples: 0,
        }
    }

    pub fn advance_terminal_ns(&mut self, committed_ns: u64) {
        self.terminal_ns = self.terminal_ns.max(committed_ns);
    }

    pub fn duplicate_drops(&self) -> u64 {
        self.duplicate_drops
    }

    /// Display-only jitter & clock-offset estimator (never alters deterministic state).
    pub fn observe_display_timing(&mut self, source_ns: u64, wall_ns: u64) {
        let obs = (wall_ns as i128 - source_ns as i128)
            .clamp(i128::from(i64::MIN), i128::from(i64::MAX)) as i64;
        if self.pacing_samples == 0 {
            self.clock_offset_ns = obs;
            self.jitter_ns = 0;
        } else {
            let diff = obs.abs_diff(self.clock_offset_ns);
            self.clock_offset_ns =
                ((i128::from(self.clock_offset_ns) * 7 + i128::from(obs)) / 8) as i64;
            self.jitter_ns = (self.jitter_ns.saturating_mul(7).saturating_add(diff)) / 8;
        }
        self.pacing_samples = self.pacing_samples.saturating_add(1);
    }

    pub fn display_jitter_ns(&self) -> u64 {
        self.jitter_ns
    }

    pub fn ingest_packet(&mut self, pkt: &MultiplexPacket) -> Result<usize, String> {
        if pkt.session_id != self.session_id {
            return Ok(0);
        }
        let decoded = decode_sidecar_chunks(&pkt.body)?;
        let mut added = 0usize;
        for rec in decoded {
            if self.ingest_record(rec) {
                added += 1;
            }
        }
        Ok(added)
    }

    pub fn ingest_record(&mut self, rec: OrderedSidecarRecord) -> bool {
        if rec.key.session_id != self.session_id {
            return false;
        }
        if rec.key.stream_epoch > self.stream_epoch {
            self.stream_epoch = rec.key.stream_epoch;
        }
        if self.records.contains_key(&rec.key) {
            self.duplicate_drops = self.duplicate_drops.saturating_add(1);
            return false;
        }
        if self.records.len() >= self.max_queue {
            return false;
        }
        if let SidecarRecord::Progress { committed_ns, .. } = &rec.record {
            self.known_silent_ns = self.known_silent_ns.max(*committed_ns);
        }
        if matches!(rec.record, SidecarRecord::Checkpoint { .. }) {
            while self.recent_checkpoints.len() >= self.max_recent_cache {
                self.recent_checkpoints.pop_front();
            }
            self.recent_checkpoints.push_back(rec.clone());
        }
        self.records.insert(rec.key, rec);
        self.recompute_contiguous();
        true
    }

    pub fn resume_request(&self) -> ResumeRequest {
        ResumeRequest {
            session_id: self.session_id,
            stream_epoch: self.stream_epoch,
            last_contiguous_seq: self.last_contiguous_seq,
            missing_ranges: self.missing_ranges(),
        }
    }

    pub fn missing_ranges(&self) -> Vec<(u64, u64)> {
        let mut out = Vec::new();
        let mut expected = self.last_contiguous_seq.saturating_add(1);
        for key in self
            .records
            .keys()
            .filter(|k| k.stream_epoch == self.stream_epoch)
        {
            if key.sequence < expected {
                continue;
            }
            if key.sequence > expected {
                out.push((expected, key.sequence - 1));
            }
            expected = key.sequence.saturating_add(1);
        }
        out
    }

    pub fn sync_status(&self) -> LiveSyncStatus {
        if let Some(&(lo, hi)) = self.missing_ranges().first() {
            return LiveSyncStatus::GapDetected {
                stream_epoch: self.stream_epoch,
                missing_start: lo,
                missing_end: hi,
                withhold_fx: true,
            };
        }
        let beh_ns = self.contiguous_behavior_ns();
        if beh_ns < self.terminal_ns {
            LiveSyncStatus::Lagging {
                terminal_ns: self.terminal_ns,
                behavior_ns: beh_ns,
                withhold_fx: true,
            }
        } else {
            LiveSyncStatus::Synced {
                presentable_ns: beh_ns.min(self.terminal_ns),
            }
        }
    }

    /// Reconstruct a forward or reverse seek cut using the nearest prior checkpoint + ordered suffix.
    pub fn plan_seek_cut(&self, target_ns: u64) -> Result<ReconstructedCut, String> {
        let cached = self
            .recent_checkpoints
            .iter()
            .filter(|r| match &r.record {
                SidecarRecord::Checkpoint { cut_ns, .. } => *cut_ns <= target_ns,
                _ => false,
            })
            .max_by_key(|r| r.key.sequence);
        let indexed = self
            .records
            .values()
            .filter(|r| match &r.record {
                SidecarRecord::Checkpoint { cut_ns, .. } => *cut_ns <= target_ns,
                _ => false,
            })
            .max_by_key(|r| r.key.sequence);

        let (cp_rec, cache_hit) = match (cached, indexed) {
            (Some(c), Some(i)) if c.key.sequence >= i.key.sequence => (c, true),
            (Some(c), None) => (c, true),
            (_, Some(i)) => (i, false),
            (None, None) => return Err(format!("no compatible checkpoint <= {target_ns} ns")),
        };
        let SidecarRecord::Checkpoint {
            cut_ns,
            pre_boundary_input,
            simulation_digest,
            ..
        } = &cp_rec.record
        else {
            return Err("invalid checkpoint entry".into());
        };
        let suffix_sequences: Vec<u64> = self
            .records
            .values()
            .filter(|r| {
                let r_ns = r
                    .beat
                    .saturating_mul(SIDECAR_BEAT_NS)
                    .saturating_add(r.offset_ns);
                let after_cp = if *pre_boundary_input {
                    r.key.sequence >= cp_rec.key.sequence
                } else {
                    r.key.sequence > cp_rec.key.sequence
                };
                after_cp
                    && r.key.sequence <= self.last_contiguous_seq
                    && r_ns <= target_ns
                    && matches!(r.record, SidecarRecord::ActiveInput { .. })
            })
            .map(|r| r.key.sequence)
            .collect();
        Ok(ReconstructedCut {
            target_ns,
            terminal_beat: target_ns / SIDECAR_BEAT_NS,
            checkpoint_cut_ns: *cut_ns,
            checkpoint_digest: simulation_digest.clone(),
            suffix_sequences,
            cache_hit,
        })
    }

    fn recompute_contiguous(&mut self) {
        let mut cur = self.last_contiguous_seq;
        while self.records.contains_key(&SidecarKey {
            session_id: self.session_id,
            stream_epoch: self.stream_epoch,
            sequence: cur + 1,
        }) {
            cur += 1;
        }
        self.last_contiguous_seq = cur;
    }

    fn contiguous_behavior_ns(&self) -> u64 {
        let mut best = self.known_silent_ns;
        for r in self.records.values() {
            if r.key.stream_epoch == self.stream_epoch && r.key.sequence <= self.last_contiguous_seq
            {
                let ns = r
                    .beat
                    .saturating_mul(SIDECAR_BEAT_NS)
                    .saturating_add(r.offset_ns);
                best = best.max(ns);
            }
        }
        best
    }
}

/// Exact integer rational phase evaluation compatible with JS `BigInt` browser viewers
/// (0 drift over 4-minute `3,840`-beat and 24-hour `1,382,400`-beat sessions, `§T1`/`§T3`).
pub fn eval_rational_steps_browser_exact(
    elapsed_ns: u64,
    rate_num: u64,
    rate_den: u64,
) -> (u64, u64, u64, u128) {
    let beat = elapsed_ns / SIDECAR_BEAT_NS;
    let offset_ns = elapsed_ns % SIDECAR_BEAT_NS;
    let d = 1_000_000_000u128 * u128::from(rate_den.max(1));
    let prod = u128::from(elapsed_ns) * u128::from(rate_num.max(1));
    let steps = (prod / d) as u64;
    let rem = prod % d;
    (beat, offset_ns, steps, rem)
}

#[cfg(test)]
#[path = "behavior_sync_tests.rs"]
mod tests;
