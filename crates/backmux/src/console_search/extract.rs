//! Redacted, spinner-deduplicated text extraction for `.backmux/` FTS5 console search.

pub use super::discover::DiscoveredSource;
pub(crate) use super::discover::discover_sources;
use super::discover::latest_pinot_session_bytes;
use crate::vault::mask::SecretMasker;
use std::fs::{self, File};
use std::io::Read;
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;
use th::pinot::archive::PinotArchive;
use th::pinot::block::{flags, opcode, BeatOp, BeatRecord};
use th::pinot::clean_log::clean_vt_bytes;
use th::pinot::glyphs::GlyphTable;
use th::pinot::layers::{spatial_flags, Screen, SpatialState};
use th::pinot::rle::{apply_spatial_xor, read_full_with_glyphs};
use th::pinot::search_pinot::dump_screen_text;
use th::pinot::spool::SpoolDir;
use th::pinot::{Codec, BLOCK_BEATS};
use th::search::SlidingDedup;

const MAX_PINOT_BYTES: u64 = 128 * 1024 * 1024;
const MAX_LOG_BYTES: u64 = 32 * 1024 * 1024;
const MAX_LINE_BYTES: usize = 4096;
const MAX_SPATIAL_LINES: usize = 50_000;
const DEDUP_WINDOW: usize = 3;

#[repr(u8)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SourceKind {
    Logical = 0,
    Spatial = 1,
    Log = 2,
}

impl SourceKind {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Logical => "logical",
            Self::Spatial => "spatial",
            Self::Log => "log",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "logical" => Some(Self::Logical),
            "spatial" => Some(Self::Spatial),
            "log" => Some(Self::Log),
            _ => None,
        }
    }
}

#[repr(u8)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SourceFormat {
    Pinot = 0,
    Spool = 1,
    Log = 2,
}

impl SourceFormat {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Pinot => "pinot",
            Self::Spool => "spool",
            Self::Log => "log",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExtractedLine {
    pub kind: SourceKind,
    pub line_no: u64,
    pub text: String,
}

fn clamp_utf8(s: &str, max_bytes: usize) -> &str {
    if s.len() <= max_bytes {
        return s;
    }
    let mut end = max_bytes;
    while end > 0 && !s.is_char_boundary(end) {
        end -= 1;
    }
    &s[..end]
}

fn sanitize_and_mask(raw: &str, masker: &SecretMasker) -> String {
    let masked = masker.mask_str(raw);
    let trimmed = masked.trim_end_matches(&['\r', '\n'][..]);
    clamp_utf8(trimmed, MAX_LINE_BYTES).to_owned()
}

pub(crate) fn read_regular_bounded(path: &Path, limit: u64) -> Result<Vec<u8>, String> {
    let file = File::options()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)
        .map_err(|e| format!("cannot open {}: {e}", path.display()))?;
    let meta = file
        .metadata()
        .map_err(|e| format!("cannot stat {}: {e}", path.display()))?;
    if !meta.is_file() {
        return Err(format!("not a regular file: {}", path.display()));
    }
    if meta.len() > limit {
        return Err(format!("file exceeds {limit} bytes: {}", path.display()));
    }
    let mut buf = Vec::with_capacity(meta.len().min(65_536) as usize);
    file.take(limit)
        .read_to_end(&mut buf)
        .map_err(|e| format!("cannot read {}: {e}", path.display()))?;
    Ok(buf)
}

fn flush_inline_rows(inline: &mut [Option<(u64, String)>], dedup: &mut SlidingDedup<u64>) {
    for slot in inline.iter_mut() {
        if let Some((beat, text)) = slot.take() {
            dedup.push(beat, text, None);
        }
    }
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

/// Lightweight spatial-only forward stepper that borrows `&PinotArchive`
/// without cloning `LogicalArena`, `UndoArena`, or `PinotBlock`s.
struct SpatialReplay {
    spatial: SpatialState,
    base: Option<Screen>,
    glyphs: GlyphTable,
    kf_ord: usize,
}

impl SpatialReplay {
    fn new(rows: u16, cols: u16) -> Self {
        Self {
            spatial: SpatialState::new(rows, cols),
            base: None,
            glyphs: GlyphTable::new(),
            kf_ord: 0,
        }
    }

    fn apply_forward(&mut self, rec: &BeatRecord, kf_newcomers: &[Vec<String>]) -> th::Result<()> {
        let explicit_snap = rec.glyphs.is_some();
        if let Some(snap) = &rec.glyphs {
            self.glyphs.restore_snapshot(snap);
        } else if !rec.glyph_adds.is_empty() {
            for (id, text) in &rec.glyph_adds {
                self.glyphs.apply_additions(*id, std::slice::from_ref(text));
            }
        }
        if let Some(kf) = &rec.keyframe {
            let ord = self.kf_ord;
            self.kf_ord += 1;
            self.spatial.term_cols = kf.term_cols;
            self.spatial.term_rows = kf.term_rows;
            self.spatial.flags = kf.spatial_flags;
            self.spatial.h_spatial = kf.spatial_h;
            let mut grid = Screen::new(kf.spatial_h, kf.term_cols);
            if explicit_snap {
                let mut scratch = GlyphTable::new();
                read_full_with_glyphs(&mut grid, &kf.spatial_snapshot, &mut scratch)?;
            } else {
                self.glyphs.clear_for_keyframe();
                read_full_with_glyphs(&mut grid, &kf.spatial_snapshot, &mut self.glyphs)?;
            }
            self.glyphs.kf_major = kf.kf_major;
            self.glyphs.kf_minor = kf.kf_minor;
            self.glyphs.epoch = kf.kf_major;
            if !explicit_snap {
                if let Some(list) = kf_newcomers.get(ord) {
                    self.glyphs.append_newcomers(list);
                }
                for (id, text) in &rec.glyph_adds {
                    self.glyphs.apply_additions(*id, std::slice::from_ref(text));
                }
            }
            self.spatial.grid.clone_from(&grid);
            self.base = Some(grid);
            return Ok(());
        }
        let can_restore_direct = (rec.flags & flags::LIVE_STEP) == 0
            && self.base.is_some()
            && rec.differential.as_ref().is_some_and(|d| {
                d.base_kf_major == self.glyphs.kf_major && self.glyphs.kf_minor == 0
            });
        for op in &rec.ops {
            if can_restore_direct
                && matches!(op, BeatOp::SpatialXor(_) | BeatOp::SpatialRotate { .. })
            {
                continue;
            }
            match op {
                BeatOp::SpatialResize {
                    new_w,
                    new_h_spatial,
                    new_term_rows,
                    flags,
                    kf_planes,
                    ..
                } => {
                    self.spatial
                        .resize_spatial(*new_w, *new_h_spatial, *new_term_rows, *flags);
                    if !kf_planes.is_empty() {
                        apply_spatial_xor(&mut self.spatial.grid, kf_planes)?;
                    }
                }
                BeatOp::SpatialXor(payload) => {
                    apply_spatial_xor(&mut self.spatial.grid, payload)?;
                }
                BeatOp::SpatialRotate {
                    top,
                    bot,
                    k,
                    xor_payload,
                } => {
                    self.spatial.grid.rotate_rows(*top, *bot, i32::from(*k));
                    if !xor_payload.is_empty() {
                        apply_spatial_xor(&mut self.spatial.grid, xor_payload)?;
                    }
                }
                _ => {}
            }
        }
        if can_restore_direct && self.spatial.h_spatial > 0 {
            let base = self.base.as_ref().ok_or(th::Error::Corrupt)?;
            self.spatial.grid.clone_from(base);
            if let Some(d) = &rec.differential {
                apply_diff_from_kf(&mut self.spatial.grid, &d.diff_from_kf)?;
            }
        }
        Ok(())
    }
}

/// Extract redacted `LOGICAL_ARENA` lines and spinner-coalesced `SPATIAL_ARENA`
/// lines from a `PinotArchive` without cloning the archive.
pub fn extract_pinot_archive(
    archive: &PinotArchive,
    masker: &SecretMasker,
) -> Result<Vec<ExtractedLine>, String> {
    let mut replay = SpatialReplay::new(archive.initial_rows, archive.initial_cols);
    let mut spatial_dedup = SlidingDedup::<u64>::new(DEDUP_WINDOW);
    let mut spatial_prev: Vec<String> = Vec::new();
    let mut inline_latest: Vec<Option<(u64, String)>> = Vec::new();

    for blk in &archive.blocks {
        let base = u64::from(blk.block_index) * u64::from(BLOCK_BEATS);
        for rec in &blk.records {
            if replay.apply_forward(rec, &archive.kf_newcomers).is_err() {
                continue;
            }
            let alt = (replay.spatial.flags & spatial_flags::ALT_SCREEN) != 0;
            if replay.spatial.h_spatial == 0 {
                if !alt {
                    inline_latest.clear();
                }
                spatial_dedup.clear_all_rows();
                spatial_prev.clear();
                continue;
            }
            if alt {
                flush_inline_rows(&mut inline_latest, &mut spatial_dedup);
            }
            let abs_beat = base + u64::from(rec.beat_in_block);
            let frame = dump_screen_text(&replay.spatial.grid, &replay.glyphs);
            let rows = replay.spatial.grid.rows as usize;
            if spatial_prev.len() != rows {
                spatial_prev.resize_with(rows, String::new);
            }
            if !alt && inline_latest.len() > rows {
                inline_latest.truncate(rows);
            }
            for (r, raw) in frame.lines().enumerate() {
                if r >= spatial_prev.len() {
                    break;
                }
                let trimmed = raw.trim_end();
                if spatial_prev[r] == trimmed {
                    continue;
                }
                spatial_prev[r].clear();
                spatial_prev[r].push_str(trimmed);
                if trimmed.is_empty() {
                    if alt {
                        spatial_dedup.clear_row(r as u32);
                    } else if let Some(slot) = inline_latest.get_mut(r) {
                        *slot = None;
                    }
                    continue;
                }
                let text = sanitize_and_mask(trimmed, masker);
                if text.is_empty() {
                    continue;
                }
                if alt {
                    spatial_dedup.push(abs_beat, text, Some(r as u32));
                } else {
                    if inline_latest.len() <= r {
                        inline_latest.resize(r + 1, None);
                    }
                    inline_latest[r] = Some((abs_beat, text));
                }
            }
        }
    }
    flush_inline_rows(&mut inline_latest, &mut spatial_dedup);

    let mut logical_dedup = SlidingDedup::<u64>::new(DEDUP_WINDOW);
    for slot in (0..=archive.alts.len()).rev() {
        let arena = if slot == 0 {
            &archive.logical
        } else {
            &archive.alts[slot - 1]
        };
        let total = arena.lines.len();
        let skip = if slot == 0 {
            usize::from(archive.logical.inherited_rows).min(total)
        } else {
            0
        };
        for (id, line) in arena.lines.iter().enumerate().skip(skip) {
            if line.truncated {
                continue;
            }
            let canon = line.canonical_text();
            if canon.is_empty() {
                continue;
            }
            let text = sanitize_and_mask(canon.as_ref(), masker);
            if !text.is_empty() {
                logical_dedup.push(id as u64, text, None);
            }
        }
    }

    let mut out: Vec<ExtractedLine> = logical_dedup
        .into_items()
        .into_iter()
        .map(|(line_no, text)| ExtractedLine {
            kind: SourceKind::Logical,
            line_no,
            text,
        })
        .collect();
    out.extend(
        spatial_dedup
            .into_items()
            .into_iter()
            .take(MAX_SPATIAL_LINES)
            .map(|(line_no, text)| ExtractedLine {
                kind: SourceKind::Spatial,
                line_no,
                text,
            }),
    );
    Ok(out)
}

pub fn extract_pinot_file(path: &Path, masker: &SecretMasker) -> Result<Vec<ExtractedLine>, String> {
    extract_pinot_file_with_limit(path, masker, MAX_PINOT_BYTES)
}

pub(super) fn extract_pinot_file_with_limit(
    path: &Path,
    masker: &SecretMasker,
    max_bytes: u64,
) -> Result<Vec<ExtractedLine>, String> {
    if fs::symlink_metadata(path).is_ok_and(|m| m.is_dir()) {
        let size = latest_pinot_session_bytes(path)
            .ok_or_else(|| "Cannot measure the recording.".to_string())?;
        if size > max_bytes {
            return Err("Recording exceeds the search size limit.".into());
        }
        let archive = th::pinot::chunks::read_chunks(path)
            .map_err(|e| format!("Cannot read recording {} ({e})", path.display()))?;
        return extract_pinot_archive(&archive, masker);
    }
    let bytes = read_regular_bounded(path, max_bytes)?;
    let archive = PinotArchive::decode(&bytes)
        .map_err(|e| format!("cannot decode pinot archive {}: {e:?}", path.display()))?;
    extract_pinot_archive(&archive, masker)
}

pub fn extract_spool_dir(dir: &Path, masker: &SecretMasker) -> Result<Vec<ExtractedLine>, String> {
    if !dir.join("meta.bin").is_file() {
        return Err(format!("not a pinot spool directory: {}", dir.display()));
    }
    let sp = SpoolDir::open_or_create(dir, 24, 80, Codec::Zstd)
        .map_err(|e| format!("cannot open spool {}: {e}", dir.display()))?;
    let archive = sp
        .assemble_archive()
        .map_err(|e| format!("cannot assemble spool {}: {e:?}", dir.display()))?;
    extract_pinot_archive(&archive, masker)
}

/// Strip ANSI CSI/OSC/ESC control sequences and resolve bare `\r` in-place
/// spinner overwrites while preserving UTF-8 text.
pub fn strip_ansi(input: &str) -> String {
    let clean = th::search::dedup::strip_ansi_inline(input);
    let mut lines: Vec<String> = Vec::new();
    let mut cur: Vec<char> = Vec::new();
    let mut col = 0usize;
    let mut chars = clean.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\r' => {
                if chars.peek() != Some(&'\n') {
                    col = 0;
                }
            }
            '\n' => {
                lines.push(cur.drain(..).collect());
                col = 0;
            }
            '\x08' => {
                col = col.saturating_sub(1);
            }
            ch if ch == '\t' || !ch.is_control() => {
                if col < cur.len() {
                    cur[col] = ch;
                } else {
                    cur.push(ch);
                }
                col += 1;
            }
            _ => {}
        }
    }
    if !cur.is_empty() {
        lines.push(cur.into_iter().collect());
    }
    lines.join("\n")
}

pub fn extract_log_file(path: &Path, masker: &SecretMasker) -> Result<Vec<ExtractedLine>, String> {
    let bytes = read_regular_bounded(path, MAX_LOG_BYTES)?;
    let clean = clean_vt_bytes(&bytes, 50, 200, false);
    let mut dedup = SlidingDedup::<u64>::new(DEDUP_WINDOW);
    for (idx, line) in clean.lines().enumerate() {
        if line.trim().is_empty() {
            continue;
        }
        let text = sanitize_and_mask(line, masker);
        if !text.is_empty() {
            dedup.push((idx + 1) as u64, text, None);
        }
    }
    Ok(dedup
        .into_items()
        .into_iter()
        .map(|(line_no, text)| ExtractedLine {
            kind: SourceKind::Log,
            line_no,
            text,
        })
        .collect())
}

pub fn extract_source(src: &DiscoveredSource, masker: &SecretMasker) -> Result<Vec<ExtractedLine>, String> {
    match src.format {
        SourceFormat::Pinot => extract_pinot_file(&src.path, masker),
        SourceFormat::Spool => extract_spool_dir(&src.path, masker),
        SourceFormat::Log => extract_log_file(&src.path, masker),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use th::pinot::{recorder::PinotRecorder, vt::PinotVt};

    #[test]
    fn extract_pinot_archive_borrows_without_cloning_and_masks_logical_and_spatial() {
        let mut rec = PinotRecorder::new(8, 64, Codec::Stored);
        let mut vt = PinotVt::new(8, 64);
        let secret = "tok-zero-clone-secret-42";
        vt.feed(&mut rec, format!("alpha logical {secret}\r\n").as_bytes());
        vt.feed(&mut rec, b"\x1b[?1049h\x1b[2J\x1b[1;1Halt banner \xe2\x9c\x93");
        vt.release_clear_hold(&mut rec);
        rec.commit_beat(0);
        vt.feed(&mut rec, format!("\x1b[2;1Halt token {secret}").as_bytes());
        if vt.on_beat_boundary(&mut rec) {
            rec.commit_beat(1);
        }
        let archive = rec.finish();
        let masker = SecretMasker::from_pairs([("tok", secret)]).unwrap();
        let extracted = extract_pinot_archive(&archive, &masker).unwrap();
        assert!(extracted.iter().any(|l| l.kind == SourceKind::Logical && l.text.contains("alpha logical [secret:tok]")));
        assert!(extracted.iter().any(|l| l.kind == SourceKind::Spatial && l.text.contains("alt banner ✓")));
        assert!(extracted.iter().any(|l| l.kind == SourceKind::Spatial && l.text.contains("alt token [secret:tok]")));
        assert!(!extracted.iter().any(|l| l.text.contains(secret)));
    }

    #[test]
    fn extract_pinot_archive_handles_spatial_rotate_without_cloning() {
        use th::pinot::recorder::PinotRecorder;
        use th::pinot::vt::PinotVt;

        let mut rec = PinotRecorder::new(14, 60, Codec::Stored);
        let mut vt = PinotVt::new(14, 60);
        vt.feed(&mut rec, b"\r\x1b[J\x1b[14;1Hfooter\x1b[Halpha-hdr row-00\r\nrow-01 beta-hdr");
        vt.release_clear_hold(&mut rec);
        rec.commit_beat(0);
        let mut saw_rotate = false;
        for i in 2..20u64 {
            let filler: String = (0..40)
                .map(|c| (b'a' + (((i as usize) * 5 + c * 3) % 26) as u8) as char)
                .collect();
            vt.feed(&mut rec, format!("\r\nrotate-needle-{i:02} {filler}").as_bytes());
            if let Some(r) = rec.commit_beat(i) {
                if r.ops.iter().any(|o| matches!(o, BeatOp::SpatialRotate { .. })) {
                    saw_rotate = true;
                }
            }
        }
        assert!(saw_rotate);
        let archive = rec.finish();
        let extracted = extract_pinot_archive(&archive, &SecretMasker::default()).unwrap();
        assert!(extracted.iter().any(|l| l.text.contains("rotate-needle-19")));
    }

    #[test]
    fn extract_pinot_archive_preserves_explicit_glyph_snapshot_with_inline_f5() {
        use th::pinot::block::{KeyframeHeader, PinotBlock};
        use th::pinot::glyphs::GlyphSnapshot;

        let mut snap_bytes = vec![0xf5];
        snap_bytes.extend_from_slice("✗".as_bytes());
        snap_bytes.push(0xff);
        let mut arch = PinotArchive::new(1, 4, Codec::Stored);
        let mut blk = PinotBlock::new(0, 4, 1, 0);
        blk.push(BeatRecord {
            beat_in_block: 0,
            flags: flags::KEYFRAME | flags::HAS_GLYPHS,
            keyframe: Some(KeyframeHeader {
                kf_major: 1,
                term_rows: 1,
                term_cols: 4,
                spatial_h: 1,
                spatial_snapshot: snap_bytes,
                ..Default::default()
            }),
            glyphs: Some(GlyphSnapshot { epoch: 1, entries: vec!["★".into()] }),
            ..Default::default()
        });
        arch.blocks.push(blk);
        let ext = extract_pinot_archive(&arch, &SecretMasker::default()).unwrap();
        assert!(ext.iter().any(|l| l.kind == SourceKind::Spatial && l.text == "★"));
    }
}
