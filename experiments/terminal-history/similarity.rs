//! Compare a known text region across two layouts. The terminal supplies
//! continuation flags here. No sample authorizes dropping a cell update.
use std::{hint::black_box, time::Instant};
use th::search::{excluded, profile};

fn unwrap_rows(rows: &[(&str, bool)]) -> Vec<String> {
    let mut lines = Vec::new();
    for &(text, continues_previous) in rows {
        if !continues_previous {
            lines.push(String::new());
        }
        lines
            .last_mut()
            .expect("complete first line")
            .push_str(text);
    }
    lines
}

// Split a logical line into N intervals. Take the first visible character
// in each interval and include its offset so indentation still matters.
fn sample(line: &[u8], n: usize) -> Option<u32> {
    let mut hash = None;
    for slot in 0..n {
        let start = slot * line.len() / n;
        let end = (slot + 1) * line.len() / n;
        for (offset, &b) in line[start..end].iter().enumerate() {
            if !b.is_ascii_whitespace() {
                let key = ((start + offset) as u32) << 8 | u32::from(b);
                hash = Some((hash.unwrap_or(2166136261u32) ^ key).wrapping_mul(16777619));
                break;
            }
        }
    }
    hash
}

fn wrap(lines: &[String], width: usize) -> Vec<(&str, bool)> {
    lines
        .iter()
        .flat_map(|line| {
            assert!(line.is_ascii());
            line.as_bytes()
                .chunks(width)
                .enumerate()
                .map(|(i, s)| (std::str::from_utf8(s).unwrap(), i != 0))
        })
        .collect()
}

fn cost<T>(f: impl Fn(&str) -> T, lines: &[String]) -> u128 {
    let mut samples = [0; 7];
    for ns in &mut samples {
        let start = Instant::now();
        for _ in 0..256 {
            for line in lines {
                black_box(f(black_box(line)));
            }
        }
        *ns = start.elapsed().as_nanos() / (256 * lines.len() as u128);
    }
    samples.sort();
    samples[3]
}

pub fn run() {
    let original = "compilation ready";
    let joined = unwrap_rows(&[("compi", false), ("lation ready", true)]);
    let hard = unwrap_rows(&[("compi", false), ("lation ready", false)]);
    assert_eq!(joined, [original]);
    assert_eq!(hard, ["compi", "lation ready"]);
    assert!(!excluded(&[profile(original)], "compi lation ready"));
    assert!(excluded(&[profile(original)], &joined[0]));
    assert!(excluded(&[profile("alpha beta gamma")], "gamma beta alpha"));
    assert!(profile("⠋ │ ▀ ─").is_empty());
    assert_eq!(sample(b"        ", 8), None);

    // All lines look alike to a word filter. Their serials distinguish them.
    let lines: Vec<_> = (0..35)
        .map(|i| format!("   worker {i:04} completed task {i:04} in queue {i:04}     "))
        .collect();
    let a = unwrap_rows(&wrap(&lines[..32], 17));
    let b = unwrap_rows(&wrap(&lines[3..], 23));
    assert_eq!(&a[3..], &b[..29]);
    for batch in [4, 8, 32] {
        detect(&a, &b, batch);
    }
    let mut mixed = b.clone();
    mixed[16..].clone_from_slice(&lines[17..33]);
    let duplicates = vec!["repeated text".to_string(); a.len()];
    for batch in 1..=a.len() {
        assert_eq!(displacement(&a, &b, batch), Some(3));
        assert_eq!(displacement(&b, &a, batch), Some(-3));
        assert_eq!(displacement(&a, &mixed, batch), None);
        assert_eq!(displacement(&a, &a, batch), None);
        assert_eq!(displacement(&duplicates, &duplicates, batch), None);
    }
    println!("Retained region: one displacement for all 32 batch sizes in both directions");
    let mut matches = 0;
    for old in &a {
        let terms = [profile(old)];
        matches += b.iter().filter(|new| excluded(&terms, new)).count();
    }
    println!(
        "Word profiles: {matches} candidate pairs, 29 exact. {} ns/profile",
        cost(profile, &a)
    );
    for n in [4, 8, 12, 16] {
        let signature = |s: &str| sample(s.as_bytes(), n);
        let old: Vec<_> = a.iter().map(|s| signature(s)).collect();
        let new: Vec<_> = b.iter().map(|s| signature(s)).collect();
        let mut candidates = 0;
        let mut verified = 0;
        for (i, x) in old.iter().enumerate() {
            for (j, y) in new.iter().enumerate() {
                if x.is_some() && x == y {
                    candidates += 1;
                    if a[i] == b[j] {
                        assert_eq!(i, j + 3);
                        verified += 1;
                    }
                }
            }
        }
        assert_eq!(verified, 29);
        println!(
            "Sample {n}: {candidates} candidate pairs, {verified} exact. {} ns/sample",
            cost(signature, &a)
        );
    }
}

// Run libth on the same logical rows after each batch. Committing the
// partial screen changes which source rows the next batch can reference.
fn detect(a: &[String], b: &[String], batch: usize) {
    use th::rec::{frame::Frame, motion_rect::find_all_scrolls, moves::Glyphs, Cell, L_GLYPH};
    let cols = a[0].len();
    let mut frame = Frame::new(a.len() as u16, cols as u16);
    let glyphs = Glyphs::default();
    let row = |s: &String| -> Vec<Cell> {
        assert_eq!(s.len(), cols);
        s.bytes()
            .map(|c| {
                let mut cell = Cell::default();
                if c != b' ' {
                    cell[L_GLYPH] = glyphs.find(&[c]).unwrap();
                }
                cell
            })
            .collect()
    };
    for (i, s) in a.iter().enumerate() {
        for (j, c) in row(s).iter().enumerate() {
            frame.screens[0].set(i * cols + j, c);
        }
    }
    let mut found = vec![];
    for start in (0..a.len()).step_by(batch) {
        let mut staged = vec![None; a.len()];
        let mut dirty = vec![false; a.len()];
        for i in start..(start + batch).min(a.len()) {
            staged[i] = Some(row(&b[i]));
            dirty[i] = a[i] != b[i];
        }
        let regions = find_all_scrolls(
            &frame.screens[0],
            frame.rows,
            frame.cols,
            &glyphs,
            &staged,
            &dirty,
        );
        found.extend(regions.iter().map(|r| (r.top, r.bottom, r.k)));
        for (i, cells) in staged.iter().enumerate() {
            if let Some(cells) = cells {
                for (j, c) in cells.iter().enumerate() {
                    frame.screens[0].set(i * cols + j, c);
                }
            }
        }
    }
    println!("libth on unwrapped rows, batch size {batch}: {found:?}");
}

// Keep one prior region through the redraw. Only unique exact matches
// count as anchors. A mixed displacement leaves the region undecided.
fn displacement(old: &[String], new: &[String], batch: usize) -> Option<isize> {
    assert_eq!(old.len(), new.len());
    let prior: Vec<_> = old.iter().map(|s| sample(s.as_bytes(), 8)).collect();
    let mut shift = None;
    let mut anchors = 0;
    for (group, rows) in new.chunks(batch).enumerate() {
        for (row, line) in rows.iter().enumerate() {
            let Some(hash) = sample(line.as_bytes(), 8) else {
                continue;
            };
            let mut hits = prior
                .iter()
                .enumerate()
                .filter(|&(i, &h)| h == Some(hash) && old[i] == *line);
            let Some((src, _)) = hits.next() else {
                continue;
            };
            if hits.next().is_some() {
                continue;
            }
            let k = src as isize - (group * batch + row) as isize;
            if k == 0 || shift.is_some_and(|prev| prev != k) {
                return None;
            }
            shift = Some(k);
            anchors += 1;
        }
    }
    let k = shift?;
    if anchors < 2 {
        return None;
    }
    // Require an exact overlap in this control. A changed counter or a
    // stationary divider needs separate treatment before any scroll reuse.
    let n = k.unsigned_abs();
    let end = old.len() - n;
    let exact = if k > 0 {
        old[n..] == new[..end]
    } else {
        old[..end] == new[n..]
    };
    exact.then_some(k)
}
