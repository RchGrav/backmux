//! T3 (#190): Backmux Pinot5 + `.fbeh` behavioral live sync, reconnect by `(epoch, sequence)`,
//! checkpoint seek, reverse replay across irreversible cuts, and JS-safe browser rational
//! clock parity across the 4-minute (`3,840`-beat) boundary (`TIMING.md` §T3).
use super::behavior_sidecar::{
    decode_sidecar_chunks, MultiplexPacket, OrderedSidecarRecord, SidecarKey, SidecarRecord,
    SIDECAR_BEAT_NS,
};
use fluitty_effects::{EffectControls, EnvironmentReport, SnowSeverity};
use fluitty_host_adapter::HostEngineSession;
use fluitty_scene_api::PointerPhase;
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet, VecDeque};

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
    contiguous_max_ns: u64,
    last_contiguous_seq: u64,
    last_applied_ns: u64,
    applied_keys: BTreeSet<SidecarKey>,
    pending: BTreeMap<SidecarKey, OrderedSidecarRecord>,
    archive: BTreeMap<SidecarKey, OrderedSidecarRecord>,
    dropped_overflow_seqs: BTreeSet<u64>,
    recent_checkpoints: VecDeque<SidecarKey>,
    checkpoints: BTreeMap<(u64, u64), SidecarKey>,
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
            contiguous_max_ns: 0,
            last_contiguous_seq: 0,
            last_applied_ns: 0,
            applied_keys: BTreeSet::new(),
            pending: BTreeMap::new(),
            archive: BTreeMap::new(),
            dropped_overflow_seqs: BTreeSet::new(),
            recent_checkpoints: VecDeque::new(),
            checkpoints: BTreeMap::new(),
            duplicate_drops: 0,
            clock_offset_ns: 0,
            jitter_ns: 0,
            pacing_samples: 0,
        }
    }

    // Only an archive index which checked every sequence before the selected
    // checkpoint may bridge this gap. Live receivers never skip records.
    pub(super) fn begin_indexed_checkpoint(&mut self, rec: &OrderedSidecarRecord) -> Option<()> {
        let SidecarRecord::Checkpoint { cut_sequence, .. } = rec.record else {
            return None;
        };
        if self.last_contiguous_seq != 1
            || self.pending.len() != 1
            || cut_sequence.checked_add(1)? != rec.key.sequence
            || cut_sequence < 1
        {
            return None;
        }
        self.last_contiguous_seq = cut_sequence;
        Some(())
    }

    pub fn advance_terminal_ns(&mut self, committed_ns: u64) {
        self.terminal_ns = self.terminal_ns.max(committed_ns);
    }

    pub fn duplicate_drops(&self) -> u64 {
        self.duplicate_drops
    }

    pub fn pending_len(&self) -> usize {
        self.pending.len()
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

    fn reset_for_epoch(&mut self, new_epoch: u64) {
        self.stream_epoch = new_epoch;
        self.known_silent_ns = 0;
        self.contiguous_max_ns = 0;
        self.last_contiguous_seq = 0;
        self.last_applied_ns = 0;
        self.applied_keys.clear();
        self.pending.clear();
        self.archive.clear();
        self.dropped_overflow_seqs.clear();
        self.recent_checkpoints.clear();
        self.checkpoints.clear();
    }

    pub fn ingest_packet(&mut self, pkt: &MultiplexPacket) -> Result<usize, String> {
        if pkt.session_id != self.session_id || pkt.stream_epoch < self.stream_epoch {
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
        if rec.key.session_id != self.session_id || rec.key.stream_epoch < self.stream_epoch {
            return false;
        }
        if rec.key.stream_epoch > self.stream_epoch {
            self.reset_for_epoch(rec.key.stream_epoch);
        }
        if self.pending.contains_key(&rec.key) || self.archive.contains_key(&rec.key) {
            self.duplicate_drops = self.duplicate_drops.saturating_add(1);
            return false;
        }
        if self.pending.len() >= self.max_queue {
            let can_evict_higher = self
                .pending
                .last_key_value()
                .is_some_and(|(k, _)| k.sequence > rec.key.sequence);
            if can_evict_higher {
                if let Some((evicted_key, _)) = self.pending.pop_last() {
                    self.dropped_overflow_seqs.insert(evicted_key.sequence);
                }
            } else {
                self.dropped_overflow_seqs.insert(rec.key.sequence);
                return false;
            }
        }
        self.dropped_overflow_seqs.remove(&rec.key.sequence);
        self.pending.insert(rec.key, rec);
        self.recompute_contiguous();
        true
    }

    /// Apply contiguous due behavioral records through `target_ns` directly onto a live
    /// `HostEngineSession` / `EngineWorld`, moving consumed records from `pending` -> `archive`.
    pub fn apply_contiguous_to_session(
        &mut self,
        session: &mut HostEngineSession,
        target_ns: u64,
    ) -> Result<(usize, u64), String> {
        let max_seq = self.last_contiguous_seq;
        let due: Vec<OrderedSidecarRecord> = self
            .archive
            .values()
            .chain(self.pending.values())
            .filter(|r| {
                let ns = r
                    .beat
                    .saturating_mul(SIDECAR_BEAT_NS)
                    .saturating_add(r.offset_ns);
                r.key.stream_epoch == self.stream_epoch
                    && r.key.sequence <= max_seq
                    && !self.applied_keys.contains(&r.key)
                    && ns <= target_ns
            })
            .cloned()
            .collect();

        let mut applied_events = 0usize;
        let mut total_ticks = 0u64;
        for rec in due {
            let ev_ns = rec
                .beat
                .saturating_mul(SIDECAR_BEAT_NS)
                .saturating_add(rec.offset_ns);
            if ev_ns > self.last_applied_ns {
                let dt = ev_ns - self.last_applied_ns;
                total_ticks = total_ticks.saturating_add(session.step_ns(dt));
                self.last_applied_ns = ev_ns;
            }
            if apply_sidecar_record_to_session(session, &rec) {
                applied_events += 1;
            }
            self.applied_keys.insert(rec.key);
            if let Some(consumed) = self.pending.remove(&rec.key) {
                self.archive.insert(consumed.key, consumed);
            }
        }
        if target_ns > self.last_applied_ns {
            let dt = target_ns - self.last_applied_ns;
            total_ticks = total_ticks.saturating_add(session.step_ns(dt));
            self.last_applied_ns = target_ns;
        }
        Ok((applied_events, total_ticks))
    }

    /// Move contiguous records `<= target_ns` from bounded `pending` into `archive`,
    /// releasing pending ingress capacity for subsequent live records.
    pub fn consume_contiguous_through(&mut self, target_ns: u64) -> usize {
        let keys: Vec<SidecarKey> = self
            .pending
            .values()
            .filter(|r| {
                let ns = r
                    .beat
                    .saturating_mul(SIDECAR_BEAT_NS)
                    .saturating_add(r.offset_ns);
                r.key.stream_epoch == self.stream_epoch
                    && r.key.sequence <= self.last_contiguous_seq
                    && ns <= target_ns
            })
            .map(|r| r.key)
            .collect();
        let count = keys.len();
        for k in keys {
            if let Some(rec) = self.pending.remove(&k) {
                self.archive.insert(k, rec);
            }
        }
        count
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
        let mut present: BTreeSet<u64> = self
            .pending
            .keys()
            .filter(|k| k.stream_epoch == self.stream_epoch)
            .map(|k| k.sequence)
            .collect();
        let max_p = present.last().copied().unwrap_or(0);
        let max_d = self.dropped_overflow_seqs.last().copied().unwrap_or(0);
        let high = max_p.max(max_d);
        if high <= self.last_contiguous_seq {
            return Vec::new();
        }
        for &s in &self.dropped_overflow_seqs {
            present.remove(&s);
        }
        let mut out = Vec::new();
        let mut expected = self.last_contiguous_seq.saturating_add(1);
        for &s in &present {
            if s < expected {
                continue;
            }
            if s > expected {
                out.push((expected, s - 1));
            }
            expected = s.saturating_add(1);
        }
        if expected <= high {
            out.push((expected, high));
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
        let cp_rec = self
            .checkpoint_at(target_ns)
            .ok_or_else(|| format!("no compatible checkpoint <= {target_ns} ns"))?;
        let cache_hit = self.recent_checkpoints.contains(&cp_rec.key);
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
            .archive
            .values()
            .chain(self.pending.values())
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

    pub(super) fn record(&self, sequence: u64) -> Option<&OrderedSidecarRecord> {
        if sequence > self.last_contiguous_seq {
            return None;
        }
        let key = SidecarKey {
            session_id: self.session_id,
            stream_epoch: self.stream_epoch,
            sequence,
        };
        self.archive.get(&key).or_else(|| self.pending.get(&key))
    }

    pub(super) fn checkpoint_at(&self, target_ns: u64) -> Option<&OrderedSidecarRecord> {
        let (_, key) = self
            .checkpoints
            .range(..=(target_ns, u64::MAX))
            .next_back()?;
        self.record(key.sequence)
    }

    pub(super) fn committed_ns(&self) -> u64 {
        self.known_silent_ns.max(
            self.checkpoints
                .last_key_value()
                .map_or(0, |((ns, _), _)| *ns),
        )
    }

    fn recompute_contiguous(&mut self) {
        let mut cur = self.last_contiguous_seq;
        loop {
            let key = SidecarKey {
                session_id: self.session_id,
                stream_epoch: self.stream_epoch,
                sequence: cur + 1,
            };
            let rec_opt = self.pending.get(&key).or_else(|| self.archive.get(&key));
            let Some(rec) = rec_opt else {
                break;
            };
            let ns = rec
                .beat
                .saturating_mul(SIDECAR_BEAT_NS)
                .saturating_add(rec.offset_ns);
            self.contiguous_max_ns = self.contiguous_max_ns.max(ns);
            if let SidecarRecord::Progress { committed_ns, .. } = &rec.record {
                self.known_silent_ns = self.known_silent_ns.max(*committed_ns);
            }
            if let SidecarRecord::Checkpoint { cut_ns, .. } = &rec.record {
                self.checkpoints.insert((*cut_ns, key.sequence), key);
                if self.recent_checkpoints.len() >= self.max_recent_cache {
                    self.recent_checkpoints.pop_front();
                }
                self.recent_checkpoints.push_back(key);
            }
            cur += 1;
        }
        self.last_contiguous_seq = cur;
    }

    pub fn contiguous_behavior_ns(&self) -> u64 {
        self.known_silent_ns.max(self.contiguous_max_ns)
    }
}

pub(super) fn apply_sidecar_record_to_session(
    session: &mut HostEngineSession,
    rec: &OrderedSidecarRecord,
) -> bool {
    let SidecarRecord::ActiveInput { payload_json, .. } = &rec.record else {
        return false;
    };
    let Ok(val) = serde_json::from_str::<Value>(payload_json) else {
        return false;
    };
    if let Some(env) = val.get("EnvironmentValue").and_then(Value::as_object) {
        if let Some(report) = env.get("report") {
            let Ok(report) = serde_json::from_value(report.clone()) else {
                return false;
            };
            session.apply_environment_report(&report);
            return true;
        }
        let severity = match env
            .get("severity_code")
            .and_then(Value::as_u64)
            .unwrap_or(0)
        {
            1 => SnowSeverity::Light,
            2 => SnowSeverity::Heavy,
            3 => SnowSeverity::Blizzard,
            _ => SnowSeverity::default(),
        };
        let report = EnvironmentReport {
            ambient_c: env.get("ambient_c").and_then(Value::as_f64).unwrap_or(-2.0) as f32,
            wind_x: env.get("wind_x").and_then(Value::as_f64).unwrap_or(0.0) as f32,
            precip_rate_scale: env
                .get("precip_rate_scale")
                .and_then(Value::as_f64)
                .unwrap_or(0.0) as f32,
            snow_severity: severity,
            ..Default::default()
        };
        session.apply_environment_report(&report);
        return true;
    }
    if let Some(pp) = val.get("PointerPath").and_then(Value::as_object) {
        let beat_base = rec.beat.saturating_mul(SIDECAR_BEAT_NS);
        if let Some(wps) = pp.get("waypoints").and_then(Value::as_array) {
            for wp in wps {
                let off = wp.get("offset_ns").and_then(Value::as_u64).unwrap_or(0);
                let col = wp.get("col").and_then(Value::as_f64).unwrap_or(0.0) as f32;
                let row = wp.get("row").and_then(Value::as_f64).unwrap_or(0.0) as f32;
                let is_sec = wp
                    .get("is_secondary")
                    .and_then(Value::as_bool)
                    .unwrap_or(true);
                let phase = match wp.get("phase").and_then(Value::as_str).unwrap_or("Move") {
                    "Down" => PointerPhase::Down,
                    "Drag" => PointerPhase::Drag,
                    "Up" => PointerPhase::Up,
                    _ => PointerPhase::Move,
                };
                let stamp_ms = beat_base.saturating_add(off) / 1_000_000;
                session.handle_pointer_event_timed(is_sec, phase, col, row, stamp_ms);
            }
            return true;
        }
    }
    false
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
    let num = u128::from(elapsed_ns) * u128::from(rate_num.max(1));
    let steps = (num / d) as u64;
    let rem = num % d;
    (beat, offset_ns, steps, rem)
}

#[cfg(test)]
#[path = "behavior_sync_tests.rs"]
mod tests;
