//! Zero-clone Pinot archive final-line reading and lazy multi-run pagination.
use super::{open_file, UNREADABLE};
use std::{
    path::Path,
    sync::atomic::{AtomicBool, Ordering},
    time::Instant,
};
use th::pinot::{
    archive::PinotArchive,
    block::{flags, opcode, BeatOp, BeatRecord},
    glyphs::GlyphTable,
    layers::{Screen, SpatialState},
    logical::LogicalArena,
    rle::{apply_spatial_xor, read_full_with_glyphs},
    search_pinot::dump_screen_text,
};

fn check_abort(cancelled: &AtomicBool, deadline: Option<Instant>) -> Result<(), &'static str> {
    if cancelled.load(Ordering::Relaxed) {
        return Err("History request cancelled.");
    }
    if deadline.is_some_and(|t| Instant::now() >= t) {
        return Err("timeout");
    }
    Ok(())
}

fn active_logical_arena(pa: &PinotArchive) -> &LogicalArena {
    if pa.active_thalt == 0 {
        &pa.logical
    } else {
        pa.alts
            .get((pa.active_thalt - 1) as usize)
            .unwrap_or(&pa.logical)
    }
}

fn logical_skip(pa: &PinotArchive, arena: &LogicalArena) -> usize {
    if pa.active_thalt == 0 {
        usize::from(pa.logical.inherited_rows).min(arena.lines.len())
    } else {
        0
    }
}

fn final_logical_head(pa: &PinotArchive, arena: &LogicalArena) -> u64 {
    pa.blocks
        .iter()
        .rev()
        .find_map(|b| b.records.last())
        .and_then(|rec| {
            rec.keyframe
                .as_ref()
                .map(|k| k.logical_line_head)
                .or_else(|| rec.differential.as_ref().map(|d| d.logical_line_head))
        })
        .unwrap_or(arena.lines.len() as u64)
}

fn holds_picture(rec: &BeatRecord) -> bool {
    (rec.flags & flags::LIVE_STEP) != 0
        && rec.glyphs.is_none()
        && rec.glyph_adds.is_empty()
        && rec
            .differential
            .as_ref()
            .is_some_and(|d| d.spatial_h != 0 && d.diff_from_kf.is_empty())
        && !rec.ops.iter().any(|op| {
            matches!(
                op,
                BeatOp::SpatialXor(_)
                    | BeatOp::SpatialRotate { .. }
                    | BeatOp::SpatialResize { .. }
            )
        })
}

fn apply_diff_from_kf(grid: &mut Screen, payload: &[u8]) -> th::Result<()> {
    if payload.first() != Some(&opcode::SPATIAL_ROTATE) {
        return apply_spatial_xor(grid, payload);
    }
    let (
        BeatOp::SpatialRotate {
            top,
            bot,
            k,
            xor_payload,
        },
        n,
    ) = BeatOp::decode(payload)?
    else {
        return Err(th::Error::Corrupt);
    };
    if n != payload.len() || top >= bot || bot >= grid.rows || k == 0 {
        return Err(th::Error::Corrupt);
    }
    grid.rotate_rows(top, bot, i32::from(k));
    apply_spatial_xor(grid, &xor_payload)
}

fn apply_glyphs(glyphs: &mut GlyphTable, rec: &BeatRecord) {
    if let Some(snap) = &rec.glyphs {
        glyphs.restore_snapshot(snap);
    } else {
        for (id, text) in &rec.glyph_adds {
            glyphs.apply_additions(*id, std::slice::from_ref(text));
        }
    }
}

fn apply_spatial_ops(spatial: &mut SpatialState, rec: &BeatRecord) -> Result<(), &'static str> {
    for op in &rec.ops {
        match op {
            BeatOp::SpatialResize {
                new_w,
                new_h_spatial,
                new_term_rows,
                flags,
                kf_planes,
                ..
            } => {
                spatial.resize_spatial(*new_w, *new_h_spatial, *new_term_rows, *flags);
                if !kf_planes.is_empty() {
                    apply_spatial_xor(&mut spatial.grid, kf_planes).map_err(|_| UNREADABLE)?;
                }
            }
            BeatOp::SpatialXor(payload) => {
                apply_spatial_xor(&mut spatial.grid, payload).map_err(|_| UNREADABLE)?;
            }
            BeatOp::SpatialRotate {
                top,
                bot,
                k,
                xor_payload,
            } => {
                spatial.grid.rotate_rows(*top, *bot, i32::from(*k));
                if !xor_payload.is_empty() {
                    apply_spatial_xor(&mut spatial.grid, xor_payload).map_err(|_| UNREADABLE)?;
                }
            }
            _ => {}
        }
    }
    Ok(())
}

/// Reconstruct only the final beat's `SPATIAL_ARENA` screen by seeking from its
/// preceding keyframe (and direct differential anchor if present) without cloning
/// `PinotArchive` or replaying earlier beats.
fn final_spatial_lines(
    pa: &PinotArchive,
    cancelled: &AtomicBool,
    deadline: Option<Instant>,
) -> Result<Vec<String>, &'static str> {
    let Some(last_bp) = pa.blocks.iter().rposition(|b| !b.records.is_empty()) else {
        return Ok(Vec::new());
    };
    let last_ri = pa.blocks[last_bp].records.len() - 1;
    let last_rec = &pa.blocks[last_bp].records[last_ri];
    let final_h = last_rec
        .keyframe
        .as_ref()
        .map(|k| k.spatial_h)
        .or_else(|| last_rec.differential.as_ref().map(|d| d.spatial_h))
        .unwrap_or(0);
    if final_h == 0 {
        return Ok(Vec::new());
    }

    let (mut sp_bp, mut sp_ri) = (last_bp, last_ri);
    while holds_picture(&pa.blocks[sp_bp].records[sp_ri]) {
        if sp_ri > 0 {
            sp_ri -= 1;
        } else if let Some(prev) = pa.blocks[..sp_bp]
            .iter()
            .rposition(|b| !b.records.is_empty())
        {
            sp_bp = prev;
            sp_ri = pa.blocks[prev].records.len() - 1;
        } else {
            break;
        }
    }

    let kf_pos = (0..=sp_bp).rev().find_map(|bp| {
        let hi = if bp == sp_bp {
            sp_ri + 1
        } else {
            pa.blocks[bp].records.len()
        };
        pa.blocks[bp].records[..hi]
            .iter()
            .rposition(|r| r.is_keyframe())
            .map(|ri| (bp, ri))
    });
    let Some((kf_bp, kf_ri)) = kf_pos else {
        return Ok(Vec::new());
    };
    let kf_ord: usize = pa.blocks[..=kf_bp]
        .iter()
        .enumerate()
        .map(|(bp, blk)| {
            let hi = if bp == kf_bp { kf_ri } else { blk.records.len() };
            blk.records[..hi].iter().filter(|r| r.is_keyframe()).count()
        })
        .sum();

    check_abort(cancelled, deadline)?;
    let kf_rec = &pa.blocks[kf_bp].records[kf_ri];
    let kf = kf_rec.keyframe.as_ref().ok_or(UNREADABLE)?;
    let mut spatial = SpatialState::new(kf.term_rows, kf.term_cols);
    spatial.flags = kf.spatial_flags;
    spatial.h_spatial = kf.spatial_h;
    let mut grid = Screen::new(kf.spatial_h, kf.term_cols);
    let mut glyphs = GlyphTable::new();
    if let Some(snap) = &kf_rec.glyphs {
        glyphs.restore_snapshot(snap);
        let mut scratch = GlyphTable::new();
        read_full_with_glyphs(&mut grid, &kf.spatial_snapshot, &mut scratch)
            .map_err(|_| UNREADABLE)?;
    } else {
        glyphs.clear_for_keyframe();
        read_full_with_glyphs(&mut grid, &kf.spatial_snapshot, &mut glyphs)
            .map_err(|_| UNREADABLE)?;
        if let Some(list) = pa.kf_newcomers.get(kf_ord) {
            glyphs.append_newcomers(list);
        }
        apply_glyphs(&mut glyphs, kf_rec);
    }
    glyphs.kf_major = kf.kf_major;
    glyphs.kf_minor = kf.kf_minor;
    glyphs.epoch = kf.kf_major;
    spatial.grid = grid;

    if (sp_bp, sp_ri) != (kf_bp, kf_ri) {
        let anchor = (!kf_rec.is_spare_keyframe())
            .then(|| {
                (kf_bp..=sp_bp).rev().find_map(|bp| {
                    let lo = if bp == kf_bp { kf_ri + 1 } else { 0 };
                    let hi = if bp == sp_bp {
                        sp_ri + 1
                    } else {
                        pa.blocks[bp].records.len()
                    };
                    (lo < hi)
                        .then(|| {
                            pa.blocks[bp].records[lo..hi]
                                .iter()
                                .rposition(|r| {
                                    !r.is_keyframe()
                                        && (r.flags & flags::LIVE_STEP) == 0
                                        && r.differential
                                            .as_ref()
                                            .is_some_and(|ad| ad.base_kf_major == kf.kf_major)
                                })
                                .map(|rel| (bp, lo + rel))
                        })
                        .flatten()
                })
            })
            .flatten();

        let (start_bp, start_ri) = if let Some((ap, ai)) = anchor {
            for (bp, blk) in pa.blocks.iter().enumerate().take(ap + 1).skip(kf_bp) {
                let lo = if bp == kf_bp { kf_ri + 1 } else { 0 };
                let hi = if bp == ap { ai + 1 } else { blk.records.len() };
                for r in blk.records.get(lo..hi).unwrap_or(&[]) {
                    check_abort(cancelled, deadline)?;
                    apply_glyphs(&mut glyphs, r);
                }
            }
            if let Some(ad) = &pa.blocks[ap].records[ai].differential {
                if !ad.diff_from_kf.is_empty() && spatial.h_spatial > 0 {
                    apply_diff_from_kf(&mut spatial.grid, &ad.diff_from_kf)
                        .map_err(|_| UNREADABLE)?;
                }
            }
            (ap, ai + 1)
        } else {
            (kf_bp, kf_ri + 1)
        };
        for (bp, blk) in pa.blocks.iter().enumerate().take(sp_bp + 1).skip(start_bp) {
            let lo = if bp == start_bp { start_ri } else { 0 };
            let hi = if bp == sp_bp {
                sp_ri + 1
            } else {
                blk.records.len()
            };
            for r in blk.records.get(lo..hi).unwrap_or(&[]) {
                check_abort(cancelled, deadline)?;
                apply_glyphs(&mut glyphs, r);
                apply_spatial_ops(&mut spatial, r)?;
            }
        }
    }

    if let Some(d) = &last_rec.differential {
        if (d.spatial_w != 0 && d.spatial_w != spatial.term_cols)
            || (d.spatial_h, d.spatial_flags) != (spatial.h_spatial, spatial.flags)
        {
            return Err(UNREADABLE);
        }
    }

    if spatial.h_spatial == 0 {
        return Ok(Vec::new());
    }
    let text = dump_screen_text(&spatial.grid, &glyphs);
    let lines: Vec<&str> = text.lines().collect();
    let live = lines
        .iter()
        .rposition(|l| !l.is_empty())
        .map_or(0, |idx| idx + 1);
    Ok(lines[..live].iter().map(|&l| l.to_owned()).collect())
}

pub(crate) fn visit_pinot_archive_lines(
    pa: &PinotArchive,
    cancelled: &AtomicBool,
    deadline: Option<Instant>,
    mut visit: impl FnMut(u64, &str) -> bool,
) -> Result<(), &'static str> {
    let arena = active_logical_arena(pa);
    let skip = logical_skip(pa, arena);
    for (id, line) in arena.lines.iter().enumerate().skip(skip) {
        check_abort(cancelled, deadline)?;
        if !line.truncated && !visit(id as u64 + 1, line.text.trim_end()) {
            return Ok(());
        }
    }
    let spatial = final_spatial_lines(pa, cancelled, deadline)?;
    if !spatial.is_empty() {
        let head = final_logical_head(pa, arena);
        for (r, line) in spatial.iter().enumerate() {
            check_abort(cancelled, deadline)?;
            if !visit(head + r as u64 + 1, line) {
                return Ok(());
            }
        }
    }
    Ok(())
}

fn archive_line_count(pa: &PinotArchive, cancelled: &AtomicBool) -> Result<usize, &'static str> {
    check_abort(cancelled, None)?;
    let arena = active_logical_arena(pa);
    let skip = logical_skip(pa, arena);
    let logical_count = arena.lines[skip..].iter().filter(|l| !l.truncated).count();
    let spatial = final_spatial_lines(pa, cancelled, None)?;
    Ok(logical_count + spatial.len())
}

struct ForwardCursor {
    base_offset: usize,
    offset: usize,
    limit: usize,
    emitted: usize,
    stopped: bool,
}

fn archive_forward_slice(
    pa: &PinotArchive,
    cur: &mut ForwardCursor,
    cancelled: &AtomicBool,
    mut visit: impl FnMut(usize, &str) -> bool,
) -> Result<usize, &'static str> {
    if cur.stopped || cur.emitted >= cur.limit {
        let run_len = archive_line_count(pa, cancelled)?;
        cur.base_offset += run_len;
        return Ok(run_len);
    }
    let arena = active_logical_arena(pa);
    let skip = logical_skip(pa, arena);
    let mut run_len = 0usize;
    for line in arena.lines.iter().skip(skip) {
        check_abort(cancelled, None)?;
        if line.truncated {
            continue;
        }
        let idx = cur.base_offset + run_len;
        run_len += 1;
        if !cur.stopped && idx >= cur.offset && cur.emitted < cur.limit {
            cur.emitted += 1;
            if !visit(idx, line.text.trim_end()) {
                cur.stopped = true;
            }
        }
    }
    for line in &final_spatial_lines(pa, cancelled, None)? {
        check_abort(cancelled, None)?;
        let idx = cur.base_offset + run_len;
        run_len += 1;
        if !cur.stopped && idx >= cur.offset && cur.emitted < cur.limit {
            cur.emitted += 1;
            if !visit(idx, line) {
                cur.stopped = true;
            }
        }
    }
    cur.base_offset += run_len;
    Ok(run_len)
}

fn archive_tail_slice(
    pa: &PinotArchive,
    need: usize,
    cancelled: &AtomicBool,
) -> Result<(usize, Vec<String>), &'static str> {
    check_abort(cancelled, None)?;
    let arena = active_logical_arena(pa);
    let skip = logical_skip(pa, arena);
    let spatial = final_spatial_lines(pa, cancelled, None)?;
    let logical_count = arena.lines[skip..].iter().filter(|l| !l.truncated).count();
    let run_len = logical_count + spatial.len();
    let take = need.min(run_len);
    if take == 0 {
        return Ok((run_len, Vec::new()));
    }
    if take <= spatial.len() {
        return Ok((run_len, spatial[spatial.len() - take..].to_vec()));
    }
    let need_logical = take - spatial.len();
    let mut out = Vec::with_capacity(take);
    for line in arena.lines[skip..]
        .iter()
        .rev()
        .filter(|l| !l.truncated)
        .take(need_logical)
    {
        check_abort(cancelled, None)?;
        out.push(line.text.trim_end().to_owned());
    }
    out.reverse();
    out.extend(spatial);
    Ok((run_len, out))
}

pub(super) fn paginate_single_archive(
    pa: &PinotArchive,
    context: bool,
    offset: usize,
    limit: usize,
    cancelled: &AtomicBool,
    mut visit: impl FnMut(usize, &str) -> bool,
) -> Result<usize, &'static str> {
    if limit == 0 {
        return archive_line_count(pa, cancelled);
    }
    if context {
        let (total, tail) = archive_tail_slice(pa, limit, cancelled)?;
        let start = total.saturating_sub(tail.len());
        for (i, line) in tail.into_iter().enumerate() {
            check_abort(cancelled, None)?;
            if !visit(start + i, &line) {
                break;
            }
        }
        return Ok(total);
    }
    let mut cur = ForwardCursor {
        base_offset: 0,
        offset,
        limit,
        emitted: 0,
        stopped: false,
    };
    archive_forward_slice(pa, &mut cur, cancelled, visit)
}

pub(crate) fn paginate_pinot_runs_with(
    runs_path: &Path,
    context: bool,
    offset: usize,
    limit: usize,
    cancelled: &AtomicBool,
    mut open_run: impl FnMut(u64) -> Option<(u64, PinotArchive)>,
    mut visit: impl FnMut(usize, &str) -> bool,
) -> Result<(usize, bool), &'static str> {
    let file = open_file(runs_path).map_err(|_| UNREADABLE)?;
    let reader =
        th::reader::Reader::open(th::io::FileStorage::new(file)).map_err(|_| UNREADABLE)?;
    let count = reader.committed_run_count().map_err(|_| UNREADABLE)?;
    if count == 0 {
        return Ok((0, false));
    }
    if context {
        let (mut chunks, mut collected, mut total, mut saw_any) = (Vec::new(), 0, 0, false);
        for run_num in (1..=count).rev() {
            check_abort(cancelled, None)?;
            let Ok((window, _)) = reader.run_window(run_num, None) else {
                continue;
            };
            let Some((origin, pa)) = open_run(window.start_ns) else {
                continue;
            };
            if origin != window.start_ns {
                continue;
            }
            saw_any = true;
            if collected < limit {
                let (run_len, tail) = archive_tail_slice(&pa, limit - collected, cancelled)?;
                total += run_len;
                collected += tail.len();
                if !tail.is_empty() {
                    chunks.push(tail);
                }
            } else {
                total += archive_line_count(&pa, cancelled)?;
            }
        }
        let start = total.saturating_sub(collected);
        for (idx, line) in (start..).zip(chunks.into_iter().rev().flatten()) {
            check_abort(cancelled, None)?;
            if !visit(idx, &line) {
                return Ok((total, saw_any));
            }
        }
        return Ok((total, saw_any));
    }
    let mut cur = ForwardCursor {
        base_offset: 0,
        offset,
        limit,
        emitted: 0,
        stopped: false,
    };
    let mut saw_any = false;
    for run_num in 1..=count {
        check_abort(cancelled, None)?;
        let Ok((window, _)) = reader.run_window(run_num, None) else {
            continue;
        };
        let Some((origin, pa)) = open_run(window.start_ns) else {
            continue;
        };
        if origin != window.start_ns {
            continue;
        }
        saw_any = true;
        archive_forward_slice(&pa, &mut cur, cancelled, &mut visit)?;
    }
    Ok((cur.base_offset, saw_any))
}
