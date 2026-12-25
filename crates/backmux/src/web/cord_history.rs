//! Per-cord timed block history and sealed+open archive merging for `#43`.

use std::borrow::Cow;
use std::collections::BTreeMap;
use th::pinot::archive::PinotArchive;
use th::pinot::block::{BeatRecord, PinotBlock};
use th::pinot::logical::LogicalArena;
use th::pinot::player::PinotPlayer;
use th::pinot::{Codec, BLOCK_BEATS};

pub(super) struct OpenBlock {
    pub initial_w: u16,
    pub initial_h_spatial: u16,
    pub logical_head: u64,
    pub records: BTreeMap<u16, BeatRecord>,
}

impl OpenBlock {
    pub fn new(w: u16, h_sp: u16, head: u64) -> Self {
        Self { initial_w: w, initial_h_spatial: h_sp, logical_head: head, records: BTreeMap::new() }
    }

    pub fn to_pinot_block(&self, block_index: u32) -> PinotBlock {
        let mut blk = PinotBlock::new(block_index, self.initial_w, self.initial_h_spatial, self.logical_head);
        for rec in self.records.values() {
            blk.push(rec.clone());
        }
        blk
    }
}

pub(super) fn materialized_logical(player: &PinotPlayer) -> Cow<'_, LogicalArena> {
    if player.line_overlay.is_empty() {
        return Cow::Borrowed(&player.archive.logical);
    }
    let mut arena = player.archive.logical.clone();
    if let Some(&max_id) = player.line_overlay.keys().max() {
        if arena.lines.len() <= max_id {
            arena.lines.resize_with(max_id + 1, Default::default);
        }
    }
    for (&id, line) in &player.line_overlay {
        arena.lines[id] = line.clone();
    }
    Cow::Owned(arena)
}

/// Merge sealed `SpoolDir` archive with in-memory timed `open_blocks` and live logical lines.
pub(super) fn merge_archives(
    sp_arch: Option<PinotArchive>,
    rows: u16,
    cols: u16,
    open_blocks: &BTreeMap<u32, OpenBlock>,
    resync_anchor: Option<&(u64, BeatRecord)>,
    live_player: &PinotPlayer,
    fallback_kf: Option<(u64, BeatRecord)>,
) -> Option<PinotArchive> {
    let mut blocks_by_idx: BTreeMap<u32, PinotBlock> = BTreeMap::new();
    let mut arch = PinotArchive::new(rows.max(1), cols.max(1), Codec::Stored);

    if let Some(sp) = sp_arch {
        arch.initial_rows = sp.initial_rows.max(rows).max(1);
        arch.initial_cols = sp.initial_cols.max(cols).max(1);
        arch.logical = sp.logical;
        arch.undo = sp.undo;
        arch.kf_newcomers = sp.kf_newcomers;
        for blk in sp.blocks {
            blocks_by_idx.insert(blk.block_index, blk);
        }
    }

    for (&bidx, oblk) in open_blocks {
        if oblk.records.is_empty() {
            continue;
        }
        if let Some(sp_blk) = blocks_by_idx.remove(&bidx) {
            let mut merged = OpenBlock::new(sp_blk.initial_w, sp_blk.initial_h_spatial, sp_blk.logical_head);
            for rec in sp_blk.records {
                merged.records.insert(rec.beat_in_block, rec);
            }
            for (&bib, rec) in &oblk.records {
                merged.records.insert(bib, rec.clone());
            }
            blocks_by_idx.insert(bidx, merged.to_pinot_block(bidx));
        } else {
            blocks_by_idx.insert(bidx, oblk.to_pinot_block(bidx));
        }
    }

    if blocks_by_idx.is_empty() {
        if let Some((ab, arec)) = resync_anchor {
            let bidx = (*ab / u64::from(BLOCK_BEATS)) as u32;
            let bib = (*ab % u64::from(BLOCK_BEATS)) as u16;
            let mut r = arec.archived_copy();
            r.beat_in_block = bib;
            let mut ob = OpenBlock::new(cols.max(1), live_player.spatial.h_spatial, 0);
            ob.records.insert(bib, r);
            blocks_by_idx.insert(bidx, ob.to_pinot_block(bidx));
        } else if let Some((fb, frec)) = fallback_kf {
            let bidx = (fb / u64::from(BLOCK_BEATS)) as u32;
            let bib = (fb % u64::from(BLOCK_BEATS)) as u16;
            let mut r = frec;
            r.beat_in_block = bib;
            let mut ob = OpenBlock::new(cols.max(1), live_player.spatial.h_spatial, 0);
            ob.records.insert(bib, r);
            blocks_by_idx.insert(bidx, ob.to_pinot_block(bidx));
        }
    }

    // Propagate unsealed `LogicalReflow` inverse entries into `arch.undo` so
    // backward seeks across an open reflow restore pre-reflow lines cleanly.
    let mut has_open_reflow = false;
    for oblk in open_blocks.values() {
        for rec in oblk.records.values() {
            for op in &rec.ops {
                if let th::pinot::block::BeatOp::LogicalReflow { undo_off, op: rop } = op {
                    has_open_reflow = true;
                    if *undo_off == arch.undo.byte_len() + 1 {
                        arch.undo.push(&th::pinot::undo::UndoEntry::LogicalReflow(rop.inverted()));
                    }
                } else if let th::pinot::block::BeatOp::ThaltSwitch { delta } = op {
                    has_open_reflow = true;
                    arch.undo.push(&th::pinot::undo::UndoEntry::ThaltSwitch { delta: *delta });
                }
            }
        }
    }

    // Overlay open live logical/thalt slots without overwriting slot 0 with another slot.
    let active_slot = live_player.active_thalt;
    arch.active_thalt = active_slot;
    let slot_count = live_player.thalt_slot_count().max(1);
    if has_open_reflow {
        for slot in 0..slot_count {
            let len = live_player.thalt_slot_len(slot);
            let lines: Vec<_> = (0..len)
                .filter_map(|id| live_player.get_thalt_line(slot, id).cloned())
                .collect();
            if slot == 0 {
                arch.logical.lines = lines;
            } else {
                let idx = (slot - 1) as usize;
                if arch.alts.len() <= idx {
                    arch.alts.resize_with(idx + 1, Default::default);
                }
                arch.alts[idx].lines = lines;
            }
        }
    } else {
        let target_arena = if active_slot == 0 {
            &mut arch.logical
        } else {
            let idx = (active_slot - 1) as usize;
            if arch.alts.len() <= idx {
                arch.alts.resize_with(idx + 1, Default::default);
            }
            &mut arch.alts[idx]
        };
        let target_len = live_player.logical_head as usize;
        if target_arena.lines.len() < target_len {
            target_arena.lines.resize_with(target_len, Default::default);
        }
        for (&id, line) in &live_player.line_overlay {
            if id < target_arena.lines.len() {
                target_arena.lines[id] = line.clone();
            }
        }
    }
    let live_lg = materialized_logical(live_player);
    if arch.logical.osc8.is_empty() && !live_lg.osc8.is_empty() {
        arch.logical.osc8 = live_lg.osc8.clone();
    }

    let mut max_beat = 0u64;
    for blk in blocks_by_idx.into_values() {
        if let Some(last) = blk.records.last() {
            let abs = u64::from(blk.block_index) * u64::from(BLOCK_BEATS) + u64::from(last.beat_in_block);
            if abs > max_beat {
                max_beat = abs;
            }
        }
        arch.blocks.push(blk);
    }
    arch.total_beats = if arch.blocks.is_empty() { 0 } else { max_beat.saturating_add(1) };
    arch.rebuild_kf_newcomers();
    (!arch.blocks.is_empty() || !arch.logical.lines.is_empty()).then_some(arch)
}
