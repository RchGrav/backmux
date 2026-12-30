//! The pinned engine restores the support map but expects the host to supply the
//! source glyphs used to rebind it when the next environment report arrives.
use super::*;

// Store only the seed inputs consumed by the adapter, resolving local cluster
// handles to their base scalar. Keep the snapshot directly engine-decodable.
type Seed = (usize, char, u8, u8, [u8; 3]);

impl Scene {
    fn seed(&self, i: usize) -> Option<Seed> {
        let c = self.source.cells.get(i)?;
        let ch = match c.glyph {
            GlyphRef::Blank => '\0',
            GlyphRef::Scalar(ch) => ch,
            GlyphRef::Cluster(id) => self.source.clusters.get(id)?.base,
        };
        Some((i, ch, c.width, c.semantic.0, c.fg.rgb))
    }

    pub(super) fn record_source_edits(&mut self, indices: &[usize], elapsed_ms: u64) -> Option<()> {
        let edits: Vec<_> = indices
            .iter()
            .map(|&i| self.seed(i))
            .collect::<Option<_>>()?;
        let now = self.engine.world().sim_time_ns();
        let payload = serde_json::json!({"LayoutOrSupportChange": {
            "cols": self.shape.1, "rows": self.shape.0,
            "playable_bounds": self.engine.ground_bounds(),
            "support_revision": self.revision.commit_seq,
            "applied_ns": now, "edits": edits, "ops": self.changes,
        }});
        self.record_global(
            now.saturating_add(elapsed_ms * 1_000_000),
            payload.to_string(),
        );
        Some(())
    }
}

pub(super) fn capture(scene: &Scene, cp: &mut CheckpointRecord) -> Result<(), String> {
    let mut seeds = Vec::new();
    for (i, c) in scene.source.cells.iter().enumerate() {
        if c.glyph != GlyphRef::Blank {
            seeds.push(scene.seed(i).ok_or("missing source glyph")?);
        }
    }
    let payload = &mut cp.snapshot_payload;
    if payload.pop() != Some(b'}') {
        return Err("invalid engine checkpoint".into());
    }
    payload.extend_from_slice(br#","backmux_source":"#);
    serde_json::to_writer(&mut *payload, &(scene.shape, seeds)).map_err(|e| e.to_string())?;
    // Matter skips its live queue during serialization. Preserve the host's
    // pending millisecond samples when the cut falls between input and tick.
    let queue = &scene.engine.world().material_state().queue;
    if !queue.is_empty() {
        let q = serde_json::to_value(queue).map_err(|e| e.to_string())?;
        payload.extend_from_slice(br#","backmux_pending":"#);
        serde_json::to_writer(&mut *payload, &q["pending"]).map_err(|e| e.to_string())?;
    }
    payload.push(b'}');
    Ok(())
}

#[derive(Default)]
pub(super) struct Source {
    revision: SourceRevision,
    cells: Vec<CellRecord>,
}

impl Source {
    pub(super) fn matches(&self, i: usize, c: &CellRecord) -> bool {
        self.cells
            .get(i)
            .is_some_and(|recorded| c.glyph == recorded.glyph)
    }

    fn update(&mut self, edits: Vec<Seed>) -> Option<Vec<usize>> {
        let mut damage = Vec::with_capacity(edits.len());
        for (i, ch, width, flags, rgb) in edits {
            let cell = self.cells.get_mut(i)?;
            cell.glyph = if ch == '\0' {
                GlyphRef::Blank
            } else {
                GlyphRef::Scalar(ch)
            };
            cell.width = width;
            cell.semantic = SemanticFlags(flags);
            cell.fg.rgb = rgb;
            damage.push(i);
        }
        Some(damage)
    }

    fn bind(&self, session: &mut HostEngineSession, damage: Option<&[usize]>) -> Option<()> {
        let (cols, rows) = session.world().viewport();
        session
            .sync_snapshot_edits_with_font(
                &TerminalSnapshotView {
                    source: self.revision,
                    scroll: ScrollLineage::default(),
                    rows,
                    cols,
                    cursor_row: 0,
                    cursor_col: 0,
                    cursor_visible: false,
                    cells: &self.cells,
                    clusters: &ClusterTable::default(),
                    layout: &LayoutRevision {
                        rows,
                        cols,
                        ..Default::default()
                    },
                },
                damage,
                |ch| backmux::font::unifont_glyph(ch as u32),
            )
            .ok()
    }

    pub(super) fn apply(
        &mut self,
        session: &mut HostEngineSession,
        revision: SourceRevision,
        change: &mut serde_json::Value,
    ) -> Option<()> {
        let (cols, rows) = session.world().viewport();
        if change["cols"] != cols
            || change["rows"] != rows
            || change["support_revision"] != revision.commit_seq
        {
            return None;
        }
        if let Some(updraft) = change.get_mut("updraft") {
            if revision != self.revision {
                return None;
            }
            session.apply_env_impulse(serde_json::from_value(updraft.take()).ok()?);
            return Some(());
        }
        if revision.buffer_epoch != self.revision.buffer_epoch
            || revision.commit_seq != self.revision.commit_seq.checked_add(1)?
        {
            return None;
        }
        let ops: Vec<SemanticOp> = serde_json::from_value(change["ops"].take()).ok()?;
        let edits: Vec<Seed> = serde_json::from_value(change["edits"].take()).ok()?;
        let damage = self.update(edits)?;
        self.revision = revision;
        session.feed_semantic_ops(&ops);
        self.bind(session, Some(&damage))
    }
}

pub(super) fn restore(session: &mut HostEngineSession, cp: &CheckpointRecord) -> Option<Source> {
    // Backmux appends these fields after the engine object. Do not build a
    // second JSON tree of unrelated particles, meshes and fluid state.
    let marker = br#","backmux_source":"#;
    let mut data = serde_json::Value::Null;
    if let Some(at) = cp
        .snapshot_payload
        .windows(marker.len())
        .rposition(|b| b == marker)
    {
        let mut host = Vec::with_capacity(cp.snapshot_payload.len() - at);
        host.push(b'{');
        host.extend_from_slice(&cp.snapshot_payload[at + 1..]);
        data = serde_json::from_slice(&host).ok()?;
    }
    let mut source = Source::default();
    if let Some(value) = data.get_mut("backmux_source") {
        let ((rows, cols), seeds): ((u16, u16), Vec<Seed>) =
            serde_json::from_value(value.take()).ok()?;
        let len = usize::from(rows) * usize::from(cols);
        if len == 0 || len > 4_194_304 {
            return None;
        }
        source.revision = *cp.source_refs.first()?;
        source.cells.resize(len, CellRecord::default());
        source.update(seeds)?;
        if session.world().viewport() == (cols, rows) {
            source.bind(session, None)?;
        }
    }
    if let Err(reason) = session.restore_checkpoint(cp) {
        if !reason.contains("digest mismatch") {
            return None;
        }
        let mut world = serde_json::from_slice(&cp.snapshot_payload).ok()?;
        *session = rebuild_glyph_plan(session, cp, &mut world, &source)?;
    }
    if let Some(samples) = data.get_mut("backmux_pending") {
        for sample in samples.as_array_mut()? {
            let ms = sample["time_ns"].as_u64()? / 1_000_000;
            sample["timestamp_ms"] = ms.into();
        }
        let pending: Vec<PointerSample> = serde_json::from_value(samples.take()).ok()?;
        session.feed_pointer_samples(&pending).then_some(())?;
    }
    Some(source)
}

// bcadfe6a serializes SurfaceRuns, GlyphMasks and StrokeStream as Empty,
// although the canonical digest distinguishes them. Rebuild transient slots
// on a fresh engine, never continuing from a partially restored world.
fn rebuild_glyph_plan(
    session: &HostEngineSession,
    cp: &CheckpointRecord,
    data: &mut serde_json::Value,
    source: &Source,
) -> Option<HostEngineSession> {
    let world = session.world();
    let cols = u16::try_from(data["viewport_cols"].as_u64()?).ok()?;
    let rows = u16::try_from(data["viewport_rows"].as_u64()?).ok()?;
    let [instance] = data["instances"].as_array_mut()?.as_mut_slice() else {
        return None;
    };
    let elapsed = instance["elapsed_ns"].as_u64()?;
    let start = cp.cut_ns.checked_sub(elapsed)?;
    let plan: EffectPlan = serde_json::from_value(instance["plan"].take()).ok()?;
    if !plan.nodes.iter().any(|node| node.op == OpKind::LiveRegion)
        || !data["matter"]["drive"].is_null()
        || source.cells.len() != usize::from(rows) * usize::from(cols)
    {
        return None;
    }
    let mut fresh = replay::engine(
        cols,
        rows,
        world.config().world_seed,
        world.scheduler().clone(),
    )?;
    fresh.set_ground_bounds(Some(
        serde_json::from_value(data["playable_bounds"].take()).ok()?,
    ));
    source.bind(&mut fresh, None)?;
    fresh.world_mut().step_ns(start);
    fresh.install_plan(plan).ok()?;
    fresh.world_mut().step_ns(elapsed);
    // Receiver verifies the canonical digest, clock and RNG before use.
    Some(fresh)
}
