use crate::cell::*;
use fluitty_scene_api::*;

// Match src/screen/render.c. Resolve palette and theme channels before
// blending, while preserving the terminal's unmodified SGR provenance.
const THEME_BG: [u8; 3] = [0x16, 0x18, 0x1d];
const THEME_FG: [u8; 3] = [0xd8, 0xda, 0xdf];

fn color(
    rgb: [u8; 3],
    index: u8,
    default: bool,
    indexed: bool,
    theme: [u8; 3],
) -> Option<ColorSpec> {
    let (rgb, provenance) = match (default, indexed) {
        (true, true) => return None,
        (true, false) => (theme, ColorProvenance::Default),
        (false, true) => (indexed_rgb(index), ColorProvenance::Indexed(index)),
        _ => (rgb, ColorProvenance::TrueColor),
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
        THEME_FG,
    )?;
    let bg = color(
        c.bg,
        c.bg_idx,
        has(BACKMUX_CELL_BG_DEFAULT),
        has(BACKMUX_CELL_BG_INDEXED),
        THEME_BG,
    )?;
    let glyph = match c.ch {
        0 if marks.is_empty() => GlyphRef::Blank,
        0 => return None,
        ch if c.width > 0 => table.intern(char::from_u32(ch)?, marks),
        _ => return None,
    };
    let mut semantic = semantic;
    if !matches!(glyph, GlyphRef::Blank | GlyphRef::Scalar(' '))
        && !semantic.contains(SemanticFlags::DIVIDER)
    {
        semantic.0 |= SemanticFlags::TEXT_GLYPH;
    }
    let background = if c.attrs & BACKMUX_ATTR_REVERSE != 0 {
        fg
    } else {
        bg
    };
    if background.rgb == [0; 3] && background.provenance != ColorProvenance::Default {
        semantic.0 |= SemanticFlags::EXPLICIT_BLACK_BG;
    }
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

#[test]
fn indexed_colors_keep_their_palette_identity_and_admit_tint() {
    let cell = BackmuxCell {
        width: 1,
        flags: BACKMUX_CELL_FG_INDEXED | BACKMUX_CELL_BG_INDEXED,
        fg_idx: 237,
        bg_idx: 236,
        ..Default::default()
    };
    let projected = project(&cell, &[], SemanticFlags(0), &mut ClusterTable::default()).unwrap();
    assert_eq!(projected.bg.rgb, [48; 3]);
    assert_eq!(projected.bg.provenance, ColorProvenance::Indexed(236));
    assert_eq!(projected.fg.rgb, [58; 3]);
    assert_eq!(projected.fg.provenance, ColorProvenance::Indexed(237));
    assert!(!projected
        .semantic
        .contains(SemanticFlags::EXPLICIT_BLACK_BG));
}

#[test]
fn default_channels_match_the_render_theme_without_forcing_truecolor() {
    let mut cell = BackmuxCell {
        width: 1,
        flags: BACKMUX_CELL_FG_DEFAULT | BACKMUX_CELL_BG_DEFAULT,
        ..Default::default()
    };
    for attrs in [0, BACKMUX_ATTR_REVERSE] {
        cell.attrs = attrs;
        let c = project(&cell, &[], SemanticFlags(0), &mut ClusterTable::default()).unwrap();
        assert_eq!(c.fg.rgb, [216, 218, 223]);
        assert_eq!(c.bg.rgb, [22, 24, 29]);
        assert_eq!(c.fg.provenance, ColorProvenance::Default);
        assert_eq!(c.bg.provenance, ColorProvenance::Default);
        assert!(!c.semantic.contains(SemanticFlags::EXPLICIT_BLACK_BG));
    }
}
