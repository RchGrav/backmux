//! The pinned engine restores the support map but expects the host to supply the
//! source glyphs used to rebind it when the next environment report arrives.
use super::*;

// Store only the seed inputs consumed by the adapter, resolving local cluster
// handles to their base scalar. Keep the snapshot directly engine-decodable.
type Seed = (usize, char, u8, u8, [u8; 3]);

pub(super) fn capture(scene: &Scene, cp: &mut CheckpointRecord) -> Result<(), String> {
    let mut seeds: Vec<Seed> = Vec::new();
    for (i, c) in scene.source.cells.iter().enumerate() {
        let ch = match c.glyph {
            GlyphRef::Blank => continue,
            GlyphRef::Scalar(ch) => ch,
            GlyphRef::Cluster(id) => {
                scene
                    .source
                    .clusters
                    .get(id)
                    .ok_or("missing source glyph")?
                    .base
            }
        };
        seeds.push((i, ch, c.width, c.semantic.0, c.fg.rgb));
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

pub(super) fn restore(session: &mut HostEngineSession, cp: &CheckpointRecord) -> Option<()> {
    let mut data: serde_json::Value = serde_json::from_slice(&cp.snapshot_payload).ok()?;
    if let Some(source) = data.get_mut("backmux_source") {
        seed_source(session, cp, source.take())?;
    }
    session.restore_checkpoint(cp).ok()?;
    if let Some(samples) = data.get_mut("backmux_pending") {
        for sample in samples.as_array_mut()? {
            let ms = sample["time_ns"].as_u64()? / 1_000_000;
            sample["timestamp_ms"] = ms.into();
        }
        let pending: Vec<PointerSample> = serde_json::from_value(samples.take()).ok()?;
        session.feed_pointer_samples(&pending).then_some(())?;
    }
    Some(())
}

fn seed_source(
    session: &mut HostEngineSession,
    cp: &CheckpointRecord,
    source: serde_json::Value,
) -> Option<()> {
    let ((rows, cols), seeds): ((u16, u16), Vec<Seed>) = serde_json::from_value(source).ok()?;
    let len = usize::from(rows) * usize::from(cols);
    if len == 0 || len > 4_194_304 {
        return None;
    }
    let mut cells = vec![CellRecord::default(); len];
    for (i, ch, width, flags, rgb) in seeds {
        let cell = cells.get_mut(i)?;
        cell.glyph = GlyphRef::Scalar(ch);
        cell.width = width;
        cell.semantic = SemanticFlags(flags);
        cell.fg.rgb = rgb;
    }
    // Seed first. Restoring the world afterwards replaces the temporary
    // revision, ledges, stock and clock with their exact captured values.
    session
        .sync_snapshot_with_font(
            &TerminalSnapshotView {
                source: *cp.source_refs.first()?,
                scroll: ScrollLineage::default(),
                rows,
                cols,
                cursor_row: 0,
                cursor_col: 0,
                cursor_visible: false,
                cells: &cells,
                clusters: &ClusterTable::default(),
                layout: &LayoutRevision {
                    rows,
                    cols,
                    ..Default::default()
                },
            },
            |ch| backmux::font::unifont_glyph(ch as u32),
        )
        .ok()
}
