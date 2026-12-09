//! Line diff of ACP diff content (`{type: "diff", path, oldText, newText}`):
//! hunks with 3 lines of context, and the added and removed line counts.
//!
//! The lines are compared with Myers' O(ND) algorithm after the common
//! first and last lines are set aside. Line ends (LF or CRLF) are not
//! compared, so a change of line ends alone shows no change.

/// Lines of context around each change.
pub const CONTEXT: usize = 3;

/// Most edits that the Myers search tries. Past it the changed middle is
/// shown as all its old lines removed and all its new lines added, so a
/// large rewrite costs bounded time and memory.
const MAX_EDITS: usize = 1000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LineKind {
    Context,
    Added,
    Removed,
}

/// One line of a hunk, with its 1-based line numbers in the old and the new
/// text (an added line has no old number; a removed line no new number).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiffLine {
    pub kind: LineKind,
    pub old: Option<usize>,
    pub new: Option<usize>,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hunk {
    pub old_start: usize,
    pub old_len: usize,
    pub new_start: usize,
    pub new_len: usize,
    pub lines: Vec<DiffLine>,
}

impl Hunk {
    /// The unified-diff header, `@@ -1,3 +1,4 @@`.
    pub fn header(&self) -> String {
        format!("@@ -{},{} +{},{} @@", self.old_start, self.old_len, self.new_start, self.new_len)
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FileDiff {
    pub added: usize,
    pub removed: usize,
    pub hunks: Vec<Hunk>,
}

impl FileDiff {
    /// Rows the diff takes when each hunk shows its header and its lines.
    pub fn rows(&self) -> usize {
        self.hunks.iter().map(|h| 1 + h.lines.len()).sum()
    }

    /// The row of each hunk's header.
    pub fn hunk_rows(&self) -> Vec<usize> {
        let mut row = 0;
        self.hunks
            .iter()
            .map(|h| {
                let at = row;
                row += 1 + h.lines.len();
                at
            })
            .collect()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Op {
    Equal(usize, usize),
    Delete(usize),
    Insert(usize),
}

/// The diff from `old` to `new`; `old` is `None` for a new file.
pub fn diff_text(old: Option<&str>, new: &str) -> FileDiff {
    let a: Vec<&str> = old.unwrap_or_default().lines().collect();
    let b: Vec<&str> = new.lines().collect();
    let lines = annotate(&a, &b, &edit_script(&a, &b));
    let added = lines.iter().filter(|l| l.kind == LineKind::Added).count();
    let removed = lines.iter().filter(|l| l.kind == LineKind::Removed).count();
    FileDiff { added, removed, hunks: hunks(&lines, CONTEXT) }
}

/// Every line of both texts in order, as an edit script.
fn edit_script(a: &[&str], b: &[&str]) -> Vec<Op> {
    let head = a.iter().zip(b).take_while(|(x, y)| x == y).count();
    let tail = a[head..].iter().rev().zip(b[head..].iter().rev()).take_while(|(x, y)| x == y).count();
    let (am, bm) = (&a[head..a.len() - tail], &b[head..b.len() - tail]);
    let mut ops: Vec<Op> = (0..head).map(|i| Op::Equal(i, i)).collect();
    let middle = myers(am, bm).unwrap_or_else(|| {
        let mut all: Vec<Op> = (0..am.len()).map(Op::Delete).collect();
        all.extend((0..bm.len()).map(Op::Insert));
        all
    });
    ops.extend(middle.into_iter().map(|op| match op {
        Op::Equal(i, j) => Op::Equal(i + head, j + head),
        Op::Delete(i) => Op::Delete(i + head),
        Op::Insert(j) => Op::Insert(j + head),
    }));
    ops.extend((0..tail).map(|t| Op::Equal(a.len() - tail + t, b.len() - tail + t)));
    ops
}

/// Myers' shortest edit script, or `None` when it needs more than
/// `MAX_EDITS` edits. `trace[d]` keeps the furthest x of each diagonal
/// k in -d..=d after step d, at index k + d.
fn myers(a: &[&str], b: &[&str]) -> Option<Vec<Op>> {
    let (n, m) = (a.len() as isize, b.len() as isize);
    let max = (n + m) as usize;
    let off = max as isize + 1;
    let mut v = vec![0isize; 2 * max + 3];
    let mut trace: Vec<Vec<isize>> = Vec::new();
    for d in 0..=max.min(MAX_EDITS) as isize {
        let mut done = false;
        for k in (-d..=d).step_by(2) {
            let mut x = if k == -d || (k != d && v[(off + k - 1) as usize] < v[(off + k + 1) as usize]) {
                v[(off + k + 1) as usize]
            } else {
                v[(off + k - 1) as usize] + 1
            };
            let mut y = x - k;
            while x < n && y < m && a[x as usize] == b[y as usize] {
                x += 1;
                y += 1;
            }
            v[(off + k) as usize] = x;
            if x >= n && y >= m {
                done = true;
                break;
            }
        }
        trace.push(v[(off - d) as usize..=(off + d) as usize].to_vec());
        if done {
            return Some(backtrack(&trace, n, m));
        }
    }
    None
}

fn backtrack(trace: &[Vec<isize>], n: isize, m: isize) -> Vec<Op> {
    let mut ops = Vec::new();
    let (mut x, mut y) = (n, m);
    for d in (1..trace.len() as isize).rev() {
        let prev = &trace[(d - 1) as usize];
        let at = |k: isize| prev[(k + d - 1) as usize];
        let k = x - y;
        let prev_k = if k == -d || (k != d && at(k - 1) < at(k + 1)) { k + 1 } else { k - 1 };
        let prev_x = at(prev_k);
        let prev_y = prev_x - prev_k;
        while x > prev_x && y > prev_y {
            x -= 1;
            y -= 1;
            ops.push(Op::Equal(x as usize, y as usize));
        }
        if prev_k == k + 1 {
            ops.push(Op::Insert(prev_y as usize));
        } else {
            ops.push(Op::Delete(prev_x as usize));
        }
        (x, y) = (prev_x, prev_y);
    }
    while x > 0 && y > 0 {
        x -= 1;
        y -= 1;
        ops.push(Op::Equal(x as usize, y as usize));
    }
    ops.reverse();
    ops
}

fn annotate(a: &[&str], b: &[&str], ops: &[Op]) -> Vec<DiffLine> {
    ops.iter()
        .map(|op| match *op {
            Op::Equal(i, j) => DiffLine { kind: LineKind::Context, old: Some(i + 1), new: Some(j + 1), text: a[i].to_string() },
            Op::Delete(i) => DiffLine { kind: LineKind::Removed, old: Some(i + 1), new: None, text: a[i].to_string() },
            Op::Insert(j) => DiffLine { kind: LineKind::Added, old: None, new: Some(j + 1), text: b[j].to_string() },
        })
        .collect()
}

/// Groups the changed lines into hunks with `ctx` lines of context; changes
/// separated by at most 2 × `ctx` unchanged lines share a hunk.
fn hunks(lines: &[DiffLine], ctx: usize) -> Vec<Hunk> {
    let changed = |i: usize| lines[i].kind != LineKind::Context;
    let mut out = Vec::new();
    let mut i = 0;
    while i < lines.len() {
        if !changed(i) {
            i += 1;
            continue;
        }
        let start = i.saturating_sub(ctx);
        let mut end = i;
        loop {
            while end < lines.len() && changed(end) {
                end += 1;
            }
            let run = (end..lines.len()).take_while(|&j| !changed(j)).count();
            if end + run < lines.len() && run <= 2 * ctx {
                end += run;
            } else {
                break;
            }
        }
        let stop = (end + ctx).min(lines.len());
        out.push(hunk(&lines[start..stop], lines[..start].iter()));
        i = stop;
    }
    out
}

fn hunk<'a>(lines: &[DiffLine], before: impl Iterator<Item = &'a DiffLine>) -> Hunk {
    let (mut old_before, mut new_before) = (0, 0);
    for l in before {
        old_before += usize::from(l.old.is_some());
        new_before += usize::from(l.new.is_some());
    }
    let old_len = lines.iter().filter(|l| l.old.is_some()).count();
    let new_len = lines.iter().filter(|l| l.new.is_some()).count();
    // As in a unified diff, an empty side starts at the line before it.
    let start = |before: usize, len: usize| if len == 0 { before } else { before + 1 };
    Hunk {
        old_start: start(old_before, old_len),
        old_len,
        new_start: start(new_before, new_len),
        new_len,
        lines: lines.to_vec(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn signs(d: &FileDiff) -> Vec<String> {
        d.hunks
            .iter()
            .flat_map(|h| {
                std::iter::once(h.header()).chain(h.lines.iter().map(|l| {
                    let s = match l.kind {
                        LineKind::Context => ' ',
                        LineKind::Added => '+',
                        LineKind::Removed => '-',
                    };
                    format!("{s}{}", l.text)
                }))
            })
            .collect()
    }

    #[test]
    fn an_insert_is_one_added_line_with_context() {
        let d = diff_text(Some("a\nb\nc\n"), "a\nb\nX\nc\n");
        assert_eq!((d.added, d.removed), (1, 0));
        assert_eq!(signs(&d), ["@@ -1,3 +1,4 @@", " a", " b", "+X", " c"]);
        assert_eq!(d.hunks[0].lines[2].new, Some(3));
        assert_eq!(d.hunks[0].lines[3].old, Some(3));
        assert_eq!(d.hunks[0].lines[3].new, Some(4));
    }

    #[test]
    fn a_delete_is_one_removed_line() {
        let d = diff_text(Some("a\nb\nc\n"), "a\nc\n");
        assert_eq!((d.added, d.removed), (0, 1));
        assert_eq!(signs(&d), ["@@ -1,3 +1,2 @@", " a", "-b", " c"]);
        assert_eq!(d.hunks[0].lines[1].old, Some(2));
        assert_eq!(d.hunks[0].lines[1].new, None);
    }

    #[test]
    fn a_change_is_removed_then_added() {
        let d = diff_text(Some("a\nb\nc\n"), "a\nB\nB2\nc\n");
        assert_eq!((d.added, d.removed), (2, 1));
        assert_eq!(signs(&d), ["@@ -1,3 +1,4 @@", " a", "-b", "+B", "+B2", " c"]);
    }

    #[test]
    fn a_new_file_is_all_added() {
        let d = diff_text(None, "one\ntwo\n");
        assert_eq!((d.added, d.removed), (2, 0));
        assert_eq!(signs(&d), ["@@ -0,0 +1,2 @@", "+one", "+two"]);
    }

    #[test]
    fn empty_and_equal_texts_have_no_hunks() {
        assert_eq!(diff_text(Some(""), ""), FileDiff::default());
        assert_eq!(diff_text(None, ""), FileDiff::default());
        assert_eq!(diff_text(Some("a\nb"), "a\nb\n"), FileDiff::default());
        let d = diff_text(Some("a\n"), "");
        assert_eq!(signs(&d), ["@@ -1,1 +0,0 @@", "-a"]);
    }

    #[test]
    fn crlf_line_ends_are_not_compared() {
        assert_eq!(diff_text(Some("a\r\nb\r\n"), "a\nb\n"), FileDiff::default());
        let d = diff_text(Some("a\r\nb\r\nc\r\n"), "a\r\nX\r\nc\r\n");
        assert_eq!(signs(&d), ["@@ -1,3 +1,3 @@", " a", "-b", "+X", " c"]);
    }

    #[test]
    fn far_apart_changes_make_two_hunks_with_three_lines_of_context() {
        let numbers = |swap: &[(usize, &str)]| -> String {
            (1..=20usize)
                .map(|i| swap.iter().find(|s| s.0 == i).map_or_else(|| format!("{i}\n"), |s| format!("{}\n", s.1)))
                .collect()
        };
        let old = numbers(&[]);
        let d = diff_text(Some(&old), &numbers(&[(2, "two"), (18, "eighteen")]));
        assert_eq!(d.hunks.len(), 2);
        assert_eq!(d.hunks[0].header(), "@@ -1,5 +1,5 @@");
        assert_eq!(d.hunks[1].header(), "@@ -15,6 +15,6 @@");
        assert_eq!(d.hunk_rows(), [0, 7]);
        assert_eq!(d.rows(), 7 + 8);
        // Changes 6 unchanged lines apart share one hunk.
        assert_eq!(diff_text(Some(&old), &numbers(&[(2, "two"), (9, "nine")])).hunks.len(), 1);
        assert_eq!(diff_text(Some(&old), &numbers(&[(2, "two"), (10, "ten")])).hunks.len(), 2);
    }

    #[test]
    fn interleaved_changes_find_the_shortest_script() {
        let d = diff_text(Some("a\nb\nc\na\nb\nb\na\n"), "c\nb\na\nb\na\nc\n");
        assert_eq!(d.added + d.removed, 5);
    }

    #[test]
    fn past_the_edit_limit_the_middle_is_replaced_whole() {
        let old: String = (0..1500).map(|i| format!("o{i}\n")).collect();
        let new: String = (0..1500).map(|i| format!("n{i}\n")).collect();
        let d = diff_text(Some(&old), &new);
        assert_eq!((d.added, d.removed), (1500, 1500));
    }
}
