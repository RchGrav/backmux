// Offline cold projection against the external scene-api. No production dependency.
#[allow(dead_code)]
#[path = "../../crates/backmux-app/src/cell.rs"]
pub(super) mod cell;
use cell::*;
use fluitty_scene_api::*;

fn color(rgb: [u8; 3], index: u8, default: bool, indexed: bool) -> Option<ColorSpec> {
    let provenance = match (default, indexed) {
        (true, true) => return None,
        (true, false) => ColorProvenance::Default,
        (false, true) => ColorProvenance::Indexed(index),
        _ => ColorProvenance::TrueColor,
    };
    Some(ColorSpec { rgb, provenance })
}

pub(super) fn project(
    c: &BackmuxCell,
    marks: &[char],
    semantic: SemanticFlags,
    table: &mut ClusterTable,
) -> Option<CellRecord> {
    if c.width > 2
        || marks.len() > MAX_COMBINING_MARKS
        || (c.marks == 0) != marks.is_empty()
        || c.flags & !31 != 0
    {
        return None;
    }
    let has = |mask| c.flags & mask != 0;
    let fg = color(
        c.fg,
        c.fg_idx,
        has(BACKMUX_CELL_FG_DEFAULT),
        has(BACKMUX_CELL_FG_INDEXED),
    )?;
    let bg = color(
        c.bg,
        c.bg_idx,
        has(BACKMUX_CELL_BG_DEFAULT),
        has(BACKMUX_CELL_BG_INDEXED),
    )?;
    let glyph = match c.ch {
        0 if marks.is_empty() => GlyphRef::Blank,
        0 => return None,
        ch if c.width > 0 => table.intern(char::from_u32(ch)?, marks),
        _ => return None,
    };
    Some(CellRecord {
        fg,
        bg,
        glyph,
        width: c.width,
        attrs: CellAttrs(c.attrs),
        flags: CellFlags(c.flags & CellFlags::WRAPPED),
        semantic,
        link_id: c.link,
    })
}
