//! Reconcile a completed primary repaint without ever rewrapping painted cells.
use super::{Line, LiveRows};
use std::sync::Arc;

const PROBE: usize = 96;

// Like Pinot's logical reflow probe, ignore indentation, wrapping, padding
// and divider width for matching only. Style and cell equality remain exact.
fn tokens(line: &Line) -> impl DoubleEndedIterator<Item = u32> + '_ {
    let text = line.glyphs.iter().copied().filter(|&ch| ch > 32);
    let divider = text.clone().next().is_some()
        && text
            .clone()
            .all(|ch| matches!(ch, 45 | 95 | 0x2500 | 0x2501 | 0x2550));
    text.filter(move |_| !divider).chain(divider.then_some(1))
}

fn probe(rows: &LiveRows, start: usize) -> Vec<u32> {
    rows.lines
        .range(start..)
        .flat_map(|l| tokens(l))
        .take(PROBE)
        .collect()
}

// A replay can start after shell output. Look for the first transcript row
// with substantial context, never an isolated blank, status or divider.
fn transcript_start(old: &LiveRows, new: &LiveRows) -> Option<usize> {
    let head = probe(new, 0);
    let first = *head.first()?;
    let leading = new
        .lines
        .iter()
        .take_while(|l| tokens(l).next().is_none())
        .count();
    let first_len = tokens(&new.lines[leading]).count();
    let mut best = None;
    let mut longest = 0;
    for (i, line) in old.lines.iter().enumerate() {
        if tokens(line).next() != Some(first) {
            continue;
        }
        let matched = old
            .lines
            .range(i..)
            .flat_map(|l| tokens(l))
            .zip(head.iter().copied())
            .take_while(|(a, b)| a == b)
            .count();
        let spans_rows = matched > first_len.min(tokens(line).count());
        if matched > longest
            && (matched >= 48 || (spans_rows && (matched >= 16 || matched == head.len())))
            && head[..matched].iter().any(|&ch| ch != 1)
        {
            best = Some(i.saturating_sub(leading));
            longest = matched;
            if matched == head.len() {
                break;
            }
        }
    }
    best
}

// Find the old row's first glyph after a split, a join or an insertion.
// The surrounding text disambiguates repeated rows. Only the replacement
// needs a position index, and only when the anchor moved.
fn locate(old: &LiveRows, anchor: usize, new: &LiveRows, expected: usize) -> Option<usize> {
    let mut text = Vec::new();
    let mut starts = Vec::with_capacity(new.lines.len());
    for row in &new.lines {
        starts.push(text.len());
        text.extend(tokens(row));
    }
    let after = probe(old, anchor);
    let mut before: Vec<_> = old
        .lines
        .range(..anchor)
        .rev()
        .flat_map(|row| tokens(row).rev())
        .take(PROBE / 2)
        .collect();
    before.reverse();
    let len = tokens(&old.lines[anchor]).count().min(after.len());
    let at = |needle: &[u32], skip: usize| {
        if needle.is_empty() {
            return None;
        }
        text.windows(needle.len())
            .enumerate()
            .filter(|(_, w)| *w == needle)
            .filter_map(|(pos, _)| {
                let offset = pos + skip;
                let i = starts.partition_point(|&s| s <= offset).checked_sub(1)?;
                (offset < text.len()).then_some(i)
            })
            .min_by_key(|i| i.abs_diff(expected))
    };
    let mut context = before.clone();
    context.extend_from_slice(&after);
    at(&context, before.len())
        .or_else(|| at(&after, 0))
        .or_else(|| at(&after[..len], 0))
        .or_else(|| at(&before, before.len()))
}

#[no_mangle]
pub unsafe extern "C" fn bm_live_rows_reconcile(
    resident: &LiveRows,
    replacement: &mut LiveRows,
    anchor: u64,
    matched: &mut bool,
) -> u64 {
    *matched = false;
    if replacement.lines.is_empty() || resident.lines.is_empty() {
        return u64::MAX;
    }
    let prefix = transcript_start(resident, replacement);
    // A new banner or earlier rows can also precede the entire old transcript.
    let inserted = if prefix.is_none() {
        transcript_start(replacement, resident)
    } else {
        None
    };
    let offset = if replacement.evicted_total == 0 {
        prefix.unwrap_or(0)
    } else {
        0
    };
    let mut equal = 0;
    for (old, new) in resident
        .lines
        .range(prefix.unwrap_or(0)..)
        .zip(replacement.lines.range_mut(inserted.unwrap_or(0)..))
    {
        if old == new {
            if tokens(old).any(|ch| ch != 1) {
                equal += 1;
            }
            replacement.bytes = replacement.bytes - new.allocated() + old.allocated();
            *new = Arc::clone(old);
        }
    }
    *matched = prefix.is_some()
        || inserted.is_some()
        || equal >= 2
        || (equal > 0 && resident.lines.front() == replacement.lines.front());
    if !*matched {
        return u64::MAX;
    }
    if replacement.evicted_total == 0 {
        replacement.evicted_total = resident.evicted_total;
        for line in resident.lines.range(..offset).rev() {
            replacement.bytes += line.allocated();
            replacement.lines.push_front(Arc::clone(line));
        }
    }
    replacement.trim();
    let Ok(anchor) = usize::try_from(anchor) else {
        return u64::MAX;
    };
    let Some(line) = resident.lines.get(anchor) else {
        return u64::MAX;
    };
    let lost = replacement
        .evicted_total
        .saturating_sub(resident.evicted_total) as usize;
    let expected = (anchor + inserted.unwrap_or(0)).saturating_sub(lost);
    if anchor >= lost && replacement.lines.get(expected) == Some(line) {
        return expected as u64;
    }
    locate(resident, anchor, replacement, expected).map_or(u64::MAX, |i| i as u64)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::live_rows::{bm_live_rows_append, Cell, MAX_LIVE_LINES};

    fn push(rows: &mut LiveRows, text: &str) {
        let cells: Vec<_> = text
            .chars()
            .map(|ch| Cell {
                width: 1,
                flags: 3,
                ch: ch as u32,
                ..Cell::default()
            })
            .collect();
        rows.push(&cells);
    }

    fn rows(lines: &[&str]) -> LiveRows {
        let mut rows = LiveRows::default();
        for line in lines {
            push(&mut rows, line);
        }
        rows
    }

    fn reconcile(old: &LiveRows, new: &mut LiveRows, anchor: u64) -> (u64, bool) {
        let mut matched = false;
        let result = unsafe { bm_live_rows_reconcile(old, new, anchor, &mut matched) };
        assert_eq!(
            new.bytes,
            new.lines.iter().map(|l| l.allocated()).sum::<usize>()
        );
        (result, matched)
    }

    #[test]
    fn replacement_reuses_prefix_shares_no_stale_styles_and_maps_insertions() {
        let old = rows(&[
            "shell",
            "long transcript heading",
            "first",
            "second",
            "third",
        ]);
        let mut new = rows(&[
            "long transcript heading",
            "first",
            "added",
            "second",
            "third",
        ]);
        Arc::get_mut(&mut new.lines[1]).unwrap().styles[0].1.attrs = 1;
        assert_eq!(reconcile(&old, &mut new, 3), (4, true));
        assert_eq!(new.lines.len(), 6);
        assert!(Arc::ptr_eq(&old.lines[0], &new.lines[0]));
        assert!(Arc::ptr_eq(&old.lines[1], &new.lines[1]));
        assert!(!Arc::ptr_eq(&old.lines[2], &new.lines[2]));
        assert_eq!(new.lines[2].styles[0].1.attrs, 1);
        let mut again = rows(&[
            "long transcript heading",
            "first",
            "added",
            "second",
            "third",
        ]);
        assert_eq!(reconcile(&new, &mut again, u64::MAX), (u64::MAX, true));
        assert_eq!(again.lines.len(), 6);
    }

    #[test]
    fn map_joined_and_split_rows_by_content_without_rewrapping() {
        let narrow = rows(&[
            "hello first paragraph",
            "  continued here",
            "closing message",
        ]);
        let mut wide = rows(&[
            "hello first paragraph continued here",
            "closing message",
            "new",
        ]);
        assert_eq!(reconcile(&narrow, &mut wide, 1), (0, true));
        assert_eq!(wide.lines.len(), 3);
        let mut split = rows(&[
            "hello first",
            "paragraph continued",
            "here",
            "closing message",
            "new",
        ]);
        assert_eq!(reconcile(&wide, &mut split, 1), (3, true));
        assert_eq!(split.lines.len(), 5);
    }

    #[test]
    fn insertion_at_the_start_keeps_matching_lines_without_duplication() {
        let before = rows(&["alpha", "beta", "gamma"]);
        let mut after = rows(&["new banner", "alpha", "beta", "gamma"]);
        assert_eq!(reconcile(&before, &mut after, 1), (2, true));
        assert_eq!(after.lines.len(), 4);
        for i in 0..3 {
            assert!(Arc::ptr_eq(&before.lines[i], &after.lines[i + 1]));
        }
    }

    #[test]
    fn prefer_the_complete_transcript_to_a_similar_earlier_header() {
        let heading =
            "a detailed application heading with enough shared text to confuse a short probe";
        let earlier = format!("{heading} A");
        let current = format!("{heading} B");
        let old = rows(&[&earlier, "previous shell output", &current, "message"]);
        let mut new = rows(&[&current, "message", "reply"]);
        assert_eq!(reconcile(&old, &mut new, 1), (1, true));
        assert_eq!(new.lines.len(), 5);
        assert!(Arc::ptr_eq(&old.lines[1], &new.lines[1]));
    }

    #[test]
    fn width_changing_rules_preserve_the_complete_transcript_once() {
        let mut old = rows(&["$ agent", &"─".repeat(120)]);
        let mut new = rows(&[&"─".repeat(80)]);
        for i in 0..480 {
            let row = format!("  transcript row {i:03} unchanged across resize");
            push(&mut old, &row);
            push(&mut new, &row);
        }
        assert_eq!(reconcile(&old, &mut new, 225), (225, true));
        assert_eq!(new.lines.len(), 482);
        assert_eq!(new.lines[1].glyphs.len(), 80);
        for i in 2..482 {
            assert!(Arc::ptr_eq(&old.lines[i], &new.lines[i]));
        }
    }

    #[test]
    fn unrelated_and_bare_replacements_do_not_resurrect_old_rows() {
        let old = rows(&["A", "B"]);
        let mut new = rows(&["U", "V"]);
        assert_eq!(reconcile(&old, &mut new, 0), (u64::MAX, false));
        assert!(new.lines == rows(&["U", "V"]).lines);
        let mut empty = rows(&[]);
        assert_eq!(reconcile(&old, &mut empty, 1), (u64::MAX, false));
        assert!(empty.lines.is_empty());
    }

    #[test]
    fn append_moves_only_staged_rows_and_accounts_for_staged_overflow() {
        let mut old = rows(&["old"]);
        let mut delta = rows(&["appended"]);
        let first = Arc::clone(&old.lines[0]);
        let second = Arc::clone(&delta.lines[0]);
        unsafe { bm_live_rows_append(&mut old, &mut delta) };
        assert!(Arc::ptr_eq(&old.lines[0], &first));
        assert!(Arc::ptr_eq(&old.lines[1], &second));
        assert!(delta.lines.is_empty() && delta.bytes == 0);
        for _ in 0..MAX_LIVE_LINES + 2 {
            push(&mut delta, "row");
        }
        unsafe { bm_live_rows_append(&mut old, &mut delta) };
        assert_eq!(old.evicted_total, 4);
        assert_eq!(old.lines.len(), MAX_LIVE_LINES);
        assert!(delta.lines.is_empty() && delta.bytes == 0 && delta.evicted_total == 0);
    }

    #[test]
    fn full_replay_maps_a_surviving_row_and_drops_the_evicted_anchor() {
        let mut old = LiveRows::default();
        for i in 0..MAX_LIVE_LINES {
            push(&mut old, &format!("transcript-{i:06}"));
        }
        let mut next = old.clone();
        push(&mut next, "tail");
        assert_eq!(reconcile(&old, &mut next, 42), (41, true));
        assert_eq!(reconcile(&old, &mut next, 0), (u64::MAX, true));
        assert_eq!(next.lines.len(), MAX_LIVE_LINES);
        assert_eq!(next.evicted_total, 1);
    }
}
