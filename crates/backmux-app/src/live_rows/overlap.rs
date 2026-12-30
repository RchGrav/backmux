//! Longest suffix of the archive equal to a prefix of the live ring.
//! Read only the candidate window, one page at a time. A final page of
//! repeated rows alone cannot establish how far back the match extends.
use super::{Cell, Line, LiveRows};
use std::ffi::c_void;

fn glyph(line: &Line, x: usize) -> u32 {
    match line.glyphs.get(x).copied().unwrap_or(0) {
        32 => 0,
        ch => ch,
    }
}

// The prefix table lets a mismatch fall back to the next shorter possible
// overlap without re-reading a page (Knuth-Morris-Pratt).
fn borders(rows: &LiveRows, n: usize, width: usize) -> Vec<usize> {
    let same = |i: usize, j: usize| {
        let (a, b) = (&rows.lines[i], &rows.lines[j]);
        (0..width.min(a.end.max(b.end))).all(|x| glyph(a, x) == glyph(b, x))
    };
    let mut table = vec![0; n];
    for i in 1..n {
        let mut j = table[i - 1];
        while j > 0 && !same(i, j) {
            j = table[j - 1];
        }
        table[i] = j + usize::from(same(i, j));
    }
    table
}

#[no_mangle]
pub unsafe extern "C" fn bm_live_rows_overlap(
    rows: &LiveRows,
    limit: u64,
    height: i32,
    cols: i32,
    ctx: *mut c_void,
    page: unsafe extern "C" fn(*mut c_void, u64) -> *const Cell,
) -> u64 {
    if height < 1 || cols < 1 {
        return 0;
    }
    let width = cols as usize;
    let mut left = limit.min(rows.lines.len() as u64) as usize;
    let table = borders(rows, left, width);
    let mut matched = 0;
    while left > 0 {
        let ptr = unsafe { page(ctx, left as u64) };
        if ptr.is_null() {
            return 0;
        }
        let n = left.min(height as usize);
        // The caller lends this page only until the next page request.
        let cells = unsafe { std::slice::from_raw_parts(ptr, n * width) };
        for row in cells.chunks_exact(width) {
            let same = |i: usize| {
                row.iter().enumerate().all(|(x, cell)| {
                    let ch = if cell.ch == 32 { 0 } else { cell.ch };
                    glyph(&rows.lines[i], x) == ch
                })
            };
            while matched > 0 && !same(matched) {
                matched = table[matched - 1];
            }
            matched += usize::from(same(matched));
        }
        left -= n;
    }
    matched as u64
}

#[cfg(test)]
mod tests {
    use super::*;

    unsafe extern "C" fn page(ctx: *mut c_void, up: u64) -> *const Cell {
        let archive = unsafe { &*ctx.cast::<Vec<Cell>>() };
        archive[archive.len() - up as usize..].as_ptr()
    }

    fn row(ch: u8) -> Cell {
        Cell {
            ch: ch.into(),
            width: 1,
            flags: 3,
            ..Cell::default()
        }
    }

    #[test]
    fn every_short_binary_history_matches_the_longest_verified_suffix() {
        // Include unequal lengths, repeated runs, and every boundary within
        // a 5-row candidate. Use a simple exhaustive search as the oracle.
        for a in 1..64u32 {
            let mut archived: Vec<_> = format!("{a:b}").bytes().skip(1).map(row).collect();
            for b in 1..64u32 {
                let local: Vec<_> = format!("{b:b}").bytes().skip(1).map(row).collect();
                let mut ring = LiveRows::default();
                for &cell in &local {
                    ring.push(&[cell]);
                }
                let limit = archived.len().min(local.len());
                let expected = (0..=limit)
                    .rev()
                    .find(|&n| archived.ends_with(&local[..n]))
                    .unwrap();
                for height in 1..=5 {
                    let ctx = std::ptr::from_mut(&mut archived).cast();
                    let got = unsafe {
                        bm_live_rows_overlap(&ring, archived.len() as u64, height, 1, ctx, page)
                    };
                    assert_eq!(got, expected as u64, "a={a} b={b} height={height}");
                }
            }
        }
    }
}
