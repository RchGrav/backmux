//! Shared physical reconstruction for live followers, native playback and web frames.
use super::*;
use behavior_sidecar::{OrderedSidecarRecord, SidecarRecord, SIDECAR_BEAT_NS};
use behavior_sync::{apply_sidecar_record_to_session, LiveBehaviorSync};

pub(super) struct Receiver {
    pub sync: LiveBehaviorSync,
    cursor: Option<(behavior_sidecar::SidecarKey, u64)>,
}

fn engine(
    cols: u16,
    rows: u16,
    seed: u64,
    scheduler: Arc<FluittyScheduler>,
) -> Option<HostEngineSession> {
    if cols == 0 || rows == 0 || usize::from(cols) * usize::from(rows) > 4_194_304 {
        return None;
    }
    HostEngineSession::with_scheduler(
        1,
        ViewProfile {
            cols,
            rows,
            epoch: 1,
            endpoint_id: 1,
            ..Default::default()
        },
        WorldConfig {
            max_particles: 131072,
            world_seed: seed,
            ..Default::default()
        },
        scheduler,
    )
    .ok()
}

impl Receiver {
    pub fn new(sync: LiveBehaviorSync) -> Self {
        Self { sync, cursor: None }
    }

    fn start(&self) -> Option<(u16, u16, u64, u64)> {
        let record = self.sync.record(1)?;
        let SidecarRecord::StreamStart {
            session_id,
            stream_epoch,
            timeline_id,
            semantics_version,
            package_digests,
            world_dims,
            rng_seed,
            ..
        } = &record.record
        else {
            return None;
        };
        if *session_id != record.key.session_id
            || *stream_epoch != record.key.stream_epoch
            || *semantics_version != ENGINE_SEMANTICS_VERSION
            || !package_digests.is_empty()
        {
            return None;
        }
        Some((world_dims.cols, world_dims.rows, *rng_seed, *timeline_id))
    }

    fn restore(
        &self,
        rec: &OrderedSidecarRecord,
        scheduler: Arc<FluittyScheduler>,
    ) -> Option<HostEngineSession> {
        let (cols, rows, seed, _) = self.start()?;
        let cp = rec.record.checkpoint()?;
        if cp.cut_sequence.checked_add(1)? != rec.key.sequence {
            return None;
        }
        let mut session = engine(cols, rows, seed, scheduler.clone())?;
        behavior_source::restore(&mut session, &cp)?;
        // Host canvas dimensions are independent from the restored world.
        let viewport = session.world().viewport();
        if viewport != (cols, rows) {
            session = engine(viewport.0, viewport.1, seed, scheduler)?;
            behavior_source::restore(&mut session, &cp)?;
        }
        if session.world().primary_clock().to_phase_clock() != cp.clock_phase
            || session.world().rng_streams_snapshot() != cp.rng_state
            || session.simulation_digest() != cp.simulation_digest
        {
            return None;
        }
        Some(session)
    }

    /// A live cursor can only extend its committed prefix. Every arbitrary seek
    /// starts with a fresh canvas and world, even on a repeated or reverse cut.
    pub fn replay(
        &mut self,
        session: &mut HostEngineSession,
        target: u64,
        live: bool,
    ) -> Option<(u64, usize)> {
        if target > self.sync.committed_ns() {
            return None;
        }
        let cp = self.sync.checkpoint_at(target)?;
        let SidecarRecord::Checkpoint { cut_ns, .. } = cp.record else {
            return None;
        };
        let mut sequence = cp.key.sequence;
        let mut count = 0;
        let mut now = cut_ns;
        if let Some((_, seq)) = self.cursor.take().filter(|(key, _)| {
            live && *key == cp.key && session.world().primary_clock().sim_time_ns() <= target
        }) {
            sequence = seq;
            now = session.world().primary_clock().sim_time_ns();
        } else {
            *session = self.restore(cp, session.world().scheduler().clone())?;
        }
        while let Some(rec) = self.sync.record(sequence.checked_add(1)?) {
            let ns = rec
                .beat
                .checked_mul(SIDECAR_BEAT_NS)?
                .checked_add(rec.offset_ns)?;
            match &rec.record {
                SidecarRecord::ActiveInput { payload_json, .. } => {
                    let value = serde_json::from_str::<serde_json::Value>(payload_json).ok()?;
                    // Acquisition and enqueue instants differ for timed waypoints.
                    let applied = value
                        .get("EnvironmentValue")
                        .or_else(|| value.get("PointerPath"))?
                        .get("applied_ns")
                        .and_then(|v| v.as_u64())
                        .unwrap_or(ns);
                    if ns > target
                        && !(live && value.get("PointerPath").is_some() && applied <= target)
                    {
                        break;
                    }
                    if applied > target {
                        return None;
                    }
                    if applied > now {
                        session.world_mut().step_ns(applied - now);
                        now = applied;
                    }
                    if !apply_sidecar_record_to_session(session, rec) {
                        return None;
                    }
                    count += 1;
                }
                SidecarRecord::Progress {
                    committed_ns,
                    simulation_digest,
                    ..
                } => {
                    if *committed_ns > target {
                        break;
                    }
                    if *committed_ns > now {
                        session.world_mut().step_ns(*committed_ns - now);
                        now = *committed_ns;
                    }
                    if *committed_ns == target
                        && simulation_digest.as_ref().is_some_and(|expected| {
                            session.simulation_digest().to_hex() != *expected
                        })
                    {
                        return None;
                    }
                }
                SidecarRecord::Checkpoint { .. } => break,
                SidecarRecord::StreamStart { .. } => return None,
            }
            sequence = rec.key.sequence;
        }
        if target > now {
            session.world_mut().step_ns(target - now);
        }
        session.flush_canvas();
        if session.world().primary_clock().sim_time_ns() != target {
            return None;
        }
        self.cursor = Some((cp.key, sequence));
        Some((cut_ns, count))
    }
}

pub(super) struct BehaviorPlayer {
    pub origin_ns: u64,
    receiver: Receiver,
    session: Option<HostEngineSession>,
}

impl BehaviorPlayer {
    pub fn open(records: Vec<OrderedSidecarRecord>) -> Option<Self> {
        let key = records.last()?.key;
        let mut sync =
            LiveBehaviorSync::new(key.session_id, key.stream_epoch, records.len().max(64), 16);
        for record in records {
            if record.key.session_id == key.session_id
                && record.key.stream_epoch == key.stream_epoch
                && !sync.ingest_record(record)
            {
                return None;
            }
        }
        sync.consume_contiguous_through(u64::MAX);
        sync.checkpoint_at(u64::MAX)?;
        let receiver = Receiver::new(sync);
        let (_, _, _, origin_ns) = receiver.start()?;
        Some(Self {
            origin_ns,
            receiver,
            session: None,
        })
    }

    pub fn seek(&mut self, target: u64) -> Option<(u64, usize)> {
        let mut session = match self.session.take() {
            Some(session) => session,
            None => engine(1, 1, 0, shared_host_scheduler())?,
        };
        let cut = self.receiver.replay(&mut session, target, false)?;
        self.session = Some(session);
        Some(cut)
    }

    pub fn render(
        &self,
        out: &mut [BackmuxCell],
        rows: u16,
        cols: u16,
        marks: GetMarks,
    ) -> Option<CanonicalDigest> {
        let session = self.session.as_ref()?;
        let (w, h) = session.world().viewport();
        let mut table = ClusterTable::default();
        let mut base = vec![CellRecord::default(); usize::from(w) * usize::from(h)];
        let indices = || {
            (0..usize::from(rows.min(h))).flat_map(|y| {
                (0..usize::from(cols.min(w)))
                    .map(move |x| (y * usize::from(cols) + x, y * usize::from(w) + x))
            })
        };
        for (i, j) in indices() {
            base[j] = convert(&out[i], marks, SemanticFlags(0), &mut table)?;
        }
        let cells = session.compose_cells(Some(0), h, w, &base, &[], None);
        for (i, j) in indices() {
            if cells[j] != base[j]
                && out[i].width == 1
                && matches!(out[i].ch, 0 | 32)
                && out[i].marks == 0
            {
                write_effect_cell(&mut out[i], cells[j], &base[j]);
            }
        }
        Some(session.simulation_digest())
    }
}

#[cfg(feature = "web")]
pub(crate) fn behavior_frame(bytes: &[u8], target_ns: u64) -> Option<Vec<u8>> {
    let mut player = BehaviorPlayer::open(behavior_sidecar::decode_sidecar_chunks(bytes).ok()?)?;
    let (checkpoint_ns, suffix_count) = player.seek(target_ns)?;
    let session = player.session.as_ref()?;
    let (cols, rows) = session.world().viewport();
    let base = vec![CellRecord::default(); usize::from(cols) * usize::from(rows)];
    let cells: Vec<_> = session
        .compose_cells(Some(0), rows, cols, &base, &[], None)
        .into_iter()
        .enumerate()
        .filter_map(|(i, c)| {
            let GlyphRef::Scalar(ch) = c.glyph else {
                return None;
            };
            let [r, g, b] = c.fg.rgb;
            Some((i, ch as u32, u32::from_be_bytes([0, r, g, b])))
        })
        .collect();
    serde_json::to_vec(&serde_json::json!({
        "target_ns":target_ns.to_string(),"checkpoint_ns":checkpoint_ns.to_string(),"suffix_count":suffix_count,
        "digest":session.simulation_digest().to_hex(),"tick":session.world().primary_clock().current_tick.0.to_string(),
        "cols":cols,"rows":rows,"cells":cells
    })).ok()
}
